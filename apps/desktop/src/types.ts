export type AlignmentMode = "fixed" | "handheld";
export type BoardSide = "front" | "back";
export type AnomalyPolarity = "hot" | "cold";
export type Severity = "info" | "warning" | "critical";

export interface RectNorm {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface BoardZone {
  id: string;
  name: string;
  side: BoardSide;
  rect: RectNorm;
  component_class: string | null;
  notes: string | null;
}

export interface AnomalyThresholds {
  hot_abs_delta_c: number;
  hot_rel_delta_c: number;
  cold_abs_delta_c: number;
  cold_rel_delta_c: number;
  max_temp_alarm_c: number;
  spatial_tolerance_px: number;
  min_blob_pixels: number;
}

export interface BoardProfile {
  id: string;
  name: string;
  revision: string;
  alignment_mode: AlignmentMode;
  soak_time_s: number;
  expected_voltage_v: number | null;
  current_limit_a: number | null;
  emissivity_override: number | null;
  parallax_offset: [number, number];
  board_roi: RectNorm;
  exclusion_zones: BoardZone[];
  functional_zones: BoardZone[];
  thresholds: AnomalyThresholds;
}

export interface ProfileRecord {
  profile: BoardProfile;
  golden_front_file: string | null;
  golden_back_file: string | null;
  created_at: string;
  updated_at: string;
}

export interface AlignmentQuality {
  mode: AlignmentMode;
  raw_matches: number;
  inliers: number;
  inlier_ratio: number;
  mean_reproj_err_px: number;
  scale_factor: number;
  rotation_deg: number;
  center_shift_px: number;
  thermal_polish_px: [number, number];
  confidence_score: number;
  passed: boolean;
  guidance: string[];
}

export interface ThermalAnomaly {
  id: number;
  polarity: AnomalyPolarity;
  severity: Severity;
  side: BoardSide;
  area_px: number;
  bbox_thermal: [number, number, number, number];
  centroid_norm: [number, number];
  peak_uut_c: number;
  peak_gold_c: number;
  peak_raw_delta_c: number;
  peak_rel_delta_c: number;
  peak_env_delta_c: number;
  matched_zones: string[];
  triage_hints: string[];
}

export interface BoardThermalStats {
  valid_roi_pixels: number;
  total_roi_pixels?: number;
  gold_min_c: number;
  gold_max_c: number;
  gold_median_c: number;
  gold_p95_c: number;
  uut_min_c: number;
  uut_max_c: number;
  uut_median_c: number;
  uut_p95_c: number;
  raw_delta_min_c: number;
  raw_delta_median_c: number;
  raw_delta_max_c: number;
  rel_delta_min_c: number;
  rel_delta_max_c: number;
  env_delta_min_c: number;
  env_delta_max_c: number;
  global_shift_warning: string | null;
  roi_coverage_warning?: string | null;
}

export interface AnalysisReport {
  profile_id: string;
  side: BoardSide;
  golden_source: string;
  uut_source: string;
  alignment: AlignmentQuality;
  stats: BoardThermalStats;
  anomalies: ThermalAnomaly[];
}

export interface ThroughBoardMatch {
  front_anomaly_id: number;
  back_anomaly_id: number;
  polarity: AnomalyPolarity;
  distance_norm: number;
  front_peak_env_c: number;
  back_peak_env_c: number;
  summary: string;
}

export interface InspectionRecord {
  id: string;
  profile_id: string;
  side: BoardSide;
  mode: AlignmentMode;
  uut_file: string;
  report: AnalysisReport;
  created_at: string;
}

export interface GoldenPreviewPayload {
  record: ProfileRecord;
  side: BoardSide;
  clean_rgb_url: string;
  thermal_url: string;
  wireframe_url: string;
  min_c: number;
  max_c: number;
  median_c: number;
  p95_c: number;
  camera_model: string;
}

export interface InspectionPayload {
  report: AnalysisReport;
  blend_url: string;
  delta_map_url: string;
  uut_thermal_url: string;
  golden_thermal_url: string;
  uut_fov_rgb_url: string;
  golden_fov_rgb_url: string;
  thermal_width: number;
  thermal_height: number;
  aligned_uut_temp_c: number[];
  golden_temp_c: number[];
  env_delta_map: number[];
  t_min: number;
  t_max: number;
  /** `CameraInfo` model of the capture and the reference (see `captureMethods.ts`). */
  uut_camera_model: string;
  golden_camera_model: string;
  /** Handheld was requested but Stand was used, because calibrated video is involved. */
  forced_stand: boolean;
}

export interface LiveAlignmentScore {
  quality: AlignmentQuality;
  board_quad_norm: [[number, number], [number, number], [number, number], [number, number]] | null;
}

export type UpdateStatus = "up_to_date" | "update_available" | "no_releases";

export interface UpdateCheckResult {
  status: UpdateStatus;
  current_version: string;
  latest_version: string | null;
  release_name: string | null;
  release_url: string | null;
  download_url: string | null;
  asset_name: string | null;
  published_at: string | null;
  notes: string | null;
}

export interface CameraDeviceInfo {
  device_id: string;
  friendly_name: string;
  manufacturer: string;
  description: string;
  is_flir: boolean;
  supports_remote_capture: boolean;
}

export interface CameraCaptureItem {
  object_id: string;
  file_name: string;
  folder_path: string;
  size_bytes: number;
  modified_epoch_ms: number | null;
}

export interface ImportedCameraCapture {
  local_path: string;
  file_name: string;
  size_bytes: number;
  camera_model: string;
  thermal_width: number;
  thermal_height: number;
  /** Calibrated video capture only. */
  frames_averaged: number | null;
  clipped_low_pct: number | null;
  clipped_high_pct: number | null;
}

/** What a newly watched folder already holds, so the app can point out a wrong folder. */
export interface WatchFolderSummary {
  /** `.jpg` / `.jpeg` / `.fff` files directly in the folder (only these are watched). */
  captures_here: number;
  /** Other images directly in the folder (PNG, BMP, TIFF…): screenshots or exports. */
  other_images_here: number;
  /** Direct subfolders holding captures, most captures first. */
  subfolders_with_captures: { path: string; name: string; captures: number }[];
}

export interface CameraCaptureEvent {
  device_id: string;
  object_id: string;
  file_name: string;
  local_path: string;
  size_bytes: number;
  camera_model: string;
}
