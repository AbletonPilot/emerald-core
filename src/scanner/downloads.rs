//! Downloads folder cleanup scanner
//!
//! Dedicated scanner for ~/Downloads folder:
//! - Installer junk (.dmg, .pkg, .iso) — typically unneeded after installation
//! - Archive remnants (.zip, .tar.gz, .rar) with extracted content alongside
//! - Incomplete/partial downloads (.crdownload, .part, .download)
//! - Duplicate downloads (e.g. "file (1).pdf", "file (2).pdf")
//! - Old downloads (files untouched for > N days)

use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[cfg(unix)]
use std::ffi::CString;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info};
use walkdir::WalkDir;

/// Category of a download item found for cleanup
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadCategory {
    /// Disk images and installers (.dmg, .pkg, .iso, .app.zip)
    Installer,
    /// Archives that likely have extracted content nearby (.zip, .tar.gz, .rar, .7z)
    ArchiveRemnant,
    /// Incomplete/partial downloads (.crdownload, .part, .download, .partial)
    Incomplete,
    /// Duplicate downloads — "name (N).ext" pattern
    DuplicateDownload,
    /// Old files untouched for a long time
    OldDownload,
    /// Filename evidence only; captures remain personal files for explicit review.
    Screenshot,
}

impl DownloadCategory {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Installer => "Installer",
            Self::ArchiveRemnant => "Archive (extracted nearby)",
            Self::Incomplete => "Incomplete download",
            Self::DuplicateDownload => "Duplicate download",
            Self::OldDownload => "Old download",
            Self::Screenshot => "Capture filename match",
        }
    }

    pub fn icon(&self) -> &'static str {
        match self {
            Self::Installer => "📦",
            Self::ArchiveRemnant => "🗜️",
            Self::Incomplete => "⚠️",
            Self::DuplicateDownload => "📋",
            Self::OldDownload => "🕰️",
            Self::Screenshot => "📷",
        }
    }
}

impl fmt::Display for DownloadCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// A single download item flagged for cleanup
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadItem {
    pub path: PathBuf,
    pub size: u64,
    pub category: DownloadCategory,
    pub last_modified: Option<SystemTime>,
    pub age_days: u64,
    /// Human-readable reason for flagging
    pub reason: String,
}

/// Aggregated result from a Downloads scan
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadsScanResult {
    pub items: Vec<DownloadItem>,
    pub total_size: u64,
    pub installers_size: u64,
    pub archives_size: u64,
    pub incomplete_size: u64,
    pub duplicates_size: u64,
    pub old_size: u64,
    pub items_by_category: HashMap<String, usize>,
}

/// Scanner dedicated to ~/Downloads cleanup
pub struct DownloadsScanner {
    /// Minimum age in days for "old" classification (default: 90)
    pub old_threshold_days: u64,
    screenshots_only: bool,
}

const DEFAULT_SELECTED_MAX_ENTRIES: usize = 10_000;
const DEFAULT_SELECTED_MAX_RESULTS: usize = 1_000;
const SELECTED_PROGRESS_INTERVAL: u64 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectedDownloadsProgressPhase {
    Enumerating,
    Classifying,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectedDownloadsProgress {
    pub(crate) phase: SelectedDownloadsProgressPhase,
    pub(crate) reviewed_entries: u64,
    pub(crate) classified_entries: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectedDownloadsBudget {
    max_entries: usize,
    max_results: usize,
}

impl SelectedDownloadsBudget {
    pub(crate) fn new(max_entries: usize, max_results: usize) -> Self {
        Self {
            max_entries,
            max_results,
        }
    }

    pub(crate) fn max_entries(self) -> u64 {
        self.max_entries as u64
    }
}

impl Default for SelectedDownloadsBudget {
    fn default() -> Self {
        Self::new(DEFAULT_SELECTED_MAX_ENTRIES, DEFAULT_SELECTED_MAX_RESULTS)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SelectedDownloadCandidate {
    pub(crate) item: DownloadItem,
    pub(crate) identity: crate::cleaner::FileIdentity,
}

#[derive(Debug, Clone)]
pub(crate) struct SelectedDownloadsOutcome {
    pub(crate) candidates: Vec<SelectedDownloadCandidate>,
    pub(crate) entries_scanned: u64,
    pub(crate) skipped_count: u64,
    pub(crate) cancelled: bool,
    pub(crate) input_unavailable: bool,
    pub(crate) identity_changed: bool,
    pub(crate) entry_budget_exceeded: bool,
    pub(crate) result_limit_exceeded: bool,
}

struct SelectedRootEntry {
    path: PathBuf,
    metadata: std::fs::Metadata,
    identity: crate::cleaner::FileIdentity,
}

impl Default for DownloadsScanner {
    fn default() -> Self {
        Self {
            old_threshold_days: crate::DEFAULT_OLD_THRESHOLD_DAYS,
            screenshots_only: false,
        }
    }
}

// ─── File extension helpers ────────────────────────────────────────

const INSTALLER_EXTENSIONS: &[&str] = &["dmg", "pkg", "iso", "mpkg"];

const ARCHIVE_EXTENSIONS: &[&str] = &["zip", "tar", "gz", "bz2", "xz", "rar", "7z", "tgz", "tbz2"];

const INCOMPLETE_EXTENSIONS: &[&str] = &[
    "crdownload",  // Chrome
    "part",        // Firefox
    "download",    // Safari / generic
    "partial",     // misc
    "unconfirmed", // Chrome (old)
];

/// Pattern: "name (N).ext" — returns (base_name, ext) without the " (N)" suffix.
fn parse_duplicate_pattern(file_name: &str) -> Option<(String, String)> {
    // Match patterns like "document (1).pdf", "photo (23).jpg"
    // Also handles "document copy.pdf", "document copy 2.pdf"
    let path = Path::new(file_name);
    let stem = path.file_stem()?.to_str()?;
    let ext = path.extension().map_or("", |e| e.to_str().unwrap_or(""));

    // Check for " (N)" suffix
    if let Some(pos) = stem.rfind(" (") {
        if stem.ends_with(')') {
            let num_part = &stem[pos + 2..stem.len() - 1];
            if num_part.chars().all(|c| c.is_ascii_digit()) && !num_part.is_empty() {
                let base = stem[..pos].to_string();
                return Some((base, ext.to_string()));
            }
        }
    }

    // Check for "-N" suffix (e.g. "file-1.pdf", "file-23.pdf")
    if let Some(pos) = stem.rfind('-') {
        let suffix = &stem[pos + 1..];
        if suffix.chars().all(|c| c.is_ascii_digit()) && !suffix.is_empty() {
            // Only match if the original "base.ext" exists (checked elsewhere)
            let base = stem[..pos].to_string();
            return Some((base, ext.to_string()));
        }
    }

    None
}

/// Check if a file has a compound archive extension like .tar.gz
fn has_archive_extension(path: &Path) -> bool {
    let name = match path.file_name().and_then(|n| n.to_str()) {
        Some(n) => n.to_lowercase(),
        None => return false,
    };

    // Check compound extensions first
    for compound in &[".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if name.ends_with(compound) {
            return true;
        }
    }

    // Check simple extensions
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let ext_lower = ext.to_lowercase();
        return ARCHIVE_EXTENSIONS.contains(&ext_lower.as_str());
    }

    false
}

fn has_installer_extension(path: &Path) -> bool {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let ext_lower = ext.to_lowercase();
        return INSTALLER_EXTENSIONS.contains(&ext_lower.as_str());
    }
    false
}

fn has_incomplete_extension(path: &Path) -> bool {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let ext_lower = ext.to_lowercase();
        return INCOMPLETE_EXTENSIONS.contains(&ext_lower.as_str());
    }
    false
}

