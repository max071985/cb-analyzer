use crate::align::AlignmentQuality;
use crate::flir::{CameraCalibration, ThermalFrame};
use crate::uvc::CalibratedScale;
use crate::profile::{BoardProfile, BoardSide, RectNorm};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnomalyPolarity {
    Hot,
    Cold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThermalAnomaly {
    pub id: usize,
    pub polarity: AnomalyPolarity,
    pub severity: Severity,
    pub side: BoardSide,
    pub area_px: usize,
    /// `(x_min, y_min, x_max, y_max)` inclusive in thermal pixel coords.
    pub bbox_thermal: (usize, usize, usize, usize),
    /// Normalized `(0..1, 0..1)` centroid in thermal FOV.
    pub centroid_norm: (f32, f32),
    pub peak_uut_c: f32,
    pub peak_gold_c: f32,
    pub peak_raw_delta_c: f32,
    pub peak_rel_delta_c: f32,
    pub peak_env_delta_c: f32,
    pub matched_zones: Vec<String>,
    pub triage_hints: Vec<String>,
    /// The hottest pixels sit at the top of a calibrated-video scale: the real part may be hotter.
    #[serde(default)]
    pub at_scale_max: bool,
}

/// Overall result, in the order the UI must check it. `None` in reports saved before 0.4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Too little of the board could be compared to say anything.
    NotChecked,
    /// The alignment did not pass: findings and their absence prove nothing.
    Weak,
    Suspects,
    Clear,
}

/// Caveats the user must see next to the verdict. Tagged so the UI can translate them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnalysisNotice {
    /// Part of the board area has no temperature in the reference.
    ReferenceGap { pct: f32 },
    /// The two files were decoded with different emissivity settings.
    EmissivityMismatch { golden: f32, uut: f32 },
    /// The two files were decoded with different reflected temperatures.
    ReflectedTempMismatch { golden_c: f32, uut_c: f32 },
    /// Pixels at the top of a calibrated-video scale: true temperature unknown.
    ScaleClipped { max_c: f32, pixels: usize },
    /// Aligned by temperature only: board and side were not verified.
    BoardNotVerified,
}

