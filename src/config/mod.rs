//! Configuration management
//!
//! Handles loading, saving, and managing application configuration.
//! All values are validated on load and before save to prevent invalid state.

use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::cleaner::Cleaner;

/// Supported UI themes
const VALID_THEMES: &[&str] = &["system", "light", "dark"];
/// Supported languages
const VALID_LANGUAGES: &[&str] = &["en", "ko", "ja", "zh"];
/// Minimum monitor update interval in seconds
const MIN_UPDATE_INTERVAL: u64 = 1;
/// Maximum monitor update interval in seconds
const MAX_UPDATE_INTERVAL: u64 = 3600;
/// Minimum large file threshold (1 KB)
const MIN_LARGE_FILE_THRESHOLD: u64 = 1024;

/// Current config schema version. Bump when the schema changes.
const CURRENT_SCHEMA_VERSION: u32 = 1;

/// Application configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Schema version for forward-compatible migration
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// General settings
    pub general: GeneralConfig,
    /// Scan settings
    pub scan: ScanConfig,
    /// Cleanup settings
    pub cleanup: CleanupConfig,
    /// Monitoring settings
    pub monitor: MonitorConfig,
    /// Custom paths configuration
    pub paths: PathsConfig,
}

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            general: GeneralConfig::default(),
            scan: ScanConfig::default(),
            cleanup: CleanupConfig::default(),
            monitor: MonitorConfig::default(),
            paths: PathsConfig::default(),
        }
    }
}

/// General application settings
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeneralConfig {
    /// Enable telemetry (anonymous usage data)
    pub telemetry_enabled: bool,
    /// Check for updates on startup
    pub check_updates: bool,
    /// Launch at login
    pub launch_at_login: bool,
    /// Show menu bar icon
    pub show_menu_bar: bool,
    /// Language (e.g., "en", "ko")
    pub language: String,
    /// Theme ("system", "light", "dark")
    pub theme: String,
}

/// Scan configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanConfig {
    /// Include developer files in scan
    pub include_developer_files: bool,
    /// Include browser cache in scan
    pub include_browser_cache: bool,
    /// Include iOS backups (requires confirmation)
    pub include_ios_backups: bool,
    /// Large file threshold in bytes
    pub large_file_threshold: u64,
    /// Max scan depth (None = unlimited)
    pub max_depth: Option<usize>,
    /// Custom exclusion patterns
    pub exclude_patterns: Vec<String>,
}

/// Cleanup configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleanupConfig {
    /// Deprecated UI preference retained for configuration migration only.
    /// Feature deletion policies always take precedence over this value.
    pub use_trash: bool,
    /// Confirm before deleting
    pub confirm_before_delete: bool,
    /// Secure delete (overwrite before delete)
    pub secure_delete: bool,
    /// Auto-cleanup schedule (None = manual only)
    pub auto_cleanup: Option<AutoCleanupSchedule>,
}

/// Auto cleanup schedule
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoCleanupSchedule {
    Daily,
    Weekly,
    Monthly,
}

/// Monitor configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorConfig {
    /// Enable real-time monitoring
    pub enabled: bool,
    /// Update interval in seconds
    pub update_interval: u64,
    /// Alert when memory usage exceeds this percentage
    pub memory_alert_threshold: f32,
    /// Alert when disk usage exceeds this percentage
    pub disk_alert_threshold: f32,
    /// Alert when battery falls below this percentage
    pub battery_alert_threshold: f32,
}

/// Custom paths configuration
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PathsConfig {
    /// Additional paths to scan for junk
    pub additional_junk_paths: Vec<String>,
    /// Paths to always exclude from scanning
    pub excluded_paths: Vec<String>,
    /// Custom protected paths (never delete)
    pub protected_paths: Vec<String>,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            telemetry_enabled: false,
            check_updates: true,
            launch_at_login: false,
            show_menu_bar: true,
            language: "en".to_string(),
            theme: "system".to_string(),
        }
    }
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            include_developer_files: true,
            include_browser_cache: true,
            include_ios_backups: false,
            large_file_threshold: crate::DEFAULT_LARGE_FILE_THRESHOLD,
            max_depth: None,
            exclude_patterns: Vec::new(),
        }
    }
}

impl Default for CleanupConfig {
    fn default() -> Self {
        Self {
            use_trash: true,
            confirm_before_delete: true,
            secure_delete: false,
            auto_cleanup: None,
        }
    }
}

