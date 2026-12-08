use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use cb_core::flir::decode_flir_rjpeg_bytes;
use cb_core::{
    AlignmentMode, AlignmentResult, AnalysisReport, BoardProfile, BoardSide, LiveAlignmentScore,
    RectNorm, ThermalFrame, ThroughBoardMatch, align_to_golden, align_with_manual_points,
    analyze_aligned_board, correlate_front_back, encode_rgb_png_bytes, encode_rgba_png_bytes,
    render_delta_image, render_edge_wireframe_rgba, render_overlay_rgb, render_thermal_image,
    score_live_frame, write_comparison_report_html,
};
use cb_store::{InspectionRecord, ProfileRecord, Store};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State};

struct CachedInspection {
    profile: BoardProfile,
    golden: ThermalFrame,
    aligned: AlignmentResult,
    report: AnalysisReport,
}

struct AppState {
    store: Mutex<Store>,
    watcher: Mutex<Option<RecommendedWatcher>>,
    last_cached: Mutex<Option<CachedInspection>>,
}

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
    pub overlay_rgb_url: String,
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
    let bytes = encode_rgb_png_bytes(img).map_err(|e| e.to_string())?;
    Ok(format!("data:image/png;base64,{}", B64.encode(bytes)))
}

fn to_data_url_rgba(img: &image::RgbaImage) -> Result<String, String> {
    let bytes = encode_rgba_png_bytes(img).map_err(|e| e.to_string())?;
    Ok(format!("data:image/png;base64,{}", B64.encode(bytes)))
}

