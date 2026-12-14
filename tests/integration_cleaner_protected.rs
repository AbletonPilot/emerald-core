//! Integration tests for protected-path enforcement in the cleaner.
//!
//! Verifies that every public cleanup entry point rejects attempts to touch
//! system-critical or user-sensitive paths — even with `force = true` or
//! `is_safe_to_delete = true` on the caller-supplied `FileInfo`.
//!
//! Regression coverage for §0.1 `safe_deleter` TOCTOU fix and §0.1 component-
//! based `starts_with` protection (no substring false-positives).

use std::path::{Path, PathBuf};

use emerald_core::cleaner::{CleanError, Cleaner, DeletionMode, MutationScope, SafeDeleter};
use emerald_core::models::{CleanupOptions, FileInfo, JunkCategory};

fn file_info(path: impl Into<PathBuf>) -> FileInfo {
    FileInfo {
        path: path.into(),
        size: 42,
        category: JunkCategory::SystemJunk,
        modified: None,
        // Deliberately TRUE — the protected-path guard must win over this flag.
        is_safe_to_delete: true,
    }
}

fn expect_protected(result: Result<(), CleanError>, path: &Path) {
    match result {
        Err(CleanError::ProtectedPath { path: p }) => {
            assert_eq!(
                p,
                path.display().to_string(),
                "protected-path echo mismatch"
            );
        }
        other => panic!(
            "expected ProtectedPath error for {}, got {other:?}",
            path.display()
        ),
    }
}

// ── Single-file API (Cleaner::delete_file → SafeDeleter::delete) ──────────

#[test]
fn rejects_system_library_single_delete() {
    let cleaner = Cleaner::new();
    let p = Path::new("/System/Library/Frameworks/Foundation.framework");
    expect_protected(cleaner.delete_file(p, DeletionMode::PermanentDelete), p);
    // Also trash path must be rejected — protection runs before mode dispatch.
    expect_protected(cleaner.delete_file(p, DeletionMode::Trash), p);
}

#[test]
fn rejects_usr_bin_single_delete() {
    let cleaner = Cleaner::new();
    for p in [
        Path::new("/usr/bin/ls"),
        Path::new("/usr/local/bin/something"),
        Path::new("/bin/sh"),
        Path::new("/sbin/mount"),
    ] {
        expect_protected(cleaner.delete_file(p, DeletionMode::PermanentDelete), p);
    }
}

#[test]
fn rejects_private_var_db_single_delete() {
    let cleaner = Cleaner::new();
    let p = Path::new("/private/var/db/dslocal/nodes");
    expect_protected(cleaner.delete_file(p, DeletionMode::PermanentDelete), p);
}

#[test]
fn rejects_library_apple_and_utilities_single_delete() {
    let cleaner = Cleaner::new();
    for p in [
        Path::new("/Library/Apple/System/Library"),
        Path::new("/Applications/Utilities/Terminal.app"),
    ] {
        expect_protected(cleaner.delete_file(p, DeletionMode::PermanentDelete), p);
    }
}

#[test]
fn rejects_user_ssh_directory_single_delete() {
    let Some(home) = emerald_core::home_dir() else {
        eprintln!("home_dir() returned None — skipping user-sensitive assertions");
        return;
    };
    let cleaner = Cleaner::new();
    // The directory itself is protected (files inside are the cleaner's call).
    let ssh = home.join(".ssh");
    expect_protected(
        cleaner.delete_file(&ssh, DeletionMode::PermanentDelete),
        &ssh,
    );
    let gnupg = home.join(".gnupg");
    expect_protected(
        cleaner.delete_file(&gnupg, DeletionMode::PermanentDelete),
        &gnupg,
    );
}

#[test]
fn rejects_user_documents_and_desktop_single_delete() {
    let Some(home) = emerald_core::home_dir() else {
        return;
    };
    let cleaner = Cleaner::new();
    for dir in [
        home.join("Documents"),
        home.join("Desktop"),
        home.join("Pictures"),
        home.join("Music"),
        home.join("Movies"),
        home.join(".config"),
    ] {
        expect_protected(
            cleaner.delete_file(&dir, DeletionMode::PermanentDelete),
            &dir,
        );
    }
}

// ── Batch API (Cleaner::cleanup → BatchCleaner::{delete,move_to_trash}) ──

