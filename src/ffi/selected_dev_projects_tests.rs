#![cfg(test)]

use super::*;
use crate::cleaner::{install_object_stage_test_hook, ObjectStageTestPoint};
use crate::ffi::types::{FfiDevProjectRefusal, FfiDevProjectReview};
use std::fs;

struct Quiet;
impl FfiProgressCallback for Quiet {
    fn on_progress(&self, _: FfiProgressInfo) {}
}

struct Fixture {
    _temp: tempfile::TempDir,
    engine: std::sync::Arc<EmeraldEngine>,
    authority: String,
    root: PathBuf,
    trash: PathBuf,
}

impl Fixture {
    /// `web` (Node) and `cli` (Rust) projects under a chosen `Projects` folder.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Projects");
        for (path, bytes) in [
            ("web/package.json", &b"{}"[..]),
            ("web/src/index.js", b"source"),
            ("web/node_modules/pkg/index.js", b"12345"),
            ("web/.next/cache.bin", b"12"),
            ("cli/Cargo.toml", b"[package]"),
            ("cli/src/main.rs", b"fn main() {}"),
            ("cli/target/debug/app", b"123"),
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        let trash = temp.path().join("FixtureTrash");
        fs::create_dir(&trash).unwrap();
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

    fn review(&self, paths: &[&str]) -> FfiDevProjectReview {
        self.engine
            .review_dev_project_artifacts_selected_root(
                self.authority.clone(),
                paths.iter().map(|path| path.to_string()).collect(),
                Box::new(Quiet),
                &CancellationToken::new(),
            )
            .unwrap()
    }

    /// Confirms `ids` for the Trash, as Swift does for "Check first" folders.
    fn clean(
        &self,
        review: &FfiDevProjectReview,
        ids: Vec<String>,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        self.confirm(review, Vec::new(), ids)
    }

    /// Confirms `ids` for deleting at once, as Swift does for "Safe to clean" folders.
    fn delete(
        &self,
        review: &FfiDevProjectReview,
        ids: Vec<String>,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        self.confirm(review, ids, Vec::new())
    }

    fn confirm(
        &self,
        review: &FfiDevProjectReview,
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

    fn trashed(&self) -> usize {
        fs::read_dir(&self.trash).unwrap().count()
    }
}

fn id(review: &FfiDevProjectReview, index: usize) -> String {
    review.entries[index].candidate_id.clone().unwrap()
}

fn refusals(review: &FfiDevProjectReview) -> Vec<Option<FfiDevProjectRefusal>> {
    review.entries.iter().map(|entry| entry.refusal).collect()
}

#[test]
fn reviewed_project_artifacts_move_only_the_confirmed_folder() {
    let fixture = Fixture::new();
    let review = fixture.review(&["web/node_modules", "cli/target"]);
    assert_eq!(refusals(&review), vec![None, None]);
    assert!(review.cleanup_available);
    assert_eq!(review.entries[0].logical_size, 5);
    assert_eq!(review.entries[1].logical_size, 3);

    let receipt = fixture.clean(&review, vec![id(&review, 0)]).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert_eq!(receipt.summary.files_deleted, 1);
    assert!(!fixture.root.join("web/node_modules").exists());
    assert!(fixture.trash.join("node_modules/pkg/index.js").exists());
    assert!(fixture.root.join("web/package.json").exists());
    assert!(fixture.root.join("web/src/index.js").exists());
    assert!(fixture.root.join("cli/target/debug/app").exists());
    // The review is consumed: a second confirmation cannot replay it.
    assert!(fixture.clean(&review, vec![id(&review, 1)]).is_err());
    assert!(fixture.root.join("cli/target").exists());
}

/// Build output comes back: a "Safe to clean" folder is deleted at once, never parked in the Trash.
#[test]
fn safe_project_build_folders_are_deleted_at_once() {
    let fixture = Fixture::new();
    let review = fixture.review(&["web/node_modules", "cli/target"]);
    assert_eq!(refusals(&review), vec![None, None]);
    assert!(review.entries.iter().all(|entry| entry.deletes_at_once));

    let receipt = fixture.delete(&review, vec![id(&review, 0)]).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert_eq!(receipt.summary.files_deleted, 1);
    assert!(!fixture.root.join("web/node_modules").exists());
    assert_eq!(fixture.trashed(), 0);
    assert!(fixture.root.join("web/package.json").exists());
    assert!(fixture.root.join("cli/target/debug/app").exists());
}

#[test]
fn roots_sources_and_escaping_paths_are_never_admitted() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.join("web/.git")).unwrap();
    let outside = fixture.root.parent().unwrap().join("outside/target");
    fs::create_dir_all(&outside).unwrap();
    let review = fixture.review(&[
        "",
        "web",
        "web/src",
        "web/.git",
        "web/node_modules/pkg",
        "web/../cli/target",
        "../outside/target",
        outside.to_str().unwrap(),
        "./web/node_modules",
    ]);
    assert!(review
        .entries
        .iter()
        .all(|entry| entry.candidate_id.is_none()
            && entry.refusal == Some(FfiDevProjectRefusal::NotAllowed)));
    assert!(!review.cleanup_available);
    assert_eq!(fixture.trashed(), 0);
}

