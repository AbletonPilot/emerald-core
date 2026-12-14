//! Detect **installer files for apps that are already installed** — the
//! redundant `.dmg` / `.pkg` / `.mpkg` files that pile up in `~/Downloads` after
//! you've already dragged the app to `/Applications`.
//!
//! ## Why a dedicated scanner
//!
//! The generic Downloads scanner flags every installer as "likely already
//! installed" by guesswork. This one actually **cross-references** each
//! installer against the installed-app list, so the user can confidently remove
//! only the ones whose app is genuinely present — and keep installers for apps
//! they haven't installed yet.
//!
//! ## Matching (precision over recall)
//!
//! False positives are the danger: telling the user "App X is installed, delete
//! this installer" when it isn't would push them to discard something they still
//! need. To avoid that, both the installer filename and each installed app name
//! are reduced to a **signature** — alphanumeric tokens with version numbers,
//! CPU-arch suffixes, and installer noise words stripped — and a match requires
//! the signatures to be **equal**. `Slack-4.40.120-arm64.dmg` → `slack`;
//! `Slack.app` → `slack` ⇒ match. `Slacker.dmg` → `slacker` ⇒ no match. A
//! conservative miss is fine (the installer simply isn't eligible for cleanup).
//!
//! ## Known limitations
//!
//! - **Generic names** (`Update`, `Installer`, `Setup`) are stripped to an empty
//!   signature and never match — an `Update.dmg` is not flagged as redundant
//!   just because some `Update.app` exists.
//! - **Vendor-prefix collisions**: two distinct apps that reduce to the same
//!   signature would match. Real products use compound names (`Adobe Express`,
//!   `Microsoft Word`), so a bare-vendor collision is unlikely; if it happens
//!   exact-signature matching remains the permanent-removal safety boundary.
//! - **Major-version names** (`Sketch 2`) drop the version digit, so the
//!   installer matches the app family rather than an exact version.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

// Recognized installer extensions (dmg, pkg, mpkg) are matched by
// [`InstallerKind::from_ext`]. Raw `.iso` images are intentionally excluded —
// they're rarely app installers and matching them is unreliable.

/// Tokens stripped from a filename before computing its match signature: CPU
/// arch, platform, and installer noise words. Version numbers are dropped
/// separately (any all-digit / `v<digits>` token).
const NOISE_TOKENS: &[&str] = &[
    "installer",
    "install",
    "setup",
    "uninstaller",
    "update",
    "updater",
    "app",
    "macos",
    "mac",
    "osx",
    "darwin",
    "universal",
    "intel",
    "apple",
    "silicon",
    "arm64",
    "arm",
    "x8664",
    "x86",
    "x64",
    "amd64",
    "i386",
    "aarch64",
    "installmac",
];

/// Which installer format an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallerKind {
    Dmg,
    Pkg,
    Mpkg,
}

impl InstallerKind {
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            InstallerKind::Dmg => "dmg",
            InstallerKind::Pkg => "pkg",
            InstallerKind::Mpkg => "mpkg",
        }
    }

    fn from_ext(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "dmg" => Some(InstallerKind::Dmg),
            "pkg" => Some(InstallerKind::Pkg),
            "mpkg" => Some(InstallerKind::Mpkg),
            _ => None,
        }
    }
}

/// A single installer file found in Downloads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallerItem {
    pub path: PathBuf,
    pub size: u64,
    pub kind: InstallerKind,
    /// Days since last modification (0 when the mtime can't be read).
    pub age_days: u64,
    /// Display name of the matching installed app, when one was found — the
    /// installer is then redundant ("already installed"). `None` means no
    /// installed app matched, so the installer is kept unselected by default.
    pub matched_app: Option<String>,
}

impl InstallerItem {
    /// `true` when the app this installer installs is already present.
    #[must_use]
    pub fn is_already_installed(&self) -> bool {
        self.matched_app.is_some()
    }
}

/// Aggregated result of an installer scan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallersScanResult {
    pub items: Vec<InstallerItem>,
    /// Total bytes across every installer found.
    pub total_size: u64,
    /// Bytes across only the already-installed (safe-to-remove) installers.
    pub reclaimable_size: u64,
}

impl InstallersScanResult {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            items: Vec::new(),
            total_size: 0,
            reclaimable_size: 0,
        }
    }
}

/// Outcome of an installer cleanup (or dry-run).
///
/// `cleaned` counts items **actually** deleted; `errors` carries one
/// `"<path>: <reason>"` per failure so a partial failure is never reported to
/// the user as a clean success.
#[derive(Debug, Clone, Default)]
pub struct InstallersCleanOutcome {
    pub bytes_freed: u64,
    pub cleaned: usize,
    pub errors: Vec<String>,
}

