use crate::error::CoreError;
use crate::flir::{MAX_CAPTURE_BYTES, ThermalFrame, detect_fff_table, thermal_dims_within_limit};
use crate::profile::AlignmentMode;
use image::{ImageReader, Limits};
use serde::{Deserialize, Serialize};
use std::io::Cursor;

// FLIR C5 Planck calibration constants (matching unmodified C5 R-JPEG CameraInfo).
const PLANCK_R1: f32 = 16528.178;
const PLANCK_B: f32 = 1427.5;
const PLANCK_F: f32 = 1.0;
const PLANCK_O: i32 = -1307;
const PLANCK_R2: f32 = 0.012258549;
// The constants above top out at 188.7 °C in 16 bits. Hotter scales use a quarter of R1, which
// reaches about 505 °C; decoders read R1 from the file, so no other change is needed.
const PLANCK_R1_WIDE: f32 = PLANCK_R1 / 4.0;
const DEFAULT_RANGE_MAX_C: f32 = 188.0;
// Private FFF record holding the locked scale. Unknown record types are skipped by decoders.
const SCALE_RECORD_TYPE: u16 = 0x7CB1;
const SCALE_RECORD_MAGIC: &[u8; 8] = b"CBSCALE1";
const SCALE_RECORD_LEN: usize = 16;
const DEFAULT_EMISSIVITY: f32 = 1.0;
const DEFAULT_REFLECTED_TEMP_K: f32 = 293.15;
const DEFAULT_ATMOSPHERIC_TEMP_K: f32 = 293.15;
const DEFAULT_DISTANCE_M: f32 = 0.3;

/// `CameraInfo` model string written into every calibrated UVC `.fff`. Captures carrying it have
/// no visible-light image, so callers align them in `AlignmentMode::Fixed`.
pub const UVC_CALIBRATED_CAMERA_MODEL: &str = "FLIR C5 (UVC Calibrated)";

/// Temperature scale the user locked on the camera for a calibrated video capture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CalibratedScale {
    pub min_c: f32,
    pub max_c: f32,
}

/// The scale stored in a calibrated video `.fff`, or `None` for other files and for captures
/// made before the scale was stored.
///
/// Clipping: a full-white pixel (luma 255) decodes to `max_c` within 0.01 °C. The capture also
/// counts near-white pixels (luma >= 254) as clipped, so to match that count treat
/// `t >= max_c - (max_c - min_c) / 255.0 - 0.01` as at the top of the scale. A thermal pixel only
/// partly covered by white video pixels averages lower and cannot be told apart.
pub fn read_calibrated_scale(fff_bytes: &[u8]) -> Option<CalibratedScale> {
    let (idx_off, idx_cnt, be) = detect_fff_table(fff_bytes)?;
    let u32_at = |off: usize| -> Option<usize> {
        let b: [u8; 4] = fff_bytes.get(off..off.checked_add(4)?)?.try_into().ok()?;
        Some(if be { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) } as usize)
    };
    (0..idx_cnt).find_map(|i| {
        let entry = idx_off + i * 32;
        let b = [fff_bytes[entry], fff_bytes[entry + 1]];
        let rtype = if be { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) };
        if rtype != SCALE_RECORD_TYPE || u32_at(entry + 16)? != SCALE_RECORD_LEN {
            return None;
        }
        let off = u32_at(entry + 12)?;
        let rec = fff_bytes.get(off..off.checked_add(SCALE_RECORD_LEN)?)?;
        if &rec[..8] != SCALE_RECORD_MAGIC {
            return None;
        }
        let min_c = f32::from_le_bytes(rec[8..12].try_into().ok()?);
        let max_c = f32::from_le_bytes(rec[12..16].try_into().ok()?);
        (min_c >= -40.0 && max_c <= 500.0 && min_c < max_c)
            .then_some(CalibratedScale { min_c, max_c })
    })
}

