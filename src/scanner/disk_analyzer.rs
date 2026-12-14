//! Disk usage analyzer
//!
//! Provides disk space analysis with folder-level breakdown
//! for visualization (tree maps, etc.)

use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::models::FileInfo;
use crate::scanner::filesystem_inventory::{
    FilesystemInventory, InventoryOptions, StorageCoverage,
};
use crate::scanner::storage_category::{StorageCategory, StorageCategoryUsage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageEntryKind {
    File,
    Folder,
}

/// Disk space usage information for a path
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiskUsage {
    pub path: PathBuf,
    #[serde(skip)]
    pub(crate) identity: Option<crate::cleaner::FileIdentity>,
    pub size: u64,
    /// Subtree-local unique logical length, independent of scan-wide attribution.
    #[serde(default)]
    pub content_size: u64,
    /// Reviewed file paths with more than one hard link (peers are not traversed).
    #[serde(default)]
    pub hard_link_count: u64,
    pub file_count: u64,
    pub folder_count: u64,
    pub kind: StorageEntryKind,
    pub(crate) category: StorageCategory,
    pub(crate) category_usage: Vec<StorageCategoryUsage>,
    pub children: Vec<DiskUsage>,
    /// False when the scan could not keep all of this folder's contents in memory (Storage's
    /// kept tree): opening it walks the folder.
    #[serde(skip, default = "contents_kept")]
    pub(crate) children_complete: bool,
}

fn contents_kept() -> bool {
    true
}

pub(crate) struct DiskAnalysisOutcome {
    pub usage: Vec<DiskUsage>,
    pub cancelled: bool,
    pub input_unavailable: bool,
    pub finding_limit_exceeded: bool,
    pub(crate) coverage: StorageCoverage,
}

/// Disk analyzer for space usage analysis
pub struct DiskAnalyzer {
    /// Maximum depth for analysis
    max_depth: usize,
}

impl DiskAnalyzer {
    /// Maximum depth limit to prevent stack overflow
    const MAX_DEPTH_LIMIT: usize = 20;

    /// Create a new DiskAnalyzer
    pub fn new() -> Self {
        Self {
            max_depth: crate::DEFAULT_DISK_ANALYZER_MAX_DEPTH.min(Self::MAX_DEPTH_LIMIT),
        }
    }

    /// Create with custom max depth (capped at [`MAX_DEPTH_LIMIT`] to prevent stack overflow)
    pub fn with_max_depth(max_depth: usize) -> Self {
        Self {
            max_depth: max_depth.min(Self::MAX_DEPTH_LIMIT),
        }
    }

    /// Analyze disk usage for given paths
    pub fn analyze(&self, paths: &[PathBuf]) -> Result<Vec<DiskUsage>> {
        info!("Analyzing disk usage for {} paths", paths.len());

        let result = FilesystemInventory::scan(
            paths,
            InventoryOptions {
                max_depth: self.max_depth,
                large_file_threshold: None,
            },
        )?;

        let total_size: u64 = result.disk_usage.iter().map(|usage| usage.size).sum();
        info!(
            "Disk analysis complete: {} paths, {} files, {} bytes total",
            result.disk_usage.len(),
            result.files_observed,
            total_size,
        );

        Ok(result.disk_usage)
    }

    #[allow(
        dead_code,
        reason = "retained no-exclusion wrapper for controlled analyzer callers"
    )]
    pub(crate) fn analyze_controlled_descriptor(
        &self,
        root_handle: &File,
        logical_path: &Path,
        should_cancel: impl FnMut() -> bool,
        on_progress: impl FnMut(crate::scanner::filesystem_inventory::StorageInventoryProgress),
    ) -> Result<DiskAnalysisOutcome> {
        self.analyze_controlled_descriptor_excluding(
            root_handle,
            logical_path,
            should_cancel,
            on_progress,
            |_, _| false,
        )
    }

    pub(crate) fn analyze_controlled_descriptor_excluding(
        &self,
        root_handle: &File,
        logical_path: &Path,
        should_cancel: impl FnMut() -> bool,
        on_progress: impl FnMut(crate::scanner::filesystem_inventory::StorageInventoryProgress),
        is_excluded: impl FnMut(&Path, &std::fs::Metadata) -> bool,
    ) -> Result<DiskAnalysisOutcome> {
        self.analyze_controlled_descriptor_retaining(
            root_handle,
            logical_path,
            0,
            should_cancel,
            on_progress,
            is_excluded,
        )
    }

    /// As `analyze_controlled_descriptor_excluding`, keeping up to `retain_budget` entries below
    /// the top level in memory (Storage's kept tree).
    pub(crate) fn analyze_controlled_descriptor_retaining(
        &self,
        root_handle: &File,
        logical_path: &Path,
        retain_budget: usize,
        should_cancel: impl FnMut() -> bool,
        on_progress: impl FnMut(crate::scanner::filesystem_inventory::StorageInventoryProgress),
        is_excluded: impl FnMut(&Path, &std::fs::Metadata) -> bool,
    ) -> Result<DiskAnalysisOutcome> {
        let outcome = FilesystemInventory::scan_controlled_descriptor_retaining(
            root_handle,
            logical_path,
            InventoryOptions {
                max_depth: self.max_depth,
                large_file_threshold: None,
            },
            retain_budget,
            should_cancel,
            on_progress,
            is_excluded,
        )?;
        Ok(DiskAnalysisOutcome {
            usage: outcome.result.disk_usage,
            cancelled: outcome.cancelled,
            input_unavailable: outcome.input_unavailable,
            finding_limit_exceeded: outcome.finding_limit_exceeded,
            coverage: outcome.coverage,
        })
    }

    /// Analyze disk usage and large files from one shared filesystem pass.
    pub(crate) fn analyze_with_large_files(
        &self,
        paths: &[PathBuf],
        large_file_threshold: u64,
    ) -> Result<(Vec<DiskUsage>, Vec<FileInfo>)> {
        let result = FilesystemInventory::scan(
            paths,
            InventoryOptions {
                max_depth: self.max_depth,
                large_file_threshold: Some(large_file_threshold),
            },
        )?;
        Ok((result.disk_usage, result.large_files))
    }

    /// Get the top N largest directories
    pub fn top_directories<'a>(&self, usage: &'a [DiskUsage], n: usize) -> Vec<&'a DiskUsage> {
        let mut all: Vec<&DiskUsage> = usage.iter().collect();
        all.sort_by_key(|b| std::cmp::Reverse(b.size));
        all.truncate(n);
        all
    }
}

