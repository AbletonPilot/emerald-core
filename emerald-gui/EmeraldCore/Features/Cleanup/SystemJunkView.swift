import SwiftUI
import EmeraldRustFFI

/// App Store System Junk workspace. The user explicitly authorizes their
/// Library folder; Rust reviews only Caches and Logs and returns opaque IDs.
struct SystemJunkView: View {
    @StateObject private var viewModel: SystemJunkViewModel
    @Environment(AppState.self) private var appState
    @State private var scanRequest: UUID?

    init(viewModel: SystemJunkViewModel? = nil) {
        _viewModel = StateObject(wrappedValue: viewModel ?? .makeDefault())
    }

    private var libraryPolicy: LibrarySelectionPolicy { Self.libraryPolicy }

    /// Same Library rule as Dev Junk, Mail and AI Workspace: the user's real
    /// ~/Library, never any folder that merely happens to be named "Library". Quick Clean uses it too.
    static var libraryPolicy: LibrarySelectionPolicy {
        #if DEBUG
        let arguments = ProcessInfo.processInfo.arguments
        if UserDefaults.standard.bool(forKey: "uiTestSystemJunkFixture") {
            // With the fixture folders the Library is already saved, as on a Mac that used the app before.
            return LibrarySelectionPolicy(allowedCanonicalPaths: arguments.contains(FixtureFolderAccessEnvironment.launchArgument)
                ? ["/fixture/Library", FixtureFolderAccessEnvironment.libraryURL.path] : ["/fixture/Library"])
        }
        if arguments.contains(SystemJunkRealIntegrationEnvironment.launchArgument),
           let index = arguments.firstIndex(of: SystemJunkRealIntegrationEnvironment.selectedLibraryPathArgument),
           arguments.indices.contains(index + 1) {
            return LibrarySelectionPolicy(allowedCanonicalPaths: [arguments[index + 1]])
        }
        #endif
        return .production()
    }

    private var selectedLibraryGrant: FolderAccessGrant? {
        appState.libraryGrant(accepting: libraryPolicy)
    }

    private var libraryAccessState: AccessState {
        if selectedLibraryGrant != nil { return .granted }
        return switch appState.folderAccessState {
        case .denied: .denied
        case .unavailable: .unavailable
        case .notRequested, .granted, .staleBookmark: .notRequested
        }
    }

    private var idlePrimaryActionTitle: String {
        if selectedLibraryGrant == nil {
            return String(localized: "systemJunk.access.chooseLibrary")
        }
        return String(localized: "common.scan")
    }

    private var idlePrimaryAction: (() async -> Void)? {
        guard selectedLibraryGrant == nil else { return nil }
        return { await requestLibraryAccess() }
    }

