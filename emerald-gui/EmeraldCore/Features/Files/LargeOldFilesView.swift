import SwiftUI
import EmeraldRustFFI

// MARK: - LargeOldFilesView

/// Large & Old Files management screen with flexible size/age filtering and batch deletion.
///
/// Provides three scan modes:
/// - **Large**: Find files exceeding a minimum size threshold
/// - **Old**: Find files not accessed within the specified number of days
/// - **Both**: Combined criteria requiring files to be both large and old
///
/// Users can adjust thresholds via sliders, sort results by various criteria,
/// search by name, and delete the reviewed subset through the core-owned preview.
struct LargeOldFilesView: View {

    // MARK: - State

    @StateObject private var viewModel: LargeOldFilesViewModel
    @State private var selectedGrantID: String?
    /// What the running cleanup was asked to clean, for its count-up.
    @State private var cleaningBytes: UInt64 = 0
    @State private var showsAppManaged = false
    @Environment(AppState.self) private var appState

    init(viewModel: LargeOldFilesViewModel? = nil) {
        #if DEBUG
        let resolved = viewModel ?? LargeOldFilesViewModel.realIntegrationDefault(arguments: ProcessInfo.processInfo.arguments)
        #else
        let resolved = viewModel ?? LargeOldFilesViewModel()
        #endif
        _viewModel = StateObject(wrappedValue: resolved)
    }

    // Read-only projections so the existing body code reads as if it
    // were still working off `@State` — keeps the diff narrow.
    private var flowState: LargeOldFilesViewModel.FlowState { viewModel.flowState }
    private var scanResult: FfiLargeFileScanResult? { viewModel.scanResult }
    private var filterMode: LargeOldFilesViewModel.FilterMode { viewModel.filterMode }
    private var sortMode: LargeOldFilesViewModel.SortMode { viewModel.sortMode }
    private var searchText: String { viewModel.searchText }
    private var minSizeMb: Double { viewModel.minSizeMb }
    private var minAgeDays: Double { viewModel.minAgeDays }
    private var selectedFiles: Set<String> { viewModel.selectedFiles }
    private var grantedFolders: [FolderAccessGrant] {
        appState.folderChoices(for: .largeOldFiles, selected: selectedGrantID)
    }
    private var selectedFolderGrant: FolderAccessGrant? {
        if let selectedGrantID,
           let selected = grantedFolders.first(where: { $0.id == selectedGrantID }) {
            return selected
        }
        return grantedFolders.first
    }

    private var announcementPhase: ScanAnnouncementPhase {
        if viewModel.isCleaning { return .cleaning }
        switch flowState {
        case .idle: return .idle
        case .scanning: return .scanning
        case .loaded:
            return .finished(viewModel.scanResult.map {
                String(format: String(localized: "a11y.scan.summary"), $0.files.count, $0.totalSize.formattedBytes)
            })
        case .error: return .failed
        }
    }

    // MARK: - Body

