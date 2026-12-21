#![forbid(unsafe_code)]

pub mod themes;
pub mod updater;
pub mod watch;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use cb_core::flir::{decode_flir_rjpeg_bytes, read_capture_file};
use cb_core::{
    AlignmentMode, AlignmentResult, AnalysisReport, BoardProfile, BoardSide, LiveAlignmentScore,
    ThermalFrame, ThroughBoardMatch, UvcCalibrationConfig, align_to_golden_with,
    align_with_manual_points, analyze_aligned_board, build_calibrated_uvc_fff, cap_dimensions,
    correlate_front_back, encode_rgb_png_bytes, encode_rgba_png_bytes, recommended_render_scale,
    render_delta_image, render_edge_wireframe_rgba, render_heat_blend_rgb, render_thermal_image,
    UVC_CALIBRATED_CAMERA_MODEL, score_live_frame, write_comparison_report_html,
};
#[cfg(debug_assertions)]
use cb_core::RectNorm;
use cb_store::{InspectionRecord, ProfileRecord, Store};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_tmp_path(parent: &Path, stem: &str) -> PathBuf {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".{stem}.{}.{seq}.tmp", std::process::id()))
}

fn validate_save_extension(path: &Path, allowed: &[&str], default_ext: &str, err_msg: &str) -> Result<PathBuf, String> {
    let mut target = path.to_path_buf();
    match target.extension().and_then(|e| e.to_str()) {
        None => {
            let mut s = target.into_os_string();
            s.push(".");
            s.push(default_ext);
            target = PathBuf::from(s);
            Ok(target)
        }
        Some(ext) if allowed.iter().any(|a| ext.eq_ignore_ascii_case(a)) => Ok(target),
        Some(_) => Err(err_msg.to_string()),
    }
}
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use tauri::{AppHandle, Emitter, Manager, State};

// ---------------------------------------------------------------------------------------
// State and caches
//
// Lock order: the store lock and the cache lock are never held at the same time. Neither is
// ever held across SIFT / alignment / PNG encoding / file decoding, so a slow or failing
// alignment cannot block other commands.
// ---------------------------------------------------------------------------------------

/// One finished inspection, as the user is looking at it. Keeps the decoded capture so
/// manual alignment and report export never have to re-read "the latest inspection".
pub struct CachedInspection {
    pub profile: BoardProfile,
    pub golden: Arc<ThermalFrame>,
    pub uut: Arc<ThermalFrame>,
    pub aligned: AlignmentResult,
    pub report: AnalysisReport,
}

type Key = (String, BoardSide);

struct GoldenEntry {
    blob: String,
    emissivity_bits: Option<u32>,
    frame: Arc<ThermalFrame>,
}

/// Inspection results and decoded references, both keyed by (board id, side).
#[derive(Default)]
pub struct Caches {
    inspections: HashMap<Key, Arc<CachedInspection>>,
    goldens: HashMap<Key, GoldenEntry>,
    /// Bumped on every purge of a board. A command that started before a purge must not
    /// store its (now stale) result afterwards.
    generations: HashMap<String, u64>,
}

impl Caches {
    fn generation(&self, profile_id: &str) -> u64 {
        self.generations.get(profile_id).copied().unwrap_or(0)
    }

    fn bump(&mut self, profile_id: &str) {
        *self.generations.entry(profile_id.to_string()).or_insert(0) += 1;
    }

    /// Drops everything cached for a board (delete, import over it).
    pub fn purge_profile(&mut self, profile_id: &str) {
        self.inspections.retain(|k, _| k.0 != profile_id);
        self.goldens.retain(|k, _| k.0 != profile_id);
        self.bump(profile_id);
    }

    /// Drops everything cached for one side of a board (new reference uploaded).
    pub fn purge_side(&mut self, profile_id: &str, side: BoardSide) {
        let key = (profile_id.to_string(), side);
        self.inspections.remove(&key);
        self.goldens.remove(&key);
        self.bump(profile_id);
    }

    fn put_inspection(&mut self, generation: u64, side: BoardSide, c: CachedInspection) {
        let id = c.profile.id.clone();
        if self.generation(&id) == generation {
            self.inspections.insert((id, side), Arc::new(c));
        }
    }
}

