import SwiftUI
import EmeraldRustFFI

// MARK: - DuplicatesView

/// Duplicate file finder and cleaner with group-based display,
/// auto-recommended "best" file per group, and batch deletion.
///
/// Flow: idle → scanning → loaded → cleaning → completed → error
struct DuplicatesView: View {

    // MARK: - State

    @StateObject private var viewModel: DuplicatesViewModel
    @State private var selectedGrantID: String?
    /// What the running cleanup was asked to clean, for its count-up.
    @State private var cleaningBytes: UInt64 = 0
    @State private var showsAppManaged = false
    @FocusState private var isReviewFocused: Bool
    @AccessibilityFocusState(for: .voiceOver) private var isReviewAccessibilityFocused: Bool
    @Environment(AppState.self) private var appState
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    init() {
        _viewModel = StateObject(wrappedValue: DuplicatesViewModel.makeDefault())
    }

    init(viewModel: DuplicatesViewModel) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var flowState: DuplicatesViewModel.FlowState { viewModel.flowState }

    private var announcementPhase: ScanAnnouncementPhase {
        switch flowState {
        case .idle: return .idle
        case .scanning: return .scanning
        case .loaded:
            return .finished(scanResult.map {
                String(format: String(localized: "a11y.scan.summary"), Int($0.totalGroups), $0.totalWastedSpace.formattedBytes)
            })
        case .cleaning: return .cleaning
        case .completed: return .cleaned
        case .error: return .failed
        }
    }
    private var scanResult: FfiDuplicateScanResult? { viewModel.scanResult }
    private var selectedCandidateIds: Set<String> { viewModel.selectedCandidateIds }
    private var expandedGroups: Set<Int> { viewModel.expandedGroups }
    private var sortOrder: DuplicatesViewModel.SortOrder { viewModel.sortOrder }
    private var minSizeMB: Double { viewModel.minSizeMB }
    private var grantedFolders: [FolderAccessGrant] {
        appState.folderChoices(for: .duplicates, selected: selectedGrantID)
    }
    private var selectedFolderGrant: FolderAccessGrant? {
        if let selectedGrantID,
           let selected = grantedFolders.first(where: { $0.id == selectedGrantID }) {
            return selected
        }
        // The home folder when allowed, else the user's own folders first, as Purge; a Library
        // is chosen only on purpose.
        return appState.defaultFolder(for: .duplicates) ?? appState.personalFolderGrant()
    }

    private var usesFixtureFolder: Bool {
#if DEBUG
        viewModel.isUITestFixtureReady
#else
        false
#endif
    }

    private var selectedFolderName: String? {
        usesFixtureFolder ? "Selected Test Folder" : selectedFolderGrant?.displayName
    }

    private var selectedFolderAccessState: AccessState {
        if usesFixtureFolder { return .granted }
        return selectedFolderGrant?.state ?? appState.folderAccessState
    }

    private var canScanSelectedFolder: Bool {
        usesFixtureFolder || selectedFolderGrant != nil
    }

    // MARK: - Body

