#![forbid(unsafe_code)]

use cb_core::flir::{decode_flir_rjpeg_bytes, read_capture_file};
use cb_core::{
    AlignmentMode, AlignmentResult, AnalysisContext, AnalysisNotice, AnalysisReport, BoardProfile,
    BoardSide, CalibratedScale, CaptureSource, FlirRjpegSource, ThermalFrame, Verdict,
    align_to_golden, analyze_aligned_board_with, correlate_front_back, effective_mode, escape_html,
    is_calibrated_video, read_calibrated_scale, render_thermal_png, write_comparison_report_html,
};
use clap::{Parser, Subcommand, ValueEnum};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

/// The comparison ran, but its result cannot be relied on.
const EXIT_NO_RELIABLE_RESULT: u8 = 2;
const EXIT_ERROR: u8 = 1;

/// The files `write_comparison_report_html` generates; `report.html` first, as the one people open.
const REPORT_FILES: [&str; 6] = [
    "report.html",
    "report.json",
    "golden_thermal.png",
    "uut_thermal.png",
    "delta_map.png",
    "overlay_rgb.png",
];

#[derive(Parser)]
#[command(name = "cb-cli", about = "Pure-Rust FLIR C5 PCB thermal analyzer")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, ValueEnum)]
enum SideArg {
    Front,
    Back,
}

