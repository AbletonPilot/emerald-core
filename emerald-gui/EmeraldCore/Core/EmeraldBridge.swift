import Foundation
import os
@preconcurrency import EmeraldRustFFI

/// Thread-safe bridge to the Rust engine via UniFFI.
///
/// All blocking FFI calls are dispatched to `DispatchQueue.global()` (GCD)
/// instead of running on Swift's cooperative thread pool. This prevents
/// long-running Rust operations (duplicate scans, etc.) from
/// starving the cooperative pool and freezing the UI.
///
/// The actor serialization is intentionally removed — `EmeraldEngine` is
/// internally thread-safe (Rust `Arc<Mutex<…>>`), and GCD's unlimited
/// thread pool can run multiple FFI calls concurrently without blocking
/// the MainActor.
final class EmeraldBridge: Sendable {

    /// Shared singleton instance
    static let shared = EmeraldBridge()

    /// The underlying Rust engine instance (thread-safe via Rust internals)
    private let engine: EmeraldEngine

    private static let logger = Logger(
        subsystem: "com.emerald.core",
        category: "bridge"
    )

    private convenience init() {
        self.init(engine: EmeraldEngine())
    }

    /// A bridge over a given engine, e.g. one whose app-state folder is a test's own.
    init(engine: EmeraldEngine) {
        self.engine = engine
        Self.logger.info("EmeraldBridge initialized")
    }

    // MARK: - GCD Bridge Helper

    /// Execute a blocking FFI closure on a GCD background thread,
    /// keeping Swift's cooperative thread pool free for UI work.
    private func offload<T: Sendable>(
        _ label: String = #function,
        _ work: @Sendable @escaping () throws -> T
    ) async throws -> T {
        Self.logger.debug("FFI call started: \(label, privacy: .public)")
        return try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                do {
                    let result = try work()
                    Self.logger.debug("FFI call succeeded: \(label, privacy: .public)")
                    continuation.resume(returning: result)
                } catch {
                    Self.logger.error("FFI call failed: \(label, privacy: .public); detail redacted")
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    /// Non-throwing variant for FFI calls that don't throw.
    private func offloadNonThrowing<T: Sendable>(
        _ label: String = #function,
        _ work: @Sendable @escaping () -> T
    ) async -> T {
        Self.logger.debug("FFI call started: \(label, privacy: .public)")
        return await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                let result = work()
                Self.logger.debug("FFI call completed: \(label, privacy: .public)")
                continuation.resume(returning: result)
            }
        }
    }

    // MARK: - Selected Folder Authority

    /// The only production boundary allowed to pass a security-scoped path
    /// into Rust. Callers receive an opaque, short-lived authority instead of
    /// the path, and Rust retains the verified directory descriptor.
    func registerSelectedRoot(scopedURL: URL) async throws -> SelectedRootAuthorityGrant {
        let scopedPath = scopedURL.path
        let authority = try await offload("registerSelectedRoot") { [engine] in
            try engine.registerSelectedRoot(scopedPath: scopedPath)
        }
        return SelectedRootAuthorityGrant(
            authorityID: authority.authorityId,
            safeLabel: authority.safeLabel,
            isReadOnly: authority.isReadOnly
        )
    }

    /// Resolve an opaque installed-app inventory ID and reveal only the exact
    /// directory object Rust revalidates immediately before this callback.
    func dispatchInstalledAppFinderHandoff(
        inventoryID: String,
        callback: FfiStorageItemActionCallback
    ) async -> FfiStorageItemActionResult {
        await offloadNonThrowing("dispatchInstalledAppFinderHandoff") { [engine] in
            do {
                return try engine.dispatchInstalledAppFinderHandoff(
                    inventoryId: inventoryID,
                    callback: callback
                )
            } catch {
                return FfiStorageItemActionResult(
                    terminal: .rejected,
                    reason: .inputUnavailable
                )
            }
        }
    }

    /// Resolve a current opaque inventory ID in Rust, then load AppKit icon
    /// data from only that revalidated bundle. A stale ID yields no icon.
    func installedAppIconData(inventoryID: String) async -> Data? {
        try? await offload("loadInstalledAppIcon") { [engine] in
            try engine.loadInstalledAppIcon(
                inventoryId: inventoryID,
                callback: NativeInstalledAppIconCallback()
            )
        }
    }

    /// Revocation is intentionally synchronous so `ScopedAccessCoordinator`
    /// can place it in `defer` beside `stopAccessingSecurityScopedResource()`.
    func revokeSelectedRoot(authorityID: String) {
        _ = engine.revokeSelectedRoot(authorityId: authorityID)
    }

    // MARK: - System Information

    /// Get current system info (CPU, RAM, disk, battery)
    func getSystemInfo() async throws -> FfiSystemInfo {
        try await offload { [engine] in try engine.getSystemInfo() }
    }

    /// Read-only per-process CPU and memory rankings. This endpoint is kept
    /// separate from the core's process-control APIs so the App Store surface
    /// cannot accidentally grow a quit/kill action.
    func getResourceConsumers(limit: UInt32) async -> FfiResourceConsumers {
        await offloadNonThrowing { [engine] in
            engine.getResourceConsumers(limit: limit)
        }
    }

    // MARK: - Scanning