    var body: some View {
        Group {
            if case .idle = flowState {
                idleView
            } else {
                VStack(spacing: 0) {
                    ScrollView {
                        VStack(spacing: Theme.Spacing.xl) {
                            headerSection
                            flowContent
                        }
                        .padding(Theme.Spacing.xl)
                    }
                    bottomBar
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
#if DEBUG
        .overlay(alignment: .topLeading) {
            if viewModel.isUITestFixtureReady {
                Color.clear
                    .frame(width: 1, height: 1)
                    .accessibilityElement()
                    .accessibilityIdentifier("task4-duplicates-fixture-ready")
                    .accessibilityLabel("fixture-ready")
            }
        }
#endif
        .sheet(item: Binding(get: { viewModel.confirmation }, set: { value in
            if value == nil, let id = viewModel.confirmation?.id { viewModel.cancelConfirmation(id: id) }
        }), onDismiss: {
            if viewModel.canClean {
                isReviewFocused = true
                isReviewAccessibilityFocused = true
            }
        }) { confirmation in
            DuplicatePreviewSheet(
                files: confirmation.items.map { SelectedDuplicateFile(candidateId: $0.id,
                    displayName: $0.name, locationLabel: $0.location, size: $0.bytes) },
                totalBytes: confirmation.logicalBytes ?? 0,
                actionTitle: viewModel.deletionModeTitle,
                mode: viewModel.deletionMode,
                actionIcon: "trash.fill",
                warning: "\(viewModel.deletionModeWarning) \(viewModel.selectedCapacityDisclosure)",
                onCancel: { viewModel.cancelConfirmation(id: confirmation.id) },
                onConfirm: {
                    cleaningBytes = confirmation.logicalBytes ?? 0
                    Task { await viewModel.executeCleanup(confirmationID: confirmation.id) }
                }
            )
            .frame(width: 640, height: min(560, max(320, 236 + CGFloat(confirmation.items.count) * 48)))
            .onDisappear { viewModel.cancelConfirmation(id: confirmation.id) }
        }
        .onChange(of: appState.folderAccessGrants) { old, new in
            guard let id = viewModel.reviewGrantID,
                  FolderAccessGrant.reviewAccessChanged(id: id, from: old, to: new) else { return }
            viewModel.invalidateAccess()
        }
        .onChange(of: appState.folderAccessReplacementRevision) { _, _ in
            if viewModel.reviewGrantID != nil { viewModel.invalidateAccess() }
        }
        .onChange(of: selectedGrantID) { _, _ in
            if let id = viewModel.reviewGrantID, id != selectedFolderGrant?.id { viewModel.invalidateAccess() }
        }
        .environment(\.scannedFolderID, selectedFolderGrant?.id)
        .announcesScan(announcementPhase, tool: String(localized: "duplicates.title"))
        .onAppear { viewModel.onOverviewReport = { [weak appState] in appState?.updateOverview(.duplicates, with: $0) } }
        .task(id: appState.duplicatesHandoff) {
            // Arrived from Large Files: scan the same folder from the same size up.
            // Keyed by the handoff because this screen stays mounted between visits.
            guard let handoff = appState.duplicatesHandoff else { return }
            appState.duplicatesHandoff = nil
            guard grantedFolders.contains(where: { $0.id == handoff.grantID }) else { return }
            selectedGrantID = handoff.grantID
            viewModel.minSizeMB = handoff.minSizeMB
            await viewModel.startScan(grantID: handoff.grantID)
        }
        .task(id: appState.scanHandoff) {
            // From the Overview: scan the folder its figure came from, at the current size.
            // Without a saved folder nothing scans and no picker opens.
            guard let handoff = appState.scanHandoff, handoff.tool == .duplicates else { return }
            appState.scanHandoff = nil
            if let id = handoff.grantID, grantedFolders.contains(where: { $0.id == id }) { selectedGrantID = id }
            if let grant = selectedFolderGrant { await viewModel.startScan(grantID: grant.id) }
        }
        .onDisappear {
            if let id = viewModel.confirmation?.id { viewModel.cancelConfirmation(id: id) }
            viewModel.restartFlow()
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        ScreenHeader(icon: SidebarSection.duplicates.icon, tint: Theme.Tile.files,
                     title: String(localized: "duplicates.title"),
                     subtitle: String(localized: "duplicates.workspace.subtitle")) {
            if let result = viewModel.scanResult {
                ExportButton(
                    filenameStem: "duplicates",
                    isEmpty: result.groups.isEmpty,
                    makeTable: { viewModel.exportTable() }
                )
            }
        }
        .padding(.top, Theme.Spacing.sm)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("duplicates.results.heading")
    }

    // MARK: - Flow Content

    @ViewBuilder
    private var flowContent: some View {
        switch flowState {
        case .idle:
            EmptyView()
        case .scanning:
            scanningView
        case .loaded:
            loadedView
        case .cleaning:
            cleaningView
        case .completed:
            completedView
        case .error:
            errorView
        }
    }

    // MARK: - Idle View

    private var idleView: some View {
        WorkspacePreflightView(
            configuration: viewModel.preflightConfiguration(
                accessState: selectedFolderAccessState,
                selectedFolderName: selectedFolderName
            ),
            tint: Theme.files,
            tile: Theme.Tile.files,
            supplementaryContent: {
                scanSettingsPanel
            }
        ) {
            CircularScanButton(
                title: String(localized: canScanSelectedFolder ? "common.scan" : "folderAccess.choose"),
                tint: Theme.files
            ) {
                Task { await scanSelectedFolder() }
            }
        }
    }

    private var scanSettingsPanel: some View {
        HStack(spacing: Theme.Spacing.xl) {
            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                Text(String(
                    localized: "duplicates.workspace.settings.title",
                    defaultValue: "Scan settings"
                ))
                    .font(Theme.Font.cardTitle)
                Text(String(
                    localized: "duplicates.workspace.settings.detail",
                    defaultValue: "Choose a saved folder and skip files below the size you set."
                ))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                if let grant = selectedFolderGrant, appState.isInLibrary(grant) {
                    Label(String(localized: "duplicates.library.notice"), systemImage: "info.circle")
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                        .accessibilityIdentifier("duplicates.library.notice")
                }
            }

            Spacer(minLength: Theme.Spacing.lg)

            VStack(alignment: .trailing, spacing: Theme.Spacing.md) {
                folderSelectionControls

                HStack {
                    Text(String(localized: "duplicates.minSize"))
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                    Text(viewModel.minimumSizeDisplayValue)
                        .font(.subheadline.bold())
                        .monospacedDigit()
                        .accessibilityIdentifier("duplicates.minimumSize.value")
                }

                StopSlider(stops: DuplicatesViewModel.minimumSizeStops, value: $viewModel.minSizeMB) { _ in
                    viewModel.minimumSizeDisplayValue
                }
                    .frame(width: 280)
                    .tint(Theme.files)
                    .accessibilityIdentifier("duplicates.minimumSize")
            }
        }
        .padding(Theme.Spacing.xl)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.lg, style: .continuous)
                .fill(Theme.surfaceSecondary)
        )
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.lg, style: .continuous)
                .strokeBorder(Theme.divider, lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("duplicates.scanSettings")
    }

    @ViewBuilder
    private var folderSelectionControls: some View {
        if usesFixtureFolder {
            Label("Selected Test Folder", systemImage: "folder.fill")
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
        } else if grantedFolders.isEmpty {
            Label(String(localized: "folderAccess.none"), systemImage: "folder.badge.questionmark")
                .foregroundStyle(.secondary)
            Button {
                Task { await addSelectedFolder() }
            } label: {
                Label(String(localized: "folderAccess.add"), systemImage: "folder.badge.plus")
            }
            .buttonStyle(.borderless)
        } else {
            FolderChoiceMenu(
                choices: grantedFolders, homeID: appState.homeGrant()?.id,
                selection: Binding(get: { selectedFolderGrant?.id ?? "" }, set: { newID in
                    // Another folder is scanned at once.
                    let changed = newID != selectedFolderGrant?.id
                    selectedGrantID = newID
                    if changed { Task { await scanSelectedFolder() } }
                }),
                label: appState.folderAccessLabel(for:),
                onAdd: { Task { await addSelectedFolder() } }
            )
            .accessibilityIdentifier("duplicates.folderMenu")
        }
    }

    // MARK: - Scanning View

    private var scanningView: some View {
        ScrollView {
            StateCard(
                title: String(localized: "duplicates.scanning.title"),
                detail: String(localized: "duplicates.scanning.detail"),
                secondary: StateCardAction(title: String(localized: "Cancel"), identifier: "duplicates.scan.cancel",
                                           isCancel: true) { viewModel.cancelScan() }
            ) {
                ScanHero(color: Theme.emerald, size: 148) {
                    ProgressRing(progress: nil, lineWidth: 8, size: 80, color: Theme.accent)
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("duplicates.scanning")
    }

    // MARK: - Loaded View

    private var loadedView: some View {
        VStack(spacing: 0) {
            if let result = scanResult {
                if result.groups.isEmpty {
                    emptyResultView
                } else {
                    summaryBar(result: result)
                    Divider()
                    toolbar
                    Divider()
                    groupList(result: result)
                }
            }
        }
        .overlay(alignment: .topLeading) {
            VStack(spacing: 0) {
                Color.clear
                    .frame(width: 1, height: 1)
                    .accessibilityElement()
                    .accessibilityIdentifier("task4-duplicates-selection")
                    .accessibilityLabel(String(selectedCandidateIds.count))
                if scanResult?.groups.contains(where: { $0.candidates.contains(where: \.isKeeper) }) == true {
                    Color.clear
                        .frame(width: 1, height: 1)
                        .accessibilityElement()
                        .accessibilityIdentifier("task4-duplicates-visible-keeper")
                        .accessibilityLabel("keeper-visible")
                }
            }
        }
    }

    // MARK: - Empty Result

    /// Nothing to move: calm, with the reason in grey and scanning again as an optional step.
    private var emptyResultView: some View {
        VStack(spacing: 0) {
            ResultSummary(
                tone: .calm,
                conclusion: String(localized: "duplicates.empty.title"),
                note: notCheckedNote(viewModel.emptyResultMessage) + "\n" + String(localized: "scanNote.mediaLibraries"),
                nextStep: String(localized: "result.nothingToDo"),
                identifier: "duplicates.empty"
            ) { EmptyView() }
            .padding(Theme.Spacing.lg)
        }
    }

    // MARK: - Summary Bar

    /// What the scan found, in one line; the one thing to do is choosing copies below. How the
    /// groups work, the counts and the capacity reading are under Details.
    private func summaryBar(result: FfiDuplicateScanResult) -> some View {
        let movable = viewModel.movableBytes
        return ResultSummary(
            tone: .neutral,
            // Only copies that can be moved count; files an app uses are shown, never offered.
            conclusion: movable > 0
                ? String(format: String(localized: "duplicates.result.found"), DuplicatesView.formatBytes(movable))
                : String(localized: "duplicates.result.noneMovable"),
            // What was compared is part of the answer: "none" at 1 GB is not "none".
            note: notCheckedNote(viewModel.comparedCriterion),
            nextStep: String(localized: movable > 0 ? "result.chooseBelow" : "result.nothingToDo"),
            identifier: "duplicates.results.primaryMetric"
        ) {
            if result.groups.contains(where: DuplicatesViewModel.isAppManagedOnly) {
                ResultDetailLine(text: String(localized: "duplicates.appManaged.note"))
            }
            ResultDetailLine(text: String(localized: "duplicates.results.detail"))
            ResultDetailLine(text: String(localized: "scanNote.mediaLibraries"))
            ResultDetailLine(text: String(localized: "duplicates.apfsNote"))
            HStack(spacing: Theme.Spacing.md) {
                summaryPill(icon: "doc.on.doc.fill", value: "\(result.totalGroups)",
                            label: String(localized: "duplicates.summary.groups"))
                summaryPill(icon: "doc.fill", value: "\(totalFileCount(result))",
                            label: String(localized: "duplicates.summary.files"))
                summaryPill(icon: "clock.fill", value: "\(result.scanDurationMs)ms",
                            label: String(localized: "duplicates.summary.scanTime"))
            }
            capacityStatus(result: result)
        }
        .padding(.horizontal, Theme.Spacing.lg)
        .padding(.vertical, Theme.Spacing.sm)
    }

    @ViewBuilder
    private func capacityStatus(result: FfiDuplicateScanResult) -> some View {
        if let capacity = result.totalReclaimableCapacity {
            Label(
                String(format: String(localized: "duplicates.capacity.upTo"), DuplicatesView.formatBytes(capacity)),
                systemImage: "externaldrive.fill.badge.checkmark"
            )
            .foregroundStyle(Theme.success)
        } else {
            Label(
                String(localized: "duplicates.summary.capacityAfterCleanup"),
                systemImage: "externaldrive.badge.questionmark"
            )
            .foregroundStyle(.secondary)
        }
    }

    // MARK: - Toolbar

    /// Purge's header: what the list holds, Select All (the copies that may move) and the sort.
    private var toolbar: some View {
        let movable = viewModel.selectableCandidateIds
        return ResultHeader(
            tool: "duplicates", count: movable.count, bytes: viewModel.movableBytes,
            selectAll: SafeFirstSelectAll(entries: movable.sorted().map {
                .init(key: $0, isSafe: true, isSelected: viewModel.selectedCandidateIds.contains($0), bytes: 0)
            }, filter: .all),
            onSelect: { viewModel.selectedCandidateIds = $0.applied(to: viewModel.selectedCandidateIds) },
            sortOptions: DuplicatesViewModel.SortOrder.allCases.map { ResultSortOption(id: $0.rawValue, title: $0.displayName) },
            selectedSort: Binding(rawValue: $viewModel.sortOrder)
        )
        .padding(.horizontal)
        .padding(.vertical, 8)
    }

    // MARK: - Group List

    private func groupList(result: FfiDuplicateScanResult) -> some View {
        // No ScrollView of its own: inside the screen's ScrollView a nested one got unlimited
        // height and built every group; the outer one keeps this stack lazy.
        VStack(spacing: 0) {
            LazyVStack(spacing: 8) {
                ForEach(Array(sortedGroups(result.groups.filter { !DuplicatesViewModel.isAppManagedOnly($0) }).enumerated()),
                        id: \.offset) { index, group in
                    DuplicateGroupCard(
                        group: group,
                        index: index,
                        isExpanded: expandedGroups.contains(index),
                        selectedCandidateIds: $viewModel.selectedCandidateIds,
                        onToggleExpand: {
                            withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                                viewModel.toggleGroupExpansion(index)
                            }
                        },
                        onKeep: { id in Task { await viewModel.chooseKeeper(candidateID: id) } }
                    )
                }
                appManagedSection(result.groups.filter(DuplicatesViewModel.isAppManagedOnly))
            }
            .padding()
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("duplicates.results.list")
    }

    /// Groups made only of files an app uses, folded: shown so nothing is hidden, never selectable.
    @ViewBuilder
    private func appManagedSection(_ groups: [FfiDuplicateGroup]) -> some View {
        if !groups.isEmpty {
            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                Button { showsAppManaged.toggle() } label: {
                    HStack(spacing: Theme.Spacing.xs) {
                        Image(systemName: showsAppManaged ? "chevron.down" : "chevron.right")
                            .font(.system(size: 10, weight: .semibold))
                            .accessibilityHidden(true)
                        Text(String(format: String(localized: "duplicates.appManaged.title"), groups.count))
                            .font(Theme.Font.body)
                    }
                    .foregroundStyle(Theme.textSecondary)
                }
                .buttonStyle(.borderless)
                .accessibilityHint(Text(String(localized: showsAppManaged ? "common.a11y.collapse" : "common.a11y.expand")))
                .accessibilityIdentifier("duplicates.appManaged.toggle")
                if showsAppManaged {
                    ForEach(Array(groups.enumerated()), id: \.offset) { offset, group in
                        DuplicateGroupCard(
                            group: group,
                            index: 10_000 + offset,
                            isExpanded: true,
                            selectedCandidateIds: $viewModel.selectedCandidateIds,
                            onToggleExpand: {},
                            onKeep: { _ in }
                        )
                    }
                }
            }
            .padding(.top, Theme.Spacing.sm)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("duplicates.appManaged")
        }
    }

    // MARK: - Action Bar

    private func actionBar(result: FfiDuplicateScanResult) -> some View {
        resultBar(
            status: selectedCandidateIds.isEmpty
                ? String(localized: "duplicates.results.noneSelected")
                : String(format: String(localized: "duplicates.results.selectedLogical"),
                         Int64(selectedCandidateIds.count),
                         DuplicatesView.formatBytes(viewModel.selectedLogicalBytesTotal)),
            statusIsActive: !selectedCandidateIds.isEmpty,
            primary: ResultAction(
                title: String(format: String(localized: "duplicates.results.reviewTrash"),
                              Int64(selectedCandidateIds.count)),
                icon: "trash.fill",
                identifier: "task4-duplicates-review-trash",
                isDisabled: !viewModel.canClean,
                bytes: viewModel.selectedLogicalBytesTotal
            ) { viewModel.requestClean() },
            identifier: "duplicates.results.actionBar"
        )
    }

    // MARK: - Cleaning View

    private var cleaningView: some View {
        CleaningProgressView(plannedBytes: cleaningBytes, fraction: nil,
                             status: String(localized: "duplicates.cleaning.detail"))
    }

    // MARK: - Completed View

    private var completedView: some View {
        VStack(spacing: 0) {
            ScrollView {
                if let result = viewModel.cleanupResult {
                    CleanupResultView(summary: CleanSummary(result), accentColor: Theme.files)
                        .padding()
                        .padding()
                }
            }
        }
        .accessibilityElement(children: .contain)
        .overlay(alignment: .topLeading) {
            VStack(spacing: 0) {
                Text(verbatim: "Duplicate cleanup completed")
                    .frame(width: 1, height: 1)
                    .foregroundStyle(.clear)
                    .accessibilityIdentifier("task4-duplicates-completed")
                    .accessibilityLabel(Text(verbatim: "Duplicate cleanup completed"))

                Text(verbatim: "files=\(viewModel.cleanupResult?.filesDeleted ?? 0);mode=trash")
                    .frame(width: 1, height: 1)
                    .foregroundStyle(.clear)
                    .accessibilityIdentifier("task4-duplicates-completed-contract")
                    .accessibilityLabel(Text(verbatim: "files=\(viewModel.cleanupResult?.filesDeleted ?? 0);mode=trash"))
                    .accessibilityValue(Text(verbatim: "files=\(viewModel.cleanupResult?.filesDeleted ?? 0);mode=trash"))
            }
        }
    }

    // MARK: - Error View

    /// A scan that did not finish changed nothing: a plain conclusion, the reason, and the
    /// way back to the setup screen.
    private var errorView: some View {
        VStack(spacing: 0) {
            if case .error(let message) = flowState {
                ResultSummary(
                    tone: .neutral,
                    conclusion: String(localized: "result.scanFailed.title"),
                    note: message,
                    identifier: "duplicates.error"
                ) { EmptyView() }
                .padding(Theme.Spacing.lg)
            }
        }
    }

    /// The result bar, under the scroll view at the window's bottom as in every tool.
    @ViewBuilder private var bottomBar: some View {
        switch flowState {
        case .loaded:
            if let result = scanResult {
                if result.groups.isEmpty {
                    resultBar(status: String(localized: "result.nothingToDo"))
                } else {
                    actionBar(result: result)
                }
            }
        case .completed:
            resultBar(status: viewModel.cleanupResult.map { CleanSummary($0).completionTitle }
                ?? String(localized: "scanFlow.status.done"))
        case .error:
            resultBar(status: String(localized: "result.scanFailed.title"))
        case .idle, .scanning, .cleaning:
            EmptyView()
        }
    }

    /// The bar under every Duplicates result: the same scan once more, or back to the setup
    /// screen with the folder and size kept; the screen's one primary action, if any.
    private func resultBar(status: String, statusIsActive: Bool = false, primary: ResultAction? = nil,
                           identifier: String? = nil) -> some View {
        ResultBar(tool: "duplicates", status: status, statusIsActive: statusIsActive,
                  sameSettings: { Task { await scanSelectedFolder() } },
                  changeSettings: viewModel.restartFlow,
                  isRescanDisabled: appState.isFolderPickerPresented,
                  primary: primary,
                  primaryFocus: $isReviewFocused,
                  primaryAccessibilityFocus: $isReviewAccessibilityFocused,
                  identifier: identifier)
    }

    /// Files the scan could not read are said in grey, never as a failure.
    private func notCheckedNote(_ note: String) -> String {
        guard (viewModel.scanResult?.notCheckedCount ?? 0) > 0 else { return note }
        return note + "\n" + String(localized: "result.note.someUnchecked")
    }

    // MARK: - Subview Helpers

    private func summaryPill(icon: String, value: String, label: String) -> some View {
        SummaryPill(label: label, value: value, icon: icon)
    }

    // MARK: - Computed Properties

    private func totalFileCount(_ result: FfiDuplicateScanResult) -> UInt64 {
        result.groups.reduce(0) { $0 + $1.fileCount }
    }

    private func sortedGroups(_ groups: [FfiDuplicateGroup]) -> [FfiDuplicateGroup] {
        switch sortOrder {
        case .size:
            return groups.sorted { $0.fileSize * $0.fileCount > $1.fileSize * $1.fileCount }
        case .count:
            return groups.sorted { $0.fileCount > $1.fileCount }
        case .name:
            return groups.sorted {
                ($0.candidates.first(where: \.isKeeper)?.displayName ?? "")
                    .localizedCompare($1.candidates.first(where: \.isKeeper)?.displayName ?? "") == .orderedAscending
            }
        }
    }

    private func scanSelectedFolder() async {
#if DEBUG
        if viewModel.isUITestFixtureReady {
            await viewModel.startScan(grantID: "fixture-folder-grant")
            return
        }
#endif
        if let grant = selectedFolderGrant {
            await viewModel.startScan(grantID: grant.id)
            return
        }
        switch await appState.requestFolderAccess() {
        case .granted(let grant):
            selectedGrantID = grant.id
            await viewModel.startScan(grantID: grant.id)
        case .cancelled:
            break
        case .failed(let state):
            viewModel.presentAccessFailure(state)
        }
    }

    private func addSelectedFolder() async {
        switch await appState.requestFolderAccess() {
        case .granted(let grant):
            selectedGrantID = grant.id
            await scanSelectedFolder()
        case .cancelled:
            break
        case .failed(let state):
            viewModel.presentAccessFailure(state)
        }
    }

    // MARK: - Static Helpers

    static func formatBytes(_ bytes: UInt64) -> String {
        bytes.formattedBytes
    }

    static func fileName(for path: String) -> String {
        (path as NSString).lastPathComponent
    }

    static func fileIcon(for path: String) -> String {
        FileIconMapper.icon(for: path)
    }
}

// `DuplicateGroupCard`, `DuplicateFileRow`, `DuplicatePreviewSheet`,
// and `SelectedDuplicateFile` live in sibling files in this same group:
//
// - DuplicateGroupCard.swift     — group card with expand/collapse + per-row select
// - DuplicateFileRow.swift       — one file inside a group (best vs duplicate)
// - DuplicatePreviewSheet.swift  — pre-delete review sheet + the SelectedDuplicateFile model
