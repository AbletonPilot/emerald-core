//! Optimization Tips module
//!
//! Analyzes the current system state and generates context-aware
//! optimization recommendations across multiple domains:
//! - Memory management
//! - Disk space and cleanup
//! - Startup performance
//! - System maintenance
//! - Security posture
//! - Battery health (MacBook)
//! - Network performance

use std::path::Path;
use std::sync::Arc;

use crate::utils::{CommandRunner, SystemCommandRunner};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::ScoreThresholds;

pub mod profile;
pub mod rules;

pub use profile::{TipsPreset, TipsProfile};

// ─── Enums ───────────────────────────────────────────────────────────────────

/// Category of an optimization tip
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TipCategory {
    /// Memory-related tips (RAM usage, swap pressure)
    Memory,
    /// Disk space and storage tips
    DiskSpace,
    /// Cleanup suggestions (caches, logs, temp files)
    Cleanup,
    /// Startup performance (login items, launch agents)
    Startup,
    /// System maintenance (scripts, permissions, spotlight)
    Maintenance,
    /// Security and protection tips
    Security,
    /// Battery health tips (MacBook only)
    Battery,
    /// Network optimization
    Network,
    /// Application management
    Applications,
}

impl TipCategory {
    pub fn name(&self) -> &str {
        match self {
            Self::Memory => "Memory",
            Self::DiskSpace => "Disk Space",
            Self::Cleanup => "Cleanup",
            Self::Startup => "Startup",
            Self::Maintenance => "Maintenance",
            Self::Security => "Security",
            Self::Battery => "Battery",
            Self::Network => "Network",
            Self::Applications => "Applications",
        }
    }

    pub fn icon(&self) -> &str {
        match self {
            Self::Memory => "🧠",
            Self::DiskSpace => "💾",
            Self::Cleanup => "🧹",
            Self::Startup => "🚀",
            Self::Maintenance => "🔧",
            Self::Security => "🛡️",
            Self::Battery => "🔋",
            Self::Network => "📶",
            Self::Applications => "📱",
        }
    }
}

impl std::fmt::Display for TipCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.icon(), self.name())
    }
}

/// Priority level for a tip
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum TipPriority {
    Low,
    Medium,
    High,
    Critical,
}

impl TipPriority {
    pub fn icon(&self) -> &str {
        match self {
            Self::Low => "💡",
            Self::Medium => "⚡",
            Self::High => "⚠️",
            Self::Critical => "🚨",
        }
    }
}

impl std::fmt::Display for TipPriority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Low => write!(f, "Low"),
            Self::Medium => write!(f, "Medium"),
            Self::High => write!(f, "High"),
            Self::Critical => write!(f, "Critical"),
        }
    }
}

// ─── Data Structures ─────────────────────────────────────────────────────────

/// A single optimization tip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tip {
    pub category: TipCategory,
    pub priority: TipPriority,
    pub title: String,
    pub description: String,
    /// Suggested CLI command or action
    pub action: String,
}

/// Summary of all optimization tips
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TipsReport {
    pub tips: Vec<Tip>,
    /// Overall health score (0–100, higher is better)
    pub health_score: u8,
    /// System snapshot used for analysis
    pub snapshot: SystemSnapshot,
}

/// Lightweight system snapshot for tip generation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemSnapshot {
    pub memory_usage_percent: f64,
    pub memory_available_bytes: u64,
    pub disk_usage_percent: f64,
    pub disk_available_bytes: u64,
    pub login_items_count: usize,
    pub uptime_days: u64,
    pub maintenance_stale_days: Option<u64>,
    pub tm_snapshot_count: usize,
    pub has_battery: bool,
    pub battery_health_percent: Option<f64>,
    pub cache_size_bytes: u64,
    pub log_size_bytes: u64,
}

// ─── Engine ──────────────────────────────────────────────────────────────────

