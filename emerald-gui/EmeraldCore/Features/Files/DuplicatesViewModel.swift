import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "Duplicates")

/// ViewModel powering ``DuplicatesView``.
///
/// Owns the duplicate-scan flow (idle → scanning → loaded →
/// cleaning → completed/error) plus the group-expansion and
/// per-group / per-file selection state. Every scan starts with no selection;
/// the user may explicitly select only non-keeper copies, and may choose which copy is kept.
@MainActor
final class DuplicatesViewModel: ObservableObject {

    /// Six-state machine — `completed` and `error` carry payloads
    /// so the View can render the result card without needing
    /// extra published properties.
    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case cleaning
        case completed(filesDeleted: UInt64, bytesFreed: UInt64, errors: [String])
        case error(String)
    }

    /// Sort options exposed in the toolbar Picker. A nested value type,
    /// so monolith tests can read `.allCases` etc. off the main actor.
    enum SortOrder: String, CaseIterable, Identifiable {
        case size = "Size"
        case count = "File Count"
        case name = "Name"
        public var id: String { rawValue }

        /// Localized picker label; rawValue stays a stable id.
        public var displayName: String {
            switch self {
            case .size:  return String(localized: "duplicates.sort.size")
            case .count: return String(localized: "duplicates.sort.count")
            case .name:  return String(localized: "duplicates.sort.name")
            }
        }

        public var icon: String {
            switch self {
            case .size:  return "arrow.up.arrow.down"
            case .count: return "number"
            case .name:  return "textformat"
            }
        }
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var scanResult: FfiDuplicateScanResult? {
        didSet { reviewIdentity = UUID(); invalidateConfirmation(); onOverviewReport?(overviewReport) }
    }
    var onOverviewReport: ((OverviewReport?) -> Void)?

    /// The extra copies that can be moved: what Duplicates itself offers. Copies in a Git
    /// project or an app's folder are shown there, never counted here.
    private var overviewReport: OverviewReport? {
        guard let scanResult, let activeGrantID else { return nil }
        return OverviewReport(
            items: scanResult.groups.flatMap { group in
                group.candidates.filter(Self.isMovable).map {
                    .init(grantID: activeGrantID, folder: $0.relativeLocation, name: $0.displayName, bytes: group.fileSize)
                }
            },
            isPartial: scanResult.notCheckedCount > 0
        )
    }
    @Published var selectedCandidateIds: Set<String> = [] {
        didSet { if oldValue != selectedCandidateIds { invalidateConfirmation() } }
    }
    @Published var expandedGroups: Set<Int> = []
    @Published var sortOrder: SortOrder = .size
    @Published private(set) var confirmation: ScanCleanConfirmation?
    @Published var minSizeMB: Double = 10
    @Published var deletionMode: FfiDeletionMode {
        didSet { if oldValue != deletionMode { invalidateConfirmation() } }
    }
    @Published var cleanupResult: FfiCleanupResult? = nil

    /// The slider's stops in megabytes; 0 is "All sizes".
    static let minimumSizeStops: [Double] = [0, 1, 10, 50, 100, 500, 1000]

    /// Bytes sent to the scan; the label shows exactly these bytes in Finder units (1 MB =
    /// 1,000,000 bytes, as Large & Old Files counts). "All sizes" still skips empty files.
    var minimumSizeBytes: UInt64 {
        max(1, UInt64(minSizeMB * 1_000_000))
    }

    var minimumSizeDisplayValue: String {
        minSizeMB == 0 ? String(localized: "duplicates.minSize.all") : minimumSizeBytes.formattedBytes
    }

    /// The size the scan compared from, said with every result.
    var comparedCriterion: String {
        minSizeMB == 0 ? String(localized: "duplicates.criterion.all")
            : String(format: String(localized: "duplicates.criterion"), minimumSizeDisplayValue)
    }

    /// Smaller files are never compared, so an empty result names the threshold.
    var emptyResultMessage: String {
        String(format: String(localized: "duplicates.empty.message"), minimumSizeDisplayValue)
    }

    // MARK: - Export

    /// Flatten safe display metadata into an export table. Opaque selection
    /// capabilities and filesystem paths never enter exported content.
    func exportTable() -> ExportTable {
        let headers = ["Group", "Name", "Location", "Size (bytes)", "Keeper"]
        var rows: [[String]] = []
        for (index, group) in (scanResult?.groups ?? []).enumerated() {
            for candidate in group.candidates {
                rows.append([
                    String(index + 1),
                    candidate.displayName,
                    candidate.locationLabel,
                    String(group.fileSize),
                    candidate.isKeeper ? "yes" : "no",
                ])
            }
        }
        return ExportTable(headers: headers, rows: rows)
    }

    // MARK: - Engine

    private let selectedDuplicates: any SelectedDuplicateAccessService
    private let deletionPresentation: DeletionPolicyPresentation
    private var activeScanToken: CancellationToken?
    private var activeGrantID: String?
    private let confirmationState = ScanCleanConfirmationState()
    private var reviewIdentity = UUID()
    var reviewGrantID: String? { activeGrantID }

    init(selectedDuplicates: any SelectedDuplicateAccessService = LiveSelectedDuplicateAccessService()) {
        self.selectedDuplicates = selectedDuplicates
        let presentation = DeletionPolicyPresentation(
            policy: selectedDuplicates.deletionPolicy(feature: .duplicatesClean)
        )
        self.deletionPresentation = presentation
        self.deletionMode = presentation.defaultMode
    }

#if DEBUG
    private(set) var isUITestFixtureReady = false

    static func makeDefault(
        arguments: [String] = ProcessInfo.processInfo.arguments,
        liveService: () -> any SelectedDuplicateAccessService = { LiveSelectedDuplicateAccessService() }
    ) -> DuplicatesViewModel {
        if arguments.contains(DuplicatesRealIntegrationEnvironment.launchArgument) {
            return DuplicatesViewModel(
                selectedDuplicates: LiveSelectedDuplicateAccessService(
                    store: DuplicatesRealIntegrationEnvironment.makeBookmarkStore()
                )
            )
        }
        guard launchArgumentValue("uiTestTask4Fixture", in: arguments) == "YES" else {
            return DuplicatesViewModel(selectedDuplicates: liveService())
        }
        let delayMilliseconds = Int64(
            launchArgumentValue("uiTestDuplicatesFixtureDelayMs", in: arguments) ?? "100"
        ) ?? 100
        let viewModel = DuplicatesViewModel(
            selectedDuplicates: DuplicatesUITestFixtureService(
                scanDelayMilliseconds: max(delayMilliseconds, 1),
                extraGroups: max(Int(launchArgumentValue("uiTestDuplicatesFixtureGroups", in: arguments) ?? "") ?? 1, 1) - 1,
                appManaged: launchArgumentValue("uiTestDuplicatesAppManaged", in: arguments) == "YES"
            )
        )
        viewModel.isUITestFixtureReady = true
        return viewModel
    }

    private static func launchArgumentValue(_ key: String, in arguments: [String]) -> String? {
        guard let index = arguments.firstIndex(of: "-\(key)"), arguments.indices.contains(index + 1) else {
            return nil
        }
        return arguments[index + 1]
    }
#else
    static func makeDefault() -> DuplicatesViewModel {
        DuplicatesViewModel(selectedDuplicates: LiveSelectedDuplicateAccessService())
    }
#endif

    var availableDeletionModes: [FfiDeletionMode] { deletionPresentation.availableModes }
    var showsDeletionModeSelector: Bool { deletionPresentation.showsModeSelector }
    var deletionModeTitle: String { deletionPresentation.title(for: deletionMode) }
    var deletionModeWarning: String { deletionPresentation.warning(for: deletionMode) }

    func presentAccessFailure(_ state: AccessState) {
        guard flowState != .cleaning else { return }
        restartFlow()
        flowState = .error(state.failureMessage)
    }

    func preflightConfiguration(
        accessState: AccessState,
        selectedFolderName: String?
    ) -> WorkspacePreflightConfiguration {
        let hasUsableGrant = accessState == .granted && selectedFolderName != nil
        let selectedFolderDetail = selectedFolderName ?? String(
            localized: "duplicates.workspace.scope.selectedFolder.none",
            defaultValue: "No folder selected"
        )
        let accessTone: WorkspacePreflightItem.Tone =
            accessState == .notRequested || hasUsableGrant ? .neutral : .warning

        let status: (title: String, detail: String)
        switch accessState {
        case .granted where hasUsableGrant:
            status = (
                String(localized: "duplicates.workspace.status.ready", defaultValue: "Ready to scan"),
                selectedFolderDetail
            )
        case .staleBookmark:
            status = (
                String(
                    localized: "duplicates.workspace.status.stale",
                    defaultValue: "Choose the folder again"
                ),
                String(
                    localized: "duplicates.workspace.status.stale.detail",
                    defaultValue: "The saved folder access is no longer valid."
                )
            )
        case .denied:
            status = (
                String(
                    localized: "duplicates.workspace.status.denied",
                    defaultValue: "Folder access needed"
                ),
                String(
                    localized: "duplicates.workspace.status.denied.detail",
                    defaultValue: "Folder access was not granted."
                )
            )
        case .unavailable:
            status = (
                String(
                    localized: "duplicates.workspace.status.unavailable",
                    defaultValue: "Folder access unavailable"
                ),
                String(
                    localized: "duplicates.workspace.status.unavailable.detail",
                    defaultValue: "Emerald Core could not restore folder access."
                )
            )
        case .notRequested, .granted:
            status = (
                String(
                    localized: "duplicates.workspace.status.chooseFolder",
                    defaultValue: "Choose a folder"
                ),
                selectedFolderDetail
            )
        }

        return WorkspacePreflightConfiguration(
            accessibilityPrefix: "duplicates",
            icon: "doc.on.doc.fill",
            title: String(localized: "duplicates.title", defaultValue: "Duplicates"),
            subtitle: String(
                localized: "duplicates.workspace.subtitle",
                defaultValue: "Find identical files inside the folder you choose, keep one copy, and review every removal."
            ),
            scopeTitle: String(
                localized: "duplicates.workspace.scope.title",
                defaultValue: "What this scan checks"
            ),
            scopeItems: [
                WorkspacePreflightItem(
                    id: "selectedFolder",
                    icon: hasUsableGrant ? "folder.fill" : "folder.badge.questionmark",
                    title: String(
                        localized: "duplicates.workspace.scope.selectedFolder.title",
                        defaultValue: "Selected folder"
                    ),
                    detail: selectedFolderDetail,
                    tone: accessTone
                ),
                WorkspacePreflightItem(
                    id: "stagedScan",
                    icon: "list.bullet.clipboard",
                    title: String(
                        localized: "duplicates.workspace.scope.staged.title",
                        defaultValue: "Staged content comparison"
                    ),
                    detail: String(
                        localized: "duplicates.workspace.scope.staged.detail",
                        defaultValue: "Compares size and a quick fingerprint first, then calculates SHA-256 only for possible matches."
                    )
                ),
                WorkspacePreflightItem(
                    id: "minimumSize",
                    icon: "slider.horizontal.3",
                    title: String(
                        localized: "duplicates.workspace.scope.minimum.title",
                        defaultValue: "Minimum file size"
                    ),
                    detail: minSizeMB == 0
                        ? String(localized: "duplicates.workspace.scope.minimum.all")
                        : String(
                            format: String(
                                localized: "duplicates.workspace.scope.minimum.detail",
                                defaultValue: "Files smaller than %@ are skipped."
                            ),
                            minimumSizeDisplayValue
                        )
                ),
            ],
            safetyTitle: String(
                localized: "duplicates.workspace.safety.title",
                defaultValue: "Before you continue"
            ),
            safetyItems: [
                WorkspacePreflightItem(
                    id: "visibleKeeper",
                    icon: "star.fill",
                    title: String(
                        localized: "duplicates.workspace.safety.keeper.title",
                        defaultValue: "One visible keeper"
                    ),
                    detail: String(
                        localized: "duplicates.workspace.safety.keeper.detail",
                        defaultValue: "Every duplicate group keeps one protected copy visible and unselectable."
                    )
                ),
                WorkspacePreflightItem(
                    id: "explicitSelection",
                    icon: "checklist",
                    title: String(
                        localized: "duplicates.workspace.safety.selection.title",
                        defaultValue: "You choose every copy"
                    ),
                    detail: String(
                        localized: "duplicates.workspace.safety.selection.detail",
                        defaultValue: "Results start with nothing selected. Only copies you select enter review."
                    )
                ),
                WorkspacePreflightItem(
                    id: "trashRecovery",
                    icon: "trash",
                    title: String(
                        localized: "duplicates.workspace.safety.trash.title",
                        defaultValue: "You can put them back"
                    ),
                    detail: String(
                        localized: "duplicates.workspace.safety.trash.detail",
                        defaultValue: "Confirmed copies move to Trash so they can be recovered."
                    )
                ),
            ],
            workflowTitle: String(
                localized: "duplicates.workspace.workflow.title",
                defaultValue: "From folder to cleanup"
            ),
            workflowSteps: [
                WorkspaceWorkflowStep(
                    id: "choose",
                    icon: "folder.badge.plus",
                    title: String(
                        localized: "duplicates.workspace.workflow.choose.title",
                        defaultValue: "Choose a folder"
                    ),
                    detail: String(
                        localized: "duplicates.workspace.workflow.choose.detail",
                        defaultValue: "Grant revocable access with the standard macOS folder picker."
                    )
                ),
                WorkspaceWorkflowStep(
                    id: "compare",
                    icon: "equal.circle",
                    title: String(
                        localized: "duplicates.workspace.workflow.compare.title",
                        defaultValue: "Compare exact matches"
                    ),
                    detail: String(
                        localized: "duplicates.workspace.workflow.compare.detail",
                        defaultValue: "Review grouped matches with one protected keeper in each group."
                    )
                ),
                WorkspaceWorkflowStep(
                    id: "review",
                    icon: "checkmark.shield",
                    title: String(
                        localized: "duplicates.workspace.workflow.review.title",
                        defaultValue: "Review and Trash"
                    ),
                    detail: String(
                        localized: "duplicates.workspace.workflow.review.detail",
                        defaultValue: "Choose copies, review the exact list, then confirm moving them to Trash."
                    )
                ),
            ],
            statusTitle: status.title,
            statusDetail: status.detail
        )
    }

    // MARK: - Selection helpers

    /// Select every non-best path across every group when the user invokes the
    /// "Select All" toolbar action.
    func selectAllDuplicates() {
        guard let result = scanResult else { return }
        selectedCandidateIds.removeAll()
        for group in result.groups {
            for candidate in group.candidates where Self.isMovable(candidate) {
                selectedCandidateIds.insert(candidate.candidateId)
            }
        }
    }

    func toggleSelection(candidateId: String) {
        guard selectableCandidateIds.contains(candidateId) else { return }
        if selectedCandidateIds.contains(candidateId) {
            selectedCandidateIds.remove(candidateId)
        } else {
            selectedCandidateIds.insert(candidateId)
        }
    }

    /// Keep a different copy in its group. Rust checks the copy is unchanged since the scan
    /// and from then on refuses to move it; the copy it replaces becomes selectable.
    func chooseKeeper(candidateID: String) async {
        guard flowState == .loaded, let grantID = activeGrantID,
              let index = scanResult?.groups.firstIndex(where: { $0.candidates.contains { $0.candidateId == candidateID } }),
              scanResult?.groups[index].keeperCandidateId != candidateID else { return }
        do {
            let group = try await selectedDuplicates.chooseKeeper(grantID: grantID, candidateID: candidateID)
            // A new scan or cleanup may have started while Rust checked the copy.
            guard flowState == .loaded, activeGrantID == grantID, var result = scanResult,
                  result.groups.indices.contains(index),
                  result.groups[index].candidates.contains(where: { $0.candidateId == candidateID }),
                  group.keeperCandidateId == candidateID else { return }
            result.groups[index] = group
            selectedCandidateIds.remove(candidateID)
            scanResult = result
        } catch {
            logger.error("Duplicate keeper change failed; detail redacted")
            restartFlow()
            flowState = .error(DeletionPolicyPresentation.rescanRequiredMessage)
        }
    }

    func toggleGroupExpansion(_ index: Int) {
        if expandedGroups.contains(index) {
            expandedGroups.remove(index)
        } else {
            expandedGroups.insert(index)
        }
    }

    // MARK: - Reset paths

    /// "Scan Again" tap from the completed/error screens.
    func restartFlow() {
        guard flowState != .cleaning else { return }
        invalidateConfirmation()
        activeScanToken?.cancel()
        activeScanToken = nil
        flowState = .idle
        scanResult = nil
        cleanupResult = nil
        selectedCandidateIds.removeAll()
        expandedGroups.removeAll()
        activeGrantID = nil
    }

    // MARK: - Scan

    /// Kick off the duplicate scan and auto-expand the first 3 groups without
    /// selecting any files.
    func startScan(grantID: String) async {
        guard flowState != .cleaning else { return }
        invalidateConfirmation()
        activeScanToken?.cancel()
        let cancelToken = CancellationToken()
        activeScanToken = cancelToken
        activeGrantID = grantID
        defer { if activeScanToken === cancelToken { activeScanToken = nil } }
        flowState = .scanning
        scanResult = nil
        selectedCandidateIds.removeAll()
        cleanupResult = nil
        do {
            let result = try await selectedDuplicates.scan(
                grantID: grantID,
                minSizeBytes: minimumSizeBytes,
                cancelToken: cancelToken
            )
            guard activeScanToken === cancelToken, !cancelToken.isCancelled() else { return }
            scanResult = result
            expandedGroups = Set(0..<min(3, Int(result.totalGroups)))
            flowState = .loaded
        } catch {
            guard activeScanToken === cancelToken, !cancelToken.isCancelled() else { return }
            logger.error("Duplicate scan failed; detail redacted")
            flowState = .error(String(localized: cancelToken.isCancelled() ? "duplicates.scan.stopped" : "error.plain.scanFailed"))
        }
    }

    func cancelScan() {
        guard case .scanning = flowState else { return }
        activeScanToken?.cancel()
        activeScanToken = nil
        activeGrantID = nil
        scanResult = nil
        selectedCandidateIds.removeAll()
        flowState = .error(String(localized: "duplicates.scan.stopped"))
    }

    // MARK: - Cleanup

    var canClean: Bool {
        guard flowState == .loaded, activeGrantID != nil, let result = scanResult,
              !selectedCandidateIds.isEmpty else { return false }
        let ids = result.groups.flatMap { $0.candidates.map(\.candidateId) }
        return ids.allSatisfy { !$0.isEmpty } && Set(ids).count == ids.count
            && selectedCandidateIds.isSubset(of: selectableCandidateIds)
    }

    private var confirmationContext: ScanCleanConfirmationContext? {
        guard let grant = activeGrantID else { return nil }
        return ScanCleanConfirmationContext(reviewIdentity: reviewIdentity.uuidString,
            accessIdentity: grant, selectedIDs: selectedCandidateIds)
    }

    func requestClean() {
        guard canClean, let context = confirmationContext, let result = scanResult else { return }
        let items = result.groups.flatMap { group in
            group.candidates.filter { selectedCandidateIds.contains($0.candidateId) }.map {
                ScanCleanConfirmation.Item(id: $0.candidateId, name: $0.displayName,
                    location: $0.locationLabel, bytes: group.fileSize, trash: true)
            }
        }.sorted { $0.bytes > $1.bytes }
        guard let frozen = confirmationState.prepare(items: items, context: context),
              frozen.logicalBytes != nil else {
            invalidateConfirmation()
            flowState = .error(DeletionPolicyPresentation.rescanRequiredMessage)
            return
        }
        confirmation = frozen
    }

    func cancelConfirmation(id: UUID) {
        guard confirmation?.id == id else { return }
        invalidateConfirmation()
    }

    private func invalidateConfirmation() {
        confirmationState.invalidate()
        confirmation = nil
    }

    func invalidateAccess() { presentAccessFailure(.notRequested) }

    /// Only the exact frozen request can dispatch once. A new scan is required
    /// after every attempt; service/backend authority remains authoritative.
    func executeCleanup(confirmationID: UUID) async {
        guard canClean, let context = confirmationContext,
              let grantID = activeGrantID,
              let options = deletionPresentation.options(for: deletionMode),
              let candidateIds = confirmationState.consume(id: confirmationID, context: context) else { return }
        flowState = .cleaning
        scanResult = nil
        selectedCandidateIds.removeAll()
        activeGrantID = nil
        do {
            let result = try await selectedDuplicates.cleanup(
                grantID: grantID,
                candidateIDs: candidateIds,
                options: options
            )
            cleanupResult = result
            flowState = .completed(
                filesDeleted: result.filesDeleted,
                bytesFreed: result.bytesFreed,
                errors: result.errors
            )
        } catch {
            logger.error("Duplicate cleanup failed; detail redacted")
            flowState = .error(DeletionPolicyPresentation.rescanRequiredMessage)
        }
    }

    // MARK: - Computed

    /// Logical bytes represented by selected duplicate names. This value is
    /// not presented as physical capacity because APFS clones may share it.
    var selectedLogicalBytesTotal: UInt64 {
        guard let result = scanResult else { return 0 }
        var total: UInt64 = 0
        for group in result.groups {
            let count = group.candidates.filter { selectedCandidateIds.contains($0.candidateId) }.count
            total = total.saturatingAdding(UInt64(count).saturatingMultiplying(group.fileSize))
        }
        return total
    }

    /// Physical capacity is known only when every non-keeper in each selected
    /// group is selected and Rust measured that group's independent storage.
    /// Otherwise the UI must say it will be measured after cleanup.
    var selectedReclaimableCapacity: UInt64? {
        guard let result = scanResult else { return nil }
        var total: UInt64 = 0
        for group in result.groups {
            let removable = Set(group.candidates.lazy.filter { !$0.isKeeper && !$0.protected }.map(\.candidateId))
            let selected = selectedCandidateIds.intersection(removable)
            guard !selected.isEmpty else { continue }
            guard selected == removable, let measured = group.reclaimableCapacity else {
                return nil
            }
            total = total.saturatingAdding(measured)
        }
        return total
    }

    var selectedCapacityDisclosure: String {
        if let capacity = selectedReclaimableCapacity {
            return String(
                format: String(localized: "duplicates.capacity.measured"),
                capacity.formattedBytes
            )
        }
        return String(localized: "duplicates.capacity.afterCleanup")
    }

    /// Compatibility alias used by older formatting tests. It remains
    /// explicitly logical, never a capacity claim.
    var selectedBytesTotal: UInt64 { selectedLogicalBytesTotal }

    /// Copies in a Git project, and files an app uses (under a Library folder), are shown but
    /// never offered for removal.
    var selectableCandidateIds: Set<String> {
        Set((scanResult?.groups ?? []).flatMap { group in
            group.candidates.lazy.filter(Self.isMovable).map(\.candidateId)
        })
    }

    static func isMovable(_ candidate: FfiDuplicateCandidate) -> Bool {
        !candidate.isKeeper && !candidate.protected && !candidate.appManaged
    }

    /// A group made only of files an app uses: folded away, nothing in it can be chosen.
    static func isAppManagedOnly(_ group: FfiDuplicateGroup) -> Bool {
        group.candidates.allSatisfy(\.appManaged)
    }

    /// The most the movable copies could free: each group's file size per copy that may be moved.
    var movableBytes: UInt64 {
        (scanResult?.groups ?? []).reduce(0) { total, group in
            let copies = UInt64(group.candidates.filter(Self.isMovable).count)
            return total.addingReportingOverflow(group.fileSize.multipliedReportingOverflow(by: copies).partialValue).partialValue
        }
    }
}

