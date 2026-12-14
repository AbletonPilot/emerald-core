import SwiftUI
@preconcurrency import EmeraldRustFFI

/// Dev Junk › Projects: Purge's project view (cards per project, Safe to Clean / Check
/// First, rebuild commands) on Emerald's selected-folder access. Nothing is preselected.
/// Review asks the engine to admit each selected folder; only an explicit final confirmation
/// cleans the admitted ones through the engine's central path: build output that comes back is
/// deleted at once, "Check first" folders and folders too large to delete at once go to the Trash.
@MainActor
@Observable
final class DevProjectsViewModel {
    typealias Scanner = @Sendable (_ grantID: String, _ options: DevProjectScanner.Options) async throws -> DevProjectScanResult

    /// The engine boundary: admission, the cleanup, and the running-process check.
    struct Engine: Sendable {
        var review: @Sendable (_ grantID: String, _ artifactPaths: [String], _ progress: FfiProgressCallback,
                               _ cancel: CancellationToken) async throws -> FfiDevProjectReview
        /// `deleteIDs` are deleted at once; `trashIDs` go to the Trash.
        var move: @Sendable (_ grantID: String, _ reviewID: String, _ deleteIDs: [String], _ trashIDs: [String],
                             _ cancel: CancellationToken) async throws -> FfiSystemJunkCleanupResult
        /// Projects a running process works in; nil when processes cannot be listed.
        var busyProjects: @Sendable (_ projectRoots: [URL]) -> Set<URL>?
        /// Folders a cleanup kept in its private stage because putting them back was not safe.
        var recoveries: @Sendable () async -> [FfiCleanupRecovery]
        var resolveRecovery: @Sendable (_ id: String) async -> Bool

        static func live(service: LiveSelectedDevJunkAccessService = LiveSelectedDevJunkAccessService()) -> Engine {
            Engine(
                review: { try await service.reviewProjects(grantID: $0, artifactPaths: $1, callback: $2, cancelToken: $3) },
                move: { grantID, reviewID, deleteIDs, trashIDs, cancel in
                    let (_, tracker) = ProgressTracker.makeStream()
                    defer { tracker.finish() }
                    // The engine also sends a folder too large to delete at once to the Trash.
                    return try await service.cleanup(grantID: grantID, reviewID: reviewID, candidateIDs: deleteIDs,
                                                     trashCandidateIDs: trashIDs, callback: tracker, cancelToken: cancel)
                },
                busyProjects: { roots in
                    let live = ProjectActivityPolicy.LiveContext.current()
                    guard live.workingDirectories != nil else { return nil }
                    // Git locks are the engine's check, inside the chosen folder.
                    return Set(roots.filter { ProjectActivityPolicy.isInUse(projectRoot: $0, live: live, scopeRoot: $0) })
                },
                recoveries: { await EmeraldBridge.shared.cleanupRecoveryRecords() },
                resolveRecovery: { await EmeraldBridge.shared.resolveCleanupRecovery(id: $0) })
        }
    }

    struct ReviewItem: Identifiable {
        let artifact: ProjectCacheArtifact
        let candidateID: String?
        /// The engine's size of the folder's files when it was admitted.
        let logicalSize: UInt64
        let refusal: FfiDevProjectRefusal?
        /// Within the engine's bound of deleting at once.
        var fitsDeletion = false
        var id: String { artifact.id }
        /// "Safe to clean" build output within the bound is deleted at once; the rest goes to the Trash.
        var deletesAtOnce: Bool { candidateID != nil && fitsDeletion && artifact.safety == .safe }
    }

    /// How the confirmed folders go, for the review's words.
    enum CleanupMode {
        case delete, trash, mixed
    }

    /// A frozen, engine-admitted review. Only `movable` items can be moved.
    struct Review: Identifiable {
        let id = UUID()
        let grantID: String
        let reviewID: String?
        let items: [ReviewItem]
        var movable: [ReviewItem] { reviewID == nil ? [] : items.filter { $0.candidateID != nil } }
        var movableBytes: UInt64 { movable.reduce(0) { $0 &+ $1.logicalSize } }
        var deletedCount: Int { movable.filter(\.deletesAtOnce).count }
        var mode: CleanupMode {
            switch deletedCount {
            case movable.count: .delete
            case 0: .trash
            default: .mixed
            }
        }
    }

    enum Phase: Equatable {
        case idle
        case scanning
        case loaded
        case failed
        /// The engine is admitting the selected folders.
        case checking
        case moving
        case completed
    }

    enum SortOrder: String, CaseIterable {
        case size, name, leastRecent
    }

    enum GroupSelection {
        case none, some, all
    }

    private(set) var phase: Phase = .idle
    private(set) var result = DevProjectScanResult()
    var searchText = ""
    var sortOrder: SortOrder = .size
    /// The header's chip: a project counts as Safe only when every folder in it is.
    var safetyFilter: SafetyFilter = .all
    /// Purge's "Consider stale after"; 0 is Show all.
    /// The period: applied to the last scan at once, never a new scan.
    var staleDays = 180 {
        didSet { if oldValue != staleDays { applyPeriod() } }
    }
    /// What the last scan found, every project with its last change; `result` is it filtered.
    private var scanned = DevProjectScanResult()

    /// Projects changed within the period are hidden and counted, or shown as Check first
    /// (used recently, within six months) when the period is Show all.
    nonisolated static func applying(period staleDays: Int, to scanned: DevProjectScanResult, now: Date = Date()) -> DevProjectScanResult {
        var result = scanned
        let cutoff = Calendar.current.date(byAdding: .day, value: -(staleDays == 0 ? 180 : staleDays), to: now) ?? now
        result.groups = []
        result.skippedRecent = 0
        for group in scanned.groups {
            let recent = (group.lastActivity ?? .distantPast) > cutoff
            if recent, staleDays != 0 {
                result.skippedRecent += 1
            } else {
                result.groups.append(recent ? group.markedUsedRecently() : group)
            }
        }
        return result
    }