struct WatchHandle {
    watcher: Option<RecommendedWatcher>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Drop for WatchHandle {
    /// Stops event delivery, then waits for the settle thread (it exits within ~50 ms).
    fn drop(&mut self) {
        self.watcher.take();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

struct CameraWatchHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Drop for CameraWatchHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

struct AppState {
    store: Mutex<Store>,
    cache: Mutex<Caches>,
    watch: Mutex<Option<WatchHandle>>,
    camera_watch: Mutex<Option<CameraWatchHandle>>,
    data_dir: PathBuf,
    themes_dir: PathBuf,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn side_word(side: BoardSide) -> &'static str {
    match side {
        BoardSide::Front => "front",
        BoardSide::Back => "back",
    }
}

fn err_text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Board profile plus its decoded reference for `side`, cached by blob file name so live
/// scoring does not re-read and re-decode the reference for every frame.
fn load_golden(
    state: &AppState,
    profile_id: &str,
    side: BoardSide,
) -> Result<(ProfileRecord, Arc<ThermalFrame>), String> {
    let (rec, path, blob) = {
        let store = lock(&state.store);
        let rec = store.get_profile(profile_id).map_err(err_text)?;
        let blob = match side {
            BoardSide::Front => rec.golden_front_file.clone(),
            BoardSide::Back => rec.golden_back_file.clone(),
        }
        .ok_or_else(|| format!("This board has no {} reference yet", side_word(side)))?;
        let path = store.blob_path(&blob).map_err(err_text)?;
        (rec, path, blob)
    };
    let emissivity_bits = rec.profile.emissivity_override.map(f32::to_bits);
    let key = (profile_id.to_string(), side);
    let generation = {
        let cache = lock(&state.cache);
        if let Some(e) = cache.goldens.get(&key)
            && e.blob == blob
            && e.emissivity_bits == emissivity_bits
        {
            return Ok((rec, e.frame.clone()));
        }
        cache.generation(profile_id)
    };
    let bytes = read_capture_file(&path).map_err(err_text)?;
    let frame = Arc::new(
        decode_flir_rjpeg_bytes(&bytes, blob.clone(), rec.profile.emissivity_override)
            .map_err(err_text)?,
    );
    {
        let mut cache = lock(&state.cache);
        if cache.generation(profile_id) == generation {
            cache.goldens.insert(
                key,
                GoldenEntry {
                    blob,
                    emissivity_bits,
                    frame: frame.clone(),
                },
            );
        }
    }
    Ok((rec, frame))
}

// ---------------------------------------------------------------------------------------
// Payloads
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct GoldenPreviewPayload {
    pub record: ProfileRecord,
    pub side: BoardSide,
    pub clean_rgb_url: String,
    pub thermal_url: String,
    pub wireframe_url: String,
    pub min_c: f32,
    pub max_c: f32,
    pub median_c: f32,
    pub p95_c: f32,
    pub camera_model: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InspectionPayload {
    pub report: AnalysisReport,
    /// Heat blend on the aligned capture, without boxes, labels or ROI (the UI draws those).
    pub blend_url: String,
    pub delta_map_url: String,
    pub uut_thermal_url: String,
    pub golden_thermal_url: String,
    pub uut_fov_rgb_url: String,
    pub golden_fov_rgb_url: String,
    pub thermal_width: usize,
    pub thermal_height: usize,
    pub aligned_uut_temp_c: Vec<f32>,
    pub golden_temp_c: Vec<f32>,
    pub env_delta_map: Vec<f32>,
    pub t_min: f32,
    pub t_max: f32,
    /// `CameraInfo` model of the capture and of the reference, so the UI can warn when they
    /// were taken with different capture methods.
    pub uut_camera_model: String,
    pub golden_camera_model: String,
    /// True when the requested Handheld mode was replaced by Stand because a calibrated video
    /// capture (no visible-light photo) is involved.
    pub forced_stand: bool,
}

fn to_data_url_rgb(img: &image::RgbImage) -> Result<String, String> {
    let bytes = encode_rgb_png_bytes(img).map_err(err_text)?;
    Ok(format!("data:image/png;base64,{}", B64.encode(bytes)))
}

fn to_data_url_rgba(img: &image::RgbaImage) -> Result<String, String> {
    let bytes = encode_rgba_png_bytes(img).map_err(err_text)?;
    Ok(format!("data:image/png;base64,{}", B64.encode(bytes)))
}

pub fn build_golden_payload(
    record: ProfileRecord,
    side: BoardSide,
    frame: &ThermalFrame,
) -> Result<GoldenPreviewPayload, String> {
    let (min_c, max_c, median_c, p95_c) = frame.summary_stats();
    let (fov_w, fov_h) = cap_dimensions(frame.visual_rgb.width(), frame.visual_rgb.height(), 960);
    let fov_rgb = frame.extract_thermal_fov_rgb(record.profile.parallax_offset, fov_w, fov_h);
    let scale = recommended_render_scale(frame.thermal_width, frame.thermal_height);
    let thermal_img = render_thermal_image(
        &frame.temp_c,
        frame.thermal_width,
        frame.thermal_height,
        min_c,
        max_c,
        scale,
    );
    let wireframe = render_edge_wireframe_rgba(&fov_rgb);

    Ok(GoldenPreviewPayload {
        record,
        side,
        clean_rgb_url: to_data_url_rgb(&fov_rgb)?,
        thermal_url: to_data_url_rgb(&thermal_img)?,
        wireframe_url: to_data_url_rgba(&wireframe)?,
        min_c,
        max_c,
        median_c,
        p95_c,
        camera_model: frame.calibration.camera_model.clone(),
    })
}

pub fn build_inspection_payload(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    aligned: &AlignmentResult,
    report: &AnalysisReport,
    forced_stand: bool,
) -> Result<InspectionPayload, String> {
    let w = golden.thermal_width;
    let h = golden.thermal_height;
    let t_min = report.stats.gold_min_c.min(report.stats.uut_min_c).min(20.0);
    let t_max = report.stats.gold_max_c.max(report.stats.uut_max_c).max(40.0);

    let scale = recommended_render_scale(w, h);
    let gold_img = render_thermal_image(&golden.temp_c, w, h, t_min, t_max, scale);
    let uut_img = render_thermal_image(&aligned.aligned_uut_temp_c, w, h, t_min, t_max, scale);
    let delta_img = render_delta_image(&report.env_delta_map, w, h, 20.0, scale);
    let blend_img = render_heat_blend_rgb(&aligned.aligned_uut_fov_rgb, report, w, h);

    Ok(InspectionPayload {
        report: report.clone(),
        blend_url: to_data_url_rgb(&blend_img)?,
        delta_map_url: to_data_url_rgb(&delta_img)?,
        uut_thermal_url: to_data_url_rgb(&uut_img)?,
        golden_thermal_url: to_data_url_rgb(&gold_img)?,
        uut_fov_rgb_url: to_data_url_rgb(&aligned.aligned_uut_fov_rgb)?,
        golden_fov_rgb_url: to_data_url_rgb(&aligned.golden_fov_rgb)?,
        thermal_width: w,
        thermal_height: h,
        aligned_uut_temp_c: aligned.aligned_uut_temp_c.clone(),
        golden_temp_c: golden.temp_c.clone(),
        env_delta_map: report.env_delta_map.clone(),
        t_min,
        t_max,
        uut_camera_model: uut.calibration.camera_model.clone(),
        golden_camera_model: golden.calibration.camera_model.clone(),
        forced_stand,
    })
}

/// True for captures made by calibrated video capture (`cb_core::uvc`): thermal only, no
/// visible-light photo.
pub fn is_calibrated_video(frame: &ThermalFrame) -> bool {
    frame.calibration.camera_model == UVC_CALIBRATED_CAMERA_MODEL
}

/// The alignment mode actually used: calibrated video captures carry no visible-light photo, so
/// feature matching may not lock and only `Fixed` has the thermal-only fallback.
pub fn effective_mode(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    requested: AlignmentMode,
) -> AlignmentMode {
    if is_calibrated_video(golden) || is_calibrated_video(uut) {
        AlignmentMode::Fixed
    } else {
        requested
    }
}

/// Aligns `uut` to `golden` and analyses the result. Pure compute, no locks.
pub fn compute_inspection(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    profile: &BoardProfile,
    side: BoardSide,
    mode: AlignmentMode,
    allow_poor_match: bool,
) -> Result<(AlignmentResult, AnalysisReport), String> {
    let aligned =
        align_to_golden_with(golden, uut, profile, Some(mode), allow_poor_match).map_err(err_text)?;
    let report = analyze_aligned_board(
        golden,
        &uut.source_name,
        &aligned.aligned_uut_temp_c,
        aligned.quality.clone(),
        side,
        profile,
    );
    Ok((aligned, report))
}

// ---------------------------------------------------------------------------------------
// Commands. Heavy ones use `async` so Tauri runs them on its thread pool, not the main
// thread (a sync command blocks the window).
// ---------------------------------------------------------------------------------------

#[tauri::command]
fn list_profiles(state: State<'_, AppState>) -> Result<Vec<ProfileRecord>, String> {
    lock(&state.store).list_profiles().map_err(err_text)
}

#[tauri::command]
fn save_profile(
    profile: BoardProfile,
    state: State<'_, AppState>,
) -> Result<ProfileRecord, String> {
    lock(&state.store).upsert_profile(&profile).map_err(err_text)
}

#[tauri::command]
fn delete_profile(id: String, state: State<'_, AppState>) -> Result<(), String> {
    let res = lock(&state.store).delete_profile(&id).map_err(err_text);
    lock(&state.cache).purge_profile(&id);
    res
}

#[tauri::command(async)]
fn upload_golden_from_path(
    profile_id: String,
    side: BoardSide,
    file_path: String,
    state: State<'_, AppState>,
) -> Result<GoldenPreviewPayload, String> {
    let bytes = read_capture_file(Path::new(&file_path)).map_err(err_text)?;
    let (record, frame) = lock(&state.store)
        .set_golden_rjpeg(&profile_id, side, &bytes)
        .map_err(err_text)?;
    let frame = Arc::new(frame);
    {
        let mut cache = lock(&state.cache);
        cache.purge_side(&profile_id, side);
        let blob = match side {
            BoardSide::Front => record.golden_front_file.clone(),
            BoardSide::Back => record.golden_back_file.clone(),
        };
        if let Some(blob) = blob {
            cache.goldens.insert(
                (profile_id.clone(), side),
                GoldenEntry {
                    blob,
                    emissivity_bits: record.profile.emissivity_override.map(f32::to_bits),
                    frame: frame.clone(),
                },
            );
        }
    }
    build_golden_payload(record, side, &frame)
}

#[tauri::command(async)]
fn get_golden_preview(
    profile_id: String,
    side: BoardSide,
    state: State<'_, AppState>,
) -> Result<GoldenPreviewPayload, String> {
    let (record, frame) = load_golden(&state, &profile_id, side)?;
    build_golden_payload(record, side, &frame)
}

#[tauri::command(async)]
fn run_inspection_from_path(
    profile_id: String,
    side: BoardSide,
    mode: AlignmentMode,
    file_path: String,
    // The user saw the poor-match warning for this file and chose to proceed.
    allow_poor_match: Option<bool>,
    state: State<'_, AppState>,
) -> Result<InspectionPayload, String> {
    let uut_bytes = read_capture_file(Path::new(&file_path)).map_err(err_text)?;
    let src_name = PathBuf::from(&file_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("uut.jpg")
        .to_string();

    let generation = lock(&state.cache).generation(&profile_id);
    let (rec, golden) = load_golden(&state, &profile_id, side)?;
    let profile = rec.profile;

    let uut = Arc::new(
        decode_flir_rjpeg_bytes(&uut_bytes, src_name, profile.emissivity_override)
            .map_err(err_text)?,
    );
    let used = effective_mode(&golden, &uut, mode);
    let (aligned, report) = compute_inspection(
        &golden,
        &uut,
        &profile,
        side,
        used,
        allow_poor_match.unwrap_or(false),
    )?;

    lock(&state.store)
        .save_inspection(&profile_id, side, used, &uut_bytes, &report)
        .map_err(err_text)?;

    let payload = build_inspection_payload(&golden, &uut, &aligned, &report, used != mode)?;
    lock(&state.cache).put_inspection(
        generation,
        side,
        CachedInspection {
            profile,
            golden,
            uut,
            aligned,
            report,
        },
    );
    Ok(payload)
}

#[tauri::command(async)]
fn run_manual_alignment(
    profile_id: String,
    side: BoardSide,
    uut_pts_norm: [(f32, f32); 4],
    gold_pts_norm: [(f32, f32); 4],
    state: State<'_, AppState>,
) -> Result<InspectionPayload, String> {
    let (cached, generation) = {
        let cache = lock(&state.cache);
        (
            cache.inspections.get(&(profile_id.clone(), side)).cloned(),
            cache.generation(&profile_id),
        )
    };
    let cached = cached.ok_or_else(|| {
        format!(
            "There is no {} capture to align. Choose a capture first",
            side_word(side)
        )
    })?;

    let aligned = align_with_manual_points(
        &cached.golden,
        &cached.uut,
        &cached.profile,
        uut_pts_norm,
        gold_pts_norm,
    )
    .map_err(err_text)?;
    let report = analyze_aligned_board(
        &cached.golden,
        &cached.uut.source_name,
        &aligned.aligned_uut_temp_c,
        aligned.quality.clone(),
        side,
        &cached.profile,
    );
    let payload = build_inspection_payload(&cached.golden, &cached.uut, &aligned, &report, false)?;
    lock(&state.cache).put_inspection(
        generation,
        side,
        CachedInspection {
            profile: cached.profile.clone(),
            golden: cached.golden.clone(),
            uut: cached.uut.clone(),
            aligned,
            report,
        },
    );
    Ok(payload)
}

#[tauri::command]
fn correlate_sides(
    front_report: AnalysisReport,
    back_report: AnalysisReport,
) -> Vec<ThroughBoardMatch> {
    correlate_front_back(&front_report, &back_report, 0.15)
}

#[tauri::command(async)]
fn export_html_report(
    profile_id: String,
    side: BoardSide,
    out_dir: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let cached = lock(&state.cache)
        .inspections
        .get(&(profile_id, side))
        .cloned()
        .ok_or_else(|| "Choose a capture before exporting a report".to_string())?;
    let out_path = PathBuf::from(&out_dir);
    write_comparison_report_html(
        &out_path,
        &cached.golden,
        &cached.aligned.aligned_uut_temp_c,
        &cached.aligned.aligned_uut_fov_rgb,
        &cached.report,
        &cached.profile,
    )
    .map_err(err_text)?;
    Ok(out_path.join("report.html").display().to_string())
}

#[tauri::command(async)]
fn export_profile_bundle(
    profile_id: String,
    out_path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let written = lock(&state.store)
        .export_profile_bundle(&profile_id, &out_path)
        .map_err(err_text)?;
    Ok(written.display().to_string())
}

#[tauri::command(async)]
fn import_profile_bundle(
    bundle_path: String,
    state: State<'_, AppState>,
) -> Result<ProfileRecord, String> {
    let rec = lock(&state.store)
        .import_profile_bundle(&bundle_path)
        .map_err(err_text);
    // An import can overwrite an existing board: drop whatever was cached for it.
    if let Ok(rec) = &rec {
        lock(&state.cache).purge_profile(&rec.profile.id);
    }
    rec
}

#[tauri::command(async)]
fn score_live_frame_b64(
    profile_id: String,
    side: BoardSide,
    mode: AlignmentMode,
    jpeg_b64: String,
    state: State<'_, AppState>,
) -> Result<LiveAlignmentScore, String> {
    if jpeg_b64.len() > 16 * 1024 * 1024 {
        return Err("live frame payload exceeds size limit".into());
    }
    let raw_b64 = jpeg_b64.split(',').next_back().unwrap_or(&jpeg_b64);
    let img_bytes = B64.decode(raw_b64).map_err(err_text)?;
    let (rec, golden) = load_golden(&state, &profile_id, side)?;
    score_live_frame(&golden, &img_bytes, &rec.profile, mode).map_err(err_text)
}

#[tauri::command(async)]
fn start_watch_folder(
    folder_path: String,
    app_handle: AppHandle,
    state: State<'_, AppState>,
) -> Result<watch::FolderSummary, String> {
    let path = PathBuf::from(&folder_path);
    if !path.is_dir() {
        return Err(format!("Not a folder: {folder_path}"));
    }
    let summary = watch::scan_folder(&path);
    let (tx, rx) = channel::<PathBuf>();
    let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        if let Ok(event) = res
            && matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_))
        {
            for p in event.paths {
                let _ = tx.send(p);
            }
        }
    })
    .map_err(err_text)?;
    watcher
        .watch(&path, RecursiveMode::NonRecursive)
        .map_err(err_text)?;

    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let join = std::thread::Builder::new()
        .name("cb-watch".into())
        .spawn(move || {
            watch::run_loop(
                rx,
                &stop2,
                |p| {
                    let _ = app_handle.emit("flir-file-detected", p.display().to_string());
                },
                watch::QUIET,
            );
        })
        .map_err(err_text)?;

    let new = WatchHandle {
        watcher: Some(watcher),
        stop,
        join: Some(join),
    };
    let old = lock(&state.watch).replace(new);
    drop(old); // joins the previous settle thread, outside the lock
    Ok(summary)
}

#[tauri::command(async)]
fn stop_watch_folder(state: State<'_, AppState>) -> Result<(), String> {
    let old = lock(&state.watch).take();
    drop(old);
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportedCameraCapture {
    pub local_path: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub camera_model: String,
    pub thermal_width: usize,
    pub thermal_height: usize,
    /// Calibrated video capture only: frames averaged and the share of valid pixels that hit the
    /// bottom / top of the entered scale (clipped readings).
    pub frames_averaged: Option<usize>,
    pub clipped_low_pct: Option<f32>,
    pub clipped_high_pct: Option<f32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CameraCaptureEvent {
    pub device_id: String,
    pub object_id: String,
    pub file_name: String,
    pub local_path: String,
    pub size_bytes: u64,
    pub camera_model: String,
}

fn write_exact_capture(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let parent = path.parent().ok_or("Invalid destination path")?;
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent).map_err(err_text)?;
    }
    let stem = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Invalid destination filename")?;
    let tmp = unique_tmp_path(parent, stem);
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err_text(e));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err_text(e));
    }
    Ok(path.to_path_buf())
}

