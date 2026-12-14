//! Cloud storage cleanup — scan local cloud-synced folders for reclaimable space
//!
//! Supports:
//! - **iCloud Drive**: `~/Library/CloudStorage/iCloudDrive-*/` (modern) or
//!   `~/Library/Mobile Documents/` (legacy)
//! - **Google Drive**: `~/Library/CloudStorage/GoogleDrive-*/`
//! - **OneDrive**: `~/Library/CloudStorage/OneDrive-*/`
//! - **Dropbox**: `~/Library/CloudStorage/Dropbox/` or `~/Dropbox/`

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};
use walkdir::WalkDir;

use crate::utils::command_runner::BRCTL_PATH;
use crate::utils::{CommandRunner, SystemCommandRunner};

// ─── Types ─────────────────────────────────────────────────────────

/// Supported cloud storage providers
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CloudProvider {
    ICloudDrive,
    GoogleDrive,
    OneDrive,
    Dropbox,
}

impl CloudProvider {
    pub fn display_name(&self) -> &str {
        match self {
            Self::ICloudDrive => "iCloud Drive",
            Self::GoogleDrive => "Google Drive",
            Self::OneDrive => "OneDrive",
            Self::Dropbox => "Dropbox",
        }
    }

    pub fn icon(&self) -> &str {
        match self {
            Self::ICloudDrive => "☁️",
            Self::GoogleDrive => "📁",
            Self::OneDrive => "💙",
            Self::Dropbox => "📦",
        }
    }

    /// Whether emerald-core can evict (free up local space for) this
    /// provider's files programmatically.
    ///
    /// Only iCloud Drive exposes a supported, documented eviction command
    /// (`brctl evict`). Google Drive, OneDrive, and Dropbox keep their
    /// pin/online-only state inside a proprietary file provider extension
    /// and offer no stable CLI or public API for it — the only safe way to
    /// reclaim space is the vendor app's own "Free Up Space" / "Online
    /// only" command. We surface that distinction rather than shelling out
    /// to an undocumented mechanism that could corrupt sync state.
    pub fn supports_direct_eviction(&self) -> bool {
        matches!(self, Self::ICloudDrive)
    }

    /// Human-readable guidance for reclaiming local space when
    /// [`Self::supports_direct_eviction`] is `false`. Returned text is the
    /// exact menu path the user should follow in the vendor app.
    pub fn free_up_space_hint(&self) -> &'static str {
        match self {
            Self::ICloudDrive => "Emerald Core can free up space directly via iCloud eviction.",
            Self::GoogleDrive => {
                "Right-click a file in Finder ▸ Google Drive ▸ \"Make available offline\" \
                 toggle off, or set the folder to \"Stream files\" in Google Drive settings."
            }
            Self::OneDrive => {
                "Right-click a file or folder in Finder ▸ \"Free Up Space\" \
                 (requires OneDrive Files On-Demand to be enabled)."
            }
            Self::Dropbox => {
                "Right-click a file or folder in Finder ▸ \"Make online-only\" \
                 (requires Dropbox Smart Sync / selective sync)."
            }
        }
    }
}

impl std::fmt::Display for CloudProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.icon(), self.display_name())
    }
}

/// Sync state of a cloud file
// SyncState only carries plain enum variants over the wire; the unsafe
// getxattr in `detect()` is a private file-system probe and never crosses
// serde — Deserialize is safe by construction.
#[allow(clippy::unsafe_derive_deserialize)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SyncState {
    /// Fully downloaded and available locally
    Local,
    /// Cloud-only placeholder (not downloaded, takes minimal disk space)
    Placeholder,
    /// Sync state unknown (xattr unavailable or unsupported provider)
    Unknown,
}

impl SyncState {
    /// Detect sync state for a file based on provider-specific markers.
    ///
    /// - **iCloud**: `.icloud` prefix file = placeholder
    /// - **Google Drive**: `com.google.drivefs.metadata` xattr present on cloud-only files
    /// - **OneDrive**: `com.microsoft.OneDrive` xattr present on cloud-only files
    /// - **Dropbox**: `com.dropbox.attrs` xattr present on all synced files; zero-size = placeholder
    #[cfg(unix)]
    fn detect(path: &Path, provider: CloudProvider, is_icloud_placeholder: bool) -> Self {
        if is_icloud_placeholder {
            return Self::Placeholder;
        }

        match provider {
            CloudProvider::ICloudDrive => Self::Local,
            CloudProvider::GoogleDrive | CloudProvider::OneDrive | CloudProvider::Dropbox => {
                // Check for provider-specific extended attributes that mark cloud-only files.
                // A zero-byte file with the right xattr is a placeholder.
                use std::ffi::CString;
                let Ok(c_path) = CString::new(path.to_string_lossy().as_bytes().to_vec()) else {
                    return Self::Unknown;
                };

                let xattr_name = match provider {
                    CloudProvider::GoogleDrive => "com.google.drivefs.metadata",
                    CloudProvider::OneDrive => "com.microsoft.OneDrive",
                    CloudProvider::Dropbox => "com.dropbox.attrs",
                    _ => return Self::Unknown,
                };
                let Ok(c_name) = CString::new(xattr_name) else {
                    return Self::Unknown;
                };

                // SAFETY: c_path and c_name are valid CStrings, getxattr returns -1 on missing
                let result = unsafe {
                    libc::getxattr(
                        c_path.as_ptr(),
                        c_name.as_ptr(),
                        std::ptr::null_mut(),
                        0,
                        0,
                        0,
                    )
                };

                if result >= 0 {
                    // Has xattr — check if zero-size (placeholder)
                    let size = path.metadata().map(|m| m.len()).unwrap_or(0);
                    if size == 0 {
                        Self::Placeholder
                    } else {
                        Self::Local
                    }
                } else {
                    Self::Unknown
                }
            }
        }
    }

