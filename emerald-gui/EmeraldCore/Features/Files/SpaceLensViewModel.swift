import AppKit
import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "SpaceLens")

/// ViewModel powering ``SpaceLensView``.
///
/// Owns the breadcrumb stack, drill-down navigation, search filter,
/// and confirmation routing for the disk-usage treemap. Cleanup executes only
/// through the core-owned preview, then refreshes the analyzed path.
@MainActor
final class SpaceLensViewModel: ObservableObject {

    /// Canonical owner for every scan, review, and cleanup transition.
    /// Associated values contain only a persisted grant ID or count-only
    /// progress; result records stay in their separately published slots.
    enum StorageFlowState: Equatable {
        case noGrant
        case idle(grantID: String)
        case scanning(grantID: String, progress: StorageScanProgress)
        case results
        case reviewing
        case executing
        case result
        case unavailable(AccessState)
        /// The scan ended with an error and nothing to show: said on screen, never a silent restart.
        case failed(grantID: String)
    }

    struct StorageScanProgress: Equatable {
        let reviewedEntries: UInt64
        let percentage: Double

        init(reviewedEntries: UInt64, percentage: Double) {
            self.reviewedEntries = reviewedEntries
            self.percentage = percentage.isFinite
                ? min(max(percentage, 0), 100)
                : 0
        }
    }