fn download_and_validate_capture(
    device_id: &str,
    object_id: &str,
    file_name: &str,
    imports_dir: &Path,
    save_to_path: Option<&Path>,
) -> Result<ImportedCameraCapture, String> {
    let bytes = cb_camera::read_capture_bytes(device_id, object_id).map_err(err_text)?;
    let frame = decode_flir_rjpeg_bytes(&bytes, file_name.to_string(), None).map_err(err_text)?;
    let local_path = match save_to_path {
        Some(target) => {
            let validated = validate_save_extension(
                target,
                &["jpg", "jpeg", "fff"],
                "jpg",
                "Radiometric captures must be saved as .jpg, .jpeg, or .fff.",
            )?;
            write_exact_capture(&validated, &bytes)?
        }
        None => cb_camera::write_unique_capture(imports_dir, file_name, &bytes).map_err(err_text)?,
    };
    Ok(ImportedCameraCapture {
        local_path: local_path.display().to_string(),
        file_name: file_name.to_string(),
        size_bytes: bytes.len() as u64,
        camera_model: frame.calibration.camera_model,
        thermal_width: frame.thermal_width,
        thermal_height: frame.thermal_height,
        frames_averaged: None,
        clipped_low_pct: None,
        clipped_high_pct: None,
    })
}

