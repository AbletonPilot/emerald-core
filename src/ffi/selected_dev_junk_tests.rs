#![cfg(test)]

use super::*;

struct Quiet;
impl FfiProgressCallback for Quiet {
    fn on_progress(&self, _: FfiProgressInfo) {}
}

/// One file in the chosen category folder (DerivedData) and one in another (CocoaPods).
const CHOSEN: &str = "Developer/Xcode/DerivedData/chosen";
const KEEP: &str = "Caches/CocoaPods/keep";

struct Fixture {
    _temp: tempfile::TempDir,
    engine: std::sync::Arc<EmeraldEngine>,
    authority: String,
    root: PathBuf,
    trash: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        for (path, bytes) in [(CHOSEN, b"1234".as_slice()), (KEEP, b"sentinel")] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        // Must stay empty: caches are deleted at once, never moved to a Trash.
        let trash = temp.path().join("FixtureTrash");
        std::fs::create_dir(&trash).unwrap();
        let root = root.canonicalize().unwrap();
        let engine = std::sync::Arc::new(EmeraldEngine::new());
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap()
            .authority_id;
        Self {
            _temp: temp,
            engine,
            authority,
            root,
            trash,
        }
    }
    fn scan(&self) -> FfiSelectedDevJunkReview {
        self.engine
            .scan_dev_junk_selected_root(
                self.authority.clone(),
                None,
                Box::new(Quiet),
                &CancellationToken::new(),
            )
            .unwrap()
    }
    fn clean(
        &self,
        review: &FfiSelectedDevJunkReview,
        ids: Vec<String>,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        self.clean_in_parts(review, ids, Vec::new())
    }
    /// `trash` are the categories Swift shows as "Check first".
    fn clean_in_parts(
        &self,
        review: &FfiSelectedDevJunkReview,
        delete: Vec<String>,
        trash: Vec<String>,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        {
            self.engine.cleanup_dev_junk_inner(
                self.authority.clone(),
                review.review_id.clone(),
                delete,
                trash,
                Box::new(Quiet),
                &CancellationToken::new(),
                Some(&self.trash),
            )
        }
    }
    fn chosen(review: &FfiSelectedDevJunkReview) -> String {
        review
            .items
            .iter()
            .find(|item| item.category_id == "xcode-derived-data")
            .unwrap()
            .candidate_id
            .clone()
    }
}