    /// Temporary projection for the Task 8 view migration. It is derived from
    /// ``storageFlowState`` and therefore cannot diverge from the real flow.
    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case error(String)
    }

    /// A nested value type, so monolith call sites and the View's `Picker`
    /// can iterate `.allCases` off the main actor.
    enum ViewMode: String, CaseIterable, Identifiable {
        case treemap = "Treemap"
        case list = "List"

        public var id: String { rawValue }

        /// Localized picker label; rawValue stays a stable id.
        public var displayName: String {
            switch self {
            case .treemap: return String(localized: "spaceLens.viewMode.treemap")
            case .list:    return String(localized: "spaceLens.viewMode.list")
            }
        }

        public var icon: String {
            switch self {
            case .treemap: return "square.grid.2x2"
            case .list:    return "list.bullet"
            }
        }
    }

    /// One opaque node in the breadcrumb stack. No filesystem path is stored
    /// in presentation state.
    struct PathComponent: Identifiable, Equatable, Hashable {
        let id: String
        let reviewID: String
        let name: String

        init(name: String, nodeID: String, reviewID: String = "") {
            self.id = nodeID
            self.reviewID = reviewID
            self.name = name
        }
    }

    // MARK: - Constants

    /// Engine drill depth per scan. The View renders `depth == 1`
    /// children only — going deeper just inflates the result without
    /// changing what's shown until the user drills further.
    static let scanMaxDepth: UInt8 = 2

    // MARK: - Published state

    @Published private(set) var storageFlowState: StorageFlowState = .noGrant
    @Published var scanResult: FfiDiskAnalysisResult?
    @Published var currentEntries: [FfiDiskUsageEntry] = []
    @Published var breadcrumbs: [PathComponent] = []
    @Published var searchText: String = ""
    @Published var viewMode: ViewMode = .treemap
    @Published var selectedEntry: FfiDiskUsageEntry?
    @Published private(set) var selectedNodeIDs: Set<String> = []
    @Published var selectedCategory: FfiStorageCategory?
    @Published var highlightedNodeID: String?
    @Published var deletionMode: FfiDeletionMode
    @Published var cleanupResult: FfiCleanupResult?
    @Published private(set) var storageCleanupResult: FfiStorageCleanupResult?
    @Published private(set) var reviewPresentation: StorageReviewPresentation?
    @Published private(set) var cleanupPresentation: StorageCleanupPresentation?
    @Published private(set) var actionFeedback: StorageItemActionFeedback?
    /// Rows left out of a confirmation because they changed since they were shown.
    @Published private(set) var preparationNotice: String?
    /// Each folder shown since the last scan, by its node: back and the breadcrumb show it again at
    /// once. A review lives 15 minutes, so an older level is fetched again (from the kept tree).
    private var shownLevels: [String: (result: FfiDiskAnalysisResult, shownAt: ContinuousClock.Instant)] = [:]
    /// Under the engine's 15-minute review life; tests set zero to take the fetching path.
    var shownLevelLifetime: Duration = .seconds(14 * 60)
    @Published private(set) var exclusionConfirmation: StorageExclusionConfirmation?
    @Published private(set) var exclusionFeedback: StorageExclusionFeedback?
    @Published private(set) var exclusions: [FfiStorageExclusion] = []
    #if DEBUG
    @Published private(set) var storageFixtureReadyValue: String?
    private(set) var storageFixtureMode: StorageFixtureMode?
    private var storageFixturePreparing = false
    private var storageFixtureMaxNavigationMs = 0
    #endif

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol
    private let selectedStorage: any SelectedStorageAccessService
    private let deletionPresentation: DeletionPolicyPresentation
    private var activeGrantID: String?
    var reviewGrantID: String? { activeGrantID }
    private var operationCancellation: CancellationToken?
    private var operationGeneration: UInt64 = 0
    private var reviewSelectionNodeIDs: Set<String> = []
    private var lastCleanupRequestedNodeIDs: Set<String> = []
    private var frozenReview: FrozenStorageReview?
    private var pendingExclusion: PendingStorageExclusion?
    private var revokingExclusionIDs: Set<String> = []

    private struct FrozenStorageReview {
        let grantID: String
        let reviewID: String
        let candidateIDs: [String]
        let presentation: StorageReviewPresentation
    }

    private struct PendingStorageExclusion {
        let grantID: String
        let reviewID: String
        let nodeID: String
        let safeLabel: String
        let generation: UInt64
    }

    init(
        engine: any EmeraldServiceProtocol = EmeraldBridge.shared,
        selectedStorage: any SelectedStorageAccessService = LiveSelectedStorageAccessService()
    ) {
        self.engine = engine
        self.selectedStorage = selectedStorage
        let presentation = DeletionPolicyPresentation(policy: engine.deletionPolicy(feature: .spaceLensDelete))
        self.deletionPresentation = presentation
        self.deletionMode = presentation.defaultMode
    }

    var availableDeletionModes: [FfiDeletionMode] { deletionPresentation.availableModes }
    var showsDeletionModeSelector: Bool { deletionPresentation.showsModeSelector }
    var deletionModeTitle: String { deletionPresentation.title(for: deletionMode) }
    var deletionModeWarning: String { deletionPresentation.warning(for: deletionMode) }
    var deletionModeIcon: String { deletionPresentation.icon(for: deletionMode) }

    func presentAccessFailure(_ state: AccessState) {
        clearResult()
        storageFlowState = .unavailable(state)
    }

    /// "New Scan": back to the start screen on the same folder; nothing of the last result stays.
    func returnToSetup() {
        guard storageFlowState != .executing else { return }
        let grantID = activeGrantID
        clearResult()
        storageFlowState = grantID.map { .idle(grantID: $0) } ?? .noGrant
    }

    private func clearResult() {
        invalidateCurrentOperation()
        activeGrantID = nil
        shownLevels = [:]
        preparationNotice = nil
        scanResult = nil
        currentEntries = []
        breadcrumbs = []
        exclusions = []
        cleanupPresentation = nil
        actionFeedback = nil
        exclusionFeedback = nil
        clearTransientPresentation()
    }

    // MARK: - Computed

    var flowState: FlowState {
        switch storageFlowState {
        case .noGrant, .idle:
            return .idle
        case .scanning:
            return .scanning
        case .results, .reviewing, .executing, .result:
            return .loaded
        case let .unavailable(state):
            return .error(Self.accessFailureMessage(for: state))
        case .failed:
            return .error(String(localized: "storage.failed.detail"))
        }
    }

    var showDeleteConfirmation: Bool {
        get {
            guard selectedEntry != nil else { return false }
            return storageFlowState == .reviewing
        }
        set {
            guard !newValue, storageFlowState == .reviewing else { return }
            cancelReview()
        }
    }

    var showCleanupResult: Bool {
        get { cleanupResult != nil && storageFlowState == .result }
        set {
            guard !newValue, storageFlowState == .result else { return }
            storageFlowState = .results
        }
    }

    var hoveredEntryID: String? {
        get { highlightedNodeID }
        set { setHoveredNodeID(newValue) }
    }

    var visibleEntries: [FfiDiskUsageEntry] {
        currentEntries
            .filter { selectedCategory == nil || $0.category == selectedCategory }
            .filter {
                searchText.isEmpty
                    || $0.displayName.localizedCaseInsensitiveContains(searchText)
            }
            .sorted { lhs, rhs in
                if lhs.storageContentSize != rhs.storageContentSize {
                    return lhs.storageContentSize > rhs.storageContentSize
                }
                let nameOrder = lhs.displayName.localizedStandardCompare(rhs.displayName)
                if nameOrder != .orderedSame { return nameOrder == .orderedAscending }
                return lhs.nodeId < rhs.nodeId
            }
    }

    /// Compatibility name consumed by the current Task 8-owned view.
    var filteredEntries: [FfiDiskUsageEntry] { visibleEntries }

    var selectedBytes: UInt64 {
        currentEntries.reduce(into: 0) { total, entry in
            guard selectedNodeIDs.contains(entry.nodeId) else { return }
            let (sum, overflow) = total.addingReportingOverflow(entry.storageContentSize)
            total = overflow ? .max : sum
        }
    }

    func preflightConfiguration(
        accessState: AccessState,
        selectedFolderName: String?
    ) -> WorkspacePreflightConfiguration {
        let hasUsableGrant = accessState == .granted && selectedFolderName != nil
        let selectedFolderDetail = hasUsableGrant
            ? selectedFolderName!
            : String(
                localized: "storage.workspace.scope.selectedFolder.none",
                defaultValue: "No folder selected"
            )
        let accessTone: WorkspacePreflightItem.Tone =
            accessState == .notRequested || hasUsableGrant ? .neutral : .warning

        let status: (title: String, detail: String)
        switch accessState {
        case .granted where hasUsableGrant:
            status = (
                String(localized: "storage.workspace.status.ready", defaultValue: "Ready to scan"),
                selectedFolderDetail
            )
        case .staleBookmark:
            status = (
                String(
                    localized: "storage.workspace.status.stale",
                    defaultValue: "Choose the folder again"
                ),
                String(
                    localized: "storage.workspace.status.stale.detail",
                    defaultValue: "The saved folder access is no longer valid."
                )
            )
        case .denied:
            status = (
                String(
                    localized: "storage.workspace.status.denied",
                    defaultValue: "Folder access needed"
                ),
                String(
                    localized: "storage.workspace.status.denied.detail",
                    defaultValue: "Folder access was not granted."
                )
            )
        case .unavailable:
            status = (
                String(
                    localized: "storage.workspace.status.unavailable",
                    defaultValue: "Folder access unavailable"
                ),
                String(
                    localized: "storage.workspace.status.unavailable.detail",
                    defaultValue: "Emerald Core could not restore folder access."
                )
            )
        case .notRequested, .granted:
            status = (
                String(
                    localized: "storage.workspace.status.chooseFolder",
                    defaultValue: "Choose a folder"
                ),
                selectedFolderDetail
            )
        }

        return WorkspacePreflightConfiguration(
            accessibilityPrefix: "storage",
            icon: "internaldrive.fill",
            title: String(localized: "storage.title", defaultValue: "Storage"),
            subtitle: String(
                localized: "storage.subtitle",
                defaultValue: "See what uses space, compare categories, and choose what to review."
            ),
            scopeTitle: String(
                localized: "storage.workspace.scope.title",
                defaultValue: "What this scan checks"
            ),
            scopeItems: [
                WorkspacePreflightItem(
                    id: "selectedFolder",
                    icon: hasUsableGrant ? "folder.fill" : "folder.badge.questionmark",
                    title: String(
                        localized: "storage.workspace.scope.selectedFolder.title",
                        defaultValue: "Selected folder"
                    ),
                    detail: selectedFolderDetail,
                    tone: accessTone
                ),
                WorkspacePreflightItem(
                    id: "inventory",
                    icon: "chart.bar.doc.horizontal",
                    title: String(
                        localized: "storage.workspace.scope.inventory.title",
                        defaultValue: "Folder inventory"
                    ),
                    detail: String(
                        localized: "storage.workspace.scope.inventory.detail",
                        defaultValue: "Counts files, folders, categories, and sizes inside the selected folder."
                    )
                ),
                WorkspacePreflightItem(
                    id: "workspace",
                    icon: "rectangle.split.2x1.fill",
                    title: String(
                        localized: "storage.workspace.scope.workspace.title",
                        defaultValue: "Map and list views"
                    ),
                    detail: String(
                        localized: "storage.workspace.scope.workspace.detail",
                        defaultValue: "Explore the same scan results visually and precisely."
                    )
                ),
            ],
            safetyTitle: String(
                localized: "storage.workspace.safety.title",
                defaultValue: "Before you continue"
            ),
            safetyItems: [
                WorkspacePreflightItem(
                    id: "scanOnly",
                    icon: "magnifyingglass",
                    title: String(
                        localized: "storage.workspace.safety.scan.title",
                        defaultValue: "Scan only"
                    ),
                    detail: String(
                        localized: "storage.workspace.safety.scan.detail",
                        defaultValue: "Scanning reads metadata and does not change files."
                    )
                ),
                WorkspacePreflightItem(
                    id: "explicitSelection",
                    icon: "checklist",
                    title: String(
                        localized: "storage.workspace.safety.selection.title",
                        defaultValue: "You choose every item"
                    ),
                    detail: String(
                        localized: "storage.workspace.safety.selection.detail",
                        defaultValue: "Results start with nothing selected and protected items cannot be selected."
                    )
                ),
                WorkspacePreflightItem(
                    id: "trashRecovery",
                    icon: "trash",
                    title: String(
                        localized: "storage.workspace.safety.trash.title",
                        defaultValue: "You can put them back"
                    ),
                    detail: String(
                        localized: "storage.workspace.safety.trash.detail",
                        defaultValue: "Confirmed items move to Trash so they can be recovered."
                    )
                ),
            ],
            workflowTitle: String(
                localized: "storage.workspace.workflow.title",
                defaultValue: "From folder to cleanup"
            ),
            workflowSteps: [
                WorkspaceWorkflowStep(
                    id: "choose",
                    icon: "folder.badge.plus",
                    title: String(
                        localized: "storage.workspace.workflow.choose.title",
                        defaultValue: "Choose a folder"
                    ),
                    detail: String(
                        localized: "storage.workspace.workflow.choose.detail",
                        defaultValue: "Grant revocable access with the standard macOS folder picker."
                    )
                ),
                WorkspaceWorkflowStep(
                    id: "explore",
                    icon: "square.grid.2x2",
                    title: String(
                        localized: "storage.workspace.workflow.explore.title",
                        defaultValue: "Explore storage"
                    ),
                    detail: String(
                        localized: "storage.workspace.workflow.explore.detail",
                        defaultValue: "Compare categories and drill into folders using the map and list."
                    )
                ),
                WorkspaceWorkflowStep(
                    id: "review",
                    icon: "checkmark.shield",
                    title: String(
                        localized: "storage.workspace.workflow.review.title",
                        defaultValue: "Review and Trash"
                    ),
                    detail: String(
                        localized: "storage.workspace.workflow.review.detail",
                        defaultValue: "Review the exact selection, then confirm moving it to Trash."
                    )
                ),
            ],
            statusTitle: status.title,
            statusDetail: status.detail
        )
    }

    var cleanupItemResults: [String: FfiStorageCleanupItemResult] {
        guard let storageCleanupResult else { return [:] }
        return storageCleanupResult.items.reduce(into: [:]) { results, item in
            results[item.candidateId] = item
        }
    }

    var cleanupSucceededFully: Bool {
        cleanupPresentation?.isCompleteSuccess == true
    }

    var totalSizeOfCurrent: UInt64 {
        currentEntries.reduce(0) { $0 + $1.size }
    }

    // MARK: - Scan / drill / breadcrumb

    func startScan(grantID: String) async {
        activeGrantID = grantID
        shownLevels = [:]
        scanResult = nil
        currentEntries = []
        breadcrumbs = []
        exclusions = []
        await runScan(
            grantID: grantID,
            sourceReviewID: nil,
            nodeID: nil,
            destination: .root
        )
    }

    /// Compatibility entry point for the current view and pre-Task 7 tests.
    /// Root requests never reuse review authority; direct node requests use
    /// the exact current review when one exists.
    func analyze(grantID: String, nodeID: String? = nil) async {
        guard let nodeID else {
            await startScan(grantID: grantID)
            return
        }
        activeGrantID = grantID
        let reviewID = breadcrumbs.last?.reviewID.isEmpty == false
            ? breadcrumbs.last?.reviewID
            : scanResult?.reviewId
        await runScan(
            grantID: grantID,
            sourceReviewID: reviewID,
            nodeID: nodeID,
            destination: .replaceCurrent
        )
    }

    func cancelScan() {
        guard case let .scanning(grantID, _) = storageFlowState else { return }
        invalidateCurrentOperation()
        storageFlowState = currentEntries.isEmpty
            ? .idle(grantID: grantID)
            : .results
    }

    /// Drill into a current folder, including empty and single-file folders.
    /// Use the inventory's type, not a caller's copy or descendant counts.
    func drillDown(_ entry: FfiDiskUsageEntry) async {
        #if DEBUG
        let navigationStart = ContinuousClock.now
        defer { recordStorageFixtureNavigation(since: navigationStart) }
        #endif
        guard let grantID = activeGrantID,
              let currentEntry = currentEntries.first(where: { $0.nodeId == entry.nodeId }),
              currentEntry.kind == .folder,
              let reviewID = scanResult?.reviewId else { return }
        // Search/category apply to the current folder, not its destination.
        searchText = ""
        selectedCategory = nil
        if let shown = shownLevel(currentEntry.nodeId) {
            showLevel(shown, breadcrumbs: breadcrumbs + [Self.crumb(for: shown)])
            return
        }
        await runScan(
            grantID: grantID,
            sourceReviewID: reviewID,
            nodeID: currentEntry.nodeId,
            destination: .append,
            browsing: true
        )
    }

    /// A level shown in the last 14 minutes, so its review can still act.
    private func shownLevel(_ nodeID: String) -> FfiDiskAnalysisResult? {
        guard let shown = shownLevels[nodeID],
              ContinuousClock.now - shown.shownAt < shownLevelLifetime else { return nil }
        return shown.result
    }

    private static func crumb(for result: FfiDiskAnalysisResult) -> PathComponent {
        PathComponent(name: result.currentLabel, nodeID: result.currentNodeId, reviewID: result.reviewId)
    }

    /// Shows a remembered level at once: no engine call, the same rows and review as before.
    private func showLevel(_ result: FfiDiskAnalysisResult, breadcrumbs crumbs: [PathComponent]) {
        invalidateCurrentOperation()
        clearTransientPresentation()
        storageCleanupResult = nil
        cleanupResult = nil
        cleanupPresentation = nil
        actionFeedback = nil
        scanResult = result
        currentEntries = result.entries.filter { $0.depth == 1 }
        breadcrumbs = crumbs
        storageFlowState = .results
    }

    /// Jump to the breadcrumb at `index`. Does nothing if the user
    /// taps the current crumb (index == count - 1) since that would
    /// be a free re-scan with no new info.
    func navigateToBreadcrumb(_ index: Int) async {
        #if DEBUG
        let navigationStart = ContinuousClock.now
        defer { recordStorageFixtureNavigation(since: navigationStart) }
        #endif
        guard breadcrumbs.indices.contains(index), index < breadcrumbs.count - 1,
              let grantID = activeGrantID else { return }
        let target = breadcrumbs[index]
        // A folder's own review contains its children, not the folder itself.
        // Ancestors belong to their parent's review; the granted root is scanned
        // directly so a synthetic root node is never used as a review candidate.
        searchText = ""
        selectedCategory = nil
        if let shown = shownLevel(target.id) {
            showLevel(shown, breadcrumbs: Array(breadcrumbs.prefix(index + 1)))
            return
        }
        // Not remembered (older than a review lives): asked again, from the kept tree. A folder's
        // own review holds its children, not the folder: ancestors come from their parent's
        // review; the granted root is read directly, never as a candidate.
        let sourceReviewID = index > 0 ? breadcrumbs[index - 1].reviewID : nil
        guard index == 0 || sourceReviewID?.isEmpty == false else { return }
        breadcrumbs = Array(breadcrumbs.prefix(index + 1))
        breadcrumbs[breadcrumbs.count - 1] = PathComponent(name: target.name, nodeID: target.id)
        scanResult = nil
        currentEntries = []
        await runScan(
            grantID: grantID,
            sourceReviewID: sourceReviewID,
            nodeID: index == 0 ? nil : target.id,
            destination: .replaceCurrent,
            browsing: true
        )
    }

    /// Pop one level off the breadcrumb stack. Does nothing at root
    /// since there's nowhere to go back to.
    func navigateBack() async {
        guard breadcrumbs.count > 1 else { return }
        await navigateToBreadcrumb(breadcrumbs.count - 2)
    }

    // MARK: - Confirmation routing

    func toggleSelection(_ nodeID: String) {
        guard storageFlowState == .results,
              let entry = currentEntries.first(where: { $0.nodeId == nodeID }),
              entry.removable else { return }
        if !selectedNodeIDs.insert(nodeID).inserted {
            selectedNodeIDs.remove(nodeID)
        }
    }

    func setHoveredNodeID(_ nodeID: String?) {
        highlightedNodeID = nodeID
    }

    func setKeyboardFocusedNodeID(_ nodeID: String?) {
        highlightedNodeID = nodeID
    }

    @discardableResult
    func beginReview() async -> Bool {
        guard storageFlowState == .results,
              let grantID = activeGrantID,
              let scanResult,
              !scanResult.reviewId.isEmpty else { return false }
        let selectedItems = selectedItemsInResultOrder()
        guard !selectedItems.isEmpty else { return false }
        return await prepareThenReview(grantID: grantID, reviewID: scanResult.reviewId, items: selectedItems)
    }

    func requestDelete(_ entry: FfiDiskUsageEntry) async {
        guard storageFlowState == .results,
              let grantID = activeGrantID,
              let reviewID = scanResult?.reviewId,
              !reviewID.isEmpty,
              let currentEntry = currentEntries.first(where: {
                  $0.nodeId == entry.nodeId && $0.removable
              }) else { return }
        await prepareThenReview(grantID: grantID, reviewID: reviewID, items: [currentEntry])
    }

    /// The engine captures what the chosen rows hold right before the confirmation (a browsed
    /// folder never captured it), so the confirmation shows only what can still go.
    @discardableResult
    private func prepareThenReview(grantID: String, reviewID: String, items: [FfiDiskUsageEntry]) async -> Bool {
        preparationNotice = nil
        let generation = operationGeneration
        let preparation = try? await selectedStorage.prepareSpaceLensCleanup(
            grantID: grantID, reviewID: reviewID, candidateIDs: items.map(\.nodeId))
        guard generation == operationGeneration, activeGrantID == grantID,
              scanResult?.reviewId == reviewID, storageFlowState == .results else { return false }
        let admitted = Set(preparation?.admittedIds ?? [])
        let refused = items.filter { !admitted.contains($0.nodeId) }
        if !refused.isEmpty {
            let refusedIDs = Set(refused.map(\.nodeId))
            for index in currentEntries.indices where refusedIDs.contains(currentEntries[index].nodeId) {
                currentEntries[index].removable = false
            }
            selectedNodeIDs.subtract(refusedIDs)
            preparationNotice = String(format: String(localized: "storage.review.leftOut"), refused.count)
        }
        let kept = items.filter { admitted.contains($0.nodeId) }
        guard !kept.isEmpty else { return false }
        enterReview(grantID: grantID, reviewID: reviewID, selectedItems: kept,
                    selectedEntry: kept.count == 1 ? kept.first : nil)
        return true
    }

    func dismissPreparationNotice() {
        preparationNotice = nil
    }

    /// Reset the deletion-target sentinel after the dialog closes.
    /// Bound from the dialog's Cancel button so the next dialog open
    /// starts from a clean slate.
    func resetDeletionTarget() {
        cancelReview()
    }

    func cancelReview() {
        guard storageFlowState == .reviewing else { return }
        frozenReview = nil
        reviewPresentation = nil
        reviewSelectionNodeIDs = []
        selectedEntry = nil
        storageFlowState = .results
    }

    func cancelReview(confirmationID: UUID) {
        guard reviewPresentation?.id == confirmationID else { return }
        cancelReview()
    }

    func invalidateReviewAccess() {
        // A dispatched operation owns its receipts. Do not erase them while
        // its scoped service/backend is completing or rejecting the attempt.
        guard storageFlowState != .executing else { return }
        presentAccessFailure(.notRequested)
    }

    func executeDeletion(confirmationID: UUID) async {
        await confirmMoveToTrash(confirmationID: confirmationID)
    }

    func executeCleanup(confirmationID: UUID) async {
        await confirmMoveToTrash(confirmationID: confirmationID)
    }

    func confirmMoveToTrash(confirmationID: UUID) async {
        guard storageFlowState == .reviewing,
              let frozenReview,
              frozenReview.presentation.id == confirmationID,
              !frozenReview.candidateIDs.isEmpty else { return }
        let grantID = frozenReview.grantID
        let reviewID = frozenReview.reviewID
        let candidateIDs = frozenReview.candidateIDs
        let candidates = Set(candidateIDs)

        let (generation, cancellation) = beginOperation(grantID: grantID)
        lastCleanupRequestedNodeIDs = candidates
        selectedNodeIDs = []
        reviewSelectionNodeIDs = []
        highlightedNodeID = nil
        selectedEntry = nil
        storageCleanupResult = nil
        cleanupResult = nil
        cleanupPresentation = nil
        storageFlowState = .executing

        do {
            let result = try await selectedStorage.cleanupSpaceLens(
                grantID: grantID,
                reviewID: reviewID,
                candidateIDs: candidateIDs
            )
            guard isCurrentOperation(
                generation: generation,
                grantID: grantID,
                cancellation: cancellation
            ) else { return }
            storageCleanupResult = result
            let presentation = StorageCleanupPresentation(
                review: frozenReview.presentation,
                result: result
            )
            cleanupPresentation = presentation
            cleanupResult = Self.legacyCleanupProjection(
                presentation,
                requestedNodeIDs: candidates
            )
            let movedIDs = result.terminal == .rejected
                ? Set<String>()
                : Set(presentation.items.lazy
                    .filter(\.isConfirmedMoved)
                    .map(\.candidateID))
            currentEntries.removeAll { movedIDs.contains($0.nodeId) }
            self.frozenReview = nil
            reviewPresentation = nil
            storageFlowState = .result
        } catch {
            guard isCurrentOperation(
                generation: generation,
                grantID: grantID,
                cancellation: cancellation
            ) else { return }
            logger.error("Space Lens typed cleanup failed")
            let rejected = FfiStorageCleanupResult(
                items: [],
                filesMoved: 0,
                bytesMoved: 0,
                terminal: .rejected
            )
            let presentation = StorageCleanupPresentation(
                review: frozenReview.presentation,
                result: rejected
            )
            cleanupPresentation = presentation
            cleanupResult = Self.legacyCleanupProjection(
                presentation,
                requestedNodeIDs: candidates
            )
            self.frozenReview = nil
            reviewPresentation = nil
            storageFlowState = .result
        }
    }

    // MARK: - Item actions and exclusions

    func performItemAction(nodeID: String, action: FfiStorageItemAction) async {
        guard storageFlowState == .results || storageFlowState == .reviewing,
              let grantID = activeGrantID,
              let reviewID = scanResult?.reviewId,
              !reviewID.isEmpty,
              let entry = currentEntries.first(where: { $0.nodeId == nodeID }) else { return }
        let generation = operationGeneration
        let result = await selectedStorage.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: entry.nodeId,
            action: action
        )
        guard generation == operationGeneration,
              activeGrantID == grantID,
              scanResult?.reviewId == reviewID else { return }
        actionFeedback = StorageItemActionFeedback(
            safeLabel: entry.displayName,
            terminal: result.terminal,
            reason: result.reason
        )
    }

    func dismissActionFeedback() {
        actionFeedback = nil
    }

    @discardableResult
    func requestExclusion(nodeID: String) -> Bool {
        guard storageFlowState == .results,
              let grantID = activeGrantID,
              let reviewID = scanResult?.reviewId,
              !reviewID.isEmpty,
              let entry = currentEntries.first(where: { $0.nodeId == nodeID }) else {
            return false
        }
        pendingExclusion = PendingStorageExclusion(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: entry.nodeId,
            safeLabel: entry.displayName,
            generation: operationGeneration
        )
        exclusionConfirmation = StorageExclusionConfirmation(safeLabel: entry.displayName)
        return true
    }

    func cancelExclusionConfirmation() {
        pendingExclusion = nil
        exclusionConfirmation = nil
    }

    func confirmExclusion() async {
        await beginConfirmedExclusion()?.value
    }

    /// Consume the button's explicit approval before SwiftUI dismisses the alert.
    /// A Task created by the view would otherwise observe an already-cancelled request.
    @discardableResult
    func beginConfirmedExclusion() -> Task<Void, Never>? {
        guard let request = pendingExclusion,
              exclusionConfirmation != nil else { return nil }
        pendingExclusion = nil
        exclusionConfirmation = nil
        return Task { await executeConfirmedExclusion(request) }
    }

    private func executeConfirmedExclusion(_ request: PendingStorageExclusion) async {
        guard request.generation == operationGeneration,
              activeGrantID == request.grantID,
              scanResult?.reviewId == request.reviewID,
              storageFlowState == .results else { return }

        do {
            _ = try await selectedStorage.excludeItem(
                grantID: request.grantID,
                reviewID: request.reviewID,
                nodeID: request.nodeID
            )
            guard request.generation == operationGeneration,
                  activeGrantID == request.grantID,
                  scanResult?.reviewId == request.reviewID else { return }
            exclusionFeedback = StorageExclusionFeedback(
                operation: .exclude,
                safeLabel: request.safeLabel,
                succeeded: true
            )
            await refreshCurrentLocation()
            await loadExclusions()
        } catch {
            guard request.generation == operationGeneration,
                  activeGrantID == request.grantID else { return }
            exclusionFeedback = StorageExclusionFeedback(
                operation: .exclude,
                safeLabel: request.safeLabel,
                succeeded: false
            )
        }
    }

    func loadExclusions() async {
        guard let grantID = activeGrantID else { return }
        let generation = operationGeneration
        do {
            let refreshed = try await selectedStorage.listExclusions(grantID: grantID)
            guard generation == operationGeneration,
                  activeGrantID == grantID else { return }
            exclusions = refreshed
        } catch {
            guard generation == operationGeneration,
                  activeGrantID == grantID else { return }
            exclusionFeedback = StorageExclusionFeedback(
                operation: .list,
                safeLabel: scanResult?.currentLabel ?? "",
                succeeded: false
            )
        }
    }

    func revokeExclusion(exclusionID: String) async {
        guard let grantID = activeGrantID,
              let exclusion = exclusions.first(where: { $0.exclusionId == exclusionID }),
              revokingExclusionIDs.insert(exclusionID).inserted else { return }
        defer { revokingExclusionIDs.remove(exclusionID) }

        let generation = operationGeneration
        let succeeded = await selectedStorage.revokeExclusion(exclusionID: exclusion.exclusionId)
        guard generation == operationGeneration,
              activeGrantID == grantID else { return }
        exclusionFeedback = StorageExclusionFeedback(
            operation: .revoke,
            safeLabel: exclusion.safeLabel,
            succeeded: succeeded
        )
        guard succeeded else { return }
        await refreshCurrentLocation()
        await loadExclusions()
    }

    func dismissExclusionFeedback() {
        exclusionFeedback = nil
    }

    // MARK: - Post-cleanup bookkeeping

    /// Re-analyzes the current breadcrumb after core-owned cleanup so the
    /// displayed entries reflect the latest on-disk state.
    func applyDeletionAndRefresh() async {
        await refreshCurrentLocation()
        selectedEntry = nil
    }

    func dismissCleanupResultAndRefresh() async {
        guard storageFlowState == .result else { return }
        cleanupPresentation = nil
        await refreshCurrentLocation()
    }

    private func refreshCurrentLocation() async {
        guard let grantID = activeGrantID else { return }
        shownLevels = [:]
        // Cleanup consumes its review and changes directory metadata;
        // exclusions invalidate every review. Rebuild from fresh inventory.
        await runScan(
            grantID: grantID,
            sourceReviewID: nil,
            nodeID: nil,
            destination: .restoreLocation(breadcrumbs.dropFirst().map(\.name))
        )
    }

    // MARK: - Operation ownership

    private enum ScanDestination {
        case root
        case append
        case replaceCurrent
        case restoreLocation([String])
    }

    private func runScan(
        grantID: String,
        sourceReviewID: String?,
        nodeID: String?,
        destination: ScanDestination,
        browsing: Bool = false
    ) async {
        let (generation, cancellation) = beginOperation(grantID: grantID)
        clearTransientPresentation()
        storageCleanupResult = nil
        cleanupResult = nil
        cleanupPresentation = nil
        actionFeedback = nil
        lastCleanupRequestedNodeIDs = []
        var remainingFolders: ArraySlice<String> = []
        if case let .restoreLocation(names) = destination {
            remainingFolders = names[...]
            scanResult = nil
            currentEntries = []
            breadcrumbs = []
        }
        storageFlowState = .scanning(
            grantID: grantID,
            progress: StorageScanProgress(reviewedEntries: 0, percentage: 0)
        )

        do {
            var nextReviewID = sourceReviewID
            var nextNodeID = nodeID
            var walksTheDisk = !browsing
            while true {
                // A scan walks the disk once; finding folders inside it by name reads the kept tree.
                let operation = walksTheDisk
                    ? selectedStorage.analyze(grantID: grantID, sourceReviewID: nextReviewID, nodeID: nextNodeID,
                                              maxDepth: Self.scanMaxDepth, cancelToken: cancellation)
                    : selectedStorage.browse(grantID: grantID, sourceReviewID: nextReviewID, nodeID: nextNodeID,
                                             maxDepth: Self.scanMaxDepth, cancelToken: cancellation)
                walksTheDisk = false
                let progressConsumer = Task { [weak self] in
                    for await progress in operation.stream {
                        guard let self else { return }
                        self.acceptProgress(progress, generation: generation,
                            grantID: grantID, cancellation: cancellation)
                    }
                }
                defer { progressConsumer.cancel() }

                let result = try await operation.task.value
                guard isCurrentOperation(generation: generation, grantID: grantID,
                    cancellation: cancellation) else { return }
                scanResult = result
                currentEntries = result.entries.filter { $0.depth == 1 }
                applyBreadcrumbResult(result, destination: destination)
                if result.coverage.terminal != .cancelled, !result.reviewId.isEmpty {
                    shownLevels[result.currentNodeId] = (result, ContinuousClock.now)
                }

                if Self.isEmptyHardAccessFailure(result) {
                    breadcrumbs = []
                    storageFlowState = .unavailable(.unavailable)
                    return
                }
                guard result.coverage.terminal == .completed,
                      let name = remainingFolders.first else { break }
                // Names only locate a fresh read-only folder candidate. Never
                // reuse old IDs, construct paths, or restore cleanup selections.
                let matches = currentEntries.filter { $0.kind == .folder && $0.displayName == name }
                guard matches.count == 1, !result.reviewId.isEmpty else { break }
                remainingFolders.removeFirst()
                nextReviewID = result.reviewId
                nextNodeID = matches[0].nodeId
            }
            storageFlowState = .results
        } catch {
            guard isCurrentOperation(
                generation: generation,
                grantID: grantID,
                cancellation: cancellation
            ) else { return }
            logger.error("selected-root analysis failed")
            if case .restoreLocation = destination {
                scanResult = nil
                currentEntries = []
                breadcrumbs = []
                storageFlowState = .unavailable(Self.accessState(for: error) ?? .unavailable)
            } else if currentEntries.isEmpty, let state = Self.accessState(for: error) {
                breadcrumbs = []
                storageFlowState = .unavailable(state)
            } else if currentEntries.isEmpty {
                storageFlowState = .failed(grantID: grantID)
            } else {
                storageFlowState = .results
            }
        }
    }

    private func acceptProgress(
        _ progress: FfiProgressInfo,
        generation: UInt64,
        grantID: String,
        cancellation: CancellationToken
    ) {
        guard isCurrentOperation(
            generation: generation,
            grantID: grantID,
            cancellation: cancellation
        ), case .scanning = storageFlowState else { return }
        let boundedCount = progress.total > 0
            ? min(progress.current, progress.total)
            : progress.current
        storageFlowState = .scanning(
            grantID: grantID,
            progress: StorageScanProgress(
                reviewedEntries: boundedCount,
                percentage: progress.percentage
            )
        )
    }

    private func applyBreadcrumbResult(
        _ result: FfiDiskAnalysisResult,
        destination: ScanDestination
    ) {
        let component = PathComponent(
            name: result.currentLabel,
            nodeID: result.currentNodeId,
            reviewID: result.reviewId
        )
        switch destination {
        case .root:
            breadcrumbs = [component]
        case .append, .restoreLocation:
            breadcrumbs.append(component)
        case .replaceCurrent:
            if breadcrumbs.isEmpty {
                breadcrumbs = [component]
            } else {
                breadcrumbs[breadcrumbs.count - 1] = component
            }
        }
    }

    private func beginOperation(grantID: String) -> (UInt64, CancellationToken) {
        operationCancellation?.cancel()
        operationGeneration += 1
        let cancellation = CancellationToken()
        operationCancellation = cancellation
        activeGrantID = grantID
        return (operationGeneration, cancellation)
    }

    private func invalidateCurrentOperation() {
        operationCancellation?.cancel()
        operationCancellation = nil
        operationGeneration += 1
    }

    private func isCurrentOperation(
        generation: UInt64,
        grantID: String,
        cancellation: CancellationToken
    ) -> Bool {
        generation == operationGeneration
            && activeGrantID == grantID
            && operationCancellation === cancellation
            && !cancellation.isCancelled()
    }

    private func clearTransientPresentation() {
        selectedNodeIDs = []
        reviewSelectionNodeIDs = []
        selectedEntry = nil
        highlightedNodeID = nil
        frozenReview = nil
        reviewPresentation = nil
        pendingExclusion = nil
        exclusionConfirmation = nil
    }

    private func selectedItemsInResultOrder() -> [FfiDiskUsageEntry] {
        var seen: Set<String> = []
        return currentEntries.filter { entry in
            entry.removable
                && selectedNodeIDs.contains(entry.nodeId)
                && seen.insert(entry.nodeId).inserted
        }
    }

    private func enterReview(
        grantID: String,
        reviewID: String,
        selectedItems: [FfiDiskUsageEntry],
        selectedEntry: FfiDiskUsageEntry?
    ) {
        let candidateIDs = selectedItems.map(\.nodeId)
        let selectedNodeIDs = Set(candidateIDs)
        let totalBytes = selectedItems.reduce(into: UInt64(0)) { total, entry in
            let (sum, overflow) = total.addingReportingOverflow(entry.storageContentSize)
            total = overflow ? .max : sum
        }
        let presentation = StorageReviewPresentation(
            grantLabel: selectedItems.first?.locationLabel ?? scanResult?.currentLabel ?? "",
            items: selectedItems,
            totalBytes: totalBytes
        )
        frozenReview = FrozenStorageReview(
            grantID: grantID,
            reviewID: reviewID,
            candidateIDs: candidateIDs,
            presentation: presentation
        )
        reviewPresentation = presentation
        self.selectedNodeIDs = selectedNodeIDs
        reviewSelectionNodeIDs = selectedNodeIDs
        self.selectedEntry = selectedEntry
        storageFlowState = .reviewing
    }

    private static func isEmptyHardAccessFailure(_ result: FfiDiskAnalysisResult) -> Bool {
        guard result.entries.isEmpty else { return false }
        return result.issueReasons.contains {
            $0 == .permissionDenied || $0 == .inputUnavailable || $0 == .identityChanged
        }
    }

    private static func accessFailureMessage(for state: AccessState) -> String {
        state.failureMessage
    }

    private static func accessState(for error: any Error) -> AccessState? {
        guard let error = error as? FileAccessError else { return nil }
        return switch error {
        case .grantNotFound: .notRequested
        case .denied: .denied
        case .staleBookmark, .identityChanged: .staleBookmark
        case .unavailable, .volumeUnavailable, .readOnlyVolume, .persistenceFailure: .unavailable
        }
    }

    private static func legacyCleanupProjection(
        _ result: StorageCleanupPresentation,
        requestedNodeIDs: Set<String>
    ) -> FfiCleanupResult {
        var errors = result.items.compactMap {
            $0.isConfirmedMoved ? nil : $0.safeLabel
        }
        if !result.isCompleteSuccess {
            errors.append(String(localized: "Some items were not completed."))
        }
        return FfiCleanupResult(
            filesDeleted: result.movedCount,
            plannedFiles: UInt64(requestedNodeIDs.count),
            isDryRun: false,
            bytesFreed: result.movedBytes,
            logicalBytesRemoved: result.movedBytes,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 0,
            mode: .trash,
            errors: errors,
            durationSecs: 0
        )
    }

    // MARK: - Static formatting helpers
    //
    // Pure functions kept on the VM type so the View and tests share
    // the same source of truth. `nonisolated` so they don't drag the
    // MainActor isolation into the call site.

    nonisolated static func folderName(for path: String) -> String {
        (path as NSString).lastPathComponent
    }

    /// Cached `NumberFormatter` for locale-aware count formatting.
    /// Lives behind a `nonisolated` accessor because `NumberFormatter`
    /// is reference-typed but used as a constant after init.
    private nonisolated(unsafe) static let countFormatter: NumberFormatter = {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        return formatter
    }()

    nonisolated static func formatCount(_ count: UInt64) -> String {
        countFormatter.string(from: NSNumber(value: count)) ?? "\(count)"
    }

    nonisolated static func percentage(of part: UInt64, in total: UInt64) -> Double {
        guard total > 0 else { return 0 }
        return Double(part) / Double(total) * 100.0
    }
}

