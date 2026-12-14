//! Privacy cleaner — removes browser history, cookies, cache
//!
//! Permanently deletes privacy-sensitive data (not moved to Trash).
//!
//! Supported browsers:
//! - Safari
//! - Chrome (all profiles)
//! - Firefox (all profiles)
//! - Arc
//! - Edge
//! - Brave (all profiles)
//! - Opera

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::cleaner::Cleaner;
use crate::utils::command_runner::OSASCRIPT_PATH;
use crate::utils::{CommandRunner, SystemCommandRunner};

mod arc;
mod chromium;
mod edge;
mod firefox;
mod safari;

/// All supported browsers (static slice, no allocation)
const ALL_BROWSERS: &[Browser] = &[
    Browser::Safari,
    Browser::Chrome,
    Browser::Firefox,
    Browser::Arc,
    Browser::Edge,
    Browser::Brave,
    Browser::Opera,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Browser {
    Safari,
    Chrome,
    Firefox,
    Arc,
    Edge,
    Brave,
    Opera,
}

impl Browser {
    pub fn name(&self) -> &str {
        match self {
            Browser::Safari => "Safari",
            Browser::Chrome => "Chrome",
            Browser::Firefox => "Firefox",
            Browser::Arc => "Arc",
            Browser::Edge => "Edge",
            Browser::Brave => "Brave",
            Browser::Opera => "Opera",
        }
    }

    /// Application bundle name in /Applications
    fn app_bundle(&self) -> &str {
        match self {
            Browser::Safari => "Safari.app",
            Browser::Chrome => "Google Chrome.app",
            Browser::Firefox => "Firefox.app",
            Browser::Arc => "Arc.app",
            Browser::Edge => "Microsoft Edge.app",
            Browser::Brave => "Brave Browser.app",
            Browser::Opera => "Opera.app",
        }
    }

    /// Display name the AppleScript `tell application "…"` clause expects.
    /// Usually the bundle name without the `.app` suffix.
    fn osascript_app_name(&self) -> &str {
        match self {
            Browser::Safari => "Safari",
            Browser::Chrome => "Google Chrome",
            Browser::Firefox => "Firefox",
            Browser::Arc => "Arc",
            Browser::Edge => "Microsoft Edge",
            Browser::Brave => "Brave Browser",
            Browser::Opera => "Opera",
        }
    }

    pub fn all() -> &'static [Browser] {
        ALL_BROWSERS
    }
}

impl fmt::Display for Browser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserData {
    pub browser: Browser,
    pub data_paths: Vec<PathBuf>,
    pub total_size: u64,
    pub is_installed: bool,
    /// Scanner-time process state used to decide whether Smart Care can
    /// safely prepare cleanup or must defer to an explicit quit workflow.
    #[serde(default)]
    pub is_running: bool,
}

impl BrowserData {
    /// Human-readable total size
    pub fn human_readable_size(&self) -> String {
        bytesize::ByteSize(self.total_size).to_string()
    }
}

/// Typed outcome of a privacy cleanup attempt.
///
/// The GUI pattern-matches on this to decide whether to show a Quit-and-retry
/// confirmation dialog vs an ordinary error toast. Mirrors the Updater
/// `UpdateOutcome` / `UpdateExecOptions::skip_if_running` flow (§3.5b-2) so
/// both flows have the same shape across the FFI boundary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PrivacyCleanStatus {
    /// The clean ran; there may still be per-file errors in
    /// [`PrivacyCleanResult::errors`], but the browser was not blocking.
    Cleaned,
    /// The browser is currently running and the caller did not opt into
    /// `quit_if_running`, so nothing was deleted.
    BlockedByRunning { browser: Browser },
    /// `quit_if_running` was set, quit was attempted, but the process
    /// did not exit within the configured wait budget (or `osascript`
    /// itself failed). Nothing was deleted.
    QuitFailed { browser: Browser, reason: String },
}

/// Options controlling how [`PrivacyCleaner::clean_browser_with_options`]
/// handles a still-running browser.
#[derive(Debug, Clone)]
pub struct PrivacyCleanOptions {
    /// When `true`, a running target browser is quit via `osascript` before
    /// cleaning. When `false`, a running browser short-circuits to
    /// [`PrivacyCleanStatus::BlockedByRunning`].
    pub quit_if_running: bool,
    /// Maximum time to wait for the browser process to exit after the quit
    /// AppleEvent is sent. Exceeding this returns
    /// [`PrivacyCleanStatus::QuitFailed`]. Polling cadence is 100 ms.
    pub wait_after_quit_ms: u64,
}

