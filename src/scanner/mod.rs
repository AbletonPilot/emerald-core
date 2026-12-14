//! Scanner module for file system analysis
//!
//! This module provides functionality for:
//! - Parallel file system scanning
//! - Junk file detection
//! - Disk usage analysis
//! - Large file detection
//! - Duplicate file detection

pub mod broken_prefs;
#[cfg(unix)]
pub(crate) mod cache_contents;
pub(crate) mod consent_guarded;
pub mod dev_junk;
pub mod disk_analyzer;
pub mod downloads;
mod duplicate_finder;
pub(crate) mod filesystem_inventory;
pub mod installers;
pub mod ios_backups;
mod junk_detector;
pub(crate) mod large_files;
pub(crate) mod model_units;
pub mod music_junk;
mod parallel_scanner;
pub mod photo_junk;
pub mod privacy_traces;
pub mod screenshots;
pub(crate) mod selected_dev_junk;
pub(crate) mod selected_dev_projects;
pub(crate) mod selected_mail;
pub(crate) mod selected_preferences;
pub mod similar_images;
pub(crate) mod storage_category;
pub(crate) mod system_junk;
pub mod universal_binaries;

pub use broken_prefs::{BrokenPreference, BrokenPreferencesResult, BrokenPreferencesScanner};
pub use dev_junk::{DevJunkCategory, DevJunkItem, DevJunkResult, DevJunkScanner};
pub use disk_analyzer::DiskAnalyzer;
pub use downloads::DownloadsScanner;
pub use duplicate_finder::DuplicateFinder;
pub use installers::{
    InstallerItem, InstallerKind, InstallerScanner, InstallersCleanOutcome, InstallersScanResult,
};
pub use ios_backups::{IosBackup, IosBackupResult, IosBackupScanner};
pub use junk_detector::JunkDetector;
pub use large_files::{FindCriteria, LargeFile, LargeFileFinder};
pub(crate) use large_files::{LargeFileSkips, SkippedFolderKind};
pub use music_junk::MusicJunkScanner;
pub use parallel_scanner::ParallelScanner;
pub(crate) use parallel_scanner::ScanControl;
pub use photo_junk::PhotoJunkScanner;
pub use privacy_traces::{
    PrivacyTraceCategory, PrivacyTraceCategorySummary, PrivacyTraceItem, PrivacyTraceResult,
    PrivacyTracesScanner,
};
pub use screenshots::{ScreenshotItem, ScreenshotsScanResult, ScreenshotsScanner};
pub use similar_images::SimilarImageScanner;
pub use universal_binaries::{
    ArchSlice, UniversalBinary, UniversalBinaryScanner, UniversalScanResult, UniversalThinOutcome,
};

use std::path::PathBuf;

use anyhow::Result;
use tracing::{debug, info};

use crate::models::{FileInfo, ScanOptions, ScanResult};

/// Main scanner that coordinates all scanning operations
#[allow(clippy::struct_field_names)] // ParallelScanner is a distinct collaborator type
pub struct Scanner {
    junk_detector: JunkDetector,
    parallel_scanner: ParallelScanner,
    duplicate_finder: DuplicateFinder,
    disk_analyzer: DiskAnalyzer,
}

impl Scanner {
    /// Create a new Scanner instance
    pub fn new() -> Self {
        info!("Initializing Scanner module");
        Self {
            junk_detector: JunkDetector::new(),
            parallel_scanner: ParallelScanner::new(),
            duplicate_finder: DuplicateFinder::new(),
            disk_analyzer: DiskAnalyzer::new(),
        }
    }

    /// Perform a full system scan
    pub fn full_scan(&self, options: &ScanOptions) -> Result<ScanResult> {
        info!("Starting full system scan");

        let start = std::time::Instant::now();

        // Scan for junk files
        debug!("Scanning for junk files...");
        let junk_files = self
            .parallel_scanner
            .scan_junk_files(&self.junk_detector, options)?;

        // Disk usage and large files come from one filesystem inventory.
        let (disk_usage, large_files) = self.analyze_disk_products(options)?;

        let duration = start.elapsed();
        info!("Full scan completed in {:?}", duration);

        let mut result = ScanResult {
            junk_files,
            disk_usage,
            large_files,
            duplicates: Vec::new(), // Duplicate scan is separate due to time cost
            scan_duration: duration,
            total_recoverable_space: 0,
        };

        result.calculate_recoverable_space();

        Ok(result)
    }

