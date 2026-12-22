use crate::error::CoreError;
use crate::flir::{ThermalFrame, sample_rgb_bilinear};
use crate::profile::{AlignmentMode, BoardProfile, RectNorm};
use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, ImageReader, Limits, Rgb, RgbImage};
use std::io::Cursor;
use ndarray::Array2;
use pure_sift::{
    DescriptorKind, FeatureMatch, Homography2D, MatchOptions, SiftFeature,
    estimate_homography_ransac, extract_sift_features_with_kind, luma_to_array2,
    match_descriptors_with_options,
};
use serde::{Deserialize, Serialize};

/// How the capture was registered to the reference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlignmentMethod {
    /// Visual feature matching (also the default for reports saved before this field existed).
    #[default]
    Features,
    /// Temperatures only: no visual check that this is the right board or side.
    ThermalOnly,
    /// Four corners placed by the user.
    Manual,
}

/// Quality metrics and live-positioning guidance for an alignment attempt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlignmentQuality {
    pub mode: AlignmentMode,
    pub raw_matches: usize,
    pub inliers: usize,
    pub inlier_ratio: f32,
    pub mean_reproj_err_px: f32,
    pub scale_factor: f32,
    pub rotation_deg: f32,
    pub center_shift_px: f32,
    pub thermal_polish_px: (i32, i32),
    pub confidence_score: f32,
    pub passed: bool,
    pub guidance: Vec<String>,
    #[serde(default)]
    pub method: AlignmentMethod,
}

/// Complete aligned UUT output mapped into Golden thermal & visual coordinates.
#[derive(Debug, Clone)]
pub struct AlignmentResult {
    pub quality: AlignmentQuality,
    /// `H_rgb` mapping UUT `640x480` RGB -> Golden `640x480` RGB.
    pub h_rgb: [[f64; 3]; 3],
    /// `H_thermal` mapping UUT `160x120` thermal -> Golden `160x120` thermal.
    pub h_thermal: [[f64; 3]; 3],
    /// UUT temperatures warped into Golden thermal coordinates (`NaN` outside FOV).
    pub aligned_uut_temp_c: Vec<f32>,
    /// Golden clean RGB cropped/resampled to thermal FOV (`640x480`).
    pub golden_fov_rgb: RgbImage,
    /// UUT clean RGB warped into Golden thermal FOV (`640x480`).
    pub aligned_uut_fov_rgb: RgbImage,
}

/// Aligns `uut` to `golden` using RGB-driven RootSIFT + RANSAC homography and
/// maps the radiometric thermal matrix using the FLIR PiP geometry.
///
/// In `AlignmentMode::Fixed`, if feature matching gives nothing usable, falls back to identity +
/// `±12 px` thermal translation polish ([`AlignmentMethod::ThermalOnly`]). That result passes only
/// when a file has no visible photo (thermal-only `.fff`, calibrated video) and the polish settled
/// inside its search window. When both files have photos, a [`POOR_MATCH`] is returned as an error
/// and any other matching failure gives a result with `passed == false`: the photos were there to
/// confirm the board and side, and did not.
pub fn align_to_golden(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    profile: &BoardProfile,
    mode_override: Option<AlignmentMode>,
) -> Result<AlignmentResult, CoreError> {
    align_to_golden_with(golden, uut, profile, mode_override, false)
}

/// [`align_to_golden`], optionally going ahead with a capture that is a poor match for the
/// reference (see [`POOR_MATCH`]) after the user has been warned and chose to proceed.
pub fn align_to_golden_with(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    profile: &BoardProfile,
    mode_override: Option<AlignmentMode>,
    allow_poor_match: bool,
) -> Result<AlignmentResult, CoreError> {
    let mode = mode_override.unwrap_or(profile.alignment_mode);
    match try_sift_homography(golden, uut, mode, allow_poor_match) {
        Ok((mut quality, h_rgb)) => {
            // Map H_rgb into thermal pixel space via FLIR PiP affine matrices
            let m_t2v_gold = build_t2v_matrix(golden, profile.parallax_offset);
            let m_t2v_uut = build_t2v_matrix(uut, profile.parallax_offset);
            let m_v2t_gold = invert_3x3(&m_t2v_gold).ok_or_else(|| {
                CoreError::AlignmentFailed("degenerate golden PiP transform".into())
            })?;
            let mut h_thermal = mat3_mul(&m_v2t_gold, &mat3_mul(&h_rgb, &m_t2v_uut));

            let (fov_w, fov_h) =
                cap_dimensions(golden.visual_rgb.width(), golden.visual_rgb.height(), 960);
            let golden_fov_rgb = golden.extract_thermal_fov_rgb(profile.parallax_offset, fov_w, fov_h);
            let uut_fov_rgb = uut.extract_thermal_fov_rgb(profile.parallax_offset, fov_w, fov_h);

            // Keep visual RGB warped by pure RGB homography so optical features stay pixel-locked
            let h_fov_rgb = fov_homography(&h_thermal, golden, uut, fov_w, fov_h);
            let aligned_uut_fov_rgb = warp_rgb_backward(&uut_fov_rgb, fov_w, fov_h, &h_fov_rgb)?;

            // Stage 1 thermal warp, followed by Stage 2 robust truncated-L1 thermal translation polish (±3 px)
            let initial_temp = warp_thermal_backward(
                &uut.temp_c,
                uut.thermal_width,
                uut.thermal_height,
                golden.thermal_width,
                golden.thermal_height,
                &h_thermal,
            )?;

            let (polish_dx, polish_dy) = polish_thermal_translation_radius(
                &golden.temp_c,
                &initial_temp,
                golden.thermal_width,
                golden.thermal_height,
                &profile.board_roi,
                3,
            );
            quality.thermal_polish_px = (polish_dx, polish_dy);

            let aligned_uut_temp_c = if polish_dx != 0 || polish_dy != 0 {
                let t_shift = [
                    [1.0, 0.0, polish_dx as f64],
                    [0.0, 1.0, polish_dy as f64],
                    [0.0, 0.0, 1.0],
                ];
                h_thermal = mat3_mul(&t_shift, &h_thermal);
                warp_thermal_backward(
                    &uut.temp_c,
                    uut.thermal_width,
                    uut.thermal_height,
                    golden.thermal_width,
                    golden.thermal_height,
                    &h_thermal,
                )?
            } else {
                initial_temp
            };

            Ok(AlignmentResult {
                quality,
                h_rgb,
                h_thermal,
                aligned_uut_temp_c,
                golden_fov_rgb,
                aligned_uut_fov_rgb,
            })
        }
        Err(failure) => {
            let (err, poor) = match failure {
                MatchFailure::Poor(err) => (err, true),
                MatchFailure::NoLock(err) => (err, false),
            };
            if mode != AlignmentMode::Fixed {
                return Err(err);
            }
            let photos = golden.has_visible_photo() && uut.has_visible_photo();
            if photos && poor {
                return Err(err);
            }
            let mut result = align_fixed_thermal_only(golden, uut, profile)?;
            if photos {
                let quality = &mut result.quality;
                if quality.passed {
                    quality.guidance.clear();
                }
                quality.passed = false;
                quality.confidence_score = UNCONFIRMED_CONFIDENCE;
                quality.guidance.insert(0, "The photos did not match: the board and side could not be confirmed (compared by temperature only)".into());
            }
            Ok(result)
        }
    }
}