/// Safari keeps an unfinished download as a `.download` folder holding its own `Info.plist`
/// (Purge `LargeFileScanPolicy.isSafariDownloadBundle`). Other folders with that name are the user's.
pub(crate) fn is_safari_download_bundle(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("download"))
        && std::fs::symlink_metadata(path.join("Info.plist")).is_ok_and(|plist| plist.is_file())
}

/// A browser still downloading touches the folder far more often than this
/// (Purge `CacheDiscoveryPaths.unfinishedDownloadMinimumAge`).
const UNFINISHED_DOWNLOAD_MIN_AGE_DAYS: u64 = 7;

/// Bytes of the files inside and the newest change anywhere in the folder, links not followed.
/// The folder's own date stays put while a file inside it grows.
fn bundle_size_and_newest_change(bundle: &Path) -> Option<(u64, SystemTime)> {
    // shortcut: a Safari download holds a handful of files; a folder past this is not listed.
    const MAX_BUNDLE_ENTRIES: usize = 10_000;
    let mut size = 0_u64;
    let mut newest = SystemTime::UNIX_EPOCH;
    for (index, entry) in walkdir::WalkDir::new(bundle)
        .follow_links(false)
        .into_iter()
        .enumerate()
    {
        if index >= MAX_BUNDLE_ENTRIES {
            return None;
        }
        let metadata = entry.ok()?.metadata().ok()?;
        if metadata.is_file() {
            size = size.checked_add(metadata.len())?;
        }
        newest = newest.max(metadata.modified().ok()?);
    }
    Some((size, newest))
}

fn file_age_days(metadata: &std::fs::Metadata) -> u64 {
    let now = SystemTime::now();
    // Use the MORE RECENT of accessed/modified time (i.e. max).
    // Intent: "last touched" timestamp — if either atime or mtime is recent,
    // the file was recently used and should NOT be flagged as stale.
    // A file is "old" only when BOTH atime and mtime are old.
    let relevant_time = metadata
        .accessed()
        .ok()
        .and_then(|a| metadata.modified().ok().map(|m| if a > m { a } else { m }))
        .or_else(|| metadata.modified().ok());

    match relevant_time {
        Some(t) => now
            .duration_since(t)
            .map(|d| d.as_secs() / crate::SECS_PER_DAY)
            .unwrap_or(0),
        None => 0,
    }
}

/// Compound archive suffixes that require stripping both extensions.
/// e.g. "data.tar.gz" → "data", not "data.tar".
const COMPOUND_ARCHIVE_SUFFIXES: &[&str] = &[".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"];

/// Resolve the archive's logical "base name" (lowercase) used to locate
/// extracted content. Handles compound extensions like `.tar.gz`.
fn archive_base_name(archive_path: &Path) -> Option<String> {
    let full_name = archive_path.file_name().and_then(|n| n.to_str())?;
    let lower = full_name.to_lowercase();

    for suffix in COMPOUND_ARCHIVE_SUFFIXES {
        if let Some(base) = lower.strip_suffix(suffix) {
            return Some(base.to_string());
        }
    }

    archive_path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_lowercase)
}

/// Check if an extracted folder/file exists for a given archive.
/// e.g. "Photos.zip" → "Photos/" or "Photos" file exists nearby.
fn has_extracted_content(archive_path: &Path, siblings: &[PathBuf]) -> bool {
    let Some(base) = archive_base_name(archive_path) else {
        return false;
    };

    siblings.iter().any(|sibling| {
        if sibling == archive_path {
            return false;
        }
        sibling
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_lowercase)
            .is_some_and(|name| name == base)
    })
}

#[cfg(unix)]
fn open_selected_root_no_follow(root: &Path) -> std::io::Result<File> {
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root)
}

#[cfg(not(unix))]
fn open_selected_root_no_follow(root: &Path) -> std::io::Result<File> {
    let metadata = std::fs::symlink_metadata(root)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "selected root is not a directory",
        ));
    }
    File::open(root)
}

#[cfg(unix)]
fn open_selected_child_no_follow(root: &File, name: &std::ffi::OsStr) -> std::io::Result<File> {
    let name = CString::new(name.as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "selected child name contains a null byte",
        )
    })?;
    let descriptor = unsafe {
        libc::openat(
            root.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(descriptor) })
}

#[cfg(not(unix))]
fn open_selected_child_no_follow(root: &File, name: &std::ffi::OsStr) -> std::io::Result<File> {
    let _ = (root, name);
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "descriptor-relative selected-root scans require Unix",
    ))
}

// ─── Scanner Implementation ───────────────────────────────────────

impl DownloadsScanner {
    /// Reuse bounded, descriptor-relative review without Downloads heuristics.
    pub(crate) fn screenshots_only() -> Self {
        Self {
            screenshots_only: true,
            ..Self::default()
        }
    }
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the age threshold for "old" downloads (default: 90 days)
    pub fn with_old_threshold(mut self, days: u64) -> Self {
        self.old_threshold_days = days;
        self
    }

    /// Scan only top-level objects under an already verified selected root.
    /// Child objects are opened relative to the held root descriptor with
    /// `O_NOFOLLOW`; raw paths remain crate-internal review facts.
    #[cfg(test)]
    pub(crate) fn scan_selected_root_controlled<C>(
        &self,
        selected_root: &Path,
        expected_root_identity: &crate::cleaner::FileIdentity,
        budget: SelectedDownloadsBudget,
        is_cancelled: C,
    ) -> Result<SelectedDownloadsOutcome>
    where
        C: FnMut() -> bool,
    {
        self.scan_selected_root_controlled_with_observer(
            selected_root,
            expected_root_identity,
            budget,
            is_cancelled,
            |_| {},
        )
    }

    pub(crate) fn scan_selected_root_controlled_with_observer<C, P>(
        &self,
        selected_root: &Path,
        expected_root_identity: &crate::cleaner::FileIdentity,
        budget: SelectedDownloadsBudget,
        is_cancelled: C,
        on_progress: P,
    ) -> Result<SelectedDownloadsOutcome>
    where
        C: FnMut() -> bool,
        P: FnMut(SelectedDownloadsProgress),
    {
        self.scan_selected_root_controlled_with_inspector(
            selected_root,
            expected_root_identity,
            budget,
            is_cancelled,
            on_progress,
            |_| {},
        )
    }

