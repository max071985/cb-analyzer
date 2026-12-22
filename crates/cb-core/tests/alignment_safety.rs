//! Alignment must not claim more than it knows: these cover manual alignment, the stand-mode
//! fallback, mixed thermal resolutions and the quality measurements.

use cb_core::align::POOR_MATCH;
use cb_core::flir::decode_flir_rjpeg_bytes;
use cb_core::{
    AlignmentMethod, AlignmentMode, AlignmentResult, BoardProfile, BoardSide, CaptureSource,
    CoreError, FlirRjpegSource, ThermalFrame, align_to_golden, align_to_golden_with,
    align_with_manual_points, analyze_aligned_board, encode_calibrated_fff_bytes,
};
use image::{Rgb, RgbImage};
use std::path::PathBuf;

const CORNERS: [(f32, f32); 4] = [(0.2, 0.2), (0.8, 0.2), (0.8, 0.8), (0.2, 0.8)];
const FRONTS: [u32; 6] = [24, 25, 28, 29, 32, 33];
const BACKS: [u32; 6] = [26, 27, 30, 31, 34, 35];

fn sample(n: u32) -> ThermalFrame {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../raw-data/FLIR00{n}.jpg"));
    FlirRjpegSource::new(path).capture().unwrap()
}

fn findings(golden: &ThermalFrame, aligned: &AlignmentResult) -> usize {
    analyze_aligned_board(
        golden,
        "uut.jpg",
        &aligned.aligned_uut_temp_c,
        aligned.quality.clone(),
        BoardSide::Front,
        &BoardProfile::default(),
    )
    .anomalies
    .len()
}

/// Mean absolute difference of two temperature maps over the pixels both have.
fn mean_temp_diff(a: &[f32], b: &[f32]) -> f32 {
    let d: Vec<f32> = a
        .iter()
        .zip(b)
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .map(|(a, b)| (a - b).abs())
        .collect();
    assert!(d.len() > a.len() / 2, "maps barely overlap");
    d.iter().sum::<f32>() / d.len() as f32
}

/// Mean channel difference over the middle of two pictures (the borders may be outside the warp).
fn mean_picture_diff(a: &RgbImage, b: &RgbImage) -> f32 {
    assert_eq!(a.dimensions(), b.dimensions());
    let (w, h) = a.dimensions();
    let (mut sum, mut n) = (0u64, 0u64);
    for y in h / 4..h * 3 / 4 {
        for x in w / 4..w * 3 / 4 {
            for c in 0..3 {
                sum += a.get_pixel(x, y)[c].abs_diff(b.get_pixel(x, y)[c]) as u64;
                n += 1;
            }
        }
    }
    sum as f32 / n as f32
}

/// Where the four reference corners sit on the capture as taken, according to `aligned`.
fn corners_on_capture(
    aligned: &AlignmentResult,
    golden: &ThermalFrame,
    uut: &ThermalFrame,
) -> [(f32, f32); 4] {
    let m = aligned.h_thermal;
    // Inverse up to scale (adjugate): the scale cancels in the projective division.
    let cof = |r: usize, c: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (c1, c2) = ((c + 1) % 3, (c + 2) % 3);
        m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]
    };
    CORNERS.map(|(nx, ny)| {
        let p = [
            nx as f64 * golden.thermal_width as f64,
            ny as f64 * golden.thermal_height as f64,
            1.0,
        ];
        let q: [f64; 3] = std::array::from_fn(|i| (0..3).map(|j| cof(j, i) * p[j]).sum());
        (
            (q[0] / q[2] / uut.thermal_width as f64) as f32,
            (q[1] / q[2] / uut.thermal_height as f64) as f32,
        )
    })
}

fn automatic(golden: &ThermalFrame, uut: &ThermalFrame) -> AlignmentResult {
    let profile = BoardProfile::default();
    align_to_golden(golden, uut, &profile, Some(AlignmentMode::Handheld)).unwrap()
}

fn manual(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    uut_pts: [(f32, f32); 4],
    gold_pts: [(f32, f32); 4],
) -> Result<AlignmentResult, CoreError> {
    align_with_manual_points(golden, uut, &BoardProfile::default(), uut_pts, gold_pts)
}

