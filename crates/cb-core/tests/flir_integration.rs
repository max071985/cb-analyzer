use cb_core::{
    AlignmentMode, AnomalyPolarity, BoardProfile, BoardSide, CaptureSource, FlirRjpegSource,
    align_to_golden, align_with_manual_points, analyze_aligned_board, correlate_front_back,
    render_edge_wireframe_rgba, score_live_frame,
};
use image::codecs::jpeg::JpegEncoder;
use std::path::PathBuf;

fn raw_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("raw-data")
        .join(name)
}

#[test]
fn radiometric_decoding_extracts_true_celsius_and_clean_rgb() {
    let f24 = FlirRjpegSource::new(raw_path("FLIR0024.jpg"))
        .capture()
        .expect("decode FLIR0024");
    assert_eq!(f24.thermal_width, 160);
    assert_eq!(f24.thermal_height, 120);
    assert_eq!(f24.visual_rgb.dimensions(), (640, 480));
    assert_eq!(f24.calibration.camera_model, "FLIR C5");
    let (min24, max24, _, _) = f24.summary_stats();
    assert!((20.5..=22.5).contains(&min24), "min24={min24}");
    assert!((39.0..=40.5).contains(&max24), "max24={max24}");

    // FLIR0028 screen colorbar clipped at 33.1C, but radiometric peak is ~55.6C
    let f28 = FlirRjpegSource::new(raw_path("FLIR0028.jpg"))
        .capture()
        .expect("decode FLIR0028");
    let (_, max28, _, _) = f28.summary_stats();
    assert!((55.0..=56.5).contains(&max28), "max28={max28}");
}

#[test]
fn handheld_repeatability_pairs_produce_zero_false_positives() {
    let profile = BoardProfile::default();
    let pairs = [
        ("FLIR0024.jpg", "FLIR0025.jpg"),
        ("FLIR0028.jpg", "FLIR0029.jpg"),
        ("FLIR0032.jpg", "FLIR0033.jpg"),
    ];

    for (g_name, u_name) in pairs {
        let g = FlirRjpegSource::new(raw_path(g_name)).capture().unwrap();
        let u = FlirRjpegSource::new(raw_path(u_name)).capture().unwrap();
        let aligned =
            align_to_golden(&g, &u, &profile, Some(AlignmentMode::Handheld)).expect("align");
        assert!(
            aligned.quality.passed,
            "{u_name} vs {g_name} failed alignment: {:?}",
            aligned.quality
        );
        let rep = analyze_aligned_board(
            &g,
            &u.source_name,
            &aligned.aligned_uut_temp_c,
            aligned.quality,
            BoardSide::Front,
            &profile,
        );
        assert!(
            rep.anomalies.is_empty(),
            "{u_name} vs {g_name} had false-positive anomalies: {:?}",
            rep.anomalies
        );
    }
}

#[test]
fn detects_board_b_hot_fault_through_board_and_board_c_cold_fault() {
    let profile = BoardProfile::default();

    let g_front = FlirRjpegSource::new(raw_path("FLIR0024.jpg")).capture().unwrap();
    let g_back = FlirRjpegSource::new(raw_path("FLIR0026.jpg")).capture().unwrap();

    // Board B Front (Hot IC)
    let b_front = FlirRjpegSource::new(raw_path("FLIR0028.jpg")).capture().unwrap();
    let al_bf = align_to_golden(&g_front, &b_front, &profile, Some(AlignmentMode::Handheld))
        .expect("align B front");
    assert!(al_bf.quality.passed);
    let rep_bf = analyze_aligned_board(
        &g_front,
        &b_front.source_name,
        &al_bf.aligned_uut_temp_c,
        al_bf.quality,
        BoardSide::Front,
        &profile,
    );
    assert!(
        rep_bf
            .anomalies
            .iter()
            .any(|a| a.polarity == AnomalyPolarity::Hot && a.peak_uut_c > 53.0),
        "expected Board B front hot anomaly, got {:?}",
        rep_bf.anomalies
    );

    // Board B Back (Through-board hotspot)
    let b_back = FlirRjpegSource::new(raw_path("FLIR0030.jpg")).capture().unwrap();
    let al_bb = align_to_golden(&g_back, &b_back, &profile, Some(AlignmentMode::Handheld))
        .expect("align B back");
    assert!(al_bb.quality.passed);
    let rep_bb = analyze_aligned_board(
        &g_back,
        &b_back.source_name,
        &al_bb.aligned_uut_temp_c,
        al_bb.quality,
        BoardSide::Back,
        &profile,
    );
    assert!(
        rep_bb
            .anomalies
            .iter()
            .any(|a| a.polarity == AnomalyPolarity::Hot),
        "expected Board B back hot anomaly, got {:?}",
        rep_bb.anomalies
    );

    let tb_matches = correlate_front_back(&rep_bf, &rep_bb, 0.15);
    assert!(
        !tb_matches.is_empty(),
        "expected front/back through-board correlation for Board B"
    );

    // Board C Front (Cold / underpowered rail)
    let c_front = FlirRjpegSource::new(raw_path("FLIR0032.jpg")).capture().unwrap();
    let al_cf = align_to_golden(&g_front, &c_front, &profile, Some(AlignmentMode::Handheld))
        .expect("align C front");
    assert!(al_cf.quality.passed);
    let rep_cf = analyze_aligned_board(
        &g_front,
        &c_front.source_name,
        &al_cf.aligned_uut_temp_c,
        al_cf.quality,
        BoardSide::Front,
        &profile,
    );
    assert!(
        rep_cf
            .anomalies
            .iter()
            .any(|a| a.polarity == AnomalyPolarity::Cold && a.peak_raw_delta_c < -8.0),
        "expected Board C front cold anomaly, got {:?}",
        rep_cf.anomalies
    );
}

#[test]
fn manual_alignment_and_live_coach_primitives_work() {
    let profile = BoardProfile::default();
    let f24 = FlirRjpegSource::new(raw_path("FLIR0024.jpg")).capture().unwrap();
    let f25 = FlirRjpegSource::new(raw_path("FLIR0025.jpg")).capture().unwrap();

    let corners = [(0.1, 0.1), (0.9, 0.1), (0.9, 0.9), (0.1, 0.9)];
    let manual = align_with_manual_points(&f24, &f24, &profile, corners, corners)
        .expect("manual identity alignment");
    assert!(manual.quality.passed);
    let rep = analyze_aligned_board(
        &f24,
        &f24.source_name,
        &manual.aligned_uut_temp_c,
        manual.quality,
        BoardSide::Front,
        &profile,
    );
    assert!(rep.anomalies.is_empty());

    // Live frame scoring using FLIR0025's thermal-FOV RGB encoded as JPEG
    let fov25 = f25.extract_thermal_fov_rgb(profile.parallax_offset, 640, 480);
    let mut jpeg_buf = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg_buf, 85)
        .encode_image(&fov25)
        .unwrap();
    let live = score_live_frame(&f24, &jpeg_buf, &profile, AlignmentMode::Handheld)
        .expect("score live frame");
    assert!(live.quality.confidence_score > 60.0, "live={:?}", live.quality);
    assert!(live.board_quad_norm.is_some());

    // Edge wireframe generation
    let wire = render_edge_wireframe_rgba(&fov25);
    assert_eq!(wire.dimensions(), (640, 480));
    let non_zero = wire.pixels().filter(|p| p.0[3] > 0).count();
    let transparent = wire.pixels().filter(|p| p.0[3] == 0).count();
    assert!(non_zero > 1000 && transparent > 1000);
}