impl Default for PrivacyCleanOptions {
    fn default() -> Self {
        Self {
            quit_if_running: false,
            wait_after_quit_ms: 3_000,
        }
    }
}

/// Result of a privacy cleanup operation
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrivacyCleanResult {
    pub browser: Browser,
    pub paths_deleted: u64,
    pub bytes_freed: u64,
    pub errors: Vec<String>,
    pub status: PrivacyCleanStatus,
}

impl PrivacyCleanResult {
    pub fn human_readable_freed(&self) -> String {
        bytesize::ByteSize(self.bytes_freed).to_string()
    }

    /// `true` when the clean ran to completion without per-file errors.
    /// Status variants other than [`PrivacyCleanStatus::Cleaned`] (i.e.
    /// blocked or quit-failed) always report `false`.
    pub fn is_success(&self) -> bool {
        matches!(self.status, PrivacyCleanStatus::Cleaned) && self.errors.is_empty()
    }
}

/// Optional injectable "is this browser running?" check.
///
/// Production path uses `sysinfo`; tests substitute a pure closure so the
/// outcome does not depend on whether the developer happens to have a
/// browser open. `None` means "fall back to real process enumeration".
pub type BrowserRunningCheck = Arc<dyn Fn(Browser) -> bool + Send + Sync>;

/// Privacy cleaner
pub struct PrivacyCleaner {
    home_dir: PathBuf,
    library_dir: PathBuf,
    running_check: Option<BrowserRunningCheck>,
    runner: Arc<dyn CommandRunner>,
}

impl PrivacyCleaner {
    pub fn new() -> Result<Self> {
        let home_dir =
            crate::home_dir().ok_or_else(|| anyhow::anyhow!("Cannot determine home directory"))?;
        let library_dir = home_dir.join("Library");
        Ok(Self {
            home_dir,
            library_dir,
            running_check: None,
            runner: Arc::new(SystemCommandRunner::new()),
        })
    }

    /// Inject a running-process check. When set, `clean_browser` consults it
    /// instead of scanning real OS processes. Intended for tests — hermetic
    /// coverage of the clean path must not depend on the dev machine's
    /// currently-open browsers.
    #[must_use]
    pub fn with_running_check(mut self, check: BrowserRunningCheck) -> Self {
        self.running_check = Some(check);
        self
    }

    /// Inject a [`CommandRunner`] so the quit-browser flow (`osascript`)
    /// can be exercised hermetically. Mirrors
    /// [`crate::updater::Updater::with_runner`]. Production code uses the
    /// default [`SystemCommandRunner`].
    #[must_use]
    pub fn with_runner(mut self, runner: Arc<dyn CommandRunner>) -> Self {
        self.runner = runner;
        self
    }

    /// Scan for browser data
    pub fn scan_browsers(&self) -> Result<Vec<BrowserData>> {
        info!("Scanning for browser data");
        let mut results = Vec::new();

        for &browser in Browser::all() {
            let data = self.scan_browser(browser)?;
            if data.is_installed {
                results.push(data);
            }
        }

        Ok(results)
    }

    /// Scan a specific browser, including leftover data when its application
    /// bundle is no longer installed.
    pub fn scan_browser(&self, browser: Browser) -> Result<BrowserData> {
        let paths = self.get_browser_paths(browser);
        let is_installed = self.is_browser_installed(browser);

        let mut existing_paths = Vec::new();
        let mut total_size = 0u64;

        for path in paths {
            if path.exists() {
                let size = calculate_size(&path);
                total_size += size;
                existing_paths.push(path);
            }
        }

        Ok(BrowserData {
            browser,
            data_paths: existing_paths,
            total_size,
            is_installed,
            is_running: self.is_browser_running(browser),
        })
    }

    /// Check if browser is installed
    fn is_browser_installed(&self, browser: Browser) -> bool {
        PathBuf::from("/Applications")
            .join(browser.app_bundle())
            .exists()
    }

