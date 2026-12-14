//! Privacy-traces scanner — recent-activity metadata and chat-app caches.
//!
//! Complements the browser-focused [`crate::privacy`] module with the
//! *non-browser* traces that reveal what you've been doing on the Mac:
//!
//! 1. **Recent Items** — the macOS shared file lists under
//!    `~/Library/Application Support/com.apple.sharedfilelist/` that back the
//!    "Recent" menus (Recent Documents/Applications/Servers and each app's own
//!    recent-documents list). Tiny (1–10 KB) metadata blobs that macOS rebuilds
//!    on demand. Only `Recent*` lists are touched — the sibling `Favorite*`
//!    lists back the Finder sidebar favorites and are *user data*, so they are
//!    deliberately excluded.
//! 2. **Messages Cache** — `~/Library/Messages/Caches/`, the regenerable
//!    attachment-preview thumbnails. The chat database (`chat.db*`) and the
//!    `Attachments/` directory are irreplaceable and are **never** scanned.
//! 3. **App Caches** — the Electron caches (`Cache`, `Code Cache`, `GPUCache`,
//!    `Dawn*Cache`) of chat apps (Slack, Discord). Compiled-bytecode / GPU
//!    caches that rebuild on the next launch.
//!
//! Everything routes through [`crate::cleaner::Cleaner`] using the typed
//! permanent privacy policy. Wi-Fi known-networks history is *not*
//! covered: it lives in a root-owned system plist with no user-home equivalent,
//! and the scanner must never require sudo/TCC to operate.
//!
//! Like the other scanners, an absent or unreadable root yields an empty result
//! rather than an error.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

/// A category of privacy trace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrivacyTraceCategory {
    /// macOS recent-documents / recent-applications shared file lists.
    RecentItems,
    /// Messages.app regenerable preview caches (never the chat database).
    MessagesCache,
    /// Electron chat-app caches (Slack, Discord).
    AppCaches,
}

impl PrivacyTraceCategory {
    /// Stable identifier used across the FFI boundary and for localization.
    pub fn id(self) -> &'static str {
        match self {
            Self::RecentItems => "recent_items",
            Self::MessagesCache => "messages_cache",
            Self::AppCaches => "app_caches",
        }
    }
}

/// A single removable privacy-trace artifact (a file or a directory tree).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyTraceItem {
    pub category: PrivacyTraceCategory,
    /// Absolute path to the artifact.
    pub path: PathBuf,
    /// Bytes the artifact occupies (what removal reclaims).
    pub size: u64,
    /// Human-readable label, e.g. "Recent Documents" or "Slack · Code Cache".
    pub label: String,
}

/// Per-category rollup of trace items, largest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyTraceCategorySummary {
    pub category: PrivacyTraceCategory,
    pub items: Vec<PrivacyTraceItem>,
    pub total_size: u64,
}

/// Result of a privacy-traces scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyTraceResult {
    /// One summary per non-empty category.
    pub categories: Vec<PrivacyTraceCategorySummary>,
    /// Total reclaimable bytes across all categories.
    pub total_size: u64,
}

/// Cache subdirectory names that Electron apps regenerate on launch.
const APP_CACHE_DIRS: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
];

/// Chat apps to scan: (`Application Support` directory name, display label).
const CHAT_APPS: &[(&str, &str)] = &[("Slack", "Slack"), ("discord", "Discord")];

/// Scanner for non-browser privacy traces.
#[derive(Debug, Clone, Default)]
pub struct PrivacyTracesScanner;

impl PrivacyTracesScanner {
    pub fn new() -> Self {
        Self
    }

    /// Scan the current user's home for privacy traces.
    ///
    /// Returns an empty result (not an error) when the home directory cannot be
    /// resolved.
    pub fn scan(&self) -> Result<PrivacyTraceResult> {
        info!("Scanning for privacy traces");
        let Some(home) = crate::home_dir() else {
            return Ok(PrivacyTraceResult {
                categories: Vec::new(),
                total_size: 0,
            });
        };
        Ok(self.scan_in(&home))
    }

    /// Testable core: scan the given home directory. Each category is collected
    /// independently; empty categories are omitted.
    pub fn scan_in(&self, home: &Path) -> PrivacyTraceResult {
        let categories: Vec<PrivacyTraceCategorySummary> = [
            Self::scan_recent_items(home),
            Self::scan_messages_cache(home),
            Self::scan_app_caches(home),
        ]
        .into_iter()
        .filter(|c| !c.items.is_empty())
        .collect();

        let total_size = categories.iter().map(|c| c.total_size).sum();

        info!(
            "Privacy-traces scan complete: {} categor(ies), {}",
            categories.len(),
            crate::utils::format_bytes(total_size)
        );

        PrivacyTraceResult {
            categories,
            total_size,
        }
    }