/// Optional facts about the two captures that the temperature matrices do not carry.
#[derive(Debug, Clone, Default)]
pub struct AnalysisContext {
    pub uut_calibration: Option<CameraCalibration>,
    pub golden_scale: Option<CalibratedScale>,
    pub uut_scale: Option<CalibratedScale>,
    /// Temperatures were decoded with a board-level emissivity override (file values unused).
    pub emissivity_overridden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardThermalStats {
    pub valid_roi_pixels: usize,
    #[serde(default)]
    pub total_roi_pixels: usize,
    pub gold_min_c: f32,
    pub gold_max_c: f32,
    pub gold_median_c: f32,
    pub gold_p95_c: f32,
    pub uut_min_c: f32,
    pub uut_max_c: f32,
    pub uut_median_c: f32,
    pub uut_p95_c: f32,
    pub raw_delta_min_c: f32,
    pub raw_delta_median_c: f32,
    pub raw_delta_max_c: f32,
    pub rel_delta_min_c: f32,
    pub rel_delta_max_c: f32,
    pub env_delta_min_c: f32,
    pub env_delta_max_c: f32,
    pub global_shift_warning: Option<String>,
    #[serde(default)]
    pub roi_coverage_warning: Option<String>,
    /// Board-area pixels (masks excluded) with no temperature in the reference.
    #[serde(default)]
    pub reference_gap_pixels: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisReport {
    pub profile_id: String,
    pub side: BoardSide,
    pub golden_source: String,
    pub uut_source: String,
    pub alignment: AlignmentQuality,
    pub stats: BoardThermalStats,
    pub anomalies: Vec<ThermalAnomaly>,
    /// Per-pixel signed envelope delta (for heatmap visualization, 0 inside ROI neutral band).
    #[serde(skip)]
    pub env_delta_map: Vec<f32>,
    /// Per-pixel raw delta (`uut - gold`), `NaN` outside valid ROI.
    #[serde(skip)]
    pub raw_delta_map: Vec<f32>,
    #[serde(default)]
    pub verdict: Option<Verdict>,
    #[serde(default)]
    pub notices: Vec<AnalysisNotice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThroughBoardMatch {
    pub front_anomaly_id: usize,
    pub back_anomaly_id: usize,
    pub polarity: AnomalyPolarity,
    pub distance_norm: f32,
    pub front_peak_env_c: f32,
    pub back_peak_env_c: f32,
    pub summary: String,
}

/// Runs steep-gradient envelope thermal comparison and connected-component blob analysis.
pub fn analyze_aligned_board(
    golden: &ThermalFrame,
    uut_source: &str,
    aligned_uut_temp_c: &[f32],
    alignment: AlignmentQuality,
    side: BoardSide,
    profile: &BoardProfile,
) -> AnalysisReport {
    analyze_aligned_board_with(
        golden,
        uut_source,
        aligned_uut_temp_c,
        alignment,
        side,
        profile,
        &AnalysisContext::default(),
    )
}

/// [`analyze_aligned_board`] with what is known about the two captures (scales, settings).
pub fn analyze_aligned_board_with(
    golden: &ThermalFrame,
    uut_source: &str,
    aligned_uut_temp_c: &[f32],
    alignment: AlignmentQuality,
    side: BoardSide,
    profile: &BoardProfile,
    _ctx: &AnalysisContext,
) -> AnalysisReport {
    let w = golden.thermal_width;
    let h = golden.thermal_height;
    let n = w * h;
    let th = &profile.thresholds;

    let mut roi_mask = vec![false; n];
    let mut raw_delta_map = vec![f32::NAN; n];
    let mut raw_vals = Vec::with_capacity(n);
    let mut gold_vals = Vec::with_capacity(n);
    let mut uut_vals = Vec::with_capacity(n);

    let mut total_roi_pixels = 0usize;
    for y in 0..h {
        let ny = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let nx = (x as f32 + 0.5) / w as f32;
            let idx = y * w + x;
            if !profile.board_roi.contains(nx, ny) {
                continue;
            }
            let excluded = profile
                .exclusion_zones
                .iter()
                .any(|z| z.side == side && z.rect.contains(nx, ny));
            if excluded {
                continue;
            }
            let g = golden.temp_c[idx];
            if !g.is_finite() {
                continue;
            }
            total_roi_pixels += 1;
            let u = aligned_uut_temp_c[idx];
            if !u.is_finite() {
                continue;
            }
            roi_mask[idx] = true;
            let d = u - g;
            raw_delta_map[idx] = d;
            raw_vals.push(d);
            gold_vals.push(g);
            uut_vals.push(u);
        }
    }

    let median_delta = median_of(&raw_vals);
    let r = th.spatial_tolerance_px as isize;

    let mut env_delta_map = vec![0.0f32; n];
    let mut rel_vals = Vec::with_capacity(raw_vals.len());
    let mut env_vals = Vec::with_capacity(raw_vals.len());
    let mut hot_mask = vec![false; n];
    let mut cold_mask = vec![false; n];

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            if !roi_mask[idx] {
                continue;
            }
            let u = aligned_uut_temp_c[idx];
            let g = golden.temp_c[idx];
            let rel_d = (u - g) - median_delta;
            rel_vals.push(rel_d);

            // Compute [g_min, g_max] over (2r+1)x(2r+1) neighborhood on Golden
            let mut g_min = f32::INFINITY;
            let mut g_max = f32::NEG_INFINITY;
            for dy in -r..=r {
                let yy = y as isize + dy;
                if yy < 0 || yy >= h as isize {
                    continue;
                }
                for dx in -r..=r {
                    let xx = x as isize + dx;
                    if xx < 0 || xx >= w as isize {
                        continue;
                    }
                    let gv = golden.temp_c[yy as usize * w + xx as usize];
                    if gv.is_finite() {
                        g_min = g_min.min(gv);
                        g_max = g_max.max(gv);
                    }
                }
            }

            let env_abs = interval_delta(u, g_min, g_max);
            let env_rel = interval_delta(u - median_delta, g_min, g_max);
            let env_best = if env_abs.abs() >= env_rel.abs() {
                env_abs
            } else {
                env_rel
            };
            env_delta_map[idx] = env_best;
            env_vals.push(env_best);

            let is_hot = env_abs >= th.hot_abs_delta_c
                || env_rel >= th.hot_rel_delta_c
                || u >= th.max_temp_alarm_c;
            let is_cold = env_abs <= th.cold_abs_delta_c || env_rel <= th.cold_rel_delta_c;

            if is_hot {
                hot_mask[idx] = true;
            } else if is_cold {
                cold_mask[idx] = true;
            }
        }
    }