#[test]
fn smart_care_cleanup_scans_share_scope_without_duplicate_candidates_or_mutation() {
    let fixture = Fixture::new();
    std::fs::create_dir_all(fixture.root.join("Caches/CocoaPods")).unwrap();
    std::fs::create_dir_all(fixture.root.join("Logs")).unwrap();
    let cache = fixture.root.join("Caches/CocoaPods/pods.cache");
    let log = fixture.root.join("Logs/diagnostic.log");
    std::fs::write(&cache, b"1234567").unwrap();
    std::fs::write(&log, b"12345").unwrap();
    let user = fixture
        .engine
        .scan_system_junk_selected_root(
            fixture.authority.clone(),
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    let developer = fixture.scan();
    assert_eq!(user.items.len(), 1);
    assert_eq!(developer.items.len(), 2, "one per category folder");
    assert_eq!(user.total_size + developer.total_size, 24);
    assert_eq!(user.coverage.terminal, FfiScanTerminal::Completed);
    assert_eq!(developer.coverage.terminal, FfiScanTerminal::Completed);
    assert!(developer
        .items
        .iter()
        .all(|item| !item.location_label.starts_with('/')));
    assert_eq!(std::fs::read(cache).unwrap(), b"1234567");
    assert_eq!(std::fs::read(log).unwrap(), b"12345");
    assert_eq!(std::fs::read_dir(&fixture.trash).unwrap().count(), 0);
}

#[test]
fn selected_dev_junk_review_deletes_only_explicit_selection_and_rejects_replay() {
    let fixture = Fixture::new();
    let review = fixture.scan();
    assert_eq!(review.items.len(), 2);
    assert_eq!(review.total_size, 12);
    assert!(review.cleanup_available);
    let chosen = Fixture::chosen(&review);
    let receipt = fixture.clean(&review, vec![chosen.clone()]).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert_eq!(receipt.summary.mode, FfiDeletionMode::PermanentDelete);
    assert_eq!(receipt.summary.files_deleted, 1);
    assert_eq!(receipt.summary.bytes_freed, 4);
    assert_eq!(receipt.summary.bytes_ready_to_reclaim, 0);
    assert!(!fixture.root.join(CHOSEN).exists());
    assert!(
        fixture.root.join("Developer/Xcode/DerivedData").is_dir(),
        "the category folder itself stays"
    );
    assert!(fixture.root.join(KEEP).exists());
    assert_eq!(std::fs::read_dir(&fixture.trash).unwrap().count(), 0);
    assert!(fixture.clean(&review, vec![chosen]).is_err());
}

/// Categories Swift shows as "Check first" go to the Trash; the rest are deleted at once.
#[test]
fn check_first_dev_caches_go_to_the_trash_and_safe_ones_are_deleted_at_once() {
    let fixture = Fixture::new();
    let review = fixture.scan();
    let pods = review
        .items
        .iter()
        .find(|item| item.category_id == "cocoapods")
        .unwrap()
        .candidate_id
        .clone();

    let receipt = fixture
        .clean_in_parts(&review, vec![Fixture::chosen(&review)], vec![pods])
        .unwrap();

    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert_eq!(receipt.summary.files_deleted, 2);
    assert_eq!(receipt.summary.logical_bytes_removed, 12);
    assert_eq!(receipt.summary.bytes_ready_to_reclaim, 8);
    assert!(!fixture.root.join(CHOSEN).exists());
    assert!(!fixture.root.join(KEEP).exists());
    assert_eq!(
        std::fs::read(fixture.trash.join("keep")).unwrap(),
        b"sentinel"
    );
}

#[test]
fn selected_dev_junk_reviews_survive_multiple_roots_but_rescan_invalidates_same_scope() {
    let fixture = Fixture::new();
    let old = fixture.scan();
    let fresh = fixture.scan();
    let external = fixture._temp.path().join(".npm/_cacache");
    std::fs::create_dir_all(&external).unwrap();
    std::fs::write(external.join("npm"), b"npm").unwrap();
    let authority = fixture
        .engine
        .register_selected_root(external.canonicalize().unwrap().display().to_string())
        .unwrap()
        .authority_id;
    let other = fixture
        .engine
        .scan_dev_junk_selected_root(
            authority,
            Some("npm-cache".into()),
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(other.items.len(), 1);
    assert!(fixture.clean(&old, vec![Fixture::chosen(&old)]).is_err());
    assert_eq!(
        fixture
            .clean(&fresh, vec![Fixture::chosen(&fresh)])
            .unwrap()
            .summary
            .files_deleted,
        1
    );
}

#[test]
fn selected_dev_junk_invalid_selection_and_changed_file_never_mutate() {
    let fixture = Fixture::new();
    for kind in ["empty", "forged", "duplicate", "changed"] {
        let review = fixture.scan();
        assert!(review.cleanup_available);
        let id = Fixture::chosen(&review);
        let ids = match kind {
            "empty" => vec![],
            "forged" => vec!["forged".into()],
            "duplicate" => vec![id.clone(), id],
            _ => {
                std::fs::write(fixture.root.join(CHOSEN), b"changed").unwrap();
                vec![id]
            }
        };
        assert!(fixture.clean(&review, ids).is_err(), "{kind}");
        assert!(fixture.root.join(CHOSEN).exists());
        assert_eq!(std::fs::read_dir(&fixture.trash).unwrap().count(), 0);
    }
}

#[test]
fn selected_dev_junk_read_only_root_rejects_reviewed_mutation() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let review = fixture.scan();
    std::fs::set_permissions(&fixture.root, std::fs::Permissions::from_mode(0o555)).unwrap();
    let result = fixture.clean(&review, vec![Fixture::chosen(&review)]);
    std::fs::set_permissions(&fixture.root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.is_err());
    assert!(fixture.root.join(CHOSEN).exists());
}

#[test]
fn selected_dev_junk_expired_revoked_wrong_root_and_intermediate_replacement_reject() {
    for kind in [
        "expired",
        "revoked",
        "wrong-root",
        "symlink",
        "root-replaced",
    ] {
        let fixture = Fixture::new();
        let review = fixture.scan();
        let mut authority = fixture.authority.clone();
        match kind {
            "expired" => {
                fixture
                    .engine
                    .selected_dev_junk_reviews
                    .lock()
                    .unwrap()
                    .get_mut(&review.review_id)
                    .unwrap()
                    .captured_at -= Duration::from_secs(901)
            }
            "revoked" => {
                fixture.engine.revoke_selected_root(authority.clone());
            }
            "wrong-root" => {
                authority = fixture
                    .engine
                    .register_selected_root(
                        fixture.trash.canonicalize().unwrap().display().to_string(),
                    )
                    .unwrap()
                    .authority_id;
            }
            "symlink" => {
                let source = fixture.root.join("Developer");
                let saved = fixture.root.join("Saved");
                std::fs::rename(&source, &saved).unwrap();
                std::os::unix::fs::symlink(&saved, &source).unwrap();
            }
            _ => {
                std::fs::rename(&fixture.root, fixture.root.with_file_name("OldLibrary")).unwrap();
                std::fs::create_dir(&fixture.root).unwrap();
            }
        }
        let result = {
            fixture.engine.cleanup_dev_junk_inner(
                authority,
                review.review_id.clone(),
                vec![Fixture::chosen(&review)],
                Vec::new(),
                Box::new(Quiet),
                &CancellationToken::new(),
                Some(&fixture.trash),
            )
        };
        assert!(result.is_err(), "{kind}");
        assert_eq!(std::fs::read_dir(&fixture.trash).unwrap().count(), 0);
    }
}

#[test]
fn selected_dev_junk_cancelled_scan_invalidates_prior_review_and_cancelled_cleanup_consumes() {
    let fixture = Fixture::new();
    let old = fixture.scan();
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = fixture
        .engine
        .scan_dev_junk_selected_root(fixture.authority.clone(), None, Box::new(Quiet), &token)
        .unwrap();
    assert_eq!(cancelled.coverage.terminal, FfiScanTerminal::Cancelled);
    assert!(!cancelled.cleanup_available);
    assert!(fixture.clean(&old, vec![Fixture::chosen(&old)]).is_err());
    let fresh = fixture.scan();
    let result = {
        fixture.engine.cleanup_dev_junk_inner(
            fixture.authority.clone(),
            fresh.review_id.clone(),
            fresh.items.iter().map(|i| i.candidate_id.clone()).collect(),
            Vec::new(),
            Box::new(Quiet),
            &token,
            Some(&fixture.trash),
        )
    }
    .unwrap();
    assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Cancelled);
    assert_eq!(result.not_attempted_files, Some(2));
    assert_eq!(result.summary.files_deleted, 0);
    assert!(fixture
        .clean(&fresh, vec![Fixture::chosen(&fresh)])
        .is_err());
}

