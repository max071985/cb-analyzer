#![forbid(unsafe_code)]

mod camera_watch;
mod export;
mod install;
mod slot;
pub mod themes;
pub mod updater;
pub mod watch;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use cb_core::flir::{decode_flir_rjpeg_bytes, read_capture_file};
use cb_core::{
    AlignmentMode, AlignmentResult, AnalysisContext, AnalysisReport, CalibratedScale, BoardProfile, BoardSide, LiveAlignmentScore,
    ThermalFrame, ThroughBoardMatch, UvcCalibrationConfig, align_to_golden_with,
    align_with_manual_points, analyze_aligned_board_with, build_calibrated_uvc_fff, cap_dimensions,
    correlate_front_back, encode_rgb_png_bytes, encode_rgba_png_bytes, recommended_render_scale,
    render_delta_map_image, render_edge_wireframe_rgba, render_heat_blend_rgb, render_thermal_image,
    read_calibrated_scale, score_live_frame, write_comparison_report_html,
};
#[cfg(debug_assertions)]
use cb_core::RectNorm;
use cb_store::{BundlePreview, ImportPolicy, InspectionRecord, ProfileRecord, Store};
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
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use tauri::{AppHandle, Emitter, Manager, State};

// ---------------------------------------------------------------------------------------
// State and caches
//
// Lock order: store, then cache. The store lock is never taken while the cache lock is held.
// Whatever changes a board purges the cache before releasing the store lock, so a result that
// is committed under the store lock cannot miss a change.
//
// Neither lock is held across SIFT / alignment / PNG encoding / capture decoding, so a slow or
// failing alignment cannot block other commands.
// ---------------------------------------------------------------------------------------

const STALE_RESULT: &str =
    "This result has been replaced or the board has changed. Inspect the capture again.";
const CHANGED_DURING_INSPECTION: &str = "The reference or board settings changed during the \
                                         inspection. Inspect the capture again.";

/// One finished inspection, as the user is looking at it. Keeps the decoded capture so
/// manual alignment and report export never have to re-read "the latest inspection".
pub struct CachedInspection {
    pub inspection_id: String,
    pub profile: BoardProfile,
    pub golden: Arc<ThermalFrame>,
    pub uut: Arc<ThermalFrame>,
    pub aligned: AlignmentResult,
    pub report: AnalysisReport,
    /// The capture file as taken: a manual alignment is saved to history with it.
    pub uut_bytes: Arc<[u8]>,
    /// The mode the capture was inspected in.
    pub mode: AlignmentMode,
    pub golden_scale: Option<CalibratedScale>,
    pub uut_scale: Option<CalibratedScale>,
}

type Key = (String, BoardSide);

struct GoldenEntry {
    blob: String,
    emissivity_bits: Option<u32>,
    frame: Arc<ThermalFrame>,
    scale: Option<CalibratedScale>,
}

/// Inspection results and decoded references, both keyed by (board id, side).
#[derive(Default)]
pub struct Caches {
    inspections: HashMap<Key, Arc<CachedInspection>>,
    goldens: HashMap<Key, GoldenEntry>,
    /// Bumped whenever what a result depends on changes. A command that started before a
    /// bump must not store its (now stale) result afterwards.
    generations: HashMap<Key, u64>,
}

impl Caches {
    fn generation(&self, profile_id: &str, side: BoardSide) -> u64 {
        self.generations
            .get(&(profile_id.to_string(), side))
            .copied()
            .unwrap_or(0)
    }

    fn bump(&mut self, profile_id: &str, side: BoardSide) {
        *self
            .generations
            .entry((profile_id.to_string(), side))
            .or_insert(0) += 1;
    }

    /// Drops everything cached for a board (delete, import over it).
    pub fn purge_profile(&mut self, profile_id: &str) {
        self.goldens.retain(|k, _| k.0 != profile_id);
        self.drop_inspections(profile_id);
    }

    /// Drops a board's results but keeps its decoded references (settings changed).
    pub fn drop_inspections(&mut self, profile_id: &str) {
        self.inspections.retain(|k, _| k.0 != profile_id);
        self.bump(profile_id, BoardSide::Front);
        self.bump(profile_id, BoardSide::Back);
    }

    /// Drops everything cached for one side of a board (new reference uploaded).
    pub fn purge_side(&mut self, profile_id: &str, side: BoardSide) {
        let key = (profile_id.to_string(), side);
        self.inspections.remove(&key);
        self.goldens.remove(&key);
        self.bump(profile_id, side);
    }

    /// The cached result for this board and side, only if it is the one named.
    fn inspection(
        &self,
        profile_id: &str,
        side: BoardSide,
        inspection_id: &str,
    ) -> Result<Arc<CachedInspection>, String> {
        self.inspections
            .get(&(profile_id.to_string(), side))
            .filter(|c| c.inspection_id == inspection_id)
            .cloned()
            .ok_or_else(|| STALE_RESULT.to_string())
    }
}

struct CameraWatchHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Drop for CameraWatchHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // A watch that ended by itself drops its handle from its own thread.
        if let Some(j) = self.join.take()
            && j.thread().id() != std::thread::current().id()
        {
            let _ = j.join();
        }
    }
}