/// Optimization tips engine
///
/// Analyzes the current system state across multiple domains and generates
/// context-aware, prioritized optimization recommendations.
#[derive(Clone)]
pub struct TipsEngine {
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for TipsEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TipsEngine")
            // `runner` is a trait object — show only its presence, not contents.
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Default for TipsEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TipsEngine {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`TipsEngine`] with a caller-supplied [`CommandRunner`].
    ///
    /// Unit tests stage a `MockRunner` here to drive `tmutil` / `ioreg` /
    /// `spctl` / `defaults` without shelling out. Production code uses
    /// [`Self::new`] which injects the default
    /// [`crate::utils::SystemCommandRunner`].
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    /// Generate optimization tips with default thresholds.
    pub fn generate_tips(&self) -> Result<TipsReport> {
        self.generate_tips_with_thresholds(&ScoreThresholds::default())
    }

    /// Generate optimization tips with the supplied [`ScoreThresholds`],
    /// with every category enabled. Preserved for callers that want a
    /// raw-threshold surface without touching the profile layer.
    pub fn generate_tips_with_thresholds(
        &self,
        thresholds: &ScoreThresholds,
    ) -> Result<TipsReport> {
        let profile = TipsProfile::default().with_thresholds(thresholds.clone());
        self.generate_tips_with_profile(&profile)
    }

    /// Generate tips using a full [`TipsProfile`] — preset thresholds +
    /// per-category enable flags. Disabled categories skip both their
    /// tip push and their health-score deduction.
    pub fn generate_tips_with_profile(&self, profile: &TipsProfile) -> Result<TipsReport> {
        info!(
            "Generating optimization tips (preset={:?})",
            profile.preset()
        );
        let snapshot = self.collect_snapshot()?;
        let mut tips = Vec::new();
        let mut score: i32 = 100;
        let thresholds = profile.thresholds();

        if profile.is_category_enabled(TipCategory::Memory) {
            self.check_memory(&snapshot, &mut tips, &mut score, thresholds);
        }
        if profile.is_category_enabled(TipCategory::DiskSpace) {
            self.check_disk_space(&snapshot, &mut tips, &mut score, thresholds);
        }
        if profile.is_category_enabled(TipCategory::Cleanup) {
            self.check_cleanup(&snapshot, &mut tips, &mut score, thresholds);
        }
        if profile.is_category_enabled(TipCategory::Startup) {
            self.check_startup(&snapshot, &mut tips, &mut score, thresholds);
        }
        if profile.is_category_enabled(TipCategory::Maintenance) {
            self.check_maintenance(&snapshot, &mut tips, &mut score, thresholds);
            // Uptime rule pushes into the Maintenance category — gate it
            // on the same toggle so the UI never gets orphaned tips.
            self.check_uptime(&snapshot, &mut tips, &mut score, thresholds);
        }
        if profile.is_category_enabled(TipCategory::Security) {
            self.check_security(&mut tips, &mut score);
        }
        if profile.is_category_enabled(TipCategory::Battery) {
            self.check_battery(&snapshot, &mut tips, &mut score, thresholds);
        }

        // Sort: Critical first, then High, Medium, Low.
        tips.sort_by_key(|b| std::cmp::Reverse(b.priority));

        let health_score = score.clamp(0, 100) as u8;

        info!(
            "Generated {} tips, health score: {}",
            tips.len(),
            health_score
        );

        Ok(TipsReport {
            tips,
            health_score,
            snapshot,
        })
    }

