use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[cfg(any(target_os = "windows", test))]
mod scan;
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

/// A camera listing together with how far it can be trusted to be the whole card.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct CaptureListing {
    /// Newest first.
    pub items: Vec<CameraCaptureItem>,
    /// A scan limit was hit, so some files were left out.
    pub truncated: bool,
    /// Some file or folder could not be read, so some files may be missing.
    pub incomplete: bool,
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
    #[error("the camera's file list changed, refresh")]
    ListChanged,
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

/// Whether a portable device is a FLIR camera, judged by its USB vendor ID or its strings.
pub fn is_flir_device(
    device_id: &str,
    manufacturer: &str,
    friendly_name: &str,
    description: &str,
) -> bool {
    device_id.to_ascii_lowercase().contains("vid_09cb")
        || [manufacturer, friendly_name, description]
            .iter()
            .any(|s| s.to_ascii_lowercase().contains("flir"))
}

/// Confirms that the object behind `expected.object_id` is still the file that was listed.
#[cfg(any(target_os = "windows", test))]
fn check_unchanged(
    expected: &CameraCaptureItem,
    name: Option<&str>,
    size: Option<u64>,
    modified_epoch_ms: Option<i64>,
) -> Result<(), CameraError> {
    let same = name.is_some_and(|n| n.eq_ignore_ascii_case(&expected.file_name))
        && size == Some(expected.size_bytes)
        && same_time(expected.modified_epoch_ms, modified_epoch_ms);
    if same {
        Ok(())
    } else {
        Err(CameraError::ListChanged)
    }
}

/// Turns a failure reported by the driver for a device command into an error (`None`: it sent
/// no result).
#[cfg(any(target_os = "windows", test))]
fn check_command_result(hresult: Option<i32>) -> Result<(), CameraError> {
    match hresult {
        Some(hr) if hr < 0 => Err(CameraError::Backend(format!(
            "the camera rejected the remote shutter command (0x{:08X})",
            hr as u32
        ))),
        // A missing result is not a reported failure: the picture may well have been taken.
        _ => Ok(()),
    }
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
            // Only digits here, so the sole failure is overflow.
            let num = stem[idx..].parse::<u64>().unwrap_or(u64::MAX);
            (prefix, num)
        }
        None => (stem.to_ascii_lowercase(), 0),
    }
}

fn valid_epoch_ms(ms: Option<i64>) -> Option<i64> {
    ms.filter(|&v| v >= MIN_VALID_EPOCH_MS)
}

