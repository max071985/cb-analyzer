use crate::error::CoreError;
use image::{ImageFormat, Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// Radiometric calibration constants extracted from FLIR FFF record `0x20`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraCalibration {
    pub camera_model: String,
    pub emissivity: f32,
    pub object_distance_m: f32,
    pub reflected_temp_k: f32,
    pub atmospheric_temp_k: f32,
    pub planck_r1: f32,
    pub planck_b: f32,
    pub planck_f: f32,
    pub planck_o: i32,
    pub planck_r2: f32,
}

/// Picture-in-Picture / optical alignment metadata from FLIR FFF record `0x2A`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipInfo {
    pub real2ir: f32,
    pub offset_x: i16,
    pub offset_y: i16,
    pub crop_x1: i16,
    pub crop_x2: i16,
    pub crop_y1: i16,
    pub crop_y2: i16,
}

/// Decoded radiometric thermal matrix paired with its clean visible RGB frame.
#[derive(Debug, Clone)]
pub struct ThermalFrame {
    pub source_name: String,
    pub timestamp: Option<String>,
    pub thermal_width: usize,
    pub thermal_height: usize,
    /// Row-major temperatures in °C (`thermal_width * thermal_height`).
    pub temp_c: Vec<f32>,
    /// Clean HUD-free visible RGB image (`640x480` on FLIR C5).
    pub visual_rgb: RgbImage,
    pub calibration: CameraCalibration,
    pub pip: PipInfo,
}

/// Sensor-agnostic capture source trait.
pub trait CaptureSource {
    fn capture(&self) -> Result<ThermalFrame, CoreError>;
}

/// Reads a saved FLIR radiometric JPEG (`.jpg`) from disk.
#[derive(Debug, Clone)]
pub struct FlirRjpegSource {
    pub path: PathBuf,
    pub emissivity_override: Option<f32>,
}

impl FlirRjpegSource {
    pub fn new(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
            emissivity_override: None,
        }
    }

    pub fn with_emissivity(mut self, emissivity: f32) -> Self {
        self.emissivity_override = Some(emissivity);
        self
    }
}

impl CaptureSource for FlirRjpegSource {
    fn capture(&self) -> Result<ThermalFrame, CoreError> {
        let bytes = std::fs::read(&self.path)?;
        let name = self
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("capture.jpg")
            .to_string();
        decode_flir_rjpeg_bytes(&bytes, name, self.emissivity_override)
    }
}

impl ThermalFrame {
    /// Returns `(min, max, median, p95)` temperatures in °C.
    pub fn summary_stats(&self) -> (f32, f32, f32, f32) {
        let mut vals: Vec<f32> = self.temp_c.iter().copied().filter(|v| v.is_finite()).collect();
        if vals.is_empty() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        vals.sort_by(|a, b| a.total_cmp(b));
        let min = vals[0];
        let max = vals[vals.len() - 1];
        let median = vals[vals.len() / 2];
        let p95 = vals[((vals.len() as f32) * 0.95).min((vals.len() - 1) as f32) as usize];
        (min, max, median, p95)
    }

    /// Computes `(tx0, ty0, tw, th)` in visible RGB pixel coordinates corresponding
    /// to the `thermal_width x thermal_height` thermal FOV.
    pub fn thermal_fov_in_vis(&self, parallax_offset: (f32, f32)) -> (f64, f64, f64, f64) {
        let vis_w = self.visual_rgb.width() as f64;
        let vis_h = self.visual_rgb.height() as f64;
        let r2ir = if self.pip.real2ir > 0.1 {
            self.pip.real2ir as f64
        } else {
            1.0
        };
        let tw = vis_w / r2ir;
        let th = vis_h / r2ir;
        let tx0 = (vis_w - tw) * 0.5 + self.pip.offset_x as f64 + parallax_offset.0 as f64;
        let ty0 = (vis_h - th) * 0.5 + self.pip.offset_y as f64 + parallax_offset.1 as f64;
        (tx0, ty0, tw, th)
    }

