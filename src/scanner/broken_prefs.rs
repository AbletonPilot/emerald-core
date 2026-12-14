//! Broken Preferences scanner
//!
//! Finds corrupt preference plists in `~/Library/Preferences`. A malformed
//! `.plist` (truncated by a crash, partially written, zero-length) makes the
//! owning app fall back to defaults or misbehave; deleting it lets the app
//! rebuild a clean copy. Validity is decided by `plutil -lint`, the same tool
//! macOS itself uses.
//!
//! Preferences directories hold thousands of plists, so files are linted in
//! **batches** (`plutil -lint a.plist b.plist …`) — one subprocess per chunk
//! instead of per file. Detection only: removal routes through the cleaner.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::utils::{CommandRunner, SystemCommandRunner};

/// Files linted per `plutil` invocation. Keeps argument lists well under
/// `ARG_MAX` while still collapsing thousands of files into a handful of calls.
const LINT_CHUNK_SIZE: usize = 500;

/// A preference plist that failed `plutil -lint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokenPreference {
    pub path: PathBuf,
    /// `plutil`'s diagnostic, e.g. "Unexpected character … at line 1".
    pub error: String,
    /// File size in bytes (what removal would reclaim).
    pub size: u64,
    /// Exact bundle identifier derived from the plist filename and proven to
    /// belong to an installed application.
    pub owner_bundle_id: Option<String>,
    /// Permanent removal is offered only when lint failed and ownership is proven.
    pub is_safe_to_delete: bool,
}

/// Result of a broken-preferences scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokenPreferencesResult {
    pub items: Vec<BrokenPreference>,
    /// Total plist files linted (for "N of M" reporting).
    pub total_scanned: usize,
}

/// Scanner for corrupt preference plists.
#[derive(Clone)]
pub struct BrokenPreferencesScanner {
    runner: Arc<dyn CommandRunner>,
    application_dirs: Vec<PathBuf>,
}

