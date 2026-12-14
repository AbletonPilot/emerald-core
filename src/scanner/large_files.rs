//! Large and old files finder
//!
//! Finds files that take up significant space or haven't been used in a long time.
//! What the walk skips follows Purge's `LargeFileScanPolicy` and `LargeFileScanner`
//! (MIT, © 2026 Jithin Sabu, commit 7ef6695): personal files only, never the inside
//! of a bundle, a managed library, a model store or a project's build output.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::info;
use walkdir::WalkDir;

/// Large file info
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LargeFile {
    pub path: PathBuf,
    pub size: u64,
    pub last_accessed: SystemTime,
    pub last_modified: SystemTime,
    /// Days since the later of `last_accessed` and `last_modified`.
    pub age_days: u64,
    /// Another name points at the same data, so trashing this one frees nothing.
    #[serde(default)]
    pub hard_linked: bool,
}

/// A folder the walk stepped over whole. Its contents belong to the app that
/// owns it, so nothing inside is ever listed one file at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkippedFolderKind {
    /// A downloaded-model store (Ollama, Hugging Face, LM Studio…): one blob can back
    /// several models, and the app that downloaded them keeps its own list.
    ModelStore,
    /// A Parallels, UTM or VMware Fusion bundle: its disk files are one machine.
    VirtualMachine,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SkippedFolder {
    pub path: PathBuf,
    pub size: u64,
    pub kind: SkippedFolderKind,
    /// The app that owns it ("UTM", "Ollama"), a product name; "" for media libraries.
    pub source: &'static str,
    /// Every item inside was read. Otherwise `size` is only what could be read.
    pub complete: bool,
}