/// Scanner for redundant installer files.
#[derive(Debug, Clone)]
pub struct InstallerScanner {
    home_dir: PathBuf,
    applications_dir: PathBuf,
}

impl Default for InstallerScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl InstallerScanner {
    #[must_use]
    pub fn new() -> Self {
        let home_dir = crate::home_dir().unwrap_or_else(|| {
            warn!("Cannot determine home directory for InstallerScanner");
            PathBuf::from("/tmp/emerald-fallback")
        });
        Self {
            home_dir,
            applications_dir: PathBuf::from("/Applications"),
        }
    }

    /// Construct rooted at caller-supplied directories (integration tests).
    #[must_use]
    pub fn with_paths(home_dir: PathBuf, applications_dir: PathBuf) -> Self {
        Self {
            home_dir,
            applications_dir,
        }
    }

    /// Scan `~/Downloads` for installers and cross-reference against installed apps.
    pub fn scan(&self) -> Result<InstallersScanResult> {
        let downloads = self.home_dir.join("Downloads");
        let installed = self.installed_signatures();
        info!(
            "Scanning {:?} against {} installed app(s)",
            downloads,
            installed.len()
        );
        Ok(self.scan_dir(&downloads, &installed))
    }

    /// Map every installed app's signature → its display name, scanning
    /// `/Applications` and `~/Applications`. Cheap: reads only directory entries
    /// (no plist parsing, no bundle-size walk).
    fn installed_signatures(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let dirs = [
            self.applications_dir.clone(),
            self.home_dir.join("Applications"),
        ];
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("app") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let sig = signature(stem);
                if !sig.is_empty() {
                    // First writer wins; app names are effectively unique here.
                    map.entry(sig).or_insert_with(|| stem.to_string());
                }
            }
        }
        map
    }

    /// Scan a single directory's **top level** for installer files, matching each
    /// against `installed` (signature → display name). Pure — tests drive it
    /// with a `TempDir`.
    #[must_use]
    pub fn scan_dir(
        &self,
        downloads: &Path,
        installed: &HashMap<String, String>,
    ) -> InstallersScanResult {
        let now = SystemTime::now();
        let mut items: Vec<InstallerItem> = Vec::new();

        if let Ok(entries) = std::fs::read_dir(downloads) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(kind) = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .and_then(InstallerKind::from_ext)
                else {
                    continue;
                };
                // `symlink_metadata` does not follow links: a symlink named like
                // an installer is skipped, so we only ever flag real files.
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let sig = signature(stem);
                let matched_app = if sig.is_empty() {
                    None
                } else {
                    installed.get(&sig).cloned()
                };
                let last_modified = meta.modified().ok();
                let age_days = last_modified
                    .and_then(|m| now.duration_since(m).ok())
                    .map(|d| d.as_secs() / crate::SECS_PER_DAY)
                    .unwrap_or(0);
                items.push(InstallerItem {
                    path,
                    size: meta.len(),
                    kind,
                    age_days,
                    matched_app,
                });
            }
        } else {
            debug!("Cannot read installers dir: {:?}", downloads);
        }

        // Already-installed (actionable) first, then largest-first within each.
        items.sort_by(|a, b| {
            b.is_already_installed()
                .cmp(&a.is_already_installed())
                .then(b.size.cmp(&a.size))
        });

        let total_size = items.iter().map(|i| i.size).sum();
        let reclaimable_size = items
            .iter()
            .filter(|i| i.is_already_installed())
            .map(|i| i.size)
            .sum();

        info!(
            "Installer scan complete: {} item(s), {} already installed, {} reclaimable",
            items.len(),
            items.iter().filter(|i| i.is_already_installed()).count(),
            crate::utils::format_bytes(reclaimable_size)
        );
        InstallersScanResult {
            items,
            total_size,
            reclaimable_size,
        }
    }

    /// Permanently delete installed-app installers. `dry_run` reports
    /// the would-be total without touching anything. Returns an outcome with the
    /// **actual** moved count plus a per-item error for each failure.
    pub fn clean(&self, items: &[InstallerItem], dry_run: bool) -> InstallersCleanOutcome {
        let mut outcome = InstallersCleanOutcome::default();
        let cleaner = crate::cleaner::Cleaner::new();

        for item in items {
            if !item.is_already_installed() {
                warn!(
                    "Skipping installer without installed-app proof: {:?}",
                    item.path
                );
                continue;
            }
            if dry_run {
                info!(
                    "[DRY RUN] Would permanently delete {:?} ({})",
                    item.path,
                    crate::utils::format_bytes(item.size)
                );
                outcome.bytes_freed += item.size;
                outcome.cleaned += 1;
                continue;
            }
            let mode = crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::Installers)
                .default_mode;
            match cleaner.delete_file(&item.path, mode) {
                Ok(()) => {
                    outcome.bytes_freed += item.size;
                    outcome.cleaned += 1;
                    debug!("Deleted installer: {:?}", item.path);
                }
                Err(e) => {
                    warn!("Failed to delete {:?}: {}", item.path, e);
                    outcome.errors.push(format!("{}: {e}", item.path.display()));
                }
            }
        }

        info!(
            "Installer cleanup: {} moved, {} failed, freed {}",
            outcome.cleaned,
            outcome.errors.len(),
            crate::utils::format_bytes(outcome.bytes_freed)
        );
        outcome
    }
}

