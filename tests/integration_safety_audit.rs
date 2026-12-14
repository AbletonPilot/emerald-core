//! Safety audit integration tests for Cleaner::cleanup()
//!
//! Verifies all 8 safety dimensions:
//! A_protection_path — protected paths filtered BEFORE delete?
//! B_recoverability — trash (recoverable) vs permanent; is permanent reachable without explicit intent?
//! C_over_deletion — glob/contains/substring over-match; can it mass-delete from / or $HOME?
//! D_dry_run — does a dry_run/preview flag actually prevent ALL mutation?
//! E_partial_state_false_success — mid-op failure corrupting/inconsistent state? reports success on failure/no-op?
//! F_symlink_toctou — symlink redirect outside scope? symlink_metadata before delete?
//! G_direct_remove — direct fs::remove_* on USER data (not app-internal temp)?
//! H_scope — stays within declared scope?

use emerald_core::cleaner::{CleanError, Cleaner, DeletionMode, MutationScope};
use emerald_core::models::{CleanupOptions, CleanupResult, FileInfo, JunkCategory};
use std::path::{Path, PathBuf};

fn make_file_info(path: PathBuf, size: u64, safe: bool) -> FileInfo {
    FileInfo {
        path,
        size,
        category: JunkCategory::SystemJunk,
        modified: None,
        is_safe_to_delete: safe,
    }
}

fn execute_scoped_cleanup(
    cleaner: &Cleaner,
    files: &[FileInfo],
    options: &CleanupOptions,
    root: &Path,
) -> Result<CleanupResult, CleanError> {
    let plan = cleaner.prepare_cleanup(files, options, MutationScope::confined_to(root)?)?;
    cleaner.execute_cleanup(plan)
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// D_DRY_RUN: Does dry_run=true actually prevent mutation?
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[test]
fn d_dry_run_prevents_permanent_delete_mutation() {
    // Create real temp file
    let temp_dir = tempfile::TempDir::new().unwrap();
    let test_file = temp_dir.path().join("test_dry_run.txt");
    std::fs::write(&test_file, "important").unwrap();
    assert!(test_file.exists(), "Test file setup failed");

    let file_info = make_file_info(test_file.clone(), 9, true);
    let cleaner = Cleaner::new();

    // Test with dry_run=true
    let opts_dry = CleanupOptions {
        dry_run: true,
        use_trash: false,
        secure_delete: false,
        force: false,
    };

    let result =
        execute_scoped_cleanup(&cleaner, &[file_info], &opts_dry, temp_dir.path()).unwrap();

    // Should report what WOULD be deleted
    assert_eq!(result.planned_files, 1, "dry-run should report one target");
    assert_eq!(result.files_deleted, 0, "dry-run must mutate zero files");
    assert!(result.is_dry_run);
    assert_eq!(result.bytes_freed, 9, "dry-run should report 9 bytes freed");

    // BUT file must still exist (no mutation)
    assert!(
        test_file.exists(),
        "SAFETY BUG D_DRY_RUN: file was deleted when dry_run=true!"
    );
}

#[test]
fn d_dry_run_prevents_trash_mutation() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let test_file = temp_dir.path().join("test_dry_trash.txt");
    std::fs::write(&test_file, "data").unwrap();
    assert!(test_file.exists());

    let file_info = make_file_info(test_file.clone(), 4, true);
    let cleaner = Cleaner::new();

    let opts_dry = CleanupOptions {
        dry_run: true,
        use_trash: true,
        secure_delete: false,
        force: false,
    };

    let result =
        execute_scoped_cleanup(&cleaner, &[file_info], &opts_dry, temp_dir.path()).unwrap();

    assert_eq!(result.planned_files, 1, "dry-run should report one target");
    assert_eq!(result.files_deleted, 0, "dry-run must mutate zero files");
    assert!(result.is_dry_run);
    assert!(
        test_file.exists(),
        "SAFETY BUG D_DRY_RUN: trash moved file when dry_run=true!"
    );
}

