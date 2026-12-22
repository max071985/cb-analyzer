//! A technician acts on the verdict, so these check that nothing unchecked, unknown or
//! hidden can read as a pass.

use cb_core::{
    AlignmentMethod, AlignmentMode, AlignmentQuality, AnalysisContext, AnalysisNotice,
    AnalysisReport, AnomalyPolarity, BoardProfile, BoardSide, BoardZone, CalibratedScale,
    CameraCalibration, PipInfo, RectNorm, Severity, ThermalFrame, UVC_CALIBRATED_CAMERA_MODEL,
    Verdict, analyze_aligned_board_with, write_comparison_report_html,
};
use image::RgbImage;

const W: usize = 160;
const H: usize = 120;
const FULL: RectNorm = RectNorm { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
const SCALE_20_60: CalibratedScale = CalibratedScale { min_c: 20.0, max_c: 60.0 };

fn calibration() -> CameraCalibration {
    CameraCalibration {
        camera_model: "FLIR C5".into(),
        emissivity: 0.95,
        object_distance_m: 0.3,
        reflected_temp_k: 293.15,
        atmospheric_temp_k: 293.15,
        planck_r1: 16528.0,
        planck_b: 1427.5,
        planck_f: 1.0,
        planck_o: -1307,
        planck_r2: 0.012,
    }
}

fn frame(temp_c: Vec<f32>) -> ThermalFrame {
    ThermalFrame {
        source_name: "gold.fff".into(),
        timestamp: None,
        thermal_width: W,
        thermal_height: H,
        temp_c,
        visual_rgb: RgbImage::new(W as u32, H as u32),
        calibration: calibration(),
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

fn flat(t: f32) -> Vec<f32> {
    vec![t; W * H]
}

/// Sets the pixels `x0..x0+w`, `y0..y0+h`.
fn fill(map: &mut [f32], x0: usize, y0: usize, w: usize, h: usize, t: f32) {
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            map[y * W + x] = t;
        }
    }
}

fn quality(passed: bool) -> AlignmentQuality {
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
        passed,
        guidance: vec!["Alignment locked".into()],
        method: Default::default(),
    }
}

fn full_board() -> BoardProfile {
    BoardProfile { board_roi: FULL, ..Default::default() }
}

fn run_with(
    gold: &ThermalFrame,
    uut: &[f32],
    passed: bool,
    profile: &BoardProfile,
    ctx: &AnalysisContext,
) -> AnalysisReport {
    analyze_aligned_board_with(gold, "uut.jpg", uut, quality(passed), BoardSide::Front, profile, ctx)
}

fn run(gold: &[f32], uut: &[f32]) -> AnalysisReport {
    run_with(&frame(gold.to_vec()), uut, true, &full_board(), &AnalysisContext::default())
}

fn video_ctx(golden: Option<CalibratedScale>) -> AnalysisContext {
    AnalysisContext {
        uut_scale: Some(SCALE_20_60),
        golden_scale: golden,
        ..Default::default()
    }
}

fn of(report: &AnalysisReport, polarity: AnomalyPolarity) -> Vec<&cb_core::ThermalAnomaly> {
    report.anomalies.iter().filter(|a| a.polarity == polarity).collect()
}

fn clipped_notice(report: &AnalysisReport) -> Option<usize> {
    report.notices.iter().find_map(|n| match n {
        AnalysisNotice::ScaleClipped { pixels, .. } => Some(*pixels),
        _ => None,
    })
}

// --- verdict ---

#[test]
fn verdict_clear_weak_and_suspects() {
    let gold = flat(30.0);
    assert_eq!(run(&gold, &gold).verdict, Some(Verdict::Clear));

    let weak = run_with(&frame(gold.clone()), &gold, false, &full_board(), &Default::default());
    assert_eq!(weak.verdict, Some(Verdict::Weak));

    let mut hot = gold.clone();
    fill(&mut hot, 50, 50, 8, 8, 45.0);
    assert_eq!(run(&gold, &hot).verdict, Some(Verdict::Suspects));
}

#[test]
fn mask_over_the_whole_board_is_not_checked() {
    let gold = flat(30.0);
    let mut profile = full_board();
    profile.exclusion_zones.push(BoardZone {
        id: "m".into(),
        name: "all".into(),
        side: BoardSide::Front,
        rect: FULL,
        component_class: None,
        notes: None,
    });
    let rep = run_with(&frame(gold.clone()), &gold, true, &profile, &Default::default());
    assert_eq!(rep.stats.valid_roi_pixels, 0);
    assert_eq!(rep.verdict, Some(Verdict::NotChecked));
}

