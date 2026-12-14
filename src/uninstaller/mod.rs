//! App uninstaller - removes apps and all their leftovers
//!
//! Finds and removes:
//! - Main app bundle (/Applications/App.app)
//! - Preferences (~/Library/Preferences/com.app.plist)
//! - Application Support (~/Library/Application Support/App/)
//! - Caches (~/Library/Caches/com.app/)
//! - Saved State (~/Library/Saved Application State/)
//! - Containers (~/Library/Containers/com.app/)
//! - Group Containers (~/Library/Group Containers/)
//! - Launch Agents/Daemons
//! - Logs, Receipts, etc.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use tracing::warn;
use tracing::{debug, info};

use crate::cleaner::Cleaner;

mod filters;
mod inventory;
pub(crate) use inventory::{InventoryReport, InventoryRoot, InventoryRootState, InventoryStatus};
mod owner_evidence;
pub(crate) use owner_evidence::{HistoricalOwner, OwnerHistory, OwnerHistoryState, OwnerPresence};
mod reset;
mod selected_related;
pub(crate) use selected_related::{scan_historical_related, scan_selected_related, RelatedAccess};

pub use filters::{AppFilter, AppMetadata, ClassifiedApp, SignatureClass};
pub use reset::{
    AppResetCapability, AppResetPreview, AppResetResult, ResetCategory, ResetCategorySummary,
    ResetItem,
};

const APP_LIFECYCLE_PREVIEW_TTL: Duration = Duration::from_secs(15 * 60);
const SECURITY_PATH: &str = "/usr/bin/security";
const SYSTEM_EXTENSIONS_CTL_PATH: &str = "/usr/bin/systemextensionsctl";
const PGREP_PATH: &str = "/usr/bin/pgrep";

fn is_shared_user_lifecycle_path(relative: &Path) -> bool {
    [
        "Library/Group Containers",
        "Library/Caches/com.apple.QuickLookDaemon",
        "Library/Caches/com.apple.quicklook.ThumbnailsAgent",
        "Library/Caches/com.apple.QuickLook.thumbnailcache",
    ]
    .iter()
    .any(|shared| relative.starts_with(shared))
}

#[cfg(test)]
fn uninstall_deletion_mode() -> crate::cleaner::DeletionMode {
    crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::UninstallLeftovers).default_mode
}

/// Paths that require shared-container coordination or privileged platform
/// tooling are advisory-only during app uninstall. They must never enter the
/// generic permanent-delete authority.
#[cfg(test)]
fn is_uninstall_path_eligible(path: &Path, home_dir: &Path) -> bool {
    canonical_user_lifecycle_path(path, home_dir).is_some()
}

/// Resolve an app-owned user-domain target without following any symlink in
/// the path below `home_dir`. Shared containers and protected locations are
/// never eligible for app lifecycle deletion.
pub(crate) fn canonical_user_lifecycle_path(path: &Path, home_dir: &Path) -> Option<PathBuf> {
    let canonical_home = std::fs::canonicalize(home_dir).ok()?;
    let (walk_root, relative) = if let Ok(relative) = path.strip_prefix(home_dir) {
        (home_dir, relative)
    } else {
        (
            canonical_home.as_path(),
            path.strip_prefix(&canonical_home).ok()?,
        )
    };
    if is_shared_user_lifecycle_path(relative) {
        return None;
    }

    let mut component_path = walk_root.to_path_buf();
    for component in relative.components() {
        component_path.push(component);
        let metadata = std::fs::symlink_metadata(&component_path).ok()?;
        if metadata.file_type().is_symlink() {
            return None;
        }
    }

    let canonical = std::fs::canonicalize(path).ok()?;
    if !canonical.starts_with(&canonical_home)
        || canonical
            .strip_prefix(&canonical_home)
            .is_ok_and(is_shared_user_lifecycle_path)
    {
        return None;
    }
    let cleaner = Cleaner::new();
    let configured_home_is_protected = cleaner.is_protected_path(&canonical_home);
    if cleaner.is_protected_path(path)
        || (!configured_home_is_protected && cleaner.is_protected_path(&canonical))
    {
        return None;
    }
    Some(canonical)
}

/// Installed application info
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledApp {
    pub name: String,
    pub bundle_id: String,
    pub path: PathBuf,
    pub version: Option<String>,
    pub size: u64,
    /// Whether this app was installed from the Mac App Store
    pub is_app_store: bool,
}