#[test]
fn selected_dev_junk_actual_partial_failure_and_recovery_receipts_are_redacted() {
    use std::os::unix::fs::PermissionsExt;
    for recovery in [false, true] {
        let fixture = Fixture::new();
        let derived = fixture.root.join("Developer/Xcode/DerivedData");
        if recovery {
            // A project folder deleted part way that cannot be put back.
            std::fs::remove_file(fixture.root.join(CHOSEN)).unwrap();
            std::fs::create_dir_all(derived.join("App/Build")).unwrap();
            std::fs::write(derived.join("App/Build/a.o"), b"a").unwrap();
            std::fs::write(derived.join("App/Build/b.o"), b"b").unwrap();
        }
        let review = fixture.scan();
        if recovery {
            crate::cleaner::inject_staged_io_failure_after_first_unlink();
        } else {
            // A folder that refuses changes: nothing can be staged for deletion.
            std::fs::set_permissions(&derived, std::fs::Permissions::from_mode(0o555)).unwrap();
        }
        let result = fixture.clean(&review, vec![Fixture::chosen(&review)]);
        std::fs::set_permissions(&derived, std::fs::Permissions::from_mode(0o755)).unwrap();
        let result = result.unwrap();
        assert_eq!(result.summary.files_deleted, 0);
        if recovery {
            assert!(crate::cleaner::staged_io_failure_fired());
            assert_eq!(
                result.terminal,
                FfiSystemJunkCleanupTerminal::RecoveryRequired
            );
            assert_eq!(result.failed_files, None);
            assert_eq!(result.not_attempted_files, None);
        } else {
            assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Partial);
            assert_eq!(result.failed_files, Some(1));
            assert_eq!(
                result.summary.errors,
                vec!["A selected developer cache item could not be deleted"]
            );
            assert_eq!(std::fs::read(fixture.root.join(CHOSEN)).unwrap(), b"1234");
        }
        let debug = format!("{result:?}");
        assert!(!debug.contains(fixture.root.to_str().unwrap()));
        assert!(!debug.contains(".emerald-stage-"));
        assert!(fixture.root.join(KEEP).exists());
        assert_eq!(std::fs::read_dir(&fixture.trash).unwrap().count(), 0);
    }
}