    private func applyPeriod() {
        result = Self.applying(period: staleDays, to: scanned)
        let shown = Set(result.groups.flatMap(\.artifacts).map(\.id))
        selectedIDs.formIntersection(shown)
    }
    private(set) var selectedIDs: Set<String> = []
    var expandedIDs: Set<String> = []
    /// The frozen review, while the sheet is open.
    private(set) var review: Review?
    private(set) var summary: CleanSummary?
    /// Why the last review or move did not go ahead.
    private(set) var notice: String?
    /// Folders under the scanned folder that a cleanup kept for the user to put back.
    private(set) var recoveries: [FfiCleanupRecovery] = []
    private(set) var scannedGrantID: String?

    private let scanner: Scanner
    private let engine: Engine
    private var scanTask: Task<Void, Never>?
    private var moveToken: CancellationToken?
    private var checkToken: CancellationToken?
    /// Entries the engine has read so far while checking the selected folders.
    private(set) var checkedEntries: UInt64 = 0
    private var generation = 0

    init(scanner: @escaping Scanner = DevProjectsViewModel.liveScanner(), engine: Engine = .live()) {
        self.scanner = scanner
        self.engine = engine
    }

    var isBusy: Bool { phase == .scanning || phase == .checking || phase == .moving }

    nonisolated static func liveScanner(store: any PersistentFileAccessStore = SecurityScopedBookmarkStore()) -> Scanner {
        let coordinator = ScopedAccessCoordinator(store: store)
        return { grantID, options in
            try await coordinator.withAccess(grantID: grantID) { root in
                DevProjectScanner.scan(root: root, options: options, isCancelled: { Task.isCancelled })
            }
        }
    }

    var visibleGroups: [ProjectGroup] {
        let query = searchText.trimmingCharacters(in: .whitespaces)
        let matching = result.groups.filter { group in
            safetyFilter.matches(isSafe: group.safety == .safe) && (query.isEmpty
                || group.displayName.localizedCaseInsensitiveContains(query)
                || group.rootPath.path.localizedCaseInsensitiveContains(query)
                || group.inferredTypes.contains { $0.displayName.localizedCaseInsensitiveContains(query) })
        }
        switch sortOrder {
        case .size: return matching.sorted { $0.totalBytes > $1.totalBytes }
        case .name: return matching.sorted { $0.displayName.localizedStandardCompare($1.displayName) == .orderedAscending }
        case .leastRecent: return matching.sorted { ($0.lastModified ?? .distantPast) < ($1.lastModified ?? .distantPast) }
        }
    }

    var selectedArtifacts: [ProjectCacheArtifact] {
        result.groups.flatMap(\.artifacts).filter { selectedIDs.contains($0.id) }
    }

    var selectedBytes: Int64 { selectedArtifacts.reduce(0) { $0 + $1.sizeBytes } }

    #if DEBUG
    /// Scans started (the UI tests read it: changing the period must not scan again).
    private(set) var scanCount = 0
    #endif

    func scan(grantID: String) {
        #if DEBUG
        scanCount += 1
        #endif
        scanTask?.cancel()
        generation += 1
        let current = generation
        let options = DevProjectScanner.Options(staleDays: staleDays)
        selectedIDs = []
        review = nil
        summary = nil
        notice = nil
        scannedGrantID = grantID
        phase = .scanning
        scanTask = Task { [scanner] in
            let outcome: DevProjectScanResult?
            do { outcome = try await scanner(grantID, options) } catch { outcome = nil }
            // A newer scan or a stop already replaced this one.
            guard current == generation else { return }
            if let outcome {
                scanned = outcome
                applyPeriod()
                phase = .loaded
                await refreshRecoveries()
            } else {
                phase = .failed
            }
        }
    }

    func refreshRecoveries() async {
        guard let root = result.root else { return }
        let prefix = root.path + "/"
        recoveries = await engine.recoveries().filter { $0.originalPath.hasPrefix(prefix) }
    }

    /// The user put the folder back (or kept both); only the notice goes away.
    func resolve(_ record: FfiCleanupRecovery) async {
        if await engine.resolveRecovery(record.id) {
            recoveries.removeAll { $0.id == record.id }
        }
    }

    func stop() {
        if phase == .moving {
            moveToken?.cancel()
            return
        }
        if phase == .checking {
            // The late result is ignored; nothing was reviewed, so the selection stays.
            checkToken?.cancel()
            generation += 1
            phase = .loaded
            return
        }
        scanTask?.cancel()
        generation += 1
        phase = result.groups.isEmpty ? .idle : .loaded
    }

    func toggle(_ artifact: ProjectCacheArtifact) {
        setSelected(artifact, !selectedIDs.contains(artifact.id))
    }

    func setSelected(_ artifact: ProjectCacheArtifact, _ isSelected: Bool) {
        if isSelected { selectedIDs.insert(artifact.id) } else { selectedIDs.remove(artifact.id) }
    }

    func selection(of group: ProjectGroup) -> GroupSelection {
        let selected = group.artifacts.filter { selectedIDs.contains($0.id) }.count
        return selected == 0 ? .none : selected == group.artifacts.count ? .all : .some
    }

    func toggle(_ group: ProjectGroup) {
        let ids = Set(group.artifacts.map(\.id))
        if selection(of: group) == .all {
            selectedIDs.subtract(ids)
        } else {
            selectedIDs.formUnion(ids)
        }
    }