    #[cfg(test)]
    pub(crate) fn scan_selected_root_controlled_with_open_inspector<C, P, I>(
        &self,
        selected_root: &Path,
        expected_root_identity: &crate::cleaner::FileIdentity,
        budget: SelectedDownloadsBudget,
        is_cancelled: C,
        on_progress: P,
        on_opened_identity: I,
    ) -> Result<SelectedDownloadsOutcome>
    where
        C: FnMut() -> bool,
        P: FnMut(SelectedDownloadsProgress),
        I: FnMut(&crate::cleaner::FileIdentity),
    {
        self.scan_selected_root_controlled_with_inspector(
            selected_root,
            expected_root_identity,
            budget,
            is_cancelled,
            on_progress,
            on_opened_identity,
        )
    }

    fn scan_selected_root_controlled_with_inspector<C, P, I>(
        &self,
        selected_root: &Path,
        expected_root_identity: &crate::cleaner::FileIdentity,
        budget: SelectedDownloadsBudget,
        mut is_cancelled: C,
        mut on_progress: P,
        mut on_opened_identity: I,
    ) -> Result<SelectedDownloadsOutcome>
    where
        C: FnMut() -> bool,
        P: FnMut(SelectedDownloadsProgress),
        I: FnMut(&crate::cleaner::FileIdentity),
    {
        let mut outcome = SelectedDownloadsOutcome {
            candidates: Vec::new(),
            entries_scanned: 0,
            skipped_count: 0,
            cancelled: false,
            input_unavailable: false,
            identity_changed: false,
            entry_budget_exceeded: false,
            result_limit_exceeded: false,
        };
        on_progress(SelectedDownloadsProgress {
            phase: SelectedDownloadsProgressPhase::Enumerating,
            reviewed_entries: 0,
            classified_entries: 0,
        });
        if is_cancelled() {
            outcome.cancelled = true;
            return Ok(outcome);
        }

        let root_handle = open_selected_root_no_follow(selected_root)?;
        let root_metadata = root_handle.metadata()?;
        let opened_root_identity = crate::cleaner::FileIdentity::from_metadata(&root_metadata);
        if !expected_root_identity.matches_scope_root(&opened_root_identity) {
            outcome.identity_changed = true;
            return Ok(outcome);
        }

        let directory = match std::fs::read_dir(selected_root) {
            Ok(directory) => directory,
            Err(_) => {
                outcome.input_unavailable = true;
                return Ok(outcome);
            }
        };
        let mut entries = Vec::with_capacity(budget.max_entries.min(256));
        for entry in directory {
            if is_cancelled() {
                outcome.cancelled = true;
                break;
            }
            if outcome.entries_scanned as usize >= budget.max_entries {
                outcome.entry_budget_exceeded = true;
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    outcome.skipped_count += 1;
                    outcome.input_unavailable = true;
                    continue;
                }
            };
            outcome.entries_scanned += 1;
            if outcome
                .entries_scanned
                .is_multiple_of(SELECTED_PROGRESS_INTERVAL)
            {
                on_progress(SelectedDownloadsProgress {
                    phase: SelectedDownloadsProgressPhase::Enumerating,
                    reviewed_entries: outcome.entries_scanned,
                    classified_entries: 0,
                });
            }
            let name = entry.file_name();
            // Hidden files belong to the system (.localized names the folder, .DS_Store holds
            // its view): never a download to review.
            if name.as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let child = match open_selected_child_no_follow(&root_handle, &name) {
                Ok(child) => child,
                Err(error) => {
                    outcome.skipped_count += 1;
                    if error.kind() == std::io::ErrorKind::PermissionDenied {
                        outcome.input_unavailable = true;
                    }
                    continue;
                }
            };
            let metadata = match child.metadata() {
                Ok(metadata) => metadata,
                Err(_) => {
                    outcome.skipped_count += 1;
                    outcome.input_unavailable = true;
                    continue;
                }
            };
            if !metadata.is_file() && !metadata.is_dir() {
                outcome.skipped_count += 1;
                continue;
            }
            let path = selected_root.join(&name);
            let path_metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(_) => {
                    outcome.skipped_count += 1;
                    outcome.identity_changed = true;
                    continue;
                }
            };
            let identity = crate::cleaner::FileIdentity::from_metadata(&metadata);
            on_opened_identity(&identity);
            if identity != crate::cleaner::FileIdentity::from_metadata(&path_metadata) {
                outcome.skipped_count += 1;
                outcome.identity_changed = true;
                continue;
            }
            entries.push(SelectedRootEntry {
                path,
                metadata,
                identity,
            });
        }

        on_progress(SelectedDownloadsProgress {
            phase: SelectedDownloadsProgressPhase::Classifying,
            reviewed_entries: outcome.entries_scanned,
            classified_entries: 0,
        });

        let current_root = std::fs::symlink_metadata(selected_root)
            .ok()
            .map(|metadata| crate::cleaner::FileIdentity::from_metadata(&metadata));
        let held_root = root_handle
            .metadata()
            .ok()
            .map(|metadata| crate::cleaner::FileIdentity::from_metadata(&metadata));
        if current_root
            .as_ref()
            .is_none_or(|identity| !expected_root_identity.matches_scope_root(identity))
            || held_root
                .as_ref()
                .is_none_or(|identity| !expected_root_identity.matches_scope_root(identity))
        {
            outcome.identity_changed = true;
            outcome.candidates.clear();
            return Ok(outcome);
        }

        let sibling_paths = entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        let sibling_names = entries
            .iter()
            .filter_map(|entry| {
                entry
                    .path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_lowercase)
            })
            .collect::<std::collections::HashSet<_>>();

        let (folders, files): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .partition(|entry| entry.metadata.is_dir());
        let mut classified_entries = 0_u64;
        for entry in files.into_iter().filter(|entry| entry.metadata.is_file()) {
            if is_cancelled() {
                outcome.cancelled = true;
                break;
            }
            classified_entries += 1;
            if classified_entries.is_multiple_of(SELECTED_PROGRESS_INTERVAL) {
                on_progress(SelectedDownloadsProgress {
                    phase: SelectedDownloadsProgressPhase::Classifying,
                    reviewed_entries: outcome.entries_scanned,
                    classified_entries,
                });
            }
            let category = self.selected_category(&entry, &sibling_paths, &sibling_names);
            let Some(category) = category else {
                continue;
            };
            outcome.candidates.push(SelectedDownloadCandidate {
                item: DownloadItem {
                    path: entry.path,
                    size: entry.metadata.len(),
                    category,
                    last_modified: entry.metadata.modified().ok(),
                    age_days: file_age_days(&entry.metadata),
                    reason: category.display_name().to_owned(),
                },
                identity: entry.identity,
            });
        }
        // Any other folder is the user's and is never listed whole.
        let bundles = folders
            .into_iter()
            .filter(|entry| !self.screenshots_only && is_safari_download_bundle(&entry.path));
        for entry in bundles {
            if outcome.cancelled || is_cancelled() {
                outcome.cancelled = true;
                break;
            }
            let Some((size, newest)) = bundle_size_and_newest_change(&entry.path) else {
                outcome.skipped_count += 1;
                continue;
            };
            let age_days = SystemTime::now()
                .duration_since(newest)
                .map(|age| age.as_secs() / crate::SECS_PER_DAY)
                .unwrap_or(0);
            // Changed this week: Safari may still be writing it.
            if age_days < UNFINISHED_DOWNLOAD_MIN_AGE_DAYS {
                continue;
            }
            outcome.candidates.push(SelectedDownloadCandidate {
                item: DownloadItem {
                    path: entry.path,
                    size,
                    category: DownloadCategory::Incomplete,
                    last_modified: Some(newest),
                    age_days,
                    reason: DownloadCategory::Incomplete.display_name().to_owned(),
                },
                identity: entry.identity,
            });
        }

        outcome
            .candidates
            .sort_by_key(|candidate| std::cmp::Reverse(candidate.item.size));
        if outcome.candidates.len() > budget.max_results {
            outcome.result_limit_exceeded = true;
            outcome.candidates.truncate(budget.max_results);
        }
        Ok(outcome)
    }

    fn selected_category(
        &self,
        entry: &SelectedRootEntry,
        sibling_paths: &[PathBuf],
        sibling_names: &std::collections::HashSet<String>,
    ) -> Option<DownloadCategory> {
        if self.screenshots_only {
            return entry
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(super::screenshots::is_screenshot)
                .then_some(DownloadCategory::Screenshot);
        }
        if has_incomplete_extension(&entry.path) {
            return Some(DownloadCategory::Incomplete);
        }
        if has_installer_extension(&entry.path) {
            return Some(DownloadCategory::Installer);
        }
        if has_archive_extension(&entry.path) && has_extracted_content(&entry.path, sibling_paths) {
            return Some(DownloadCategory::ArchiveRemnant);
        }
        if let Some((base, extension)) = entry
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(parse_duplicate_pattern)
        {
            let original = if extension.is_empty() {
                base.to_lowercase()
            } else {
                format!("{base}.{extension}").to_lowercase()
            };
            if sibling_names.contains(&original) {
                return Some(DownloadCategory::DuplicateDownload);
            }
        }
        (file_age_days(&entry.metadata) >= self.old_threshold_days)
            .then_some(DownloadCategory::OldDownload)
    }

    /// Scan the ~/Downloads folder for cleanup candidates
    pub fn scan(&self) -> Result<DownloadsScanResult> {
        let downloads_dir = crate::home_dir()
            .map(|h| h.join("Downloads"))
            .ok_or_else(|| anyhow::anyhow!("Cannot determine home directory"))?;

        self.scan_path(&downloads_dir)
    }

    /// Scan a specific directory (useful for testing)
    pub fn scan_path(&self, downloads_dir: &Path) -> Result<DownloadsScanResult> {
        if !downloads_dir.exists() {
            info!("Downloads directory does not exist: {:?}", downloads_dir);
            return Ok(DownloadsScanResult::empty());
        }

        info!("Scanning Downloads directory: {:?}", downloads_dir);

        // First pass: collect all top-level entries
        let top_level_entries = self.collect_top_level_entries(downloads_dir);

        let mut items: Vec<DownloadItem> = Vec::new();
        let mut seen_paths = std::collections::HashSet::new();

        // 1. Incomplete downloads (highest priority)
        let incomplete = self.find_incomplete_downloads(&top_level_entries);
        for item in incomplete {
            seen_paths.insert(item.path.clone());
            items.push(item);
        }

        // 2. Installers
        let installers = self.find_installers(&top_level_entries);
        for item in installers {
            if seen_paths.insert(item.path.clone()) {
                items.push(item);
            }
        }

        // 3. Archive remnants (archives with extracted content nearby)
        let archives = self.find_archive_remnants(&top_level_entries, downloads_dir);
        for item in archives {
            if seen_paths.insert(item.path.clone()) {
                items.push(item);
            }
        }

        // 4. Duplicate downloads
        let duplicates = self.find_duplicate_downloads(&top_level_entries, downloads_dir);
        for item in duplicates {
            if seen_paths.insert(item.path.clone()) {
                items.push(item);
            }
        }

        // 5. Old downloads (only files not already categorized)
        let old = self.find_old_downloads(&top_level_entries);
        for item in old {
            if seen_paths.insert(item.path.clone()) {
                items.push(item);
            }
        }

        // Sort: largest first, cap at 1000 items to bound memory
        items.sort_by_key(|b| std::cmp::Reverse(b.size));
        items.truncate(1000);

        // Build aggregated result
        let total_size = items.iter().map(|i| i.size).sum();
        let installers_size = items
            .iter()
            .filter(|i| i.category == DownloadCategory::Installer)
            .map(|i| i.size)
            .sum();
        let archives_size = items
            .iter()
            .filter(|i| i.category == DownloadCategory::ArchiveRemnant)
            .map(|i| i.size)
            .sum();
        let incomplete_size = items
            .iter()
            .filter(|i| i.category == DownloadCategory::Incomplete)
            .map(|i| i.size)
            .sum();
        let duplicates_size = items
            .iter()
            .filter(|i| i.category == DownloadCategory::DuplicateDownload)
            .map(|i| i.size)
            .sum();
        let old_size = items
            .iter()
            .filter(|i| i.category == DownloadCategory::OldDownload)
            .map(|i| i.size)
            .sum();

        let mut items_by_category = HashMap::new();
        for item in &items {
            *items_by_category
                .entry(item.category.display_name().to_string())
                .or_insert(0) += 1;
        }

        info!(
            "Downloads scan complete: {} items, {} total",
            items.len(),
            bytesize::ByteSize(total_size),
        );

        Ok(DownloadsScanResult {
            items,
            total_size,
            installers_size,
            archives_size,
            incomplete_size,
            duplicates_size,
            old_size,
            items_by_category,
        })
    }

    /// Collect top-level file entries in the Downloads folder (non-recursive)
    fn collect_top_level_entries(&self, dir: &Path) -> Vec<PathBuf> {
        WalkDir::new(dir)
            .follow_links(false)
            .min_depth(1)
            .max_depth(1)
            .into_iter()
            .filter_map(|e| e.ok().map(|entry| entry.into_path()))
            .collect()
    }

    /// Find incomplete/partial download files
    fn find_incomplete_downloads(&self, entries: &[PathBuf]) -> Vec<DownloadItem> {
        entries
            .iter()
            .filter(|p| p.is_file() && has_incomplete_extension(p))
            .filter_map(|p| {
                let meta = match std::fs::metadata(p) {
                    Ok(m) => m,
                    Err(e) => {
                        // Graceful skip (per the scanner rule), but log it so an
                        // unreadable file isn't silently dropped without a trace.
                        debug!(path = %p.display(), error = %e, "skipping download candidate: metadata unreadable");
                        return None;
                    }
                };
                let age = file_age_days(&meta);
                Some(DownloadItem {
                    path: p.clone(),
                    size: meta.len(),
                    category: DownloadCategory::Incomplete,
                    last_modified: meta.modified().ok(),
                    age_days: age,
                    reason: format!(
                        "Incomplete download: {}",
                        p.extension().and_then(|e| e.to_str()).unwrap_or("unknown")
                    ),
                })
            })
            .collect()
    }

    /// Find installer files (.dmg, .pkg, .iso)
    fn find_installers(&self, entries: &[PathBuf]) -> Vec<DownloadItem> {
        entries
            .iter()
            .filter(|p| p.is_file() && has_installer_extension(p))
            .filter_map(|p| {
                let meta = match std::fs::metadata(p) {
                    Ok(m) => m,
                    Err(e) => {
                        // Graceful skip (per the scanner rule), but log it so an
                        // unreadable file isn't silently dropped without a trace.
                        debug!(path = %p.display(), error = %e, "skipping download candidate: metadata unreadable");
                        return None;
                    }
                };
                let age = file_age_days(&meta);
                let ext = p
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_uppercase();
                Some(DownloadItem {
                    path: p.clone(),
                    size: meta.len(),
                    category: DownloadCategory::Installer,
                    last_modified: meta.modified().ok(),
                    age_days: age,
                    reason: format!("{ext} installer — likely already installed"),
                })
            })
            .collect()
    }

    /// Find archives that have extracted content nearby
    fn find_archive_remnants(
        &self,
        entries: &[PathBuf],
        _downloads_dir: &Path,
    ) -> Vec<DownloadItem> {
        // Collect sibling names for matching
        let siblings: Vec<PathBuf> = entries.to_vec();

        entries
            .iter()
            .filter(|p| p.is_file() && has_archive_extension(p))
            .filter(|p| has_extracted_content(p, &siblings))
            .filter_map(|p| {
                let meta = match std::fs::metadata(p) {
                    Ok(m) => m,
                    Err(e) => {
                        // Graceful skip (per the scanner rule), but log it so an
                        // unreadable file isn't silently dropped without a trace.
                        debug!(path = %p.display(), error = %e, "skipping download candidate: metadata unreadable");
                        return None;
                    }
                };
                let age = file_age_days(&meta);
                Some(DownloadItem {
                    path: p.clone(),
                    size: meta.len(),
                    category: DownloadCategory::ArchiveRemnant,
                    last_modified: meta.modified().ok(),
                    age_days: age,
                    reason: "Archive with extracted content nearby".to_string(),
                })
            })
            .collect()
    }

    /// Find duplicate downloads — files matching the "name (N).ext" pattern
    /// where the original "name.ext" also exists in the same directory.
    fn find_duplicate_downloads(
        &self,
        entries: &[PathBuf],
        downloads_dir: &Path,
    ) -> Vec<DownloadItem> {
        entries
            .iter()
            .filter(|p| p.is_file())
            .filter_map(|p| {
                let file_name = p.file_name()?.to_str()?;
                let (base, ext) = parse_duplicate_pattern(file_name)?;

                // Check if the original file exists
                let original = if ext.is_empty() {
                    downloads_dir.join(&base)
                } else {
                    downloads_dir.join(format!("{base}.{ext}"))
                };

                if !original.exists() || original == *p {
                    return None;
                }

                let meta = std::fs::metadata(p).ok()?;
                let age = file_age_days(&meta);
                Some(DownloadItem {
                    path: p.clone(),
                    size: meta.len(),
                    category: DownloadCategory::DuplicateDownload,
                    last_modified: meta.modified().ok(),
                    age_days: age,
                    reason: format!(
                        "Duplicate of \"{}\"",
                        original.file_name().unwrap_or_default().to_string_lossy()
                    ),
                })
            })
            .collect()
    }

    /// Find old downloads (files untouched for > old_threshold_days)
    fn find_old_downloads(&self, entries: &[PathBuf]) -> Vec<DownloadItem> {
        entries
            .iter()
            .filter(|p| p.is_file())
            .filter_map(|p| {
                let meta = match std::fs::metadata(p) {
                    Ok(m) => m,
                    Err(e) => {
                        // Graceful skip (per the scanner rule), but log it so an
                        // unreadable file isn't silently dropped without a trace.
                        debug!(path = %p.display(), error = %e, "skipping download candidate: metadata unreadable");
                        return None;
                    }
                };
                let age = file_age_days(&meta);
                if age >= self.old_threshold_days {
                    Some(DownloadItem {
                        path: p.clone(),
                        size: meta.len(),
                        category: DownloadCategory::OldDownload,
                        last_modified: meta.modified().ok(),
                        age_days: age,
                        reason: format!("Not accessed for {age} days"),
                    })
                } else {
                    None
                }
            })
            .collect()
    }
}