#[test]
fn reference_without_temperatures_is_not_checked() {
    let rep = run(&flat(f32::NAN), &flat(30.0));
    assert_eq!(rep.stats.reference_gap_pixels, W * H);
    assert!(rep.notices.contains(&AnalysisNotice::ReferenceGap { pct: 100.0 }), "{:?}", rep.notices);
    assert_eq!(rep.verdict, Some(Verdict::NotChecked));
}

#[test]
fn low_coverage_is_not_checked_unless_a_fault_was_found() {
    let gold = flat(30.0);
    let mut uut = gold.clone();
    fill(&mut uut, 0, 0, W, 72, f32::NAN); // 60% outside the capture
    assert_eq!(run(&gold, &uut).verdict, Some(Verdict::NotChecked));

    fill(&mut uut, 50, 90, 8, 8, 45.0);
    let found = run(&gold, &uut);
    assert_eq!(found.anomalies.len(), 1);
    assert_eq!(found.verdict, Some(Verdict::Suspects));
    assert!(found.stats.roi_coverage_warning.is_some());

    let weak = run_with(&frame(gold), &uut, false, &full_board(), &Default::default());
    assert_eq!(weak.verdict, Some(Verdict::NotChecked));
}

#[test]
fn reference_gap_is_counted_and_reported() {
    let mut gold = flat(30.0);
    fill(&mut gold, 0, 0, 40, H, f32::NAN);
    let rep = run(&gold, &flat(30.0));
    assert_eq!(rep.stats.reference_gap_pixels, 40 * H);
    assert_eq!(rep.stats.total_roi_pixels, 120 * H);
    assert!(rep.stats.roi_coverage_warning.is_none());
    assert_eq!(rep.notices, vec![AnalysisNotice::ReferenceGap { pct: 25.0 }]);
    assert_eq!(rep.verdict, Some(Verdict::Clear));

    let mut speck = flat(30.0);
    fill(&mut speck, 0, 0, 10, 10, f32::NAN); // 0.5%
    let rep = run(&speck, &flat(30.0));
    assert_eq!(rep.stats.reference_gap_pixels, 100);
    assert!(rep.notices.is_empty());

    fill(&mut gold, 0, 0, 100, H, f32::NAN); // most of the board has no reference
    assert_eq!(run(&gold, &flat(30.0)).verdict, Some(Verdict::NotChecked));
}

#[test]
fn a_part_over_the_alarm_is_found_where_the_reference_is_blank() {
    let mut gold = flat(30.0);
    fill(&mut gold, 0, 0, 40, H, f32::NAN);
    let mut uut = flat(30.0);
    fill(&mut uut, 10, 50, 5, 5, 79.0); // under the 80 °C alarm: nothing can be said
    assert_eq!(run(&gold, &uut).verdict, Some(Verdict::Clear));

    fill(&mut uut, 10, 50, 5, 5, 90.0);
    let rep = run(&gold, &uut);
    assert_eq!(rep.verdict, Some(Verdict::Suspects));
    let a = &rep.anomalies[0];
    assert!(a.no_reference);
    assert_eq!((a.area_px, a.peak_uut_c, a.peak_gold_c), (25, 90.0, 80.0));
    assert_eq!((a.peak_raw_delta_c, a.peak_rel_delta_c, a.peak_env_delta_c), (10.0, 10.0, 10.0));
    assert_eq!(a.severity, Severity::Critical);
    assert_eq!(rep.stats.valid_roi_pixels, 120 * H, "still not counted as compared");
    // The interface expects numbers, and JSON has no NaN.
    let json = serde_json::to_value(&rep.anomalies).unwrap();
    assert!(!json.to_string().contains("null"), "{json}");
}

#[test]
fn a_part_over_the_alarm_on_the_edge_of_a_blank_area_is_one_finding() {
    let mut gold = flat(30.0);
    fill(&mut gold, 0, 0, 40, H, f32::NAN);
    let mut uut = flat(30.0);
    fill(&mut uut, 38, 50, 2, 1, 95.0); // blank side, hotter
    fill(&mut uut, 40, 50, 2, 1, 90.0);
    let rep = run(&gold, &uut);
    assert_eq!(rep.anomalies.len(), 1);
    let a = &rep.anomalies[0];
    assert!(!a.no_reference);
    assert_eq!((a.area_px, a.peak_uut_c, a.peak_gold_c, a.peak_env_delta_c), (4, 95.0, 30.0, 60.0));
}

