//! Runs the built `cb-cli` binary the way a script would.

use cb_core::{
    BoardProfile, BoardSide, BoardZone, RectNorm, UvcCalibrationConfig, build_calibrated_uvc_fff,
    AlignmentMode, encode_calibrated_fff_bytes,
};
use cb_core::flir::decode_flir_rjpeg_bytes;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const REPORT_FILES: [&str; 6] = [
    "report.html",
    "report.json",
    "golden_thermal.png",
    "uut_thermal.png",
    "delta_map.png",
    "overlay_rgb.png",
];

fn sample(n: u32) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../raw-data/FLIR00{n}.jpg"))
}

/// An empty folder of this test's own.
fn workdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cli(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cb-cli"))
        .args(args)
        .output()
        .unwrap()
}

fn compare(golden: &Path, uut: &Path, out: &Path, extra: &[&str]) -> Output {
    let mut args = vec![
        "compare".as_ref(),
        "--golden".as_ref(),
        golden.as_os_str(),
        "--uut".as_ref(),
        uut.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
    ];
    args.extend(extra.iter().map(std::ffi::OsStr::new));
    cli(&args)
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn report(out: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(out.join("report.json")).unwrap()).unwrap()
}

fn save_profile(dir: &Path, profile: &BoardProfile) -> String {
    let path = dir.join("profile.json");
    profile.save_json(&path).unwrap();
    path.to_str().unwrap().to_string()
}

#[test]
fn good_pair_exits_zero() {
    let dir = workdir("good_pair");
    let o = compare(&sample(24), &sample(25), &dir, &[]);
    assert_eq!(o.status.code(), Some(0), "{}", stdout(&o));
    assert!(stdout(&o).contains("Verdict    : No suspects found\n"), "{}", stdout(&o));
    assert_eq!(report(&dir)["verdict"], "clear");
}

#[test]
fn weak_alignment_exits_two_with_guidance_and_a_report() {
    let dir = workdir("weak");
    let o = compare(&sample(24), &sample(28), &dir, &["--mode", "fixed"]);
    let text = stdout(&o);
    assert_eq!(o.status.code(), Some(2), "{text}");
    assert!(text.contains("Alignment is weak. This is not a pass."), "{text}");
    assert!(text.contains("Move closer"), "guidance missing: {text}");
    assert_eq!(report(&dir)["verdict"], "weak");
}

#[test]
fn unchecked_board_exits_two_with_a_report() {
    let dir = workdir("not_checked");
    let mut profile = BoardProfile::default();
    profile.exclusion_zones.push(BoardZone {
        id: "all".into(),
        name: "all".into(),
        side: BoardSide::Front,
        rect: RectNorm {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        },
        component_class: None,
        notes: None,
    });
    let profile = save_profile(&dir, &profile);
    let out = dir.join("out");
    let o = compare(&sample(24), &sample(25), &out, &["--profile", &profile]);
    assert_eq!(o.status.code(), Some(2), "{}", stdout(&o));
    assert!(stdout(&o).contains("Not checked."), "{}", stdout(&o));
    assert_eq!(report(&out)["verdict"], "not_checked");
}

#[test]
fn profile_alignment_mode_applies_unless_mode_is_given() {
    let dir = workdir("profile_mode");
    let profile = BoardProfile {
        alignment_mode: AlignmentMode::Fixed,
        ..BoardProfile::default()
    };
    let profile = save_profile(&dir, &profile);
    let out = dir.join("out");

    let o = compare(&sample(24), &sample(25), &out, &["--profile", &profile]);
    assert!(stdout(&o).contains("Aligned (Fixed)"), "{}", stdout(&o));

    let args = ["--profile", &profile, "--mode", "handheld"];
    let o = compare(&sample(24), &sample(25), &out, &args);
    assert!(stdout(&o).contains("Aligned (Handheld)"), "{}", stdout(&o));

    let o = compare(&sample(24), &sample(25), &out, &[]);
    assert!(stdout(&o).contains("Aligned (Handheld)"), "{}", stdout(&o));
}