impl Default for DiskAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl DiskUsage {
    /// This entry without its contents: one level of Storage's kept tree.
    pub(crate) fn without_children(&self) -> DiskUsage {
        DiskUsage {
            path: self.path.clone(),
            identity: self.identity.clone(),
            size: self.size,
            content_size: self.content_size,
            hard_link_count: self.hard_link_count,
            file_count: self.file_count,
            folder_count: self.folder_count,
            kind: self.kind,
            category: self.category,
            category_usage: self.category_usage.clone(),
            children: Vec::new(),
            children_complete: self.children_complete,
        }
    }

    /// Entries kept below this one.
    pub(crate) fn kept_entries(&self) -> usize {
        self.children.len()
            + self
                .children
                .iter()
                .map(DiskUsage::kept_entries)
                .sum::<usize>()
    }

    /// Format size as human-readable string
    pub fn human_readable_size(&self) -> String {
        bytesize::ByteSize(self.size).to_string()
    }

    /// Get percentage of parent size
    pub fn percentage_of(&self, parent_size: u64) -> f64 {
        if parent_size == 0 {
            0.0
        } else {
            (self.size as f64 / parent_size as f64) * 100.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffi::{
        CancellationToken, EmeraldEngine, FfiProgressCallback, FfiProgressInfo, FfiScanIssueReason,
        FfiScanTerminal,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    #[test]
    fn test_disk_analyzer() {
        let temp_dir = TempDir::new().unwrap();

        // Create some test files
        let subdir = temp_dir.path().join("subdir");
        std::fs::create_dir(&subdir).unwrap();

        std::fs::write(temp_dir.path().join("file1.txt"), "Hello").unwrap();
        std::fs::write(subdir.join("file2.txt"), "World!").unwrap();

        let analyzer = DiskAnalyzer::new();
        let results = analyzer.analyze(&[temp_dir.path().to_path_buf()]).unwrap();

        assert_eq!(results.len(), 1);
        assert!(results[0].size > 0);
        assert!(results[0].file_count >= 2);
    }

    #[test]
    fn analyze_with_large_files_returns_both_inventory_projections() {
        let temp_dir = TempDir::new().unwrap();
        let subdir = temp_dir.path().join("subdir");
        std::fs::create_dir(&subdir).unwrap();
        std::fs::write(temp_dir.path().join("small.bin"), vec![0u8; 5]).unwrap();
        let large_path = subdir.join("large.bin");
        std::fs::write(&large_path, vec![0u8; 20]).unwrap();

        let (usage, large_files) = DiskAnalyzer::with_max_depth(1)
            .analyze_with_large_files(&[temp_dir.path().to_path_buf()], 10)
            .unwrap();

        assert_eq!(usage.len(), 1);
        assert_eq!(usage[0].size, 25);
        assert_eq!(usage[0].file_count, 2);
        assert_eq!(usage[0].folder_count, 1);
        assert_eq!(large_files.len(), 1);
        assert_eq!(large_files[0].path, large_path);
    }

    #[test]
    fn depth_zero_counts_descendant_folders_without_counting_root_twice() {
        let temp_dir = TempDir::new().unwrap();
        let subdir = temp_dir.path().join("subdir");
        std::fs::create_dir(&subdir).unwrap();
        std::fs::write(subdir.join("file.bin"), b"fixture").unwrap();

        let usage = DiskAnalyzer::with_max_depth(0)
            .analyze(&[temp_dir.path().to_path_buf()])
            .unwrap();

        assert_eq!(usage[0].folder_count, 1);
        assert_eq!(usage[0].file_count, 1);
        assert!(usage[0].children.is_empty());
    }

    #[test]
    fn controlled_analysis_stops_inside_traversal_with_cancelled_truth() {
        let temp_dir = TempDir::new().unwrap();
        for index in 0..100 {
            std::fs::write(
                temp_dir.path().join(format!("file-{index}.bin")),
                b"fixture",
            )
            .unwrap();
        }
        let polls = AtomicUsize::new(0);
        let held_root = File::open(temp_dir.path()).unwrap();

        let outcome = DiskAnalyzer::with_max_depth(2)
            .analyze_controlled_descriptor(
                &held_root,
                temp_dir.path(),
                || polls.fetch_add(1, Ordering::SeqCst) >= 5,
                |_| {},
            )
            .unwrap();

        assert!(outcome.cancelled);
        assert!(outcome.usage[0].file_count < 100);
        assert!(polls.load(Ordering::SeqCst) <= 10);
        assert!(outcome.coverage.reviewed_entries > 0);
    }

    #[test]
    fn controlled_analysis_forwards_reviewed_entry_progress() {
        let temp_dir = TempDir::new().unwrap();
        for index in 0..80 {
            std::fs::write(
                temp_dir.path().join(format!("file-{index}.bin")),
                b"fixture",
            )
            .unwrap();
        }
        let mut reviewed = Vec::new();
        let held_root = File::open(temp_dir.path()).unwrap();

        let outcome = DiskAnalyzer::with_max_depth(2)
            .analyze_controlled_descriptor(
                &held_root,
                temp_dir.path(),
                || false,
                |progress| reviewed.push(progress.reviewed_entries),
            )
            .unwrap();

        assert_eq!(reviewed.first(), Some(&0));
        assert!(reviewed.contains(&64));
        assert_eq!(reviewed.last(), Some(&outcome.coverage.reviewed_entries));
    }

    #[test]
    fn controlled_analysis_applies_exclusions_inside_descriptor_traversal() {
        let temp_dir = TempDir::new().unwrap();
        std::fs::write(temp_dir.path().join("secret.mov"), b"secret").unwrap();
        std::fs::write(temp_dir.path().join("keep.pdf"), b"keep").unwrap();
        let held_root = File::open(temp_dir.path()).unwrap();

        let outcome = DiskAnalyzer::with_max_depth(2)
            .analyze_controlled_descriptor_excluding(
                &held_root,
                temp_dir.path(),
                || false,
                |_| {},
                |path, _| path.ends_with("secret.mov"),
            )
            .unwrap();

        assert_eq!(outcome.coverage.skipped_entries, 1);
        assert!(outcome.usage[0]
            .children
            .iter()
            .all(|entry| !entry.path.ends_with("secret.mov")));
        assert!(outcome.usage[0]
            .children
            .iter()
            .any(|entry| entry.path.ends_with("keep.pdf")));
    }

    #[cfg(unix)]
    #[test]
    fn controlled_analysis_stays_on_verified_directory_descriptor_after_path_replacement() {
        use std::os::unix::fs::OpenOptionsExt;

        let temp = TempDir::new().unwrap();
        let root = temp.path().join("Selected Folder");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("original.bin"), b"original").unwrap();
        let held_root = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&root)
            .unwrap();

        let moved = temp.path().join("Moved Folder");
        std::fs::rename(&root, &moved).unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("replacement.bin"), b"replacement").unwrap();

        let outcome = DiskAnalyzer::with_max_depth(2)
            .analyze_controlled_descriptor(&held_root, &root, || false, |_| {})
            .unwrap();

        let children = &outcome.usage[0].children;
        assert!(children
            .iter()
            .any(|entry| entry.path.ends_with("original.bin")));
        assert!(children
            .iter()
            .all(|entry| !entry.path.ends_with("replacement.bin")));
    }

