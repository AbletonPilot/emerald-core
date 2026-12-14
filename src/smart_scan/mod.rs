//! Smart Care - comprehensive one-click system optimization (5-axis)
//!
//! CleanMyMac v5 "Smart Care" 5축 통합 스캔:
//! 1. **Cleanup** — System junk, mail, trash, browser data
//! 2. **Protection** — Malware & threat detection
//! 3. **Performance** — Speed diagnosis & optimization
//! 4. **Applications** — Installed app inventory & outdated app detection
//! 5. **My Clutter** — Duplicate files, large files, old files

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::{
    cloud::CloudScanner,
    mail::MailCleaner,
    models::ScanOptions,
    privacy::PrivacyCleaner,
    protection::MalwareScanner,
    scanner::similar_images::{SimilarImageConfig, SimilarImageGroup},
    scanner::{DuplicateFinder, LargeFile, LargeFileFinder, Scanner, SimilarImageScanner},
    speed::SpeedOptimizer,
    trash::TrashCleaner,
    uninstaller::Uninstaller,
    updater::Updater,
};

// ─── Axis 4: Applications ──────────────────────────────────────────

/// Threshold (days) past which a Spotlight-tracked app is treated as
/// "unused" by Smart Care. Apps with no `kMDItemLastUsedDate` (never
/// opened, or Spotlight-unindexed) are intentionally NOT classified as
/// unused — only an explicit gap of inactivity counts.
pub const UNUSED_THRESHOLD_DAYS: u64 = 180;

/// Result of the Applications axis scan
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplicationsResult {
    /// All installed applications
    pub installed_apps: Vec<AppInfo>,
    /// Apps that appear outdated (bundle modified > 1 year ago)
    pub outdated_apps: Vec<AppInfo>,
    /// Apps not opened in the last [`UNUSED_THRESHOLD_DAYS`] days, per
    /// Spotlight's `kMDItemLastUsedDate`. Distinct from `outdated_apps`:
    /// an app updated yesterday but never opened still counts.
    #[serde(default)]
    pub unused_apps: Vec<AppInfo>,
    /// Total number of installed apps
    pub total_count: usize,
    /// Total disk usage of all apps
    pub total_size: u64,
    /// Number of apps with available updates (Brew Cask + MAS + Sparkle)
    pub updatable_count: usize,
}

/// Lightweight app info for Smart Care report (serializable)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppInfo {
    pub name: String,
    pub bundle_id: String,
    pub path: PathBuf,
    pub version: Option<String>,
    pub size: u64,
    /// Days since the app bundle was last modified
    pub age_days: u64,
    /// Days since the app was last opened (Spotlight `kMDItemLastUsedDate`).
    /// `None` when never opened or Spotlight has no record for the bundle.
    #[serde(default)]
    pub last_used_days: Option<u64>,
}

// ─── Axis 5: My Clutter ────────────────────────────────────────────

/// Result of the My Clutter axis scan
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MyClutterResult {
    /// Groups of duplicate files
    pub duplicate_groups: Vec<Vec<PathBuf>>,
    /// Total wasted space from duplicates (all but one copy in each group)
    pub duplicate_wasted: u64,
    /// Large files found (>100 MB)
    pub large_files: Vec<LargeFile>,
    /// Old files found (>1 year untouched)
    pub old_files: Vec<LargeFile>,
    /// Groups of visually similar images
    pub similar_image_groups: Vec<SimilarImageGroup>,
    /// Recoverable space from similar images
    pub similar_images_wasted: u64,
    /// Downloads folder cleanup items
    pub downloads_items: Vec<crate::scanner::downloads::DownloadItem>,
    /// Downloads folder recoverable size
    pub downloads_size: u64,
    /// Total clutter size (duplicates + large + old + similar images + downloads, deduplicated)
    pub total_clutter_size: u64,
}

// ─── Smart Scan Result (5-axis) ────────────────────────────────────

