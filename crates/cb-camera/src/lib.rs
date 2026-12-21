use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "windows")]
mod wpd;

/// Minimum valid timestamp (2000-01-01T00:00:00Z in Unix ms).
///
/// Embedded MTP daemons (like FLIR C5's uMTP-Responder) often report missing or
/// epoch-zero OLE dates (`1899-12-30`, negative Unix ms). Any timestamp older
/// than year 2000 is treated as absent when ordering captures.
pub const MIN_VALID_EPOCH_MS: i64 = 946_684_800_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CameraDeviceInfo {
    pub device_id: String,
    pub friendly_name: String,
    pub manufacturer: String,
    pub description: String,
    pub is_flir: bool,
    pub supports_remote_capture: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CameraCaptureItem {
    pub object_id: String,
    pub file_name: String,
    pub folder_path: String,
    pub size_bytes: u64,
    pub modified_epoch_ms: Option<i64>,
}

#[derive(Debug, Error)]
pub enum CameraError {
    #[error("USB camera storage access is only supported on Windows")]
    UnsupportedPlatform,
    #[error("camera device not found: {0}")]
    DeviceNotFound(String),
    #[error("{0}")]
    RemoteCaptureUnsupported(String),
    #[error("capture is not a valid radiometric FLIR file: {0}")]
    InvalidRadiometric(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Backend(String),
}

/// Returns `true` if `name` has a supported radiometric capture extension (`.jpg`, `.jpeg`, `.fff`).
pub fn is_radiometric_filename(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("fff")
        })
}

/// Extracts `(prefix_lower, trailing_number)` for natural filename sorting (e.g., `FLIR0035.jpg`).
fn natural_key(file_name: &str) -> (String, u64) {
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name);
    let digit_start = stem
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map(|(i, _)| i);
    match digit_start {
        Some(idx) => {
            let prefix = stem[..idx].to_ascii_lowercase();
            let num = stem[idx..].parse::<u64>().unwrap_or(0);
            (prefix, num)
        }
        None => (stem.to_ascii_lowercase(), 0),
    }
}

fn valid_epoch_ms(ms: Option<i64>) -> Option<i64> {
    ms.filter(|&v| v >= MIN_VALID_EPOCH_MS)
}

/// Sorts camera captures newest-first, ignoring bogus pre-2000 MTP timestamps and
/// falling back to natural numeric filename order (`FLIR0035.jpg` before `FLIR0009.jpg`).
pub fn sort_captures_newest_first(items: &mut [CameraCaptureItem]) {
    items.sort_by(|a, b| {
        let ta = valid_epoch_ms(a.modified_epoch_ms);
        let tb = valid_epoch_ms(b.modified_epoch_ms);
        tb.cmp(&ta)
            .then_with(|| {
                let (pa, na) = natural_key(&a.file_name);
                let (pb, nb) = natural_key(&b.file_name);
                if pa == pb {
                    nb.cmp(&na)
                } else {
                    b.file_name
                        .to_ascii_lowercase()
                        .cmp(&a.file_name.to_ascii_lowercase())
                }
            })
            .then_with(|| b.object_id.cmp(&a.object_id))
    });
}

/// Tracks newly added captures across MTP polling ticks without re-importing existing files.
#[derive(Debug, Default)]
pub struct CaptureDiffTracker {
    seeded: bool,
    pending_sizes: HashMap<String, u64>,
    seen_objects: HashSet<String>,
    seen_signatures: HashSet<(String, u64)>,
}

impl CaptureDiffTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seeds the baseline from the initial listing so existing camera files are not emitted.
    pub fn seed(&mut self, items: &[CameraCaptureItem]) {
        self.seeded = true;
        self.pending_sizes.clear();
        self.seen_objects.clear();
        self.seen_signatures.clear();
        for item in items {
            self.seen_objects.insert(item.object_id.clone());
            self.seen_signatures
                .insert((item.file_name.to_ascii_lowercase(), item.size_bytes));
        }
    }

    /// Evaluates a new poll snapshot and returns captures that are non-empty, new, and
    /// have stabilized in size across two consecutive polls.
    pub fn update(&mut self, items: &[CameraCaptureItem]) -> Vec<CameraCaptureItem> {
        if !self.seeded {
            self.seed(items);
            return Vec::new();
        }

        let current_ids: HashSet<&str> = items.iter().map(|i| i.object_id.as_str()).collect();
        self.pending_sizes
            .retain(|id, _| current_ids.contains(id.as_str()));

        let mut ready = Vec::new();
        for item in items {
            if item.size_bytes == 0 || !is_radiometric_filename(&item.file_name) {
                continue;
            }
            if self.seen_objects.contains(&item.object_id) {
                continue;
            }
            let sig = (item.file_name.to_ascii_lowercase(), item.size_bytes);
            if self.seen_signatures.contains(&sig) {
                // Reconnect / re-enumeration of an already-seen file: remember object_id without emitting.
                self.seen_objects.insert(item.object_id.clone());
                continue;
            }

            match self.pending_sizes.get(&item.object_id).copied() {
                Some(prev_size) if prev_size == item.size_bytes => {
                    self.pending_sizes.remove(&item.object_id);
                    ready.push(item.clone());
                }
                _ => {
                    self.pending_sizes
                        .insert(item.object_id.clone(), item.size_bytes);
                }
            }
        }
        sort_captures_newest_first(&mut ready);
        ready
    }

    /// Marks an item as imported/handled so future polls will not emit it again.
    pub fn mark_handled(&mut self, item: &CameraCaptureItem) {
        self.pending_sizes.remove(&item.object_id);
        self.seen_objects.insert(item.object_id.clone());
        self.seen_signatures
            .insert((item.file_name.to_ascii_lowercase(), item.size_bytes));
    }
}