#if DEBUG
enum StorageFixtureMode: String, Sendable {
    case idle
    case complete
    case partial
    /// Scanned on click: 210,000 entries reviewed over a couple of seconds, some not readable,
    /// as a real ~/Library is.
    case largeScan
    /// Scanned on click: progress, then an error that is not about access.
    case scanFails
    /// Space Lens stays idle; Large & Old Files gets a thousand rows to scroll.
    case largeFiles
    /// A scanned Library three folders deep (Developer › Xcode › DerivedData) and one folder the
    /// scan did not keep (`Old Projects`). Each walk of the disk takes 400 ms, as a real scan takes
    /// longer than a click should; the probe shows how many walks ran and the slowest navigation.
    case tree

    static func parse(arguments: [String]) -> StorageFixtureMode? {
        let flag = "-uiTestStorageFixture"
        let indexes = arguments.indices.filter { arguments[$0] == flag }
        guard indexes.count == 1,
              let flagIndex = indexes.first,
              arguments.index(after: flagIndex) < arguments.endIndex,
              arguments.index(flagIndex, offsetBy: 2) == arguments.endIndex else {
            return nil
        }
        return StorageFixtureMode(rawValue: arguments[arguments.index(after: flagIndex)])
    }
}

private enum StorageFixtureError: Error {
    case invalidOpaqueInput
    case analysisFailed
}

