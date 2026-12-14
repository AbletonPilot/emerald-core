import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "SimilarImages")

/// ViewModel powering ``SimilarImagesView``.
///
/// Owns the perceptual-hash scan / group-expand / select-non-best /
/// batch-clean pipeline. The View is reduced to layout + bindings;
/// every mutation routes through a named VM method so it can be
/// exercised from `XCTest` without standing up SwiftUI.
@MainActor
final class SimilarImagesViewModel: ObservableObject {

    enum FailedOperation: Equatable {
        case scan
        case keeperChange
        case cleanup
    }

    struct Failure: Equatable {
        let operation: FailedOperation
        let grantID: String

        var title: String {
            switch operation {
            case .scan:
                return String(localized: "similarImages.error.scan.title", defaultValue: "Scan could not be completed")
            case .keeperChange:
                return String(localized: "similarImages.error.keeper.title", defaultValue: "Could not change the kept photo")
            case .cleanup:
                return String(localized: "similarImages.error.cleanup.title", defaultValue: "Cleanup could not be completed")
            }
        }

        var message: String {
            switch operation {
            case .scan:
                return String(localized: "similarImages.error.scan.detail", defaultValue: "Check that the folder and photos are accessible, then scan again.")
            case .keeperChange:
                return String(localized: "similarImages.error.keeper.detail", defaultValue: "A photo or the folder may have changed. Scan again before choosing a photo to keep.")
            case .cleanup:
                return String(localized: "similarImages.error.cleanup.detail", defaultValue: "Scan again to review the latest results before choosing photos to remove.")
            }
        }
    }

    /// Access failures keep their type so recovery can request a folder
    /// without routing through the generic scan retry.
    enum FlowState: Equatable {
        case idle
        case scanning
        case cancelled
        case loaded
        case cleaning
        case completed(filesDeleted: UInt64, bytesFreed: UInt64, errors: [String])
        case error(Failure)
        case accessRequired(AccessState)
    }

    /// A nested value type, so the View's `Picker` can iterate `.allCases`
    /// off the main actor.
    enum SortOrder: String, CaseIterable, Identifiable {
        case recoverable = "Recoverable"
        case count = "Image Count"
        case totalSize = "Total Size"
        public var id: String { rawValue }

        /// Localized label for the segmented picker (the rawValue stays a stable
        /// id, so translating it here can't break `Identifiable`/tags).
        public var displayName: String {
            switch self {
            case .recoverable: return String(localized: "similarImages.sort.recoverable")
            case .count:       return String(localized: "similarImages.sort.count")
            case .totalSize:   return String(localized: "similarImages.sort.totalSize")
            }
        }

        public var icon: String {
            switch self {
            case .recoverable: return "arrow.up.arrow.down"
            case .count:       return "number"
            case .totalSize:   return "externaldrive"
            }
        }
    }

    // MARK: - Constants

    /// Threshold range exposed by the slider — 1=very strict, 16=very
    /// permissive. Pinned here so tests and the View pick from the
    /// same source.
    static let thresholdRange: ClosedRange<Double> = 1...16
    static let defaultThreshold: Double = 8

    /// Skip thumbnails / favicons — hashing files this small wastes
    /// engine time and produces noisy false-positive groups.
    static let minImageSizeBytes: UInt64 = 10 * 1024

    /// On scan completion, auto-expand the first N groups so the user
    /// sees the highest-recoverable-size groups without having to
    /// click. Matches the Duplicates flow.
    static let autoExpandCount: Int = 3

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published private(set) var review: SimilarImageReview?
    var scanResult: FfiSimilarImagesResult? { review?.result }
    @Published var selectedCandidateIDs: Set<String> = []
    @Published var expandedGroups: Set<String> = []
    @Published private(set) var sortOrder: SortOrder = .recoverable
    @Published private(set) var confirmation: CleanupConfirmation?
    @Published private(set) var isChangingKeeper = false
    @Published private(set) var isRequestingFolderAccess = false
    @Published private(set) var keeperNotice: String?
    var showConfirmation: Bool { confirmation != nil }
    @Published var threshold: Double = SimilarImagesViewModel.defaultThreshold
    @Published var deletionMode: FfiDeletionMode
    @Published var cleanupResult: FfiCleanupResult? = nil
    @Published private(set) var thumbnailDataByCandidateID: [String: Data] = [:]

    // MARK: - Engine

    private let selectedImages: any SelectedSimilarImageAccessService
    private let deletionPresentation: DeletionPolicyPresentation
    private var activeScanToken: CancellationToken?
    private var activeGrantID: String?
    private var loadingThumbnailIDs: Set<String> = []
    private var failedThumbnailIDs: Set<String> = []
    private var operationGeneration = UUID()

    struct CleanupConfirmation: Identifiable {
        let id = UUID()
        let generation: UUID
        let grantID: String
        let reviewID: String
        let options: FfiCleanupOptions
        let files: [SelectedDuplicateFile]
        var totalBytes: UInt64 { files.reduce(0) { $0 + $1.size } }
    }

    struct ReviewedGroup: Identifiable {
        let metadata: SimilarImageReviewGroup
        let group: FfiSimilarImageGroup
        var id: String { metadata.groupId }
    }