#[test]
fn a_part_over_the_alarm_is_found_when_nothing_could_be_compared() {
    let mut uut = flat(30.0);
    fill(&mut uut, 10, 50, 5, 5, 90.0);
    assert_eq!(run(&flat(f32::NAN), &uut).verdict, Some(Verdict::Suspects));
}

#[test]
fn thermal_only_alignment_says_the_board_was_not_verified() {
    let gold = frame(flat(30.0));
    let mut q = quality(true);
    q.method = AlignmentMethod::ThermalOnly;
    let rep = analyze_aligned_board_with(
        &gold, "u", &gold.temp_c, q, BoardSide::Front, &full_board(), &Default::default(),
    );
    assert_eq!(rep.notices, vec![AnalysisNotice::BoardNotVerified]);
}

// --- decoding settings ---

#[test]
fn different_decoding_settings_are_reported() {
    let gold = frame(flat(30.0));
    let mut other = calibration();
    other.emissivity = 0.7;
    other.reflected_temp_k = 298.15;
    let mut ctx = AnalysisContext { uut_calibration: Some(other), ..Default::default() };
    let rep = run_with(&gold, &gold.temp_c, true, &full_board(), &ctx);
    assert_eq!(
        rep.notices,
        vec![
            AnalysisNotice::EmissivityMismatch { golden: 0.95, uut: 0.7 },
            AnalysisNotice::ReflectedTempMismatch { golden_c: 293.15 - 273.15, uut_c: 298.15 - 273.15 },
        ]
    );

    ctx.emissivity_overridden = true;
    assert!(run_with(&gold, &gold.temp_c, true, &full_board(), &ctx).notices.is_empty());

    ctx.emissivity_overridden = false;
    ctx.uut_calibration.as_mut().unwrap().camera_model = UVC_CALIBRATED_CAMERA_MODEL.into();
    assert!(run_with(&gold, &gold.temp_c, true, &full_board(), &ctx).notices.is_empty());

    let mut video = frame(flat(30.0));
    video.calibration.camera_model = UVC_CALIBRATED_CAMERA_MODEL.into();
    ctx.uut_calibration.as_mut().unwrap().camera_model = "FLIR C5".into();
    assert!(run_with(&video, &video.temp_c, true, &full_board(), &ctx).notices.is_empty());

    let mut close = calibration();
    close.emissivity = 0.94;
    close.reflected_temp_k = 295.15;
    ctx.uut_calibration = Some(close);
    assert!(run_with(&gold, &gold.temp_c, true, &full_board(), &ctx).notices.is_empty());
}

// --- calibrated video at the top of its scale ---

/// A reference part at 57 °C; the capture of it is filled in by each test.
fn reference_part() -> Vec<f32> {
    let mut gold = flat(30.0);
    fill(&mut gold, 40, 40, 20, 20, 57.0);
    gold
}

#[test]
fn part_clipped_at_the_scale_top_is_a_suspect() {
    let gold = reference_part();
    let mut uut = gold.clone();
    fill(&mut uut, 45, 45, 10, 10, 60.0);
    let rep = run_with(&frame(gold), &uut, true, &full_board(), &video_ctx(Some(SCALE_20_60)));
    let hot = of(&rep, AnomalyPolarity::Hot);
    assert_eq!(hot.len(), 1, "{:?}", rep.anomalies);
    assert!(hot[0].at_scale_max);
    assert_eq!(hot[0].severity, Severity::Warning);
    assert_eq!(hot[0].area_px, 100);
    assert_eq!(hot[0].peak_uut_c, 60.0);
    assert!(hot[0].triage_hints.iter().any(|h| h.contains("at or above 60.0°C")), "{:?}", hot[0].triage_hints);
    assert_eq!(clipped_notice(&rep), Some(100));
    assert_eq!(rep.verdict, Some(Verdict::Suspects));
}

