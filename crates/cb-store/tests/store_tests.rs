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

    let bundle_path = tmp.join("export.cbprofile");
    store
        .export_profile_bundle(&prof.id, &bundle_path)
        .expect("export bundle");
    store.delete_profile(&prof.id).expect("delete");
    assert!(store.list_profiles().unwrap().is_empty());

    let imported = store
        .import_profile_bundle(&bundle_path)
        .expect("import bundle");
    assert_eq!(imported.profile.id, prof.id);
    assert!(imported.golden_front_file.is_some());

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