    let mut anomalies = Vec::new();
    collect_blobs(
        &hot_mask,
        AnomalyPolarity::Hot,
        w,
        h,
        side,
        profile,
        &golden.temp_c,
        aligned_uut_temp_c,
        &raw_delta_map,
        &env_delta_map,
        median_delta,
        &mut anomalies,
    );
    collect_blobs(
        &cold_mask,
        AnomalyPolarity::Cold,
        w,
        h,
        side,
        profile,
        &golden.temp_c,
        aligned_uut_temp_c,
        &raw_delta_map,
        &env_delta_map,
        median_delta,
        &mut anomalies,
    );

    anomalies.sort_by(|a, b| {
        b.peak_env_delta_c
            .abs()
            .total_cmp(&a.peak_env_delta_c.abs())
    });
    for (i, a) in anomalies.iter_mut().enumerate() {
        a.id = i + 1;
    }

    let (g_min, g_max, g_med, g_p95) = quantiles(&gold_vals);
    let (u_min, u_max, u_med, u_p95) = quantiles(&uut_vals);
    let (rd_min, rd_max, rd_med, _) = quantiles(&raw_vals);
    let (rel_min, rel_max, _, _) = quantiles(&rel_vals);
    let (env_min, env_max, _, _) = quantiles(&env_vals);

    let global_shift_warning = if median_delta.abs() > 3.0 {
        Some(format!(
            "Board median is {median_delta:+.1}°C vs Golden (check ambient temp, soak timer, or global power rail droop/overload)."
        ))
    } else {
        None
    };

    let valid_roi_pixels = raw_vals.len();
    let roi_coverage_warning = if total_roi_pixels > 0
        && valid_roi_pixels * 10 < total_roi_pixels * 9
    {
        let missing_pct = (((total_roi_pixels - valid_roi_pixels) as f32
            / total_roi_pixels as f32)
            * 100.0)
            .round()
            .clamp(1.0, 100.0);
        Some(format!(
            "{missing_pct:.0}% of the board area was outside this capture and could not be checked (move back or reframe to inspect the full board)."
        ))
    } else {
        None
    };

    let stats = BoardThermalStats {
        valid_roi_pixels,
        total_roi_pixels,
        gold_min_c: g_min,
        gold_max_c: g_max,
        gold_median_c: g_med,
        gold_p95_c: g_p95,
        uut_min_c: u_min,
        uut_max_c: u_max,
        uut_median_c: u_med,
        uut_p95_c: u_p95,
        raw_delta_min_c: rd_min,
        raw_delta_median_c: rd_med,
        raw_delta_max_c: rd_max,
        rel_delta_min_c: rel_min,
        rel_delta_max_c: rel_max,
        env_delta_min_c: env_min,
        env_delta_max_c: env_max,
        global_shift_warning,
        roi_coverage_warning,
        reference_gap_pixels: 0,
    };

    AnalysisReport {
        profile_id: profile.id.clone(),
        side,
        golden_source: golden.source_name.clone(),
        uut_source: uut_source.to_string(),
        alignment,
        stats,
        anomalies,
        env_delta_map,
        raw_delta_map,
        verdict: None,
        notices: Vec::new(),
    }
}