/// Criteria for finding large/old files
#[derive(Debug, Clone, PartialEq)]
pub struct FindCriteria {
    /// Minimum file size in bytes
    pub min_size: u64,
    /// Minimum age in days (files not accessed for this many days)
    pub min_age_days: u64,
    /// Maximum results to return
    pub max_results: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LargeFileScanOutcome {
    pub files: Vec<LargeFile>,
    pub cancelled: bool,
    pub input_unavailable: bool,
    /// More files matched than `max_results`; only the first ones are kept.
    pub truncated: bool,
    pub skips: LargeFileSkips,
    /// Files and folders the user excluded, never entered or listed.
    pub excluded: u64,
}

/// What the walk left off the list on purpose, so an empty or short result can
/// say why (Purge `LargeFileScanSummary`).
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct LargeFileSkips {
    pub folders: Vec<SkippedFolder>,
    /// Files over the filters that are only in the cloud: no bytes on this Mac,
    /// and trashing one removes it from every device.
    pub cloud_only_count: u64,
    pub cloud_only_bytes: u64,
    /// The models inside summarized model stores that pass the filters (Purge `AIModelScanner`).
    pub models: Vec<super::model_units::ModelUnit>,
}

/// `SF_DATALESS`: a File Provider placeholder whose contents are not on disk.
const SF_DATALESS: u32 = 0x4000_0000;
/// User and system immutable or append-only: the file can't be removed.
const REMOVAL_BLOCKING_FLAGS: u32 = 0x2 | 0x4 | 0x0002_0000 | 0x0004_0000;

fn is_cloud_placeholder(flags: u32) -> bool {
    flags & SF_DATALESS != 0
}

/// Media libraries (Purge `SkippedLibrary.extensions`). Their app asks for consent before
/// anyone reads them, so they are stepped over unopened and unmeasured (`consent_guarded`).
const MEDIA_LIBRARY_EXTENSIONS: &[&str] = &[
    "photoslibrary",
    "imovielibrary",
    "tvlibrary",
    "musiclibrary",
    "theater",
];

/// Bundles that are one item to the user. Purge's walk relies on LaunchServices'
/// package flag; the engine has no LaunchServices, so the common ones are named.
const BUNDLE_EXTENSIONS: &[&str] = &[
    "app",
    "bundle",
    "framework",
    "plugin",
    "kext",
    "xpc",
    "appex",
    "prefpane",
    "saver",
    "qlgenerator",
    "mdimporter",
    "sparsebundle",
    "backupbundle",
    "xcarchive",
    "xcodeproj",
    "xcworkspace",
    "playground",
    "rtfd",
    "pages",
    "numbers",
    "key",
    "fcpbundle",
    "logicx",
    "band",
    "download",
];

/// Purge `VirtualMachineApp`: a VM bundle is one item, summarized and never walked into,
/// so no disk file inside it is ever listed alone.
const VIRTUAL_MACHINE_APPS: &[(&str, &str)] = &[
    ("pvm", "Parallels Desktop"),
    ("utm", "UTM"),
    ("vmwarevm", "VMware Fusion"),
];

/// Purge `AIModelScanPolicy.roots`, as the folders they sit in under home. Inside the
/// chosen folder, a folder whose path ends with one of these is a model store.
const MODEL_STORE_ROOTS: &[(&[&str], &str)] = &[
    (&[".ollama", "models"], "Ollama"),
    (&[".lmstudio", "models"], "LM Studio"),
    (&[".cache", "lm-studio", "models"], "LM Studio"),
    (&[".cache", "huggingface", "hub"], "Hugging Face"),
    (&["Documents", "huggingface", "models"], "Hugging Face"),
    (
        &["Library", "Caches", "huggingface", "models"],
        "Hugging Face",
    ),
    (&[".cache", "torch", "hub", "checkpoints"], "PyTorch Hub"),
    (&[".cache", "whisper"], "Whisper"),
    (
        &["Library", "Application Support", "nomic.ai", "GPT4All"],
        "GPT4All",
    ),
    (
        &["Library", "Application Support", "Jan", "data", "models"],
        "Jan",
    ),
    (&["jan", "models"], "Jan"),
    (&[".diffusionbee", "downloads"], "DiffusionBee"),
    (
        &[
            "Library",
            "Containers",
            "com.liuliu.draw-things",
            "Data",
            "Documents",
            "Models",
        ],
        "Draw Things",
    ),
];

/// Purge `excludedFolderNames` that carry no extension.
const MANAGED_FOLDER_NAMES: &[&str] = &["Photo Booth Library", "GarageBand", "Backups.backupdb"];

/// Purge `projectArtifactFolderNames`: Dev Junk offers these folders whole.
const PROJECT_ARTIFACT_FOLDER_NAMES: &[&str] = &[
    "node_modules",
    "bower_components",
    "Pods",
    "Carthage",
    "DerivedData",
    "vendor",
    "venv",
    "__pycache__",
    "site-packages",
    "target",
    "build",
    "Build",
    "SourcePackages",
    "intermediates",
    "dist",
    "out",
];

/// A folder to summarize: shown as `path`, sized from `measured`.
struct Summary {
    path: PathBuf,
    measured: PathBuf,
    kind: SkippedFolderKind,
    source: &'static str,
}

impl Summary {
    fn whole(path: PathBuf, kind: SkippedFolderKind, source: &'static str) -> Self {
        Self {
            measured: path.clone(),
            path,
            kind,
            source,
        }
    }
}

enum FolderRule {
    Walk,
    Skip,
    /// Skip the folder; summarize these (the folder itself, or stores inside a hidden one).
    Report(Vec<Summary>),
}

fn folder_rule(folder: &Path) -> FolderRule {
    let name = folder
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    if name.starts_with('.') {
        // Hidden folders are never listed, but a model store under one (`.ollama/models`)
        // is still summarized.
        return FolderRule::Report(model_stores_under_hidden(folder, &name));
    }
    if let Some(source) = model_store_root(folder) {
        return FolderRule::Report(vec![Summary::whole(
            folder.to_path_buf(),
            SkippedFolderKind::ModelStore,
            source,
        )]);
    }
    let extension = Path::new(name.as_ref())
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if MEDIA_LIBRARY_EXTENSIONS.contains(&extension.as_str()) {
        return FolderRule::Skip;
    }
    if let Some((_, app)) = VIRTUAL_MACHINE_APPS
        .iter()
        .find(|(ext, _)| *ext == extension)
    {
        return FolderRule::Report(vec![Summary::whole(
            folder.to_path_buf(),
            SkippedFolderKind::VirtualMachine,
            app,
        )]);
    }
    if name == "blobs" {
        if let Some(source) = blob_store_source(folder) {
            // Named by the model folder that holds it; only the blobs are measured, since
            // the walk reaches its siblings.
            return FolderRule::Report(vec![Summary {
                path: folder.parent().unwrap_or(folder).to_path_buf(),
                measured: folder.to_path_buf(),
                kind: SkippedFolderKind::ModelStore,
                source,
            }]);
        }
    }
    if BUNDLE_EXTENSIONS.contains(&extension.as_str())
        || MANAGED_FOLDER_NAMES.contains(&name.as_ref())
        || PROJECT_ARTIFACT_FOLDER_NAMES.contains(&name.as_ref())
    {
        return FolderRule::Skip;
    }
    FolderRule::Walk
}

/// `blobs` beside `snapshots` (Hugging Face hub) or `manifests` (Ollama).
fn blob_store_source(blobs: &Path) -> Option<&'static str> {
    let parent = blobs.parent()?;
    let is_dir = |sibling: &str| {
        std::fs::symlink_metadata(parent.join(sibling)).is_ok_and(|meta| meta.is_dir())
    };
    if is_dir("snapshots") {
        Some("Hugging Face")
    } else if is_dir("manifests") {
        Some("Ollama")
    } else {
        None
    }
}

fn ends_with_components(folder: &Path, components: &[&str]) -> bool {
    let mut tail = folder.components().rev();
    components.iter().rev().all(|expected| {
        tail.next()
            .is_some_and(|part| part.as_os_str() == *expected)
    })
}

fn model_store_root(folder: &Path) -> Option<&'static str> {
    MODEL_STORE_ROOTS
        .iter()
        .find(|(components, _)| ends_with_components(folder, components))
        .map(|(_, source)| *source)
}

/// True inside a known model store: a downloaded model is offered even under a Library folder.
pub(crate) fn in_model_store(path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .any(|folder| model_store_root(folder).is_some())
}

