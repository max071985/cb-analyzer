//! Each side can have its own board area; a board without one for the back uses the front's.

use cb_core::flir::decode_flir_rjpeg_bytes;
use cb_core::{
    AlignmentMode, AnalysisReport, BoardProfile, BoardSide, RectNorm, ThermalFrame, align_to_golden,
    analyze_aligned_board, encode_calibrated_fff_bytes, render_overlay_rgb, score_live_frame,
};
use image::{ImageEncoder, RgbImage};

const W: usize = 160;
const H: usize = 120;
const LEFT: RectNorm = RectNorm { x: 0.05, y: 0.1, w: 0.4, h: 0.8 };
const RIGHT: RectNorm = RectNorm { x: 0.55, y: 0.1, w: 0.4, h: 0.8 };

fn two_areas() -> BoardProfile {
    BoardProfile { board_roi: LEFT, board_roi_back: Some(RIGHT), ..Default::default() }
}

fn xywh(r: &RectNorm) -> [f32; 4] {
    [r.x, r.y, r.w, r.h]
}

fn frame(temps: &[f32]) -> ThermalFrame {
    let bytes = encode_calibrated_fff_bytes(temps, W, H, "FLIR C5").unwrap();
    decode_flir_rjpeg_bytes(&bytes, "frame.fff".into(), None).unwrap()
}

/// A flat board with a hot part in the left half only.
fn hot_on_the_left() -> Vec<f32> {
    let mut t = vec![30.0; W * H];
    for y in 50..60 {
        for x in 30..40 {
            t[y * W + x] = 60.0;
        }
    }
    t
}

fn inspect(side: BoardSide, profile: &BoardProfile) -> AnalysisReport {
    let gold = frame(&vec![30.0; W * H]);
    let uut = frame(&hot_on_the_left());
    let mode = Some(AlignmentMode::Fixed);
    let aligned = align_to_golden(&gold, &uut, &profile.for_side(side), mode).unwrap();
    analyze_aligned_board(&gold, "uut.fff", &aligned.aligned_uut_temp_c, aligned.quality, side, profile)
}

#[test]
fn the_back_uses_the_front_area_until_it_has_its_own() {
    let shared = BoardProfile { board_roi: LEFT, ..Default::default() };
    assert_eq!(xywh(shared.roi(BoardSide::Back)), xywh(&LEFT));
    let p = two_areas();
    assert_eq!(xywh(p.roi(BoardSide::Front)), xywh(&LEFT));
    assert_eq!(xywh(p.roi(BoardSide::Back)), xywh(&RIGHT));
    for side in [BoardSide::Front, BoardSide::Back] {
        let own = p.for_side(side);
        assert_eq!(xywh(own.roi(side)), xywh(p.roi(side)));
        assert_eq!(xywh(&own.board_roi), xywh(p.roi(side)));
    }
}

#[test]
fn boards_are_stored_so_that_older_versions_can_read_them() {
    let old = serde_json::to_value(BoardProfile::default()).unwrap();
    assert!(old.get("board_roi_back").is_none(), "an unset area must not be written");
    let read: BoardProfile = serde_json::from_value(old).unwrap();
    assert!(read.board_roi_back.is_none());

    let new = serde_json::to_value(two_areas()).unwrap();
    assert!(new["board_roi"]["x"].is_number(), "older versions require board_roi");
    let read: BoardProfile = serde_json::from_value(new).unwrap();
    assert_eq!(xywh(read.roi(BoardSide::Back)), xywh(&RIGHT));
}

#[test]
fn a_bad_back_area_is_refused() {
    two_areas().validate().unwrap();
    for bad in [
        RectNorm { w: f32::NAN, ..RIGHT },
        RectNorm { w: 0.9, ..RIGHT },
        RectNorm { x: 0.5, y: 0.5, w: 0.001, h: 0.001 },
    ] {
        let p = BoardProfile { board_roi_back: Some(bad), ..two_areas() };
        assert!(p.validate().is_err(), "{bad:?}");
    }
}

#[test]
fn only_the_area_of_the_inspected_side_is_checked() {
    let front = inspect(BoardSide::Front, &two_areas());
    let back = inspect(BoardSide::Back, &two_areas());
    assert_eq!(front.anomalies.len(), 1);
    assert_eq!(back.anomalies.len(), 0);
    let shared = BoardProfile { board_roi_back: None, ..two_areas() };
    assert_eq!(inspect(BoardSide::Back, &shared).anomalies.len(), 1);
}

#[test]
fn the_report_picture_outlines_the_area_of_its_side() {
    let base = RgbImage::from_pixel(W as u32, H as u32, image::Rgb([0, 0, 0]));
    let outline_left = |side| {
        let img = render_overlay_rgb(&base, &inspect(side, &two_areas()), W, H, &two_areas());
        (0..img.width()).find(|&x| img.get_pixel(x, 100).0 == [60, 220, 120])
    };
    assert_eq!(outline_left(BoardSide::Front), Some(8));
    assert_eq!(outline_left(BoardSide::Back), Some(88));
}

#[test]
fn the_live_outline_follows_the_area_of_its_side() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../raw-data/FLIR0026.jpg");
    let gold = decode_flir_rjpeg_bytes(&std::fs::read(path).unwrap(), "26.jpg".into(), None).unwrap();
    let fov = gold.extract_thermal_fov_rgb((0.0, 0.0), 640, 480);
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
        .write_image(fov.as_raw(), fov.width(), fov.height(), image::ExtendedColorType::Rgb8)
        .unwrap();
    for side in [BoardSide::Front, BoardSide::Back] {
        let profile = two_areas();
        let score =
            score_live_frame(&gold, &jpeg, &profile.for_side(side), AlignmentMode::Handheld).unwrap();
        let top_left = score.board_quad_norm.unwrap()[0];
        let want = profile.roi(side);
        assert!(
            (top_left.0 - want.x).abs() < 0.02 && (top_left.1 - want.y).abs() < 0.02,
            "{side:?}: {top_left:?}"
        );
    }
}