struct StopAfterFirst(std::sync::Arc<CancellationToken>);
impl FfiProgressCallback for StopAfterFirst {
    fn on_progress(&self, info: FfiProgressInfo) {
        if info.current >= 1 {
            self.0.cancel();
        }
    }
}

#[test]
fn selected_dev_junk_stop_between_files_reports_actual_partition() {
    let fixture = Fixture::new();
    let review = fixture.scan();
    let token = std::sync::Arc::new(CancellationToken::new());
    let result = {
        fixture.engine.cleanup_dev_junk_inner(
            fixture.authority.clone(),
            review.review_id.clone(),
            review
                .items
                .iter()
                .map(|i| i.candidate_id.clone())
                .collect(),
            Vec::new(),
            Box::new(StopAfterFirst(token.clone())),
            &token,
            Some(&fixture.trash),
        )
    }
    .unwrap();
    assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Cancelled);
    assert_eq!(result.summary.files_deleted, 1);
    assert_eq!(result.not_attempted_files, Some(1));
    assert_eq!(
        [CHOSEN, KEEP]
            .iter()
            .filter(|path| fixture.root.join(path).exists())
            .count(),
        1,
        "exactly the reported partition"
    );
    assert_eq!(std::fs::read_dir(&fixture.trash).unwrap().count(), 0);
}

#[test]
fn selected_dev_junk_new_hardlink_after_review_is_not_mutable() {
    let fixture = Fixture::new();
    let review = fixture.scan();
    std::fs::hard_link(
        fixture.root.join(CHOSEN),
        fixture._temp.path().join("shared"),
    )
    .unwrap();
    assert!(fixture
        .clean(&review, vec![Fixture::chosen(&review)])
        .is_err());
    assert!(fixture.root.join(CHOSEN).exists());
}

#[test]
fn selected_dev_junk_renewed_authority_for_same_root_consumes_review() {
    let mut fixture = Fixture::new();
    let review = fixture.scan();
    fixture
        .engine
        .revoke_selected_root(fixture.authority.clone());
    fixture.authority = fixture
        .engine
        .register_selected_root(fixture.root.display().to_string())
        .unwrap()
        .authority_id;
    assert_eq!(
        fixture
            .clean(&review, vec![Fixture::chosen(&review)])
            .unwrap()
            .summary
            .files_deleted,
        1
    );
}

