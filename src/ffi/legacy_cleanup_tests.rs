//! Isolated regression tests for legacy cleanup boundaries. No real home scan
//! or real Trash execution is used by these tests.
use super::*;

#[test]
fn app_store_legacy_reads_reject_before_discovery_or_callbacks() {
    // Both checks precede any endpoint invocation: a missing/broken guard must
    // fail this test without inspecting the developer's real Home or Trash.
    assert!(matches!(
        EmeraldEngine::require_legacy_scan_authority(),
        Err(EmeraldError::PermissionDenied { .. })
    ));
    let source = include_str!("engine.rs");
    for method in [
        "scan_junk",
        "scan_junk_with_progress",
        "smart_scan",
        "smart_scan_cancellable",
        "scan_dev_junk",
        "scan_mail_attachments",
        "scan_trash",
        "scan_browsers",
        "scan_cloud",
        "scan_extensions",
        "scan_privacy_traces",
        "scan_installers",
        "scan_ios_backups",
        "scan_broken_login_items",
        "scan_app_leftovers",
        "list_startup_items",
        "get_tips",
        "get_tips_report",
    ] {
        let declaration = source.split(&format!("pub fn {method}(")).nth(1).unwrap();
        assert!(
            declaration
                .split_once('{')
                .unwrap()
                .1
                .trim_start()
                .starts_with("Self::require_legacy_scan_authority()?;"),
            "{method} must reject before implicit filesystem discovery"
        );
    }
    fn denied<T>(result: Result<T, EmeraldError>) {
        assert!(matches!(result, Err(EmeraldError::PermissionDenied { .. })));
    }
    struct NoProgress;
    impl FfiProgressCallback for NoProgress {
        fn on_progress(&self, _: FfiProgressInfo) {
            panic!("rejected scan emitted progress");
        }
    }
    let engine = EmeraldEngine::new();
    let token = CancellationToken::new();
    denied(engine.scan_junk(false));
    denied(engine.scan_junk_with_progress(false, Box::new(NoProgress), &token));
    denied(engine.smart_scan());
    denied(engine.smart_scan_cancellable(&token));
    denied(engine.scan_dev_junk());
    denied(engine.scan_mail_attachments(1));
    denied(engine.scan_trash());
    denied(engine.scan_browsers());
    denied(engine.scan_cloud());
    denied(engine.scan_extensions());
    denied(engine.scan_privacy_traces());
    denied(engine.scan_installers());
    denied(engine.scan_ios_backups());
    denied(engine.scan_broken_login_items());
    denied(engine.scan_app_leftovers("untrusted-not-an-inventory-id".into()));
    denied(engine.list_startup_items());
    denied(engine.get_tips());
    denied(engine.get_tips_report());
}

#[test]
fn app_store_raw_scanner_preview_is_not_selected_root_authority() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let file = root.join("sentinel.log");
    std::fs::write(&file, b"unchanged").unwrap();
    let engine = EmeraldEngine::new();
    // A raw preview is not scoped/opaque review authority, even for otherwise
    // allowed features. No execution or home scan, even if this test regresses.
    for feature in [
        FfiFeature::SystemJunkClean,
        FfiFeature::SpaceLensDelete,
        FfiFeature::LargeOldFilesClean,
        FfiFeature::DownloadsClean,
        FfiFeature::SimilarImagesClean,
        FfiFeature::DuplicatesClean,
    ] {
        engine
            .install_cleanup_preview_with_roots(
                feature,
                vec![EmeraldEngine::preview_file(file.clone(), 9, true)],
                vec![root.clone()],
            )
            .unwrap();
        assert!(
            matches!(
                engine.prepare_ffi_cleanup_plan(
                    vec![file.display().to_string()],
                    &FfiCleanupOptions {
                        use_trash: true,
                        secure_delete: false,
                        force: false,
                        dry_run: true,
                    },
                    feature,
                ),
                Err(EmeraldError::PermissionDenied { .. })
            ),
            "raw preview is not selected-root authority: {feature:?}"
        );
    }
    assert_eq!(std::fs::read(file).unwrap(), b"unchanged");
}

#[test]
fn deferred_app_store_mutations_reject_at_the_shared_authority_guard() {
    // Exercise the production guard, not the legacy endpoints: a regression
    // must never launch implicit home discovery, browser Quit, or file changes.
    for feature in [
        FfiFeature::BrowserPrivacyClean,
        FfiFeature::PrivacyTracesClean,
        FfiFeature::ExtensionRemove,
        FfiFeature::CloudEvict,
        FfiFeature::IosBackupsClean,
    ] {
        assert!(
            matches!(
                EmeraldEngine::require_legacy_cleanup_authority(feature),
                Err(EmeraldError::PermissionDenied { .. })
            ),
            "deferred mutation must fail closed: {feature:?}"
        );
    }
}

