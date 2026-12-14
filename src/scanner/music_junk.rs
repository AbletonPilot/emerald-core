//! iTunes / Music Junk Scanner
//!
//! Detects recoverable space from Apple Music / iTunes artifacts:
//! - Old iOS device backups (`~/Library/Application Support/MobileSync/Backup/`)
//! - Broken iTunes Library files and temp data
//! - Music cache and failed downloads
//! - Album artwork cache
//! - Podcast cached episodes
//!
//! iOS backups can be enormous (10–50 GB each) and are often forgotten.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};
use walkdir::WalkDir;

use crate::utils::{CommandRunner, SystemCommandRunner};

/// A detected music/iTunes junk item
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MusicJunkItem {
    pub path: PathBuf,
    pub size: u64,
    pub category: MusicJunkCategory,
    /// Optional description (e.g., device name for backups)
    pub detail: Option<String>,
}

/// Categories of music/iTunes junk
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MusicJunkCategory {
    /// iOS device backups (iTunes/Finder)
    IOSBackup,
    /// Album artwork cache
    AlbumArtwork,
    /// Podcast cached episodes
    PodcastCache,
    /// iTunes/Music temporary and cache files
    MusicCache,
    /// Old or broken iTunes library files
    BrokenLibrary,
}

impl MusicJunkCategory {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::IOSBackup => "iOS Device Backups",
            Self::AlbumArtwork => "Album Artwork Cache",
            Self::PodcastCache => "Podcast Cache",
            Self::MusicCache => "Music App Cache",
            Self::BrokenLibrary => "Old iTunes Library Files",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::IOSBackup => "iPhone/iPad backup data from iTunes or Finder",
            Self::AlbumArtwork => "Cached cover art images for albums",
            Self::PodcastCache => "Downloaded podcast episodes stored locally",
            Self::MusicCache => "Temporary cache and download files from Music.app",
            Self::BrokenLibrary => "Legacy or broken iTunes library database files",
        }
    }

    /// Whether this category is safe for automatic cleanup
    pub fn is_safe_auto_clean(&self) -> bool {
        matches!(self, Self::AlbumArtwork | Self::MusicCache)
    }
}

impl fmt::Display for MusicJunkCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Result of a music junk scan
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MusicJunkResult {
    pub items: Vec<MusicJunkItem>,
    pub total_size: u64,
    pub ios_backup_count: usize,
    pub ios_backup_size: u64,
    pub category_breakdown: Vec<(String, u64, usize)>,
}

/// Scanner for iTunes/Music junk
#[derive(Clone)]
pub struct MusicJunkScanner {
    runner: Arc<dyn CommandRunner>,
}

