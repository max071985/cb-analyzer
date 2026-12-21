use cb_core::flir::decode_flir_rjpeg_bytes;
use cb_core::{
    AlignmentMode, AnomalyPolarity, BoardProfile, BoardSide, CameraCalibration, CaptureSource,
    CoreError, FlirRjpegSource, PipInfo, ThermalFrame, align_to_golden, align_with_manual_points,
    analyze_aligned_board, correlate_front_back, recommended_render_scale,
    render_edge_wireframe_rgba, score_live_frame, write_comparison_report_html,
};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ColorType, ImageEncoder, Rgb, RgbImage};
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
        assert!(rep.stats.total_roi_pixels > 0);
        assert!(
            rep.stats.roi_coverage_warning.is_none(),
            "{u_name} vs {g_name} had unexpected coverage warning: {:?}",
            rep.stats.roi_coverage_warning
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

fn extract_fff_from_rjpeg(data: &[u8]) -> Vec<u8> {
    let mut pos = 2usize;
    let mut chunks: Vec<(u8, &[u8])> = Vec::new();
    while pos + 4 <= data.len() && data[pos] == 0xFF {
        let m = data[pos + 1];
        if m == 0xDA || m == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        let payload = &data[pos + 4..pos + 2 + len];
        if m == 0xE1 && payload.starts_with(b"FLIR\0") {
            chunks.push((payload[6], &payload[8..]));
        }
        pos += 2 + len;
    }
    chunks.sort_by_key(|(i, _)| *i);
    chunks.into_iter().flat_map(|(_, c)| c.iter().copied()).collect()
}

fn build_synthetic_fff(
    fff_be: bool,
    cam_rec: Vec<u8>,
    raw_rec: Vec<u8>,
    vis_rec: Option<Vec<u8>>,
) -> Vec<u8> {
    let mut recs: Vec<(u16, Vec<u8>)> = vec![(0x20, cam_rec), (0x01, raw_rec)];
    if let Some(v) = vis_rec {
        recs.push((0x0E, v));
    }
    let idx_off = 64usize;
    let idx_cnt = recs.len();
    let mut data_off = idx_off + idx_cnt * 32;
    let mut buf = vec![0u8; data_off];
    buf[0..4].copy_from_slice(b"FFF\0");
    let wr_u16 = |b: &mut [u8], v: u16| {
        b.copy_from_slice(&if fff_be { v.to_be_bytes() } else { v.to_le_bytes() });
    };
    let wr_u32 = |b: &mut [u8], v: u32| {
        b.copy_from_slice(&if fff_be { v.to_be_bytes() } else { v.to_le_bytes() });
    };
    wr_u32(&mut buf[24..28], idx_off as u32);
    wr_u32(&mut buf[28..32], idx_cnt as u32);
    for (i, (rtype, rec)) in recs.into_iter().enumerate() {
        let e = idx_off + i * 32;
        wr_u16(&mut buf[e..e + 2], rtype);
        wr_u32(&mut buf[e + 12..e + 16], data_off as u32);
        wr_u32(&mut buf[e + 16..e + 20], rec.len() as u32);
        buf.extend_from_slice(&rec);
        data_off += rec.len();
    }
    buf
}

fn build_cam_info(len: usize, big_endian: bool) -> Vec<u8> {
    let mut rec = vec![0u8; len.max(100)];
    rec[0..2].copy_from_slice(if big_endian { &[0x00, 0x02] } else { &[0x02, 0x00] });
    let wr_f32 = |b: &mut [u8], v: f32| {
        b.copy_from_slice(&if big_endian { v.to_be_bytes() } else { v.to_le_bytes() });
    };
    let wr_i32 = |b: &mut [u8], v: i32| {
        b.copy_from_slice(&if big_endian { v.to_be_bytes() } else { v.to_le_bytes() });
    };
    wr_f32(&mut rec[32..36], 0.95);
    wr_f32(&mut rec[36..40], 0.5);
    wr_f32(&mut rec[40..44], 293.15);
    wr_f32(&mut rec[44..48], 293.15);
    wr_f32(&mut rec[88..92], 14000.0);
    wr_f32(&mut rec[92..96], 1400.0);
    wr_f32(&mut rec[96..100], 1.0);
    if len >= 244 {
        rec[212..220].copy_from_slice(b"FLIR E8\0");
    }
    if len >= 784 {
        wr_i32(&mut rec[776..780], -500);
        wr_f32(&mut rec[780..784], 0.012);
    }
    rec
}

fn build_raw_dat(w: u16, h: u16, raw_val: u16, big_endian: bool) -> Vec<u8> {
    let mut rec = vec![0u8; 32 + (w as usize * h as usize * 2)];
    rec[0..2].copy_from_slice(if big_endian { &[0x00, 0x02] } else { &[0x02, 0x00] });
    rec[2..4].copy_from_slice(&if big_endian { w.to_be_bytes() } else { w.to_le_bytes() });
    rec[4..6].copy_from_slice(&if big_endian { h.to_be_bytes() } else { h.to_le_bytes() });
    let px_bytes = if big_endian {
        raw_val.to_be_bytes()
    } else {
        raw_val.to_le_bytes()
    };
    for chunk in rec[32..].as_chunks_mut::<2>().0 {
        chunk.copy_from_slice(&px_bytes);
    }
    rec
}

#[test]
fn decodes_ff_fill_standalone_fff_and_secondary_mpf_jpeg() {
    let f24_bytes = std::fs::read(raw_path("FLIR0024.jpg")).unwrap();
    let base = decode_flir_rjpeg_bytes(&f24_bytes, "FLIR0024.jpg".into(), None).unwrap();

    // 1. JPEG with extra 0xFF fill byte before the first marker
    let mut padded = vec![0xFF, 0xD8, 0xFF, 0xFF];
    padded.extend_from_slice(&f24_bytes[3..]);
    let pad_frame = decode_flir_rjpeg_bytes(&padded, "padded.jpg".into(), None).unwrap();
    assert_eq!(pad_frame.thermal_width, base.thermal_width);
    assert_eq!(pad_frame.temp_c, base.temp_c);

    // 2. Standalone .fff buffer without JPEG wrapper
    let fff = extract_fff_from_rjpeg(&f24_bytes);
    let fff_frame = decode_flir_rjpeg_bytes(&fff, "standalone.fff".into(), None).unwrap();
    assert_eq!(fff_frame.thermal_width, base.thermal_width);
    assert_eq!(fff_frame.temp_c, base.temp_c);

    // 3. Secondary / MPF JPEG: plain JPEG followed by FLIR0024.jpg
    let mut plain_jpg = Vec::new();
    JpegEncoder::new_with_quality(&mut plain_jpg, 80)
        .encode_image(&RgbImage::new(32, 32))
        .unwrap();
    let mut mpf = plain_jpg.clone();
    mpf.extend_from_slice(&f24_bytes);
    let mpf_frame = decode_flir_rjpeg_bytes(&mpf, "mpf.jpg".into(), None).unwrap();
    assert_eq!(mpf_frame.thermal_width, base.thermal_width);
    assert_eq!(mpf_frame.temp_c, base.temp_c);
}

#[test]
fn decodes_synthetic_dat_short_camerainfo_visual_formats_and_thermal_only() {
    // Little-endian DAT + short 120-byte CameraInfo + missing 0x0E (thermal-only)
    let fff_le = build_synthetic_fff(
        false,
        build_cam_info(120, false),
        build_raw_dat(16, 12, 18000, false),
        None,
    );
    let frame_le = decode_flir_rjpeg_bytes(&fff_le, "le.fff".into(), None).unwrap();
    assert_eq!((frame_le.thermal_width, frame_le.thermal_height), (16, 12));
    assert_eq!(frame_le.pip.real2ir, 1.0);
    assert_eq!(frame_le.visual_rgb.dimensions(), (64, 48));
    assert!(frame_le.temp_c.iter().all(|t| t.is_finite()));

    // Big-endian FFF + 784-byte BE CameraInfo + BE DAT + PNG 0x0E visual
    let mut png_buf = Vec::new();
    let vis_img = RgbImage::from_pixel(32, 24, Rgb([100, 150, 200]));
    PngEncoder::new(&mut png_buf)
        .write_image(vis_img.as_raw(), 32, 24, ColorType::Rgb8.into())
        .unwrap();
    let mut vis_png_rec = vec![0u8; 32 + png_buf.len()];
    vis_png_rec[0..2].copy_from_slice(&[0x00, 0x02]);
    vis_png_rec[2..4].copy_from_slice(&32u16.to_be_bytes());
    vis_png_rec[4..6].copy_from_slice(&24u16.to_be_bytes());
    vis_png_rec[32..].copy_from_slice(&png_buf);

    let fff_be = build_synthetic_fff(
        true,
        build_cam_info(784, true),
        build_raw_dat(16, 12, 18000, true),
        Some(vis_png_rec),
    );
    let frame_be = decode_flir_rjpeg_bytes(&fff_be, "be.fff".into(), None).unwrap();
    assert_eq!(frame_be.calibration.camera_model, "FLIR E8");
    assert_eq!(frame_be.visual_rgb.dimensions(), (32, 24));
    assert_eq!(frame_be.visual_rgb.get_pixel(0, 0).0, [100, 150, 200]);

    // Raw YCbCr 4:2:2 0x0E visual record
    let (yw, yh) = (8u16, 4u16);
    let mut vis_yuyv_rec = vec![0u8; 32 + (yw as usize * yh as usize * 2)];
    vis_yuyv_rec[0..2].copy_from_slice(&[0x03, 0x00]);
    vis_yuyv_rec[2..4].copy_from_slice(&yw.to_le_bytes());
    vis_yuyv_rec[4..6].copy_from_slice(&yh.to_le_bytes());
    for px in vis_yuyv_rec[32..].as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[128, 128, 128, 128]);
    }
    let fff_yuyv = build_synthetic_fff(
        true,
        build_cam_info(784, false),
        build_raw_dat(8, 4, 18000, false),
        Some(vis_yuyv_rec),
    );
    let frame_yuyv = decode_flir_rjpeg_bytes(&fff_yuyv, "yuyv.fff".into(), None).unwrap();
    assert_eq!(frame_yuyv.visual_rgb.dimensions(), (8, 4));
    assert_eq!(frame_yuyv.visual_rgb.get_pixel(0, 0).0, [128, 128, 128]);
}