    /// Crops and bilinearly resamples `visual_rgb` into the exact thermal FOV at `out_w x out_h`.
    pub fn extract_thermal_fov_rgb(
        &self,
        parallax_offset: (f32, f32),
        out_w: u32,
        out_h: u32,
    ) -> RgbImage {
        let (tx0, ty0, tw, th) = self.thermal_fov_in_vis(parallax_offset);
        let mut out = RgbImage::new(out_w, out_h);
        for y in 0..out_h {
            let sy = ty0 + ((y as f64 + 0.5) / out_h as f64) * th - 0.5;
            for x in 0..out_w {
                let sx = tx0 + ((x as f64 + 0.5) / out_w as f64) * tw - 0.5;
                let px = sample_rgb_bilinear(&self.visual_rgb, sx, sy);
                out.put_pixel(x, y, px);
            }
        }
        out
    }
}

pub(crate) fn sample_rgb_bilinear(img: &RgbImage, x: f64, y: f64) -> Rgb<u8> {
    let w = img.width() as isize;
    let h = img.height() as isize;
    if w == 0 || h == 0 || !x.is_finite() || !y.is_finite() {
        return Rgb([0, 0, 0]);
    }
    let x0 = x.floor() as isize;
    let y0 = y.floor() as isize;
    if x0 < 0 || y0 < 0 || x0 + 1 >= w || y0 + 1 >= h {
        if x0 >= 0 && y0 >= 0 && x0 < w && y0 < h {
            return *img.get_pixel(x0 as u32, y0 as u32);
        }
        return Rgb([0, 0, 0]);
    }
    let fx = x - x0 as f64;
    let fy = y - y0 as f64;
    let p00 = img.get_pixel(x0 as u32, y0 as u32).0;
    let p10 = img.get_pixel((x0 + 1) as u32, y0 as u32).0;
    let p01 = img.get_pixel(x0 as u32, (y0 + 1) as u32).0;
    let p11 = img.get_pixel((x0 + 1) as u32, (y0 + 1) as u32).0;
    let mut rgb = [0u8; 3];
    for c in 0..3 {
        let v0 = p00[c] as f64 * (1.0 - fx) + p10[c] as f64 * fx;
        let v1 = p01[c] as f64 * (1.0 - fx) + p11[c] as f64 * fx;
        let v = v0 * (1.0 - fy) + v1 * fy;
        rgb[c] = v.round().clamp(0.0, 255.0) as u8;
    }
    Rgb(rgb)
}

