use std::fs;
use std::path::Path;

use anyhow::Result;
use tracing::debug;

use super::{ExtensionCategory, ExtensionInfo};

/// Scan a directory for bundle files matching given extensions
pub(super) fn scan_bundle_dir(
    dir: &Path,
    category: ExtensionCategory,
    file_exts: &[&str],
    is_system: bool,
) -> Result<Vec<ExtensionInfo>> {
    let mut results = Vec::new();

    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            debug!("Cannot read directory {:?}: {}", dir, e);
            return Ok(results);
        }
    };

    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                debug!("Cannot read dir entry: {}", e);
                continue;
            }
        };

        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

        if file_exts.contains(&ext) {
            if let Some(info) = parse_extension_bundle(&path, category.clone(), is_system) {
                results.push(info);
            }
        }
    }

    Ok(results)
}

/// Parse a bundle directory to extract extension info (name, bundle_id, version, size)
pub(super) fn parse_extension_bundle(
    bundle_path: &Path,
    category: ExtensionCategory,
    is_system: bool,
) -> Option<ExtensionInfo> {
    let name = bundle_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown")
        .to_string();

    let info_plist = bundle_path.join("Contents/Info.plist");
    let (bundle_id, version) = if info_plist.exists() {
        read_plist_info(&info_plist)
    } else {
        (None, None)
    };

    let size = calculate_dir_size(bundle_path);

    debug!(
        "Found extension: {} ({:?}) at {:?} ({})",
        name,
        category,
        bundle_path,
        bytesize::ByteSize(size)
    );

    Some(ExtensionInfo {
        name,
        bundle_id,
        version,
        category,
        path: bundle_path.to_path_buf(),
        size,
        is_system,
    })
}

/// Read CFBundleIdentifier and CFBundleShortVersionString from Info.plist
pub(super) fn read_plist_info(plist_path: &Path) -> (Option<String>, Option<String>) {
    let content = match fs::read_to_string(plist_path) {
        Ok(c) => c,
        Err(_) => return (None, None),
    };

    let bundle_id = extract_plist_value(&content, "CFBundleIdentifier");
    let version = extract_plist_value(&content, "CFBundleShortVersionString")
        .or_else(|| extract_plist_value(&content, "CFBundleVersion"));

    (bundle_id, version)
}

/// Extract a string value from XML plist content
pub(super) fn extract_plist_value(content: &str, key: &str) -> Option<String> {
    crate::utils::extract_plist_value(content, key)
}

/// Calculate total size of a directory recursively
pub(super) fn calculate_dir_size(path: &Path) -> u64 {
    crate::utils::calculate_dir_size(path)
}

/// Category sort order for consistent display
pub(super) fn category_order(cat: &ExtensionCategory) -> u8 {
    match cat {
        ExtensionCategory::SafariExtension => 0,
        ExtensionCategory::SpotlightPlugin => 1,
        ExtensionCategory::QuickLookPlugin => 2,
        ExtensionCategory::InternetPlugin => 3,
        ExtensionCategory::PreferencePane => 4,
        ExtensionCategory::ChromeExtension => 5,
        ExtensionCategory::FirefoxAddon => 6,
    }
}

/// Check if an .appex bundle is a Safari extension
pub(super) fn is_safari_extension(appex_path: &Path) -> bool {
    let info_plist = appex_path.join("Contents/Info.plist");
    if !info_plist.exists() {
        return false;
    }

    let content = match fs::read_to_string(&info_plist) {
        Ok(c) => c,
        Err(_) => return false,
    };

    content.contains("com.apple.Safari")
}
