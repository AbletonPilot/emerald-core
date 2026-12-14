import SwiftUI
import EmeraldRustFFI

/// Storage exploration surface. The ViewModel remains the only owner of scan,
/// highlight, filter, and selection state; this view only composes focused
/// presentation components and owns the selected folder grant control.
struct SpaceLensView: View {
    @StateObject private var viewModel: SpaceLensViewModel
    @State private var selectedGrantID: String?
    @State private var showsExclusions = false
    /// Back on Review after its sheet closes, so the keyboard continues where it was.
    @FocusState private var isReviewFocused: Bool
    @Environment(AppState.self) private var appState
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    private let onEntryAction: (FfiDiskUsageEntry, StorageEntryContextAction) -> Void

    init(
        viewModel: SpaceLensViewModel? = nil,
        onEntryAction: @escaping (FfiDiskUsageEntry, StorageEntryContextAction) -> Void = { _, _ in }
    ) {
        #if DEBUG
        let resolvedViewModel = viewModel
            ?? SpaceLensViewModel.fixtureAwareDefault(arguments: ProcessInfo.processInfo.arguments)
        #else
        let resolvedViewModel = viewModel ?? SpaceLensViewModel()
        #endif
        _viewModel = StateObject(wrappedValue: resolvedViewModel)
        self.onEntryAction = onEntryAction
    }

    private var grantedFolders: [FolderAccessGrant] {
        if forcesNoGrantFixture { return [] }
        return appState.folderChoices(for: .spaceLens, selected: selectedGrantID)
    }

    private var forcesNoGrantFixture: Bool {
        #if DEBUG
        viewModel.storageFixtureMode == .idle
        #else
        false
        #endif
    }

    private var selectedFolderGrant: FolderAccessGrant? {
        if let selectedGrantID,
           let selected = grantedFolders.first(where: { $0.id == selectedGrantID }) {
            return selected
        }
        return grantedFolders.first
    }

    private var locationLabel: String {
        if let result = viewModel.scanResult, viewModel.flowState == .loaded {
            return result.currentLabel
        }
        return selectedFolderGrant?.displayName
            ?? String(localized: "folderAccess.none", defaultValue: "No folder selected")
    }

    private var selectedFolderAccessState: AccessState {
        if forcesNoGrantFixture { return .notRequested }
        return selectedFolderGrant?.state ?? appState.folderAccessState
    }

