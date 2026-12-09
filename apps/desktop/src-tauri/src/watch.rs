//! Folder watcher: turns bursts of file-system events into one "file is finished" signal per
//! file.
//!
//! The settle logic ([`Settler`]) is pure: time and file metadata are passed in, so it is unit
//! tested without threads or a real clock. A capture counts as finished when its path has had
//! no events for `quiet`, its size is non-zero, and the size and modified time were the same
//! on two consecutive checks. The same path + length + mtime is never reported twice.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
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
}

impl Settler {
    pub fn new(quiet: Duration) -> Self {
        Self {
            quiet,
            pending: HashMap::new(),
            emitted: HashMap::new(),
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

    /// Returns the paths that are finished as of `now`. `stat` returns `None` when the file
    /// is gone or unreadable.
    pub fn poll(&mut self, now: Instant, stat: impl Fn(&Path) -> Option<Stat>) -> Vec<PathBuf> {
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
                    ready.push((path.clone(), cur));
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
            if self.emitted.get(&path) == Some(&cur) {
                continue;
            }
            if self.emitted.len() >= MAX_TRACKED {
                self.emitted.clear();
            }
            self.emitted.insert(path.clone(), cur);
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
            for p in settler.poll(Instant::now(), fs_stat) {
                emit(p);
            }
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
