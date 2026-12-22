use crate::error::CoreError;
use crate::uvc::UVC_CALIBRATED_CAMERA_MODEL;
use image::{ImageFormat, ImageReader, Limits, Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

/// Maximum size of a single radiometric capture file (`.jpg` or `.fff`) read into memory.
pub const MAX_CAPTURE_BYTES: u64 = 64 * 1024 * 1024;
/// Largest thermal matrix accepted, in either orientation: the biggest microbolometers are about
/// 1280x1024, and comparing much larger (crafted) files takes minutes.
const MAX_THERMAL_LONG: usize = 1280;
const MAX_THERMAL_SHORT: usize = 1024;
const MAX_VISUAL_DIM: usize = 8192;

pub(crate) fn thermal_dims_within_limit(w: usize, h: usize) -> bool {
    w.max(h) <= MAX_THERMAL_LONG && w.min(h) <= MAX_THERMAL_SHORT
}

/// Reads a capture file from disk with a strict `MAX_CAPTURE_BYTES` size cap.
pub fn read_capture_file(path: &Path) -> Result<Vec<u8>, CoreError> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(CoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "capture path is not a regular file",
        )));
    }
    if meta.len() > MAX_CAPTURE_BYTES {
        return Err(CoreError::InvalidFff("capture file exceeds 64 MiB limit".into()));
    }
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::with_capacity((meta.len() as usize).min(1024 * 1024));
    file.take(MAX_CAPTURE_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_CAPTURE_BYTES {
        return Err(CoreError::InvalidFff("capture file exceeds 64 MiB limit".into()));
    }
    Ok(buf)
}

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
        let bytes = read_capture_file(&self.path)?;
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
    /// False when the file held no visible photo and `visual_rgb` was synthesized from the
    /// temperatures, so matching pictures says nothing about which board or side this is.
    pub fn has_visible_photo(&self) -> bool {
        self.visual_rgb
            != synthesize_thermal_visual(&self.temp_c, self.thermal_width, self.thermal_height)
    }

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
        let r2ir = if self.pip.real2ir.is_finite() && self.pip.real2ir > 0.1 {
            self.pip.real2ir as f64
        } else {
            1.0
        };
        let tw = vis_w / r2ir;
        let vis_ar = vis_w / vis_h.max(1.0);
        let thm_ar = self.thermal_width as f64 / self.thermal_height.max(1) as f64;
        let th = if (vis_ar - thm_ar).abs() <= 0.02 {
            vis_h / r2ir
        } else {
            tw * (self.thermal_height as f64 / self.thermal_width.max(1) as f64)
        };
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

/// Parses a FLIR radiometric JPEG or standalone `.fff` buffer into a `ThermalFrame`.
pub fn decode_flir_rjpeg_bytes(
    data: &[u8],
    source_name: String,
    emissivity_override: Option<f32>,
) -> Result<ThermalFrame, CoreError> {
    if data.len() as u64 > MAX_CAPTURE_BYTES {
        return Err(CoreError::InvalidFff("capture file exceeds 64 MiB limit".into()));
    }
    if data.len() >= 64 && &data[0..4] == b"FFF\0" {
        return parse_fff_container(data, data, None, source_name, emissivity_override);
    }

    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(CoreError::InvalidJpeg("missing SOI marker".into()));
    }

    let mut pos = 2usize;
    let mut flir_chunks: Vec<(u8, usize, &[u8])> = Vec::new();
    let mut exif_payload: Option<&[u8]> = None;

    while pos < data.len() {
        if data[pos] != 0xFF {
            return Err(CoreError::InvalidJpeg(format!(
                "expected 0xFF marker at offset {pos}"
            )));
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            break;
        }
        let marker = data[pos];
        pos += 1;
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        // Standalone markers without length
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if pos + 2 > data.len() {
            return Err(CoreError::InvalidJpeg(format!(
                "truncated segment length at offset {pos}"
            )));
        }
        let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > data.len() {
            return Err(CoreError::InvalidJpeg(format!(
                "invalid segment length {seg_len} at offset {pos}"
            )));
        }
        let payload = &data[pos + 2..pos + seg_len];
        if marker == 0xE1 {
            if payload.len() > 8 && payload.starts_with(b"FLIR\0") {
                let order = flir_chunks.len();
                flir_chunks.push((payload[6], order, &payload[8..]));
            } else if exif_payload.is_none() && payload.starts_with(b"Exif\0\0") {
                exif_payload = Some(payload);
            }
        }
        pos += seg_len;
    }

    let fff_buf: Vec<u8> = if !flir_chunks.is_empty() {
        assemble_flir_chunks(flir_chunks)
    } else if let Some(found) = find_secondary_fff(&data[pos.min(data.len())..]) {
        found
    } else {
        return Err(CoreError::InvalidFff(missing_fff_reason(exif_payload)));
    };

    parse_fff_container(
        &fff_buf,
        data,
        exif_payload,
        source_name,
        emissivity_override,
    )
}

