//! Developer Junk Scanner
//!
//! A single unified view of reclaimable developer tool caches — the
//! CleanMyMac "Dev Junk" parity feature. These are central, globally-shared
//! caches that every listed tool regenerates automatically on next use, so
//! reclaiming them is safe and high-value (they routinely reach tens of GB):
//!
//! - Xcode: DerivedData, device-support symbol caches
//! - iOS Simulator: CoreSimulator caches
//! - CocoaPods / Swift Package Manager
//! - Node: npm, yarn, pnpm, bun
//! - Rust (cargo registry), Go (build + module cache), Gradle
//! - JetBrains IDEs (IntelliJ/CLion/PyCharm/... shared index+cache dir)
//!
//! Scope (Phase 1): only *central* caches under the home directory. Two
//! deliberately-excluded classes:
//!   1. **Project-embedded junk** (`target/`, `.venv`, `__pycache__`,
//!      in-project `node_modules`) — these live inside working trees and
//!      need active-project protection; `JunkDetector` already guards
//!      in-project `node_modules`, and a project-tree walk is future work.
//!   2. **Docker** — Docker stores everything in one sparse disk image;
//!      deleting files there corrupts every container/image. The correct
//!      reclaim path is `docker system prune`, not file deletion, so it is
//!      intentionally not handled here.
//!
//! Items are **directory-level aggregates** (one entry per existing cache
//! location with its total size) rather than per-file, which is both faster
//! and matches how the feature is presented.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info};

/// A detected developer-cache location and its total reclaimable size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevJunkItem {
    /// Absolute path to the cache directory.
    pub path: PathBuf,
    /// Total bytes occupied by the directory tree.
    pub size: u64,
    /// Which developer tool this cache belongs to.
    pub category: DevJunkCategory,
    /// Human-readable hint shown alongside the entry.
    pub detail: Option<String>,
}

/// Developer tool whose cache was found. Each variant maps to one or more
/// well-known cache locations relative to the home directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DevJunkCategory {
    /// Xcode DerivedData (build products, indexes).
    XcodeDerivedData,
    /// Xcode device-support symbol caches (iOS/watchOS/tvOS).
    XcodeDeviceSupport,
    /// iOS Simulator runtime caches.
    CoreSimulatorCache,
    /// CocoaPods downloaded specs and pods cache.
    CocoaPods,
    /// Swift Package Manager resolved-dependency cache.
    SwiftPm,
    /// npm content-addressable cache.
    NpmCache,
    /// Yarn global cache.
    YarnCache,
    /// pnpm content-addressable store.
    PnpmStore,
    /// Bun install cache.
    BunCache,
    /// Cargo downloaded-crate cache.
    CargoRegistry,
    /// Go build cache.
    GoBuildCache,
    /// Go downloaded-module cache.
    GoModCache,
    /// Gradle downloaded-dependency cache.
    GradleCache,
    /// JetBrains IDE caches (indexes, compile caches — shared dir for all
    /// JetBrains IDEs; rebuilt on next IDE launch).
    JetBrainsCache,
    // Library-resident global caches from Purge's DevScanner (MIT, commit 7ef6695).
    /// Xcode's own caches.
    XcodeCaches,
    /// Downloaded Apple documentation.
    XcodeDocumentationCache,
    /// Simulator clones Xcode makes for parallel tests.
    XcodeTestDevices,
    /// Homebrew downloads.
    HomebrewCache,
    /// Deno module cache (DENO_DIR).
    DenoCache,
    /// VS Code caches (never its User settings).
    VsCodeCache,
    /// Cursor caches.
    CursorCache,
    /// Zed cache (never its workspace database).
    ZedCache,
    /// Browsers Playwright downloaded for tests.
    PlaywrightBrowsers,
}