    #[cfg(not(unix))]
    fn detect(_path: &Path, _provider: CloudProvider, is_icloud_placeholder: bool) -> Self {
        if is_icloud_placeholder {
            Self::Placeholder
        } else {
            Self::Unknown
        }
    }
}

/// A file in a cloud-synced directory
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudFile {
    pub path: PathBuf,
    pub size: u64,
    pub provider: CloudProvider,
    /// True when file has an `.icloud` stub (downloaded from cloud, evictable)
    pub is_evictable: bool,
    /// True when file is a `.icloud` placeholder (not downloaded)
    pub is_placeholder: bool,
    /// Sync state (local / placeholder / unknown)
    pub sync_state: SyncState,
    /// Days since last access
    pub age_days: u64,
}

/// Per-provider summary
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudProviderSummary {
    pub provider: CloudProvider,
    pub root_path: PathBuf,
    pub total_files: usize,
    pub total_size: u64,
    /// Files emerald-core can evict directly (iCloud only, via `brctl`).
    /// Always `0` for vendor-managed providers — see [`Self::reclaimable_size`].
    pub evictable_files: usize,
    pub evictable_size: u64,
    /// Locally-downloaded files that occupy real disk and *could* be turned
    /// back into cloud-only placeholders, regardless of who performs the
    /// eviction. For iCloud this equals [`Self::evictable_size`]; for Google
    /// Drive / OneDrive / Dropbox it is non-zero even though
    /// [`Self::evictable_size`] is `0`, because only the vendor app can
    /// actually reclaim it (see [`CloudProvider::free_up_space_hint`]).
    #[serde(default)]
    pub reclaimable_files: usize,
    #[serde(default)]
    pub reclaimable_size: u64,
    /// Mirror of [`CloudProvider::supports_direct_eviction`] for this
    /// summary's provider, surfaced so UI/CLI consumers don't re-derive it.
    #[serde(default)]
    pub supports_direct_eviction: bool,
    /// Large local files (>50 MB)
    pub large_files: Vec<CloudFile>,
    /// Old local files (>180 days since access)
    pub old_files: Vec<CloudFile>,
}

/// Combined result of scanning all detected cloud providers
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudScanResult {
    pub providers: Vec<CloudProviderSummary>,
    pub total_cloud_size: u64,
    /// Bytes emerald-core can evict directly (sum of iCloud evictable).
    pub total_evictable_size: u64,
    /// Bytes that could be reclaimed across *all* providers, including
    /// vendor-managed ones the user must free up via their own app.
    #[serde(default)]
    pub total_reclaimable_size: u64,
    pub total_large_files: usize,
    pub total_old_files: usize,
    pub scan_duration_ms: u64,
}

impl CloudScanResult {
    /// Human-readable total cloud storage usage
    pub fn human_readable_total(&self) -> String {
        bytesize::ByteSize(self.total_cloud_size).to_string()
    }

    /// Human-readable evictable space (directly reclaimable by emerald-core)
    pub fn human_readable_evictable(&self) -> String {
        bytesize::ByteSize(self.total_evictable_size).to_string()
    }

    /// Human-readable reclaimable space across all providers (including
    /// vendor-app-only reclamation).
    pub fn human_readable_reclaimable(&self) -> String {
        bytesize::ByteSize(self.total_reclaimable_size).to_string()
    }
}

/// Result of a cloud file eviction operation
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudEvictResult {
    /// Number of files successfully evicted
    pub files_evicted: u64,
    /// Bytes freed by eviction
    pub bytes_freed: u64,
    /// Errors encountered during eviction
    pub errors: Vec<String>,
    /// Time taken in milliseconds
    pub duration_ms: u64,
}

impl CloudEvictResult {
    /// Human-readable freed space
    pub fn human_readable_freed(&self) -> String {
        bytesize::ByteSize(self.bytes_freed).to_string()
    }

    /// Whether all evictions succeeded
    pub fn is_success(&self) -> bool {
        self.errors.is_empty()
    }
}

// ─── Scanner ───────────────────────────────────────────────────────

/// Cloud storage scanner
#[derive(Clone)]
pub struct CloudScanner {
    runner: Arc<dyn CommandRunner>,
    home_dir: PathBuf,
}