/// App leftovers found on system
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum LeftoverOwnership {
    Attributable,
    Shared,
    UserDocument,
    Ambiguous,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LeftoverItem {
    /// Internal mutation target. Public boundaries expose only `safe_label`.
    pub path: PathBuf,
    pub safe_label: String,
    pub ownership: LeftoverOwnership,
    pub size: u64,
    pub selected_by_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppLeftovers {
    pub app_name: String,
    pub bundle_id: String,
    pub items: Vec<LeftoverItem>,
    /// Compatibility view containing only attributable, default-selected paths.
    pub files: Vec<PathBuf>,
    pub total_size: u64,
}

/// Preview of a thorough uninstall — app bundle + all leftovers
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UninstallPreview {
    pub app_name: String,
    pub bundle_id: String,
    /// All paths that will be removed (app bundle first, then leftovers)
    pub paths: Vec<PathBuf>,
    /// Total size in bytes that will be freed
    pub total_size: u64,
    /// Warnings (e.g. "App is currently running", "Requires admin for system daemons")
    pub warnings: Vec<String>,
    pub running_state: AppRunningState,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AppRunningState {
    Running,
    NotRunning,
    Unknown,
}

/// Opaque, one-shot uninstall approval captured from an exact preview.
#[derive(Debug)]
pub struct UninstallCapability {
    captured_at: Instant,
    preview: UninstallPreview,
    mutation_preview: crate::cleaner::MutationPreview,
    app_path: PathBuf,
}

impl UninstallCapability {
    pub fn preview(&self) -> &UninstallPreview {
        &self.preview
    }
}

/// Result of a single thorough uninstall execution
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UninstallExecResult {
    pub app_name: String,
    pub bundle_id: String,
    pub bytes_freed: u64,
    pub succeeded: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub app_bundle_removed: bool,
    pub target_results: Vec<UninstallTargetResult>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum UninstallTargetKind {
    AppBundle,
    Leftover,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum UninstallTargetTerminal {
    Removed,
    Failed,
    NotAttempted,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum UninstallFailureReason {
    RunningApp,
    RunningStateUnavailable,
    IdentityChanged,
    MutationFailed,
    RecoveryRequired,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UninstallTargetResult {
    pub kind: UninstallTargetKind,
    pub terminal: UninstallTargetTerminal,
    pub reason: Option<UninstallFailureReason>,
}

/// Result of a batch uninstall
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchUninstallResult {
    pub results: Vec<UninstallExecResult>,
    pub total_bytes_freed: u64,
    pub total_succeeded: usize,
    pub total_failed: usize,
}

/// App uninstaller
#[derive(Clone)]
pub struct Uninstaller {
    applications_dir: PathBuf,
    home_dir: PathBuf,
    runner: std::sync::Arc<dyn crate::utils::CommandRunner>,
}

impl std::fmt::Debug for Uninstaller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Uninstaller")
            .field("applications_dir", &self.applications_dir)
            .field("home_dir", &self.home_dir)
            // `runner` is a trait object — show only its presence, not contents.
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Uninstaller {
    pub fn new() -> Self {
        let home_dir = crate::home_dir().unwrap_or_else(|| {
            tracing::warn!("Cannot determine home directory for Uninstaller");
            PathBuf::from("/tmp/emerald-fallback")
        });
        Self {
            applications_dir: PathBuf::from("/Applications"),
            home_dir,
            runner: std::sync::Arc::new(crate::utils::SystemCommandRunner::new()),
        }
    }

    /// Construct an [`Uninstaller`] rooted at caller-supplied directories.
    ///
    /// Intended for integration tests that need to point the scanner at a
    /// synthetic `/Applications` and home layout under a `tempfile::TempDir`.
    /// Production callers should use [`Self::new`] which pins
    /// `applications_dir = /Applications` and resolves `home_dir` via
    /// [`crate::home_dir`].
    #[must_use]
    pub fn with_paths(applications_dir: PathBuf, home_dir: PathBuf) -> Self {
        Self {
            applications_dir,
            home_dir,
            runner: std::sync::Arc::new(crate::utils::SystemCommandRunner::new()),
        }
    }

    /// Construct an [`Uninstaller`] with a caller-supplied [`CommandRunner`].
    ///
    /// Unit tests stage a `MockRunner` here to drive `security` /
    /// `systemextensionsctl` / `pgrep` without shelling out. Production code
    /// uses [`Self::new`] which injects the default [`crate::utils::SystemCommandRunner`].
    #[must_use]
    pub fn with_runner(runner: std::sync::Arc<dyn crate::utils::CommandRunner>) -> Self {
        let home_dir = crate::home_dir().unwrap_or_else(|| PathBuf::from("/tmp/emerald-fallback"));
        Self {
            applications_dir: PathBuf::from("/Applications"),
            home_dir,
            runner,
        }
    }

    /// List all installed applications
    pub fn list_installed_apps(&self) -> Result<Vec<InstalledApp>> {
        info!("Scanning for installed applications");
        let mut apps = Vec::new();

        // Scan /Applications
        apps.extend(self.scan_directory(&self.applications_dir)?);

        // Scan ~/Applications
        let user_apps = self.home_dir.join("Applications");
        if user_apps.exists() {
            apps.extend(self.scan_directory(&user_apps)?);
        }

        info!("Found {} applications", apps.len());
        Ok(apps)
    }

    /// Scan directory for .app bundles
    fn scan_directory(&self, dir: &Path) -> Result<Vec<InstalledApp>> {
        let mut apps = Vec::new();

        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();

            if path.extension().and_then(|s| s.to_str()) == Some("app") {
                if let Ok(app) = self.parse_app_bundle(&path) {
                    apps.push(app);
                }
            }
        }

        Ok(apps)
    }

    /// Parse app bundle and extract info
    fn parse_app_bundle(&self, path: &Path) -> Result<InstalledApp> {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string();

        // Try to read Info.plist
        let info_plist = path.join("Contents/Info.plist");
        let (bundle_id, version) = if info_plist.exists() {
            self.parse_info_plist(&info_plist)
        } else {
            (format!("com.unknown.{}", name.to_lowercase()), None)
        };

        // Detect if installed from Mac App Store. Require a regular file (not a
        // symlink or directory) via `symlink_metadata`, so a forged `_MASReceipt`
        // symlink can't fake Store provenance. The filter layer further refuses
        // to trust a genuinely-unsigned app even with a receipt present.
        let is_app_store = fs::symlink_metadata(path.join("Contents/_MASReceipt/receipt"))
            .map(|m| m.is_file())
            .unwrap_or(false);

        // Calculate size
        let size = self.calculate_directory_size(path);

        Ok(InstalledApp {
            name,
            bundle_id,
            path: path.to_path_buf(),
            version,
            size,
            is_app_store,
        })
    }

    /// Parse Info.plist for bundle ID and version
    fn parse_info_plist(&self, path: &Path) -> (String, Option<String>) {
        let bundle_id = crate::utils::read_plist_key(path, "CFBundleIdentifier")
            .unwrap_or_else(|| "com.unknown.app".to_string());
        let version = crate::utils::read_plist_key(path, "CFBundleShortVersionString");
        (bundle_id, version)
    }

    /// Find all leftovers for an app
    pub fn find_leftovers(&self, app: &InstalledApp) -> Result<AppLeftovers> {
        info!("Finding leftovers for: {}", app.name);
        let mut files = Vec::new();

        // Application Support
        let app_support = self
            .home_dir
            .join("Library/Application Support")
            .join(&app.name);
        if app_support.exists() {
            files.push(app_support.clone());
        }

        // Preferences
        let prefs = self.home_dir.join("Library/Preferences");
        files.extend(self.find_matching_files(&prefs, &app.bundle_id, "plist"));

        // Caches
        let caches = self.home_dir.join("Library/Caches").join(&app.bundle_id);
        if caches.exists() {
            files.push(caches);
        }

        // Saved Application State
        let saved_state = self
            .home_dir
            .join("Library/Saved Application State")
            .join(format!("{}.savedState", app.bundle_id));
        if saved_state.exists() {
            files.push(saved_state);
        }

        // Containers
        let containers = self
            .home_dir
            .join("Library/Containers")
            .join(&app.bundle_id);
        if containers.exists() {
            files.push(containers);
        }

        // Group Containers
        let group_containers = self.home_dir.join("Library/Group Containers");
        if group_containers.exists() {
            for entry in fs::read_dir(&group_containers)?.flatten() {
                let name = entry.file_name();
                if Self::token_matches(&name.to_string_lossy(), &app.bundle_id) {
                    files.push(entry.path());
                }
            }
        }

        // Logs
        let logs = self.home_dir.join("Library/Logs").join(&app.name);
        if logs.exists() {
            files.push(logs.clone());
        }

        // HTTP Storages
        let http = self
            .home_dir
            .join("Library/HTTPStorages")
            .join(&app.bundle_id);
        if http.exists() {
            files.push(http);
        }

        // WebKit
        let webkit = self.home_dir.join("Library/WebKit").join(&app.bundle_id);
        if webkit.exists() {
            files.push(webkit);
        }

        // Cookies
        let cookies = self
            .home_dir
            .join("Library/Cookies")
            .join(format!("{}.binarycookies", app.bundle_id));
        if cookies.exists() {
            files.push(cookies);
        }

        // Application Scripts (sandboxed / App Store apps)
        let app_scripts = self
            .home_dir
            .join("Library/Application Scripts")
            .join(&app.bundle_id);
        if app_scripts.exists() {
            files.push(app_scripts);
        }

        // Recent files lists
        let recent_docs = self.home_dir.join("Library/Recent Documents");
        if recent_docs.exists() {
            files.extend(self.find_matching_files(&recent_docs, &app.bundle_id, "sfl2"));
            files.extend(self.find_matching_files(&recent_docs, &app.name, "sfl2"));
        }

        // iCloud Drive local cache (app-specific synced data)
        let cloud_storage = self.home_dir.join("Library/CloudStorage");
        if cloud_storage.exists() {
            if let Ok(entries) = fs::read_dir(&cloud_storage) {
                for provider_dir in entries.flatten() {
                    let provider_path = provider_dir.path();
                    if !provider_path.is_dir() {
                        continue;
                    }
                    // Search one level deep inside each cloud provider folder
                    if let Ok(sub_entries) = fs::read_dir(&provider_path) {
                        for sub in sub_entries.flatten() {
                            let name = sub.file_name();
                            let name_str = name.to_string_lossy();
                            if Self::name_belongs_to_app(&name_str, &app.bundle_id, &app.name) {
                                files.push(sub.path());
                            }
                        }
                    }
                }
            }
        }

        // QuickLook daemon caches are shared across apps and never app-owned.

        // Font caches (app-installed font collections)
        let font_collections = self.home_dir.join("Library/FontCollections");
        if font_collections.exists() {
            files.extend(self.find_matching_files(&font_collections, &app.bundle_id, "collection"));
            files.extend(self.find_matching_files(&font_collections, &app.name, "collection"));
        }

        // Services (app-provided services)
        let services = self.home_dir.join("Library/Services");
        if services.exists() {
            for entry in fs::read_dir(&services).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if Self::name_belongs_to_app(&name_str, &app.bundle_id, &app.name) {
                    files.push(entry.path());
                }
            }
        }

        // Input Methods (app-installed input methods)
        let input_methods = self.home_dir.join("Library/Input Methods");
        if input_methods.exists() {
            for entry in fs::read_dir(&input_methods).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if Self::name_belongs_to_app(&name_str, &app.bundle_id, &app.name) {
                    files.push(entry.path());
                }
            }
        }

        // Launch Agents
        let launch_agents = self.home_dir.join("Library/LaunchAgents");
        files.extend(self.find_matching_files(&launch_agents, &app.bundle_id, "plist"));

        // System Launch Agents/Daemons (need sudo)
        let sys_agents = PathBuf::from("/Library/LaunchAgents");
        if sys_agents.exists() {
            files.extend(self.find_matching_files(&sys_agents, &app.bundle_id, "plist"));
        }

        let sys_daemons = PathBuf::from("/Library/LaunchDaemons");
        if sys_daemons.exists() {
            files.extend(self.find_matching_files(&sys_daemons, &app.bundle_id, "plist"));
        }

        // Privileged Helper Tools (admin-level helper binaries, e.g. com.app.helper)
        let helper_tools = PathBuf::from("/Library/PrivilegedHelperTools");
        if helper_tools.exists() {
            if let Ok(entries) = fs::read_dir(&helper_tools) {
                for entry in entries.flatten() {
                    let name = entry.file_name();
                    if Self::token_matches(&name.to_string_lossy(), &app.bundle_id) {
                        files.push(entry.path());
                    }
                }
            }
        }

        // Installer receipts (/var/db/receipts/)
        let receipts_dir = PathBuf::from("/var/db/receipts");
        if receipts_dir.exists() {
            files.extend(self.find_matching_files(&receipts_dir, &app.bundle_id, "bom"));
            files.extend(self.find_matching_files(&receipts_dir, &app.bundle_id, "plist"));
        }

        // Spotlight index cache (per-app MDStore + CoreSpotlight registrations)
        files.extend(self.find_spotlight_cache_paths(&app.bundle_id, &app.name));

        files.sort();
        files.dedup();
        let items: Vec<LeftoverItem> = files
            .into_iter()
            .map(|path| {
                let name_only_match = path == app_support || path == logs;
                let ownership = if name_only_match {
                    LeftoverOwnership::Ambiguous
                } else {
                    classify_leftover_ownership(&path, &self.home_dir)
                };
                let selected_by_default = ownership == LeftoverOwnership::Attributable;
                LeftoverItem {
                    safe_label: leftover_safe_label(&path, &self.home_dir),
                    size: self.calculate_directory_size(&path),
                    path,
                    ownership,
                    selected_by_default,
                }
            })
            .collect();
        let files: Vec<PathBuf> = items
            .iter()
            .filter(|item| item.selected_by_default)
            .map(|item| item.path.clone())
            .collect();
        let total_size: u64 = items
            .iter()
            .filter(|item| item.selected_by_default)
            .map(|item| item.size)
            .sum();

        debug!(
            "Found {} leftover files, total size: {} bytes",
            files.len(),
            total_size
        );

        Ok(AppLeftovers {
            app_name: app.name.clone(),
            bundle_id: app.bundle_id.clone(),
            items,
            files,
            total_size,
        })
    }

    /// Find Spotlight index cache paths for an app (MDStore + CoreSpotlight).
    ///
    /// Scans:
    /// - `~/Library/Caches/Metadata/` — per-app MDStore caches
    /// - `~/Library/Metadata/CoreSpotlight/` — CoreSpotlight-registered items
    /// - `~/Library/Application Support/CoreSpotlight/` — index shards
    ///
    /// Returns entries whose file/dir name contains the bundle ID or app name.
    fn find_spotlight_cache_paths(&self, bundle_id: &str, app_name: &str) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let roots = [
            self.home_dir.join("Library/Caches/Metadata"),
            self.home_dir.join("Library/Metadata/CoreSpotlight"),
            self.home_dir
                .join("Library/Application Support/CoreSpotlight"),
        ];

        for root in &roots {
            if !root.exists() {
                continue;
            }
            let Ok(entries) = fs::read_dir(root) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if Self::name_belongs_to_app(&name_str, bundle_id, app_name) {
                    out.push(entry.path());
                }
            }
        }
        out
    }

    /// Find Keychain items registered to an app (by service = bundle ID or label).
    ///
    /// Runs `security find-generic-password -s <bundle_id>` and
    /// `security find-internet-password -s <bundle_id>`. Returns a short
    /// descriptor (`"<kind>: <label or account>"`) per matching item.
    ///
    /// Non-path: these items must be removed with `security delete-*-password`,
    /// not `trash::delete`. Reported in `UninstallPreview.warnings`.
    pub fn find_keychain_items(&self, bundle_id: &str) -> Vec<String> {
        let mut items = Vec::new();

        for (kind, flag) in [
            ("generic", "find-generic-password"),
            ("internet", "find-internet-password"),
        ] {
            let Ok(out) = self.runner.run(SECURITY_PATH, &[flag, "-s", bundle_id]) else {
                items.push(format!("{kind}: <verification failed>"));
                continue;
            };
            if !out.success {
                if out.status_code != Some(44) {
                    items.push(format!("{kind}: <verification failed>"));
                }
                continue;
            }
            let stdout = out.stdout_str();
            let label = parse_keychain_label(&stdout);
            let account = parse_keychain_account(&stdout);
            let descriptor = match (label, account) {
                (Some(l), Some(a)) => format!("{kind}: {l} ({a})"),
                (Some(l), None) => format!("{kind}: {l}"),
                (None, Some(a)) => format!("{kind}: {a}"),
                (None, None) => format!("{kind}: <verification failed>"),
            };
            items.push(descriptor);
        }
        items
    }

    /// Find System Extensions registered under an app's bundle ID.
    ///
    /// Parses `systemextensionsctl list` output. Returns descriptor strings.
    /// Non-path: removal requires `systemextensionsctl uninstall <team> <id>`
    /// with sudo + user approval. Reported in warnings only.
    pub fn find_system_extensions(&self, bundle_id: &str) -> Vec<String> {
        let Ok(output) = self.runner.run(SYSTEM_EXTENSIONS_CTL_PATH, &["list"]) else {
            return vec!["<verification failed>".into()];
        };
        if !output.success {
            return vec!["<verification failed>".into()];
        }
        let stdout = output.stdout_str();
        let parsed = parse_system_extensions(&stdout, bundle_id);
        if parsed.is_empty() && !stdout.contains("0 extension(s)") {
            vec!["<verification failed>".into()]
        } else {
            parsed
        }
    }

    /// Boundary-aware token match: `token` must appear in `name` flanked by the
    /// string ends or a separator (`.`, ` `, `-`, `_`). This catches real
    /// leftovers in any position — prefix (`Code.plist`), suffix
    /// (`group.com.x.app`), or exact — while rejecting unrelated names like
    /// `QRCode` (for "Code") or `com.x.app2` (for "com.x.app"). Plain
    /// `.contains()` over-matched and could trash a *different* app's files.
    fn token_matches(name: &str, token: &str) -> bool {
        if token.is_empty() {
            return false;
        }
        if name == token {
            return true;
        }
        const SEPS: [char; 4] = ['.', ' ', '-', '_'];
        name.match_indices(token).any(|(i, _)| {
            let before_ok = i == 0
                || name[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|c| SEPS.contains(&c));
            let after = i + token.len();
            let after_ok = after == name.len()
                || name[after..]
                    .chars()
                    .next()
                    .is_some_and(|c| SEPS.contains(&c));
            before_ok && after_ok
        })
    }

    /// Whether a leftover file/dir `name` belongs to an app identified by its
    /// bundle id and display name (boundary-aware, not substring).
    fn name_belongs_to_app(name: &str, bundle_id: &str, app_name: &str) -> bool {
        Self::token_matches(name, bundle_id) || Self::token_matches(name, app_name)
    }

    /// Find files matching bundle ID
    fn find_matching_files(&self, dir: &Path, bundle_id: &str, extension: &str) -> Vec<PathBuf> {
        let mut files = Vec::new();

        if !dir.exists() {
            return files;
        }

        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|s| s.to_str()) == Some(extension) {
                    if let Some(name) = path.file_name() {
                        if Self::token_matches(&name.to_string_lossy(), bundle_id) {
                            files.push(path);
                        }
                    }
                }
            }
        }

        files
    }

    /// Uninstall an app completely
    pub fn uninstall(&self, app: &InstalledApp, remove_leftovers: bool) -> Result<u64> {
        info!("Uninstalling: {}", app.name);
        let capability = self.capture_uninstall_preview(app)?;
        let result = self.execute_uninstall_capability(capability, remove_leftovers)?;
        if !result.failed.is_empty() {
            bail!("uninstall stopped after an identity-bound mutation failure")
        }
        info!("Uninstall complete, freed {} bytes", result.bytes_freed);
        Ok(result.bytes_freed)
    }

    /// Preview a thorough uninstall (dry-run) — returns all paths + sizes without deleting
    pub fn preview_uninstall(&self, app: &InstalledApp) -> Result<UninstallPreview> {
        info!("Previewing thorough uninstall for: {}", app.name);

        let mut paths = Vec::new();
        let mut warnings = Vec::new();

        // App bundle itself. Resolve it without accepting redirects below the
        // configured Applications root.
        paths.push(self.canonical_app_lifecycle_path(&app.path)?);

        // All leftover paths
        let leftovers = self.find_leftovers(app)?;
        paths.extend(
            leftovers
                .files
                .into_iter()
                .filter_map(|path| canonical_user_lifecycle_path(&path, &self.home_dir)),
        );
        paths.sort();
        paths.dedup();
        let app_path = self.canonical_app_lifecycle_path(&app.path)?;
        if let Some(index) = paths.iter().position(|path| path == &app_path) {
            paths.swap(0, index);
        }

        // Check if app is currently running
        let running_state = self.app_running_state(&app.bundle_id);
        if running_state != AppRunningState::NotRunning {
            warnings.push(format!(
                "\"{}\" is currently running. It must be quit before uninstalling.",
                app.name
            ));
        }

        // Check for system-level files that need admin
        for path in &paths {
            let path_str = path.display().to_string();
            if path_str.starts_with("/Library/") || path_str.starts_with("/var/") {
                warnings.push(format!("System path requires admin privileges: {path_str}"));
                break; // One warning is enough
            }
        }

        // Keychain items — non-path; report count + labels
        let keychain = self.find_keychain_items(&app.bundle_id);
        if !keychain.is_empty() {
            let sample: Vec<_> = keychain.iter().take(3).cloned().collect();
            let more = keychain.len().saturating_sub(sample.len());
            let suffix = if more > 0 {
                format!(" (+{more} more)")
            } else {
                String::new()
            };
            warnings.push(format!(
                "Keychain: {} item(s) registered to this bundle — {}{}. Remove manually via `security delete-*-password -s {}`.",
                keychain.len(),
                sample.join(", "),
                suffix,
                app.bundle_id
            ));
        }

        // System Extensions — non-path; admin removal required
        let extensions = self.find_system_extensions(&app.bundle_id);
        if !extensions.is_empty() {
            warnings.push(format!(
                "System Extensions: {} registered — {}. Remove via `sudo systemextensionsctl uninstall <team> {}` (requires user approval).",
                extensions.len(),
                extensions.join("; "),
                app.bundle_id
            ));
        }

        let total_size: u64 = paths.iter().map(|p| self.calculate_directory_size(p)).sum();

        Ok(UninstallPreview {
            app_name: app.name.clone(),
            bundle_id: app.bundle_id.clone(),
            paths,
            total_size,
            warnings,
            running_state,
        })
    }

    fn canonical_app_lifecycle_path(&self, path: &Path) -> Result<PathBuf> {
        let root = std::fs::canonicalize(&self.applications_dir)?;
        let (walk_root, relative) = if let Ok(relative) = path.strip_prefix(&self.applications_dir)
        {
            (self.applications_dir.as_path(), relative)
        } else {
            (
                root.as_path(),
                path.strip_prefix(&root).map_err(|_| {
                    anyhow::anyhow!("app path is outside configured Applications root")
                })?,
            )
        };
        let mut component_path = walk_root.to_path_buf();
        for component in relative.components() {
            component_path.push(component);
            let metadata = std::fs::symlink_metadata(&component_path)?;
            if metadata.file_type().is_symlink() {
                bail!("app path contains a symlink redirect")
            }
        }
        let canonical = std::fs::canonicalize(path)?;
        let cleaner = Cleaner::new();
        if !canonical.starts_with(&root)
            || (!cleaner.is_protected_path(&root) && cleaner.is_protected_path(&canonical))
        {
            bail!("app path is outside the permitted lifecycle scope")
        }
        Ok(canonical)
    }

    /// Capture exact identities for the app bundle and every eligible
    /// leftover shown in the returned preview.
    pub fn capture_uninstall_preview(&self, app: &InstalledApp) -> Result<UninstallCapability> {
        let preview = self.preview_uninstall(app)?;
        let candidates: Vec<crate::cleaner::MutationCandidate> = preview
            .paths
            .iter()
            .map(|path| {
                crate::cleaner::MutationCandidate::new(
                    path.clone(),
                    self.calculate_directory_size(path),
                )
            })
            .collect();
        let roots = [self.applications_dir.clone(), self.home_dir.clone()]
            .into_iter()
            .filter(|root| root.is_dir());
        let scope = crate::cleaner::MutationScope::confined_to_any(roots)?;
        let mutation_preview = crate::cleaner::MutationAuthority::new().capture_preview(
            &candidates,
            &[crate::cleaner::MutationOperation::PermanentDelete],
            scope,
        )?;
        let app_path = self.canonical_app_lifecycle_path(&app.path)?;
        Ok(UninstallCapability {
            captured_at: Instant::now(),
            preview,
            mutation_preview,
            app_path,
        })
    }

    /// Consume one exact uninstall preview capability. No filesystem
    /// enumeration occurs after confirmation.
    pub fn execute_uninstall_capability(
        &self,
        capability: UninstallCapability,
        remove_leftovers: bool,
    ) -> Result<UninstallExecResult> {
        if capability.captured_at.elapsed() > APP_LIFECYCLE_PREVIEW_TTL {
            bail!("uninstall preview expired; scan again")
        }
        let selected = if remove_leftovers {
            capability.preview.paths.clone()
        } else {
            vec![capability.app_path.clone()]
        };
        let running_reason = match self.app_running_state(&capability.preview.bundle_id) {
            AppRunningState::NotRunning => None,
            AppRunningState::Running => Some(UninstallFailureReason::RunningApp),
            AppRunningState::Unknown => Some(UninstallFailureReason::RunningStateUnavailable),
        };
        if let Some(reason) = running_reason {
            let target_results = selected
                .iter()
                .enumerate()
                .map(|(index, _)| UninstallTargetResult {
                    kind: if index == 0 {
                        UninstallTargetKind::AppBundle
                    } else {
                        UninstallTargetKind::Leftover
                    },
                    terminal: if index == 0 {
                        UninstallTargetTerminal::Failed
                    } else {
                        UninstallTargetTerminal::NotAttempted
                    },
                    reason: (index == 0).then_some(reason),
                })
                .collect();
            return Ok(UninstallExecResult {
                app_name: capability.preview.app_name,
                bundle_id: capability.preview.bundle_id,
                bytes_freed: 0,
                succeeded: Vec::new(),
                failed: vec![(capability.app_path, format!("{reason:?}"))],
                app_bundle_removed: false,
                target_results,
            });
        }
        for path in &selected {
            let approved = if path == &capability.app_path {
                self.canonical_app_lifecycle_path(path)? == *path
            } else {
                canonical_user_lifecycle_path(path, &self.home_dir).as_ref() == Some(path)
            };
            if !approved {
                bail!("uninstall target left the permitted lifecycle scope; scan again")
            }
        }
        let authority = crate::cleaner::MutationAuthority::new();
        let plan = authority.approve_preview(
            &capability.mutation_preview,
            &selected,
            crate::cleaner::MutationOperation::PermanentDelete,
        )?;
        let outcome = authority.execute_with_outcome(plan, |_, _, _| {}, || false);
        let succeeded_count = outcome.result.files_deleted as usize;
        let succeeded = selected.iter().take(succeeded_count).cloned().collect();
        let failure_reason = if outcome.retained_recovery_path.is_some() {
            Some(UninstallFailureReason::RecoveryRequired)
        } else {
            match &outcome.terminal {
                crate::cleaner::MutationExecutionTerminal::Completed => None,
                crate::cleaner::MutationExecutionTerminal::OrdinaryFailure
                | crate::cleaner::MutationExecutionTerminal::Cancelled { .. } => {
                    Some(UninstallFailureReason::MutationFailed)
                }
                crate::cleaner::MutationExecutionTerminal::Critical(error) => Some(match error {
                    crate::cleaner::CleanError::RecoveryRequired => {
                        UninstallFailureReason::RecoveryRequired
                    }
                    crate::cleaner::CleanError::IdentityMismatch { .. }
                    | crate::cleaner::CleanError::ScopeIdentityMismatch { .. }
                    | crate::cleaner::CleanError::ScopeViolation { .. }
                    | crate::cleaner::CleanError::SymlinkAttack { .. }
                    | crate::cleaner::CleanError::NotApproved { .. } => {
                        UninstallFailureReason::IdentityChanged
                    }
                    _ => UninstallFailureReason::MutationFailed,
                }),
            }
        };
        let failed = failure_reason
            .and_then(|reason| {
                selected
                    .get(succeeded_count)
                    .cloned()
                    .map(|path| vec![(path, format!("{reason:?}"))])
            })
            .unwrap_or_default();
        let target_results = selected
            .iter()
            .enumerate()
            .map(|(index, _)| UninstallTargetResult {
                kind: if index == 0 {
                    UninstallTargetKind::AppBundle
                } else {
                    UninstallTargetKind::Leftover
                },
                terminal: if index < succeeded_count {
                    UninstallTargetTerminal::Removed
                } else if index == succeeded_count && failure_reason.is_some() {
                    UninstallTargetTerminal::Failed
                } else {
                    UninstallTargetTerminal::NotAttempted
                },
                reason: (index == succeeded_count)
                    .then_some(failure_reason)
                    .flatten(),
            })
            .collect();
        Ok(UninstallExecResult {
            app_name: capability.preview.app_name,
            bundle_id: capability.preview.bundle_id,
            bytes_freed: outcome.result.logical_bytes_removed,
            succeeded,
            failed,
            app_bundle_removed: succeeded_count > 0,
            target_results,
        })
    }

    /// Execute a thorough uninstall from a preview
    #[cfg(test)]
    pub fn execute_uninstall(&self, preview: &UninstallPreview) -> UninstallExecResult {
        info!("Executing thorough uninstall for: {}", preview.app_name);

        let mut bytes_freed: u64 = 0;
        let mut succeeded = Vec::new();
        let mut failed = Vec::new();
        let cleaner = Cleaner::new();

        for path in &preview.paths {
            if !path.exists() {
                continue;
            }
            // Protection-path guard: a leftover path must never resolve into a
            // protected system/credential location (defense-in-depth on top of
            // the boundary-aware name matching). Legit app helpers under
            // Shared containers and privileged components require specialized
            // coordination and are never permanently deleted here.
            if cleaner.is_protected_path(path) || !is_uninstall_path_eligible(path, &self.home_dir)
            {
                warn!(
                    "Refusing to remove protected path during uninstall: {:?}",
                    path
                );
                failed.push((path.clone(), "protected path, refused".to_string()));
                continue;
            }
            let size = self.calculate_directory_size(path);
            match cleaner.delete_file(path, uninstall_deletion_mode()) {
                Ok(()) => {
                    debug!("Permanently deleted: {:?}", path);
                    bytes_freed += size;
                    succeeded.push(path.clone());
                }
                Err(e) => {
                    warn!("Failed to trash {:?}: {}", path, e);
                    failed.push((path.clone(), e.to_string()));
                }
            }
        }

        info!(
            "Thorough uninstall complete: {} freed, {}/{} paths",
            bytes_freed,
            succeeded.len(),
            succeeded.len() + failed.len()
        );

        let app_bundle_removed = preview
            .paths
            .first()
            .is_some_and(|path| succeeded.first() == Some(path));
        UninstallExecResult {
            app_name: preview.app_name.clone(),
            bundle_id: preview.bundle_id.clone(),
            bytes_freed,
            succeeded,
            failed,
            app_bundle_removed,
            target_results: Vec::new(),
        }
    }

    /// Batch uninstall multiple apps by bundle ID
    #[cfg(test)]
    pub fn uninstall_batch(
        &self,
        bundle_ids: &[String],
        remove_leftovers: bool,
    ) -> Result<BatchUninstallResult> {
        info!("Batch uninstalling {} apps", bundle_ids.len());

        let apps = self.list_installed_apps()?;
        let mut results = Vec::new();
        let mut total_bytes_freed: u64 = 0;
        let mut total_succeeded: usize = 0;
        let mut total_failed: usize = 0;
        let cleaner = Cleaner::new();

        for bid in bundle_ids {
            let app = match apps.iter().find(|a| &a.bundle_id == bid) {
                Some(a) => a,
                None => {
                    warn!("App not found for batch uninstall: {}", bid);
                    results.push(UninstallExecResult {
                        app_name: bid.clone(),
                        bundle_id: bid.clone(),
                        bytes_freed: 0,
                        succeeded: vec![],
                        failed: vec![(PathBuf::from(bid), "App not found".to_string())],
                        app_bundle_removed: false,
                        target_results: Vec::new(),
                    });
                    total_failed += 1;
                    continue;
                }
            };

            let preview = match self.preview_uninstall(app) {
                Ok(p) => p,
                Err(e) => {
                    warn!("Failed to preview uninstall for {}: {}", bid, e);
                    results.push(UninstallExecResult {
                        app_name: app.name.clone(),
                        bundle_id: bid.clone(),
                        bytes_freed: 0,
                        succeeded: vec![],
                        failed: vec![(app.path.clone(), e.to_string())],
                        app_bundle_removed: false,
                        target_results: Vec::new(),
                    });
                    total_failed += 1;
                    continue;
                }
            };

            if remove_leftovers {
                let result = self.execute_uninstall(&preview);
                total_bytes_freed += result.bytes_freed;
                if result.failed.is_empty() {
                    total_succeeded += 1;
                } else {
                    total_failed += 1;
                }
                results.push(result);
            } else {
                // Only remove the app bundle
                let mut exec = UninstallExecResult {
                    app_name: app.name.clone(),
                    bundle_id: bid.clone(),
                    bytes_freed: 0,
                    succeeded: vec![],
                    failed: vec![],
                    app_bundle_removed: false,
                    target_results: Vec::new(),
                };
                if app.path.exists() {
                    let size = self.calculate_directory_size(&app.path);
                    match cleaner.delete_file(&app.path, uninstall_deletion_mode()) {
                        Ok(()) => {
                            exec.bytes_freed = size;
                            exec.succeeded.push(app.path.clone());
                            exec.app_bundle_removed = true;
                            total_bytes_freed += size;
                            total_succeeded += 1;
                        }
                        Err(e) => {
                            exec.failed.push((app.path.clone(), e.to_string()));
                            total_failed += 1;
                        }
                    }
                }
                results.push(exec);
            }
        }

        Ok(BatchUninstallResult {
            results,
            total_bytes_freed,
            total_succeeded,
            total_failed,
        })
    }

    /// Check if an app is currently running by bundle ID.
    ///
    /// Conservative: an unavailable or ambiguous probe returns `true`, keeping
    /// the destructive lifecycle flow behind its running-app warning.
    pub(crate) fn app_running_state(&self, bundle_id: &str) -> AppRunningState {
        match self.runner.run(PGREP_PATH, &["-f", bundle_id]) {
            Ok(output) if output.success => AppRunningState::Running,
            Ok(output) if output.status_code == Some(1) => AppRunningState::NotRunning,
            Ok(_) | Err(_) => AppRunningState::Unknown,
        }
    }

    fn is_app_running(&self, bundle_id: &str) -> bool {
        self.app_running_state(bundle_id) != AppRunningState::NotRunning
    }

    /// Calculate total size of directory
    fn calculate_directory_size(&self, path: &Path) -> u64 {
        crate::utils::calculate_dir_size(path)
    }
}