#[test]
fn d_dry_run_prevents_secure_delete_mutation() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let test_file = temp_dir.path().join("test_dry_shred.txt");
    std::fs::write(&test_file, "secret").unwrap();
    assert!(test_file.exists());

    let file_info = make_file_info(test_file.clone(), 6, true);
    let cleaner = Cleaner::new();

    let opts_dry = CleanupOptions {
        dry_run: true,
        use_trash: false,
        secure_delete: true,
        force: false,
    };

    let result =
        execute_scoped_cleanup(&cleaner, &[file_info], &opts_dry, temp_dir.path()).unwrap();

    assert_eq!(result.planned_files, 1, "dry-run should report one target");
    assert_eq!(result.files_deleted, 0, "dry-run must mutate zero files");
    assert!(result.is_dry_run);
    assert!(
        test_file.exists(),
        "SAFETY BUG D_DRY_RUN: secure_delete shredded file when dry_run=true!"
    );
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// A_PROTECTION_PATH: Protected paths filtered BEFORE delete?
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[test]
fn a_protected_paths_rejected_before_delete() {
    // Even if marked is_safe_to_delete=true and force=true, protected paths must be rejected
    let files = vec![
        make_file_info(PathBuf::from("/System/Library/test.txt"), 10, true),
        make_file_info(PathBuf::from("/usr/bin/test"), 5, true),
    ];

    let cleaner = Cleaner::new();
    let opts = CleanupOptions {
        force: true, // Even with force
        use_trash: false,
        secure_delete: false,
        dry_run: false,
    };

    let error = execute_scoped_cleanup(&cleaner, &files, &opts, Path::new("/"))
        .expect_err("protected paths must be rejected before execution");
    assert!(matches!(error, CleanError::ProtectedPath { .. }));
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// B_RECOVERABILITY: Trash vs permanent; is permanent reachable without explicit intent?
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[test]
fn b_default_options_use_trash_not_permanent() {
    // The default CleanupOptions must default to trash (safe)
    let opts = CleanupOptions::default();
    assert!(
        opts.use_trash,
        "SAFETY BUG B_RECOVERABILITY: default must use_trash, not permanent delete!"
    );
    assert!(
        !opts.secure_delete,
        "default should not enable secure_delete"
    );
}

#[test]
fn b_permanent_delete_requires_explicit_opt() {
    // Prove mode selection without sending a fixture through the host Trash.
    // Both executions are dry runs, so the same reviewed file remains usable
    // for the explicit permanent-mode assertion.
    let temp_dir = tempfile::TempDir::new().unwrap();
    let test_file = temp_dir.path().join("test.txt");
    std::fs::write(&test_file, "data").unwrap();

    let file_info = make_file_info(test_file.clone(), 4, true);
    let cleaner = Cleaner::new();

    let safe_dry_run = CleanupOptions {
        dry_run: true,
        ..CleanupOptions::safe()
    };
    let safe_result = execute_scoped_cleanup(
        &cleaner,
        std::slice::from_ref(&file_info),
        &safe_dry_run,
        temp_dir.path(),
    )
    .unwrap();
    assert_eq!(safe_result.mode, DeletionMode::Trash);
    assert_eq!(safe_result.files_deleted, 0);
    assert!(test_file.exists());

    let permanent_dry_run = CleanupOptions {
        dry_run: true,
        ..CleanupOptions::permanent()
    };
    let permanent_result =
        execute_scoped_cleanup(&cleaner, &[file_info], &permanent_dry_run, temp_dir.path())
            .unwrap();
    assert_eq!(permanent_result.mode, DeletionMode::PermanentDelete);
    assert_eq!(permanent_result.files_deleted, 0);
    assert!(test_file.exists());
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// H_SCOPE: Stays within declared scope (does not over-delete)?
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[test]
fn h_scope_only_deletes_specified_files_not_directory_contents() {
    // If we pass a file in /tmp, cleaner must not walk up and delete /tmp
    // or any other sibling directories.
    let temp_dir = tempfile::TempDir::new().unwrap();
    let subdir = temp_dir.path().join("subdir");
    std::fs::create_dir(&subdir).unwrap();

    let file1 = subdir.join("file1.txt");
    let file2 = subdir.join("file2.txt");
    std::fs::write(&file1, "keep").unwrap();
    std::fs::write(&file2, "delete").unwrap();

    // Only request deletion of file2
    let file_info = make_file_info(file2.clone(), 6, true);
    let cleaner = Cleaner::new();

    let result = execute_scoped_cleanup(
        &cleaner,
        &[file_info],
        &CleanupOptions::permanent(),
        temp_dir.path(),
    )
    .unwrap();

    assert_eq!(result.files_deleted, 1, "only file2 should be deleted");

    // file1 must still exist
    assert!(
        file1.exists(),
        "SAFETY BUG H_SCOPE: sibling file was deleted when only file2 was requested!"
    );
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// E_PARTIAL_STATE_FALSE_SUCCESS: Reports success on failure/no-op?
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[test]
fn e_partial_state_no_op_does_not_report_false_success() {
    // If all files are protected, files_deleted=0 and errors.len > 0
    let files = vec![make_file_info(PathBuf::from("/System/test.txt"), 10, true)];

    let cleaner = Cleaner::new();
    let error = execute_scoped_cleanup(
        &cleaner,
        &files,
        &CleanupOptions::permanent(),
        Path::new("/"),
    )
    .expect_err("protected no-op must not issue a plan");
    assert!(matches!(error, CleanError::ProtectedPath { .. }));
}

#[test]
fn e_partial_state_unsafe_files_not_deleted_by_default() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let test_file = temp_dir.path().join("unsafe.txt");
    std::fs::write(&test_file, "sensitive").unwrap();

    // Mark as NOT safe to delete
    let file_info = make_file_info(test_file.clone(), 9, false);
    let cleaner = Cleaner::new();

    let result = execute_scoped_cleanup(
        &cleaner,
        &[file_info],
        &CleanupOptions::permanent(),
        temp_dir.path(),
    )
    .unwrap();

    // Without force, file should not be deleted
    assert_eq!(result.files_deleted, 0, "unsafe file should not be deleted");
    assert!(test_file.exists(), "file must still exist");
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// G_DIRECT_REMOVE: Direct fs::remove_* on USER data (not app-internal temp)?
// (Verified by code review: SafeDeleter uses fs::remove_file/remove_dir_all
// only AFTER protection checks pass, which ensures only app-safe paths go through)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[test]
fn g_direct_remove_only_after_protection_checks() {
    // This test verifies that the code path flow is:
    // is_protected() check → REJECT (return error)
    // OR
    // is_protected() check → ALLOW → fs::remove_file()
    //
    // We verify this by attempting to delete a protected path and confirming
    // it never reaches fs::remove_file (would fail with PermissionDenied, but we
    // should get a CleanError::ProtectedPath first).

    let cleaner = Cleaner::new();
    let result = cleaner.delete_file(
        Path::new("/System/Library/test.txt"),
        emerald_core::cleaner::DeletionMode::PermanentDelete,
    );

    match result {
        Err(emerald_core::cleaner::CleanError::ProtectedPath { .. }) => {
            // Correct: protection check ran before any filesystem operation
        }
        Err(emerald_core::cleaner::CleanError::Io { .. }) => {
            panic!("SAFETY BUG G_DIRECT_REMOVE: fs::remove_file ran before protection check!");
        }
        Err(_) => {
            // Other error variants are less common for protected paths, but acceptable
        }
        Ok(()) => {
            panic!("System path should never be deletable");
        }
    }
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// F_SYMLINK_TOCTOU: Symlink redirect outside scope?
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[test]
fn f_symlink_candidate_is_rejected_without_following_or_removing_it() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let real_file = temp_dir.path().join("real.txt");
    let symlink = temp_dir.path().join("link.txt");

    std::fs::write(&real_file, "important").unwrap();
    std::os::unix::fs::symlink(&real_file, &symlink).unwrap();

    let file_info = make_file_info(symlink.clone(), 9, true);
    let cleaner = Cleaner::new();

    let error = execute_scoped_cleanup(
        &cleaner,
        &[file_info],
        &CleanupOptions::permanent(),
        temp_dir.path(),
    )
    .expect_err("an untrusted symlink preview must not issue a plan");
    assert!(matches!(error, CleanError::UnsupportedTarget { .. }));
    assert!(
        symlink.symlink_metadata().is_ok(),
        "rejected symlink must remain"
    );
    assert!(
        real_file.exists(),
        "SAFETY BUG F_SYMLINK_TOCTOU: target of symlink was followed and deleted!"
    );
    assert_eq!(
        std::fs::read_to_string(&real_file).unwrap(),
        "important",
        "target file content must be unchanged"
    );
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// C_OVER_DELETION: Glob/contains/substring over-match; mass-delete risk?
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[test]
fn c_substring_path_protection_no_false_match() {
    // Verify that /Systemx does not get blocked by /System protection
    let cleaner = Cleaner::new();

    // These should NOT be protected (substring lookalikes)
    assert!(!cleaner
        .delete_file(
            Path::new("/Systemx/test.txt"),
            emerald_core::cleaner::DeletionMode::PermanentDelete,
        )
        .is_err_and(|e| matches!(e, emerald_core::cleaner::CleanError::ProtectedPath { .. })));
    assert!(!cleaner
        .delete_file(
            Path::new("/usrlocal/bin"),
            emerald_core::cleaner::DeletionMode::PermanentDelete,
        )
        .is_err_and(|e| matches!(e, emerald_core::cleaner::CleanError::ProtectedPath { .. })));
}