#[test]
fn one_grey_level_below_the_maximum_counts_as_clipped_but_two_do_not() {
    let gold = reference_part();
    let step = 40.0 / 255.0;
    for (reading, expected) in [(60.0 - step, 1), (60.0 - 2.0 * step, 0)] {
        let mut uut = gold.clone();
        fill(&mut uut, 45, 45, 3, 3, reading);
        let rep = run_with(&frame(gold.clone()), &uut, true, &full_board(), &video_ctx(None));
        assert_eq!(rep.anomalies.len(), expected, "reading {reading}");
    }
}

#[test]
fn blurred_edges_count_towards_a_clipped_spot() {
    let gold = reference_part();
    let mut uut = gold.clone();
    fill(&mut uut, 45, 45, 2, 1, 60.0);
    let rep = run_with(&frame(gold.clone()), &uut, true, &full_board(), &video_ctx(None));
    assert!(rep.anomalies.is_empty(), "two pixels are below the smallest spot");
    assert_eq!(clipped_notice(&rep), None);

    fill(&mut uut, 45, 46, 2, 1, 59.0);
    let rep = run_with(&frame(gold), &uut, true, &full_board(), &video_ctx(None));
    assert_eq!(rep.anomalies.len(), 1);
    assert_eq!(rep.anomalies[0].area_px, 4);
    assert!(rep.anomalies[0].at_scale_max);
    assert_eq!(clipped_notice(&rep), Some(2));
}

/// `map` seen through a slightly moved camera: rotated about (`cx`, `cy`), shifted, and
/// resampled bilinearly as the alignment warp does.
fn warped(map: &[f32], cx: f32, cy: f32, shift: f32, degrees: f32) -> Vec<f32> {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let at = |x: usize, y: usize| map[y.min(H - 1) * W + x.min(W - 1)];
    (0..W * H)
        .map(|i| {
            let (dx, dy) = ((i % W) as f32 - cx, (i / W) as f32 - cy);
            let sx = (cx + cos * dx - sin * dy + shift).clamp(0.0, (W - 1) as f32);
            let sy = (cy + sin * dx + cos * dy + shift).clamp(0.0, (H - 1) as f32);
            let (x, y) = (sx.floor() as usize, sy.floor() as usize);
            let (fx, fy) = (sx - x as f32, sy - y as f32);
            let top = at(x, y) * (1.0 - fx) + at(x + 1, y) * fx;
            let bottom = at(x, y + 1) * (1.0 - fx) + at(x + 1, y + 1) * fx;
            top * (1.0 - fy) + bottom * fy
        })
        .collect()
}

#[test]
fn small_clipped_spot_survives_the_alignment_warp() {
    // A part at 57 °C (no threshold finding) and the board around it at 30 °C.
    for background in [57.0, 30.0] {
        let gold = flat(background);
        for size in [2, 4] {
            for degrees in [0.0, 3.0, -5.0] {
                let mut sharp = gold.clone();
                fill(&mut sharp, 50, 50, size, size, 60.0);
                let centre = 50.0 + (size - 1) as f32 / 2.0;
                let uut = warped(&sharp, centre, centre, 0.5, degrees);
                let rep = run_with(&frame(gold.clone()), &uut, true, &full_board(), &video_ctx(None));
                let case = format!("{size}x{size} on {background} at {degrees}°: {:?}", rep.anomalies);
                assert_eq!(rep.anomalies.len(), 1, "{case}");
                assert!(rep.anomalies[0].at_scale_max, "{case}");
                assert_eq!(rep.verdict, Some(Verdict::Suspects), "{case}");
            }
        }
    }
}

#[test]
fn warm_area_below_the_scale_top_is_not_clipped() {
    let gold = flat(57.0);
    let uut = warped(&gold, 80.0, 60.0, 0.5, 3.0);
    let rep = run_with(&frame(gold), &uut, true, &full_board(), &video_ctx(None));
    assert!(rep.anomalies.is_empty(), "{:?}", rep.anomalies);
    assert_eq!(clipped_notice(&rep), None);
    assert_eq!(rep.verdict, Some(Verdict::Clear));
}

#[test]
fn ordinary_finding_at_the_scale_top_is_marked_as_a_lower_bound() {
    let gold = flat(30.0);
    let mut uut = gold.clone();
    fill(&mut uut, 45, 45, 10, 10, 60.0);
    let rep = run_with(&frame(gold), &uut, true, &full_board(), &video_ctx(None));
    assert_eq!(rep.anomalies.len(), 1);
    assert_eq!(rep.anomalies[0].severity, Severity::Critical);
    assert!(rep.anomalies[0].at_scale_max);
}

