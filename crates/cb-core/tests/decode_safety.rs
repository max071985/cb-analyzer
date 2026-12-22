//! Untrusted and edge-case input handling of the thermal decoder and the calibrated video encoder.

use cb_core::flir::{ThermalFrame, decode_flir_rjpeg_bytes};
use cb_core::{
    CalibratedScale, CoreError, UVC_CALIBRATED_CAMERA_MODEL, UvcCalibrationConfig,
    UvcCaptureOutput, build_calibrated_uvc_fff, encode_calibrated_fff_bytes,
    read_calibrated_scale,
};
use image::{ImageFormat, Rgb, RgbImage};
use std::io::Cursor;
use std::path::PathBuf;

// Offsets within CameraInfo.
const EMISSIVITY: usize = 32;
const REFLECTED: usize = 40;
const PLANCK_R1: usize = 88;
const PLANCK_R2: usize = 780;

fn cam_info() -> Vec<u8> {
    let mut rec = vec![0u8; 784];
    rec[0] = 0x02;
    for (off, v) in [
        (EMISSIVITY, 0.95f32),
        (36, 0.5),
        (REFLECTED, 293.15),
        (44, 293.15),
        (PLANCK_R1, 14000.0),
        (92, 1400.0),
        (96, 1.0),
        (PLANCK_R2, 0.012),
    ] {
        put_f32(&mut rec, off, v);
    }
    rec[776..780].copy_from_slice(&(-500i32).to_le_bytes());
    rec
}

fn put_f32(buf: &mut [u8], off: usize, v: f32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn raw_record(w: u16, h: u16, data: &[u8]) -> Vec<u8> {
    let mut rec = vec![0u8; 32];
    rec[0] = 0x02;
    rec[2..4].copy_from_slice(&w.to_le_bytes());
    rec[4..6].copy_from_slice(&h.to_le_bytes());
    rec.extend_from_slice(data);
    rec
}

fn samples(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn png16(w: u32, h: u32, value: u16) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Sixteen);
    let mut writer = enc.write_header().unwrap();
    // FLIR stores little-endian samples inside the PNG.
    writer
        .write_image_data(&samples(&vec![value; (w * h) as usize]))
        .unwrap();
    writer.finish().unwrap();
    out
}

fn fff(cam: &[u8], raw: &[u8]) -> Vec<u8> {
    let mut buf = vec![0u8; 128];
    buf[0..4].copy_from_slice(b"FFF\0");
    buf[24..28].copy_from_slice(&64u32.to_le_bytes());
    buf[28..32].copy_from_slice(&2u32.to_le_bytes());
    for (i, (rtype, rec)) in [(0x20u16, cam), (0x01, raw)].into_iter().enumerate() {
        let entry = 64 + i * 32;
        let off = buf.len() as u32;
        buf[entry..entry + 2].copy_from_slice(&rtype.to_le_bytes());
        buf[entry + 12..entry + 16].copy_from_slice(&off.to_le_bytes());
        buf[entry + 16..entry + 20].copy_from_slice(&(rec.len() as u32).to_le_bytes());
        buf.extend_from_slice(rec);
    }
    buf
}

fn flat(cam: &[u8]) -> Vec<u8> {
    fff(cam, &raw_record(4, 4, &samples(&[18000; 16])))
}

fn decode(bytes: &[u8]) -> Result<ThermalFrame, CoreError> {
    decode_flir_rjpeg_bytes(bytes, "t.fff".into(), None)
}

fn error_of(bytes: &[u8]) -> String {
    match decode(bytes) {
        Ok(f) => panic!(
            "accepted: {}x{}, first temperature {}",
            f.thermal_width, f.thermal_height, f.temp_c[0]
        ),
        Err(e) => e.to_string(),
    }
}

fn gray_png(w: u32, h: u32, luma: u8) -> Vec<u8> {
    color_png(w, h, [luma; 3])
}