/// The model stores below a hidden folder, e.g. `.cache` → `.cache/huggingface/hub`.
fn model_stores_under_hidden(folder: &Path, name: &str) -> Vec<Summary> {
    MODEL_STORE_ROOTS
        .iter()
        .filter_map(|(components, source)| {
            let at = components.iter().position(|part| *part == name)?;
            if !ends_with_components(folder, &components[..=at]) {
                return None;
            }
            let store = components[at + 1..]
                .iter()
                .fold(folder.to_path_buf(), |path, part| path.join(part));
            (store != folder && std::fs::symlink_metadata(&store).is_ok_and(|meta| meta.is_dir()))
                .then(|| Summary::whole(store, SkippedFolderKind::ModelStore, source))
        })
        .collect()
}

/// Logical bytes under `folder`, links not followed, and whether every item was read.
/// Nil when cancelled.
fn folder_size(folder: &Path, should_cancel: &mut impl FnMut() -> bool) -> Option<(u64, bool)> {
    let mut total = 0u64;
    let mut complete = true;
    for entry in WalkDir::new(folder).follow_links(false) {
        if should_cancel() {
            return None;
        }
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        if entry.file_type().is_file() {
            match entry.metadata() {
                Ok(meta) => total = total.saturating_add(meta.len()),
                Err(_) => complete = false,
            }
        }
    }
    Some((total, complete))
}

#[cfg(target_os = "macos")]
fn file_flags(metadata: &std::fs::Metadata) -> u32 {
    use std::os::macos::fs::MetadataExt;
    metadata.st_flags()
}

#[cfg(not(target_os = "macos"))]
fn file_flags(_metadata: &std::fs::Metadata) -> u32 {
    0
}

impl Default for FindCriteria {
    fn default() -> Self {
        Self {
            min_size: crate::DEFAULT_LARGE_FILE_THRESHOLD,
            min_age_days: 365, // 1 year
            max_results: 1000,
        }
    }
}

/// Whether a walk of personal files steps over this entry: hidden items, the
/// inside of bundles, managed libraries, model stores and project output. Shared
/// with Duplicates so both offer the same files.
pub(crate) fn outside_personal_scope(path: &Path, is_dir: bool) -> bool {
    if path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('.'))
    {
        return true;
    }
    is_dir && !matches!(folder_rule(path), FolderRule::Walk)
}

/// Large and old files finder
#[derive(Default)]
pub struct LargeFileFinder {
    exclusions: crate::cleaner::user_exclusions::PathExclusionSet,
}

impl LargeFileFinder {
    pub fn new() -> Self {
        Self::default()
    }

    /// The user's exclusions: never entered, never listed (Purge `ScanExclusions`).
    pub(crate) fn excluding(
        mut self,
        exclusions: crate::cleaner::user_exclusions::PathExclusionSet,
    ) -> Self {
        self.exclusions = exclusions;
        self
    }

    /// Find large files in given paths
    pub fn find_large_files(
        &self,
        paths: &[PathBuf],
        min_size: u64,
        max_results: usize,
    ) -> Result<Vec<LargeFile>> {
        Ok(self
            .find_large_files_controlled(paths, min_size, max_results, || false)?
            .files)
    }

    pub(crate) fn find_large_files_controlled(
        &self,
        paths: &[PathBuf],
        min_size: u64,
        max_results: usize,
        mut should_cancel: impl FnMut() -> bool,
    ) -> Result<LargeFileScanOutcome> {
        info!("Searching for files larger than {} bytes", min_size);
        let mut outcome =
            self.find_controlled(paths, |size, _| size >= min_size, &mut should_cancel)?;
        outcome
            .files
            .sort_by_key(|file| std::cmp::Reverse(file.size));
        outcome.truncated = outcome.files.len() > max_results;
        outcome.files.truncate(max_results);
        info!("Found {} large files", outcome.files.len());
        Ok(outcome)
    }

    /// Find old files in given paths.
    ///
    /// `min_size` filters by file size *during* the scan — before sorting and
    /// truncation — so a few large old files are never pushed out of the
    /// result window by a flood of tiny ancient files. Pass `0` for no size
    /// floor.
    pub fn find_old_files(
        &self,
        paths: &[PathBuf],
        min_age_days: u64,
        min_size: u64,
        max_results: usize,
    ) -> Result<Vec<LargeFile>> {
        Ok(self
            .find_old_files_controlled(paths, min_age_days, min_size, max_results, || false)?
            .files)
    }

    pub(crate) fn find_old_files_controlled(
        &self,
        paths: &[PathBuf],
        min_age_days: u64,
        min_size: u64,
        max_results: usize,
        mut should_cancel: impl FnMut() -> bool,
    ) -> Result<LargeFileScanOutcome> {
        let cutoff_time =
            SystemTime::now() - std::time::Duration::from_secs(min_age_days * crate::SECS_PER_DAY);
        let mut outcome = self.find_controlled(
            paths,
            |size, last_used| size >= min_size && last_used < cutoff_time,
            &mut should_cancel,
        )?;
        outcome
            .files
            .sort_by_key(|file| file.last_accessed.max(file.last_modified));
        outcome.truncated = outcome.files.len() > max_results;
        outcome.files.truncate(max_results);
        Ok(outcome)
    }

    /// Find both large AND old files
    pub fn find_large_and_old(
        &self,
        paths: &[PathBuf],
        criteria: FindCriteria,
    ) -> Result<Vec<LargeFile>> {
        Ok(self
            .find_large_and_old_controlled(paths, criteria, || false)?
            .files)
    }

