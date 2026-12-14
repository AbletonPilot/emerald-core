import SwiftUI
import EmeraldRustFFI

/// Unified App Store Applications workspace for inventory, safe removal
/// planning, and official update handoff.
///
/// Its information hierarchy follows the current Applications pattern: scan
/// once, review installed apps and related resources, then hand operations to
/// an owner the App Store build is actually allowed to use.
///
/// State for the All Apps surface (header overview, list, search/sort,
/// uninstall + update flows, bulk-select) lives in
/// ``ApplicationsViewModel``. This view owns the VM as a `@StateObject`
/// and forwards tabs / feedback / `@AppStorage` mirrors into it.
struct ApplicationsView: View {

    // MARK: - Tab

    enum Tab: String, CaseIterable, Identifiable {
        case inventory = "Inventory"
        case observations = "Observations"
        case updates = "Updates"

        var id: String { rawValue }

        var icon: String {
            switch self {
            case .inventory:  return "square.grid.2x2"
            case .observations: return "clock.arrow.circlepath"
            case .updates:    return "arrow.triangle.2.circlepath"
            }
        }

        var localizedName: String {
            switch self {
            case .inventory:  return String(localized: "applications.workspace.tab.inventory")
            case .observations: return String(localized: "applications.observations.title")
            case .updates:    return String(localized: "applications.tab.updates")
            }
        }
    }

    // MARK: - State

    /// Initial tab to show — set by navigation from sidebar.
    let initialTab: Tab

    @State private var selectedTab: Tab = .inventory
    @State private var showsCapabilityDetails = false
    @StateObject private var vm: ApplicationsViewModel
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    @Environment(AppState.self) private var appState