#[test]
fn generic_folder_names_need_their_project_marker() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.join("notes/target")).unwrap();
    fs::create_dir_all(fixture.root.join("notes/build")).unwrap();
    fs::write(fixture.root.join("notes/target/draft.txt"), b"mine").unwrap();
    let review = fixture.review(&["notes/target", "notes/build"]);
    assert_eq!(
        refusals(&review),
        vec![Some(FfiDevProjectRefusal::NotAllowed); 2]
    );
}

#[test]
fn folders_holding_state_secrets_or_repositories_are_protected() {
    let fixture = Fixture::new();
    for (path, bytes) in [
        ("infra/main.tf", &b"terraform {}"[..]),
        ("infra/.terraform/terraform.tfstate", b"{}"),
        ("app/package.json", b"{}"),
        ("app/node_modules/.env", b"TOKEN=1"),
        ("cli/target/vendored/.git/HEAD", b"ref"),
    ] {
        let path = fixture.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let review = fixture.review(&["infra/.terraform", "app/node_modules", "cli/target"]);
    assert_eq!(
        refusals(&review),
        vec![Some(FfiDevProjectRefusal::Protected); 3]
    );
    assert!(!review.cleanup_available);
}

#[test]
fn linked_artifacts_and_linked_projects_are_refused() {
    let fixture = Fixture::new();
    let elsewhere = fixture.root.parent().unwrap().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::remove_dir_all(fixture.root.join("web/.next")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, fixture.root.join("web/.next")).unwrap();
    std::os::unix::fs::symlink(fixture.root.join("web"), fixture.root.join("linked")).unwrap();
    let review = fixture.review(&["web/.next", "linked/node_modules"]);
    assert_eq!(
        refusals(&review),
        vec![Some(FfiDevProjectRefusal::Changed); 2]
    );
}

#[test]
fn git_lock_blocks_review_and_a_lock_taken_after_review_blocks_execution() {
    let fixture = Fixture::new();
    // A monorepo-level repository inside the chosen folder.
    fs::create_dir_all(fixture.root.join(".git")).unwrap();
    fs::write(fixture.root.join(".git/index.lock"), b"").unwrap();
    let review = fixture.review(&["web/node_modules"]);
    assert_eq!(refusals(&review), vec![Some(FfiDevProjectRefusal::InUse)]);

    fs::remove_file(fixture.root.join(".git/index.lock")).unwrap();
    let review = fixture.review(&["web/node_modules"]);
    assert_eq!(refusals(&review), vec![None]);
    fs::write(fixture.root.join(".git/index.lock"), b"").unwrap();
    let receipt = fixture.clean(&review, vec![id(&review, 0)]).unwrap();
    assert_ne!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert_eq!(receipt.summary.files_deleted, 0);
    assert!(fixture.root.join("web/node_modules/pkg/index.js").exists());
    assert_eq!(fixture.trashed(), 0);
}

#[test]
fn a_folder_that_changes_or_is_replaced_after_review_is_not_moved() {
    let fixture = Fixture::new();
    // A top-level change alters the folder's own identity: refused before execution.
    let review = fixture.review(&["web/node_modules"]);
    fs::write(fixture.root.join("web/node_modules/new.js"), b"added").unwrap();
    assert!(fixture.clean(&review, vec![id(&review, 0)]).is_err());
    assert!(fixture.root.join("web/node_modules/new.js").exists());
    // A nested change only shows in the tree: refused before anything is staged.
    let review = fixture.review(&["web/node_modules"]);
    fs::write(
        fixture.root.join("web/node_modules/pkg/index.js"),
        b"rewritten",
    )
    .unwrap();
    let receipt = fixture.clean(&review, vec![id(&review, 0)]).unwrap();
    assert_ne!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert_eq!(receipt.summary.files_deleted, 0);
    assert!(fixture.root.join("web/node_modules/pkg/index.js").exists());

    let review = fixture.review(&["cli/target"]);
    fs::rename(
        fixture.root.join("cli/target"),
        fixture.root.join("cli/kept"),
    )
    .unwrap();
    fs::create_dir(fixture.root.join("cli/target")).unwrap();
    assert!(fixture.clean(&review, vec![id(&review, 0)]).is_err());
    assert!(fixture.root.join("cli/kept/debug/app").exists());
    assert_eq!(fixture.trashed(), 0);
}

/// Deleting at once has no Trash to undo it, so a change after the review stops it the same way.
#[test]
fn a_folder_that_changes_after_review_is_not_deleted_at_once() {
    let fixture = Fixture::new();
    let review = fixture.review(&["web/node_modules"]);
    assert!(review.entries[0].deletes_at_once);
    fs::write(
        fixture.root.join("web/node_modules/pkg/index.js"),
        b"rewritten",
    )
    .unwrap();
    let receipt = fixture.delete(&review, vec![id(&review, 0)]).unwrap();
    assert_ne!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert_eq!(receipt.summary.files_deleted, 0);
    assert_eq!(
        fs::read(fixture.root.join("web/node_modules/pkg/index.js")).unwrap(),
        b"rewritten"
    );
}

#[test]
fn a_newer_review_or_revoked_folder_invalidates_the_old_confirmation() {
    let fixture = Fixture::new();
    let old = fixture.review(&["web/node_modules"]);
    let fresh = fixture.review(&["web/node_modules"]);
    assert!(fixture.clean(&old, vec![id(&old, 0)]).is_err());
    assert!(fixture
        .engine
        .revoke_selected_root(fixture.authority.clone()));
    assert!(fixture.clean(&fresh, vec![id(&fresh, 0)]).is_err());
    assert!(fixture.root.join("web/node_modules").exists());
    assert_eq!(fixture.trashed(), 0);
}

#[test]
fn a_folder_inside_another_requested_folder_is_refused() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.root.join("web/node_modules/.vite")).unwrap();
    let review = fixture.review(&["web/node_modules/.vite", "web/node_modules"]);
    assert_eq!(
        refusals(&review),
        vec![Some(FfiDevProjectRefusal::NotAllowed), None]
    );
}