final class StorageFixtureService: SelectedStorageAccessService, @unchecked Sendable {
    static let grantID = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    static let reviewID = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
    static let rootNodeID = "cccccccccccccccccccccccccccccccccccccccccccccccc"
    static let eligibleCandidateID = "dddddddddddddddddddddddddddddddddddddddddddddddd"
    static let protectedCandidateID = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
    private static let exclusionID = "ffffffffffffffffffffffffffffffffffffffffffffffff"
    private static let eligibleBytes: UInt64 = 67_108_864

    let mode: StorageFixtureMode
    private(set) var cleanupCandidateRequests: [[String]] = []
    private let scanLock = NSLock()
    private var walks = 0
    private var walkedFolders: Set<String> = []
    /// Walks of the disk `tree` ran, as the engine walks: every scan, and a browse into a folder
    /// whose contents the scan did not keep, the first time only.
    var scanCount: Int { scanLock.withLock { walks } }

    func browse(
        grantID: String,
        sourceReviewID: String?,
        nodeID: String?,
        maxDepth: UInt8,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiDiskAnalysisResult, Error>) {
        guard mode == .tree else {
            return analyze(grantID: grantID, sourceReviewID: sourceReviewID, nodeID: nodeID,
                           maxDepth: maxDepth, cancelToken: cancelToken)
        }
        let (stream, continuation) = AsyncStream<FfiProgressInfo>.makeStream()
        let task = Task<FfiDiskAnalysisResult, Error> { [self] in
            defer { continuation.finish() }
            guard grantID == Self.treeGrantID, maxDepth == 2, !cancelToken.isCancelled(),
                  (sourceReviewID == nil) == (nodeID == nil),
                  let node = nodeID.map(Self.treeNode(id:)) ?? Self.treeRoot else {
                throw StorageFixtureError.invalidOpaqueInput
            }
            let walks = scanLock.withLock { () -> Bool in
                guard !node.retained, walkedFolders.insert(node.id).inserted else { return false }
                self.walks += 1
                return true
            }
            if walks { try await Task.sleep(for: .milliseconds(400)) }
            return Self.treeResult(for: node)
        }
        return (stream, task)
    }