    /// Collect the macOS "Recent" shared file lists, excluding `Favorite*`
    /// lists (which back the Finder sidebar and are user data).
    fn scan_recent_items(home: &Path) -> PrivacyTraceCategorySummary {
        let root = home.join("Library/Application Support/com.apple.sharedfilelist");
        let mut items = Vec::new();

        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };

                if path.is_dir() {
                    // The per-app recent-documents lists live in a directory
                    // whose name contains "Recent" (ApplicationRecentDocuments).
                    // Its children are bundle-id-named `.sfl*` files that do not
                    // themselves contain "Recent", so include the whole dir.
                    if contains_recent(name) {
                        Self::collect_sfl_dir(&path, &mut items);
                    }
                } else if is_sfl(name) && contains_recent(name) {
                    Self::push_file(&mut items, PrivacyTraceCategory::RecentItems, &path);
                }
            }
        }

        finish(PrivacyTraceCategory::RecentItems, items)
    }

    /// Push every `.sfl*` file directly inside `dir` as a Recent Items entry.
    fn collect_sfl_dir(dir: &Path, items: &mut Vec<PrivacyTraceItem>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                if path.is_file() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if is_sfl(name) {
                            Self::push_file(items, PrivacyTraceCategory::RecentItems, &path);
                        }
                    }
                }
            }
        }
    }

    /// Collect Messages.app's regenerable preview cache. Strictly the `Caches`
    /// directory — the chat database and attachments are never touched.
    fn scan_messages_cache(home: &Path) -> PrivacyTraceCategorySummary {
        let mut items = Vec::new();
        let cache = home.join("Library/Messages/Caches");
        Self::push_dir(
            &mut items,
            PrivacyTraceCategory::MessagesCache,
            &cache,
            "Messages Previews",
        );
        finish(PrivacyTraceCategory::MessagesCache, items)
    }

    /// Collect the Electron caches of chat apps (Slack, Discord).
    fn scan_app_caches(home: &Path) -> PrivacyTraceCategorySummary {
        let support = home.join("Library/Application Support");
        let mut items = Vec::new();

        for (dir_name, app_label) in CHAT_APPS {
            let app_root = support.join(dir_name);
            if !app_root.is_dir() {
                continue;
            }
            for cache in APP_CACHE_DIRS {
                let path = app_root.join(cache);
                let label = format!("{app_label} · {cache}");
                Self::push_dir(&mut items, PrivacyTraceCategory::AppCaches, &path, &label);
            }
        }

        finish(PrivacyTraceCategory::AppCaches, items)
    }

    /// Push a single file as a trace item if it exists and is non-empty,
    /// labelling it from its name.
    fn push_file(items: &mut Vec<PrivacyTraceItem>, category: PrivacyTraceCategory, path: &Path) {
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        let size = meta.len();
        if size == 0 {
            return;
        }
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .map_or_else(|| "Recent Items".to_string(), humanize_sfl);
        items.push(PrivacyTraceItem {
            category,
            path: path.to_path_buf(),
            size,
            label,
        });
    }

    /// Push a directory tree as a trace item if it exists and is non-empty.
    fn push_dir(
        items: &mut Vec<PrivacyTraceItem>,
        category: PrivacyTraceCategory,
        path: &Path,
        label: &str,
    ) {
        if !path.is_dir() {
            return;
        }
        let size = crate::utils::calculate_dir_size(path);
        if size == 0 {
            return;
        }
        items.push(PrivacyTraceItem {
            category,
            path: path.to_path_buf(),
            size,
            label: label.to_string(),
        });
    }

    /// Permanently delete the given trace items, returning the bytes reclaimed.
    ///
    /// Deletion routes through [`crate::cleaner::Cleaner`]. `dry_run` reports
    /// the would-be total without touching
    /// anything.
    pub fn clean(&self, items: &[PrivacyTraceItem], dry_run: bool) -> Result<u64> {
        let mut freed = 0u64;
        let cleaner = crate::cleaner::Cleaner::new();

        for item in items {
            if dry_run {
                info!(
                    "[DRY RUN] Would permanently delete {:?} ({})",
                    item.path,
                    crate::utils::format_bytes(item.size)
                );
                freed += item.size;
                continue;
            }

            let mode =
                crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::PrivacyTraces)
                    .default_mode;
            match cleaner.delete_file(&item.path, mode) {
                Ok(()) => {
                    freed += item.size;
                    debug!("Deleted privacy trace: {:?}", item.path);
                }
                Err(e) => warn!("Failed to remove {:?}: {}", item.path, e),
            }
        }

        info!(
            "Privacy-traces cleanup: freed {}",
            crate::utils::format_bytes(freed)
        );
        Ok(freed)
    }
}