#[test]
fn one_failing_folder_leaves_an_honest_partial_receipt() {
    let fixture = Fixture::new();
    let review = fixture.review(&["web/node_modules", "cli/target"]);
    fs::create_dir_all(fixture.root.join("cli/.git")).unwrap();
    fs::write(fixture.root.join("cli/.git/index.lock"), b"").unwrap();
    let receipt = fixture
        .clean(&review, vec![id(&review, 0), id(&review, 1)])
        .unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Partial);
    assert!(fixture.root.join("cli/target/debug/app").exists());
    let moved = u64::from(!fixture.root.join("web/node_modules").exists());
    assert_eq!(receipt.summary.files_deleted, moved);
    assert_eq!(fixture.trashed() as u64, moved);
}

struct FailSecondForSpace;
impl FfiProgressCallback for FailSecondForSpace {
    fn on_progress(&self, progress: FfiProgressInfo) {
        if progress.current == 1 {
            crate::cleaner::install_typed_trash_executor_hook(|_| {
                Err(CleanError::TrashInsufficientSpace)
            });
        }
    }
}

/// A full Trash stops the moves with its own reason; what moved and what stayed are exact.
#[test]
fn a_full_trash_leaves_an_exact_partial_receipt_with_the_space_reason() {
    let fixture = Fixture::new();
    let folders = ["web/node_modules", "cli/target", "web/.next"];
    let review = fixture.review(&folders);
    assert_eq!(refusals(&review), vec![None, None, None]);
    let receipt = {
        fixture.engine.cleanup_dev_junk_inner(
            fixture.authority.clone(),
            review.review_id.clone(),
            Vec::new(),
            (0..folders.len()).map(|index| id(&review, index)).collect(),
            Box::new(FailSecondForSpace),
            &CancellationToken::new(),
            Some(&fixture.trash),
        )
    }
    .unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Partial);
    assert_eq!(
        receipt.failure_reason,
        Some(FfiSystemJunkCleanupFailureReason::InsufficientSpace)
    );
    assert_eq!(receipt.summary.files_deleted, 1);
    assert_eq!(receipt.failed_files, Some(1));
    assert_eq!(receipt.not_attempted_files, Some(1));
    assert_eq!(fixture.trashed(), 1);
    assert_eq!(
        folders
            .iter()
            .filter(|folder| fixture.root.join(folder).exists())
            .count(),
        2
    );
    assert!(!format!("{receipt:?}").contains(fixture.root.to_str().unwrap()));
}