    pub(crate) fn find_large_and_old_controlled(
        &self,
        paths: &[PathBuf],
        criteria: FindCriteria,
        mut should_cancel: impl FnMut() -> bool,
    ) -> Result<LargeFileScanOutcome> {
        let cutoff_time = SystemTime::now()
            - std::time::Duration::from_secs(criteria.min_age_days * crate::SECS_PER_DAY);
        let mut outcome = self.find_controlled(
            paths,
            |size, last_used| size >= criteria.min_size && last_used < cutoff_time,
            &mut should_cancel,
        )?;
        outcome.files.sort_by(|a, b| {
            let score_a = Self::cleanup_priority_score(a.size, a.age_days);
            let score_b = Self::cleanup_priority_score(b.size, b.age_days);
            score_b
                .partial_cmp(&score_a)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        outcome.truncated = outcome.files.len() > criteria.max_results;
        outcome.files.truncate(criteria.max_results);
        Ok(outcome)
    }

    /// Generic directory scanner — walks `dir` and collects files where
    /// `predicate(size, last_used)` returns true. `last_used` is the later of the
    /// access and modification times: macOS keeps access times loosely, so a file
    /// is never called older than either one says.
    fn find_controlled(
        &self,
        paths: &[PathBuf],
        predicate: impl Fn(u64, SystemTime) -> bool,
        should_cancel: &mut impl FnMut() -> bool,
    ) -> Result<LargeFileScanOutcome> {
        use std::os::unix::fs::MetadataExt;
        let now = SystemTime::now();
        let mut outcome = LargeFileScanOutcome {
            files: Vec::new(),
            cancelled: false,
            input_unavailable: false,
            truncated: false,
            skips: LargeFileSkips::default(),
            excluded: 0,
        };
        // One row per file: a second name for listed data is the same file.
        let mut linked_seen = HashSet::new();
        for path in paths {
            if should_cancel() {
                outcome.cancelled = true;
                return Ok(outcome);
            }
            if !path.exists() {
                outcome.input_unavailable = true;
                continue;
            }
            // The selected folder itself, or a folder above it, is excluded.
            if self.exclusions.covers(path) {
                outcome.excluded += 1;
                continue;
            }
            let mut walker = crate::scanner::consent_guarded::GuardedWalk::new(path);
            while let Some(entry) = walker.next() {
                if should_cancel() {
                    outcome.cancelled = true;
                    return Ok(outcome);
                }
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) => {
                        outcome.input_unavailable = true;
                        continue;
                    }
                };
                // The selected folder itself is walked whatever it is called.
                if entry.depth() == 0 {
                    continue;
                }
                if self.exclusions.covers(entry.path()) {
                    outcome.excluded += 1;
                    if entry.file_type().is_dir() {
                        walker.skip_current_dir();
                    }
                    continue;
                }
                if entry.file_type().is_dir() {
                    match folder_rule(entry.path()) {
                        FolderRule::Walk => {}
                        FolderRule::Skip => walker.skip_current_dir(),
                        FolderRule::Report(summaries) => {
                            walker.skip_current_dir();
                            for summary in summaries {
                                let Some((size, complete)) =
                                    folder_size(&summary.measured, should_cancel)
                                else {
                                    outcome.cancelled = true;
                                    return Ok(outcome);
                                };
                                if summary.kind == SkippedFolderKind::ModelStore
                                    && summary.path == summary.measured
                                {
                                    let Some(models) = super::model_units::model_units(
                                        &summary.path,
                                        summary.source,
                                        should_cancel,
                                    ) else {
                                        outcome.cancelled = true;
                                        return Ok(outcome);
                                    };
                                    outcome.skips.models.extend(models.into_iter().filter(
                                        |model| {
                                            predicate(model.size, model.last_used)
                                                && !self.exclusions.covers(&model.path)
                                        },
                                    ));
                                }
                                outcome.skips.folders.push(SkippedFolder {
                                    path: summary.path,
                                    size,
                                    kind: summary.kind,
                                    source: summary.source,
                                    complete,
                                });
                            }
                        }
                    }
                    continue;
                }
                if !entry.file_type().is_file()
                    || entry.file_name().to_string_lossy().starts_with('.')
                {
                    continue;
                }
                let metadata = match entry.metadata() {
                    Ok(metadata) => metadata,
                    Err(_) => {
                        outcome.input_unavailable = true;
                        continue;
                    }
                };
                let size = metadata.len();
                let last_accessed = metadata.accessed().unwrap_or(SystemTime::UNIX_EPOCH);
                let last_modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                let last_used = last_accessed.max(last_modified);
                if !predicate(size, last_used) {
                    continue;
                }
                let flags = file_flags(&metadata);
                if is_cloud_placeholder(flags) {
                    outcome.skips.cloud_only_count += 1;
                    outcome.skips.cloud_only_bytes =
                        outcome.skips.cloud_only_bytes.saturating_add(size);
                    continue;
                }
                if flags & REMOVAL_BLOCKING_FLAGS != 0 {
                    continue;
                }
                let hard_linked = metadata.nlink() > 1;
                if hard_linked && !linked_seen.insert((metadata.dev(), metadata.ino())) {
                    continue;
                }
                let age_days = now
                    .duration_since(last_used)
                    .unwrap_or(Duration::ZERO)
                    .as_secs()
                    / crate::SECS_PER_DAY;
                outcome.files.push(LargeFile {
                    path: entry.path().to_path_buf(),
                    size,
                    last_accessed,
                    last_modified,
                    age_days,
                    hard_linked,
                });
            }
        }
        Ok(outcome)
    }