impl DevJunkCategory {
    /// All categories, in display order.
    pub const ALL: [DevJunkCategory; 23] = [
        Self::XcodeDerivedData,
        Self::XcodeDeviceSupport,
        Self::CoreSimulatorCache,
        Self::CocoaPods,
        Self::SwiftPm,
        Self::NpmCache,
        Self::YarnCache,
        Self::PnpmStore,
        Self::BunCache,
        Self::CargoRegistry,
        Self::GoBuildCache,
        Self::GoModCache,
        Self::GradleCache,
        Self::JetBrainsCache,
        Self::XcodeCaches,
        Self::XcodeDocumentationCache,
        Self::XcodeTestDevices,
        Self::HomebrewCache,
        Self::DenoCache,
        Self::VsCodeCache,
        Self::CursorCache,
        Self::ZedCache,
        Self::PlaywrightBrowsers,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::XcodeDerivedData => "Xcode Derived Data",
            Self::XcodeDeviceSupport => "Xcode Device Support",
            Self::CoreSimulatorCache => "iOS Simulator Caches",
            Self::CocoaPods => "CocoaPods Cache",
            Self::SwiftPm => "Swift Package Manager Cache",
            Self::NpmCache => "npm Cache",
            Self::YarnCache => "Yarn Cache",
            Self::PnpmStore => "pnpm Store",
            Self::BunCache => "Bun Cache",
            Self::CargoRegistry => "Cargo Registry Cache",
            Self::GoBuildCache => "Go Build Cache",
            Self::GoModCache => "Go Module Cache",
            Self::GradleCache => "Gradle Cache",
            Self::JetBrainsCache => "JetBrains IDE Caches",
            Self::XcodeCaches => "Xcode Caches",
            Self::XcodeDocumentationCache => "Xcode Documentation Cache",
            Self::XcodeTestDevices => "Xcode Test Devices",
            Self::HomebrewCache => "Homebrew Cache",
            Self::DenoCache => "Deno Cache",
            Self::VsCodeCache => "VS Code Cache",
            Self::CursorCache => "Cursor Cache",
            Self::ZedCache => "Zed Cache",
            Self::PlaywrightBrowsers => "Playwright Browsers",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::XcodeDerivedData => "Build products and indexes; Xcode rebuilds them on demand",
            Self::XcodeDeviceSupport => "Symbol caches per connected device OS version",
            Self::CoreSimulatorCache => "Simulator runtime caches (not your simulator devices)",
            Self::CocoaPods => "Downloaded pod specs and sources; re-fetched on pod install",
            Self::SwiftPm => "Resolved Swift package dependencies; re-resolved on build",
            Self::NpmCache => "npm package cache; repopulated on npm install",
            Self::YarnCache => "Yarn package cache; repopulated on yarn install",
            Self::PnpmStore => "pnpm content-addressable store; repopulated on install",
            Self::BunCache => "Bun install cache; repopulated on bun install",
            Self::CargoRegistry => "Downloaded crate sources; re-fetched on cargo build",
            Self::GoBuildCache => "Compiled Go package cache; rebuilt on go build",
            Self::GoModCache => "Downloaded Go modules; re-fetched on go build",
            Self::GradleCache => "Downloaded Gradle dependencies; re-fetched on build",
            Self::JetBrainsCache => "IDE indexes and caches; rebuilt on next IDE launch",
            Self::XcodeCaches => "Xcode's temporary files; rebuilt the next time it runs",
            Self::XcodeDocumentationCache => {
                "Downloaded Apple documentation; fetched again when browsed"
            }
            Self::XcodeTestDevices => {
                "Simulator copies for parallel tests; remove only when no tests run"
            }
            Self::HomebrewCache => "Downloaded Homebrew packages; fetched again on reinstall",
            Self::DenoCache => "Downloaded Deno modules; fetched again on next run",
            Self::VsCodeCache => "VS Code temporary files; recreated on next launch",
            Self::CursorCache => "Cursor temporary files; recreated on next launch",
            Self::ZedCache => "Zed temporary files; recreated on next launch",
            Self::PlaywrightBrowsers => "Test browsers; tests fail until npx playwright install",
        }
    }

    /// Cache locations for this category, relative to the home directory.
    ///
    /// Every path here regenerates automatically, which is what makes the
    /// whole category safe to reclaim.
    pub fn relative_paths(&self) -> &'static [&'static str] {
        match self {
            Self::XcodeDerivedData => &["Library/Developer/Xcode/DerivedData"],
            Self::XcodeDeviceSupport => &[
                "Library/Developer/Xcode/iOS DeviceSupport",
                "Library/Developer/Xcode/watchOS DeviceSupport",
                "Library/Developer/Xcode/tvOS DeviceSupport",
                "Library/Developer/Xcode/visionOS DeviceSupport",
                "Library/Developer/Xcode/xrOS DeviceSupport",
            ],
            Self::CoreSimulatorCache => &["Library/Developer/CoreSimulator/Caches"],
            Self::CocoaPods => &["Library/Caches/CocoaPods"],
            Self::SwiftPm => &["Library/Caches/org.swift.swiftpm"],
            Self::NpmCache => &[".npm/_cacache"],
            Self::YarnCache => &["Library/Caches/Yarn", ".cache/yarn"],
            Self::PnpmStore => &["Library/pnpm/store", ".pnpm-store"],
            Self::BunCache => &[".bun/install/cache"],
            Self::CargoRegistry => &[".cargo/registry/cache"],
            Self::GoBuildCache => &["Library/Caches/go-build"],
            Self::GoModCache => &["go/pkg/mod/cache/download"],
            Self::GradleCache => &[".gradle/caches"],
            Self::JetBrainsCache => &["Library/Caches/JetBrains"],
            Self::XcodeCaches => &["Library/Caches/com.apple.dt.Xcode"],
            Self::XcodeDocumentationCache => &["Library/Developer/Xcode/DocumentationCache"],
            Self::XcodeTestDevices => &["Library/Developer/XCTestDevices"],
            Self::HomebrewCache => &["Library/Caches/Homebrew"],
            Self::DenoCache => &["Library/Caches/deno"],
            Self::VsCodeCache => &[
                "Library/Application Support/Code/Cache",
                "Library/Application Support/Code/CachedData",
                "Library/Application Support/Code/CachedExtensionVSIXs",
            ],
            Self::CursorCache => &[
                "Library/Application Support/Cursor/Cache",
                "Library/Application Support/Cursor/CachedData",
            ],
            Self::ZedCache => &["Library/Caches/Zed"],
            Self::PlaywrightBrowsers => &["Library/Caches/ms-playwright"],
        }
    }
}

