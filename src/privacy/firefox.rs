//! Firefox privacy-clean paths.
//!
//! Firefox stores per-profile state under
//! `~/Library/Application Support/Firefox/Profiles/<profile>.<name>/` —
//! every profile must be cleaned independently because the user can have
//! more than one. The shared HTTP cache lives under
//! `~/Library/Caches/Firefox`.

use std::fs;
use std::path::{Path, PathBuf};

/// Resolve the privacy-clean targets for every Firefox profile on disk.
///
/// Always includes the shared HTTP cache root so the result is non-empty
/// even when the user has never launched Firefox after install (the
/// profiles directory may not yet exist in that case).
pub(super) fn paths(home: &Path) -> Vec<PathBuf> {
    let profiles_dir = home.join("Library/Application Support/Firefox/Profiles");
    let mut paths = vec![home.join("Library/Caches/Firefox")];

    if profiles_dir.exists() {
        if let Ok(entries) = fs::read_dir(&profiles_dir) {
            for entry in entries.flatten() {
                let profile = entry.path();
                if profile.is_dir() {
                    paths.push(profile.join("places.sqlite"));
                    paths.push(profile.join("cookies.sqlite"));
                    paths.push(profile.join("cache2"));
                }
            }
        }
    }

    paths
}