#[test]
fn stopping_before_execution_moves_nothing() {
    let fixture = Fixture::new();
    let review = fixture.review(&["web/node_modules"]);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let receipt = {
        fixture.engine.cleanup_dev_junk_inner(
            fixture.authority.clone(),
            review.review_id.clone(),
            vec![id(&review, 0)],
            Vec::new(),
            Box::new(Quiet),
            &cancel,
            Some(&fixture.trash),
        )
    }
    .unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Cancelled);
    assert!(fixture.root.join("web/node_modules").exists());
    assert_eq!(fixture.trashed(), 0);
}

fn stages(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(".emerald-stage-"))
        })
        .collect()
}

#[test]
fn a_change_between_the_last_check_and_staging_is_put_back_in_place() {
    let fixture = Fixture::new();
    let review = fixture.review(&["web/node_modules"]);
    let file = fixture.root.join("web/node_modules/pkg/index.js");
    install_object_stage_test_hook(ObjectStageTestPoint::BeforeOwnershipRename, {
        let file = file.clone();
        move || fs::write(&file, b"written by a build").unwrap()
    });
    let receipt = fixture.clean(&review, vec![id(&review, 0)]).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Partial);
    assert_eq!(receipt.summary.files_deleted, 0);
    assert_eq!(receipt.summary.logical_bytes_removed, 0);
    assert_eq!(receipt.summary.bytes_ready_to_reclaim, 0);
    assert_eq!(fs::read(&file).unwrap(), b"written by a build");
    assert!(stages(&fixture.root.join("web")).is_empty());
    assert_eq!(fixture.trashed(), 0);
    let errors = receipt.summary.errors.join(" ").to_lowercase();
    assert!(
        errors.contains("project folder") && !errors.contains("developer cache"),
        "{errors}"
    );
}