#[test]
fn reference_and_capture_both_at_the_top_conclude_nothing() {
    let mut gold = flat(30.0);
    fill(&mut gold, 45, 45, 10, 10, 60.0);
    let rep = run_with(&frame(gold.clone()), &gold, true, &full_board(), &video_ctx(Some(SCALE_20_60)));
    assert!(rep.anomalies.is_empty(), "{:?}", rep.anomalies);
    assert_eq!(clipped_notice(&rep), Some(100));
}

#[test]
fn clipped_capture_of_a_hotter_reference_is_never_cold() {
    // The reference part really was at 90 °C, above the capture's scale.
    let mut gold = flat(30.0);
    fill(&mut gold, 45, 45, 10, 10, 90.0);
    let mut uut = flat(30.0);
    fill(&mut uut, 45, 45, 10, 10, 60.0);

    let rep = run_with(&frame(gold.clone()), &uut, true, &full_board(), &video_ctx(None));
    assert!(of(&rep, AnomalyPolarity::Cold).is_empty(), "{:?}", rep.anomalies);
    let hot = of(&rep, AnomalyPolarity::Hot);
    assert_eq!(hot.len(), 1);
    assert!(hot[0].at_scale_max);
    assert_eq!(hot[0].peak_env_delta_c, 0.0);

    // The reference tops out too: nothing can be concluded either way.
    let wide = CalibratedScale { min_c: 20.0, max_c: 90.0 };
    let rep = run_with(&frame(gold), &uut, true, &full_board(), &video_ctx(Some(wide)));
    assert!(rep.anomalies.is_empty(), "{:?}", rep.anomalies);
    assert_eq!(clipped_notice(&rep), Some(100));
}

// --- peaks ---

#[test]
fn peak_temperature_is_the_hottest_pixel_and_drives_the_alarm() {
    let mut gold = flat(30.0);
    fill(&mut gold, 40, 40, 8, 10, 75.0);
    let mut uut = gold.clone();
    fill(&mut uut, 42, 42, 6, 6, 83.0); // +8 on the hot part, over the 80 °C alarm
    fill(&mut uut, 48, 42, 1, 6, 82.0); // joins the two areas
    fill(&mut uut, 49, 40, 6, 10, 40.0); // +10 next to it
    let rep = run(&gold, &uut);
    assert_eq!(rep.anomalies.len(), 1, "{:?}", rep.anomalies);
    let a = &rep.anomalies[0];
    assert_eq!(a.peak_uut_c, 83.0);
    assert_eq!(a.peak_gold_c, 75.0);
    assert_eq!(a.peak_env_delta_c, 10.0);
    assert_eq!(a.severity, Severity::Critical);
    assert!(a.triage_hints[0].starts_with("Hotspot at 83.0°C"), "{:?}", a.triage_hints);
}

#[test]
fn cold_finding_is_read_where_it_deviates_most() {
    let mut gold = flat(30.0);
    fill(&mut gold, 40, 40, 5, 10, 60.0);
    let mut uut = gold.clone();
    fill(&mut uut, 40, 40, 4, 10, 40.0); // 20 below the reference, but warm
    fill(&mut uut, 44, 40, 1, 10, 23.0); // joins the two areas
    fill(&mut uut, 45, 40, 5, 10, 22.0); // 8 below, and the coldest
    let rep = run(&gold, &uut);
    assert_eq!(rep.anomalies.len(), 1, "{:?}", rep.anomalies);
    let a = &rep.anomalies[0];
    // Not 22 against 30: that is the coldest spot, but not the one that should be warm.
    assert_eq!(a.peak_uut_c, 40.0);
    assert_eq!(a.peak_gold_c, 60.0);
    assert_eq!(a.peak_env_delta_c, -20.0);
}

// --- hot and cold on a shifted board ---

/// Reference at 30 °C; the capture is `shift` warmer, except a 20x20 region at `region`.
fn shifted_board(shift: f32, region: f32) -> (Vec<f32>, Vec<f32>) {
    let gold = flat(30.0);
    let mut uut = flat(30.0 + shift);
    fill(&mut uut, 60, 60, 20, 20, 30.0 + region);
    (gold, uut)
}