/// Confidence of a thermal-only result that did not pass.
const UNCONFIRMED_CONFIDENCE: f32 = 25.0;

/// Search radius of the thermal-only translation polish, in reference thermal pixels.
const FIXED_POLISH_RADIUS: i32 = 12;

/// `h_thermal` re-expressed between the two thermal-FOV pictures, both `fov_w`x`fov_h`. Each side
/// is scaled with its own thermal size, which may differ between capture and reference.
fn fov_homography(
    h_thermal: &[[f64; 3]; 3],
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    fov_w: u32,
    fov_h: u32,
) -> [[f64; 3]; 3] {
    let gx = fov_w as f64 / golden.thermal_width.max(1) as f64;
    let gy = fov_h as f64 / golden.thermal_height.max(1) as f64;
    let ux = uut.thermal_width as f64 / fov_w as f64;
    let uy = uut.thermal_height as f64 / fov_h as f64;
    let s_up = [[gx, 0.0, 0.0], [0.0, gy, 0.0], [0.0, 0.0, 1.0]];
    let s_dn = [[ux, 0.0, 0.0], [0.0, uy, 0.0], [0.0, 0.0, 1.0]];
    mat3_mul(&s_up, &mat3_mul(h_thermal, &s_dn))
}

fn align_fixed_thermal_only(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    profile: &BoardProfile,
) -> Result<AlignmentResult, CoreError> {
    let tsx = golden.thermal_width as f64 / uut.thermal_width.max(1) as f64;
    let tsy = golden.thermal_height as f64 / uut.thermal_height.max(1) as f64;
    let base_h = [[tsx, 0.0, 0.0], [0.0, tsy, 0.0], [0.0, 0.0, 1.0]];

    let initial_temp = warp_thermal_backward(
        &uut.temp_c,
        uut.thermal_width,
        uut.thermal_height,
        golden.thermal_width,
        golden.thermal_height,
        &base_h,
    )?;

    let (dx, dy) = polish_thermal_translation_radius(
        &golden.temp_c,
        &initial_temp,
        golden.thermal_width,
        golden.thermal_height,
        &profile.board_roi,
        FIXED_POLISH_RADIUS as isize,
    );
    // A best shift on the edge of the window means the real one is probably outside it.
    let settled = dx.abs() < FIXED_POLISH_RADIUS && dy.abs() < FIXED_POLISH_RADIUS;

    let t_shift = [[1.0, 0.0, dx as f64], [0.0, 1.0, dy as f64], [0.0, 0.0, 1.0]];
    let h_thermal = mat3_mul(&t_shift, &base_h);
    let aligned_uut_temp_c = if dx != 0 || dy != 0 {
        warp_thermal_backward(
            &uut.temp_c,
            uut.thermal_width,
            uut.thermal_height,
            golden.thermal_width,
            golden.thermal_height,
            &h_thermal,
        )?
    } else {
        initial_temp
    };

    let (fov_w, fov_h) =
        cap_dimensions(golden.visual_rgb.width(), golden.visual_rgb.height(), 960);
    let golden_fov_rgb = golden.extract_thermal_fov_rgb(profile.parallax_offset, fov_w, fov_h);
    let uut_fov_rgb = uut.extract_thermal_fov_rgb(profile.parallax_offset, fov_w, fov_h);

    let h_fov_rgb = fov_homography(&h_thermal, golden, uut, fov_w, fov_h);
    let aligned_uut_fov_rgb = warp_rgb_backward(&uut_fov_rgb, fov_w, fov_h, &h_fov_rgb)?;

    let rsx = golden.visual_rgb.width() as f64 / uut.visual_rgb.width().max(1) as f64;
    let rsy = golden.visual_rgb.height() as f64 / uut.visual_rgb.height().max(1) as f64;
    let h_rgb = [
        [rsx, 0.0, dx as f64 * (golden.visual_rgb.width() as f64 / golden.thermal_width.max(1) as f64)],
        [0.0, rsy, dy as f64 * (golden.visual_rgb.height() as f64 / golden.thermal_height.max(1) as f64)],
        [0.0, 0.0, 1.0],
    ];

    Ok(AlignmentResult {
        quality: AlignmentQuality {
            mode: AlignmentMode::Fixed,
            raw_matches: 0,
            inliers: 0,
            inlier_ratio: 0.0,
            mean_reproj_err_px: 0.0,
            scale_factor: 1.0,
            rotation_deg: 0.0,
            center_shift_px: ((dx * dx + dy * dy) as f32).sqrt(),
            thermal_polish_px: (dx, dy),
            confidence_score: if settled { 78.0 } else { UNCONFIRMED_CONFIDENCE },
            passed: settled,
            guidance: vec![if settled {
                "Fixed-stand thermal alignment applied".into()
            } else {
                "Thermal alignment did not settle: move the board closer to its reference position on the stand".into()
            }],
            method: AlignmentMethod::ThermalOnly,
        },
        h_rgb,
        h_thermal,
        aligned_uut_temp_c,
        golden_fov_rgb,
        aligned_uut_fov_rgb,
    })
}

/// Why feature matching gave no usable homography.
enum MatchFailure {
    /// The pictures match so badly that they are probably not of the same board side.
    Poor(CoreError),
    /// Nothing to judge by: too few features or matches, or no homography.
    NoLock(CoreError),
}

impl From<CoreError> for MatchFailure {
    fn from(err: CoreError) -> Self {
        Self::NoLock(err)
    }
}

