import SwiftUI
import EmeraldRustFFI

/// Updater screen — check for app updates across Homebrew, Mac App Store, and Sparkle sources.
///
/// Mirrors CleanMyMac v5's Updater: source-based filtering, version comparison,
/// individual and bulk update execution with per-app status tracking.
struct UpdaterView: View {
    // MARK: - State

    @State private var flowState: FlowState = .idle
    @State private var checkResult: FfiUpdateCheckResult?
    @State private var apps: [FfiUpdatableApp] = []
    @State private var sourceFilter: SourceFilter = .all
    @State private var searchText = ""
    @State private var errorMessage: String?
    @State private var updateStates: [String: UpdateRowState] = [:]
    @State private var osHandoffInProgress = false
    @State private var osHandoffError: String?
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    // MARK: - Body

    var body: some View {
        Group {
            if case .idle = flowState {
                idleView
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
        .navigationTitle(String(localized: "updater.title"))
    }

    // MARK: - Header

    private var headerSection: some View {
        ScreenHeader(
            icon: "arrow.triangle.2.circlepath",
            tint: Theme.Tile.applications,
            title: String(localized: "updater.title")
        )
    }

    private var statusDescription: String {
        switch flowState {
        case .idle:
            return String(localized: "updater.status.idle")
        case .scanning:
            return String(localized: "updater.status.scanning")
        case .loaded:
            if availableUpdates.isEmpty {
                return officialHandoffs.isEmpty
                    ? String(localized: "updater.empty.upToDate")
                    : String(localized: "updater.status.officialHandoffs")
            }
            let key = availableUpdates.count == 1 ? "updater.status.loaded.singular" : "updater.status.loaded"
            return String(format: String(localized: String.LocalizationValue(key)), availableUpdates.count)
        case .error:
            return String(localized: "common.errorOccurred")
        }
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
        case .error:
            errorView
        }
    }

    // MARK: - Idle State

    private var idleView: some View {
        IdleHero(
            icon: "arrow.triangle.2.circlepath",
            tint: Theme.cleanup,
            title: String(localized: "updater.title"),
            subtitle: String(localized: "updater.status.idle")
        ) {
            CircularScanButton(
                title: String(localized: "common.scan"),
                tint: Theme.cleanup
            ) {
                Task { await checkForUpdates() }
            }
        } extra: {
            updaterInfoCard
        }
    }

    private var updaterInfoCard: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            Label(String(localized: "updater.about.title"), systemImage: "info.circle")
                .font(Theme.Font.cardTitle)
            Text(String(localized: "updater.about.desc"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            HStack(spacing: Theme.Spacing.lg) {
                sourceExplanation(
                    icon: "mug.fill",
                    title: "Homebrew Cask",
                    description: String(localized: "updater.source.homebrew.desc"),
                    color: Theme.applications
                )
                sourceExplanation(
                    icon: "bag.fill",
                    title: "Mac App Store",
                    description: String(localized: "updater.source.appStore.desc"),
                    color: Theme.info
                )
                sourceExplanation(
                    icon: "sparkles",
                    title: "Sparkle",
                    description: String(localized: "updater.source.sparkle.desc"),
                    color: Theme.speed
                )
            }
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: Theme.cleanup)
    }

    private func sourceExplanation(icon: String, title: String, description: String, color: Color) -> some View {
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
            Text(String(localized: "updater.checking"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
        }
    }

    // MARK: - Loaded State

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if let check = checkResult {
                summaryStats(check)
                osUpdateHandoff(check)
            }
            sourceFilterBar
            if !apps.isEmpty {
                searchBar
            }
            appList
            actionBar
        }
    }

    // MARK: - Summary Stats

    private func summaryStats(_ check: FfiUpdateCheckResult) -> some View {
        HStack(spacing: Theme.Spacing.md) {
            statPill(
                icon: "arrow.triangle.2.circlepath",
                value: "\(availableUpdates.count)",
                label: String(localized: "updater.stat.updates"),
                color: Theme.applications
            )
            if check.brewCaskOutdated > 0 {
                statPill(
                    icon: "mug.fill",
                    value: "\(check.brewCaskOutdated)",
                    label: "Homebrew",
                    color: Theme.info
                )
            }
            if !officialHandoffs.isEmpty {
                statPill(
                    icon: "bag.fill",
                    value: "\(officialHandoffs.count)",
                    label: String(localized: "updater.stat.officialHandoffs"),
                    color: Theme.success
                )
            }
            if check.sparkleCapable > 0 {
                statPill(
                    icon: "sparkles",
                    value: "\(check.sparkleCapable)",
                    label: "Sparkle",
                    color: Theme.speed
                )
            }
            statPill(
                icon: "clock",
                value: formatDuration(check.scanDurationMs),
                label: String(localized: "updater.stat.scanTime"),
                color: Theme.textSecondary
            )
        }
    }

