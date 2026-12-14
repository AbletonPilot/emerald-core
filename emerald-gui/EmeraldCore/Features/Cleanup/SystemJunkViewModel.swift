import Foundation
@preconcurrency import EmeraldRustFFI

/// Copy derived from the actual review, not from selection or a global "clean" claim.
struct SystemJunkReviewPresentation {
    let review: FfiSystemJunkReview

    var summary: String {
        let categoryCount = Set(review.items.map(\.category)).count
        let key: String.LocalizationValue = review.items.count == 1
            ? "systemJunk.summary.singular"
            : (categoryCount == 1 ? "systemJunk.summary.singleCategory" : "systemJunk.summary")
        return String(format: String(localized: key), review.items.count, categoryCount)
    }

    var isCompleteEmptyReview: Bool {
        review.items.isEmpty && StorageCoveragePresentation(coverage: review.coverage).claimsCompleteCoverage
    }

    var statusDescription: String {
        guard review.items.isEmpty else {
            return String(localized: "scanFlow.status.reviewing")
        }
        return String(localized: isCompleteEmptyReview
            ? "systemJunk.review.empty.status"
            : "systemJunk.review.empty.incomplete.status")
    }

    var emptyTitle: String {
        String(localized: isCompleteEmptyReview
            ? "systemJunk.review.empty.title"
            : "systemJunk.review.empty.incomplete.title")
    }

    var emptyDetail: String {
        String(localized: isCompleteEmptyReview
            ? "systemJunk.review.empty.detail"
            : "systemJunk.review.empty.incomplete.detail")
    }
}

/// Permission-aware App Store System Junk coordinator. A cleanup is valid only
/// after this instance completed a scan against the same persisted Library
/// grant; candidate strings are opaque Rust IDs, never filesystem paths.
@MainActor
final class SystemJunkViewModel: ObservableObject {
    private let selectedSystemJunk: any SelectedSystemJunkAccessService
    private let deletionPolicy: FfiDeletionPolicy
    private var activeGrantID: String?
    /// The "Check first" items of the confirmation on screen: they go to the Trash, the rest are
    /// deleted at once (user decision 2026-11-19). Frozen when the confirmation is shown.
    private var confirmedTrashIDs: Set<String> = []
    /// The "Check first" items as the scan found them, for the primary action's title; the
    /// confirmation checks again.
    private var checkFirstAtScan: Set<String> = []
    var onOverviewReport: ((OverviewReport?) -> Void)?

    init(
        selectedSystemJunk: any SelectedSystemJunkAccessService = LiveSelectedSystemJunkAccessService()
    ) {
        self.selectedSystemJunk = selectedSystemJunk
        deletionPolicy = selectedSystemJunk.deletionPolicy(feature: .systemJunkClean)
    }

    var showsTrashSelector: Bool {
        deletionPolicy.allowedModes.count > 1 && deletionPolicy.allowedModes.contains(.trash)
    }

    var confirmationMessage: String {
        if deletionPolicy.defaultMode == .trash {
            return String(localized: "systemJunk.confirm.trash")
        }
        return String(localized: "systemJunk.confirm.review")
    }

    var cleanupActionTitle: String {
        deletionPolicy.defaultMode.deletionTitle
    }

    var preflightConfiguration: WorkspacePreflightConfiguration {
        preflightConfiguration(accessState: .notRequested)
    }

