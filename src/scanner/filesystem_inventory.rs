//! Single-pass filesystem inventory for disk-usage and large-file projections.

use std::collections::HashMap;
#[cfg(unix)]
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use rayon::prelude::*;
use tracing::debug;
use walkdir::WalkDir;

use crate::models::{FileInfo, JunkCategory};
use crate::scanner::disk_analyzer::{DiskUsage, StorageEntryKind};
use crate::scanner::storage_category::{
    classify_storage_folder, classify_storage_path, StorageCategoryUsage,
};

const CONTROLLED_RESULT_LIMIT: usize = 4096;
const HARD_LINK_IDENTITY_LIMIT: usize = CONTROLLED_RESULT_LIMIT;
// Bound recursive stack/held directory descriptors independently of the
// display depth. Reaching this ceiling must produce partial coverage.
const CONTROLLED_TRAVERSAL_DEPTH_LIMIT: usize = 64;

#[derive(Debug, Clone, Copy)]
pub(crate) struct InventoryOptions {
    pub max_depth: usize,
    pub large_file_threshold: Option<u64>,
}

pub(crate) struct InventoryResult {
    pub disk_usage: Vec<DiskUsage>,
    pub large_files: Vec<FileInfo>,
    pub files_observed: u64,
}

pub(crate) struct InventoryScanOutcome {
    pub result: InventoryResult,
    pub cancelled: bool,
    pub input_unavailable: bool,
    pub finding_limit_exceeded: bool,
    pub(crate) coverage: StorageCoverage,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct StorageCoverage {
    pub(crate) reviewed_entries: u64,
    pub(crate) unavailable_entries: u64,
    pub(crate) skipped_entries: u64,
    /// Folders macOS guards with a consent prompt, stepped over unopened.
    pub(crate) consent_guarded_entries: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StorageInventoryProgress {
    pub(crate) reviewed_entries: u64,
}

pub(crate) struct FilesystemInventory;

struct NodeScan {
    usage: DiskUsage,
    large_files: Vec<FileInfo>,
    files_observed: u64,
    is_directory: bool,
    // Bounded by the scan-wide identity budget; never exposed or persisted.
    hard_link_sizes: HashMap<(u64, u64), u64>,
}

impl FilesystemInventory {
    pub(crate) fn scan(paths: &[PathBuf], options: InventoryOptions) -> Result<InventoryResult> {
        let mut scans: Vec<NodeScan> = paths
            .par_iter()
            .filter_map(|path| match Self::scan_path(path, 0, options) {
                Ok(scan) => Some(scan),
                Err(error) => {
                    debug!("Failed to inventory {:?}: {}", path, error);
                    None
                }
            })
            .collect();

        scans.sort_by(|left, right| left.usage.path.cmp(&right.usage.path));

        let files_observed = scans.iter().map(|scan| scan.files_observed).sum();
        let mut large_files: Vec<FileInfo> = scans
            .iter_mut()
            .flat_map(|scan| std::mem::take(&mut scan.large_files))
            .collect();
        Self::sort_large_files(&mut large_files);

        Ok(InventoryResult {
            disk_usage: scans.into_iter().map(|scan| scan.usage).collect(),
            large_files,
            files_observed,
        })
    }

    /// Sequential descriptor-relative inventory used at the App Store
    /// selected-folder boundary.
    #[cfg(test)]
    pub(crate) fn scan_controlled_descriptor(
        root_handle: &File,
        logical_path: &Path,
        options: InventoryOptions,
        should_cancel: impl FnMut() -> bool,
        on_progress: impl FnMut(StorageInventoryProgress),
        is_excluded: impl FnMut(&Path, &std::fs::Metadata) -> bool,
    ) -> Result<InventoryScanOutcome> {
        Self::scan_controlled_descriptor_retaining(
            root_handle,
            logical_path,
            options,
            0,
            should_cancel,
            on_progress,
            is_excluded,
        )
    }

    /// As `scan_controlled_descriptor`, also keeping up to `retain_budget` entries below the top
    /// level in memory. A folder whose contents did not all fit is marked incomplete.
    pub(crate) fn scan_controlled_descriptor_retaining(
        root_handle: &File,
        logical_path: &Path,
        options: InventoryOptions,
        retain_budget: usize,
        mut should_cancel: impl FnMut() -> bool,
        mut on_progress: impl FnMut(StorageInventoryProgress),
        mut is_excluded: impl FnMut(&Path, &std::fs::Metadata) -> bool,
    ) -> Result<InventoryScanOutcome> {
        let mut state = InventoryControlState {
            retain_budget,
            ..InventoryControlState::default()
        };
        on_progress(StorageInventoryProgress {
            reviewed_entries: 0,
        });
        let scans = Self::scan_descriptor_root(
            root_handle,
            logical_path,
            options,
            &mut should_cancel,
            &mut on_progress,
            &mut is_excluded,
            &mut state,
        )
        .into_iter()
        .collect();
        Ok(Self::finish_controlled(scans, state, &mut on_progress))
    }

    fn finish_controlled(
        mut scans: Vec<NodeScan>,
        state: InventoryControlState,
        on_progress: &mut impl FnMut(StorageInventoryProgress),
    ) -> InventoryScanOutcome {
        scans.sort_by(|left, right| left.usage.path.cmp(&right.usage.path));
        let files_observed = scans.iter().map(|scan| scan.files_observed).sum();
        let mut large_files: Vec<FileInfo> = scans
            .iter_mut()
            .flat_map(|scan| std::mem::take(&mut scan.large_files))
            .collect();
        Self::sort_large_files(&mut large_files);
        on_progress(StorageInventoryProgress {
            reviewed_entries: state.coverage.reviewed_entries,
        });
        InventoryScanOutcome {
            result: InventoryResult {
                disk_usage: scans.into_iter().map(|scan| scan.usage).collect(),
                large_files,
                files_observed,
            },
            cancelled: state.cancelled,
            input_unavailable: state.input_unavailable,
            finding_limit_exceeded: state.finding_limit_exceeded,
            coverage: state.coverage,
        }
    }

    fn scan_descriptor_root(
        root_handle: &File,
        logical_path: &Path,
        options: InventoryOptions,
        should_cancel: &mut impl FnMut() -> bool,
        on_progress: &mut impl FnMut(StorageInventoryProgress),
        is_excluded: &mut impl FnMut(&Path, &std::fs::Metadata) -> bool,
        state: &mut InventoryControlState,
    ) -> Option<NodeScan> {
        if should_cancel() {
            state.cancelled = true;
            return None;
        }
        state.record_review(on_progress);
        let metadata = match root_handle.metadata() {
            Ok(metadata) => metadata,
            Err(_) => {
                state.mark_unavailable();
                return None;
            }
        };
        if is_excluded(logical_path, &metadata) {
            state.coverage.skipped_entries += 1;
            return None;
        }
        if !metadata.is_file() && !metadata.is_dir() {
            state.mark_unavailable();
            return None;
        }
        if metadata.is_file() {
            return Self::controlled_file_scan(
                logical_path.to_path_buf(),
                metadata,
                options,
                state,
            );
        }
        Some(Self::scan_open_directory(
            root_handle,
            logical_path,
            metadata,
            0,
            options,
            should_cancel,
            on_progress,
            is_excluded,
            state,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_open_directory(
        handle: &File,
        logical_path: &Path,
        metadata: std::fs::Metadata,
        depth: usize,
        options: InventoryOptions,
        should_cancel: &mut impl FnMut() -> bool,
        on_progress: &mut impl FnMut(StorageInventoryProgress),
        is_excluded: &mut impl FnMut(&Path, &std::fs::Metadata) -> bool,
        state: &mut InventoryControlState,
    ) -> NodeScan {
        let mut scan = Self::empty_directory(logical_path, &metadata);
        if depth >= CONTROLLED_TRAVERSAL_DEPTH_LIMIT {
            state.finding_limit_exceeded = true;
            return scan;
        }
        let mut entries = match DescriptorDirectory::new(handle) {
            Ok(entries) => entries,
            Err(_) => {
                state.mark_unavailable();
                return scan;
            }
        };
        loop {
            let name = match entries.next_name() {
                Ok(Some(name)) => name,
                Ok(None) => break,
                Err(_) => {
                    state.mark_unavailable();
                    break;
                }
            };
            if should_cancel() {
                state.cancelled = true;
                break;
            }
            state.record_review(on_progress);
            if crate::cleaner::is_stage_name(&name) {
                continue;
            }
            // Checked by name before opening: opening is what makes macOS ask.
            if crate::scanner::consent_guarded::is_consent_guarded(
                logical_path,
                &logical_path.join(&name),
            ) {
                state.coverage.consent_guarded_entries += 1;
                continue;
            }
            let child_path = logical_path.join(&name);
            let (folder, child_metadata) = match size_child(handle, &name, &child_path) {
                Ok(Some(SizedChild::Folder(folder))) => match folder.metadata() {
                    Ok(metadata) => (Some(folder), metadata),
                    Err(_) => {
                        state.mark_unavailable();
                        continue;
                    }
                },
                Ok(Some(SizedChild::File(metadata))) => (None, metadata),
                Ok(None) => continue,
                Err(_) => {
                    state.mark_unavailable();
                    continue;
                }
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if child_metadata.dev() != metadata.dev() {
                    state.mark_unavailable();
                    continue;
                }
            }
            if is_excluded(&child_path, &child_metadata) {
                state.coverage.skipped_entries += 1;
                continue;
            }
            if !child_metadata.is_file() && !child_metadata.is_dir() {
                state.mark_unavailable();
                continue;
            }
            // Display only direct children, and include deeper descendants in their totals.
            // With a retain budget (Storage) deeper folders keep their contents in memory too, so
            // moving between them never walks the disk again; one that did not fit is marked.
            let retain_child = options.max_depth > 0
                && (depth == 0
                    || (state.retain_budget > 0
                        && scan.usage.children.len() < CONTROLLED_RESULT_LIMIT));
            if depth == 0 && retain_child && scan.usage.children.len() >= CONTROLLED_RESULT_LIMIT {
                state.finding_limit_exceeded = true;
                break;
            }
            if depth > 0 {
                if retain_child {
                    state.retain_budget -= 1;
                } else {
                    scan.usage.children_complete = false;
                }
            }
            let child = if let Some(folder) = &folder {
                Self::scan_open_directory(
                    folder,
                    &child_path,
                    child_metadata,
                    depth + 1,
                    options,
                    should_cancel,
                    on_progress,
                    is_excluded,
                    state,
                )
            } else {
                let Some(child) =
                    Self::controlled_file_scan(child_path, child_metadata, options, state)
                else {
                    if state.finding_limit_exceeded {
                        break;
                    }
                    continue;
                };
                child
            };
            Self::absorb_controlled_child(&mut scan, child, retain_child);
            if state.cancelled || state.finding_limit_exceeded {
                break;
            }
        }
        Self::sort_usage_children(&mut scan.usage.children);
        scan
    }

    fn scan_path(path: &Path, depth: usize, options: InventoryOptions) -> Result<NodeScan> {
        let metadata = std::fs::symlink_metadata(path)
            .with_context(|| format!("Failed to read metadata: {}", path.display()))?;

        if metadata.file_type().is_symlink() {
            bail!("symlink roots are not scanned: {}", path.display());
        }
        if metadata.is_file() {
            return Ok(Self::file_scan(path.to_path_buf(), metadata, options));
        }
        if !metadata.is_dir() {
            bail!("unsupported filesystem entry: {}", path.display());
        }

        if depth >= options.max_depth {
            return Self::scan_flat_directory(path, metadata, options);
        }

        Self::scan_tree_directory(path, metadata, depth, options)
    }

    fn scan_tree_directory(
        path: &Path,
        metadata: std::fs::Metadata,
        depth: usize,
        options: InventoryOptions,
    ) -> Result<NodeScan> {
        let mut scan = Self::empty_directory(path, &metadata);
        let entries: Vec<_> = std::fs::read_dir(path)?
            .filter_map(|entry| entry.ok())
            .collect();
        let child_scans: Vec<NodeScan> = entries
            .into_par_iter()
            .filter_map(|entry| {
                Self::scan_dir_entry(entry, depth + 1, options)
                    .ok()
                    .flatten()
            })
            .collect();
        for child in child_scans {
            Self::absorb_child(&mut scan, child, false);
        }

        Self::sort_usage_children(&mut scan.usage.children);
        Ok(scan)
    }

    fn scan_dir_entry(
        entry: std::fs::DirEntry,
        depth: usize,
        options: InventoryOptions,
    ) -> Result<Option<NodeScan>> {
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            return Ok(None);
        }
        if file_type.is_dir() {
            return Self::scan_path(&entry.path(), depth, options).map(Some);
        }
        if file_type.is_file() {
            let metadata = entry.metadata()?;
            return Ok(Some(Self::file_scan(entry.path(), metadata, options)));
        }
        Ok(None)
    }

    fn scan_flat_directory(
        path: &Path,
        metadata: std::fs::Metadata,
        options: InventoryOptions,
    ) -> Result<NodeScan> {
        let mut scan = Self::empty_directory(path, &metadata);

        for entry in WalkDir::new(path)
            .min_depth(1)
            .follow_links(false)
            .same_file_system(true)
            .into_iter()
            .filter_map(|entry| entry.ok())
        {
            if entry.file_type().is_dir() {
                scan.usage.folder_count += 1;
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let file = Self::file_scan(entry.path().to_path_buf(), metadata, options);
            Self::absorb_child(&mut scan, file, false);
        }

        Ok(scan)
    }

    fn empty_directory(path: &Path, metadata: &std::fs::Metadata) -> NodeScan {
        NodeScan {
            usage: DiskUsage {
                path: path.to_path_buf(),
                identity: Some(crate::cleaner::FileIdentity::from_metadata(metadata)),
                size: 0,
                content_size: 0,
                hard_link_count: 0,
                file_count: 0,
                folder_count: 0,
                kind: StorageEntryKind::Folder,
                category: classify_storage_folder(path),
                category_usage: Vec::new(),
                children: Vec::new(),
                children_complete: true,
            },
            large_files: Vec::new(),
            files_observed: 0,
            is_directory: true,
            hard_link_sizes: HashMap::new(),
        }
    }

    fn file_scan(
        path: PathBuf,
        metadata: std::fs::Metadata,
        options: InventoryOptions,
    ) -> NodeScan {
        let size = metadata.len();
        let category = classify_storage_path(&path);
        let large_files = options
            .large_file_threshold
            .filter(|threshold| size >= *threshold)
            .map(|_| {
                vec![FileInfo {
                    path: path.clone(),
                    size,
                    category: JunkCategory::LargeFile,
                    modified: metadata.modified().ok(),
                    is_safe_to_delete: false,
                }]
            })
            .unwrap_or_default();

        NodeScan {
            usage: DiskUsage {
                path,
                identity: Some(crate::cleaner::FileIdentity::from_metadata(&metadata)),
                size,
                content_size: size,
                hard_link_count: 0,
                file_count: 1,
                folder_count: 0,
                kind: StorageEntryKind::File,
                category,
                category_usage: vec![StorageCategoryUsage {
                    category,
                    bytes: size,
                    file_count: 1,
                }],
                children: Vec::new(),
                children_complete: true,
            },
            large_files,
            files_observed: 1,
            is_directory: false,
            hard_link_sizes: HashMap::new(),
        }
    }

    fn controlled_file_scan(
        path: PathBuf,
        metadata: std::fs::Metadata,
        options: InventoryOptions,
        state: &mut InventoryControlState,
    ) -> Option<NodeScan> {
        let observation = state.observe_hard_link(&metadata);
        match observation {
            HardLinkObservation::LimitExceeded => {
                state.finding_limit_exceeded = true;
                return None;
            }
            HardLinkObservation::Changed => return None,
            _ => {}
        }
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            (metadata.nlink() > 1).then(|| (metadata.dev(), metadata.ino()))
        };
        #[cfg(not(unix))]
        let identity: Option<(u64, u64)> = None;
        let mut scan = Self::file_scan(path, metadata, options);
        if let Some(identity) = identity {
            scan.hard_link_sizes
                .insert(identity, scan.usage.content_size);
            scan.usage.hard_link_count = 1;
        }
        if observation == HardLinkObservation::Alias {
            scan.usage.size = 0;
            scan.usage.category_usage[0].bytes = 0;
            scan.large_files.clear();
        }
        Some(scan)
    }

    fn absorb_child(parent: &mut NodeScan, mut child: NodeScan, include_file_child: bool) {
        parent.usage.size += child.usage.size;
        parent.usage.content_size += child.usage.content_size;
        parent.usage.file_count += child.usage.file_count;
        parent.files_observed += child.files_observed;
        parent.large_files.append(&mut child.large_files);
        Self::merge_category_usage(
            &mut parent.usage.category_usage,
            child.usage.category_usage.clone(),
        );

        if child.is_directory {
            parent.usage.folder_count += 1 + child.usage.folder_count;
            parent.usage.children.push(child.usage);
        } else if include_file_child {
            parent.usage.children.push(child.usage);
        }
    }

    fn absorb_controlled_child(parent: &mut NodeScan, mut child: NodeScan, retain: bool) {
        parent.usage.size += child.usage.size;
        parent.usage.content_size += child.usage.content_size;
        parent.usage.hard_link_count += child.usage.hard_link_count;
        for (identity, bytes) in child.hard_link_sizes.drain() {
            if parent.hard_link_sizes.insert(identity, bytes).is_some() {
                parent.usage.content_size -= bytes;
            }
        }
        parent.usage.file_count += child.usage.file_count;
        parent.files_observed += child.files_observed;
        parent.large_files.append(&mut child.large_files);
        Self::merge_category_usage(
            &mut parent.usage.category_usage,
            child.usage.category_usage.clone(),
        );
        if child.is_directory {
            parent.usage.folder_count += 1 + child.usage.folder_count;
        }
        if retain {
            parent.usage.children.push(child.usage);
        }
    }

    fn merge_category_usage(
        target: &mut Vec<StorageCategoryUsage>,
        source: Vec<StorageCategoryUsage>,
    ) {
        for usage in source {
            if let Some(existing) = target
                .iter_mut()
                .find(|existing| existing.category == usage.category)
            {
                existing.bytes += usage.bytes;
                existing.file_count += usage.file_count;
            } else {
                target.push(usage);
            }
        }
        target.sort_by_key(|usage| usage.category);
    }

    fn sort_usage_children(children: &mut [DiskUsage]) {
        children.sort_by(|left, right| {
            right
                .size
                .cmp(&left.size)
                .then_with(|| left.path.cmp(&right.path))
        });
    }

    fn sort_large_files(files: &mut [FileInfo]) {
        files.sort_by(|left, right| {
            right
                .size
                .cmp(&left.size)
                .then_with(|| left.path.cmp(&right.path))
        });
    }
}

#[derive(Default)]
struct InventoryControlState {
    cancelled: bool,
    input_unavailable: bool,
    finding_limit_exceeded: bool,
    coverage: StorageCoverage,
    hard_link_objects: HashMap<(u64, u64), u64>,
    /// Entries below the top level the scan may still keep in memory (Storage's kept tree);
    /// 0 keeps only the top level's rows, as every other scan does.
    retain_budget: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HardLinkObservation {
    Unique,
    Alias,
    LimitExceeded,
    Changed,
}

#[cfg(unix)]
pub(crate) struct DescriptorDirectory {
    stream: *mut libc::DIR,
}

#[cfg(unix)]
impl DescriptorDirectory {
    pub(crate) fn new(handle: &File) -> std::io::Result<Self> {
        use std::os::fd::AsRawFd;

        let descriptor = unsafe { libc::dup(handle.as_raw_fd()) };
        if descriptor < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let stream = unsafe { libc::fdopendir(descriptor) };
        if stream.is_null() {
            unsafe { libc::close(descriptor) };
            return Err(std::io::Error::last_os_error());
        }
        // The copy shares the held folder's read position: an earlier listing left it at the end,
        // and a second listing of the same held folder read nothing.
        unsafe { libc::rewinddir(stream) };
        Ok(Self { stream })
    }

    pub(crate) fn next_name(&mut self) -> std::io::Result<Option<OsString>> {
        use std::os::unix::ffi::OsStrExt;

        loop {
            clear_readdir_errno();
            let entry = unsafe { libc::readdir(self.stream) };
            if entry.is_null() {
                let error = readdir_errno();
                return if error == 0 {
                    Ok(None)
                } else {
                    Err(std::io::Error::from_raw_os_error(error))
                };
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            let bytes = name.to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            return Ok(Some(OsStr::from_bytes(bytes).to_os_string()));
        }
    }
}

#[cfg(all(unix, target_os = "macos"))]
fn clear_readdir_errno() {
    unsafe { *libc::__error() = 0 };
}

#[cfg(all(unix, target_os = "macos"))]
fn readdir_errno() -> libc::c_int {
    unsafe { *libc::__error() }
}

#[cfg(all(unix, target_os = "linux"))]
fn clear_readdir_errno() {
    unsafe { *libc::__errno_location() = 0 };
}

#[cfg(all(unix, target_os = "linux"))]
fn readdir_errno() -> libc::c_int {
    unsafe { *libc::__errno_location() }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn clear_readdir_errno() {}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn readdir_errno() -> libc::c_int {
    0
}

#[cfg(unix)]
impl Drop for DescriptorDirectory {
    fn drop(&mut self) {
        unsafe { libc::closedir(self.stream) };
    }
}

/// The stat of a regular file or folder in `parent`, never following a link; None for anything
/// else.
#[cfg(unix)]
fn stat_child(parent: &File, name: &CString) -> std::io::Result<Option<libc::stat>> {
    use std::mem::MaybeUninit;
    use std::os::fd::AsRawFd;

    let mut stat = MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    let file_type = stat.st_mode & libc::S_IFMT;
    Ok((file_type == libc::S_IFREG || file_type == libc::S_IFDIR).then_some(stat))
}

#[cfg(unix)]
fn child_name(name: &OsStr) -> std::io::Result<CString> {
    use std::os::unix::ffi::OsStrExt;
    CString::new(name.as_bytes())
        .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))
}

#[cfg(unix)]
pub(crate) fn open_descriptor_child(parent: &File, name: &OsStr) -> std::io::Result<Option<File>> {
    use std::os::fd::{AsRawFd, FromRawFd};

    let name = child_name(name)?;
    let Some(stat) = stat_child(parent, &name)? else {
        return Ok(None);
    };
    let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    if stat.st_mode & libc::S_IFMT == libc::S_IFDIR {
        flags |= libc::O_DIRECTORY;
    }
    let descriptor = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if descriptor < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Some(unsafe { File::from_raw_fd(descriptor) }))
}

/// A child of a folder being sized: a folder is opened to be listed, a file only stat-ed.
/// Opening a file macOS protects (Music or Photos settings) makes it ask the user, and a size
/// needs no contents.
enum SizedChild {
    Folder(File),
    File(std::fs::Metadata),
}

#[cfg(unix)]
fn size_child(parent: &File, name: &OsStr, path: &Path) -> std::io::Result<Option<SizedChild>> {
    use std::os::unix::fs::MetadataExt;

    let Some(stat) = stat_child(parent, &child_name(name)?)? else {
        return Ok(None);
    };
    if stat.st_mode & libc::S_IFMT != libc::S_IFDIR {
        if let Ok(metadata) = std::fs::symlink_metadata(path) {
            if metadata.is_file()
                && metadata.dev() == stat.st_dev as u64
                && metadata.ino() == stat.st_ino
            {
                return Ok(Some(SizedChild::File(metadata)));
            }
        }
        // The path no longer names the file the held folder lists (a folder above it was
        // moved): read it through the held folder instead.
    }
    let Some(child) = open_descriptor_child(parent, name)? else {
        return Ok(None);
    };
    let metadata = child.metadata()?;
    Ok(Some(if metadata.is_dir() {
        SizedChild::Folder(child)
    } else {
        SizedChild::File(metadata)
    }))
}

#[cfg(not(unix))]
struct DescriptorDirectory;

#[cfg(not(unix))]
impl DescriptorDirectory {
    fn new(_handle: &File) -> std::io::Result<Self> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }

    fn next_name(&mut self) -> std::io::Result<Option<std::ffi::OsString>> {
        Ok(None)
    }
}

#[cfg(not(unix))]
fn open_descriptor_child(_parent: &File, _name: &std::ffi::OsStr) -> std::io::Result<Option<File>> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

#[cfg(not(unix))]
fn size_child(
    _parent: &File,
    _name: &std::ffi::OsStr,
    _path: &Path,
) -> std::io::Result<Option<SizedChild>> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

impl InventoryControlState {
    fn record_review(&mut self, on_progress: &mut impl FnMut(StorageInventoryProgress)) {
        self.coverage.reviewed_entries += 1;
        if self.coverage.reviewed_entries.is_multiple_of(64) {
            on_progress(StorageInventoryProgress {
                reviewed_entries: self.coverage.reviewed_entries,
            });
        }
    }

    fn mark_unavailable(&mut self) {
        self.input_unavailable = true;
        self.coverage.unavailable_entries += 1;
    }

    fn observe_hard_link(&mut self, metadata: &std::fs::Metadata) -> HardLinkObservation {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;

            let identity = (metadata.dev(), metadata.ino());
            if let Some(size) = self.hard_link_objects.get(&identity) {
                if *size != metadata.len() || metadata.nlink() <= 1 {
                    self.mark_unavailable();
                    return HardLinkObservation::Changed;
                }
                return HardLinkObservation::Alias;
            }
            if metadata.nlink() > 1 {
                if self.hard_link_objects.len() >= HARD_LINK_IDENTITY_LIMIT {
                    return HardLinkObservation::LimitExceeded;
                }
                self.hard_link_objects.insert(identity, metadata.len());
            }
        }

        #[cfg(not(unix))]
        let _ = metadata;

        HardLinkObservation::Unique
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::disk_analyzer::StorageEntryKind;
    use crate::scanner::storage_category::StorageCategory;

    #[test]
    fn one_walk_feeds_disk_and_large_file_projections() {
        let temp = tempfile::tempdir().unwrap();
        let nested = temp.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(temp.path().join("small.bin"), vec![0u8; 5]).unwrap();
        let large_path = nested.join("large.bin");
        std::fs::write(&large_path, vec![0u8; 20]).unwrap();

        let result = FilesystemInventory::scan(
            &[temp.path().to_path_buf()],
            InventoryOptions {
                max_depth: 1,
                large_file_threshold: Some(10),
            },
        )
        .unwrap();

        assert_eq!(result.files_observed, 2);
        assert_eq!(result.disk_usage.len(), 1);
        let root = &result.disk_usage[0];
        assert_eq!(root.size, 25);
        assert_eq!(root.file_count, 2);
        assert_eq!(root.folder_count, 1);
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].path, nested);
        assert_eq!(root.children[0].size, 20);
        assert_eq!(result.large_files.len(), 1);
        assert_eq!(result.large_files[0].path, large_path);
        assert_eq!(result.large_files[0].size, 20);
    }

    #[test]
    fn consent_guarded_places_are_counted_but_never_opened() {
        let temp = tempfile::TempDir::new().unwrap();
        std::fs::write(temp.path().join("clip.mov"), vec![0_u8; 17]).unwrap();
        let _locked = crate::scanner::consent_guarded::LockedGuardedFolders::create(temp.path());
        let held_root = File::open(temp.path()).unwrap();
        let outcome = FilesystemInventory::scan_controlled_descriptor(
            &held_root,
            temp.path(),
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |_| {},
            |_, _| false,
        )
        .unwrap();
        assert!(
            !outcome.input_unavailable,
            "a locked guarded folder was opened"
        );
        assert_eq!(outcome.coverage.unavailable_entries, 0);
        assert_eq!(outcome.coverage.consent_guarded_entries, 7);
        assert_eq!(outcome.result.disk_usage[0].size, 17);
    }

    #[test]
    fn files_are_sized_from_their_metadata_without_being_opened() {
        // macOS asks before an app opens some files (Music and Photos settings); a size needs
        // only the metadata, so a file that cannot be opened is still counted.
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::TempDir::new().unwrap();
        let file = temp.path().join("com.apple.Music.plist");
        std::fs::write(&file, vec![0_u8; 23]).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let held_root = File::open(temp.path()).unwrap();
        let outcome = FilesystemInventory::scan_controlled_descriptor(
            &held_root,
            temp.path(),
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |_| {},
            |_, _| false,
        )
        .unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(outcome.coverage.unavailable_entries, 0);
        assert_eq!(outcome.result.disk_usage[0].size, 23);
    }

    #[test]
    fn controlled_inventory_publishes_direct_files_and_directories() {
        let temp = tempfile::TempDir::new().unwrap();
        std::fs::write(temp.path().join("clip.mov"), vec![0_u8; 17]).unwrap();
        std::fs::create_dir(temp.path().join("Documents")).unwrap();
        let mut progress = Vec::new();
        let held_root = File::open(temp.path()).unwrap();
        let outcome = FilesystemInventory::scan_controlled_descriptor(
            &held_root,
            temp.path(),
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |update| progress.push(update.reviewed_entries),
            |_, _| false,
        )
        .unwrap();
        let children = &outcome.result.disk_usage[0].children;
        assert!(children.iter().any(|entry| {
            entry.path.ends_with("clip.mov") && entry.kind == StorageEntryKind::File
        }));
        assert!(children.iter().any(|entry| {
            entry.path.ends_with("Documents") && entry.kind == StorageEntryKind::Folder
        }));
        assert_eq!(progress.first(), Some(&0));
        assert_eq!(progress.last(), Some(&outcome.coverage.reviewed_entries));
        assert_eq!(
            outcome.result.disk_usage[0]
                .category_usage
                .iter()
                .find(|usage| usage.category == StorageCategory::Video),
            Some(&StorageCategoryUsage {
                category: StorageCategory::Video,
                bytes: 17,
                file_count: 1,
            })
        );
    }

    #[test]
    fn hard_links_contribute_unique_logical_bytes_once() {
        let temp = tempfile::TempDir::new().unwrap();
        let original = temp.path().join("original.bin");
        std::fs::write(&original, vec![0_u8; 23]).unwrap();
        std::fs::hard_link(&original, temp.path().join("alias.bin")).unwrap();

        let held_root = File::open(temp.path()).unwrap();
        let outcome = FilesystemInventory::scan_controlled_descriptor(
            &held_root,
            temp.path(),
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |_| {},
            |_, _| false,
        )
        .unwrap();

        assert_eq!(outcome.result.disk_usage[0].size, 23);
        assert_eq!(outcome.result.disk_usage[0].file_count, 2);
        assert_eq!(outcome.coverage.skipped_entries, 0);
    }

    fn hard_link_pair_inventory() -> InventoryScanOutcome {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("original.bin");
        std::fs::write(&original, [7_u8; 23]).unwrap();
        std::fs::hard_link(&original, temp.path().join("alias.bin")).unwrap();
        FilesystemInventory::scan_controlled_descriptor(
            &File::open(temp.path()).unwrap(),
            temp.path(),
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |_| {},
            |_, _| false,
        )
        .unwrap()
    }

    #[test]
    fn hard_link_alias_paths_remain_visible() {
        let outcome = hard_link_pair_inventory();
        let root = &outcome.result.disk_usage[0];
        assert_eq!(root.size, 23);
        assert_eq!(
            root.children.len(),
            2,
            "Both real paths must remain reviewable"
        );
    }

    #[test]
    fn hard_link_file_count_counts_paths_not_first_seen_objects() {
        let outcome = hard_link_pair_inventory();
        assert_eq!(outcome.result.disk_usage[0].file_count, 2);
    }

    #[test]
    fn hard_link_deduplication_is_not_incomplete_coverage() {
        let outcome = hard_link_pair_inventory();
        assert_eq!(outcome.coverage.skipped_entries, 0);
        assert_eq!(outcome.coverage.unavailable_entries, 0);
        assert!(!outcome.cancelled && !outcome.finding_limit_exceeded);
    }

    #[test]
    fn hard_link_folder_contents_are_stable_across_scan_roots() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        let nested = b.join("nested");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir_all(&nested).unwrap();
        let shared = temp.path().join("shared.bin");
        for (p, size) in [
            (temp.path().join("root.bin"), 512),
            (shared.clone(), 2048),
            (a.join("own.bin"), 1024),
            (b.join("own.bin"), 256),
        ] {
            std::fs::write(p, vec![1_u8; size]).unwrap();
        }
        std::fs::hard_link(&shared, a.join("alias.bin")).unwrap();
        std::fs::hard_link(&shared, nested.join("alias.bin")).unwrap();
        let scan = |path: &Path| {
            FilesystemInventory::scan_controlled_descriptor(
                &File::open(path).unwrap(),
                path,
                InventoryOptions {
                    max_depth: 2,
                    large_file_threshold: None,
                },
                || false,
                |_| {},
                |_, _| false,
            )
            .unwrap()
        };
        let root = scan(temp.path());
        let usage = &root.result.disk_usage[0];
        assert_eq!(
            (
                usage.size,
                usage.content_size,
                usage.file_count,
                usage.hard_link_count
            ),
            (3840, 3840, 6, 3)
        );
        assert_eq!(usage.children.iter().map(|c| c.size).sum::<u64>(), 3840);
        assert_eq!(
            usage.category_usage.iter().map(|c| c.bytes).sum::<u64>(),
            3840
        );
        assert_eq!(
            usage
                .category_usage
                .iter()
                .map(|c| c.file_count)
                .sum::<u64>(),
            6
        );
        assert_eq!(root.coverage.skipped_entries, 0);
        for (path, bytes, files) in [(&a, 3072, 2), (&b, 2304, 2)] {
            let entry = usage.children.iter().find(|c| c.path == *path).unwrap();
            let local = scan(path);
            assert_eq!(
                (entry.content_size, entry.file_count, entry.hard_link_count),
                (bytes, files, 1)
            );
            assert_eq!(
                (
                    local.result.disk_usage[0].size,
                    local.result.disk_usage[0].file_count
                ),
                (bytes, files)
            );
        }
        assert_eq!(scan(&nested).result.disk_usage[0].size, 2048);
    }