fn color_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut buf = Vec::new();
    RgbImage::from_pixel(w, h, Rgb(rgb))
        .write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
        .unwrap();
    buf
}

fn capture(t_min_c: f32, t_max_c: f32, luma: u8, tw: usize, th: usize) -> UvcCaptureOutput {
    let cfg = UvcCalibrationConfig {
        t_min_c,
        t_max_c,
        mask_flir_c5_hud: true,
        target_width: tw,
        target_height: th,
    };
    build_calibrated_uvc_fff(&[gray_png(64, 48, luma)], &cfg).unwrap()
}

fn raw_file(name: &str) -> Vec<u8> {
    std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../raw-data")
            .join(name),
    )
    .unwrap()
}

#[test]
fn files_without_usable_temperatures_are_refused() {
    let with_zeros = |zeros: usize| {
        let mut v = [18000u16; 100];
        v[..zeros].fill(0); // raw 0 has no temperature under these constants
        fff(&cam_info(), &raw_record(10, 10, &samples(&v)))
    };
    for zeros in [100, 51] {
        let msg = error_of(&with_zeros(zeros));
        assert!(msg.contains("no usable temperatures"), "{msg}");
    }
    // Calibrated video masks about a fifth of the frame; half is still accepted.
    for zeros in [21, 50] {
        let frame = decode(&with_zeros(zeros)).unwrap();
        assert_eq!(frame.temp_c.iter().filter(|t| t.is_nan()).count(), zeros);
    }
}

#[test]
fn infinite_reflected_temperature_is_refused_and_unset_still_means_20c() {
    let at = |v: f32| {
        let mut cam = cam_info();
        put_f32(&mut cam, REFLECTED, v);
        flat(&cam)
    };
    for v in [f32::INFINITY, f32::NEG_INFINITY] {
        let msg = error_of(&at(v));
        assert!(msg.contains("reflected temperature"), "{msg}");
    }
    let expected = decode(&at(293.15)).unwrap().temp_c;
    assert_eq!(decode(&at(0.0)).unwrap().temp_c, expected);
    assert_eq!(decode(&at(f32::NAN)).unwrap().temp_c, expected);
}

#[test]
fn invalid_file_emissivity_and_planck_r2_are_refused_not_adjusted() {
    for (off, v, word) in [
        (EMISSIVITY, 0.0, "emissivity"),
        (EMISSIVITY, -0.5, "emissivity"),
        (EMISSIVITY, 1.5, "emissivity"),
        (PLANCK_R2, 0.0, "Planck R2"),
        (PLANCK_R2, -1.0, "Planck R2"),
        (PLANCK_R2, f32::NAN, "Planck R2"),
        (PLANCK_R2, f32::INFINITY, "Planck R2"),
    ] {
        let mut cam = cam_info();
        put_f32(&mut cam, off, v);
        let msg = error_of(&flat(&cam));
        assert!(msg.contains(word), "{off}={v}: {msg}");
    }
    let mut cam = cam_info();
    put_f32(&mut cam, EMISSIVITY, 1.000_000_1);
    decode(&flat(&cam)).expect("rounding above 1.0 is fine");
}

#[test]
fn emissivity_override_is_honoured_down_to_the_profile_minimum() {
    let at = |e: f32| {
        decode_flir_rjpeg_bytes(&flat(&cam_info()), "t.fff".into(), Some(e))
            .unwrap()
            .temp_c[0]
    };
    assert!(
        at(0.01) > at(0.05) + 1.0,
        "0.01 -> {}, 0.05 -> {}",
        at(0.01),
        at(0.05)
    );
    assert_eq!(at(0.001), at(0.01));
}