    var scanProblemCount: UInt64 {
        guard let result = scanResult else { return 0 }
        let (count, overflow) = result.totalImagesFailed
            .addingReportingOverflow(result.totalFilesUnverified)
        return overflow ? 0 : count
    }

    var unlistedScanProblemCount: UInt64 {
        guard let result = scanResult else { return 0 }
        let listedCount = UInt64(result.issues.count)
        return scanProblemCount > listedCount ? scanProblemCount - listedCount : 0
    }

    var hasScanFailures: Bool { scanProblemCount > 0 }
    var hasFileLimitReached: Bool { scanResult?.fileLimitReached ?? false }

    var allImagesFailed: Bool {
        guard let result = scanResult else { return false }
        return result.totalImagesScanned == 0 && scanProblemCount > 0
    }

    var canEditReview: Bool {
        flowState == .loaded
            && !allImagesFailed
            && !isChangingKeeper
            && !isRequestingFolderAccess
            && confirmation == nil
    }

    func canRescan(isFolderPickerPresented: Bool) -> Bool {
        flowState == .loaded
            && activeGrantID != nil
            && !isChangingKeeper
            && !isRequestingFolderAccess
            && confirmation == nil
            && !isFolderPickerPresented
    }

    var reviewedGroups: [ReviewedGroup] {
        guard let review else { return [] }
        let groups = review.result.groups.compactMap { group -> ReviewedGroup? in
            guard let metadata = review.groups.first(where: {
                $0.keeperCandidateId == group.keeperCandidateId
            }) else { return nil }
            return ReviewedGroup(metadata: metadata, group: group)
        }
        return groups.sorted {
            let lhs: UInt64
            let rhs: UInt64
            switch sortOrder {
            case .recoverable: (lhs, rhs) = ($0.group.recoverableSize, $1.group.recoverableSize)
            case .count: (lhs, rhs) = (UInt64($0.group.images.count), UInt64($1.group.images.count))
            case .totalSize: (lhs, rhs) = ($0.group.totalSize, $1.group.totalSize)
            }
            return lhs == rhs ? $0.id < $1.id : lhs > rhs
        }
    }

    func setSortOrder(_ order: SortOrder) {
        guard !isChangingKeeper else { return }
        sortOrder = order
    }

    init(selectedImages: any SelectedSimilarImageAccessService = LiveSelectedSimilarImageAccessService()) {
        self.selectedImages = selectedImages
        let presentation = DeletionPolicyPresentation(policy: selectedImages.deletionPolicy(feature: .similarImagesClean))
        self.deletionPresentation = presentation
        self.deletionMode = presentation.defaultMode
    }

#if DEBUG
    private(set) var isUITestFixtureReady = false

