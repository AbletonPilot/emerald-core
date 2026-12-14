import AppKit
import Combine
import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "LargeOldFiles")

/// ViewModel powering ``LargeOldFilesView``.
///
/// Drives the three-mode scan (large / old / both), runtime size and
/// age thresholds, search, sorting, multi-selection, and core-owned preview
/// deletion confirmation. Every transition routes through a named VM method
/// so it can be exercised from `XCTest`.
@MainActor
final class LargeOldFilesViewModel: ObservableObject {

    /// Four-state scan machine. `loaded` is the only state with a
    /// non-empty `scanResult`; `error` carries the message we display
    /// on the retry screen.
    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case error(String)
    }

    /// A nested value type, so monolith call sites and tests can iterate
    /// `.allCases` off the main actor.
    enum FilterMode: String, CaseIterable, Identifiable {
        case large = "Large Files"
        case old = "Old Files"
        case both = "Large & Old"

        public var id: String { rawValue }

        /// Localized label for pickers / scan text; rawValue stays a stable id.
        public var displayName: String {
            switch self {
            case .large: return String(localized: "largeOldFiles.filterMode.large")
            case .old:   return String(localized: "largeOldFiles.filterMode.old")
            case .both:  return String(localized: "largeOldFiles.filterMode.both")
            }
        }

        public var icon: String {
            switch self {
            case .large: return "externaldrive.fill"
            case .old:   return "clock.fill"
            case .both:  return "doc.richtext.fill"
            }
        }

        public var description: String {
            switch self {
            case .large: return "Files exceeding the minimum size"
            case .old:   return "Files not accessed within the age threshold"
            case .both:  return "Files that are both large and old"
            }
        }
    }

    /// Purge's five orders (`SortOption`). `age` is oldest first.
    enum SortMode: String, CaseIterable, Identifiable {
        case size = "Size"
        case smallest = "Smallest"
        case newest = "Newest"
        case age = "Age"
        case name = "Name"

        public var id: String { rawValue }

        /// Localized picker label; rawValue stays a stable id.
        public var displayName: String {
            switch self {
            case .size: return String(localized: "largeOldFiles.sort.largest")
            case .smallest: return String(localized: "largeOldFiles.sort.smallest")
            case .newest: return String(localized: "largeOldFiles.sort.newest")
            case .age: return String(localized: "largeOldFiles.sort.oldest")
            case .name: return String(localized: "largeOldFiles.sort.name")
            }
        }

        public var icon: String {
            switch self {
            case .size: return "arrow.down.circle"
            case .smallest: return "arrow.up.circle"
            case .newest: return "clock.arrow.circlepath"
            case .age:  return "calendar.circle"
            case .name: return "textformat.abc"
            }
        }
    }

    /// Either a single file (right-click → Delete) or the
    /// multi-selection batch. Carried into the confirmation dialog
    /// so the same dialog renders both flows.
    enum DeletionTarget: Equatable {
        case single(FfiLargeFile?)
        case selected
    }

    struct ScanCriteria: Equatable {
        let mode: FilterMode
        let minSizeMb: UInt64
        let minAgeDays: UInt64

        /// What the engine receives: exactly the megabytes the label shows.
        var minSizeBytes: UInt64 { minSizeMb.multipliedReportingOverflow(by: LargeOldFilesViewModel.bytesPerMegabyte).partialValue }
    }

    // MARK: - Constants

    static let minSizeRange: ClosedRange<Double> = 5...2048
    static let minAgeRange: ClosedRange<Double> = 7...730
    static let maxResults: UInt32 = 1000
    static let defaultMinSizeMb: Double = 100
    static let defaultMinAgeDays: Double = 365

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var scanResult: FfiLargeFileScanResult? {
        didSet {
            reviewIdentity = UUID()
            resetDeletionTarget()
            // Every row is new: thumbnails of the old scan are never shown again.
            LargeFileThumbnailService.shared.removeAll()
            onOverviewReport?(overviewReport)
        }
    }
    var onOverviewReport: ((OverviewReport?) -> Void)?

    private var overviewReport: OverviewReport? {
        guard let scanResult, let activeGrantID else { return nil }
        return OverviewReport(
            items: scanResult.files.map {
                .init(grantID: activeGrantID, folder: $0.relativeLocation, name: $0.displayName, bytes: $0.size)
            },
            isPartial: scanResult.terminal != .completed || !scanResult.issueReasons.isEmpty
        )
    }
    @Published private var draftFilterMode: FilterMode = .both
    var filterMode: FilterMode {
        get { draftFilterMode }
        set {
            guard canEditCriteria, newValue != draftFilterMode else { return }
            draftFilterMode = newValue
            criteriaDidChange()
        }
    }
    @Published var sortMode: SortMode = .size
    @Published var searchText: String = ""
    /// The picked category chip; `activeCategoryFilter` is what the list uses.
    /// Not persisted, so nothing a UI test clicks reaches the user's settings.
    @Published var categoryFilter: String = LargeFileCategoryFilter.all
    /// Rows whose file moved or changed after the scan. Shown, never selectable.
    @Published private(set) var staleIDs: Set<String> = []
    /// Model apps running now, by the store name Rust gives (`modelSource`): their models are
    /// shown, never selectable, so a model is not moved while the app that loads it is open.
    @Published private(set) var modelAppsInUse: Set<String> = []
    // shortcut: matches the app's visible name to the store name; add bundle IDs if a store app is renamed.
    var runningAppNames: () -> Set<String> = {
        Set(NSWorkspace.shared.runningApplications.compactMap(\.localizedName))
    }
    @Published var itemActionMessage: String?
    @Published private var draftMinSizeMb: Double = LargeOldFilesViewModel.defaultMinSizeMb
    var minSizeMb: Double {
        get { draftMinSizeMb }
        set {
            guard canEditCriteria, newValue != draftMinSizeMb else { return }
            draftMinSizeMb = newValue
            criteriaDidChange()
        }
    }
    @Published private var draftMinAgeDays: Double = LargeOldFilesViewModel.defaultMinAgeDays
    var minAgeDays: Double {
        get { draftMinAgeDays }
        set {
            guard canEditCriteria, newValue != draftMinAgeDays else { return }
            draftMinAgeDays = newValue
            criteriaDidChange()
        }
    }
    @Published private(set) var resultCriteria: ScanCriteria?
    @Published var selectedFiles: Set<String> = [] {
        didSet { if oldValue != selectedFiles { resetDeletionTarget() } }
    }
    @Published private(set) var confirmation: ScanCleanConfirmation?
    var showDeleteConfirmation: Bool { confirmation != nil }
    @Published var deletionTarget: DeletionTarget = .single(nil) {
        didSet { confirmationState.invalidate(); confirmation = nil }
    }
    @Published var deletionMode: FfiDeletionMode {
        didSet { if oldValue != deletionMode { resetDeletionTarget() } }
    }
    @Published var cleanupResult: FfiCleanupResult?
    @Published var showCleanupResult: Bool = false
    @Published private(set) var isCleaning = false

    // MARK: - Export

    /// Export only safe labels and opaque location categories. Filesystem
    /// paths never enter the export model.
    func exportTable() -> ExportTable {
        let headers = ["Name", "Location", "Size (bytes)", "Age (days)"]
        let rows = (scanResult?.files ?? []).map { file in
            [file.displayName, file.locationLabel, String(file.size), String(file.ageDays)]
        }
        return ExportTable(headers: headers, rows: rows)
    }

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol
    private let selectedStorage: any SelectedStorageAccessService
    private let deletionPresentation: DeletionPolicyPresentation
    private var activeGrantID: String?
    private var scanCancellation: CancellationToken?
    private var cleanupAttempted = false
    private let confirmationState = ScanCleanConfirmationState()
    private var reviewIdentity = UUID()
    var reviewGrantID: String? { activeGrantID }
    private var exclusionObserver: AnyCancellable?
    /// Set while this screen announces its own exclusion, which it rescans for itself.
    private var announcingExclusion = false

    init(
        engine: any EmeraldServiceProtocol = EmeraldBridge.shared,
        selectedStorage: any SelectedStorageAccessService = LiveSelectedStorageAccessService()
    ) {
        self.engine = engine
        self.selectedStorage = selectedStorage
        let presentation = DeletionPolicyPresentation(policy: engine.deletionPolicy(feature: .largeOldFilesClean))
        self.deletionPresentation = presentation
        self.deletionMode = presentation.defaultMode
        // An exclusion changed elsewhere voids this review; a fresh scan shows what is left.
        exclusionObserver = NotificationCenter.default.publisher(for: .emeraldExclusionsDidChange)
            .sink { [weak self] _ in
                // Posted on the main thread, so the flag is read before this screen's own post returns.
                MainActor.assumeIsolated {
                    guard let self, !self.announcingExclusion, self.flowState == .loaded else { return }
                    Task { await self.applyCriteriaAndRescan() }
                }
            }
    }

    var availableDeletionModes: [FfiDeletionMode] { deletionPresentation.availableModes }
    var showsDeletionModeSelector: Bool { deletionPresentation.showsModeSelector }
    var deletionModeTitle: String { deletionPresentation.title(for: deletionMode) }
    var deletionModeWarning: String { deletionPresentation.warning(for: deletionMode) }
    var deletionModeIcon: String { deletionPresentation.icon(for: deletionMode) }

    private var validatedCriteria: ScanCriteria? {
        guard minSizeMb.isFinite, Self.minSizeRange.contains(minSizeMb),
              minSizeMb.rounded(.towardZero) == minSizeMb,
              minAgeDays.isFinite, Self.minAgeRange.contains(minAgeDays),
              minAgeDays.rounded(.towardZero) == minAgeDays else { return nil }
        return ScanCriteria(mode: filterMode, minSizeMb: UInt64(minSizeMb), minAgeDays: UInt64(minAgeDays))
    }

    var criteriaValidationMessage: String? {
        guard validatedCriteria == nil else { return nil }
        // Same units as the slider label: the engine bytes behind 10 and 2048.
        return String(
            format: String(localized: "largeOldFiles.criteria.invalid"),
            Self.formatSizeThreshold(Self.minSizeRange.lowerBound),
            Self.formatSizeThreshold(Self.minSizeRange.upperBound)
        )
    }

    var hasUnappliedCriteria: Bool {
        guard let resultCriteria else { return false }
        return validatedCriteria != resultCriteria
    }

    var canEditCriteria: Bool { flowState != .scanning && !isCleaning }
    var canApplyCriteria: Bool { canEditCriteria && validatedCriteria != nil && activeGrantID != nil }
    var canSelectFiles: Bool { canEditCriteria && !hasUnappliedCriteria && !cleanupAttempted }

    private func criteriaDidChange() {
        selectedFiles.removeAll()
        resetDeletionTarget()
    }

    func applyCriteriaAndRescan() async {
        guard canApplyCriteria, let activeGrantID else { return }
        await performScan(grantID: activeGrantID)
    }

    #if DEBUG
    static func realIntegrationDefault(arguments: [String]) -> LargeOldFilesViewModel {
        if StorageFixtureMode.parse(arguments: arguments) == .largeFiles {
            let viewModel = LargeOldFilesViewModel(selectedStorage: StorageFixtureService(mode: .largeFiles))
            viewModel.isFixture = true
            return viewModel
        }
        guard arguments.contains(StorageRealIntegrationEnvironment.launchArgument) else {
            return LargeOldFilesViewModel()
        }
        return LargeOldFilesViewModel(selectedStorage: LiveSelectedStorageAccessService(
            store: StorageRealIntegrationEnvironment.makeBookmarkStore()
        ))
    }

    private var isFixture = false

    /// The fixture has no saved folder to pick, so it scans its own once.
    func prepareFixtureIfNeeded() async {
        guard isFixture, flowState == .idle, scanResult == nil else { return }
        await performScan(grantID: StorageFixtureService.grantID)
    }
    #endif

    func presentAccessFailure(_ state: AccessState) {
        guard !isCleaning else { return }
        invalidateReview()
        flowState = .error(state.failureMessage)
    }

    // MARK: - Size and last-used menus

    /// Purge's two menus over the three scan modes: Any size is old files only,
    /// Any time is large files only, both set is large and old.
    var sizeOption: LargeFileSizeOption? {
        filterMode == .old ? .anySize : LargeFileSizeOption(rawValue: Int(minSizeMb))
    }

    var ageOption: LargeFileAgeOption? {
        filterMode == .large ? .anyTime : LargeFileAgeOption(rawValue: Int(minAgeDays))
    }

    func selectSize(_ option: LargeFileSizeOption) {
        guard canEditCriteria else { return }
        let anyTime = filterMode == .large
        if option == .anySize {
            // Any size and any time would list every file.
            if anyTime { minAgeDays = Double(LargeFileAgeOption.year1.rawValue) }
            filterMode = .old
        } else {
            minSizeMb = Double(option.rawValue)
            filterMode = anyTime ? .large : .both
        }
    }

    func selectAge(_ option: LargeFileAgeOption) {
        guard canEditCriteria else { return }
        let anySize = filterMode == .old
        if option == .anyTime {
            if anySize { minSizeMb = Self.defaultMinSizeMb }
            filterMode = .large
        } else {
            minAgeDays = Double(option.rawValue)
            filterMode = anySize ? .old : .both
        }
    }

    // MARK: - Item actions

    /// Quick Look, Show in Finder or Copy Path through the engine, which checks the
    /// file is still the one this scan reviewed before handing AppKit its path.
    func performItemAction(_ file: FfiLargeFile, action: FfiStorageItemAction) async {
        guard flowState == .loaded, let grantID = activeGrantID,
              scanResult?.files.contains(where: { $0.candidateId == file.candidateId }) == true else { return }
        let review = reviewIdentity
        let outcome = await selectedStorage.dispatchLargeFileItemAction(
            grantID: grantID, candidateID: file.candidateId, action: action)
        guard review == reviewIdentity, activeGrantID == grantID else { return }
        switch (outcome.terminal, outcome.reason) {
        case (.dispatched, _):
            itemActionMessage = action == .copyPath ? String(localized: "largeOldFiles.action.copied") : nil
        case (_, .identityChanged):
            staleIDs.insert(file.candidateId)
            selectedFiles.remove(file.candidateId)
            LargeFileThumbnailService.shared.removeThumbnail(forKey: thumbnailKey(for: file))
            itemActionMessage = String(localized: "largeOldFiles.action.changed")
        case (_, .missingAuthority):
            itemActionMessage = String(localized: "largeOldFiles.action.rescan")
        case (.unsupported, _):
            itemActionMessage = String(localized: "largeOldFiles.action.unsupported")
        default:
            itemActionMessage = String(localized: "largeOldFiles.action.failed")
        }
    }

    // MARK: - Thumbnails and summary folders

    /// One row of one scan: a rescan, or the file changing, never shows an old picture.
    func thumbnailKey(for file: FfiLargeFile) -> String {
        "\(reviewIdentity.uuidString)|\(file.candidateId)"
    }

    /// Purge's row thumbnail, drawn only for a current row of this scan. The engine checks
    /// the file is still the one reviewed before QuickLook reads it.
    func thumbnail(for file: FfiLargeFile, pointSize: CGFloat, scale: CGFloat) async -> NSImage? {
        let key = thumbnailKey(for: file)
        if let cached = LargeFileThumbnailService.shared.cachedThumbnail(forKey: key) { return cached }
        guard flowState == .loaded, let grantID = activeGrantID, !staleIDs.contains(file.candidateId),
              scanResult?.files.contains(where: { $0.candidateId == file.candidateId }) == true else { return nil }
        let image = await selectedStorage.largeFileThumbnail(
            grantID: grantID, candidateID: file.candidateId, cacheKey: key, pointSize: pointSize, scale: scale)
        // A rescan or a change while it rendered: drop it rather than show it on the new row.
        guard key == thumbnailKey(for: file), !staleIDs.contains(file.candidateId) else { return nil }
        return image
    }

    /// Show a VM, model store or library from the summary in Finder.
    func revealFolder(_ folder: FfiLargeFileSkippedFolder) async {
        guard flowState == .loaded, let grantID = activeGrantID, !folder.folderId.isEmpty,
              scanResult?.skippedFolders.contains(where: { $0.folderId == folder.folderId }) == true else { return }
        let review = reviewIdentity
        let outcome = await selectedStorage.revealLargeFileFolder(grantID: grantID, folderID: folder.folderId)
        guard review == reviewIdentity else { return }
        switch (outcome.terminal, outcome.reason) {
        case (.dispatched, _): itemActionMessage = nil
        case (_, .identityChanged): itemActionMessage = String(localized: "largeOldFiles.action.changed")
        case (_, .missingAuthority): itemActionMessage = String(localized: "largeOldFiles.action.rescan")
        default: itemActionMessage = String(localized: "largeOldFiles.action.failed")
        }
    }

    // MARK: - Exclusions

    /// Excludes a row, or the folder holding it, from every scan and cleanup, then
    /// rescans: the old review can no longer clean anything (the engine refuses it).
    func exclude(_ file: FfiLargeFile, folder: Bool) async {
        guard flowState == .loaded, let grantID = activeGrantID,
              scanResult?.files.contains(where: { $0.candidateId == file.candidateId }) == true else { return }
        let added: FfiExclusionAdd
        do {
            added = try await selectedStorage.excludeLargeFile(
                grantID: grantID, candidateID: file.candidateId, folder: folder)
        } catch {
            itemActionMessage = String(localized: "exclusions.message.saveFailed")
            return
        }
        announcingExclusion = true
        NotificationCenter.default.post(name: .emeraldExclusionsDidChange, object: nil)
        announcingExclusion = false
        await applyCriteriaAndRescan()
        itemActionMessage = String(format: String(localized: "largeOldFiles.exclude.done"), added.exclusion.displayName)
    }

    // MARK: - Selection

    func inUseApp(for file: FfiLargeFile) -> String? {
        modelAppsInUse.contains(file.modelSource) ? file.modelSource : nil
    }

    /// Checks again which model apps are open and drops their models from the selection.
    func refreshModelAppsInUse() {
        let sources = Set(scanResult?.files.map(\.modelSource).filter { !$0.isEmpty } ?? [])
        modelAppsInUse = sources.isEmpty ? [] : sources.intersection(runningAppNames())
        let dropped = selectedFiles.intersection(blockedIDs)
        selectedFiles.subtract(dropped)
        if let file = scanResult?.files.first(where: { dropped.contains($0.candidateId) }),
           let app = inUseApp(for: file) {
            itemActionMessage = String(format: String(localized: "largeOldFiles.model.inUse.detail"), app)
        }
    }

    /// Rows that can't be chosen: changed since the scan, a model whose app is open, or a file
    /// an app uses (under a Library folder), which is shown but never offered.
    private var blockedIDs: Set<String> {
        let files = scanResult?.files ?? []
        let blocked = staleIDs.union(files.filter(\.appManaged).map(\.candidateId))
        guard !modelAppsInUse.isEmpty else { return blocked }
        return blocked.union(files.filter { inUseApp(for: $0) != nil }.map(\.candidateId))
    }

    func toggleSelection(_ file: FfiLargeFile) {
        guard canSelectFiles, !blockedIDs.contains(file.candidateId) else { return }
        if selectedFiles.contains(file.candidateId) {
            selectedFiles.remove(file.candidateId)
        } else {
            selectedFiles.insert(file.candidateId)
        }
    }

    /// Select-all toggle for the current filter+search view. If every
    /// visible row is already selected, clears the set instead — same
    /// "smart toggle" semantics the row checkbox uses.
    func toggleSelectAllVisible() {
        guard canSelectFiles else { return }
        let visibleIDs = selectableVisibleIDs
        if !visibleIDs.isEmpty && visibleIDs.isSubset(of: selectedFiles) {
            selectedFiles.subtract(visibleIDs)
        } else {
            selectedFiles.formUnion(visibleIDs)
        }
    }

    func deselectAll() {
        selectedFiles.removeAll()
    }

    // MARK: - Confirmation routing

    func requestDeleteSelected() {
        refreshModelAppsInUse()
        guard canSelectFiles, !selectedFiles.isEmpty else { return }
        deletionTarget = .selected
        prepareConfirmation()
    }

    func requestDeleteSingle(_ file: FfiLargeFile) {
        refreshModelAppsInUse()
        guard canSelectFiles, !blockedIDs.contains(file.candidateId),
              scanResult?.files.contains(file) == true else { return }
        deletionTarget = .single(file)
        prepareConfirmation()
    }

    private var confirmationContext: ScanCleanConfirmationContext? {
        guard let grant = activeGrantID else { return nil }
        let ids: Set<String>
        switch deletionTarget {
        case .single(let file): ids = Set(file.map { [$0.candidateId] } ?? [])
        case .selected: ids = selectedFiles
        }
        return ScanCleanConfirmationContext(reviewIdentity: reviewIdentity.uuidString,
            accessIdentity: grant, selectedIDs: ids)
    }

    private func prepareConfirmation() {
        guard flowState == .loaded, deletionMode == .trash, let result = scanResult,
              let context = confirmationContext else { return }
        let ids = result.files.map(\.candidateId)
        guard ids.allSatisfy({ !$0.isEmpty }), Set(ids).count == ids.count,
              context.selectedIDs.isSubset(of: Set(ids)) else { return }
        let items = result.files.filter { context.selectedIDs.contains($0.candidateId) }.map {
            ScanCleanConfirmation.Item(id: $0.candidateId, name: $0.displayName,
                location: $0.folderLabel, bytes: $0.size, trash: true,
                group: LargeFileCategory.category(forFileName: $0.displayName).displayName)
        }
        confirmation = confirmationState.prepare(items: items, context: context)
    }

    func cancelConfirmation(id: UUID) {
        guard confirmation?.id == id else { return }
        resetDeletionTarget()
    }

    /// Reset the deletion-target sentinel after the dialog closes.
    /// Bound from the confirmationDialog dismiss path so the next
    /// dialog open starts from a clean slate.
    func resetDeletionTarget() {
        deletionTarget = .single(nil)
    }

    func invalidateReview() {
        guard !isCleaning else { return }
        scanCancellation?.cancel()
        scanCancellation = nil
        activeGrantID = nil
        scanResult = nil
        resultCriteria = nil
        selectedFiles.removeAll()
        staleIDs.removeAll()
        itemActionMessage = nil
        resetDeletionTarget()
        flowState = .idle
    }

    // MARK: - Scan

    func performScan(grantID: String) async {
        guard canEditCriteria, let criteria = validatedCriteria else { return }
        scanCancellation?.cancel()
        let cancellation = CancellationToken()
        scanCancellation = cancellation
        activeGrantID = grantID
        flowState = .scanning
        selectedFiles.removeAll()
        staleIDs.removeAll()
        itemActionMessage = nil
        scanResult = nil
        resultCriteria = nil
        searchText = ""
        resetDeletionTarget()
        cleanupAttempted = false
        cleanupResult = nil
        showCleanupResult = false

        do {
            let result: FfiLargeFileScanResult
            switch criteria.mode {
            case .large:
                result = try await selectedStorage.scanLargeFiles(
                    grantID: grantID,
                    minSizeBytes: criteria.minSizeBytes,
                    maxResults: Self.maxResults,
                    cancelToken: cancellation
                )
            case .old:
                result = try await selectedStorage.scanOldFiles(
                    grantID: grantID,
                    minAgeDays: criteria.minAgeDays,
                    maxResults: Self.maxResults,
                    cancelToken: cancellation
                )
            case .both:
                result = try await selectedStorage.scanLargeOldFiles(
                    grantID: grantID,
                    minSizeBytes: criteria.minSizeBytes,
                    minAgeDays: criteria.minAgeDays,
                    maxResults: Self.maxResults,
                    cancelToken: cancellation
                )
            }
            guard scanCancellation === cancellation else { return }
            guard !cancellation.isCancelled(), result.terminal != .cancelled else {
                flowState = .idle
                return
            }
            scanResult = result
            resultCriteria = criteria
            flowState = .loaded
            refreshModelAppsInUse()
        } catch {
            guard scanCancellation === cancellation else { return }
            if cancellation.isCancelled() {
                flowState = .idle
                return
            }
            logger.error("\(self.filterMode.rawValue) scan failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    func cancelScan() {
        guard flowState == .scanning else { return }
        invalidateReview()
    }

    func executeDeletion(confirmationID: UUID) async {
        guard flowState == .loaded, canSelectFiles, deletionMode == .trash, let context = confirmationContext,
              let grantID = activeGrantID,
              let options = deletionPresentation.options(for: deletionMode),
              let candidateIDs = confirmationState.consume(id: confirmationID, context: context) else { return }
        // The model's app can open while the review is up, and the engine cannot see running
        // apps: check once more right before it runs, and stop if one is open.
        refreshModelAppsInUse()
        if let app = scanResult?.files.lazy.filter({ candidateIDs.contains($0.candidateId) })
            .compactMap(inUseApp(for:)).first {
            itemActionMessage = String(format: String(localized: "largeOldFiles.model.inUse.detail"), app)
            resetDeletionTarget()
            return
        }
        // The engine consumes this preview even if cleanup later fails.
        // Claim the attempt before suspension and require a fresh scan to retry.
        cleanupAttempted = true
        isCleaning = true
        selectedFiles.removeAll()
        resetDeletionTarget()
        defer { isCleaning = false }
        do {
            var result = try await selectedStorage.cleanup(
                grantID: grantID,
                candidateIDs: candidateIDs,
                options: options,
                feature: .largeOldFilesClean
            )
            let allRequestedSucceeded = !result.isDryRun && result.errors.isEmpty
                && result.filesDeleted == UInt64(candidateIDs.count)
            if !allRequestedSucceeded && !result.isDryRun && result.errors.isEmpty {
                result.errors = [DeletionPolicyPresentation.rescanRequiredMessage]
            }
            cleanupResult = result
            showCleanupResult = true
            // This aggregate receipt has no per-file identities. A partial
            // result cannot prove which rows moved; keep them until rescan.
            if allRequestedSucceeded { applyDeletion(candidateIDs: candidateIDs) }
            resetDeletionTarget()
        } catch {
            showCleanupResult = false
            logger.error("large/old cleanup failed: \(error.emeraldUserMessage)")
            flowState = .error(DeletionPolicyPresentation.rescanRequiredMessage)
            resetDeletionTarget()
        }
    }

    // MARK: - Post-cleanup bookkeeping

    /// After the core executes the installed preview, prune the selected files
    /// from the displayed result. Total size is recomputed from the remaining
    /// files (engine guarantees `size` matches on-disk).
    func applyDeletion(candidateIDs: [String]) {
        let deletedIDs = Set(candidateIDs)
        if var result = scanResult {
            result.files.removeAll { deletedIDs.contains($0.candidateId) }
            result.totalSize = result.files.reduce(0) { $0 + $1.size }
            scanResult = result
        }
        selectedFiles.subtract(deletedIDs)
    }

    // MARK: - Computed

    /// Files matching `searchText` and the active category chip, sorted by
    /// `sortMode`. Identical view-side and select-all-visible — keeping it on
    /// the VM means tests can assert directly without a SwiftUI view.
    var filteredAndSorted: [FfiLargeFile] {
        let active = activeCategoryFilter
        var files = searchMatches.filter {
            active == LargeFileCategoryFilter.all || $0.category.rawValue == active
        }

        switch sortMode {
        case .size:
            files.sort { $0.size > $1.size }
        case .smallest:
            files.sort { $0.size < $1.size }
        case .newest:
            files.sort { $0.ageDays < $1.ageDays }
        case .age:
            files.sort { $0.ageDays > $1.ageDays }
        case .name:
            files.sort {
                $0.displayName
                    .localizedCaseInsensitiveCompare($1.displayName)
                    == .orderedAscending
            }
        }
        return files
    }

    /// Everything the search matches, before the chip narrows it: the chip counts.
    private var searchMatches: [FfiLargeFile] {
        (scanResult?.files ?? []).filter { $0.matches(searchQuery: searchText) }
    }

    var activeCategoryFilter: String {
        LargeFileCategoryFilter.activeRawValue(categoryFilter, files: scanResult?.files ?? [])
    }

    /// Chips come from the whole result, not the query, so they don't come and go while typing.
    var availableCategories: [LargeFileCategory] {
        let present = Set((scanResult?.files ?? []).map(\.category))
        return LargeFileCategory.allCases.filter(present.contains)
    }

    var searchMatchCount: Int { searchMatches.count }

    func matchCount(in category: LargeFileCategory) -> Int {
        searchMatches.filter { $0.category == category }.count
    }

    /// Selected rows the current search or chip hides. Review still lists them.
    var hiddenSelectedCount: Int {
        selectedFiles.subtracting(filteredAndSorted.map(\.candidateId)).count
    }

    /// The header's line, as Purge's Large Files line: every row the filter and search show, the
    /// number the All chip gives, and the size of those that can be chosen (files an app uses are
    /// shown but never offered).
    var headerCount: Int { filteredAndSorted.count }
    var headerReviewBytes: UInt64 { filteredAndSorted.filter { !$0.appManaged }.reduce(0) { $0 &+ $1.size } }

    var selectableVisibleIDs: Set<String> {
        Set(filteredAndSorted.map(\.candidateId)).subtracting(blockedIDs)
    }

    var selectedSize: UInt64 {
        guard let result = scanResult else { return 0 }
        return result.files
            .filter { selectedFiles.contains($0.candidateId) }
            .reduce(0) { total, file in
                let (sum, overflow) = total.addingReportingOverflow(file.size)
                return overflow ? .max : sum
            }
    }

    var averageSize: UInt64 {
        guard let result = scanResult, !result.files.isEmpty else { return 0 }
        return result.totalSize / UInt64(result.files.count)
    }

    var averageAge: UInt64 {
        guard let result = scanResult, !result.files.isEmpty else { return 0 }
        let totalAge = result.files.reduce(UInt64(0)) { $0 + $1.ageDays }
        return totalAge / UInt64(result.files.count)
    }

    // MARK: - Static formatting helpers
    //
    // Pure functions kept on the VM type so the View and tests share
    // the same source of truth. `nonisolated` so they don't drag the
    // MainActor isolation into the call site.

    nonisolated static func fileName(for path: String) -> String {
        (path as NSString).lastPathComponent
    }

    nonisolated static func parentFolder(for path: String) -> String {
        let parent = (path as NSString).deletingLastPathComponent
        return (parent as NSString).lastPathComponent
    }

    nonisolated static func formatAge(_ days: UInt64) -> String {
        if days >= 365 {
            let years = days / 365
            let remainingMonths = (days % 365) / 30
            if remainingMonths > 0 {
                return "\(years)y \(remainingMonths)mo"
            }
            return "\(years)y"
        } else if days >= 30 {
            let months = days / 30
            return "\(months)mo"
        } else {
            return "\(days)d"
        }
    }

    /// Megabytes as Finder counts them; the engine receives these exact bytes, so "100 MB" is
    /// 100,000,000 bytes both on screen and in the scan.
    nonisolated static let bytesPerMegabyte: UInt64 = 1_000_000

    nonisolated static func formatSizeThreshold(_ mb: Double) -> String {
        guard mb.isFinite, mb >= 0 else { return "—" }
        return (UInt64(mb) * bytesPerMegabyte).formattedBytes
    }

    nonisolated static func formatAgeThreshold(_ days: Double) -> String {
        let d = Int(days)
        if d >= 365 {
            let years = d / 365
            return years == 1 ? "1 year" : "\(years) years"
        } else if d >= 30 {
            let months = d / 30
            return months == 1 ? "1 month" : "\(months) months"
        } else {
            return "\(d) days"
        }
    }

    nonisolated static func percentage(of part: UInt64, in total: UInt64) -> Double {
        guard total > 0 else { return 0 }
        return Double(part) / Double(total) * 100.0
    }
}