    var body: some View {
        ScanCleanFlowView(
            title: String(localized: "systemJunk.title"),
            scanRequest: scanRequest,
            icon: "trash.fill",
            color: Theme.Tile.cleanup,
            confirmationMessage: viewModel.confirmationMessage,
            preflightConfiguration: viewModel.preflightConfiguration(
                accessState: libraryAccessState
            ),
            destructiveActionTitle: viewModel.cleanupActionTitle,
            reviewStatusDescription: { SystemJunkReviewPresentation(review: $0).statusDescription },
            idlePrimaryActionTitle: idlePrimaryActionTitle,
            idleSubtitle: String(localized: "systemJunk.idle.description"),
            onIdlePrimaryAction: idlePrimaryAction,
            idleContent: { onPrimaryAction in
                AnyView(SystemJunkIdleWorkspace(
                    configuration: viewModel.preflightConfiguration(accessState: libraryAccessState),
                    primaryActionTitle: idlePrimaryActionTitle,
                    isPrimaryActionDisabled: selectedLibraryGrant == nil && appState.isFolderPickerPresented,
                    onPrimaryAction: onPrimaryAction
                ))
            },
            confirmationAccessIdentity: selectedLibraryGrant.map { "\($0.id):\(appState.folderAccessReplacementRevision)" },
            confirmationItems: { result, selectedCandidateIDs in
                viewModel.confirmationItems(review: result, selectedCandidateIDs: selectedCandidateIDs)
            },
            confirmationContent: { confirmation, onCancel, onConfirm in
                AnyView(SystemJunkConfirmationSheet(
                    confirmation: confirmation,
                    onCancel: onCancel,
                    onConfirm: onConfirm
                ))
            },
            selectionBytes: { result, selected in
                result.items.filter { selected.contains($0.candidateId) }.reduce(0) { $0 + $1.size }
            },
            primaryActionTitle: { _, selected in viewModel.actionTitle(selected: selected) },
            onScan: {
                try await viewModel.performScan(grantID: selectedLibraryGrant?.id)
            },
            onClean: viewModel.performClean,
            extractPaths: viewModel.selectableCandidateIDs,
            onScanWithProgress: { token in
                viewModel.performScanWithProgress(
                    grantID: selectedLibraryGrant?.id,
                    cancelToken: token
                )
            },
            onCleanWithProgress: { candidateIDs, token in
                viewModel.performCleanWithProgress(candidateIDs, cancelToken: token)
            }
        ) { result, selectedCandidateIDs in
            SystemJunkResultsContent(
                result: result,
                selectedCandidateIDs: selectedCandidateIDs,
                libraryPath: selectedLibraryGrant.flatMap { try? appState.folderAccessDisplay(for: $0.id).displayPath }
            )
        }
        .onAppear { viewModel.onOverviewReport = { [weak appState] in appState?.updateOverview(.systemJunk, with: $0) } }
        .task(id: appState.scanHandoff) {
            // From Siri or the Overview: scan now. Keyed because this screen stays mounted.
            // Without Library access nothing scans and the access request stays on screen.
            guard appState.scanHandoff?.tool == .systemJunk else { return }
            appState.scanHandoff = nil
            if selectedLibraryGrant != nil { scanRequest = UUID() }
        }
    }

    private func requestLibraryAccess() async {
        // A new grant only: replacing a saved folder picked by name could overwrite another one.
        switch await appState.requestLibraryAccess(accepting: libraryPolicy) {
        case .granted, .cancelled:
            break
        case .rejected(let message):
            appState.feedback = .error(message)
        case .failed(let state):
            appState.feedback = .error(accessFailureMessage(state))
        }
    }

    private func accessFailureMessage(_ state: AccessState) -> String {
        let key: String.LocalizationValue = switch state {
        case .notRequested: "systemJunk.access.notRequested"
        case .granted: "systemJunk.access.granted"
        case .denied: "systemJunk.access.denied"
        case .staleBookmark: "systemJunk.access.stale"
        case .unavailable: "systemJunk.access.unavailable"
        }
        return String(localized: key)
    }
}

struct SystemJunkResultsContent: View {
    let result: FfiSystemJunkReview
    @Binding var selectedCandidateIDs: Set<String>
    var libraryPath: String?
    /// App Caches (by owning app) is the main view; By type keeps the original two groups.
    /// Not persisted: UI-test runs share the app's defaults and must not change what users see.
    @State private var groupByApp = true