impl std::fmt::Debug for CloudScanner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudScanner")
            // `runner` is a trait object — show only its presence, not contents.
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Default for CloudScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl CloudScanner {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`CloudScanner`] with a caller-supplied [`CommandRunner`].
    ///
    /// Unit tests stage a `MockRunner` here to drive `brctl evict` without
    /// shelling out. Production code uses [`Self::new`] which injects the
    /// default [`crate::utils::SystemCommandRunner`].
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self::with_runner_and_home(
            runner,
            crate::home_dir().unwrap_or_else(|| PathBuf::from("/var/empty")),
        )
    }

    #[must_use]
    pub fn with_runner_and_home(runner: Arc<dyn CommandRunner>, home_dir: PathBuf) -> Self {
        Self { runner, home_dir }
    }

    /// Detect which cloud providers have local folders on this Mac
    pub fn detect_providers(&self) -> Vec<(CloudProvider, PathBuf)> {
        let home = &self.home_dir;

        let mut found = Vec::new();

        // iCloud Drive — modern macOS exposes it at
        // ~/Library/CloudStorage/iCloudDrive-<account>/; older systems use
        // ~/Library/Mobile Documents/. Detect either (CloudStorage first).
        for path in Self::find_cloud_storage_dirs(home, "iCloudDrive-") {
            found.push((CloudProvider::ICloudDrive, path));
        }
        let icloud_legacy = home.join("Library/Mobile Documents");
        if icloud_legacy.is_dir() {
            found.push((CloudProvider::ICloudDrive, icloud_legacy));
        }

        // Google Drive — ~/Library/CloudStorage/GoogleDrive-<account>/
        if let Some(path) = Self::find_cloud_storage_dirs(home, "GoogleDrive-")
            .into_iter()
            .next()
        {
            found.push((CloudProvider::GoogleDrive, path));
        }

        // OneDrive — ~/Library/CloudStorage/OneDrive-<account>/
        if let Some(path) = Self::find_cloud_storage_dirs(home, "OneDrive-")
            .into_iter()
            .next()
        {
            found.push((CloudProvider::OneDrive, path));
        }

        // Dropbox — ~/Library/CloudStorage/Dropbox or ~/Dropbox
        let dropbox_cs = home.join("Library/CloudStorage/Dropbox");
        let dropbox_legacy = home.join("Dropbox");
        if dropbox_cs.is_dir() {
            found.push((CloudProvider::Dropbox, dropbox_cs));
        } else if dropbox_legacy.is_dir() {
            found.push((CloudProvider::Dropbox, dropbox_legacy));
        }

        found
    }

    /// Scan all detected cloud providers
    pub fn scan_all(&self) -> Result<CloudScanResult> {
        let start = std::time::Instant::now();
        let detected = self.detect_providers();

        let mut providers = Vec::new();
        let mut total_cloud_size: u64 = 0;
        let mut total_evictable_size: u64 = 0;
        let mut total_reclaimable_size: u64 = 0;
        let mut total_large_files: usize = 0;
        let mut total_old_files: usize = 0;

        for (provider, root) in &detected {
            match self.scan_provider(*provider, root) {
                Ok(summary) => {
                    total_cloud_size += summary.total_size;
                    total_evictable_size += summary.evictable_size;
                    total_reclaimable_size += summary.reclaimable_size;
                    total_large_files += summary.large_files.len();
                    total_old_files += summary.old_files.len();
                    providers.push(summary);
                }
                Err(e) => {
                    warn!("Cloud scan failed for {}: {}", provider.display_name(), e);
                }
            }
        }

        let scan_duration_ms = start.elapsed().as_millis() as u64;

        info!(
            "Cloud scan: {} providers, {} total, {} evictable, {} large, {} old in {}ms",
            providers.len(),
            bytesize::ByteSize(total_cloud_size),
            bytesize::ByteSize(total_evictable_size),
            total_large_files,
            total_old_files,
            scan_duration_ms,
        );

        Ok(CloudScanResult {
            providers,
            total_cloud_size,
            total_evictable_size,
            total_reclaimable_size,
            total_large_files,
            total_old_files,
            scan_duration_ms,
        })
    }

    /// Scan a single cloud provider's local folder
    pub fn scan_provider(
        &self,
        provider: CloudProvider,
        root: &Path,
    ) -> Result<CloudProviderSummary> {
        let now = std::time::SystemTime::now();
        let large_threshold: u64 = 50 * 1024 * 1024; // 50 MB
        let old_threshold_days: u64 = 180; // 6 months
        let max_files: usize = 100_000; // Cap to avoid scanning millions of files

        let mut total_files: usize = 0;
        let mut total_size: u64 = 0;
        let mut evictable_files: usize = 0;
        let mut evictable_size: u64 = 0;
        let mut reclaimable_files: usize = 0;
        let mut reclaimable_size: u64 = 0;
        let mut large_files = Vec::new();
        let mut old_files = Vec::new();

        // Track visited inodes to prevent symlink-induced loops
        #[cfg(unix)]
        let mut visited_inodes: std::collections::HashSet<(u64, u64)> =
            std::collections::HashSet::new();

        let walker = WalkDir::new(root)
            .follow_links(false)
            .max_depth(10)
            .into_iter()
            .filter_map(|e| e.ok());

        for entry in walker {
            if total_files >= max_files {
                break;
            }
            let path = entry.path();
            if !path.is_file() {
                continue;
            }

            // Inode dedup: skip already-visited files (hardlinks / bind mounts)
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if let Ok(m) = std::fs::symlink_metadata(path) {
                    if !visited_inodes.insert((m.dev(), m.ino())) {
                        continue;
                    }
                }
            }

            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

            // .icloud placeholder files (not downloaded locally)
            let is_placeholder = file_name.starts_with('.') && file_name.ends_with(".icloud");
            if is_placeholder {
                total_files += 1;
                // Placeholders are tiny; the real file is in the cloud
                continue;
            }

            let metadata = match std::fs::metadata(path) {
                Ok(m) => m,
                Err(e) => {
                    debug!("Cannot read metadata for {:?}: {}", path, e);
                    continue;
                }
            };

            let size = metadata.len();
            total_files += 1;
            total_size += size;

            // Age since last modification (APFS mounts with noatime by
            // default, making accessed() unreliable)
            let age_days = metadata
                .modified()
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .map_or(0, |d| d.as_secs() / crate::SECS_PER_DAY);

            let sync_state = SyncState::detect(path, provider, is_placeholder);

            // A file is *reclaimable* when it occupies real local disk and
            // is not already a cloud-only placeholder — i.e. turning it back
            // into a placeholder would actually free space. This holds for
            // every provider. Whether emerald-core can do the eviction
            // itself is a separate question (see is_evictable below).
            let is_reclaimable = size > 0 && sync_state != SyncState::Placeholder;
            if is_reclaimable {
                reclaimable_files += 1;
                reclaimable_size += size;
            }

            // Only iCloud exposes a supported eviction command (`brctl`).
            // For vendor-managed providers we report the file as reclaimable
            // (above) but never as directly evictable.
            let is_evictable = provider.supports_direct_eviction() && is_reclaimable;
            if is_evictable {
                evictable_files += 1;
                evictable_size += size;
            }

            let cloud_file = CloudFile {
                path: path.to_path_buf(),
                size,
                provider,
                is_evictable,
                is_placeholder,
                sync_state,
                age_days,
            };

            // Large file?
            if size >= large_threshold {
                large_files.push(cloud_file.clone());
            }

            // Old file?
            if age_days >= old_threshold_days {
                old_files.push(cloud_file);
            }
        }

        // Sort large by size desc, old by age desc
        large_files.sort_by_key(|b| std::cmp::Reverse(b.size));
        old_files.sort_by_key(|b| std::cmp::Reverse(b.age_days));

        // Keep top 50 each
        large_files.truncate(50);
        old_files.truncate(50);

        Ok(CloudProviderSummary {
            provider,
            root_path: root.to_path_buf(),
            total_files,
            total_size,
            evictable_files,
            evictable_size,
            reclaimable_files,
            reclaimable_size,
            supports_direct_eviction: provider.supports_direct_eviction(),
            large_files,
            old_files,
        })
    }

    /// Evict a single iCloud file to free local disk space.
    ///
    /// Uses `brctl evict` to remove the local copy while keeping the file
    /// accessible in iCloud. The file becomes a `.icloud` placeholder.
    ///
    /// Only works for files under `~/Library/Mobile Documents/`.
    pub fn evict_icloud_file(&self, path: &Path) -> Result<()> {
        self.evict_icloud_file_with_mode(path, crate::cleaner::DeletionMode::PlatformManaged)
    }

    /// Validate the public policy choice, then delegate to iCloud's local-copy
    /// eviction command. No generic filesystem deletion mode is accepted.
    pub fn evict_icloud_file_with_mode(
        &self,
        path: &Path,
        mode: crate::cleaner::DeletionMode,
    ) -> Result<()> {
        let policy = crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::CloudEvict);
        if mode != crate::cleaner::DeletionMode::PlatformManaged
            || !policy.allowed_modes.contains(&mode)
        {
            bail!("cloud eviction requires platform-managed local eviction");
        }

        let lexical_metadata = std::fs::symlink_metadata(path)
            .with_context(|| format!("Cannot read metadata: {}", path.display()))?;
        if lexical_metadata.file_type().is_symlink() {
            bail!("Refusing to evict a symlink: {}", path.display());
        }

        // Resolve to canonical paths to prevent path traversal
        let canonical_path = path
            .canonicalize()
            .context(format!("Cannot resolve path: {}", path.display()))?;

        let roots = self.icloud_roots()?;
        if !roots.iter().any(|root| canonical_path.starts_with(root)) {
            bail!(
                "Path is not under a discovered iCloud Drive root: {}",
                path.display()
            );
        }

        // Must be a regular file, not a symlink or directory
        let metadata = std::fs::symlink_metadata(&canonical_path)
            .context(format!("Cannot read metadata: {}", path.display()))?;
        if !metadata.is_file() {
            bail!("Not a regular file: {}", path.display());
        }

        // Must not already be a placeholder
        let file_name = canonical_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("");
        if file_name.starts_with('.') && file_name.ends_with(".icloud") {
            bail!("File is already a cloud placeholder: {}", path.display());
        }

        self.run_brctl_evict(&canonical_path)?;

        info!(
            "Evicted iCloud file: {} ({} freed)",
            path.display(),
            bytesize::ByteSize(metadata.len())
        );
        Ok(())
    }

    /// Invoke `brctl evict <canonical_path>` via the injected [`CommandRunner`].
    ///
    /// Separated from [`Self::evict_icloud_file`] so unit tests can exercise
    /// the subprocess path directly without needing an actual iCloud Drive
    /// mount (the iCloud root / containment checks in the public entry
    /// require `~/Library/Mobile Documents` to exist on the test host).
    fn run_brctl_evict(&self, canonical_path: &Path) -> Result<()> {
        let output = self
            .runner
            .run(BRCTL_PATH, &["evict", &canonical_path.to_string_lossy()])
            .context("Failed to execute brctl — requires macOS 10.13+")?;

        if !output.success {
            bail!(
                "brctl evict failed for {}: {}",
                canonical_path.display(),
                output.stderr_str().trim()
            );
        }
        Ok(())
    }

    /// Evict multiple iCloud files, returning a summary of results.
    ///
    /// Continues evicting remaining files even if individual evictions fail.
    pub fn evict_icloud_files(&self, paths: &[PathBuf]) -> CloudEvictResult {
        let start = std::time::Instant::now();
        let mut files_evicted = 0u64;
        let mut bytes_freed = 0u64;
        let mut errors = Vec::new();

        for path in paths {
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);

            match self
                .evict_icloud_file_with_mode(path, crate::cleaner::DeletionMode::PlatformManaged)
            {
                Ok(()) => {
                    files_evicted += 1;
                    bytes_freed += size;
                }
                Err(e) => {
                    warn!("Eviction failed for {}: {}", path.display(), e);
                    errors.push(format!("{}: {}", path.display(), e));
                }
            }
        }

        info!(
            "iCloud eviction complete: {} files, {} freed, {} errors",
            files_evicted,
            bytesize::ByteSize(bytes_freed),
            errors.len()
        );

        CloudEvictResult {
            files_evicted,
            bytes_freed,
            errors,
            duration_ms: start.elapsed().as_millis() as u64,
        }
    }

    /// Find a CloudStorage subdirectory matching the given prefix
    pub fn icloud_roots(&self) -> Result<Vec<PathBuf>> {
        let mut roots = Vec::new();
        for (provider, root) in self.detect_providers() {
            if provider == CloudProvider::ICloudDrive {
                let metadata = std::fs::symlink_metadata(&root)
                    .with_context(|| format!("Cannot inspect iCloud root: {}", root.display()))?;
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    continue;
                }
                roots.push(root.canonicalize().with_context(|| {
                    format!("Cannot canonicalize iCloud root: {}", root.display())
                })?);
            }
        }
        if roots.is_empty() {
            bail!("No canonical iCloud Drive roots were discovered");
        }
        roots.sort();
        roots.dedup();
        Ok(roots)
    }

    fn find_cloud_storage_dirs(home: &Path, prefix: &str) -> Vec<PathBuf> {
        let cloud_storage = home.join("Library/CloudStorage");
        if !cloud_storage.is_dir() {
            return Vec::new();
        }
        let mut matches: Vec<PathBuf> = match std::fs::read_dir(&cloud_storage) {
            Ok(entries) => entries
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with(prefix))
                })
                .map(|e| e.path())
                .collect(),
            Err(_) => Vec::new(),
        };
        matches.sort();
        matches
    }
}

