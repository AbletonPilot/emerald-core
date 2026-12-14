import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "DownloadsCleanup")

/// ViewModel powering ``DownloadsCleanupView``.
///
/// Owns the scan-filter-clean flow with category filtering and age
/// threshold. The View is reduced to layout + bindings; every
/// mutation routes through a named VM method.
@MainActor
final class DownloadsCleanupViewModel: ObservableObject {
    /// Fixed product scope; a display filter cannot widen this into another task.
    enum ReviewScope {
        case downloads, installers, screenshots

        func contains(_ category: FfiDownloadReviewCategory) -> Bool {
            switch self {
            case .downloads: return category != .screenshot
            case .installers: return category == .installer
            case .screenshots: return category == .screenshot
            }
        }
        var feature: FfiFeature { self == .screenshots ? .screenshotsClean : .downloadsClean }
    }
    let reviewScope: ReviewScope

    var reviewItems: [FfiDownloadReviewItem] {
        (scanResult?.items ?? []).filter { reviewScope.contains($0.category) }
    }

    var reviewLogicalBytes: UInt64 {
        reviewItems.reduce(0) { total, item in
            let (sum, overflow) = total.addingReportingOverflow(item.size)
            return overflow ? .max : sum
        }
    }

    enum PartialContext: Equatable {
        case scan(issueReasons: [FfiScanIssueReason], cleanupAvailable: Bool)
        case cleanup(filesDeleted: UInt64, bytesFreed: UInt64, errors: [String])
    }