/// Dates are only compared when both are usable: a camera may fail to report one.
fn same_time(a: Option<i64>, b: Option<i64>) -> bool {
    match (valid_epoch_ms(a), valid_epoch_ms(b)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// A total order with the newest capture first: usable date, then filename prefix, number
/// and full name, then object ID.
fn compare_newest_first(a: &CameraCaptureItem, b: &CameraCaptureItem) -> std::cmp::Ordering {
    let key = |i: &CameraCaptureItem| {
        let (prefix, number) = natural_key(&i.file_name);
        (
            valid_epoch_ms(i.modified_epoch_ms),
            prefix,
            number,
            i.file_name.to_ascii_lowercase(),
        )
    };
    key(b)
        .cmp(&key(a))
        .then_with(|| b.object_id.cmp(&a.object_id))
}

/// Sorts camera captures newest-first, ignoring bogus pre-2000 MTP timestamps and
/// falling back to natural numeric filename order (`FLIR0035.jpg` before `FLIR0009.jpg`).
pub fn sort_captures_newest_first(items: &mut [CameraCaptureItem]) {
    items.sort_by(compare_newest_first);
}

/// (folder, filename, size): what identifies a capture across device sessions, together
/// with its date. MTP object IDs do not. Only the innermost folder counts, because the
/// storage name above it may be reported differently or not at all after a reconnect.
type CaptureKey = (String, String, u64);

fn capture_key(item: &CameraCaptureItem) -> CaptureKey {
    (
        item.folder_path
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase(),
        item.file_name.to_ascii_lowercase(),
        item.size_bytes,
    )
}

#[derive(Debug, Clone)]
struct Pending {
    size_bytes: u64,
    modified_epoch_ms: Option<i64>,
    /// First seen while the baseline still had gaps, so it may be an old file.
    suspect: bool,
}

/// What a poll found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackerUpdate {
    /// New captures whose size has settled, to import.
    pub ready: Vec<CameraCaptureItem>,
    /// Files that may be new or old: the first listing had gaps and there is no usable
    /// date to tell. They are reported once and should not be imported automatically.
    pub uncertain: Vec<CameraCaptureItem>,
}

/// Tracks newly added captures across MTP polling ticks without re-importing existing files.
///
/// Listings passed in must not be cut short by a caller's `limit`.
#[derive(Debug, Default)]
pub struct CaptureDiffTracker {
    seeded: bool,
    baseline_complete: bool,
    /// Newest usable date in the first listing.
    seed_newest_ms: Option<i64>,
    /// Keyed by (object ID, folder, filename).
    pending: HashMap<(String, String, String), Pending>,
    seen: HashMap<CaptureKey, Vec<Option<i64>>>,
}

impl CaptureDiffTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seeds the baseline from a listing known to be whole, so existing camera files are
    /// not emitted.
    pub fn seed(&mut self, items: &[CameraCaptureItem]) {
        self.seed_from(items, true);
    }

    /// Like [`Self::seed`], but remembers whether the listing had gaps.
    pub fn seed_listing(&mut self, listing: &CaptureListing) {
        self.seed_from(&listing.items, !listing.truncated && !listing.incomplete);
    }

    fn seed_from(&mut self, items: &[CameraCaptureItem], complete: bool) {
        self.seeded = true;
        self.baseline_complete = complete;
        self.seed_newest_ms = items
            .iter()
            .filter_map(|i| valid_epoch_ms(i.modified_epoch_ms))
            .max();
        self.pending.clear();
        self.seen.clear();
        for item in items {
            self.remember(item);
        }
    }

    /// `false` until a listing without gaps has been processed.
    pub fn baseline_complete(&self) -> bool {
        self.baseline_complete
    }

    /// [`Self::update_listing`] for a listing known to be whole.
    pub fn update(&mut self, items: &[CameraCaptureItem]) -> Vec<CameraCaptureItem> {
        self.apply(items, true).ready
    }

    /// Evaluates a new poll snapshot. Captures are reported once non-empty, new, and
    /// stable in size across two consecutive polls.
    pub fn update_listing(&mut self, listing: &CaptureListing) -> TrackerUpdate {
        self.apply(&listing.items, !listing.truncated && !listing.incomplete)
    }

    fn apply(&mut self, items: &[CameraCaptureItem], complete: bool) -> TrackerUpdate {
        let mut out = TrackerUpdate::default();
        if !self.seeded {
            self.seed_from(items, complete);
            return out;
        }

        // A file missing from a listing with gaps may well still be there.
        let mut pending = if complete {
            HashMap::new()
        } else {
            self.pending.clone()
        };
        for item in items {
            if item.size_bytes == 0 || !is_radiometric_filename(&item.file_name) {
                continue;
            }
            if self.is_seen(item) {
                continue;
            }
            let (folder, name, _) = capture_key(item);
            let key = (item.object_id.clone(), folder, name);
            let previous = self.pending.get(&key);
            let suspect = previous.map_or(!self.baseline_complete, |p| p.suspect);
            let date = valid_epoch_ms(item.modified_epoch_ms);
            // `Some(true)`: known to be new. `None`: cannot tell.
            let newer = if suspect {
                date.zip(self.seed_newest_ms)
                    .map(|(date, newest)| date > newest)
            } else {
                Some(true)
            };
            if newer == Some(false) {
                self.remember(item);
                pending.remove(&key);
                continue;
            }

            let stable = previous.is_some_and(|p| {
                p.size_bytes == item.size_bytes
                    && same_time(p.modified_epoch_ms, item.modified_epoch_ms)
            });
            if !stable {
                pending.insert(
                    key,
                    Pending {
                        size_bytes: item.size_bytes,
                        modified_epoch_ms: item.modified_epoch_ms,
                        suspect,
                    },
                );
                continue;
            }
            pending.remove(&key);
            if newer.is_some() {
                out.ready.push(item.clone());
            } else {
                self.remember(item);
                out.uncertain.push(item.clone());
            }
        }
        self.pending = pending;
        self.baseline_complete |= complete;
        sort_captures_newest_first(&mut out.ready);
        sort_captures_newest_first(&mut out.uncertain);
        out
    }

    /// For a camera that came back under another ID: if none of its files are known, it is a
    /// different camera, and its files become the new baseline instead of counting as new.
    /// Returns whether that happened.
    pub fn reseed_if_unrelated(&mut self, listing: &CaptureListing) -> bool {
        let unrelated = !self.seen.is_empty()
            && !listing.items.is_empty()
            && !listing.items.iter().any(|i| self.is_seen(i));
        if unrelated {
            self.seed_listing(listing);
        }
        unrelated
    }

    fn is_seen(&self, item: &CameraCaptureItem) -> bool {
        self.seen.get(&capture_key(item)).is_some_and(|dates| {
            dates
                .iter()
                .any(|&d| same_time(d, item.modified_epoch_ms))
        })
    }

    fn remember(&mut self, item: &CameraCaptureItem) {
        self.seen
            .entry(capture_key(item))
            .or_default()
            .push(item.modified_epoch_ms);
    }

    /// Marks an item as imported/handled so future polls will not emit it again.
    pub fn mark_handled(&mut self, item: &CameraCaptureItem) {
        let (folder, name, _) = capture_key(item);
        self.pending
            .remove(&(item.object_id.clone(), folder, name));
        self.remember(item);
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

    // The form used for the final move; on Windows it also lifts the path length limit.
    let real_dir = std::fs::canonicalize(dir)?;
    let mut file_name = format!("{stem}.{ext}");
    let mut suffix = 1u32;
    let mut tmp: Option<PathBuf> = None;
    let result = loop {
        let candidate = dir.join(&file_name);
        // Only "not found" means free: a name that cannot be inspected is still taken.
        let free = candidate
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if !free {
            if std::fs::metadata(&candidate)
                .ok()
                .is_some_and(|m| m.is_file() && m.len() == bytes.len() as u64)
                && let Ok(existing) = std::fs::read(&candidate)
                && existing == bytes
            {
                break Ok(candidate);
            }
            if suffix >= 10_000 {
                break Err(CameraError::Backend(
                    "too many duplicate capture filenames".into(),
                ));
            }
            file_name = format!("{stem}-{suffix}.{ext}");
            suffix += 1;
            continue;
        }

        // Written under a temporary name first, so the final name never holds half a file.
        let tmp_path = match &tmp {
            Some(path) => path,
            None => {
                let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
                let path = real_dir.join(format!(".{stem}.{}.{seq}.tmp", std::process::id()));
                let path = tmp.insert(path);
                if let Err(e) = std::fs::write(&path, bytes) {
                    break Err(e.into());
                }
                path
            }
        };
        match move_without_overwrite(tmp_path, &real_dir.join(&file_name)) {
            Ok(()) => break Ok(candidate),
            // Someone else took the name since the check: look at what they wrote.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => break Err(e.into()),
        }
    };
    if let Some(path) = tmp {
        // Already gone if it was moved into place.
        let _ = std::fs::remove_file(path);
    }
    result
}

/// Renames `from` to `to`, failing with `AlreadyExists` rather than replacing `to`.
/// `std::fs::rename` replaces it, and hard links do not work on every filesystem.
#[cfg(target_os = "windows")]
fn move_without_overwrite(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }

    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain([0]).collect() };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both pointers are NUL-terminated UTF-16 buffers that outlive the call, and
    // the signature matches the Win32 declaration. Flags of 0 omit MOVEFILE_REPLACE_EXISTING.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn move_without_overwrite(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::hard_link(from, to)?;
    std::fs::remove_file(from)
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
    list_captures_detailed(device_id, limit).map(|listing| listing.items)
}

/// [`list_captures`], also saying whether the listing has gaps.
pub fn list_captures_detailed(
    device_id: &str,
    limit: Option<usize>,
) -> Result<CaptureListing, CameraError> {
    #[cfg(target_os = "windows")]
    {
        wpd::list_captures_detailed(device_id, limit)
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

/// [`read_capture_bytes`] for a listed item, refusing with [`CameraError::ListChanged`] if
/// its object ID no longer refers to the same file.
pub fn read_capture_checked(
    device_id: &str,
    item: &CameraCaptureItem,
) -> Result<Vec<u8>, CameraError> {
    #[cfg(target_os = "windows")]
    {
        wpd::read_capture_checked(device_id, item)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (device_id, item);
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

#[cfg(test)]
mod fix_tests;