fn assemble_flir_chunks(mut chunks: Vec<(u8, usize, &[u8])>) -> Vec<u8> {
    chunks.sort_by_key(|(idx, order, _)| (*idx, *order));
    let total_len: usize = chunks.iter().map(|(_, _, p)| p.len()).sum();
    let mut fff = Vec::with_capacity(total_len);
    for (_, _, chunk) in chunks {
        fff.extend_from_slice(chunk);
    }
    fff
}

fn find_secondary_fff(tail: &[u8]) -> Option<Vec<u8>> {
    // 1. Secondary JPEG APP1 FLIR\0 segments (e.g. MPF multi-picture streams)
    let mut sec_chunks: Vec<(u8, usize, &[u8])> = Vec::new();
    let mut i = 0usize;
    while i + 12 <= tail.len() {
        if tail[i] == 0xFF && tail[i + 1] == 0xE1 {
            let seg_len = u16::from_be_bytes([tail[i + 2], tail[i + 3]]) as usize;
            if seg_len >= 10 && i + 2 + seg_len <= tail.len() {
                let payload = &tail[i + 4..i + 2 + seg_len];
                if payload.starts_with(b"FLIR\0") {
                    let order = sec_chunks.len();
                    sec_chunks.push((payload[6], order, &payload[8..]));
                    i += 2 + seg_len;
                    continue;
                }
            }
        }
        i += 1;
    }
    if !sec_chunks.is_empty() {
        let fff = assemble_flir_chunks(sec_chunks);
        if fff.len() >= 64 && &fff[0..4] == b"FFF\0" {
            return Some(fff);
        }
    }

    // 2. Embedded FFF\0 container in trailer
    for (offset, win) in tail.windows(4).enumerate() {
        if win == b"FFF\0" {
            let cand = &tail[offset..];
            if cand.len() >= 64 && detect_fff_table(cand).is_some() {
                return Some(cand.to_vec());
            }
        }
    }
    None
}

fn valid_fff_table(idx_off: usize, idx_cnt: usize, len: usize) -> bool {
    idx_cnt > 0
        && idx_off >= 64
        && idx_cnt
            .checked_mul(32)
            .and_then(|sz| idx_off.checked_add(sz))
            .is_some_and(|end| end <= len)
}

pub(crate) fn detect_fff_table(fff: &[u8]) -> Option<(usize, usize, bool)> {
    if fff.len() < 64 || &fff[0..4] != b"FFF\0" {
        return None;
    }
    let off_be = u32::from_be_bytes([fff[24], fff[25], fff[26], fff[27]]) as usize;
    let cnt_be = u32::from_be_bytes([fff[28], fff[29], fff[30], fff[31]]) as usize;
    if valid_fff_table(off_be, cnt_be, fff.len()) {
        return Some((off_be, cnt_be, true));
    }
    let off_le = u32::from_le_bytes([fff[24], fff[25], fff[26], fff[27]]) as usize;
    let cnt_le = u32::from_le_bytes([fff[28], fff[29], fff[30], fff[31]]) as usize;
    if valid_fff_table(off_le, cnt_le, fff.len()) {
        return Some((off_le, cnt_le, false));
    }
    None
}