#[test]
fn manual_points_on_the_capture_as_taken_reproduce_the_automatic_alignment() {
    for (g, u) in [(24, 33), (24, 25)] {
        let (golden, uut) = (sample(g), sample(u));
        let auto = automatic(&golden, &uut);
        let by_hand =
            manual(&golden, &uut, corners_on_capture(&auto, &golden, &uut), CORNERS).unwrap();

        assert!(by_hand.quality.passed);
        assert_eq!(by_hand.quality.method, AlignmentMethod::Manual);
        let diff = mean_temp_diff(&auto.aligned_uut_temp_c, &by_hand.aligned_uut_temp_c);
        assert!(diff < 0.1, "{u} on {g}: maps differ by {diff} C");
        assert_eq!(findings(&golden, &by_hand), findings(&golden, &auto), "{u} on {g}");
        assert!(
            by_hand.quality.confidence_score < auto.quality.confidence_score,
            "unmeasured manual alignment claims {}% against a measured {}%",
            by_hand.quality.confidence_score,
            auto.quality.confidence_score
        );
    }
}

/// Why the points must come from the unaligned picture: on an aligned one the same board places
/// have the same coordinates as on the reference, which undoes the alignment.
#[test]
fn manual_points_taken_from_an_aligned_picture_would_not_align() {
    let (golden, uut) = (sample(24), sample(33));
    let auto = automatic(&golden, &uut);
    let wrong = manual(&golden, &uut, CORNERS, CORNERS).unwrap();
    let diff = mean_temp_diff(&auto.aligned_uut_temp_c, &wrong.aligned_uut_temp_c);
    assert!(diff > 0.2, "maps differ by only {diff} C");
}

#[test]
fn manual_corners_that_mirror_cross_or_crush_the_capture_are_refused() {
    let (golden, uut) = (sample(24), sample(25));
    let [tl, tr, br, bl] = CORNERS;
    for (name, pts) in [
        ("mirrored", [tr, tl, bl, br]),
        ("crossed", [tl, tr, bl, br]),
        ("crushed", [tl, tr, (0.3, 0.3), bl]),
        ("collapsed to a sliver", [tl, tr, (0.8, 0.23), (0.2, 0.23)]),
    ] {
        match manual(&golden, &uut, pts, CORNERS) {
            Err(CoreError::AlignmentFailed(m)) => {
                assert!(m.contains("same order on both pictures"), "{name}: {m}")
            }
            Err(e) => panic!("{name}: unexpected error {e}"),
            Ok(a) => panic!("{name} corners were accepted: {:?}", a.quality),
        }
    }
    // An unusual order is fine as long as both pictures use it.
    manual(&golden, &uut, [tl, br, tr, bl], [tl, br, tr, bl]).expect("same odd order");
}

#[test]
fn manual_corners_of_tilted_handheld_shots_are_accepted() {
    for (g, u) in [(26, 31), (30, 35), (34, 30), (24, 33)] {
        let (golden, uut) = (sample(g), sample(u));
        let auto = automatic(&golden, &uut);
        let pts = corners_on_capture(&auto, &golden, &uut);
        let by_hand = manual(&golden, &uut, pts, CORNERS)
            .unwrap_or_else(|e| panic!("{u} on {g}: {e}"));
        assert!(by_hand.quality.passed);
    }
}

#[test]
fn scale_of_a_tilted_shot_is_measured_at_the_picture_centre() {
    let aligned = automatic(&sample(26), &sample(31));
    let q = &aligned.quality;
    assert!((0.9..1.05).contains(&q.scale_factor), "scale {}", q.scale_factor);
    assert!(q.passed, "{:?}", q.guidance);
}

fn stand(golden: &ThermalFrame, uut: &ThermalFrame) -> Result<AlignmentResult, CoreError> {
    let profile = BoardProfile::default();
    align_to_golden(golden, uut, &profile, Some(AlignmentMode::Fixed))
}