#[test]
fn batch_plan_rejects_protected_paths_before_deletion() {
    let files = vec![
        file_info("/System/Library/Frameworks/Foo.framework"),
        file_info("/usr/bin/ls"),
        file_info("/sbin/mount"),
    ];

    let cleaner = Cleaner::new();
    let error = cleaner
        .prepare_cleanup(
            &files,
            &CleanupOptions::permanent(),
            MutationScope::confined_to("/").unwrap(),
        )
        .expect_err("protected paths must be rejected before a plan is issued");

    assert!(matches!(error, CleanError::ProtectedPath { .. }));
}

#[test]
fn force_option_does_not_bypass_protected_paths() {
    let files = vec![file_info("/System/Library/CoreServices")];

    // force = true makes the cleaner skip `is_safe_to_delete` filtering —
    // but must NOT bypass the protected-path guard.
    let opts = CleanupOptions {
        force: true,
        ..CleanupOptions::permanent()
    };

    let cleaner = Cleaner::new();
    let error = cleaner
        .prepare_cleanup(&files, &opts, MutationScope::confined_to("/").unwrap())
        .expect_err("force must not issue a protected-path plan");

    assert!(matches!(error, CleanError::ProtectedPath { .. }));
}

#[test]
fn trash_cleanup_also_guards_protected_paths() {
    let files = vec![file_info("/usr/lib/libSystem.B.dylib")];

    let cleaner = Cleaner::new();
    let error = cleaner
        .prepare_cleanup(
            &files,
            &CleanupOptions::safe(),
            MutationScope::confined_to("/").unwrap(),
        )
        .expect_err("Trash must not issue a protected-path plan");

    assert!(matches!(error, CleanError::ProtectedPath { .. }));
}

// ── Path-traversal / substring regression (§0.1) ──────────────────────────

#[test]
fn substring_lookalikes_are_not_protected() {
    let deleter = SafeDeleter::new();
    // `/Systemx` must NOT be treated as starting with `/System` — component match.
    assert!(!deleter.is_protected(Path::new("/Systemx/anything")));
    assert!(!deleter.is_protected(Path::new("/users/test")));
    assert!(!deleter.is_protected(Path::new("/usrlocal/bin")));
    assert!(!deleter.is_protected(Path::new("/binary/file")));
}

#[test]
fn sensitive_dir_contents_fall_through_to_component_cleaners() {
    let Some(home) = emerald_core::home_dir() else {
        return;
    };
    let deleter = SafeDeleter::new();
    // Document containers are protected but nested files are not — specific
    // cleaners (Mail, Privacy, Trash) / explicit user actions decide inside.
    assert!(!deleter.is_protected(&home.join("Documents/report.txt")));
    // Credential stores protect ALL contents — the app must never be able to
    // delete a key / known_hosts even if a scanner mis-marks it.
    assert!(deleter.is_protected(&home.join(".ssh/known_hosts")));
    assert!(deleter.is_protected(&home.join(".gnupg/secring.gpg")));
}

// ── Custom protected paths via SafeDeleter ───────────────────────────────

#[test]
fn custom_protected_path_blocks_descendants() {
    let tmp = tempfile::TempDir::new().unwrap();
    let protected_root = tmp.path().join("user-pinned");
    std::fs::create_dir_all(&protected_root).unwrap();
    let child = protected_root.join("file.txt");
    std::fs::write(&child, b"irreplaceable").unwrap();

    let mut deleter = SafeDeleter::new();
    deleter.add_protected_path(protected_root.clone());

    // Both the root and a descendant must be refused.
    let err = deleter
        .delete(&protected_root, DeletionMode::PermanentDelete)
        .expect_err("custom-protected root must reject");
    assert!(matches!(err, CleanError::ProtectedPath { .. }));

    let err = deleter
        .delete(&child, DeletionMode::PermanentDelete)
        .expect_err("descendant of custom-protected path must reject");
    assert!(matches!(err, CleanError::ProtectedPath { .. }));

    // File is still on disk.
    assert!(child.exists());
}

// ── Non-existent siblings should succeed (no protection, no crash) ────────

#[test]
fn non_protected_non_existent_path_is_graceful_noop() {
    let tmp = tempfile::TempDir::new().unwrap();
    let ghost = tmp.path().join("ghost-file.tmp");
    let cleaner = Cleaner::new();
    cleaner
        .delete_file(&ghost, DeletionMode::PermanentDelete)
        .expect("non-existent non-protected file must be a noop, not an error");
}
