//! Adversarial Layer A tests for the single filesystem mutation authority.
//!
//! All mutation is confined to `tempfile` fixtures. No host-owned file is
//! passed to an executing operation.

use emerald_core::cleaner::{
    CleanError, Cleaner, MutationAuthority, MutationCandidate, MutationOperation, MutationScope,
};
use emerald_core::models::{CleanupOptions, FileInfo, JunkCategory};
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

fn candidate(path: &Path) -> MutationCandidate {
    MutationCandidate::from_path(path).expect("capture fixture candidate")
}

#[test]
fn same_path_replacement_aborts_the_batch_before_any_mutation() {
    let temp = tempfile::TempDir::new().unwrap();
    let first = temp.path().join("first.txt");
    let second = temp.path().join("second.txt");
    std::fs::write(&first, b"same-size").unwrap();
    std::fs::write(&second, b"keep-if-batch-aborts").unwrap();

    let authority = MutationAuthority::new();
    let scope = MutationScope::confined_to(temp.path()).unwrap();
    let plan = authority
        .prepare(
            &[candidate(&first), candidate(&second)],
            MutationOperation::PermanentDelete,
            scope,
        )
        .unwrap();

    // Replace the approved inode with a different inode at exactly the same
    // path and size. Path/size-only validation would delete the new file.
    let original = temp.path().join("first.original");
    std::fs::rename(&first, &original).unwrap();
    std::fs::write(&first, b"same-size").unwrap();

    let err = authority
        .execute(plan)
        .expect_err("replacement must invalidate the whole plan");
    assert!(matches!(err, CleanError::IdentityMismatch { .. }));
    assert!(first.exists(), "replacement must survive");
    assert!(
        second.exists(),
        "preflight failure must cause zero mutation"
    );
}

