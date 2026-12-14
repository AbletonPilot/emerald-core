//! App Updater — checks and executes macOS app updates.
//!
//! ## Module layout
//!
//! - [`homebrew`] — Homebrew Cask source (`brew outdated` / `brew upgrade --cask`)
//! - [`mas`] — receipt inventory plus official App Store/System Settings handoffs
//! - [`sparkle`] — Sparkle in-app updater detection + appcast parsing
//! - [`cache`] — Update check result caching with 6-hour TTL
//! - [`scheduler`] — Background 6-hour periodic update check thread
//! - [`notification`] — macOS system notification for update availability
//! - this file — `Updater` struct + public surface + `check_updates`/`update_app` dispatchers
//!
//! ## Update sources
//!
//! - **Homebrew Cask**: `brew outdated --cask` / `brew upgrade --cask <name>`
//! - **Mac App Store**: receipt-backed inventory → official App Store handoff
//! - **Sparkle**: signed app/feed identity → embedded Sparkle updater handoff

mod approved_package;
mod cache;
mod homebrew;
mod mas;
pub mod notification;
pub mod scheduler;
pub mod sparkle;
pub mod sparkle_download;
#[cfg(test)]
pub mod sparkle_extract;
#[cfg(test)]
pub mod sparkle_install;
#[cfg(test)]
pub mod sparkle_pipeline;
pub mod sparkle_verify;

pub use cache::{check_updates_cached, UpdateCache};

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// Where the update information came from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateSource {
    /// Managed via `brew install --cask`
    HomebrewCask,
    /// Installed from Mac App Store
    MacAppStore,
    /// App bundles its own Sparkle-based auto-updater
    Sparkle,
    /// Signed package from Emerald's compiled, explicitly approved catalog.
    ApprovedPackage,
}

impl UpdateSource {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::HomebrewCask => "Homebrew Cask",
            Self::MacAppStore => "Mac App Store",
            Self::Sparkle => "Sparkle (In-App)",
            Self::ApprovedPackage => "Approved Package",
        }
    }

    pub fn icon(&self) -> &'static str {
        match self {
            Self::HomebrewCask => "🍺",
            Self::MacAppStore => "🏪",
            Self::Sparkle => "✨",
            Self::ApprovedPackage => "📦",
        }
    }
}

/// Provider-bound identity frozen during discovery and revalidated before an
/// update executes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderIdentity {
    pub bundle_id: String,
    pub team_id: Option<String>,
    pub publisher: Option<String>,
    #[serde(default)]
    pub designated_requirement: Option<String>,
    pub current_version: Option<String>,
    pub target_version: Option<String>,
    pub minimum_os: Option<String>,
    pub downgrade_allowed: bool,
}

impl ProviderIdentity {
    pub(crate) fn discovered(
        bundle_id: String,
        current_version: Option<String>,
        target_version: Option<String>,
    ) -> Self {
        Self {
            bundle_id,
            team_id: None,
            publisher: None,
            designated_requirement: None,
            current_version,
            target_version,
            minimum_os: None,
            downgrade_allowed: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateAvailability {
    UpdateAvailable,
    OfficialHandoffRequired,
}

impl fmt::Display for UpdateSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.display_name())
    }
}

/// An app that has an available update.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdatableApp {
    pub name: String,
    pub bundle_id: String,
    pub path: PathBuf,
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_source: UpdateSource,
    pub provider_identity: ProviderIdentity,
    pub availability: UpdateAvailability,
    /// Provider-frozen update identifier (for example, a Homebrew cask token
    /// or compile-time approved-package ID). Official handoffs have none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_label: Option<String>,
}

/// Read-only operating-system update status. This never confers install
/// authority; installation remains in System Settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "availability")]
pub enum OsUpdateStatus {
    #[default]
    Unknown,
    None,
    Available {
        version: String,
        requires_restart: bool,
    },
}

/// Aggregated result of update checks across all sources.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub updatable_apps: Vec<UpdatableApp>,
    pub total_checked: usize,
    pub brew_cask_outdated: usize,
    pub mas_outdated: usize,
    pub sparkle_capable: usize,
    #[serde(default)]
    pub os_update: OsUpdateStatus,
    pub scan_duration_ms: u64,
}

/// Outcome of a single app update attempt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// Successfully updated
    Success,
    /// Update was skipped (e.g., Sparkle apps need manual update)
    Skipped { reason: UpdateSkipReason },
    /// Update failed with a stable, redacted reason code.
    Failed { reason: UpdateFailureReason },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateSkipReason {
    OfficialHandoffRequired,
    Cancelled,
    AppRunning,
    OpenedForSelfUpdate,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum UpdateFailureReason {
    ProviderUnavailable,
    /// Provider process ended without a fully verified installed-state fact.
    ProviderStateIndeterminate,
    InvalidProviderIdentity,
    InvalidProviderAuthority,
    InvalidVersion,
    DowngradeRejected,
    MinimumOsUnsupported,
    RunningStateUnavailable,
    InsufficientDiskSpace,
    DownloadRejected,
    PayloadTooLarge,
    HashMismatch,
    SignatureInvalid,
    ExtractionUnsafe,
    InstallFailed,
    RollbackFailed,
    HandoffFailed,
    NotFound,
    UnsupportedPackage,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum RunningAppState {
    Running,
    NotRunning,
    Unknown,
}

impl fmt::Display for UpdateOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Success => write!(f, "Success"),
            Self::Skipped { reason } => write!(f, "Skipped: {reason:?}"),
            Self::Failed { reason } => write!(f, "Failed: {reason:?}"),
        }
    }
}

