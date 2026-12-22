use crate::align::{AlignmentMethod, AlignmentQuality};
use crate::flir::{CameraCalibration, ThermalFrame};
use crate::uvc::{CalibratedScale, UVC_CALIBRATED_CAMERA_MODEL, is_calibrated_video};
use crate::profile::{AnomalyThresholds, BoardProfile, BoardSide, RectNorm};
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
    /// The reference has no temperature here, so only the absolute alarm applies:
    /// `peak_gold_c` holds the alarm temperature and the deltas are measured from it.
    #[serde(default)]
    pub no_reference: bool,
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

impl AnalysisReport {
    /// The stored verdict, or the one derived from the report if it was saved without one.
    pub fn effective_verdict(&self) -> Verdict {
        self.verdict.unwrap_or_else(|| self.derive_verdict())
    }

    fn derive_verdict(&self) -> Verdict {
        let compared = self.stats.valid_roi_pixels;
        // Old reports have no total (0): the compared pixels are then all that is known.
        let board_area =
            self.stats.total_roi_pixels.max(compared) + self.stats.reference_gap_pixels;
        if compared == 0 || compared * 2 < board_area {
            // A fault that was found is never hidden behind "not checked".
            return if self.alignment.passed && !self.anomalies.is_empty() {
                Verdict::Suspects
            } else {
                Verdict::NotChecked
            };
        }
        if !self.alignment.passed {
            Verdict::Weak
        } else if !self.anomalies.is_empty() {
            Verdict::Suspects
        } else {
            Verdict::Clear
        }
    }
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
    ctx: &AnalysisContext,
) -> AnalysisReport {
    let w = golden.thermal_width;
    let h = golden.thermal_height;
    let n = w * h;
    let th = &profile.thresholds.sanitized();
    let roi = profile.roi(side);

    let mut roi_mask = vec![false; n];
    let mut raw_delta_map = vec![f32::NAN; n];
    let mut raw_vals = Vec::with_capacity(n);
    let mut gold_vals = Vec::with_capacity(n);
    let mut uut_vals = Vec::with_capacity(n);

    let mut total_roi_pixels = 0usize;
    let mut reference_gap_pixels = 0usize;
    // Over the alarm temperature where the reference is blank.
    let mut alarm_in_gap = Vec::new();
    for y in 0..h {
        let ny = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let nx = (x as f32 + 0.5) / w as f32;
            let idx = y * w + x;
            if !roi.contains(nx, ny) {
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
                reference_gap_pixels += 1;
                if aligned_uut_temp_c[idx] >= th.max_temp_alarm_c {
                    alarm_in_gap.push(idx);
                }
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
    let mut hot_delta = vec![0.0f32; n];
    let mut cold_delta = vec![0.0f32; n];
    let mut ref_max = vec![f32::NAN; n];
    let mut rel_vals = Vec::with_capacity(raw_vals.len());
    let mut hot_mask = vec![false; n];
    let mut cold_mask = vec![false; n];
    let uut_clip_c = ctx.uut_scale.map(clip_threshold_c);
    let golden_clip_c = ctx.golden_scale.map(clip_threshold_c);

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
            ref_max[idx] = g_max;

            let env_abs = interval_delta(u, g_min, g_max);
            let env_rel = interval_delta(u - median_delta, g_min, g_max);
            let env_best = if env_abs.abs() >= env_rel.abs() {
                env_abs
            } else {
                env_rel
            };
            hot_delta[idx] = env_abs.max(env_rel);
            cold_delta[idx] = env_abs.min(env_rel);

            // At the top of the scale the true value is this or more: it cannot be called cold.
            let clipped = uut_clip_c.is_some_and(|c| u >= c);
            let alarm = u >= th.max_temp_alarm_c;
            let mut is_hot =
                env_abs >= th.hot_abs_delta_c || env_rel >= th.hot_rel_delta_c || alarm;
            let mut is_cold = !clipped
                && (env_abs <= th.cold_abs_delta_c || env_rel <= th.cold_rel_delta_c);

            // Both can only hold when the whole board is shifted, so that the absolute and the
            // median-relative difference disagree. The shift has its own warning, so what sets
            // this spot apart from the rest of the board wins. The absolute alarm always stays.
            if is_hot && is_cold && !alarm {
                if env_rel >= th.hot_rel_delta_c {
                    is_cold = false;
                } else {
                    is_hot = false;
                }
            }

            env_delta_map[idx] = if is_hot {
                hot_delta[idx]
            } else if is_cold {
                cold_delta[idx]
            } else if clipped {
                env_best.max(0.0)
            } else {
                env_best
            };
            hot_mask[idx] = is_hot;
            cold_mask[idx] = is_cold;
        }
    }

    for idx in alarm_in_gap {
        hot_mask[idx] = true;
        hot_delta[idx] = aligned_uut_temp_c[idx] - th.max_temp_alarm_c;
    }

    // Calibrated video: a connected area at the top of the scale is a suspect in itself, unless
    // the reference tops out at the same place and nothing can be concluded.
    let mut clipped_pixels = 0usize;
    let mut clipped_spot = false;
    if let Some(clip_c) = uut_clip_c {
        let clipped: Vec<bool> = (0..n)
            .map(|i| roi_mask[i] && aligned_uut_temp_c[i] >= clip_c)
            .collect();
        clipped_pixels = clipped.iter().filter(|c| **c).count();
        let ref_at_top =
            |i: usize| golden_clip_c.is_some_and(|c| ref_max[i] >= c);
        let candidates: Vec<bool> = (0..n).map(|i| clipped[i] && !ref_at_top(i)).collect();

        for mut group in connected_components(&candidates, w, h) {
            // Warping blurs the outline of a hot part, and a half-pixel shift leaves its edge
            // pixels near the halfway value. A neighbour a quarter of the way from the reference
            // to the scale top counts towards the size; only a truly clipped pixel starts a group.
            let mut edge = Vec::new();
            for &i in &group {
                for j in neighbors(i, w, h) {
                    if roi_mask[j]
                        && !clipped[j]
                        && !ref_at_top(j)
                        && aligned_uut_temp_c[j] >= ref_max[j] + (clip_c - ref_max[j]) / 4.0
                    {
                        edge.push(j);
                    }
                }
            }
            edge.sort_unstable();
            edge.dedup();
            group.extend(edge);
            if group.len() < th.min_blob_pixels {
                continue;
            }
            clipped_spot = true;
            for i in group {
                hot_mask[i] = true;
                cold_mask[i] = false;
                // A hotter reference must not turn a lower bound into a negative difference.
                hot_delta[i] = hot_delta[i].max(0.0);
                env_delta_map[i] = hot_delta[i];
            }
        }
    }

    let env_vals: Vec<f32> = (0..n)
        .filter(|&i| roi_mask[i])
        .map(|i| env_delta_map[i])
        .collect();

    let mut anomalies = Vec::new();
    for (mask, polarity, delta) in [
        (&hot_mask, AnomalyPolarity::Hot, &hot_delta),
        (&cold_mask, AnomalyPolarity::Cold, &cold_delta),
    ] {
        collect_blobs(
            mask,
            polarity,
            w,
            h,
            side,
            profile,
            th,
            &golden.temp_c,
            aligned_uut_temp_c,
            &raw_delta_map,
            delta,
            median_delta,
            uut_clip_c,
            &mut anomalies,
        );
    }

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
        reference_gap_pixels,
    };

    let mut notices = Vec::new();
    let board_area = total_roi_pixels + reference_gap_pixels;
    if reference_gap_pixels > 0 && reference_gap_pixels * 100 >= board_area {
        notices.push(AnalysisNotice::ReferenceGap {
            pct: reference_gap_pixels as f32 * 100.0 / board_area as f32,
        });
    }
    setting_notices(golden, ctx, &mut notices);
    if let Some(scale) = ctx.uut_scale
        && (clipped_pixels >= th.min_blob_pixels || clipped_spot)
    {
        notices.push(AnalysisNotice::ScaleClipped {
            max_c: scale.max_c,
            pixels: clipped_pixels,
        });
    }
    if alignment.method == AlignmentMethod::ThermalOnly {
        notices.push(AnalysisNotice::BoardNotVerified);
    }

    let mut report = AnalysisReport {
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
        notices,
    };
    report.verdict = Some(report.derive_verdict());
    report
}

