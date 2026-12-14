import SwiftUI
import EmeraldRustFFI

/// Uninstaller screen — scan installed apps, search, filter, view leftover files, and uninstall.
///
/// Mirrors CleanMyMac v5's Uninstaller: application list with search, size sorting,
/// leftover detection, and safe removal with confirmation.
struct UninstallerView: View {
    // MARK: - State

    @StateObject private var viewModel: UninstallerViewModel
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    init(viewModel: UninstallerViewModel = UninstallerViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var flowState: UninstallerViewModel.FlowState { viewModel.flowState }
    private var apps: [FfiInstalledApp] { viewModel.apps }
    private var searchText: String { viewModel.searchText }
    private var sortOrder: UninstallerViewModel.SortOrder { viewModel.sortOrder }
    private var errorMessage: String? { viewModel.errorMessage }
    private var appToUninstall: FfiInstalledApp? { viewModel.appToUninstall }
    private var removeLeftovers: Bool { viewModel.removeLeftovers }
    private var uninstallInProgress: String? { viewModel.uninstallInProgress }
    private var lastUninstallResult: FfiUninstallResult? { viewModel.lastUninstallResult }
    private var showResultBanner: Bool { viewModel.showResultBanner }
    private var confirmationPresented: Binding<Bool> {
        Binding(
            get: { viewModel.showConfirmDialog },
            set: { viewModel.confirmationPresentationChanged($0) }
        )
    }

    // MARK: - Body

    var body: some View {
        ScrollView {
            VStack(spacing: Theme.Spacing.xl) {
                headerSection
                flowContent
            }
            .padding(Theme.Spacing.xl)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "uninstaller.title"))
        .confirmationDialog(
            String(format: String(localized: "uninstaller.confirm.title"), appToUninstall?.name ?? String(localized: "uninstaller.confirm.appFallback")),
            isPresented: confirmationPresented,
            titleVisibility: .visible
        ) {
            confirmDialogActions
        } message: {
            confirmDialogMessage
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        ScreenHeader(
            icon: "xmark.app.fill",
            tint: Theme.Tile.applications,
            title: String(localized: "uninstaller.title"),
            subtitle: statusDescription
        )
    }

    private var statusDescription: String {
        switch flowState {
        case .idle:
            return String(localized: "uninstaller.status.idle")
        case .scanning:
            return String(localized: "uninstaller.status.scanning")
        case .loaded:
            if apps.isEmpty { return String(localized: "uninstaller.status.empty") }
            let totalSize = apps.reduce(UInt64(0)) { $0 + $1.size }
            let key = apps.count == 1 ? "uninstaller.status.loaded.singular" : "uninstaller.status.loaded"
            return String(format: String(localized: String.LocalizationValue(key)), apps.count, totalSize.formattedBytes)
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
        case .scanning:
            scanningView
        case .loaded:
            loadedView
        case .error:
            errorView
        }
    }

    // MARK: - Idle State

    private var idleView: some View {
        VStack(spacing: Theme.Spacing.xl) {
            uninstallerInfoCard
            EmeraldButton(title: String(localized: "uninstaller.scanButton"), icon: "magnifyingglass", style: .primary) {
                Task { await viewModel.loadApps() }
            }
        }
    }

    private var uninstallerInfoCard: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            Label(String(localized: "uninstaller.about.title"), systemImage: "info.circle")
                .font(Theme.Font.cardTitle)
            Text(String(localized: "uninstaller.about.desc"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            HStack(spacing: Theme.Spacing.lg) {
                featureExplanation(
                    icon: "app.badge.checkmark",
                    title: String(localized: "uninstaller.feature.completeRemoval.title"),
                    description: String(localized: "uninstaller.feature.completeRemoval.desc"),
                    color: Theme.applications
                )
                featureExplanation(
                    icon: "magnifyingglass.circle.fill",
                    title: String(localized: "uninstaller.feature.deepScan.title"),
                    description: String(localized: "uninstaller.feature.deepScan.desc"),
                    color: Theme.info
                )
                featureExplanation(
                    icon: "shield.checkered",
                    title: String(localized: "uninstaller.feature.safeDelete.title"),
                    description: String(localized: "uninstaller.feature.safeDelete.desc"),
                    color: Theme.success
                )
            }
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: .pink)
    }

    private func featureExplanation(icon: String, title: String, description: String, color: Color) -> some View {
        VStack(spacing: Theme.Spacing.xs) {
            Image(systemName: icon)
                .font(.system(size: 24))
                .foregroundStyle(color)
            Text(title)
                .font(.system(size: 12, weight: .semibold))
            Text(description)
                .font(.system(size: 10))
                .foregroundStyle(Theme.textSecondary)
        }
        .frame(maxWidth: .infinity)
        .accessibilityElement(children: .combine)
    }

    // MARK: - Scanning State

    private var scanningView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            ProgressRing(progress: nil, lineWidth: 8, size: 80, color: Theme.applications)
            Text(String(localized: "uninstaller.scanning"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
        }
    }

    // MARK: - Loaded State

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if showResultBanner, let result = lastUninstallResult {
                resultBanner(result)
            }
            summaryStats
            filterBar
            sortAndSearchBar
            appList
            actionBar
        }
    }

    // MARK: - Filter Bar

    private var filterBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: Theme.Spacing.sm) {
                ForEach(UninstallerViewModel.AppFilter.allCases) { filter in
                    filterChip(filter)
                }
                if viewModel.classificationsLoading {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityLabel(Text("uninstaller.filter.classifying"))
                }
            }
            .padding(.horizontal, 1)
        }
    }

    private func filterChip(_ filter: UninstallerViewModel.AppFilter) -> some View {
        let isActive = viewModel.activeFilter == filter
        // App Store count comes from the bundle list (always known); the
        // classification-backed filters only show a count once enrichment lands.
        let showCount = filter != .all && filter != .vendor
        let count = viewModel.count(for: filter)
        return Button {
            withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                viewModel.activeFilter = filter
            }
        } label: {
            HStack(spacing: 4) {
                Image(systemName: filter.icon)
                    .font(.system(size: 10))
                Text(LocalizedStringKey(filter.labelKey))
                    .font(.system(size: 11, weight: .medium))
                if showCount, count > 0 {
                    Text("\(count)")
                        .font(.system(size: 10, weight: .semibold))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(Capsule().fill(isActive ? Color.white.opacity(0.25) : Theme.applications.opacity(0.15)))
                }
            }
            .foregroundStyle(isActive ? .white : .primary)
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Capsule().fill(isActive ? Theme.applications : Theme.surfaceSecondary))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(LocalizedStringKey(filter.labelKey)))
        .accessibilityAddTraits(isActive ? .isSelected : [])
    }

    // MARK: - Summary Stats

    private var summaryStats: some View {
        let totalSize = apps.reduce(UInt64(0)) { $0 + $1.size }
        let large = apps.filter { $0.size > 500_000_000 }.count
        let medium = apps.filter { $0.size > 100_000_000 && $0.size <= 500_000_000 }.count
        let small = apps.count - large - medium

        return HStack(spacing: Theme.Spacing.md) {
            statPill(icon: "app.fill", value: "\(apps.count)", label: String(localized: "uninstaller.stat.total"), color: Theme.applications)
            statPill(icon: "internaldrive.fill", value: totalSize.formattedBytes, label: String(localized: "uninstaller.stat.size"), color: Theme.info)
            if large > 0 {
                statPill(icon: "arrow.up.circle.fill", value: "\(large)", label: "> 500 MB", color: Theme.danger)
            }
            if medium > 0 {
                statPill(icon: "minus.circle.fill", value: "\(medium)", label: "100–500 MB", color: Theme.warning)
            }
            statPill(icon: "arrow.down.circle.fill", value: "\(small)", label: "< 100 MB", color: Theme.success)
        }
    }

    private func statPill(icon: String, value: String, label: String, color: Color) -> some View {
        StatPill(icon: icon, value: value, label: label, color: color, size: .compact)
    }

    // MARK: - Sort & Search

    private var sortAndSearchBar: some View {
        VStack(spacing: Theme.Spacing.sm) {
            HStack(spacing: Theme.Spacing.sm) {
                ForEach(UninstallerViewModel.SortOrder.allCases) { order in
                    sortChip(order)
                }
                Spacer()
            }

            HStack(spacing: Theme.Spacing.sm) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 13))
                    .foregroundStyle(Theme.textSecondary)
                TextField(String(localized: "uninstaller.search.placeholder"), text: $viewModel.searchText)
                    .textFieldStyle(.plain)
                    .font(Theme.Font.body)
                if !searchText.isEmpty {
                    Button { viewModel.searchText = "" } label: {
                        Image(systemName: "xmark.circle.fill")
                            .font(.system(size: 13))
                            .foregroundStyle(Theme.textSecondary)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(String(localized: "common.clearSearch"))
                }
            }
            .padding(Theme.Spacing.sm)
            .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(Theme.surfaceSecondary))
        }
    }

    private func sortChip(_ order: UninstallerViewModel.SortOrder) -> some View {
        let isActive = sortOrder == order
        return Button {
            withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                viewModel.sortOrder = order
            }
        } label: {
            HStack(spacing: 4) {
                Image(systemName: order.icon)
                    .font(.system(size: 10))
                Text(order.displayName)
                    .font(.system(size: 11, weight: .medium))
            }
            .foregroundStyle(isActive ? .white : .primary)
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Capsule().fill(isActive ? Theme.applications : Theme.surfaceSecondary))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(String(format: String(localized: "uninstaller.sort.a11y"), order.displayName))
        .accessibilityAddTraits(isActive ? .isSelected : [])
    }

    // MARK: - App List

    @ViewBuilder
    private var appList: some View {
        if viewModel.activeFilter == .vendor {
            vendorGroupedList
        } else {
            flatList
        }
    }

    private var flatList: some View {
        let visible = viewModel.visibleApps
        return Group {
            if visible.isEmpty {
                emptyFilterView
            } else {
                LazyVStack(spacing: Theme.Spacing.sm) {
                    ForEach(visible, id: \.bundleId) { app in
                        appRow(app)
                    }
                }
            }
        }
    }

    private var vendorGroupedList: some View {
        let groups = viewModel.vendorGroups
        return Group {
            if groups.isEmpty {
                emptyFilterView
            } else {
                LazyVStack(alignment: .leading, spacing: Theme.Spacing.md) {
                    ForEach(groups) { group in
                        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                            vendorHeader(group)
                            ForEach(group.apps, id: \.bundleId) { app in
                                appRow(app)
                            }
                        }
                    }
                }
            }
        }
    }

    private func vendorHeader(_ group: UninstallerViewModel.VendorGroup) -> some View {
        HStack(spacing: Theme.Spacing.xs) {
            Image(systemName: "building.2.fill")
                .font(.system(size: 11))
                .foregroundStyle(Theme.applications)
            Text(group.vendor.isEmpty ? String(localized: "uninstaller.vendor.unknown") : group.vendor)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(Theme.textSecondary)
            Text("\(group.apps.count)")
                .font(.system(size: 10, weight: .medium))
                .foregroundStyle(.tertiary)
            Spacer()
        }
        .padding(.top, Theme.Spacing.xs)
        .accessibilityElement(children: .combine)
    }

    private func appRow(_ app: FfiInstalledApp) -> some View {
        AppRow(
            app: app,
            classification: viewModel.classification(for: app),
            isUninstalling: uninstallInProgress == app.inventoryId,
            onUninstall: {
                Task { await viewModel.requestUninstall(app) }
            }
        )
    }

    private var emptyFilterView: some View {
        VStack(spacing: Theme.Spacing.md) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 30))
                .foregroundStyle(.tertiary)
            Text(emptyFilterMessage)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, Theme.Spacing.xxl)
    }

    private var emptyFilterMessage: String {
        if !searchText.isEmpty {
            return String(format: String(localized: "uninstaller.empty.search"), searchText)
        }
        return String(localized: "uninstaller.empty.filter")
    }

    // MARK: - Action Bar

    private var actionBar: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: String(localized: "uninstaller.rescan"), icon: "arrow.clockwise", style: .secondary) {
                Task { await viewModel.loadApps() }
            }
            Spacer()
            Text(String(format: String(localized: "common.shownCount"), viewModel.visibleApps.count, apps.count))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
    }

    // MARK: - Result Banner

    private func resultBanner(_ result: FfiUninstallResult) -> some View {
        HStack(spacing: Theme.Spacing.md) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 20))
                .foregroundStyle(Theme.success)
            VStack(alignment: .leading, spacing: 2) {
                Text(String(format: String(localized: "uninstaller.result.removed"), result.appName))
                    .font(Theme.Font.cardTitle)
                Text(String(format: String(localized: result.leftoversFound == 1 ? "uninstaller.result.freed.singular" : "uninstaller.result.freed"), result.bytesFreed.formattedBytes, result.leftoversFound))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            Spacer()
            Button {
                withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.dismissResultBanner() }
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(Theme.textSecondary)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "common.dismissResult"))
        }
        .padding(Theme.Spacing.md)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.success.opacity(0.08)))
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .stroke(Theme.success.opacity(0.2), lineWidth: 1)
        )
        .motionAwareTransition(.move(edge: .top).combined(with: .opacity))
        .accessibilityElement(children: .combine)
        .accessibilityLabel(String(format: String(localized: "uninstaller.result.a11y"), result.appName, result.bytesFreed.formattedBytes))
    }

    // MARK: - Error State

    private var errorView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 36))
                .foregroundStyle(Theme.danger)
            Text(errorMessage ?? String(localized: "uninstaller.error.scanFailed"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
            EmeraldButton(title: String(localized: "common.tryAgain"), icon: "arrow.clockwise", style: .secondary) {
                Task { await viewModel.loadApps() }
            }
        }
    }

    // MARK: - Confirmation Dialog

    @ViewBuilder
    private var confirmDialogActions: some View {
        Button(String(localized: "uninstaller.action.withLeftovers"), role: .destructive) {
            guard let app = appToUninstall else { return }
            viewModel.removeLeftovers = true
            viewModel.confirmationWillExecute()
            Task { await viewModel.performUninstall(app, removeLeftovers: true) }
        }
        Button(String(localized: "uninstaller.action.appOnly"), role: .destructive) {
            guard let app = appToUninstall else { return }
            viewModel.removeLeftovers = false
            viewModel.confirmationWillExecute()
            Task { await viewModel.performUninstall(app, removeLeftovers: false) }
        }
        Button(String(localized: "Cancel"), role: .cancel) {
            Task { await viewModel.cancelConfirmation() }
        }
    }

    @ViewBuilder
    private var confirmDialogMessage: some View {
        if let app = appToUninstall {
            Text(String(format: String(localized: "uninstaller.confirm.message"), app.name, app.size.formattedBytes))
        }
    }

    // MARK: - Helpers

    private func pluralSuffix(_ count: Int) -> String {
        count.pluralSuffix
    }
}

// MARK: - Previews

#Preview("Idle") {
    UninstallerView()
        .frame(width: 800, height: 600)
}