/// Sort `items` largest-first and roll them up into a category summary.
fn finish(
    category: PrivacyTraceCategory,
    mut items: Vec<PrivacyTraceItem>,
) -> PrivacyTraceCategorySummary {
    items.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    let total_size = items.iter().map(|i| i.size).sum();
    PrivacyTraceCategorySummary {
        category,
        items,
        total_size,
    }
}

/// Whether `name` is a shared-file-list file (`.sfl`, `.sfl2`, `.sfl3`).
fn is_sfl(name: &str) -> bool {
    name.ends_with(".sfl") || name.ends_with(".sfl2") || name.ends_with(".sfl3")
}

/// Case-insensitive "contains Recent" test used to keep `Recent*` lists and
/// reject `Favorite*` / `Project*` / `iCloud*` lists.
fn contains_recent(name: &str) -> bool {
    name.to_ascii_lowercase().contains("recent")
}

/// Turn an `.sfl*` filename into a friendly label.
///
/// `com.apple.LSSharedFileList.RecentDocuments.sfl3` → "Recent Documents";
/// a per-app `com.apple.TextEdit.sfl3` → "TextEdit".
fn humanize_sfl(filename: &str) -> String {
    // Strip a trailing `.sfl`, `.sfl2`, or `.sfl3`.
    let stem = filename
        .strip_suffix(".sfl3")
        .or_else(|| filename.strip_suffix(".sfl2"))
        .or_else(|| filename.strip_suffix(".sfl"))
        .unwrap_or(filename);

    if let Some(rest) = stem.strip_prefix("com.apple.LSSharedFileList.") {
        return split_camel_case(rest);
    }
    // Otherwise it is a bundle id (per-app recent docs): keep the last segment.
    let last = stem.rsplit('.').next().unwrap_or(stem);
    split_camel_case(last)
}