struct AppState {
    store: Mutex<Store>,
    cache: Mutex<Caches>,
    watch: Mutex<slot::Slot<watch::Session>>,
    camera_watch: Mutex<slot::Slot<CameraWatchHandle>>,
    data_dir: PathBuf,
    themes_dir: PathBuf,
    updates: install::Updates,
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

/// A board's settings with its decoded reference for one side.
struct Golden {
    record: ProfileRecord,
    frame: Arc<ThermalFrame>,
    scale: Option<CalibratedScale>,
}

/// Board profile plus its decoded reference for `side`, cached by blob file name so live
/// scoring does not re-read and re-decode the reference for every frame.
fn load_golden(
    store: &Mutex<Store>,
    cache: &Mutex<Caches>,
    profile_id: &str,
    side: BoardSide,
) -> Result<Golden, String> {
    let key = (profile_id.to_string(), side);
    let (record, path, blob, generation) = {
        let store = lock(store);
        let record = store.get_profile(profile_id).map_err(err_text)?;
        let blob = golden_blob(&record, side)
            .ok_or_else(|| format!("This board has no {} reference yet", side_word(side)))?;
        let path = store.blob_path(&blob).map_err(err_text)?;
        let cache = lock(cache);
        if let Some(e) = cache.goldens.get(&key)
            && e.blob == blob
            && e.emissivity_bits == record.profile.emissivity_override.map(f32::to_bits)
        {
            let (frame, scale) = (e.frame.clone(), e.scale);
            return Ok(Golden {
                record,
                frame,
                scale,
            });
        }
        (record, path, blob, cache.generation(profile_id, side))
    };
    let emissivity = record.profile.emissivity_override;
    let decoded = read_capture_file(&path).map_err(err_text).and_then(|bytes| {
        let frame =
            decode_flir_rjpeg_bytes(&bytes, blob.clone(), emissivity).map_err(err_text)?;
        Ok((Arc::new(frame), read_calibrated_scale(&bytes)))
    });
    let mut cache = lock(cache);
    let current = cache.generation(profile_id, side) == generation;
    let (frame, scale) = match decoded {
        Ok(v) => v,
        // The file was replaced under us: say that, not "file not found".
        Err(_) if !current => return Err(CHANGED_DURING_INSPECTION.to_string()),
        Err(e) => return Err(e),
    };
    if current {
        cache.goldens.insert(
            key,
            GoldenEntry {
                blob,
                emissivity_bits: emissivity.map(f32::to_bits),
                frame: frame.clone(),
                scale,
            },
        );
    }
    Ok(Golden {
        record,
        frame,
        scale,
    })
}

fn golden_blob(record: &ProfileRecord, side: BoardSide) -> Option<String> {
    match side {
        BoardSide::Front => record.golden_front_file.clone(),
        BoardSide::Back => record.golden_back_file.clone(),
    }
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
    /// Identifies this result; manual alignment and export must name the result they act on.
    pub inspection_id: String,
    /// The capture as taken (not warped): what the user marks corners on in manual alignment.
    pub uut_raw_fov_rgb_url: String,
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
    parallax_offset: (f32, f32),
) -> Result<InspectionPayload, String> {
    let w = golden.thermal_width;
    let h = golden.thermal_height;
    let t_min = report.stats.gold_min_c.min(report.stats.uut_min_c).min(20.0);
    let t_max = report.stats.gold_max_c.max(report.stats.uut_max_c).max(40.0);

    let scale = recommended_render_scale(w, h);
    let gold_img = render_thermal_image(&golden.temp_c, w, h, t_min, t_max, scale);
    let uut_img = render_thermal_image(&aligned.aligned_uut_temp_c, w, h, t_min, t_max, scale);
    let delta_img = render_delta_map_image(report, w, h, 20.0, scale);
    let blend_img = render_heat_blend_rgb(&aligned.aligned_uut_fov_rgb, report, w, h);
    // The pictures manual alignment points refer to: the reference's field of view at the
    // size `align_with_manual_points` works in, with the capture not warped.
    let (fov_w, fov_h) = aligned.golden_fov_rgb.dimensions();
    let raw_uut_img = uut.extract_thermal_fov_rgb(parallax_offset, fov_w, fov_h);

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
        inspection_id: String::new(),
        uut_raw_fov_rgb_url: to_data_url_rgb(&raw_uut_img)?,
    })
}

pub use cb_core::{effective_mode, is_calibrated_video};
#[cfg(test)]
use cb_core::UVC_CALIBRATED_CAMERA_MODEL;

/// What analysis needs to know about the two captures beyond their temperatures.
pub fn analysis_context(
    uut: &ThermalFrame,
    profile: &BoardProfile,
    golden_scale: Option<CalibratedScale>,
    uut_scale: Option<CalibratedScale>,
) -> AnalysisContext {
    AnalysisContext {
        uut_calibration: Some(uut.calibration.clone()),
        golden_scale,
        uut_scale,
        // Calibrated video is always decoded without the board's override.
        emissivity_overridden: profile.emissivity_override.is_some() && !is_calibrated_video(uut),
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
    ctx: &AnalysisContext,
) -> Result<(AlignmentResult, AnalysisReport), String> {
    let aligned =
        align_to_golden_with(golden, uut, &profile.for_side(side), Some(mode), allow_poor_match)
            .map_err(err_text)?;
    let report = analyze_aligned_board_with(
        golden,
        &uut.source_name,
        &aligned.aligned_uut_temp_c,
        aligned.quality.clone(),
        side,
        profile,
        ctx,
    );
    Ok((aligned, report))
}

// ---------------------------------------------------------------------------------------
// Inspections
// ---------------------------------------------------------------------------------------

/// Saves a computed result to history and makes it the current one for its board and side,
/// unless what it was computed from has changed since `generation` was read, or (for a manual
/// alignment) the result it `supersedes` is no longer the current one.
fn commit_inspection(
    store: &Mutex<Store>,
    cache: &Mutex<Caches>,
    generation: u64,
    supersedes: Option<&str>,
    side: BoardSide,
    mut inspection: CachedInspection,
    mut payload: InspectionPayload,
) -> Result<InspectionPayload, String> {
    let key = (inspection.profile.id.clone(), side);
    let store = lock(store);
    {
        let cache = lock(cache);
        if cache.generation(&key.0, side) != generation {
            return Err(CHANGED_DURING_INSPECTION.to_string());
        }
        if let Some(previous) = supersedes {
            cache.inspection(&key.0, side, previous)?;
        }
    }
    // The store lock is still held, so nothing can have changed between check and insert.
    let record = store
        .save_inspection(
            &key.0,
            side,
            inspection.mode,
            &inspection.uut_bytes,
            &inspection.report,
        )
        .map_err(err_text)?;
    inspection.inspection_id = record.id.clone();
    payload.inspection_id = record.id;
    lock(cache).inspections.insert(key, Arc::new(inspection));
    Ok(payload)
}

struct InspectionRequest<'a> {
    profile_id: &'a str,
    side: BoardSide,
    mode: AlignmentMode,
    source_name: String,
    uut_bytes: Vec<u8>,
    allow_poor_match: bool,
}

fn run_inspection(
    store: &Mutex<Store>,
    cache: &Mutex<Caches>,
    request: InspectionRequest<'_>,
) -> Result<InspectionPayload, String> {
    let side = request.side;
    let generation = lock(cache).generation(request.profile_id, side);
    let golden = load_golden(store, cache, request.profile_id, side)?;
    let profile = golden.record.profile;

    let uut = Arc::new(
        decode_flir_rjpeg_bytes(
            &request.uut_bytes,
            request.source_name,
            profile.emissivity_override,
        )
        .map_err(err_text)?,
    );
    let uut_scale = read_calibrated_scale(&request.uut_bytes);
    let used = effective_mode(&golden.frame, &uut, request.mode);
    let ctx = analysis_context(&uut, &profile, golden.scale, uut_scale);
    let (aligned, report) = compute_inspection(
        &golden.frame,
        &uut,
        &profile,
        side,
        used,
        request.allow_poor_match,
        &ctx,
    )?;
    let payload = build_inspection_payload(
        &golden.frame,
        &uut,
        &aligned,
        &report,
        used != request.mode,
        profile.parallax_offset,
    )?;
    let inspection = CachedInspection {
        inspection_id: String::new(),
        profile,
        golden: golden.frame,
        uut,
        aligned,
        report,
        uut_bytes: request.uut_bytes.into(),
        mode: used,
        golden_scale: golden.scale,
        uut_scale,
    };
    commit_inspection(store, cache, generation, None, side, inspection, payload)
}