/// Result of updating a single app.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateResult {
    pub name: String,
    pub update_source: UpdateSource,
    pub outcome: UpdateOutcome,
    /// Stable provider identifier used internally; never a local path.
    pub update_identifier: String,
}

/// Aggregated result of batch update execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchUpdateResult {
    pub results: Vec<AppUpdateResult>,
    pub succeeded: usize,
    pub failed: usize,
    pub skipped: usize,
    pub duration_ms: u64,
}

/// Options controlling how updates are executed.
///
/// Used by [`Updater::update_app_with_options`] and
/// [`Updater::update_all_with_options`] to toggle the running-app guard
/// and wire in cooperative cancellation.
#[derive(Debug, Clone)]
pub struct UpdateExecOptions {
    /// If `true`, apps whose bundle id is currently running are not
    /// updated — the outcome is [`UpdateOutcome::Skipped`] with a clear
    /// reason. Callers (typically the GUI) should prompt the user to
    /// quit the app first, then retry with this flag unset.
    ///
    /// Updating a running Mac app usually fails mid-way or leaves the
    /// app in an inconsistent state (half-swapped bundle, stale dyld
    /// cache, lost unsaved work), so the safe default in production
    /// flows is `true`.
    pub skip_if_running: bool,

    /// Optional cooperative cancellation flag, checked between items in
    /// a batch update. When the flag flips to `true` the remaining apps
    /// are returned as [`UpdateOutcome::Skipped`] with a "Cancelled by
    /// user" reason — the in-flight update is still allowed to finish
    /// (we do not kill a provider command mid-install).
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for UpdateExecOptions {
    fn default() -> Self {
        Self {
            skip_if_running: true,
            cancel: None,
        }
    }
}

/// App Updater — checks and executes macOS app updates.
///
/// Per-source logic lives in the sibling submodules (`homebrew`, `mas`,
/// `sparkle`); this struct orchestrates those sources and exposes the
/// top-level `check_updates` / `update_app` / `update_all` surface.
///
/// External command execution (`brew`, `softwareupdate`, `which`, …) flows
/// through the injected [`CommandRunner`]; production code uses the default
/// [`SystemCommandRunner`], tests stage a `mockall`-generated mock.
pub struct Updater {
    pub(crate) applications_dir: PathBuf,
    pub(crate) home_dir: PathBuf,
    pub(crate) runner: Arc<dyn crate::utils::CommandRunner>,
}

impl Default for Updater {
    fn default() -> Self {
        Self::new()
    }
}

impl Updater {
    pub fn new() -> Self {
        let home_dir = crate::home_dir().unwrap_or_else(|| PathBuf::from("/tmp"));
        Self {
            applications_dir: PathBuf::from("/Applications"),
            home_dir,
            runner: Arc::new(crate::utils::SystemCommandRunner::new()),
        }
    }

    /// Construct an [`Updater`] with a custom [`CommandRunner`]. Intended
    /// for unit tests that need to fake `brew` / `softwareupdate` output.
    #[must_use]
    pub fn with_runner(runner: Arc<dyn crate::utils::CommandRunner>) -> Self {
        let home_dir = crate::home_dir().unwrap_or_else(|| PathBuf::from("/tmp"));
        Self {
            applications_dir: PathBuf::from("/Applications"),
            home_dir,
            runner,
        }
    }

    /// Run all update checks and return a combined result.
    pub fn check_updates(
        &self,
        check_brew: bool,
        check_mas: bool,
        check_sparkle: bool,
    ) -> UpdateCheckResult {
        let start = Instant::now();
        let mut updatable_apps = Vec::new();
        let mut total_checked = 0_usize;

        // 1) Homebrew Cask
        let brew_cask_outdated = if check_brew {
            match self.check_homebrew_cask() {
                Ok(apps) => {
                    let count = apps.len();
                    total_checked += count;
                    updatable_apps.extend(apps);
                    count
                }
                Err(e) => {
                    warn!("Homebrew Cask check failed: {}", e);
                    0
                }
            }
        } else {
            0
        };

        // 2) Mac App Store
        let mas_managed = if check_mas {
            match self.check_mac_app_store() {
                Ok(apps) => {
                    let count = apps.len();
                    total_checked += count;
                    updatable_apps.extend(apps);
                    count
                }
                Err(e) => {
                    warn!("Mac App Store check failed: {}", e);
                    0
                }
            }
        } else {
            0
        };
        // Receipt inventory proves App Store management, not update
        // availability. Apple owns the version check in the App Store UI.
        let mas_outdated = 0;

        // 3) Sparkle (in-app updater detection)
        let sparkle_capable = if check_sparkle {
            match self.check_sparkle_apps() {
                Ok(apps) => {
                    let count = apps.len();
                    total_checked += count;
                    updatable_apps.extend(apps);
                    count
                }
                Err(e) => {
                    warn!("Sparkle check failed: {}", e);
                    0
                }
            }
        } else {
            0
        };

        // 4) Explicitly approved signed custom packages. Catalog authority is
        // compile-time and never caller-selected, so discovery is always safe;
        // Release currently has no approved live entries and therefore finds
        // nothing until evidence-backed entries are reviewed into source.
        let approved_packages = self.check_approved_packages();
        total_checked += approved_packages.len();
        updatable_apps.extend(approved_packages);

        let scan_duration_ms = start.elapsed().as_millis() as u64;
        let os_update = self.check_os_update_status();

        info!(
            "Update check complete: {} Cask, {} MAS, {} Sparkle, {} approved package(s) in {}ms",
            brew_cask_outdated,
            mas_managed,
            sparkle_capable,
            updatable_apps
                .iter()
                .filter(|app| app.update_source == UpdateSource::ApprovedPackage)
                .count(),
            scan_duration_ms
        );

        UpdateCheckResult {
            updatable_apps,
            total_checked,
            brew_cask_outdated,
            mas_outdated,
            sparkle_capable,
            os_update,
            scan_duration_ms,
        }
    }