#if DEBUG
/// In-memory adapter for the complete duplicate UI flow. Candidate IDs are
/// opaque, the keeper is visible, and cleanup accepts only explicit Trash.
private struct DuplicatesUITestFixtureService: SelectedDuplicateAccessService {
    private let removableID = "fixture-opaque-removable"
    private let keeperID = "fixture-opaque-keeper"
    let scanDelayMilliseconds: Int64
    /// More groups to scroll through; cleanup still accepts only `removableID`.
    var extraGroups = 0
    /// Adds Library copies as the Rust scan marks them: a Kontakt-style group made only of files
    /// an app uses, and a CoreSimulator-style font whose user copy is the keeper.
    var appManaged = false

    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        precondition(feature == .duplicatesClean)
        return FfiDeletionPolicy(
            defaultMode: .trash,
            allowedModes: [.trash],
            requiresExplicitSelection: true,
            requiresDestructiveConfirmation: false
        )
    }

    func scan(
        grantID: String,
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> FfiDuplicateScanResult {
        guard !grantID.isEmpty, minSizeBytes > 0, !cancelToken.isCancelled() else {
            throw FixtureError.invalidScanRequest
        }
        // Poll the same cancellation token the live Rust path receives. A
        // configurable delay keeps the button present while XCUITest waits
        // for macOS accessibility/system UI, without making cancellation
        // itself slow: the fixture observes it within one 50 ms interval.
        var remainingDelay = scanDelayMilliseconds
        while remainingDelay > 0 {
            let interval = min(remainingDelay, 50)
            try? await Task.sleep(for: .milliseconds(interval))
            guard !cancelToken.isCancelled() else {
                throw FixtureError.invalidScanRequest
            }
            remainingDelay -= interval
        }
        let candidates = [
            FfiDuplicateCandidate(
                candidateId: keeperID,
                displayName: "Quarterly Report.pdf",
                locationLabel: "Documents",
                isKeeper: true
            ),
            FfiDuplicateCandidate(
                candidateId: removableID,
                displayName: "Quarterly Report copy.pdf",
                locationLabel: "Downloads",
                isKeeper: false
            ),
        ]
        let metrics = FfiDuplicateScanMetrics(
            elapsedMs: 1,
            filesSeen: 2,
            cheapFingerprints: 2,
            fullHashes: 2,
            cancellationChecks: 4,
            rssStartBytes: nil,
            rssEndBytes: nil,
            maxObservedOpenFds: 2
        )
        let extra = (0..<extraGroups).map { index in
            let candidates = (0..<3).map { copy in
                FfiDuplicateCandidate(
                    candidateId: "fixture-group-\(index)-\(copy)",
                    displayName: "Holiday clip \(index).mov",
                    locationLabel: ["Movies", "Downloads", "Desktop"][copy],
                    isKeeper: copy == 0
                )
            }
            let size = UInt64(1 + index % 50) * 1_048_576
            return FfiDuplicateGroup(candidates: candidates, fileCount: 3, fileSize: size,
                                     logicalWastedBytes: size * 2, reclaimableCapacity: nil,
                                     keeperCandidateId: candidates[0].candidateId)
        }
        let managed = !appManaged ? [] : [
            FfiDuplicateGroup(
                candidates: ["Kontakt", "Kontakt 7", "Kontakt 8"].map { version in
                    FfiDuplicateCandidate(candidateId: "fixture-managed-\(version)", displayName: "K4IR.nkx",
                                          locationLabel: "Library", isKeeper: version == "Kontakt", protected: true,
                                          relativeLocation: "Application Support/Native Instruments/\(version)",
                                          appManaged: true)
                },
                fileCount: 3, fileSize: 310_000_000, logicalWastedBytes: 620_000_000, reclaimableCapacity: nil,
                keeperCandidateId: "fixture-managed-Kontakt"),
            FfiDuplicateGroup(
                candidates: [
                    FfiDuplicateCandidate(candidateId: "fixture-font-user", displayName: "AppleColorEmoji-160px.ttc",
                                          locationLabel: "Documents", isKeeper: true),
                    FfiDuplicateCandidate(candidateId: "fixture-font-simulator", displayName: "AppleColorEmoji-160px.ttc",
                                          locationLabel: "Library", isKeeper: false, protected: true,
                                          relativeLocation: "Developer/CoreSimulator/Volumes/iOS_22A/Library/Fonts",
                                          appManaged: true),
                ],
                fileCount: 2, fileSize: 180_000_000, logicalWastedBytes: 180_000_000, reclaimableCapacity: nil,
                keeperCandidateId: "fixture-font-user"),
        ]
        // Measured on disk, as an APFS scan reports it, so the layout gate shows the measured size.
        let groups = [FfiDuplicateGroup(
            candidates: candidates,
            fileCount: 2,
            fileSize: 4_096,
            logicalWastedBytes: 4_096,
            reclaimableCapacity: 4_096,
            keeperCandidateId: keeperID
        )] + extra + managed
        let wasted = groups.reduce(0) { $0 + $1.logicalWastedBytes }
        // As the engine: a total only when every group was measured.
        let measured = groups.compactMap(\.reclaimableCapacity)
        return FfiDuplicateScanResult(
            totalGroups: UInt64(groups.count),
            totalWastedSpace: wasted,
            totalLogicalWastedSpace: wasted,
            totalReclaimableCapacity: measured.count == groups.count ? measured.reduce(0, +) : nil,
            scanDurationMs: 1,
            metrics: metrics,
            groups: groups
        )
    }

    func cleanup(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        // Either copy of the first group: the view model keeps the current keeper out.
        guard !grantID.isEmpty,
              candidateIDs == [removableID] || candidateIDs == [keeperID],
              options.useTrash,
              !options.secureDelete,
              !options.force,
              !options.dryRun else {
            throw FixtureError.invalidCleanupRequest
        }
        return FfiCleanupResult(
            filesDeleted: 1,
            plannedFiles: 1,
            isDryRun: false,
            bytesFreed: 4_096,
            logicalBytesRemoved: 4_096,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 4_096,
            mode: .trash,
            errors: [],
            durationSecs: 0.001
        )
    }

    func chooseKeeper(grantID: String, candidateID: String) async throws -> FfiDuplicateGroup {
        guard !grantID.isEmpty, [keeperID, removableID].contains(candidateID) else {
            throw FixtureError.invalidCleanupRequest
        }
        let candidates = [
            FfiDuplicateCandidate(candidateId: keeperID, displayName: "Quarterly Report.pdf",
                                  locationLabel: "Documents", isKeeper: candidateID == keeperID),
            FfiDuplicateCandidate(candidateId: removableID, displayName: "Quarterly Report copy.pdf",
                                  locationLabel: "Downloads", isKeeper: candidateID == removableID),
        ]
        return FfiDuplicateGroup(candidates: candidates, fileCount: 2, fileSize: 4_096,
                                 logicalWastedBytes: 4_096, reclaimableCapacity: nil,
                                 keeperCandidateId: candidateID)
    }

    private enum FixtureError: Error {
        case invalidScanRequest
        case invalidCleanupRequest
    }
}
#endif

private extension UInt64 {
    func saturatingAdding(_ other: UInt64) -> UInt64 {
        let (sum, overflow) = addingReportingOverflow(other)
        return overflow ? .max : sum
    }

    func saturatingMultiplying(_ other: UInt64) -> UInt64 {
        let (product, overflow) = multipliedReportingOverflow(by: other)
        return overflow ? .max : product
    }
}
