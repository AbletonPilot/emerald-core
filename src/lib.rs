//! # Emerald Core
//!
//! A blazing-fast, memory-safe system optimization engine for macOS.
//!
//! ## Modules
//!
//! - `scanner`: File system scanning and analysis
//! - `cleaner`: Safe file deletion and cleanup
//! - `monitor`: Real-time system monitoring (CPU/RAM/Disk/Battery/Network)
//! - `uninstaller`: Complete app removal
//! - `privacy`: Browser data cleaning
//! - `mail`: Mail attachments cleaner
//! - `trash`: Trash bins management
//! - `startup`: Startup items and login items manager
//! - `speed`: System speed optimization
//! - `tips`: Context-aware optimization tips and recommendations
//! - `updater`: App update checker (Homebrew Cask, MAS, Sparkle)
//! - `cloud`: Cloud storage cleanup (iCloud, Google Drive, OneDrive, Dropbox)
//! - `protection`: Malware and threat detection
//! - `extensions`: macOS extensions and plugins management
//! - `scheduler`: Automated scheduled cleanup via launchd
//! - `models`: Data types and structures
//! - `config`: Configuration management
//! - `utils`: Utility functions
//! - `security`: Read-only Project Security Check (secrets, lockfiles, code patterns)
//! - `ai_workspace`: Read-only metadata of AI coding tools' session stores, by project

#[cfg(all(feature = "app-store", feature = "direct-distribution"))]
compile_error!("app-store and direct-distribution engine features are mutually exclusive");

pub mod activity;
pub mod ai_workspace;
pub mod applications;
pub mod cleaner;
pub mod cloud;
pub mod config;
pub mod extensions;
pub mod ffi;
pub mod mail;
pub mod models;
pub mod monitor;
pub mod privacy;
pub mod protection;
pub mod scanner;
pub mod scheduler;
pub mod security;
pub mod smart_clean;
pub mod smart_scan;
pub mod speed;
pub mod startup;
pub mod system_extensions;
pub mod tips;
pub mod trash;
pub mod uninstaller;
pub mod updater;
pub mod utils;

#[cfg(test)]
mod smart_clean_contract_tests;

// Re-export commonly used types
pub use config::Config;
pub use models::{CleanupResult, ScanResult, SystemInfo};

/// Library version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Application name
pub const APP_NAME: &str = "Emerald Core";

// ─── Shared constants ──────────────────────────────────────────────

/// Seconds in one hour (60 × 60)
pub const SECS_PER_HOUR: u64 = 3_600;

/// Seconds in one day (24 × 60 × 60)
pub const SECS_PER_DAY: u64 = 86_400;

/// Days considered "one year" for heuristic age thresholds
pub const DAYS_PER_YEAR: u64 = 365;

/// Default large file threshold (100 MB)
pub const DEFAULT_LARGE_FILE_THRESHOLD: u64 = 100 * 1024 * 1024;

/// Default mail attachment scan threshold (10 MB)
pub const DEFAULT_MAIL_ATTACHMENT_THRESHOLD: u64 = 10 * 1024 * 1024;

/// Default duplicate file minimum size (1 MB)
pub const DEFAULT_DUPLICATE_MIN_SIZE: u64 = 1024 * 1024;

/// Default I/O buffer size (64 KB)
pub const DEFAULT_IO_BUFFER_SIZE: usize = 64 * 1024;

/// Default shredder overwrite passes
pub const DEFAULT_SHRED_PASSES: usize = 3;

/// Default disk analyzer max depth
pub const DEFAULT_DISK_ANALYZER_MAX_DEPTH: usize = 3;

/// Default CLI display limit for top items
pub const DEFAULT_DISPLAY_LIMIT: usize = 20;

/// Default downloads old threshold (90 days)
pub const DEFAULT_OLD_THRESHOLD_DAYS: u64 = 90;

// ─── Shared score thresholds (speed + tips) ───────────────────────

/// Memory usage thresholds for scoring (percent).
/// Used by both `speed` and `tips` modules to avoid conflicting cutoffs.
pub const MEMORY_THRESHOLD_LOW: f64 = 65.0;
pub const MEMORY_THRESHOLD_HIGH: f64 = 80.0;
pub const MEMORY_THRESHOLD_CRITICAL: f64 = 90.0;