    /// Run a junk file scan
    func scanJunk(fullScan: Bool) async throws -> FfiScanResult {
        try await offload { [engine] in try engine.scanJunk(fullScan: fullScan) }
    }

    /// Scan all browsers for privacy-sensitive data
    func scanBrowsers() async throws -> [FfiBrowserData] {
        try await offload { [engine] in try engine.scanBrowsers() }
    }

    /// Scan mail attachments
    func scanMailAttachments(minSizeMb: UInt64) async throws -> FfiMailScanResult {
        try await offload { [engine] in try engine.scanMailAttachments(minSizeMb: minSizeMb) }
    }

    func scanLargeOldFilesSelectedRoot(authorityId: String, minSizeBytes: UInt64, minAgeDays: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try await offload { [engine] in
            try engine.scanLargeOldFilesSelectedRoot(authorityId: authorityId, minSizeBytes: minSizeBytes, minAgeDays: minAgeDays, maxResults: maxResults, cancelToken: cancelToken)
        }
    }

    func scanLargeFilesSelectedRoot(authorityId: String, minSizeBytes: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try await offload { [engine] in
            try engine.scanLargeFilesSelectedRoot(authorityId: authorityId, minSizeBytes: minSizeBytes, maxResults: maxResults, cancelToken: cancelToken)
        }
    }

    func scanOldFilesSelectedRoot(authorityId: String, minAgeDays: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try await offload { [engine] in
            try engine.scanOldFilesSelectedRoot(authorityId: authorityId, minAgeDays: minAgeDays, maxResults: maxResults, cancelToken: cancelToken)
        }
    }

    func cleanupSelectedStorage(authorityId: String, candidateIds: [String], options: FfiCleanupOptions, feature: FfiFeature) async throws -> FfiCleanupResult {
        try await offload { [engine] in
            try engine.cleanupSelectedStorage(authorityId: authorityId, candidateIds: candidateIds, options: options, feature: feature)
        }
    }

