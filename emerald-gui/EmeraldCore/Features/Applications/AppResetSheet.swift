import SwiftUI
import EmeraldRustFFI

/// Modal sheet that resets one installed app to its first-launch state.
///
/// Presented from ``AppDetailSheet``. Keeps the `.app` bundle and permanently removes only
/// the app's support state, grouped into safety tiers. The scan runs on appear;
/// the safe tiers (caches / saved state / logs) are pre-selected, while
/// preferences and user data are opt-in and badged accordingly. Everything is
/// routed through the confirmed permanent-delete authority (irreversible).
///
/// Flow: Scanning → Review (per-tier select) → Reset → Completed.
struct AppResetSheet: View {

    let app: FfiInstalledApp

    @StateObject private var viewModel = AppResetViewModel()
    @State private var expandedCategories: Set<String> = []
    @Environment(\.dismiss) private var dismiss

    private var state: AppResetViewModel.FlowState { viewModel.flowState }
    private var categories: [FfiResetCategory] { viewModel.categories }
    private var confirmationPresented: Binding<Bool> {
        Binding(
            get: { viewModel.showConfirmation },
            set: { viewModel.confirmationPresentationChanged($0) }
        )
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            ScrollView {
                flowContent
                    .padding(Theme.Spacing.xl)
            }
            Divider()
            footer
        }
        .frame(minWidth: 520, minHeight: 480)
        .task {
            // Only scan once; re-presentation keeps prior results.
            if case .idle = state {
                await viewModel.startScan(bundleId: app.bundleId, appName: app.name)
            }
        }
        .confirmationDialog(
            String(localized: "appReset.confirm.title"),
            isPresented: confirmationPresented,
            titleVisibility: .visible
        ) {
            Button(String(localized: "appReset.confirm.reset"), role: .destructive) {
                viewModel.confirmationWillExecute()
                Task { await viewModel.executeReset() }
            }
            Button(String(localized: "Cancel"), role: .cancel) {
                Task { await viewModel.cancelConfirmation() }
            }
        } message: {
            Text(confirmationMessage)
        }
        .onDisappear { Task { await viewModel.cancelConfirmation() } }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(String(format: String(localized: "appReset.a11y.title"), app.name))
    }

    // MARK: - Header

    private var header: some View {
        HStack(spacing: Theme.Spacing.md) {
            Image(systemName: "arrow.counterclockwise.circle.fill")
                .font(.system(size: 30))
                .foregroundStyle(Theme.applications)
            VStack(alignment: .leading, spacing: 2) {
                Text(String(localized: "appReset.title"))
                    .font(Theme.Font.screenTitle)
                Text(String(format: String(localized: "appReset.subtitle"), app.name))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
            }
            Spacer()
            Button { dismiss() } label: {
                Image(systemName: "xmark.circle.fill")
                    .font(.system(size: 20))
                    .foregroundStyle(.tertiary)
            }
            .buttonStyle(.plain)
            .keyboardShortcut(.cancelAction)
            .accessibilityLabel(String(localized: "appReset.a11y.close"))
        }
        .padding(Theme.Spacing.lg)
    }

    // MARK: - Flow content

    @ViewBuilder
    private var flowContent: some View {
        switch state {
        case .idle, .scanning:
            progressView(String(localized: "appReset.status.scanning"))
        case .loaded:
            loadedView
        case .resetting:
            progressView(String(localized: "appReset.status.resetting"))
        case .completed:
            completedView
        case .error:
            errorView
        }
    }

    private func progressView(_ label: String) -> some View {
        LoadingStateView(
            message: label,
            color: Theme.applications
        )
        .frame(maxWidth: .infinity)
        .padding(.vertical, Theme.Spacing.xl)
    }

    // MARK: - Loaded / review

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if categories.isEmpty {
                emptyView
            } else {
                summaryHeader
                ForEach(warningBanners, id: \.self) { warningBanner($0) }
                ForEach(categories, id: \.id) { categorySection($0) }
                Text(String(localized: "appReset.trashNote"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

    private var warningBanners: [String] { viewModel.warnings }

    private func warningBanner(_ text: String) -> some View {
        HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(Theme.warning)
            Text(text)
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            Spacer()
        }
        .padding(Theme.Spacing.md)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.warning.opacity(0.10)))
    }

    private var emptyView: some View {
        VStack(spacing: Theme.Spacing.md) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 44))
                .foregroundStyle(Theme.success)
            Text(String(localized: "appReset.empty.title"))
                .font(Theme.Font.sectionHeader)
            Text(String(localized: "appReset.empty.message"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, Theme.Spacing.lg)
    }

    private var summaryHeader: some View {
        HStack(spacing: Theme.Spacing.lg) {
            VStack(alignment: .leading, spacing: 2) {
                Text(viewModel.selectedBytesTotal.formattedBytes)
                    .font(Theme.Font.metricMedium)
                    .foregroundStyle(Theme.applications)
                    .monospacedDigit()
                Text(String(
                    format: String(localized: "appReset.selected"),
                    viewModel.selectedItemCount, viewModel.totalItemCount
                ))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            }
            Spacer()
            Button(action: toggleSelectAll) {
                Text(String(localized: viewModel.allSelected
                    ? "appReset.deselectAll" : "appReset.selectAll"))
                    .font(Theme.Font.caption)
            }
            .buttonStyle(.plain)
            .foregroundStyle(Theme.applications)
        }
        .padding(Theme.Spacing.lg)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .accessibilityElement(children: .combine)
    }

    private func toggleSelectAll() {
        if viewModel.allSelected { viewModel.clearSelection() } else { viewModel.selectAll() }
    }

    // MARK: - Tier section

    private func categorySection(_ category: FfiResetCategory) -> some View {
        let isExpanded = expandedCategories.contains(category.id)
        return VStack(spacing: 0) {
            categoryHeaderRow(category, isExpanded: isExpanded)
            if isExpanded, !category.items.isEmpty {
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

    private func categoryHeaderRow(_ category: FfiResetCategory, isExpanded: Bool) -> some View {
        let selected = viewModel.isCategorySelected(category.id)
        return HStack(spacing: Theme.Spacing.md) {
            Button {
                viewModel.toggleCategory(category.id)
            } label: {
                Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                    .font(.system(size: 18))
                    .foregroundStyle(selected ? Theme.applications : Color.secondary)
            }
            .buttonStyle(.plain)

            Image(systemName: categoryIcon(category.id))
                .font(.system(size: 16))
                .foregroundStyle(Theme.applications)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(Theme.applications.opacity(0.1)))

            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: Theme.Spacing.xs) {
                    Text(categoryName(category.id))
                        .font(Theme.Font.cardTitle)
                    if !category.isSafeDefault {
                        optInBadge
                    }
                }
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
        .onTapGesture { viewModel.toggleCategory(category.id) }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(categoryName(category.id)), \(category.totalSize.formattedBytes)")
        .accessibilityAddTraits(selected ? [.isSelected, .isButton] : .isButton)
    }

    private var optInBadge: some View {
        Text(String(localized: "appReset.badge.optIn"))
            .font(.system(size: 9, weight: .semibold))
            .foregroundStyle(Theme.warning)
            .padding(.horizontal, 5)
            .padding(.vertical, 1)
            .background(Capsule().fill(Theme.warning.opacity(0.15)))
    }

    /// Items are listed for transparency only — selection is per-tier, so the
    /// row carries no individual checkbox.
    private func itemRow(_ item: FfiResetItem) -> some View {
        HStack(spacing: Theme.Spacing.md) {
            Image(systemName: "doc")
                .font(.system(size: 12))
                .foregroundStyle(.tertiary)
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
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(item.label), \(item.size.formattedBytes)")
    }

    private func toggleExpanded(_ id: String) {
        if expandedCategories.contains(id) { expandedCategories.remove(id) }
        else { expandedCategories.insert(id) }
    }

    // MARK: - Completed / error

    private var completedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 48))
                .foregroundStyle(Theme.success)
            Text(String(localized: "appReset.completed.title"))
                .font(Theme.Font.sectionHeader)
            if case let .completed(bytesFreed, itemsCleaned) = state {
                Text(String(
                    format: String(localized: "appReset.completed.message"),
                    Int(itemsCleaned), bytesFreed.formattedBytes
                ))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, Theme.Spacing.lg)
    }

    private var errorView: some View {
        VStack(spacing: Theme.Spacing.md) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 40))
                .foregroundStyle(Theme.danger)
            Text(errorMessage)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
            EmeraldButton(title: String(localized: "appReset.tryAgain"), icon: "arrow.clockwise", style: .secondary) {
                Task {
                    viewModel.restartFlow()
                    await viewModel.startScan(bundleId: app.bundleId, appName: app.name)
                }
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, Theme.Spacing.lg)
    }

    private var errorMessage: String {
        if case let .error(message) = state { return message }
        return ""
    }

    // MARK: - Footer

    private var footer: some View {
        HStack {
            Button(String(localized: "appReset.action.done")) { dismiss() }
                .keyboardShortcut(.cancelAction)
            Spacer()
            if case .loaded = state, !categories.isEmpty {
                EmeraldButton(
                    title: String(localized: "appReset.action.reset"),
                    icon: "arrow.counterclockwise",
                    style: .destructive,
                    size: .small,
                    isDisabled: !viewModel.hasSelection
                ) {
                    viewModel.requestReset()
                }
            }
        }
        .padding(.horizontal, Theme.Spacing.lg)
        .padding(.vertical, Theme.Spacing.md)
    }

    private var confirmationMessage: String {
        let base = String(
            format: String(localized: "appReset.confirm.message"),
            viewModel.confirmationItemCount, app.name, viewModel.confirmationBytesTotal.formattedBytes
        )
        if viewModel.confirmationIncludesSensitive {
            return base + "\n\n" + String(localized: "appReset.confirm.sensitive")
        }
        return base
    }

    // MARK: - Tier presentation (keyed by stable id)

    private func categoryName(_ id: String) -> String {
        switch id {
        case "caches": return String(localized: "appReset.category.caches")
        case "saved_state": return String(localized: "appReset.category.saved_state")
        case "logs": return String(localized: "appReset.category.logs")
        case "preferences": return String(localized: "appReset.category.preferences")
        case "user_data": return String(localized: "appReset.category.user_data")
        default: return id
        }
    }

    private func categoryDescription(_ id: String) -> String {
        switch id {
        case "caches": return String(localized: "appReset.category.caches.desc")
        case "saved_state": return String(localized: "appReset.category.saved_state.desc")
        case "logs": return String(localized: "appReset.category.logs.desc")
        case "preferences": return String(localized: "appReset.category.preferences.desc")
        case "user_data": return String(localized: "appReset.category.user_data.desc")
        default: return ""
        }
    }

    private func categoryIcon(_ id: String) -> String {
        switch id {
        case "caches": return "internaldrive.fill"
        case "saved_state": return "macwindow"
        case "logs": return "doc.text.fill"
        case "preferences": return "gearshape.fill"
        case "user_data": return "folder.fill"
        default: return "arrow.counterclockwise"
        }
    }
}

// MARK: - Preview

#Preview("App Reset") {
    AppResetSheet(
        app: FfiInstalledApp(
            inventoryId: "preview-slack",
            name: "Slack",
            bundleId: "com.tinyspeck.slackmacgap",
            path: "/Applications/Slack.app",
            version: "4.40.0",
            size: 312_000_000,
            isAppStore: false
        )
    )
}