impl fmt::Display for DevJunkCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Result of a developer-junk scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevJunkResult {
    /// One entry per existing cache location, largest first.
    pub items: Vec<DevJunkItem>,
    /// Total reclaimable bytes across all items.
    pub total_size: u64,
    /// Per-category `(display_name, total_size, item_count)`, largest first.
    pub category_breakdown: Vec<(String, u64, usize)>,
}

/// Scanner for developer tool caches.
#[derive(Debug, Clone, Default)]
pub struct DevJunkScanner;

impl DevJunkScanner {
    pub fn new() -> Self {
        Self
    }

    /// Scan the current user's home directory for developer caches.
    ///
    /// Unreadable or missing locations are skipped gracefully (no sudo
    /// required), so the scan never fails on a partially-populated machine.
    pub fn scan(&self) -> Result<DevJunkResult> {
        info!("Starting Dev Junk scan");
        let home = crate::home_dir()
            .ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;
        Ok(self.scan_in(&home))
    }

    /// Testable core: scan for caches beneath an explicit home directory.
    ///
    /// Factored out so unit tests can stage a fake home under a `TempDir`
    /// without touching the real environment or `home_dir()`.
    pub fn scan_in(&self, home: &Path) -> DevJunkResult {
        let mut items: Vec<DevJunkItem> = Vec::new();

        for category in DevJunkCategory::ALL {
            for rel in category.relative_paths() {
                let path = home.join(rel);
                if !path.exists() {
                    debug!("Dev junk path absent: {:?}", path);
                    continue;
                }
                let size = crate::utils::calculate_dir_size(&path);
                if size == 0 {
                    continue;
                }
                items.push(DevJunkItem {
                    path,
                    size,
                    category,
                    detail: None,
                });
            }
        }

        // Largest first so the UI leads with the biggest wins.
        items.sort_by_key(|i| std::cmp::Reverse(i.size));

        let total_size = items.iter().map(|i| i.size).sum();
        let category_breakdown = Self::build_breakdown(&items);

        info!(
            "Dev Junk scan complete: {} location(s), {}",
            items.len(),
            crate::utils::format_bytes(total_size)
        );

        DevJunkResult {
            items,
            total_size,
            category_breakdown,
        }
    }

