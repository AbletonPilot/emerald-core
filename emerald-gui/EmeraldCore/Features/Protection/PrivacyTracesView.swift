import SwiftUI
import EmeraldRustFFI

/// Privacy Traces screen — clears the non-browser traces of recent activity:
/// macOS recent-items lists, the Messages preview cache, and chat-app
/// (Slack/Discord) caches. Everything is regenerable metadata or cache and is
/// removed by a fixed permanent policy, so the scan pre-selects every category
/// for a one-gesture clear behind explicit destructive confirmation.
///
/// Flow: Idle → Scan → Review (per-category select) → Remove → Completed.
struct PrivacyTracesView: View {

    @StateObject private var viewModel: PrivacyTracesViewModel
    @State private var expandedCategories: Set<String> = []

    init(viewModel: PrivacyTracesViewModel = PrivacyTracesViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var state: PrivacyTracesViewModel.FlowState { viewModel.flowState }
    private var categories: [FfiPrivacyTraceCategory] { viewModel.categories }

    var body: some View {
        Group {
            if case .idle = state {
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
        .navigationTitle(String(localized: "privacytraces.title"))
        .confirmationDialog(
            String(localized: "privacytraces.confirm.title"),
            isPresented: $viewModel.showConfirmation,
            titleVisibility: .visible
        ) {
            Button(String(localized: "privacytraces.confirm.delete"), role: .destructive) {
                Task { await viewModel.executeCleanup() }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: {
            Text(String(
                format: viewModel.confirmationMessage,
                viewModel.selectedPaths.count,
                viewModel.selectedBytesTotal.formattedBytes
            ))
        }
    }

    // MARK: - Idle State

    private var idleView: some View {
        IdleHero(
            icon: "eye.slash.fill",
            tint: .orange,
            title: String(localized: "privacytraces.title"),
            subtitle: String(localized: "privacytraces.status.idle")
        ) {
            CircularScanButton(
                title: String(localized: "common.scan"),
                tint: .orange
            ) {
                Task { await viewModel.startScan() }
            }
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        VStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "eye.slash.fill")
                .font(.system(size: 48))
                .foregroundStyle(.orange)

            Text(String(localized: "privacytraces.title"))
                .font(Theme.Font.screenTitle)

            Text(statusDescription)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .padding(.top, Theme.Spacing.lg)
    }

    private var statusDescription: String {
        switch state {
        case .idle:
            return String(localized: "privacytraces.status.idle")
        case .scanning:
            return String(localized: "privacytraces.status.scanning")
        case .loaded:
            let total = viewModel.scanResult?.totalSize ?? 0
            return String(
                format: String(localized: "privacytraces.status.found"),
                viewModel.totalItemCount, total.formattedBytes
            )
        case .cleaning:
            return viewModel.cleaningMessage
        case let .completed(bytesFreed, _):
            return String(format: String(localized: "privacytraces.status.completed"), bytesFreed.formattedBytes)
        case let .error(message):
            return message
        }
    }

    // MARK: - Flow content

    @ViewBuilder
    private var flowContent: some View {
        switch state {
        case .idle:
            EmeraldButton.scan(String(localized: "privacytraces.scan")) {
                Task { await viewModel.startScan() }
            }
        case .scanning:
            progressView(String(localized: "privacytraces.status.scanning"))
        case .loaded:
            loadedView
        case .cleaning:
            progressView(viewModel.cleaningMessage)
        case .completed:
            completedView
        case .error:
            errorView
        }
    }

    private func progressView(_ label: String) -> some View {
        LoadingStateView(
            message: label,
            color: .orange
        )
    }

    // MARK: - Loaded / review

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if categories.isEmpty {
                emptyView
            } else {
                summaryHeader
                ForEach(categories, id: \.id) { category in
                    categorySection(category)
                }
                actionButtons
            }
        }
    }

    private var emptyView: some View {
        EmptyStateView(
            icon: "checkmark.circle.fill",
            title: String(localized: "privacytraces.empty.title"),
            message: String(localized: "privacytraces.empty.message"),
            actionTitle: String(localized: "privacytraces.scanAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }

    private var summaryHeader: some View {
        HStack(spacing: Theme.Spacing.lg) {
            VStack(alignment: .leading, spacing: 2) {
                Text(viewModel.selectedBytesTotal.formattedBytes)
                    .font(Theme.Font.metricMedium)
                    .foregroundStyle(.orange)
                    .monospacedDigit()
                Text(String(
                    format: String(localized: "privacytraces.selected"),
                    "\(viewModel.selectedPaths.count)/\(viewModel.totalItemCount)"
                ))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            Button(action: toggleSelectAll) {
                Text(String(localized: viewModel.allSelected
                    ? "privacytraces.deselectAll" : "privacytraces.selectAll"))
                    .font(Theme.Font.caption)
            }
            .buttonStyle(.plain)
            .foregroundStyle(.orange)
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: .orange)
        .accessibilityElement(children: .combine)
    }

    private func toggleSelectAll() {
        if viewModel.allSelected {
            viewModel.clearSelection()
        } else {
            viewModel.selectAll()
        }
    }

    // MARK: - Category section

    private func categorySection(_ category: FfiPrivacyTraceCategory) -> some View {
        let isExpanded = expandedCategories.contains(category.id)
        return VStack(spacing: 0) {
            categoryHeaderRow(category, isExpanded: isExpanded)
            if isExpanded {
                Divider().padding(.leading, 52)
                LazyVStack(spacing: 0) {
                    ForEach(category.items, id: \.path) { item in
                        itemRow(item)
                        if item.path != category.items.last?.path {
                            Divider().padding(.leading, 52)
                        }
                    }
                }
            }
        }
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
    }

    private func categoryHeaderRow(_ category: FfiPrivacyTraceCategory, isExpanded: Bool) -> some View {
        let selected = viewModel.isCategorySelected(category)
        let partial = viewModel.isCategoryPartiallySelected(category)
        let symbol = selected ? "checkmark.circle.fill" : (partial ? "minus.circle.fill" : "circle")
        return HStack(spacing: Theme.Spacing.md) {
            Button {
                viewModel.toggleCategory(category)
            } label: {
                Image(systemName: symbol)
                    .font(.system(size: 18))
                    .foregroundStyle(selected || partial ? .orange : Color.secondary)
            }
            .buttonStyle(.plain)

            Image(systemName: categoryIcon(category.id))
                .font(.system(size: 16))
                .foregroundStyle(.orange)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(Color.orange.opacity(0.1)))

            VStack(alignment: .leading, spacing: 2) {
                Text(categoryName(category.id))
                    .font(Theme.Font.cardTitle)
                Text(categoryDescription(category.id))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
            }

            Spacer()

            SizeLabel(bytes: category.totalSize, style: .compact)

            Button {
                toggleExpanded(category.id)
            } label: {
                Image(systemName: isExpanded ? "chevron.down" : "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(Theme.textSecondary)
                    .frame(width: 24, height: 24)
                    .hoverHighlight()
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
        .contentShape(Rectangle())
        .onTapGesture { viewModel.toggleCategory(category) }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(categoryName(category.id)), \(category.totalSize.formattedBytes)")
        .accessibilityAddTraits(selected ? [.isSelected, .isButton] : .isButton)
    }

    private func itemRow(_ item: FfiPrivacyTraceItem) -> some View {
        let isSelected = viewModel.selectedPaths.contains(item.path)
        return HStack(spacing: Theme.Spacing.md) {
            Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                .font(.system(size: 15))
                .foregroundStyle(isSelected ? .orange : Color.secondary)

            Text(item.label)
                .font(Theme.Font.caption)
                .lineLimit(1)
                .truncationMode(.middle)

            Spacer()

            SizeLabel(bytes: item.size, style: .compact)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.leading, 52)
        .padding(.trailing, Theme.Spacing.md)
        .hoverHighlight()
        .contentShape(Rectangle())
        .onTapGesture { viewModel.toggleItem(path: item.path) }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(item.label), \(item.size.formattedBytes)")
        .accessibilityAddTraits(isSelected ? [.isSelected, .isButton] : .isButton)
    }

    private func toggleExpanded(_ id: String) {
        if expandedCategories.contains(id) {
            expandedCategories.remove(id)
        } else {
            expandedCategories.insert(id)
        }
    }

    // MARK: - Category presentation (keyed by stable id)

    private func categoryName(_ id: String) -> String {
        switch id {
        case "recent_items": return String(localized: "privacytraces.category.recent_items")
        case "messages_cache": return String(localized: "privacytraces.category.messages_cache")
        case "app_caches": return String(localized: "privacytraces.category.app_caches")
        default: return id
        }
    }

    private func categoryDescription(_ id: String) -> String {
        switch id {
        case "recent_items": return String(localized: "privacytraces.category.recent_items.desc")
        case "messages_cache": return String(localized: "privacytraces.category.messages_cache.desc")
        case "app_caches": return String(localized: "privacytraces.category.app_caches.desc")
        default: return ""
        }
    }

    private func categoryIcon(_ id: String) -> String {
        switch id {
        case "recent_items": return "clock.arrow.circlepath"
        case "messages_cache": return "message.fill"
        case "app_caches": return "app.badge.fill"
        default: return "eye.slash.fill"
        }
    }

    // MARK: - Action buttons

    private var actionButtons: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: String(localized: "privacytraces.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                Task { await viewModel.startScan() }
            }
            EmeraldButton(
                title: viewModel.cleanupActionTitle,
                icon: "delete.left.fill",
                style: .destructive,
                isDisabled: !viewModel.hasSelection
            ) {
                viewModel.requestClean()
            }
        }
    }

    // MARK: - Completed

    private var completedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 48))
                .foregroundStyle(Theme.success)
            Text(String(localized: "privacytraces.completed.title"))
                .font(Theme.Font.sectionHeader)
            Text(statusDescription)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
            EmeraldButton(title: String(localized: "privacytraces.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                viewModel.restartFlow()
                Task { await viewModel.startScan() }
            }
        }
    }

    // MARK: - Error

    private var errorView: some View {
        ErrorStateView(
            message: statusDescription,
            retryTitle: String(localized: "privacytraces.tryAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }
}

// MARK: - Previews

#Preview("Privacy Traces") {
    PrivacyTracesView()
        .frame(width: 800, height: 600)
}
