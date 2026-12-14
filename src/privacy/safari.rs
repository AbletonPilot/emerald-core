//! Safari privacy-clean paths.
//!
//! Safari historically scattered cookies and history across
//! `~/Library/Cookies`, `~/Library/Safari`, and `~/Library/Caches`. macOS 14
//! consolidated cookie storage under `~/Library/HTTPStorages/com.apple.Safari`
//! (and Safari 17.4+ added the `.binarycookies` bundle variant). We list every
//! known location so cleaner runs cover both legacy installs and 14+ hosts.

use std::path::{Path, PathBuf};

/// Resolve the canonical privacy-clean targets for Safari.
///
/// Order is intentional — the SQLite WAL/SHM siblings precede the main
/// `History.db` so a partial run leaves a recoverable database. See
/// [`crate::privacy::PrivacyCleaner::clean_browser_with_options`] for the
/// transactional ordering rationale.
pub(super) fn paths(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join("Library/Safari/History.db"),
        home.join("Library/Safari/History.db-wal"),
        home.join("Library/Safari/History.db-shm"),
        home.join("Library/Safari/LocalStorage"),
        home.join("Library/Safari/Databases"),
        home.join("Library/Caches/com.apple.Safari"),
        // Pre-macOS 14 cookie store (still present on upgraded systems).
        home.join("Library/Cookies/Cookies.binarycookies"),
        // macOS 14+ Safari migrated cookies and HTTP storage out of
        // ~/Library/Cookies and ~/Library/Safari into HTTPStorages. List both
        // the root and the `.binarycookies`-suffixed bundle because Safari
        // 17.x further split the layout in 14.4+.
        home.join("Library/HTTPStorages/com.apple.Safari"),
        home.join("Library/HTTPStorages/com.apple.Safari.binarycookies"),
    ]
}

#[cfg(test)]
mod tests {
    //! Safari-specific privacy-clean behavior.
    //!
    //! Cross-cutting flow tests (Quit-and-retry, BlockedByRunning, QuitFailed)
    //! live here because they all happen to be pinned to Safari's path layout —
    //! the rationale is browser-shape coverage, not flow coverage. The
    //! browser-agnostic helpers ([`super::super::test_support`]) are shared
    //! across every sibling test module.

    use super::super::test_support::{cleaner_with_running_sequence, make_cleaner};
    use super::super::{
        Browser, PrivacyCleanOptions, PrivacyCleanStatus, PrivacyCleaner, SystemCommandRunner,
    };
    use crate::utils::command_runner::mock::MockRunner;
    use std::fs;
    use std::sync::Arc;

