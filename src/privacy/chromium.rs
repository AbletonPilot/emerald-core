//! Chromium-family privacy-clean paths.
//!
//! Every Chromium derivative (Chrome, Brave, Opera, Edge, Arc) lays out
//! profile state identically under their respective application support
//! directory — `Default/`, `Profile 1/`, `Profile 2/`, … each containing a
//! `History`, `Cookies`, `Cache`, `Code Cache`, and `Local Storage`
//! directory or file.
//!
//! Per-variant wrapper modules ([`super::arc`], [`super::edge`]) call into
//! [`profile_paths`] with the variant-specific data and cache roots so the
//! dispatch in [`crate::privacy::PrivacyCleaner::get_browser_paths`] stays a
//! flat match on `Browser`.

use std::fs;
use std::path::{Path, PathBuf};

/// Collect privacy-clean targets for a Chromium-based browser.
///
/// Scans both `Default` and numbered `Profile N` directories under
/// `<home>/<data_dir>` and appends the global cache root at
/// `<home>/<cache_dir>`. Missing directories are silently skipped — the
/// caller cleaner already tolerates non-existent paths.
pub(super) fn profile_paths(home: &Path, data_dir: &str, cache_dir: &str) -> Vec<PathBuf> {
    let base = home.join(data_dir);
    let mut paths = Vec::new();

    // Collect all profile directories (Default, Profile 1, Profile 2, ...)
    let mut profiles = Vec::new();
    let default_dir = base.join("Default");
    if default_dir.exists() {
        profiles.push(default_dir);
    }
    if let Ok(entries) = fs::read_dir(&base) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("Profile ") && entry.path().is_dir() {
                profiles.push(entry.path());
            }
        }
    }

    for profile in profiles {
        paths.push(profile.join("History"));
        paths.push(profile.join("Cookies"));
        paths.push(profile.join("Cache"));
        paths.push(profile.join("Code Cache"));
        paths.push(profile.join("Local Storage"));
    }

    // Global cache directory.
    paths.push(home.join(cache_dir));

    paths
}

/// Google Chrome paths.
pub(super) fn chrome_paths(home: &Path) -> Vec<PathBuf> {
    profile_paths(
        home,
        "Library/Application Support/Google/Chrome",
        "Library/Caches/Google/Chrome",
    )
}

/// Brave Browser paths.
pub(super) fn brave_paths(home: &Path) -> Vec<PathBuf> {
    profile_paths(
        home,
        "Library/Application Support/BraveSoftware/Brave-Browser",
        "Library/Caches/BraveSoftware/Brave-Browser",
    )
}

/// Opera paths.
pub(super) fn opera_paths(home: &Path) -> Vec<PathBuf> {
    profile_paths(
        home,
        "Library/Application Support/com.operasoftware.Opera",
        "Library/Caches/com.operasoftware.Opera",
    )
}

#[cfg(test)]
mod tests {
    //! Chromium-family privacy-clean behavior covering Chrome, Brave, and
    //! Opera. Each variant exercises the same `profile_paths` helper but
    //! with variant-specific data/cache roots, so the tests live together.
    //! Arc and Edge reuse the same Chromium dispatch but have their own
    //! sibling modules — add per-variant cases there if/when the layout
    //! diverges.

    use super::super::test_support::make_cleaner;
    use super::super::Browser;
    use crate::utils::command_runner::mock::MockRunner;
    use std::fs;
    use std::sync::Arc;

    #[test]
    fn test_chromium_profile_paths_includes_default() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let chrome_dir = temp_dir
            .path()
            .join("Library/Application Support/Google/Chrome");
        fs::create_dir_all(chrome_dir.join("Default")).unwrap();

        let cleaner = make_cleaner(temp_dir.path());
        let paths = cleaner.get_browser_paths(Browser::Chrome);