    @ViewBuilder
    private func osUpdateHandoff(_ check: FfiUpdateCheckResult) -> some View {
        if check.osUpdateStatus == .available {
            HStack(spacing: Theme.Spacing.md) {
                Image(systemName: "gear.badge")
                    .foregroundStyle(Theme.info)
                VStack(alignment: .leading, spacing: 2) {
                    Text(String(localized: "updater.osUpdate.available"))
                        .font(Theme.Font.cardTitle)
                    Text(osUpdateDescription(check))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                    if let osHandoffError {
                        Text(osHandoffError)
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.danger)
                    }
                }
                Spacer()
                Button {
                    Task { await openSoftwareUpdateSettings() }
                } label: {
                    if osHandoffInProgress {
                        ProgressView().controlSize(.small)
                    } else {
                        Text(String(localized: "updater.osUpdate.openSettings"))
                    }
                }
                .buttonStyle(.bordered)
                .disabled(osHandoffInProgress)
                .accessibilityLabel(String(localized: "updater.osUpdate.openSettings"))
            }
            .padding(Theme.Spacing.md)
            .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.info.opacity(0.08)))
        }
    }

    private func statPill(icon: String, value: String, label: String, color: Color) -> some View {
        StatPill(icon: icon, value: value, label: label, color: color, size: .compact)
    }

    // MARK: - Source Filter

    private var sourceFilterBar: some View {
        HStack(spacing: Theme.Spacing.sm) {
            ForEach(SourceFilter.allCases) { filter in
                sourceFilterChip(filter)
            }
            Spacer()
        }
    }

    private func sourceFilterChip(_ filter: SourceFilter) -> some View {
        let isActive = sourceFilter == filter
        let count = countForFilter(filter)
        return Button {
            withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                sourceFilter = filter
            }
        } label: {
            HStack(spacing: 4) {
                Image(systemName: filter.icon)
                    .font(.system(size: 10))
                Text(filter.displayName)
                    .font(.system(size: 11, weight: .medium))
                if filter != .all {
                    Text("\(count)")
                        .font(.system(size: 10, weight: .semibold))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(Capsule().fill(isActive ? Color.white.opacity(0.3) : Theme.surfaceSecondary))
                }
            }
            .foregroundStyle(isActive ? .white : .primary)
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Capsule().fill(isActive ? Theme.applications : Theme.surfaceSecondary))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(String(format: String(localized: "updater.filter.a11y"), filter.displayName, count))
        .accessibilityAddTraits(isActive ? .isSelected : [])
    }

    // MARK: - Search

    private var searchBar: some View {
        HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 13))
                .foregroundStyle(Theme.textSecondary)
            TextField(String(localized: "updater.search.placeholder"), text: $searchText)
                .textFieldStyle(.plain)
                .font(Theme.Font.body)
            if !searchText.isEmpty {
                Button { searchText = "" } label: {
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

    // MARK: - App List

    private var appList: some View {
        let filtered = filteredApps
        return Group {
            if filtered.isEmpty {
                emptyFilterView
            } else {
                LazyVStack(spacing: Theme.Spacing.sm) {
                    ForEach(filtered, id: \.bundleId) { app in
                        UpdaterAppRow(
                            app: app,
                            state: updateStates[app.bundleId] ?? .idle,
                            onUpdate: {
                                Task { await performOfficialHandoff(for: app) }
                            }
                        )
                    }
                }
            }
        }
    }

    private var filteredApps: [FfiUpdatableApp] {
        var items = apps
        if sourceFilter != .all {
            items = items.filter { sourceFilter.matches($0.updateSource) }
        }
        if !searchText.isEmpty {
            let query = searchText.lowercased()
            items = items.filter { $0.name.lowercased().contains(query) }
        }
        return items
    }

    private var emptyFilterView: some View {
        VStack(spacing: Theme.Spacing.md) {
            Image(systemName: sourceFilter == .all ? "checkmark.circle" : "magnifyingglass")
                .font(.system(size: 30))
                .foregroundStyle(.tertiary)
            if sourceFilter == .all && searchText.isEmpty {
                Text(String(localized: "updater.empty.upToDate"))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
            } else {
                Text(String(localized: "updater.empty.filter"))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, Theme.Spacing.xxl)
    }

    // MARK: - Action Bar

    private var actionBar: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: String(localized: "updater.recheck"), icon: "arrow.clockwise", style: .secondary) {
                Task { await checkForUpdates() }
            }
            Spacer()
            Text(String(format: String(localized: "common.shownCount"), filteredApps.count, apps.count))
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
            Text(errorMessage ?? String(localized: "updater.error.checkFailed"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
            EmeraldButton(title: String(localized: "common.tryAgain"), icon: "arrow.clockwise", style: .secondary) {
                Task { await checkForUpdates() }
            }
        }
    }

    // MARK: - Actions

    @MainActor
    private func checkForUpdates() async {
        flowState = .scanning
        errorMessage = nil
        updateStates = [:]
        let result = await EmeraldBridge.shared.checkUpdates(
            checkBrew: false, checkMas: true, checkSparkle: true
        )
        checkResult = result
        apps = result.updatableApps.filter { $0.availability == .officialHandoffRequired }
        flowState = .loaded
    }

    @MainActor
    private func performOfficialHandoff(for app: FfiUpdatableApp) async {
        guard updateStates[app.bundleId] != .updating else { return }
        guard app.availability == .officialHandoffRequired else {
            updateStates[app.bundleId] = .failed(String(localized: "updater.refreshRequired"))
            return
        }
        updateStates[app.bundleId] = .updating
        guard app.updateSource == "Mac App Store" else {
            updateStates[app.bundleId] = .skipped(String(localized: "updater.useInAppUpdate"))
            return
        }

        let result = await EmeraldBridge.shared.handoffMacAppStore()
        switch result.terminal {
        case .skipped where result.reason == .officialHandoffRequired:
            updateStates[app.bundleId] = .skipped(result.outcome)
        case .failed:
            updateStates[app.bundleId] = .failed(result.outcome)
        default:
            updateStates[app.bundleId] = .failed(String(localized: "updater.refreshRequired"))
        }
    }

    // MARK: - Helpers

    private func countForFilter(_ filter: SourceFilter) -> Int {
        switch filter {
        case .all: return apps.count
        case .homebrew: return apps.filter { $0.updateSource == "Homebrew Cask" }.count
        case .macAppStore: return apps.filter { $0.updateSource == "Mac App Store" }.count
        case .sparkle: return apps.filter { $0.updateSource == "Sparkle (In-App)" }.count
        }
    }

    private var availableUpdates: [FfiUpdatableApp] {
        apps.filter { $0.availability == .updateAvailable }
    }

    private var officialHandoffs: [FfiUpdatableApp] {
        apps.filter { $0.availability == .officialHandoffRequired }
    }

    private func osUpdateDescription(_ check: FfiUpdateCheckResult) -> String {
        let version = check.osUpdateVersion.isEmpty
            ? String(localized: "updater.version.unknown")
            : check.osUpdateVersion
        let restart = check.osUpdateRequiresRestart
            ? String(localized: "updater.osUpdate.restartRequired")
            : String(localized: "updater.osUpdate.restartUnknown")
        return "\(version) · \(restart)"
    }

    @MainActor
    private func openSoftwareUpdateSettings() async {
        guard !osHandoffInProgress else { return }
        osHandoffInProgress = true
        osHandoffError = nil
        let result = await EmeraldBridge.shared.handoffOsUpdate()
        if result.terminal == .failed {
            osHandoffError = result.outcome
        }
        osHandoffInProgress = false
    }

    private func formatDuration(_ ms: UInt64) -> String {
        if ms < 1000 { return "\(ms)ms" }
        return String(format: "%.1fs", Double(ms) / 1000.0)
    }

    private func pluralSuffix(_ count: Int) -> String {
        count.pluralSuffix
    }
}

// MARK: - Previews

#Preview("Idle") {
    UpdaterView()
        .frame(width: 800, height: 600)
}