/// Correlates front-side and back-side anomalies by mirroring back normalized X (`1.0 - x`).
pub fn correlate_front_back(
    front: &AnalysisReport,
    back: &AnalysisReport,
    max_dist_norm: f32,
) -> Vec<ThroughBoardMatch> {
    let mut matches = Vec::new();
    for fa in &front.anomalies {
        for ba in &back.anomalies {
            if fa.polarity != ba.polarity {
                continue;
            }
            let mirrored_bx = 1.0 - ba.centroid_norm.0;
            let dx = fa.centroid_norm.0 - mirrored_bx;
            let dy = fa.centroid_norm.1 - ba.centroid_norm.1;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= max_dist_norm {
                let kind = match fa.polarity {
                    AnomalyPolarity::Hot => "through-board hotspot (high-power IC / internal short)",
                    AnomalyPolarity::Cold => "through-board cold zone (unpowered stage)",
                };
                matches.push(ThroughBoardMatch {
                    front_anomaly_id: fa.id,
                    back_anomaly_id: ba.id,
                    polarity: fa.polarity,
                    distance_norm: dist,
                    front_peak_env_c: fa.peak_env_delta_c,
                    back_peak_env_c: ba.peak_env_delta_c,
                    summary: format!(
                        "Front #{} ({:+.1}°C) aligns with Back #{} ({:+.1}°C) at dist={:.3} -> likely {}",
                        fa.id, fa.peak_env_delta_c, ba.id, ba.peak_env_delta_c, dist, kind
                    ),
                });
            }
        }
    }
    matches
}