/// One soft bump in each half, too smooth for feature matching. `shift` moves the left one right
/// and the right one left, so an alignment shows which half it was fitted to.
fn halves(shift: isize) -> Vec<u8> {
    let t: Vec<f32> = (0..160 * 120)
        .map(|i| {
            let (x, y) = (i % 160, i / 160);
            let cx = if x < 80 { 40 + shift } else { 120 - shift };
            let d2 = ((x - cx).pow(2) + (y - 60).pow(2)) as f32;
            30.0 + 12.0 * (-d2 / 300.0).exp()
        })
        .collect();
    encode_calibrated_fff_bytes(&t, 160, 120, "FLIR C5").unwrap()
}

#[test]
fn each_side_uses_its_own_board_area() {
    let dir = workdir("areas");
    let half = |x| RectNorm { x, y: 0.1, w: 0.4, h: 0.8 };
    let profile = BoardProfile {
        board_roi: half(0.05),
        board_roi_back: Some(half(0.55)),
        ..BoardProfile::default()
    };
    let profile = save_profile(&dir, &profile);
    let (golden, uut) = (dir.join("golden.fff"), dir.join("uut.fff"));
    std::fs::write(&golden, halves(0)).unwrap();
    std::fs::write(&uut, halves(2)).unwrap();
    for (side, shift) in [("front", -2), ("back", 2)] {
        let args = ["--profile", &profile, "--mode", "fixed", "--side", side];
        let o = compare(&golden, &uut, &dir, &args);
        let found = report(&dir)["alignment"]["thermal_polish_px"].clone();
        assert_eq!(found, serde_json::json!([shift, 0]), "{side}: {}", stdout(&o));
    }
}

#[test]
fn profile_emissivity_is_used_for_both_files() {
    let dir = workdir("emissivity");
    let plain = dir.join("plain");
    compare(&sample(24), &sample(25), &plain, &[]);

    let profile = BoardProfile {
        emissivity_override: Some(0.6),
        ..BoardProfile::default()
    };
    let profile = save_profile(&dir, &profile);
    let overridden = dir.join("overridden");
    compare(&sample(24), &sample(25), &overridden, &["--profile", &profile]);

    let (a, b) = (report(&plain), report(&overridden));
    for key in ["gold_median_c", "uut_median_c"] {
        let before = a["stats"][key].as_f64().unwrap();
        let after = b["stats"][key].as_f64().unwrap();
        assert!(after - before > 1.0, "{key}: {before} -> {after}");
    }
}