#[tauri::command(async)]
fn list_flir_cameras() -> Result<Vec<cb_camera::CameraDeviceInfo>, String> {
    cb_camera::list_cameras().map_err(err_text)
}

#[tauri::command(async)]
fn list_flir_camera_captures(
    device_id: String,
    limit: Option<usize>,
) -> Result<Vec<cb_camera::CameraCaptureItem>, String> {
    cb_camera::list_captures(&device_id, limit).map_err(err_text)
}

#[tauri::command(async)]
fn import_flir_camera_capture(
    device_id: String,
    object_id: String,
    file_name: String,
    save_to_path: Option<String>,
    state: State<'_, AppState>,
) -> Result<ImportedCameraCapture, String> {
    let imports_dir = state.data_dir.join("camera-imports");
    let target = save_to_path.as_deref().map(Path::new);
    download_and_validate_capture(&device_id, &object_id, &file_name, &imports_dir, target)
}

#[tauri::command(async)]
fn trigger_flir_camera_capture(device_id: String) -> Result<(), String> {
    cb_camera::trigger_remote_capture(&device_id).map_err(err_text)
}

fn sleep_checking_stop(stop: &AtomicBool, total: std::time::Duration) -> bool {
    let step = std::time::Duration::from_millis(50);
    let mut elapsed = std::time::Duration::ZERO;
    while elapsed < total {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let d = step.min(total - elapsed);
        std::thread::sleep(d);
        elapsed += d;
    }
    stop.load(Ordering::Relaxed)
}

