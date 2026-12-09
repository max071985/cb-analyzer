#![forbid(unsafe_code)]

use cb_core::{
    AlignmentMode, AnalysisReport, BoardProfile, BoardSide, CaptureSource, FlirRjpegSource,
    align_to_golden, analyze_aligned_board, correlate_front_back, escape_html, render_thermal_png,
    write_comparison_report_html,
};
use clap::{Parser, Subcommand, ValueEnum};
use std::path::{Path, PathBuf};
use std::time::Instant;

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
    Compare {
        #[arg(long)]
        golden: PathBuf,
        #[arg(long)]
        uut: PathBuf,
        #[arg(long, value_enum, default_value_t = SideArg::Front)]
        side: SideArg,
        #[arg(long, value_enum, default_value_t = ModeArg::Handheld)]
        mode: ModeArg,
        #[arg(long)]
        profile: Option<PathBuf>,
        #[arg(long, default_value = "reports/compare")]
        out: PathBuf,
    },
    /// Run the full repeatability + fault-diagnosis suite on raw-data/ FLIR C5 samples.
    DemoSuite {
        #[arg(long, default_value = "raw-data")]
        raw_dir: PathBuf,
        #[arg(long, default_value = "reports/demo")]
        out: PathBuf,
    },
}

fn main() {
    if let Err(e) = run() {
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Inspect { file, extract_dir } => cmd_inspect(&file, extract_dir.as_deref()),
        Commands::Compare {
            golden,
            uut,
            side,
            mode,
            profile,
            out,
        } => cmd_compare(&golden, &uut, side.into(), mode.into(), profile.as_deref(), &out),
        Commands::DemoSuite { raw_dir, out } => cmd_demo_suite(&raw_dir, &out),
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
    mode: AlignmentMode,
    profile_path: Option<&Path>,
    out_dir: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut profile = match profile_path {
        Some(p) => BoardProfile::load_json(p)?,
        None => BoardProfile::default(),
    };
    profile.alignment_mode = mode;

    let t0 = Instant::now();
    let golden = FlirRjpegSource::new(golden_path).capture()?;
    let uut = FlirRjpegSource::new(uut_path).capture()?;
    let aligned = align_to_golden(&golden, &uut, &profile, Some(mode))?;
    let report = analyze_aligned_board(
        &golden,
        &uut.source_name,
        &aligned.aligned_uut_temp_c,
        aligned.quality.clone(),
        side,
        &profile,
    );
    write_comparison_report_html(
        out_dir,
        &golden,
        &aligned.aligned_uut_temp_c,
        &aligned.aligned_uut_fov_rgb,
        &report,
        &profile,
    )?;
    let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;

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
    Ok(())
}

struct DemoCase<'a> {
    slug: &'a str,
    title: &'a str,
    kind: &'a str,
    golden: &'a str,
    uut: &'a str,
    side: BoardSide,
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
        },
        DemoCase {
            slug: "repeat_b2_vs_b1",
            title: "Repeatability: Board B2 vs B1 (Steep-Edge Handheld Test)",
            kind: "Sanity (Expect 0 Anomalies)",
            golden: "FLIR0028.jpg",
            uut: "FLIR0029.jpg",
            side: BoardSide::Front,
        },
        DemoCase {
            slug: "repeat_c2_vs_c1",
            title: "Repeatability: Board C2 vs C1 (Same Cold Board)",
            kind: "Sanity (Expect 0 Anomalies)",
            golden: "FLIR0032.jpg",
            uut: "FLIR0033.jpg",
            side: BoardSide::Front,
        },
        DemoCase {
            slug: "board_b_front",
            title: "Fault Diagnosis: Board B Front vs Golden A",
            kind: "Fault (Hot IC Short/Overload)",
            golden: "FLIR0024.jpg",
            uut: "FLIR0028.jpg",
            side: BoardSide::Front,
        },
        DemoCase {
            slug: "board_b_back",
            title: "Fault Diagnosis: Board B Back vs Golden A Back",
            kind: "Fault (Through-Board Heat)",
            golden: "FLIR0026.jpg",
            uut: "FLIR0030.jpg",
            side: BoardSide::Back,
        },
        DemoCase {
            slug: "board_c_front",
            title: "Fault Diagnosis: Board C Front vs Golden A",
            kind: "Fault (Cold/Underpowered Rail)",
            golden: "FLIR0024.jpg",
            uut: "FLIR0032.jpg",
            side: BoardSide::Front,
        },
        DemoCase {
            slug: "board_c_back",
            title: "Fault Diagnosis: Board C Back vs Golden A Back",
            kind: "Fault (Cold Subsystem Back)",
            golden: "FLIR0026.jpg",
            uut: "FLIR0034.jpg",
            side: BoardSide::Back,
        },
    ];

    let total_start = Instant::now();
    let mut reports: Vec<(&str, &str, &str, AnalysisReport, f64)> = Vec::new();

    println!(
        "{:<18} | {:>6} | {:>7} | {:>7} | {:>9} | {:>9} | {:>5}",
        "Case", "Time", "Conf", "Inliers", "RawMedΔT", "PeakEnvΔT", "Anom"
    );
    println!("{}", "-".repeat(78));

    for c in &cases {
        let t0 = Instant::now();
        let g = FlirRjpegSource::new(raw_dir.join(c.golden)).capture()?;
        let u = FlirRjpegSource::new(raw_dir.join(c.uut)).capture()?;
        let aligned = align_to_golden(&g, &u, &profile, Some(AlignmentMode::Handheld))?;
        let rep = analyze_aligned_board(
            &g,
            &u.source_name,
            &aligned.aligned_uut_temp_c,
            aligned.quality.clone(),
            c.side,
            &profile,
        );
        let case_dir = out_dir.join(c.slug);
        write_comparison_report_html(
            &case_dir,
            &g,
            &aligned.aligned_uut_temp_c,
            &aligned.aligned_uut_fov_rgb,
            &rep,
            &profile,
        )?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let peak_env = rep
            .anomalies
            .first()
            .map(|a| a.peak_env_delta_c)
            .unwrap_or(0.0);

        println!(
            "{:<18} | {:>4.0}ms | {:>6.1}% | {:>3}/{:<3} | {:>+7.1}C | {:>+8.1}C | {:>5}",
            c.slug,
            ms,
            rep.alignment.confidence_score,
            rep.alignment.inliers,
            rep.alignment.raw_matches,
            rep.stats.raw_delta_median_c,
            peak_env,
            rep.anomalies.len()
        );
        reports.push((c.slug, c.title, c.kind, rep, ms));
    }

    let total_ms = total_start.elapsed().as_secs_f64() * 1000.0;
    println!("\nTotal suite runtime: {total_ms:.1} ms");

    let fb_b = correlate_front_back(&reports[3].3, &reports[4].3, 0.15);
    let fb_c = correlate_front_back(&reports[5].3, &reports[6].3, 0.15);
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
    for (slug, title, kind, rep, ms) in &reports {
        let peak = rep
            .anomalies
            .first()
            .map(|a| format!("{:+.1}°C ({:?})", a.peak_env_delta_c, a.polarity))
            .unwrap_or_else(|| "None".into());
        rows_html.push_str(&format!(
            "<tr><td><a href=\"{}/report.html\">{}</a></td><td>{}</td><td>{ms:.0} ms</td><td>{:.1}% ({} inliers)</td><td>{:+.1}°C</td><td>{}</td><td>{peak}</td></tr>",
            escape_html(slug),
            escape_html(title),
            escape_html(kind),
            rep.alignment.confidence_score,
            rep.alignment.inliers,
            rep.stats.raw_delta_median_c,
            rep.anomalies.len()
        ));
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
    <thead><tr><th>Case</th><th>Expectation</th><th>Runtime</th><th>Alignment</th><th>Median ΔT</th><th>Anomalies</th><th>Top Finding</th></tr></thead>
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
    Ok(())
}