    /// Collect a lightweight system snapshot
    fn collect_snapshot(&self) -> Result<SystemSnapshot> {
        let sys = sysinfo::System::new_all();

        // Memory
        let total_mem = sys.total_memory();
        let used_mem = sys.used_memory();
        let available_mem = total_mem.saturating_sub(used_mem);
        let mem_usage = if total_mem > 0 {
            (used_mem as f64 / total_mem as f64) * 100.0
        } else {
            0.0
        };

        // Disk
        let disks = sysinfo::Disks::new_with_refreshed_list();
        let (mut disk_usage, mut disk_available) = (0.0, 0u64);
        for disk in disks.list() {
            if disk.mount_point() == Path::new("/") {
                let total = disk.total_space();
                let available = disk.available_space();
                disk_available = available;
                if total > 0 {
                    disk_usage = ((total - available) as f64 / total as f64) * 100.0;
                }
                break;
            }
        }

        // Login items count
        let login_items_count = Self::count_login_items();

        // Uptime
        let uptime_secs = sysinfo::System::uptime();
        let uptime_days = uptime_secs / crate::SECS_PER_DAY;

        // Maintenance staleness
        let maintenance_stale_days = Self::check_maintenance_staleness();

        // Time Machine snapshots
        let tm_snapshot_count = self.count_tm_snapshots();

        // Battery
        let (has_battery, battery_health) = self.check_battery_health();

        // Cache + log sizes
        let cache_size = Self::estimate_cache_size();
        let log_size = Self::estimate_log_size();

        Ok(SystemSnapshot {
            memory_usage_percent: mem_usage,
            memory_available_bytes: available_mem,
            disk_usage_percent: disk_usage,
            disk_available_bytes: disk_available,
            login_items_count,
            uptime_days,
            maintenance_stale_days,
            tm_snapshot_count,
            has_battery,
            battery_health_percent: battery_health,
            cache_size_bytes: cache_size,
            log_size_bytes: log_size,
        })
    }

    // ─── Check Functions ─────────────────────────────────────────────────────
    //
    // These are thin delegators to the per-category modules in [`rules`]. They
    // keep the existing call sites (including tests) working after the file
    // split. New rule code belongs in `rules/<category>.rs`, not here.

    fn check_memory(
        &self,
        snap: &SystemSnapshot,
        tips: &mut Vec<Tip>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) {
        rules::memory::check(snap, tips, score, thresholds);
    }

    fn check_disk_space(
        &self,
        snap: &SystemSnapshot,
        tips: &mut Vec<Tip>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) {
        rules::disk::check(snap, tips, score, thresholds);
    }

    fn check_cleanup(
        &self,
        snap: &SystemSnapshot,
        tips: &mut Vec<Tip>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) {
        rules::cleanup::check(snap, tips, score, thresholds);
    }

    fn check_startup(
        &self,
        snap: &SystemSnapshot,
        tips: &mut Vec<Tip>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) {
        rules::startup::check(snap, tips, score, thresholds);
    }

    fn check_maintenance(
        &self,
        snap: &SystemSnapshot,
        tips: &mut Vec<Tip>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) {
        rules::maintenance::check(snap, tips, score, thresholds);
    }

    fn check_security(&self, tips: &mut Vec<Tip>, score: &mut i32) {
        rules::security::check(self.runner.as_ref(), tips, score);
    }

    fn check_battery(
        &self,
        snap: &SystemSnapshot,
        tips: &mut Vec<Tip>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) {
        rules::battery::check(snap, tips, score, thresholds);
    }

    fn check_uptime(
        &self,
        snap: &SystemSnapshot,
        tips: &mut Vec<Tip>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) {
        rules::uptime::check(snap, tips, score, thresholds);
    }

    // ─── System Data Collectors ──────────────────────────────────────────────

