import AppKit
import SwiftUI
import EmeraldRustFFI

// MARK: - SimilarImagesView

/// Perceptual-hash based similar image finder with group thumbnails,
/// threshold slider, explicit duplicate selection, and batch deletion.
///
/// Flow: idle → scanning → loaded → cleaning → completed → error
struct SimilarImagesView: View {

    // MARK: - State

    @StateObject private var viewModel: SimilarImagesViewModel
    @State private var selectedGrantID: String?
    /// What the running cleanup was asked to clean, for its count-up.
    @State private var cleaningBytes: UInt64 = 0
    @State private var areScanIssuesExpanded = false
    @FocusState private var isReviewFocused: Bool
    @AccessibilityFocusState(for: .voiceOver) private var isReviewAccessibilityFocused: Bool
    @Environment(AppState.self) private var appState
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    init() {
        _viewModel = StateObject(wrappedValue: SimilarImagesViewModel.makeDefault())
    }

    init(viewModel: SimilarImagesViewModel) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var flowState: SimilarImagesViewModel.FlowState { viewModel.flowState }

    private var announcementPhase: ScanAnnouncementPhase {
        switch flowState {
        case .idle, .accessRequired: return .idle
        case .scanning: return .scanning
        case .cancelled: return .stopped
        case .loaded: return .finished(nil)
        case .cleaning: return .cleaning
        case .completed: return .cleaned
        case .error: return .failed
        }
    }
    private var scanResult: FfiSimilarImagesResult? { viewModel.scanResult }
    private var selectedCandidateIDs: Set<String> { viewModel.selectedCandidateIDs }
    private var sortOrder: SimilarImagesViewModel.SortOrder { viewModel.sortOrder }
    private var threshold: Double { viewModel.threshold }
    private var grantedFolders: [FolderAccessGrant] {
        appState.folderChoices(for: .similarImages, selected: selectedGrantID)
    }
    private var selectedFolderGrant: FolderAccessGrant? {
        if let selectedGrantID,
           let selected = grantedFolders.first(where: { $0.id == selectedGrantID }) {
            return selected
        }
        return grantedFolders.first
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
                GeometryReader { geometry in
                    VStack(spacing: 0) {
                        header
                        Divider()
                        Group {
                            switch flowState {
                            case .idle:      EmptyView()
                            case .scanning:  scanningView
                            case .cancelled: cancelledView
                            case .loaded:    loadedView
                            case .cleaning:  cleaningView
                            case .completed: completedView
                            case .error:     errorView
                            case .accessRequired(let state): accessRecoveryView(state)
                            }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                    .frame(
                        width: geometry.size.width,
                        height: geometry.size.height,
                        alignment: .top
                    )
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Theme.surfacePrimary)
#if DEBUG
        .overlay(alignment: .topLeading) {
            if viewModel.isUITestFixtureReady {
                Color.clear
                    .frame(width: 1, height: 1)
                    .accessibilityElement()
                    .accessibilityIdentifier("similarImages-fixture-ready")
                    .accessibilityLabel("fixture-ready")
            }
        }
#endif
        .onChange(of: appState.folderAccessGrants) { _, grants in
            viewModel.validateFolderAccess(grants)
        }
        .onChange(of: appState.folderAccessReplacementRevision) { _, _ in
            viewModel.invalidateFolderAccess()
        }
        .environment(\.scannedFolderID, selectedFolderGrant?.id)
        .announcesScan(announcementPhase, tool: String(localized: "similarImages.title"))
        .sheet(item: Binding(
            get: { viewModel.confirmation },
            set: { if $0 == nil { viewModel.cancelConfirmation() } }
        ), onDismiss: {
            if viewModel.canEditReview && !selectedCandidateIDs.isEmpty {
                isReviewFocused = true
                isReviewAccessibilityFocused = true
            }
        }) { frozen in
            DuplicatePreviewSheet(
                files: frozen.files,
                totalBytes: frozen.totalBytes,
                actionTitle: viewModel.deletionModeTitle,
                mode: viewModel.deletionMode,
                actionIcon: "trash.fill",
                warning: viewModel.deletionModeWarning,
                title: String(localized: "similarImages.preview.title"),
                subtitle: String(format: String(localized: frozen.files.count == 1
                    ? "similarImages.preview.subtitle.one" : "similarImages.preview.subtitle"),
                                 Int64(frozen.files.count), frozen.totalBytes.formattedBytes),
                confirmationIdentifier: "similarImages.confirmTrash",
                onCancel: { viewModel.cancelConfirmation(id: frozen.id) },
                onConfirm: {
                    cleaningBytes = frozen.totalBytes
                    Task { await viewModel.executeCleanup(confirmationID: frozen.id) }
                }
            )
            .frame(width: 640, height: min(560, max(320, 236 + CGFloat(frozen.files.count) * 48)))
            .modifier(SimilarImagesConfirmationQuitPolicy())
        }
    }

    // MARK: - Header

    private var header: some View {
        ScreenHeader(icon: SidebarSection.similarImages.icon, tint: Theme.Tile.files,
                     title: String(localized: "similarImages.title"),
                     subtitle: String(localized: "similarImages.workspace.subtitle"))
        .padding(.horizontal, Theme.Spacing.xl)
        .padding(.top, Theme.Spacing.xl)
        .padding(.bottom, Theme.Spacing.lg)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("similarImages.results.heading")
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
                    localized: "similarImages.workspace.settings.title",
                    defaultValue: "Scan settings"
                ))
                    .font(Theme.Font.cardTitle)
                Text(String(
                    localized: "similarImages.workspace.settings.detail",
                    defaultValue: "Choose a saved folder and adjust how closely photos must match."
                ))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }

