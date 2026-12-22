use super::*;
use std::cmp::Ordering;
use std::sync::Barrier;

fn item(id: &str, folder: &str, name: &str, size: u64, ts: Option<i64>) -> CameraCaptureItem {
    CameraCaptureItem {
        object_id: id.into(),
        file_name: name.into(),
        folder_path: folder.into(),
        size_bytes: size,
        modified_epoch_ms: ts,
    }
}

fn shot(id: &str, number: u32, ts: Option<i64>) -> CameraCaptureItem {
    item(
        id,
        "DCIM/100_FLIR",
        &format!("FLIR{number:04}.jpg"),
        1000 + u64::from(number),
        ts,
    )
}

const T: i64 = 1_800_000_000_000;

fn listing(items: &[CameraCaptureItem], incomplete: bool) -> CaptureListing {
    CaptureListing {
        items: items.to_vec(),
        truncated: false,
        incomplete,
    }
}

/// Two polls, so that sizes settle.
fn poll(t: &mut CaptureDiffTracker, l: &CaptureListing) -> (Vec<String>, Vec<String>) {
    let (mut ready, mut uncertain) = (Vec::new(), Vec::new());
    for _ in 0..2 {
        let u = t.update_listing(l);
        ready.extend(u.ready.into_iter().map(|i| i.file_name));
        uncertain.extend(u.uncertain.into_iter().map(|i| i.file_name));
    }
    (ready, uncertain)
}

#[test]
fn partial_first_listing_does_not_make_old_captures_new() {
    let (old1, old2) = (shot("a", 1, Some(T)), shot("b", 2, Some(T + 1000)));
    let new = shot("c", 3, Some(T + 2000));
    let mut t = CaptureDiffTracker::new();
    t.seed_listing(&listing(std::slice::from_ref(&old2), true));
    let (ready, uncertain) = poll(&mut t, &listing(&[old1, old2, new], false));
    assert_eq!(ready, ["FLIR0003.jpg"]);
    assert!(uncertain.is_empty());
}

#[test]
fn undatable_files_after_a_partial_seed_are_reported_not_imported() {
    let (seen, missed) = (shot("a", 2, None), shot("b", 1, None));
    for truncated in [false, true] {
        let mut t = CaptureDiffTracker::new();
        let mut seed = listing(std::slice::from_ref(&seen), !truncated);
        seed.truncated = truncated;
        t.seed_listing(&seed);

        // Still partial: the missed file is reported once.
        let both = [seen.clone(), missed.clone()];
        let (ready, uncertain) = poll(&mut t, &listing(&both, true));
        assert!(ready.is_empty());
        assert_eq!(uncertain, ["FLIR0001.jpg"]);
        assert!(!t.baseline_complete());
        assert_eq!(poll(&mut t, &listing(&both, true)), (vec![], vec![]));

        // Once a whole listing has been seen, later files are new even without a date.
        assert_eq!(poll(&mut t, &listing(&both, false)), (vec![], vec![]));
        assert!(t.baseline_complete());
        let all = [seen.clone(), missed.clone(), shot("c", 3, None)];
        let (ready, uncertain) = poll(&mut t, &listing(&all, false));
        assert_eq!(ready, ["FLIR0003.jpg"]);
        assert!(uncertain.is_empty());
    }
}

#[test]
fn reused_object_id_is_a_new_file_and_an_unhandled_one_comes_back() {
    let mut t = CaptureDiffTracker::new();
    t.seed(&[shot("o1", 1, Some(T))]);
    let reused = shot("o1", 2, Some(T + 1000));
    assert!(t.update(std::slice::from_ref(&reused)).is_empty());
    assert_eq!(t.update(std::slice::from_ref(&reused)), std::slice::from_ref(&reused));
    // The download failed, so it was not marked handled.
    assert!(t.update(std::slice::from_ref(&reused)).is_empty());
    assert_eq!(t.update(std::slice::from_ref(&reused)), std::slice::from_ref(&reused));
}

#[test]
fn identity_is_folder_name_size_and_date() {
    let base = item("a", "DCIM/100_FLIR", "FLIR0001.jpg", 500, Some(T));
    let mut t = CaptureDiffTracker::new();
    t.seed(std::slice::from_ref(&base));

    // Same file under a new ID, with the date failing to read once.
    let undated = item("b", "DCIM/100_FLIR", "FLIR0001.jpg", 500, None);
    let l = listing(std::slice::from_ref(&undated), false);
    assert_eq!(poll(&mut t, &l), (vec![], vec![]));

    for different in [
        item("c", "DCIM/101_FLIR", "FLIR0001.jpg", 500, Some(T)),
        item("d", "DCIM/100_FLIR", "FLIR0001.jpg", 500, Some(T + 5000)),
    ] {
        let l = listing(std::slice::from_ref(&different), false);
        assert_eq!(poll(&mut t, &l).0, ["FLIR0001.jpg"], "{different:?}");
    }
}