    /// Get paths for browser data (history, cookies, cache)
    fn get_browser_paths(&self, browser: Browser) -> Vec<PathBuf> {
        match browser {
            Browser::Safari => safari::paths(&self.home_dir),
            Browser::Chrome => chromium::chrome_paths(&self.home_dir),
            Browser::Firefox => firefox::paths(&self.home_dir),
            Browser::Arc => arc::paths(&self.home_dir),
            Browser::Edge => edge::paths(&self.home_dir),
            Browser::Brave => chromium::brave_paths(&self.home_dir),
            Browser::Opera => chromium::opera_paths(&self.home_dir),
        }
    }

    /// Check if a browser process is currently running.
    ///
    /// Consults the injected [`Self::with_running_check`] override when
    /// present so tests can force "not running". Otherwise scans real OS
    /// processes via `sysinfo`.
    ///
    /// Public so the FFI layer can pre-query running state before calling
    /// `clean_browser_with_options` — the GUI uses this to decide whether
    /// to show the Quit-and-retry confirmation up front.
    pub fn is_browser_running(&self, browser: Browser) -> bool {
        if let Some(check) = &self.running_check {
            return check(browser);
        }
        let process_names: &[&str] = match browser {
            Browser::Safari => &["Safari"],
            Browser::Chrome => &["Google Chrome", "Google Chrome Helper"],
            Browser::Firefox => &["firefox", "Firefox"],
            Browser::Arc => &["Arc"],
            Browser::Edge => &["Microsoft Edge"],
            Browser::Brave => &["Brave Browser"],
            Browser::Opera => &["Opera"],
        };

        let sys = sysinfo::System::new_with_specifics(
            sysinfo::RefreshKind::new().with_processes(sysinfo::ProcessRefreshKind::new()),
        );
        sys.processes()
            .values()
            .any(|p| process_names.contains(&p.name()))
    }

    /// Clean browser data with default options (does **not** attempt to
    /// quit the browser; a running browser short-circuits to
    /// [`PrivacyCleanStatus::BlockedByRunning`]).
    ///
    /// This is the behavior-preserving shim for legacy callers. New GUI
    /// flows should prefer [`Self::clean_browser_with_options`] so the
    /// user can opt into Quit-and-retry.
    pub fn clean_browser(&self, browser: Browser) -> PrivacyCleanResult {
        self.clean_browser_with_options(browser, &PrivacyCleanOptions::default())
    }

    /// Clean browser data with explicit options.
    ///
    /// Flow:
    /// 1. If the browser is running and `opts.quit_if_running` is `false`,
    ///    return [`PrivacyCleanStatus::BlockedByRunning`] immediately.
    /// 2. If running and `quit_if_running` is `true`, send a graceful Quit
    ///    AppleEvent via `osascript` and poll up to
    ///    `opts.wait_after_quit_ms`. Failing the wait returns
    ///    [`PrivacyCleanStatus::QuitFailed`].
    /// 3. Once the browser is confirmed not running, delete paths under
    ///    `~/Library/` only. Journal files (-wal/-shm) are sorted first so
    ///    a partial delete cannot leave the main DB next to a stale
    ///    journal.
    pub fn clean_browser_with_options(
        &self,
        browser: Browser,
        opts: &PrivacyCleanOptions,
    ) -> PrivacyCleanResult {
        info!("Cleaning {} data (opts={:?})", browser, opts);

        if self.is_browser_running(browser) {
            if !opts.quit_if_running {
                return PrivacyCleanResult {
                    browser,
                    paths_deleted: 0,
                    bytes_freed: 0,
                    errors: vec![format!(
                        "{} is currently running. Please quit the browser before cleaning.",
                        browser
                    )],
                    status: PrivacyCleanStatus::BlockedByRunning { browser },
                };
            }

            if let Err(e) = self.quit_browser(browser) {
                warn!("Quit request for {} failed: {}", browser, e);
                return PrivacyCleanResult {
                    browser,
                    paths_deleted: 0,
                    bytes_freed: 0,
                    errors: vec![e.to_string()],
                    status: PrivacyCleanStatus::QuitFailed {
                        browser,
                        reason: e.to_string(),
                    },
                };
            }

            if !self.wait_until_quit(browser, Duration::from_millis(opts.wait_after_quit_ms)) {
                let reason = format!(
                    "{} did not exit within {} ms",
                    browser, opts.wait_after_quit_ms
                );
                warn!("{}", reason);
                return PrivacyCleanResult {
                    browser,
                    paths_deleted: 0,
                    bytes_freed: 0,
                    errors: vec![reason.clone()],
                    status: PrivacyCleanStatus::QuitFailed { browser, reason },
                };
            }
        }

        let mut paths = self.get_browser_paths(browser);

        // Sort so SQLite journal files (-wal, -shm) are deleted before the
        // main .db file. If deletion is interrupted mid-way, leaving only
        // the main DB (without stale journals) is the safest partial state.
        paths.sort_by(|a, b| {
            let a_is_journal = Self::is_sqlite_journal(a);
            let b_is_journal = Self::is_sqlite_journal(b);
            // journals first (true > false when reversed)
            b_is_journal.cmp(&a_is_journal)
        });

        let mut result = PrivacyCleanResult {
            browser,
            paths_deleted: 0,
            bytes_freed: 0,
            errors: Vec::new(),
            status: PrivacyCleanStatus::Cleaned,
        };
        let cleaner = Cleaner::new();

        for path in paths {
            if !path.exists() {
                continue;
            }

            // Path safety: only delete under ~/Library/
            if !self.is_safe_path(&path) {
                result.errors.push(format!(
                    "Refused to delete {}: outside ~/Library/",
                    path.display()
                ));
                continue;
            }

            let size = calculate_size(&path);
            let mode =
                crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::BrowserPrivacy)
                    .default_mode;
            match cleaner.delete_file(&path, mode) {
                Ok(()) => {
                    debug!("Removed: {:?}", path);
                    result.paths_deleted += 1;
                    result.bytes_freed += size;
                }
                Err(e) => {
                    warn!("Failed to remove {:?}: {}", path, e);
                    result.errors.push(format!("{}: {e}", path.display()));
                }
            }
        }

