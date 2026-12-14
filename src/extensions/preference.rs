use std::path::{Path, PathBuf};

use anyhow::Result;
use tracing::debug;

use super::common::scan_bundle_dir;
use super::{ExtensionCategory, ExtensionInfo};

/// Scan Preference Panes (.prefPane)
pub(super) fn scan_preference_panes(home_dir: &Path) -> Result<Vec<ExtensionInfo>> {
    let mut extensions = Vec::new();

    let dirs_to_scan: Vec<(PathBuf, bool)> = vec![
        (PathBuf::from("/Library/PreferencePanes"), true),
        (home_dir.join("Library/PreferencePanes"), false),
        (PathBuf::from("/System/Library/PreferencePanes"), true),
    ];

    for (dir, is_system) in &dirs_to_scan {
        if dir.exists() {
            extensions.extend(scan_bundle_dir(
                dir,
                ExtensionCategory::PreferencePane,
                &["prefPane"],
                *is_system,
            )?);
        }
    }

    debug!("Found {} Preference Panes", extensions.len());
    Ok(extensions)
}