    func prepareSpaceLensCleanup(grantID: String, reviewID: String,
                                 candidateIDs: [String]) async throws -> FfiStorageCleanupPreparation {
        guard grantID == Self.grantID || grantID == Self.treeGrantID else { throw StorageFixtureError.invalidOpaqueInput }
        return FfiStorageCleanupPreparation(admittedIds: candidateIDs, refusedIds: [])
    }

    init(mode: StorageFixtureMode) {
        self.mode = mode
    }

    /// `-uiTestFixtureThumbnails`: real QuickLook thumbnails for the rows, to measure scrolling
    /// with thumbnails. The sample images come from the DEBUG measurement aid, not from here.
    func largeFileThumbnail(grantID: String, candidateID: String, cacheKey: String,
                            pointSize: CGFloat, scale: CGFloat) async -> NSImage? {
        guard let images = await DebugFrameProbe.thumbnailSamples() else { return nil }
        let url = images[abs(candidateID.hashValue) % images.count]
        return await LargeFileThumbnailService.shared.thumbnail(for: url, key: cacheKey, pointSize: pointSize, scale: scale)
    }

    func analyze(
        grantID: String,
        sourceReviewID: String?,
        nodeID: String?,
        maxDepth: UInt8,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiDiskAnalysisResult, Error>) {
        let (stream, continuation) = AsyncStream<FfiProgressInfo>.makeStream()
        let mode = self.mode
        if mode == .tree {
            let task = Task<FfiDiskAnalysisResult, Error> { [self] in
                defer { continuation.finish() }
                guard grantID == Self.treeGrantID, maxDepth == 2, !cancelToken.isCancelled(),
                      (sourceReviewID == nil) == (nodeID == nil),
                      let node = nodeID.map(Self.treeNode(id:)) ?? Self.treeRoot else {
                    throw StorageFixtureError.invalidOpaqueInput
                }
                scanLock.withLock { walks += 1 }
                try await Task.sleep(for: .milliseconds(400))
                return Self.treeResult(for: node)
            }
            return (stream, task)
        }
        let task = Task<FfiDiskAnalysisResult, Error> {
            defer { continuation.finish() }
            guard grantID == Self.grantID,
                  sourceReviewID == nil,
                  nodeID == nil,
                  maxDepth == 2,
                  !cancelToken.isCancelled() else {
                throw StorageFixtureError.invalidOpaqueInput
            }
            if mode == .largeScan || mode == .scanFails {
                for reviewed in stride(from: 30_000, through: 210_000, by: 30_000) {
                    try await Task.sleep(for: .milliseconds(250))
                    continuation.yield(FfiProgressInfo(current: UInt64(reviewed), total: 0,
                                                       message: "storage.enumerating", percentage: 0))
                }
            }
            if mode == .scanFails { throw StorageFixtureError.analysisFailed }
            return Self.analysisResult(mode: mode)
        }
        return (stream, task)
    }

