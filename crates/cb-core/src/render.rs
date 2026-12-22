use crate::analyze::{AnalysisNotice, AnalysisReport, AnomalyPolarity, Verdict};
use crate::error::CoreError;
use crate::flir::ThermalFrame;
use crate::profile::BoardProfile;
use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder, Rgb, RgbImage, Rgba, RgbaImage};
use std::path::Path;

/// Returns an integer upscale factor (`1..=4`) so thermal renders stay ~640 px wide
/// regardless of sensor resolution (`160x120 -> 4`, `320x240 -> 2`, `640x480 -> 1`).
pub fn recommended_render_scale(w: usize, h: usize) -> u32 {
    let long = w.max(h).max(1);
    640_usize.div_ceil(long).clamp(1, 4) as u32
}

/// Renders a fixed-scale Ironbow/Inferno thermal PNG scaled to `out_w x out_h`.
pub fn render_thermal_png(
    temps: &[f32],
    w: usize,
    h: usize,
    t_min: f32,
    t_max: f32,
    out_path: impl AsRef<Path>,
) -> Result<(), CoreError> {
    let img = render_thermal_image(temps, w, h, t_min, t_max, recommended_render_scale(w, h));
    img.save(out_path)?;
    Ok(())
}

pub fn render_thermal_image(
    temps: &[f32],
    w: usize,
    h: usize,
    t_min: f32,
    t_max: f32,
    scale: u32,
) -> RgbImage {
    let out_w = w as u32 * scale;
    let out_h = h as u32 * scale;
    let mut img = RgbImage::new(out_w, out_h);
    let span = (t_max - t_min).max(0.5);
    for y in 0..out_h {
        let sy = ((y as f32 + 0.5) / scale as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        for x in 0..out_w {
            let sx = ((x as f32 + 0.5) / scale as f32 - 0.5).clamp(0.0, (w - 1) as f32);
            let t = sample_f32_bilinear(temps, w, h, sx, sy);
            let px = if t.is_finite() {
                ironbow_lut(((t - t_min) / span).clamp(0.0, 1.0))
            } else {
                Rgb([18, 18, 22])
            };
            img.put_pixel(x, y, px);
        }
    }
    img
}

/// Renders a diverging Blue(cold) -> Neutral -> Red/Yellow(hot) delta map.
pub fn render_delta_image(
    deltas: &[f32],
    w: usize,
    h: usize,
    max_abs_c: f32,
    scale: u32,
) -> RgbImage {
    let out_w = w as u32 * scale;
    let out_h = h as u32 * scale;
    let mut img = RgbImage::new(out_w, out_h);
    let limit = max_abs_c.max(1.0);
    for y in 0..out_h {
        let sy = ((y as f32 + 0.5) / scale as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        for x in 0..out_w {
            let sx = ((x as f32 + 0.5) / scale as f32 - 0.5).clamp(0.0, (w - 1) as f32);
            let d = sample_f32_bilinear(deltas, w, h, sx, sy);
            let px = if !d.is_finite() {
                Rgb([18, 18, 22])
            } else {
                diverging_lut((d / limit).clamp(-1.0, 1.0))
            };
            img.put_pixel(x, y, px);
        }
    }
    img
}

/// False for pixels the analysis never compared (outside the board area, masked, or without a
/// temperature). Reports read back from JSON carry no per-pixel data and count as compared.
fn was_compared(report: &AnalysisReport, w: usize, h: usize, x: usize, y: usize) -> bool {
    report.raw_delta_map.len() != w * h || report.raw_delta_map[y * w + x].is_finite()
}

/// Grey diagonal stripes: unlike both "no difference" and any heat colour.
fn hatch(x: u32, y: u32) -> Rgb<u8> {
    if ((x + y) / 4).is_multiple_of(2) {
        Rgb([128, 128, 128])
    } else {
        Rgb([80, 80, 80])
    }
}

/// [`render_delta_image`] of the report's envelope deltas, with pixels that were not compared
/// hatched so they do not read as "no difference".
pub fn render_delta_map_image(
    report: &AnalysisReport,
    w: usize,
    h: usize,
    max_abs_c: f32,
    scale: u32,
) -> RgbImage {
    let mut img = render_delta_image(&report.env_delta_map, w, h, max_abs_c, scale);
    for (x, y, px) in img.enumerate_pixels_mut() {
        if !was_compared(report, w, h, (x / scale) as usize, (y / scale) as usize) {
            *px = hatch(x, y);
        }
    }
    img
}

/// Alpha-blends significant envelope deltas (hot/cold) onto the clean aligned RGB.
/// No ROI border, boxes or labels are drawn: the UI draws its own interactive markers.
pub fn render_heat_blend_rgb(
    base_rgb: &RgbImage,
    report: &AnalysisReport,
    w: usize,
    h: usize,
) -> RgbImage {
    let mut out = base_rgb.clone();
    let out_w = out.width();
    let out_h = out.height();
    let sx_scale = out_w as f32 / w as f32;
    let sy_scale = out_h as f32 / h as f32;

    // Alpha-blend significant envelope deltas onto clean RGB
    for y in 0..out_h {
        let sy = ((y as f32 + 0.5) / sy_scale - 0.5).clamp(0.0, (h - 1) as f32);
        for x in 0..out_w {
            let sx = ((x as f32 + 0.5) / sx_scale - 0.5).clamp(0.0, (w - 1) as f32);
            let d = sample_f32_bilinear(&report.env_delta_map, w, h, sx, sy);
            if d.is_finite() && d.abs() >= 2.0 {
                let alpha = ((d.abs() - 2.0) / 14.0).clamp(0.18, 0.72);
                let col = if d > 0.0 {
                    // Hot: orange -> bright red/yellow
                    let k = ((d - 2.0) / 18.0).clamp(0.0, 1.0);
                    Rgb([255, (90.0 + 130.0 * k) as u8, 25])
                } else {
                    // Cold: cyan -> deep blue
                    let k = ((-d - 2.0) / 12.0).clamp(0.0, 1.0);
                    Rgb([30, (180.0 - 90.0 * k) as u8, 255])
                };
                let bg = out.get_pixel(x, y).0;
                out.put_pixel(
                    x,
                    y,
                    Rgb([
                        (bg[0] as f32 * (1.0 - alpha) + col.0[0] as f32 * alpha) as u8,
                        (bg[1] as f32 * (1.0 - alpha) + col.0[1] as f32 * alpha) as u8,
                        (bg[2] as f32 * (1.0 - alpha) + col.0[2] as f32 * alpha) as u8,
                    ]),
                );
            }
        }
    }

    // Untouched photo means "no difference", so what was not compared is greyed over.
    for (x, y, px) in out.enumerate_pixels_mut() {
        let tx = (((x as f32 + 0.5) / sx_scale) as usize).min(w - 1);
        let ty = (((y as f32 + 0.5) / sy_scale) as usize).min(h - 1);
        if !was_compared(report, w, h, tx, ty) {
            let stripe = hatch(x, y).0;
            for c in 0..3 {
                px.0[c] = ((px.0[c] as u16 * 7 + stripe[c] as u16 * 3) / 10) as u8;
            }
        }
    }
    out
}

/// Heat blend plus board ROI border, anomaly bounding boxes and labels (used by the CLI and
/// the exported HTML report).
pub fn render_overlay_rgb(
    base_rgb: &RgbImage,
    report: &AnalysisReport,
    w: usize,
    h: usize,
    profile: &BoardProfile,
) -> RgbImage {
    let mut out = render_heat_blend_rgb(base_rgb, report, w, h);
    let out_w = out.width();
    let out_h = out.height();
    let sx_scale = out_w as f32 / w as f32;
    let sy_scale = out_h as f32 / h as f32;

    // Draw board ROI border (subtle green)
    let rx0 = (profile.board_roi.x * out_w as f32) as i32;
    let ry0 = (profile.board_roi.y * out_h as f32) as i32;
    let rx1 = ((profile.board_roi.x + profile.board_roi.w) * out_w as f32) as i32;
    let ry1 = ((profile.board_roi.y + profile.board_roi.h) * out_h as f32) as i32;
    draw_rect(&mut out, rx0, ry0, rx1, ry1, Rgb([60, 220, 120]), 1);

    // Draw anomaly bounding boxes + labels
    for a in &report.anomalies {
        let bx0 = (a.bbox_thermal.0 as f32 * sx_scale) as i32 - 3;
        let by0 = (a.bbox_thermal.1 as f32 * sy_scale) as i32 - 3;
        let bx1 = ((a.bbox_thermal.2 + 1) as f32 * sx_scale) as i32 + 3;
        let by1 = ((a.bbox_thermal.3 + 1) as f32 * sy_scale) as i32 + 3;
        let col = match a.polarity {
            AnomalyPolarity::Hot => Rgb([255, 70, 50]),
            AnomalyPolarity::Cold => Rgb([70, 190, 255]),
        };
        draw_rect(&mut out, bx0, by0, bx1, by1, col, 2);

        let label = format!("#{} {:+.1}C", a.id, a.peak_env_delta_c);
        let min_lx = 4.min((out_w as i32 - 1).max(0));
        let max_lx = (out_w as i32 - 120).max(min_lx);
        let lx = bx0.clamp(min_lx, max_lx);
        let ly = if by0 > 18 { by0 - 15 } else { by1 + 4 };
        draw_label_box(&mut out, lx, ly, &label, col);
    }

    out
}

/// Writes PNG artifacts, `report.json`, and an offline self-contained `report.html`.
pub fn write_comparison_report_html(
    out_dir: impl AsRef<Path>,
    golden: &ThermalFrame,
    aligned_uut_temp_c: &[f32],
    aligned_uut_fov_rgb: &RgbImage,
    report: &AnalysisReport,
    profile: &BoardProfile,
) -> Result<(), CoreError> {
    let dir = out_dir.as_ref();
    std::fs::create_dir_all(dir)?;

    let w = golden.thermal_width;
    let h = golden.thermal_height;
    let t_min = report.stats.gold_min_c.min(report.stats.uut_min_c).min(20.0);
    let t_max = report.stats.gold_max_c.max(report.stats.uut_max_c).max(40.0);

    let scale = recommended_render_scale(w, h);
    let gold_img = render_thermal_image(&golden.temp_c, w, h, t_min, t_max, scale);
    let uut_img = render_thermal_image(aligned_uut_temp_c, w, h, t_min, t_max, scale);
    let delta_img = render_delta_map_image(report, w, h, 20.0, scale);
    let overlay_img = render_overlay_rgb(aligned_uut_fov_rgb, report, w, h, profile);

    gold_img.save(dir.join("golden_thermal.png"))?;
    uut_img.save(dir.join("uut_thermal.png"))?;
    delta_img.save(dir.join("delta_map.png"))?;
    overlay_img.save(dir.join("overlay_rgb.png"))?;

    let json_text = serde_json::to_string_pretty(report)?;
    std::fs::write(dir.join("report.json"), json_text)?;

    let html = build_report_html(report, t_min, t_max);
    std::fs::write(dir.join("report.html"), html)?;
    Ok(())
}

/// Escapes HTML special characters to prevent markup injection in generated reports.
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// A notice in plain words, as the report shows it.
pub fn notice_text(notice: &AnalysisNotice) -> String {
    match notice {
        AnalysisNotice::ReferenceGap { pct } => format!(
            "{pct:.0}% of the board area has no temperature in the reference and was not checked."
        ),
        AnalysisNotice::EmissivityMismatch { golden, uut } => format!(
            "The reference and the capture use different emissivity settings ({golden:.2} and {uut:.2}), so their temperatures are not directly comparable."
        ),
        AnalysisNotice::ReflectedTempMismatch { golden_c, uut_c } => format!(
            "The reference and the capture use different reflected temperatures ({golden_c:.1}°C and {uut_c:.1}°C), so their temperatures are not directly comparable."
        ),
        AnalysisNotice::ScaleClipped { max_c, pixels } => format!(
            "{pixels} pixels read at the top of the temperature scale ({max_c:.1}°C). Their true temperature is unknown and may be much higher."
        ),
        AnalysisNotice::BoardNotVerified => {
            "Aligned by temperature only: the board and the side were not verified.".into()
        }
    }
}

/// Whether "nothing found" covers the whole board area with temperatures that can be trusted.
fn is_fully_clear(report: &AnalysisReport) -> bool {
    let stats = &report.stats;
    let gap = stats.reference_gap_pixels;
    report.effective_verdict() == Verdict::Clear
        && stats.roi_coverage_warning.is_none()
        && (gap == 0 || gap * 100 < gap + stats.total_roi_pixels)
        && report
            .notices
            .iter()
            .all(|n| *n == AnalysisNotice::BoardNotVerified)
}

/// The verdict in plain words, as the report shows it. "No suspects found" on its own is kept for a
/// board that was fully checked with temperatures that can be trusted.
pub fn verdict_headline(report: &AnalysisReport) -> String {
    let count = report.anomalies.len();
    match report.effective_verdict() {
        Verdict::NotChecked => {
            "Not checked. Too little of the board could be compared, so this is not a pass.".into()
        }
        Verdict::Weak => "Alignment is weak. This is not a pass.".into(),
        Verdict::Suspects => format!("{count} suspect{}", if count == 1 { "" } else { "s" }),
        Verdict::Clear if is_fully_clear(report) => "No suspects found".into(),
        Verdict::Clear => "No suspects found in the checked area".into(),
    }
}

/// The headline, and the alignment warning with its guidance.
fn verdict_banners(report: &AnalysisReport) -> String {
    let class = match report.effective_verdict() {
        Verdict::NotChecked | Verdict::Suspects => "bad",
        Verdict::Clear if is_fully_clear(report) => "good",
        Verdict::Weak | Verdict::Clear => "warn",
    };
    let headline = verdict_headline(report);
    let mut out = format!("<div class=\"verdict {class}\">{headline}</div>");
    if !report.alignment.passed {
        let guidance: String = report
            .alignment
            .guidance
            .iter()
            .map(|g| format!("<li>{}</li>", escape_html(g)))
            .collect();
        out.push_str(&format!(
            "<div class=\"warn\"><b>The alignment did not pass.</b> Findings may be wrong, and no findings proves nothing. Align by hand, or retake the capture with the whole board in frame.<ul>{guidance}</ul></div>"
        ));
    }
    for notice in &report.notices {
        out.push_str(&format!(
            "<div class=\"warn\">{}</div>",
            escape_html(&notice_text(notice))
        ));
    }
    out
}

fn build_report_html(report: &AnalysisReport, t_min: f32, t_max: f32) -> String {
    let mut rows = String::new();
    if report.anomalies.is_empty() {
        let (color, text) = match report.effective_verdict() {
            _ if is_fully_clear(report) => {
                ("#4ade80", "No thermal anomalies detected above thresholds.")
            }
            Verdict::NotChecked => ("#fde68a", "Nothing to list: the board was not checked."),
            Verdict::Weak => (
                "#fde68a",
                "No findings are listed, but with this alignment that proves nothing.",
            ),
            _ => ("#e2e8f0", "No anomalies in the checked area."),
        };
        rows.push_str(&format!(
            "<tr><td colspan=\"7\" style=\"color:{color};text-align:center;\">{text}</td></tr>"
        ));
    } else {
        for a in &report.anomalies {
            let badge_col = match a.polarity {
                AnomalyPolarity::Hot => "#ef4444",
                AnomalyPolarity::Cold => "#38bdf8",
            };
            let hints = a
                .triage_hints
                .iter()
                .map(|h| escape_html(h))
                .collect::<Vec<_>>()
                .join("<br>");
            let bound = if a.at_scale_max { "at or above " } else { "" };
            let gold = if a.no_reference {
                format!("none (alarm {:.1}°C)", a.peak_gold_c)
            } else {
                format!("{:.1}°C", a.peak_gold_c)
            };
            rows.push_str(&format!(
                "<tr><td>#{}</td><td style=\"color:{badge_col};font-weight:600\">{:?} ({:?})</td><td>{} px</td><td>{bound}{:.1}°C</td><td>{gold}</td><td>{:+.1}°C</td><td>{hints}</td></tr>",
                a.id, a.polarity, a.severity, a.area_px, a.peak_uut_c, a.peak_env_delta_c
            ));
        }
    }

    let shift_banner = match &report.stats.global_shift_warning {
        Some(msg) => format!("<div class=\"warn\">{}</div>", escape_html(msg)),
        None => String::new(),
    };
    let coverage_banner = match &report.stats.roi_coverage_warning {
        Some(msg) => format!("<div class=\"warn\">{}</div>", escape_html(msg)),
        None => String::new(),
    };

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>cb-analyzer Report — {uut} vs {gold}</title>
<style>
  body {{ font-family: system-ui, -apple-system, sans-serif; background:#0f172a; color:#e2e8f0; margin:24px; }}
  h1, h2 {{ margin: 0 0 12px 0; }}
  .meta {{ color:#94a3b8; font-size:14px; margin-bottom:16px; }}
  .warn {{ background:#422006; border:1px solid #f59e0b; color:#fde68a; padding:10px 14px; border-radius:6px; margin-bottom:16px; }}
  .verdict {{ font-size:20px; font-weight:700; padding:12px 14px; border-radius:6px; margin-bottom:16px; border:1px solid; }}
  .verdict.good {{ background:#052e16; border-color:#22c55e; color:#bbf7d0; }}
  .verdict.warn {{ background:#422006; border-color:#f59e0b; color:#fde68a; }}
  .verdict.bad {{ background:#450a0a; border-color:#ef4444; color:#fecaca; }}
  .grid {{ display:grid; grid-template-columns: repeat(2, minmax(300px, 1fr)); gap:16px; margin-bottom:24px; }}
  .card {{ background:#1e293b; border:1px solid #334155; border-radius:8px; padding:12px; }}
  .card img {{ width:100%; height:auto; border-radius:4px; display:block; }}
  .card h3 {{ margin:0 0 8px 0; font-size:14px; color:#cbd5e1; }}
  table {{ width:100%; border-collapse:collapse; background:#1e293b; border-radius:8px; overflow:hidden; }}
  th, td {{ padding:10px 12px; border-bottom:1px solid #334155; text-align:left; font-size:14px; vertical-align:top; }}
  th {{ background:#0f172a; color:#94a3b8; }}
</style>
</head>
<body>
  <h1>PCB Thermal Inspection Report</h1>
  <div class="meta">
    Profile: <b>{prof}</b> | Side: <b>{side:?}</b> | Golden: <b>{gold}</b> | UUT: <b>{uut}</b><br>
    Alignment ({mode:?}): <b>{conf:.1}%</b> ({inliers} inliers, reproj {reproj:.2} px, scale {scale:.3}x, polish=({px},{py})px) |
    Fixed Thermal Scale: <b>{t_min:.1}°C – {t_max:.1}°C</b> |
    Global ΔT Median: <b>{med:+.1}°C</b>
  </div>
  {verdict_banners}
  {shift_banner}
  {coverage_banner}
  <div class="grid">
    <div class="card"><h3>Anomaly Overlay on Clean Aligned RGB</h3><img src="overlay_rgb.png" alt="overlay"></div>
    <div class="card"><h3>Envelope ΔT Map (Hot=Red, Cold=Blue)</h3><img src="delta_map.png" alt="delta"></div>
    <div class="card"><h3>Golden Baseline ({t_min:.1}–{t_max:.1}°C)</h3><img src="golden_thermal.png" alt="golden"></div>
    <div class="card"><h3>Aligned UUT ({t_min:.1}–{t_max:.1}°C)</h3><img src="uut_thermal.png" alt="uut"></div>
  </div>
  <h2>Detected Anomalies ({count})</h2>
  <table>
    <thead><tr><th>ID</th><th>Type</th><th>Area</th><th>UUT Peak</th><th>Golden</th><th>Env ΔT</th><th>Triage Guidance</th></tr></thead>
    <tbody>{rows}</tbody>
  </table>
</body>
</html>
"#,
        verdict_banners = verdict_banners(report),
        uut = escape_html(&report.uut_source),
        gold = escape_html(&report.golden_source),
        prof = escape_html(&report.profile_id),
        side = report.side,
        mode = report.alignment.mode,
        conf = report.alignment.confidence_score,
        inliers = report.alignment.inliers,
        reproj = report.alignment.mean_reproj_err_px,
        scale = report.alignment.scale_factor,
        px = report.alignment.thermal_polish_px.0,
        py = report.alignment.thermal_polish_px.1,
        med = report.stats.raw_delta_median_c,
        count = report.anomalies.len(),
    )
}

fn sample_f32_bilinear(arr: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let x0 = x.floor() as isize;
    let y0 = y.floor() as isize;
    let x1 = (x0 + 1).min(w as isize - 1).max(0) as usize;
    let y1 = (y0 + 1).min(h as isize - 1).max(0) as usize;
    let cx0 = x0.clamp(0, w as isize - 1) as usize;
    let cy0 = y0.clamp(0, h as isize - 1) as usize;
    let fx = (x - x0 as f32).clamp(0.0, 1.0);
    let fy = (y - y0 as f32).clamp(0.0, 1.0);

    let v00 = arr[cy0 * w + cx0];
    let v10 = arr[cy0 * w + x1];
    let v01 = arr[y1 * w + cx0];
    let v11 = arr[y1 * w + x1];
    if !(v00.is_finite() && v10.is_finite() && v01.is_finite() && v11.is_finite()) {
        return arr[cy0 * w + cx0];
    }
    let top = v00 * (1.0 - fx) + v10 * fx;
    let bot = v01 * (1.0 - fx) + v11 * fx;
    top * (1.0 - fy) + bot * fy
}

fn ironbow_lut(t: f32) -> Rgb<u8> {
    let stops: [(f32, [f32; 3]); 5] = [
        (0.00, [10.0, 8.0, 45.0]),
        (0.25, [110.0, 20.0, 130.0]),
        (0.50, [215.0, 65.0, 45.0]),
        (0.75, [250.0, 180.0, 30.0]),
        (1.00, [255.0, 255.0, 225.0]),
    ];
    lerp_stops(&stops, t)
}

fn diverging_lut(v: f32) -> Rgb<u8> {
    if v >= 0.0 {
        let stops: [(f32, [f32; 3]); 3] = [
            (0.0, [28.0, 32.0, 42.0]),
            (0.5, [235.0, 75.0, 35.0]),
            (1.0, [255.0, 235.0, 80.0]),
        ];
        lerp_stops(&stops, v)
    } else {
        let stops: [(f32, [f32; 3]); 3] = [
            (0.0, [28.0, 32.0, 42.0]),
            (0.5, [35.0, 145.0, 245.0]),
            (1.0, [180.0, 240.0, 255.0]),
        ];
        lerp_stops(&stops, -v)
    }
}

fn lerp_stops(stops: &[(f32, [f32; 3])], t: f32) -> Rgb<u8> {
    let t = t.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        if t <= w[1].0 {
            let k = (t - w[0].0) / (w[1].0 - w[0].0).max(1e-6);
            return Rgb([
                (w[0].1[0] + k * (w[1].1[0] - w[0].1[0])) as u8,
                (w[0].1[1] + k * (w[1].1[1] - w[0].1[1])) as u8,
                (w[0].1[2] + k * (w[1].1[2] - w[0].1[2])) as u8,
            ]);
        }
    }
    let last = stops[stops.len() - 1].1;
    Rgb([last[0] as u8, last[1] as u8, last[2] as u8])
}

/// Encodes an `RgbImage` into in-memory PNG bytes.
pub fn encode_rgb_png_bytes(img: &RgbImage) -> Result<Vec<u8>, CoreError> {
    let mut buf = Vec::new();
    let enc = PngEncoder::new(&mut buf);
    enc.write_image(img.as_raw(), img.width(), img.height(), ColorType::Rgb8.into())?;
    Ok(buf)
}

/// Encodes an `RgbaImage` into in-memory PNG bytes.
pub fn encode_rgba_png_bytes(img: &RgbaImage) -> Result<Vec<u8>, CoreError> {
    let mut buf = Vec::new();
    let enc = PngEncoder::new(&mut buf);
    enc.write_image(
        img.as_raw(),
        img.width(),
        img.height(),
        ColorType::Rgba8.into(),
    )?;
    Ok(buf)
}

/// Extracts prominent Sobel edges from `fov_rgb` as a transparent cyan-green wireframe
/// for the Live UVC Alignment Coach ghost overlay.
pub fn render_edge_wireframe_rgba(fov_rgb: &RgbImage) -> RgbaImage {
    let w = fov_rgb.width() as usize;
    let h = fov_rgb.height() as usize;
    let mut out = RgbaImage::new(w as u32, h as u32);
    if w < 3 || h < 3 {
        return out;
    }

    let mut luma = vec![0i32; w * h];
    for y in 0..h {
        for x in 0..w {
            let p = fov_rgb.get_pixel(x as u32, y as u32).0;
            luma[y * w + x] = (p[0] as i32 * 77 + p[1] as i32 * 150 + p[2] as i32 * 29) >> 8;
        }
    }

    let mut mag = vec![0u16; w * h];
    let mut hist = [0usize; 1024];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let gx = -luma[(y - 1) * w + (x - 1)]
                + luma[(y - 1) * w + (x + 1)]
                - 2 * luma[y * w + (x - 1)]
                + 2 * luma[y * w + (x + 1)]
                - luma[(y + 1) * w + (x - 1)]
                + luma[(y + 1) * w + (x + 1)];
            let gy = -luma[(y - 1) * w + (x - 1)]
                - 2 * luma[(y - 1) * w + x]
                - luma[(y - 1) * w + (x + 1)]
                + luma[(y + 1) * w + (x - 1)]
                + 2 * luma[(y + 1) * w + x]
                + luma[(y + 1) * w + (x + 1)];
            let m = (gx.abs() + gy.abs()).min(1023) as u16;
            mag[y * w + x] = m;
            hist[m as usize] += 1;
        }
    }

    // Keep top ~12% strongest edges (adaptive p88)
    let target = (w * h * 88) / 100;
    let mut acc = 0usize;
    let mut thresh = 90u16;
    for (val, &cnt) in hist.iter().enumerate() {
        acc += cnt;
        if acc >= target {
            thresh = (val as u16).max(60);
            break;
        }
    }

    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let m = mag[y * w + x];
            if m >= thresh {
                let alpha = (((m - thresh) as u32 * 220) / 240 + 70).min(230) as u8;
                out.put_pixel(x as u32, y as u32, Rgba([56, 224, 248, alpha]));
            }
        }
    }
    out
}

fn draw_rect(img: &mut RgbImage, x0: i32, y0: i32, x1: i32, y1: i32, col: Rgb<u8>, thick: i32) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    if w <= 0 || h <= 0 {
        return;
    }
    for t in 0..thick {
        let lx0 = (x0 - t).clamp(0, w - 1);
        let rx1 = (x1 + t).clamp(0, w - 1);
        let ty0 = (y0 - t).clamp(0, h - 1);
        let by1 = (y1 + t).clamp(0, h - 1);
        for x in lx0..=rx1 {
            img.put_pixel(x as u32, ty0 as u32, col);
            img.put_pixel(x as u32, by1 as u32, col);
        }
        for y in ty0..=by1 {
            img.put_pixel(lx0 as u32, y as u32, col);
            img.put_pixel(rx1 as u32, y as u32, col);
        }
    }
}

fn draw_label_box(img: &mut RgbImage, x: i32, y: i32, text: &str, col: Rgb<u8>) {
    let bw = (text.len() as i32 * 6) + 6;
    let bh = 11i32;
    let w = img.width() as i32;
    let h = img.height() as i32;
    for py in y.max(0)..(y + bh).min(h) {
        for px in x.max(0)..(x + bw).min(w) {
            img.put_pixel(px as u32, py as u32, Rgb([15, 20, 30]));
        }
    }
    for (ci, ch) in text.chars().enumerate() {
        let glyph = glyph_5x7(ch);
        let gx = x + 3 + ci as i32 * 6;
        let gy = y + 2;
        for (row, bits) in glyph.iter().enumerate() {
            for col_bit in 0..5 {
                if (bits >> (4 - col_bit)) & 1 == 1 {
                    let px = gx + col_bit;
                    let py = gy + row as i32;
                    if px >= 0 && px < w && py >= 0 && py < h {
                        img.put_pixel(px as u32, py as u32, col);
                    }
                }
            }
        }
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        _ => [0x00; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::AlignmentQuality;
    use crate::analyze::{BoardThermalStats, Severity, ThermalAnomaly};
    use crate::profile::{AlignmentMode, BoardSide};

    #[test]
    fn render_overlay_and_draw_rect_handle_narrow_and_empty_images() {
        let mut empty = RgbImage::new(0, 0);
        draw_rect(&mut empty, 0, 0, 10, 10, Rgb([255, 0, 0]), 2);

        let base = RgbImage::new(64, 48);
        let profile = BoardProfile::default();
        let report = AnalysisReport {
            profile_id: "narrow".into(),
            side: BoardSide::Front,
            golden_source: "g.fff".into(),
            uut_source: "u.fff".into(),
            alignment: AlignmentQuality {
                mode: AlignmentMode::Fixed,
                raw_matches: 0,
                inliers: 0,
                inlier_ratio: 0.0,
                mean_reproj_err_px: 0.0,
                scale_factor: 1.0,
                rotation_deg: 0.0,
                center_shift_px: 0.0,
                thermal_polish_px: (0, 0),
                confidence_score: 80.0,
                passed: true,
                guidance: vec![],
                method: Default::default(),
            },
            stats: BoardThermalStats {
                valid_roi_pixels: 100,
                total_roi_pixels: 100,
                gold_min_c: 20.0,
                gold_max_c: 40.0,
                gold_median_c: 25.0,
                gold_p95_c: 35.0,
                uut_min_c: 20.0,
                uut_max_c: 55.0,
                uut_median_c: 25.0,
                uut_p95_c: 45.0,
                raw_delta_min_c: 0.0,
                raw_delta_median_c: 0.0,
                raw_delta_max_c: 15.0,
                rel_delta_min_c: 0.0,
                rel_delta_max_c: 15.0,
                env_delta_min_c: 0.0,
                env_delta_max_c: 15.0,
                global_shift_warning: None,
                roi_coverage_warning: None,
                reference_gap_pixels: 0,
            },
            anomalies: vec![ThermalAnomaly {
                id: 1,
                polarity: AnomalyPolarity::Hot,
                severity: Severity::Critical,
                side: BoardSide::Front,
                area_px: 4,
                bbox_thermal: (4, 4, 8, 8),
                centroid_norm: (0.4, 0.4),
                peak_uut_c: 55.0,
                peak_gold_c: 40.0,
                peak_raw_delta_c: 15.0,
                peak_rel_delta_c: 15.0,
                peak_env_delta_c: 15.0,
                matched_zones: vec![],
                triage_hints: vec![],
                at_scale_max: false,
                no_reference: false,
            }],
            env_delta_map: vec![0.0; 16 * 12],
            raw_delta_map: vec![0.0; 16 * 12],
            verdict: None,
            notices: vec![],
        };
        let out = render_overlay_rgb(&base, &report, 16, 12, &profile);
        assert_eq!(out.dimensions(), (64, 48));
    }
}

#[cfg(test)]
mod unchecked_area_tests {
    use super::*;
    use crate::align::AlignmentQuality;
    use crate::analyze::BoardThermalStats;
    use crate::profile::{AlignmentMode, BoardSide};

    /// A 4x1 report whose right half was not compared.
    fn half_checked() -> AnalysisReport {
        let stats: BoardThermalStats = serde_json::from_str(
            r#"{"valid_roi_pixels":2,"gold_min_c":0,"gold_max_c":0,"gold_median_c":0,"gold_p95_c":0,
            "uut_min_c":0,"uut_max_c":0,"uut_median_c":0,"uut_p95_c":0,"raw_delta_min_c":0,
            "raw_delta_median_c":0,"raw_delta_max_c":0,"rel_delta_min_c":0,"rel_delta_max_c":0,
            "env_delta_min_c":0,"env_delta_max_c":0,"global_shift_warning":null}"#,
        )
        .unwrap();
        AnalysisReport {
            profile_id: "p".into(),
            side: BoardSide::Front,
            golden_source: "g".into(),
            uut_source: "u".into(),
            alignment: AlignmentQuality {
                mode: AlignmentMode::Fixed,
                raw_matches: 0,
                inliers: 0,
                inlier_ratio: 0.0,
                mean_reproj_err_px: 0.0,
                scale_factor: 1.0,
                rotation_deg: 0.0,
                center_shift_px: 0.0,
                thermal_polish_px: (0, 0),
                confidence_score: 90.0,
                passed: true,
                guidance: Vec::new(),
                method: Default::default(),
            },
            stats,
            anomalies: Vec::new(),
            env_delta_map: vec![0.0; 4],
            raw_delta_map: vec![0.0, 0.0, f32::NAN, f32::NAN],
            verdict: None,
            notices: Vec::new(),
        }
    }

    #[test]
    fn unchecked_pixels_do_not_look_like_no_difference() {
        let report = half_checked();
        let map = render_delta_map_image(&report, 4, 1, 20.0, 4);
        let no_difference = diverging_lut(0.0);
        assert_eq!(*map.get_pixel(1, 1), no_difference);
        let unchecked = map.get_pixel(13, 1).0;
        assert!(unchecked[0] >= 80 && unchecked[0] == unchecked[2], "{unchecked:?}");

        let base = RgbImage::from_pixel(16, 4, Rgb([200, 40, 40]));
        let blend = render_heat_blend_rgb(&base, &report, 4, 1);
        assert_eq!(*blend.get_pixel(1, 1), Rgb([200, 40, 40]));
        assert_ne!(*blend.get_pixel(13, 1), Rgb([200, 40, 40]));
    }

    #[test]
    fn report_without_a_pixel_total_still_derives_clear() {
        let report = half_checked();
        assert_eq!(report.stats.total_roi_pixels, 0);
        assert_eq!(report.effective_verdict(), Verdict::Clear);
    }
}