        let has_default_history = paths
            .iter()
            .any(|p| p.to_string_lossy().contains("Default/History"));
        assert!(has_default_history);
    }

    #[test]
    fn test_chromium_profile_paths_multi_profile() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let chrome_dir = temp_dir
            .path()
            .join("Library/Application Support/Google/Chrome");
        fs::create_dir_all(chrome_dir.join("Default")).unwrap();
        fs::create_dir_all(chrome_dir.join("Profile 1")).unwrap();
        fs::create_dir_all(chrome_dir.join("Profile 2")).unwrap();

        let cleaner = make_cleaner(temp_dir.path());
        let paths = cleaner.get_browser_paths(Browser::Chrome);

        let history_count = paths
            .iter()
            .filter(|p| p.to_string_lossy().contains("History"))
            .count();
        assert_eq!(history_count, 3);
    }

    #[test]
    fn test_brave_profile_paths() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let brave_dir = temp_dir
            .path()
            .join("Library/Application Support/BraveSoftware/Brave-Browser");
        fs::create_dir_all(brave_dir.join("Default")).unwrap();

        let cleaner = make_cleaner(temp_dir.path());
        let paths = cleaner.get_browser_paths(Browser::Brave);

        let has_default_history = paths
            .iter()
            .any(|p| p.to_string_lossy().contains("Default/History"));
        assert!(has_default_history);
    }

    #[test]
    fn test_opera_profile_paths() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let opera_dir = temp_dir
            .path()
            .join("Library/Application Support/com.operasoftware.Opera");
        fs::create_dir_all(opera_dir.join("Default")).unwrap();

        let cleaner = make_cleaner(temp_dir.path());
        let paths = cleaner.get_browser_paths(Browser::Opera);

        let has_default_history = paths
            .iter()
            .any(|p| p.to_string_lossy().contains("Default/History"));
        assert!(has_default_history);
    }

    #[test]
    fn test_clean_brave_deletes_safe_paths() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = make_cleaner(temp_dir.path());

        let brave_cache = temp_dir
            .path()
            .join("Library/Caches/BraveSoftware/Brave-Browser");
        fs::create_dir_all(&brave_cache).unwrap();
        fs::write(brave_cache.join("data.bin"), vec![0u8; 200]).unwrap();

        let result = cleaner.clean_browser(Browser::Brave);
        assert!(result.bytes_freed >= 200);
        assert!(result.paths_deleted >= 1);
    }

    #[test]
    fn test_brave_serde_roundtrip() {
        let browser = Browser::Brave;
        let json = serde_json::to_string(&browser).unwrap();
        let deserialized: Browser = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, browser);
    }

    #[test]
    fn test_opera_serde_roundtrip() {
        let browser = Browser::Opera;
        let json = serde_json::to_string(&browser).unwrap();
        let deserialized: Browser = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, browser);
    }

    #[test]
    fn test_brave_app_bundle() {
        assert_eq!(Browser::Brave.app_bundle(), "Brave Browser.app");
    }

    #[test]
    fn test_opera_app_bundle() {
        assert_eq!(Browser::Opera.app_bundle(), "Opera.app");
    }

    #[test]
    fn test_quit_browser_sends_correct_osascript() {
        // Verify the exact AppleScript body — this is the contract with
        // macOS; getting it wrong silently no-ops. Lives here because
        // Chrome is the variant we wire the script against.
        use super::super::PrivacyCleaner;
        use std::path::PathBuf;

        let mock = MockRunner::new();
        mock.expect(|prog, args| {
            prog == crate::utils::command_runner::OSASCRIPT_PATH
                && args.len() == 2
                && args[0] == "-e"
                && args[1] == "tell application \"Google Chrome\" to quit"
        })
        .times(1)
        .named("exact osascript wording for Chrome")
        .returns_ok("");
        let mock = Arc::new(mock);

        let cleaner = PrivacyCleaner {
            home_dir: PathBuf::from("/tmp"),
            library_dir: PathBuf::from("/tmp/Library"),
            running_check: Some(Arc::new(|_| false)),
            runner: mock.clone(),
        };

        cleaner
            .quit_browser(Browser::Chrome)
            .expect("quit must succeed");
        mock.verify_all_consumed();
    }
}
