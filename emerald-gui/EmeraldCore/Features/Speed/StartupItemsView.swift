import SwiftUI
import EmeraldRustFFI

/// Startup Items screen — read-only inventory of login items, launch agents, and launch daemons.
///
/// Displays all startup items detected on the system with their type, status, and
/// path. The App Store edition intentionally exposes status, filtering, and search
/// without changing startup configuration.
///
/// ## Flow
/// 1. **Idle** — Overview card with "Scan" button
/// 2. **Loading** — Indeterminate progress ring while fetching items
/// 3. **Loaded** — Read-only item list with filters and search
/// 4. **Error** — Error display with retry
///
/// Maps to CleanMyMac v5's implied "Startup Items" under Speed section.
struct StartupItemsView: View {

    // MARK: - State

    @State private var flowState: FlowState = .idle
    @State private var startupItems: [FfiStartupItem] = []
    @State private var errorMessage: String?
    @State private var searchText = ""
    @State private var selectedFilter: ItemTypeFilter = .all
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    var body: some View {
        ScrollView {
            VStack(spacing: Theme.Spacing.xl) {
                headerSection
                flowContent
            }
            .padding(Theme.Spacing.xl)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "startup.title"))
    }

    // MARK: - Header

    private var headerSection: some View {
        ScreenHeader(
            icon: "power",
            tint: Theme.Tile.performance,
            title: String(localized: "startup.title"),
            subtitle: statusDescription
        )
    }

    private var statusDescription: String {
        switch flowState {
        case .idle:
            return String(localized: "startup.subtitle.idle")
        case .loading:
            return String(localized: "startup.status.fetching")
        case .scanning:
            return String(localized: "startup.status.scanning")
        case .loaded:
            let enabled = startupItems.filter(\.enabled).count
            let disabled = startupItems.count - enabled
            if startupItems.isEmpty {
                return String(localized: "startup.status.empty")
            }
            let key = startupItems.count == 1 ? "startup.status.loaded.singular" : "startup.status.loaded"
            return String(format: String(localized: String.LocalizationValue(key)), startupItems.count, enabled, disabled)
        case .error:
            return String(localized: "common.errorOccurred")
        }
    }

    // MARK: - Flow Content

    @ViewBuilder
    private var flowContent: some View {
        switch flowState {
        case .idle:
            idleView
        case .loading, .scanning:
            loadingView
        case .loaded:
            loadedView
        case .error:
            errorView
        }
    }

    // MARK: - Idle State

    private var idleView: some View {
        VStack(spacing: Theme.Spacing.xl) {
            startupInfoCard

            EmeraldButton(title: "Scan Startup Items", icon: "magnifyingglass", style: .primary) {
                Task { await loadStartupItems() }
            }
        }
    }

    private var startupInfoCard: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            Label(String(localized: "startup.about.title"), systemImage: "info.circle")
                .font(Theme.Font.cardTitle)
                .foregroundStyle(.primary)

            Text(String(localized: "startup.info"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)

            HStack(spacing: Theme.Spacing.lg) {
                itemTypeExplanation(
                    icon: "person.fill",
                    title: "Login Items",
                    description: String(localized: "startup.type.loginItems.desc"),
                    color: Theme.emerald
                )
                itemTypeExplanation(
                    icon: "gearshape.fill",
                    title: String(localized: "startup.type.launchAgents.title"),
                    description: String(localized: "startup.type.launchAgents.desc"),
                    color: Theme.info
                )
                itemTypeExplanation(
                    icon: "shield.fill",
                    title: String(localized: "startup.type.launchDaemons.title"),
                    description: String(localized: "startup.type.launchDaemons.desc"),
                    color: Theme.warning
                )
            }
            .padding(.top, Theme.Spacing.xs)
        }
        .padding(Theme.Spacing.lg)
        .frame(maxWidth: .infinity, alignment: .leading)
        .glassCard(glow: .cyan)
    }

    private func itemTypeExplanation(icon: String, title: String, description: String, color: Color) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            Image(systemName: icon)
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(color)

            Text(title)
                .font(Theme.Font.cardTitle)
                .foregroundStyle(.primary)

            Text(description)
                .font(.system(size: 10))
                .foregroundStyle(Theme.textSecondary)
                .lineLimit(2)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    // MARK: - Loading State

    private var loadingView: some View {
        LoadingStateView(
            message: flowState == .scanning
                ? String(localized: "startup.status.scanning")
                : String(localized: "startup.status.fetching"),
            color: .cyan
        )
    }

    // MARK: - Loaded State

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            summaryStats
            filterAndSearchBar
            itemList
            actionBar
        }
    }

    // MARK: - Summary Stats

    private var summaryStats: some View {
        let enabled = startupItems.filter(\.enabled).count
        let disabled = startupItems.count - enabled
        let agents = startupItems.filter { $0.itemType == "LaunchAgent" }.count
        let daemons = startupItems.filter { $0.itemType == "LaunchDaemon" }.count
        let loginItems = startupItems.filter { $0.itemType == "LoginItem" }.count

        return HStack(spacing: Theme.Spacing.md) {
            statPill(
                icon: "checkmark.circle.fill",
                value: "\(enabled)",
                label: String(localized: "startup.stat.enabled"),
                color: Theme.success
            )
            statPill(
                icon: "moon.zzz.fill",
                value: "\(disabled)",
                label: String(localized: "startup.stat.disabled"),
                color: Theme.textSecondary
            )
            if agents > 0 {
                statPill(
                    icon: "gearshape.fill",
                    value: "\(agents)",
                    label: String(localized: "startup.stat.agents"),
                    color: Theme.info
                )
            }
            if daemons > 0 {
                statPill(
                    icon: "shield.fill",
                    value: "\(daemons)",
                    label: String(localized: "startup.stat.daemons"),
                    color: Theme.warning
                )
            }
            if loginItems > 0 {
                statPill(
                    icon: "person.fill",
                    value: "\(loginItems)",
                    label: String(localized: "startup.stat.login"),
                    color: Theme.emerald
                )
            }
        }
    }

    private func statPill(icon: String, value: String, label: String, color: Color) -> some View {
        StatPill(icon: icon, value: value, label: label, color: color, size: .compact)
    }

    // MARK: - Filter & Search

    private var filterAndSearchBar: some View {
        VStack(spacing: Theme.Spacing.sm) {
            // Type filter
            HStack(spacing: Theme.Spacing.xs) {
                ForEach(ItemTypeFilter.allCases) { filter in
                    filterChip(filter)
                }
                Spacer()
            }

            // Search field
            HStack(spacing: Theme.Spacing.sm) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 13))
                    .foregroundStyle(Theme.textSecondary)

                TextField(String(localized: "startup.search.placeholder"), text: $searchText)
                    .textFieldStyle(.plain)
                    .font(Theme.Font.body)

                if !searchText.isEmpty {
                    Button {
                        searchText = ""
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .font(.system(size: 13))
                            .foregroundStyle(Theme.textSecondary)
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(Theme.Spacing.sm)
            .background(
                RoundedRectangle(cornerRadius: Theme.Radius.sm)
                    .fill(Theme.surfaceSecondary)
            )
        }
    }

    private func filterChip(_ filter: ItemTypeFilter) -> some View {
        let isActive = selectedFilter == filter

        return Button {
            withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                selectedFilter = filter
            }
        } label: {
            HStack(spacing: 4) {
                if let icon = filter.icon {
                    Image(systemName: icon)
                        .font(.system(size: 10))
                }
                Text(filter.displayName)
                    .font(.system(size: 11, weight: .medium))

                if filter != .all {
                    let count = itemCount(for: filter)
                    Text("\(count)")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(isActive ? .white.opacity(0.9) : .secondary)
                }
            }
            .foregroundStyle(isActive ? .white : .primary)
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(
                Capsule()
                    .fill(isActive ? filter.color : Theme.surfaceSecondary)
            )
        }
        .buttonStyle(.plain)
    }

    private func itemCount(for filter: ItemTypeFilter) -> Int {
        switch filter {
        case .all:
            return startupItems.count
        case .launchAgent:
            return startupItems.filter { $0.itemType == "LaunchAgent" }.count
        case .launchDaemon:
            return startupItems.filter { $0.itemType == "LaunchDaemon" }.count
        case .loginItem:
            return startupItems.filter { $0.itemType == "LoginItem" }.count
        }
    }

    // MARK: - Item List

    private var itemList: some View {
        let filtered = filteredItems

        return Group {
            if filtered.isEmpty {
                emptyFilterView
            } else {
                VStack(spacing: Theme.Spacing.sm) {
                    ForEach(filtered, id: \.path) { item in
                        StartupItemRow(item: item)
                    }
                }
            }
        }
    }

    private var filteredItems: [FfiStartupItem] {
        var items = startupItems

        // Apply type filter
        switch selectedFilter {
        case .all:
            break
        case .launchAgent:
            items = items.filter { $0.itemType == "LaunchAgent" }
        case .launchDaemon:
            items = items.filter { $0.itemType == "LaunchDaemon" }
        case .loginItem:
            items = items.filter { $0.itemType == "LoginItem" }
        }

        // Apply search
        if !searchText.isEmpty {
            let query = searchText.lowercased()
            items = items.filter {
                $0.name.lowercased().contains(query) ||
                $0.path.lowercased().contains(query)
            }
        }

        return items
    }

    private var emptyFilterView: some View {
        VStack(spacing: Theme.Spacing.md) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 32))
                .foregroundStyle(.tertiary)

            Text(String(localized: "startup.empty.filter"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)

            if !searchText.isEmpty {
                Button(String(localized: "common.clearSearchButton")) {
                    searchText = ""
                }
                .font(Theme.Font.caption)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(Theme.Spacing.xl)
    }

    // MARK: - Action Bar

    private var actionBar: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: "Rescan", icon: "arrow.clockwise", style: .secondary) {
                Task { await loadStartupItems() }
            }

            Spacer()

            Text(String(format: String(localized: "common.shownCount"), filteredItems.count, startupItems.count))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
    }

    // MARK: - Error State

    private var errorView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 36))
                .foregroundStyle(Theme.danger)

            Text(errorMessage ?? "Failed to load startup items")
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)

            EmeraldButton(title: "Try Again", icon: "arrow.clockwise", style: .secondary) {
                Task { await loadStartupItems() }
            }
        }
    }

    // MARK: - Actions

    @MainActor
    private func loadStartupItems() async {
        flowState = .loading
        errorMessage = nil

        do {
            flowState = .scanning
            let items = try await EmeraldBridge.shared.listStartupItems()
            startupItems = items.sorted { lhs, rhs in
                // Sort: enabled first, then by type priority, then alphabetically
                if lhs.enabled != rhs.enabled {
                    return lhs.enabled && !rhs.enabled
                }
                let lhsPriority = Self.typeSortPriority(lhs.itemType)
                let rhsPriority = Self.typeSortPriority(rhs.itemType)
                if lhsPriority != rhsPriority {
                    return lhsPriority < rhsPriority
                }
                return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
            }
            flowState = .loaded
        } catch {
            errorMessage = error.emeraldUserMessage
            flowState = .error
        }
    }

    // MARK: - Helpers

    private func pluralSuffix(_ count: Int) -> String {
        count.pluralSuffix
    }

    /// Sort priority by item type: Login Items → Launch Agents → Launch Daemons
    static func typeSortPriority(_ itemType: String) -> Int {
        switch itemType {
        case "LoginItem":    return 0
        case "LaunchAgent":  return 1
        case "LaunchDaemon": return 2
        default:             return 3
        }
    }
}
