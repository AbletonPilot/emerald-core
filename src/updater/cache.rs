//! Update check result caching with a 6-hour TTL.
//!
//! Cached results are stored at
//! `~/Library/Application Support/EmeraldCore/update_cache.json` and used by
//! the background scheduler and offline fallback paths.

use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use super::{UpdateCheckResult, Updater};

/// Cached update check results with TTL.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCache {
    pub result: UpdateCheckResult,
    /// Unix timestamp (seconds) when this cache was written
    pub timestamp: u64,
}

impl UpdateCache {
    /// TTL in seconds (6 hours).
    pub const TTL_SECS: u64 = 6 * 60 * 60;

    /// Cache file path: `update_cache.json` in the data folder
    /// (`~/Library/Application Support/EmeraldCore`), so test processes keep it out of the user's.
    fn cache_path() -> Option<PathBuf> {
        crate::config::Config::data_dir()
            .ok()
            .map(|dir| dir.join("update_cache.json"))
    }

    /// Save update check result to cache file.
    pub fn save(result: &UpdateCheckResult) -> Result<()> {
        let path =
            Self::cache_path().ok_or_else(|| anyhow::anyhow!("Cannot determine cache path"))?;

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let cache = UpdateCache {
            result: result.clone(),
            timestamp: now,
        };

        let json = serde_json::to_string_pretty(&cache)?;
        std::fs::write(&path, json)?;
        info!("Update cache saved to {:?}", path);
        Ok(())
    }

    /// Load cached results if they exist and haven't expired.
    pub fn load() -> Option<UpdateCache> {
        let path = Self::cache_path()?;
        let content = std::fs::read_to_string(&path).ok()?;
        let cache: UpdateCache = serde_json::from_str(&content).ok()?;

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        if now.saturating_sub(cache.timestamp) > Self::TTL_SECS {
            debug!("Update cache expired (age: {}s)", now - cache.timestamp);
            return None;
        }

        debug!("Update cache hit (age: {}s)", now - cache.timestamp);
        Some(cache)
    }

    /// Load cached results regardless of TTL (for offline fallback).
    pub fn load_any() -> Option<UpdateCache> {
        let path = Self::cache_path()?;
        let content = std::fs::read_to_string(&path).ok()?;
        serde_json::from_str(&content).ok()
    }

    /// Unix timestamp of the last successful check, or `0` if none.
    pub fn last_check_timestamp() -> u64 {
        Self::load_any().map_or(0, |c| c.timestamp)
    }
}

/// Check for updates with caching: returns cached result if fresh, otherwise
/// runs a live check and caches the outcome.
pub fn check_updates_cached(
    check_brew: bool,
    check_mas: bool,
    check_sparkle: bool,
) -> UpdateCheckResult {
    // Try cache first
    if let Some(cache) = UpdateCache::load() {
        info!("Using cached update check results");
        return cache.result;
    }

    // Live check
    let updater = Updater::new();
    let result = updater.check_updates(check_brew, check_mas, check_sparkle);

    // Save to cache (ignore errors — cache is best-effort)
    if let Err(e) = UpdateCache::save(&result) {
        warn!("Failed to save update cache: {}", e);
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updater::{ProviderIdentity, UpdatableApp, UpdateAvailability, UpdateSource};

    #[test]
    fn the_cache_lives_in_the_data_folder_that_test_processes_redirect() {
        assert_eq!(
            UpdateCache::cache_path(),
            Some(
                crate::config::Config::data_dir()
                    .unwrap()
                    .join("update_cache.json")
            )
        );
    }

    #[test]
    fn test_update_cache_serialization_roundtrip() {
        let result = UpdateCheckResult {
            updatable_apps: vec![UpdatableApp {
                name: "Firefox".into(),
                bundle_id: "org.mozilla.firefox".into(),
                path: PathBuf::from("/Applications/Firefox.app"),
                current_version: Some("120.0".into()),
                latest_version: Some("121.0".into()),
                update_source: UpdateSource::HomebrewCask,
                provider_identity: ProviderIdentity::discovered(
                    "org.mozilla.firefox".into(),
                    Some("120.0".into()),
                    Some("121.0".into()),
                ),
                availability: UpdateAvailability::UpdateAvailable,
                update_label: Some("firefox".into()),
            }],
            total_checked: 50,
            brew_cask_outdated: 1,
            mas_outdated: 0,
            sparkle_capable: 5,
            os_update: crate::updater::OsUpdateStatus::Unknown,
            scan_duration_ms: 1234,
        };

        let cache = UpdateCache {
            result: result.clone(),
            timestamp: 1700000000,
        };

        let json = serde_json::to_string(&cache).unwrap();
        let restored: UpdateCache = serde_json::from_str(&json).unwrap();

        assert_eq!(restored.timestamp, 1700000000);
        assert_eq!(restored.result.total_checked, 50);
        assert_eq!(restored.result.updatable_apps.len(), 1);
        assert_eq!(restored.result.updatable_apps[0].name, "Firefox");
    }

    #[test]
    fn test_update_cache_save_and_load() {
        let result = UpdateCheckResult {
            updatable_apps: vec![],
            total_checked: 10,
            brew_cask_outdated: 0,
            mas_outdated: 0,
            sparkle_capable: 3,
            os_update: crate::updater::OsUpdateStatus::Unknown,
            scan_duration_ms: 500,
        };

        // Save should succeed (writes to ~/Library/Application Support/EmeraldCore/)
        let save_result = UpdateCache::save(&result);
        assert!(save_result.is_ok(), "Cache save failed: {save_result:?}");

        // Load should return the cached result (since we just wrote it, TTL is fresh)
        let loaded = UpdateCache::load();
        assert!(loaded.is_some(), "Cache load returned None");

        let cache = loaded.unwrap();
        assert_eq!(cache.result.total_checked, 10);
        assert_eq!(cache.result.sparkle_capable, 3);
        assert!(cache.timestamp > 0);
        assert!(UpdateCache::last_check_timestamp() > 0);
    }
}