fn try_sift_homography(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    mode: AlignmentMode,
    allow_poor_match: bool,
) -> Result<(AlignmentQuality, [[f64; 3]; 3]), MatchFailure> {
    let g_gray_full =
        stretch_contrast_gray(&DynamicImage::ImageRgb8(golden.visual_rgb.clone()).to_luma8());
    let u_gray_full =
        stretch_contrast_gray(&DynamicImage::ImageRgb8(uut.visual_rgb.clone()).to_luma8());

    let (g_gray, g_scale) = downscale_gray(&g_gray_full, 640);
    let (u_gray, u_scale) = downscale_gray(&u_gray_full, 640);

    let g_arr = luma_to_array2(&g_gray);
    let u_arr = luma_to_array2(&u_gray);

    let mut g_feats = extract_sift_features_with_kind(&g_arr, 4, 3, 0.025, false, DescriptorKind::RootSift);
    let mut u_feats = extract_sift_features_with_kind(&u_arr, 4, 3, 0.025, false, DescriptorKind::RootSift);

    cap_features(&mut g_feats, 1800);
    cap_features(&mut u_feats, 1800);

    if g_feats.len() < 12 || u_feats.len() < 12 {
        return Err(CoreError::AlignmentFailed(format!(
            "insufficient SIFT features (golden={}, uut={})",
            g_feats.len(),
            u_feats.len()
        ))
        .into());
    }

    // Match UUT (query) -> Golden (target)
    let mut matches = match_descriptors_with_options(
        &u_feats,
        &g_feats,
        MatchOptions {
            ratio: 0.75,
            mutual: true,
        },
    );
    if matches.len() < 16 {
        matches = match_descriptors_with_options(
            &u_feats,
            &g_feats,
            MatchOptions {
                ratio: 0.80,
                mutual: false,
            },
        );
    }

    let raw_matches = matches.len();
    if raw_matches < 8 {
        return Err(CoreError::AlignmentFailed(format!(
            "too few descriptor matches ({raw_matches})"
        ))
        .into());
    }

    let (inlier_matches, h_opt) = estimate_homography_ransac(&matches, 4.0);
    let h_2d: Homography2D = h_opt.ok_or_else(|| {
        CoreError::AlignmentFailed("RANSAC failed to find a planar homography".into())
    })?;
    let h_work = to_f64_mat(&h_2d.matrix);

    let inliers = inlier_matches.len();
    let inlier_ratio = inliers as f32 / raw_matches.max(1) as f32;
    let mean_reproj_err_px = compute_mean_reproj_err(&inlier_matches, &h_work);

    // A capture of another board or the other side still yields *some* homography, but one that
    // would stretch the capture out of shape. Refuse it instead of comparing against it.
    let distortion = homography_distortion(&h_work, u_gray.width() as f64, u_gray.height() as f64);
    let poor_match = is_poor_match(inliers, distortion);
    if poor_match && !allow_poor_match {
        let points = if inliers < POOR_MATCH_MIN_INLIERS {
            format!("only {inliers} matching points")
        } else {
            format!("{inliers} matching points")
        };
        let shape = if !distortion.is_finite() {
            "the capture would be folded or mirrored".to_string()
        } else if distortion > POOR_MATCH_MAX_DISTORTION {
            format!("the capture would be stretched {distortion:.1}x out of shape")
        } else {
            format!("distortion {distortion:.1}x")
        };
        return Err(MatchFailure::Poor(CoreError::AlignmentFailed(format!(
            "{POOR_MATCH}: {points}, {shape}"
        ))));
    }

    let (scale_factor, rotation_deg, center_shift_px, dx, dy) = homography_diagnostics(
        &h_work,
        u_gray.width() as f64,
        u_gray.height() as f64,
        g_gray.width() as f64,
        g_gray.height() as f64,
    );

    // Conjugate h_work (in downscaled working coordinates) back to full RGB coordinates.
    let s_u = [[u_scale, 0.0, 0.0], [0.0, u_scale, 0.0], [0.0, 0.0, 1.0]];
    let s_g_inv = [
        [1.0 / g_scale, 0.0, 0.0],
        [0.0, 1.0 / g_scale, 0.0],
        [0.0, 0.0, 1.0],
    ];
    let h_rgb = mat3_mul(&s_g_inv, &mat3_mul(&h_work, &s_u));

    let (mut passed, confidence_score, mut guidance) = evaluate_quality(
        mode,
        inliers,
        inlier_ratio,
        mean_reproj_err_px,
        scale_factor,
        rotation_deg,
        center_shift_px,
        dx,
        dy,
    );
    if poor_match {
        if passed {
            guidance.clear();
        }
        passed = false;
        guidance.insert(0, "Poor match with the reference: compared anyway at the user's request".into());
    }

    let quality = AlignmentQuality {
        mode,
        raw_matches,
        inliers,
        inlier_ratio,
        mean_reproj_err_px,
        scale_factor,
        rotation_deg,
        center_shift_px,
        thermal_polish_px: (0, 0),
        confidence_score,
        passed,
        guidance,
        method: AlignmentMethod::Features,
    };
    Ok((quality, h_rgb))
}

/// Caps `(w, h)` so `max(w, h) <= max_dim` while preserving aspect ratio.
pub fn cap_dimensions(w: u32, h: u32, max_dim: u32) -> (u32, u32) {
    let long = w.max(h);
    if long <= max_dim || long == 0 {
        return (w.max(1), h.max(1));
    }
    let scale = max_dim as f64 / long as f64;
    (
        ((w as f64 * scale).round() as u32).max(1),
        ((h as f64 * scale).round() as u32).max(1),
    )
}

fn downscale_gray(gray: &GrayImage, max_dim: u32) -> (GrayImage, f64) {
    let (w, h) = (gray.width(), gray.height());
    let (nw, nh) = cap_dimensions(w, h, max_dim);
    if nw == w && nh == h {
        return (gray.clone(), 1.0);
    }
    let resized = image::imageops::resize(gray, nw, nh, FilterType::Triangle);
    let scale = nw as f64 / w.max(1) as f64;
    (resized, scale)
}

fn cap_features(feats: &mut Vec<SiftFeature>, max_count: usize) {
    if feats.len() > max_count {
        feats.sort_by(|a, b| b.response.total_cmp(&a.response));
        feats.truncate(max_count);
    }
}

/// Percentile contrast normalization (2%..98%) to boost keypoint repeatability.
fn stretch_contrast_gray(gray: &GrayImage) -> GrayImage {
    let raw = gray.as_raw();
    if raw.is_empty() {
        return gray.clone();
    }
    let mut hist = [0usize; 256];
    for &p in raw {
        hist[p as usize] += 1;
    }
    let total = raw.len();
    let lo_target = (total as f64 * 0.02) as usize;
    let hi_target = (total as f64 * 0.98) as usize;

    let mut acc = 0usize;
    let mut lo = 0u8;
    for (i, &c) in hist.iter().enumerate() {
        acc += c;
        if acc >= lo_target {
            lo = i as u8;
            break;
        }
    }
    acc = 0;
    let mut hi = 255u8;
    for (i, &c) in hist.iter().enumerate() {
        acc += c;
        if acc >= hi_target {
            hi = i as u8;
            break;
        }
    }
    if hi <= lo + 8 {
        return gray.clone();
    }
    let span = (hi - lo) as f32;
    let mut out = gray.clone();
    for px in out.as_mut() {
        let v = ((*px as f32 - lo as f32) / span * 255.0).clamp(0.0, 255.0);
        *px = v as u8;
    }
    out
}