#[test]
fn plain_jpeg_produces_actionable_invalid_fff_error() {
    // 1. Plain JPEG without Exif
    let mut plain = Vec::new();
    JpegEncoder::new_with_quality(&mut plain, 80)
        .encode_image(&RgbImage::new(32, 32))
        .unwrap();
    let err = decode_flir_rjpeg_bytes(&plain, "plain.jpg".into(), None).unwrap_err();
    assert!(matches!(err, CoreError::InvalidFff(_)));
    let msg = err.to_string();
    assert!(msg.contains("no FLIR radiometric data"), "msg={msg}");

    // 2. Plain JPEG with Exif Make/Model ("FLIR" / "FLIR C5")
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes()); // 2 IFD0 entries
    // Entry 1: Make (0x010F), ASCII (2), len 5, offset 38
    tiff.extend_from_slice(&0x010Fu16.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&5u32.to_le_bytes());
    tiff.extend_from_slice(&38u32.to_le_bytes());
    // Entry 2: Model (0x0110), ASCII (2), len 8, offset 44
    tiff.extend_from_slice(&0x0110u16.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&44u32.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
    tiff.extend_from_slice(b"FLIR\0\0");
    tiff.extend_from_slice(b"FLIR C5\0");

    let mut exif_payload = b"Exif\0\0".to_vec();
    exif_payload.extend_from_slice(&tiff);
    let seg_len = (exif_payload.len() + 2) as u16;

    let mut with_exif = vec![0xFF, 0xD8, 0xFF, 0xE1];
    with_exif.extend_from_slice(&seg_len.to_be_bytes());
    with_exif.extend_from_slice(&exif_payload);
    with_exif.extend_from_slice(&plain[2..]);

    let err2 = decode_flir_rjpeg_bytes(&with_exif, "resaved.jpg".into(), None).unwrap_err();
    let msg2 = err2.to_string();
    assert!(msg2.contains("FLIR C5"), "msg2={msg2}");
    assert!(msg2.contains("re-saved"), "msg2={msg2}");
}

