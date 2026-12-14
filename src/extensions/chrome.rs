use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use tracing::debug;

use super::common::calculate_dir_size;
use super::{ExtensionCategory, ExtensionInfo};

/// Scan Chrome/Chromium-based browser extensions
///
/// Scans extensions directories for all installed Chromium-based browsers:
/// Google Chrome, Brave, Microsoft Edge, Opera, Arc.
pub(super) fn scan_chrome_extensions(home_dir: &Path) -> Result<Vec<ExtensionInfo>> {
    let mut extensions = Vec::new();

    let browser_dirs: Vec<(&str, PathBuf)> = vec![
        (
            "Chrome",
            home_dir.join("Library/Application Support/Google/Chrome"),
        ),
        (
            "Brave",
            home_dir.join("Library/Application Support/BraveSoftware/Brave-Browser"),
        ),
        (
            "Edge",
            home_dir.join("Library/Application Support/Microsoft Edge"),
        ),
        (
            "Opera",
            home_dir.join("Library/Application Support/com.operasoftware.Opera"),
        ),
        (
            "Arc",
            home_dir.join("Library/Application Support/Arc/User Data"),
        ),
    ];

    for (browser_name, base_dir) in &browser_dirs {
        if !base_dir.exists() {
            continue;
        }
        for profile_dir in find_chromium_profiles(base_dir) {
            let ext_dir = profile_dir.join("Extensions");
            if !ext_dir.exists() {
                continue;
            }
            match scan_chromium_extensions_dir(&ext_dir, browser_name) {
                Ok(exts) => extensions.extend(exts),
                Err(e) => debug!("Error scanning {} extensions: {}", browser_name, e),
            }
        }
    }

    debug!("Found {} Chrome/Chromium extensions", extensions.len());
    Ok(extensions)
}

/// Find Chromium browser profile directories (Default, Profile 1, Profile 2, ...)
pub(super) fn find_chromium_profiles(base_dir: &Path) -> Vec<PathBuf> {
    let mut profiles = Vec::new();

    let default = base_dir.join("Default");
    if default.is_dir() {
        profiles.push(default);
    }

    if let Ok(entries) = fs::read_dir(base_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("Profile ") && entry.path().is_dir() {
                profiles.push(entry.path());
            }
        }
    }

    profiles
}

/// Scan a Chromium Extensions directory for installed extensions
pub(super) fn scan_chromium_extensions_dir(
    ext_dir: &Path,
    browser_name: &str,
) -> Result<Vec<ExtensionInfo>> {
    let mut results = Vec::new();

    let entries = match fs::read_dir(ext_dir) {
        Ok(e) => e,
        Err(e) => {
            debug!("Cannot read Chrome extensions dir {:?}: {}", ext_dir, e);
            return Ok(results);
        }
    };

    for entry in entries.flatten() {
        let ext_id_dir = entry.path();
        if !ext_id_dir.is_dir() {
            continue;
        }

        // Each extension ID directory contains version subdirectories
        let mut version_dirs: Vec<_> = match fs::read_dir(&ext_id_dir) {
            Ok(entries) => entries
                .filter_map(|e| e.ok())
                .filter(|e| e.path().is_dir())
                .collect(),
            Err(e) => {
                debug!("Cannot read extension dir {:?}: {}", ext_id_dir, e);
                continue;
            }
        };

        // Sort by name to pick the latest version
        version_dirs.sort_by_key(|a| a.file_name());

        if let Some(version_entry) = version_dirs.last() {
            let manifest_path = version_entry.path().join("manifest.json");
            if manifest_path.exists() {
                if let Some(info) = parse_chrome_manifest(&manifest_path, &ext_id_dir, browser_name)
                {
                    results.push(info);
                }
            }
        }
    }

    Ok(results)
}

