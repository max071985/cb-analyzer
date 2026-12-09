#![forbid(unsafe_code)]

pub mod themes;
pub mod updater;
pub mod watch;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use cb_core::flir::{decode_flir_rjpeg_bytes, read_capture_file};
use cb_core::{
    AlignmentMode, AlignmentResult, AnalysisReport, BoardProfile, BoardSide, LiveAlignmentScore,
    ThermalFrame, ThroughBoardMatch, align_to_golden, align_with_manual_points,
    analyze_aligned_board, cap_dimensions, correlate_front_back, encode_rgb_png_bytes,
    encode_rgba_png_bytes, recommended_render_scale, render_delta_image,
    render_edge_wireframe_rgba, render_heat_blend_rgb, render_thermal_image, score_live_frame,
    write_comparison_report_html,
};
#[cfg(debug_assertions)]
use cb_core::RectNorm;
use cb_store::{InspectionRecord, ProfileRecord, Store};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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

struct AppState {
    store: Mutex<Store>,
    cache: Mutex<Caches>,
    watch: Mutex<Option<WatchHandle>>,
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
    aligned: &AlignmentResult,
    report: &AnalysisReport,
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
    })
}

/// Aligns `uut` to `golden` and analyses the result. Pure compute, no locks.
pub fn compute_inspection(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    profile: &BoardProfile,
    side: BoardSide,
    mode: AlignmentMode,
) -> Result<(AlignmentResult, AnalysisReport), String> {
    let aligned = align_to_golden(golden, uut, profile, Some(mode)).map_err(err_text)?;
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
    let (aligned, report) = compute_inspection(&golden, &uut, &profile, side, mode)?;

    lock(&state.store)
        .save_inspection(&profile_id, side, mode, &uut_bytes, &report)
        .map_err(err_text)?;

    let payload = build_inspection_payload(&golden, &aligned, &report)?;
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
    let payload = build_inspection_payload(&cached.golden, &aligned, &report)?;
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
    lock(&state.store)
        .export_profile_bundle(&profile_id, &out_path)
        .map_err(err_text)?;
    Ok(out_path)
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
) -> Result<(), String> {
    let path = PathBuf::from(&folder_path);
    if !path.is_dir() {
        return Err(format!("Not a folder: {folder_path}"));
    }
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
    Ok(())
}

#[tauri::command(async)]
fn stop_watch_folder(state: State<'_, AppState>) -> Result<(), String> {
    let old = lock(&state.watch).take();
    drop(old);
    Ok(())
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
        std::process::Command::new("rundll32.exe")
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

fn resolve_data_dir_from(
    env_override: Option<PathBuf>,
    exe_dir: Option<&Path>,
    app_local: Option<PathBuf>,
) -> PathBuf {
    if let Some(dir) = env_override.filter(|p| !p.as_os_str().is_empty()) {
        return dir;
    }
    if let Some(ed) = exe_dir {
        if ed.join("portable.txt").exists()
            || ed.join("cb-analyzer-portable").exists()
            || ed.join("data").join("cb_analyzer.db").exists()
        {
            return ed.join("data");
        }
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
            list_inspections,
            list_themes,
            install_theme,
            remove_theme,
            export_theme,
            open_manual,
            app_version,
            check_for_updates,
            open_release_url,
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

        seed_bundled_themes_from(&[src.clone()], &dst);
        assert!(dst.join("kapton.cbtheme").exists());

        // Second call when dst already exists does not overwrite or add
        std::fs::remove_file(dst.join("kapton.cbtheme")).unwrap();
        seed_bundled_themes_from(&[src], &dst);
        assert!(!dst.join("kapton.cbtheme").exists());
    }
}