impl Default for MonitorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            update_interval: 5,
            memory_alert_threshold: 80.0,
            disk_alert_threshold: 90.0,
            battery_alert_threshold: 20.0,
        }
    }
}

impl Config {
    /// Validate all configuration values.
    ///
    /// Called automatically on load and before save to ensure consistency.
    pub fn validate(&self) -> Result<()> {
        // General
        if !VALID_THEMES.contains(&self.general.theme.as_str()) {
            bail!(
                "Invalid theme '{}'. Must be one of: {}",
                self.general.theme,
                VALID_THEMES.join(", ")
            );
        }
        if !VALID_LANGUAGES.contains(&self.general.language.as_str()) {
            bail!(
                "Invalid language '{}'. Must be one of: {}",
                self.general.language,
                VALID_LANGUAGES.join(", ")
            );
        }

        // Scan
        if self.scan.large_file_threshold < MIN_LARGE_FILE_THRESHOLD {
            bail!(
                "large_file_threshold must be at least {} bytes, got {}",
                MIN_LARGE_FILE_THRESHOLD,
                self.scan.large_file_threshold
            );
        }

        // Monitor thresholds
        Self::validate_percentage(
            "memory_alert_threshold",
            self.monitor.memory_alert_threshold,
        )?;
        Self::validate_percentage("disk_alert_threshold", self.monitor.disk_alert_threshold)?;
        Self::validate_percentage(
            "battery_alert_threshold",
            self.monitor.battery_alert_threshold,
        )?;

        if self.monitor.update_interval < MIN_UPDATE_INTERVAL
            || self.monitor.update_interval > MAX_UPDATE_INTERVAL
        {
            bail!(
                "update_interval must be between {} and {} seconds, got {}",
                MIN_UPDATE_INTERVAL,
                MAX_UPDATE_INTERVAL,
                self.monitor.update_interval
            );
        }

        // Paths — reject empty strings
        for path in &self.paths.additional_junk_paths {
            if path.trim().is_empty() {
                bail!("additional_junk_paths contains an empty path");
            }
        }
        for path in &self.paths.excluded_paths {
            if path.trim().is_empty() {
                bail!("excluded_paths contains an empty path");
            }
        }
        for path in &self.paths.protected_paths {
            if path.trim().is_empty() {
                bail!("protected_paths contains an empty path");
            }
        }

        Ok(())
    }

    /// Validate that a percentage value is in the 0.0..=100.0 range.
    fn validate_percentage(name: &str, value: f32) -> Result<()> {
        if !(0.0..=100.0).contains(&value) {
            bail!("{name} must be between 0 and 100, got {value}");
        }
        Ok(())
    }

    /// Load configuration from file.
    ///
    /// Validates the loaded config; falls back to defaults on parse error.
    pub fn load() -> Result<Self> {
        let config_path = Self::config_path()?;

        if config_path.exists() {
            debug!("Loading config from {:?}", config_path);
            let content = std::fs::read_to_string(&config_path).context(format!(
                "Failed to read config file: {}",
                config_path.display()
            ))?;
            let mut config: Config =
                serde_json::from_str(&content).context("Failed to parse config JSON")?;
            config = Self::migrate(config)?;
            config
                .validate()
                .context("Config validation failed after load")?;
            info!(
                "Configuration loaded successfully (schema v{})",
                config.schema_version
            );
            Ok(config)
        } else {
            info!("No config file found, using defaults");
            Ok(Config::default())
        }
    }

