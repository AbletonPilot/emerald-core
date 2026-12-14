//! Arc browser privacy-clean paths.
//!
//! Arc is Chromium-based — its profile layout matches Chrome's exactly.
//! The application support tree lives under
//! `~/Library/Application Support/Arc/User Data` and the HTTP cache under
//! `~/Library/Caches/company.thebrowser.Browser`.

use std::path::{Path, PathBuf};

use super::chromium;

/// Resolve privacy-clean targets for Arc.
pub(super) fn paths(home: &Path) -> Vec<PathBuf> {
    chromium::profile_paths(
        home,
        "Library/Application Support/Arc/User Data",
        "Library/Caches/company.thebrowser.Browser",
    )
}
