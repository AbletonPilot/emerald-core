import SwiftUI
import EmeraldRustFFI

/// Extensions management view — discover and remove macOS extensions across 7 categories.
///
/// Mirrors CleanMyMac v5's Extensions screen with category tabs,
/// search filtering, and safe removal for user-installed extensions.
struct ExtensionsView: View {

    // MARK: - State

    @State private var flowState: FlowState = .idle
    @State private var extensions: [FfiExtensionInfo] = []
    @State private var categoryCounts: [FfiCategoryCount] = []
    @State private var totalCount: UInt64 = 0
    @State private var totalSize: UInt64 = 0
    @State private var selectedTab: CategoryTab = .all
    @State private var searchText = ""
    @State private var errorMessage: String?
    @State private var removeStates: [String: RemoveState] = [:]
    @Environment(\.emeraldReduceMotion) private var reduceMotion
    @State private var extensionToRemove: FfiExtensionInfo?
    @State private var showRemoveConfirm = false

    // MARK: - Filtered Extensions

    private var filteredExtensions: [FfiExtensionInfo] {
        extensions.filter { ext in
            let matchesTab = selectedTab.matches(ext.category)
            let matchesSearch = searchText.isEmpty
                || ext.name.localizedCaseInsensitiveContains(searchText)
                || (ext.bundleId ?? "").localizedCaseInsensitiveContains(searchText)
            return matchesTab && matchesSearch
        }
    }

    private var userRemovableCount: Int {
        extensions.filter { !$0.isSystem }.count
    }

    private var systemCount: Int {
        extensions.filter { $0.isSystem }.count
    }

    private var categoryCountForTab: Int {
        if selectedTab == .all { return extensions.count }
        return extensions.filter { selectedTab.matches($0.category) }.count
    }