    /// Compute a cleanup-priority score that balances size and neglect.
    ///
    /// `log2(size_in_MB)` dampens size so a 10 GB file doesn't automatically
    /// dominate a 100 MB file. Linear `age_days` ensures long-neglected files
    /// rise to the top. The result is multiplied so the unit is roughly
    /// "log-megabyte-days".
    ///
    /// Examples (higher = more urgent to clean):
    ///   100 MB / 730 days → log2(100) × 730 ≈ 4 862
    ///   10 GB  /  30 days → log2(10240) × 30 ≈ 399
    fn cleanup_priority_score(size_bytes: u64, age_days: u64) -> f64 {
        let size_mb = size_bytes as f64 / (1024.0 * 1024.0);
        // log2(1 + mb) avoids log(0) and keeps sub-MB files positive
        let size_factor = (1.0 + size_mb).log2();
        let age_factor = age_days as f64;
        size_factor * age_factor
    }

    /// Calculate total size of large files
    pub fn calculate_total_size(files: &[LargeFile]) -> u64 {
        files.iter().map(|f| f.size).sum()
    }

    /// Legacy fixture helper retained only for scanner unit tests. Product
    /// callers must supply a verified selected-root authority.
    #[cfg(test)]
    pub fn default_old_file_paths() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Some(home) = crate::home_dir() {
            paths.push(home.join("Documents"));
            paths.push(home.join("Downloads"));
            paths.push(home.join("Desktop"));
            paths.push(home.join("Movies"));
            paths.push(home.join("Music"));
            paths.push(home.join("Pictures"));
        }
        paths
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tempfile::TempDir;