fn parse_fff_container(
    fff: &[u8],
    full_data: &[u8],
    exif_payload: Option<&[u8]>,
    source_name: String,
    emissivity_override: Option<f32>,
) -> Result<ThermalFrame, CoreError> {
    if fff.len() < 64 || &fff[0..4] != b"FFF\0" {
        return Err(CoreError::InvalidFff("missing FFF magic header".into()));
    }
    let (idx_off, idx_cnt, fff_be) = detect_fff_table(fff)
        .ok_or_else(|| CoreError::InvalidFff("FFF index table out of bounds".into()))?;

    let rd_u16 = |b: &[u8]| -> u16 {
        if fff_be {
            u16::from_be_bytes([b[0], b[1]])
        } else {
            u16::from_le_bytes([b[0], b[1]])
        }
    };
    let rd_u32 = |b: &[u8]| -> usize {
        if fff_be {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize
        } else {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
        }
    };

    let mut raw_slice: Option<&[u8]> = None;
    let mut vis_slice: Option<&[u8]> = None;
    let mut cam_slice: Option<&[u8]> = None;
    let mut pip_slice: Option<&[u8]> = None;

    for i in 0..idx_cnt {
        let off = idx_off + i * 32;
        let rtype = rd_u16(&fff[off..off + 2]);
        let doff = rd_u32(&fff[off + 12..off + 16]);
        let dlen = rd_u32(&fff[off + 16..off + 20]);
        if rtype == 0 || dlen == 0 {
            continue;
        }
        let end = doff.checked_add(dlen).ok_or_else(|| {
            CoreError::InvalidFff(format!("record 0x{rtype:02x} offset overflow"))
        })?;
        if end > fff.len() {
            return Err(CoreError::InvalidFff(format!(
                "record 0x{rtype:02x} out of bounds"
            )));
        }
        let rec = &fff[doff..end];
        match rtype {
            0x01 => raw_slice = Some(rec),
            0x0E => vis_slice = Some(rec),
            0x20 => cam_slice = Some(rec),
            0x2A => pip_slice = Some(rec),
            _ => {}
        }
    }

    let raw_rec = raw_slice.ok_or(CoreError::MissingFffRecord(0x01))?;
    let cam_rec = cam_slice.ok_or(CoreError::MissingFffRecord(0x20))?;

    let calibration = parse_camera_info(cam_rec)?;
    // Calibrated video temperatures are already final: an emissivity override must not rescale them.
    let emissivity_override = if calibration.camera_model == UVC_CALIBRATED_CAMERA_MODEL {
        None
    } else {
        emissivity_override
    };
    let mut pip = match pip_slice {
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

    if raw_rec.len() <= 32 {
        return Err(CoreError::InvalidFff("truncated thermal RawData record".into()));
    }

    let raw_be = raw_rec[0..2] == [0x00, 0x02];
    let raw_w = if raw_be {
        u16::from_be_bytes([raw_rec[2], raw_rec[3]])
    } else {
        u16::from_le_bytes([raw_rec[2], raw_rec[3]])
    } as usize;
    let raw_h = if raw_be {
        u16::from_be_bytes([raw_rec[4], raw_rec[5]])
    } else {
        u16::from_le_bytes([raw_rec[4], raw_rec[5]])
    } as usize;
    if !thermal_dims_within_limit(raw_w, raw_h) {
        return Err(CoreError::InvalidFff(format!(
            "thermal image {raw_w}x{raw_h} is larger than any supported sensor ({MAX_THERMAL_LONG}x{MAX_THERMAL_SHORT})"
        )));
    }
    let raw_data = &raw_rec[32..];

    let (decoded_w, decoded_h, raw_u16) = if raw_data.starts_with(b"\x89PNG\r\n\x1a\n") {
        decode_flir_16bit_png(raw_data, raw_be)?
    } else if raw_w > 0
        && raw_h > 0
        && raw_w
            .checked_mul(raw_h)
            .and_then(|n| n.checked_mul(2))
            .is_some_and(|need| raw_data.len() >= need)
    {
        let count = raw_w * raw_h;
        let mut out = Vec::with_capacity(count);
        for pair in raw_data[..count * 2].as_chunks::<2>().0 {
            out.push(if raw_be {
                u16::from_be_bytes(*pair)
            } else {
                u16::from_le_bytes(*pair)
            });
        }
        (raw_w, raw_h, out)
    } else {
        return Err(CoreError::InvalidFff(
            "unsupported or truncated thermal RawData record".into(),
        ));
    };

    // Equal pixel counts are not enough: a different shape would scramble the rows.
    if (raw_w > 0 && raw_w != decoded_w) || (raw_h > 0 && raw_h != decoded_h) {
        return Err(CoreError::InvalidFff(format!(
            "thermal header says {raw_w}x{raw_h} but the image is {decoded_w}x{decoded_h}"
        )));
    }

    let thermal_width = if raw_w > 0 { raw_w } else { decoded_w };
    let thermal_height = if raw_h > 0 { raw_h } else { decoded_h };
    if thermal_width == 0 || thermal_height == 0 || raw_u16.len() != thermal_width * thermal_height
    {
        return Err(CoreError::InvalidFff(format!(
            "thermal pixel count mismatch: got {} expected {}",
            raw_u16.len(),
            thermal_width * thermal_height
        )));
    }

    let temp_c = raw_to_celsius(&raw_u16, &calibration, emissivity_override);
    // A comparison over unreadable pixels would report a clean board. Calibrated video masks the
    // camera's on-screen overlay (about a fifth of the picture), so only a majority is rejected.
    if temp_c.iter().filter(|t| t.is_finite()).count() * 2 < temp_c.len() {
        return Err(CoreError::InvalidFff(
            "This file has no usable temperatures: most pixels cannot be converted. Use the original file straight from the camera, or take the capture again."
                .into(),
        ));
    }
    let visual_rgb = match vis_slice {
        Some(vis_rec) => decode_embedded_visual(vis_rec)?,
        None => {
            pip = PipInfo {
                real2ir: 1.0,
                offset_x: 0,
                offset_y: 0,
                crop_x1: 0,
                crop_x2: 0,
                crop_y1: 0,
                crop_y2: 0,
            };
            synthesize_thermal_visual(&temp_c, thermal_width, thermal_height)
        }
    };

    let timestamp = exif_payload
        .and_then(extract_exif_timestamp)
        .or_else(|| extract_exif_timestamp(&full_data[..full_data.len().min(65536)]));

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

fn decode_embedded_visual(vis_rec: &[u8]) -> Result<RgbImage, CoreError> {
    if vis_rec.len() <= 32 {
        return Err(CoreError::InvalidFff("truncated visual image record".into()));
    }
    let vis_be = vis_rec[0..2] == [0x00, 0x02] || vis_rec[0..2] == [0x00, 0x03];
    let vis_w = if vis_be {
        u16::from_be_bytes([vis_rec[2], vis_rec[3]])
    } else {
        u16::from_le_bytes([vis_rec[2], vis_rec[3]])
    } as usize;
    let vis_h = if vis_be {
        u16::from_be_bytes([vis_rec[4], vis_rec[5]])
    } else {
        u16::from_le_bytes([vis_rec[4], vis_rec[5]])
    } as usize;
    if vis_w > MAX_VISUAL_DIM || vis_h > MAX_VISUAL_DIM {
        return Err(CoreError::InvalidFff(format!(
            "visual dimensions {vis_w}x{vis_h} exceed {MAX_VISUAL_DIM}x{MAX_VISUAL_DIM} limit"
        )));
    }
    let vdata = &vis_rec[32..];

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_VISUAL_DIM as u32);
    limits.max_image_height = Some(MAX_VISUAL_DIM as u32);
    limits.max_alloc = Some(256 * 1024 * 1024);

    if vdata.starts_with(&[0xFF, 0xD8]) {
        let mut reader = ImageReader::with_format(Cursor::new(vdata), ImageFormat::Jpeg);
        reader.limits(limits);
        return Ok(reader.decode()?.to_rgb8());
    }
    if vdata.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut reader = ImageReader::with_format(Cursor::new(vdata), ImageFormat::Png);
        reader.limits(limits);
        return Ok(reader.decode()?.to_rgb8());
    }
    if vis_w > 0 && vis_h > 0 {
        if let Some(rgb_bytes) = vis_w.checked_mul(vis_h).and_then(|n| n.checked_mul(3))
            && vdata.len() == rgb_bytes
            && let Some(img) = RgbImage::from_raw(vis_w as u32, vis_h as u32, vdata.to_vec())
        {
            return Ok(img);
        }
        if let Some(yuyv_bytes) = vis_w.checked_mul(vis_h).and_then(|n| n.checked_mul(2))
            && vdata.len() >= yuyv_bytes
        {
            return Ok(decode_ycbcr422_rgb(
                &vdata[..yuyv_bytes],
                vis_w as u32,
                vis_h as u32,
            ));
        }
    }
    let mut reader = ImageReader::new(Cursor::new(vdata)).with_guessed_format()?;
    reader.limits(limits);
    Ok(reader.decode()?.to_rgb8())
}