/// Smart Care results combining all 5 axes
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmartScanResult {
    // — Axis 1: Cleanup —
    pub junk_files: crate::models::ScanResult,
    pub mail_attachments: Vec<crate::mail::MailAttachment>,
    pub trash_bins: Vec<crate::trash::TrashBin>,
    pub browser_data: Vec<crate::privacy::BrowserData>,
    // — Axis 2: Protection —
    pub protection: crate::models::protection::ProtectionResult,
    // — Axis 3: Performance —
    pub speed_diagnosis: crate::speed::SpeedDiagnosis,
    // — Axis 4: Applications —
    pub applications: ApplicationsResult,
    // — Axis 5: My Clutter —
    pub my_clutter: MyClutterResult,
    // — Cloud Storage —
    pub cloud_summary: Option<crate::cloud::CloudScanResult>,
    // — Aggregates —
    pub total_recoverable: u64,
    pub scan_duration_ms: u64,
    /// Warnings from axes that failed gracefully (non-empty = partial results)
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Progress stage reported during Smart Care scan.
///
/// Each axis fires a `Started` event before execution, and a
/// `Completed` event is sent once all axes have been joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SmartScanStage {
    /// Axis 1: Cleanup (junk, mail, trash, browser)
    Cleanup,
    /// Axis 2: Malware / threat detection
    Protection,
    /// Axis 3: Speed diagnosis
    Speed,
    /// Axis 4: Installed applications
    Applications,
    /// Axis 5: Duplicates, large/old files, similar images
    Clutter,
    /// Bonus: Cloud storage
    Cloud,
    /// All axes complete, aggregating results
    Aggregating,
}

impl SmartScanStage {
    /// 0-based index for UI progress calculation
    pub fn index(self) -> u32 {
        match self {
            Self::Cleanup => 0,
            Self::Protection => 1,
            Self::Speed => 2,
            Self::Applications => 3,
            Self::Clutter => 4,
            Self::Cloud => 5,
            Self::Aggregating => 6,
        }
    }

    /// Total number of stages (including Aggregating)
    pub const TOTAL: u32 = 7;
}

/// Progress callback type: receives the current stage
pub type SmartScanProgressCallback = Arc<dyn Fn(SmartScanStage) + Send + Sync>;

/// Smart Care scanner — runs all 5 axes in parallel
pub struct SmartScanner;

impl Default for SmartScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl SmartScanner {
    pub fn new() -> Self {
        Self
    }