/// Parses a FLIR radiometric JPEG buffer into a `ThermalFrame`.
pub fn decode_flir_rjpeg_bytes(
    data: &[u8],
    source_name: String,
    emissivity_override: Option<f32>,
) -> Result<ThermalFrame, CoreError> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(CoreError::InvalidJpeg("missing SOI marker".into()));
    }

    let mut pos = 2usize;
    let mut flir_chunks: Vec<(u8, &[u8])> = Vec::new();
    while pos + 4 <= data.len() {
        if data[pos] != 0xFF {
            return Err(CoreError::InvalidJpeg(format!(
                "expected 0xFF marker at offset {pos}"
            )));
        }
        let marker = data[pos + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        // Standalone markers without length
        if marker == 0x00 || (0xD0..=0xD7).contains(&marker) {
            pos += 2;
            continue;
        }
        let seg_len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        if seg_len < 2 || pos + 2 + seg_len > data.len() {
            return Err(CoreError::InvalidJpeg(format!(
                "invalid segment length {seg_len} at offset {pos}"
            )));
        }
        let payload = &data[pos + 4..pos + 2 + seg_len];
        if marker == 0xE1 && payload.len() > 8 && payload.starts_with(b"FLIR\0") {
            let chunk_idx = payload[6];
            flir_chunks.push((chunk_idx, &payload[8..]));
        }
        pos += 2 + seg_len;
    }

    if flir_chunks.is_empty() {
        return Err(CoreError::InvalidFff("no FLIR APP1 segments found".into()));
    }
    flir_chunks.sort_by_key(|(idx, _)| *idx);
    let total_len: usize = flir_chunks.iter().map(|(_, p)| p.len()).sum();
    let mut fff = Vec::with_capacity(total_len);
    for (_, chunk) in flir_chunks {
        fff.extend_from_slice(chunk);
    }

    if fff.len() < 64 || &fff[0..4] != b"FFF\0" {
        return Err(CoreError::InvalidFff("missing FFF magic header".into()));
    }

    let idx_off = u32::from_be_bytes([fff[24], fff[25], fff[26], fff[27]]) as usize;
    let idx_cnt = u32::from_be_bytes([fff[28], fff[29], fff[30], fff[31]]) as usize;
    if idx_off + idx_cnt * 32 > fff.len() {
        return Err(CoreError::InvalidFff("FFF index table out of bounds".into()));
    }

    let mut raw_slice: Option<&[u8]> = None;
    let mut vis_slice: Option<&[u8]> = None;
    let mut cam_slice: Option<&[u8]> = None;
    let mut pip_slice: Option<&[u8]> = None;

    for i in 0..idx_cnt {
        let off = idx_off + i * 32;
        let rtype = u16::from_be_bytes([fff[off], fff[off + 1]]);
        let doff = u32::from_be_bytes([fff[off + 12], fff[off + 13], fff[off + 14], fff[off + 15]])
            as usize;
        let dlen = u32::from_be_bytes([fff[off + 16], fff[off + 17], fff[off + 18], fff[off + 19]])
            as usize;
        if rtype == 0 || dlen == 0 {
            continue;
        }
        if doff + dlen > fff.len() {
            return Err(CoreError::InvalidFff(format!(
                "record 0x{rtype:02x} out of bounds"
            )));
        }
        let rec = &fff[doff..doff + dlen];
        match rtype {
            0x01 => raw_slice = Some(rec),
            0x0E => vis_slice = Some(rec),
            0x20 => cam_slice = Some(rec),
            0x2A => pip_slice = Some(rec),
            _ => {}
        }
    }

    let raw_rec = raw_slice.ok_or(CoreError::MissingFffRecord(0x01))?;
    let vis_rec = vis_slice.ok_or(CoreError::MissingFffRecord(0x0E))?;
    let cam_rec = cam_slice.ok_or(CoreError::MissingFffRecord(0x20))?;

    let calibration = parse_camera_info(cam_rec)?;
    let pip = match pip_slice {
        Some(p) => parse_pip_info(p)?,
        None => PipInfo {
            real2ir: 1.0,
            offset_x: 0,
            offset_y: 0,
            crop_x1: 0,
            crop_x2: 0,
            crop_y1: 0,
            crop_y2: 0,
        },
    };

    if raw_rec.len() <= 32 || vis_rec.len() <= 32 {
        return Err(CoreError::InvalidFff("truncated image record header".into()));
    }

    let raw_w = u16::from_le_bytes([raw_rec[2], raw_rec[3]]) as usize;
    let raw_h = u16::from_le_bytes([raw_rec[4], raw_rec[5]]) as usize;
    let raw_png = &raw_rec[32..];
    let (decoded_w, decoded_h, raw_u16) = decode_flir_16bit_png(raw_png)?;
    let thermal_width = if raw_w > 0 { raw_w } else { decoded_w };
    let thermal_height = if raw_h > 0 { raw_h } else { decoded_h };
    if raw_u16.len() != thermal_width * thermal_height {
        return Err(CoreError::InvalidFff(format!(
            "thermal pixel count mismatch: got {} expected {}",
            raw_u16.len(),
            thermal_width * thermal_height
        )));
    }

    let temp_c = raw_to_celsius(&raw_u16, &calibration, emissivity_override);
    let visual_rgb =
        image::load_from_memory_with_format(&vis_rec[32..], ImageFormat::Jpeg)?.to_rgb8();
    let timestamp = extract_exif_timestamp(&data[..data.len().min(8192)]);

    Ok(ThermalFrame {
        source_name,
        timestamp,
        thermal_width,
        thermal_height,
        temp_c,
        visual_rgb,
        calibration,
        pip,
    })
}

fn parse_camera_info(rec: &[u8]) -> Result<CameraCalibration, CoreError> {
    if rec.len() < 784 {
        return Err(CoreError::InvalidFff(
            "CameraInfo record shorter than 784 bytes".into(),
        ));
    }
    let f32_le = |off: usize| -> f32 {
        f32::from_le_bytes([rec[off], rec[off + 1], rec[off + 2], rec[off + 3]])
    };
    let i32_le = |off: usize| -> i32 {
        i32::from_le_bytes([rec[off], rec[off + 1], rec[off + 2], rec[off + 3]])
    };

    let model_slice = &rec[212..244];
    let end = model_slice
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(model_slice.len());
    let camera_model = String::from_utf8_lossy(&model_slice[..end])
        .trim()
        .to_string();

    Ok(CameraCalibration {
        camera_model,
        emissivity: f32_le(32),
        object_distance_m: f32_le(36),
        reflected_temp_k: f32_le(40),
        atmospheric_temp_k: f32_le(44),
        planck_r1: f32_le(88),
        planck_b: f32_le(92),
        planck_f: f32_le(96),
        planck_o: i32_le(776),
        planck_r2: f32_le(780),
    })
}