#[test]
fn stand_mode_never_passes_the_other_side_of_the_board() {
    let fronts = FRONTS.map(|n| (n, sample(n)));
    let backs = BACKS.map(|n| (n, sample(n)));
    let mut wrong = Vec::new();
    for (f, front) in &fronts {
        for (b, back) in &backs {
            // alternate which of the two is the reference, to keep the run short
            let (name, golden, uut) = if (f + b) % 2 == 0 {
                ((f, b), front, back)
            } else {
                ((b, f), back, front)
            };
            match stand(golden, uut) {
                Ok(a) if a.quality.passed => wrong.push(name),
                Ok(_) => {}
                Err(CoreError::AlignmentFailed(m)) => assert!(m.starts_with(POOR_MATCH), "{m}"),
                Err(e) => panic!("{name:?}: {e}"),
            }
        }
    }
    assert!(wrong.is_empty(), "passed (reference, capture): {wrong:?}");
}

#[test]
fn stand_mode_reports_a_poor_match_and_compares_it_only_on_request() {
    let (golden, uut) = (sample(24), sample(35));
    let err = stand(&golden, &uut).unwrap_err().to_string();
    assert!(err.contains(POOR_MATCH), "{err}");

    let profile = BoardProfile::default();
    let forced =
        align_to_golden_with(&golden, &uut, &profile, Some(AlignmentMode::Fixed), true).unwrap();
    assert!(!forced.quality.passed);
    assert!(forced.quality.guidance[0].starts_with("Poor match"), "{:?}", forced.quality);
}

fn blank_photo(mut frame: ThermalFrame) -> ThermalFrame {
    let (w, h) = frame.visual_rgb.dimensions();
    frame.visual_rgb = RgbImage::from_pixel(w, h, Rgb([90, 90, 90]));
    frame
}

#[test]
fn stand_mode_does_not_pass_photos_it_cannot_match() {
    let golden = sample(24);
    let uut = blank_photo(sample(25));
    assert!(uut.has_visible_photo());
    let q = stand(&golden, &uut).expect("still offered for manual alignment").quality;
    assert_eq!(q.method, AlignmentMethod::ThermalOnly);
    assert!(!q.passed, "{q:?}");
    assert!(q.confidence_score < 45.0, "{}", q.confidence_score);
    assert!(q.guidance[0].contains("photos did not match"), "{:?}", q.guidance);
    assert!(!q.guidance.iter().any(|g| g.contains("alignment applied")), "{:?}", q.guidance);
}

#[test]
fn stand_mode_still_passes_a_capture_without_a_photo() {
    let golden = sample(24);
    let bytes = encode_calibrated_fff_bytes(&golden.temp_c, 160, 120, "FLIR C5").unwrap();
    let uut = decode_flir_rjpeg_bytes(&bytes, "uut.fff".into(), None).unwrap();
    assert!(!uut.has_visible_photo());
    let aligned = stand(&golden, &uut).unwrap();
    assert!(aligned.quality.passed, "{:?}", aligned.quality);
    assert_eq!(findings(&golden, &aligned), 0);
}

/// Warm components, wide enough for the polish to follow them, on a flat board, moved `shift_x` pixels to the right.
fn synthetic(shift_x: f32) -> ThermalFrame {
    let comps = [(40.0, 35.0, 14.0), (60.0, 50.0, 18.0), (85.0, 40.0, 12.0), (50.0, 75.0, 15.0)];
    let temps: Vec<f32> = (0..160 * 120)
        .map(|i| {
            let (x, y) = ((i % 160) as f32 - shift_x, (i / 160) as f32);
            comps.iter().fold(28.0f32, |t, &(cx, cy, amp): &(f32, f32, f32)| {
                t + amp * (-((x - cx).powi(2) + (y - cy).powi(2)) / 200.0).exp()
            })
        })
        .collect();
    let bytes = encode_calibrated_fff_bytes(&temps, 160, 120, "FLIR C5 (UVC Calibrated)").unwrap();
    decode_flir_rjpeg_bytes(&bytes, "synthetic.fff".into(), None).unwrap()
}