fn build_t2v_matrix(frame: &ThermalFrame, parallax_offset: (f32, f32)) -> [[f64; 3]; 3] {
    let (tx0, ty0, tw, th) = frame.thermal_fov_in_vis(parallax_offset);
    let sx = tw / frame.thermal_width as f64;
    let sy = th / frame.thermal_height as f64;
    [[sx, 0.0, tx0], [0.0, sy, ty0], [0.0, 0.0, 1.0]]
}

fn to_f64_mat(m: &[[f32; 3]; 3]) -> [[f64; 3]; 3] {
    [
        [m[0][0] as f64, m[0][1] as f64, m[0][2] as f64],
        [m[1][0] as f64, m[1][1] as f64, m[1][2] as f64],
        [m[2][0] as f64, m[2][1] as f64, m[2][2] as f64],
    ]
}

fn project_pt(h: &[[f64; 3]; 3], x: f64, y: f64) -> Option<(f64, f64)> {
    let w = h[2][0] * x + h[2][1] * y + h[2][2];
    if w.abs() < 1e-9 {
        return None;
    }
    let px = (h[0][0] * x + h[0][1] * y + h[0][2]) / w;
    let py = (h[1][0] * x + h[1][1] * y + h[1][2]) / w;
    Some((px, py))
}

fn compute_mean_reproj_err(inliers: &[FeatureMatch], h: &[[f64; 3]; 3]) -> f32 {
    if inliers.is_empty() {
        return f32::INFINITY;
    }
    let mut sum = 0.0f64;
    let mut cnt = 0usize;
    for m in inliers {
        if let Some((px, py)) = project_pt(h, m.query_point.0 as f64, m.query_point.1 as f64) {
            let dx = px - m.target_point.0 as f64;
            let dy = py - m.target_point.1 as f64;
            sum += (dx * dx + dy * dy).sqrt();
            cnt += 1;
        }
    }
    if cnt == 0 {
        f32::INFINITY
    } else {
        (sum / cnt as f64) as f32
    }
}

fn homography_diagnostics(
    h: &[[f64; 3]; 3],
    src_w: f64,
    src_h: f64,
    dst_w: f64,
    dst_h: f64,
) -> (f32, f32, f32, f32, f32) {
    // Scale and rotation come from the local Jacobian at the centre: the raw matrix terms describe
    // the image corner, which perspective makes very different from the board in a tilted shot.
    let (cx, cy) = (src_w * 0.5, src_h * 0.5);
    let wd = h[2][0] * cx + h[2][1] * cy + h[2][2];
    let (a, b, c, d) = if wd.abs() < 1e-9 {
        (0.0, 0.0, 0.0, 0.0)
    } else {
        let u = (h[0][0] * cx + h[0][1] * cy + h[0][2]) / wd;
        let v = (h[1][0] * cx + h[1][1] * cy + h[1][2]) / wd;
        (
            (h[0][0] - u * h[2][0]) / wd,
            (h[0][1] - u * h[2][1]) / wd,
            (h[1][0] - v * h[2][0]) / wd,
            (h[1][1] - v * h[2][1]) / wd,
        )
    };
    let det = (a * d - b * c).abs();
    let expected_scale = (dst_w / src_w.max(1.0)).max(1e-6);
    let scale = (det.sqrt() / expected_scale) as f32;
    let rot_deg = c.atan2(a).to_degrees() as f32;

    let sx = src_w * 0.5;
    let sy = src_h * 0.5;
    let tx = dst_w * 0.5;
    let ty = dst_h * 0.5;
    let (dx, dy) = match project_pt(h, sx, sy) {
        Some((px, py)) => ((px - tx) as f32, (py - ty) as f32),
        None => (999.0, 999.0),
    };
    let shift = (dx * dx + dy * dy).sqrt();
    (scale, rot_deg, shift, dx, dy)
}

/// Stable phrase of the error for a capture that does not match the reference; the desktop app
/// recognises it to explain the likely cause (wrong side or wrong board profile).
pub const POOR_MATCH: &str = "poor match with the reference";

/// Measured on the sample captures: the same side of a board, handheld, gives at least 13 inliers
/// and a distortion of at most ~1.8; the other side gives at most 9 inliers, and usually a
/// distortion far above 2.5 or a folded warp.
const POOR_MATCH_MIN_INLIERS: usize = 10;
const POOR_MATCH_MAX_DISTORTION: f32 = 2.5;

fn is_poor_match(inliers: usize, distortion: f32) -> bool {
    inliers < POOR_MATCH_MIN_INLIERS || !distortion.is_finite() || distortion > POOR_MATCH_MAX_DISTORTION
}

