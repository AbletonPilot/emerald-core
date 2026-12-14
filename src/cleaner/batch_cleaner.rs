//! Batch cleanup operations
//!
//! Handles bulk file deletion with progress tracking.
//!
//! Final filesystem mutation is delegated exclusively to `MutationAuthority`.

use std::collections::BTreeSet;
use std::sync::Arc;

#[cfg(not(feature = "app-store"))]
use super::Shredder;
use super::{CleanError, MutationAuthority, MutationCandidate, MutationOperation, MutationScope};
use crate::models::{CleanupResult, FileInfo};

/// Progress callback type: (current_index, total_count)
pub type ProgressCallback = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// Batch cleaner for bulk operations
pub struct BatchCleaner {
    progress_callback: Option<ProgressCallback>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl BatchCleaner {
    /// Create a new BatchCleaner
    pub fn new() -> Self {
        Self {
            progress_callback: None,
        }
    }

    /// Set a progress callback for UI updates
    ///
    /// The callback receives (current, total) where current is the
    /// 0-based index of the file being processed and total is the
    /// total number of files.
    pub fn with_progress<F>(mut self, callback: F) -> Self
    where
        F: Fn(u64, u64) + Send + Sync + 'static,
    {
        self.progress_callback = Some(Arc::new(callback));
        self
    }

    /// Report progress if a callback is set
    fn report_progress(&self, current: u64, total: u64) {
        if let Some(ref cb) = self.progress_callback {
            cb(current, total);
        }
    }

    /// Move multiple files to Trash through the central authority.
    pub(crate) fn move_to_trash(&self, files: &[&FileInfo]) -> Result<CleanupResult, CleanError> {
        self.execute(files, MutationOperation::Trash)
    }

    /// Permanently delete multiple files through the central authority.
    pub(crate) fn delete(&self, files: &[&FileInfo]) -> Result<CleanupResult, CleanError> {
        self.execute(files, MutationOperation::PermanentDelete)
    }

    /// Securely delete multiple files through the central authority.
    #[cfg(not(feature = "app-store"))]
    pub(crate) fn secure_delete(
        &self,
        files: &[&FileInfo],
        _shredder: &Shredder,
    ) -> Result<CleanupResult, CleanError> {
        self.execute(files, MutationOperation::SecureDelete)
    }

    fn execute(
        &self,
        files: &[&FileInfo],
        operation: MutationOperation,
    ) -> Result<CleanupResult, CleanError> {
        let total = files.len() as u64;
        self.report_progress(0, total);

        if files.is_empty() {
            return Ok(CleanupResult::completed(
                0,
                0,
                None,
                operation.deletion_mode(),
                Vec::new(),
                std::time::Duration::ZERO,
            ));
        }

        let authority = MutationAuthority::new();
        let candidates: Vec<MutationCandidate> = files
            .iter()
            .map(|file| MutationCandidate::new(file.path.clone(), file.size))
            .collect();
        let roots: BTreeSet<_> = files
            .iter()
            .filter_map(|file| file.path.parent().map(std::path::Path::to_path_buf))
            .filter_map(|parent| std::fs::canonicalize(parent).ok())
            .filter(|parent| parent.is_dir())
            .collect();

        if roots.is_empty() {
            return Ok(CleanupResult::completed(
                0,
                0,
                None,
                operation.deletion_mode(),
                files
                    .iter()
                    .map(|file| format!("{}: file does not exist", file.path.display()))
                    .collect(),
                std::time::Duration::ZERO,
            ));
        }

        let scope = MutationScope::confined_to_any(roots)?;

        // Validate every candidate and collect every refusal before deciding
        // whether the batch may start. Any refusal yields zero mutation.
        let errors: Vec<String> = candidates
            .iter()
            .filter_map(|candidate| {
                authority
                    .prepare(std::slice::from_ref(candidate), operation, scope.clone())
                    .err()
                    .map(|error| error.to_string())
            })
            .collect();
        if !errors.is_empty() {
            return Ok(CleanupResult::completed(
                0,
                0,
                None,
                operation.deletion_mode(),
                errors,
                std::time::Duration::ZERO,
            ));
        }

        let plan = authority.prepare(&candidates, operation, scope)?;
        let result = authority.execute(plan)?;
        self.report_progress(total, total);
        Ok(result)
    }
}

impl Default for BatchCleaner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::JunkCategory;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn make_file_info(path: PathBuf, size: u64) -> FileInfo {
        FileInfo {
            path,
            size,
            category: JunkCategory::SystemJunk,
            modified: None,
            is_safe_to_delete: true,
        }
    }

    #[test]
    fn test_batch_cleaner_creation() {
        let cleaner = BatchCleaner::new();
        assert!(cleaner.progress_callback.is_none());
    }

    #[test]
    fn test_batch_cleaner_with_progress() {
        let counter = Arc::new(AtomicU64::new(0));
        let counter_clone = counter.clone();
        let cleaner = BatchCleaner::new().with_progress(move |current, _total| {
            counter_clone.store(current, Ordering::SeqCst);
        });
        assert!(cleaner.progress_callback.is_some());

        cleaner.report_progress(5, 10);
        assert_eq!(counter.load(Ordering::SeqCst), 5);
    }