    #[test]
    fn test_clean_browser_rejects_unsafe_paths() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = make_cleaner(temp_dir.path());
        let result = cleaner.clean_browser(Browser::Safari);
        assert_eq!(result.paths_deleted, 0);
        assert_eq!(result.bytes_freed, 0);
    }

    #[test]
    fn test_clean_browser_deletes_safe_paths() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = make_cleaner(temp_dir.path());

        let safari_cache = temp_dir.path().join("Library/Caches/com.apple.Safari");
        fs::create_dir_all(&safari_cache).unwrap();
        fs::write(safari_cache.join("data.bin"), vec![0u8; 100]).unwrap();

        let result = cleaner.clean_browser(Browser::Safari);
        assert!(result.bytes_freed >= 100);
        assert!(result.paths_deleted >= 1);
        assert!(!safari_cache.exists());
    }

    #[test]
    fn test_clean_browser_blocked_when_running_and_no_quit_opt() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let safari_cache = temp_dir.path().join("Library/Caches/com.apple.Safari");
        fs::create_dir_all(&safari_cache).unwrap();
        fs::write(safari_cache.join("leftover.bin"), vec![0u8; 50]).unwrap();

        let mock = Arc::new(MockRunner::new());
        let cleaner = PrivacyCleaner {
            home_dir: temp_dir.path().to_path_buf(),
            library_dir: temp_dir.path().join("Library"),
            running_check: Some(Arc::new(|_| true)),
            runner: mock,
        };

        let result = cleaner.clean_browser_with_options(
            Browser::Safari,
            &PrivacyCleanOptions {
                quit_if_running: false,
                wait_after_quit_ms: 3_000,
            },
        );

        assert!(
            matches!(result.status, PrivacyCleanStatus::BlockedByRunning { browser } if browser == Browser::Safari)
        );
        assert_eq!(result.paths_deleted, 0);
        assert_eq!(result.bytes_freed, 0);
        assert!(!result.is_success());
        assert!(safari_cache.exists());
    }

    #[test]
    fn test_clean_browser_quit_success_then_clean() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let safari_cache = temp_dir.path().join("Library/Caches/com.apple.Safari");
        fs::create_dir_all(&safari_cache).unwrap();
        fs::write(safari_cache.join("data.bin"), vec![0u8; 100]).unwrap();

        let mock = MockRunner::new();
        mock.expect(|prog, args| {
            prog == crate::utils::command_runner::OSASCRIPT_PATH
                && args.first() == Some(&"-e")
                && args.get(1).is_some_and(|s| s.contains("Safari"))
        })
        .times(1)
        .named("osascript quit Safari")
        .returns_ok("");
        let mock = Arc::new(mock);

        let cleaner = cleaner_with_running_sequence(temp_dir.path(), 1, mock.clone());

        let result = cleaner.clean_browser_with_options(
            Browser::Safari,
            &PrivacyCleanOptions {
                quit_if_running: true,
                wait_after_quit_ms: 500,
            },
        );

        assert!(matches!(result.status, PrivacyCleanStatus::Cleaned));
        assert!(result.bytes_freed >= 100);
        assert!(result.paths_deleted >= 1);
        assert!(!safari_cache.exists());
        mock.verify_all_consumed();
    }

    #[test]
    fn test_clean_browser_quit_osascript_failure() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let safari_cache = temp_dir.path().join("Library/Caches/com.apple.Safari");
        fs::create_dir_all(&safari_cache).unwrap();
        fs::write(safari_cache.join("data.bin"), vec![0u8; 100]).unwrap();

        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == crate::utils::command_runner::OSASCRIPT_PATH)
            .times(1)
            .named("osascript quit (fails)")
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"Application isn't running".to_vec(),
                })
            });
        let mock = Arc::new(mock);

        let cleaner = PrivacyCleaner {
            home_dir: temp_dir.path().to_path_buf(),
            library_dir: temp_dir.path().join("Library"),
            running_check: Some(Arc::new(|_| true)),
            runner: mock,
        };

        let result = cleaner.clean_browser_with_options(
            Browser::Safari,
            &PrivacyCleanOptions {
                quit_if_running: true,
                wait_after_quit_ms: 100,
            },
        );

        assert!(matches!(
            result.status,
            PrivacyCleanStatus::QuitFailed {
                browser: Browser::Safari,
                ..
            }
        ));
        assert_eq!(result.paths_deleted, 0);
        assert_eq!(result.bytes_freed, 0);
        assert!(
            safari_cache.exists(),
            "no files should be deleted on quit failure"
        );
    }

    #[test]
    fn test_clean_browser_quit_timeout_yields_quit_failed() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let safari_cache = temp_dir.path().join("Library/Caches/com.apple.Safari");
        fs::create_dir_all(&safari_cache).unwrap();

        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == crate::utils::command_runner::OSASCRIPT_PATH)
            .times(1)
            .named("osascript quit (succeeds but process lingers)")
            .returns_ok("");
        let mock = Arc::new(mock);

        let cleaner = PrivacyCleaner {
            home_dir: temp_dir.path().to_path_buf(),
            library_dir: temp_dir.path().join("Library"),
            running_check: Some(Arc::new(|_| true)),
            runner: mock,
        };

        let start = std::time::Instant::now();
        let result = cleaner.clean_browser_with_options(
            Browser::Safari,
            &PrivacyCleanOptions {
                quit_if_running: true,
                wait_after_quit_ms: 150,
            },
        );
        let elapsed = start.elapsed();

        assert!(matches!(
            result.status,
            PrivacyCleanStatus::QuitFailed {
                browser: Browser::Safari,
                ..
            }
        ));
        assert!(
            elapsed >= std::time::Duration::from_millis(150),
            "must wait at least the configured budget; got {elapsed:?}"
        );
    }

    #[test]
    fn test_clean_browser_not_running_skips_quit_entirely() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let safari_cache = temp_dir.path().join("Library/Caches/com.apple.Safari");
        fs::create_dir_all(&safari_cache).unwrap();
        fs::write(safari_cache.join("data.bin"), vec![0u8; 77]).unwrap();

        let mock = Arc::new(MockRunner::new());

        let cleaner = PrivacyCleaner {
            home_dir: temp_dir.path().to_path_buf(),
            library_dir: temp_dir.path().join("Library"),
            running_check: Some(Arc::new(|_| false)),
            runner: mock,
        };

        let result = cleaner.clean_browser_with_options(
            Browser::Safari,
            &PrivacyCleanOptions {
                quit_if_running: true,
                wait_after_quit_ms: 1_000,
            },
        );

        assert!(matches!(result.status, PrivacyCleanStatus::Cleaned));
        assert!(result.bytes_freed >= 77);
    }

    #[test]
    fn test_is_browser_running_public_api_uses_injected_check() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = PrivacyCleaner {
            home_dir: temp_dir.path().to_path_buf(),
            library_dir: temp_dir.path().join("Library"),
            running_check: Some(Arc::new(|b| matches!(b, Browser::Safari))),
            runner: Arc::new(SystemCommandRunner::new()),
        };
        assert!(cleaner.is_browser_running(Browser::Safari));
        assert!(!cleaner.is_browser_running(Browser::Chrome));
    }
}
