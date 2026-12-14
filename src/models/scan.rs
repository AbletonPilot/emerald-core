//! Scan-related data types

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::models::JunkCategory;
use crate::scanner::disk_analyzer::DiskUsage;

/// Result of a file system scan
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanResult {
    /// Junk files found
    pub junk_files: Vec<FileInfo>,
    /// Disk usage analysis
    pub disk_usage: Vec<DiskUsage>,
    /// Large files found
    pub large_files: Vec<FileInfo>,
    /// Duplicate file groups
    pub duplicates: Vec<Vec<PathBuf>>,
    /// Time taken for the scan
    #[serde(with = "super::duration_serde")]
    pub scan_duration: Duration,
    /// Total recoverable space in bytes
    pub total_recoverable_space: u64,
}

impl ScanResult {
    /// Calculate total recoverable space
    pub fn calculate_recoverable_space(&mut self) {
        let junk_space: u64 = self.junk_files.iter().map(|f| f.size).sum();
        let large_space: u64 = self.large_files.iter().map(|f| f.size).sum();

        // For duplicates, count all but one file in each group
        let duplicate_space: u64 = self
            .duplicates
            .iter()
            .flat_map(|group| {
                group
                    .iter()
                    .skip(1)
                    .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
            })
            .sum();

        self.total_recoverable_space = junk_space + large_space + duplicate_space;
    }

    /// Get human-readable recoverable space
    pub fn human_readable_space(&self) -> String {
        bytesize::ByteSize(self.total_recoverable_space).to_string()
    }

    /// Get total file count (junk + large + duplicates)
    pub fn total_files(&self) -> usize {
        let duplicate_count: usize = self.duplicates.iter().map(|g| g.len()).sum();
        self.junk_files.len() + self.large_files.len() + duplicate_count
    }
}

/// Information about a scanned file
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileInfo {
    /// Full path to the file
    pub path: PathBuf,
    /// File size in bytes
    pub size: u64,
    /// Category of junk file
    pub category: JunkCategory,
    /// Last modified time
    pub modified: Option<SystemTime>,
    /// Whether it's safe to delete without confirmation
    pub is_safe_to_delete: bool,
}

impl FileInfo {
    /// Get human-readable file size
    pub fn human_readable_size(&self) -> String {
        bytesize::ByteSize(self.size).to_string()
    }

    /// Get file name only
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    /// Get parent directory
    pub fn parent_dir(&self) -> Option<PathBuf> {
        self.path.parent().map(|p| p.to_path_buf())
    }
}

/// Options for scanning
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanOptions {
    /// Paths to scan (empty = default junk paths)
    pub paths: Vec<String>,
    /// Maximum depth to scan
    pub max_depth: Option<usize>,
    /// Find large files
    pub find_large_files: bool,
    /// Large file threshold in bytes (default: 100MB)
    pub large_file_threshold: u64,
    /// Include developer files
    pub include_developer_files: bool,
    /// Include browser cache
    pub include_browser_cache: bool,
    /// Include iOS backups
    pub include_ios_backups: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            max_depth: None,
            find_large_files: true,
            large_file_threshold: crate::DEFAULT_LARGE_FILE_THRESHOLD,
            include_developer_files: true,
            include_browser_cache: true,
            include_ios_backups: false, // Requires confirmation
        }
    }
}

impl ScanOptions {
    /// Get root paths to scan
    pub fn root_paths(&self) -> Vec<PathBuf> {
        if self.paths.is_empty() {
            // Default to home directory
            crate::home_dir().map(|h| vec![h]).unwrap_or_default()
        } else {
            self.paths.iter().map(PathBuf::from).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::JunkCategory;

    fn make_file_info(path: &str, size: u64) -> FileInfo {
        FileInfo {
            path: PathBuf::from(path),
            size,
            category: JunkCategory::SystemJunk,
            modified: None,
            is_safe_to_delete: true,
        }
    }

    #[test]
    fn test_file_info_human_readable_size() {
        let file = make_file_info("/tmp/test.txt", 1_048_576);
        let readable = file.human_readable_size();
        assert!(readable.contains('1'), "Expected '1' in '{readable}'");
    }

    #[test]
    fn test_file_info_file_name() {
        let file = make_file_info("/Users/test/Documents/file.txt", 100);
        assert_eq!(file.file_name(), "file.txt");
    }

    #[test]
    fn test_file_info_parent_dir() {
        let file = make_file_info("/Users/test/Documents/file.txt", 100);
        assert_eq!(
            file.parent_dir(),
            Some(PathBuf::from("/Users/test/Documents"))
        );
    }

    #[test]
    fn test_scan_result_total_files() {
        let result = ScanResult {
            junk_files: vec![make_file_info("/a", 10), make_file_info("/b", 20)],
            disk_usage: vec![],
            large_files: vec![make_file_info("/c", 30)],
            duplicates: vec![],
            scan_duration: Duration::from_secs(1),
            total_recoverable_space: 0,
        };
        assert_eq!(result.total_files(), 3);
    }

    #[test]
    fn test_scan_result_calculate_recoverable() {
        let mut result = ScanResult {
            junk_files: vec![make_file_info("/a", 100), make_file_info("/b", 200)],
            disk_usage: vec![],
            large_files: vec![make_file_info("/c", 500)],
            duplicates: vec![],
            scan_duration: Duration::from_secs(1),
            total_recoverable_space: 0,
        };
        result.calculate_recoverable_space();
        // junk(300) + large(500) + dupes(0) = 800
        assert_eq!(result.total_recoverable_space, 800);
    }

    #[test]
    fn test_scan_options_default() {
        let opts = ScanOptions::default();
        assert!(opts.paths.is_empty());
        assert!(opts.find_large_files);
        assert_eq!(opts.large_file_threshold, 100 * 1024 * 1024);
        assert!(opts.include_developer_files);
        assert!(opts.include_browser_cache);
        assert!(!opts.include_ios_backups);
    }

    #[test]
    fn test_scan_options_root_paths_custom() {
        let opts = ScanOptions {
            paths: vec!["/tmp".into(), "/var".into()],
            ..Default::default()
        };
        let roots = opts.root_paths();
        assert_eq!(roots, vec![PathBuf::from("/tmp"), PathBuf::from("/var")]);
    }

    #[test]
    fn test_scan_options_root_paths_default() {
        let opts = ScanOptions::default();
        let roots = opts.root_paths();
        // Should fall back to home directory
        assert!(!roots.is_empty());
    }

    #[test]
    fn test_scan_result_serde_roundtrip() {
        let result = ScanResult {
            junk_files: vec![make_file_info("/tmp/junk.log", 1024)],
            disk_usage: vec![],
            large_files: vec![],
            duplicates: vec![],
            scan_duration: Duration::from_millis(500),
            total_recoverable_space: 1024,
        };
        let json = serde_json::to_string(&result).unwrap();
        let deserialized: ScanResult = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.junk_files.len(), 1);
        assert_eq!(deserialized.total_recoverable_space, 1024);
    }
}