/// Reduce a filename / app name to a match signature: lowercase alphanumeric
/// tokens with version numbers and arch/installer noise words removed, then
/// concatenated. Empty when nothing meaningful remains.
fn signature(name: &str) -> String {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_lowercase())
        .filter(|t| !is_noise_or_version(t))
        .collect::<Vec<_>>()
        .join("")
}

/// A token that carries no app-identity: a pure version number (`4`, `121`), a
/// `v`-prefixed version (`v2`), or a known arch/installer noise word.
fn is_noise_or_version(token: &str) -> bool {
    if token.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    if let Some(rest) = token.strip_prefix('v') {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    NOISE_TOKENS.contains(&token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn signature_strips_version_and_arch_noise() {
        assert_eq!(signature("Slack-4.40.120-arm64"), "slack");
        assert_eq!(signature("Firefox 121.0.1"), "firefox");
        assert_eq!(signature("Google Chrome"), "googlechrome");
        assert_eq!(signature("VSCode-darwin-universal"), "vscode");
        // App-identity digits are kept (not a pure-numeric token).
        assert_eq!(signature("1Password 8"), "1password");
    }

    #[test]
    fn signature_empty_when_only_noise() {
        assert_eq!(signature("Installer"), "");
        assert_eq!(signature("setup-1.2.3"), "");
        assert_eq!(signature("2026-01-01"), "");
    }

    #[test]
    fn signature_does_not_match_similar_names() {
        // "Slacker" must NOT reduce to the same signature as "Slack".
        assert_ne!(signature("Slacker"), signature("Slack"));
    }

    #[test]
    fn signature_filters_update_and_updater_noise() {
        // Generic auto-updater names must not become a match signature — an
        // "Update.dmg" must never be flagged redundant against some "Update.app".
        assert_eq!(signature("Update-1.0"), "");
        assert_eq!(signature("Updater-2.5"), "");
        assert_eq!(signature("Update Tool"), "tool");
        assert_eq!(signature("Updater Shield"), "shield");
    }

    #[test]
    fn signature_matches_apps_with_version_like_names() {
        // Apps whose name carries an identity digit ("Sketch 2", "2Do") still
        // match their installers: the trailing version digit is stripped, but
        // alphanumeric identity tokens survive.
        assert_eq!(signature("Sketch-2-arm64"), signature("Sketch 2"));
        assert_eq!(signature("Sketch-2"), "sketch");
        assert_eq!(signature("2Do-3.0"), signature("2Do"));
        assert_eq!(signature("2Do"), "2do");
    }

    #[test]
    fn signature_prefers_false_negatives_over_false_positives() {
        // Distinct compound names do NOT collide — "AdobeExpress" never reduces
        // to the same signature as a bare "Adobe", so an Adobe installer can't
        // be falsely flagged redundant against an unrelated AdobeExpress app.
        assert_ne!(signature("Adobe-Installer-2024"), signature("AdobeExpress"));
        // A genuine same-name match still works.
        assert_eq!(signature("Adobe-2024"), signature("Adobe"));
    }

    /// Stage a Downloads dir with installers for an installed app (Slack) and a
    /// not-installed app (Foobar), plus a non-installer file, and confirm only
    /// the installed one is matched.
    fn staged() -> (TempDir, InstallerScanner, HashMap<String, String>) {
        let tmp = TempDir::new().unwrap();
        let downloads = tmp.path().join("Downloads");
        fs::create_dir_all(&downloads).unwrap();
        fs::write(downloads.join("Slack-4.40.120.dmg"), vec![0u8; 900]).unwrap();
        fs::write(downloads.join("Foobar-2.0.pkg"), vec![0u8; 500]).unwrap();
        fs::write(downloads.join("notes.pdf"), vec![0u8; 100]).unwrap();

        let mut installed = HashMap::new();
        installed.insert(signature("Slack"), "Slack".to_string());

        let scanner =
            InstallerScanner::with_paths(tmp.path().to_path_buf(), tmp.path().join("Applications"));
        (tmp, scanner, installed)
    }

    #[test]
    fn scan_dir_matches_only_installed_apps() {
        let (tmp, scanner, installed) = staged();
        let result = scanner.scan_dir(&tmp.path().join("Downloads"), &installed);

        assert_eq!(
            result.items.len(),
            2,
            "only the two installer files, not the pdf"
        );
        assert_eq!(result.total_size, 1400);
        assert_eq!(
            result.reclaimable_size, 900,
            "only Slack is already installed"
        );

        let slack = result
            .items
            .iter()
            .find(|i| i.kind == InstallerKind::Dmg)
            .unwrap();
        assert_eq!(slack.matched_app.as_deref(), Some("Slack"));
        assert!(slack.is_already_installed());

        let foobar = result
            .items
            .iter()
            .find(|i| i.kind == InstallerKind::Pkg)
            .unwrap();
        assert_eq!(foobar.matched_app, None);
        assert!(!foobar.is_already_installed());
    }

    #[test]
    fn scan_dir_orders_already_installed_first() {
        let (tmp, scanner, installed) = staged();
        let result = scanner.scan_dir(&tmp.path().join("Downloads"), &installed);
        // Slack (installed) sorts ahead of Foobar (not installed) despite both
        // being installers.
        assert!(result.items[0].is_already_installed());
        assert!(!result.items[1].is_already_installed());
    }

    #[test]
    fn scan_dir_missing_downloads_is_empty() {
        let scanner = InstallerScanner::with_paths(
            PathBuf::from("/tmp/emerald-none"),
            PathBuf::from("/tmp/emerald-none/Applications"),
        );
        let result = scanner.scan_dir(
            &PathBuf::from("/tmp/emerald-no-downloads-xyz"),
            &HashMap::new(),
        );
        assert!(result.items.is_empty());
    }

    #[test]
    fn scan_dir_never_preselects_empty_signature_installers() {
        // Generic-named installers (empty signature) are listed but NEVER
        // flagged as already-installed — guards the `sig.is_empty()` short
        // circuit against regression.
        let tmp = TempDir::new().unwrap();
        let downloads = tmp.path().join("Downloads");
        fs::create_dir_all(&downloads).unwrap();
        fs::write(downloads.join("Installer.dmg"), vec![0u8; 100]).unwrap();
        fs::write(downloads.join("setup-1.2.3.pkg"), vec![0u8; 200]).unwrap();

        let scanner =
            InstallerScanner::with_paths(tmp.path().to_path_buf(), tmp.path().join("Applications"));
        let result = scanner.scan_dir(&downloads, &HashMap::new());

        assert_eq!(result.items.len(), 2);
        assert!(result.items.iter().all(|i| !i.is_already_installed()));
        assert_eq!(result.reclaimable_size, 0);
    }

    #[test]
    fn clean_dry_run_reports_total_without_deleting() {
        let (tmp, scanner, installed) = staged();
        let result = scanner.scan_dir(&tmp.path().join("Downloads"), &installed);

        let outcome = scanner.clean(&result.items, true);
        assert_eq!(outcome.bytes_freed, 900);
        assert_eq!(outcome.cleaned, 1);
        assert!(outcome.errors.is_empty());
        for item in &result.items {
            assert!(
                item.path.exists(),
                "dry-run must not delete {:?}",
                item.path
            );
        }
    }

    #[test]
    fn clean_collects_errors_for_failed_deletions() {
        // A protected system path fails the `is_protected` guard before any
        // filesystem touch — deterministic failure that mutates nothing.
        let scanner = InstallerScanner::with_paths(
            PathBuf::from("/tmp/emerald-none"),
            PathBuf::from("/Applications"),
        );
        let protected = InstallerItem {
            path: PathBuf::from("/System/Library/Bogus-1.0.dmg"),
            size: 42,
            kind: InstallerKind::Dmg,
            age_days: 0,
            matched_app: Some("Bogus".to_string()),
        };

        let outcome = scanner.clean(std::slice::from_ref(&protected), false);
        assert_eq!(outcome.cleaned, 0);
        assert_eq!(outcome.bytes_freed, 0);
        assert_eq!(outcome.errors.len(), 1);
        assert!(outcome.errors[0].contains("Bogus-1.0.dmg"));
    }
}
