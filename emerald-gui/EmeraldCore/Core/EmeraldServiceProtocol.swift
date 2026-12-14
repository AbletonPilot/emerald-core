import Foundation
@preconcurrency import EmeraldRustFFI

extension FfiDiskAnalysisResult {
    var terminal: FfiScanTerminal { coverage.terminal }
    var issueReasons: [FfiScanIssueReason] { coverage.issueReasons }
}

/// Short-lived Rust authority minted from one actively accessed security-
/// scoped folder. Only the opaque ID and a safe display label may leave the
/// bridge; the selected path remains private to the bookmark store and Rust.
struct SelectedRootAuthorityGrant: Equatable, Sendable {
    let authorityID: String
    let safeLabel: String
    let isReadOnly: Bool

    init(authorityID: String, safeLabel: String, isReadOnly: Bool = false) {
        self.authorityID = authorityID
        self.safeLabel = safeLabel
        self.isReadOnly = isReadOnly
    }
}

/// Trusted boundary that converts an active security-scoped URL into a
/// revocable Rust authority. Views and view models receive only the opaque
/// grant and cannot submit an arbitrary path directly to the engine.
protocol SelectedRootAuthorityRegistering: Sendable {
    func registerSelectedRoot(scopedURL: URL) async throws -> SelectedRootAuthorityGrant
    func revokeSelectedRoot(authorityID: String)
}