    fn create_test_file(dir: &Path, name: &str, size: usize) -> PathBuf {
        let path = dir.join(name);
        let content = vec![0u8; size];
        fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn test_find_criteria_default() {
        let criteria = FindCriteria::default();
        assert_eq!(criteria.min_size, 100 * 1024 * 1024); // 100MB
        assert_eq!(criteria.min_age_days, 365);
        assert_eq!(criteria.max_results, 1000);
    }

    #[test]
    fn test_large_file_struct() {
        let file = LargeFile {
            path: PathBuf::from("/test/file.dat"),
            size: 1024 * 1024,
            last_accessed: SystemTime::now(),
            last_modified: SystemTime::now(),
            age_days: 100,
            hard_linked: false,
        };
        assert_eq!(file.size, 1024 * 1024);
        assert_eq!(file.age_days, 100);
        assert_eq!(file.path, PathBuf::from("/test/file.dat"));
    }

    #[test]
    fn test_calculate_total_size() {
        let files = vec![
            LargeFile {
                path: PathBuf::from("/a"),
                size: 100,
                last_accessed: SystemTime::now(),
                last_modified: SystemTime::now(),
                age_days: 0,
                hard_linked: false,
            },
            LargeFile {
                path: PathBuf::from("/b"),
                size: 200,
                last_accessed: SystemTime::now(),
                last_modified: SystemTime::now(),
                age_days: 0,
                hard_linked: false,
            },
            LargeFile {
                path: PathBuf::from("/c"),
                size: 300,
                last_accessed: SystemTime::now(),
                last_modified: SystemTime::now(),
                age_days: 0,
                hard_linked: false,
            },
        ];
        assert_eq!(LargeFileFinder::calculate_total_size(&files), 600);
    }

    #[test]
    fn test_calculate_total_size_empty() {
        let files: Vec<LargeFile> = Vec::new();
        assert_eq!(LargeFileFinder::calculate_total_size(&files), 0);
    }

    #[test]
    fn test_find_large_files() {
        let dir = TempDir::new().unwrap();
        let dir_path = dir.path().to_path_buf();

        // Create files of various sizes
        create_test_file(dir.path(), "small.txt", 100); // 100 bytes
        create_test_file(dir.path(), "medium.dat", 5000); // 5KB
        create_test_file(dir.path(), "large.dat", 50_000); // 50KB

        let finder = LargeFileFinder::new();
        let paths = vec![dir_path];

        // Find files >= 1000 bytes
        let results = finder.find_large_files(&paths, 1000, 100).unwrap();
        assert_eq!(results.len(), 2); // medium + large

        // Find files >= 10000 bytes
        let results = finder.find_large_files(&paths, 10_000, 100).unwrap();
        assert_eq!(results.len(), 1); // large only
        assert_eq!(results[0].size, 50_000);
    }

    #[test]
    fn test_find_large_files_empty_dir() {
        let dir = TempDir::new().unwrap();
        let finder = LargeFileFinder::new();
        let paths = vec![dir.path().to_path_buf()];

        let results = finder.find_large_files(&paths, 1000, 100).unwrap();
        assert!(results.is_empty());
    }

    #[test]
    fn controlled_scan_stops_during_traversal_and_preserves_partial_truth() {
        let dir = TempDir::new().unwrap();
        for index in 0..100 {
            create_test_file(dir.path(), &format!("candidate-{index}.bin"), 32);
        }
        let polls = AtomicUsize::new(0);

        let outcome = LargeFileFinder::new()
            .find_large_files_controlled(&[dir.path().to_path_buf()], 0, 100, || {
                polls.fetch_add(1, Ordering::SeqCst) >= 5
            })
            .unwrap();

        assert!(outcome.cancelled);
        assert!(outcome.files.len() < 100);
        assert!(polls.load(Ordering::SeqCst) <= 8);
    }

    #[test]
    fn test_find_large_files_nonexistent_path() {
        let finder = LargeFileFinder::new();
        let paths = vec![PathBuf::from("/nonexistent/path/xyz")];

        let results = finder.find_large_files(&paths, 1000, 100).unwrap();
        assert!(results.is_empty());
    }

    #[test]
    fn test_find_old_files() {
        let dir = TempDir::new().unwrap();
        let dir_path = dir.path().to_path_buf();

        // Create a file (will have current access time)
        create_test_file(dir.path(), "recent.txt", 100);

        let finder = LargeFileFinder::new();
        let paths = vec![dir_path];

        // Looking for files > 365 days old — recent file should NOT match
        let results = finder.find_old_files(&paths, 365, 0, 100).unwrap();
        assert!(
            results.is_empty(),
            "Recently created file should not be considered old"
        );

        // Looking for files > 0 days old — any file matches
        let results = finder.find_old_files(&paths, 0, 0, 100).unwrap();
        assert!(
            !results.is_empty(),
            "File should match with 0 day threshold"
        );

        // With a size floor above the file size, nothing matches even at 0 days.
        let results = finder.find_old_files(&paths, 0, 10_000, 100).unwrap();
        assert!(
            results.is_empty(),
            "100-byte file must be excluded by a 10 KB size floor"
        );
    }

    #[test]
    fn test_find_large_and_old_combined() {
        let dir = TempDir::new().unwrap();
        let dir_path = dir.path().to_path_buf();

        create_test_file(dir.path(), "big_recent.dat", 50_000);
        create_test_file(dir.path(), "small_recent.txt", 100);

        let finder = LargeFileFinder::new();
        let paths = vec![dir_path];

        let criteria = FindCriteria {
            min_size: 10_000,
            min_age_days: 365, // 1 year
            max_results: 100,
        };

        // Recent files should NOT match even if large (needs both criteria)
        let results = finder.find_large_and_old(&paths, criteria).unwrap();
        assert!(
            results.is_empty(),
            "Recent files should not match combined criteria"
        );
    }

    #[test]
    fn test_find_large_files_sorted_by_size() {
        let dir = TempDir::new().unwrap();
        let dir_path = dir.path().to_path_buf();

        create_test_file(dir.path(), "a.dat", 1000);
        create_test_file(dir.path(), "b.dat", 5000);
        create_test_file(dir.path(), "c.dat", 3000);

        let finder = LargeFileFinder::new();
        let results = finder.find_large_files(&[dir_path], 500, 100).unwrap();

        // Should be sorted largest first
        assert_eq!(results.len(), 3);
        assert!(results[0].size >= results[1].size);
        assert!(results[1].size >= results[2].size);
    }

    #[test]
    fn test_find_large_files_max_results() {
        let dir = TempDir::new().unwrap();
        let dir_path = dir.path().to_path_buf();

        for i in 0..10 {
            create_test_file(dir.path(), &format!("file_{i}.dat"), 5000);
        }

        let finder = LargeFileFinder::new();
        let results = finder.find_large_files(&[dir_path], 1000, 3).unwrap();

        assert_eq!(results.len(), 3); // Limited to 3
    }

    #[test]
    fn test_default_old_file_paths() {
        let paths = LargeFileFinder::default_old_file_paths();
        // Should have standard user directories
        assert!(!paths.is_empty());
        // At least Documents and Downloads should be present
        let path_strs: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
        assert!(path_strs.iter().any(|p| p.contains("Documents")));
        assert!(path_strs.iter().any(|p| p.contains("Downloads")));
        assert!(path_strs.iter().any(|p| p.contains("Desktop")));
    }

    #[test]
    fn test_cleanup_priority_score_neglected_beats_recent_large() {
        // A 100 MB file neglected for 2 years should outscore
        // a 10 GB file accessed 30 days ago.
        let neglected_100mb_2yr = LargeFileFinder::cleanup_priority_score(100 * 1024 * 1024, 730);
        let recent_10gb_30d = LargeFileFinder::cleanup_priority_score(10 * 1024 * 1024 * 1024, 30);
        assert!(
            neglected_100mb_2yr > recent_10gb_30d,
            "100 MB/730 days ({neglected_100mb_2yr:.1}) should outscore \
             10 GB/30 days ({recent_10gb_30d:.1})"
        );
    }

    #[test]
    fn test_cleanup_priority_score_same_size_older_wins() {
        // Same size, older file should always score higher.
        let old = LargeFileFinder::cleanup_priority_score(500 * 1024 * 1024, 365);
        let recent = LargeFileFinder::cleanup_priority_score(500 * 1024 * 1024, 30);
        assert!(old > recent);
    }

    #[test]
    fn test_cleanup_priority_score_same_age_larger_wins() {
        // Same age, larger file should score higher.
        let large = LargeFileFinder::cleanup_priority_score(1024 * 1024 * 1024, 180);
        let small = LargeFileFinder::cleanup_priority_score(50 * 1024 * 1024, 180);
        assert!(large > small);
    }

    #[test]
    fn test_cleanup_priority_score_zero_age_is_zero() {
        // A file accessed today (age=0) should score 0 regardless of size.
        let score = LargeFileFinder::cleanup_priority_score(10 * 1024 * 1024 * 1024, 0);
        assert_eq!(score, 0.0);
    }

    fn big(dir: &Path, relative: &str) -> PathBuf {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, vec![0u8; 4096]).unwrap();
        path
    }