/// Parse a Chrome extension manifest.json
pub(super) fn parse_chrome_manifest(
    manifest_path: &Path,
    ext_dir: &Path,
    browser_name: &str,
) -> Option<ExtensionInfo> {
    let content = fs::read_to_string(manifest_path).ok()?;
    let manifest: serde_json::Value = serde_json::from_str(&content).ok()?;

    let raw_name = manifest.get("name")?.as_str()?.to_string();
    if raw_name.is_empty() {
        return None;
    }

    // Resolve __MSG_xxx__ localized names
    let resolved_name = if raw_name.starts_with("__MSG_") && raw_name.ends_with("__") {
        let msg_key = &raw_name[6..raw_name.len() - 2];
        let manifest_dir = manifest_path.parent()?;
        resolve_chrome_i18n(manifest_dir, msg_key).unwrap_or(raw_name)
    } else {
        raw_name
    };

    let version = manifest
        .get("version")
        .and_then(|v| v.as_str())
        .map(String::from);

    let ext_id = ext_dir.file_name()?.to_str()?.to_string();
    let size = calculate_dir_size(ext_dir);

    Some(ExtensionInfo {
        name: format!("{resolved_name} [{browser_name}]"),
        bundle_id: Some(ext_id),
        version,
        category: ExtensionCategory::ChromeExtension,
        path: ext_dir.to_path_buf(),
        size,
        is_system: false,
    })
}

/// Resolve Chrome __MSG_xxx__ localized name from _locales.
///
/// Tries English locales first, then falls back to enumerating all available
/// locales (handles extensions that only ship non-English translations).
pub(super) fn resolve_chrome_i18n(manifest_dir: &Path, msg_key: &str) -> Option<String> {
    let locales_dir = manifest_dir.join("_locales");

    // Preferred locales first
    let mut candidates: Vec<String> = vec!["en".into(), "en_US".into(), "en_GB".into()];

    // Enumerate remaining locales as fallback
    if let Ok(entries) = fs::read_dir(&locales_dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            if let Some(name) = entry.file_name().to_str().map(String::from) {
                if !candidates.contains(&name) {
                    candidates.push(name);
                }
            }
        }
    }

    for locale in &candidates {
        let messages_path = locales_dir.join(locale).join("messages.json");
        if let Ok(content) = fs::read_to_string(&messages_path) {
            if let Ok(messages) = serde_json::from_str::<serde_json::Value>(&content) {
                // Chrome message keys are case-insensitive
                for (key, val) in messages.as_object()? {
                    if key.eq_ignore_ascii_case(msg_key) {
                        if let Some(message) = val.get("message").and_then(|m| m.as_str()) {
                            return Some(message.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

/// Detect disabled Chrome extensions by reading the Preferences file.
///
/// Returns a set of extension IDs whose `state` is 0 (disabled) in the
/// browser's `Preferences` JSON (`extensions.settings.<id>.state`).
/// This works for all Chromium-based browsers (Chrome, Brave, Edge, Opera, Arc).
pub(super) fn detect_disabled_chrome_extensions(
    home_dir: &Path,
) -> std::collections::HashSet<String> {
    let mut disabled = std::collections::HashSet::new();

    let browser_dirs: Vec<PathBuf> = vec![
        home_dir.join("Library/Application Support/Google/Chrome"),
        home_dir.join("Library/Application Support/BraveSoftware/Brave-Browser"),
        home_dir.join("Library/Application Support/Microsoft Edge"),
        home_dir.join("Library/Application Support/com.operasoftware.Opera"),
        home_dir.join("Library/Application Support/Arc/User Data"),
    ];

    for base_dir in &browser_dirs {
        if !base_dir.exists() {
            continue;
        }
        for profile_dir in find_chromium_profiles(base_dir) {
            let prefs_path = profile_dir.join("Preferences");
            if let Ok(content) = fs::read_to_string(&prefs_path) {
                if let Ok(prefs) = serde_json::from_str::<serde_json::Value>(&content) {
                    if let Some(settings) = prefs
                        .get("extensions")
                        .and_then(|e| e.get("settings"))
                        .and_then(|s| s.as_object())
                    {
                        for (ext_id, ext_val) in settings {
                            // state: 0 = disabled, 1 = enabled
                            if let Some(state) = ext_val.get("state").and_then(|s| s.as_i64()) {
                                if state == 0 {
                                    disabled.insert(ext_id.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    debug!("Found {} disabled Chrome extensions", disabled.len());
    disabled
}