    #[test]
    fn hard_link_pair_local_contents_and_zero_contribution_alias_are_distinct() {
        let outcome = hard_link_pair_inventory();
        let root = &outcome.result.disk_usage[0];
        assert_eq!((root.content_size, root.hard_link_count), (23, 2));
        assert!(root
            .children
            .iter()
            .all(|c| c.content_size == 23 && c.hard_link_count == 1));
        assert_eq!(root.children.iter().filter(|c| c.size == 0).count(), 1);
    }

    #[test]
    fn hard_link_with_outside_peer_never_counts_outside_contents() {
        let temp = tempfile::tempdir().unwrap();
        let scope = temp.path().join("scope");
        std::fs::create_dir(&scope).unwrap();
        std::fs::write(temp.path().join("outside.bin"), [1_u8; 23]).unwrap();
        std::fs::hard_link(temp.path().join("outside.bin"), scope.join("inside.bin")).unwrap();
        let result = FilesystemInventory::scan_controlled_descriptor(
            &File::open(&scope).unwrap(),
            &scope,
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |_| {},
            |_, _| false,
        )
        .unwrap();
        let root = &result.result.disk_usage[0];
        assert_eq!(
            (
                root.size,
                root.content_size,
                root.file_count,
                root.hard_link_count
            ),
            (23, 23, 1, 1)
        );
        assert_eq!(result.coverage.skipped_entries, 0);
        assert_eq!(root.children.len(), 1);
    }