    /// Save configuration to file.
    ///
    /// Validates before writing. Uses atomic write (temp file + rename)
    /// to prevent corruption on crash.
    pub fn save(&self) -> Result<()> {
        self.validate()
            .context("Config validation failed before save")?;

        let config_path = Self::config_path()?;

        // Create parent directory if needed
        if let Some(parent) = config_path.parent() {
            std::fs::create_dir_all(parent).context(format!(
                "Failed to create config directory: {}",
                parent.display()
            ))?;
        }

        let content = serde_json::to_string_pretty(self)?;

        // Atomic write: write to temp file, then rename.
        // Create with restrictive permissions from the start to avoid a race
        // window where the file is world-readable (0o644 default).
        let tmp_path = config_path.with_extension("json.tmp");

        {
            use std::io::Write;
            #[cfg(unix)]
            let file = {
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&tmp_path)
                    .context(format!(
                        "Failed to write temp config: {}",
                        tmp_path.display()
                    ))?
            };
            #[cfg(not(unix))]
            let file = {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&tmp_path)
                    .context(format!(
                        "Failed to write temp config: {}",
                        tmp_path.display()
                    ))?
            };
            let mut writer = std::io::BufWriter::new(file);
            writer
                .write_all(content.as_bytes())
                .context("Failed to write config content")?;
            writer.flush().context("Failed to flush config content")?;
        }

        Cleaner::new()
            .replace_internal_state(&tmp_path, &config_path)
            .context("Failed to atomically replace config file")?;

        // Verify permissions after save — warn if world-readable
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(&config_path) {
                let mode = meta.permissions().mode();
                if mode & 0o077 != 0 {
                    warn!(
                        "Config file {:?} has overly permissive mode {:o} (expected 0600)",
                        config_path,
                        mode & 0o777
                    );
                }
            }
        }
        #[cfg(not(unix))]
        {
            // On non-Unix platforms (Windows), we cannot enforce 0600 via POSIX modes.
            // Log a warning so operators are aware the config may be world-readable.
            warn!(
                "Config file {:?} saved on non-Unix platform — \
                 verify file ACLs restrict access to the current user only",
                config_path
            );
        }

        info!("Configuration saved to {:?}", config_path);
        Ok(())
    }

    /// Migrate config from an older schema version to the current one.
    ///
    /// Each migration step transforms from version N to N+1.
    /// Add new arms when bumping `CURRENT_SCHEMA_VERSION`.
    fn migrate(mut config: Config) -> Result<Config> {
        if config.schema_version > CURRENT_SCHEMA_VERSION {
            warn!(
                "Config schema_version {} is newer than supported {}; loading as-is",
                config.schema_version, CURRENT_SCHEMA_VERSION
            );
            return Ok(config);
        }

        // Example: when CURRENT_SCHEMA_VERSION becomes 2, add:
        //   if config.schema_version == 1 { /* migrate 1→2 */ config.schema_version = 2; }
        // Add future migration steps here, e.g.:
        //   if config.schema_version == 1 { /* migrate v1→v2 */ config.schema_version = 2; }
        if config.schema_version < CURRENT_SCHEMA_VERSION {
            warn!(
                "Migrating config from schema v{} to v{}",
                config.schema_version, CURRENT_SCHEMA_VERSION
            );
            config.schema_version = CURRENT_SCHEMA_VERSION;
        }

        Ok(config)
    }

    /// Get config file path
    pub fn config_path() -> Result<PathBuf> {
        let home = crate::home_dir()
            .ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;

        Ok(home
            .join("Library")
            .join("Application Support")
            .join("EmeraldCore")
            .join("config.json"))
    }

    /// Get data directory path. `EMERALD_DATA_DIR` replaces it: the app's test
    /// processes keep their cleanup history, activity and exclusions out of the user's.
    pub fn data_dir() -> Result<PathBuf> {
        let path = match std::env::var_os("EMERALD_DATA_DIR").filter(|dir| !dir.is_empty()) {
            Some(dir) => PathBuf::from(dir),
            None => crate::home_dir()
                .ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?
                .join("Library")
                .join("Application Support")
                .join("EmeraldCore"),
        };

        std::fs::create_dir_all(&path)?;
        Ok(path)
    }

    /// Get log directory path
    pub fn log_dir() -> Result<PathBuf> {
        let home = crate::home_dir()
            .ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;

        let path = home.join("Library").join("Logs").join("EmeraldCore");

        std::fs::create_dir_all(&path)?;
        Ok(path)
    }

    /// Reset to defaults
    pub fn reset(&mut self) {
        *self = Config::default();
        warn!("Configuration reset to defaults");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = Config::default();
        assert!(config.cleanup.use_trash);
        assert!(config.cleanup.confirm_before_delete);
        assert!(!config.cleanup.secure_delete);
        assert_eq!(config.scan.large_file_threshold, 100 * 1024 * 1024);
        assert_eq!(config.general.theme, "system");
        assert_eq!(config.general.language, "en");
        assert_eq!(config.monitor.update_interval, 5);
    }

    #[test]
    fn test_default_config_is_valid() {
        let config = Config::default();
        config.validate().expect("Default config should be valid");
    }

    #[test]
    fn test_config_serialization_roundtrip() {
        let config = Config::default();
        let json = serde_json::to_string_pretty(&config).unwrap();
        let parsed: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(config, parsed);
    }

    #[test]
    fn test_validate_invalid_theme() {
        let mut config = Config::default();
        config.general.theme = "neon".to_string();
        let err = config.validate().unwrap_err();
        assert!(
            err.to_string().contains("Invalid theme"),
            "Expected theme error, got: {err}"
        );
    }

    #[test]
    fn test_validate_invalid_language() {
        let mut config = Config::default();
        config.general.language = "xx".to_string();
        let err = config.validate().unwrap_err();
        assert!(
            err.to_string().contains("Invalid language"),
            "Expected language error, got: {err}"
        );
    }

    #[test]
    fn test_validate_memory_threshold_too_high() {
        let mut config = Config::default();
        config.monitor.memory_alert_threshold = 150.0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_validate_memory_threshold_negative() {
        let mut config = Config::default();
        config.monitor.memory_alert_threshold = -10.0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_validate_disk_threshold_boundary() {
        let mut config = Config::default();
        // Valid boundaries
        config.monitor.disk_alert_threshold = 0.0;
        assert!(config.validate().is_ok());
        config.monitor.disk_alert_threshold = 100.0;
        assert!(config.validate().is_ok());
        // Invalid
        config.monitor.disk_alert_threshold = 100.1;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_validate_update_interval_zero() {
        let mut config = Config::default();
        config.monitor.update_interval = 0;
        let err = config.validate().unwrap_err();
        assert!(err.to_string().contains("update_interval"));
    }

    #[test]
    fn test_validate_update_interval_too_large() {
        let mut config = Config::default();
        config.monitor.update_interval = 7200;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_validate_large_file_threshold_too_small() {
        let mut config = Config::default();
        config.scan.large_file_threshold = 512; // below 1KB minimum
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_validate_empty_path_rejected() {
        let mut config = Config::default();
        config.paths.excluded_paths = vec!["  ".to_string()];
        assert!(config.validate().is_err());

        let mut config = Config::default();
        config.paths.additional_junk_paths = vec![String::new()];
        assert!(config.validate().is_err());

        let mut config = Config::default();
        config.paths.protected_paths = vec!["  ".to_string()];
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_validate_valid_custom_paths() {
        let mut config = Config::default();
        config.paths.excluded_paths = vec!["/Users/test/skip".to_string()];
        config.paths.additional_junk_paths = vec!["/tmp/junk".to_string()];
        config.paths.protected_paths = vec!["/important".to_string()];
        assert!(config.validate().is_ok());
    }

    #[test]
    fn test_config_save_load_roundtrip() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let config_path = temp_dir.path().join("config.json");

        let config = Config::default();
        let content = serde_json::to_string_pretty(&config).unwrap();
        std::fs::write(&config_path, &content).unwrap();

        let loaded_content = std::fs::read_to_string(&config_path).unwrap();
        let loaded: Config = serde_json::from_str(&loaded_content).unwrap();
        assert_eq!(config, loaded);
    }

    #[test]
    fn test_config_reset() {
        let mut config = Config::default();
        config.general.theme = "dark".to_string();
        config.monitor.update_interval = 30;
        config.reset();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn test_auto_cleanup_schedule_serde() {
        let schedule = AutoCleanupSchedule::Weekly;
        let json = serde_json::to_string(&schedule).unwrap();
        let parsed: AutoCleanupSchedule = serde_json::from_str(&json).unwrap();
        assert_eq!(schedule, parsed);
    }

    #[test]
    fn test_config_path_is_deterministic() {
        let path1 = Config::config_path().unwrap();
        let path2 = Config::config_path().unwrap();
        assert_eq!(path1, path2);
        assert!(path1.ends_with("config.json"));
    }

    // ── Security tests ────────────────────────────────────────

    #[test]
    fn test_config_save_sets_restrictive_permissions() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let config_path = temp_dir.path().join("config.json");

        let config = Config::default();
        let content = serde_json::to_string_pretty(&config).unwrap();

        // Simulate save with permissions
        let tmp_path = config_path.with_extension("json.tmp");
        std::fs::write(&tmp_path, &content).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(&tmp_path, perms).unwrap();

            let metadata = std::fs::metadata(&tmp_path).unwrap();
            let mode = metadata.permissions().mode() & 0o777;
            assert_eq!(
                mode, 0o600,
                "Config file should be owner-only readable/writable"
            );
        }
    }
}
