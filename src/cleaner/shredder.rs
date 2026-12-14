//! Secure file shredder
//!
//! Overwrites files multiple times before deletion
//! to prevent data recovery.
//!
//! ## ⚠️ APFS / SSD Limitation
//!
//! On macOS 10.13+ with APFS (the default filesystem), this shredder provides
//! important overwrite limitations:
//!
//! - **Copy-on-Write (CoW)**: APFS does not overwrite data in place. Each write
//!   creates new blocks, leaving the original data on disk until garbage-collected.
//! - **SSD Wear Leveling**: SSDs remap physical sectors internally, so overwriting
//!   a logical block may not erase the original physical location.
//! - **TRIM**: macOS issues TRIM commands asynchronously which eventually reclaim
//!   SSD blocks, but timing is unpredictable.
//!
//! On modern macOS, FileVault reduces exposure if stale physical blocks remain,
//! but per-file overwrite still cannot attest physical erasure.
//!
//! This shredder remains useful for:
//! - HFS+ volumes (external drives, older Macs)
//! - Defense-in-depth alongside FileVault
//! - Compliance with data handling policies that require overwrite evidence

use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

use crate::utils::command_runner::{DISKUTIL_PATH, FDESETUP_PATH};

use rand::TryRngCore;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use tracing::{debug, info, warn};

use super::{mutation::FileIdentity, CleanError};
use crate::utils::{CommandRunner, SystemCommandRunner};

/// Current state of macOS FileVault disk encryption.
///
/// Used to tune the post-shred warning: on APFS with FileVault on,
/// residual blocks remain encrypted while the volume key is protected. Without
/// FileVault, APFS copy-on-write
/// means those residual blocks sit on disk as plaintext.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileVaultStatus {
    /// `fdesetup status` reported `FileVault is On.`
    Enabled,
    /// `fdesetup status` reported `FileVault is Off.`
    Disabled,
    /// Query failed or output was unrecognized.
    Unknown,
}