fn classify_leftover_ownership(path: &Path, home_dir: &Path) -> LeftoverOwnership {
    let Ok(relative) = path.strip_prefix(home_dir) else {
        return LeftoverOwnership::Ambiguous;
    };
    if relative.starts_with("Library/Group Containers") {
        LeftoverOwnership::Shared
    } else if relative.starts_with("Library/CloudStorage")
        || relative.starts_with("Library/Mobile Documents")
        || relative.starts_with("Documents")
        || relative.starts_with("Desktop")
    {
        LeftoverOwnership::UserDocument
    } else if [
        "Library/Recent Documents",
        "Library/FontCollections",
        "Library/Services",
        "Library/Input Methods",
        "Library/Caches/Metadata",
        "Library/Metadata/CoreSpotlight",
        "Library/Application Support/CoreSpotlight",
    ]
    .iter()
    .any(|root| relative.starts_with(root))
    {
        LeftoverOwnership::Ambiguous
    } else {
        LeftoverOwnership::Attributable
    }
}

fn leftover_safe_label(path: &Path, home_dir: &Path) -> String {
    let relative = path.strip_prefix(home_dir).unwrap_or(path);
    let category = [
        ("Library/Application Support", "Application support"),
        ("Library/Preferences", "Preferences"),
        ("Library/Caches", "Cache"),
        ("Library/Saved Application State", "Saved state"),
        ("Library/Containers", "App container"),
        ("Library/Group Containers", "Shared container"),
        ("Library/CloudStorage", "Cloud document data"),
        ("Library/Logs", "Logs"),
        ("Library/LaunchAgents", "Login helper"),
    ]
    .iter()
    .find_map(|(root, label)| relative.starts_with(root).then_some(*label))
    .unwrap_or("Related data");
    category.to_string()
}