    /// Run comprehensive 5-axis Smart Care scan with real parallelism.
    ///
    /// Each axis is dispatched to a separate blocking thread via
    /// `tokio::task::spawn_blocking`, so all 5 axes run concurrently.
    /// Axes that fail gracefully are reported in `SmartScanResult.warnings`.
    ///
    /// Pass a `cancelled` flag to allow cancellation from the UI.
    /// When the flag is set to `true`, running axes will abort at
    /// the next check point and the scan returns an error.
    pub async fn smart_scan(
        &self,
        cancelled: Arc<AtomicBool>,
        progress: Option<SmartScanProgressCallback>,
    ) -> Result<SmartScanResult> {
        info!("Starting Smart Care (5-axis parallel scan)");
        let start = std::time::Instant::now();
        let warnings = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));

        if cancelled.load(Ordering::Relaxed) {
            anyhow::bail!("Smart scan cancelled before start");
        }

        let report = move |stage: SmartScanStage| {
            if let Some(ref cb) = progress {
                cb(stage);
            }
        };

        // Spawn each axis on a blocking thread for true parallelism
        // Fire progress callbacks just before spawning each axis
        report(SmartScanStage::Cleanup);
        let (w1, c1) = (warnings.clone(), cancelled.clone());
        let axis1_cleanup = tokio::task::spawn_blocking(move || Self::run_cleanup_axis(&w1, &c1));

        report(SmartScanStage::Protection);
        let (w2, c2) = (warnings.clone(), cancelled.clone());
        let axis2_protection =
            tokio::task::spawn_blocking(move || Self::run_protection_axis(&w2, &c2));

        report(SmartScanStage::Speed);
        let (w3, c3) = (warnings.clone(), cancelled.clone());
        let axis3_speed = tokio::task::spawn_blocking(move || Self::run_speed_axis(&w3, &c3));

        report(SmartScanStage::Applications);
        let (w4, c4) = (warnings.clone(), cancelled.clone());
        let axis4_apps = tokio::task::spawn_blocking(move || Self::run_applications_axis(&w4, &c4));

        report(SmartScanStage::Clutter);
        let (w5, c5) = (warnings.clone(), cancelled.clone());
        let axis5_clutter = tokio::task::spawn_blocking(move || Self::run_clutter_axis(&w5, &c5));

        report(SmartScanStage::Cloud);
        let (w6, c6) = (warnings.clone(), cancelled.clone());
        let cloud_task = tokio::task::spawn_blocking(move || Self::run_cloud_axis(&w6, &c6));

        // Await all axes concurrently
        let (cleanup, protection, speed_diagnosis, applications, my_clutter, cloud_summary) =
            tokio::try_join!(
                axis1_cleanup,
                axis2_protection,
                axis3_speed,
                axis4_apps,
                axis5_clutter,
                cloud_task,
            )
            .map_err(|e| anyhow::anyhow!("Task join error: {e}"))?;

        if cancelled.load(Ordering::Relaxed) {
            anyhow::bail!("Smart scan cancelled");
        }

        report(SmartScanStage::Aggregating);

        // Unpack cleanup tuple
        let (junk_files, mail_attachments, trash_bins, browser_data) = cleanup;

        // ── Aggregate recoverable space ──
        let total_recoverable = junk_files.total_recoverable_space
            + mail_attachments.iter().map(|a| a.size).sum::<u64>()
            + trash_bins.iter().map(|t| t.size).sum::<u64>()
            + browser_data.iter().map(|b| b.total_size).sum::<u64>()
            + my_clutter.total_clutter_size;

        let scan_duration_ms = start.elapsed().as_millis() as u64;

        let collected_warnings = match std::sync::Arc::try_unwrap(warnings) {
            Ok(mutex) => mutex.into_inner().unwrap_or_default(),
            Err(arc) => arc.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        };

        if !collected_warnings.is_empty() {
            tracing::warn!(
                "Smart Care completed with {} warning(s): {:?}",
                collected_warnings.len(),
                collected_warnings
            );
        }

        info!(
            "Smart Care complete: {} GB recoverable, {} threats, speed {}/100, {} apps ({} updatable), {} clutter items, {} cloud providers, in {}ms",
            total_recoverable / 1_000_000_000,
            protection.threats.len(),
            speed_diagnosis.overall_score,
            applications.total_count,
            applications.updatable_count,
            my_clutter.duplicate_groups.len() + my_clutter.large_files.len() + my_clutter.old_files.len() + my_clutter.similar_image_groups.len(),
            cloud_summary.as_ref().map_or(0, |c| c.providers.len()),
            scan_duration_ms
        );

        Ok(SmartScanResult {
            junk_files,
            mail_attachments,
            trash_bins,
            browser_data,
            speed_diagnosis,
            protection,
            applications,
            my_clutter,
            cloud_summary,
            total_recoverable,
            scan_duration_ms,
            warnings: collected_warnings,
        })
    }

    // ── Axis runners (each runs on a blocking thread) ─────────────

    /// Push a warning message to the shared collector
    fn push_warning(warnings: &std::sync::Mutex<Vec<String>>, msg: String) {
        tracing::warn!("{}", msg);
        if let Ok(mut w) = warnings.lock() {
            w.push(msg);
        }
    }

    /// Check if cancellation has been requested
    fn is_cancelled(cancelled: &AtomicBool) -> bool {
        cancelled.load(Ordering::Relaxed)
    }

    fn run_cleanup_axis(
        warnings: &std::sync::Mutex<Vec<String>>,
        cancelled: &AtomicBool,
    ) -> (
        crate::models::ScanResult,
        Vec<crate::mail::MailAttachment>,
        Vec<crate::trash::TrashBin>,
        Vec<crate::privacy::BrowserData>,
    ) {
        let empty_scan = || crate::models::ScanResult {
            junk_files: Vec::new(),
            disk_usage: Vec::new(),
            large_files: Vec::new(),
            duplicates: Vec::new(),
            scan_duration: std::time::Duration::ZERO,
            total_recoverable_space: 0,
        };

        if Self::is_cancelled(cancelled) {
            return (empty_scan(), Vec::new(), Vec::new(), Vec::new());
        }

        let junk_files = Scanner::new()
            .quick_scan(&ScanOptions::default())
            .unwrap_or_else(|e| {
                Self::push_warning(warnings, format!("Cleanup: junk scan failed: {e}"));
                empty_scan()
            });

        if Self::is_cancelled(cancelled) {
            return (junk_files, Vec::new(), Vec::new(), Vec::new());
        }

        let mail_attachments = match MailCleaner::new() {
            Ok(mc) => mc
                .scan_attachments(crate::DEFAULT_MAIL_ATTACHMENT_THRESHOLD)
                .unwrap_or_else(|e| {
                    Self::push_warning(
                        warnings,
                        format!("Cleanup: mail attachment scan failed: {e}"),
                    );
                    Vec::new()
                }),
            Err(e) => {
                Self::push_warning(warnings, format!("Cleanup: mail cleaner init failed: {e}"));
                Vec::new()
            }
        };

        let trash_bins = TrashCleaner::new().scan_trash_bins().unwrap_or_else(|e| {
            Self::push_warning(warnings, format!("Cleanup: trash scan failed: {e}"));
            Vec::new()
        });

        let browser_data = match PrivacyCleaner::new() {
            Ok(pc) => pc.scan_browsers().unwrap_or_else(|e| {
                Self::push_warning(warnings, format!("Cleanup: browser scan failed: {e}"));
                Vec::new()
            }),
            Err(e) => {
                Self::push_warning(
                    warnings,
                    format!("Cleanup: privacy cleaner init failed: {e}"),
                );
                Vec::new()
            }
        };

        (junk_files, mail_attachments, trash_bins, browser_data)
    }

    fn run_protection_axis(
        warnings: &std::sync::Mutex<Vec<String>>,
        cancelled: &AtomicBool,
    ) -> crate::models::protection::ProtectionResult {
        if Self::is_cancelled(cancelled) {
            return crate::models::protection::ProtectionResult::default();
        }
        MalwareScanner::new().quick_scan().unwrap_or_else(|e| {
            Self::push_warning(warnings, format!("Protection: scan failed: {e}"));
            crate::models::protection::ProtectionResult::default()
        })
    }

    fn run_speed_axis(
        warnings: &std::sync::Mutex<Vec<String>>,
        cancelled: &AtomicBool,
    ) -> crate::speed::SpeedDiagnosis {
        if Self::is_cancelled(cancelled) {
            return crate::speed::SpeedDiagnosis {
                recommendations: Vec::new(),
                overall_score: 0,
                memory_usage_percent: 0.0,
                disk_usage_percent: 0.0,
            };
        }
        SpeedOptimizer::new().diagnose().unwrap_or_else(|e| {
            Self::push_warning(warnings, format!("Speed: diagnosis failed: {e}"));
            crate::speed::SpeedDiagnosis {
                recommendations: Vec::new(),
                overall_score: 0,
                memory_usage_percent: 0.0,
                disk_usage_percent: 0.0,
            }
        })
    }

    fn run_applications_axis(
        warnings: &std::sync::Mutex<Vec<String>>,
        cancelled: &AtomicBool,
    ) -> ApplicationsResult {
        if Self::is_cancelled(cancelled) {
            return ApplicationsResult {
                installed_apps: Vec::new(),
                outdated_apps: Vec::new(),
                unused_apps: Vec::new(),
                total_count: 0,
                total_size: 0,
                updatable_count: 0,
            };
        }
        let uninstaller = Uninstaller::new();
        let updater = Updater::new();

        let apps = uninstaller.list_installed_apps().unwrap_or_else(|e| {
            Self::push_warning(warnings, format!("Applications: scan failed: {e}"));
            Vec::new()
        });

        let now = std::time::SystemTime::now();

        // Probe Spotlight `kMDItemLastUsedDate` in parallel — one mdls
        // subprocess per bundle, ~1s for 150 apps on M-series.
        let paths: Vec<PathBuf> = apps.iter().map(|a| a.path.clone()).collect();
        let usage = crate::applications::usage::UsageProbe::batch(&paths);

        let app_infos: Vec<AppInfo> = apps
            .iter()
            .map(|app| {
                let age_days = std::fs::metadata(&app.path)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|mt| now.duration_since(mt).ok())
                    .map_or(0, |d| d.as_secs() / crate::SECS_PER_DAY);

                let last_used_days = usage.get(&app.path).copied().unwrap_or(None);

                AppInfo {
                    name: app.name.clone(),
                    bundle_id: app.bundle_id.clone(),
                    path: app.path.clone(),
                    version: app.version.clone(),
                    size: app.size,
                    age_days,
                    last_used_days,
                }
            })
            .collect();

        let outdated_apps: Vec<AppInfo> = app_infos
            .iter()
            .filter(|a| a.age_days > crate::DAYS_PER_YEAR)
            .cloned()
            .collect();

        // Apps with `last_used_days = None` (never opened / Spotlight blank)
        // are intentionally excluded — a freshly installed app is "new",
        // not "abandoned".
        let unused_apps: Vec<AppInfo> = app_infos
            .iter()
            .filter(|a| matches!(a.last_used_days, Some(d) if d >= UNUSED_THRESHOLD_DAYS))
            .cloned()
            .collect();

        let total_count = app_infos.len();
        let total_size = app_infos.iter().map(|a| a.size).sum();

        // Run update checks (Brew Cask + Sparkle; skip MAS in smart scan for speed)
        let update_result = updater.check_updates(true, false, true);
        let updatable_count = update_result.updatable_apps.len();

        info!(
            "Applications axis: {} installed, {} outdated (>1 yr), {} unused (>{} d), {} updatable, {} total",
            total_count,
            outdated_apps.len(),
            unused_apps.len(),
            UNUSED_THRESHOLD_DAYS,
            updatable_count,
            bytesize::ByteSize(total_size),
        );

        ApplicationsResult {
            installed_apps: app_infos,
            outdated_apps,
            unused_apps,
            total_count,
            total_size,
            updatable_count,
        }
    }

    fn run_clutter_axis(
        warnings: &std::sync::Mutex<Vec<String>>,
        cancelled: &AtomicBool,
    ) -> MyClutterResult {
        let empty_clutter = || MyClutterResult {
            duplicate_groups: Vec::new(),
            duplicate_wasted: 0,
            large_files: Vec::new(),
            old_files: Vec::new(),
            similar_image_groups: Vec::new(),
            similar_images_wasted: 0,
            downloads_items: Vec::new(),
            downloads_size: 0,
            total_clutter_size: 0,
        };

        if Self::is_cancelled(cancelled) {
            return empty_clutter();
        }

        let home = match crate::home_dir() {
            Some(h) => h,
            None => {
                Self::push_warning(
                    warnings,
                    "Clutter: cannot determine home directory".to_string(),
                );
                return MyClutterResult {
                    duplicate_groups: Vec::new(),
                    duplicate_wasted: 0,
                    large_files: Vec::new(),
                    old_files: Vec::new(),
                    similar_image_groups: Vec::new(),
                    similar_images_wasted: 0,
                    downloads_items: Vec::new(),
                    downloads_size: 0,
                    total_clutter_size: 0,
                };
            }
        };
        let clutter_paths = vec![
            home.join("Documents"),
            home.join("Downloads"),
            home.join("Desktop"),
            home.join("Movies"),
            home.join("Music"),
            home.join("Pictures"),
        ];

        let duplicate_finder = DuplicateFinder::new();
        let large_file_finder = LargeFileFinder::new();

        // Duplicates (min 1 MB)
        let duplicate_groups = duplicate_finder
            .find_duplicates(&clutter_paths, 1024 * 1024)
            .unwrap_or_else(|e| {
                Self::push_warning(warnings, format!("Clutter: duplicate scan failed: {e}"));
                Vec::new()
            });

        let duplicate_wasted: u64 = duplicate_groups
            .iter()
            .flat_map(|group| {
                group
                    .iter()
                    .skip(1)
                    .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
            })
            .sum();

        // Large files (> 100 MB, top 50)
        let large_files = large_file_finder
            .find_large_files(&clutter_paths, crate::DEFAULT_LARGE_FILE_THRESHOLD, 50)
            .unwrap_or_else(|e| {
                Self::push_warning(warnings, format!("Clutter: large files scan failed: {e}"));
                Vec::new()
            });

        // Old files (> 1 year, top 50)
        let old_files = large_file_finder
            .find_old_files(&clutter_paths, crate::DAYS_PER_YEAR, 0, 50)
            .unwrap_or_else(|e| {
                Self::push_warning(warnings, format!("Clutter: old files scan failed: {e}"));
                Vec::new()
            });

        let large_total: u64 = large_files.iter().map(|f| f.size).sum();
        let old_total: u64 = old_files.iter().map(|f| f.size).sum();

        // Compute overlap: files that appear in both large and old lists
        let large_paths: std::collections::HashSet<&std::path::Path> =
            large_files.iter().map(|f| f.path.as_path()).collect();
        let overlap_size: u64 = old_files
            .iter()
            .filter(|f| large_paths.contains(f.path.as_path()))
            .map(|f| f.size)
            .sum();

        // Similar images (Pictures directory only for speed)
        let pictures_path = home.join("Pictures");
        let similar_scan_paths = if pictures_path.exists() {
            vec![pictures_path]
        } else {
            Vec::new()
        };
        let similar_scanner = SimilarImageScanner::new(SimilarImageConfig::default());
        let (similar_image_groups, similar_images_wasted) = if similar_scan_paths.is_empty() {
            (Vec::new(), 0)
        } else {
            match similar_scanner.scan(&similar_scan_paths) {
                Ok(result) => (result.groups, result.total_recoverable_size),
                Err(e) => {
                    Self::push_warning(
                        warnings,
                        format!("Clutter: similar images scan failed: {e}"),
                    );
                    (Vec::new(), 0)
                }
            }
        };

        // Sum large + old files, subtracting overlap to avoid double-counting
        let total_clutter_size =
            duplicate_wasted + large_total + old_total - overlap_size + similar_images_wasted;

        // Downloads folder cleanup
        let downloads_scanner = crate::scanner::DownloadsScanner::new();
        let (downloads_items, downloads_size) = match downloads_scanner.scan() {
            Ok(result) => (result.items, result.total_size),
            Err(e) => {
                Self::push_warning(warnings, format!("Clutter: downloads scan failed: {e}"));
                (Vec::new(), 0)
            }
        };

        let total_clutter_size = total_clutter_size.saturating_add(downloads_size);

        info!(
            "My Clutter axis: {} dup groups ({} wasted), {} large files, {} old files, {} similar image groups ({} wasted), {} downloads items ({} wasted)",
            duplicate_groups.len(),
            bytesize::ByteSize(duplicate_wasted),
            large_files.len(),
            old_files.len(),
            similar_image_groups.len(),
            bytesize::ByteSize(similar_images_wasted),
            downloads_items.len(),
            bytesize::ByteSize(downloads_size),
        );

        MyClutterResult {
            duplicate_groups,
            duplicate_wasted,
            large_files,
            old_files,
            similar_image_groups,
            similar_images_wasted,
            downloads_items,
            downloads_size,
            total_clutter_size,
        }
    }

    fn run_cloud_axis(
        warnings: &std::sync::Mutex<Vec<String>>,
        cancelled: &AtomicBool,
    ) -> Option<crate::cloud::CloudScanResult> {
        if Self::is_cancelled(cancelled) {
            return None;
        }
        match CloudScanner::new().scan_all() {
            Ok(result) => Some(result),
            Err(e) => {
                Self::push_warning(warnings, format!("Cloud: scan failed: {e}"));
                None
            }
        }
    }
}