    /// Update a single app using default options (no running-app guard,
    /// no cancellation).
    pub fn update_app(&self, app: &UpdatableApp) -> AppUpdateResult {
        self.update_app_with_options(app, &UpdateExecOptions::default())
    }

    /// Update a single app with execution options.
    ///
    /// Applies the options' running-app guard before delegating to the
    /// per-source executor. This is the preferred entry point for GUI
    /// flows — the plain [`Self::update_app`] is retained for
    /// convenience and test call sites that don't care about options.
    pub fn update_app_with_options(
        &self,
        app: &UpdatableApp,
        opts: &UpdateExecOptions,
    ) -> AppUpdateResult {
        if app.availability == UpdateAvailability::OfficialHandoffRequired {
            return AppUpdateResult {
                name: app.name.clone(),
                update_source: app.update_source.clone(),
                outcome: UpdateOutcome::Skipped {
                    reason: UpdateSkipReason::OfficialHandoffRequired,
                },
                update_identifier: app.bundle_id.clone(),
            };
        }
        if opts.skip_if_running && app.availability == UpdateAvailability::UpdateAvailable {
            let outcome = match self.target_app_running_state(app) {
                RunningAppState::Running => Some(UpdateOutcome::Skipped {
                    reason: UpdateSkipReason::AppRunning,
                }),
                RunningAppState::Unknown => Some(UpdateOutcome::Failed {
                    reason: UpdateFailureReason::RunningStateUnavailable,
                }),
                RunningAppState::NotRunning => None,
            };
            if let Some(outcome) = outcome {
                return AppUpdateResult {
                    name: app.name.clone(),
                    update_source: app.update_source.clone(),
                    outcome,
                    update_identifier: app.bundle_id.clone(),
                };
            }
        }

        let (outcome, identifier) = match app.update_source {
            UpdateSource::HomebrewCask => self.update_homebrew_cask_with_options(app, opts),
            UpdateSource::MacAppStore => self.update_mac_app_store(app),
            UpdateSource::Sparkle => self.update_sparkle_app(app),
            UpdateSource::ApprovedPackage => self.update_approved_package(app, opts),
        };
        AppUpdateResult {
            name: app.name.clone(),
            update_source: app.update_source.clone(),
            outcome,
            update_identifier: identifier,
        }
    }

    /// Update all outdated apps sequentially using default options.
    pub fn update_all(&self, apps: &[UpdatableApp]) -> BatchUpdateResult {
        self.update_all_with_options(apps, &UpdateExecOptions::default())
    }

    /// Update all outdated apps sequentially with execution options.
    ///
    /// The shared cancel flag is checked *before* each app. Once
    /// flipped, every remaining entry is marked as
    /// [`UpdateOutcome::Skipped`] with reason "Cancelled by user" — the
    /// in-flight update (if any) finishes its current command.
    pub fn update_all_with_options(
        &self,
        apps: &[UpdatableApp],
        opts: &UpdateExecOptions,
    ) -> BatchUpdateResult {
        let start = Instant::now();
        let mut results = Vec::with_capacity(apps.len());
        let mut succeeded = 0_usize;
        let mut failed = 0_usize;
        let mut skipped = 0_usize;

        for app in apps {
            let cancelled = opts
                .cancel
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::SeqCst));

            let result = if cancelled {
                AppUpdateResult {
                    name: app.name.clone(),
                    update_source: app.update_source.clone(),
                    outcome: UpdateOutcome::Skipped {
                        reason: UpdateSkipReason::Cancelled,
                    },
                    update_identifier: app.bundle_id.clone(),
                }
            } else if app.availability == UpdateAvailability::OfficialHandoffRequired {
                // A batch must not open the same official UI once per
                // receipt-backed app. Preserve each item as a typed handoff
                // requirement; the user can invoke one explicit handoff.
                AppUpdateResult {
                    name: app.name.clone(),
                    update_source: app.update_source.clone(),
                    outcome: UpdateOutcome::Skipped {
                        reason: UpdateSkipReason::OfficialHandoffRequired,
                    },
                    update_identifier: app.bundle_id.clone(),
                }
            } else {
                self.update_app_with_options(app, opts)
            };

            match &result.outcome {
                UpdateOutcome::Success => succeeded += 1,
                UpdateOutcome::Failed { .. } => failed += 1,
                UpdateOutcome::Skipped { .. } => skipped += 1,
            }
            results.push(result);
        }

