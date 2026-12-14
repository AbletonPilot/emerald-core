import SwiftUI
import EmeraldRustFFI

/// Dev Junk owns the asynchronous picker-to-review transition so a freshly
/// granted Library is bound to the first scan, before confirmation is possible.
struct DevJunkView: View {
    @Environment(AppState.self) private var appState
    @StateObject private var viewModel: DevJunkViewModel
    @State private var externalGrants: [String: String]
    /// What the running cleanup was asked to clean, for its count-up.
    @State private var cleaningBytes: UInt64 = 0
    @State private var showScopes = false
    @State private var accessMessage: String?
    @State private var mode: Mode = .caches
    @State private var projects: DevProjectsViewModel = {
        #if DEBUG
        if DevProjectsFixture.isActive { return DevProjectsFixture.makeViewModel() }
        #endif
        return DevProjectsViewModel()
    }()

    enum Mode: Hashable {
        case caches, projects
    }

    init(viewModel: DevJunkViewModel? = nil) {
        _viewModel = StateObject(wrappedValue: viewModel ?? .makeDefault())
        _externalGrants = State(initialValue: TestProcessIsolation.appStorage.dictionary(forKey: Self.externalStorageKey) as? [String: String] ?? [:])
    }

    static var externalStorageKey: String {
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains(DevJunkRealIntegrationEnvironment.launchArgument) {
            return DevJunkRealIntegrationEnvironment.externalStorageKey
        }
        #endif
        return "appStore.devJunk.externalGrants.v1"
    }

    private var libraryPolicy: LibrarySelectionPolicy {
        #if DEBUG
        let arguments = ProcessInfo.processInfo.arguments
        if arguments.contains(DevJunkRealIntegrationEnvironment.launchArgument),
           let index = arguments.firstIndex(of: "-uiTestRealDevJunkFolderPath"), arguments.indices.contains(index + 1) {
            return LibrarySelectionPolicy(allowedCanonicalPaths: [arguments[index + 1]])
        }
        #endif
        return .production()
    }

    private var libraryGrantID: String? {
        appState.libraryGrant(accepting: libraryPolicy)?.id
    }

    private var scopes: [DevJunkScope] {
        let library = libraryGrantID.map {
            [DevJunkScope(grantID: $0, externalCategory: nil,
                accessRevision: appState.folderAccessReplacementRevision)]
        } ?? []
        return library + Self.externalScopes(appState: appState, grants: externalGrants)
    }

    /// Developer caches outside Library: the folder chosen for one, else the home grant's own
    /// location (skipped quietly when that tool is not installed). Quick Clean reads the same.
    static func externalScopes(appState: AppState, grants: [String: String]) -> [DevJunkScope] {
        DevJunkCategory.external.compactMap { category in
            if let id = grants[category], appState.isGranted(id),
               (try? appState.folderAccessDisplay(for: id)) != nil {
                return DevJunkScope(grantID: id, externalCategory: category,
                    accessRevision: appState.folderAccessReplacementRevision)
            }
            // The home grant covers every cache folder in home: read it there, never ask again.
            guard let location = homeCacheLocation(category, appState: appState) else { return nil }
            return DevJunkScope(grantID: location.id, externalCategory: category,
                accessRevision: appState.folderAccessReplacementRevision, optional: true)
        }
    }

    private func homeCacheLocation(_ category: String) -> FolderAccessGrant? {
        Self.homeCacheLocation(category, appState: appState)
    }