fn manual_alignment(
    store: &Mutex<Store>,
    cache: &Mutex<Caches>,
    inspection_id: &str,
    profile_id: &str,
    side: BoardSide,
    uut_pts_norm: [(f32, f32); 4],
    gold_pts_norm: [(f32, f32); 4],
) -> Result<InspectionPayload, String> {
    let (cached, generation) = {
        let cache = lock(cache);
        (
            cache.inspection(profile_id, side, inspection_id)?,
            cache.generation(profile_id, side),
        )
    };
    let aligned = align_with_manual_points(
        &cached.golden,
        &cached.uut,
        &cached.profile.for_side(side),
        uut_pts_norm,
        gold_pts_norm,
    )
    .map_err(err_text)?;
    let ctx = analysis_context(
        &cached.uut,
        &cached.profile,
        cached.golden_scale,
        cached.uut_scale,
    );
    let report = analyze_aligned_board_with(
        &cached.golden,
        &cached.uut.source_name,
        &aligned.aligned_uut_temp_c,
        aligned.quality.clone(),
        side,
        &cached.profile,
        &ctx,
    );
    let payload = build_inspection_payload(
        &cached.golden,
        &cached.uut,
        &aligned,
        &report,
        false,
        cached.profile.parallax_offset,
    )?;
    let inspection = CachedInspection {
        inspection_id: String::new(),
        profile: cached.profile.clone(),
        golden: cached.golden.clone(),
        uut: cached.uut.clone(),
        aligned,
        report,
        uut_bytes: cached.uut_bytes.clone(),
        mode: cached.mode,
        golden_scale: cached.golden_scale,
        uut_scale: cached.uut_scale,
    };
    commit_inspection(
        store,
        cache,
        generation,
        Some(inspection_id),
        side,
        inspection,
        payload,
    )
}

fn export_report(
    cache: &Mutex<Caches>,
    inspection_id: &str,
    profile_id: &str,
    side: BoardSide,
    out_dir: &Path,
    now: std::time::SystemTime,
) -> Result<PathBuf, String> {
    let cached = lock(cache).inspection(profile_id, side, inspection_id)?;
    let folder = export::export_into_new_folder(
        out_dir,
        &cached.profile.name,
        side_word(side),
        now,
        |dir| {
            write_comparison_report_html(
                dir,
                &cached.golden,
                &cached.aligned.aligned_uut_temp_c,
                &cached.aligned.aligned_uut_fov_rgb,
                &cached.report,
                &cached.profile,
            )
            .map_err(err_text)
        },
    )?;
    Ok(folder.join("report.html"))
}

// ---------------------------------------------------------------------------------------
// Board changes
// ---------------------------------------------------------------------------------------

/// Everything in a profile that can change a result. Fields are blanked rather than listed,
/// so a setting added later counts as affecting analysis until it is named here.
fn analysis_settings(profile: &BoardProfile) -> serde_json::Value {
    let mut p = profile.clone();
    p.name.clear();
    p.revision.clear();
    p.alignment_mode = AlignmentMode::Handheld;
    p.soak_time_s = 0;
    p.expected_voltage_v = None;
    p.current_limit_a = None;
    // Giving the back the area it already uses changes nothing.
    p.board_roi_back = Some(*p.roi(BoardSide::Back));
    for zone in p.exclusion_zones.iter_mut().chain(&mut p.functional_zones) {
        zone.notes = None;
    }
    serde_json::to_value(p).unwrap_or_default()
}

fn save_board(
    store: &Mutex<Store>,
    cache: &Mutex<Caches>,
    profile: &BoardProfile,
) -> Result<ProfileRecord, String> {
    let store = lock(store);
    // A stored board that cannot be read counts as changed.
    let changed = store
        .get_profile(&profile.id)
        .map_or(true, |old| {
            analysis_settings(&old.profile) != analysis_settings(profile)
        });
    let record = store.upsert_profile(profile).map_err(err_text)?;
    if changed {
        lock(cache).drop_inspections(&profile.id);
    }
    Ok(record)
}

fn set_golden(
    store: &Mutex<Store>,
    cache: &Mutex<Caches>,
    profile_id: &str,
    side: BoardSide,
    bytes: &[u8],
) -> Result<(ProfileRecord, Arc<ThermalFrame>), String> {
    let scale = read_calibrated_scale(bytes);
    let store = lock(store);
    let (record, frame) = store
        .set_golden_rjpeg(profile_id, side, bytes)
        .map_err(err_text)?;
    let frame = Arc::new(frame);
    let mut cache = lock(cache);
    cache.purge_side(profile_id, side);
    if let Some(blob) = golden_blob(&record, side) {
        cache.goldens.insert(
            (profile_id.to_string(), side),
            GoldenEntry {
                blob,
                emissivity_bits: record.profile.emissivity_override.map(f32::to_bits),
                frame: frame.clone(),
                scale,
            },
        );
    }
    Ok((record, frame))
}

fn import_board(
    store: &Mutex<Store>,
    cache: &Mutex<Caches>,
    bundle_path: &str,
    policy: ImportPolicy,
) -> Result<ProfileRecord, String> {
    let store = lock(store);
    let record = store
        .import_profile_bundle_with(bundle_path, policy)
        .map_err(err_text)?;
    // An import can overwrite an existing board: drop whatever was cached for it.
    lock(cache).purge_profile(&record.profile.id);
    Ok(record)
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
    save_board(&state.store, &state.cache, &profile)
}

#[tauri::command]
fn delete_profile(id: String, state: State<'_, AppState>) -> Result<(), String> {
    let store = lock(&state.store);
    let res = store.delete_profile(&id).map_err(err_text);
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
    let (record, frame) = set_golden(&state.store, &state.cache, &profile_id, side, &bytes)?;
    build_golden_payload(record, side, &frame)
}

#[tauri::command(async)]
fn get_golden_preview(
    profile_id: String,
    side: BoardSide,
    state: State<'_, AppState>,
) -> Result<GoldenPreviewPayload, String> {
    let golden = load_golden(&state.store, &state.cache, &profile_id, side)?;
    build_golden_payload(golden.record, side, &golden.frame)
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

    run_inspection(
        &state.store,
        &state.cache,
        InspectionRequest {
            profile_id: &profile_id,
            side,
            mode,
            source_name: src_name,
            uut_bytes,
            allow_poor_match: allow_poor_match.unwrap_or(false),
        },
    )
}