    /// Seven-state machine — `partial`, `completed`, and `error` carry payloads
    /// matching the `DuplicatesViewModel.FlowState` shape so future
    /// shared-component refactors don't have to reconcile two
    /// different result-state encodings.
    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case cleaning
        case partial(PartialContext)
        case completed(filesDeleted: UInt64, bytesFreed: UInt64, errors: [String])
        case error(String)
    }

    /// A nested value type, so monolith tests can read `.allCases`
    /// off the main actor.
    enum SortOrder: String, CaseIterable, Identifiable {
        case size = "Size"
        case age = "Age"
        case category = "Category"
        public var id: String { rawValue }

        /// Localized picker label; rawValue stays a stable id.
        public var displayName: String {
            switch self {
            case .size:     return String(localized: "downloads.sort.size")
            case .age:      return String(localized: "downloads.sort.age")
            case .category: return String(localized: "downloads.sort.category")
            }
        }

        public var icon: String {
            switch self {
            case .size:     return "arrow.up.arrow.down"
            case .age:      return "clock"
            case .category: return "tag"
            }
        }
    }

    /// Category filter chips matched exhaustively against the closed Rust
    /// category enum.
    enum CategoryFilter: String, CaseIterable, Identifiable {
        case all = "All"
        case installer = "Installers"
        case archive = "Archives"
        case incomplete = "Incomplete"
        case duplicate = "Duplicates"
        case old = "Old"
        public var id: String { rawValue }

        /// Localized chip/picker label; rawValue stays a stable id.
        public var displayName: String {
            switch self {
            case .all:        return String(localized: "downloads.category.all")
            case .installer:  return String(localized: "downloads.category.installer")
            case .archive:    return String(localized: "downloads.category.archive")
            case .incomplete: return String(localized: "downloads.category.incomplete")
            case .duplicate:  return String(localized: "downloads.category.duplicate")
            case .old:        return String(localized: "downloads.category.old")
            }
        }

        public var icon: String {
            switch self {
            case .all:        return "tray.full.fill"
            case .installer:  return "shippingbox.fill"
            case .archive:    return "doc.zipper"
            case .incomplete: return "exclamationmark.triangle.fill"
            case .duplicate:  return "doc.on.doc"
            case .old:        return "clock.fill"
            }
        }

        public func matches(_ category: FfiDownloadReviewCategory) -> Bool {
            switch (self, category) {
            case (.all, _), (.installer, .installer), (.archive, .archiveRemnant),
                 (.incomplete, .incomplete), (.duplicate, .duplicateDownload),
                 (.old, .oldDownload):
                return true
            default:
                return false
            }
        }
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var scanResult: FfiSelectedDownloadsReview? {
        didSet { reviewIdentity = UUID(); invalidateConfirmation() }
    }
    @Published var selectedCandidateIDs: Set<String> = [] {
        didSet { if oldValue != selectedCandidateIDs { invalidateConfirmation() } }
    }
    @Published var sortOrder: SortOrder = .size
    @Published var categoryFilter: CategoryFilter = .all
    @Published private(set) var confirmation: ScanCleanConfirmation?
    var showConfirmation: Bool { confirmation != nil }
    /// The age slider's stops in days, the last one a year.
    static let oldThresholdStops: [Double] = [7, 30, 60, 90, 180, 365]
    @Published var oldThresholdDays: Double = 90

    static func oldThresholdLabel(_ days: Double) -> String {
        days == 365 ? String(localized: "downloads.age.oneYear")
            : String(format: String(localized: "downloads.days"), Int(days))
    }
    @Published var deletionMode: FfiDeletionMode {
        didSet { if oldValue != deletionMode { invalidateConfirmation() } }
    }
    @Published var cleanupResult: FfiCleanupResult? = nil
    @Published var scanProgress: Double = 0
    @Published var reviewedEntryCount: UInt64 = 0

    #if DEBUG
    private(set) var folderAccessMatrixFixtureMode: FolderAccessMatrixFixtureMode?

    var folderAccessMatrixFixtureReadyLabel: String? {
        folderAccessMatrixFixtureMode.map {
            "mode=\($0.rawValue);source=in-memory;filesystem=none"
        }
    }

    var folderAccessMatrixFixtureMarker: String? {
        guard folderAccessMatrixFixtureMode != nil else { return nil }
        if case .partial(.cleanup) = flowState {
            return "downloads-cleanup-partial"
        }
        return "downloads-partial-scan"
    }
    #endif

    // MARK: - Export

    /// Export only safe labels and opaque location categories. Raw filesystem
    /// paths never enter the export model.
    func exportTable() -> ExportTable {
        let headers = ["Name", "Location", "Category", "Size (bytes)", "Age (days)"]
        let rows = reviewItems.map { item in
            [item.displayName, item.locationLabel, item.category.displayName, String(item.size), String(item.ageDays)]
        }
        return ExportTable(headers: headers, rows: rows)
    }

    // MARK: - Engine

    private let selectedDownloads: any SelectedDownloadsAccessService
    private let deletionPresentation: DeletionPolicyPresentation
    private var activeGrantID: String?
    private var scanCancellation: CancellationToken?
    private let confirmationState = ScanCleanConfirmationState()
    private var reviewIdentity = UUID()
    var reviewGrantID: String? { activeGrantID }

    init(selectedDownloads: (any SelectedDownloadsAccessService)? = nil,
         reviewScope: ReviewScope = .downloads) {
        let selectedDownloads = selectedDownloads ?? LiveSelectedDownloadsAccessService(
            kind: reviewScope == .screenshots ? .screenshots : .downloads)
        self.selectedDownloads = selectedDownloads
        self.reviewScope = reviewScope
        let presentation = DeletionPolicyPresentation(policy: selectedDownloads.deletionPolicy(feature: reviewScope.feature))
        self.deletionPresentation = presentation
        self.deletionMode = presentation.defaultMode
        #if DEBUG
        if let fixture = selectedDownloads as? FolderAccessMatrixFixtureService {
            folderAccessMatrixFixtureMode = fixture.mode
            activeGrantID = fixture.grantID
            scanResult = fixture.review
            flowState = .partial(.scan(
                issueReasons: fixture.review.issueReasons,
                cleanupAvailable: fixture.review.cleanupAvailable
            ))
        }
        #endif
    }

    var availableDeletionModes: [FfiDeletionMode] { deletionPresentation.availableModes }
    var showsDeletionModeSelector: Bool { deletionPresentation.showsModeSelector }
    var deletionModeTitle: String { deletionPresentation.title(for: deletionMode) }
    var deletionModeWarning: String { deletionPresentation.warning(for: deletionMode) }
    var deletionModeIcon: String { deletionPresentation.icon(for: deletionMode) }

    // MARK: - Selection helpers

    func toggleSelection(candidateID: String) {
        guard reviewItems.contains(where: { $0.candidateId == candidateID }) else { return }
        if selectedCandidateIDs.contains(candidateID) {
            selectedCandidateIDs.remove(candidateID)
        } else {
            selectedCandidateIDs.insert(candidateID)
        }
    }

    // MARK: - Confirmation routing

    func requestClean() {
        guard canClean, let context = confirmationContext else { return }
        confirmation = confirmationState.prepare(items: reviewItems.compactMap { item in
            guard selectedCandidateIDs.contains(item.candidateId) else { return nil }
            return .init(id: item.candidateId, name: item.displayName,
                         location: item.locationLabel, bytes: item.size, trash: true,
                         group: item.category.displayName)
        }, context: context)
    }

    func cancelConfirmation(id: UUID) {
        guard confirmation?.id == id else { return }
        invalidateConfirmation()
    }

    private func invalidateConfirmation() {
        confirmationState.invalidate()
        confirmation = nil
    }

    private var confirmationContext: ScanCleanConfirmationContext? {
        guard let activeGrantID, !activeGrantID.isEmpty else { return nil }
        return .init(reviewIdentity: reviewIdentity.uuidString,
                     accessIdentity: activeGrantID, selectedIDs: selectedCandidateIDs)
    }

    /// Revoke/replacement never maps an old review to another saved folder.
    func invalidateAccess() {
        invalidateConfirmation()
        guard flowState != .cleaning else { return } // Preserve in-flight receipts.
        restartFlow()
        presentAccessFailure(.notRequested)
    }

    // MARK: - Reset paths

    /// "Scan Again" tap from the completed/error screens.
    func restartFlow() {
        guard flowState != .cleaning else { return }
        invalidateConfirmation()
        scanCancellation?.cancel()
        scanCancellation = nil
        scanResult = nil
        cleanupResult = nil
        selectedCandidateIDs.removeAll()
        activeGrantID = nil
        scanProgress = 0
        reviewedEntryCount = 0
        flowState = .idle
    }

    // MARK: - Scan

    func performScan(grantID: String) async {
        guard flowState != .cleaning else { return }
        invalidateConfirmation()
        scanCancellation?.cancel()
        let cancellation = CancellationToken()
        scanCancellation = cancellation
        activeGrantID = grantID
        scanResult = nil
        flowState = .scanning
        selectedCandidateIDs.removeAll()
        cleanupResult = nil
        scanProgress = 0
        reviewedEntryCount = 0
        let (progressStream, progressTracker) = ProgressTracker.makeStream()
        let progressTask = Task { @MainActor [weak self] in
            for await progress in progressStream {
                guard let self, self.scanCancellation === cancellation else { break }
                self.reviewedEntryCount = progress.current
                self.scanProgress = min(max(progress.percentage / 100, 0), 1)
            }
        }
        do {
            let result = try await selectedDownloads.scan(
                grantID: grantID,
                oldDays: UInt64(oldThresholdDays),
                callback: progressTracker,
                cancelToken: cancellation
            )
            progressTracker.finish()
            await progressTask.value
            guard scanCancellation === cancellation else { return }
            scanResult = result
            switch result.terminal {
            case .cancelled:
                flowState = .idle
            case .partial:
                flowState = .partial(.scan(
                    issueReasons: result.issueReasons,
                    cleanupAvailable: result.cleanupAvailable
                ))
            case .completed, .unsupported:
                flowState = .loaded
            }
        } catch {
            progressTracker.finish()
            await progressTask.value
            guard scanCancellation === cancellation else { return }
            logger.error("selected Downloads review failed")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    func cancelScan() {
        guard flowState == .scanning else { return }
        scanCancellation?.cancel()
        scanCancellation = nil
        scanResult = nil
        selectedCandidateIDs = []
        flowState = .idle
    }

    func presentAccessFailure(_ state: AccessState) {
        guard flowState != .cleaning else { return }
        scanCancellation?.cancel()
        scanCancellation = nil
        invalidateConfirmation()
        scanResult = nil
        selectedCandidateIDs = []
        activeGrantID = nil
        flowState = .error(state.failureMessage)
    }

    // MARK: - Cleanup

    func executeCleanup(confirmationID: UUID) async {
        guard canClean, let context = confirmationContext,
              let grantID = activeGrantID,
              let options = deletionPresentation.options(for: deletionMode),
              let candidateIDs = confirmationState.consume(id: confirmationID, context: context)
        else { return }
        flowState = .cleaning
        // Consume before suspension, even on failure. A retry requires a new scan.
        scanResult = nil
        selectedCandidateIDs = []
        activeGrantID = nil
        do {
            let result = try await selectedDownloads.cleanupDownloads(
                grantID: grantID,
                candidateIDs: candidateIDs,
                options: options
            )
            cleanupResult = result
            if result.errors.isEmpty {
                flowState = .completed(
                    filesDeleted: result.filesDeleted,
                    bytesFreed: result.bytesFreed,
                    errors: result.errors
                )
            } else {
                flowState = .partial(.cleanup(
                    filesDeleted: result.filesDeleted,
                    bytesFreed: result.bytesFreed,
                    errors: result.errors
                ))
            }
        } catch {
            logger.error("selected Downloads cleanup failed")
            flowState = .error(DeletionPolicyPresentation.rescanRequiredMessage)
        }
    }

    // MARK: - Computed

    var canClean: Bool {
        switch flowState {
        case .loaded, .partial(.scan): break
        default: return false
        }
        guard scanResult?.cleanupAvailable == true else { return false }
        let ids = scanResult?.items.map(\.candidateId) ?? []
        let displayed = Set(ids)
        return !selectedCandidateIDs.isEmpty && !ids.contains("")
            && displayed.count == ids.count && selectedCandidateIDs.isSubset(of: displayed)
            && selectedCandidateIDs.isSubset(of: Set(reviewItems.map(\.candidateId)))
    }

    /// The same "N selected · size" line as every other tool's bar.
    var selectionSummary: String {
        ResultBar.selection(count: selectedCandidateIDs.count, bytes: selectedBytesTotal)
    }

    var selectedBytesTotal: UInt64 {
        guard let result = scanResult else { return 0 }
        var total: UInt64 = 0
        for item in result.items where selectedCandidateIDs.contains(item.candidateId) {
            let (sum, overflow) = total.addingReportingOverflow(item.size)
            total = overflow ? .max : sum
        }
        return total
    }

    /// Apply the current category filter + sort order to a list of
    /// download items. Exposed so the View can call it during
    /// rendering; also used internally by ``selectAllVisible``.
    func filteredAndSorted(_ items: [FfiDownloadReviewItem]) -> [FfiDownloadReviewItem] {
        let filtered = items.filter {
            reviewScope.contains($0.category)
                && categoryFilter.matches($0.category)
        }
        switch sortOrder {
        case .size:
            return filtered.sorted { $0.size > $1.size }
        case .age:
            return filtered.sorted { $0.ageDays > $1.ageDays }
        case .category:
            return filtered.sorted { $0.category.sortOrder < $1.category.sortOrder }
        }
    }
}

#if DEBUG
enum FolderAccessMatrixFixtureMode: String, Sendable {
    case scanPartial = "PARTIAL"
    case cleanupPartial = "CLEANUP_PARTIAL"
}

private enum FolderAccessMatrixFixtureError: LocalizedError {
    case invalidOpaqueInput

    var errorDescription: String? { "Fixture rejected an invalid opaque identifier" }
}

final class FolderAccessMatrixFixtureService: SelectedDownloadsAccessService, Sendable {
    static let scanCandidateID = "a81c7e42f095d36ba81c7e42f095d36ba81c7e42f095d36b"
    static let cleanupCandidateID = "c9402db76e18a54fc9402db76e18a54fc9402db76e18a54f"

    let mode: FolderAccessMatrixFixtureMode
    let grantID = "g71f8e4ac209d63bg71f8e4ac209d63bg71f8e4ac209d63b"

    init(mode: FolderAccessMatrixFixtureMode) {
        self.mode = mode
    }

    var review: FfiSelectedDownloadsReview {
        let item: FfiDownloadReviewItem
        let reason: FfiScanIssueReason
        let cleanupAvailable: Bool
        switch mode {
        case .scanPartial:
            item = FfiDownloadReviewItem(
                candidateId: Self.scanCandidateID,
                displayName: "Retained Installer",
                locationLabel: "Selected Downloads",
                size: 4_096,
                category: .installer,
                ageDays: 120,
                defaultSelected: false
            )
            reason = .identityChanged
            cleanupAvailable = false
        case .cleanupPartial:
            item = FfiDownloadReviewItem(
                candidateId: Self.cleanupCandidateID,
                displayName: "Retained Archive",
                locationLabel: "Selected Downloads",
                size: 8_192,
                category: .archiveRemnant,
                ageDays: 180,
                defaultSelected: false
            )
            reason = .entryBudgetExceeded
            cleanupAvailable = true
        }
        return FfiSelectedDownloadsReview(
            items: [item],
            totalSize: item.size,
            scannedCount: 1,
            skippedCount: 1,
            terminal: .partial,
            issueReasons: [reason],
            cleanupAvailable: cleanupAvailable
        )
    }

    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        FfiDeletionPolicy(
            defaultMode: .trash,
            allowedModes: [.trash],
            requiresExplicitSelection: true,
            requiresDestructiveConfirmation: true
        )
    }

    func scan(
        grantID: String,
        oldDays: UInt64,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview {
        guard grantID == self.grantID else {
            throw FolderAccessMatrixFixtureError.invalidOpaqueInput
        }
        return review
    }

    func cleanupDownloads(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        guard mode == .cleanupPartial,
              grantID == self.grantID,
              candidateIDs == [Self.cleanupCandidateID],
              options.useTrash,
              !options.secureDelete,
              !options.force,
              !options.dryRun else {
            throw FolderAccessMatrixFixtureError.invalidOpaqueInput
        }
        return FfiCleanupResult(
            filesDeleted: 0,
            plannedFiles: 1,
            isDryRun: false,
            bytesFreed: 0,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 0,
            mode: .trash,
            errors: ["Selected item could not be moved to Trash"],
            durationSecs: 0
        )
    }
}

extension DownloadsCleanupViewModel {
    static func makeFixture(mode: FolderAccessMatrixFixtureMode) -> DownloadsCleanupViewModel {
        DownloadsCleanupViewModel(selectedDownloads: FolderAccessMatrixFixtureService(mode: mode))
    }
}
#endif

extension FfiDownloadReviewCategory {
    var displayName: String {
        switch self {
        case .installer: return String(localized: "downloads.category.installer")
        case .archiveRemnant: return String(localized: "downloads.category.archive")
        case .incomplete: return String(localized: "downloads.category.incomplete")
        case .duplicateDownload: return String(localized: "downloads.category.duplicate")
        case .oldDownload: return String(localized: "downloads.category.old")
        case .screenshot: return String(localized: "screenshots.review.category")
        }
    }

    fileprivate var sortOrder: Int {
        switch self {
        case .installer: return 0
        case .archiveRemnant: return 1
        case .incomplete: return 2
        case .duplicateDownload: return 3
        case .oldDownload: return 4
        case .screenshot: return 5
        }
    }
}