#[tauri::command(async)]
fn start_camera_watch(
    device_id: String,
    app_handle: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let imports_dir = state.data_dir.join("camera-imports");
    let initial = cb_camera::list_captures(&device_id, None).map_err(err_text)?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();

    let join = std::thread::Builder::new()
        .name("cb-camera-watch".into())
        .spawn(move || {
            let mut active_device_id = device_id;
            let mut tracker = cb_camera::CaptureDiffTracker::new();
            tracker.seed(&initial);
            let mut retries: HashMap<String, u8> = HashMap::new();

            while !sleep_checking_stop(&stop2, std::time::Duration::from_millis(750)) {
                let items = match cb_camera::list_captures(&active_device_id, None) {
                    Ok(v) => v,
                    Err(_) => {
                        if let Ok(cams) = cb_camera::list_cameras()
                            && let Some(flir) = cams.into_iter().find(|c| c.is_flir)
                            && flir.device_id != active_device_id
                        {
                            active_device_id = flir.device_id;
                            continue;
                        }
                        if sleep_checking_stop(&stop2, std::time::Duration::from_millis(750)) {
                            break;
                        }
                        continue;
                    }
                };
                for item in tracker.update(&items) {
                    if stop2.load(Ordering::Relaxed) {
                        break;
                    }
                    match download_and_validate_capture(
                        &active_device_id,
                        &item.object_id,
                        &item.file_name,
                        &imports_dir,
                        None,
                    ) {
                        Ok(imported) => {
                            retries.remove(&item.object_id);
                            tracker.mark_handled(&item);
                            let _ = app_handle.emit(
                                "flir-camera-capture",
                                CameraCaptureEvent {
                                    device_id: active_device_id.clone(),
                                    object_id: item.object_id,
                                    file_name: imported.file_name,
                                    local_path: imported.local_path,
                                    size_bytes: imported.size_bytes,
                                    camera_model: imported.camera_model,
                                },
                            );
                        }
                        Err(_) => {
                            let tries = retries.entry(item.object_id.clone()).or_insert(0);
                            *tries += 1;
                            if *tries >= 3 {
                                retries.remove(&item.object_id);
                                tracker.mark_handled(&item);
                            }
                        }
                    }
                }
            }
        })
        .map_err(err_text)?;

    let old = lock(&state.camera_watch).replace(CameraWatchHandle {
        stop,
        join: Some(join),
    });
    drop(old);
    Ok(())
}

#[tauri::command(async)]
fn stop_camera_watch(state: State<'_, AppState>) -> Result<(), String> {
    let old = lock(&state.camera_watch).take();
    drop(old);
    Ok(())
}

