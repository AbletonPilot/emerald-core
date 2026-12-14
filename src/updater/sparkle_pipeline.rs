//! Sparkle install-pipeline primitives — atomic backup / swap / rollback.
//!
//! These are the building blocks of the full download → verify → install
//! flow (TODO §3.5b-2). Each function is independently testable so the final
//! orchestrator can compose them over real filesystem + signature-verification
//! primitives in a later wave.
//!
//! The staged filesystem contract is:
//!
//! 1. [`move_to_backup`] — move `target.app` aside into a scratch directory,
//!    returning a [`BackupHandle`]. The original location is now empty.
//! 2. caller validates + stages the replacement `.app` elsewhere, then calls
//!    [`install_replacement`] to atomically move it into `target`.
//! 3. [`strip_quarantine`] removes `com.apple.quarantine` so Gatekeeper does
//!    not re-prompt for the freshly-installed bundle.
//! 4. On success, [`BackupHandle::commit`] drops the backup; on any failure
//!    in steps 2–3, [`BackupHandle::restore`] rolls back to the original.
//!
//! All destructive operations are authorized by the central cleaner mutation
//! gate. This module supplies the update transaction semantics and paths.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use thiserror::Error;

use crate::cleaner::Cleaner;
use crate::utils::CommandRunner;

/// Errors returned by the Sparkle install pipeline.
///
/// Distinguishes recoverable IO errors from contract violations (missing
/// target, pre-existing target) so orchestrators can decide whether to roll
/// back or retry.
#[derive(Debug, Error)]
pub enum SparkleInstallError {
    /// `target` must exist before [`move_to_backup`] is called.
    #[error("target app bundle missing: {path}")]
    TargetMissing { path: PathBuf },

    /// `replacement` must exist before [`install_replacement`] is called.
    #[error("replacement app bundle missing: {path}")]
    ReplacementMissing { path: PathBuf },

    /// `target` must be empty before [`install_replacement`] (use
    /// [`move_to_backup`] first).
    #[error("target path already occupied: {path}")]
    TargetAlreadyExists { path: PathBuf },

    /// A filesystem op — usually `rename`, `create_dir_all`, `remove_*`.
    #[error("filesystem error: {0}")]
    Io(#[from] io::Error),

    /// Identity/scope validation or execution failure from the mutation gate.
    #[error("filesystem mutation rejected: {0}")]
    Mutation(#[from] crate::cleaner::CleanError),

    /// `xattr -dr com.apple.quarantine` exited non-zero.
    #[error("quarantine strip failed: {reason}")]
    QuarantineStrip { reason: String },
}

/// RAII-style handle to a moved-aside app bundle.
///
/// While the handle is alive, `original_path` has been vacated and the bytes
/// live at `backup_path`. Call either [`Self::commit`] (the new install
/// succeeded — delete the backup) or [`Self::restore`] (roll back — move the
/// backup back into `original_path`).
///
/// The handle is not `Drop`-automatic on purpose: silently restoring on drop
/// would mask bugs where the caller forgot to commit. The orchestrator must
/// explicitly terminate every handle.
#[derive(Debug)]
pub struct BackupHandle {
    /// Original location of the app bundle. Will be empty until
    /// [`install_replacement`] populates it or [`Self::restore`] repopulates
    /// it with the backup.
    pub original_path: PathBuf,
    /// Scratch location holding the original bytes.
    pub backup_path: PathBuf,
}

impl BackupHandle {
    /// Move the backup bytes back into the original location.
    ///
    /// If something is currently occupying `original_path` (e.g. a half-
    /// staged replacement), it is removed first. Useful when an install step
    /// fails mid-way and we want to leave the filesystem as we found it.
    pub fn restore(self) -> Result<(), SparkleInstallError> {
        if self.original_path.exists() {
            remove_path(&self.original_path)?;
        }
        Cleaner::new().move_path(&self.backup_path, &self.original_path)?;
        Ok(())
    }

    /// Drop the backup — the orchestrator asserts the install succeeded.
    pub fn commit(self) -> Result<(), SparkleInstallError> {
        if self.backup_path.exists() {
            remove_path(&self.backup_path)?;
        }
        Ok(())
    }
}

/// Move `target` (an existing `.app` bundle or file) aside into `backup_root`.
///
/// Creates `backup_root` if missing. If a stale backup already sits at the
/// destination (e.g. from a previously aborted run), it is removed first so
/// the atomic rename succeeds.
pub fn move_to_backup(
    target: &Path,
    backup_root: &Path,
) -> Result<BackupHandle, SparkleInstallError> {
    if !target.exists() {
        return Err(SparkleInstallError::TargetMissing {
            path: target.to_path_buf(),
        });
    }
    fs::create_dir_all(backup_root)?;
    let file_name = target.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("target path has no file name: {}", target.display()),
        )
    })?;
    let backup_path = backup_root.join(file_name);
    if backup_path.exists() {
        remove_path(&backup_path)?;
    }
    Cleaner::new().move_path(target, &backup_path)?;
    Ok(BackupHandle {
        original_path: target.to_path_buf(),
        backup_path,
    })
}