#[test]
fn non_c5_resolutions_align_score_live_and_render_scale() {
    assert_eq!(recommended_render_scale(160, 120), 4);
    assert_eq!(recommended_render_scale(320, 240), 2);
    assert_eq!(recommended_render_scale(640, 480), 1);

    let f24 = FlirRjpegSource::new(raw_path("FLIR0024.jpg")).capture().unwrap();
    let f25 = FlirRjpegSource::new(raw_path("FLIR0025.jpg")).capture().unwrap();

    let upscale_frame = |src: &ThermalFrame| -> ThermalFrame {
        let mut temp_c = vec![0.0f32; 320 * 240];
        for y in 0..240 {
            for x in 0..320 {
                temp_c[y * 320 + x] = src.temp_c[(y / 2) * 160 + (x / 2)];
            }
        }
        let vis = image::imageops::resize(
            &src.visual_rgb,
            1280,
            960,
            image::imageops::FilterType::Triangle,
        );
        ThermalFrame {
            source_name: src.source_name.clone(),
            timestamp: src.timestamp.clone(),
            thermal_width: 320,
            thermal_height: 240,
            temp_c,
            visual_rgb: vis,
            calibration: CameraCalibration {
                camera_model: "FLIR E8".into(),
                ..src.calibration.clone()
            },
            pip: PipInfo {
                real2ir: src.pip.real2ir,
                offset_x: src.pip.offset_x * 2,
                offset_y: src.pip.offset_y * 2,
                ..src.pip.clone()
            },
        }
    };

    let g_hi = upscale_frame(&f24);
    let u_hi = upscale_frame(&f25);
    let profile = BoardProfile::default();

    let aligned = align_to_golden(&g_hi, &u_hi, &profile, Some(AlignmentMode::Handheld))
        .expect("align 320x240 / 1280x960");
    assert!(aligned.quality.passed, "quality={:?}", aligned.quality);
    assert!((0.9..=1.1).contains(&aligned.quality.scale_factor));

    // 1280x720 live frame against 1280x960 golden
    let live_img = image::imageops::resize(
        &f25.extract_thermal_fov_rgb(profile.parallax_offset, 1280, 720),
        1280,
        720,
        image::imageops::FilterType::Triangle,
    );
    let mut jpeg_buf = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg_buf, 85)
        .encode_image(&live_img)
        .unwrap();
    let live = score_live_frame(&g_hi, &jpeg_buf, &profile, AlignmentMode::Handheld)
        .expect("score 1280x720 live");
    assert!(live.quality.inliers >= 12, "live={:?}", live.quality);
}

