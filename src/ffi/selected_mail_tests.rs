#![cfg(test)]

use super::*;

struct Quiet;

struct ChangeAdmissionDuringProgress {
    after: u64,
    change: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
impl FfiProgressCallback for ChangeAdmissionDuringProgress {
    fn on_progress(&self, info: FfiProgressInfo) {
        if info.current == self.after {
            if let Some(change) = self.change.lock().unwrap().take() {
                change();
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn selected_mail_package_callback_stops_before_ownership_and_preserves_actual_receipts() {
    for after in [0, 1] {
        for ancestor in ["above Library", "Library", "Mail Downloads", "nested"] {
            assert_progress_admission_stops(after, Some(ancestor));
        }
    }
}

#[test]
fn selected_mail_hardlink_callback_stops_before_ownership_and_preserves_actual_receipts() {
    for after in [0, 1] {
        assert_progress_admission_stops(after, None);
    }
}

fn assert_progress_admission_stops(after: u64, package_ancestor: Option<&str>) {
    let f = Fixture::new();
    let parent = f.root.join("Mail Downloads/nested");
    std::fs::create_dir(&parent).unwrap();
    for name in ["first.pdf", "second.pdf", "third.pdf"] {
        std::fs::File::create(parent.join(name))
            .unwrap()
            .set_len(1_048_576)
            .unwrap();
    }
    let review = f.scan();
    let names = ["first.pdf", "second.pdf", "third.pdf"];
    let ids = names
        .iter()
        .map(|name| {
            review
                .items
                .iter()
                .find(|item| item.display_name == *name)
                .unwrap()
                .candidate_id
                .clone()
        })
        .collect();
    let pending = parent.join(names[after as usize]);
    let link = f._temp.path().join("shared-copy");
    let package = package_ancestor.map(|ancestor| match ancestor {
        "above Library" => f.root.parent().unwrap().to_owned(),
        "Library" => f.root.clone(),
        "Mail Downloads" => f.root.join(ancestor),
        _ => parent.clone(),
    });
    let result = {
        f.engine.cleanup_mail_inner(
            f.authority.clone(),
            review.review_id.clone(),
            ids,
            Box::new(ChangeAdmissionDuringProgress {
                after,
                change: std::sync::Mutex::new(Some(Box::new(move || {
                    if let Some(package) = package {
                        #[cfg(target_os = "macos")]
                        crate::scanner::selected_mail::tests::mark_package(&package);
                    } else {
                        std::fs::hard_link(&pending, &link).unwrap();
                    }
                }))),
            }),
            &CancellationToken::new(),
            Some(&f.trash),
        )
    }
    .unwrap();
    assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Partial);
    assert_eq!(result.summary.files_deleted, after);
    assert_eq!(result.summary.logical_bytes_removed, after * 1_048_576);
    assert_eq!(result.failed_files, Some(1));
    assert_eq!(result.not_attempted_files, Some(2 - after));
    assert_eq!(std::fs::read_dir(&f.trash).unwrap().count(), after as usize);
    for (index, name) in names.iter().enumerate() {
        assert_eq!(parent.join(name).exists(), index >= after as usize);
    }
    assert!(!format!("{result:?}").contains(f.root.to_str().unwrap()));
    f.assert_original();
}

#[cfg(target_os = "macos")]
#[test]
fn selected_mail_package_marked_after_review_cannot_mutate_descendants() {
    for target in ["above Library", "Library", "Mail Downloads", "nested"] {
        let f = Fixture::new();
        let folder = f.root.join("Mail Downloads/nested");
        std::fs::create_dir(&folder).unwrap();
        std::fs::rename(
            f.root.join("Mail Downloads/chosen.pdf"),
            folder.join("chosen.pdf"),
        )
        .unwrap();
        let review = f.scan();
        assert!(review.cleanup_available);
        let package = match target {
            "above Library" => f.root.parent().unwrap().to_owned(),
            "Library" => f.root.clone(),
            "Mail Downloads" => f.root.join(target),
            _ => folder.clone(),
        };
        crate::scanner::selected_mail::tests::mark_package(&package);
        let result = f.clean(&review, vec![Fixture::chosen(&review)]);
        assert!(result.is_err(), "{target}");
        assert!(folder.join("chosen.pdf").exists());
        assert_eq!(std::fs::read_dir(&f.trash).unwrap().count(), 0);
    }
}
impl FfiProgressCallback for Quiet {
    fn on_progress(&self, _: FfiProgressInfo) {}
}

struct Fixture {
    _temp: crate::scanner::selected_mail::tests::QuietTempDir,
    engine: std::sync::Arc<EmeraldEngine>,
    authority: String,
    root: PathBuf,
    trash: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let temp = crate::scanner::selected_mail::tests::quiet_tempdir();
        let root = temp.path().join("Library");
        std::fs::create_dir_all(root.join("Mail Downloads")).unwrap();
        for name in ["chosen.pdf", "keep.pdf"] {
            std::fs::File::create(root.join("Mail Downloads").join(name))
                .unwrap()
                .set_len(1_048_576)
                .unwrap();
        }
        let original = root.join("Mail/V10/account/box.mbox/Attachments");
        std::fs::create_dir_all(&original).unwrap();
        std::fs::write(original.join("original.pdf"), b"original sentinel").unwrap();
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
    fn scan(&self) -> FfiSelectedMailReview {
        self.engine
            .scan_mail_selected_root(
                self.authority.clone(),
                FfiMailScanScope::Library,
                1,
                Box::new(Quiet),
                &CancellationToken::new(),
            )
            .unwrap()
    }
    fn chosen(review: &FfiSelectedMailReview) -> String {
        review
            .items
            .iter()
            .find(|i| i.display_name == "chosen.pdf")
            .expect("chosen copy published")
            .candidate_id
            .clone()
    }
    fn clean(
        &self,
        review: &FfiSelectedMailReview,
        ids: Vec<String>,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        {
            self.engine.cleanup_mail_inner(
                self.authority.clone(),
                review.review_id.clone(),
                ids,
                Box::new(Quiet),
                &CancellationToken::new(),
                Some(&self.trash),
            )
        }
    }
    fn assert_original(&self) {
        assert_eq!(
            std::fs::read(
                self.root
                    .join("Mail/V10/account/box.mbox/Attachments/original.pdf")
            )
            .unwrap(),
            b"original sentinel"
        );
    }
}

#[test]
fn selected_mail_review_moves_explicit_copy_preserves_unselected_original_and_rejects_replay() {
    let f = Fixture::new();
    let review = f.scan();
    assert_eq!(review.items.len(), 2);
    assert_eq!(review.total_size, 2_097_152);
    assert!(review.cleanup_available);
    assert_eq!(review.locations[0].state, FfiMailLocationState::Scanned);
    assert_eq!(review.locations[1].state, FfiMailLocationState::Missing);
    assert_eq!(review.items[0].location_label, "Mail Downloads");
    assert_eq!(review.items[0].source_id, "mail-downloads");
    assert!(review.items[0].modified_at_unix.is_some());
    let id = Fixture::chosen(&review);
    let receipt = f.clean(&review, vec![id.clone()]).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert_eq!(receipt.summary.files_deleted, 1);
    assert_eq!(receipt.summary.bytes_freed, 1_048_576);
    assert!(!f.root.join("Mail Downloads/chosen.pdf").exists());
    assert!(f.root.join("Mail Downloads/keep.pdf").exists());
    assert_eq!(std::fs::read_dir(&f.trash).unwrap().count(), 1);
    f.assert_original();
    assert!(f.clean(&review, vec![id]).is_err());
}

#[test]
fn selected_mail_rejects_invalid_selection_and_changed_identity_without_mutation() {
    for kind in [
        "empty",
        "forged",
        "duplicate",
        "changed",
        "hardlink",
        "expired",
        "wrong-review",
        "revoked",
        "wrong-root",
        "symlink",
        "root-replaced",
        "read-only",
    ] {
        use std::os::unix::fs::PermissionsExt;
        let mut f = Fixture::new();
        let mut review = f.scan();
        assert!(review.cleanup_available, "{kind}");
        let id = Fixture::chosen(&review);
        let mut ids = vec![id.clone()];
        match kind {
            "empty" => ids.clear(),
            "forged" => ids = vec!["forged".into()],
            "duplicate" => ids.push(id),
            "changed" => {
                std::fs::write(f.root.join("Mail Downloads/chosen.pdf"), b"edited").unwrap()
            }
            "hardlink" => std::fs::hard_link(
                f.root.join("Mail Downloads/chosen.pdf"),
                f._temp.path().join("shared"),
            )
            .unwrap(),
            "expired" => {
                f.engine
                    .selected_mail_reviews
                    .lock()
                    .unwrap()
                    .get_mut(&review.review_id)
                    .unwrap()
                    .captured_at -= Duration::from_secs(901)
            }
            "wrong-review" => review.review_id = "forged".into(),
            "revoked" => {
                f.engine.revoke_selected_root(f.authority.clone());
            }
            "wrong-root" => {
                f.authority = f
                    .engine
                    .register_selected_root(f.trash.canonicalize().unwrap().display().to_string())
                    .unwrap()
                    .authority_id
            }
            "symlink" => {
                let old = f.root.join("Saved");
                std::fs::rename(f.root.join("Mail Downloads"), &old).unwrap();
                std::os::unix::fs::symlink(old, f.root.join("Mail Downloads")).unwrap();
            }
            "root-replaced" => {
                std::fs::rename(&f.root, f.root.with_file_name("OldLibrary")).unwrap();
                std::fs::create_dir(&f.root).unwrap();
            }
            "read-only" => {
                std::fs::set_permissions(&f.root, std::fs::Permissions::from_mode(0o555)).unwrap()
            }
            _ => unreachable!(),
        }
        let result = f.clean(&review, ids);
        if kind == "read-only" {
            std::fs::set_permissions(&f.root, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(result.is_err(), "{kind}");
        assert_eq!(std::fs::read_dir(&f.trash).unwrap().count(), 0, "{kind}");
    }
}

#[test]
fn selected_mail_rescan_invalidates_old_review_but_independent_root_and_renewed_authority_work() {
    let mut f = Fixture::new();
    let old = f.scan();
    let fresh = f.scan();
    let other = Fixture::new();
    let authority = f
        .engine
        .register_selected_root(other.root.display().to_string())
        .unwrap()
        .authority_id;
    let independent = f
        .engine
        .scan_mail_selected_root(
            authority,
            FfiMailScanScope::Library,
            1,
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(independent.cleanup_available);
    assert!(f.clean(&old, vec![Fixture::chosen(&old)]).is_err());
    f.engine.revoke_selected_root(f.authority.clone());
    f.authority = f
        .engine
        .register_selected_root(f.root.display().to_string())
        .unwrap()
        .authority_id;
    assert_eq!(
        f.clean(&fresh, vec![Fixture::chosen(&fresh)])
            .unwrap()
            .summary
            .files_deleted,
        1
    );
}

#[test]
fn selected_mail_cancelled_scan_invalidates_and_cancelled_cleanup_consumes_review() {
    let f = Fixture::new();
    let old = f.scan();
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = f
        .engine
        .scan_mail_selected_root(
            f.authority.clone(),
            FfiMailScanScope::Library,
            1,
            Box::new(Quiet),
            &token,
        )
        .unwrap();
    assert_eq!(cancelled.coverage.terminal, FfiScanTerminal::Cancelled);
    assert!(!cancelled.cleanup_available);
    assert!(f.clean(&old, vec![Fixture::chosen(&old)]).is_err());
    let review = f.scan();
    let result = {
        f.engine.cleanup_mail_inner(
            f.authority.clone(),
            review.review_id.clone(),
            review
                .items
                .iter()
                .map(|i| i.candidate_id.clone())
                .collect(),
            Box::new(Quiet),
            &token,
            Some(&f.trash),
        )
    }
    .unwrap();
    assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Cancelled);
    assert_eq!(result.not_attempted_files, Some(2));
    assert_eq!(result.summary.files_deleted, 0);
    assert!(f.clean(&review, vec![Fixture::chosen(&review)]).is_err());
}

#[test]
fn selected_mail_actual_failure_and_recovery_receipts_do_not_leak_paths() {
    for recovery in [false, true] {
        let f = Fixture::new();
        let review = f.scan();
        let source = f.root.join("Mail Downloads/chosen.pdf");
        if recovery {
            crate::cleaner::install_object_stage_test_hook(
                crate::cleaner::ObjectStageTestPoint::BeforeTrashCommit,
                move || std::fs::write(&source, b"replacement").unwrap(),
            );
        }
        crate::cleaner::install_trash_executor_hook(|_| Err("private fixture failure".into()));
        let result = f.clean(&review, vec![Fixture::chosen(&review)]).unwrap();
        assert_eq!(result.summary.files_deleted, 0);
        assert_eq!(
            result.terminal,
            if recovery {
                FfiSystemJunkCleanupTerminal::RecoveryRequired
            } else {
                FfiSystemJunkCleanupTerminal::Partial
            }
        );
        assert_eq!(result.failed_files, if recovery { None } else { Some(1) });
        if recovery {
            assert_eq!(result.not_attempted_files, None);
        }
        assert!(!format!("{result:?}").contains("private fixture failure"));
        assert!(!format!("{result:?}").contains(f.root.to_str().unwrap()));
        f.assert_original();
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
fn selected_mail_stop_reports_actual_partition() {
    let f = Fixture::new();
    let review = f.scan();
    let token = std::sync::Arc::new(CancellationToken::new());
    let result = {
        f.engine.cleanup_mail_inner(
            f.authority.clone(),
            review.review_id.clone(),
            review
                .items
                .iter()
                .map(|i| i.candidate_id.clone())
                .collect(),
            Box::new(StopAfterFirst(token.clone())),
            &token,
            Some(&f.trash),
        )
    }
    .unwrap();
    assert_eq!(result.terminal, FfiSystemJunkCleanupTerminal::Cancelled);
    assert_eq!(result.summary.files_deleted, 1);
    assert_eq!(result.not_attempted_files, Some(1));
    assert_eq!(std::fs::read_dir(&f.trash).unwrap().count(), 1);
    f.assert_original();
}

#[test]
fn selected_mail_permission_coverage_and_read_only_scan_are_truthful() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let container = f.root.join("Containers");
    std::fs::create_dir(&container).unwrap();
    std::fs::set_permissions(&container, std::fs::Permissions::from_mode(0o000)).unwrap();
    let review = f.scan();
    std::fs::set_permissions(&container, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(review.coverage.terminal, FfiScanTerminal::Partial);
    assert_eq!(review.locations[1].state, FfiMailLocationState::Unavailable);
    assert!(review.cleanup_available);
    std::fs::set_permissions(&f.root, std::fs::Permissions::from_mode(0o555)).unwrap();
    let readonly = f.scan();
    std::fs::set_permissions(&f.root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(readonly.items.len(), 2);
    assert!(!readonly.cleanup_available);
    assert!(f
        .clean(&readonly, vec![Fixture::chosen(&readonly)])
        .is_err());
}

thread_local! {
    static BEFORE_PUBLICATION: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = std::cell::RefCell::new(None);
}
pub(super) fn before_publication() {
    let hook = BEFORE_PUBLICATION.with(|slot| slot.borrow_mut().take());
    if let Some(hook) = hook {
        hook();
    }
}

#[test]
fn selected_mail_new_scan_invalidates_in_flight_review() {
    let f = Fixture::new();
    let engine = f.engine.clone();
    let authority = f.authority.clone();
    let fresh = std::sync::Arc::new(Mutex::new(None));
    let captured = fresh.clone();
    BEFORE_PUBLICATION.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            *captured.lock().unwrap() = Some(
                engine
                    .scan_mail_selected_root(
                        authority,
                        FfiMailScanScope::Library,
                        1,
                        Box::new(Quiet),
                        &CancellationToken::new(),
                    )
                    .unwrap(),
            );
        }))
    });
    let old = f.scan();
    assert!(!old.cleanup_available);
    let fresh = fresh
        .lock()
        .unwrap()
        .take()
        .expect("second scan ran during first scan");
    assert!(fresh.cleanup_available);
    assert!(f.clean(&old, vec![Fixture::chosen(&old)]).is_err());
    assert_eq!(
        f.clean(&fresh, vec![Fixture::chosen(&fresh)])
            .unwrap()
            .summary
            .files_deleted,
        1
    );
}

#[test]
fn selected_mail_revocation_at_publication_disables_cleanup() {
    let f = Fixture::new();
    let engine = f.engine.clone();
    let authority = f.authority.clone();
    BEFORE_PUBLICATION.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            engine.revoke_selected_root(authority);
        }))
    });
    let review = f.scan();
    assert!(!review.cleanup_available);
    assert_eq!(review.coverage.terminal, FfiScanTerminal::Partial);
    assert!(review
        .coverage
        .issue_reasons
        .contains(&FfiScanIssueReason::IdentityChanged));
    assert!(f.clean(&review, vec![Fixture::chosen(&review)]).is_err());
    assert_eq!(std::fs::read_dir(&f.trash).unwrap().count(), 0);
}