            Spacer(minLength: Theme.Spacing.lg)

            VStack(alignment: .trailing, spacing: Theme.Spacing.md) {
                folderSelectionControls

                HStack {
                    Text(String(localized: "similarImages.threshold.label"))
                        .font(.subheadline)
                        .foregroundStyle(Theme.textSecondary)
                    Text("\(Int(threshold))")
                        .font(.subheadline.bold())
                        .monospacedDigit()
                    Text(SimilarImagesViewModel.thresholdLabel(for: threshold))
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                }

                Slider(value: $viewModel.threshold, in: SimilarImagesViewModel.thresholdRange, step: 1)
                    .frame(width: 280)
                    .tint(Theme.files)
                    .accessibilityIdentifier("similarImages.threshold")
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
        .accessibilityIdentifier("similarImages.scanSettings")
    }

    // MARK: - Scanning View

    private var scanningView: some View {
        ScrollView {
            StateCard(
                title: String(localized: "similarImages.scanning.title"),
                detail: String(localized: "similarImages.scanning.detail"),
                secondary: StateCardAction(title: String(localized: "Cancel"), identifier: "similarImages.scan.cancel",
                                           isCancel: true) { viewModel.cancelScan() }
            ) {
                ScanHero(color: Theme.emerald, size: 148) {
                    ProgressRing(progress: nil, lineWidth: 8, size: 80, color: Theme.accent)
                }
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("similarImages.scanning")
    }

    // MARK: - Loaded View

    private var loadedView: some View {
        VStack(spacing: 0) {
            if let result = scanResult {
                if result.excludedCount > 0 {
                    ExcludedItemsNotice(count: result.excludedCount)
                        .padding(.horizontal, Theme.Spacing.lg)
                        .padding(.vertical, Theme.Spacing.xs)
                }
                if viewModel.allImagesFailed {
                    allImagesFailedView(result: result)
                } else if result.groups.isEmpty
                            && (viewModel.hasScanFailures || viewModel.hasFileLimitReached) {
                    qualifiedEmptyResultView(result: result)
                } else if result.groups.isEmpty {
                    emptyResultView
                } else {
                    if viewModel.hasScanFailures || viewModel.hasFileLimitReached {
                        coveragePanel(result: result)
                    }
                    summaryBar(result: result)
                    Divider()
                    toolbar(result: result)
                    keeperStatus
                    Divider()
                    groupList(result: result)
                        .frame(maxHeight: .infinity)
                        .layoutPriority(1)
                    actionBar  // the bar draws its own top line
                }
            }
        }
        .overlay(alignment: .topLeading) {
            VStack(spacing: 0) {
                Color.clear
                    .frame(width: 1, height: 1)
                    .accessibilityElement()
                    .accessibilityIdentifier("similarImages.selectionCount")
                    .accessibilityLabel(String(selectedCandidateIDs.count))
                if scanResult?.groups.contains(where: { $0.images.contains(where: \.isKeeper) }) == true {
                    Color.clear
                        .frame(width: 1, height: 1)
                        .accessibilityElement()
                        .accessibilityIdentifier("similarImages.visibleKeeper")
                        .accessibilityLabel("keeper-visible")
                }
#if DEBUG
                Color.clear
                    .frame(width: 1, height: 1)
                    .accessibilityElement()
                    .accessibilityIdentifier("similarImages.thumbnailCount")
                    .accessibilityLabel(String(viewModel.thumbnailDataByCandidateID.count))
#endif
            }
        }
    }

    /// Nothing could be read: neutral (nothing was changed), scanning again as the one thing to do
    /// and each unread image under Details. A folder over the limit keeps its own panel above.
    private func allImagesFailedView(result: FfiSimilarImagesResult) -> some View {
        VStack(spacing: 0) {
            if viewModel.hasFileLimitReached { coveragePanel(result: result) }
            ResultSummary(
                tone: .neutral,
                conclusion: String(localized: "similarImages.allImagesFailed.title"),
                note: String(localized: "similarImages.allImagesFailed.message"),
                action: ResultAction(title: String(localized: "similarImages.scanIssues.rescan"), icon: "arrow.clockwise",
                                     identifier: "similarImages.scanIssues.rescan",
                                     isDisabled: !viewModel.canRescan(isFolderPickerPresented: appState.isFolderPickerPresented)) {
                    Task { await viewModel.rescan(isFolderPickerPresented: appState.isFolderPickerPresented) }
                },
                identifier: "similarImages.allImagesFailed.summary"
            ) {
                ForEach(Array(result.issues.enumerated()), id: \.offset) { _, issue in
                    ResultDetailLine(text: "\(issue.displayName) · \(issue.reason.displayText)")
                }
                if viewModel.unlistedScanProblemCount > 0 {
                    ResultDetailLine(text: String(format: String(localized: "similarImages.scanIssues.more"),
                                                  viewModel.unlistedScanProblemCount))
                }
            }
            .padding(.horizontal, Theme.Spacing.xl)
            .padding(.vertical, Theme.Spacing.xs)
            Spacer()
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("similarImages.allImagesFailed")
    }

    /// Nothing similar among what was read; what was not read is said in the panel above.
    private func qualifiedEmptyResultView(result: FfiSimilarImagesResult) -> some View {
        VStack(spacing: 0) {
            coveragePanel(result: result)
            ResultSummary(
                tone: .neutral,
                conclusion: String(localized: "similarImages.partialEmpty.title"),
                note: String(localized: viewModel.hasFileLimitReached
                    ? "similarImages.scanLimit.empty.message"
                    : "similarImages.partialEmpty.message"),
                identifier: "similarImages.partialEmpty"
            ) { EmptyView() }
            .padding(.horizontal, Theme.Spacing.xl)
            .padding(.vertical, Theme.Spacing.xs)
            Spacer()
        }
    }

    private func coveragePanel(result: FfiSimilarImagesResult) -> some View {
        // What could not be read is a grey note, not a warning: nothing was changed.
        let accent: Color = Theme.textSecondary
        let titleKey: String.LocalizationValue
        if viewModel.hasFileLimitReached {
            titleKey = "similarImages.scanLimit.title"
        } else if viewModel.allImagesFailed {
            titleKey = "similarImages.scanIssues.allFailed.title"
        } else {
            titleKey = "similarImages.scanIssues.partial.title"
        }
        let processedCount = result.totalImagesScanned
            .addingReportingOverflow(result.totalImagesFailed).partialValue
        return VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            HStack(alignment: .center, spacing: Theme.Spacing.sm) {
                Image(systemName: "info.circle")
                    .foregroundStyle(accent)
                    .accessibilityHidden(true)
                Text(String(localized: titleKey))
                    .font(Theme.Font.cardTitle)
                    .foregroundStyle(Theme.textPrimary)
                Spacer(minLength: 0)
                if viewModel.hasFileLimitReached {
                    Text(String(
                        format: String(
                            localized: "similarImages.scanLimit.summary",
                            defaultValue: "%1$llu processed · limit %2$llu"
                        ),
                        processedCount,
                        result.fileLimit
                    ))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .monospacedDigit()
                    .fixedSize(horizontal: true, vertical: false)
                    .accessibilityIdentifier("similarImages.scanLimit.summary")
                }
            }

            if viewModel.hasFileLimitReached {
                Text(String(
                    localized: "similarImages.scanLimit.instruction",
                    defaultValue: "Choose a smaller folder to scan every eligible image."
                ))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
            }

            if viewModel.hasScanFailures {
                VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                    HStack(alignment: .center, spacing: Theme.Spacing.md) {
                        Text(String(
                            format: String(
                                localized: "similarImages.scanIssues.summary",
                                defaultValue: "%1$llu checked · %2$llu could not be checked"
                            ),
                            result.totalImagesScanned,
                            viewModel.scanProblemCount
                        ))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                        .monospacedDigit()
                        .fixedSize(horizontal: true, vertical: false)
                        .accessibilityIdentifier("similarImages.scanIssues.summary")

                        Spacer(minLength: 0)

                        Button {
                            areScanIssuesExpanded.toggle()
                        } label: {
                            HStack(spacing: Theme.Spacing.xs) {
                                Image(systemName: areScanIssuesExpanded ? "chevron.down" : "chevron.right")
                                    .font(.caption.weight(.semibold))
                                Text(String(localized: "similarImages.scanIssues.disclosure"))
                                    .font(.subheadline)
                            }
                            .frame(minHeight: 24)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .tint(accent)
                        .fixedSize(horizontal: true, vertical: false)
                        .accessibilityIdentifier("similarImages.scanIssues.disclosure")
                    }

                    if areScanIssuesExpanded {
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                                ForEach(Array(result.issues.enumerated()), id: \.offset) { _, issue in
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(issue.displayName)
                                            .font(.subheadline.weight(.medium))
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                        Text(issue.reason.displayText)
                                            .font(Theme.Font.caption)
                                            .foregroundStyle(Theme.textSecondary)
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .accessibilityElement(children: .combine)
                                    .accessibilityIdentifier("similarImages.scanIssues.issue")
                                }
                                if viewModel.unlistedScanProblemCount > 0 {
                                    Text(String(
                                        format: String(localized: "similarImages.scanIssues.more"),
                                        viewModel.unlistedScanProblemCount
                                    ))
                                    .font(Theme.Font.caption)
                                    .foregroundStyle(Theme.textSecondary)
                                }
                            }
                            .padding(.vertical, Theme.Spacing.xs)
                        }
                        .frame(height: 96)
                        .accessibilityIdentifier("similarImages.scanIssues.list")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }

            HStack(spacing: Theme.Spacing.md) {
                Spacer(minLength: 0)
                if viewModel.hasFileLimitReached {
                    Button {
                        Task { await chooseSmallerFolder() }
                    } label: {
                        Label(
                            String(localized: "similarImages.scanLimit.chooseFolder"),
                            systemImage: "folder.badge.plus"
                        )
                        .fixedSize(horizontal: true, vertical: false)
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.accent)
                    .disabled(viewModel.isRequestingFolderAccess || appState.isFolderPickerPresented)
                    .accessibilityIdentifier("similarImages.scanLimit.chooseFolder")
                } else {
                    Button {
                        Task {
                            await viewModel.rescan(
                                isFolderPickerPresented: appState.isFolderPickerPresented
                            )
                        }
                    } label: {
                        Label(
                            String(localized: "similarImages.scanIssues.rescan"),
                            systemImage: "arrow.clockwise"
                        )
                    }
                    .buttonStyle(.bordered)
                    .disabled(!viewModel.canRescan(
                        isFolderPickerPresented: appState.isFolderPickerPresented
                    ))
                    .accessibilityIdentifier("similarImages.scanIssues.rescan")
                }
            }
        }
        .padding(Theme.Spacing.sm)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                .fill(Theme.textPrimary.opacity(0.04))
        )
        .padding(.horizontal, Theme.Spacing.xl)
        .padding(.vertical, Theme.Spacing.xs)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(viewModel.hasFileLimitReached
            ? "similarImages.scanLimit"
            : "similarImages.scanIssues")
    }

    // MARK: - Empty Result

    /// Nothing similar: calm, scanning again as an optional step.
    private var emptyResultView: some View {
        VStack(spacing: 0) {
            ResultSummary(
                tone: .calm,
                conclusion: String(localized: "similarImages.empty.title"),
                // Most photos live in the Photos library, which is never opened here.
                note: String(localized: "similarImages.empty.message") + "\n" + String(localized: "similarImages.empty.photosApp"),
                nextStep: String(localized: "result.nothingToDo"),
                identifier: "similarImages.empty"
            ) { EmptyView() }
            .padding(Theme.Spacing.xl)
            Spacer()
            resultBar(status: String(localized: "result.nothingToDo"))
        }
    }

    // MARK: - Summary Bar

    /// What the scan found in one line; choosing photos below is the one thing to do. How the
    /// keeper works, the counts and the Trash note are under Details.
    private func summaryBar(result: FfiSimilarImagesResult) -> some View {
        ResultSummary(
            tone: .neutral,
            conclusion: String(format: String(localized: "similarImages.result.found"),
                               result.totalRecoverableSize.formattedBytes),
            nextStep: String(localized: "result.chooseBelow"),
            identifier: "similarImages.results.primaryMetric"
        ) {
            ResultDetailLine(text: String(localized: "similarImages.results.detail"))
            HStack(spacing: Theme.Spacing.md) {
                SummaryPill(label: String(localized: "similarImages.summary.groups"),
                            value: "\(result.totalGroups)", icon: "rectangle.stack.fill")
                SummaryPill(label: String(localized: "similarImages.summary.images"),
                            value: "\(result.totalSimilarImages)", icon: "photo.fill")
                SummaryPill(label: String(localized: "similarImages.summary.scanTime"),
                            value: "\(result.scanDurationMs)ms", icon: "clock.fill")
            }
            ResultDetailLine(text: String(localized: "similarImages.results.capacityAfterTrash"))
        }
        .padding(.horizontal, Theme.Spacing.xl)
        .padding(.vertical, Theme.Spacing.xs)
    }

    // MARK: - Toolbar

    /// Purge's header: what the list holds, Select All (every image but the keepers) and the sort.
    private func toolbar(result: FfiSimilarImagesResult) -> some View {
        let selectable = viewModel.selectableCandidateIDs
        return ResultHeader(
            tool: "similarImages", count: selectable.count, bytes: result.totalRecoverableSize,
            selectAll: SafeFirstSelectAll(entries: selectable.sorted().map {
                .init(key: $0, isSafe: true, isSelected: selectedCandidateIDs.contains($0), bytes: 0)
            }, filter: .all),
            onSelect: { $0.select.isEmpty ? viewModel.deselectAll() : viewModel.selectAllDuplicates() },
            sortOptions: SimilarImagesViewModel.SortOrder.allCases.map { ResultSortOption(id: $0.rawValue, title: $0.displayName) },
            selectedSort: Binding(get: { viewModel.sortOrder.rawValue },
                                  set: { if let order = SimilarImagesViewModel.SortOrder(rawValue: $0) { viewModel.setSortOrder(order) } })
        )
        .padding(.horizontal)
        .padding(.vertical, 8)
        .disabled(!viewModel.canEditReview)
    }

    private var keeperStatus: some View {
        HStack(spacing: Theme.Spacing.sm) {
            if viewModel.isChangingKeeper {
                ProgressView().controlSize(.small)
                Text(String(localized: "similarImages.keeper.changing"))
            } else {
                Text(viewModel.keeperNotice ?? String(localized: "similarImages.keeper.caveat"))
            }
            Spacer(minLength: 0)
        }
        .font(Theme.Font.caption)
        .foregroundStyle(Theme.textSecondary)
        .padding(.horizontal)
        .padding(.bottom, Theme.Spacing.sm)
        .accessibilityIdentifier("similarImages.keeper.status")
    }

    // MARK: - Group List

    private func groupList(result: FfiSimilarImagesResult) -> some View {
        ScrollView {
            VStack(spacing: 8) {
                ForEach(viewModel.reviewedGroups) { reviewed in
                    SimilarImageGroupCard(
                        group: reviewed.group,
                        reason: reviewed.metadata.reason,
                        reviewID: viewModel.review?.reviewId ?? "",
                        isBusy: viewModel.isChangingKeeper,
                        isExpanded: viewModel.expandedGroups.contains(reviewed.id),
                        selectedCandidateIDs: viewModel.selectedCandidateIDs,
                        thumbnailDataByCandidateID: viewModel.thumbnailDataByCandidateID,
                        onRequestThumbnail: { candidateID in
                            await viewModel.loadThumbnail(candidateID: candidateID)
                        },
                        onToggleExpand: {
                            withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                                viewModel.toggleGroupExpansion(reviewed.id)
                            }
                        },
                        onToggleSelection: { viewModel.toggleSelection(candidateID: $0) },
                        onChooseKeeper: { id in Task { await viewModel.chooseKeeper(candidateID: id) } }
                    )
                }
            }
            .padding()
        }
        .accessibilityIdentifier("similarImages.results.list")
    }