impl fmt::Debug for MusicJunkScanner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MusicJunkScanner")
            // `runner` is a trait object — show only its presence, not contents.
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Default for MusicJunkScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicJunkScanner {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`MusicJunkScanner`] with a caller-supplied [`CommandRunner`].
    ///
    /// Unit tests stage a `MockRunner` here to drive `defaults read` (iOS
    /// backup device-name probe) without shelling out. Production code uses
    /// [`Self::new`] which injects the default [`crate::utils::SystemCommandRunner`].
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    /// Scan for music/iTunes junk
    pub fn scan(&self) -> Result<MusicJunkResult> {
        info!("Starting Music/iTunes Junk scan");

        let home = match crate::home_dir() {
            Some(h) => h,
            None => {
                return Ok(MusicJunkResult {
                    items: Vec::new(),
                    total_size: 0,
                    ios_backup_count: 0,
                    ios_backup_size: 0,
                    category_breakdown: Vec::new(),
                });
            }
        };

        let mut items = Vec::new();

        // 1. iOS device backups (typically the largest)
        let backup_path = home.join("Library/Application Support/MobileSync/Backup");
        self.scan_ios_backups(&backup_path, &mut items);

        // 2. Album artwork cache
        let artwork_path = home.join("Library/Caches/com.apple.Music/artwork");
        self.scan_directory(&artwork_path, MusicJunkCategory::AlbumArtwork, &mut items);

        // Legacy iTunes artwork
        let itunes_artwork = home.join("Library/Caches/com.apple.itunes/artwork");
        self.scan_directory(&itunes_artwork, MusicJunkCategory::AlbumArtwork, &mut items);

        // Album Artwork folder inside Music library
        let music_artwork = home.join("Music/Music/Media.localized/Album Artwork");
        self.scan_directory(&music_artwork, MusicJunkCategory::AlbumArtwork, &mut items);

        // 3. Podcast cache
        let podcast_path =
            home.join("Library/Group Containers/243LU875E5.groups.com.apple.podcasts");
        self.scan_directory(&podcast_path, MusicJunkCategory::PodcastCache, &mut items);

        // Legacy podcast path
        let itunes_podcasts = home.join("Music/Music/Media.localized/Podcasts");
        self.scan_directory(
            &itunes_podcasts,
            MusicJunkCategory::PodcastCache,
            &mut items,
        );

        // 4. Music cache / temp files
        let music_cache = home.join("Library/Caches/com.apple.Music");
        self.scan_directory_filtered(
            &music_cache,
            MusicJunkCategory::MusicCache,
            &mut items,
            |path| !path.to_string_lossy().contains("artwork"),
        );

        let itunes_cache = home.join("Library/Caches/com.apple.itunes");
        self.scan_directory_filtered(
            &itunes_cache,
            MusicJunkCategory::MusicCache,
            &mut items,
            |path| !path.to_string_lossy().contains("artwork"),
        );

        // 5. Old/broken library files
        let music_lib = home.join("Music/Music/Music Library.musiclibrary");
        if music_lib.exists() {
            self.scan_broken_library(&music_lib, &mut items);
        }

        // Legacy iTunes library
        let itunes_lib = home.join("Music/iTunes/iTunes Library.itl");
        if itunes_lib.exists() {
            // Check if it's an old legacy file (Music.app replaced iTunes)
            if let Ok(metadata) = itunes_lib.metadata() {
                items.push(MusicJunkItem {
                    path: itunes_lib,
                    size: metadata.len(),
                    category: MusicJunkCategory::BrokenLibrary,
                    detail: Some("Legacy iTunes Library (replaced by Music.app)".into()),
                });
            }
        }

        // Calculate totals
        let total_size: u64 = items.iter().map(|i| i.size).sum();
        let ios_backup_count = items
            .iter()
            .filter(|i| i.category == MusicJunkCategory::IOSBackup)
            .count();
        let ios_backup_size: u64 = items
            .iter()
            .filter(|i| i.category == MusicJunkCategory::IOSBackup)
            .map(|i| i.size)
            .sum();

        let category_breakdown = self.build_breakdown(&items);

        info!(
            "Music Junk scan complete: {} items, {} total ({} iOS backups: {})",
            items.len(),
            crate::utils::format_bytes(total_size),
            ios_backup_count,
            crate::utils::format_bytes(ios_backup_size),
        );

        Ok(MusicJunkResult {
            items,
            total_size,
            ios_backup_count,
            ios_backup_size,
            category_breakdown,
        })
    }

    /// Scan iOS backup directories
    fn scan_ios_backups(&self, backup_root: &Path, items: &mut Vec<MusicJunkItem>) {
        if !backup_root.exists() {
            debug!("No iOS backup directory: {:?}", backup_root);
            return;
        }

        // Each backup is a subdirectory named by device UUID
        if let Ok(entries) = std::fs::read_dir(backup_root) {
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }

                // Calculate total size of backup
                let size = Self::dir_size(&path);
                let device_name = self.read_backup_device_name(&path);

                items.push(MusicJunkItem {
                    path,
                    size,
                    category: MusicJunkCategory::IOSBackup,
                    detail: device_name,
                });
            }
        }
    }

    /// Try to read device name from backup Info.plist
    fn read_backup_device_name(&self, backup_dir: &Path) -> Option<String> {
        let info_plist = backup_dir.join("Info.plist");
        if !info_plist.exists() {
            return None;
        }

        // Simple heuristic: read the plist and look for Device Name
        if let Ok(output) = self.runner.run(
            "defaults",
            &["read", &info_plist.to_string_lossy(), "Device Name"],
        ) {
            if output.success {
                let name = output.stdout_str().trim().to_string();
                if !name.is_empty() {
                    return Some(name);
                }
            }
        }

        None
    }

    /// Calculate total size of a directory
    fn dir_size(path: &Path) -> u64 {
        crate::utils::calculate_dir_size(path)
    }

    /// Scan a directory for junk files
    fn scan_directory(
        &self,
        path: &Path,
        category: MusicJunkCategory,
        items: &mut Vec<MusicJunkItem>,
    ) {
        if !path.exists() {
            debug!("Path does not exist: {:?}", path);
            return;
        }

        for entry in WalkDir::new(path)
            .follow_links(false)
            .min_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if entry.file_type().is_file() {
                if let Ok(metadata) = entry.metadata() {
                    items.push(MusicJunkItem {
                        path: entry.path().to_path_buf(),
                        size: metadata.len(),
                        category,
                        detail: None,
                    });
                }
            }
        }
    }

    /// Scan a directory with a filter predicate
    fn scan_directory_filtered<F>(
        &self,
        path: &Path,
        category: MusicJunkCategory,
        items: &mut Vec<MusicJunkItem>,
        filter: F,
    ) where
        F: Fn(&Path) -> bool,
    {
        if !path.exists() {
            return;
        }

        for entry in WalkDir::new(path)
            .follow_links(false)
            .min_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if entry.file_type().is_file() && filter(entry.path()) {
                if let Ok(metadata) = entry.metadata() {
                    items.push(MusicJunkItem {
                        path: entry.path().to_path_buf(),
                        size: metadata.len(),
                        category,
                        detail: None,
                    });
                }
            }
        }
    }

    /// Scan for broken/orphaned library files
    fn scan_broken_library(&self, lib_path: &Path, items: &mut Vec<MusicJunkItem>) {
        // Check for .tmp, .old, .bak library files alongside the main library
        if let Some(parent) = lib_path.parent() {
            if let Ok(entries) = std::fs::read_dir(parent) {
                for entry in entries.filter_map(|e| e.ok()) {
                    let path = entry.path();
                    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                        if matches!(ext, "tmp" | "old" | "bak") {
                            if let Ok(metadata) = path.metadata() {
                                let ext_str = ext.to_string();
                                items.push(MusicJunkItem {
                                    path,
                                    size: metadata.len(),
                                    category: MusicJunkCategory::BrokenLibrary,
                                    detail: Some(format!("Stale .{ext_str} library file")),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    /// Build per-category size/count breakdown
    fn build_breakdown(&self, items: &[MusicJunkItem]) -> Vec<(String, u64, usize)> {
        use std::collections::HashMap;
        let mut map: HashMap<&str, (u64, usize)> = HashMap::new();

        for item in items {
            let entry = map.entry(item.category.display_name()).or_insert((0, 0));
            entry.0 += item.size;
            entry.1 += 1;
        }

        let mut breakdown: Vec<(String, u64, usize)> = map
            .into_iter()
            .map(|(name, (size, count))| (name.to_string(), size, count))
            .collect();
        breakdown.sort_by_key(|b| std::cmp::Reverse(b.1));
        breakdown
    }

    /// Clean music junk files
    ///
    /// iOS backups are only deleted if explicitly included (they contain user data).
    /// Only categories with `is_safe_auto_clean() == true` are auto-cleaned;
    /// iOS backups and podcasts require explicit opt-in.
    pub fn clean(
        &self,
        items: &[MusicJunkItem],
        dry_run: bool,
        _include_backups: bool,
    ) -> Result<u64> {
        let mut freed = 0u64;
        let cleaner = crate::cleaner::Cleaner::new();

        for item in items {
            if !item.category.is_safe_auto_clean() {
                debug!("Skipping reviewed-only music data: {:?}", item.path);
                continue;
            }

            if dry_run {
                info!(
                    "[DRY RUN] Would delete: {:?} ({})",
                    item.path,
                    crate::utils::format_bytes(item.size)
                );
                freed += item.size;
            } else {
                let mode =
                    crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::MusicJunk)
                        .default_mode;
                match cleaner.delete_file(&item.path, mode) {
                    Ok(()) => {
                        freed += item.size;
                        debug!("Deleted: {:?}", item.path);
                    }
                    Err(e) => warn!("Failed to delete {:?}: {}", item.path, e),
                }
            }
        }

        info!(
            "Music junk cleanup: freed {}",
            crate::utils::format_bytes(freed)
        );
        Ok(freed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_music_junk_category_display() {
        assert_eq!(
            MusicJunkCategory::IOSBackup.display_name(),
            "iOS Device Backups"
        );
        assert_eq!(
            MusicJunkCategory::AlbumArtwork.display_name(),
            "Album Artwork Cache"
        );
        assert_eq!(
            MusicJunkCategory::PodcastCache.display_name(),
            "Podcast Cache"
        );
        assert_eq!(
            MusicJunkCategory::MusicCache.display_name(),
            "Music App Cache"
        );
        assert_eq!(
            MusicJunkCategory::BrokenLibrary.display_name(),
            "Old iTunes Library Files"
        );
    }

    #[test]
    fn test_music_junk_category_description() {
        let categories = [
            MusicJunkCategory::IOSBackup,
            MusicJunkCategory::AlbumArtwork,
            MusicJunkCategory::PodcastCache,
            MusicJunkCategory::MusicCache,
            MusicJunkCategory::BrokenLibrary,
        ];
        for cat in &categories {
            assert!(!cat.description().is_empty());
        }
    }

    #[test]
    fn test_music_junk_safe_auto_clean() {
        assert!(!MusicJunkCategory::IOSBackup.is_safe_auto_clean());
        assert!(MusicJunkCategory::AlbumArtwork.is_safe_auto_clean());
        assert!(!MusicJunkCategory::PodcastCache.is_safe_auto_clean());
        assert!(MusicJunkCategory::MusicCache.is_safe_auto_clean());
        assert!(!MusicJunkCategory::BrokenLibrary.is_safe_auto_clean());
    }

    #[test]
    fn test_music_junk_scanner_creation() {
        let scanner = MusicJunkScanner::new();
        let default = MusicJunkScanner::default();
        let _ = scanner;
        let _ = default;
    }

    #[test]
    fn test_music_junk_scan_runs() {
        let scanner = MusicJunkScanner::new();
        let result = scanner.scan().unwrap();
        // Verify consistency
        assert_eq!(
            result.total_size,
            result.items.iter().map(|i| i.size).sum::<u64>()
        );
    }

    #[test]
    fn test_music_junk_clean_dry_run() {
        let items = vec![
            MusicJunkItem {
                path: PathBuf::from("/tmp/nonexistent_music_test.tmp"),
                size: 2048,
                category: MusicJunkCategory::MusicCache,
                detail: None,
            },
            MusicJunkItem {
                path: PathBuf::from("/tmp/nonexistent_backup_test"),
                size: 50_000_000,
                category: MusicJunkCategory::IOSBackup,
                detail: Some("iPhone".into()),
            },
        ];
        let scanner = MusicJunkScanner::new();

        // Without backups: only cache item counted
        let freed = scanner.clean(&items, true, false).unwrap();
        assert_eq!(freed, 2048);

        // The legacy flag cannot widen permanent deletion beyond derived caches.
        let freed_all = scanner.clean(&items, true, true).unwrap();
        assert_eq!(freed_all, 2048);
    }

    #[test]
    fn test_music_junk_breakdown() {
        let scanner = MusicJunkScanner::new();
        let items = vec![
            MusicJunkItem {
                path: PathBuf::from("/a"),
                size: 1_000_000,
                category: MusicJunkCategory::IOSBackup,
                detail: None,
            },
            MusicJunkItem {
                path: PathBuf::from("/b"),
                size: 500,
                category: MusicJunkCategory::AlbumArtwork,
                detail: None,
            },
        ];
        let breakdown = scanner.build_breakdown(&items);
        assert_eq!(breakdown.len(), 2);
        assert_eq!(breakdown[0].0, "iOS Device Backups");
        assert_eq!(breakdown[0].1, 1_000_000);
    }

    #[test]
    fn test_music_junk_serde_roundtrip() {
        let result = MusicJunkResult {
            items: vec![MusicJunkItem {
                path: PathBuf::from("/test/music.cache"),
                size: 8192,
                category: MusicJunkCategory::MusicCache,
                detail: None,
            }],
            total_size: 8192,
            ios_backup_count: 0,
            ios_backup_size: 0,
            category_breakdown: vec![("Music App Cache".into(), 8192, 1)],
        };
        let json = serde_json::to_string(&result).unwrap();
        let deserialized: MusicJunkResult = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.total_size, 8192);
        assert_eq!(deserialized.ios_backup_count, 0);
    }

    #[test]
    fn test_dir_size_nonexistent() {
        let size = MusicJunkScanner::dir_size(Path::new("/nonexistent_dir_test_xyz"));
        assert_eq!(size, 0);
    }

    #[test]
    fn test_music_junk_category_display_trait() {
        assert_eq!(
            format!("{}", MusicJunkCategory::IOSBackup),
            "iOS Device Backups"
        );
        assert_eq!(
            format!("{}", MusicJunkCategory::PodcastCache),
            "Podcast Cache"
        );
        assert_eq!(
            format!("{}", MusicJunkCategory::MusicCache),
            "Music App Cache"
        );
    }

    // ────────────────────────────────────────────────────────────
    // CommandRunner DI — mock-backed unit tests
    // ────────────────────────────────────────────────────────────

    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    fn backup_dir_with_info_plist() -> tempfile::TempDir {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("Info.plist"),
            b"<?xml version=\"1.0\"?><plist></plist>",
        )
        .unwrap();
        dir
    }

    #[test]
    fn read_backup_device_name_returns_trimmed_name_on_defaults_success() {
        let dir = backup_dir_with_info_plist();
        let plist_path = dir.path().join("Info.plist").to_string_lossy().into_owned();

        let mock = Arc::new(MockRunner::new());
        mock.expect(move |prog, args| {
            prog == "defaults"
                && args.len() == 3
                && args[0] == "read"
                && args[1] == plist_path
                && args[2] == "Device Name"
        })
        .times(1)
        .named("defaults read Info.plist 'Device Name'")
        .returns_ok("  Junmo's iPhone  \n");

        let scanner = MusicJunkScanner::with_runner(mock.clone());
        let name = scanner.read_backup_device_name(dir.path());
        assert_eq!(name.as_deref(), Some("Junmo's iPhone"));
        mock.verify_all_consumed();
    }

    #[test]
    fn read_backup_device_name_none_when_info_plist_missing() {
        // Directory exists but Info.plist does not — early return, runner must not fire.
        let dir = tempfile::TempDir::new().unwrap();
        let mock = Arc::new(MockRunner::new());
        let scanner = MusicJunkScanner::with_runner(mock.clone());
        assert!(scanner.read_backup_device_name(dir.path()).is_none());
        mock.verify_all_consumed();
    }

    #[test]
    fn read_backup_device_name_none_on_defaults_failure() {
        let dir = backup_dir_with_info_plist();
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == "defaults")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"The domain/default pair does not exist".to_vec(),
                })
            });

        let scanner = MusicJunkScanner::with_runner(mock.clone());
        assert!(scanner.read_backup_device_name(dir.path()).is_none());
        mock.verify_all_consumed();
    }

    #[test]
    fn read_backup_device_name_none_when_stdout_is_empty_after_trim() {
        let dir = backup_dir_with_info_plist();
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == "defaults")
            .times(1)
            .returns_ok("   \n\n");

        let scanner = MusicJunkScanner::with_runner(mock.clone());
        assert!(scanner.read_backup_device_name(dir.path()).is_none());
        mock.verify_all_consumed();
    }
}