#[test]
fn a_change_inside_the_staged_folder_is_put_back_in_place() {
    let fixture = Fixture::new();
    let review = fixture.review(&["web/node_modules"]);
    let web = fixture.root.join("web");
    install_object_stage_test_hook(ObjectStageTestPoint::AfterOwnershipRename, {
        let web = web.clone();
        move || {
            let staged = stages(&web)[0].join("node_modules");
            fs::write(staged.join("pkg/index.js"), b"changed while staged").unwrap();
        }
    });
    let receipt = fixture.clean(&review, vec![id(&review, 0)]).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Partial);
    assert_eq!(receipt.summary.files_deleted, 0);
    assert_eq!(
        fs::read(web.join("node_modules/pkg/index.js")).unwrap(),
        b"changed while staged"
    );
    assert!(stages(&web).is_empty());
    assert_eq!(fixture.trashed(), 0);
}

#[test]
fn a_stage_left_by_an_earlier_cleanup_is_never_admitted() {
    let fixture = Fixture::new();
    for path in [
        "web/.emerald-stage-0a/package.json",
        "web/.emerald-stage-0a/node_modules/kept.js",
    ] {
        let path = fixture.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"user data").unwrap();
    }
    let review = fixture.review(&["web/.emerald-stage-0a/node_modules"]);
    assert_eq!(
        refusals(&review),
        vec![Some(FfiDevProjectRefusal::NotAllowed)]
    );
}

#[test]
fn an_occupied_original_name_is_never_overwritten_and_the_kept_folder_is_recorded() {
    let fixture = Fixture::new();
    let _ledger = crate::cleaner::recovery_ledger::use_path_for_tests(
        fixture._temp.path().join("recovery.jsonl"),
    );
    let review = fixture.review(&["web/node_modules"]);
    let web = fixture.root.join("web");
    install_object_stage_test_hook(ObjectStageTestPoint::AfterOwnershipRename, {
        let web = web.clone();
        move || {
            let staged = stages(&web)[0].join("node_modules");
            fs::write(staged.join("pkg/index.js"), b"changed while staged").unwrap();
            fs::create_dir(web.join("node_modules")).unwrap();
            fs::write(web.join("node_modules/fresh-install"), b"new").unwrap();
        }
    });
    let receipt = fixture.clean(&review, vec![id(&review, 0)]).unwrap();
    assert_eq!(
        receipt.terminal,
        FfiSystemJunkCleanupTerminal::RecoveryRequired
    );
    assert_eq!(receipt.summary.files_deleted, 0);
    assert_eq!(receipt.summary.logical_bytes_removed, 0);
    assert_eq!(receipt.failed_files, None);
    assert_eq!(
        fs::read(web.join("node_modules/fresh-install")).unwrap(),
        b"new"
    );
    let kept = stages(&web)[0].join("node_modules");
    assert_eq!(
        fs::read(kept.join("pkg/index.js")).unwrap(),
        b"changed while staged"
    );
    assert_eq!(fixture.trashed(), 0);

    // A restarted engine still finds it; marking it handled only hides the record.
    let restarted = EmeraldEngine::new();
    let records = restarted.cleanup_recovery_records();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].original_path,
        web.join("node_modules").display().to_string()
    );
    assert_eq!(records[0].recovery_path, kept.display().to_string());
    assert!(!restarted.resolve_cleanup_recovery("unknown".into()));
    assert!(restarted.resolve_cleanup_recovery(records[0].id.clone()));
    assert!(restarted.cleanup_recovery_records().is_empty());
    assert!(kept.join("pkg/index.js").exists());
    // The kept folder is never offered again.
    let again = fixture.review(&[&format!(
        "web/{}/node_modules",
        stages(&web)[0].file_name().unwrap().to_string_lossy()
    )]);
    assert_eq!(
        refusals(&again),
        vec![Some(FfiDevProjectRefusal::NotAllowed)]
    );
}