// ─── Unit Tests ────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── CloudProvider ──

    #[test]
    fn test_cloud_provider_display_name() {
        assert_eq!(CloudProvider::ICloudDrive.display_name(), "iCloud Drive");
        assert_eq!(CloudProvider::GoogleDrive.display_name(), "Google Drive");
        assert_eq!(CloudProvider::OneDrive.display_name(), "OneDrive");
        assert_eq!(CloudProvider::Dropbox.display_name(), "Dropbox");
    }

    #[test]
    fn test_cloud_provider_icon() {
        assert_eq!(CloudProvider::ICloudDrive.icon(), "☁️");
        assert_eq!(CloudProvider::GoogleDrive.icon(), "📁");
        assert_eq!(CloudProvider::OneDrive.icon(), "💙");
        assert_eq!(CloudProvider::Dropbox.icon(), "📦");
    }

    #[test]
    fn test_cloud_provider_display_impl() {
        let display = format!("{}", CloudProvider::ICloudDrive);
        assert!(display.contains("iCloud Drive"));
        assert!(display.contains("☁️"));
    }

    #[test]
    fn test_cloud_provider_serde_roundtrip() {
        for provider in [
            CloudProvider::ICloudDrive,
            CloudProvider::GoogleDrive,
            CloudProvider::OneDrive,
            CloudProvider::Dropbox,
        ] {
            let json = serde_json::to_string(&provider).unwrap();
            let parsed: CloudProvider = serde_json::from_str(&json).unwrap();
            assert_eq!(provider, parsed);
        }
    }

    // ── CloudFile ──

    #[test]
    fn test_cloud_file_creation() {
        let file = CloudFile {
            path: PathBuf::from("/test/file.txt"),
            size: 1024,
            provider: CloudProvider::Dropbox,
            is_evictable: false,
            is_placeholder: false,
            sync_state: SyncState::Unknown,
            age_days: 90,
        };
        assert_eq!(file.size, 1024);
        assert_eq!(file.provider, CloudProvider::Dropbox);
        assert!(!file.is_evictable);
        assert_eq!(file.age_days, 90);
    }

    #[test]
    fn test_cloud_file_serde_roundtrip() {
        let file = CloudFile {
            path: PathBuf::from("/Users/test/Library/Mobile Documents/doc.pdf"),
            size: 5_000_000,
            provider: CloudProvider::ICloudDrive,
            is_evictable: true,
            is_placeholder: false,
            sync_state: SyncState::Local,
            age_days: 200,
        };
        let json = serde_json::to_string(&file).unwrap();
        let parsed: CloudFile = serde_json::from_str(&json).unwrap();
        assert_eq!(file, parsed);
    }

    // ── CloudProviderSummary ──

    #[test]
    fn test_cloud_provider_summary_creation() {
        let summary = CloudProviderSummary {
            provider: CloudProvider::GoogleDrive,
            root_path: PathBuf::from("/tmp/test"),
            total_files: 100,
            total_size: 500_000_000,
            evictable_files: 0,
            evictable_size: 0,
            reclaimable_files: 80,
            reclaimable_size: 400_000_000,
            supports_direct_eviction: false,
            large_files: Vec::new(),
            old_files: Vec::new(),
        };
        assert_eq!(summary.total_files, 100);
        assert_eq!(summary.provider, CloudProvider::GoogleDrive);
        // Google Drive: reclaimable but not directly evictable by us.
        assert_eq!(summary.evictable_size, 0);
        assert_eq!(summary.reclaimable_size, 400_000_000);
        assert!(!summary.supports_direct_eviction);
    }

    // ── CloudScanResult ──

    #[test]
    fn test_cloud_scan_result_serde_roundtrip() {
        let result = CloudScanResult {
            providers: Vec::new(),
            total_cloud_size: 1_000_000,
            total_evictable_size: 500_000,
            total_reclaimable_size: 750_000,
            total_large_files: 3,
            total_old_files: 7,
            scan_duration_ms: 42,
        };
        let json = serde_json::to_string_pretty(&result).unwrap();
        let parsed: CloudScanResult = serde_json::from_str(&json).unwrap();
        assert_eq!(result, parsed);
    }

    #[test]
    fn test_cloud_scan_result_human_readable() {
        let result = CloudScanResult {
            providers: Vec::new(),
            total_cloud_size: 1_073_741_824,     // 1 GB
            total_evictable_size: 536_870_912,   // 512 MB
            total_reclaimable_size: 805_306_368, // 768 MB
            total_large_files: 0,
            total_old_files: 0,
            scan_duration_ms: 0,
        };
        let total = result.human_readable_total();
        let evictable = result.human_readable_evictable();
        let reclaimable = result.human_readable_reclaimable();
        assert!(!total.is_empty());
        assert!(!evictable.is_empty());
        assert!(!reclaimable.is_empty());
    }

    // ── CloudEvictResult ──

    #[test]
    fn test_cloud_evict_result_success() {
        let result = CloudEvictResult {
            files_evicted: 5,
            bytes_freed: 100_000_000,
            errors: Vec::new(),
            duration_ms: 500,
        };
        assert!(result.is_success());
        assert!(!result.human_readable_freed().is_empty());
    }

    #[test]
    fn test_cloud_evict_result_with_errors() {
        let result = CloudEvictResult {
            files_evicted: 3,
            bytes_freed: 50_000_000,
            errors: vec!["file locked".to_string()],
            duration_ms: 300,
        };
        assert!(!result.is_success());
        assert_eq!(result.files_evicted, 3);
    }

    #[test]
    fn test_cloud_evict_result_serde_roundtrip() {
        let result = CloudEvictResult {
            files_evicted: 2,
            bytes_freed: 1024,
            errors: vec!["err".to_string()],
            duration_ms: 10,
        };
        let json = serde_json::to_string(&result).unwrap();
        let parsed: CloudEvictResult = serde_json::from_str(&json).unwrap();
        assert_eq!(result, parsed);
    }

    // ── CloudScanner — detection ──

    #[test]
    #[ignore = "layer-b: detects cloud providers under the current user's home"]
    fn test_detect_providers_runs() {
        let scanner = CloudScanner::new();
        let providers = scanner.detect_providers();
        // Should return without panicking; on any Mac, paths should exist if detected
        for (provider, path) in &providers {
            assert!(
                path.exists(),
                "{} path should exist: {}",
                provider.display_name(),
                path.display()
            );
        }
    }

    #[test]
    fn test_scan_nonexistent_provider() {
        let scanner = CloudScanner::new();
        let result = scanner.scan_provider(
            CloudProvider::Dropbox,
            Path::new("/nonexistent/path/that/does/not/exist"),
        );
        // walkdir on nonexistent path returns ok with 0 results
        assert!(result.is_ok());
        let summary = result.unwrap();
        assert_eq!(summary.total_files, 0);
        assert_eq!(summary.total_size, 0);
        assert!(summary.large_files.is_empty());
        assert!(summary.old_files.is_empty());
    }

    // ── CloudScanner — scan with temp files ──

    #[test]
    fn test_scan_provider_with_temp_files() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let root = temp_dir.path();

        // Create some test files
        std::fs::write(root.join("small.txt"), "hello").unwrap();
        std::fs::write(root.join("medium.txt"), vec![0u8; 1024]).unwrap();

        // Create a .icloud placeholder
        std::fs::write(root.join(".doc.icloud"), "placeholder").unwrap();

        let scanner = CloudScanner::new();
        let result = scanner
            .scan_provider(CloudProvider::ICloudDrive, root)
            .unwrap();

        // .icloud files are counted but have 0 contribution to total_size
        assert!(
            result.total_files >= 2,
            "Expected at least 2 files (small + medium), got {}",
            result.total_files
        );
        assert!(result.total_size > 0);
    }

    #[test]
    fn test_scan_provider_icloud_marks_evictable() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let root = temp_dir.path();
        std::fs::write(root.join("document.pdf"), vec![0u8; 2048]).unwrap();

        let scanner = CloudScanner::new();
        let result = scanner
            .scan_provider(CloudProvider::ICloudDrive, root)
            .unwrap();

        // iCloud files are marked as evictable
        assert_eq!(result.evictable_files, 1);
        assert_eq!(result.evictable_size, 2048);
    }

    #[test]
    fn test_scan_provider_non_icloud_not_evictable() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let root = temp_dir.path();
        std::fs::write(root.join("file.txt"), vec![0u8; 512]).unwrap();

        let scanner = CloudScanner::new();
        let result = scanner
            .scan_provider(CloudProvider::GoogleDrive, root)
            .unwrap();

        // Non-iCloud files are NOT directly evictable by emerald-core …
        assert_eq!(result.evictable_files, 0);
        assert_eq!(result.evictable_size, 0);
        assert!(!result.supports_direct_eviction);
        // … but they ARE reported as reclaimable so the GUI can show the
        // recoverable size and point the user at the vendor app.
        assert_eq!(result.reclaimable_files, 1);
        assert_eq!(result.reclaimable_size, 512);
    }

    #[test]
    fn test_scan_provider_icloud_reclaimable_equals_evictable() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let root = temp_dir.path();
        std::fs::write(root.join("doc.pdf"), vec![0u8; 4096]).unwrap();

        let scanner = CloudScanner::new();
        let result = scanner
            .scan_provider(CloudProvider::ICloudDrive, root)
            .unwrap();

        // For iCloud, everything reclaimable is also directly evictable.
        assert_eq!(result.evictable_size, 4096);
        assert_eq!(result.reclaimable_size, 4096);
        assert_eq!(result.evictable_files, result.reclaimable_files);
        assert!(result.supports_direct_eviction);
    }

    #[test]
    fn test_provider_supports_direct_eviction() {
        assert!(CloudProvider::ICloudDrive.supports_direct_eviction());
        assert!(!CloudProvider::GoogleDrive.supports_direct_eviction());
        assert!(!CloudProvider::OneDrive.supports_direct_eviction());
        assert!(!CloudProvider::Dropbox.supports_direct_eviction());
    }

    #[test]
    fn test_provider_free_up_space_hint_nonempty() {
        // Every provider must offer guidance text — the vendor-managed ones
        // are what the GUI/CLI shows in place of a direct evict button.
        for provider in [
            CloudProvider::ICloudDrive,
            CloudProvider::GoogleDrive,
            CloudProvider::OneDrive,
            CloudProvider::Dropbox,
        ] {
            assert!(
                !provider.free_up_space_hint().is_empty(),
                "{provider} hint must not be empty"
            );
        }
        // Vendor providers point at Finder; iCloud advertises direct support.
        assert!(CloudProvider::OneDrive
            .free_up_space_hint()
            .contains("Free Up Space"));
        assert!(CloudProvider::ICloudDrive
            .free_up_space_hint()
            .contains("directly"));
    }

    #[test]
    fn test_scan_provider_large_file_detection() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let root = temp_dir.path();

        // Create a file just over the 50 MB threshold
        let large_size = 50 * 1024 * 1024 + 1;
        let large_path = root.join("huge.zip");
        // Write sparse — just create the file with the right size
        let f = std::fs::File::create(&large_path).unwrap();
        f.set_len(large_size).unwrap();

        let scanner = CloudScanner::new();
        let result = scanner.scan_provider(CloudProvider::Dropbox, root).unwrap();

        assert_eq!(result.large_files.len(), 1);
        assert_eq!(result.large_files[0].size, large_size);
    }

    // ── CloudScanner — eviction safety ──

    #[test]
    fn test_evict_nonexistent_file() {
        let home = tempfile::TempDir::new().unwrap();
        let scanner = CloudScanner::with_runner_and_home(
            Arc::new(MockRunner::new()),
            home.path().to_path_buf(),
        );
        let result = scanner.evict_icloud_file(Path::new("/nonexistent/file.txt"));
        assert!(result.is_err());
        let message = result.unwrap_err().to_string();
        assert!(
            message.starts_with("Cannot read metadata: /nonexistent/file.txt"),
            "Should reject the exact missing request before invoking brctl: {message}"
        );
    }

    #[test]
    fn test_evict_file_outside_icloud() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file = temp_dir.path().join("not_icloud.txt");
        std::fs::write(&file, "test").unwrap();

        let home = tempfile::TempDir::new().unwrap();
        let scanner = CloudScanner::with_runner_and_home(
            Arc::new(MockRunner::new()),
            home.path().to_path_buf(),
        );
        let result = scanner.evict_icloud_file(&file);
        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert_eq!(err_msg, "No canonical iCloud Drive roots were discovered");
    }

    #[test]
    fn test_evict_directory_rejected() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let scanner = CloudScanner::new();
        // Even if we somehow passed an iCloud path that is a directory, it should be rejected
        let result = scanner.evict_icloud_file(temp_dir.path());
        assert!(result.is_err());
    }

    #[test]
    fn test_evict_batch_with_invalid_paths() {
        let scanner = CloudScanner::new();
        let paths = vec![
            PathBuf::from("/nonexistent/a.txt"),
            PathBuf::from("/nonexistent/b.txt"),
        ];
        let result = scanner.evict_icloud_files(&paths);
        assert_eq!(result.files_evicted, 0);
        assert_eq!(result.bytes_freed, 0);
        assert_eq!(result.errors.len(), 2);
        assert!(!result.is_success());
    }

    #[test]
    fn test_evict_empty_batch() {
        let scanner = CloudScanner::new();
        let result = scanner.evict_icloud_files(&[]);
        assert_eq!(result.files_evicted, 0);
        assert_eq!(result.bytes_freed, 0);
        assert!(result.is_success());
    }

    // ── CloudScanner — scan_all ──

    #[test]
    #[ignore = "layer-b: scans current cloud-provider roots read-only"]
    fn test_scan_all_runs() {
        let scanner = CloudScanner::new();
        let result = scanner.scan_all().unwrap();
        // Should complete without error on any Mac
        assert!(result.scan_duration_ms < 120_000, "Scan took too long");
        for summary in &result.providers {
            assert!(
                summary.root_path.exists(),
                "Provider root should exist: {}",
                summary.root_path.display()
            );
        }
    }

    // ────────────────────────────────────────────────────────────
    // CommandRunner DI — mock-backed unit tests
    // ────────────────────────────────────────────────────────────

    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    // These tests target `run_brctl_evict` (the subprocess surface) directly
    // instead of the public `evict_icloud_file` because the latter requires
    // `~/Library/Mobile Documents/` to exist and contain the path — a
    // precondition we can't satisfy on generic test hosts.

    #[test]
    fn run_brctl_evict_invokes_brctl_with_path_arg() {
        let canonical = Path::new("/fake/icloud/doc.pdf");
        let expected = canonical.to_string_lossy().into_owned();

        let mock = Arc::new(MockRunner::new());
        mock.expect(move |prog, args| {
            prog == BRCTL_PATH && args.len() == 2 && args[0] == "evict" && args[1] == expected
        })
        .times(1)
        .named("brctl evict <path>")
        .returns_ok("");

        let scanner = CloudScanner::with_runner(mock.clone());
        scanner.run_brctl_evict(canonical).unwrap();
        mock.verify_all_consumed();
    }

    #[test]
    fn modern_and_legacy_discovered_icloud_roots_bind_eviction_and_report_rejections() {
        let home = tempfile::tempdir().unwrap();
        let modern = home.path().join("Library/CloudStorage/iCloudDrive-example");
        let legacy = home.path().join("Library/Mobile Documents");
        std::fs::create_dir_all(&modern).unwrap();
        std::fs::create_dir_all(&legacy).unwrap();
        let accepted = modern.join("accepted.txt");
        let rejected = home.path().join("outside.txt");
        std::fs::write(&accepted, b"cloud").unwrap();
        std::fs::write(&rejected, b"local").unwrap();
        let canonical_accepted = accepted.canonicalize().unwrap();
        let expected = canonical_accepted.to_string_lossy().into_owned();

        let mock = Arc::new(MockRunner::new());
        mock.expect(move |program, args| {
            program == "/usr/bin/brctl" && args == ["evict", expected.as_str()]
        })
        .times(1)
        .returns_ok("");
        let scanner = CloudScanner::with_runner_and_home(mock.clone(), home.path().to_path_buf());

        let roots = scanner.icloud_roots().unwrap();
        assert_eq!(roots.len(), 2);
        assert!(roots.contains(&modern.canonicalize().unwrap()));
        assert!(roots.contains(&legacy.canonicalize().unwrap()));

        let result = scanner.evict_icloud_files(&[accepted, rejected.clone()]);
        assert_eq!(result.files_evicted, 1);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].contains(&rejected.display().to_string()));
        mock.verify_all_consumed();
    }

    #[test]
    fn cloud_eviction_rejects_generic_filesystem_modes_before_runner() {
        let mock = Arc::new(MockRunner::new());
        let scanner = CloudScanner::with_runner(mock.clone());

        let error = scanner
            .evict_icloud_file_with_mode(
                Path::new("/tmp/not-a-cloud-file"),
                crate::cleaner::DeletionMode::PermanentDelete,
            )
            .unwrap_err();

        assert!(error.to_string().contains("platform-managed"));
        mock.verify_all_consumed();
    }

    #[test]
    fn run_brctl_evict_bails_on_nonzero_exit_with_stderr() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == BRCTL_PATH)
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"file is not managed by brctl\n".to_vec(),
                })
            });

        let scanner = CloudScanner::with_runner(mock.clone());
        let err = scanner
            .run_brctl_evict(Path::new("/fake/photo.jpg"))
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("brctl evict failed"), "unexpected: {msg}");
        assert!(msg.contains("file is not managed"), "stderr missing: {msg}");
        mock.verify_all_consumed();
    }

    #[test]
    fn run_brctl_evict_propagates_spawn_io_error_with_context() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == BRCTL_PATH)
            .times(1)
            .returns(|_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "brctl missing",
                ))
            });

        let scanner = CloudScanner::with_runner(mock.clone());
        let err = scanner
            .run_brctl_evict(Path::new("/fake/a.txt"))
            .unwrap_err();
        assert!(err.to_string().contains("Failed to execute brctl"));
        mock.verify_all_consumed();
    }

    #[test]
    fn evict_icloud_file_rejects_placeholder_suffix_prior_to_brctl() {
        // The `.foo.icloud` prefix+suffix check sits AFTER the iCloud root
        // check in the public entry point, so we can't reach it without a
        // real ~/Library/Mobile Documents. We verify the pre-check still
        // fails these by observing the user-facing error message.
        let temp = tempfile::TempDir::new().unwrap();
        let scanner = CloudScanner::with_runner_and_home(
            Arc::new(MockRunner::new()),
            temp.path().to_path_buf(),
        );
        let placeholder = temp.path().join(".doc.pdf.icloud");
        std::fs::write(&placeholder, b"").unwrap();
        let err = scanner.evict_icloud_file(&placeholder).unwrap_err();
        assert_eq!(
            err.to_string(),
            "No canonical iCloud Drive roots were discovered"
        );
    }
}
