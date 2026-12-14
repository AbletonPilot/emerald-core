use std::path::{Path, PathBuf};

use anyhow::Result;
use tracing::debug;

use super::common::scan_bundle_dir;
use super::{ExtensionCategory, ExtensionInfo};

/// Scan Internet (legacy web) plugins (.plugin)
pub(super) fn scan_internet_plugins(home_dir: &Path) -> Result<Vec<ExtensionInfo>> {
    let mut extensions = Vec::new();

    let dirs_to_scan: Vec<(PathBuf, bool)> = vec![
        (PathBuf::from("/Library/Internet Plug-Ins"), true),
        (home_dir.join("Library/Internet Plug-Ins"), false),
    ];

    for (dir, is_system) in &dirs_to_scan {
        if dir.exists() {
            extensions.extend(scan_bundle_dir(
                dir,
                ExtensionCategory::InternetPlugin,
                &["plugin"],
                *is_system,
            )?);
        }
    }

    debug!("Found {} Internet Plugins", extensions.len());
    Ok(extensions)
}
