//! Folder watcher: turns bursts of file-system events into one "file is finished" signal per
//! file.
//!
//! The settle logic ([`Settler`]) is pure: time and file metadata are passed in, so it is unit
//! tested without threads or a real clock. A capture counts as finished when its path has had
//! no events for `quiet`, its size is non-zero, and the size and modified time were the same
//! on two consecutive checks, and no program still has the file open for writing. The same
//! path + length + mtime is never reported twice.
//!
//! A [`Session`] watches one folder until it is dropped. If it cannot go on (the folder is
//! removed, renamed or replaced, or stays unreachable) it says so; it never just goes quiet.

use notify::event::{ModifyKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

pub const QUIET: Duration = Duration::from_millis(700);
const RECHECK: Duration = Duration::from_millis(250);
const TICK: Duration = Duration::from_millis(50);
const MAX_TRACKED: usize = 1024;

pub type Stat = (u64, Option<SystemTime>);

pub fn is_jpeg(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            e.eq_ignore_ascii_case("jpg")
                || e.eq_ignore_ascii_case("jpeg")
                || e.eq_ignore_ascii_case("fff")
        })
}

struct Pending {
    due: Instant,
    seen: Option<Stat>,
}

pub struct Settler {
    quiet: Duration,
    pending: HashMap<PathBuf, Pending>,
    emitted: HashMap<PathBuf, Stat>,
    /// Files whose present content is not news: there when watching started, or reported
    /// since. Unlike `emitted` it is never cleared, so a large folder stays ignored.
    known: HashMap<PathBuf, Stat>,
}

impl Settler {
    pub fn new(quiet: Duration) -> Self {
        Self {
            quiet,
            pending: HashMap::new(),
            emitted: HashMap::new(),
            known: HashMap::new(),
        }
    }

    /// Records a create/modify event. Non-jpeg paths are ignored.
    pub fn touch(&mut self, path: PathBuf, now: Instant) {
        if !is_jpeg(&path) {
            return;
        }
        if self.pending.len() >= MAX_TRACKED && !self.pending.contains_key(&path) {
            return;
        }
        self.pending.insert(
            path,
            Pending {
                due: now + self.quiet,
                seen: None,
            },
        );
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    fn is_known(&self, path: &Path, stat: Stat) -> bool {
        self.known.get(path) == Some(&stat) || self.emitted.get(path) == Some(&stat)
    }

    /// Returns the paths that are finished as of `now`. `stat` returns `None` when the file
    /// is gone or unreadable.
    pub fn poll(&mut self, now: Instant, stat: impl Fn(&Path) -> Option<Stat>) -> Vec<PathBuf> {
        self.poll_with(now, stat, |_| false)
    }

    /// [`Self::poll`] that keeps a file pending while `busy` says it is still being written.
    fn poll_with(
        &mut self,
        now: Instant,
        stat: impl Fn(&Path) -> Option<Stat>,
        busy: impl Fn(&Path) -> bool,
    ) -> Vec<PathBuf> {
        let mut ready = Vec::new();
        let mut drop_paths = Vec::new();
        for (path, p) in self.pending.iter_mut() {
            if now < p.due {
                continue;
            }
            match stat(path) {
                None => drop_paths.push(path.clone()),
                Some(cur) if cur.0 == 0 => {
                    // Created but still empty: keep waiting.
                    p.seen = None;
                    p.due = now + self.quiet;
                }
                Some(cur) if p.seen == Some(cur) => {
                    if busy(path) {
                        p.due = now + RECHECK;
                    } else {
                        ready.push((path.clone(), cur));
                    }
                }
                Some(cur) => {
                    p.seen = Some(cur);
                    p.due = now + RECHECK;
                }
            }
        }
        for p in drop_paths {
            self.pending.remove(&p);
        }
        let mut out = Vec::new();
        ready.sort();
        for (path, cur) in ready {
            self.pending.remove(&path);
            if self.is_known(&path, cur) {
                continue;
            }
            if self.emitted.len() >= MAX_TRACKED {
                self.emitted.clear();
            }
            self.emitted.insert(path.clone(), cur);
            self.known.insert(path.clone(), cur);
            out.push(path);
        }
        out
    }
}

pub fn fs_stat(path: &Path) -> Option<Stat> {
    let m = std::fs::metadata(path).ok()?;
    if !m.is_file() {
        return None;
    }
    Some((m.len(), m.modified().ok()))
}

/// True while another program has the file open for writing, as a copy in progress does.
/// Being read-only or open for reading elsewhere does not count.
#[cfg(windows)]
fn is_being_written(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    // Refusing to share writing makes the open fail while a writer holds the file.
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .is_err_and(|e| {
            matches!(
                e.raw_os_error(),
                Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
            )
        })
}

#[cfg(not(windows))]
fn is_being_written(_path: &Path) -> bool {
    false
}

/// Images that are not captures: screenshots, exports or snapshots without temperatures.
fn is_other_image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["png", "bmp", "tif", "tiff", "gif", "webp", "heic"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    })
}