/// How far `h` bends a `w`x`h_px` source rectangle out of shape, ignoring uniform scale, rotation
/// and shift. Pixels are square in both images, so a flat board seen again is close to a similarity
/// (1.0); a tilted shot adds a little perspective. The result is the worst local stretch: the ratio
/// of the strongest to the weakest direction of the local Jacobian at the centre and corners, or how
/// unevenly the area scales across the frame, whichever is larger. `INFINITY` when the rectangle
/// folds, is mirrored or passes through the line at infinity.
pub(crate) fn homography_distortion(h: &[[f64; 3]; 3], w: f64, h_px: f64) -> f32 {
    let pts = [(0.5 * w, 0.5 * h_px), (0.0, 0.0), (w, 0.0), (w, h_px), (0.0, h_px)];
    let w0 = h[2][0] * pts[0].0 + h[2][1] * pts[0].1 + h[2][2];
    if w0.abs() < 1e-12 {
        return f32::INFINITY;
    }
    let mut worst_aniso = 1.0f64;
    let (mut min_det, mut max_det) = (f64::INFINITY, 0.0f64);
    for &(x, y) in &pts {
        let wd = h[2][0] * x + h[2][1] * y + h[2][2];
        // every point must stay on the same side of the horizon as the centre
        if wd * w0.signum() <= 1e-12 {
            return f32::INFINITY;
        }
        let u = (h[0][0] * x + h[0][1] * y + h[0][2]) / wd;
        let v = (h[1][0] * x + h[1][1] * y + h[1][2]) / wd;
        let a = (h[0][0] - u * h[2][0]) / wd;
        let b = (h[0][1] - u * h[2][1]) / wd;
        let c = (h[1][0] - v * h[2][0]) / wd;
        let d = (h[1][1] - v * h[2][1]) / wd;
        let det = a * d - b * c;
        if !det.is_finite() || det <= 1e-12 {
            return f32::INFINITY;
        }
        // singular values of [[a, b], [c, d]]
        let s = a * a + b * b + c * c + d * d;
        let disc = (s * s - 4.0 * det * det).max(0.0).sqrt();
        let s1 = ((s + disc) * 0.5).sqrt();
        let s2 = ((s - disc) * 0.5).max(1e-24).sqrt();
        worst_aniso = worst_aniso.max(s1 / s2);
        min_det = min_det.min(det);
        max_det = max_det.max(det);
    }
    let uneven = (max_det / min_det).sqrt();
    let out = worst_aniso.max(uneven);
    if out.is_finite() { out as f32 } else { f32::INFINITY }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_quality(
    mode: AlignmentMode,
    inliers: usize,
    inlier_ratio: f32,
    reproj_err: f32,
    scale: f32,
    rot_deg: f32,
    shift_px: f32,
    dx: f32,
    dy: f32,
) -> (bool, f32, Vec<String>) {
    let mut guidance = Vec::new();
    let (max_err, min_scale, max_scale, max_shift, max_rot) = match mode {
        AlignmentMode::Fixed => (2.0, 0.94, 1.06, 45.0, 5.0),
        AlignmentMode::Handheld => (2.5, 0.85, 1.18, 120.0, 12.0),
    };

    if inliers < 12 {
        guidance.push(format!("Low feature lock ({inliers} inliers; need >= 12)"));
    }
    if reproj_err > max_err {
        guidance.push(format!("High reprojection error ({reproj_err:.2} px)"));
    }
    // H maps UUT/live -> Golden, so scale < 1 means the board looks larger in UUT/live (camera too close)
    // and scale > 1 means it looks smaller (camera too far).
    if scale < min_scale {
        let pct = ((1.0 - scale) * 100.0).round();
        guidance.push(format!("Move farther (~{pct:.0}%) to lock parallax"));
    } else if scale > max_scale {
        let pct = ((scale - 1.0) * 100.0).round();
        guidance.push(format!("Move closer (~{pct:.0}%) to lock parallax"));
    }
    // dx > 0: the capture's centre lands right of the reference's, so the camera is aimed too far
    // right. Moving the board instead has to go the opposite way.
    if shift_px > max_shift {
        if dx.abs() > dy.abs() {
            guidance.push(if dx > 0.0 {
                "Shift camera left (or board right)".into()
            } else {
                "Shift camera right (or board left)".into()
            });
        } else {
            guidance.push(if dy > 0.0 {
                "Shift camera up (or board down)".into()
            } else {
                "Shift camera down (or board up)".into()
            });
        }
    }
    if rot_deg.abs() > max_rot {
        guidance.push(format!("Rotate board by {:.1}°", -rot_deg));
    }

    let passed = guidance.is_empty();
    if passed {
        guidance.push("Alignment locked".into());
    }

    // Confidence 0..100
    let inlier_pts = (inliers as f32 / 40.0).min(1.0) * 40.0;
    let ratio_pts = (inlier_ratio / 0.7).min(1.0) * 20.0;
    let err_pts = (1.0 - (reproj_err / 4.0).min(1.0)) * 25.0;
    let scale_pts = (1.0 - ((scale - 1.0).abs() / 0.2).min(1.0)) * 15.0;
    let confidence = (inlier_pts + ratio_pts + err_pts + scale_pts).clamp(0.0, 100.0);

    (passed, confidence, guidance)
}

fn warp_thermal_backward(
    src: &[f32],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    h_src_to_dst: &[[f64; 3]; 3],
) -> Result<Vec<f32>, CoreError> {
    let h_inv = invert_3x3(h_src_to_dst)
        .ok_or_else(|| CoreError::AlignmentFailed("singular thermal homography".into()))?;
    let mut out = vec![f32::NAN; dst_w * dst_h];
    for y in 0..dst_h {
        for x in 0..dst_w {
            if let Some((sx, sy)) = project_pt(&h_inv, x as f64, y as f64) {
                let x0 = sx.floor() as isize;
                let y0 = sy.floor() as isize;
                if x0 >= 0
                    && y0 >= 0
                    && (x0 + 1) < src_w as isize
                    && (y0 + 1) < src_h as isize
                {
                    let fx = sx - x0 as f64;
                    let fy = sy - y0 as f64;
                    let ux = x0 as usize;
                    let uy = y0 as usize;
                    let v00 = src[uy * src_w + ux] as f64;
                    let v10 = src[uy * src_w + ux + 1] as f64;
                    let v01 = src[(uy + 1) * src_w + ux] as f64;
                    let v11 = src[(uy + 1) * src_w + ux + 1] as f64;
                    if v00.is_finite() && v10.is_finite() && v01.is_finite() && v11.is_finite() {
                        let top = v00 * (1.0 - fx) + v10 * fx;
                        let bot = v01 * (1.0 - fx) + v11 * fx;
                        out[y * dst_w + x] = (top * (1.0 - fy) + bot * fy) as f32;
                    }
                }
            }
        }
    }
    Ok(out)
}

fn warp_rgb_backward(
    src: &RgbImage,
    dst_w: u32,
    dst_h: u32,
    h_src_to_dst: &[[f64; 3]; 3],
) -> Result<RgbImage, CoreError> {
    if src.width() < 2 || src.height() < 2 {
        return Err(CoreError::AlignmentFailed(
            "source RGB image is too small to warp".into(),
        ));
    }
    let h_inv = invert_3x3(h_src_to_dst)
        .ok_or_else(|| CoreError::AlignmentFailed("singular RGB homography".into()))?;
    let mut out = RgbImage::new(dst_w, dst_h);
    for y in 0..dst_h {
        for x in 0..dst_w {
            if let Some((sx, sy)) = project_pt(&h_inv, x as f64, y as f64)
                && sx >= 0.0
                && sy >= 0.0
                && sx < (src.width() - 1) as f64
                && sy < (src.height() - 1) as f64
            {
                out.put_pixel(x, y, sample_rgb_bilinear(src, sx, sy));
                continue;
            }
            out.put_pixel(x, y, Rgb([12, 12, 16]));
        }
    }
    Ok(out)
}

pub(crate) fn mat3_mul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0f64; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    out
}

pub(crate) fn invert_3x3(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let c00 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    let c01 = -(m[1][0] * m[2][2] - m[1][2] * m[2][0]);
    let c02 = m[1][0] * m[2][1] - m[1][1] * m[2][0];
    let c10 = -(m[0][1] * m[2][2] - m[0][2] * m[2][1]);
    let c11 = m[0][0] * m[2][2] - m[0][2] * m[2][0];
    let c12 = -(m[0][0] * m[2][1] - m[0][1] * m[2][0]);
    let c20 = m[0][1] * m[1][2] - m[0][2] * m[1][1];
    let c21 = -(m[0][0] * m[1][2] - m[0][2] * m[1][0]);
    let c22 = m[0][0] * m[1][1] - m[0][1] * m[1][0];

    let det = m[0][0] * c00 + m[0][1] * c01 + m[0][2] * c02;
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    Some([
        [c00 * inv, c10 * inv, c20 * inv],
        [c01 * inv, c11 * inv, c21 * inv],
        [c02 * inv, c12 * inv, c22 * inv],
    ])
}