/// Writes `bytes` into `dir` under a sanitized filename, deduplicating identical content and
/// avoiding overwriting different files with the same name.
pub fn write_unique_capture(
    dir: &Path,
    raw_file_name: &str,
    bytes: &[u8],
) -> Result<PathBuf, CameraError> {
    let base_name = Path::new(raw_file_name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("capture.jpg");
    let clean_name: String = base_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean_name = if is_radiometric_filename(&clean_name) {
        clean_name
    } else {
        let trimmed = clean_name.trim_matches('.');
        if trimmed.is_empty() {
            "capture.jpg".to_string()
        } else {
            format!("{trimmed}.jpg")
        }
    };

    std::fs::create_dir_all(dir)?;

    let stem = Path::new(&clean_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("capture");
    let ext = Path::new(&clean_name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("jpg");

    let mut candidate = dir.join(format!("{stem}.{ext}"));
    let mut suffix = 1u32;
    loop {
        if !candidate.exists() {
            break;
        }
        if std::fs::metadata(&candidate)
            .ok()
            .is_some_and(|m| m.is_file() && m.len() == bytes.len() as u64)
            && let Ok(existing) = std::fs::read(&candidate)
            && existing == bytes
        {
            return Ok(candidate);
        }
        if suffix >= 10_000 {
            return Err(CameraError::Backend(
                "too many duplicate capture filenames".into(),
            ));
        }
        candidate = dir.join(format!("{stem}-{suffix}.{ext}"));
        suffix += 1;
    }

    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{stem}.{}.{seq}.tmp", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    if let Err(e) = std::fs::rename(&tmp, &candidate) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(candidate)
}

/// Lists connected portable cameras (MTP/WPD on Windows), with FLIR devices sorted first.
pub fn list_cameras() -> Result<Vec<CameraDeviceInfo>, CameraError> {
    #[cfg(target_os = "windows")]
    {
        wpd::list_cameras()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(CameraError::UnsupportedPlatform)
    }
}

/// Lists radiometric capture files (`.jpg`, `.jpeg`, `.fff`) on `device_id`, newest first.
pub fn list_captures(
    device_id: &str,
    limit: Option<usize>,
) -> Result<Vec<CameraCaptureItem>, CameraError> {
    #[cfg(target_os = "windows")]
    {
        wpd::list_captures(device_id, limit)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_id, limit);
        Err(CameraError::UnsupportedPlatform)
    }
}

/// Reads the raw unmodified bytes of `object_id` from `device_id` up to `cb_core::flir::MAX_CAPTURE_BYTES`.
pub fn read_capture_bytes(device_id: &str, object_id: &str) -> Result<Vec<u8>, CameraError> {
    #[cfg(target_os = "windows")]
    {
        wpd::read_capture_bytes(device_id, object_id)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_id, object_id);
        Err(CameraError::UnsupportedPlatform)
    }
}

/// Triggers a remote still-image capture if the camera exposes PTP `InitiateCapture` over WPD.
pub fn trigger_remote_capture(device_id: &str) -> Result<(), CameraError> {
    #[cfg(target_os = "windows")]
    {
        wpd::trigger_remote_capture(device_id)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = device_id;
        Err(CameraError::UnsupportedPlatform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, name: &str, size: u64, ts: Option<i64>) -> CameraCaptureItem {
        CameraCaptureItem {
            object_id: id.into(),
            file_name: name.into(),
            folder_path: "DCIM/200_FLIR".into(),
            size_bytes: size,
            modified_epoch_ms: ts,
        }
    }

    #[test]
    fn radiometric_extension_check() {
        assert!(is_radiometric_filename("FLIR0035.jpg"));
        assert!(is_radiometric_filename("FLIR0035.JPEG"));
        assert!(is_radiometric_filename("frame.fff"));
        assert!(!is_radiometric_filename("snapshot.png"));
        assert!(!is_radiometric_filename("FLIRVers.rsc"));
    }

    #[test]
    fn sorts_newest_first_ignoring_pre_2000_dates() {
        let bogusts = Some(-2_209_161_600_000); // 1899-12-30
        let mut items = vec![
            item("o1", "FLIR0009.jpg", 120_000, bogusts),
            item("o2", "FLIR0035.jpg", 123_000, bogusts),
            item("o3", "FLIR0024.jpg", 121_000, None),
        ];
        sort_captures_newest_first(&mut items);
        let names: Vec<&str> = items.iter().map(|i| i.file_name.as_str()).collect();
        assert_eq!(names, vec!["FLIR0035.jpg", "FLIR0024.jpg", "FLIR0009.jpg"]);

        let mut dated = vec![
            item("a", "FLIR0099.jpg", 100, Some(1_700_000_000_000)),
            item("b", "FLIR0001.jpg", 100, Some(1_800_000_000_000)),
        ];
        sort_captures_newest_first(&mut dated);
        assert_eq!(dated[0].file_name, "FLIR0001.jpg");
    }

    #[test]
    fn tracker_waits_for_stable_size_and_dedups_reconnects() {
        let mut tracker = CaptureDiffTracker::new();
        let existing = item("o1", "FLIR0034.jpg", 120_000, None);
        assert!(tracker.update(std::slice::from_ref(&existing)).is_empty());

        // Growing file: 0 bytes -> 50k -> 123k -> 123k (ready)
        let f_zero = item("o2", "FLIR0035.jpg", 0, None);
        assert!(tracker.update(&[existing.clone(), f_zero]).is_empty());

        let f_part = item("o2", "FLIR0035.jpg", 50_000, None);
        assert!(tracker.update(&[existing.clone(), f_part]).is_empty());

        let f_full = item("o2", "FLIR0035.jpg", 123_000, None);
        assert!(tracker.update(&[existing.clone(), f_full.clone()]).is_empty());

        let ready = tracker.update(&[existing.clone(), f_full.clone()]);
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].file_name, "FLIR0035.jpg");
        tracker.mark_handled(&ready[0]);

        // Reconnect with new object IDs but same filename+size: not re-emitted
        let re_existing = item("new-1", "FLIR0034.jpg", 120_000, None);
        let re_full = item("new-2", "FLIR0035.jpg", 123_000, None);
        assert!(tracker.update(&[re_existing, re_full]).is_empty());
    }

    #[test]
    fn write_unique_capture_deduplicates_and_avoids_overwrite() {
        let dir = std::env::temp_dir().join(format!("cb-cam-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let p1 = write_unique_capture(&dir, "../DCIM/FLIR0035.jpg", b"abc").unwrap();
        assert_eq!(p1.file_name().unwrap(), "FLIR0035.jpg");

        // Identical content reuses existing file
        let p2 = write_unique_capture(&dir, "FLIR0035.jpg", b"abc").unwrap();
        assert_eq!(p1, p2);

        // Different content gets suffixed
        let p3 = write_unique_capture(&dir, "FLIR0035.jpg", b"xyz").unwrap();
        assert_eq!(p3.file_name().unwrap(), "FLIR0035-1.jpg");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn live_flir_camera_roundtrip() {
        let cameras = list_cameras().expect("list_cameras failed");
        let cam = cameras
            .into_iter()
            .find(|c| c.is_flir)
            .expect("no connected FLIR camera found");
        println!(
            "Camera: {} | id={} | supports_remote_capture={}",
            cam.friendly_name, cam.device_id, cam.supports_remote_capture
        );

        let captures = list_captures(&cam.device_id, Some(5)).expect("list_captures failed");
        assert!(!captures.is_empty(), "expected at least 1 capture on camera");
        for c in &captures {
            println!(
                "  Capture: {} ({} bytes, modified_ms={:?}, folder={})",
                c.file_name, c.size_bytes, c.modified_epoch_ms, c.folder_path
            );
        }

        let newest = &captures[0];
        let bytes = read_capture_bytes(&cam.device_id, &newest.object_id)
            .expect("read_capture_bytes failed");
        assert_eq!(bytes.len() as u64, newest.size_bytes);

        let frame =
            cb_core::flir::decode_flir_rjpeg_bytes(&bytes, newest.file_name.clone(), None)
                .expect("decode_flir_rjpeg_bytes failed");
        assert!(frame.thermal_width > 0 && frame.thermal_height > 0);
        assert!(frame.visual_rgb.width() > 0 && frame.visual_rgb.height() > 0);
        let (min_c, max_c, _, _) = frame.summary_stats();
        println!(
            "Decoded {}: model='{}' thermal={}x{} visual={}x{} range={:.1}..{:.1}C",
            newest.file_name,
            frame.calibration.camera_model,
            frame.thermal_width,
            frame.thermal_height,
            frame.visual_rgb.width(),
            frame.visual_rgb.height(),
            min_c,
            max_c
        );
    }
}