/// A calibrated-video capture of a shaded board with one patch at the top of the scale.
fn calibrated_capture(path: &Path, white_patch: bool) {
    let frame = image::GrayImage::from_fn(320, 240, |x, y| {
        let patch = white_patch && (140..180).contains(&x) && (100..140).contains(&y);
        image::Luma([if patch { 255 } else { 40 + (x / 4) as u8 }])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    frame.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let capture = build_calibrated_uvc_fff(
        &[png.into_inner()],
        &UvcCalibrationConfig {
            t_min_c: 20.0,
            t_max_c: 80.0,
            mask_flir_c5_hud: false,
            target_width: 160,
            target_height: 120,
        },
    )
    .unwrap();
    std::fs::write(path, capture.fff_bytes).unwrap();
}

#[test]
fn calibrated_video_gets_fixed_mode_and_its_scale_notice() {
    let dir = workdir("calibrated");
    let (golden, uut) = (dir.join("golden.fff"), dir.join("uut.fff"));
    calibrated_capture(&golden, false);
    calibrated_capture(&uut, true);
    let out = dir.join("out");
    let o = compare(&golden, &uut, &out, &[]);
    let text = stdout(&o);
    assert!(
        text.contains("Fixed mode is used instead of Handheld"),
        "{text}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(text.contains("pixels read at the top of the temperature scale (80.0°C)"), "{text}");
}

#[test]
fn failed_run_removes_the_earlier_report_and_nothing_else() {
    let dir = workdir("stale");
    let out = dir.join("out");
    let o = compare(&sample(24), &sample(25), &out, &[]);
    assert_eq!(o.status.code(), Some(0));
    std::fs::write(out.join("notes.txt"), "keep").unwrap();

    // A mistyped path says nothing about the files, so the earlier report stays.
    let o = compare(&sample(24), &dir.join("typo.jpg"), &out, &[]);
    assert_eq!(o.status.code(), Some(1));
    for name in REPORT_FILES {
        assert!(out.join(name).exists(), "{name} removed after a mistyped path");
    }

    let damaged = dir.join("damaged.jpg");
    std::fs::write(&damaged, "not a capture").unwrap();
    let o = compare(&sample(24), &damaged, &out, &[]);
    assert_eq!(o.status.code(), Some(1));
    for name in REPORT_FILES {
        assert!(!out.join(name).exists(), "{name} of the earlier run is still there");
    }
    assert!(out.join("notes.txt").exists());
}

#[test]
fn unusable_profile_does_not_leave_the_earlier_report() {
    let dir = workdir("stale_profile");
    let out = dir.join("out");
    assert_eq!(compare(&sample(24), &sample(25), &out, &[]).status.code(), Some(0));

    let typo = dir.join("typo.json");
    let args = ["--profile", typo.to_str().unwrap()];
    let o = compare(&sample(24), &sample(25), &out, &args);
    assert_eq!(o.status.code(), Some(1));
    assert!(out.join("report.html").exists(), "removed after a mistyped profile path");

    let invalid = dir.join("invalid.json");
    std::fs::write(&invalid, r#"{"version": 1}"#).unwrap();
    let args = ["--profile", invalid.to_str().unwrap()];
    let o = compare(&sample(24), &sample(25), &out, &args);
    assert_eq!(o.status.code(), Some(1));
    for name in REPORT_FILES {
        assert!(!out.join(name).exists(), "{name} of the earlier run is still there");
    }
}

#[test]
fn different_emissivity_settings_are_reported_unless_the_profile_sets_one() {
    let dir = workdir("emissivity_notice");
    // A temperature-only copy of the reference that says it was taken at emissivity 1.0.
    let bytes = std::fs::read(sample(24)).unwrap();
    let frame = decode_flir_rjpeg_bytes(&bytes, "a.jpg".into(), None).unwrap();
    let copy = dir.join("uut.fff");
    let fff = encode_calibrated_fff_bytes(&frame.temp_c, 160, 120, "FLIR C5").unwrap();
    std::fs::write(&copy, fff).unwrap();
    let out = dir.join("out");

    let o = compare(&sample(24), &copy, &out, &["--mode", "fixed"]);
    assert!(stdout(&o).contains("different emissivity settings"), "{}", stdout(&o));

    let profile = BoardProfile {
        emissivity_override: Some(0.9),
        ..BoardProfile::default()
    };
    let profile = save_profile(&dir, &profile);
    let args = ["--mode", "fixed", "--profile", &profile];
    let o = compare(&sample(24), &copy, &out, &args);
    assert!(stdout(&o).contains("Verdict    :"), "{}", stdout(&o));
    assert!(!stdout(&o).contains("different emissivity settings"), "{}", stdout(&o));
}

#[test]
fn usage_error_is_not_mistaken_for_an_unreliable_result() {
    let o = cli(&["compare".as_ref(), "--no-such-option".as_ref()]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(cli(&["compare".as_ref(), "--help".as_ref()]).status.code(), Some(0));
}

#[test]
fn demo_suite_fails_when_a_case_misses_its_expectation() {
    let dir = workdir("demo_fail");
    let raw = dir.join("raw");
    std::fs::create_dir_all(&raw).unwrap();
    for n in 24..=35 {
        std::fs::copy(sample(n), raw.join(format!("FLIR00{n}.jpg"))).unwrap();
    }
    // The "same good board" case now compares against a faulty one.
    std::fs::copy(sample(28), raw.join("FLIR0025.jpg")).unwrap();
    let out = dir.join("out");
    let o = cli(&[
        "demo-suite".as_ref(),
        "--raw-dir".as_ref(),
        raw.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
    ]);
    assert_eq!(o.status.code(), Some(1), "{}", stdout(&o));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("1 of 7 cases") && err.contains("repeat_a2_vs_a1"), "{err}");
    let index = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert_eq!(index.matches(">FAIL<").count(), 1);
    assert_eq!(index.matches(">PASS<").count(), 6);

    // A capture that cannot be read is a failed case too, and index.html is still rewritten.
    std::fs::write(raw.join("FLIR0025.jpg"), "not a capture").unwrap();
    let o = cli(&[
        "demo-suite".as_ref(),
        "--raw-dir".as_ref(),
        raw.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
    ]);
    assert_eq!(o.status.code(), Some(1));
    let index = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert_eq!(index.matches(">FAIL<").count(), 1);
    assert!(!out.join("repeat_a2_vs_a1/report.html").exists());
}
