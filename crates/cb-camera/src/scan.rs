//! Platform-neutral walk of a camera's object tree, kept apart from the COM code so the
//! limits and failure handling can be tested without a device.

use crate::{
    CameraCaptureItem, CameraError, CaptureListing, is_radiometric_filename,
    sort_captures_newest_first,
};
use std::cmp::Ordering;
use std::collections::HashSet;

/// The object IDs directly under one parent.
#[derive(Default)]
pub(crate) struct Children {
    /// Every entry the device returned, including empty or repeated IDs.
    pub ids: Vec<String>,
    /// The enumeration reported an error, so `ids` may be short.
    pub failed: bool,
    /// The device had more entries than the requested maximum.
    pub more: bool,
}

/// Properties of one object. `None` means the property could not be read.
#[derive(Clone)]
pub(crate) struct ObjectMeta {
    pub name: Option<String>,
    pub is_container: Option<bool>,
    pub size: Option<u64>,
    pub modified_epoch_ms: Option<i64>,
}

pub(crate) trait ObjectSource {
    fn children(&self, parent_id: &str, max: usize) -> Children;
    fn meta(&self, object_id: &str) -> Option<ObjectMeta>;
}

/// Bounds against a hostile or looping device. A camera card stays far below all of them.
pub(crate) struct ScanLimits {
    /// Capture files kept. Other objects do not count against this.
    pub max_captures: usize,
    /// Objects of any kind examined.
    pub max_objects: usize,
    pub max_folders: usize,
    pub max_depth: usize,
}

pub(crate) const SCAN_LIMITS: ScanLimits = ScanLimits {
    max_captures: 100_000,
    max_objects: 500_000,
    max_folders: 4_096,
    // Deep enough that an unrelated folder tree does not mark every listing as cut short.
    max_depth: 32,
};

/// Compares names with runs of digits taken as numbers (`999_FLIR` before `1000_FLIR`).
fn natural_cmp(a: &str, b: &str) -> Ordering {
    fn digit_run(s: &[u8]) -> (&[u8], &[u8]) {
        s.split_at(s.iter().take_while(|c| c.is_ascii_digit()).count())
    }
    fn trim_zeros(s: &[u8]) -> &[u8] {
        &s[s.iter().take_while(|&&c| c == b'0').count()..]
    }
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    loop {
        match (x.first(), y.first()) {
            (None, None) => return a.cmp(b),
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let (run_x, rest_x) = digit_run(x);
                let (run_y, rest_y) = digit_run(y);
                let (num_x, num_y) = (trim_zeros(run_x), trim_zeros(run_y));
                let ord = num_x.len().cmp(&num_y.len()).then_with(|| num_x.cmp(num_y));
                if ord != Ordering::Equal {
                    return ord;
                }
                (x, y) = (rest_x, rest_y);
            }
            (Some(c), Some(d)) => {
                let ord = c.to_ascii_lowercase().cmp(&d.to_ascii_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                (x, y) = (&x[1..], &y[1..]);
            }
        }
    }
}

/// Order in which sibling folders are visited: `DCIM` first, then highest-numbered first,
/// so that a cut-off scan loses the oldest captures.
fn visit_order(a: &str, b: &str) -> Ordering {
    let is_dcim = |n: &str| n.eq_ignore_ascii_case("dcim");
    is_dcim(b)
        .cmp(&is_dcim(a))
        .then_with(|| natural_cmp(b, a))
}