/// Stage-2 robust truncated-L1 translation polish (`±radius px`) to cancel close-range
/// handheld parallax / shutter-skew or minor stand placement shift.
fn polish_thermal_translation_radius(
    gold: &[f32],
    uut: &[f32],
    w: usize,
    h: usize,
    roi: &RectNorm,
    radius: isize,
) -> (i32, i32) {
    if w == 0 || h == 0 {
        return (0, 0);
    }
    let x0 = ((roi.x * w as f32).floor() as isize).clamp(0, w as isize - 1);
    let y0 = ((roi.y * h as f32).floor() as isize).clamp(0, h as isize - 1);
    let x1 = (((roi.x + roi.w) * w as f32).ceil() as isize).clamp(0, w as isize);
    let y1 = (((roi.y + roi.h) * h as f32).ceil() as isize).clamp(0, h as isize);

    let mut best_score = f32::INFINITY;
    let mut best = (0i32, 0i32);
    let cap = ((x1 - x0).max(0) * (y1 - y0).max(0)) as usize;
    let mut diffs = Vec::with_capacity(cap);

    for dy in -radius..=radius {
        for dx in -radius..=radius {
            diffs.clear();
            for y in y0..y1 {
                let sy = y - dy;
                if sy < 0 || sy >= h as isize {
                    continue;
                }
                for x in x0..x1 {
                    let sx = x - dx;
                    if sx < 0 || sx >= w as isize {
                        continue;
                    }
                    let gv = gold[y as usize * w + x as usize];
                    let uv = uut[sy as usize * w + sx as usize];
                    if gv.is_finite() && uv.is_finite() {
                        diffs.push(uv - gv);
                    }
                }
            }
            if diffs.len() < 32 {
                continue;
            }
            diffs.sort_by(|a, b| a.total_cmp(b));
            let med = diffs[diffs.len() / 2];
            let sum_trunc: f32 = diffs
                .iter()
                .map(|&d| (d - med).abs().min(2.5))
                .sum();
            let score = sum_trunc / diffs.len() as f32 + 0.02 * (dx.abs() + dy.abs()) as f32;
            if score < best_score {
                best_score = score;
                best = (dx as i32, dy as i32);
            }
        }
    }
    best
}

// Keep Array2 referenced cleanly if needed by callers
#[allow(dead_code)]
fn _check_array2(_a: &Array2<f32>) {}

/// Live-frame alignment score and tracked Golden ROI polygon in normalized `0..1` coordinates.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveAlignmentScore {
    pub quality: AlignmentQuality,
    /// Golden `board_roi` corners projected into the live frame (`[TL, TR, BR, BL]`).
    pub board_quad_norm: Option<[(f32, f32); 4]>,
}

/// Nothing measures how well hand-placed corners fit (four points always fit exactly), so a manual
/// alignment reports a middling confidence rather than a measured one.
const MANUAL_CONFIDENCE: f32 = 50.0;

/// Aligns `uut` to `golden` using 4 user-clicked normalized `(0..1)` points in thermal-FOV space.
///
/// `uut_pts_norm` are positions on the capture AS TAKEN, i.e. on its own unwarped thermal-FOV
/// picture (`uut.extract_thermal_fov_rgb`), never on an already aligned one. `gold_pts_norm` are
/// the same four places, in the same order, on the reference's thermal-FOV picture.
///
/// Corner sets that would mirror, fold or badly distort the capture are refused.
pub fn align_with_manual_points(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    profile: &BoardProfile,
    uut_pts_norm: [(f32, f32); 4],
    gold_pts_norm: [(f32, f32); 4],
) -> Result<AlignmentResult, CoreError> {
    let (fov_w_u32, fov_h_u32) =
        cap_dimensions(golden.visual_rgb.width(), golden.visual_rgb.height(), 960);
    let fov_w = fov_w_u32 as f64;
    let fov_h = fov_h_u32 as f64;

    // Solved in each frame's own thermal pixels, which are square in both.
    let to_px = |pts: [(f32, f32); 4], frame: &ThermalFrame| {
        pts.map(|(x, y)| {
            (
                x as f64 * frame.thermal_width as f64,
                y as f64 * frame.thermal_height as f64,
            )
        })
    };
    let src_px = to_px(uut_pts_norm, uut);
    let dst_px = to_px(gold_pts_norm, golden);

    let mut h_thermal = solve_homography_4pt(&src_px, &dst_px).ok_or_else(|| {
        CoreError::AlignmentFailed(
            "manual points are collinear or degenerate — pick 4 distinct corners".into(),
        )
    })?;
    let distortion =
        homography_distortion(&h_thermal, uut.thermal_width as f64, uut.thermal_height as f64);
    if !distortion.is_finite() || distortion > POOR_MATCH_MAX_DISTORTION {
        return Err(CoreError::AlignmentFailed(
            "the corners would mirror or badly distort the capture — place the same four corners in the same order on both pictures".into(),
        ));
    }
    let h_fov_rgb = fov_homography(&h_thermal, golden, uut, fov_w_u32, fov_h_u32);

    let golden_fov_rgb = golden.extract_thermal_fov_rgb(profile.parallax_offset, fov_w_u32, fov_h_u32);
    let uut_fov_rgb = uut.extract_thermal_fov_rgb(profile.parallax_offset, fov_w_u32, fov_h_u32);
    let aligned_uut_fov_rgb = warp_rgb_backward(&uut_fov_rgb, fov_w_u32, fov_h_u32, &h_fov_rgb)?;

    let initial_temp = warp_thermal_backward(
        &uut.temp_c,
        uut.thermal_width,
        uut.thermal_height,
        golden.thermal_width,
        golden.thermal_height,
        &h_thermal,
    )?;
    let (polish_dx, polish_dy) = polish_thermal_translation_radius(
        &golden.temp_c,
        &initial_temp,
        golden.thermal_width,
        golden.thermal_height,
        &profile.board_roi,
        3,
    );

    let aligned_uut_temp_c = if polish_dx != 0 || polish_dy != 0 {
        let t_shift = [
            [1.0, 0.0, polish_dx as f64],
            [0.0, 1.0, polish_dy as f64],
            [0.0, 0.0, 1.0],
        ];
        h_thermal = mat3_mul(&t_shift, &h_thermal);
        warp_thermal_backward(
            &uut.temp_c,
            uut.thermal_width,
            uut.thermal_height,
            golden.thermal_width,
            golden.thermal_height,
            &h_thermal,
        )?
    } else {
        initial_temp
    };

    let (scale_factor, rotation_deg, center_shift_px, _, _) =
        homography_diagnostics(&h_fov_rgb, fov_w, fov_h, fov_w, fov_h);

    let quality = AlignmentQuality {
        mode: profile.alignment_mode,
        raw_matches: 4,
        inliers: 4,
        inlier_ratio: 1.0,
        mean_reproj_err_px: 0.0,
        scale_factor,
        rotation_deg,
        center_shift_px,
        thermal_polish_px: (polish_dx, polish_dy),
        confidence_score: MANUAL_CONFIDENCE,
        passed: true,
        guidance: vec!["Manual 4-point alignment applied".into()],
        method: AlignmentMethod::Manual,
    };

    Ok(AlignmentResult {
        quality,
        h_rgb: h_fov_rgb,
        h_thermal,
        aligned_uut_temp_c,
        golden_fov_rgb,
        aligned_uut_fov_rgb,
    })
}