    func preflightConfiguration(accessState: AccessState) -> WorkspacePreflightConfiguration {
        return WorkspacePreflightConfiguration(
            accessibilityPrefix: "systemJunk",
            icon: "trash.circle",
            title: String(localized: "systemJunk.title"),
            subtitle: String(localized: "systemJunk.preflight.subtitle"),
            scopeTitle: String(localized: "systemJunk.preflight.scope.title"),
            scopeItems: [
                WorkspacePreflightItem(
                    id: "userCaches",
                    icon: "archivebox",
                    title: String(localized: "systemJunk.preflight.scope.userCaches.title"),
                    detail: String(localized: "systemJunk.preflight.scope.userCaches.detail")
                ),
                WorkspacePreflightItem(
                    id: "userLogs",
                    icon: "doc.text.magnifyingglass",
                    title: String(localized: "systemJunk.preflight.scope.userLogs.title"),
                    detail: String(localized: "systemJunk.preflight.scope.userLogs.detail")
                ),
                WorkspacePreflightItem(
                    id: "libraryAccess",
                    icon: accessState == .granted ? "checkmark.shield" : "folder.badge.questionmark",
                    title: String(localized: "systemJunk.preflight.scope.library.title"),
                    detail: accessDetail(for: accessState),
                    tone: accessState == .granted || accessState == .notRequested ? .neutral : .warning
                ),
            ],
            safetyTitle: String(localized: "systemJunk.preflight.safety.title"),
            safetyItems: [
                WorkspacePreflightItem(
                    id: "scanOnly",
                    icon: "magnifyingglass",
                    title: String(localized: "systemJunk.preflight.safety.scan.title"),
                    detail: String(localized: "systemJunk.preflight.safety.scan.detail")
                ),
                WorkspacePreflightItem(
                    id: "reviewFirst",
                    icon: "checklist",
                    title: String(localized: "systemJunk.preflight.safety.review.title"),
                    detail: String(localized: "systemJunk.preflight.safety.review.detail")
                ),
                WorkspacePreflightItem(
                    id: "removal",
                    icon: "xmark.bin",
                    title: String(localized: "systemJunk.preflight.safety.removal.title"),
                    detail: String(localized: "systemJunk.preflight.safety.removal.detail")
                ),
            ],
            workflowTitle: String(localized: "systemJunk.preflight.workflow.title"),
            workflowSteps: [
                WorkspaceWorkflowStep(
                    id: "grant",
                    icon: "folder.badge.plus",
                    title: String(localized: "systemJunk.preflight.workflow.grant.title"),
                    detail: String(localized: "systemJunk.preflight.workflow.grant.detail")
                ),
                WorkspaceWorkflowStep(
                    id: "review",
                    icon: "list.bullet.rectangle",
                    title: String(localized: "systemJunk.preflight.workflow.review.title"),
                    detail: String(localized: "systemJunk.preflight.workflow.review.detail")
                ),
                WorkspaceWorkflowStep(
                    id: "confirm",
                    icon: "checkmark.shield",
                    title: String(localized: "systemJunk.preflight.workflow.confirm.title"),
                    detail: String(localized: "systemJunk.preflight.workflow.confirm.detail")
                ),
            ],
            statusTitle: String(localized: accessState == .granted
                ? "systemJunk.preflight.status.ready"
                : "systemJunk.preflight.status.permission"),
            statusDetail: String(localized: "systemJunk.preflight.status.detail")
        )
    }

    /// The confirmation's items, each marked with how it goes: a "Check first" group (an unknown or
    /// running app's cache included) to the Trash, everything else deleted at once.
    func confirmationItems(
        review: FfiSystemJunkReview,
        selectedCandidateIDs: Set<String>
    ) -> [ScanCleanConfirmation.Item]? {
        let trash = Self.checkFirstIDs(in: review) { AppCacheGrouping.liveAppInfo($0) }
        confirmedTrashIDs = trash.intersection(selectedCandidateIDs)
        return SystemJunkConfirmationSelection.items(
            from: review,
            selectedCandidateIDs: selectedCandidateIDs,
            trashIDs: trash
        )
    }

    /// The primary action says how the selection goes: deleted at once, to the Trash, or both.
    func actionTitle(selected: Set<String>) -> String {
        let trash = selected.intersection(checkFirstAtScan).count
        let key: String.LocalizationValue = trash == 0
            ? "resultBar.action.delete"
            : (trash == selected.count ? "resultBar.action.trash" : "resultBar.action.clean")
        return String(format: String(localized: key), selected.count)
    }

    nonisolated static func checkFirstIDs(
        in review: FfiSystemJunkReview,
        appInfo: (String) -> AppCacheGrouping.AppInfo?
    ) -> Set<String> {
        Set(AppCacheGrouping.groups(items: review.items, appInfo: appInfo)
            .filter { $0.safety == .checkFirst }
            .flatMap { $0.items.map(\.candidateId) })
    }

    func selectableCandidateIDs(in review: FfiSystemJunkReview) -> [String] {
        guard review.cleanupAvailable, review.coverage.terminal != .cancelled else { return [] }
        return review.items.filter(\.defaultSelected).map(\.candidateId)
    }

    func performScan(grantID: String?) async throws -> FfiSystemJunkReview {
        guard let grantID else { throw FileAccessError.grantNotFound }
        let (_, tracker) = ProgressTracker.makeStream()
        let token = CancellationToken()
        defer { tracker.finish() }
        return try await scan(grantID: grantID, callback: tracker, cancelToken: token)
    }