    #[test]
    fn hard_link_length_change_marks_scan_unavailable() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("a.bin");
        std::fs::write(&file, [1_u8; 23]).unwrap();
        std::fs::hard_link(&file, temp.path().join("b.bin")).unwrap();
        let mut state = InventoryControlState::default();
        assert_eq!(
            state.observe_hard_link(&std::fs::metadata(&file).unwrap()),
            HardLinkObservation::Unique
        );
        std::fs::write(&file, [1_u8; 31]).unwrap();
        assert_eq!(
            state.observe_hard_link(&std::fs::metadata(&file).unwrap()),
            HardLinkObservation::Changed
        );
        assert!(state.input_unavailable);
        assert_eq!(state.coverage.unavailable_entries, 1);
    }

    #[cfg(unix)]
    #[test]
    fn hard_link_removed_peer_marks_scan_unavailable() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("original");
        let alias = temp.path().join("alias");
        std::fs::write(&original, b"shared").unwrap();
        std::fs::hard_link(&original, &alias).unwrap();
        let mut state = InventoryControlState::default();
        assert_eq!(
            state.observe_hard_link(&std::fs::metadata(&original).unwrap()),
            HardLinkObservation::Unique
        );
        std::fs::remove_file(&original).unwrap();
        assert_eq!(
            state.observe_hard_link(&std::fs::metadata(&alias).unwrap()),
            HardLinkObservation::Changed
        );
        assert_eq!(state.coverage.unavailable_entries, 1);
    }

    #[test]
    fn controlled_deep_totals_do_not_depend_on_display_depth() {
        let temp = tempfile::tempdir().unwrap();
        let child = temp.path().join("child");
        let grandchild = child.join("grandchild");
        std::fs::create_dir_all(&grandchild).unwrap();
        for (path, bytes) in [
            (temp.path().join("root.txt"), 512),
            (temp.path().join("root.bin"), 1024),
            (child.join("child.txt"), 512),
            (child.join("child.bin"), 2048),
            (grandchild.join("a.bin"), 1024),
            (grandchild.join("b.bin"), 1024),
        ] {
            std::fs::write(path, vec![0_u8; bytes]).unwrap();
        }

        for max_depth in [0, 1, 2] {
            let held_root = File::open(temp.path()).unwrap();
            let outcome = FilesystemInventory::scan_controlled_descriptor(
                &held_root,
                temp.path(),
                InventoryOptions {
                    max_depth,
                    large_file_threshold: None,
                },
                || false,
                |_| {},
                |_, _| false,
            )
            .unwrap();
            let root = &outcome.result.disk_usage[0];
            assert_eq!(root.size, 6144, "display depth {max_depth}");
            assert_eq!(root.file_count, 6);
            assert_eq!(root.folder_count, 2);
            assert_eq!(outcome.result.files_observed, 6);
            assert_eq!(outcome.coverage.reviewed_entries, 9);
            assert!(
                !outcome.cancelled && !outcome.input_unavailable && !outcome.finding_limit_exceeded
            );
            assert_eq!(
                root.category_usage,
                vec![
                    StorageCategoryUsage {
                        category: StorageCategory::Documents,
                        bytes: 1024,
                        file_count: 2
                    },
                    StorageCategoryUsage {
                        category: StorageCategory::Other,
                        bytes: 5120,
                        file_count: 4
                    },
                ]
            );
            if max_depth == 0 {
                assert!(root.children.is_empty());
            } else {
                assert_eq!(root.children.len(), 3);
                let folder = root
                    .children
                    .iter()
                    .find(|entry| entry.path == child)
                    .unwrap();
                assert_eq!((folder.size, folder.file_count), (4608, 4));
                assert!(root.children.iter().all(|entry| entry.children.is_empty()));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn controlled_deep_aggregation_preserves_exclusions_hard_links_and_no_follow() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("selected");
        let deep = root.join("child/grandchild");
        std::fs::create_dir_all(deep.join("excluded-folder")).unwrap();
        std::fs::write(deep.join("included.bin"), [0_u8; 11]).unwrap();
        std::fs::hard_link(deep.join("included.bin"), deep.join("alias.bin")).unwrap();
        std::fs::write(deep.join("excluded.bin"), [0_u8; 19]).unwrap();
        std::fs::write(deep.join("excluded-folder/hidden.bin"), [0_u8; 23]).unwrap();
        let outside = temp.path().join("outside.bin");
        std::fs::write(&outside, [0_u8; 71]).unwrap();
        symlink(&outside, deep.join("outside-link")).unwrap();
        symlink(&root, deep.join("loop")).unwrap();
        let held_root = File::open(&root).unwrap();
        let outcome = FilesystemInventory::scan_controlled_descriptor(
            &held_root,
            &root,
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |_| {},
            |path, _| path.ends_with("excluded.bin") || path.ends_with("excluded-folder"),
        )
        .unwrap();
        let usage = &outcome.result.disk_usage[0];
        assert_eq!(
            (usage.size, usage.content_size, usage.file_count),
            (11, 11, 2)
        );
        assert_eq!(outcome.coverage.skipped_entries, 2);
        assert!(
            !outcome.cancelled && !outcome.input_unavailable && !outcome.finding_limit_exceeded
        );
        assert_eq!(std::fs::read(outside).unwrap(), [0_u8; 71]);
        assert!(deep.join("excluded-folder/hidden.bin").is_file());
    }

    #[test]
    fn controlled_deep_aggregation_observes_cancellation_before_reading_leaf() {
        use std::cell::Cell;
        let temp = tempfile::tempdir().unwrap();
        let deep = temp.path().join("child/grandchild");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("leaf.bin"), [0_u8; 31]).unwrap();
        let stop = Cell::new(false);
        let held_root = File::open(temp.path()).unwrap();
        let outcome = FilesystemInventory::scan_controlled_descriptor(
            &held_root,
            temp.path(),
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || stop.get(),
            |_| {},
            |path, _| {
                if path == deep {
                    stop.set(true);
                }
                false
            },
        )
        .unwrap();
        assert!(outcome.cancelled);
        assert_eq!(outcome.result.disk_usage[0].size, 0);
        assert_eq!(outcome.result.files_observed, 0);
        assert_eq!(outcome.coverage.reviewed_entries, 3);
    }

    #[cfg(unix)]
    #[test]
    fn controlled_deep_aggregation_stays_on_opened_directory_after_path_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("selected");
        let deep = root.join("child/grandchild");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("original.bin"), [0_u8; 23]).unwrap();
        let moved = temp.path().join("moved");
        let held_root = File::open(&root).unwrap();
        let outcome = FilesystemInventory::scan_controlled_descriptor(
            &held_root,
            &root,
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |_| {},
            |path, _| {
                if path == deep {
                    std::fs::rename(&deep, &moved).unwrap();
                    std::fs::create_dir(&deep).unwrap();
                    std::fs::write(deep.join("replacement.bin"), [0_u8; 113]).unwrap();
                }
                false
            },
        )
        .unwrap();
        assert_eq!(outcome.result.disk_usage[0].size, 23);
        assert_eq!(outcome.result.files_observed, 1);
        assert_eq!(
            std::fs::read(moved.join("original.bin")).unwrap(),
            [0_u8; 23]
        );
        assert_eq!(
            std::fs::read(deep.join("replacement.bin")).unwrap(),
            [0_u8; 113]
        );
    }

    #[cfg(unix)]
    #[test]
    fn controlled_deep_aggregation_reports_unreadable_descendant() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let deep = temp.path().join("child/grandchild");
        std::fs::create_dir_all(&deep).unwrap();
        // A folder that cannot be listed; a file that cannot be opened is still sized.
        let denied = deep.join("denied");
        std::fs::create_dir(&denied).unwrap();
        std::fs::write(denied.join("inside.bin"), [0_u8; 17]).unwrap();
        std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(0o000)).unwrap();
        let held_root = File::open(temp.path()).unwrap();
        let result = FilesystemInventory::scan_controlled_descriptor(
            &held_root,
            temp.path(),
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |_| {},
            |_, _| false,
        );
        std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(0o700)).unwrap();
        let outcome = result.unwrap();
        assert!(outcome.input_unavailable);
        assert_eq!(outcome.coverage.unavailable_entries, 1);
        assert_eq!(outcome.result.files_observed, 0);
    }

    #[cfg(unix)]
    #[test]
    fn controlled_inventory_rejects_child_on_different_volume() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("child.bin"), [0_u8; 17]).unwrap();
        let held_root = File::open(temp.path()).unwrap();
        // Inject a real different-device metadata snapshot at this internal
        // traversal boundary. Only the owned temp directory is enumerated;
        // no mount or external-volume contents are created or traversed.
        let different_volume = std::fs::metadata("/dev").unwrap();
        assert_ne!(different_volume.dev(), held_root.metadata().unwrap().dev());
        let mut state = InventoryControlState::default();
        let scan = FilesystemInventory::scan_open_directory(
            &held_root,
            temp.path(),
            different_volume,
            0,
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            &mut || false,
            &mut |_| {},
            &mut |_, _| false,
            &mut state,
        );
        assert!(state.input_unavailable);
        assert_eq!(state.coverage.unavailable_entries, 1);
        assert_eq!(scan.usage.size, 0);
        assert!(scan.usage.children.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn nested_hard_link_identities_stop_at_the_product_bound() {
        let temp = tempfile::TempDir::new().unwrap();
        let nested = temp.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        for index in 0..=CONTROLLED_RESULT_LIMIT {
            let original = nested.join(format!("object-{index:04}-a.bin"));
            std::fs::write(&original, [1_u8]).unwrap();
            std::fs::hard_link(&original, nested.join(format!("object-{index:04}-b.bin"))).unwrap();
        }

        let held_root = File::open(temp.path()).unwrap();
        let outcome = FilesystemInventory::scan_controlled_descriptor(
            &held_root,
            temp.path(),
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |_| {},
            |_, _| false,
        )
        .unwrap();
        assert!(outcome.finding_limit_exceeded);
        assert!(
            (CONTROLLED_RESULT_LIMIT as u64..=2 * CONTROLLED_RESULT_LIMIT as u64)
                .contains(&outcome.result.disk_usage[0].file_count)
        );
        assert_eq!(
            outcome.result.disk_usage[0].size,
            CONTROLLED_RESULT_LIMIT as u64
        );
    }

    #[test]
    fn controlled_inventory_excludes_entries_without_claiming_them() {
        let temp = tempfile::TempDir::new().unwrap();
        let included = temp.path().join("included.bin");
        let excluded = temp.path().join("excluded.bin");
        std::fs::write(&included, vec![0_u8; 11]).unwrap();
        std::fs::write(&excluded, vec![0_u8; 19]).unwrap();

        let held_root = File::open(temp.path()).unwrap();
        let outcome = FilesystemInventory::scan_controlled_descriptor(
            &held_root,
            temp.path(),
            InventoryOptions {
                max_depth: 2,
                large_file_threshold: None,
            },
            || false,
            |_| {},
            |path, _| path.ends_with("excluded.bin"),
        )
        .unwrap();

        let usage = &outcome.result.disk_usage[0];
        assert_eq!(usage.size, 11);
        assert_eq!(usage.file_count, 1);
        assert_eq!(outcome.coverage.skipped_entries, 1);
        assert!(usage.children.iter().all(|entry| entry.path != excluded));
    }
}