    /// Freezes the selection and asks the engine to admit each folder. Folders whose project
    /// a process works in, or whose processes cannot be read, are not sent.
    func openReview() async {
        guard phase == .loaded, review == nil, !selectedIDs.isEmpty,
              let grantID = scannedGrantID, let root = result.root else { return }
        let artifacts = selectedArtifacts
        notice = nil
        phase = .checking
        let current = generation
        let busy = engine.busyProjects(Array(Set(artifacts.map(\.projectRoot))))
        let prefix = root.path + "/"
        let paths: [String?] = artifacts.map { artifact in
            guard let busy, !busy.contains(artifact.projectRoot), artifact.path.path.hasPrefix(prefix) else { return nil }
            return String(artifact.path.path.dropFirst(prefix.count))
        }
        let requested = paths.compactMap { $0 }
        var admitted: FfiDevProjectReview?
        if !requested.isEmpty {
            let token = CancellationToken()
            checkToken = token
            checkedEntries = 0
            let (stream, tracker) = ProgressTracker.makeStream()
            let progressTask = Task { [weak self] in
                for await info in stream where self?.generation == current { self?.checkedEntries = info.current }
            }
            admitted = try? await engine.review(grantID, requested, tracker, token)
            tracker.finish()
            progressTask.cancel()
            checkToken = nil
            guard current == generation else { return }
            let ids = admitted?.entries.compactMap(\.candidateId) ?? []
            guard let admitted, admitted.entries.count == requested.count,
                  ids.allSatisfy({ !$0.isEmpty }), Set(ids).count == ids.count else {
                notice = String(localized: "devprojects.review.failed")
                phase = .loaded
                return
            }
        }
        var entries = (admitted?.entries ?? []).makeIterator()
        let items = zip(artifacts, paths).map { artifact, path in
            guard path != nil, let entry = entries.next() else {
                let refusal: FfiDevProjectRefusal = busy == nil ? .unverifiable
                    : busy?.contains(artifact.projectRoot) == true ? .inUse : .notAllowed
                return ReviewItem(artifact: artifact, candidateID: nil, logicalSize: 0, refusal: refusal)
            }
            return ReviewItem(artifact: artifact, candidateID: entry.candidateId, logicalSize: entry.logicalSize,
                              refusal: entry.refusal, fitsDeletion: entry.deletesAtOnce)
        }
        review = Review(grantID: grantID, reviewID: admitted?.cleanupAvailable == true ? admitted?.reviewId : nil,
                        items: items)
        phase = .loaded
    }

    /// Review Cancel: drops the review; the selection stays and nothing moves.
    func cancelReview() {
        review = nil
    }

    /// The review's button, the one confirmation. Starts the move synchronously, so a second
    /// click finds nothing left to confirm.
    @discardableResult
    func confirmMove() -> Task<Void, Never>? {
        guard phase == .loaded, let review, let reviewID = review.reviewID,
              !review.movable.isEmpty else { return nil }
        self.review = nil
        let movable = review.movable
        let busy = engine.busyProjects(Array(Set(movable.map(\.artifact.projectRoot))))
        guard busy?.isEmpty == true else {
            notice = String(localized: busy == nil ? "devprojects.move.unverifiable" : "devprojects.move.inUse")
            return nil
        }
        phase = .moving
        notice = nil
        let token = CancellationToken()
        moveToken = token
        let deleteIDs = movable.filter(\.deletesAtOnce).compactMap(\.candidateID)
        let trashIDs = movable.filter { !$0.deletesAtOnce }.compactMap(\.candidateID)
        return Task { [engine] in
            defer { moveToken = nil }
            do {
                var receipt = try await engine.move(review.grantID, reviewID, deleteIDs, trashIDs, token)
                // The engine's English detail becomes the localized project wording.
                if !receipt.summary.errors.isEmpty {
                    receipt.summary.errors = [String(localized: receipt.terminal == .recoveryRequired
                        ? "devprojects.result.recovery" : "devprojects.result.partial")]
                }
                let summary = CleanSummary(receipt)
                self.summary = summary
                selectedIDs = []
                phase = .completed
                await refreshRecoveries()
            } catch {
                // The engine refuses before anything moves; once moving starts it returns a receipt.
                notice = String(localized: "devprojects.move.refused") + " " + error.emeraldUserMessage
                phase = .loaded
            }
        }
    }
}

struct DevProjectsPanel: View {
    @Environment(AppState.self) private var appState
    @Bindable var viewModel: DevProjectsViewModel
    /// Remembered across visits, so returning to Projects keeps the chosen folder.
    @AppStorage("appStore.devProjects.lastGrant.v1", store: TestProcessIsolation.appStorage) private var storedGrantID = ""
    private var selectedGrantID: String? {
        get { storedGrantID.isEmpty ? nil : storedGrantID }
        nonmutating set { storedGrantID = newValue ?? "" }
    }

    private static let staleOptions = [30, 90, 180, 365, 730, 0]

    /// The folders every tool offers: saved ones and places inside the saved home folder.
    private var grantedFolders: [FolderAccessGrant] {
        appState.folderChoices(for: .devJunk, selected: viewModel.scannedGrantID ?? selectedGrantID)
    }

    /// The folder on screen: the one the results came from, else the chosen one, else the first.
    private var folderGrant: FolderAccessGrant? {
        let wanted = viewModel.scannedGrantID ?? selectedGrantID
        return grantedFolders.first { $0.id == wanted } ?? grantedFolders.first
    }