/// Scores a live camera JPEG/PNG frame against `golden` for real-time alignment coaching.
pub fn score_live_frame(
    golden: &ThermalFrame,
    live_image_bytes: &[u8],
    profile: &BoardProfile,
    mode: AlignmentMode,
) -> Result<LiveAlignmentScore, CoreError> {
    if live_image_bytes.len() > 16 * 1024 * 1024 {
        return Err(CoreError::AlignmentFailed(
            "live frame exceeds 16 MiB limit".into(),
        ));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 * 1024 * 1024);
    let mut reader = ImageReader::new(Cursor::new(live_image_bytes)).with_guessed_format()?;
    reader.limits(limits);
    let live_rgb = reader.decode()?.to_rgb8();
    let (gfov_w, gfov_h) = cap_dimensions(golden.visual_rgb.width(), golden.visual_rgb.height(), 640);
    let gold_fov = golden.extract_thermal_fov_rgb(profile.parallax_offset, gfov_w, gfov_h);

    let g_gray_full = stretch_contrast_gray(&DynamicImage::ImageRgb8(gold_fov.clone()).to_luma8());
    let l_gray_full = stretch_contrast_gray(&DynamicImage::ImageRgb8(live_rgb).to_luma8());
    let (g_gray, _) = downscale_gray(&g_gray_full, 640);
    let (l_gray, _) = downscale_gray(&l_gray_full, 640);
    let live_w = l_gray.width() as f64;
    let live_h = l_gray.height() as f64;

    let mut g_feats = extract_sift_features_with_kind(
        &luma_to_array2(&g_gray),
        3,
        3,
        0.03,
        false,
        DescriptorKind::RootSift,
    );
    let mut l_feats = extract_sift_features_with_kind(
        &luma_to_array2(&l_gray),
        3,
        3,
        0.03,
        false,
        DescriptorKind::RootSift,
    );
    cap_features(&mut g_feats, 700);
    cap_features(&mut l_feats, 700);

    let fallback = |msg: &str| LiveAlignmentScore {
        quality: AlignmentQuality {
            mode,
            raw_matches: 0,
            inliers: 0,
            inlier_ratio: 0.0,
            mean_reproj_err_px: 99.0,
            scale_factor: 1.0,
            rotation_deg: 0.0,
            center_shift_px: 0.0,
            thermal_polish_px: (0, 0),
            confidence_score: 0.0,
            passed: false,
            guidance: vec![msg.into()],
            method: AlignmentMethod::Features,
        },
        board_quad_norm: None,
    };

    if g_feats.len() < 8 || l_feats.len() < 8 {
        return Ok(fallback("Align board inside frame — searching features..."));
    }

    let mut matches = match_descriptors_with_options(
        &l_feats,
        &g_feats,
        MatchOptions {
            ratio: 0.75,
            mutual: true,
        },
    );
    if matches.len() < 12 {
        matches = match_descriptors_with_options(
            &l_feats,
            &g_feats,
            MatchOptions {
                ratio: 0.80,
                mutual: false,
            },
        );
    }

    let raw_matches = matches.len();
    if raw_matches < 8 {
        return Ok(fallback("Align board inside frame — low feature overlap"));
    }

    let (inlier_matches, h_opt) = estimate_homography_ransac(&matches, 4.5);
    let Some(h_2d) = h_opt else {
        return Ok(fallback("Hold steady — estimating board pose..."));
    };
    let h = to_f64_mat(&h_2d.matrix);
    let inliers = inlier_matches.len();
    let inlier_ratio = inliers as f32 / raw_matches.max(1) as f32;
    let mean_reproj_err_px = compute_mean_reproj_err(&inlier_matches, &h);
    let distortion = homography_distortion(&h, live_w, live_h);
    let distorted = !distortion.is_finite() || distortion > POOR_MATCH_MAX_DISTORTION;
    let (scale_factor, rotation_deg, center_shift_px, dx, dy) = homography_diagnostics(
        &h,
        live_w,
        live_h,
        g_gray.width() as f64,
        g_gray.height() as f64,
    );
    let (mut passed, confidence_score, mut guidance) = evaluate_quality(
        mode,
        inliers,
        inlier_ratio,
        mean_reproj_err_px,
        scale_factor,
        rotation_deg,
        center_shift_px,
        dx,
        dy,
    );
    if distorted {
        passed = false;
        if guidance.as_slice() == ["Alignment locked"] {
            guidance[0] = "Align board inside frame — low feature overlap".into();
        }
    }

    // Project Golden board_roi corners into live frame normalized coordinates
    let board_quad_norm = if distorted {
        None
    } else {
        invert_3x3(&h).and_then(|h_inv| {
            let gw = g_gray.width() as f64;
            let gh = g_gray.height() as f64;
            let r = &profile.board_roi;
            let corners = [
                (r.x as f64 * gw, r.y as f64 * gh),
                ((r.x + r.w) as f64 * gw, r.y as f64 * gh),
                ((r.x + r.w) as f64 * gw, (r.y + r.h) as f64 * gh),
                (r.x as f64 * gw, (r.y + r.h) as f64 * gh),
            ];
            let mut out = [(0.0f32, 0.0f32); 4];
            for (i, &(cx, cy)) in corners.iter().enumerate() {
                let (lx, ly) = project_pt(&h_inv, cx, cy)?;
                out[i] = ((lx / live_w) as f32, (ly / live_h) as f32);
            }
            Some(out)
        })
    };

    Ok(LiveAlignmentScore {
        quality: AlignmentQuality {
            mode,
            raw_matches,
            inliers,
            inlier_ratio,
            mean_reproj_err_px,
            scale_factor,
            rotation_deg,
            center_shift_px,
            thermal_polish_px: (0, 0),
            confidence_score,
            passed,
            guidance,
            method: AlignmentMethod::Features,
        },
        board_quad_norm,
    })
}