fn interval_delta(val: f32, g_min: f32, g_max: f32) -> f32 {
    if val > g_max {
        val - g_max
    } else if val < g_min {
        val - g_min
    } else {
        0.0
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_blobs(
    mask: &[bool],
    polarity: AnomalyPolarity,
    w: usize,
    h: usize,
    side: BoardSide,
    profile: &BoardProfile,
    gold: &[f32],
    uut: &[f32],
    raw_delta: &[f32],
    env_delta: &[f32],
    median_delta: f32,
    out: &mut Vec<ThermalAnomaly>,
) {
    let mut visited = vec![false; w * h];
    let mut queue = VecDeque::new();

    for sy in 0..h {
        for sx in 0..w {
            let start = sy * w + sx;
            if !mask[start] || visited[start] {
                continue;
            }
            visited[start] = true;
            queue.push_back((sx, sy));
            let mut pixels = Vec::new();

            while let Some((cx, cy)) = queue.pop_front() {
                pixels.push((cx, cy));
                for dy in -1isize..=1 {
                    let ny = cy as isize + dy;
                    if ny < 0 || ny >= h as isize {
                        continue;
                    }
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = cx as isize + dx;
                        if nx < 0 || nx >= w as isize {
                            continue;
                        }
                        let idx = ny as usize * w + nx as usize;
                        if mask[idx] && !visited[idx] {
                            visited[idx] = true;
                            queue.push_back((nx as usize, ny as usize));
                        }
                    }
                }
            }

            if pixels.len() < profile.thresholds.min_blob_pixels {
                continue;
            }

            let mut x_min = w;
            let mut y_min = h;
            let mut x_max = 0usize;
            let mut y_max = 0usize;
            let mut sum_x = 0.0f64;
            let mut sum_y = 0.0f64;
            let mut best_idx = start;
            let mut best_abs_env = -1.0f32;

            for &(px, py) in &pixels {
                x_min = x_min.min(px);
                y_min = y_min.min(py);
                x_max = x_max.max(px);
                y_max = y_max.max(py);
                sum_x += px as f64;
                sum_y += py as f64;
                let idx = py * w + px;
                let ae = env_delta[idx].abs();
                if ae > best_abs_env {
                    best_abs_env = ae;
                    best_idx = idx;
                }
            }

            let cx_norm = (sum_x / pixels.len() as f64 + 0.5) as f32 / w as f32;
            let cy_norm = (sum_y / pixels.len() as f64 + 0.5) as f32 / h as f32;

            let blob_rect = RectNorm {
                x: x_min as f32 / w as f32,
                y: y_min as f32 / h as f32,
                w: (x_max - x_min + 1) as f32 / w as f32,
                h: (y_max - y_min + 1) as f32 / h as f32,
            };

            let matched_zones: Vec<String> = profile
                .functional_zones
                .iter()
                .filter(|z| z.side == side && z.rect.intersects(&blob_rect))
                .map(|z| z.name.clone())
                .collect();

            let peak_uut_c = uut[best_idx];
            let peak_gold_c = gold[best_idx];
            let peak_raw_delta_c = raw_delta[best_idx];
            let peak_rel_delta_c = peak_raw_delta_c - median_delta;
            let peak_env_delta_c = env_delta[best_idx];

            let severity = match polarity {
                AnomalyPolarity::Hot => {
                    if peak_env_delta_c >= 12.0 || peak_uut_c >= profile.thresholds.max_temp_alarm_c {
                        Severity::Critical
                    } else if peak_env_delta_c >= 6.0 {
                        Severity::Warning
                    } else {
                        Severity::Info
                    }
                }
                AnomalyPolarity::Cold => {
                    if peak_env_delta_c <= -8.0 {
                        Severity::Critical
                    } else if peak_env_delta_c <= -4.5 {
                        Severity::Warning
                    } else {
                        Severity::Info
                    }
                }
            };

            let triage_hints = build_triage_hints(polarity, peak_uut_c, peak_env_delta_c, median_delta);

            out.push(ThermalAnomaly {
                id: 0,
                polarity,
                severity,
                side,
                area_px: pixels.len(),
                bbox_thermal: (x_min, y_min, x_max, y_max),
                centroid_norm: (cx_norm, cy_norm),
                peak_uut_c,
                peak_gold_c,
                peak_raw_delta_c,
                peak_rel_delta_c,
                peak_env_delta_c,
                matched_zones,
                triage_hints,
                at_scale_max: false,
            });
        }
    }
}

fn build_triage_hints(
    polarity: AnomalyPolarity,
    peak_uut_c: f32,
    peak_env_delta_c: f32,
    median_delta: f32,
) -> Vec<String> {
    let mut hints = Vec::new();
    match polarity {
        AnomalyPolarity::Hot => {
            hints.push(format!(
                "Hotspot at {peak_uut_c:.1}°C ({peak_env_delta_c:+.1}°C above Golden envelope)."
            ));
            hints.push("Check resistance-to-ground on adjacent rail (rule out shorted MLCC or downstream load before replacing hot IC/regulator).".into());
            hints.push("Verify whether heat is a primary fault or secondary current-limiting symptom.".into());
        }
        AnomalyPolarity::Cold => {
            hints.push(format!(
                "Under-heated region at {peak_uut_c:.1}°C ({peak_env_delta_c:+.1}°C below Golden envelope)."
            ));
            hints.push("Verify input/output rail voltages, upstream fuses, enable pins, and MOSFET gates.".into());
            if median_delta < -3.0 {
                hints.push("Board is globally cooler than baseline — confirm power-on soak time matches Golden SOP.".into());
            }
        }
    }
    hints
}

fn median_of(vals: &[f32]) -> f32 {
    quantiles(vals).2
}

fn quantiles(vals: &[f32]) -> (f32, f32, f32, f32) {
    if vals.is_empty() {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let mut s = vals.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let min = s[0];
    let max = s[s.len() - 1];
    let med = s[s.len() / 2];
    let p95 = s[((s.len() as f32) * 0.95).min((s.len() - 1) as f32) as usize];
    (min, max, med, p95)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flir::{CameraCalibration, PipInfo};
    use crate::profile::AlignmentMode;
    use image::RgbImage;

    fn make_frame(temp_c: Vec<f32>, w: usize, h: usize) -> ThermalFrame {
        ThermalFrame {
            source_name: "gold.fff".into(),
            timestamp: None,
            thermal_width: w,
            thermal_height: h,
            temp_c,
            visual_rgb: RgbImage::new(w as u32, h as u32),
            calibration: CameraCalibration {
                camera_model: "TestCam".into(),
                emissivity: 0.95,
                object_distance_m: 0.3,
                reflected_temp_k: 293.15,
                atmospheric_temp_k: 293.15,
                planck_r1: 16528.0,
                planck_b: 1427.5,
                planck_f: 1.0,
                planck_o: -1307,
                planck_r2: 0.012,
            },
            pip: PipInfo {
                real2ir: 1.0,
                offset_x: 0,
                offset_y: 0,
                crop_x1: 0,
                crop_x2: 0,
                crop_y1: 0,
                crop_y2: 0,
            },
        }
    }

    fn dummy_quality() -> AlignmentQuality {
        AlignmentQuality {
            mode: AlignmentMode::Handheld,
            raw_matches: 30,
            inliers: 28,
            inlier_ratio: 0.93,
            mean_reproj_err_px: 0.5,
            scale_factor: 1.0,
            rotation_deg: 0.0,
            center_shift_px: 0.0,
            thermal_polish_px: (0, 0),
            confidence_score: 95.0,
            passed: true,
            guidance: vec!["Alignment locked".into()],
            method: Default::default(),
        }
    }

    #[test]
    fn warns_when_significant_roi_area_is_outside_capture() {
        let (w, h) = (100usize, 100usize);
        let gold = make_frame(vec![30.0; w * h], w, h);
        let mut uut = vec![30.0; w * h];
        // Mask out the left 25 columns inside a full-frame ROI.
        for y in 0..h {
            for x in 0..25 {
                uut[y * w + x] = f32::NAN;
            }
        }
        let profile = BoardProfile {
            board_roi: RectNorm {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
            ..Default::default()
        };

        let rep = analyze_aligned_board(&gold, "uut.jpg", &uut, dummy_quality(), BoardSide::Front, &profile);
        assert_eq!(rep.stats.total_roi_pixels, 10_000);
        assert_eq!(rep.stats.valid_roi_pixels, 7_500);
        assert!(rep.stats.valid_roi_pixels < rep.stats.total_roi_pixels);
        let warn = rep.stats.roi_coverage_warning.expect("expected coverage warning");
        assert!(warn.contains("25%"), "unexpected warning text: {warn}");
    }

    #[test]
    fn does_not_warn_for_shared_nan_hud_masks() {
        let (w, h) = (100usize, 100usize);
        let mut gold_t = vec![30.0; w * h];
        let mut uut_t = vec![30.0; w * h];
        // Both golden and UUT share a masked left HUD strip.
        for y in 0..h {
            for x in 0..25 {
                gold_t[y * w + x] = f32::NAN;
                uut_t[y * w + x] = f32::NAN;
            }
        }
        let gold = make_frame(gold_t, w, h);
        let profile = BoardProfile {
            board_roi: RectNorm {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
            ..Default::default()
        };

        let rep = analyze_aligned_board(&gold, "uut.fff", &uut_t, dummy_quality(), BoardSide::Front, &profile);
        assert_eq!(rep.stats.total_roi_pixels, 7_500);
        assert_eq!(rep.stats.valid_roi_pixels, 7_500);
        assert!(rep.stats.roi_coverage_warning.is_none());
    }

    #[test]
    fn legacy_board_thermal_stats_json_deserializes_with_defaults() {
        let legacy_json = r#"{
            "valid_roi_pixels": 5000,
            "gold_min_c": 22.0,
            "gold_max_c": 40.0,
            "gold_median_c": 26.0,
            "gold_p95_c": 35.0,
            "uut_min_c": 22.5,
            "uut_max_c": 41.0,
            "uut_median_c": 26.5,
            "uut_p95_c": 36.0,
            "raw_delta_min_c": -1.0,
            "raw_delta_median_c": 0.5,
            "raw_delta_max_c": 2.0,
            "rel_delta_min_c": -1.5,
            "rel_delta_max_c": 1.5,
            "env_delta_min_c": -0.5,
            "env_delta_max_c": 0.8,
            "global_shift_warning": null
        }"#;
        let stats: BoardThermalStats = serde_json::from_str(legacy_json).expect("deserialize legacy stats");
        assert_eq!(stats.valid_roi_pixels, 5000);
        assert_eq!(stats.total_roi_pixels, 0);
        assert!(stats.roi_coverage_warning.is_none());
    }
}