    /// Aggregate items into a per-category `(name, size, count)` breakdown,
    /// largest first.
    fn build_breakdown(items: &[DevJunkItem]) -> Vec<(String, u64, usize)> {
        let mut by_category: Vec<(DevJunkCategory, u64, usize)> = Vec::new();
        for item in items {
            if let Some(entry) = by_category.iter_mut().find(|(c, _, _)| *c == item.category) {
                entry.1 += item.size;
                entry.2 += 1;
            } else {
                by_category.push((item.category, item.size, 1));
            }
        }
        by_category.sort_by_key(|e| std::cmp::Reverse(e.1));
        by_category
            .into_iter()
            .map(|(c, size, count)| (c.display_name().to_string(), size, count))
            .collect()
    }

    /// Delete the given cache locations, returning the bytes reclaimed.
    ///
    /// Deletion routes through [`crate::cleaner::Cleaner`] (which enforces
    /// protection-path filtering) rather than `fs::remove_*` directly. Dev
    /// caches regenerate, so this permanently deletes them. `dry_run` reports
    /// the would-be total without
    /// touching anything.
    pub fn clean(&self, items: &[DevJunkItem], dry_run: bool) -> Result<u64> {
        let result = self.clean_with_result(items, dry_run)?;
        anyhow::ensure!(result.errors.is_empty(), "{}", result.errors.join("; "));
        Ok(result.bytes_freed)
    }

    /// Keep actual success/error receipts for GUI callers, including partial
    /// batches. A planned location or an absent cache is never a completion.
    pub fn clean_with_result(
        &self,
        items: &[DevJunkItem],
        dry_run: bool,
    ) -> Result<crate::models::CleanupResult, crate::cleaner::CleanError> {
        let started = std::time::Instant::now();
        let mode =
            crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::DevJunk).default_mode;
        if dry_run {
            return Ok(crate::models::CleanupResult::preview(
                items.len() as u64,
                items.iter().map(|item| item.size).sum(),
                mode,
            ));
        }
        let mut completed = 0;
        let mut bytes = 0;
        let mut errors = Vec::new();
        let cleaner = crate::cleaner::Cleaner::new();