    func dispatchItemAction(
        grantID: String,
        reviewID: String,
        nodeID: String,
        action: FfiStorageItemAction
    ) async -> FfiStorageItemActionResult {
        guard grantID == Self.grantID,
              reviewID == Self.reviewID,
              Self.entryIDs.contains(nodeID) else {
            return FfiStorageItemActionResult(terminal: .rejected, reason: .missingAuthority)
        }
        return FfiStorageItemActionResult(terminal: .dispatched, reason: .notApplicable)
    }

    func dispatchLargeFileItemAction(
        grantID: String,
        candidateID: String,
        action: FfiStorageItemAction
    ) async -> FfiStorageItemActionResult {
        // Fixture rows name no file on disk.
        FfiStorageItemActionResult(terminal: .unsupported, reason: .unsupportedType)
    }

    func excludeLargeFile(grantID: String, candidateID: String, folder: Bool) async throws -> FfiExclusionAdd {
        throw StorageFixtureError.invalidOpaqueInput
    }

    func exclusionStates(grantID: String) async throws -> [FfiExclusionState] { [] }

    func excludeItem(
        grantID: String,
        reviewID: String,
        nodeID: String
    ) async throws -> FfiStorageExclusion {
        guard grantID == Self.grantID,
              reviewID == Self.reviewID,
              Self.entryIDs.contains(nodeID) else {
            throw StorageFixtureError.invalidOpaqueInput
        }
        return FfiStorageExclusion(exclusionId: Self.exclusionID, safeLabel: "Archive Cache")
    }