/// Narrow production adapter for duplicate review and object-bound Trash
/// mutation. No caller-controlled filesystem root or path crosses it.
protocol DuplicateTaskService: Sendable {
    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy
    func findDuplicatesSelectedRoot(
        authorityId: String,
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> FfiDuplicateScanResult
    func cleanupDuplicatesSelectedRoot(
        authorityId: String,
        candidateIds: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult
    func chooseDuplicateKeeperSelectedRoot(
        authorityId: String,
        candidateId: String
    ) async throws -> FfiDuplicateGroup
}

/// Narrow production adapter for Similar Images review and object-bound Trash
/// mutation. The caller supplies one short-lived Rust authority and opaque
/// candidate IDs; raw filesystem paths are not part of this surface.
protocol SimilarImageTaskService: Sendable {
    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy
    func scanSimilarImagesSelectedRoot(
        authorityId: String,
        threshold: UInt32,
        minSize: UInt64,
        cancelToken: CancellationToken
    ) async throws -> SimilarImageReview
    func chooseSimilarImageKeeperSelectedRoot(
        authorityId: String,
        expectedReviewId: String,
        candidateId: String
    ) async throws -> SimilarImageReview
    func similarImageThumbnailSelectedRoot(
        authorityId: String,
        candidateId: String,
        maxDimension: UInt32
    ) async throws -> Data
    func cleanupSimilarImagesSelectedRoot(
        authorityId: String,
        expectedReviewId: String,
        candidateIds: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult
}

/// Narrow Rust boundary for Downloads review and recoverable cleanup. The
/// caller supplies one short-lived selected-root authority and opaque
/// candidate IDs; an implicit home directory and raw paths are not accepted.
protocol DownloadsTaskService: Sendable {
    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy
    func scanScreenshotsSelectedRoot(
        authorityId: String, callback: FfiProgressCallback, cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview
    func scanDownloadsSelectedRoot(
        authorityId: String,
        oldDays: UInt64,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview
    func cleanupSelectedStorage(
        authorityId: String,
        candidateIds: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult
}

extension DownloadsTaskService {
    /// Legacy/test adapters must explicitly implement the new scan to support
    /// it. Never fall back to a home-directory or Downloads scan.
    func scanScreenshotsSelectedRoot(
        authorityId: String, callback: FfiProgressCallback, cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview {
        throw FileAccessError.unavailable
    }
}

/// Narrow Rust boundary for App Store System Junk. A user-selected Library
/// authority is mandatory and public review rows contain opaque IDs only.
protocol SystemJunkTaskService: Sendable {
    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy
    /// `candidateIds` are deleted at once; `trashCandidateIds` ("Check first") go to the Trash.
    func cleanupSystemJunkSelectedRoot(
        authorityId: String,
        candidateIds: [String],
        trashCandidateIds: [String],
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkCleanupResult
    func scanSystemJunkSelectedRoot(
        authorityId: String,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkReview
    func cleanupSelectedStorage(
        authorityId: String,
        candidateIds: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult
}

/// Narrow Rust boundary for on-demand Malware operations. Every scan and
/// remediation call requires a short-lived selected-root authority; no raw
/// path or implicit home-directory scope is available to Swift.
protocol MalwareTaskService: Sendable {
    func malwareFeedStatus() async -> FfiRuleFeedStatus
    func scanThreatsSelectedRoot(
        authorityId: String,
        depth: FfiScanDepth,
        cancelToken: CancellationToken
    ) async throws -> FfiProtectionResult
    func describeThreatFindingsSelectedRoot(
        authorityId: String,
        findingIds: [String]
    ) async throws -> [FfiProtectionItemDisplay]
    func handleThreatSelectedRoot(
        authorityId: String,
        findingId: String,
        action: FfiQuarantineAction
    ) async -> FfiQuarantineResult
    func revokeThreatRemediationPreviews(findingIds: [String]) async -> UInt64
    func listQuarantinedItems() async throws -> [FfiQuarantineItem]
    func describeQuarantinedItems(itemIds: [String]) async -> [FfiProtectionItemDisplay]
    func handleQuarantinedItem(
        itemId: String,
        action: FfiQuarantineReviewAction
    ) async -> FfiQuarantineReviewResult
}

/// Abstraction over the Rust engine surface used by SwiftUI ViewModels.
///
/// Exists so view models can be unit-tested against a deterministic
/// `MockEmeraldEngine` instead of hitting the real UniFFI bridge — the
/// engine talks to the live filesystem / Mail.app / network /
/// LaunchServices, none of which are appropriate to drive from an
/// `EmeraldCoreTests` target.
///
/// ## Migration policy (Round B-1)
///
/// This protocol is being introduced incrementally. Each view-model
/// migration adds the methods it needs — that way every
/// addition lands with a passing test, and we never grow protocol
/// surface that no test exercises.
///
/// Add a method only when:
/// 1. A view model is about to migrate to DI for it, **and**
/// 2. The corresponding `MockEmeraldEngine` stub + a unit test land
///    in the same change.
///
/// ## Sendability
///
/// `EmeraldBridge` is already a `Sendable` final class — its underlying
/// Rust `EmeraldEngine` is internally synchronised with `Arc<Mutex<…>>`.
/// Any conforming type therefore inherits the `Sendable` requirement so
/// the protocol can flow across actor boundaries without ceremony.
protocol EmeraldServiceProtocol: Sendable, DuplicateTaskService, SimilarImageTaskService, DownloadsTaskService, MalwareTaskService {

    /// Core-owned deletion policy for a cleanup feature. Fixed-policy view
    /// models derive their FFI options and confirmation copy from this value.
    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy

    // MARK: - Menu Bar polling (consumed by MenuBarViewModel)

    /// Snapshot of CPU / memory / disk usage. Polled on a 5s cadence
    /// by the menu-bar dashboard.
    func getSystemInfo() async throws -> FfiSystemInfo

    /// Read-only CPU and memory rankings for the Performance workspace.
    /// The returned records intentionally expose no terminate/kill operation.
    func getResourceConsumers(limit: UInt32) async -> FfiResourceConsumers

    /// Battery health, charge level, time-remaining estimate. Polled
    /// every 60 seconds.
    func getBatteryInfo() async throws -> FfiBatteryInfo

    /// Wi-Fi / internet connectivity snapshot. Polled every 10s.
    func getNetworkStatus() async throws -> FfiNetworkStatus

    /// Connected USB / external-disk / disk-image inventory. Polled
    /// every 30s.
    func getConnectedDevices() async throws -> FfiDevicesSummary

    /// Junk-file scan. `fullScan` is retained for generated-binding
    /// compatibility; both values perform the same junk-only product scan.
    /// Space Lens and Large & Old Files are separate operations.
    func scanJunk(fullScan: Bool) async throws -> FfiScanResult

    // MARK: - Network Monitor (consumed by NetworkMonitorViewModel)

    /// Top network-consuming processes (cumulative bytes since boot),
    /// sorted by total bytes descending and capped at `limit`. Non-throwing —
    /// a transient `nettop` failure yields an empty list rather than an error
    /// so the panel keeps polling on its interval.
    func getTopNetworkProcesses(limit: UInt32) async -> [FfiProcessNetworkUsage]

    /// Per-interface cumulative traffic counters (bytes since boot) via
    /// `netstat -ib`, loopback excluded. Non-throwing for the same reason.
    /// The view model diffs consecutive snapshots to derive throughput.
    func getInterfaceTraffic() async -> [FfiNetworkTraffic]

    // MARK: - Tips (consumed by TipsViewModel)

    /// Optimization tips plus the overall system health score (0–100). The
    /// health score drives the Tips panel's hero gauge; the tips are the
    /// prioritized recommendation cards. Throws if the tips engine can't read
    /// the system snapshot.
    func getTipsReport() async throws -> FfiTipsReport

    // MARK: - Privacy / browser data (consumed by PrivacyViewModel)

    /// Detect installed browsers and report their privacy-data
    /// footprint (history, cookies, cache, etc.). Throws if Rust
    /// can't enumerate the LaunchServices catalogue.
    func scanBrowsers() async throws -> [FfiBrowserData]

    /// Whether the named browser is currently running. Used as a
    /// pre-flight before cleaning so the UI can offer the
    /// "Quit and Clean" dialog instead of silently failing on a
    /// locked database.
    func isBrowserRunningForClean(browser: FfiBrowser) async -> Bool

    /// Clean a browser's privacy data. The `opts` carry the
    /// "quit if running" decision the user made in the second-stage
    /// dialog — when `true`, the engine sends an AppleEvent quit
    /// and polls for the process to exit before deleting files.
    func cleanBrowserWithOptions(
        browser: FfiBrowser,
        opts: FfiPrivacyCleanOptions
    ) async throws -> FfiPrivacyCleanResult

    // MARK: - Uninstaller (consumed by UninstallerViewModel)

    /// Legacy best-effort top-level Applications inventory; not absence evidence.
    func listInstalledApps() async throws -> [FfiInstalledApp]
    /// Typed coverage of the two known roots; never proves global app removal.
    func scanApplicationInventory() async throws -> FfiApplicationInventoryResult

    /// Bundle IDs of apps not opened within the unused-app threshold
    /// window (180 days). Drives the Applications panel "Unused" filter
    /// chip. Backed by Spotlight's `kMDItemLastUsedDate` probe — apps with
    /// no Spotlight record (never opened) are intentionally excluded so a
    /// freshly-installed app doesn't appear in the unused list.
    func unusedAppBundleIds() async throws -> [String]

    /// Classify every installed app (vendor, code-signature, last-used) for the
    /// Uninstaller's Vendor / Unused / Unsigned filters. Returned keyed by
    /// `bundleId` so the caller joins it against ``listInstalledApps()``. Each
    /// entry runs one `codesign` plus a Spotlight probe — read-only.
    func classifyApps() async throws -> [FfiAppClassification]

    /// Uninstall the app with the given bundle ID. When
    /// `removeLeftovers` is `true`, the engine also walks the
    /// known support-file paths (`~/Library/Application Support/…`,
    /// `~/Library/Caches/…`, etc.) and removes them. Throws if the
    /// FDA prompt is denied or the bundle can't be located.
    func uninstallApp(previewToken: String, removeLeftovers: Bool) async throws -> FfiUninstallResult

    // MARK: - Applications panel (consumed by ApplicationsViewModel)

    /// Fresh update-availability check across Homebrew Cask, Mac App
    /// Store, and Sparkle. The result is also persisted for display-only
    /// offline fallback, but only this fresh call mints execution IDs. Non-throwing — the
    /// result encodes per-source counts so a partial failure (e.g.
    /// brew not installed) still yields the rest.
    func checkUpdatesCached(
        checkBrew: Bool,
        checkMas: Bool,
        checkSparkle: Bool
    ) async -> FfiUpdateCheckResult

    /// Unix timestamp (seconds since 1970) of the last update check.
    /// `0` if never checked. Surfaced in the Applications header to
    /// answer "when did we last verify these are up to date?".
    func lastUpdateCheckTimestamp() async -> UInt64

    /// Open the official App Store Updates UI. This handoff is free and
    /// never claims an app was updated.
    func handoffMacAppStore() async -> FfiAppUpdateResult

    /// Open the official macOS Software Update pane. This handoff never
    /// installs an operating-system update.
    func handoffOsUpdate() async -> FfiAppUpdateResult

    /// Dry-run uninstall to surface bytes-to-free, leftover-path count,
    /// and warnings (e.g. "App is currently running") *before* the user
    /// confirms. Throws if the bundle can't be resolved.
    func previewUninstall(inventoryId: String) async throws -> FfiUninstallPreview

    /// Explicitly invalidate an unused one-shot app-lifecycle preview.
    func revokeAppLifecyclePreview(token: String) async -> Bool

    /// Uninstall multiple apps in a single batch. The engine reports
    /// per-app success/failure inside `results` plus aggregate totals,
    /// so the UI can show "12 of 15 succeeded" without failing the
    /// whole batch on the first error.
    func uninstallBatch(
        previewTokens: [String],
        removeLeftovers: Bool
    ) async throws -> FfiBatchUninstallResult

    // MARK: - Files / Duplicates (consumed by DuplicatesViewModel)

    /// Generic cleanup — used by Duplicates / SystemJunk / Trash /
    /// Mail / Downloads. The `options` carry trash-vs-permanent,
    /// secure-delete, force, and dry-run flags. Throws if the engine
    /// can't reach the path or permission is denied.
    func cleanup(
        filePaths: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult

    // MARK: - Files / SystemJunk progress streaming
    //                      (consumed by SystemJunkViewModel)

    /// Junk-file scan with progress streaming — same compatibility semantics
    /// as ``scanJunk(fullScan:)`` but yields intermediate `FfiProgressInfo`
    /// ticks while walking the filesystem. Same
    /// non-async tuple shape as ``scanThreatsWithProgress``.
    func scanJunkWithProgress(
        fullScan: Bool,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiScanResult, Error>)

    /// Cleanup with progress streaming — same `options` semantics
    /// as ``cleanup(filePaths:options:)`` but yields per-file
    /// progress ticks. Used by every "review then clean" flow that
    /// wants a real progress bar instead of an indeterminate spinner.
    func cleanupWithProgressStream(
        filePaths: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiCleanupResult, Error>)

    // MARK: - Mail attachments (consumed by MailAttachmentsViewModel)

    /// Scan Mail.app attachments larger than `minSizeMb` MB.
    /// Throws if the selected-root authority is missing or Mail data is
    /// protected by macOS. The App Store build never requests broad access.
    func scanMailAttachments(minSizeMb: UInt64) async throws -> FfiMailScanResult

    // MARK: - Trash bins (consumed by TrashBinsViewModel)

    /// Enumerate every trash bin the engine can find — user `~/.Trash`
    /// plus per-volume `/Volumes/X/.Trashes/<uid>`. Throws if the
    /// volume scan can't list mountpoints.
    func scanTrash() async throws -> [FfiTrashBin]

    /// Empty every trash bin returned by ``scanTrash()`` permanently.
    /// Returns an aggregate `FfiCleanupResult` so the View can show
    /// the same freed-bytes summary other cleanup screens use.
    func emptyTrash() async throws -> FfiCleanupResult

    // MARK: - Dev Junk (consumed by DevJunkViewModel)

    /// Scan for reclaimable developer tool caches (Xcode DerivedData,
    /// CocoaPods, SwiftPM, npm/yarn/pnpm/bun, cargo, Go, Gradle) as
    /// directory-level aggregates with a per-category breakdown.
    func scanDevJunk() async throws -> FfiDevJunkScanResult

    /// Delete the given cache locations (re-validated server-side as dev
    /// caches). `dryRun` reports the would-be total without deleting.
    func cleanDevJunk(paths: [String], dryRun: Bool) async throws -> FfiDevJunkCleanResult

    // MARK: - Broken Login Items (consumed by BrokenLoginItemsViewModel)

    /// Scan the Background Task Management database for login items whose
    /// target executable or app bundle no longer exists. Detection only —
    /// safe removal of a BTM record is user-driven in System Settings.
    func scanBrokenLoginItems() async throws -> FfiBrokenLoginItemsResult

    // MARK: - Broken Preferences (consumed by BrokenPreferencesViewModel)

    /// Scan ~/Library/Preferences for corrupt plists via `plutil -lint`.
    func scanBrokenPreferences() async throws -> FfiBrokenPreferencesResult

    /// Remove the given corrupt plists (re-validated server-side). Routes to
    /// the Trash; `dryRun` reports the would-be total without deleting.
    func cleanBrokenPreferences(paths: [String], dryRun: Bool) async throws -> FfiBrokenPreferencesCleanResult

    // MARK: - iOS device backups (consumed by IosBackupsViewModel)

    /// Scan ~/Library/Application Support/MobileSync/Backup for local
    /// iOS/iPadOS device backups, largest first.
    func scanIosBackups() async throws -> FfiIosBackupResult

    // MARK: - Screenshots (consumed by ScreenshotsViewModel)

    /// Scan the Desktop and configured capture location for macOS screenshots.
    func scanScreenshots() async throws -> FfiScreenshotsResult

    // MARK: - Installers (consumed by InstallersViewModel)

    /// Scan ~/Downloads for installer files, flagging those whose app is already
    /// installed.
    func scanInstallers() async throws -> FfiInstallersResult

    /// Move the given installers to the Trash (re-validated server-side).
    /// Recoverable; `dryRun` reports the would-be total without touching anything.
    func cleanInstallers(paths: [String], dryRun: Bool) async throws -> FfiInstallersCleanResult

    // MARK: - Malware rule feed (consumed by MalwareFeedViewModel)

    /// Current status of the signed malware rule feed: built-in vs an installed
    /// bundle, version, build date, and active rule count. Re-verifies any
    /// installed bundle. Read-only, never throws.
    func malwareFeedStatus() async -> FfiRuleFeedStatus

    /// Fetch + install the latest signed rule bundle from the operator-configured
    /// default feed URLs, returning the new status. The download is length-capped
    /// and signature-verified before anything is persisted; a network,
    /// configuration, or verification failure leaves the current feed untouched
    /// and surfaces as an error.
    func updateMalwareFeedDefault() async -> FfiFeedOperationResult

    /// Remove any installed feed, reverting to the built-in rules.
    func clearMalwareFeed() async -> FfiFeedOperationResult

    // MARK: - Activity log (consumed by ActivityLogViewModel)

    /// The cleanup-history events recorded in the last `days` days, newest
    /// first. Read-only; corrupt lines are skipped by the core. The panel
    /// aggregates its own totals/breakdown from this single read for
    /// timeline↔summary consistency, so the core's `activity_summary` (used by
    /// the CLI) is intentionally not surfaced here.
    func scanActivityLog(days: UInt32) async throws -> [FfiActivityEvent]

    /// Erase the entire recorded activity history.
    func clearActivityLog() async throws

    // MARK: - Privacy traces (consumed by PrivacyTracesViewModel)

    /// Scan for non-browser privacy traces: recent-items shared file lists,
    /// the Messages preview cache, and chat-app (Slack/Discord) caches.
    func scanPrivacyTraces() async throws -> FfiPrivacyTraceResult

    /// Move the given traces to the Trash (re-validated server-side). Routes to
    /// the Trash (recoverable); `dryRun` reports the would-be total without
    /// touching anything.
    func cleanPrivacyTraces(paths: [String], dryRun: Bool) async throws -> FfiPrivacyTraceCleanResult

    // MARK: - Large & Old files (consumed by LargeOldFilesViewModel)

    /// Find files of at least `minSizeBytes` bytes inside a fresh opaque authority
    /// created from a user-selected security-scoped bookmark.
    func scanLargeFilesSelectedRoot(
        authorityId: String,
        minSizeBytes: UInt64,
        maxResults: UInt32,
        cancelToken: CancellationToken
    ) async throws -> FfiLargeFileScanResult

    /// Find files not accessed within `minAgeDays` days. Same scan
    /// roots as ``scanLargeFiles`` and the same `maxResults` cap.
    func scanOldFilesSelectedRoot(
        authorityId: String,
        minAgeDays: UInt64,
        maxResults: UInt32,
        cancelToken: CancellationToken
    ) async throws -> FfiLargeFileScanResult

    /// Combined scan: files that satisfy *both* the size threshold
    /// **and** the age threshold. Used by the "Large & Old" filter
    /// mode where the user wants to pinpoint stale space hogs.
    func scanLargeOldFilesSelectedRoot(
        authorityId: String,
        minSizeBytes: UInt64,
        minAgeDays: UInt64,
        maxResults: UInt32,
        cancelToken: CancellationToken
    ) async throws -> FfiLargeFileScanResult

    /// Consume only opaque candidates from the most recent selected-folder
    /// review. Raw filesystem paths are intentionally not accepted.
    func cleanupSelectedStorage(
        authorityId: String,
        candidateIds: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult

    // MARK: - Disk usage / Space Lens (consumed by SpaceLensViewModel)

    /// Walk a user-selected root or one opaque child node. No raw path crosses
    /// the Swift/Rust storage boundary.
    func analyzeSelectedRoot(
        authorityId: String,
        sourceReviewId: String?,
        nodeId: String?,
        maxDepth: UInt8,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiDiskAnalysisResult

    func dispatchSelectedStorageItemAction(
        authorityId: String,
        reviewId: String,
        nodeId: String,
        action: FfiStorageItemAction,
        callback: FfiStorageItemActionCallback
    ) async -> FfiStorageItemActionResult

    func dispatchLargeFileItemAction(
        authorityId: String,
        candidateId: String,
        action: FfiStorageItemAction,
        callback: FfiStorageItemActionCallback
    ) async -> FfiStorageItemActionResult

    /// Show a Large Files summary folder (VM, model store, library) in Finder.
    func dispatchLargeFileFolderAction(
        authorityId: String,
        folderId: String,
        action: FfiStorageItemAction,
        callback: FfiStorageItemActionCallback
    ) async -> FfiStorageItemActionResult

    /// Settings › Exclusions: every entry, newest first.
    func listAllExclusions() async throws -> [FfiExclusion]

    /// Exclude a file or folder the user picked in an open panel.
    func addExclusionPath(path: String) async throws -> FfiExclusionAdd

    func excludeLargeFileCandidate(authorityId: String, candidateId: String, folder: Bool) async throws -> FfiExclusionAdd

    func exclusionStatesSelectedRoot(authorityId: String) async throws -> [FfiExclusionState]

    func excludeSelectedStorageItem(
        authorityId: String,
        reviewId: String,
        nodeId: String
    ) async throws -> FfiStorageExclusion

    func listSelectedStorageExclusions(
        authorityId: String
    ) async throws -> [FfiStorageExclusion]

    func revokeSelectedStorageExclusion(exclusionId: String) async -> Bool

    func cleanupSpaceLensSelection(
        authorityId: String,
        reviewId: String,
        candidateIds: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiStorageCleanupResult

    /// A folder inside the last Storage scan, from the tree that scan kept; only a folder whose
    /// contents it did not keep is walked (once).
    func browseSelectedRoot(
        authorityId: String,
        sourceReviewId: String?,
        nodeId: String?,
        maxDepth: UInt8,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiDiskAnalysisResult

    /// The deletion preview of the chosen rows, captured right before the confirmation.
    func prepareSpaceLensCleanup(
        authorityId: String,
        reviewId: String,
        candidateIds: [String]
    ) async throws -> FfiStorageCleanupPreparation

    // MARK: - Cloud cleanup (consumed by CloudCleanupViewModel)

    /// Detect installed cloud providers (iCloud Drive, Google Drive,
    /// OneDrive, Dropbox) and report their footprint plus large/old
    /// file inventories. Throws if the engine can't enumerate the
    /// containers.
    func scanCloud() async throws -> FfiCloudScanResult

    /// Evict iCloud Drive files at `paths` from local storage —
    /// remote copies stay intact. Non-throwing because per-file
    /// failures are encoded inside `FfiCloudEvictResult.errors` so a
    /// partial-success batch still surfaces what was freed.
    func evictIcloudFiles(paths: [String]) async -> FfiCloudEvictResult
}

// MARK: - Protection presentation

// Security-relevant state remains typed across UniFFI. These exhaustive
// adapters are the only place where that state becomes display text.
extension FfiThreatType {
    var protectionLabel: String {
        switch self {
        case .adware: return String(localized: "malware.type.adware")
        case .malware: return String(localized: "malware.type.malware")
        case .potentiallyUnwantedApplication: return String(localized: "malware.type.pua")
        case .trojan: return String(localized: "malware.type.trojan")
        case .ransomware: return String(localized: "malware.type.ransomware")
        case .browserHijacker: return String(localized: "malware.type.browserHijacker")
        case .suspiciousAgent: return String(localized: "malware.type.suspiciousAgent")
        case .cryptominer: return String(localized: "malware.type.cryptominer")
        }
    }
}

extension FfiDetectionSignal {
    var protectionLabel: String {
        switch self {
        case .yara: return "YARA"
        case .gatekeeper: return "Gatekeeper"
        case .behavioralHeuristic: return String(localized: "malware.signal.behavioralHeuristic")
        case .xprotect: return "XProtect"
        case .emeraldSignature: return String(localized: "malware.signal.emeraldSignature")
        }
    }
}

extension FfiThreatReason {
    var protectionLabel: String {
        switch self {
        case .contentSignatureMatch: return String(localized: "malware.reason.contentSignature")
        case .platformTrustRejection: return String(localized: "malware.reason.platformTrust")
        case .behavioralRiskMatch: return String(localized: "malware.reason.behavioralRisk")
        case .platformDefinitionMatch: return String(localized: "malware.reason.platformDefinition")
        case .definitionMatch: return String(localized: "malware.reason.definition")
        }
    }
}

extension FfiThreatConfidence {
    var protectionLabel: String {
        switch self {
        case .low: return String(localized: "malware.confidence.low")
        case .medium: return String(localized: "malware.confidence.medium")
        case .high: return String(localized: "malware.confidence.high")
        }
    }
}

extension FfiProtectionStatus {
    var protectionLabel: String {
        switch self {
        case .clean: return String(localized: "malware.status.clean")
        case .threatsFound: return String(localized: "malware.status.threatsFound")
        case .incomplete: return String(localized: "malware.status.incomplete")
        }
    }
}

extension FfiScanTerminal {
    var protectionLabel: String {
        switch self {
        case .completed: return String(localized: "malware.terminal.completed")
        case .partial: return String(localized: "malware.terminal.partial")
        case .cancelled: return String(localized: "malware.terminal.cancelled")
        case .unsupported: return String(localized: "malware.terminal.unsupported")
        }
    }
}

extension FfiScanIssueReason {
    var protectionLabel: String {
        switch self {
        case .fileTooLarge: return String(localized: "File size limit reached")
        case .totalBytesExceeded: return String(localized: "Scan byte limit reached")
        case .entryBudgetExceeded: return String(localized: "File count limit reached")
        case .deadlineExceeded: return String(localized: "Scan time limit reached")
        case .archiveDepthExceeded: return String(localized: "Archive depth limit reached")
        case .archiveEntryBudgetExceeded: return String(localized: "Archive entry limit reached")
        case .archiveInspectionUnsupported: return String(localized: "Archive inspection unsupported")
        case .encryptedArchiveUnsupported: return String(localized: "Encrypted archive unsupported")
        case .permissionDenied: return String(localized: "Permission denied")
        case .inputUnavailable: return String(localized: "Input unavailable")
        case .identityChanged: return String(localized: "Item changed during scan")
        case .candidatePathBytesExceeded: return String(localized: "Candidate memory limit reached")
        case .findingLimitExceeded: return String(localized: "Finding display limit reached")
        }
    }
}

extension FfiQuarantineReason {
    var protectionLabel: String {
        switch self {
        case .actionNotAllowed: return String(localized: "malware.action.notAllowed")
        case .remediationFailed: return String(localized: "malware.action.remediationFailed")
        case .findingUnavailable: return String(localized: "malware.action.findingUnavailable")
        case .insufficientSpace:
            return String(localized: "protection.quarantine.insufficientSpace")
        }
    }
}

extension FfiQuarantineReviewReason {
    var protectionLabel: String {
        switch self {
        case .itemUnavailable: return String(localized: "malware.review.itemUnavailable")
        case .identityChanged: return String(localized: "malware.review.identityChanged")
        case .destinationOccupied: return String(localized: "malware.review.destinationOccupied")
        case .ignoreUnsupported: return String(localized: "malware.review.ignoreUnsupported")
        case .ignoreStateUnavailable: return String(localized: "malware.review.ignoreStateUnavailable")
        case .metadataRetained: return String(localized: "malware.review.metadataRetained")
        case .operationFailed: return String(localized: "malware.review.operationFailed")
        }
    }
}

extension FfiRuleFeedFreshness {
    var protectionLabel: String {
        switch self {
        case .builtin: return "built-in"
        case .fresh: return "fresh"
        case .stale: return "stale"
        }
    }
}

extension FfiRuleFeedConnectivity {
    var protectionLabel: String {
        switch self {
        case .notChecked: return "not checked"
        case .online: return "online"
        case .offline: return "offline"
        case .rejected: return "rejected"
        }
    }
}

extension FfiFeedOperationReason {
    var protectionLabel: String {
        switch self {
        case .noIssue: return "No issue"
        case .notConfigured: return "Feed not configured"
        case .payloadTooLarge: return "Feed payload too large"
        case .invalidSignatureEncoding: return "Invalid feed signature"
        case .verificationRejected: return "Feed verification rejected"
        case .transportOffline: return "Feed service offline"
        case .storageUnavailable: return "Feed storage unavailable"
        }
    }
}

/// The engine names findings it may not reveal by path "Detected item 3" or "Quarantined item 3",
/// in English; show them in the user's language.
enum EngineItemLabel {
    static func localized(_ label: String) -> String {
        for (prefix, key) in [("Detected item", "malware.label.detected"), ("Quarantined item", "malware.label.quarantined")]
        where label.hasPrefix(prefix) {
            let rest = label.dropFirst(prefix.count).trimmingCharacters(in: .whitespaces)
            if rest.isEmpty { return String(localized: String.LocalizationValue(key + ".plain")) }
            if let number = Int(rest) { return String(format: String(localized: String.LocalizationValue(key)), number) }
        }
        return label
    }
}

/// Test doubles that do not model the kept tree walk on every browse and admit every row.
extension EmeraldServiceProtocol {
    func browseSelectedRoot(
        authorityId: String,
        sourceReviewId: String?,
        nodeId: String?,
        maxDepth: UInt8,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiDiskAnalysisResult {
        try await analyzeSelectedRoot(authorityId: authorityId, sourceReviewId: sourceReviewId, nodeId: nodeId,
                                      maxDepth: maxDepth, callback: callback, cancelToken: cancelToken)
    }

    func prepareSpaceLensCleanup(authorityId: String, reviewId: String,
                                 candidateIds: [String]) async throws -> FfiStorageCleanupPreparation {
        FfiStorageCleanupPreparation(admittedIds: candidateIds, refusedIds: [])
    }
}