    fn analyze_disk_products(
        &self,
        options: &ScanOptions,
    ) -> Result<(Vec<disk_analyzer::DiskUsage>, Vec<FileInfo>)> {
        debug!("Analyzing disk products...");
        let paths = options.root_paths();
        if options.find_large_files {
            debug!(
                "Collecting large files from shared inventory (threshold: {} bytes)...",
                options.large_file_threshold
            );
            self.disk_analyzer
                .analyze_with_large_files(&paths, options.large_file_threshold)
        } else {
            Ok((self.disk_analyzer.analyze(&paths)?, Vec::new()))
        }
    }

    /// Scan only known junk locations.
    ///
    /// This product boundary deliberately excludes disk-usage analysis and
    /// large-file discovery. Those results belong to Space Lens and Large &
    /// Old Files respectively, and running them here turns an interactive
    /// cleanup scan into an unbounded whole-home traversal.
    pub fn junk_scan(&self, options: &ScanOptions) -> Result<ScanResult> {
        let is_cancelled = || false;
        let on_root_complete = |_: u64, _: u64| {};
        self.junk_scan_with_control(
            options,
            &ScanControl {
                is_cancelled: &is_cancelled,
                on_root_complete: &on_root_complete,
            },
        )
    }

    /// Scan known junk locations with cooperative control hooks.
    pub(crate) fn junk_scan_with_control(
        &self,
        options: &ScanOptions,
        control: &ScanControl<'_>,
    ) -> Result<ScanResult> {
        info!("Starting junk scan");

        let start = std::time::Instant::now();
        let junk_files = self.parallel_scanner.scan_junk_files_with_control(
            &self.junk_detector,
            options,
            control,
        )?;
        let duration = start.elapsed();

        info!(
            "Junk scan completed in {:?}, found {} junk files",
            duration,
            junk_files.len()
        );

        let mut result = ScanResult {
            junk_files,
            disk_usage: Vec::new(),
            large_files: Vec::new(),
            duplicates: Vec::new(),
            scan_duration: duration,
            total_recoverable_space: 0,
        };

        // Calculate total recoverable space
        result.calculate_recoverable_space();

        Ok(result)
    }

    /// Compatibility name for callers that request the interactive junk scan.
    pub fn quick_scan(&self, options: &ScanOptions) -> Result<ScanResult> {
        self.junk_scan(options)
    }

    /// Find duplicate files (CPU intensive)
    pub fn find_duplicates(&self, paths: &[PathBuf], min_size: u64) -> Result<Vec<Vec<PathBuf>>> {
        info!("Starting duplicate file scan, min_size: {} bytes", min_size);
        self.duplicate_finder.find_duplicates(paths, min_size)
    }
}