        BatchUpdateResult {
            results,
            succeeded,
            failed,
            skipped,
            duration_ms: start.elapsed().as_millis() as u64,
        }
    }

    /// Check whether the target app is currently running.
    ///
    pub fn target_app_running_state(&self, app: &UpdatableApp) -> RunningAppState {
        let bundle_id = app.bundle_id.trim();
        if bundle_id.is_empty() {
            return RunningAppState::Unknown;
        }
        match self.runner.run("/usr/bin/pgrep", &["-f", bundle_id]) {
            Ok(output) if output.success => RunningAppState::Running,
            Ok(output) if output.status_code == Some(1) => RunningAppState::NotRunning,
            Ok(_) | Err(_) => RunningAppState::Unknown,
        }
    }

    pub fn is_target_app_running(&self, app: &UpdatableApp) -> bool {
        self.target_app_running_state(app) == RunningAppState::Running
    }

    /// Find .app bundle in `/Applications` or `~/Applications`.
    pub(super) fn find_app_path(&self, name: &str) -> Option<PathBuf> {
        let candidates = [
            self.applications_dir.join(format!("{name}.app")),
            self.home_dir
                .join("Applications")
                .join(format!("{name}.app")),
        ];
        candidates.into_iter().find(|p| p.exists())
    }

    /// Read `CFBundleIdentifier` from an `.app` bundle's Info.plist.
    pub(super) fn read_bundle_id(&self, app_path: &Path) -> Option<String> {
        let plist = app_path.join("Contents/Info.plist");
        crate::utils::read_plist_key(&plist, "CFBundleIdentifier")
    }

    /// Read `CFBundleShortVersionString` from an `.app` bundle's Info.plist.
    pub(super) fn read_bundle_version(&self, app_path: &Path) -> Option<String> {
        let plist = app_path.join("Contents/Info.plist");
        crate::utils::read_plist_key(&plist, "CFBundleShortVersionString")
    }

    fn capture_provider_identity(
        &self,
        app_path: &Path,
        bundle_id: &str,
        current_version: Option<String>,
        target_version: Option<String>,
        minimum_os: Option<String>,
    ) -> ProviderIdentity {
        let mut identity =
            ProviderIdentity::discovered(bundle_id.to_string(), current_version, target_version);
        identity.minimum_os = minimum_os;
        let Some(path) = app_path.to_str() else {
            return identity;
        };
        let Ok(verified) = self.runner.run_with_timeout(
            "/usr/bin/codesign",
            &["--verify", "--strict", "--verbose=4", path],
            Duration::from_secs(60),
        ) else {
            return identity;
        };
        if !verified.success {
            return identity;
        }
        let Ok(output) = self.runner.run_with_timeout(
            "/usr/bin/codesign",
            &["-dvv", "-r-", path],
            Duration::from_secs(60),
        ) else {
            return identity;
        };
        if !output.success {
            return identity;
        }
        let details = output.stderr_str();
        let signed_bundle_id = details
            .lines()
            .find_map(|line| line.trim().strip_prefix("Identifier="));
        if signed_bundle_id != Some(bundle_id) {
            return identity;
        }
        identity.team_id = details
            .lines()
            .find_map(|line| line.trim().strip_prefix("TeamIdentifier="))
            .filter(|value| !value.is_empty() && *value != "not set")
            .map(str::to_string);
        identity.publisher = details
            .lines()
            .find_map(|line| line.trim().strip_prefix("Authority="))
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        identity.designated_requirement = details
            .lines()
            .find_map(|line| line.trim().strip_prefix("designated =>"))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        identity
    }

    pub(super) fn provider_identity_matches_installed(&self, app: &UpdatableApp) -> bool {
        let Ok(metadata) = std::fs::symlink_metadata(&app.path) else {
            return false;
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return false;
        }
        if self.read_bundle_id(&app.path).as_deref() != Some(&app.provider_identity.bundle_id) {
            return false;
        }
        if self.read_bundle_version(&app.path) != app.provider_identity.current_version {
            return false;
        }
        if app.provider_identity.team_id.is_none()
            || app.provider_identity.publisher.is_none()
            || app.provider_identity.designated_requirement.is_none()
        {
            return false;
        }
        let observed = self.capture_provider_identity(
            &app.path,
            &app.provider_identity.bundle_id,
            app.provider_identity.current_version.clone(),
            app.provider_identity.target_version.clone(),
            app.provider_identity.minimum_os.clone(),
        );
        observed.team_id == app.provider_identity.team_id
            && observed.publisher == app.provider_identity.publisher
            && observed.designated_requirement == app.provider_identity.designated_requirement
    }

    pub(super) fn provider_identity_matches_target(&self, app: &UpdatableApp) -> bool {
        let Some(target_version) = app.provider_identity.target_version.clone() else {
            return false;
        };
        let Ok(metadata) = std::fs::symlink_metadata(&app.path) else {
            return false;
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return false;
        }
        if self.read_bundle_id(&app.path).as_deref() != Some(&app.provider_identity.bundle_id)
            || self.read_bundle_version(&app.path).as_deref() != Some(target_version.as_str())
        {
            return false;
        }
        if app.provider_identity.team_id.is_none()
            || app.provider_identity.publisher.is_none()
            || app.provider_identity.designated_requirement.is_none()
        {
            return false;
        }
        let observed = self.capture_provider_identity(
            &app.path,
            &app.provider_identity.bundle_id,
            Some(target_version),
            app.provider_identity.target_version.clone(),
            app.provider_identity.minimum_os.clone(),
        );
        observed.team_id == app.provider_identity.team_id
            && observed.publisher == app.provider_identity.publisher
            && observed.designated_requirement == app.provider_identity.designated_requirement
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updater_reads_binary_info_plist_identity() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let app_path = temp_dir.path().join("BinaryUpdate.app");
        let contents_path = app_path.join("Contents");
        std::fs::create_dir_all(&contents_path).unwrap();
        let mut dictionary = plist::Dictionary::new();
        dictionary.insert(
            "CFBundleIdentifier".into(),
            plist::Value::String("com.example.binary-update".into()),
        );
        dictionary.insert(
            "CFBundleShortVersionString".into(),
            plist::Value::String("4.2".into()),
        );
        plist::Value::Dictionary(dictionary)
            .to_file_binary(contents_path.join("Info.plist"))
            .unwrap();

        let updater = Updater::new();
        assert_eq!(
            updater.read_bundle_id(&app_path).as_deref(),
            Some("com.example.binary-update")
        );
        assert_eq!(
            updater.read_bundle_version(&app_path).as_deref(),
            Some("4.2")
        );
    }

    #[test]
    fn test_update_source_display() {
        assert_eq!(UpdateSource::HomebrewCask.display_name(), "Homebrew Cask");
        assert_eq!(UpdateSource::MacAppStore.display_name(), "Mac App Store");
        assert_eq!(UpdateSource::Sparkle.display_name(), "Sparkle (In-App)");
    }

    #[test]
    fn test_update_source_icon() {
        assert_eq!(UpdateSource::HomebrewCask.icon(), "🍺");
        assert_eq!(UpdateSource::MacAppStore.icon(), "🏪");
        assert_eq!(UpdateSource::Sparkle.icon(), "✨");
    }

    #[test]
    fn test_update_source_display_trait() {
        assert_eq!(format!("{}", UpdateSource::HomebrewCask), "Homebrew Cask");
        assert_eq!(format!("{}", UpdateSource::MacAppStore), "Mac App Store");
        assert_eq!(format!("{}", UpdateSource::Sparkle), "Sparkle (In-App)");
    }

    #[test]
    fn test_update_outcome_display_trait() {
        assert_eq!(format!("{}", UpdateOutcome::Success), "Success");
        assert_eq!(
            format!(
                "{}",
                UpdateOutcome::Skipped {
                    reason: UpdateSkipReason::OfficialHandoffRequired
                }
            ),
            "Skipped: OfficialHandoffRequired"
        );
        assert_eq!(
            format!(
                "{}",
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::NotFound
                }
            ),
            "Failed: NotFound"
        );
    }

    #[test]
    fn test_updater_default() {
        let updater = Updater::default();
        assert_eq!(updater.applications_dir, PathBuf::from("/Applications"));
    }

    #[test]
    fn test_update_check_result_serialization() {
        let result = UpdateCheckResult {
            updatable_apps: vec![UpdatableApp {
                name: "Firefox".to_string(),
                bundle_id: "org.mozilla.firefox".to_string(),
                path: PathBuf::from("/Applications/Firefox.app"),
                current_version: Some("120.0".to_string()),
                latest_version: Some("121.0".to_string()),
                update_source: UpdateSource::HomebrewCask,
                provider_identity: ProviderIdentity::discovered(
                    "org.mozilla.firefox".into(),
                    Some("120.0".into()),
                    Some("121.0".into()),
                ),
                availability: UpdateAvailability::UpdateAvailable,
                update_label: Some("firefox".to_string()),
            }],
            total_checked: 1,
            brew_cask_outdated: 1,
            mas_outdated: 0,
            sparkle_capable: 0,
            os_update: OsUpdateStatus::Unknown,
            scan_duration_ms: 500,
        };

        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("Firefox"));
        assert!(json.contains("HomebrewCask"));
        let value = serde_json::to_value(&result.updatable_apps[0]).unwrap();
        assert_eq!(
            value["provider_identity"]["bundle_id"],
            "org.mozilla.firefox"
        );
        assert_eq!(value["provider_identity"]["current_version"], "120.0");
        assert_eq!(value["provider_identity"]["target_version"], "121.0");
        assert_eq!(value["provider_identity"]["downgrade_allowed"], false);
        assert_eq!(value["availability"], "UpdateAvailable");
    }

    #[test]
    fn update_check_keeps_os_status_separate_from_application_updates() {
        use crate::utils::command_runner::mock::MockRunner;

        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, args| program == "/usr/sbin/softwareupdate" && args == ["--list"])
            .times(1)
            .named("OS software update discovery")
            .returns_ok(
                "Software Update found the following new or updated software:\n\
                 * Label: macOS Sequoia 15.7-24G222\n\
                 \tTitle: macOS Sequoia 15.7, Version: 15.7, Size: 2400000KiB, Recommended: YES, Action: restart\n",
            );
        let updater = Updater::with_runner(mock.clone());

        let result = updater.check_updates(false, false, false);
        let value = serde_json::to_value(&result).unwrap();

        assert!(result.updatable_apps.is_empty());
        assert_eq!(value["os_update"]["availability"], "Available");
        assert_eq!(value["os_update"]["version"], "15.7");
        assert_eq!(value["os_update"]["requires_restart"], true);
        mock.verify_all_consumed();
    }

    #[test]
    fn test_update_outcome_serialization() {
        let outcomes = vec![
            UpdateOutcome::Success,
            UpdateOutcome::Skipped {
                reason: UpdateSkipReason::OfficialHandoffRequired,
            },
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::NotFound,
            },
        ];
        for outcome in &outcomes {
            let json = serde_json::to_string(outcome).unwrap();
            assert!(!json.is_empty());
        }
    }

    #[test]
    fn update_outcomes_are_typed_and_redacted() {
        let handoff = UpdateOutcome::Skipped {
            reason: UpdateSkipReason::OfficialHandoffRequired,
        };
        let failed = UpdateOutcome::Failed {
            reason: UpdateFailureReason::ProviderUnavailable,
        };

        assert_eq!(
            serde_json::to_value(handoff).unwrap(),
            serde_json::json!({"Skipped":{"reason":"OfficialHandoffRequired"}})
        );
        assert_eq!(
            serde_json::to_value(failed).unwrap(),
            serde_json::json!({"Failed":{"reason":"ProviderUnavailable"}})
        );
    }

    #[test]
    fn approved_package_dispatch_is_not_an_unsupported_placeholder() {
        let updater = Updater::with_runner(Arc::new(
            crate::utils::command_runner::mock::MockRunner::new(),
        ));
        let app = UpdatableApp {
            name: "Fixture".into(),
            bundle_id: "com.emerald.fixture.approved-package".into(),
            path: PathBuf::from("/Applications/Fixture.app"),
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: UpdateSource::ApprovedPackage,
            provider_identity: ProviderIdentity {
                bundle_id: "com.emerald.fixture.approved-package".into(),
                team_id: Some("EMERALDFIX".into()),
                publisher: Some("Emerald Deterministic Fixture".into()),
                designated_requirement: Some(
                    "identifier \"com.emerald.fixture.approved-package\" and anchor apple generic and certificate leaf[subject.OU] = EMERALDFIX".into(),
                ),
                current_version: Some("1.0".into()),
                target_version: Some("2.0".into()),
                minimum_os: Some("14.0".into()),
                downgrade_allowed: false,
            },
            availability: UpdateAvailability::UpdateAvailable,
            update_label: None,
        };

        let result = updater.update_app_with_options(
            &app,
            &UpdateExecOptions {
                skip_if_running: false,
                cancel: None,
            },
        );

        assert_eq!(
            result.outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::InvalidProviderAuthority
            }
        );
    }

    #[test]
    fn batch_does_not_repeat_official_app_store_handoffs_as_updates() {
        let updater = Updater::with_runner(Arc::new(
            crate::utils::command_runner::mock::MockRunner::new(),
        ));
        let apps = ["Pages", "Keynote"].map(|name| UpdatableApp {
            name: name.into(),
            bundle_id: format!("com.apple.iWork.{name}"),
            path: PathBuf::from(format!("/Applications/{name}.app")),
            current_version: Some("14.0".into()),
            latest_version: None,
            update_source: UpdateSource::MacAppStore,
            provider_identity: ProviderIdentity::discovered(
                format!("com.apple.iWork.{name}"),
                Some("14.0".into()),
                None,
            ),
            availability: UpdateAvailability::OfficialHandoffRequired,
            update_label: None,
        });

        let result = updater.update_all(&apps);

        assert_eq!(result.succeeded, 0);
        assert_eq!(result.failed, 0);
        assert_eq!(result.skipped, 2);
        assert!(result.results.iter().all(|result| {
            result.outcome
                == (UpdateOutcome::Skipped {
                    reason: UpdateSkipReason::OfficialHandoffRequired,
                })
        }));
    }

    #[test]
    fn provider_identity_revalidation_fails_when_installed_object_is_missing() {
        let updater = Updater::with_runner(Arc::new(
            crate::utils::command_runner::mock::MockRunner::new(),
        ));
        let app = UpdatableApp {
            name: "Missing".into(),
            bundle_id: "com.example.missing".into(),
            path: PathBuf::from("/Applications/EmeraldDefinitelyMissingFixture.app"),
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: UpdateSource::HomebrewCask,
            provider_identity: ProviderIdentity::discovered(
                "com.example.missing".into(),
                Some("1.0".into()),
                Some("2.0".into()),
            ),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("missing".into()),
        };

        assert!(!updater.provider_identity_matches_installed(&app));
    }

    #[test]
    fn provider_identity_requires_strict_verification_and_designated_requirement() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("Verified.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleIdentifier</key><string>com.example.verified</string>\
             <key>CFBundleShortVersionString</key><string>1.0</string></dict></plist>",
        )
        .unwrap();
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, args| {
            program == "/usr/bin/codesign"
                && args.starts_with(&["--verify", "--strict", "--verbose=4"])
        })
        .times(1)
        .returns_ok("");
        mock.expect(|program, args| {
            program == "/usr/bin/codesign" && args.starts_with(&["-dvv", "-r-"])
        })
        .times(1)
        .returns(|_, _| {
            Ok(CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: Vec::new(),
                stderr: b"Identifier=com.example.verified\n\
                    TeamIdentifier=TEAM123\n\
                    Authority=Developer ID Application: Verified Publisher\n\
                    designated => identifier \"com.example.verified\" and anchor apple generic and certificate leaf[subject.OU] = TEAM123\n"
                    .to_vec(),
            })
        });
        let updater = Updater::with_runner(mock.clone());

        let identity = updater.capture_provider_identity(
            &app,
            "com.example.verified",
            Some("1.0".into()),
            Some("2.0".into()),
            Some("14.0".into()),
        );

        assert_eq!(identity.team_id.as_deref(), Some("TEAM123"));
        assert_eq!(
            identity.designated_requirement.as_deref(),
            Some(
                "identifier \"com.example.verified\" and anchor apple generic and certificate leaf[subject.OU] = TEAM123"
            )
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn provider_identity_rejects_display_metadata_when_strict_verification_fails() {
        use crate::utils::command_runner::mock::MockRunner;

        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("Invalid.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, args| {
            program == "/usr/bin/codesign"
                && args.starts_with(&["--verify", "--strict", "--verbose=4"])
        })
        .times(1)
        .returns(|_, _| Err(std::io::Error::other("strict verification failed")));
        let updater = Updater::with_runner(mock.clone());

        let identity = updater.capture_provider_identity(
            &app,
            "com.example.invalid",
            Some("1.0".into()),
            Some("2.0".into()),
            None,
        );

        assert!(identity.team_id.is_none());
        assert!(identity.publisher.is_none());
        assert!(identity.designated_requirement.is_none());
        mock.verify_all_consumed();
    }

    #[test]
    fn test_app_update_result_fields() {
        let result = AppUpdateResult {
            name: "Firefox".to_string(),
            update_source: UpdateSource::HomebrewCask,
            outcome: UpdateOutcome::Success,
            update_identifier: "firefox".to_string(),
        };
        assert_eq!(result.name, "Firefox");
        assert_eq!(result.update_identifier, "firefox");

        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("Success"));
    }

    #[test]
    fn test_batch_update_result_serialization() {
        let batch = BatchUpdateResult {
            results: vec![
                AppUpdateResult {
                    name: "Firefox".to_string(),
                    update_source: UpdateSource::HomebrewCask,
                    outcome: UpdateOutcome::Success,
                    update_identifier: "firefox".to_string(),
                },
                AppUpdateResult {
                    name: "Slack".to_string(),
                    update_source: UpdateSource::Sparkle,
                    outcome: UpdateOutcome::Skipped {
                        reason: UpdateSkipReason::OpenedForSelfUpdate,
                    },
                    update_identifier: "com.tinyspeck.slackmacgap".to_string(),
                },
            ],
            succeeded: 1,
            failed: 0,
            skipped: 1,
            duration_ms: 1200,
        };

        let json = serde_json::to_string_pretty(&batch).unwrap();
        assert!(json.contains("Firefox"));
        assert!(json.contains("Slack"));
        assert!(json.contains("Skipped"));
    }

    #[test]
    fn test_update_all_empty() {
        let updater = Updater::new();
        let batch = updater.update_all(&[]);
        assert_eq!(batch.succeeded, 0);
        assert_eq!(batch.failed, 0);
        assert_eq!(batch.skipped, 0);
        assert!(batch.results.is_empty());
    }

    #[test]
    fn test_update_exec_options_default() {
        let opts = UpdateExecOptions::default();
        assert!(opts.skip_if_running);
        assert!(opts.cancel.is_none());
    }

    #[test]
    fn test_is_target_app_running_empty_bundle_id() {
        // Empty bundle id must short-circuit to false regardless of host state.
        let app = UpdatableApp {
            name: "Unknown".to_string(),
            bundle_id: String::new(),
            path: PathBuf::from("/Applications/Unknown.app"),
            current_version: None,
            latest_version: None,
            update_source: UpdateSource::Sparkle,
            provider_identity: ProviderIdentity::discovered(String::new(), None, None),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: None,
        };
        let updater = Updater::new();
        assert!(!updater.is_target_app_running(&app));
    }

    #[test]
    fn test_is_target_app_running_bogus_bundle_id() {
        // A bundle id no process will match should return false, not panic.
        let app = UpdatableApp {
            name: "Nonexistent".to_string(),
            bundle_id: "com.emerald.test.definitely-not-running-9f3d8a".to_string(),
            path: PathBuf::from("/Applications/NoSuchApp.app"),
            current_version: None,
            latest_version: None,
            update_source: UpdateSource::HomebrewCask,
            provider_identity: ProviderIdentity::discovered(
                "com.emerald.test.definitely-not-running-9f3d8a".into(),
                None,
                None,
            ),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("definitely-not-running".to_string()),
        };
        let updater = Updater::new();
        assert!(!updater.is_target_app_running(&app));
    }

    #[test]
    fn test_is_target_app_running_via_mock_runner() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        let app = UpdatableApp {
            name: "MockedApp".to_string(),
            bundle_id: "com.example.mockedapp".to_string(),
            path: PathBuf::from("/Applications/Mocked.app"),
            current_version: None,
            latest_version: None,
            update_source: UpdateSource::HomebrewCask,
            provider_identity: ProviderIdentity::discovered(
                "com.example.mockedapp".into(),
                None,
                None,
            ),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: None,
        };

        // pgrep success (exit 0) → app is running.
        let hit = MockRunner::new();
        hit.expect(|prog, args| {
            prog == "/usr/bin/pgrep" && args == ["-f", "com.example.mockedapp"]
        })
        .times(1)
        .returns(|_, _| {
            Ok(CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        });
        let updater = Updater::with_runner(std::sync::Arc::new(hit));
        assert!(updater.is_target_app_running(&app));

        // pgrep miss (exit 1) → app is not running.
        let miss = MockRunner::new();
        miss.expect(|prog, _| prog == "/usr/bin/pgrep")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            });
        let updater = Updater::with_runner(std::sync::Arc::new(miss));
        assert!(!updater.is_target_app_running(&app));
    }

    #[test]
    fn running_probe_failure_is_typed_and_blocks_execution() {
        use crate::utils::command_runner::mock::MockRunner;

        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, args| {
            program == "/usr/bin/pgrep" && args == ["-f", "com.example.fixture"]
        })
        .times(1)
        .returns(|_, _| Err(std::io::Error::other("private process error")));
        let updater = Updater::with_runner(mock.clone());
        let app = UpdatableApp {
            name: "Fixture".into(),
            bundle_id: "com.example.fixture".into(),
            path: PathBuf::from("/Applications/Fixture.app"),
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: UpdateSource::HomebrewCask,
            provider_identity: ProviderIdentity::discovered(
                "com.example.fixture".into(),
                Some("1.0".into()),
                Some("2.0".into()),
            ),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("fixture".into()),
        };

        let result = updater.update_app(&app);

        assert_eq!(
            result.outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::RunningStateUnavailable
            }
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn test_update_all_with_options_honors_cancel_flag() {
        // Pre-set the cancel flag so the first iteration skips immediately;
        // no real update command must be executed.
        let updater = Updater::new();
        let cancel = Arc::new(AtomicBool::new(true));
        let opts = UpdateExecOptions {
            skip_if_running: false,
            cancel: Some(cancel.clone()),
        };

        let apps = vec![
            UpdatableApp {
                name: "FakeA".to_string(),
                bundle_id: "com.emerald.test.fake.a".to_string(),
                path: PathBuf::from("/Applications/FakeA.app"),
                current_version: Some("1.0".to_string()),
                latest_version: Some("1.1".to_string()),
                update_source: UpdateSource::HomebrewCask,
                provider_identity: ProviderIdentity::discovered(
                    "com.emerald.test.fake.a".into(),
                    Some("1.0".into()),
                    Some("1.1".into()),
                ),
                availability: UpdateAvailability::UpdateAvailable,
                update_label: Some("fake-a".to_string()),
            },
            UpdatableApp {
                name: "FakeB".to_string(),
                bundle_id: "com.emerald.test.fake.b".to_string(),
                path: PathBuf::from("/Applications/FakeB.app"),
                current_version: Some("2.0".to_string()),
                latest_version: Some("2.1".to_string()),
                update_source: UpdateSource::Sparkle,
                provider_identity: ProviderIdentity::discovered(
                    "com.emerald.test.fake.b".into(),
                    Some("2.0".into()),
                    Some("2.1".into()),
                ),
                availability: UpdateAvailability::UpdateAvailable,
                update_label: None,
            },
        ];

        let batch = updater.update_all_with_options(&apps, &opts);
        assert_eq!(batch.results.len(), 2);
        assert_eq!(batch.skipped, 2);
        assert_eq!(batch.succeeded, 0);
        assert_eq!(batch.failed, 0);
        for r in &batch.results {
            match &r.outcome {
                UpdateOutcome::Skipped { reason } => {
                    assert_eq!(reason, &UpdateSkipReason::Cancelled);
                }
                other => panic!("expected Skipped, got {other:?}"),
            }
        }
    }

    #[test]
    fn test_update_all_with_options_empty_no_cancel_probe() {
        // An empty batch must succeed even with a pre-cancelled flag (no iterations).
        let updater = Updater::new();
        let opts = UpdateExecOptions {
            skip_if_running: false,
            cancel: Some(Arc::new(AtomicBool::new(true))),
        };
        let batch = updater.update_all_with_options(&[], &opts);
        assert!(batch.results.is_empty());
        assert_eq!(batch.skipped, 0);
    }

    #[test]
    fn test_update_app_skip_if_running_uses_bogus_bundle_id_path() {
        // With a clearly bogus bundle id, skip_if_running=true must NOT
        // short-circuit (nothing is running), so the call falls through to
        // the real per-source executor. For Sparkle that produces Failed
        // because the app path doesn't exist.
        let updater = Updater::new();
        let opts = UpdateExecOptions {
            skip_if_running: true,
            cancel: None,
        };
        let app = UpdatableApp {
            name: "NoSuch".to_string(),
            bundle_id: "com.emerald.test.no-such-app-9f3d8a".to_string(),
            path: PathBuf::from("/Applications/NoSuchEmeraldFake.app"),
            current_version: Some("1.0".to_string()),
            latest_version: Some("2.0".to_string()),
            update_source: UpdateSource::Sparkle,
            provider_identity: ProviderIdentity::discovered(
                "com.emerald.test.no-such-app-9f3d8a".into(),
                Some("1.0".into()),
                Some("2.0".into()),
            ),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: None,
        };
        let result = updater.update_app_with_options(&app, &opts);
        // Path doesn't exist → Sparkle path returns Failed. We assert we
        // didn't short-circuit with a "is currently running" Skipped.
        assert_ne!(
            result.outcome,
            UpdateOutcome::Skipped {
                reason: UpdateSkipReason::AppRunning
            }
        );
    }

    #[test]
    fn test_extract_plist_value_smoke() {
        // Smoke-test the shared plist helper used by read_bundle_id / sparkle.
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.example.app</string>
    <key>CFBundleShortVersionString</key>
    <string>1.2.3</string>
    <key>SUFeedURL</key>
    <string>https://example.com/appcast.xml</string>
</dict>
</plist>"#;

        assert_eq!(
            crate::utils::extract_plist_value(plist, "CFBundleIdentifier"),
            Some("com.example.app".to_string())
        );
        assert_eq!(
            crate::utils::extract_plist_value(plist, "CFBundleShortVersionString"),
            Some("1.2.3".to_string())
        );
        assert_eq!(
            crate::utils::extract_plist_value(plist, "SUFeedURL"),
            Some("https://example.com/appcast.xml".to_string())
        );
        assert_eq!(
            crate::utils::extract_plist_value(plist, "NonExistent"),
            None
        );
    }
}