fn parse_pip_info(rec: &[u8]) -> Result<PipInfo, CoreError> {
    if rec.len() < 16 {
        return Err(CoreError::InvalidFff(
            "PiPInfo record shorter than 16 bytes".into(),
        ));
    }
    let i16_le = |off: usize| -> i16 { i16::from_le_bytes([rec[off], rec[off + 1]]) };
    Ok(PipInfo {
        real2ir: f32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]),
        offset_x: i16_le(4),
        offset_y: i16_le(6),
        crop_x1: i16_le(8),
        crop_x2: i16_le(10),
        crop_y1: i16_le(12),
        crop_y2: i16_le(14),
    })
}

fn decode_flir_16bit_png(png_bytes: &[u8]) -> Result<(usize, usize, Vec<u16>), CoreError> {
    let decoder = png::Decoder::new(Cursor::new(png_bytes));
    let mut reader = decoder
        .read_info()
        .map_err(|e| CoreError::PngDecode(e.to_string()))?;
    let mut buf = vec![0u8; reader.output_buffer_size().ok_or_else(|| {
        CoreError::PngDecode("missing output buffer size".into())
    })?];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| CoreError::PngDecode(e.to_string()))?;
    let bytes = &buf[..info.buffer_size()];
    if info.bit_depth != png::BitDepth::Sixteen || bytes.len() % 2 != 0 {
        return Err(CoreError::PngDecode(format!(
            "unexpected FLIR PNG format: {:?} {:?}",
            info.color_type, info.bit_depth
        )));
    }
    // FLIR packs little-endian 16-bit sensor values inside a big-endian 16-bit PNG stream.
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        out.push(u16::from_le_bytes(*pair));
    }
    Ok((info.width as usize, info.height as usize, out))
}

fn raw_to_celsius(raw: &[u16], cal: &CameraCalibration, emiss_override: Option<f32>) -> Vec<f32> {
    let emiss = emiss_override.unwrap_or(cal.emissivity).clamp(0.05, 1.0) as f64;
    let r1 = cal.planck_r1 as f64;
    let r2 = cal.planck_r2 as f64;
    let b = cal.planck_b as f64;
    let f = cal.planck_f as f64;
    let o = cal.planck_o as f64;
    let refl_k = if cal.reflected_temp_k > 100.0 {
        cal.reflected_temp_k as f64
    } else {
        293.15
    };

    let raw_refl = r1 / (r2 * ((b / refl_k).exp() - f)) - o;
    raw.iter()
        .map(|&v| {
            let raw_obj = (v as f64 - (1.0 - emiss) * raw_refl) / emiss;
            let inner = r1 / (r2 * (raw_obj + o)) + f;
            if inner > 0.0 {
                (b / inner.ln() - 273.15) as f32
            } else {
                f32::NAN
            }
        })
        .collect()
}

fn extract_exif_timestamp(header: &[u8]) -> Option<String> {
    // Match "YYYY:MM:DD HH:MM:SS" (19 bytes)
    if header.len() < 19 {
        return None;
    }
    for w in header.windows(19) {
        if w[0] == b'2'
            && w[1] == b'0'
            && w[2].is_ascii_digit()
            && w[3].is_ascii_digit()
            && w[4] == b':'
            && w[5].is_ascii_digit()
            && w[6].is_ascii_digit()
            && w[7] == b':'
            && w[8].is_ascii_digit()
            && w[9].is_ascii_digit()
            && w[10] == b' '
            && w[11].is_ascii_digit()
            && w[12].is_ascii_digit()
            && w[13] == b':'
            && w[14].is_ascii_digit()
            && w[15].is_ascii_digit()
            && w[16] == b':'
            && w[17].is_ascii_digit()
            && w[18].is_ascii_digit()
        {
            return String::from_utf8(w.to_vec()).ok();
        }
    }
    None
}