#[test]
fn stand_mode_does_not_pass_a_polish_on_the_edge_of_its_window() {
    // The reference's picture is blanked so that nothing can be matched by sight: the synthesized
    // pictures of temperature-only files would otherwise lock on features.
    let golden = blank_photo(synthetic(0.0));
    // Only the window edge is detected: a larger shift can also settle on a false best inside it.
    let q = stand(&golden, &synthetic(14.0)).unwrap().quality;
    assert_eq!(q.method, AlignmentMethod::ThermalOnly);
    assert_eq!(q.thermal_polish_px.0.abs(), 12, "{q:?}");
    assert!(!q.passed, "{q:?}");
    assert!(q.guidance[0].contains("did not settle"), "{:?}", q.guidance);

    let near = stand(&golden, &synthetic(8.0)).unwrap().quality;
    assert!(near.passed && near.thermal_polish_px == (-8, 0), "{near:?}");
}

fn double_resolution(src: &ThermalFrame) -> ThermalFrame {
    let mut out = src.clone();
    out.thermal_width = 320;
    out.thermal_height = 240;
    out.temp_c = (0..320 * 240)
        .map(|i| src.temp_c[(i / 320 / 2) * 160 + (i % 320) / 2])
        .collect();
    out
}

fn assert_same_board(name: &str, reference: &ThermalFrame, aligned: &AlignmentResult) {
    assert!(aligned.quality.passed, "{name}: {:?}", aligned.quality);
    assert_eq!(findings(reference, aligned), 0, "{name}");
    let diff = mean_picture_diff(&aligned.aligned_uut_fov_rgb, &aligned.golden_fov_rgb);
    assert!(diff < 6.0, "{name}: warped picture differs by {diff}");
}

#[test]
fn a_capture_of_another_resolution_aligns_automatically() {
    let golden = sample(24);
    let copy = double_resolution(&golden);
    assert_same_board("finer capture", &golden, &automatic(&golden, &copy));
    assert_same_board("finer reference", &copy, &automatic(&copy, &golden));
}

#[test]
fn a_capture_of_another_resolution_aligns_by_hand() {
    let golden = sample(24);
    let copy = double_resolution(&golden);
    let finer = manual(&golden, &copy, CORNERS, CORNERS).unwrap();
    assert_same_board("finer capture", &golden, &finer);
    let coarser = manual(&copy, &golden, CORNERS, CORNERS).unwrap();
    assert_same_board("finer reference", &copy, &coarser);
}

#[test]
fn a_double_resolution_capture_keeps_its_picture_size_without_a_lock() {
    // A blank reference photo forces the temperature-only path while the capture keeps its own.
    let golden = blank_photo(sample(24));
    let copy = double_resolution(&sample(24));
    let aligned = stand(&golden, &copy).unwrap();
    assert_eq!(aligned.quality.method, AlignmentMethod::ThermalOnly);
    assert_eq!(findings(&golden, &aligned), 0);
    let (w, h) = aligned.aligned_uut_fov_rgb.dimensions();
    let own = copy.extract_thermal_fov_rgb(BoardProfile::default().parallax_offset, w, h);
    let diff = mean_picture_diff(&aligned.aligned_uut_fov_rgb, &own);
    assert!(diff < 6.0, "warped picture differs by {diff}");
}

#[test]
fn shift_guidance_names_opposite_directions_for_camera_and_board() {
    let golden = sample(24);
    for (move_x, move_y, expected) in [
        (170i64, 0i64, "Shift camera right (or board left)"),
        (-170, 0, "Shift camera left (or board right)"),
        (0, 140, "Shift camera down (or board up)"),
        (0, -140, "Shift camera up (or board down)"),
    ] {
        // The same capture with its photo content moved across the picture.
        let mut uut = golden.clone();
        let (w, h) = golden.visual_rgb.dimensions();
        uut.visual_rgb = RgbImage::from_fn(w, h, |x, y| {
            let (sx, sy) = (x as i64 - move_x, y as i64 - move_y);
            if (0..w as i64).contains(&sx) && (0..h as i64).contains(&sy) {
                *golden.visual_rgb.get_pixel(sx as u32, sy as u32)
            } else {
                Rgb([0, 0, 0])
            }
        });
        let q = automatic(&golden, &uut).quality;
        assert!(q.guidance.iter().any(|g| g == expected), "expected {expected}: {q:?}");
    }
}