#[test]
fn selected_dev_junk_review_store_is_bounded_without_losing_recent_scopes() {
    let fixture = Fixture::new();
    let old = fixture.scan();
    for index in 0..16 {
        let path = fixture
            ._temp
            .path()
            .join(format!("scope-{index}/.npm/_cacache"));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("cache"), b"one").unwrap();
        let authority = fixture
            .engine
            .register_selected_root(path.canonicalize().unwrap().display().to_string())
            .unwrap()
            .authority_id;
        let review = fixture
            .engine
            .scan_dev_junk_selected_root(
                authority.clone(),
                Some("npm-cache".into()),
                Box::new(Quiet),
                &CancellationToken::new(),
            )
            .unwrap();
        assert!(review.cleanup_available);
        fixture.engine.revoke_selected_root(authority);
    }
    assert_eq!(
        fixture
            .engine
            .selected_dev_junk_reviews
            .lock()
            .unwrap()
            .len(),
        16
    );
    assert!(fixture.clean(&old, vec![Fixture::chosen(&old)]).is_err());
}

struct RevokeAfterFirst {
    engine: std::sync::Arc<EmeraldEngine>,
    authority: String,
}

/// An item names its category folder and where that folder sits; the files inside are never
/// listed, so nothing of the chosen root or of their names leaks.
#[test]
fn selected_dev_junk_items_name_the_category_folder_without_root_leakage() {
    let fixture = Fixture::new();
    for folder in ["ProjectA", "ProjectB"] {
        let parent = fixture
            .root
            .join("Developer/Xcode/DerivedData")
            .join(folder)
            .join("Build");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::write(parent.join("same.cache"), b"1234").unwrap();
    }
    let review = fixture.scan();
    let mut seen: Vec<_> = review
        .items
        .iter()
        .map(|item| {
            (
                item.display_name.as_str(),
                item.location_label.as_str(),
                item.size,
                item.file_count,
            )
        })
        .collect();
    seen.sort_unstable();
    assert_eq!(
        seen,
        [
            ("CocoaPods", "Caches", 8, 1),
            ("DerivedData", "Developer/Xcode", 12, 3)
        ]
    );
    assert!(review
        .items
        .iter()
        .all(|item| !item.location_label.contains(fixture.root.to_str().unwrap())));

    let external = fixture._temp.path().join(".npm/_cacache");
    std::fs::create_dir_all(&external).unwrap();
    std::fs::write(external.join("immediate"), b"1234").unwrap();
    let authority = fixture
        .engine
        .register_selected_root(external.canonicalize().unwrap().display().to_string())
        .unwrap()
        .authority_id;
    let review = fixture
        .engine
        .scan_dev_junk_selected_root(
            authority,
            Some("npm-cache".into()),
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(review.items.len(), 1);
    assert_eq!(review.items[0].location_label, "");
}

#[test]
fn a_member_named_with_control_characters_is_cleaned_and_never_shown() {
    let fixture = Fixture::new();
    let odd = fixture
        .root
        .join("Developer/Xcode/DerivedData/line\nreverse\u{202e}literal\\name");
    std::fs::create_dir_all(&odd).unwrap();
    std::fs::write(odd.join("escaped.cache"), b"1234").unwrap();
    let review = fixture.scan();
    assert!(review.items.iter().all(|item| {
        ![&item.display_name, &item.location_label]
            .iter()
            .any(|text| text.contains('\n') || text.contains('\u{202e}'))
    }));
    let receipt = fixture
        .clean(&review, vec![Fixture::chosen(&review)])
        .unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert_eq!(
        receipt.summary.files_deleted, 1,
        "one item, whatever its children"
    );
    assert!(!odd.exists());
    assert!(!fixture.root.join(CHOSEN).exists());
}
impl FfiProgressCallback for RevokeAfterFirst {
    fn on_progress(&self, info: FfiProgressInfo) {
        if info.current >= 1 {
            self.engine.revoke_selected_root(self.authority.clone());
        }
    }
}

#[test]
fn selected_dev_junk_authority_revoked_between_files_stops_remaining_targets() {
    let fixture = Fixture::new();
    let review = fixture.scan();
    let result = {
        fixture.engine.cleanup_dev_junk_inner(
            fixture.authority.clone(),
            review.review_id.clone(),
            review
                .items
                .iter()
                .map(|i| i.candidate_id.clone())
                .collect(),
            Vec::new(),
            Box::new(RevokeAfterFirst {
                engine: fixture.engine.clone(),
                authority: fixture.authority.clone(),
            }),
            &CancellationToken::new(),
            Some(&fixture.trash),
        )
    }
    .unwrap();
    assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Cancelled);
    assert_eq!(result.summary.files_deleted, 1);
    assert_eq!(result.not_attempted_files, Some(1));
}