#[tauri::command(async)]
fn run_manual_alignment(
    inspection_id: String,
    profile_id: String,
    side: BoardSide,
    uut_pts_norm: [(f32, f32); 4],
    gold_pts_norm: [(f32, f32); 4],
    state: State<'_, AppState>,
) -> Result<InspectionPayload, String> {
    manual_alignment(
        &state.store,
        &state.cache,
        &inspection_id,
        &profile_id,
        side,
        uut_pts_norm,
        gold_pts_norm,
    )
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
    inspection_id: String,
    profile_id: String,
    side: BoardSide,
    out_dir: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    export_report(
        &state.cache,
        &inspection_id,
        &profile_id,
        side,
        Path::new(&out_dir),
        std::time::SystemTime::now(),
    )
    .map(|p| p.display().to_string())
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
fn preview_profile_bundle(
    bundle_path: String,
    state: State<'_, AppState>,
) -> Result<BundlePreview, String> {
    lock(&state.store)
        .preview_profile_bundle(&bundle_path)
        .map_err(err_text)
}

#[tauri::command(async)]
fn import_profile_bundle(
    bundle_path: String,
    policy: ImportPolicy,
    state: State<'_, AppState>,
) -> Result<ProfileRecord, String> {
    import_board(&state.store, &state.cache, &bundle_path, policy)
}

#[tauri::command(async)]
fn list_unreadable_boards(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    lock(&state.store).unreadable_profiles().map_err(err_text)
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
    let golden = load_golden(&state.store, &state.cache, &profile_id, side)?;
    let profile = golden.record.profile.for_side(side);
    score_live_frame(&golden.frame, &img_bytes, &profile, mode).map_err(err_text)
}

#[tauri::command(async)]
fn start_watch_folder(
    folder_path: String,
    app_handle: AppHandle,
    state: State<'_, AppState>,
) -> Result<watch::FolderSummary, String> {
    let path = PathBuf::from(&folder_path);
    // Taken before the folder is touched, so that a stop during a slow look at it wins.
    let ticket = lock(&state.watch).begin();
    if !path.is_dir() {
        return Err(format!("Not a folder: {folder_path}"));
    }
    let summary = watch::scan_folder(&path);
    let file_app = app_handle.clone();
    let old = lock(&state.watch).install_if_current(ticket, || {
        watch::Session::start(
            &path,
            watch::QUIET,
            move |p| {
                let _ = file_app.emit("flir-file-detected", p.display().to_string());
            },
            move |message| {
                let state = app_handle.state::<AppState>();
                let handle = lock(&state.watch).finish(ticket);
                if handle.is_some() {
                    let event = WatchStoppedEvent {
                        path: folder_path,
                        message,
                    };
                    let _ = app_handle.emit("flir-watch-stopped", event);
                }
            },
        )
    })?;
    drop(old); // joins the previous watch thread, outside the lock
    Ok(summary)
}

#[tauri::command(async)]
fn stop_watch_folder(state: State<'_, AppState>) -> Result<(), String> {
    let old = lock(&state.watch).stop();
    drop(old);
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct WatchStoppedEvent {
    pub path: String,
    pub message: String,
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
    /// The ID given to `start_camera_watch`; `device_id` differs after a reconnect.
    pub watched_device_id: String,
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

/// Checks a capture read from the camera and stores it.
fn store_camera_capture(
    bytes: &[u8],
    file_name: &str,
    imports_dir: &Path,
    save_to_path: Option<&Path>,
) -> Result<ImportedCameraCapture, String> {
    let frame = decode_flir_rjpeg_bytes(bytes, file_name.to_string(), None).map_err(err_text)?;
    let local_path = match save_to_path {
        Some(target) => {
            let validated = validate_save_extension(
                target,
                &["jpg", "jpeg", "fff"],
                "jpg",
                "Radiometric captures must be saved as .jpg, .jpeg, or .fff.",
            )?;
            write_exact_capture(&validated, bytes)?
        }
        None => cb_camera::write_unique_capture(imports_dir, file_name, bytes).map_err(err_text)?,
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

#[derive(Debug, Clone, Serialize)]
pub struct CameraCaptureList {
    pub items: Vec<cb_camera::CameraCaptureItem>,
    /// The camera holds, or may hold, more than is listed.
    pub truncated: bool,
}

impl From<cb_camera::CaptureListing> for CameraCaptureList {
    fn from(listing: cb_camera::CaptureListing) -> Self {
        Self {
            truncated: listing.truncated || listing.incomplete,
            items: listing.items,
        }
    }
}

#[tauri::command(async)]
fn list_flir_camera_captures(
    device_id: String,
    limit: Option<usize>,
) -> Result<CameraCaptureList, String> {
    let cameras = cb_camera::list_cameras().map_err(err_text)?;
    camera_watch::require_flir(&cameras, &device_id)?;
    cb_camera::list_captures_detailed(&device_id, limit)
        .map(CameraCaptureList::from)
        .map_err(err_text)
}

/// What the interface knows about a listed file, if it sent enough to verify it.
fn listed_item(
    object_id: &str,
    file_name: &str,
    folder_path: Option<String>,
    size_bytes: Option<u64>,
    modified_epoch_ms: Option<i64>,
) -> Option<cb_camera::CameraCaptureItem> {
    Some(cb_camera::CameraCaptureItem {
        object_id: object_id.to_string(),
        file_name: file_name.to_string(),
        folder_path: folder_path.unwrap_or_default(),
        size_bytes: size_bytes?,
        modified_epoch_ms,
    })
}

#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
fn import_flir_camera_capture(
    device_id: String,
    object_id: String,
    file_name: String,
    save_to_path: Option<String>,
    folder_path: Option<String>,
    size_bytes: Option<u64>,
    modified_epoch_ms: Option<i64>,
    state: State<'_, AppState>,
) -> Result<ImportedCameraCapture, String> {
    let imports_dir = state.data_dir.join("camera-imports");
    let target = save_to_path.as_deref().map(Path::new);
    let listed = listed_item(
        &object_id,
        &file_name,
        folder_path,
        size_bytes,
        modified_epoch_ms,
    );
    let bytes = match &listed {
        // Object IDs get reused: make sure this one still names the listed file.
        Some(item) => cb_camera::read_capture_checked(&device_id, item),
        None => cb_camera::read_capture_bytes(&device_id, &object_id),
    }
    .map_err(err_text)?;
    store_camera_capture(&bytes, &file_name, &imports_dir, target)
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

struct UsbCamera {
    imports_dir: PathBuf,
}

impl camera_watch::Camera for UsbCamera {
    fn cameras(&self) -> Result<Vec<cb_camera::CameraDeviceInfo>, String> {
        cb_camera::list_cameras().map_err(err_text)
    }

    fn list(&self, device_id: &str) -> Result<cb_camera::CaptureListing, String> {
        cb_camera::list_captures_detailed(device_id, None).map_err(err_text)
    }

    fn import(
        &self,
        device_id: &str,
        item: &cb_camera::CameraCaptureItem,
    ) -> Result<ImportedCameraCapture, String> {
        let bytes = cb_camera::read_capture_checked(device_id, item).map_err(err_text)?;
        store_camera_capture(&bytes, &item.file_name, &self.imports_dir, None)
    }
}

#[tauri::command(async)]
fn start_camera_watch(
    device_id: String,
    app_handle: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let camera = UsbCamera {
        imports_dir: state.data_dir.join("camera-imports"),
    };
    let watched = UsbCamera {
        imports_dir: camera.imports_dir.clone(),
    };
    camera_watch::start(&state.camera_watch, &camera, &device_id, |ticket, mut watch| {
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let join = std::thread::Builder::new()
            .name("cb-camera-watch".into())
            .spawn(move || {
                let wait =
                    || sleep_checking_stop(&stop2, std::time::Duration::from_millis(750));
                watch.run(&watched, &stop2, wait, &mut |report| match report {
                    camera_watch::Report::Capture(event) => {
                        let _ = app_handle.emit("flir-camera-capture", event);
                    }
                    camera_watch::Report::Error(event) => {
                        if event.fatal {
                            let state = app_handle.state::<AppState>();
                            let handle = lock(&state.camera_watch).finish(ticket);
                            // Stopped or replaced meanwhile: nothing to tell.
                            if handle.is_none() {
                                return;
                            }
                        }
                        let _ = app_handle.emit("flir-camera-watch-error", event);
                    }
                });
            })
            .map_err(err_text)?;
        Ok(CameraWatchHandle {
            stop,
            join: Some(join),
        })
    })
}

#[tauri::command(async)]
fn stop_camera_watch(state: State<'_, AppState>) -> Result<(), String> {
    let old = lock(&state.camera_watch).stop();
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

/// Turns a canonicalized Windows path (`\\?\…`) into the form the shell understands.
fn shell_path(canonical: &str) -> String {
    if let Some(share) = canonical.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{share}")
    } else {
        canonical
            .strip_prefix(r"\\?\")
            .unwrap_or(canonical)
            .to_string()
    }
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
    let clean = shell_path(&path.display().to_string());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // This entry point takes Unicode and network paths. A Windows path cannot contain a
        // quote, so quoting it by hand is safe.
        std::process::Command::new(updater::system_rundll32_path())
            .creation_flags(CREATE_NO_WINDOW)
            .arg("shell32.dll,ShellExec_RunDLL")
            .raw_arg(format!("\"{clean}\""))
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
    updater::check_latest_release_for(&ver, install_kind()).await
}

/// Published versions up to this one, so a bad update can be undone.
#[tauri::command]
async fn list_releases(app: AppHandle) -> Result<Vec<updater::ReleaseEntry>, String> {
    let ver = app.package_info().version.to_string();
    updater::list_releases(&ver, install_kind()).await
}

fn install_kind() -> updater::InstallKind {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(install::install_kind))
        .unwrap_or(updater::InstallKind::Unknown)
}

/// This copy of the app, as an update sees it.
fn update_target(app: &AppHandle, state: &AppState) -> Result<install::Target, String> {
    Ok(install::Target {
        kind: install_kind(),
        exe: std::env::current_exe().map_err(err_text)?,
        data_dir: state.data_dir.clone(),
        version: app.package_info().version.to_string(),
    })
}

/// Clears the busy flag when a command ends, however it ends.
struct Busy<'a>(&'a AtomicBool);

impl<'a> Busy<'a> {
    fn start(flag: &'a AtomicBool) -> Result<Self, String> {
        if flag.swap(true, Ordering::SeqCst) {
            return Err("An update is already in progress.".into());
        }
        Ok(Self(flag))
    }
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, Serialize)]
struct UpdateProgress {
    received: u64,
    total: u64,
}

/// Downloads and checks `version`. Nothing is replaced until `apply_update`.
#[tauri::command]
async fn download_update(
    version: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let updates = &state.updates;
    let _busy = Busy::start(&updates.busy)?;
    updates.cancel.store(false, Ordering::SeqCst);
    *lock(&updates.ready) = None;
    let target = update_target(&app, &state)?;
    let package = updater::find_package(&target.version, &version, target.kind).await?;
    let extension = match target.kind {
        updater::InstallKind::Portable => "zip",
        updater::InstallKind::Msi => "msi",
        _ => "exe",
    };
    let file = install::prepare(&target)?.join(format!("package.{extension}"));
    let mut shown = None;
    updater::download_package(&package, &file, &target.version, |received| {
        let percent = received * 100 / package.size;
        if shown != Some(percent) {
            shown = Some(percent);
            let progress = UpdateProgress { received, total: package.size };
            let _ = app.emit("update-progress", progress);
        }
        !updates.cancel.load(Ordering::SeqCst)
    })
    .await?;
    *lock(&updates.ready) = Some(install::Ready {
        version: package.version,
        package: file,
        sha256: package.sha256,
    });
    Ok(())
}

#[tauri::command]
fn cancel_update(state: State<'_, AppState>) {
    state.updates.cancel.store(true, Ordering::SeqCst);
}

/// Backs up the data, then closes the app so that the downloaded version can take its place and
/// start. `resume` comes back from `take_update_report` after that.
#[tauri::command(async)]
fn apply_update(
    resume: serde_json::Value,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let busy = Busy::start(&state.updates.busy)?;
    let ready = lock(&state.updates.ready).take().ok_or("Nothing has been downloaded yet.")?;
    install::hand_over(&state.store, &update_target(&app, &state)?, &ready, resume)?;
    // Stays busy: the app is closing.
    std::mem::forget(busy);
    app.exit(0);
    Ok(())
}

/// How the last update went; `None` if there was none or it has been told already.
#[tauri::command(async)]
fn take_update_report(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<install::UpdateReport>, String> {
    if !install::started_after_update() {
        return Ok(None);
    }
    let counts = lock(&state.store).counts().ok();
    Ok(install::take_report(&update_target(&app, &state)?, counts))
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

/// A copy that keeps its data next to the executable.
fn is_portable(exe_dir: &Path) -> bool {
    exe_dir.join("portable.txt").exists()
        || exe_dir.join("cb-analyzer-portable").exists()
        || exe_dir.join("data").join("cb_analyzer.db").exists()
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
        && is_portable(ed)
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
    // Boards that cannot be read are still the user's boards.
    let empty = store.list_profiles().is_ok_and(|v| v.is_empty())
        && store.unreadable_profiles().is_ok_and(|v| v.is_empty());
    if !empty {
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

fn database_error_text(data_dir: &Path, reason: &str) -> String {
    let dir = data_dir.display();
    format!(
        "CB Analyzer cannot open its database and will close.\n\n\
         Data folder: {dir}\nReason: {reason}\n\n\
         Программа CB Analyzer не смогла открыть базу данных и будет закрыта.\n\n\
         Папка данных: {dir}\nПричина: {reason}"
    )
}

/// Without this the app vanishes at startup. `rfd` is used directly because a blocking call
/// of the dialog plugin hangs on the main thread.
fn show_startup_error(text: &str) {
    eprintln!("{text}");
    #[cfg(windows)]
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("CB Analyzer")
        .set_description(text)
        .show();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if install::ran_as_helper() {
        return;
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = resolve_data_dir(app.handle());
            let themes_dir = data_dir.join("themes");
            seed_bundled_themes(app.handle(), &themes_dir);
            let store = match Store::open(&data_dir) {
                Ok(store) => store,
                Err(e) => {
                    show_startup_error(&database_error_text(&data_dir, &e.to_string()));
                    std::process::exit(1);
                }
            };
            #[cfg(debug_assertions)]
            preload_default_profile_if_empty(&store);
            app.manage(AppState {
                store: Mutex::new(store),
                cache: Mutex::new(Caches::default()),
                watch: Mutex::new(slot::Slot::default()),
                camera_watch: Mutex::new(slot::Slot::default()),
                data_dir,
                themes_dir,
                updates: install::Updates::default(),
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
            preview_profile_bundle,
            import_profile_bundle,
            list_unreadable_boards,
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
            list_releases,
            open_release_url,
            download_update,
            cancel_update,
            apply_update,
            take_update_report,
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

#[cfg(test)]
mod result_tests {
    use super::*;

    const W: usize = 160;
    const H: usize = 120;
    const CORNERS: [(f32, f32); 4] = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
    const INSET: [(f32, f32); 4] = [(0.1, 0.1), (0.9, 0.1), (0.9, 0.9), (0.1, 0.9)];

    struct Db {
        dir: PathBuf,
        store: Mutex<Store>,
        cache: Mutex<Caches>,
    }

    impl Drop for Db {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn tmp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "cbdesktop-result-{}-{}-{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn capture(hot: f32) -> Vec<u8> {
        let mut temps: Vec<f32> = (0..W * H)
            .map(|i| 30.0 + (i % W) as f32 * 0.05 + (i / W) as f32 * 0.03)
            .collect();
        for y in 50..62 {
            for x in 70..82 {
                temps[y * W + x] += hot;
            }
        }
        cb_core::encode_calibrated_fff_bytes(&temps, W, H, "FLIR C5").unwrap()
    }

    fn profile() -> BoardProfile {
        BoardProfile {
            id: "board-1".into(),
            name: "Board".into(),
            alignment_mode: AlignmentMode::Fixed,
            ..Default::default()
        }
    }

    fn db(name: &str) -> Db {
        let dir = tmp_dir(name);
        let db = Db {
            store: Mutex::new(Store::open(&dir).unwrap()),
            cache: Mutex::new(Caches::default()),
            dir,
        };
        save_board(&db.store, &db.cache, &profile()).unwrap();
        set_golden(&db.store, &db.cache, "board-1", BoardSide::Front, &capture(0.0)).unwrap();
        db
    }

    fn inspect(db: &Db) -> InspectionPayload {
        run_inspection(
            &db.store,
            &db.cache,
            InspectionRequest {
                profile_id: "board-1",
                side: BoardSide::Front,
                mode: AlignmentMode::Fixed,
                source_name: "uut.fff".into(),
                uut_bytes: capture(20.0),
                allow_poor_match: false,
            },
        )
        .unwrap()
    }

    /// One soft bump in each half, too smooth for feature matching. `shift` moves the left one right
    /// and the right one left, so an alignment shows which half it was fitted to.
    fn halves(shift: isize) -> Vec<u8> {
        let t: Vec<f32> = (0..160 * 120)
            .map(|i| {
                let (x, y) = (i % 160, i / 160);
                let cx = if x < 80 { 40 + shift } else { 120 - shift };
                let d2 = ((x - cx).pow(2) + (y - 60).pow(2)) as f32;
                30.0 + 12.0 * (-d2 / 300.0).exp()
            })
            .collect();
        cb_core::encode_calibrated_fff_bytes(&t, 160, 120, "FLIR C5").unwrap()
    }

    #[test]
    fn each_side_is_aligned_by_its_own_board_area() {
        let db = db("areas");
        let half = |x| cb_core::RectNorm { x, y: 0.1, w: 0.4, h: 0.8 };
        let mut p = profile();
        p.board_roi = half(0.05);
        p.board_roi_back = Some(half(0.55));
        save_board(&db.store, &db.cache, &p).unwrap();
        for (side, shift) in [(BoardSide::Front, (-2, 0)), (BoardSide::Back, (2, 0))] {
            set_golden(&db.store, &db.cache, "board-1", side, &halves(0)).unwrap();
            let res = run_inspection(
                &db.store,
                &db.cache,
                InspectionRequest {
                    profile_id: "board-1",
                    side,
                    mode: AlignmentMode::Fixed,
                    source_name: "uut.fff".into(),
                    uut_bytes: halves(2),
                    allow_poor_match: false,
                },
            )
            .unwrap();
            assert_eq!(res.report.alignment.thermal_polish_px, shift, "automatic, {side:?}");
            let id = &res.inspection_id;
            let by_hand =
                manual_alignment(&db.store, &db.cache, id, "board-1", side, CORNERS, CORNERS).unwrap();
            assert_eq!(by_hand.report.alignment.thermal_polish_px, shift, "manual, {side:?}");
        }
    }

    #[test]
    fn giving_the_back_the_area_it_already_uses_keeps_results() {
        let db = db("same-area");
        let id = inspect(&db).inspection_id;
        let mut p = profile();
        p.board_roi_back = Some(p.board_roi);
        save_board(&db.store, &db.cache, &p).unwrap();
        export(&db, &id).unwrap();
    }

    fn history(db: &Db) -> Vec<InspectionRecord> {
        lock(&db.store).list_inspections("board-1", 100).unwrap()
    }

    fn manual(db: &Db, id: &str) -> Result<InspectionPayload, String> {
        manual_alignment(
            &db.store,
            &db.cache,
            id,
            "board-1",
            BoardSide::Front,
            INSET,
            CORNERS,
        )
    }

    fn export(db: &Db, id: &str) -> Result<PathBuf, String> {
        export_report(
            &db.cache,
            id,
            "board-1",
            BoardSide::Front,
            &db.dir.join("reports"),
            std::time::SystemTime::now(),
        )
    }

    fn current(db: &Db) -> Option<Arc<CachedInspection>> {
        lock(&db.cache)
            .inspections
            .get(&("board-1".to_string(), BoardSide::Front))
            .cloned()
    }

    /// What an inspection that is still running holds.
    fn in_flight(db: &Db) -> (u64, CachedInspection, InspectionPayload) {
        let payload = inspect(db);
        let c = current(db).unwrap();
        let copy = CachedInspection {
            inspection_id: String::new(),
            profile: c.profile.clone(),
            golden: c.golden.clone(),
            uut: c.uut.clone(),
            aligned: c.aligned.clone(),
            report: c.report.clone(),
            uut_bytes: c.uut_bytes.clone(),
            mode: c.mode,
            golden_scale: c.golden_scale,
            uut_scale: c.uut_scale,
        };
        let generation = lock(&db.cache).generation("board-1", BoardSide::Front);
        (generation, copy, payload)
    }

    fn commit(
        db: &Db,
        (generation, inspection, payload): (u64, CachedInspection, InspectionPayload),
        supersedes: Option<&str>,
    ) -> Result<InspectionPayload, String> {
        commit_inspection(
            &db.store,
            &db.cache,
            generation,
            supersedes,
            BoardSide::Front,
            inspection,
            payload,
        )
    }

    #[test]
    fn manual_alignment_and_export_act_only_on_the_named_result() {
        let db = db("ids");
        let first = inspect(&db);
        let second = inspect(&db);
        assert!(!first.inspection_id.is_empty(), "no inspection id");
        assert_ne!(first.inspection_id, second.inspection_id);
        assert_eq!(history(&db)[0].id, second.inspection_id);

        assert_eq!(manual(&db, &first.inspection_id).unwrap_err(), STALE_RESULT);
        assert_eq!(export(&db, &first.inspection_id).unwrap_err(), STALE_RESULT);

        let a = export(&db, &second.inspection_id).unwrap();
        let b = export(&db, &second.inspection_id).unwrap();
        assert_ne!(a, b, "the second export reused the first one's files");
        assert!(a.is_file() && b.is_file());
    }

    #[test]
    fn a_result_computed_before_a_change_is_refused_and_leaves_no_history() {
        let db = db("changed");
        let running = in_flight(&db);
        let rows = history(&db).len();
        let mut p = profile();
        p.thresholds.hot_abs_delta_c = 9.0;
        save_board(&db.store, &db.cache, &p).unwrap();
        assert_eq!(
            commit(&db, running, None).unwrap_err(),
            CHANGED_DURING_INSPECTION
        );
        assert_eq!(history(&db).len(), rows);
        assert!(current(&db).is_none());

        let running = in_flight(&db);
        let rows = history(&db).len();
        set_golden(&db.store, &db.cache, "board-1", BoardSide::Front, &capture(1.0)).unwrap();
        assert_eq!(
            commit(&db, running, None).unwrap_err(),
            CHANGED_DURING_INSPECTION
        );
        assert_eq!(history(&db).len(), rows);

        // The other side's reference has nothing to do with this result.
        let running = in_flight(&db);
        set_golden(&db.store, &db.cache, "board-1", BoardSide::Back, &capture(1.0)).unwrap();
        commit(&db, running, None).unwrap();
    }

    #[test]
    fn a_manual_alignment_does_not_replace_a_newer_inspection() {
        let db = db("superseded");
        let running = in_flight(&db);
        let older = running.2.inspection_id.clone();
        let newer = inspect(&db).inspection_id;
        assert_eq!(commit(&db, running, Some(&older)).unwrap_err(), STALE_RESULT);
        assert_eq!(current(&db).unwrap().inspection_id, newer);
    }

    #[test]
    fn only_settings_that_affect_analysis_drop_results() {
        let db = db("settings");
        let zone = |id: &str| cb_core::BoardZone {
            id: id.into(),
            name: "U1".into(),
            side: BoardSide::Front,
            rect: cb_core::RectNorm {
                x: 0.2,
                y: 0.2,
                w: 0.1,
                h: 0.1,
            },
            component_class: None,
            notes: None,
        };
        type Change = fn(&mut BoardProfile, cb_core::BoardZone);
        let changes: [(&str, Change); 7] = [
            ("thresholds", |p, _| p.thresholds.min_blob_pixels = 9),
            ("board area", |p, _| p.board_roi.w = 0.5),
            ("back board area", |p, _| {
                p.board_roi_back = Some(cb_core::RectNorm { w: 0.5, ..p.board_roi })
            }),
            ("mask", |p, z| p.exclusion_zones.push(z)),
            ("component", |p, z| p.functional_zones.push(z)),
            ("emissivity", |p, _| p.emissivity_override = Some(0.8)),
            ("parallax", |p, _| p.parallax_offset = (3.0, 0.0)),
        ];
        for (what, change) in changes {
            save_board(&db.store, &db.cache, &profile()).unwrap();
            let id = inspect(&db).inspection_id;
            let mut p = profile();
            change(&mut p, zone("z"));
            save_board(&db.store, &db.cache, &p).unwrap();
            assert_eq!(
                export(&db, &id).err().as_deref(),
                Some(STALE_RESULT),
                "{what} left the old result usable"
            );
        }

        let mut base = profile();
        base.functional_zones.push(zone("z"));
        save_board(&db.store, &db.cache, &base).unwrap();
        let id = inspect(&db).inspection_id;
        let mut p = base.clone();
        p.name = "Renamed".into();
        p.revision = "Rev 2".into();
        p.soak_time_s = 5;
        p.expected_voltage_v = Some(5.0);
        p.current_limit_a = Some(1.0);
        p.alignment_mode = AlignmentMode::Handheld;
        p.functional_zones[0].notes = Some("note".into());
        save_board(&db.store, &db.cache, &p).unwrap();
        export(&db, &id).unwrap();
    }

    /// Damages a stored profile in place, as a newer or broken program version would.
    fn make_unreadable(dir: &Path) {
        let path = dir.join("cb_analyzer.db");
        let mut bytes = std::fs::read(&path).unwrap();
        let needle = b"\"alignment_mode\":\"fixed\"";
        let mut hits = 0;
        for i in 0..bytes.len() - needle.len() {
            if &bytes[i..i + needle.len()] == needle {
                bytes[i + needle.len() - 2] = b'X';
                hits += 1;
            }
        }
        assert!(hits > 0);
        std::fs::write(path, bytes).unwrap();
    }

    fn closed_with_unreadable_board(name: &str) -> PathBuf {
        let dir = tmp_dir(name);
        Store::open(&dir).unwrap().upsert_profile(&profile()).unwrap();
        make_unreadable(&dir);
        let store = Store::open(&dir).unwrap();
        assert_eq!(store.unreadable_profiles().unwrap(), ["board-1"]);
        dir
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_sample_board_is_not_added_beside_unreadable_boards() {
        let dir = closed_with_unreadable_board("preload");
        let store = Store::open(&dir).unwrap();
        preload_default_profile_if_empty(&store);
        assert_eq!(store.list_profiles().unwrap().len(), 0);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_over_an_unreadable_board_drops_its_results() {
        let dir = closed_with_unreadable_board("overwrite");
        let store = Mutex::new(Store::open(&dir).unwrap());
        let cache = Mutex::new(Caches::default());
        save_board(&store, &cache, &profile()).unwrap();
        assert_eq!(lock(&cache).generation("board-1", BoardSide::Front), 1);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_alignment_shows_the_unwarped_capture_and_is_saved_to_history() {
        let db = db("manual");
        let auto = inspect(&db);
        let cached = current(&db).unwrap();
        let (fw, fh) = cap_dimensions(
            cached.golden.visual_rgb.width(),
            cached.golden.visual_rgb.height(),
            960,
        );
        let raw = to_data_url_rgb(&cached.uut.extract_thermal_fov_rgb((0.0, 0.0), fw, fh)).unwrap();
        assert_eq!(auto.uut_raw_fov_rgb_url, raw);

        let by_hand = manual(&db, &auto.inspection_id).unwrap();
        assert_eq!(by_hand.uut_raw_fov_rgb_url, raw);
        assert_ne!(by_hand.uut_fov_rgb_url, raw, "the test needs a real warp");

        let rows = history(&db);
        assert_eq!(rows.len(), 2, "manual alignment was not saved");
        assert_eq!(rows[0].id, by_hand.inspection_id);
        let blob = lock(&db.store).blob_path(&rows[0].uut_file).unwrap();
        assert_eq!(std::fs::read(blob).unwrap(), capture(20.0));
        export(&db, &by_hand.inspection_id).unwrap();
    }

    #[test]
    fn importing_over_a_board_drops_its_results_but_a_copy_does_not() {
        let db = db("import");
        let bundle = lock(&db.store)
            .export_profile_bundle("board-1", db.dir.join("b"))
            .unwrap();
        let bundle = bundle.to_str().unwrap();
        let id = inspect(&db).inspection_id;

        assert!(import_board(&db.store, &db.cache, bundle, ImportPolicy::CreateOnly).is_err());
        let copy = import_board(&db.store, &db.cache, bundle, ImportPolicy::Copy).unwrap();
        assert_ne!(copy.profile.id, "board-1");
        export(&db, &id).unwrap();

        import_board(&db.store, &db.cache, bundle, ImportPolicy::Replace).unwrap();
        assert_eq!(export(&db, &id).unwrap_err(), STALE_RESULT);
    }

    #[test]
    fn a_calibrated_captures_scale_reaches_analysis() {
        let frame = |hot: bool| {
            let img = image::RgbImage::from_fn(160, 120, |x, y| {
                let luma = if hot && (70..90).contains(&x) && (50..70).contains(&y) {
                    255
                } else {
                    80 + ((x + y) / 4) as u8
                };
                image::Rgb([luma; 3])
            });
            encode_rgb_png_bytes(&img).unwrap()
        };
        let calibrated = |hot| {
            let cfg = UvcCalibrationConfig {
                t_min_c: 20.0,
                t_max_c: 60.0,
                mask_flir_c5_hud: false,
                target_width: W,
                target_height: H,
            };
            build_calibrated_uvc_fff(&[frame(hot)], &cfg).unwrap().fff_bytes
        };
        let db = db("scale");
        let mut p = profile();
        p.emissivity_override = Some(0.8);
        save_board(&db.store, &db.cache, &p).unwrap();
        set_golden(&db.store, &db.cache, "board-1", BoardSide::Front, &calibrated(false)).unwrap();
        // Read the reference back from disk, as after a restart.
        lock(&db.cache).purge_profile("board-1");

        let auto = run_inspection(
            &db.store,
            &db.cache,
            InspectionRequest {
                profile_id: "board-1",
                side: BoardSide::Front,
                mode: AlignmentMode::Fixed,
                source_name: "uut.fff".into(),
                uut_bytes: calibrated(true),
                allow_poor_match: false,
            },
        )
        .unwrap();
        let clipped = |payload: &InspectionPayload| {
            payload.report.notices.iter().any(|n| {
                matches!(n, cb_core::AnalysisNotice::ScaleClipped { max_c, .. } if *max_c == 60.0)
            })
        };
        assert!(clipped(&auto), "notices: {:?}", auto.report.notices);
        assert!(clipped(&manual(&db, &auto.inspection_id).unwrap()));

        let cached = current(&db).unwrap();
        let scale = CalibratedScale {
            min_c: 20.0,
            max_c: 60.0,
        };
        assert_eq!(cached.golden_scale, Some(scale));
        assert_eq!(cached.uut_scale, Some(scale));
        let ctx = analysis_context(&cached.uut, &cached.profile, cached.golden_scale, None);
        assert!(!ctx.emissivity_overridden);
    }

    #[test]
    fn a_partial_listing_is_marked_as_truncated() {
        let list = |truncated, incomplete| {
            CameraCaptureList::from(cb_camera::CaptureListing {
                items: Vec::new(),
                truncated,
                incomplete,
            })
            .truncated
        };
        assert!(!list(false, false));
        assert!(list(true, false));
        assert!(list(false, true));
    }

    #[test]
    fn a_listed_file_is_verified_only_when_its_size_is_known() {
        let folder = Some("DCIM".to_string());
        assert!(listed_item("o1", "a.jpg", folder.clone(), None, Some(1)).is_none());
        let item = listed_item("o1", "a.jpg", folder, Some(9), Some(1)).unwrap();
        assert_eq!(
            (item.folder_path.as_str(), item.size_bytes, item.modified_epoch_ms),
            ("DCIM", 9, Some(1))
        );
        assert_eq!(
            err_text(cb_camera::CameraError::ListChanged),
            "the camera's file list changed, refresh"
        );
    }

    #[test]
    fn manual_paths_become_shell_paths() {
        assert_eq!(
            shell_path(r"\\?\C:\Program Files\Приложение\manual\a.html"),
            r"C:\Program Files\Приложение\manual\a.html"
        );
        assert_eq!(
            shell_path(r"\\?\UNC\server\share\app\a.html"),
            r"\\server\share\app\a.html"
        );
        assert_eq!(shell_path(r"D:\a.html"), r"D:\a.html");
    }

    #[test]
    fn database_error_names_the_folder_and_reason_in_both_languages() {
        let text = database_error_text(Path::new(r"C:\data\cb"), "file is not a database");
        assert_eq!(text.matches(r"C:\data\cb").count(), 2);
        assert_eq!(text.matches("file is not a database").count(), 2);
        assert!(text.contains("cannot open its database"));
        assert!(text.contains("не смогла открыть базу данных"));
    }
}