#[test]
fn content_change_after_preview_is_rejected() {
    let temp = tempfile::TempDir::new().unwrap();
    let path = temp.path().join("changed.txt");
    std::fs::write(&path, b"before").unwrap();

    let authority = MutationAuthority::new();
    let plan = authority
        .prepare(
            &[candidate(&path)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    std::fs::write(&path, b"after-is-longer").unwrap();

    let err = authority
        .execute(plan)
        .expect_err("changed file must remain");
    assert!(matches!(err, CleanError::IdentityMismatch { .. }));
    assert!(path.exists());
}

#[test]
fn file_to_directory_replacement_is_rejected() {
    let temp = tempfile::TempDir::new().unwrap();
    let path = temp.path().join("candidate");
    std::fs::write(&path, b"file").unwrap();

    let authority = MutationAuthority::new();
    let plan = authority
        .prepare(
            &[candidate(&path)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();

    let err = authority
        .execute(plan)
        .expect_err("type change must remain");
    assert!(matches!(err, CleanError::IdentityMismatch { .. }));
    assert!(path.is_dir());
}

#[test]
fn symlink_candidates_are_never_authorized() {
    let temp = tempfile::TempDir::new().unwrap();
    let target = temp.path().join("target.txt");
    let link = temp.path().join("link.txt");
    std::fs::write(&target, b"important").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let authority = MutationAuthority::new();
    let err = authority
        .prepare(
            &[MutationCandidate::new(link.clone(), 0)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .expect_err("symlink must not receive a capability");

    assert!(matches!(err, CleanError::UnsupportedTarget { .. }));
    assert!(link.symlink_metadata().is_ok());
    assert!(target.exists());
}

/// Since 2026-10-26 (report §12) a link inside a tree is a digest entry, so a real
/// `node_modules` with `.bin` links is accepted; it is unlinked as an entry and never followed.
#[cfg(unix)]
#[test]
fn directory_with_symlink_descendant_is_removed_without_following_the_link() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::TempDir::new().unwrap();
    let root = temp.path().join("candidate");
    let referent = temp.path().join("referent.txt");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(&referent, b"must survive").unwrap();
    symlink(&referent, root.join("link")).unwrap();

    let files = [FileInfo {
        path: root.clone(),
        size: 0,
        category: JunkCategory::SystemJunk,
        modified: None,
        is_safe_to_delete: true,
    }];
    let cleaner = Cleaner::new();
    let plan = cleaner
        .prepare_cleanup(
            &files,
            &CleanupOptions::permanent(),
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .expect("a tree holding a link is a supported target");
    let result = cleaner.execute_cleanup(plan).unwrap();

    assert_eq!(result.files_deleted, 1);
    assert!(root.symlink_metadata().is_err());
    assert_eq!(std::fs::read(&referent).unwrap(), b"must survive");
}

#[test]
fn target_outside_allowed_root_is_rejected() {
    let temp = tempfile::TempDir::new().unwrap();
    let allowed = temp.path().join("allowed");
    let outside = temp.path().join("outside.txt");
    std::fs::create_dir(&allowed).unwrap();
    std::fs::write(&outside, b"outside").unwrap();

    let authority = MutationAuthority::new();
    let err = authority
        .prepare(
            &[candidate(&outside)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(&allowed).unwrap(),
        )
        .expect_err("scope escape must be rejected");

    assert!(matches!(err, CleanError::ScopeViolation { .. }));
    assert!(outside.exists());
}

#[test]
fn replacing_the_allowed_root_invalidates_its_capability() {
    let temp = tempfile::TempDir::new().unwrap();
    let root = temp.path().join("fixture-root");
    let path = root.join("candidate.txt");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(&path, b"original").unwrap();

    let authority = MutationAuthority::new();
    let plan = authority
        .prepare(
            &[candidate(&path)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(&root).unwrap(),
        )
        .unwrap();

    let old_root = temp.path().join("old-root");
    std::fs::rename(&root, &old_root).unwrap();
    std::fs::create_dir(&root).unwrap();
    std::fs::write(&path, b"replacement").unwrap();

    let err = authority
        .execute(plan)
        .expect_err("root device/inode replacement must invalidate scope");
    assert!(matches!(err, CleanError::ScopeIdentityMismatch { .. }));
    assert!(path.exists());
}

#[test]
fn protected_prefix_is_rejected_even_inside_a_broad_scope() {
    let authority = MutationAuthority::new();
    let err = authority
        .prepare(
            &[MutationCandidate::new("/System".into(), 0)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to("/").unwrap(),
        )
        .expect_err("protected path must be refused before execution");

    assert!(matches!(err, CleanError::ProtectedPath { .. }));
}

#[test]
fn approved_operation_and_preview_are_bound_to_the_plan() {
    let temp = tempfile::TempDir::new().unwrap();
    let path = temp.path().join("preview.txt");
    std::fs::write(&path, b"preview").unwrap();

    let authority = MutationAuthority::new();
    let plan = authority
        .prepare(
            &[candidate(&path)],
            MutationOperation::Trash,
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();

    assert_eq!(plan.operation(), MutationOperation::Trash);
    assert_eq!(plan.len(), 1);
    assert_eq!(plan.logical_bytes(), 7);
    assert!(path.exists(), "preparing/previewing must not mutate");
}

#[test]
fn unchanged_approved_file_can_be_permanently_deleted() {
    let temp = tempfile::TempDir::new().unwrap();
    let path = temp.path().join("delete-me.txt");
    std::fs::write(&path, b"fixture").unwrap();

    let authority = MutationAuthority::new();
    let plan = authority
        .prepare(
            &[candidate(&path)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    let result = authority.execute(plan).unwrap();

    assert_eq!(result.files_deleted, 1);
    assert_eq!(result.bytes_freed, 7);
    assert!(result.errors.is_empty());
    assert!(!path.exists());
}

#[test]
fn custom_pass_shred_still_uses_the_mutation_authority() {
    let temp = tempfile::TempDir::new().unwrap();
    let path = temp.path().join("shred-me.txt");
    std::fs::write(&path, b"fixture").unwrap();

    Cleaner::new().shred_file_with_passes(&path, 1).unwrap();

    assert!(!path.exists());
}

#[test]
fn cleaner_executes_the_identity_set_shown_by_its_preview() {
    let temp = tempfile::TempDir::new().unwrap();
    let selected = temp.path().join("selected.txt");
    let unaffected = temp.path().join("unaffected.txt");
    std::fs::write(&selected, b"selected").unwrap();
    std::fs::write(&unaffected, b"unaffected").unwrap();
    let files = vec![FileInfo {
        path: selected.clone(),
        size: 8,
        category: JunkCategory::SystemJunk,
        modified: None,
        is_safe_to_delete: true,
    }];

    let cleaner = Cleaner::new();
    let plan = cleaner
        .prepare_cleanup(
            &files,
            &CleanupOptions::permanent(),
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    let preview = cleaner.preview_plan(&plan);
    assert_eq!(preview.files_deleted, 0);
    assert_eq!(preview.planned_files, 1);
    assert!(preview.is_dry_run);
    assert_eq!(preview.bytes_freed, 8);

    let original = temp.path().join("selected.original");
    std::fs::rename(&selected, original).unwrap();
    std::fs::write(&selected, b"selected").unwrap();

    let err = cleaner
        .execute_cleanup(plan)
        .expect_err("the post-preview replacement must be refused");
    assert!(matches!(err, CleanError::IdentityMismatch { .. }));
    assert!(selected.exists());
    assert!(unaffected.exists());
}

#[test]
fn scanner_snapshot_allows_only_a_selected_subset() {
    let temp = tempfile::TempDir::new().unwrap();
    let selected = temp.path().join("selected.txt");
    let unselected = temp.path().join("unselected.txt");
    std::fs::write(&selected, b"selected").unwrap();
    std::fs::write(&unselected, b"unselected").unwrap();

    let authority = MutationAuthority::new();
    let preview = authority
        .capture_preview(
            &[candidate(&selected), candidate(&unselected)],
            &[MutationOperation::PermanentDelete],
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    let plan = authority
        .approve_preview(
            &preview,
            std::slice::from_ref(&selected),
            MutationOperation::PermanentDelete,
        )
        .unwrap();
    let result = authority.execute(plan).unwrap();

    assert_eq!(result.files_deleted, 1);
    assert!(!selected.exists());
    assert!(
        unselected.exists(),
        "an unselected preview item must survive"
    );
}

#[test]
fn scanner_snapshot_rejects_an_arbitrary_unseen_path() {
    let temp = tempfile::TempDir::new().unwrap();
    let seen = temp.path().join("seen.txt");
    let unseen = temp.path().join("unseen.txt");
    std::fs::write(&seen, b"seen").unwrap();
    std::fs::write(&unseen, b"unseen").unwrap();

    let authority = MutationAuthority::new();
    let preview = authority
        .capture_preview(
            &[candidate(&seen)],
            &[MutationOperation::Trash],
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    let err = authority
        .approve_preview(
            &preview,
            std::slice::from_ref(&unseen),
            MutationOperation::Trash,
        )
        .expect_err("a path absent from the scanner snapshot must be rejected");

    assert!(matches!(err, CleanError::NotApproved { .. }));
    assert!(seen.exists());
    assert!(unseen.exists());
}

#[test]
fn scanner_snapshot_binds_the_allowed_operation() {
    let temp = tempfile::TempDir::new().unwrap();
    let path = temp.path().join("trash-only.txt");
    std::fs::write(&path, b"recoverable").unwrap();

    let authority = MutationAuthority::new();
    let preview = authority
        .capture_preview(
            &[candidate(&path)],
            &[MutationOperation::Trash],
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    let err = authority
        .approve_preview(
            &preview,
            std::slice::from_ref(&path),
            MutationOperation::PermanentDelete,
        )
        .expect_err("Trash preview must not escalate to permanent deletion");

    assert!(matches!(err, CleanError::OperationNotAllowed { .. }));
    assert!(path.exists());
}

#[test]
fn no_replace_move_refuses_an_existing_destination() {
    let temp = tempfile::TempDir::new().unwrap();
    let source = temp.path().join("source.txt");
    let destination = temp.path().join("destination.txt");
    std::fs::write(&source, b"source").unwrap();
    std::fs::write(&destination, b"destination").unwrap();

    let authority = MutationAuthority::new();
    let err = authority
        .prepare_move(
            &source,
            &destination,
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .expect_err("no-replace move must reject an occupied destination");

    assert!(matches!(err, CleanError::DestinationConflict { .. }));
    assert_eq!(std::fs::read(&source).unwrap(), b"source");
    assert_eq!(std::fs::read(&destination).unwrap(), b"destination");
}

#[test]
fn replacing_a_move_source_after_preview_is_rejected() {
    let temp = tempfile::TempDir::new().unwrap();
    let source = temp.path().join("source.txt");
    let destination = temp.path().join("destination.txt");
    std::fs::write(&source, b"original").unwrap();

    let authority = MutationAuthority::new();
    let plan = authority
        .prepare_move(
            &source,
            &destination,
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    let old = temp.path().join("old-source.txt");
    std::fs::rename(&source, &old).unwrap();
    std::fs::write(&source, b"replacement").unwrap();

    let err = authority
        .execute_move(plan)
        .expect_err("source identity replacement must invalidate the move");

    assert!(matches!(err, CleanError::IdentityMismatch { .. }));
    assert_eq!(std::fs::read(&source).unwrap(), b"replacement");
    assert!(!destination.exists());
}

#[test]
fn destination_appearing_after_move_preview_is_not_overwritten() {
    let temp = tempfile::TempDir::new().unwrap();
    let source = temp.path().join("source.txt");
    let destination = temp.path().join("destination.txt");
    std::fs::write(&source, b"source").unwrap();

    let authority = MutationAuthority::new();
    let plan = authority
        .prepare_move(
            &source,
            &destination,
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    std::fs::write(&destination, b"appeared").unwrap();

    let err = authority
        .execute_move(plan)
        .expect_err("late destination must survive");

    assert!(matches!(err, CleanError::DestinationConflict { .. }));
    assert_eq!(std::fs::read(&source).unwrap(), b"source");
    assert_eq!(std::fs::read(&destination).unwrap(), b"appeared");
}

#[test]
fn approved_no_replace_move_installs_the_source() {
    let temp = tempfile::TempDir::new().unwrap();
    let source = temp.path().join("source.txt");
    let destination = temp.path().join("destination.txt");
    std::fs::write(&source, b"new").unwrap();

    let authority = MutationAuthority::new();
    let plan = authority
        .prepare_move(
            &source,
            &destination,
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    authority.execute_move(plan).unwrap();

    assert!(!source.exists());
    assert_eq!(std::fs::read(&destination).unwrap(), b"new");
}

#[test]
fn deep_sparse_directory_cancellation_at_admission_preserves_target() {
    let temp = tempfile::TempDir::new().unwrap();
    let target = temp.path().join("deep-target");
    std::fs::create_dir(&target).unwrap();
    let mut cursor = target.clone();
    for index in 0..96 {
        cursor = cursor.join(format!("d{index:03}"));
        std::fs::create_dir(&cursor).unwrap();
    }
    let deepest_marker = cursor.join("deepest-marker.txt");
    std::fs::write(&deepest_marker, b"must survive bounded cancellation").unwrap();
    let files = [FileInfo {
        path: target.clone(),
        size: 33,
        category: JunkCategory::SystemJunk,
        modified: None,
        is_safe_to_delete: true,
    }];
    let cleaner = Cleaner::new();
    let plan = cleaner
        .prepare_cleanup(
            &files,
            &CleanupOptions::permanent(),
            MutationScope::confined_to(temp.path()).unwrap(),
        )
        .unwrap();
    let cancelled = Rc::new(Cell::new(false));
    let on_progress = Rc::clone(&cancelled);

    let result = cleaner
        .execute_cleanup_with_controls(
            plan,
            move |_, _, _| on_progress.set(true),
            move || cancelled.get(),
        )
        .expect_err("cancellation from progress must stop before target admission");

    assert!(matches!(result, CleanError::Cancelled { completed: 0 }));
    assert!(target.exists());
    assert!(
        deepest_marker.exists(),
        "admission cancellation preserves the complete tree; owned-commit deferral is covered by the stage-hook unit test"
    );
}