    var body: some View {
        Group {
            if case .idle = flowState {
                idleView
            } else if case .loaded = flowState {
                // Not in a ScrollView: nested in one, the file list got unlimited height and
                // built every row (966 rows took 70 s and 1.2 GB). The list scrolls itself.
                VStack(spacing: 0) {
                    VStack(spacing: Theme.Spacing.xl) {
                        headerSection
                        loadedView
                    }
                    .padding(Theme.Spacing.xl)
                    selectionBar
                }
            } else if case .error(let message) = flowState {
                VStack(spacing: 0) {
                    ScrollView {
                        VStack(spacing: Theme.Spacing.xl) {
                            headerSection
                            errorView(message)
                        }
                        .padding(Theme.Spacing.xl)
                    }
                    resultBar(status: String(localized: "result.scanFailed.title"))
                }
            } else {
                ScrollView {
                    VStack(spacing: Theme.Spacing.xl) {
                        headerSection
                        flowContent
                    }
                    .padding(Theme.Spacing.xl)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .disabled(viewModel.isCleaning)
        .overlay {
            if viewModel.isCleaning {
                CleaningProgressView(plannedBytes: cleaningBytes, fraction: nil)
                    .background(Theme.surfacePrimary)
            }
        }
        .sheet(isPresented: $viewModel.showCleanupResult) {
            if let result = viewModel.cleanupResult {
                VStack(spacing: 0) {
                    ScrollView {
                        CleanupResultView(summary: CleanSummary(result), accentColor: Theme.files)
                            .padding(Theme.Spacing.xl)
                    }
                    ResultBar(
                        tool: "largeOldFiles.completed",
                        status: CleanSummary(result).completionTitle,
                        sameSettings: {
                            viewModel.showCleanupResult = false
                            Task { await viewModel.applyCriteriaAndRescan() }
                        },
                        changeSettings: {
                            viewModel.showCleanupResult = false
                            viewModel.invalidateReview()
                        },
                        primary: ResultAction(title: String(localized: "common.done"),
                                              identifier: "largeOldFiles.completed.done") {
                            viewModel.showCleanupResult = false
                        }
                    )
                }
                .frame(minWidth: 620, minHeight: 460)
            }
        }
        .sheet(item: Binding(get: { viewModel.confirmation }, set: { value in
            if value == nil, let id = viewModel.confirmation?.id { viewModel.cancelConfirmation(id: id) }
        })) { confirmation in
            SystemJunkConfirmationSheet(confirmation: confirmation,
                onCancel: { viewModel.cancelConfirmation(id: confirmation.id) },
                onConfirm: {
                    cleaningBytes = confirmation.logicalBytes ?? 0
                    Task { await viewModel.executeDeletion(confirmationID: confirmation.id) }
                })
        }
        .onChange(of: appState.folderAccessGrants) { old, new in
            guard let id = viewModel.reviewGrantID,
                  FolderAccessGrant.reviewAccessChanged(id: id, from: old, to: new) else { return }
            viewModel.presentAccessFailure(.notRequested)
        }
        .onChange(of: appState.folderAccessReplacementRevision) { _, _ in
            if viewModel.reviewGrantID != nil { viewModel.presentAccessFailure(.notRequested) }
        }
        .onChange(of: selectedGrantID) { _, _ in
            if let id = viewModel.reviewGrantID, id != selectedFolderGrant?.id { viewModel.invalidateReview() }
        }
        .environment(\.scannedFolderID, selectedFolderGrant?.id)
        .announcesScan(announcementPhase, tool: String(localized: "largeOldFiles.title"))
        .onAppear { viewModel.onOverviewReport = { [weak appState] in appState?.updateOverview(.largeFiles, with: $0) } }
        .task(id: appState.scanHandoff) {
            // From the Overview: scan the folder its figure came from. Keyed because this screen
            // stays mounted. Without a saved folder nothing scans and no picker opens.
            guard let handoff = appState.scanHandoff, handoff.tool == .largeOldFiles else { return }
            appState.scanHandoff = nil
            if let id = handoff.grantID, grantedFolders.contains(where: { $0.id == id }) { selectedGrantID = id }
            if let grant = selectedFolderGrant { await viewModel.performScan(grantID: grant.id) }
        }
        .onDisappear { viewModel.invalidateReview() }
        #if DEBUG
        .task { await viewModel.prepareFixtureIfNeeded() }
        #endif
    }

    // MARK: - Header

    private var headerSection: some View {
        ScreenHeader(icon: SidebarSection.largeOldFiles.icon, tint: Theme.Tile.files,
                     title: String(localized: "largeOldFiles.title"),
                     subtitle: String(localized: "largeOldFiles.subtitle"))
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
        case .error(let message):
            errorView(message)
        }
    }

    // MARK: - Idle View

    private var idleView: some View {
        IdleHero(
            icon: "doc.richtext.fill",
            tint: Theme.files,
            tile: Theme.Tile.files,
            title: String(localized: "largeOldFiles.title"),
            subtitle: String(localized: "largeOldFiles.subtitle")
        ) {
            CircularScanButton(
                title: String(localized: grantedFolders.isEmpty ? "folderAccess.choose" : "common.scan"),
                tint: Theme.files
            ) {
                Task { await scanSelectedFolder() }
            }
            .disabled(!viewModel.canEditCriteria || viewModel.criteriaValidationMessage != nil)
        } extra: {
            idleExtraContent
        }
    }

    private var idleExtraContent: some View {
        VStack(spacing: Theme.Spacing.md) {
            folderSelectionControls
            Divider()
            // Info rows
            VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                infoRow(
                    icon: "externaldrive.fill",
                    color: Theme.speed,
                    title: String(localized: "largeOldFiles.info.large.title"),
                    description: String(localized: "largeOldFiles.info.large.desc")
                )
                infoRow(
                    icon: "clock.fill",
                    color: Theme.info,
                    title: String(localized: "largeOldFiles.info.old.title"),
                    description: String(localized: "largeOldFiles.info.old.desc")
                )
                infoRow(
                    icon: "doc.richtext.fill",
                    color: Theme.applications,
                    title: String(localized: "largeOldFiles.info.combined.title"),
                    description: String(localized: "largeOldFiles.info.combined.desc")
                )
            }

            // Filter controls
            idleFilterControls
        }
        .padding(Theme.Spacing.lg)
        .frame(maxWidth: 500, alignment: .leading)
        .glassCard(glow: Theme.files)
    }

    @ViewBuilder
    private var folderSelectionControls: some View {
        if grantedFolders.isEmpty {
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
            .accessibilityIdentifier("largeOldFiles.folderMenu")
        }
    }

    private var idleFilterControls: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            HStack(spacing: Theme.Spacing.sm) {
                sizeMenu
                ageMenu
            }
            criteriaNotice
        }
        .disabled(!viewModel.canEditCriteria)
    }

    /// Purge's size menu. Picking one rescans a shown result straight away.
    private var sizeMenu: some View {
        Picker(String(localized: "largeFiles.size.a11y"), selection: Binding(
            get: { viewModel.sizeOption ?? .mb100 },
            set: { viewModel.selectSize($0); rescanShownResult() }
        )) {
            ForEach(LargeFileSizeOption.allCases) { Text($0.label).tag($0) }
        }
        .pickerStyle(.menu)
        .labelsHidden()
        .fixedSize()
        .accessibilityIdentifier("largeOldFiles.sizeFilter")
    }

    private var ageMenu: some View {
        Picker(String(localized: "largeFiles.age.a11y"), selection: Binding(
            get: { viewModel.ageOption ?? .year1 },
            set: { viewModel.selectAge($0); rescanShownResult() }
        )) {
            ForEach(LargeFileAgeOption.allCases) { Text($0.label).tag($0) }
        }
        .pickerStyle(.menu)
        .labelsHidden()
        .fixedSize()
        .accessibilityIdentifier("largeOldFiles.ageFilter")
    }

    private func rescanShownResult() {
        guard viewModel.flowState == .loaded else { return }
        Task { await viewModel.applyCriteriaAndRescan() }
    }

    @ViewBuilder
    private var criteriaNotice: some View {
        if let message = viewModel.criteriaValidationMessage {
            Label(message, systemImage: "exclamationmark.triangle")
                .foregroundStyle(Theme.warning)
                .font(.caption)
                .accessibilityIdentifier("largeOldFiles.invalidCriteria")
        } else if viewModel.hasUnappliedCriteria {
            Label(String(localized: "largeOldFiles.criteria.pending"), systemImage: "info.circle")
                .foregroundStyle(Theme.textSecondary)
                .font(.caption)
                .accessibilityIdentifier("largeOldFiles.pendingCriteria")
        }
    }

    /// Size, last used, Find Duplicates and Rescan; the kinds are the header's chips.
    private var controlsChrome: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Theme.Spacing.sm) {
                    sizeMenu
                    ageMenu
                    Spacer(minLength: 12)
                    findDuplicatesButton
                    rescanButton
                }
                VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                    HStack(spacing: Theme.Spacing.sm) { sizeMenu; ageMenu }
                    HStack(spacing: Theme.Spacing.sm) { findDuplicatesButton; rescanButton }
                }
            }
            .disabled(!viewModel.canEditCriteria)
            criteriaNotice
        }
        .tint(Theme.files)
        .padding(16)
        .background(Theme.surfaceSecondary, in: RoundedRectangle(cornerRadius: 12))
    }

    /// Hands the same folder and size to the existing Duplicates scan.
    private var findDuplicatesButton: some View {
        Button {
            guard let grantID = viewModel.reviewGrantID else { return }
            let size = viewModel.sizeOption == .anySize ? 1 : viewModel.minSizeMb
            appState.openDuplicates(grantID: grantID, minSizeMB: size)
        } label: {
            Label(String(localized: "largeOldFiles.findDuplicates"), systemImage: "doc.on.doc")
        }
        .buttonStyle(.bordered)
        .fixedSize()
        .disabled(viewModel.reviewGrantID == nil)
        .help(String(localized: "largeOldFiles.findDuplicates.help"))
        .accessibilityIdentifier("largeOldFiles.findDuplicates")
    }

    /// "Apply" after the criteria changed is the next step. Scanning again with the same
    /// criteria is the result bar's.
    @ViewBuilder
    private var rescanButton: some View {
        if viewModel.hasUnappliedCriteria {
            Button(String(localized: "largeOldFiles.criteria.apply")) {
                Task { await viewModel.applyCriteriaAndRescan() }
            }
            .buttonStyle(.borderedProminent)
            // The deep green keeps the white label readable in both appearances.
            .tint(Theme.accent)
            .fixedSize()
            .disabled(!viewModel.canApplyCriteria)
            .accessibilityIdentifier("largeOldFiles.applyCriteria")
        }
    }

    private func infoRow(icon: String, color: Color, title: String, description: String) -> some View {
        InfoRow(icon: icon, color: color, title: title, description: description)
    }

    // MARK: - Scanning View

    private var scanningView: some View {
        ScrollView {
            StateCard(
                title: String(format: String(localized: "largeOldFiles.scanning.title"), filterMode.displayName),
                detail: String(localized: "largeOldFiles.scanning.detail"),
                secondary: StateCardAction(title: String(localized: "Cancel"), identifier: "largeOldFiles.scan.cancel",
                                           isCancel: true) { viewModel.cancelScan() }
            ) {
                ScanHero(color: Theme.emerald, size: 148) {
                    ProgressRing(progress: nil, lineWidth: 8, size: 80, color: Theme.accent)
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
    }

    // MARK: - Loaded View

    private var loadedView: some View {
        VStack(spacing: 0) {
            controlsChrome
                .padding(.bottom, 12)
            if let result = scanResult, !viewModel.filteredAndSorted.isEmpty {
                resultSummary(result)
                    .padding(.horizontal, 16)
                    .padding(.top, 12)
            }
            if let result = scanResult {
                resultHeader(result)
                    .padding(.horizontal, 16)
                    .padding(.top, 12)
            }

            toolbarSection
                .padding(.horizontal, 16)
                .padding(.vertical, 10)

            Divider()

            if let message = viewModel.itemActionMessage {
                actionMessage(message)
                    .padding(.horizontal, 16)
                    .padding(.top, 8)
            }

            if viewModel.filteredAndSorted.isEmpty {
                emptyStateView
            } else {
                fileList
                    .disabled(!viewModel.canSelectFiles)
            }

            if let excluded = scanResult?.excludedCount, excluded > 0 {
                Label(String(format: String(localized: "largeOldFiles.excluded.notice"), excluded), systemImage: "nosign")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 16)
                    .padding(.top, 8)
                    .accessibilityIdentifier("largeOldFiles.excludedNotice")
            }
        }
    }

    /// Purge places its summary card under the rows (or alone when there are none), so it is
    /// always reached by scrolling, at any window size.
    @ViewBuilder
    private var skippedSummary: some View {
        if let result = scanResult, LargeFileSkippedSummary.hasRows(result) {
            LargeFileSkippedSummary(result: result) { folder in
                Task { await viewModel.revealFolder(folder) }
            }
        }
    }

    private func actionMessage(_ message: String) -> some View {
        HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "info.circle").accessibilityHidden(true)
            Text(message).font(.caption).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Button { viewModel.itemActionMessage = nil } label: { Image(systemName: "xmark") }
                .buttonStyle(.borderless)
                .accessibilityLabel(Text(String(localized: "common.dismiss")))
        }
        .padding(Theme.Spacing.sm)
        .background(RoundedRectangle(cornerRadius: 8).fill(Theme.surfaceSecondary))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("largeOldFiles.actionMessage")
    }

    /// Files that did not get read: a grey note; the reasons, in plain words, under Details.
    private func coverageIsPartial(_ result: FfiLargeFileScanResult) -> Bool {
        result.terminal != .completed || !result.issueReasons.isEmpty
    }

    /// What matched in one line; choosing files below is the one thing to do. Averages and any
    /// unread files' reasons are under Details.
    private func resultSummary(_ result: FfiLargeFileScanResult) -> some View {
        ResultSummary(
            tone: .neutral,
            conclusion: String.localizedStringWithFormat(String(localized: "largeOldFiles.result.found"),
                               Int64(result.files.count), Self.formatBytes(result.totalSize)),
            note: coverageIsPartial(result)
                ? (result.terminal == .cancelled ? StorageCoveragePresentation.title(for: .cancelled)
                                                 : String(localized: "result.note.someUnchecked"))
                : nil,
            nextStep: String(localized: "result.chooseBelow"),
            identifier: "largeOldFiles.result"
        ) {
            HStack(spacing: Theme.Spacing.md) {
                summaryPill(label: String(localized: "largeOldFiles.summary.avgSize"),
                            value: Self.formatBytes(viewModel.averageSize), icon: "chart.bar.fill")
                summaryPill(label: String(localized: "largeOldFiles.summary.avgAge"),
                            value: LargeOldFilesViewModel.formatAge(viewModel.averageAge), icon: "calendar")
            }
            ForEach(FfiScanIssueReason.plainLabels(result.issueReasons), id: \.self) { label in
                ResultDetailLine(text: label)
            }
            ResultDetailLine(text: String(localized: "scanNote.mediaLibraries"))
        }
    }

    /// Purge's header: what matched, a chip per kind with its count, Select All for the rows
    /// shown, and the sort.
    private func resultHeader(_ result: FfiLargeFileScanResult) -> some View {
        let selectable = viewModel.selectableVisibleIDs
        return ResultHeader(
            tool: "largeOldFiles", count: viewModel.headerCount, bytes: viewModel.headerReviewBytes,
            chips: [ResultChip(id: LargeFileCategoryFilter.all, title: String(localized: "largeFiles.category.all"),
                               count: viewModel.searchMatchCount, symbol: "square.grid.2x2")]
                + viewModel.availableCategories.map {
                    ResultChip(id: $0.rawValue, title: $0.displayName, count: viewModel.matchCount(in: $0), symbol: $0.symbolName)
                },
            selectedChip: Binding(get: { viewModel.activeCategoryFilter }, set: { viewModel.categoryFilter = $0 }),
            selectAll: viewModel.canSelectFiles ? SafeFirstSelectAll(entries: selectable.sorted().map {
                .init(key: $0, isSafe: true, isSelected: selectedFiles.contains($0), bytes: 0)
            }, filter: .all) : nil,
            onSelect: { _ in viewModel.toggleSelectAllVisible() },
            sortOptions: LargeOldFilesViewModel.SortMode.allCases.map { ResultSortOption(id: $0.rawValue, title: $0.displayName) },
            selectedSort: Binding(rawValue: $viewModel.sortMode),
            hiddenSelected: viewModel.hiddenSelectedCount,
            deselectAll: { viewModel.deselectAll() }
        )
    }

    // MARK: - Toolbar

    private var toolbarSection: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) {
                sortAndExport
                Spacer()
                deletionModeSelector
                searchField
            }
            // A long translation in a small window: the removal method on its own line, so
            // neither it nor the search field is cut.
            VStack(alignment: .trailing, spacing: Theme.Spacing.sm) {
                HStack(spacing: 12) {
                    sortAndExport
                    Spacer()
                    searchField
                }
                deletionModeSelector
            }
        }
    }

    private var sortAndExport: some View {
        HStack(spacing: 12) {
            if let result = viewModel.scanResult {
                ExportButton(
                    filenameStem: "large-old-files",
                    isEmpty: result.files.isEmpty,
                    makeTable: { viewModel.exportTable() }
                )
            }
        }
    }

    @ViewBuilder private var deletionModeSelector: some View {
        if viewModel.showsDeletionModeSelector {
            DeletionModeSelector(modes: viewModel.availableDeletionModes, selection: $viewModel.deletionMode)
        }
    }

    private var searchField: some View {
        HStack {
            Image(systemName: "magnifyingglass")
                .foregroundStyle(.secondary)
            TextField(String(localized: "largeOldFiles.search.placeholder"), text: $viewModel.searchText)
                .textFieldStyle(.plain)
                .accessibilityLabel(String(localized: "largeOldFiles.search.placeholder"))
                .accessibilityIdentifier("largeOldFiles.search")
            if !searchText.isEmpty {
                Button { viewModel.searchText = "" } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(Theme.surfaceSecondary)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        // Wide enough for its placeholder; below that the toolbar takes two lines.
        .frame(minWidth: 160, maxWidth: 200)
    }

    // MARK: - Summary Bar

    private func summaryPill(label: String, value: String, icon: String) -> some View {
        SummaryPill(label: label, value: value, icon: icon)
    }

    // MARK: - Selection Bar

    /// The result bar: the selection in one line (with any the filter hides), the same scan
    /// again or back to the setup screen, and Review as the one primary action.
    private var selectionBar: some View {
        var status = String(format: String(localized: "largeOldFiles.selected"), selectedFiles.count)
            + " · \(Self.formatBytes(viewModel.selectedSize))"
        if viewModel.hiddenSelectedCount > 0 {
            status += " · " + String(format: String(localized: "largeOldFiles.selected.hidden"),
                                     viewModel.hiddenSelectedCount)
        }
        return resultBar(
            status: selectedFiles.isEmpty ? String(localized: "resultBar.noneSelected") : status,
            statusIsActive: !selectedFiles.isEmpty,
            primary: ResultAction(
                title: String(localized: "largeOldFiles.deleteSelected"),
                icon: "trash",
                identifier: "largeOldFiles.review",
                isDisabled: selectedFiles.isEmpty || !viewModel.canSelectFiles,
                accessibilityLabel: selectedFiles.count == 1
                    ? String(format: String(localized: "largeOldFiles.a11y.deleteSelected.one"),
                             Self.formatBytes(viewModel.selectedSize))
                    : String(format: String(localized: "largeOldFiles.a11y.deleteSelected"),
                             selectedFiles.count, Self.formatBytes(viewModel.selectedSize)),
                bytes: viewModel.selectedSize
            ) { viewModel.requestDeleteSelected() }
        )
    }

    private func resultBar(status: String, statusIsActive: Bool = false, primary: ResultAction? = nil) -> some View {
        ResultBar(tool: "largeOldFiles", status: status, statusIsActive: statusIsActive,
                  sameSettings: {
                      Task {
                          if viewModel.canApplyCriteria {
                              await viewModel.applyCriteriaAndRescan()
                          } else {
                              await scanSelectedFolder()
                          }
                      }
                  },
                  changeSettings: viewModel.invalidateReview,
                  primary: primary)
    }

    // MARK: - File List

    private var fileList: some View {
        // One scroll view, never inside another: nested, it got unlimited height and built all
        // 966 rows (70 s, 1.2 GB). Not a List either: it measured every row before showing any
        // (1,000 rows: 6.3 s); the lazy stack builds what is on screen.
        ScrollView {
            LazyVStack(spacing: 1) {

                ForEach(viewModel.filteredAndSorted.filter { !$0.appManaged }, id: \.candidateId) { fileRow($0) }
                appManagedSection(viewModel.filteredAndSorted.filter(\.appManaged))
                skippedSummary
                    .padding(.top, 12)
            }
            .padding(.horizontal, 16)
        }
    }

    private func fileRow(_ file: FfiLargeFile) -> some View {
        FileRow(
            file: file,
            isSelected: selectedFiles.contains(file.candidateId),
            isStale: viewModel.staleIDs.contains(file.candidateId),
            inUseApp: viewModel.inUseApp(for: file),
            isAppManaged: file.appManaged,
            deletionModeTitle: viewModel.deletionModeTitle,
            deletionModeIcon: viewModel.deletionModeIcon,
            onToggle: { viewModel.toggleSelection(file) },
            onDelete: { viewModel.requestDeleteSingle(file) },
            onAction: { action in Task { await viewModel.performItemAction(file, action: action) } },
            onExclude: { folder in Task { await viewModel.exclude(file, folder: folder) } },
            thumbnailKey: viewModel.thumbnailKey(for: file),
            loadThumbnail: { size, scale in await viewModel.thumbnail(for: file, pointSize: size, scale: scale) }
        )
    }

    /// Files an app uses, folded: shown so nothing is hidden, never selectable (Duplicates' rule).
    @ViewBuilder
    private func appManagedSection(_ files: [FfiLargeFile]) -> some View {
        if !files.isEmpty {
            Button { showsAppManaged.toggle() } label: {
                HStack(spacing: Theme.Spacing.xs) {
                    Image(systemName: showsAppManaged ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .accessibilityHidden(true)
                    Text(String(format: String(localized: "largeOldFiles.appManaged.group"), files.count))
                        .font(Theme.Font.body)
                    Spacer(minLength: 0)
                }
                .foregroundStyle(Theme.textSecondary)
                .contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
            .padding(.horizontal, 12)
            .padding(.top, Theme.Spacing.sm)
            .accessibilityHint(Text(String(localized: showsAppManaged ? "common.a11y.collapse" : "common.a11y.expand")))
            .accessibilityIdentifier("largeOldFiles.appManaged.toggle")
            if showsAppManaged {
                ForEach(files, id: \.candidateId) { fileRow($0) }
            }
        }
    }

    // MARK: - Empty State

    /// Scrolls like the list, so the summary card under it is reached at any window size.
    private var emptyStateView: some View {
        ScrollView {
            emptyStateContent
                .frame(maxWidth: .infinity)
                .padding(.vertical, 40)
        }
    }

    /// Nothing matched: calm with nothing to do; a search that matched nothing offers clearing it.
    private var emptyStateContent: some View {
        VStack(spacing: Theme.Spacing.md) {
            // Nothing matched among what was read: still calm only when everything was read.
            let partial = scanResult.map(coverageIsPartial) == true
            ResultSummary(
                tone: searchText.isEmpty && !partial ? .calm : .neutral,
                conclusion: String(localized: searchText.isEmpty ? "largeOldFiles.empty.title" : "largeOldFiles.empty.titleSearch"),
                note: searchText.isEmpty
                    ? ((partial ? String(localized: "result.note.someUnchecked") + "\n" : "")
                       + String(localized: "scanNote.mediaLibraries"))
                    : String(localized: "largeOldFiles.empty.search"),
                action: searchText.isEmpty ? nil : ResultAction(title: String(localized: "common.clearSearch"),
                                                                identifier: "largeOldFiles.empty.clearSearch",
                                                                isPrimary: false) { viewModel.searchText = "" },
                nextStep: searchText.isEmpty ? String(localized: "largeOldFiles.empty.threshold") : nil,
                identifier: "largeOldFiles.empty",
                hasDetails: !(scanResult?.issueReasons.isEmpty ?? true)
            ) {
                ForEach(FfiScanIssueReason.plainLabels(scanResult?.issueReasons ?? []), id: \.self) { ResultDetailLine(text: $0) }
            }
            skippedSummary
        }
        .frame(maxWidth: 720)
        .padding(.horizontal, 16)
    }

    // MARK: - Error View

    /// A scan that did not finish changed nothing: a plain conclusion, the reason, and the
    /// way back to the setup screen.
    private func errorView(_ message: String) -> some View {
        ResultSummary(
            tone: .neutral,
            conclusion: String(localized: "result.scanFailed.title"),
            note: message,
            identifier: "largeOldFiles.error"
        ) { EmptyView() }
    }

    private func scanSelectedFolder() async {
        if let grant = selectedFolderGrant {
            await viewModel.performScan(grantID: grant.id)
            return
        }
        switch await appState.requestFolderAccess() {
        case .granted(let grant):
            await viewModel.performScan(grantID: grant.id)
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

    // MARK: - View-side formatting helpers
    //
    // These thin wrappers keep `Self.formatBytes(...)` working in the
    // View body without touching the existing call sites. Behavior
    // lives on the VM type (or on `UInt64.formattedBytes`).

    static func fileName(for path: String) -> String {
        LargeOldFilesViewModel.fileName(for: path)
    }

    static func parentFolder(for path: String) -> String {
        LargeOldFilesViewModel.parentFolder(for: path)
    }

    static func formatBytes(_ bytes: UInt64) -> String {
        bytes.formattedBytes
    }

    static func formatAge(_ days: UInt64) -> String {
        LargeOldFilesViewModel.formatAge(days)
    }

    static func formatSizeThreshold(_ mb: Double) -> String {
        LargeOldFilesViewModel.formatSizeThreshold(mb)
    }

    static func formatAgeThreshold(_ days: Double) -> String {
        LargeOldFilesViewModel.formatAgeThreshold(days)
    }

    static func percentage(of part: UInt64, in total: UInt64) -> Double {
        LargeOldFilesViewModel.percentage(of: part, in: total)
    }

    static func fileIcon(for path: String) -> String {
        FileIconMapper.icon(for: path)
    }
}