#[test]
fn a_stage_left_by_an_earlier_cleanup_is_never_offered_as_a_cache() {
    let fixture = Fixture::new();
    let stage = fixture
        .root
        .join("Developer/Xcode/DerivedData/.emerald-stage-0a");
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::write(stage.join("kept"), b"retained user data").unwrap();
    let review = fixture.scan();
    let derived = review
        .items
        .iter()
        .find(|item| item.category_id == "xcode-derived-data")
        .unwrap();
    assert_eq!((derived.size, derived.file_count), (4, 1));
    fixture
        .clean(&review, vec![derived.candidate_id.clone()])
        .unwrap();
    assert_eq!(
        std::fs::read(stage.join("kept")).unwrap(),
        b"retained user data"
    );
}

#[test]
fn purge_global_dev_caches_inside_library_are_reviewed_once_and_settings_never() {
    let fixture = Fixture::new();
    for path in [
        "Caches/Homebrew/downloads/a.tar.gz",
        "Caches/com.apple.dt.Xcode/index.db",
        "Developer/Xcode/DocumentationCache/doc.bin",
        "Developer/Xcode/visionOS DeviceSupport/2.0/symbols",
        "Developer/XCTestDevices/clone/device.plist",
        "Caches/deno/deps/mod.js",
        "Application Support/Code/Cache/cache_data",
        "Application Support/Code/CachedData/v1/blob",
        "Application Support/Cursor/Cache/cache_data",
        "Caches/Zed/index",
        "Caches/ms-playwright/chromium/chrome",
        // Never offered: editor settings, Xcode archives, Docker's VM disk.
        "Application Support/Code/User/settings.json",
        "Developer/Xcode/Archives/App.xcarchive/Info.plist",
        "Containers/com.docker.docker/Data/vms/disk.raw",
    ] {
        let path = fixture.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"12345").unwrap();
    }
    let developer = fixture.scan();
    let mut categories: Vec<_> = developer
        .items
        .iter()
        .map(|item| item.category_id.as_str())
        .collect();
    categories.sort_unstable();
    categories.dedup();
    assert_eq!(
        categories,
        [
            "cocoapods",
            "cursor-cache",
            "deno-cache",
            "homebrew-cache",
            "playwright-browsers",
            "vscode-cache",
            "xcode-caches",
            "xcode-derived-data",
            "xcode-device-support",
            "xcode-documentation-cache",
            "xcode-test-devices",
            "zed-cache",
        ]
    );
    // System Junk leaves every Dev Junk location to Dev Junk (old files, past its fresh-cache guard).
    crate::scanner::system_junk::age_tree_for_tests(&fixture.root);
    let user = fixture
        .engine
        .scan_system_junk_selected_root(
            fixture.authority.clone(),
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(user.items.iter().all(|item| ![
        "Homebrew",
        "com.apple.dt.Xcode",
        "deno",
        "Zed",
        "ms-playwright"
    ]
    .contains(&item.owner_folder.as_str())));
    // Cleaning everything offered leaves settings, archives and the VM disk.
    let developer = fixture.scan();
    fixture
        .clean(
            &developer,
            developer
                .items
                .iter()
                .map(|item| item.candidate_id.clone())
                .collect(),
        )
        .unwrap();
    for kept in [
        "Application Support/Code/User/settings.json",
        "Developer/Xcode/Archives/App.xcarchive/Info.plist",
        "Containers/com.docker.docker/Data/vms/disk.raw",
    ] {
        assert!(fixture.root.join(kept).exists(), "{kept}");
    }
    assert!(!fixture.root.join("Caches/Homebrew/downloads").exists());
}