    func performScanWithProgress(
        grantID: String?,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiSystemJunkReview, Error>) {
        let (stream, tracker) = ProgressTracker.makeStream()
        let task = Task<FfiSystemJunkReview, Error> { [weak self] in
            defer { tracker.finish() }
            guard let self, let grantID else { throw FileAccessError.grantNotFound }
            return try await self.scan(
                grantID: grantID,
                callback: tracker,
                cancelToken: cancelToken
            )
        }
        return (stream, task)
    }

    func performClean(_ candidateIDs: [String]) async throws -> CleanSummary {
        guard let activeGrantID else { throw FileAccessError.grantNotFound }
        self.activeGrantID = nil
        onOverviewReport?(nil)
        let result = try await selectedSystemJunk.cleanup(
            grantID: activeGrantID,
            candidateIDs: candidateIDs,
            options: cleanupOptions,
            feature: .systemJunkClean
        )
        return CleanSummary(result)
    }

    func performCleanWithProgress(
        _ candidateIDs: [String],
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<CleanSummary, Error>) {
        // Consume and freeze authority before the task can suspend or another scan runs.
        let grantID = activeGrantID
        activeGrantID = nil
        let trash = confirmedTrashIDs
        confirmedTrashIDs = []
        onOverviewReport?(nil)
        let (stream, tracker) = ProgressTracker.makeStream()
        let task = Task<CleanSummary, Error> { [selectedSystemJunk] in
            defer { tracker.finish() }
            guard let grantID else { throw FileAccessError.grantNotFound }
            let result = try await selectedSystemJunk.cleanupWithProgress(
                grantID: grantID,
                candidateIDs: candidateIDs.filter { !trash.contains($0) },
                trashCandidateIDs: candidateIDs.filter { trash.contains($0) },
                callback: tracker, cancelToken: cancelToken
            )
            // The receipt terminal is authoritative, including a late Stop after Completed.
            return CleanSummary(result)
        }
        return (stream, task)
    }

    private func scan(
        grantID: String,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkReview {
        activeGrantID = nil
        let result = try await selectedSystemJunk.scan(
            grantID: grantID,
            callback: callback,
            cancelToken: cancelToken
        )
        try Task.checkCancellation()
        guard !cancelToken.isCancelled() else { throw CancellationError() }
        if result.coverage.terminal != .cancelled {
            activeGrantID = grantID
        }
        checkFirstAtScan = Self.checkFirstIDs(in: result) { AppCacheGrouping.liveAppInfo($0) }
        onOverviewReport?(Self.overviewReport(result, grantID: grantID, checkFirst: checkFirstAtScan))
        return result
    }

    /// The Overview's System Junk row for a scan: everything found, and what is safe to clean.
    /// Quick Clean reports its scan through this too.
    static func overviewReport(_ review: FfiSystemJunkReview, grantID: String, checkFirst: Set<String>) -> OverviewReport {
        OverviewReport(
            items: review.items.map {
                .init(grantID: grantID, folder: $0.relativeLocation, name: $0.displayName, bytes: $0.size)
            },
            isPartial: review.coverage.terminal != .completed,
            safeBytes: review.items.filter { !checkFirst.contains($0.candidateId) }.reduce(0) { $0 &+ $1.size }
        )
    }

    private func accessDetail(for state: AccessState) -> String {
        let key: String.LocalizationValue = switch state {
        case .notRequested: "systemJunk.access.notRequested"
        case .granted: "systemJunk.access.granted"
        case .denied: "systemJunk.access.denied"
        case .staleBookmark: "systemJunk.access.stale"
        case .unavailable: "systemJunk.access.unavailable"
        }
        return String(localized: key)
    }

    private var cleanupOptions: FfiCleanupOptions {
        FfiCleanupOptions(
            useTrash: deletionPolicy.defaultMode == .trash,
            secureDelete: deletionPolicy.defaultMode == .secureDelete,
            force: false,
            dryRun: false
        )
    }

    static func makeDefault() -> SystemJunkViewModel {
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains(
            SystemJunkRealIntegrationEnvironment.launchArgument
        ) {
            return SystemJunkViewModel(
                selectedSystemJunk: LiveSelectedSystemJunkAccessService(
                    store: SystemJunkRealIntegrationEnvironment.makeBookmarkStore()
                )
            )
        }
        if let fixture = makeUITestFixture(
            arguments: ProcessInfo.processInfo.arguments,
            fixtureEnabled: UserDefaults.standard.bool(forKey: "uiTestSystemJunkFixture")
        ) {
            return SystemJunkViewModel(
                selectedSystemJunk: fixture
            )
        }
        #endif
        return SystemJunkViewModel()
    }

    #if DEBUG
    static func makeUITestFixture(
        arguments: [String],
        fixtureEnabled: Bool
    ) -> (any SelectedSystemJunkAccessService)? {
        guard fixtureEnabled else { return nil }
        return SystemJunkUITestFixtureService(arguments: arguments)
    }
    #endif
}

#if DEBUG
private struct SystemJunkUITestFixtureService: SelectedSystemJunkAccessService {
    private let failureReason: FfiSystemJunkCleanupFailureReason?
    /// Holds the scan and the move for a few seconds so their in-progress screens can be captured.
    private let isSlow: Bool