        info!(
            "Cleaned {} data: {} paths, {} freed, {} errors",
            browser,
            result.paths_deleted,
            result.human_readable_freed(),
            result.errors.len()
        );
        result
    }

    /// Send a graceful Quit AppleEvent to the browser via `osascript`.
    ///
    /// Mirrors what CleanMyMac does — the browser honors its own
    /// unsaved-tabs dialog (Safari) / session-restore prompt (Chrome)
    /// rather than being force-killed. Returns `Err` if `osascript` is
    /// missing or exits non-zero; returns `Ok` as soon as the AppleEvent
    /// is acknowledged (caller must still poll for actual exit).
    pub fn quit_browser(&self, browser: Browser) -> Result<()> {
        let app_name = browser.osascript_app_name();
        let script = format!("tell application \"{app_name}\" to quit");
        info!("Requesting {} to quit via osascript", app_name);
        let output = self
            .runner
            .run(OSASCRIPT_PATH, &["-e", &script])
            .map_err(|e| anyhow!("osascript invocation failed: {e}"))?;
        if !output.success {
            let stderr = output.stderr_str();
            return Err(anyhow!(
                "osascript returned non-zero for quit {}: {}",
                app_name,
                stderr.trim()
            ));
        }
        Ok(())
    }

    /// Poll `is_browser_running` at 100 ms cadence until the process is
    /// gone or `budget` elapses. Returns `true` if the browser exited,
    /// `false` on timeout.
    fn wait_until_quit(&self, browser: Browser, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        let poll_interval = Duration::from_millis(100);
        loop {
            if !self.is_browser_running(browser) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(poll_interval);
        }
    }

    /// Check if a path is a SQLite journal file (-wal or -shm).
    fn is_sqlite_journal(path: &Path) -> bool {
        path.to_str()
            .is_some_and(|s| s.ends_with("-wal") || s.ends_with("-shm"))
    }

    /// Verify path is under `~/Library/` using canonical paths to prevent traversal
    fn is_safe_path(&self, path: &Path) -> bool {
        crate::utils::is_path_under(path, &[&self.library_dir])
    }
}

impl Default for PrivacyCleaner {
    fn default() -> Self {
        // Use home_dir with a non-functional fallback that avoids panicking.
        // Callers should prefer PrivacyCleaner::new() which returns Result.
        let home = crate::home_dir().unwrap_or_else(|| {
            tracing::warn!("PrivacyCleaner::default(): home directory unavailable, using non-functional fallback");
            std::path::PathBuf::from("/nonexistent")
        });
        let library_dir = home.join("Library");
        Self {
            home_dir: home,
            library_dir,
            running_check: None,
            runner: Arc::new(SystemCommandRunner::new()),
        }
    }
}

