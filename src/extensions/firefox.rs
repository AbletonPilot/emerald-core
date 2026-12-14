use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use tracing::debug;

use super::common::calculate_dir_size;
use super::{ExtensionCategory, ExtensionInfo};

/// Scan Firefox add-ons across all profiles
pub(super) fn scan_firefox_addons(home_dir: &Path) -> Result<Vec<ExtensionInfo>> {
    let mut extensions = Vec::new();

    let profiles_dir = home_dir.join("Library/Application Support/Firefox/Profiles");
    if !profiles_dir.exists() {
        debug!("Firefox profiles directory not found");
        return Ok(extensions);
    }

    let entries = match fs::read_dir(&profiles_dir) {
        Ok(e) => e,
        Err(e) => {
            debug!("Cannot read Firefox profiles: {}", e);
            return Ok(extensions);
        }
    };

    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        match scan_firefox_profile(&entry.path()) {
            Ok(addons) => extensions.extend(addons),
            Err(e) => debug!("Error scanning Firefox profile {:?}: {}", entry.path(), e),
        }
    }

    debug!("Found {} Firefox add-ons", extensions.len());
    Ok(extensions)
}

/// Scan a single Firefox profile for add-ons
///
/// Primary: parses extensions.json for comprehensive metadata.
/// Fallback: scans extensions/ directory for .xpi files and directories.
pub(super) fn scan_firefox_profile(profile_dir: &Path) -> Result<Vec<ExtensionInfo>> {
    let mut results = Vec::new();

    // Primary: parse extensions.json
    let extensions_json = profile_dir.join("extensions.json");
    if extensions_json.exists() {
        if let Ok(content) = fs::read_to_string(&extensions_json) {
            if let Ok(data) = serde_json::from_str::<serde_json::Value>(&content) {
                if let Some(addons) = data.get("addons").and_then(|a| a.as_array()) {
                    for addon in addons {
                        if let Some(info) = parse_firefox_addon(addon) {
                            results.push(info);
                        }
                    }
                }
            }
        }
        return Ok(results);
    }

    // Fallback: scan extensions/ directory
    let ext_dir = profile_dir.join("extensions");
    if ext_dir.exists() {
        results.extend(scan_firefox_extensions_dir(&ext_dir)?);
    }

    Ok(results)
}

/// Parse a Firefox addon entry from extensions.json
pub(super) fn parse_firefox_addon(addon: &serde_json::Value) -> Option<ExtensionInfo> {
    let addon_type = addon.get("type")?.as_str()?;
    // Only include actual extensions (skip themes, locales, dictionaries)
    if addon_type != "extension" {
        return None;
    }

    let name = addon.get("name")?.as_str()?.to_string();
    if name.is_empty() {
        return None;
    }

    let addon_id = addon.get("id").and_then(|v| v.as_str()).map(String::from);
    let version = addon
        .get("version")
        .and_then(|v| v.as_str())
        .map(String::from);

    let path_str = addon.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let path = PathBuf::from(path_str);

    // Determine if system/builtin addon
    let location = addon.get("location").and_then(|v| v.as_str()).unwrap_or("");
    let is_system = location == "app-builtin" || location == "app-system-defaults";

    let size = if path.exists() {
        calculate_dir_size(&path)
    } else {
        0
    };

    Some(ExtensionInfo {
        name,
        bundle_id: addon_id,
        version,
        category: ExtensionCategory::FirefoxAddon,
        path,
        size,
        is_system,
    })
}

/// Fallback: scan Firefox extensions/ directory for .xpi files and directories
pub(super) fn scan_firefox_extensions_dir(ext_dir: &Path) -> Result<Vec<ExtensionInfo>> {
    let mut results = Vec::new();

    let entries = match fs::read_dir(ext_dir) {
        Ok(e) => e,
        Err(_) => return Ok(results),
    };

    for entry in entries.flatten() {
        let path = entry.path();

        if path.is_dir() {
            // Directory-based extension — look for manifest.json
            let manifest = path.join("manifest.json");
            if manifest.exists() {
                if let Some(info) = parse_firefox_manifest(&manifest, &path) {
                    results.push(info);
                }
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some("xpi") {
            // XPI file — use filename as name
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Unknown")
                .to_string();
            let size = path.metadata().map(|m| m.len()).unwrap_or(0);

            results.push(ExtensionInfo {
                name,
                bundle_id: None,
                version: None,
                category: ExtensionCategory::FirefoxAddon,
                path,
                size,
                is_system: false,
            });
        }
    }

    Ok(results)
}

/// Parse a Firefox WebExtension manifest.json
pub(super) fn parse_firefox_manifest(
    manifest_path: &Path,
    ext_dir: &Path,
) -> Option<ExtensionInfo> {
    let content = fs::read_to_string(manifest_path).ok()?;
    let manifest: serde_json::Value = serde_json::from_str(&content).ok()?;

    let name = manifest.get("name")?.as_str()?.to_string();
    if name.is_empty() {
        return None;
    }

    let version = manifest
        .get("version")
        .and_then(|v| v.as_str())
        .map(String::from);

    let addon_id = ext_dir
        .file_name()
        .and_then(|s| s.to_str())
        .map(String::from);

    let size = calculate_dir_size(ext_dir);

    Some(ExtensionInfo {
        name,
        bundle_id: addon_id,
        version,
        category: ExtensionCategory::FirefoxAddon,
        path: ext_dir.to_path_buf(),
        size,
        is_system: false,
    })
}