/// Lowest reading that counts as "at the top" of a calibrated-video scale. Video is 8-bit and the
/// capture counts grey level 254 and above as clipped, one step of `span / 255` below the maximum;
/// 0.01 °C absorbs the rounding in the stored file. The margin is kept this tight so that a merely
/// warm part is never called clipped; the blur that warping adds at the outline of a clipped spot
/// is handled by growing from the pixels above this line into their neighbours.
fn clip_threshold_c(scale: CalibratedScale) -> f32 {
    scale.max_c - (scale.max_c - scale.min_c) / 255.0 - 0.01
}

/// Warns when the two files were decoded with different settings. Calibrated video is left out:
/// it is always stored with emissivity 1.0, and mixing capture methods has its own caution.
fn setting_notices(golden: &ThermalFrame, ctx: &AnalysisContext, notices: &mut Vec<AnalysisNotice>) {
    let Some(uut) = &ctx.uut_calibration else {
        return;
    };
    if ctx.emissivity_overridden
        || is_calibrated_video(golden)
        || uut.camera_model == UVC_CALIBRATED_CAMERA_MODEL
    {
        return;
    }
    let gold = &golden.calibration;
    if (gold.emissivity - uut.emissivity).abs() > 0.01 + 1e-4 {
        notices.push(AnalysisNotice::EmissivityMismatch {
            golden: gold.emissivity,
            uut: uut.emissivity,
        });
    }
    if (gold.reflected_temp_k - uut.reflected_temp_k).abs() > 2.0 + 1e-3 {
        notices.push(AnalysisNotice::ReflectedTempMismatch {
            golden_c: gold.reflected_temp_k - 273.15,
            uut_c: uut.reflected_temp_k - 273.15,
        });
    }
}

