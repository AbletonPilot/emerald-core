import SwiftUI
import EmeraldRustFFI

// MARK: - DownloadsCleanupView

/// Downloads folder cleanup with category-based filtering,
/// age threshold control, and batch deletion.
///
/// Categories: Installers, Archives, Incomplete, Duplicates, Old.
/// Flow: idle → scanning → loaded/partial → cleaning → completed/partial → error
struct DownloadsCleanupView: View {

    // MARK: - State

    @StateObject private var viewModel: DownloadsCleanupViewModel
    @State private var selectedGrantID: String?
    /// What the running cleanup was asked to clean, for its count-up.
    @State private var cleaningBytes: UInt64 = 0
    @Environment(AppState.self) private var appState

    init(viewModel: DownloadsCleanupViewModel = DownloadsCleanupViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var flowState: DownloadsCleanupViewModel.FlowState { viewModel.flowState }
    private var scanResult: FfiSelectedDownloadsReview? { viewModel.scanResult }
    private var selectedCandidateIDs: Set<String> { viewModel.selectedCandidateIDs }
    private var sortOrder: DownloadsCleanupViewModel.SortOrder { viewModel.sortOrder }
    private var categoryFilter: DownloadsCleanupViewModel.CategoryFilter { viewModel.categoryFilter }
    private var oldThresholdDays: Double { viewModel.oldThresholdDays }
    private var fixedScope: Bool { viewModel.reviewScope != .downloads }
    private var title: String {
        switch viewModel.reviewScope {
        case .downloads: return String(localized: "downloads.title")
        case .installers: return String(localized: "installers.title")
        case .screenshots: return String(localized: "screenshots.title")
        }
    }
    private var icon: String {
        switch viewModel.reviewScope {
        case .downloads: return "arrow.down.circle.fill"
        case .installers: return "shippingbox.fill"
        case .screenshots: return "camera.viewfinder"
        }
    }
    private var reviewDetail: String {
        switch viewModel.reviewScope {
        case .downloads: return String(localized: "downloads.idle.detail")
        case .installers: return String(localized: "installers.review.detail")
        case .screenshots: return String(localized: "screenshots.review.detail")
        }
    }
    private var showsReviewActions: Bool {
        switch flowState {
        case .loaded, .partial(.scan): return !viewModel.reviewItems.isEmpty
        default: return false
        }
    }
    private var grantedFolders: [FolderAccessGrant] {
        appState.folderAccessGrants.filter { $0.state == .granted }
    }
    private var selectedFolderGrant: FolderAccessGrant? {
        if let selectedGrantID,
           let selected = grantedFolders.first(where: { $0.id == selectedGrantID }) {
            return selected
        }
        // Downloads Cleanup starts on the Downloads folder or asks for it; never on whatever
        // folder happens to be saved first (that was the Library).
        return fixedScope ? grantedFolders.first : appState.downloadsGrant()
    }

    /// Without a saved Downloads folder the one button asks for it.
    private var asksForDownloads: Bool { !fixedScope && selectedFolderGrant == nil }

    // MARK: - Body

    var body: some View {
        Group {
            if case .idle = flowState {
                idleView
            } else {
                VStack(spacing: 0) {
                    ScrollView {
                        VStack(spacing: Theme.Spacing.lg) {
                            headerSection
                            flowContent
                        }
                        .padding(Theme.Spacing.xl)
                    }
                    if showsReviewActions {
                        actionBar  // the bar draws its own top line
                            .background(Theme.surfacePrimary)
                            .accessibilityElement(children: .contain)
                            .accessibilityIdentifier("downloads.review.footer")
                    } else {
                        bottomBar
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .environment(\.scannedFolderID, selectedFolderGrant?.id)
        .announcesScan({
            switch flowState {
            case .idle: return .idle
            case .scanning: return .scanning
            case .loaded: return .finished(nil)
            case .cleaning: return .cleaning
            case .partial, .completed: return .cleaned
            case .error: return .failed
            }
        }(), tool: title)
        .sheet(item: Binding(get: { viewModel.confirmation }, set: { value in
            if value == nil, let id = viewModel.confirmation?.id { viewModel.cancelConfirmation(id: id) }
        })) { confirmation in
            SystemJunkConfirmationSheet(confirmation: confirmation,
                onCancel: { viewModel.cancelConfirmation(id: confirmation.id) },
                onConfirm: {
                    cleaningBytes = confirmation.logicalBytes ?? 0
                    Task { await viewModel.executeCleanup(confirmationID: confirmation.id) }
                })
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
        .onDisappear {
            if let id = viewModel.confirmation?.id { viewModel.cancelConfirmation(id: id) }
            viewModel.restartFlow()
        }
        #if DEBUG
        .overlay(alignment: .topLeading) {
            if let label = viewModel.folderAccessMatrixFixtureReadyLabel {
                Color.clear
                    .frame(width: 1, height: 1)
                    .accessibilityElement()
                    .accessibilityIdentifier("app-store-folder-access-fixture-ready")
                    .accessibilityLabel(label)
            }
        }
        #endif
    }

    // MARK: - Header

    private var headerSection: some View {
        ScreenHeader(icon: icon, tint: Theme.Tile.files, title: title, subtitle: reviewDetail)
    }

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
        case .partial(let context):
            switch context {
            case .scan:
                loadedView
            case .cleanup:
                cleanupPartialView
            }
        case .completed:
            completedView
        case .error:
            errorView
        }
    }

    // MARK: - Idle View

    private var idleView: some View {
        IdleHero(
            icon: icon,
            tint: Theme.files,
            tile: Theme.Tile.files,
            title: title,
            subtitle: reviewDetail
        ) {
            CircularScanButton(
                title: String(localized: asksForDownloads ? "downloads.allowFolder"
                              : grantedFolders.isEmpty ? "folderAccess.choose" : "common.scan"),
                tint: Theme.files
            ) {
                Task { await scanSelectedFolder() }
            }
        } extra: {
            VStack(spacing: Theme.Spacing.lg) {
                folderSelectionControls

                if !fixedScope {
                LazyVGrid(columns: Array(repeating: GridItem(.flexible()), count: 5), spacing: 12) {
                    categoryCard(icon: "shippingbox.fill", title: String(localized: "downloads.card.installers"), subtitle: ".dmg .pkg .iso")
                    categoryCard(icon: "doc.zipper", title: String(localized: "downloads.card.archives"), subtitle: ".zip .tar.gz .rar")
                    categoryCard(icon: "exclamationmark.triangle.fill", title: String(localized: "downloads.card.incomplete"), subtitle: ".crdownload .part")
                    categoryCard(icon: "doc.on.doc", title: String(localized: "downloads.card.duplicates"), subtitle: "file (1).pdf")
                    categoryCard(icon: "clock.fill", title: String(localized: "downloads.card.old"), subtitle: String(localized: "downloads.card.old.subtitle"))
                }

                // Old threshold slider
                VStack(spacing: 6) {
                    HStack {
                        Text(String(localized: "downloads.oldThreshold"))
                            .font(.subheadline)
                            .foregroundStyle(Theme.textSecondary)
                        Text(DownloadsCleanupViewModel.oldThresholdLabel(oldThresholdDays))
                            .font(.subheadline.bold())
                            .accessibilityIdentifier("downloads.oldThreshold.value")
                    }
                    StopSlider(stops: DownloadsCleanupViewModel.oldThresholdStops, value: $viewModel.oldThresholdDays,
                               label: DownloadsCleanupViewModel.oldThresholdLabel)
                        .tint(Theme.files)
                        .accessibilityIdentifier("downloads.oldThreshold")
                }
                .padding(Theme.Spacing.lg)
                .glassCard(glow: Theme.files)
                }
            }
            .frame(maxWidth: 500, alignment: .leading)
        }
    }

    /// Without the Downloads folder the round button is the one request; a folder menu and
    /// "Add Folder" beside it asked for the same thing three times.
    @ViewBuilder
    private var folderSelectionControls: some View {
        if asksForDownloads {
            EmptyView()
        } else if grantedFolders.isEmpty {
            Label(String(localized: "folderAccess.none"), systemImage: "folder.badge.questionmark")
                .foregroundStyle(Theme.textSecondary)
        } else {
            Picker(
                String(localized: "settings.permissions.folderAccess"),
                selection: Binding(
                    get: { selectedFolderGrant?.id ?? "" },
                    set: { newID in
                        // Another folder is scanned at once.
                        let changed = newID != selectedFolderGrant?.id
                        selectedGrantID = newID
                        if changed { Task { await scanSelectedFolder() } }
                    }
                )
            ) {
                ForEach(grantedFolders) { grant in
                    Text(appState.folderAccessLabel(for: grant)).tag(grant.id)
                }
            }
            .pickerStyle(.menu)
            .accessibilityIdentifier("downloads.folderMenu")
        }

        if !asksForDownloads {
            Button {
                Task { await addSelectedFolder() }
            } label: {
                Label(String(localized: "folderAccess.add"), systemImage: "folder.badge.plus")
            }
            .buttonStyle(.borderless)
        }
    }

    private func categoryCard(icon: String, title: String, subtitle: String) -> some View {
        VStack(spacing: 6) {
            Image(systemName: icon)
                .font(.title3)
                .foregroundStyle(Theme.files)
                .accessibilityHidden(true)
            Text(title)
                .font(.caption.bold())
            Text(subtitle)
                .font(.caption2)
                .foregroundStyle(Theme.textSecondary)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 12)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.surfaceSecondary))
    }

    // MARK: - Scanning View

    private var scanningView: some View {
        ScrollView {
            StateCard(
                title: String(localized: "downloads.scanning.title"),
                detail: String(format: String(localized: "downloads.scanning.progress"), viewModel.reviewedEntryCount)
            ) {
                ScanHero(color: Theme.emerald, size: 148) {
                    ProgressRing(progress: viewModel.scanProgress, lineWidth: 8, size: 80, color: Theme.accent)
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
    }

    // MARK: - Loaded View

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if let result = scanResult {
                ExcludedItemsNotice(count: result.excludedCount)
                if viewModel.reviewItems.isEmpty {
                    emptyResultView(result: result)
                } else {
                    summaryBar(result: result)
                    toolbar
                    itemList(result: result)
                }
            }
        }
    }

    // MARK: - Empty Result

    /// Nothing to review: calm when everything was read, neutral with the grey note when not.
    private func emptyResultView(result: FfiSelectedDownloadsReview) -> some View {
        let partial = result.terminal == .partial
        return VStack(spacing: 0) {
            ResultSummary(
                tone: partial ? .neutral : .calm,
                conclusion: String(localized: "downloads.review.empty.title"),
                note: String(localized: partial ? "downloads.partial.message" : "downloads.review.empty.detail"),
                nextStep: String(localized: "result.nothingToDo"),
                identifier: partial ? "downloads-partial-scan" : "downloads.empty",
                hasDetails: partial && !result.issueReasons.isEmpty
            ) {
                ForEach(FfiScanIssueReason.plainLabels(result.issueReasons), id: \.self) { ResultDetailLine(text: $0) }
            }
            .padding()
        }
    }

    // MARK: - Summary Bar

    /// What can be reviewed in one line, a grey note when some files went unread, choosing items
    /// below as the one thing to do; the categories and the reasons under Details.
    private func summaryBar(result: FfiSelectedDownloadsReview) -> some View {
        let partial = result.terminal == .partial
        return ResultSummary(
            tone: .neutral,
            conclusion: String(format: String(localized: "downloads.result.found"), viewModel.reviewLogicalBytes.formattedBytes),
            note: partial ? String(localized: "downloads.partial.message") : nil,
            nextStep: String(localized: "result.chooseBelow"),
            identifier: partial ? "downloads-partial-scan" : "downloads.result"
        ) {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 130), alignment: .leading)], alignment: .leading, spacing: 12) {
                ForEach(([(.installer, "downloads.category.installer", "shippingbox.fill"),
                          (.archiveRemnant, "downloads.category.archive", "doc.zipper"),
                          (.incomplete, "downloads.category.incomplete", "arrow.down.circle"),
                          (.duplicateDownload, "downloads.category.duplicate", "doc.on.doc"),
                          (.oldDownload, "downloads.category.old", "clock.fill")]
                         as [(FfiDownloadReviewCategory, String, String)]).filter { categorySize($0.0, in: result) > 0 },
                        id: \.1) { category, key, icon in
                    SummaryPill(label: String(localized: String.LocalizationValue(key)),
                                value: categorySize(category, in: result).formattedBytes, icon: icon)
                }
            }
            ForEach(FfiScanIssueReason.plainLabels(result.issueReasons), id: \.self) { ResultDetailLine(text: $0) }
        }
        .padding(.horizontal)
    }

    // MARK: - Toolbar

    /// Purge's header: what the list holds, the categories with their counts (not on the fixed
    /// Installers and Screenshots screens), Select All for the rows shown, and the sort.
    private var toolbar: some View {
        let items = viewModel.reviewItems
        let visible = viewModel.filteredAndSorted(scanResult?.items ?? [])
        return ResultHeader(
            tool: "downloads", count: items.count, bytes: items.reduce(UInt64(0)) { $0 &+ $1.size },
            chips: fixedScope ? [] : DownloadsCleanupViewModel.CategoryFilter.allCases.map { filter in
                ResultChip(id: filter.rawValue, title: filter.displayName,
                           count: items.count { filter.matches($0.category) }, symbol: filter.icon)
            },
            selectedChip: fixedScope ? nil : Binding(rawValue: $viewModel.categoryFilter),
            selectAll: SafeFirstSelectAll(entries: visible.map {
                .init(key: $0.candidateId, isSafe: true, isSelected: selectedCandidateIDs.contains($0.candidateId), bytes: $0.size)
            }, filter: .all),
            onSelect: { viewModel.selectedCandidateIDs = $0.applied(to: viewModel.selectedCandidateIDs) },
            sortOptions: DownloadsCleanupViewModel.SortOrder.allCases.map { ResultSortOption(id: $0.rawValue, title: $0.displayName) },
            selectedSort: Binding(rawValue: $viewModel.sortOrder),
            hiddenSelected: selectedCandidateIDs.subtracting(visible.map(\.candidateId)).count,
            deselectAll: { viewModel.selectedCandidateIDs.removeAll() }
        )
        .padding(.horizontal)
        .padding(.vertical, 8)
    }

    // MARK: - Item List

    private func itemList(result: FfiSelectedDownloadsReview) -> some View {
        LazyVStack(spacing: 2) {
            ForEach(viewModel.filteredAndSorted(result.items), id: \.candidateId) { item in
                DownloadItemRow(
                    item: item,
                    isSelected: selectedCandidateIDs.contains(item.candidateId),
                    selectionAccessibilityIdentifier: fixtureSelectionIdentifier(for: item),
                    onToggle: { viewModel.toggleSelection(candidateID: item.candidateId) }
                )
            }
        }
        .padding()
    }

    // MARK: - Action Bar

    private var actionBar: some View {
        resultBar(
            status: selectedCandidateIDs.isEmpty
                ? String(localized: "resultBar.noneSelected") : viewModel.selectionSummary,
            statusIsActive: !selectedCandidateIDs.isEmpty,
            primary: ResultAction(title: viewModel.deletionModeTitle, icon: viewModel.deletionModeIcon,
                                  identifier: reviewIdentifier, isDisabled: !viewModel.canClean,
                                  bytes: viewModel.selectedBytesTotal) {
                viewModel.requestClean()
            }
        )
    }

    private var reviewIdentifier: String {
        #if DEBUG
        if viewModel.folderAccessMatrixFixtureMode != nil { return "downloads-review-trash" }
        #endif
        return "downloads.review.prepare"
    }

    private func fixtureSelectionIdentifier(for item: FfiDownloadReviewItem) -> String? {
        #if DEBUG
        guard viewModel.folderAccessMatrixFixtureMode != nil,
              item.candidateId == FolderAccessMatrixFixtureService.scanCandidateID
                || item.candidateId == FolderAccessMatrixFixtureService.cleanupCandidateID else {
            return nil
        }
        return "downloads-fixture-selection"
        #else
        return nil
        #endif
    }

    // MARK: - Cleaning View

    private var cleaningView: some View {
        CleaningProgressView(plannedBytes: cleaningBytes, fraction: nil,
                             status: String(localized: "downloads.cleaning.detail"))
    }

    // MARK: - Completed View

    private var completedView: some View {
        VStack(spacing: 0) {
            ScrollView {
                if let result = viewModel.cleanupResult {
                    CleanupResultView(summary: CleanSummary(result), accentColor: Theme.files)
                        .padding()
                }
            }
        }
    }

    private var cleanupPartialView: some View {
        completedView
        .accessibilityIdentifier("downloads-cleanup-partial")
    }

    // MARK: - Error View

    /// A scan that did not finish changed nothing: neutral, a plain conclusion, the reason as a
    /// sentence, and the way back to the setup screen.
    private var errorView: some View {
        VStack(spacing: 0) {
            if case .error(let message) = flowState {
                ResultSummary(
                    tone: .neutral,
                    conclusion: String(localized: "result.scanFailed.title"),
                    note: message,
                    identifier: "downloads.error"
                ) { EmptyView() }
                .padding()
            }
        }
    }

    /// The bar of every other state, under the scroll view at the window's bottom as in every tool.
    @ViewBuilder private var bottomBar: some View {
        switch flowState {
        case .loaded, .partial(.scan):
            resultBar(status: String(localized: "result.nothingToDo"))
        case .partial(.cleanup), .completed:
            resultBar(status: viewModel.cleanupResult.map { CleanSummary($0).completionTitle }
                ?? String(localized: "scanFlow.status.done"))
        case .error:
            resultBar(status: String(localized: "result.scanFailed.title"))
        case .idle, .scanning, .cleaning:
            EmptyView()
        }
    }

    /// The bar under every Downloads result: the same scan once more, or back to the setup screen
    /// with the folder and age kept; the screen's one primary action, if any.
    private func resultBar(status: String, statusIsActive: Bool = false, primary: ResultAction? = nil) -> some View {
        ResultBar(tool: "downloads", status: status, statusIsActive: statusIsActive,
                  sameSettings: { Task { await scanSelectedFolder() } },
                  changeSettings: viewModel.restartFlow,
                  isRescanDisabled: appState.isFolderPickerPresented,
                  primary: primary)
    }

    private func categorySize(
        _ category: FfiDownloadReviewCategory,
        in result: FfiSelectedDownloadsReview
    ) -> UInt64 {
        viewModel.reviewItems
            .filter { $0.category == category }
            .reduce(0) { total, item in
                let (sum, overflow) = total.addingReportingOverflow(item.size)
                return overflow ? .max : sum
            }
    }

    private func scanSelectedFolder() async {
        if let grant = selectedFolderGrant {
            await viewModel.performScan(grantID: grant.id)
            return
        }
        switch await appState.requestFolderAccess(startingInDownloads: !fixedScope) {
        case .granted(let grant):
            selectedGrantID = grant.id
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
        case .cancelled:
            break
        case .failed(let state):
            viewModel.presentAccessFailure(state)
        }
    }
}