    init(arguments: [String]) {
        failureReason = arguments.contains("-uiTestCleanupInsufficientSpace")
            ? .insufficientSpace
            : nil
        isSlow = arguments.contains("-uiTestSlowFixture")
    }

    func cleanupWithProgress(
        grantID: String, candidateIDs: [String], trashCandidateIDs: [String], callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkCleanupResult {
        // Explicitly simulated partial-result fixture, never native cancellation evidence. Like the
        // engine: delete ids go at once, "Check first" ids to the Trash; one item fails.
        if isSlow { try await Task.sleep(for: .seconds(4)) }
        let all = candidateIDs + trashCandidateIDs
        guard Set(all) == Set(Self.candidateIDs), Set(candidateIDs).isDisjoint(with: trashCandidateIDs) else {
            throw FileAccessError.denied
        }
        let trashOnly = candidateIDs.isEmpty
        let summary = FfiCleanupResult(
            filesDeleted: 1,
            plannedFiles: UInt64(all.count),
            isDryRun: false,
            bytesFreed: 1_024,
            logicalBytesRemoved: 1_024,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: trashOnly ? 1_024 : 0,
            mode: trashOnly ? .trash : .permanentDelete,
            errors: [trashOnly ? "A selected cache or log item could not be moved to Trash"
                               : "A selected cache or log item could not be deleted"],
            durationSecs: 0.01
        )
        return FfiSystemJunkCleanupResult(summary: summary, terminal: .partial,
            failedFiles: 1, notAttemptedFiles: 0, failureReason: trashOnly ? failureReason : nil)
    }

    private static let candidateIDs = [
        "fixture-system-junk-candidate-1",
        "fixture-system-junk-candidate-2",
    ]

    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        FfiDeletionPolicy(
            defaultMode: .permanentDelete,
            allowedModes: [.permanentDelete, .trash],
            requiresExplicitSelection: true,
            requiresDestructiveConfirmation: true
        )
    }

    func scan(
        grantID: String,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkReview {
        try Task.checkCancellation()  // as the live service's scoped access does
        if isSlow {
            callback.onProgress(progress: FfiProgressInfo(current: 1, total: 3, message: "Reviewing fixture Library", percentage: 35))
            try await Task.sleep(for: .seconds(4))
        }
        callback.onProgress(progress: FfiProgressInfo(
            current: 1,
            total: 1,
            message: "Reviewing fixture Library",
            percentage: 100
        ))
        return FfiSystemJunkReview(
            items: [
                FfiSystemJunkItem(
                    candidateId: Self.candidateIDs[0],
                    displayName: "diagnostic.log",
                    locationLabel: "Logs",
                    size: 1_024,
                    category: .userLog,
                    defaultSelected: false,
                    fileCount: 1
                ),
                FfiSystemJunkItem(
                    candidateId: Self.candidateIDs[1],
                    displayName: "session.log",
                    locationLabel: "Logs",
                    size: 512,
                    category: .userLog,
                    defaultSelected: false,
                    fileCount: 1
                )
            ],
            totalSize: 1_536,
            coverage: FfiStorageCoverage(
                terminal: .partial,
                issueReasons: [.permissionDenied],
            reviewedEntries: 2,
                unavailableEntries: 1,
                skippedEntries: 0
            ),
            cleanupAvailable: true
        )
    }

    func cleanup(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult {
        guard Set(candidateIDs) == Set(Self.candidateIDs),
              options.useTrash,
              !options.secureDelete,
              feature == .systemJunkClean else {
            throw FileAccessError.denied
        }
        return FfiCleanupResult(
            filesDeleted: 1,
            plannedFiles: 2,
            isDryRun: false,
            bytesFreed: 1_024,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 1_024,
            mode: .trash,
            errors: ["A selected cache or log item could not be moved to Trash"],
            durationSecs: 0.01
        )
    }
}
#endif