#[test]
fn cold_region_on_a_much_warmer_board_is_reported() {
    let (gold, uut) = shifted_board(11.0, 5.5);
    let rep = run(&gold, &uut);
    let cold = of(&rep, AnomalyPolarity::Cold);
    assert_eq!(cold.len(), 1, "{:?}", rep.anomalies);
    assert_eq!(cold[0].area_px, 400);
    assert_eq!(cold[0].peak_env_delta_c, -5.5);
    // The same pixels are not also reported as hot.
    let hot = of(&rep, AnomalyPolarity::Hot);
    assert_eq!(hot.len(), 1);
    assert_eq!(hot[0].area_px, W * H - 400);
    assert_eq!(rep.env_delta_map[70 * W + 70], -5.5);
}

#[test]
fn hot_region_on_a_much_colder_board_is_reported() {
    let (gold, uut) = shifted_board(-11.0, -5.5);
    let rep = run(&gold, &uut);
    let hot = of(&rep, AnomalyPolarity::Hot);
    assert_eq!(hot.len(), 1, "{:?}", rep.anomalies);
    assert_eq!(hot[0].area_px, 400);
    assert_eq!(hot[0].peak_env_delta_c, 5.5);
    assert_eq!(of(&rep, AnomalyPolarity::Cold)[0].area_px, W * H - 400);
}

#[test]
fn cold_finding_uses_the_cold_delta_even_when_the_other_one_is_larger() {
    // +4.9 to the reference (not hot), -4.6 to the rest of the board (cold).
    let (gold, uut) = shifted_board(9.5, 4.9);
    let rep = run(&gold, &uut);
    let cold = of(&rep, AnomalyPolarity::Cold);
    assert_eq!(cold.len(), 1, "{:?}", rep.anomalies);
    assert!((cold[0].peak_env_delta_c + 4.6).abs() < 0.01, "{}", cold[0].peak_env_delta_c);
    assert_eq!(cold[0].severity, Severity::Warning);
}

#[test]
fn absolute_alarm_survives_on_a_region_colder_than_the_board() {
    let gold = flat(75.0);
    let mut uut = flat(92.0);
    fill(&mut uut, 60, 60, 20, 20, 81.0);
    let rep = run(&gold, &uut);
    assert_eq!(of(&rep, AnomalyPolarity::Cold)[0].area_px, 400);
    assert_eq!(of(&rep, AnomalyPolarity::Hot)[0].area_px, W * H);
}

// --- board settings ---

fn hot_spot() -> (Vec<f32>, Vec<f32>) {
    let gold = flat(30.0);
    let mut uut = gold.clone();
    fill(&mut uut, 50, 50, 8, 8, 55.0);
    (gold, uut)
}

#[test]
fn absurd_stored_settings_do_not_switch_detection_off() {
    let (gold, uut) = hot_spot();
    let mut min_blob = full_board();
    min_blob.thresholds.min_blob_pixels = 1_000_000;
    let mut limits = full_board();
    limits.thresholds.hot_abs_delta_c = 1e9;
    limits.thresholds.hot_rel_delta_c = 1e9;
    limits.thresholds.max_temp_alarm_c = 1e9;
    for profile in [min_blob, limits] {
        let rep = run_with(&frame(gold.clone()), &uut, true, &profile, &Default::default());
        assert_eq!(rep.anomalies.len(), 1, "{:?}", profile.thresholds);
        assert_eq!(rep.verdict, Some(Verdict::Suspects));
    }
}