/// True for captures made by calibrated video capture: thermal only, no visible-light photo.
pub fn is_calibrated_video(frame: &ThermalFrame) -> bool {
    frame.calibration.camera_model == UVC_CALIBRATED_CAMERA_MODEL
}

/// The alignment mode actually used: calibrated video captures carry no visible-light photo, so
/// feature matching may not lock and only `Fixed` has the thermal-only fallback.
pub fn effective_mode(
    golden: &ThermalFrame,
    uut: &ThermalFrame,
    requested: AlignmentMode,
) -> AlignmentMode {
    if is_calibrated_video(golden) || is_calibrated_video(uut) {
        AlignmentMode::Fixed
    } else {
        requested
    }
}

const MAX_UVC_FRAMES: usize = 16;
const MAX_UVC_DIM: u32 = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UvcCalibrationConfig {
    pub t_min_c: f32,
    pub t_max_c: f32,
    pub mask_flir_c5_hud: bool,
    pub target_width: usize,
    pub target_height: usize,
}

impl Default for UvcCalibrationConfig {
    fn default() -> Self {
        Self {
            t_min_c: 20.0,
            t_max_c: 85.0,
            mask_flir_c5_hud: true,
            target_width: 160,
            target_height: 120,
        }
    }
}

#[derive(Debug, Clone)]
pub struct UvcCaptureOutput {
    pub fff_bytes: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub frames_averaged: usize,
    pub clipped_low_pct: f32,
    pub clipped_high_pct: f32,
    /// Thermal pixels at the top of the scale.
    pub clipped_high_px: usize,
}

fn celsius_to_raw_u16(temp_c: f32, planck_r1: f32) -> u16 {
    if !temp_c.is_finite() {
        return 0;
    }
    let temp_k = (temp_c as f64 + 273.15).clamp(50.0, 2000.0);
    let r1 = planck_r1 as f64;
    let r2 = PLANCK_R2 as f64;
    let b = PLANCK_B as f64;
    let f = PLANCK_F as f64;
    let o = PLANCK_O as f64;

    let denom = r2 * ((b / temp_k).exp() - f);
    if denom <= 0.0 || !denom.is_finite() {
        return 0;
    }
    let raw = r1 / denom - o;
    raw.round().clamp(1.0, 65535.0) as u16
}

/// Encodes a row-major `width * height` °C matrix into a standalone little-endian FLIR `.fff`
/// container with Record `0x01` (16-bit raw thermal) and Record `0x20` (`CameraInfo`).
///
/// Non-finite (`NaN`) pixels are stored as `0u16`, which decodes back to `f32::NAN` under
/// `PLANCK_O = -1307` in `cb_core::flir::decode_flir_rjpeg_bytes`.
pub fn encode_calibrated_fff_bytes(
    temp_c: &[f32],
    width: usize,
    height: usize,
    camera_model: &str,
) -> Result<Vec<u8>, CoreError> {
    encode_fff(temp_c, width, height, camera_model, None)
}

