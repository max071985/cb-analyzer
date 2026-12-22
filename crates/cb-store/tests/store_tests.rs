use cb_core::{
    AlignmentMode, BoardProfile, BoardSide, align_to_golden, analyze_aligned_board,
};
use cb_store::{Store, StoreError};
use std::path::PathBuf;

fn raw_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("raw-data")
        .join(name)
}

#[test]
fn store_crud_golden_inspection_and_bundle_roundtrip() {
    let tmp = std::env::temp_dir().join(format!("cb_store_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let store = Store::open(&tmp).expect("open store");

    let prof = BoardProfile {
        id: "test-board-1".into(),
        name: "Test Board".into(),
        ..Default::default()
    };
    store.upsert_profile(&prof).expect("upsert");

    let list = store.list_profiles().expect("list");
    assert_eq!(list.len(), 1);

    let f24_bytes = std::fs::read(raw_path("FLIR0024.jpg")).unwrap();
    let f28_bytes = std::fs::read(raw_path("FLIR0028.jpg")).unwrap();
    let (rec, g_frame) = store
        .set_golden_rjpeg(&prof.id, BoardSide::Front, &f24_bytes)
        .expect("set golden front");
    assert!(rec.golden_front_file.is_some());

    let loaded_g = store
        .load_golden_frame(&prof.id, BoardSide::Front)
        .expect("load golden");
    assert_eq!(loaded_g.thermal_width, g_frame.thermal_width);

    let u_frame = cb_core::flir::decode_flir_rjpeg_bytes(&f28_bytes, "FLIR0028.jpg".into(), None)
        .unwrap();
    let aligned = align_to_golden(&loaded_g, &u_frame, &prof, Some(AlignmentMode::Handheld))
        .unwrap();
    let rep = analyze_aligned_board(
        &loaded_g,
        &u_frame.source_name,
        &aligned.aligned_uut_temp_c,
        aligned.quality,
        BoardSide::Front,
        &prof,
    );
    store
        .save_inspection(&prof.id, BoardSide::Front, AlignmentMode::Handheld, &f28_bytes, &rep)
        .expect("save inspection");
    let hist = store.list_inspections(&prof.id, 10).expect("list inspections");
    assert_eq!(hist.len(), 1);

    let bundle_path = store
        .export_profile_bundle(&prof.id, tmp.join("export"))
        .expect("export bundle");
    assert_eq!(bundle_path.file_name().unwrap(), "export.cbprofile");
    let old_gold_blob = store.blob_path(rec.golden_front_file.as_ref().unwrap()).unwrap();
    let old_uut_blob = store.blob_path(&hist[0].uut_file).unwrap();
    assert!(old_gold_blob.exists());
    assert!(old_uut_blob.exists());

    store.delete_profile(&prof.id).expect("delete");
    assert!(store.list_profiles().unwrap().is_empty());
    assert!(!old_gold_blob.exists(), "golden blob should be removed on delete_profile");
    assert!(!old_uut_blob.exists(), "inspection blob should be removed on delete_profile");

    let imported = store
        .import_profile_bundle(&bundle_path)
        .expect("import bundle");
    assert_eq!(imported.profile.id, prof.id);
    let imported_front = store
        .blob_path(imported.golden_front_file.as_ref().unwrap())
        .unwrap();
    assert!(imported_front.exists());

    // Re-importing a bundle over the same profile ID with golden_front_b64: None clears the old ref
    let cleared_bundle = tmp.join("cleared.cbprofile");
    std::fs::write(
        &cleared_bundle,
        serde_json::to_string(&serde_json::json!({
            "version": 1,
            "profile": prof,
            "golden_front_b64": null,
            "golden_back_b64": null
        }))
        .unwrap(),
    )
    .unwrap();
    let cleared = store
        .import_profile_bundle(&cleared_bundle)
        .expect("import cleared bundle");
    assert!(cleared.golden_front_file.is_none(), "stale front ref should be cleared");
    assert!(!imported_front.exists(), "stale front blob should be removed");

    // Security validations: reject traversal blob names and unsupported bundle versions
    assert!(matches!(
        store.blob_path("../evil.jpg"),
        Err(StoreError::Validation(_))
    ));
    let bad_bundle = tmp.join("bad_ver.cbprofile");
    std::fs::write(
        &bad_bundle,
        serde_json::to_string(&serde_json::json!({
            "version": 99,
            "profile": prof,
            "golden_front_b64": null,
            "golden_back_b64": null
        }))
        .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        store.import_profile_bundle(&bad_bundle),
        Err(StoreError::Validation(_))
    ));

    let _ = std::fs::remove_dir_all(&tmp);
}

/// A copy of `cb_analyzer.db` alone would miss what is still in the write-ahead log.
#[test]
fn backup_holds_every_board_capture_and_recent_change() {
    let root = std::env::temp_dir().join(format!("cb_store_backup_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = Store::open(root.join("data")).expect("open store");
    let prof = BoardProfile { id: "b1".into(), name: "Плата 1".into(), ..Default::default() };
    store.upsert_profile(&prof).expect("upsert");
    let bytes = std::fs::read(raw_path("FLIR0024.jpg")).unwrap();
    store.set_golden_rjpeg("b1", BoardSide::Front, &bytes).expect("reference");
    assert!(std::fs::metadata(root.join("data/cb_analyzer.db-wal")).unwrap().len() > 0);

    let copy = root.join("copy 'quoted'");
    store.backup_to(&copy).expect("backup");
    // What happens to the original afterwards does not reach the copy.
    store.delete_profile("b1").expect("delete");
    assert_eq!(store.counts().unwrap(), (0, 0));

    let restored = Store::open(&copy).expect("open the copy");
    assert_eq!(restored.counts().unwrap(), (1, 0));
    assert_eq!(restored.get_profile("b1").unwrap().profile.name, "Плата 1");
    restored.load_golden_frame("b1", BoardSide::Front).expect("reference in the copy");
    assert!(store.backup_to(&copy).is_err(), "an existing backup is never overwritten");
    drop((store, restored));
    let _ = std::fs::remove_dir_all(&root);
}
