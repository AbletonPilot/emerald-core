use std::path::{Path, PathBuf};

use anyhow::Result;
use tracing::debug;

use super::common::scan_bundle_dir;
use super::{ExtensionCategory, ExtensionInfo};

/// Scan QuickLook generator plugins (.qlgenerator)
pub(super) fn scan_quicklook_plugins(home_dir: &Path) -> Result<Vec<ExtensionInfo>> {
    let mut extensions = Vec::new();

    let dirs_to_scan: Vec<(PathBuf, bool)> = vec![
        (PathBuf::from("/Library/QuickLook"), true),
        (home_dir.join("Library/QuickLook"), false),
        (PathBuf::from("/System/Library/QuickLook"), true),
    ];

    for (dir, is_system) in &dirs_to_scan {
        if dir.exists() {
            extensions.extend(scan_bundle_dir(
                dir,
                ExtensionCategory::QuickLookPlugin,
                &["qlgenerator"],
                *is_system,
            )?);
        }
    }

    debug!("Found {} QuickLook plugins", extensions.len());
    Ok(extensions)
}