    /// A new folder clears the old results and is scanned at once.
    private func choose(_ grantID: String?) {
        selectedGrantID = grantID
        guard let grantID, grantID != viewModel.scannedGrantID else { return }
        viewModel.scan(grantID: grantID)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            controls
            #if DEBUG
                .overlay(alignment: .bottomLeading) {
                    if DevProjectsFixture.isActive {
                        Text(verbatim: "scans=\(viewModel.scanCount)")
                            .font(.caption2)
                            .foregroundStyle(.clear)
                            .frame(width: 1, height: 1)
                            .accessibilityIdentifier("devProjects-fixture-scans")
                            .accessibilityValue("scans=\(viewModel.scanCount)")
                    }
                }
            #endif
            if !viewModel.recoveries.isEmpty {
                DevProjectsRecoveryNotice(viewModel: viewModel)
            }
            switch viewModel.phase {
            case .idle:
                stateScroll {
                    StateCard(
                        title: String(localized: folderGrant == nil ? "devprojects.noFolder" : "devprojects.ready"),
                        primary: folderGrant == nil
                            ? StateCardAction(title: String(localized: "devprojects.chooseFolder"), icon: "folder.badge.plus",
                                              identifier: "devProjects.chooseFolder.primary",
                                              isDisabled: appState.isFolderPickerPresented, isDefault: true) {
                                Task { await chooseFolder() }
                            }
                            : StateCardAction(title: String(localized: "devprojects.scan"), icon: "magnifyingglass",
                                              identifier: "devProjects.scan", isDefault: true) {
                                if let grant = folderGrant { viewModel.scan(grantID: grant.id) }
                            }
                    ) {
                        HeroEmblem(symbol: "folder.badge.gearshape", tint: Theme.Tile.cleanup)
                    }
                }
            case .scanning, .moving:
                stateScroll {
                    StateCard(
                        title: String(localized: viewModel.phase == .scanning ? "devprojects.scanning" : "devprojects.moving"),
                        secondary: StateCardAction(title: String(localized: "scanFlow.cleaning.stop"),
                                                   identifier: "devProjects.stop") { viewModel.stop() }
                    ) {
                        ScanHero(color: Theme.emerald, size: 148) {
                            ProgressRing(progress: nil, lineWidth: 8, size: 80, color: Theme.accent)
                        }
                    }
                }
            case .failed:
                stateScroll {
                    ErrorStateView(message: String(localized: "devprojects.failed"), onRetry: folderGrant.map { grant in
                        { viewModel.scan(grantID: grant.id) }
                    })
                }
            case .loaded, .checking:
                results
            case .completed:
                if let summary = viewModel.summary {
                    ScrollView {
                        CleanupResultView(summary: summary, title: summary.completionTitle)
                    }
                    ResultBar(tool: "devProjects", status: summary.completionTitle,
                              sameSettings: viewModel.scannedGrantID.map { grantID in { viewModel.scan(grantID: grantID) } })
                        // Out of Dev Junk's padding: flush with the window, as in every tool.
                        .padding([.horizontal, .bottom], -Theme.Spacing.xl)
                }
            }
        }
        .sheet(isPresented: Binding(
            get: { viewModel.review != nil },
            set: { if !$0 { viewModel.cancelReview() } }
        )) {
            if let review = viewModel.review {
                DevProjectsReviewSheet(review: review, viewModel: viewModel)
            }
        }
    }

    /// One row when it fits; otherwise the folder on a row of its own, since a folder reads
    /// "name — where" and French or German labels leave it no room at 1100 pt.
    private var controls: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: Theme.Spacing.sm) { folderControls; periodAndScan }
            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                HStack(spacing: Theme.Spacing.sm) { folderControls }
                HStack(spacing: Theme.Spacing.sm) { periodAndScan }
            }
        }
    }

    @ViewBuilder private var folderControls: some View {
        // Nothing to choose from: only Choose Folder, never an empty menu.
        if !grantedFolders.isEmpty {
            Picker(String(localized: "devprojects.folder"), selection: Binding(get: { folderGrant?.id },
                                                                                 set: { choose($0) })) {
                ForEach(grantedFolders) { grant in
                    Text(appState.folderAccessLabel(for: grant)).tag(Optional(grant.id))
                }
            }
            .frame(maxWidth: 320)
            .accessibilityIdentifier("devProjects.folder")
        }
        Button(String(localized: "devprojects.chooseFolder")) { Task { await chooseFolder() } }
            .secondaryButtonLabel()
            .disabled(appState.isFolderPickerPresented || viewModel.isBusy)
            .accessibilityIdentifier("devProjects.chooseFolder")
    }

    @ViewBuilder private var periodAndScan: some View {
        Picker(String(localized: "devprojects.stale"), selection: $viewModel.staleDays) {
            ForEach(Self.staleOptions, id: \.self) { days in
                Text(Self.staleLabel(days)).tag(days)
            }
        }
        .fixedSize()
        .accessibilityIdentifier("devProjects.stale")
        Spacer()
        // Scanning again sits here once there are results; before that the state card holds it.
        if viewModel.phase == .loaded || viewModel.phase == .completed {
            EmeraldButton(title: String(localized: "devprojects.scan"), icon: "arrow.clockwise",
                          style: .secondary, size: .small,
                          isDisabled: folderGrant == nil || viewModel.isBusy) {
                if let grant = folderGrant { viewModel.scan(grantID: grant.id) }
            }
            .accessibilityIdentifier("devProjects.scan")
        }
    }

    private func stateScroll<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        ScrollView { content() }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// Purge's header under the summary above: a chip per safety level (projects), Select All for
    /// the folders shown (safe ones first) and the sort.
    private func header(_ shown: [ProjectGroup]) -> some View {
        let safe = viewModel.result.groups.count { $0.safety == .safe }
        let artifacts = Dictionary(shown.flatMap(\.artifacts).map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return ResultHeader(
            tool: "devProjects", count: nil,
            chips: SafetyFilter.chips(safe: safe, checkFirst: viewModel.result.groups.count - safe),
            selectedChip: Binding(rawValue: $viewModel.safetyFilter),
            selectAll: viewModel.phase == .loaded ? SafeFirstSelectAll(entries: shown.flatMap(\.artifacts).map {
                .init(key: $0.id, isSafe: $0.safety == .safe, isSelected: viewModel.selectedIDs.contains($0.id),
                      bytes: UInt64(clamping: $0.sizeBytes))
            }, filter: viewModel.safetyFilter) : nil,
            onSelect: { change in
                change.select.compactMap { artifacts[$0] }.forEach { viewModel.setSelected($0, true) }
                change.deselect.compactMap { artifacts[$0] }.forEach { viewModel.setSelected($0, false) }
            },
            sortOptions: [ResultSortOption(id: DevProjectsViewModel.SortOrder.size.rawValue, title: String(localized: "devprojects.sort.size")),
                          ResultSortOption(id: DevProjectsViewModel.SortOrder.name.rawValue, title: String(localized: "devprojects.sort.name")),
                          ResultSortOption(id: DevProjectsViewModel.SortOrder.leastRecent.rawValue,
                                           title: String(localized: "devprojects.sort.leastRecent"))],
            selectedSort: Binding(rawValue: $viewModel.sortOrder),
            hiddenSelected: viewModel.selectedIDs.subtracting(shown.flatMap(\.artifacts).map(\.id)).count,
            deselectAll: { viewModel.result.groups.flatMap(\.artifacts).forEach { viewModel.setSelected($0, false) } }
        )
    }

    private var results: some View {
        let groups = viewModel.visibleGroups
        return VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            HStack {
                Text(String(format: String(localized: "devprojects.summary"),
                            viewModel.result.groups.count,
                            UInt64(clamping: viewModel.result.groups.reduce(0) { $0 + $1.totalBytes }).formattedBytes))
                    .font(Theme.Font.cardTitle)
                InfoButton(text: String(localized: "devprojects.sizeMeaning"), identifier: "devProjects.sizeMeaning")
                Spacer()
                TextField(String(localized: "devprojects.search"), text: $viewModel.searchText)
                    .textFieldStyle(.roundedBorder).frame(maxWidth: 220)
                    .accessibilityIdentifier("devProjects.search")
            }
            header(groups)
            if let notice = viewModel.notice {
                Text(notice).font(Theme.Font.caption).foregroundStyle(Theme.warning)
                    .accessibilityIdentifier("devProjects.notice")
            }
            ForEach(notes, id: \.self) { note in
                Text(note).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
            }
            if viewModel.result.skippedRecent > 0 {
                HStack(spacing: Theme.Spacing.sm) {
                    Text(String(format: String(localized: "devprojects.skippedRecent.count"), viewModel.result.skippedRecent))
                        .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    Button(String(localized: "devprojects.showRecent")) { viewModel.staleDays = 0 }
                        .buttonStyle(.link)
                        .font(Theme.Font.caption)
                        .accessibilityIdentifier("devProjects.showRecent")
                }
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                    if groups.isEmpty {
                        Text(String(localized: "devprojects.empty")).padding(.vertical)
                    }
                    ForEach(groups) { group in
                        DevProjectCard(group: group, viewModel: viewModel)
                    }
                    if !viewModel.result.leftovers.isEmpty {
                        DevLeftoversSection(leftovers: viewModel.result.leftovers)
                    }
                }
            }
            .accessibilityIdentifier("devProjects.results")
            if viewModel.phase == .checking {
                HStack {
                    Spacer()
                    ProgressView().controlSize(.small)
                    Text(viewModel.checkedEntries == 0 ? String(localized: "devprojects.review.checking")
                         : String(format: String(localized: "devprojects.review.progress"),
                                  viewModel.checkedEntries.formatted()))
                        .foregroundStyle(Theme.textSecondary).monospacedDigit()
                        .accessibilityIdentifier("devProjects.review.progress")
                    Button(String(localized: "scanFlow.cleaning.stop")) { viewModel.stop() }
                        .accessibilityIdentifier("devProjects.review.stop")
                }
            }
            ResultBar(
                tool: "devProjects",
                status: ResultBar.selection(count: viewModel.selectedIDs.count,
                                            bytes: UInt64(clamping: viewModel.selectedBytes)),
                statusIsActive: !viewModel.selectedIDs.isEmpty,
                sameSettings: viewModel.scannedGrantID.map { grantID in { viewModel.scan(grantID: grantID) } },
                isRescanDisabled: viewModel.phase == .checking,
                primary: ResultAction(title: String(localized: "devprojects.review"), identifier: "devProjects.review",
                                      isDisabled: viewModel.selectedIDs.isEmpty || viewModel.phase != .loaded,
                                      bytes: UInt64(clamping: viewModel.selectedBytes)) {
                    Task { await viewModel.openReview() }
                }
            )
            // Out of Dev Junk's padding: flush with the window, as in every tool.
            .padding([.horizontal, .bottom], -Theme.Spacing.xl)
        }
    }

    private var notes: [String] {
        let result = viewModel.result
        var notes: [String] = []
        if result.skippedInUse > 0 {
            let names = result.inUseProjects.prefix(3).joined(separator: ", ")
                + (result.inUseProjects.count > 3 ? " …" : "")
            notes.append(String(format: String(localized: "devprojects.skippedInUse.named"), result.skippedInUse, names))
        }
        if result.leftoversInUse > 0 {
            notes.append(String(format: String(localized: "devleftovers.inUse"), result.leftoversInUse))
        }
        if result.partial { notes.append(String(localized: "devprojects.partial")) }
        if !result.processCheckAvailable { notes.append(String(localized: "devprojects.processUnavailable")) }
        return notes
    }

    private func chooseFolder() async {
        if case .granted(let grant) = await appState.requestFolderAccess() {
            choose(grant.id)
        }
    }

    static func staleLabel(_ days: Int) -> String {
        switch days {
        case 30: return String(localized: "devprojects.stale.1m")
        case 90: return String(localized: "devprojects.stale.3m")
        case 365: return String(localized: "devprojects.stale.12m")
        case 730: return String(localized: "devprojects.stale.24m")
        case 0: return String(localized: "devprojects.stale.all")
        default: return String(localized: "devprojects.stale.6m")
        }
    }
}