fn encode_fff(
    temp_c: &[f32],
    width: usize,
    height: usize,
    camera_model: &str,
    scale: Option<CalibratedScale>,
) -> Result<Vec<u8>, CoreError> {
    if width == 0 || height == 0 || !thermal_dims_within_limit(width, height) {
        return Err(CoreError::InvalidFff(format!(
            "invalid thermal dimensions {width}x{height}"
        )));
    }
    let count = width
        .checked_mul(height)
        .ok_or_else(|| CoreError::InvalidFff("thermal dimension overflow".into()))?;
    if temp_c.len() != count {
        return Err(CoreError::InvalidFff(format!(
            "temperature slice length {} does not match {}x{}",
            temp_c.len(),
            width,
            height
        )));
    }

    let raw_rec_len = 32 + count * 2;
    let cam_rec_len = 784usize;
    let idx_off = 64usize;
    let idx_cnt = if scale.is_some() { 3usize } else { 2 };
    let raw_off = idx_off + idx_cnt * 32;
    let cam_off = raw_off + raw_rec_len;
    let scale_off = cam_off + cam_rec_len;
    let total_len = scale_off + if scale.is_some() { SCALE_RECORD_LEN } else { 0 };
    let hottest = temp_c
        .iter()
        .copied()
        .filter(|t| t.is_finite())
        .chain(scale.map(|s| s.max_c))
        .fold(f32::NEG_INFINITY, f32::max);
    let planck_r1 = if hottest > DEFAULT_RANGE_MAX_C {
        PLANCK_R1_WIDE
    } else {
        PLANCK_R1
    };

    let mut buf = vec![0u8; total_len];

    // FFF header (64 bytes, little-endian)
    buf[0..4].copy_from_slice(b"FFF\0");
    buf[24..28].copy_from_slice(&(idx_off as u32).to_le_bytes());
    buf[28..32].copy_from_slice(&(idx_cnt as u32).to_le_bytes());

    // Index entry 0: Record 0x01 (RawData)
    let e0 = idx_off;
    buf[e0..e0 + 2].copy_from_slice(&0x0001u16.to_le_bytes());
    buf[e0 + 12..e0 + 16].copy_from_slice(&(raw_off as u32).to_le_bytes());
    buf[e0 + 16..e0 + 20].copy_from_slice(&(raw_rec_len as u32).to_le_bytes());

    // Index entry 1: Record 0x20 (CameraInfo)
    let e1 = idx_off + 32;
    buf[e1..e1 + 2].copy_from_slice(&0x0020u16.to_le_bytes());
    buf[e1 + 12..e1 + 16].copy_from_slice(&(cam_off as u32).to_le_bytes());
    buf[e1 + 16..e1 + 20].copy_from_slice(&(cam_rec_len as u32).to_le_bytes());

    if let Some(s) = scale {
        let e2 = idx_off + 64;
        buf[e2..e2 + 2].copy_from_slice(&SCALE_RECORD_TYPE.to_le_bytes());
        buf[e2 + 12..e2 + 16].copy_from_slice(&(scale_off as u32).to_le_bytes());
        buf[e2 + 16..e2 + 20].copy_from_slice(&(SCALE_RECORD_LEN as u32).to_le_bytes());
        buf[scale_off..scale_off + 8].copy_from_slice(SCALE_RECORD_MAGIC);
        buf[scale_off + 8..scale_off + 12].copy_from_slice(&s.min_c.to_le_bytes());
        buf[scale_off + 12..scale_off + 16].copy_from_slice(&s.max_c.to_le_bytes());
    }

    // Record 0x01: 32-byte LE header + raw u16 matrix
    buf[raw_off..raw_off + 2].copy_from_slice(&[0x02, 0x00]); // LE marker (is_be == false)
    buf[raw_off + 2..raw_off + 4].copy_from_slice(&(width as u16).to_le_bytes());
    buf[raw_off + 4..raw_off + 6].copy_from_slice(&(height as u16).to_le_bytes());
    let mut dst = raw_off + 32;
    for &t in temp_c {
        let raw = celsius_to_raw_u16(t, planck_r1).to_le_bytes();
        buf[dst..dst + 2].copy_from_slice(&raw);
        dst += 2;
    }

    // Record 0x20: CameraInfo (784 bytes LE)
    buf[cam_off..cam_off + 2].copy_from_slice(&[0x02, 0x00]); // LE marker
    buf[cam_off + 32..cam_off + 36].copy_from_slice(&DEFAULT_EMISSIVITY.to_le_bytes());
    buf[cam_off + 36..cam_off + 40].copy_from_slice(&DEFAULT_DISTANCE_M.to_le_bytes());
    buf[cam_off + 40..cam_off + 44].copy_from_slice(&DEFAULT_REFLECTED_TEMP_K.to_le_bytes());
    buf[cam_off + 44..cam_off + 48].copy_from_slice(&DEFAULT_ATMOSPHERIC_TEMP_K.to_le_bytes());
    buf[cam_off + 88..cam_off + 92].copy_from_slice(&planck_r1.to_le_bytes());
    buf[cam_off + 92..cam_off + 96].copy_from_slice(&PLANCK_B.to_le_bytes());
    buf[cam_off + 96..cam_off + 100].copy_from_slice(&PLANCK_F.to_le_bytes());

    let model_bytes = camera_model.as_bytes();
    let copy_len = model_bytes.len().min(31);
    buf[cam_off + 212..cam_off + 212 + copy_len].copy_from_slice(&model_bytes[..copy_len]);

    buf[cam_off + 776..cam_off + 780].copy_from_slice(&PLANCK_O.to_le_bytes());
    buf[cam_off + 780..cam_off + 784].copy_from_slice(&PLANCK_R2.to_le_bytes());

    Ok(buf)
}