    fn listed_names(outcome: &LargeFileScanOutcome) -> Vec<String> {
        let mut names: Vec<String> = outcome
            .files
            .iter()
            .map(|file| {
                file.path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    fn scan_all(dir: &Path) -> LargeFileScanOutcome {
        LargeFileFinder::new()
            .find_large_files_controlled(&[dir.to_path_buf()], 1024, 100, || false)
            .unwrap()
    }

    #[test]
    fn hidden_items_bundles_and_project_output_are_never_listed() {
        let dir = TempDir::new().unwrap();
        big(dir.path(), "keep.mov");
        big(dir.path(), ".hidden.bin");
        big(dir.path(), ".git/objects/pack.bin");
        big(dir.path(), "Tool.app/Contents/Resources/inside.bin");
        big(dir.path(), "Backup.sparsebundle/bands/0");
        big(dir.path(), "Report.pages/Data/image.png");
        big(dir.path(), "Windows.pvm/disk.hdd");
        big(dir.path(), "web/node_modules/pkg/lib.bin");
        big(dir.path(), "game/target/debug/game.bin");
        big(dir.path(), "ios/build/SourcePackages/repo.pack");

        let outcome = scan_all(dir.path());

        assert_eq!(listed_names(&outcome), vec!["keep.mov"]);
    }

    // Purge `LargeFileScanner` (a VM bundle is one item, never walked into) and
    // `AIModelScanPolicy.roots` (model stores by their known folders), inside the chosen folder.
    #[test]
    fn virtual_machines_and_model_stores_are_summarized_once_with_their_app() {
        let dir = TempDir::new().unwrap();
        big(dir.path(), "Windows.pvm/disk.hdd");
        big(dir.path(), "VMs/Linux.utm/Data/disk.qcow2");
        // Inside a VM: part of its size, never a second summary.
        big(
            dir.path(),
            "VMs/Linux.utm/Data/.ollama/models/blobs/sha256-in-vm",
        );
        big(dir.path(), ".ollama/models/blobs/sha256-abc");
        fs::create_dir_all(dir.path().join(".ollama/models/manifests")).unwrap();
        big(
            dir.path(),
            ".cache/huggingface/hub/models--org--tiny/blobs/1f2e",
        );
        // Hidden and not a model store: still never listed.
        big(dir.path(), ".cache/other-tool/cache.bin");
        big(dir.path(), ".lmstudio/models/publisher/model/model.gguf");
        big(
            dir.path(),
            "Library/Caches/huggingface/models/app/model.safetensors",
        );
        big(dir.path(), "keep.mov");

        let outcome = scan_all(dir.path());

        assert_eq!(listed_names(&outcome), vec!["keep.mov"]);
        let mut summary: Vec<(String, SkippedFolderKind, &str, u64)> = outcome
            .skips
            .folders
            .iter()
            .map(|folder| {
                let relative = folder.path.strip_prefix(dir.path()).unwrap();
                (
                    relative.display().to_string(),
                    folder.kind,
                    folder.source,
                    folder.size,
                )
            })
            .collect();
        summary.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            summary,
            vec![
                (
                    ".cache/huggingface/hub".to_string(),
                    SkippedFolderKind::ModelStore,
                    "Hugging Face",
                    4096
                ),
                (
                    ".lmstudio/models".to_string(),
                    SkippedFolderKind::ModelStore,
                    "LM Studio",
                    4096
                ),
                (
                    ".ollama/models".to_string(),
                    SkippedFolderKind::ModelStore,
                    "Ollama",
                    4096
                ),
                (
                    "Library/Caches/huggingface/models".to_string(),
                    SkippedFolderKind::ModelStore,
                    "Hugging Face",
                    4096
                ),
                (
                    "VMs/Linux.utm".to_string(),
                    SkippedFolderKind::VirtualMachine,
                    "UTM",
                    8192
                ),
                (
                    "Windows.pvm".to_string(),
                    SkippedFolderKind::VirtualMachine,
                    "Parallels Desktop",
                    4096
                ),
            ]
        );
        assert!(outcome.skips.folders.iter().all(|folder| folder.complete));
    }

    /// A size read only in part is never shown as the whole: no estimate fills the gap.
    #[test]
    fn a_summary_that_cannot_read_everything_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        big(dir.path(), "Mac.utm/Data/disk.img");
        big(dir.path(), "Mac.utm/Locked/secret.img");
        let locked = dir.path().join("Mac.utm/Locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

        let outcome = scan_all(dir.path());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

        let vm = &outcome.skips.folders[0];
        assert_eq!(vm.kind, SkippedFolderKind::VirtualMachine);
        assert_eq!(vm.size, 4096);
        assert!(!vm.complete);
    }

    #[test]
    fn consent_guarded_places_are_never_opened_and_model_stores_are_reported() {
        let dir = TempDir::new().unwrap();
        let locked = crate::scanner::consent_guarded::LockedGuardedFolders::create(dir.path());
        big(dir.path(), "hub/models--org--tiny/blobs/1f2e3d");
        fs::create_dir_all(dir.path().join("hub/models--org--tiny/snapshots/main")).unwrap();
        big(dir.path(), "ollama/models/blobs/sha256-abc");
        fs::create_dir_all(dir.path().join("ollama/models/manifests")).unwrap();
        // A folder that only happens to be called `blobs` is the user's.
        big(dir.path(), "art/blobs/sketch.psd");

        let outcome = scan_all(dir.path());

        assert!(
            !outcome.input_unavailable,
            "a locked guarded folder was opened"
        );
        locked.assert_walk_never_opened(dir.path());
        assert_eq!(listed_names(&outcome), vec!["sketch.psd"]);
        let mut skipped: Vec<(String, SkippedFolderKind, u64)> = outcome
            .skips
            .folders
            .iter()
            .map(|folder| {
                let name = folder
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                (name, folder.kind, folder.size)
            })
            .collect();
        skipped.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            skipped,
            vec![
                ("models".to_string(), SkippedFolderKind::ModelStore, 4096),
                (
                    "models--org--tiny".to_string(),
                    SkippedFolderKind::ModelStore,
                    4096
                ),
            ]
        );
    }

    #[test]
    fn a_hard_linked_file_is_listed_once_and_marked() {
        let dir = TempDir::new().unwrap();
        let original = big(dir.path(), "a/movie.mov");
        fs::create_dir_all(dir.path().join("b")).unwrap();
        fs::hard_link(&original, dir.path().join("b/movie-link.mov")).unwrap();
        big(dir.path(), "c/single.mov");

        let outcome = scan_all(dir.path());

        assert_eq!(outcome.files.len(), 2);
        let linked: Vec<bool> = {
            let mut files = outcome.files.clone();
            files.sort_by(|a, b| a.path.cmp(&b.path));
            files.iter().map(|file| file.hard_linked).collect()
        };
        assert_eq!(linked, vec![true, false]);
    }

    #[test]
    fn last_used_is_the_later_of_access_and_modification() {
        let dir = TempDir::new().unwrap();
        let old = SystemTime::now() - Duration::from_secs(400 * crate::SECS_PER_DAY);
        let now = SystemTime::now();
        let read_long_ago = big(dir.path(), "edited-today.mov");
        let edited_long_ago = big(dir.path(), "opened-today.mov");
        let untouched = big(dir.path(), "untouched.mov");
        filetime::set_file_times(&read_long_ago, old.into(), now.into()).unwrap();
        filetime::set_file_times(&edited_long_ago, now.into(), old.into()).unwrap();
        filetime::set_file_times(&untouched, old.into(), old.into()).unwrap();

        let outcome = LargeFileFinder::new()
            .find_old_files_controlled(&[dir.path().to_path_buf()], 365, 1024, 100, || false)
            .unwrap();

        assert_eq!(listed_names(&outcome), vec!["untouched.mov"]);
        assert!(outcome.files[0].age_days >= 399);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_locked_file_is_not_offered() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let dir = TempDir::new().unwrap();
        let locked = big(dir.path(), "locked.mov");
        big(dir.path(), "free.mov");
        let c_path = CString::new(locked.as_os_str().as_bytes()).unwrap();
        // SAFETY: a NUL-terminated path inside this test's temporary folder.
        assert_eq!(
            unsafe { libc::chflags(c_path.as_ptr(), libc::UF_IMMUTABLE as _) },
            0
        );

        let outcome = scan_all(dir.path());
        // SAFETY: as above; clears the flag so the temporary folder can be removed.
        unsafe { libc::chflags(c_path.as_ptr(), 0) };

        assert_eq!(listed_names(&outcome), vec!["free.mov"]);
    }

    #[test]
    fn a_cloud_placeholder_is_recognised_by_its_dataless_flag() {
        assert!(is_cloud_placeholder(SF_DATALESS));
        assert!(is_cloud_placeholder(SF_DATALESS | 0x2));
        assert!(!is_cloud_placeholder(0));
        assert!(!is_cloud_placeholder(0x2));
    }

    #[test]
    fn test_large_file_serialization() {
        let file = LargeFile {
            path: PathBuf::from("/test/file.dat"),
            size: 1024,
            last_accessed: SystemTime::UNIX_EPOCH,
            last_modified: SystemTime::UNIX_EPOCH,
            age_days: 500,
            hard_linked: false,
        };
        let json = serde_json::to_string(&file).unwrap();
        assert!(json.contains("file.dat"));
        assert!(json.contains("1024"));
        assert!(json.contains("500"));

        let deserialized: LargeFile = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.size, 1024);
        assert_eq!(deserialized.age_days, 500);
    }
}