#[test]
fn selected_mail_direct_root_scope_and_bounded_review_store() {
    let f = Fixture::new();
    let old = f.scan();
    let mut roots = Vec::new();
    for _ in 0..16 {
        let other = Fixture::new();
        let authority = f
            .engine
            .register_selected_root(other.root.join("Mail Downloads").display().to_string())
            .unwrap()
            .authority_id;
        let review = f
            .engine
            .scan_mail_selected_root(
                authority,
                FfiMailScanScope::Downloads,
                1,
                Box::new(Quiet),
                &CancellationToken::new(),
            )
            .unwrap();
        assert!(review.cleanup_available);
        assert_eq!(review.locations.len(), 1);
        assert_eq!(review.locations[0].relative_path, "");
        assert_eq!(review.items[0].location_label, "");
        roots.push(other);
    }
    assert_eq!(f.engine.selected_mail_reviews.lock().unwrap().len(), 16);
    assert!(f.clean(&old, vec![Fixture::chosen(&old)]).is_err());
}

#[test]
fn selected_mail_partial_limit_retains_verified_candidates() {
    let f = Fixture::new();
    for index in 0..2000 {
        std::fs::File::create(f.root.join("Mail Downloads").join(format!("{index}.pdf")))
            .unwrap()
            .set_len(1_048_576)
            .unwrap();
    }
    let review = f.scan();
    assert_eq!(review.items.len(), 2000);
    assert_eq!(review.coverage.terminal, FfiScanTerminal::Partial);
    assert!(review
        .coverage
        .issue_reasons
        .contains(&FfiScanIssueReason::FindingLimitExceeded));
    assert_eq!(review.locations[0].state, FfiMailLocationState::Partial);
    assert_eq!(review.locations[1].state, FfiMailLocationState::Pending);
    assert!(review.cleanup_available);
    assert_eq!(
        f.clean(&review, vec![review.items[0].candidate_id.clone()])
            .unwrap()
            .summary
            .files_deleted,
        1
    );
}