#[test]
fn html_report_escapes_untrusted_strings() {
    let f24 = FlirRjpegSource::new(raw_path("FLIR0024.jpg")).capture().unwrap();
    let profile = BoardProfile {
        id: "board-<script>alert(\"xss\")</script>".into(),
        ..Default::default()
    };

    let aligned = align_to_golden(&f24, &f24, &profile, Some(AlignmentMode::Handheld)).unwrap();
    let report = analyze_aligned_board(
        &f24,
        "uut-<script>alert(1)</script>.jpg",
        &aligned.aligned_uut_temp_c,
        aligned.quality,
        BoardSide::Front,
        &profile,
    );

    let out_dir = std::env::temp_dir().join(format!("cb_xss_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out_dir);
    write_comparison_report_html(
        &out_dir,
        &f24,
        &aligned.aligned_uut_temp_c,
        &aligned.aligned_uut_fov_rgb,
        &report,
        &profile,
    )
    .expect("write html report");

    let html = std::fs::read_to_string(out_dir.join("report.html")).unwrap();
    assert!(!html.contains("<script>"), "unescaped script tag in HTML");
    assert!(html.contains("&lt;script&gt;alert(&quot;xss&quot;)&lt;/script&gt;"));
    assert!(html.contains("uut-&lt;script&gt;alert(1)&lt;/script&gt;.jpg"));
    let _ = std::fs::remove_dir_all(&out_dir);
}

#[test]
fn rejects_oversized_png_bomb_and_invalid_profiles() {
    // Minimal 16-bit PNG IHDR claiming 10000x10000 (no IDAT needed; rejected on header)
    let mut ihdr_data = Vec::new();
    ihdr_data.extend_from_slice(&10_000u32.to_be_bytes());
    ihdr_data.extend_from_slice(&10_000u32.to_be_bytes());
    ihdr_data.push(16); // bit depth
    ihdr_data.push(0); // grayscale
    ihdr_data.extend_from_slice(&[0, 0, 0]);

    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in b"IHDR".iter().chain(ihdr_data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    crc ^= 0xFFFF_FFFF;

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&(ihdr_data.len() as u32).to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&ihdr_data);
    png.extend_from_slice(&crc.to_be_bytes());

    let mut raw_rec = vec![0u8; 32 + png.len()];
    raw_rec[0..2].copy_from_slice(&[0x02, 0x00]);
    raw_rec[2..4].copy_from_slice(&160u16.to_le_bytes());
    raw_rec[4..6].copy_from_slice(&120u16.to_le_bytes());
    raw_rec[32..].copy_from_slice(&png);

    let fff = build_synthetic_fff(true, build_cam_info(784, false), raw_rec, None);
    let err = decode_flir_rjpeg_bytes(&fff, "bomb.fff".into(), None).unwrap_err();
    assert!(matches!(err, CoreError::PngDecode(_)), "got {err:?}");

    let mut p_nan = BoardProfile::default();
    p_nan.board_roi.w = f32::NAN;
    assert!(matches!(p_nan.validate(), Err(CoreError::InvalidProfile(_))));

    let p_emiss = BoardProfile {
        emissivity_override: Some(2.0),
        ..Default::default()
    };
    assert!(matches!(p_emiss.validate(), Err(CoreError::InvalidProfile(_))));

    let mut p_tol = BoardProfile::default();
    p_tol.thresholds.spatial_tolerance_px = 100;
    assert!(matches!(p_tol.validate(), Err(CoreError::InvalidProfile(_))));
}

#[test]
fn other_side_capture_is_refused_as_poor_match_instead_of_stretched() {
    let profile = BoardProfile::default();
    // Golden back (0026) against front captures, and golden front (0024) against a back capture.
    for (g_name, u_name) in [("FLIR0026.jpg", "FLIR0028.jpg"), ("FLIR0024.jpg", "FLIR0035.jpg"), ("FLIR0034.jpg", "FLIR0033.jpg")] {
        let g = FlirRjpegSource::new(raw_path(g_name)).capture().unwrap();
        let u = FlirRjpegSource::new(raw_path(u_name)).capture().unwrap();
        match align_to_golden(&g, &u, &profile, Some(AlignmentMode::Handheld)) {
            Err(CoreError::AlignmentFailed(m)) => {
                assert!(m.contains(cb_core::align::POOR_MATCH), "{u_name} vs {g_name}: {m}")
            }
            Err(e) => panic!("{u_name} vs {g_name}: unexpected error {e}"),
            Ok(a) => panic!("{u_name} vs {g_name} was accepted: {:?}", a.quality),
        }
    }
    // After the warning the user may proceed: it is compared, flagged as not passed.
    let g = FlirRjpegSource::new(raw_path("FLIR0026.jpg")).capture().unwrap();
    let u = FlirRjpegSource::new(raw_path("FLIR0028.jpg")).capture().unwrap();
    let forced = cb_core::align_to_golden_with(&g, &u, &profile, Some(AlignmentMode::Handheld), true)
        .expect("proceeding with a poor match still compares");
    assert!(!forced.quality.passed);
    assert!(forced.quality.guidance[0].starts_with("Poor match"), "{:?}", forced.quality.guidance);

    // The same side, handheld, a little tilted: still accepted.
    for (g_name, u_name) in [("FLIR0026.jpg", "FLIR0031.jpg"), ("FLIR0030.jpg", "FLIR0035.jpg"), ("FLIR0034.jpg", "FLIR0030.jpg")] {
        let g = FlirRjpegSource::new(raw_path(g_name)).capture().unwrap();
        let u = FlirRjpegSource::new(raw_path(u_name)).capture().unwrap();
        align_to_golden(&g, &u, &profile, Some(AlignmentMode::Handheld))
            .unwrap_or_else(|e| panic!("{u_name} vs {g_name} refused: {e}"));
    }
}