impl Default for Scanner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan_fixture(scanner: Scanner) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("fixture.log"), b"fixture").unwrap();
        let options = crate::models::ScanOptions {
            paths: vec![temp.path().display().to_string()],
            find_large_files: false,
            include_developer_files: false,
            include_browser_cache: false,
            include_ios_backups: false,
            ..crate::models::ScanOptions::default()
        };
        let result = scanner.quick_scan(&options).unwrap();
        assert!(result.scan_duration.as_nanos() > 0);
    }

    #[test]
    fn test_scanner_creation() {
        scan_fixture(Scanner::new());
    }

    #[test]
    fn test_scanner_default() {
        scan_fixture(Scanner::default());
    }

    #[test]
    fn junk_scan_never_runs_disk_or_large_file_products() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("fixture.log"), b"fixture").unwrap();
        let options = crate::models::ScanOptions {
            paths: vec![temp.path().display().to_string()],
            find_large_files: true,
            large_file_threshold: 1,
            ..crate::models::ScanOptions::default()
        };

        let result = Scanner::new().junk_scan(&options).unwrap();

        assert!(result.disk_usage.is_empty());
        assert!(result.large_files.is_empty());
        assert_eq!(
            result.total_recoverable_space,
            result.junk_files.iter().map(|file| file.size).sum::<u64>()
        );
    }

    #[test]
    fn junk_scan_propagates_cancellation_from_the_filesystem_walk() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("fixture.log"), b"fixture").unwrap();
        let options = crate::models::ScanOptions {
            paths: vec![temp.path().display().to_string()],
            ..crate::models::ScanOptions::default()
        };
        let is_cancelled = || true;
        let on_root_complete = |_: u64, _: u64| {};
        let control = parallel_scanner::ScanControl {
            is_cancelled: &is_cancelled,
            on_root_complete: &on_root_complete,
        };

        let error = Scanner::new()
            .junk_scan_with_control(&options, &control)
            .unwrap_err();

        assert!(error.to_string().contains("scan cancelled"));
    }

    #[test]
    fn disk_products_share_one_inventory_projection() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("small.bin"), vec![0u8; 10]).unwrap();
        std::fs::write(temp.path().join("large.bin"), vec![0u8; 20]).unwrap();
        let options = crate::models::ScanOptions {
            paths: vec![temp.path().display().to_string()],
            find_large_files: true,
            large_file_threshold: 1,
            ..crate::models::ScanOptions::default()
        };

        let (disk_usage, large_files) = Scanner::new().analyze_disk_products(&options).unwrap();

        assert_eq!(
            large_files.iter().map(|file| file.size).collect::<Vec<_>>(),
            vec![20, 10]
        );
        assert_eq!(disk_usage[0].size, 30);
    }

    #[test]
    #[ignore = "layer-b: scans the current user's default junk roots read-only"]
    fn test_full_scan() {
        let scanner = Scanner::new();
        let options = crate::models::ScanOptions::default();
        let result = scanner.full_scan(&options);
        assert!(result.is_ok());
        let scan = result.unwrap();
        assert!(scan.scan_duration.as_nanos() > 0);
        assert!(
            scan.scan_duration < std::time::Duration::from_secs(180),
            "composite full scan exceeded the 180-second reference budget"
        );
        // Recoverable space must reflect actual junk found
        let expected: u64 = scan.junk_files.iter().map(|f| f.size).sum::<u64>()
            + scan.large_files.iter().map(|f| f.size).sum::<u64>();
        assert_eq!(scan.total_recoverable_space, expected);
    }

    #[test]
    #[ignore = "layer-b: scans known junk locations on the current macOS host read-only"]
    fn real_home_junk_scan_respects_reference_budget() {
        assert_eq!(
            std::env::var_os("EMERALD_TEST_USE_REAL_HOME").as_deref(),
            Some(std::ffi::OsStr::new("1")),
            "Layer B requires EMERALD_TEST_USE_REAL_HOME=1"
        );
        let started = std::time::Instant::now();
        Scanner::new()
            .junk_scan(&crate::models::ScanOptions::default())
            .unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "System Junk exceeded the 60-second reference budget"
        );
    }

    #[test]
    fn test_calculate_recoverable_space() {
        use std::time::Duration;
        let mut result = ScanResult {
            junk_files: vec![
                crate::models::FileInfo {
                    path: PathBuf::from("/tmp/a.log"),
                    size: 1000,
                    category: crate::models::JunkCategory::SystemCache,
                    modified: None,
                    is_safe_to_delete: true,
                },
                crate::models::FileInfo {
                    path: PathBuf::from("/tmp/b.log"),
                    size: 2000,
                    category: crate::models::JunkCategory::SystemCache,
                    modified: None,
                    is_safe_to_delete: true,
                },
            ],
            disk_usage: Vec::new(),
            large_files: vec![crate::models::FileInfo {
                path: PathBuf::from("/tmp/big.iso"),
                size: 5000,
                category: crate::models::JunkCategory::LargeFile,
                modified: None,
                is_safe_to_delete: false,
            }],
            duplicates: Vec::new(),
            scan_duration: Duration::from_secs(0),
            total_recoverable_space: 0,
        };
        result.calculate_recoverable_space();
        assert_eq!(result.total_recoverable_space, 8000); // 1000 + 2000 + 5000
    }
}