/// One project, collapsible, as Purge shows it: a tri-state checkbox, the project's
/// folders or why it is held at Check First, its size and its strictest level.
private struct DevProjectCard: View {
    let group: ProjectGroup
    @Bindable var viewModel: DevProjectsViewModel

    private var isExpanded: Bool { viewModel.expandedIDs.contains(group.id) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Theme.Spacing.sm) {
                // One source per folder, so a partly selected project shows the mixed state.
                Toggle(sources: group.artifacts.map { artifact in
                    Binding(get: { viewModel.selectedIDs.contains(artifact.id) },
                            set: { viewModel.setSelected(artifact, $0) })
                }, isOn: \.self) { EmptyView() }
                    .toggleStyle(LightCheckboxStyle())
                    .accessibilityLabel(Text(String(format: String(localized: "devprojects.a11y.selectProject"), group.displayName)))
                    .accessibilityValue(Text(selectionValue))
                Button {
                    if isExpanded { viewModel.expandedIDs.remove(group.id) } else { viewModel.expandedIDs.insert(group.id) }
                } label: {
                    HStack(spacing: Theme.Spacing.sm) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(group.displayName).font(Theme.Font.cardTitle)
                            Text(summary).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary).lineLimit(1)
                        }
                        Spacer()
                        Text(UInt64(clamping: group.totalBytes).formattedBytes).monospacedDigit()
                        DevProjectSafetyBadge(safety: group.safety)
                        Image(systemName: "chevron.down")
                            .rotationEffect(.degrees(isExpanded ? 180 : 0))
                            .foregroundStyle(Theme.textSecondary)
                            .accessibilityHidden(true)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint(Text(String(localized: isExpanded ? "common.a11y.collapse" : "common.a11y.expand")))
            }
            .padding(Theme.Spacing.sm)
            if isExpanded {
                Divider()
                ForEach(group.artifacts) { artifact in
                    DevProjectArtifactRow(artifact: artifact, isSelected: viewModel.selectedIDs.contains(artifact.id)) {
                        viewModel.toggle(artifact)
                    }
                }
            }
        }
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("devProjects.group.\(group.displayName)")
    }

    private var summary: String {
        let types = group.inferredTypes.map(\.displayName).joined(separator: ", ")
        switch group.checkFirstReason {
        case .usedRecently: return types + " · " + String(localized: "devprojects.reason.recent")
        case .tooBigToCheck: return types + " · " + String(localized: "devprojects.reason.tooBig")
        case .sizeNotMeasured: return types + " · " + String(localized: "devprojects.reason.sizePartial")
        case nil: return types + " · " + group.artifacts.map(\.folder).joined(separator: ", ")
        }
    }

    private var selectionValue: String {
        switch viewModel.selection(of: group) {
        case .none: return String(localized: "devprojects.a11y.none")
        case .some: return String(localized: "devprojects.a11y.some")
        case .all: return String(localized: "devprojects.a11y.all")
        }
    }
}