    /// Review only one actively authorized user-selected folder. Results use
    /// opaque candidate IDs and safe labels; no path leaves Rust.
    func scanDownloadsSelectedRoot(
        authorityId: String,
        oldDays: UInt64,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview {
        try await offload { [engine] in
            try engine.scanDownloadsSelectedRoot(
                authorityId: authorityId,
                oldDays: oldDays,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }

    func scanScreenshotsSelectedRoot(
        authorityId: String, callback: FfiProgressCallback, cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview {
        try await offload { [engine] in
            try engine.scanScreenshotsSelectedRoot(
                authorityId: authorityId, callback: callback, cancelToken: cancelToken
            )
        }
    }

    func cleanupSystemJunkSelectedRoot(
        authorityId: String,
        candidateIds: [String],
        trashCandidateIds: [String],
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkCleanupResult {
        try await offload { [engine] in
            try engine.cleanupSystemJunkSelectedRoot(
                authorityId: authorityId,
                candidateIds: candidateIds,
                trashCandidateIds: trashCandidateIds,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }

    func scanSystemJunkSelectedRoot(
        authorityId: String,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkReview {
        try await offload { [engine] in
            try engine.scanSystemJunkSelectedRoot(
                authorityId: authorityId,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }

    /// Scan for developer tool caches
    func scanDevJunk() async throws -> FfiDevJunkScanResult {
        try await offload { [engine] in try engine.scanDevJunk() }
    }

    /// Delete selected developer caches
    func cleanDevJunk(paths: [String], dryRun: Bool) async throws -> FfiDevJunkCleanResult {
        try await offload { [engine] in try engine.cleanDevJunk(paths: paths, dryRun: dryRun) }
    }

    /// Scan for broken (orphaned) login items in the BTM database
    func scanBrokenLoginItems() async throws -> FfiBrokenLoginItemsResult {
        try await offload { [engine] in try engine.scanBrokenLoginItems() }
    }

    /// Scan for corrupt preference plists
    func scanBrokenPreferences() async throws -> FfiBrokenPreferencesResult {
        throw FileAccessError.unavailable
    }

    func scanBrokenPreferencesSelectedRoot(authorityID: String, cancelToken: CancellationToken) async throws -> FfiSelectedPreferencesReview {
        try await offload { [engine] in
            try engine.scanBrokenPreferencesSelectedRoot(authorityId: authorityID, cancelToken: cancelToken)
        }
    }

    func validateBrokenPreferencesReview(authorityID: String, reviewID: String) async throws -> Bool {
        try await offload { [engine] in
            try engine.validateBrokenPreferencesReview(authorityId: authorityID, reviewId: reviewID)
        }
    }

    /// Remove selected corrupt preference plists (to Trash)
    func cleanBrokenPreferences(paths: [String], dryRun: Bool) async throws -> FfiBrokenPreferencesCleanResult {
        try await offload { [engine] in try engine.cleanBrokenPreferences(paths: paths, dryRun: dryRun) }
    }

    /// Scan for local iOS/iPadOS device backups
    func scanIosBackups() async throws -> FfiIosBackupResult {
        try await offload { [engine] in try engine.scanIosBackups() }
    }

    /// Legacy protocol compatibility only. App Store scans require a selected root.
    func scanScreenshots() async throws -> FfiScreenshotsResult {
        throw FileAccessError.unavailable
    }

    /// Scan ~/Downloads for installers whose app is already installed
    func scanInstallers() async throws -> FfiInstallersResult {
        try await offload { [engine] in try engine.scanInstallers() }
    }

    /// Move selected installers to the Trash
    func cleanInstallers(paths: [String], dryRun: Bool) async throws -> FfiInstallersCleanResult {
        try await offload { [engine] in try engine.cleanInstallers(paths: paths, dryRun: dryRun) }
    }

    /// Current signed malware rule-feed status (read-only)
    func malwareFeedStatus() async -> FfiRuleFeedStatus {
        await offloadNonThrowing { [engine] in engine.malwareFeedStatus() }
    }

    /// Fetch + install the latest rule bundle from the configured default feed URLs
    func updateMalwareFeedDefault() async -> FfiFeedOperationResult {
        await offloadNonThrowing { [engine] in engine.updateMalwareFeedDefault() }
    }

    /// Remove any installed feed, reverting to built-in rules
    func clearMalwareFeed() async -> FfiFeedOperationResult {
        await offloadNonThrowing { [engine] in engine.clearMalwareFeed() }
    }

    /// Cleanup-history events over the last `days` days (newest first)
    func scanActivityLog(days: UInt32) async throws -> [FfiActivityEvent] {
        try await offload { [engine] in try engine.scanActivityLog(days: days) }
    }

    /// Erase the entire recorded activity history
    func clearActivityLog() async throws {
        try await offload { [engine] in try engine.clearActivityLog() }
    }

    /// Scan for non-browser privacy traces
    func scanPrivacyTraces() async throws -> FfiPrivacyTraceResult {
        try await offload { [engine] in try engine.scanPrivacyTraces() }
    }

    /// Move selected privacy traces to the Trash
    func cleanPrivacyTraces(paths: [String], dryRun: Bool) async throws -> FfiPrivacyTraceCleanResult {
        try await offload { [engine] in try engine.cleanPrivacyTraces(paths: paths, dryRun: dryRun) }
    }

    // MARK: - Cleanup

    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        engine.deletionPolicy(feature: feature)
    }

    /// Delete specified files with options
    func cleanup(
        filePaths: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult {
        try await offload { [engine] in
            try engine.cleanup(filePaths: filePaths, options: options, feature: feature)
        }
    }

    /// Delete files with progress and cancellation
    func cleanupWithProgress(
        filePaths: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiCleanupResult {
        try await offload { [engine] in
            try engine.cleanupWithProgress(
                filePaths: filePaths,
                options: options,
                feature: feature,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }

    /// Empty all trash bins
    func emptyTrash() async throws -> FfiCleanupResult {
        try await offload { [engine] in try engine.emptyTrash() }
    }

    // MARK: - Applications

    /// List installed applications
    func listInstalledApps() async throws -> [FfiInstalledApp] {
        try await offload { [engine] in try engine.listInstalledApps() }
    }

    func scanApplicationInventory() async throws -> FfiApplicationInventoryResult {
        try await offload { [engine] in try engine.scanApplicationInventory() }
    }

    /// Bundle IDs of apps not opened within the unused-app threshold
    /// window. Backed by Spotlight's `kMDItemLastUsedDate` via the native
    /// `MDItemCopyAttribute` probe.
    func unusedAppBundleIds() async throws -> [String] {
        try await offload { [engine] in try engine.unusedAppBundleIds() }
    }

    /// Classify installed apps (vendor / signature / last-used) for the
    /// Uninstaller filters. Runs one `codesign` + Spotlight probe per app on a
    /// background thread.
    func classifyApps() async throws -> [FfiAppClassification] {
        try await offload { [engine] in try engine.classifyApps() }
    }

    /// Uninstall an application
    func uninstallApp(previewToken: String, removeLeftovers: Bool) async throws -> FfiUninstallResult {
        try await offload { [engine] in try engine.uninstallApp(previewToken: previewToken, removeLeftovers: removeLeftovers) }
    }

    /// Scan safe related-data labels for one exact opaque app inventory item.
    func scanAppLeftovers(inventoryID: String) async throws -> FfiAppLeftovers {
        // UniFFI retains the legacy argument label until the next scheduled
        // binding refresh; Rust interprets this value only as an inventory ID.
        try await offload { [engine] in try engine.scanAppLeftovers(bundleId: inventoryID) }
    }

    func scanApplicationRelatedSelectedRoot(
        inventoryID: String,
        authorityID: String,
        cancelToken: CancellationToken
    ) async throws -> FfiApplicationRelatedScanResult {
        do {
            return try await offload { [engine] in
                try engine.scanApplicationRelatedSelectedRoot(
                    inventoryId: inventoryID,
                    authorityId: authorityID,
                    cancelToken: cancelToken
                )
            }
        } catch {
            #if DEBUG
            Self.logger.error("Related-data scan error code: \(Self.relatedScanErrorCode(error), privacy: .public)")
            #endif
            throw error
        }
    }

    func prepareApplicationRelatedTrashSelection(
        authorityID: String, scanID: String, inventoryID: String,
        grantID: String, candidateIDs: [String]
    ) async throws -> FfiApplicationRelatedTrashSelection {
        try await offload { [engine] in
            try engine.prepareApplicationRelatedTrashSelection(
                authorityId: authorityID, scanId: scanID, inventoryId: inventoryID,
                grantId: grantID, candidateIds: candidateIDs
            )
        }
    }

    func executeApplicationRelatedTrashSelection(
        authorityID: String, confirmationID: String, inventoryID: String,
        grantID: String, cancelToken: CancellationToken
    ) async throws -> FfiApplicationRelatedTrashResult {
        try await offload { [engine] in
            try engine.executeApplicationRelatedTrashSelection(
                authorityId: authorityID, confirmationId: confirmationID,
                inventoryId: inventoryID, grantId: grantID, cancelToken: cancelToken,
                runningStateObserver: NativeApplicationRunningStateCallback()
            )
        }
    }

    func cancelApplicationRelatedTrashSelection(confirmationID: String) async {
        await offloadNonThrowing { [engine] in
            engine.cancelApplicationRelatedTrashSelection(confirmationId: confirmationID)
        }
    }

    #if DEBUG
    /// Logs only a typed category, never UniFFI messages or filesystem paths.
    static func relatedScanErrorCode(_ error: Error) -> String {
        guard let error = error as? EmeraldError else { return "non-ffi" }
        switch error {
        case .InputUnavailable: return "input-unavailable"
        case .IdentityChanged: return "identity-changed"
        case .PermissionDenied: return "permission-denied"
        case .NotFound: return "not-found"
        case .ScanFailed: return "scan-failed"
        case .CleanupFailed: return "cleanup-failed"
        case .InternalError: return "internal-error"
        }
    }
    #endif

    /// Check for app updates
    func checkUpdates(checkBrew: Bool, checkMas: Bool, checkSparkle: Bool) async -> FfiUpdateCheckResult {
        await offloadNonThrowing { [engine] in engine.checkUpdates(checkBrew: checkBrew, checkMas: checkMas, checkSparkle: checkSparkle) }
    }

    func handoffMacAppStore() async -> FfiAppUpdateResult {
        await offloadNonThrowing { [engine] in engine.handoffMacAppStore() }
    }

    func handoffOsUpdate() async -> FfiAppUpdateResult {
        await offloadNonThrowing { [engine] in engine.handoffOsUpdate() }
    }

    /// Preview a thorough uninstall (dry-run)
    func previewUninstall(inventoryId: String) async throws -> FfiUninstallPreview {
        try await offload { [engine] in try engine.previewUninstall(inventoryId: inventoryId) }
    }

    /// Execute a thorough uninstall (app + all leftovers)
    func executeThoroughUninstall(previewToken: String) async throws -> FfiUninstallExecResult {
        try await offload { [engine] in try engine.executeThoroughUninstall(previewToken: previewToken) }
    }

    func revokeAppLifecyclePreview(token: String) async -> Bool {
        await offloadNonThrowing { [engine] in engine.revokeAppLifecyclePreview(token: token) }
    }

    /// Batch uninstall multiple apps
    func uninstallBatch(previewTokens: [String], removeLeftovers: Bool) async throws -> FfiBatchUninstallResult {
        try await offload { [engine] in try engine.uninstallBatch(previewTokens: previewTokens, removeLeftovers: removeLeftovers) }
    }

    /// Fresh discovery that also refreshes the display-only cache.
    func checkUpdatesCached(checkBrew: Bool, checkMas: Bool, checkSparkle: Bool) async -> FfiUpdateCheckResult {
        await offloadNonThrowing { [engine] in engine.checkUpdatesCached(checkBrew: checkBrew, checkMas: checkMas, checkSparkle: checkSparkle) }
    }

    /// Get cached update results (any age, for offline fallback)
    func getCachedUpdates() async -> FfiUpdateCacheInfo? {
        await offloadNonThrowing { [engine] in engine.getCachedUpdates() }
    }

    /// Unix timestamp of the last update check
    func lastUpdateCheckTimestamp() async -> UInt64 {
        await offloadNonThrowing { [engine] in engine.lastUpdateCheckTimestamp() }
    }

    // MARK: - Startup Items

    /// List startup/login items
    func listStartupItems() async throws -> [FfiStartupItem] {
        try await offload { [engine] in try engine.listStartupItems() }
    }

    // MARK: - Protection

    /// Handle a detected threat through a scan-scoped opaque capability bound
    /// to the same user-selected root.
    func handleThreatSelectedRoot(
        authorityId: String,
        findingId: String,
        action: FfiQuarantineAction
    ) async -> FfiQuarantineResult {
        await offloadNonThrowing { [engine] in
            engine.handleThreatSelectedRoot(
                authorityId: authorityId,
                findingId: findingId,
                action: action
            )
        }
    }

    func revokeThreatRemediationPreviews(findingIds: [String]) async -> UInt64 {
        await offloadNonThrowing { [engine] in
            engine.revokeThreatRemediationPreviews(findingIds: findingIds)
        }
    }

    func listQuarantinedItems() async throws -> [FfiQuarantineItem] {
        try await offload { [engine] in try engine.listQuarantinedItems() }
    }

    func describeQuarantinedItems(itemIds: [String]) async -> [FfiProtectionItemDisplay] {
        await offloadNonThrowing { [engine] in
            engine.describeQuarantinedItems(itemIds: itemIds)
        }
    }

    func handleQuarantinedItem(
        itemId: String,
        action: FfiQuarantineReviewAction
    ) async -> FfiQuarantineReviewResult {
        await offloadNonThrowing { [engine] in
            engine.handleQuarantinedItem(itemId: itemId, action: action)
        }
    }

    // MARK: - Privacy

    /// Clean browser privacy data (default options — running browsers
    /// short-circuit to `BlockedByRunning`).
    func cleanBrowser(browser: FfiBrowser) async throws -> FfiPrivacyCleanResult {
        try await offload { [engine] in try engine.cleanBrowser(browser: browser) }
    }

    /// Clean browser privacy data with explicit Quit-and-retry options.
    /// Pass `FfiPrivacyCleanOptions(quitIfRunning: true, waitAfterQuitMs: 3000)`
    /// after the user confirms the "Quit and Clean?" dialog.
    func cleanBrowserWithOptions(
        browser: FfiBrowser,
        opts: FfiPrivacyCleanOptions
    ) async throws -> FfiPrivacyCleanResult {
        try await offload { [engine] in
            try engine.cleanBrowserWithOptions(browser: browser, opts: opts)
        }
    }

    /// Cheap pre-flight running check — used to decide whether to render
    /// the Quit-and-retry confirmation dialog before issuing the clean.
    /// Never throws; failures probe as `false` (conservative).
    func isBrowserRunningForClean(browser: FfiBrowser) async -> Bool {
        await offloadNonThrowing { [engine] in
            engine.isBrowserRunningForClean(browser: browser)
        }
    }

    /// Send a graceful Quit AppleEvent to the browser. Most callers should
    /// prefer ``cleanBrowserWithOptions(browser:opts:)`` with
    /// `quitIfRunning: true`, which handles the polling internally.
    func quitBrowserForClean(browser: FfiBrowser) async throws {
        try await offload { [engine] in
            try engine.quitBrowserForClean(browser: browser)
        }
    }

    // MARK: - Disk Analysis

    func analyzeSelectedRoot(
        authorityId: String,
        sourceReviewId: String?,
        nodeId: String?,
        maxDepth: UInt8,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiDiskAnalysisResult {
        try await offload { [engine] in
            try engine.analyzeSelectedRoot(
                authorityId: authorityId,
                sourceReviewId: sourceReviewId,
                nodeId: nodeId,
                maxDepth: maxDepth,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }

    func dispatchSelectedStorageItemAction(
        authorityId: String,
        reviewId: String,
        nodeId: String,
        action: FfiStorageItemAction,
        callback: FfiStorageItemActionCallback
    ) async -> FfiStorageItemActionResult {
        do {
            return try await offload { [engine] in
                try engine.dispatchSelectedStorageItemAction(
                    authorityId: authorityId,
                    reviewId: reviewId,
                    nodeId: nodeId,
                    action: action,
                    callback: callback
                )
            }
        } catch {
            return FfiStorageItemActionResult(
                terminal: .rejected,
                reason: .inputUnavailable
            )
        }
    }

    func listAllExclusions() async throws -> [FfiExclusion] {
        try await offload { [engine] in try engine.listExclusions() }
    }

    func addExclusionPath(path: String) async throws -> FfiExclusionAdd {
        try await offload { [engine] in try engine.addExclusionPath(path: path) }
    }

    func excludeLargeFileCandidate(authorityId: String, candidateId: String, folder: Bool) async throws -> FfiExclusionAdd {
        try await offload { [engine] in
            try engine.excludeLargeFileCandidate(authorityId: authorityId, candidateId: candidateId, folder: folder)
        }
    }

    func exclusionStatesSelectedRoot(authorityId: String) async throws -> [FfiExclusionState] {
        try await offload { [engine] in try engine.exclusionStatesSelectedRoot(authorityId: authorityId) }
    }

    func dispatchLargeFileItemAction(
        authorityId: String,
        candidateId: String,
        action: FfiStorageItemAction,
        callback: FfiStorageItemActionCallback
    ) async -> FfiStorageItemActionResult {
        do {
            return try await offload { [engine] in
                try engine.dispatchLargeFileItemAction(
                    authorityId: authorityId,
                    candidateId: candidateId,
                    action: action,
                    callback: callback
                )
            }
        } catch {
            return FfiStorageItemActionResult(terminal: .rejected, reason: .inputUnavailable)
        }
    }

    func dispatchLargeFileFolderAction(
        authorityId: String,
        folderId: String,
        action: FfiStorageItemAction,
        callback: FfiStorageItemActionCallback
    ) async -> FfiStorageItemActionResult {
        do {
            return try await offload { [engine] in
                try engine.dispatchLargeFileFolderAction(
                    authorityId: authorityId,
                    folderId: folderId,
                    action: action,
                    callback: callback
                )
            }
        } catch {
            return FfiStorageItemActionResult(terminal: .rejected, reason: .inputUnavailable)
        }
    }

    func excludeSelectedStorageItem(
        authorityId: String,
        reviewId: String,
        nodeId: String
    ) async throws -> FfiStorageExclusion {
        try await offload { [engine] in
            try engine.excludeSelectedStorageItem(
                authorityId: authorityId,
                reviewId: reviewId,
                nodeId: nodeId
            )
        }
    }

    func listSelectedStorageExclusions(
        authorityId: String
    ) async throws -> [FfiStorageExclusion] {
        try await offload { [engine] in
            try engine.listSelectedStorageExclusions(authorityId: authorityId)
        }
    }

    func revokeSelectedStorageExclusion(exclusionId: String) async -> Bool {
        await offloadNonThrowing { [engine] in
            engine.revokeSelectedStorageExclusion(exclusionId: exclusionId)
        }
    }

    func cleanupSpaceLensSelection(
        authorityId: String,
        reviewId: String,
        candidateIds: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiStorageCleanupResult {
        try await offload { [engine] in
            try engine.cleanupSpaceLensSelection(
                authorityId: authorityId,
                reviewId: reviewId,
                candidateIds: candidateIds,
                options: options
            )
        }
    }

    func browseSelectedRoot(
        authorityId: String,
        sourceReviewId: String?,
        nodeId: String?,
        maxDepth: UInt8,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiDiskAnalysisResult {
        try await offload { [engine] in
            try engine.browseSelectedRoot(
                authorityId: authorityId,
                sourceReviewId: sourceReviewId,
                nodeId: nodeId,
                maxDepth: maxDepth,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }

    func prepareSpaceLensCleanup(
        authorityId: String,
        reviewId: String,
        candidateIds: [String]
    ) async throws -> FfiStorageCleanupPreparation {
        try await offload { [engine] in
            try engine.prepareSpaceLensCleanup(authorityId: authorityId, reviewId: reviewId, candidateIds: candidateIds)
        }
    }

    // MARK: - Cloud

    /// Detect cloud storage providers
    func detectCloudProviders() async throws -> [FfiCloudProvider] {
        throw FileAccessError.unavailable
    }

    /// Scan cloud storage
    func scanCloud() async throws -> FfiCloudScanResult {
        try await offload { [engine] in try engine.scanCloud() }
    }

    /// Evict iCloud files
    func evictIcloudFiles(paths: [String]) async -> FfiCloudEvictResult {
        await offloadNonThrowing { [engine] in engine.evictIcloudFiles(paths: paths) }
    }

    // MARK: - Duplicates

    func findDuplicatesSelectedRoot(
        authorityId: String,
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> FfiDuplicateScanResult {
        try await offload { [engine] in
            try engine.findDuplicatesSelectedRoot(
                authorityId: authorityId,
                minSizeBytes: minSizeBytes,
                cancelToken: cancelToken
            )
        }
    }

    func cleanupDuplicatesSelectedRoot(
        authorityId: String,
        candidateIds: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        try await offload { [engine] in
            try engine.cleanupDuplicatesSelectedRoot(
                authorityId: authorityId,
                candidateIds: candidateIds,
                options: options
            )
        }
    }

    func chooseDuplicateKeeperSelectedRoot(
        authorityId: String,
        candidateId: String
    ) async throws -> FfiDuplicateGroup {
        try await offload { [engine] in
            try engine.chooseDuplicateKeeperSelectedRoot(authorityId: authorityId, candidateId: candidateId)
        }
    }

    // MARK: - Similar Images

    func scanSimilarImagesSelectedRoot(
        authorityId: String,
        threshold: UInt32,
        minSize: UInt64,
        cancelToken: CancellationToken
    ) async throws -> SimilarImageReview {
        try await offload { [engine] in
            try engine.scanSimilarImagesReviewSelectedRoot(
                authorityId: authorityId,
                threshold: threshold,
                minSize: minSize,
                cancelToken: cancelToken
            )
        }
    }

    func chooseSimilarImageKeeperSelectedRoot(
        authorityId: String,
        expectedReviewId: String,
        candidateId: String
    ) async throws -> SimilarImageReview {
        try await offload { [engine] in
            try engine.chooseSimilarImageKeeperSelectedRoot(
                authorityId: authorityId, expectedReviewId: expectedReviewId, candidateId: candidateId
            )
        }
    }

    func similarImageThumbnailSelectedRoot(
        authorityId: String,
        candidateId: String,
        maxDimension: UInt32
    ) async throws -> Data {
        try await offload { [engine] in
            try engine.similarImageThumbnailSelectedRoot(
                authorityId: authorityId,
                candidateId: candidateId,
                maxDimension: maxDimension
            )
        }
    }

    func cleanupSimilarImagesSelectedRoot(
        authorityId: String,
        expectedReviewId: String,
        candidateIds: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        try await offload { [engine] in
            try engine.cleanupSimilarImagesReviewSelectedRoot(
                authorityId: authorityId,
                expectedReviewId: expectedReviewId,
                candidateIds: candidateIds,
                options: options
            )
        }
    }

    // MARK: - Extensions

    /// Scan installed extensions
    func scanExtensions() async throws -> FfiExtensionsScanResult {
        try await offload { [engine] in try engine.scanExtensions() }
    }

    /// Remove an extension
    func removeExtension(extensionPath: String) async throws {
        _ = try await offload { [engine] in try engine.removeExtension(extensionPath: extensionPath) }
    }

    // MARK: - Trash

    /// Scan trash bins
    func scanTrash() async throws -> [FfiTrashBin] {
        try await offload { [engine] in try engine.scanTrash() }
    }

    // MARK: - Tips

    /// Get optimization tips
    func getTips() async throws -> [FfiTip] {
        try await offload { [engine] in try engine.getTips() }
    }

    /// Get optimization tips plus the overall health score (Tips panel).
    func getTipsReport() async throws -> FfiTipsReport {
        try await offload { [engine] in try engine.getTipsReport() }
    }

    // MARK: - Network

    /// Get network status
    func getNetworkStatus() async throws -> FfiNetworkStatus {
        try await offload { [engine] in try engine.getNetworkStatus() }
    }

    // MARK: - Network Monitor

    /// Top network-consuming processes. Spawns `nettop` on the engine side
    /// (~200–500 ms) so it is offloaded off the main actor; non-throwing —
    /// failure yields an empty list.
    func getTopNetworkProcesses(limit: UInt32) async -> [FfiProcessNetworkUsage] {
        await offloadNonThrowing { [engine] in engine.getTopNetworkProcesses(limit: limit) }
    }

    /// Per-interface cumulative traffic counters via `netstat -ib`.
    func getInterfaceTraffic() async -> [FfiNetworkTraffic] {
        await offloadNonThrowing { [engine] in engine.getInterfaceTraffic() }
    }

    // MARK: - Battery

    /// Get battery info
    func getBatteryInfo() async throws -> FfiBatteryInfo {
        try await offload { [engine] in try engine.getBatteryInfo() }
    }

    // MARK: - Connected Devices

    /// Get connected external devices summary
    func getConnectedDevices() async throws -> FfiDevicesSummary {
        try await offload { [engine] in try engine.getConnectedDevices() }
    }

    // MARK: - Progress-Aware Operations

    /// Scan junk files with real-time progress reporting via ``ProgressTracker``.
    ///
    /// Returns an `AsyncStream` of progress events and a `Task` for the final result.
    /// The stream yields `FfiProgressInfo` during scanning and terminates when the
    /// operation completes. The `CancellationToken` allows cooperative cancellation
    /// from both the Swift UI and the Rust engine.
    ///
    /// - Parameters:
    ///   - fullScan: Compatibility flag; System Junk is always junk-only.
    ///   - cancelToken: Token to request cancellation from any thread.
    /// - Returns: Tuple of (progress stream, result task).
    func scanJunkWithProgress(
        fullScan: Bool,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiScanResult, Error>) {
        let engine = self.engine
        let (stream, tracker) = ProgressTracker.makeStream()
        let task = Task<FfiScanResult, Error> {
            defer { tracker.finish() }
            return try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    do {
                        let result = try engine.scanJunkWithProgress(
                            fullScan: fullScan,
                            callback: tracker,
                            cancelToken: cancelToken
                        )
                        continuation.resume(returning: result)
                    } catch {
                        continuation.resume(throwing: error)
                    }
                }
            }
        }
        return (stream, task)
    }

    /// Scan only one actively authorized user-selected folder.
    func scanThreatsSelectedRoot(
        authorityId: String,
        depth: FfiScanDepth,
        cancelToken: CancellationToken
    ) async throws -> FfiProtectionResult {
        try await offload { [engine] in
            try engine.scanThreatsSelectedRoot(
                authorityId: authorityId,
                depth: depth,
                cancelToken: cancelToken
            )
        }
    }

    func describeThreatFindingsSelectedRoot(
        authorityId: String,
        findingIds: [String]
    ) async throws -> [FfiProtectionItemDisplay] {
        try await offload { [engine] in
            try engine.describeThreatFindingsSelectedRoot(
                authorityId: authorityId,
                findingIds: findingIds
            )
        }
    }

    /// Cleanup files with real-time progress reporting.
    ///
    /// - Parameters:
    ///   - filePaths: Paths to delete.
    ///   - options: Cleanup options (trash vs permanent, secure delete, etc.).
    ///   - cancelToken: Token to request cancellation from any thread.
    /// - Returns: Tuple of (progress stream, result task).
    func cleanupWithProgressStream(
        filePaths: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiCleanupResult, Error>) {
        let engine = self.engine
        let (stream, tracker) = ProgressTracker.makeStream()
        let task = Task<FfiCleanupResult, Error> {
            defer { tracker.finish() }
            return try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    do {
                        let result = try engine.cleanupWithProgress(
                            filePaths: filePaths,
                            options: options,
                            feature: feature,
                            callback: tracker,
                            cancelToken: cancelToken
                        )
                        continuation.resume(returning: result)
                    } catch {
                        continuation.resume(throwing: error)
                    }
                }
            }
        }
        return (stream, task)
    }

}

// MARK: - EmeraldServiceProtocol Conformance

/// `EmeraldBridge` already exposes the live Rust-engine implementation
/// of every method declared on ``EmeraldServiceProtocol``, so the
/// conformance is satisfied by name. The empty extension is the
/// canonical opt-in marker so tests can substitute
/// `any EmeraldServiceProtocol` (e.g. `MockEmeraldEngine`).
extension EmeraldBridge: EmeraldServiceProtocol, SelectedRootAuthorityRegistering {}
extension EmeraldBridge: SystemJunkTaskService {}

extension EmeraldBridge: MailTaskService {
    func scanMailSelectedRoot(authorityId: String, scope: FfiMailScanScope, minSizeMib: UInt64,
                              callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSelectedMailReview {
        try await offload { [engine] in
            try engine.scanMailSelectedRoot(authorityId: authorityId, scope: scope, minSizeMib: minSizeMib,
                callback: callback, cancelToken: cancelToken)
        }
    }

    func cleanupMailSelectedRoot(authorityId: String, reviewId: String, candidateIds: [String],
                                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        try await offload { [engine] in
            try engine.cleanupMailSelectedRoot(authorityId: authorityId, reviewId: reviewId,
                candidateIds: candidateIds, callback: callback, cancelToken: cancelToken)
        }
    }
}

extension EmeraldBridge {
    /// Objects a cleanup left in its private stage for the user to put back.
    func cleanupRecoveryRecords() async -> [FfiCleanupRecovery] {
        await offloadNonThrowing { [engine] in engine.cleanupRecoveryRecords() }
    }

    func resolveCleanupRecovery(id: String) async -> Bool {
        await offloadNonThrowing { [engine] in engine.resolveCleanupRecovery(id: id) }
    }

    /// Items Emerald moved to the Trash, with their recorded Trash locations.
    func trashHistoryRecords() async -> [FfiTrashRecord] {
        await offloadNonThrowing { [engine] in engine.trashHistoryRecords() }
    }

    func restoreTrashedItem(authorityId: String, recordId: String) async throws -> FfiTrashRestoreOutcome {
        try await offload { [engine] in
            try engine.restoreTrashedItem(authorityId: authorityId, recordId: recordId)
        }
    }
}

extension EmeraldBridge: DevJunkTaskService {
    func scanDevJunkSelectedRoot(authorityId: String, externalCategory: String?, callback: FfiProgressCallback,
                                 cancelToken: CancellationToken) async throws -> FfiSelectedDevJunkReview {
        try await offload { [engine] in
            try engine.scanDevJunkSelectedRoot(authorityId: authorityId, externalCategory: externalCategory,
                callback: callback, cancelToken: cancelToken)
        }
    }

    func cleanupDevJunkSelectedRoot(authorityId: String, reviewId: String, candidateIds: [String],
                                    trashCandidateIds: [String], callback: FfiProgressCallback,
                                    cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        try await offload { [engine] in
            try engine.cleanupDevJunkSelectedRoot(authorityId: authorityId, reviewId: reviewId,
                candidateIds: candidateIds, trashCandidateIds: trashCandidateIds,
                callback: callback, cancelToken: cancelToken)
        }
    }

    func reviewDevProjectArtifactsSelectedRoot(authorityId: String, artifactPaths: [String], callback: FfiProgressCallback,
                                               cancelToken: CancellationToken) async throws -> FfiDevProjectReview {
        try await offload { [engine] in
            try engine.reviewDevProjectArtifactsSelectedRoot(authorityId: authorityId, artifactPaths: artifactPaths,
                callback: callback, cancelToken: cancelToken)
        }
    }
}

extension EmeraldBridge: ProjectSecurityTaskService {
    func scanProjectSecuritySelectedRoot(authorityId: String, callback: FfiProgressCallback,
                                         cancelToken: CancellationToken) async throws -> FfiSecurityReport {
        try await offload { [engine] in
            try engine.scanProjectSecuritySelectedRoot(authorityId: authorityId, callback: callback, cancelToken: cancelToken)
        }
    }

    func osvBatches(_ packages: [FfiSecurityPackage]) -> [FfiOsvBatch] {
        engine.securityOsvBatches(packages: packages)
    }

    func osvParseBatch(_ queries: [FfiOsvQuery], response: String) throws -> FfiOsvBatchResult {
        try engine.securityOsvParseBatch(queries: queries, response: response)
    }

    func osvParseVulnerability(_ body: String, query: FfiOsvQuery) throws -> FfiOsvAdvisory {
        try engine.securityOsvParseVulnerability(body: body, ecosystem: query.ecosystem, name: query.name,
                                                 installed: query.version)
    }

    func dependencyFindings(_ packages: [FfiSecurityPackage], matches: [FfiOsvMatch],
                            advisories: [FfiOsvAdvisory]) -> [FfiSecurityFinding] {
        engine.securityDependencyFindings(packages: packages, matches: matches, advisories: advisories)
    }
}

extension EmeraldBridge: AiWorkspaceTaskService {
    func scanAiWorkspaceSelectedRoot(authorityId: String, tool: FfiAiTool, callback: FfiProgressCallback,
                                     cancelToken: CancellationToken) async throws -> FfiAiScan {
        try await offload { [engine] in
            try engine.scanAiWorkspaceSelectedRoot(authorityId: authorityId, tool: tool, callback: callback,
                                                   cancelToken: cancelToken)
        }
    }

    func aiWorkspaceProjects(_ sessions: [FfiAiSession]) -> [FfiAiProject] {
        engine.aiWorkspaceProjects(sessions: sessions)
    }

    func reviewAiWorkspaceCleanupSelectedRoot(authorityId: String, tool: FfiAiTool, records: [String],
                                              callback: FfiProgressCallback,
                                              cancelToken: CancellationToken) async throws -> FfiDevProjectReview {
        try await offload { [engine] in
            try engine.reviewAiWorkspaceCleanupSelectedRoot(authorityId: authorityId, tool: tool, records: records,
                                                            callback: callback, cancelToken: cancelToken)
        }
    }

    func cleanupAiWorkspaceSelectedRoot(authorityId: String, reviewId: String, candidateIds: [String],
                                        callback: FfiProgressCallback,
                                        cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        try await offload { [engine] in
            try engine.cleanupAiWorkspaceSelectedRoot(authorityId: authorityId, reviewId: reviewId,
                                                      candidateIds: candidateIds, callback: callback,
                                                      cancelToken: cancelToken)
        }
    }
}
