//! Automatic import from a FLIR camera: polls its file list and imports what is new.
//!
//! The camera is reached through [`Camera`], so the rules here are tested without one.

use crate::{CameraCaptureEvent, ImportedCameraCapture, err_text, lock, slot::Slot};
use cb_camera::{CameraCaptureItem, CameraDeviceInfo, CaptureDiffTracker, CaptureListing};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

const NOT_FLIR: &str = "The selected device is not a FLIR camera.";
const OTHER_CAMERA: &str = "Another camera is connected now. Captures already on it are not imported, \
                            only those taken from now on.";
const UNREACHABLE: &str = "The camera is not reachable. Automatic import will go on when it \
                           is connected again.";
const MAX_IMPORT_TRIES: u8 = 3;
/// Polls that must fail in a row before anyone is told: one failure is often nothing.
const POLLS_BEFORE_UNREACHABLE: u32 = 3;
/// A camera that is connected but cannot be listed this many times in a row (about half a
/// minute) is given up on. A disconnected one is waited for.
const POLLS_BEFORE_GIVING_UP: u32 = 40;

pub trait Camera {
    fn cameras(&self) -> Result<Vec<CameraDeviceInfo>, String>;
    /// The whole listing: the tracker must not be given a limited one.
    fn list(&self, device_id: &str) -> Result<CaptureListing, String>;
    fn import(
        &self,
        device_id: &str,
        item: &CameraCaptureItem,
    ) -> Result<ImportedCameraCapture, String>;
}

/// `flir-camera-watch-error`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CameraWatchErrorEvent {
    pub watched_device_id: String,
    pub file_name: Option<String>,
    pub message: String,
    pub fatal: bool,
}

pub enum Report {
    Capture(CameraCaptureEvent),
    Error(CameraWatchErrorEvent),
}

/// Listing a phone can take very long and cannot be cancelled, so callers check this first.
pub fn require_flir(cameras: &[CameraDeviceInfo], device_id: &str) -> Result<(), String> {
    match cameras.iter().find(|c| c.device_id == device_id) {
        Some(c) if c.is_flir => Ok(()),
        Some(_) => Err(NOT_FLIR.into()),
        None => Err(err_text(cb_camera::CameraError::DeviceNotFound(
            device_id.to_string(),
        ))),
    }
}

/// Object IDs are reused by cameras, so attempts are counted per file.
type FileKey = (String, String, u64, Option<i64>);

pub struct Watch {
    /// The ID the watch was asked for, which the interface knows it by.
    watched_id: String,
    active_id: String,
    tracker: CaptureDiffTracker,
    tries: HashMap<FileKey, u8>,
    failed_polls: u32,
    failed_while_connected: u32,
    reported_unreachable: bool,
    /// The ID changed, so it may be another camera.
    id_changed: bool,
}

impl Watch {
    fn new(device_id: &str, initial: &CaptureListing) -> Self {
        let mut tracker = CaptureDiffTracker::new();
        tracker.seed_listing(initial);
        Self {
            watched_id: device_id.to_string(),
            active_id: device_id.to_string(),
            tracker,
            tries: HashMap::new(),
            failed_polls: 0,
            failed_while_connected: 0,
            reported_unreachable: false,
            id_changed: false,
        }
    }

    pub fn error(&self, file_name: Option<&str>, message: String, fatal: bool) -> Report {
        Report::Error(CameraWatchErrorEvent {
            watched_device_id: self.watched_id.clone(),
            file_name: file_name.map(str::to_string),
            message,
            fatal,
        })
    }