fn neighbors(idx: usize, w: usize, h: usize) -> impl Iterator<Item = usize> {
    let (x, y) = ((idx % w) as isize, (idx / w) as isize);
    (-1isize..=1)
        .flat_map(move |dy| (-1isize..=1).map(move |dx| (x + dx, y + dy)))
        .filter(move |&(nx, ny)| {
            (nx, ny) != (x, y) && nx >= 0 && ny >= 0 && nx < w as isize && ny < h as isize
        })
        .map(move |(nx, ny)| ny as usize * w + nx as usize)
}

/// 8-connected groups of set pixels, in scan order of their first pixel.
fn connected_components(mask: &[bool], w: usize, h: usize) -> Vec<Vec<usize>> {
    let mut visited = vec![false; w * h];
    let mut queue = VecDeque::new();
    let mut groups = Vec::new();
    for start in 0..w * h {
        if !mask[start] || visited[start] {
            continue;
        }
        visited[start] = true;
        queue.push_back(start);
        let mut pixels = Vec::new();
        while let Some(i) = queue.pop_front() {
            pixels.push(i);
            for j in neighbors(i, w, h) {
                if mask[j] && !visited[j] {
                    visited[j] = true;
                    queue.push_back(j);
                }
            }
        }
        groups.push(pixels);
    }
    groups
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
    th: &AnomalyThresholds,
    gold: &[f32],
    uut: &[f32],
    raw_delta: &[f32],
    delta: &[f32],
    median_delta: f32,
    uut_clip_c: Option<f32>,
    out: &mut Vec<ThermalAnomaly>,
) {
    // Makes "larger" mean "more extreme" for either polarity.
    let sign = match polarity {
        AnomalyPolarity::Hot => 1.0,
        AnomalyPolarity::Cold => -1.0,
    };
    for pixels in connected_components(mask, w, h) {
        if pixels.len() < th.min_blob_pixels {
            continue;
        }

        let mut x_min = w;
        let mut y_min = h;
        let mut x_max = 0usize;
        let mut y_max = 0usize;
        let mut sum_x = 0.0f64;
        let mut sum_y = 0.0f64;
        // Where the reference is blank, deltas count from the alarm temperature. They are used
        // only if no pixel of the area can be compared with the reference.
        let first_compared = pixels.iter().copied().find(|&i| gold[i].is_finite());
        let no_reference = first_compared.is_none();
        // The hottest pixel and the pixel that differs most need not be the same one.
        let mut temp_idx = pixels[0];
        let mut dev_idx = first_compared.unwrap_or(pixels[0]);

        for &idx in &pixels {
            let (px, py) = (idx % w, idx / w);
            x_min = x_min.min(px);
            y_min = y_min.min(py);
            x_max = x_max.max(px);
            y_max = y_max.max(py);
            sum_x += px as f64;
            sum_y += py as f64;
            if (uut[idx], delta[idx]) > (uut[temp_idx], delta[temp_idx]) {
                temp_idx = idx;
            }
            if (no_reference || gold[idx].is_finite()) && delta[idx] * sign > delta[dev_idx] * sign {
                dev_idx = idx;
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

        // Capture and reference temperatures are read at one place so they can be compared; the
        // deltas are the largest deviation anywhere in the area. A hot area is read where it is
        // hottest, as the alarm needs. A cold one is read where it deviates most: its coldest pixel
        // is often one that is cold in the reference too, which says nothing about the fault.
        if polarity == AnomalyPolarity::Cold {
            temp_idx = dev_idx;
        }
        let peak_uut_c = uut[temp_idx];
        let peak_env_delta_c = delta[dev_idx];
        let (peak_gold_c, peak_raw_delta_c, peak_rel_delta_c) = if no_reference {
            (th.max_temp_alarm_c, peak_env_delta_c, peak_env_delta_c)
        } else {
            let gold_idx = if gold[temp_idx].is_finite() { temp_idx } else { dev_idx };
            let raw = raw_delta[dev_idx];
            (gold[gold_idx], raw, raw - median_delta)
        };
        let at_scale_max =
            polarity == AnomalyPolarity::Hot && uut_clip_c.is_some_and(|c| peak_uut_c >= c);

        let mut severity = match polarity {
            AnomalyPolarity::Hot => {
                if peak_env_delta_c >= 12.0 || peak_uut_c >= th.max_temp_alarm_c {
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
        if at_scale_max {
            severity = severity.max(Severity::Warning);
        }

        let mut triage_hints =
            build_triage_hints(polarity, peak_uut_c, peak_env_delta_c, median_delta);
        if no_reference {
            triage_hints[0] = format!(
                "Hotspot at {peak_uut_c:.1}°C, over the {:.1}°C alarm. The reference has no temperature here.",
                th.max_temp_alarm_c
            );
        }
        if at_scale_max {
            triage_hints.insert(
                1,
                format!(
                    "The reading is at the top of the temperature scale: the part is at or above {peak_uut_c:.1}°C and may be far hotter. Retake with a higher scale maximum."
                ),
            );
        }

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
            at_scale_max,
            no_reference,
        });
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
            // The UI recognises the first line by how it starts.
            hints.push(if peak_env_delta_c > 0.0 {
                format!(
                    "Hotspot at {peak_uut_c:.1}°C (up to {peak_env_delta_c:+.1}°C above Golden envelope)."
                )
            } else {
                format!("Hotspot at {peak_uut_c:.1}°C.")
            });
            hints.push("Check resistance-to-ground on adjacent rail (rule out shorted MLCC or downstream load before replacing hot IC/regulator).".into());
            hints.push("Verify whether heat is a primary fault or secondary current-limiting symptom.".into());
        }
        AnomalyPolarity::Cold => {
            hints.push(format!(
                "Under-heated region at {peak_uut_c:.1}°C (down to {peak_env_delta_c:+.1}°C below Golden envelope)."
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
