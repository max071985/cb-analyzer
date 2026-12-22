//! A failed or repeated operation must not cost the user a board, a reference or a capture.

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use cb_core::{
    AlignmentMode, AnalysisReport, BoardProfile, BoardSide, align_to_golden, analyze_aligned_board,
};
use cb_store::{ImportPolicy, Store, StoreError};
use rusqlite::{Connection, params};
use std::collections::BTreeMap;
use std::ops::Deref;
use std::path::PathBuf;

fn sample(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../raw-data")
        .join(name);
    std::fs::read(path).unwrap()
}

struct Fixture {
    dir: PathBuf,
    store: Option<Store>,
}

impl Deref for Fixture {
    type Target = Store;
    fn deref(&self) -> &Store {
        self.store.as_ref().unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.store = None;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cb_store_safety_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fixture(tag: &str) -> Fixture {
    let dir = temp_dir(tag);
    let store = Some(Store::open(&dir).unwrap());
    Fixture { dir, store }
}

fn board(id: &str, name: &str) -> BoardProfile {
    BoardProfile {
        id: id.into(),
        name: name.into(),
        ..Default::default()
    }
}

/// A stored board "b1" with both references.
fn with_board(tag: &str) -> Fixture {
    let f = fixture(tag);
    f.upsert_profile(&board("b1", "Original")).unwrap();
    f.set_golden_rjpeg("b1", BoardSide::Front, &sample("FLIR0024.jpg"))
        .unwrap();
    f.set_golden_rjpeg("b1", BoardSide::Back, &sample("FLIR0026.jpg"))
        .unwrap();
    f
}

fn db(f: &Fixture) -> Connection {
    Connection::open(f.dir.join("cb_analyzer.db")).unwrap()
}

type Snapshot = (Vec<Vec<Option<String>>>, BTreeMap<String, Vec<u8>>);

/// Every profile and inspection column, and every blob file with its bytes.
fn snapshot(f: &Fixture) -> Snapshot {
    let conn = db(f);
    let mut rows = Vec::new();
    for (sql, columns) in [
        ("SELECT * FROM profiles ORDER BY id", 8),
        ("SELECT * FROM inspections ORDER BY id", 7),
    ] {
        let mut stmt = conn.prepare(sql).unwrap();
        let found = stmt
            .query_map([], |r| {
                (0..columns)
                    .map(|i| r.get::<_, Option<String>>(i))
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap();
        rows.extend(found.map(Result::unwrap));
    }
    (rows, blobs(f))
}

fn blobs(f: &Fixture) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(f.blobs_dir())
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().into_string().unwrap(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect()
}

fn bundle(
    f: &Fixture,
    profile: &BoardProfile,
    front: Option<&[u8]>,
    back: Option<&[u8]>,
) -> PathBuf {
    let path = f.dir.join("in.cbprofile");
    let json = serde_json::json!({
        "version": 1,
        "profile": profile,
        "golden_front_b64": front.map(|b| B64.encode(b)),
        "golden_back_b64": back.map(|b| B64.encode(b)),
    });
    std::fs::write(&path, json.to_string()).unwrap();
    path
}

fn reference(store: &Store, file: &Option<String>) -> Vec<u8> {
    std::fs::read(store.blob_path(file.as_ref().unwrap()).unwrap()).unwrap()
}

fn report(f: &Fixture, profile: &BoardProfile) -> AnalysisReport {
    let gold = f.load_golden_frame(&profile.id, BoardSide::Front).unwrap();
    let uut =
        cb_core::flir::decode_flir_rjpeg_bytes(&sample("FLIR0028.jpg"), "uut.jpg".into(), None)
            .unwrap();
    let aligned = align_to_golden(&gold, &uut, profile, Some(AlignmentMode::Handheld)).unwrap();
    analyze_aligned_board(
        &gold,
        &uut.source_name,
        &aligned.aligned_uut_temp_c,
        aligned.quality,
        BoardSide::Front,
        profile,
    )
}

fn inspect(f: &Fixture, id: &str, rep: &AnalysisReport, bytes: &[u8]) -> String {
    f.save_inspection(id, BoardSide::Front, AlignmentMode::Handheld, bytes, rep)
        .unwrap()
        .id
}

// ---- import: nothing changes on failure ----

fn assert_import_changes_nothing(tag: &str, incoming: &BoardProfile, front: &[u8], back: &[u8]) {
    let f = with_board(tag);
    let before = snapshot(&f);
    let path = bundle(&f, incoming, Some(front), Some(back));
    for policy in [ImportPolicy::Replace, ImportPolicy::Copy] {
        assert!(
            f.import_profile_bundle_with(&path, policy).is_err(),
            "{policy:?} accepted a broken bundle"
        );
        assert_eq!(snapshot(&f), before, "{policy:?} changed stored data");
    }
    assert!(f.preview_profile_bundle(&path).is_err());
}

#[test]
fn broken_front_reference_changes_nothing() {
    assert_import_changes_nothing(
        "bad_front",
        &board("b1", "Incoming"),
        b"not a capture",
        &sample("FLIR0027.jpg"),
    );
}

#[test]
fn broken_back_reference_changes_nothing() {
    assert_import_changes_nothing(
        "bad_back",
        &board("b1", "Incoming"),
        &sample("FLIR0025.jpg"),
        b"not a capture",
    );
}

#[test]
fn invalid_settings_change_nothing() {
    let mut incoming = board("b1", "Incoming");
    incoming.board_roi.w = 0.0;
    assert_import_changes_nothing(
        "bad_settings",
        &incoming,
        &sample("FLIR0025.jpg"),
        &sample("FLIR0027.jpg"),
    );
}

#[test]
fn database_failure_during_import_keeps_old_blobs_and_removes_new_ones() {
    let f = with_board("db_fail_import");
    db(&f)
        .execute_batch(
            "CREATE TRIGGER no_update BEFORE UPDATE OF golden_front_blob ON profiles
               BEGIN SELECT RAISE(ABORT, 'disk trouble'); END;",
        )
        .unwrap();
    let before = snapshot(&f);
    let path = bundle(
        &f,
        &board("b1", "Incoming"),
        Some(&sample("FLIR0025.jpg")),
        Some(&sample("FLIR0027.jpg")),
    );
    assert!(f.import_profile_bundle(&path).is_err());
    assert_eq!(snapshot(&f), before);
}

#[test]
fn oversized_bundle_is_refused() {
    let f = with_board("oversized");
    let before = snapshot(&f);
    let path = f.dir.join("huge.cbprofile");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(cb_store::MAX_BUNDLE_BYTES + 1)
        .unwrap();
    assert!(matches!(
        f.import_profile_bundle(&path),
        Err(StoreError::Validation(_))
    ));
    assert_eq!(snapshot(&f), before);
}

// ---- import policies ----

#[test]
fn create_only_refuses_an_existing_board_and_accepts_a_new_one() {
    let f = with_board("create_only");
    let before = snapshot(&f);
    let path = bundle(
        &f,
        &board("b1", "Incoming"),
        Some(&sample("FLIR0025.jpg")),
        None,
    );
    let err = f
        .import_profile_bundle_with(&path, ImportPolicy::CreateOnly)
        .expect_err("existing board was overwritten");
    assert!(err.to_string().contains("already exists"), "{err}");
    assert_eq!(snapshot(&f), before);

    let path = bundle(
        &f,
        &board("b2", "Second"),
        Some(&sample("FLIR0025.jpg")),
        None,
    );
    let rec = f
        .import_profile_bundle_with(&path, ImportPolicy::CreateOnly)
        .unwrap();
    assert_eq!(rec.profile.id, "b2");
    assert_eq!(
        reference(&f, &rec.golden_front_file),
        sample("FLIR0025.jpg")
    );
    assert!(rec.golden_back_file.is_none());
}

#[test]
fn copy_stores_under_new_ids_and_names() {
    let f = with_board("copy");
    let original = f.get_profile("b1").unwrap();
    let path = bundle(
        &f,
        &board("b1", "Original"),
        Some(&sample("FLIR0025.jpg")),
        None,
    );
    let first = f
        .import_profile_bundle_with(&path, ImportPolicy::Copy)
        .unwrap();
    let second = f
        .import_profile_bundle_with(&path, ImportPolicy::Copy)
        .unwrap();

    assert_eq!(first.profile.name, "Original (2)");
    assert_eq!(second.profile.name, "Original (3)");
    assert!(first.profile.id.starts_with("board-"));
    assert_ne!(first.profile.id, second.profile.id);
    assert_eq!(f.list_profiles().unwrap().len(), 3);
    assert_eq!(
        reference(&f, &first.golden_front_file),
        sample("FLIR0025.jpg")
    );

    let kept = f.get_profile("b1").unwrap();
    assert_eq!(kept.profile.name, "Original");
    assert_eq!(kept.golden_front_file, original.golden_front_file);
    assert_eq!(
        reference(&f, &kept.golden_back_file),
        sample("FLIR0026.jpg")
    );
}

#[test]
fn copy_keeps_long_names_within_the_limit() {
    let f = fixture("long_name");
    let name = "ы".repeat(200);
    f.upsert_profile(&board("b1", &name)).unwrap();
    let path = bundle(&f, &board("b1", &name), None, None);
    let copy = f
        .import_profile_bundle_with(&path, ImportPolicy::Copy)
        .unwrap();
    assert_eq!(copy.profile.name, format!("{} (2)", "ы".repeat(196)));
}

#[test]
fn replace_swaps_settings_and_references_and_keeps_history() {
    let f = with_board("replace");
    let rep = report(&f, &board("b1", "Original"));
    let inspection = inspect(&f, "b1", &rep, &sample("FLIR0028.jpg"));
    let old = f.get_profile("b1").unwrap();
    let path = bundle(
        &f,
        &board("b1", "Incoming"),
        Some(&sample("FLIR0025.jpg")),
        None,
    );
    let rec = f
        .import_profile_bundle_with(&path, ImportPolicy::Replace)
        .unwrap();

    assert_eq!(rec.profile.name, "Incoming");
    assert_eq!(rec.created_at, old.created_at);
    assert_eq!(
        reference(&f, &rec.golden_front_file),
        sample("FLIR0025.jpg")
    );
    assert!(rec.golden_back_file.is_none());
    assert_eq!(f.list_inspections("b1", 10).unwrap()[0].id, inspection);
    assert_eq!(blobs(&f).len(), 2, "one new reference and one capture");
}

#[test]
fn export_and_import_round_trip_both_sides() {
    let f = with_board("round_trip");
    let out = f
        .export_profile_bundle("b1", f.dir.join("export"))
        .unwrap();
    let other = fixture("round_trip_other");
    let rec = other.import_profile_bundle(&out).unwrap();
    assert_eq!(rec.profile.name, "Original");
    assert_eq!(
        reference(&other, &rec.golden_front_file),
        sample("FLIR0024.jpg")
    );
    assert_eq!(
        reference(&other, &rec.golden_back_file),
        sample("FLIR0026.jpg")
    );
}

#[test]
fn preview_reports_the_existing_board_without_changing_it() {
    let f = with_board("preview");
    let before = snapshot(&f);
    let path = bundle(
        &f,
        &board("b1", "Incoming"),
        Some(&sample("FLIR0025.jpg")),
        None,
    );
    let preview = f.preview_profile_bundle(&path).unwrap();
    assert_eq!(preview.profile.name, "Incoming");
    assert!(preview.has_front);
    assert!(!preview.has_back);
    assert_eq!(preview.existing.unwrap().profile.name, "Original");
    assert_eq!(snapshot(&f), before);

    db(&f)
        .execute("UPDATE profiles SET profile_json = '{'", [])
        .unwrap();
    let preview = f.preview_profile_bundle(&path).unwrap();
    assert_eq!(
        preview.existing.expect("unreadable board").profile.name,
        "Original"
    );

    let path = bundle(&f, &board("b9", "New"), None, None);
    assert!(
        f.preview_profile_bundle(&path)
            .unwrap()
            .existing
            .is_none()
    );
}

// ---- blob cleanup ----

#[test]
fn failed_reference_update_keeps_the_old_blob_and_removes_the_new_one() {
    let f = with_board("golden_fail");
    db(&f)
        .execute_batch(
            "CREATE TRIGGER no_update BEFORE UPDATE ON profiles
               BEGIN SELECT RAISE(ABORT, 'disk trouble'); END;",
        )
        .unwrap();
    let before = snapshot(&f);
    assert!(
        f.set_golden_rjpeg("b1", BoardSide::Front, &sample("FLIR0025.jpg"))
            .is_err()
    );
    assert_eq!(snapshot(&f), before);
}

#[test]
fn inspection_of_a_deleted_board_leaves_no_blob() {
    let f = with_board("orphan");
    let rep = report(&f, &board("b1", "Original"));
    f.delete_profile("b1").unwrap();
    let saved = f.save_inspection(
        "b1",
        BoardSide::Front,
        AlignmentMode::Handheld,
        &sample("FLIR0028.jpg"),
        &rep,
    );
    assert!(saved.is_err());
    assert!(blobs(&f).is_empty(), "left: {:?}", blobs(&f).keys());
}

// ---- unreadable rows ----

#[test]
fn an_unreadable_board_does_not_hide_the_others_and_can_be_deleted() {
    let f = with_board("bad_row");
    f.upsert_profile(&board("good", "Good")).unwrap();
    f.upsert_profile(&board("blob-row", "Binary")).unwrap();
    let conn = db(&f);
    conn.execute("UPDATE profiles SET profile_json = '{' WHERE id = 'b1'", [])
        .unwrap();
    conn.execute(
        "UPDATE profiles SET profile_json = x'ff00' WHERE id = 'blob-row'",
        [],
    )
    .unwrap();

    let list = f.list_profiles().expect("one bad row hid the list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].profile.id, "good");
    let mut unreadable = f.unreadable_profiles().unwrap();
    unreadable.sort();
    assert_eq!(unreadable, ["b1", "blob-row"]);
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 3, "listing must not delete");

    f.delete_profile("b1").expect("delete unreadable board");
    assert_eq!(f.unreadable_profiles().unwrap(), ["blob-row"]);
    assert!(blobs(&f).is_empty());
}

#[test]
fn an_unreadable_history_row_does_not_hide_the_others() {
    let f = with_board("bad_history");
    let rep = report(&f, &board("b1", "Original"));
    let ids: Vec<String> = (0..3)
        .map(|i| inspect(&f, "b1", &rep, &[i]))
        .collect();
    db(&f)
        .execute(
            "UPDATE inspections SET report_json = '{' WHERE id = ?1",
            params![ids[2]],
        )
        .unwrap();

    let all = f.list_inspections("b1", 10).expect("one bad row hid history");
    assert_eq!(all.len(), 2);
    let listed = f.list_inspections("b1", 1).expect("one bad row hid history");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, ids[1], "the limit counts readable rows");
    assert_eq!(f.unreadable_inspections("b1").unwrap(), [ids[2].clone()]);
}

// ---- history removal ----

#[test]
fn inspections_are_removed_only_on_request() {
    let f = with_board("prune");
    let rep = report(&f, &board("b1", "Original"));
    let ids: Vec<String> = (0..5)
        .map(|i| inspect(&f, "b1", &rep, &[i]))
        .collect();
    let uut = |id: &str| f.blobs_dir().join(format!("uut_{id}.jpg"));

    f.delete_inspection(&ids[4]).unwrap();
    assert!(!uut(&ids[4]).exists());
    assert!(matches!(
        f.delete_inspection(&ids[4]),
        Err(StoreError::NotFound(_))
    ));

    assert_eq!(f.prune_inspections("b1", 2).unwrap(), 2);
    let left: Vec<String> = f
        .list_inspections("b1", 10)
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(left, [ids[3].clone(), ids[2].clone()]);
    assert!(uut(&ids[3]).exists() && uut(&ids[2]).exists());
    assert!(!uut(&ids[1]).exists() && !uut(&ids[0]).exists());
    assert_eq!(blobs(&f).len(), 4, "two references and two captures");
    assert_eq!(f.prune_inspections("b1", 2).unwrap(), 0);
}

// ---- existing data ----

#[test]
fn database_written_with_the_current_schema_opens_unchanged() {
    const SCHEMA: &str = "
        CREATE TABLE profiles (
          id TEXT PRIMARY KEY,
          name TEXT NOT NULL,
          revision TEXT NOT NULL,
          profile_json TEXT NOT NULL,
          golden_front_blob TEXT,
          golden_back_blob TEXT,
          created_at TEXT NOT NULL,
          updated_at TEXT NOT NULL
        );
        CREATE TABLE inspections (
          id TEXT PRIMARY KEY,
          profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
          side TEXT NOT NULL,
          mode TEXT NOT NULL,
          uut_blob TEXT NOT NULL,
          report_json TEXT NOT NULL,
          created_at TEXT NOT NULL
        );";

    // A report as saved before verdicts and notices existed.
    let source = with_board("old_report");
    let mut old_report =
        serde_json::to_value(report(&source, &board("b1", "Original"))).unwrap();
    let fields = old_report.as_object_mut().unwrap();
    fields.remove("verdict");
    fields.remove("notices");

    let dir = temp_dir("old_db");
    std::fs::create_dir_all(dir.join("blobs")).unwrap();
    std::fs::write(dir.join("blobs/golden_old.jpg"), sample("FLIR0024.jpg")).unwrap();
    let conn = Connection::open(dir.join("cb_analyzer.db")).unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO profiles VALUES ('old', 'Old board', 'Rev 1', ?1,
           'golden_old.jpg', NULL, '100', '200')",
        params![serde_json::to_string(&board("old", "Old board")).unwrap()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO inspections VALUES
           ('i1', 'old', '\"front\"', '\"handheld\"', 'uut_i1.jpg', ?1, '300')",
        params![old_report.to_string()],
    )
    .unwrap();
    drop(conn);

    let f = Fixture {
        store: Some(Store::open(&dir).unwrap()),
        dir,
    };
    let list = f.list_profiles().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].profile.name, "Old board");
    assert_eq!(list[0].golden_front_file.as_deref(), Some("golden_old.jpg"));
    assert_eq!(
        (list[0].created_at.as_str(), list[0].updated_at.as_str()),
        ("100", "200")
    );
    f.load_golden_frame("old", BoardSide::Front).unwrap();
    let history = f.list_inspections("old", 10).unwrap();
    assert_eq!(history.len(), 1);
    assert!(history[0].report.verdict.is_none());
    assert!(f.unreadable_profiles().unwrap().is_empty());
    assert!(f.unreadable_inspections("old").unwrap().is_empty());

    let schema: Vec<String> = db(&f)
        .prepare("SELECT sql FROM sqlite_master WHERE type = 'table' ORDER BY name DESC")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let expected: Vec<&str> = SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()).collect();
    assert_eq!(schema, expected);
}