    /// One poll. `Err` holds the reason the watch cannot go on.
    pub fn poll(
        &mut self,
        camera: &impl Camera,
        stop: &AtomicBool,
        report: &mut impl FnMut(Report),
    ) -> Result<(), String> {
        let listing = match camera.list(&self.active_id) {
            Ok(listing) => listing,
            Err(e) => return self.list_failed(camera, &e, report),
        };
        self.failed_polls = 0;
        self.failed_while_connected = 0;
        self.reported_unreachable = false;

        // A camera that is still starting up may list nothing at first, which settles nothing.
        if self.id_changed && !listing.items.is_empty() {
            self.id_changed = false;
            if self.tracker.reseed_if_unrelated(&listing) {
                report(self.error(None, OTHER_CAMERA.into(), false));
            }
        }

        let update = self.tracker.update_listing(&listing);
        for item in update.uncertain {
            let name = &item.file_name;
            let message = "It could not be told whether this file is new, so it was not \
                           imported. Import it from the list if needed.";
            report(self.error(Some(name), message.into(), false));
        }
        for item in update.ready {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let key = (
                item.folder_path.clone(),
                item.file_name.clone(),
                item.size_bytes,
                item.modified_epoch_ms,
            );
            match camera.import(&self.active_id, &item) {
                Ok(imported) => {
                    self.tries.remove(&key);
                    self.tracker.mark_handled(&item);
                    report(Report::Capture(CameraCaptureEvent {
                        watched_device_id: self.watched_id.clone(),
                        device_id: self.active_id.clone(),
                        object_id: item.object_id,
                        file_name: imported.file_name,
                        local_path: imported.local_path,
                        size_bytes: imported.size_bytes,
                        camera_model: imported.camera_model,
                    }));
                }
                Err(e) => {
                    let tries = self.tries.entry(key.clone()).or_insert(0);
                    *tries += 1;
                    if *tries >= MAX_IMPORT_TRIES {
                        self.tries.remove(&key);
                        self.tracker.mark_handled(&item);
                        let name = &item.file_name;
                        // The interface puts "Could not import <name>" in front.
                        let message = format!("Tried {MAX_IMPORT_TRIES} times: {e}");
                        report(self.error(Some(name), message, false));
                    }
                }
            }
        }
        Ok(())
    }

    fn list_failed(
        &mut self,
        camera: &impl Camera,
        error: &str,
        report: &mut impl FnMut(Report),
    ) -> Result<(), String> {
        let cameras = camera.cameras().unwrap_or_default();
        let connected = cameras.iter().any(|c| c.device_id == self.active_id);
        // A reconnected camera may come back under another ID.
        if !connected && let Some(flir) = cameras.into_iter().find(|c| c.is_flir) {
            self.active_id = flir.device_id;
            self.id_changed = true;
            return Ok(());
        }
        self.failed_polls = self.failed_polls.saturating_add(1);
        self.failed_while_connected = if connected {
            self.failed_while_connected + 1
        } else {
            0
        };
        if self.failed_while_connected >= POLLS_BEFORE_GIVING_UP {
            return Err(format!("The files on the camera cannot be read ({error})."));
        }
        if self.failed_polls >= POLLS_BEFORE_UNREACHABLE && !self.reported_unreachable {
            self.reported_unreachable = true;
            report(self.error(None, UNREACHABLE.into(), false));
        }
        Ok(())
    }

    /// Polls until `stop` is set (`Ok`) or the watch cannot go on. `wait` returns `true` when
    /// stopped meanwhile.
    pub fn run(
        &mut self,
        camera: &impl Camera,
        stop: &AtomicBool,
        wait: impl Fn() -> bool,
        report: &mut impl FnMut(Report),
    ) {
        let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            while !wait() {
                self.poll(camera, stop, report)?;
            }
            Ok(())
        }))
        .unwrap_or_else(|_| Err("The watch failed unexpectedly.".to_string()));
        if let Err(message) = end
            && !stop.load(Ordering::Relaxed)
        {
            report(self.error(None, message, true));
        }
    }
}