    #[cfg(unix)]
    #[test]
    fn controlled_analysis_caps_collection_at_the_actionable_result_budget() {
        use std::os::unix::fs::OpenOptionsExt;

        let temp = TempDir::new().unwrap();
        for index in 0..4097 {
            std::fs::write(temp.path().join(format!("candidate-{index:04}.bin")), b"x").unwrap();
        }
        let held_root = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(temp.path())
            .unwrap();

        let outcome = DiskAnalyzer::with_max_depth(2)
            .analyze_controlled_descriptor(&held_root, temp.path(), || false, |_| {})
            .unwrap();

        assert!(outcome.finding_limit_exceeded);
        assert_eq!(outcome.usage[0].children.len(), 4096);
        assert_eq!(outcome.usage[0].file_count, 4096);
        assert_eq!(outcome.coverage.reviewed_entries, 4098);
        assert!(outcome.usage[0]
            .children
            .iter()
            .all(|child| child.children.is_empty()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn controlled_analysis_reports_resource_limit_without_leaking_descriptors() {
        use std::collections::HashSet;
        use std::mem::MaybeUninit;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

        fn fixture_descriptor_count(identities: &HashSet<(u64, u64)>) -> usize {
            (0..4096)
                .filter(|descriptor| {
                    let mut stat = MaybeUninit::<libc::stat>::uninit();
                    if unsafe { libc::fstat(*descriptor, stat.as_mut_ptr()) } != 0 {
                        return false;
                    }
                    let stat = unsafe { stat.assume_init() };
                    identities.contains(&(stat.st_dev as u64, stat.st_ino))
                })
                .count()
        }

        let temp = TempDir::new().unwrap();
        let mut directory = temp.path().to_path_buf();
        let mut identities = HashSet::new();
        let root_metadata = std::fs::metadata(&directory).unwrap();
        identities.insert((root_metadata.dev(), root_metadata.ino()));
        for depth in 0..80 {
            directory = directory.join(format!("level-{depth:02}"));
            std::fs::create_dir(&directory).unwrap();
            let metadata = std::fs::metadata(&directory).unwrap();
            identities.insert((metadata.dev(), metadata.ino()));
        }
        std::fs::write(directory.join("too-deep.bin"), b"fixture").unwrap();
        let held_root = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(temp.path())
            .unwrap();
        let baseline = fixture_descriptor_count(&identities);
        assert_eq!(baseline, 1, "fixture must begin with only its held root fd");
        let mut high_water = baseline;

        let outcome = DiskAnalyzer::with_max_depth(3)
            .analyze_controlled_descriptor(
                &held_root,
                temp.path(),
                || {
                    high_water = high_water.max(fixture_descriptor_count(&identities));
                    false
                },
                |_| {},
            )
            .unwrap();

        assert!(
            high_water <= baseline + 128,
            "fixture fd high-water was {high_water}"
        );
        assert!(
            outcome.finding_limit_exceeded,
            "unvisited descendants must not be reported as a complete scan"
        );
        assert!(outcome.coverage.reviewed_entries < 82);
        assert_eq!(outcome.usage[0].file_count, 0);
        assert_eq!(fixture_descriptor_count(&identities), baseline);
    }

    #[test]
    #[ignore = "layer-b: analyzes the current user's home directory read-only"]
    fn real_home_space_lens_respects_reference_budget() {
        assert_eq!(
            std::env::var_os("EMERALD_TEST_USE_REAL_HOME").as_deref(),
            Some(std::ffi::OsStr::new("1")),
            "Layer B requires EMERALD_TEST_USE_REAL_HOME=1"
        );
        let home = crate::home_dir().unwrap();
        let started = std::time::Instant::now();
        DiskAnalyzer::with_max_depth(2).analyze(&[home]).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(180),
            "Space Lens exceeded the 180-second reference budget"
        );
    }

    #[test]
    #[ignore = "layer-b: creates and scans 10,000 local fixture files"]
    fn real_ten_thousand_entry_storage_scan_records_bounds() {
        fn open_fd_count() -> usize {
            std::fs::read_dir("/dev/fd")
                .map(|entries| entries.count())
                .unwrap_or(0)
        }

        fn current_rss_bytes() -> u64 {
            let system = sysinfo::System::new_all();
            sysinfo::get_current_pid()
                .ok()
                .and_then(|pid| system.process(pid))
                .map(sysinfo::Process::memory)
                .unwrap_or(0)
        }

        #[derive(Clone)]
        struct FirstProgress {
            started: Instant,
            first: Arc<Mutex<Option<Duration>>>,
        }

        impl FfiProgressCallback for FirstProgress {
            fn on_progress(&self, _progress: FfiProgressInfo) {
                self.first
                    .lock()
                    .unwrap()
                    .get_or_insert_with(|| self.started.elapsed());
            }
        }

        assert_eq!(
            std::env::var("EMERALD_TEST_STORAGE_10K").as_deref(),
            Ok("1"),
            "Layer B requires exact EMERALD_TEST_STORAGE_10K=1"
        );
        let fixture = TempDir::new().unwrap();
        for index in 0..10_000_u32 {
            std::fs::write(fixture.path().join(format!("clean-{index:05}.txt")), b"x").unwrap();
        }

        let canonical = fixture.path().canonicalize().unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(canonical.display().to_string())
            .unwrap();
        let rss_before = current_rss_bytes();
        let fd_before = open_fd_count();
        let started = Instant::now();
        let first = Arc::new(Mutex::new(None));
        let result = engine
            .analyze_selected_root(
                authority.authority_id,
                None,
                None,
                2,
                Box::new(FirstProgress {
                    started,
                    first: Arc::clone(&first),
                }),
                &CancellationToken::new(),
            )
            .unwrap();
        let elapsed = started.elapsed();
        let first_progress = first.lock().unwrap().expect("first progress");
        let rss_delta = current_rss_bytes().saturating_sub(rss_before);
        let fd_delta = open_fd_count().abs_diff(fd_before);

        assert_eq!(result.entries.len(), 4_096);
        assert_eq!(result.total_files, 4_096);
        assert_eq!(result.coverage.reviewed_entries, 4_098);
        assert_eq!(result.coverage.terminal, FfiScanTerminal::Partial);
        assert_eq!(
            result.coverage.issue_reasons,
            vec![FfiScanIssueReason::FindingLimitExceeded]
        );
        assert_eq!(result.coverage.unavailable_entries, 0);
        assert_eq!(result.coverage.skipped_entries, 0);
        assert!(first_progress <= Duration::from_millis(250));
        assert!(elapsed <= Duration::from_secs(30));
        assert!(rss_delta <= 512 * 1024 * 1024);
        assert!(fd_delta <= 8);
        eprintln!(
            "storage-10k input_files=10000 retained_entries={} retained_files={} reviewed_entries={} terminal={:?} issue_reasons={:?} unavailable_entries={} skipped_entries={} elapsed_ms={} first_progress_us={} rss_delta={} fd_delta={}",
            result.entries.len(),
            result.total_files,
            result.coverage.reviewed_entries,
            result.coverage.terminal,
            result.coverage.issue_reasons,
            result.coverage.unavailable_entries,
            result.coverage.skipped_entries,
            elapsed.as_millis(),
            first_progress.as_micros(),
            rss_delta,
            fd_delta
        );
    }
}