    #[test]
    fn test_report_progress_no_callback() {
        let cleaner = BatchCleaner::new();
        // Should not panic even without callback
        cleaner.report_progress(0, 10);
    }

    #[test]
    fn test_delete_files() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file1 = temp_dir.path().join("test1.txt");
        let file2 = temp_dir.path().join("test2.txt");
        std::fs::write(&file1, "hello").unwrap();
        std::fs::write(&file2, "world").unwrap();

        let info1 = make_file_info(file1.clone(), 5);
        let info2 = make_file_info(file2.clone(), 5);
        let files: Vec<&FileInfo> = vec![&info1, &info2];

        let cleaner = BatchCleaner::new();
        let result = cleaner.delete(&files).unwrap();

        assert_eq!(result.files_deleted, 2);
        assert_eq!(result.bytes_freed, 10);
        assert!(result.is_success());
        assert!(!file1.exists());
        assert!(!file2.exists());
    }

    #[test]
    fn test_delete_nonexistent_files() {
        let info = make_file_info(PathBuf::from("/nonexistent/test12345.txt"), 100);
        let files: Vec<&FileInfo> = vec![&info];

        let cleaner = BatchCleaner::new();
        let result = cleaner.delete(&files).unwrap();

        assert_eq!(result.files_deleted, 0);
        assert!(!result.is_success());
    }

    #[test]
    fn test_delete_with_progress_callback() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file = temp_dir.path().join("progress_test.txt");
        std::fs::write(&file, "data").unwrap();

        let progress_calls = Arc::new(AtomicU64::new(0));
        let progress_clone = progress_calls.clone();

        let info = make_file_info(file, 4);
        let files: Vec<&FileInfo> = vec![&info];

        let cleaner = BatchCleaner::new().with_progress(move |_current, _total| {
            progress_clone.fetch_add(1, Ordering::SeqCst);
        });
        let result = cleaner.delete(&files).unwrap();

        assert_eq!(result.files_deleted, 1);
        assert!(progress_calls.load(Ordering::SeqCst) >= 1);
    }

    #[cfg(not(feature = "app-store"))]
    #[test]
    fn test_secure_delete_protected_path_blocked() {
        let info = make_file_info(PathBuf::from("/System/Library/test"), 100);
        let files: Vec<&FileInfo> = vec![&info];

        let shredder = Shredder::new();
        let cleaner = BatchCleaner::new();
        let result = cleaner.secure_delete(&files, &shredder).unwrap();

        assert_eq!(result.files_deleted, 0);
        assert!(!result.errors.is_empty());
        assert!(result.errors[0].contains("protected path"));
    }

    #[test]
    fn test_delete_protected_path_blocked() {
        let info = make_file_info(PathBuf::from("/System/Library/test"), 100);
        let files: Vec<&FileInfo> = vec![&info];

        let cleaner = BatchCleaner::new();
        let result = cleaner.delete(&files).unwrap();

        assert_eq!(result.files_deleted, 0);
        assert!(!result.errors.is_empty());
        assert!(result.errors[0].contains("protected path"));
    }

    #[test]
    fn test_move_to_trash_with_symlink() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let target_file = temp_dir.path().join("real_file.txt");
        let symlink_path = temp_dir.path().join("symlink_to_file");

        std::fs::write(&target_file, "important data").unwrap();
        std::os::unix::fs::symlink(&target_file, &symlink_path).unwrap();

        let file_info = make_file_info(symlink_path.clone(), 14);
        let files: Vec<&FileInfo> = vec![&file_info];

        let cleaner = BatchCleaner::new();
        let result = cleaner.move_to_trash(&files).unwrap();

        assert_eq!(result.files_deleted, 0, "symlink should be rejected");
        assert!(!result.is_success(), "should have errors");
        assert!(target_file.exists(), "target file must still exist");
        assert!(
            result.errors.iter().any(|e| e.contains("symlink")),
            "error should mention symlink"
        );
    }

    #[test]
    fn test_move_to_trash_regular_file() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test_file.txt");

        std::fs::write(&file_path, "data").unwrap();
        // A fixture Trash: unit tests never use the real one.
        let trashed = temp_dir.path().join("trashed.txt");
        let destination = trashed.clone();
        crate::cleaner::install_trash_executor_hook(move |source| {
            std::fs::rename(source, &destination).map_err(|error| error.to_string())
        });

        let file_info = make_file_info(file_path.clone(), 4);
        let files: Vec<&FileInfo> = vec![&file_info];

        let cleaner = BatchCleaner::new();
        let result = cleaner.move_to_trash(&files).unwrap();

        assert_eq!(result.files_deleted, 1);
        assert_eq!(result.bytes_freed, 4);
        assert!(result.is_success());
        assert!(!file_path.exists());
        assert_eq!(std::fs::read(&trashed).unwrap(), b"data");
    }

    #[test]
    fn test_move_to_trash_protected_path_blocked() {
        let info = make_file_info(PathBuf::from("/System/Library/test"), 100);
        let files: Vec<&FileInfo> = vec![&info];

        let cleaner = BatchCleaner::new();
        let result = cleaner.move_to_trash(&files).unwrap();

        assert_eq!(result.files_deleted, 0);
        assert!(!result.errors.is_empty());
        assert!(result.errors[0].contains("protected path"));
    }
}