#[tauri::command(async)]
fn capture_calibrated_uvc(
    frames_b64: Vec<String>,
    t_min_c: f32,
    t_max_c: f32,
    mask_hud: bool,
    stem: String,
    save_to_path: Option<String>,
    state: State<'_, AppState>,
) -> Result<ImportedCameraCapture, String> {
    if frames_b64.is_empty() || frames_b64.len() > 16 {
        return Err("Expected 1..=16 UVC frames.".into());
    }
    let total_b64: usize = frames_b64.iter().map(|s| s.len()).sum();
    if total_b64 > MAX_SNAPSHOT_B64_BYTES {
        return Err("UVC frame burst exceeds size limit.".into());
    }
    let mut frames = Vec::with_capacity(frames_b64.len());
    for f in &frames_b64 {
        let raw_b64 = f.split(',').next_back().unwrap_or(f);
        frames.push(B64.decode(raw_b64.trim()).map_err(err_text)?);
    }

    let cfg = UvcCalibrationConfig {
        t_min_c,
        t_max_c,
        mask_flir_c5_hud: mask_hud,
        target_width: 160,
        target_height: 120,
    };
    let out = build_calibrated_uvc_fff(&frames, &cfg).map_err(err_text)?;
    let clean_stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let file_name = format!(
        "{}.fff",
        if clean_stem.trim_matches('-').is_empty() {
            "uvc-capture"
        } else {
            clean_stem.trim_matches('-')
        }
    );

    let frame = decode_flir_rjpeg_bytes(&out.fff_bytes, file_name.clone(), None).map_err(err_text)?;
    let local_path = match save_to_path {
        Some(p) => {
            let target = validate_save_extension(
                Path::new(&p),
                &["fff"],
                "fff",
                "Calibrated captures must be saved as .fff.",
            )?;
            write_exact_capture(&target, &out.fff_bytes)?
        }
        None => cb_camera::write_unique_capture(
            &state.data_dir.join("camera-imports"),
            &file_name,
            &out.fff_bytes,
        )
        .map_err(err_text)?,
    };

    Ok(ImportedCameraCapture {
        local_path: local_path.display().to_string(),
        file_name,
        size_bytes: out.fff_bytes.len() as u64,
        camera_model: frame.calibration.camera_model,
        thermal_width: frame.thermal_width,
        thermal_height: frame.thermal_height,
        frames_averaged: Some(out.frames_averaged),
        clipped_low_pct: Some(out.clipped_low_pct),
        clipped_high_pct: Some(out.clipped_high_pct),
    })
}

#[tauri::command(async)]
fn list_inspections(
    profile_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<InspectionRecord>, String> {
    lock(&state.store)
        .list_inspections(&profile_id, 25)
        .map_err(err_text)
}

#[tauri::command]
fn list_themes(state: State<'_, AppState>) -> themes::ThemeList {
    themes::list_themes_in(&state.themes_dir)
}

#[tauri::command(async)]
fn install_theme(file_path: String, state: State<'_, AppState>) -> Result<themes::ThemeDef, String> {
    themes::install_theme_in(&state.themes_dir, std::path::Path::new(&file_path))
}

#[tauri::command(async)]
fn remove_theme(id: String, state: State<'_, AppState>) -> Result<(), String> {
    themes::remove_theme_in(&state.themes_dir, &id)
}

#[tauri::command(async)]
fn export_theme(theme: themes::ThemeDef, out_path: String) -> Result<String, String> {
    themes::export_theme_to(&theme, std::path::Path::new(&out_path))
        .map(|p| p.display().to_string())
}

#[tauri::command]
fn open_manual(locale: String, app: AppHandle) -> Result<String, String> {
    let filename = if locale == "ru" {
        "user-manual.ru.html"
    } else {
        "user-manual.html"
    };
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(res) = app.path().resource_dir() {
        candidates.push(res.join("manual").join(filename));
    }
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
        candidates.push(exe_dir.join("manual").join(filename));
    }
    #[cfg(debug_assertions)]
    {
        candidates.push(PathBuf::from("docs").join(filename));
        candidates.push(PathBuf::from("../../docs").join(filename));
        candidates.push(PathBuf::from("../../../docs").join(filename));
    }
    let path = candidates
        .into_iter()
        .find(|p| p.exists())
        .ok_or_else(|| "User manual file was not found.".to_string())?
        .canonicalize()
        .map_err(err_text)?;
    if !path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("html"))
    {
        return Err("Invalid manual file type.".to_string());
    }
    let raw = path.display().to_string();
    let clean = raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string();

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new(updater::system_rundll32_path())
            .creation_flags(CREATE_NO_WINDOW)
            .args(["url.dll,FileProtocolHandler", &clean])
            .spawn()
            .map_err(err_text)?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&clean)
            .spawn()
            .map_err(err_text)?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&clean)
            .spawn()
            .map_err(err_text)?;
    }

    Ok(clean)
}

#[tauri::command]
fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
async fn check_for_updates(app: AppHandle) -> Result<updater::UpdateCheckResult, String> {
    let ver = app.package_info().version.to_string();
    updater::check_latest_release(&ver).await
}

#[tauri::command]
fn open_release_url(url: String) -> Result<(), String> {
    updater::open_release_url(&url)
}

const MAX_SNAPSHOT_B64_BYTES: usize = 32 * 1024 * 1024;
const MAX_SNAPSHOT_RAW_BYTES: usize = 24 * 1024 * 1024;

/// Validates, optionally transcodes, and atomically writes a PNG/JPEG snapshot to `out_path`.
pub fn save_snapshot_bytes(data_url_b64: &str, out_path: &Path) -> Result<PathBuf, String> {
    if data_url_b64.is_empty() || data_url_b64.len() > MAX_SNAPSHOT_B64_BYTES {
        return Err("Snapshot payload is empty or exceeds size limit.".into());
    }

    let mut target = out_path.to_path_buf();
    let ext = match target.extension().and_then(|e| e.to_str()) {
        None => {
            let mut s = target.into_os_string();
            s.push(".png");
            target = PathBuf::from(s);
            "png".to_string()
        }
        Some(e) if e.eq_ignore_ascii_case("png") => "png".to_string(),
        Some(e) if e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg") => {
            "jpg".to_string()
        }
        Some(_) => return Err("Snapshots must be saved as .png, .jpg, or .jpeg.".into()),
    };

    let raw_b64 = data_url_b64.split(',').next_back().unwrap_or(data_url_b64);
    let bytes = B64.decode(raw_b64.trim()).map_err(err_text)?;
    if bytes.is_empty() || bytes.len() > MAX_SNAPSHOT_RAW_BYTES {
        return Err("Decoded snapshot is empty or exceeds 24 MiB limit.".into());
    }

    let is_png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    let is_jpeg = bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    if !is_png && !is_jpeg {
        return Err("Snapshot data is not a valid PNG or JPEG image.".into());
    }

    let out_bytes = if (ext == "png" && is_png) || (ext == "jpg" && is_jpeg) {
        bytes
    } else {
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(256 * 1024 * 1024);
        let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(err_text)?;
        reader.limits(limits);
        let rgb = reader.decode().map_err(err_text)?.to_rgb8();
        if ext == "png" {
            encode_rgb_png_bytes(&rgb).map_err(err_text)?
        } else {
            let mut buf = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 92)
                .encode_image(&rgb)
                .map_err(err_text)?;
            buf
        }
    };

    let parent = target.parent().ok_or("Invalid destination path")?;
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent).map_err(err_text)?;
    }
    let stem = target
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Invalid destination filename")?;
    let tmp = unique_tmp_path(parent, stem);
    if let Err(e) = std::fs::write(&tmp, &out_bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err_text(e));
    }
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err_text(e));
    }
    Ok(target)
}