#[test]
fn cleanup_outcome_legacy_activity_never_records_incomplete_or_preview_as_success() {
    let fixture = tempfile::tempdir().unwrap();
    let log = crate::activity::ActivityLog::with_path(fixture.path().join("activity.jsonl"));
    for feature in [FfiFeature::DevJunkClean, FfiFeature::EmptyTrash] {
        let partial = crate::models::CleanupResult::completed_from_plan(
            2,
            1,
            4,
            None,
            crate::cleaner::DeletionMode::PermanentDelete,
            vec!["fixture failure".into()],
            Duration::ZERO,
        );
        record_cleanup_for_feature_to(&log, feature, &partial);
        let preview = crate::models::CleanupResult::preview(
            2,
            9,
            crate::cleaner::DeletionMode::PermanentDelete,
        );
        record_cleanup_for_feature_to(&log, feature, &preview);
    }
    assert!(
        log.all().is_empty(),
        "incomplete work must not become a normal success event"
    );
    let completed = crate::models::CleanupResult::completed_from_plan(
        1,
        1,
        4,
        None,
        crate::cleaner::DeletionMode::PermanentDelete,
        vec![],
        Duration::ZERO,
    );
    record_cleanup_for_feature_to(&log, FfiFeature::DevJunkClean, &completed);
    let events = log.all();
    assert_eq!(events.len(), 1);
    assert_eq!(
        (events[0].items_removed, events[0].logical_bytes_removed),
        (1, 4)
    );
}

#[test]
fn cleanup_outcome_ffi_dev_junk_never_turns_partial_into_success() {
    let partial = crate::models::CleanupResult::completed_from_plan(
        2,
        1,
        4,
        None,
        crate::cleaner::DeletionMode::PermanentDelete,
        vec!["fixture deletion failed".into()],
        Duration::ZERO,
    );
    let error = EmeraldEngine::ffi_dev_junk_result(&partial).unwrap_err();
    let EmeraldError::CleanupFailed { msg } = error else {
        panic!("expected cleanup failure");
    };
    assert!(msg.contains("1 of 2"));
    assert!(msg.contains("4 logical bytes"));
    assert!(msg.contains("fixture deletion failed"));
}

#[test]
fn cleanup_outcome_ffi_dev_junk_preview_does_not_report_deleted_locations() {
    let preview =
        crate::models::CleanupResult::preview(2, 23, crate::cleaner::DeletionMode::PermanentDelete);
    let result = EmeraldEngine::ffi_dev_junk_result(&preview).unwrap();
    assert_eq!((result.locations_cleaned, result.bytes_freed), (0, 23));
}

#[test]
fn cleanup_outcome_ffi_trash_preserves_actual_partial_receipt() {
    let partial = crate::models::CleanupResult::completed_from_plan(
        3,
        1,
        4,
        None,
        crate::cleaner::DeletionMode::PermanentDelete,
        vec!["first failed".into(), "second failed".into()],
        Duration::ZERO,
    );
    let result = EmeraldEngine::ffi_cleanup_result(
        partial,
        crate::cleaner::MutationOperation::PermanentDelete,
        false,
    );
    assert_eq!(
        (
            result.planned_files,
            result.files_deleted,
            result.logical_bytes_removed
        ),
        (3, 1, 4)
    );
    assert_eq!(result.errors, ["first failed", "second failed"]);
    assert!(!result.available_capacity_measured);
}

#[test]
fn cleanup_outcome_app_store_legacy_dry_run_endpoints_reject_without_scanning() {
    let fixture = tempfile::tempdir().unwrap();
    let file = fixture.path().join("sentinel");
    std::fs::write(&file, b"unchanged").unwrap();
    let paths = vec![file.display().to_string()];
    let engine = EmeraldEngine::new();
    // Dry-run arguments are deliberately retained, so removing a gate cannot
    // make this regression delete user caches during a future test failure.
    assert!(matches!(
        engine.clean_dev_junk(paths.clone(), true),
        Err(EmeraldError::PermissionDenied { .. })
    ));
    assert!(matches!(
        engine.clean_broken_preferences(paths.clone(), true),
        Err(EmeraldError::PermissionDenied { .. })
    ));
    assert!(matches!(
        engine.clean_installers(paths, true),
        Err(EmeraldError::PermissionDenied { .. })
    ));
    // Do not call empty_trash in a regression: its old signature has no
    // fixture/scope parameter. Test its shared boundary without touching home.
    assert!(matches!(
        EmeraldEngine::require_legacy_cleanup_authority(FfiFeature::EmptyTrash),
        Err(EmeraldError::PermissionDenied { .. })
    ));
    assert_eq!(std::fs::read(file).unwrap(), b"unchanged");
}

#[test]
fn cleanup_outcome_app_store_rejects_legacy_mail_and_screenshot_previews() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let path = root.join("owned-fixture.txt");
    std::fs::write(&path, b"keep").unwrap();
    let engine = EmeraldEngine::new();
    for feature in [
        FfiFeature::MailAttachmentsClean,
        FfiFeature::ScreenshotsClean,
    ] {
        engine
            .install_cleanup_preview_with_roots(
                feature,
                vec![crate::models::FileInfo {
                    path: path.clone(),
                    size: 4,
                    category: crate::models::JunkCategory::SystemJunk,
                    modified: None,
                    is_safe_to_delete: true,
                }],
                vec![root.clone()],
            )
            .unwrap();
        let result = engine.prepare_ffi_cleanup_plan(
            vec![path.display().to_string()],
            &FfiCleanupOptions {
                use_trash: false,
                secure_delete: false,
                force: false,
                dry_run: true,
            },
            feature,
        );
        assert!(
            matches!(result, Err(EmeraldError::PermissionDenied { .. })),
            "legacy home-path preview must not authorize App Store cleanup: {feature:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
    }
}