#[test]
fn a_missing_storage_name_does_not_make_old_captures_new() {
    let at = |id: &str, folder: &str| item(id, folder, "FLIR0001.jpg", 500, None);
    let mut t = CaptureDiffTracker::new();
    t.seed(&[at("a", "Storage/DCIM/100_FLIR")]);
    let l = listing(&[at("b", "DCIM/100_FLIR")], false);
    assert_eq!(poll(&mut t, &l), (vec![], vec![]));
}

#[test]
fn checked_read_refuses_a_changed_object() {
    let want = shot("o1", 1, Some(T));
    let check = |name, size, ts| check_unchanged(&want, name, size, ts);
    assert!(check(Some("FLIR0001.jpg"), Some(1001), Some(T)).is_ok());
    assert!(check(Some("FLIR0001.jpg"), Some(1001), None).is_ok());
    for bad in [
        check(Some("FLIR0002.jpg"), Some(1001), Some(T)),
        check(Some("FLIR0001.jpg"), Some(9), Some(T)),
        check(Some("FLIR0001.jpg"), Some(1001), Some(T + 1)),
        check(None, Some(1001), Some(T)),
        check(Some("FLIR0001.jpg"), None, Some(T)),
    ] {
        assert_eq!(
            bad.unwrap_err().to_string(),
            "the camera's file list changed, refresh"
        );
    }
}

#[test]
fn shutter_failure_is_an_error() {
    assert!(check_command_result(Some(0)).is_ok());
    assert!(check_command_result(Some(1)).is_ok());
    let e = check_command_result(Some(0x8007_001Fu32 as i32)).unwrap_err();
    assert!(e.to_string().contains("0x8007001F"), "{e}");
    assert!(check_command_result(None).is_ok(), "no result is not a reported failure");
}

#[test]
fn flir_devices_are_recognised() {
    assert!(is_flir_device(r"\\?\usb#VID_09CB&pid_1", "", "", ""));
    assert!(is_flir_device("x", "Teledyne FLIR", "", ""));
    assert!(is_flir_device("x", "", "FLIR C5", ""));
    assert!(is_flir_device("x", "", "", "Flir camera"));
    assert!(!is_flir_device("usb#vid_05ac", "Apple", "iPhone", "Phone"));
}

fn random(seed: &mut u64, n: u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed % n
}

fn random_item(seed: &mut u64) -> CameraCaptureItem {
    const NAMES: [&str; 9] = [
        "FLIR10.jpg",
        "FLIR9.jpg",
        "FLIR5x.jpg",
        "flir10.JPG",
        "IR_3.jpg",
        "a.fff",
        "zz.jpg",
        "FLIR99999999999999999999.jpg",
        "10.jpg",
    ];
    let name = NAMES[random(seed, NAMES.len() as u64) as usize];
    let ts = [None, Some(0), Some(T), Some(T + 1)][random(seed, 4) as usize];
    item(&format!("o{}", random(seed, 5)), "DCIM", name, 1, ts)
}

#[test]
fn capture_order_is_total() {
    let mut seed = 0x9E37_79B9_7F4A_7C15;
    for _ in 0..5000 {
        let (a, b, c) = (
            random_item(&mut seed),
            random_item(&mut seed),
            random_item(&mut seed),
        );
        let (ab, bc) = (compare_newest_first(&a, &b), compare_newest_first(&b, &c));
        assert_eq!(ab, compare_newest_first(&b, &a).reverse());
        if ab != Ordering::Greater && bc != Ordering::Greater {
            assert_ne!(
                compare_newest_first(&a, &c),
                Ordering::Greater,
                "not transitive: {} / {} / {}",
                a.file_name,
                b.file_name,
                c.file_name
            );
        }
    }
    for len in 0..300 {
        let mut items: Vec<_> = (0..len).map(|_| random_item(&mut seed)).collect();
        sort_captures_newest_first(&mut items);
        assert!(items.is_sorted_by(|a, b| compare_newest_first(a, b) != Ordering::Greater));
    }
}

/// Runs `writers` threads that write the same name at once, many times over.
fn race(tag: &str, content: fn(usize) -> Vec<u8>, expected_files: usize) {
    const WRITERS: usize = 8;
    let root = std::env::temp_dir().join(format!("cb-cam-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for round in 0..40 {
        let dir = root.join(round.to_string());
        let barrier = Barrier::new(WRITERS);
        let written: Vec<(PathBuf, Vec<u8>)> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..WRITERS)
                .map(|w| {
                    let (dir, barrier) = (&dir, &barrier);
                    s.spawn(move || {
                        let bytes = content(w);
                        barrier.wait();
                        let path = write_unique_capture(dir, "FLIR0001.jpg", &bytes).unwrap();
                        (path, bytes)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for (path, bytes) in &written {
            assert!(
                std::fs::read(path).unwrap() == *bytes,
                "{} holds another writer's data",
                path.display()
            );
        }
        let files = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(files, expected_files, "round {round}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn concurrent_different_files_never_overwrite() {
    race("diff", |w| vec![w as u8; 64 * 1024], 8);
}

#[test]
fn concurrent_identical_files_share_one() {
    race("same", |_| vec![7; 64 * 1024], 1);
}