impl Default for Uninstaller {
    fn default() -> Self {
        Self::new()
    }
}

/// Parse the `"labl"<blob>="..."` line from `security find-*-password` output.
fn parse_keychain_label(stdout: &str) -> Option<String> {
    parse_keychain_attr(stdout, "labl")
}

/// Parse the `"acct"<blob>="..."` line from `security find-*-password` output.
fn parse_keychain_account(stdout: &str) -> Option<String> {
    parse_keychain_attr(stdout, "acct")
}

fn parse_keychain_attr(stdout: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    for line in stdout.lines() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with(&needle) {
            continue;
        }
        let value = trimmed
            .split_once('=')
            .map(|(_, v)| v.trim())
            .unwrap_or_default();
        if value == "<NULL>" || value.is_empty() {
            return None;
        }
        // Value format is either `"quoted string"` or `0xHEXBYTES  "quoted string"`.
        // Prefer the trailing quoted form when present.
        if let Some(start) = value.rfind('"') {
            let inner = &value[..start];
            if let Some(open) = inner.rfind('"') {
                let extracted = &value[open + 1..start];
                if !extracted.is_empty() {
                    return Some(extracted.to_string());
                }
            }
        }
        return Some(value.trim_matches('"').to_string());
    }
    None
}

/// Parse `systemextensionsctl list` output and return descriptors matching `bundle_id`.
///
/// Output shape (truncated example):
/// ```text
/// --- com.apple.system_extension.driver_extension
/// enabled active    teamID        bundleID (version)                name                 [state]
/// *       *         ABCDE12345    com.foo.driver (1.2/1)            FooDriver            [activated enabled]
/// ```
fn parse_system_extensions(stdout: &str, bundle_id: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        if !line.contains(bundle_id) {
            continue;
        }
        // Skip header/category lines.
        let trimmed = line.trim();
        if trimmed.starts_with("---") || trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("enabled") {
            continue;
        }
        out.push(trimmed.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leftover_inventory_separates_owned_shared_and_user_documents() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let apps = temp.path().join("Applications");
        let cache = home.join("Library/Caches/com.example.fixture");
        let shared = home.join("Library/Group Containers/group.com.example.fixture");
        let document = home.join("Library/CloudStorage/Provider/Fixture");
        for path in [&cache, &shared, &document] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("payload"), b"x").unwrap();
        }
        let app = InstalledApp {
            name: "Fixture".into(),
            bundle_id: "com.example.fixture".into(),
            path: apps.join("Fixture.app"),
            version: Some("1.0".into()),
            size: 0,
            is_app_store: false,
        };
        let leftovers = Uninstaller::with_paths(apps, home)
            .find_leftovers(&app)
            .unwrap();

        assert!(leftovers.items.iter().any(|item| {
            item.ownership == LeftoverOwnership::Attributable && item.selected_by_default
        }));
        assert!(leftovers.items.iter().any(|item| {
            item.ownership == LeftoverOwnership::Shared && !item.selected_by_default
        }));
        assert!(leftovers.items.iter().any(|item| {
            item.ownership == LeftoverOwnership::UserDocument && !item.selected_by_default
        }));
        assert_eq!(leftovers.files, vec![cache]);
    }

    #[test]
    fn name_only_support_and_log_matches_are_ambiguous_and_excluded() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let apps = temp.path().join("Applications");
        let support = home.join("Library/Application Support/Fixture");
        let logs = home.join("Library/Logs/Fixture");
        for path in [&support, &logs] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("payload"), b"x").unwrap();
        }
        let app = InstalledApp {
            name: "Fixture".into(),
            bundle_id: "com.example.fixture".into(),
            path: apps.join("Fixture.app"),
            version: None,
            size: 0,
            is_app_store: false,
        };

        let leftovers = Uninstaller::with_paths(apps, home)
            .find_leftovers(&app)
            .unwrap();

        assert_eq!(leftovers.items.len(), 2);
        assert!(leftovers.items.iter().all(|item| {
            item.ownership == LeftoverOwnership::Ambiguous && !item.selected_by_default
        }));
        assert!(leftovers.files.is_empty());
    }

    #[test]
    fn token_matches_is_boundary_aware_not_substring() {
        // Real leftovers in any position must match...
        assert!(Uninstaller::token_matches(
            "com.example.app",
            "com.example.app"
        )); // exact
        assert!(Uninstaller::token_matches(
            "com.example.app.plist",
            "com.example.app"
        )); // prefix.
        assert!(Uninstaller::token_matches(
            "group.com.example.app",
            "com.example.app"
        )); // .suffix
        assert!(Uninstaller::token_matches("Code.savedState", "Code"));
        assert!(Uninstaller::token_matches("Code 2024.plist", "Code"));

        // ...but unrelated names that merely CONTAIN the token must NOT match.
        assert!(!Uninstaller::token_matches(
            "com.example.app2",
            "com.example.app"
        ));
        assert!(!Uninstaller::token_matches(
            "com.example.apptester.plist",
            "com.example.app"
        ));
        assert!(!Uninstaller::token_matches("QRCode", "Code"));
        assert!(!Uninstaller::token_matches("MyCode.plist", "Code"));
        assert!(!Uninstaller::token_matches("Xcode", "Code"));
        assert!(!Uninstaller::token_matches("anything", ""));
    }

    #[test]
    fn test_extract_plist_value_bundle_id() {
        let content = r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.example.myapp</string>
    <key>CFBundleShortVersionString</key>
    <string>1.2.3</string>
</dict>
</plist>"#;

        let bundle_id = crate::utils::extract_plist_value(content, "CFBundleIdentifier");
        assert_eq!(bundle_id, Some("com.example.myapp".into()));

        let version = crate::utils::extract_plist_value(content, "CFBundleShortVersionString");
        assert_eq!(version, Some("1.2.3".into()));
    }

    #[test]
    fn test_extract_plist_value_missing_key() {
        let content = r"<plist><dict><key>Other</key><string>value</string></dict></plist>";
        let result = crate::utils::extract_plist_value(content, "CFBundleIdentifier");
        assert!(result.is_none());
    }

    #[test]
    fn test_extract_plist_value_empty_content() {
        let result = crate::utils::extract_plist_value("", "CFBundleIdentifier");
        assert!(result.is_none());
    }

    #[test]
    fn test_parse_app_bundle_with_info_plist() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let app_path = temp_dir.path().join("TestApp.app");
        let contents_path = app_path.join("Contents");
        fs::create_dir_all(&contents_path).unwrap();
        fs::write(
            contents_path.join("Info.plist"),
            r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.test.app</string>
    <key>CFBundleShortVersionString</key>
    <string>2.0</string>
</dict>
</plist>"#,
        )
        .unwrap();

        let uninstaller =
            Uninstaller::with_paths(temp_dir.path().to_path_buf(), temp_dir.path().join("home"));
        let app = uninstaller.parse_app_bundle(&app_path).unwrap();
        assert_eq!(app.name, "TestApp");
        assert_eq!(app.bundle_id, "com.test.app");
        assert_eq!(app.version, Some("2.0".into()));
        assert!(!app.is_app_store);
    }

    #[test]
    fn parse_app_bundle_reads_binary_info_plist_identity() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let app_path = temp_dir.path().join("BinaryApp.app");
        let contents_path = app_path.join("Contents");
        fs::create_dir_all(&contents_path).unwrap();
        let mut dictionary = plist::Dictionary::new();
        dictionary.insert(
            "CFBundleIdentifier".into(),
            plist::Value::String("com.example.binary".into()),
        );
        dictionary.insert(
            "CFBundleShortVersionString".into(),
            plist::Value::String("9.4.1".into()),
        );
        plist::Value::Dictionary(dictionary)
            .to_file_binary(contents_path.join("Info.plist"))
            .unwrap();

        let uninstaller =
            Uninstaller::with_paths(temp_dir.path().to_path_buf(), temp_dir.path().join("home"));
        let app = uninstaller.parse_app_bundle(&app_path).unwrap();

        assert_eq!(app.bundle_id, "com.example.binary");
        assert_eq!(app.version.as_deref(), Some("9.4.1"));
    }

    #[test]
    fn test_parse_app_bundle_without_info_plist() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let app_path = temp_dir.path().join("NoInfo.app");
        fs::create_dir_all(&app_path).unwrap();

        let uninstaller =
            Uninstaller::with_paths(temp_dir.path().to_path_buf(), temp_dir.path().join("home"));
        let app = uninstaller.parse_app_bundle(&app_path).unwrap();
        assert_eq!(app.name, "NoInfo");
        assert!(app.bundle_id.starts_with("com.unknown."));
        assert!(app.version.is_none());
        assert!(!app.is_app_store);
    }

    #[test]
    fn test_find_matching_files() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        fs::write(temp_dir.path().join("com.test.app.plist"), "data").unwrap();
        fs::write(temp_dir.path().join("com.other.plist"), "data").unwrap();
        fs::write(temp_dir.path().join("com.test.app.log"), "data").unwrap(); // wrong ext

        let uninstaller = Uninstaller::new();
        let files = uninstaller.find_matching_files(temp_dir.path(), "com.test.app", "plist");
        assert_eq!(files.len(), 1);
        assert!(files[0].to_string_lossy().contains("com.test.app.plist"));
    }

    #[test]
    fn test_find_matching_files_nonexistent_dir() {
        let uninstaller = Uninstaller::new();
        let files =
            uninstaller.find_matching_files(Path::new("/nonexistent/12345"), "com.test", "plist");
        assert!(files.is_empty());
    }

    #[test]
    fn test_calculate_directory_size() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        fs::write(temp_dir.path().join("a.txt"), "aaa").unwrap(); // 3
        fs::write(temp_dir.path().join("b.txt"), "bb").unwrap(); // 2

        let uninstaller = Uninstaller::new();
        assert_eq!(uninstaller.calculate_directory_size(temp_dir.path()), 5);
    }

    #[test]
    fn test_calculate_directory_size_single_file() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test.txt");
        fs::write(&file_path, "12345").unwrap();

        let uninstaller = Uninstaller::new();
        assert_eq!(uninstaller.calculate_directory_size(&file_path), 5);
    }

    #[test]
    fn test_calculate_directory_size_nonexistent() {
        let uninstaller = Uninstaller::new();
        assert_eq!(
            uninstaller.calculate_directory_size(Path::new("/nonexistent/12345")),
            0
        );
    }

    #[test]
    fn test_parse_app_bundle_app_store() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let app_path = temp_dir.path().join("StoreApp.app");
        let contents_path = app_path.join("Contents");
        let receipt_path = contents_path.join("_MASReceipt");
        fs::create_dir_all(&receipt_path).unwrap();
        fs::write(receipt_path.join("receipt"), "fake-receipt").unwrap();
        fs::write(
            contents_path.join("Info.plist"),
            r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.apple.store.app</string>
</dict>
</plist>"#,
        )
        .unwrap();

        let uninstaller = Uninstaller::new();
        let app = uninstaller.parse_app_bundle(&app_path).unwrap();
        assert_eq!(app.name, "StoreApp");
        assert_eq!(app.bundle_id, "com.apple.store.app");
        assert!(app.is_app_store);
    }

    #[test]
    #[ignore = "layer-b: inventories apps installed on the current Mac"]
    fn test_list_installed_apps_runs() {
        let uninstaller = Uninstaller::new();
        let result = uninstaller.list_installed_apps();
        assert!(result.is_ok());
    }

    #[test]
    fn test_preview_uninstall_includes_app_bundle() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let app_path = temp_dir.path().join("TestApp.app");
        let contents_path = app_path.join("Contents");
        fs::create_dir_all(&contents_path).unwrap();
        fs::write(
            contents_path.join("Info.plist"),
            r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.preview.test</string>
</dict>
</plist>"#,
        )
        .unwrap();

        let uninstaller =
            Uninstaller::with_paths(temp_dir.path().to_path_buf(), temp_dir.path().join("home"));
        let app = uninstaller.parse_app_bundle(&app_path).unwrap();
        let preview = uninstaller.preview_uninstall(&app).unwrap();

        assert_eq!(preview.app_name, "TestApp");
        assert_eq!(preview.bundle_id, "com.preview.test");
        // App bundle path must be the first entry
        assert!(!preview.paths.is_empty());
        assert_eq!(preview.paths[0], app_path.canonicalize().unwrap());
    }

    #[test]
    fn test_preview_uninstall_contains_valid_fields() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let app_path = temp_dir.path().join("PreviewApp.app");
        fs::create_dir_all(&app_path).unwrap();

        let app = InstalledApp {
            name: "PreviewApp".into(),
            bundle_id: "com.emerald.preview.test.12345".into(),
            path: app_path.clone(),
            version: Some("1.0".into()),
            size: 100,
            is_app_store: false,
        };

        let uninstaller =
            Uninstaller::with_paths(temp_dir.path().to_path_buf(), temp_dir.path().join("home"));
        let preview = uninstaller.preview_uninstall(&app).unwrap();
        assert_eq!(preview.app_name, "PreviewApp");
        assert_eq!(preview.bundle_id, "com.emerald.preview.test.12345");
        // App bundle is always the first path
        assert_eq!(preview.paths[0], app_path.canonicalize().unwrap());
        // total_size is computed (u64, always >= 0)
        let _ = preview.total_size;
    }

    #[test]
    fn test_is_app_running_nonexistent() {
        // A fake bundle ID should not be running.
        let uninstaller = Uninstaller::new();
        assert!(!uninstaller.is_app_running("com.nonexistent.fake.app.12345"));
    }

    #[test]
    fn test_parse_keychain_label_quoted() {
        let stdout = r#"keychain: "/Users/foo/Library/Keychains/login.keychain-db"
    "labl"<blob>="My Slack Token"
    "acct"<blob>="user@example.com"
"#;
        assert_eq!(
            parse_keychain_label(stdout),
            Some("My Slack Token".to_string())
        );
        assert_eq!(
            parse_keychain_account(stdout),
            Some("user@example.com".to_string())
        );
    }

    #[test]
    fn test_parse_keychain_label_with_hex_prefix() {
        // security may print hex bytes before the quoted form
        let stdout = r#"    "labl"<blob>=0x4D6F7A696C6C612046697265666F78  "Mozilla Firefox"
"#;
        assert_eq!(
            parse_keychain_label(stdout),
            Some("Mozilla Firefox".to_string())
        );
    }

    #[test]
    fn test_parse_keychain_label_null() {
        let stdout = "    \"labl\"<blob>=<NULL>\n";
        assert!(parse_keychain_label(stdout).is_none());
    }

    #[test]
    fn test_parse_keychain_label_missing() {
        let stdout = "nothing here\n";
        assert!(parse_keychain_label(stdout).is_none());
    }

    #[test]
    fn test_parse_system_extensions_matches_bundle_id() {
        let out = "\
--- com.apple.system_extension.driver_extension
enabled active    teamID        bundleID (version)                         name
*       *         ABCDE12345    com.foo.driver (1.2/1)                     FooDriver            [activated enabled]
                  ABCDE12345    com.bar.other  (0.1/1)                     Bar                  [activated enabled]
";
        let found = parse_system_extensions(out, "com.foo.driver");
        assert_eq!(found.len(), 1);
        assert!(found[0].contains("com.foo.driver"));
        assert!(found[0].contains("FooDriver"));
    }

    #[test]
    fn test_parse_system_extensions_no_match() {
        let out = "\
--- com.apple.system_extension.driver_extension
enabled active    teamID        bundleID (version)
*       *         ABCDE12345    com.foo.driver (1.2/1)                     FooDriver
";
        assert!(parse_system_extensions(out, "com.nonexistent.app").is_empty());
    }

    #[test]
    fn test_parse_system_extensions_skips_header_lines() {
        // Header line contains the word "bundleID" but not our target
        let out = "enabled active    teamID        bundleID (version)\n";
        assert!(parse_system_extensions(out, "bundleID").is_empty());
    }

    #[test]
    fn test_find_spotlight_cache_paths_matches_bundle_id() {
        let temp_home = tempfile::TempDir::new().unwrap();
        let meta = temp_home.path().join("Library/Caches/Metadata");
        fs::create_dir_all(&meta).unwrap();
        fs::create_dir(meta.join("com.example.app")).unwrap();
        fs::create_dir(meta.join("com.other.vendor")).unwrap();

        let uninstaller = Uninstaller::with_paths(
            PathBuf::from("/Applications"),
            temp_home.path().to_path_buf(),
        );
        let found = uninstaller.find_spotlight_cache_paths("com.example.app", "ExampleApp");
        assert_eq!(found.len(), 1);
        assert!(found[0].ends_with("com.example.app"));
    }

    #[test]
    fn test_find_spotlight_cache_paths_matches_app_name() {
        let temp_home = tempfile::TempDir::new().unwrap();
        let spot = temp_home.path().join("Library/Metadata/CoreSpotlight");
        fs::create_dir_all(&spot).unwrap();
        fs::write(spot.join("ExampleApp-index"), "data").unwrap();

        let uninstaller = Uninstaller::with_paths(
            PathBuf::from("/Applications"),
            temp_home.path().to_path_buf(),
        );
        let found = uninstaller.find_spotlight_cache_paths("com.whatever", "ExampleApp");
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn test_find_spotlight_cache_paths_no_match() {
        let temp_home = tempfile::TempDir::new().unwrap();
        fs::create_dir_all(temp_home.path().join("Library/Caches/Metadata")).unwrap();
        let uninstaller = Uninstaller::with_paths(
            PathBuf::from("/Applications"),
            temp_home.path().to_path_buf(),
        );
        assert!(uninstaller
            .find_spotlight_cache_paths("com.example.app", "ExampleApp")
            .is_empty());
    }

    #[test]
    fn test_find_keychain_items_smoke() {
        // Smoke test — real keychain query; should just not panic on a bundle id
        // that cannot plausibly exist.
        let uninstaller = Uninstaller::new();
        let items = uninstaller.find_keychain_items("com.nonexistent.emerald.test.12345");
        // Either empty or graceful; never panics
        let _ = items;
    }

    #[test]
    fn test_find_system_extensions_smoke() {
        let uninstaller = Uninstaller::new();
        let items = uninstaller.find_system_extensions("com.nonexistent.emerald.test.12345");
        let _ = items;
    }

    #[test]
    fn test_batch_uninstall_not_found() {
        let uninstaller = Uninstaller::new();
        let result = uninstaller
            .uninstall_batch(&["com.nonexistent.fake.12345".to_string()], true)
            .unwrap();
        assert_eq!(result.total_failed, 1);
        assert_eq!(result.total_succeeded, 0);
        assert_eq!(result.results.len(), 1);
        assert!(!result.results[0].failed.is_empty());
    }

    // ─── MockRunner-backed tests for injected command paths ────────────

    use crate::utils::command_runner::mock::MockRunner;
    use std::sync::Arc;

    #[test]
    fn find_keychain_items_parses_security_output_via_mock() {
        // `security find-generic-password` succeeds with a labelled entry;
        // `security find-internet-password` returns non-zero (no match). The
        // parser must surface exactly one `generic: …` descriptor.
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "/usr/bin/security" && args[0] == "find-generic-password")
            .times(1)
            .named("generic hit")
            .returns_ok(
                "keychain: \"/Users/me/Library/Keychains/login.keychain-db\"\n\
                 \"labl\"<blob>=\"Slack Helper\"\n\
                 \"acct\"<blob>=\"alice\"\n",
            );
        mock.expect(|prog, args| {
            prog == "/usr/bin/security" && args[0] == "find-internet-password"
        })
        .times(1)
        .named("internet miss")
        .returns(|_, _| {
            Ok(crate::utils::CommandOutput {
                status_code: Some(44),
                success: false,
                stdout: Vec::new(),
                stderr: b"SecKeychainSearchCopyNext: not found\n".to_vec(),
            })
        });

        let uninstaller = Uninstaller::with_runner(Arc::new(mock));
        let items = uninstaller.find_keychain_items("com.tinyspeck.slackmacgap");
        assert_eq!(items.len(), 1, "only generic entry must surface");
        assert!(items[0].contains("generic:"), "got: {:?}", items[0]);
        assert!(items[0].contains("Slack Helper"), "got: {:?}", items[0]);
        assert!(items[0].contains("alice"), "got: {:?}", items[0]);
    }

    #[test]
    fn find_system_extensions_parses_matching_row_via_mock() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "/usr/bin/systemextensionsctl" && args == ["list"])
            .times(1)
            .named("systemextensionsctl list")
            .returns_ok(
                "1 extension(s)\n\
                 --- com.apple.system_extension.endpoint_security\n\
                 enabled\tactive\tteamID\tbundleID (version)\tname\t[state]\n\
                 *\t*\tABCD12EF34\tcom.example.security.ext (1.2/1)\tMyFilter\t[activated enabled]\n",
            );
        let uninstaller = Uninstaller::with_runner(Arc::new(mock));
        let items = uninstaller.find_system_extensions("com.example.security.ext");
        assert_eq!(items.len(), 1);
        assert!(
            items[0].contains("com.example.security.ext"),
            "got: {:?}",
            items[0]
        );
    }

    #[test]
    fn is_app_running_honors_runner_success_flag() {
        // Positive probe — pgrep returns 0 → true.
        let positive = MockRunner::new();
        positive
            .expect(|prog, args| prog == "/usr/bin/pgrep" && args == ["-f", "com.example.running"])
            .times(1)
            .named("pgrep hit")
            .returns_ok("12345\n");
        let u_pos = Uninstaller::with_runner(Arc::new(positive));
        assert!(u_pos.is_app_running("com.example.running"));

        // Negative probe — pgrep returns 1 → false, no panic.
        let negative = MockRunner::new();
        negative
            .expect(|prog, args| {
                prog == "/usr/bin/pgrep" && args == ["-f", "com.example.notrunning"]
            })
            .times(1)
            .named("pgrep miss")
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            });
        let u_neg = Uninstaller::with_runner(Arc::new(negative));
        assert!(!u_neg.is_app_running("com.example.notrunning"));
    }

    #[test]
    fn running_app_capability_cannot_execute_as_success() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("Applications");
        let home = temp.path().join("home");
        let app_path = apps.join("Running.app");
        fs::create_dir_all(&app_path).unwrap();
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, _| program == SECURITY_PATH)
            .times(2)
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(44),
                    success: false,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            });
        mock.expect(|program, args| program == SYSTEM_EXTENSIONS_CTL_PATH && args == ["list"])
            .times(1)
            .returns_ok("0 extension(s)");
        mock.expect(|program, args| program == PGREP_PATH && args == ["-f", "com.example.running"])
            .times(2)
            .returns_ok("123");
        let uninstaller = Uninstaller {
            applications_dir: apps,
            home_dir: home,
            runner: mock.clone(),
        };
        let app = InstalledApp {
            name: "Running".into(),
            bundle_id: "com.example.running".into(),
            path: app_path.clone(),
            version: None,
            size: 0,
            is_app_store: false,
        };

        let capability = uninstaller.capture_uninstall_preview(&app).unwrap();
        let result = uninstaller.execute_uninstall_capability(capability, false);

        let result = result.expect("running-state block is a typed per-target result");
        assert!(!result.app_bundle_removed);
        assert_eq!(
            result.target_results[0],
            UninstallTargetResult {
                kind: UninstallTargetKind::AppBundle,
                terminal: UninstallTargetTerminal::Failed,
                reason: Some(UninstallFailureReason::RunningApp),
            }
        );
        assert!(app_path.exists());
        mock.verify_all_consumed();
    }

    #[test]
    fn execution_reprobes_running_state_after_free_preview() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("Applications");
        let home = temp.path().join("home");
        let app_path = apps.join("LateRunning.app");
        fs::create_dir_all(&app_path).unwrap();
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, _| program == SECURITY_PATH)
            .times(2)
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(44),
                    success: false,
                    stdout: vec![],
                    stderr: vec![],
                })
            });
        mock.expect(|program, args| program == SYSTEM_EXTENSIONS_CTL_PATH && args == ["list"])
            .times(1)
            .returns_ok("0 extension(s)");
        mock.expect(|program, args| program == PGREP_PATH && args == ["-f", "com.example.late"])
            .times(1)
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: vec![],
                    stderr: vec![],
                })
            });
        mock.expect(|program, args| program == PGREP_PATH && args == ["-f", "com.example.late"])
            .times(1)
            .returns_ok("42");
        let uninstaller = Uninstaller {
            applications_dir: apps,
            home_dir: home,
            runner: mock.clone(),
        };
        let app = InstalledApp {
            name: "LateRunning".into(),
            bundle_id: "com.example.late".into(),
            path: app_path.clone(),
            version: None,
            size: 0,
            is_app_store: false,
        };

        let capability = uninstaller.capture_uninstall_preview(&app).unwrap();
        let result = uninstaller.execute_uninstall_capability(capability, false);

        let result = result.expect("running-state block is typed");
        assert!(!result.app_bundle_removed);
        assert_eq!(
            result.target_results[0].reason,
            Some(UninstallFailureReason::RunningApp)
        );
        assert!(app_path.exists());
        mock.verify_all_consumed();
    }

    #[test]
    fn critical_stop_preserves_removed_failed_and_not_attempted_target_truth() {
        let temp = tempfile::tempdir().unwrap();
        let apps = temp.path().join("Applications");
        let home = temp.path().join("home");
        let app_path = apps.join("Partial.app");
        let leftover = home.join("Library/Caches/com.example.partial");
        fs::create_dir_all(&app_path).unwrap();
        fs::create_dir_all(&leftover).unwrap();
        fs::write(leftover.join("one"), b"one").unwrap();
        fs::write(leftover.join("two"), b"two").unwrap();
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, _| program == SECURITY_PATH)
            .times(2)
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(44),
                    success: false,
                    stdout: vec![],
                    stderr: vec![],
                })
            });
        mock.expect(|program, args| program == SYSTEM_EXTENSIONS_CTL_PATH && args == ["list"])
            .times(1)
            .returns_ok("0 extension(s)");
        mock.expect(|program, args| program == PGREP_PATH && args == ["-f", "com.example.partial"])
            .times(2)
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: vec![],
                    stderr: vec![],
                })
            });
        let uninstaller = Uninstaller {
            applications_dir: apps,
            home_dir: home,
            runner: mock.clone(),
        };
        let app = InstalledApp {
            name: "Partial".into(),
            bundle_id: "com.example.partial".into(),
            path: app_path.clone(),
            version: None,
            size: 0,
            is_app_store: false,
        };
        let capability = uninstaller.capture_uninstall_preview(&app).unwrap();
        assert!(capability.preview().paths.len() >= 2);
        crate::cleaner::inject_staged_io_failure_after_first_unlink();

        let result = uninstaller
            .execute_uninstall_capability(capability, true)
            .expect("critical mutation stop must preserve typed partial truth");

        assert!(crate::cleaner::staged_io_failure_fired());
        assert!(result.app_bundle_removed);
        assert_eq!(
            result.target_results[0].terminal,
            UninstallTargetTerminal::Removed
        );
        assert_eq!(
            result.target_results[1].terminal,
            UninstallTargetTerminal::Failed
        );
        assert!(result
            .target_results
            .iter()
            .skip(2)
            .all(|target| target.terminal == UninstallTargetTerminal::NotAttempted));
        assert!(!app_path.exists());
        mock.verify_all_consumed();
    }

    #[test]
    fn lifecycle_probe_errors_and_ambiguous_output_fail_closed() {
        let keychain = MockRunner::new();
        keychain
            .expect(|program, _| program == "/usr/bin/security")
            .times(2)
            .returns_ok("");
        let uninstaller = Uninstaller::with_runner(Arc::new(keychain));
        let items = uninstaller.find_keychain_items("com.example.app");
        assert!(!items.is_empty());
        assert!(items
            .iter()
            .all(|item| item.contains("verification failed")));

        let extensions = MockRunner::new();
        extensions
            .expect(|program, _| program == "/usr/bin/systemextensionsctl")
            .times(1)
            .returns(|_, _| Err(std::io::Error::other("probe unavailable")));
        let uninstaller = Uninstaller::with_runner(Arc::new(extensions));
        assert!(uninstaller.find_system_extensions("com.example.app")[0]
            .contains("verification failed"));

        let running = MockRunner::new();
        running
            .expect(|program, _| program == "/usr/bin/pgrep")
            .times(1)
            .returns(|_, _| Err(std::io::Error::other("probe unavailable")));
        let uninstaller = Uninstaller::with_runner(Arc::new(running));
        assert!(uninstaller.is_app_running("com.example.app"));
    }

    #[test]
    fn uninstall_preview_is_unconfirmed_and_performs_zero_mutations() {
        let temp = tempfile::TempDir::new().unwrap();
        let apps = temp.path().join("Applications");
        let home = temp.path().join("home");
        let app_path = apps.join("PreviewOnly.app");
        fs::create_dir_all(&app_path).unwrap();
        let app = InstalledApp {
            name: "PreviewOnly".into(),
            bundle_id: "com.example.preview-only".into(),
            path: app_path.clone(),
            version: None,
            size: 0,
            is_app_store: false,
        };

        let preview = Uninstaller::with_paths(apps, home)
            .preview_uninstall(&app)
            .unwrap();

        assert_eq!(
            preview.paths.first(),
            Some(&app_path.canonicalize().unwrap())
        );
        assert!(app_path.exists(), "preview must not mutate the app bundle");
    }

    #[test]
    fn uninstall_denies_shared_and_privileged_components() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let safe = home.join("Library/Caches/com.example.app");
        fs::create_dir_all(&safe).unwrap();
        assert!(!is_uninstall_path_eligible(
            &home.join("Library/Group Containers/group.com.example.shared"),
            &home
        ));
        let quicklook = home.join("Library/Caches/com.apple.QuickLookDaemon");
        fs::create_dir_all(&quicklook).unwrap();
        assert!(!is_uninstall_path_eligible(&quicklook, &home));
        assert!(!is_uninstall_path_eligible(
            Path::new("/Library/PrivilegedHelperTools/com.example.helper"),
            &home
        ));
        assert!(!is_uninstall_path_eligible(
            Path::new("/Library/LaunchDaemons/com.example.agent.plist"),
            &home
        ));
        assert!(!is_uninstall_path_eligible(
            Path::new("/var/db/receipts/com.example.app.bom"),
            &home
        ));
        assert!(is_uninstall_path_eligible(&safe, &home));
    }

    #[test]
    fn batch_uninstall_permanently_removes_each_confirmed_app() {
        let temp = tempfile::TempDir::new().unwrap();
        let apps = temp.path().join("Applications");
        let home = temp.path().join("home");
        fs::create_dir_all(&apps).unwrap();
        let mut bundle_ids = Vec::new();
        let mut app_paths = Vec::new();
        for (name, bundle_id) in [("One", "com.example.one"), ("Two", "com.example.two")] {
            let app = apps.join(format!("{name}.app"));
            fs::create_dir_all(app.join("Contents")).unwrap();
            fs::write(
                app.join("Contents/Info.plist"),
                format!("<key>CFBundleIdentifier</key><string>{bundle_id}</string>"),
            )
            .unwrap();
            bundle_ids.push(bundle_id.to_string());
            app_paths.push(app);
        }

        let result = Uninstaller::with_paths(apps, home)
            .uninstall_batch(&bundle_ids, false)
            .unwrap();

        assert_eq!(result.total_succeeded, 2);
        assert_eq!(result.total_failed, 0);
        assert!(app_paths.iter().all(|path| !path.exists()));
        assert_eq!(
            uninstall_deletion_mode(),
            crate::cleaner::DeletionMode::PermanentDelete
        );
    }

    #[test]
    fn uninstall_capability_uses_exact_preview_and_rejects_replacement() {
        let temp = tempfile::TempDir::new().unwrap();
        let apps = temp.path().join("Applications");
        let home = temp.path().join("home");
        let app_path = apps.join("Exact.app");
        let cache = home.join("Library/Caches/com.example.exact");
        fs::create_dir_all(&app_path).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("old"), b"old").unwrap();
        let app = InstalledApp {
            name: "Exact".into(),
            bundle_id: "com.example.exact".into(),
            path: app_path.clone(),
            version: None,
            size: 0,
            is_app_store: false,
        };
        let u = Uninstaller::with_paths(apps, home.clone());
        let capability = u.capture_uninstall_preview(&app).unwrap();
        let late = home.join("Library/Logs/Exact/late.log");
        fs::create_dir_all(late.parent().unwrap()).unwrap();
        fs::write(&late, b"late").unwrap();

        let result = u.execute_uninstall_capability(capability, true).unwrap();

        assert!(result.failed.is_empty());
        assert!(
            late.exists(),
            "a new leftover must not expand the frozen preview"
        );

        fs::create_dir_all(&app_path).unwrap();
        let capability = u.capture_uninstall_preview(&app).unwrap();
        fs::remove_dir_all(&app_path).unwrap();
        fs::create_dir_all(&app_path).unwrap();
        fs::write(app_path.join("replacement"), b"external").unwrap();

        let result = u
            .execute_uninstall_capability(capability, false)
            .expect("critical preflight stop preserves typed result");
        assert!(!result.app_bundle_removed);
        assert_eq!(
            result.target_results[0].reason,
            Some(UninstallFailureReason::IdentityChanged)
        );
        assert!(app_path.join("replacement").exists());
    }

    #[test]
    fn uninstall_execution_rejects_shared_quicklook_path_even_in_forged_capability() {
        let temp = tempfile::TempDir::new().unwrap();
        let apps = temp.path().join("Applications");
        let home = temp.path().join("home");
        let app_path = apps.join("Exact.app");
        let shared = home.join("Library/Caches/com.apple.QuickLookDaemon/shared");
        fs::create_dir_all(&app_path).unwrap();
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("untouched"), b"shared").unwrap();
        let authority = crate::cleaner::MutationAuthority::new();
        let candidates = [
            crate::cleaner::MutationCandidate::new(app_path.clone(), 0),
            crate::cleaner::MutationCandidate::new(shared.clone(), 6),
        ];
        let mutation_preview = authority
            .capture_preview(
                &candidates,
                &[crate::cleaner::MutationOperation::PermanentDelete],
                crate::cleaner::MutationScope::confined_to_any([apps.clone(), home.clone()])
                    .unwrap(),
            )
            .unwrap();
        let capability = UninstallCapability {
            captured_at: Instant::now(),
            preview: UninstallPreview {
                app_name: "Exact".into(),
                bundle_id: "com.example.exact".into(),
                paths: vec![app_path.clone(), shared.clone()],
                total_size: 6,
                warnings: Vec::new(),
                running_state: AppRunningState::NotRunning,
            },
            mutation_preview,
            app_path,
        };
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, args| program == PGREP_PATH && args == ["-f", "com.example.exact"])
            .times(1)
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            });
        let uninstaller = Uninstaller {
            applications_dir: apps,
            home_dir: home,
            runner: mock.clone(),
        };

        assert!(uninstaller
            .execute_uninstall_capability(capability, true)
            .is_err());
        assert!(shared.join("untouched").exists());
        mock.verify_all_consumed();
    }
}