    @State private var expandedCategories: Set<String> = []
    /// Items whose app is unknown or running (Check first), for Select All in the By type view.
    @State private var checkFirstIDs: Set<String> = []
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    private var categoryGroups: [CategoryGroup] {
        let grouped = Dictionary(grouping: result.items) { $0.category }
        return grouped.map { category, items in
            let categoryLabel = category.systemJunkLabel
            let files = items.map { item in
                FileRowItem(
                    id: item.candidateId,
                    displayName: item.displayName,
                    locationLabel: item.locationLabel,
                    size: item.size,
                    category: categoryLabel,
                    isSafeToDelete: result.cleanupAvailable
                )
            }.sorted { $0.size > $1.size }
            return CategoryGroup(
                category: categoryLabel,
                files: files,
                totalSize: items.reduce(0) { $0 + $1.size },
                fileCount: items.reduce(0) { $0 + $1.fileCount }
            )
        }.sorted { $0.totalSize > $1.totalSize }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
            StorageCoverageBanner(
                presentation: StorageCoveragePresentation(coverage: result.coverage)
            )
            if categoryGroups.isEmpty {
                emptyState
            } else {
                summaryHeader
                reviewItemsSection
            }
        }
    }

    /// What can be cleaned in one line; choosing files below is the one thing to do, or scanning
    /// again when access changed. The file and category counts are under Details.
    private var summaryHeader: some View {
        ResultSummary(
            tone: .neutral,
            conclusion: String(format: String(localized: "systemJunk.result.found"), result.totalSize.formattedBytes),
            note: result.cleanupAvailable ? nil : String(localized: "systemJunk.review.rescanRequired"),
            nextStep: result.cleanupAvailable ? String(localized: "result.chooseBelow") : nil,
            identifier: "systemJunk.results"
        ) {
            ResultDetailLine(text: SystemJunkReviewPresentation(review: result).summary)
        }
    }

    private var reviewItemsSection: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            HStack(alignment: .firstTextBaseline) {
                Text(String(localized: "systemJunk.review.itemsTitle"))
                    .font(Theme.Font.sectionHeader)
                    .foregroundStyle(Theme.textPrimary)

                Text(Self.filesCount(result.items.reduce(0) { $0 + $1.fileCount }))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)

                Spacer()

                Picker(String(localized: "systemJunk.groupBy"), selection: $groupByApp) {
                    Text(String(localized: "systemJunk.groupBy.app")).tag(true)
                    Text(String(localized: "systemJunk.groupBy.type")).tag(false)
                }
                .pickerStyle(.segmented).labelsHidden().fixedSize()
                .accessibilityIdentifier("systemJunk.groupBy")
            }

            if groupByApp {
                AppCacheGroupsView(result: result, selectedCandidateIDs: $selectedCandidateIDs,
                                   libraryPath: libraryPath)
            } else {
                ResultHeader(
                    tool: "systemJunk", count: result.items.count, bytes: result.totalSize,
                    selectAll: result.cleanupAvailable ? SafeFirstSelectAll(entries: result.items.map {
                        .init(key: $0.candidateId, isSafe: !checkFirstIDs.contains($0.candidateId),
                              isSelected: selectedCandidateIDs.contains($0.candidateId), bytes: $0.size)
                    }, filter: .all) : nil,
                    onSelect: { selectedCandidateIDs = $0.applied(to: selectedCandidateIDs) }
                )
                LazyVStack(spacing: Theme.Spacing.sm) {
                    ForEach(categoryGroups) { group in
                        categorySection(group)
                    }
                }
            }
        }
        .task(id: result.items.map(\.candidateId)) {
            checkFirstIDs = SystemJunkViewModel.checkFirstIDs(in: result) { AppCacheGrouping.liveAppInfo($0) }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("systemJunk.review.items")
    }

    /// Nothing to clean: calm with nothing to do when every folder was read; otherwise neutral,
    /// with the grey coverage note above saying what was not read.
    private var emptyState: some View {
        let presentation = SystemJunkReviewPresentation(review: result)
        return ResultSummary(
            tone: presentation.isCompleteEmptyReview ? .calm : .neutral,
            conclusion: presentation.emptyTitle,
            note: presentation.emptyDetail,
            nextStep: presentation.isCompleteEmptyReview ? String(localized: "result.nothingToDo") : nil,
            identifier: "state.empty"
        ) { EmptyView() }
    }

    private func categorySection(_ group: CategoryGroup) -> some View {
        let isExpanded = expandedCategories.contains(group.id)
        return VStack(spacing: 0) {
            categoryHeader(group, isExpanded: isExpanded)
            if isExpanded {
                VStack(spacing: 0) {
                    ForEach(group.files) { file in
                        fileRow(file)
                        if file.id != group.files.last?.id {
                            Divider().padding(.leading, 52)
                        }
                    }
                }
                .padding(.bottom, Theme.Spacing.sm)
                .motionAwareTransition(.opacity.combined(with: .move(edge: .top)))
            }
        }
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                .fill(Theme.surfaceSecondary)
        )
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                .strokeBorder(Theme.divider, lineWidth: 1)
        )
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
    }

    private func categoryHeader(_ group: CategoryGroup, isExpanded: Bool) -> some View {
        let groupIDs = Set(group.files.map(\.id))
        let allSelected = !groupIDs.isEmpty && groupIDs.isSubset(of: selectedCandidateIDs)
        let someSelected = !allSelected && !groupIDs.isDisjoint(with: selectedCandidateIDs)
        let selectionID = group.category == FfiSystemJunkCategory.userCache.systemJunkLabel
            ? "userCache"
            : "userLog"

        return HStack(spacing: Theme.Spacing.md) {
            Toggle(isOn: Binding(
                get: { allSelected },
                set: { selectAll in
                    if selectAll {
                        selectedCandidateIDs.formUnion(groupIDs)
                    } else {
                        selectedCandidateIDs.subtract(groupIDs)
                    }
                }
            )) { EmptyView() }
            .toggleStyle(LightCheckboxStyle())
            .disabled(!result.cleanupAvailable)
            .accessibilityLabel(Text(verbatim: group.category))
            .accessibilityIdentifier("systemJunk.category.\(selectionID).selection")

            Button {
                withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                    if isExpanded {
                        expandedCategories.remove(group.id)
                    } else {
                        expandedCategories.insert(group.id)
                    }
                }
            } label: {
                HStack(spacing: Theme.Spacing.md) {
                    Image(systemName: group.category == FfiSystemJunkCategory.userCache.systemJunkLabel
                        ? "archivebox.fill"
                        : "doc.text.fill")
                        .font(.system(size: 18))
                        .foregroundStyle(Theme.cleanup)
                        .frame(width: 24, height: 24)

                    VStack(alignment: .leading, spacing: 2) {
                        Text(group.category).font(Theme.Font.cardTitle)
                        Text(Self.filesCount(group.fileCount))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                    }

                    Spacer()
                    SizeLabel(bytes: group.totalSize, style: .compact)
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(Theme.textSecondary)
                        .frame(width: 20, height: 20)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(group.category)
            .accessibilityHint(String(localized: isExpanded
                ? "common.a11y.doubleTapCollapse"
                : "common.a11y.doubleTapExpand"))
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.lg)
        .hoverHighlight()
        .overlay(alignment: .leading) {
            if someSelected {
                Rectangle().fill(Theme.cleanup.opacity(0.6)).frame(width: 3)
            }
        }
        .accessibilityElement(children: .contain)
    }

    /// Every file the cleanup removes, not the number of folders listed.
    static func filesCount(_ count: UInt64) -> String {
        String.localizedStringWithFormat(String(localized: String.LocalizationValue(
            count == 1 ? "common.filesCount.singular" : "common.filesCount"
        )), Int(clamping: count))
    }

    private func fileRow(_ file: FileRowItem) -> some View {
        JunkFileRow(
            file: file,
            isSelected: Binding(
                get: { selectedCandidateIDs.contains(file.id) },
                set: { selected in
                    if selected {
                        selectedCandidateIDs.insert(file.id)
                    } else {
                        selectedCandidateIDs.remove(file.id)
                    }
                }
            ),
            selectable: result.cleanupAvailable
        )
    }
}

extension FfiSystemJunkCategory {
    var systemJunkLabel: String {
        switch self {
        case .userCache: String(localized: "systemJunk.category.userCache")
        case .userLog: String(localized: "systemJunk.category.userLog")
        }
    }
}

struct CategoryGroup: Identifiable {
    let category: String
    let files: [FileRowItem]
    let totalSize: UInt64
    var fileCount: UInt64 = 0

    var id: String { category }
}

#Preview("System Junk") {
    SystemJunkView()
        .environment(AppState(productBuildMode: .development))
        .frame(width: 1100, height: 720)
}