    func listExclusions(grantID: String) async throws -> [FfiStorageExclusion] {
        guard grantID == Self.grantID else { throw StorageFixtureError.invalidOpaqueInput }
        return []
    }

    func revokeExclusion(exclusionID: String) async -> Bool {
        exclusionID == Self.exclusionID
    }

    func cleanupSpaceLens(
        grantID: String,
        reviewID: String,
        candidateIDs: [String]
    ) async throws -> FfiStorageCleanupResult {
        guard grantID == Self.grantID,
              reviewID == Self.reviewID,
              candidateIDs == [Self.eligibleCandidateID] else {
            return Self.rejectedCleanup
        }
        cleanupCandidateRequests.append(candidateIDs)
        return FfiStorageCleanupResult(
            items: [
                FfiStorageCleanupItemResult(
                    candidateId: Self.eligibleCandidateID,
                    safeLabel: "Archive Cache",
                    bytes: Self.eligibleBytes,
                    terminal: .movedToTrash
                ),
            ],
            filesMoved: 1,
            bytesMoved: Self.eligibleBytes,
            terminal: .completed
        )
    }

    func scanLargeFiles(
        grantID: String,
        minSizeBytes: UInt64,
        maxResults: UInt32,
        cancelToken: CancellationToken
    ) async throws -> FfiLargeFileScanResult {
        try closedLargeFileResult(grantID: grantID)
    }

    func scanOldFiles(
        grantID: String,
        minAgeDays: UInt64,
        maxResults: UInt32,
        cancelToken: CancellationToken
    ) async throws -> FfiLargeFileScanResult {
        try closedLargeFileResult(grantID: grantID)
    }

    func scanLargeOldFiles(
        grantID: String,
        minSizeBytes: UInt64,
        minAgeDays: UInt64,
        maxResults: UInt32,
        cancelToken: CancellationToken
    ) async throws -> FfiLargeFileScanResult {
        try closedLargeFileResult(grantID: grantID)
    }