    var body: some View {
        fixtureGuard(GeometryReader { geometry in
            VStack(spacing: 0) {
            if viewModel.flowState != .idle {
                topBar
                Divider()
            }
            flowContent
            }
            .frame(width: geometry.size.width, height: geometry.size.height, alignment: .top)
            .clipped()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .sheet(item: Binding(get: { viewModel.reviewPresentation }, set: { value in
            if value == nil, let id = viewModel.reviewPresentation?.id { viewModel.cancelReview(confirmationID: id) }
        }), onDismiss: { isReviewFocused = true }) { review in
                StorageReviewSheet(
                    review: review,
                    isExecuting: viewModel.storageFlowState == .executing,
                    onCancel: { viewModel.cancelReview(confirmationID: review.id) },
                    onConfirmTrash: {
                        Task { await viewModel.confirmMoveToTrash(confirmationID: review.id) }
                    }
                )
                .onDisappear { viewModel.cancelReview(confirmationID: review.id) }
        }
        .onChange(of: appState.folderAccessGrants) { old, new in
            guard let id = viewModel.reviewGrantID,
                  Self.grantChangeInvalidatesReview(grantID: id, old: old, new: new) else { return }
            viewModel.invalidateReviewAccess()
        }
        .onChange(of: appState.folderAccessReplacementRevision) { _, _ in
            if viewModel.reviewGrantID != nil { viewModel.invalidateReviewAccess() }
        }
        .onChange(of: selectedGrantID) { _, _ in
            if let id = viewModel.reviewGrantID, id != selectedFolderGrant?.id { viewModel.invalidateReviewAccess() }
        }
        .environment(\.scannedFolderID, selectedFolderGrant?.id)
        .announcesScan({
            switch viewModel.flowState {
            case .idle: return .idle
            case .scanning: return .scanning
            case .loaded: return .finished(nil)
            case .error: return .failed
            }
        }(), tool: String(localized: "storage.title", defaultValue: "Storage"))
        .onDisappear {
            if let id = viewModel.reviewPresentation?.id { viewModel.cancelReview(confirmationID: id) }
        }
        .sheet(isPresented: cleanupResultSheetBinding) {
            if let result = viewModel.cleanupPresentation {
                StorageCleanupResultSheet(
                    result: result,
                    onDismiss: {
                        Task { await viewModel.dismissCleanupResultAndRefresh() }
                    }
                )
            }
        }
        .sheet(isPresented: $showsExclusions) {
            StorageExclusionsSheet(
                exclusions: viewModel.exclusions,
                onRevoke: { exclusionID in
                    Task { await viewModel.revokeExclusion(exclusionID: exclusionID) }
                },
                onDismiss: { showsExclusions = false }
            )
        }
        .alert(
            String(localized: "storage.exclude.confirm.title", defaultValue: "Exclude this item?"),
            isPresented: exclusionConfirmationBinding,
            presenting: viewModel.exclusionConfirmation
        ) { _ in
            Button(String(localized: "Cancel"), role: .cancel) {
                viewModel.cancelExclusionConfirmation()
            }
            Button(String(localized: "storage.exclude", defaultValue: "Exclude")) {
                viewModel.beginConfirmedExclusion()
            }
        } message: { confirmation in
            Text(
                String(
                    format: String(
                        localized: "storage.exclude.confirm.message",
                        defaultValue: "Exclude %@ from future Storage scans?"
                    ),
                    confirmation.safeLabel
                )
            )
        })
    }

    @ViewBuilder
    private func fixtureGuard<Content: View>(_ content: Content) -> some View {
        #if DEBUG
        content
            .disabled(viewModel.storageFixtureMode != nil && viewModel.storageFixtureReadyValue == nil)
            .task { await viewModel.prepareStorageFixtureIfNeeded() }
            .overlay(alignment: .topTrailing) {
                if let readyValue = viewModel.storageFixtureReadyValue {
                    Text(readyValue)
                        .font(.caption2)
                        .accessibilityIdentifier("storage-fixture-ready")
                        .accessibilityLabel(readyValue)
                        .accessibilityValue(readyValue)
                        .frame(width: 1, height: 1)
                }
            }
        #else
        content
        #endif
    }

    private var cleanupResultSheetBinding: Binding<Bool> {
        Binding(
            get: { viewModel.cleanupPresentation != nil },
            set: { presented in
                guard !presented, viewModel.cleanupPresentation != nil else { return }
                Task { await viewModel.dismissCleanupResultAndRefresh() }
            }
        )
    }

    private var exclusionConfirmationBinding: Binding<Bool> {
        Binding(
            get: { viewModel.exclusionConfirmation != nil },
            set: { presented in
                if !presented { viewModel.cancelExclusionConfirmation() }
            }
        )
    }

    private var topBar: some View {
        HStack(spacing: Theme.Spacing.lg) {
            // Same header as every other tool: its icon, then the title.
            IconTile(symbol: SidebarSection.spaceLens.icon, color: Theme.Tile.files, size: .large)
            VStack(alignment: .leading, spacing: 3) {
                Text(String(localized: "storage.title", defaultValue: "Storage"))
                    .font(.title2.bold())
                Label(locationLabel, systemImage: "folder.fill")
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
                    .accessibilityIdentifier("storage.location.topBar")
            }

            Spacer()
            folderSelectionControls

            if viewModel.flowState == .loaded {
                Button {
                    Task {
                        await viewModel.loadExclusions()
                        showsExclusions = true
                    }
                } label: {
                    Image(systemName: "minus.circle")
                }
                .buttonStyle(.borderless)
                .help(String(localized: "storage.exclusions.title", defaultValue: "Excluded items"))
                .accessibilityLabel(String(localized: "storage.exclusions.title"))
                .accessibilityIdentifier("storage.exclusions.open")
            }

            // On a result, scanning again is the result bar's.
            if viewModel.flowState != .loaded {
                Button {
                    Task { await scanSelectedFolder() }
                } label: {
                    Label(String(localized: "common.scan"), systemImage: "magnifyingglass")
                }
                .buttonStyle(.borderedProminent)
                .tint(Theme.accent)
                .disabled(viewModel.flowState == .scanning || viewModel.storageFlowState == .executing)
                .accessibilityIdentifier("storage.scan")
            }
        }
        .padding(.horizontal, Theme.Spacing.xl)
        .padding(.vertical, Theme.Spacing.md)
    }

    @ViewBuilder
    private var folderSelectionControls: some View {
        if grantedFolders.isEmpty {
            Button {
                Task { await addSelectedFolder() }
            } label: {
                Label(String(localized: "storage.chooseFolder", defaultValue: "Choose Folder"), systemImage: "folder.badge.plus")
            }
            .buttonStyle(.bordered)
        } else {
            FolderChoiceMenu(
                choices: grantedFolders, homeID: appState.homeGrant()?.id,
                // Another folder is scanned at once; the same one again changes nothing.
                selection: Binding(get: { selectedFolderGrant?.id ?? "" }, set: { newID in
                    let current = viewModel.reviewGrantID ?? selectedFolderGrant?.id
                    selectedGrantID = newID
                    if newID != current { Task { await scanSelectedFolder() } }
                }),
                label: appState.folderAccessLabel(for:),
                onAdd: { Task { await addSelectedFolder() } }
            )
            .accessibilityIdentifier("storage.folderMenu")
            .frame(
                minWidth: 160,
                idealWidth: 180,
                maxWidth: 220,
                alignment: .trailing
            )
            .layoutPriority(1)
        }
    }

    @ViewBuilder
    private var flowContent: some View {
        switch viewModel.flowState {
        case .idle:
            idleView
        case .scanning:
            scanningView
        case .loaded:
            loadedView
        case .error(let message):
            errorView(message)
        }
    }

    private var idleView: some View {
        WorkspacePreflightView(
            configuration: viewModel.preflightConfiguration(
                accessState: selectedFolderAccessState,
                selectedFolderName: selectedFolderGrant?.displayName
            ),
            tint: Theme.files,
            tile: Theme.Tile.files,
            supplementaryContent: {
                if !grantedFolders.isEmpty {
                    storageFolderPickerPanel
                }
            }
        ) {
            CircularScanButton(
                title: String(localized: grantedFolders.isEmpty ? "folderAccess.choose" : "common.scan"),
                tint: Theme.files
            ) {
                Task { await scanSelectedFolder() }
            }
        }
    }

    private var storageFolderPickerPanel: some View {
        HStack(spacing: Theme.Spacing.lg) {
            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                Text(String(
                    localized: "storage.workspace.folderPicker.title",
                    defaultValue: "Scan location"
                ))
                    .font(Theme.Font.cardTitle)
                Text(String(
                    localized: "storage.workspace.folderPicker.detail",
                    defaultValue: "Choose a saved folder or add another location before scanning."
                ))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }

            Spacer(minLength: Theme.Spacing.lg)
            folderSelectionControls
        }
        .padding(Theme.Spacing.xl)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.lg, style: .continuous)
                .fill(Theme.surfaceSecondary)
        )
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.lg, style: .continuous)
                .strokeBorder(Theme.divider, lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("storage.folderPicker")
    }

    /// The same scanning card as every other tool: progress in the middle, Cancel below it.
    private var scanningView: some View {
        ScrollView {
            StateCard(
                // The scanner knows reviewed entries, not the enumeration total.
                title: String(format: String(localized: "storage.scanning", defaultValue: "Scanning %@…"), locationLabel),
                detail: String(format: String(localized: "storage.progress.reviewed", defaultValue: "%llu reviewed"),
                               scanningProgress.reviewedEntries),
                secondary: StateCardAction(title: String(localized: "Cancel"), identifier: "storage.scan.cancel",
                                           isCancel: true) { viewModel.cancelScan() }
            ) {
                ScanHero(color: Theme.emerald, size: 148) {
                    ProgressRing(progress: nil, lineWidth: 8, size: 80, color: Theme.accent)
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .accessibilityIdentifier("storage.scanning")
    }

    private var scanningProgress: SpaceLensViewModel.StorageScanProgress {
        guard case let .scanning(_, progress) = viewModel.storageFlowState else {
            return .init(reviewedEntries: 0, percentage: 0)
        }
        return progress
    }

    @ViewBuilder
    private var loadedView: some View {
        if let result = viewModel.scanResult {
            VStack(spacing: 0) {
                let coverage = StorageCoveragePresentation(coverage: result.coverage)
                let workspace = StorageWorkspacePresentation(visibleEntries: viewModel.visibleEntries,
                                                             folderEntries: viewModel.currentEntries)
                if coverage.isVisible {
                    StorageCoverageBanner(presentation: coverage)
                        .padding(.horizontal, Theme.Spacing.lg)
                        .padding(.top, Theme.Spacing.md)
                }

                breadcrumbBar
                    .padding(.horizontal, Theme.Spacing.lg)
                    .padding(.vertical, Theme.Spacing.sm)

                Divider()

                StorageSummaryBar(
                    locationLabel: locationLabel,
                    totalSize: workspace.totalSize,
                    itemCount: workspace.itemCount,
                    totalFiles: workspace.totalFiles,
                    totalFolders: workspace.totalFolders,
                    categorySummaries: workspace.categorySummaries,
                    folderSize: workspace.folderSize,
                    selectedCategory: $viewModel.selectedCategory
                )

                Divider()
                searchBar
                Divider()

                if viewModel.actionFeedback != nil || viewModel.exclusionFeedback != nil
                    || viewModel.preparationNotice != nil {
                    safeFeedbackBar
                    Divider()
                }

                if workspace.entries.isEmpty {
                    emptyStateView
                } else {
                    StorageResultsSplitView(
                        entries: workspace.entries,
                        totalSize: workspace.totalSize,
                        highlightedNodeID: $viewModel.highlightedNodeID,
                        selectedNodeIDs: viewModel.selectedNodeIDs,
                        viewMode: $viewModel.viewMode,
                        onToggleSelection: viewModel.toggleSelection,
                        onDrillDown: { entry in
                            Task { await viewModel.drillDown(entry) }
                        },
                        onAction: handleEntryAction
                    )
                    .id(viewModel.breadcrumbs.last?.id ?? "storage-root")
                    .motionAwareTransition(.opacity)
                }

                selectionBar
            }
        } else {
            emptyStateView
        }
    }

    /// The result bar: the selection in one line, the same scan again or back to the start
    /// screen with the folder kept, and Review & Trash as the one primary action.
    private var selectionBar: some View {
        let presentation = StorageSelectionPresentation(
            selectedCount: viewModel.selectedNodeIDs.count,
            selectedBytes: viewModel.selectedBytes
        )
        return ResultBar(
            tool: "storage",
            status: presentation.isVisible
                ? String(format: String(localized: "storage.selection.count", defaultValue: "%lld selected"),
                         presentation.selectedCount) + " · " + presentation.selectedBytes.formattedBytes
                : String(localized: "resultBar.noneSelected"),
            statusIsActive: presentation.isVisible,
            sameSettings: { Task { await scanSelectedFolder() } },
            changeSettings: viewModel.returnToSetup,
            isRescanDisabled: viewModel.storageFlowState == .executing,
            primary: ResultAction(title: presentation.primaryActionTitle, identifier: "storage.review.open",
                                  isDisabled: !presentation.isVisible, bytes: presentation.selectedBytes) {
                Task { await viewModel.beginReview() }
            },
            primaryFocus: $isReviewFocused
        )
    }

    private var searchBar: some View {
        HStack {
            Image(systemName: "magnifyingglass")
                .foregroundStyle(Theme.textSecondary)
                .accessibilityHidden(true)
            StorageSearchField(text: $viewModel.searchText)
            .frame(maxWidth: .infinity, minHeight: 22)
            .accessibilityLabel(String(localized: "spaceLens.search.placeholder"))
            .accessibilityIdentifier("storage.search")
            Spacer()
        }
        .padding(.horizontal, Theme.Spacing.lg)
        .padding(.vertical, Theme.Spacing.sm)
        .background(Theme.surfaceSecondary.opacity(0.5))
    }

    private var safeFeedbackBar: some View {
        HStack(spacing: Theme.Spacing.sm) {
            if let notice = viewModel.preparationNotice {
                Image(systemName: "exclamationmark.triangle.fill")
                    .foregroundStyle(Theme.warning)
                Text(notice)
                    .lineLimit(2)
                    .accessibilityIdentifier("storage.review.leftOut")
                Spacer()
                Button {
                    viewModel.dismissPreparationNotice()
                } label: {
                    Image(systemName: "xmark")
                }
                .buttonStyle(.plain)
                .accessibilityLabel(String(localized: "common.dismiss"))
            } else if let feedback = viewModel.actionFeedback {
                Image(systemName: feedback.succeeded ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .foregroundStyle(feedback.succeeded ? Theme.success : Theme.warning)
                Text(actionFeedbackTitle(feedback))
                    .lineLimit(1)
                Spacer()
                Button {
                    viewModel.dismissActionFeedback()
                } label: {
                    Image(systemName: "xmark")
                }
                .buttonStyle(.plain)
            } else if let feedback = viewModel.exclusionFeedback {
                Image(systemName: feedback.succeeded ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .foregroundStyle(feedback.succeeded ? Theme.success : Theme.warning)
                Text(exclusionFeedbackTitle(feedback))
                    .lineLimit(1)
                Spacer()
                Button {
                    viewModel.dismissExclusionFeedback()
                } label: {
                    Image(systemName: "xmark")
                }
                .buttonStyle(.plain)
            }
        }
        .font(Theme.Font.caption)
        .padding(.horizontal, Theme.Spacing.lg)
        .padding(.vertical, Theme.Spacing.sm)
        .background(Theme.surfaceSecondary.opacity(0.5))
    }

    private func handleEntryAction(
        _ entry: FfiDiskUsageEntry,
        _ action: StorageEntryContextAction
    ) {
        onEntryAction(entry, action)
        switch action {
        case .quickLook:
            Task { await viewModel.performItemAction(nodeID: entry.nodeId, action: .quickLook) }
        case .revealInFinder:
            Task { await viewModel.performItemAction(nodeID: entry.nodeId, action: .revealInFinder) }
        case .exclude:
            _ = viewModel.requestExclusion(nodeID: entry.nodeId)
        }
    }

    private func actionFeedbackTitle(_ feedback: StorageItemActionFeedback) -> String {
        if feedback.succeeded {
            return String(
                format: String(localized: "storage.action.completed", defaultValue: "Opened %@"),
                feedback.safeLabel
            )
        }
        let reason = switch feedback.reason {
        case .notApplicable:
            String(localized: "storage.action.unavailable", defaultValue: "Action unavailable")
        case .missingAuthority:
            String(localized: "storage.action.permission", defaultValue: "Folder access is no longer available")
        case .identityChanged:
            String(localized: "storage.action.changed", defaultValue: "The item changed")
        case .inputUnavailable:
            String(localized: "storage.action.missing", defaultValue: "The item is unavailable")
        case .unsupportedType:
            String(localized: "storage.action.unsupported", defaultValue: "This item type is not supported")
        case .nativeDispatchRejected:
            String(localized: "storage.action.rejected", defaultValue: "macOS could not open the item")
        }
        return "\(feedback.safeLabel): \(reason)"
    }

    private func exclusionFeedbackTitle(_ feedback: StorageExclusionFeedback) -> String {
        switch (feedback.operation, feedback.succeeded) {
        case (.exclude, true):
            return String(
                format: String(localized: "storage.exclude.completed", defaultValue: "Excluded %@"),
                feedback.safeLabel
            )
        case (.revoke, true):
            return String(
                format: String(localized: "storage.exclusions.revoked", defaultValue: "Included %@ again"),
                feedback.safeLabel
            )
        case (.list, true):
            return ""
        case (_, false):
            return String(localized: "storage.exclusions.failed", defaultValue: "The exclusion could not be changed")
        }
    }

    private var breadcrumbBar: some View {
        HStack(spacing: 4) {
            ScrollView(.horizontal) {
                HStack(spacing: 4) {
            ForEach(Array(viewModel.breadcrumbs.enumerated()), id: \.element.id) { index, crumb in
                if index > 0 {
                    Image(systemName: "chevron.right")
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                }

                Button {
                    Task {
                        withMotionAwareAnimation(
                            .spring(response: 0.35, dampingFraction: 0.85),
                            reduceMotion: reduceMotion
                        ) {}
                        await viewModel.navigateToBreadcrumb(index)
                    }
                } label: {
                    Text(crumb.name)
                        .font(.subheadline)
                        .lineLimit(1)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .background(
                            index == viewModel.breadcrumbs.count - 1
                                ? Theme.files.opacity(0.15)
                                : Color.clear
                        )
                        .clipShape(RoundedRectangle(cornerRadius: 6))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("storage.breadcrumb")
                .accessibilityValue(index == viewModel.breadcrumbs.count - 1 ? String(localized: "storage.breadcrumb.current") : "")
            }
                }
            }
            .frame(height: 36)

            if viewModel.breadcrumbs.count > 1 {
                Button {
                    Task { await viewModel.navigateBack() }
                } label: {
                    Label(String(localized: "spaceLens.back"), systemImage: "arrow.left")
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("storage.navigate.back")
            }
        }
    }

    private var emptyStateView: some View {
        VStack(spacing: Theme.Spacing.md) {
            Spacer()
            Image(systemName: "folder.badge.questionmark")
                .font(.system(size: 40))
                .foregroundStyle(Theme.textSecondary)
                .accessibilityHidden(true)
            Text(String(localized: "spaceLens.empty.title"))
                .font(.headline)
            if !viewModel.searchText.isEmpty || viewModel.selectedCategory != nil {
                Text(String(localized: "spaceLens.empty.search"))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
            }
            Spacer()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// A scan that ended without a result, as a conclusion card: why, in plain words, and the one
    /// thing to do. Lost access asks for the folder again; any other failure offers Try Again.
    private func errorView(_ message: String) -> some View {
        let failed = if case .failed = viewModel.storageFlowState { true } else { false }
        return VStack(spacing: 0) {
            ResultSummary(
                tone: .neutral,
                conclusion: String(localized: failed ? "storage.failed.title" : "spaceLens.failed"),
                note: message,
                action: failed
                    ? ResultAction(title: String(localized: "common.tryAgain"), icon: "arrow.clockwise",
                                   identifier: "storage.error.tryAgain") { Task { await scanSelectedFolder() } }
                    : ResultAction(title: String(localized: "folderAccess.reselect"), icon: "folder",
                                   identifier: "storage.error.chooseAgain") { Task { await addSelectedFolder() } },
                identifier: "storage.error"
            ) { EmptyView() }
            .padding(Theme.Spacing.xl)
            Spacer()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func scanSelectedFolder() async {
        #if DEBUG
        if let mode = viewModel.storageFixtureMode {
            // The scripted modes scan on click, as a user would; the others are prepared at launch.
            if mode == .largeScan || mode == .scanFails {
                await viewModel.analyze(grantID: StorageFixtureService.grantID)
            } else if mode == .tree {
                await viewModel.analyze(grantID: StorageFixtureService.treeGrantID)
                viewModel.refreshStorageFixtureProbe()
            }
            return
        }
        #endif
        if let grant = selectedFolderGrant {
            selectedGrantID = grant.id
            await viewModel.analyze(grantID: grant.id)
            return
        }
        switch await appState.requestFolderAccess() {
        case .granted(let grant):
            selectedGrantID = grant.id
            await viewModel.analyze(grantID: grant.id)
        case .cancelled:
            break
        case .failed(let state):
            viewModel.presentAccessFailure(state)
        }
    }

    private func addSelectedFolder() async {
        #if DEBUG
        if viewModel.storageFixtureMode != nil {
            return
        }
        #endif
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

    static func grantChangeInvalidatesReview(
        grantID: String,
        old: [FolderAccessGrant],
        new: [FolderAccessGrant]
    ) -> Bool {
        // A grant absent before was just added for this scan; only a change to an existing grant invalidates.
        guard let previous = old.grant(for: grantID) else { return false }
        return previous != new.grant(for: grantID)
    }

    static func folderName(for path: String) -> String {
        SpaceLensViewModel.folderName(for: path)
    }

    static func formatBytes(_ bytes: UInt64) -> String {
        bytes.formattedBytes
    }

    static func formatCount(_ count: UInt64) -> String {
        SpaceLensViewModel.formatCount(count)
    }

    static func percentage(of part: UInt64, in total: UInt64) -> Double {
        SpaceLensViewModel.percentage(of: part, in: total)
    }
}

/// Same native field-editor contract as Applications Review: a result update
/// must not discard a live edit or leave the folder picker as the key view.
struct StorageSearchField: NSViewRepresentable {
    @Binding var text: String
    final class SearchField: NSTextField {
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            window?.initialFirstResponder = self
            window?.makeFirstResponder(self)
        }
    }
    final class Coordinator: NSObject, NSTextFieldDelegate {
        var text: Binding<String>
        init(text: Binding<String>) { self.text = text }
        func controlTextDidChange(_ notification: Notification) {
            guard let field = notification.object as? NSTextField else { return }
            text.wrappedValue = field.stringValue
        }
    }
    func makeCoordinator() -> Coordinator { Coordinator(text: $text) }
    func makeNSView(context: Context) -> SearchField {
        let field = SearchField()
        field.isBezeled = false; field.drawsBackground = false; field.usesSingleLineMode = true
        field.placeholderString = String(localized: "spaceLens.search.placeholder")
        field.setAccessibilityLabel(field.placeholderString)
        field.setAccessibilityIdentifier("storage.search")
        field.delegate = context.coordinator
        return field
    }
    func updateNSView(_ field: SearchField, context: Context) {
        context.coordinator.text = $text
        if field.currentEditor() == nil, field.stringValue != text { field.stringValue = text }
    }
}
