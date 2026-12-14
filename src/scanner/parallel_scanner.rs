//! Parallel file system scanner using Rayon
//!
//! Provides high-performance parallel scanning of the file system
//! utilizing all available CPU cores.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use anyhow::{bail, Result};
use rayon::prelude::*;
use tracing::{debug, info};
use walkdir::{DirEntry, WalkDir};

use crate::models::{FileInfo, JunkCategory, ScanOptions};
use crate::scanner::filesystem_inventory::{FilesystemInventory, InventoryOptions};
use crate::scanner::JunkDetector;

/// Cooperative control hooks for a filesystem scan.
///
/// Callers own the closures, so the scanner stays independent from FFI types
/// while still supporting cancellation and observable root-level progress.
pub(crate) struct ScanControl<'a> {
    pub is_cancelled: &'a (dyn Fn() -> bool + Sync),
    pub on_root_complete: &'a (dyn Fn(u64, u64) + Sync),
}

/// Parallel scanner for high-performance file system operations
pub struct ParallelScanner {
    /// Number of threads to use (0 = auto)
    thread_count: usize,
    /// Counter for scanned files
    scanned_count: Arc<AtomicU64>,
}

impl ParallelScanner {
    /// Create a new ParallelScanner
    pub fn new() -> Self {
        let thread_count = rayon::current_num_threads();
        info!("ParallelScanner initialized with {} threads", thread_count);

        Self {
            thread_count,
            scanned_count: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Scan for junk files across multiple paths in parallel
    pub fn scan_junk_files(
        &self,
        detector: &JunkDetector,
        options: &ScanOptions,
    ) -> Result<Vec<FileInfo>> {
        let is_cancelled = || false;
        let on_root_complete = |_: u64, _: u64| {};
        self.scan_junk_files_with_control(
            detector,
            options,
            &ScanControl {
                is_cancelled: &is_cancelled,
                on_root_complete: &on_root_complete,
            },
        )
    }

    /// Scan junk roots with cooperative cancellation and root-level progress.
    pub(crate) fn scan_junk_files_with_control(
        &self,
        detector: &JunkDetector,
        options: &ScanOptions,
        control: &ScanControl<'_>,
    ) -> Result<Vec<FileInfo>> {
        let paths = if options.paths.is_empty() {
            JunkDetector::junk_root_paths()
        } else {
            options.paths.clone()
        };

        info!("Starting parallel junk scan on {} paths", paths.len());
        self.scanned_count.store(0, Ordering::Relaxed);

        let scanned = &self.scanned_count;
        let total_roots = paths.len() as u64;
        let mut junk_files = Vec::new();

        for (index, path) in paths.iter().enumerate() {
            if (control.is_cancelled)() {
                bail!("scan cancelled");
            }

            let walker = WalkDir::new(Path::new(path))
                .follow_links(false)
                .same_file_system(true);
            let walker = match options.max_depth {
                Some(depth) => walker.max_depth(depth),
                None => walker,
            };

            // Stream entries through par_bridge() to avoid collecting
            // millions of DirEntry into one unbounded allocation.
            let root_files: Vec<FileInfo> = walker
                .into_iter()
                .take_while(|_| !(control.is_cancelled)())
                .filter_map(|entry| entry.ok())
                .par_bridge()
                .filter_map(|entry| {
                    if (control.is_cancelled)() {
                        return None;
                    }
                    scanned.fetch_add(1, Ordering::Relaxed);
                    self.analyze_entry(&entry, detector)
                })
                .collect();

            if (control.is_cancelled)() {
                bail!("scan cancelled");
            }

            junk_files.extend(root_files);
            (control.on_root_complete)(index as u64 + 1, total_roots);
        }

        let total_scanned = scanned.load(Ordering::Relaxed);
        info!(
            "Scan complete: {} files scanned, {} junk files found",
            total_scanned,
            junk_files.len()
        );

        Ok(junk_files)
    }

    /// Find files larger than the specified threshold
    pub fn find_large_files(&self, options: &ScanOptions) -> Result<Vec<FileInfo>> {
        let threshold = options.large_file_threshold;
        let paths = options.root_paths();

        info!("Finding files larger than {} bytes", threshold);
        let result = FilesystemInventory::scan(
            &paths,
            InventoryOptions {
                max_depth: 0,
                large_file_threshold: Some(threshold),
            },
        )?;
        let large_files = result.large_files;

        info!("Found {} large files", large_files.len());
        Ok(large_files)
    }

    /// Analyze a directory entry for junk classification
    fn analyze_entry(&self, entry: &DirEntry, detector: &JunkDetector) -> Option<FileInfo> {
        let path = entry.path();

        // Skip directories
        if entry.file_type().is_dir() {
            return None;
        }

        // Check if it's junk
        let category = detector.detect_category(path)?;

        // Get metadata
        let metadata = match entry.metadata() {
            Ok(m) => m,
            Err(e) => {
                debug!("Failed to get metadata for {:?}: {}", path, e);
                return None;
            }
        };

        Some(FileInfo {
            path: path.to_path_buf(),
            size: metadata.len(),
            category,
            modified: metadata.modified().ok(),
            is_safe_to_delete: Self::is_safe_to_delete(category, path),
        })
    }

    /// Determine if a file is safe to delete without user confirmation
    fn is_safe_to_delete(category: JunkCategory, _path: &Path) -> bool {
        match category {
            // These are always safe
            JunkCategory::UserCache
            | JunkCategory::UserLogFiles
            | JunkCategory::SystemLogFiles
            | JunkCategory::Trash
            | JunkCategory::SystemJunk
            | JunkCategory::BrowserCache => true,

            // Developer categories - conditionally safe (may affect running apps)
            JunkCategory::SystemCache
            | JunkCategory::XcodeJunk
            | JunkCategory::NodeModules
            | JunkCategory::RustCache
            | JunkCategory::BrewCache
            | JunkCategory::OldUpdates
            | JunkCategory::LanguageFiles => {
                // These are generally safe but ask confirmation
                false
            }

            // These need user confirmation
            JunkCategory::LargeFile
            | JunkCategory::OldFile
            | JunkCategory::Duplicate
            | JunkCategory::IOSBackup
            | JunkCategory::MailAttachments
            | JunkCategory::SimilarImage => false,
        }
    }

    /// Get the number of threads used for parallel scanning
    pub fn thread_count(&self) -> usize {
        self.thread_count
    }

    /// Get the current scan progress
    pub fn scanned_count(&self) -> u64 {
        self.scanned_count.load(Ordering::SeqCst)
    }
}

impl Default for ParallelScanner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

    #[test]
    fn test_parallel_scanner_creation() {
        let scanner = ParallelScanner::new();
        assert!(scanner.thread_count() > 0);
    }

    #[test]
    fn controlled_scan_stops_during_walk() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..64 {
            std::fs::write(temp.path().join(format!("fixture-{index}.log")), b"fixture").unwrap();
        }
        let options = ScanOptions {
            paths: vec![temp.path().display().to_string()],
            ..ScanOptions::default()
        };
        let checks = AtomicUsize::new(0);
        let is_cancelled = || checks.fetch_add(1, Ordering::SeqCst) >= 3;
        let on_root_complete = |_: u64, _: u64| {};
        let control = ScanControl {
            is_cancelled: &is_cancelled,
            on_root_complete: &on_root_complete,
        };
        let scanner = ParallelScanner::new();

        let error = scanner
            .scan_junk_files_with_control(&JunkDetector::new(), &options, &control)
            .unwrap_err();

        assert!(error.to_string().contains("scan cancelled"));
        assert!(scanner.scanned_count() < 65);
    }

