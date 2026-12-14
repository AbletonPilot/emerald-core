//! FFI data record types
//!
//! All `#[uniffi::Record]` structs exposed to Swift/Kotlin.
//! These are plain data carriers with no business logic.

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMailScanScope {
    Library,
    Downloads,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMailLocationState {
    Pending,
    Scanned,
    Missing,
    Unavailable,
    Partial,
    Cancelled,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiMailLocationStatus {
    pub source_id: String,
    pub relative_path: String,
    pub state: FfiMailLocationState,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSelectedMailItem {
    pub candidate_id: String,
    pub display_name: String,
    pub location_label: String,
    pub source_id: String,
    pub size: u64,
    pub modified_at_unix: Option<i64>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSelectedMailReview {
    pub review_id: String,
    pub items: Vec<FfiSelectedMailItem>,
    pub total_size: u64,
    pub coverage: FfiStorageCoverage,
    pub cleanup_available: bool,
    pub locations: Vec<FfiMailLocationStatus>,
    /// Copies left out because the user excluded them; not counted above.
    #[uniffi(default = 0)]
    pub excluded_count: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSelectedDevJunkItem {
    pub candidate_id: String,
    pub display_name: String,
    pub location_label: String,
    pub size: u64,
    pub category_id: String,
    /// Files inside everything this item cleans (display only).
    #[uniffi(default = 0)]
    pub file_count: u64,
    /// Items in the folder left in place: locks or journals, links, hard-linked files, or a
    /// folder too large to delete at once.
    #[uniffi(default = 0)]
    pub kept_count: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSelectedDevJunkReview {
    pub review_id: String,
    pub items: Vec<FfiSelectedDevJunkItem>,
    pub total_size: u64,
    pub coverage: FfiStorageCoverage,
    pub cleanup_available: bool,
}

/// Where an item Emerald moved to the Trash is now, as last checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTrashRecordStatus {
    /// The same item is still at its recorded Trash location.
    InTrash,
    /// Nothing is at the recorded Trash location (emptied or moved).
    NotInTrash,
    /// Something else now has that name in the Trash.
    DifferentItem,
    /// macOS does not let Emerald look at the Trash location.
    NotReachable,
    /// Emerald already put it back.
    Restored,
}

/// One item Emerald itself moved to the Trash, with the location the Trash gave it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiTrashRecord {
    pub id: String,
    pub original_path: String,
    pub trash_path: String,
    pub moved_at: u64,
    pub is_directory: bool,
    pub logical_size: u64,
    pub status: FfiTrashRecordStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiTrashRestoreOutcome {
    Restored,
    NotInTrash,
    DifferentItem,
    /// Something now exists at the original place; nothing is overwritten.
    OriginalOccupied,
    /// The chosen folder permission does not cover the original place, or a link is in the way.
    OutsideFolder,
    /// macOS does not let Emerald move items out of the Trash.
    NotReachable,
    Failed,
}

/// An object a cleanup left in its private stage for the user to put back.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCleanupRecovery {
    pub id: String,
    pub original_path: String,
    pub recovery_path: String,
    pub recorded_at: u64,
}

/// Why a requested project folder was not admitted to a review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDevProjectRefusal {
    /// Not a catalogued build folder of the project it sits in, or not inside the chosen folder.
    NotAllowed,
    /// Holds Terraform state, secrets or a repository.
    Protected,
    /// A git lock is held on the project.
    InUse,
    /// Missing, linked, or no longer a real folder.
    Changed,
    /// Too many entries to verify before moving.
    TooLarge,
    /// Its state could not be read, so it is not offered.
    Unverifiable,
}

/// One entry per requested folder, in request order.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDevProjectEntry {
    pub candidate_id: Option<String>,
    pub logical_size: u64,
    pub refusal: Option<FfiDevProjectRefusal>,
    /// Within the bound of deleting at once; a larger folder goes to the Trash even when it is
    /// confirmed for deletion.
    pub deletes_at_once: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDevProjectReview {
    pub review_id: String,
    pub entries: Vec<FfiDevProjectEntry>,
    pub cleanup_available: bool,
}

// ─────────────────────────────────────────────
// Core scan / cleanup records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiFileInfo {
    pub path: String,
    pub size: u64,
    pub category: String,
    pub is_safe_to_delete: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiScanResult {
    pub junk_files: Vec<FfiFileInfo>,
    pub large_files: Vec<FfiFileInfo>,
    pub total_recoverable_space: u64,
    pub scan_duration_secs: f64,
}

/// Closed App Store categories for the user-authorized System Junk review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSystemJunkCategory {
    UserCache,
    UserLog,
}

/// One redacted cleanup candidate. The filesystem path remains Rust-owned.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSystemJunkItem {
    pub candidate_id: String,
    pub display_name: String,
    pub location_label: String,
    pub size: u64,
    pub category: FfiSystemJunkCategory,
    pub default_selected: bool,
    /// The folder directly under Caches or Logs that holds the item (usually a bundle
    /// ID); empty when the item sits directly in Caches or Logs.
    #[uniffi(default = "")]
    pub owner_folder: String,
    /// Where the item sits, relative to the chosen Library folder (display only).
    #[uniffi(default = "")]
    pub relative_location: String,
    /// Files inside everything this item cleans (display only).
    #[uniffi(default = 0)]
    pub file_count: u64,
    /// Items in the folder left in place: app state, links, special files, or a folder too
    /// large to delete at once.
    #[uniffi(default = 0)]
    pub kept_count: u64,
}

/// Permission- and coverage-aware review of a selected Library directory.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSystemJunkReview {
    pub items: Vec<FfiSystemJunkItem>,
    pub total_size: u64,
    pub coverage: FfiStorageCoverage,
    pub cleanup_available: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCleanupOptions {
    pub use_trash: bool,
    pub secure_delete: bool,
    pub force: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeletionMode {
    PermanentDelete,
    Trash,
    SecureDelete,
    Quarantine,
    PlatformManaged,
    Transform,
}

impl From<crate::cleaner::DeletionMode> for FfiDeletionMode {
    fn from(mode: crate::cleaner::DeletionMode) -> Self {
        match mode {
            crate::cleaner::DeletionMode::PermanentDelete => Self::PermanentDelete,
            crate::cleaner::DeletionMode::Trash => Self::Trash,
            crate::cleaner::DeletionMode::SecureDelete => Self::SecureDelete,
            crate::cleaner::DeletionMode::Quarantine => Self::Quarantine,
            crate::cleaner::DeletionMode::PlatformManaged => Self::PlatformManaged,
            crate::cleaner::DeletionMode::Transform => Self::Transform,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDeletionPolicy {
    pub default_mode: FfiDeletionMode,
    pub allowed_modes: Vec<FfiDeletionMode>,
    pub requires_explicit_selection: bool,
    pub requires_destructive_confirmation: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCleanupResult {
    pub files_deleted: u64,
    pub planned_files: u64,
    pub is_dry_run: bool,
    pub bytes_freed: u64,
    pub logical_bytes_removed: u64,
    pub available_capacity_delta: u64,
    pub available_capacity_measured: bool,
    pub bytes_ready_to_reclaim: u64,
    pub mode: FfiDeletionMode,
    pub errors: Vec<String>,
    pub duration_secs: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSystemJunkCleanupTerminal {
    Completed,
    Cancelled,
    Partial,
    RecoveryRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSystemJunkCleanupFailureReason {
    InsufficientSpace,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSystemJunkCleanupResult {
    pub summary: FfiCleanupResult,
    pub terminal: FfiSystemJunkCleanupTerminal,
    pub failed_files: Option<u64>,
    pub not_attempted_files: Option<u64>,
    pub failure_reason: Option<FfiSystemJunkCleanupFailureReason>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSystemInfo {
    pub cpu_usage: f32,
    pub cpu_count: u32,
    pub memory_total: u64,
    pub memory_used: u64,
    pub memory_available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub disk_total: u64,
    pub disk_used: u64,
    pub disk_available: u64,
    pub battery_percentage: Option<f32>,
    pub battery_charging: Option<bool>,
    pub uptime_seconds: u64,
    pub os_name: String,
    pub os_version: String,
    pub hostname: String,
}

impl TryFrom<crate::models::SystemInfo> for FfiSystemInfo {
    type Error = super::EmeraldError;

    fn try_from(info: crate::models::SystemInfo) -> Result<Self, Self::Error> {
        // A failed native sample has no physical total. Never publish that as
        // zero free RAM (or retain the last successful sample as if it were live).
        // Valid zero headroom has a positive total and is intentionally allowed.
        if info.memory_total == 0
            || info.memory_used > info.memory_total
            || info.memory_available > info.memory_total
        {
            return Err(super::EmeraldError::InternalError {
                msg: "System memory measurement unavailable".into(),
            });
        }
        Ok(Self {
            cpu_usage: info.cpu_usage,
            cpu_count: info.cpu_count,
            memory_total: info.memory_total,
            memory_used: info.memory_used,
            memory_available: info.memory_available,
            swap_total: info.swap_total,
            swap_used: info.swap_used,
            disk_total: info.disk_total,
            disk_used: info.disk_used,
            disk_available: info.disk_available,
            battery_percentage: info.battery_percentage,
            battery_charging: info.battery_charging,
            uptime_seconds: info.uptime_seconds,
            os_name: info.os_name,
            os_version: info.os_version,
            hostname: info.hostname,
        })
    }
}

#[cfg(test)]
mod system_memory_boundary_tests {
    use super::*;

    #[test]
    fn missing_memory_sample_is_an_error_not_a_successful_zero() {
        let info = crate::models::SystemInfo::default();
        assert!(matches!(
            FfiSystemInfo::try_from(info),
            Err(super::super::EmeraldError::InternalError { .. })
        ));
    }

    #[test]
    fn inconsistent_memory_sample_is_not_published() {
        for (used, available) in [(101, 0), (0, 101)] {
            let info = crate::models::SystemInfo {
                memory_total: 100,
                memory_used: used,
                memory_available: available,
                ..Default::default()
            };
            assert!(FfiSystemInfo::try_from(info).is_err());
        }
    }

    #[test]
    fn true_zero_and_valid_headroom_cross_ffi_unchanged() {
        for (used, available) in [(100, 0), (78, 22)] {
            let info = crate::models::SystemInfo {
                memory_total: 100,
                memory_used: used,
                memory_available: available,
                ..Default::default()
            };
            let ffi = FfiSystemInfo::try_from(info).unwrap();
            assert_eq!(
                (ffi.memory_total, ffi.memory_used, ffi.memory_available),
                (100, used, available)
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreatType {
    Adware,
    Malware,
    PotentiallyUnwantedApplication,
    Trojan,
    Ransomware,
    BrowserHijacker,
    SuspiciousAgent,
    Cryptominer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDetectionSignal {
    Yara,
    Gatekeeper,
    BehavioralHeuristic,
    Xprotect,
    EmeraldSignature,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreatReason {
    ContentSignatureMatch,
    PlatformTrustRejection,
    BehavioralRiskMatch,
    PlatformDefinitionMatch,
    DefinitionMatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreatConfidence {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiThreatInfo {
    /// Opaque, scan-scoped remediation capability handle.
    pub finding_id: String,
    /// Non-identifying presentation label; never a filename or path.
    pub safe_label: String,
    pub threat_family: String,
    pub threat_type: FfiThreatType,
    pub signal: FfiDetectionSignal,
    pub definition_version: String,
    pub reason: FfiThreatReason,
    pub confidence: FfiThreatConfidence,
    pub remediation_available: bool,
    /// The user excluded this item: the detection is shown, quarantine is not offered.
    #[uniffi(default = false)]
    pub excluded: bool,
}

#[derive(Clone, uniffi::Record)]
pub struct FfiProtectionItemDisplay {
    pub item_id: String,
    pub file_name: String,
    pub original_parent_path: String,
}

impl std::fmt::Debug for FfiProtectionItemDisplay {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FfiProtectionItemDisplay")
            .field("item_id", &"[REDACTED]")
            .field("file_name", &"[REDACTED]")
            .field("original_parent_path", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiProtectionStatus {
    Clean,
    ThreatsFound,
    Incomplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiScanTerminal {
    Completed,
    Partial,
    Cancelled,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiScanIssueReason {
    FileTooLarge,
    TotalBytesExceeded,
    EntryBudgetExceeded,
    DeadlineExceeded,
    ArchiveDepthExceeded,
    ArchiveEntryBudgetExceeded,
    ArchiveInspectionUnsupported,
    EncryptedArchiveUnsupported,
    PermissionDenied,
    InputUnavailable,
    IdentityChanged,
    CandidatePathBytesExceeded,
    FindingLimitExceeded,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiProtectionResult {
    pub threats: Vec<FfiThreatInfo>,
    pub files_scanned: u64,
    pub directories_scanned: u64,
    pub scan_duration_secs: f64,
    pub status: FfiProtectionStatus,
    pub terminal: FfiScanTerminal,
    pub issue_reasons: Vec<FfiScanIssueReason>,
}

/// Short-lived Rust authority for one folder whose security scope is held by
/// the trusted Swift bridge. The filesystem path and identity never cross the
/// public boundary.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSelectedRootAuthority {
    pub authority_id: String,
    pub safe_label: String,
    pub is_read_only: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSpeedDiagnosis {
    pub recommendations: Vec<FfiSpeedRecommendation>,
    pub overall_score: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSpeedRecommendation {
    pub title: String,
    pub description: String,
    pub priority: String,
    pub action: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiStartupItem {
    pub name: String,
    pub path: String,
    pub item_type: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiTip {
    pub category: String,
    pub title: String,
    pub description: String,
    pub priority: String,
    pub action: Option<String>,
}

/// Tips report for the GUI: the prioritized recommendations plus the overall
/// system health score (0–100, higher is better) the Tips panel renders as a
/// hero gauge. Mirrors `tips::TipsReport` minus the raw `SystemSnapshot`,
/// which the UI does not surface.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiTipsReport {
    pub tips: Vec<FfiTip>,
    pub health_score: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiInstalledApp {
    /// Opaque, one-shot ID bound to this exact inventory object.
    pub inventory_id: String,
    pub name: String,
    pub bundle_id: String,
    pub path: String,
    pub version: String,
    pub size: u64,
    pub is_app_store: bool,
    /// The user excluded this app: listed, never offered for removal.
    #[uniffi(default = false)]
    pub excluded: bool,
}

/// Coverage only; never an app-removal or cleanup authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationInventoryStatus {
    CompleteWithinKnownRoots,
    Partial,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationInventoryRoot {
    Applications,
    UserApplications,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationInventoryRootState {
    Enumerated,
    Missing,
    PermissionRequired,
    Inaccessible,
    Partial,
    Changed,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiApplicationInventoryCoverage {
    pub root: FfiApplicationInventoryRoot,
    pub state: FfiApplicationInventoryRootState,
}

/// Read-only evidence, never global removal proof or cleanup eligibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationOwnerPresence {
    Present,
    MovedWithinKnownRoots,
    ChangedOrReinstalled,
    DuplicateBundleIdentifier,
    Unavailable,
    NotFoundInKnownRoots,
    /// Loaded historical metadata not matched to the exact current bundle.
    RestoredUnverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationOwnerHistoryState {
    SessionOnly,
    Saved,
    Unavailable,
    InvalidStore,
    UnsupportedVersion,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiApplicationOwnerObservation {
    /// Independent opaque observation ID. Not a live inventory ID or authority.
    pub owner_id: String,
    pub name: String,
    pub bundle_id: String,
    pub presence: FfiApplicationOwnerPresence,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiApplicationInventoryResult {
    pub apps: Vec<FfiInstalledApp>,
    pub status: FfiApplicationInventoryStatus,
    /// Top-level /Applications and user Applications only, not all volumes or
    /// LaunchServices. No raw root paths; Missing does not prove app removal.
    pub coverage: Vec<FfiApplicationInventoryCoverage>,
    /// At most 1,024 bundle-metadata observations, revalidated after restoration.
    /// No raw paths, grants, signing claims or targets.
    pub owners: Vec<FfiApplicationOwnerObservation>,
    pub owner_history_state: FfiApplicationOwnerHistoryState,
}

/// Read-only classification of an installed app for the uninstaller's
/// Vendor / Unused / Unsigned filters. Keyed by `bundle_id` so the GUI joins
/// it against the existing `list_installed_apps()` result without a parallel
/// refactor of [`FfiInstalledApp`].
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiAppClassification {
    pub bundle_id: String,
    /// Vendor display name, or empty when it can't be resolved.
    pub vendor: String,
    /// `"trusted" | "ad_hoc" | "unsigned" | "unknown"`.
    pub signature: String,
    /// `true` when the signature is ad-hoc or absent (the "Unsigned" filter set).
    pub is_untrusted: bool,
    /// Days since last opened; `None` when never opened / no Spotlight record.
    pub days_since_used: Option<u64>,
    /// `true` when not opened in over the Smart Care unused-threshold window.
    pub is_unused: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiTrashBin {
    pub path: String,
    pub size: u64,
    pub file_count: u64,
}

// ─────────────────────────────────────────────
// Privacy records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiBrowserData {
    pub browser_name: String,
    pub total_size: u64,
    pub is_installed: bool,
    pub data_paths: Vec<String>,
    pub human_readable_size: String,
}

/// Typed privacy-clean outcome — the GUI pattern-matches on
/// [`FfiPrivacyCleanResult::status`] to decide whether to show the
/// Quit-and-retry confirmation dialog or a regular error toast.
///
/// Unit variants (no associated data) to stay in sync with the rest of
/// this crate's uniffi::Enum usage; the human-readable reason travels
/// in [`FfiPrivacyCleanResult::status_reason`].
#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum FfiPrivacyCleanStatus {
    /// Clean completed — inspect `errors` for per-file failures.
    Cleaned,
    /// Browser was running and caller did not opt into `quit_if_running`.
    BlockedByRunning,
    /// Browser was running, graceful quit was attempted, but the process
    /// did not exit within the wait budget (or osascript itself failed).
    QuitFailed,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiPrivacyCleanResult {
    pub browser_name: String,
    pub paths_deleted: u64,
    pub bytes_freed: u64,
    pub errors: Vec<String>,
    pub is_success: bool,
    pub status: FfiPrivacyCleanStatus,
    /// Human-readable explanation when `status != Cleaned` (e.g. the
    /// browser name that blocked, or why quit failed). `None` when the
    /// clean ran.
    pub status_reason: Option<String>,
}

/// Options for [`FfiEmeraldEngine::clean_browser_with_options`]. Mirrors
/// [`crate::privacy::PrivacyCleanOptions`].
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct FfiPrivacyCleanOptions {
    /// When `true`, quit the target browser via osascript before cleaning.
    pub quit_if_running: bool,
    /// Poll budget (milliseconds) for the browser to actually exit after
    /// quit is requested. Exceeding this yields `QuitFailed`.
    pub wait_after_quit_ms: u64,
}

// ─────────────────────────────────────────────
// Cloud records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCloudProvider {
    pub name: String,
    pub root_path: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCloudFile {
    pub path: String,
    pub size: u64,
    pub provider: String,
    pub is_evictable: bool,
    pub sync_state: String,
    pub age_days: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCloudProviderSummary {
    pub provider: String,
    pub root_path: String,
    pub total_files: u64,
    pub total_size: u64,
    pub evictable_files: u64,
    pub evictable_size: u64,
    pub large_files: Vec<FfiCloudFile>,
    pub old_files: Vec<FfiCloudFile>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCloudScanResult {
    pub providers: Vec<FfiCloudProviderSummary>,
    pub total_cloud_size: u64,
    pub total_evictable_size: u64,
    pub total_large_files: u64,
    pub total_old_files: u64,
    pub scan_duration_ms: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCloudEvictResult {
    pub files_evicted: u64,
    pub bytes_freed: u64,
    pub errors: Vec<String>,
    pub duration_ms: u64,
}

// ─────────────────────────────────────────────
// Extensions records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiExtensionInfo {
    pub name: String,
    pub bundle_id: String,
    pub version: String,
    pub category: String,
    pub path: String,
    pub size: u64,
    pub is_system: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiExtensionsScanResult {
    pub extensions: Vec<FfiExtensionInfo>,
    pub total_count: u64,
    pub total_size: u64,
    pub category_counts: Vec<FfiCategoryCount>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCategoryCount {
    pub category: String,
    pub count: u64,
}

// ─────────────────────────────────────────────
// Updater records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiUpdatableApp {
    pub name: String,
    pub bundle_id: String,
    pub path: String,
    pub current_version: String,
    pub latest_version: String,
    pub update_source: String,
    pub availability: FfiUpdateAvailability,
    /// True only for a fresh discovery-backed one-shot execution capability.
    pub execution_ready: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiUpdateAvailability {
    UpdateAvailable,
    OfficialHandoffRequired,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiUpdateCheckResult {
    pub updatable_apps: Vec<FfiUpdatableApp>,
    pub total_checked: u64,
    pub brew_cask_outdated: u64,
    pub mas_outdated: u64,
    pub sparkle_capable: u64,
    pub os_update_status: FfiOsUpdateStatus,
    pub os_update_version: String,
    pub os_update_requires_restart: bool,
    pub scan_duration_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOsUpdateStatus {
    Unknown,
    None,
    Available,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiAppUpdateResult {
    /// Exact opaque reviewed ID consumed for this item (empty for OS handoff).
    pub update_id: String,
    pub name: String,
    pub update_source: String,
    pub terminal: FfiUpdateTerminal,
    pub reason: Option<FfiUpdateReason>,
    /// Stable compatibility label. Swift logic must use `terminal`/`reason`.
    pub outcome: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiUpdateTerminal {
    Success,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiUpdateReason {
    OfficialHandoffRequired,
    Cancelled,
    AppRunning,
    OpenedForSelfUpdate,
    ProviderUnavailable,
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

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiBatchUpdateResult {
    pub results: Vec<FfiAppUpdateResult>,
    pub succeeded: u64,
    pub failed: u64,
    pub skipped: u64,
    pub duration_ms: u64,
}

// ─────────────────────────────────────────────
// Scheduler records
// ─────────────────────────────────────────────

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiScheduleStatus {
    pub enabled: bool,
    pub schedule: Option<String>,
    pub plist_path: String,
    pub loaded: bool,
    pub hour: Option<u8>,
    pub minute: Option<u8>,
    pub weekday: Option<u8>,
    pub day: Option<u8>,
    /// Whether launchd should wake the Mac from sleep for the scheduled run.
    /// `None` when no schedule is active.
    pub wake_on_schedule: Option<bool>,
}

// ─────────────────────────────────────────────
// Duplicate finder records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDuplicateCandidate {
    /// Opaque, scan-local selection capability. This is not a filesystem path
    /// or encoded object identity.
    pub candidate_id: String,
    /// Basename only; never an absolute or relative filesystem path.
    pub display_name: String,
    /// Fixed approved-root label such as `Documents`.
    pub location_label: String,
    pub is_keeper: bool,
    /// Inside a Git project: shown as a copy, never offered for removal.
    #[uniffi(default = false)]
    pub protected: bool,
    /// Folders between the selected folder and the copy, display-safe, "" at the top.
    #[uniffi(default = "")]
    pub relative_location: String,
    /// Inside a Library folder (`~/Library`, `/Library`): a file an app uses. Shown with its
    /// group, never offered (`protected` is set too), refused again by the cleanup.
    #[uniffi(default = false)]
    pub app_managed: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDuplicateGroup {
    pub candidates: Vec<FfiDuplicateCandidate>,
    pub file_count: u64,
    pub file_size: u64,
    /// Logical bytes represented by every copy except the visible keeper.
    /// This is not a filesystem-capacity promise.
    pub logical_wasted_bytes: u64,
    /// Conservative physical capacity for independently allocated copies.
    /// `None` means the filesystem may share extents (for example APFS
    /// clones), so no capacity claim is made before deletion.
    pub reclaimable_capacity: Option<u64>,
    /// The one visible member retained by Rust: suggested at scan time, changed only
    /// by `choose_duplicate_keeper_selected_root`. It is always present in
    /// `candidates` and has `is_keeper == true`.
    pub keeper_candidate_id: String,
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct FfiDuplicateScanMetrics {
    pub elapsed_ms: u64,
    pub files_seen: u64,
    pub cheap_fingerprints: u64,
    pub full_hashes: u64,
    pub cancellation_checks: u64,
    pub rss_start_bytes: Option<u64>,
    pub rss_end_bytes: Option<u64>,
    pub max_observed_open_fds: Option<u64>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDuplicateScanResult {
    pub total_groups: u64,
    /// Backward-compatible alias for `total_logical_wasted_space`.
    pub total_wasted_space: u64,
    pub total_logical_wasted_space: u64,
    pub total_reclaimable_capacity: Option<u64>,
    pub scan_duration_ms: u64,
    pub metrics: FfiDuplicateScanMetrics,
    pub groups: Vec<FfiDuplicateGroup>,
    /// Files and folders that could not be read, or changed before cleanup authority was
    /// captured. Shown as "some items could not be checked", never as a failed scan.
    #[uniffi(default = 0)]
    pub not_checked_count: u64,
}

// ─────────────────────────────────────────────
// Similar images records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSimilarImageInfo {
    pub candidate_id: String,
    pub display_name: String,
    pub location_label: String,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub is_keeper: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSimilarImageGroup {
    pub images: Vec<FfiSimilarImageInfo>,
    pub total_size: u64,
    pub recoverable_size: u64,
    pub keeper_candidate_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSimilarImageFailureReason {
    ReadFailed,
    ChangedOrUnavailable,
    DecodeFailed,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSimilarImageIssue {
    pub display_name: String,
    pub reason: FfiSimilarImageFailureReason,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSimilarImagesResult {
    pub groups: Vec<FfiSimilarImageGroup>,
    pub total_images_scanned: u64,
    pub total_images_failed: u64,
    pub total_files_unverified: u64,
    pub issues: Vec<FfiSimilarImageIssue>,
    pub file_limit: u64,
    pub file_limit_reached: bool,
    pub total_groups: u64,
    pub total_similar_images: u64,
    pub total_recoverable_size: u64,
    pub scan_duration_ms: u64,
    /// Images left out because the user excluded them; not counted above.
    #[uniffi(default = 0)]
    pub excluded_count: u64,
}

// ─────────────────────────────────────────────
// Network records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiNetworkInterface {
    pub name: String,
    pub display_name: String,
    pub interface_type: String,
    pub is_active: bool,
    pub ipv4: Option<String>,
    pub ipv6: Option<String>,
    pub mac_address: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiNetworkStatus {
    pub interfaces: Vec<FfiNetworkInterface>,
    pub internet_reachable: bool,
    pub dns_servers: Vec<String>,
    pub gateway: Option<String>,
    pub quality_score: u32,
    pub quality_rating: String,
}

/// Per-interface cumulative traffic counters (bytes since boot), sourced from
/// `netstat -ib`. The GUI samples this on an interval and derives throughput
/// (bytes/sec) from the delta between samples — these are totals, not rates.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiNetworkTraffic {
    pub interface: String,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

/// Per-process network attribution (cumulative bytes since boot) from `nettop`.
/// `bytes_in_display` / `bytes_out_display` are pre-formatted human-readable
/// sizes (e.g. "1.2 MB") so the GUI does not re-implement byte formatting.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiProcessNetworkUsage {
    pub pid: u32,
    pub name: String,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub bytes_in_display: String,
    pub bytes_out_display: String,
}

/// Read-only per-process CPU/RAM facts for the App Store Performance surface.
/// This record deliberately contains no process-control capability.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiProcessResourceUsage {
    pub pid: u32,
    pub name: String,
    pub cpu_usage: f32,
    pub memory_bytes: u64,
}

/// Separate rankings avoid implying that CPU and RAM have one comparable
/// "performance score". Each list is independently sorted and bounded.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiResourceConsumers {
    pub cpu: Vec<FfiProcessResourceUsage>,
    pub memory: Vec<FfiProcessResourceUsage>,
}

// ─────────────────────────────────────────────
// Battery records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiBatteryInfo {
    pub available: bool,
    pub charge_percent: f32,
    pub is_charging: bool,
    pub is_plugged_in: bool,
    pub cycle_count: u32,
    pub max_cycle_count: u32,
    pub design_capacity: u32,
    pub max_capacity: u32,
    pub health_percent: Option<f32>,
    pub temperature_celsius: Option<f32>,
    pub time_remaining_minutes: Option<i32>,
    pub condition: String,
    pub health_rating: String,
}

// ─────────────────────────────────────────────
// Connected devices records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum FfiDeviceType {
    UsbStorage,
    UsbPeripheral,
    ExternalDisk,
    DiskImage,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiConnectedDevice {
    pub name: String,
    pub device_type: FfiDeviceType,
    pub vendor: Option<String>,
    pub capacity_bytes: Option<u64>,
    pub used_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub mount_point: Option<String>,
    pub file_system: Option<String>,
    pub ejectable: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDevicesSummary {
    pub devices: Vec<FfiConnectedDevice>,
    pub usb_storage_count: u32,
    pub usb_peripheral_count: u32,
    pub external_disk_count: u32,
    pub disk_image_count: u32,
    pub total_external_capacity: u64,
    pub total_external_used: u64,
}

// ─────────────────────────────────────────────
// Realtime protection records
// ─────────────────────────────────────────────

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiRealtimeConfig {
    pub debounce_ttl_ms: u64,
    pub max_scans_per_sec: u32,
    pub burst_capacity: u32,
    pub auto_quarantine: bool,
    pub max_event_log: u64,
    pub max_debounce_entries: u64,
    pub event_channel_capacity: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Enum))]
pub enum FfiRealtimeTransport {
    Connected,
    Unavailable,
    TimedOut,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Enum))]
pub enum FfiRealtimeLifecycle {
    Unknown,
    Disabled,
    Starting,
    Running,
    DegradedPermission,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Enum))]
pub enum FfiRealtimeTerminal {
    NotRequested,
    Completed,
    Partial,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Enum))]
pub enum FfiRealtimeReason {
    NoIssue,
    Disabled,
    PermissionLost,
    Backpressure,
    PolicyMissing,
    PolicyCorrupt,
    PolicyDenied,
    PolicyUnavailable,
    Rejected,
    TransportUnavailable,
    TransportTimedOut,
}

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiRealtimeCounters {
    pub events_received: u64,
    pub files_scanned: u64,
    pub threats_detected: u64,
    pub threats_quarantined: u64,
    pub events_rate_limited: u64,
    pub events_debounced: u64,
    pub scan_errors: u64,
    pub uptime_ms: u64,
    pub watched_roots: u16,
}

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiRealtimeStats {
    pub transport: FfiRealtimeTransport,
    pub lifecycle: FfiRealtimeLifecycle,
    pub terminal: FfiRealtimeTerminal,
    pub reasons: Vec<FfiRealtimeReason>,
    pub counters: Option<FfiRealtimeCounters>,
    pub queued_events: u64,
    pub dropped_events: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Enum))]
pub enum FfiRealtimeRoot {
    Downloads,
    Applications,
    UserLaunchAgents,
    SystemLaunchAgents,
    SystemLaunchDaemons,
}

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiRealtimeEvent {
    pub event_id: String,
    pub root: FfiRealtimeRoot,
    pub feed_generation: u64,
}

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiRealtimeEventPage {
    pub status: FfiRealtimeStats,
    pub events: Vec<FfiRealtimeEvent>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiRealtimeClearResult {
    pub status: FfiRealtimeStats,
    pub cleared_events: u64,
}

// ─────────────────────────────────────────────
// Optimization result records
// ─────────────────────────────────────────────

/// The complete commercial-v1 Performance task allowlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Enum))]
pub enum FfiPerformanceTask {
    FlushDnsCache,
    FreeUpMemory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Enum))]
pub enum FfiPerformanceStatus {
    Completed,
    Partial,
    PermissionDenied,
    Cancelled,
    TimedOut,
    Failed,
}

impl From<crate::speed::OptimizationStatus> for FfiPerformanceStatus {
    fn from(status: crate::speed::OptimizationStatus) -> Self {
        match status {
            crate::speed::OptimizationStatus::Completed => Self::Completed,
            crate::speed::OptimizationStatus::Partial => Self::Partial,
            crate::speed::OptimizationStatus::PermissionDenied => Self::PermissionDenied,
            crate::speed::OptimizationStatus::Cancelled => Self::Cancelled,
            crate::speed::OptimizationStatus::TimedOut => Self::TimedOut,
            crate::speed::OptimizationStatus::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Enum))]
pub enum FfiPerformanceMeasurement {
    Measured,
    Unmeasured,
}

impl From<crate::speed::MeasurementStatus> for FfiPerformanceMeasurement {
    fn from(status: crate::speed::MeasurementStatus) -> Self {
        match status {
            crate::speed::MeasurementStatus::Measured => Self::Measured,
            crate::speed::MeasurementStatus::Unmeasured => Self::Unmeasured,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Enum))]
pub enum FfiPerformanceStep {
    DnsCacheFlush,
    MdnsResponderReload,
    MemoryReclaim,
}

impl From<crate::speed::PerformanceStep> for FfiPerformanceStep {
    fn from(step: crate::speed::PerformanceStep) -> Self {
        match step {
            crate::speed::PerformanceStep::DnsCacheFlush => Self::DnsCacheFlush,
            crate::speed::PerformanceStep::MdnsResponderReload => Self::MdnsResponderReload,
            crate::speed::PerformanceStep::MemoryReclaim => Self::MemoryReclaim,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Enum))]
pub enum FfiPerformanceStepStatus {
    NotStarted,
    Completed,
    Cancelled,
    TimedOut,
    PermissionDenied,
    Failed,
}

impl From<crate::speed::PerformanceStepStatus> for FfiPerformanceStepStatus {
    fn from(status: crate::speed::PerformanceStepStatus) -> Self {
        match status {
            crate::speed::PerformanceStepStatus::NotStarted => Self::NotStarted,
            crate::speed::PerformanceStepStatus::Completed => Self::Completed,
            crate::speed::PerformanceStepStatus::Cancelled => Self::Cancelled,
            crate::speed::PerformanceStepStatus::TimedOut => Self::TimedOut,
            crate::speed::PerformanceStepStatus::PermissionDenied => Self::PermissionDenied,
            crate::speed::PerformanceStepStatus::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiPerformanceStepDetail {
    pub step: FfiPerformanceStep,
    pub status: FfiPerformanceStepStatus,
}

impl From<crate::speed::PerformanceStepDetail> for FfiPerformanceStepDetail {
    fn from(detail: crate::speed::PerformanceStepDetail) -> Self {
        Self {
            step: detail.step.into(),
            status: detail.status.into(),
        }
    }
}

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiPerformanceResult {
    pub task: FfiPerformanceTask,
    pub task_name: String,
    pub status: FfiPerformanceStatus,
    pub measurement: FfiPerformanceMeasurement,
    pub message: String,
    pub before_bytes: Option<u64>,
    pub after_bytes: Option<u64>,
    pub freed_bytes: Option<u64>,
    pub steps: Vec<FfiPerformanceStepDetail>,
}

// ─────────────────────────────────────────────
// Disk analysis records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStorageCategory {
    Applications,
    Photos,
    Audio,
    Video,
    Documents,
    Archives,
    Developer,
    Caches,
    AppData,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStorageEntryKind {
    File,
    Folder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStorageItemAction {
    RevealInFinder,
    QuickLook,
    /// Puts the validated path on the pasteboard at the user's request.
    CopyPath,
    /// Hands the validated path to a thumbnail renderer for the row icon. Nothing opens.
    Thumbnail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStorageItemActionTerminal {
    Dispatched,
    Unsupported,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStorageItemActionReason {
    NotApplicable,
    MissingAuthority,
    IdentityChanged,
    InputUnavailable,
    UnsupportedType,
    NativeDispatchRejected,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiStorageItemActionResult {
    pub terminal: FfiStorageItemActionTerminal,
    pub reason: FfiStorageItemActionReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStorageCleanupItemTerminal {
    MovedToTrash,
    Failed,
    IdentityChanged,
    NotAttempted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStorageCleanupTerminal {
    Completed,
    Partial,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStorageCleanupItemResult {
    pub candidate_id: String,
    pub safe_label: String,
    pub bytes: u64,
    pub terminal: FfiStorageCleanupItemTerminal,
}

/// The rows whose deletion preview was captured right before the confirmation (`admitted_ids`)
/// and the ones that changed or can no longer be read since they were shown (`refused_ids`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStorageCleanupPreparation {
    pub admitted_ids: Vec<String>,
    pub refused_ids: Vec<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiStorageCleanupResult {
    pub items: Vec<FfiStorageCleanupItemResult>,
    pub files_moved: u64,
    pub bytes_moved: u64,
    pub terminal: FfiStorageCleanupTerminal,
}

#[uniffi::export(callback_interface)]
pub trait FfiStorageItemActionCallback: Send + Sync {
    fn dispatch(&self, action: FfiStorageItemAction, validated_path: String) -> bool;
}

/// Trusted AppKit boundary for one exact installed-app inventory item. The
/// validated bundle path is passed only to the callback, never to UI records.
#[uniffi::export(callback_interface)]
pub trait FfiInstalledAppIconCallback: Send + Sync {
    fn load_icon(&self, validated_path: String) -> Vec<u8>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationRunningState {
    NotRunning,
    Running,
    Unknown,
}

/// Trusted AppKit observation, requested afresh by Rust before admission.
/// Some(path) belongs to a validated live inventory item. None is an independently
/// validated historical observation: query ALL running copies of its identifier.
/// Neither case accepts a path or identifier from UI input.
#[uniffi::export(callback_interface)]
pub trait FfiApplicationRunningStateCallback: Send + Sync {
    fn running_state(
        &self,
        validated_path: Option<String>,
        bundle_identifier: String,
    ) -> FfiApplicationRunningState;
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiStorageCategorySummary {
    pub category: FfiStorageCategory,
    pub bytes: u64,
    pub file_count: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiStorageCoverage {
    pub terminal: FfiScanTerminal,
    pub issue_reasons: Vec<FfiScanIssueReason>,
    pub reviewed_entries: u64,
    pub unavailable_entries: u64,
    pub skipped_entries: u64,
    /// Folders macOS guards with a consent prompt (other apps' data, Photos and Music
    /// libraries), stepped over unopened.
    #[uniffi(default = 0)]
    pub consent_guarded_entries: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStorageExclusion {
    pub exclusion_id: String,
    pub safe_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStorageSharedContent {
    pub content_size: u64,
    pub hard_link_count: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDiskUsageEntry {
    pub node_id: String,
    pub display_name: String,
    pub location_label: String,
    pub size: u64,
    pub file_count: u64,
    pub folder_count: u64,
    pub depth: u8,
    pub kind: FfiStorageEntryKind,
    pub category: FfiStorageCategory,
    pub removable: bool,
    /// Content differs from additive scan contribution when files share storage.
    pub shared_content: Option<FfiStorageSharedContent>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDiskAnalysisResult {
    pub current_node_id: String,
    pub current_label: String,
    pub review_id: String,
    pub entries: Vec<FfiDiskUsageEntry>,
    pub total_size: u64,
    pub total_files: u64,
    pub total_folders: u64,
    pub category_summaries: Vec<FfiStorageCategorySummary>,
    pub coverage: FfiStorageCoverage,
}

// ─────────────────────────────────────────────
// Shredder records
// ─────────────────────────────────────────────

#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiShredResult {
    pub files_shredded: u64,
    pub errors: Vec<String>,
}

// ─────────────────────────────────────────────
// Large / old file records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiLargeFile {
    pub candidate_id: String,
    pub display_name: String,
    pub location_label: String,
    pub size: u64,
    /// Days since the file was last opened or changed, whichever is later.
    pub age_days: u64,
    /// Folders between the selected folder and the file, display-safe, "" at the top.
    #[uniffi(default = "")]
    pub relative_location: String,
    /// Another name keeps the same data, so moving this one frees no space.
    #[uniffi(default = false)]
    pub hard_linked: bool,
    /// Set when the row is one downloaded AI model (a folder or file in a model store):
    /// the app or library that downloaded it, such as "LM Studio".
    #[uniffi(default = "")]
    pub model_source: String,
    /// Under a Library folder: a file an app uses. Shown, never offered for cleanup.
    #[uniffi(default = false)]
    pub app_managed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLargeFileSkippedKind {
    /// A downloaded-model store (Ollama, Hugging Face, LM Studio…) whose blobs several
    /// models can share.
    ModelStore,
    /// A Parallels, UTM or VMware Fusion machine, one item with its disks.
    VirtualMachine,
}

/// A folder the scan stepped over whole. Never a cleanup candidate.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLargeFileSkippedFolder {
    pub display_name: String,
    pub relative_location: String,
    pub size: u64,
    pub kind: FfiLargeFileSkippedKind,
    /// Opaque, for `dispatch_large_file_folder_action` only. Never a cleanup candidate.
    #[uniffi(default = "")]
    pub folder_id: String,
    /// The app that owns it ("UTM", "Ollama"), a product name; "" for media libraries.
    #[uniffi(default = "")]
    pub source: String,
    /// Every item inside was read. Otherwise `size` is only the part that could be read.
    #[uniffi(default = true)]
    pub size_complete: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiLargeFileScanResult {
    pub files: Vec<FfiLargeFile>,
    pub total_size: u64,
    pub terminal: FfiScanTerminal,
    pub issue_reasons: Vec<FfiScanIssueReason>,
    #[uniffi(default = [])]
    pub skipped_folders: Vec<FfiLargeFileSkippedFolder>,
    /// Files over the filters that are only in the cloud and use no space here.
    #[uniffi(default = 0)]
    pub cloud_only_count: u64,
    #[uniffi(default = 0)]
    pub cloud_only_bytes: u64,
    /// Files and folders left out because the user excluded them.
    #[uniffi(default = 0)]
    pub excluded_count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiExclusionKind {
    /// A path: covers the item and everything inside it, in every scan and cleanup.
    Path,
    /// An older Space Lens exclusion: one item in one selected folder, path not stored.
    SpaceLens,
}

/// One entry of Settings › Exclusions. Removing it never touches the file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiExclusion {
    pub exclusion_id: String,
    pub display_name: String,
    /// Full path for `Path`; empty for `SpaceLens`.
    pub path: String,
    pub created_unix_ms: u64,
    pub kind: FfiExclusionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiExclusionAddOutcome {
    Added,
    AlreadyExcluded,
    /// A folder above it is already excluded; `exclusion` is that folder.
    CoveredByFolder,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiExclusionAdd {
    pub exclusion: FfiExclusion,
    pub outcome: FfiExclusionAddOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiExclusionPresence {
    Found,
    Missing,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiExclusionState {
    pub exclusion_id: String,
    pub presence: FfiExclusionPresence,
}

// ─────────────────────────────────────────────
// Mail records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiMailAttachment {
    pub path: String,
    pub size: u64,
    pub subject: Option<String>,
    pub date: Option<String>,
    /// Scanner-derived explanation of whether the local copy can be restored.
    pub recoverability: String,
    /// True only for recoverable, unmodified derivative copies.
    pub is_safe_to_delete: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiMailScanResult {
    pub attachments: Vec<FfiMailAttachment>,
    pub total_size: u64,
}

// ─────────────────────────────────────────────
// Quarantine records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQuarantineTerminal {
    Completed,
    Rejected,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQuarantineReason {
    ActionNotAllowed,
    RemediationFailed,
    FindingUnavailable,
    InsufficientSpace,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiQuarantineResult {
    pub finding_id: String,
    pub threat_family: String,
    pub action: super::converters::FfiQuarantineAction,
    pub terminal: FfiQuarantineTerminal,
    pub success: bool,
    pub reason: Option<FfiQuarantineReason>,
}

impl FfiQuarantineResult {
    pub(crate) fn from_execution(
        finding_id: String,
        action: super::converters::FfiQuarantineAction,
        execution: crate::protection::quarantine::ThreatRemediationExecution,
    ) -> Self {
        let reason = if !execution.result.success
            && execution.terminal
                == crate::protection::quarantine::ThreatRemediationTerminal::OrdinaryFailure
            && execution.retained_recovery_path.is_none()
            && execution.failure_reason
                == Some(
                    crate::protection::quarantine::ThreatRemediationFailureReason::InsufficientSpace,
                )
        {
            Some(FfiQuarantineReason::InsufficientSpace)
        } else if execution.result.success {
            None
        } else {
            Some(FfiQuarantineReason::RemediationFailed)
        };
        Self {
            finding_id,
            threat_family: execution.result.threat_name,
            action,
            terminal: if execution.result.success {
                FfiQuarantineTerminal::Completed
            } else {
                FfiQuarantineTerminal::Failed
            },
            success: execution.result.success,
            reason,
        }
    }
}

/// Redacted quarantine-review item. The opaque ID resolves only inside Rust;
/// original and recovery paths never cross FFI.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiQuarantineItem {
    pub item_id: String,
    pub safe_label: String,
    pub threat_family: String,
    pub quarantined_at: String,
    pub available_actions: Vec<super::converters::FfiQuarantineReviewAction>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQuarantineReviewTerminal {
    Completed,
    Rejected,
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQuarantineReviewReason {
    ItemUnavailable,
    IdentityChanged,
    DestinationOccupied,
    IgnoreUnsupported,
    IgnoreStateUnavailable,
    MetadataRetained,
    OperationFailed,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiQuarantineReviewResult {
    pub item_id: String,
    pub action: super::converters::FfiQuarantineReviewAction,
    pub terminal: FfiQuarantineReviewTerminal,
    pub success: bool,
    pub reason: Option<FfiQuarantineReviewReason>,
}

// ─────────────────────────────────────────────
// Uninstaller records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiUninstallResult {
    pub inventory_id: String,
    pub app_name: String,
    pub bytes_freed: u64,
    pub leftovers_found: u64,
    pub app_bundle_removed: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiAppLeftovers {
    pub app_name: String,
    pub bundle_id: String,
    pub files: Vec<String>,
    pub total_size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationRelatedClassification {
    Attributable,
    Shared,
    UserDocument,
    Ambiguous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationRelatedEvidenceStrength {
    Strong,
    Weak,
    NonExclusive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationRelatedAccess {
    Readable,
    PermissionRequired,
    Inaccessible,
    Protected,
    Skipped,
    Partial,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationRelatedStatus {
    Completed,
    Partial,
    Cancelled,
}

/// Historical is an earlier observation, NOT proof of global removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationRelatedOrigin {
    Installed,
    Historical,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiApplicationRelatedFile {
    pub candidate_id: String,
    /// Opaque subject ID: live inventory ID or historical owner-* ID, never interchangeable.
    pub app_inventory_id: String,
    pub source_authority_id: String,
    pub safe_name: String,
    pub location_label: String,
    pub logical_size: Option<u64>,
    pub classification: FfiApplicationRelatedClassification,
    pub evidence_strength: FfiApplicationRelatedEvidenceStrength,
    pub attribution_reason: String,
    pub access: FfiApplicationRelatedAccess,
    pub is_directory: bool,
    /// Rust policy decision, still subject to execution-time revalidation.
    pub trash_eligible: bool,
    /// The user excluded this item, so it is never eligible.
    #[uniffi(default = false)]
    pub excluded: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiApplicationRelatedIssue {
    pub location_label: String,
    pub access: FfiApplicationRelatedAccess,
    pub reason: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiApplicationRelatedScanResult {
    pub app_inventory_id: String,
    pub source_authority_id: String,
    pub origin: FfiApplicationRelatedOrigin,
    pub status: FfiApplicationRelatedStatus,
    pub files: Vec<FfiApplicationRelatedFile>,
    pub issues: Vec<FfiApplicationRelatedIssue>,
}

/// Only the exact, explicitly selected related files are displayed at confirmation.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiApplicationRelatedTrashSelection {
    pub confirmation_id: String,
    pub app_inventory_id: String,
    pub items: Vec<FfiApplicationRelatedFile>,
    pub logical_size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationRelatedTrashItemTerminal {
    MovedToTrash,
    Failed,
    Rejected,
    Skipped,
    Indeterminate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiApplicationRelatedTrashTerminal {
    Completed,
    Partial,
    Cancelled,
    Indeterminate,
    RunningAppUnavailable,
    RunningApp,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiApplicationRelatedTrashReceipt {
    pub candidate_id: String,
    pub safe_name: String,
    pub logical_size: u64,
    pub terminal: FfiApplicationRelatedTrashItemTerminal,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiApplicationRelatedTrashResult {
    pub terminal: FfiApplicationRelatedTrashTerminal,
    pub items: Vec<FfiApplicationRelatedTrashReceipt>,
    pub confirmed_moved_count: u64,
    pub confirmed_moved_logical_bytes: u64,
}

/// Thorough uninstall preview — app bundle + all leftovers + warnings
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiUninstallPreview {
    /// Opaque, one-shot capability required for execution or explicit revoke.
    pub capability_token: String,
    pub inventory_id: String,
    pub app_name: String,
    pub bundle_id: String,
    pub paths: Vec<String>,
    pub total_size: u64,
    pub warnings: Vec<String>,
}

/// Result of executing a thorough uninstall
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiUninstallExecResult {
    pub inventory_id: String,
    pub app_name: String,
    pub bundle_id: String,
    pub bytes_freed: u64,
    pub succeeded_count: u64,
    pub failed_count: u64,
    pub failed_paths: Vec<String>,
    pub app_bundle_removed: bool,
    pub target_results: Vec<FfiUninstallTargetResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiUninstallTargetKind {
    AppBundle,
    Leftover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiUninstallTargetTerminal {
    Removed,
    Failed,
    NotAttempted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiUninstallFailureReason {
    RunningApp,
    RunningStateUnavailable,
    IdentityChanged,
    MutationFailed,
    RecoveryRequired,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiUninstallTargetResult {
    pub kind: FfiUninstallTargetKind,
    pub terminal: FfiUninstallTargetTerminal,
    pub reason: Option<FfiUninstallFailureReason>,
}

/// Result of batch uninstall
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiBatchUninstallResult {
    pub results: Vec<FfiUninstallExecResult>,
    pub total_bytes_freed: u64,
    pub total_succeeded: u64,
    pub total_failed: u64,
}

/// Cached update check info
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiUpdateCacheInfo {
    pub result: FfiUpdateCheckResult,
    pub timestamp: u64,
    pub is_fresh: bool,
}

// ─────────────────────────────────────────────
// Downloads records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDownloadReviewCategory {
    Installer,
    ArchiveRemnant,
    Incomplete,
    DuplicateDownload,
    OldDownload,
    Screenshot,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDownloadReviewItem {
    pub candidate_id: String,
    pub display_name: String,
    pub location_label: String,
    pub size: u64,
    pub category: FfiDownloadReviewCategory,
    pub age_days: u64,
    pub default_selected: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSelectedDownloadsReview {
    pub items: Vec<FfiDownloadReviewItem>,
    pub total_size: u64,
    pub scanned_count: u64,
    pub skipped_count: u64,
    pub terminal: FfiScanTerminal,
    pub issue_reasons: Vec<FfiScanIssueReason>,
    pub cleanup_available: bool,
    /// Items left out because the user excluded them; not counted above.
    #[uniffi(default = 0)]
    pub excluded_count: u64,
}

// ─────────────────────────────────────────────
// Smart scan records
// ─────────────────────────────────────────────

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSmartCareReviewItem {
    pub id: String,
    pub feature: FfiFeature,
    pub title: String,
    pub detail: String,
    pub logical_bytes: u64,
    pub default_selected: bool,
    pub allowed_modes: Vec<FfiDeletionMode>,
    pub default_mode: FfiDeletionMode,
    pub requires_explicit_selection: bool,
    pub group_id: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSmartCareSelection {
    pub item_id: String,
    pub mode: FfiDeletionMode,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSmartCareRunRequest {
    pub token: String,
    pub selections: Vec<FfiSmartCareSelection>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSmartCareRunStatus {
    Succeeded,
    PartialFailure,
    Failed,
    Cancelled,
    Skipped,
    RequiresFollowUp,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSmartCareFeatureResult {
    pub feature: FfiFeature,
    pub status: FfiSmartCareRunStatus,
    pub succeeded: u64,
    pub failed: u64,
    pub skipped: u64,
    pub logical_bytes_removed: u64,
    pub bytes_ready_to_reclaim: u64,
    pub public_errors: Vec<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSmartCareRunResult {
    pub status: FfiSmartCareRunStatus,
    pub feature_results: Vec<FfiSmartCareFeatureResult>,
    pub logical_bytes_removed: u64,
    pub available_capacity_delta: u64,
    pub available_capacity_measured: bool,
    pub bytes_ready_to_reclaim: u64,
    pub requires_follow_up: bool,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSmartCareFollowUp {
    pub feature: FfiFeature,
    pub title: String,
    pub detail: String,
    pub item_count: u64,
    pub logical_bytes: u64,
    pub required_action: FfiDeletionMode,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSmartScanResult {
    pub run_token: String,
    pub review_items: Vec<FfiSmartCareReviewItem>,
    pub follow_up_actions: Vec<FfiSmartCareFollowUp>,
    pub default_selected_logical_bytes: u64,
    pub reviewable_logical_bytes: u64,
    /// Items left out of the review because the user excluded them.
    #[uniffi(default = 0)]
    pub excluded_count: u64,
    // Axis 1: Cleanup
    pub junk_total_space: u64,
    pub mail_attachment_count: u64,
    pub mail_attachment_size: u64,
    pub trash_size: u64,
    pub browser_data_size: u64,
    // Axis 2: Protection
    pub threats_found: u64,
    pub files_scanned: u64,
    pub protection_status: FfiProtectionStatus,
    // Axis 3: Speed
    pub speed_score: u32,
    pub speed_recommendations: Vec<FfiSpeedRecommendation>,
    // Axis 4: Applications
    pub total_apps: u64,
    pub outdated_apps: u64,
    /// Apps not opened in 180+ days (Spotlight `kMDItemLastUsedDate`).
    pub unused_apps: u64,
    pub updatable_apps: u64,
    pub apps_total_size: u64,
    // Axis 5: My Clutter
    pub duplicate_groups: u64,
    pub duplicate_wasted: u64,
    pub large_files_count: u64,
    pub old_files_count: u64,
    pub similar_image_groups: u64,
    pub downloads_items_count: u64,
    pub downloads_size: u64,
    // Aggregates
    pub total_recoverable: u64,
    pub scan_duration_ms: u64,
    pub warnings: Vec<String>,
}

/// The tool a cleanup belongs to. The generic `cleanup()` entry point takes this so the core
/// (not the GUI) picks the deletion policy and the activity record for the calling screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiFeature {
    EmptyTrash,
    FreeMemory,
    CleanBrokenPreferences,
    SystemJunkClean,
    MailAttachmentsClean,
    DuplicatesClean,
    SimilarImagesClean,
    DownloadsClean,
    LargeOldFilesClean,
    SpaceLensDelete,
    DevJunkClean,
    ScreenshotsClean,
    InstallersClean,
    IosBackupsClean,
    UniversalBinariesThin,
    BrowserPrivacyClean,
    PrivacyTracesClean,
    MalwareHandleThreat,
    RealtimeProtection,
    SpeedActionExecute,
    StartupItemToggle,
    SystemExtensionDeactivate,
    ExtensionRemove,
    UninstallLeftovers,
    AppReset,
    UpdaterBulkUpdate,
    CloudEvict,
    AiWorkspaceClean,
    #[cfg(not(feature = "app-store"))]
    ShredFiles,
}

impl FfiFeature {
    pub(crate) fn cleanup_feature(self) -> crate::cleaner::CleanupFeature {
        use crate::cleaner::CleanupFeature;

        match self {
            Self::EmptyTrash => CleanupFeature::EmptyTrash,
            Self::FreeMemory => CleanupFeature::FreeMemory,
            Self::CleanBrokenPreferences => CleanupFeature::BrokenPreferences,
            Self::SystemJunkClean => CleanupFeature::SystemJunk,
            Self::MailAttachmentsClean => CleanupFeature::MailAttachments,
            Self::DuplicatesClean => CleanupFeature::Duplicates,
            Self::SimilarImagesClean => CleanupFeature::SimilarImages,
            Self::DownloadsClean => CleanupFeature::Downloads,
            Self::LargeOldFilesClean => CleanupFeature::LargeOldFiles,
            Self::SpaceLensDelete => CleanupFeature::SpaceLens,
            Self::DevJunkClean => CleanupFeature::DevJunk,
            Self::ScreenshotsClean => CleanupFeature::Screenshots,
            Self::InstallersClean => CleanupFeature::Installers,
            Self::IosBackupsClean => CleanupFeature::IosBackups,
            Self::UniversalBinariesThin => CleanupFeature::UniversalBinaries,
            Self::BrowserPrivacyClean => CleanupFeature::BrowserPrivacy,
            Self::PrivacyTracesClean => CleanupFeature::PrivacyTraces,
            Self::MalwareHandleThreat => CleanupFeature::Malware,
            Self::RealtimeProtection => CleanupFeature::RealtimeProtection,
            Self::SpeedActionExecute => CleanupFeature::SpeedAction,
            Self::StartupItemToggle => CleanupFeature::StartupItem,
            Self::SystemExtensionDeactivate => CleanupFeature::SystemExtension,
            Self::ExtensionRemove => CleanupFeature::Extension,
            Self::UninstallLeftovers => CleanupFeature::UninstallLeftovers,
            Self::AppReset => CleanupFeature::AppReset,
            Self::UpdaterBulkUpdate => CleanupFeature::Updater,
            Self::CloudEvict => CleanupFeature::CloudEvict,
            #[cfg(not(feature = "app-store"))]
            Self::ShredFiles => CleanupFeature::Shredder,
            Self::AiWorkspaceClean => CleanupFeature::AiWorkspace,
        }
    }
}

// ─────────────────────────────────────────────
// Dev Junk records
// ─────────────────────────────────────────────

/// A single developer-cache location and its reclaimable size.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDevJunkItem {
    pub path: String,
    pub size: u64,
    /// Tool display name (e.g., "npm Cache").
    pub category: String,
    /// Why this cache is safe to reclaim.
    pub description: String,
}

/// Per-category aggregate for the Dev Junk breakdown.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDevJunkCategory {
    pub name: String,
    pub size: u64,
    pub count: u32,
}

/// Result of a developer-junk scan.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDevJunkScanResult {
    pub items: Vec<FfiDevJunkItem>,
    pub total_size: u64,
    pub category_breakdown: Vec<FfiDevJunkCategory>,
}

/// Result of a Dev Junk cleanup (or dry-run).
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiDevJunkCleanResult {
    pub bytes_freed: u64,
    pub locations_cleaned: u32,
}

// ─────────────────────────────────────────────
// Broken Login Items records (detection only)
// ─────────────────────────────────────────────

/// A Background Task Management (BTM) login item whose target executable or
/// app bundle no longer exists on disk.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiBrokenLoginItem {
    /// Best-effort display name (BTM `Name`, else `Identifier`).
    pub name: String,
    /// Registering developer, when BTM knows it.
    pub developer: Option<String>,
    /// BTM item type, e.g. "legacy agent", "developer", "agent".
    pub item_type: String,
    /// BTM identifier (e.g. "8.userkeymapping").
    pub identifier: String,
    /// The missing target (executable or app bundle) that makes this broken.
    pub missing_path: String,
    /// The registration file (a LaunchAgent plist) when present — what a user
    /// would remove to clear a legacy item.
    pub source: Option<String>,
    /// Whether the item is currently enabled.
    pub enabled: bool,
}

/// Result of a broken-login-items scan. Detection only: safe removal is a
/// privileged concern handled in System Settings, so there is no clean call.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiBrokenLoginItemsResult {
    pub items: Vec<FfiBrokenLoginItem>,
    /// Total BTM records inspected (for "N of M" reporting).
    pub total_scanned: u32,
}

// ─────────────────────────────────────────────
// Broken Preferences records
// ─────────────────────────────────────────────

/// A corrupt preference plist found by `plutil -lint`.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiBrokenPreference {
    pub path: String,
    /// `plutil`'s diagnostic, e.g. "Unexpected character … at line 1".
    pub error: String,
    /// File size in bytes (what removal would reclaim).
    pub size: u64,
    pub owner_bundle_id: Option<String>,
    pub is_safe_to_delete: bool,
}

/// Observations only: no variant grants ownership or cleanup eligibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPreferenceValidation {
    ValidXml,
    ValidBinary,
    Malformed,
    PermissionDenied,
    Unreadable,
    NoFollowExcluded,
    NotRegularFile,
    SizeLimit,
    StructureLimit,
    UnsupportedFormat,
    IdentityChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPreferenceOwner {
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPreferenceObservation {
    pub candidate_id: String,
    pub safe_name: String,
    pub location_label: String,
    pub logical_size: Option<u64>,
    pub validation: FfiPreferenceValidation,
    pub owner: FfiPreferenceOwner,
    pub running_state: FfiApplicationRunningState,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSelectedPreferencesReview {
    pub review_id: String,
    pub root_label: String,
    pub terminal: FfiScanTerminal,
    pub examined_entries: u64,
    pub skipped_entries: u64,
    pub items: Vec<FfiPreferenceObservation>,
    pub issues: Vec<FfiScanIssueReason>,
}

/// Result of a broken-preferences scan.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiBrokenPreferencesResult {
    pub items: Vec<FfiBrokenPreference>,
    /// Total plist files linted (for "N of M" reporting).
    pub total_scanned: u32,
    /// Total reclaimable bytes across all corrupt plists.
    pub total_size: u64,
}

/// Result of a broken-preferences cleanup (or dry-run).
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiBrokenPreferencesCleanResult {
    pub bytes_freed: u64,
    pub items_cleaned: u32,
}

// ─────────────────────────────────────────────
// iOS device backup records
// ─────────────────────────────────────────────

/// A single on-disk iOS/iPadOS device backup under MobileSync.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiIosBackup {
    /// Absolute path to the backup directory (named by device UDID).
    pub path: String,
    /// User-assigned device name, when readable from the backup metadata.
    pub device_name: Option<String>,
    /// Stable device identity from backup metadata. Missing means ambiguous.
    pub device_id: Option<String>,
    /// Hardware model identifier, e.g. "iPhone15,2".
    pub product_type: Option<String>,
    /// OS version at backup time, e.g. "17.1.1".
    pub ios_version: Option<String>,
    /// Last-backup time as seconds since the Unix epoch, when known.
    pub last_backup_unix: Option<u64>,
    /// Total bytes occupied by the backup directory tree.
    pub size: u64,
    /// Whether the backup is encrypted.
    pub is_encrypted: bool,
}

/// Result of an iOS-backup scan.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiIosBackupResult {
    /// One entry per backup directory, largest first.
    pub items: Vec<FfiIosBackup>,
    /// Total reclaimable bytes across all backups.
    pub total_size: u64,
}

/// Result of an iOS-backup cleanup (or dry-run).
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiIosBackupCleanResult {
    pub bytes_freed: u64,
    pub items_cleaned: u32,
}

// ─────────────────────────────────────────────
// Privacy-traces records
// ─────────────────────────────────────────────

/// A single removable privacy-trace artifact (a file or directory tree).
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiPrivacyTraceItem {
    /// Absolute path to the artifact.
    pub path: String,
    /// Bytes the artifact occupies.
    pub size: u64,
    /// Human-readable label, e.g. "Recent Documents" or "Slack · Code Cache".
    pub label: String,
}

/// A privacy-trace category and its items.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiPrivacyTraceCategory {
    /// Stable category identifier: "recent_items" | "messages_cache" | "app_caches".
    pub id: String,
    pub items: Vec<FfiPrivacyTraceItem>,
    /// Total reclaimable bytes in this category.
    pub total_size: u64,
}

/// Result of a privacy-traces scan.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiPrivacyTraceResult {
    pub categories: Vec<FfiPrivacyTraceCategory>,
    /// Total reclaimable bytes across all categories.
    pub total_size: u64,
}

/// Result of a privacy-traces cleanup (or dry-run).
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiPrivacyTraceCleanResult {
    pub bytes_freed: u64,
    pub items_cleaned: u32,
}

// ─────────────────────────────────────────────
// Screenshot-cleanup records
// ─────────────────────────────────────────────

/// A single macOS screenshot file flagged for cleanup.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiScreenshotItem {
    /// Absolute path to the screenshot file.
    pub path: String,
    pub size: u64,
    /// Days since last modification (0 when unknown).
    pub age_days: u64,
}

/// Result of a screenshot scan.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiScreenshotsResult {
    pub items: Vec<FfiScreenshotItem>,
    pub total_size: u64,
}

/// Result of a screenshot cleanup (or dry-run).
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiScreenshotsCleanResult {
    pub bytes_freed: u64,
    /// Items **actually** moved to the Trash (not merely requested).
    pub items_cleaned: u32,
    /// One `"<path>: <reason>"` per item that could not be moved. Empty on a
    /// fully-successful run; the GUI surfaces a partial-failure warning when set.
    pub errors: Vec<String>,
}

// ─────────────────────────────────────────────
// Installer-cleanup records (already-installed installers)
// ─────────────────────────────────────────────

/// A single installer file found in `~/Downloads`.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiInstallerItem {
    pub path: String,
    pub size: u64,
    /// Installer format: `"dmg" | "pkg" | "mpkg"`.
    pub kind: String,
    pub age_days: u64,
    /// Display name of the matching installed app, or `None` when no installed
    /// app matched (the installer is then kept unselected by default).
    pub matched_app: Option<String>,
}

/// Result of an installer scan.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiInstallersResult {
    pub items: Vec<FfiInstallerItem>,
    pub total_size: u64,
    /// Bytes across only the already-installed (safe-to-remove) installers.
    pub reclaimable_size: u64,
}

/// Result of an installer cleanup (or dry-run).
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiInstallersCleanResult {
    pub bytes_freed: u64,
    /// Installers **actually** permanently deleted.
    pub items_cleaned: u32,
    /// One `"<path>: <reason>"` per failure; empty on full success.
    pub errors: Vec<String>,
}

// ─────────────────────────────────────────────
// Universal-binary records (fat-binary thinning)
// ─────────────────────────────────────────────

/// A universal (fat) app binary with a removable foreign-architecture slice.
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiUniversalBinary {
    /// Path to the Mach-O executable.
    pub path: String,
    /// Containing app bundle name.
    pub app_name: String,
    /// Current on-disk size of the fat file.
    pub total_size: u64,
    /// Bytes thinning would reclaim.
    pub reclaimable: u64,
    /// Architecture names present (e.g. `["x86_64", "arm64"]`).
    pub archs: Vec<String>,
    /// Non-host architectures that thinning would strip.
    pub removable_archs: Vec<String>,
    /// `false` when the enclosing app uses the hardened runtime, so thinning
    /// would skip it (an ad-hoc re-sign can't satisfy its code requirements).
    /// Such binaries are listed for transparency but excluded from the
    /// reclaimable total; clients should not offer to thin them.
    pub thinnable: bool,
}

/// Result of a universal-binary scan.
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiUniversalScanResult {
    pub binaries: Vec<FfiUniversalBinary>,
    pub total_reclaimable: u64,
}

/// Result of a universal-binary thinning pass (or dry-run).
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiUniversalThinResult {
    /// Bytes reclaimed (realized on Trash empty for real runs).
    pub bytes_reclaimed: u64,
    /// Binaries **actually** thinned.
    pub thinned: u64,
    /// One `"<path>: <reason>"` per failure; empty on full success.
    pub errors: Vec<String>,
}

// ─────────────────────────────────────────────
// System-extension records (systemextensionsctl)
// ─────────────────────────────────────────────

/// One installed macOS System Extension.
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiSystemExtension {
    pub team_id: String,
    pub bundle_id: String,
    pub name: String,
    pub version: String,
    /// `"Endpoint Security" | "Network Extension" | "Driver Extension" | "Other"`.
    pub category: String,
    /// Raw state text, e.g. `activated enabled`.
    pub state: String,
    pub enabled: bool,
    pub active: bool,
    /// `true` when this tool refuses to deactivate it (Endpoint Security).
    pub security_critical: bool,
}

/// Result of a system-extension inventory scan.
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiSystemExtensionsResult {
    pub extensions: Vec<FfiSystemExtension>,
}

/// Result of a system-extension deactivation pass (or dry-run).
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiDeactivateResult {
    /// Extensions **actually** deactivated (or that would be, in a dry run).
    pub deactivated: u32,
    /// One `"<bundle>: <reason>"` per refusal or failure.
    pub errors: Vec<String>,
}

// ─────────────────────────────────────────────
// Activity-log records (history of cleanups)
// ─────────────────────────────────────────────

/// A single recorded cleanup in the activity history.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiActivityEvent {
    /// Seconds since the Unix epoch when the cleanup completed.
    pub timestamp: u64,
    /// Stable category id, e.g. `"screenshots"`, `"app_uninstall"`.
    pub kind: String,
    pub label: String,
    pub bytes_freed: u64,
    pub items_removed: u64,
    /// What the cleanup moved to the Trash; it uses disk space until the Trash is emptied.
    pub bytes_ready_to_reclaim: u64,
}

impl From<crate::activity::ActivityEvent> for FfiActivityEvent {
    /// The local details (paths, domain errors) stay on the Mac.
    fn from(e: crate::activity::ActivityEvent) -> Self {
        Self {
            timestamp: e.timestamp,
            kind: e.kind.id().to_string(),
            label: e.label,
            bytes_freed: e.bytes_freed,
            items_removed: e.items_removed,
            bytes_ready_to_reclaim: e.bytes_ready_to_reclaim,
        }
    }
}

/// Per-category totals within an activity summary window.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiActivityKindStat {
    pub kind: String,
    pub count: u64,
    pub bytes_freed: u64,
}

/// Rolled-up activity totals over a window (e.g. last 30 days).
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiActivitySummary {
    pub event_count: u64,
    pub total_bytes_freed: u64,
    pub total_items_removed: u64,
    /// Per-category breakdown, largest bytes first.
    pub by_kind: Vec<FfiActivityKindStat>,
}

// ─────────────────────────────────────────────
// Malware rule-feed records
// ─────────────────────────────────────────────

/// Status of the signed YARA rule feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRuleFeedStatusTerminal {
    Available,
    Unavailable,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRuleFeedStatusReason {
    NoIssue,
    DefinitionsUnavailable,
    InternalFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRuleFeedSource {
    Builtin,
    Feed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRuleFeedFreshness {
    Builtin,
    Fresh,
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRuleFeedConnectivity {
    NotChecked,
    Online,
    Offline,
    Rejected,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiRuleFeedStatus {
    pub terminal: FfiRuleFeedStatusTerminal,
    pub reason: FfiRuleFeedStatusReason,
    pub source: FfiRuleFeedSource,
    /// Installed bundle version, when a verified feed is active.
    pub bundle_version: Option<u32>,
    /// When the active feed bundle was built (Unix seconds).
    pub created_unix: Option<u64>,
    /// Number of compiled YARA rules currently active.
    pub rule_count: u64,
    pub freshness: FfiRuleFeedFreshness,
    /// True only for an authenticated signed emergency-disable manifest.
    pub emergency_disabled: bool,
    pub connectivity: FfiRuleFeedConnectivity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFeedOperationTerminal {
    Completed,
    Rejected,
    Offline,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFeedOperationReason {
    NoIssue,
    NotConfigured,
    PayloadTooLarge,
    InvalidSignatureEncoding,
    VerificationRejected,
    TransportOffline,
    StorageUnavailable,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiFeedOperationResult {
    pub terminal: FfiFeedOperationTerminal,
    pub reason: FfiFeedOperationReason,
    pub status: FfiRuleFeedStatus,
}

// ─────────────────────────────────────────────
// App-reset records (restore an app to first-launch state)
// ─────────────────────────────────────────────

/// A single resettable artifact (a file or directory tree of app state).
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiResetItem {
    /// Absolute path to the artifact.
    pub path: String,
    /// Bytes the artifact occupies.
    pub size: u64,
    /// Human label — the path's final component (e.g. "com.app.plist").
    pub label: String,
}

/// A reset tier and its items.
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiResetCategory {
    /// Stable tier id: "caches" | "saved_state" | "logs" | "preferences" | "user_data".
    pub id: String,
    pub items: Vec<FfiResetItem>,
    /// Total reclaimable bytes in this tier.
    pub total_size: u64,
    /// Whether this tier is safe to wipe without losing user data — the GUI
    /// pre-selects only these. Preferences and User Data are opt-in.
    pub is_safe_default: bool,
}

/// Dry-run preview of an app reset — every resettable item grouped by tier.
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiAppResetPreview {
    /// Opaque, one-shot capability required for execution or explicit revoke.
    pub capability_token: String,
    pub app_name: String,
    pub bundle_id: String,
    pub categories: Vec<FfiResetCategory>,
    /// Total reclaimable bytes across all tiers.
    pub total_size: u64,
    /// Advisory notes (e.g. "app is currently running").
    pub warnings: Vec<String>,
}

/// Result of executing an app reset (or dry-run).
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "app-store"), derive(uniffi::Record))]
pub struct FfiAppResetResult {
    pub bytes_freed: u64,
    pub items_cleaned: u32,
}

#[cfg(test)]
mod activity_event_tests {
    use super::*;
    use crate::activity::{ActivityEvent, ActivityKind};
    use crate::cleaner::DeletionMode;

    /// The sidebar's "moved to the Trash by Emerald" adds this up: what each recorded cleanup
    /// put in the Trash. The local details (paths, errors) never cross the FFI.
    #[test]
    fn a_recorded_trash_move_crosses_the_ffi_without_local_details() {
        let event = ActivityEvent {
            timestamp: 7,
            kind: ActivityKind::SystemJunk,
            label: "System Junk".into(),
            bytes_freed: 12,
            logical_bytes_removed: 9,
            available_capacity_delta: None,
            bytes_ready_to_reclaim: 5,
            mode: Some(DeletionMode::Trash),
            items_removed: 3,
            local_details: vec!["/Users/someone/private".into()],
        };
        let ffi = FfiActivityEvent::from(event);
        assert_eq!(ffi.bytes_ready_to_reclaim, 5);
        assert_eq!(
            (ffi.timestamp, ffi.kind.as_str(), ffi.label.as_str()),
            (7, "system_junk", "System Junk")
        );
        assert_eq!((ffi.bytes_freed, ffi.items_removed), (12, 3));
        assert!(!format!("{ffi:?}").contains("private"));
    }
}