impl DownloadsScanResult {
    pub fn empty() -> Self {
        Self {
            items: Vec::new(),
            total_size: 0,
            installers_size: 0,
            archives_size: 0,
            incomplete_size: 0,
            duplicates_size: 0,
            old_size: 0,
            items_by_category: HashMap::new(),
        }
    }
}

// ─── Unit Tests ────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn create_test_file(dir: &Path, name: &str, size: usize) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, vec![0u8; size]).unwrap();
        path
    }

    // ─── DownloadCategory ──────────────────────────────────

    #[test]
    fn test_category_display_name() {
        assert_eq!(DownloadCategory::Installer.display_name(), "Installer");
        assert_eq!(
            DownloadCategory::ArchiveRemnant.display_name(),
            "Archive (extracted nearby)"
        );
        assert_eq!(
            DownloadCategory::Incomplete.display_name(),
            "Incomplete download"
        );
        assert_eq!(
            DownloadCategory::DuplicateDownload.display_name(),
            "Duplicate download"
        );
        assert_eq!(DownloadCategory::OldDownload.display_name(), "Old download");
    }

    #[test]
    fn test_category_icon() {
        assert_eq!(DownloadCategory::Installer.icon(), "📦");
        assert_eq!(DownloadCategory::Incomplete.icon(), "⚠️");
    }

    // ─── parse_duplicate_pattern ───────────────────────────

    #[test]
    fn test_parse_duplicate_parens() {
        let (base, ext) = parse_duplicate_pattern("report (1).pdf").unwrap();
        assert_eq!(base, "report");
        assert_eq!(ext, "pdf");
    }

    #[test]
    fn test_parse_duplicate_high_number() {
        let (base, ext) = parse_duplicate_pattern("photo (23).jpg").unwrap();
        assert_eq!(base, "photo");
        assert_eq!(ext, "jpg");
    }

    #[test]
    fn test_parse_duplicate_dash() {
        let (base, ext) = parse_duplicate_pattern("file-2.txt").unwrap();
        assert_eq!(base, "file");
        assert_eq!(ext, "txt");
    }

    #[test]
    fn test_parse_duplicate_no_match() {
        assert!(parse_duplicate_pattern("normal_file.pdf").is_none());
        assert!(parse_duplicate_pattern("archive.tar.gz").is_none());
    }

    #[test]
    fn test_parse_duplicate_no_ext() {
        let (base, ext) = parse_duplicate_pattern("README (1)").unwrap();
        assert_eq!(base, "README");
        assert_eq!(ext, "");
    }

    // ─── Extension helpers ─────────────────────────────────

    #[test]
    fn test_has_installer_extension() {
        assert!(has_installer_extension(Path::new("app.dmg")));
        assert!(has_installer_extension(Path::new("setup.pkg")));
        assert!(has_installer_extension(Path::new("UBUNTU.ISO")));
        assert!(!has_installer_extension(Path::new("doc.pdf")));
    }

    #[test]
    fn test_has_archive_extension() {
        assert!(has_archive_extension(Path::new("data.zip")));
        assert!(has_archive_extension(Path::new("backup.tar.gz")));
        assert!(has_archive_extension(Path::new("code.7z")));
        assert!(!has_archive_extension(Path::new("photo.jpg")));
    }

    #[test]
    fn test_has_incomplete_extension() {
        assert!(has_incomplete_extension(Path::new("file.crdownload")));
        assert!(has_incomplete_extension(Path::new("video.part")));
        assert!(has_incomplete_extension(Path::new("doc.download")));
        assert!(!has_incomplete_extension(Path::new("report.pdf")));
    }

    // ─── has_extracted_content ──────────────────────────────

    #[test]
    fn test_extracted_content_folder_exists() {
        let archive = PathBuf::from("/dl/Photos.zip");
        let siblings = vec![PathBuf::from("/dl/Photos.zip"), PathBuf::from("/dl/Photos")];
        assert!(has_extracted_content(&archive, &siblings));
    }

    #[test]
    fn test_extracted_content_no_match() {
        let archive = PathBuf::from("/dl/Photos.zip");
        let siblings = vec![PathBuf::from("/dl/Photos.zip"), PathBuf::from("/dl/Other")];
        assert!(!has_extracted_content(&archive, &siblings));
    }

    #[test]
    fn test_extracted_content_tar_gz() {
        let archive = PathBuf::from("/dl/data.tar.gz");
        let siblings = vec![PathBuf::from("/dl/data.tar.gz"), PathBuf::from("/dl/data")];
        assert!(has_extracted_content(&archive, &siblings));
    }

    // ─── Scanner integration tests ─────────────────────────

    #[test]
    fn test_scan_empty_dir() {
        let tmp = TempDir::new().unwrap();
        let scanner = DownloadsScanner::new();
        let result = scanner.scan_path(tmp.path()).unwrap();
        assert!(result.items.is_empty());
        assert_eq!(result.total_size, 0);
    }

    #[test]
    fn test_scan_nonexistent_dir() {
        let scanner = DownloadsScanner::new();
        let result = scanner
            .scan_path(Path::new("/nonexistent_dir_xyz"))
            .unwrap();
        assert!(result.items.is_empty());
    }

    #[test]
    fn test_scan_finds_installers() {
        let tmp = TempDir::new().unwrap();
        create_test_file(tmp.path(), "App.dmg", 1024);
        create_test_file(tmp.path(), "Setup.pkg", 2048);
        create_test_file(tmp.path(), "readme.txt", 64);

        let scanner = DownloadsScanner::new();
        let result = scanner.scan_path(tmp.path()).unwrap();

        let installers: Vec<_> = result
            .items
            .iter()
            .filter(|i| i.category == DownloadCategory::Installer)
            .collect();
        assert_eq!(installers.len(), 2);
        assert_eq!(result.installers_size, 1024 + 2048);
    }

    #[test]
    fn test_scan_finds_incomplete() {
        let tmp = TempDir::new().unwrap();
        create_test_file(tmp.path(), "video.crdownload", 500);
        create_test_file(tmp.path(), "doc.part", 300);

        let scanner = DownloadsScanner::new();
        let result = scanner.scan_path(tmp.path()).unwrap();

        let incomplete: Vec<_> = result
            .items
            .iter()
            .filter(|i| i.category == DownloadCategory::Incomplete)
            .collect();
        assert_eq!(incomplete.len(), 2);
    }

    #[test]
    fn test_scan_finds_archive_with_extracted() {
        let tmp = TempDir::new().unwrap();
        create_test_file(tmp.path(), "project.zip", 4096);
        fs::create_dir(tmp.path().join("project")).unwrap();

        let scanner = DownloadsScanner::new();
        let result = scanner.scan_path(tmp.path()).unwrap();

        let archives: Vec<_> = result
            .items
            .iter()
            .filter(|i| i.category == DownloadCategory::ArchiveRemnant)
            .collect();
        assert_eq!(archives.len(), 1);
        assert_eq!(archives[0].size, 4096);
    }

    #[test]
    fn test_scan_does_not_flag_archive_without_extracted() {
        let tmp = TempDir::new().unwrap();
        create_test_file(tmp.path(), "archive.zip", 4096);
        // No extracted "archive" folder

        let scanner = DownloadsScanner::new();
        let result = scanner.scan_path(tmp.path()).unwrap();

        let archives: Vec<_> = result
            .items
            .iter()
            .filter(|i| i.category == DownloadCategory::ArchiveRemnant)
            .collect();
        assert_eq!(archives.len(), 0);
    }

    #[test]
    fn test_scan_finds_duplicate_downloads() {
        let tmp = TempDir::new().unwrap();
        create_test_file(tmp.path(), "report.pdf", 1000);
        create_test_file(tmp.path(), "report (1).pdf", 1000);
        create_test_file(tmp.path(), "report (2).pdf", 1000);

        let scanner = DownloadsScanner::new();
        let result = scanner.scan_path(tmp.path()).unwrap();

        let dupes: Vec<_> = result
            .items
            .iter()
            .filter(|i| i.category == DownloadCategory::DuplicateDownload)
            .collect();
        assert_eq!(dupes.len(), 2); // (1) and (2) are duplicates
    }

    #[test]
    fn test_scan_no_false_duplicate() {
        let tmp = TempDir::new().unwrap();
        // Only "file (1).pdf" without the original "file.pdf" → not a duplicate
        create_test_file(tmp.path(), "file (1).pdf", 500);

        let scanner = DownloadsScanner::new();
        let result = scanner.scan_path(tmp.path()).unwrap();

        let dupes: Vec<_> = result
            .items
            .iter()
            .filter(|i| i.category == DownloadCategory::DuplicateDownload)
            .collect();
        assert_eq!(dupes.len(), 0);
    }

    #[test]
    fn test_scan_old_threshold() {
        let tmp = TempDir::new().unwrap();
        create_test_file(tmp.path(), "recent.txt", 100);

        // With threshold=0 everything is "old"
        let scanner = DownloadsScanner::new().with_old_threshold(0);
        let result = scanner.scan_path(tmp.path()).unwrap();
        let old: Vec<_> = result
            .items
            .iter()
            .filter(|i| i.category == DownloadCategory::OldDownload)
            .collect();
        assert_eq!(old.len(), 1);
    }

    #[test]
    fn test_scan_no_double_categorization() {
        let tmp = TempDir::new().unwrap();
        // An installer that's also "old" — should only appear once (as Installer)
        create_test_file(tmp.path(), "ancient.dmg", 2048);

        let scanner = DownloadsScanner::new().with_old_threshold(0);
        let result = scanner.scan_path(tmp.path()).unwrap();

        // Should only be categorized as Installer (higher priority), not also as OldDownload
        let count = result
            .items
            .iter()
            .filter(|i| i.path.file_name().unwrap().to_str().unwrap() == "ancient.dmg")
            .count();
        assert_eq!(count, 1);
        assert_eq!(result.items[0].category, DownloadCategory::Installer);
    }

    #[test]
    fn test_scan_result_sorted_by_size() {
        let tmp = TempDir::new().unwrap();
        create_test_file(tmp.path(), "small.dmg", 100);
        create_test_file(tmp.path(), "large.pkg", 5000);
        create_test_file(tmp.path(), "medium.iso", 2000);

        let scanner = DownloadsScanner::new();
        let result = scanner.scan_path(tmp.path()).unwrap();

        let sizes: Vec<u64> = result.items.iter().map(|i| i.size).collect();
        for window in sizes.windows(2) {
            assert!(
                window[0] >= window[1],
                "Items should be sorted largest first"
            );
        }
    }

    #[test]
    fn test_empty_result_helper() {
        let result = DownloadsScanResult::empty();
        assert!(result.items.is_empty());
        assert_eq!(result.total_size, 0);
        assert!(result.items_by_category.is_empty());
    }

    #[test]
    fn test_with_old_threshold() {
        let scanner = DownloadsScanner::new().with_old_threshold(180);
        assert_eq!(scanner.old_threshold_days, 180);
    }

    #[test]
    fn test_default_old_threshold() {
        let scanner = DownloadsScanner::default();
        assert_eq!(scanner.old_threshold_days, 90);
    }

    #[test]
    fn test_items_by_category_counts() {
        let tmp = TempDir::new().unwrap();
        create_test_file(tmp.path(), "app.dmg", 1024);
        create_test_file(tmp.path(), "setup.pkg", 2048);
        create_test_file(tmp.path(), "broken.crdownload", 512);

        let scanner = DownloadsScanner::new();
        let result = scanner.scan_path(tmp.path()).unwrap();

        assert_eq!(result.items_by_category.get("Installer"), Some(&2));
        assert_eq!(
            result.items_by_category.get("Incomplete download"),
            Some(&1)
        );
    }

    #[test]
    fn test_file_age_days_now() {
        let tmp = TempDir::new().unwrap();
        let path = create_test_file(tmp.path(), "new.txt", 10);
        let meta = fs::metadata(&path).unwrap();
        let age = file_age_days(&meta);
        // Just-created file should be < 1 day old
        assert!(age < 2, "Freshly created file should have age near 0");
    }

    #[test]
    fn test_scan_skips_directories() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("subdir")).unwrap();
        create_test_file(tmp.path(), "file.dmg", 100);

        let scanner = DownloadsScanner::new();
        let result = scanner.scan_path(tmp.path()).unwrap();

        // Directories should not be flagged
        assert!(result.items.iter().all(|i| i.path.is_file()));
    }

    #[test]
    fn test_parse_duplicate_pattern_spaces_in_name() {
        let (base, ext) = parse_duplicate_pattern("My Report (3).docx").unwrap();
        assert_eq!(base, "My Report");
        assert_eq!(ext, "docx");
    }

    #[test]
    fn test_download_category_display_trait() {
        assert_eq!(format!("{}", DownloadCategory::Installer), "Installer");
        assert_eq!(
            format!("{}", DownloadCategory::Incomplete),
            "Incomplete download"
        );
        assert_eq!(format!("{}", DownloadCategory::OldDownload), "Old download");
    }

    #[cfg(unix)]
    /// Hidden files are the system's, not downloads: `.localized` names the folder in Finder
    /// and `.DS_Store` holds its view settings. An old one was offered for the Trash.
    #[test]
    fn selected_root_scan_never_offers_hidden_files() {
        let selected = TempDir::new().unwrap();
        create_test_file(selected.path(), "Installer.dmg", 128);
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(400 * 86_400);
        for name in [".localized", ".DS_Store"] {
            let path = create_test_file(selected.path(), name, 16);
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(
                    std::fs::FileTimes::new()
                        .set_modified(old)
                        .set_accessed(old),
                )
                .unwrap();
        }
        let root_identity = crate::cleaner::FileIdentity::capture(selected.path()).unwrap();

        let outcome = DownloadsScanner::new()
            .scan_selected_root_controlled(
                selected.path(),
                &root_identity,
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap();

        let names: Vec<_> = outcome
            .candidates
            .iter()
            .map(|candidate| candidate.item.path.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("Installer.dmg")]);
    }

    #[test]
    fn selected_root_scan_never_follows_top_level_symlink_outside_authority() {
        use std::os::unix::fs::symlink;

        let selected = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        create_test_file(selected.path(), "inside.dmg", 128);
        create_test_file(selected.path(), "transfer.part", 64);
        let outside_file = create_test_file(outside.path(), "private.pkg", 4_096);
        symlink(&outside_file, selected.path().join("outside.pkg")).unwrap();
        let root_identity = crate::cleaner::FileIdentity::capture(selected.path()).unwrap();

        let outcome = DownloadsScanner::new()
            .scan_selected_root_controlled(
                selected.path(),
                &root_identity,
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap();

        assert_eq!(outcome.candidates.len(), 2);
        assert_eq!(outcome.skipped_count, 1);
        assert!(outcome
            .candidates
            .iter()
            .all(|candidate| candidate.item.path.starts_with(selected.path())));
        assert!(outcome
            .candidates
            .iter()
            .all(|candidate| candidate.item.size != 4_096));
    }

    #[test]
    fn selected_root_scan_stops_at_entry_budget_with_truthful_partial_result() {
        let selected = TempDir::new().unwrap();
        create_test_file(selected.path(), "one.dmg", 10);
        create_test_file(selected.path(), "two.pkg", 20);
        create_test_file(selected.path(), "three.part", 30);
        let root_identity = crate::cleaner::FileIdentity::capture(selected.path()).unwrap();

        let outcome = DownloadsScanner::new()
            .scan_selected_root_controlled(
                selected.path(),
                &root_identity,
                SelectedDownloadsBudget::new(1, 100),
                || false,
            )
            .unwrap();

        assert!(outcome.entry_budget_exceeded);
        assert_eq!(outcome.entries_scanned, 1);
        assert!(outcome.candidates.len() <= 1);
    }

    // ─── Safari `.download` bundles (Purge 7ef6695, MIT: LargeFileScanPolicy,
    //     CacheDiscoveryPaths.unfinishedDownloadURLs and their tests) ───

    fn safari_bundle(root: &Path, name: &str, days_ago: u64) -> PathBuf {
        let bundle = root.join(name);
        fs::create_dir(&bundle).unwrap();
        fs::write(bundle.join("Info.plist"), vec![0u8; 16]).unwrap();
        fs::write(bundle.join("movie.mov"), vec![0u8; 4_000]).unwrap();
        age(&bundle, days_ago);
        bundle
    }

    fn age(path: &Path, days_ago: u64) {
        let when = filetime::FileTime::from_system_time(
            SystemTime::now() - std::time::Duration::from_secs(days_ago * crate::SECS_PER_DAY),
        );
        for entry in walkdir::WalkDir::new(path) {
            filetime::set_file_mtime(entry.unwrap().path(), when).unwrap();
        }
    }

    fn selected_scan(root: &Path, scanner: DownloadsScanner) -> SelectedDownloadsOutcome {
        let identity = crate::cleaner::FileIdentity::capture(root).unwrap();
        scanner
            .scan_selected_root_controlled(
                root,
                &identity,
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap()
    }

    #[test]
    fn a_week_old_safari_download_is_one_whole_unfinished_row() {
        let selected = TempDir::new().unwrap();
        let bundle = safari_bundle(selected.path(), "Movie.mov.download", 10);

        let outcome = selected_scan(selected.path(), DownloadsScanner::new());

        assert_eq!(outcome.candidates.len(), 1);
        let row = &outcome.candidates[0];
        assert_eq!(row.item.path, bundle);
        assert_eq!(row.item.category, DownloadCategory::Incomplete);
        assert_eq!(row.item.size, 4_016, "everything inside goes with it");
        assert_eq!(
            row.identity,
            crate::cleaner::FileIdentity::capture(&bundle).unwrap()
        );
    }

    #[test]
    fn a_safari_download_changed_this_week_may_still_be_running() {
        let selected = TempDir::new().unwrap();
        safari_bundle(selected.path(), "Fresh.zip.download", 2);
        let quiet_folder = safari_bundle(selected.path(), "Busy.zip.download", 30);
        // The folder's own date stays old while Safari writes inside it.
        fs::write(quiet_folder.join("movie.mov"), vec![0u8; 5_000]).unwrap();
        age(&quiet_folder, 30);
        filetime::set_file_mtime(quiet_folder.join("movie.mov"), filetime::FileTime::now())
            .unwrap();

        let outcome = selected_scan(selected.path(), DownloadsScanner::new());

        assert!(outcome.candidates.is_empty());
    }

    #[test]
    fn a_folder_named_like_a_download_without_safaris_plist_is_never_a_row() {
        let selected = TempDir::new().unwrap();
        for name in ["Fake.download", "Notes.part", "Y.crdownload"] {
            let folder = selected.path().join(name);
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join("inner.bin"), b"x").unwrap();
            age(&folder, 10);
        }

        let outcome = selected_scan(selected.path(), DownloadsScanner::new());

        assert!(outcome.candidates.is_empty());
    }

    #[test]
    fn a_plist_that_is_a_link_does_not_make_a_safari_download() {
        use std::os::unix::fs::symlink;
        let selected = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let folder = selected.path().join("Linked.download");
        fs::create_dir(&folder).unwrap();
        let plist = create_test_file(outside.path(), "Info.plist", 16);
        symlink(&plist, folder.join("Info.plist")).unwrap();
        fs::write(folder.join("movie.mov"), vec![0u8; 100]).unwrap();
        age(&folder, 10);

        let outcome = selected_scan(selected.path(), DownloadsScanner::new());

        assert!(outcome.candidates.is_empty());
    }

    #[test]
    fn screenshots_never_list_a_safari_download() {
        let selected = TempDir::new().unwrap();
        safari_bundle(
            selected.path(),
            "Screenshot 2026-01-01 at 10.00.00.png.download",
            10,
        );

        let outcome = selected_scan(selected.path(), DownloadsScanner::screenshots_only());

        assert!(outcome.candidates.is_empty());
    }

    #[test]
    fn selected_root_default_budget_accepts_exactly_ten_thousand_entries() {
        assert_eq!(SelectedDownloadsBudget::default().max_entries, 10_000);
    }

    #[test]
    fn selected_root_observer_can_cancel_before_classification() {
        let selected = TempDir::new().unwrap();
        for index in 0..130_u32 {
            create_test_file(selected.path(), &format!("installer-{index:03}.dmg"), 1);
        }
        let root_identity = crate::cleaner::FileIdentity::capture(selected.path()).unwrap();
        let cancelled = std::cell::Cell::new(false);

        let outcome = DownloadsScanner::new()
            .scan_selected_root_controlled_with_observer(
                selected.path(),
                &root_identity,
                SelectedDownloadsBudget::default(),
                || cancelled.get(),
                |progress| {
                    if progress.reviewed_entries >= 64 {
                        cancelled.set(true);
                    }
                },
            )
            .unwrap();

        assert!(outcome.cancelled);
        assert!(outcome.entries_scanned <= 64);
        assert!(outcome.candidates.is_empty());
    }

    #[test]
    #[ignore = "10k selected Downloads performance evidence"]
    fn selected_downloads_10k_performance_harness() {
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

        const MAX_FIRST_PROGRESS: std::time::Duration = std::time::Duration::from_millis(250);
        const MAX_SCAN_ELAPSED: std::time::Duration = std::time::Duration::from_secs(5);
        const MAX_RSS_GROWTH: u64 = 64 * 1024 * 1024;

        let selected = TempDir::new().unwrap();
        for index in 0..10_000_u32 {
            create_test_file(selected.path(), &format!("clean-{index:05}.txt"), 0);
        }
        let root_identity = crate::cleaner::FileIdentity::capture(selected.path()).unwrap();
        let rss_before = current_rss_bytes();
        let fd_before = open_fd_count();
        let started = std::time::Instant::now();
        let first_progress = std::cell::Cell::new(None);

        let complete = DownloadsScanner::new()
            .scan_selected_root_controlled_with_observer(
                selected.path(),
                &root_identity,
                SelectedDownloadsBudget::default(),
                || false,
                |_| {
                    if first_progress.get().is_none() {
                        first_progress.set(Some(started.elapsed()));
                    }
                },
            )
            .unwrap();
        let elapsed = started.elapsed();
        let first_progress = first_progress.get().expect("observe first progress");
        let rss_growth = current_rss_bytes().saturating_sub(rss_before);
        let fd_delta = open_fd_count().abs_diff(fd_before);

        assert_eq!(complete.entries_scanned, 10_000);
        assert!(!complete.entry_budget_exceeded);
        assert!(!complete.result_limit_exceeded);
        assert!(complete.candidates.is_empty());
        assert!(first_progress < MAX_FIRST_PROGRESS);
        assert!(elapsed < MAX_SCAN_ELAPSED, "10k scan took {elapsed:?}");
        assert!(rss_growth <= MAX_RSS_GROWTH, "RSS grew by {rss_growth}");
        assert!(fd_delta <= 2, "open FD delta was {fd_delta}");

        create_test_file(selected.path(), "clean-10000.txt", 0);
        let partial = DownloadsScanner::new()
            .scan_selected_root_controlled(
                selected.path(),
                &root_identity,
                SelectedDownloadsBudget::default(),
                || false,
            )
            .unwrap();
        assert_eq!(partial.entries_scanned, 10_000);
        assert!(partial.entry_budget_exceeded);

        let cancelled = std::cell::Cell::new(false);
        let cancel_started = std::time::Instant::now();
        let cancelled_outcome = DownloadsScanner::new()
            .scan_selected_root_controlled_with_observer(
                selected.path(),
                &root_identity,
                SelectedDownloadsBudget::default(),
                || cancelled.get(),
                |progress| {
                    if progress.reviewed_entries >= 64 {
                        cancelled.set(true);
                    }
                },
            )
            .unwrap();
        let cancellation_elapsed = cancel_started.elapsed();
        assert!(cancelled_outcome.cancelled);
        assert!(cancelled_outcome.entries_scanned <= 64);
        assert!(cancellation_elapsed < MAX_FIRST_PROGRESS);

        eprintln!(
            "selected-downloads-10k: files=10000 elapsed_ms={} first_progress_us={} rss_growth_bytes={} fd_delta={} cancellation_us={} fixture_creation_included=false compilation_included=false",
            elapsed.as_millis(),
            first_progress.as_micros(),
            rss_growth,
            fd_delta,
            cancellation_elapsed.as_micros(),
        );
    }
}
