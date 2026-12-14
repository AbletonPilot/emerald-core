use std::path::{Path, PathBuf};

use anyhow::Result;
use tracing::debug;
use walkdir::WalkDir;

use super::common::{is_safari_extension, parse_extension_bundle, scan_bundle_dir};
use super::{ExtensionCategory, ExtensionInfo};

/// Scan Safari extensions
///
/// Safari extensions are now App Extensions (.appex) embedded in apps.
/// We search ~/Library/Safari/Extensions/ for legacy .safariextz
/// and /Applications/Safari.app/Contents/Extensions for modern appex.
/// Also scan ~/Library/Containers/ for Safari extension containers.
pub(super) fn scan_safari_extensions(home_dir: &Path) -> Result<Vec<ExtensionInfo>> {
    let mut extensions = Vec::new();

    // Legacy Safari Extensions directory
    let legacy_dir = home_dir.join("Library/Safari/Extensions");
    if legacy_dir.exists() {
        extensions.extend(scan_bundle_dir(
            &legacy_dir,
            ExtensionCategory::SafariExtension,
            &["safariextz"],
            false,
        )?);
    }

    // Modern Safari extensions are App Extensions inside apps
    // Scan for Safari-related .appex bundles
    let app_extensions_dirs: Vec<PathBuf> = vec![
        // System
        PathBuf::from("/Library/Application Support/Safari/Extensions"),
        // User containers — where Safari web extensions live
        home_dir.join("Library/Containers"),
    ];

    for dir in &app_extensions_dirs {
        if dir.exists() {
            for entry in WalkDir::new(dir)
                .max_depth(4)
                .follow_links(false)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e == "appex")
                    && is_safari_extension(path)
                {
                    if let Some(info) =
                        parse_extension_bundle(path, ExtensionCategory::SafariExtension, false)
                    {
                        extensions.push(info);
                    }
                }
            }
        }
    }

    // System-wide Safari Extensions (requires admin privileges to read)
    let system_safari_ext = Path::new("/Library/Safari/Extensions");
    if system_safari_ext.exists() {
        if let Ok(entries) = scan_bundle_dir(
            system_safari_ext,
            ExtensionCategory::SafariExtension,
            &["safariextz", "appex"],
            true, // is_system = true
        ) {
            extensions.extend(entries);
        }
    }

    debug!("Found {} Safari extensions", extensions.len());
    Ok(extensions)
}