impl From<SideArg> for BoardSide {
    fn from(s: SideArg) -> Self {
        match s {
            SideArg::Front => BoardSide::Front,
            SideArg::Back => BoardSide::Back,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    Fixed,
    Handheld,
}

impl From<ModeArg> for AlignmentMode {
    fn from(m: ModeArg) -> Self {
        match m {
            ModeArg::Fixed => AlignmentMode::Fixed,
            ModeArg::Handheld => AlignmentMode::Handheld,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Inspect a single FLIR C5 radiometric JPEG and print calibration + stats.
    Inspect {
        file: PathBuf,
        #[arg(long)]
        extract_dir: Option<PathBuf>,
    },
    /// Compare a UUT capture against a Golden baseline and generate visual/HTML reports.
    #[command(after_help = "\
Exit codes:
  0  The board was compared reliably: no suspects, or suspects to check (read the verdict).
  2  No reliable result: the alignment is weak or too little of the board was checked. \
This is not a pass. The report is still written.
  1  Error: wrong arguments, an unreadable file, or captures that could not be aligned at all.

Once all input files have been opened, the report files of an earlier run are removed from the \
output folder, so a failed run does not leave them behind.")]
    Compare {
        #[arg(long)]
        golden: PathBuf,
        #[arg(long)]
        uut: PathBuf,
        #[arg(long, value_enum, default_value_t = SideArg::Front)]
        side: SideArg,
        /// Alignment mode [default: the profile's mode, or handheld without a profile].
        /// Calibrated video is always aligned in fixed mode.
        #[arg(long, value_enum)]
        mode: Option<ModeArg>,
        #[arg(long)]
        profile: Option<PathBuf>,
        #[arg(long, default_value = "reports/compare")]
        out: PathBuf,
    },
    /// Run the full repeatability + fault-diagnosis suite on raw-data/ FLIR C5 samples.
    #[command(after_help = "\
Each repeatability case must have no findings and a passed alignment; each fault case must have \
at least one finding. Exit code 1 if any case fails.")]
    DemoSuite {
        #[arg(long, default_value = "raw-data")]
        raw_dir: PathBuf,
        #[arg(long, default_value = "reports/demo")]
        out: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            // clap would exit with 2 on a usage error, which here means "no reliable result".
            let _ = e.print();
            return ExitCode::from(if e.use_stderr() { EXIT_ERROR } else { 0 });
        }
    };
    match run(cli) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::from(EXIT_ERROR)
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, Box<dyn std::error::Error>> {
    match cli.command {
        Commands::Inspect { file, extract_dir } => {
            cmd_inspect(&file, extract_dir.as_deref())?;
            Ok(ExitCode::SUCCESS)
        }
        Commands::Compare {
            golden,
            uut,
            side,
            mode,
            profile,
            out,
        } => cmd_compare(
            &golden,
            &uut,
            side.into(),
            mode.map(Into::into),
            profile.as_deref(),
            &out,
        ),
        Commands::DemoSuite { raw_dir, out } => {
            cmd_demo_suite(&raw_dir, &out)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// A capture file as read from disk, before decoding.
struct CaptureFile {
    name: String,
    bytes: Vec<u8>,
}

impl CaptureFile {
    fn read(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let bytes = read_capture_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("capture.jpg")
            .to_string();
        Ok(Self { name, bytes })
    }

    fn decode(
        &self,
        profile: &BoardProfile,
    ) -> Result<(ThermalFrame, Option<CalibratedScale>), Box<dyn std::error::Error>> {
        let frame = decode_flir_rjpeg_bytes(
            &self.bytes,
            self.name.clone(),
            profile.emissivity_override,
        )
        .map_err(|e| format!("{}: {e}", self.name))?;
        Ok((frame, read_calibrated_scale(&self.bytes)))
    }
}

struct Comparison {
    golden: ThermalFrame,
    aligned: AlignmentResult,
    report: AnalysisReport,
    requested: AlignmentMode,
    used: AlignmentMode,
}

fn compare_captures(
    golden_file: &CaptureFile,
    uut_file: &CaptureFile,
    side: BoardSide,
    mode: Option<AlignmentMode>,
    profile: &BoardProfile,
) -> Result<Comparison, Box<dyn std::error::Error>> {
    let (golden, golden_scale) = golden_file.decode(profile)?;
    let (uut, uut_scale) = uut_file.decode(profile)?;
    let requested = mode.unwrap_or(profile.alignment_mode);
    let used = effective_mode(&golden, &uut, requested);
    let aligned = align_to_golden(&golden, &uut, profile, Some(used))?;
    let context = AnalysisContext {
        uut_calibration: Some(uut.calibration.clone()),
        golden_scale,
        uut_scale,
        emissivity_overridden: profile.emissivity_override.is_some() && !is_calibrated_video(&uut),
    };
    let report = analyze_aligned_board_with(
        &golden,
        &uut.source_name,
        &aligned.aligned_uut_temp_c,
        aligned.quality.clone(),
        side,
        profile,
        &context,
    );
    Ok(Comparison {
        golden,
        aligned,
        report,
        requested,
        used,
    })
}

fn remove_old_report(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    for name in REPORT_FILES {
        let path = dir.join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!("cannot remove the old {}: {e}", path.display()).into());
            }
        }
    }
    Ok(())
}

// Same wording as the HTML report.
fn notice_text(notice: &AnalysisNotice) -> String {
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

fn verdict_headline(report: &AnalysisReport) -> String {
    let count = report.anomalies.len();
    let stats = &report.stats;
    let gap = stats.reference_gap_pixels;
    // "No suspects found" alone only when it covers the whole board with trustworthy temperatures.
    let fully_checked = stats.roi_coverage_warning.is_none()
        && (gap == 0 || gap * 100 < gap + stats.total_roi_pixels)
        && report
            .notices
            .iter()
            .all(|n| *n == AnalysisNotice::BoardNotVerified);
    match report.effective_verdict() {
        Verdict::NotChecked => {
            "Not checked. Too little of the board could be compared, so this is not a pass.".into()
        }
        Verdict::Weak => "Alignment is weak. This is not a pass.".into(),
        Verdict::Suspects => format!("{count} suspect{}", if count == 1 { "" } else { "s" }),
        Verdict::Clear if fully_checked => "No suspects found".into(),
        Verdict::Clear => "No suspects found in the checked area".into(),
    }
}

fn print_verdict(report: &AnalysisReport) {
    println!("Verdict    : {}", verdict_headline(report));
    if !report.alignment.passed {
        println!(
            "The alignment did not pass. Findings may be wrong, and no findings proves nothing. Retake the capture with the whole board in frame, or use Align by hand in the app."
        );
        for g in &report.alignment.guidance {
            println!("  - {g}");
        }
    }
    for notice in &report.notices {
        println!("Notice     : {}", notice_text(notice));
    }
    let stats = &report.stats;
    for warning in [&stats.roi_coverage_warning, &stats.global_shift_warning]
        .into_iter()
        .flatten()
    {
        println!("Warning    : {warning}");
    }
}

fn cmd_inspect(file: &Path, extract_dir: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    let t0 = Instant::now();
    let frame = FlirRjpegSource::new(file).capture()?;
    let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let (min_c, max_c, med_c, p95_c) = frame.summary_stats();

    println!("File        : {}", file.display());
    println!("Camera      : {}", frame.calibration.camera_model);
    println!(
        "Timestamp   : {}",
        frame.timestamp.as_deref().unwrap_or("unknown")
    );
    println!(
        "Thermal     : {}x{} (decoded in {:.1} ms)",
        frame.thermal_width, frame.thermal_height, dt_ms
    );
    println!(
        "Visual RGB  : {}x{} (clean HUD-free)",
        frame.visual_rgb.width(),
        frame.visual_rgb.height()
    );
    println!(
        "Calibration : Emiss={:.2}, Dist={:.2}m, ReflT={:.1}C, R1={:.1}, B={:.1}, O={}, R2={:.6}",
        frame.calibration.emissivity,
        frame.calibration.object_distance_m,
        frame.calibration.reflected_temp_k - 273.15,
        frame.calibration.planck_r1,
        frame.calibration.planck_b,
        frame.calibration.planck_o,
        frame.calibration.planck_r2
    );
    println!(
        "PiPInfo     : Real2IR={:.3}, Off=({}, {})",
        frame.pip.real2ir, frame.pip.offset_x, frame.pip.offset_y
    );
    println!(
        "Temp Stats  : min={min_c:.2}C, median={med_c:.2}C, p95={p95_c:.2}C, max={max_c:.2}C"
    );

    if let Some(dir) = extract_dir {
        std::fs::create_dir_all(dir)?;
        frame.visual_rgb.save(dir.join("clean_rgb.png"))?;
        render_thermal_png(
            &frame.temp_c,
            frame.thermal_width,
            frame.thermal_height,
            min_c,
            max_c,
            dir.join("radiometric_thermal.png"),
        )?;
        println!("Extracted PNGs to {}", dir.display());
    }
    Ok(())
}

fn cmd_compare(
    golden_path: &Path,
    uut_path: &Path,
    side: BoardSide,
    mode: Option<AlignmentMode>,
    profile_path: Option<&Path>,
    out_dir: &Path,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if let Some(p) = profile_path {
        std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    }

    let t0 = Instant::now();
    let golden_file = CaptureFile::read(golden_path)?;
    let uut_file = CaptureFile::read(uut_path)?;
    // Only now: a mistyped path costs nothing, while any later failure (invalid profile, damaged
    // file, no alignment) must not leave an earlier report that reads as the result of this run.
    remove_old_report(out_dir)?;
    let profile = match profile_path {
        Some(p) => {
            BoardProfile::load_json(p).map_err(|e| format!("{}: {e}", p.display()))?
        }
        None => BoardProfile::default(),
    };
    let Comparison {
        golden,
        aligned,
        report,
        requested,
        used,
    } = compare_captures(&golden_file, &uut_file, side, mode, &profile)?;
    write_comparison_report_html(
        out_dir,
        &golden,
        &aligned.aligned_uut_temp_c,
        &aligned.aligned_uut_fov_rgb,
        &report,
        &profile,
    )?;
    let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;

    if used != requested {
        println!(
            "Note       : calibrated video has no visible-light photo, so {used:?} mode is used instead of {requested:?}."
        );
    }
    println!(
        "Aligned ({:?}): conf={:.1}%, inliers={}/{}, reproj={:.2}px, scale={:.3}x, polish=({},{})px, passed={} [{:.1} ms]",
        report.alignment.mode,
        report.alignment.confidence_score,
        report.alignment.inliers,
        report.alignment.raw_matches,
        report.alignment.mean_reproj_err_px,
        report.alignment.scale_factor,
        report.alignment.thermal_polish_px.0,
        report.alignment.thermal_polish_px.1,
        report.alignment.passed,
        dt_ms
    );
    println!(
        "Thermal ΔT : raw=[{:+.1}..{:+.1}]C (med {:+.1}C), env=[{:+.1}..{:+.1}]C",
        report.stats.raw_delta_min_c,
        report.stats.raw_delta_max_c,
        report.stats.raw_delta_median_c,
        report.stats.env_delta_min_c,
        report.stats.env_delta_max_c
    );
    print_verdict(&report);
    println!("Anomalies  : {}", report.anomalies.len());
    for a in &report.anomalies {
        println!(
            "  #{} {:?} ({:?}) area={}px UUT={:.1}C Gold={:.1}C EnvΔT={:+.1}C",
            a.id,
            a.polarity,
            a.severity,
            a.area_px,
            a.peak_uut_c,
            a.peak_gold_c,
            a.peak_env_delta_c
        );
    }
    println!("Report     : {}", out_dir.join("report.html").display());
    Ok(match report.effective_verdict() {
        Verdict::Clear | Verdict::Suspects => ExitCode::SUCCESS,
        Verdict::Weak | Verdict::NotChecked => ExitCode::from(EXIT_NO_RELIABLE_RESULT),
    })
}

struct DemoCase<'a> {
    slug: &'a str,
    title: &'a str,
    kind: &'a str,
    golden: &'a str,
    uut: &'a str,
    side: BoardSide,
    expect: Expect,
}

#[derive(Clone, Copy)]
enum Expect {
    /// The same good board twice: nothing found, on an alignment that passed.
    Clear,
    Fault,
}

impl Expect {
    fn met_by(self, report: &AnalysisReport) -> bool {
        match self {
            Expect::Clear => report.effective_verdict() == Verdict::Clear,
            Expect::Fault => !report.anomalies.is_empty(),
        }
    }
}

fn run_demo_case(
    case: &DemoCase,
    raw_dir: &Path,
    out_dir: &Path,
    profile: &BoardProfile,
) -> Result<AnalysisReport, Box<dyn std::error::Error>> {
    let golden_file = CaptureFile::read(&raw_dir.join(case.golden))?;
    let uut_file = CaptureFile::read(&raw_dir.join(case.uut))?;
    let case_dir = out_dir.join(case.slug);
    remove_old_report(&case_dir)?;
    let c = compare_captures(&golden_file, &uut_file, case.side, None, profile)?;
    write_comparison_report_html(
        &case_dir,
        &c.golden,
        &c.aligned.aligned_uut_temp_c,
        &c.aligned.aligned_uut_fov_rgb,
        &c.report,
        profile,
    )?;
    Ok(c.report)
}

fn cmd_demo_suite(raw_dir: &Path, out_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(out_dir)?;
    let profile = BoardProfile::default();

    let cases = [
        DemoCase {
            slug: "repeat_a2_vs_a1",
            title: "Repeatability: Board A2 vs A1 (Same Good Board)",
            kind: "Sanity (Expect 0 Anomalies)",
            golden: "FLIR0024.jpg",
            uut: "FLIR0025.jpg",
            side: BoardSide::Front,
            expect: Expect::Clear,
        },
        DemoCase {
            slug: "repeat_b2_vs_b1",
            title: "Repeatability: Board B2 vs B1 (Steep-Edge Handheld Test)",
            kind: "Sanity (Expect 0 Anomalies)",
            golden: "FLIR0028.jpg",
            uut: "FLIR0029.jpg",
            side: BoardSide::Front,
            expect: Expect::Clear,
        },
        DemoCase {
            slug: "repeat_c2_vs_c1",
            title: "Repeatability: Board C2 vs C1 (Same Cold Board)",
            kind: "Sanity (Expect 0 Anomalies)",
            golden: "FLIR0032.jpg",
            uut: "FLIR0033.jpg",
            side: BoardSide::Front,
            expect: Expect::Clear,
        },
        DemoCase {
            slug: "board_b_front",
            title: "Fault Diagnosis: Board B Front vs Golden A",
            kind: "Fault (Hot IC Short/Overload)",
            golden: "FLIR0024.jpg",
            uut: "FLIR0028.jpg",
            side: BoardSide::Front,
            expect: Expect::Fault,
        },
        DemoCase {
            slug: "board_b_back",
            title: "Fault Diagnosis: Board B Back vs Golden A Back",
            kind: "Fault (Through-Board Heat)",
            golden: "FLIR0026.jpg",
            uut: "FLIR0030.jpg",
            side: BoardSide::Back,
            expect: Expect::Fault,
        },
        DemoCase {
            slug: "board_c_front",
            title: "Fault Diagnosis: Board C Front vs Golden A",
            kind: "Fault (Cold/Underpowered Rail)",
            golden: "FLIR0024.jpg",
            uut: "FLIR0032.jpg",
            side: BoardSide::Front,
            expect: Expect::Fault,
        },
        DemoCase {
            slug: "board_c_back",
            title: "Fault Diagnosis: Board C Back vs Golden A Back",
            kind: "Fault (Cold Subsystem Back)",
            golden: "FLIR0026.jpg",
            uut: "FLIR0034.jpg",
            side: BoardSide::Back,
            expect: Expect::Fault,
        },
    ];

    let total_start = Instant::now();
    let mut results = Vec::new();

    println!(
        "{:<18} | {:>6} | {:>7} | {:>7} | {:>9} | {:>9} | {:>5} | {:>6}",
        "Case", "Time", "Conf", "Inliers", "RawMedΔT", "PeakEnvΔT", "Anom", "Result"
    );
    println!("{}", "-".repeat(87));

    for c in &cases {
        let t0 = Instant::now();
        // A case that cannot be compared is a failed case, not the end of the suite: stopping
        // here would leave the previous run's index.html in place.
        let result = run_demo_case(c, raw_dir, out_dir, &profile).map_err(|e| e.to_string());
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let passed = result.as_ref().is_ok_and(|rep| c.expect.met_by(rep));
        let status = if passed { "PASS" } else { "FAIL" };
        match &result {
            Ok(rep) => {
                let peak_env = rep
                    .anomalies
                    .first()
                    .map(|a| a.peak_env_delta_c)
                    .unwrap_or(0.0);
                println!(
                    "{:<18} | {:>4.0}ms | {:>6.1}% | {:>3}/{:<3} | {:>+7.1}C | {:>+8.1}C | {:>5} | {status:>6}",
                    c.slug,
                    ms,
                    rep.alignment.confidence_score,
                    rep.alignment.inliers,
                    rep.alignment.raw_matches,
                    rep.stats.raw_delta_median_c,
                    peak_env,
                    rep.anomalies.len()
                );
            }
            Err(e) => println!("{:<18} | {status}: {e}", c.slug),
        }
        results.push((c, result, ms, passed));
    }

    let total_ms = total_start.elapsed().as_secs_f64() * 1000.0;
    println!("\nTotal suite runtime: {total_ms:.1} ms");

    let correlate = |front: usize, back: usize| match (&results[front].1, &results[back].1) {
        (Ok(f), Ok(b)) => correlate_front_back(f, b, 0.15),
        _ => Vec::new(),
    };
    let fb_b = correlate(3, 4);
    let fb_c = correlate(5, 6);
    println!("Through-board matches (Board B): {}", fb_b.len());
    for m in &fb_b {
        println!("  {}", m.summary);
    }
    println!("Through-board matches (Board C): {}", fb_c.len());
    for m in &fb_c {
        println!("  {}", m.summary);
    }

    // Write master index.html
    let mut rows_html = String::new();
    for (case, result, ms, passed) in &results {
        let status = if *passed {
            "<td style=\"color:#4ade80\">PASS</td>"
        } else {
            "<td style=\"color:#f87171\">FAIL</td>"
        };
        match result {
            Ok(rep) => {
                let peak = rep
                    .anomalies
                    .first()
                    .map(|a| format!("{:+.1}°C ({:?})", a.peak_env_delta_c, a.polarity))
                    .unwrap_or_else(|| "None".into());
                rows_html.push_str(&format!(
                    "<tr><td><a href=\"{}/report.html\">{}</a></td><td>{}</td>{status}<td>{ms:.0} ms</td><td>{:.1}% ({} inliers)</td><td>{:+.1}°C</td><td>{}</td><td>{peak}</td></tr>",
                    escape_html(case.slug),
                    escape_html(case.title),
                    escape_html(case.kind),
                    rep.alignment.confidence_score,
                    rep.alignment.inliers,
                    rep.stats.raw_delta_median_c,
                    rep.anomalies.len()
                ));
            }
            Err(e) => rows_html.push_str(&format!(
                "<tr><td>{}</td><td>{}</td>{status}<td colspan=\"5\">{}</td></tr>",
                escape_html(case.title),
                escape_html(case.kind),
                escape_html(e)
            )),
        }
    }

    let fb_notes: Vec<String> = fb_b
        .iter()
        .chain(fb_c.iter())
        .map(|m| format!("<li>{}</li>", escape_html(&m.summary)))
        .collect();

    let index_html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>cb-analyzer Demo Suite</title>
<style>
  body {{ font-family: system-ui, -apple-system, sans-serif; background:#0f172a; color:#e2e8f0; margin:24px; }}
  a {{ color:#38bdf8; text-decoration:none; }} a:hover {{ text-decoration:underline; }}
  table {{ width:100%; border-collapse:collapse; background:#1e293b; border-radius:8px; overflow:hidden; margin-top:16px; }}
  th, td {{ padding:10px 12px; border-bottom:1px solid #334155; text-align:left; font-size:14px; }}
  th {{ background:#0f172a; color:#94a3b8; }}
</style>
</head>
<body>
  <h1>cb-analyzer — Pure-Rust FLIR C5 Evaluation Suite</h1>
  <p>Total CPU runtime for 7 full alignments &amp; HTML/PNG reports: <b>{total_ms:.0} ms</b></p>
  <table>
    <thead><tr><th>Case</th><th>Expectation</th><th>Result</th><th>Runtime</th><th>Alignment</th><th>Median ΔT</th><th>Anomalies</th><th>Top Finding</th></tr></thead>
    <tbody>{rows_html}</tbody>
  </table>
  <h2>Through-Board Front/Back Correlations</h2>
  <ul>{}</ul>
</body>
</html>
"#,
        fb_notes.join("")
    );
    std::fs::write(out_dir.join("index.html"), index_html)?;
    println!("Master dashboard: {}", out_dir.join("index.html").display());

    let failed: Vec<&str> = results
        .iter()
        .filter(|(_, _, _, passed)| !passed)
        .map(|(case, ..)| case.slug)
        .collect();
    if !failed.is_empty() {
        return Err(format!(
            "demo suite failed: {} of {} cases did not meet their expectation ({})",
            failed.len(),
            results.len(),
            failed.join(", ")
        )
        .into());
    }
    Ok(())
}