private struct DevProjectArtifactRow: View {
    let artifact: ProjectCacheArtifact
    let isSelected: Bool
    let onToggle: () -> Void

    var body: some View {
        Toggle(isOn: Binding(get: { isSelected }, set: { _ in onToggle() })) {
            HStack(alignment: .top, spacing: Theme.Spacing.sm) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(artifact.folder).font(Theme.Font.body.monospaced())
                    if let date = artifact.lastModified {
                        Text(String(format: String(localized: "devprojects.modified"),
                                    date.formatted(date: .abbreviated, time: .omitted)))
                            .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    }
                    Text(artifact.reinstallCommand.map { String(format: String(localized: "devprojects.rebuild"), $0) }
                         ?? String(localized: "devprojects.rebuild.guidance"))
                        .font(Theme.Font.caption.monospaced()).foregroundStyle(Theme.textSecondary)
                        .textSelection(.enabled)
                }
                Spacer()
                Text(sizeText).monospacedDigit()
                DevProjectSafetyBadge(safety: artifact.safety)
            }
        }
        .toggleStyle(LightCheckboxStyle(showsLabel: true))
        .padding(.horizontal, Theme.Spacing.md).padding(.vertical, 6)
        .accessibilityIdentifier("devProjects.artifact.\(artifact.folder)")
    }

    private var sizeText: String {
        let size = UInt64(clamping: artifact.sizeBytes).formattedBytes
        return artifact.sizeIsLowerBound ? String(format: String(localized: "devprojects.atLeast"), size) : size
    }
}

/// What developer tools left behind. Never selectable: the user checks one and removes it in Finder.
private struct DevLeftoversSection: View {
    let leftovers: [DevLeftover]

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Text(String(localized: "devleftovers.title"))
                .font(Theme.Font.cardTitle)
                .accessibilityAddTraits(.isHeader)
            Text(String(localized: "devleftovers.explain"))
                .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
            VStack(spacing: 0) {
                ForEach(Array(leftovers.enumerated()), id: \.element.id) { index, item in
                    if index > 0 { Divider() }
                    row(item)
                }
            }
            .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
        }
        .padding(.top, Theme.Spacing.md)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("devProjects.leftovers")
    }

    private func row(_ item: DevLeftover) -> some View {
        HStack(alignment: .top, spacing: Theme.Spacing.sm) {
            Image(systemName: item.kind == .orphanedWorktree ? "arrow.triangle.branch" : "chevron.left.forwardslash.chevron.right")
                .foregroundStyle(Theme.textSecondary)
                .frame(width: 20)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(item.path.lastPathComponent).font(Theme.Font.cardTitle)
                Text(kindTitle(item.kind))
                    .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                Text(evidence(item))
                    .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    .lineLimit(2).truncationMode(.middle)
                    .textSelection(.enabled)
            }
            Spacer()
            Text(size(item)).monospacedDigit()
            DevProjectSafetyBadge(safety: .checkFirst)
            Button(String(localized: "devleftovers.reveal")) {
                NSWorkspace.shared.activateFileViewerSelecting([item.path])
            }
            .accessibilityIdentifier("devProjects.leftover.reveal.\(item.path.lastPathComponent)")
        }
        .padding(Theme.Spacing.sm)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("devProjects.leftover.\(item.path.lastPathComponent)")
    }

    private func kindTitle(_ kind: DevLeftover.Kind) -> String {
        switch kind {
        case .orphanedWorktree: return String(localized: "devleftovers.kind.orphanedWorktree")
        case .vsCodeWorkspace: return String(localized: "devleftovers.kind.vsCodeWorkspace")
        case .cursorWorkspace: return String(localized: "devleftovers.kind.cursorWorkspace")
        }
    }

    private func evidence(_ item: DevLeftover) -> String {
        let format = item.kind == .orphanedWorktree
            ? String(localized: "devleftovers.evidence.worktree") : String(localized: "devleftovers.evidence.editor")
        return String(format: format, item.evidencePath)
    }

    private func size(_ item: DevLeftover) -> String {
        let size = UInt64(clamping: item.sizeBytes).formattedBytes
        return item.sizeIsLowerBound ? String(format: String(localized: "devprojects.atLeast"), size) : size
    }
}

struct DevProjectSafetyBadge: View {
    let safety: ProjectArtifactSafety