    // MARK: - Body

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            content
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "extensions.title"))
        .alert(String(localized: "extensions.remove.title"), isPresented: $showRemoveConfirm, presenting: extensionToRemove) { ext in
            Button(String(localized: "Cancel"), role: .cancel) { }
            Button(String(localized: "Remove"), role: .destructive) {
                Task { await removeExtension(ext) }
            }
        } message: { ext in
            Text(String(format: String(localized: "extensions.remove.message"), ext.name))
        }
    }

    // MARK: - Header

    private var header: some View {
        ScreenHeader(
            icon: "puzzlepiece.extension.fill",
            tint: Theme.Tile.applications,
            title: String(localized: "extensions.title"),
            subtitle: headerSubtitle
        )
    }

    private var headerSubtitle: String {
        switch flowState {
        case .idle:     return String(localized: "extensions.subtitle.idle")
        case .scanning: return String(localized: "extensions.subtitle.scanning")
        case .loaded:   return String(format: String(localized: "extensions.subtitle.found"), Int(totalCount), formatBytes(totalSize))
        case .error:    return String(localized: "extensions.subtitle.error")
        }
    }

    // MARK: - Content

    @ViewBuilder
    private var content: some View {
        switch flowState {
        case .idle:
            idleContent
        case .scanning:
            scanningContent
        case .loaded:
            loadedContent
        case .error:
            errorContent
        }
    }

    // MARK: - Idle

    private var idleContent: some View {
        VStack(spacing: Theme.Spacing.xl) {
            Spacer()
            infoCard
            Button {
                Task { await scanExtensions() }
            } label: {
                Label(String(localized: "extensions.scan"), systemImage: "puzzlepiece.extension.fill")
                    .font(Theme.Font.cardTitle)
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.applications)
            .controlSize(.large)
            Spacer()
        }
        .frame(maxWidth: .infinity)
        .padding(Theme.Spacing.xl)
    }

    private var infoCard: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            Text(String(localized: "extensions.info.title"))
                .font(Theme.Font.sectionHeader)
                .foregroundStyle(Theme.textPrimary)

            infoRow(
                icon: "safari",
                title: String(localized: "extensions.info.browser.title"),
                description: String(localized: "extensions.info.browser.desc"),
                color: .blue
            )
            infoRow(
                icon: "magnifyingglass",
                title: String(localized: "extensions.info.spotlight.title"),
                description: String(localized: "extensions.info.spotlight.desc"),
                color: .purple
            )
            infoRow(
                icon: "gearshape",
                title: String(localized: "extensions.info.system.title"),
                description: String(localized: "extensions.info.system.desc"),
                color: .gray
            )
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: Theme.applications)
        .frame(maxWidth: 500)
    }

    private func infoRow(icon: String, title: String, description: String, color: Color) -> some View {
        InfoRow(icon: icon, color: color, title: title, description: description)
    }

    // MARK: - Scanning

    private var scanningContent: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Spacer()
            ProgressView()
                .controlSize(.large)
                .tint(Theme.applications)
            Text(String(localized: "extensions.subtitle.scanning"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
            Text(String(localized: "extensions.scanning.detail"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textTertiary)
                .multilineTextAlignment(.center)
            Spacer()
        }
        .frame(maxWidth: .infinity)
    }

    // MARK: - Loaded

    private var loadedContent: some View {
        VStack(spacing: 0) {
            summaryBar
            Divider()
            categoryTabs
            Divider()
            searchBar
            Divider()
            extensionList
        }
    }

    // MARK: - Summary Bar

    private var summaryBar: some View {
        HStack(spacing: Theme.Spacing.md) {
            summaryPill(label: String(localized: "extensions.summary.total"), value: "\(totalCount)", color: Theme.applications)
            summaryPill(
                label: String(localized: "extensions.summary.size"),
                value: formatBytes(totalSize),
                color: Theme.cleanup
            )
            summaryPill(
                label: String(localized: "extensions.summary.user"),
                value: "\(userRemovableCount)",
                color: Theme.emerald
            )
            summaryPill(
                label: String(localized: "extensions.summary.system"),
                value: "\(systemCount)",
                color: Theme.textTertiary
            )
            Spacer()
        }
        .padding(.horizontal, Theme.Spacing.xl)
        .padding(.vertical, Theme.Spacing.md)
    }

    private func summaryPill(label: String, value: String, color: Color) -> some View {
        HStack(spacing: Theme.Spacing.xs) {
            Circle()
                .fill(color)
                .frame(width: 8, height: 8)
            Text(label)
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            Text(value)
                .font(Theme.Font.cardTitle)
                .foregroundStyle(Theme.textPrimary)
        }
        .padding(.horizontal, Theme.Spacing.md)
        .padding(.vertical, Theme.Spacing.xs)
        .background(
            Capsule().fill(color.opacity(0.1))
        )
    }

    // MARK: - Category Tabs

    private var categoryTabs: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: Theme.Spacing.sm) {
                ForEach(CategoryTab.allCases) { tab in
                    categoryChip(tab)
                }
            }
            .padding(.horizontal, Theme.Spacing.xl)
            .padding(.vertical, Theme.Spacing.sm)
        }
    }

    private func categoryChip(_ tab: CategoryTab) -> some View {
        let count = tab == .all
            ? extensions.count
            : extensions.filter { tab.matches($0.category) }.count
        let isSelected = selectedTab == tab

        return Button {
            withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                selectedTab = tab
            }
        } label: {
            HStack(spacing: Theme.Spacing.xs) {
                Image(systemName: tab.icon)
                    .font(.system(size: 11))
                Text(tab.label)
                    .font(Theme.Font.caption)
                Text("(\(count))")
                    .font(Theme.Font.caption)
                    .foregroundStyle(isSelected ? .white.opacity(0.8) : Theme.textTertiary)
            }
            .padding(.horizontal, Theme.Spacing.md)
            .padding(.vertical, Theme.Spacing.xs)
            .background(
                Capsule().fill(isSelected ? tab.color : tab.color.opacity(0.1))
            )
            .foregroundStyle(isSelected ? .white : tab.color)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(String(format: String(localized: "extensions.filter.a11y"), tab.label, count))
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    // MARK: - Search Bar

    private var searchBar: some View {
        HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "magnifyingglass")
                .foregroundStyle(Theme.textTertiary)
            TextField(String(localized: "extensions.search.placeholder"), text: $searchText)
                .textFieldStyle(.plain)
                .font(Theme.Font.body)
            if !searchText.isEmpty {
                Button {
                    searchText = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(Theme.textTertiary)
                }
                .buttonStyle(.plain)
            }
            Text(String(format: String(localized: "extensions.search.results"), filteredExtensions.count))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textTertiary)
        }
        .padding(.horizontal, Theme.Spacing.xl)
        .padding(.vertical, Theme.Spacing.sm)
    }

    // MARK: - Extension List

    private var extensionList: some View {
        ScrollView {
            LazyVStack(spacing: 2) {
                ForEach(filteredExtensions, id: \.path) { ext in
                    ExtensionRow(
                        extension_: ext,
                        state: removeStates[ext.path] ?? .idle,
                        onRemove: {
                            extensionToRemove = ext
                            showRemoveConfirm = true
                        }
                    )
                }

                if filteredExtensions.isEmpty {
                    emptyState
                }
            }
            .padding(.horizontal, Theme.Spacing.lg)
            .padding(.vertical, Theme.Spacing.sm)
        }
    }

    private var emptyState: some View {
        VStack(spacing: Theme.Spacing.md) {
            Image(systemName: "puzzlepiece.extension")
                .font(.system(size: 32))
                .foregroundStyle(Theme.textTertiary)
            Text(String(localized: "extensions.empty.title"))
                .font(Theme.Font.cardTitle)
                .foregroundStyle(Theme.textSecondary)
            if !searchText.isEmpty {
                Text(String(localized: "extensions.empty.search"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textTertiary)
            } else if selectedTab != .all {
                Text(String(localized: "extensions.empty.category"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textTertiary)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, Theme.Spacing.xxl)
    }

    // MARK: - Error

    private var errorContent: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Spacer()
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 40))
                .foregroundStyle(Theme.danger)
            Text(String(localized: "extensions.error.title"))
                .font(Theme.Font.sectionHeader)
                .foregroundStyle(Theme.textPrimary)
            if let msg = errorMessage {
                Text(msg)
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 400)
            }
            Button {
                Task { await scanExtensions() }
            } label: {
                Label(String(localized: "extensions.tryAgain"), systemImage: "arrow.clockwise")
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.applications)
            Spacer()
        }
        .frame(maxWidth: .infinity)
    }

    // MARK: - Actions

    @MainActor
    private func scanExtensions() async {
        flowState = .scanning
        errorMessage = nil
        removeStates = [:]
        do {
            let result = try await EmeraldBridge.shared.scanExtensions()
            extensions = result.extensions
            categoryCounts = result.categoryCounts
            totalCount = result.totalCount
            totalSize = result.totalSize
            flowState = .loaded
        } catch {
            errorMessage = error.emeraldUserMessage
            flowState = .error
        }
    }

    @MainActor
    private func removeExtension(_ ext: FfiExtensionInfo) async {
        removeStates[ext.path] = .removing
        do {
            try await EmeraldBridge.shared.removeExtension(extensionPath: ext.path)
            removeStates[ext.path] = .removed
            // Remove from local list after short delay
            try? await Task.sleep(for: .seconds(1.5))
            withMotionAwareAnimation(reduceMotion: reduceMotion) {
                extensions.removeAll { $0.path == ext.path }
                removeStates.removeValue(forKey: ext.path)
                totalCount = UInt64(extensions.count)
                totalSize = extensions.reduce(0) { $0 + $1.size }
            }
        } catch {
            removeStates[ext.path] = .failed(error.emeraldUserMessage)
        }
    }

    // MARK: - Helpers

    private func formatBytes(_ bytes: UInt64) -> String {
        bytes.formattedBytes
    }
}

// MARK: - Preview

#Preview("Extensions — Idle") {
    ExtensionsView()
        .environment(AppState())
        .frame(width: 800, height: 600)
}