/// Insert spaces before interior capital letters: "RecentDocuments" →
/// "Recent Documents".
fn split_camel_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (i, ch) in s.char_indices() {
        if i > 0 && ch.is_ascii_uppercase() {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Stage a file with `bytes` of content, creating parents as needed.
    fn stage_file(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0u8; bytes]).unwrap();
    }

    fn category(
        result: &PrivacyTraceResult,
        cat: PrivacyTraceCategory,
    ) -> Option<&PrivacyTraceCategorySummary> {
        result.categories.iter().find(|c| c.category == cat)
    }

    #[test]
    fn missing_home_yields_empty() {
        let result = PrivacyTracesScanner::new().scan_in(Path::new("/nonexistent/home"));
        assert!(result.categories.is_empty());
        assert_eq!(result.total_size, 0);
    }

    #[test]
    fn collects_recent_lists_but_excludes_favorites() {
        let home = tempfile::TempDir::new().unwrap();
        let sfl = home
            .path()
            .join("Library/Application Support/com.apple.sharedfilelist");
        stage_file(
            &sfl.join("com.apple.LSSharedFileList.RecentDocuments.sfl3"),
            300,
        );
        stage_file(
            &sfl.join("com.apple.LSSharedFileList.RecentApplications.sfl3"),
            200,
        );
        // Favorites back the Finder sidebar — must be excluded.
        stage_file(
            &sfl.join("com.apple.LSSharedFileList.FavoriteItems.sfl3"),
            500,
        );
        // Per-app recent documents (bundle-id filename, no "Recent" in it).
        stage_file(
            &sfl.join(
                "com.apple.LSSharedFileList.ApplicationRecentDocuments/com.apple.TextEdit.sfl3",
            ),
            100,
        );

        let result = PrivacyTracesScanner::new().scan_in(home.path());
        let recent = category(&result, PrivacyTraceCategory::RecentItems).expect("recent category");

        let names: Vec<&str> = recent.items.iter().map(|i| i.label.as_str()).collect();
        assert!(names.contains(&"Recent Documents"), "got {names:?}");
        assert!(names.contains(&"Recent Applications"), "got {names:?}");
        assert!(
            recent
                .items
                .iter()
                .any(|i| i.path.ends_with("com.apple.TextEdit.sfl3")),
            "per-app recent docs included"
        );
        assert!(
            !recent
                .items
                .iter()
                .any(|i| i.path.to_string_lossy().contains("FavoriteItems")),
            "favorites must be excluded"
        );
        // 300 + 200 + 100 (favorites' 500 excluded).
        assert_eq!(recent.total_size, 600);
    }

    #[test]
    fn messages_cache_collected_but_never_db_or_attachments() {
        let home = tempfile::TempDir::new().unwrap();
        let messages = home.path().join("Library/Messages");
        stage_file(&messages.join("Caches/preview-1.ktx"), 4096);
        // These must never be collected.
        stage_file(&messages.join("chat.db"), 8192);
        stage_file(&messages.join("chat.db-wal"), 1024);
        stage_file(&messages.join("Attachments/aa/file.jpg"), 2048);

        let result = PrivacyTracesScanner::new().scan_in(home.path());
        let cache = category(&result, PrivacyTraceCategory::MessagesCache)
            .expect("messages cache category");

        assert_eq!(cache.total_size, 4096, "only the Caches dir counts");
        assert!(
            cache
                .items
                .iter()
                .all(|i| i.path.to_string_lossy().contains("/Caches")),
            "only Caches paths"
        );
        assert!(
            !result.categories.iter().any(|c| c.items.iter().any(|i| i
                .path
                .to_string_lossy()
                .contains("chat.db")
                || i.path.to_string_lossy().contains("/Attachments/"))),
            "chat.db and Attachments must never be scanned"
        );
    }

    #[test]
    fn collects_chat_app_caches() {
        let home = tempfile::TempDir::new().unwrap();
        let support = home.path().join("Library/Application Support");
        stage_file(&support.join("Slack/Code Cache/data_0"), 5000);
        stage_file(&support.join("Slack/GPUCache/data_1"), 1500);
        stage_file(&support.join("discord/Cache/blob"), 700);

        let result = PrivacyTracesScanner::new().scan_in(home.path());
        let app = category(&result, PrivacyTraceCategory::AppCaches).expect("app caches category");

        let labels: Vec<&str> = app.items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"Slack · Code Cache"), "got {labels:?}");
        assert!(labels.contains(&"Slack · GPUCache"), "got {labels:?}");
        assert!(labels.contains(&"Discord · Cache"), "got {labels:?}");
        assert_eq!(app.total_size, 7200);
        // Largest first.
        assert_eq!(app.items[0].label, "Slack · Code Cache");
    }

    #[test]
    fn total_size_is_sum_of_categories() {
        let home = tempfile::TempDir::new().unwrap();
        let sfl = home
            .path()
            .join("Library/Application Support/com.apple.sharedfilelist");
        stage_file(
            &sfl.join("com.apple.LSSharedFileList.RecentDocuments.sfl3"),
            300,
        );
        stage_file(
            &home.path().join("Library/Messages/Caches/preview.ktx"),
            4096,
        );
        stage_file(
            &home
                .path()
                .join("Library/Application Support/discord/GPUCache/x"),
            600,
        );

        let result = PrivacyTracesScanner::new().scan_in(home.path());
        assert_eq!(result.categories.len(), 3);
        assert_eq!(
            result.total_size,
            result.categories.iter().map(|c| c.total_size).sum::<u64>()
        );
        assert_eq!(result.total_size, 4996);
    }

    #[test]
    fn empty_cache_dirs_are_skipped() {
        let home = tempfile::TempDir::new().unwrap();
        // An empty Cache directory contributes nothing.
        fs::create_dir_all(
            home.path()
                .join("Library/Application Support/Slack/Code Cache"),
        )
        .unwrap();

        let result = PrivacyTracesScanner::new().scan_in(home.path());
        assert!(result.categories.is_empty(), "empty caches yield no items");
    }

    #[test]
    fn clean_dry_run_reports_total_without_deleting() {
        let home = tempfile::TempDir::new().unwrap();
        let cache = home
            .path()
            .join("Library/Application Support/Slack/Code Cache/data_0");
        stage_file(&cache, 4096);

        let result = PrivacyTracesScanner::new().scan_in(home.path());
        let items: Vec<PrivacyTraceItem> = result
            .categories
            .iter()
            .flat_map(|c| c.items.clone())
            .collect();

        let freed = PrivacyTracesScanner::new().clean(&items, true).unwrap();

        assert_eq!(freed, result.total_size);
        assert!(cache.exists(), "dry-run must not delete");
    }

    #[test]
    fn humanize_sfl_labels() {
        assert_eq!(
            humanize_sfl("com.apple.LSSharedFileList.RecentDocuments.sfl3"),
            "Recent Documents"
        );
        assert_eq!(
            humanize_sfl("com.apple.LSSharedFileList.RecentApplications.sfl2"),
            "Recent Applications"
        );
        assert_eq!(humanize_sfl("com.apple.TextEdit.sfl3"), "Text Edit");
    }
}