// MARK: - DownloadItemRow

struct DownloadItemRow: View {
    let item: FfiDownloadReviewItem
    let isSelected: Bool
    var selectionAccessibilityIdentifier: String? = nil
    let onToggle: () -> Void

    @State private var isHovered = false

    private var fileName: String {
        item.displayName
    }

    private var categoryIcon: String {
        switch item.category {
        case .installer: return "shippingbox.fill"
        case .archiveRemnant: return "doc.zipper"
        case .incomplete: return "exclamationmark.triangle.fill"
        case .duplicateDownload: return "doc.on.doc"
        case .oldDownload: return "clock.fill"
        case .screenshot: return "camera.viewfinder"
        }
    }

    private var categoryColor: Color {
        switch item.category {
        case .installer: return Theme.info
        case .archiveRemnant: return Theme.applications
        case .incomplete: return Theme.warning
        case .duplicateDownload: return Theme.speed
        case .oldDownload: return .gray
        case .screenshot: return Theme.files
        }
    }

    var body: some View {
        rowContent
            .accessibilityElement(children: .contain)
    }

    private var rowContent: some View {
        HStack(spacing: 10) {
            selectionButton

            // The selection button's label already names the category.
            Image(systemName: categoryIcon)
                .font(.caption)
                .foregroundStyle(categoryColor)
                .frame(width: 16)
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(fileName)
                    .font(.subheadline)
                    .lineLimit(1)
                HStack(spacing: 8) {
                    Text(item.category.displayName)
                        .font(.system(size: 9, weight: .bold))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(Capsule().fill(categoryColor.opacity(0.12)))
                        .foregroundStyle(categoryColor)

                    Text(item.locationLabel)
                        .font(.caption2)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)

                    if item.ageDays > 0 {
                        Text(String(format: String(localized: "downloads.days"), Int(clamping: item.ageDays)))
                            .font(.caption2)
                            .foregroundStyle(Theme.textSecondary)
                    }
                }
            }

            Spacer()

            Text(item.size.formattedBytes)
                .font(.subheadline.bold())
                .frame(width: 80, alignment: .trailing)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(
            RoundedRectangle(cornerRadius: 6)
                .fill(isSelected ? Theme.danger.opacity(0.06) : (isHovered ? Theme.surfaceSecondary.opacity(0.5) : Color.clear))
        )
        .onHover { isHovered = $0 }
    }

    @ViewBuilder
    private var selectionButton: some View {
        if let selectionAccessibilityIdentifier {
            selectionButtonBase
                .accessibilityIdentifier(selectionAccessibilityIdentifier)
        } else {
            selectionButtonBase
        }
    }

    /// The same checkbox as every other tool's rows.
    private var selectionButtonBase: some View {
        Toggle(isOn: Binding(get: { isSelected }, set: { _ in onToggle() })) {
            Text(verbatim: "\(fileName), \(item.category.displayName), \(item.size.formattedBytes), \(item.locationLabel)")
        }
        .toggleStyle(LightCheckboxStyle())
        .frame(width: 24)
    }
}
