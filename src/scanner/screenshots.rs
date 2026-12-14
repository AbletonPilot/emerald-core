//! Dedicated **screenshot** cleanup — find the screenshot files macOS scatters
//! across the Desktop (and the user's configured capture location) and move the
//! ones the user picks through the engine's identity-bound cleanup preview.
//!
//! ## Why a dedicated scanner
//!
//! Screenshots are the single biggest source of Desktop clutter on a Mac, but
//! the generic Downloads / large-file / old-file scanners don't target them —
//! they live on the Desktop, are often small individually, and accumulate
//! silently. CleanMyMac surfaces them as their own category for exactly this
//! reason.
//!
//! ## Detection (precision over recall)
//!
//! macOS names captures with a **localized prefix followed by a date**, e.g.
//! `Screenshot 2026-06-24 at 10.30.00.png` / `스크린샷 2026-06-24 ...`. We match
//! that exact shape — a known prefix immediately followed by a digit — plus an
//! image/video extension, scanning only the **top level** of the capture
//! directories. That rejects a user file named `Screenshot of plan.png` (no
//! leading date) and never recurses into organized folders. Mutations route
//! through the engine-owned preview and its typed deletion policy.
//!
//! Third-party tools (CleanShot, Shottr, …) and renamed screenshots are out of
//! scope for now — we only claim macOS-native captures to avoid false positives.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::utils::CommandRunner;

/// Localized prefixes macOS uses for screenshot / screen-recording files. The
/// prefix must be followed immediately by a digit (the capture date) to match.
const SCREENSHOT_PREFIXES: &[&str] = &[
    "screenshot ",       // macOS (English)
    "screen shot ",      // older macOS (English, pre-10.14)
    "스크린샷 ",         // macOS (Korean)
    "screen recording ", // macOS screen recording (English)
    "화면 기록 ",        // macOS screen recording (Korean)
    // Canonically decomposed spellings returned by native macOS filesystems.
    "\u{1109}\u{1173}\u{110f}\u{1173}\u{1105}\u{1175}\u{11ab}\u{1109}\u{1163}\u{11ba} ",
    "\u{1112}\u{116a}\u{1106}\u{1167}\u{11ab} \u{1100}\u{1175}\u{1105}\u{1169}\u{11a8} ",
];

/// Extensions a macOS capture can carry (still images + screen recordings).
const SCREENSHOT_EXTS: &[&str] = &["png", "jpg", "jpeg", "heic", "tiff", "gif", "mov", "mp4"];

/// A single screenshot file flagged for cleanup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenshotItem {
    pub path: PathBuf,
    pub size: u64,
    /// Days since last modification (0 when the mtime can't be read).
    pub age_days: u64,
    pub last_modified: Option<SystemTime>,
}

/// Aggregated result of a screenshot scan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenshotsScanResult {
    pub items: Vec<ScreenshotItem>,
    pub total_size: u64,
}

impl ScreenshotsScanResult {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            items: Vec::new(),
            total_size: 0,
        }
    }
}

/// Scanner for macOS screenshot files.
#[derive(Clone)]
pub struct ScreenshotsScanner {
    home_dir: PathBuf,
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for ScreenshotsScanner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenshotsScanner")
            .field("home_dir", &self.home_dir)
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Default for ScreenshotsScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreenshotsScanner {
    #[must_use]
    pub fn new() -> Self {
        let home_dir = crate::home_dir().unwrap_or_else(|| {
            warn!("Cannot determine home directory for ScreenshotsScanner");
            PathBuf::from("/tmp/emerald-fallback")
        });
        Self {
            home_dir,
            runner: Arc::new(crate::utils::SystemCommandRunner::new()),
        }
    }

    /// Construct rooted at a caller-supplied home directory (integration tests).
    #[must_use]
    pub fn with_home(home_dir: PathBuf) -> Self {
        Self {
            home_dir,
            runner: Arc::new(crate::utils::SystemCommandRunner::new()),
        }
    }

    /// Construct with a caller-supplied [`CommandRunner`] so unit tests can stub
    /// the `defaults read com.apple.screencapture location` lookup.
    #[must_use]
    pub fn with_runner(home_dir: PathBuf, runner: Arc<dyn CommandRunner>) -> Self {
        Self { home_dir, runner }
    }

    /// Scan the resolved capture directories for screenshots.
    pub fn scan(&self) -> Result<ScreenshotsScanResult> {
        self.scan_with_capture_roots().map(|(result, _)| result)
    }

    /// Return the exact existing roots used by this scan so the engine can
    /// bind cleanup scope to scanner-owned configuration.
    pub(crate) fn scan_with_capture_roots(&self) -> Result<(ScreenshotsScanResult, Vec<PathBuf>)> {
        let dirs = self.capture_dirs();
        info!("Scanning {} screenshot location(s)", dirs.len());
        Ok((self.scan_dirs(&dirs), dirs))
    }

    /// Resolve the directories to scan: the user's configured capture location
    /// (`com.apple.screencapture location`, if set and existing) plus the
    /// `~/Desktop` default. Deduplicated; non-existent paths dropped.
    fn capture_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();

        if let Some(custom) = self.configured_location() {
            dirs.push(custom);
        }
        dirs.push(self.home_dir.join("Desktop"));

        let mut seen = std::collections::HashSet::new();
        dirs.into_iter()
            .filter(|d| seen.insert(d.clone()))
            .filter(|d| d.exists())
            .collect()
    }