fn is_c5_hud_pixel(nx: f32, ny: f32) -> bool {
    // Left temperature scale bar & min/max labels
    if nx < 0.145 {
        return true;
    }
    // Top-right FLIR watermark
    if nx > 0.79 && ny < 0.12 {
        return true;
    }
    // Bottom-right menu button ("...")
    if nx > 0.81 && ny > 0.85 {
        return true;
    }
    false
}

/// Temporally averages 1..=16 grayscale UVC frames, validates that the stream is not
/// colorized (Iron/MSX/spots), masks optional FLIR C5 HUD regions, maps luma linearly onto
/// `[t_min_c, t_max_c]`, and encodes a standard radiometric `.fff` buffer.
pub fn build_calibrated_uvc_fff(
    frames_encoded: &[Vec<u8>],
    cfg: &UvcCalibrationConfig,
) -> Result<UvcCaptureOutput, CoreError> {
    if frames_encoded.is_empty() || frames_encoded.len() > MAX_UVC_FRAMES {
        return Err(CoreError::InvalidFff(format!(
            "expected 1..={MAX_UVC_FRAMES} UVC frames, got {}",
            frames_encoded.len()
        )));
    }
    if !cfg.t_min_c.is_finite()
        || !cfg.t_max_c.is_finite()
        || cfg.t_max_c < cfg.t_min_c + 0.5
        || cfg.t_min_c < -40.0
        || cfg.t_max_c > 500.0
    {
        return Err(CoreError::InvalidFff(
            "UVC scale range must be finite within -40..500 °C with max >= min + 0.5 °C".into(),
        ));
    }
    if cfg.target_width == 0
        || cfg.target_height == 0
        || !thermal_dims_within_limit(cfg.target_width, cfg.target_height)
    {
        return Err(CoreError::InvalidFff("invalid target thermal dimensions".into()));
    }

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_UVC_DIM);
    limits.max_image_height = Some(MAX_UVC_DIM);
    limits.max_alloc = Some(64 * 1024 * 1024);

    let mut src_w = 0usize;
    let mut src_h = 0usize;
    let mut luma_sum: Vec<f64> = Vec::new();

    for (idx, raw_bytes) in frames_encoded.iter().enumerate() {
        if raw_bytes.len() as u64 > MAX_CAPTURE_BYTES {
            return Err(CoreError::InvalidFff("UVC frame exceeds size limit".into()));
        }
        let mut reader = ImageReader::new(Cursor::new(raw_bytes)).with_guessed_format()?;
        reader.limits(limits.clone());
        let rgb = reader.decode()?.to_rgb8();
        let (w, h) = (rgb.width() as usize, rgb.height() as usize);
        if w < 16 || h < 16 {
            return Err(CoreError::InvalidFff("UVC frame resolution is too small".into()));
        }
        if idx == 0 {
            src_w = w;
            src_h = h;
            luma_sum.resize(w * h, 0.0);
        } else if w != src_w || h != src_h {
            return Err(CoreError::InvalidFff(
                "UVC burst frames have inconsistent dimensions".into(),
            ));
        }

        // Validate grayscale/White-Hot palette on interior pixels (excluding HUD margins). Every
        // frame is checked: the palette or spots can change during a burst.
        let x0 = (w as f32 * 0.18) as usize;
        let x1 = (w as f32 * 0.78) as usize;
        let y0 = (h as f32 * 0.15) as usize;
        let y1 = (h as f32 * 0.82) as usize;
        let mut checked = 0usize;
        let mut colored = 0usize;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = rgb.get_pixel(x as u32, y as u32).0;
                let max_c = p[0].max(p[1]).max(p[2]);
                let min_c = p[0].min(p[1]).min(p[2]);
                checked += 1;
                if max_c - min_c > 22 {
                    colored += 1;
                }
            }
        }
        if checked > 0 && (colored as f64 / checked as f64) > 0.12 {
            return Err(CoreError::InvalidFff(
                "Camera video is colorized (palette, MSX, or colored spots active). On your FLIR C5, set Image Mode → Thermal only, Palette → Gray (White Hot), and Measurements → Off before taking a calibrated UVC capture."
                    .into(),
            ));
        }

        for (i, px) in rgb.pixels().enumerate() {
            let y_val = 0.299 * px.0[0] as f64 + 0.587 * px.0[1] as f64 + 0.114 * px.0[2] as f64;
            luma_sum[i] += y_val;
        }
    }

    let n_frames = frames_encoded.len() as f64;
    let tw = cfg.target_width;
    let th = cfg.target_height;
    let span = (cfg.t_max_c - cfg.t_min_c) as f64;

    let mut temp_c = vec![f32::NAN; tw * th];
    let mut valid_bins = 0usize;
    let mut low_clipped = 0usize;
    let mut high_clipped = 0usize;

    for ty in 0..th {
        let sy0 = (ty * src_h) / th;
        let sy1 = (((ty + 1) * src_h) / th).max(sy0 + 1).min(src_h);
        for tx in 0..tw {
            let sx0 = (tx * src_w) / tw;
            let sx1 = (((tx + 1) * src_w) / tw).max(sx0 + 1).min(src_w);

            let mut total_px = 0usize;
            let mut unmasked_px = 0usize;
            let mut bin_sum = 0.0f64;

            for sy in sy0..sy1 {
                let ny = (sy as f32 + 0.5) / src_h as f32;
                for sx in sx0..sx1 {
                    total_px += 1;
                    let nx = (sx as f32 + 0.5) / src_w as f32;
                    if cfg.mask_flir_c5_hud && is_c5_hud_pixel(nx, ny) {
                        continue;
                    }
                    unmasked_px += 1;
                    bin_sum += luma_sum[sy * src_w + sx] / n_frames;
                }
            }

            if unmasked_px == 0 || unmasked_px * 2 < total_px {
                temp_c[ty * tw + tx] = f32::NAN;
                continue;
            }
            let luma_avg = bin_sum / unmasked_px as f64;
            let t = cfg.t_min_c as f64 + (luma_avg / 255.0) * span;
            temp_c[ty * tw + tx] = t as f32;
            valid_bins += 1;
            if luma_avg <= 1.0 {
                low_clipped += 1;
            } else if luma_avg >= 254.0 {
                high_clipped += 1;
            }
        }
    }

    let scale = CalibratedScale {
        min_c: cfg.t_min_c,
        max_c: cfg.t_max_c,
    };
    let fff_bytes = encode_fff(&temp_c, tw, th, UVC_CALIBRATED_CAMERA_MODEL, Some(scale))?;
    let denom = valid_bins.max(1) as f32;
    Ok(UvcCaptureOutput {
        fff_bytes,
        width: tw,
        height: th,
        frames_averaged: frames_encoded.len(),
        clipped_low_pct: (low_clipped as f32 / denom) * 100.0,
        clipped_high_pct: (high_clipped as f32 / denom) * 100.0,
        clipped_high_px: high_clipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flir::decode_flir_rjpeg_bytes;
    use image::{ImageFormat, Rgb, RgbImage};

    fn encode_png(img: &RgbImage) -> Vec<u8> {
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
            .unwrap();
        buf
    }

    #[test]
    fn fff_planck_roundtrip_preserves_temperatures_and_nan_hud_mask() {
        let (w, h) = (160usize, 120usize);
        let mut temps = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                if x < 20 {
                    temps[y * w + x] = f32::NAN;
                } else {
                    temps[y * w + x] = 20.0 + ((x + y) as f32 / (w + h) as f32) * 65.0;
                }
            }
        }

        let fff = encode_calibrated_fff_bytes(&temps, w, h, "FLIR C5 (UVC Calibrated)").unwrap();
        let decoded = decode_flir_rjpeg_bytes(&fff, "uvc.fff".into(), None).unwrap();
        assert_eq!(decoded.thermal_width, w);
        assert_eq!(decoded.thermal_height, h);
        assert_eq!(decoded.calibration.camera_model, "FLIR C5 (UVC Calibrated)");

        for i in 0..temps.len() {
            if temps[i].is_nan() {
                assert!(decoded.temp_c[i].is_nan(), "expected NaN at {i}");
            } else {
                let err = (decoded.temp_c[i] - temps[i]).abs();
                assert!(err < 0.02, "temp mismatch at {i}: got {} expected {}", decoded.temp_c[i], temps[i]);
            }
        }
    }

    #[test]
    fn uvc_rejects_colorized_iron_frame() {
        let mut img = RgbImage::new(320, 240);
        for px in img.pixels_mut() {
            *px = Rgb([235, 110, 25]); // Iron palette orange
        }
        let png = encode_png(&img);
        let err = build_calibrated_uvc_fff(&[png], &UvcCalibrationConfig::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("Palette"), "unexpected error: {err}");
    }

    #[test]
    fn uvc_averages_grayscale_burst_and_masks_c5_hud() {
        let (w, h) = (320u32, 240u32);
        let mut frames = Vec::new();
        // 4 frames with alternating +/- 4 luma noise around 102 (40% of 20..70C = 40C)
        // and a hot spot at center (luma 204 => 60C), plus bright fake HUD in masked corners.
        for f in 0..4i16 {
            let delta = if f % 2 == 0 { 4 } else { -4 };
            let mut img = RgbImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let in_hot = (x as i32 - 160).abs() <= 10 && (y as i32 - 120).abs() <= 10;
                    let base = if in_hot { 204 } else { 102 };
                    let v = (base + delta).clamp(0, 255) as u8;
                    img.put_pixel(x, y, Rgb([v, v, v]));
                }
            }
            // Paint bright fake HUD in left bar and top-right FLIR logo
            for y in 0..h {
                for x in 0..35 {
                    img.put_pixel(x, y, Rgb([255, 255, 255]));
                }
            }
            for y in 0..24 {
                for x in 265..w {
                    img.put_pixel(x, y, Rgb([255, 255, 255]));
                }
            }
            frames.push(encode_png(&img));
        }

        let cfg = UvcCalibrationConfig {
            t_min_c: 20.0,
            t_max_c: 70.0,
            mask_flir_c5_hud: true,
            target_width: 160,
            target_height: 120,
        };
        let out = build_calibrated_uvc_fff(&frames, &cfg).unwrap();
        let decoded = decode_flir_rjpeg_bytes(&out.fff_bytes, "burst.fff".into(), None).unwrap();

        // HUD left bar pixel (x=5, y=60) must be NaN
        assert!(decoded.temp_c[60 * 160 + 5].is_nan());
        // Top-right FLIR logo (x=150, y=5) must be NaN
        assert!(decoded.temp_c[5 * 160 + 150].is_nan());
        // Background (x=80, y=20) should average out noise to ~40.0 C
        let bg = decoded.temp_c[20 * 160 + 80];
        assert!((bg - 40.0).abs() < 0.2, "expected ~40.0 C, got {bg}");
        // Hot center (x=80, y=60) should be ~60.0 C
        let hot = decoded.temp_c[60 * 160 + 80];
        assert!((hot - 60.0).abs() < 0.2, "expected ~60.0 C, got {hot}");
    }
}