#[tauri::command(async)]
fn save_snapshot_b64(data_url_b64: String, out_path: String) -> Result<String, String> {
    let written = save_snapshot_bytes(&data_url_b64, Path::new(&out_path))?;
    Ok(written.display().to_string())
}

fn resolve_data_dir_from(
    env_override: Option<PathBuf>,
    exe_dir: Option<&Path>,
    app_local: Option<PathBuf>,
) -> PathBuf {
    if let Some(dir) = env_override.filter(|p| !p.as_os_str().is_empty()) {
        return dir;
    }
    if let Some(ed) = exe_dir
        && (ed.join("portable.txt").exists()
            || ed.join("cb-analyzer-portable").exists()
            || ed.join("data").join("cb_analyzer.db").exists())
    {
        return ed.join("data");
    }
    if let Some(dir) = app_local {
        return dir;
    }
    exe_dir
        .map(|d| d.join("data"))
        .unwrap_or_else(|| PathBuf::from("cb-analyzer-data"))
}

fn resolve_data_dir(app: &AppHandle) -> PathBuf {
    let env_override = std::env::var_os("CB_ANALYZER_DATA_DIR").map(PathBuf::from);
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let app_local = app.path().app_local_data_dir().ok();
    resolve_data_dir_from(env_override, exe_dir.as_deref(), app_local)
}

fn seed_bundled_themes_from(src_dirs: &[PathBuf], themes_dir: &Path) {
    if themes_dir.exists() {
        return;
    }
    if std::fs::create_dir_all(themes_dir).is_err() {
        return;
    }
    for dir in src_dirs {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.filter_map(Result::ok) {
            let p = entry.path();
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case(themes::EXTENSION))
            {
                let _ = themes::install_theme_in(themes_dir, &p);
            }
        }
    }
}

fn seed_bundled_themes(app: &AppHandle, themes_dir: &Path) {
    let mut src_dirs = Vec::new();
    if let Ok(res) = app.path().resource_dir() {
        src_dirs.push(res.join("themes"));
    }
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
        src_dirs.push(exe_dir.join("themes"));
    }
    #[cfg(debug_assertions)]
    {
        src_dirs.push(PathBuf::from("themes"));
        src_dirs.push(PathBuf::from("../../themes"));
        src_dirs.push(PathBuf::from("../../../themes"));
    }
    seed_bundled_themes_from(&src_dirs, themes_dir);
}