#[test]
fn journal_and_lock_files_of_open_caches_stay_when_their_folder_is_cleaned() {
    let fixture = Fixture::new();
    let xcode = fixture.root.join("Caches/com.apple.dt.Xcode");
    std::fs::create_dir_all(&xcode).unwrap();
    for name in [
        "Cache.db",
        "Cache.db-wal",
        "Cache.db-shm",
        "Cache.db-journal",
        "build.lock",
        "LOCK",
        ".lock",
    ] {
        std::fs::write(xcode.join(name), b"12345").unwrap();
    }
    let review = fixture.scan();
    let item = review
        .items
        .iter()
        .find(|item| item.category_id == "xcode-caches")
        .unwrap();
    assert_eq!((item.size, item.file_count, item.kept_count), (5, 1, 6));
    fixture
        .clean(&review, vec![item.candidate_id.clone()])
        .unwrap();
    assert!(!xcode.join("Cache.db").exists());
    for name in [
        "Cache.db-wal",
        "Cache.db-shm",
        "Cache.db-journal",
        "build.lock",
        "LOCK",
        ".lock",
    ] {
        assert!(xcode.join(name).exists(), "{name}");
    }
}

#[test]
fn system_junk_items_name_the_folder_that_owns_them_without_exposing_full_paths() {
    let fixture = Fixture::new();
    for path in [
        "Caches/com.spotify.client/Data/a.cache",
        "Caches/com.spotify.client/b.cache",
        "Caches/loose.cache",
        "Logs/com.example.App/run.log",
    ] {
        let path = fixture.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"12345").unwrap();
        // Older than the recent-cache guard, which keeps fresh cache files out.
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000))
            .unwrap();
    }
    let review = fixture
        .engine
        .scan_system_junk_selected_root(
            fixture.authority.clone(),
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    let mut seen: Vec<_> = review
        .items
        .iter()
        .map(|item| {
            (
                item.display_name.clone(),
                item.owner_folder.clone(),
                item.relative_location.clone(),
            )
        })
        .collect();
    seen.sort();
    // One item per app folder (its contents) and one for the loose files in Caches.
    assert_eq!(
        seen,
        [
            ("Caches".into(), "".into(), "Caches".into()),
            (
                "com.example.App".into(),
                "com.example.App".into(),
                "Logs/com.example.App".into()
            ),
            (
                "com.spotify.client".into(),
                "com.spotify.client".into(),
                "Caches/com.spotify.client".into()
            ),
        ]
    );
    let spotify = review
        .items
        .iter()
        .find(|item| item.owner_folder == "com.spotify.client")
        .unwrap();
    assert_eq!(
        (spotify.size, spotify.file_count, spotify.kept_count),
        (10, 2, 0)
    );
    assert!(review
        .items
        .iter()
        .all(|item| !item.display_name.contains(&*fixture.root.to_string_lossy())));
}

/// A cache item that changed after the walk leaves its folder; the rest of that folder and the
/// other folders stay selectable, and the review keeps cleanup authority for them.
#[test]
fn a_changed_dev_cache_item_leaves_its_folder_and_the_rest_stay_actionable() {
    let f = Fixture::new();
    let other = f.root.join("Caches/CocoaPods/other");
    std::fs::write(&other, b"12").unwrap();
    let changed = f.root.join(KEEP);

    let review = f
        .engine
        .scan_dev_junk_inner(
            &f.authority,
            None,
            Box::new(Quiet),
            &CancellationToken::new(),
            || std::fs::write(&changed, b"sentinel grew").unwrap(),
        )
        .unwrap();

    let pods = review
        .items
        .iter()
        .find(|item| item.category_id == "cocoapods")
        .unwrap();
    assert_eq!((pods.size, pods.file_count), (2, 1));
    assert!(review.cleanup_available);
    assert_eq!(review.coverage.terminal, FfiScanTerminal::Partial);
    assert!(review
        .coverage
        .issue_reasons
        .contains(&FfiScanIssueReason::IdentityChanged));
    f.clean(&review, vec![pods.candidate_id.clone()]).unwrap();
    assert!(!other.exists());
    assert_eq!(std::fs::read(&changed).unwrap(), b"sentinel grew");
}