    /// Read the custom screenshot location from `defaults`, expanding a leading
    /// `~`. Returns `None` when unset (the default is the Desktop, added
    /// separately) or the lookup fails.
    fn configured_location(&self) -> Option<PathBuf> {
        let out = self
            .runner
            .run("defaults", &["read", "com.apple.screencapture", "location"])
            .ok()?;
        if !out.success {
            return None;
        }
        let raw = out.stdout_str();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(self.expand_tilde(trimmed))
    }

    /// Expand a leading `~` / `~/` against this scanner's home directory.
    fn expand_tilde(&self, path: &str) -> PathBuf {
        if let Some(rest) = path.strip_prefix("~/") {
            self.home_dir.join(rest)
        } else if path == "~" {
            self.home_dir.clone()
        } else {
            PathBuf::from(path)
        }
    }

    /// Scan the given directories' **top level** for screenshot files. Pure —
    /// no Spotlight or subprocess — so tests drive it with a `TempDir`.
    #[must_use]
    pub fn scan_dirs(&self, dirs: &[PathBuf]) -> ScreenshotsScanResult {
        let now = SystemTime::now();
        let mut items: Vec<ScreenshotItem> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(dir) else {
                debug!("Cannot read screenshot dir: {:?}", dir);
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !is_screenshot(name) {
                    continue;
                }
                // `symlink_metadata` does NOT follow links, so a symlink named
                // like a screenshot is skipped (is_file() == false) — we only
                // ever flag genuine regular files for deletion.
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                if !seen.insert(path.clone()) {
                    continue;
                }
                let last_modified = meta.modified().ok();
                let age_days = last_modified
                    .and_then(|m| now.duration_since(m).ok())
                    .map(|d| d.as_secs() / crate::SECS_PER_DAY)
                    .unwrap_or(0);
                items.push(ScreenshotItem {
                    path,
                    size: meta.len(),
                    age_days,
                    last_modified,
                });
            }
        }

        items.sort_by_key(|b| std::cmp::Reverse(b.size));
        let total_size = items.iter().map(|i| i.size).sum();
        info!(
            "Screenshot scan complete: {} item(s), {}",
            items.len(),
            crate::utils::format_bytes(total_size)
        );
        ScreenshotsScanResult { items, total_size }
    }
}