    var body: some View {
        Text(String(localized: safety == .safe ? "devprojects.safe" : "devprojects.checkFirst"))
            .font(.system(size: 10, weight: .bold))
            .foregroundStyle(.white)
            .padding(.horizontal, 6).padding(.vertical, 2)
            .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(safety == .safe ? Theme.emerald : Theme.warning))
    }
}

/// The frozen, engine-admitted selection and the one confirmation. Each folder shows the engine's
/// size or why it stays, and whether it goes to the Trash. Cancel owns Escape; the button cleans
/// on an explicit click only, never on Return, as every cleanup confirmation does.
private struct DevProjectsReviewSheet: View {
    let review: DevProjectsViewModel.Review
    @Bindable var viewModel: DevProjectsViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            Text(String(localized: "devprojects.review.title")).font(Theme.Font.screenTitle)
            Text(String(format: String(localized: "devprojects.review.admitted"), review.movable.count,
                        review.items.count, review.movableBytes.formattedBytes))
                .accessibilityIdentifier("devProjects.review.total")
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                    ForEach(review.items) { item in
                        row(item)
                    }
                }
            }
            .frame(minHeight: 160, maxHeight: 320)
            Text(review.movable.isEmpty ? String(localized: "devprojects.review.none") : note)
                .font(Theme.Font.caption)
                .foregroundStyle(review.movable.isEmpty ? Theme.warning : .secondary)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("devProjects.review.note")
            HStack {
                // Folders deleted at once: the one line that can't be undone, as the other
                // confirmations put it beside the buttons.
                if review.mode != .trash, !review.movable.isEmpty {
                    Text(String(localized: "devprojects.review.deleteNote"))
                        .font(Theme.Font.body.weight(.semibold))
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("devProjects.review.irreversible")
                }
                Spacer(minLength: Theme.Spacing.md)
                Button(String(localized: "common.cancel"), role: .cancel, action: viewModel.cancelReview)
                    .buttonStyle(.bordered)
                    .controlSize(.large)
                    .fixedSize()
                    .keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("devProjects.review.cancel")
                ConfirmDestructiveButton(identifier: "devProjects.review.move", isDisabled: review.movable.isEmpty,
                                         action: { _ = viewModel.confirmMove() }) {
                    Text(String(format: String(localized: review.mode == .delete ? "devprojects.review.deleteCount"
                                                   : review.mode == .trash ? "devprojects.review.moveCount"
                                                   : "devprojects.review.cleanCount"), review.movable.count))
                }
            }
        }
        .padding(Theme.Spacing.xl)
        .frame(width: 600)
    }

    /// What the sizes mean, that each project makes its folders again, and that the Trash frees
    /// space only once it is emptied.
    private var note: String {
        var lines = [String(localized: "devprojects.review.sizeNote"), String(localized: "devprojects.review.rebuildNote")]
        if review.mode != .delete { lines.append(String(localized: "devprojects.review.trashNote")) }
        return lines.joined(separator: " ")
    }

    private func row(_ item: DevProjectsViewModel.ReviewItem) -> some View {
        HStack(alignment: .top) {
            VStack(alignment: .leading, spacing: 2) {
                Text(item.artifact.projectRoot.lastPathComponent + " › " + item.artifact.folder)
                Text(item.artifact.path.path).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    .lineLimit(1).truncationMode(.middle)
                if let refusal = item.refusal {
                    Text(Self.reason(refusal)).font(Theme.Font.caption).foregroundStyle(Theme.warning)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer()
            if item.candidateID != nil {
                VStack(alignment: .trailing, spacing: 2) {
                    Text(item.logicalSize.formattedBytes).monospacedDigit()
                    // Said where it differs from deleting at once: "Check first", or too large.
                    if !item.deletesAtOnce {
                        Text(String(localized: item.artifact.safety == .safe ? "devprojects.review.toTrash.large"
                                                                             : "devprojects.review.toTrash"))
                            .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    }
                }
            }
            DevProjectSafetyBadge(safety: item.artifact.safety)
        }
        .opacity(item.candidateID == nil ? 0.6 : 1)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("devProjects.review.item.\(item.artifact.folder)")
    }

    static func reason(_ refusal: FfiDevProjectRefusal) -> String {
        switch refusal {
        case .notAllowed: return String(localized: "devprojects.refusal.notAllowed")
        case .protected: return String(localized: "devprojects.refusal.protected")
        case .inUse: return String(localized: "devprojects.refusal.inUse")
        case .changed: return String(localized: "devprojects.refusal.changed")
        case .tooLarge: return String(localized: "devprojects.refusal.tooLarge")
        case .unverifiable: return String(localized: "devprojects.refusal.unverifiable")
        }
    }
}

/// Folders a cleanup could not safely put back. Nothing was deleted; each stays untouched in
/// a hidden folder next to its original place until the user moves it back.
private struct DevProjectsRecoveryNotice: View {
    @Bindable var viewModel: DevProjectsViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Label(String(localized: "devprojects.recovery.title"), systemImage: "exclamationmark.triangle.fill")
                .font(Theme.Font.cardTitle).foregroundStyle(Theme.warning)
            Text(String(localized: "devprojects.recovery.detail"))
                .font(Theme.Font.caption).fixedSize(horizontal: false, vertical: true)
            ForEach(viewModel.recoveries, id: \.id) { record in
                HStack(alignment: .top) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(String(format: String(localized: "devprojects.recovery.original"), record.originalPath))
                        Text(String(format: String(localized: "devprojects.recovery.kept"), record.recoveryPath))
                            .foregroundStyle(Theme.textSecondary)
                    }
                    .font(Theme.Font.caption).lineLimit(2).truncationMode(.middle).textSelection(.enabled)
                    Spacer()
                    Button(String(localized: "devprojects.recovery.show")) {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: record.recoveryPath)])
                    }
                    Button(String(localized: "devprojects.recovery.resolve")) {
                        Task { await viewModel.resolve(record) }
                    }
                }
                .accessibilityElement(children: .contain)
            }
        }
        .padding(Theme.Spacing.md)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.warning.opacity(0.12)))
        .accessibilityIdentifier("devProjects.recovery")
    }
}