    // MARK: - Action Bar

    private var actionBar: some View {
        resultBar(
            status: selectedCandidateIDs.isEmpty
                ? String(localized: "similarImages.results.noneSelected") : selectedImagesSummary,
            statusIsActive: !selectedCandidateIDs.isEmpty,
            primary: ResultAction(title: reviewTrashTitle, icon: "checkmark.shield.fill",
                                  identifier: "similarImages.reviewTrash",
                                  isDisabled: selectedCandidateIDs.isEmpty || !viewModel.canEditReview,
                                  bytes: viewModel.selectedBytesTotal) {
                viewModel.requestClean()
            },
            identifier: "similarImages.results.actionBar"
        )
    }

    // MARK: - Cleaning View

    private var cleaningView: some View {
        CleaningProgressView(plannedBytes: cleaningBytes, fraction: nil,
                             status: String(localized: "similarImages.deleting.detail"))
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
            resultBar(status: viewModel.cleanupResult.map { CleanSummary($0).completionTitle }
                ?? String(localized: "scanFlow.status.done"))
        }
        .accessibilityElement(children: .contain)
        .overlay(alignment: .topLeading) {
            Text(verbatim: "files=\(viewModel.cleanupResult?.filesDeleted ?? 0);mode=trash")
                .frame(width: 1, height: 1)
                .foregroundStyle(.clear)
                .accessibilityIdentifier("similarImages.completedContract")
                .accessibilityLabel(Text(verbatim: "files=\(viewModel.cleanupResult?.filesDeleted ?? 0);mode=trash"))
                .accessibilityValue(Text(verbatim: "files=\(viewModel.cleanupResult?.filesDeleted ?? 0);mode=trash"))
        }
    }

    // MARK: - Error View

    private func accessRecoveryView(_ state: AccessState) -> some View {
        let title: String.LocalizationValue
        let detail: String.LocalizationValue
        switch state {
        case .staleBookmark:
            title = "similarImages.access.stale.title"
            detail = "similarImages.access.stale.detail"
        case .unavailable:
            title = "similarImages.access.unavailable.title"
            detail = "similarImages.access.unavailable.detail"
        case .notRequested, .denied, .granted:
            title = "similarImages.access.required.title"
            detail = "similarImages.access.required.detail"
        }
        return VStack(spacing: 16) {
            Spacer()
            Image(systemName: "folder.badge.questionmark")
                .font(.system(size: 48))
                .foregroundStyle(Theme.files)
                .accessibilityHidden(true)
            Text(String(localized: title))
                .font(.title3.bold())
            Text(String(localized: detail))
                .font(.subheadline)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
            Button(String(localized: "similarImages.access.chooseAgain")) {
                Task {
                    if let grantID = await viewModel.recoverFolderAccess(using: {
                        let existingGrantID = appState.folderAccessGrants.first {
                            $0.id == selectedGrantID
                        }?.id
                        return await appState.requestFolderAccess(replacingGrantID: existingGrantID)
                    }) {
                        selectedGrantID = grantID
                    }
                }
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.accent)
            .disabled(viewModel.isRequestingFolderAccess || appState.isFolderPickerPresented)
            .accessibilityIdentifier("similarImages.access.chooseAgain")
            Text(String(localized: "similarImages.access.noDeletion"))
                .font(.footnote)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
            Spacer()
        }
        .padding(24)
    }

    private var cancelledView: some View {
        VStack(spacing: 20) {
            Spacer()
            Image(systemName: "stop.circle")
                .font(.system(size: 48))
                .foregroundStyle(Theme.textSecondary)
                .accessibilityHidden(true)
            Text(String(localized: "similarImages.scan.cancelled"))
                .font(.title3.bold())
                .multilineTextAlignment(.center)
            Button(String(localized: "similarImages.scanAgain")) {
                Task {
                    guard viewModel.flowState == .cancelled else { return }
                    await scanSelectedFolder()
                }
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.accent)
            .disabled(viewModel.isRequestingFolderAccess || appState.isFolderPickerPresented)
            .accessibilityIdentifier("similarImages.cancelled.rescan")
            Spacer()
        }
        .padding(24)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("similarImages.cancelled")
    }

    /// A scan that did not finish changed nothing: a plain conclusion, what to check, and the
    /// way back to the setup screen. "Scan Again" alone repeated the same failing scan.
    private var errorView: some View {
        VStack(spacing: 0) {
            if case .error(let failure) = flowState {
                ResultSummary(
                    tone: .neutral,
                    conclusion: failure.title,
                    note: failure.message,
                    identifier: "similarImages.error"
                ) { EmptyView() }
                .padding(Theme.Spacing.xl)
                Spacer()
                ResultBar(tool: "similarImages", status: failure.title,
                          sameSettings: {
                              Task {
                                  await viewModel.retryFailedScan(
                                      grants: appState.folderAccessGrants,
                                      isFolderPickerPresented: appState.isFolderPickerPresented
                                  )
                              }
                          },
                          changeSettings: viewModel.restartFlow,
                          isRescanDisabled: viewModel.isRequestingFolderAccess || appState.isFolderPickerPresented)
            } else {
                Spacer()
            }
        }
    }

    /// The bar under every Similar Images result: the same scan again, or back to the setup screen
    /// with the folder and similarity kept; the screen's one primary action, if any.
    private func resultBar(status: String, statusIsActive: Bool = false, primary: ResultAction? = nil,
                           identifier: String? = nil) -> some View {
        ResultBar(tool: "similarImages", status: status, statusIsActive: statusIsActive,
                  sameSettings: { Task { await viewModel.rescan(isFolderPickerPresented: appState.isFolderPickerPresented) } },
                  changeSettings: viewModel.restartFlow,
                  isRescanDisabled: !viewModel.canRescan(isFolderPickerPresented: appState.isFolderPickerPresented),
                  primary: primary,
                  primaryFocus: $isReviewFocused,
                  primaryAccessibilityFocus: $isReviewAccessibilityFocused,
                  identifier: identifier)
    }

    // MARK: - Subview Helpers

    private var reviewTrashTitle: String {
        let format = selectedCandidateIDs.count == 1
            ? String(localized: "similarImages.results.reviewTrash.one")
            : String(localized: "similarImages.results.reviewTrash")
        return String(format: format, Int64(selectedCandidateIDs.count))
    }

    private var selectedImagesSummary: String {
        let format = selectedCandidateIDs.count == 1
            ? String(localized: "similarImages.selected.one")
            : String(localized: "similarImages.selected")
        return String(
            format: format,
            selectedCandidateIDs.count,
            viewModel.selectedBytesTotal.formattedBytes
        )
    }

    @ViewBuilder
    private var folderSelectionControls: some View {
        if usesFixtureFolder {
            Label("Selected Test Folder", systemImage: "folder.fill")
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
        } else if grantedFolders.isEmpty {
            Label(String(localized: "folderAccess.none"), systemImage: "folder.badge.questionmark")
                .foregroundStyle(Theme.textSecondary)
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
                    viewModel.invalidateReview()
                    selectedGrantID = newID
                    if changed { Task { await scanSelectedFolder() } }
                }),
                label: appState.folderAccessLabel(for:),
                onAdd: { Task { await addSelectedFolder() } }
            )
            .accessibilityIdentifier("similarImages.folderMenu")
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
            selectedGrantID = grant.id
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

    private func chooseSmallerFolder() async {
        let currentGrantID = selectedFolderGrant?.id
        let replacingGrantID: String?
        if let currentGrantID,
           appState.folderAccessGrants.contains(where: { $0.id == currentGrantID }) {
            replacingGrantID = currentGrantID
        } else {
            replacingGrantID = nil
        }
        if let grantID = await viewModel.chooseSmallerFolder(
            using: {
                await appState.requestFolderAccess(replacingGrantID: replacingGrantID)
            },
            isFolderPickerPresented: appState.isFolderPickerPresented
        ) {
            selectedGrantID = grantID
        }
    }
}