#[test]
fn a_run_interrupted_after_staging_still_leaves_a_record_after_restart() {
    let fixture = Fixture::new();
    let _ledger = crate::cleaner::recovery_ledger::use_path_for_tests(
        fixture._temp.path().join("recovery.jsonl"),
    );
    let review = fixture.review(&["web/node_modules"]);
    install_object_stage_test_hook(ObjectStageTestPoint::AfterOwnershipRename, || {
        panic!("simulated quit after staging")
    });
    let quit = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        fixture.clean(&review, vec![id(&review, 0)])
    }));
    assert!(quit.is_err());
    let web = fixture.root.join("web");
    let kept = stages(&web)[0].join("node_modules");
    assert!(kept.join("pkg/index.js").exists());

    let records = EmeraldEngine::new().cleanup_recovery_records();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].original_path,
        web.join("node_modules").display().to_string()
    );
    assert_eq!(records[0].recovery_path, kept.display().to_string());
}

#[test]
fn settled_moves_and_restores_leave_no_recovery_record() {
    let fixture = Fixture::new();
    let _ledger = crate::cleaner::recovery_ledger::use_path_for_tests(
        fixture._temp.path().join("recovery.jsonl"),
    );
    let review = fixture.review(&["web/node_modules", "cli/target"]);
    install_object_stage_test_hook(ObjectStageTestPoint::AfterOwnershipRename, {
        let web = fixture.root.join("web");
        move || fs::write(stages(&web)[0].join("node_modules/pkg/index.js"), b"x").unwrap()
    });
    fixture.clean(&review, vec![id(&review, 0)]).unwrap();
    let review = fixture.review(&["cli/target"]);
    let receipt = fixture.clean(&review, vec![id(&review, 0)]).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert!(EmeraldEngine::new().cleanup_recovery_records().is_empty());
}

// ── Trash history and user-requested restore (synthetic Trash folder) ──

use crate::ffi::types::{FfiTrashRecordStatus, FfiTrashRestoreOutcome};

impl Fixture {
    fn ledger(&self) -> crate::cleaner::recovery_ledger::TestLedger {
        crate::cleaner::recovery_ledger::use_path_for_tests(self._temp.path().join("ledger.jsonl"))
    }

    /// Moves web/node_modules to the synthetic Trash and returns its folder inode.
    fn trash_node_modules(&self) -> u64 {
        let inode = fs::metadata(self.root.join("web/node_modules"))
            .unwrap()
            .ino();
        let review = self.review(&["web/node_modules"]);
        let receipt = self.clean(&review, vec![id(&review, 0)]).unwrap();
        assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
        inode
    }

    fn restore(&self, record: &str) -> Result<FfiTrashRestoreOutcome, EmeraldError> {
        self.engine
            .restore_trashed_item(self.authority.clone(), record.to_string())
    }
}

#[test]
fn a_moved_folder_is_listed_with_its_trash_location_and_can_be_put_back() {
    let fixture = Fixture::new();
    let _ledger = fixture.ledger();
    let inode = fixture.trash_node_modules();

    let records = fixture.engine.trash_history_records();
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(
        record.original_path,
        fixture.root.join("web/node_modules").display().to_string()
    );
    assert_eq!(
        record.trash_path,
        fixture.trash.join("node_modules").display().to_string()
    );
    assert!(record.is_directory);
    assert_eq!(record.logical_size, 5);
    assert_eq!(record.status, FfiTrashRecordStatus::InTrash);

    assert_eq!(
        fixture.restore(&record.id).unwrap(),
        FfiTrashRestoreOutcome::Restored
    );
    let back = fixture.root.join("web/node_modules");
    assert_eq!(fs::metadata(&back).unwrap().ino(), inode);
    assert!(back.join("pkg/index.js").exists());
    assert_eq!(fixture.trashed(), 0);
    let records = EmeraldEngine::new().trash_history_records();
    assert_eq!(
        records[0].status,
        FfiTrashRecordStatus::Restored,
        "survives a restart"
    );
    assert!(
        fixture.restore(&record.id).is_err(),
        "a second request cannot replay"
    );
}