/// Solves a 3x3 planar homography mapping `src[i] -> dst[i]` from 4 point pairs.
fn solve_homography_4pt(src: &[(f64, f64); 4], dst: &[(f64, f64); 4]) -> Option<[[f64; 3]; 3]> {
    let mut a = [[0.0f64; 9]; 8];
    for i in 0..4 {
        let (x, y) = src[i];
        let (u, v) = dst[i];
        a[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        a[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }

    // Gaussian elimination with partial pivoting on 8x8 system
    for col in 0..8 {
        let mut pivot_row = col;
        let mut max_val = a[col][col].abs();
        for (r, row_arr) in a.iter().enumerate().skip(col + 1) {
            if row_arr[col].abs() > max_val {
                max_val = row_arr[col].abs();
                pivot_row = r;
            }
        }
        if max_val < 1e-10 {
            return None;
        }
        if pivot_row != col {
            a.swap(col, pivot_row);
        }
        let piv = a[col][col];
        for val in &mut a[col][col..9] {
            *val /= piv;
        }
        for r in 0..8 {
            if r == col {
                continue;
            }
            let factor = a[r][col];
            for c in col..9 {
                a[r][c] -= factor * a[col][c];
            }
        }
    }

    let h = [
        [a[0][8], a[1][8], a[2][8]],
        [a[3][8], a[4][8], a[5][8]],
        [a[6][8], a[7][8], 1.0],
    ];
    invert_3x3(&h)?;
    Some(h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze::analyze_aligned_board;
    use crate::flir::decode_flir_rjpeg_bytes;
    use crate::profile::BoardSide;
    use crate::uvc::encode_calibrated_fff_bytes;

    #[test]
    fn fixed_mode_aligns_smooth_thermal_only_fff_and_detects_fault() {
        let (w, h) = (160usize, 120usize);
        let mut gold_t = vec![28.0f32; w * h];
        let mut uut_t = vec![28.0f32; w * h];

        // Put several normal warm components across the ROI on Golden, shifted by (+3, -2) on UUT,
        // plus a +25C hot fault at (100, 70) on UUT.
        let comps = [(40.0f32, 35.0f32, 14.0f32), (60.0, 50.0, 18.0), (85.0, 40.0, 12.0), (50.0, 75.0, 15.0)];
        for y in 0..h {
            for x in 0..w {
                for &(cx, cy, amp) in &comps {
                    let d2 = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)) / 36.0;
                    gold_t[y * w + x] += amp * (-d2).exp();
                }

                let ux = x as f32 - 3.0;
                let uy = y as f32 + 2.0;
                for &(cx, cy, amp) in &comps {
                    let d2 = ((ux - cx).powi(2) + (uy - cy).powi(2)) / 36.0;
                    uut_t[y * w + x] += amp * (-d2).exp();
                }
                let d2_f = ((ux - 100.0).powi(2) + (uy - 70.0).powi(2)) / 9.0;
                uut_t[y * w + x] += 25.0 * (-d2_f).exp();
            }
        }

        let g_bytes = encode_calibrated_fff_bytes(&gold_t, w, h, "FLIR C5 (UVC Calibrated)").unwrap();
        let u_bytes = encode_calibrated_fff_bytes(&uut_t, w, h, "FLIR C5 (UVC Calibrated)").unwrap();
        let gold = decode_flir_rjpeg_bytes(&g_bytes, "gold.fff".into(), None).unwrap();
        let uut = decode_flir_rjpeg_bytes(&u_bytes, "uut.fff".into(), None).unwrap();

        let profile = BoardProfile::default();

        // 1. Direct fixed-stand thermal-only alignment recovers the (-3, +2) shift and detects the fault
        let aligned = align_fixed_thermal_only(&gold, &uut, &profile).unwrap();
        assert!(aligned.quality.passed);
        assert_eq!(aligned.quality.thermal_polish_px, (-3, 2));

        let report = analyze_aligned_board(
            &gold,
            &uut.source_name,
            &aligned.aligned_uut_temp_c,
            aligned.quality.clone(),
            BoardSide::Front,
            &profile,
        );
        assert_eq!(report.anomalies.len(), 1);
        assert!(report.anomalies[0].peak_uut_c > 45.0);

        // 2. On a completely featureless thermal frame where SIFT fails, Handheld errors while Fixed succeeds
        let flat_bytes = encode_calibrated_fff_bytes(&vec![30.0f32; w * h], w, h, "FLIR C5 (UVC Calibrated)").unwrap();
        let flat = decode_flir_rjpeg_bytes(&flat_bytes, "flat.fff".into(), None).unwrap();
        assert!(align_to_golden(&flat, &flat, &profile, Some(AlignmentMode::Handheld)).is_err());
        let fixed_flat = align_to_golden(&flat, &flat, &profile, Some(AlignmentMode::Fixed)).unwrap();
        assert!(fixed_flat.quality.passed);
    }

    #[test]
    fn scale_guidance_direction_matches_uut_to_golden_homography() {
        // Closer camera: board appears larger in UUT/live, so H shrinks it by 0.75x to match Golden.
        let h_too_close = [[0.75, 0.0, 80.0], [0.0, 0.75, 60.0], [0.0, 0.0, 1.0]];
        let (scale_close, rot_close, shift_close, dx_close, dy_close) =
            homography_diagnostics(&h_too_close, 640.0, 480.0, 640.0, 480.0);
        assert!(scale_close < 0.85, "expected scale < 0.85, got {scale_close}");
        let (passed_close, _, guide_close) = evaluate_quality(
            AlignmentMode::Handheld,
            30,
            0.8,
            1.0,
            scale_close,
            rot_close,
            shift_close,
            dx_close,
            dy_close,
        );
        assert!(!passed_close);
        assert!(
            guide_close.iter().any(|g| g.contains("Move farther")),
            "expected 'Move farther' for closer camera, got {guide_close:?}"
        );

        // Farther camera: board appears smaller in UUT/live, so H enlarges it by 1.35x to match Golden.
        let h_too_far = [[1.35, 0.0, -112.0], [0.0, 1.35, -84.0], [0.0, 0.0, 1.0]];
        let (scale_far, rot_far, shift_far, dx_far, dy_far) =
            homography_diagnostics(&h_too_far, 640.0, 480.0, 640.0, 480.0);
        assert!(scale_far > 1.18, "expected scale > 1.18, got {scale_far}");
        let (passed_far, _, guide_far) = evaluate_quality(
            AlignmentMode::Handheld,
            30,
            0.8,
            1.0,
            scale_far,
            rot_far,
            shift_far,
            dx_far,
            dy_far,
        );
        assert!(!passed_far);
        assert!(
            guide_far.iter().any(|g| g.contains("Move closer")),
            "expected 'Move closer' for farther camera, got {guide_far:?}"
        );
    }
}