fn decode_ycbcr422_rgb(data: &[u8], w: u32, h: u32) -> RgbImage {
    let mut out = RgbImage::new(w, h);
    let mut idx = 0usize;
    for y in 0..h {
        let mut x = 0u32;
        while x + 1 < w && idx + 3 < data.len() {
            let y0 = data[idx] as f32;
            let cb = data[idx + 1] as f32 - 128.0;
            let y1 = data[idx + 2] as f32;
            let cr = data[idx + 3] as f32 - 128.0;
            idx += 4;
            let conv = |yv: f32| -> Rgb<u8> {
                let r = (yv + 1.402 * cr).round().clamp(0.0, 255.0) as u8;
                let g = (yv - 0.344_136 * cb - 0.714_136 * cr)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let b = (yv + 1.772 * cb).round().clamp(0.0, 255.0) as u8;
                Rgb([r, g, b])
            };
            out.put_pixel(x, y, conv(y0));
            out.put_pixel(x + 1, y, conv(y1));
            x += 2;
        }
    }
    out
}

fn synthesize_thermal_visual(temp_c: &[f32], w: usize, h: usize) -> RgbImage {
    let scale = crate::render::recommended_render_scale(w, h);
    let out_w = (w as u32 * scale).max(1);
    let out_h = (h as u32 * scale).max(1);
    let mut vals: Vec<f32> = temp_c.iter().copied().filter(|v| v.is_finite()).collect();
    if vals.is_empty() {
        return RgbImage::new(out_w, out_h);
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let lo = vals[(vals.len() as f32 * 0.02) as usize];
    let hi = vals[((vals.len() as f32 * 0.98) as usize).min(vals.len() - 1)];
    let span = (hi - lo).max(0.5);

    let mut out = RgbImage::new(out_w, out_h);
    for y in 0..out_h {
        let sy = ((y as f32 + 0.5) / scale as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(h - 1);
        let fy = sy - y0 as f32;
        for x in 0..out_w {
            let sx = ((x as f32 + 0.5) / scale as f32 - 0.5).clamp(0.0, (w - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(w - 1);
            let fx = sx - x0 as f32;
            let v00 = temp_c[y0 * w + x0];
            let v10 = temp_c[y0 * w + x1];
            let v01 = temp_c[y1 * w + x0];
            let v11 = temp_c[y1 * w + x1];
            let t = if v00.is_finite() && v10.is_finite() && v01.is_finite() && v11.is_finite() {
                let top = v00 * (1.0 - fx) + v10 * fx;
                let bot = v01 * (1.0 - fx) + v11 * fx;
                top * (1.0 - fy) + bot * fy
            } else {
                v00
            };
            let g = if t.is_finite() {
                (((t - lo) / span) * 255.0).round().clamp(0.0, 255.0) as u8
            } else {
                0
            };
            out.put_pixel(x, y, Rgb([g, g, g]));
        }
    }
    out
}

fn missing_fff_reason(exif_payload: Option<&[u8]>) -> String {
    if let Some(cam) = exif_payload.and_then(extract_exif_camera_name) {
        if cam.to_ascii_lowercase().contains("flir") {
            return format!(
                "no FLIR radiometric data (APP1 FFF) found in this JPEG (detected camera: {cam}). It was likely re-saved, compressed, or exported without radiometric metadata — use the original unmodified file straight from the camera"
            );
        }
        return format!(
            "no FLIR radiometric data (APP1 FFF) found in this JPEG (detected camera: {cam}). CB Analyzer requires an original radiometric FLIR .jpg or .fff capture"
        );
    }
    "no FLIR radiometric data (APP1 FFF) found. Screenshots, plain photos, and images sent via chat apps or re-saved in editors strip the thermal layer — use the original unmodified .jpg or .fff file from your FLIR camera".into()
}

fn extract_exif_camera_name(exif_payload: &[u8]) -> Option<String> {
    let tiff = exif_payload.strip_prefix(b"Exif\0\0")?;
    if tiff.len() < 8 {
        return None;
    }
    let is_le = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |off: usize| -> Option<u16> {
        let b = tiff.get(off..off + 2)?;
        Some(if is_le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let u32_at = |off: usize| -> Option<u32> {
        let b = tiff.get(off..off + 4)?;
        Some(if is_le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd_off = u32_at(4)? as usize;
    let count = u16_at(ifd_off)? as usize;
    let mut make: Option<String> = None;
    let mut model: Option<String> = None;

    for i in 0..count.min(256) {
        let eoff = ifd_off.checked_add(2 + i * 12)?;
        if eoff + 12 > tiff.len() {
            break;
        }
        let tag = u16_at(eoff)?;
        let typ = u16_at(eoff + 2)?;
        let cnt = u32_at(eoff + 4)? as usize;
        if (tag == 0x010F || tag == 0x0110) && typ == 2 && cnt > 0 && cnt <= 128 {
            let slice = if cnt <= 4 {
                tiff.get(eoff + 8..eoff + 8 + cnt)?
            } else {
                let voff = u32_at(eoff + 8)? as usize;
                tiff.get(voff..voff.checked_add(cnt)?)?
            };
            let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
            let text = String::from_utf8_lossy(&slice[..end]).trim().to_string();
            if !text.is_empty() {
                if tag == 0x010F {
                    make = Some(text);
                } else {
                    model = Some(text);
                }
            }
        }
    }

    match (make, model) {
        (Some(mk), Some(md)) => {
            if md.to_ascii_lowercase().starts_with(&mk.to_ascii_lowercase()) {
                Some(md)
            } else {
                Some(format!("{mk} {md}"))
            }
        }
        (Some(mk), None) => Some(mk),
        (None, Some(md)) => Some(md),
        (None, None) => None,
    }
}

fn parse_camera_info(rec: &[u8]) -> Result<CameraCalibration, CoreError> {
    if rec.len() < 100 {
        return Err(CoreError::InvalidFff(
            "CameraInfo record shorter than 100 bytes".into(),
        ));
    }
    let is_be = rec[0..2] == [0x00, 0x02];
    let f32_at = |off: usize| -> f32 {
        if is_be {
            f32::from_be_bytes([rec[off], rec[off + 1], rec[off + 2], rec[off + 3]])
        } else {
            f32::from_le_bytes([rec[off], rec[off + 1], rec[off + 2], rec[off + 3]])
        }
    };
    let i32_at = |off: usize| -> i32 {
        if is_be {
            i32::from_be_bytes([rec[off], rec[off + 1], rec[off + 2], rec[off + 3]])
        } else {
            i32::from_le_bytes([rec[off], rec[off + 1], rec[off + 2], rec[off + 3]])
        }
    };

    let camera_model = if rec.len() >= 244 {
        let model_slice = &rec[212..244];
        let end = model_slice
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(model_slice.len());
        String::from_utf8_lossy(&model_slice[..end])
            .trim()
            .to_string()
    } else {
        String::new()
    };

    let emissivity = f32_at(32);
    let planck_r1 = f32_at(88);
    let planck_b = f32_at(92);
    let planck_f = f32_at(96);
    // The small margin above 1.0 is for float rounding.
    if !(emissivity > 0.0 && emissivity <= 1.001) || !planck_f.is_finite() {
        return Err(CoreError::InvalidFff(
            "invalid emissivity or Planck F in CameraInfo".into(),
        ));
    }
    // 0 and NaN mean "not set" and fall back to 20 °C when converting.
    if f32_at(40).is_infinite() {
        return Err(CoreError::InvalidFff(
            "invalid reflected temperature in CameraInfo".into(),
        ));
    }
    if !planck_r1.is_finite() || planck_r1 <= 0.0 || !planck_b.is_finite() || planck_b <= 0.0 {
        return Err(CoreError::InvalidFff(
            "invalid Planck calibration constants in CameraInfo".into(),
        ));
    }
    let planck_o = if rec.len() >= 780 { i32_at(776) } else { 0 };
    let planck_r2 = if rec.len() >= 784 {
        let v = f32_at(780);
        if !(v.is_finite() && v > 0.0) {
            return Err(CoreError::InvalidFff(
                "invalid Planck R2 in CameraInfo".into(),
            ));
        }
        v
    } else {
        1.0
    };

    Ok(CameraCalibration {
        camera_model,
        emissivity,
        object_distance_m: f32_at(36),
        reflected_temp_k: f32_at(40),
        atmospheric_temp_k: f32_at(44),
        planck_r1,
        planck_b,
        planck_f,
        planck_o,
        planck_r2,
    })
}

fn parse_pip_info(rec: &[u8]) -> Result<PipInfo, CoreError> {
    if rec.len() < 16 {
        return Err(CoreError::InvalidFff(
            "PiPInfo record shorter than 16 bytes".into(),
        ));
    }
    let r_le = f32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
    let use_le = r_le.is_finite() && (0.05..=20.0).contains(&r_le);
    let i16_at = |off: usize| -> i16 {
        if use_le {
            i16::from_le_bytes([rec[off], rec[off + 1]])
        } else {
            i16::from_be_bytes([rec[off], rec[off + 1]])
        }
    };
    let real2ir = if use_le {
        r_le
    } else {
        f32::from_be_bytes([rec[0], rec[1], rec[2], rec[3]])
    };
    Ok(PipInfo {
        real2ir,
        offset_x: i16_at(4),
        offset_y: i16_at(6),
        crop_x1: i16_at(8),
        crop_x2: i16_at(10),
        crop_y1: i16_at(12),
        crop_y2: i16_at(14),
    })
}

fn decode_flir_16bit_png(
    png_bytes: &[u8],
    big_endian_samples: bool,
) -> Result<(usize, usize, Vec<u16>), CoreError> {
    let decoder = png::Decoder::new(Cursor::new(png_bytes));
    let mut reader = decoder
        .read_info()
        .map_err(|e| CoreError::PngDecode(e.to_string()))?;
    let png_info = reader.info();
    let (pw, ph) = (png_info.width as usize, png_info.height as usize);
    if pw == 0 || ph == 0 || !thermal_dims_within_limit(pw, ph) {
        return Err(CoreError::PngDecode(format!(
            "thermal image {pw}x{ph} is empty or larger than any supported sensor ({MAX_THERMAL_LONG}x{MAX_THERMAL_SHORT})"
        )));
    }
    let out_size = reader
        .output_buffer_size()
        .ok_or_else(|| CoreError::PngDecode("missing output buffer size".into()))?;
    if out_size > MAX_CAPTURE_BYTES as usize {
        return Err(CoreError::PngDecode(
            "thermal PNG output buffer exceeds size limit".into(),
        ));
    }
    let mut buf = vec![0u8; out_size];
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
    // Little-endian FLIR cameras pack LE 16-bit sensor values inside the big-endian PNG stream.
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        out.push(if big_endian_samples {
            u16::from_be_bytes(*pair)
        } else {
            u16::from_le_bytes(*pair)
        });
    }
    Ok((info.width as usize, info.height as usize, out))
}

fn raw_to_celsius(raw: &[u16], cal: &CameraCalibration, emiss_override: Option<f32>) -> Vec<f32> {
    // Board profiles accept overrides from 0.01, so that is the smallest value honoured. The
    // file's own value is validated when parsed and used as it is.
    let emiss = emiss_override
        .map(|e| e.clamp(0.01, 1.0))
        .unwrap_or_else(|| cal.emissivity.min(1.0)) as f64;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_cam_info() -> Vec<u8> {
        let mut rec = vec![0u8; 100];
        rec[0..2].copy_from_slice(&[0x02, 0x00]); // LE
        rec[32..36].copy_from_slice(&0.95f32.to_le_bytes());
        rec[36..40].copy_from_slice(&0.5f32.to_le_bytes());
        rec[40..44].copy_from_slice(&293.15f32.to_le_bytes());
        rec[44..48].copy_from_slice(&293.15f32.to_le_bytes());
        rec[88..92].copy_from_slice(&14000.0f32.to_le_bytes());
        rec[92..96].copy_from_slice(&1400.0f32.to_le_bytes());
        rec[96..100].copy_from_slice(&1.0f32.to_le_bytes());
        rec
    }

    #[test]
    fn parse_camera_info_rejects_nan_emissivity_and_planck_f() {
        assert!(parse_camera_info(&valid_cam_info()).is_ok());

        let mut bad_emiss = valid_cam_info();
        bad_emiss[32..36].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(matches!(
            parse_camera_info(&bad_emiss),
            Err(CoreError::InvalidFff(_))
        ));

        let mut bad_f = valid_cam_info();
        bad_f[96..100].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(matches!(
            parse_camera_info(&bad_f),
            Err(CoreError::InvalidFff(_))
        ));
    }
}