/// Walks the tree under `root_id` depth-first and returns its captures, newest first.
pub(crate) fn scan_captures(
    source: &impl ObjectSource,
    root_id: &str,
    limits: &ScanLimits,
    limit: Option<usize>,
) -> Result<CaptureListing, CameraError> {
    let mut items: Vec<CameraCaptureItem> = Vec::new();
    let mut truncated = false;
    let mut incomplete = false;
    let mut objects_left = limits.max_objects;
    let mut folders_entered = 0usize;
    let mut visited: HashSet<String> = HashSet::from([root_id.to_string()]);
    // (object ID, folder path, depth)
    let mut stack = vec![(root_id.to_string(), String::new(), 0usize)];

    while let Some((parent_id, folder_path, depth)) = stack.pop() {
        if depth >= limits.max_depth || folders_entered >= limits.max_folders || objects_left == 0 {
            truncated = true;
            continue;
        }
        folders_entered += 1;

        let children = source.children(&parent_id, objects_left);
        if depth == 0 && children.failed && children.ids.is_empty() {
            return Err(CameraError::Backend(
                "could not read the camera's storage".into(),
            ));
        }
        incomplete |= children.failed;
        truncated |= children.more;
        objects_left = objects_left.saturating_sub(children.ids.len());

        let mut files = Vec::new();
        let mut folders: Vec<(String, String)> = Vec::new();
        let mut containers_seen = 0usize;
        for id in children.ids {
            if id.is_empty() || !visited.insert(id.clone()) {
                continue;
            }
            let Some(meta) = source.meta(&id) else {
                incomplete = true;
                continue;
            };
            let name = meta.name.filter(|n| !n.is_empty());
            let looks_like_capture = name.as_deref().is_some_and(is_radiometric_filename);
            // An object of unknown type may be a folder, so look inside unless it is
            // clearly a capture file.
            let is_container = meta.is_container.unwrap_or_else(|| {
                incomplete = true;
                !looks_like_capture
            });
            if is_container {
                containers_seen += 1;
                // Storage objects under the root may legitimately be unnamed. Deeper down,
                // listing files under a path with a folder missing would misidentify them.
                if name.is_none() && depth > 0 {
                    incomplete = true;
                    continue;
                }
                let name = name.unwrap_or_default();
                if !name.eq_ignore_ascii_case("doupdate") {
                    folders.push((id, name));
                }
                continue;
            }
            let Some(name) = name else {
                incomplete = true;
                continue;
            };
            if !looks_like_capture {
                continue;
            }
            match meta.size {
                None => incomplete = true,
                // Still being written; it is listed once it has a size.
                Some(0) => {}
                Some(size) => files.push(CameraCaptureItem {
                    object_id: id,
                    file_name: name,
                    folder_path: folder_path.clone(),
                    size_bytes: size,
                    modified_epoch_ms: meta.modified_epoch_ms,
                }),
            }
        }
        // A camera whose card is not mounted yet shows no storage at all. That must not
        // pass for a complete, empty listing.
        incomplete |= depth == 0 && containers_seen == 0;

        sort_captures_newest_first(&mut files);
        let room = limits.max_captures - items.len();
        truncated |= files.len() > room;
        items.extend(files.into_iter().take(room));

        folders.sort_by(|a, b| visit_order(&a.1, &b.1));
        // Reversed because the stack pops from the end.
        for (id, name) in folders.into_iter().rev() {
            let path = match (folder_path.is_empty(), name.is_empty()) {
                (true, _) => name,
                (false, true) => folder_path.clone(),
                (false, false) => format!("{folder_path}/{name}"),
            };
            stack.push((id, path, depth + 1));
        }
    }

    sort_captures_newest_first(&mut items);
    if let Some(max) = limit {
        items.truncate(max);
    }
    Ok(CaptureListing {
        items,
        truncated,
        incomplete,
    })
}