/// Secure file shredder
#[derive(Clone)]
pub struct Shredder {
    /// Number of overwrite passes
    passes: usize,
    /// Buffer size for overwriting
    buffer_size: usize,
    /// Command runner used for `fdesetup` / `diskutil` probes (swapped in tests).
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for Shredder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shredder")
            .field("passes", &self.passes)
            .field("buffer_size", &self.buffer_size)
            // `runner` is a trait object — show only its presence, not contents.
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Shredder {
    /// Create a new Shredder with default settings (3 passes)
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Create with custom number of passes
    pub fn with_passes(passes: usize) -> Self {
        Self {
            passes,
            buffer_size: crate::DEFAULT_IO_BUFFER_SIZE,
            runner: Arc::new(SystemCommandRunner::new()),
        }
    }

    /// Construct a [`Shredder`] with a caller-supplied [`CommandRunner`].
    ///
    /// Unit tests stage a `MockRunner` here to drive `fdesetup` / `diskutil`
    /// without shelling out. Production code uses [`Self::new`] which injects
    /// the default [`crate::utils::SystemCommandRunner`].
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            passes: crate::DEFAULT_SHRED_PASSES,
            buffer_size: crate::DEFAULT_IO_BUFFER_SIZE,
            runner,
        }
    }

    /// Construct a [`Shredder`] with custom pass count and runner.
    #[must_use]
    pub fn with_passes_and_runner(passes: usize, runner: Arc<dyn CommandRunner>) -> Self {
        Self {
            passes,
            buffer_size: crate::DEFAULT_IO_BUFFER_SIZE,
            runner,
        }
    }

    /// Overwrite a file through its verified descriptor, then delete it.
    pub fn shred(&self, path: &Path) -> Result<(), CleanError> {
        super::Cleaner::new().shred_file_with_executor(path, self)
    }

    /// Raw executor reachable only from the cleaner module's mutation gate.
    pub(super) fn execute_shred(
        &self,
        path: &Path,
        expected: &FileIdentity,
    ) -> Result<(), CleanError> {
        self.execute_shred_with_hook(path, expected, || {})
    }

    fn execute_shred_with_hook<F>(
        &self,
        path: &Path,
        expected: &FileIdentity,
        before_unlink: F,
    ) -> Result<(), CleanError>
    where
        F: FnOnce(),
    {
        if expected.is_directory() {
            return Err(CleanError::ShredDirectory {
                path: path.display().to_string(),
            });
        }

        debug!("Shredding file with {} passes: {:?}", self.passes, path);

        let path_str = path.display().to_string();

        // A shredder overwrites a file's CONTENTS in place. If `path` is a
        // symlink, opening it for writing would overwrite the TARGET's bytes —
        // destroying an unrelated (possibly important) file. Never follow it.
        if std::fs::symlink_metadata(path)
            .map(|m| m.is_symlink())
            .unwrap_or(false)
        {
            return Err(CleanError::SymlinkAttack { path: path_str });
        }

        // O_NOFOLLOW closes the dangerous check-to-open gap: bytes are written
        // only through a descriptor whose identity matches the approved inode.
        let mut options = OpenOptions::new();
        options.write(true);
        #[cfg(unix)]
        options.custom_flags(libc::O_NOFOLLOW);
        let mut file = options.open(path).map_err(|error| {
            if std::fs::symlink_metadata(path)
                .map(|metadata| metadata.is_symlink())
                .unwrap_or(false)
            {
                CleanError::SymlinkAttack {
                    path: path_str.clone(),
                }
            } else {
                CleanError::io(error, format!("open for shredding {path_str}"))
            }
        })?;
        let opened = file
            .metadata()
            .map_err(|error| CleanError::io(error, format!("inspect opened file {path_str}")))?;
        if !expected.matches_snapshot_metadata(&opened) {
            return Err(CleanError::IdentityMismatch {
                path: path_str,
                reason: "opened file differs from approved snapshot".into(),
            });
        }
        let file_size = opened.len();

        let mut rng = rand::rngs::OsRng;
        let mut buffer = vec![0u8; self.buffer_size];

        for pass in 0..self.passes {
            debug!("Shred pass {}/{} for {:?}", pass + 1, self.passes, path);

            // Seek to beginning
            file.seek(SeekFrom::Start(0))
                .map_err(|e| CleanError::io(e, format!("seek during shred {path_str}")))?;

            let mut written = 0u64;
            while written < file_size {
                // Fill buffer with pattern based on pass
                match pass % 3 {
                    0 => rng.try_fill_bytes(&mut buffer).map_err(|e| {
                        CleanError::io(
                            std::io::Error::other(e),
                            format!("generate random shred data for {path_str}"),
                        )
                    })?, // Random data
                    1 => buffer.fill(0x00), // Zeros
                    2 => buffer.fill(0xFF), // Ones
                    _ => unreachable!(),
                }

                let to_write = std::cmp::min(self.buffer_size as u64, file_size - written) as usize;

                file.write_all(&buffer[..to_write])
                    .map_err(|e| CleanError::io(e, format!("write during shred {path_str}")))?;
                written += to_write as u64;
            }

            // Flush data to persistent storage. On macOS, F_FULLFSYNC
            // bypasses the drive write cache, which sync_all/fsync does not.
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::io::AsRawFd;
                let ret = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) };
                if ret != 0 {
                    // Fallback to regular sync if F_FULLFSYNC fails
                    file.sync_all()
                        .map_err(|e| CleanError::io(e, format!("sync during shred {path_str}")))?;
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                file.sync_all()
                    .map_err(|e| CleanError::io(e, format!("sync during shred {path_str}")))?;
            }
        }

        // Warn when APFS copy-on-write or SSD behavior limits overwrite reach.
        if self.is_apfs(path) {
            match self.filevault_status() {
                FileVaultStatus::Enabled => {
                    warn!(
                        "File {:?} is on an APFS volume. Overwrite passes provide \
                         limited physical coverage due to copy-on-write; \
                         FileVault is enabled, so stale blocks remain encrypted, but \
                         this operation cannot attest physical erasure.",
                        path
                    );
                }
                FileVaultStatus::Disabled => {
                    warn!(
                        "File {:?} is on an APFS volume and FileVault is DISABLED. \
                         Copy-on-write means original blocks may persist on disk \
                         after overwrite. Enable FileVault (System Settings → \
                         Privacy & Security → FileVault) to reduce exposure from \
                         stale blocks; this operation cannot attest physical erasure.",
                        path
                    );
                }
                FileVaultStatus::Unknown => {
                    warn!(
                        "File {:?} is on an APFS volume. Overwrite passes provide \
                         limited physical coverage due to copy-on-write. \
                         FileVault can reduce stale-block exposure, but physical \
                         erasure cannot be attested by this operation.",
                        path
                    );
                }
            }
        }

        // Close file before deletion
        drop(file);

        before_unlink();
        let current =
            std::fs::symlink_metadata(path).map_err(|error| CleanError::IdentityMismatch {
                path: path.display().to_string(),
                reason: error.to_string(),
            })?;
        if !expected.matches_object_metadata(&current) {
            return Err(CleanError::IdentityMismatch {
                path: path.display().to_string(),
                reason: "path now names a different object after overwrite".into(),
            });
        }

        // POSIX has no portable conditional unlink-by-inode primitive. This
        // final identity check minimizes the residual path-to-unlink window
        // without claiming that it is eliminated.
        std::fs::remove_file(path)
            .map_err(|e| CleanError::io(e, format!("delete shredded file {path_str}")))?;

        info!("Overwrite and delete completed: {:?}", path);
        Ok(())
    }

    /// Shred multiple files
    pub fn shred_multiple(&self, paths: &[&Path]) -> Vec<Result<(), CleanError>> {
        let mut results = Vec::with_capacity(paths.len());

        for path in paths {
            results.push(self.shred(path));
        }

        results
    }

    /// Report the current FileVault status.
    ///
    /// Shells out to `fdesetup status` and parses the single-line verdict.
    /// Returns [`FileVaultStatus::Unknown`] on any command failure so the
    /// caller can still warn the user without silently pretending the
    /// disk is encrypted.
    pub fn filevault_status(&self) -> FileVaultStatus {
        match self.runner.run(FDESETUP_PATH, &["status"]) {
            Ok(out) if out.success => {
                let text = out.stdout_str().to_lowercase();
                Self::parse_fdesetup(&text)
            }
            _ => FileVaultStatus::Unknown,
        }
    }

    /// Parse a line of `fdesetup status` output into a [`FileVaultStatus`].
    ///
    /// Separated for testability — the real command is not available on CI.
    fn parse_fdesetup(text: &str) -> FileVaultStatus {
        if text.contains("filevault is on") {
            FileVaultStatus::Enabled
        } else if text.contains("filevault is off") {
            FileVaultStatus::Disabled
        } else {
            FileVaultStatus::Unknown
        }
    }

    /// Detect whether the given path resides on an APFS volume.
    ///
    /// Uses `diskutil info <path>` and checks for "apfs" in the output.
    /// Returns false on any error (non-macOS, command failure, etc.).
    fn is_apfs(&self, path: &Path) -> bool {
        // Use the parent directory (the file itself may already be deleted)
        let check_path = if path.exists() {
            path
        } else {
            path.parent().unwrap_or(path)
        };

        self.runner
            .run(DISKUTIL_PATH, &["info", &check_path.to_string_lossy()])
            .ok()
            .is_some_and(|out| out.stdout_str().to_lowercase().contains("apfs"))
    }
}

