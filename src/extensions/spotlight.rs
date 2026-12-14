use std::path::{Path, PathBuf};

use anyhow::Result;
use tracing::debug;

use super::common::scan_bundle_dir;
use super::{ExtensionCategory, ExtensionInfo};

/// Scan Spotlight importer plugins (.mdimporter)
pub(super) fn scan_spotlight_plugins(home_dir: &Path) -> Result<Vec<ExtensionInfo>> {
    let mut extensions = Vec::new();

    let dirs_to_scan: Vec<(PathBuf, bool)> = vec![
        (PathBuf::from("/Library/Spotlight"), true),
        (home_dir.join("Library/Spotlight"), false),
        (PathBuf::from("/System/Library/Spotlight"), true),
    ];

    for (dir, is_system) in &dirs_to_scan {
        if dir.exists() {
            extensions.extend(scan_bundle_dir(
                dir,
                ExtensionCategory::SpotlightPlugin,
                &["mdimporter"],
                *is_system,
            )?);
        }
    }

    debug!("Found {} Spotlight plugins", extensions.len());
    Ok(extensions)
}
