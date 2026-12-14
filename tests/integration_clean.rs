//! Integration tests for clean operations

mod common;

use emerald_core::cleaner::{
    resolve_cleanup_mode, CleanError, Cleaner, CleanupFeature, DeletionMode, MutationScope,
};
use emerald_core::config::Config;
use emerald_core::models::{CleanupOptions, FileInfo, JunkCategory};

#[test]
fn test_clean_preview_does_not_delete() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let file_path = temp_dir.path().join("test_junk.log");
    std::fs::write(&file_path, "junk data here").unwrap();

    let files = vec![FileInfo {
        path: file_path.clone(),
        size: 14,
        category: JunkCategory::UserLogFiles,
        modified: None,
        is_safe_to_delete: true,
    }];

    let options = CleanupOptions::preview();
    let cleaner = Cleaner::new();
    let result = cleaner.preview(&files, &options);

    // Preview should not actually delete the file
    assert!(file_path.exists(), "File should still exist after preview");
    assert_eq!(result.files_deleted, 0); // preview performs no mutation
    assert_eq!(result.planned_files, 1);
    assert!(result.is_dry_run);
    assert_eq!(result.bytes_freed, 14);
}

#[test]
fn test_clean_permanent_delete() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let file_path = temp_dir.path().join("to_delete.tmp");
    std::fs::write(&file_path, "delete me").unwrap();

    let files = vec![FileInfo {
        path: file_path.clone(),
        size: 9,
        category: JunkCategory::SystemJunk,
        modified: None,
        is_safe_to_delete: true,
    }];

    let cleaner = Cleaner::new();
    let plan = cleaner
        .prepare_cleanup(
            &files,
            &CleanupOptions::permanent(),
            MutationScope::confined_to(temp_dir.path()).unwrap(),
        )
        .unwrap();
    let result = cleaner.execute_cleanup(plan).unwrap();

    assert!(!file_path.exists(), "File should be deleted");
    assert_eq!(result.files_deleted, 1);
    assert_eq!(result.bytes_freed, 9);
    assert_eq!(result.logical_bytes_removed, 9);
    assert_eq!(result.bytes_ready_to_reclaim, 0);
    assert_eq!(result.mode, DeletionMode::PermanentDelete);
}

#[test]
fn test_clean_empty_file_list() {
    let files: Vec<FileInfo> = vec![];
    let cleaner = Cleaner::new();
    let plan = cleaner
        .prepare_cleanup(&files, &CleanupOptions::permanent(), MutationScope::empty())
        .unwrap();
    let result = cleaner.execute_cleanup(plan).unwrap();

    assert_eq!(result.files_deleted, 0);
    assert_eq!(result.bytes_freed, 0);
    assert!(result.is_success());
}

#[test]
fn typed_single_file_permanent_delete_removes_without_creating_a_trash_entry() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let file_path = temp_dir.path().join(format!(
        "emerald-permanent-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::write(&file_path, b"permanent").unwrap();
    let trash_entry = emerald_core::home_dir()
        .map(|home| home.join(".Trash").join(file_path.file_name().unwrap()));

    Cleaner::new()
        .delete_file(&file_path, DeletionMode::PermanentDelete)
        .unwrap();

    assert!(!file_path.exists());
    if let Some(trash_entry) = trash_entry {
        assert!(
            !trash_entry.exists(),
            "permanent deletion must not create a matching Trash entry"
        );
    }
}

#[test]
fn single_file_delete_rejects_specialized_modes_without_mutation() {
    for mode in [
        DeletionMode::Quarantine,
        DeletionMode::PlatformManaged,
        DeletionMode::Transform,
    ] {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file_path = temp_dir.path().join("must-remain.txt");
        std::fs::write(&file_path, b"keep").unwrap();

        let error = Cleaner::new()
            .delete_file(&file_path, mode)
            .expect_err("specialized mode must not enter generic deletion");

        assert!(matches!(error, CleanError::CleanupMode(_)));
        assert!(file_path.exists());
    }
}

#[test]
fn legacy_cleanup_preference_cannot_override_the_feature_policy() {
    let mut config = Config::default();
    // Caches and logs come back: deleted at once; personal files go to the Trash
    // (user decision 2026-11-19). The old preference changes neither.
    for use_trash in [true, false] {
        config.cleanup.use_trash = use_trash;
        assert_eq!(
            resolve_cleanup_mode(CleanupFeature::SystemJunk, None).unwrap(),
            DeletionMode::PermanentDelete
        );
        assert_eq!(
            resolve_cleanup_mode(CleanupFeature::LargeOldFiles, None).unwrap(),
            DeletionMode::Trash
        );
    }
}

#[test]
fn cleanup_result_deserializes_legacy_json_with_typed_defaults() {
    let result: emerald_core::models::CleanupResult =
        serde_json::from_str(r#"{"files_deleted":1,"bytes_freed":5,"errors":[],"duration":0.0}"#)
            .unwrap();

    assert_eq!(result.logical_bytes_removed, 0);
    assert_eq!(result.available_capacity_delta, None);
    assert_eq!(result.bytes_ready_to_reclaim, 0);
    assert_eq!(result.mode, DeletionMode::PermanentDelete);
}