#[test]
fn validate_rejects_settings_that_would_hide_faults() {
    type Change = fn(&mut BoardProfile);
    let bad: [(&str, Change); 12] = [
        ("min_blob_pixels", |p| p.thresholds.min_blob_pixels = 1_000_000),
        ("min_blob_pixels", |p| p.thresholds.min_blob_pixels = 0),
        ("hot_abs_delta_c", |p| p.thresholds.hot_abs_delta_c = 1000.0),
        ("hot_rel_delta_c", |p| p.thresholds.hot_rel_delta_c = -4.5),
        ("cold_abs_delta_c", |p| p.thresholds.cold_abs_delta_c = -1000.0),
        ("cold_rel_delta_c", |p| p.thresholds.cold_rel_delta_c = 4.5),
        ("max_temp_alarm_c", |p| p.thresholds.max_temp_alarm_c = 1e9),
        ("max_temp_alarm_c", |p| p.thresholds.max_temp_alarm_c = -1.0),
        ("board area", |p| p.board_roi = RectNorm { x: 0.5, y: 0.5, w: 0.001, h: 0.001 }),
        ("profile id", |p| p.id = " padded".into()),
        ("profile id", |p| p.id = "padded ".into()),
        ("profile id", |p| p.id = format!("a{}", " ".repeat(200))),
    ];
    let mut wrong = Vec::new();
    for (case, (setting, change)) in bad.into_iter().enumerate() {
        let mut p = BoardProfile::default();
        change(&mut p);
        match p.validate() {
            Ok(()) => wrong.push(format!("case {case} ({setting}) was accepted")),
            Err(e) if !e.to_string().contains(setting) => {
                wrong.push(format!("case {case} ({setting}) has an unclear message: {e}"))
            }
            Err(_) => {}
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn validate_accepts_everything_the_board_editor_can_save() {
    let mut p = BoardProfile::default();
    p.validate().unwrap();
    for (hot, cold, size) in [(0.1, -0.1, 0.02), (100.0, -100.0, 1.0)] {
        p.thresholds.hot_rel_delta_c = hot;
        p.thresholds.cold_rel_delta_c = cold;
        p.thresholds.hot_abs_delta_c = hot;
        p.thresholds.cold_abs_delta_c = cold;
        for origin in [0.0, 0.5, 1.0 - size] {
            let origin = if size == 1.0 { 0.0 } else { origin };
            p.board_roi = RectNorm { x: origin, y: origin, w: size, h: size };
            p.validate().unwrap();
        }
    }
}

// --- HTML report ---

fn html(report: &AnalysisReport, name: &str) -> String {
    let gold = frame(flat(30.0));
    let dir = std::env::temp_dir().join(format!("cb_verdict_{name}_{}", std::process::id()));
    write_comparison_report_html(&dir, &gold, &gold.temp_c, &RgbImage::new(640, 480), report, &full_board())
        .unwrap();
    let text = std::fs::read_to_string(dir.join("report.html")).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    text
}

const GREEN_ROW: &str = "No thermal anomalies detected";

#[test]
fn report_of_a_failed_alignment_warns_and_shows_no_pass() {
    let mut rep = run(&flat(30.0), &flat(30.0));
    rep.alignment.passed = false;
    rep.alignment.guidance = vec!["Move closer <13%>".into()];
    // Both with a stored verdict and as saved by an older version.
    for verdict in [Some(Verdict::Weak), None] {
        rep.verdict = verdict;
        let page = html(&rep, "weak");
        assert!(!page.contains(GREEN_ROW), "green row on a failed alignment");
        assert!(page.contains("The alignment did not pass."));
        assert!(page.contains("Alignment is weak"));
        assert!(page.contains("Move closer &lt;13%&gt;"));
        assert!(page.contains("that proves nothing"));
    }
}

#[test]
fn report_shows_green_only_for_a_fully_checked_clear_board() {
    let mut gold = flat(30.0);
    fill(&mut gold, 0, 0, 40, H, f32::NAN);
    let page = html(&run(&gold, &flat(30.0)), "gap");
    assert!(!page.contains(GREEN_ROW), "green row with a reference gap");
    assert!(page.contains("No anomalies in the checked area."));
    assert!(page.contains("25% of the board area has no temperature in the reference"));

    let mut uut = flat(30.0);
    fill(&mut uut, 0, 0, W, 20, f32::NAN);
    let page = html(&run(&flat(30.0), &uut), "coverage");
    assert!(!page.contains(GREEN_ROW), "green row with a coverage gap");

    let page = html(&run(&flat(f32::NAN), &flat(30.0)), "unchecked");
    assert!(!page.contains(GREEN_ROW), "green row when nothing was checked");
    assert!(page.contains("Not checked."));

    let page = html(&run(&flat(30.0), &flat(30.0)), "clear");
    assert!(page.contains(GREEN_ROW) && page.contains("verdict good"));
    assert!(!page.contains("did not pass"));
}

#[test]
fn report_shows_a_clipped_peak_as_a_lower_bound() {
    let gold = reference_part();
    let mut uut = gold.clone();
    fill(&mut uut, 45, 45, 10, 10, 60.0);
    let rep = run_with(&frame(gold), &uut, true, &full_board(), &video_ctx(None));
    let page = html(&rep, "clipped");
    assert!(page.contains("<td>at or above 60.0°C</td>"));
    assert!(page.contains("read at the top of the temperature scale"));
}