// MARK: - SimilarImageGroupCard

struct SimilarImageGroupCard: View {
    let group: FfiSimilarImageGroup
    let reason: SimilarImageKeeperReason
    let reviewID: String
    let isBusy: Bool
    let isExpanded: Bool
    let selectedCandidateIDs: Set<String>
    let thumbnailDataByCandidateID: [String: Data]
    let onRequestThumbnail: (String) async -> Void
    let onToggleExpand: () -> Void
    let onToggleSelection: (String) -> Void
    let onChooseKeeper: (String) -> Void

    private var bestImage: FfiSimilarImageInfo? { group.images.first(where: \.isKeeper) }
    private var bestFileName: String {
        guard let best = bestImage else { return "Unknown" }
        return best.displayName
    }

    var body: some View {
        VStack(spacing: 0) {
            cardHeader
            if isExpanded {
                Divider()
                    .padding(.horizontal)
                imageGrid
            }
        }
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.surfaceSecondary))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Color.primary.opacity(0.06), lineWidth: 1))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("similarImages.group")
    }

    // MARK: - Header

    private var cardHeader: some View {
        Button(action: onToggleExpand) {
            HStack(spacing: 10) {
                Image(systemName: "photo.on.rectangle")
                    .font(.title3)
                    .foregroundStyle(Theme.files)
                    .frame(width: 28)

                VStack(alignment: .leading, spacing: 2) {
                    Text(bestFileName)
                        .font(.subheadline.bold())
                        .lineLimit(1)
                    Text(String(format: String(localized: "similarImages.group.count"), group.images.count))
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)
                }

                Spacer()

                Text(group.recoverableSize.formattedBytes)
                    .font(.caption.bold())
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(Capsule().fill(Theme.danger.opacity(0.1)))
                    .foregroundStyle(Theme.danger)

                let groupSelected = group.images.filter { selectedCandidateIDs.contains($0.candidateId) }.count
                if groupSelected > 0 {
                    Text("\(groupSelected)")
                        .font(.caption2.bold())
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Circle().fill(Theme.accent.opacity(0.15)))
                        .foregroundStyle(Theme.accentText)
                }

                Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                    .font(.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isBusy)
        .accessibilityLabel(String(format: String(localized: "similarImages.a11y.group"), bestFileName, group.images.count, group.recoverableSize.formattedBytes))
    }

    // MARK: - Image Grid

    private var imageGrid: some View {
        LazyVGrid(
            columns: [GridItem(.adaptive(minimum: 210, maximum: 300), spacing: Theme.Spacing.md)],
            alignment: .leading,
            spacing: Theme.Spacing.md
        ) {
            ForEach(group.images, id: \.candidateId) { img in
                let isBest = img.isKeeper
                SimilarImageRow(
                    image: img,
                    reason: reason,
                    reviewID: reviewID,
                    isBusy: isBusy,
                    isBest: isBest,
                    isSelected: selectedCandidateIDs.contains(img.candidateId),
                    thumbnailData: thumbnailDataByCandidateID[img.candidateId],
                    onRequestThumbnail: onRequestThumbnail,
                    onToggle: { onToggleSelection(img.candidateId) },
                    onChooseKeeper: { onChooseKeeper(img.candidateId) }
                )
            }
        }
        .padding(Theme.Spacing.md)
    }
}