    init(initialTab: Tab = .inventory) {
        self.initialTab = initialTab
#if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-uiTestApplicationsFixture") {
            _vm = StateObject(wrappedValue: .makeUITestFixture())
        } else {
            _vm = StateObject(wrappedValue: ApplicationsViewModel())
        }
#else
        _vm = StateObject(wrappedValue: ApplicationsViewModel())
#endif
    }

    // MARK: - Body

    var body: some View {
        GeometryReader { proxy in
            VStack(spacing: 0) {
                overviewHeader
                tabBar
                Divider()
                tabContent
                    .frame(minHeight: 0, maxHeight: .infinity)
            }
            // NavigationSplitView otherwise accepts the inventory ScrollView's
            // full ideal height and vertically centres a ~2,000pt workspace in
            // an 800pt window. Pinning to the proposal keeps the header, tabs,
            // sidebar, and list inside the visible product window.
            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .top)
            .clipped()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Theme.surfacePrimary)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("applications.workspace")
        .onAppear {
            selectedTab = initialTab
            vm.onOverviewReport = { [weak appState] in appState?.updateOverview(.applications, with: $0) }
        }
        .task {
#if DEBUG
            guard !ProcessInfo.processInfo.arguments.contains("-uiTestApplicationsFixture") else { return }
#endif
            await vm.loadAll()
        }
        .task(id: appState.applicationsSearch) {
            // Arrived from Shortcuts or Finder: show that app. Keyed because this screen stays mounted.
            guard let search = appState.applicationsSearch else { return }
            appState.applicationsSearch = nil
            selectedTab = .inventory
            vm.searchText = search
        }
        .onChange(of: vm.feedbackEvent) { _, event in
            // Bridge VM feedback into the global toast surface, then
            // consume the event so the next emission re-fires this
            // closure even if the message text repeats.
            guard let event else { return }
            switch event {
            case .success(let m): appState.feedback = .success(m)
            case .error(let m):   appState.feedback = .error(m)
            }
            vm.feedbackEvent = nil
        }
        .onChange(of: appState.folderAccessGrants) { _, grants in
            vm.invalidateRelatedScanIfGrantMissing(Set(grants.filter { $0.state == .granted }.map(\.id)))
        }
        .onChange(of: appState.folderAccessReplacementRevision) { _, _ in
            vm.invalidateRelatedScan()
        }
    }

    // MARK: - Overview Header

    private var overviewHeader: some View {
        VStack(spacing: Theme.Spacing.md) {
            ScreenHeader(
                icon: "square.grid.2x2.fill",
                tint: Theme.Tile.applications,
                title: String(localized: "applications.title"),
                subtitle: String(localized: "applications.workspace.subtitle")
            )

            // While loading, the same row as a placeholder: one spinner (the list's) and no jump.
            HStack(spacing: Theme.Spacing.xl) {
                overviewStat(
                    value: vm.inventoryState == .failed ? "—" : "\(vm.totalApps)",
                    label: String(localized: "applications.overview.totalApps"),
                    icon: "app.fill"
                )
                overviewStat(
                    value: vm.inventoryState == .failed ? "—" : vm.totalDiskUsage.formattedBytes,
                    label: String(localized: "applications.overview.diskUsage"),
                    icon: "internaldrive"
                )
                overviewStat(
                    value: vm.isLoading ? "—" : "\(vm.updatesAvailable)",
                    label: String(localized: "applications.overview.updates"),
                    icon: "arrow.down.circle",
                    highlight: vm.updatesAvailable > 0
                )
                overviewStat(
                    value: vm.isLoading ? "—" : lastCheckLabel(vm.lastCheckTimestamp),
                    label: String(localized: "applications.overview.lastCheck"),
                    icon: "clock"
                )
            }
            .padding(.top, Theme.Spacing.xs)
            .redacted(reason: vm.overviewLoaded ? [] : .placeholder)
            .accessibilityHidden(!vm.overviewLoaded)
            .accessibilityIdentifier("applications.workspace.overview")


            capabilityNotice
            inventoryStatusNotice
        }
        .padding(Theme.Spacing.lg)
        .padding(.top, Theme.Spacing.sm)
    }

    /// A list that is incomplete, changed or missing: neutral (nothing is wrong with the Mac),
    /// with Refresh as the one thing to do.
    @ViewBuilder
    private var inventoryStatusNotice: some View {
        switch vm.inventoryState {
        case .partial, .changed, .failed:
            ResultSummary(
                tone: .neutral,
                conclusion: inventoryStatusTitle,
                note: inventoryStatusDetail,
                action: ResultAction(title: String(localized: "applications.inventory.refresh", defaultValue: "Refresh"),
                                     icon: "arrow.clockwise", identifier: "applications.inventory.refresh",
                                     isDisabled: vm.isLoading, isPrimary: vm.inventoryState != .partial) {
                    Task { await vm.loadAll() }
                },
                identifier: "applications.inventory.status.\(String(describing: vm.inventoryState))"
            ) { EmptyView() }
        case .loading, .complete:
            EmptyView()
        }
    }

    private var inventoryStatusTitle: String {
        switch vm.inventoryState {
        case .partial:
            return String(localized: "applications.inventory.partial.title", defaultValue: "Some app details are unavailable")
        case .changed:
            return String(localized: "applications.inventory.changed.title", defaultValue: "Application inventory changed")
        case .failed:
            return String(localized: "applications.inventory.failed.title", defaultValue: "Applications could not be loaded")
        case .loading, .complete:
            return ""
        }
    }

    private var inventoryStatusDetail: String {
        switch vm.inventoryState {
        case .partial:
            if vm.inventoryScanStatus == .partial {
                return String(localized: "applications.inventory.coverage.partial")
            }
            return String(localized: "applications.inventory.partial.detail", defaultValue: "The app list is usable, but usage metadata is incomplete.")
        case .changed:
            return String(localized: "applications.inventory.changed.detail", defaultValue: "An app moved or was replaced after this list was created. Refresh before continuing.")
        case .failed:
            return String(localized: "applications.inventory.failed.detail", defaultValue: "Check access and refresh the inventory.")
        case .loading, .complete:
            return ""
        }
    }

    /// One button for the whole row, so the keyboard focus ring wraps the label instead of
    /// sitting apart on a disclosure triangle.
    private var capabilityNotice: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            Button {
                withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                    showsCapabilityDetails.toggle()
                }
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: showsCapabilityDetails ? "chevron.down" : "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .frame(width: 10)
                        .accessibilityHidden(true)
                    Label(String(localized: "applications.workspace.capability.title"), systemImage: "hand.raised")
                }
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
            .accessibilityHint(Text(String(localized: showsCapabilityDetails ? "common.a11y.collapse" : "common.a11y.expand")))

            if showsCapabilityDetails {
                Text(String(localized: "applications.workspace.capability.detail"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 16)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("applications.workspace.capability")
    }

    private func overviewStat(
        value: String,
        label: String,
        icon: String,
        highlight: Bool = false
    ) -> some View {
        HStack(spacing: 6) {
            Image(systemName: icon)
                .font(Theme.Font.caption)
                .foregroundStyle(highlight ? Theme.warning : .secondary)
            Text(value)
                .font(.system(size: 13, weight: .semibold, design: .rounded))
                .foregroundStyle(highlight ? Theme.warning : .primary)
            Text(label)
                .font(.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .frame(minWidth: 80)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(label): \(value)")
    }

    /// Render the last-check timestamp as a relative string ("5 min
    /// ago") or the localized "Never" sentinel when the engine has
    /// no record. Lives in the view because `RelativeDateTimeFormatter`
    /// is pure presentation.
    private func lastCheckLabel(_ ts: UInt64) -> String {
        guard ts > 0 else { return String(localized: "applications.overview.lastCheck.never") }
        let date = Date(timeIntervalSince1970: TimeInterval(ts))
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .abbreviated
        return formatter.localizedString(for: date, relativeTo: .now)
    }

    // MARK: - Tab Bar

    private var tabBar: some View {
        HStack(spacing: 2) {
            ForEach(Tab.allCases) { tab in
                tabButton(tab)
            }
        }
        .padding(.horizontal, Theme.Spacing.lg)
        .padding(.bottom, Theme.Spacing.xs)
    }

    private func tabButton(_ tab: Tab) -> some View {
        Button {
            withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                selectedTab = tab
            }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: tab.icon)
                    .font(.system(size: 12))
                Text(tab.localizedName)
                    .font(.system(size: 13, weight: .medium))

                if tab == .updates && vm.updatesAvailable > 0 {
                    Text("\(vm.updatesAvailable)")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(Theme.warning, in: Capsule())
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(
                selectedTab == tab
                    ? Theme.applications.opacity(0.12)
                    : Color.clear,
                in: RoundedRectangle(cornerRadius: 8)
            )
            .foregroundStyle(selectedTab == tab ? Theme.applications : .secondary)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(tab.localizedName)
        .accessibilityAddTraits(selectedTab == tab ? .isSelected : [])
        .accessibilityIdentifier("applications.workspace.tab.\(tab.rawValue.lowercased())")
    }

    // MARK: - Tab Content

    @ViewBuilder
    private var tabContent: some View {
        switch selectedTab {
        case .inventory:
            AllAppsTabView(vm: vm)
        case .observations:
            ApplicationObservationsView(vm: vm)
        case .updates:
            ApplicationsUpdatesTabView(vm: vm)
        }
    }
}

// MARK: - All Apps Tab

/// Past observations are not installed apps or proof of global removal.
private struct ApplicationObservationsView: View {
    @ObservedObject var vm: ApplicationsViewModel
    @State private var query = ""

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Text(String(localized: "applications.observations.explanation"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                TextField(String(localized: "applications.observations.search"), text: $query)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityLabel(String(localized: "applications.observations.search"))
                .accessibilityIdentifier("applications.observations.search")
                Button(String(localized: "applications.inventory.refresh")) {
                    Task { await vm.reloadApps() }
                }
                .disabled(vm.inventoryState == .loading)
                .accessibilityIdentifier("applications.observations.refresh")
            }
            if vm.inventoryState == .loading {
                ProgressView(String(localized: "applications.scanning"))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if vm.ownerHistoryState == nil {
                ContentUnavailableView(
                    String(localized: "applications.observations.unavailable"),
                    systemImage: "exclamationmark.triangle"
                )
            } else {
                Text(vm.ownerHistoryNotice)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("applications.observations.storage")
                Text(String(format: String(localized: "applications.observations.count"), vm.ownerObservations.count))
                    .font(Theme.Font.caption)
                if vm.ownerObservations.isEmpty {
                    ContentUnavailableView(
                        String(localized: vm.ownerHistoryState == .saved || vm.ownerHistoryState == .sessionOnly
                               ? "applications.observations.empty" : "applications.observations.unavailable"),
                        systemImage: "clock.arrow.circlepath"
                    )
                } else if vm.filteredOwnerObservations(matching: query).isEmpty {
                    ContentUnavailableView.search(text: query)
                } else {
                    List {
                        ForEach(vm.filteredOwnerObservations(matching: query), id: \.ownerId) { observation in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(observation.name).font(Theme.Font.cardTitle)
                                Text(observation.bundleId)
                                    .font(Theme.Font.caption)
                                    .foregroundStyle(Theme.textSecondary)
                                    .textSelection(.enabled)
                                Text(observation.presence.observationDescription)
                                    .font(Theme.Font.caption)
                                if vm.canReviewHistoricalData(observation) {
                                    Button(String(localized: "applications.historical.open")) {
                                        vm.requestHistoricalData(observation)
                                    }
                                    .accessibilityIdentifier("applications.historical.open.\(observation.ownerId)")
                                }
                            }
                            .padding(.vertical, Theme.Spacing.xs)
                            .accessibilityElement(children: .contain)
                            .accessibilityIdentifier("applications.observations.row.\(observation.ownerId)")
                        }
                    }
                    .accessibilityIdentifier("applications.observations.list")
                }
            }
        }
        .padding(Theme.Spacing.lg)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("applications.observations")
        .sheet(isPresented: Binding(
            get: { vm.historicalSelection != nil },
            set: { if !$0 { vm.dismissHistoricalData() } }
        )) {
            if let owner = vm.historicalSelection {
                HistoricalApplicationDataSheet(owner: owner, vm: vm)
            }
        }
    }
}

/// Inventory grid/list with search, sort, details and explicit selection.
/// Only layout is local; identity and selection remain in the parent VM.
struct AllAppsTabView: View {
    @ObservedObject var vm: ApplicationsViewModel
    @Environment(AppState.self) private var appState
    // Layout never owns app identity, selection or scan authority.
    @State private var showsGrid = true
    @FocusState private var searchFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            VStack(spacing: Theme.Spacing.md) {
                filterChipRow
                toolbar
            }
            .padding(Theme.Spacing.lg)
            Divider()
            ScrollView {
                VStack(spacing: Theme.Spacing.md) {
                    if vm.isLoading && vm.apps.isEmpty {
                        ProgressView(String(localized: "applications.scanning"))
                            .padding(.top, Theme.Spacing.xxl)
                    } else if vm.apps.isEmpty && (vm.inventoryState == .failed || vm.inventoryScanStatus == .partial) {
                        ResultSummary(
                            tone: .neutral,
                            conclusion: String(localized: "applications.inventory.failed.title"),
                            note: String(localized: "applications.inventory.coverage.partial"),
                            action: ResultAction(title: String(localized: "applications.inventory.refresh", defaultValue: "Refresh"),
                                                 icon: "arrow.clockwise", identifier: "applications.inventory.unavailable.refresh",
                                                 isDisabled: vm.isLoading) {
                                Task { await vm.loadAll() }
                            },
                            identifier: "applications.inventory.unavailable"
                        ) { EmptyView() }
                    } else if vm.filteredApps.isEmpty {
                        ContentUnavailableView.search(text: vm.searchText)
                            .padding(.top, Theme.Spacing.xxl)
                    } else {
                        if showsGrid { appGrid } else { appList }
                    }
                }
                .padding(Theme.Spacing.lg)
            }
            .accessibilityIdentifier("applications.inventory.items")
            if vm.selectionMode {
                Divider()
                bulkActionBar.padding(Theme.Spacing.sm)
            }
        }
        .background(keyboardShortcutSink)
        .sheet(item: Binding(
            get: { vm.selection },
            set: { selection in
                if let selection {
                    vm.selection = selection
                } else {
                    vm.dismissDetail()
                }
            }
        )) { sel in
            AppDetailSheet(
                app: sel.app,
                updateInfo: vm.updateIndex[sel.app.bundleId],
                isRunning: vm.runningBundles.contains(sel.app.bundleId),
                isUninstalling: vm.uninstallingBundle == sel.app.inventoryId,
                isUpdating: vm.updatingBundle == sel.app.bundleId,
                onUpdate: {
                    Task { await vm.runUpdate(sel.app) }
                },
                onUninstall: {
                    vm.dismissDetail()
                },
                allowsUninstall: false,
                onRevealInFinder: {
                    Task { await vm.revealInFinder(sel.app) }
                },
                allowsOpen: false,
                relatedScanViewModel: vm
            )
            .environment(appState)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("applications.inventory")
        // Give the newly mounted detail pane an explicit keyboard entry point.
        // Without it, Tab after sidebar activation can loop only in the sidebar.
        // This runs on entry, not on search, sorting, or inventory updates.
        .onAppear { searchFocused = true }
    }

    // MARK: - Keyboard shortcuts

    /// Invisible button row that anchors keyboard shortcuts (⌘A
    /// select-all, Esc exit-selection-mode). Hidden from layout but
    /// reachable via the system menu.
    @ViewBuilder
    private var keyboardShortcutSink: some View {
        ZStack {
            Button {
                if vm.selectionMode { vm.selectAll() }
            } label: { EmptyView() }
                .keyboardShortcut(vm.selectionMode && !searchFocused
                                  ? KeyboardShortcut("a", modifiers: .command) : nil)
                .frame(width: 0, height: 0)
                .opacity(0)
            Button {
                if vm.selectionMode { vm.exitSelectionMode() }
            } label: { EmptyView() }
                .keyboardShortcut(.escape, modifiers: [])
                .frame(width: 0, height: 0)
                .opacity(0)
        }
        .accessibilityHidden(true)
    }

    // MARK: - Filter chips

    /// "All / Unused (N)" chip pair above the toolbar. Selected chip uses
    /// the Applications accent fill so it reads at a glance; the count
    /// hint on `.unused` is rendered even when zero so the user can tell
    /// at a glance "no apps abandoned" instead of guessing whether the
    /// scan ran. Hidden once the unused list is empty AND the user is
    /// already filtering by `.all` would just be noise — we always show
    /// both chips so the surface is consistent across machine states.
    private var filterChipRow: some View {
        HStack(alignment: .top, spacing: Theme.Spacing.sm) {
            // Purge's header: how many apps are listed and a chip per filter with its count. The
            // sort stays in the toolbar beside the search, as in Purge's uninstaller.
            ResultHeader(
                tool: "applications.inventory", count: vm.filteredApps.count,
                chips: [ResultChip(id: ApplicationsViewModel.AppFilter.all.rawValue,
                                   title: String(localized: "applications.filter.all"), count: vm.apps.count),
                        ResultChip(id: ApplicationsViewModel.AppFilter.unused.rawValue,
                                   title: String(localized: "applications.filter.unused"), count: vm.unusedAppCount,
                                   help: String(localized: "applications.filter.unused.help"))],
                selectedChip: Binding(get: { vm.filter.rawValue },
                                      set: { vm.filter = ApplicationsViewModel.AppFilter(rawValue: $0) ?? .all })
            )

            HStack(spacing: 2) {
                layoutButton(grid: true)
                layoutButton(grid: false)
            }
            .padding(3)
            .background(Theme.surfaceSecondary, in: RoundedRectangle(cornerRadius: Theme.Radius.sm))
        }
    }

    private func layoutButton(grid: Bool) -> some View {
        let title = String(localized: grid ? "applications.layout.grid" : "applications.layout.list")
        return Button { showsGrid = grid } label: {
            Image(systemName: grid ? "square.grid.2x2" : "list.bullet")
                .frame(width: 30, height: 24)
                .background(showsGrid == grid ? Theme.applications.opacity(0.16) : .clear,
                            in: RoundedRectangle(cornerRadius: 5))
                .foregroundStyle(showsGrid == grid ? Theme.applications : .secondary)
        }
        .buttonStyle(.plain)
        .help(title)
        .accessibilityLabel(title)
        .accessibilityAddTraits(showsGrid == grid ? .isSelected : [])
        .accessibilityIdentifier("applications.inventory.layout.\(grid ? "grid" : "list")")
    }

    // MARK: - Toolbar

    private var toolbar: some View {
        HStack {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(Theme.textSecondary)
                    .accessibilityHidden(true)
                TextField(String(localized: "applications.search.placeholder"), text: Binding(
                    get: { vm.searchText },
                    set: { vm.searchText = $0 }
                ))
                .textFieldStyle(.plain)
                .focused($searchFocused)
                .accessibilityLabel(String(localized: "applications.search.placeholder"))
                .accessibilityIdentifier("applications.inventory.search")
            }
            .padding(8)
            .background(.quaternary, in: RoundedRectangle(cornerRadius: 8))
            .frame(maxWidth: .infinity)

            Spacer()

            Picker(String(localized: "applications.sort"), selection: Binding(
                get: { vm.sortOrder },
                set: { vm.sortOrder = $0 }
            )) {
                ForEach(ApplicationsViewModel.SortOrder.allCases) { order in
                    Text(order.displayName).tag(order)
                }
            }
            .pickerStyle(.menu)
            .labelsHidden()
            .accessibilityIdentifier("applications.inventory.sort")
            .fixedSize(horizontal: true, vertical: false)

            Button {
                vm.toggleSelectionMode()
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: vm.selectionMode
                          ? "checkmark.circle.fill"
                          : "checkmark.circle")
                    Text(vm.selectionMode
                         ? String(localized: "applications.toolbar.done")
                         : String(localized: "applications.toolbar.select"))
                }
            }
            .buttonStyle(.bordered)
            .secondaryButtonLabel()
            .controlSize(.small)
            .accessibilityLabel(vm.selectionMode
                                ? String(localized: "applications.a11y.exitSelection")
                                : String(localized: "applications.a11y.enterSelection"))
            .accessibilityIdentifier("applications.inventory.selectionMode")

        }
    }

    // MARK: - Bulk Action Bar

    private var bulkActionBar: some View {
        let selectedCount = vm.selectedBundles.count
        let updateCount = vm.selectedUpdateCount
        return HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(Theme.applications)
            Text(String(format: String(localized: "applications.bulk.selectedCount"),
                        selectedCount, vm.selectedTotalSize.formattedBytes))
                .font(Theme.Font.caption)
                .foregroundStyle(.primary)

            Button(String(localized: "applications.bulk.selectAll")) { vm.selectAll() }
                .buttonStyle(.borderless)
                .controlSize(.small)
                .disabled(vm.filteredApps.isEmpty || vm.allFilteredSelected)

            Button(String(localized: "applications.bulk.clear")) { vm.clearSelection() }
                .buttonStyle(.borderless)
                .controlSize(.small)
                .disabled(selectedCount == 0)

            Spacer()

            if updateCount > 0 {
                Button {
                    Task { await vm.runBulkUpdate() }
                } label: {
                    HStack(spacing: 4) {
                        if vm.bulkActionRunning {
                            ProgressView().controlSize(.mini)
                        } else {
                            Image(systemName: "arrow.down.circle.fill")
                        }
                        Text(String(format: String(localized: "applications.bulk.updateSelected"), updateCount))
                    }
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(vm.bulkActionRunning || selectedCount == 0)
                .accessibilityHint(String(localized: "applications.a11y.bulkUpdateHint"))
            }

            Text(String(localized: "applications.workspace.selection.finderHint"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .padding(.horizontal, Theme.Spacing.sm)
        .padding(.vertical, Theme.Spacing.xs)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(Theme.applications.opacity(0.08)))
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.sm)
                .stroke(Theme.applications.opacity(0.18), lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
    }

    // MARK: - List

    private var appGrid: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 160, maximum: 240), spacing: Theme.Spacing.md)],
                  spacing: Theme.Spacing.md) {
            ForEach(vm.filteredApps, id: \.inventoryId) { app in
                let selected = vm.selectedBundles.contains(app.inventoryId)
                Button {
                    if vm.selectionMode { vm.toggleSelection(app) }
                    else { vm.requestDetail(app) }
                } label: {
                    VStack(spacing: Theme.Spacing.sm) {
                        HStack {
                            if vm.runningBundles.contains(app.bundleId) {
                                Image(systemName: "play.circle.fill")
                                    .foregroundStyle(Theme.success)
                                    .help(String(localized: "applications.running"))
                            }
                            Spacer()
                            if vm.selectionMode {
                                Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                                    .foregroundStyle(selected ? Theme.applications : .secondary)
                            }
                        }
                        .font(Theme.Font.body)
                        .frame(height: 16)
                        AppIconThumbnail(app: app, fallbackTint: Theme.applications)
                            .frame(width: 56, height: 56)
                            .accessibilityHidden(true)
                        Text(app.name)
                            .font(Theme.Font.cardTitle)
                            .lineLimit(2)
                            .multilineTextAlignment(.center)
                            .frame(height: 36, alignment: .top)
                        Text(app.size.formattedBytes)
                            .font(Theme.Font.caption.monospacedDigit())
                            .foregroundStyle(Theme.textSecondary)
                    }
                    .padding(Theme.Spacing.md)
                    .frame(maxWidth: .infinity)
                    .background(selected ? Theme.applications.opacity(0.12) : Theme.surfaceSecondary,
                                in: RoundedRectangle(cornerRadius: Theme.Radius.md))
                    .overlay(RoundedRectangle(cornerRadius: Theme.Radius.md)
                        .strokeBorder(selected ? Theme.applications : Theme.divider, lineWidth: selected ? 2 : 1))
                    .contentShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(app.name), \(app.bundleId), \(app.size.formattedBytes)\(vm.runningBundles.contains(app.bundleId) ? ", " + String(localized: "applications.running") : "")")
                .accessibilityValue(selected ? "1" : "0")
                .accessibilityAddTraits(selected ? .isSelected : [])
                .accessibilityHint(String(format: String(localized: vm.selectionMode
                    ? (selected ? "applications.a11y.deselect" : "applications.a11y.select")
                    : "applications.a11y.openDetails"), app.name))
                .accessibilityIdentifier("applications.inventory.card.\(app.inventoryId)")
                .contextMenu {
                    Button(String(localized: "applications.context.showDetails")) { vm.requestDetail(app) }
                    Button(String(localized: "applications.context.revealInFinder")) {
                        Task { await vm.revealInFinder(app) }
                    }
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(String(localized: "sidebar.group.applications"))
        .accessibilityIdentifier("applications.inventory.grid")
    }

    private var appList: some View {
        LazyVStack(spacing: 2) {
            ForEach(vm.filteredApps, id: \.inventoryId) { app in
                listRow(for: app)
            }
        }
    }

    @ViewBuilder
    private func listRow(for app: FfiInstalledApp) -> some View {
        let isSelected = vm.selectedBundles.contains(app.inventoryId)
        HStack(spacing: Theme.Spacing.sm) {
            if vm.selectionMode {
                Button {
                    vm.toggleSelection(app)
                } label: {
                    Image(systemName: isSelected
                          ? "checkmark.circle.fill"
                          : "circle")
                    .font(.system(size: 18))
                    .foregroundStyle(isSelected ? Theme.applications : Color.secondary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isSelected
                                    ? String(format: String(localized: "applications.a11y.deselect"), app.name)
                                    : String(format: String(localized: "applications.a11y.select"), app.name))
                .accessibilityAddTraits(.isButton)
            }
            AppRow(
                app: app,
                isRunning: vm.runningBundles.contains(app.bundleId),
                isUninstalling: vm.uninstallingBundle == app.inventoryId,
                onUninstall: {
                    Task { await vm.revealInFinder(app) }
                },
                primaryAction: .revealInFinder,
                relatedDataService: relatedDataService,
                ownsContextMenu: false,
                onShowDetails: vm.selectionMode ? nil : { vm.requestDetail(app) }
            )
            .overlay(vm.selectionMode ? selectionOverlay(for: app) : nil)
            .overlay(vm.selectionMode ? nil : detailHotZone(for: app))
            .contextMenu {
                if !vm.selectionMode {
                    Button(String(localized: "applications.context.showDetails")) {
                        vm.requestDetail(app)
                    }
                    Button(String(localized: "applications.context.copyBundleId")) {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(app.bundleId, forType: .string)
                    }
                    Button(String(localized: "applications.context.revealInFinder")) {
                        Task { await vm.revealInFinder(app) }
                    }
                } else {
                    Button(isSelected
                           ? String(localized: "applications.context.deselect")
                           : String(localized: "applications.context.select")) {
                        vm.toggleSelection(app)
                    }
                }
            }
        }
        .background(isSelected
                    ? Theme.applications.opacity(0.08)
                    : Color.clear,
                    in: RoundedRectangle(cornerRadius: Theme.Radius.sm))
    }

    private var relatedDataService: (any ApplicationsRelatedDataService)? {
#if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-uiTestApplicationsFixture") {
            return ApplicationsRelatedDataUITestService()
        }
#endif
        // The legacy service scans Home implicitly; the App Store route only
        // uses the selected-root contract added for U3 Slice 2.
        return nil
    }

    /// In selection mode, the row's full body becomes a click target
    /// that toggles the bundle's selection — replaces the default
    /// expand/detail taps. Sits above `AppRow` so it captures gestures
    /// first.
    private func selectionOverlay(for app: FfiInstalledApp) -> some View {
        Color.clear
            .contentShape(Rectangle())
            .onTapGesture {
                vm.toggleSelection(app)
            }
            .accessibilityHidden(true)
    }

    /// Click-to-open-details on the row body. `AppRow` already owns
    /// its tap gesture for expand/collapse, so we layer a leading-edge
    /// hot zone that captures a double tap to open the modal detail
    /// sheet without hijacking the existing expand affordance.
    private func detailHotZone(for app: FfiInstalledApp) -> some View {
        Color.clear
            .frame(width: 60)
            .contentShape(Rectangle())
            .onTapGesture(count: 2) {
                vm.requestDetail(app)
            }
            .accessibilityAddTraits(.isButton)
            .accessibilityLabel(String(format: String(localized: "applications.a11y.openDetails"), app.name))
            .accessibilityAction(named: String(localized: "applications.a11y.openDetails.action")) {
                vm.requestDetail(app)
            }
            .allowsHitTesting(true)
    }
}

// MARK: - Official update handoff

/// Update status from the same inventory snapshot. This replaces the legacy
/// updater's Homebrew/direct-install surface in the reachable App Store UI.
private struct ApplicationsUpdatesTabView: View {
    @ObservedObject var vm: ApplicationsViewModel

    private var updateApps: [FfiInstalledApp] {
        vm.apps.filter { vm.updateIndex[$0.bundleId] != nil }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
                HStack(spacing: Theme.Spacing.md) {
                    Image(systemName: "arrow.up.forward.app.fill")
                        .font(.system(size: 22))
                        .foregroundStyle(Theme.applications)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(String(localized: "applications.workspace.updates.title"))
                            .font(Theme.Font.sectionHeader)
                        Text(String(localized: "applications.workspace.updates.detail"))
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.textSecondary)
                    }
                    Spacer()
                    Text(String(format: String(localized: "applications.workspace.updates.count"), updateApps.count))
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Theme.applications)
                        .padding(.horizontal, Theme.Spacing.sm)
                        .padding(.vertical, 5)
                        .background(Capsule().fill(Theme.applications.opacity(0.14)))
                }
                .padding(Theme.Spacing.lg)
                .background(
                    RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                        .fill(Theme.surfaceSecondary)
                )

                HStack(spacing: Theme.Spacing.md) {
                    RoundedRectangle(cornerRadius: Theme.Radius.sm, style: .continuous)
                        .fill(Theme.info.opacity(0.14))
                        .frame(width: 42, height: 42)
                        .overlay {
                            Image(systemName: "applelogo")
                                .foregroundStyle(Theme.info)
                        }
                    VStack(alignment: .leading, spacing: 3) {
                        Text(String(localized: "common.appStore"))
                            .font(Theme.Font.cardTitle)
                        Text(String(localized: "applications.workspace.updates.detail"))
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: Theme.Spacing.lg)
                    Button(String(localized: "updater.openAppStore")) {
                        Task { await vm.openOfficialAppStore() }
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.accent)
                    .accessibilityIdentifier("applications.updates.openAppStore")
                }
                .padding(Theme.Spacing.lg)
                .background(
                    RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                        .fill(Theme.surfaceSecondary)
                )
                .overlay {
                    RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                        .stroke(Theme.divider, lineWidth: 1)
                }

                if vm.isLoading {
                    ProgressView(String(localized: "applications.scanning"))
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, Theme.Spacing.xxl)
                } else if updateApps.isEmpty {
                    ContentUnavailableView(
                        String(localized: "applications.workspace.updates.empty.title"),
                        systemImage: "arrow.up.forward.app",
                        description: Text(String(localized: "applications.workspace.updates.empty.detail"))
                    )
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, Theme.Spacing.xxl)
                    .accessibilityIdentifier("applications.updates.empty")
                } else {
                    LazyVStack(spacing: Theme.Spacing.sm) {
                        ForEach(updateApps, id: \.inventoryId) { app in
                            updateRow(app)
                        }
                    }
                }
            }
            .frame(maxWidth: 980, alignment: .leading)
            .padding(Theme.Spacing.xl)
            .frame(maxWidth: .infinity)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("applications.updates")
    }

    private func updateRow(_ app: FfiInstalledApp) -> some View {
        let info = vm.updateIndex[app.bundleId]
        return HStack(spacing: Theme.Spacing.md) {
            AppIconThumbnail(app: app, fallbackTint: Theme.applications)
                .frame(width: 38, height: 38)
                .clipShape(RoundedRectangle(cornerRadius: 8))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(app.name)
                    .font(Theme.Font.cardTitle)
                Text(String(format: String(localized: "applications.workspace.updates.version"), app.version, info?.latestVersion ?? ""))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            Spacer()
            Button(String(localized: "applications.workspace.updates.open")) {
                Task { await vm.runUpdate(app) }
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.applications)
            .disabled(vm.updatingBundle != nil)
            .accessibilityIdentifier("applications.updates.open.\(app.inventoryId)")
        }
        .padding(Theme.Spacing.md)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                .fill(Theme.surfaceSecondary)
        )
    }
}

// MARK: - Preview

#Preview {
    ApplicationsView()
        .frame(width: 900, height: 700)
}