    static func makeDefault(
        arguments: [String] = ProcessInfo.processInfo.arguments,
        liveService: () -> any SelectedSimilarImageAccessService = { LiveSelectedSimilarImageAccessService() }
    ) -> SimilarImagesViewModel {
        if arguments.contains(SimilarImagesRealIntegrationEnvironment.launchArgument) {
            return SimilarImagesViewModel(
                selectedImages: LiveSelectedSimilarImageAccessService(
                    store: SimilarImagesRealIntegrationEnvironment.makeBookmarkStore()
                )
            )
        }
        guard launchArgumentValue("uiTestSimilarImagesFixture", in: arguments) == "YES" else {
            return SimilarImagesViewModel(selectedImages: liveService())
        }
        let delayMilliseconds = Int64(
            launchArgumentValue("uiTestSimilarImagesFixtureDelayMs", in: arguments) ?? "10000"
        ) ?? 10_000
        let viewModel = SimilarImagesViewModel(
            selectedImages: SimilarImagesUITestFixtureService(
                scanDelayMilliseconds: max(delayMilliseconds, 1),
                limitFixture: launchArgumentValue(
                    "uiTestSimilarImagesLimitFixture",
                    in: arguments
                ).flatMap(SimilarImagesUITestLimitFixture.init(rawValue:)),
                unverifiedFixture: launchArgumentValue(
                    "uiTestSimilarImagesUnverifiedFixture",
                    in: arguments
                ).flatMap(SimilarImagesUITestUnverifiedFixture.init(rawValue:))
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
    static func makeDefault() -> SimilarImagesViewModel {
        SimilarImagesViewModel(selectedImages: LiveSelectedSimilarImageAccessService())
    }
#endif

    var availableDeletionModes: [FfiDeletionMode] { deletionPresentation.availableModes }
    var showsDeletionModeSelector: Bool { deletionPresentation.showsModeSelector }
    var deletionModeTitle: String { deletionPresentation.title(for: deletionMode) }
    var deletionModeWarning: String { deletionPresentation.warning(for: deletionMode) }

    func preflightConfiguration(
        accessState: AccessState,
        selectedFolderName: String?
    ) -> WorkspacePreflightConfiguration {
        let hasUsableGrant = accessState == .granted && selectedFolderName != nil
        let selectedFolderDetail = selectedFolderName ?? String(
            localized: "similarImages.workspace.scope.selectedFolder.none",
            defaultValue: "No folder selected"
        )
        let accessTone: WorkspacePreflightItem.Tone =
            accessState == .notRequested || hasUsableGrant ? .neutral : .warning

        let status: (title: String, detail: String)
        switch accessState {
        case .granted where hasUsableGrant:
            status = (
                String(localized: "similarImages.workspace.status.ready", defaultValue: "Ready to scan"),
                selectedFolderDetail
            )
        case .staleBookmark:
            status = (
                String(
                    localized: "similarImages.workspace.status.stale",
                    defaultValue: "Choose the folder again"
                ),
                String(
                    localized: "similarImages.workspace.status.stale.detail",
                    defaultValue: "The saved folder access is no longer valid."
                )
            )
        case .denied:
            status = (
                String(
                    localized: "similarImages.workspace.status.denied",
                    defaultValue: "Folder access needed"
                ),
                String(
                    localized: "similarImages.workspace.status.denied.detail",
                    defaultValue: "Folder access was not granted."
                )
            )
        case .unavailable:
            status = (
                String(
                    localized: "similarImages.workspace.status.unavailable",
                    defaultValue: "Folder access unavailable"
                ),
                String(
                    localized: "similarImages.workspace.status.unavailable.detail",
                    defaultValue: "Emerald Core could not restore folder access."
                )
            )
        case .notRequested, .granted:
            status = (
                String(
                    localized: "similarImages.workspace.status.chooseFolder",
                    defaultValue: "Choose a folder"
                ),
                selectedFolderDetail
            )
        }

        return WorkspacePreflightConfiguration(
            accessibilityPrefix: "similarImages",
            icon: "photo.on.rectangle.angled",
            title: String(localized: "similarImages.title", defaultValue: "Similar Images"),
            subtitle: String(
                localized: "similarImages.workspace.subtitle",
                defaultValue: "Compare photos inside the folder you choose, keep the best image, and review every removal."
            ),
            scopeTitle: String(
                localized: "similarImages.workspace.scope.title",
                defaultValue: "What this scan checks"
            ),
            scopeItems: [
                WorkspacePreflightItem(
                    id: "selectedFolder",
                    icon: hasUsableGrant ? "folder.fill" : "folder.badge.questionmark",
                    title: String(
                        localized: "similarImages.workspace.scope.selectedFolder.title",
                        defaultValue: "Selected folder"
                    ),
                    detail: selectedFolderDetail,
                    tone: accessTone
                ),
                WorkspacePreflightItem(
                    id: "perceptualComparison",
                    icon: "waveform.path",
                    title: String(
                        localized: "similarImages.workspace.scope.comparison.title",
                        defaultValue: "Perceptual comparison"
                    ),
                    detail: String(
                        localized: "similarImages.workspace.scope.comparison.detail",
                        defaultValue: "Compares visual structure to find resized or lightly edited versions, not only byte-for-byte copies."
                    )
                ),
                WorkspacePreflightItem(
                    id: "threshold",
                    icon: "slider.horizontal.3",
                    title: String(
                        localized: "similarImages.workspace.scope.threshold.title",
                        defaultValue: "Similarity distance"
                    ),
                    detail: String(
                        format: String(
                            localized: "similarImages.workspace.scope.threshold.detail",
                            defaultValue: "Similarity distance %1$lld of %2$lld. Lower values match more strictly."
                        ),
                        Int64(threshold),
                        Int64(Self.thresholdRange.upperBound)
                    )
                ),
            ],
            safetyTitle: String(
                localized: "similarImages.workspace.safety.title",
                defaultValue: "Before you continue"
            ),
            safetyItems: [
                WorkspacePreflightItem(
                    id: "visibleKeeper",
                    icon: "star.fill",
                    title: String(
                        localized: "similarImages.workspace.safety.keeper.title",
                        defaultValue: "One visible keeper"
                    ),
                    detail: String(
                        localized: "similarImages.workspace.safety.keeper.detail",
                        defaultValue: "Every group protects one recommended image and keeps it unselectable."
                    )
                ),
                WorkspacePreflightItem(
                    id: "explicitSelection",
                    icon: "checklist",
                    title: String(
                        localized: "similarImages.workspace.safety.selection.title",
                        defaultValue: "You choose every image"
                    ),
                    detail: String(
                        localized: "similarImages.workspace.safety.selection.detail",
                        defaultValue: "Results start with nothing selected. Only images you select enter review."
                    )
                ),
                WorkspacePreflightItem(
                    id: "trashRecovery",
                    icon: "trash",
                    title: String(
                        localized: "similarImages.workspace.safety.trash.title",
                        defaultValue: "You can put them back"
                    ),
                    detail: String(
                        localized: "similarImages.workspace.safety.trash.detail",
                        defaultValue: "Confirmed images move to Trash so they can be recovered."
                    )
                ),
            ],
            workflowTitle: String(
                localized: "similarImages.workspace.workflow.title",
                defaultValue: "From folder to cleanup"
            ),
            workflowSteps: [
                WorkspaceWorkflowStep(
                    id: "choose",
                    icon: "folder.badge.plus",
                    title: String(
                        localized: "similarImages.workspace.workflow.choose.title",
                        defaultValue: "Choose a folder"
                    ),
                    detail: String(
                        localized: "similarImages.workspace.workflow.choose.detail",
                        defaultValue: "Grant revocable access with the standard macOS folder picker."
                    )
                ),
                WorkspaceWorkflowStep(
                    id: "compare",
                    icon: "photo.on.rectangle",
                    title: String(
                        localized: "similarImages.workspace.workflow.compare.title",
                        defaultValue: "Compare similar photos"
                    ),
                    detail: String(
                        localized: "similarImages.workspace.workflow.compare.detail",
                        defaultValue: "Review grouped visual matches with one protected keeper in each group."
                    )
                ),
                WorkspaceWorkflowStep(
                    id: "review",
                    icon: "checkmark.shield",
                    title: String(
                        localized: "similarImages.workspace.workflow.review.title",
                        defaultValue: "Review and Trash"
                    ),
                    detail: String(
                        localized: "similarImages.workspace.workflow.review.detail",
                        defaultValue: "Choose images, review the exact count, then confirm moving them to Trash."
                    )
                ),
            ],
            statusTitle: status.title,
            statusDetail: status.detail
        )
    }

    func presentAccessFailure(_ state: AccessState) {
        guard state != .granted else { return }
        invalidateReview()
        flowState = .accessRequired(state)
    }

    /// Only an explicit picker approval starts recovery; saved grants are
    /// deliberately not consulted. Return the still-active grant for the
    /// View's subsequent scan selection.
    func recoverFolderAccess(
        using request: @MainActor () async -> FolderAccessRequestResult
    ) async -> String? {
        guard case .accessRequired = flowState, !isRequestingFolderAccess else { return nil }
        return await requestFolderAndScan(using: request)
    }

    func chooseSmallerFolder(
        using request: @MainActor () async -> FolderAccessRequestResult,
        isFolderPickerPresented: Bool
    ) async -> String? {
        guard flowState == .loaded,
              hasFileLimitReached,
              confirmation == nil,
              !isChangingKeeper,
              !isRequestingFolderAccess,
              !isFolderPickerPresented else { return nil }
        return await requestFolderAndScan(using: request)
    }

    private func requestFolderAndScan(
        using request: @MainActor () async -> FolderAccessRequestResult
    ) async -> String? {
        isRequestingFolderAccess = true
        defer { isRequestingFolderAccess = false }
        let generation = operationGeneration
        let result = await request()
        guard generation == operationGeneration, !Task.isCancelled else { return nil }
        switch result {
        case .cancelled:
            return nil
        case .failed(let state):
            presentAccessFailure(state)
            return nil
        case .granted(let grant):
            guard grant.state == .granted else {
                presentAccessFailure(grant.state)
                return nil
            }
            await startScan(grantID: grant.id)
            return activeGrantID == grant.id ? grant.id : nil
        }
    }

    private func presentKnownAccessFailure(_ error: any Error) -> Bool {
        guard let accessError = error as? FileAccessError else { return false }
        let state: AccessState
        switch accessError {
        case .grantNotFound: state = .notRequested
        case .denied: state = .denied
        case .staleBookmark: state = .staleBookmark
        case .unavailable, .volumeUnavailable: state = .unavailable
        case .identityChanged, .readOnlyVolume, .persistenceFailure: return false
        }
        presentAccessFailure(state)
        return true
    }

    // MARK: - Review interactions

    func toggleSelection(candidateID: String) {
        guard canEditReview, selectableCandidateIDs.contains(candidateID) else { return }
        if selectedCandidateIDs.contains(candidateID) {
            selectedCandidateIDs.remove(candidateID)
        } else {
            selectedCandidateIDs.insert(candidateID)
        }
    }

    func selectAllDuplicates() {
        guard canEditReview else { return }
        selectedCandidateIDs = selectableCandidateIDs
    }

    func deselectAll() {
        guard canEditReview else { return }
        selectedCandidateIDs.removeAll()
    }

    func toggleGroupExpansion(_ id: String) {
        guard !isChangingKeeper else { return }
        if !expandedGroups.insert(id).inserted { expandedGroups.remove(id) }
    }

    func requestClean() {
        guard canEditReview, let review, let grantID = activeGrantID,
              let options = deletionPresentation.options(for: deletionMode) else { return }
        let ids = selectedCandidateIDs.intersection(selectableCandidateIDs)
        let files = review.result.groups.flatMap(\.images).filter { ids.contains($0.candidateId) }.map {
            SelectedDuplicateFile(candidateId: $0.candidateId, displayName: $0.displayName,
                                  locationLabel: $0.locationLabel, size: $0.size)
        }
        guard !files.isEmpty else { return }
        confirmation = CleanupConfirmation(generation: operationGeneration, grantID: grantID,
                                           reviewID: review.reviewId, options: options, files: files)
    }

    func cancelConfirmation() { confirmation = nil }
    func cancelConfirmation(id: UUID) {
        guard confirmation?.id == id else { return }
        cancelConfirmation()
    }

    func validateFolderAccess(_ grants: [FolderAccessGrant]) {
        let grantID: String?
        let missingState: AccessState
        if let activeGrantID {
            grantID = activeGrantID
            missingState = .denied
        } else if case .error(let failure) = flowState {
            grantID = failure.grantID
            missingState = .notRequested
        } else {
            grantID = nil
            missingState = .denied
        }
        guard let grantID,
              grants.grant(for: grantID)?.state != .granted else { return }
        invalidateFolderAccess(grants.grant(for: grantID)?.state ?? missingState)
    }

    func invalidateFolderAccess(_ state: AccessState = .notRequested) {
        guard activeGrantID != nil || review != nil || flowState == .cleaning else { return }
        // External authority changes must not erase an already-started receipt.
        if flowState == .cleaning {
            confirmation = nil
            selectedCandidateIDs.removeAll()
            return
        }
        presentAccessFailure(state)
    }

    func restartFlow() {
        guard !isChangingKeeper, flowState != .cleaning else { return }
        invalidateReview()
    }

    /// Scope changes invalidate even an in-flight request. Every response is
    /// generation-checked before publishing; no stale task can restore access.
    func invalidateReview() {
        operationGeneration = UUID()
        activeScanToken?.cancel()
        activeScanToken = nil
        activeGrantID = nil
        review = nil
        cleanupResult = nil
        confirmation = nil
        isChangingKeeper = false
        keeperNotice = nil
        selectedCandidateIDs.removeAll()
        expandedGroups.removeAll()
        clearThumbnails()
        flowState = .idle
    }

    private func clearThumbnails() {
        thumbnailDataByCandidateID.removeAll()
        loadingThumbnailIDs.removeAll()
        failedThumbnailIDs.removeAll()
    }

    private func presentFailure(operation: FailedOperation, grantID: String) {
        invalidateReview()
        flowState = .error(Failure(operation: operation, grantID: grantID))
    }

    // MARK: - Scan

    func startScan(grantID: String) async {
        guard !isChangingKeeper, flowState != .cleaning else { return }
        invalidateReview()
        let generation = operationGeneration
        let cancelToken = CancellationToken()
        activeScanToken = cancelToken
        activeGrantID = grantID
        defer { if operationGeneration == generation { activeScanToken = nil } }
        flowState = .scanning
        do {
            let result = try await selectedImages.scan(
                grantID: grantID, threshold: UInt32(threshold),
                minSizeBytes: Self.minImageSizeBytes, cancelToken: cancelToken
            )
            guard operationGeneration == generation else { return }
            guard !cancelToken.isCancelled() else {
                flowState = .cancelled
                return
            }
            try validate(result)
            review = result
            expandedGroups = Set(reviewedGroups.prefix(Self.autoExpandCount).map(\.id))
            flowState = .loaded
        } catch {
            guard operationGeneration == generation else { return }
            guard !cancelToken.isCancelled() else {
                flowState = .cancelled
                return
            }
            logger.error("Similar image scan failed; detail redacted")
            if presentKnownAccessFailure(error) { return }
            presentFailure(operation: .scan, grantID: grantID)
        }
    }

    func cancelScan() {
        guard flowState == .scanning else { return }
        invalidateReview()
        flowState = .cancelled
    }

    /// Repeat a completed scan against the same active grant. This path never
    /// requests folder access; access recovery remains an explicit picker flow.
    func rescan(isFolderPickerPresented: Bool = false) async {
        guard canRescan(isFolderPickerPresented: isFolderPickerPresented),
              let grantID = activeGrantID else { return }
        await startScan(grantID: grantID)
    }

    func retryFailedScan(grants: [FolderAccessGrant], isFolderPickerPresented: Bool) async {
        guard case .error(let failure) = flowState,
              !isChangingKeeper,
              !isRequestingFolderAccess,
              !isFolderPickerPresented else { return }
        guard let grant = grants.grant(for: failure.grantID),
              grant.state == .granted else {
            presentAccessFailure(grants.grant(for: failure.grantID)?.state ?? .notRequested)
            return
        }
        await startScan(grantID: failure.grantID)
    }

    func chooseKeeper(candidateID: String) async {
        guard flowState == .loaded, !isChangingKeeper, !isRequestingFolderAccess,
              let current = review,
              let grantID = activeGrantID,
              selectableCandidateIDs.contains(candidateID),
              let changedGroup = reviewedGroups.first(where: {
                  $0.group.images.contains(where: { $0.candidateId == candidateID })
              }) else { return }
        selectedCandidateIDs.removeAll()
        confirmation = nil
        keeperNotice = nil
        isChangingKeeper = true
        let generation = operationGeneration
        defer { if operationGeneration == generation { isChangingKeeper = false } }
        do {
            let updated = try await selectedImages.chooseKeeper(
                grantID: grantID, reviewID: current.reviewId, candidateID: candidateID
            )
            guard operationGeneration == generation, review?.reviewId == current.reviewId else { return }
            try validate(updated)
            // A keeper change cannot introduce/remove groups or photo identities.
            guard updated.reviewId != current.reviewId,
                  membership(updated) == membership(current),
                  updated.result.totalImagesScanned == current.result.totalImagesScanned,
                  updated.result.totalImagesFailed == current.result.totalImagesFailed,
                  updated.result.totalFilesUnverified == current.result.totalFilesUnverified,
                  updated.result.issues == current.result.issues,
                  updated.result.fileLimit == current.result.fileLimit,
                  updated.result.fileLimitReached == current.result.fileLimitReached,
                  updated.groups.first(where: { $0.groupId == changedGroup.id })?.keeperCandidateId == candidateID,
                  updated.groups.first(where: { $0.groupId == changedGroup.id })?.reason == .chosenByUser else {
                throw InvalidReview()
            }
            review = updated
            expandedGroups.insert(changedGroup.id)
            // Thumbnails are verified file bytes, but an old request must not
            // publish into a newer review (see loadThumbnail).
            clearThumbnails()
            keeperNotice = String(localized: "similarImages.keeper.changed")
        } catch {
            guard operationGeneration == generation else { return }
            if presentKnownAccessFailure(error) { return }
            presentFailure(operation: .keeperChange, grantID: grantID)
            logger.error("Keeper change rejected; detail redacted")
        }
    }

    private struct InvalidReview: Error {}

    private func membership(_ review: SimilarImageReview) -> [String: Set<String>] {
        Dictionary(uniqueKeysWithValues: review.groups.compactMap { metadata in
            guard let group = review.result.groups.first(where: {
                $0.keeperCandidateId == metadata.keeperCandidateId
            }) else { return nil }
            return (metadata.groupId, Set(group.images.map(\.candidateId)))
        })
    }

    private func validate(_ review: SimilarImageReview) throws {
        let groups = review.result.groups
        let failedCount = review.result.totalImagesFailed
        let unverifiedCount = review.result.totalFilesUnverified
        let issueCount = UInt64(review.result.issues.count)
        let (problemCount, problemCountOverflowed) = failedCount
            .addingReportingOverflow(unverifiedCount)
        let (processedCount, processedCountOverflowed) = review.result.totalImagesScanned
            .addingReportingOverflow(failedCount)
        guard !review.reviewId.isEmpty, review.groups.count == groups.count,
              review.result.fileLimit > 0,
              !processedCountOverflowed,
              processedCount <= review.result.fileLimit,
              !review.result.fileLimitReached || processedCount == review.result.fileLimit,
              !problemCountOverflowed,
              issueCount <= min(100, problemCount),
              (problemCount == 0) == review.result.issues.isEmpty,
              Set(review.groups.map(\.groupId)).count == groups.count,
              Set(review.groups.map(\.keeperCandidateId)).count == groups.count,
              review.groups.allSatisfy({ !$0.groupId.isEmpty }),
              Set(groups.flatMap { $0.images.map(\.candidateId) }).count == groups.flatMap(\.images).count else {
            throw InvalidReview()
        }
        for group in groups {
            guard group.images.count >= 2,
                  group.images.filter(\.isKeeper).map(\.candidateId) == [group.keeperCandidateId],
                  review.groups.contains(where: { $0.keeperCandidateId == group.keeperCandidateId }) else {
                throw InvalidReview()
            }
        }
    }

    func loadThumbnail(candidateID: String) async {
        guard let grantID = activeGrantID, let reviewID = review?.reviewId,
              selectableAndKeeperCandidateIDs.contains(candidateID),
              thumbnailDataByCandidateID[candidateID] == nil,
              !loadingThumbnailIDs.contains(candidateID),
              !failedThumbnailIDs.contains(candidateID) else { return }
        let generation = operationGeneration
        loadingThumbnailIDs.insert(candidateID)
        defer {
            if operationGeneration == generation, review?.reviewId == reviewID {
                loadingThumbnailIDs.remove(candidateID)
            }
        }
        do {
            let data = try await selectedImages.thumbnail(
                grantID: grantID, candidateID: candidateID, maxDimension: 256
            )
            guard operationGeneration == generation, review?.reviewId == reviewID else { return }
            guard !data.isEmpty else { failedThumbnailIDs.insert(candidateID); return }
            thumbnailDataByCandidateID[candidateID] = data
        } catch {
            guard operationGeneration == generation, review?.reviewId == reviewID else { return }
            if presentKnownAccessFailure(error) { return }
            failedThumbnailIDs.insert(candidateID)
            logger.error("similar image thumbnail could not be rendered")
        }
    }

    // MARK: - Cleanup

    func executeCleanup(confirmationID: UUID) async {
        guard !isChangingKeeper, flowState == .loaded,
              let frozen = confirmation, frozen.id == confirmationID,
              frozen.generation == operationGeneration,
              frozen.reviewID == review?.reviewId, frozen.grantID == activeGrantID else { return }
        confirmation = nil // consume once before awaiting the scoped engine
        flowState = .cleaning
        do {
            let result = try await selectedImages.cleanup(
                grantID: frozen.grantID, reviewID: frozen.reviewID,
                candidateIDs: frozen.files.map(\.candidateId), options: frozen.options
            )
            guard operationGeneration == frozen.generation else { return }
            cleanupResult = result
            flowState = .completed(filesDeleted: result.filesDeleted,
                                   bytesFreed: result.bytesFreed, errors: result.errors)
        } catch {
            guard operationGeneration == frozen.generation else { return }
            logger.error("Similar image cleanup rejected; detail redacted")
            if presentKnownAccessFailure(error) { return }
            presentFailure(operation: .cleanup, grantID: frozen.grantID)
        }
    }

    // MARK: - Computed

    /// Bytes-on-disk for the currently-selected images. Iterates every
    /// group because selection is path-keyed across the whole result.
    var selectedBytesTotal: UInt64 {
        guard let result = scanResult else { return 0 }
        var total: UInt64 = 0
        for group in result.groups {
            for img in group.images where selectedCandidateIDs.contains(img.candidateId) {
                total += img.size
            }
        }
        return total
    }

    var selectableCandidateIDs: Set<String> {
        Set((scanResult?.groups ?? []).flatMap { group in
            group.images.lazy.filter { !$0.isKeeper }.map(\.candidateId)
        })
    }

    private var selectableAndKeeperCandidateIDs: Set<String> {
        Set((scanResult?.groups ?? []).flatMap { $0.images.map(\.candidateId) })
    }

    /// Apply the current sort to a list of groups. Exposed so the View
    /// can call it during rendering.
    func sortedGroups(_ groups: [FfiSimilarImageGroup]) -> [FfiSimilarImageGroup] {
        switch sortOrder {
        case .recoverable:
            return groups.sorted { $0.recoverableSize > $1.recoverableSize }
        case .count:
            return groups.sorted { $0.images.count > $1.images.count }
        case .totalSize:
            return groups.sorted { $0.totalSize > $1.totalSize }
        }
    }

    // MARK: - Threshold label

    /// Human-readable strictness label for the threshold slider.
    /// Pure function so the View and tests agree on the bucket
    /// boundaries without re-inventing them.
    nonisolated static func thresholdLabel(for threshold: Double) -> String {
        switch Int(threshold) {
        case 1...3:   return String(localized: "similarImages.threshold.veryStrict")
        case 4...6:   return String(localized: "similarImages.threshold.strict")
        case 7...10:  return String(localized: "similarImages.threshold.balanced")
        case 11...13: return String(localized: "similarImages.threshold.permissive")
        default:      return String(localized: "similarImages.threshold.veryPermissive")
        }
    }

}

#if DEBUG
private enum SimilarImagesUITestLimitFixture: String, Sendable {
    case grouped
    case empty
    case mixed
}

private enum SimilarImagesUITestUnverifiedFixture: String, Sendable {
    case grouped
    case empty
    case mixed
}

/// In-memory adapter for the complete Similar Images UI journey. It never
/// touches the filesystem and accepts only the explicit non-keeper opaque ID
/// with the recovery-first Trash policy.
private actor SimilarImagesUITestFixtureService: SelectedSimilarImageAccessService {
    private let keeperID = "fixture-similar-opaque-keeper"
    private let removableID = "fixture-similar-opaque-removable"
    let scanDelayMilliseconds: Int64
    private let limitFixture: SimilarImagesUITestLimitFixture?
    private let unverifiedFixture: SimilarImagesUITestUnverifiedFixture?
    private var currentReview: SimilarImageReview?

    init(
        scanDelayMilliseconds: Int64,
        limitFixture: SimilarImagesUITestLimitFixture?,
        unverifiedFixture: SimilarImagesUITestUnverifiedFixture?
    ) {
        self.scanDelayMilliseconds = scanDelayMilliseconds
        self.limitFixture = limitFixture
        self.unverifiedFixture = unverifiedFixture
    }

    nonisolated func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        precondition(feature == .similarImagesClean)
        return FfiDeletionPolicy(
            defaultMode: .trash,
            allowedModes: [.trash],
            requiresExplicitSelection: true,
            requiresDestructiveConfirmation: true
        )
    }

    func scan(
        grantID: String,
        threshold: UInt32,
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> SimilarImageReview {
        guard !grantID.isEmpty,
              (1...16).contains(threshold),
              minSizeBytes == 10 * 1_024,
              !cancelToken.isCancelled() else {
            throw FixtureError.invalidScanRequest
        }

        var remainingDelay = scanDelayMilliseconds
        while remainingDelay > 0 {
            let interval = min(remainingDelay, 50)
            try? await Task.sleep(for: .milliseconds(interval))
            guard !cancelToken.isCancelled() else {
                throw FixtureError.invalidScanRequest
            }
            remainingDelay -= interval
        }

        let keeper = FfiSimilarImageInfo(
            candidateId: keeperID,
            displayName: "Sunset Original.heic",
            locationLabel: "Selected Test Folder",
            size: 4_194_304,
            width: 4_032,
            height: 3_024,
            isKeeper: true
        )
        let removable = FfiSimilarImageInfo(
            candidateId: removableID,
            displayName: "Sunset Edited.jpg",
            locationLabel: "Selected Test Folder",
            size: 2_097_152,
            width: 2_016,
            height: 1_512,
            isKeeper: false
        )
        let group = FfiSimilarImageGroup(
            images: [keeper, removable],
            totalSize: 6_291_456,
            recoverableSize: 2_097_152,
            keeperCandidateId: keeperID
        )
        let groups: [FfiSimilarImageGroup]
        let totalImagesScanned: UInt64
        let totalImagesFailed: UInt64
        let totalFilesUnverified: UInt64
        let issues: [FfiSimilarImageIssue]
        let fileLimit: UInt64
        let fileLimitReached: Bool
        if let unverifiedFixture {
            let unavailable = FfiSimilarImageIssue(
                displayName: "Sample unavailable.png",
                reason: .changedOrUnavailable
            )
            switch unverifiedFixture {
            case .grouped:
                (groups, totalImagesScanned, totalImagesFailed, totalFilesUnverified,
                 issues, fileLimit, fileLimitReached) =
                    ([group], 2, 0, 1, [unavailable], 50_000, false)
            case .empty:
                (groups, totalImagesScanned, totalImagesFailed, totalFilesUnverified,
                 issues, fileLimit, fileLimitReached) =
                    ([], 0, 0, 1, [unavailable], 50_000, false)
            case .mixed:
                (groups, totalImagesScanned, totalImagesFailed, totalFilesUnverified,
                 issues, fileLimit, fileLimitReached) = (
                    [group],
                    2,
                    1,
                    1,
                    [
                        unavailable,
                        FfiSimilarImageIssue(
                            displayName: "Sample unreadable.png",
                            reason: .readFailed
                        ),
                    ],
                    3,
                    true
                )
            }
        } else {
            totalFilesUnverified = 0
            switch limitFixture {
            case .grouped:
                (groups, totalImagesScanned, totalImagesFailed, issues, fileLimit, fileLimitReached) =
                    ([group], 2, 0, [], 2, true)
            case .empty:
                (groups, totalImagesScanned, totalImagesFailed, issues, fileLimit, fileLimitReached) =
                    ([], 1, 0, [], 1, true)
            case .mixed:
                (groups, totalImagesScanned, totalImagesFailed, issues, fileLimit, fileLimitReached) = (
                    [group],
                    2,
                    1,
                    [FfiSimilarImageIssue(displayName: "Sample unreadable.png", reason: .readFailed)],
                    3,
                    true
                )
            case nil:
                (groups, totalImagesScanned, totalImagesFailed, issues, fileLimit, fileLimitReached) =
                    ([group], 2, 0, [], 50_000, false)
            }
        }
        let result = FfiSimilarImagesResult(
            groups: groups,
            totalImagesScanned: totalImagesScanned,
            totalImagesFailed: totalImagesFailed,
            totalFilesUnverified: totalFilesUnverified,
            issues: issues,
            fileLimit: fileLimit,
            fileLimitReached: fileLimitReached,
            totalGroups: UInt64(groups.count),
            totalSimilarImages: UInt64(groups.flatMap(\.images).count),
            totalRecoverableSize: groups.reduce(UInt64(0)) { $0 + $1.recoverableSize },
            scanDurationMs: 1
        )
        let review = SimilarImageReview(
            reviewId: UUID().uuidString,
            groups: groups.map {
                SimilarImageReviewGroup(
                    groupId: "fixture-group",
                    keeperCandidateId: $0.keeperCandidateId,
                    reason: .highestResolution
                )
            },
            result: result
        )
        currentReview = review
        return review
    }

    func chooseKeeper(grantID: String, reviewID: String, candidateID: String) async throws -> SimilarImageReview {
        guard !grantID.isEmpty, var review = currentReview, review.reviewId == reviewID,
              [keeperID, removableID].contains(candidateID) else { throw FixtureError.invalidScanRequest }
        if review.groups[0].keeperCandidateId == candidateID { return review }
        review.reviewId = UUID().uuidString
        review.groups[0].keeperCandidateId = candidateID
        review.groups[0].reason = .chosenByUser
        for index in review.result.groups[0].images.indices {
            review.result.groups[0].images[index].isKeeper = review.result.groups[0].images[index].candidateId == candidateID
        }
        review.result.groups[0].keeperCandidateId = candidateID
        let bytes = review.result.groups[0].images.filter { !$0.isKeeper }.reduce(UInt64(0)) { $0 + $1.size }
        review.result.groups[0].recoverableSize = bytes
        review.result.totalRecoverableSize = bytes
        currentReview = review
        return review
    }

    func cleanup(
        grantID: String,
        reviewID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        guard !grantID.isEmpty,
              let review = currentReview, review.reviewId == reviewID,
              candidateIDs == review.result.groups[0].images.filter({ !$0.isKeeper }).map(\.candidateId),
              options.useTrash,
              !options.secureDelete,
              !options.force,
              !options.dryRun else {
            throw FixtureError.invalidCleanupRequest
        }
        currentReview = nil
        let bytes = review.result.totalRecoverableSize
        return FfiCleanupResult(
            filesDeleted: 1,
            plannedFiles: 1,
            isDryRun: false,
            bytesFreed: bytes,
            logicalBytesRemoved: bytes,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: bytes,
            mode: .trash,
            errors: [],
            durationSecs: 0.001
        )
    }

    func thumbnail(
        grantID: String,
        candidateID: String,
        maxDimension: UInt32
    ) async throws -> Data {
        Data()
    }

    private enum FixtureError: Error {
        case invalidScanRequest
        case invalidCleanupRequest
    }
}
#endif