    #[test]
    fn controlled_scan_reports_completed_roots() {
        let roots: Vec<_> = (0..3)
            .map(|index| {
                let temp = tempfile::tempdir().unwrap();
                std::fs::write(temp.path().join(format!("fixture-{index}.log")), b"fixture")
                    .unwrap();
                temp
            })
            .collect();
        let options = ScanOptions {
            paths: roots
                .iter()
                .map(|root| root.path().display().to_string())
                .collect(),
            ..ScanOptions::default()
        };
        let events = Mutex::new(Vec::new());
        let is_cancelled = || false;
        let on_root_complete = |current, total| {
            events.lock().unwrap().push((current, total));
        };
        let control = ScanControl {
            is_cancelled: &is_cancelled,
            on_root_complete: &on_root_complete,
        };

        ParallelScanner::new()
            .scan_junk_files_with_control(&JunkDetector::new(), &options, &control)
            .unwrap();

        assert_eq!(*events.lock().unwrap(), vec![(1, 3), (2, 3), (3, 3)]);
    }

    #[test]
    fn large_file_scan_is_sorted_across_roots() {
        let small_root = tempfile::tempdir().unwrap();
        let large_root = tempfile::tempdir().unwrap();
        std::fs::write(small_root.path().join("small.bin"), vec![0u8; 5]).unwrap();
        std::fs::write(large_root.path().join("large.bin"), vec![0u8; 20]).unwrap();
        let options = ScanOptions {
            paths: vec![
                small_root.path().display().to_string(),
                large_root.path().display().to_string(),
            ],
            large_file_threshold: 1,
            ..ScanOptions::default()
        };

        let files = ParallelScanner::new().find_large_files(&options).unwrap();

        assert_eq!(
            files.iter().map(|file| file.size).collect::<Vec<_>>(),
            vec![20, 5]
        );
    }
}