        for item in items {
            match cleaner.delete_file_with_result(&item.path, mode) {
                Ok(receipt) => {
                    completed += receipt.files_deleted;
                    bytes += receipt.bytes_freed;
                    errors.extend(receipt.errors);
                }
                Err(crate::cleaner::CleanError::RecoveryRequired) => {
                    return Err(crate::cleaner::CleanError::RecoveryRequired);
                }
                Err(error) => errors.push(format!("{}: {error}", item.path.display())),
            }
        }
        Ok(crate::models::CleanupResult::completed_from_plan(
            items.len() as u64,
            completed,
            bytes,
            None,
            mode,
            errors,
            started.elapsed(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn cleanup_outcome_missing_dev_cache_is_not_success() {
        let fixture = tempfile::tempdir().unwrap();
        let item = DevJunkItem {
            path: fixture.path().join("missing-cache"),
            size: 4096,
            category: DevJunkCategory::XcodeDerivedData,
            detail: None,
        };
        let outcome = DevJunkScanner::new().clean(&[item], false);
        assert!(
            outcome.is_err(),
            "a failed deletion must not report successful cleanup: {outcome:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_outcome_dev_junk_recovery_stops_later_locations() {
        let fixture = tempfile::tempdir().unwrap();
        let first = fixture.path().join("first-cache");
        fs::create_dir(&first).unwrap();
        fs::write(first.join("a"), b"a").unwrap();
        fs::write(first.join("b"), b"b").unwrap();
        let later = fixture.path().join("later-cache");
        fs::write(&later, b"preserve").unwrap();
        let items = vec![
            DevJunkItem {
                path: first,
                size: 2,
                category: DevJunkCategory::XcodeDerivedData,
                detail: None,
            },
            DevJunkItem {
                path: later.clone(),
                size: 8,
                category: DevJunkCategory::XcodeDerivedData,
                detail: None,
            },
        ];
        crate::cleaner::inject_staged_io_failure_after_first_unlink();
        let result = DevJunkScanner::new().clean(&items, false);
        assert!(crate::cleaner::staged_io_failure_fired());
        assert_eq!(
            fs::read(&later).unwrap(),
            b"preserve",
            "later locations must not be attempted"
        );
        let error = result.unwrap_err();
        assert!(matches!(
            error.downcast_ref::<crate::cleaner::CleanError>(),
            Some(crate::cleaner::CleanError::RecoveryRequired)
        ));
    }

    #[test]
    fn cleanup_outcome_dev_junk_counts_only_actual_mutations() {
        let fixture = tempfile::tempdir().unwrap();
        let file = fixture.path().join("cache.bin");
        fs::write(&file, b"four").unwrap();
        let items = [
            DevJunkItem {
                path: file.clone(),
                size: 9999,
                category: DevJunkCategory::XcodeDerivedData,
                detail: None,
            },
            DevJunkItem {
                path: fixture.path().join("missing.bin"),
                size: 8192,
                category: DevJunkCategory::XcodeDerivedData,
                detail: None,
            },
        ];
        let result = DevJunkScanner::new()
            .clean_with_result(&items, false)
            .unwrap();
        assert_eq!(
            (
                result.planned_files,
                result.files_deleted,
                result.bytes_freed
            ),
            (2, 1, 4)
        );
        assert_eq!(result.errors.len(), 1);
        assert!(!file.exists());
    }

    #[test]
    fn cleanup_outcome_dev_junk_dry_run_has_zero_completed_locations() {
        let fixture = tempfile::tempdir().unwrap();
        stage_cache(fixture.path(), "Library/Caches/CocoaPods", 11);
        let items = DevJunkScanner::new().scan_in(fixture.path()).items;
        let result = DevJunkScanner::new()
            .clean_with_result(&items, true)
            .unwrap();
        assert_eq!(
            (
                result.planned_files,
                result.files_deleted,
                result.bytes_freed
            ),
            (1, 0, 11)
        );
        assert_eq!(result.logical_bytes_removed, 0);
        assert!(result.is_dry_run);
        assert_eq!(
            fs::read(items[0].path.join("blob.bin")).unwrap(),
            vec![0; 11]
        );
    }

    /// Create `home/<rel>` as a directory containing a file of `bytes` length.
    fn stage_cache(home: &Path, rel: &str, bytes: usize) {
        let dir = home.join(rel);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("blob.bin"), vec![0u8; bytes]).unwrap();
    }

    #[test]
    fn jetbrains_cache_detected() {
        let home = tempfile::TempDir::new().unwrap();
        stage_cache(home.path(), "Library/Caches/JetBrains", 2048);
        let result = DevJunkScanner::new().scan_in(home.path());
        let jb: Vec<_> = result
            .items
            .iter()
            .filter(|i| i.category == DevJunkCategory::JetBrainsCache)
            .collect();
        assert_eq!(jb.len(), 1);
        assert_eq!(jb[0].size, 2048);
        assert_eq!(
            DevJunkCategory::JetBrainsCache.display_name(),
            "JetBrains IDE Caches"
        );
    }

    #[test]
    fn category_metadata_is_complete() {
        for category in DevJunkCategory::ALL {
            assert!(!category.display_name().is_empty());
            assert!(!category.description().is_empty());
            assert!(
                !category.relative_paths().is_empty(),
                "{category:?} must map to at least one path"
            );
        }
    }

    #[test]
    fn display_name_matches_display_impl() {
        assert_eq!(
            DevJunkCategory::XcodeDerivedData.to_string(),
            "Xcode Derived Data"
        );
        assert_eq!(
            DevJunkCategory::CargoRegistry.to_string(),
            "Cargo Registry Cache"
        );
    }

    #[test]
    fn empty_home_yields_no_items() {
        let home = tempfile::TempDir::new().unwrap();
        let result = DevJunkScanner::new().scan_in(home.path());
        assert!(result.items.is_empty());
        assert_eq!(result.total_size, 0);
        assert!(result.category_breakdown.is_empty());
    }

    #[test]
    fn finds_staged_caches_and_sums_sizes() {
        let home = tempfile::TempDir::new().unwrap();
        stage_cache(home.path(), "Library/Developer/Xcode/DerivedData", 1000);
        stage_cache(home.path(), ".cargo/registry/cache", 500);
        stage_cache(home.path(), "Library/Caches/CocoaPods", 250);

        let result = DevJunkScanner::new().scan_in(home.path());

        assert_eq!(result.items.len(), 3);
        assert_eq!(result.total_size, 1750);
        // Largest-first ordering.
        assert_eq!(result.items[0].category, DevJunkCategory::XcodeDerivedData);
        assert_eq!(result.items[0].size, 1000);
        assert_eq!(result.items[2].category, DevJunkCategory::CocoaPods);
    }

    #[test]
    fn breakdown_aggregates_multi_path_category() {
        let home = tempfile::TempDir::new().unwrap();
        // Two device-support OS dirs collapse into one category entry.
        stage_cache(
            home.path(),
            "Library/Developer/Xcode/iOS DeviceSupport",
            300,
        );
        stage_cache(
            home.path(),
            "Library/Developer/Xcode/watchOS DeviceSupport",
            200,
        );

        let result = DevJunkScanner::new().scan_in(home.path());

        assert_eq!(result.items.len(), 2, "one item per existing location");
        assert_eq!(
            result.category_breakdown.len(),
            1,
            "merged into one category"
        );
        let (name, size, count) = &result.category_breakdown[0];
        assert_eq!(name, "Xcode Device Support");
        assert_eq!(*size, 500);
        assert_eq!(*count, 2);
    }

    #[test]
    fn empty_directory_is_skipped() {
        let home = tempfile::TempDir::new().unwrap();
        // Directory exists but holds no bytes — nothing to reclaim.
        fs::create_dir_all(home.path().join("Library/Caches/Yarn")).unwrap();

        let result = DevJunkScanner::new().scan_in(home.path());
        assert!(result.items.is_empty());
    }

    #[test]
    fn clean_dry_run_reports_total_without_deleting() {
        let home = tempfile::TempDir::new().unwrap();
        stage_cache(home.path(), "Library/Developer/Xcode/DerivedData", 4096);
        let result = DevJunkScanner::new().scan_in(home.path());

        let freed = DevJunkScanner::new().clean(&result.items, true).unwrap();

        assert_eq!(freed, 4096);
        assert!(
            home.path()
                .join("Library/Developer/Xcode/DerivedData/blob.bin")
                .exists(),
            "dry-run must not delete"
        );
    }

    #[test]
    fn clean_deletes_and_reports_reclaimed_bytes() {
        let home = tempfile::TempDir::new().unwrap();
        stage_cache(home.path(), "Library/Caches/go-build", 2048);
        let result = DevJunkScanner::new().scan_in(home.path());
        let target = &result.items[0].path;
        assert!(target.exists());

        let freed = DevJunkScanner::new().clean(&result.items, false).unwrap();

        assert_eq!(freed, 2048);
        assert!(!target.exists(), "cache directory should be removed");
    }
}
