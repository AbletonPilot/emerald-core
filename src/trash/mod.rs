//! Trash bins cleaner
//!
//! Cleans all trash bins on macOS:
//! - User Trash (~/.Trash)
//! - External volumes (.Trashes)
//! - System Trash (/Volumes/*/.Trashes)

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};
use walkdir::WalkDir;

use crate::cleaner::Cleaner;

/// Trash bin info
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrashBin {
    pub path: PathBuf,
    pub size: u64,
    pub file_count: usize,
    /// Exact top-level entries that existed when this bin was scanned.
    /// Smart Care binds mutation previews to these objects rather than
    /// retaining authority to enumerate the bin again at execution time.
    #[serde(default)]
    pub entries: Vec<TrashEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashEntry {
    pub path: PathBuf,
    pub size: u64,
    /// Stable top-level object identity captured by the Trash scan. It is an
    /// in-process capability input, never part of serialized scan output.
    #[serde(skip, default)]
    pub(crate) identity: Option<crate::cleaner::FileIdentity>,
}

impl TrashEntry {
    pub(crate) fn capture(path: PathBuf, size: u64) -> std::io::Result<Self> {
        let identity = crate::cleaner::FileIdentity::capture(&path)?;
        Ok(Self {
            path,
            size,
            identity: Some(identity),
        })
    }
}

/// Trash bins cleaner
#[derive(Debug, Clone)]
pub struct TrashCleaner {
    home_dir: PathBuf,
}

impl Default for TrashCleaner {
    fn default() -> Self {
        Self::new()
    }
}

impl TrashCleaner {
    pub fn new() -> Self {
        let home_dir = crate::home_dir().unwrap_or_else(|| {
            tracing::warn!("Cannot determine home directory for TrashCleaner; trash scanning may be incomplete");
            PathBuf::from("/tmp/emerald-fallback")
        });
        Self { home_dir }
    }

    /// Scan all trash bins
    pub fn scan_trash_bins(&self) -> Result<Vec<TrashBin>> {
        info!("Scanning trash bins");

        let mut bins = Vec::new();
        let mut permission_errors = Vec::new();

        // User trash
        let user_trash = self.home_dir.join(".Trash");
        // Check if directory exists (without requiring read permission)
        match fs::metadata(&user_trash) {
            Ok(metadata) if metadata.is_dir() => {
                match self.scan_trash_bin(&user_trash) {
                    Ok(Some(bin)) => bins.push(bin),
                    Ok(None) => {} // Empty trash
                    Err(e) => {
                        warn!("Failed to scan user trash: {}", e);
                        permission_errors.push(format!("User Trash: {e}"));
                    }
                }
            }
            Err(e) => {
                warn!("Cannot access user trash: {}", e);
                permission_errors.push("User Trash: Permission denied".to_string());
            }
            _ => {}
        }

        // Volume trash bins
        let volumes = PathBuf::from("/Volumes");
        if volumes.exists() {
            if let Ok(entries) = fs::read_dir(&volumes) {
                for entry in entries.flatten() {
                    let volume_path = entry.path();

                    // Check .Trashes folder on each volume
                    let trashes = volume_path.join(".Trashes");
                    if trashes.exists() {
                        // Each user has a subfolder by UID
                        if let Ok(uid_entries) = fs::read_dir(&trashes) {
                            for uid_entry in uid_entries.flatten() {
                                let trash_path = uid_entry.path();
                                if trash_path.is_dir() {
                                    match self.scan_trash_bin(&trash_path) {
                                        Ok(Some(bin)) => bins.push(bin),
                                        Ok(None) => {}
                                        Err(e) => {
                                            warn!(
                                                "Failed to scan trash on volume {:?}: {}",
                                                volume_path, e
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        info!("Found {} trash bins", bins.len());

        // If we have permission errors and no bins, return error
        if !permission_errors.is_empty() && bins.is_empty() {
            warn!("Permission errors encountered:");
            for err in &permission_errors {
                warn!("  - {}", err);
            }
            bail!("Full Disk Access required to scan trash bins");
        }

        // If we have some bins but also some permission errors, just warn
        if !permission_errors.is_empty() {
            warn!("Some trash bins could not be accessed:");
            for err in &permission_errors {
                warn!("  - {}", err);
            }
        }

        Ok(bins)
    }

    /// Scan a single trash bin
    fn scan_trash_bin(&self, path: &Path) -> Result<Option<TrashBin>> {
        debug!("Scanning trash bin: {:?}", path);

        let mut size = 0u64;
        let mut file_count = 0usize;
        let mut permission_denied = false;
        let entries = fs::read_dir(path)?
            .map(|entry| {
                let entry = entry?;
                let entry_path = entry.path();
                let metadata = fs::symlink_metadata(&entry_path)?;
                let entry_size = if metadata.is_dir() {
                    self.calculate_dir_size(&entry_path)
                } else {
                    metadata.len()
                };
                TrashEntry::capture(entry_path, entry_size)
            })
            .collect::<std::io::Result<Vec<_>>>()?;

        for entry in WalkDir::new(path).follow_links(false) {
            match entry {
                Ok(entry) => {
                    if entry.file_type().is_file() {
                        if let Ok(metadata) = entry.metadata() {
                            size += metadata.len();
                            file_count += 1;
                        }
                    }
                }
                Err(e) => {
                    // Check if it's a permission error
                    if let Some(io_err) = e.io_error() {
                        if io_err.kind() == std::io::ErrorKind::PermissionDenied {
                            permission_denied = true;
                            debug!("Permission denied accessing: {:?}", e.path());
                        }
                    }
                }
            }
        }

        if permission_denied && file_count == 0 {
            // If we got permission denied and found no files, the trash might not be accessible
            bail!("Permission denied - Full Disk Access required");
        }

        if !entries.is_empty() {
            Ok(Some(TrashBin {
                path: path.to_path_buf(),
                size,
                file_count,
                entries,
            }))
        } else {
            Ok(None)
        }
    }

    /// Empty all trash bins
    pub fn empty_trash(&self, bins: &[TrashBin]) -> Result<u64> {
        let result = self.empty_trash_with_result(bins)?;
        anyhow::ensure!(result.errors.is_empty(), "{}", result.errors.join("; "));
        Ok(result.bytes_freed)
    }

    /// Legacy whole-bin execution receipt. Counts are top-level mutation
    /// targets, not the recursive file count measured by the earlier scan.
    /// App Store callers need a separately selected/reviewed scope.
    pub fn empty_trash_with_result(
        &self,
        bins: &[TrashBin],
    ) -> Result<crate::models::CleanupResult, crate::cleaner::CleanError> {
        let started = std::time::Instant::now();
        let mut planned = 0;
        let mut completed = 0;
        let mut bytes = 0;
        let mut errors = Vec::new();
        let cleaner = Cleaner::new();
        let mode = crate::cleaner::DeletionMode::PermanentDelete;
        for bin in bins {
            let entries = match fs::read_dir(&bin.path) {
                Ok(entries) => entries,
                Err(error) => {
                    errors.push(format!("{}: {error}", bin.path.display()));
                    continue;
                }
            };
            for entry in entries {
                planned += 1;
                match entry {
                    Ok(entry) => match cleaner.delete_file_with_result(&entry.path(), mode) {
                        Ok(receipt) => {
                            completed += receipt.files_deleted;
                            bytes += receipt.bytes_freed;
                            errors.extend(receipt.errors);
                        }
                        Err(crate::cleaner::CleanError::RecoveryRequired) => {
                            return Err(crate::cleaner::CleanError::RecoveryRequired);
                        }
                        Err(error) => errors.push(format!("{}: {error}", entry.path().display())),
                    },
                    Err(error) => {
                        errors.push(format!("{}: {error}", bin.path.display()));
                    }
                }
            }
        }
        Ok(crate::models::CleanupResult::completed_from_plan(
            planned,
            completed,
            bytes,
            None,
            mode,
            errors,
            started.elapsed(),
        ))
    }

    /// Calculate directory size recursively
    fn calculate_dir_size(&self, path: &Path) -> u64 {
        crate::utils::calculate_dir_size(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_outcome_missing_trash_bin_is_not_success() {
        let fixture = tempfile::tempdir().unwrap();
        let bin = TrashBin {
            path: fixture.path().join("missing-bin"),
            size: 4096,
            file_count: 2,
            entries: Vec::new(),
        };
        let outcome = TrashCleaner::new().empty_trash(&[bin]);
        assert!(
            outcome.is_err(),
            "an unreadable bin must not report successful emptying: {outcome:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_outcome_trash_recovery_stops_later_bins() {
        let fixture = tempfile::tempdir().unwrap();
        let first_bin = fixture.path().join("first-bin");
        let directory = first_bin.join("partial-directory");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("a"), b"a").unwrap();
        fs::write(directory.join("b"), b"b").unwrap();
        let second_bin = fixture.path().join("second-bin");
        fs::create_dir(&second_bin).unwrap();
        let later = second_bin.join("untouched");
        fs::write(&later, b"preserve").unwrap();
        let bins = vec![
            TrashBin {
                path: first_bin,
                size: 2,
                file_count: 2,
                entries: Vec::new(),
            },
            TrashBin {
                path: second_bin,
                size: 8,
                file_count: 1,
                entries: Vec::new(),
            },
        ];
        crate::cleaner::inject_staged_io_failure_after_first_unlink();
        let result = TrashCleaner::new().empty_trash(&bins);
        assert!(crate::cleaner::staged_io_failure_fired());
        assert_eq!(
            fs::read(&later).unwrap(),
            b"preserve",
            "later bins must not be attempted"
        );
        let error = result.unwrap_err();
        assert!(matches!(
            error.downcast_ref::<crate::cleaner::CleanError>(),
            Some(crate::cleaner::CleanError::RecoveryRequired)
        ));
    }

    #[test]
    fn cleanup_outcome_trash_partial_receipt_does_not_use_scan_counts() {
        let fixture = tempfile::tempdir().unwrap();
        let bin_path = fixture.path().join("bin");
        fs::create_dir(&bin_path).unwrap();
        fs::write(bin_path.join("one.txt"), b"one").unwrap();
        let bins = [
            TrashBin {
                path: bin_path.clone(),
                size: 9999,
                file_count: 500,
                entries: Vec::new(),
            },
            TrashBin {
                path: fixture.path().join("unavailable"),
                size: 7000,
                file_count: 600,
                entries: Vec::new(),
            },
        ];
        let result = TrashCleaner::new().empty_trash_with_result(&bins).unwrap();
        assert_eq!(
            (
                result.planned_files,
                result.files_deleted,
                result.bytes_freed
            ),
            (1, 1, 3)
        );
        assert_eq!(result.errors.len(), 1);
        assert!(!result.is_success());
        assert!(bin_path.is_dir());
        assert_eq!(fs::read_dir(&bin_path).unwrap().count(), 0);
    }

    #[test]
    fn cleanup_outcome_empty_trash_is_an_actual_empty_success() {
        let fixture = tempfile::tempdir().unwrap();
        let bin = TrashBin {
            path: fixture.path().to_path_buf(),
            size: 9000,
            file_count: 500,
            entries: Vec::new(),
        };
        let result = TrashCleaner::new().empty_trash_with_result(&[bin]).unwrap();
        assert_eq!(
            (
                result.planned_files,
                result.files_deleted,
                result.bytes_freed
            ),
            (0, 0, 0)
        );
        assert!(result.errors.is_empty());
        assert!(fixture.path().is_dir());
    }

    #[test]
    fn test_trash_cleaner_creation() {
        let cleaner = TrashCleaner::new();
        assert!(!cleaner.home_dir.as_os_str().is_empty());
    }

    #[test]
    fn test_trash_bin_serde_roundtrip() {
        let bin = TrashBin {
            path: PathBuf::from("/Users/test/.Trash"),
            size: 1_000_000,
            file_count: 42,
            entries: Vec::new(),
        };
        let json = serde_json::to_string(&bin).unwrap();
        let deserialized: TrashBin = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.size, 1_000_000);
        assert_eq!(deserialized.file_count, 42);
    }

    #[test]
    fn test_scan_trash_bin_with_files() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        fs::write(temp_dir.path().join("file1.txt"), "hello").unwrap();
        fs::write(temp_dir.path().join("file2.txt"), "world").unwrap();

        let cleaner = TrashCleaner::new();
        let result = cleaner.scan_trash_bin(temp_dir.path()).unwrap();
        assert!(result.is_some());
        let bin = result.unwrap();
        assert_eq!(bin.file_count, 2);
        assert_eq!(bin.size, 10); // "hello" + "world"
    }

    #[test]
    fn test_scan_trash_bin_empty() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = TrashCleaner::new();
        let result = cleaner.scan_trash_bin(temp_dir.path()).unwrap();
        assert!(result.is_none()); // Empty dir → None
    }

    #[test]
    fn trash_snapshot_captures_empty_top_level_directory() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let empty_entry = temp_dir.path().join("empty-folder");
        fs::create_dir(&empty_entry).unwrap();
        let cleaner = TrashCleaner::new();

        let bin = cleaner
            .scan_trash_bin(temp_dir.path())
            .unwrap()
            .expect("an empty directory is still an exact Trash entry");

        assert_eq!(bin.entries.len(), 1);
        assert_eq!(bin.entries[0].path, empty_entry);
        assert_eq!(bin.entries[0].size, 0);
    }

    #[test]
    fn test_calculate_dir_size() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        fs::write(temp_dir.path().join("a.txt"), "aaa").unwrap(); // 3
        let sub_dir = temp_dir.path().join("sub");
        fs::create_dir(&sub_dir).unwrap();
        fs::write(sub_dir.join("b.txt"), "bb").unwrap(); // 2

        let cleaner = TrashCleaner::new();
        assert_eq!(cleaner.calculate_dir_size(temp_dir.path()), 5);
    }

    #[test]
    fn test_calculate_dir_size_nonexistent() {
        let cleaner = TrashCleaner::new();
        assert_eq!(
            cleaner.calculate_dir_size(Path::new("/nonexistent/12345")),
            0
        );
    }
}