/// Shared score thresholds used by `speed` and `tips` modules.
///
/// Centralizes all magic-number cutoffs so both modules stay in sync.
/// Construct via `ScoreThresholds::default()` for production values,
/// or build custom values for testing / user configuration.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ScoreThresholds {
    // ── Memory (percent) ──
    pub memory_low: f64,
    pub memory_high: f64,
    pub memory_critical: f64,

    // ── Disk (percent) ──
    pub disk_warning: f64,
    pub disk_high: f64,
    pub disk_critical: f64,

    // ── Cache / Logs (MB) ──
    pub cache_moderate_mb: u64,
    pub cache_high_mb: u64,
    pub log_high_mb: u64,

    // ── Startup items (count) ──
    pub startup_moderate: usize,
    pub startup_high: usize,

    // ── Time Machine snapshots (count) ──
    pub tm_snapshot_threshold: usize,

    // ── Maintenance staleness (days) ──
    pub maintenance_stale_days: u64,
    pub maintenance_overdue_days: u64,

    // ── Uptime (days) ──
    pub uptime_moderate_days: u64,
    pub uptime_high_days: u64,

    // ── Battery health (percent) ──
    pub battery_wear: f64,
    pub battery_degraded: f64,
}

impl Default for ScoreThresholds {
    fn default() -> Self {
        Self {
            memory_low: MEMORY_THRESHOLD_LOW,
            memory_high: MEMORY_THRESHOLD_HIGH,
            memory_critical: MEMORY_THRESHOLD_CRITICAL,

            disk_warning: 70.0,
            disk_high: 85.0,
            disk_critical: 95.0,

            cache_moderate_mb: 2_000,
            cache_high_mb: 5_000,
            log_high_mb: 1_000,

            startup_moderate: 8,
            startup_high: 15,

            tm_snapshot_threshold: 5,

            maintenance_stale_days: 7,
            maintenance_overdue_days: 30,

            uptime_moderate_days: 14,
            uptime_high_days: 30,

            battery_wear: 85.0,
            battery_degraded: 70.0,
        }
    }
}

// ─── Cached home directory ─────────────────────────────────────────

/// Returns the user's home directory, cached after first resolution.
///
/// All modules should call this instead of `dirs::home_dir()` directly
/// to avoid redundant system calls. Unit-test builds use a process-scoped
/// temporary home by default so a routine `cargo test --lib` cannot inspect or
/// mutate the developer's personal files. Opt-in Layer B unit tests can set
/// `EMERALD_TEST_USE_REAL_HOME=1` before the first call.
pub fn home_dir() -> Option<std::path::PathBuf> {
    use std::sync::OnceLock;
    static HOME: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    HOME.get_or_init(resolve_home_dir).clone()
}

#[cfg(not(test))]
fn resolve_home_dir() -> Option<std::path::PathBuf> {
    dirs::home_dir()
}

#[cfg(test)]
fn resolve_home_dir() -> Option<std::path::PathBuf> {
    if std::env::var_os("EMERALD_TEST_USE_REAL_HOME").as_deref() == Some(std::ffi::OsStr::new("1"))
    {
        return dirs::home_dir();
    }

    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "emerald-core-test-home-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).ok()?;
    }
    path.canonicalize().ok()
}

#[cfg(test)]
mod home_dir_tests {
    #[test]
    fn unit_tests_use_an_isolated_home_by_default() {
        if std::env::var_os("EMERALD_TEST_USE_REAL_HOME").as_deref()
            == Some(std::ffi::OsStr::new("1"))
        {
            return;
        }

        let home = super::home_dir().expect("test home should be created");
        assert!(home.starts_with(
            std::env::temp_dir()
                .canonicalize()
                .expect("temporary directory should canonicalize")
        ));
        assert!(home
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("emerald-core-test-home-")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(home).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
    }
}

// UniFFI scaffolding setup (generates bindings infrastructure)
uniffi::setup_scaffolding!();