#[test]
fn emissivity_override_applies_to_rjpeg_but_not_calibrated_video() {
    let video = capture(20.0, 85.0, 128, 16, 12).fff_bytes;
    let plain = decode(&video).unwrap();
    let forced = decode_flir_rjpeg_bytes(&video, "v.fff".into(), Some(0.5)).unwrap();
    assert_eq!(plain.temp_c[40], forced.temp_c[40]);

    let jpg = raw_file("FLIR0024.jpg");
    let base = decode(&jpg).unwrap();
    let forced = decode_flir_rjpeg_bytes(&jpg, "f.jpg".into(), Some(0.5)).unwrap();
    assert!(forced.summary_stats().1 > base.summary_stats().1 + 1.0);
}

#[test]
fn locked_scale_is_stored_and_full_white_reads_at_the_maximum() {
    for (min_c, max_c) in [
        (-40.0, -39.5),
        (20.0, 60.0),
        (20.0, 188.0),
        (20.0, 189.0),
        (-40.0, 500.0),
        (450.0, 500.0),
    ] {
        let out = capture(min_c, max_c, 255, 16, 12);
        assert_eq!(
            read_calibrated_scale(&out.fff_bytes),
            Some(CalibratedScale { min_c, max_c })
        );
        let frame = decode(&out.fff_bytes).unwrap();
        let readings: Vec<f32> = frame
            .temp_c
            .iter()
            .copied()
            .filter(|t| t.is_finite())
            .collect();
        assert_eq!(out.clipped_high_px, readings.len());
        for t in readings {
            assert!((t - max_c).abs() < 0.01, "{min_c}..{max_c}: read {t}");
        }
    }
}

#[test]
fn files_without_a_stored_scale_report_none() {
    let plain =
        encode_calibrated_fff_bytes(&[30.0; 12], 4, 3, UVC_CALIBRATED_CAMERA_MODEL).unwrap();
    assert_eq!(read_calibrated_scale(&plain), None);
    for n in 24..=35 {
        assert_eq!(
            read_calibrated_scale(&raw_file(&format!("FLIR00{n}.jpg"))),
            None
        );
    }

    let good = capture(20.0, 60.0, 100, 16, 12).fff_bytes;
    let magic = good.len() - 16;
    assert_eq!(&good[magic..magic + 8], b"CBSCALE1");
    let mut wrong_magic = good.clone();
    wrong_magic[magic] ^= 1;
    assert_eq!(read_calibrated_scale(&wrong_magic), None);
    for (min, max) in [
        (f32::NAN, 60.0),
        (20.0, f32::INFINITY),
        (60.0, 20.0),
        (-100.0, 60.0),
        (20.0, 900.0),
    ] {
        let mut bad = good.clone();
        put_f32(&mut bad, magic + 8, min);
        put_f32(&mut bad, magic + 12, max);
        assert_eq!(read_calibrated_scale(&bad), None, "{min}..{max}");
    }
    assert_eq!(read_calibrated_scale(&good[..good.len() - 1]), None);
}

#[test]
fn temperatures_up_to_500c_survive_the_round_trip() {
    let mut temps: Vec<f32> = (0..=5400).map(|i| -40.0 + i as f32 * 0.1).collect();
    temps.resize(5600, f32::NAN);
    let bytes =
        encode_calibrated_fff_bytes(&temps, 80, 70, UVC_CALIBRATED_CAMERA_MODEL).unwrap();
    let got = decode(&bytes).unwrap().temp_c;
    for (want, got) in temps.iter().zip(got) {
        if want.is_nan() {
            assert!(got.is_nan(), "expected no temperature, got {got}");
        } else {
            assert!((got - want).abs() < 0.1, "wrote {want}, read {got}");
        }
    }
}