    func cleanup(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult {
        guard grantID == Self.grantID else { throw StorageFixtureError.invalidOpaqueInput }
        return FfiCleanupResult(
            filesDeleted: 0,
            plannedFiles: 0,
            isDryRun: false,
            bytesFreed: 0,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 0,
            mode: .trash,
            errors: ["Unsupported fixture operation"],
            durationSecs: 0
        )
    }

    private func closedLargeFileResult(grantID: String) throws -> FfiLargeFileScanResult {
        guard grantID == Self.grantID else { throw StorageFixtureError.invalidOpaqueInput }
        if mode == .largeFiles {
            let files = Self.manyLargeFiles
            return FfiLargeFileScanResult(files: files, totalSize: files.reduce(0) { $0 + $1.size },
                                          terminal: .completed, issueReasons: [])
        }
        return FfiLargeFileScanResult(
            files: [],
            totalSize: 0,
            terminal: .unsupported,
            issueReasons: [.inputUnavailable]
        )
    }

    private static let entryIDs: Set<String> = [eligibleCandidateID, protectedCandidateID]

    /// `tree` scans the Library fixture folder (`-uiTestFixtureFolders`), so the folder menu names it.
    static let treeGrantID = "fixture-library"

    struct TreeNode: Sendable {
        let id: String
        let name: String
        let category: FfiStorageCategory
        /// Files have a size of their own; folders add up their children.
        let fileSize: UInt64
        let children: [TreeNode]?
        /// False: the scan did not keep this folder's contents (too deep or over the memory limit).
        let retained: Bool

        static func file(_ name: String, _ size: UInt64, _ category: FfiStorageCategory) -> TreeNode {
            TreeNode(id: "tree-" + name, name: name, category: category, fileSize: size, children: nil, retained: true)
        }
        static func folder(_ name: String, _ category: FfiStorageCategory, retained: Bool = true,
                           _ children: [TreeNode]) -> TreeNode {
            TreeNode(id: "tree-" + name, name: name, category: category, fileSize: 0, children: children, retained: retained)
        }
        var size: UInt64 { children.map { $0.reduce(0) { $0 + $1.size } } ?? fileSize }
        var fileCount: UInt64 { children.map { $0.reduce(0) { $0 + $1.fileCount } } ?? 1 }
        var folderCount: UInt64 { children.map { $0.reduce(0) { $0 + $1.folderCount + ($1.children == nil ? 0 : 1) } } ?? 0 }
    }

    static let treeRoot = TreeNode.folder("Library", .other, [
        .folder("Developer", .developer, [
            .folder("Xcode", .developer, [
                .folder("DerivedData", .developer, [
                    .folder("EmeraldDemo-abcdef", .developer, [.file("build.db", 3_400_000_000, .developer)]),
                    .file("info.plist", 4_096, .developer),
                ]),
                .folder("Archives", .developer, [.file("EmeraldDemo.xcarchive", 1_900_000_000, .developer)]),
            ]),
            .folder("CoreSimulator", .developer, [.file("device.img", 6_200_000_000, .developer)]),
        ]),
        .folder("Caches", .caches, [
            .folder("com.example.Editor", .caches, [.file("cache.db", 2_100_000_000, .caches)]),
        ]),
        .folder("Application Support", .appData, [
            .folder("Example", .appData, [.file("store.sqlite", 1_300_000_000, .appData)]),
        ]),
        .folder("Old Projects", .documents, retained: false, [
            .folder("Prototype 2019", .documents, [.file("notes.txt", 800_000_000, .documents)]),
        ]),
        .file("Photos Export.zip", 4_700_000_000, .archives),
        .file("Interview.mov", 2_600_000_000, .video),
    ])

    static func treeNode(id: String) -> TreeNode? {
        func find(_ node: TreeNode) -> TreeNode? {
            if node.id == id { return node }
            for child in node.children ?? [] { if let found = find(child) { return found } }
            return nil
        }
        return find(treeRoot)
    }

    static func treeResult(for node: TreeNode) -> FfiDiskAnalysisResult {
        let children = node.children ?? []
        let entries = children.map { child in
            FfiDiskUsageEntry(
                nodeId: child.id, displayName: child.name, locationLabel: node.name, size: child.size,
                fileCount: child.fileCount, folderCount: child.folderCount, depth: 1,
                kind: child.children == nil ? .file : .folder, category: child.category,
                removable: false, sharedContent: nil
            )
        }.sorted { $0.size > $1.size }
        var byCategory: [FfiStorageCategory: (bytes: UInt64, files: UInt64)] = [:]
        for entry in entries {
            byCategory[entry.category, default: (0, 0)].bytes += entry.size
            byCategory[entry.category, default: (0, 0)].files += entry.fileCount
        }
        return FfiDiskAnalysisResult(
            currentNodeId: node.id,
            currentLabel: node.name,
            reviewId: "review-" + node.id,
            entries: entries,
            totalSize: node.size,
            totalFiles: node.fileCount,
            totalFolders: node.folderCount,
            categorySummaries: byCategory
                .map { FfiStorageCategorySummary(category: $0.key, bytes: $0.value.bytes, fileCount: $0.value.files) }
                .sorted { $0.bytes > $1.bytes },
            coverage: FfiStorageCoverage(terminal: .completed, issueReasons: [],
                                         reviewedEntries: UInt64(entries.count), unavailableEntries: 0, skippedEntries: 0)
        )
    }

    /// No file behind any row: the engine refuses every action, so nothing can be touched.
    static let manyLargeFiles: [FfiLargeFile] = (0..<1_000).map { index in
        let kinds = ["mov", "zip", "dmg", "pdf", "psd"]
        return FfiLargeFile(
            candidateId: String(format: "fixture-large-%04d", index),
            displayName: "Fixture file \(index).\(kinds[index % kinds.count])",
            locationLabel: "Fixture",
            size: UInt64(60 + index % 200) * 1_048_576,
            ageDays: UInt64(index % 900),
            relativeLocation: "Projects/Archive \(index % 12)"
        )
    }

    private static var rejectedCleanup: FfiStorageCleanupResult {
        FfiStorageCleanupResult(items: [], filesMoved: 0, bytesMoved: 0, terminal: .rejected)
    }

    /// What a real ~/Library shows: folders with hundreds of thousands of files, several
    /// categories, protected rows and a long name. Rows only; every action is refused.
    static let libraryEntries: [FfiDiskUsageEntry] = [
        ("Caches", UInt64(41_200_000_000), UInt64(693_101), UInt64(12_408), FfiStorageCategory.caches, false),
        ("Application Support", 2_210_000_000_000, 1_204_377, 88_016, .appData, false),
        ("Containers", 96_400_000_000, 402_118, 31_022, .appData, false),
        ("Developer", 58_700_000_000, 214_930, 19_874, .developer, false),
        ("Logs", 1_310_000_000, 9_412, 311, .caches, false),
        ("Group Containers", 7_900_000_000, 51_207, 4_115, .appData, false),
        ("A folder with a very long name that keeps going past the size column", 912_000_000, 1_204, 87, .other, true),
    ].enumerated().map { index, row in
        FfiDiskUsageEntry(
            nodeId: String(format: "fixture-library-%02d", index),
            displayName: row.0,
            locationLabel: "Library",
            size: row.1,
            fileCount: row.2,
            folderCount: row.3,
            depth: 1,
            kind: .folder,
            category: row.4,
            removable: row.5, sharedContent: nil
        )
    }

    private static func analysisResult(mode: StorageFixtureMode) -> FfiDiskAnalysisResult {
        let fixed = [
            FfiDiskUsageEntry(
                nodeId: eligibleCandidateID,
                displayName: "Archive Cache",
                locationLabel: "Selected Storage Fixture",
                size: eligibleBytes,
                fileCount: 1,
                folderCount: 0,
                depth: 1,
                kind: .file,
                category: .archives,
                removable: true, sharedContent: nil
            ),
            FfiDiskUsageEntry(
                nodeId: protectedCandidateID,
                displayName: "System Data",
                locationLabel: "Selected Storage Fixture",
                size: 16_777_216,
                fileCount: 1,
                folderCount: 0,
                depth: 1,
                kind: .file,
                category: .other,
                removable: false, sharedContent: nil
            ),
        ]
        let entries = mode == .largeScan ? fixed + libraryEntries : fixed
        let isPartial = mode == .partial || mode == .largeScan
        return FfiDiskAnalysisResult(
            currentNodeId: rootNodeID,
            currentLabel: "Selected Storage Fixture",
            reviewId: reviewID,
            entries: entries,
            totalSize: entries.reduce(0) { $0 + $1.size },
            totalFiles: 2,
            totalFolders: 0,
            categorySummaries: [],
            coverage: FfiStorageCoverage(
                terminal: isPartial ? .partial : .completed,
                issueReasons: isPartial ? [.permissionDenied] : [],
                reviewedEntries: mode == .largeScan ? 210_000 : 2,
                unavailableEntries: isPartial ? 1 : 0,
                skippedEntries: 0
            )
        )
    }
}

extension SpaceLensViewModel {
    static func fixtureAwareDefault(arguments: [String]) -> SpaceLensViewModel {
        if arguments.contains(StorageRealIntegrationEnvironment.launchArgument) {
            return SpaceLensViewModel(
                selectedStorage: LiveSelectedStorageAccessService(
                    store: StorageRealIntegrationEnvironment.makeBookmarkStore()
                )
            )
        }
        guard let mode = StorageFixtureMode.parse(arguments: arguments) else {
            return SpaceLensViewModel()
        }
        return makeFixture(mode: mode)
    }

    static func makeFixture(mode: StorageFixtureMode) -> SpaceLensViewModel {
        let viewModel = SpaceLensViewModel(selectedStorage: StorageFixtureService(mode: mode))
        viewModel.storageFixtureMode = mode
        return viewModel
    }

    func prepareStorageFixtureIfNeeded() async {
        guard let mode = storageFixtureMode,
              storageFixtureReadyValue == nil,
              !storageFixturePreparing else { return }
        storageFixturePreparing = true
        defer { storageFixturePreparing = false }
        if mode == .idle || mode == .largeFiles {
            storageFixtureReadyValue = "mode=idle"
            return
        }
        if mode == .largeScan || mode == .scanFails {
            storageFixtureReadyValue = "mode=\(mode.rawValue)"
            return
        }
        if mode == .tree {
            await startScan(grantID: StorageFixtureService.treeGrantID)
            refreshStorageFixtureProbe()
            return
        }
        await startScan(grantID: StorageFixtureService.grantID)
        guard storageFixtureMode == mode, storageFlowState == .results else { return }
        storageFixtureReadyValue = "mode=\(mode.rawValue)"
    }

    /// `tree`: the probe reads "mode=tree scans=<walks> maxNavMs=<slowest navigation>".
    func refreshStorageFixtureProbe() {
        guard storageFixtureMode == .tree, let service = selectedStorage as? StorageFixtureService else { return }
        storageFixtureReadyValue = "mode=tree scans=\(service.scanCount) maxNavMs=\(storageFixtureMaxNavigationMs)"
    }

    /// Times one navigation (drill, back, breadcrumb) from the click to the folder on screen.
    func recordStorageFixtureNavigation(since start: ContinuousClock.Instant) {
        guard storageFixtureMode == .tree else { return }
        let elapsed = ContinuousClock.now - start
        let ms = Int(elapsed.components.seconds * 1_000 + elapsed.components.attoseconds / 1_000_000_000_000_000)
        storageFixtureMaxNavigationMs = max(storageFixtureMaxNavigationMs, ms)
        refreshStorageFixtureProbe()
    }
}
#endif
