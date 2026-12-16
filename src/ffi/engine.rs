//! EmeraldEngine — the main FFI object exposed to Swift/Kotlin.
//!
//! All methods on `EmeraldEngine` are exported via UniFFI and
//! represent the full API surface available to the GUI layer.

#[cfg(all(test, feature = "app-store"))]
#[path = "exclusions_tests.rs"]
mod exclusions_tests;
#[cfg(all(test, feature = "app-store"))]
#[path = "installed_app_icon_tests.rs"]
mod installed_app_icon_tests;
#[cfg(all(test, feature = "app-store"))]
#[path = "legacy_cleanup_tests.rs"]
mod legacy_cleanup_tests;
#[cfg(all(test, feature = "app-store"))]
#[path = "selected_large_files_tests.rs"]
mod selected_large_files_tests;
#[cfg(all(test, feature = "app-store"))]
#[path = "selected_related_tests.rs"]
mod selected_related_tests;

fn related_access(access: RelatedAccess) -> FfiApplicationRelatedAccess {
    match access {
        RelatedAccess::Readable => FfiApplicationRelatedAccess::Readable,
        RelatedAccess::PermissionRequired => FfiApplicationRelatedAccess::PermissionRequired,
        RelatedAccess::Inaccessible => FfiApplicationRelatedAccess::Inaccessible,
        RelatedAccess::Protected => FfiApplicationRelatedAccess::Protected,
        RelatedAccess::Skipped => FfiApplicationRelatedAccess::Skipped,
        RelatedAccess::Partial => FfiApplicationRelatedAccess::Partial,
        RelatedAccess::Failed => FfiApplicationRelatedAccess::Failed,
    }
}

#[path = "selected_dev_junk.rs"]
mod selected_dev_junk;
#[path = "selected_mail.rs"]
mod selected_mail;
#[path = "selected_preferences.rs"]
mod selected_preferences;
#[path = "selected_related_cleanup.rs"]
mod selected_related_cleanup;
#[path = "selected_security.rs"]
mod selected_security;
pub use selected_security::*;
#[path = "ai_workspace.rs"]
mod ai_workspace;
pub use ai_workspace::*;
#[path = "trash_history.rs"]
mod trash_history;

use crate::ffi::types::FfiApplicationRelatedOrigin;
use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::ffi::types::{
    FfiApplicationInventoryCoverage, FfiApplicationInventoryResult, FfiApplicationInventoryRoot,
    FfiApplicationInventoryRootState, FfiApplicationInventoryStatus,
};
use rand::TryRngCore;

use crate::cleaner::{
    CleanError, Cleaner, FileIdentity, MutationExecutionOutcome, MutationExecutionTerminal,
    MutationFailureReason, MutationTargetTerminal,
};
use crate::cloud::CloudScanner;
use crate::extensions::ExtensionsManager;
use crate::mail::MailCleaner;
use crate::models::protection::ScanDepth;
use crate::models::{CleanupOptions, ScanOptions};
use crate::monitor::battery::BatteryMonitor;
use crate::monitor::devices::{DeviceMonitor, DeviceType};
use crate::monitor::network::NetworkMonitor;
use crate::monitor::Monitor;
use crate::monitor::ProcessManager;
use crate::privacy::PrivacyCleaner;
use crate::protection::MalwareScanner;
#[cfg(not(feature = "app-store"))]
use crate::protection::{AgentClientError, AgentCommand, PersistentAgentClient};
use crate::scanner::disk_analyzer::DiskAnalyzer;
use crate::scanner::downloads::{
    DownloadsScanner, SelectedDownloadsBudget, SelectedDownloadsProgress,
    SelectedDownloadsProgressPhase,
};
use crate::scanner::similar_images::SimilarImageConfig;
use crate::scanner::Scanner;
use crate::scanner::{DuplicateFinder, SimilarImageScanner};
use crate::scanner::{FindCriteria, LargeFileFinder};
use crate::scheduler::SchedulerManager;
#[cfg(not(feature = "app-store"))]
use crate::speed::SpeedOptimizer;
use crate::startup::StartupManager;
use crate::tips::TipsEngine;
use crate::trash::TrashCleaner;
use crate::uninstaller::{
    scan_selected_related, AppResetCapability, LeftoverOwnership, RelatedAccess, ResetCategory,
    UninstallCapability, Uninstaller,
};
use crate::updater::scheduler::UpdateScheduler;
use crate::updater::{UpdateExecOptions, Updater};

use super::converters::{
    FfiAutoCleanupSchedule, FfiBrowser, FfiQuarantineAction, FfiQuarantineReviewAction,
    FfiScanDepth,
};
use super::error::EmeraldError;
use super::progress::{
    BoundedProgressSender, CancellationToken, FfiProgressCallback, FfiProgressInfo,
    FfiSmartCareProgressCallback,
};
use super::selected_root::{
    SelectedNodeKind, SelectedRootError, SelectedRootLease, SelectedRootRegistry,
};
use super::smart_care::{
    prepare_smart_care_scan, run_smart_care_request_with_context, SmartCareRunContext,
    SmartCareSessionStore,
};
#[cfg(any(not(test), feature = "app-store"))]
use super::storage_exclusions::StoreExclusionSource;
use super::storage_exclusions::{
    relative_path_digest, root_fingerprint, PathExclusionAdd, StorageExclusionStore,
    StoredPathExclusion,
};
use super::types::{
    FfiActivityEvent, FfiActivityKindStat, FfiActivitySummary, FfiAppClassification,
    FfiAppLeftovers, FfiAppResetPreview, FfiAppResetResult, FfiAppUpdateResult,
    FfiApplicationRelatedAccess, FfiApplicationRelatedClassification,
    FfiApplicationRelatedEvidenceStrength, FfiApplicationRelatedFile, FfiApplicationRelatedIssue,
    FfiApplicationRelatedScanResult, FfiApplicationRelatedStatus, FfiBatchUninstallResult,
    FfiBatchUpdateResult, FfiBatteryInfo, FfiBrokenLoginItem, FfiBrokenLoginItemsResult,
    FfiBrokenPreference, FfiBrokenPreferencesCleanResult, FfiBrokenPreferencesResult,
    FfiBrowserData, FfiCategoryCount, FfiCleanupOptions, FfiCleanupResult, FfiCloudEvictResult,
    FfiCloudFile, FfiCloudProvider, FfiCloudProviderSummary, FfiCloudScanResult,
    FfiConnectedDevice, FfiDeactivateResult, FfiDeletionMode, FfiDeletionPolicy,
    FfiDetectionSignal, FfiDevJunkCategory, FfiDevJunkCleanResult, FfiDevJunkItem,
    FfiDevJunkScanResult, FfiDeviceType, FfiDevicesSummary, FfiDiskAnalysisResult,
    FfiDiskUsageEntry, FfiDownloadReviewCategory, FfiDownloadReviewItem, FfiDuplicateCandidate,
    FfiDuplicateGroup, FfiDuplicateScanMetrics, FfiDuplicateScanResult, FfiExtensionInfo,
    FfiExtensionsScanResult, FfiFeature, FfiFeedOperationReason, FfiFeedOperationResult,
    FfiFeedOperationTerminal, FfiFileInfo, FfiInstalledApp, FfiInstalledAppIconCallback,
    FfiInstallerItem, FfiInstallersCleanResult, FfiInstallersResult, FfiIosBackup,
    FfiIosBackupResult, FfiLargeFile, FfiLargeFileScanResult, FfiLargeFileSkippedFolder,
    FfiLargeFileSkippedKind, FfiMailAttachment, FfiMailScanResult, FfiNetworkInterface,
    FfiNetworkStatus, FfiNetworkTraffic, FfiOsUpdateStatus, FfiPrivacyCleanOptions,
    FfiPrivacyCleanResult, FfiPrivacyCleanStatus, FfiPrivacyTraceCategory,
    FfiPrivacyTraceCleanResult, FfiPrivacyTraceItem, FfiPrivacyTraceResult, FfiProcessNetworkUsage,
    FfiProcessResourceUsage, FfiProtectionItemDisplay, FfiProtectionResult, FfiProtectionStatus,
    FfiQuarantineItem, FfiQuarantineReason, FfiQuarantineResult, FfiQuarantineReviewReason,
    FfiQuarantineReviewResult, FfiQuarantineReviewTerminal, FfiQuarantineTerminal,
    FfiResetCategory, FfiResetItem, FfiResourceConsumers, FfiRuleFeedConnectivity,
    FfiRuleFeedFreshness, FfiRuleFeedSource, FfiRuleFeedStatus, FfiRuleFeedStatusReason,
    FfiRuleFeedStatusTerminal, FfiScanIssueReason, FfiScanResult, FfiScanTerminal,
    FfiScheduleStatus, FfiScreenshotItem, FfiScreenshotsResult, FfiSelectedDownloadsReview,
    FfiSelectedRootAuthority, FfiSimilarImageGroup, FfiSimilarImageInfo, FfiSimilarImagesResult,
    FfiSmartCareRunRequest, FfiSmartCareRunResult, FfiSmartScanResult, FfiSpeedRecommendation,
    FfiStartupItem, FfiSystemExtension, FfiSystemExtensionsResult, FfiSystemInfo,
    FfiSystemJunkCategory, FfiSystemJunkCleanupFailureReason, FfiSystemJunkCleanupResult,
    FfiSystemJunkCleanupTerminal, FfiSystemJunkItem, FfiSystemJunkReview, FfiThreatConfidence,
    FfiThreatInfo, FfiThreatReason, FfiThreatType, FfiTip, FfiTipsReport, FfiTrashBin,
    FfiUninstallExecResult, FfiUninstallFailureReason, FfiUninstallPreview, FfiUninstallResult,
    FfiUninstallTargetKind, FfiUninstallTargetResult, FfiUninstallTargetTerminal,
    FfiUniversalBinary, FfiUniversalScanResult, FfiUniversalThinResult, FfiUpdatableApp,
    FfiUpdateAvailability, FfiUpdateCacheInfo, FfiUpdateCheckResult, FfiUpdateReason,
    FfiUpdateTerminal,
};
use super::types::{
    FfiExclusion, FfiExclusionAdd, FfiExclusionAddOutcome, FfiExclusionKind, FfiExclusionPresence,
    FfiExclusionState,
};
#[cfg(not(feature = "app-store"))]
use super::types::{FfiPerformanceResult, FfiPerformanceTask};
use super::types::{
    FfiStorageCategory, FfiStorageCategorySummary, FfiStorageCleanupItemResult,
    FfiStorageCleanupItemTerminal, FfiStorageCleanupPreparation, FfiStorageCleanupResult,
    FfiStorageCleanupTerminal, FfiStorageCoverage, FfiStorageEntryKind, FfiStorageExclusion,
    FfiStorageItemAction, FfiStorageItemActionCallback, FfiStorageItemActionReason,
    FfiStorageItemActionResult, FfiStorageItemActionTerminal,
};
#[cfg(not(feature = "app-store"))]
use super::{
    FfiRealtimeClearResult, FfiRealtimeConfig, FfiRealtimeCounters, FfiRealtimeEvent,
    FfiRealtimeEventPage, FfiRealtimeLifecycle, FfiRealtimeReason, FfiRealtimeRoot,
    FfiRealtimeStats, FfiRealtimeTerminal, FfiRealtimeTransport, FfiShredResult, FfiSpeedDiagnosis,
};

#[cfg(test)]
#[path = "similar_image_tests.rs"]
mod similar_image_tests;

#[path = "similar_image_review.rs"]
mod similar_image_review;
pub use similar_image_review::{
    SimilarImageKeeperReason, SimilarImageReview, SimilarImageReviewGroup,
};

#[cfg(test)]
mod storage_depth_tests {
    use super::*;
    struct NoopProgressCallback;
    impl FfiProgressCallback for NoopProgressCallback {
        fn on_progress(&self, _info: FfiProgressInfo) {}
    }

    /// Home-wide Storage: recording a row for cleanup never opens a Music or Photos library
    /// inside it (opening makes macOS ask mid-scan); that row stays visible, not removable.
    #[test]
    fn a_storage_row_holding_a_music_or_photos_library_is_kept_but_never_opened() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let _home = crate::scanner::consent_guarded::TestHome::new(&root);
        std::fs::create_dir_all(root.join("Music/Music/Media")).unwrap();
        std::fs::write(root.join("Music/Music/Media/a.m4a"), [3_u8; 512]).unwrap();
        std::fs::write(root.join("Music/notes.txt"), [4_u8; 256]).unwrap();
        std::fs::create_dir_all(root.join("Projects")).unwrap();
        std::fs::write(root.join("Projects/a.bin"), [5_u8; 1024]).unwrap();
        let engine = EmeraldEngine::new();
        let authority_id = engine
            .register_selected_root(root.display().to_string())
            .unwrap()
            .authority_id;
        let result = engine
            .analyze_selected_root(
                authority_id,
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .expect("a guarded library must not fail the scan");
        let entry = |name: &str| {
            result
                .entries
                .iter()
                .find(|e| e.display_name == name)
                .unwrap()
        };
        assert!(entry("Projects").removable);
        assert!(!entry("Music").removable);
    }

    /// A Library-like root: a folder holding an unreadable subfolder (as TCC or another app's
    /// container is in the real ~/Library) must still produce a result, never an error that
    /// sends the screen back to its start.
    #[test]
    fn selected_storage_scan_with_an_unreadable_nested_folder_still_returns_a_result() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let app_data = root.join("Application Support");
        let locked = app_data.join("Locked");
        std::fs::create_dir_all(locked.join("inner")).unwrap();
        std::fs::write(locked.join("inner/secret.bin"), [7_u8; 512]).unwrap();
        std::fs::write(app_data.join("readable.bin"), [1_u8; 1024]).unwrap();
        std::fs::create_dir(root.join("Caches")).unwrap();
        std::fs::write(root.join("Caches/cache.bin"), [2_u8; 2048]).unwrap();
        std::os::unix::fs::symlink("/nonexistent", root.join("Caches/broken")).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let authority_id = authority.authority_id;
        let result = engine.analyze_selected_root(
            authority_id.clone(),
            None,
            None,
            2,
            Box::new(NoopProgressCallback),
            &CancellationToken::new(),
        );
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let result = result.expect("an unreadable nested folder must not fail the whole scan");
        let entry = |name: &str| {
            result
                .entries
                .iter()
                .find(|e| e.display_name == name)
                .unwrap()
        };
        assert!(entry("Caches").removable);
        assert!(
            !entry("Application Support").removable,
            "not readable all the way down"
        );
        assert_eq!(result.coverage.terminal, FfiScanTerminal::Partial);
        assert!(result
            .coverage
            .issue_reasons
            .contains(&FfiScanIssueReason::PermissionDenied));
        // Still opened for browsing, but the central cleanup path refuses it even now that the
        // folder is readable again. The hook keeps any move out of the real Trash.
        let locked_id = entry("Application Support").node_id.clone();
        assert!(
            !engine.space_lens_reviews.lock().unwrap()[&result.review_id].candidates[&locked_id]
                .removable
        );
        let moved_to = tempfile::tempdir().unwrap();
        let destination = moved_to.path().join("moved");
        crate::cleaner::install_trash_executor_hook(move |source| {
            std::fs::rename(source, &destination).map_err(|error| error.to_string())
        });
        let cleanup = {
            engine.cleanup_space_lens_selection(
                authority_id,
                result.review_id.clone(),
                vec![locked_id],
                FfiCleanupOptions {
                    use_trash: true,
                    secure_delete: false,
                    force: false,
                    dry_run: false,
                },
            )
        };
        assert!(
            cleanup.is_err(),
            "a folder without cleanup authority is never moved"
        );
        assert!(app_data.exists());
    }

    #[test]
    fn selected_storage_hard_link_content_and_review_bytes_survive_drilling() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let child = root.join("child");
        std::fs::create_dir(&child).unwrap();
        let original = root.join("original.bin");
        std::fs::write(&original, [1_u8; 2048]).unwrap();
        std::fs::hard_link(&original, root.join("alias.bin")).unwrap();
        std::fs::hard_link(&original, child.join("nested.bin")).unwrap();
        std::fs::write(child.join("own.bin"), [2_u8; 1024]).unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let result = engine
            .analyze_selected_root(
                authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(
            (result.total_size, result.total_files, result.total_folders),
            (3072, 4, 1)
        );
        assert_eq!(result.entries.len(), 3);
        assert_eq!(
            result
                .entries
                .iter()
                .map(|e| &e.node_id)
                .collect::<HashSet<_>>()
                .len(),
            3
        );
        assert_eq!(result.coverage.terminal, FfiScanTerminal::Completed);
        assert_eq!(result.coverage.skipped_entries, 0);
        assert!(result.coverage.issue_reasons.is_empty());
        assert_eq!(
            result
                .category_summaries
                .iter()
                .map(|c| c.bytes)
                .sum::<u64>(),
            3072
        );
        {
            let reviews = engine.space_lens_reviews.lock().unwrap();
            let review = reviews.get(&result.review_id).unwrap();
            for entry in &result.entries {
                let expected = if entry.kind == FfiStorageEntryKind::Folder {
                    3072
                } else {
                    2048
                };
                assert_eq!(
                    entry.shared_content.as_ref().unwrap().content_size,
                    expected
                );
                assert_eq!(review.candidates[&entry.node_id].bytes, expected);
            }
        }
        let folder = result
            .entries
            .iter()
            .find(|e| e.display_name == "child")
            .unwrap();
        let drilled = engine
            .analyze_selected_root(
                authority.authority_id,
                Some(result.review_id.clone()),
                Some(folder.node_id.clone()),
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!((drilled.total_size, drilled.total_files), (3072, 2));
        assert_eq!(
            drilled
                .entries
                .iter()
                .filter(|e| e.shared_content.is_some())
                .count(),
            1
        );
        assert!(!format!("{result:?}").contains(root.to_string_lossy().as_ref()));
    }

    #[test]
    fn selected_storage_deep_totals_match_root_and_drilled_folders() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let child = root.join("child");
        let grandchild = child.join("grandchild");
        std::fs::create_dir_all(&grandchild).unwrap();
        for (path, bytes) in [
            (root.join("root.txt"), 512),
            (root.join("root.bin"), 1024),
            (child.join("child.txt"), 512),
            (child.join("child.bin"), 2048),
            (grandchild.join("a.bin"), 1024),
            (grandchild.join("b.bin"), 1024),
        ] {
            std::fs::write(path, vec![0_u8; bytes]).unwrap();
        }
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let cancel = CancellationToken::new();
        let mut result = engine
            .analyze_selected_root(
                authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &cancel,
            )
            .unwrap();
        assert_eq!((result.total_size, result.total_files), (6144, 6));
        assert_eq!(result.entries.len(), 3);
        for (name, bytes, files) in [("child", 4608, 4), ("grandchild", 2048, 2)] {
            let node = result
                .entries
                .iter()
                .find(|entry| entry.display_name == name)
                .unwrap();
            assert_eq!((node.size, node.file_count), (bytes, files));
            result = engine
                .analyze_selected_root(
                    authority.authority_id.clone(),
                    Some(result.review_id.clone()),
                    Some(node.node_id.clone()),
                    2,
                    Box::new(NoopProgressCallback),
                    &cancel,
                )
                .unwrap();
            assert_eq!((result.total_size, result.total_files), (bytes, files));
            assert_eq!(result.coverage.terminal, FfiScanTerminal::Completed);
            assert!(result.coverage.issue_reasons.is_empty());
            assert!(!format!("{result:?}").contains(root.to_string_lossy().as_ref()));
        }
    }

    fn scan_root(engine: &EmeraldEngine, authority_id: &str) -> FfiDiskAnalysisResult {
        engine
            .analyze_selected_root(
                authority_id.to_owned(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap()
    }

    fn browse(
        engine: &EmeraldEngine,
        authority_id: &str,
        level: &FfiDiskAnalysisResult,
        name: &str,
    ) -> FfiDiskAnalysisResult {
        let entry = level
            .entries
            .iter()
            .find(|entry| entry.display_name == name)
            .unwrap_or_else(|| panic!("{name} is listed"));
        engine
            .browse_selected_root(
                authority_id.to_owned(),
                Some(level.review_id.clone()),
                Some(entry.node_id.clone()),
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap()
    }

    fn names_and_sizes(level: &FfiDiskAnalysisResult) -> Vec<(String, u64)> {
        let mut rows: Vec<_> = level
            .entries
            .iter()
            .map(|entry| (entry.display_name.clone(), entry.size))
            .collect();
        rows.sort();
        rows
    }

    /// Stage45 (12/1 defect 2-1): folders the first scan walked are shown from the kept tree;
    /// going down two levels walks the disk no more, and the rows equal a fresh walk's.
    #[test]
    fn browse_serves_scanned_folders_from_the_kept_tree_without_walking() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let grandchild = root.join("child/grandchild");
        std::fs::create_dir_all(&grandchild).unwrap();
        std::fs::write(root.join("child/child.bin"), vec![0_u8; 2048]).unwrap();
        std::fs::write(grandchild.join("a.bin"), vec![0_u8; 1024]).unwrap();
        std::fs::write(grandchild.join("b.bin"), vec![0_u8; 512]).unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let id = authority.authority_id.as_str();

        let scan = scan_root(&engine, id);
        assert_eq!(engine.storage_walk_count(), 1);
        let child = browse(&engine, id, &scan, "child");
        let deeper = browse(&engine, id, &child, "grandchild");
        assert_eq!(
            engine.storage_walk_count(),
            1,
            "both levels came from the kept tree"
        );
        assert_eq!((child.total_size, child.total_files), (3584, 3));
        assert_eq!(
            names_and_sizes(&deeper),
            vec![("a.bin".into(), 1024), ("b.bin".into(), 512)]
        );
        assert_eq!(deeper.coverage.terminal, FfiScanTerminal::Completed);
        assert!(!format!("{deeper:?}").contains(root.to_string_lossy().as_ref()));

        // The same rows as a fresh walk of that folder.
        let entry = child
            .entries
            .iter()
            .find(|entry| entry.display_name == "grandchild")
            .unwrap();
        let walked = engine
            .analyze_selected_root(
                id.to_owned(),
                Some(child.review_id.clone()),
                Some(entry.node_id.clone()),
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(names_and_sizes(&walked), names_and_sizes(&deeper));
    }

    /// A folder whose contents the scan could not keep (memory limit) is walked on its first
    /// visit only; the next visit is served from the tree.
    #[test]
    fn browse_walks_a_folder_beyond_the_kept_tree_once_then_reuses_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("deep/inner")).unwrap();
        std::fs::write(root.join("deep/inner/file.bin"), vec![0_u8; 4096]).unwrap();
        std::fs::write(root.join("deep/top.bin"), vec![0_u8; 1024]).unwrap();
        let engine = EmeraldEngine::new();
        engine.set_space_lens_tree_budget(0);
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let id = authority.authority_id.as_str();

        // No room for anything below the top level: "deep" is listed, its contents are not kept.
        let scan = scan_root(&engine, id);
        engine.set_space_lens_tree_budget(1_000);
        let first = browse(&engine, id, &scan, "deep");
        assert_eq!(
            engine.storage_walk_count(),
            2,
            "the first visit walks that folder"
        );
        assert_eq!(
            names_and_sizes(&first),
            vec![("inner".into(), 4096), ("top.bin".into(), 1024)]
        );
        let again = browse(&engine, id, &scan, "deep");
        let inner = browse(&engine, id, &again, "inner");
        assert_eq!(names_and_sizes(&again), names_and_sizes(&first));
        assert_eq!(names_and_sizes(&inner), vec![("file.bin".into(), 4096)]);
        assert_eq!(
            engine.storage_walk_count(),
            2,
            "kept after that one walk, its subfolders too"
        );
    }

    /// Scan again walks the disk and replaces the kept tree.
    #[test]
    fn a_new_scan_replaces_the_kept_tree() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("child")).unwrap();
        std::fs::write(root.join("child/old.bin"), vec![0_u8; 512]).unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let id = authority.authority_id.as_str();
        let _ = scan_root(&engine, id);
        // The same folder twice in a row: a second listing of a held folder starts at its top.
        let same = scan_root(&engine, id);
        assert_eq!(names_and_sizes(&same), vec![("child".into(), 512)]);
        std::fs::write(root.join("child/new.bin"), vec![0_u8; 256]).unwrap();
        let scan = scan_root(&engine, id);
        let child = browse(&engine, id, &scan, "child");
        assert_eq!(engine.storage_walk_count(), 3);
        assert_eq!(
            names_and_sizes(&child),
            vec![("new.bin".into(), 256), ("old.bin".into(), 512)]
        );
    }

    /// A browsed folder never captures the deletion preview (a second walk of every row): the
    /// rows a person picks are captured right before the confirmation, and only those can go.
    #[test]
    fn browsed_rows_need_a_prepared_preview_before_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("child")).unwrap();
        std::fs::write(root.join("child/a.bin"), vec![1_u8; 300]).unwrap();
        std::fs::write(root.join("child/b.bin"), vec![2_u8; 200]).unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let id = authority.authority_id.as_str();
        let scan = scan_root(&engine, id);
        let child = browse(&engine, id, &scan, "child");
        let a = child
            .entries
            .iter()
            .find(|entry| entry.display_name == "a.bin")
            .unwrap();
        assert!(a.removable, "a plain file can be chosen");
        let options = FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        };
        let trash = tempfile::tempdir().unwrap();
        let moved = trash.path().join("moved");
        crate::cleaner::install_trash_executor_hook(move |source| {
            std::fs::rename(source, &moved).map_err(|error| error.to_string())
        });
        assert!(
            engine
                .cleanup_space_lens_selection(
                    id.to_owned(),
                    child.review_id.clone(),
                    vec![a.node_id.clone()],
                    options.clone(),
                )
                .is_err(),
            "nothing moves without a prepared preview"
        );
        assert!(root.join("child/a.bin").exists());
        let child = browse(&engine, id, &scan, "child");
        let a = child
            .entries
            .iter()
            .find(|entry| entry.display_name == "a.bin")
            .unwrap();
        let prepared = engine
            .prepare_space_lens_cleanup(
                id.to_owned(),
                child.review_id.clone(),
                vec![a.node_id.clone()],
            )
            .unwrap();
        assert_eq!(prepared.admitted_ids, vec![a.node_id.clone()]);
        assert!(prepared.refused_ids.is_empty());
        let result = engine
            .cleanup_space_lens_selection(
                id.to_owned(),
                child.review_id.clone(),
                vec![a.node_id.clone()],
                options,
            )
            .unwrap();
        assert_eq!(result.terminal, FfiStorageCleanupTerminal::Completed);
        assert_eq!(result.files_moved, 1);
        assert!(!root.join("child/a.bin").exists());
        assert!(
            root.join("child/b.bin").exists(),
            "only the prepared row moves"
        );
    }

    /// A row that changed between the browse and the confirmation is refused at prepare time.
    #[test]
    fn prepare_refuses_a_row_that_changed_after_the_browse() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("child/folder")).unwrap();
        std::fs::write(root.join("child/folder/x.bin"), vec![1_u8; 300]).unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let id = authority.authority_id.as_str();
        let scan = scan_root(&engine, id);
        let child = browse(&engine, id, &scan, "child");
        let folder = child
            .entries
            .iter()
            .find(|entry| entry.display_name == "folder")
            .unwrap();
        std::fs::remove_dir_all(root.join("child/folder")).unwrap();
        std::fs::create_dir_all(root.join("child/folder")).unwrap();
        std::fs::write(root.join("child/folder/other.bin"), vec![9_u8; 64]).unwrap();
        let prepared = engine
            .prepare_space_lens_cleanup(
                id.to_owned(),
                child.review_id.clone(),
                vec![folder.node_id.clone()],
            )
            .unwrap();
        assert!(prepared.admitted_ids.is_empty());
        assert_eq!(prepared.refused_ids, vec![folder.node_id.clone()]);
        assert!(root.join("child/folder/other.bin").exists());
    }

    /// Measurement for the report (stage45): peak memory of a scan that keeps a tree of
    /// 100,000 entries. Run alone: cargo test --lib kept_tree_memory -- --ignored --nocapture --test-threads=1
    #[test]
    #[ignore = "measurement; run alone"]
    fn kept_tree_memory_for_a_hundred_thousand_entries() {
        fn max_rss_bytes() -> u64 {
            let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
            // SAFETY: getrusage fills the struct for the calling process.
            unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
            // macOS reports ru_maxrss in bytes.
            unsafe { usage.assume_init() }.ru_maxrss as u64
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for folder in 0..1_000 {
            let dir = root.join(format!("project-{folder:04}/build/intermediates"));
            std::fs::create_dir_all(&dir).unwrap();
            for file in 0..97 {
                std::fs::write(dir.join(format!("object-{file:03}.o")), b"x").unwrap();
            }
        }
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let before = max_rss_bytes();
        let started = std::time::Instant::now();
        let scan = scan_root(&engine, &authority.authority_id);
        let scanned = started.elapsed();
        let after = max_rss_bytes();
        let kept = engine.space_lens_tree_node_count();
        let project = browse(&engine, &authority.authority_id, &scan, "project-0500");
        let started = std::time::Instant::now();
        let build = browse(&engine, &authority.authority_id, &project, "build");
        let browsed = started.elapsed();
        println!(
            "kept_tree: entries={} kept_nodes={kept} scan={scanned:?} browse={browsed:?} rss_before={before} rss_after={after} delta={}",
            scan.total_files + scan.total_folders,
            after.saturating_sub(before)
        );
        assert!((100_000..=EmeraldEngine::SPACE_LENS_TREE_NODES).contains(&kept));
        assert_eq!(engine.storage_walk_count(), 1);
        assert_eq!(build.entries.len(), 1);
    }
}

#[cfg(all(test, feature = "app-store"))]
mod system_junk_cancellation_tests {
    //! System Junk deletes at once (user decision 2026-11-19): every test runs inside a
    //! temporary fixture folder, never a real Library.
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Fixture {
        _temp: tempfile::TempDir,
        engine: EmeraldEngine,
        authority_id: String,
        candidate_ids: Vec<String>,
        /// (owner folder, candidate id) per item.
        owners: Vec<(String, String)>,
        paths: Vec<PathBuf>,
        /// "Check first" items land here: unit tests never use the real Trash.
        trash: PathBuf,
    }

    impl Fixture {
        /// Loose files directly in Logs: one item holding all of them.
        fn new(contents: &[(&str, &[u8])]) -> Self {
            Self::with(
                contents
                    .iter()
                    .map(|(name, bytes)| (format!("Logs/{name}"), *bytes)),
            )
        }

        fn with<'a>(files: impl Iterator<Item = (String, &'a [u8])>) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let library = temp.path().join("Library");
            std::fs::create_dir_all(library.join("Caches")).unwrap();
            std::fs::create_dir_all(library.join("Logs")).unwrap();
            let library = library.canonicalize().unwrap();
            let paths = files
                .map(|(relative, bytes)| {
                    let path = library.join(relative);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(&path, bytes).unwrap();
                    path
                })
                .collect::<Vec<_>>();
            crate::scanner::system_junk::age_tree_for_tests(&library.join("Caches"));
            let engine = EmeraldEngine::new();
            let authority = engine
                .register_selected_root(library.display().to_string())
                .unwrap();
            let review = engine
                .test_scan_system_junk_selected_root(&authority.authority_id)
                .unwrap();
            let owners: Vec<_> = review
                .items
                .into_iter()
                .map(|item| (item.owner_folder, item.candidate_id))
                .collect();
            let trash = temp.path().join("FixtureTrash");
            std::fs::create_dir(&trash).unwrap();
            Self {
                _temp: temp,
                engine,
                authority_id: authority.authority_id,
                candidate_ids: owners.iter().map(|(_, id)| id.clone()).collect(),
                owners,
                paths,
                trash,
            }
        }

        fn id_of(&self, owner: &str) -> String {
            self.owners
                .iter()
                .find(|(folder, _)| folder == owner)
                .map(|(_, id)| id.clone())
                .unwrap()
        }

        fn cleanup_in_parts(
            &self,
            delete: Vec<String>,
            trash: Vec<String>,
            callback: Box<dyn FfiProgressCallback>,
            cancel_token: &CancellationToken,
        ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
            self.engine.test_cleanup_system_junk_selected_root_in_parts(
                self.authority_id.clone(),
                delete,
                trash,
                &self.trash,
                callback,
                cancel_token,
            )
        }

        fn cleanup(
            &self,
            callback: Box<dyn FfiProgressCallback>,
            cancel_token: &CancellationToken,
        ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
            self.engine.test_cleanup_system_junk_selected_root(
                self.authority_id.clone(),
                self.candidate_ids.clone(),
                callback,
                cancel_token,
            )
        }
    }

    struct NoopProgress;

    impl FfiProgressCallback for NoopProgress {
        fn on_progress(&self, _progress: FfiProgressInfo) {}
    }

    struct CancelAtCurrent {
        token: Arc<CancellationToken>,
        current: u64,
        events: Arc<Mutex<Vec<FfiProgressInfo>>>,
    }

    impl FfiProgressCallback for CancelAtCurrent {
        fn on_progress(&self, progress: FfiProgressInfo) {
            self.events.lock().unwrap().push(progress.clone());
            if progress.current == self.current {
                self.token.cancel();
            }
        }
    }

    /// A safe app's cache and a "Check first" app's cache.
    fn two_apps() -> Fixture {
        Fixture::with(
            [
                ("Caches/com.safe.app/a.bin".to_string(), b"aa".as_slice()),
                ("Caches/com.check.app/b.bin".to_string(), b"bbb".as_slice()),
            ]
            .into_iter(),
        )
    }

    /// "Check first" items go to the Trash and the rest are deleted at once, in one cleanup
    /// with one receipt and one progress count.
    #[test]
    fn check_first_items_go_to_the_trash_and_the_rest_are_deleted_at_once() {
        let fixture = two_apps();
        let events = Arc::new(Mutex::new(Vec::new()));

        let result = fixture
            .cleanup_in_parts(
                vec![fixture.id_of("com.safe.app")],
                vec![fixture.id_of("com.check.app")],
                Box::new(CancelAtCurrent {
                    token: Arc::new(CancellationToken::new()),
                    current: u64::MAX,
                    events: Arc::clone(&events),
                }),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Completed);
        assert_eq!(result.summary.files_deleted, 2);
        assert_eq!(result.summary.planned_files, 2);
        // Removed from the reviewed folders: both parts; still waiting in the Trash: 3.
        assert_eq!(result.summary.logical_bytes_removed, 5);
        assert_eq!(result.summary.bytes_ready_to_reclaim, 3);
        assert_eq!(
            (result.failed_files, result.not_attempted_files),
            (Some(0), Some(0))
        );
        assert!(!fixture.paths[0].exists());
        assert!(
            fixture.paths[0].parent().unwrap().is_dir(),
            "the app folder stays"
        );
        assert_eq!(std::fs::read(fixture.trash.join("b.bin")).unwrap(), b"bbb");
        let announced: Vec<_> = events
            .lock()
            .unwrap()
            .iter()
            .map(|event| (event.current, event.total))
            .collect();
        assert_eq!(announced, [(0, 2), (1, 2)]);
    }

    /// A failed delete stops the cleanup: the Trash part is not attempted.
    #[test]
    fn a_failed_delete_part_leaves_the_trash_part_not_attempted() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = two_apps();
        let safe = fixture.paths[0].parent().unwrap().to_path_buf();
        std::fs::set_permissions(&safe, std::fs::Permissions::from_mode(0o555)).unwrap();

        let result = fixture.cleanup_in_parts(
            vec![fixture.id_of("com.safe.app")],
            vec![fixture.id_of("com.check.app")],
            Box::new(NoopProgress),
            &CancellationToken::new(),
        );
        std::fs::set_permissions(&safe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let result = result.unwrap();

        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Partial);
        assert_eq!(result.summary.files_deleted, 0);
        assert_eq!(result.summary.planned_files, 2);
        assert_eq!(
            (result.failed_files, result.not_attempted_files),
            (Some(1), Some(1))
        );
        assert_eq!(std::fs::read(&fixture.paths[0]).unwrap(), b"aa");
        assert_eq!(std::fs::read(&fixture.paths[1]).unwrap(), b"bbb");
        assert_eq!(std::fs::read_dir(&fixture.trash).unwrap().count(), 0);
    }

    /// Stop pressed before the Trash part starts: nothing more moves.
    #[test]
    fn a_stop_before_the_trash_part_leaves_it_not_attempted() {
        let fixture = two_apps();
        let token = Arc::new(CancellationToken::new());

        let result = fixture
            .cleanup_in_parts(
                vec![fixture.id_of("com.safe.app")],
                vec![fixture.id_of("com.check.app")],
                Box::new(CancelAtCurrent {
                    token: Arc::clone(&token),
                    current: 1,
                    events: Arc::new(Mutex::new(Vec::new())),
                }),
                token.as_ref(),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Cancelled);
        assert_eq!(result.summary.files_deleted, 1);
        assert_eq!(
            (result.failed_files, result.not_attempted_files),
            (Some(0), Some(1))
        );
        assert!(!fixture.paths[0].exists());
        assert_eq!(std::fs::read(&fixture.paths[1]).unwrap(), b"bbb");
        assert_eq!(std::fs::read_dir(&fixture.trash).unwrap().count(), 0);
    }

    /// A full Trash keeps what was deleted and names the reason.
    #[test]
    fn a_full_trash_keeps_the_delete_part_and_names_the_space_reason() {
        let fixture = two_apps();
        crate::cleaner::install_typed_trash_executor_hook(|_| {
            Err(CleanError::TrashInsufficientSpace)
        });

        let result = fixture
            .cleanup_in_parts(
                vec![fixture.id_of("com.safe.app")],
                vec![fixture.id_of("com.check.app")],
                Box::new(NoopProgress),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Partial);
        assert_eq!(
            result.failure_reason,
            Some(FfiSystemJunkCleanupFailureReason::InsufficientSpace)
        );
        assert_eq!(result.summary.files_deleted, 1);
        assert_eq!(result.summary.logical_bytes_removed, 2);
        assert_eq!(result.failed_files, Some(1));
        assert!(!fixture.paths[0].exists());
        assert_eq!(std::fs::read(&fixture.paths[1]).unwrap(), b"bbb");
    }

    #[test]
    fn an_item_in_both_parts_is_refused_without_change() {
        let fixture = two_apps();
        let id = fixture.id_of("com.safe.app");

        let result = fixture.cleanup_in_parts(
            vec![id.clone()],
            vec![id],
            Box::new(NoopProgress),
            &CancellationToken::new(),
        );

        assert!(matches!(result, Err(EmeraldError::PermissionDenied { .. })));
        assert_eq!(std::fs::read(&fixture.paths[0]).unwrap(), b"aa");
        assert_eq!(std::fs::read(&fixture.paths[1]).unwrap(), b"bbb");
    }

    /// Runs `hook` just before the first item is deleted.
    fn before_first_delete(hook: impl FnOnce() + 'static) {
        crate::cleaner::install_staged_delete_hook(
            crate::cleaner::StagedDeleteTestPoint::BeforeRootUnlink,
            hook,
        );
    }

    #[test]
    fn the_whole_folder_is_deleted_and_the_folder_itself_stays() {
        let fixture = Fixture::with(
            [
                (
                    "Caches/com.example.app/data/a.bin".to_string(),
                    b"aa".as_slice(),
                ),
                (
                    "Caches/com.example.app/data/deep/b.bin".to_string(),
                    b"bbb".as_slice(),
                ),
                (
                    "Caches/com.example.app/top.bin".to_string(),
                    b"t".as_slice(),
                ),
            ]
            .into_iter(),
        );
        assert_eq!(fixture.candidate_ids.len(), 1);

        let result = fixture
            .cleanup(Box::new(NoopProgress), &CancellationToken::new())
            .unwrap();

        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Completed);
        assert_eq!(result.summary.mode, FfiDeletionMode::PermanentDelete);
        // Counted as the one item the user chose, not as its two direct children.
        assert_eq!(
            (result.summary.files_deleted, result.summary.planned_files),
            (1, 1)
        );
        assert_eq!(result.summary.logical_bytes_removed, 6);
        assert_eq!(
            result.summary.bytes_ready_to_reclaim, 0,
            "nothing waits in the Trash"
        );
        let app = fixture.paths[0].parent().unwrap().parent().unwrap();
        assert!(app.is_dir(), "the app's folder stays");
        assert_eq!(std::fs::read_dir(app).unwrap().count(), 0);
    }

    /// An item held in two parts is one row in the receipt: one part failing fails the item.
    #[test]
    fn an_item_in_parts_is_one_row_and_fails_when_one_part_fails() {
        let fixture = Fixture::with(
            [
                (
                    "Caches/com.example.app/data/a.bin".to_string(),
                    b"aa".as_slice(),
                ),
                (
                    "Caches/com.example.app/top.bin".to_string(),
                    b"t".as_slice(),
                ),
            ]
            .into_iter(),
        );
        assert_eq!(fixture.candidate_ids.len(), 1);
        std::fs::write(&fixture.paths[1], b"changed after review").unwrap();

        let result = fixture
            .cleanup(Box::new(NoopProgress), &CancellationToken::new())
            .unwrap();

        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Partial);
        assert_eq!(
            (result.summary.files_deleted, result.summary.planned_files),
            (0, 1)
        );
        assert_eq!(
            (result.failed_files, result.not_attempted_files),
            (Some(1), Some(0))
        );
        assert_eq!(
            std::fs::read(&fixture.paths[1]).unwrap(),
            b"changed after review"
        );
    }

    #[test]
    fn a_failed_item_keeps_exact_counts_and_leaves_the_rest() {
        let fixture = Fixture::new(&[("a.log", b"aa"), ("b.log", b"bbb"), ("c.log", b"ccccc")]);
        let second = fixture.paths[1].clone();
        // The second item changes while the first is deleted: it is refused, the third untouched.
        before_first_delete(move || {
            std::fs::remove_file(&second).unwrap();
            std::fs::write(&second, b"new").unwrap();
        });

        let result = fixture
            .cleanup(Box::new(NoopProgress), &CancellationToken::new())
            .unwrap();

        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Partial);
        assert_eq!(result.failure_reason, None);
        // One item (the loose logs): a part failed, so the item failed; bytes show the rest.
        assert_eq!(result.summary.files_deleted, 0);
        assert_eq!(result.failed_files, Some(1));
        assert_eq!(result.not_attempted_files, Some(0));
        assert!(!fixture.paths[0].exists());
        assert_eq!(std::fs::read(&fixture.paths[1]).unwrap(), b"new");
        assert_eq!(std::fs::read(&fixture.paths[2]).unwrap(), b"ccccc");
        assert!(!format!("{result:?}").contains(fixture._temp.path().to_string_lossy().as_ref()));
    }

    #[test]
    fn cleanup_space_receipt_suppresses_reason_for_other_terminals() {
        use crate::cleaner::MutationFailureReason;
        for (terminal, retained, target) in [
            (
                MutationExecutionTerminal::Completed,
                None,
                MutationTargetTerminal::NotAttempted,
            ),
            (
                MutationExecutionTerminal::Cancelled {
                    target_started: true,
                },
                None,
                MutationTargetTerminal::OrdinaryFailure,
            ),
            (
                MutationExecutionTerminal::Critical(CleanError::RecoveryRequired),
                None,
                MutationTargetTerminal::OrdinaryFailure,
            ),
            (
                MutationExecutionTerminal::Critical(CleanError::IdentityMismatch {
                    path: "private".into(),
                    reason: "changed".into(),
                }),
                None,
                MutationTargetTerminal::IdentityChanged,
            ),
            (
                MutationExecutionTerminal::OrdinaryFailure,
                Some(PathBuf::from("private-recovery")),
                MutationTargetTerminal::OrdinaryFailure,
            ),
            (
                MutationExecutionTerminal::OrdinaryFailure,
                None,
                MutationTargetTerminal::NotAttempted,
            ),
        ] {
            let outcome = MutationExecutionOutcome {
                result: crate::models::CleanupResult::completed_from_plan(
                    1,
                    0,
                    0,
                    None,
                    crate::cleaner::DeletionMode::PermanentDelete,
                    vec![],
                    Duration::ZERO,
                ),
                terminal,
                target_terminals: vec![target],
                retained_recovery_path: retained,
                failure_reason: Some(MutationFailureReason::InsufficientSpace),
            };
            let receipt = EmeraldEngine::ffi_system_junk_cleanup_result(outcome);
            assert_eq!(receipt.failure_reason, None);
        }
    }

    #[test]
    fn system_junk_cleanup_pre_cancel_validates_then_leaves_every_source() {
        let fixture = Fixture::new(&[("a.log", b"aa"), ("b.log", b"bbb"), ("c.log", b"ccccc")]);
        let token = CancellationToken::new();
        token.cancel();

        let result = fixture.cleanup(Box::new(NoopProgress), &token).unwrap();

        assert_eq!(result.summary.files_deleted, 0);
        assert_eq!(result.summary.logical_bytes_removed, 0);
        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Cancelled);
        assert_eq!(result.failed_files, Some(0));
        assert_eq!(result.not_attempted_files, Some(1), "the one item");
        assert_eq!(std::fs::read(&fixture.paths[0]).unwrap(), b"aa");
        assert_eq!(std::fs::read(&fixture.paths[1]).unwrap(), b"bbb");
        assert_eq!(std::fs::read(&fixture.paths[2]).unwrap(), b"ccccc");

        let replay = fixture.cleanup(Box::new(NoopProgress), &CancellationToken::new());
        assert!(matches!(replay, Err(EmeraldError::PermissionDenied { .. })));
        assert_eq!(std::fs::read(&fixture.paths[0]).unwrap(), b"aa");
    }

    #[test]
    fn system_junk_cleanup_cancel_during_the_first_delete_reports_exact_partition() {
        let fixture = Fixture::new(&[("a.log", b"aa"), ("b.log", b"bbb"), ("c.log", b"ccccc")]);
        let token = Arc::new(CancellationToken::new());
        let cancel = Arc::clone(&token);
        before_first_delete(move || cancel.cancel());

        let result = fixture
            .cleanup(Box::new(NoopProgress), token.as_ref())
            .unwrap();

        // The item a stop cut short is not counted as deleted; its removed bytes are.
        assert_eq!(result.summary.files_deleted, 0);
        assert_eq!(result.summary.logical_bytes_removed, 2);
        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Cancelled);
        assert_eq!(result.failed_files, Some(0));
        assert_eq!(result.not_attempted_files, Some(1));
        assert!(!fixture.paths[0].exists());
        assert_eq!(std::fs::read(&fixture.paths[1]).unwrap(), b"bbb");
        assert_eq!(std::fs::read(&fixture.paths[2]).unwrap(), b"ccccc");
    }

    #[test]
    fn system_junk_cleanup_callback_cancel_prevents_announced_target() {
        let fixture = Fixture::new(&[("a.log", b"aa"), ("b.log", b"bbb")]);
        let token = Arc::new(CancellationToken::new());
        let events = Arc::new(Mutex::new(Vec::new()));

        let result = fixture
            .cleanup(
                Box::new(CancelAtCurrent {
                    token: Arc::clone(&token),
                    current: 0,
                    events: Arc::clone(&events),
                }),
                token.as_ref(),
            )
            .unwrap();

        assert_eq!(result.summary.files_deleted, 0);
        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Cancelled);
        assert_eq!(result.failed_files, Some(0));
        assert_eq!(result.not_attempted_files, Some(1), "the one item");
        assert_eq!(std::fs::read(&fixture.paths[0]).unwrap(), b"aa");
        assert_eq!(std::fs::read(&fixture.paths[1]).unwrap(), b"bbb");
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].current, 0);
        assert_eq!(events[0].total, 2);
        assert_eq!(events[0].message, "Cleaning selected System Junk items");
        assert!(!events[0].message.contains("a.log"));
    }

    #[test]
    fn system_junk_cleanup_late_cancel_during_the_last_delete_stays_completed() {
        let fixture = Fixture::new(&[("done.log", b"done")]);
        let token = Arc::new(CancellationToken::new());
        let cancel = Arc::clone(&token);
        before_first_delete(move || cancel.cancel());

        let result = fixture
            .cleanup(Box::new(NoopProgress), token.as_ref())
            .unwrap();

        assert!(token.is_cancelled());
        assert_eq!(result.summary.files_deleted, 1);
        assert_eq!(result.summary.logical_bytes_removed, 4);
        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Completed);
        assert_eq!(result.failed_files, Some(0));
        assert_eq!(result.not_attempted_files, Some(0));
        assert!(!fixture.paths[0].exists());
    }

    #[cfg(unix)]
    #[test]
    fn system_junk_cleanup_ordinary_failure_is_partial_with_known_counts() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new(&[("a.log", b"aa"), ("b.log", b"bbb"), ("c.log", b"ccccc")]);
        let logs = fixture.paths[0].parent().unwrap().to_path_buf();
        // A folder that refuses changes: nothing can be staged for deletion.
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o555)).unwrap();

        let result = fixture.cleanup(Box::new(NoopProgress), &CancellationToken::new());
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o755)).unwrap();
        let result = result.unwrap();

        assert_eq!(result.summary.files_deleted, 0);
        assert_eq!(result.summary.logical_bytes_removed, 0);
        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Partial);
        assert_eq!(result.failed_files, Some(1));
        assert_eq!(result.not_attempted_files, Some(0), "the one item failed");
        assert_eq!(
            result.summary.errors,
            vec!["A selected cache or log item could not be deleted"]
        );
        assert!(!format!("{result:?}").contains(logs.to_string_lossy().as_ref()));
        assert_eq!(std::fs::read(&fixture.paths[0]).unwrap(), b"aa");
        assert_eq!(std::fs::read(&fixture.paths[1]).unwrap(), b"bbb");
        assert_eq!(std::fs::read(&fixture.paths[2]).unwrap(), b"ccccc");
    }

    #[test]
    fn system_junk_cleanup_changed_file_is_partial_without_unverified_success() {
        let fixture = Fixture::new(&[("a.log", b"aa"), ("b.log", b"bbb"), ("c.log", b"ccccc")]);
        let displaced = fixture.paths[0].with_file_name("captured.log");
        std::fs::rename(&fixture.paths[0], &displaced).unwrap();
        std::fs::write(&fixture.paths[0], b"aa").unwrap();
        let token = CancellationToken::new();
        token.cancel();

        let result = fixture.cleanup(Box::new(NoopProgress), &token).unwrap();

        assert_eq!(result.summary.files_deleted, 0);
        assert_eq!(result.summary.logical_bytes_removed, 0);
        assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Partial);
        assert_eq!(result.failed_files, Some(1));
        assert_eq!(result.not_attempted_files, Some(0), "the one item failed");
        assert_eq!(std::fs::read(&fixture.paths[0]).unwrap(), b"aa");
        assert_eq!(std::fs::read(displaced).unwrap(), b"aa");
        assert!(!format!("{result:?}").contains(fixture.paths[0].to_string_lossy().as_ref()));
    }

    #[test]
    fn system_junk_cleanup_subroot_replacement_error_is_redacted_without_mutation() {
        let fixture = Fixture::new(&[("a.log", b"aa"), ("b.log", b"bbb")]);
        let logs = fixture.paths[0].parent().unwrap().to_path_buf();
        let saved_logs = logs.with_file_name("Logs.saved");
        std::fs::rename(&logs, &saved_logs).unwrap();
        std::fs::create_dir(&logs).unwrap();

        let error = fixture
            .cleanup(Box::new(NoopProgress), &CancellationToken::new())
            .unwrap_err();

        assert!(matches!(
            error,
            EmeraldError::PermissionDenied { ref msg }
                if msg == "Selected System Junk cleanup could not be completed; scan again"
        ));
        let public_error = format!("{error:?}");
        for private in [
            fixture._temp.path().to_string_lossy(),
            logs.to_string_lossy(),
            saved_logs.to_string_lossy(),
        ] {
            assert!(!public_error.contains(private.as_ref()));
        }
        assert!(!public_error.contains("Logs.saved"));
        assert_eq!(std::fs::read(saved_logs.join("a.log")).unwrap(), b"aa");
        assert_eq!(std::fs::read(saved_logs.join("b.log")).unwrap(), b"bbb");
    }

    /// A folder deleted part way that cannot be put back is kept aside and said as such,
    /// never counted as done.
    #[cfg(unix)]
    #[test]
    fn system_junk_cleanup_recovery_required_suppresses_unverifiable_counts() {
        let fixture = Fixture::with(
            [
                ("Caches/com.example.app/dir/a".to_string(), b"a".as_slice()),
                ("Caches/com.example.app/dir/b".to_string(), b"b".as_slice()),
            ]
            .into_iter(),
        );
        crate::cleaner::inject_staged_io_failure_after_first_unlink();

        let result = fixture
            .cleanup(Box::new(NoopProgress), &CancellationToken::new())
            .unwrap();

        assert!(crate::cleaner::staged_io_failure_fired());
        assert_eq!(result.summary.files_deleted, 0);
        assert_eq!(
            result.terminal,
            FfiSystemJunkCleanupTerminal::RecoveryRequired
        );
        assert_eq!(result.failed_files, None);
        assert_eq!(result.not_attempted_files, None);
        assert_eq!(
            result.summary.errors,
            vec!["System Junk cleanup could not be verified; recovery is required"]
        );
        assert!(!format!("{result:?}").contains(fixture._temp.path().to_string_lossy().as_ref()));
    }

    #[test]
    fn system_junk_cleanup_pre_cancel_cannot_bypass_opaque_candidate_validation() {
        let fixture = Fixture::new(&[("a.log", b"aa")]);
        let token = CancellationToken::new();
        token.cancel();

        let result = fixture.engine.test_cleanup_system_junk_selected_root(
            fixture.authority_id,
            vec!["foreign-candidate".into()],
            Box::new(NoopProgress),
            &token,
        );

        assert!(matches!(result, Err(EmeraldError::PermissionDenied { .. })));
        assert_eq!(std::fs::read(&fixture.paths[0]).unwrap(), b"aa");

        let revoked = Fixture::new(&[("revoked.log", b"keep")]);
        assert!(revoked
            .engine
            .revoke_selected_root(revoked.authority_id.clone()));
        let result = revoked.cleanup(Box::new(NoopProgress), &token);
        assert!(matches!(result, Err(EmeraldError::PermissionDenied { .. })));
        assert_eq!(std::fs::read(&revoked.paths[0]).unwrap(), b"keep");
    }

    #[test]
    fn existing_selected_storage_cleanup_remains_compatible() {
        let fixture = Fixture::new(&[("preview.log", b"preview")]);

        let result = fixture
            .engine
            .test_cleanup_selected_storage_with_mutation_entitlement(
                fixture.authority_id,
                fixture.candidate_ids,
                FfiCleanupOptions {
                    use_trash: false,
                    secure_delete: false,
                    force: false,
                    dry_run: true,
                },
                FfiFeature::SystemJunkClean,
            )
            .unwrap();

        assert_eq!(result.mode, FfiDeletionMode::PermanentDelete);
        assert_eq!(result.planned_files, 1);
        assert_eq!(result.files_deleted, 0);
        assert!(result.is_dry_run);
        assert_eq!(std::fs::read(&fixture.paths[0]).unwrap(), b"preview");
    }

    /// A "Check first" item asked for the Trash goes there (a fixture Trash here).
    #[test]
    fn a_trash_request_for_system_junk_uses_the_trash() {
        let fixture = Fixture::new(&[("keep.log", b"keep")]);
        let trashed = fixture._temp.path().join("trashed.log");
        let destination = trashed.clone();
        crate::cleaner::install_trash_executor_hook(move |source| {
            std::fs::rename(source, &destination).map_err(|error| error.to_string())
        });

        let result = fixture
            .engine
            .test_cleanup_selected_storage_with_mutation_entitlement(
                fixture.authority_id,
                fixture.candidate_ids,
                FfiCleanupOptions {
                    use_trash: true,
                    secure_delete: false,
                    force: false,
                    dry_run: false,
                },
                FfiFeature::SystemJunkClean,
            )
            .unwrap();

        assert_eq!(result.mode, FfiDeletionMode::Trash);
        assert_eq!(result.bytes_ready_to_reclaim, 4);
        assert!(!fixture.paths[0].exists());
        assert_eq!(std::fs::read(&trashed).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_delete_keeps_the_source_and_a_fresh_review_retries() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let fixture = Fixture::new(&[("retry.log", b"literal retry bytes")]);
        let candidate = &fixture.paths[0];
        let logs = candidate.parent().unwrap().to_path_buf();
        let before = std::fs::metadata(candidate).unwrap();
        let old_candidate_id = fixture.candidate_ids[0].clone();
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o555)).unwrap();

        let failed = fixture.cleanup(Box::new(NoopProgress), &CancellationToken::new());
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o755)).unwrap();
        let failed = failed.unwrap();

        let after = std::fs::metadata(candidate).unwrap();
        assert_eq!(failed.terminal, FfiSystemJunkCleanupTerminal::Partial);
        assert_eq!(failed.summary.files_deleted, 0);
        let public = format!("{failed:?}");
        assert!(!public.contains(fixture._temp.path().to_string_lossy().as_ref()));
        assert!(!public.contains("retry.log"));
        assert_eq!(std::fs::read(candidate).unwrap(), b"literal retry bytes");
        assert_eq!((after.dev(), after.ino()), (before.dev(), before.ino()));

        let replay = fixture.engine.test_cleanup_system_junk_selected_root(
            fixture.authority_id.clone(),
            vec![old_candidate_id],
            Box::new(NoopProgress),
            &CancellationToken::new(),
        );
        assert!(matches!(replay, Err(EmeraldError::PermissionDenied { .. })));
        assert_eq!(std::fs::read(candidate).unwrap(), b"literal retry bytes");

        let retry_review = fixture
            .engine
            .test_scan_system_junk_selected_root(&fixture.authority_id)
            .unwrap();
        let succeeded = fixture
            .engine
            .test_cleanup_system_junk_selected_root(
                fixture.authority_id.clone(),
                vec![retry_review.items[0].candidate_id.clone()],
                Box::new(NoopProgress),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(succeeded.terminal, FfiSystemJunkCleanupTerminal::Completed);
        assert_eq!(succeeded.summary.files_deleted, 1);
        assert_eq!(succeeded.summary.logical_bytes_removed, 19);
        assert!(succeeded.summary.errors.is_empty());
        assert!(!candidate.exists());
    }
}

#[cfg(all(test, feature = "app-store"))]
mod protection_identity_tests {
    use super::*;

    fn threat(path: PathBuf) -> crate::models::protection::ThreatInfo {
        crate::models::protection::ThreatInfo {
            path,
            threat_name: "Fixture.Threat".into(),
            severity: crate::models::protection::ThreatSeverity::High,
            category: crate::models::protection::ThreatCategory::Malware,
            description: String::new(),
            matched_rule: "test_rule".into(),
        }
    }

    fn install_selected_root_threats(
        engine: &EmeraldEngine,
        authority_id: &str,
        paths: Vec<PathBuf>,
    ) -> Vec<FfiThreatInfo> {
        let root = engine.resolve_selected_root(authority_id).unwrap();
        let next = std::cell::Cell::new(1_u64);
        engine
            .install_and_publicize_threats_with_id_factory(
                &paths.into_iter().map(threat).collect::<Vec<_>>(),
                "test:1",
                Some(root.identity()),
                || {
                    let value = next.get();
                    next.set(value + 1);
                    Ok(format!("{value:048x}"))
                },
            )
            .unwrap()
    }

    fn prepare_quarantine_preview(
        home: &Path,
        original_path: &Path,
    ) -> (
        crate::protection::quarantine::QuarantineReviewPreview,
        PathBuf,
    ) {
        std::fs::write(original_path, b"isolated quarantine fixture").unwrap();
        let result = crate::protection::quarantine::prepare_threat_remediation(&threat(
            original_path.to_path_buf(),
        ))
        .unwrap()
        .confirm(crate::protection::quarantine::QuarantineAction::Quarantine)
        .unwrap()
        .execute_controlled_in_home(home, || false)
        .result;
        assert!(result.success, "{:?}", result.error_message);
        let quarantine_path = PathBuf::from(result.quarantine_path.unwrap());
        let quarantine_name = quarantine_path.file_name().unwrap().to_str().unwrap();
        let mut metadata_path = quarantine_path.as_os_str().to_os_string();
        metadata_path.push(".json");
        (
            crate::protection::quarantine::prepare_quarantine_review_in_home(
                home,
                quarantine_name,
                1_700_000_000,
            )
            .unwrap(),
            PathBuf::from(metadata_path),
        )
    }

    #[test]
    fn protection_display_threat_lookup_is_exact_distinct_bounded_and_non_consuming() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("Selected Folder");
        let first_parent = root.join("First Location");
        let second_parent = root.join("Second Location");
        std::fs::create_dir_all(&first_parent).unwrap();
        std::fs::create_dir_all(&second_parent).unwrap();
        let root = root.canonicalize().unwrap();
        let first = first_parent.join("same-name.bin");
        let second = second_parent.join("same-name.bin");
        std::fs::write(&first, b"first fixture").unwrap();
        std::fs::write(&second, b"second fixture").unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let findings = install_selected_root_threats(
            &engine,
            &authority.authority_id,
            vec![first.clone(), second.clone()],
        );
        let public_debug = format!("{findings:?}");
        assert!(!public_debug.contains("same-name.bin"));
        assert!(!public_debug.contains(fixture.path().to_string_lossy().as_ref()));

        let requested = vec![
            findings[1].finding_id.clone(),
            findings[0].finding_id.clone(),
            findings[1].finding_id.clone(),
            "f".repeat(48),
        ];
        let first_lookup = engine
            .describe_threat_findings_selected_root(
                authority.authority_id.clone(),
                requested.clone(),
            )
            .unwrap();
        let second_lookup = engine
            .describe_threat_findings_selected_root(authority.authority_id, requested)
            .unwrap();

        assert_eq!(first_lookup.len(), 2);
        assert_eq!(first_lookup[0].item_id, findings[1].finding_id);
        assert_eq!(first_lookup[0].file_name, "same-name.bin");
        assert_eq!(
            first_lookup[0].original_parent_path,
            second.parent().unwrap().display().to_string()
        );
        assert_eq!(first_lookup[1].item_id, findings[0].finding_id);
        assert_eq!(first_lookup[1].file_name, "same-name.bin");
        assert_eq!(
            first_lookup[1].original_parent_path,
            first.parent().unwrap().display().to_string()
        );
        assert_eq!(second_lookup[0].item_id, first_lookup[0].item_id);
        assert_eq!(second_lookup[1].item_id, first_lookup[1].item_id);

        let mut bounded_request =
            vec![findings[0].finding_id.clone(); EmeraldEngine::MAX_THREAT_DELETION_PREVIEWS];
        bounded_request.push(findings[1].finding_id.clone());
        let bounded = engine
            .describe_threat_findings_selected_root(
                engine
                    .register_selected_root(root.display().to_string())
                    .unwrap()
                    .authority_id,
                bounded_request,
            )
            .unwrap();
        assert_eq!(bounded.len(), 1);
        assert_eq!(bounded[0].item_id, findings[0].finding_id);

        let debug = format!("{:?}", first_lookup[0]);
        assert!(!debug.contains(&first_lookup[0].item_id));
        assert!(!debug.contains("same-name.bin"));
        assert!(!debug.contains(fixture.path().to_string_lossy().as_ref()));
    }

    #[test]
    fn protection_display_threat_lookup_sanitizes_without_redirecting_action() {
        let fixture = tempfile::tempdir().unwrap();
        let selected = fixture.path().join("Selected\u{202e}\\Root");
        std::fs::create_dir(&selected).unwrap();
        let selected = selected.canonicalize().unwrap();
        let source = selected
            .join("line\nseparator\u{2028}reverse\u{202e}deprecated\u{206a}literal\\u{a}.bin");
        std::fs::write(&source, b"preserve exact source").unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(selected.display().to_string())
            .unwrap();
        let finding =
            install_selected_root_threats(&engine, &authority.authority_id, vec![source.clone()])
                .remove(0);

        let mut display = engine
            .describe_threat_findings_selected_root(
                authority.authority_id.clone(),
                vec![finding.finding_id.clone()],
            )
            .unwrap()
            .remove(0);
        assert_eq!(
            display.file_name,
            "line\\u{a}separator\\u{2028}reverse\\u{202e}deprecated\\u{206a}literal\\\\u{a}.bin"
        );
        assert!(display
            .original_parent_path
            .ends_with("Selected\\u{202e}\\\\Root"));
        display.file_name = "redirected.bin".into();
        display.original_parent_path = "/private/redirected".into();

        let root = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap();
        let capability = engine
            .consume_threat_remediation_preview(
                &finding.finding_id,
                FfiQuarantineAction::Quarantine,
                Some(root.identity()),
            )
            .unwrap();
        let isolated_home = fixture.path().join("isolated-home");
        std::fs::create_dir(&isolated_home).unwrap();
        let isolated_home = isolated_home.canonicalize().unwrap();
        let result = capability
            .execute_controlled_in_home(&isolated_home, || false)
            .result;

        assert!(result.success, "{:?}", result.error_message);
        assert_eq!(result.original_path, source.display().to_string());
        assert!(!source.exists());
    }

    #[test]
    fn protection_display_threat_lookup_fails_closed_for_wrong_or_revoked_root() {
        let fixture = tempfile::tempdir().unwrap();
        let selected = fixture.path().join("Selected");
        let other = fixture.path().join("Other");
        std::fs::create_dir(&selected).unwrap();
        std::fs::create_dir(&other).unwrap();
        let selected = selected.canonicalize().unwrap();
        let other = other.canonicalize().unwrap();
        let source = selected.join("threat.bin");
        std::fs::write(&source, b"fixture").unwrap();
        let engine = EmeraldEngine::new();
        let selected_authority = engine
            .register_selected_root(selected.display().to_string())
            .unwrap();
        let finding =
            install_selected_root_threats(&engine, &selected_authority.authority_id, vec![source])
                .remove(0);
        let other_authority = engine
            .register_selected_root(other.display().to_string())
            .unwrap();

        assert!(engine
            .describe_threat_findings_selected_root(
                other_authority.authority_id,
                vec![finding.finding_id.clone()],
            )
            .unwrap()
            .is_empty());
        assert!(engine.revoke_selected_root(selected_authority.authority_id.clone()));
        let error = engine
            .describe_threat_findings_selected_root(
                selected_authority.authority_id,
                vec![finding.finding_id],
            )
            .unwrap_err();
        assert!(matches!(error, EmeraldError::PermissionDenied { .. }));
        assert!(!format!("{error:?}").contains(fixture.path().to_string_lossy().as_ref()));
    }

    #[test]
    fn protection_display_threat_lookup_omits_expired_revoked_and_consumed_handles() {
        let fixture = tempfile::tempdir().unwrap();
        let selected = fixture.path().join("Selected");
        std::fs::create_dir(&selected).unwrap();
        let selected = selected.canonicalize().unwrap();
        let paths = ["expired.bin", "revoked.bin", "consumed.bin"].map(|name| selected.join(name));
        for path in &paths {
            std::fs::write(path, b"fixture").unwrap();
        }
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(selected.display().to_string())
            .unwrap();
        let findings = install_selected_root_threats(
            &engine,
            &authority.authority_id,
            paths.into_iter().collect(),
        );
        engine
            .threat_deletion_previews
            .lock()
            .unwrap()
            .get_mut(&findings[0].finding_id)
            .unwrap()
            .captured_at =
            Instant::now() - EmeraldEngine::THREAT_DELETION_PREVIEW_TTL - Duration::from_secs(1);
        assert_eq!(
            engine.revoke_threat_remediation_previews(vec![findings[1].finding_id.clone()]),
            1
        );
        let root = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap();
        let _consumed = engine
            .consume_threat_remediation_preview(
                &findings[2].finding_id,
                FfiQuarantineAction::Quarantine,
                Some(root.identity()),
            )
            .unwrap();

        let display = engine
            .describe_threat_findings_selected_root(
                authority.authority_id,
                vec![
                    findings[0].finding_id.clone(),
                    findings[1].finding_id.clone(),
                    findings[2].finding_id.clone(),
                    "0".repeat(48),
                ],
            )
            .unwrap();
        assert!(display.is_empty());
    }

    #[test]
    fn protection_display_quarantine_lookup_uses_legacy_original_path_without_writing_metadata() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let original_parent = home.join("Original 위치");
        std::fs::create_dir(&original_parent).unwrap();
        let original = original_parent.join("보고서-legacy-name.bin");
        let (preview, metadata_path) = prepare_quarantine_preview(&home, &original);
        let before = std::fs::read(&metadata_path).unwrap();
        let engine = EmeraldEngine::new();
        let item = engine
            .install_and_publicize_quarantine_reviews(vec![preview], || Ok("d".repeat(48)))
            .unwrap()
            .remove(0);

        let first = engine.describe_quarantined_items(vec![
            item.item_id.clone(),
            item.item_id.clone(),
            "f".repeat(48),
        ]);
        let second = engine.describe_quarantined_items(vec![item.item_id.clone()]);
        let public_debug = format!("{item:?}");

        assert_eq!(first.len(), 1);
        assert_eq!(first[0].item_id, item.item_id);
        assert_eq!(first[0].file_name, "보고서-legacy-name.bin");
        assert_eq!(
            first[0].original_parent_path,
            original_parent.display().to_string()
        );
        assert_eq!(second[0].item_id, first[0].item_id);
        assert_eq!(std::fs::read(metadata_path).unwrap(), before);
        assert!(!public_debug.contains("보고서-legacy-name.bin"));
        assert!(!public_debug.contains(home.to_string_lossy().as_ref()));
    }

    #[test]
    fn protection_display_omits_paths_without_usable_filename_or_parent() {
        assert!(protection_item_display("1".repeat(48), "/").is_none());
        assert!(protection_item_display("2".repeat(48), "filename-only").is_none());
    }

    #[test]
    fn protection_display_lookups_do_not_remove_expired_previews() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let selected = home.join("Selected");
        std::fs::create_dir(&selected).unwrap();
        let selected = selected.canonicalize().unwrap();
        let source = selected.join("expired-threat.bin");
        std::fs::write(&source, b"fixture").unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(selected.display().to_string())
            .unwrap();
        let finding =
            install_selected_root_threats(&engine, &authority.authority_id, vec![source]).remove(0);
        engine
            .threat_deletion_previews
            .lock()
            .unwrap()
            .get_mut(&finding.finding_id)
            .unwrap()
            .captured_at =
            Instant::now() - EmeraldEngine::THREAT_DELETION_PREVIEW_TTL - Duration::from_secs(1);

        assert!(engine
            .describe_threat_findings_selected_root(
                authority.authority_id,
                vec![finding.finding_id.clone()],
            )
            .unwrap()
            .is_empty());
        assert!(engine
            .threat_deletion_previews
            .lock()
            .unwrap()
            .contains_key(&finding.finding_id));

        let original = home.join("expired-quarantine.bin");
        let (preview, _) = prepare_quarantine_preview(&home, &original);
        let item = engine
            .install_and_publicize_quarantine_reviews(vec![preview], || Ok("e".repeat(48)))
            .unwrap()
            .remove(0);
        engine
            .quarantine_review_previews
            .lock()
            .unwrap()
            .get_mut(&item.item_id)
            .unwrap()
            .captured_at =
            Instant::now() - EmeraldEngine::QUARANTINE_REVIEW_PREVIEW_TTL - Duration::from_secs(1);

        assert!(engine
            .describe_quarantined_items(vec![item.item_id.clone()])
            .is_empty());
        assert!(engine
            .quarantine_review_previews
            .lock()
            .unwrap()
            .contains_key(&item.item_id));
    }

    #[test]
    fn protection_display_quarantine_lookup_omits_replaced_expired_and_consumed_inventory() {
        let fixture = tempfile::tempdir().unwrap();
        let home = fixture.path().canonicalize().unwrap();
        let first_original = home.join("first.bin");
        let (first_preview, _) = prepare_quarantine_preview(&home, &first_original);
        let engine = EmeraldEngine::new();
        let first = engine
            .install_and_publicize_quarantine_reviews(vec![first_preview], || Ok("1".repeat(48)))
            .unwrap()
            .remove(0);

        let second_original = home.join("second.bin");
        let (second_preview, _) = prepare_quarantine_preview(&home, &second_original);
        let second = engine
            .install_and_publicize_quarantine_reviews(vec![second_preview], || Ok("2".repeat(48)))
            .unwrap()
            .remove(0);
        assert!(engine
            .describe_quarantined_items(vec![first.item_id, "0".repeat(48)])
            .is_empty());

        engine
            .quarantine_review_previews
            .lock()
            .unwrap()
            .get_mut(&second.item_id)
            .unwrap()
            .captured_at =
            Instant::now() - EmeraldEngine::QUARANTINE_REVIEW_PREVIEW_TTL - Duration::from_secs(1);
        assert!(engine
            .describe_quarantined_items(vec![second.item_id])
            .is_empty());

        let third_original = home.join("third.bin");
        let (third_preview, _) = prepare_quarantine_preview(&home, &third_original);
        let third = engine
            .install_and_publicize_quarantine_reviews(vec![third_preview], || Ok("3".repeat(48)))
            .unwrap()
            .remove(0);
        let _consumed = engine
            .consume_quarantine_review_preview(&third.item_id, FfiQuarantineReviewAction::Restore)
            .unwrap();
        assert!(engine
            .describe_quarantined_items(vec![third.item_id])
            .is_empty());
    }
}

fn malware_action_mode(
    action: FfiQuarantineAction,
) -> Result<crate::cleaner::DeletionMode, EmeraldError> {
    let mode = match action {
        FfiQuarantineAction::Quarantine => crate::cleaner::DeletionMode::Quarantine,
        FfiQuarantineAction::Delete | FfiQuarantineAction::MoveToTrash => {
            return Err(EmeraldError::PermissionDenied {
                msg: "App Store malware remediation permits quarantine only".into(),
            });
        }
    };
    let policy = crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::Malware);
    if !policy.allowed_modes.contains(&mode) {
        return Err(EmeraldError::PermissionDenied {
            msg: format!("malware policy does not allow {mode:?}"),
        });
    }
    Ok(mode)
}

fn malware_signal_and_reason(matched_rule: &str) -> (FfiDetectionSignal, FfiThreatReason) {
    if matched_rule.starts_with("yara/") {
        (
            FfiDetectionSignal::Yara,
            FfiThreatReason::ContentSignatureMatch,
        )
    } else if matched_rule.starts_with("gatekeeper.") {
        (
            FfiDetectionSignal::Gatekeeper,
            FfiThreatReason::PlatformTrustRejection,
        )
    } else if matched_rule.starts_with("heuristic/") {
        (
            FfiDetectionSignal::BehavioralHeuristic,
            FfiThreatReason::BehavioralRiskMatch,
        )
    } else if matched_rule.starts_with("xprotect/") {
        (
            FfiDetectionSignal::Xprotect,
            FfiThreatReason::PlatformDefinitionMatch,
        )
    } else {
        (
            FfiDetectionSignal::EmeraldSignature,
            FfiThreatReason::DefinitionMatch,
        )
    }
}

fn malware_confidence(severity: crate::models::protection::ThreatSeverity) -> FfiThreatConfidence {
    use crate::models::protection::ThreatSeverity;
    match severity {
        ThreatSeverity::Critical | ThreatSeverity::High => FfiThreatConfidence::High,
        ThreatSeverity::Medium => FfiThreatConfidence::Medium,
        ThreatSeverity::Low => FfiThreatConfidence::Low,
    }
}

fn malware_threat_type(category: crate::models::protection::ThreatCategory) -> FfiThreatType {
    use crate::models::protection::ThreatCategory;
    match category {
        ThreatCategory::Adware => FfiThreatType::Adware,
        ThreatCategory::Malware => FfiThreatType::Malware,
        ThreatCategory::PUA => FfiThreatType::PotentiallyUnwantedApplication,
        ThreatCategory::Trojan => FfiThreatType::Trojan,
        ThreatCategory::Ransomware => FfiThreatType::Ransomware,
        ThreatCategory::BrowserHijacker => FfiThreatType::BrowserHijacker,
        ThreatCategory::SuspiciousAgent => FfiThreatType::SuspiciousAgent,
        ThreatCategory::Cryptominer => FfiThreatType::Cryptominer,
    }
}

fn malware_definition_version() -> String {
    let status = crate::protection::RuleFeed::new().status();
    status.bundle_version.map_or_else(
        || "builtin:1".to_string(),
        |version| format!("feed:{version}"),
    )
}

fn scan_terminal_to_ffi(terminal: crate::models::protection::ScanTerminal) -> FfiScanTerminal {
    use crate::models::protection::ScanTerminal;
    match terminal {
        ScanTerminal::Completed => FfiScanTerminal::Completed,
        ScanTerminal::Partial => FfiScanTerminal::Partial,
        ScanTerminal::Cancelled => FfiScanTerminal::Cancelled,
        ScanTerminal::Unsupported => FfiScanTerminal::Unsupported,
    }
}

fn scan_issue_to_ffi(reason: crate::models::protection::ScanIssueReason) -> FfiScanIssueReason {
    use crate::models::protection::ScanIssueReason;
    match reason {
        ScanIssueReason::FileTooLarge => FfiScanIssueReason::FileTooLarge,
        ScanIssueReason::TotalBytesExceeded => FfiScanIssueReason::TotalBytesExceeded,
        ScanIssueReason::EntryBudgetExceeded => FfiScanIssueReason::EntryBudgetExceeded,
        ScanIssueReason::DeadlineExceeded => FfiScanIssueReason::DeadlineExceeded,
        ScanIssueReason::ArchiveDepthExceeded => FfiScanIssueReason::ArchiveDepthExceeded,
        ScanIssueReason::ArchiveEntryBudgetExceeded => {
            FfiScanIssueReason::ArchiveEntryBudgetExceeded
        }
        ScanIssueReason::ArchiveInspectionUnsupported => {
            FfiScanIssueReason::ArchiveInspectionUnsupported
        }
        ScanIssueReason::EncryptedArchiveUnsupported => {
            FfiScanIssueReason::EncryptedArchiveUnsupported
        }
        ScanIssueReason::PermissionDenied => FfiScanIssueReason::PermissionDenied,
        ScanIssueReason::InputUnavailable => FfiScanIssueReason::InputUnavailable,
        ScanIssueReason::IdentityChanged => FfiScanIssueReason::IdentityChanged,
        ScanIssueReason::CandidatePathBytesExceeded => {
            FfiScanIssueReason::CandidatePathBytesExceeded
        }
        ScanIssueReason::FindingLimitExceeded => FfiScanIssueReason::FindingLimitExceeded,
    }
}

#[cfg(not(feature = "app-store"))]
fn realtime_response_to_ffi(
    response: crate::protection::realtime::AgentResponse,
) -> FfiRealtimeStats {
    use crate::protection::realtime::{AgentLifecycleStatus, AgentResponseReason, AgentTerminal};

    let lifecycle = match response.status {
        AgentLifecycleStatus::Disabled => FfiRealtimeLifecycle::Disabled,
        AgentLifecycleStatus::Starting => FfiRealtimeLifecycle::Starting,
        AgentLifecycleStatus::Running => FfiRealtimeLifecycle::Running,
        AgentLifecycleStatus::DegradedPermission => FfiRealtimeLifecycle::DegradedPermission,
    };
    let terminal = match response.terminal {
        AgentTerminal::Completed => FfiRealtimeTerminal::Completed,
        AgentTerminal::Partial => FfiRealtimeTerminal::Partial,
        AgentTerminal::Cancelled => FfiRealtimeTerminal::Cancelled,
        AgentTerminal::Failed => FfiRealtimeTerminal::Failed,
    };
    let reason = match response.reason {
        AgentResponseReason::NoIssue => FfiRealtimeReason::NoIssue,
        AgentResponseReason::Disabled => FfiRealtimeReason::Disabled,
        AgentResponseReason::PermissionLost => FfiRealtimeReason::PermissionLost,
        AgentResponseReason::Backpressure => FfiRealtimeReason::Backpressure,
        AgentResponseReason::PolicyMissing => FfiRealtimeReason::PolicyMissing,
        AgentResponseReason::PolicyCorrupt => FfiRealtimeReason::PolicyCorrupt,
        AgentResponseReason::PolicyDenied => FfiRealtimeReason::PolicyDenied,
        AgentResponseReason::PolicyUnavailable => FfiRealtimeReason::PolicyUnavailable,
        AgentResponseReason::Rejected => FfiRealtimeReason::Rejected,
    };
    let counters = response.counters;
    FfiRealtimeStats {
        transport: FfiRealtimeTransport::Connected,
        lifecycle,
        terminal,
        reasons: vec![reason],
        counters: Some(FfiRealtimeCounters {
            events_received: counters.events_received,
            files_scanned: counters.files_scanned,
            threats_detected: counters.threats_detected,
            threats_quarantined: counters.threats_quarantined,
            events_rate_limited: counters.events_rate_limited,
            events_debounced: counters.events_debounced,
            scan_errors: counters.scan_errors,
            uptime_ms: counters.uptime_ms,
            watched_roots: counters.watched_roots,
        }),
        queued_events: u64::try_from(response.queued_events).unwrap_or(u64::MAX),
        dropped_events: response.dropped_events,
    }
}

#[cfg(not(feature = "app-store"))]
fn realtime_failure_to_ffi(error: AgentClientError) -> FfiRealtimeStats {
    use crate::protection::{AgentTerminal, AgentTransportFailure};

    let (transport, terminal, reason) = match error {
        AgentClientError::Transport(AgentTransportFailure::Unavailable) => (
            FfiRealtimeTransport::Unavailable,
            FfiRealtimeTerminal::NotRequested,
            FfiRealtimeReason::TransportUnavailable,
        ),
        AgentClientError::Transport(AgentTransportFailure::TimedOut) => (
            FfiRealtimeTransport::TimedOut,
            FfiRealtimeTerminal::NotRequested,
            FfiRealtimeReason::TransportTimedOut,
        ),
        AgentClientError::Transport(AgentTransportFailure::InvalidWireResponse)
        | AgentClientError::StaleResponse => (
            FfiRealtimeTransport::Rejected,
            FfiRealtimeTerminal::Failed,
            FfiRealtimeReason::Rejected,
        ),
        AgentClientError::Agent(agent_terminal) => (
            FfiRealtimeTransport::Connected,
            match agent_terminal {
                AgentTerminal::Completed => FfiRealtimeTerminal::Completed,
                AgentTerminal::Partial => FfiRealtimeTerminal::Partial,
                AgentTerminal::Cancelled => FfiRealtimeTerminal::Cancelled,
                AgentTerminal::Failed => FfiRealtimeTerminal::Failed,
            },
            FfiRealtimeReason::Rejected,
        ),
    };
    FfiRealtimeStats {
        transport,
        lifecycle: FfiRealtimeLifecycle::Unknown,
        terminal,
        reasons: vec![reason],
        counters: None,
        queued_events: 0,
        dropped_events: 0,
    }
}

#[cfg(not(feature = "app-store"))]
fn realtime_agent_error(error: AgentClientError) -> EmeraldError {
    use crate::protection::{AgentTerminal, AgentTransportFailure};

    match error {
        AgentClientError::Agent(AgentTerminal::Partial) => EmeraldError::PermissionDenied {
            msg: "Protection agent could not monitor every required root".into(),
        },
        AgentClientError::Agent(AgentTerminal::Cancelled) => EmeraldError::InternalError {
            msg: "Protection agent request was cancelled".into(),
        },
        AgentClientError::Agent(AgentTerminal::Failed) => EmeraldError::InternalError {
            msg: "Protection agent operation failed".into(),
        },
        AgentClientError::Agent(AgentTerminal::Completed) => EmeraldError::InternalError {
            msg: "Protection agent returned an invalid terminal state".into(),
        },
        AgentClientError::Transport(AgentTransportFailure::Unavailable) => {
            EmeraldError::InternalError {
                msg: "Protection agent is unavailable".into(),
            }
        }
        AgentClientError::Transport(AgentTransportFailure::TimedOut) => {
            EmeraldError::InternalError {
                msg: "Protection agent did not respond in time".into(),
            }
        }
        AgentClientError::Transport(AgentTransportFailure::InvalidWireResponse)
        | AgentClientError::StaleResponse => EmeraldError::InternalError {
            msg: "Protection agent response was rejected".into(),
        },
    }
}

#[cfg(not(feature = "app-store"))]
fn realtime_root_to_ffi(root: crate::protection::realtime::AgentWatchRoot) -> FfiRealtimeRoot {
    use crate::protection::realtime::AgentWatchRoot;

    match root {
        AgentWatchRoot::Downloads => FfiRealtimeRoot::Downloads,
        AgentWatchRoot::Applications => FfiRealtimeRoot::Applications,
        AgentWatchRoot::UserLaunchAgents => FfiRealtimeRoot::UserLaunchAgents,
        AgentWatchRoot::SystemLaunchAgents => FfiRealtimeRoot::SystemLaunchAgents,
        AgentWatchRoot::SystemLaunchDaemons => FfiRealtimeRoot::SystemLaunchDaemons,
    }
}

#[cfg(not(feature = "app-store"))]
fn realtime_event_page_to_ffi(
    response: crate::protection::realtime::AgentResponse,
) -> FfiRealtimeEventPage {
    let page = response.event_page.clone();
    FfiRealtimeEventPage {
        status: realtime_response_to_ffi(response),
        events: page
            .as_ref()
            .map(|page| {
                page.events
                    .iter()
                    .map(|event| FfiRealtimeEvent {
                        event_id: hex::encode(event.object_id),
                        root: realtime_root_to_ffi(event.root),
                        feed_generation: event.feed_generation,
                    })
                    .collect()
            })
            .unwrap_or_default(),
        next_cursor: page
            .as_ref()
            .and_then(|page| page.next_cursor.map(hex::encode)),
        has_more: page.is_some_and(|page| page.has_more),
    }
}

#[cfg(not(feature = "app-store"))]
fn realtime_event_page_failure(error: AgentClientError) -> FfiRealtimeEventPage {
    FfiRealtimeEventPage {
        status: realtime_failure_to_ffi(error),
        events: Vec::new(),
        next_cursor: None,
        has_more: false,
    }
}

#[cfg(not(feature = "app-store"))]
fn realtime_clear_to_ffi(
    response: crate::protection::realtime::AgentResponse,
) -> FfiRealtimeClearResult {
    let cleared_events = response.cleared_events;
    FfiRealtimeClearResult {
        status: realtime_response_to_ffi(response),
        cleared_events,
    }
}

#[cfg(not(feature = "app-store"))]
fn realtime_clear_failure(error: AgentClientError) -> FfiRealtimeClearResult {
    FfiRealtimeClearResult {
        status: realtime_failure_to_ffi(error),
        cleared_events: 0,
    }
}

#[cfg(not(feature = "app-store"))]
fn decode_realtime_cursor(value: &str) -> Option<[u8; 24]> {
    if value.len() != 48 {
        return None;
    }
    let decoded = hex::decode(value).ok()?;
    decoded.try_into().ok()
}

#[cfg(not(feature = "app-store"))]
fn shredder_mode(passes: u8) -> Result<crate::cleaner::DeletionMode, EmeraldError> {
    let mode = match passes {
        0 => crate::cleaner::DeletionMode::PermanentDelete,
        1..=35 => crate::cleaner::DeletionMode::SecureDelete,
        _ => {
            return Err(EmeraldError::InternalError {
                msg: "Passes must be between 0 and 35".into(),
            });
        }
    };
    let policy = crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::Shredder);
    if !policy.allowed_modes.contains(&mode) {
        return Err(EmeraldError::PermissionDenied {
            msg: format!("Shredder policy does not allow {mode:?}"),
        });
    }
    Ok(mode)
}

fn evict_icloud_requests(scanner: &CloudScanner, paths: Vec<String>) -> FfiCloudEvictResult {
    let requested: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let result = scanner.evict_icloud_files(&requested);
    FfiCloudEvictResult {
        files_evicted: result.files_evicted,
        bytes_freed: result.bytes_freed,
        errors: result.errors,
        duration_ms: result.duration_ms,
    }
}

fn protection_item_display(
    item_id: String,
    original_path: &str,
) -> Option<FfiProtectionItemDisplay> {
    let path = Path::new(original_path);
    let file_name = path.file_name()?.to_str()?;
    let parent = path.parent()?.to_str()?;
    if file_name.is_empty() || parent.is_empty() {
        return None;
    }
    Some(FfiProtectionItemDisplay {
        item_id,
        file_name: sanitize_protection_display_text(file_name),
        original_parent_path: sanitize_protection_display_text(parent),
    })
}

fn sanitize_protection_display_text(value: &str) -> String {
    let mut sanitized = String::with_capacity(value.len());
    for character in value.chars() {
        if character == '\\' {
            sanitized.push_str("\\\\");
        } else if character.is_control()
            || matches!(character, '\u{2028}' | '\u{2029}')
            || is_bidi_control(character)
        {
            sanitized.push_str(&format!("\\u{{{:x}}}", character as u32));
        } else {
            sanitized.push(character);
        }
    }
    sanitized
}

fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'
            | '\u{202b}'
            | '\u{202c}'
            | '\u{202d}'
            | '\u{202e}'
            | '\u{2066}'
            | '\u{2067}'
            | '\u{2068}'
            | '\u{2069}'
            | '\u{206a}'..='\u{206f}'
    )
}

/// Global singleton for the background update scheduler.
///
/// Shared across all `EmeraldEngine` instances — there should only be
/// one background update thread per process.
fn update_scheduler_instance() -> &'static UpdateScheduler {
    use std::sync::OnceLock;
    static INSTANCE: OnceLock<UpdateScheduler> = OnceLock::new();
    INSTANCE.get_or_init(UpdateScheduler::new)
}

#[derive(uniffi::Object)]
pub struct EmeraldEngine {
    monitor: Mutex<Monitor>,
    #[cfg(not(feature = "app-store"))]
    realtime_agent: Mutex<PersistentAgentClient>,
    cleanup_previews: Mutex<HashMap<FfiFeature, StoredCleanupPreview>>,
    storage_cleanup_previews: Mutex<HashMap<FfiFeature, StoredStorageCleanupPreview>>,
    selected_dev_junk_reviews: Mutex<HashMap<String, selected_dev_junk::StoredReview>>,
    selected_ai_workspace_reviews: Mutex<HashMap<String, ai_workspace::StoredReview>>,
    selected_mail_reviews: Mutex<HashMap<String, selected_mail::StoredReview>>,
    selected_preferences_reviews: Mutex<HashMap<String, selected_preferences::StoredReview>>,
    selected_preferences_generation: AtomicU64,
    selected_related_reviews: Mutex<HashMap<String, selected_related_cleanup::StoredScan>>,
    selected_related_confirmations:
        Mutex<HashMap<String, selected_related_cleanup::StoredConfirmation>>,
    space_lens_cleanup_capabilities: Mutex<()>,
    space_lens_reviews: Mutex<HashMap<String, StoredSpaceLensReview>>,
    space_lens_tree: Mutex<Option<RetainedStorageTree>>,
    /// Most entries a kept Storage tree holds below its top level (the memory limit).
    space_lens_tree_budget: AtomicUsize,
    storage_exclusions: Mutex<StorageExclusionStore>,
    /// Walks of the disk by Storage scans and browses (tests count them).
    #[cfg(test)]
    storage_walks: AtomicUsize,
    #[cfg(test)]
    item_action_before_final_recheck: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    selected_storage_before_progress_guard: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    duplicate_preview: Mutex<Option<StoredDuplicatePreview>>,
    similar_image_preview: Mutex<Option<StoredSimilarImagePreview>>,
    app_lifecycle_previews: Mutex<HashMap<String, StoredAppLifecyclePreview>>,
    installed_app_inventory: Mutex<HashMap<String, StoredInstalledApp>>,
    application_owner_history: Mutex<crate::uninstaller::OwnerHistory>,
    installed_app_inventory_revision: AtomicU64,
    selected_related_generation: AtomicU64,
    update_capabilities: Mutex<HashMap<String, StoredUpdateCapability>>,
    threat_deletion_previews: Mutex<HashMap<String, StoredThreatDeletionPreview>>,
    quarantine_review_previews: Mutex<HashMap<String, StoredQuarantineReviewPreview>>,
    #[cfg(not(feature = "app-store"))]
    shred_capabilities: Mutex<HashMap<String, StoredShredCapability>>,
    selected_roots: Mutex<SelectedRootRegistry>,
    smart_care_sessions: SmartCareSessionStore,
}

struct StoredCleanupPreview {
    captured_at: Instant,
    preview: crate::cleaner::MutationPreview,
}

struct StoredStorageCleanupPreview {
    captured_at: Instant,
    root_identity: FileIdentity,
    candidates: HashMap<String, PathBuf>,
    /// Scan-time identity per candidate, for features whose rows offer item actions.
    identities: HashMap<String, FileIdentity>,
    /// Large Files summary folders (VMs, model stores, libraries): Finder only, kept apart
    /// from `candidates` so no cleanup can ever name one.
    folders: HashMap<String, (PathBuf, FileIdentity)>,
    /// A candidate that stands for a folder's contents (System Junk): everything the scan
    /// captured inside it; the folder itself is never a target.
    contents: HashMap<String, Vec<PathBuf>>,
}

#[derive(Clone, PartialEq, Eq)]
struct StoredSpaceLensCandidate {
    path: PathBuf,
    identity: FileIdentity,
    safe_label: String,
    bytes: u64,
    kind: SelectedNodeKind,
    /// False when cleanup authority could not be captured (a folder not readable all the way
    /// down, or one that changed): it can still be opened, never moved to the Trash.
    removable: bool,
}

/// How a Storage request reads the disk: a scan walks it; moving inside the last scan's folders
/// reads the tree that scan kept and walks only a folder whose contents it did not keep.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StorageScanMode {
    Fresh,
    Browse,
}

/// The folder tree the last Storage scan walked, kept so moving between its folders never walks
/// the disk again. Keyed by the scanned folder's identity (Swift registers a fresh authority for
/// every call) and the exclusion generation it was walked under.
struct RetainedStorageTree {
    root_identity: FileIdentity,
    exclusion_generation: Option<[u8; 32]>,
    root: crate::scanner::disk_analyzer::DiskUsage,
    /// Entries kept below the scanned folder (the memory limit counts these).
    nodes: usize,
}

impl RetainedStorageTree {
    fn node(&self, path: &std::path::Path) -> Option<&crate::scanner::disk_analyzer::DiskUsage> {
        let mut node = &self.root;
        let rest = path.strip_prefix(&node.path).ok()?;
        for component in rest.components() {
            let child = node.path.join(component);
            node = node
                .children
                .iter()
                .find(|candidate| candidate.path == child)?;
        }
        Some(node)
    }

    fn node_mut(
        &mut self,
        path: &std::path::Path,
    ) -> Option<&mut crate::scanner::disk_analyzer::DiskUsage> {
        let mut node = &mut self.root;
        let rest = path.strip_prefix(&node.path).ok()?.to_path_buf();
        for component in rest.components() {
            let child = node.path.join(component);
            node = node
                .children
                .iter_mut()
                .find(|candidate| candidate.path == child)?;
        }
        Some(node)
    }
}

struct StoredSpaceLensReview {
    captured_at: Instant,
    root_identity: FileIdentity,
    candidates: HashMap<String, StoredSpaceLensCandidate>,
    cleanup_preview: StoredCleanupPreview,
    exclusion_generation: [u8; 32],
}

enum StorageItemActionFinalValidation {
    Current,
    ReviewChanged,
    ExclusionChanged,
}

enum SelectedLargeFileMode {
    Large {
        min_size: u64,
        max_results: usize,
    },
    Old {
        min_age_days: u64,
        max_results: usize,
    },
    LargeAndOld(FindCriteria),
}

struct StoredDuplicatePreview {
    captured_at: Instant,
    root_identity: Option<FileIdentity>,
    preview: crate::cleaner::MutationPreview,
    /// Every unprotected copy, keeper included, so the user can move the keeper;
    /// cleanup still refuses each group's current keeper.
    removable_paths: HashMap<String, PathBuf>,
    members: HashMap<String, StoredDuplicateMember>,
    groups: Vec<FfiDuplicateGroup>,
    group_of: HashMap<String, usize>,
    scope: crate::cleaner::MutationScope,
}

/// One duplicate group built for publishing; it is published only if its authority holds.
#[derive(Default)]
struct PendingDuplicateGroup {
    group: Option<FfiDuplicateGroup>,
    snapshots: Vec<crate::cleaner::MutationCandidateSnapshot>,
    removable_paths: Vec<(String, PathBuf)>,
    members: Vec<(String, StoredDuplicateMember)>,
}

struct StoredDuplicateMember {
    path: PathBuf,
    identity: FileIdentity,
    content_digest: [u8; 32],
    size: u64,
}

struct StoredSimilarImagePreview {
    captured_at: Instant,
    root_identity: FileIdentity,
    preview: crate::cleaner::MutationPreview,
    removable_paths: HashMap<String, PathBuf>,
    candidates: HashMap<String, StoredSimilarImageCandidate>,
    review: SimilarImageReview,
}

#[derive(Clone)]
struct StoredSimilarImageCandidate {
    path: PathBuf,
    identity: FileIdentity,
    content_digest: [u8; 32],
    size: u64,
    group_id: String,
}

enum AppLifecyclePreview {
    Uninstall {
        inventory_id: String,
        capability: UninstallCapability,
    },
    Reset(AppResetCapability),
    #[cfg(all(test, not(feature = "app-store")))]
    TestOnly,
}

struct StoredAppLifecyclePreview {
    captured_at: Instant,
    preview: AppLifecyclePreview,
}

struct StoredInstalledApp {
    captured_at: Instant,
    app: crate::uninstaller::InstalledApp,
    validated_path: Option<PathBuf>,
    identity: Option<FileIdentity>,
}

struct StoredUpdateCapability {
    captured_at: Instant,
    app: crate::updater::UpdatableApp,
}

struct StoredThreatDeletionPreview {
    captured_at: Instant,
    root_identity: Option<FileIdentity>,
    preview: crate::protection::quarantine::ThreatRemediationPreview,
}

struct StoredQuarantineReviewPreview {
    captured_at: Instant,
    preview: crate::protection::quarantine::QuarantineReviewPreview,
}

#[cfg(not(feature = "app-store"))]
struct StoredShredCapability {
    captured_at: Instant,
    mode: crate::cleaner::DeletionMode,
    passes: u8,
    canonical_paths: Vec<PathBuf>,
    plans: Vec<crate::cleaner::MutationPlan>,
}

#[cfg(not(feature = "app-store"))]
struct ExecutedShredCapability {
    result: FfiShredResult,
    mode: crate::cleaner::DeletionMode,
    logical_bytes_removed: u64,
}

impl Default for EmeraldEngine {
    fn default() -> Self {
        Self::new()
    }
}

// Internal helpers (not exported via UniFFI)
impl EmeraldEngine {
    const CLEANUP_PREVIEW_TTL: Duration = Duration::from_secs(15 * 60);
    const APP_LIFECYCLE_PREVIEW_TTL: Duration = Duration::from_secs(15 * 60);
    const MAX_APP_LIFECYCLE_PREVIEWS: usize = 256;
    const INSTALLED_APP_INVENTORY_TTL: Duration = Duration::from_secs(15 * 60);
    const MAX_INSTALLED_APP_INVENTORY: usize = 1024;
    const UPDATE_CAPABILITY_TTL: Duration = Duration::from_secs(15 * 60);
    const MAX_UPDATE_CAPABILITIES: usize = 512;
    const THREAT_DELETION_PREVIEW_TTL: Duration = Duration::from_secs(15 * 60);
    const MAX_THREAT_DELETION_PREVIEWS: usize = 4096;
    const QUARANTINE_REVIEW_PREVIEW_TTL: Duration = Duration::from_secs(15 * 60);
    const MAX_QUARANTINE_REVIEW_PREVIEWS: usize = 4096;
    #[cfg(not(feature = "app-store"))]
    const SHRED_CAPABILITY_TTL: Duration = Duration::from_secs(15 * 60);
    #[cfg(not(feature = "app-store"))]
    const MAX_SHRED_CAPABILITIES: usize = 256;
    const SPACE_LENS_REVIEW_TTL: Duration = Duration::from_secs(15 * 60);
    const MAX_SPACE_LENS_REVIEWS: usize = 64;
    /// Memory limit of the kept Storage tree: about 250,000 entries below the scanned folder's
    /// own rows. Folders past it are walked once when first opened.
    pub(crate) const SPACE_LENS_TREE_NODES: usize = 250_000;
    const MAX_SPACE_LENS_CANDIDATES: usize = 4096;
    const MAX_STORAGE_SAFE_LABEL_CHARS: usize = 128;

    #[cfg(all(test, not(feature = "app-store")))]
    fn with_storage_exclusions_path(path: PathBuf) -> Self {
        let mut engine = Self::new();
        engine.storage_exclusions = Mutex::new(StorageExclusionStore::with_path(path));
        engine
    }

    #[cfg(all(test, not(feature = "app-store")))]
    fn test_set_item_action_before_final_recheck<F>(&self, hook: F)
    where
        F: FnOnce() + Send + 'static,
    {
        *self
            .item_action_before_final_recheck
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Box::new(hook));
    }

    #[cfg(test)]
    fn run_item_action_before_final_recheck(&self) {
        let hook = self
            .item_action_before_final_recheck
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }

    #[cfg(all(test, not(feature = "app-store")))]
    fn test_set_selected_storage_before_progress_guard<F>(&self, hook: F)
    where
        F: FnOnce() + Send + 'static,
    {
        *self
            .selected_storage_before_progress_guard
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Box::new(hook));
    }

    #[cfg(test)]
    fn run_selected_storage_before_progress_guard(&self) {
        let hook = self
            .selected_storage_before_progress_guard
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }

    fn storage_exclusions_unavailable() -> EmeraldError {
        EmeraldError::InternalError {
            msg: "Storage exclusions are unavailable".into(),
        }
    }

    /// An engine whose exclusion list lives at `path`, read by the central
    /// mutation check on this test's thread too.
    #[cfg(all(test, feature = "app-store"))]
    pub(crate) fn with_exclusion_store_for_tests(path: PathBuf) -> Self {
        let mut engine = Self::new();
        engine.storage_exclusions = Mutex::new(StorageExclusionStore::with_path(path.clone()));
        crate::cleaner::user_exclusions::install_for_this_thread(Some(std::sync::Arc::new(
            StoreExclusionSource::new(path),
        )));
        engine
    }

    /// The user's path exclusions. An unreadable list fails the scan rather than
    /// offering what it may hold.
    fn path_exclusions(
        &self,
    ) -> Result<crate::cleaner::user_exclusions::PathExclusionSet, EmeraldError> {
        self.storage_exclusions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .path_snapshot()
            .map(|(set, _)| set)
            .map_err(|_| Self::storage_exclusions_unavailable())
    }

    fn ffi_path_exclusion(record: StoredPathExclusion) -> FfiExclusion {
        FfiExclusion {
            exclusion_id: record.exclusion_id,
            display_name: record.display_name,
            path: record.path,
            created_unix_ms: record.created_unix_ms,
            kind: FfiExclusionKind::Path,
        }
    }

    /// Add a canonical path (Purge `ExcludedPathsStore.write`).
    fn add_path_exclusion(&self, path: &Path) -> Result<FfiExclusionAdd, EmeraldError> {
        let display_name: String = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| path.display().to_string())
            .chars()
            .take(Self::MAX_STORAGE_SAFE_LABEL_CHARS)
            .collect();
        let created_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Self::storage_exclusions_unavailable())?
            .as_millis()
            .try_into()
            .map_err(|_| Self::storage_exclusions_unavailable())?;
        let added = self
            .storage_exclusions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .add_path(path.to_path_buf(), display_name, created_unix_ms)
            .map_err(|_| Self::storage_exclusions_unavailable())?;
        self.invalidate_space_lens_cleanup_previews();
        Ok(match added {
            PathExclusionAdd::Added(record) => FfiExclusionAdd {
                exclusion: Self::ffi_path_exclusion(record),
                outcome: FfiExclusionAddOutcome::Added,
            },
            PathExclusionAdd::Existing(record) => FfiExclusionAdd {
                exclusion: Self::ffi_path_exclusion(record),
                outcome: FfiExclusionAddOutcome::AlreadyExcluded,
            },
            PathExclusionAdd::CoveredBy(record) => FfiExclusionAdd {
                exclusion: Self::ffi_path_exclusion(record),
                outcome: FfiExclusionAddOutcome::CoveredByFolder,
            },
        })
    }

    /// The real path of a current Large Files row, checked as Quick Look checks it.
    /// The summary folder this scan named, still the same folder object inside the chosen
    /// one. A VM's contents and dates change while it runs, so only the object is compared.
    fn validated_large_file_folder(
        &self,
        authority_id: &str,
        folder_id: &str,
    ) -> Result<PathBuf, FfiStorageItemActionReason> {
        if !Self::is_storage_opaque_id(folder_id) {
            return Err(FfiStorageItemActionReason::InputUnavailable);
        }
        let root = self
            .resolve_selected_root(authority_id)
            .map_err(|_| FfiStorageItemActionReason::MissingAuthority)?;
        let stored = self
            .storage_cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&FfiFeature::LargeOldFilesClean)
            .filter(|stored| {
                stored.captured_at.elapsed() <= Self::CLEANUP_PREVIEW_TTL
                    && stored.root_identity == *root.identity()
            })
            .map(|stored| stored.folders.get(folder_id).cloned());
        let (path, identity) = stored
            .ok_or(FfiStorageItemActionReason::MissingAuthority)?
            .ok_or(FfiStorageItemActionReason::InputUnavailable)?;
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|_| FfiStorageItemActionReason::IdentityChanged)?;
        let canonical = std::fs::canonicalize(&path)
            .map_err(|_| FfiStorageItemActionReason::IdentityChanged)?;
        if !metadata.is_dir()
            || FileIdentity::from_metadata(&metadata).object_key() != identity.object_key()
            || canonical != path
            || !canonical.starts_with(root.path())
        {
            return Err(FfiStorageItemActionReason::IdentityChanged);
        }
        Ok(path)
    }

    fn validated_large_file_candidate(
        &self,
        authority_id: &str,
        candidate_id: &str,
    ) -> Result<PathBuf, FfiStorageItemActionReason> {
        if !Self::is_storage_opaque_id(candidate_id) {
            return Err(FfiStorageItemActionReason::InputUnavailable);
        }
        let root = self
            .resolve_selected_root(authority_id)
            .map_err(|_| FfiStorageItemActionReason::MissingAuthority)?;
        // An expired or replaced result is not "this file changed": scan again.
        let reviewed = {
            let previews = self
                .storage_cleanup_previews
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            previews
                .get(&FfiFeature::LargeOldFilesClean)
                .filter(|stored| {
                    stored.captured_at.elapsed() <= Self::CLEANUP_PREVIEW_TTL
                        && stored.root_identity == *root.identity()
                })
                .map(|stored| {
                    stored
                        .candidates
                        .get(candidate_id)
                        .zip(stored.identities.get(candidate_id))
                        .map(|(path, identity)| (path.clone(), identity.clone()))
                })
        };
        let (path, identity) = reviewed
            .ok_or(FfiStorageItemActionReason::MissingAuthority)?
            .ok_or(FfiStorageItemActionReason::InputUnavailable)?;
        if std::fs::symlink_metadata(&path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(FfiStorageItemActionReason::IdentityChanged);
        }
        let validated = {
            let mut roots = self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            roots
                .register_node_matching(authority_id, &path, &identity, SelectedNodeKind::File)
                .and_then(|registration| roots.resolve_item(authority_id, &registration.node_id))
        }
        .map_err(|error| Self::storage_item_action_root_rejection(error).reason)?;
        if validated.identity() != &identity || validated.path() != path.as_path() {
            return Err(FfiStorageItemActionReason::IdentityChanged);
        }
        Ok(path)
    }

    fn selected_root_error(error: SelectedRootError) -> EmeraldError {
        match error {
            SelectedRootError::EntropyUnavailable | SelectedRootError::CapacityExceeded => {
                EmeraldError::InternalError {
                    msg: "Selected folder authority is temporarily unavailable".into(),
                }
            }
            SelectedRootError::InvalidRoot
            | SelectedRootError::MissingAuthority
            | SelectedRootError::Expired
            | SelectedRootError::IdCollision => EmeraldError::PermissionDenied {
                msg: "Selected folder authority is invalid, expired, revoked, or changed".into(),
            },
            SelectedRootError::PermissionDenied => EmeraldError::PermissionDenied {
                msg: "Selected folder access was denied".into(),
            },
            SelectedRootError::InputUnavailable => EmeraldError::InputUnavailable {
                msg: "Selected folder is unavailable".into(),
            },
            SelectedRootError::IdentityChanged => EmeraldError::IdentityChanged {
                msg: "Selected folder changed; select it again".into(),
            },
        }
    }

    #[allow(dead_code, reason = "consumed by Phase 2 feature scan migrations")]
    pub(crate) fn resolve_selected_root(
        &self,
        authority_id: &str,
    ) -> Result<SelectedRootLease, EmeraldError> {
        self.selected_roots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .resolve(authority_id)
            .map_err(Self::selected_root_error)
    }

    #[cfg(not(feature = "app-store"))]
    fn prepare_shred_capability(
        &self,
        paths: Vec<String>,
        passes: u8,
    ) -> Result<String, EmeraldError> {
        let mode = shredder_mode(passes)?;
        if paths.is_empty() {
            return Err(EmeraldError::PermissionDenied {
                msg: "Shredder confirmation requires at least one file".into(),
            });
        }
        let home = crate::home_dir().ok_or_else(|| EmeraldError::InternalError {
            msg: "Cannot determine home directory".into(),
        })?;
        let canonical_home = home
            .canonicalize()
            .map_err(|error| EmeraldError::InternalError {
                msg: format!("Cannot canonicalize home directory: {error}"),
            })?;
        let operation = match mode {
            crate::cleaner::DeletionMode::PermanentDelete => {
                crate::cleaner::MutationOperation::PermanentDelete
            }
            crate::cleaner::DeletionMode::SecureDelete => {
                crate::cleaner::MutationOperation::SecureDelete
            }
            _ => unreachable!("Shredder mode resolver returns deletion modes only"),
        };
        let authority = crate::cleaner::MutationAuthority::new();
        let scope = crate::cleaner::MutationScope::confined_to(&canonical_home)
            .map_err(EmeraldError::from)?;
        let mut canonical_paths = Vec::with_capacity(paths.len());
        let mut plans = Vec::with_capacity(paths.len());
        let mut seen = std::collections::BTreeSet::new();
        for raw in paths {
            let lexical = PathBuf::from(&raw);
            let metadata = std::fs::symlink_metadata(&lexical).map_err(|error| {
                EmeraldError::InternalError {
                    msg: format!("Cannot inspect Shredder target {raw}: {error}"),
                }
            })?;
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(EmeraldError::PermissionDenied {
                    msg: format!("Shredder accepts regular files only: {raw}"),
                });
            }
            let canonical =
                lexical
                    .canonicalize()
                    .map_err(|error| EmeraldError::InternalError {
                        msg: format!("Cannot canonicalize Shredder target {raw}: {error}"),
                    })?;
            if !canonical.starts_with(&canonical_home) || !seen.insert(canonical.clone()) {
                return Err(EmeraldError::PermissionDenied {
                    msg: format!(
                        "Shredder target is outside the approved scope or duplicated: {raw}"
                    ),
                });
            }
            let candidate =
                crate::cleaner::MutationCandidate::new(canonical.clone(), metadata.len());
            let plan = authority
                .prepare(&[candidate], operation, scope.clone())
                .map_err(EmeraldError::from)?;
            canonical_paths.push(canonical);
            plans.push(plan);
        }

        let mut random = [0_u8; 24];
        rand::rngs::OsRng
            .try_fill_bytes(&mut random)
            .map_err(|error| EmeraldError::InternalError {
                msg: format!("could not create Shredder capability token: {error}"),
            })?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut capabilities = self
            .shred_capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        capabilities.retain(|_, stored| stored.captured_at.elapsed() <= Self::SHRED_CAPABILITY_TTL);
        if capabilities.len() >= Self::MAX_SHRED_CAPABILITIES {
            return Err(EmeraldError::PermissionDenied {
                msg: "too many pending Shredder confirmations".into(),
            });
        }
        capabilities.insert(
            token.clone(),
            StoredShredCapability {
                captured_at: Instant::now(),
                mode,
                passes,
                canonical_paths,
                plans,
            },
        );
        Ok(token)
    }

    #[cfg(not(feature = "app-store"))]
    fn revoke_shred_capability(&self, token: String) -> bool {
        self.shred_capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&token)
            .is_some()
    }

    #[cfg(not(feature = "app-store"))]
    fn execute_shred_capability(
        &self,
        token: String,
    ) -> Result<ExecutedShredCapability, EmeraldError> {
        let stored = {
            let mut capabilities = self
                .shred_capabilities
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            capabilities
                .retain(|_, stored| stored.captured_at.elapsed() <= Self::SHRED_CAPABILITY_TTL);
            capabilities
                .remove(&token)
                .ok_or_else(|| EmeraldError::PermissionDenied {
                    msg: "Shredder capability is missing, expired, revoked, or already used".into(),
                })?
        };
        let expected_operation = match (stored.mode, stored.passes) {
            (crate::cleaner::DeletionMode::PermanentDelete, 0) => {
                crate::cleaner::MutationOperation::PermanentDelete
            }
            (crate::cleaner::DeletionMode::SecureDelete, 1..=35) => {
                crate::cleaner::MutationOperation::SecureDelete
            }
            _ => {
                return Err(EmeraldError::PermissionDenied {
                    msg: "Shredder capability operation metadata is inconsistent".into(),
                });
            }
        };
        if stored.canonical_paths.len() != stored.plans.len()
            || stored
                .canonical_paths
                .iter()
                .zip(&stored.plans)
                .any(|(path, plan)| {
                    plan.operation() != expected_operation
                        || plan.len() != 1
                        || plan.paths().next() != Some(path.as_path())
                })
        {
            return Err(EmeraldError::PermissionDenied {
                msg: "Shredder capability operation metadata is inconsistent".into(),
            });
        }
        let authority = crate::cleaner::MutationAuthority::new();
        for plan in &stored.plans {
            authority.preflight(plan).map_err(EmeraldError::from)?;
        }
        let mut files_shredded = 0_u64;
        let mut logical_bytes_removed = 0_u64;
        let mut errors = Vec::new();
        let shredder = crate::cleaner::Shredder::with_passes(stored.passes as usize);
        for (path, plan) in stored.canonical_paths.iter().zip(stored.plans) {
            let logical_bytes = plan.logical_bytes();
            let result = if stored.mode == crate::cleaner::DeletionMode::SecureDelete {
                authority.execute_single_with_shredder(plan, &shredder)
            } else {
                authority.execute_single(plan)
            };
            match result {
                Ok(_) => {
                    files_shredded += 1;
                    logical_bytes_removed = logical_bytes_removed.saturating_add(logical_bytes);
                }
                Err(error) => {
                    errors.push(format!("{}: {error}", path.display()));
                    break;
                }
            }
        }
        Ok(ExecutedShredCapability {
            result: FfiShredResult {
                files_shredded,
                errors,
            },
            mode: stored.mode,
            logical_bytes_removed,
        })
    }

    fn new_threat_finding_id() -> Result<String, EmeraldError> {
        let mut random = [0_u8; 24];
        rand::rngs::OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| EmeraldError::InternalError {
                msg: "malware scan could not create opaque finding IDs".into(),
            })?;
        Ok(hex::encode(random))
    }

    #[cfg(all(test, not(feature = "app-store")))]
    fn install_and_publicize_threats(
        &self,
        threats: &[crate::models::protection::ThreatInfo],
        definition_version: &str,
    ) -> Result<Vec<FfiThreatInfo>, EmeraldError> {
        self.install_and_publicize_threats_with_id_factory(
            threats,
            definition_version,
            None,
            Self::new_threat_finding_id,
        )
    }

    fn install_and_publicize_threats_with_id_factory<F>(
        &self,
        threats: &[crate::models::protection::ThreatInfo],
        definition_version: &str,
        root_identity: Option<&FileIdentity>,
        mut next_id: F,
    ) -> Result<Vec<FfiThreatInfo>, EmeraldError>
    where
        F: FnMut() -> Result<String, EmeraldError>,
    {
        const MAX_ID_ATTEMPTS: usize = 8;
        let mut previews = self
            .threat_deletion_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        previews.clear();
        let exclusions = self.path_exclusions()?;
        let mut pending_previews = HashMap::new();
        let mut public_findings = Vec::new();
        for (index, threat) in threats
            .iter()
            .take(Self::MAX_THREAT_DELETION_PREVIEWS)
            .enumerate()
        {
            let mut finding_id = None;
            for _ in 0..MAX_ID_ATTEMPTS {
                let candidate = next_id()?;
                if !pending_previews.contains_key(&candidate)
                    && !public_findings
                        .iter()
                        .any(|finding: &FfiThreatInfo| finding.finding_id == candidate)
                {
                    finding_id = Some(candidate);
                    break;
                }
            }
            let finding_id = finding_id.ok_or_else(|| EmeraldError::InternalError {
                msg: "malware scan could not create unique opaque finding IDs".into(),
            })?;
            // An excluded item stays listed as a detection; it is never quarantined.
            let excluded = exclusions.touches(&threat.path);
            let remediation_available = !excluded
                && match crate::protection::quarantine::prepare_threat_remediation(threat) {
                    Ok(preview) => {
                        pending_previews.insert(
                            finding_id.clone(),
                            StoredThreatDeletionPreview {
                                captured_at: Instant::now(),
                                root_identity: root_identity.cloned(),
                                preview,
                            },
                        );
                        true
                    }
                    Err(_) => false,
                };
            let (signal, reason) = malware_signal_and_reason(&threat.matched_rule);
            public_findings.push(FfiThreatInfo {
                finding_id,
                safe_label: format!("Detected item {}", index + 1),
                threat_family: threat.threat_name.clone(),
                threat_type: malware_threat_type(threat.category),
                signal,
                definition_version: definition_version.to_string(),
                reason,
                confidence: malware_confidence(threat.severity),
                remediation_available,
                excluded,
            });
        }
        *previews = pending_previews;
        Ok(public_findings)
    }

    fn publicize_protection_result_with_id_factory<F>(
        &self,
        mut result: crate::models::protection::ProtectionResult,
        definition_version: &str,
        root_identity: Option<&FileIdentity>,
        next_id: F,
    ) -> Result<FfiProtectionResult, EmeraldError>
    where
        F: FnMut() -> Result<String, EmeraldError>,
    {
        use crate::models::protection::{ScanIssueReason, ScanTerminal};

        let finding_limit_exceeded = result.threats.len() > Self::MAX_THREAT_DELETION_PREVIEWS;
        let threats = self.install_and_publicize_threats_with_id_factory(
            &result.threats,
            definition_version,
            root_identity,
            next_id,
        )?;
        if finding_limit_exceeded {
            if result.terminal == ScanTerminal::Completed {
                result.terminal = ScanTerminal::Partial;
            }
            if !result
                .issue_reasons
                .contains(&ScanIssueReason::FindingLimitExceeded)
            {
                result
                    .issue_reasons
                    .push(ScanIssueReason::FindingLimitExceeded);
            }
        }
        Ok(FfiProtectionResult {
            threats,
            files_scanned: result.files_scanned,
            directories_scanned: result.directories_scanned,
            scan_duration_secs: result.scan_duration.as_secs_f64(),
            status: match result.status {
                crate::models::protection::ProtectionStatus::Clean => FfiProtectionStatus::Clean,
                crate::models::protection::ProtectionStatus::ThreatsFound(_) => {
                    FfiProtectionStatus::ThreatsFound
                }
                crate::models::protection::ProtectionStatus::ScanIncomplete(_) => {
                    FfiProtectionStatus::Incomplete
                }
            },
            terminal: scan_terminal_to_ffi(result.terminal),
            issue_reasons: result
                .issue_reasons
                .iter()
                .copied()
                .map(scan_issue_to_ffi)
                .collect(),
        })
    }

    #[cfg(all(test, not(feature = "app-store")))]
    fn publicize_protection_result(
        &self,
        result: crate::models::protection::ProtectionResult,
        definition_version: &str,
    ) -> Result<FfiProtectionResult, EmeraldError> {
        self.publicize_protection_result_with_id_factory(
            result,
            definition_version,
            None,
            Self::new_threat_finding_id,
        )
    }

    fn publicize_selected_root_protection_result(
        &self,
        result: crate::models::protection::ProtectionResult,
        definition_version: &str,
        root_identity: &FileIdentity,
    ) -> Result<FfiProtectionResult, EmeraldError> {
        self.publicize_protection_result_with_id_factory(
            result,
            definition_version,
            Some(root_identity),
            Self::new_threat_finding_id,
        )
    }

    fn consume_threat_remediation_preview(
        &self,
        finding_id: &str,
        action: FfiQuarantineAction,
        expected_root_identity: Option<&FileIdentity>,
    ) -> Result<crate::protection::quarantine::ThreatRemediationCapability, EmeraldError> {
        let mut previews = self
            .threat_deletion_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        previews
            .retain(|_, stored| stored.captured_at.elapsed() <= Self::THREAT_DELETION_PREVIEW_TTL);
        let stored = previews
            .remove(finding_id)
            .ok_or_else(|| EmeraldError::PermissionDenied {
                msg: "threat remediation requires a fresh opaque finding ID".into(),
            })?;
        if expected_root_identity
            .is_some_and(|expected| stored.root_identity.as_ref() != Some(expected))
        {
            return Err(EmeraldError::PermissionDenied {
                msg: "threat remediation does not belong to the selected folder".into(),
            });
        }
        stored
            .preview
            .confirm(action.to_internal())
            .map_err(EmeraldError::from)
    }

    fn new_quarantine_item_id() -> Result<String, EmeraldError> {
        Self::new_threat_finding_id()
    }

    fn install_and_publicize_quarantine_reviews<F>(
        &self,
        previews_to_install: Vec<crate::protection::quarantine::QuarantineReviewPreview>,
        mut next_id: F,
    ) -> Result<Vec<FfiQuarantineItem>, EmeraldError>
    where
        F: FnMut() -> Result<String, EmeraldError>,
    {
        const MAX_ID_ATTEMPTS: usize = 8;
        let mut pending = HashMap::new();
        let mut public = Vec::new();
        for (index, preview) in previews_to_install
            .into_iter()
            .take(Self::MAX_QUARANTINE_REVIEW_PREVIEWS)
            .enumerate()
        {
            let mut item_id = None;
            for _ in 0..MAX_ID_ATTEMPTS {
                let candidate = next_id()?;
                if !pending.contains_key(&candidate)
                    && !public
                        .iter()
                        .any(|item: &FfiQuarantineItem| item.item_id == candidate)
                {
                    item_id = Some(candidate);
                    break;
                }
            }
            let item_id = item_id.ok_or_else(|| EmeraldError::InternalError {
                msg: "could not create unique opaque quarantine item IDs".into(),
            })?;
            public.push(FfiQuarantineItem {
                item_id: item_id.clone(),
                safe_label: format!("Quarantined item {}", index + 1),
                threat_family: preview.threat_family().to_string(),
                quarantined_at: preview.quarantined_at().to_string(),
                available_actions: vec![
                    FfiQuarantineReviewAction::Restore,
                    FfiQuarantineReviewAction::RestoreAndIgnore,
                ],
            });
            pending.insert(
                item_id,
                StoredQuarantineReviewPreview {
                    captured_at: Instant::now(),
                    preview,
                },
            );
        }
        *self
            .quarantine_review_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = pending;
        Ok(public)
    }

    fn consume_quarantine_review_preview(
        &self,
        item_id: &str,
        action: FfiQuarantineReviewAction,
    ) -> Result<crate::protection::quarantine::QuarantineReviewCapability, EmeraldError> {
        if action == FfiQuarantineReviewAction::Delete {
            return Err(EmeraldError::PermissionDenied {
                msg: "permanent quarantine deletion is unavailable in the App Store edition".into(),
            });
        }
        let mut previews = self
            .quarantine_review_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        previews.retain(|_, stored| {
            stored.captured_at.elapsed() <= Self::QUARANTINE_REVIEW_PREVIEW_TTL
        });
        previews
            .remove(item_id)
            .ok_or_else(|| EmeraldError::PermissionDenied {
                msg: "quarantine action requires a fresh opaque item ID".into(),
            })?
            .preview
            .confirm(action.to_internal())
            .map_err(|_| EmeraldError::PermissionDenied {
                msg: "quarantine action could not be confirmed".into(),
            })
    }

    fn sweep_app_lifecycle_previews(previews: &mut HashMap<String, StoredAppLifecyclePreview>) {
        previews
            .retain(|_, stored| stored.captured_at.elapsed() <= Self::APP_LIFECYCLE_PREVIEW_TTL);
    }

    fn store_app_lifecycle_preview(
        &self,
        preview: AppLifecyclePreview,
    ) -> Result<String, EmeraldError> {
        let mut random = [0_u8; 24];
        rand::rngs::OsRng
            .try_fill_bytes(&mut random)
            .map_err(|error| EmeraldError::InternalError {
                msg: format!("could not create app lifecycle preview token: {error}"),
            })?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut previews = self
            .app_lifecycle_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::sweep_app_lifecycle_previews(&mut previews);
        if previews.len() >= Self::MAX_APP_LIFECYCLE_PREVIEWS {
            if let Some(oldest) = previews
                .iter()
                .min_by_key(|(_, stored)| stored.captured_at)
                .map(|(token, _)| token.clone())
            {
                previews.remove(&oldest);
            }
        }
        previews.insert(
            token.clone(),
            StoredAppLifecyclePreview {
                captured_at: Instant::now(),
                preview,
            },
        );
        Ok(token)
    }

    fn consume_app_lifecycle_preview(
        &self,
        token: &str,
    ) -> Result<AppLifecyclePreview, EmeraldError> {
        let mut previews = self
            .app_lifecycle_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::sweep_app_lifecycle_previews(&mut previews);
        let stored = previews
            .remove(token)
            .ok_or_else(|| EmeraldError::PermissionDenied {
                msg: "app lifecycle operation requires a fresh preview".into(),
            })?;
        if stored.captured_at.elapsed() > Self::APP_LIFECYCLE_PREVIEW_TTL {
            return Err(EmeraldError::PermissionDenied {
                msg: "app lifecycle preview expired; scan again".into(),
            });
        }
        Ok(stored.preview)
    }

    fn publicize_installed_apps(
        &self,
        apps: Vec<crate::uninstaller::InstalledApp>,
    ) -> Result<Vec<FfiInstalledApp>, EmeraldError> {
        self.installed_app_inventory_revision
            .fetch_add(1, Ordering::SeqCst);
        let mut inventory = self
            .installed_app_inventory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inventory
            .retain(|_, stored| stored.captured_at.elapsed() <= Self::INSTALLED_APP_INVENTORY_TTL);
        let exclusions = self.path_exclusions()?;
        let mut stored = HashMap::with_capacity(apps.len());
        let mut public = Vec::with_capacity(apps.len());
        for app in apps {
            let validated_path = app.path.canonicalize().ok();
            let identity = validated_path
                .as_deref()
                .and_then(|path| FileIdentity::capture(path).ok());
            // ponytail: bounded by 1,024 inventory items; index by file identity if that cap grows.
            let prior_id = inventory.iter().find_map(|(id, prior)| {
                (validated_path.is_some()
                    && identity.is_some()
                    && prior.validated_path == validated_path
                    && prior.identity == identity
                    && prior.app.bundle_id == app.bundle_id
                    && prior.app.version == app.version
                    && !stored.contains_key(id))
                .then(|| id.clone())
            });
            let inventory_id = if let Some(prior_id) = prior_id {
                prior_id
            } else {
                let mut random = [0_u8; 24];
                rand::rngs::OsRng.try_fill_bytes(&mut random).map_err(|_| {
                    EmeraldError::InternalError {
                        msg: "could not create opaque app inventory ID".into(),
                    }
                })?;
                hex::encode(random)
            };
            public.push(FfiInstalledApp {
                inventory_id: inventory_id.clone(),
                name: app.name.clone(),
                bundle_id: app.bundle_id.clone(),
                path: if app.path.starts_with("/Applications") {
                    "Applications".to_string()
                } else {
                    "User Applications".to_string()
                },
                version: app.version.clone().unwrap_or_default(),
                size: app.size,
                is_app_store: app.is_app_store,
                excluded: validated_path
                    .as_deref()
                    .is_some_and(|path| exclusions.touches(path)),
            });
            stored.insert(
                inventory_id,
                StoredInstalledApp {
                    captured_at: Instant::now(),
                    app,
                    validated_path,
                    identity,
                },
            );
        }
        if stored.len() > Self::MAX_INSTALLED_APP_INVENTORY {
            return Err(EmeraldError::ScanFailed {
                msg: "Application inventory exceeds the safe review limit".into(),
            });
        }
        *inventory = stored;
        Ok(public)
    }

    #[cfg(test)]
    fn publicize_application_inventory(
        &self,
        report: crate::uninstaller::InventoryReport,
    ) -> Result<FfiApplicationInventoryResult, EmeraldError> {
        let mut history = self
            .application_owner_history
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.publicize_application_inventory_with_history(report, &mut history)
    }

    fn publicize_application_inventory_with_history(
        &self,
        report: crate::uninstaller::InventoryReport,
        history: &mut crate::uninstaller::OwnerHistory,
    ) -> Result<FfiApplicationInventoryResult, EmeraldError> {
        use crate::ffi::types::{
            FfiApplicationOwnerObservation, FfiApplicationOwnerPresence as PublicPresence,
        };
        use crate::uninstaller::OwnerPresence;
        use crate::uninstaller::{InventoryRoot, InventoryRootState, InventoryStatus};
        let owners = history
            .observe(&report)
            .map_err(|_| EmeraldError::InternalError {
                msg: "Application owner observation could not be created".into(),
            })?
            .into_iter()
            .map(|owner| FfiApplicationOwnerObservation {
                owner_id: owner.id,
                name: owner.name,
                bundle_id: owner.bundle_id,
                presence: match owner.presence {
                    OwnerPresence::Present => PublicPresence::Present,
                    OwnerPresence::MovedWithinKnownRoots => PublicPresence::MovedWithinKnownRoots,
                    OwnerPresence::ChangedOrReinstalled => PublicPresence::ChangedOrReinstalled,
                    OwnerPresence::DuplicateBundleIdentifier => {
                        PublicPresence::DuplicateBundleIdentifier
                    }
                    OwnerPresence::Unavailable => PublicPresence::Unavailable,
                    OwnerPresence::NotFoundInKnownRoots => PublicPresence::NotFoundInKnownRoots,
                    OwnerPresence::RestoredUnverified => PublicPresence::RestoredUnverified,
                },
            })
            .collect();
        let status = match report.status() {
            InventoryStatus::CompleteWithinKnownRoots => {
                FfiApplicationInventoryStatus::CompleteWithinKnownRoots
            }
            InventoryStatus::Partial => FfiApplicationInventoryStatus::Partial,
            InventoryStatus::Failed => FfiApplicationInventoryStatus::Failed,
        };
        let coverage = report
            .roots
            .into_iter()
            .map(|(root, state)| FfiApplicationInventoryCoverage {
                root: match root {
                    InventoryRoot::Applications => FfiApplicationInventoryRoot::Applications,
                    InventoryRoot::UserApplications => {
                        FfiApplicationInventoryRoot::UserApplications
                    }
                },
                state: match state {
                    InventoryRootState::Enumerated => FfiApplicationInventoryRootState::Enumerated,
                    InventoryRootState::Missing => FfiApplicationInventoryRootState::Missing,
                    InventoryRootState::PermissionRequired => {
                        FfiApplicationInventoryRootState::PermissionRequired
                    }
                    InventoryRootState::Inaccessible => {
                        FfiApplicationInventoryRootState::Inaccessible
                    }
                    InventoryRootState::Partial => FfiApplicationInventoryRootState::Partial,
                    InventoryRootState::Changed => FfiApplicationInventoryRootState::Changed,
                },
            })
            .collect();
        // Partial/failure refresh invalidates old live IDs; it never converts
        // missing entries into removed-owner records or mutation capabilities.
        let apps = self.publicize_installed_apps(report.apps)?;
        Ok(FfiApplicationInventoryResult {
            apps,
            status,
            coverage,
            owners,
            owner_history_state: match history.state() {
                crate::uninstaller::OwnerHistoryState::SessionOnly => {
                    crate::ffi::types::FfiApplicationOwnerHistoryState::SessionOnly
                }
                crate::uninstaller::OwnerHistoryState::Saved => {
                    crate::ffi::types::FfiApplicationOwnerHistoryState::Saved
                }
                crate::uninstaller::OwnerHistoryState::Unavailable => {
                    crate::ffi::types::FfiApplicationOwnerHistoryState::Unavailable
                }
                crate::uninstaller::OwnerHistoryState::InvalidStore => {
                    crate::ffi::types::FfiApplicationOwnerHistoryState::InvalidStore
                }
                crate::uninstaller::OwnerHistoryState::UnsupportedVersion => {
                    crate::ffi::types::FfiApplicationOwnerHistoryState::UnsupportedVersion
                }
            },
        })
    }

    fn consume_installed_app(
        &self,
        inventory_id: &str,
    ) -> Result<crate::uninstaller::InstalledApp, EmeraldError> {
        let mut inventory = self
            .installed_app_inventory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inventory
            .retain(|_, stored| stored.captured_at.elapsed() <= Self::INSTALLED_APP_INVENTORY_TTL);
        inventory
            .remove(inventory_id)
            .map(|stored| stored.app)
            .ok_or_else(|| EmeraldError::PermissionDenied {
                msg: "uninstall requires a fresh opaque inventory ID".into(),
            })
    }

    fn installed_app_inventory_target(
        &self,
        inventory_id: &str,
    ) -> Result<(crate::uninstaller::InstalledApp, PathBuf, FileIdentity), FfiStorageItemActionReason>
    {
        let mut inventory = self
            .installed_app_inventory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inventory
            .retain(|_, stored| stored.captured_at.elapsed() <= Self::INSTALLED_APP_INVENTORY_TTL);
        let stored = inventory
            .get(inventory_id)
            .ok_or(FfiStorageItemActionReason::MissingAuthority)?;
        let validated_path = stored
            .validated_path
            .clone()
            .ok_or(FfiStorageItemActionReason::InputUnavailable)?;
        let identity = stored
            .identity
            .clone()
            .ok_or(FfiStorageItemActionReason::InputUnavailable)?;
        Ok((stored.app.clone(), validated_path, identity))
    }

    fn validate_installed_app_path(
        validated_path: &Path,
        expected_identity: &FileIdentity,
    ) -> Result<PathBuf, FfiStorageItemActionReason> {
        let metadata = std::fs::symlink_metadata(validated_path)
            .map_err(|_| FfiStorageItemActionReason::InputUnavailable)?;
        if metadata.file_type().is_symlink()
            || !expected_identity.matches_scope_root(&FileIdentity::from_metadata(&metadata))
        {
            return Err(FfiStorageItemActionReason::IdentityChanged);
        }
        let canonical = validated_path
            .canonicalize()
            .map_err(|_| FfiStorageItemActionReason::IdentityChanged)?;
        if canonical != validated_path {
            return Err(FfiStorageItemActionReason::IdentityChanged);
        }
        let refreshed = std::fs::symlink_metadata(&canonical)
            .map_err(|_| FfiStorageItemActionReason::InputUnavailable)?;
        if !expected_identity.matches_scope_root(&FileIdentity::from_metadata(&refreshed)) {
            return Err(FfiStorageItemActionReason::IdentityChanged);
        }
        Ok(canonical)
    }

    fn installed_app_icon_error(reason: FfiStorageItemActionReason) -> EmeraldError {
        match reason {
            FfiStorageItemActionReason::IdentityChanged => EmeraldError::IdentityChanged {
                msg: "Application changed since inventory".into(),
            },
            _ => EmeraldError::InputUnavailable {
                msg: "Application inventory item unavailable".into(),
            },
        }
    }

    fn publicize_update_apps(
        &self,
        apps: Vec<crate::updater::UpdatableApp>,
    ) -> Result<Vec<FfiUpdatableApp>, EmeraldError> {
        let mut capabilities = self
            .update_capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        capabilities
            .retain(|_, stored| stored.captured_at.elapsed() <= Self::UPDATE_CAPABILITY_TTL);
        let mut public = Vec::with_capacity(apps.len());
        for app in apps {
            let mut random = [0_u8; 24];
            rand::rngs::OsRng.try_fill_bytes(&mut random).map_err(|_| {
                EmeraldError::InternalError {
                    msg: "could not create opaque update ID".into(),
                }
            })?;
            let update_id = hex::encode(random);
            public.push(FfiUpdatableApp {
                name: app.name.clone(),
                // Compatibility field: carries an opaque one-shot update ID.
                bundle_id: update_id.clone(),
                // Compatibility field: safe provider bundle label, never a local path.
                path: app.bundle_id.clone(),
                current_version: app.current_version.clone().unwrap_or_default(),
                latest_version: app.latest_version.clone().unwrap_or_default(),
                update_source: app.update_source.display_name().to_string(),
                availability: match app.availability {
                    crate::updater::UpdateAvailability::UpdateAvailable => {
                        FfiUpdateAvailability::UpdateAvailable
                    }
                    crate::updater::UpdateAvailability::OfficialHandoffRequired => {
                        FfiUpdateAvailability::OfficialHandoffRequired
                    }
                },
                execution_ready: true,
            });
            capabilities.insert(
                update_id,
                StoredUpdateCapability {
                    captured_at: Instant::now(),
                    app,
                },
            );
        }
        while capabilities.len() > Self::MAX_UPDATE_CAPABILITIES {
            let Some(oldest) = capabilities
                .iter()
                .min_by_key(|(_, stored)| stored.captured_at)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            capabilities.remove(&oldest);
        }
        Ok(public)
    }

    /// Convert cache entries into redacted display facts without inserting
    /// them into the one-shot execution capability store.
    fn display_cached_update_apps(
        &self,
        apps: Vec<crate::updater::UpdatableApp>,
    ) -> Result<Vec<FfiUpdatableApp>, EmeraldError> {
        apps.into_iter()
            .map(|app| {
                let mut random = [0_u8; 24];
                rand::rngs::OsRng.try_fill_bytes(&mut random).map_err(|_| {
                    EmeraldError::InternalError {
                        msg: "could not create opaque display ID".into(),
                    }
                })?;
                Ok(FfiUpdatableApp {
                    name: app.name,
                    bundle_id: hex::encode(random),
                    path: app.bundle_id,
                    current_version: app.current_version.unwrap_or_default(),
                    latest_version: app.latest_version.unwrap_or_default(),
                    update_source: app.update_source.display_name().to_string(),
                    availability: match app.availability {
                        crate::updater::UpdateAvailability::UpdateAvailable => {
                            FfiUpdateAvailability::UpdateAvailable
                        }
                        crate::updater::UpdateAvailability::OfficialHandoffRequired => {
                            FfiUpdateAvailability::OfficialHandoffRequired
                        }
                    },
                    execution_ready: false,
                })
            })
            .collect()
    }

    fn ffi_app_update_result(
        update_id: String,
        result: crate::updater::AppUpdateResult,
    ) -> FfiAppUpdateResult {
        Self::ffi_update_outcome(
            update_id,
            result.name,
            result.update_source.display_name().to_string(),
            result.outcome,
        )
    }

    fn ffi_os_update_status(
        status: &crate::updater::OsUpdateStatus,
    ) -> (FfiOsUpdateStatus, String, bool) {
        match status {
            crate::updater::OsUpdateStatus::Unknown => {
                (FfiOsUpdateStatus::Unknown, String::new(), false)
            }
            crate::updater::OsUpdateStatus::None => (FfiOsUpdateStatus::None, String::new(), false),
            crate::updater::OsUpdateStatus::Available {
                version,
                requires_restart,
            } => (
                FfiOsUpdateStatus::Available,
                version.clone(),
                *requires_restart,
            ),
        }
    }

    fn ffi_update_outcome(
        update_id: String,
        name: String,
        update_source: String,
        outcome: crate::updater::UpdateOutcome,
    ) -> FfiAppUpdateResult {
        use crate::updater::{
            UpdateFailureReason as Failure, UpdateOutcome, UpdateSkipReason as Skip,
        };
        let (terminal, reason) = match outcome {
            UpdateOutcome::Success => (FfiUpdateTerminal::Success, None),
            UpdateOutcome::Skipped { reason } => (
                FfiUpdateTerminal::Skipped,
                Some(match reason {
                    Skip::OfficialHandoffRequired => FfiUpdateReason::OfficialHandoffRequired,
                    Skip::Cancelled => FfiUpdateReason::Cancelled,
                    Skip::AppRunning => FfiUpdateReason::AppRunning,
                    Skip::OpenedForSelfUpdate => FfiUpdateReason::OpenedForSelfUpdate,
                }),
            ),
            UpdateOutcome::Failed { reason } => (
                FfiUpdateTerminal::Failed,
                Some(match reason {
                    Failure::ProviderUnavailable => FfiUpdateReason::ProviderUnavailable,
                    Failure::ProviderStateIndeterminate => {
                        FfiUpdateReason::ProviderStateIndeterminate
                    }
                    Failure::InvalidProviderIdentity => FfiUpdateReason::InvalidProviderIdentity,
                    Failure::InvalidProviderAuthority => FfiUpdateReason::InvalidProviderAuthority,
                    Failure::InvalidVersion => FfiUpdateReason::InvalidVersion,
                    Failure::DowngradeRejected => FfiUpdateReason::DowngradeRejected,
                    Failure::MinimumOsUnsupported => FfiUpdateReason::MinimumOsUnsupported,
                    Failure::RunningStateUnavailable => FfiUpdateReason::RunningStateUnavailable,
                    Failure::InsufficientDiskSpace => FfiUpdateReason::InsufficientDiskSpace,
                    Failure::DownloadRejected => FfiUpdateReason::DownloadRejected,
                    Failure::PayloadTooLarge => FfiUpdateReason::PayloadTooLarge,
                    Failure::HashMismatch => FfiUpdateReason::HashMismatch,
                    Failure::SignatureInvalid => FfiUpdateReason::SignatureInvalid,
                    Failure::ExtractionUnsafe => FfiUpdateReason::ExtractionUnsafe,
                    Failure::InstallFailed => FfiUpdateReason::InstallFailed,
                    Failure::RollbackFailed => FfiUpdateReason::RollbackFailed,
                    Failure::HandoffFailed => FfiUpdateReason::HandoffFailed,
                    Failure::NotFound => FfiUpdateReason::NotFound,
                    Failure::UnsupportedPackage => FfiUpdateReason::UnsupportedPackage,
                }),
            ),
        };
        let outcome = match (terminal, reason) {
            (FfiUpdateTerminal::Success, _) => "Success".to_string(),
            (FfiUpdateTerminal::Skipped, Some(reason)) => format!("Skipped: {reason:?}"),
            (FfiUpdateTerminal::Failed, Some(reason)) => format!("Failed: {reason:?}"),
            (FfiUpdateTerminal::Skipped, None) => "Skipped".to_string(),
            (FfiUpdateTerminal::Failed, None) => "Failed".to_string(),
        };
        FfiAppUpdateResult {
            update_id,
            name,
            update_source,
            terminal,
            reason,
            outcome,
        }
    }

    fn ffi_batch_update_result(
        results: Vec<FfiAppUpdateResult>,
        duration: Duration,
    ) -> FfiBatchUpdateResult {
        let succeeded = results
            .iter()
            .filter(|result| result.terminal == FfiUpdateTerminal::Success)
            .count() as u64;
        let failed = results
            .iter()
            .filter(|result| result.terminal == FfiUpdateTerminal::Failed)
            .count() as u64;
        let skipped = results.len() as u64 - succeeded - failed;
        FfiBatchUpdateResult {
            results,
            succeeded,
            failed,
            skipped,
            duration_ms: duration.as_millis() as u64,
        }
    }

    /// Enforce one correlated terminal result for every reviewed ID. Any
    /// missing, duplicate, unknown, or duplicate-reviewed ID invalidates the
    /// provider batch as a whole because partial rows cannot be trusted.
    fn normalize_update_batch_results(
        update_ids: &[String],
        results: Vec<FfiAppUpdateResult>,
        duration: Duration,
    ) -> FfiBatchUpdateResult {
        let reviewed = update_ids
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        if reviewed.len() != update_ids.len() || results.len() != update_ids.len() {
            return Self::invalid_update_batch(update_ids, duration);
        }

        let mut results_by_id = HashMap::with_capacity(results.len());
        for result in results {
            if !reviewed.contains(result.update_id.as_str())
                || results_by_id
                    .insert(result.update_id.clone(), result)
                    .is_some()
            {
                return Self::invalid_update_batch(update_ids, duration);
            }
        }
        let ordered = update_ids
            .iter()
            .map(|update_id| {
                results_by_id
                    .remove(update_id)
                    .expect("exact provider result IDs were validated")
            })
            .collect();
        Self::ffi_batch_update_result(ordered, duration)
    }

    fn invalid_update_batch(update_ids: &[String], duration: Duration) -> FfiBatchUpdateResult {
        let results = update_ids
            .iter()
            .map(|update_id| {
                Self::ffi_update_outcome(
                    update_id.clone(),
                    String::new(),
                    String::new(),
                    crate::updater::UpdateOutcome::Failed {
                        reason: crate::updater::UpdateFailureReason::InvalidProviderAuthority,
                    },
                )
            })
            .collect();
        Self::ffi_batch_update_result(results, duration)
    }

    fn safe_update_batch_call<F>(update_ids: &[String], call: F) -> FfiBatchUpdateResult
    where
        F: FnOnce() -> FfiBatchUpdateResult,
    {
        super::safe_call_or(
            Self::invalid_update_batch(update_ids, Duration::ZERO),
            AssertUnwindSafe(call),
        )
    }

    fn ffi_uninstall_target_result(
        target: &crate::uninstaller::UninstallTargetResult,
    ) -> FfiUninstallTargetResult {
        FfiUninstallTargetResult {
            kind: match target.kind {
                crate::uninstaller::UninstallTargetKind::AppBundle => {
                    FfiUninstallTargetKind::AppBundle
                }
                crate::uninstaller::UninstallTargetKind::Leftover => {
                    FfiUninstallTargetKind::Leftover
                }
            },
            terminal: match target.terminal {
                crate::uninstaller::UninstallTargetTerminal::Removed => {
                    FfiUninstallTargetTerminal::Removed
                }
                crate::uninstaller::UninstallTargetTerminal::Failed => {
                    FfiUninstallTargetTerminal::Failed
                }
                crate::uninstaller::UninstallTargetTerminal::NotAttempted => {
                    FfiUninstallTargetTerminal::NotAttempted
                }
            },
            reason: target.reason.map(|reason| match reason {
                crate::uninstaller::UninstallFailureReason::RunningApp => {
                    FfiUninstallFailureReason::RunningApp
                }
                crate::uninstaller::UninstallFailureReason::RunningStateUnavailable => {
                    FfiUninstallFailureReason::RunningStateUnavailable
                }
                crate::uninstaller::UninstallFailureReason::IdentityChanged => {
                    FfiUninstallFailureReason::IdentityChanged
                }
                crate::uninstaller::UninstallFailureReason::MutationFailed => {
                    FfiUninstallFailureReason::MutationFailed
                }
                crate::uninstaller::UninstallFailureReason::RecoveryRequired => {
                    FfiUninstallFailureReason::RecoveryRequired
                }
            }),
        }
    }

    fn ffi_uninstall_exec_result(
        inventory_id: String,
        result: &crate::uninstaller::UninstallExecResult,
    ) -> FfiUninstallExecResult {
        FfiUninstallExecResult {
            inventory_id,
            app_name: result.app_name.clone(),
            bundle_id: result.bundle_id.clone(),
            bytes_freed: result.bytes_freed,
            succeeded_count: result.succeeded.len() as u64,
            failed_count: result.failed.len() as u64,
            failed_paths: result
                .failed
                .iter()
                .map(|_| "Mutation failed".to_string())
                .collect(),
            app_bundle_removed: result.app_bundle_removed,
            target_results: result
                .target_results
                .iter()
                .map(Self::ffi_uninstall_target_result)
                .collect(),
        }
    }

    fn redact_application_error(error: EmeraldError) -> EmeraldError {
        match error {
            EmeraldError::PermissionDenied { .. } => EmeraldError::PermissionDenied {
                msg: "Application operation requires a fresh safe review".into(),
            },
            EmeraldError::InputUnavailable { .. } => EmeraldError::InputUnavailable {
                msg: "Application is unavailable; refresh the inventory".into(),
            },
            EmeraldError::IdentityChanged { .. } => EmeraldError::IdentityChanged {
                msg: "Application changed; refresh the inventory".into(),
            },
            EmeraldError::NotFound { .. } => EmeraldError::NotFound {
                msg: "Application inventory changed; scan again".into(),
            },
            EmeraldError::ScanFailed { .. } => EmeraldError::ScanFailed {
                msg: "Application inventory could not be completed".into(),
            },
            EmeraldError::CleanupFailed { .. } => EmeraldError::CleanupFailed {
                msg: "Application operation failed safely".into(),
            },
            EmeraldError::InternalError { .. } => EmeraldError::InternalError {
                msg: "Application operation is temporarily unavailable".into(),
            },
        }
    }

    fn consume_update_capability(
        &self,
        update_id: &str,
    ) -> Result<crate::updater::UpdatableApp, EmeraldError> {
        let mut capabilities = self
            .update_capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        capabilities
            .retain(|_, stored| stored.captured_at.elapsed() <= Self::UPDATE_CAPABILITY_TTL);
        capabilities
            .remove(update_id)
            .map(|stored| stored.app)
            .ok_or_else(|| EmeraldError::PermissionDenied {
                msg: "update requires a fresh opaque update ID".into(),
            })
    }

    /// Atomically consume an exact reviewed set. Validation happens for every
    /// ID before removal, so one stale/duplicate ID cannot partially authorize
    /// a batch.
    fn consume_update_capabilities(
        &self,
        update_ids: &[String],
    ) -> Result<Vec<(String, crate::updater::UpdatableApp)>, EmeraldError> {
        if update_ids.is_empty() {
            return Err(EmeraldError::PermissionDenied {
                msg: "batch update requires reviewed opaque update IDs".into(),
            });
        }
        let unique = update_ids.iter().collect::<HashSet<_>>();
        if unique.len() != update_ids.len() {
            return Err(EmeraldError::PermissionDenied {
                msg: "batch update IDs must be unique".into(),
            });
        }
        let mut capabilities = self
            .update_capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        capabilities
            .retain(|_, stored| stored.captured_at.elapsed() <= Self::UPDATE_CAPABILITY_TTL);
        if update_ids.iter().any(|id| !capabilities.contains_key(id)) {
            return Err(EmeraldError::PermissionDenied {
                msg: "batch update requires fresh opaque update IDs".into(),
            });
        }
        Ok(update_ids
            .iter()
            .map(|id| {
                let stored = capabilities
                    .remove(id)
                    .expect("all capability IDs were validated while locked");
                (id.clone(), stored.app)
            })
            .collect())
    }

    fn resolve_update_capability(&self, update_id: &str) -> Option<crate::updater::UpdatableApp> {
        let mut capabilities = self
            .update_capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        capabilities
            .retain(|_, stored| stored.captured_at.elapsed() <= Self::UPDATE_CAPABILITY_TTL);
        capabilities.get(update_id).map(|stored| stored.app.clone())
    }

    fn cleanup_preview_required(feature: FfiFeature) -> bool {
        let required = matches!(
            feature,
            FfiFeature::SystemJunkClean
                | FfiFeature::CleanBrokenPreferences
                | FfiFeature::MailAttachmentsClean
                | FfiFeature::DuplicatesClean
                | FfiFeature::SimilarImagesClean
                | FfiFeature::DownloadsClean
                | FfiFeature::LargeOldFilesClean
                | FfiFeature::SpaceLensDelete
                | FfiFeature::DevJunkClean
                | FfiFeature::ScreenshotsClean
                | FfiFeature::InstallersClean
                | FfiFeature::IosBackupsClean
                | FfiFeature::PrivacyTracesClean
                | FfiFeature::UninstallLeftovers
                | FfiFeature::AppReset
        );
        #[cfg(not(feature = "app-store"))]
        {
            required || matches!(feature, FfiFeature::ShredFiles)
        }
        #[cfg(feature = "app-store")]
        {
            required
        }
    }

    fn allowed_mutation_operations(
        feature: FfiFeature,
    ) -> Result<Vec<crate::cleaner::MutationOperation>, EmeraldError> {
        use crate::cleaner::{DeletionMode, MutationOperation};

        let policy = crate::cleaner::deletion_policy(feature.cleanup_feature());
        if policy.allowed_modes.iter().any(|mode| {
            matches!(
                mode,
                DeletionMode::Quarantine | DeletionMode::PlatformManaged | DeletionMode::Transform
            )
        }) {
            return Err(EmeraldError::PermissionDenied {
                msg: format!("{feature:?} requires its dedicated mutation authority"),
            });
        }

        Ok(policy
            .allowed_modes
            .iter()
            .map(|mode| match mode {
                DeletionMode::PermanentDelete => MutationOperation::PermanentDelete,
                DeletionMode::Trash => MutationOperation::Trash,
                DeletionMode::SecureDelete => MutationOperation::SecureDelete,
                DeletionMode::Quarantine
                | DeletionMode::PlatformManaged
                | DeletionMode::Transform => unreachable!("specialized modes rejected above"),
            })
            .collect())
    }

    fn cleanup_allowed_roots(feature: FfiFeature) -> Result<Vec<PathBuf>, EmeraldError> {
        let home = crate::home_dir().ok_or_else(|| EmeraldError::InternalError {
            msg: "Cannot determine home directory".into(),
        })?;
        let temp_fixtures = PathBuf::from("/private/var/folders");
        let roots = match feature {
            FfiFeature::SystemJunkClean | FfiFeature::EmptyTrash => vec![
                home.join("Library/Caches"),
                home.join("Library/Logs"),
                home.join("Library/Mail Downloads"),
                home.join("Library/Application Support"),
                home.join("Library/Containers"),
                home.join("Library/Saved Application State"),
                home.join("Library/Group Containers"),
                home.join("Library/Developer/Xcode"),
                home.join("Library/Updates"),
                home.join(".cargo/registry/cache"),
                home.join(".Trash"),
                home.join("Downloads"),
                PathBuf::from("/Library/Caches"),
                PathBuf::from("/Library/Logs"),
                PathBuf::from("/private/var/log"),
                temp_fixtures,
            ],
            FfiFeature::MailAttachmentsClean => vec![
                home.join("Library/Mail Downloads"),
                home.join("Library/Containers/com.apple.mail"),
                temp_fixtures,
            ],
            FfiFeature::DownloadsClean => vec![home.join("Downloads"), temp_fixtures],
            FfiFeature::ScreenshotsClean => vec![
                home.join("Desktop"),
                home.join("Documents"),
                home.join("Pictures"),
                home.join("Downloads"),
                temp_fixtures,
            ],
            FfiFeature::IosBackupsClean => vec![
                home.join("Library/Application Support/MobileSync/Backup"),
                temp_fixtures,
            ],
            FfiFeature::DuplicatesClean
            | FfiFeature::LargeOldFilesClean
            | FfiFeature::SpaceLensDelete => vec![
                home.join("Documents"),
                home.join("Desktop"),
                home.join("Pictures"),
                home.join("Music"),
                home.join("Movies"),
                home.join("Downloads"),
                temp_fixtures,
            ],
            _ => vec![
                home.join("Library/Caches"),
                home.join("Library/Logs"),
                home.join("Library/Application Support"),
                home.join("Downloads"),
                temp_fixtures,
            ],
        };
        Ok(roots)
    }

    fn install_cleanup_preview(
        &self,
        feature: FfiFeature,
        files: Vec<crate::models::FileInfo>,
    ) -> Result<(), EmeraldError> {
        let roots = Self::cleanup_allowed_roots(feature)?;
        self.install_cleanup_preview_with_roots(feature, files, roots)
    }

    fn install_cleanup_preview_with_roots(
        &self,
        feature: FfiFeature,
        files: Vec<crate::models::FileInfo>,
        roots: Vec<PathBuf>,
    ) -> Result<(), EmeraldError> {
        let stored = self.capture_cleanup_preview_with_roots(feature, files, roots)?;
        self.cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(feature, stored);
        Ok(())
    }

    /// Cleanup authority for a batch of rows, without letting one row fail the scan: a row
    /// whose authority cannot be captured (it changed since the walk, cannot be read all the
    /// way down, or is protected) is returned in the second value for the caller to leave out
    /// and report as partial. The batch is tried whole first, so the usual case costs one pass.
    fn capture_cleanup_preview_skipping(
        &self,
        feature: FfiFeature,
        files: Vec<crate::models::FileInfo>,
        roots: Vec<PathBuf>,
    ) -> Result<(StoredCleanupPreview, HashSet<PathBuf>), EmeraldError> {
        if let Ok(preview) =
            self.capture_cleanup_preview_with_roots(feature, files.clone(), roots.clone())
        {
            return Ok((preview, HashSet::new()));
        }
        let mut dropped = HashSet::new();
        let kept: Vec<_> = files
            .into_iter()
            .filter(|file| {
                let captured = self
                    .capture_cleanup_preview_with_roots(feature, vec![file.clone()], roots.clone())
                    .is_ok();
                if !captured {
                    dropped.insert(file.path.clone());
                }
                captured
            })
            .collect();
        match self.capture_cleanup_preview_with_roots(feature, kept.clone(), roots.clone()) {
            Ok(preview) => Ok((preview, dropped)),
            // Changed again between the two passes: nothing in this result gets authority.
            Err(_) => {
                dropped.extend(kept.into_iter().map(|file| file.path));
                Ok((
                    self.capture_cleanup_preview_with_roots(feature, Vec::new(), roots)?,
                    dropped,
                ))
            }
        }
    }

    fn capture_cleanup_preview_with_roots(
        &self,
        feature: FfiFeature,
        files: Vec<crate::models::FileInfo>,
        roots: Vec<PathBuf>,
    ) -> Result<StoredCleanupPreview, EmeraldError> {
        let allowed_refs: Vec<&std::path::Path> = roots.iter().map(PathBuf::as_path).collect();
        for file in files.iter().filter(|file| file.is_safe_to_delete) {
            if matches!(feature, FfiFeature::SimilarImagesClean)
                && Self::is_photos_library_path(&file.path)
            {
                return Err(EmeraldError::PermissionDenied {
                    msg: format!(
                        "Photos library targets require Photos-managed deletion: {}",
                        file.path.display()
                    ),
                });
            }
            if !crate::utils::is_path_under(&file.path, &allowed_refs) {
                return Err(EmeraldError::PermissionDenied {
                    msg: format!(
                        "scanner returned a path outside the cleanup scope: {}",
                        file.path.display()
                    ),
                });
            }
        }
        let scope = if files.is_empty() {
            crate::cleaner::MutationScope::empty()
        } else {
            crate::cleaner::MutationScope::confined_to_any(
                roots.into_iter().filter(|root| root.is_dir()),
            )
            .map_err(EmeraldError::from)?
        };
        let allowed_operations = Self::allowed_mutation_operations(feature)?;
        let preview = Cleaner::new()
            .capture_cleanup_preview(&files, &allowed_operations, scope)
            .map_err(EmeraldError::from)?;
        Ok(StoredCleanupPreview {
            captured_at: Instant::now(),
            preview,
        })
    }

    fn invalidate_space_lens_cleanup_previews(&self) {
        let _capability = self
            .space_lens_cleanup_capabilities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.space_lens_reviews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&FfiFeature::SpaceLensDelete);
        self.storage_cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&FfiFeature::SpaceLensDelete);
    }

    fn preview_file(path: PathBuf, size: u64, is_safe_to_delete: bool) -> crate::models::FileInfo {
        crate::models::FileInfo {
            path,
            size,
            category: crate::models::JunkCategory::SystemJunk,
            modified: None,
            is_safe_to_delete,
        }
    }

    fn install_cleanup_preview_entries(
        &self,
        feature: FfiFeature,
        entries: impl IntoIterator<Item = (PathBuf, u64, bool)>,
    ) -> Result<(), EmeraldError> {
        self.install_cleanup_preview(
            feature,
            entries
                .into_iter()
                .map(|(path, size, safe)| Self::preview_file(path, size, safe))
                .collect(),
        )
    }

    fn scan_screenshots_with_scanner(
        &self,
        scanner: crate::scanner::ScreenshotsScanner,
    ) -> Result<FfiScreenshotsResult, EmeraldError> {
        let (result, roots) = scanner
            .scan_with_capture_roots()
            .map_err(EmeraldError::from)?;
        self.install_cleanup_preview_with_roots(
            FfiFeature::ScreenshotsClean,
            result
                .items
                .iter()
                .map(|item| Self::preview_file(item.path.clone(), item.size, true))
                .collect(),
            roots,
        )?;

        Ok(FfiScreenshotsResult {
            items: result
                .items
                .into_iter()
                .map(|item| FfiScreenshotItem {
                    path: item.path.display().to_string(),
                    size: item.size,
                    age_days: item.age_days,
                })
                .collect(),
            total_size: result.total_size,
        })
    }

    fn new_duplicate_candidate_id() -> Result<String, EmeraldError> {
        let mut random = [0_u8; 24];
        rand::rngs::OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| EmeraldError::InternalError {
                msg: "duplicate scan could not create opaque candidate IDs".into(),
            })?;
        Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    fn new_similar_image_candidate_id() -> Result<String, EmeraldError> {
        let mut random = [0_u8; 24];
        rand::rngs::OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| EmeraldError::InternalError {
                msg: "similar image scan could not create opaque candidate IDs".into(),
            })?;
        Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    fn duplicate_rejected() -> EmeraldError {
        EmeraldError::PermissionDenied {
            msg: "duplicate operation rejected; scan again".into(),
        }
    }

    fn similar_image_rejected() -> EmeraldError {
        EmeraldError::PermissionDenied {
            msg: "similar image operation rejected; scan again".into(),
        }
    }

    fn find_duplicates_in_roots_controlled(
        &self,
        roots: Vec<(String, PathBuf)>,
        min_size_bytes: u64,
        cancel_token: &CancellationToken,
    ) -> Result<FfiDuplicateScanResult, EmeraldError> {
        self.find_duplicates_in_roots_controlled_with_post_scan_hook(
            roots,
            min_size_bytes,
            cancel_token,
            || {},
        )
    }

    /// A copy under a Library folder is a file an app uses (presets, simulator runtimes,
    /// containers); removing it can break the app. Purge's rule, which never offers anything
    /// there: `path.contains("/Library/")` (purge-app `LargeFileScanPolicy.swift:280`).
    fn in_app_managed_area(path: &Path) -> bool {
        path.to_string_lossy().contains("/Library/")
    }

    /// A copy inside a Git working tree belongs to a project: deleting it changes
    /// the project, so it is never offered just for being a duplicate.
    fn in_git_project(
        path: &Path,
        roots: &[(String, PathBuf)],
        checked: &mut HashMap<PathBuf, bool>,
    ) -> bool {
        let Some(root) = roots
            .iter()
            .map(|(_, root)| root)
            .find(|root| path.starts_with(root))
        else {
            return false;
        };
        let mut folder = path.parent();
        while let Some(current) = folder.filter(|current| current.starts_with(root)) {
            let has_git = *checked
                .entry(current.to_path_buf())
                .or_insert_with(|| std::fs::symlink_metadata(current.join(".git")).is_ok());
            if has_git {
                return true;
            }
            folder = current.parent();
        }
        false
    }

    fn find_duplicates_in_roots_controlled_with_post_scan_hook<F>(
        &self,
        roots: Vec<(String, PathBuf)>,
        min_size_bytes: u64,
        cancel_token: &CancellationToken,
        post_scan: F,
    ) -> Result<FfiDuplicateScanResult, EmeraldError>
    where
        F: FnOnce(),
    {
        let finder = DuplicateFinder::new().personal_files_excluding(self.path_exclusions()?);
        let scan_paths: Vec<_> = roots.iter().map(|(_, path)| path.clone()).collect();
        let cancelled = cancel_token.shared();
        let report = finder
            .find_duplicates_controlled(&scan_paths, min_size_bytes, cancelled.as_ref())
            .map_err(|_| EmeraldError::ScanFailed {
                msg: "duplicate scan cancelled".into(),
            })?;
        post_scan();

        let existing_roots: Vec<_> = scan_paths
            .into_iter()
            .filter(|path| path.is_dir())
            .collect();
        let scope = if report.groups.is_empty() {
            crate::cleaner::MutationScope::empty()
        } else {
            crate::cleaner::MutationScope::confined_to_any(existing_roots)
                .map_err(|_| Self::duplicate_rejected())?
        };
        let cleaner = Cleaner::new();
        let mut issued_ids = HashSet::new();
        let mut git_folders = HashMap::new();
        let mut not_checked_count = report.metrics.files_unreadable;
        let mut pending = Vec::with_capacity(report.groups.len());

        'groups: for group in report.groups {
            if group.candidates.len() < 2 || group.keeper_index >= group.candidates.len() {
                return Err(Self::duplicate_rejected());
            }
            let mut built = PendingDuplicateGroup::default();
            let mut ffi_candidates = Vec::with_capacity(group.candidates.len());
            let mut keeper_candidate_id = None;
            for (index, candidate) in group.candidates.iter().enumerate() {
                let candidate_id = loop {
                    let candidate_id = Self::new_duplicate_candidate_id()?;
                    if issued_ids.insert(candidate_id.clone()) {
                        break candidate_id;
                    }
                };
                let is_keeper = index == group.keeper_index;
                let app_managed = Self::in_app_managed_area(&candidate.path);
                let protected =
                    app_managed || Self::in_git_project(&candidate.path, &roots, &mut git_folders);
                let verified_digest = candidate
                    .verified_digest
                    .ok_or_else(Self::duplicate_rejected)?;
                let mutation_candidate =
                    crate::cleaner::MutationCandidate::new(candidate.path.clone(), group.file_size);
                // A file that changed since it was hashed leaves its whole group out (the
                // group's sizes would no longer hold); the rest of the scan is still shown.
                if is_keeper {
                    if cleaner
                        .revalidate_cleanup_candidate_matching_digest(
                            &mutation_candidate,
                            &candidate.identity,
                            verified_digest,
                            scope.clone(),
                        )
                        .is_err()
                    {
                        not_checked_count += group.candidates.len() as u64;
                        continue 'groups;
                    }
                    keeper_candidate_id = Some(candidate_id.clone());
                }
                if !protected {
                    let Ok(snapshot) =
                        crate::cleaner::MutationCandidateSnapshot::capture_with_digest(
                            mutation_candidate,
                            candidate.identity.clone(),
                            verified_digest,
                        )
                    else {
                        not_checked_count += group.candidates.len() as u64;
                        continue 'groups;
                    };
                    built.snapshots.push(snapshot);
                    built
                        .removable_paths
                        .push((candidate_id.clone(), candidate.path.clone()));
                }
                built.members.push((
                    candidate_id.clone(),
                    StoredDuplicateMember {
                        path: candidate.path.clone(),
                        identity: candidate.identity.clone(),
                        content_digest: verified_digest,
                        size: group.file_size,
                    },
                ));
                let display_name = candidate
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .filter(|name| !name.is_empty())
                    .unwrap_or("File")
                    .to_owned();
                let root = roots
                    .iter()
                    .find(|(_, root)| candidate.path.starts_with(root));
                let location_label = root
                    .map(|(label, _)| label.clone())
                    .unwrap_or_else(|| "User Files".into());
                let relative_location = root
                    .map(|(_, root)| Self::large_file_relative_location(root, &candidate.path))
                    .unwrap_or_default();
                ffi_candidates.push(FfiDuplicateCandidate {
                    candidate_id,
                    display_name,
                    location_label,
                    is_keeper,
                    protected,
                    relative_location,
                    app_managed,
                });
            }
            let keeper_candidate_id = keeper_candidate_id.ok_or_else(Self::duplicate_rejected)?;
            built.group = Some(FfiDuplicateGroup {
                candidates: ffi_candidates,
                file_count: group.candidates.len() as u64,
                file_size: group.file_size,
                logical_wasted_bytes: group.logical_wasted_bytes,
                reclaimable_capacity: group.reclaimable_capacity,
                keeper_candidate_id,
            });
            pending.push(built);
        }

        let capture = |groups: &[PendingDuplicateGroup]| {
            let snapshots: Vec<_> = groups
                .iter()
                .flat_map(|group| group.snapshots.iter().cloned())
                .collect();
            cleaner.capture_cleanup_preview_matching(
                &snapshots,
                &[crate::cleaner::MutationOperation::Trash],
                scope.clone(),
            )
        };
        // The batch is tried whole; only when a file changed in between is each group retried.
        let preview = match capture(&pending) {
            Ok(preview) => preview,
            Err(_) => {
                pending.retain(|group| {
                    let captured = capture(std::slice::from_ref(group)).is_ok();
                    if !captured {
                        not_checked_count += group.members.len() as u64;
                    }
                    captured
                });
                match capture(&pending) {
                    Ok(preview) => preview,
                    Err(_) => {
                        not_checked_count += pending
                            .iter()
                            .map(|group| group.members.len() as u64)
                            .sum::<u64>();
                        pending.clear();
                        capture(&pending).map_err(|_| Self::duplicate_rejected())?
                    }
                }
            }
        };
        let mut removable_paths = HashMap::new();
        let mut members = HashMap::new();
        let mut group_of = HashMap::new();
        let mut ffi_groups = Vec::with_capacity(pending.len());
        for built in pending {
            for (candidate_id, _) in &built.members {
                group_of.insert(candidate_id.clone(), ffi_groups.len());
            }
            removable_paths.extend(built.removable_paths);
            members.extend(built.members);
            ffi_groups.extend(built.group);
        }
        *self
            .duplicate_preview
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(StoredDuplicatePreview {
            captured_at: Instant::now(),
            root_identity: None,
            preview,
            removable_paths,
            members,
            groups: ffi_groups.clone(),
            group_of,
            scope,
        });

        let total_logical_wasted_space = ffi_groups
            .iter()
            .map(|group| group.logical_wasted_bytes)
            .fold(0_u64, u64::saturating_add);
        let total_reclaimable_capacity = ffi_groups
            .iter()
            .map(|group| group.reclaimable_capacity)
            .collect::<Option<Vec<_>>>()
            .map(|capacities| capacities.into_iter().fold(0_u64, u64::saturating_add));
        let metrics = FfiDuplicateScanMetrics {
            elapsed_ms: report.metrics.elapsed_ms,
            files_seen: report.metrics.files_seen,
            cheap_fingerprints: report.metrics.cheap_fingerprints,
            full_hashes: report.metrics.full_hashes,
            cancellation_checks: report.metrics.cancellation_checks,
            rss_start_bytes: report.metrics.rss_start_bytes,
            rss_end_bytes: report.metrics.rss_end_bytes,
            max_observed_open_fds: report.metrics.max_observed_open_fds,
        };
        Ok(FfiDuplicateScanResult {
            total_groups: ffi_groups.len() as u64,
            total_wasted_space: total_logical_wasted_space,
            total_logical_wasted_space,
            total_reclaimable_capacity,
            scan_duration_ms: metrics.elapsed_ms,
            metrics,
            groups: ffi_groups,
            not_checked_count,
        })
    }

    #[cfg(all(test, not(feature = "app-store")))]
    fn prepare_duplicate_cleanup_plan(
        &self,
        candidate_ids: Vec<String>,
        options: &FfiCleanupOptions,
    ) -> Result<(Cleaner, crate::cleaner::CleanupPlan), EmeraldError> {
        self.prepare_duplicate_cleanup_plan_matching_root(candidate_ids, options, None)
    }

    fn prepare_duplicate_cleanup_plan_for_root(
        &self,
        candidate_ids: Vec<String>,
        options: &FfiCleanupOptions,
        root_identity: &FileIdentity,
    ) -> Result<(Cleaner, crate::cleaner::CleanupPlan), EmeraldError> {
        self.prepare_duplicate_cleanup_plan_matching_root(
            candidate_ids,
            options,
            Some(root_identity),
        )
    }

    fn prepare_duplicate_cleanup_plan_matching_root(
        &self,
        candidate_ids: Vec<String>,
        options: &FfiCleanupOptions,
        expected_root_identity: Option<&FileIdentity>,
    ) -> Result<(Cleaner, crate::cleaner::CleanupPlan), EmeraldError> {
        let stored = self
            .duplicate_preview
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .ok_or_else(Self::duplicate_rejected)?;
        if stored.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
            || candidate_ids.is_empty()
            || expected_root_identity
                .is_some_and(|identity| stored.root_identity.as_ref() != Some(identity))
        {
            return Err(Self::duplicate_rejected());
        }
        let opts = Self::core_cleanup_options(options, FfiFeature::DuplicatesClean)
            .map_err(|_| Self::duplicate_rejected())?;
        let mut seen = HashSet::new();
        let mut selected_paths = Vec::with_capacity(candidate_ids.len());
        let mut touched_groups = HashSet::new();
        for candidate_id in candidate_ids {
            if !seen.insert(candidate_id.clone()) {
                return Err(Self::duplicate_rejected());
            }
            let group = *stored
                .group_of
                .get(&candidate_id)
                .ok_or_else(Self::duplicate_rejected)?;
            if stored.groups[group].keeper_candidate_id == candidate_id {
                return Err(Self::duplicate_rejected());
            }
            let path = stored
                .removable_paths
                .get(&candidate_id)
                .ok_or_else(Self::duplicate_rejected)?;
            // Fail closed here too, whatever the scan recorded: nothing under a Library folder.
            if Self::in_app_managed_area(path) {
                return Err(Self::duplicate_rejected());
            }
            selected_paths.push(path.clone());
            touched_groups.insert(group);
        }
        let cleaner = Cleaner::new();
        // Never trash a copy unless its group's keeper is still the scanned file.
        for group in touched_groups {
            let keeper = stored
                .members
                .get(&stored.groups[group].keeper_candidate_id)
                .ok_or_else(Self::duplicate_rejected)?;
            Self::revalidate_duplicate_member(&cleaner, keeper, &stored.scope)?;
        }
        let plan = cleaner
            .prepare_cleanup_from_preview(&stored.preview, &selected_paths, &opts)
            .map_err(|_| Self::duplicate_rejected())?;
        Ok((cleaner, plan))
    }

    fn revalidate_duplicate_member(
        cleaner: &Cleaner,
        member: &StoredDuplicateMember,
        scope: &crate::cleaner::MutationScope,
    ) -> Result<(), EmeraldError> {
        cleaner
            .revalidate_cleanup_candidate_matching_digest(
                &crate::cleaner::MutationCandidate::new(member.path.clone(), member.size),
                &member.identity,
                member.content_digest,
                scope.clone(),
            )
            .map_err(|_| Self::duplicate_rejected())
    }

    fn is_photos_library_path(path: &Path) -> bool {
        fn has_library_component(path: &Path) -> bool {
            path.components().any(|component| {
                component
                    .as_os_str()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".photoslibrary")
            })
        }

        has_library_component(path)
            || std::fs::canonicalize(path)
                .map(|resolved| has_library_component(&resolved))
                .unwrap_or(false)
    }

    fn install_system_junk_cleanup_preview(
        &self,
        junk_files: &mut [FfiFileInfo],
    ) -> Result<(), EmeraldError> {
        let files: Vec<crate::models::FileInfo> = junk_files
            .iter()
            .map(|file| {
                Self::preview_file(PathBuf::from(&file.path), file.size, file.is_safe_to_delete)
            })
            .collect();
        let roots = Self::cleanup_allowed_roots(FfiFeature::SystemJunkClean)?;
        let allowed_refs: Vec<&std::path::Path> = roots.iter().map(PathBuf::as_path).collect();
        for file in files.iter().filter(|file| file.is_safe_to_delete) {
            if !crate::utils::is_path_under(&file.path, &allowed_refs) {
                return Err(EmeraldError::PermissionDenied {
                    msg: format!(
                        "scanner returned a path outside the cleanup scope: {}",
                        file.path.display()
                    ),
                });
            }
        }
        let scope = if files.is_empty() {
            crate::cleaner::MutationScope::empty()
        } else {
            crate::cleaner::MutationScope::confined_to_any(
                roots.into_iter().filter(|root| root.is_dir()),
            )
            .map_err(EmeraldError::from)?
        };
        let mut candidates: Vec<(usize, crate::models::FileInfo)> = files
            .into_iter()
            .enumerate()
            .filter(|(_, file)| file.is_safe_to_delete)
            .collect();
        let attempts = candidates.len() + 1;
        let allowed_operations = Self::allowed_mutation_operations(FfiFeature::SystemJunkClean)?;

        for _ in 0..attempts {
            let preview_files: Vec<crate::models::FileInfo> =
                candidates.iter().map(|(_, file)| file.clone()).collect();
            match Cleaner::new().capture_cleanup_preview(
                &preview_files,
                &allowed_operations,
                scope.clone(),
            ) {
                Ok(preview) => {
                    self.cleanup_previews
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .insert(
                            FfiFeature::SystemJunkClean,
                            StoredCleanupPreview {
                                captured_at: Instant::now(),
                                preview,
                            },
                        );
                    return Ok(());
                }
                Err(CleanError::IdentityMismatch { path, .. }) => {
                    let path = PathBuf::from(path);
                    let Some(position) = candidates
                        .iter()
                        .position(|(_, candidate)| candidate.path == path)
                    else {
                        return Err(EmeraldError::PermissionDenied {
                            msg: format!(
                                "preview identity mismatch did not match a System Junk candidate: {}",
                                path.display()
                            ),
                        });
                    };
                    let (result_index, _) = candidates.remove(position);
                    junk_files[result_index].is_safe_to_delete = false;
                }
                Err(error) => return Err(EmeraldError::from(error)),
            }
        }

        Err(EmeraldError::InternalError {
            msg: "System Junk preview retry bound exhausted".into(),
        })
    }

    fn prepare_ffi_cleanup_plan(
        &self,
        file_paths: Vec<String>,
        options: &FfiCleanupOptions,
        feature: FfiFeature,
    ) -> Result<(Cleaner, crate::cleaner::CleanupPlan), EmeraldError> {
        Self::require_legacy_cleanup_authority(feature)?;
        // App Store callers must consume a typed selected-root review through
        // its dedicated endpoint. A legacy raw-path preview is not authority.
        if cfg!(feature = "app-store") {
            return Err(EmeraldError::PermissionDenied {
                msg: "App Store cleanup requires a fresh selected-root review".into(),
            });
        }
        if feature == FfiFeature::DuplicatesClean {
            return Err(EmeraldError::PermissionDenied {
                msg: "Duplicates requires opaque candidate selection".into(),
            });
        }
        if !Self::cleanup_preview_required(feature) {
            return Err(EmeraldError::PermissionDenied {
                msg: format!(
                    "{feature:?} does not accept raw-path cleanup; use its typed authority"
                ),
            });
        }

        let stored = self
            .cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&feature)
            .ok_or_else(|| EmeraldError::PermissionDenied {
                msg: format!("{feature:?} cleanup requires a fresh scanner preview"),
            })?;
        self.prepare_ffi_cleanup_plan_from_stored(file_paths, options, feature, &stored)
    }

    fn prepare_ffi_cleanup_plan_from_stored(
        &self,
        file_paths: Vec<String>,
        options: &FfiCleanupOptions,
        feature: FfiFeature,
        stored: &StoredCleanupPreview,
    ) -> Result<(Cleaner, crate::cleaner::CleanupPlan), EmeraldError> {
        // Screenshots reach this helper only through selected Storage's consumed
        // opaque preview. The raw-path entry point retains its legacy gate.
        if feature != FfiFeature::ScreenshotsClean {
            Self::require_legacy_cleanup_authority(feature)?;
        }
        if stored.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL {
            return Err(EmeraldError::PermissionDenied {
                msg: format!("{feature:?} cleanup preview expired; scan again"),
            });
        }

        let opts = Self::core_cleanup_options(options, feature)?;
        let policy = crate::cleaner::deletion_policy(feature.cleanup_feature());
        if policy.requires_explicit_selection && file_paths.is_empty() {
            return Err(EmeraldError::PermissionDenied {
                msg: format!("{feature:?} cleanup requires an explicit non-empty selection"),
            });
        }
        let selected_paths: Vec<PathBuf> = file_paths.into_iter().map(PathBuf::from).collect();
        let cleaner = Cleaner::new();
        let plan = cleaner
            .prepare_cleanup_from_preview(&stored.preview, &selected_paths, &opts)
            .map_err(EmeraldError::from)?;
        Ok((cleaner, plan))
    }

    /// These home/raw-path workflows have no selected-root authority in the
    /// App Store edition yet. A confirmation UI or scanner-produced path is
    /// not a substitute for the user's scoped grant.
    fn require_legacy_cleanup_authority(feature: FfiFeature) -> Result<(), EmeraldError> {
        if cfg!(feature = "app-store")
            && matches!(
                feature,
                FfiFeature::DevJunkClean
                    | FfiFeature::MailAttachmentsClean
                    | FfiFeature::EmptyTrash
                    | FfiFeature::CleanBrokenPreferences
                    | FfiFeature::ScreenshotsClean
                    | FfiFeature::InstallersClean
                    | FfiFeature::BrowserPrivacyClean
                    | FfiFeature::PrivacyTracesClean
                    | FfiFeature::ExtensionRemove
                    | FfiFeature::CloudEvict
                    | FfiFeature::IosBackupsClean
            )
        {
            return Err(EmeraldError::PermissionDenied {
                msg: "This cleanup is not available in this App Store build. A selected-folder review is required; no files were changed.".into(),
            });
        }
        Ok(())
    }

    /// Legacy home discovery cannot borrow authority from an unrelated grant.
    fn require_legacy_scan_authority() -> Result<(), EmeraldError> {
        if cfg!(feature = "app-store") {
            return Err(EmeraldError::PermissionDenied {
                msg: "This scan requires an explicit selected-folder review".into(),
            });
        }
        Ok(())
    }

    fn ffi_dev_junk_result(
        result: &crate::models::CleanupResult,
    ) -> Result<FfiDevJunkCleanResult, EmeraldError> {
        if !result.errors.is_empty()
            || (!result.is_dry_run && result.files_deleted != result.planned_files)
        {
            return Err(EmeraldError::CleanupFailed {
                msg: format!(
                    "Dev Junk cleanup incomplete: {} of {} locations completed ({} logical bytes). Scan again before retrying. {}",
                    result.files_deleted, result.planned_files, result.bytes_freed,
                    result.errors.join("; ")
                ),
            });
        }
        Ok(FfiDevJunkCleanResult {
            bytes_freed: result.bytes_freed,
            locations_cleaned: u32::try_from(result.files_deleted).map_err(|_| {
                EmeraldError::InternalError {
                    msg: "Dev Junk completed-location count is out of range".into(),
                }
            })?,
        })
    }

    fn core_cleanup_options(
        options: &FfiCleanupOptions,
        feature: FfiFeature,
    ) -> Result<CleanupOptions, EmeraldError> {
        if options.force {
            return Err(EmeraldError::PermissionDenied {
                msg: "force cleanup is not available through release FFI".into(),
            });
        }
        let options = CleanupOptions {
            use_trash: options.use_trash,
            secure_delete: options.secure_delete,
            force: false,
            dry_run: options.dry_run,
        };
        let requested_mode =
            options
                .requested_mode()
                .map_err(|error| EmeraldError::PermissionDenied {
                    msg: error.to_string(),
                })?;
        let policy = crate::cleaner::deletion_policy(feature.cleanup_feature());
        if !policy.allowed_modes.contains(&requested_mode) {
            return Err(EmeraldError::PermissionDenied {
                msg: format!("{requested_mode:?} is not allowed for {feature:?}"),
            });
        }
        Ok(options)
    }

    fn ffi_cleanup_result(
        result: crate::models::CleanupResult,
        operation: crate::cleaner::MutationOperation,
        dry_run: bool,
    ) -> FfiCleanupResult {
        debug_assert_eq!(operation.deletion_mode(), result.mode);
        let available_capacity_measured = result.available_capacity_delta.is_some();

        FfiCleanupResult {
            files_deleted: result.files_deleted,
            planned_files: result.planned_files,
            is_dry_run: dry_run,
            bytes_freed: result.bytes_freed,
            logical_bytes_removed: result.logical_bytes_removed,
            available_capacity_delta: result.available_capacity_delta.unwrap_or(0),
            available_capacity_measured,
            bytes_ready_to_reclaim: result.bytes_ready_to_reclaim,
            mode: result.mode.into(),
            errors: result.errors,
            duration_secs: result.duration.as_secs_f64(),
        }
    }

    #[cfg(not(feature = "app-store"))]
    fn ffi_performance_result(
        task: FfiPerformanceTask,
        result: crate::speed::OptimizationResult,
    ) -> FfiPerformanceResult {
        FfiPerformanceResult {
            task,
            task_name: result.task.name().to_string(),
            status: result.status.into(),
            measurement: result.measurement.into(),
            message: result.message,
            before_bytes: result.before,
            after_bytes: result.after,
            freed_bytes: result.freed,
            steps: result
                .performance_steps
                .into_iter()
                .map(Into::into)
                .collect(),
        }
    }

    fn storage_issue_for_selected_root_error(error: SelectedRootError) -> FfiScanIssueReason {
        match error {
            SelectedRootError::CapacityExceeded | SelectedRootError::IdCollision => {
                FfiScanIssueReason::EntryBudgetExceeded
            }
            SelectedRootError::InvalidRoot
            | SelectedRootError::MissingAuthority
            | SelectedRootError::Expired
            | SelectedRootError::IdentityChanged
            | SelectedRootError::EntropyUnavailable => FfiScanIssueReason::IdentityChanged,
            SelectedRootError::PermissionDenied => FfiScanIssueReason::PermissionDenied,
            SelectedRootError::InputUnavailable => FfiScanIssueReason::InputUnavailable,
        }
    }

    fn storage_category_to_ffi(
        category: crate::scanner::storage_category::StorageCategory,
    ) -> FfiStorageCategory {
        match category {
            crate::scanner::storage_category::StorageCategory::Applications => {
                FfiStorageCategory::Applications
            }
            crate::scanner::storage_category::StorageCategory::Photos => FfiStorageCategory::Photos,
            crate::scanner::storage_category::StorageCategory::Audio => FfiStorageCategory::Audio,
            crate::scanner::storage_category::StorageCategory::Video => FfiStorageCategory::Video,
            crate::scanner::storage_category::StorageCategory::Documents => {
                FfiStorageCategory::Documents
            }
            crate::scanner::storage_category::StorageCategory::Archives => {
                FfiStorageCategory::Archives
            }
            crate::scanner::storage_category::StorageCategory::Developer => {
                FfiStorageCategory::Developer
            }
            crate::scanner::storage_category::StorageCategory::Caches => FfiStorageCategory::Caches,
            crate::scanner::storage_category::StorageCategory::AppData => {
                FfiStorageCategory::AppData
            }
            crate::scanner::storage_category::StorageCategory::Other => FfiStorageCategory::Other,
        }
    }

    fn storage_kind_to_ffi(kind: SelectedNodeKind) -> FfiStorageEntryKind {
        match kind {
            SelectedNodeKind::File => FfiStorageEntryKind::File,
            SelectedNodeKind::Directory => FfiStorageEntryKind::Folder,
        }
    }

    fn storage_usage_kind_to_ffi(
        kind: crate::scanner::disk_analyzer::StorageEntryKind,
    ) -> FfiStorageEntryKind {
        match kind {
            crate::scanner::disk_analyzer::StorageEntryKind::File => FfiStorageEntryKind::File,
            crate::scanner::disk_analyzer::StorageEntryKind::Folder => FfiStorageEntryKind::Folder,
        }
    }

    fn safe_storage_item_label(path: &Path) -> String {
        let label = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Selected Item")
            .chars()
            .take(Self::MAX_STORAGE_SAFE_LABEL_CHARS)
            .collect::<String>();
        if label.trim().is_empty() {
            "Selected Item".into()
        } else {
            label
        }
    }

    fn unactionable_storage_entry(
        usage: &crate::scanner::disk_analyzer::DiskUsage,
        location_label: &str,
    ) -> Result<FfiDiskUsageEntry, EmeraldError> {
        Ok(FfiDiskUsageEntry {
            node_id: Self::new_storage_candidate_id()?,
            display_name: Self::safe_storage_item_label(&usage.path),
            location_label: location_label.to_owned(),
            size: usage.size,
            file_count: usage.file_count,
            folder_count: usage.folder_count,
            depth: 1,
            kind: Self::storage_usage_kind_to_ffi(usage.kind),
            category: Self::storage_category_to_ffi(usage.category),
            removable: false,
            shared_content: Self::storage_shared_content(usage),
        })
    }

    fn storage_shared_content(
        usage: &crate::scanner::disk_analyzer::DiskUsage,
    ) -> Option<super::types::FfiStorageSharedContent> {
        (usage.hard_link_count > 0).then_some(super::types::FfiStorageSharedContent {
            content_size: usage.content_size,
            hard_link_count: usage.hard_link_count,
        })
    }

    fn publicize_selected_disk_usage(
        &self,
        authority_id: &str,
        usage: &crate::scanner::disk_analyzer::DiskUsage,
        out: &mut Vec<FfiDiskUsageEntry>,
        candidates: &mut HashMap<String, StoredSpaceLensCandidate>,
        issue_reasons: &mut Vec<FfiScanIssueReason>,
    ) -> Result<(), EmeraldError> {
        let expected_kind = match usage.kind {
            crate::scanner::disk_analyzer::StorageEntryKind::File => SelectedNodeKind::File,
            crate::scanner::disk_analyzer::StorageEntryKind::Folder => SelectedNodeKind::Directory,
        };
        let Some(expected_identity) = usage.identity.as_ref() else {
            if !issue_reasons.contains(&FfiScanIssueReason::IdentityChanged) {
                issue_reasons.push(FfiScanIssueReason::IdentityChanged);
            }
            out.push(Self::unactionable_storage_entry(usage, "Selected Folder")?);
            return Ok(());
        };
        let registration = self
            .selected_roots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .register_node_matching(authority_id, &usage.path, expected_identity, expected_kind);
        match registration {
            Ok(node) => {
                let lease = self
                    .selected_roots
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .resolve_item(authority_id, &node.node_id);
                let Ok(lease) = lease else {
                    if !issue_reasons.contains(&FfiScanIssueReason::IdentityChanged) {
                        issue_reasons.push(FfiScanIssueReason::IdentityChanged);
                    }
                    out.push(Self::unactionable_storage_entry(
                        usage,
                        &node.location_label,
                    )?);
                    return Ok(());
                };
                if lease.kind() != expected_kind
                    || usage.identity.as_ref() != Some(lease.identity())
                {
                    if !issue_reasons.contains(&FfiScanIssueReason::IdentityChanged) {
                        issue_reasons.push(FfiScanIssueReason::IdentityChanged);
                    }
                    out.push(Self::unactionable_storage_entry(
                        usage,
                        &node.location_label,
                    )?);
                    return Ok(());
                }
                let node_id = node.node_id;
                candidates.insert(
                    node_id.clone(),
                    StoredSpaceLensCandidate {
                        path: lease.path().to_path_buf(),
                        identity: lease.identity().clone(),
                        safe_label: node.safe_label.clone(),
                        bytes: usage.content_size,
                        kind: lease.kind(),
                        removable: true,
                    },
                );
                out.push(FfiDiskUsageEntry {
                    node_id,
                    display_name: node.safe_label,
                    location_label: node.location_label,
                    size: usage.size,
                    file_count: usage.file_count,
                    folder_count: usage.folder_count,
                    depth: 1,
                    kind: Self::storage_kind_to_ffi(lease.kind()),
                    category: Self::storage_category_to_ffi(usage.category),
                    removable: true,
                    shared_content: Self::storage_shared_content(usage),
                });
            }
            Err(error) => {
                let issue = Self::storage_issue_for_selected_root_error(error);
                if !issue_reasons.contains(&issue) {
                    issue_reasons.push(issue);
                }
                let location_label = self
                    .selected_roots
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .resolve(authority_id)
                    .map(|root| root.safe_label().to_owned())
                    .unwrap_or_else(|_| "Selected Folder".into());
                out.push(Self::unactionable_storage_entry(usage, &location_label)?);
            }
        }
        Ok(())
    }

    /// Cleanup authority for a Space Lens result. One folder whose authority cannot be captured
    /// (not readable all the way down, as TCC-protected folders and other apps' containers in a
    /// real ~/Library are, or changed meanwhile) loses only its own removability; it used to fail
    /// the whole scan, which the screen showed as a silent return to its start.
    fn capture_space_lens_preview(
        &self,
        candidates: &mut HashMap<String, StoredSpaceLensCandidate>,
        entries: &mut [FfiDiskUsageEntry],
        issue_reasons: &mut Vec<FfiScanIssueReason>,
        scope_root: &std::path::Path,
    ) -> Result<StoredCleanupPreview, EmeraldError> {
        let capture = |files: Vec<crate::models::FileInfo>| {
            self.capture_cleanup_preview_with_roots(
                FfiFeature::SpaceLensDelete,
                files,
                vec![scope_root.to_path_buf()],
            )
        };
        let removable_files = |candidates: &HashMap<String, StoredSpaceLensCandidate>| {
            candidates
                .values()
                .filter(|candidate| candidate.removable)
                .map(|candidate| Self::preview_file(candidate.path.clone(), candidate.bytes, true))
                .collect::<Vec<_>>()
        };
        if let Ok(preview) = capture(removable_files(candidates)) {
            return Ok(preview);
        }
        let mut drop_removability = |node_id: &str, reason: FfiScanIssueReason| {
            if let Some(entry) = entries.iter_mut().find(|entry| entry.node_id == node_id) {
                entry.removable = false;
            }
            if !issue_reasons.contains(&reason) {
                issue_reasons.push(reason);
            }
        };
        for (node_id, candidate) in candidates.iter_mut() {
            let file = Self::preview_file(candidate.path.clone(), candidate.bytes, true);
            if let Err(error) = capture(vec![file]) {
                candidate.removable = false;
                drop_removability(
                    node_id,
                    match error {
                        EmeraldError::PermissionDenied { .. } => {
                            FfiScanIssueReason::PermissionDenied
                        }
                        _ => FfiScanIssueReason::IdentityChanged,
                    },
                );
            }
        }
        match capture(removable_files(candidates)) {
            Ok(preview) => Ok(preview),
            // Changed again between the two captures: nothing in this result is removable.
            Err(_) => {
                for (node_id, candidate) in candidates.iter_mut() {
                    candidate.removable = false;
                    drop_removability(node_id, FfiScanIssueReason::IdentityChanged);
                }
                capture(Vec::new())
            }
        }
    }

    fn new_storage_candidate_id() -> Result<String, EmeraldError> {
        let mut random = [0_u8; 24];
        rand::rngs::OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| EmeraldError::InternalError {
                msg: "Storage scan could not create opaque candidate IDs".into(),
            })?;
        Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    fn is_storage_opaque_id(candidate: &str) -> bool {
        candidate.len() == 48 && candidate.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    fn install_space_lens_review(
        &self,
        root_identity: FileIdentity,
        candidates: HashMap<String, StoredSpaceLensCandidate>,
        cleanup_preview: StoredCleanupPreview,
        exclusion_generation: [u8; 32],
    ) -> Result<String, EmeraldError> {
        debug_assert!(!candidates.is_empty());
        let now = Instant::now();
        let mut reviews = self
            .space_lens_reviews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::retain_live_space_lens_reviews(&mut reviews, now, Some(exclusion_generation));
        if reviews.len() >= Self::MAX_SPACE_LENS_REVIEWS {
            if let Some(oldest) = reviews
                .iter()
                .min_by_key(|(_, review)| review.captured_at)
                .map(|(review_id, _)| review_id.clone())
            {
                reviews.remove(&oldest);
            }
        }
        let mut review_id = None;
        for _ in 0..8 {
            let candidate_id = Self::new_storage_candidate_id()?;
            if !reviews.contains_key(&candidate_id) {
                review_id = Some(candidate_id);
                break;
            }
        }
        let review_id = review_id.ok_or_else(|| EmeraldError::InternalError {
            msg: "Storage scan could not create an opaque review".into(),
        })?;
        reviews.insert(
            review_id.clone(),
            StoredSpaceLensReview {
                captured_at: now,
                root_identity,
                candidates,
                cleanup_preview,
                exclusion_generation,
            },
        );
        Ok(review_id)
    }

    fn retain_live_space_lens_reviews(
        reviews: &mut HashMap<String, StoredSpaceLensReview>,
        now: Instant,
        exclusion_generation: Option<[u8; 32]>,
    ) {
        reviews.retain(|_, review| {
            now.checked_duration_since(review.captured_at)
                .is_none_or(|elapsed| elapsed <= Self::SPACE_LENS_REVIEW_TTL)
                && exclusion_generation
                    .is_none_or(|generation| review.exclusion_generation == generation)
        });
    }

    fn space_lens_review_candidate(
        &self,
        review_id: &str,
        node_id: &str,
        root_identity: &FileIdentity,
    ) -> Option<StoredSpaceLensCandidate> {
        let now = Instant::now();
        let mut reviews = self
            .space_lens_reviews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::retain_live_space_lens_reviews(&mut reviews, now, None);
        let review = reviews.get(review_id)?;
        if !review.root_identity.matches_scope_root(root_identity) {
            return None;
        }
        review.candidates.get(node_id).cloned()
    }

    fn storage_item_action_review_and_exclusion_are_current(
        &self,
        review_id: &str,
        node_id: &str,
        root_identity: &FileIdentity,
        candidate: &StoredSpaceLensCandidate,
        exclusion_generation: [u8; 32],
        relative_digest: [u8; 32],
    ) -> Result<StorageItemActionFinalValidation, ()> {
        let now = Instant::now();
        let mut reviews = self
            .space_lens_reviews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::retain_live_space_lens_reviews(&mut reviews, now, None);
        let Some(review) = reviews.get(review_id) else {
            return Ok(StorageItemActionFinalValidation::ReviewChanged);
        };
        let Some(current_candidate) = review.candidates.get(node_id) else {
            return Ok(StorageItemActionFinalValidation::ReviewChanged);
        };
        if !review.root_identity.matches_scope_root(root_identity)
            || current_candidate != candidate
            || review.exclusion_generation != exclusion_generation
        {
            return Ok(if review.exclusion_generation != exclusion_generation {
                StorageItemActionFinalValidation::ExclusionChanged
            } else {
                StorageItemActionFinalValidation::ReviewChanged
            });
        }
        drop(reviews);

        let mut exclusions = self
            .storage_exclusions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let current = exclusions
            .locked_snapshot_for_root(&root_fingerprint(root_identity))
            .map_err(|_| ())?;
        if current.snapshot.generation != exclusion_generation
            || current.snapshot.relative_digests.contains(&relative_digest)
        {
            return Ok(StorageItemActionFinalValidation::ExclusionChanged);
        }
        Ok(StorageItemActionFinalValidation::Current)
    }

    fn storage_item_action_result(
        terminal: FfiStorageItemActionTerminal,
        reason: FfiStorageItemActionReason,
    ) -> FfiStorageItemActionResult {
        FfiStorageItemActionResult { terminal, reason }
    }

    fn storage_item_action_rejected(
        reason: FfiStorageItemActionReason,
    ) -> FfiStorageItemActionResult {
        Self::storage_item_action_result(FfiStorageItemActionTerminal::Rejected, reason)
    }

    fn storage_item_action_root_rejection(error: SelectedRootError) -> FfiStorageItemActionResult {
        let reason = match error {
            SelectedRootError::MissingAuthority => FfiStorageItemActionReason::MissingAuthority,
            SelectedRootError::InvalidRoot | SelectedRootError::IdentityChanged => {
                FfiStorageItemActionReason::IdentityChanged
            }
            SelectedRootError::PermissionDenied => FfiStorageItemActionReason::InputUnavailable,
            SelectedRootError::InputUnavailable => FfiStorageItemActionReason::InputUnavailable,
            SelectedRootError::Expired
            | SelectedRootError::CapacityExceeded
            | SelectedRootError::IdCollision
            | SelectedRootError::EntropyUnavailable => FfiStorageItemActionReason::InputUnavailable,
        };
        Self::storage_item_action_rejected(reason)
    }

    fn selected_download_category(
        category: crate::scanner::downloads::DownloadCategory,
    ) -> FfiDownloadReviewCategory {
        match category {
            crate::scanner::downloads::DownloadCategory::Installer => {
                FfiDownloadReviewCategory::Installer
            }
            crate::scanner::downloads::DownloadCategory::ArchiveRemnant => {
                FfiDownloadReviewCategory::ArchiveRemnant
            }
            crate::scanner::downloads::DownloadCategory::Incomplete => {
                FfiDownloadReviewCategory::Incomplete
            }
            crate::scanner::downloads::DownloadCategory::DuplicateDownload => {
                FfiDownloadReviewCategory::DuplicateDownload
            }
            crate::scanner::downloads::DownloadCategory::OldDownload => {
                FfiDownloadReviewCategory::OldDownload
            }
            crate::scanner::downloads::DownloadCategory::Screenshot => {
                FfiDownloadReviewCategory::Screenshot
            }
        }
    }

    fn selected_download_progress_info(
        progress: SelectedDownloadsProgress,
        max_entries: u64,
    ) -> FfiProgressInfo {
        let (message, percentage) = match progress.phase {
            SelectedDownloadsProgressPhase::Enumerating => (
                "Reviewing selected folder",
                (progress.reviewed_entries as f64 / max_entries.max(1) as f64 * 50.0).min(49.0),
            ),
            SelectedDownloadsProgressPhase::Classifying => {
                let classified_fraction = if progress.reviewed_entries == 0 {
                    1.0
                } else {
                    progress.classified_entries as f64 / progress.reviewed_entries as f64
                };
                (
                    "Classifying selected items",
                    (50.0 + classified_fraction * 49.0).min(99.0),
                )
            }
        };
        FfiProgressInfo {
            current: progress.reviewed_entries,
            total: max_entries,
            message: message.into(),
            percentage,
        }
    }

    fn redact_selected_downloads_cleanup(
        result: Result<FfiCleanupResult, EmeraldError>,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        match result {
            Ok(mut result) => {
                for error in &mut result.errors {
                    *error = "A selected item could not be moved to Trash".into();
                }
                Ok(result)
            }
            Err(_) => Err(EmeraldError::PermissionDenied {
                msg: "Selected Downloads cleanup could not be completed; scan again".into(),
            }),
        }
    }

    fn redact_selected_system_junk_cleanup(
        result: Result<FfiCleanupResult, EmeraldError>,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        match result {
            Ok(mut result) => {
                for error in &mut result.errors {
                    *error = "A selected cache or log item could not be deleted".into();
                }
                Ok(result)
            }
            Err(_) => Err(EmeraldError::PermissionDenied {
                msg: "Selected System Junk cleanup could not be completed; scan again".into(),
            }),
        }
    }

    fn redact_system_junk_cleanup_execution<T>(
        result: Result<T, EmeraldError>,
    ) -> Result<T, EmeraldError> {
        match result {
            Ok(result) => Ok(result),
            Err(EmeraldError::IdentityChanged { .. }) => Err(EmeraldError::IdentityChanged {
                msg: "Selected folder changed; select it again".into(),
            }),
            Err(EmeraldError::InputUnavailable { .. }) => Err(EmeraldError::InputUnavailable {
                msg: "Selected folder is unavailable".into(),
            }),
            Err(_) => Err(EmeraldError::PermissionDenied {
                msg: "Selected System Junk cleanup could not be completed; scan again".into(),
            }),
        }
    }

    /// The paths of each candidate, in request order (a folder item stands for its contents).
    fn consume_selected_storage_selection(
        &self,
        authority_id: &str,
        candidate_ids: Vec<String>,
        feature: FfiFeature,
    ) -> Result<(SelectedRootLease, Vec<Vec<String>>, StoredCleanupPreview), EmeraldError> {
        let current_root = self.resolve_selected_root(authority_id)?;
        let stored = self
            .storage_cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&feature)
            .ok_or_else(|| EmeraldError::PermissionDenied {
                msg: "Storage cleanup requires a fresh opaque preview".into(),
            })?;
        if stored.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
            || stored.root_identity != *current_root.identity()
            || candidate_ids.is_empty()
        {
            return Err(EmeraldError::PermissionDenied {
                msg: "Storage cleanup preview is invalid, expired, or from another folder".into(),
            });
        }
        let mut seen = HashSet::new();
        let mut paths = Vec::with_capacity(candidate_ids.len());
        for candidate_id in candidate_ids {
            if !seen.insert(candidate_id.clone()) {
                return Err(EmeraldError::PermissionDenied {
                    msg: "Storage cleanup candidate IDs must be unique".into(),
                });
            }
            if let Some(members) = stored.contents.get(&candidate_id) {
                paths.push(
                    members
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect(),
                );
                continue;
            }
            let path = stored.candidates.get(&candidate_id).ok_or_else(|| {
                EmeraldError::PermissionDenied {
                    msg: "Storage cleanup candidate is unknown or already consumed".into(),
                }
            })?;
            paths.push(vec![path.display().to_string()]);
        }
        let cleanup_preview = self
            .cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&feature)
            .ok_or_else(|| EmeraldError::PermissionDenied {
                msg: format!("{feature:?} cleanup requires a fresh scanner preview"),
            })?;
        Ok((current_root, paths, cleanup_preview))
    }

    fn ffi_system_junk_cleanup_result(
        outcome: MutationExecutionOutcome,
    ) -> FfiSystemJunkCleanupResult {
        let terminal = match &outcome.terminal {
            MutationExecutionTerminal::Completed => FfiSystemJunkCleanupTerminal::Completed,
            MutationExecutionTerminal::Cancelled { .. } => FfiSystemJunkCleanupTerminal::Cancelled,
            MutationExecutionTerminal::OrdinaryFailure => FfiSystemJunkCleanupTerminal::Partial,
            MutationExecutionTerminal::Critical(CleanError::RecoveryRequired) => {
                FfiSystemJunkCleanupTerminal::RecoveryRequired
            }
            MutationExecutionTerminal::Critical(_) => FfiSystemJunkCleanupTerminal::Partial,
        };
        let completed_files = outcome
            .target_terminals
            .iter()
            .filter(|target| target.is_completed())
            .count() as u64;
        let not_attempted_files = outcome
            .target_terminals
            .iter()
            .filter(|target| target.is_not_attempted())
            .count() as u64;
        let failed_files = outcome
            .target_terminals
            .iter()
            .filter(|target| {
                matches!(
                    target,
                    MutationTargetTerminal::OrdinaryFailure
                        | MutationTargetTerminal::IdentityChanged
                )
            })
            .count() as u64;
        debug_assert_eq!(completed_files, outcome.result.files_deleted);
        debug_assert_eq!(
            completed_files + failed_files + not_attempted_files,
            outcome.result.planned_files
        );

        let failure_reason =
            if matches!(outcome.terminal, MutationExecutionTerminal::OrdinaryFailure)
                && outcome.retained_recovery_path.is_none()
                && failed_files > 0
            {
                outcome.failure_reason.map(|reason| match reason {
                    MutationFailureReason::InsufficientSpace => {
                        FfiSystemJunkCleanupFailureReason::InsufficientSpace
                    }
                })
            } else {
                None
            };

        // System Junk and Dev Junk caches delete at once; project folders and mail go to the Trash.
        let trash = outcome.result.mode == crate::cleaner::DeletionMode::Trash;
        let operation = if trash {
            crate::cleaner::MutationOperation::Trash
        } else {
            crate::cleaner::MutationOperation::PermanentDelete
        };
        let mut summary = Self::ffi_cleanup_result(outcome.result, operation, false);
        // For this selected-root receipt, logical removal means removal from the reviewed
        // source. Moved items stay explicitly ready to reclaim from the Trash.
        summary.logical_bytes_removed = summary.bytes_freed;
        let (failed, stopped) = if trash {
            (
                "A selected cache or log item could not be moved to Trash",
                "Selected System Junk cleanup stopped before all reviewed items could be moved to Trash",
            )
        } else {
            (
                "A selected cache or log item could not be deleted",
                "Selected System Junk cleanup stopped before all reviewed items could be deleted",
            )
        };
        for error in &mut summary.errors {
            *error = failed.into();
        }

        let (failed_files, not_attempted_files) =
            if terminal == FfiSystemJunkCleanupTerminal::RecoveryRequired {
                summary.errors =
                    vec!["System Junk cleanup could not be verified; recovery is required".into()];
                (None, None)
            } else {
                if terminal == FfiSystemJunkCleanupTerminal::Partial && summary.errors.is_empty() {
                    summary.errors.push(stopped.into());
                }
                (Some(failed_files), Some(not_attempted_files))
            };

        FfiSystemJunkCleanupResult {
            summary,
            terminal,
            failed_files,
            not_attempted_files,
            failure_reason,
        }
    }

    /// Caches and logs come back, so `candidate_ids` are deleted at once; the ones Swift shows as
    /// "Check first" come in `trash_candidate_ids` and go to the Trash (user decision 2026-11-19).
    fn cleanup_system_junk_selected_root_inner(
        &self,
        authority_id: String,
        candidate_ids: Vec<String>,
        trash_candidate_ids: Vec<String>,
        fixture_trash: Option<&Path>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        let delete_count = candidate_ids.len();
        let (root_lease, mut paths, stored_preview) = self.consume_selected_storage_selection(
            &authority_id,
            candidate_ids
                .into_iter()
                .chain(trash_candidate_ids)
                .collect(),
            FfiFeature::SystemJunkClean,
        )?;
        let items: Vec<Vec<PathBuf>> = paths
            .iter()
            .map(|parts| parts.iter().map(PathBuf::from).collect())
            .collect();
        let trash_paths = paths.split_off(delete_count).concat();
        let delete_paths = paths.concat();
        // Both parts are approved before anything changes.
        let mut plans = Vec::new();
        for (paths, use_trash) in [(delete_paths, false), (trash_paths, true)] {
            if paths.is_empty() {
                continue;
            }
            let options = FfiCleanupOptions {
                use_trash,
                secure_delete: false,
                force: false,
                dry_run: false,
            };
            let (_, plan) = self.prepare_ffi_cleanup_plan_from_stored(
                paths,
                &options,
                FfiFeature::SystemJunkClean,
                &stored_preview,
            )?;
            plans.push(plan);
        }
        let total = plans.iter().map(|plan| plan.len() as u64).sum::<u64>();
        let send_progress = |current: u64, _: &Path| {
            let percentage = current as f64 / total.max(1) as f64 * 100.0;
            if std::panic::catch_unwind(AssertUnwindSafe(|| {
                callback.on_progress(FfiProgressInfo {
                    current,
                    total,
                    message: "Cleaning selected System Junk items".into(),
                    percentage,
                });
            }))
            .is_err()
            {
                tracing::warn!("System Junk cleanup progress callback panicked");
            }
        };
        let cleaner = Cleaner::new();
        let (outcomes, terminals) = Self::execute_cleanup_parts(plans, |plan, offset| {
            // Deleting at once never touches a Trash, real or fixture.
            let trash = fixture_trash
                .filter(|_| plan.operation() == crate::cleaner::MutationOperation::Trash);
            cleaner.execute_cleanup_with_admission(
                plan,
                |current, _, path: &Path| send_progress(offset + current, path),
                || cancel_token.is_cancelled(),
                |_| Ok(()),
                trash,
            )
        })?;
        for outcome in &outcomes {
            record_cleanup_for_feature_to(
                &crate::activity::ActivityLog::new(),
                FfiFeature::SystemJunkClean,
                &outcome.result,
            );
        }
        drop(root_lease);
        Ok(Self::ffi_cleanup_result_from_parts(
            outcomes, &items, &terminals,
        ))
    }

    /// Runs a cleanup's parts in order (deleted at once, then moved to the Trash). A part starts
    /// only when the one before it completed; otherwise its targets are not attempted. Returns the
    /// outcomes of the parts that ran and each attempted target's terminal by path.
    pub(super) fn execute_cleanup_parts<E>(
        plans: Vec<crate::cleaner::CleanupPlan>,
        mut execute: impl FnMut(crate::cleaner::CleanupPlan, u64) -> Result<MutationExecutionOutcome, E>,
    ) -> Result<
        (
            Vec<MutationExecutionOutcome>,
            HashMap<PathBuf, MutationTargetTerminal>,
        ),
        E,
    > {
        let mut outcomes: Vec<MutationExecutionOutcome> = Vec::new();
        let mut terminals = HashMap::new();
        let mut offset = 0;
        for plan in plans {
            let len = plan.len() as u64;
            if outcomes
                .last()
                .is_some_and(|last| !matches!(last.terminal, MutationExecutionTerminal::Completed))
            {
                continue;
            }
            let paths: Vec<PathBuf> = plan.paths().map(Path::to_path_buf).collect();
            let outcome = execute(plan, offset)?;
            terminals.extend(
                paths
                    .into_iter()
                    .zip(outcome.target_terminals.iter().copied()),
            );
            outcomes.push(outcome);
            offset += len;
        }
        Ok((outcomes, terminals))
    }

    /// One receipt for a cleanup run in parts. A later part ran only after the earlier one
    /// completed, so the last part that ran decides the terminal. Counts are per reviewed item
    /// (the row the user chose), whatever its parts: deleted when all of them are, failed when
    /// any failed, otherwise not attempted.
    pub(super) fn ffi_cleanup_result_from_parts(
        outcomes: Vec<MutationExecutionOutcome>,
        items: &[Vec<PathBuf>],
        terminals: &HashMap<PathBuf, MutationTargetTerminal>,
    ) -> FfiSystemJunkCleanupResult {
        let add = |a: Option<u64>, b: Option<u64>| a.zip(b).map(|(a, b)| a + b);
        let mut receipts = outcomes
            .into_iter()
            .map(Self::ffi_system_junk_cleanup_result);
        let mut merged = receipts
            .next()
            .expect("a cleanup runs at least its first part");
        for next in receipts {
            let (summary, part) = (&mut merged.summary, next.summary);
            summary.files_deleted += part.files_deleted;
            summary.planned_files += part.planned_files;
            summary.bytes_freed += part.bytes_freed;
            summary.logical_bytes_removed += part.logical_bytes_removed;
            summary.bytes_ready_to_reclaim += part.bytes_ready_to_reclaim;
            summary.available_capacity_delta += part.available_capacity_delta;
            summary.available_capacity_measured &= part.available_capacity_measured;
            summary.duration_secs += part.duration_secs;
            for error in part.errors {
                if !summary.errors.contains(&error) {
                    summary.errors.push(error);
                }
            }
            merged.terminal = next.terminal;
            merged.failed_files = add(merged.failed_files, next.failed_files);
            merged.not_attempted_files = add(merged.not_attempted_files, next.not_attempted_files);
            merged.failure_reason = next.failure_reason.or(merged.failure_reason);
        }
        let terminal = |path: &PathBuf| {
            terminals
                .get(path)
                .copied()
                .unwrap_or(MutationTargetTerminal::NotAttempted)
        };
        let deleted = items
            .iter()
            .filter(|parts| parts.iter().all(|part| terminal(part).is_completed()))
            .count() as u64;
        let failed = items
            .iter()
            .filter(|parts| {
                parts.iter().any(|part| {
                    matches!(
                        terminal(part),
                        MutationTargetTerminal::OrdinaryFailure
                            | MutationTargetTerminal::IdentityChanged
                    )
                })
            })
            .count() as u64;
        let planned = items.len() as u64;
        merged.summary.files_deleted = deleted;
        merged.summary.planned_files = planned;
        // Unknown counts (a recovery) stay unknown.
        merged.failed_files = merged.failed_files.map(|_| failed);
        merged.not_attempted_files = merged
            .not_attempted_files
            .map(|_| planned - deleted - failed);
        merged
    }

    fn publicize_selected_downloads_with_observer<O>(
        &self,
        root: &SelectedRootLease,
        outcome: crate::scanner::downloads::SelectedDownloadsOutcome,
        cleanup_available: bool,
        before_final_validation: O,
    ) -> Result<FfiSelectedDownloadsReview, EmeraldError>
    where
        O: FnOnce(),
    {
        self.publicize_selected_file_review(
            root,
            outcome,
            cleanup_available,
            FfiFeature::DownloadsClean,
            before_final_validation,
        )
    }

    /// Shared opaque review and central Trash preview, bound to its task as
    /// well as the selected root. No path/category is supplied by Swift.
    fn publicize_selected_file_review<O>(
        &self,
        root: &SelectedRootLease,
        mut outcome: crate::scanner::downloads::SelectedDownloadsOutcome,
        mut cleanup_available: bool,
        feature: FfiFeature,
        before_final_validation: O,
    ) -> Result<FfiSelectedDownloadsReview, EmeraldError>
    where
        O: FnOnce(),
    {
        self.cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&feature);
        self.storage_cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&feature);
        let exclusions = self.path_exclusions()?;
        let before = outcome.candidates.len();
        outcome
            .candidates
            .retain(|candidate| !exclusions.touches(&candidate.item.path));
        let excluded_count = (before - outcome.candidates.len()) as u64;

        let mut public = Vec::with_capacity(outcome.candidates.len());
        let mut candidate_ids = Vec::with_capacity(outcome.candidates.len());
        for candidate in &outcome.candidates {
            let candidate_id = (0..8)
                .find_map(|_| {
                    Self::new_storage_candidate_id()
                        .ok()
                        .filter(|candidate_id| !candidate_ids.contains(candidate_id))
                })
                .ok_or_else(|| EmeraldError::InternalError {
                    msg: "Selected Downloads review could not create opaque IDs".into(),
                })?;
            let display_name = candidate
                .item
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("Selected Item")
                .chars()
                .take(128)
                .collect();
            candidate_ids.push(candidate_id.clone());
            public.push(FfiDownloadReviewItem {
                candidate_id,
                display_name,
                location_label: root.safe_label().to_owned(),
                size: candidate.item.size,
                category: Self::selected_download_category(candidate.item.category),
                age_days: candidate.item.age_days,
                default_selected: false,
            });
        }

        let mut final_identity_changed = false;
        let mut prepared_preview = None;
        let mut paths = HashMap::with_capacity(outcome.candidates.len());
        if cleanup_available {
            before_final_validation();
            let scope = std::fs::symlink_metadata(root.path())
                .ok()
                .filter(|root_metadata| {
                    !root_metadata.file_type().is_symlink()
                        && root_metadata.is_dir()
                        && root
                            .identity()
                            .matches_scope_root(&FileIdentity::from_metadata(root_metadata))
                })
                .and_then(|_| crate::cleaner::MutationScope::confined_to(root.path()).ok());
            if let Some(scope) = scope {
                // A row that changed since the walk is left out; it no longer turns cleanup
                // off for every other row.
                let mut dropped = HashSet::new();
                let mut kept = Vec::with_capacity(outcome.candidates.len());
                for (candidate, candidate_id) in outcome.candidates.iter().zip(candidate_ids.iter())
                {
                    let snapshot = (|| {
                        let metadata =
                            std::fs::symlink_metadata(&candidate.item.path).map_err(|_| ())?;
                        // The one folder a Downloads row may be: Safari's unfinished download, moved whole.
                        let whole_folder = metadata.is_dir()
                            && crate::scanner::downloads::is_safari_download_bundle(
                                &candidate.item.path,
                            );
                        if metadata.file_type().is_symlink()
                            || !(metadata.is_file() || whole_folder)
                            || !candidate.item.path.starts_with(root.path())
                            || candidate.identity != FileIdentity::from_metadata(&metadata)
                        {
                            return Err(());
                        }
                        crate::cleaner::MutationCandidateSnapshot::capture(
                            crate::cleaner::MutationCandidate::new(
                                candidate.item.path.clone(),
                                candidate.item.size,
                            ),
                            candidate.identity.clone(),
                        )
                        .map_err(|_| ())
                    })();
                    match snapshot {
                        Ok(snapshot) => {
                            kept.push((candidate_id.clone(), candidate.item.path.clone(), snapshot))
                        }
                        Err(()) => {
                            dropped.insert(candidate_id.clone());
                        }
                    }
                }
                let capture =
                    |items: &[(String, PathBuf, crate::cleaner::MutationCandidateSnapshot)]| {
                        let snapshots: Vec<_> = items
                            .iter()
                            .map(|(_, _, snapshot)| snapshot.clone())
                            .collect();
                        Cleaner::new().capture_cleanup_preview_matching(
                            &snapshots,
                            &[crate::cleaner::MutationOperation::Trash],
                            scope.clone(),
                        )
                    };
                let preview = capture(&kept).or_else(|_| {
                    kept.retain(|item| {
                        let captured = capture(std::slice::from_ref(item)).is_ok();
                        if !captured {
                            dropped.insert(item.0.clone());
                        }
                        captured
                    });
                    capture(&kept)
                });
                match preview {
                    Ok(preview) => {
                        prepared_preview = Some(preview);
                        paths = kept.into_iter().map(|(id, path, _)| (id, path)).collect();
                    }
                    Err(_) => {
                        cleanup_available = false;
                        final_identity_changed = true;
                    }
                }
                if !dropped.is_empty() {
                    final_identity_changed = true;
                    public.retain(|item| !dropped.contains(&item.candidate_id));
                    cleanup_available &= !public.is_empty();
                }
            } else {
                // The selected folder itself was replaced: rows stay visible, nothing is offered.
                cleanup_available = false;
                final_identity_changed = true;
            }
        }

        if let Some(preview) = prepared_preview {
            self.cleanup_previews
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    feature,
                    StoredCleanupPreview {
                        captured_at: Instant::now(),
                        preview,
                    },
                );
            self.storage_cleanup_previews
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    feature,
                    StoredStorageCleanupPreview {
                        captured_at: Instant::now(),
                        root_identity: root.identity().clone(),
                        candidates: paths,
                        identities: HashMap::new(),
                        folders: HashMap::new(),
                        contents: HashMap::new(),
                    },
                );
        }

        let mut issue_reasons = Vec::new();
        if outcome.input_unavailable {
            issue_reasons.push(FfiScanIssueReason::InputUnavailable);
        }
        if outcome.identity_changed {
            issue_reasons.push(FfiScanIssueReason::IdentityChanged);
        }
        if final_identity_changed && !issue_reasons.contains(&FfiScanIssueReason::IdentityChanged) {
            issue_reasons.push(FfiScanIssueReason::IdentityChanged);
        }
        if outcome.entry_budget_exceeded {
            issue_reasons.push(FfiScanIssueReason::EntryBudgetExceeded);
        }
        if outcome.result_limit_exceeded {
            issue_reasons.push(FfiScanIssueReason::FindingLimitExceeded);
        }
        let terminal = if final_identity_changed {
            FfiScanTerminal::Partial
        } else if outcome.cancelled {
            FfiScanTerminal::Cancelled
        } else if issue_reasons.is_empty() {
            FfiScanTerminal::Completed
        } else {
            FfiScanTerminal::Partial
        };
        let total_size = public.iter().try_fold(0_u64, |total, item| {
            total
                .checked_add(item.size)
                .ok_or_else(|| EmeraldError::InternalError {
                    msg: "Selected Downloads review size exceeded supported bounds".into(),
                })
        })?;

        Ok(FfiSelectedDownloadsReview {
            items: public,
            total_size,
            scanned_count: outcome.entries_scanned,
            skipped_count: outcome.skipped_count,
            terminal,
            issue_reasons,
            cleanup_available,
            excluded_count,
        })
    }

    fn scan_selected_downloads<P>(
        &self,
        authority_id: &str,
        old_days: u64,
        cancel_token: &CancellationToken,
        report: P,
    ) -> Result<FfiSelectedDownloadsReview, EmeraldError>
    where
        P: FnMut(SelectedDownloadsProgress),
    {
        self.scan_selected_downloads_with_observers(
            authority_id,
            old_days,
            cancel_token,
            report,
            || {},
            || {},
        )
    }

    fn scan_selected_downloads_with_observers<P, D, O>(
        &self,
        authority_id: &str,
        old_days: u64,
        cancel_token: &CancellationToken,
        mut report: P,
        mut before_dispatch: D,
        before_final_validation: O,
    ) -> Result<FfiSelectedDownloadsReview, EmeraldError>
    where
        P: FnMut(SelectedDownloadsProgress),
        D: FnMut(),
        O: FnOnce(),
    {
        let root = self.resolve_selected_root(authority_id)?;
        let scanner = DownloadsScanner::new().with_old_threshold(old_days.max(1));
        before_dispatch();
        let mut outcome = scanner
            .scan_selected_root_controlled_with_observer(
                root.path(),
                root.identity(),
                SelectedDownloadsBudget::default(),
                || cancel_token.is_cancelled(),
                &mut report,
            )
            .map_err(|_| EmeraldError::PermissionDenied {
                msg: "Selected Downloads folder could not be reviewed".into(),
            })?;
        let cleanup_available = match self.resolve_selected_root(authority_id) {
            Ok(current) if current.identity() == root.identity() && !outcome.identity_changed => {
                true
            }
            _ => {
                outcome.identity_changed = true;
                false
            }
        };
        self.publicize_selected_downloads_with_observer(
            &root,
            outcome,
            cleanup_available,
            before_final_validation,
        )
    }

    #[cfg(test)]
    pub(crate) fn test_scan_selected_downloads_with_progress<P>(
        &self,
        authority_id: &str,
        old_days: u64,
        mut report: P,
    ) -> Result<FfiSelectedDownloadsReview, EmeraldError>
    where
        P: FnMut(SelectedDownloadsProgress),
    {
        self.scan_selected_downloads(
            authority_id,
            old_days,
            &CancellationToken::new(),
            &mut report,
        )
    }

    #[cfg(test)]
    pub(crate) fn test_scan_selected_downloads_with_publication_observer<O>(
        &self,
        authority_id: &str,
        old_days: u64,
        before_final_validation: O,
    ) -> Result<FfiSelectedDownloadsReview, EmeraldError>
    where
        O: FnOnce(),
    {
        self.scan_selected_downloads_with_observers(
            authority_id,
            old_days,
            &CancellationToken::new(),
            |_| {},
            || {},
            before_final_validation,
        )
    }

    #[cfg(test)]
    pub(crate) fn test_register_and_scan_selected_downloads_with_dispatch_observer<D>(
        &self,
        scoped_path: String,
        old_days: u64,
        before_dispatch: D,
    ) -> Result<FfiSelectedDownloadsReview, EmeraldError>
    where
        D: FnMut(),
    {
        let authority = self.register_selected_root(scoped_path)?;
        self.scan_selected_downloads_with_observers(
            &authority.authority_id,
            old_days,
            &CancellationToken::new(),
            |_| {},
            before_dispatch,
            || {},
        )
    }

    #[cfg(test)]
    pub(crate) fn test_downloads_has_cleanup_preview(&self) -> bool {
        self.storage_cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(&FfiFeature::DownloadsClean)
            || self
                .cleanup_previews
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains_key(&FfiFeature::DownloadsClean)
    }

    #[cfg(test)]
    pub(crate) fn test_cleanup_selected_storage_with_mutation_entitlement(
        &self,
        authority_id: String,
        candidate_ids: Vec<String>,
        options: FfiCleanupOptions,
        feature: FfiFeature,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        {
            self.cleanup_selected_storage(authority_id, candidate_ids, options, feature)
        }
    }

    /// System Junk deletes at once: tests run it only inside temporary fixture folders, and
    /// this helper never involves a Trash.
    #[cfg(all(test, feature = "app-store"))]
    fn test_cleanup_system_junk_selected_root(
        &self,
        authority_id: String,
        candidate_ids: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        {
            Self::redact_system_junk_cleanup_execution(super::safe_call(AssertUnwindSafe(|| {
                self.cleanup_system_junk_selected_root_inner(
                    authority_id,
                    candidate_ids,
                    Vec::new(),
                    None,
                    callback,
                    cancel_token,
                )
            })))
        }
    }

    /// The "Check first" part goes to `fixture_trash`, never the real Trash.
    #[cfg(all(test, feature = "app-store"))]
    fn test_cleanup_system_junk_selected_root_in_parts(
        &self,
        authority_id: String,
        candidate_ids: Vec<String>,
        trash_candidate_ids: Vec<String>,
        fixture_trash: &Path,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        {
            Self::redact_system_junk_cleanup_execution(super::safe_call(AssertUnwindSafe(|| {
                self.cleanup_system_junk_selected_root_inner(
                    authority_id,
                    candidate_ids,
                    trash_candidate_ids,
                    Some(fixture_trash),
                    callback,
                    cancel_token,
                )
            })))
        }
    }

    pub(crate) fn publicize_selected_large_files(
        &self,
        root: &SelectedRootLease,
        files: Vec<crate::scanner::LargeFile>,
        skips: crate::scanner::LargeFileSkips,
        mut excluded: u64,
        mut terminal: FfiScanTerminal,
        mut issue_reasons: Vec<FfiScanIssueReason>,
    ) -> Result<FfiLargeFileScanResult, EmeraldError> {
        // Purge's final check: an exclusion added while the walk ran still applies.
        let exclusions = self.path_exclusions()?;
        let mut public = Vec::with_capacity(files.len());
        let mut candidates = HashMap::with_capacity(files.len());
        let mut identities = HashMap::with_capacity(files.len());
        let mut preview_files = Vec::with_capacity(files.len());
        let mut changed = false;
        for file in files {
            if exclusions.covers(&file.path) {
                excluded += 1;
                continue;
            }
            // A file moved or deleted while the walk went on is left out, not a
            // reason to throw away every other row.
            let Ok(metadata) = std::fs::symlink_metadata(&file.path) else {
                changed = true;
                continue;
            };
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                changed = true;
                continue;
            }
            if !file.path.starts_with(root.path()) {
                return Err(EmeraldError::PermissionDenied {
                    msg: "Storage candidate is outside the selected folder".into(),
                });
            }
            let candidate_id = Self::new_storage_candidate_id()?;
            let display_name = file
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("Selected File")
                .chars()
                .take(128)
                .collect();
            let relative_location = Self::large_file_relative_location(root.path(), &file.path);
            let app_managed = Self::in_app_managed_area(&file.path);
            candidates.insert(candidate_id.clone(), file.path.clone());
            identities.insert(candidate_id.clone(), FileIdentity::from_metadata(&metadata));
            preview_files.push(Self::preview_file(file.path, file.size, true));
            public.push(FfiLargeFile {
                candidate_id,
                display_name,
                location_label: root.safe_label().to_owned(),
                size: file.size,
                age_days: file.age_days,
                relative_location,
                hard_linked: file.hard_linked,
                model_source: String::new(),
                app_managed,
            });
        }
        // One row per downloaded model, through the same review and Trash as a file.
        for model in skips.models.iter().filter(|model| model.removable) {
            if exclusions.covers(&model.path) {
                excluded += 1;
                continue;
            }
            let Ok(metadata) = std::fs::symlink_metadata(&model.path) else {
                changed = true;
                continue;
            };
            if metadata.file_type().is_symlink() || !model.path.starts_with(root.path()) {
                changed = true;
                continue;
            }
            let candidate_id = Self::new_storage_candidate_id()?;
            let age_days = std::time::SystemTime::now()
                .duration_since(model.last_used)
                .unwrap_or_default()
                .as_secs()
                / crate::SECS_PER_DAY;
            candidates.insert(candidate_id.clone(), model.path.clone());
            identities.insert(candidate_id.clone(), FileIdentity::from_metadata(&metadata));
            preview_files.push(Self::preview_file(model.path.clone(), model.size, true));
            public.push(FfiLargeFile {
                candidate_id,
                display_name: sanitize_protection_display_text(&model.name)
                    .chars()
                    .take(128)
                    .collect(),
                location_label: root.safe_label().to_owned(),
                size: model.size,
                age_days,
                relative_location: Self::large_file_relative_location(root.path(), &model.path),
                hard_linked: false,
                model_source: model.source.to_owned(),
                app_managed: false,
            });
        }
        // A row whose cleanup authority cannot be captured is left out like a vanished one.
        let (preview, dropped) = self.capture_cleanup_preview_skipping(
            FfiFeature::LargeOldFilesClean,
            preview_files,
            vec![root.path().to_path_buf()],
        )?;
        if !dropped.is_empty() {
            let dropped_ids: HashSet<String> = candidates
                .iter()
                .filter(|(_, path)| dropped.contains(*path))
                .map(|(id, _)| id.clone())
                .collect();
            public.retain(|file| !dropped_ids.contains(&file.candidate_id));
            candidates.retain(|id, _| !dropped_ids.contains(id));
            identities.retain(|id, _| !dropped_ids.contains(id));
            changed = true;
        }
        if changed {
            issue_reasons.push(FfiScanIssueReason::IdentityChanged);
            if terminal == FfiScanTerminal::Completed {
                terminal = FfiScanTerminal::Partial;
            }
        }

        let mut folders = HashMap::with_capacity(skips.folders.len());
        let mut skipped_folders = Vec::with_capacity(skips.folders.len());
        for folder in &skips.folders {
            // Gone or replaced by a link since the walk: summarized, not revealable.
            let folder_id = match std::fs::symlink_metadata(&folder.path) {
                Ok(metadata) if metadata.is_dir() && folder.path.starts_with(root.path()) => {
                    let folder_id = Self::new_storage_candidate_id()?;
                    folders.insert(
                        folder_id.clone(),
                        (folder.path.clone(), FileIdentity::from_metadata(&metadata)),
                    );
                    folder_id
                }
                _ => String::new(),
            };
            skipped_folders.push(FfiLargeFileSkippedFolder {
                display_name: folder
                    .path
                    .file_name()
                    .map(|name| sanitize_protection_display_text(&name.to_string_lossy()))
                    .unwrap_or_default(),
                relative_location: Self::large_file_relative_location(root.path(), &folder.path),
                size: folder.size,
                kind: match folder.kind {
                    crate::scanner::SkippedFolderKind::ModelStore => {
                        FfiLargeFileSkippedKind::ModelStore
                    }
                    crate::scanner::SkippedFolderKind::VirtualMachine => {
                        FfiLargeFileSkippedKind::VirtualMachine
                    }
                },
                folder_id,
                source: folder.source.to_owned(),
                size_complete: folder.complete,
            });
        }

        self.cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(FfiFeature::LargeOldFilesClean, preview);
        self.storage_cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                FfiFeature::LargeOldFilesClean,
                StoredStorageCleanupPreview {
                    captured_at: Instant::now(),
                    root_identity: root.identity().clone(),
                    candidates,
                    identities,
                    folders,
                    contents: HashMap::new(),
                },
            );

        Ok(FfiLargeFileScanResult {
            total_size: public.iter().map(|file| file.size).sum(),
            files: public,
            terminal,
            issue_reasons,
            skipped_folders,
            cloud_only_count: skips.cloud_only_count,
            cloud_only_bytes: skips.cloud_only_bytes,
            excluded_count: excluded,
        })
    }

    /// The folders between `root` and `path`'s parent, display-safe and "/"-joined.
    fn large_file_relative_location(root: &Path, path: &Path) -> String {
        path.parent()
            .and_then(|parent| parent.strip_prefix(root).ok())
            .map(|relative| {
                relative
                    .components()
                    .map(|part| {
                        sanitize_protection_display_text(&part.as_os_str().to_string_lossy())
                    })
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default()
    }

    fn scan_selected_large_files(
        &self,
        authority_id: &str,
        mode: SelectedLargeFileMode,
        cancel_token: &CancellationToken,
    ) -> Result<FfiLargeFileScanResult, EmeraldError> {
        let root = self.resolve_selected_root(authority_id)?;
        let empty = |terminal, issue_reasons| FfiLargeFileScanResult {
            files: Vec::new(),
            total_size: 0,
            terminal,
            issue_reasons,
            skipped_folders: Vec::new(),
            cloud_only_count: 0,
            cloud_only_bytes: 0,
            excluded_count: 0,
        };
        if cancel_token.is_cancelled() {
            return Ok(empty(FfiScanTerminal::Cancelled, Vec::new()));
        }

        let finder = LargeFileFinder::new().excluding(self.path_exclusions()?);
        let paths = [root.path().to_path_buf()];
        let outcome = match mode {
            SelectedLargeFileMode::Large {
                min_size,
                max_results,
            } => finder.find_large_files_controlled(&paths, min_size, max_results, || {
                cancel_token.is_cancelled()
            }),
            SelectedLargeFileMode::Old {
                min_age_days,
                max_results,
            } => finder.find_old_files_controlled(&paths, min_age_days, 0, max_results, || {
                cancel_token.is_cancelled()
            }),
            SelectedLargeFileMode::LargeAndOld(criteria) => {
                finder
                    .find_large_and_old_controlled(&paths, criteria, || cancel_token.is_cancelled())
            }
        };
        let Ok(outcome) = outcome else {
            return Ok(empty(
                FfiScanTerminal::Partial,
                vec![FfiScanIssueReason::InputUnavailable],
            ));
        };
        let current = self.resolve_selected_root(authority_id);
        let root_unchanged =
            matches!(current, Ok(ref current) if current.identity() == root.identity());
        if !root_unchanged {
            return Ok(empty(
                FfiScanTerminal::Partial,
                vec![FfiScanIssueReason::IdentityChanged],
            ));
        }
        let mut issues = Vec::new();
        if outcome.input_unavailable {
            issues.push(FfiScanIssueReason::InputUnavailable);
        }
        if outcome.truncated {
            issues.push(FfiScanIssueReason::FindingLimitExceeded);
        }
        let terminal = if outcome.cancelled {
            FfiScanTerminal::Cancelled
        } else if issues.is_empty() {
            FfiScanTerminal::Completed
        } else {
            FfiScanTerminal::Partial
        };
        self.publicize_selected_large_files(
            &root,
            outcome.files,
            outcome.skips,
            outcome.excluded,
            terminal,
            issues,
        )
    }

    fn execute_cleanup_paths(
        &self,
        file_paths: Vec<String>,
        options: FfiCleanupOptions,
        feature: FfiFeature,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        self.execute_cleanup_paths_with_consumed_preview(file_paths, options, feature, None)
    }

    fn execute_cleanup_paths_with_consumed_preview(
        &self,
        file_paths: Vec<String>,
        options: FfiCleanupOptions,
        feature: FfiFeature,
        consumed_preview: Option<StoredCleanupPreview>,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(move || {
            let (cleaner, plan) = match consumed_preview {
                Some(stored) => self
                    .prepare_ffi_cleanup_plan_from_stored(file_paths, &options, feature, &stored)?,
                None => self.prepare_ffi_cleanup_plan(file_paths, &options, feature)?,
            };
            let operation = plan.operation();

            let result = cleaner.execute_cleanup(plan).map_err(EmeraldError::from)?;
            if !options.dry_run {
                record_cleanup_for_feature_to(
                    &crate::activity::ActivityLog::new(),
                    feature,
                    &result,
                );
            }
            Ok(Self::ffi_cleanup_result(result, operation, options.dry_run))
        }))
    }

    fn storage_cleanup_rejected() -> EmeraldError {
        EmeraldError::PermissionDenied {
            msg: "Storage cleanup requires a fresh opaque review".into(),
        }
    }

    fn storage_cleanup_identity_changed_result(
        selected: Vec<(String, StoredSpaceLensCandidate)>,
        changed_index: usize,
    ) -> FfiStorageCleanupResult {
        FfiStorageCleanupResult {
            items: selected
                .into_iter()
                .enumerate()
                .map(
                    |(index, (candidate_id, candidate))| FfiStorageCleanupItemResult {
                        candidate_id,
                        safe_label: candidate.safe_label,
                        bytes: candidate.bytes,
                        terminal: if index == changed_index {
                            FfiStorageCleanupItemTerminal::IdentityChanged
                        } else {
                            FfiStorageCleanupItemTerminal::NotAttempted
                        },
                    },
                )
                .collect(),
            files_moved: 0,
            bytes_moved: 0,
            terminal: FfiStorageCleanupTerminal::Partial,
        }
    }

    fn cleanup_space_lens_selection_inner(
        &self,
        authority_id: String,
        review_id: String,
        candidate_ids: Vec<String>,
        options: FfiCleanupOptions,
    ) -> Result<FfiStorageCleanupResult, EmeraldError> {
        let reviewed_root_identity = self
            .space_lens_reviews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&review_id)
            .map(|review| review.root_identity.clone())
            .ok_or_else(Self::storage_cleanup_rejected)?;

        let (review, exclusion_snapshot) = {
            let mut exclusions = self
                .storage_exclusions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let locked_snapshot =
                exclusions.locked_snapshot_for_root(&root_fingerprint(&reviewed_root_identity));
            let _capability = self
                .space_lens_cleanup_capabilities
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut reviews = self
                .space_lens_reviews
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match &locked_snapshot {
                Ok(locked) => Self::retain_live_space_lens_reviews(
                    &mut reviews,
                    Instant::now(),
                    Some(locked.snapshot.generation),
                ),
                Err(_) => reviews.clear(),
            }
            let review = reviews
                .remove(&review_id)
                .ok_or_else(Self::storage_cleanup_rejected)?;
            let exclusion_snapshot = locked_snapshot.ok().map(|locked| locked.snapshot.clone());
            (review, exclusion_snapshot)
        };

        let exclusion_snapshot = exclusion_snapshot.ok_or_else(Self::storage_cleanup_rejected)?;
        let current_root = self
            .selected_roots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .resolve_container_node(&authority_id, None)
            .map_err(|_| Self::storage_cleanup_rejected())?;
        if review.captured_at.elapsed() > Self::SPACE_LENS_REVIEW_TTL
            || review.cleanup_preview.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
            || review.root_identity != *current_root.identity()
            || review.exclusion_generation != exclusion_snapshot.generation
            || candidate_ids.is_empty()
        {
            return Err(Self::storage_cleanup_rejected());
        }
        if !options.use_trash || options.secure_delete || options.force || options.dry_run {
            return Err(EmeraldError::PermissionDenied {
                msg: "Storage cleanup permits exact live Trash options only".into(),
            });
        }

        let mut seen = HashSet::with_capacity(candidate_ids.len());
        let mut selected = Vec::with_capacity(candidate_ids.len());
        for candidate_id in candidate_ids {
            if !Self::is_storage_opaque_id(&candidate_id) || !seen.insert(candidate_id.clone()) {
                return Err(Self::storage_cleanup_rejected());
            }
            let candidate = review
                .candidates
                .get(&candidate_id)
                .filter(|candidate| candidate.removable)
                .cloned()
                .ok_or_else(Self::storage_cleanup_rejected)?;
            let relative_digest = relative_path_digest(current_root.path(), &candidate.path)
                .ok_or_else(Self::storage_cleanup_rejected)?;
            if exclusion_snapshot
                .relative_digests
                .contains(&relative_digest)
            {
                return Err(Self::storage_cleanup_rejected());
            }
            selected.push((candidate_id, candidate));
        }

        for (index, (_, candidate)) in selected.iter().enumerate() {
            let registration = match self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .register_node_matching(
                    &authority_id,
                    &candidate.path,
                    &candidate.identity,
                    candidate.kind,
                ) {
                Ok(registration) => registration,
                Err(SelectedRootError::IdentityChanged | SelectedRootError::InvalidRoot) => {
                    return Ok(Self::storage_cleanup_identity_changed_result(
                        selected, index,
                    ));
                }
                Err(_) => return Err(Self::storage_cleanup_rejected()),
            };
            let current = match self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .resolve_item(&authority_id, &registration.node_id)
            {
                Ok(current) => current,
                Err(SelectedRootError::IdentityChanged | SelectedRootError::InvalidRoot) => {
                    return Ok(Self::storage_cleanup_identity_changed_result(
                        selected, index,
                    ));
                }
                Err(_) => return Err(Self::storage_cleanup_rejected()),
            };
            if current.path() != candidate.path.as_path()
                || current.identity() != &candidate.identity
                || current.kind() != candidate.kind
            {
                return Ok(Self::storage_cleanup_identity_changed_result(
                    selected, index,
                ));
            }
        }

        let authority = crate::cleaner::MutationAuthority::new();
        let selected_paths: Vec<_> = selected
            .iter()
            .map(|(_, candidate)| candidate.path.clone())
            .collect();
        let plan = authority
            .approve_preview(
                &review.cleanup_preview.preview,
                &selected_paths,
                crate::cleaner::MutationOperation::Trash,
            )
            .map_err(|_| Self::storage_cleanup_rejected())?;

        let outcome = authority.execute_with_outcome(plan, |_, _, _| {}, || false);
        record_cleanup_for_feature_to(
            &crate::activity::ActivityLog::new(),
            FfiFeature::SpaceLensDelete,
            &outcome.result,
        );

        let items: Vec<_> = selected
            .into_iter()
            .enumerate()
            .map(|(index, (candidate_id, candidate))| {
                let terminal = outcome.target_terminals.get(index).map_or(
                    FfiStorageCleanupItemTerminal::NotAttempted,
                    |terminal| {
                        if terminal.is_completed() {
                            FfiStorageCleanupItemTerminal::MovedToTrash
                        } else if terminal.is_identity_changed() {
                            FfiStorageCleanupItemTerminal::IdentityChanged
                        } else if terminal.is_not_attempted() {
                            FfiStorageCleanupItemTerminal::NotAttempted
                        } else {
                            FfiStorageCleanupItemTerminal::Failed
                        }
                    },
                );
                FfiStorageCleanupItemResult {
                    candidate_id,
                    safe_label: candidate.safe_label,
                    bytes: candidate.bytes,
                    terminal,
                }
            })
            .collect();
        let files_moved = items
            .iter()
            .filter(|item| item.terminal == FfiStorageCleanupItemTerminal::MovedToTrash)
            .count() as u64;
        let bytes_moved = items
            .iter()
            .filter(|item| item.terminal == FfiStorageCleanupItemTerminal::MovedToTrash)
            .map(|item| item.bytes)
            .fold(0_u64, u64::saturating_add);
        let terminal = if files_moved == items.len() as u64 {
            FfiStorageCleanupTerminal::Completed
        } else {
            FfiStorageCleanupTerminal::Partial
        };
        Ok(FfiStorageCleanupResult {
            items,
            files_moved,
            bytes_moved,
            terminal,
        })
    }

    /// Execute the System Junk product operation with explicit options.
    ///
    /// `legacy_full_scan` is intentionally ignored. It remains part of the
    /// public FFI method for generated-binding compatibility, but System Junk
    /// must never trigger the separate Space Lens or Large & Old Files jobs.
    fn scan_junk_with_options(
        _legacy_full_scan: bool,
        options: ScanOptions,
    ) -> Result<FfiScanResult, EmeraldError> {
        let result = Scanner::new()
            .junk_scan(&options)
            .map_err(EmeraldError::from)?;

        Ok(Self::junk_result_to_ffi(result))
    }

    fn junk_result_to_ffi(result: crate::models::ScanResult) -> FfiScanResult {
        let junk_files = result
            .junk_files
            .iter()
            .map(|file| FfiFileInfo {
                path: file.path.display().to_string(),
                size: file.size,
                category: file.category.display_name().to_string(),
                is_safe_to_delete: file.is_safe_to_delete,
            })
            .collect();

        FfiScanResult {
            junk_files,
            large_files: Vec::new(),
            total_recoverable_space: result.total_recoverable_space,
            scan_duration_secs: result.scan_duration.as_secs_f64(),
        }
    }

    fn system_junk_category_to_ffi(
        category: crate::scanner::system_junk::SelectedSystemJunkCategory,
    ) -> FfiSystemJunkCategory {
        use crate::scanner::system_junk::SelectedSystemJunkCategory;
        match category {
            SelectedSystemJunkCategory::UserCache => FfiSystemJunkCategory::UserCache,
            SelectedSystemJunkCategory::UserLog => FfiSystemJunkCategory::UserLog,
        }
    }

    fn selected_system_junk_safe_label(path: &Path) -> String {
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_else(|| "Item".into());
        let bounded = label.chars().take(128).collect::<String>();
        if bounded.is_empty() {
            "Item".into()
        } else {
            bounded
        }
    }

    fn publicize_selected_system_junk<O>(
        &self,
        root: &SelectedRootLease,
        mut outcome: crate::scanner::system_junk::SelectedSystemJunkOutcome,
        before_final_validation: O,
    ) -> Result<FfiSystemJunkReview, EmeraldError>
    where
        O: FnOnce(),
    {
        self.cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&FfiFeature::SystemJunkClean);
        self.storage_cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&FfiFeature::SystemJunkClean);
        // An item an exclusion touches stays in place; a folder left with nothing is not shown.
        let exclusions = self.path_exclusions()?;
        for unit in &mut outcome.units {
            let before = unit.members.len();
            unit.members
                .retain(|member| !exclusions.touches(&member.path));
            unit.kept += (before - unit.members.len()) as u64;
        }
        outcome.units.retain(|unit| !unit.members.is_empty());

        before_final_validation();
        let mut cleanup_available =
            !outcome.cancelled && !outcome.identity_changed && !outcome.units.is_empty();
        let mut prepared_preview = None;
        let mut contents = HashMap::new();
        if cleanup_available {
            let root_holds = std::fs::symlink_metadata(root.path()).is_ok_and(|root_metadata| {
                !root_metadata.file_type().is_symlink()
                    && root_metadata.is_dir()
                    && root
                        .identity()
                        .matches_scope_root(&FileIdentity::from_metadata(&root_metadata))
            });
            let scan_roots = [root.path().join("Caches"), root.path().join("Logs")]
                .into_iter()
                .filter(|path| path.is_dir())
                .collect::<Vec<_>>();
            let scope = root_holds
                .then(|| crate::cleaner::MutationScope::confined_to_any(scan_roots.clone()).ok())
                .flatten();
            let operations = Self::allowed_mutation_operations(FfiFeature::SystemJunkClean).ok();
            if let (Some(scope), Some(operations)) = (scope, operations) {
                let allowed_refs = scan_roots.iter().map(PathBuf::as_path).collect::<Vec<_>>();
                // Caches change all the time: an item changed since the walk is left out of its
                // folder (and its size), never everyone's cleanup.
                let mut captured = Vec::with_capacity(outcome.units.len());
                for unit in &mut outcome.units {
                    let mut snapshots = Vec::with_capacity(unit.members.len());
                    unit.members.retain(|member| {
                        let snapshot = (|| {
                            let metadata =
                                std::fs::symlink_metadata(&member.path).map_err(|_| ())?;
                            if metadata.file_type().is_symlink()
                                || !(metadata.is_file() || metadata.is_dir())
                                || !crate::utils::is_path_under(&member.path, &allowed_refs)
                                || member.identity != FileIdentity::from_metadata(&metadata)
                            {
                                return Err(());
                            }
                            crate::cleaner::MutationCandidateSnapshot::capture(
                                crate::cleaner::MutationCandidate::new(
                                    member.path.clone(),
                                    member.size,
                                ),
                                member.identity.clone(),
                            )
                            .map_err(|_| ())
                        })();
                        match snapshot {
                            Ok(snapshot) => {
                                snapshots.push(snapshot);
                                true
                            }
                            Err(()) => {
                                outcome.identity_changed = true;
                                false
                            }
                        }
                    });
                    captured.push(snapshots);
                }
                let capture = |units: &[Vec<crate::cleaner::MutationCandidateSnapshot>]| {
                    let snapshots: Vec<_> = units.iter().flatten().cloned().collect();
                    Cleaner::new().capture_cleanup_preview_matching(
                        &snapshots,
                        &operations,
                        scope.clone(),
                    )
                };
                let preview = capture(&captured).or_else(|_| {
                    // One folder that cannot be captured loses its own cleanup.
                    for (unit, snapshots) in outcome.units.iter_mut().zip(captured.iter_mut()) {
                        if capture(std::slice::from_ref(snapshots)).is_err() {
                            unit.members.clear();
                            snapshots.clear();
                            outcome.identity_changed = true;
                        }
                    }
                    capture(&captured)
                });
                match preview {
                    Ok(preview) => prepared_preview = Some(preview),
                    Err(_) => {
                        cleanup_available = false;
                        outcome.identity_changed = true;
                    }
                }
            } else {
                // The Library itself was replaced: rows stay visible, nothing is offered.
                cleanup_available = false;
                outcome.identity_changed = true;
            }
        }
        if cleanup_available {
            outcome.units.retain(|unit| !unit.members.is_empty());
            cleanup_available = !outcome.units.is_empty();
        }

        let mut items = Vec::with_capacity(outcome.units.len());
        for unit in &outcome.units {
            let candidate_id = Self::new_storage_candidate_id()?;
            let category_root = match unit.category {
                crate::scanner::system_junk::SelectedSystemJunkCategory::UserCache => "Caches",
                crate::scanner::system_junk::SelectedSystemJunkCategory::UserLog => "Logs",
            };
            // Display-only names relative to the chosen Library; never an absolute path.
            let owner_folder = sanitize_protection_display_text(&unit.owner.to_string_lossy())
                .chars()
                .take(128)
                .collect::<String>();
            if prepared_preview.is_some() {
                contents.insert(
                    candidate_id.clone(),
                    unit.members
                        .iter()
                        .map(|member| member.path.clone())
                        .collect(),
                );
            }
            items.push(FfiSystemJunkItem {
                candidate_id,
                display_name: if owner_folder.is_empty() {
                    category_root.into()
                } else {
                    owner_folder.clone()
                },
                location_label: category_root.into(),
                size: unit.size(),
                category: Self::system_junk_category_to_ffi(unit.category),
                default_selected: false,
                relative_location: if owner_folder.is_empty() {
                    category_root.into()
                } else {
                    format!("{category_root}/{owner_folder}")
                },
                owner_folder,
                file_count: unit.files(),
                kept_count: unit.kept,
            });
        }

        if let Some(preview) = prepared_preview {
            self.cleanup_previews
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    FfiFeature::SystemJunkClean,
                    StoredCleanupPreview {
                        captured_at: Instant::now(),
                        preview,
                    },
                );
            self.storage_cleanup_previews
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(
                    FfiFeature::SystemJunkClean,
                    StoredStorageCleanupPreview {
                        captured_at: Instant::now(),
                        root_identity: root.identity().clone(),
                        candidates: HashMap::new(),
                        identities: HashMap::new(),
                        folders: HashMap::new(),
                        contents,
                    },
                );
        }

        let mut issue_reasons = Vec::new();
        if outcome.input_unavailable {
            issue_reasons.push(FfiScanIssueReason::InputUnavailable);
        }
        if outcome.identity_changed {
            issue_reasons.push(FfiScanIssueReason::IdentityChanged);
        }
        if outcome.entry_budget_exceeded {
            issue_reasons.push(FfiScanIssueReason::EntryBudgetExceeded);
        }
        let terminal = if outcome.cancelled {
            FfiScanTerminal::Cancelled
        } else if issue_reasons.is_empty() {
            FfiScanTerminal::Completed
        } else {
            FfiScanTerminal::Partial
        };
        let total_size = items.iter().try_fold(0_u64, |total, item| {
            total
                .checked_add(item.size)
                .ok_or_else(|| EmeraldError::InternalError {
                    msg: "System Junk review size exceeded supported bounds".into(),
                })
        })?;

        Ok(FfiSystemJunkReview {
            items,
            total_size,
            coverage: FfiStorageCoverage {
                terminal,
                issue_reasons,
                reviewed_entries: outcome.coverage.reviewed_entries,
                unavailable_entries: outcome.coverage.unavailable_entries,
                skipped_entries: outcome.coverage.skipped_entries,
                consent_guarded_entries: 0,
            },
            cleanup_available,
        })
    }

    fn scan_system_junk_selected_root_with_observer<P, O>(
        &self,
        authority_id: &str,
        cancel_token: &CancellationToken,
        mut on_progress: P,
        before_final_validation: O,
    ) -> Result<FfiSystemJunkReview, EmeraldError>
    where
        P: FnMut(crate::scanner::system_junk::SelectedSystemJunkProgress),
        O: FnOnce(),
    {
        let root = self.resolve_selected_root(authority_id)?;
        if root.safe_label() != "Library" {
            return Err(EmeraldError::PermissionDenied {
                msg: "Select your Library folder for System Junk review".into(),
            });
        }
        let outcome = crate::scanner::system_junk::SelectedSystemJunkScanner::scan_selected_library_controlled(
            root.path(),
            root.identity(),
            crate::scanner::system_junk::SelectedSystemJunkBudget::default(),
            || cancel_token.is_cancelled(),
            &mut on_progress,
        )
        .map_err(|_| EmeraldError::PermissionDenied {
            msg: "Selected Library folder could not be reviewed".into(),
        })?;
        self.publicize_selected_system_junk(&root, outcome, before_final_validation)
    }

    #[cfg(test)]
    fn test_scan_system_junk_selected_root(
        &self,
        authority_id: &str,
    ) -> Result<FfiSystemJunkReview, EmeraldError> {
        self.scan_system_junk_selected_root_with_observer(
            authority_id,
            &CancellationToken::new(),
            |_| {},
            || {},
        )
    }

    #[cfg(all(test, not(feature = "app-store")))]
    fn test_scan_system_junk_selected_root_with_publication_observer<O>(
        &self,
        authority_id: &str,
        before_final_validation: O,
    ) -> Result<FfiSystemJunkReview, EmeraldError>
    where
        O: FnOnce(),
    {
        self.scan_system_junk_selected_root_with_observer(
            authority_id,
            &CancellationToken::new(),
            |_| {},
            before_final_validation,
        )
    }

    #[cfg(all(test, not(feature = "app-store")))]
    fn test_system_junk_has_cleanup_preview(&self) -> bool {
        self.storage_cleanup_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(&FfiFeature::SystemJunkClean)
            || self
                .cleanup_previews
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .contains_key(&FfiFeature::SystemJunkClean)
    }

    fn scan_junk_with_observer<F>(
        _legacy_full_scan: bool,
        options: ScanOptions,
        cancel_token: &CancellationToken,
        report: F,
    ) -> Result<FfiScanResult, EmeraldError>
    where
        F: Fn(FfiProgressInfo) + Sync,
    {
        report(FfiProgressInfo {
            current: 0,
            total: 100,
            message: "Starting scan...".into(),
            percentage: 0.0,
        });

        if cancel_token.is_cancelled() {
            return Err(EmeraldError::InternalError {
                msg: "Scan cancelled".into(),
            });
        }

        report(FfiProgressInfo {
            current: 10,
            total: 100,
            message: "Scanning junk files...".into(),
            percentage: 10.0,
        });

        let cancel_flag = cancel_token.shared();
        let is_cancelled = || cancel_flag.load(std::sync::atomic::Ordering::SeqCst);
        let on_root_complete = |completed: u64, total: u64| {
            let current = 10 + completed.saturating_mul(80) / total.max(1);
            report(FfiProgressInfo {
                current,
                total: 100,
                message: format!("Scanned {completed} of {total} junk locations"),
                percentage: current as f64,
            });
        };
        let control = crate::scanner::ScanControl {
            is_cancelled: &is_cancelled,
            on_root_complete: &on_root_complete,
        };
        let scan_result = Scanner::new().junk_scan_with_control(&options, &control);
        let result = match scan_result {
            Ok(result) => result,
            Err(_) if is_cancelled() => {
                return Err(EmeraldError::InternalError {
                    msg: "Scan cancelled".into(),
                });
            }
            Err(error) => return Err(EmeraldError::from(error)),
        };

        report(FfiProgressInfo {
            current: 95,
            total: 100,
            message: "Processing results...".into(),
            percentage: 95.0,
        });

        if is_cancelled() {
            return Err(EmeraldError::InternalError {
                msg: "Scan cancelled".into(),
            });
        }

        let result = Self::junk_result_to_ffi(result);
        report(FfiProgressInfo {
            current: 100,
            total: 100,
            message: "Scan complete".into(),
            percentage: 100.0,
        });

        Ok(result)
    }

    fn run_smart_scan(
        &self,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<FfiSmartScanResult, EmeraldError> {
        let scan_generation = self.smart_care_sessions.begin_scan();
        let rt = tokio::runtime::Runtime::new().map_err(|e| EmeraldError::InternalError {
            msg: format!("Failed to create async runtime: {e}"),
        })?;

        let scanner = crate::smart_scan::SmartScanner::new();
        let result = rt
            .block_on(scanner.smart_scan(std::sync::Arc::clone(&cancelled), None))
            .map_err(EmeraldError::from)?;

        let speed_recommendations: Vec<FfiSpeedRecommendation> = result
            .speed_diagnosis
            .recommendations
            .iter()
            .map(|r| FfiSpeedRecommendation {
                title: r.task.name().to_string(),
                description: r.reason.clone(),
                priority: format!("{:?}", r.priority),
                action: r.estimated_improvement.clone(),
            })
            .collect();

        let prepared = prepare_smart_care_scan(&result, Instant::now()).map_err(|error| {
            tracing::error!("Smart Care review preparation failed: {error}");
            EmeraldError::ScanFailed {
                msg: "Smart Care could not safely prepare the review; scan again".into(),
            }
        })?;
        let run_token = self.smart_care_sessions.install_for_scan(
            scan_generation,
            prepared.session,
            cancelled.as_ref(),
        )?;

        Ok(FfiSmartScanResult {
            run_token,
            review_items: prepared.review_items,
            follow_up_actions: prepared.follow_up_actions,
            default_selected_logical_bytes: prepared.default_selected_logical_bytes,
            reviewable_logical_bytes: prepared.reviewable_logical_bytes,
            excluded_count: prepared.excluded_count,
            junk_total_space: result.junk_files.total_recoverable_space,
            mail_attachment_count: result.mail_attachments.len() as u64,
            mail_attachment_size: result.mail_attachments.iter().map(|a| a.size).sum(),
            trash_size: result.trash_bins.iter().map(|t| t.size).sum(),
            browser_data_size: result.browser_data.iter().map(|b| b.total_size).sum(),
            threats_found: result.protection.threats.len() as u64,
            files_scanned: result.protection.files_scanned,
            protection_status: match result.protection.status {
                crate::models::protection::ProtectionStatus::Clean => FfiProtectionStatus::Clean,
                crate::models::protection::ProtectionStatus::ThreatsFound(_) => {
                    FfiProtectionStatus::ThreatsFound
                }
                crate::models::protection::ProtectionStatus::ScanIncomplete(_) => {
                    FfiProtectionStatus::Incomplete
                }
            },
            speed_score: result.speed_diagnosis.overall_score as u32,
            speed_recommendations,
            total_apps: result.applications.total_count as u64,
            outdated_apps: result.applications.outdated_apps.len() as u64,
            unused_apps: result.applications.unused_apps.len() as u64,
            updatable_apps: result.applications.updatable_count as u64,
            apps_total_size: result.applications.total_size,
            duplicate_groups: result.my_clutter.duplicate_groups.len() as u64,
            duplicate_wasted: result.my_clutter.duplicate_wasted,
            large_files_count: result.my_clutter.large_files.len() as u64,
            old_files_count: result.my_clutter.old_files.len() as u64,
            similar_image_groups: result.my_clutter.similar_image_groups.len() as u64,
            downloads_items_count: result.my_clutter.downloads_items.len() as u64,
            downloads_size: result.my_clutter.downloads_size,
            total_recoverable: result.total_recoverable,
            scan_duration_ms: result.scan_duration_ms,
            warnings: result.warnings,
        })
    }

    #[cfg(all(test, not(feature = "app-store")))]
    fn scan_threat_paths_controlled(
        &self,
        paths: &[PathBuf],
        budget: crate::protection::scanner::ScanBudget,
        cancel_token: &CancellationToken,
    ) -> Result<FfiProtectionResult, EmeraldError> {
        let cancelled = cancel_token.shared();
        let result = MalwareScanner::new()
            .scan_paths_with_budget_cancel_check(paths, budget, &|| {
                cancelled.load(std::sync::atomic::Ordering::Acquire)
            })
            .map_err(EmeraldError::from)?;
        self.publicize_protection_result(result, &malware_definition_version())
    }

    fn scan_threat_selected_root_controlled(
        &self,
        authority_id: &str,
        depth: ScanDepth,
        cancel_token: &CancellationToken,
    ) -> Result<FfiProtectionResult, EmeraldError> {
        let root = self.resolve_selected_root(authority_id)?;
        let budget = crate::protection::scanner::ScanPlan::for_depth(depth, root.path()).budget;
        let cancelled = cancel_token.shared();
        let result = MalwareScanner::new()
            .scan_paths_with_budget_cancel_check(&[root.path().to_path_buf()], budget, &|| {
                cancelled.load(std::sync::atomic::Ordering::Acquire)
            })
            .map_err(EmeraldError::from)?;
        let current = self.resolve_selected_root(authority_id)?;
        if current.identity() != root.identity() {
            return Err(EmeraldError::PermissionDenied {
                msg: "Selected folder changed while malware scanning".into(),
            });
        }
        self.publicize_selected_root_protection_result(
            result,
            &malware_definition_version(),
            root.identity(),
        )
    }
}

#[cfg(not(feature = "app-store"))]
#[uniffi::export]
impl EmeraldEngine {
    /// Get speed optimization diagnosis for the Direct Distribution edition.
    pub fn diagnose_speed(&self) -> Result<FfiSpeedDiagnosis, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let optimizer = SpeedOptimizer::new();
            let diagnosis = optimizer.diagnose().map_err(EmeraldError::from)?;

            let recommendations: Vec<FfiSpeedRecommendation> = diagnosis
                .recommendations
                .iter()
                .map(|r| FfiSpeedRecommendation {
                    title: r.task.name().to_string(),
                    description: r.reason.clone(),
                    priority: format!("{:?}", r.priority),
                    action: r.estimated_improvement.clone(),
                })
                .collect();

            Ok(FfiSpeedDiagnosis {
                recommendations,
                overall_score: diagnosis.overall_score as u32,
            })
        }))
    }
}

#[uniffi::export]
impl EmeraldEngine {
    /// An engine that keeps its own app-state stores (application owner history and the
    /// exclusion list it lists and edits) in `directory`, an existing folder, instead of
    /// Application Support. The process-wide cleanup check keeps the list `new()` installed.
    #[uniffi::constructor]
    pub fn with_app_state_directory(directory: String) -> Result<Self, EmeraldError> {
        let directory = std::fs::canonicalize(&directory)
            .ok()
            .filter(|path| path.is_dir())
            .ok_or_else(|| EmeraldError::InputUnavailable {
                msg: "The app-state folder is unavailable".into(),
            })?;
        let mut engine = Self::new();
        engine.storage_exclusions = Mutex::new(StorageExclusionStore::with_path(
            directory.join("storage-exclusions-v1.json"),
        ));
        engine.application_owner_history =
            Mutex::new(crate::uninstaller::OwnerHistory::with_store(
                directory.join("application-owners-v1.json"),
                Uninstaller::new()
                    .inventory_roots()
                    .into_iter()
                    .map(|(_, path)| path)
                    .collect(),
            ));
        Ok(engine)
    }

    #[uniffi::constructor]
    pub fn new() -> Self {
        // Unit tests give every engine a fresh list of its own: engines of parallel tests would
        // otherwise queue on one store lock, whose wait is bounded, and a busy list fails a scan.
        #[cfg(test)]
        let storage_exclusions = crate::config::Config::data_dir()
            .ok()
            .and_then(|path| {
                tempfile::Builder::new()
                    .prefix("engine-")
                    .tempdir_in(path)
                    .ok()
            })
            .map(|folder| {
                StorageExclusionStore::with_path(folder.keep().join("storage-exclusions-v1.json"))
            })
            .unwrap_or_else(StorageExclusionStore::unavailable);
        #[cfg(not(test))]
        let storage_exclusions = crate::config::Config::data_dir()
            .map(|path| StorageExclusionStore::with_path(path.join("storage-exclusions-v1.json")))
            .unwrap_or_else(|_| StorageExclusionStore::unavailable());
        // Every mutation, from any feature, checks the same list (tests install their own).
        #[cfg(not(test))]
        if let Ok(path) = crate::config::Config::data_dir() {
            crate::cleaner::user_exclusions::install(std::sync::Arc::new(
                StoreExclusionSource::new(path.join("storage-exclusions-v1.json")),
            ));
        }
        // Unit tests stay isolated unless a test explicitly supplies its store.
        #[cfg(test)]
        let application_owner_history = crate::uninstaller::OwnerHistory::default();
        #[cfg(not(test))]
        let application_owner_history = crate::config::Config::data_dir()
            .map(|path| {
                crate::uninstaller::OwnerHistory::with_store(
                    path.join("application-owners-v1.json"),
                    Uninstaller::new()
                        .inventory_roots()
                        .into_iter()
                        .map(|(_, path)| path)
                        .collect(),
                )
            })
            .unwrap_or_else(|_| crate::uninstaller::OwnerHistory::unavailable());
        Self {
            monitor: Mutex::new(Monitor::new()),
            #[cfg(not(feature = "app-store"))]
            realtime_agent: Mutex::new(PersistentAgentClient::default()),
            cleanup_previews: Mutex::new(HashMap::new()),
            storage_cleanup_previews: Mutex::new(HashMap::new()),
            selected_dev_junk_reviews: Mutex::new(HashMap::new()),
            selected_ai_workspace_reviews: Mutex::new(HashMap::new()),
            selected_mail_reviews: Mutex::new(HashMap::new()),
            selected_preferences_reviews: Mutex::new(HashMap::new()),
            selected_preferences_generation: AtomicU64::new(0),
            selected_related_reviews: Mutex::new(HashMap::new()),
            selected_related_confirmations: Mutex::new(HashMap::new()),
            space_lens_cleanup_capabilities: Mutex::new(()),
            space_lens_reviews: Mutex::new(HashMap::new()),
            space_lens_tree: Mutex::new(None),
            space_lens_tree_budget: AtomicUsize::new(Self::SPACE_LENS_TREE_NODES),
            storage_exclusions: Mutex::new(storage_exclusions),
            #[cfg(test)]
            storage_walks: AtomicUsize::new(0),
            #[cfg(test)]
            item_action_before_final_recheck: Mutex::new(None),
            #[cfg(test)]
            selected_storage_before_progress_guard: Mutex::new(None),
            duplicate_preview: Mutex::new(None),
            similar_image_preview: Mutex::new(None),
            app_lifecycle_previews: Mutex::new(HashMap::new()),
            installed_app_inventory: Mutex::new(HashMap::new()),
            application_owner_history: Mutex::new(application_owner_history),
            installed_app_inventory_revision: AtomicU64::new(0),
            selected_related_generation: AtomicU64::new(0),
            update_capabilities: Mutex::new(HashMap::new()),
            threat_deletion_previews: Mutex::new(HashMap::new()),
            quarantine_review_previews: Mutex::new(HashMap::new()),
            #[cfg(not(feature = "app-store"))]
            shred_capabilities: Mutex::new(HashMap::new()),
            selected_roots: Mutex::new(SelectedRootRegistry::default()),
            smart_care_sessions: SmartCareSessionStore::default(),
        }
    }

    /// Register a folder URL only while Swift holds its security scope. The
    /// returned random authority is engine-owned and contains no path.
    pub fn register_selected_root(
        &self,
        scoped_path: String,
    ) -> Result<FfiSelectedRootAuthority, EmeraldError> {
        let registration = self
            .selected_roots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .register(Path::new(&scoped_path))
            .map_err(Self::selected_root_error)?;
        Ok(FfiSelectedRootAuthority {
            authority_id: registration.authority_id,
            safe_label: registration.safe_label,
            is_read_only: registration.is_read_only,
        })
    }

    /// Revoke a short-lived selected-root authority. Unknown, expired, and
    /// already-revoked IDs return false without revealing registry state.
    pub fn revoke_selected_root(&self, authority_id: String) -> bool {
        self.selected_roots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .revoke(&authority_id)
    }

    /// Objects a cleanup left in a private stage because putting them back was not safe,
    /// newest first, until the user marks them as handled. Survives restarts.
    pub fn cleanup_recovery_records(&self) -> Vec<crate::ffi::types::FfiCleanupRecovery> {
        crate::cleaner::recovery_ledger::unresolved()
            .into_iter()
            .take(100)
            .map(|record| crate::ffi::types::FfiCleanupRecovery {
                id: record.id,
                original_path: record.original_path.display().to_string(),
                recovery_path: record.recovery_path.display().to_string(),
                recorded_at: record.recorded_at,
            })
            .collect()
    }

    /// Hides a recovery record after the user handled it; nothing on disk changes.
    pub fn resolve_cleanup_recovery(&self, id: String) -> bool {
        crate::cleaner::recovery_ledger::resolve(&id)
    }

    pub fn describe_threat_findings_selected_root(
        &self,
        authority_id: String,
        finding_ids: Vec<String>,
    ) -> Result<Vec<FfiProtectionItemDisplay>, EmeraldError> {
        let root = self.resolve_selected_root(&authority_id)?;
        let previews = self
            .threat_deletion_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut seen = HashSet::new();
        let mut displays = Vec::new();
        for finding_id in finding_ids
            .into_iter()
            .take(Self::MAX_THREAT_DELETION_PREVIEWS)
        {
            if !seen.insert(finding_id.clone()) {
                continue;
            }
            let Some(stored) = previews.get(&finding_id) else {
                continue;
            };
            if stored.captured_at.elapsed() > Self::THREAT_DELETION_PREVIEW_TTL {
                continue;
            }
            if stored.root_identity.as_ref() != Some(root.identity()) {
                continue;
            }
            if let Some(display) =
                protection_item_display(finding_id, stored.preview.original_path())
            {
                displays.push(display);
            }
        }
        Ok(displays)
    }

    pub fn describe_quarantined_items(
        &self,
        item_ids: Vec<String>,
    ) -> Vec<FfiProtectionItemDisplay> {
        let previews = self
            .quarantine_review_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut seen = HashSet::new();
        let mut displays = Vec::new();
        for item_id in item_ids
            .into_iter()
            .take(Self::MAX_QUARANTINE_REVIEW_PREVIEWS)
        {
            if !seen.insert(item_id.clone()) {
                continue;
            }
            let Some(stored) = previews.get(&item_id) else {
                continue;
            };
            if stored.captured_at.elapsed() > Self::QUARANTINE_REVIEW_PREVIEW_TTL {
                continue;
            }
            if let Some(display) = protection_item_display(item_id, stored.preview.original_path())
            {
                displays.push(display);
            }
        }
        displays
    }

    /// Consume one reviewed Smart Care session and execute only its submitted
    /// opaque review IDs. The matching session is consumed before validation.
    pub fn run_smart_care_with_progress(
        &self,
        request: FfiSmartCareRunRequest,
        callback: Box<dyn FfiSmartCareProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSmartCareRunResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let progress = BoundedProgressSender::new_smart_care(callback);
            let activity_log = crate::activity::ActivityLog::new();
            let context = SmartCareRunContext::production(&activity_log);
            run_smart_care_request_with_context(
                &self.smart_care_sessions,
                request,
                &context,
                cancel_token,
                |update| progress.send_smart_care(update),
            )
        }))
    }

    /// Revoke an unconfirmed app lifecycle preview. Tokens are opaque and
    /// one-shot; revoking an unknown or already consumed token returns false.
    pub fn revoke_app_lifecycle_preview(&self, token: String) -> bool {
        let mut previews = self
            .app_lifecycle_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self::sweep_app_lifecycle_previews(&mut previews);
        previews.remove(&token).is_some()
    }

    /// Revoke scan-bound malware previews when a confirmation is dismissed.
    /// Every supplied opaque finding ID is handled explicitly; unknown or already-consumed
    /// previews simply do not contribute to the returned count.
    pub fn revoke_threat_remediation_previews(&self, finding_ids: Vec<String>) -> u64 {
        let mut previews = self
            .threat_deletion_previews
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        previews
            .retain(|_, stored| stored.captured_at.elapsed() <= Self::THREAT_DELETION_PREVIEW_TTL);
        finding_ids
            .into_iter()
            .filter(|path| previews.remove(path).is_some())
            .count() as u64
    }

    pub fn deletion_policy(&self, feature: FfiFeature) -> FfiDeletionPolicy {
        let policy = crate::cleaner::deletion_policy(feature.cleanup_feature());
        FfiDeletionPolicy {
            default_mode: policy.default_mode.into(),
            allowed_modes: policy
                .allowed_modes
                .iter()
                .copied()
                .map(FfiDeletionMode::from)
                .collect(),
            requires_explicit_selection: policy.requires_explicit_selection,
            requires_destructive_confirmation: policy.requires_destructive_confirmation,
        }
    }

    /// Get current system information (CPU, RAM, disk, battery)
    pub fn get_system_info(&self) -> Result<FfiSystemInfo, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let mut monitor = self.monitor.lock().unwrap_or_else(|poisoned| {
                tracing::error!("Monitor lock was poisoned, recovering inner value");
                poisoned.into_inner()
            });
            let info = monitor.system_info();
            FfiSystemInfo::try_from(info)
        }))
    }

    /// Scan for junk files
    pub fn scan_junk(&self, full_scan: bool) -> Result<FfiScanResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let mut result = Self::scan_junk_with_options(full_scan, ScanOptions::default())?;
            self.install_system_junk_cleanup_preview(&mut result.junk_files)?;
            Ok(result)
        }))
    }

    /// Review only `Caches` and `Logs` inside one user-selected Library
    /// directory. The result contains opaque candidates and typed coverage;
    /// raw paths never cross the App Store boundary.
    pub fn scan_system_junk_selected_root(
        &self,
        authority_id: String,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSystemJunkReview, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let progress = BoundedProgressSender::new(callback);
            let budget = crate::scanner::system_junk::SelectedSystemJunkBudget::default();
            progress.send(FfiProgressInfo {
                current: 0,
                total: budget.max_entries(),
                message: "Reviewing selected Library caches and logs".into(),
                percentage: 0.0,
            });
            let review = self.scan_system_junk_selected_root_with_observer(
                &authority_id,
                cancel_token,
                |event| {
                    let percentage =
                        (event.reviewed_entries as f64 / budget.max_entries().max(1) as f64 * 99.0)
                            .min(99.0);
                    progress.send(FfiProgressInfo {
                        current: event.reviewed_entries,
                        total: budget.max_entries(),
                        message: "Reviewing selected Library caches and logs".into(),
                        percentage,
                    });
                },
                || {},
            )?;
            let completed = review.coverage.terminal != FfiScanTerminal::Cancelled;
            progress.send(FfiProgressInfo {
                current: review.coverage.reviewed_entries,
                total: budget.max_entries(),
                message: if completed {
                    "System Junk review complete"
                } else {
                    "System Junk review cancelled"
                }
                .into(),
                percentage: if completed { 100.0 } else { 0.0 },
            });
            Ok(review)
        }))
    }

    /// Delete specified files
    ///
    /// All paths are validated against allowed user directories before deletion.
    /// Paths outside the user's home directory or in protected system locations
    /// are rejected at the FFI boundary.
    pub fn cleanup(
        &self,
        file_paths: Vec<String>,
        options: FfiCleanupOptions,
        feature: FfiFeature,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        if matches!(
            feature,
            FfiFeature::LargeOldFilesClean
                | FfiFeature::SpaceLensDelete
                | FfiFeature::SimilarImagesClean
                | FfiFeature::DownloadsClean
        ) || (cfg!(feature = "app-store") && feature == FfiFeature::ScreenshotsClean)
        {
            return Err(EmeraldError::PermissionDenied {
                msg: "Cleanup requires opaque candidates from a fresh selected-root scan".into(),
            });
        }
        self.execute_cleanup_paths(file_paths, options, feature)
    }

    /// Consume one exact Space Lens review and move only the explicitly
    /// selected opaque candidates to Trash.
    pub fn cleanup_space_lens_selection(
        &self,
        authority_id: String,
        review_id: String,
        candidate_ids: Vec<String>,
        options: FfiCleanupOptions,
    ) -> Result<FfiStorageCleanupResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            self.cleanup_space_lens_selection_inner(authority_id, review_id, candidate_ids, options)
        }))
    }

    /// Consume one selected-root System Junk review and move the selected
    /// opaque candidates to Trash with cooperative between-file cancellation.
    /// `candidate_ids` are deleted at once; `trash_candidate_ids` ("Check first") go to the Trash.
    pub fn cleanup_system_junk_selected_root(
        &self,
        authority_id: String,
        candidate_ids: Vec<String>,
        trash_candidate_ids: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        Self::redact_system_junk_cleanup_execution(super::safe_call(AssertUnwindSafe(|| {
            self.cleanup_system_junk_selected_root_inner(
                authority_id,
                candidate_ids,
                trash_candidate_ids,
                None,
                callback,
                cancel_token,
            )
        })))
    }

    /// Consume opaque Storage candidates bound to one selected-root authority.
    /// Raw paths never cross this public boundary.
    pub fn cleanup_selected_storage(
        &self,
        authority_id: String,
        candidate_ids: Vec<String>,
        options: FfiCleanupOptions,
        feature: FfiFeature,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        if !matches!(
            feature,
            FfiFeature::LargeOldFilesClean
                | FfiFeature::SpaceLensDelete
                | FfiFeature::DownloadsClean
                | FfiFeature::ScreenshotsClean
                | FfiFeature::SystemJunkClean
        ) {
            return Err(EmeraldError::PermissionDenied {
                msg: "Selected Storage cleanup rejects this feature".into(),
            });
        }
        if feature == FfiFeature::SpaceLensDelete {
            let _current_root = self.resolve_selected_root(&authority_id)?;
            return Err(EmeraldError::PermissionDenied {
                msg: "Space Lens cleanup requires its exact review-bound endpoint".into(),
            });
        }
        let (root_lease, paths, stored_preview) =
            self.consume_selected_storage_selection(&authority_id, candidate_ids, feature)?;
        let paths = paths.concat();
        // Fail closed whatever the scan recorded: Large & Old never removes a file an app uses.
        if feature == FfiFeature::LargeOldFilesClean
            && paths.iter().any(|path| {
                let path = Path::new(path);
                Self::in_app_managed_area(path)
                    && !crate::scanner::large_files::in_model_store(path)
            })
        {
            return Err(EmeraldError::PermissionDenied {
                msg: "Files under a Library folder are used by apps and are never removed here"
                    .into(),
            });
        }
        let result = self.execute_cleanup_paths_with_consumed_preview(
            paths,
            options,
            feature,
            Some(stored_preview),
        );
        drop(root_lease);
        if matches!(
            feature,
            FfiFeature::DownloadsClean | FfiFeature::ScreenshotsClean
        ) {
            return Self::redact_selected_downloads_cleanup(result);
        }
        if feature == FfiFeature::SystemJunkClean {
            return Self::redact_selected_system_junk_cleanup(result);
        }
        result
    }

    /// Scan only the actively authorized user-selected folder. The public
    /// result contains opaque finding IDs and no filesystem path.
    pub fn scan_threats_selected_root(
        &self,
        authority_id: String,
        depth: FfiScanDepth,
        cancel_token: &CancellationToken,
    ) -> Result<FfiProtectionResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            self.scan_threat_selected_root_controlled(
                &authority_id,
                ScanDepth::from(depth),
                cancel_token,
            )
        }))
    }

    /// List startup/login items
    pub fn list_startup_items(&self) -> Result<Vec<FfiStartupItem>, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let manager = StartupManager::new();
            let items = manager.list_startup_items().map_err(EmeraldError::from)?;

            Ok(items
                .into_iter()
                .map(|item| FfiStartupItem {
                    name: item.name.clone(),
                    path: item.path.display().to_string(),
                    item_type: format!("{:?}", item.item_type),
                    enabled: item.enabled,
                })
                .collect())
        }))
    }

    /// Get optimization tips and recommendations
    pub fn get_tips(&self) -> Result<Vec<FfiTip>, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let engine = TipsEngine::new();
            let report = engine.generate_tips().map_err(EmeraldError::from)?;

            Ok(report
                .tips
                .into_iter()
                .map(|tip| FfiTip {
                    category: tip.category.name().to_string(),
                    title: tip.title.clone(),
                    description: tip.description.clone(),
                    priority: format!("{:?}", tip.priority),
                    action: Some(tip.action.clone()),
                })
                .collect())
        }))
    }

    /// Get optimization tips plus the overall health score (0–100). Unlike
    /// [`Self::get_tips`], this preserves `TipsReport::health_score` for the
    /// GUI's hero gauge. Same per-tip mapping as `get_tips`.
    pub fn get_tips_report(&self) -> Result<FfiTipsReport, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let engine = TipsEngine::new();
            let report = engine.generate_tips().map_err(EmeraldError::from)?;

            let tips = report
                .tips
                .into_iter()
                .map(|tip| FfiTip {
                    category: tip.category.name().to_string(),
                    title: tip.title.clone(),
                    description: tip.description.clone(),
                    priority: format!("{:?}", tip.priority),
                    action: Some(tip.action.clone()),
                })
                .collect();

            Ok(FfiTipsReport {
                tips,
                health_score: u32::from(report.health_score),
            })
        }))
    }

    /// List installed applications
    pub fn list_installed_apps(&self) -> Result<Vec<FfiInstalledApp>, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let uninstaller = Uninstaller::new();
            let apps = uninstaller
                .list_installed_apps()
                .map_err(|error| Self::redact_application_error(EmeraldError::from(error)))?;

            self.publicize_installed_apps(apps)
        }))
    }

    /// Read-only inventory with explicit coverage. Retains readable entries on
    /// partial access; no result establishes global absence or authorizes cleanup.
    pub fn scan_application_inventory(
        &self,
    ) -> Result<FfiApplicationInventoryResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            // Serialize capture + publication of owner observations. An older
            // filesystem report must not overwrite a newer presence decision.
            let mut history = self
                .application_owner_history
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.publicize_application_inventory_with_history(
                Uninstaller::new().inventory_report(),
                &mut history,
            )
        }))
    }

    /// Reveal one inventory-owned application only after its opaque ID resolves
    /// to the exact directory object captured by the latest inventory. The raw
    /// path exists only for the immediate native callback and is never returned.
    pub fn dispatch_installed_app_finder_handoff(
        &self,
        inventory_id: String,
        callback: Box<dyn FfiStorageItemActionCallback>,
    ) -> Result<FfiStorageItemActionResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            if !Self::is_storage_opaque_id(&inventory_id) {
                return Ok(Self::storage_item_action_rejected(
                    FfiStorageItemActionReason::InputUnavailable,
                ));
            }
            let (_, validated_path, expected_identity) =
                match self.installed_app_inventory_target(&inventory_id) {
                    Ok(target) => target,
                    Err(reason) => return Ok(Self::storage_item_action_rejected(reason)),
                };

            let canonical =
                match Self::validate_installed_app_path(&validated_path, &expected_identity) {
                    Ok(canonical) => canonical,
                    Err(reason) => return Ok(Self::storage_item_action_rejected(reason)),
                };

            let accepted = std::panic::catch_unwind(AssertUnwindSafe(|| {
                callback.dispatch(
                    FfiStorageItemAction::RevealInFinder,
                    canonical.display().to_string(),
                )
            }))
            .unwrap_or(false);
            Ok(if accepted {
                Self::storage_item_action_result(
                    FfiStorageItemActionTerminal::Dispatched,
                    FfiStorageItemActionReason::NotApplicable,
                )
            } else {
                Self::storage_item_action_rejected(
                    FfiStorageItemActionReason::NativeDispatchRejected,
                )
            })
        }))
    }

    /// Load icon bytes through the trusted native boundary for the same exact
    /// inventory object used by Finder handoff. Public inventory stays path-free.
    pub fn load_installed_app_icon(
        &self,
        inventory_id: String,
        callback: Box<dyn FfiInstalledAppIconCallback>,
    ) -> Result<Vec<u8>, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            if !Self::is_storage_opaque_id(&inventory_id) {
                return Err(EmeraldError::InputUnavailable {
                    msg: "Invalid application inventory ID".into(),
                });
            }
            let (_, validated_path, expected_identity) = self
                .installed_app_inventory_target(&inventory_id)
                .map_err(Self::installed_app_icon_error)?;
            let canonical = Self::validate_installed_app_path(&validated_path, &expected_identity)
                .map_err(Self::installed_app_icon_error)?;
            let bytes = std::panic::catch_unwind(AssertUnwindSafe(|| {
                callback.load_icon(canonical.display().to_string())
            }))
            .map_err(|_| EmeraldError::InputUnavailable {
                msg: "Application icon could not be loaded".into(),
            })?;
            Self::validate_installed_app_path(&validated_path, &expected_identity)
                .map_err(Self::installed_app_icon_error)?;
            if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
                return Err(EmeraldError::InputUnavailable {
                    msg: "Application icon unavailable".into(),
                });
            }
            Ok(bytes)
        }))
    }

    /// Bundle IDs of apps not opened within the Smart Care unused-threshold
    /// window (`UNUSED_THRESHOLD_DAYS`, currently 180 days).
    ///
    /// Returned as a flat `Vec<String>` so the GUI can drop it into a
    /// `Set<String>` and filter the existing `list_installed_apps()` result
    /// without a parallel-record refactor of `FfiInstalledApp`. Apps with no
    /// Spotlight record (never opened, indexer disabled) are intentionally
    /// excluded — _new_ is not _abandoned_.
    pub fn unused_app_bundle_ids(&self) -> Result<Vec<String>, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let uninstaller = Uninstaller::new();
            let apps = uninstaller
                .list_installed_apps()
                .map_err(|error| Self::redact_application_error(EmeraldError::from(error)))?;

            let paths: Vec<PathBuf> = apps.iter().map(|a| a.path.clone()).collect();
            let usage = crate::applications::usage::UsageProbe::batch(&paths);

            Ok(apps
                .into_iter()
                .filter(|app| {
                    matches!(
                        usage.get(&app.path).copied().flatten(),
                        Some(d) if d >= crate::smart_scan::UNUSED_THRESHOLD_DAYS
                    )
                })
                .map(|app| app.bundle_id)
                .collect())
        }))
    }

    /// Classify every installed app for the uninstaller's Vendor / Unused /
    /// Unsigned filters.
    ///
    /// Returns one [`FfiAppClassification`] per app, keyed by `bundle_id`, so
    /// the GUI joins it against `list_installed_apps()`. Each entry runs one
    /// `codesign -dvv` plus a Spotlight last-used probe (both in parallel) —
    /// read-only, mutates nothing.
    pub fn classify_apps(&self) -> Result<Vec<FfiAppClassification>, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let uninstaller = Uninstaller::new();
            let classified = uninstaller
                .classify_apps()
                .map_err(|error| Self::redact_application_error(EmeraldError::from(error)))?;

            Ok(classified
                .into_iter()
                .map(|c| FfiAppClassification {
                    bundle_id: c.metadata.bundle_id,
                    vendor: c.metadata.vendor.unwrap_or_default(),
                    signature: c.metadata.signature.id().to_string(),
                    is_untrusted: c.metadata.signature.is_untrusted(),
                    days_since_used: c.metadata.days_since_used,
                    is_unused: c.metadata.is_unused,
                })
                .collect())
        }))
    }

    /// Scan trash bins
    pub fn scan_trash(&self) -> Result<Vec<FfiTrashBin>, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let cleaner = TrashCleaner::new();
            let bins = cleaner.scan_trash_bins().map_err(EmeraldError::from)?;

            Ok(bins
                .iter()
                .map(|bin| FfiTrashBin {
                    path: bin.path.display().to_string(),
                    size: bin.size,
                    file_count: bin.file_count as u64,
                })
                .collect())
        }))
    }

    /// Empty all trash bins
    pub fn empty_trash(&self) -> Result<FfiCleanupResult, EmeraldError> {
        Self::require_legacy_cleanup_authority(FfiFeature::EmptyTrash)?;
        super::safe_call(AssertUnwindSafe(|| {
            let cleaner = TrashCleaner::new();
            let bins = cleaner.scan_trash_bins().map_err(EmeraldError::from)?;
            let result = cleaner
                .empty_trash_with_result(&bins)
                .map_err(EmeraldError::from)?;
            record_cleanup_for_feature_to(
                &crate::activity::ActivityLog::new(),
                FfiFeature::EmptyTrash,
                &result,
            );
            Ok(Self::ffi_cleanup_result(
                result,
                crate::cleaner::MutationOperation::PermanentDelete,
                false,
            ))
        }))
    }

    // ─────────────────────────────────────────
    // Privacy module
    // ─────────────────────────────────────────

    /// Scan all installed browsers for privacy-sensitive data
    pub fn scan_browsers(&self) -> Result<Vec<FfiBrowserData>, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let cleaner = PrivacyCleaner::new().map_err(EmeraldError::from)?;
            let browsers = cleaner.scan_browsers().map_err(EmeraldError::from)?;
            Ok(browsers
                .into_iter()
                .map(|b| FfiBrowserData {
                    browser_name: b.browser.name().to_string(),
                    total_size: b.total_size,
                    is_installed: b.is_installed,
                    data_paths: b
                        .data_paths
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect(),
                    human_readable_size: b.human_readable_size(),
                })
                .collect())
        }))
    }

    /// Clean privacy data for a specific browser (default options: a
    /// running browser short-circuits to `BlockedByRunning` — the GUI is
    /// expected to prompt the user and then re-call
    /// [`Self::clean_browser_with_options`] with `quit_if_running=true`).
    pub fn clean_browser(
        &self,
        browser: FfiBrowser,
    ) -> Result<FfiPrivacyCleanResult, EmeraldError> {
        Self::require_legacy_cleanup_authority(FfiFeature::BrowserPrivacyClean)?;
        super::safe_call(AssertUnwindSafe(|| {
            let cleaner = PrivacyCleaner::new().map_err(EmeraldError::from)?;
            let result = cleaner.clean_browser(browser.to_internal());
            Ok(convert_privacy_result(result))
        }))
    }

    /// Clean privacy data with explicit Quit-and-retry options.
    ///
    /// When `opts.quit_if_running == true`, the cleaner will send a
    /// graceful Quit AppleEvent and poll for exit; on timeout the result
    /// carries `status == QuitFailed`. When `false`, the legacy
    /// `clean_browser` behavior applies.
    pub fn clean_browser_with_options(
        &self,
        browser: FfiBrowser,
        opts: FfiPrivacyCleanOptions,
    ) -> Result<FfiPrivacyCleanResult, EmeraldError> {
        Self::require_legacy_cleanup_authority(FfiFeature::BrowserPrivacyClean)?;
        super::safe_call(AssertUnwindSafe(|| {
            let cleaner = PrivacyCleaner::new().map_err(EmeraldError::from)?;
            let internal_opts = crate::privacy::PrivacyCleanOptions {
                quit_if_running: opts.quit_if_running,
                wait_after_quit_ms: opts.wait_after_quit_ms,
            };
            let result = cleaner.clean_browser_with_options(browser.to_internal(), &internal_opts);
            let ffi = convert_privacy_result(result);
            crate::activity::record(
                crate::activity::ActivityKind::BrowserPrivacy,
                format!("{} privacy", ffi.browser_name),
                ffi.bytes_freed,
                ffi.paths_deleted,
            );
            Ok(ffi)
        }))
    }

    /// Cheap check — is this browser currently running?
    ///
    /// The GUI calls this before showing Privacy → Clean so it can
    /// preemptively render the Quit-and-retry confirmation dialog,
    /// matching what CleanMyMac does. Never panics; any probe failure
    /// returns `false` (conservative: don't falsely block the clean).
    pub fn is_browser_running_for_clean(&self, browser: FfiBrowser) -> bool {
        super::safe_call_or(
            false,
            AssertUnwindSafe(|| match PrivacyCleaner::new() {
                Ok(c) => c.is_browser_running(browser.to_internal()),
                Err(_) => false,
            }),
        )
    }

    /// Send a graceful Quit AppleEvent to the browser. The AppleScript is
    /// fire-and-forget; callers should wait via
    /// [`Self::is_browser_running_for_clean`] or simply re-invoke
    /// [`Self::clean_browser_with_options`] with `quit_if_running=true`
    /// (which handles the polling internally).
    pub fn quit_browser_for_clean(&self, browser: FfiBrowser) -> Result<(), EmeraldError> {
        Self::require_legacy_cleanup_authority(FfiFeature::BrowserPrivacyClean)?;
        super::safe_call(AssertUnwindSafe(|| {
            let cleaner = PrivacyCleaner::new().map_err(EmeraldError::from)?;
            cleaner
                .quit_browser(browser.to_internal())
                .map_err(EmeraldError::from)
        }))
    }
}

// ─── Cloud module ──────────────────────────
// Automatic Home discovery has no selected-root authority or typed denial.
#[cfg_attr(not(feature = "app-store"), uniffi::export)]
impl EmeraldEngine {
    /// Detect installed cloud storage providers (Direct Distribution only).
    pub fn detect_cloud_providers(&self) -> Vec<FfiCloudProvider> {
        super::safe_call_or(
            vec![],
            AssertUnwindSafe(|| {
                let scanner = CloudScanner::new();
                scanner
                    .detect_providers()
                    .into_iter()
                    .map(|(provider, path)| FfiCloudProvider {
                        name: provider.display_name().to_string(),
                        root_path: path.display().to_string(),
                    })
                    .collect()
            }),
        )
    }
}

#[uniffi::export]
impl EmeraldEngine {
    /// Scan all cloud storage for cleanup opportunities
    pub fn scan_cloud(&self) -> Result<FfiCloudScanResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let scanner = CloudScanner::new();
            let result = scanner.scan_all().map_err(EmeraldError::from)?;
            Ok(FfiCloudScanResult {
                providers: result
                    .providers
                    .iter()
                    .map(|p| FfiCloudProviderSummary {
                        provider: p.provider.display_name().to_string(),
                        root_path: p.root_path.display().to_string(),
                        total_files: p.total_files as u64,
                        total_size: p.total_size,
                        evictable_files: p.evictable_files as u64,
                        evictable_size: p.evictable_size,
                        large_files: p
                            .large_files
                            .iter()
                            .map(|f| FfiCloudFile {
                                path: f.path.display().to_string(),
                                size: f.size,
                                provider: f.provider.display_name().to_string(),
                                is_evictable: f.is_evictable,
                                sync_state: format!("{:?}", f.sync_state).to_lowercase(),
                                age_days: f.age_days,
                            })
                            .collect(),
                        old_files: p
                            .old_files
                            .iter()
                            .map(|f| FfiCloudFile {
                                path: f.path.display().to_string(),
                                size: f.size,
                                provider: f.provider.display_name().to_string(),
                                is_evictable: f.is_evictable,
                                sync_state: format!("{:?}", f.sync_state).to_lowercase(),
                                age_days: f.age_days,
                            })
                            .collect(),
                    })
                    .collect(),
                total_cloud_size: result.total_cloud_size,
                total_evictable_size: result.total_evictable_size,
                total_large_files: result.total_large_files as u64,
                total_old_files: result.total_old_files as u64,
                scan_duration_ms: result.scan_duration_ms,
            })
        }))
    }

    /// Evict iCloud files to free local disk space
    ///
    /// Validates that all paths are under the user's iCloud directory
    /// before eviction to prevent unauthorized file operations.
    pub fn evict_icloud_files(&self, paths: Vec<String>) -> FfiCloudEvictResult {
        if let Err(e) = Self::require_legacy_cleanup_authority(FfiFeature::CloudEvict) {
            return FfiCloudEvictResult {
                files_evicted: 0,
                bytes_freed: 0,
                errors: vec![e.to_string()],
                duration_ms: 0,
            };
        }
        super::safe_call_or(
            FfiCloudEvictResult {
                files_evicted: 0,
                bytes_freed: 0,
                errors: vec!["Internal panic".into()],
                duration_ms: 0,
            },
            AssertUnwindSafe(|| {
                let result = evict_icloud_requests(&CloudScanner::new(), paths);
                crate::activity::record(
                    crate::activity::ActivityKind::CloudEvict,
                    "iCloud Evict",
                    result.bytes_freed,
                    result.files_evicted,
                );
                result
            }),
        )
    }

    // ─────────────────────────────────────────
    // Extensions module
    // ─────────────────────────────────────────

    /// Scan all macOS extensions (Safari, Spotlight, QuickLook, etc.)
    pub fn scan_extensions(&self) -> Result<FfiExtensionsScanResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let manager = ExtensionsManager::new();
            let result = manager.scan_all().map_err(EmeraldError::from)?;
            Ok(FfiExtensionsScanResult {
                extensions: result
                    .extensions
                    .iter()
                    .map(|e| FfiExtensionInfo {
                        name: e.name.clone(),
                        bundle_id: e.bundle_id.clone().unwrap_or_default(),
                        version: e.version.clone().unwrap_or_default(),
                        category: e.category.display_name().to_string(),
                        path: e.path.display().to_string(),
                        size: e.size,
                        is_system: e.is_system,
                    })
                    .collect(),
                total_count: result.total_count as u64,
                total_size: result.total_size,
                category_counts: result
                    .category_counts
                    .iter()
                    .map(|(cat, count)| FfiCategoryCount {
                        category: cat.clone(),
                        count: *count as u64,
                    })
                    .collect(),
            })
        }))
    }

    /// Remove a user-installed extension by path
    pub fn remove_extension(&self, extension_path: String) -> Result<(), EmeraldError> {
        Self::require_legacy_cleanup_authority(FfiFeature::ExtensionRemove)?;
        super::safe_call(AssertUnwindSafe(|| {
            let manager = ExtensionsManager::new();
            let result = manager.scan_all().map_err(EmeraldError::from)?;
            let ext = result
                .extensions
                .iter()
                .find(|e| e.path.display().to_string() == extension_path)
                .ok_or_else(|| EmeraldError::NotFound {
                    msg: format!("Extension not found: {extension_path}"),
                })?;
            if ext.is_system {
                return Err(EmeraldError::PermissionDenied {
                    msg: "Cannot remove system extensions".into(),
                });
            }
            manager.remove_extension(ext).map_err(EmeraldError::from)
        }))
    }

    // ─────────────────────────────────────────
    // Updater module
    // ─────────────────────────────────────────

    /// Check for available app updates (Homebrew, MAS, Sparkle)
    pub fn check_updates(
        &self,
        check_brew: bool,
        check_mas: bool,
        check_sparkle: bool,
    ) -> FfiUpdateCheckResult {
        super::safe_call_or(
            FfiUpdateCheckResult {
                updatable_apps: vec![],
                total_checked: 0,
                brew_cask_outdated: 0,
                mas_outdated: 0,
                sparkle_capable: 0,
                os_update_status: FfiOsUpdateStatus::Unknown,
                os_update_version: String::new(),
                os_update_requires_restart: false,
                scan_duration_ms: 0,
            },
            AssertUnwindSafe(|| {
                let updater = Updater::new();
                let result = updater.check_updates(check_brew, check_mas, check_sparkle);
                let updatable_apps = self
                    .publicize_update_apps(result.updatable_apps)
                    .unwrap_or_default();
                let (os_update_status, os_update_version, os_update_requires_restart) =
                    Self::ffi_os_update_status(&result.os_update);
                FfiUpdateCheckResult {
                    updatable_apps,
                    total_checked: result.total_checked as u64,
                    brew_cask_outdated: result.brew_cask_outdated as u64,
                    mas_outdated: result.mas_outdated as u64,
                    sparkle_capable: result.sparkle_capable as u64,
                    os_update_status,
                    os_update_version,
                    os_update_requires_restart,
                    scan_duration_ms: result.scan_duration_ms,
                }
            }),
        )
    }

    /// Open the official macOS Software Update pane. This never installs an
    /// OS update and accepts no caller-selected command or URL.
    pub fn handoff_os_update(&self) -> FfiAppUpdateResult {
        let outcome = Updater::new().handoff_os_update();
        Self::ffi_update_outcome(
            String::new(),
            "macOS".into(),
            "System Settings".into(),
            outcome,
        )
    }

    /// Open the fixed official App Store UI. This is not paid execution and
    /// never reports an application as installed.
    pub fn handoff_mac_app_store(&self) -> FfiAppUpdateResult {
        let outcome = Updater::new().handoff_mac_app_store();
        Self::ffi_update_outcome(
            String::new(),
            "App Store-managed apps".into(),
            "Mac App Store".into(),
            outcome,
        )
    }
}

// Direct package execution and launchd scheduling remain available to the
// internal core for the separately preserved Pro edition, but are deliberately
// outside the App Store UniFFI export block.
impl EmeraldEngine {
    /// Atomically consume and update the exact reviewed opaque IDs.
    pub fn update_all_apps(&self, update_ids: Vec<String>) -> FfiBatchUpdateResult {
        Self::safe_update_batch_call(&update_ids, || {
            let start = Instant::now();
            let consumed = match self.consume_update_capabilities(&update_ids) {
                Ok(consumed) => consumed,
                Err(_) => {
                    return Self::invalid_update_batch(&update_ids, start.elapsed());
                }
            };
            let updater = Updater::new();
            let results = consumed
                .into_iter()
                .map(|(id, app)| Self::ffi_app_update_result(id, updater.update_app(&app)))
                .collect();
            Self::normalize_update_batch_results(&update_ids, results, start.elapsed())
        })
    }

    /// Consume one opaque update ID captured by `check_updates`.
    pub fn update_single_app(
        &self,
        update_id: String,
        _update_source: String,
    ) -> FfiAppUpdateResult {
        super::safe_call_or(
            Self::ffi_update_outcome(
                update_id.clone(),
                String::new(),
                String::new(),
                crate::updater::UpdateOutcome::Failed {
                    reason: crate::updater::UpdateFailureReason::ProviderUnavailable,
                },
            ),
            AssertUnwindSafe(|| {
                let updater = Updater::new();
                if let Ok(app) = self.consume_update_capability(&update_id) {
                    let result = updater.update_app(&app);
                    Self::ffi_app_update_result(update_id.clone(), result)
                } else {
                    Self::ffi_update_outcome(
                        update_id.clone(),
                        String::new(),
                        String::new(),
                        crate::updater::UpdateOutcome::Failed {
                            reason: crate::updater::UpdateFailureReason::InvalidProviderAuthority,
                        },
                    )
                }
            }),
        )
    }

    /// Update a single app with the running-app guard and optional cancellation.
    ///
    /// When `skip_if_running` is `true` and the target app is live,
    /// returns `UpdateOutcome::Skipped { reason: "<name> is currently
    /// running" }` — the caller (GUI) should prompt the user to quit
    /// the app and retry with the flag cleared.
    ///
    /// `cancel_token` participates in the shared cancel contract used
    /// by [`Self::update_all_apps_cancellable`] — for a single-app
    /// update it is checked once up front.
    pub fn update_single_app_with_options(
        &self,
        update_id: String,
        _update_source: String,
        _skip_if_running: bool,
        cancel_token: &CancellationToken,
    ) -> FfiAppUpdateResult {
        super::safe_call_or(
            Self::ffi_update_outcome(
                update_id.clone(),
                String::new(),
                String::new(),
                crate::updater::UpdateOutcome::Failed {
                    reason: crate::updater::UpdateFailureReason::ProviderUnavailable,
                },
            ),
            AssertUnwindSafe(|| {
                if cancel_token.is_cancelled() {
                    return Self::ffi_update_outcome(
                        update_id.clone(),
                        String::new(),
                        String::new(),
                        crate::updater::UpdateOutcome::Skipped {
                            reason: crate::updater::UpdateSkipReason::Cancelled,
                        },
                    );
                }

                let updater = Updater::new();
                if let Ok(app) = self.consume_update_capability(&update_id) {
                    let opts = UpdateExecOptions {
                        skip_if_running: true,
                        cancel: Some(cancel_token.shared()),
                    };
                    let result = updater.update_app_with_options(&app, &opts);
                    Self::ffi_app_update_result(update_id.clone(), result)
                } else {
                    Self::ffi_update_outcome(
                        update_id.clone(),
                        String::new(),
                        String::new(),
                        crate::updater::UpdateOutcome::Failed {
                            reason: crate::updater::UpdateFailureReason::InvalidProviderAuthority,
                        },
                    )
                }
            }),
        )
    }

    /// Update all outdated apps sequentially with cooperative cancellation.
    ///
    /// Calling `cancel_token.cancel()` from another thread causes
    /// subsequent apps in the batch to be reported as
    /// `UpdateOutcome::Skipped { reason: "Cancelled by user" }` — the
    /// currently-running provider command is allowed to finish so the
    /// package manager is not left in a torn state.
    pub fn update_all_apps_cancellable(
        &self,
        update_ids: Vec<String>,
        skip_if_running: bool,
        cancel_token: &CancellationToken,
    ) -> FfiBatchUpdateResult {
        Self::safe_update_batch_call(&update_ids, || {
            let start = Instant::now();
            let consumed = match self.consume_update_capabilities(&update_ids) {
                Ok(consumed) => consumed,
                Err(_) => {
                    return Self::invalid_update_batch(&update_ids, start.elapsed());
                }
            };
            let updater = Updater::new();
            let opts = UpdateExecOptions {
                skip_if_running,
                cancel: Some(cancel_token.shared()),
            };
            let results = consumed
                .into_iter()
                .map(|(id, app)| {
                    let result = updater.update_app_with_options(&app, &opts);
                    Self::ffi_app_update_result(id, result)
                })
                .collect();
            Self::normalize_update_batch_results(&update_ids, results, start.elapsed())
        })
    }

    /// Check whether a specific updatable app is currently running.
    ///
    /// Runs a fresh update check (respecting the source filter) to
    /// resolve the app's bundle id, then probes `pgrep`. Returns `false`
    /// if the app is not found in the update list or is not running.
    ///
    /// Intended for GUIs that want to decide whether to show a
    /// "Quit and update?" confirmation *before* calling
    /// [`Self::update_single_app_with_options`].
    pub fn is_app_running_for_update(&self, update_id: String, _update_source: String) -> bool {
        super::safe_call_or(
            false,
            AssertUnwindSafe(|| {
                let updater = Updater::new();
                self.resolve_update_capability(&update_id)
                    .is_none_or(|app| updater.is_target_app_running(&app))
            }),
        )
    }

    // ─────────────────────────────────────────
    // Scheduler module
    // ─────────────────────────────────────────

    /// Get current scheduler status
    pub fn scheduler_status(&self) -> FfiScheduleStatus {
        super::safe_call_or(
            FfiScheduleStatus {
                enabled: false,
                schedule: None,
                plist_path: String::new(),
                loaded: false,
                hour: None,
                minute: None,
                weekday: None,
                day: None,
                wake_on_schedule: None,
            },
            AssertUnwindSafe(|| {
                let manager = SchedulerManager::new();
                let status = manager.status();
                FfiScheduleStatus {
                    enabled: status.enabled,
                    schedule: status.schedule.map(|s| format!("{s:?}")),
                    plist_path: status.plist_path.display().to_string(),
                    loaded: status.loaded,
                    hour: Some(status.hour),
                    minute: Some(status.minute),
                    weekday: status.weekday,
                    day: status.day,
                    // Only surface the wake setting when a schedule actually
                    // exists — otherwise callers can't tell "no schedule" from
                    // "schedule explicitly without wake".
                    wake_on_schedule: status.enabled.then_some(status.wake_on_schedule),
                }
            }),
        )
    }

    /// Enable automated cleanup schedule
    pub fn scheduler_enable(
        &self,
        schedule: FfiAutoCleanupSchedule,
        hour: u8,
        minute: u8,
    ) -> Result<(), EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let manager = SchedulerManager::new();
            manager
                .enable(&schedule.to_internal(), hour, minute)
                .map_err(EmeraldError::from)
        }))
    }

    /// Enable automated cleanup schedule with full options.
    ///
    /// - `weekday`: 0=Sunday..6=Saturday. Only used when `schedule` is
    ///   `Weekly`. Pass `None` to default to Monday.
    /// - `day`: 1..31 day of month. Only used when `schedule` is `Monthly`.
    ///   Pass `None` to default to the 1st.
    /// - `wake_on_schedule`: when `true`, launchd will wake the Mac from
    ///   sleep to run the scheduled cleanup.
    pub fn scheduler_enable_with_options(
        &self,
        schedule: FfiAutoCleanupSchedule,
        hour: u8,
        minute: u8,
        weekday: Option<u8>,
        day: Option<u8>,
        wake_on_schedule: bool,
    ) -> Result<(), EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let manager = SchedulerManager::new();
            manager
                .enable_full(
                    &schedule.to_internal(),
                    hour,
                    minute,
                    weekday,
                    day,
                    wake_on_schedule,
                )
                .map_err(EmeraldError::from)
        }))
    }

    /// Disable automated cleanup schedule
    pub fn scheduler_disable(&self) -> Result<(), EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let manager = SchedulerManager::new();
            manager.disable().map_err(EmeraldError::from)
        }))
    }
}

#[uniffi::export]
impl EmeraldEngine {
    // ─────────────────────────────────────────
    // Duplicate Finder
    // ─────────────────────────────────────────

    /// Find duplicates only inside one folder registered by the trusted
    /// security-scoped bridge. The public caller supplies an opaque authority,
    /// never a filesystem root.
    pub fn find_duplicates_selected_root(
        &self,
        authority_id: String,
        min_size_bytes: u64,
        cancel_token: &CancellationToken,
    ) -> Result<FfiDuplicateScanResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let root = self.resolve_selected_root(&authority_id)?;
            let result = self.find_duplicates_in_roots_controlled(
                vec![(root.safe_label().to_owned(), root.path().to_path_buf())],
                min_size_bytes,
                cancel_token,
            )?;
            let current = self.resolve_selected_root(&authority_id)?;
            if current.identity() != root.identity() {
                *self
                    .duplicate_preview
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                return Err(Self::duplicate_rejected());
            }
            let mut preview = self
                .duplicate_preview
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let stored = preview.as_mut().ok_or_else(Self::duplicate_rejected)?;
            stored.root_identity = Some(root.identity().clone());
            Ok(result)
        }))
    }

    /// Consume opaque non-keeper candidates only while the same selected
    /// folder is active again. The authority ID may be fresh, but its bound
    /// root object identity must match the scan-time preview.
    pub fn cleanup_duplicates_selected_root(
        &self,
        authority_id: String,
        candidate_ids: Vec<String>,
        options: FfiCleanupOptions,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let root = self.resolve_selected_root(&authority_id)?;
            let (cleaner, plan) = self.prepare_duplicate_cleanup_plan_for_root(
                candidate_ids,
                &options,
                root.identity(),
            )?;
            let operation = plan.operation();
            let result = cleaner
                .execute_cleanup(plan)
                .map_err(|_| Self::duplicate_rejected())?;
            let mut result = Self::ffi_cleanup_result(result, operation, options.dry_run);
            if !result.errors.is_empty() {
                result.errors = result
                    .errors
                    .iter()
                    .map(|_| "A selected duplicate could not be moved to Trash".into())
                    .collect();
            }
            Ok(result)
        }))
    }

    /// Keep a different copy in one group of the current scan. The chosen copy must
    /// still be the scanned file; the copy it replaces becomes selectable, and cleanup
    /// refuses the new keeper.
    pub fn choose_duplicate_keeper_selected_root(
        &self,
        authority_id: String,
        candidate_id: String,
    ) -> Result<FfiDuplicateGroup, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let root = self.resolve_selected_root(&authority_id)?;
            let mut slot = self
                .duplicate_preview
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let stored = slot.as_mut().ok_or_else(Self::duplicate_rejected)?;
            if stored.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
                || stored.root_identity.as_ref() != Some(root.identity())
            {
                return Err(Self::duplicate_rejected());
            }
            let index = *stored
                .group_of
                .get(&candidate_id)
                .ok_or_else(Self::duplicate_rejected)?;
            let member = stored
                .members
                .get(&candidate_id)
                .ok_or_else(Self::duplicate_rejected)?;
            Self::revalidate_duplicate_member(&Cleaner::new(), member, &stored.scope)?;
            let group = &mut stored.groups[index];
            if group.keeper_candidate_id != candidate_id {
                group.keeper_candidate_id = candidate_id.clone();
                for candidate in &mut group.candidates {
                    candidate.is_keeper = candidate.candidate_id == candidate_id;
                }
                // It measured the previous keeper's siblings.
                group.reclaimable_capacity = None;
            }
            Ok(group.clone())
        }))
    }

    // ─────────────────────────────────────────
    // Similar Images
    // ─────────────────────────────────────────

    /// Scan perceptually similar images inside one selected folder. Raw paths
    /// remain in the Rust-owned preview; public records contain only opaque
    /// scan-local candidate IDs and safe labels.
    pub fn scan_similar_images_selected_root(
        &self,
        authority_id: String,
        threshold: u32,
        min_size: u64,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSimilarImagesResult, EmeraldError> {
        self.scan_similar_images_review_selected_root(
            authority_id,
            threshold,
            min_size,
            cancel_token,
        )
        .map(|review| review.result)
    }

    /// Return one bounded, encoded thumbnail for an opaque candidate from the
    /// latest scan. The selected root, object identity, and scan-time digest
    /// must all still match; no filesystem path is exposed to Swift.
    pub fn similar_image_thumbnail_selected_root(
        &self,
        authority_id: String,
        candidate_id: String,
        max_dimension: u32,
    ) -> Result<Vec<u8>, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            if !(64..=512).contains(&max_dimension) {
                return Err(Self::similar_image_rejected());
            }
            let root = self.resolve_selected_root(&authority_id)?;
            let candidate = {
                let stored = self
                    .similar_image_preview
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let stored = stored.as_ref().ok_or_else(Self::similar_image_rejected)?;
                if stored.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
                    || stored.root_identity != *root.identity()
                {
                    return Err(Self::similar_image_rejected());
                }
                stored
                    .candidates
                    .get(&candidate_id)
                    .cloned()
                    .ok_or_else(Self::similar_image_rejected)?
            };
            crate::scanner::similar_images::render_verified_thumbnail(
                &candidate.path,
                &candidate.identity,
                root.path(),
                root.identity(),
                candidate.content_digest,
                max_dimension,
            )
            .map_err(|_| Self::similar_image_rejected())
        }))
    }

    /// Consume an explicit subset of non-keeper opaque IDs from the latest
    /// scan while the same selected folder object is active again.
    pub fn cleanup_similar_images_selected_root(
        &self,
        authority_id: String,
        candidate_ids: Vec<String>,
        options: FfiCleanupOptions,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        self.cleanup_similar_image_review(authority_id, None, candidate_ids, options)
    }

    // ─────────────────────────────────────────
    // Network module
    // ─────────────────────────────────────────

    /// Get comprehensive network status
    pub fn get_network_status(&self) -> Result<FfiNetworkStatus, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let monitor = NetworkMonitor::new();
            let status = monitor.get_status().map_err(EmeraldError::from)?;
            Ok(FfiNetworkStatus {
                interfaces: status
                    .interfaces
                    .iter()
                    .map(|i| FfiNetworkInterface {
                        name: i.name.clone(),
                        display_name: i.display_name.clone(),
                        interface_type: i.interface_type.display_name().to_string(),
                        is_active: i.is_active,
                        ipv4: i.ipv4.clone(),
                        ipv6: i.ipv6.clone(),
                        mac_address: i.mac_address.clone(),
                    })
                    .collect(),
                internet_reachable: status.internet_reachable,
                dns_servers: status.dns_servers.clone(),
                gateway: status.gateway.clone(),
                quality_score: status.quality_score as u32,
                quality_rating: status.quality_rating.display_name().to_string(),
            })
        }))
    }

    /// Get the top network-consuming processes (cumulative bytes since boot).
    ///
    /// Spawns `nettop` once to refresh per-process attribution, then returns
    /// the `limit` highest by total bytes (in + out). `nettop` startup is
    /// ~200–500 ms; the GUI should poll this no more than every couple
    /// seconds. A transient `nettop` failure is logged and the process list is
    /// still returned (with zeroed byte counters) so the panel keeps rendering
    /// names rather than going blank.
    pub fn get_top_network_processes(&self, limit: u32) -> Vec<FfiProcessNetworkUsage> {
        super::safe_call_or(
            Vec::new(),
            AssertUnwindSafe(|| {
                let mut manager = ProcessManager::new();
                manager.refresh();
                if let Err(e) = manager.refresh_network_stats() {
                    tracing::warn!("nettop network refresh failed: {e}");
                }
                manager
                    .top_network_processes(limit as usize)
                    .into_iter()
                    .map(|p| FfiProcessNetworkUsage {
                        pid: p.pid,
                        name: p.name,
                        bytes_in: p.network_bytes_in,
                        bytes_out: p.network_bytes_out,
                        bytes_in_display: crate::utils::format_bytes(p.network_bytes_in),
                        bytes_out_display: crate::utils::format_bytes(p.network_bytes_out),
                    })
                    .collect()
            }),
        )
    }

    /// Return bounded, independently sorted CPU and memory consumers.
    ///
    /// This App Store-facing endpoint is intentionally observation-only. The
    /// process manager's terminate/kill operations are not part of the FFI
    /// contract consumed by the product workspace.
    pub fn get_resource_consumers(&self, limit: u32) -> FfiResourceConsumers {
        let empty = || FfiResourceConsumers {
            cpu: Vec::new(),
            memory: Vec::new(),
        };
        let limit = usize::try_from(limit.min(12)).unwrap_or(12);
        if limit == 0 {
            return empty();
        }

        super::safe_call_or(
            empty(),
            AssertUnwindSafe(|| {
                let mut manager = ProcessManager::new();
                // The App Sandbox denies the process list sysinfo relies on; it
                // still allows reading the current user's own processes.
                #[cfg(target_os = "macos")]
                if manager.process_count() == 0 {
                    return same_user_resource_consumers(limit);
                }
                manager.refresh_cpu();
                let render = |process: crate::monitor::ProcessInfo| FfiProcessResourceUsage {
                    pid: process.pid,
                    name: process.name,
                    cpu_usage: process.cpu_usage,
                    memory_bytes: process.memory_usage,
                };

                FfiResourceConsumers {
                    cpu: manager
                        .top_cpu_processes(limit)
                        .into_iter()
                        .map(render)
                        .collect(),
                    memory: manager
                        .top_memory_processes(limit)
                        .into_iter()
                        .map(render)
                        .collect(),
                }
            }),
        )
    }

    /// Get per-interface cumulative traffic counters via `netstat -ib`.
    ///
    /// Returns totals (bytes since boot), not rates. The GUI derives
    /// throughput by sampling on an interval and diffing consecutive
    /// snapshots. Loopback is excluded by the underlying monitor.
    pub fn get_interface_traffic(&self) -> Vec<FfiNetworkTraffic> {
        super::safe_call_or(
            Vec::new(),
            AssertUnwindSafe(|| {
                let monitor = NetworkMonitor::new();
                monitor
                    .get_traffic_stats()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|t| FfiNetworkTraffic {
                        interface: t.interface,
                        bytes_in: t.bytes_in,
                        bytes_out: t.bytes_out,
                    })
                    .collect()
            }),
        )
    }

    // ─────────────────────────────────────────
    // Battery module
    // ─────────────────────────────────────────

    /// Get detailed battery health information
    pub fn get_battery_info(&self) -> Result<FfiBatteryInfo, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let monitor = BatteryMonitor::new();
            let info = monitor.get_battery_info().map_err(EmeraldError::from)?;
            Ok(FfiBatteryInfo {
                available: info.available,
                charge_percent: info.charge_percent as f32,
                is_charging: info.is_charging,
                is_plugged_in: info.is_plugged_in,
                cycle_count: info.cycle_count,
                max_cycle_count: info.max_cycle_count,
                design_capacity: info.design_capacity,
                max_capacity: info.max_capacity,
                health_percent: info.health_percent.map(|v| v as f32),
                temperature_celsius: info.temperature_celsius.map(|v| v as f32),
                time_remaining_minutes: info.time_remaining_minutes,
                condition: info.condition.clone(),
                health_rating: info.health_rating.display_name().to_string(),
            })
        }))
    }

    // ─────────────────────────────────────────
    // Connected Devices module
    // ─────────────────────────────────────────

    /// Get connected external devices summary
    pub fn get_connected_devices(&self) -> Result<FfiDevicesSummary, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let monitor = DeviceMonitor::new();
            let summary = monitor
                .get_connected_devices()
                .map_err(EmeraldError::from)?;
            Ok(FfiDevicesSummary {
                devices: summary
                    .devices
                    .into_iter()
                    .map(|d| FfiConnectedDevice {
                        name: d.name,
                        device_type: match d.device_type {
                            DeviceType::UsbStorage => FfiDeviceType::UsbStorage,
                            DeviceType::UsbPeripheral => FfiDeviceType::UsbPeripheral,
                            DeviceType::ExternalDisk => FfiDeviceType::ExternalDisk,
                            DeviceType::DiskImage => FfiDeviceType::DiskImage,
                        },
                        vendor: d.vendor,
                        capacity_bytes: d.capacity_bytes,
                        used_bytes: d.used_bytes,
                        available_bytes: d.available_bytes,
                        mount_point: d.mount_point,
                        file_system: d.file_system,
                        ejectable: d.ejectable,
                    })
                    .collect(),
                usb_storage_count: summary.usb_storage_count as u32,
                usb_peripheral_count: summary.usb_peripheral_count as u32,
                external_disk_count: summary.external_disk_count as u32,
                disk_image_count: summary.disk_image_count as u32,
                total_external_capacity: summary.total_external_capacity,
                total_external_used: summary.total_external_used,
            })
        }))
    }

    // ─────────────────────────────────────────
    // Realtime Protection
    // ─────────────────────────────────────────
}

// Persistent protection belongs to the direct-distribution agent and is not
// callable through the App Store binding.
#[cfg(not(feature = "app-store"))]
impl EmeraldEngine {
    /// Get real-time protection default configuration
    pub fn realtime_default_config(&self) -> FfiRealtimeConfig {
        let config = crate::protection::RealtimeConfig::default();
        FfiRealtimeConfig {
            debounce_ttl_ms: config.debounce_ttl.as_millis() as u64,
            max_scans_per_sec: config.max_scans_per_sec,
            burst_capacity: config.burst_capacity,
            auto_quarantine: config.auto_quarantine,
            max_event_log: config.max_event_log as u64,
            max_debounce_entries: config.max_debounce_entries as u64,
            event_channel_capacity: config.event_channel_capacity as u64,
        }
    }

    /// Start real-time file system protection with default high-risk paths
    pub fn start_realtime_protection(&self) -> Result<(), EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let mut guard =
                self.realtime_agent
                    .lock()
                    .map_err(|_| EmeraldError::InternalError {
                        msg: "Protection agent state unavailable".into(),
                    })?;
            guard
                .command(AgentCommand::Start { policy_version: 1 })
                .map_err(realtime_agent_error)?;
            Ok(())
        }))
    }

    /// Stop real-time file system protection
    pub fn stop_realtime_protection(&self) {
        super::safe_call_or((), || {
            if let Ok(mut guard) = self.realtime_agent.lock() {
                let _ = guard.command(AgentCommand::Stop);
            }
        });
    }

    /// Check if real-time protection is currently running
    pub fn is_realtime_running(&self) -> bool {
        super::safe_call_or(false, || {
            let Some(mut guard) = self.realtime_agent.lock().ok() else {
                return false;
            };
            if guard.command(AgentCommand::Status).is_err() {
                return false;
            }
            guard.is_running()
        })
    }

    /// Get real-time protection statistics
    pub fn get_realtime_stats(&self) -> FfiRealtimeStats {
        super::safe_call_or(
            realtime_failure_to_ffi(AgentClientError::Transport(
                crate::protection::AgentTransportFailure::Unavailable,
            )),
            || {
                let Some(mut guard) = self.realtime_agent.lock().ok() else {
                    return realtime_failure_to_ffi(AgentClientError::Transport(
                        crate::protection::AgentTransportFailure::Unavailable,
                    ));
                };
                match guard.request(AgentCommand::Status) {
                    Ok(response) => realtime_response_to_ffi(response),
                    Err(error) => realtime_failure_to_ffi(error),
                }
            },
        )
    }

    /// Get a bounded page of opaque persistent-agent events.
    pub fn get_realtime_event_page(
        &self,
        cursor: Option<String>,
        limit: u16,
    ) -> FfiRealtimeEventPage {
        let cursor = match cursor.as_deref() {
            Some(cursor) => {
                let Some(cursor) = decode_realtime_cursor(cursor) else {
                    return realtime_event_page_failure(AgentClientError::StaleResponse);
                };
                Some(cursor)
            }
            None => None,
        };
        let Some(mut guard) = self.realtime_agent.lock().ok() else {
            return realtime_event_page_failure(AgentClientError::Transport(
                crate::protection::AgentTransportFailure::Unavailable,
            ));
        };
        match guard.request(AgentCommand::EventPage {
            cursor,
            limit: limit.clamp(1, 200),
        }) {
            Ok(response) => realtime_event_page_to_ffi(response),
            Err(error) => realtime_event_page_failure(error),
        }
    }

    /// Atomically clear persistent-agent events through an authenticated cursor.
    pub fn clear_realtime_events(&self, through_cursor: String) -> FfiRealtimeClearResult {
        let Some(through_cursor) = decode_realtime_cursor(&through_cursor) else {
            return realtime_clear_failure(AgentClientError::StaleResponse);
        };
        let Some(mut guard) = self.realtime_agent.lock().ok() else {
            return realtime_clear_failure(AgentClientError::Transport(
                crate::protection::AgentTransportFailure::Unavailable,
            ));
        };
        match guard.request(AgentCommand::ClearEvents { through_cursor }) {
            Ok(response) => realtime_clear_to_ffi(response),
            Err(error) => realtime_clear_failure(error),
        }
    }
}

#[uniffi::export]
impl EmeraldEngine {
    // ─────────────────────────────────────────
    // Scan with progress callback + cancellation
    // ─────────────────────────────────────────

    /// Scan for junk files with progress callback and cancellation support
    pub fn scan_junk_with_progress(
        &self,
        full_scan: bool,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiScanResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let progress = BoundedProgressSender::new(callback);
            let mut result = Self::scan_junk_with_observer(
                full_scan,
                ScanOptions::default(),
                cancel_token,
                |info| progress.send(info),
            )?;
            self.install_system_junk_cleanup_preview(&mut result.junk_files)?;
            Ok(result)
        }))
    }
}

// Privileged maintenance execution is retained only as an internal Pro core
// entry point. App Store clients receive no selector for it.
#[cfg(not(feature = "app-store"))]
impl EmeraldEngine {
    /// Execute one of the two commercial-v1 Performance tasks with a caller-
    /// owned cancellation token. Rust returns typed terminal and measurement
    /// facts; clients must not infer outcomes from message text.
    pub fn execute_performance_task(
        &self,
        task: FfiPerformanceTask,
        cancel_token: &CancellationToken,
    ) -> Result<FfiPerformanceResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let cancelled = cancel_token.shared();
            let optimizer = SpeedOptimizer::new();
            let result = match task {
                FfiPerformanceTask::FlushDnsCache => {
                    optimizer.flush_dns_cache_controlled(cancelled.as_ref())
                }
                FfiPerformanceTask::FreeUpMemory => {
                    optimizer.free_up_ram_controlled(cancelled.as_ref())
                }
            }
            .map_err(EmeraldError::from)?;

            Ok(Self::ffi_performance_result(task, result))
        }))
    }
}

impl EmeraldEngine {
    // ─────────────────────────────────────────
    // F2: Startup item toggle
    // ─────────────────────────────────────────

    /// Toggle a startup item on or off by its plist path
    pub fn toggle_startup_item(&self, item_path: String, enable: bool) -> Result<(), EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let manager = StartupManager::new();
            let items = manager.list_startup_items().map_err(EmeraldError::from)?;

            let item = items
                .iter()
                .find(|i| i.path.display().to_string() == item_path)
                .ok_or_else(|| EmeraldError::NotFound {
                    msg: format!("Startup item not found: {item_path}"),
                })?;

            if enable {
                manager.enable_item(item).map_err(EmeraldError::from)?;
            } else {
                manager.disable_item(item).map_err(EmeraldError::from)?;
            }

            Ok(())
        }))
    }
}

#[uniffi::export]
impl EmeraldEngine {
    // ─────────────────────────────────────────
    // F3: App uninstaller
    // ─────────────────────────────────────────

    /// Uninstall an application by bundle ID
    pub fn uninstall_app(
        &self,
        preview_token: String,
        remove_leftovers: bool,
    ) -> Result<FfiUninstallResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let (inventory_id, capability) =
                match self.consume_app_lifecycle_preview(&preview_token)? {
                    AppLifecyclePreview::Uninstall {
                        inventory_id,
                        capability,
                    } => (inventory_id, capability),
                    _ => {
                        return Err(EmeraldError::PermissionDenied {
                            msg: "preview token is not an uninstall capability".into(),
                        })
                    }
                };
            let preview_count = capability.preview().paths.len() as u64;
            let result = Uninstaller::new()
                .execute_uninstall_capability(capability, remove_leftovers)
                .map_err(|error| Self::redact_application_error(EmeraldError::from(error)))?;
            let leftovers_found = if remove_leftovers {
                preview_count.saturating_sub(1)
            } else {
                0
            };
            if result.app_bundle_removed {
                crate::activity::record_outcome(
                    crate::activity::ActivityKind::AppUninstall,
                    format!("Uninstalled {}", result.app_name),
                    crate::activity::ActivityOutcome {
                        bytes_freed: result.bytes_freed,
                        logical_bytes_removed: result.bytes_freed,
                        available_capacity_delta: None,
                        bytes_ready_to_reclaim: 0,
                        mode: crate::cleaner::DeletionMode::PermanentDelete,
                        items_removed: result.succeeded.len() as u64,
                    },
                );
            }

            Ok(FfiUninstallResult {
                inventory_id,
                app_name: result.app_name,
                bytes_freed: result.bytes_freed,
                leftovers_found,
                app_bundle_removed: result.app_bundle_removed,
            })
        }))
    }

    /// Read-only related-data scan of one user-selected root. Neither this
    /// result nor its ephemeral node IDs authorizes deletion.
    pub fn scan_application_related_selected_root(
        &self,
        inventory_id: String,
        authority_id: String,
        cancel_token: &CancellationToken,
    ) -> Result<FfiApplicationRelatedScanResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let scan_generation = {
                let mut reviews = self
                    .selected_related_reviews
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                let mut confirmations = self
                    .selected_related_confirmations
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                let generation = self
                    .selected_related_generation
                    .fetch_add(1, Ordering::SeqCst)
                    + 1;
                reviews.clear();
                confirmations.clear();
                generation
            };
            let inventory_revision = self.installed_app_inventory_revision.load(Ordering::SeqCst);
            // A later scan must never leave an earlier related-data selection executable.
            let root = self.resolve_selected_root(&authority_id)?;
            let (app, app_identity) = self.related_app_target(&inventory_id)?;
            let origin = app_identity.origin();
            let duplicate_bundle_id = self
                .installed_app_inventory
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .values()
                .filter(|stored| stored.app.bundle_id == app.bundle_id)
                .count()
                > 1;
            let scan = if origin == FfiApplicationRelatedOrigin::Historical {
                crate::uninstaller::scan_historical_related(
                    root.path(),
                    root.identity(),
                    &app,
                    &|| cancel_token.is_cancelled(),
                )
            } else {
                scan_selected_related(root.path(), &app, duplicate_bundle_id, &|| {
                    cancel_token.is_cancelled()
                })
            };
            let exclusions = self.path_exclusions()?;
            let mut files = Vec::with_capacity(scan.candidates.len());
            let mut eligible = HashMap::new();
            let mut issues: Vec<_> = scan
                .issues
                .into_iter()
                .map(|issue| FfiApplicationRelatedIssue {
                    location_label: issue.location.into(),
                    access: related_access(issue.access),
                    reason: issue.reason.into(),
                })
                .collect();
            for candidate in scan.candidates {
                let kind = if candidate.is_directory {
                    SelectedNodeKind::Directory
                } else {
                    SelectedNodeKind::File
                };
                let node = self
                    .selected_roots
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .register_node_matching(
                        &authority_id,
                        &candidate.path,
                        &candidate.identity,
                        kind,
                    );
                let node = match node {
                    Ok(node) => node,
                    Err(_) => {
                        issues.push(FfiApplicationRelatedIssue {
                            location_label: candidate.location.into(),
                            access: FfiApplicationRelatedAccess::Failed,
                            reason: "Candidate changed during scan".into(),
                        });
                        continue;
                    }
                };
                let file = FfiApplicationRelatedFile {
                    candidate_id: node.node_id,
                    app_inventory_id: inventory_id.clone(),
                    source_authority_id: authority_id.clone(),
                    safe_name: candidate.name,
                    location_label: candidate.location.into(),
                    logical_size: candidate.size,
                    classification: match candidate.ownership {
                        LeftoverOwnership::Attributable => {
                            FfiApplicationRelatedClassification::Attributable
                        }
                        LeftoverOwnership::Shared => FfiApplicationRelatedClassification::Shared,
                        LeftoverOwnership::UserDocument => {
                            FfiApplicationRelatedClassification::UserDocument
                        }
                        LeftoverOwnership::Ambiguous => {
                            FfiApplicationRelatedClassification::Ambiguous
                        }
                    },
                    evidence_strength: match candidate.ownership {
                        LeftoverOwnership::Attributable => {
                            FfiApplicationRelatedEvidenceStrength::Strong
                        }
                        LeftoverOwnership::Ambiguous => FfiApplicationRelatedEvidenceStrength::Weak,
                        LeftoverOwnership::Shared | LeftoverOwnership::UserDocument => {
                            FfiApplicationRelatedEvidenceStrength::NonExclusive
                        }
                    },
                    attribution_reason: candidate.reason.into(),
                    access: related_access(candidate.access),
                    is_directory: candidate.is_directory,
                    excluded: exclusions.touches(&candidate.path),
                    trash_eligible: !exclusions.touches(&candidate.path)
                        && candidate.ownership == LeftoverOwnership::Attributable
                        && candidate.access == crate::uninstaller::RelatedAccess::Readable
                        && !candidate.is_directory
                        && candidate.size.is_some()
                        && !root.is_read_only()
                        && (origin == FfiApplicationRelatedOrigin::Installed
                            || candidate.location == "Cache"),
                };
                if file.trash_eligible
                    && file.classification == FfiApplicationRelatedClassification::Attributable
                    && file.evidence_strength == FfiApplicationRelatedEvidenceStrength::Strong
                    && file.access == FfiApplicationRelatedAccess::Readable
                    && !file.is_directory
                    && file.logical_size.is_some()
                {
                    eligible.insert(
                        file.candidate_id.clone(),
                        selected_related_cleanup::StoredCandidate {
                            path: candidate.path,
                            identity: candidate.identity,
                            display: file.clone(),
                        },
                    );
                }
                files.push(file);
            }
            let current = self.resolve_selected_root(&authority_id)?;
            if current.identity() != root.identity() {
                return Err(EmeraldError::IdentityChanged {
                    msg: "Selected folder changed during related-data scan".into(),
                });
            }
            if self.related_app_target(&inventory_id)?.1 != app_identity {
                return Err(EmeraldError::IdentityChanged {
                    msg: "Related-data app evidence changed".into(),
                });
            }
            if self.selected_related_generation.load(Ordering::SeqCst) != scan_generation
                || self.installed_app_inventory_revision.load(Ordering::SeqCst)
                    != inventory_revision
            {
                issues.push(FfiApplicationRelatedIssue {
                    location_label: "Selected folder".into(),
                    access: FfiApplicationRelatedAccess::Partial,
                    reason: "App inventory or scan changed during review".into(),
                });
            }
            if !scan.cancelled && issues.is_empty() && !root.is_read_only() && !eligible.is_empty()
            {
                let (stored, dropped) = selected_related_cleanup::StoredScan::capture(
                    &root,
                    inventory_id.clone(),
                    app_identity,
                    eligible,
                    scan_generation,
                    inventory_revision,
                )?;
                // Changed since the walk: still listed, no longer offered, and the result is partial.
                if !dropped.is_empty() {
                    for file in files
                        .iter_mut()
                        .filter(|file| dropped.contains(&file.candidate_id))
                    {
                        file.trash_eligible = false;
                    }
                    issues.push(FfiApplicationRelatedIssue {
                        location_label: "Selected folder".into(),
                        access: FfiApplicationRelatedAccess::Partial,
                        reason: "Files changed during review".into(),
                    });
                }
                let mut reviews = self
                    .selected_related_reviews
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if self.selected_related_generation.load(Ordering::SeqCst) == scan_generation
                    && self.installed_app_inventory_revision.load(Ordering::SeqCst)
                        == inventory_revision
                {
                    reviews.insert(authority_id.clone(), stored);
                } else {
                    issues.push(FfiApplicationRelatedIssue {
                        location_label: "Selected folder".into(),
                        access: FfiApplicationRelatedAccess::Partial,
                        reason: "Review changed before publication".into(),
                    });
                }
            }
            Ok(FfiApplicationRelatedScanResult {
                app_inventory_id: inventory_id,
                source_authority_id: authority_id,
                origin,
                status: if scan.cancelled || cancel_token.is_cancelled() {
                    FfiApplicationRelatedStatus::Cancelled
                } else if issues.is_empty() {
                    FfiApplicationRelatedStatus::Completed
                } else {
                    FfiApplicationRelatedStatus::Partial
                },
                files,
                issues,
            })
        }))
    }

    /// Scan related data for one exact object from the latest opaque app
    /// inventory. The legacy argument name is retained for binding
    /// compatibility; callers must provide the opaque inventory ID.
    pub fn scan_app_leftovers(&self, bundle_id: String) -> Result<FfiAppLeftovers, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let uninstaller = Uninstaller::new();
            let (mut app, validated_path, expected_identity) = self
                .installed_app_inventory_target(&bundle_id)
                .map_err(|reason| match reason {
                    FfiStorageItemActionReason::MissingAuthority => {
                        EmeraldError::PermissionDenied {
                            msg: "Related-data review requires a fresh opaque app inventory ID"
                                .into(),
                        }
                    }
                    FfiStorageItemActionReason::IdentityChanged => EmeraldError::IdentityChanged {
                        msg: "The reviewed application changed; refresh the app inventory".into(),
                    },
                    _ => EmeraldError::InputUnavailable {
                        msg: "The reviewed application is unavailable; refresh the app inventory"
                            .into(),
                    },
                })?;
            let canonical = Self::validate_installed_app_path(&validated_path, &expected_identity)
                .map_err(|reason| match reason {
                    FfiStorageItemActionReason::IdentityChanged => EmeraldError::IdentityChanged {
                        msg: "The reviewed application changed; refresh the app inventory".into(),
                    },
                    _ => EmeraldError::InputUnavailable {
                        msg: "The reviewed application is unavailable; refresh the app inventory"
                            .into(),
                    },
                })?;
            app.path = canonical;

            let leftovers = uninstaller
                .find_leftovers(&app)
                .map_err(|error| Self::redact_application_error(EmeraldError::from(error)))?;

            Ok(FfiAppLeftovers {
                app_name: leftovers.app_name,
                bundle_id: leftovers.bundle_id,
                files: leftovers
                    .items
                    .iter()
                    .map(|item| format!("{:?}: {}", item.ownership, item.safe_label))
                    .collect(),
                total_size: leftovers.total_size,
            })
        }))
    }

    /// Preview a thorough uninstall from one exact inventory object.
    pub fn preview_uninstall(
        &self,
        inventory_id: String,
    ) -> Result<FfiUninstallPreview, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let uninstaller = Uninstaller::new();
            let app = self.consume_installed_app(&inventory_id)?;

            let capability = uninstaller
                .capture_uninstall_preview(&app)
                .map_err(|error| Self::redact_application_error(EmeraldError::from(error)))?;
            let preview = capability.preview();
            let response = FfiUninstallPreview {
                capability_token: String::new(),
                inventory_id: inventory_id.clone(),
                app_name: preview.app_name.clone(),
                bundle_id: preview.bundle_id.clone(),
                paths: preview
                    .paths
                    .iter()
                    .enumerate()
                    .map(|(index, _)| {
                        if index == 0 {
                            "Application bundle".to_string()
                        } else {
                            "Attributable app data".to_string()
                        }
                    })
                    .collect(),
                total_size: preview.total_size,
                warnings: preview
                    .warnings
                    .iter()
                    .map(|warning| {
                        if warning.starts_with("Keychain:") {
                            "Keychain items require manual review".to_string()
                        } else if warning.starts_with("System Extensions:") {
                            "System extensions require manual review".to_string()
                        } else {
                            "Application must be quit before uninstalling".to_string()
                        }
                    })
                    .collect(),
            };
            let capability_token =
                self.store_app_lifecycle_preview(AppLifecyclePreview::Uninstall {
                    inventory_id,
                    capability,
                })?;

            Ok(FfiUninstallPreview {
                capability_token,
                ..response
            })
        }))
    }

    /// Execute a thorough uninstall (app + all leftovers) after preview
    pub fn execute_thorough_uninstall(
        &self,
        preview_token: String,
    ) -> Result<FfiUninstallExecResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let (inventory_id, capability) =
                match self.consume_app_lifecycle_preview(&preview_token)? {
                    AppLifecyclePreview::Uninstall {
                        inventory_id,
                        capability,
                    } => (inventory_id, capability),
                    _ => {
                        return Err(EmeraldError::PermissionDenied {
                            msg: "preview token is not an uninstall capability".into(),
                        })
                    }
                };
            let result = Uninstaller::new()
                .execute_uninstall_capability(capability, true)
                .map_err(|error| Self::redact_application_error(EmeraldError::from(error)))?;
            if result.app_bundle_removed {
                crate::activity::record_outcome(
                    crate::activity::ActivityKind::AppUninstall,
                    format!("Uninstalled {}", result.app_name),
                    crate::activity::ActivityOutcome {
                        bytes_freed: result.bytes_freed,
                        logical_bytes_removed: result.bytes_freed,
                        available_capacity_delta: None,
                        bytes_ready_to_reclaim: 0,
                        mode: crate::cleaner::DeletionMode::PermanentDelete,
                        items_removed: result.succeeded.len() as u64,
                    },
                );
            }

            Ok(Self::ffi_uninstall_exec_result(inventory_id, &result))
        }))
    }

    /// Batch uninstall multiple apps by bundle IDs
    pub fn uninstall_batch(
        &self,
        preview_tokens: Vec<String>,
        remove_leftovers: bool,
    ) -> Result<FfiBatchUninstallResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            if preview_tokens.is_empty() {
                return Err(EmeraldError::PermissionDenied {
                    msg: "batch uninstall requires confirmed preview tokens".into(),
                });
            }
            let mut capabilities = Vec::with_capacity(preview_tokens.len());
            for token in &preview_tokens {
                match self.consume_app_lifecycle_preview(token)? {
                    AppLifecyclePreview::Uninstall {
                        inventory_id,
                        capability,
                    } => capabilities.push((inventory_id, capability)),
                    _ => {
                        return Err(EmeraldError::PermissionDenied {
                            msg: "batch contains a non-uninstall preview token".into(),
                        })
                    }
                }
            }
            let uninstaller = Uninstaller::new();
            let mut results = Vec::with_capacity(capabilities.len());
            for (inventory_id, capability) in capabilities {
                let app_name = capability.preview().app_name.clone();
                let bundle_id = capability.preview().bundle_id.clone();
                let selected_count = if remove_leftovers {
                    capability.preview().paths.len()
                } else {
                    1
                };
                match uninstaller.execute_uninstall_capability(capability, remove_leftovers) {
                    Ok(result) => results.push((inventory_id, result)),
                    Err(_) => results.push((
                        inventory_id,
                        crate::uninstaller::UninstallExecResult {
                            app_name,
                            bundle_id,
                            bytes_freed: 0,
                            succeeded: Vec::new(),
                            failed: vec![(PathBuf::new(), "Mutation failed".into())],
                            app_bundle_removed: false,
                            target_results: (0..selected_count)
                                .map(|index| crate::uninstaller::UninstallTargetResult {
                                    kind: if index == 0 {
                                        crate::uninstaller::UninstallTargetKind::AppBundle
                                    } else {
                                        crate::uninstaller::UninstallTargetKind::Leftover
                                    },
                                    terminal: if index == 0 {
                                        crate::uninstaller::UninstallTargetTerminal::Failed
                                    } else {
                                        crate::uninstaller::UninstallTargetTerminal::NotAttempted
                                    },
                                    reason: (index == 0).then_some(
                                        crate::uninstaller::UninstallFailureReason::MutationFailed,
                                    ),
                                })
                                .collect(),
                        },
                    )),
                }
            }
            let total_bytes_freed = results.iter().map(|(_, result)| result.bytes_freed).sum();
            let total_succeeded = results
                .iter()
                .filter(|(_, result)| result.app_bundle_removed)
                .count();
            let total_failed = results.len().saturating_sub(total_succeeded);
            crate::activity::record_outcome(
                crate::activity::ActivityKind::AppUninstall,
                format!("Uninstalled {total_succeeded} app(s)"),
                crate::activity::ActivityOutcome {
                    bytes_freed: total_bytes_freed,
                    logical_bytes_removed: total_bytes_freed,
                    available_capacity_delta: None,
                    bytes_ready_to_reclaim: 0,
                    mode: crate::cleaner::DeletionMode::PermanentDelete,
                    items_removed: total_succeeded as u64,
                },
            );

            Ok(FfiBatchUninstallResult {
                results: results
                    .iter()
                    .map(|(inventory_id, result)| {
                        Self::ffi_uninstall_exec_result(inventory_id.clone(), result)
                    })
                    .collect(),
                total_bytes_freed,
                total_succeeded: total_succeeded as u64,
                total_failed: total_failed as u64,
            })
        }))
    }

    // ─────────────────────────────────────────
    // Updater cache
    // ─────────────────────────────────────────

    /// Check updates with caching — returns cached if fresh, else live check
    pub fn check_updates_cached(
        &self,
        check_brew: bool,
        check_mas: bool,
        check_sparkle: bool,
    ) -> FfiUpdateCheckResult {
        super::safe_call_or(
            FfiUpdateCheckResult {
                updatable_apps: vec![],
                total_checked: 0,
                brew_cask_outdated: 0,
                mas_outdated: 0,
                sparkle_capable: 0,
                os_update_status: FfiOsUpdateStatus::Unknown,
                os_update_version: String::new(),
                os_update_requires_restart: false,
                scan_duration_ms: 0,
            },
            AssertUnwindSafe(|| {
                // Execution capability minting always follows a fresh provider
                // discovery. The disk cache remains a display-only fallback.
                let result = Updater::new().check_updates(check_brew, check_mas, check_sparkle);
                if let Err(error) = crate::updater::UpdateCache::save(&result) {
                    tracing::warn!("could not save update display cache: {error}");
                }
                let updatable_apps = self
                    .publicize_update_apps(result.updatable_apps)
                    .unwrap_or_default();
                let (os_update_status, os_update_version, os_update_requires_restart) =
                    Self::ffi_os_update_status(&result.os_update);
                FfiUpdateCheckResult {
                    updatable_apps,
                    total_checked: result.total_checked as u64,
                    brew_cask_outdated: result.brew_cask_outdated as u64,
                    mas_outdated: result.mas_outdated as u64,
                    sparkle_capable: result.sparkle_capable as u64,
                    os_update_status,
                    os_update_version,
                    os_update_requires_restart,
                    scan_duration_ms: result.scan_duration_ms,
                }
            }),
        )
    }

    /// Get cached update results (any age, for offline fallback)
    pub fn get_cached_updates(&self) -> Option<FfiUpdateCacheInfo> {
        use crate::updater::UpdateCache;
        let cache = UpdateCache::load_any()?;

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let is_fresh = now.saturating_sub(cache.timestamp) <= UpdateCache::TTL_SECS;

        let updatable_apps = self
            .display_cached_update_apps(cache.result.updatable_apps.clone())
            .unwrap_or_default();
        let (os_update_status, os_update_version, os_update_requires_restart) =
            Self::ffi_os_update_status(&cache.result.os_update);
        Some(FfiUpdateCacheInfo {
            result: FfiUpdateCheckResult {
                updatable_apps,
                total_checked: cache.result.total_checked as u64,
                brew_cask_outdated: cache.result.brew_cask_outdated as u64,
                mas_outdated: cache.result.mas_outdated as u64,
                sparkle_capable: cache.result.sparkle_capable as u64,
                os_update_status,
                os_update_version,
                os_update_requires_restart,
                scan_duration_ms: cache.result.scan_duration_ms,
            },
            timestamp: cache.timestamp,
            is_fresh,
        })
    }

    /// Unix timestamp of the last update check
    pub fn last_update_check_timestamp(&self) -> u64 {
        crate::updater::UpdateCache::last_check_timestamp()
    }

    // ─────────────────────────────────────────
    // Update scheduler (background 6h check)
    // ─────────────────────────────────────────
}

// The direct-distribution background updater is not part of the App Store
// executable contract.
impl EmeraldEngine {
    /// Start the background update scheduler (6-hour interval).
    ///
    /// Spawns a thread that periodically checks for updates and
    /// posts a macOS notification when updates are found.
    /// Does nothing if already running.
    pub fn start_update_scheduler(&self, check_brew: bool, check_mas: bool, check_sparkle: bool) {
        super::safe_call_or(
            (),
            AssertUnwindSafe(|| {
                update_scheduler_instance().start(check_brew, check_mas, check_sparkle);
            }),
        );
    }

    /// Stop the background update scheduler.
    pub fn stop_update_scheduler(&self) {
        super::safe_call_or(
            (),
            AssertUnwindSafe(|| {
                update_scheduler_instance().stop();
            }),
        );
    }

    /// Whether the background update scheduler is currently running.
    pub fn is_update_scheduler_running(&self) -> bool {
        super::safe_call_or(
            false,
            AssertUnwindSafe(|| update_scheduler_instance().is_running()),
        )
    }

    /// Force an immediate update check outside the regular 6h schedule.
    /// Does nothing if the scheduler is not running.
    pub fn trigger_update_check(&self) {
        super::safe_call_or(
            (),
            AssertUnwindSafe(|| {
                update_scheduler_instance().trigger_check();
            }),
        );
    }
}

#[uniffi::export]
impl EmeraldEngine {
    // ─────────────────────────────────────────
    // F4: Disk analyzer
    // ─────────────────────────────────────────

    /// Dispatch a closed Finder or Quick Look action only after resolving a
    /// scan-owned opaque node against a freshly registered selected root.
    /// The verified path exists only for the immediate native callback.
    pub fn dispatch_selected_storage_item_action(
        &self,
        authority_id: String,
        review_id: String,
        node_id: String,
        action: FfiStorageItemAction,
        callback: Box<dyn FfiStorageItemActionCallback>,
    ) -> Result<FfiStorageItemActionResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            if !Self::is_storage_opaque_id(&review_id) || !Self::is_storage_opaque_id(&node_id) {
                return Ok(Self::storage_item_action_rejected(
                    FfiStorageItemActionReason::InputUnavailable,
                ));
            }

            let scope_root = match self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .resolve_container_node(&authority_id, None)
            {
                Ok(root) => root,
                Err(error) => return Ok(Self::storage_item_action_root_rejection(error)),
            };
            let Some(candidate) =
                self.space_lens_review_candidate(&review_id, &node_id, scope_root.identity())
            else {
                return Ok(Self::storage_item_action_rejected(
                    FfiStorageItemActionReason::IdentityChanged,
                ));
            };

            let registration = match self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .register_node_matching(
                    &authority_id,
                    &candidate.path,
                    &candidate.identity,
                    candidate.kind,
                ) {
                Ok(registration) => registration,
                Err(error) => return Ok(Self::storage_item_action_root_rejection(error)),
            };

            let relative_digest = match relative_path_digest(scope_root.path(), &candidate.path) {
                Some(digest) => digest,
                None => {
                    return Ok(Self::storage_item_action_rejected(
                        FfiStorageItemActionReason::InputUnavailable,
                    ));
                }
            };
            let (exclusion_generation, excluded) = {
                match self
                    .storage_exclusions
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .snapshot_for_root(&root_fingerprint(scope_root.identity()))
                {
                    Ok(snapshot) => (
                        snapshot.generation,
                        snapshot.relative_digests.contains(&relative_digest),
                    ),
                    Err(_) => {
                        return Ok(Self::storage_item_action_rejected(
                            FfiStorageItemActionReason::InputUnavailable,
                        ));
                    }
                }
            };
            if excluded {
                return Ok(Self::storage_item_action_rejected(
                    FfiStorageItemActionReason::InputUnavailable,
                ));
            }

            #[cfg(test)]
            self.run_item_action_before_final_recheck();

            let validated_item = match self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .resolve_item(&authority_id, &registration.node_id)
            {
                Ok(item) => item,
                Err(error) => return Ok(Self::storage_item_action_root_rejection(error)),
            };
            if validated_item.identity() != &candidate.identity
                || validated_item.kind() != candidate.kind
                || validated_item.path() != candidate.path.as_path()
            {
                return Ok(Self::storage_item_action_rejected(
                    FfiStorageItemActionReason::IdentityChanged,
                ));
            }
            if action == FfiStorageItemAction::Thumbnail
                || (action == FfiStorageItemAction::QuickLook
                    && validated_item.kind() != SelectedNodeKind::File)
            {
                return Ok(Self::storage_item_action_result(
                    FfiStorageItemActionTerminal::Unsupported,
                    FfiStorageItemActionReason::UnsupportedType,
                ));
            }

            match self.storage_item_action_review_and_exclusion_are_current(
                &review_id,
                &node_id,
                scope_root.identity(),
                &candidate,
                exclusion_generation,
                relative_digest,
            ) {
                Ok(StorageItemActionFinalValidation::Current) => {}
                Ok(StorageItemActionFinalValidation::ReviewChanged) => {
                    return Ok(Self::storage_item_action_rejected(
                        FfiStorageItemActionReason::IdentityChanged,
                    ));
                }
                Ok(StorageItemActionFinalValidation::ExclusionChanged) | Err(()) => {
                    return Ok(Self::storage_item_action_rejected(
                        FfiStorageItemActionReason::InputUnavailable,
                    ));
                }
            }

            let accepted = std::panic::catch_unwind(AssertUnwindSafe(|| {
                callback.dispatch(action, validated_item.path().display().to_string())
            }))
            .unwrap_or(false);
            Ok(if accepted {
                Self::storage_item_action_result(
                    FfiStorageItemActionTerminal::Dispatched,
                    FfiStorageItemActionReason::NotApplicable,
                )
            } else {
                Self::storage_item_action_rejected(
                    FfiStorageItemActionReason::NativeDispatchRejected,
                )
            })
        }))
    }

    /// Quick Look, Show in Finder or Copy Path for one row of the current Large
    /// Files result. The candidate must still be the file the scan reviewed, in
    /// the folder it was scanned in; the verified path exists only for the
    /// immediate native callback.
    pub fn dispatch_large_file_item_action(
        &self,
        authority_id: String,
        candidate_id: String,
        action: FfiStorageItemAction,
        callback: Box<dyn FfiStorageItemActionCallback>,
    ) -> Result<FfiStorageItemActionResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let path = match self.validated_large_file_candidate(&authority_id, &candidate_id) {
                Ok(path) => path,
                Err(reason) => return Ok(Self::storage_item_action_rejected(reason)),
            };

            let accepted = std::panic::catch_unwind(AssertUnwindSafe(|| {
                callback.dispatch(action, path.display().to_string())
            }))
            .unwrap_or(false);
            Ok(if accepted {
                Self::storage_item_action_result(
                    FfiStorageItemActionTerminal::Dispatched,
                    FfiStorageItemActionReason::NotApplicable,
                )
            } else {
                Self::storage_item_action_rejected(
                    FfiStorageItemActionReason::NativeDispatchRejected,
                )
            })
        }))
    }

    /// Show a Large Files summary folder (a VM, model store or library) in Finder, once it
    /// is still the folder this scan summarized. Nothing else is offered for it.
    pub fn dispatch_large_file_folder_action(
        &self,
        authority_id: String,
        folder_id: String,
        action: FfiStorageItemAction,
        callback: Box<dyn FfiStorageItemActionCallback>,
    ) -> Result<FfiStorageItemActionResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            if action != FfiStorageItemAction::RevealInFinder {
                return Ok(Self::storage_item_action_result(
                    FfiStorageItemActionTerminal::Unsupported,
                    FfiStorageItemActionReason::UnsupportedType,
                ));
            }
            let path = match self.validated_large_file_folder(&authority_id, &folder_id) {
                Ok(path) => path,
                Err(reason) => return Ok(Self::storage_item_action_rejected(reason)),
            };
            let accepted = std::panic::catch_unwind(AssertUnwindSafe(|| {
                callback.dispatch(action, path.display().to_string())
            }))
            .unwrap_or(false);
            Ok(if accepted {
                Self::storage_item_action_result(
                    FfiStorageItemActionTerminal::Dispatched,
                    FfiStorageItemActionReason::NotApplicable,
                )
            } else {
                Self::storage_item_action_rejected(
                    FfiStorageItemActionReason::NativeDispatchRejected,
                )
            })
        }))
    }

    /// Settings › Exclusions: every exclusion, newest first.
    pub fn list_exclusions(&self) -> Result<Vec<FfiExclusion>, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let mut store = self
                .storage_exclusions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let paths = store
                .path_records()
                .map_err(|_| Self::storage_exclusions_unavailable())?;
            let older = store
                .digest_records()
                .map_err(|_| Self::storage_exclusions_unavailable())?;
            let mut listed: Vec<FfiExclusion> = paths
                .into_iter()
                .map(Self::ffi_path_exclusion)
                .chain(older.into_iter().map(|record| FfiExclusion {
                    exclusion_id: record.exclusion_id,
                    display_name: record.safe_label,
                    path: String::new(),
                    created_unix_ms: record.created_unix_ms,
                    kind: FfiExclusionKind::SpaceLens,
                }))
                .collect();
            listed.sort_by(|left, right| {
                right
                    .created_unix_ms
                    .cmp(&left.created_unix_ms)
                    .then_with(|| left.exclusion_id.cmp(&right.exclusion_id))
            });
            Ok(listed)
        }))
    }

    /// Exclude a file or folder the user picked. Exclusions only subtract, so the
    /// path never becomes cleanup authority; it is resolved to its real location.
    pub fn add_exclusion_path(&self, path: String) -> Result<FfiExclusionAdd, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let requested = PathBuf::from(&path);
            if !requested.is_absolute() {
                return Err(EmeraldError::PermissionDenied {
                    msg: "Choose a file or folder to exclude".into(),
                });
            }
            let canonical =
                std::fs::canonicalize(&requested).map_err(|_| EmeraldError::PermissionDenied {
                    msg: "Emerald Core couldn't read that location".into(),
                })?;
            self.add_path_exclusion(&canonical)
        }))
    }

    /// Exclude one current Large Files row, or the folder holding it.
    pub fn exclude_large_file_candidate(
        &self,
        authority_id: String,
        candidate_id: String,
        folder: bool,
    ) -> Result<FfiExclusionAdd, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let path = self
                .validated_large_file_candidate(&authority_id, &candidate_id)
                .map_err(|_| EmeraldError::PermissionDenied {
                    msg: "Scan again, then exclude the file".into(),
                })?;
            let target = if folder {
                path.parent()
                    .map(Path::to_path_buf)
                    .ok_or_else(Self::storage_exclusions_unavailable)?
            } else {
                path
            };
            self.add_path_exclusion(&target)
        }))
    }

    /// Whether each path exclusion inside this selected folder still exists.
    pub fn exclusion_states_selected_root(
        &self,
        authority_id: String,
    ) -> Result<Vec<FfiExclusionState>, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let root = self.resolve_selected_root(&authority_id)?;
            let records = self
                .storage_exclusions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .path_records()
                .map_err(|_| Self::storage_exclusions_unavailable())?;
            Ok(records
                .into_iter()
                .filter(|record| Path::new(&record.path).starts_with(root.path()))
                .map(|record| {
                    let presence = match std::fs::symlink_metadata(&record.path) {
                        Ok(_) => FfiExclusionPresence::Found,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            FfiExclusionPresence::Missing
                        }
                        Err(_) => FfiExclusionPresence::Unreadable,
                    };
                    FfiExclusionState {
                        exclusion_id: record.exclusion_id,
                        presence,
                    }
                })
                .collect())
        }))
    }

    /// Persist an exclusion only after resolving an engine-owned review/item
    /// pair against a newly registered exact selected-root authority.
    pub fn exclude_selected_storage_item(
        &self,
        authority_id: String,
        review_id: String,
        node_id: String,
    ) -> Result<FfiStorageExclusion, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            if !Self::is_storage_opaque_id(&review_id) || !Self::is_storage_opaque_id(&node_id) {
                return Err(EmeraldError::PermissionDenied {
                    msg: "Storage exclusion must be selected from a current review".into(),
                });
            }
            let scope_root = self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .resolve_container_node(&authority_id, None)
                .map_err(Self::selected_root_error)?;
            self.storage_exclusions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .relative_digests_for_root(&root_fingerprint(scope_root.identity()))
                .map_err(|_| Self::storage_exclusions_unavailable())?;
            let candidate = self
                .space_lens_review_candidate(&review_id, &node_id, scope_root.identity())
                .ok_or_else(|| EmeraldError::PermissionDenied {
                    msg: "Storage exclusion must be selected from a current review".into(),
                })?;
            let registration = self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .register_node_matching(
                    &authority_id,
                    &candidate.path,
                    &candidate.identity,
                    candidate.kind,
                )
                .map_err(Self::selected_root_error)?;
            let current = self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .resolve_item(&authority_id, &registration.node_id)
                .map_err(Self::selected_root_error)?;
            if current.identity() != &candidate.identity
                || current.kind() != candidate.kind
                || current.path() != candidate.path.as_path()
                || current.safe_label() != candidate.safe_label.as_str()
            {
                return Err(EmeraldError::PermissionDenied {
                    msg: "Storage exclusion must be selected from a current review".into(),
                });
            }
            if current.path() == scope_root.path() {
                return Err(EmeraldError::PermissionDenied {
                    msg: "Storage exclusion must be selected from a current review".into(),
                });
            }
            // A path exclusion, the kind Settings lists and every feature honors.
            let added = self.add_path_exclusion(current.path())?;
            Ok(FfiStorageExclusion {
                exclusion_id: added.exclusion.exclusion_id,
                safe_label: added.exclusion.display_name,
            })
        }))
    }

    /// List only safe labels and opaque IDs belonging to the exact selected
    /// root represented by the active authority.
    pub fn list_selected_storage_exclusions(
        &self,
        authority_id: String,
    ) -> Result<Vec<FfiStorageExclusion>, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let scope_root = self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .resolve_container_node(&authority_id, None)
                .map_err(Self::selected_root_error)?;
            let mut records = self
                .storage_exclusions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .public_records_for_root(&root_fingerprint(scope_root.identity()))
                .map_err(|_| Self::storage_exclusions_unavailable())?;
            let paths = self
                .storage_exclusions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .path_records()
                .map_err(|_| Self::storage_exclusions_unavailable())?;
            records.sort_by(|left, right| {
                left.created_unix_ms
                    .cmp(&right.created_unix_ms)
                    .then_with(|| left.exclusion_id.cmp(&right.exclusion_id))
            });
            let mut listed: Vec<(u64, FfiStorageExclusion)> = records
                .into_iter()
                .map(|record| {
                    (
                        record.created_unix_ms,
                        FfiStorageExclusion {
                            exclusion_id: record.exclusion_id,
                            safe_label: record.safe_label,
                        },
                    )
                })
                .chain(
                    paths
                        .into_iter()
                        .filter(|record| Path::new(&record.path).starts_with(scope_root.path()))
                        .map(|record| {
                            (
                                record.created_unix_ms,
                                FfiStorageExclusion {
                                    exclusion_id: record.exclusion_id,
                                    safe_label: record.display_name,
                                },
                            )
                        }),
                )
                .collect();
            listed.sort_by_key(|(created, _)| *created);
            Ok(listed.into_iter().map(|(_, exclusion)| exclusion).collect())
        }))
    }

    /// Revoke only an exact engine-minted 48-hex exclusion ID. Store failures
    /// and unknown or malformed IDs remain indistinguishable at this boundary.
    pub fn revoke_selected_storage_exclusion(&self, exclusion_id: String) -> bool {
        super::safe_call_or(
            false,
            AssertUnwindSafe(|| {
                let mut exclusions = self
                    .storage_exclusions
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if exclusions.revoke(&exclusion_id).unwrap_or(false) {
                    self.invalidate_space_lens_cleanup_previews();
                    true
                } else {
                    false
                }
            }),
        )
    }

    /// Analyze only a folder registered through the trusted security-scoped
    /// bridge. Drill-down accepts an engine-owned opaque node ID, never a
    /// caller-selected path.
    pub fn analyze_selected_root(
        &self,
        authority_id: String,
        source_review_id: Option<String>,
        node_id: Option<String>,
        max_depth: u8,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiDiskAnalysisResult, EmeraldError> {
        self.analyze_selected_root_in(
            StorageScanMode::Fresh,
            authority_id,
            source_review_id,
            node_id,
            max_depth,
            callback,
            cancel_token,
        )
    }

    /// Show a folder inside the last Storage scan (drill down, back, breadcrumb).
    pub fn browse_selected_root(
        &self,
        authority_id: String,
        source_review_id: Option<String>,
        node_id: Option<String>,
        max_depth: u8,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiDiskAnalysisResult, EmeraldError> {
        self.analyze_selected_root_in(
            StorageScanMode::Browse,
            authority_id,
            source_review_id,
            node_id,
            max_depth,
            callback,
            cancel_token,
        )
    }

    /// Capture the deletion preview of the rows a person chose, right before the confirmation.
    /// Rows that changed since they were shown, or whose deletion preview cannot be captured, are
    /// refused; the review keeps the preview of the admitted ones, which cleanup requires.
    pub fn prepare_space_lens_cleanup(
        &self,
        authority_id: String,
        review_id: String,
        candidate_ids: Vec<String>,
    ) -> Result<FfiStorageCleanupPreparation, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            if !Self::is_storage_opaque_id(&review_id) || candidate_ids.is_empty() {
                return Err(Self::storage_cleanup_rejected());
            }
            let (root_identity, chosen) = {
                let reviews = self
                    .space_lens_reviews
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let review = reviews
                    .get(&review_id)
                    .filter(|review| review.captured_at.elapsed() <= Self::SPACE_LENS_REVIEW_TTL)
                    .ok_or_else(Self::storage_cleanup_rejected)?;
                let mut seen = HashSet::new();
                let mut chosen = Vec::with_capacity(candidate_ids.len());
                for id in &candidate_ids {
                    if !Self::is_storage_opaque_id(id) || !seen.insert(id.clone()) {
                        return Err(Self::storage_cleanup_rejected());
                    }
                    let candidate = review
                        .candidates
                        .get(id)
                        .filter(|candidate| candidate.removable)
                        .cloned()
                        .ok_or_else(Self::storage_cleanup_rejected)?;
                    chosen.push((id.clone(), candidate));
                }
                (review.root_identity.clone(), chosen)
            };
            let scope_root = self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .resolve_container_node(&authority_id, None)
                .map_err(|_| Self::storage_cleanup_rejected())?;
            if scope_root.identity() != &root_identity {
                return Err(Self::storage_cleanup_rejected());
            }
            let mut refused = Vec::new();
            let mut admitted = HashMap::new();
            for (id, candidate) in chosen.iter().cloned() {
                let mut roots = self
                    .selected_roots
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let current = roots
                    .register_node_matching(
                        &authority_id,
                        &candidate.path,
                        &candidate.identity,
                        candidate.kind,
                    )
                    .and_then(|node| roots.resolve_item(&authority_id, &node.node_id));
                drop(roots);
                match current {
                    Ok(current)
                        if current.path() == candidate.path.as_path()
                            && current.identity() == &candidate.identity
                            && current.kind() == candidate.kind =>
                    {
                        admitted.insert(id, candidate);
                    }
                    _ => refused.push(id),
                }
            }
            let mut issues = Vec::new();
            let preview = self.capture_space_lens_preview(
                &mut admitted,
                &mut [],
                &mut issues,
                scope_root.path(),
            )?;
            for (id, candidate) in &admitted {
                if !candidate.removable {
                    refused.push(id.clone());
                }
            }
            let admitted_ids: Vec<String> = chosen
                .iter()
                .map(|(id, _)| id)
                .filter(|id| {
                    admitted
                        .get(*id)
                        .is_some_and(|candidate| candidate.removable)
                })
                .cloned()
                .collect();
            let _capability = self
                .space_lens_cleanup_capabilities
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut reviews = self
                .space_lens_reviews
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let review = reviews
                .get_mut(&review_id)
                .ok_or_else(Self::storage_cleanup_rejected)?;
            for id in &refused {
                if let Some(candidate) = review.candidates.get_mut(id) {
                    candidate.removable = false;
                }
            }
            review.cleanup_preview = preview;
            let order: HashMap<&String, usize> = candidate_ids
                .iter()
                .enumerate()
                .map(|(index, id)| (id, index))
                .collect();
            refused.sort_by_key(|id| order.get(id).copied().unwrap_or(usize::MAX));
            Ok(FfiStorageCleanupPreparation {
                admitted_ids,
                refused_ids: refused,
            })
        }))
    }

    // ─────────────────────────────────────────
    // F5: Secure file shredder
    // ─────────────────────────────────────────
}

impl EmeraldEngine {
    /// Analyze only a folder registered through the trusted security-scoped bridge. Drill-down
    /// accepts an engine-owned opaque node ID, never a caller-selected path. `Browse` serves a
    /// folder the last scan kept and walks only one whose contents it did not keep.
    #[allow(clippy::too_many_arguments)]
    fn analyze_selected_root_in(
        &self,
        mode: StorageScanMode,
        authority_id: String,
        source_review_id: Option<String>,
        node_id: Option<String>,
        max_depth: u8,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiDiskAnalysisResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            #[cfg(test)]
            self.run_selected_storage_before_progress_guard();
            #[cfg(test)]
            let _progress_test_guard = super::progress::progress_test_guard();
            let progress = BoundedProgressSender::new(callback);
            progress.send(FfiProgressInfo {
                current: 0,
                total: 0,
                message: "storage.enumerating".into(),
                percentage: 0.0,
            });

            let scope_root = self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .resolve_container_node(&authority_id, None);
            let scope_root = match scope_root {
                Ok(scope_root) => scope_root,
                Err(error) => {
                    progress.send(FfiProgressInfo {
                        current: 0,
                        total: 0,
                        message: "storage.partial".into(),
                        percentage: 0.0,
                    });
                    return Err(Self::selected_root_error(error));
                }
            };

            let identity_partial = |current_label: String| {
                progress.send(FfiProgressInfo {
                    current: 0,
                    total: 0,
                    message: "storage.partial".into(),
                    percentage: 0.0,
                });
                Ok(FfiDiskAnalysisResult {
                    current_node_id: Self::new_storage_candidate_id()?,
                    current_label,
                    review_id: Self::new_storage_candidate_id()?,
                    entries: Vec::new(),
                    total_size: 0,
                    total_files: 0,
                    total_folders: 0,
                    category_summaries: Vec::new(),
                    coverage: FfiStorageCoverage {
                        terminal: FfiScanTerminal::Partial,
                        issue_reasons: vec![FfiScanIssueReason::IdentityChanged],
                        reviewed_entries: 0,
                        unavailable_entries: 0,
                        skipped_entries: 0,
                        consent_guarded_entries: 0,
                    },
                })
            };

            let (root, current_node_id, registry_node_id) =
                match (source_review_id.as_deref(), node_id.as_deref()) {
                    (None, None) => (scope_root.clone(), Self::new_storage_candidate_id()?, None),
                    (Some(review_id), Some(node_id))
                        if Self::is_storage_opaque_id(review_id)
                            && Self::is_storage_opaque_id(node_id) =>
                    {
                        let Some(candidate) = self.space_lens_review_candidate(
                            review_id,
                            node_id,
                            scope_root.identity(),
                        ) else {
                            return identity_partial(scope_root.safe_label().to_owned());
                        };
                        if candidate.kind != SelectedNodeKind::Directory {
                            return identity_partial(candidate.safe_label);
                        }
                        let registration = self
                            .selected_roots
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .register_node_matching(
                                &authority_id,
                                &candidate.path,
                                &candidate.identity,
                                candidate.kind,
                            );
                        let Ok(registration) = registration else {
                            return identity_partial(candidate.safe_label);
                        };
                        let lease = self
                            .selected_roots
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .resolve_container_node(&authority_id, Some(&registration.node_id));
                        let Ok(lease) = lease else {
                            return identity_partial(candidate.safe_label);
                        };
                        if lease.identity() != &candidate.identity
                            || lease.kind() != candidate.kind
                            || lease.safe_label() != candidate.safe_label
                        {
                            return identity_partial(candidate.safe_label);
                        }
                        (lease, node_id.to_owned(), Some(registration.node_id))
                    }
                    _ => return identity_partial(scope_root.safe_label().to_owned()),
                };
            let current_label = root.safe_label().to_owned();
            let exclusion_snapshot = self
                .storage_exclusions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .snapshot_for_root(&root_fingerprint(scope_root.identity()));
            let path_exclusions = self.path_exclusions();
            let (exclusion_digests, exclusion_generation, exclusions_available) =
                match (exclusion_snapshot, &path_exclusions) {
                    (Ok(snapshot), Ok(_)) => {
                        (snapshot.relative_digests, Some(snapshot.generation), true)
                    }
                    _ => (HashSet::new(), None, false),
                };
            let path_exclusions = path_exclusions.unwrap_or_default();
            if !exclusions_available {
                self.invalidate_space_lens_cleanup_previews();
            };

            let kept_level = match mode {
                StorageScanMode::Browse => self.kept_storage_level(
                    scope_root.identity(),
                    root.path(),
                    exclusion_generation,
                ),
                StorageScanMode::Fresh => None,
            };
            let walked = kept_level.is_none();
            let outcome = if let Some(level) = kept_level {
                let reviewed_entries = level.children.len() as u64;
                crate::scanner::disk_analyzer::DiskAnalysisOutcome {
                    usage: vec![level],
                    cancelled: false,
                    input_unavailable: false,
                    finding_limit_exceeded: false,
                    coverage: crate::scanner::filesystem_inventory::StorageCoverage {
                        reviewed_entries,
                        ..Default::default()
                    },
                }
            } else {
                let analyzer = DiskAnalyzer::with_max_depth(max_depth as usize);
                #[cfg(test)]
                self.storage_walks.fetch_add(1, Ordering::SeqCst);
                match analyzer.analyze_controlled_descriptor_retaining(
                    root.handle(),
                    root.path(),
                    self.space_lens_tree_budget.load(Ordering::SeqCst),
                    || cancel_token.is_cancelled(),
                    |inventory_progress| {
                        if inventory_progress.reviewed_entries > 0
                            && inventory_progress.reviewed_entries.is_multiple_of(64)
                        {
                            progress.send(FfiProgressInfo {
                                current: inventory_progress.reviewed_entries,
                                total: 0,
                                message: "storage.enumerating".into(),
                                percentage: 0.0,
                            });
                        }
                    },
                    |path, _| {
                        path_exclusions.covers(path)
                            || relative_path_digest(scope_root.path(), path)
                                .is_some_and(|digest| exclusion_digests.contains(&digest))
                    },
                ) {
                    Ok(outcome) => outcome,
                    Err(_) => {
                        progress.send(FfiProgressInfo {
                            current: 0,
                            total: 0,
                            message: "storage.partial".into(),
                            percentage: 0.0,
                        });
                        return Ok(FfiDiskAnalysisResult {
                            current_node_id,
                            current_label,
                            review_id: Self::new_storage_candidate_id()?,
                            entries: Vec::new(),
                            total_size: 0,
                            total_files: 0,
                            total_folders: 0,
                            category_summaries: Vec::new(),
                            coverage: FfiStorageCoverage {
                                terminal: FfiScanTerminal::Partial,
                                issue_reasons: vec![FfiScanIssueReason::InputUnavailable],
                                reviewed_entries: 0,
                                unavailable_entries: 1,
                                skipped_entries: 0,
                                consent_guarded_entries: 0,
                            },
                        });
                    }
                }
            };
            let results = outcome.usage;
            let current = self
                .selected_roots
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .resolve_container_node(&authority_id, registry_node_id.as_deref());
            let root_unchanged =
                matches!(current, Ok(ref current) if current.identity() == root.identity());
            if !root_unchanged {
                let current_usage = results.first();
                let mut issue_reasons = vec![FfiScanIssueReason::IdentityChanged];
                if outcome.input_unavailable {
                    issue_reasons.push(FfiScanIssueReason::InputUnavailable);
                }
                if outcome.finding_limit_exceeded {
                    issue_reasons.push(FfiScanIssueReason::FindingLimitExceeded);
                }
                if !exclusions_available
                    && !issue_reasons.contains(&FfiScanIssueReason::InputUnavailable)
                {
                    issue_reasons.push(FfiScanIssueReason::InputUnavailable);
                }
                let entries = current_usage
                    .map(|usage| {
                        usage
                            .children
                            .iter()
                            .take(Self::MAX_SPACE_LENS_CANDIDATES)
                            .map(|child| Self::unactionable_storage_entry(child, &current_label))
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                let category_summaries = current_usage
                    .map(|usage| {
                        usage
                            .category_usage
                            .iter()
                            .map(|summary| FfiStorageCategorySummary {
                                category: Self::storage_category_to_ffi(summary.category),
                                bytes: summary.bytes,
                                file_count: summary.file_count,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                progress.send(FfiProgressInfo {
                    current: outcome.coverage.reviewed_entries,
                    total: 0,
                    message: "storage.partial".into(),
                    percentage: 0.0,
                });
                return Ok(FfiDiskAnalysisResult {
                    current_node_id,
                    current_label,
                    review_id: Self::new_storage_candidate_id()?,
                    entries,
                    total_size: current_usage.map_or(0, |usage| usage.size),
                    total_files: current_usage.map_or(0, |usage| usage.file_count),
                    total_folders: current_usage.map_or(0, |usage| usage.folder_count),
                    category_summaries,
                    coverage: FfiStorageCoverage {
                        terminal: FfiScanTerminal::Partial,
                        issue_reasons,
                        reviewed_entries: outcome.coverage.reviewed_entries,
                        unavailable_entries: outcome.coverage.unavailable_entries,
                        skipped_entries: outcome.coverage.skipped_entries,
                        consent_guarded_entries: outcome.coverage.consent_guarded_entries,
                    },
                });
            }

            let mut entries = Vec::new();
            let mut candidates = HashMap::new();
            let mut issue_reasons = if outcome.input_unavailable || !exclusions_available {
                vec![FfiScanIssueReason::InputUnavailable]
            } else {
                Vec::new()
            };
            let current_usage = results.first();
            if let Some(current_usage) = current_usage {
                if outcome.finding_limit_exceeded {
                    issue_reasons.push(FfiScanIssueReason::FindingLimitExceeded);
                }
                for usage in current_usage
                    .children
                    .iter()
                    .take(Self::MAX_SPACE_LENS_CANDIDATES)
                {
                    if exclusions_available {
                        self.publicize_selected_disk_usage(
                            &authority_id,
                            usage,
                            &mut entries,
                            &mut candidates,
                            &mut issue_reasons,
                        )?;
                    } else {
                        entries.push(Self::unactionable_storage_entry(usage, &current_label)?);
                    }
                }
            }

            let total_size = current_usage.map_or(0, |usage| usage.size);
            let total_files = current_usage.map_or(0, |usage| usage.file_count);
            let total_folders = current_usage.map_or(0, |usage| usage.folder_count);
            let category_summaries = current_usage
                .map(|usage| {
                    usage
                        .category_usage
                        .iter()
                        .map(|summary| FfiStorageCategorySummary {
                            category: Self::storage_category_to_ffi(summary.category),
                            bytes: summary.bytes,
                            file_count: summary.file_count,
                        })
                        .collect()
                })
                .unwrap_or_default();

            let review_id = if candidates.is_empty() {
                Self::new_storage_candidate_id()?
            } else {
                // A browsed folder captures no deletion preview (that walks every row again): the
                // rows a person picks are captured right before the confirmation (prepare).
                let cleanup_preview = match mode {
                    StorageScanMode::Fresh => self.capture_space_lens_preview(
                        &mut candidates,
                        &mut entries,
                        &mut issue_reasons,
                        scope_root.path(),
                    )?,
                    StorageScanMode::Browse => self.capture_cleanup_preview_with_roots(
                        FfiFeature::SpaceLensDelete,
                        Vec::new(),
                        vec![scope_root.path().to_path_buf()],
                    )?,
                };
                let mut exclusions = self
                    .storage_exclusions
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let final_snapshot =
                    exclusions.locked_snapshot_for_root(&root_fingerprint(scope_root.identity()));
                match final_snapshot {
                    Ok(final_snapshot)
                        if exclusion_generation == Some(final_snapshot.snapshot.generation) =>
                    {
                        let _capability = self
                            .space_lens_cleanup_capabilities
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        let review_id = self.install_space_lens_review(
                            scope_root.identity().clone(),
                            candidates.clone(),
                            cleanup_preview,
                            final_snapshot.snapshot.generation,
                        )?;
                        review_id
                    }
                    final_snapshot => {
                        if let Ok(final_snapshot) = &final_snapshot {
                            let newly_excluded_ids: HashSet<String> = current_usage
                                .into_iter()
                                .flat_map(|usage| {
                                    usage.children.iter().take(Self::MAX_SPACE_LENS_CANDIDATES)
                                })
                                .zip(entries.iter())
                                .filter(|(usage, _)| {
                                    relative_path_digest(scope_root.path(), &usage.path)
                                        .is_some_and(|digest| {
                                            final_snapshot
                                                .snapshot
                                                .relative_digests
                                                .contains(&digest)
                                        })
                                })
                                .map(|(_, entry)| entry.node_id.clone())
                                .collect();
                            entries.retain(|entry| !newly_excluded_ids.contains(&entry.node_id));
                        }
                        for entry in &mut entries {
                            entry.removable = false;
                        }
                        candidates.clear();
                        if !issue_reasons.contains(&FfiScanIssueReason::InputUnavailable) {
                            issue_reasons.push(FfiScanIssueReason::InputUnavailable);
                        }
                        let _capability = self
                            .space_lens_cleanup_capabilities
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        let mut reviews = self
                            .space_lens_reviews
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        match &final_snapshot {
                            Ok(final_snapshot) => Self::retain_live_space_lens_reviews(
                                &mut reviews,
                                Instant::now(),
                                Some(final_snapshot.snapshot.generation),
                            ),
                            Err(_) => reviews.clear(),
                        }
                        self.cleanup_previews
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .remove(&FfiFeature::SpaceLensDelete);
                        self.storage_cleanup_previews
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .remove(&FfiFeature::SpaceLensDelete);
                        Self::new_storage_candidate_id()?
                    }
                }
            };

            let terminal = if outcome.cancelled {
                FfiScanTerminal::Cancelled
            } else if issue_reasons.is_empty() {
                FfiScanTerminal::Completed
            } else {
                FfiScanTerminal::Partial
            };

            let terminal_message = match terminal {
                FfiScanTerminal::Completed => "storage.completed",
                FfiScanTerminal::Partial => "storage.partial",
                FfiScanTerminal::Cancelled => "storage.cancelled",
                FfiScanTerminal::Unsupported => "storage.unsupported",
            };
            progress.send(FfiProgressInfo {
                current: outcome.coverage.reviewed_entries,
                total: 0,
                message: terminal_message.into(),
                percentage: if terminal == FfiScanTerminal::Completed {
                    100.0
                } else {
                    0.0
                },
            });

            if walked && !outcome.cancelled {
                self.keep_storage_tree(
                    scope_root.identity(),
                    scope_root.path(),
                    root.path(),
                    exclusion_generation,
                    results,
                );
            }

            Ok(FfiDiskAnalysisResult {
                current_node_id,
                current_label,
                review_id,
                entries,
                total_size,
                total_files,
                total_folders,
                category_summaries,
                coverage: FfiStorageCoverage {
                    terminal,
                    issue_reasons,
                    reviewed_entries: outcome.coverage.reviewed_entries,
                    unavailable_entries: outcome.coverage.unavailable_entries,
                    skipped_entries: outcome.coverage.skipped_entries,
                    consent_guarded_entries: outcome.coverage.consent_guarded_entries,
                },
            })
        }))
    }

    /// One level of the kept tree: the folder at `path` and its entries, when the last scan of
    /// this folder (same identity, same exclusions) kept all of them.
    fn kept_storage_level(
        &self,
        root_identity: &FileIdentity,
        path: &std::path::Path,
        exclusion_generation: Option<[u8; 32]>,
    ) -> Option<crate::scanner::disk_analyzer::DiskUsage> {
        let tree = self
            .space_lens_tree
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let kept = tree.as_ref().filter(|kept| {
            kept.root_identity == *root_identity
                && kept.exclusion_generation == exclusion_generation
        })?;
        let node = kept.node(path)?;
        if node.kind != crate::scanner::disk_analyzer::StorageEntryKind::Folder
            || !node.children_complete
        {
            return None;
        }
        let mut level = node.without_children();
        level.children = node
            .children
            .iter()
            .map(crate::scanner::disk_analyzer::DiskUsage::without_children)
            .collect();
        Some(level)
    }

    /// Keeps what a walk found: a scan of the chosen folder replaces the tree; a walk of a folder
    /// inside it (one the scan did not keep) is added in its place while the memory limit allows.
    fn keep_storage_tree(
        &self,
        root_identity: &FileIdentity,
        scope_root: &std::path::Path,
        walked: &std::path::Path,
        exclusion_generation: Option<[u8; 32]>,
        mut usage: Vec<crate::scanner::disk_analyzer::DiskUsage>,
    ) {
        let Some(level) = usage.pop() else { return };
        let budget = self.space_lens_tree_budget.load(Ordering::SeqCst);
        let mut tree = self
            .space_lens_tree
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if walked == scope_root {
            *tree = Some(RetainedStorageTree {
                root_identity: root_identity.clone(),
                exclusion_generation,
                nodes: level.kept_entries(),
                root: level,
            });
            return;
        }
        let Some(kept) = tree.as_mut().filter(|kept| {
            kept.root_identity == *root_identity
                && kept.exclusion_generation == exclusion_generation
        }) else {
            return;
        };
        let added = level.kept_entries();
        let nodes = kept.nodes;
        let Some(node) = kept.node_mut(walked) else {
            return;
        };
        let total = nodes - node.kept_entries() + added;
        if total > budget {
            return;
        }
        *node = level;
        kept.nodes = total;
    }
}

#[cfg(test)]
impl EmeraldEngine {
    fn storage_walk_count(&self) -> usize {
        self.storage_walks.load(Ordering::SeqCst)
    }

    fn set_space_lens_tree_budget(&self, nodes: usize) {
        self.space_lens_tree_budget.store(nodes, Ordering::SeqCst);
    }

    fn space_lens_tree_node_count(&self) -> usize {
        self.space_lens_tree
            .lock()
            .unwrap()
            .as_ref()
            .map_or(0, |tree| tree.nodes)
    }
}

// Permanent shredding is intentionally absent from the App Store API.
#[cfg(not(feature = "app-store"))]
impl EmeraldEngine {
    /// Legacy raw-path entry point. Paths are not confirmation capabilities and
    /// therefore cannot authorize a Shredder mutation.
    pub fn shred_files(
        &self,
        _paths: Vec<String>,
        _passes: u8,
    ) -> Result<FfiShredResult, EmeraldError> {
        Err(EmeraldError::PermissionDenied {
            msg: "raw Shredder paths are not an execution authority; prepare and execute a token"
                .into(),
        })
    }

    pub fn prepare_shred_files(
        &self,
        paths: Vec<String>,
        passes: u8,
    ) -> Result<String, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            self.prepare_shred_capability(paths, passes)
        }))
    }

    pub fn execute_shred_files(&self, token: String) -> Result<FfiShredResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let execution = self.execute_shred_capability(token)?;
            record_shred_execution_to(&crate::activity::ActivityLog::new(), &execution);
            Ok(execution.result)
        }))
    }

    pub fn revoke_shred_files(&self, token: String) -> bool {
        self.revoke_shred_capability(token)
    }
}

#[uniffi::export]
impl EmeraldEngine {
    // ─────────────────────────────────────────
    // F6: Large and old files scanner
    // ─────────────────────────────────────────

    /// Scan one explicitly selected folder for files satisfying both size and
    /// age criteria. The result contains opaque candidates and safe labels.
    /// `min_size_bytes` is exact, so the app's "100 MB" means 100,000,000 bytes.
    pub fn scan_large_old_files_selected_root(
        &self,
        authority_id: String,
        min_size_bytes: u64,
        min_age_days: u64,
        max_results: u32,
        cancel_token: &CancellationToken,
    ) -> Result<FfiLargeFileScanResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let criteria = FindCriteria {
                min_size: min_size_bytes,
                min_age_days,
                max_results: (max_results as usize).min(4096),
            };
            self.scan_selected_large_files(
                &authority_id,
                SelectedLargeFileMode::LargeAndOld(criteria),
                cancel_token,
            )
        }))
    }

    /// Scan one explicitly selected folder for large files at least `min_size_bytes` long.
    pub fn scan_large_files_selected_root(
        &self,
        authority_id: String,
        min_size_bytes: u64,
        max_results: u32,
        cancel_token: &CancellationToken,
    ) -> Result<FfiLargeFileScanResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            self.scan_selected_large_files(
                &authority_id,
                SelectedLargeFileMode::Large {
                    min_size: min_size_bytes,
                    max_results: (max_results as usize).min(4096),
                },
                cancel_token,
            )
        }))
    }

    /// Scan one explicitly selected folder for old files.
    pub fn scan_old_files_selected_root(
        &self,
        authority_id: String,
        min_age_days: u64,
        max_results: u32,
        cancel_token: &CancellationToken,
    ) -> Result<FfiLargeFileScanResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            self.scan_selected_large_files(
                &authority_id,
                SelectedLargeFileMode::Old {
                    min_age_days,
                    max_results: (max_results as usize).min(4096),
                },
                cancel_token,
            )
        }))
    }

    // ─────────────────────────────────────────
    // F7: Mail attachments scanner
    // ─────────────────────────────────────────

    /// Scan for mail attachments above a size threshold
    pub fn scan_mail_attachments(
        &self,
        min_size_mb: u64,
    ) -> Result<FfiMailScanResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let min_size = min_size_mb * 1024 * 1024;
            let cleaner = MailCleaner::new().map_err(EmeraldError::from)?;
            let attachments = cleaner
                .scan_attachments(min_size.max(crate::mail::MIN_SCAN_THRESHOLD))
                .map_err(EmeraldError::from)?;

            let total_size = attachments.iter().map(|a| a.size).sum();

            self.install_cleanup_preview_entries(
                FfiFeature::MailAttachmentsClean,
                attachments.iter().map(|attachment| {
                    (
                        attachment.path.clone(),
                        attachment.size,
                        attachment.is_safe_to_delete(),
                    )
                }),
            )?;

            Ok(FfiMailScanResult {
                attachments: attachments
                    .into_iter()
                    .map(|a| {
                        let is_safe_to_delete = a.is_safe_to_delete();
                        FfiMailAttachment {
                            path: a.path.display().to_string(),
                            size: a.size,
                            subject: a.subject,
                            date: a.date,
                            recoverability: a.recoverability.label().to_string(),
                            is_safe_to_delete,
                        }
                    })
                    .collect(),
                total_size,
            })
        }))
    }

    // ─────────────────────────────────────────
    // F8: Threat quarantine / delete
    // ─────────────────────────────────────────

    /// Quarantine a detected threat only while the same selected folder is
    /// actively authorized. Permanent deletion is not an App Store action.
    pub fn handle_threat_selected_root(
        &self,
        authority_id: String,
        finding_id: String,
        action: FfiQuarantineAction,
    ) -> FfiQuarantineResult {
        if malware_action_mode(action).is_err() {
            return FfiQuarantineResult {
                finding_id,
                threat_family: "Detected threat".into(),
                action,
                terminal: FfiQuarantineTerminal::Rejected,
                success: false,
                reason: Some(FfiQuarantineReason::ActionNotAllowed),
            };
        }
        let root = match self.resolve_selected_root(&authority_id) {
            Ok(root) => root,
            Err(_) => {
                return FfiQuarantineResult {
                    finding_id,
                    threat_family: "Detected threat".into(),
                    action,
                    terminal: FfiQuarantineTerminal::Rejected,
                    success: false,
                    reason: Some(FfiQuarantineReason::FindingUnavailable),
                };
            }
        };
        match self.consume_threat_remediation_preview(&finding_id, action, Some(root.identity())) {
            Ok(capability) => {
                let execution = capability.execute_controlled(|| false);
                FfiQuarantineResult::from_execution(finding_id, action, execution)
            }
            Err(_) => FfiQuarantineResult {
                finding_id,
                threat_family: "Detected threat".into(),
                action,
                terminal: FfiQuarantineTerminal::Rejected,
                success: false,
                reason: Some(FfiQuarantineReason::FindingUnavailable),
            },
        }
    }

    // ─────────────────────────────────────────
    // F9: Cleanup with progress
    // ─────────────────────────────────────────

    /// Return quarantined objects through short-lived opaque review IDs. Raw
    /// original/quarantine paths and local recovery metadata remain in Rust.
    pub fn list_quarantined_items(&self) -> Result<Vec<FfiQuarantineItem>, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let previews =
                crate::protection::quarantine::prepare_quarantine_reviews().map_err(|_| {
                    EmeraldError::InternalError {
                        msg: "quarantine inventory is unavailable".into(),
                    }
                })?;
            self.install_and_publicize_quarantine_reviews(previews, Self::new_quarantine_item_id)
        }))
    }

    /// Consume one explicit quarantine review capability. There is no
    /// permanent-delete fallback for restore/ignore failures.
    pub fn handle_quarantined_item(
        &self,
        item_id: String,
        action: FfiQuarantineReviewAction,
    ) -> FfiQuarantineReviewResult {
        let capability = match self.consume_quarantine_review_preview(&item_id, action) {
            Ok(capability) => capability,
            Err(_) => {
                return FfiQuarantineReviewResult {
                    item_id,
                    action,
                    terminal: FfiQuarantineReviewTerminal::Rejected,
                    success: false,
                    reason: Some(FfiQuarantineReviewReason::ItemUnavailable),
                };
            }
        };
        let result = capability.execute();
        let terminal = match result.terminal {
            crate::protection::quarantine::QuarantineReviewTerminal::Completed => {
                FfiQuarantineReviewTerminal::Completed
            }
            crate::protection::quarantine::QuarantineReviewTerminal::Rejected => {
                FfiQuarantineReviewTerminal::Rejected
            }
            crate::protection::quarantine::QuarantineReviewTerminal::Partial => {
                FfiQuarantineReviewTerminal::Partial
            }
        };
        let reason = result.reason.map(|reason| match reason {
            crate::protection::quarantine::QuarantineReviewReason::IdentityChanged => {
                FfiQuarantineReviewReason::IdentityChanged
            }
            crate::protection::quarantine::QuarantineReviewReason::DestinationOccupied => {
                FfiQuarantineReviewReason::DestinationOccupied
            }
            crate::protection::quarantine::QuarantineReviewReason::IgnoreUnsupported => {
                FfiQuarantineReviewReason::IgnoreUnsupported
            }
            crate::protection::quarantine::QuarantineReviewReason::IgnoreStateUnavailable => {
                FfiQuarantineReviewReason::IgnoreStateUnavailable
            }
            crate::protection::quarantine::QuarantineReviewReason::MetadataRetained => {
                FfiQuarantineReviewReason::MetadataRetained
            }
            crate::protection::quarantine::QuarantineReviewReason::OperationFailed => {
                FfiQuarantineReviewReason::OperationFailed
            }
        });
        FfiQuarantineReviewResult {
            item_id,
            action,
            terminal,
            success: result.success,
            reason,
        }
    }

    /// Delete files with progress reporting and cancellation
    pub fn cleanup_with_progress(
        &self,
        file_paths: Vec<String>,
        options: FfiCleanupOptions,
        feature: FfiFeature,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let (cleaner, plan) = self.prepare_ffi_cleanup_plan(file_paths, &options, feature)?;
            let operation = plan.operation();

            let total = plan.len() as u64;
            let progress = BoundedProgressSender::new(callback);

            progress.send(FfiProgressInfo {
                current: 0,
                total,
                message: "Starting cleanup...".into(),
                percentage: 0.0,
            });

            if cancel_token.is_cancelled() {
                return Err(EmeraldError::InternalError {
                    msg: "Cleanup cancelled".into(),
                });
            }

            let result = cleaner
                .execute_cleanup_with_controls(
                    plan,
                    |idx, total, path| {
                        let pct = if total > 0 {
                            ((idx + 1) as f64 / total as f64) * 100.0
                        } else {
                            100.0
                        };

                        progress.send(FfiProgressInfo {
                            current: idx + 1,
                            total,
                            message: format!("Cleaning: {}", path.display()),
                            percentage: pct,
                        });
                    },
                    || cancel_token.is_cancelled(),
                )
                .map_err(EmeraldError::from)?;

            progress.send(FfiProgressInfo {
                current: total,
                total,
                message: "Cleanup complete".into(),
                percentage: 100.0,
            });

            if !options.dry_run {
                record_cleanup_for_feature_to(
                    &crate::activity::ActivityLog::new(),
                    feature,
                    &result,
                );
            }

            Ok(Self::ffi_cleanup_result(result, operation, options.dry_run))
        }))
    }

    // ─────────────────────────────────────────
    // F10: Smart Scan (5-axis)
    // ─────────────────────────────────────────

    /// Run comprehensive 5-axis Smart Care scan
    pub fn smart_scan(&self) -> Result<FfiSmartScanResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            self.run_smart_scan(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                false,
            )))
        }))
    }

    /// Run Smart Care with a cancellation token owned by the caller.
    pub fn smart_scan_cancellable(
        &self,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSmartScanResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            self.run_smart_scan(cancel_token.shared())
        }))
    }

    // ─────────────────────────────────────────
    // F12: Downloads scanner
    // ─────────────────────────────────────────

    /// Capture-name candidates in the explicitly granted folder only. Filename
    /// matching is not a claim that personal content is safe to discard.
    /// Shares the selected file review record; categories remain backend-owned.
    pub fn scan_screenshots_selected_root(
        &self,
        authority_id: String,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSelectedDownloadsReview, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let sender = BoundedProgressSender::new(callback);
            let root = self.resolve_selected_root(&authority_id)?;
            let mut outcome = DownloadsScanner::screenshots_only()
                .scan_selected_root_controlled_with_observer(
                    root.path(),
                    root.identity(),
                    SelectedDownloadsBudget::default(),
                    || cancel_token.is_cancelled(),
                    |progress| {
                        sender.send(Self::selected_download_progress_info(
                            progress,
                            SelectedDownloadsBudget::default().max_entries(),
                        ))
                    },
                )
                .map_err(|_| EmeraldError::PermissionDenied {
                    msg: "Selected capture folder could not be reviewed".into(),
                })?;
            let cleanup_available = !root.is_read_only()
                && !outcome.cancelled
                && matches!(self.resolve_selected_root(&authority_id),
                Ok(current) if current.identity() == root.identity() && !outcome.identity_changed);
            if self.resolve_selected_root(&authority_id).is_err() {
                outcome.identity_changed = true;
            }
            self.publicize_selected_file_review(
                &root,
                outcome,
                cleanup_available,
                FfiFeature::ScreenshotsClean,
                || {},
            )
        }))
    }

    /// Review top-level cleanup candidates in one user-selected folder. The
    /// result is default-unselected and exposes only opaque IDs and safe labels.
    pub fn scan_downloads_selected_root(
        &self,
        authority_id: String,
        old_days: u64,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSelectedDownloadsReview, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let sender = BoundedProgressSender::new(callback);
            let budget = SelectedDownloadsBudget::default();
            let max_entries = budget.max_entries();
            let last_percentage = std::cell::Cell::new(0.0_f64);
            let last_current = std::cell::Cell::new(0_u64);
            let result =
                self.scan_selected_downloads(&authority_id, old_days, cancel_token, |progress| {
                    let info = Self::selected_download_progress_info(progress, max_entries);
                    last_percentage.set(info.percentage);
                    last_current.set(info.current);
                    sender.send(info);
                })?;
            let (message, percentage) = match result.terminal {
                FfiScanTerminal::Completed => ("Review complete", 100.0),
                FfiScanTerminal::Partial => ("Review incomplete", last_percentage.get()),
                FfiScanTerminal::Cancelled => ("Review cancelled", last_percentage.get()),
                FfiScanTerminal::Unsupported => ("Review unsupported", last_percentage.get()),
            };
            sender.send(FfiProgressInfo {
                current: last_current.get(),
                total: max_entries,
                message: message.into(),
                percentage,
            });
            Ok(result)
        }))
    }

    /// Scan for reclaimable developer tool caches (Xcode, npm, cargo, …).
    pub fn scan_dev_junk(&self) -> Result<FfiDevJunkScanResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let result = crate::scanner::DevJunkScanner::new()
                .scan()
                .map_err(EmeraldError::from)?;

            Ok(FfiDevJunkScanResult {
                items: result
                    .items
                    .into_iter()
                    .map(|item| FfiDevJunkItem {
                        path: item.path.display().to_string(),
                        size: item.size,
                        category: item.category.display_name().to_string(),
                        description: item.category.description().to_string(),
                    })
                    .collect(),
                total_size: result.total_size,
                category_breakdown: result
                    .category_breakdown
                    .into_iter()
                    .map(|(name, size, count)| FfiDevJunkCategory {
                        name,
                        size,
                        count: count as u32,
                    })
                    .collect(),
            })
        }))
    }

    /// Delete the selected developer caches, returning bytes reclaimed.
    ///
    /// The scan is re-run server-side and only paths it re-identifies as dev
    /// caches are eligible — the client cannot ask us to delete an arbitrary
    /// path. `dry_run` reports the would-be total without deleting.
    pub fn clean_dev_junk(
        &self,
        paths: Vec<String>,
        dry_run: bool,
    ) -> Result<FfiDevJunkCleanResult, EmeraldError> {
        Self::require_legacy_cleanup_authority(FfiFeature::DevJunkClean)?;
        super::safe_call(AssertUnwindSafe(|| {
            let scanner = crate::scanner::DevJunkScanner::new();
            let result = scanner.scan().map_err(EmeraldError::from)?;

            let requested: std::collections::HashSet<String> = paths.into_iter().collect();
            let selected: Vec<_> = result
                .items
                .into_iter()
                .filter(|item| requested.contains(&item.path.display().to_string()))
                .collect();

            let mut outcome = scanner
                .clean_with_result(&selected, dry_run)
                .map_err(EmeraldError::from)?;
            let eligible: HashSet<_> = selected
                .iter()
                .map(|item| item.path.display().to_string())
                .collect();
            for missing in requested.difference(&eligible) {
                outcome.errors.push(format!(
                    "{missing}: no longer an eligible cache; scan again"
                ));
            }
            outcome.planned_files = requested.len() as u64;
            let response = Self::ffi_dev_junk_result(&outcome)?;
            if !dry_run {
                record_cleanup_for_feature_to(
                    &crate::activity::ActivityLog::new(),
                    FfiFeature::DevJunkClean,
                    &outcome,
                );
            }

            Ok(response)
        }))
    }

    // ─────────────────────────────────────────
    // Broken Login Items (detection only)
    // ─────────────────────────────────────────

    /// Scan the Background Task Management database for login items whose
    /// target executable or app bundle is missing. Detection only — safe
    /// removal of a BTM record is user-driven in System Settings, so there is
    /// no companion clean call.
    pub fn scan_broken_login_items(&self) -> Result<FfiBrokenLoginItemsResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let result = crate::startup::BrokenLoginItemsScanner::new()
                .scan()
                .map_err(EmeraldError::from)?;

            Ok(FfiBrokenLoginItemsResult {
                items: result
                    .items
                    .into_iter()
                    .map(|item| FfiBrokenLoginItem {
                        name: item.name,
                        developer: item.developer,
                        item_type: item.item_type,
                        identifier: item.identifier,
                        missing_path: item.missing_path.display().to_string(),
                        source: item.source.map(|p| p.display().to_string()),
                        enabled: item.enabled,
                    })
                    .collect(),
                total_scanned: result.total_scanned as u32,
            })
        }))
    }

    // ─────────────────────────────────────────
    // Broken Preferences
    // ─────────────────────────────────────────
}

#[cfg_attr(not(feature = "app-store"), uniffi::export)]
impl EmeraldEngine {
    /// Scan `~/Library/Preferences` for corrupt preference plists via
    /// `plutil -lint`.
    pub fn scan_broken_preferences(&self) -> Result<FfiBrokenPreferencesResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let result = crate::scanner::BrokenPreferencesScanner::new()
                .scan()
                .map_err(EmeraldError::from)?;

            let total_size = result
                .items
                .iter()
                .filter(|item| item.is_safe_to_delete)
                .map(|item| item.size)
                .sum();
            Ok(FfiBrokenPreferencesResult {
                items: result
                    .items
                    .into_iter()
                    .map(|item| FfiBrokenPreference {
                        path: item.path.display().to_string(),
                        error: item.error,
                        size: item.size,
                        owner_bundle_id: item.owner_bundle_id,
                        is_safe_to_delete: item.is_safe_to_delete,
                    })
                    .collect(),
                total_scanned: result.total_scanned as u32,
                total_size,
            })
        }))
    }
}

#[uniffi::export]
impl EmeraldEngine {
    /// Remove the selected corrupt preference plists, returning bytes
    /// reclaimed.
    ///
    /// The scan is re-run server-side and only paths it re-identifies as
    /// corrupt are eligible — the client cannot ask us to delete an arbitrary
    /// path. Only corrupt plists with an installed owning bundle are eligible.
    /// `dry_run` reports the would-be total without
    /// deleting.
    pub fn clean_broken_preferences(
        &self,
        paths: Vec<String>,
        dry_run: bool,
    ) -> Result<FfiBrokenPreferencesCleanResult, EmeraldError> {
        Self::require_legacy_cleanup_authority(FfiFeature::CleanBrokenPreferences)?;
        super::safe_call(AssertUnwindSafe(|| {
            let scanner = crate::scanner::BrokenPreferencesScanner::new();
            let result = scanner.scan().map_err(EmeraldError::from)?;

            let requested: std::collections::HashSet<String> = paths.into_iter().collect();
            let selected: Vec<_> = result
                .items
                .into_iter()
                .filter(|item| {
                    item.is_safe_to_delete && requested.contains(&item.path.display().to_string())
                })
                .collect();

            let bytes_freed = scanner
                .clean(&selected, dry_run)
                .map_err(EmeraldError::from)?;
            if !dry_run {
                crate::activity::record_outcome(
                    crate::activity::ActivityKind::BrokenPreferences,
                    "Broken Preferences",
                    crate::activity::ActivityOutcome {
                        bytes_freed,
                        logical_bytes_removed: bytes_freed,
                        available_capacity_delta: None,
                        bytes_ready_to_reclaim: 0,
                        mode: crate::cleaner::DeletionMode::PermanentDelete,
                        items_removed: selected.len() as u64,
                    },
                );
            }

            Ok(FfiBrokenPreferencesCleanResult {
                bytes_freed,
                items_cleaned: selected.len() as u32,
            })
        }))
    }

    // ─────────────────────────────────────────
    // iOS device backups
    // ─────────────────────────────────────────

    /// Scan `~/Library/Application Support/MobileSync/Backup` for local
    /// iOS/iPadOS device backups, largest first.
    ///
    /// Detection only; the directory is TCC-protected, so an unreadable root
    /// yields an empty result rather than an error.
    pub fn scan_ios_backups(&self) -> Result<FfiIosBackupResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let result = crate::scanner::IosBackupScanner::new()
                .scan()
                .map_err(EmeraldError::from)?;

            self.install_cleanup_preview_entries(
                FfiFeature::IosBackupsClean,
                result
                    .items
                    .iter()
                    .map(|item| (item.path.clone(), item.size, true)),
            )?;

            Ok(FfiIosBackupResult {
                items: result
                    .items
                    .into_iter()
                    .map(|item| FfiIosBackup {
                        path: item.path.display().to_string(),
                        device_name: item.device_name,
                        device_id: item.device_id,
                        product_type: item.product_type,
                        ios_version: item.ios_version,
                        last_backup_unix: item.last_backup_unix,
                        size: item.size,
                        is_encrypted: item.is_encrypted,
                    })
                    .collect(),
                total_size: result.total_size,
            })
        }))
    }

    // ─────────────────────────────────────────
    // Privacy traces (non-browser)
    // ─────────────────────────────────────────

    /// Scan for non-browser privacy traces — recent-items shared file lists,
    /// the Messages preview cache, and chat-app (Slack/Discord) caches.
    ///
    /// Detection only; an unresolvable home yields an empty result.
    pub fn scan_privacy_traces(&self) -> Result<FfiPrivacyTraceResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let result = crate::scanner::PrivacyTracesScanner::new()
                .scan()
                .map_err(EmeraldError::from)?;

            Ok(FfiPrivacyTraceResult {
                categories: result
                    .categories
                    .into_iter()
                    .map(|category| FfiPrivacyTraceCategory {
                        id: category.category.id().to_string(),
                        items: category
                            .items
                            .into_iter()
                            .map(|item| FfiPrivacyTraceItem {
                                path: item.path.display().to_string(),
                                size: item.size,
                                label: item.label,
                            })
                            .collect(),
                        total_size: category.total_size,
                    })
                    .collect(),
                total_size: result.total_size,
            })
        }))
    }

    /// Permanently delete the selected privacy traces, returning bytes
    /// reclaimed.
    ///
    /// The scan is re-run server-side and only paths it re-identifies as
    /// traces are eligible — the client cannot ask us to delete an arbitrary
    /// path. Removal uses the permanent privacy policy. `dry_run` reports the
    /// would-be total without touching anything.
    pub fn clean_privacy_traces(
        &self,
        paths: Vec<String>,
        dry_run: bool,
    ) -> Result<FfiPrivacyTraceCleanResult, EmeraldError> {
        Self::require_legacy_cleanup_authority(FfiFeature::PrivacyTracesClean)?;
        super::safe_call(AssertUnwindSafe(|| {
            let scanner = crate::scanner::PrivacyTracesScanner::new();
            let result = scanner.scan().map_err(EmeraldError::from)?;

            let requested: std::collections::HashSet<String> = paths.into_iter().collect();
            let selected: Vec<_> = result
                .categories
                .into_iter()
                .flat_map(|c| c.items)
                .filter(|item| requested.contains(&item.path.display().to_string()))
                .collect();

            let bytes_freed = scanner
                .clean(&selected, dry_run)
                .map_err(EmeraldError::from)?;
            if !dry_run {
                crate::activity::record_outcome(
                    crate::activity::ActivityKind::PrivacyTraces,
                    "Privacy Traces",
                    crate::activity::ActivityOutcome {
                        bytes_freed,
                        logical_bytes_removed: bytes_freed,
                        available_capacity_delta: None,
                        bytes_ready_to_reclaim: 0,
                        mode: crate::cleaner::DeletionMode::PermanentDelete,
                        items_removed: selected.len() as u64,
                    },
                );
            }

            Ok(FfiPrivacyTraceCleanResult {
                bytes_freed,
                items_cleaned: selected.len() as u32,
            })
        }))
    }
}

// Implicit Desktop/capture-location discovery is not selected-root authority.
// Retain the legacy direct-distribution API outside the App Store FFI surface.
#[cfg_attr(not(feature = "app-store"), uniffi::export)]
impl EmeraldEngine {
    /// Scan the Desktop and the configured capture location for macOS
    /// screenshots. Detection only — mutates nothing.
    pub fn scan_screenshots(&self) -> Result<FfiScreenshotsResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            self.scan_screenshots_with_scanner(crate::scanner::ScreenshotsScanner::new())
        }))
    }
}

#[uniffi::export]
impl EmeraldEngine {
    // ─────────────────────────────────────────
    // Installers (already-installed app installers)
    // ─────────────────────────────────────────

    /// Scan `~/Downloads` for installer files, flagging the ones whose app is
    /// already installed. Detection only — mutates nothing.
    pub fn scan_installers(&self) -> Result<FfiInstallersResult, EmeraldError> {
        Self::require_legacy_scan_authority()?;
        super::safe_call(AssertUnwindSafe(|| {
            let result = crate::scanner::InstallerScanner::new()
                .scan()
                .map_err(EmeraldError::from)?;

            Ok(FfiInstallersResult {
                items: result
                    .items
                    .into_iter()
                    .map(|item| FfiInstallerItem {
                        path: item.path.display().to_string(),
                        size: item.size,
                        kind: item.kind.id().to_string(),
                        age_days: item.age_days,
                        matched_app: item.matched_app,
                    })
                    .collect(),
                total_size: result.total_size,
                reclaimable_size: result.reclaimable_size,
            })
        }))
    }

    /// Permanently delete selected installed-app installers, returning bytes reclaimed and
    /// a per-item error for any failure.
    ///
    /// The scan is re-run server-side and only paths it re-identifies as
    /// installers are eligible — the client cannot ask us to delete an arbitrary
    /// path. Only already-installed artifacts use the permanent policy. `dry_run` reports the
    /// would-be total without touching anything.
    pub fn clean_installers(
        &self,
        paths: Vec<String>,
        dry_run: bool,
    ) -> Result<FfiInstallersCleanResult, EmeraldError> {
        Self::require_legacy_cleanup_authority(FfiFeature::InstallersClean)?;
        super::safe_call(AssertUnwindSafe(|| {
            let scanner = crate::scanner::InstallerScanner::new();
            let result = scanner.scan().map_err(EmeraldError::from)?;

            let requested: std::collections::HashSet<String> = paths.into_iter().collect();
            let selected: Vec<_> = result
                .items
                .into_iter()
                .filter(|item| {
                    item.is_already_installed()
                        && requested.contains(&item.path.display().to_string())
                })
                .collect();

            let outcome = scanner.clean(&selected, dry_run);
            if !dry_run {
                crate::activity::record_outcome(
                    crate::activity::ActivityKind::Installers,
                    "Installers",
                    crate::activity::ActivityOutcome {
                        bytes_freed: outcome.bytes_freed,
                        logical_bytes_removed: outcome.bytes_freed,
                        available_capacity_delta: None,
                        bytes_ready_to_reclaim: 0,
                        mode: crate::cleaner::DeletionMode::PermanentDelete,
                        items_removed: outcome.cleaned as u64,
                    },
                );
            }

            Ok(FfiInstallersCleanResult {
                bytes_freed: outcome.bytes_freed,
                items_cleaned: outcome.cleaned as u32,
                errors: outcome.errors,
            })
        }))
    }

    // ─────────────────────────────────────────
    // Universal binaries (fat-binary thinning)
    // ─────────────────────────────────────────
}

// Binary rewriting and system-extension mutation are direct-distribution
// capabilities and therefore remain outside the App Store UniFFI surface.
impl EmeraldEngine {
    /// Scan the application directories for universal binaries with a removable
    /// foreign-architecture slice. Read-only.
    pub fn scan_universal_binaries(&self) -> Result<FfiUniversalScanResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let result = crate::scanner::UniversalBinaryScanner::new().scan();
            Ok(FfiUniversalScanResult {
                binaries: result
                    .binaries
                    .into_iter()
                    .map(|b| FfiUniversalBinary {
                        path: b.path.display().to_string(),
                        app_name: b.app_name,
                        total_size: b.total_size,
                        reclaimable: b.reclaimable,
                        archs: b.archs,
                        removable_archs: b.removable_archs,
                        thinnable: b.thinnable,
                    })
                    .collect(),
                total_reclaimable: result.total_reclaimable,
            })
        }))
    }

    /// Transactionally thin selected universal binaries without exposing temp
    /// paths or moving originals to Trash.
    ///
    /// The scan is re-run server-side and only paths it re-identifies as
    /// thinnable are eligible — the client cannot ask us to rewrite an arbitrary
    /// binary. `dry_run` reports the would-be reclaim without touching anything.
    pub fn thin_universal_binaries(
        &self,
        paths: Vec<String>,
        dry_run: bool,
    ) -> Result<FfiUniversalThinResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let scanner = crate::scanner::UniversalBinaryScanner::new();
            let result = scanner.scan();

            let requested: std::collections::HashSet<String> = paths.into_iter().collect();
            let selected: Vec<_> = result
                .binaries
                .into_iter()
                .filter(|b| requested.contains(&b.path.display().to_string()))
                .collect();

            let outcome = scanner.thin(&selected, dry_run);
            if !dry_run {
                crate::activity::record_outcome(
                    crate::activity::ActivityKind::Other,
                    "Universal Binaries",
                    crate::activity::ActivityOutcome {
                        bytes_freed: outcome.bytes_reclaimed,
                        logical_bytes_removed: outcome.bytes_reclaimed,
                        available_capacity_delta: None,
                        bytes_ready_to_reclaim: 0,
                        mode: crate::cleaner::DeletionMode::Transform,
                        items_removed: outcome.thinned,
                    },
                );
            }

            Ok(FfiUniversalThinResult {
                bytes_reclaimed: outcome.bytes_reclaimed,
                thinned: outcome.thinned,
                errors: outcome.errors,
            })
        }))
    }

    // ─────────────────────────────────────────
    // System extensions (systemextensionsctl)
    // ─────────────────────────────────────────

    /// Inventory installed system extensions. Read-only; no privileges needed.
    pub fn scan_system_extensions(&self) -> Result<FfiSystemExtensionsResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let result = crate::system_extensions::SystemExtensionManager::new().scan();
            Ok(FfiSystemExtensionsResult {
                extensions: result
                    .extensions
                    .into_iter()
                    .map(|e| FfiSystemExtension {
                        team_id: e.team_id,
                        bundle_id: e.bundle_id,
                        name: e.name,
                        version: e.version,
                        category: e.category.display_name().to_string(),
                        state: e.state,
                        enabled: e.enabled,
                        active: e.active,
                        security_critical: e.category.is_security_critical(),
                    })
                    .collect(),
            })
        }))
    }

    /// Deactivate the system extension with `bundle_id`.
    ///
    /// Endpoint Security extensions are refused. A real run elevates via the
    /// native authorization prompt; `dry_run` reports what would happen. The
    /// core re-scans server-side and only acts on a bundle the scan re-identifies
    /// with shell-safe identifiers.
    pub fn deactivate_system_extension(
        &self,
        bundle_id: String,
        dry_run: bool,
    ) -> Result<FfiDeactivateResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let mgr = crate::system_extensions::SystemExtensionManager::new();
            let outcome = mgr.deactivate(std::slice::from_ref(&bundle_id), dry_run);
            if !dry_run && outcome.deactivated > 0 {
                crate::activity::record(
                    crate::activity::ActivityKind::Other,
                    "System Extensions",
                    0,
                    outcome.deactivated,
                );
            }
            Ok(FfiDeactivateResult {
                deactivated: outcome.deactivated as u32,
                errors: outcome.errors,
            })
        }))
    }
}

#[uniffi::export]
impl EmeraldEngine {
    // ─────────────────────────────────────────
    // Activity log (cleanup history)
    // ─────────────────────────────────────────

    /// Read the cleanup history from the last `days`, newest first.
    pub fn scan_activity_log(&self, days: u32) -> Result<Vec<FfiActivityEvent>, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let events = crate::activity::ActivityLog::new().recent(u64::from(days));
            Ok(events.into_iter().map(FfiActivityEvent::from).collect())
        }))
    }

    /// Roll up the cleanup history from the last `days`.
    pub fn activity_summary(&self, days: u32) -> Result<FfiActivitySummary, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let s = crate::activity::ActivityLog::new().summary(u64::from(days));
            Ok(FfiActivitySummary {
                event_count: s.event_count,
                total_bytes_freed: s.total_bytes_freed,
                total_items_removed: s.total_items_removed,
                by_kind: s
                    .by_kind
                    .into_iter()
                    .map(|(kind, count, bytes_freed)| FfiActivityKindStat {
                        kind,
                        count,
                        bytes_freed,
                    })
                    .collect(),
            })
        }))
    }

    /// Erase the entire cleanup history.
    pub fn clear_activity_log(&self) -> Result<(), EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            crate::activity::ActivityLog::new()
                .clear()
                .map_err(EmeraldError::from)
        }))
    }

    // ─────────────────────────────────────────
    // Malware rule feed (signed YARA bundles)
    // ─────────────────────────────────────────

    /// Current status of the signed malware rule feed (built-in vs installed
    /// bundle, version, rule count). The status re-verifies any installed bundle.
    pub fn malware_feed_status(&self) -> FfiRuleFeedStatus {
        typed_malware_feed_status(|| {
            let feed = crate::protection::RuleFeed::new();
            let engine = feed
                .active_engine()
                .map_err(|_| FfiRuleFeedStatusReason::DefinitionsUnavailable)?;
            if engine.rule_count() == 0 {
                return Err(FfiRuleFeedStatusReason::DefinitionsUnavailable);
            }
            let mut status = feed.status();
            status.rule_count = engine.rule_count() as u64;
            Ok(status)
        })
    }

    /// Install a bounded signed rule bundle supplied as bytes. Rust never
    /// accepts a caller-selected path or network endpoint for feed authority.
    pub fn install_malware_feed(
        &self,
        manifest_bytes: Vec<u8>,
        signature_bytes: Vec<u8>,
    ) -> FfiFeedOperationResult {
        let fallback = feed_operation_result(
            FfiFeedOperationTerminal::Unavailable,
            FfiFeedOperationReason::StorageUnavailable,
            crate::protection::RuleFeed::new().status(),
        );
        super::safe_call_or(
            fallback,
            AssertUnwindSafe(|| {
                let feed = crate::protection::RuleFeed::new();
                if manifest_bytes.len() as u64 > crate::protection::rule_feed::MAX_BUNDLE_BYTES
                    || signature_bytes.len() as u64
                        > crate::protection::rule_feed_fetch::MAX_SIGNATURE_BYTES
                {
                    return feed_operation_result(
                        FfiFeedOperationTerminal::Rejected,
                        FfiFeedOperationReason::PayloadTooLarge,
                        feed.status(),
                    );
                }
                let Ok(signature) = std::str::from_utf8(&signature_bytes) else {
                    return feed_operation_result(
                        FfiFeedOperationTerminal::Rejected,
                        FfiFeedOperationReason::InvalidSignatureEncoding,
                        feed.status(),
                    );
                };
                let (terminal, reason) = if feed.install(&manifest_bytes, signature.trim()).is_ok()
                {
                    (
                        FfiFeedOperationTerminal::Completed,
                        FfiFeedOperationReason::NoIssue,
                    )
                } else {
                    (
                        FfiFeedOperationTerminal::Rejected,
                        FfiFeedOperationReason::VerificationRejected,
                    )
                };
                feed_operation_result(terminal, reason, feed.status())
            }),
        )
    }

    /// Fetch + install from the operator-configured default feed URLs
    /// ([`DEFAULT_FEED_MANIFEST_URL`](crate::protection::DEFAULT_FEED_MANIFEST_URL)
    /// / [`DEFAULT_FEED_SIGNATURE_URL`](crate::protection::DEFAULT_FEED_SIGNATURE_URL)).
    ///
    /// The feed location lives only in the core, so the GUI can offer a single
    /// "Check for Updates" action without hard-coding (and drifting from) the URL
    /// the CLI already uses. While the defaults are unset — or the embedded public
    /// key is a placeholder — this surfaces a clear error and nothing is touched.
    pub fn update_malware_feed_default(&self) -> FfiFeedOperationResult {
        let manifest = crate::protection::DEFAULT_FEED_MANIFEST_URL;
        let signature = crate::protection::DEFAULT_FEED_SIGNATURE_URL;
        let feed = crate::protection::RuleFeed::new();
        if manifest.is_empty() || signature.is_empty() {
            return feed_operation_result(
                FfiFeedOperationTerminal::Unavailable,
                FfiFeedOperationReason::NotConfigured,
                feed.status(),
            );
        }
        let (terminal, reason) = match crate::protection::update_feed(&feed, manifest, signature) {
            Ok(_) => (
                FfiFeedOperationTerminal::Completed,
                FfiFeedOperationReason::NoIssue,
            ),
            Err(
                crate::protection::FeedFetchError::Network(_)
                | crate::protection::FeedFetchError::Io(_),
            ) => (
                FfiFeedOperationTerminal::Offline,
                FfiFeedOperationReason::TransportOffline,
            ),
            Err(crate::protection::FeedFetchError::TooLarge { .. }) => (
                FfiFeedOperationTerminal::Rejected,
                FfiFeedOperationReason::PayloadTooLarge,
            ),
            Err(crate::protection::FeedFetchError::NotConfigured) => (
                FfiFeedOperationTerminal::Unavailable,
                FfiFeedOperationReason::NotConfigured,
            ),
            Err(_) => (
                FfiFeedOperationTerminal::Rejected,
                FfiFeedOperationReason::VerificationRejected,
            ),
        };
        feed_operation_result(terminal, reason, feed.status())
    }

    /// Remove any installed feed, reverting to built-in rules.
    pub fn clear_malware_feed(&self) -> FfiFeedOperationResult {
        let feed = crate::protection::RuleFeed::new();
        let (terminal, reason) = if feed.clear().is_ok() {
            (
                FfiFeedOperationTerminal::Completed,
                FfiFeedOperationReason::NoIssue,
            )
        } else {
            (
                FfiFeedOperationTerminal::Unavailable,
                FfiFeedOperationReason::StorageUnavailable,
            )
        };
        feed_operation_result(terminal, reason, feed.status())
    }

    // ─────────────────────────────────────────
    // App reset (restore to first-launch state)
    // ─────────────────────────────────────────
}

// App reset and proprietary token licensing are not App Store interfaces.
impl EmeraldEngine {
    /// Preview an app reset by bundle ID — every resettable item grouped by
    /// tier (caches / saved state / logs / preferences / user data), with the
    /// `.app` bundle itself excluded. Detection only; nothing is removed.
    pub fn scan_app_reset(&self, bundle_id: String) -> Result<FfiAppResetPreview, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let uninstaller = Uninstaller::new();
            let apps = uninstaller
                .list_installed_apps()
                .map_err(EmeraldError::from)?;
            let app = apps
                .iter()
                .find(|a| a.bundle_id == bundle_id)
                .ok_or_else(|| EmeraldError::NotFound {
                    msg: format!("App not found: {bundle_id}"),
                })?;

            let capability = uninstaller
                .capture_reset_preview(app)
                .map_err(EmeraldError::from)?;
            let preview = capability.preview();
            let response = FfiAppResetPreview {
                capability_token: String::new(),
                app_name: preview.app_name.clone(),
                bundle_id: preview.bundle_id.clone(),
                categories: preview
                    .categories
                    .iter()
                    .cloned()
                    .map(|category| FfiResetCategory {
                        id: category.category.id().to_string(),
                        is_safe_default: category.category.is_safe_default(),
                        items: category
                            .items
                            .into_iter()
                            .map(|item| FfiResetItem {
                                path: item.path.display().to_string(),
                                size: item.size,
                                label: item.label,
                            })
                            .collect(),
                        total_size: category.total_size,
                    })
                    .collect(),
                total_size: preview.total_size,
                warnings: preview.warnings.clone(),
            };
            let capability_token =
                self.store_app_lifecycle_preview(AppLifecyclePreview::Reset(capability))?;

            Ok(FfiAppResetPreview {
                capability_token,
                ..response
            })
        }))
    }

    /// Reset an app by permanently deleting the requested tiers.
    ///
    /// The client chooses *tiers* (`category_ids`), never paths. The one-shot
    /// capability freezes the exact classified paths from preview time; this
    /// call consumes only the selected frozen subset and never re-enumerates.
    /// The `.app` bundle is never touched. `dry_run` reports the frozen total.
    pub fn execute_app_reset(
        &self,
        preview_token: String,
        category_ids: Vec<String>,
        dry_run: bool,
    ) -> Result<FfiAppResetResult, EmeraldError> {
        super::safe_call(AssertUnwindSafe(|| {
            let capability = match self.consume_app_lifecycle_preview(&preview_token)? {
                AppLifecyclePreview::Reset(capability) => capability,
                _ => {
                    return Err(EmeraldError::PermissionDenied {
                        msg: "preview token is not an app reset capability".into(),
                    })
                }
            };
            let categories: Vec<ResetCategory> = category_ids
                .iter()
                .map(|id| {
                    ResetCategory::from_id(id).ok_or_else(|| EmeraldError::PermissionDenied {
                        msg: format!("unknown reset category: {id}"),
                    })
                })
                .collect::<Result<_, _>>()?;

            let result = Uninstaller::new()
                .execute_reset_capability(capability, &categories, dry_run)
                .map_err(EmeraldError::from)?;
            if !dry_run {
                crate::activity::record_outcome(
                    crate::activity::ActivityKind::AppReset,
                    format!("Reset {}", result.app_name),
                    crate::activity::ActivityOutcome {
                        bytes_freed: result.bytes_freed,
                        logical_bytes_removed: result.bytes_freed,
                        available_capacity_delta: None,
                        bytes_ready_to_reclaim: 0,
                        mode: crate::cleaner::DeletionMode::PermanentDelete,
                        items_removed: result.succeeded.len() as u64,
                    },
                );
            }

            Ok(FfiAppResetResult {
                bytes_freed: result.bytes_freed,
                items_cleaned: result.succeeded.len() as u32,
            })
        }))
    }
}

// ─── Privacy FFI conversion helper ──────────────────────

/// Map a core [`RuleFeedStatus`](crate::protection::RuleFeedStatus) to its FFI record.
fn feed_status_to_ffi(s: crate::protection::RuleFeedStatus) -> FfiRuleFeedStatus {
    let freshness = match s.freshness {
        crate::protection::rule_feed::FeedFreshness::Builtin => FfiRuleFeedFreshness::Builtin,
        crate::protection::rule_feed::FeedFreshness::Fresh => FfiRuleFeedFreshness::Fresh,
        crate::protection::rule_feed::FeedFreshness::Stale => FfiRuleFeedFreshness::Stale,
    };
    FfiRuleFeedStatus {
        terminal: FfiRuleFeedStatusTerminal::Available,
        reason: FfiRuleFeedStatusReason::NoIssue,
        source: match s.source {
            crate::protection::FeedSource::Builtin => FfiRuleFeedSource::Builtin,
            crate::protection::FeedSource::Feed => FfiRuleFeedSource::Feed,
        },
        bundle_version: s.bundle_version,
        created_unix: s.created_unix,
        rule_count: s.rule_count,
        freshness,
        emergency_disabled: s.emergency_disabled,
        connectivity: match s.connectivity {
            crate::protection::FeedConnectivity::NotChecked => FfiRuleFeedConnectivity::NotChecked,
            crate::protection::FeedConnectivity::Online => FfiRuleFeedConnectivity::Online,
            crate::protection::FeedConnectivity::Offline => FfiRuleFeedConnectivity::Offline,
            crate::protection::FeedConnectivity::Rejected => FfiRuleFeedConnectivity::Rejected,
        },
    }
}

fn unavailable_feed_status(
    terminal: FfiRuleFeedStatusTerminal,
    reason: FfiRuleFeedStatusReason,
) -> FfiRuleFeedStatus {
    FfiRuleFeedStatus {
        terminal,
        reason,
        source: FfiRuleFeedSource::Builtin,
        bundle_version: None,
        created_unix: None,
        rule_count: 0,
        freshness: FfiRuleFeedFreshness::Builtin,
        emergency_disabled: false,
        connectivity: FfiRuleFeedConnectivity::NotChecked,
    }
}

fn typed_malware_feed_status<F>(load: F) -> FfiRuleFeedStatus
where
    F: FnOnce() -> Result<crate::protection::RuleFeedStatus, FfiRuleFeedStatusReason>,
{
    let failed = unavailable_feed_status(
        FfiRuleFeedStatusTerminal::Failed,
        FfiRuleFeedStatusReason::InternalFailure,
    );
    super::safe_call_or(
        failed,
        AssertUnwindSafe(|| match load() {
            Ok(status) => feed_status_to_ffi(status),
            Err(reason) => unavailable_feed_status(FfiRuleFeedStatusTerminal::Unavailable, reason),
        }),
    )
}

fn feed_operation_result(
    terminal: FfiFeedOperationTerminal,
    reason: FfiFeedOperationReason,
    status: crate::protection::RuleFeedStatus,
) -> FfiFeedOperationResult {
    FfiFeedOperationResult {
        terminal,
        reason,
        status: feed_status_to_ffi(status),
    }
}

fn convert_privacy_result(result: crate::privacy::PrivacyCleanResult) -> FfiPrivacyCleanResult {
    use crate::privacy::PrivacyCleanStatus;

    let (status, status_reason) = match &result.status {
        PrivacyCleanStatus::Cleaned => (FfiPrivacyCleanStatus::Cleaned, None),
        PrivacyCleanStatus::BlockedByRunning { browser } => (
            FfiPrivacyCleanStatus::BlockedByRunning,
            Some(format!("{browser} is currently running")),
        ),
        PrivacyCleanStatus::QuitFailed { browser, reason } => (
            FfiPrivacyCleanStatus::QuitFailed,
            Some(format!("Failed to quit {browser}: {reason}")),
        ),
    };

    let is_success = result.is_success();
    FfiPrivacyCleanResult {
        browser_name: result.browser.name().to_string(),
        paths_deleted: result.paths_deleted,
        bytes_freed: result.bytes_freed,
        errors: result.errors,
        is_success,
        status,
        status_reason,
    }
}

// ─── License FFI conversion helper ──────────────────────

#[cfg(all(test, not(feature = "app-store")))]
fn record_system_junk_cleanup_to(
    log: &crate::activity::ActivityLog,
    result: &crate::models::CleanupResult,
) {
    record_cleanup_for_feature_to(log, FfiFeature::SystemJunkClean, result);
}

fn record_cleanup_for_feature_to(
    log: &crate::activity::ActivityLog,
    feature: FfiFeature,
    result: &crate::models::CleanupResult,
) {
    use crate::activity::ActivityKind;

    // The legacy activity schema has no partial/failure terminal. Do not
    // turn incomplete work or a preview into a normal completed event.
    if matches!(
        feature,
        FfiFeature::DevJunkClean | FfiFeature::EmptyTrash | FfiFeature::AiWorkspaceClean
    ) && (result.is_dry_run
        || !result.errors.is_empty()
        || result.files_deleted != result.planned_files)
    {
        return;
    }

    let (kind, label) = match feature {
        FfiFeature::EmptyTrash => (ActivityKind::TrashEmpty, "Empty Trash"),
        FfiFeature::CleanBrokenPreferences => {
            (ActivityKind::BrokenPreferences, "Broken Preferences")
        }
        FfiFeature::SystemJunkClean => (ActivityKind::SystemJunk, "System Junk"),
        FfiFeature::MailAttachmentsClean => (ActivityKind::MailAttachments, "Mail Attachments"),
        FfiFeature::DevJunkClean => (ActivityKind::DevJunk, "Developer Junk"),
        FfiFeature::ScreenshotsClean => (ActivityKind::Screenshots, "Screenshots"),
        FfiFeature::InstallersClean => (ActivityKind::Installers, "Installers"),
        FfiFeature::IosBackupsClean => (ActivityKind::IosBackup, "iOS Backups"),
        FfiFeature::BrowserPrivacyClean => (ActivityKind::BrowserPrivacy, "Browser Privacy"),
        FfiFeature::PrivacyTracesClean => (ActivityKind::PrivacyTraces, "Privacy Traces"),
        FfiFeature::UninstallLeftovers => (ActivityKind::AppUninstall, "App Uninstall"),
        FfiFeature::AppReset => (ActivityKind::AppReset, "App Reset"),
        FfiFeature::CloudEvict => (ActivityKind::CloudEvict, "Cloud Eviction"),
        #[cfg(not(feature = "app-store"))]
        FfiFeature::ShredFiles => (ActivityKind::SecureShred, "Secure Shred"),
        FfiFeature::AiWorkspaceClean => (ActivityKind::Other, "AI Workspace"),
        FfiFeature::LargeOldFilesClean => (ActivityKind::Other, "Large & Old Files"),
        FfiFeature::SpaceLensDelete => (ActivityKind::Other, "Space Lens"),
        FfiFeature::DuplicatesClean => (ActivityKind::Other, "Duplicates"),
        FfiFeature::SimilarImagesClean => (ActivityKind::Other, "Similar Images"),
        FfiFeature::DownloadsClean => (ActivityKind::Other, "Downloads"),
        FfiFeature::UniversalBinariesThin => (ActivityKind::Other, "Universal Binaries"),
        FfiFeature::MalwareHandleThreat => (ActivityKind::Other, "Malware Protection"),
        FfiFeature::RealtimeProtection => (ActivityKind::Other, "Realtime Protection"),
        FfiFeature::FreeMemory => (ActivityKind::Other, "Free Memory"),
        FfiFeature::SpeedActionExecute => (ActivityKind::Other, "Performance Action"),
        FfiFeature::StartupItemToggle => (ActivityKind::Other, "Startup Item"),
        FfiFeature::SystemExtensionDeactivate => (ActivityKind::Other, "System Extension"),
        FfiFeature::ExtensionRemove => (ActivityKind::Other, "Extension Removal"),
        FfiFeature::UpdaterBulkUpdate => (ActivityKind::Other, "Application Update"),
    };

    crate::activity::record_cleanup_to(log, kind, label, result);
}

#[cfg(not(feature = "app-store"))]
fn record_shred_execution_to(
    log: &crate::activity::ActivityLog,
    execution: &ExecutedShredCapability,
) {
    let (kind, label) = match execution.mode {
        crate::cleaner::DeletionMode::SecureDelete => {
            (crate::activity::ActivityKind::SecureShred, "Secure Shred")
        }
        crate::cleaner::DeletionMode::PermanentDelete => {
            (crate::activity::ActivityKind::Other, "Permanent Delete")
        }
        _ => return,
    };
    crate::activity::record_outcome_to(
        log,
        kind,
        label,
        crate::activity::ActivityOutcome {
            bytes_freed: 0,
            logical_bytes_removed: execution.logical_bytes_removed,
            available_capacity_delta: None,
            bytes_ready_to_reclaim: 0,
            mode: execution.mode,
            items_removed: execution.result.files_shredded,
        },
    );
}

/// CPU and memory consumers among the current user's processes, sampled
/// over sysinfo's CPU interval. Other users' processes are not readable.
#[cfg(target_os = "macos")]
fn same_user_resource_consumers(limit: usize) -> FfiResourceConsumers {
    let usage =
        crate::monitor::user_processes::sample_user_processes(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    let render = |u: &crate::monitor::user_processes::UserProcessUsage| FfiProcessResourceUsage {
        pid: u.pid,
        name: u.name.clone(),
        cpu_usage: u.cpu_usage,
        memory_bytes: u.memory_bytes,
    };
    let mut by_cpu: Vec<_> = usage.iter().collect();
    by_cpu.sort_by(|a, b| b.cpu_usage.total_cmp(&a.cpu_usage));
    let mut by_memory: Vec<_> = usage.iter().collect();
    by_memory.sort_by_key(|u| std::cmp::Reverse(u.memory_bytes));
    FfiResourceConsumers {
        cpu: by_cpu.into_iter().take(limit).map(render).collect(),
        memory: by_memory.into_iter().take(limit).map(render).collect(),
    }
}

#[cfg(test)]
mod selected_screenshots_tests {
    use super::*;
    struct NoopProgressCallback;
    impl FfiProgressCallback for NoopProgressCallback {
        fn on_progress(&self, _: FfiProgressInfo) {}
    }

    fn selected_capture_fixture() -> (tempfile::TempDir, EmeraldEngine, String) {
        let fixture = tempfile::tempdir().unwrap();
        std::fs::write(
            fixture.path().join("Screenshot 2026-10-15.png"),
            b"capture!",
        )
        .unwrap();
        std::fs::write(fixture.path().join("installer.dmg"), b"not a capture").unwrap();
        std::fs::write(
            fixture.path().join("Screenshot notes.png"),
            b"personal notes",
        )
        .unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(fixture.path().canonicalize().unwrap().display().to_string())
            .unwrap();
        (fixture, engine, authority.authority_id)
    }

    fn selected_capture_review(
        engine: &EmeraldEngine,
        authority: &str,
    ) -> FfiSelectedDownloadsReview {
        engine
            .scan_screenshots_selected_root(
                authority.into(),
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap()
    }

    #[test]
    fn selected_screenshots_review_is_scoped_opaque_and_zero_default() {
        let (fixture, engine, authority) = selected_capture_fixture();
        let nested = fixture.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(
            nested.join("Screenshot 2026-10-15.png"),
            b"outside top level",
        )
        .unwrap();
        let review = selected_capture_review(&engine, &authority);
        assert_eq!(review.terminal, FfiScanTerminal::Completed);
        assert_eq!((review.items.len(), review.total_size), (1, 8));
        assert!(review.cleanup_available);
        assert_eq!(
            review.items[0].category,
            FfiDownloadReviewCategory::Screenshot
        );
        let policy = engine.deletion_policy(FfiFeature::ScreenshotsClean);
        assert_eq!(policy.default_mode, FfiDeletionMode::Trash);
        assert_eq!(policy.allowed_modes, [FfiDeletionMode::Trash]);
        assert!(!review.items[0].default_selected);
        assert!(EmeraldEngine::is_storage_opaque_id(
            &review.items[0].candidate_id
        ));
        assert!(!format!("{review:?}").contains(fixture.path().to_str().unwrap()));
    }

    #[test]
    fn selected_screenshots_decomposed_korean_names_reach_typed_review() {
        let (fixture, engine, authority) = selected_capture_fixture();
        let names = [
            "\u{1109}\u{1173}\u{110f}\u{1173}\u{1105}\u{1175}\u{11ab}\u{1109}\u{1163}\u{11ba} 2026-10-15.png",
            "\u{1112}\u{116a}\u{1106}\u{1167}\u{11ab} \u{1100}\u{1175}\u{1105}\u{1169}\u{11a8} 2026-10-15.mov",
        ];
        for (name, bytes) in names.iter().zip([13, 17]) {
            std::fs::write(fixture.path().join(name), vec![b'X'; bytes]).unwrap();
        }
        let review = selected_capture_review(&engine, &authority);
        assert_eq!(review.terminal, FfiScanTerminal::Completed);
        assert_eq!((review.items.len(), review.total_size), (3, 38));
        assert!(review.items.iter().all(|item| !item.default_selected
            && item.category == FfiDownloadReviewCategory::Screenshot
            && EmeraldEngine::is_storage_opaque_id(&item.candidate_id)));
        for (name, bytes) in names.iter().zip([13, 17]) {
            assert_eq!(
                std::fs::read(fixture.path().join(name)).unwrap(),
                vec![b'X'; bytes]
            );
        }
    }

    #[test]
    fn selected_screenshots_cancel_and_empty_are_distinct_without_mutation() {
        let (fixture, engine, authority) = selected_capture_fixture();
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let review = engine
            .scan_screenshots_selected_root(
                authority,
                Box::new(NoopProgressCallback),
                &cancellation,
            )
            .unwrap();
        assert_eq!(review.terminal, FfiScanTerminal::Cancelled);
        assert!(review.items.is_empty());
        assert_eq!(
            std::fs::read(fixture.path().join("Screenshot 2026-10-15.png")).unwrap(),
            b"capture!"
        );
        let empty = tempfile::tempdir().unwrap();
        let authority = engine
            .register_selected_root(empty.path().canonicalize().unwrap().display().to_string())
            .unwrap();
        let review = selected_capture_review(&engine, &authority.authority_id);
        assert_eq!(review.terminal, FfiScanTerminal::Completed);
        assert_eq!((review.items.len(), review.total_size), (0, 0));
    }

    #[test]
    fn selected_screenshots_dry_run_uses_central_trash_plan_and_is_one_shot() {
        let (fixture, engine, authority) = selected_capture_fixture();
        let review = selected_capture_review(&engine, &authority);
        let ids = vec![review.items[0].candidate_id.clone()];
        let options = FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: true,
        };
        let receipt = engine
            .test_cleanup_selected_storage_with_mutation_entitlement(
                authority.clone(),
                ids.clone(),
                options.clone(),
                FfiFeature::ScreenshotsClean,
            )
            .unwrap();
        assert!(receipt.is_dry_run);
        assert_eq!(receipt.files_deleted, 0);
        assert_eq!(receipt.mode, super::super::types::FfiDeletionMode::Trash);
        assert!(fixture.path().join("Screenshot 2026-10-15.png").is_file());
        assert!(engine
            .test_cleanup_selected_storage_with_mutation_entitlement(
                authority,
                ids,
                options,
                FfiFeature::ScreenshotsClean
            )
            .is_err());
    }

    #[test]
    fn selected_screenshots_rejects_cross_feature_unknown_and_duplicate_ids() {
        let (_fixture, engine, authority) = selected_capture_fixture();
        let options = FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: true,
        };
        for (feature, injection) in [
            (FfiFeature::DownloadsClean, 0),
            (FfiFeature::ScreenshotsClean, 1),
            (FfiFeature::ScreenshotsClean, 2),
        ] {
            let review = selected_capture_review(&engine, &authority);
            let id = review.items[0].candidate_id.clone();
            let ids = match injection {
                1 => vec!["ff".repeat(24)],
                2 => vec![id.clone(), id],
                _ => vec![id],
            };
            assert!(engine
                .test_cleanup_selected_storage_with_mutation_entitlement(
                    authority.clone(),
                    ids,
                    options.clone(),
                    feature
                )
                .is_err());
        }
    }

    #[test]
    fn selected_screenshots_rejects_wrong_root_revoke_and_old_rescan_ids() {
        let (_fixture, engine, authority) = selected_capture_fixture();
        let other = tempfile::tempdir().unwrap();
        let other_authority = engine
            .register_selected_root(other.path().canonicalize().unwrap().display().to_string())
            .unwrap();
        let options = FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: true,
        };
        let review = selected_capture_review(&engine, &authority);
        assert!(engine
            .test_cleanup_selected_storage_with_mutation_entitlement(
                other_authority.authority_id,
                vec![review.items[0].candidate_id.clone()],
                options.clone(),
                FfiFeature::ScreenshotsClean
            )
            .is_err());
        let old = selected_capture_review(&engine, &authority);
        let _fresh = selected_capture_review(&engine, &authority);
        assert!(engine
            .test_cleanup_selected_storage_with_mutation_entitlement(
                authority.clone(),
                vec![old.items[0].candidate_id.clone()],
                options.clone(),
                FfiFeature::ScreenshotsClean
            )
            .is_err());
        let review = selected_capture_review(&engine, &authority);
        engine.revoke_selected_root(authority.clone());
        assert!(engine
            .test_cleanup_selected_storage_with_mutation_entitlement(
                authority,
                vec![review.items[0].candidate_id.clone()],
                options,
                FfiFeature::ScreenshotsClean
            )
            .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn selected_screenshots_rejects_symlink_and_replaced_file_identity() {
        use std::os::unix::fs::symlink;
        let (fixture, engine, authority) = selected_capture_fixture();
        let outside = tempfile::tempdir().unwrap();
        let sentinel = outside.path().join("sentinel");
        std::fs::write(&sentinel, b"untouched").unwrap();
        symlink(&sentinel, fixture.path().join("Screenshot 2026-10-16.png")).unwrap();
        let review = selected_capture_review(&engine, &authority);
        assert_eq!(review.items.len(), 1);
        let path = fixture.path().join("Screenshot 2026-10-15.png");
        std::fs::rename(&path, fixture.path().join("held-original")).unwrap();
        symlink(&sentinel, &path).unwrap();
        let options = FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        };
        // Dry run deliberately does not execute/revalidate a plan. Exercise
        // the real execution guard with the existing disposable Trash adapter,
        // never the user's Trash. No target may reach that adapter here.
        let (_root, paths, stored) = engine
            .consume_selected_storage_selection(
                &authority,
                vec![review.items[0].candidate_id.clone()],
                FfiFeature::ScreenshotsClean,
            )
            .unwrap();
        let paths = paths.concat();
        let (cleaner, plan) = engine
            .prepare_ffi_cleanup_plan_from_stored(
                paths,
                &options,
                FfiFeature::ScreenshotsClean,
                &stored,
            )
            .unwrap();
        let trash = tempfile::tempdir().unwrap();
        let outcome = cleaner
            .execute_cleanup_with_outcome_to_fixture_trash(
                plan,
                |_, _, _| {},
                || false,
                trash.path(),
            )
            .unwrap();
        assert_eq!(outcome.result.files_deleted, 0);
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Critical(CleanError::IdentityMismatch { .. })
        ));
        assert_eq!(std::fs::read_dir(trash.path()).unwrap().count(), 0);
        assert_eq!(std::fs::read(&sentinel).unwrap(), b"untouched");
        assert_eq!(
            std::fs::read(fixture.path().join("held-original")).unwrap(),
            b"capture!"
        );
    }

    #[test]
    fn selected_screenshots_rejects_raw_paths_and_permanent_mode() {
        let (_fixture, engine, authority) = selected_capture_fixture();
        let review = selected_capture_review(&engine, &authority);
        let options = FfiCleanupOptions {
            use_trash: false,
            secure_delete: false,
            force: false,
            dry_run: true,
        };
        // App Store rejects legacy raw authority even in permitted Trash mode;
        // direct-distribution compatibility is separately confined by its preview.
        #[cfg(feature = "app-store")]
        assert!(matches!(
            engine.cleanup(
                vec![_fixture
                    .path()
                    .join("Screenshot 2026-10-15.png")
                    .display()
                    .to_string()],
                FfiCleanupOptions {
                    use_trash: true,
                    ..options.clone()
                },
                FfiFeature::ScreenshotsClean
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(matches!(
            engine.test_cleanup_selected_storage_with_mutation_entitlement(
                authority,
                vec![review.items[0].candidate_id.clone()],
                options,
                FfiFeature::ScreenshotsClean
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
    }
}

#[cfg(all(test, not(feature = "app-store")))]
mod tests {
    use super::*;
    use crate::ffi::{FfiPerformanceStatus, FfiPerformanceStep, FfiPerformanceStepStatus};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[test]
    fn direct_distribution_preserves_legacy_scan_authority() {
        assert!(EmeraldEngine::require_legacy_scan_authority().is_ok());
    }

    #[test]
    fn folder_access_ui_fixture_is_debug_only() {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
        let swift_files = [
            "emerald-gui/EmeraldCore/Features/Files/DownloadsCleanupViewModel.swift",
            "emerald-gui/EmeraldCore/Features/Files/DownloadsCleanupView.swift",
            "emerald-gui/EmeraldCore/Navigation/ContentView.swift",
        ];
        let required_markers = [
            "-uiTestFolderAccessMatrix",
            "folderAccessMatrixFixture",
            "app-store-folder-access-fixture-ready",
        ];
        let mut found = std::collections::BTreeSet::new();

        for relative_path in swift_files {
            let source = std::fs::read_to_string(repository.join(relative_path)).unwrap();
            let mut conditional_stack = Vec::new();
            for (index, line) in source.lines().enumerate() {
                let trimmed = line.trim();
                if let Some(condition) = trimmed.strip_prefix("#if ") {
                    conditional_stack.push(condition.trim() == "DEBUG");
                } else if trimmed == "#else" || trimmed.starts_with("#elseif ") {
                    let current_branch = conditional_stack
                        .last_mut()
                        .expect("Swift conditional directives must be balanced");
                    *current_branch = false;
                }

                for marker in required_markers {
                    if line.contains(marker) {
                        assert!(
                            conditional_stack.iter().any(|is_debug| *is_debug),
                            "{marker} is not DEBUG-contained in {relative_path}:{}",
                            index + 1
                        );
                        found.insert(marker);
                    }
                }

                if trimmed == "#endif" {
                    conditional_stack
                        .pop()
                        .expect("Swift conditional directives must be balanced");
                }
            }
            assert!(
                conditional_stack.is_empty(),
                "Swift conditional directives must be balanced in {relative_path}"
            );
        }

        assert_eq!(
            found,
            required_markers.into_iter().collect(),
            "the exact folder-access UI fixture marker set must exist"
        );
    }

    fn cleanup_options(mode: FfiDeletionMode) -> FfiCleanupOptions {
        FfiCleanupOptions {
            use_trash: mode == FfiDeletionMode::Trash,
            secure_delete: mode == FfiDeletionMode::SecureDelete,
            force: false,
            dry_run: true,
        }
    }

    fn live_permanent_cleanup_options() -> FfiCleanupOptions {
        FfiCleanupOptions {
            dry_run: false,
            ..cleanup_options(FfiDeletionMode::PermanentDelete)
        }
    }

    fn install_cleanup_progress_fixture(
        engine: &EmeraldEngine,
        count: usize,
    ) -> (tempfile::TempDir, Vec<PathBuf>) {
        let temp = tempfile::Builder::new()
            .prefix("emerald-progress-cleanup-")
            .tempdir()
            .unwrap();
        let paths: Vec<PathBuf> = (0..count)
            .map(|index| {
                let path = temp.path().join(format!("file-{index:03}.bin"));
                std::fs::write(&path, b"x").unwrap();
                std::fs::canonicalize(path).unwrap()
            })
            .collect();
        engine
            .install_cleanup_preview_entries(
                FfiFeature::CleanBrokenPreferences,
                paths.iter().cloned().map(|path| (path, 1, true)),
            )
            .unwrap();
        (temp, paths)
    }

    struct NoopProgressCallback;

    impl FfiProgressCallback for NoopProgressCallback {
        fn on_progress(&self, _progress: FfiProgressInfo) {}
    }

    struct NoopStorageProgress;

    impl FfiProgressCallback for NoopStorageProgress {
        fn on_progress(&self, _progress: FfiProgressInfo) {}
    }

    struct SelectedStorageFixture {
        engine: EmeraldEngine,
        root: tempfile::TempDir,
        authority_id: String,
        review_id: String,
        node_id: String,
        candidate_ids: Vec<String>,
        paths: Vec<PathBuf>,
    }

    impl SelectedStorageFixture {
        fn new_file(name: &str, bytes: &[u8]) -> Self {
            Self::new_item(name, |path| std::fs::write(path, bytes).unwrap())
        }

        fn new_directory(name: &str) -> Self {
            Self::new_item(name, |path| {
                std::fs::create_dir(path).unwrap();
                std::fs::write(path.join("child.txt"), b"child").unwrap();
            })
        }

        fn new_item(name: &str, create: impl FnOnce(&Path)) -> Self {
            let root = tempfile::TempDir::new().unwrap();
            let path = root.path().join(name);
            create(&path);
            let canonical = root.path().canonicalize().unwrap();
            let engine = EmeraldEngine::new();
            let scan_authority = engine
                .register_selected_root(canonical.display().to_string())
                .unwrap();
            let result = engine
                .analyze_selected_root(
                    scan_authority.authority_id.clone(),
                    None,
                    None,
                    2,
                    Box::new(NoopStorageProgress),
                    &CancellationToken::new(),
                )
                .unwrap();
            engine.revoke_selected_root(scan_authority.authority_id);
            let entry = result
                .entries
                .iter()
                .find(|entry| entry.display_name == name)
                .unwrap();
            let node_id = entry.node_id.clone();
            let authority = engine
                .register_selected_root(canonical.display().to_string())
                .unwrap();
            Self {
                engine,
                root,
                authority_id: authority.authority_id,
                review_id: result.review_id,
                node_id: node_id.clone(),
                candidate_ids: vec![node_id],
                paths: vec![path],
            }
        }

        fn with_reviewed_files(count: usize) -> Self {
            let root = tempfile::TempDir::new().unwrap();
            let mut paths = Vec::with_capacity(count);
            for index in 0..count {
                let path = root.path().join(format!("review-{index}.txt"));
                std::fs::write(&path, format!("fixture-{index}")).unwrap();
                paths.push(path);
            }
            let canonical = root.path().canonicalize().unwrap();
            let engine = EmeraldEngine::new();
            let scan_authority = engine
                .register_selected_root(canonical.display().to_string())
                .unwrap();
            let result = engine
                .analyze_selected_root(
                    scan_authority.authority_id.clone(),
                    None,
                    None,
                    2,
                    Box::new(NoopStorageProgress),
                    &CancellationToken::new(),
                )
                .unwrap();
            engine.revoke_selected_root(scan_authority.authority_id);
            let mut candidate_ids: Vec<String> = result
                .entries
                .iter()
                .map(|entry| entry.node_id.clone())
                .collect();
            candidate_ids.sort();
            let authority = engine
                .register_selected_root(canonical.display().to_string())
                .unwrap();
            Self {
                engine,
                root,
                authority_id: authority.authority_id,
                review_id: result.review_id,
                node_id: candidate_ids.first().cloned().unwrap_or_default(),
                candidate_ids,
                paths,
            }
        }

        fn all_sources_exist(&self) -> bool {
            self.paths.iter().all(|path| path.exists())
        }

        fn replace_reviewed_file(&self, bytes: &[u8]) {
            let path = &self.paths[0];
            std::fs::rename(path, path.with_extension("reviewed-old")).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        #[cfg(unix)]
        fn replace_reviewed_file_with_symlink(&self) {
            use std::os::unix::fs::symlink;

            let path = &self.paths[0];
            let target = self.root.path().join("symlink-target");
            std::fs::write(&target, b"target").unwrap();
            std::fs::rename(path, path.with_extension("reviewed-old")).unwrap();
            symlink(target, path).unwrap();
        }

        #[cfg(unix)]
        fn replace_reviewed_file_with_fifo(&self) {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt;

            let path = &self.paths[0];
            std::fs::rename(path, path.with_extension("reviewed-old")).unwrap();
            let fifo_path = CString::new(path.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(fifo_path.as_ptr(), 0o600) }, 0);
        }
    }

    #[test]
    fn space_lens_cleanup_returns_exact_opaque_item_outcomes() {
        let fixture = SelectedStorageFixture::with_reviewed_files(2);
        let selected_id = fixture.candidate_ids[0].clone();
        let selected = fixture
            .engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .get(&fixture.review_id)
            .unwrap()
            .candidates
            .get(&selected_id)
            .unwrap()
            .clone();
        let trash = tempfile::tempdir().unwrap();
        let trash_path = trash.path().join("moved-to-trash");
        crate::cleaner::install_trash_executor_hook(move |source| {
            std::fs::rename(source, &trash_path).map_err(|error| error.to_string())
        });

        let result = {
            fixture.engine.cleanup_space_lens_selection(
                fixture.authority_id.clone(),
                fixture.review_id.clone(),
                vec![selected_id.clone()],
                FfiCleanupOptions {
                    use_trash: true,
                    secure_delete: false,
                    force: false,
                    dry_run: false,
                },
            )
        }
        .unwrap();

        assert_eq!(result.terminal, FfiStorageCleanupTerminal::Completed);
        assert_eq!(result.files_moved, 1);
        assert_eq!(result.bytes_moved, selected.bytes);
        assert_eq!(
            result.items,
            vec![FfiStorageCleanupItemResult {
                candidate_id: selected_id,
                safe_label: selected.safe_label,
                bytes: selected.bytes,
                terminal: FfiStorageCleanupItemTerminal::MovedToTrash,
            }]
        );
        assert!(!selected.path.exists());
        assert_eq!(fixture.paths.iter().filter(|path| path.exists()).count(), 1);
        let public = format!("{result:?}");
        assert!(!public.contains(fixture.root.path().to_string_lossy().as_ref()));
        assert!(!public.contains("moved-to-trash"));
    }

    #[test]
    fn space_lens_cleanup_rejects_non_trash_options() {
        let fixture = SelectedStorageFixture::with_reviewed_files(2);
        let result = fixture.engine.cleanup_space_lens_selection(
            fixture.authority_id.clone(),
            fixture.review_id.clone(),
            fixture.candidate_ids.clone(),
            FfiCleanupOptions {
                use_trash: false,
                secure_delete: false,
                force: false,
                dry_run: false,
            },
        );
        assert!(matches!(result, Err(EmeraldError::PermissionDenied { .. })));
        assert!(fixture.all_sources_exist());

        let replay = fixture.engine.cleanup_space_lens_selection(
            fixture.authority_id.clone(),
            fixture.review_id.clone(),
            fixture.candidate_ids.clone(),
            FfiCleanupOptions {
                use_trash: true,
                secure_delete: false,
                force: false,
                dry_run: false,
            },
        );
        assert!(matches!(replay, Err(EmeraldError::PermissionDenied { .. })));
        assert!(fixture.all_sources_exist());
    }

    #[test]
    fn space_lens_cleanup_reports_identity_changed_without_attempting_siblings() {
        let fixture = SelectedStorageFixture::with_reviewed_files(2);
        let reviews = fixture.engine.space_lens_reviews.lock().unwrap();
        let review = reviews.get(&fixture.review_id).unwrap();
        let changed_id = review
            .candidates
            .iter()
            .find(|(_, candidate)| candidate.safe_label == "review-1.txt")
            .map(|(candidate_id, _)| candidate_id.clone())
            .unwrap();
        let untouched_id = review
            .candidates
            .iter()
            .find(|(_, candidate)| candidate.safe_label == "review-0.txt")
            .map(|(candidate_id, _)| candidate_id.clone())
            .unwrap();
        drop(reviews);
        std::fs::rename(
            &fixture.paths[1],
            fixture.paths[1].with_extension("reviewed-old"),
        )
        .unwrap();
        std::fs::write(&fixture.paths[1], b"replacement").unwrap();

        let result = {
            fixture.engine.cleanup_space_lens_selection(
                fixture.authority_id.clone(),
                fixture.review_id.clone(),
                vec![untouched_id.clone(), changed_id.clone()],
                FfiCleanupOptions {
                    use_trash: true,
                    secure_delete: false,
                    force: false,
                    dry_run: false,
                },
            )
        }
        .unwrap();

        assert_eq!(result.terminal, FfiStorageCleanupTerminal::Partial);
        assert_eq!(result.files_moved, 0);
        assert_eq!(result.bytes_moved, 0);
        assert_eq!(result.items.len(), 2);
        assert_eq!(result.items[0].candidate_id, untouched_id);
        assert_eq!(
            result.items[0].terminal,
            FfiStorageCleanupItemTerminal::NotAttempted
        );
        assert_eq!(result.items[1].candidate_id, changed_id);
        assert_eq!(
            result.items[1].terminal,
            FfiStorageCleanupItemTerminal::IdentityChanged
        );
        assert!(fixture.all_sources_exist());
    }

    #[test]
    fn duplicate_or_replayed_selection_is_rejected_before_mutation() {
        let fixture = SelectedStorageFixture::with_reviewed_files(2);
        let duplicate = fixture.candidate_ids[0].clone();
        let options = FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        };

        let result = fixture.engine.cleanup_space_lens_selection(
            fixture.authority_id.clone(),
            fixture.review_id.clone(),
            vec![duplicate.clone(), duplicate],
            options.clone(),
        );
        assert!(matches!(result, Err(EmeraldError::PermissionDenied { .. })));
        assert!(fixture.all_sources_exist());

        let replay = fixture.engine.cleanup_space_lens_selection(
            fixture.authority_id.clone(),
            fixture.review_id.clone(),
            fixture.candidate_ids.clone(),
            options,
        );
        assert!(matches!(replay, Err(EmeraldError::PermissionDenied { .. })));
        assert!(fixture.all_sources_exist());
    }

    #[derive(Clone, Default)]
    struct RecordingStorageActionCallback(Arc<AtomicUsize>);

    impl FfiStorageItemActionCallback for RecordingStorageActionCallback {
        fn dispatch(&self, _action: FfiStorageItemAction, _validated_path: String) -> bool {
            self.0.fetch_add(1, Ordering::SeqCst);
            true
        }
    }

    impl RecordingStorageActionCallback {
        fn invocations(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct PanickingStorageActionCallback;

    impl FfiStorageItemActionCallback for PanickingStorageActionCallback {
        fn dispatch(&self, _action: FfiStorageItemAction, _validated_path: String) -> bool {
            panic!("native dispatch failure")
        }
    }

    #[test]
    fn item_action_dispatches_only_the_resolved_opaque_node() {
        let fixture = SelectedStorageFixture::new_file("preview.txt", b"preview");
        let callback = RecordingStorageActionCallback::default();

        let result = fixture
            .engine
            .dispatch_selected_storage_item_action(
                fixture.authority_id.clone(),
                fixture.review_id.clone(),
                fixture.candidate_ids[0].clone(),
                FfiStorageItemAction::QuickLook,
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Dispatched);
        assert_eq!(result.reason, FfiStorageItemActionReason::NotApplicable);
        assert_eq!(callback.invocations(), 1);

        let forged = RecordingStorageActionCallback::default();
        let rejected = fixture
            .engine
            .dispatch_selected_storage_item_action(
                fixture.authority_id.clone(),
                fixture.review_id.clone(),
                "00".repeat(24),
                FfiStorageItemAction::QuickLook,
                Box::new(forged.clone()),
            )
            .unwrap();
        assert_eq!(rejected.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(forged.invocations(), 0);
    }

    #[test]
    fn item_action_rejects_cross_root_node() {
        let fixture = SelectedStorageFixture::new_file("preview.txt", b"preview");
        let other_root = tempfile::TempDir::new().unwrap();
        let other_authority = fixture
            .engine
            .register_selected_root(
                other_root
                    .path()
                    .canonicalize()
                    .unwrap()
                    .display()
                    .to_string(),
            )
            .unwrap();
        let callback = RecordingStorageActionCallback::default();

        let result = fixture
            .engine
            .dispatch_selected_storage_item_action(
                other_authority.authority_id,
                fixture.review_id.clone(),
                fixture.node_id.clone(),
                FfiStorageItemAction::QuickLook,
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(result.reason, FfiStorageItemActionReason::IdentityChanged);
        assert_eq!(callback.invocations(), 0);
    }

    #[test]
    fn item_action_rejects_post_review_replacement_before_callback() {
        let fixture = SelectedStorageFixture::new_file("preview.txt", b"original");
        let callback = RecordingStorageActionCallback::default();
        fixture.replace_reviewed_file(b"replacement");

        let result = fixture
            .engine
            .dispatch_selected_storage_item_action(
                fixture.authority_id.clone(),
                fixture.review_id.clone(),
                fixture.node_id.clone(),
                FfiStorageItemAction::QuickLook,
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(result.reason, FfiStorageItemActionReason::IdentityChanged);
        assert_eq!(callback.invocations(), 0);
    }

    #[test]
    fn item_action_result_never_contains_path() {
        let fixture = SelectedStorageFixture::new_file("private-preview.txt", b"preview");
        let callback = RecordingStorageActionCallback::default();
        let result = fixture
            .engine
            .dispatch_selected_storage_item_action(
                fixture.authority_id,
                fixture.review_id,
                fixture.node_id,
                FfiStorageItemAction::QuickLook,
                Box::new(callback.clone()),
            )
            .unwrap();

        let public = format!("{result:?}");
        assert!(!public.contains(fixture.root.path().to_string_lossy().as_ref()));
        assert!(!public.contains(fixture.paths[0].to_string_lossy().as_ref()));
        assert_eq!(callback.invocations(), 1);
    }

    #[test]
    fn item_action_maps_native_callback_panics_to_a_typed_rejection() {
        let fixture = SelectedStorageFixture::new_file("preview.txt", b"preview");

        let result = fixture.engine.dispatch_selected_storage_item_action(
            fixture.authority_id,
            fixture.review_id,
            fixture.node_id,
            FfiStorageItemAction::QuickLook,
            Box::new(PanickingStorageActionCallback),
        );

        let result = result.unwrap();
        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(
            result.reason,
            FfiStorageItemActionReason::NativeDispatchRejected
        );
    }

    #[test]
    fn item_action_finder_dispatches_a_verified_directory() {
        let fixture = SelectedStorageFixture::new_directory("Preview Folder");
        let callback = RecordingStorageActionCallback::default();

        let result = fixture
            .engine
            .dispatch_selected_storage_item_action(
                fixture.authority_id,
                fixture.review_id,
                fixture.node_id,
                FfiStorageItemAction::RevealInFinder,
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Dispatched);
        assert_eq!(callback.invocations(), 1);
    }

    #[test]
    fn item_action_quick_look_rejects_a_verified_directory() {
        let fixture = SelectedStorageFixture::new_directory("Preview Folder");
        let callback = RecordingStorageActionCallback::default();

        let result = fixture
            .engine
            .dispatch_selected_storage_item_action(
                fixture.authority_id,
                fixture.review_id,
                fixture.node_id,
                FfiStorageItemAction::QuickLook,
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Unsupported);
        assert_eq!(result.reason, FfiStorageItemActionReason::UnsupportedType);
        assert_eq!(callback.invocations(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn item_action_rejects_symlink_and_fifo_replacements_before_callback() {
        let symlink_fixture = SelectedStorageFixture::new_file("preview.txt", b"preview");
        let symlink_callback = RecordingStorageActionCallback::default();
        symlink_fixture.replace_reviewed_file_with_symlink();
        let symlink_result = symlink_fixture
            .engine
            .dispatch_selected_storage_item_action(
                symlink_fixture.authority_id,
                symlink_fixture.review_id,
                symlink_fixture.node_id,
                FfiStorageItemAction::QuickLook,
                Box::new(symlink_callback.clone()),
            )
            .unwrap();
        assert_eq!(
            symlink_result.terminal,
            FfiStorageItemActionTerminal::Rejected
        );
        assert_eq!(symlink_callback.invocations(), 0);

        let fifo_fixture = SelectedStorageFixture::new_file("preview.txt", b"preview");
        let fifo_callback = RecordingStorageActionCallback::default();
        fifo_fixture.replace_reviewed_file_with_fifo();
        let fifo_result = fifo_fixture
            .engine
            .dispatch_selected_storage_item_action(
                fifo_fixture.authority_id,
                fifo_fixture.review_id,
                fifo_fixture.node_id,
                FfiStorageItemAction::QuickLook,
                Box::new(fifo_callback.clone()),
            )
            .unwrap();
        assert_eq!(fifo_result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(fifo_callback.invocations(), 0);
    }

    #[test]
    fn item_action_rejects_review_evicted_before_final_recheck() {
        let fixture = SelectedStorageFixture::new_file("preview.txt", b"preview");
        let SelectedStorageFixture {
            engine,
            root: _root,
            authority_id,
            review_id,
            node_id,
            candidate_ids: _,
            paths: _,
        } = fixture;
        let engine = Arc::new(engine);
        let hook_engine = Arc::clone(&engine);
        let hook_review_id = review_id.clone();
        engine.test_set_item_action_before_final_recheck(move || {
            hook_engine
                .space_lens_reviews
                .lock()
                .unwrap()
                .remove(&hook_review_id);
        });
        let callback = RecordingStorageActionCallback::default();

        let result = engine
            .dispatch_selected_storage_item_action(
                authority_id,
                review_id,
                node_id,
                FfiStorageItemAction::QuickLook,
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(result.reason, FfiStorageItemActionReason::IdentityChanged);
        assert_eq!(callback.invocations(), 0);
    }

    #[test]
    fn item_action_rejects_review_candidate_label_change_before_final_recheck() {
        let fixture = SelectedStorageFixture::new_file("preview.txt", b"preview");
        let SelectedStorageFixture {
            engine,
            root: _root,
            authority_id,
            review_id,
            node_id,
            candidate_ids: _,
            paths: _,
        } = fixture;
        let engine = Arc::new(engine);
        let hook_engine = Arc::clone(&engine);
        let hook_review_id = review_id.clone();
        let hook_node_id = node_id.clone();
        engine.test_set_item_action_before_final_recheck(move || {
            hook_engine
                .space_lens_reviews
                .lock()
                .unwrap()
                .get_mut(&hook_review_id)
                .unwrap()
                .candidates
                .get_mut(&hook_node_id)
                .unwrap()
                .safe_label = "changed label".into();
        });
        let callback = RecordingStorageActionCallback::default();

        let result = engine
            .dispatch_selected_storage_item_action(
                authority_id,
                review_id,
                node_id,
                FfiStorageItemAction::QuickLook,
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(result.reason, FfiStorageItemActionReason::IdentityChanged);
        assert_eq!(callback.invocations(), 0);
    }

    #[test]
    fn item_action_rejects_review_ttl_expiry_before_final_recheck() {
        let fixture = SelectedStorageFixture::new_file("preview.txt", b"preview");
        let SelectedStorageFixture {
            engine,
            root: _root,
            authority_id,
            review_id,
            node_id,
            candidate_ids: _,
            paths: _,
        } = fixture;
        let engine = Arc::new(engine);
        let hook_engine = Arc::clone(&engine);
        let hook_review_id = review_id.clone();
        engine.test_set_item_action_before_final_recheck(move || {
            hook_engine
                .space_lens_reviews
                .lock()
                .unwrap()
                .get_mut(&hook_review_id)
                .unwrap()
                .captured_at =
                Instant::now() - EmeraldEngine::SPACE_LENS_REVIEW_TTL - Duration::from_secs(1);
        });
        let callback = RecordingStorageActionCallback::default();

        let result = engine
            .dispatch_selected_storage_item_action(
                authority_id,
                review_id,
                node_id,
                FfiStorageItemAction::QuickLook,
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(result.reason, FfiStorageItemActionReason::IdentityChanged);
        assert_eq!(callback.invocations(), 0);
    }

    #[test]
    fn item_action_rejects_external_exclusion_before_final_recheck() {
        let fixture = SelectedStorageFixture::new_file("preview.txt", b"preview");
        let store_path = fixture.root.path().join("storage-exclusions-v1.json");
        let root_path = fixture.root.path().canonicalize().unwrap();
        let candidate_path = fixture.paths[0].canonicalize().unwrap();
        let SelectedStorageFixture {
            mut engine,
            root: _root,
            authority_id,
            review_id,
            node_id,
            candidate_ids: _,
            paths: _,
        } = fixture;
        engine.storage_exclusions =
            Mutex::new(StorageExclusionStore::with_path(store_path.clone()));
        let root_identity = engine
            .resolve_selected_root(&authority_id)
            .unwrap()
            .identity()
            .clone();
        let engine = Arc::new(engine);
        engine.test_set_item_action_before_final_recheck(move || {
            StorageExclusionStore::with_path(store_path)
                .create(
                    root_fingerprint(&root_identity),
                    relative_path_digest(&root_path, &candidate_path).unwrap(),
                    "preview.txt".into(),
                    1,
                )
                .unwrap();
        });
        let callback = RecordingStorageActionCallback::default();

        let result = engine
            .dispatch_selected_storage_item_action(
                authority_id,
                review_id,
                node_id,
                FfiStorageItemAction::QuickLook,
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(result.reason, FfiStorageItemActionReason::InputUnavailable);
        assert_eq!(callback.invocations(), 0);
    }

    struct RecordingDownloadsProgressCallback {
        started: Instant,
        first_progress: Arc<Mutex<Option<Duration>>>,
        events: Arc<Mutex<Vec<FfiProgressInfo>>>,
    }

    #[derive(Clone)]
    struct RecordingStorageProgressCallback {
        events: Arc<Mutex<Vec<FfiProgressInfo>>>,
    }

    impl FfiProgressCallback for RecordingStorageProgressCallback {
        fn on_progress(&self, progress: FfiProgressInfo) {
            self.events.lock().unwrap().push(progress);
        }
    }

    struct CancelStorageAfterConfirmedProgress {
        token: Arc<CancellationToken>,
        events: Arc<Mutex<Vec<FfiProgressInfo>>>,
    }

    impl FfiProgressCallback for CancelStorageAfterConfirmedProgress {
        fn on_progress(&self, progress: FfiProgressInfo) {
            if progress.current >= 64 {
                self.token.cancel();
            }
            self.events.lock().unwrap().push(progress);
        }
    }

    struct PersistExclusionAfterConfirmedProgress {
        fired: AtomicBool,
        store_path: PathBuf,
        root_fingerprint: [u8; 32],
        relative_digest: [u8; 32],
    }

    impl FfiProgressCallback for PersistExclusionAfterConfirmedProgress {
        fn on_progress(&self, progress: FfiProgressInfo) {
            if progress.current >= 64 && !self.fired.swap(true, Ordering::AcqRel) {
                StorageExclusionStore::with_path(self.store_path.clone())
                    .create(
                        self.root_fingerprint,
                        self.relative_digest,
                        "Secret.mov".into(),
                        2,
                    )
                    .unwrap();
            }
        }
    }

    impl FfiProgressCallback for RecordingDownloadsProgressCallback {
        fn on_progress(&self, progress: FfiProgressInfo) {
            let mut first_progress = self.first_progress.lock().unwrap();
            first_progress.get_or_insert_with(|| self.started.elapsed());
            drop(first_progress);
            self.events.lock().unwrap().push(progress);
        }
    }

    struct NoopSmartCareProgressCallback;

    impl FfiSmartCareProgressCallback for NoopSmartCareProgressCallback {
        fn on_progress(&self, _progress: super::super::FfiSmartCareProgress) {}
    }

    #[cfg(not(feature = "app-store"))]
    #[test]
    fn performance_ffi_preserves_partial_per_step_postconditions() {
        let result = crate::speed::OptimizationResult::failure_with_status(
            crate::speed::OptimizationTask::FlushDNSCache,
            crate::speed::OptimizationStatus::Partial,
            "Partially completed".into(),
        )
        .with_performance_steps(vec![
            crate::speed::performance_helper::StepAcknowledgement::new(
                crate::speed::performance_helper::HelperStep::DnsCacheFlush,
                crate::speed::performance_helper::StepTerminal::Completed,
            ),
            crate::speed::performance_helper::StepAcknowledgement::new(
                crate::speed::performance_helper::HelperStep::MdnsResponderReload,
                crate::speed::performance_helper::StepTerminal::TimedOut,
            ),
        ]);

        let ffi = EmeraldEngine::ffi_performance_result(FfiPerformanceTask::FlushDnsCache, result);

        assert_eq!(ffi.status, FfiPerformanceStatus::Partial);
        assert_eq!(ffi.steps.len(), 2);
        assert_eq!(ffi.steps[0].step, FfiPerformanceStep::DnsCacheFlush);
        assert_eq!(ffi.steps[0].status, FfiPerformanceStepStatus::Completed);
        assert_eq!(ffi.steps[1].step, FfiPerformanceStep::MdnsResponderReload);
        assert_eq!(ffi.steps[1].status, FfiPerformanceStepStatus::TimedOut);
    }

    #[test]
    fn smart_care_run_empty_selection_uses_exported_consuming_entry_point() {
        let engine = EmeraldEngine::new();
        let token = engine
            .smart_care_sessions
            .install(crate::ffi::smart_care::StoredSmartCareSession::empty(
                Instant::now(),
            ))
            .unwrap();

        let result = engine
            .run_smart_care_with_progress(
                FfiSmartCareRunRequest {
                    token: token.clone(),
                    selections: Vec::new(),
                },
                Box::new(NoopSmartCareProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.status, super::super::FfiSmartCareRunStatus::Skipped);
        assert!(engine
            .smart_care_sessions
            .take_for_run(&token, Duration::from_secs(15 * 60))
            .is_err());
    }

    struct CancelOnFirstProgressCallback {
        token: Arc<CancellationToken>,
        progress_log: Arc<Mutex<Vec<u64>>>,
    }

    impl FfiProgressCallback for CancelOnFirstProgressCallback {
        fn on_progress(&self, progress: FfiProgressInfo) {
            self.progress_log.lock().unwrap().push(progress.current);
            self.token.cancel();
        }
    }

    #[test]
    fn shredder_pass_count_resolves_policy_mode() {
        assert_eq!(
            shredder_mode(0).unwrap(),
            crate::cleaner::DeletionMode::PermanentDelete
        );
        assert_eq!(
            shredder_mode(1).unwrap(),
            crate::cleaner::DeletionMode::SecureDelete
        );
        assert_eq!(
            shredder_mode(35).unwrap(),
            crate::cleaner::DeletionMode::SecureDelete
        );
        assert!(shredder_mode(36).is_err());
    }

    #[test]
    fn shredder_capability_is_identity_bound_batch_preflighted_and_one_shot() {
        let temp = tempfile::Builder::new()
            .prefix("shred-capability-")
            .tempdir_in(crate::home_dir().unwrap())
            .unwrap();
        let first = temp.path().join("first.txt");
        let displaced = temp.path().join("captured-first.txt");
        let second = temp.path().join("second.txt");
        std::fs::write(&first, b"captured").unwrap();
        std::fs::write(&second, b"second").unwrap();
        let engine = EmeraldEngine::new();
        let token = engine
            .prepare_shred_capability(
                vec![
                    first.to_string_lossy().into_owned(),
                    second.to_string_lossy().into_owned(),
                ],
                7,
            )
            .unwrap();

        std::fs::rename(&first, &displaced).unwrap();
        std::fs::write(&first, b"replacement").unwrap();
        let result = engine.execute_shred_capability(token.clone());

        assert!(result.is_err());
        assert!(first.exists(), "replacement must survive");
        assert!(displaced.exists(), "captured object must survive mismatch");
        assert!(
            second.exists(),
            "batch preflight must precede every mutation"
        );
        assert!(
            engine.execute_shred_capability(token).is_err(),
            "replay denied"
        );
    }

    #[test]
    fn shredder_capability_binds_permanent_mode_zero_passes_and_expires_or_revokes() {
        let temp = tempfile::Builder::new()
            .prefix("shred-capability-")
            .tempdir_in(crate::home_dir().unwrap())
            .unwrap();
        let file = temp.path().join("permanent.txt");
        std::fs::write(&file, b"delete").unwrap();
        let engine = EmeraldEngine::new();
        let token = engine
            .prepare_shred_capability(vec![file.to_string_lossy().into_owned()], 0)
            .unwrap();
        assert!(engine.revoke_shred_capability(token.clone()));
        assert!(engine.execute_shred_capability(token).is_err());
        assert!(file.exists());

        let expired = engine
            .prepare_shred_capability(vec![file.to_string_lossy().into_owned()], 0)
            .unwrap();
        engine
            .shred_capabilities
            .lock()
            .unwrap()
            .get_mut(&expired)
            .unwrap()
            .captured_at =
            Instant::now() - EmeraldEngine::SHRED_CAPABILITY_TTL - Duration::from_secs(1);
        assert!(engine.execute_shred_capability(expired).is_err());
        assert!(file.exists());

        assert!(engine
            .prepare_shred_capability(vec![file.to_string_lossy().into_owned()], 36)
            .is_err());
    }

    #[test]
    fn shredder_capability_rejects_inconsistent_mode_pass_and_path_metadata() {
        let temp = tempfile::Builder::new()
            .prefix("shred-capability-")
            .tempdir_in(crate::home_dir().unwrap())
            .unwrap();
        let prepare = |engine: &EmeraldEngine, name: &str| {
            let file = temp.path().join(name);
            std::fs::write(&file, b"preserve").unwrap();
            let token = engine
                .prepare_shred_capability(vec![file.to_string_lossy().into_owned()], 0)
                .unwrap();
            (file, token)
        };
        let engine = EmeraldEngine::new();

        let (wrong_mode_file, wrong_mode) = prepare(&engine, "wrong-mode.txt");
        engine
            .shred_capabilities
            .lock()
            .unwrap()
            .get_mut(&wrong_mode)
            .unwrap()
            .mode = crate::cleaner::DeletionMode::Trash;
        assert!(engine.execute_shred_capability(wrong_mode).is_err());
        assert!(wrong_mode_file.exists());

        let (wrong_pass_file, wrong_pass) = prepare(&engine, "wrong-pass.txt");
        engine
            .shred_capabilities
            .lock()
            .unwrap()
            .get_mut(&wrong_pass)
            .unwrap()
            .passes = 7;
        assert!(engine.execute_shred_capability(wrong_pass).is_err());
        assert!(wrong_pass_file.exists());

        let (wrong_path_file, wrong_path) = prepare(&engine, "wrong-path.txt");
        engine
            .shred_capabilities
            .lock()
            .unwrap()
            .get_mut(&wrong_path)
            .unwrap()
            .canonical_paths[0] = temp.path().join("redirected.txt");
        assert!(engine.execute_shred_capability(wrong_path).is_err());
        assert!(wrong_path_file.exists());
    }

    #[test]
    fn shredder_activity_preserves_secure_category_and_typed_mode_details() {
        let temp = tempfile::Builder::new()
            .prefix("emerald-shred-activity-")
            .tempdir_in(crate::home_dir().unwrap())
            .unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let engine = EmeraldEngine::new();

        let secure_file = temp.path().join("secure.txt");
        std::fs::write(&secure_file, b"secure").unwrap();
        let secure_token = engine
            .prepare_shred_capability(vec![secure_file.to_string_lossy().into_owned()], 1)
            .unwrap();
        let secure = engine.execute_shred_capability(secure_token).unwrap();
        record_shred_execution_to(&log, &secure);

        let permanent_file = temp.path().join("permanent.txt");
        std::fs::write(&permanent_file, b"permanent").unwrap();
        let permanent_token = engine
            .prepare_shred_capability(vec![permanent_file.to_string_lossy().into_owned()], 0)
            .unwrap();
        let permanent = engine.execute_shred_capability(permanent_token).unwrap();
        record_shred_execution_to(&log, &permanent);

        let events = log.all();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, crate::activity::ActivityKind::SecureShred);
        assert_eq!(events[0].label, "Secure Shred");
        assert_eq!(
            events[0].mode,
            Some(crate::cleaner::DeletionMode::SecureDelete)
        );
        assert_eq!(events[0].logical_bytes_removed, 6);
        assert_eq!(events[0].available_capacity_delta, None);
        assert_eq!(events[0].bytes_ready_to_reclaim, 0);
        assert_eq!(events[0].items_removed, 1);
        assert_eq!(events[1].kind, crate::activity::ActivityKind::Other);
        assert_eq!(events[1].label, "Permanent Delete");
        assert_eq!(
            events[1].mode,
            Some(crate::cleaner::DeletionMode::PermanentDelete)
        );
        assert_eq!(events[1].logical_bytes_removed, 9);
        assert_eq!(events[1].items_removed, 1);
    }

    #[test]
    fn raw_shred_paths_are_not_an_execution_authority() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("raw.txt");
        std::fs::write(&file, b"preserve").unwrap();
        let engine = EmeraldEngine::new();

        let result = engine.shred_files(vec![file.to_string_lossy().into_owned()], 0);

        assert!(result.is_err());
        assert!(file.exists());
    }

    #[test]
    fn malware_ffi_rejects_trash_and_maps_specialized_actions() {
        assert_eq!(
            malware_action_mode(FfiQuarantineAction::Quarantine).unwrap(),
            crate::cleaner::DeletionMode::Quarantine
        );
        assert!(malware_action_mode(FfiQuarantineAction::Delete).is_err());
        assert!(malware_action_mode(FfiQuarantineAction::MoveToTrash).is_err());
    }

    #[test]
    fn malware_selected_root_scan_excludes_other_roots_and_binds_remediation() {
        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let fixture = tempfile::tempdir().unwrap();
        let selected = fixture.path().join("Selected Folder");
        let outside = fixture.path().join("Outside Folder");
        std::fs::create_dir(&selected).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let selected = selected.canonicalize().unwrap();
        let outside = outside.canonicalize().unwrap();
        std::fs::write(selected.join("selected-eicar.bin"), EICAR).unwrap();
        std::fs::write(outside.join("outside-eicar.bin"), EICAR).unwrap();

        let engine = EmeraldEngine::new();
        let selected_authority = engine
            .register_selected_root(selected.display().to_string())
            .unwrap();
        let result = engine
            .scan_threats_selected_root(
                selected_authority.authority_id.clone(),
                FfiScanDepth::Quick,
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.threats.len(), 1);
        assert_eq!(result.threats[0].safe_label, "Detected item 1");
        assert!(!format!("{result:?}").contains(selected.to_string_lossy().as_ref()));
        assert!(!format!("{result:?}").contains(outside.to_string_lossy().as_ref()));

        let other_authority = engine
            .register_selected_root(outside.display().to_string())
            .unwrap();
        let rejected = engine.handle_threat_selected_root(
            other_authority.authority_id,
            result.threats[0].finding_id.clone(),
            FfiQuarantineAction::Quarantine,
        );
        assert_eq!(rejected.terminal, FfiQuarantineTerminal::Rejected);
        assert!(selected.join("selected-eicar.bin").exists());
        assert!(outside.join("outside-eicar.bin").exists());
    }

    #[test]
    fn malware_public_findings_are_opaque_redacted_and_provenance_bound() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private-customer-name.bin");
        std::fs::write(&path, b"legal fixture").unwrap();
        let threat = crate::models::protection::ThreatInfo {
            path: path.clone(),
            threat_name: "EICAR-Test-File".into(),
            severity: crate::models::protection::ThreatSeverity::High,
            category: crate::models::protection::ThreatCategory::Malware,
            description: "Legal anti-malware test signal".into(),
            matched_rule: "yara/Legal_EICAR_Test_File".into(),
        };
        let engine = EmeraldEngine::new();

        let findings = engine
            .install_and_publicize_threats(std::slice::from_ref(&threat), "feed:7")
            .unwrap();

        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding.safe_label, "Detected item 1");
        assert_eq!(finding.threat_family, "EICAR-Test-File");
        assert_eq!(finding.threat_type, FfiThreatType::Malware);
        assert_eq!(finding.signal, FfiDetectionSignal::Yara);
        assert_eq!(finding.definition_version, "feed:7");
        assert_eq!(finding.reason, FfiThreatReason::ContentSignatureMatch);
        assert_eq!(finding.confidence, FfiThreatConfidence::High);
        assert_eq!(finding.finding_id.len(), 48);
        for public_value in [
            &finding.finding_id,
            &finding.safe_label,
            &finding.threat_family,
            &finding.definition_version,
        ] {
            assert!(!public_value.contains("private-customer-name"));
            assert!(!public_value.contains(temp.path().to_string_lossy().as_ref()));
        }
    }

    #[test]
    fn malware_ffi_scan_core_passes_the_actual_token_and_returns_cancelled_truth() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("candidate.bin"), b"clean fixture").unwrap();
        let engine = EmeraldEngine::new();
        let token = CancellationToken::new();
        token.cancel();

        let result = engine
            .scan_threat_paths_controlled(
                &[temp.path().to_path_buf()],
                crate::protection::scanner::ScanBudget::quick(),
                &token,
            )
            .unwrap();

        assert_eq!(result.terminal, FfiScanTerminal::Cancelled);
        assert!(result.threats.is_empty());
        assert_eq!(result.files_scanned, 0);
    }

    #[test]
    fn malware_ffi_scan_preserves_distinct_canonical_rule_authorities() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(
            temp.path().join("GenieoInstallCore.dylib"),
            b"clean legal multi-rule fixture",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = temp.path().join("GenieoInstallCore.dylib");
            let mut permissions = std::fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(path, permissions).unwrap();
        }
        let result = EmeraldEngine::new()
            .scan_threat_paths_controlled(
                &[temp.path().to_path_buf()],
                crate::protection::scanner::ScanBudget::quick(),
                &CancellationToken::new(),
            )
            .unwrap();

        let families = result
            .threats
            .iter()
            .map(|finding| finding.threat_family.as_str())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(
            families,
            std::collections::HashSet::from(["OSX/Genieo", "OSX/InstallCore"])
        );
        assert!(result
            .threats
            .iter()
            .all(|finding| finding.signal == FfiDetectionSignal::EmeraldSignature));
        assert_eq!(result.terminal, FfiScanTerminal::Completed);
        assert!(result.issue_reasons.is_empty());
    }

    #[test]
    fn malware_ffi_finding_limit_is_typed_partial_instead_of_completed_truncation() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("legal-fixture.bin");
        std::fs::write(&path, b"legal fixture").unwrap();
        let threat = crate::models::protection::ThreatInfo {
            path,
            threat_name: "Fixture.Threat".into(),
            severity: crate::models::protection::ThreatSeverity::High,
            category: crate::models::protection::ThreatCategory::Malware,
            description: String::new(),
            matched_rule: "test".into(),
        };
        let mut core =
            crate::models::protection::ProtectionResult::clean(1, Duration::from_millis(1));
        core.threats = vec![threat; EmeraldEngine::MAX_THREAT_DELETION_PREVIEWS + 1];
        core.status =
            crate::models::protection::ProtectionStatus::ThreatsFound(core.threats.len() as u32);
        let next = std::cell::Cell::new(0_u64);

        let result = EmeraldEngine::new()
            .publicize_protection_result_with_id_factory(core, "test:1", None, || {
                let value = next.get();
                next.set(value + 1);
                Ok(format!("{value:048x}"))
            })
            .unwrap();

        assert_eq!(
            result.threats.len(),
            EmeraldEngine::MAX_THREAT_DELETION_PREVIEWS
        );
        assert_eq!(result.terminal, FfiScanTerminal::Partial);
        assert_eq!(
            result.issue_reasons,
            vec![FfiScanIssueReason::FindingLimitExceeded]
        );
    }

    #[test]
    fn malware_preview_resolves_only_opaque_finding_id() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("threat.bin");
        std::fs::write(&path, b"fixture").unwrap();
        let threat = crate::models::protection::ThreatInfo {
            path: path.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: crate::models::protection::ThreatSeverity::High,
            category: crate::models::protection::ThreatCategory::Malware,
            description: String::new(),
            matched_rule: "test".into(),
        };
        let engine = EmeraldEngine::new();
        let finding = engine
            .install_and_publicize_threats(&[threat], "builtin:1")
            .unwrap()
            .remove(0);

        assert!(engine
            .consume_threat_remediation_preview(
                path.to_string_lossy().as_ref(),
                FfiQuarantineAction::Quarantine,
                None,
            )
            .is_err());
        assert!(engine
            .consume_threat_remediation_preview(
                &finding.finding_id,
                FfiQuarantineAction::Quarantine,
                None,
            )
            .is_ok());
    }

    #[test]
    fn malware_finding_id_collision_retries_and_failure_is_bounded_atomic() {
        let temp = tempfile::tempdir().unwrap();
        let make_threat = |name: &str| {
            let path = temp.path().join(name);
            std::fs::write(&path, b"fixture").unwrap();
            crate::models::protection::ThreatInfo {
                path,
                threat_name: name.into(),
                severity: crate::models::protection::ThreatSeverity::High,
                category: crate::models::protection::ThreatCategory::Malware,
                description: String::new(),
                matched_rule: "test".into(),
            }
        };
        let threats = [make_threat("one"), make_threat("two")];
        let engine = EmeraldEngine::new();
        let mut ids =
            std::collections::VecDeque::from(["a".repeat(48), "a".repeat(48), "b".repeat(48)]);
        let findings = engine
            .install_and_publicize_threats_with_id_factory(&threats, "test:1", None, || {
                Ok(ids.pop_front().unwrap())
            })
            .unwrap();
        assert_eq!(findings[0].finding_id, "a".repeat(48));
        assert_eq!(findings[1].finding_id, "b".repeat(48));

        let error = engine
            .install_and_publicize_threats_with_id_factory(&threats, "test:1", None, || {
                Ok("c".repeat(48))
            })
            .unwrap_err();
        assert!(error.to_string().contains("unique opaque finding IDs"));
        assert!(engine.threat_deletion_previews.lock().unwrap().is_empty());
    }

    #[test]
    fn malware_finding_id_expires_and_cannot_be_replayed() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("threat.bin");
        std::fs::write(&path, b"fixture").unwrap();
        let threat = crate::models::protection::ThreatInfo {
            path,
            threat_name: "Fixture.Threat".into(),
            severity: crate::models::protection::ThreatSeverity::High,
            category: crate::models::protection::ThreatCategory::Malware,
            description: String::new(),
            matched_rule: "test".into(),
        };
        let engine = EmeraldEngine::new();
        let finding = engine
            .install_and_publicize_threats(&[threat], "test:1")
            .unwrap()
            .remove(0);
        engine
            .threat_deletion_previews
            .lock()
            .unwrap()
            .get_mut(&finding.finding_id)
            .unwrap()
            .captured_at =
            Instant::now() - EmeraldEngine::THREAT_DELETION_PREVIEW_TTL - Duration::from_secs(1);

        assert!(engine
            .consume_threat_remediation_preview(
                &finding.finding_id,
                FfiQuarantineAction::Quarantine,
                None,
            )
            .is_err());
        assert!(engine
            .consume_threat_remediation_preview(
                &finding.finding_id,
                FfiQuarantineAction::Quarantine,
                None,
            )
            .is_err());
    }

    #[test]
    fn realtime_status_preserves_typed_state_and_never_fabricates_counters() {
        let response = crate::protection::realtime::AgentResponse {
            protocol_version: crate::protection::realtime::AGENT_PROTOCOL_VERSION,
            nonce: [1; 24],
            correlation_id: [2; 16],
            status: crate::protection::realtime::AgentLifecycleStatus::DegradedPermission,
            terminal: crate::protection::realtime::AgentTerminal::Partial,
            recovery: Some(crate::protection::realtime::AgentRecovery::FullRescan),
            queued_events: 17,
            dropped_events: 4,
            reason: crate::protection::realtime::AgentResponseReason::PermissionLost,
            event_page: None,
            cleared_events: 0,
            counters: crate::protection::realtime::AgentCounters {
                events_received: 101,
                files_scanned: 99,
                threats_detected: 3,
                threats_quarantined: 2,
                events_rate_limited: 5,
                events_debounced: 7,
                scan_errors: 11,
                uptime_ms: 12_500,
                watched_roots: 4,
            },
        };
        let connected = realtime_response_to_ffi(response);
        assert_eq!(connected.transport, FfiRealtimeTransport::Connected);
        assert_eq!(
            connected.lifecycle,
            FfiRealtimeLifecycle::DegradedPermission
        );
        assert_eq!(connected.terminal, FfiRealtimeTerminal::Partial);
        assert_eq!(connected.reasons, vec![FfiRealtimeReason::PermissionLost]);
        assert_eq!(connected.queued_events, 17);
        assert_eq!(connected.dropped_events, 4);
        let counters = connected.counters.expect("connected response counters");
        assert_eq!(counters.events_received, 101);
        assert_eq!(counters.uptime_ms, 12_500);
        assert_eq!(counters.watched_roots, 4);

        let timed_out = realtime_failure_to_ffi(AgentClientError::Transport(
            crate::protection::AgentTransportFailure::TimedOut,
        ));
        assert_eq!(timed_out.transport, FfiRealtimeTransport::TimedOut);
        assert_eq!(timed_out.lifecycle, FfiRealtimeLifecycle::Unknown);
        assert_eq!(timed_out.terminal, FfiRealtimeTerminal::NotRequested);
        assert_eq!(
            timed_out.reasons,
            vec![FfiRealtimeReason::TransportTimedOut]
        );
        assert!(timed_out.counters.is_none());
    }

    #[test]
    fn realtime_event_page_uses_opaque_ids_typed_roots_and_bounded_cursors() {
        let cursor = [0xa5; 24];
        let response = crate::protection::realtime::AgentResponse {
            protocol_version: crate::protection::realtime::AGENT_PROTOCOL_VERSION,
            nonce: [1; 24],
            correlation_id: [2; 16],
            status: crate::protection::realtime::AgentLifecycleStatus::Running,
            terminal: crate::protection::realtime::AgentTerminal::Completed,
            recovery: None,
            queued_events: 1,
            dropped_events: 0,
            reason: crate::protection::realtime::AgentResponseReason::NoIssue,
            event_page: Some(crate::protection::realtime::AgentEventPage {
                events: vec![crate::protection::realtime::AgentObjectEvent {
                    object_id: [0x5c; 16],
                    root: crate::protection::realtime::AgentWatchRoot::Downloads,
                    feed_generation: 41,
                }],
                next_cursor: Some(cursor),
                has_more: true,
            }),
            cleared_events: 0,
            counters: crate::protection::realtime::AgentCounters::default(),
        };

        let page = realtime_event_page_to_ffi(response);
        assert_eq!(page.status.transport, FfiRealtimeTransport::Connected);
        assert_eq!(page.status.terminal, FfiRealtimeTerminal::Completed);
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].event_id, "5c".repeat(16));
        assert_eq!(page.events[0].root, FfiRealtimeRoot::Downloads);
        assert_eq!(page.events[0].feed_generation, 41);
        assert_eq!(page.next_cursor.as_deref(), Some("a5".repeat(24).as_str()));
        assert!(page.has_more);
        assert_eq!(
            page.next_cursor.as_deref().and_then(decode_realtime_cursor),
            Some(cursor)
        );
        assert_eq!(decode_realtime_cursor("/Users/customer/secret"), None);
        assert_eq!(decode_realtime_cursor(&"ab".repeat(23)), None);
    }

    #[test]
    fn malware_feed_public_api_accepts_only_bounded_bytes_and_typed_redacted_results() {
        let source = std::fs::read_to_string(file!()).unwrap();
        let feed_api = source
            .split("// Malware rule feed (signed YARA bundles)")
            .nth(1)
            .and_then(|tail| {
                tail.split("// App reset (restore to first-launch state)")
                    .next()
            })
            .unwrap();
        assert!(!feed_api.contains("manifest_path"));
        assert!(!feed_api.contains("manifest_url"));
        assert!(!feed_api.contains("signature_url"));
        assert!(!feed_api.contains("std::fs::read"));

        let private_path = b"/Users/customer/Secret/feed.json".to_vec();
        let result = EmeraldEngine::new().install_malware_feed(private_path, b"invalid".to_vec());
        assert_eq!(result.terminal, FfiFeedOperationTerminal::Rejected);
        assert_eq!(result.reason, FfiFeedOperationReason::VerificationRejected);
        assert_eq!(result.status.source, FfiRuleFeedSource::Builtin);
        let public_debug = format!("{result:?}");
        assert!(!public_debug.contains("customer"));
        assert!(!public_debug.contains("feed.json"));
        assert!(!public_debug.contains("invalid"));
    }

    #[test]
    fn malware_feed_status_reports_available_rules_explicitly() {
        let status = typed_malware_feed_status(|| {
            Ok(crate::protection::RuleFeedStatus {
                source: crate::protection::FeedSource::Builtin,
                bundle_version: None,
                created_unix: None,
                rule_count: 8,
                freshness: crate::protection::rule_feed::FeedFreshness::Builtin,
                emergency_disabled: false,
                connectivity: crate::protection::FeedConnectivity::NotChecked,
            })
        });

        assert_eq!(status.terminal, FfiRuleFeedStatusTerminal::Available);
        assert_eq!(status.reason, FfiRuleFeedStatusReason::NoIssue);
        assert_eq!(status.rule_count, 8);
    }

    #[test]
    fn malware_feed_status_reports_unusable_rules_as_typed_unavailable() {
        let status =
            typed_malware_feed_status(|| Err(FfiRuleFeedStatusReason::DefinitionsUnavailable));

        assert_eq!(status.terminal, FfiRuleFeedStatusTerminal::Unavailable);
        assert_eq!(
            status.reason,
            FfiRuleFeedStatusReason::DefinitionsUnavailable
        );
        assert_eq!(status.rule_count, 0);
    }

    #[test]
    fn malware_feed_status_converts_panic_to_typed_redacted_failure() {
        let status = typed_malware_feed_status(|| -> Result<_, FfiRuleFeedStatusReason> {
            panic!("/Users/customer/Secret/feed.json failed to compile")
        });

        assert_eq!(status.terminal, FfiRuleFeedStatusTerminal::Failed);
        assert_eq!(status.reason, FfiRuleFeedStatusReason::InternalFailure);
        let public_debug = format!("{status:?}");
        assert!(!public_debug.contains("customer"));
        assert!(!public_debug.contains("feed.json"));
        assert!(!public_debug.contains("compile"));
    }

    #[test]
    fn rust_completed_protection_result_is_typed_completed_without_warning_reason() {
        let core = crate::models::protection::ProtectionResult::clean(7, Duration::from_millis(5));
        let public = EmeraldEngine::new()
            .publicize_protection_result(core, "builtin:1")
            .unwrap();

        assert_eq!(public.status, FfiProtectionStatus::Clean);
        assert_eq!(public.terminal, FfiScanTerminal::Completed);
        assert!(public.issue_reasons.is_empty());

        let source =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ffi/types.rs"))
                .unwrap();
        let protection_record = source
            .split("pub struct FfiProtectionResult")
            .nth(1)
            .and_then(|tail| tail.split("pub struct FfiSpeedDiagnosis").next())
            .unwrap();
        assert!(!protection_record.contains("pub status: String"));
        assert!(!protection_record.contains("pub terminal: String"));
        assert!(!protection_record.contains("Vec<String>"));
        let smart_scan_record = source
            .split("pub struct FfiSmartScanResult")
            .nth(1)
            .and_then(|tail| tail.split("pub enum FfiFeature").next())
            .unwrap();
        assert!(!smart_scan_record.contains("pub protection_status: String"));
    }

    #[test]
    fn threat_remediation_preview_is_scan_bound_action_bound_and_one_shot() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("threat.bin");
        let displaced = temp.path().join("captured.bin");
        std::fs::write(&path, b"captured threat").unwrap();
        let threat = crate::models::protection::ThreatInfo {
            path: path.clone(),
            threat_name: "Example.Threat".into(),
            severity: crate::models::protection::ThreatSeverity::Medium,
            category: crate::models::protection::ThreatCategory::SuspiciousAgent,
            description: String::new(),
            matched_rule: "test".into(),
        };
        let engine = EmeraldEngine::new();
        let finding = engine
            .install_and_publicize_threats(std::slice::from_ref(&threat), "test:1")
            .unwrap()
            .remove(0);

        assert!(engine
            .consume_threat_remediation_preview(
                &path.to_string_lossy(),
                FfiQuarantineAction::Quarantine,
                None,
            )
            .is_err());
        let capability = engine
            .consume_threat_remediation_preview(
                &finding.finding_id,
                FfiQuarantineAction::Quarantine,
                None,
            )
            .unwrap();
        assert!(engine
            .consume_threat_remediation_preview(
                &finding.finding_id,
                FfiQuarantineAction::Quarantine,
                None,
            )
            .is_err());

        std::fs::rename(&path, &displaced).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        let result = capability.execute();
        assert!(!result.success);
        assert!(path.exists());
        assert!(displaced.exists());
    }

    #[test]
    fn threat_remediation_previews_can_be_revoked_by_opaque_ids() {
        let temp = tempfile::tempdir().unwrap();
        let first_path = temp.path().join("first.bin");
        let second_path = temp.path().join("second.bin");
        std::fs::write(&first_path, b"first").unwrap();
        std::fs::write(&second_path, b"second").unwrap();
        let threat = |path: PathBuf, name: &str| crate::models::protection::ThreatInfo {
            path,
            threat_name: name.into(),
            severity: crate::models::protection::ThreatSeverity::Medium,
            category: crate::models::protection::ThreatCategory::SuspiciousAgent,
            description: String::new(),
            matched_rule: "test".into(),
        };
        let engine = EmeraldEngine::new();
        let findings = engine
            .install_and_publicize_threats(
                &[threat(first_path, "First"), threat(second_path, "Second")],
                "test:1",
            )
            .unwrap();
        let first_id = findings[0].finding_id.clone();
        let second_id = findings[1].finding_id.clone();

        assert_eq!(
            engine.revoke_threat_remediation_previews(vec![first_id.clone()]),
            1
        );
        assert!(engine
            .consume_threat_remediation_preview(&first_id, FfiQuarantineAction::Delete, None)
            .is_err());
        assert!(engine
            .consume_threat_remediation_preview(&second_id, FfiQuarantineAction::Delete, None)
            .is_ok());
    }

    #[test]
    fn quarantine_review_items_are_opaque_redacted_ttl_and_one_shot() {
        let home = tempfile::tempdir().unwrap();
        let home_path = home.path().canonicalize().unwrap();
        let source = home_path.join("private-false-positive.bin");
        std::fs::write(&source, b"legal reviewed fixture").unwrap();
        let threat = crate::models::protection::ThreatInfo {
            path: source.clone(),
            threat_name: "Fixture.FalsePositive".into(),
            severity: crate::models::protection::ThreatSeverity::Low,
            category: crate::models::protection::ThreatCategory::PUA,
            description: String::new(),
            matched_rule: "test_rule".into(),
        };
        let quarantined = crate::protection::quarantine::prepare_threat_remediation(&threat)
            .unwrap()
            .confirm(crate::protection::quarantine::QuarantineAction::Quarantine)
            .unwrap()
            .execute_controlled_in_home(&home_path, || false)
            .result;
        let quarantine_path = PathBuf::from(quarantined.quarantine_path.unwrap());
        let quarantine_name = quarantine_path.file_name().unwrap().to_str().unwrap();
        let preview = crate::protection::quarantine::prepare_quarantine_review_in_home(
            &home_path,
            quarantine_name,
            1_700_000_000,
        )
        .unwrap();
        let engine = EmeraldEngine::new();
        let item = engine
            .install_and_publicize_quarantine_reviews(vec![preview], || Ok("d".repeat(48)))
            .unwrap()
            .remove(0);

        assert_eq!(item.item_id, "d".repeat(48));
        assert_eq!(item.safe_label, "Quarantined item 1");
        assert_eq!(item.threat_family, "Fixture.FalsePositive");
        assert_eq!(
            item.available_actions,
            vec![
                FfiQuarantineReviewAction::Restore,
                FfiQuarantineReviewAction::RestoreAndIgnore,
            ]
        );
        for value in [
            &item.item_id,
            &item.safe_label,
            &item.threat_family,
            &item.quarantined_at,
        ] {
            assert!(!value.contains("private-false-positive.bin"));
            assert!(!value.contains(quarantine_name));
            assert!(!value.contains(home_path.to_string_lossy().as_ref()));
        }

        assert!(engine
            .consume_quarantine_review_preview(quarantine_name, FfiQuarantineReviewAction::Restore,)
            .is_err());
        engine
            .quarantine_review_previews
            .lock()
            .unwrap()
            .get_mut(&item.item_id)
            .unwrap()
            .captured_at =
            Instant::now() - EmeraldEngine::QUARANTINE_REVIEW_PREVIEW_TTL - Duration::from_secs(1);
        assert!(engine
            .consume_quarantine_review_preview(&item.item_id, FfiQuarantineReviewAction::Restore,)
            .is_err());

        let preview = crate::protection::quarantine::prepare_quarantine_review_in_home(
            &home_path,
            quarantine_name,
            1_700_000_000,
        )
        .unwrap();
        let fresh = engine
            .install_and_publicize_quarantine_reviews(vec![preview], || Ok("e".repeat(48)))
            .unwrap()
            .remove(0);
        assert!(engine
            .consume_quarantine_review_preview(&fresh.item_id, FfiQuarantineReviewAction::Delete,)
            .is_err());
        assert!(engine
            .consume_quarantine_review_preview(&fresh.item_id, FfiQuarantineReviewAction::Restore,)
            .is_ok());
        assert!(engine
            .consume_quarantine_review_preview(&fresh.item_id, FfiQuarantineReviewAction::Restore,)
            .is_err());
    }

    #[test]
    fn ffi_cloud_eviction_helper_reports_every_rejected_requested_path() {
        let home = tempfile::tempdir().unwrap();
        let scanner = crate::cloud::CloudScanner::with_runner_and_home(
            std::sync::Arc::new(crate::utils::command_runner::mock::MockRunner::new()),
            home.path().to_path_buf(),
        );
        let first = home.path().join("first-local.txt");
        let second = home.path().join("second-local.txt");
        std::fs::write(&first, b"one").unwrap();
        std::fs::write(&second, b"two").unwrap();

        let result = evict_icloud_requests(
            &scanner,
            vec![
                first.to_string_lossy().into_owned(),
                second.to_string_lossy().into_owned(),
            ],
        );

        assert_eq!(result.files_evicted, 0);
        assert_eq!(result.errors.len(), 2);
        assert!(result.errors[0].contains("first-local.txt"));
        assert!(result.errors[1].contains("second-local.txt"));
    }

    #[test]
    fn junk_ffi_route_excludes_unrelated_products_in_both_legacy_modes() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("fixture.log"), b"fixture").unwrap();
        let options = ScanOptions {
            paths: vec![temp.path().display().to_string()],
            find_large_files: true,
            large_file_threshold: 1,
            ..ScanOptions::default()
        };

        for legacy_full_scan in [false, true] {
            let result =
                EmeraldEngine::scan_junk_with_options(legacy_full_scan, options.clone()).unwrap();

            assert_eq!(result.junk_files.len(), 1);
            assert!(result.large_files.is_empty());
            assert_eq!(result.total_recoverable_space, 7);
        }
    }

    #[test]
    fn selected_system_junk_review_is_cache_log_only_opaque_and_coverage_aware() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        std::fs::create_dir_all(library.join("Caches")).unwrap();
        std::fs::create_dir_all(library.join("Logs")).unwrap();
        std::fs::create_dir_all(library.join("Application Support")).unwrap();
        std::fs::write(library.join("Logs/private-app.log"), b"log").unwrap();
        std::fs::write(
            library.join("Application Support/must-not-cross.data"),
            b"private",
        )
        .unwrap();
        let library = library.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(library.display().to_string())
            .unwrap();

        let review = engine
            .test_scan_system_junk_selected_root(&authority.authority_id)
            .unwrap();

        assert_eq!(review.coverage.terminal, FfiScanTerminal::Completed);
        assert!(review.coverage.issue_reasons.is_empty());
        assert_eq!(review.items.len(), 1);
        assert_eq!(review.items[0].candidate_id.len(), 48);
        // The loose files in Logs are one item named after the folder; file names never leave.
        assert_eq!(review.items[0].display_name, "Logs");
        assert_eq!(review.items[0].location_label, "Logs");
        assert_eq!(review.items[0].file_count, 1);
        assert!(!format!("{review:?}").contains("private-app.log"));
        assert_eq!(review.items[0].category, FfiSystemJunkCategory::UserLog);
        assert!(!review.items[0].default_selected);
        assert!(review.cleanup_available);
        let public_debug = format!("{review:?}");
        assert!(!public_debug.contains(library.to_string_lossy().as_ref()));
        assert!(!public_debug.contains("must-not-cross.data"));
    }

    #[test]
    fn selected_system_junk_missing_cache_log_roots_is_partial_not_empty_success() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        std::fs::create_dir(&library).unwrap();
        let library = library.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(library.display().to_string())
            .unwrap();

        let review = engine
            .test_scan_system_junk_selected_root(&authority.authority_id)
            .unwrap();

        assert!(review.items.is_empty());
        assert_eq!(review.coverage.terminal, FfiScanTerminal::Partial);
        assert_eq!(review.coverage.unavailable_entries, 2);
        assert!(review
            .coverage
            .issue_reasons
            .contains(&FfiScanIssueReason::InputUnavailable));
        assert!(!review.cleanup_available);
    }

    #[test]
    fn selected_system_junk_root_replacement_invalidates_review_and_cleanup_preview() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        std::fs::create_dir_all(library.join("Caches")).unwrap();
        std::fs::create_dir_all(library.join("Logs")).unwrap();
        std::fs::write(library.join("Logs/app.log"), b"log").unwrap();
        let library = library.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(library.display().to_string())
            .unwrap();
        let captured = library.parent().unwrap().join("Captured-Library");

        let review = engine
            .test_scan_system_junk_selected_root_with_publication_observer(
                &authority.authority_id,
                || {
                    std::fs::rename(&library, &captured).unwrap();
                    std::fs::create_dir(&library).unwrap();
                },
            )
            .unwrap();

        assert_eq!(review.coverage.terminal, FfiScanTerminal::Partial);
        assert!(review
            .coverage
            .issue_reasons
            .contains(&FfiScanIssueReason::IdentityChanged));
        assert!(!review.cleanup_available);
        assert!(!engine.test_system_junk_has_cleanup_preview());
    }

    /// A cache or log that changed after the walk (they change all the time) leaves its item;
    /// the rest of that item stays selectable.
    #[test]
    fn selected_system_junk_one_changed_item_is_left_out_and_the_rest_stay_actionable() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        std::fs::create_dir_all(library.join("Caches")).unwrap();
        std::fs::create_dir_all(library.join("Logs")).unwrap();
        std::fs::write(library.join("Logs/kept.log"), b"log").unwrap();
        std::fs::write(library.join("Logs/busy.log"), b"log").unwrap();
        let library = library.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(library.display().to_string())
            .unwrap();
        let busy = library.join("Logs/busy.log");

        let review = engine
            .test_scan_system_junk_selected_root_with_publication_observer(
                &authority.authority_id,
                || std::fs::write(&busy, b"log grew").unwrap(),
            )
            .unwrap();

        assert_eq!(review.items.len(), 1);
        assert_eq!(
            (review.items[0].size, review.items[0].file_count),
            (3, 1),
            "only kept.log"
        );
        assert!(review.cleanup_available);
        assert_eq!(review.coverage.terminal, FfiScanTerminal::Partial);
        assert!(review
            .coverage
            .issue_reasons
            .contains(&FfiScanIssueReason::IdentityChanged));
        assert!(engine.test_system_junk_has_cleanup_preview());
    }

    #[test]
    fn selected_system_junk_cleanup_is_bound_to_the_scanned_library_identity() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("First/Library");
        let second = temp.path().join("Second/Library");
        for library in [&first, &second] {
            std::fs::create_dir_all(library.join("Caches")).unwrap();
            std::fs::create_dir_all(library.join("Logs")).unwrap();
        }
        let candidate = first.join("Logs/app.log");
        std::fs::write(&candidate, b"log").unwrap();
        let first = first.canonicalize().unwrap();
        let second = second.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let first_authority = engine
            .register_selected_root(first.display().to_string())
            .unwrap();
        let second_authority = engine
            .register_selected_root(second.display().to_string())
            .unwrap();
        let options = FfiCleanupOptions {
            use_trash: false,
            secure_delete: false,
            force: false,
            dry_run: true,
        };

        let review = engine
            .test_scan_system_junk_selected_root(&first_authority.authority_id)
            .unwrap();
        let wrong_root = engine.test_cleanup_selected_storage_with_mutation_entitlement(
            second_authority.authority_id.clone(),
            vec![review.items[0].candidate_id.clone()],
            options.clone(),
            FfiFeature::SystemJunkClean,
        );
        assert!(wrong_root.is_err());
        assert!(candidate.exists());

        let review = engine
            .test_scan_system_junk_selected_root(&first_authority.authority_id)
            .unwrap();
        let result = engine
            .test_cleanup_selected_storage_with_mutation_entitlement(
                first_authority.authority_id,
                vec![review.items[0].candidate_id.clone()],
                options,
                FfiFeature::SystemJunkClean,
            )
            .unwrap();
        assert_eq!(result.mode, FfiDeletionMode::PermanentDelete);
        assert_eq!(result.planned_files, 1);
        assert_eq!(result.files_deleted, 0);
        assert!(result.is_dry_run);
        assert!(candidate.exists());
    }

    #[test]
    fn selected_system_junk_cleanup_deletes_the_reviewed_item_at_once() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        std::fs::create_dir_all(library.join("Caches")).unwrap();
        std::fs::create_dir_all(library.join("Logs")).unwrap();
        let candidate = library.join("Logs/regenerable.log");
        std::fs::write(&candidate, b"regenerable").unwrap();
        let library = library.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(library.display().to_string())
            .unwrap();
        let review = engine
            .test_scan_system_junk_selected_root(&authority.authority_id)
            .unwrap();
        // The Trash is never used: a Trash move here would fail the cleanup.
        crate::cleaner::install_trash_executor_hook(|_| Err("the Trash must not be used".into()));

        let result = engine
            .test_cleanup_selected_storage_with_mutation_entitlement(
                authority.authority_id,
                vec![review.items[0].candidate_id.clone()],
                FfiCleanupOptions {
                    dry_run: false,
                    ..cleanup_options(FfiDeletionMode::PermanentDelete)
                },
                FfiFeature::SystemJunkClean,
            )
            .unwrap();

        assert_eq!(result.mode, FfiDeletionMode::PermanentDelete);
        assert_eq!(result.planned_files, 1);
        assert_eq!(result.files_deleted, 1);
        assert_eq!(result.logical_bytes_removed, 11);
        assert_eq!(result.bytes_ready_to_reclaim, 0);
        assert!(result.errors.is_empty());
        assert!(!candidate.exists());
        assert!(library.join("Logs").is_dir(), "the Logs folder stays");
    }

    #[test]
    fn selected_system_junk_cleanup_moves_a_check_first_item_to_the_trash() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        std::fs::create_dir_all(library.join("Caches")).unwrap();
        std::fs::create_dir_all(library.join("Logs")).unwrap();
        let candidate = library.join("Logs/reviewed.log");
        std::fs::write(&candidate, b"reviewed").unwrap();
        let library = library.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(library.display().to_string())
            .unwrap();
        let review = engine
            .test_scan_system_junk_selected_root(&authority.authority_id)
            .unwrap();
        // A fixture Trash: unit tests never use the real one.
        let trashed = temp.path().join("trashed.log");
        let destination = trashed.clone();
        crate::cleaner::install_trash_executor_hook(move |source| {
            std::fs::rename(source, &destination).map_err(|error| error.to_string())
        });

        let result = engine
            .test_cleanup_selected_storage_with_mutation_entitlement(
                authority.authority_id,
                vec![review.items[0].candidate_id.clone()],
                FfiCleanupOptions {
                    dry_run: false,
                    ..cleanup_options(FfiDeletionMode::Trash)
                },
                FfiFeature::SystemJunkClean,
            )
            .unwrap();

        assert_eq!(result.mode, FfiDeletionMode::Trash);
        assert_eq!(result.logical_bytes_removed, 0);
        assert_eq!(result.bytes_ready_to_reclaim, 8);
        assert!(!candidate.exists());
        assert_eq!(std::fs::read(trashed).unwrap(), b"reviewed");
    }

    #[test]
    fn selected_system_junk_cleanup_rejects_same_path_replacement_before_delete() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        std::fs::create_dir_all(library.join("Caches")).unwrap();
        std::fs::create_dir_all(library.join("Logs")).unwrap();
        let candidate = library.join("Logs/reviewed.log");
        std::fs::write(&candidate, b"same-size").unwrap();
        let library = library.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(library.display().to_string())
            .unwrap();
        let review = engine
            .test_scan_system_junk_selected_root(&authority.authority_id)
            .unwrap();
        let original = library.join("Logs/original.log");
        std::fs::rename(&candidate, &original).unwrap();
        std::fs::write(&candidate, b"same-size").unwrap();

        let result = engine.test_cleanup_selected_storage_with_mutation_entitlement(
            authority.authority_id,
            vec![review.items[0].candidate_id.clone()],
            FfiCleanupOptions {
                dry_run: false,
                ..cleanup_options(FfiDeletionMode::PermanentDelete)
            },
            FfiFeature::SystemJunkClean,
        );

        assert!(matches!(result, Err(EmeraldError::PermissionDenied { .. })));
        assert_eq!(std::fs::read(candidate).unwrap(), b"same-size");
        assert_eq!(std::fs::read(original).unwrap(), b"same-size");
    }

    #[test]
    fn selected_system_junk_cleanup_rejects_library_replacement_before_delete() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        std::fs::create_dir_all(library.join("Caches")).unwrap();
        std::fs::create_dir_all(library.join("Logs")).unwrap();
        let candidate = library.join("Logs/reviewed.log");
        std::fs::write(&candidate, b"reviewed").unwrap();
        let library = library.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(library.display().to_string())
            .unwrap();
        let review = engine
            .test_scan_system_junk_selected_root(&authority.authority_id)
            .unwrap();
        let original_library = temp.path().join("Original-Library");
        std::fs::rename(&library, &original_library).unwrap();
        std::fs::create_dir_all(library.join("Caches")).unwrap();
        std::fs::create_dir_all(library.join("Logs")).unwrap();

        let result = engine.test_cleanup_selected_storage_with_mutation_entitlement(
            authority.authority_id,
            vec![review.items[0].candidate_id.clone()],
            FfiCleanupOptions {
                dry_run: false,
                ..cleanup_options(FfiDeletionMode::PermanentDelete)
            },
            FfiFeature::SystemJunkClean,
        );

        assert!(matches!(result, Err(EmeraldError::IdentityChanged { .. })));
        assert_eq!(
            std::fs::read(original_library.join("Logs/reviewed.log")).unwrap(),
            b"reviewed"
        );
    }

    #[test]
    fn selected_system_junk_delete_failure_is_partial_and_redacted() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        std::fs::create_dir_all(library.join("Caches")).unwrap();
        std::fs::create_dir_all(library.join("Logs")).unwrap();
        let first = library.join("Logs/first.log");
        let second = library.join("Logs/second.log");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();
        let library = library.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(library.display().to_string())
            .unwrap();
        let review = engine
            .test_scan_system_junk_selected_root(&authority.authority_id)
            .unwrap();
        // A folder that refuses changes: nothing can be staged for deletion.
        let logs = library.join("Logs");
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o555)).unwrap();

        let result = engine.test_cleanup_selected_storage_with_mutation_entitlement(
            authority.authority_id,
            review
                .items
                .iter()
                .map(|item| item.candidate_id.clone())
                .collect(),
            FfiCleanupOptions {
                dry_run: false,
                ..cleanup_options(FfiDeletionMode::PermanentDelete)
            },
            FfiFeature::SystemJunkClean,
        );
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o755)).unwrap();
        let result = result.unwrap();

        assert_eq!(result.mode, FfiDeletionMode::PermanentDelete);
        assert_eq!(result.planned_files, 2);
        assert_eq!(result.files_deleted, 0);
        assert_eq!(result.logical_bytes_removed, 0);
        assert_eq!(
            result.errors,
            vec!["A selected cache or log item could not be deleted"]
        );
        assert!(!format!("{result:?}").contains(library.to_string_lossy().as_ref()));
        assert_eq!(std::fs::read(&first).unwrap(), b"first");
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
    }

    #[test]
    fn junk_progress_route_reports_each_root_and_completes() {
        let roots: Vec<_> = (0..3)
            .map(|index| {
                let temp = tempfile::tempdir().unwrap();
                std::fs::write(temp.path().join(format!("fixture-{index}.log")), b"fixture")
                    .unwrap();
                temp
            })
            .collect();
        let options = ScanOptions {
            paths: roots
                .iter()
                .map(|root| root.path().display().to_string())
                .collect(),
            ..ScanOptions::default()
        };
        let token = CancellationToken::new();
        let events = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&events);

        let result =
            EmeraldEngine::scan_junk_with_observer(true, options, &token, move |progress| {
                observed.lock().unwrap().push(progress.current)
            })
            .unwrap();

        assert_eq!(result.junk_files.len(), 3);
        assert!(result.large_files.is_empty());
        assert_eq!(*events.lock().unwrap(), vec![0, 10, 36, 63, 90, 95, 100]);
    }

    #[test]
    fn junk_progress_route_returns_cancelled_error() {
        let token = CancellationToken::new();
        token.cancel();

        let error =
            EmeraldEngine::scan_junk_with_observer(false, ScanOptions::default(), &token, |_| {})
                .unwrap_err();

        assert!(matches!(
            error,
            EmeraldError::InternalError { ref msg } if msg == "Scan cancelled"
        ));
    }

    #[test]
    fn progress_system_junk_activity_records_the_real_typed_cleanup_result() {
        let temp = tempfile::tempdir().unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let result = crate::models::CleanupResult::completed(
            2,
            4096,
            Some(3072),
            crate::cleaner::DeletionMode::PermanentDelete,
            Vec::new(),
            std::time::Duration::from_millis(5),
        );

        record_system_junk_cleanup_to(&log, &result);

        let events = log.all();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, crate::activity::ActivityKind::SystemJunk);
        assert_eq!(
            events[0].mode,
            Some(crate::cleaner::DeletionMode::PermanentDelete)
        );
        assert_eq!(events[0].logical_bytes_removed, 4096);
        assert_eq!(events[0].available_capacity_delta, Some(3072));
        assert_eq!(events[0].bytes_ready_to_reclaim, 0);
    }

    #[test]
    fn selected_storage_activity_is_never_labeled_as_system_junk() {
        let temp = tempfile::tempdir().unwrap();
        let log = crate::activity::ActivityLog::with_path(temp.path().join("activity.jsonl"));
        let result = crate::models::CleanupResult::completed(
            1,
            2048,
            None,
            crate::cleaner::DeletionMode::Trash,
            Vec::new(),
            std::time::Duration::from_millis(1),
        );

        record_cleanup_for_feature_to(&log, FfiFeature::SpaceLensDelete, &result);

        let events = log.all();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, crate::activity::ActivityKind::Other);
        assert_eq!(events[0].label, "Space Lens");
        assert_ne!(events[0].label, "System Junk");
    }

    #[test]
    fn typed_progress_cleanup_pre_cancel_preserves_every_preview_target() {
        let engine = EmeraldEngine::new();
        let (_temp, paths) = install_cleanup_progress_fixture(&engine, 8);
        let token = CancellationToken::new();
        token.cancel();

        let result = engine.cleanup_with_progress(
            paths
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            live_permanent_cleanup_options(),
            FfiFeature::CleanBrokenPreferences,
            Box::new(NoopProgressCallback),
            &token,
        );

        assert!(matches!(
            result,
            Err(EmeraldError::InternalError { ref msg })
                if msg.to_lowercase().contains("cancel")
        ));
        assert!(paths.iter().all(|path| path.exists()));
    }

    #[test]
    fn typed_progress_cleanup_callback_cancellation_is_race_truthful() {
        const FILE_COUNT: usize = 200;
        let engine = EmeraldEngine::new();
        let (_temp, paths) = install_cleanup_progress_fixture(&engine, FILE_COUNT);
        let token = Arc::new(CancellationToken::new());
        let progress_log = Arc::new(Mutex::new(Vec::new()));

        let result = engine.cleanup_with_progress(
            paths
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            live_permanent_cleanup_options(),
            FfiFeature::CleanBrokenPreferences,
            Box::new(CancelOnFirstProgressCallback {
                token: Arc::clone(&token),
                progress_log: Arc::clone(&progress_log),
            }),
            &token,
        );

        match result {
            Err(EmeraldError::InternalError { msg }) if msg.to_lowercase().contains("cancel") => {
                assert!(
                    paths.iter().any(|path| path.exists()),
                    "a cancellation result must preserve at least one target"
                );
            }
            Ok(_) => assert!(
                paths.iter().all(|path| !path.exists()),
                "a completion result must mean every target completed before cancellation"
            ),
            other => panic!("unexpected callback-cancellation result: {other:?}"),
        }
        assert!(!progress_log.lock().unwrap().is_empty());
    }

    #[test]
    fn typed_progress_cleanup_cancel_race_never_panics() {
        const FILE_COUNT: usize = 60;
        let engine = EmeraldEngine::new();
        let (_temp, paths) = install_cleanup_progress_fixture(&engine, FILE_COUNT);
        let token = Arc::new(CancellationToken::new());
        let canceller_token = Arc::clone(&token);
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            canceller_token.cancel();
        });

        let result = engine.cleanup_with_progress(
            paths
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            live_permanent_cleanup_options(),
            FfiFeature::CleanBrokenPreferences,
            Box::new(NoopProgressCallback),
            &token,
        );
        canceller.join().unwrap();

        match result {
            Ok(result) => assert!(result.files_deleted <= FILE_COUNT as u64),
            Err(EmeraldError::InternalError { msg }) => {
                assert!(msg.to_lowercase().contains("cancel"));
            }
            Err(other) => panic!("unexpected cleanup result: {other:?}"),
        }
    }

    #[test]
    fn typed_progress_cleanup_runs_to_completion_without_cancellation() {
        let engine = EmeraldEngine::new();
        let (_temp, paths) = install_cleanup_progress_fixture(&engine, 5);
        let token = CancellationToken::new();

        let result = engine
            .cleanup_with_progress(
                paths
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect(),
                live_permanent_cleanup_options(),
                FfiFeature::CleanBrokenPreferences,
                Box::new(NoopProgressCallback),
                &token,
            )
            .unwrap();

        assert_eq!(result.files_deleted, paths.len() as u64);
        assert!(paths.iter().all(|path| !path.exists()));
    }

    #[test]
    fn ffi_cleanup_preview_skips_unsafe_out_of_scope_scan_results() {
        let engine = EmeraldEngine::new();
        let path = PathBuf::from("/System/Library/Caches/emerald-unsafe-fixture");
        let options = FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        };

        engine
            .install_cleanup_preview_entries(
                FfiFeature::SystemJunkClean,
                [(path.clone(), 1, false)],
            )
            .expect("unsafe scan result must not block a safe cleanup preview");

        assert!(matches!(
            engine.prepare_ffi_cleanup_plan(
                vec![path.display().to_string()],
                &options,
                FfiFeature::SystemJunkClean,
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
    }

    #[test]
    fn ffi_cleanup_preview_rejects_safe_out_of_scope_scan_results() {
        let engine = EmeraldEngine::new();

        assert!(matches!(
            engine.install_cleanup_preview_entries(
                FfiFeature::SystemJunkClean,
                [(
                    PathBuf::from("/System/Library/Caches/emerald-safe-fixture"),
                    1,
                    true
                )],
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
    }

    #[test]
    fn ffi_cleanup_preview_keeps_stable_entry_when_another_safe_entry_has_reported_size_mismatch() {
        let temp = tempfile::tempdir().unwrap();
        let stable = temp.path().join("stable.log");
        let changed = temp.path().join("changed.log");
        std::fs::write(&stable, b"stable").unwrap();
        std::fs::write(&changed, b"changed").unwrap();
        let stable = std::fs::canonicalize(stable).unwrap();
        let changed = std::fs::canonicalize(changed).unwrap();
        let engine = EmeraldEngine::new();
        let mut junk_files = vec![
            FfiFileInfo {
                path: stable.display().to_string(),
                size: 6,
                category: "User Log Files".into(),
                is_safe_to_delete: true,
            },
            FfiFileInfo {
                path: changed.display().to_string(),
                size: 1,
                category: "User Log Files".into(),
                is_safe_to_delete: true,
            },
        ];

        engine
            .install_system_junk_cleanup_preview(&mut junk_files)
            .expect("a changed safe entry must not prevent a stable preview");
        assert!(junk_files[0].is_safe_to_delete);
        assert!(!junk_files[1].is_safe_to_delete);

        let options = FfiCleanupOptions {
            use_trash: false,
            secure_delete: false,
            force: false,
            dry_run: true,
        };
        assert!(engine
            .prepare_ffi_cleanup_plan(
                vec![stable.display().to_string()],
                &options,
                FfiFeature::SystemJunkClean,
            )
            .is_ok());
        engine
            .install_system_junk_cleanup_preview(&mut junk_files)
            .unwrap();
        assert!(matches!(
            engine.prepare_ffi_cleanup_plan(
                vec![changed.display().to_string()],
                &options,
                FfiFeature::SystemJunkClean,
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
    }

    #[test]
    fn ffi_cleanup_consumes_a_scanner_preview_once_and_only_for_its_subset() {
        let temp = tempfile::tempdir().unwrap();
        let selected = temp.path().join("selected.log");
        let unselected = temp.path().join("unselected.log");
        std::fs::write(&selected, b"selected").unwrap();
        std::fs::write(&unselected, b"unselected").unwrap();
        let selected = std::fs::canonicalize(selected).unwrap();
        let unselected = std::fs::canonicalize(unselected).unwrap();

        let engine = EmeraldEngine::new();
        engine
            .install_cleanup_preview_entries(
                FfiFeature::SystemJunkClean,
                [(selected.clone(), 8, true), (unselected.clone(), 10, true)],
            )
            .unwrap();
        let options = FfiCleanupOptions {
            use_trash: false,
            secure_delete: false,
            force: false,
            dry_run: true,
        };

        let (cleaner, plan) = engine
            .prepare_ffi_cleanup_plan(
                vec![selected.display().to_string()],
                &options,
                FfiFeature::SystemJunkClean,
            )
            .unwrap();
        let result = cleaner.execute_cleanup(plan).unwrap();
        assert_eq!(result.files_deleted, 0);
        assert_eq!(result.planned_files, 1);
        assert!(result.is_dry_run);
        assert_eq!(result.bytes_freed, 8);
        assert!(selected.exists());
        assert!(unselected.exists());

        let replay = engine.prepare_ffi_cleanup_plan(
            vec![selected.display().to_string()],
            &options,
            FfiFeature::SystemJunkClean,
        );
        assert!(matches!(replay, Err(EmeraldError::PermissionDenied { .. })));
    }

    #[test]
    fn system_junk_preview_allows_both_modes_and_rejects_secure_delete() {
        let temp = tempfile::tempdir().unwrap();
        let seen = temp.path().join("seen.log");
        std::fs::write(&seen, b"seen").unwrap();
        let seen = std::fs::canonicalize(seen).unwrap();
        let engine = EmeraldEngine::new();

        for mode in [FfiDeletionMode::PermanentDelete, FfiDeletionMode::Trash] {
            engine
                .install_cleanup_preview_entries(
                    FfiFeature::SystemJunkClean,
                    [(seen.clone(), 4, true)],
                )
                .unwrap();
            assert!(engine
                .prepare_ffi_cleanup_plan(
                    vec![seen.display().to_string()],
                    &cleanup_options(mode),
                    FfiFeature::SystemJunkClean,
                )
                .is_ok());
        }

        engine
            .install_cleanup_preview_entries(FfiFeature::SystemJunkClean, [(seen.clone(), 4, true)])
            .unwrap();
        let other_mode = engine.prepare_ffi_cleanup_plan(
            vec![seen.display().to_string()],
            &cleanup_options(FfiDeletionMode::SecureDelete),
            FfiFeature::SystemJunkClean,
        );
        assert!(matches!(
            other_mode,
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(seen.exists());
    }

    #[test]
    fn permanent_preview_rejects_same_path_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("scanned.log");
        std::fs::write(&path, b"same-size").unwrap();
        let path = std::fs::canonicalize(path).unwrap();
        let engine = EmeraldEngine::new();
        engine
            .install_cleanup_preview_entries(
                FfiFeature::CleanBrokenPreferences,
                [(path.clone(), 9, true)],
            )
            .unwrap();

        let old = temp.path().join("scanned.old");
        std::fs::rename(&path, old).unwrap();
        std::fs::write(&path, b"same-size").unwrap();
        let mut options = cleanup_options(FfiDeletionMode::PermanentDelete);
        options.dry_run = false;
        let (cleaner, plan) = engine
            .prepare_ffi_cleanup_plan(
                vec![path.display().to_string()],
                &options,
                FfiFeature::CleanBrokenPreferences,
            )
            .unwrap();
        let error = cleaner
            .execute_cleanup(plan)
            .expect_err("replacement must invalidate scanner capability");

        assert!(matches!(
            error,
            crate::cleaner::CleanError::IdentityMismatch { .. }
        ));
        assert!(path.exists());
    }

    #[test]
    fn downloads_preview_allows_only_recoverable_trash() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("download.dmg");
        std::fs::write(&path, b"download").unwrap();
        let path = std::fs::canonicalize(path).unwrap();
        let engine = EmeraldEngine::new();

        engine
            .install_cleanup_preview_entries(FfiFeature::DownloadsClean, [(path.clone(), 8, true)])
            .unwrap();
        assert!(engine
            .prepare_ffi_cleanup_plan(
                vec![path.display().to_string()],
                &cleanup_options(FfiDeletionMode::Trash),
                FfiFeature::DownloadsClean,
            )
            .is_ok());

        for mode in [
            FfiDeletionMode::PermanentDelete,
            FfiDeletionMode::SecureDelete,
        ] {
            engine
                .install_cleanup_preview_entries(
                    FfiFeature::DownloadsClean,
                    [(path.clone(), 8, true)],
                )
                .unwrap();
            assert!(matches!(
                engine.prepare_ffi_cleanup_plan(
                    vec![path.display().to_string()],
                    &cleanup_options(mode),
                    FfiFeature::DownloadsClean,
                ),
                Err(EmeraldError::PermissionDenied { .. })
            ));
        }
    }

    #[test]
    fn duplicate_raw_path_cleanup_fails_closed() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("duplicate.bin");
        std::fs::write(&path, b"duplicate").unwrap();
        let path = std::fs::canonicalize(path).unwrap();
        let engine = EmeraldEngine::new();

        assert!(matches!(
            engine.prepare_ffi_cleanup_plan(
                Vec::new(),
                &cleanup_options(FfiDeletionMode::Trash),
                FfiFeature::DuplicatesClean,
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));

        assert!(matches!(
            engine.prepare_ffi_cleanup_plan(
                vec![path.display().to_string()],
                &cleanup_options(FfiDeletionMode::Trash),
                FfiFeature::DuplicatesClean,
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
    }

    #[test]
    fn duplicate_scan_rejects_selecting_every_copy_including_keeper() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        std::fs::write(root.join("keeper.bin"), b"same duplicate bytes").unwrap();
        std::fs::write(root.join("copy.bin"), b"same duplicate bytes").unwrap();
        let engine = EmeraldEngine::new();
        let scan = engine
            .find_duplicates_in_roots_controlled(
                vec![("Documents".into(), root.clone())],
                1,
                &CancellationToken::new(),
            )
            .unwrap();
        let group = scan.groups.first().unwrap();

        let result = engine.prepare_duplicate_cleanup_plan(
            group
                .candidates
                .iter()
                .map(|candidate| candidate.candidate_id.clone())
                .collect(),
            &cleanup_options(FfiDeletionMode::Trash),
        );

        assert!(matches!(result, Err(EmeraldError::PermissionDenied { .. })));
        assert!(root.join("keeper.bin").exists());
        assert!(root.join("copy.bin").exists());
    }

    #[test]
    fn duplicate_scan_reads_only_the_registered_selected_root() {
        let selected = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let selected_root = selected.path().join("Selected Folder");
        let outside_root = outside.path().join("Outside Folder");
        std::fs::create_dir(&selected_root).unwrap();
        std::fs::create_dir(&outside_root).unwrap();
        let selected_root = selected_root.canonicalize().unwrap();
        let outside_root = outside_root.canonicalize().unwrap();
        std::fs::write(selected_root.join("selected-a.bin"), b"selected duplicate").unwrap();
        std::fs::write(selected_root.join("selected-b.bin"), b"selected duplicate").unwrap();
        std::fs::write(outside_root.join("outside-a.bin"), b"outside duplicate").unwrap();
        std::fs::write(outside_root.join("outside-b.bin"), b"outside duplicate").unwrap();

        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();
        let result = engine
            .find_duplicates_selected_root(authority.authority_id, 1, &CancellationToken::new())
            .unwrap();

        assert_eq!(result.total_groups, 1);
        let names = result.groups[0]
            .candidates
            .iter()
            .map(|candidate| candidate.display_name.as_str())
            .collect::<HashSet<_>>();
        assert_eq!(names, HashSet::from(["selected-a.bin", "selected-b.bin"]));
        assert!(result.groups[0]
            .candidates
            .iter()
            .all(|candidate| candidate.location_label == authority.safe_label));
    }

    #[test]
    fn duplicate_cleanup_rejects_a_different_selected_root() {
        let fixture = tempfile::tempdir().unwrap();
        let selected_root = fixture.path().join("Selected Folder");
        let other_root = fixture.path().join("Other Folder");
        std::fs::create_dir(&selected_root).unwrap();
        std::fs::create_dir(&other_root).unwrap();
        let selected_root = selected_root.canonicalize().unwrap();
        let other_root = other_root.canonicalize().unwrap();
        std::fs::write(selected_root.join("keeper.bin"), b"same selected bytes").unwrap();
        std::fs::write(selected_root.join("copy.bin"), b"same selected bytes").unwrap();

        let engine = EmeraldEngine::new();
        let scan_authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();
        let result = engine
            .find_duplicates_selected_root(
                scan_authority.authority_id,
                1,
                &CancellationToken::new(),
            )
            .unwrap();
        let removable_id = result.groups[0]
            .candidates
            .iter()
            .find(|candidate| !candidate.is_keeper)
            .unwrap()
            .candidate_id
            .clone();
        let other_authority = engine
            .register_selected_root(other_root.display().to_string())
            .unwrap();
        let other_lease = engine
            .resolve_selected_root(&other_authority.authority_id)
            .unwrap();

        let rejected = engine.prepare_duplicate_cleanup_plan_for_root(
            vec![removable_id],
            &cleanup_options(FfiDeletionMode::Trash),
            other_lease.identity(),
        );

        assert!(matches!(
            rejected,
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(selected_root.join("keeper.bin").exists());
        assert!(selected_root.join("copy.bin").exists());
    }

    #[test]
    fn duplicate_cleanup_accepts_a_fresh_authority_for_the_same_selected_root() {
        let fixture = tempfile::tempdir().unwrap();
        let selected_root = fixture.path().join("Selected Folder");
        std::fs::create_dir(&selected_root).unwrap();
        let selected_root = selected_root.canonicalize().unwrap();
        std::fs::write(selected_root.join("keeper.bin"), b"same selected bytes").unwrap();
        std::fs::write(selected_root.join("copy.bin"), b"same selected bytes").unwrap();

        let engine = EmeraldEngine::new();
        let scan_authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();
        let scan = engine
            .find_duplicates_selected_root(
                scan_authority.authority_id.clone(),
                1,
                &CancellationToken::new(),
            )
            .unwrap();
        assert!(engine.revoke_selected_root(scan_authority.authority_id));
        let cleanup_authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();
        let candidate_id = scan.groups[0]
            .candidates
            .iter()
            .find(|candidate| !candidate.is_keeper)
            .unwrap()
            .candidate_id
            .clone();
        let mut options = cleanup_options(FfiDeletionMode::Trash);
        options.dry_run = true;

        let result = {
            engine.cleanup_duplicates_selected_root(
                cleanup_authority.authority_id,
                vec![candidate_id],
                options,
            )
        }
        .unwrap();

        assert_eq!(result.planned_files, 1);
        assert_eq!(result.files_deleted, 0);
        assert!(result.is_dry_run);
        assert!(selected_root.join("keeper.bin").exists());
        assert!(selected_root.join("copy.bin").exists());
    }

    fn scan_selected_duplicates(root: &Path) -> (EmeraldEngine, String, FfiDuplicateScanResult) {
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let scan = engine
            .find_duplicates_selected_root(
                authority.authority_id.clone(),
                1,
                &CancellationToken::new(),
            )
            .unwrap();
        (engine, authority.authority_id, scan)
    }

    fn dry_run_duplicate_cleanup(
        engine: &EmeraldEngine,
        authority_id: &str,
        candidate_ids: Vec<String>,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        {
            engine.cleanup_duplicates_selected_root(
                authority_id.to_owned(),
                candidate_ids,
                cleanup_options(FfiDeletionMode::Trash),
            )
        }
    }

    fn candidate_named(group: &FfiDuplicateGroup, name: &str) -> String {
        group
            .candidates
            .iter()
            .find(|candidate| candidate.display_name == name)
            .unwrap()
            .candidate_id
            .clone()
    }

    /// Kontakt-style presets per version and a CoreSimulator-style runtime font: duplicates an
    /// app manages are shown, flagged, never removable, and refused by the central cleanup;
    /// copies in the user's own folders behave as before, the keeper still protected.
    #[test]
    fn duplicates_under_library_folders_are_shown_but_never_removable() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let instruments = root.join("Library/Application Support/Native Instruments");
        for version in ["Kontakt", "Kontakt 7", "Kontakt 8"] {
            std::fs::create_dir_all(instruments.join(version)).unwrap();
            std::fs::write(
                instruments.join(version).join("K4IR.nkx"),
                b"same impulse response",
            )
            .unwrap();
        }
        let runtime = root.join("Library/Developer/CoreSimulator/Volumes/iOS_22A/Library/Fonts");
        std::fs::create_dir_all(&runtime).unwrap();
        std::fs::write(
            runtime.join("AppleColorEmoji-160px.ttc"),
            b"same emoji font bytes",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("Documents")).unwrap();
        std::fs::write(
            root.join("Documents/AppleColorEmoji-160px.ttc"),
            b"same emoji font bytes",
        )
        .unwrap();
        std::fs::write(root.join("Documents/report.pdf"), b"same report bytes").unwrap();
        std::fs::write(root.join("Documents/report copy.pdf"), b"same report bytes").unwrap();

        let (engine, authority, scan) = scan_selected_duplicates(&root);
        let candidates: Vec<&FfiDuplicateCandidate> = scan
            .groups
            .iter()
            .flat_map(|group| &group.candidates)
            .collect();
        assert_eq!(candidates.len(), 7);
        for candidate in &candidates {
            let in_library = candidate.relative_location.starts_with("Library");
            assert_eq!(
                candidate.app_managed, in_library,
                "{}",
                candidate.relative_location
            );
            if in_library {
                assert!(
                    candidate.protected,
                    "never offered: {}",
                    candidate.relative_location
                );
            }
        }
        let managed: Vec<String> = candidates
            .iter()
            .filter(|candidate| candidate.app_managed && !candidate.is_keeper)
            .map(|candidate| candidate.candidate_id.clone())
            .collect();
        assert!(managed.len() >= 3);
        for id in &managed {
            assert!(dry_run_duplicate_cleanup(&engine, &authority, vec![id.clone()]).is_err());
        }

        // The user's own copies: unchanged, the keeper protected, the extra copy offered.
        let (engine, authority, scan) = scan_selected_duplicates(&root);
        let report = scan
            .groups
            .iter()
            .find(|group| {
                group
                    .candidates
                    .iter()
                    .any(|c| c.display_name == "report.pdf")
            })
            .unwrap();
        assert!(report
            .candidates
            .iter()
            .all(|c| !c.app_managed && !c.protected));
        assert_eq!(
            report.keeper_candidate_id,
            candidate_named(report, "report.pdf")
        );
        let copy = candidate_named(report, "report copy.pdf");
        assert_eq!(
            dry_run_duplicate_cleanup(&engine, &authority, vec![copy])
                .unwrap()
                .planned_files,
            1
        );
        let (engine, authority, scan) = scan_selected_duplicates(&root);
        let keeper = scan
            .groups
            .iter()
            .find(|group| {
                group
                    .candidates
                    .iter()
                    .any(|c| c.display_name == "report.pdf")
            })
            .unwrap()
            .keeper_candidate_id
            .clone();
        assert!(dry_run_duplicate_cleanup(&engine, &authority, vec![keeper]).is_err());
        assert!(root.join("Documents/report.pdf").exists());
        assert!(instruments.join("Kontakt 7/K4IR.nkx").exists());
    }

    /// The central check itself: any path under a Library folder, never a user's own folder.
    #[test]
    fn app_managed_area_is_any_library_folder() {
        for path in [
            "/Users/someone/Library/Application Support/Native Instruments/Kontakt 7/K4IR.nkx",
            "/Library/Developer/CoreSimulator/Volumes/iOS_22A/Library/Fonts/AppleColorEmoji-160px.ttc",
            "/Users/someone/Library/Containers/com.example/Data/file.bin",
            "/Users/someone/Library/Group Containers/group.example/file.bin",
        ] {
            assert!(EmeraldEngine::in_app_managed_area(Path::new(path)), "{path}");
        }
        for path in [
            "/Users/someone/Documents/report.pdf",
            "/Users/someone/Pictures/Library.jpg",
        ] {
            assert!(
                !EmeraldEngine::in_app_managed_area(Path::new(path)),
                "{path}"
            );
        }
    }

    #[test]
    fn duplicate_keeper_choice_moves_protection_to_the_chosen_copy() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        std::fs::write(root.join("report.pdf"), b"same report bytes").unwrap();
        std::fs::write(root.join("report copy.pdf"), b"same report bytes").unwrap();

        let (engine, authority, scan) = scan_selected_duplicates(&root);
        let original = candidate_named(&scan.groups[0], "report.pdf");
        let copy = candidate_named(&scan.groups[0], "report copy.pdf");
        assert_eq!(
            scan.groups[0].keeper_candidate_id, original,
            "Purge suggestion keeps the canonical name"
        );

        let group = engine
            .choose_duplicate_keeper_selected_root(authority.clone(), copy.clone())
            .unwrap();
        assert_eq!(group.keeper_candidate_id, copy);
        assert_eq!(
            group
                .candidates
                .iter()
                .filter(|c| c.is_keeper)
                .map(|c| c.candidate_id.clone())
                .collect::<Vec<_>>(),
            vec![copy.clone()]
        );
        let result = dry_run_duplicate_cleanup(&engine, &authority, vec![original]).unwrap();
        assert_eq!(result.planned_files, 1);

        let (engine, authority, scan) = scan_selected_duplicates(&root);
        let copy = candidate_named(&scan.groups[0], "report copy.pdf");
        engine
            .choose_duplicate_keeper_selected_root(authority.clone(), copy.clone())
            .unwrap();
        assert!(dry_run_duplicate_cleanup(&engine, &authority, vec![copy]).is_err());
        assert!(root.join("report.pdf").exists() && root.join("report copy.pdf").exists());
    }

    #[test]
    fn duplicate_keeper_choice_rejects_unknown_ids_and_a_copy_changed_since_scan() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        std::fs::write(root.join("a.bin"), b"same bytes here").unwrap();
        std::fs::write(root.join("b.bin"), b"same bytes here").unwrap();

        let (engine, authority, scan) = scan_selected_duplicates(&root);
        assert!(engine
            .choose_duplicate_keeper_selected_root(authority.clone(), "not-issued".into())
            .is_err());
        std::fs::write(root.join("b.bin"), b"changed after the scan").unwrap();
        let changed = candidate_named(&scan.groups[0], "b.bin");
        assert!(engine
            .choose_duplicate_keeper_selected_root(authority, changed)
            .is_err());
    }

    #[test]
    fn duplicate_cleanup_refuses_when_the_keeper_changed_since_scan() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        std::fs::write(root.join("a.bin"), b"only copy left?").unwrap();
        std::fs::write(root.join("b.bin"), b"only copy left?").unwrap();

        let (engine, authority, scan) = scan_selected_duplicates(&root);
        let group = &scan.groups[0];
        let keeper_name = group
            .candidates
            .iter()
            .find(|c| c.is_keeper)
            .unwrap()
            .display_name
            .clone();
        let other = group
            .candidates
            .iter()
            .find(|c| !c.is_keeper)
            .unwrap()
            .candidate_id
            .clone();
        std::fs::write(root.join(keeper_name), b"the keeper was edited").unwrap();

        assert!(dry_run_duplicate_cleanup(&engine, &authority, vec![other]).is_err());
    }

    #[test]
    fn duplicate_candidates_show_their_folder_inside_the_selected_folder() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("Photos/2024")).unwrap();
        std::fs::write(root.join("clip.mov"), b"same clip bytes").unwrap();
        std::fs::write(root.join("Photos/2024/clip.mov"), b"same clip bytes").unwrap();

        let (_engine, _authority, scan) = scan_selected_duplicates(&root);
        let mut locations: Vec<_> = scan.groups[0]
            .candidates
            .iter()
            .map(|c| c.relative_location.clone())
            .collect();
        locations.sort();
        assert_eq!(locations, vec!["".to_owned(), "Photos/2024".to_owned()]);
    }

    #[test]
    fn duplicate_cleanup_rejects_selected_root_replaced_after_scan() {
        let fixture = tempfile::tempdir().unwrap();
        let selected_root = fixture.path().join("Selected Folder");
        let scanned_root = fixture.path().join("Scanned Folder");
        std::fs::create_dir(&selected_root).unwrap();
        let selected_root = selected_root.canonicalize().unwrap();
        std::fs::write(selected_root.join("keeper.bin"), b"same selected bytes").unwrap();
        std::fs::write(selected_root.join("copy.bin"), b"same selected bytes").unwrap();

        let engine = EmeraldEngine::new();
        let scan_authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();
        let scan = engine
            .find_duplicates_selected_root(
                scan_authority.authority_id.clone(),
                1,
                &CancellationToken::new(),
            )
            .unwrap();
        assert!(engine.revoke_selected_root(scan_authority.authority_id));
        let candidate_id = scan.groups[0]
            .candidates
            .iter()
            .find(|candidate| !candidate.is_keeper)
            .unwrap()
            .candidate_id
            .clone();

        std::fs::rename(&selected_root, &scanned_root).unwrap();
        std::fs::create_dir(&selected_root).unwrap();
        std::fs::write(selected_root.join("replacement.bin"), b"replacement object").unwrap();
        let replacement_authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();
        let mut options = cleanup_options(FfiDeletionMode::Trash);
        options.dry_run = true;

        let rejected = {
            engine.cleanup_duplicates_selected_root(
                replacement_authority.authority_id,
                vec![candidate_id],
                options,
            )
        };

        assert!(matches!(
            rejected,
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(scanned_root.join("keeper.bin").exists());
        assert!(scanned_root.join("copy.bin").exists());
        assert!(selected_root.join("replacement.bin").exists());
    }

    #[test]
    fn duplicate_public_result_uses_opaque_ids_and_redacted_labels() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        std::fs::write(root.join("a.bin"), b"same bytes").unwrap();
        std::fs::write(root.join("copy.bin"), b"same bytes").unwrap();
        let engine = EmeraldEngine::new();

        let scan = engine
            .find_duplicates_in_roots_controlled(
                vec![("Documents".into(), root.clone())],
                1,
                &CancellationToken::new(),
            )
            .unwrap();
        let group = scan.groups.first().unwrap();

        assert_eq!(group.candidates.len(), 2);
        assert_eq!(
            group
                .candidates
                .iter()
                .filter(|item| item.is_keeper)
                .count(),
            1
        );
        for candidate in &group.candidates {
            assert!(!candidate.candidate_id.contains('/'));
            assert!(!candidate
                .candidate_id
                .contains(root.to_string_lossy().as_ref()));
            assert!(!candidate
                .display_name
                .contains(root.to_string_lossy().as_ref()));
            assert_eq!(candidate.location_label, "Documents");
        }
        let selected = group
            .candidates
            .iter()
            .find(|candidate| !candidate.is_keeper)
            .unwrap()
            .candidate_id
            .clone();
        let (cleaner, plan) = engine
            .prepare_duplicate_cleanup_plan(
                vec![selected],
                &cleanup_options(FfiDeletionMode::Trash),
            )
            .unwrap();
        let preview = cleaner.preview_plan(&plan);
        assert_eq!(preview.planned_files, 1);
        assert_eq!(preview.files_deleted, 0);
    }

    /// One changed file costs its own group, not the scan: the other group keeps its rows
    /// and cleanup authority, and a folder the walk could not open is counted too.
    #[test]
    #[cfg(unix)]
    fn duplicate_scan_drops_a_changed_group_and_counts_unreadable_folders() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        std::fs::write(root.join("a.bin"), b"group-one").unwrap();
        std::fs::write(root.join("a-copy.bin"), b"group-one").unwrap();
        std::fs::write(root.join("b.bin"), b"group-two-longer").unwrap();
        std::fs::write(root.join("b-copy.bin"), b"group-two-longer").unwrap();
        let locked = root.join("Locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let engine = EmeraldEngine::new();

        let result = engine.find_duplicates_in_roots_controlled_with_post_scan_hook(
            vec![("Documents".into(), root.clone())],
            1,
            &CancellationToken::new(),
            || std::fs::write(root.join("b-copy.bin"), b"group-two-CHANGE").unwrap(),
        );
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        let result = result.expect("one changed file must not fail the whole scan");
        assert_eq!(result.total_groups, 1);
        assert!(result.groups[0]
            .candidates
            .iter()
            .all(|candidate| candidate.display_name.starts_with('a')));
        // The two files of the dropped group and the folder that could not be opened.
        assert_eq!(result.not_checked_count, 3);
        let removable = result.groups[0]
            .candidates
            .iter()
            .find(|candidate| !candidate.is_keeper)
            .unwrap()
            .candidate_id
            .clone();
        engine
            .prepare_duplicate_cleanup_plan(
                vec![removable],
                &cleanup_options(FfiDeletionMode::Trash),
            )
            .expect("the group that did not change keeps its cleanup authority");
    }

    #[test]
    fn duplicate_preview_rejects_replacement_after_hash_without_leaking_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let keeper = root.join("a.bin");
        let replace = root.join("longer-copy.bin");
        std::fs::write(&keeper, b"same-size").unwrap();
        std::fs::write(&replace, b"same-size").unwrap();
        let engine = EmeraldEngine::new();

        let result = engine
            .find_duplicates_in_roots_controlled_with_post_scan_hook(
                vec![("Documents".into(), root.clone())],
                1,
                &CancellationToken::new(),
                || {
                    let backup = root.join("old-copy.bin");
                    std::fs::rename(&replace, backup).unwrap();
                    std::fs::write(&replace, b"same-size").unwrap();
                },
            )
            .expect("a changed file leaves its group out; it does not fail the scan");

        // The replaced file never gets authority: its group is not shown and is counted.
        assert_eq!(result.total_groups, 0);
        assert_eq!(result.not_checked_count, 2);
        assert!(!format!("{result:?}").contains("longer-copy.bin"));
    }

    #[test]
    fn duplicate_preview_rejects_same_inode_rewrite_with_restored_mtime() {
        use std::io::Write;

        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let keeper = root.join("a.bin");
        let rewrite = root.join("longer-copy.bin");
        std::fs::write(&keeper, b"same-size").unwrap();
        std::fs::write(&rewrite, b"same-size").unwrap();
        let before = std::fs::metadata(&rewrite).unwrap();
        let original_times = std::fs::FileTimes::new()
            .set_accessed(before.accessed().unwrap())
            .set_modified(before.modified().unwrap());
        let engine = EmeraldEngine::new();

        let result = engine
            .find_duplicates_in_roots_controlled_with_post_scan_hook(
                vec![("Documents".into(), root.clone())],
                1,
                &CancellationToken::new(),
                || {
                    let mut file = std::fs::OpenOptions::new()
                        .write(true)
                        .truncate(true)
                        .open(&rewrite)
                        .unwrap();
                    file.write_all(b"different").unwrap();
                    file.sync_all().unwrap();
                    file.set_times(original_times).unwrap();
                },
            )
            .expect("a changed file leaves its group out; it does not fail the scan");

        // The replaced file never gets authority: its group is not shown and is counted.
        assert_eq!(result.total_groups, 0);
        assert_eq!(result.not_checked_count, 2);
        assert!(!format!("{result:?}").contains("longer-copy.bin"));
    }

    #[test]
    fn duplicate_cleanup_revalidates_scanned_identity_before_trash_staging() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        std::fs::write(root.join("keeper.bin"), b"same-size").unwrap();
        std::fs::write(root.join("copy.bin"), b"same-size").unwrap();
        let engine = EmeraldEngine::new();
        let scan = engine
            .find_duplicates_in_roots_controlled(
                vec![("Documents".into(), root.clone())],
                1,
                &CancellationToken::new(),
            )
            .unwrap();
        let group = scan.groups.first().unwrap();
        let selected = group
            .candidates
            .iter()
            .find(|candidate| !candidate.is_keeper)
            .unwrap()
            .clone();
        let selected_path = root.join(&selected.display_name);
        let replacement_backup = root.join("replaced-object.bin");
        std::fs::rename(&selected_path, &replacement_backup).unwrap();
        std::fs::write(&selected_path, b"same-size").unwrap();
        let mut options = cleanup_options(FfiDeletionMode::Trash);
        options.dry_run = false;
        let (cleaner, plan) = engine
            .prepare_duplicate_cleanup_plan(vec![selected.candidate_id], &options)
            .unwrap();
        let error = cleaner
            .execute_cleanup(plan)
            .expect_err("a same-size replacement must invalidate duplicate approval");

        assert!(matches!(error, CleanError::IdentityMismatch { .. }));
        assert!(selected_path.exists());
        assert!(root.join("keeper.bin").exists());
    }

    #[test]
    fn duplicate_cleanup_revalidates_digest_before_trash_staging() {
        use std::io::Write;

        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        std::fs::write(root.join("keeper.bin"), b"same-size").unwrap();
        std::fs::write(root.join("copy.bin"), b"same-size").unwrap();
        let engine = EmeraldEngine::new();
        let scan = engine
            .find_duplicates_in_roots_controlled(
                vec![("Documents".into(), root.clone())],
                1,
                &CancellationToken::new(),
            )
            .unwrap();
        let selected = scan.groups[0]
            .candidates
            .iter()
            .find(|candidate| !candidate.is_keeper)
            .unwrap()
            .clone();
        let selected_path = root.join(&selected.display_name);
        let before = std::fs::metadata(&selected_path).unwrap();
        let original_times = std::fs::FileTimes::new()
            .set_accessed(before.accessed().unwrap())
            .set_modified(before.modified().unwrap());
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&selected_path)
            .unwrap();
        file.write_all(b"different").unwrap();
        file.sync_all().unwrap();
        file.set_times(original_times).unwrap();

        let mut options = cleanup_options(FfiDeletionMode::Trash);
        options.dry_run = false;
        let (cleaner, plan) = engine
            .prepare_duplicate_cleanup_plan(vec![selected.candidate_id], &options)
            .unwrap();
        let error = cleaner
            .execute_cleanup(plan)
            .expect_err("changed content must invalidate duplicate approval before staging");

        assert!(matches!(error, CleanError::IdentityMismatch { .. }));
        assert!(selected_path.exists());
        assert!(root.join("keeper.bin").exists());
    }

    #[test]
    fn configured_external_screenshot_root_installs_a_narrow_cleanup_preview() {
        use crate::utils::command_runner::mock::MockRunner;

        let external = tempfile::Builder::new()
            .prefix("emerald-screenshots-")
            .tempdir_in("/tmp")
            .unwrap();
        let screenshot = external
            .path()
            .join("Screenshot 2026-08-22 at 10.30.00.png");
        let unrelated = external.path().join("notes.txt");
        std::fs::write(&screenshot, b"capture").unwrap();
        std::fs::write(&unrelated, b"notes").unwrap();
        let mock = MockRunner::new();
        let configured = format!("{}\n", external.path().display()).into_bytes();
        mock.expect(|program, _| program == "defaults")
            .times(1)
            .returns_ok(configured);
        let scanner = crate::scanner::ScreenshotsScanner::with_runner(
            external.path().join("unused-home"),
            Arc::new(mock),
        );
        let engine = EmeraldEngine::new();

        let result = engine.scan_screenshots_with_scanner(scanner).unwrap();
        assert_eq!(result.items.len(), 1);
        let options = FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: true,
        };
        let (cleaner, plan) = engine
            .prepare_ffi_cleanup_plan(
                vec![screenshot.display().to_string()],
                &options,
                FfiFeature::ScreenshotsClean,
            )
            .unwrap();
        let preview = cleaner.execute_cleanup(plan).unwrap();
        assert_eq!(preview.mode, crate::cleaner::DeletionMode::Trash);
        assert_eq!(preview.planned_files, 1);
        assert_eq!(preview.files_deleted, 0);
        assert!(screenshot.exists());

        let mock = MockRunner::new();
        let configured = format!("{}\n", external.path().display()).into_bytes();
        mock.expect(|program, _| program == "defaults")
            .times(1)
            .returns_ok(configured);
        let scanner = crate::scanner::ScreenshotsScanner::with_runner(
            external.path().join("unused-home"),
            Arc::new(mock),
        );
        engine.scan_screenshots_with_scanner(scanner).unwrap();
        assert!(matches!(
            engine.prepare_ffi_cleanup_plan(
                vec![unrelated.display().to_string()],
                &options,
                FfiFeature::ScreenshotsClean,
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(unrelated.exists());
    }

    #[test]
    fn shredder_allows_secure_and_permanent_only() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("secret.bin");
        std::fs::write(&path, b"secret").unwrap();
        let path = std::fs::canonicalize(path).unwrap();
        let engine = EmeraldEngine::new();

        for mode in [
            FfiDeletionMode::SecureDelete,
            FfiDeletionMode::PermanentDelete,
        ] {
            engine
                .install_cleanup_preview_entries(FfiFeature::ShredFiles, [(path.clone(), 6, true)])
                .unwrap();
            assert!(engine
                .prepare_ffi_cleanup_plan(
                    vec![path.display().to_string()],
                    &cleanup_options(mode),
                    FfiFeature::ShredFiles,
                )
                .is_ok());
        }

        engine
            .install_cleanup_preview_entries(FfiFeature::ShredFiles, [(path.clone(), 6, true)])
            .unwrap();
        assert!(matches!(
            engine.prepare_ffi_cleanup_plan(
                vec![path.display().to_string()],
                &cleanup_options(FfiDeletionMode::Trash),
                FfiFeature::ShredFiles,
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
    }

    #[test]
    fn conflicting_legacy_cleanup_options_are_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("conflict.bin");
        std::fs::write(&path, b"conflict").unwrap();
        let path = std::fs::canonicalize(path).unwrap();
        let engine = EmeraldEngine::new();
        engine
            .install_cleanup_preview_entries(FfiFeature::DownloadsClean, [(path.clone(), 8, true)])
            .unwrap();
        let options = FfiCleanupOptions {
            use_trash: true,
            secure_delete: true,
            force: false,
            dry_run: true,
        };

        assert!(matches!(
            engine.prepare_ffi_cleanup_plan(
                vec![path.display().to_string()],
                &options,
                FfiFeature::DownloadsClean,
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
    }

    #[test]
    fn preview_capability_cannot_change_operation_or_replay() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("trash-only.bin");
        std::fs::write(&path, b"trash").unwrap();
        let path = std::fs::canonicalize(path).unwrap();
        let preview = Cleaner::new()
            .capture_cleanup_preview(
                &[EmeraldEngine::preview_file(path.clone(), 5, true)],
                &[crate::cleaner::MutationOperation::Trash],
                crate::cleaner::MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let engine = EmeraldEngine::new();
        engine.cleanup_previews.lock().unwrap().insert(
            FfiFeature::DownloadsClean,
            StoredCleanupPreview {
                captured_at: Instant::now(),
                preview,
            },
        );

        assert!(matches!(
            engine.prepare_ffi_cleanup_plan(
                vec![path.display().to_string()],
                &cleanup_options(FfiDeletionMode::PermanentDelete),
                FfiFeature::DownloadsClean,
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(matches!(
            engine.prepare_ffi_cleanup_plan(
                vec![path.display().to_string()],
                &cleanup_options(FfiDeletionMode::Trash),
                FfiFeature::DownloadsClean,
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
    }

    #[test]
    fn app_lifecycle_token_is_opaque_one_shot_and_revocable() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("Applications");
        let home = temp.path().join("home");
        let app_path = apps.join("Token.app");
        std::fs::create_dir_all(&app_path).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let app = crate::uninstaller::InstalledApp {
            name: "Token".into(),
            bundle_id: "com.example.token".into(),
            path: app_path,
            version: None,
            size: 0,
            is_app_store: false,
        };
        let capability = crate::uninstaller::Uninstaller::with_paths(apps, home)
            .capture_uninstall_preview(&app)
            .unwrap();
        let engine = EmeraldEngine::new();

        let token = engine
            .store_app_lifecycle_preview(AppLifecyclePreview::Uninstall {
                inventory_id: "inventory-token".into(),
                capability,
            })
            .unwrap();

        assert_ne!(token, app.bundle_id);
        assert!(token.len() >= 32);
        assert!(matches!(
            engine.consume_app_lifecycle_preview(&token).unwrap(),
            AppLifecyclePreview::Uninstall { .. }
        ));
        assert!(
            engine.consume_app_lifecycle_preview(&token).is_err(),
            "replay"
        );

        let capability = crate::uninstaller::Uninstaller::with_paths(
            temp.path().join("Applications"),
            temp.path().join("home"),
        )
        .capture_uninstall_preview(&app)
        .unwrap();
        let revoked = engine
            .store_app_lifecycle_preview(AppLifecyclePreview::Uninstall {
                inventory_id: "inventory-revoked".into(),
                capability,
            })
            .unwrap();
        assert!(engine.revoke_app_lifecycle_preview(revoked.clone()));
        assert!(engine.consume_app_lifecycle_preview(&revoked).is_err());
    }

    #[test]
    fn app_lifecycle_token_expiry_is_consuming_and_fail_closed() {
        let engine = EmeraldEngine::new();
        let token = "expired-preview".to_string();
        engine.app_lifecycle_previews.lock().unwrap().insert(
            token.clone(),
            StoredAppLifecyclePreview {
                captured_at: Instant::now()
                    - EmeraldEngine::APP_LIFECYCLE_PREVIEW_TTL
                    - Duration::from_secs(1),
                preview: AppLifecyclePreview::TestOnly,
            },
        );

        assert!(engine.consume_app_lifecycle_preview(&token).is_err());
        assert!(!engine.revoke_app_lifecycle_preview(token));
    }

    #[test]
    fn app_lifecycle_token_store_sweeps_expired_and_bounds_map() {
        let engine = EmeraldEngine::new();
        {
            let mut previews = engine.app_lifecycle_previews.lock().unwrap();
            previews.insert(
                "expired".into(),
                StoredAppLifecyclePreview {
                    captured_at: Instant::now()
                        - EmeraldEngine::APP_LIFECYCLE_PREVIEW_TTL
                        - Duration::from_secs(1),
                    preview: AppLifecyclePreview::TestOnly,
                },
            );
            for index in 0..EmeraldEngine::MAX_APP_LIFECYCLE_PREVIEWS {
                previews.insert(
                    format!("active-{index}"),
                    StoredAppLifecyclePreview {
                        captured_at: Instant::now() + Duration::from_millis(index as u64),
                        preview: AppLifecyclePreview::TestOnly,
                    },
                );
            }
        }

        let newest = engine
            .store_app_lifecycle_preview(AppLifecyclePreview::TestOnly)
            .unwrap();
        let previews = engine.app_lifecycle_previews.lock().unwrap();
        assert_eq!(previews.len(), EmeraldEngine::MAX_APP_LIFECYCLE_PREVIEWS);
        assert!(!previews.contains_key("expired"));
        assert!(!previews.contains_key("active-0"));
        assert!(previews.contains_key(&newest));
    }

    #[test]
    fn app_lifecycle_consume_and_revoke_sweep_other_expired_tokens() {
        let engine = EmeraldEngine::new();
        for token in ["expired-consume", "expired-revoke"] {
            engine.app_lifecycle_previews.lock().unwrap().insert(
                token.into(),
                StoredAppLifecyclePreview {
                    captured_at: Instant::now()
                        - EmeraldEngine::APP_LIFECYCLE_PREVIEW_TTL
                        - Duration::from_secs(1),
                    preview: AppLifecyclePreview::TestOnly,
                },
            );
        }

        assert!(engine.consume_app_lifecycle_preview("missing").is_err());
        assert!(!engine.revoke_app_lifecycle_preview("missing".into()));
        assert!(engine.app_lifecycle_previews.lock().unwrap().is_empty());
    }

    #[test]
    fn permanent_dry_run_preserves_compatibility_bytes_without_reporting_an_outcome() {
        let result = crate::models::CleanupResult::preview(
            1,
            12,
            crate::cleaner::DeletionMode::PermanentDelete,
        );

        let ffi = EmeraldEngine::ffi_cleanup_result(
            result,
            crate::cleaner::MutationOperation::PermanentDelete,
            true,
        );

        assert_eq!(ffi.bytes_freed, 12);
        assert_eq!(ffi.files_deleted, 0);
        assert_eq!(ffi.planned_files, 1);
        assert!(ffi.is_dry_run);
        assert_eq!(ffi.logical_bytes_removed, 0);
        assert_eq!(ffi.bytes_ready_to_reclaim, 0);
        assert_eq!(ffi.mode, FfiDeletionMode::PermanentDelete);

        let actual = EmeraldEngine::ffi_cleanup_result(
            crate::models::CleanupResult::completed(
                1,
                12,
                Some(8),
                crate::cleaner::DeletionMode::PermanentDelete,
                vec![],
                Duration::from_millis(1),
            ),
            crate::cleaner::MutationOperation::PermanentDelete,
            false,
        );
        assert_eq!(actual.files_deleted, 1);
        assert_eq!(actual.planned_files, 1);
        assert!(!actual.is_dry_run);
        assert_eq!(actual.logical_bytes_removed, 12);
        assert_eq!(actual.bytes_ready_to_reclaim, 0);
    }

    #[test]
    fn trash_dry_run_preserves_compatibility_bytes_without_reporting_an_outcome() {
        let result =
            crate::models::CleanupResult::preview(1, 7, crate::cleaner::DeletionMode::Trash);

        let ffi = EmeraldEngine::ffi_cleanup_result(
            result,
            crate::cleaner::MutationOperation::Trash,
            true,
        );

        assert_eq!(ffi.bytes_freed, 7);
        assert_eq!(ffi.files_deleted, 0);
        assert_eq!(ffi.planned_files, 1);
        assert!(ffi.is_dry_run);
        assert_eq!(ffi.logical_bytes_removed, 0);
        assert_eq!(ffi.bytes_ready_to_reclaim, 0);
        assert_eq!(ffi.mode, FfiDeletionMode::Trash);

        let actual = EmeraldEngine::ffi_cleanup_result(
            crate::models::CleanupResult::completed(
                1,
                7,
                None,
                crate::cleaner::DeletionMode::Trash,
                vec![],
                Duration::from_millis(1),
            ),
            crate::cleaner::MutationOperation::Trash,
            false,
        );
        assert_eq!(actual.files_deleted, 1);
        assert_eq!(actual.planned_files, 1);
        assert!(!actual.is_dry_run);
        assert_eq!(actual.logical_bytes_removed, 0);
        assert_eq!(actual.bytes_ready_to_reclaim, 7);
    }

    #[test]
    fn updater_public_boundary_uses_opaque_capability_and_no_local_path() {
        let engine = EmeraldEngine::new();
        let app = crate::updater::UpdatableApp {
            name: "Fixture".into(),
            bundle_id: "com.example.fixture".into(),
            path: PathBuf::from("/Users/private/Applications/Fixture.app"),
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: crate::updater::UpdateSource::HomebrewCask,
            provider_identity: crate::updater::ProviderIdentity {
                bundle_id: "com.example.fixture".into(),
                team_id: Some("TEAM123".into()),
                publisher: Some("Fixture Publisher".into()),
                designated_requirement: Some(
                    "identifier \"com.example.fixture\" and anchor apple generic and certificate leaf[subject.OU] = TEAM123".into(),
                ),
                current_version: Some("1.0".into()),
                target_version: Some("2.0".into()),
                minimum_os: Some("14.0".into()),
                downgrade_allowed: false,
            },
            availability: crate::updater::UpdateAvailability::UpdateAvailable,
            update_label: Some("fixture".into()),
        };

        let public = engine.publicize_update_apps(vec![app]).unwrap();

        assert_eq!(public.len(), 1);
        assert_eq!(public[0].path, "com.example.fixture");
        assert!(!public[0].path.starts_with('/'));
        assert_ne!(public[0].bundle_id, "com.example.fixture");
        assert_eq!(public[0].bundle_id.len(), 48);
        assert_eq!(
            public[0].availability,
            FfiUpdateAvailability::UpdateAvailable
        );
        let stored = engine
            .consume_update_capability(&public[0].bundle_id)
            .unwrap();
        assert_eq!(stored.bundle_id, "com.example.fixture");
    }

    #[test]
    fn cached_update_display_never_mints_execution_authority() {
        let engine = EmeraldEngine::new();
        let app = crate::updater::UpdatableApp {
            name: "Cached Fixture".into(),
            bundle_id: "com.example.cached".into(),
            path: PathBuf::from("/Users/private/Applications/Cached.app"),
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: crate::updater::UpdateSource::HomebrewCask,
            provider_identity: crate::updater::ProviderIdentity::discovered(
                "com.example.cached".into(),
                Some("1.0".into()),
                Some("2.0".into()),
            ),
            availability: crate::updater::UpdateAvailability::UpdateAvailable,
            update_label: Some("cached".into()),
        };

        let public = engine.display_cached_update_apps(vec![app]).unwrap();

        assert_eq!(public.len(), 1);
        assert!(!public[0].execution_ready);
        assert!(engine
            .consume_update_capability(&public[0].bundle_id)
            .is_err());
    }

    #[test]
    fn uninstall_inventory_id_binds_exact_duplicate_bundle_object_one_shot() {
        let engine = EmeraldEngine::new();
        let make_app = |path: &str| crate::uninstaller::InstalledApp {
            name: "Duplicate".into(),
            bundle_id: "com.example.duplicate".into(),
            path: PathBuf::from(path),
            version: Some("1.0".into()),
            size: 1,
            is_app_store: false,
        };
        let apps = vec![
            make_app("/Applications/Duplicate.app"),
            make_app("/Users/fixture/Applications/Duplicate.app"),
        ];

        let public = engine.publicize_installed_apps(apps).unwrap();

        assert_ne!(public[0].inventory_id, public[1].inventory_id);
        let selected = engine
            .consume_installed_app(&public[1].inventory_id)
            .unwrap();
        assert_eq!(
            selected.path,
            PathBuf::from("/Users/fixture/Applications/Duplicate.app")
        );
        assert!(engine
            .consume_installed_app(&public[1].inventory_id)
            .is_err());
    }

    #[derive(Clone, Default)]
    struct RecordingInstalledAppFinderCallback(Arc<Mutex<Vec<(FfiStorageItemAction, String)>>>);

    impl FfiStorageItemActionCallback for RecordingInstalledAppFinderCallback {
        fn dispatch(&self, action: FfiStorageItemAction, validated_path: String) -> bool {
            self.0.lock().unwrap().push((action, validated_path));
            true
        }
    }

    fn installed_app_fixture(path: PathBuf) -> crate::uninstaller::InstalledApp {
        crate::uninstaller::InstalledApp {
            name: "Finder Fixture".into(),
            bundle_id: "com.example.finder-fixture".into(),
            path,
            version: Some("1.0".into()),
            size: 1,
            is_app_store: false,
        }
    }

    #[test]
    fn installed_app_finder_handoff_resolves_only_opaque_current_identity() {
        let temp = tempfile::tempdir().unwrap();
        let app_path = temp.path().join("Finder Fixture.app");
        std::fs::create_dir(&app_path).unwrap();
        let app_path = app_path.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let public = engine
            .publicize_installed_apps(vec![installed_app_fixture(app_path.clone())])
            .unwrap();
        let callback = RecordingInstalledAppFinderCallback::default();

        assert!(!public[0].path.starts_with('/'));
        let result = engine
            .dispatch_installed_app_finder_handoff(
                public[0].inventory_id.clone(),
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Dispatched);
        assert_eq!(result.reason, FfiStorageItemActionReason::NotApplicable);
        assert_eq!(
            callback.0.lock().unwrap().as_slice(),
            &[(
                FfiStorageItemAction::RevealInFinder,
                app_path.display().to_string()
            )]
        );
        assert!(!format!("{result:?}").contains(app_path.to_string_lossy().as_ref()));
    }

    #[test]
    fn installed_app_finder_handoff_rejects_replacement_before_native_callback() {
        let temp = tempfile::tempdir().unwrap();
        let app_path = temp.path().join("Finder Fixture.app");
        std::fs::create_dir(&app_path).unwrap();
        let app_path = app_path.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let public = engine
            .publicize_installed_apps(vec![installed_app_fixture(app_path.clone())])
            .unwrap();
        let moved_path = temp.path().join("Original.app");
        std::fs::rename(&app_path, moved_path).unwrap();
        std::fs::create_dir(&app_path).unwrap();
        let callback = RecordingInstalledAppFinderCallback::default();

        let result = engine
            .dispatch_installed_app_finder_handoff(
                public[0].inventory_id.clone(),
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(result.reason, FfiStorageItemActionReason::IdentityChanged);
        assert!(callback.0.lock().unwrap().is_empty());
    }

    #[test]
    fn installed_app_finder_handoff_rejects_unknown_inventory_without_callback() {
        let engine = EmeraldEngine::new();
        let callback = RecordingInstalledAppFinderCallback::default();

        let result = engine
            .dispatch_installed_app_finder_handoff("00".repeat(24), Box::new(callback.clone()))
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(result.reason, FfiStorageItemActionReason::MissingAuthority);
        assert!(callback.0.lock().unwrap().is_empty());
    }

    #[test]
    fn installed_app_finder_handoff_reports_missing_object_without_callback() {
        let temp = tempfile::tempdir().unwrap();
        let app_path = temp.path().join("Finder Fixture.app");
        std::fs::create_dir(&app_path).unwrap();
        let app_path = app_path.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let public = engine
            .publicize_installed_apps(vec![installed_app_fixture(app_path.clone())])
            .unwrap();
        std::fs::remove_dir(&app_path).unwrap();
        let callback = RecordingInstalledAppFinderCallback::default();

        let result = engine
            .dispatch_installed_app_finder_handoff(
                public[0].inventory_id.clone(),
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(result.reason, FfiStorageItemActionReason::InputUnavailable);
        assert!(callback.0.lock().unwrap().is_empty());
    }

    #[test]
    fn installed_app_finder_handoff_reports_never_validated_object_as_unavailable() {
        let temp = tempfile::tempdir().unwrap();
        let app_path = temp.path().join("Never Existed.app");
        let engine = EmeraldEngine::new();
        let public = engine
            .publicize_installed_apps(vec![installed_app_fixture(app_path)])
            .unwrap();
        let callback = RecordingInstalledAppFinderCallback::default();

        let result = engine
            .dispatch_installed_app_finder_handoff(
                public[0].inventory_id.clone(),
                Box::new(callback.clone()),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(result.reason, FfiStorageItemActionReason::InputUnavailable);
        assert!(callback.0.lock().unwrap().is_empty());
    }

    #[test]
    fn installed_app_finder_handoff_maps_native_rejection_without_path_leak() {
        let temp = tempfile::tempdir().unwrap();
        let app_path = temp.path().join("Finder Fixture.app");
        std::fs::create_dir(&app_path).unwrap();
        let app_path = app_path.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let public = engine
            .publicize_installed_apps(vec![installed_app_fixture(app_path.clone())])
            .unwrap();

        let result = engine
            .dispatch_installed_app_finder_handoff(
                public[0].inventory_id.clone(),
                Box::new(PanickingStorageActionCallback),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
        assert_eq!(
            result.reason,
            FfiStorageItemActionReason::NativeDispatchRejected
        );
        assert!(!format!("{result:?}").contains(app_path.to_string_lossy().as_ref()));
    }

    #[test]
    fn app_leftovers_resolve_the_exact_opaque_inventory_object() {
        let temp = tempfile::tempdir().unwrap();
        let first_path = temp.path().join("First.app");
        let second_path = temp.path().join("Second.app");
        std::fs::create_dir(&first_path).unwrap();
        std::fs::create_dir(&second_path).unwrap();
        let mut first = installed_app_fixture(first_path.canonicalize().unwrap());
        first.name = "First".into();
        first.bundle_id = "com.example.exact-leftover-fixture".into();
        let mut second = installed_app_fixture(second_path.canonicalize().unwrap());
        second.name = "Second".into();
        second.bundle_id = first.bundle_id.clone();
        let engine = EmeraldEngine::new();
        let public = engine
            .publicize_installed_apps(vec![first, second])
            .unwrap();

        let result = engine
            .scan_app_leftovers(public[1].inventory_id.clone())
            .unwrap();

        assert_eq!(result.app_name, "Second");
        assert_eq!(result.bundle_id, "com.example.exact-leftover-fixture");
    }

    #[test]
    fn app_leftovers_reject_replaced_inventory_object() {
        let temp = tempfile::tempdir().unwrap();
        let app_path = temp.path().join("Leftover Fixture.app");
        std::fs::create_dir(&app_path).unwrap();
        let app_path = app_path.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let public = engine
            .publicize_installed_apps(vec![installed_app_fixture(app_path.clone())])
            .unwrap();
        std::fs::rename(&app_path, temp.path().join("Original.app")).unwrap();
        std::fs::create_dir(&app_path).unwrap();

        let error = engine
            .scan_app_leftovers(public[0].inventory_id.clone())
            .unwrap_err();

        assert!(matches!(error, EmeraldError::IdentityChanged { .. }));
        assert!(!format!("{error:?}").contains(app_path.to_string_lossy().as_ref()));
    }

    #[test]
    fn batch_update_capabilities_are_consumed_atomically_by_exact_ids() {
        let engine = EmeraldEngine::new();
        let make_app = |suffix: &str| crate::updater::UpdatableApp {
            name: format!("Fixture {suffix}"),
            bundle_id: format!("com.example.{suffix}"),
            path: PathBuf::from(format!("/Applications/{suffix}.app")),
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: crate::updater::UpdateSource::HomebrewCask,
            provider_identity: crate::updater::ProviderIdentity::discovered(
                format!("com.example.{suffix}"),
                Some("1.0".into()),
                Some("2.0".into()),
            ),
            availability: crate::updater::UpdateAvailability::UpdateAvailable,
            update_label: Some(suffix.into()),
        };
        let public = engine
            .publicize_update_apps(vec![make_app("one"), make_app("two")])
            .unwrap();
        let first = public[0].bundle_id.clone();
        let second = public[1].bundle_id.clone();

        assert!(engine
            .consume_update_capabilities(&[first.clone(), "missing".into()])
            .is_err());
        let consumed = engine
            .consume_update_capabilities(&[first.clone(), second.clone()])
            .unwrap();

        assert_eq!(
            consumed.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            vec![&first, &second]
        );
        assert!(engine.consume_update_capability(&first).is_err());
        assert!(engine.consume_update_capability(&second).is_err());
    }

    #[test]
    fn duplicate_batch_update_ids_are_rejected_without_consuming_authority() {
        let engine = EmeraldEngine::new();
        let make_app = |suffix: &str| crate::updater::UpdatableApp {
            name: format!("Fixture {suffix}"),
            bundle_id: format!("com.example.{suffix}"),
            path: PathBuf::from(format!("/Applications/{suffix}.app")),
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: crate::updater::UpdateSource::HomebrewCask,
            provider_identity: crate::updater::ProviderIdentity::discovered(
                format!("com.example.{suffix}"),
                Some("1.0".into()),
                Some("2.0".into()),
            ),
            availability: crate::updater::UpdateAvailability::UpdateAvailable,
            update_label: Some(suffix.into()),
        };
        let public = engine
            .publicize_update_apps(vec![make_app("one"), make_app("two")])
            .unwrap();
        let first = public[0].bundle_id.clone();
        let second = public[1].bundle_id.clone();

        assert!(engine
            .consume_update_capabilities(&[first.clone(), first.clone()])
            .is_err());
        let consumed = engine
            .consume_update_capabilities(&[first.clone(), second.clone()])
            .expect("duplicate rejection must leave both capabilities available");

        assert_eq!(
            consumed.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            vec![&first, &second]
        );
    }

    #[test]
    fn batch_panic_fallback_returns_one_typed_failure_per_reviewed_id() {
        let reviewed = vec!["opaque-a".to_string(), "opaque-b".to_string()];

        let result =
            EmeraldEngine::safe_update_batch_call(&reviewed, || panic!("fixture provider panic"));

        assert_eq!(
            result
                .results
                .iter()
                .map(|item| item.update_id.as_str())
                .collect::<Vec<_>>(),
            vec!["opaque-a", "opaque-b"]
        );
        assert_eq!(result.succeeded, 0);
        assert_eq!(result.failed, 2);
        assert_eq!(result.skipped, 0);
        assert!(result.results.iter().all(|item| {
            item.terminal == FfiUpdateTerminal::Failed
                && item.reason == Some(FfiUpdateReason::InvalidProviderAuthority)
        }));
    }

    #[test]
    fn malformed_provider_batch_results_fail_every_reviewed_id() {
        let reviewed = vec!["opaque-a".to_string(), "opaque-b".to_string()];
        let success = |id: &str| {
            EmeraldEngine::ffi_update_outcome(
                id.into(),
                "duplicate name".into(),
                "Homebrew Cask".into(),
                crate::updater::UpdateOutcome::Success,
            )
        };
        let cases = vec![
            ("empty", vec![]),
            ("missing", vec![success("opaque-a")]),
            ("duplicate", vec![success("opaque-a"), success("opaque-a")]),
            (
                "unknown",
                vec![success("opaque-a"), success("opaque-unknown")],
            ),
        ];

        for (case, provider_results) in cases {
            let result = EmeraldEngine::normalize_update_batch_results(
                &reviewed,
                provider_results,
                Duration::from_millis(7),
            );

            assert_eq!(
                result
                    .results
                    .iter()
                    .map(|item| item.update_id.as_str())
                    .collect::<Vec<_>>(),
                vec!["opaque-a", "opaque-b"],
                "{case}"
            );
            assert_eq!(result.succeeded, 0, "{case}");
            assert_eq!(result.failed, 2, "{case}");
            assert_eq!(result.skipped, 0, "{case}");
            assert!(
                result.results.iter().all(|item| {
                    item.terminal == FfiUpdateTerminal::Failed
                        && item.reason == Some(FfiUpdateReason::InvalidProviderAuthority)
                }),
                "{case}"
            );
        }
    }

    #[test]
    fn exact_provider_batch_results_preserve_mixed_truth_by_id_not_name() {
        let reviewed = vec!["opaque-a".to_string(), "opaque-b".to_string()];
        let failed = EmeraldEngine::ffi_update_outcome(
            "opaque-b".into(),
            "duplicate name".into(),
            "Homebrew Cask".into(),
            crate::updater::UpdateOutcome::Failed {
                reason: crate::updater::UpdateFailureReason::InstallFailed,
            },
        );
        let succeeded = EmeraldEngine::ffi_update_outcome(
            "opaque-a".into(),
            "duplicate name".into(),
            "Homebrew Cask".into(),
            crate::updater::UpdateOutcome::Success,
        );

        let result = EmeraldEngine::normalize_update_batch_results(
            &reviewed,
            vec![failed, succeeded],
            Duration::from_millis(9),
        );

        assert_eq!(
            result
                .results
                .iter()
                .map(|item| (item.update_id.as_str(), item.terminal))
                .collect::<Vec<_>>(),
            vec![
                ("opaque-a", FfiUpdateTerminal::Success),
                ("opaque-b", FfiUpdateTerminal::Failed),
            ]
        );
        assert_eq!(result.succeeded, 1);
        assert_eq!(result.failed, 1);
        assert_eq!(result.skipped, 0);
    }

    #[test]
    fn updater_public_result_preserves_typed_redacted_terminal_and_reason() {
        let ffi = EmeraldEngine::ffi_app_update_result(
            "opaque-reviewed-id".into(),
            crate::updater::AppUpdateResult {
                name: "Fixture".into(),
                update_source: crate::updater::UpdateSource::ApprovedPackage,
                outcome: crate::updater::UpdateOutcome::Failed {
                    reason: crate::updater::UpdateFailureReason::SignatureInvalid,
                },
                update_identifier: "/private/recovery/secret".into(),
            },
        );

        assert_eq!(ffi.update_id, "opaque-reviewed-id");
        assert_eq!(ffi.terminal, FfiUpdateTerminal::Failed);
        assert_eq!(ffi.reason, Some(FfiUpdateReason::SignatureInvalid));
        assert_eq!(ffi.outcome, "Failed: SignatureInvalid");
        assert!(!format!("{ffi:?}").contains("/private/recovery/secret"));
    }

    #[test]
    fn os_update_status_is_typed_and_separate_from_app_update_results() {
        let (status, version, requires_restart) =
            EmeraldEngine::ffi_os_update_status(&crate::updater::OsUpdateStatus::Available {
                version: "26.1".into(),
                requires_restart: true,
            });

        assert_eq!(status, FfiOsUpdateStatus::Available);
        assert_eq!(version, "26.1");
        assert!(requires_restart);
    }

    #[test]
    fn applications_public_error_redacts_local_and_recovery_paths() {
        let error = EmeraldEngine::redact_application_error(EmeraldError::from(
            crate::cleaner::CleanError::IdentityMismatch {
                path: "/Users/private/.emerald-recovery/original.app".into(),
                reason: "internal stage mismatch".into(),
            },
        ));

        let debug = format!("{error:?}");
        assert!(matches!(error, EmeraldError::PermissionDenied { .. }));
        assert!(!debug.contains("/Users/private"));
        assert!(!debug.contains(".emerald-recovery"));
        assert!(!debug.contains("internal stage mismatch"));
    }

    #[test]
    fn selected_root_engine_boundary_is_opaque_engine_owned_and_revocable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Private Selected Folder");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let other = EmeraldEngine::new();

        let public = engine
            .register_selected_root(root.display().to_string())
            .expect("trusted bridge registration");

        assert_eq!(public.authority_id.len(), 48);
        assert_eq!(public.safe_label, "Private Selected Folder");
        assert!(!format!("{public:?}").contains(temp.path().to_string_lossy().as_ref()));
        assert_eq!(
            engine
                .resolve_selected_root(&public.authority_id)
                .unwrap()
                .path(),
            root.as_path()
        );
        assert!(other.resolve_selected_root(&public.authority_id).is_err());
        assert!(engine.revoke_selected_root(public.authority_id.clone()));
        assert!(!engine.revoke_selected_root(public.authority_id.clone()));
        assert!(engine.resolve_selected_root(&public.authority_id).is_err());
    }

    #[test]
    fn selected_root_public_errors_never_echo_caller_paths() {
        let raw = "/private/secret/../caller-controlled-root";
        let error = EmeraldEngine::new()
            .register_selected_root(raw.into())
            .expect_err("invalid lexical root must fail");

        let public = format!("{error:?}");
        assert!(!public.contains(raw));
        assert!(!public.contains("/private/secret"));
    }

    #[test]
    fn selected_downloads_review_is_opaque_typed_and_default_unselected() {
        let selected = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(
            selected.path().join("installer-private.dmg"),
            vec![1_u8; 128],
        )
        .unwrap();
        std::fs::write(
            selected.path().join("transfer-private.part"),
            vec![2_u8; 64],
        )
        .unwrap();
        std::fs::write(outside.path().join("outside-private.pkg"), vec![3_u8; 256]).unwrap();
        let selected_root = selected.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();

        let result = engine
            .scan_downloads_selected_root(
                authority.authority_id,
                90,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .expect("selected Downloads review");

        assert_eq!(result.terminal, FfiScanTerminal::Completed);
        assert_eq!(result.items.len(), 2);
        assert_eq!(result.scanned_count, 2);
        assert_eq!(result.skipped_count, 0);
        assert!(result
            .items
            .iter()
            .all(|item| item.candidate_id.len() == 48));
        assert!(result.items.iter().all(|item| !item.default_selected));
        assert!(result
            .items
            .iter()
            .any(|item| item.category == FfiDownloadReviewCategory::Installer));
        assert!(result
            .items
            .iter()
            .any(|item| item.category == FfiDownloadReviewCategory::Incomplete));
        let public = format!("{result:?}");
        assert!(!public.contains(selected_root.to_string_lossy().as_ref()));
        assert!(!public.contains(outside.path().to_string_lossy().as_ref()));
        assert!(!public.contains("outside-private.pkg"));
    }

    #[test]
    fn selected_downloads_registration_dispatch_observer_counts_real_scans_only() {
        let selected = tempfile::tempdir().unwrap();
        let root = selected.path().join("Selected Downloads");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("installer.dmg"), b"fixture").unwrap();
        let root = root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let dispatches = std::cell::Cell::new(0_u64);

        engine
            .test_register_and_scan_selected_downloads_with_dispatch_observer(
                root.display().to_string(),
                90,
                || dispatches.set(dispatches.get() + 1),
            )
            .expect("available selected root must dispatch the production scanner");
        assert_eq!(dispatches.get(), 1);

        std::fs::remove_dir_all(&root).unwrap();
        assert!(engine
            .test_register_and_scan_selected_downloads_with_dispatch_observer(
                root.display().to_string(),
                90,
                || dispatches.set(dispatches.get() + 1),
            )
            .is_err());
        assert_eq!(dispatches.get(), 1);
    }

    #[test]
    fn selected_downloads_publication_observer_matches_production_orchestration() {
        let selected = tempfile::tempdir().unwrap();
        let candidate = selected.path().join("installer.dmg");
        std::fs::write(&candidate, b"fixture").unwrap();
        let root = selected.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let production_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let observed_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let mut progress = Vec::new();

        let production = engine
            .scan_selected_downloads(
                &production_authority.authority_id,
                90,
                &CancellationToken::new(),
                |event| progress.push(event),
            )
            .unwrap();
        let publication_observer_ran = std::cell::Cell::new(false);
        let observed = engine
            .test_scan_selected_downloads_with_publication_observer(
                &observed_authority.authority_id,
                90,
                || publication_observer_ran.set(true),
            )
            .unwrap();

        assert!(!progress.is_empty());
        assert!(publication_observer_ran.get());
        assert_eq!(observed.total_size, production.total_size);
        assert_eq!(observed.scanned_count, production.scanned_count);
        assert_eq!(observed.skipped_count, production.skipped_count);
        assert_eq!(observed.terminal, production.terminal);
        assert_eq!(observed.issue_reasons, production.issue_reasons);
        assert_eq!(observed.cleanup_available, production.cleanup_available);
        assert_eq!(observed.items.len(), production.items.len());
        for (observed, production) in observed.items.iter().zip(&production.items) {
            assert_eq!(observed.display_name, production.display_name);
            assert_eq!(observed.location_label, production.location_label);
            assert_eq!(observed.size, production.size);
            assert_eq!(observed.category, production.category);
            assert_eq!(observed.default_selected, production.default_selected);
        }
    }

    #[test]
    fn selected_downloads_progress_is_bounded_and_redacted() {
        let selected = tempfile::tempdir().unwrap();
        let private_name = "private-progress-download.dmg";
        std::fs::write(selected.path().join(private_name), vec![7_u8; 128]).unwrap();
        let selected_root = selected.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();
        let authority_id = authority.authority_id.clone();
        let events = Arc::new(Mutex::new(Vec::new()));
        let first_progress = Arc::new(Mutex::new(None));
        let started = Instant::now();

        let result = engine
            .scan_downloads_selected_root(
                authority.authority_id,
                90,
                Box::new(RecordingDownloadsProgressCallback {
                    started,
                    first_progress: Arc::clone(&first_progress),
                    events: Arc::clone(&events),
                }),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.terminal, FfiScanTerminal::Completed);
        assert!(first_progress.lock().unwrap().is_some());
        let events = events.lock().unwrap();
        assert!(!events.is_empty());
        // The first report is the start (0), before any item: its order, not its latency.
        assert_eq!(events.first().unwrap().current, 0);
        assert_eq!(events.last().unwrap().percentage, 100.0);
        assert!(events
            .iter()
            .all(|event| (0.0..=100.0).contains(&event.percentage)));
        let public = format!("{events:?}");
        assert!(!public.contains(private_name));
        assert!(!public.contains(selected_root.to_string_lossy().as_ref()));
        assert!(!public.contains(&authority_id));
    }

    #[test]
    fn selected_downloads_retains_safe_rows_when_root_identity_changes_after_scan() {
        let temp = tempfile::tempdir().unwrap();
        let fixture_root = temp.path().join("Selected Downloads");
        let moved_root = temp.path().join("Original Selected Downloads");
        std::fs::create_dir(&fixture_root).unwrap();
        for index in 0..128_u32 {
            std::fs::write(
                fixture_root.join(format!("installer-{index:03}.dmg")),
                [index as u8],
            )
            .unwrap();
        }
        let fixture_root = fixture_root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(fixture_root.display().to_string())
            .unwrap();
        let replaced = std::cell::Cell::new(false);

        let review = engine
            .scan_selected_downloads(
                &authority.authority_id,
                90,
                &CancellationToken::new(),
                |progress| {
                    if progress.phase == SelectedDownloadsProgressPhase::Classifying
                        && progress.classified_entries >= 64
                        && !replaced.replace(true)
                    {
                        std::fs::rename(&fixture_root, &moved_root).unwrap();
                        std::fs::create_dir(&fixture_root).unwrap();
                    }
                },
            )
            .expect("late identity loss must retain safe partial truth");

        assert_eq!(review.terminal, FfiScanTerminal::Partial);
        assert!(review
            .issue_reasons
            .contains(&FfiScanIssueReason::IdentityChanged));
        assert!(!review.items.is_empty());
        assert!(!review.cleanup_available);
        assert!(!engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(format!("{review:?}")
            .find(fixture_root.to_str().unwrap())
            .is_none());
    }

    #[test]
    fn selected_downloads_retains_safe_rows_when_root_changes_during_final_publicization() {
        let temp = tempfile::tempdir().unwrap();
        let fixture_root = temp.path().join("Selected Downloads");
        let moved_root = temp.path().join("Original Selected Downloads");
        std::fs::create_dir(&fixture_root).unwrap();
        std::fs::write(fixture_root.join("one.dmg"), [1_u8]).unwrap();
        std::fs::write(fixture_root.join("two.dmg"), [2_u8]).unwrap();
        let fixture_root = fixture_root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(fixture_root.display().to_string())
            .unwrap();
        let root = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap();
        let scanner = DownloadsScanner::new();
        let initial = scanner
            .scan_selected_root_controlled(
                root.path(),
                root.identity(),
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap();
        engine
            .publicize_selected_downloads_with_observer(&root, initial, true, || {})
            .unwrap();
        assert!(engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        let outcome = scanner
            .scan_selected_root_controlled(
                root.path(),
                root.identity(),
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap();

        let review = engine
            .publicize_selected_downloads_with_observer(&root, outcome, true, || {
                std::fs::rename(&fixture_root, &moved_root).unwrap();
                std::fs::create_dir(&fixture_root).unwrap();
            })
            .expect("final identity loss must retain safe partial truth");

        assert_eq!(review.terminal, FfiScanTerminal::Partial);
        assert!(review
            .issue_reasons
            .contains(&FfiScanIssueReason::IdentityChanged));
        assert_eq!(review.items.len(), 2);
        assert!(!review.cleanup_available);
        assert!(!engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(format!("{review:?}")
            .find(fixture_root.to_str().unwrap())
            .is_none());
    }

    #[test]
    fn selected_downloads_root_identity_change_with_same_candidate_objects_is_non_actionable() {
        let temp = tempfile::tempdir().unwrap();
        let fixture_root = temp.path().join("Selected Downloads");
        let moved_root = temp.path().join("Original Selected Downloads");
        std::fs::create_dir(&fixture_root).unwrap();
        std::fs::write(fixture_root.join("one.dmg"), [1_u8]).unwrap();
        std::fs::write(fixture_root.join("two.dmg"), [2_u8]).unwrap();
        let fixture_root = fixture_root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(fixture_root.display().to_string())
            .unwrap();
        let root = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap();
        let scanner = DownloadsScanner::new();
        let initial = scanner
            .scan_selected_root_controlled(
                root.path(),
                root.identity(),
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap();
        engine
            .publicize_selected_downloads_with_observer(&root, initial, true, || {})
            .unwrap();
        assert!(engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        let outcome = scanner
            .scan_selected_root_controlled(
                root.path(),
                root.identity(),
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap();
        let candidate_identities = outcome
            .candidates
            .iter()
            .map(|candidate| {
                (
                    candidate.item.path.file_name().unwrap().to_owned(),
                    candidate.identity.clone(),
                )
            })
            .collect::<Vec<_>>();

        let review = engine
            .publicize_selected_downloads_with_observer(&root, outcome, true, || {
                std::fs::rename(&fixture_root, &moved_root).unwrap();
                std::fs::create_dir(&fixture_root).unwrap();
                for (name, expected_identity) in &candidate_identities {
                    std::fs::hard_link(moved_root.join(name), fixture_root.join(name)).unwrap();
                    assert_eq!(
                        FileIdentity::capture(&fixture_root.join(name)).unwrap(),
                        *expected_identity,
                        "candidate object identity must survive root replacement"
                    );
                }
                let replacement_identity = FileIdentity::capture(&fixture_root).unwrap();
                assert!(!root.identity().matches_scope_root(&replacement_identity));
            })
            .expect("root-only identity loss must retain safe partial truth");

        assert_eq!(review.terminal, FfiScanTerminal::Partial);
        assert!(review
            .issue_reasons
            .contains(&FfiScanIssueReason::IdentityChanged));
        assert_eq!(review.items.len(), 2);
        assert!(!review.cleanup_available);
        assert!(!engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(format!("{review:?}")
            .find(fixture_root.to_str().unwrap())
            .is_none());
    }

    /// One download that changed after the walk loses its row, not everyone's cleanup: the
    /// other rows stay selectable and each one has authority.
    #[test]
    fn selected_downloads_one_changed_item_is_left_out_and_the_rest_stay_actionable() {
        let selected = tempfile::tempdir().unwrap();
        std::fs::write(selected.path().join("one.dmg"), [1_u8]).unwrap();
        std::fs::write(selected.path().join("two.dmg"), [2_u8]).unwrap();
        let fixture_root = selected.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(fixture_root.display().to_string())
            .unwrap();
        let root = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap();
        let outcome = DownloadsScanner::new()
            .scan_selected_root_controlled(
                root.path(),
                root.identity(),
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap();
        let changed = fixture_root.join("two.dmg");

        let review = engine
            .publicize_selected_downloads_with_observer(&root, outcome, true, || {
                std::fs::remove_file(&changed).unwrap();
                std::fs::write(&changed, [2_u8, 2]).unwrap();
            })
            .unwrap();

        assert_eq!(review.terminal, FfiScanTerminal::Partial);
        assert!(review
            .issue_reasons
            .contains(&FfiScanIssueReason::IdentityChanged));
        assert_eq!(review.items.len(), 1);
        assert_eq!(review.items[0].display_name, "one.dmg");
        assert!(review.cleanup_available);
        let selected_preview = engine.storage_cleanup_previews.lock().unwrap();
        let selected_preview = selected_preview
            .get(&FfiFeature::DownloadsClean)
            .expect("the unchanged row keeps its binding");
        assert_eq!(selected_preview.candidates.len(), 1);
        assert!(selected_preview
            .candidates
            .contains_key(&review.items[0].candidate_id));
    }

    #[test]
    fn selected_downloads_entry_budget_partial_remains_actionable() {
        let selected = tempfile::tempdir().unwrap();
        std::fs::write(selected.path().join("one.dmg"), [1_u8]).unwrap();
        std::fs::write(selected.path().join("two.dmg"), [2_u8]).unwrap();
        let fixture_root = selected.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(fixture_root.display().to_string())
            .unwrap();
        let root = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap();
        let outcome = DownloadsScanner::new()
            .scan_selected_root_controlled(
                root.path(),
                root.identity(),
                SelectedDownloadsBudget::new(1, 100),
                || false,
            )
            .unwrap();

        let review = engine
            .publicize_selected_downloads_with_observer(&root, outcome, true, || {})
            .unwrap();

        assert_eq!(review.terminal, FfiScanTerminal::Partial);
        assert!(review
            .issue_reasons
            .contains(&FfiScanIssueReason::EntryBudgetExceeded));
        assert!(!review.items.is_empty());
        assert!(review.cleanup_available);
        let selected_preview = engine.storage_cleanup_previews.lock().unwrap();
        let selected_preview = selected_preview
            .get(&FfiFeature::DownloadsClean)
            .expect("actionable partial must install opaque candidate bindings");
        assert_eq!(selected_preview.candidates.len(), review.items.len());
        assert!(review
            .items
            .iter()
            .all(|item| selected_preview.candidates.contains_key(&item.candidate_id)));
        let cleanup_previews = engine.cleanup_previews.lock().unwrap();
        assert_eq!(
            cleanup_previews
                .get(&FfiFeature::DownloadsClean)
                .expect("actionable partial must install a one-shot cleanup preview")
                .preview
                .len(),
            review.items.len()
        );
    }

    #[test]
    fn selected_downloads_non_actionable_partial_installs_no_preview() {
        let selected = tempfile::tempdir().unwrap();
        std::fs::write(selected.path().join("installer.dmg"), [7_u8]).unwrap();
        let fixture_root = selected.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(fixture_root.display().to_string())
            .unwrap();
        let root = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap();
        let scanner = DownloadsScanner::new();
        let initial = scanner
            .scan_selected_root_controlled(
                root.path(),
                root.identity(),
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap();
        engine
            .publicize_selected_downloads_with_observer(&root, initial, true, || {})
            .unwrap();
        assert!(engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        let mut partial = scanner
            .scan_selected_root_controlled(
                root.path(),
                root.identity(),
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap();
        partial.identity_changed = true;

        let review = engine
            .publicize_selected_downloads_with_observer(&root, partial, false, || {})
            .unwrap();

        assert_eq!(review.terminal, FfiScanTerminal::Partial);
        assert!(!review.items.is_empty());
        assert!(!review.cleanup_available);
        assert!(!engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(format!("{review:?}")
            .find(fixture_root.to_str().unwrap())
            .is_none());
    }

    #[test]
    fn selected_downloads_cleanup_rejects_raw_paths_and_routes_only_opaque_review_to_cleanup() {
        let selected = tempfile::tempdir().unwrap();
        let candidate = selected.path().join("reviewed-private.dmg");
        std::fs::write(&candidate, vec![7_u8; 128]).unwrap();
        let selected_root = selected.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let policy = engine.deletion_policy(FfiFeature::DownloadsClean);
        assert_eq!(policy.default_mode, FfiDeletionMode::Trash);
        assert_eq!(policy.allowed_modes, vec![FfiDeletionMode::Trash]);
        assert!(policy.requires_explicit_selection);
        let scan_authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();
        let scan = engine
            .scan_downloads_selected_root(
                scan_authority.authority_id.clone(),
                90,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        let candidate_id = scan.items[0].candidate_id.clone();
        let mut trash = cleanup_options(FfiDeletionMode::Trash);
        trash.dry_run = true;

        let raw = {
            engine.cleanup(
                vec![candidate.display().to_string()],
                trash.clone(),
                FfiFeature::DownloadsClean,
            )
        };
        assert!(matches!(raw, Err(EmeraldError::PermissionDenied { .. })));

        assert!(engine.revoke_selected_root(scan_authority.authority_id));
        let cleanup_authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();
        let reviewed = engine.cleanup_selected_storage(
            cleanup_authority.authority_id,
            vec![candidate_id],
            trash,
            FfiFeature::DownloadsClean,
        );

        assert!(reviewed.is_ok());
        assert!(candidate.exists());
    }

    #[test]
    fn selected_downloads_test_entitlement_reaches_the_production_opaque_cleanup_path() {
        let selected = tempfile::tempdir().unwrap();
        let candidate = selected.path().join("reviewed-test-entitlement.dmg");
        std::fs::write(&candidate, vec![7_u8; 128]).unwrap();
        let selected_root = selected.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(selected_root.display().to_string())
            .unwrap();
        let scan = engine
            .scan_downloads_selected_root(
                authority.authority_id.clone(),
                90,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();

        let result = {
            engine.test_cleanup_selected_storage_with_mutation_entitlement(
                authority.authority_id,
                vec![scan.items[0].candidate_id.clone()],
                FfiCleanupOptions {
                    use_trash: true,
                    secure_delete: false,
                    force: false,
                    dry_run: true,
                },
                FfiFeature::DownloadsClean,
            )
        }
        .expect("test entitlement must reach the production opaque cleanup path");

        assert!(result.is_dry_run);
        assert_eq!(result.planned_files, 1);
        assert!(candidate.exists());

        let consumed = {
            engine.test_cleanup_selected_storage_with_mutation_entitlement(
                engine
                    .register_selected_root(selected_root.display().to_string())
                    .unwrap()
                    .authority_id,
                vec![scan.items[0].candidate_id.clone()],
                FfiCleanupOptions {
                    use_trash: true,
                    secure_delete: false,
                    force: false,
                    dry_run: true,
                },
                FfiFeature::DownloadsClean,
            )
        };
        assert!(matches!(
            consumed,
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(candidate.exists());
    }

    #[test]
    fn selected_downloads_cleanup_redacts_internal_error_paths() {
        let private_path = "/private/selected-folder/private-download.dmg";
        let error =
            EmeraldEngine::redact_selected_downloads_cleanup(Err(EmeraldError::PermissionDenied {
                msg: format!("identity changed at {private_path}"),
            }))
            .expect_err("internal mutation failure must remain a failure");
        assert!(matches!(
            error,
            EmeraldError::PermissionDenied { ref msg }
                if msg == "Selected Downloads cleanup could not be completed; scan again"
        ));
        assert!(!format!("{error:?}").contains(private_path));

        let result = EmeraldEngine::ffi_cleanup_result(
            crate::models::CleanupResult::completed(
                1,
                0,
                None,
                crate::cleaner::DeletionMode::Trash,
                vec![format!("Trash failed at {private_path}")],
                std::time::Duration::ZERO,
            ),
            crate::cleaner::MutationOperation::Trash,
            false,
        );
        let result = EmeraldEngine::redact_selected_downloads_cleanup(Ok(result)).unwrap();
        assert_eq!(
            result.errors,
            vec!["A selected item could not be moved to Trash"]
        );
    }

    #[test]
    fn storage_scans_require_selected_root_authority_and_publicize_only_opaque_ids() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Private Storage Root");
        let child = root.join("Documents");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(child.join("large-private-name.bin"), vec![7_u8; 4096]).unwrap();
        let root = root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let cancel = CancellationToken::new();

        let disk = engine
            .analyze_selected_root(
                authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &cancel,
            )
            .expect("selected-root disk analysis");
        assert_eq!(disk.coverage.terminal, FfiScanTerminal::Completed);
        assert!(disk.coverage.issue_reasons.is_empty());
        assert_eq!(disk.current_label, "Private Storage Root");
        assert_eq!(disk.current_node_id.len(), 48);
        assert!(disk.entries.iter().all(|entry| entry.node_id.len() == 48));
        assert!(disk
            .entries
            .iter()
            .all(|entry| !format!("{entry:?}").contains(root.to_string_lossy().as_ref())));

        let documents = disk
            .entries
            .iter()
            .find(|entry| entry.display_name == "Documents")
            .expect("opaque Documents node");
        let child_result = engine
            .analyze_selected_root(
                authority.authority_id.clone(),
                Some(disk.review_id.clone()),
                Some(documents.node_id.clone()),
                2,
                Box::new(NoopProgressCallback),
                &cancel,
            )
            .expect("opaque child drill-down");
        assert_eq!(child_result.current_label, "Documents");

        let large = engine
            .scan_large_files_selected_root(authority.authority_id.clone(), 0, 100, &cancel)
            .expect("selected-root large-file scan");
        assert_eq!(large.terminal, FfiScanTerminal::Completed);
        assert_eq!(large.files.len(), 1);
        assert_eq!(large.files[0].candidate_id.len(), 48);
        assert_eq!(large.files[0].display_name, "large-private-name.bin");
        assert!(!format!("{large:?}").contains(root.to_string_lossy().as_ref()));

        let other = EmeraldEngine::new();
        assert!(other
            .analyze_selected_root(
                authority.authority_id,
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &cancel,
            )
            .is_err());
    }

    #[test]
    fn selected_storage_result_contains_closed_category_and_coverage_truth() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::write(root.join("clip.mov"), vec![7_u8; 8192]).unwrap();
        std::fs::write(root.join("report.pdf"), vec![3_u8; 4096]).unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();

        let result = engine
            .analyze_selected_root(
                authority.authority_id,
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.review_id.len(), 48);
        assert_eq!(result.coverage.terminal, FfiScanTerminal::Completed);
        assert!(result.coverage.issue_reasons.is_empty());
        assert_eq!(result.coverage.unavailable_entries, 0);
        assert_eq!(result.coverage.skipped_entries, 0);
        let video = result
            .entries
            .iter()
            .find(|entry| entry.display_name == "clip.mov")
            .unwrap();
        assert_eq!(video.kind, FfiStorageEntryKind::File);
        assert_eq!(video.category, FfiStorageCategory::Video);
        assert!(video.removable);
        assert_eq!(
            result
                .category_summaries
                .iter()
                .find(|summary| summary.category == FfiStorageCategory::Video)
                .map(|summary| (summary.bytes, summary.file_count)),
            Some((8192, 1))
        );
        assert_eq!(result.total_size, 12_288);
        assert_eq!(result.total_files, 2);
    }

    #[test]
    fn selected_storage_replacement_between_inventory_and_publication_is_non_actionable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let candidate = root.join("clip.mov");
        std::fs::write(&candidate, b"original").unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let root_lease = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap();
        let outcome = DiskAnalyzer::with_max_depth(2)
            .analyze_controlled_descriptor(root_lease.handle(), &root, || false, |_| {})
            .unwrap();
        let scanned = outcome.usage[0].children[0].clone();

        std::fs::rename(&candidate, root.join("captured.mov")).unwrap();
        std::fs::write(&candidate, b"replaced").unwrap();
        let mut entries = Vec::new();
        let mut candidates = HashMap::new();
        let mut issues = Vec::new();
        engine
            .publicize_selected_disk_usage(
                &authority.authority_id,
                &scanned,
                &mut entries,
                &mut candidates,
                &mut issues,
            )
            .unwrap();

        assert_eq!(entries.len(), 1);
        assert!(!entries[0].removable);
        assert!(issues.contains(&FfiScanIssueReason::IdentityChanged));
        assert!(candidates.is_empty());
        assert!(!engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));
    }

    #[test]
    fn selected_storage_progress_is_bounded_and_redacted() {
        let temp = tempfile::Builder::new()
            .prefix("private-storage-progress-")
            .tempdir()
            .unwrap();
        for index in 0..160 {
            std::fs::write(temp.path().join(format!("private-{index:03}.mov")), b"x").unwrap();
        }
        let root = temp.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));

        let result = engine
            .analyze_selected_root(
                authority.authority_id,
                None,
                None,
                2,
                Box::new(RecordingStorageProgressCallback {
                    events: Arc::clone(&events),
                }),
                &CancellationToken::new(),
            )
            .unwrap();
        let events = events.lock().unwrap();

        assert_eq!(result.coverage.terminal, FfiScanTerminal::Completed);
        assert!(!events.is_empty());
        assert_eq!(events[0].current, 0);
        assert_eq!(events[0].total, 0);
        assert_eq!(events[0].message, "storage.enumerating");
        assert_eq!(events[0].percentage, 0.0);
        assert!(events.len() <= 8, "progress traffic must remain bounded");
        assert!(events.iter().all(|event| {
            matches!(
                event.message.as_str(),
                "storage.enumerating" | "storage.completed"
            ) && event.total == 0
                && (event.percentage == 0.0 || event.percentage == 100.0)
        }));
        assert_eq!(events.last().unwrap().percentage, 100.0);
        assert!(!format!("{events:?}").contains(root.to_string_lossy().as_ref()));
    }

    #[test]
    fn selected_storage_cancel_retains_confirmed_entries() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..2048 {
            std::fs::write(temp.path().join(format!("retained-{index:04}.txt")), b"x").unwrap();
        }
        let root = temp.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let token = Arc::new(CancellationToken::new());
        let events = Arc::new(Mutex::new(Vec::new()));

        let result = engine
            .analyze_selected_root(
                authority.authority_id,
                None,
                None,
                2,
                Box::new(CancelStorageAfterConfirmedProgress {
                    token: Arc::clone(&token),
                    events: Arc::clone(&events),
                }),
                token.as_ref(),
            )
            .unwrap();

        assert_eq!(result.coverage.terminal, FfiScanTerminal::Cancelled);
        assert!(result.coverage.reviewed_entries >= 64);
        assert!(!result.entries.is_empty());
        assert_eq!(result.review_id.len(), 48);
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .all(|event| event.percentage < 100.0));
    }

    #[test]
    fn late_cancelled_scan_cannot_overwrite_newer_review_cleanup_preview() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected Storage");
        std::fs::create_dir(&root).unwrap();
        let candidate_path = root.join("keep.pdf");
        std::fs::write(&candidate_path, b"reviewed").unwrap();
        let root = root.canonicalize().unwrap();
        let engine = Arc::new(EmeraldEngine::with_storage_exclusions_path(
            temp.path().join("storage-exclusions-v1.json"),
        ));
        let stale_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let stale_token = Arc::new(CancellationToken::new());
        let (stale_entered_tx, stale_entered_rx) = std::sync::mpsc::channel();
        let (release_stale_tx, release_stale_rx) = std::sync::mpsc::channel();
        engine.test_set_selected_storage_before_progress_guard(move || {
            stale_entered_tx.send(()).unwrap();
            // Held until the newer scan is done, however long that takes.
            release_stale_rx.recv().unwrap();
        });
        let stale_engine = Arc::clone(&engine);
        let stale_cancel = Arc::clone(&stale_token);
        let stale_scan = std::thread::spawn(move || {
            stale_engine
                .analyze_selected_root(
                    stale_authority.authority_id,
                    None,
                    None,
                    2,
                    Box::new(NoopProgressCallback),
                    &stale_cancel,
                )
                .unwrap()
        });
        stale_entered_rx
            .recv_timeout(Duration::from_secs(60))
            .unwrap();

        let current_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let current = engine
            .analyze_selected_root(
                current_authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        let current_candidate = current.entries[0].node_id.clone();

        stale_token.cancel();
        release_stale_tx.send(()).unwrap();
        let stale = stale_scan.join().unwrap();
        assert_eq!(stale.coverage.terminal, FfiScanTerminal::Cancelled);
        assert!(stale.entries.is_empty());

        let trashed = temp.path().join("trashed-keep.pdf");
        crate::cleaner::install_trash_executor_hook(move |source| {
            std::fs::rename(source, &trashed).map_err(|error| error.to_string())
        });
        let cleanup = {
            engine.cleanup_space_lens_selection(
                current_authority.authority_id,
                current.review_id,
                vec![current_candidate],
                FfiCleanupOptions {
                    use_trash: true,
                    secure_delete: false,
                    force: false,
                    dry_run: false,
                },
            )
        }
        .unwrap();

        assert_eq!(cleanup.terminal, FfiStorageCleanupTerminal::Completed);
        assert_eq!(cleanup.files_moved, 1);
        assert!(!candidate_path.exists());
    }

    #[test]
    fn space_lens_review_store_evicts_the_whole_oldest_pair_at_the_bound() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected Storage");
        std::fs::create_dir(&root).unwrap();
        let candidate_path = root.join("keep.pdf");
        std::fs::write(&candidate_path, b"reviewed").unwrap();
        let root = root.canonicalize().unwrap();
        let engine = EmeraldEngine::with_storage_exclusions_path(
            temp.path().join("storage-exclusions-v1.json"),
        );
        let mut issued = Vec::new();

        for index in 0..=EmeraldEngine::MAX_SPACE_LENS_REVIEWS {
            let authority = engine
                .register_selected_root(root.display().to_string())
                .unwrap();
            let result = engine
                .analyze_selected_root(
                    authority.authority_id.clone(),
                    None,
                    None,
                    2,
                    Box::new(NoopProgressCallback),
                    &CancellationToken::new(),
                )
                .unwrap();
            assert!(engine.revoke_selected_root(authority.authority_id));
            if index == 0 {
                engine
                    .space_lens_reviews
                    .lock()
                    .unwrap()
                    .get_mut(&result.review_id)
                    .unwrap()
                    .captured_at = Instant::now() - EmeraldEngine::SPACE_LENS_REVIEW_TTL / 2;
            }
            issued.push((result.review_id, result.entries[0].node_id.clone()));
        }

        let oldest = issued.first().unwrap();
        let latest = issued.last().unwrap();
        {
            let reviews = engine.space_lens_reviews.lock().unwrap();
            assert_eq!(reviews.len(), EmeraldEngine::MAX_SPACE_LENS_REVIEWS);
            assert!(!reviews.contains_key(&oldest.0));
            let latest_pair = reviews.get(&latest.0).unwrap();
            assert_eq!(latest_pair.candidates.len(), 1);
            assert_eq!(latest_pair.cleanup_preview.preview.len(), 1);
        }
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));
        assert!(!engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));

        let cleanup_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let options = FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        };
        assert!(engine
            .cleanup_space_lens_selection(
                cleanup_authority.authority_id.clone(),
                oldest.0.clone(),
                vec![oldest.1.clone()],
                options.clone(),
            )
            .is_err());
        assert!(candidate_path.exists());

        let trashed = temp.path().join("trashed-keep.pdf");
        crate::cleaner::install_trash_executor_hook(move |source| {
            std::fs::rename(source, &trashed).map_err(|error| error.to_string())
        });
        let cleanup = {
            engine.cleanup_space_lens_selection(
                cleanup_authority.authority_id,
                latest.0.clone(),
                vec![latest.1.clone()],
                options,
            )
        }
        .unwrap();
        assert_eq!(cleanup.files_moved, 1);
        assert!(!candidate_path.exists());
    }

    #[test]
    fn expired_space_lens_review_removes_its_paired_cleanup_preview() {
        let fixture = SelectedStorageFixture::new_file("expired.pdf", b"reviewed");
        fixture
            .engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .get_mut(&fixture.review_id)
            .unwrap()
            .captured_at =
            Instant::now() - EmeraldEngine::SPACE_LENS_REVIEW_TTL - Duration::from_secs(1);

        let rejected = fixture.engine.cleanup_space_lens_selection(
            fixture.authority_id.clone(),
            fixture.review_id.clone(),
            fixture.candidate_ids.clone(),
            FfiCleanupOptions {
                use_trash: true,
                secure_delete: false,
                force: false,
                dry_run: false,
            },
        );

        assert!(matches!(
            rejected,
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(!fixture
            .engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .contains_key(&fixture.review_id));
        assert!(fixture.all_sources_exist());
    }

    #[test]
    fn space_lens_invalidation_leaves_other_feature_previews_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let candidate_path = root.join("installer.dmg");
        std::fs::write(&candidate_path, b"reviewed").unwrap();
        let engine = EmeraldEngine::with_storage_exclusions_path(
            temp.path().join("storage-exclusions-v1.json"),
        );
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let result = engine
            .analyze_selected_root(
                authority.authority_id,
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        let root_identity = FileIdentity::capture(&root).unwrap();
        let cleanup_preview = engine
            .capture_cleanup_preview_with_roots(
                FfiFeature::DownloadsClean,
                vec![EmeraldEngine::preview_file(candidate_path.clone(), 8, true)],
                vec![root.clone()],
            )
            .unwrap();
        engine
            .cleanup_previews
            .lock()
            .unwrap()
            .insert(FfiFeature::DownloadsClean, cleanup_preview);
        engine.storage_cleanup_previews.lock().unwrap().insert(
            FfiFeature::DownloadsClean,
            StoredStorageCleanupPreview {
                captured_at: Instant::now(),
                root_identity,
                candidates: HashMap::from([("download-review".into(), candidate_path)]),
                identities: HashMap::new(),
                folders: HashMap::new(),
                contents: HashMap::new(),
            },
        );

        engine.invalidate_space_lens_cleanup_previews();

        assert!(!engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .contains_key(&result.review_id));
        assert!(engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
        assert!(engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::DownloadsClean));
    }

    #[test]
    fn selected_storage_candidate_overflow_retains_bounded_partial_truth() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..4097 {
            std::fs::write(temp.path().join(format!("candidate-{index:04}.txt")), b"x").unwrap();
        }
        let root = temp.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();

        let result = engine
            .analyze_selected_root(
                authority.authority_id,
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.entries.len(), 4096);
        assert_eq!(result.coverage.terminal, FfiScanTerminal::Partial);
        assert!(result
            .coverage
            .issue_reasons
            .contains(&FfiScanIssueReason::FindingLimitExceeded));
        assert_eq!(
            engine
                .space_lens_reviews
                .lock()
                .unwrap()
                .get(&result.review_id)
                .unwrap()
                .candidates
                .len(),
            4096
        );
    }

    #[cfg(unix)]
    #[test]
    fn nested_hard_link_identity_overflow_returns_partial_finding_limit_truth() {
        let temp = tempfile::tempdir().unwrap();
        let nested = temp.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        for index in 0..=EmeraldEngine::MAX_SPACE_LENS_CANDIDATES {
            let original = nested.join(format!("object-{index:04}-a.bin"));
            std::fs::write(&original, [1_u8]).unwrap();
            std::fs::hard_link(&original, nested.join(format!("object-{index:04}-b.bin"))).unwrap();
        }
        let root = temp.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();

        let result = engine
            .analyze_selected_root(
                authority.authority_id,
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.coverage.terminal, FfiScanTerminal::Partial);
        assert_eq!(
            result.coverage.issue_reasons,
            vec![FfiScanIssueReason::FindingLimitExceeded]
        );
        assert!((4096..=8192).contains(&result.total_files));
        assert_eq!(result.total_size, 4096);
        assert_eq!(result.entries.len(), 1);
        assert_eq!(result.entries[0].file_count, result.total_files);
    }

    #[test]
    fn new_scope_can_drill_only_through_the_exact_prior_review() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected Storage");
        let folder = root.join("Documents");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("report.pdf"), b"report").unwrap();
        std::fs::write(root.join("clip.mov"), b"video").unwrap();
        let root = root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let first_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let first = engine
            .analyze_selected_root(
                first_authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert!(engine.revoke_selected_root(first_authority.authority_id));
        let folder_id = first
            .entries
            .iter()
            .find(|entry| entry.display_name == "Documents")
            .unwrap()
            .node_id
            .clone();
        let file_id = first
            .entries
            .iter()
            .find(|entry| entry.display_name == "clip.mov")
            .unwrap()
            .node_id
            .clone();

        let renewed = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let drilled = engine
            .analyze_selected_root(
                renewed.authority_id,
                Some(first.review_id.clone()),
                Some(folder_id.clone()),
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(drilled.current_label, "Documents");
        assert_eq!(drilled.coverage.terminal, FfiScanTerminal::Completed);

        let unknown_scope = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let unknown_review = engine
            .analyze_selected_root(
                unknown_scope.authority_id,
                Some("ab".repeat(24)),
                Some(folder_id.clone()),
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(unknown_review.coverage.terminal, FfiScanTerminal::Partial);
        assert_eq!(
            unknown_review.coverage.issue_reasons,
            vec![FfiScanIssueReason::IdentityChanged]
        );
        assert!(unknown_review.entries.is_empty());

        let file_scope = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let file_drill = engine
            .analyze_selected_root(
                file_scope.authority_id,
                Some(first.review_id.clone()),
                Some(file_id),
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(file_drill.coverage.terminal, FfiScanTerminal::Partial);
        assert_eq!(
            file_drill.coverage.issue_reasons,
            vec![FfiScanIssueReason::IdentityChanged]
        );
        assert!(file_drill.entries.is_empty());

        let other = tempfile::tempdir().unwrap();
        let other_root = other.path().canonicalize().unwrap();
        let other_scope = engine
            .register_selected_root(other_root.display().to_string())
            .unwrap();
        let cross_root = engine
            .analyze_selected_root(
                other_scope.authority_id,
                Some(first.review_id.clone()),
                Some(folder_id.clone()),
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(cross_root.coverage.terminal, FfiScanTerminal::Partial);
        assert_eq!(
            cross_root.coverage.issue_reasons,
            vec![FfiScanIssueReason::IdentityChanged]
        );
        assert!(cross_root.entries.is_empty());

        engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .get_mut(&first.review_id)
            .unwrap()
            .captured_at =
            Instant::now() - EmeraldEngine::SPACE_LENS_REVIEW_TTL - Duration::from_secs(1);
        let expired_scope = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let expired = engine
            .analyze_selected_root(
                expired_scope.authority_id,
                Some(first.review_id.clone()),
                Some(folder_id.clone()),
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(expired.coverage.terminal, FfiScanTerminal::Partial);
        assert_eq!(
            expired.coverage.issue_reasons,
            vec![FfiScanIssueReason::IdentityChanged]
        );
        assert!(!engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .contains_key(&first.review_id));

        let replacement_scan_scope = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let replacement_scan = engine
            .analyze_selected_root(
                replacement_scan_scope.authority_id,
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        let replacement_folder_id = replacement_scan
            .entries
            .iter()
            .find(|entry| entry.display_name == "Documents")
            .unwrap()
            .node_id
            .clone();
        std::fs::rename(&folder, root.join("captured-documents")).unwrap();
        std::fs::create_dir(&folder).unwrap();
        let replacement_scope = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let replaced = engine
            .analyze_selected_root(
                replacement_scope.authority_id,
                Some(replacement_scan.review_id),
                Some(replacement_folder_id),
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(replaced.coverage.terminal, FfiScanTerminal::Partial);
        assert_eq!(
            replaced.coverage.issue_reasons,
            vec![FfiScanIssueReason::IdentityChanged]
        );
        assert!(replaced.entries.is_empty());
    }

    #[test]
    fn selected_storage_rejects_malformed_caller_ids_without_echoing_them() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let malicious = [
            root.display().to_string(),
            format!("{}/private-token", root.display()),
            "z".repeat(48),
            "a".repeat(4096),
        ];

        for caller_id in malicious {
            let authority = engine
                .register_selected_root(root.display().to_string())
                .unwrap();
            let result = engine
                .analyze_selected_root(
                    authority.authority_id,
                    Some(caller_id.clone()),
                    Some(caller_id.clone()),
                    2,
                    Box::new(NoopProgressCallback),
                    &CancellationToken::new(),
                )
                .unwrap();

            assert_eq!(result.coverage.terminal, FfiScanTerminal::Partial);
            assert_eq!(result.current_node_id.len(), 48);
            assert!(result
                .current_node_id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit()));
            let public = format!("{result:?}");
            assert!(!public.contains(&caller_id));
            assert!(!public.contains(root.to_string_lossy().as_ref()));
        }
    }

    #[test]
    fn pre_cancelled_storage_scan_returns_cancelled_truth_without_results() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();

        let result = engine
            .scan_large_files_selected_root(authority.authority_id, 0, 100, &cancel)
            .expect("cancellation is typed result truth");
        assert_eq!(result.terminal, FfiScanTerminal::Cancelled);
        assert!(result.files.is_empty());
        assert!(result.issue_reasons.is_empty());
    }

    #[test]
    fn storage_cleanup_consumes_only_reviewed_opaque_candidates() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Private Storage Root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("reviewed.bin"), vec![1_u8; 2048]).unwrap();
        let root = root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let scan = engine
            .scan_large_files_selected_root(
                authority.authority_id.clone(),
                0,
                10,
                &CancellationToken::new(),
            )
            .unwrap();
        let candidate_id = scan.files[0].candidate_id.clone();
        let mut options = cleanup_options(FfiDeletionMode::Trash);
        options.dry_run = true;

        // Security-scoped access ends after scanning. Cleanup must reopen the
        // same bookmark and receive a fresh, short-lived authority rather than
        // keeping the original scoped URL alive across the review UI.
        assert!(engine.revoke_selected_root(authority.authority_id.clone()));
        let cleanup_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();

        let raw = engine.cleanup(
            vec![root.join("reviewed.bin").display().to_string()],
            options.clone(),
            FfiFeature::LargeOldFilesClean,
        );
        assert!(matches!(raw, Err(EmeraldError::PermissionDenied { .. })));

        let result = engine.cleanup_selected_storage(
            cleanup_authority.authority_id.clone(),
            vec![candidate_id.clone()],
            options,
            FfiFeature::LargeOldFilesClean,
        );
        assert!(result.is_ok());
        assert!(root.join("reviewed.bin").exists());

        let replay = engine.cleanup_selected_storage(
            cleanup_authority.authority_id,
            vec![candidate_id],
            cleanup_options(FfiDeletionMode::Trash),
            FfiFeature::LargeOldFilesClean,
        );
        assert!(matches!(replay, Err(EmeraldError::PermissionDenied { .. })));
    }

    #[test]
    fn excluded_items_increment_skipped_coverage() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected Storage");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("Secret.mov"), b"secret").unwrap();
        std::fs::write(root.join("Keep.pdf"), b"keep").unwrap();
        let root = root.canonicalize().unwrap();
        let store_path = temp.path().join("storage-exclusions-v1.json");
        let engine = EmeraldEngine::with_storage_exclusions_path(store_path);
        let scan_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let first = engine
            .analyze_selected_root(
                scan_authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        let secret = first
            .entries
            .iter()
            .find(|entry| entry.display_name == "Secret.mov")
            .unwrap();
        assert!(engine.revoke_selected_root(scan_authority.authority_id));
        let exclusion_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();

        let exclusion = engine
            .exclude_selected_storage_item(
                exclusion_authority.authority_id.clone(),
                first.review_id,
                secret.node_id.clone(),
            )
            .unwrap();
        assert_eq!(exclusion.exclusion_id.len(), 48);
        assert!(exclusion
            .exclusion_id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(exclusion.exclusion_id, secret.node_id);
        assert_eq!(exclusion.safe_label, "Secret.mov");
        let exclusion_id = exclusion.exclusion_id.clone();
        assert_eq!(
            engine
                .list_selected_storage_exclusions(exclusion_authority.authority_id.clone())
                .unwrap(),
            vec![exclusion]
        );

        let refreshed = engine
            .analyze_selected_root(
                exclusion_authority.authority_id,
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(refreshed.coverage.terminal, FfiScanTerminal::Completed);
        assert_eq!(refreshed.coverage.skipped_entries, 1);
        assert!(refreshed
            .entries
            .iter()
            .all(|entry| entry.display_name != "Secret.mov"));
        assert!(refreshed
            .entries
            .iter()
            .any(|entry| entry.display_name == "Keep.pdf"));
        assert!(!engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .get(&refreshed.review_id)
            .unwrap()
            .candidates
            .values()
            .any(|candidate| candidate.safe_label == "Secret.mov"));

        assert!(engine.revoke_selected_storage_exclusion(exclusion_id));
        let renewed = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        assert!(engine
            .list_selected_storage_exclusions(renewed.authority_id)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn successful_exclusion_invalidates_old_space_lens_cleanup_capability() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected Storage");
        std::fs::create_dir(&root).unwrap();
        let secret_path = root.join("Secret.mov");
        std::fs::write(&secret_path, b"secret").unwrap();
        let root = root.canonicalize().unwrap();
        let engine = EmeraldEngine::with_storage_exclusions_path(
            temp.path().join("storage-exclusions-v1.json"),
        );
        let scan_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let first = engine
            .analyze_selected_root(
                scan_authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        let secret = first
            .entries
            .iter()
            .find(|entry| entry.display_name == "Secret.mov")
            .unwrap();
        let stale_candidate_id = secret.node_id.clone();
        let stale_review_id = first.review_id.clone();
        assert!(engine.revoke_selected_root(scan_authority.authority_id));
        let exclusion_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();

        engine
            .exclude_selected_storage_item(
                exclusion_authority.authority_id.clone(),
                first.review_id,
                secret.node_id.clone(),
            )
            .unwrap();

        assert!(!engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .contains_key(&stale_review_id));
        assert!(!engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));
        let cleanup = engine.cleanup_space_lens_selection(
            exclusion_authority.authority_id,
            stale_review_id,
            vec![stale_candidate_id],
            FfiCleanupOptions {
                dry_run: false,
                ..cleanup_options(FfiDeletionMode::Trash)
            },
        );
        assert!(matches!(
            cleanup,
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(secret_path.exists());
    }

    #[test]
    fn external_exclusion_generation_change_rejects_issued_space_lens_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected Storage");
        std::fs::create_dir(&root).unwrap();
        let secret_path = root.join("Secret.mov");
        std::fs::write(&secret_path, b"secret").unwrap();
        let root = root.canonicalize().unwrap();
        let secret_path = secret_path.canonicalize().unwrap();
        let store_path = temp.path().join("storage-exclusions-v1.json");
        let engine = EmeraldEngine::with_storage_exclusions_path(store_path.clone());
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let root_identity = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap()
            .identity()
            .clone();
        let first = engine
            .analyze_selected_root(
                authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        let candidate_id = first.entries[0].node_id.clone();

        StorageExclusionStore::with_path(store_path)
            .create(
                root_fingerprint(&root_identity),
                relative_path_digest(&root, &secret_path).unwrap(),
                "Secret.mov".into(),
                2,
            )
            .unwrap();
        assert!(engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .contains_key(&first.review_id));

        let cleanup = engine.cleanup_space_lens_selection(
            authority.authority_id,
            first.review_id.clone(),
            vec![candidate_id],
            FfiCleanupOptions {
                dry_run: false,
                ..cleanup_options(FfiDeletionMode::Trash)
            },
        );

        assert!(matches!(
            cleanup,
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(secret_path.exists());
        assert!(!engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .contains_key(&first.review_id));
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));
    }

    #[test]
    fn external_add_then_revoke_still_invalidates_issued_space_lens_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected Storage");
        std::fs::create_dir(&root).unwrap();
        let secret_path = root.join("Secret.mov");
        std::fs::write(&secret_path, b"secret").unwrap();
        let root = root.canonicalize().unwrap();
        let secret_path = secret_path.canonicalize().unwrap();
        let store_path = temp.path().join("storage-exclusions-v1.json");
        let engine = EmeraldEngine::with_storage_exclusions_path(store_path.clone());
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let root_identity = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap()
            .identity()
            .clone();
        let first = engine
            .analyze_selected_root(
                authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        let candidate_id = first.entries[0].node_id.clone();

        let mut external = StorageExclusionStore::with_path(store_path);
        let added = external
            .create(
                root_fingerprint(&root_identity),
                relative_path_digest(&root, &secret_path).unwrap(),
                "Secret.mov".into(),
                2,
            )
            .unwrap();
        assert_eq!(external.revoke(&added.exclusion_id), Ok(true));

        let cleanup = engine.cleanup_space_lens_selection(
            authority.authority_id,
            first.review_id,
            vec![candidate_id],
            FfiCleanupOptions {
                dry_run: false,
                ..cleanup_options(FfiDeletionMode::Trash)
            },
        );

        assert!(matches!(
            cleanup,
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(secret_path.exists());
    }

    #[test]
    fn in_flight_space_lens_trash_does_not_hold_exclusion_or_capability_locks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected Storage");
        std::fs::create_dir(&root).unwrap();
        let secret_path = root.join("Secret.mov");
        let keep_path = root.join("Keep.pdf");
        std::fs::write(&secret_path, b"secret").unwrap();
        std::fs::write(&keep_path, b"keep").unwrap();
        let root = root.canonicalize().unwrap();
        let rescan_root = root.display().to_string();
        let trashed_path = temp.path().join("trashed-secret");
        let engine = Arc::new(EmeraldEngine::with_storage_exclusions_path(
            temp.path().join("storage-exclusions-v1.json"),
        ));
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let first = engine
            .analyze_selected_root(
                authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        let secret_id = first
            .entries
            .iter()
            .find(|entry| entry.display_name == "Secret.mov")
            .unwrap()
            .node_id
            .clone();
        let (trash_entered_tx, trash_entered_rx) = std::sync::mpsc::channel();
        let (release_trash_tx, release_trash_rx) = std::sync::mpsc::channel();
        let cleanup_engine = Arc::clone(&engine);
        let cleanup_authority = authority.authority_id.clone();
        let cleanup_review = first.review_id.clone();
        let cleanup = std::thread::spawn(move || {
            crate::cleaner::install_trash_executor_hook(move |source| {
                trash_entered_tx.send(()).unwrap();
                // Held until the other thread has answered, however long that takes.
                release_trash_rx.recv().map_err(|error| error.to_string())?;
                std::fs::rename(source, trashed_path).map_err(|error| error.to_string())
            });
            {
                cleanup_engine.cleanup_space_lens_selection(
                    cleanup_authority,
                    cleanup_review,
                    vec![secret_id],
                    FfiCleanupOptions {
                        dry_run: false,
                        ..cleanup_options(FfiDeletionMode::Trash)
                    },
                )
            }
        });
        trash_entered_rx
            .recv_timeout(Duration::from_secs(60))
            .unwrap();

        let (available_tx, available_rx) = std::sync::mpsc::channel();
        let availability_engine = Arc::clone(&engine);
        let availability_authority = authority.authority_id.clone();
        let availability = std::thread::spawn(move || {
            let scan_authority = availability_engine
                .register_selected_root(rescan_root)
                .unwrap();
            let exclusion_scan = availability_engine
                .analyze_selected_root(
                    scan_authority.authority_id,
                    None,
                    None,
                    2,
                    Box::new(NoopProgressCallback),
                    &CancellationToken::new(),
                )
                .unwrap();
            let keep_id = exclusion_scan
                .entries
                .iter()
                .find(|entry| entry.display_name == "Keep.pdf")
                .unwrap()
                .node_id
                .clone();
            let exclusion = availability_engine
                .exclude_selected_storage_item(
                    availability_authority.clone(),
                    exclusion_scan.review_id,
                    keep_id,
                )
                .unwrap();
            let listed = availability_engine
                .list_selected_storage_exclusions(availability_authority.clone())
                .unwrap();
            let revoked =
                availability_engine.revoke_selected_storage_exclusion(exclusion.exclusion_id);
            available_tx
                .send((
                    listed.len(),
                    revoked,
                    exclusion_scan.coverage.terminal,
                    exclusion_scan.entries.iter().any(|entry| entry.removable),
                ))
                .unwrap();
        });
        // The Trash stays blocked until this answers, so work that waited for it never would.
        let while_trash_is_blocked = available_rx.recv_timeout(Duration::from_secs(60));
        release_trash_tx.send(()).unwrap();
        let cleanup_result = cleanup.join().unwrap();
        availability.join().unwrap();

        assert_eq!(
            while_trash_is_blocked,
            Ok((1, true, FfiScanTerminal::Completed, true)),
            "exclusion mutation, list, revoke, and scan publication must not wait for Trash"
        );
        assert_eq!(cleanup_result.unwrap().files_moved, 1);
        assert!(!engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));
    }

    #[test]
    fn exclusion_generation_change_during_scan_publishes_no_cleanup_capability() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected Storage");
        std::fs::create_dir(&root).unwrap();
        let secret_path = root.join("Secret.mov");
        std::fs::write(&secret_path, b"secret").unwrap();
        for index in 0..96 {
            std::fs::write(root.join(format!("keep-{index:03}.txt")), b"keep").unwrap();
        }
        let root = root.canonicalize().unwrap();
        let secret_path = secret_path.canonicalize().unwrap();
        let store_path = temp.path().join("storage-exclusions-v1.json");
        let engine = EmeraldEngine::with_storage_exclusions_path(store_path.clone());
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let root_identity = engine
            .resolve_selected_root(&authority.authority_id)
            .unwrap()
            .identity()
            .clone();

        let result = engine
            .analyze_selected_root(
                authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(PersistExclusionAfterConfirmedProgress {
                    fired: AtomicBool::new(false),
                    store_path,
                    root_fingerprint: root_fingerprint(&root_identity),
                    relative_digest: relative_path_digest(&root, &secret_path).unwrap(),
                }),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.coverage.terminal, FfiScanTerminal::Partial);
        assert!(result
            .coverage
            .issue_reasons
            .contains(&FfiScanIssueReason::InputUnavailable));
        assert!(result
            .entries
            .iter()
            .all(|entry| entry.display_name != "Secret.mov" && !entry.removable));
        assert!(!result.entries.is_empty());
        assert!(!engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));

        let cleanup = engine.cleanup_space_lens_selection(
            authority.authority_id,
            result.review_id,
            vec![result.entries[0].node_id.clone()],
            FfiCleanupOptions {
                dry_run: false,
                ..cleanup_options(FfiDeletionMode::Trash)
            },
        );
        assert!(matches!(
            cleanup,
            Err(EmeraldError::PermissionDenied { .. })
        ));
        assert!(secret_path.exists());
    }

    #[test]
    fn stale_root_cannot_apply_or_revoke_another_root_exclusion() {
        let temp = tempfile::tempdir().unwrap();
        let first_root = temp.path().join("First");
        let second_root = temp.path().join("Second");
        std::fs::create_dir(&first_root).unwrap();
        std::fs::create_dir(&second_root).unwrap();
        std::fs::write(first_root.join("Secret.mov"), b"secret").unwrap();
        std::fs::write(second_root.join("Secret.mov"), b"other").unwrap();
        let first_root = first_root.canonicalize().unwrap();
        let second_root = second_root.canonicalize().unwrap();
        let engine = EmeraldEngine::with_storage_exclusions_path(
            temp.path().join("storage-exclusions-v1.json"),
        );
        let first_authority = engine
            .register_selected_root(first_root.display().to_string())
            .unwrap();
        let first = engine
            .analyze_selected_root(
                first_authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        let node_id = first.entries[0].node_id.clone();
        assert!(engine.revoke_selected_root(first_authority.authority_id));
        let renewed_first = engine
            .register_selected_root(first_root.display().to_string())
            .unwrap();
        let first_exclusion = engine
            .exclude_selected_storage_item(
                renewed_first.authority_id.clone(),
                first.review_id.clone(),
                node_id.clone(),
            )
            .unwrap();
        assert!(engine.revoke_selected_root(renewed_first.authority_id));
        let second_authority = engine
            .register_selected_root(second_root.display().to_string())
            .unwrap();

        assert!(engine
            .exclude_selected_storage_item(
                second_authority.authority_id.clone(),
                first.review_id.clone(),
                node_id.clone(),
            )
            .is_err());
        assert!(engine
            .list_selected_storage_exclusions(second_authority.authority_id)
            .unwrap()
            .is_empty());
        assert!(!engine.revoke_selected_storage_exclusion(node_id));
        let final_first = engine
            .register_selected_root(first_root.display().to_string())
            .unwrap();
        assert_eq!(
            engine
                .list_selected_storage_exclusions(final_first.authority_id)
                .unwrap(),
            vec![first_exclusion]
        );
    }

    #[test]
    fn storage_exclusion_corruption_keeps_confirmed_rows_non_actionable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Private Root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("Secret.mov"), b"secret").unwrap();
        let root = root.canonicalize().unwrap();
        let store_path = temp.path().join("private-storage-exclusions.json");
        let engine = EmeraldEngine::with_storage_exclusions_path(store_path.clone());
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        let valid = engine
            .analyze_selected_root(
                authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();
        assert!(engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .contains_key(&valid.review_id));
        assert_eq!(
            engine
                .space_lens_reviews
                .lock()
                .unwrap()
                .get(&valid.review_id)
                .unwrap()
                .cleanup_preview
                .preview
                .len(),
            valid.entries.len()
        );
        assert!(engine.revoke_selected_root(authority.authority_id));
        let corrupt_authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap();
        std::fs::write(&store_path, b"not-json:/private/raw/store/path").unwrap();

        let result = engine
            .analyze_selected_root(
                corrupt_authority.authority_id.clone(),
                None,
                None,
                2,
                Box::new(NoopProgressCallback),
                &CancellationToken::new(),
            )
            .unwrap();

        assert_eq!(result.coverage.terminal, FfiScanTerminal::Partial);
        assert!(result
            .coverage
            .issue_reasons
            .contains(&FfiScanIssueReason::InputUnavailable));
        assert_eq!(result.entries.len(), 1);
        assert_eq!(result.entries[0].display_name, "Secret.mov");
        assert!(!result.entries[0].removable);
        assert!(!engine
            .space_lens_reviews
            .lock()
            .unwrap()
            .contains_key(&result.review_id));
        assert!(!engine
            .storage_cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));
        assert!(!engine
            .cleanup_previews
            .lock()
            .unwrap()
            .contains_key(&FfiFeature::SpaceLensDelete));

        let list_error = engine
            .list_selected_storage_exclusions(corrupt_authority.authority_id.clone())
            .unwrap_err();
        let add_error = engine
            .exclude_selected_storage_item(
                corrupt_authority.authority_id,
                "11".repeat(24),
                "22".repeat(24),
            )
            .unwrap_err();
        for public_error in [format!("{list_error:?}"), format!("{add_error:?}")] {
            assert!(public_error.contains("Storage exclusions are unavailable"));
            assert!(!public_error.contains(store_path.to_string_lossy().as_ref()));
            assert!(!public_error.contains("not-json"));
            assert!(!public_error.contains("/private/raw/store/path"));
        }
        assert!(!engine.revoke_selected_storage_exclusion("11".repeat(24)));
    }
}