/// Is `name` a macOS-native screenshot/recording filename?
///
/// Requires one of [`SCREENSHOT_PREFIXES`] immediately followed by a digit (the
/// capture date) **and** an image/video extension. High precision: matches
/// `Screenshot 2026-06-24 at 10.30.00.png` but not `Screenshot of plan.png`.
pub(crate) fn is_screenshot(name: &str) -> bool {
    let lower = name.to_lowercase();

    let ext_ok = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| SCREENSHOT_EXTS.contains(&e))
        .unwrap_or(false);
    if !ext_ok {
        return false;
    }

    SCREENSHOT_PREFIXES.iter().any(|prefix| {
        lower
            .strip_prefix(prefix)
            .and_then(|rest| rest.chars().next())
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn is_screenshot_matches_macos_native_formats() {
        assert!(is_screenshot("Screenshot 2026-06-24 at 10.30.00.png"));
        assert!(is_screenshot("Screen Shot 2019-01-01 at 9.00.00 AM.png"));
        assert!(is_screenshot("스크린샷 2026-06-24 오전 10.30.00.png"));
        assert!(is_screenshot("Screen Recording 2026-06-24 at 11.00.00.mov"));
        // Case-insensitive prefix.
        assert!(is_screenshot("SCREENSHOT 2026-06-24.png"));
    }

    #[test]
    fn is_screenshot_matches_decomposed_korean_capture_names() {
        // Native macOS directory enumeration can return Hangul in canonical NFD.
        let screenshot =
            "\u{1109}\u{1173}\u{110f}\u{1173}\u{1105}\u{1175}\u{11ab}\u{1109}\u{1163}\u{11ba} ";
        let recording =
            "\u{1112}\u{116a}\u{1106}\u{1167}\u{11ab} \u{1100}\u{1175}\u{1105}\u{1169}\u{11a8} ";
        assert!(is_screenshot(&format!("{screenshot}2026-10-15.png")));
        assert!(is_screenshot(&format!("{recording}2026-10-15.mov")));
        assert!(!is_screenshot(&format!("{screenshot}notes.png")));
        assert!(!is_screenshot(&format!("{recording}2026-10-15.pdf")));
    }

    #[test]
    fn is_screenshot_rejects_non_screenshots() {
        // Right prefix but no leading date → a user file, not a capture.
        assert!(!is_screenshot("Screenshot of plan.png"));
        assert!(!is_screenshot("screenshot-notes.png"));
        // Screenshot-looking name but wrong extension.
        assert!(!is_screenshot("Screenshot 2026-06-24.txt"));
        // Unrelated files.
        assert!(!is_screenshot("invoice 2026.pdf"));
        assert!(!is_screenshot("IMG_2026.png"));
        assert!(!is_screenshot("CleanShot 2026-06-24.png")); // third-party, out of scope
    }

    /// Build a Desktop-like dir with two real screenshots and three decoys,
    /// then confirm only the captures are flagged, largest-first.
    fn staged_desktop() -> (TempDir, ScreenshotsScanner) {
        let tmp = TempDir::new().unwrap();
        let desktop = tmp.path().join("Desktop");
        fs::create_dir_all(&desktop).unwrap();

        fs::write(
            desktop.join("Screenshot 2026-06-24 at 10.30.00.png"),
            vec![0u8; 300],
        )
        .unwrap();
        fs::write(
            desktop.join("스크린샷 2026-06-23 오후 2.00.00.png"),
            vec![0u8; 500],
        )
        .unwrap();
        // Decoys that must NOT be flagged.
        fs::write(desktop.join("Screenshot of plan.png"), vec![0u8; 999]).unwrap();
        fs::write(desktop.join("budget.xlsx"), vec![0u8; 999]).unwrap();
        fs::write(desktop.join("vacation.png"), vec![0u8; 999]).unwrap();

        let scanner = ScreenshotsScanner::with_home(tmp.path().to_path_buf());
        (tmp, scanner)
    }

    #[test]
    fn scan_dirs_flags_only_captures_largest_first() {
        let (tmp, scanner) = staged_desktop();
        let result = scanner.scan_dirs(&[tmp.path().join("Desktop")]);

        assert_eq!(
            result.items.len(),
            2,
            "only the two native captures qualify"
        );
        assert_eq!(result.total_size, 800);
        // Largest first: the 500-byte Korean capture precedes the 300-byte one.
        assert_eq!(result.items[0].size, 500);
        assert_eq!(result.items[1].size, 300);
    }

    #[test]
    fn scan_dirs_skips_missing_directory() {
        let scanner = ScreenshotsScanner::with_home(PathBuf::from("/tmp/emerald-none"));
        let result = scanner.scan_dirs(&[PathBuf::from("/tmp/emerald-does-not-exist-xyz")]);
        assert!(result.items.is_empty());
        assert_eq!(result.total_size, 0);
    }

    #[test]
    fn configured_location_parses_and_expands_tilde() {
        use crate::utils::command_runner::mock::MockRunner;
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "defaults" && args[0] == "read")
            .times(1)
            .returns_ok(b"~/Pictures/Screenshots\n".to_vec());

        let scanner = ScreenshotsScanner::with_runner(PathBuf::from("/Users/test"), Arc::new(mock));
        assert_eq!(
            scanner.configured_location(),
            Some(PathBuf::from("/Users/test/Pictures/Screenshots"))
        );
    }

    #[test]
    fn configured_location_none_when_unset() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == "defaults")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"does not exist\n".to_vec(),
                })
            });

        let scanner = ScreenshotsScanner::with_runner(PathBuf::from("/Users/test"), Arc::new(mock));
        assert_eq!(scanner.configured_location(), None);
    }
}