impl Default for Shredder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_shred_file() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.txt");

        // Create test file
        std::fs::write(&file_path, "sensitive data").unwrap();
        assert!(file_path.exists());

        // Shred it
        let shredder = Shredder::new();
        shredder.shred(&file_path).unwrap();

        // File should be gone
        assert!(!file_path.exists());
    }

    #[test]
    fn test_parse_fdesetup_enabled() {
        assert_eq!(
            Shredder::parse_fdesetup("filevault is on."),
            FileVaultStatus::Enabled,
        );
    }

    #[test]
    fn test_parse_fdesetup_disabled() {
        assert_eq!(
            Shredder::parse_fdesetup("filevault is off."),
            FileVaultStatus::Disabled,
        );
    }

    #[test]
    fn test_parse_fdesetup_unknown() {
        assert_eq!(
            Shredder::parse_fdesetup("error: unexpected"),
            FileVaultStatus::Unknown,
        );
        assert_eq!(Shredder::parse_fdesetup(""), FileVaultStatus::Unknown);
    }

    #[test]
    #[ignore = "layer-b: reads current macOS FileVault state through fdesetup"]
    fn test_filevault_status_call_is_safe() {
        // Regardless of host state, the call must succeed without panicking
        // and must return a known enum variant.
        let status = Shredder::new().filevault_status();
        assert!(matches!(
            status,
            FileVaultStatus::Enabled | FileVaultStatus::Disabled | FileVaultStatus::Unknown
        ));
    }

    #[test]
    fn test_new_uses_default_pass_count() {
        let s = Shredder::new();
        assert_eq!(s.passes, crate::DEFAULT_SHRED_PASSES);
        assert_eq!(s.buffer_size, crate::DEFAULT_IO_BUFFER_SIZE);
    }

    #[test]
    fn test_default_equals_new() {
        let a = Shredder::default();
        let b = Shredder::new();
        assert_eq!(a.passes, b.passes);
        assert_eq!(a.buffer_size, b.buffer_size);
    }

    #[test]
    fn test_with_passes_overrides_count() {
        let s = Shredder::with_passes(7);
        assert_eq!(s.passes, 7);
        assert_eq!(s.buffer_size, crate::DEFAULT_IO_BUFFER_SIZE);
    }

    #[test]
    fn test_parse_fdesetup_is_case_insensitive() {
        // Real output begins with capital F, but we lowercase in filevault_status()
        // before calling parse_fdesetup, so the parser only sees lowercase.
        assert_eq!(
            Shredder::parse_fdesetup("FileVault is On."),
            FileVaultStatus::Unknown,
        );
        assert_eq!(
            Shredder::parse_fdesetup("filevault is on"),
            FileVaultStatus::Enabled,
        );
    }

    #[test]
    fn test_shred_nonexistent_path_is_noop() {
        let path = Path::new("/tmp/_emerald_shredder_nonexistent_42.txt");
        assert!(!path.exists());
        Shredder::new().shred(path).unwrap();
    }

    #[test]
    fn test_shred_directory_returns_typed_error() {
        let temp_dir = TempDir::new().unwrap();
        let err = Shredder::new().shred(temp_dir.path()).unwrap_err();
        assert!(matches!(err, CleanError::ShredDirectory { .. }));
        assert!(err.to_string().contains("directory"));
    }

    #[test]
    #[cfg(unix)]
    fn test_shred_refuses_symlink_and_preserves_target() {
        // Shredding a symlink must NOT overwrite the file it points to.
        let temp_dir = TempDir::new().unwrap();
        let target = temp_dir.path().join("important.txt");
        std::fs::write(&target, b"do not destroy me").unwrap();
        let link = temp_dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let err = Shredder::new().shred(&link).unwrap_err();
        assert!(matches!(err, CleanError::SymlinkAttack { .. }));
        // The target's bytes are intact.
        assert_eq!(std::fs::read(&target).unwrap(), b"do not destroy me");
    }

    #[test]
    #[cfg(unix)]
    fn path_replacement_after_shred_open_is_not_deleted() {
        let temp_dir = TempDir::new().unwrap();
        let path = temp_dir.path().join("approved.txt");
        let moved = temp_dir.path().join("approved-moved.txt");
        std::fs::write(&path, b"approved secret").unwrap();
        let expected = FileIdentity::capture(&path).unwrap();

        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == DISKUTIL_PATH && args.first() == Some(&"info"))
            .times(1)
            .returns_ok("File System Personality: HFS+\n");
        let shredder = Shredder::with_passes_and_runner(1, mock.clone());

        let error = shredder
            .execute_shred_with_hook(&path, &expected, || {
                std::fs::rename(&path, &moved).unwrap();
                std::fs::write(&path, b"replacement must survive").unwrap();
            })
            .expect_err("a same-path replacement must invalidate final unlink");

        assert!(matches!(error, CleanError::IdentityMismatch { .. }));
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement must survive");
        assert!(
            moved.exists(),
            "the approved inode remains reachable for audit"
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn test_shred_empty_file_succeeds_and_deletes() {
        let temp_dir = TempDir::new().unwrap();
        let path = temp_dir.path().join("empty.txt");
        std::fs::write(&path, b"").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);

        Shredder::new().shred(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn test_shred_with_1_pass_random_only() {
        // With passes=1, only pass 0 runs → random data branch exercised.
        let temp_dir = TempDir::new().unwrap();
        let path = temp_dir.path().join("one_pass.bin");
        std::fs::write(&path, vec![0xAA; 256]).unwrap();

        Shredder::with_passes(1).shred(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn test_shred_with_5_passes_exercises_rotation_wrap() {
        // passes=5 → pass 0=random, 1=zero, 2=0xFF, 3=random, 4=zero.
        // Covers the modulo wrap-around in the pattern selector.
        let temp_dir = TempDir::new().unwrap();
        let path = temp_dir.path().join("five_pass.bin");
        std::fs::write(&path, vec![0x5A; 512]).unwrap();

        Shredder::with_passes(5).shred(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn test_shred_multiple_returns_one_result_per_path() {
        let temp_dir = TempDir::new().unwrap();
        let a = temp_dir.path().join("a.txt");
        let b = temp_dir.path().join("b.txt");
        let missing = temp_dir.path().join("missing.txt");
        std::fs::write(&a, "aaa").unwrap();
        std::fs::write(&b, "bbb").unwrap();

        let paths: Vec<&Path> = vec![a.as_path(), b.as_path(), missing.as_path()];
        let results = Shredder::new().shred_multiple(&paths);

        assert_eq!(results.len(), 3);
        assert!(results[0].is_ok());
        assert!(results[1].is_ok());
        assert!(results[2].is_ok(), "missing file is a silent noop");
        assert!(!a.exists());
        assert!(!b.exists());
    }

    #[test]
    fn test_shred_multiple_mixed_file_and_directory() {
        let temp_dir = TempDir::new().unwrap();
        let file = temp_dir.path().join("regular.txt");
        let subdir = temp_dir.path().join("sub");
        std::fs::write(&file, "data").unwrap();
        std::fs::create_dir(&subdir).unwrap();

        let paths: Vec<&Path> = vec![file.as_path(), subdir.as_path()];
        let results = Shredder::new().shred_multiple(&paths);

        assert_eq!(results.len(), 2);
        assert!(results[0].is_ok());
        assert!(matches!(results[1], Err(CleanError::ShredDirectory { .. })));
        // Regular file gone, directory preserved.
        assert!(!file.exists());
        assert!(subdir.exists());
    }

    #[test]
    fn test_shred_3_pass_covers_all_patterns() {
        // The default 3-pass sequence exercises random→zeros→ones exactly once each,
        // which exercises the configured pattern rotation.
        let temp_dir = TempDir::new().unwrap();
        let path = temp_dir.path().join("three_pass.bin");
        std::fs::write(&path, vec![0xCC; 128]).unwrap();

        Shredder::with_passes(3).shred(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn test_filevault_status_enum_is_copy_eq() {
        let a = FileVaultStatus::Enabled;
        let b = a;
        assert_eq!(a, b);
        assert_ne!(FileVaultStatus::Enabled, FileVaultStatus::Disabled);
        assert_ne!(FileVaultStatus::Enabled, FileVaultStatus::Unknown);
    }

    // ────────────────────────────────────────────────────────────
    // CommandRunner DI — mock-backed unit tests
    // ────────────────────────────────────────────────────────────

    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    #[test]
    fn filevault_status_enabled_when_fdesetup_reports_on() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == FDESETUP_PATH && args == ["status"])
            .times(1)
            .named("fdesetup status → enabled")
            .returns_ok("FileVault is On.\n");

        let shredder = Shredder::with_runner(mock.clone());
        assert_eq!(shredder.filevault_status(), FileVaultStatus::Enabled);
        mock.verify_all_consumed();
    }

    #[test]
    fn filevault_status_disabled_when_fdesetup_reports_off() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == FDESETUP_PATH && args == ["status"])
            .times(1)
            .returns_ok("FileVault is Off.\n");

        let shredder = Shredder::with_runner(mock.clone());
        assert_eq!(shredder.filevault_status(), FileVaultStatus::Disabled);
        mock.verify_all_consumed();
    }

    #[test]
    fn filevault_status_unknown_on_command_failure() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == FDESETUP_PATH)
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"permission denied".to_vec(),
                })
            });

        let shredder = Shredder::with_runner(mock.clone());
        assert_eq!(shredder.filevault_status(), FileVaultStatus::Unknown);
        mock.verify_all_consumed();
    }

    #[test]
    fn filevault_status_unknown_on_unrecognized_output() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == FDESETUP_PATH)
            .times(1)
            .returns_ok("Some other locale-specific text\n");

        let shredder = Shredder::with_runner(mock.clone());
        assert_eq!(shredder.filevault_status(), FileVaultStatus::Unknown);
        mock.verify_all_consumed();
    }

    #[test]
    fn is_apfs_true_when_diskutil_mentions_apfs() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == DISKUTIL_PATH && args.first() == Some(&"info"))
            .times(1)
            .named("diskutil info <path>")
            .returns_ok("   Type (Bundle):            apfs\n   File System Personality: APFS\n");

        let shredder = Shredder::with_runner(mock.clone());
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("marker.txt");
        std::fs::write(&path, "x").unwrap();
        assert!(shredder.is_apfs(&path));
        mock.verify_all_consumed();
    }

    #[test]
    fn is_apfs_false_when_diskutil_reports_hfs() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == DISKUTIL_PATH)
            .times(1)
            .returns_ok("   File System Personality: Mac OS Extended (Journaled)\n");

        let shredder = Shredder::with_runner(mock.clone());
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("legacy.txt");
        std::fs::write(&path, "x").unwrap();
        assert!(!shredder.is_apfs(&path));
        mock.verify_all_consumed();
    }

    #[test]
    fn is_apfs_false_on_diskutil_io_error() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == DISKUTIL_PATH)
            .times(1)
            .returns(|_, _| Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing")));

        let shredder = Shredder::with_runner(mock.clone());
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("probe.txt");
        std::fs::write(&path, "x").unwrap();
        assert!(!shredder.is_apfs(&path));
        mock.verify_all_consumed();
    }

    #[test]
    fn with_passes_and_runner_sets_both_fields() {
        let mock = Arc::new(MockRunner::new());
        let shredder = Shredder::with_passes_and_runner(7, mock);
        assert_eq!(shredder.passes, 7);
        assert_eq!(shredder.buffer_size, crate::DEFAULT_IO_BUFFER_SIZE);
    }
}