// MARK: - SimilarImageRow

struct SimilarImageRow: View {
    let image: FfiSimilarImageInfo
    let reason: SimilarImageKeeperReason
    let reviewID: String
    let isBusy: Bool
    let isBest: Bool
    let isSelected: Bool
    let thumbnailData: Data?
    let onRequestThumbnail: (String) async -> Void
    let onToggle: () -> Void
    let onChooseKeeper: () -> Void

    @State private var isHovered = false

    private var dimensions: String { "\(image.width)×\(image.height)" }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            selectableThumbnail
            Text(image.displayName)
                .font(.subheadline.bold())
                .lineLimit(1)
                .truncationMode(.middle)
            HStack(spacing: Theme.Spacing.sm) {
                Text(dimensions)
                Text(image.size.formattedBytes)
                Spacer(minLength: 0)
            }
            .font(.caption)
            .foregroundStyle(Theme.textSecondary)
            keeperControl
        }
        .padding(Theme.Spacing.sm)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(rowBackground))
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .strokeBorder(isSelected ? Theme.danger.opacity(0.65) : Theme.divider,
                              lineWidth: isSelected ? 2 : 1)
        )
        .onHover { isHovered = $0 }
        .task(id: reviewID + ":" + image.candidateId) {
            await onRequestThumbnail(image.candidateId)
        }
        .accessibilityElement(children: isBest ? .combine : .contain)
        .accessibilityIdentifier(isBest ? "similarImages.keeperRow" : "similarImages.removableRow")
        .accessibilityLabel(rowAccessibilityLabel)
    }

    private var rowBackground: Color {
        if isBest { return Theme.success.opacity(0.08) }
        if isSelected { return Theme.danger.opacity(0.10) }
        // The light hover tint other rows use: underPageBackground is mid-grey in Light and reads as disabled.
        return isHovered ? Theme.surfaceSecondary : Theme.surfacePrimary
    }

    private var rowAccessibilityLabel: String {
        let status = String(localized: isBest ? "similarImages.a11y.keep"
            : (isSelected ? "similarImages.a11y.selected" : "similarImages.a11y.similar"))
        let label = String(format: String(localized: "similarImages.a11y.image"),
                           image.displayName, dimensions, image.size.formattedBytes, status)
        return label + (isBest ? ". " + reason.displayText : "")
    }

    private var selectableThumbnail: some View {
        ZStack(alignment: .topTrailing) {
            thumbnail
            if isBest {
                Label(String(localized: "similarImages.badge.keep"), systemImage: "star.fill")
                    .font(.caption2.bold())
                    .padding(.horizontal, 8)
                    .padding(.vertical, 5)
                    .background(.ultraThickMaterial, in: Capsule())
                    .foregroundStyle(Theme.success)
                    .padding(Theme.Spacing.sm)
            } else {
                Button(action: onToggle) {
                    Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                        .font(.title2)
                        .foregroundStyle(isSelected ? Theme.dangerFill : Color.white)
                        .shadow(color: .black.opacity(0.55), radius: 3)
                }
                .buttonStyle(.plain)
                .disabled(isBusy)
                .padding(Theme.Spacing.sm)
                .accessibilityLabel(String(localized: isSelected
                    ? "similarImages.a11y.deselect" : "similarImages.a11y.selectForTrash"))
                .accessibilityIdentifier("similarImages.candidate.selection")
            }
        }
    }

    @ViewBuilder
    private var keeperControl: some View {
        if isBest {
            Text(reason.displayText)
                .font(.caption)
                .foregroundStyle(Theme.success)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("similarImages.keeper.reason")
        } else {
            Button(String(localized: "similarImages.keeper.choose"), action: onChooseKeeper)
                .buttonStyle(.bordered)
                .secondaryButtonLabel()
                .controlSize(.small)
                .disabled(isBusy)
                .accessibilityIdentifier("similarImages.keeper.choose")
        }
    }

    @ViewBuilder
    private var thumbnail: some View {
        Group {
            if let thumbnailData, let image = NSImage(data: thumbnailData) {
                Image(nsImage: image)
                    .resizable()
                    .scaledToFill()
                    .accessibilityHidden(true)
            } else {
                ZStack {
                    Theme.surfaceTertiary
                    Image(systemName: "photo")
                        .font(.system(size: 30))
                        .foregroundStyle(Theme.files.opacity(0.75))
                }
                .accessibilityHidden(true)
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: 132)
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.sm, style: .continuous))
        // Cropping is visual only; oversized fill must not intercept header clicks.
        // Selection remains on the separate sibling button in selectableThumbnail.
        .allowsHitTesting(false)
    }
}

/// This sheet only reviews a pending selection; quitting must not execute it.
/// Cleanup consumes the confirmation before starting work, so this policy
/// is confined to the pre-execution presentation, not the application's work.
private struct SimilarImagesConfirmationQuitPolicy: ViewModifier {
    func body(content: Content) -> some View {
        if #available(macOS 15.4, *) {
            content.presentationPreventsAppTermination(false)
        } else {
            content
        }
    }
}

extension SimilarImageKeeperReason {
    var displayText: String {
        switch self {
        case .highestResolution: String(localized: "similarImages.keeper.highestResolution")
        case .largerSameResolution: String(localized: "similarImages.keeper.largerSameResolution")
        case .tiedNeedsComparison: String(localized: "similarImages.keeper.tiedNeedsComparison")
        case .chosenByUser: String(localized: "similarImages.keeper.chosenByUser")
        }
    }
}

extension FfiSimilarImageFailureReason {
    var displayText: String {
        switch self {
        case .readFailed: String(localized: "similarImages.scanIssues.reason.readFailed")
        case .changedOrUnavailable:
            String(localized: "similarImages.scanIssues.reason.changedOrUnavailable")
        case .decodeFailed: String(localized: "similarImages.scanIssues.reason.decodeFailed")
        }
    }
}