#if DEBUG
/// Synthetic Dev Junk › Projects for UI tests and screenshots (`-uiTestDevProjectsFixture`): no
/// folder is read and nothing moves; the scan, the engine's admission and the cleanup answer in
/// memory. One Safe folder is too large to delete at once and one is "Check first", so the review
/// shows both ways.
enum DevProjectsFixture {
    static let argument = "-uiTestDevProjectsFixture"
    static var isActive: Bool { ProcessInfo.processInfo.arguments.contains(argument) }

    private static let root = URL(fileURLWithPath: "/Users/demo/Projects", isDirectory: true)

    private static func artifact(_ project: String, _ kind: DeletableArtifactKind, _ folder: String, _ bytes: Int64,
                                 _ safety: ProjectArtifactSafety) -> ProjectCacheArtifact {
        let projectRoot = root.appendingPathComponent(project, isDirectory: true)
        return ProjectCacheArtifact(kind: kind, folder: folder, path: projectRoot.appendingPathComponent(folder),
                                    projectRoot: projectRoot, sizeBytes: bytes, sizeIsLowerBound: false,
                                    lastModified: Date(timeIntervalSinceNow: -200 * 86_400), safety: safety,
                                    checkFirstReason: safety == .checkFirst ? .usedRecently : nil, reinstallCommand: nil)
    }

    static let groups: [ProjectGroup] = [
        ProjectGroup(displayName: "shop-web", rootPath: root.appendingPathComponent("shop-web"), inferredTypes: [.node],
                     artifacts: [artifact("shop-web", .nodeModules, "node_modules", 1_240_000_000, .safe),
                                 artifact("shop-web", .nextBuild, ".next", 310_000_000, .safe)]),
        ProjectGroup(displayName: "api-server", rootPath: root.appendingPathComponent("api-server"), inferredTypes: [.rust],
                     artifacts: [artifact("api-server", .target, "target", 18_400_000_000, .safe)]),
        ProjectGroup(displayName: "mobile-app", rootPath: root.appendingPathComponent("mobile-app"), inferredTypes: [.flutter],
                     artifacts: [artifact("mobile-app", .dartTool, ".dart_tool", 220_000_000, .checkFirst)]),
    ]

    @MainActor
    static func makeViewModel() -> DevProjectsViewModel {
        let sizes = Dictionary(groups.flatMap(\.artifacts).map { ($0.path.path.dropFirst(root.path.count + 1).description,
                                                                  UInt64($0.sizeBytes)) }) { first, _ in first }
        let engine = DevProjectsViewModel.Engine(
            review: { _, paths, _, _ in
                // `target` stands for a folder over the bound of deleting at once.
                FfiDevProjectReview(reviewId: "fixture-projects", entries: paths.map { path in
                    FfiDevProjectEntry(candidateId: "fixture|" + path, logicalSize: sizes[path] ?? 0, refusal: nil,
                                       deletesAtOnce: !path.hasSuffix("/target"))
                }, cleanupAvailable: true)
            },
            move: { _, _, deleteIDs, trashIDs, _ in
                let ids = deleteIDs + trashIDs
                let bytes = ids.compactMap { sizes[String($0.dropFirst("fixture|".count))] }.reduce(0, +)
                return FfiSystemJunkCleanupResult(
                    summary: FfiCleanupResult(filesDeleted: UInt64(ids.count), plannedFiles: UInt64(ids.count),
                                              isDryRun: false, bytesFreed: 0, logicalBytesRemoved: bytes,
                                              availableCapacityDelta: 0, availableCapacityMeasured: false,
                                              bytesReadyToReclaim: 0, mode: .permanentDelete, errors: [], durationSecs: 0.3),
                    terminal: .completed, failedFiles: 0, notAttemptedFiles: 0, failureReason: nil)
            },
            busyProjects: { _ in [] },
            recoveries: { [] },
            resolveRecovery: { _ in true })
        let model = DevProjectsViewModel(scanner: { grantID, options in
            grantID == "fixture-library" ? libraryResult(options: options) : DevProjectScanResult(root: root, groups: groups)
        }, engine: engine)
        model.scan(grantID: "fixture-content")
        return model
    }

    private static let libraryRoot = URL(fileURLWithPath: "/Users/demo/Library/Projects", isDirectory: true)

    /// The Library folder (`-uiTestFixtureFolders`): one project unused for 400 days, one for 120,
    /// one changed 10 days ago, and one someone is working in right now.
    static let libraryProjects: [(name: String, daysAgo: Int, inUse: Bool, bytes: Int64)] = [
        ("legacy-tool", 400, false, 2_600_000_000), ("prototype", 120, false, 900_000_000),
        ("notes-app", 10, false, 450_000_000), ("emerald-demo", 1, true, 3_100_000_000),
    ]

    /// As the scanner answers: in use is skipped and named; every other project comes with its
    /// last change, and the period is applied on screen.
    static func libraryResult(options: DevProjectScanner.Options) -> DevProjectScanResult {
        var result = DevProjectScanResult(root: libraryRoot)
        for project in libraryProjects {
            if project.inUse {
                result.skippedInUse += 1
                result.inUseProjects.append(project.name)
                continue
            }
            let projectRoot = libraryRoot.appendingPathComponent(project.name, isDirectory: true)
            let changed = Date(timeIntervalSinceNow: -Double(project.daysAgo) * 86_400)
            result.groups.append(ProjectGroup(
                displayName: project.name, rootPath: projectRoot, inferredTypes: [.node],
                artifacts: [ProjectCacheArtifact(
                    kind: .nodeModules, folder: "node_modules", path: projectRoot.appendingPathComponent("node_modules"),
                    projectRoot: projectRoot, sizeBytes: project.bytes, sizeIsLowerBound: false,
                    lastModified: changed, safety: .safe, checkFirstReason: nil, reinstallCommand: nil)],
                lastActivity: changed))
        }
        return result
    }
}
#endif