/// A direct subfolder that holds captures.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SubfolderCaptures {
    pub path: String,
    pub name: String,
    pub captures: usize,
}

/// What a folder already holds when watching starts. The watch is not recursive, so captures
/// that only live in subfolders mean the user picked the wrong level.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct FolderSummary {
    pub captures_here: usize,
    pub other_images_here: usize,
    pub subfolders_with_captures: Vec<SubfolderCaptures>,
}

const SCAN_MAX_ENTRIES: usize = 4096;
const SCAN_MAX_SUBDIRS: usize = 64;

/// Counts captures in `dir` and in its direct subfolders (bounded, best effort).
pub fn scan_folder(dir: &Path) -> FolderSummary {
    let mut out = FolderSummary::default();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut subdirs = Vec::new();
    for entry in rd.flatten().take(SCAN_MAX_ENTRIES) {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            if subdirs.len() < SCAN_MAX_SUBDIRS {
                subdirs.push(path);
            }
        } else if ft.is_file() {
            if is_jpeg(&path) {
                out.captures_here += 1;
            } else if is_other_image(&path) {
                out.other_images_here += 1;
            }
        }
    }
    // Look two levels down: a camera or card root keeps captures in DCIM\100_FLIR.
    let mut queue: std::collections::VecDeque<(PathBuf, usize)> =
        subdirs.into_iter().map(|p| (p, 1)).collect();
    let mut visited = 0;
    while let Some((sub, depth)) = queue.pop_front() {
        visited += 1;
        if visited > SCAN_MAX_SUBDIRS {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&sub) else {
            continue;
        };
        let mut captures = 0;
        for entry in rd.flatten().take(SCAN_MAX_ENTRIES) {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_file() && is_jpeg(&entry.path()) {
                captures += 1;
            } else if ft.is_dir() && depth < 2 && queue.len() < SCAN_MAX_SUBDIRS {
                queue.push_back((entry.path(), depth + 1));
            }
        }
        if captures > 0 {
            let rel = sub.strip_prefix(dir).unwrap_or(&sub);
            out.subfolders_with_captures.push(SubfolderCaptures {
                name: rel.display().to_string(),
                path: sub.display().to_string(),
                captures,
            });
        }
    }
    out.subfolders_with_captures.sort_by(|a, b| {
        b.captures
            .cmp(&a.captures)
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

/// Worker loop: runs until `stop` is set or the sender side of `rx` is dropped (which is what
/// happens when the notify watcher is dropped). Returns promptly in both cases.
pub fn run_loop(
    rx: Receiver<PathBuf>,
    stop: &AtomicBool,
    mut emit: impl FnMut(PathBuf),
    quiet: Duration,
) {
    let mut settler = Settler::new(quiet);
    while !stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(TICK) {
            Ok(p) => settler.touch(p, Instant::now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if settler.has_pending() {
            for p in settler.poll_with(Instant::now(), fs_stat, is_being_written) {
                emit(p);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Watch session
// ---------------------------------------------------------------------------------------

const PROBE: Duration = Duration::from_secs(1);
/// How long an unreachable folder or a failed watcher may take to come back. Network shares
/// drop for a few seconds at a time, which should not end the watch.
const GRACE: Duration = Duration::from_secs(15);
/// A watcher that keeps failing although it can be restarted is given up on.
const MAX_ERRORS_PER_MINUTE: usize = 5;

// The interface puts "Stopped watching <folder>." in front of these.
const REMOVED: &str = "The folder was removed or renamed.";
const REPLACED: &str = "It was replaced by another folder with the same name.";
const UNREACHABLE: &str = "It has not been reachable for 15 seconds.";
const FAILED: &str = "Watching it failed";

#[derive(Debug, Clone, PartialEq)]
enum Signal {
    Changed { path: PathBuf, created: bool },
    /// Windows reported that the folder itself was removed or renamed.
    Gone,
    /// Events were lost: look at the folder itself.
    Rescan,
    Failed(String),
}

fn same_name(a: &Path, b: &Path) -> bool {
    // Windows reports the on-disk spelling, which may differ in case from what was picked.
    a == b
        || cfg!(windows)
            && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// What an event from the watcher means for `folder`. Its parent is watched too, because a
/// renamed folder raises no event of its own.
fn signals(folder: &Path, res: Result<Event, notify::Error>) -> Vec<Signal> {
    let event = match res {
        Ok(event) => event,
        Err(e) => return vec![Signal::Failed(e.to_string())],
    };
    if event.need_rescan() {
        return vec![Signal::Rescan];
    }
    let is_folder = |p: &PathBuf| same_name(p, folder);
    let gone = match event.kind {
        EventKind::Remove(_) => event.paths.iter().any(is_folder),
        // The first path is the old name.
        EventKind::Modify(ModifyKind::Name(RenameMode::From | RenameMode::Both)) => {
            event.paths.first().is_some_and(is_folder)
        }
        _ => false,
    };
    if gone {
        return vec![Signal::Gone];
    }
    if !matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_)) {
        return Vec::new();
    }
    let created = matches!(
        event.kind,
        EventKind::Create(_)
            | EventKind::Modify(ModifyKind::Name(RenameMode::To | RenameMode::Both))
    );
    event
        .paths
        .into_iter()
        .filter(|p| p.parent().is_some_and(|d| same_name(d, folder)))
        .map(|path| Signal::Changed { path, created })
        .collect()
}

fn arm(folder: &Path, tx: &Sender<Signal>) -> Result<RecommendedWatcher, notify::Error> {
    let tx = tx.clone();
    let watched = folder.to_path_buf();
    let mut watcher = notify::recommended_watcher(move |res| {
        for signal in signals(&watched, res) {
            let _ = tx.send(signal);
        }
    })?;
    watcher.watch(folder, RecursiveMode::NonRecursive)?;
    // Best effort: without it a rename is still noticed by the periodic check.
    if let Some(parent) = folder.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = watcher.watch(parent, RecursiveMode::NonRecursive);
    }
    Ok(watcher)
}

/// `None` when there is no folder to be seen; otherwise what tells it apart from a new folder
/// of the same name.
fn folder_identity(folder: &Path) -> Option<Option<SystemTime>> {
    let meta = std::fs::metadata(folder).ok()?;
    meta.is_dir().then(|| meta.created().ok())
}

fn captures_in(folder: &Path) -> std::io::Result<impl Iterator<Item = (PathBuf, Stat)>> {
    Ok(std::fs::read_dir(folder)?.flatten().filter_map(|entry| {
        let path = entry.path();
        let stat = is_jpeg(&path).then(|| fs_stat(&path))??;
        Some((path, stat))
    }))
}

struct Monitor {
    folder: PathBuf,
    identity: Option<SystemTime>,
    settler: Settler,
    broken_since: Option<Instant>,
    errors: Vec<Instant>,
    rescan_due: bool,
}

impl Monitor {
    /// Takes note of what the folder already holds. Call with the watcher already running, so
    /// that a file arriving meanwhile raises an event: a "created" one takes it out again.
    fn new(folder: &Path, quiet: Duration) -> Self {
        let mut settler = Settler::new(quiet);
        if let Ok(files) = captures_in(folder) {
            // A file still being written is arriving, not already there.
            settler.known = files.filter(|(p, _)| !is_being_written(p)).collect();
        }
        Self {
            folder: folder.to_path_buf(),
            identity: folder_identity(folder).flatten(),
            settler,
            broken_since: None,
            errors: Vec::new(),
            rescan_due: false,
        }
    }

    /// `Err` holds the reason to stop watching.
    fn handle(&mut self, signal: Signal, now: Instant) -> Result<(), String> {
        match signal {
            Signal::Changed { path, created } => {
                if created {
                    self.settler.known.remove(&path);
                }
                // `touch` drops what does not fit; a later look at the folder finds it.
                if self.settler.pending.len() >= MAX_TRACKED
                    && !self.settler.pending.contains_key(&path)
                {
                    self.rescan_due = true;
                }
                self.settler.touch(path, now);
            }
            Signal::Gone => return Err(REMOVED.into()),
            Signal::Rescan => self.rescan_due = true,
            Signal::Failed(e) => {
                self.errors
                    .retain(|t| now.duration_since(*t) < Duration::from_secs(60));
                self.errors.push(now);
                if self.errors.len() > MAX_ERRORS_PER_MINUTE {
                    return Err(format!("{FAILED}: {e}"));
                }
                // The watcher may be dead now; the next check replaces it.
                self.broken_since.get_or_insert(now);
            }
        }
        Ok(())
    }

    /// Checks that the folder is still the one being watched, and restarts the watcher with
    /// `rearm` once it is back after trouble.
    fn probe(&mut self, now: Instant, rearm: impl FnOnce() -> bool) -> Result<(), String> {
        match folder_identity(&self.folder) {
            Some(id) if id != self.identity => return Err(REPLACED.into()),
            Some(_) => {
                if self.broken_since.is_none() {
                    return Ok(());
                }
                if rearm() {
                    self.broken_since = None;
                    self.rescan_due = true;
                    return Ok(());
                }
            }
            None => {}
        }
        let since = *self.broken_since.get_or_insert(now);
        if now.duration_since(since) >= GRACE {
            return Err(UNREACHABLE.into());
        }
        Ok(())
    }

    /// Returns the finished files.
    fn step(&mut self, now: Instant) -> Vec<PathBuf> {
        // Waiting for room keeps a rescan from overflowing the queue. It must not wait for an
        // empty one: an empty or locked file stays pending for as long as it is like that.
        if self.rescan_due
            && self.settler.pending.len() < MAX_TRACKED / 2
            && let Ok(files) = captures_in(&self.folder)
        {
            self.rescan_due = false;
            for (path, stat) in files {
                // Touching a pending file again would restart its quiet period.
                if self.settler.pending.contains_key(&path) || self.settler.is_known(&path, stat) {
                    continue;
                }
                if self.settler.pending.len() >= MAX_TRACKED {
                    self.rescan_due = true;
                    break;
                }
                self.settler.touch(path, now);
            }
        }
        self.settler.poll_with(now, fs_stat, is_being_written)
    }
}

/// A running folder watch. Dropping it stops it, after which nothing more is reported.
pub struct Session {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Session {
    /// Reports finished captures through `emit`, and the reason through `stopped` if the watch
    /// ends by itself.
    pub fn start(
        folder: &Path,
        quiet: Duration,
        mut emit: impl FnMut(PathBuf) + Send + 'static,
        stopped: impl FnOnce(String) + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, rx) = channel();
        let mut watcher = Some(arm(folder, &tx).map_err(|e| e.to_string())?);
        let mut monitor = Monitor::new(folder, quiet);
        let folder = folder.to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let join = std::thread::Builder::new()
            .name("cb-watch".into())
            .spawn(move || {
                let run = std::panic::AssertUnwindSafe(|| {
                    let mut probed = Instant::now();
                    while !stop2.load(Ordering::Relaxed) {
                        let mut next = rx.recv_timeout(TICK).ok();
                        while let Some(signal) = next {
                            let failed = matches!(signal, Signal::Failed(_));
                            monitor.handle(signal, Instant::now())?;
                            if failed {
                                watcher = None;
                            }
                            next = rx.try_recv().ok();
                        }
                        let now = Instant::now();
                        if now.duration_since(probed) >= PROBE {
                            probed = now;
                            monitor.probe(now, || {
                                watcher = arm(&folder, &tx).ok();
                                watcher.is_some()
                            })?;
                        }
                        for p in monitor.step(now) {
                            emit(p);
                        }
                    }
                    Ok::<(), String>(())
                });
                let end = std::panic::catch_unwind(run)
                    .unwrap_or_else(|_| Err(format!("{FAILED}.")));
                if let Err(message) = end {
                    stopped(message);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            stop,
            join: Some(join),
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // A watch that ended by itself drops its handle from its own thread.
        if let Some(j) = self.join.take()
            && j.thread().id() != std::thread::current().id()
        {
            let _ = j.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::mpsc::channel;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn scan_folder_counts_captures_here_and_in_subfolders() {
        let root = std::env::temp_dir().join(format!(
            "cb-watch-scan-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("100_FLIR")).unwrap();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        for f in ["shot.png", "notes.txt"] {
            std::fs::write(root.join(f), b"x").unwrap();
        }
        for f in ["FLIR0001.jpg", "FLIR0002.JPG", "a.fff"] {
            std::fs::write(root.join("100_FLIR").join(f), b"x").unwrap();
        }
        let s = scan_folder(&root);
        assert_eq!(s.captures_here, 0);
        assert_eq!(s.other_images_here, 1);
        assert_eq!(s.subfolders_with_captures.len(), 1);
        assert_eq!(s.subfolders_with_captures[0].name, "100_FLIR");
        assert_eq!(s.subfolders_with_captures[0].captures, 3);

        let inner = scan_folder(&root.join("100_FLIR"));
        assert_eq!(inner.captures_here, 3);
        assert!(inner.subfolders_with_captures.is_empty());

        // A card or camera root: captures two levels down, in DCIM/101_FLIR.
        let card = root.join("card");
        std::fs::create_dir_all(card.join("DCIM").join("101_FLIR")).unwrap();
        let shot = card.join("DCIM").join("101_FLIR").join("FLIR0003.jpg");
        std::fs::write(shot, b"x").unwrap();
        let s = scan_folder(&card);
        assert_eq!(s.subfolders_with_captures.len(), 1);
        assert_eq!(
            s.subfolders_with_captures[0].name,
            Path::new("DCIM").join("101_FLIR").display().to_string()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ignores_non_jpeg() {
        let mut s = Settler::new(ms(700));
        let t0 = Instant::now();
        s.touch("a.txt".into(), t0);
        s.touch("b.png".into(), t0);
        assert!(!s.has_pending());
        s.touch("c.JPG".into(), t0);
        s.touch("d.jpeg".into(), t0);
        s.touch("e.FFF".into(), t0);
        assert!(s.has_pending());
    }

    #[test]
    fn waits_for_quiet_then_stable_size_then_emits_once() {
        let mut s = Settler::new(ms(700));
        let t0 = Instant::now();
        let p = PathBuf::from("a.jpg");
        let st: Stat = (1000, None);
        s.touch(p.clone(), t0);
        assert!(s.poll(t0 + ms(100), |_| Some(st)).is_empty());
        // More events push the deadline back.
        s.touch(p.clone(), t0 + ms(600));
        assert!(s.poll(t0 + ms(1000), |_| Some(st)).is_empty());
        // First look after quiet: records size, does not emit yet.
        assert!(s.poll(t0 + ms(1300), |_| Some(st)).is_empty());
        // Recheck: same size, emit.
        assert_eq!(s.poll(t0 + ms(1600), |_| Some(st)), vec![p.clone()]);
        assert!(!s.has_pending());
        // Same path+len+mtime again: suppressed.
        s.touch(p.clone(), t0 + ms(2000));
        s.poll(t0 + ms(2800), |_| Some(st));
        assert!(s.poll(t0 + ms(3100), |_| Some(st)).is_empty());
        // A real change (new length) emits again.
        let st2: Stat = (2000, None);
        s.touch(p.clone(), t0 + ms(4000));
        s.poll(t0 + ms(4800), |_| Some(st2));
        assert_eq!(s.poll(t0 + ms(5100), |_| Some(st2)), vec![p]);
    }

    #[test]
    fn growing_or_empty_file_keeps_waiting() {
        let mut s = Settler::new(ms(700));
        let t0 = Instant::now();
        let p = PathBuf::from("a.jpg");
        s.touch(p.clone(), t0);
        assert!(s.poll(t0 + ms(800), |_| Some((0, None))).is_empty());
        assert!(s.poll(t0 + ms(1600), |_| Some((10, None))).is_empty());
        // Size changed since last look: still not stable.
        assert!(s.poll(t0 + ms(1900), |_| Some((20, None))).is_empty());
        assert_eq!(s.poll(t0 + ms(2200), |_| Some((20, None))), vec![p]);
    }

    #[test]
    fn vanished_file_is_dropped() {
        let mut s = Settler::new(ms(700));
        let t0 = Instant::now();
        s.touch("a.jpg".into(), t0);
        assert!(s.poll(t0 + ms(800), |_| None).is_empty());
        assert!(!s.has_pending());
    }

    #[test]
    fn loop_emits_real_file_once_and_stops_on_disconnect_and_flag() {
        let dir = std::env::temp_dir().join(format!("cbwatch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("FLIR0001.jpg");
        std::fs::write(&file, b"data").unwrap();

        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (stop2, seen2) = (stop.clone(), seen.clone());
        let h = std::thread::spawn(move || {
            run_loop(rx, &stop2, |p| seen2.lock().unwrap().push(p), ms(60));
        });
        for _ in 0..3 {
            tx.send(file.clone()).unwrap();
        }
        tx.send(dir.join("notes.txt")).unwrap();
        std::thread::sleep(ms(700));
        assert_eq!(*seen.lock().unwrap(), vec![file.clone()]);
        drop(tx);
        h.join().unwrap(); // sender gone => thread exits

        let (tx, rx) = channel::<PathBuf>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let h = std::thread::spawn(move || run_loop(rx, &stop2, |_| {}, ms(60)));
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap(); // flag => thread exits even with a live sender
        drop(tx);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod session_tests {
    use super::*;
    use std::sync::Mutex;

    const QUICK: Duration = Duration::from_millis(60);

    struct Dir(PathBuf);

    impl Dir {
        /// `<temp>/<unique>/watched`, so the watched folder can be renamed or removed.
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "cbwatch-session-{}-{}-{name}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(root.join("watched")).unwrap();
            Self(root)
        }

        fn watched(&self) -> PathBuf {
            self.0.join("watched")
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Clone, Default)]
    struct Seen {
        files: Arc<Mutex<Vec<String>>>,
        stopped: Arc<Mutex<Vec<String>>>,
    }

    impl Seen {
        fn start(&self, folder: &Path) -> Session {
            let (files, stopped) = (self.files.clone(), self.stopped.clone());
            Session::start(
                folder,
                QUICK,
                move |p| {
                    let name = p.file_name().unwrap().to_string_lossy().into_owned();
                    files.lock().unwrap().push(name);
                },
                move |m| stopped.lock().unwrap().push(m),
            )
            .unwrap()
        }

        fn files(&self) -> Vec<String> {
            let mut v = self.files.lock().unwrap().clone();
            v.sort();
            v
        }

        fn stopped(&self) -> Vec<String> {
            self.stopped.lock().unwrap().clone()
        }
    }

    /// Long enough for a finished file to be reported.
    fn settle() {
        std::thread::sleep(Duration::from_millis(900));
    }

    fn set_readonly(path: &Path, readonly: bool) {
        let mut perm = std::fs::metadata(path).unwrap().permissions();
        perm.set_readonly(readonly);
        std::fs::set_permissions(path, perm).unwrap();
    }

    #[test]
    fn files_already_there_count_only_when_their_content_changes() {
        let dir = Dir::new("baseline");
        let folder = dir.watched();
        for name in ["old.jpg", "replaced.jpg"] {
            std::fs::write(folder.join(name), b"before").unwrap();
        }
        let seen = Seen::default();
        let _session = seen.start(&folder);

        set_readonly(&folder.join("old.jpg"), true);
        settle();
        set_readonly(&folder.join("old.jpg"), false);
        settle();
        assert_eq!(seen.files(), Vec::<String>::new());

        std::fs::write(folder.join("replaced.jpg"), b"new content").unwrap();
        std::fs::write(folder.join("new.jpg"), b"new").unwrap();
        settle();
        assert_eq!(seen.files(), ["new.jpg", "replaced.jpg"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_is_reported_only_once_its_writer_is_done() {
        use std::io::Write;
        let dir = Dir::new("writer");
        let folder = dir.watched();
        let seen = Seen::default();
        let _session = seen.start(&folder);

        let mut slow = std::fs::File::create(folder.join("slow.jpg")).unwrap();
        slow.write_all(b"first half").unwrap();
        settle();
        assert_eq!(seen.files(), Vec::<String>::new(), "reported half-written");
        drop(slow);
        settle();
        assert_eq!(seen.files(), ["slow.jpg"]);

        // Neither of these is being written.
        let source = dir.0.join("locked.jpg");
        std::fs::write(&source, b"data").unwrap();
        set_readonly(&source, true);
        std::fs::rename(&source, folder.join("readonly.jpg")).unwrap();
        std::fs::write(dir.0.join("open.jpg"), b"data").unwrap();
        let _reader = std::fs::File::open(dir.0.join("open.jpg")).unwrap();
        std::fs::hard_link(dir.0.join("open.jpg"), folder.join("open.jpg")).unwrap();
        settle();
        assert_eq!(seen.files(), ["open.jpg", "readonly.jpg", "slow.jpg"]);
        set_readonly(&folder.join("readonly.jpg"), false);
    }

    fn assert_stops(name: &str, message: &str, change: impl FnOnce(&Dir)) {
        let dir = Dir::new(name);
        let seen = Seen::default();
        let session = seen.start(&dir.watched());
        change(&dir);
        std::thread::sleep(Duration::from_millis(2500));
        assert_eq!(seen.stopped(), [message], "{name}");
        drop(session);
    }

    #[test]
    fn a_removed_renamed_or_replaced_folder_stops_the_watch() {
        assert_stops("remove", REMOVED, |d| {
            std::fs::remove_dir(d.watched()).unwrap();
        });
        assert_stops("rename", REMOVED, |d| {
            std::fs::rename(d.watched(), d.0.join("moved")).unwrap();
        });
        assert_stops("recreate", REMOVED, |d| {
            std::fs::remove_dir(d.watched()).unwrap();
            // Windows frees the name only when the watcher lets go of its handle.
            for _ in 0..200 {
                if std::fs::create_dir(d.watched()).is_ok() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("could not recreate the folder");
        });
        assert_stops("swap", REMOVED, |d| {
            std::fs::rename(d.watched(), d.0.join("moved")).unwrap();
            std::fs::create_dir(d.watched()).unwrap();
        });
    }

    #[test]
    fn stopping_it_yourself_says_nothing() {
        let dir = Dir::new("stop");
        let seen = Seen::default();
        drop(seen.start(&dir.watched()));
        assert_eq!(seen.stopped(), Vec::<String>::new());
    }

    fn drain(monitor: &mut Monitor, from: Instant) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for i in 0..10 {
            out.extend(monitor.step(from + Duration::from_secs(i)));
        }
        out
    }

    #[test]
    fn lost_events_are_made_up_by_looking_at_the_folder() {
        let dir = Dir::new("rescan");
        let folder = dir.watched();
        std::fs::write(folder.join("old.jpg"), b"old").unwrap();
        let mut monitor = Monitor::new(&folder, QUICK);
        std::fs::write(folder.join("missed.jpg"), b"new").unwrap();

        let lost = Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        let now = Instant::now();
        for s in signals(&folder, Ok(lost)) {
            monitor.handle(s, now).unwrap();
        }
        assert_eq!(drain(&mut monitor, now), [folder.join("missed.jpg")]);
    }

    #[test]
    fn a_file_that_stays_pending_does_not_hold_up_a_rescan() {
        let dir = Dir::new("starved");
        let folder = dir.watched();
        let mut monitor = Monitor::new(&folder, QUICK);
        let now = Instant::now();
        std::fs::write(folder.join("empty.jpg"), b"").unwrap();
        let empty = Signal::Changed {
            path: folder.join("empty.jpg"),
            created: true,
        };
        monitor.handle(empty, now).unwrap();
        std::fs::write(folder.join("missed.jpg"), b"new").unwrap();
        monitor.handle(Signal::Rescan, now).unwrap();
        assert_eq!(drain(&mut monitor, now), [folder.join("missed.jpg")]);
    }

    #[test]
    fn events_that_do_not_fit_the_queue_are_made_up() {
        let dir = Dir::new("overflow");
        let folder = dir.watched();
        let mut monitor = Monitor::new(&folder, QUICK);
        let now = Instant::now();
        let changed = |name: String| Signal::Changed {
            path: folder.join(name),
            created: true,
        };
        // Files gone again before they settle still take up room until then.
        for i in 0..MAX_TRACKED {
            monitor.handle(changed(format!("{i}.jpg")), now).unwrap();
        }
        std::fs::write(folder.join("late.jpg"), b"new").unwrap();
        monitor.handle(changed("late.jpg".into()), now).unwrap();
        assert_eq!(drain(&mut monitor, now), [folder.join("late.jpg")]);
    }

    #[test]
    fn a_file_that_arrived_while_the_watch_was_set_up_is_reported() {
        let dir = Dir::new("gap");
        let folder = dir.watched();
        let file = folder.join("arrived.jpg");
        std::fs::write(&file, b"data").unwrap();
        // It is in the snapshot, and the watcher also queued an event for it.
        for (created, expected) in [(false, Vec::new()), (true, vec![file.clone()])] {
            let mut monitor = Monitor::new(&folder, QUICK);
            let now = Instant::now();
            let path = file.clone();
            monitor
                .handle(Signal::Changed { path, created }, now)
                .unwrap();
            assert_eq!(drain(&mut monitor, now), expected, "created: {created}");
        }
    }

    #[test]
    fn a_folder_that_is_not_the_one_first_watched_is_reported() {
        // What is left when the parent folder cannot be watched for renames.
        let dir = Dir::new("replaced");
        let mut monitor = Monitor::new(&dir.watched(), QUICK);
        monitor.identity = Some(SystemTime::UNIX_EPOCH);
        assert_eq!(
            monitor.probe(Instant::now(), || true),
            Err(REPLACED.to_string())
        );
    }

    #[test]
    fn a_short_outage_is_survived_and_a_long_one_reported() {
        let dir = Dir::new("outage");
        let folder = dir.watched();
        let away = dir.0.join("away");
        let mut monitor = Monitor::new(&folder, QUICK);
        let t0 = Instant::now();
        let secs = |n| t0 + Duration::from_secs(n);

        monitor
            .handle(Signal::Failed("network name deleted".into()), t0)
            .unwrap();
        std::fs::rename(&folder, &away).unwrap();
        monitor.probe(secs(1), || panic!("nothing to watch yet")).unwrap();
        std::fs::write(away.join("meanwhile.jpg"), b"x").unwrap();
        std::fs::rename(&away, &folder).unwrap();
        let mut rearmed = false;
        monitor
            .probe(secs(5), || {
                rearmed = true;
                true
            })
            .unwrap();
        assert!(rearmed);
        assert_eq!(drain(&mut monitor, secs(5)), [folder.join("meanwhile.jpg")]);

        std::fs::rename(&folder, &away).unwrap();
        monitor.probe(secs(20), || false).unwrap();
        monitor.probe(secs(34), || false).unwrap();
        assert_eq!(monitor.probe(secs(35), || false), Err(UNREACHABLE.to_string()));
    }

    #[test]
    fn a_watcher_that_keeps_failing_is_given_up_on() {
        let dir = Dir::new("errors");
        let mut monitor = Monitor::new(&dir.watched(), QUICK);
        let now = Instant::now();
        let fail = || signals(&dir.watched(), Err(notify::Error::generic("boom")));
        for _ in 0..MAX_ERRORS_PER_MINUTE {
            monitor.handle(fail().remove(0), now).unwrap();
        }
        let message = monitor.handle(fail().remove(0), now).unwrap_err();
        assert_eq!(message, format!("{FAILED}: boom"));
    }
}