/// Permanently remove a path through the central mutation authority.
#[cfg(test)]
fn remove_path(path: &Path) -> Result<()> {
    let mode = crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::BrowserPrivacy)
        .default_mode;
    Cleaner::new().delete_file(path, mode)?;
    Ok(())
}

/// Calculate size of a file or directory tree
fn calculate_size(path: &Path) -> u64 {
    crate::utils::calculate_dir_size(path)
}

/// Test-only constructors for [`PrivacyCleaner`] shared across the
/// privacy submodules. Sibling tests need access to the private
/// `running_check` / `runner` fields, so we expose factory helpers as
/// `pub(super)` rather than reach into struct internals from each
/// sibling.
#[cfg(test)]
pub(super) mod test_support {
    use super::{
        Arc, BrowserRunningCheck, CommandRunner, Path, PrivacyCleaner, SystemCommandRunner,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// `PrivacyCleaner` rooted at `dir` with running-check forced to
    /// "not running" so tests skip the live-browser guard.
    pub(crate) fn make_cleaner(dir: &Path) -> PrivacyCleaner {
        PrivacyCleaner {
            home_dir: dir.to_path_buf(),
            library_dir: dir.join("Library"),
            running_check: Some(Arc::new(|_| false)),
            runner: Arc::new(SystemCommandRunner::new()),
        }
    }

    /// `PrivacyCleaner` whose `is_browser_running` returns `true` for
    /// the first `running_calls` invocations, then `false` — models
    /// "quit worked after N polls" without touching real processes.
    pub(crate) fn cleaner_with_running_sequence(
        dir: &Path,
        running_calls: usize,
        runner: Arc<dyn CommandRunner>,
    ) -> PrivacyCleaner {
        let counter = Arc::new(AtomicUsize::new(0));
        let running_check: BrowserRunningCheck = Arc::new(move |_browser| {
            let prior = counter.fetch_add(1, Ordering::SeqCst);
            prior < running_calls
        });
        PrivacyCleaner {
            home_dir: dir.to_path_buf(),
            library_dir: dir.join("Library"),
            running_check: Some(running_check),
            runner,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::make_cleaner;
    use super::*;
    use std::fs;

    #[test]
    fn test_browser_name() {
        assert_eq!(Browser::Safari.name(), "Safari");
        assert_eq!(Browser::Chrome.name(), "Chrome");
        assert_eq!(Browser::Firefox.name(), "Firefox");
        assert_eq!(Browser::Arc.name(), "Arc");
        assert_eq!(Browser::Edge.name(), "Edge");
        assert_eq!(Browser::Brave.name(), "Brave");
        assert_eq!(Browser::Opera.name(), "Opera");
    }

    #[test]
    fn test_browser_display() {
        assert_eq!(format!("{}", Browser::Safari), "Safari");
        assert_eq!(format!("{}", Browser::Chrome), "Chrome");
    }

    #[test]
    fn test_browser_all() {
        let browsers = Browser::all();
        assert_eq!(browsers.len(), 7);
        assert!(browsers.contains(&Browser::Safari));
        assert!(browsers.contains(&Browser::Chrome));
        assert!(browsers.contains(&Browser::Firefox));
        assert!(browsers.contains(&Browser::Arc));
        assert!(browsers.contains(&Browser::Edge));
        assert!(browsers.contains(&Browser::Brave));
        assert!(browsers.contains(&Browser::Opera));
    }

    #[test]
    fn test_browser_all_returns_static_slice() {
        // No allocation — returns &'static [Browser]
        let a = Browser::all();
        let b = Browser::all();
        assert!(std::ptr::eq(a, b));
    }

    #[test]
    fn test_browser_serde_roundtrip() {
        let browser = Browser::Chrome;
        let json = serde_json::to_string(&browser).unwrap();
        let deserialized: Browser = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, browser);
    }

    #[test]
    fn test_browser_data_serde_roundtrip() {
        let data = BrowserData {
            browser: Browser::Chrome,
            data_paths: vec![PathBuf::from("/tmp/test")],
            total_size: 12345,
            is_installed: true,
            is_running: false,
        };
        let json = serde_json::to_string(&data).unwrap();
        let deserialized: BrowserData = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, data);
    }

    #[test]
    fn test_browser_data_human_readable_size() {
        let data = BrowserData {
            browser: Browser::Safari,
            data_paths: vec![],
            total_size: 1_048_576,
            is_installed: true,
            is_running: false,
        };
        let readable = data.human_readable_size();
        assert!(!readable.is_empty());
    }

    #[test]
    fn test_privacy_clean_result() {
        let result = PrivacyCleanResult {
            browser: Browser::Chrome,
            paths_deleted: 3,
            bytes_freed: 2_000_000,
            errors: vec![],
            status: PrivacyCleanStatus::Cleaned,
        };
        assert!(result.is_success());
        assert!(!result.human_readable_freed().is_empty());
    }

    #[test]
    fn test_privacy_clean_result_with_errors() {
        let result = PrivacyCleanResult {
            browser: Browser::Safari,
            paths_deleted: 1,
            bytes_freed: 100,
            errors: vec!["permission denied".into()],
            status: PrivacyCleanStatus::Cleaned,
        };
        assert!(!result.is_success());
    }

    #[test]
    fn test_privacy_cleaner_creation() {
        let cleaner = PrivacyCleaner::new().unwrap();
        assert!(!cleaner.home_dir.as_os_str().is_empty());
        assert!(cleaner.library_dir.to_string_lossy().contains("Library"));
    }

    #[test]
    fn test_calculate_size_nonexistent() {
        assert_eq!(calculate_size(Path::new("/nonexistent/path/12345")), 0);
    }

    #[test]
    fn test_calculate_size_with_tempfile() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        fs::write(&file_path, "hello world").unwrap(); // 11 bytes

        let size = calculate_size(&file_path);
        assert_eq!(size, 11);
    }