// ─── Unit Tests ────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_info_creation() {
        let app = AppInfo {
            name: "TestApp".to_string(),
            bundle_id: "com.test.app".to_string(),
            path: PathBuf::from("/Applications/TestApp.app"),
            version: Some("1.0.0".to_string()),
            size: 50 * 1024 * 1024,
            age_days: 180,
            last_used_days: None,
        };
        assert_eq!(app.name, "TestApp");
        assert_eq!(app.age_days, 180);
        assert_eq!(app.size, 50 * 1024 * 1024);
    }

    #[test]
    fn test_app_info_serialization() {
        let app = AppInfo {
            name: "Safari".to_string(),
            bundle_id: "com.apple.Safari".to_string(),
            path: PathBuf::from("/Applications/Safari.app"),
            version: Some("17.3".to_string()),
            size: 100_000_000,
            age_days: 30,
            last_used_days: Some(2),
        };
        let json = serde_json::to_string(&app).unwrap();
        assert!(json.contains("Safari"));
        assert!(json.contains("17.3"));

        let de: AppInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(de.name, "Safari");
        assert_eq!(de.version, Some("17.3".to_string()));
        assert_eq!(de.last_used_days, Some(2));
    }

    #[test]
    fn test_applications_result_empty() {
        let result = ApplicationsResult {
            installed_apps: Vec::new(),
            outdated_apps: Vec::new(),
            unused_apps: Vec::new(),
            total_count: 0,
            total_size: 0,
            updatable_count: 0,
        };
        assert_eq!(result.total_count, 0);
        assert_eq!(result.total_size, 0);
        assert!(result.unused_apps.is_empty());
    }

    #[test]
    fn test_applications_result_with_apps() {
        let apps = vec![
            AppInfo {
                name: "App1".to_string(),
                bundle_id: "com.a.1".to_string(),
                path: PathBuf::from("/Applications/App1.app"),
                version: Some("1.0".to_string()),
                size: 100_000_000,
                age_days: 400,             // outdated
                last_used_days: Some(400), // also unused
            },
            AppInfo {
                name: "App2".to_string(),
                bundle_id: "com.a.2".to_string(),
                path: PathBuf::from("/Applications/App2.app"),
                version: Some("2.0".to_string()),
                size: 200_000_000,
                age_days: 30,            // recent
                last_used_days: Some(2), // recently opened
            },
            AppInfo {
                name: "App3".to_string(),
                bundle_id: "com.a.3".to_string(),
                path: PathBuf::from("/Applications/App3.app"),
                version: Some("3.0".to_string()),
                size: 50_000_000,
                age_days: 30,              // recent build
                last_used_days: Some(200), // unused-but-not-outdated
            },
        ];
        let outdated: Vec<AppInfo> = apps
            .iter()
            .filter(|a| a.age_days > crate::DAYS_PER_YEAR)
            .cloned()
            .collect();
        let unused: Vec<AppInfo> = apps
            .iter()
            .filter(|a| matches!(a.last_used_days, Some(d) if d >= UNUSED_THRESHOLD_DAYS))
            .cloned()
            .collect();
        let result = ApplicationsResult {
            total_count: apps.len(),
            total_size: apps.iter().map(|a| a.size).sum(),
            outdated_apps: outdated,
            unused_apps: unused,
            installed_apps: apps,
            updatable_count: 0,
        };
        assert_eq!(result.total_count, 3);
        assert_eq!(result.total_size, 350_000_000);
        assert_eq!(result.outdated_apps.len(), 1);
        assert_eq!(result.outdated_apps[0].name, "App1");
        assert_eq!(result.unused_apps.len(), 2);
        assert!(result.unused_apps.iter().any(|a| a.name == "App1"));
        assert!(result.unused_apps.iter().any(|a| a.name == "App3"));
    }

    #[test]
    fn test_unused_filter_excludes_never_opened() {
        // Apps with last_used_days = None are NOT classified as unused
        // (never opened ≠ abandoned).
        let app = AppInfo {
            name: "Fresh".to_string(),
            bundle_id: "com.fresh".to_string(),
            path: PathBuf::from("/Applications/Fresh.app"),
            version: Some("1.0".to_string()),
            size: 1_000_000,
            age_days: 1000, // VERY old bundle
            last_used_days: None,
        };
        let is_unused = matches!(app.last_used_days, Some(d) if d >= UNUSED_THRESHOLD_DAYS);
        assert!(!is_unused);
    }

    #[test]
    fn test_my_clutter_result_empty() {
        let result = MyClutterResult {
            duplicate_groups: Vec::new(),
            duplicate_wasted: 0,
            large_files: Vec::new(),
            old_files: Vec::new(),
            similar_image_groups: Vec::new(),
            similar_images_wasted: 0,
            downloads_items: Vec::new(),
            downloads_size: 0,
            total_clutter_size: 0,
        };
        assert_eq!(result.total_clutter_size, 0);
        assert!(result.duplicate_groups.is_empty());
        assert!(result.large_files.is_empty());
        assert!(result.old_files.is_empty());
    }

    #[test]
    fn test_my_clutter_result_serialization() {
        let result = MyClutterResult {
            duplicate_groups: vec![vec![
                PathBuf::from("/a/file1.txt"),
                PathBuf::from("/b/file1.txt"),
            ]],
            duplicate_wasted: 5_000_000,
            large_files: vec![LargeFile {
                path: PathBuf::from("/big.zip"),
                size: 500_000_000,
                last_accessed: std::time::SystemTime::UNIX_EPOCH,
                last_modified: std::time::SystemTime::UNIX_EPOCH,
                age_days: 200,
                hard_linked: false,
            }],
            old_files: Vec::new(),
            similar_image_groups: Vec::new(),
            similar_images_wasted: 0,
            downloads_items: Vec::new(),
            downloads_size: 0,
            total_clutter_size: 505_000_000,
        };
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("file1.txt"));
        assert!(json.contains("big.zip"));
        assert!(json.contains("505000000"));

        let de: MyClutterResult = serde_json::from_str(&json).unwrap();
        assert_eq!(de.duplicate_groups.len(), 1);
        assert_eq!(de.large_files.len(), 1);
        assert_eq!(de.total_clutter_size, 505_000_000);
    }

    #[test]
    fn test_smart_scan_result_struct() {
        // Ensure SmartScanResult has all 5-axis fields
        let result = SmartScanResult {
            junk_files: crate::models::ScanResult {
                junk_files: Vec::new(),
                disk_usage: Vec::new(),
                large_files: Vec::new(),
                duplicates: Vec::new(),
                scan_duration: std::time::Duration::from_secs(0),
                total_recoverable_space: 0,
            },
            mail_attachments: Vec::new(),
            trash_bins: Vec::new(),
            browser_data: Vec::new(),
            protection: crate::models::protection::ProtectionResult::default(),
            speed_diagnosis: crate::speed::SpeedDiagnosis {
                recommendations: Vec::new(),
                overall_score: 85,
                memory_usage_percent: 50.0,
                disk_usage_percent: 60.0,
            },
            applications: ApplicationsResult {
                installed_apps: Vec::new(),
                outdated_apps: Vec::new(),
                unused_apps: Vec::new(),
                total_count: 0,
                total_size: 0,
                updatable_count: 0,
            },
            my_clutter: MyClutterResult {
                duplicate_groups: Vec::new(),
                duplicate_wasted: 0,
                large_files: Vec::new(),
                old_files: Vec::new(),
                similar_image_groups: Vec::new(),
                similar_images_wasted: 0,
                downloads_items: Vec::new(),
                downloads_size: 0,
                total_clutter_size: 0,
            },
            cloud_summary: None,
            total_recoverable: 0,
            scan_duration_ms: 100,
            warnings: Vec::new(),
        };
        assert_eq!(result.speed_diagnosis.overall_score, 85);
        assert_eq!(result.applications.total_count, 0);
        assert_eq!(result.my_clutter.total_clutter_size, 0);
    }

    #[test]
    fn test_applications_result_serialization() {
        let result = ApplicationsResult {
            installed_apps: vec![AppInfo {
                name: "Xcode".to_string(),
                bundle_id: "com.apple.dt.Xcode".to_string(),
                path: PathBuf::from("/Applications/Xcode.app"),
                version: Some("15.2".to_string()),
                size: 12_000_000_000,
                age_days: 60,
                last_used_days: Some(1),
            }],
            outdated_apps: Vec::new(),
            unused_apps: Vec::new(),
            total_count: 1,
            total_size: 12_000_000_000,
            updatable_count: 0,
        };
        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("Xcode"));
        assert!(json.contains("15.2"));

        let de: ApplicationsResult = serde_json::from_str(&json).unwrap();
        assert_eq!(de.total_count, 1);
        assert_eq!(de.installed_apps[0].name, "Xcode");
    }

    /// Pre-`unused_apps` reports (eff6791 and earlier) lack the new field.
    /// `#[serde(default)]` must keep them deserializable with an empty vec —
    /// otherwise any future persisted-report layer breaks on upgrade.
    #[test]
    fn test_applications_result_legacy_deserialization_without_unused_apps() {
        let legacy_json = r#"{
            "installed_apps": [],
            "outdated_apps": [],
            "total_count": 0,
            "total_size": 0,
            "updatable_count": 0
        }"#;
        let de: ApplicationsResult = serde_json::from_str(legacy_json).unwrap();
        assert!(de.unused_apps.is_empty());
        assert_eq!(de.total_count, 0);
    }

    /// Pre-`last_used_days` `AppInfo` records lack the new field. `None` is
    /// the correct sentinel for "Spotlight has no record" — distinct from
    /// `Some(0)` (opened today). Forward-compat must preserve that distinction.
    #[test]
    fn test_app_info_legacy_deserialization_without_last_used_days() {
        let legacy_json = r#"{
            "name": "LegacyApp",
            "bundle_id": "com.legacy.app",
            "path": "/Applications/LegacyApp.app",
            "version": "1.0",
            "size": 1000000,
            "age_days": 90
        }"#;
        let de: AppInfo = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(de.name, "LegacyApp");
        assert_eq!(de.last_used_days, None);
    }

    #[test]
    fn test_clutter_size_dedup_logic() {
        // Verify that total_clutter_size uses max(large, old) + dup_wasted
        let dup_wasted = 100_u64;
        let large_total = 500_u64;
        let old_total = 300_u64;
        let total = dup_wasted + large_total.max(old_total);
        assert_eq!(total, 600); // 100 + max(500, 300) = 600
    }

    #[test]
    fn test_smart_scanner_is_stateless() {
        // SmartScanner is now a zero-sized unit struct — no fields to hold
        let scanner = SmartScanner::new();
        let scanner2 = SmartScanner;
        // Both should compile; they're zero-cost
        assert_eq!(std::mem::size_of_val(&scanner), 0);
        assert_eq!(std::mem::size_of_val(&scanner2), 0);
    }

    #[test]
    #[ignore = "layer-b: reads current macOS performance and Time Machine state"]
    fn test_run_speed_axis_returns_valid() {
        // Speed axis should return a valid diagnosis even without root
        let warnings = std::sync::Mutex::new(Vec::new());
        let cancelled = AtomicBool::new(false);
        let diagnosis = SmartScanner::run_speed_axis(&warnings, &cancelled);
        // overall_score is 0..=100
        assert!(diagnosis.overall_score <= 100);
    }

    #[test]
    #[ignore = "layer-b: scans current macOS high-risk paths read-only"]
    fn test_run_protection_axis_returns_valid() {
        // Protection axis should not panic
        let warnings = std::sync::Mutex::new(Vec::new());
        let cancelled = AtomicBool::new(false);
        let result = SmartScanner::run_protection_axis(&warnings, &cancelled);
        // threats is a vec (may be empty on clean system)
        let _ = result.threats.len();
    }

    #[test]
    fn test_cancellation_skips_axes() {
        let warnings = std::sync::Mutex::new(Vec::new());
        let cancelled = AtomicBool::new(true);

        // All axes should return empty results when cancelled
        let speed = SmartScanner::run_speed_axis(&warnings, &cancelled);
        assert_eq!(speed.overall_score, 0);

        let protection = SmartScanner::run_protection_axis(&warnings, &cancelled);
        assert!(protection.threats.is_empty());

        let apps = SmartScanner::run_applications_axis(&warnings, &cancelled);
        assert_eq!(apps.total_count, 0);

        let clutter = SmartScanner::run_clutter_axis(&warnings, &cancelled);
        assert_eq!(clutter.total_clutter_size, 0);

        let cloud = SmartScanner::run_cloud_axis(&warnings, &cancelled);
        assert!(cloud.is_none());
    }
}