#[cfg(debug_assertions)]
fn preload_default_profile_if_empty(store: &Store) {
    if !store.list_profiles().map(|v| v.is_empty()).unwrap_or(false) {
        return;
    }
    let candidates = [
        PathBuf::from("raw-data"),
        PathBuf::from("../../raw-data"),
        PathBuf::from("../../../raw-data"),
    ];
    let Some(raw_dir) = candidates
        .into_iter()
        .find(|d| d.join("FLIR0024.jpg").exists() && d.join("FLIR0026.jpg").exists())
    else {
        return;
    };

    let profile = BoardProfile {
        id: "default-flir-c5-pcb".into(),
        name: "Default PCB (FLIR C5)".into(),
        revision: "Rev A".into(),
        // Tight ROI excluding top desk/cable strip & bottom shiny metal frame
        board_roi: RectNorm {
            x: 0.08,
            y: 0.21,
            w: 0.87,
            h: 0.63,
        },
        ..Default::default()
    };

    if let (Ok(f24), Ok(f26)) = (
        std::fs::read(raw_dir.join("FLIR0024.jpg")),
        std::fs::read(raw_dir.join("FLIR0026.jpg")),
    ) {
        let _ = store.upsert_profile(&profile);
        let _ = store.set_golden_rjpeg(&profile.id, BoardSide::Front, &f24);
        let _ = store.set_golden_rjpeg(&profile.id, BoardSide::Back, &f26);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = resolve_data_dir(app.handle());
            let themes_dir = data_dir.join("themes");
            seed_bundled_themes(app.handle(), &themes_dir);
            let store = Store::open(&data_dir)?;
            #[cfg(debug_assertions)]
            preload_default_profile_if_empty(&store);
            app.manage(AppState {
                store: Mutex::new(store),
                cache: Mutex::new(Caches::default()),
                watch: Mutex::new(None),
                camera_watch: Mutex::new(None),
                data_dir,
                themes_dir,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_profiles,
            save_profile,
            delete_profile,
            upload_golden_from_path,
            get_golden_preview,
            run_inspection_from_path,
            run_manual_alignment,
            correlate_sides,
            export_html_report,
            export_profile_bundle,
            import_profile_bundle,
            score_live_frame_b64,
            start_watch_folder,
            stop_watch_folder,
            list_flir_cameras,
            list_flir_camera_captures,
            import_flir_camera_capture,
            trigger_flir_camera_capture,
            start_camera_watch,
            stop_camera_watch,
            capture_calibrated_uvc,
            list_inspections,
            list_themes,
            install_theme,
            remove_theme,
            export_theme,
            open_manual,
            app_version,
            check_for_updates,
            open_release_url,
            save_snapshot_b64,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "cbdesktop-test-{}-{}-{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn calibrated_video_captures_force_stand_alignment() {
        let (w, h) = (16usize, 12usize);
        let fff = cb_core::encode_calibrated_fff_bytes(
            &vec![30.0f32; w * h],
            w,
            h,
            UVC_CALIBRATED_CAMERA_MODEL,
        )
        .unwrap();
        let cal = decode_flir_rjpeg_bytes(&fff, "uvc.fff".into(), None).unwrap();
        assert!(is_calibrated_video(&cal));

        let other =
            cb_core::encode_calibrated_fff_bytes(&vec![30.0f32; w * h], w, h, "FLIR C5").unwrap();
        let rjpeg_like = decode_flir_rjpeg_bytes(&other, "FLIR0001.fff".into(), None).unwrap();
        assert!(!is_calibrated_video(&rjpeg_like));

        assert_eq!(
            effective_mode(&rjpeg_like, &cal, AlignmentMode::Handheld),
            AlignmentMode::Fixed
        );
        assert_eq!(
            effective_mode(&cal, &rjpeg_like, AlignmentMode::Handheld),
            AlignmentMode::Fixed
        );
        assert_eq!(
            effective_mode(&rjpeg_like, &rjpeg_like, AlignmentMode::Handheld),
            AlignmentMode::Handheld
        );
        assert_eq!(
            effective_mode(&rjpeg_like, &rjpeg_like, AlignmentMode::Fixed),
            AlignmentMode::Fixed
        );
    }

    #[test]
    fn resolve_data_dir_respects_env_portable_markers_and_app_local() {
        let exe = tmp("exe");
        let app_local = tmp("local");
        let env_dir = tmp("env");

        // 1. Default uses app_local_data_dir
        assert_eq!(
            resolve_data_dir_from(None, Some(&exe), Some(app_local.clone())),
            app_local
        );

        // 2. Fallback when app_local is None uses exe_dir/data
        assert_eq!(
            resolve_data_dir_from(None, Some(&exe), None),
            exe.join("data")
        );

        // 3. portable.txt switches to exe_dir/data even when app_local is Some
        std::fs::write(exe.join("portable.txt"), b"").unwrap();
        assert_eq!(
            resolve_data_dir_from(None, Some(&exe), Some(app_local.clone())),
            exe.join("data")
        );
        let _ = std::fs::remove_file(exe.join("portable.txt"));

        // 4. Existing data/cb_analyzer.db switches to exe_dir/data
        std::fs::create_dir_all(exe.join("data")).unwrap();
        std::fs::write(exe.join("data").join("cb_analyzer.db"), b"").unwrap();
        assert_eq!(
            resolve_data_dir_from(None, Some(&exe), Some(app_local.clone())),
            exe.join("data")
        );

        // 5. Env override wins over everything
        assert_eq!(
            resolve_data_dir_from(Some(env_dir.clone()), Some(&exe), Some(app_local)),
            env_dir
        );
    }

    #[test]
    fn seed_bundled_themes_only_when_themes_dir_absent() {
        let root = tmp("themes");
        let src = root.join("src");
        let dst = root.join("dst");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("kapton.cbtheme"),
            r##"{"schema":1,"id":"kapton","name":"Kapton","appearance":"dark","colors":{"background":"#1a1206","text":"#f6ead2","accent":"#e8a33d"}}"##,
        )
        .unwrap();

        seed_bundled_themes_from(std::slice::from_ref(&src), &dst);
        assert!(dst.join("kapton.cbtheme").exists());

        // Second call when dst already exists does not overwrite or add
        std::fs::remove_file(dst.join("kapton.cbtheme")).unwrap();
        seed_bundled_themes_from(&[src], &dst);
        assert!(!dst.join("kapton.cbtheme").exists());
    }

    #[test]
    fn save_snapshot_bytes_validates_format_magic_and_transcodes() {
        let dir = tmp("snap");
        let img = image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30]));
        let png = encode_rgb_png_bytes(&img).unwrap();
        let data_url = format!("data:image/png;base64,{}", B64.encode(&png));

        // 1. Saves PNG directly (and appends .png when extension omitted)
        let out_png = save_snapshot_bytes(&data_url, &dir.join("shot")).unwrap();
        assert_eq!(out_png.file_name().unwrap(), "shot.png");
        assert!(std::fs::read(&out_png).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));

        // 2. Transcodes PNG -> JPEG when .jpg extension requested
        let out_jpg = save_snapshot_bytes(&data_url, &dir.join("shot.jpg")).unwrap();
        assert!(std::fs::read(&out_jpg).unwrap().starts_with(&[0xFF, 0xD8, 0xFF]));

        // 3. Rejects non-image extension and non-image bytes
        assert!(save_snapshot_bytes(&data_url, &dir.join("evil.exe")).is_err());
        let bad = B64.encode(b"not an image");
        assert!(save_snapshot_bytes(&bad, &dir.join("bad.png")).is_err());
    }

    #[test]
    fn validates_save_extensions_and_generates_unique_tmp_names() {
        let dir = tmp("ext");
        assert_eq!(
            validate_save_extension(&dir.join("cap"), &["jpg", "jpeg", "fff"], "jpg", "bad").unwrap(),
            dir.join("cap.jpg")
        );
        assert_eq!(
            validate_save_extension(&dir.join("cap.FFF"), &["jpg", "jpeg", "fff"], "jpg", "bad").unwrap(),
            dir.join("cap.FFF")
        );
        assert!(validate_save_extension(&dir.join("cap.exe"), &["jpg", "jpeg", "fff"], "jpg", "bad").is_err());
        assert_eq!(
            validate_save_extension(&dir.join("cal"), &["fff"], "fff", "bad").unwrap(),
            dir.join("cal.fff")
        );
        assert!(validate_save_extension(&dir.join("cal.jpg"), &["fff"], "fff", "bad").is_err());

        let t1 = unique_tmp_path(&dir, "shot.png");
        let t2 = unique_tmp_path(&dir, "shot.png");
        assert_ne!(t1, t2);
    }
}