fn build_golden_payload(
    record: ProfileRecord,
    side: BoardSide,
    frame: &ThermalFrame,
) -> Result<GoldenPreviewPayload, String> {
    let (min_c, max_c, median_c, p95_c) = frame.summary_stats();
    let fov_rgb = frame.extract_thermal_fov_rgb(
        record.profile.parallax_offset,
        frame.visual_rgb.width(),
        frame.visual_rgb.height(),
    );
    let thermal_img = render_thermal_image(
        &frame.temp_c,
        frame.thermal_width,
        frame.thermal_height,
        min_c,
        max_c,
        4,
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

fn build_inspection_payload(
    golden: &ThermalFrame,
    aligned: &AlignmentResult,
    report: &AnalysisReport,
    profile: &BoardProfile,
) -> Result<InspectionPayload, String> {
    let w = golden.thermal_width;
    let h = golden.thermal_height;
    let t_min = report.stats.gold_min_c.min(report.stats.uut_min_c).min(20.0);
    let t_max = report.stats.gold_max_c.max(report.stats.uut_max_c).max(40.0);

    let gold_img = render_thermal_image(&golden.temp_c, w, h, t_min, t_max, 4);
    let uut_img = render_thermal_image(&aligned.aligned_uut_temp_c, w, h, t_min, t_max, 4);
    let delta_img = render_delta_image(&report.env_delta_map, w, h, 20.0, 4);
    let overlay_img = render_overlay_rgb(&aligned.aligned_uut_fov_rgb, report, w, h, profile);

    Ok(InspectionPayload {
        report: report.clone(),
        overlay_rgb_url: to_data_url_rgb(&overlay_img)?,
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

#[tauri::command]
fn list_profiles(state: State<'_, AppState>) -> Result<Vec<ProfileRecord>, String> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    store.list_profiles().map_err(|e| e.to_string())
}

#[tauri::command]
fn save_profile(
    profile: BoardProfile,
    state: State<'_, AppState>,
) -> Result<ProfileRecord, String> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    store.upsert_profile(&profile).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_profile(id: String, state: State<'_, AppState>) -> Result<(), String> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    store.delete_profile(&id).map_err(|e| e.to_string())
}

#[tauri::command]
fn upload_golden_from_path(
    profile_id: String,
    side: BoardSide,
    file_path: String,
    state: State<'_, AppState>,
) -> Result<GoldenPreviewPayload, String> {
    let bytes = std::fs::read(&file_path).map_err(|e| e.to_string())?;
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let (record, frame) = store
        .set_golden_rjpeg(&profile_id, side, &bytes)
        .map_err(|e| e.to_string())?;
    build_golden_payload(record, side, &frame)
}

#[tauri::command]
fn get_golden_preview(
    profile_id: String,
    side: BoardSide,
    state: State<'_, AppState>,
) -> Result<GoldenPreviewPayload, String> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let record = store.get_profile(&profile_id).map_err(|e| e.to_string())?;
    let frame = store
        .load_golden_frame(&profile_id, side)
        .map_err(|e| e.to_string())?;
    build_golden_payload(record, side, &frame)
}

#[tauri::command]
fn run_inspection_from_path(
    profile_id: String,
    side: BoardSide,
    mode: AlignmentMode,
    file_path: String,
    state: State<'_, AppState>,
) -> Result<InspectionPayload, String> {
    let uut_bytes = std::fs::read(&file_path).map_err(|e| e.to_string())?;
    let src_name = PathBuf::from(&file_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("uut.jpg")
        .to_string();

    let (profile, golden) = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        let rec = store.get_profile(&profile_id).map_err(|e| e.to_string())?;
        let g = store
            .load_golden_frame(&profile_id, side)
            .map_err(|e| e.to_string())?;
        (rec.profile, g)
    };

    let uut = decode_flir_rjpeg_bytes(&uut_bytes, src_name, profile.emissivity_override)
        .map_err(|e| e.to_string())?;
    let aligned =
        align_to_golden(&golden, &uut, &profile, Some(mode)).map_err(|e| e.to_string())?;
    let report = analyze_aligned_board(
        &golden,
        &uut.source_name,
        &aligned.aligned_uut_temp_c,
        aligned.quality.clone(),
        side,
        &profile,
    );

    {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        store
            .save_inspection(&profile_id, side, mode, &uut_bytes, &report)
            .map_err(|e| e.to_string())?;
    }

    let payload = build_inspection_payload(&golden, &aligned, &report, &profile)?;

    {
        let mut cache = state.last_cached.lock().map_err(|e| e.to_string())?;
        *cache = Some(CachedInspection {
            profile,
            golden,
            aligned,
            report,
        });
    }

    Ok(payload)
}

#[tauri::command]
fn run_manual_alignment(
    uut_pts_norm: [(f32, f32); 4],
    gold_pts_norm: [(f32, f32); 4],
    state: State<'_, AppState>,
) -> Result<InspectionPayload, String> {
    let mut cache = state.last_cached.lock().map_err(|e| e.to_string())?;
    let cached = cache
        .as_mut()
        .ok_or_else(|| "No active inspection loaded to manually align".to_string())?;

    // Reconstruct a ThermalFrame for UUT from the last cached inspection isn't needed if we
    // keep the raw uut frame; actually we can decode the latest inspection blob or store UUT frame.
    // Even simpler: use `golden` and re-read last inspection's uut_blob from store.
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let hist = store
        .list_inspections(&cached.profile.id, 1)
        .map_err(|e| e.to_string())?;
    let latest = hist
        .first()
        .ok_or_else(|| "No saved UUT capture found for manual alignment".to_string())?;
    let uut_bytes =
        std::fs::read(store.blobs_dir().join(&latest.uut_file)).map_err(|e| e.to_string())?;
    let uut = decode_flir_rjpeg_bytes(
        &uut_bytes,
        cached.report.uut_source.clone(),
        cached.profile.emissivity_override,
    )
    .map_err(|e| e.to_string())?;

    let aligned = align_with_manual_points(
        &cached.golden,
        &uut,
        &cached.profile,
        uut_pts_norm,
        gold_pts_norm,
    )
    .map_err(|e| e.to_string())?;
    let report = analyze_aligned_board(
        &cached.golden,
        &uut.source_name,
        &aligned.aligned_uut_temp_c,
        aligned.quality.clone(),
        cached.report.side,
        &cached.profile,
    );

    let payload = build_inspection_payload(&cached.golden, &aligned, &report, &cached.profile)?;
    cached.aligned = aligned;
    cached.report = report;
    Ok(payload)
}

#[tauri::command]
fn correlate_sides(
    front_report: AnalysisReport,
    back_report: AnalysisReport,
) -> Vec<ThroughBoardMatch> {
    correlate_front_back(&front_report, &back_report, 0.15)
}

#[tauri::command]
fn export_html_report(out_dir: String, state: State<'_, AppState>) -> Result<String, String> {
    let cache = state.last_cached.lock().map_err(|e| e.to_string())?;
    let cached = cache
        .as_ref()
        .ok_or_else(|| "Run an inspection before exporting a report".to_string())?;
    let out_path = PathBuf::from(&out_dir);
    write_comparison_report_html(
        &out_path,
        &cached.golden,
        &cached.aligned.aligned_uut_temp_c,
        &cached.aligned.aligned_uut_fov_rgb,
        &cached.report,
        &cached.profile,
    )
    .map_err(|e| e.to_string())?;
    Ok(out_path.join("report.html").display().to_string())
}

#[tauri::command]
fn export_profile_bundle(
    profile_id: String,
    out_path: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    store
        .export_profile_bundle(&profile_id, &out_path)
        .map_err(|e| e.to_string())?;
    Ok(out_path)
}

#[tauri::command]
fn import_profile_bundle(
    bundle_path: String,
    state: State<'_, AppState>,
) -> Result<ProfileRecord, String> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    store
        .import_profile_bundle(&bundle_path)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn score_live_frame_b64(
    profile_id: String,
    side: BoardSide,
    mode: AlignmentMode,
    jpeg_b64: String,
    state: State<'_, AppState>,
) -> Result<LiveAlignmentScore, String> {
    let raw_b64 = jpeg_b64
        .split(',')
        .next_back()
        .unwrap_or(&jpeg_b64);
    let img_bytes = B64.decode(raw_b64).map_err(|e| e.to_string())?;
    let (profile, golden) = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        let rec = store.get_profile(&profile_id).map_err(|e| e.to_string())?;
        let g = store
            .load_golden_frame(&profile_id, side)
            .map_err(|e| e.to_string())?;
        (rec.profile, g)
    };
    score_live_frame(&golden, &img_bytes, &profile, mode).map_err(|e| e.to_string())
}

#[tauri::command]
fn start_watch_folder(
    folder_path: String,
    app_handle: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let path = PathBuf::from(&folder_path);
    if !path.is_dir() {
        return Err(format!("Not a directory: {folder_path}"));
    }
    let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        if let Ok(event) = res
            && matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_))
        {
            for p in event.paths {
                if let Some(ext) = p.extension().and_then(|e| e.to_str())
                    && (ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg"))
                {
                    let _ = app_handle.emit("flir-file-detected", p.display().to_string());
                }
            }
        }
    })
    .map_err(|e| e.to_string())?;

    watcher
        .watch(&path, RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;

    let mut guard = state.watcher.lock().map_err(|e| e.to_string())?;
    *guard = Some(watcher);
    Ok(())
}

#[tauri::command]
fn stop_watch_folder(state: State<'_, AppState>) -> Result<(), String> {
    let mut guard = state.watcher.lock().map_err(|e| e.to_string())?;
    *guard = None;
    Ok(())
}

#[tauri::command]
fn list_inspections(
    profile_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<InspectionRecord>, String> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    store
        .list_inspections(&profile_id, 25)
        .map_err(|e| e.to_string())
}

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
            let data_dir = app
                .path()
                .app_local_data_dir()
                .unwrap_or_else(|_| PathBuf::from("./cb-analyzer-data"));
            let store = Store::open(data_dir)?;
            preload_default_profile_if_empty(&store);
            app.manage(AppState {
                store: Mutex::new(store),
                watcher: Mutex::new(None),
                last_cached: Mutex::new(None),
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
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