#[test]
fn ordinary_scales_keep_the_original_constants() {
    let bytes =
        encode_calibrated_fff_bytes(&[188.0; 4], 2, 2, UVC_CALIBRATED_CAMERA_MODEL).unwrap();
    // header + 2 index entries, raw record (32 + 8 bytes), then CameraInfo
    let cam = 128 + 40;
    assert_eq!(bytes.len(), cam + 784);
    assert_eq!(
        bytes[cam + PLANCK_R1..cam + PLANCK_R1 + 4],
        16528.178f32.to_le_bytes()
    );
    let video = capture(20.0, 85.0, 128, 16, 12).fff_bytes;
    let cam = 64 + 3 * 32 + 32 + 16 * 12 * 2;
    assert_eq!(
        video[cam + PLANCK_R1..cam + PLANCK_R1 + 4],
        16528.178f32.to_le_bytes()
    );
}

#[test]
fn thermal_images_larger_than_a_real_sensor_are_refused() {
    let raw = |w: u16, h: u16| {
        let data = samples(&vec![18000; w as usize * h as usize]);
        fff(&cam_info(), &raw_record(w, h, &data))
    };
    for (w, h) in [(1281, 100), (100, 1281), (1280, 1025), (1025, 1280)] {
        let msg = error_of(&raw(w, h));
        assert!(msg.contains("larger than any supported sensor"), "{msg}");
    }
    for (w, h) in [(1280, 1024), (1024, 1280)] {
        decode(&raw(w, h)).expect("largest sensor, either way round");
    }
    // A PNG record is limited by its own size, even with an empty header.
    let msg = error_of(&fff(
        &cam_info(),
        &raw_record(0, 0, &png16(1281, 100, 18000)),
    ));
    assert!(msg.contains("larger than any supported sensor"), "{msg}");
    assert!(encode_calibrated_fff_bytes(&vec![20.0; 1281], 1281, 1, "x").is_err());
}

#[test]
fn header_and_png_dimensions_must_agree() {
    let with = |w, h| fff(&cam_info(), &raw_record(w, h, &png16(16, 12, 18000)));
    for (w, h) in [(12, 16), (8, 24), (0, 16), (12, 0)] {
        let msg = error_of(&with(w, h));
        assert!(msg.contains("thermal header says"), "{w}x{h}: {msg}");
    }
    for (w, h) in [(16, 12), (0, 0), (16, 0)] {
        let frame = decode(&with(w, h)).unwrap();
        assert_eq!((frame.thermal_width, frame.thermal_height), (16, 12));
    }
}

#[test]
fn a_coloured_frame_anywhere_in_the_burst_is_refused() {
    let gray = gray_png(64, 48, 100);
    let iron = color_png(64, 48, [235, 110, 25]);
    let err = build_calibrated_uvc_fff(
        &[gray.clone(), gray, iron],
        &UvcCalibrationConfig::default(),
    )
    .map(|o| o.frames_averaged)
    .unwrap_err()
    .to_string();
    assert!(err.contains("Palette"), "{err}");
}

#[test]
fn corrupted_captures_never_panic_or_yield_a_bad_scale() {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let seeds = [
        capture(20.0, 300.0, 200, 16, 12).fff_bytes,
        fff(&cam_info(), &raw_record(16, 12, &png16(16, 12, 18000))),
    ];
    for i in 0..4000 {
        let mut data = seeds[i % seeds.len()].clone();
        for _ in 0..1 + next(8) {
            // Favour the header and index, where a bad offset does the most damage.
            let at = match next(3) {
                0 => next(160),
                1 => data.len() - 1 - next(48),
                _ => next(data.len()),
            };
            if next(2) == 0 {
                data[at] = next(256) as u8;
            } else {
                let at = at.min(data.len() - 4);
                let word = [0u32, 1, 16, u32::MAX, 0x7FFF_FFFF, 0x7F80_0000][next(6)];
                data[at..at + 4].copy_from_slice(&word.to_le_bytes());
            }
        }
        if next(8) == 0 {
            data.truncate(next(data.len()));
        }
        let _ = decode(&data);
        if let Some(s) = read_calibrated_scale(&data) {
            assert!(
                s.min_c >= -40.0 && s.max_c <= 500.0 && s.min_c < s.max_c,
                "{s:?}"
            );
        }
    }
}