#[test]
fn restore_never_overwrites_or_takes_a_different_item_with_the_same_name() {
    let fixture = Fixture::new();
    let _ledger = fixture.ledger();
    fixture.trash_node_modules();
    let record = fixture.engine.trash_history_records().remove(0);

    fs::create_dir(fixture.root.join("web/node_modules")).unwrap();
    fs::write(fixture.root.join("web/node_modules/fresh"), b"new install").unwrap();
    assert_eq!(
        fixture.restore(&record.id).unwrap(),
        FfiTrashRestoreOutcome::OriginalOccupied
    );
    assert_eq!(
        fs::read(fixture.root.join("web/node_modules/fresh")).unwrap(),
        b"new install"
    );
    assert!(fixture.trash.join("node_modules/pkg/index.js").exists());
    fs::remove_dir_all(fixture.root.join("web/node_modules")).unwrap();

    fs::rename(
        fixture.trash.join("node_modules"),
        fixture.trash.join("kept"),
    )
    .unwrap();
    fs::create_dir(fixture.trash.join("node_modules")).unwrap();
    assert_eq!(
        fixture.engine.trash_history_records()[0].status,
        FfiTrashRecordStatus::DifferentItem
    );
    assert_eq!(
        fixture.restore(&record.id).unwrap(),
        FfiTrashRestoreOutcome::DifferentItem
    );
    assert!(!fixture.root.join("web/node_modules").exists());

    fs::remove_dir(fixture.trash.join("node_modules")).unwrap();
    assert_eq!(
        fixture.engine.trash_history_records()[0].status,
        FfiTrashRecordStatus::NotInTrash
    );
    assert_eq!(
        fixture.restore(&record.id).unwrap(),
        FfiTrashRestoreOutcome::NotInTrash
    );
    assert!(fixture.trash.join("kept/pkg/index.js").exists());
}

#[test]
fn restore_needs_permission_for_the_original_place_and_never_follows_links() {
    let fixture = Fixture::new();
    let _ledger = fixture.ledger();
    fixture.trash_node_modules();
    let record = fixture.engine.trash_history_records().remove(0);

    let other = fixture
        .engine
        .register_selected_root(fixture.root.join("cli").display().to_string())
        .unwrap()
        .authority_id;
    assert_eq!(
        fixture
            .engine
            .restore_trashed_item(other, record.id.clone())
            .unwrap(),
        FfiTrashRestoreOutcome::OutsideFolder
    );

    let elsewhere = fixture.root.parent().unwrap().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::rename(fixture.root.join("web"), fixture.root.join("web-real")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, fixture.root.join("web")).unwrap();
    assert_eq!(
        fixture.restore(&record.id).unwrap(),
        FfiTrashRestoreOutcome::OutsideFolder
    );
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);

    assert!(fixture
        .engine
        .revoke_selected_root(fixture.authority.clone()));
    assert!(fixture.restore(&record.id).is_err());
    assert!(fixture.trash.join("node_modules").exists());
}

// ── Large folders: no list of entries is kept, so size is not a reason to refuse ──

#[test]
fn a_folder_over_a_hundred_thousand_entries_is_reviewed_and_moved() {
    let fixture = Fixture::new();
    let modules = fixture.root.join("web/node_modules");
    for index in 0..100_500_usize {
        let dir = modules.join(format!("p{}", index / 500));
        if index % 500 == 0 {
            fs::create_dir_all(&dir).unwrap();
        }
        fs::write(dir.join(format!("f{index}")), b"x").unwrap();
    }
    let review = fixture.review(&["web/node_modules"]);
    assert_eq!(refusals(&review), vec![None]);
    assert_eq!(review.entries[0].logical_size, 100_500 + 5);
    // Over the bound of deleting at once: confirmed for deletion, it goes to the Trash instead.
    assert!(!review.entries[0].deletes_at_once);
    let receipt = fixture.delete(&review, vec![id(&review, 0)]).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert!(fixture.trash.join("node_modules/p200/f100499").exists());
}