/// Atomically move `replacement` into `target`.
///
/// `replacement` must exist and `target` must NOT — call [`move_to_backup`]
/// first. Creates any missing parent directories of `target`.
pub fn install_replacement(replacement: &Path, target: &Path) -> Result<(), SparkleInstallError> {
    if !replacement.exists() {
        return Err(SparkleInstallError::ReplacementMissing {
            path: replacement.to_path_buf(),
        });
    }
    if target.exists() {
        return Err(SparkleInstallError::TargetAlreadyExists {
            path: target.to_path_buf(),
        });
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    Cleaner::new().move_path(replacement, target)?;
    Ok(())
}

/// Recursively remove the `com.apple.quarantine` xattr from `path`.
///
/// Invokes `xattr -dr com.apple.quarantine <path>` via the injected
/// [`CommandRunner`] so tests can fake the binary without shelling out.
/// Non-zero exit is surfaced as [`SparkleInstallError::QuarantineStrip`].
pub fn strip_quarantine(
    path: &Path,
    runner: &Arc<dyn CommandRunner>,
) -> Result<(), SparkleInstallError> {
    let path_str = path.to_string_lossy();
    let out = runner
        .run("xattr", &["-dr", "com.apple.quarantine", &path_str])
        .map_err(|e| SparkleInstallError::QuarantineStrip {
            reason: format!("xattr invocation failed: {e}"),
        })?;
    if !out.success {
        return Err(SparkleInstallError::QuarantineStrip {
            reason: out.stderr_str().trim().to_string(),
        });
    }
    Ok(())
}

/// Small helper — remove a path whether it's a file or directory.
fn remove_path(path: &Path) -> io::Result<()> {
    Cleaner::new()
        .delete_file(path, crate::cleaner::DeletionMode::PermanentDelete)
        .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::CommandOutput;

    /// Minimal in-memory CommandRunner for pipeline tests. Records nothing;
    /// just returns a pre-canned success/failure.
    struct FakeRunner {
        success: bool,
        stderr: &'static [u8],
    }

    impl CommandRunner for FakeRunner {
        fn run(&self, _program: &str, _args: &[&str]) -> io::Result<CommandOutput> {
            Ok(CommandOutput {
                status_code: Some(if self.success { 0 } else { 1 }),
                success: self.success,
                stdout: Vec::new(),
                stderr: self.stderr.to_vec(),
            })
        }
    }

    fn stage_app(parent: &Path, name: &str, marker_contents: &[u8]) -> PathBuf {
        let app = parent.join(name);
        fs::create_dir_all(app.join("Contents")).unwrap();
        fs::write(app.join("Contents/marker"), marker_contents).unwrap();
        app
    }

    // ─── move_to_backup ──────────────────────────────────────────────────

    #[test]
    fn move_to_backup_relocates_app_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let app = stage_app(tmp.path(), "Test.app", b"payload");

        let backup_root = tmp.path().join(".backup");
        let handle = move_to_backup(&app, &backup_root).unwrap();

        assert!(!app.exists(), "original must be vacated");
        assert_eq!(
            fs::read(handle.backup_path.join("Contents/marker")).unwrap(),
            b"payload"
        );
    }

    #[test]
    fn move_to_backup_overwrites_stale_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let app = stage_app(tmp.path(), "Test.app", b"fresh");
        let backup_root = tmp.path().join(".backup");
        // Stage a leftover from a previous aborted run.
        fs::create_dir_all(backup_root.join("Test.app/stale")).unwrap();
        fs::write(backup_root.join("Test.app/stale/old"), b"aborted").unwrap();

        let handle = move_to_backup(&app, &backup_root).unwrap();
        // Stale backup must be gone; fresh bytes now sit there.
        assert!(!handle.backup_path.join("stale").exists());
        assert_eq!(
            fs::read(handle.backup_path.join("Contents/marker")).unwrap(),
            b"fresh"
        );
    }

    #[test]
    fn move_to_backup_fails_when_target_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("NoSuch.app");
        let backup_root = tmp.path().join(".backup");
        let err = move_to_backup(&missing, &backup_root).unwrap_err();
        assert!(matches!(err, SparkleInstallError::TargetMissing { .. }));
    }

    // ─── BackupHandle::restore / commit ──────────────────────────────────

    #[test]
    fn restore_puts_backup_back_at_original_path() {
        let tmp = tempfile::tempdir().unwrap();
        let app = stage_app(tmp.path(), "Test.app", b"v1");
        let backup_root = tmp.path().join(".backup");
        let handle = move_to_backup(&app, &backup_root).unwrap();
        assert!(!app.exists());

        handle.restore().unwrap();
        assert_eq!(fs::read(app.join("Contents/marker")).unwrap(), b"v1");
    }

    #[test]
    fn restore_replaces_leftover_at_original_path() {
        // install_replacement half-succeeded and left a partial .app at the
        // original location — restore must clear it first, then put the
        // backup back.
        let tmp = tempfile::tempdir().unwrap();
        let app = stage_app(tmp.path(), "Test.app", b"v1");
        let backup_root = tmp.path().join(".backup");
        let handle = move_to_backup(&app, &backup_root).unwrap();

        // Simulate a partial stage leaking into the original location.
        fs::create_dir_all(app.join("Contents")).unwrap();
        fs::write(app.join("Contents/marker"), b"partial").unwrap();

        handle.restore().unwrap();
        assert_eq!(fs::read(app.join("Contents/marker")).unwrap(), b"v1");
    }

    #[test]
    fn commit_deletes_backup_after_install() {
        let tmp = tempfile::tempdir().unwrap();
        let app = stage_app(tmp.path(), "Test.app", b"v1");
        let backup_root = tmp.path().join(".backup");
        let handle = move_to_backup(&app, &backup_root).unwrap();
        let backup_path = handle.backup_path.clone();

        handle.commit().unwrap();
        assert!(!backup_path.exists(), "backup must be deleted on commit");
    }

    #[test]
    fn commit_is_noop_when_backup_already_vanished() {
        let tmp = tempfile::tempdir().unwrap();
        let app = stage_app(tmp.path(), "Test.app", b"v1");
        let backup_root = tmp.path().join(".backup");
        let handle = move_to_backup(&app, &backup_root).unwrap();
        // External process removed the backup — commit must still succeed.
        fs::remove_dir_all(&handle.backup_path).unwrap();
        handle.commit().unwrap();
    }

    // ─── install_replacement ─────────────────────────────────────────────

    #[test]
    fn install_replacement_moves_into_target() {
        let tmp = tempfile::tempdir().unwrap();
        let staged = stage_app(&tmp.path().join("staged"), "Test.app", b"v2");
        let target = tmp.path().join("Applications/Test.app");

        install_replacement(&staged, &target).unwrap();

        assert!(!staged.exists(), "replacement must be consumed");
        assert_eq!(fs::read(target.join("Contents/marker")).unwrap(), b"v2");
    }

    #[test]
    fn install_replacement_fails_when_replacement_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("staged/NoSuch.app");
        let target = tmp.path().join("Applications/Target.app");
        let err = install_replacement(&missing, &target).unwrap_err();
        assert!(matches!(
            err,
            SparkleInstallError::ReplacementMissing { .. }
        ));
    }

    #[test]
    fn install_replacement_refuses_overwriting_existing_target() {
        let tmp = tempfile::tempdir().unwrap();
        let staged = stage_app(&tmp.path().join("staged"), "Test.app", b"v2");
        let target = stage_app(tmp.path(), "Test.app", b"occupied");

        let err = install_replacement(&staged, &target).unwrap_err();
        assert!(
            matches!(err, SparkleInstallError::TargetAlreadyExists { .. }),
            "must refuse to overwrite, got {err:?}"
        );
        // Target must be untouched.
        assert_eq!(
            fs::read(target.join("Contents/marker")).unwrap(),
            b"occupied"
        );
    }

    // ─── Full cycle happy / sad paths ────────────────────────────────────

    #[test]
    fn happy_path_backup_install_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let app = stage_app(&tmp.path().join("Apps"), "Test.app", b"v1");
        let staged = stage_app(&tmp.path().join("staged"), "Test.app", b"v2");
        let backup_root = tmp.path().join(".backup");

        let handle = move_to_backup(&app, &backup_root).unwrap();
        install_replacement(&staged, &app).unwrap();
        handle.commit().unwrap();

        assert_eq!(fs::read(app.join("Contents/marker")).unwrap(), b"v2");
    }

    #[test]
    fn sad_path_rollback_preserves_original() {
        let tmp = tempfile::tempdir().unwrap();
        let app = stage_app(&tmp.path().join("Apps"), "Test.app", b"v1");
        let backup_root = tmp.path().join(".backup");

        let handle = move_to_backup(&app, &backup_root).unwrap();
        // Replacement does not exist — install step fails.
        let missing = tmp.path().join("staged/NoSuch.app");
        let err = install_replacement(&missing, &app).unwrap_err();
        assert!(matches!(
            err,
            SparkleInstallError::ReplacementMissing { .. }
        ));

        handle.restore().unwrap();
        assert_eq!(
            fs::read(app.join("Contents/marker")).unwrap(),
            b"v1",
            "rollback must restore original bytes"
        );
    }

    // ─── strip_quarantine ────────────────────────────────────────────────

    #[test]
    fn strip_quarantine_success_when_xattr_exits_zero() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Test.app");
        fs::create_dir_all(&app).unwrap();

        let runner: Arc<dyn CommandRunner> = Arc::new(FakeRunner {
            success: true,
            stderr: b"",
        });
        strip_quarantine(&app, &runner).unwrap();
    }

    #[test]
    fn strip_quarantine_surfaces_nonzero_exit_as_error() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Test.app");
        fs::create_dir_all(&app).unwrap();

        let runner: Arc<dyn CommandRunner> = Arc::new(FakeRunner {
            success: false,
            stderr: b"xattr: [Errno 93] Attribute not found",
        });
        let err = strip_quarantine(&app, &runner).unwrap_err();
        match err {
            SparkleInstallError::QuarantineStrip { reason } => {
                assert!(reason.contains("Attribute not found"), "got: {reason}");
            }
            other => panic!("expected QuarantineStrip error, got {other:?}"),
        }
    }
}