    fn count_login_items() -> usize {
        let mut count = 0;
        let home = match crate::home_dir() {
            Some(h) => h,
            None => return 0,
        };
        let agents_dir = home.join("Library/LaunchAgents");
        if let Ok(entries) = std::fs::read_dir(&agents_dir) {
            count += entries
                .filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "plist"))
                .count();
        }
        count
    }

    fn check_maintenance_staleness() -> Option<u64> {
        let daily_log = Path::new("/var/log/daily.out");
        let metadata = daily_log.metadata().ok()?;
        let modified = metadata.modified().ok()?;
        let elapsed = modified.elapsed().ok()?;
        Some(elapsed.as_secs() / crate::SECS_PER_DAY)
    }

    fn count_tm_snapshots(&self) -> usize {
        let output = match self.runner.run("tmutil", &["listlocalsnapshots", "/"]) {
            Ok(o) if o.success => o,
            _ => return 0,
        };
        output
            .stdout_str()
            .lines()
            .filter(|line| line.contains("com.apple.TimeMachine"))
            .count()
    }

    fn check_battery_health(&self) -> (bool, Option<f64>) {
        let output = match self
            .runner
            .run("ioreg", &["-r", "-c", "AppleSmartBattery", "-w", "0"])
        {
            Ok(o) if o.success => o,
            _ => return (false, None),
        };
        let stdout = output.stdout_str();
        if stdout.trim().is_empty() {
            return (false, None);
        }

        let mut max_capacity: Option<f64> = None;
        let mut design_capacity: Option<f64> = None;
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.contains("\"MaxCapacity\"") {
                if let Some(val) = Self::extract_ioreg_int(trimmed) {
                    max_capacity = Some(val as f64);
                }
            } else if trimmed.contains("\"DesignCapacity\"") {
                if let Some(val) = Self::extract_ioreg_int(trimmed) {
                    design_capacity = Some(val as f64);
                }
            }
        }

        match (max_capacity, design_capacity) {
            (Some(max), Some(design)) if design > 0.0 => (true, Some((max / design) * 100.0)),
            _ => (true, None), // Battery exists but can't determine health
        }
    }

    fn extract_ioreg_int(line: &str) -> Option<i64> {
        // Format: "Key" = value
        let parts: Vec<&str> = line.splitn(2, '=').collect();
        if parts.len() == 2 {
            parts[1].trim().parse::<i64>().ok()
        } else {
            None
        }
    }

    fn estimate_cache_size() -> u64 {
        let home = match crate::home_dir() {
            Some(h) => h,
            None => return 0,
        };
        let cache_dir = home.join("Library/Caches");
        Self::dir_size(&cache_dir)
    }

    fn estimate_log_size() -> u64 {
        let home = match crate::home_dir() {
            Some(h) => h,
            None => return 0,
        };
        let log_dir = home.join("Library/Logs");
        Self::dir_size(&log_dir)
    }

    fn dir_size(path: &Path) -> u64 {
        if !path.is_dir() {
            return 0;
        }
        let mut total = 0u64;
        // Use shallow enumeration (immediate children only) to keep it fast
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries.filter_map(|e| e.ok()) {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        total += meta.len();
                    } else if meta.is_dir() {
                        // One level of recursion for accuracy
                        if let Ok(sub_entries) = std::fs::read_dir(entry.path()) {
                            for sub in sub_entries.filter_map(|e| e.ok()) {
                                if let Ok(m) = sub.metadata() {
                                    if m.is_file() {
                                        total += m.len();
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        total
    }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tip_category_name() {
        assert_eq!(TipCategory::Memory.name(), "Memory");
        assert_eq!(TipCategory::DiskSpace.name(), "Disk Space");
        assert_eq!(TipCategory::Cleanup.name(), "Cleanup");
        assert_eq!(TipCategory::Startup.name(), "Startup");
        assert_eq!(TipCategory::Maintenance.name(), "Maintenance");
        assert_eq!(TipCategory::Security.name(), "Security");
        assert_eq!(TipCategory::Battery.name(), "Battery");
        assert_eq!(TipCategory::Network.name(), "Network");
        assert_eq!(TipCategory::Applications.name(), "Applications");
    }

    #[test]
    fn test_tip_category_icon() {
        assert_eq!(TipCategory::Memory.icon(), "🧠");
        assert_eq!(TipCategory::DiskSpace.icon(), "💾");
        assert_eq!(TipCategory::Security.icon(), "🛡️");
        assert_eq!(TipCategory::Battery.icon(), "🔋");
    }

    #[test]
    fn test_tip_category_display() {
        let display = format!("{}", TipCategory::Memory);
        assert!(display.contains("Memory"));
        assert!(display.contains("🧠"));
    }

    #[test]
    fn test_tip_priority_ordering() {
        assert!(TipPriority::Critical > TipPriority::High);
        assert!(TipPriority::High > TipPriority::Medium);
        assert!(TipPriority::Medium > TipPriority::Low);
    }

    #[test]
    fn test_tip_priority_display() {
        assert_eq!(format!("{}", TipPriority::Low), "Low");
        assert_eq!(format!("{}", TipPriority::Medium), "Medium");
        assert_eq!(format!("{}", TipPriority::High), "High");
        assert_eq!(format!("{}", TipPriority::Critical), "Critical");
    }

    #[test]
    fn test_tip_priority_icon() {
        assert_eq!(TipPriority::Low.icon(), "💡");
        assert_eq!(TipPriority::Critical.icon(), "🚨");
    }

    #[test]
    fn test_tip_category_serde_roundtrip() {
        let category = TipCategory::Memory;
        let json = serde_json::to_string(&category).unwrap();
        let deserialized: TipCategory = serde_json::from_str(&json).unwrap();
        assert_eq!(category, deserialized);
    }

    #[test]
    fn test_tip_priority_serde_roundtrip() {
        let priority = TipPriority::High;
        let json = serde_json::to_string(&priority).unwrap();
        let deserialized: TipPriority = serde_json::from_str(&json).unwrap();
        assert_eq!(priority, deserialized);
    }

    #[test]
    fn test_tip_serde_roundtrip() {
        let tip = Tip {
            category: TipCategory::Memory,
            priority: TipPriority::Critical,
            title: "Test tip".into(),
            description: "Test description".into(),
            action: "test command".into(),
        };
        let json = serde_json::to_string(&tip).unwrap();
        let deserialized: Tip = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.title, "Test tip");
        assert_eq!(deserialized.category, TipCategory::Memory);
        assert_eq!(deserialized.priority, TipPriority::Critical);
    }

    #[test]
    fn test_tips_report_serde() {
        let report = TipsReport {
            tips: vec![Tip {
                category: TipCategory::DiskSpace,
                priority: TipPriority::Medium,
                title: "Disk tip".into(),
                description: "Desc".into(),
                action: "action".into(),
            }],
            health_score: 85,
            snapshot: SystemSnapshot {
                memory_usage_percent: 60.0,
                memory_available_bytes: 8_000_000_000,
                disk_usage_percent: 70.0,
                disk_available_bytes: 100_000_000_000,
                login_items_count: 5,
                uptime_days: 3,
                maintenance_stale_days: Some(2),
                tm_snapshot_count: 1,
                has_battery: false,
                battery_health_percent: None,
                cache_size_bytes: 500_000_000,
                log_size_bytes: 50_000_000,
            },
        };
        let json = serde_json::to_string(&report).unwrap();
        let de: TipsReport = serde_json::from_str(&json).unwrap();
        assert_eq!(de.health_score, 85);
        assert_eq!(de.tips.len(), 1);
    }

    #[test]
    #[ignore = "layer-b: reads current macOS health and security state"]
    fn test_generate_tips_runs() {
        let engine = TipsEngine::new();
        let report = engine.generate_tips().unwrap();
        assert!(report.health_score <= 100);
        // Should always have at least the security malware scan tip
        assert!(!report.tips.is_empty());
    }

    #[test]
    fn test_generate_tips_sorted_by_priority() {
        let engine = TipsEngine::new();
        let report = engine.generate_tips().unwrap();
        for window in report.tips.windows(2) {
            assert!(window[0].priority >= window[1].priority);
        }
    }

    #[test]
    fn test_check_memory_critical() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 95.0,
            memory_available_bytes: 500_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 3,
            uptime_days: 1,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_memory(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].priority, TipPriority::Critical);
        assert_eq!(tips[0].category, TipCategory::Memory);
        assert_eq!(score, 80);
    }

    #[test]
    fn test_check_memory_high() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 85.0,
            memory_available_bytes: 2_000_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 0,
            uptime_days: 0,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_memory(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].priority, TipPriority::High);
        assert_eq!(score, 88);
    }

    #[test]
    fn test_check_memory_normal() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 40.0,
            memory_available_bytes: 10_000_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 0,
            uptime_days: 0,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_memory(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert!(tips.is_empty());
        assert_eq!(score, 100);
    }

    #[test]
    fn test_check_disk_space_critical() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 30.0,
            memory_available_bytes: 10_000_000_000,
            disk_usage_percent: 97.0,
            disk_available_bytes: 5_000_000_000,
            login_items_count: 0,
            uptime_days: 0,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_disk_space(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].priority, TipPriority::Critical);
        assert_eq!(score, 75);
    }

    #[test]
    fn test_check_disk_space_with_tm_snapshots() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 30.0,
            memory_available_bytes: 10_000_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 0,
            uptime_days: 0,
            maintenance_stale_days: None,
            tm_snapshot_count: 10,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_disk_space(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert_eq!(tips.len(), 1); // Only TM snapshot tip (disk usage normal)
        assert_eq!(tips[0].category, TipCategory::DiskSpace);
        assert!(tips[0].title.contains("Time Machine"));
        assert_eq!(score, 92);
    }

    #[test]
    fn test_check_startup_many_items() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 30.0,
            memory_available_bytes: 10_000_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 20,
            uptime_days: 0,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_startup(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].priority, TipPriority::High);
        assert_eq!(score, 85);
    }

    #[test]
    fn test_check_maintenance_stale() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 30.0,
            memory_available_bytes: 10_000_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 0,
            uptime_days: 0,
            maintenance_stale_days: Some(45),
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_maintenance(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].priority, TipPriority::High);
        assert_eq!(score, 85);
    }

    #[test]
    fn test_check_battery_degraded() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 30.0,
            memory_available_bytes: 10_000_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 0,
            uptime_days: 0,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: true,
            battery_health_percent: Some(65.0),
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_battery(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].priority, TipPriority::High);
        assert_eq!(score, 90);
    }

    #[test]
    fn test_check_battery_no_battery() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 30.0,
            memory_available_bytes: 10_000_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 0,
            uptime_days: 0,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_battery(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert!(tips.is_empty());
        assert_eq!(score, 100);
    }

    #[test]
    fn test_check_uptime_long() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 30.0,
            memory_available_bytes: 10_000_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 0,
            uptime_days: 35,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_uptime(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].category, TipCategory::Maintenance);
        assert_eq!(score, 90);
    }

    #[test]
    fn test_check_cleanup_large_cache() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 30.0,
            memory_available_bytes: 10_000_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 0,
            uptime_days: 0,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 6_000_000_000, // 6 GB
            log_size_bytes: 0,
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_cleanup(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].priority, TipPriority::High);
        assert_eq!(score, 90);
    }

    #[test]
    fn test_check_cleanup_large_logs() {
        let engine = TipsEngine::new();
        let snap = SystemSnapshot {
            memory_usage_percent: 30.0,
            memory_available_bytes: 10_000_000_000,
            disk_usage_percent: 50.0,
            disk_available_bytes: 200_000_000_000,
            login_items_count: 0,
            uptime_days: 0,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 2_000_000_000, // 2 GB
        };
        let mut tips = Vec::new();
        let mut score = 100;
        engine.check_cleanup(&snap, &mut tips, &mut score, &ScoreThresholds::default());
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].priority, TipPriority::Medium);
        assert_eq!(score, 95);
    }

    #[test]
    fn test_tips_engine_default() {
        let engine = TipsEngine::default();
        let report = engine.generate_tips().unwrap();
        assert!(report.health_score <= 100);
    }

    #[test]
    fn test_system_snapshot_fields() {
        let snap = SystemSnapshot {
            memory_usage_percent: 55.0,
            memory_available_bytes: 8_000_000_000,
            disk_usage_percent: 60.0,
            disk_available_bytes: 150_000_000_000,
            login_items_count: 5,
            uptime_days: 7,
            maintenance_stale_days: Some(3),
            tm_snapshot_count: 2,
            has_battery: true,
            battery_health_percent: Some(92.5),
            cache_size_bytes: 1_000_000_000,
            log_size_bytes: 100_000_000,
        };
        assert_eq!(snap.memory_usage_percent, 55.0);
        assert_eq!(snap.disk_available_bytes, 150_000_000_000);
        assert_eq!(snap.login_items_count, 5);
        assert!(snap.has_battery);
        assert_eq!(snap.battery_health_percent, Some(92.5));
    }

    #[test]
    fn test_extract_ioreg_int_valid() {
        assert_eq!(
            TipsEngine::extract_ioreg_int("\"MaxCapacity\" = 5000"),
            Some(5000)
        );
        assert_eq!(
            TipsEngine::extract_ioreg_int("\"DesignCapacity\" = 6000"),
            Some(6000)
        );
    }

    #[test]
    fn test_extract_ioreg_int_invalid() {
        assert_eq!(TipsEngine::extract_ioreg_int("no equals sign"), None);
        assert_eq!(
            TipsEngine::extract_ioreg_int("\"Key\" = not_a_number"),
            None
        );
    }

    #[test]
    fn test_generate_tips_with_profile_disables_category() {
        // A snapshot that would normally trigger a Critical memory tip
        // (-20 score) and a large-cache Cleanup tip (-10 score).
        let engine = TipsEngine::new();
        let profile = TipsProfile::balanced().without_category(TipCategory::Memory);
        let thresholds = ScoreThresholds::default();

        let mut with_memory_tips = Vec::new();
        let mut with_memory_score = 100;
        let snap = SystemSnapshot {
            memory_usage_percent: 95.0,
            memory_available_bytes: 500_000_000,
            disk_usage_percent: 30.0,
            disk_available_bytes: 300_000_000_000,
            login_items_count: 0,
            uptime_days: 0,
            maintenance_stale_days: None,
            tm_snapshot_count: 0,
            has_battery: false,
            battery_health_percent: None,
            cache_size_bytes: 0,
            log_size_bytes: 0,
        };

        // Simulate what generate_tips_with_profile does when Memory is
        // disabled: Memory check is skipped entirely.
        if profile.is_category_enabled(TipCategory::Memory) {
            engine.check_memory(
                &snap,
                &mut with_memory_tips,
                &mut with_memory_score,
                &thresholds,
            );
        }
        assert!(
            with_memory_tips.is_empty(),
            "disabled Memory category should not push tips"
        );
        assert_eq!(
            with_memory_score, 100,
            "disabled category should not deduct from score"
        );
    }

    #[test]
    fn test_profile_preset_changes_thresholds() {
        let dev = TipsProfile::developer();
        // Consumer tightens memory; developer loosens it.
        assert!(dev.thresholds().memory_high > TipsProfile::consumer().thresholds().memory_high);
        // Both should still pass a smoke generate_tips_with_profile.
        let engine = TipsEngine::new();
        let _ = engine.generate_tips_with_profile(&dev).unwrap();
        let _ = engine
            .generate_tips_with_profile(&TipsProfile::consumer())
            .unwrap();
    }

    #[test]
    fn test_all_categories_covered() {
        // Ensure all TipCategory variants have name() and icon()
        let categories = [
            TipCategory::Memory,
            TipCategory::DiskSpace,
            TipCategory::Cleanup,
            TipCategory::Startup,
            TipCategory::Maintenance,
            TipCategory::Security,
            TipCategory::Battery,
            TipCategory::Network,
            TipCategory::Applications,
        ];
        for cat in &categories {
            assert!(!cat.name().is_empty());
            assert!(!cat.icon().is_empty());
            let display = format!("{cat}");
            assert!(!display.is_empty());
        }
    }

    // ────────────────────────────────────────────────────────────
    // CommandRunner DI — mock-backed unit tests
    // ────────────────────────────────────────────────────────────

    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    const TMUTIL_THREE_SNAPSHOTS: &str = "Snapshots for volume group containing disk /:
com.apple.TimeMachine.2026-04-22-090000.local
com.apple.TimeMachine.2026-04-23-090000.local
com.apple.TimeMachine.2026-04-24-090000.local
";

    const IOREG_BATTERY_HEALTHY: &str = r#"+-o AppleSmartBattery  <class AppleSmartBattery, ...>
    {
      "MaxCapacity" = 4850
      "DesignCapacity" = 5000
      "CycleCount" = 120
    }
"#;

    #[test]
    fn count_tm_snapshots_parses_com_apple_timemachine_lines() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == "tmutil" && args == ["listlocalsnapshots", "/"])
            .times(1)
            .named("tmutil listlocalsnapshots /")
            .returns_ok(TMUTIL_THREE_SNAPSHOTS);

        let engine = TipsEngine::with_runner(mock.clone());
        assert_eq!(engine.count_tm_snapshots(), 3);
        mock.verify_all_consumed();
    }

    #[test]
    fn count_tm_snapshots_zero_on_tmutil_failure() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == "tmutil")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"not a Time Machine-enabled volume".to_vec(),
                })
            });

        let engine = TipsEngine::with_runner(mock.clone());
        assert_eq!(engine.count_tm_snapshots(), 0);
        mock.verify_all_consumed();
    }

    #[test]
    fn count_tm_snapshots_ignores_non_timemachine_lines() {
        // Output contains extra non-snapshot lines — only com.apple.TimeMachine
        // entries should be counted.
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == "tmutil").times(1).returns_ok(
            "Snapshots for /:\ncom.apple.TimeMachine.2026-04-24-090000.local\nsome other line\n",
        );

        let engine = TipsEngine::with_runner(mock.clone());
        assert_eq!(engine.count_tm_snapshots(), 1);
        mock.verify_all_consumed();
    }

    #[test]
    fn check_battery_health_computes_percentage_from_ioreg_capacities() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| {
            prog == "ioreg" && args == ["-r", "-c", "AppleSmartBattery", "-w", "0"]
        })
        .times(1)
        .named("ioreg AppleSmartBattery")
        .returns_ok(IOREG_BATTERY_HEALTHY);

        let engine = TipsEngine::with_runner(mock.clone());
        let (has_battery, health) = engine.check_battery_health();
        assert!(has_battery);
        let pct = health.expect("healthy battery should report percentage");
        // 4850 / 5000 = 97.0%
        assert!((pct - 97.0).abs() < 0.01, "unexpected pct: {pct}");
        mock.verify_all_consumed();
    }

    #[test]
    fn check_battery_health_desktop_reports_no_battery() {
        // Desktop Macs (no AppleSmartBattery) → ioreg succeeds but empty stdout.
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == "ioreg")
            .times(1)
            .returns_ok("\n");

        let engine = TipsEngine::with_runner(mock.clone());
        let (has_battery, health) = engine.check_battery_health();
        assert!(!has_battery);
        assert!(health.is_none());
        mock.verify_all_consumed();
    }

    #[test]
    fn check_battery_health_battery_present_but_unparseable() {
        // ioreg prints a line mentioning AppleSmartBattery but without MaxCapacity/
        // DesignCapacity integers → battery detected, health unknown.
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == "ioreg")
            .times(1)
            .returns_ok("+-o AppleSmartBattery\n    { \"Vendor\" = \"DP\" }\n");

        let engine = TipsEngine::with_runner(mock.clone());
        let (has_battery, health) = engine.check_battery_health();
        assert!(has_battery);
        assert!(health.is_none());
        mock.verify_all_consumed();
    }

    #[test]
    fn check_battery_health_ioreg_failure_reports_no_battery() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == "ioreg")
            .times(1)
            .returns(|_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "ioreg missing",
                ))
            });

        let engine = TipsEngine::with_runner(mock.clone());
        let (has_battery, health) = engine.check_battery_health();
        assert!(!has_battery);
        assert!(health.is_none());
        mock.verify_all_consumed();
    }
}