    #[test]
    fn test_calculate_size_directory() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        fs::write(temp_dir.path().join("a.txt"), "aaa").unwrap(); // 3
        fs::write(temp_dir.path().join("b.txt"), "bbb").unwrap(); // 3

        let size = calculate_size(temp_dir.path());
        assert_eq!(size, 6);
    }

    #[test]
    fn test_is_safe_path() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = make_cleaner(temp_dir.path());

        // Path must physically exist for canonicalize() to work
        let lib_path = temp_dir.path().join("Library/Caches/something");
        fs::create_dir_all(&lib_path).unwrap();
        assert!(cleaner.is_safe_path(&lib_path));

        assert!(!cleaner.is_safe_path(Path::new("/etc/passwd")));
        assert!(!cleaner.is_safe_path(Path::new("/tmp/hack")));
        // Non-existent path under Library → rejected (canonicalize fails)
        assert!(!cleaner.is_safe_path(&temp_dir.path().join("Library/nonexistent")));
    }

    #[test]
    fn test_remove_path_file() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file = temp_dir.path().join("test.txt");
        fs::write(&file, "data").unwrap();
        assert!(file.exists());

        remove_path(&file).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn test_remove_path_directory() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let subdir = temp_dir.path().join("subdir");
        fs::create_dir_all(&subdir).unwrap();
        fs::write(subdir.join("file.txt"), "data").unwrap();

        remove_path(&subdir).unwrap();
        assert!(!subdir.exists());
    }

    #[test]
    fn test_scan_browsers_runs_without_panic() {
        let cleaner = PrivacyCleaner::new().unwrap();
        let result = cleaner.scan_browsers();
        assert!(result.is_ok());
    }

    #[test]
    fn test_osascript_app_name_display_map() {
        assert_eq!(Browser::Safari.osascript_app_name(), "Safari");
        assert_eq!(Browser::Chrome.osascript_app_name(), "Google Chrome");
        assert_eq!(Browser::Brave.osascript_app_name(), "Brave Browser");
        assert_eq!(Browser::Edge.osascript_app_name(), "Microsoft Edge");
    }

    #[test]
    fn test_privacy_clean_options_default() {
        let opts = PrivacyCleanOptions::default();
        assert!(!opts.quit_if_running);
        assert_eq!(opts.wait_after_quit_ms, 3_000);
    }

    #[test]
    fn test_privacy_clean_status_serde_roundtrip() {
        let status = PrivacyCleanStatus::QuitFailed {
            browser: Browser::Safari,
            reason: "timeout".into(),
        };
        let json = serde_json::to_string(&status).unwrap();
        let decoded: PrivacyCleanStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, status);
    }
}