#[test]
fn a_folder_over_sixteen_gib_of_logical_size_is_reviewed_and_moved() {
    let fixture = Fixture::new();
    let target = fixture.root.join("cli/target/release");
    fs::create_dir_all(&target).unwrap();
    // Sparse files: 18 GiB of logical size, almost no disk use.
    for index in 0..3 {
        let file = fs::File::create(target.join(format!("big{index}.rlib"))).unwrap();
        file.set_len(6 * 1024 * 1024 * 1024).unwrap();
    }
    let review = fixture.review(&["cli/target"]);
    assert_eq!(refusals(&review), vec![None]);
    assert_eq!(review.entries[0].logical_size, 18 * 1024 * 1024 * 1024 + 3);
    assert!(!review.entries[0].deletes_at_once);
    let receipt = fixture.delete(&review, vec![id(&review, 0)]).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert!(fixture.trash.join("target/release/big2.rlib").exists());
}

#[test]
fn node_modules_with_bin_links_is_moved_without_following_any_link() {
    let fixture = Fixture::new();
    let outside = fixture.root.parent().unwrap().join("outside.txt");
    fs::write(&outside, b"not part of the project").unwrap();
    let bin = fixture.root.join("web/node_modules/.bin");
    fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink("../pkg/index.js", bin.join("tool")).unwrap();
    std::os::unix::fs::symlink(&outside, bin.join("escape")).unwrap();
    let review = fixture.review(&["web/node_modules"]);
    assert_eq!(refusals(&review), vec![None]);
    let receipt = fixture.clean(&review, vec![id(&review, 0)]).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert!(
        fs::symlink_metadata(fixture.trash.join("node_modules/.bin/escape"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(&outside).unwrap(), b"not part of the project");
}

#[test]
fn a_cancelled_review_admits_nothing_and_a_new_review_works() {
    let fixture = Fixture::new();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let review = fixture
        .engine
        .review_dev_project_artifacts_selected_root(
            fixture.authority.clone(),
            vec!["web/node_modules".into()],
            Box::new(Quiet),
            &cancel,
        )
        .unwrap();
    assert!(review.entries[0].candidate_id.is_none());
    assert!(!review.cleanup_available);
    assert_eq!(refusals(&fixture.review(&["web/node_modules"])), vec![None]);
}

/// A build folder that changed between its check and the review's capture (a build still
/// writing) is refused as changed; the other folders stay selectable.
#[test]
fn a_folder_that_changes_during_review_is_refused_and_the_rest_stay_actionable() {
    let f = Fixture::new();
    let busy = f.root.join("cli/target/debug/new-object");

    let review = f
        .engine
        .review_dev_projects_inner(
            &f.authority,
            vec!["web/node_modules".into(), "cli/target".into()],
            Box::new(Quiet),
            &CancellationToken::new(),
            || fs::write(&busy, b"written by a build").unwrap(),
        )
        .unwrap();

    assert!(review.cleanup_available);
    assert_eq!(
        refusals(&review),
        vec![None, Some(FfiDevProjectRefusal::Changed)]
    );
    assert!(review.entries[0].candidate_id.is_some());
    assert!(review.entries[1].candidate_id.is_none());
}

/// Read-only verification: a reviewed folder is not moved to Trash and an item in Trash
/// is not put back while the lock is on.
#[test]
fn a_locked_session_moves_nothing_to_trash_and_puts_nothing_back() {
    let fixture = Fixture::new();
    let _ledger = fixture.ledger();
    fixture.trash_node_modules();
    let record = fixture.engine.trash_history_records().remove(0);
    let review = fixture.review(&["cli/target"]);
    crate::cleaner::mutation_lock::lock();

    let cleaned = fixture.clean(&review, vec![id(&review, 0)]);
    assert!(
        !matches!(&cleaned, Ok(receipt) if receipt.terminal == FfiSystemJunkCleanupTerminal::Completed),
        "{cleaned:?}"
    );
    assert!(fixture.root.join("cli/target/debug/app").exists());
    let restored = fixture.restore(&record.id);
    assert!(
        !matches!(restored, Ok(FfiTrashRestoreOutcome::Restored)),
        "{restored:?}"
    );
    assert!(fixture.trash.join("node_modules/pkg/index.js").exists());
    assert!(!fixture.root.join("web/node_modules").exists());
}