#[cfg(test)]
mod scan_tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct Fake {
        kids: HashMap<String, Vec<String>>,
        metas: HashMap<String, ObjectMeta>,
        failing: HashSet<String>,
    }

    impl Fake {
        fn add(&mut self, parent: &str, id: &str, meta: ObjectMeta) {
            self.kids.entry(parent.into()).or_default().push(id.into());
            self.metas.insert(id.into(), meta);
        }
        fn dir(&mut self, parent: &str, id: &str, name: &str) {
            self.add(parent, id, folder(name));
        }
        fn file(&mut self, parent: &str, id: &str, name: &str) {
            self.add(parent, id, file(name));
        }
        fn with_storage() -> Self {
            let mut f = Self::default();
            f.dir("root", "store", "Storage");
            f
        }
    }

    impl ObjectSource for Fake {
        fn children(&self, parent_id: &str, max: usize) -> Children {
            let all = self.kids.get(parent_id).cloned().unwrap_or_default();
            Children {
                more: all.len() > max,
                ids: all.into_iter().take(max).collect(),
                failed: self.failing.contains(parent_id),
            }
        }
        fn meta(&self, object_id: &str) -> Option<ObjectMeta> {
            self.metas.get(object_id).cloned()
        }
    }

    fn folder(name: &str) -> ObjectMeta {
        ObjectMeta {
            name: Some(name.into()),
            is_container: Some(true),
            size: None,
            modified_epoch_ms: None,
        }
    }

    fn file(name: &str) -> ObjectMeta {
        ObjectMeta {
            name: Some(name.into()),
            is_container: Some(false),
            size: Some(1000),
            modified_epoch_ms: None,
        }
    }

    fn scan(f: &Fake, limits: &ScanLimits) -> CaptureListing {
        scan_captures(f, "root", limits, None).unwrap()
    }

    fn names(l: &CaptureListing) -> Vec<&str> {
        l.items.iter().map(|i| i.file_name.as_str()).collect()
    }

    #[test]
    fn large_card_is_listed_whole() {
        let mut f = Fake::with_storage();
        f.dir("store", "dcim", "DCIM");
        for d in 0..300 {
            let dir = format!("d{d}");
            f.dir("dcim", &dir, &format!("{}_FLIR", 100 + d));
            for i in 0..20 {
                let n = d * 20 + i;
                f.file(&dir, &format!("f{n}"), &format!("FLIR{n:05}.jpg"));
            }
        }
        let l = scan(&f, &SCAN_LIMITS);
        assert_eq!(l.items.len(), 6000);
        assert_eq!(l.items[0].file_name, "FLIR05999.jpg");
        assert!(!l.truncated && !l.incomplete);
    }

    #[test]
    fn other_objects_do_not_use_up_the_capture_cap() {
        let mut f = Fake::with_storage();
        for i in 0..50 {
            f.file("store", &format!("x{i}"), &format!("log{i}.txt"));
        }
        f.file("store", "a", "FLIR0001.jpg");
        f.file("store", "b", "FLIR0002.jpg");
        let limits = ScanLimits {
            max_captures: 2,
            ..SCAN_LIMITS
        };
        let l = scan(&f, &limits);
        assert_eq!(names(&l), ["FLIR0002.jpg", "FLIR0001.jpg"]);
        assert!(!l.truncated);
    }

    #[test]
    fn capped_scan_keeps_the_newest_folders_and_files() {
        let mut f = Fake::with_storage();
        f.dir("store", "misc", "ZZZ");
        f.file("misc", "m", "FLIR9999.jpg");
        f.dir("store", "dcim", "DCIM");
        // Listed oldest first, as a device typically does.
        for (dir, name, first) in [("a", "999_FLIR", 1), ("b", "1000_FLIR", 3)] {
            f.dir("dcim", dir, name);
            for n in first..first + 2 {
                f.file(dir, &format!("f{n}"), &format!("FLIR{n:04}.jpg"));
            }
        }
        let limits = ScanLimits {
            max_captures: 3,
            ..SCAN_LIMITS
        };
        let l = scan(&f, &limits);
        assert_eq!(names(&l), ["FLIR0004.jpg", "FLIR0003.jpg", "FLIR0002.jpg"]);
        assert!(l.truncated && !l.incomplete);
    }

    #[test]
    fn loops_and_repeated_ids_end() {
        let mut f = Fake::with_storage();
        f.file("store", "a", "FLIR0001.jpg");
        f.kids.get_mut("store").unwrap().push("a".into());
        f.kids.get_mut("store").unwrap().push("store".into());
        f.kids.get_mut("store").unwrap().push("root".into());
        let l = scan(&f, &SCAN_LIMITS);
        assert_eq!(names(&l), ["FLIR0001.jpg"]);
        assert_eq!(l.items[0].folder_path, "Storage");
        assert!(!l.truncated && !l.incomplete);
    }

    #[test]
    fn every_budget_reports_truncation() {
        let mut f = Fake::with_storage();
        f.dir("store", "d", "DCIM");
        f.file("d", "a", "FLIR0001.jpg");
        for limits in [
            ScanLimits { max_objects: 2, ..SCAN_LIMITS },
            ScanLimits { max_folders: 2, ..SCAN_LIMITS },
            ScanLimits { max_depth: 2, ..SCAN_LIMITS },
        ] {
            let l = scan(&f, &limits);
            assert!(l.items.is_empty() && l.truncated);
        }
        assert!(!scan(&f, &SCAN_LIMITS).truncated);
    }

    #[test]
    fn unreadable_objects_mark_the_listing_incomplete() {
        let base = || {
            let mut f = Fake::with_storage();
            f.dir("store", "d", "DCIM");
            f.file("d", "ok", "FLIR0001.jpg");
            f
        };
        assert!(!scan(&base(), &SCAN_LIMITS).incomplete);

        let mut enum_fails = base();
        enum_fails.failing.insert("d".into());
        assert!(scan(&enum_fails, &SCAN_LIMITS).incomplete, "enumeration");

        let mut no_meta = base();
        no_meta.kids.get_mut("d").unwrap().push("ghost".into());
        assert!(scan(&no_meta, &SCAN_LIMITS).incomplete, "properties");

        let mut no_size = base();
        no_size.add("d", "s", ObjectMeta { size: None, ..file("FLIR0002.jpg") });
        assert!(scan(&no_size, &SCAN_LIMITS).incomplete, "size");

        let mut no_name = base();
        no_name.add("d", "n", ObjectMeta { name: None, ..file("x") });
        assert!(scan(&no_name, &SCAN_LIMITS).incomplete, "name");

        let mut being_written = base();
        being_written.add("d", "z", ObjectMeta { size: Some(0), ..file("FLIR0002.jpg") });
        assert!(!scan(&being_written, &SCAN_LIMITS).incomplete);
    }

    #[test]
    fn files_in_an_unnamed_folder_are_not_listed_under_its_parent() {
        let mut f = Fake::with_storage();
        f.dir("store", "d", "DCIM");
        f.add("d", "u", ObjectMeta { name: None, ..folder("x") });
        f.file("u", "a", "FLIR0001.jpg");
        let l = scan(&f, &SCAN_LIMITS);
        assert_eq!(names(&l), Vec::<&str>::new());
        assert!(l.incomplete);
    }

    #[test]
    fn a_deep_unrelated_folder_does_not_cut_the_listing_short() {
        let mut f = Fake::with_storage();
        let mut parent = "store".to_string();
        for i in 0..8 {
            let id = format!("n{i}");
            f.dir(&parent, &id, "nested");
            parent = id;
        }
        assert!(!scan(&f, &SCAN_LIMITS).truncated);
    }

    #[test]
    fn folder_of_unknown_type_is_still_searched() {
        let mut f = Fake::with_storage();
        f.add("store", "d", ObjectMeta { is_container: None, ..folder("DCIM") });
        f.file("d", "a", "FLIR0001.jpg");
        let l = scan(&f, &SCAN_LIMITS);
        assert_eq!(names(&l), ["FLIR0001.jpg"]);
        assert!(l.incomplete);
    }

    #[test]
    fn missing_storage_is_not_a_complete_empty_camera() {
        assert!(scan(&Fake::default(), &SCAN_LIMITS).incomplete);
        let mut dead = Fake::default();
        dead.failing.insert("root".into());
        assert!(scan_captures(&dead, "root", &SCAN_LIMITS, None).is_err());
    }
}