/// Lists what the camera already holds, then installs the watch made by `spawn`, unless a stop
/// or a newer start came during the listing.
pub fn start<H>(
    slot: &Mutex<Slot<H>>,
    camera: &impl Camera,
    device_id: &str,
    spawn: impl FnOnce(u64, Watch) -> Result<H, String>,
) -> Result<(), String> {
    let ticket = lock(slot).begin();
    require_flir(&camera.cameras()?, device_id)?;
    let initial = camera.list(device_id)?;
    let old = lock(slot)
        .install_if_current(ticket, || spawn(ticket, Watch::new(device_id, &initial)))?;
    drop(old); // joins the previous watch thread, outside the lock
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    fn device(id: &str, is_flir: bool) -> CameraDeviceInfo {
        CameraDeviceInfo {
            device_id: id.into(),
            friendly_name: id.into(),
            manufacturer: String::new(),
            description: String::new(),
            is_flir,
            supports_remote_capture: false,
        }
    }

    fn item(object_id: &str, name: &str) -> CameraCaptureItem {
        CameraCaptureItem {
            object_id: object_id.into(),
            file_name: name.into(),
            folder_path: "DCIM/100_FLIR".into(),
            size_bytes: 100,
            modified_epoch_ms: None,
        }
    }

    fn whole(items: &[CameraCaptureItem]) -> CaptureListing {
        CaptureListing {
            items: items.to_vec(),
            ..Default::default()
        }
    }

    #[derive(Default)]
    struct Fake {
        cameras: RefCell<Vec<CameraDeviceInfo>>,
        /// Answers to `list`, in order; the last one repeats.
        listings: RefCell<VecDeque<Result<CaptureListing, String>>>,
        import_error: Option<String>,
        lists: Cell<usize>,
        imports: RefCell<Vec<(String, String)>>,
        during_list: Option<Box<dyn Fn()>>,
    }

    impl Fake {
        fn with(listings: impl IntoIterator<Item = Result<CaptureListing, String>>) -> Self {
            Self {
                cameras: RefCell::new(vec![device("cam", true)]),
                listings: RefCell::new(listings.into_iter().collect()),
                ..Default::default()
            }
        }
    }

    impl Camera for Fake {
        fn cameras(&self) -> Result<Vec<CameraDeviceInfo>, String> {
            Ok(self.cameras.borrow().clone())
        }

        fn list(&self, _: &str) -> Result<CaptureListing, String> {
            self.lists.set(self.lists.get() + 1);
            if let Some(f) = &self.during_list {
                f();
            }
            let mut q = self.listings.borrow_mut();
            if q.len() > 1 {
                q.pop_front().unwrap()
            } else {
                q.front().cloned().unwrap()
            }
        }

        fn import(
            &self,
            device_id: &str,
            item: &CameraCaptureItem,
        ) -> Result<ImportedCameraCapture, String> {
            self.imports
                .borrow_mut()
                .push((device_id.into(), item.file_name.clone()));
            match &self.import_error {
                Some(e) => Err(e.clone()),
                None => Ok(ImportedCameraCapture {
                    local_path: "p".into(),
                    file_name: item.file_name.clone(),
                    size_bytes: item.size_bytes,
                    camera_model: "FLIR C5".into(),
                    thermal_width: 160,
                    thermal_height: 120,
                    frames_averaged: None,
                    clipped_low_pct: None,
                    clipped_high_pct: None,
                }),
            }
        }
    }

    #[derive(Default)]
    struct Heard {
        captures: Vec<CameraCaptureEvent>,
        errors: Vec<CameraWatchErrorEvent>,
    }

    /// Runs `polls` polls and returns what was reported.
    fn run(camera: &Fake, polls: usize) -> Heard {
        let mut watch = Watch::new("cam", &camera.list("cam").unwrap());
        let mut heard = Heard::default();
        let left = Cell::new(polls);
        watch.run(
            camera,
            &AtomicBool::new(false),
            || {
                let stop = left.get() == 0;
                left.set(left.get().saturating_sub(1));
                stop
            },
            &mut |r| match r {
                Report::Capture(c) => heard.captures.push(c),
                Report::Error(e) => heard.errors.push(e),
            },
        );
        heard
    }

    fn error(file_name: Option<&str>, message: &str, fatal: bool) -> CameraWatchErrorEvent {
        CameraWatchErrorEvent {
            watched_device_id: "cam".into(),
            file_name: file_name.map(str::to_string),
            message: message.into(),
            fatal,
        }
    }

    #[test]
    fn only_a_flir_is_listed() {
        let camera = Fake::with([Ok(whole(&[]))]);
        *camera.cameras.borrow_mut() = vec![device("phone", false)];
        let slot = Mutex::new(Slot::<()>::default());
        let res = start(&slot, &camera, "phone", |_, _| Ok(()));
        assert_eq!(res.unwrap_err(), NOT_FLIR);
        assert_eq!(camera.lists.get(), 0, "the phone was scanned");
        assert!(start(&slot, &camera, "gone", |_, _| Ok(())).is_err());
    }

    #[test]
    fn a_stop_during_the_first_listing_leaves_no_watch() {
        let slot = std::sync::Arc::new(Mutex::new(Slot::<()>::default()));
        let mut camera = Fake::with([Ok(whole(&[]))]);
        let stopping = slot.clone();
        camera.during_list = Some(Box::new(move || {
            lock(&stopping).stop();
        }));
        start(&slot, &camera, "cam", |_, _| -> Result<(), String> {
            panic!("a watch was started after the stop")
        })
        .unwrap();
        assert!(lock(&slot).stop().is_none());
    }

    #[test]
    fn a_capture_that_cannot_be_imported_is_reported_once() {
        let new = whole(&[item("o1", "FLIR0001.jpg")]);
        let mut camera = Fake::with([Ok(whole(&[])), Ok(new)]);
        camera.import_error = Some("USB error".into());
        let heard = run(&camera, 20);
        assert_eq!(camera.imports.borrow().len(), 3);
        assert_eq!(
            heard.errors,
            [error(
                Some("FLIR0001.jpg"),
                "Tried 3 times: USB error",
                false
            )]
        );
    }

    #[test]
    fn attempts_are_counted_per_file_not_per_object_id() {
        // The same object ID names a different file on every second listing.
        let a = whole(&[item("o1", "FLIR0001.jpg")]);
        let b = whole(&[item("o1", "FLIR0002.jpg")]);
        let mut camera = Fake::with([
            Ok(whole(&[])),
            Ok(a.clone()),
            Ok(a),
            Ok(b.clone()),
            Ok(b.clone()),
            Ok(b),
        ]);
        camera.import_error = Some("USB error".into());
        let heard = run(&camera, 6);
        assert_eq!(camera.imports.borrow().len(), 3);
        assert!(heard.errors.is_empty(), "one file's failures counted for another");
    }

    #[test]
    fn a_disconnected_camera_is_waited_for_and_reported_once() {
        let new = whole(&[item("o9", "FLIR0002.jpg")]);
        let mut listings: Vec<Result<CaptureListing, String>> = vec![Ok(whole(&[]))];
        listings.extend((0..60).map(|_| Err("gone".to_string())));
        listings.extend([Ok(new.clone()), Ok(new)]);
        let camera = Fake::with(listings);
        camera.cameras.borrow_mut().clear();
        let heard = run(&camera, 62);
        assert_eq!(heard.errors, [error(None, UNREACHABLE, false)]);
        assert_eq!(heard.captures.len(), 1);
        assert_eq!(heard.captures[0].watched_device_id, "cam");
    }

    #[test]
    fn a_reconnect_under_another_id_keeps_the_watched_id() {
        let new = whole(&[item("o9", "FLIR0002.jpg")]);
        let camera = Fake::with([Ok(whole(&[])), Err("gone".into()), Ok(new)]);
        *camera.cameras.borrow_mut() = vec![device("phone", false), device("cam-again", true)];
        let heard = run(&camera, 4);
        assert_eq!(heard.captures[0].watched_device_id, "cam");
        assert_eq!(heard.captures[0].device_id, "cam-again");
    }

    #[test]
    fn files_already_on_a_different_camera_are_not_imported() {
        let theirs = [item("x1", "FLIR0500.jpg"), item("x2", "FLIR0501.jpg")];
        let after = [theirs[0].clone(), theirs[1].clone(), item("x3", "FLIR0502.jpg")];
        let camera = Fake::with([
            Ok(whole(&[item("o1", "FLIR0001.jpg")])),
            Err("gone".into()),
            Ok(whole(&[])), // still starting up
            Ok(whole(&theirs)),
            Ok(whole(&theirs)),
            Ok(whole(&after)),
        ]);
        *camera.cameras.borrow_mut() = vec![device("other", true)];
        let heard = run(&camera, 8);
        assert_eq!(*camera.imports.borrow(), [("other".into(), "FLIR0502.jpg".into())]);
        assert_eq!(heard.errors, [error(None, OTHER_CAMERA, false)]);
    }

    #[test]
    fn a_capture_taken_while_the_same_camera_was_away_is_imported() {
        let known = item("o1", "FLIR0001.jpg");
        let camera = Fake::with([
            Ok(whole(std::slice::from_ref(&known))),
            Err("gone".into()),
            Ok(whole(&[known, item("o2", "FLIR0002.jpg")])),
        ]);
        *camera.cameras.borrow_mut() = vec![device("cam-again", true)];
        let heard = run(&camera, 5);
        assert_eq!(*camera.imports.borrow(), [("cam-again".into(), "FLIR0002.jpg".into())]);
        assert!(heard.errors.is_empty());
    }

    #[test]
    fn a_connected_camera_that_cannot_be_read_ends_the_watch_loudly() {
        let camera = Fake::with([Ok(whole(&[])), Err("access denied".into())]);
        let heard = run(&camera, 200);
        assert_eq!(
            heard.errors,
            [
                error(None, UNREACHABLE, false),
                error(
                    None,
                    "The files on the camera cannot be read (access denied).",
                    true
                ),
            ]
        );
        assert_eq!(camera.lists.get(), 41, "polling went on after giving up");
    }

    #[test]
    fn a_file_that_may_be_old_is_reported_and_not_imported() {
        let gaps = CaptureListing {
            incomplete: true,
            ..Default::default()
        };
        let camera = Fake::with([Ok(gaps), Ok(whole(&[item("o1", "FLIR0001.jpg")]))]);
        let heard = run(&camera, 10);
        assert!(camera.imports.borrow().is_empty());
        assert_eq!(heard.errors.len(), 1);
        assert_eq!(heard.errors[0].file_name.as_deref(), Some("FLIR0001.jpg"));
        assert!(!heard.errors[0].fatal);
    }
}
