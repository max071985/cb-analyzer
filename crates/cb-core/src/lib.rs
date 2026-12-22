//! Pure-Rust radiometric FLIR C5 decoding, dual-mode RGB-driven alignment,
//! steep-gradient thermal anomaly detection, and offline report rendering.

#![forbid(unsafe_code)]

pub mod align;
pub mod analyze;
pub mod error;
pub mod flir;
pub mod profile;
pub mod render;
pub mod uvc;

pub use align::{
    AlignmentMethod, AlignmentQuality, AlignmentResult, LiveAlignmentScore, align_to_golden, align_to_golden_with,
    align_with_manual_points, cap_dimensions, score_live_frame,
};
pub use analyze::{
    AnalysisContext, AnalysisNotice, AnalysisReport, AnomalyPolarity, BoardThermalStats, Severity,
    ThermalAnomaly, ThroughBoardMatch, Verdict, analyze_aligned_board, analyze_aligned_board_with,
    correlate_front_back,
};
pub use error::CoreError;
pub use flir::{CameraCalibration, CaptureSource, FlirRjpegSource, PipInfo, ThermalFrame};
pub use profile::{AlignmentMode, AnomalyThresholds, BoardProfile, BoardSide, BoardZone, RectNorm};
pub use render::{
    encode_rgb_png_bytes, encode_rgba_png_bytes, escape_html, notice_text,
    recommended_render_scale, render_delta_image, render_delta_map_image,
    render_edge_wireframe_rgba, render_heat_blend_rgb, render_overlay_rgb, render_thermal_image,
    render_thermal_png, verdict_headline, write_comparison_report_html,
};
pub use uvc::{
    CalibratedScale, UVC_CALIBRATED_CAMERA_MODEL, UvcCalibrationConfig, UvcCaptureOutput,
    build_calibrated_uvc_fff, effective_mode, encode_calibrated_fff_bytes, is_calibrated_video,
    read_calibrated_scale,
};