    private static func homeCacheLocation(_ category: String, appState: AppState) -> FolderAccessGrant? {
        guard let path = DevJunkCategory.externalPaths[category], path.hasPrefix("~/") else { return nil }
        return appState.homeLocation(String(path.dropFirst(2)))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            ScreenHeader(
                icon: "hammer.fill",
                tint: Theme.Tile.cleanup,
                title: String(localized: "devjunk.title"),
                subtitle: String(localized: mode == .projects ? "devprojects.subtitle" : "devjunk.status.idle"),
                info: String(localized: mode == .projects ? "devprojects.intro" : "devjunk.selectedSafety"),
                infoIdentifier: "devJunk.info"
            ) {
                HStack(spacing: Theme.Spacing.sm) {
                    EmeraldButton(title: String(localized: "devjunk.history"), icon: "clock.arrow.circlepath",
                                  style: .secondary, size: .small) { appState.showCleanupHistory() }
                        .accessibilityIdentifier("devJunk.history")
                    if mode == .caches {
                        EmeraldButton(title: String(localized: "devjunk.scope.manage"), icon: "folder.badge.gearshape",
                                      style: .secondary, size: .small) { showScopes.toggle() }
                            .disabled(viewModel.isBusy || appState.isFolderPickerPresented)
                    }
                }
            }
            Picker(String(localized: "devjunk.mode"), selection: $mode) {
                Text(String(localized: "devjunk.mode.caches")).tag(Mode.caches)
                Text(String(localized: "devjunk.mode.projects")).tag(Mode.projects)
            }
            .pickerStyle(.segmented).labelsHidden().fixedSize()
            .disabled(viewModel.isBusy || projects.isBusy)
            .accessibilityIdentifier("devJunk.mode")
            if mode == .projects {
                DevProjectsPanel(viewModel: projects)
            } else {
                cachesContent
            }
        }
        .padding(Theme.Spacing.xl)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .sheet(item: Binding(get: { viewModel.confirmation }, set: { if $0 == nil { viewModel.cancelConfirmation() } })) { confirmation in
            SystemJunkConfirmationSheet(confirmation: confirmation,
                onCancel: { viewModel.cancelConfirmation(id: confirmation.id) },
                onConfirm: {
                    cleaningBytes = confirmation.logicalBytes ?? 0
                    Task { await viewModel.executeCleanup(scopes: scopes, confirmationID: confirmation.id) }
                })
        }
        .announcesScan({
            switch viewModel.flowState {
            case .idle: return .idle
            case .scanning: return .scanning
            case .loaded: return .finished(nil)
            case .cleaning: return .cleaning
            case .completed: return .cleaned
            }
        }(), tool: String(localized: "sidebar.item.devJunk"))
        .onAppear { viewModel.onOverviewReport = { [weak appState] in appState?.updateOverview(.devJunk, with: $0) } }
        .task(id: appState.scanHandoff) {
            // From the Overview or AI Workspace: scan now rather than open on an empty screen. Keyed
            // because this screen stays mounted. Without Library access nothing scans and no picker opens.
            guard appState.scanHandoff?.tool == .devJunk else { return }
            appState.scanHandoff = nil
            // Same rule as System Junk: anything but a running scan or clean, or a review with a selection.
            let busy = viewModel.flowState == .scanning || viewModel.flowState == .cleaning
                || (viewModel.flowState == .loaded && !viewModel.selectedIDs.isEmpty)
            if libraryGrantID != nil, !busy { await scan() }
        }
        .onChange(of: scopes) { _, current in viewModel.updateScopes(current) }
        .onDisappear { viewModel.stop(); viewModel.cancelConfirmation() }
    }

    /// Library developer caches (the original Dev Junk view).
    @ViewBuilder
    private var cachesContent: some View {
        if let accessMessage { Text(accessMessage).foregroundStyle(Theme.warning) }
        if showScopes { scopeManagement }
        switch viewModel.flowState {
        case .idle:
            ScrollView {
                StateCard(
                    title: String(localized: libraryGrantID == nil
                        ? "systemJunk.preflight.status.permission" : "systemJunk.preflight.status.ready"),
                    detail: String(localized: libraryGrantID == nil
                        ? "systemJunk.access.notRequested" : "systemJunk.preflight.safety.scan.detail"),
                    primary: StateCardAction(
                        title: String(localized: libraryGrantID == nil ? "devjunk.chooseAndScan" : "common.scan"),
                        icon: libraryGrantID == nil ? "folder.badge.plus" : "magnifyingglass",
                        identifier: "devJunk.scan",
                        isDisabled: viewModel.isBusy || appState.isFolderPickerPresented,
                        isDefault: true
                    ) { Task { await scan() } },
                    extra: AnyView(libraryChip)
                ) {
                    HeroEmblem(symbol: "hammer.fill", tint: Theme.Tile.cleanup)
                }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxWidth: .infinity)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("devJunk.idle")
        case .cleaning:
            CleaningProgressView(plannedBytes: cleaningBytes, fraction: nil,
                                 stop: StateCardAction(title: String(localized: "scanFlow.cleaning.stop"),
                                                       identifier: "devJunk.stop") { viewModel.stop() })
        case .scanning:
            ScrollView {
                StateCard(
                    title: String(localized: "devjunk.status.scanning"),
                    secondary: StateCardAction(title: String(localized: "scanFlow.cleaning.stop"),
                                               identifier: "devJunk.stop") { viewModel.stop() }
                ) {
                    ScanHero(color: Theme.emerald, size: 148) {
                        ProgressRing(progress: nil, lineWidth: 8, size: 80, color: Theme.accent)
                    }
                }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxWidth: .infinity)
        case .loaded:
            results
        case .completed:
            if let summary = viewModel.summary {
                VStack(spacing: 0) {
                    ScrollView {
                        CleanupResultView(summary: summary, title: summary.completionTitle)
                    }
                    resultBar(status: summary.completionTitle)
                }
            }
        }
    }

    /// The Library this tool reads, as a fact rather than a sentence.
    @ViewBuilder
    private var libraryChip: some View {
        if let path = libraryGrantID.flatMap({ try? appState.folderAccessDisplay(for: $0).displayPath }) {
            StatusChip(icon: "checkmark.shield", text: path, tint: Theme.success)
                .textSelection(.enabled)
                .accessibilityIdentifier("devJunk.library.path")
        }
    }

    /// The bar under every Dev Junk result: the same scan again, or back to the start screen with
    /// the folders kept; the screen's one primary action, if any.
    private func resultBar(status: String, statusIsActive: Bool = false, primary: ResultAction? = nil) -> some View {
        ResultBar(tool: "devJunk", status: status, statusIsActive: statusIsActive,
                  sameSettings: { Task { await scan() } },
                  changeSettings: viewModel.returnToSetup,
                  isRescanDisabled: viewModel.isBusy || appState.isFolderPickerPresented,
                  primary: primary)
            // Out of this screen's padding: flush with the window, where every tool keeps its bar.
            .padding([.horizontal, .bottom], -Theme.Spacing.xl)
    }

    /// How the selection goes: caches deleted at once, a "Check first" category to the Trash.
    private var cleanTitle: String {
        let selected = viewModel.rows.filter { viewModel.selectedIDs.contains($0.id) }
        let trash = selected.filter { DevJunkCategory.safety($0.item.categoryId) == .checkFirst }.count
        let key: String.LocalizationValue = trash == 0
            ? "resultBar.action.delete"
            : (trash == selected.count ? "resultBar.action.trash" : "resultBar.action.clean")
        return String(format: String(localized: key), selected.count)
    }

    private var results: some View {
        let paths = rootDisplayPaths
        return VStack(spacing: Theme.Spacing.md) {
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                    resultSummary
                    DevCacheGroups(viewModel: viewModel, location: { location(for: $0, paths: paths) })
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            resultBar(
                status: ResultBar.selection(count: viewModel.selectedIDs.count, bytes: viewModel.selectedBytesTotal),
                statusIsActive: viewModel.hasSelection,
                // The screen's one primary action; it only opens the frozen confirmation.
                primary: ResultAction(title: cleanTitle, icon: "trash.fill", identifier: "devJunk.clean",
                                      isDisabled: !viewModel.hasSelection,
                                      bytes: viewModel.selectedBytesTotal) {
                    appState.refreshFolderAccess()
                    viewModel.updateScopes(scopes)
                    let currentPaths = rootDisplayPaths
                    viewModel.requestClean(locations: Dictionary(uniqueKeysWithValues: viewModel.rows.map {
                        ($0.id, location(for: $0, paths: currentPaths))
                    }))
                }
            )
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("devJunk.results")
    }

    /// What was found in one line; folders that could not be read are a grey note, with the
    /// reasons and the scope sentence under Details.
    private var resultSummary: some View {
        let found = viewModel.rows.reduce(UInt64(0)) { $0 &+ $1.item.size }
        let coverage = viewModel.roots.map { StorageCoveragePresentation(coverage: $0.review.coverage) }
        let incomplete = !viewModel.scanFailures.isEmpty || coverage.contains(where: \.isVisible)
        return ResultSummary(
            tone: viewModel.rows.isEmpty ? .calm : .neutral,
            conclusion: viewModel.rows.isEmpty ? String(localized: "devjunk.result.none")
                : String(format: String(localized: "devjunk.result.found"), found.formattedBytes),
            note: incomplete ? String(localized: "result.note.someUnchecked") : nil,
            nextStep: viewModel.rows.isEmpty ? String(localized: "result.nothingToDo") : String(localized: "result.chooseBelow"),
            identifier: "devJunk.result"
        ) {
            ForEach(Array(viewModel.scanFailures.enumerated()), id: \.offset) { _, message in
                ResultDetailLine(text: message)
            }
            ForEach(FfiScanIssueReason.plainLabels(coverage.flatMap(\.issueReasons)), id: \.self) { label in
                ResultDetailLine(text: label)
            }
            if appState.homeGrant() == nil {
                ResultDetailLine(text: String(localized: "devjunk.scope.unscanned"))
            }
        }
    }

    private var scopeManagement: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                ForEach(DevJunkCategory.external, id: \.self) { category in
                    HStack {
                        VStack(alignment: .leading) {
                            Text(DevJunkCategory.label(category))
                            Text(DevJunkCategory.externalPaths[category] ?? "")
                                .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                            Text(externalGrants[category].flatMap { try? appState.folderAccessDisplay(for: $0).displayPath }
                                 ?? String(localized: homeCacheLocation(category) == nil
                                    ? "devjunk.scope.notScanned" : "devjunk.scope.viaHome"))
                                .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                        }
                        Spacer()
                        if externalGrants[category] != nil || homeCacheLocation(category) == nil {
                            Button(String(localized: "folderAccess.choose")) { Task { await chooseExternal(category) } }
                        }
                        if externalGrants[category] != nil {
                            Button(String(localized: "devjunk.scope.remove")) {
                                externalGrants.removeValue(forKey: category)
                                TestProcessIsolation.appStorage.set(externalGrants, forKey: Self.externalStorageKey)
                                viewModel.updateScopes(scopes)
                            }
                        }
                    }
                }
            }
        }.frame(maxHeight: 180).disabled(viewModel.isBusy || appState.isFolderPickerPresented)
    }

    /// The saved folder with the longest path that holds an original location.
    private var rootDisplayPaths: [UUID: String] {
        Dictionary(uniqueKeysWithValues: viewModel.roots.map {
            ($0.id, (try? appState.folderAccessDisplay(for: $0.scope.grantID).displayPath) ?? "")
        })
    }

    private func location(for row: DevJunkRow, paths: [UUID: String]) -> String {
        let path = paths[row.rootID] ?? ""
        return row.item.locationLabel.isEmpty || row.item.locationLabel == "."
            ? path : path + "/" + row.item.locationLabel
    }

    private func scan() async {
        accessMessage = nil
        if libraryGrantID == nil {
            switch await appState.requestLibraryAccess(accepting: libraryPolicy) {
            case .granted: break
            case .rejected(let message): accessMessage = message; return
            case .cancelled: return
            case .failed: accessMessage = String(localized: "systemJunk.access.unavailable"); return
            }
        }
        // Read the post-picker identities now, in the same action that starts scanning.
        viewModel.updateScopes(scopes)
        await viewModel.startScan(scopes: scopes)
    }

    private func chooseExternal(_ category: String) async {
        viewModel.cancelConfirmation()
        switch await appState.requestFolderAccess() {
        case .granted(let grant):
            externalGrants[category] = grant.id
            TestProcessIsolation.appStorage.set(externalGrants, forKey: Self.externalStorageKey)
            viewModel.updateScopes(scopes)
        case .cancelled: break
        case .failed: accessMessage = String(localized: "systemJunk.access.unavailable")
        }
    }
}
