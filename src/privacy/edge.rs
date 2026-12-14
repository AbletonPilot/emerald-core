//! Microsoft Edge privacy-clean paths.
//!
//! Edge is Chromium-based — its profile layout matches Chrome's exactly.
//! The application support tree lives under
//! `~/Library/Application Support/Microsoft Edge` and the HTTP cache under
//! `~/Library/Caches/com.microsoft.edgemac`.

use std::path::{Path, PathBuf};

use super::chromium;

/// Resolve privacy-clean targets for Microsoft Edge.
pub(super) fn paths(home: &Path) -> Vec<PathBuf> {
    chromium::profile_paths(
        home,
        "Library/Application Support/Microsoft Edge",
        "Library/Caches/com.microsoft.edgemac",
    )
}