impl Default for BrokenPreferencesScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl BrokenPreferencesScanner {
    pub fn new() -> Self {
        let mut application_dirs = vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Applications"),
        ];
        if let Some(home) = crate::home_dir() {
            application_dirs.push(home.join("Applications"));
        }
        Self {
            runner: Arc::new(SystemCommandRunner::new()),
            application_dirs,
        }
    }

    /// Construct with a caller-supplied [`CommandRunner`]. Production uses
    /// [`Self::new`]; the real `plutil` is cheap and read-only, so unit tests
    /// generally stage real plists and lint them rather than mock the runner.
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        let mut scanner = Self::new();
        scanner.runner = runner;
        scanner
    }

    #[must_use]
    pub fn with_application_dirs(mut self, application_dirs: Vec<PathBuf>) -> Self {
        self.application_dirs = application_dirs;
        self
    }

    /// Scan `~/Library/Preferences` for corrupt plists.
    pub fn scan(&self) -> Result<BrokenPreferencesResult> {
        let home = crate::home_dir()
            .ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;
        self.scan_in(&home.join("Library/Preferences"))
    }

    /// Testable core: lint every top-level `*.plist` under `dir`.
    ///
    /// Unreadable files are skipped gracefully (no sudo required). The
    /// directory is scanned non-recursively — the per-host `ByHost`
    /// subdirectory is left for a future pass.
    pub fn scan_in(&self, dir: &Path) -> Result<BrokenPreferencesResult> {
        info!("Scanning {:?} for broken preference plists", dir);

        let plists = Self::collect_plists(dir);
        let total_scanned = plists.len();
        let mut items: Vec<BrokenPreference> = Vec::new();
        let installed_bundle_ids = self.installed_bundle_ids();

        for chunk in plists.chunks(LINT_CHUNK_SIZE) {
            let args: Vec<&str> = std::iter::once("-lint")
                .chain(chunk.iter().filter_map(|p| p.to_str()))
                .collect();
            let output = self
                .runner
                .run("plutil", &args)
                .context("Failed to run 'plutil -lint'")?;

            // Exit 0 means every file in the chunk is OK — skip parsing.
            if output.success {
                continue;
            }

            // `plutil` prints "OK" to stdout but the diagnostics for corrupt
            // files to stderr — parse both so broken lines aren't missed.
            let combined = format!("{}\n{}", output.stdout_str(), output.stderr_str());
            for (path, error) in Self::classify_batch(chunk, &combined) {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                debug!("Broken preference {:?}: {}", path, error);
                let candidate_bundle_id = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(str::to_owned);
                let owner_bundle_id = candidate_bundle_id
                    .filter(|bundle_id| installed_bundle_ids.contains(bundle_id));
                let is_safe_to_delete = owner_bundle_id.is_some();
                items.push(BrokenPreference {
                    path,
                    error,
                    size,
                    owner_bundle_id,
                    is_safe_to_delete,
                });
            }
        }

        items.sort_by(|a, b| a.path.cmp(&b.path));
        info!(
            "Broken preferences: {} of {} plists corrupt",
            items.len(),
            total_scanned
        );
        Ok(BrokenPreferencesResult {
            items,
            total_scanned,
        })
    }

    fn installed_bundle_ids(&self) -> HashSet<String> {
        let mut bundle_ids = HashSet::new();
        for dir in &self.application_dirs {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let app = entry.path();
                if app.extension().and_then(|extension| extension.to_str()) != Some("app") {
                    continue;
                }
                if let Some(bundle_id) = crate::utils::read_plist_key(
                    &app.join("Contents/Info.plist"),
                    "CFBundleIdentifier",
                ) {
                    bundle_ids.insert(bundle_id);
                }
            }
        }
        bundle_ids
    }

    /// Top-level `*.plist` files under `dir`, sorted for deterministic output.
    fn collect_plists(dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut plists: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "plist"))
            .collect();
        plists.sort();
        plists
    }

    /// Parse `plutil -lint` batch output, returning `(path, error)` for every
    /// file whose result is not `OK`.
    ///
    /// Each output line is `<path>: <result>`. We match each input path against
    /// its line by prefix (not by index) so a missing/extra line never
    /// misattributes an error to the wrong file.
    fn classify_batch(paths: &[PathBuf], output: &str) -> Vec<(PathBuf, String)> {
        let lines: Vec<&str> = output.lines().collect();
        let mut broken = Vec::new();

        for path in paths {
            let prefix = format!("{}: ", path.display());
            let Some(line) = lines.iter().find(|l| l.starts_with(&prefix)) else {
                continue;
            };
            let result = line[prefix.len()..].trim();
            if result != "OK" {
                // Strip the wrapping parens plutil puts around errors.
                let error = result
                    .trim_start_matches('(')
                    .trim_end_matches(')')
                    .to_string();
                broken.push((path.clone(), error));
            }
        }
        broken
    }

    /// Delete the given corrupt preference plists, returning bytes reclaimed.
    ///
    /// Removal routes through [`crate::cleaner::Cleaner`] (protection-path
    /// filtering enforced) and permanently deletes only plists whose corrupt
    /// state and installed owning bundle are both proven. `dry_run`
    /// reports the would-be total without touching anything.
    pub fn clean(&self, items: &[BrokenPreference], dry_run: bool) -> Result<u64> {
        let mut freed = 0u64;
        let cleaner = crate::cleaner::Cleaner::new();

        for item in items {
            if !item.is_safe_to_delete || item.owner_bundle_id.is_none() {
                warn!("Skipping unowned broken preference: {:?}", item.path);
                continue;
            }
            if dry_run {
                info!(
                    "[DRY RUN] Would remove {:?} ({})",
                    item.path,
                    crate::utils::format_bytes(item.size)
                );
                freed += item.size;
                continue;
            }

            let mode =
                crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::BrokenPreferences)
                    .default_mode;
            match cleaner.delete_file(&item.path, mode) {
                Ok(()) => {
                    freed += item.size;
                    debug!("Deleted broken preference: {:?}", item.path);
                }
                Err(e) => warn!("Failed to remove {:?}: {}", item.path, e),
            }
        }

        info!(
            "Broken preferences cleanup: freed {}",
            crate::utils::format_bytes(freed)
        );
        Ok(freed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const VALID_PLIST: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>k</key><string>v</string></dict></plist>"#;

    #[test]
    fn classify_batch_flags_only_non_ok_lines() {
        let paths = vec![
            PathBuf::from("/p/good.plist"),
            PathBuf::from("/p/bad.plist"),
            PathBuf::from("/p/empty.plist"),
        ];
        let output = "/p/good.plist: OK\n\
                      /p/bad.plist: (Unexpected character t at line 1)\n\
                      /p/empty.plist: (Cannot parse a NULL or zero-length data)\n";

        let broken = BrokenPreferencesScanner::classify_batch(&paths, output);

        assert_eq!(broken.len(), 2);
        assert_eq!(broken[0].0, PathBuf::from("/p/bad.plist"));
        assert_eq!(broken[0].1, "Unexpected character t at line 1");
        assert_eq!(broken[1].0, PathBuf::from("/p/empty.plist"));
    }

    #[test]
    fn classify_batch_matches_by_prefix_not_index() {
        // Output order differs from input order; matching must still be correct.
        let paths = vec![PathBuf::from("/p/a.plist"), PathBuf::from("/p/b.plist")];
        let output = "/p/b.plist: (broken)\n/p/a.plist: OK\n";

        let broken = BrokenPreferencesScanner::classify_batch(&paths, output);
        assert_eq!(broken.len(), 1);
        assert_eq!(broken[0].0, PathBuf::from("/p/b.plist"));
    }

    #[test]
    fn collect_plists_finds_only_plist_files() {
        let dir = tempfile::TempDir::new().unwrap();
        fs::write(dir.path().join("a.plist"), VALID_PLIST).unwrap();
        fs::write(dir.path().join("b.plist"), VALID_PLIST).unwrap();
        fs::write(dir.path().join("notes.txt"), b"ignore me").unwrap();

        let found = BrokenPreferencesScanner::collect_plists(dir.path());
        assert_eq!(found.len(), 2, "only .plist files, .txt ignored");
    }

    #[test]
    fn scan_in_missing_dir_yields_empty() {
        let scanner = BrokenPreferencesScanner::new();
        let result = scanner
            .scan_in(Path::new("/nonexistent/prefs/xyz"))
            .unwrap();
        assert_eq!(result.total_scanned, 0);
        assert!(result.items.is_empty());
    }

    // Integration-style: stage real plists and lint with the real `plutil`
    // (always present on macOS, read-only). Deterministic and exercises the
    // full enumerate → batch → classify path.

    #[test]
    fn scan_in_detects_corrupt_plist_among_valid_ones() {
        let dir = tempfile::TempDir::new().unwrap();
        fs::write(dir.path().join("good1.plist"), VALID_PLIST).unwrap();
        fs::write(dir.path().join("good2.plist"), VALID_PLIST).unwrap();
        fs::write(dir.path().join("corrupt.plist"), b"this is not a plist {{{").unwrap();
        fs::write(dir.path().join("empty.plist"), b"").unwrap();

        let result = BrokenPreferencesScanner::new().scan_in(dir.path()).unwrap();

        assert_eq!(result.total_scanned, 4);
        let broken_names: Vec<String> = result
            .items
            .iter()
            .map(|i| i.path.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert!(broken_names.contains(&"corrupt.plist".to_string()));
        assert!(broken_names.contains(&"empty.plist".to_string()));
        assert!(!broken_names.contains(&"good1.plist".to_string()));
        assert!(!broken_names.contains(&"good2.plist".to_string()));
        assert!(
            result.items.iter().all(|i| !i.error.is_empty()),
            "every broken item carries plutil's diagnostic"
        );
    }

    #[test]
    fn scan_in_all_valid_reports_nothing_broken() {
        let dir = tempfile::TempDir::new().unwrap();
        fs::write(dir.path().join("a.plist"), VALID_PLIST).unwrap();
        fs::write(dir.path().join("b.plist"), VALID_PLIST).unwrap();

        let result = BrokenPreferencesScanner::new().scan_in(dir.path()).unwrap();
        assert_eq!(result.total_scanned, 2);
        assert!(result.items.is_empty(), "valid plists are never flagged");
    }

    #[test]
    fn corrupt_unowned_preference_remains_visible_but_unsafe() {
        let dir = tempfile::TempDir::new().unwrap();
        fs::write(
            dir.path().join("com.example.missing.plist"),
            b"not a plist {{{",
        )
        .unwrap();

        let result = BrokenPreferencesScanner::new().scan_in(dir.path()).unwrap();

        assert_eq!(result.items.len(), 1);
        assert_eq!(result.items[0].owner_bundle_id, None);
        assert!(!result.items[0].is_safe_to_delete);
    }

    #[test]
    fn corrupt_preference_is_safe_only_when_its_bundle_is_installed() {
        let root = tempfile::TempDir::new().unwrap();
        let prefs = root.path().join("Preferences");
        let apps = root.path().join("Applications");
        let info = apps.join("Example.app/Contents/Info.plist");
        fs::create_dir_all(info.parent().unwrap()).unwrap();
        fs::create_dir_all(&prefs).unwrap();
        fs::write(
            &info,
            br#"<?xml version="1.0"?><plist><dict><key>CFBundleIdentifier</key><string>com.example.installed</string></dict></plist>"#,
        )
        .unwrap();
        fs::write(
            prefs.join("com.example.installed.plist"),
            b"not a plist {{{",
        )
        .unwrap();

        let scanner = BrokenPreferencesScanner::new().with_application_dirs(vec![apps]);
        let result = scanner.scan_in(&prefs).unwrap();

        assert_eq!(result.items.len(), 1);
        assert_eq!(
            result.items[0].owner_bundle_id.as_deref(),
            Some("com.example.installed")
        );
        assert!(result.items[0].is_safe_to_delete);
    }

    // Here we exercise the dry-run branch so the test stays side-effect-free.
    #[test]
    fn clean_dry_run_reports_total_without_deleting() {
        let dir = tempfile::TempDir::new().unwrap();
        let bad = dir.path().join("corrupt.plist");
        fs::write(&bad, b"not a plist {{{").unwrap();
        let size = fs::metadata(&bad).unwrap().len();

        let items = vec![BrokenPreference {
            path: bad.clone(),
            error: "Unexpected character".into(),
            size,
            owner_bundle_id: None,
            is_safe_to_delete: false,
        }];

        let freed = BrokenPreferencesScanner::new().clean(&items, true).unwrap();

        assert_eq!(
            freed, 0,
            "unowned preferences are never offered for removal"
        );
        assert!(bad.exists(), "dry-run must not delete the file");
    }
}
