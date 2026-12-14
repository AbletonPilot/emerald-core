import SwiftUI
import EmeraldRustFFI

/// System Extensions screen — inventories macOS System Extensions (DriverKit
/// drivers, Network Extensions, Endpoint Security agents) grouped by category,
/// with a guarded per-extension deactivation action.
///
/// Distinct from ``ExtensionsView`` (Safari / browser / Spotlight app
/// extensions). Detection-first: Endpoint Security agents are shown but never
/// offer a deactivate action; deactivating anything else needs a confirmation
/// and triggers the native administrator prompt.
struct SystemExtensionsView: View {

    @StateObject private var viewModel: SystemExtensionsViewModel

    init(viewModel: SystemExtensionsViewModel = SystemExtensionsViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var state: SystemExtensionsViewModel.FlowState { viewModel.flowState }

    var body: some View {
        ScrollView {
            VStack(spacing: Theme.Spacing.xl) {
                headerSection
                flowContent
            }
            .padding(Theme.Spacing.xl)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "systemExtensions.title"))
        .confirmationDialog(
            String(localized: "systemExtensions.confirm.title"),
            isPresented: $viewModel.showDeactivateConfirmation,
            titleVisibility: .visible,
            presenting: viewModel.pendingDeactivation
        ) { ext in
            Button(String(localized: "systemExtensions.confirm.deactivate"), role: .destructive) {
                Task { await viewModel.confirmDeactivate() }
            }
            Button(String(localized: "Cancel"), role: .cancel) { viewModel.cancelDeactivate() }
        } message: { ext in
            Text(String(format: String(localized: "systemExtensions.confirm.message"), ext.name))
        }
        .alert(
            String(localized: "systemExtensions.error.title"),
            isPresented: deactivateErrorBinding,
            presenting: viewModel.deactivateError
        ) { _ in
            Button(String(localized: "OK"), role: .cancel) {}
        } message: { message in
            Text(message)
        }
    }

    private var deactivateErrorBinding: Binding<Bool> {
        Binding(
            get: { viewModel.deactivateError != nil },
            set: { if !$0 { viewModel.deactivateError = nil } }
        )
    }

    // MARK: - Header

    private var headerSection: some View {
        ScreenHeader(
            icon: "puzzlepiece.extension.fill",
            tint: Theme.Tile.applications,
            title: String(localized: "systemExtensions.title"),
            subtitle: statusDescription
        )
    }

    private var statusDescription: String {
        switch state {
        case .idle:
            return String(localized: "systemExtensions.status.idle")
        case .scanning:
            return String(localized: "systemExtensions.status.scanning")
        case .loaded:
            return String(
                format: String(localized: "systemExtensions.status.found"),
                viewModel.extensions.count, viewModel.deactivatableCount
            )
        case let .error(message):
            return message
        }
    }

    // MARK: - Flow content

    @ViewBuilder
    private var flowContent: some View {
        switch state {
        case .idle:
            EmeraldButton.scan(String(localized: "systemExtensions.scan")) {
                Task { await viewModel.startScan() }
            }
        case .scanning:
            scanningView
        case .loaded:
            loadedView
        case .error:
            errorView
        }
    }

    private var scanningView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            ProgressRing(progress: nil, lineWidth: 8, size: 80, color: Theme.applications)
            Text(String(localized: "systemExtensions.status.scanning"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
        }
    }

    // MARK: - Loaded

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if viewModel.isEmpty {
                emptyView
            } else {
                ForEach(viewModel.groupedExtensions, id: \.category) { group in
                    categorySection(group.category, items: group.items)
                }
                rescanButton
            }
        }
    }

    private var emptyView: some View {
        EmptyStateView(
            icon: "checkmark.shield.fill",
            title: String(localized: "systemExtensions.empty.title"),
            message: String(localized: "systemExtensions.empty.message"),
            actionTitle: String(localized: "systemExtensions.scanAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }

    private func categorySection(_ category: String, items: [FfiSystemExtension]) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            HStack(spacing: Theme.Spacing.xs) {
                Image(systemName: categoryIcon(category))
                    .font(.system(size: 12))
                Text(localizedCategory(category))
                    .font(Theme.Font.sectionHeader)
                Text("(\(items.count))")
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            .foregroundStyle(Theme.applications)

            LazyVStack(spacing: 0) {
                ForEach(items, id: \.bundleId) { ext in
                    extensionRow(ext)
                    if ext.bundleId != items.last?.bundleId {
                        Divider().padding(.leading, Theme.Spacing.md)
                    }
                }
            }
            .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
            .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
        }
    }

    private func extensionRow(_ ext: FfiSystemExtension) -> some View {
        HStack(spacing: Theme.Spacing.md) {
            VStack(alignment: .leading, spacing: 3) {
                Text(ext.name)
                    .font(Theme.Font.cardTitle)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(subtitle(ext))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                statusBadges(ext)
            }

            Spacer()

            deactivateControl(ext)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(accessibilityLabel(ext))
    }

    private func subtitle(_ ext: FfiSystemExtension) -> String {
        let team = ext.teamId.isEmpty ? String(localized: "systemExtensions.noTeam") : ext.teamId
        return "\(ext.bundleId) · \(team) · v\(ext.version)"
    }

    @ViewBuilder
    private func statusBadges(_ ext: FfiSystemExtension) -> some View {
        HStack(spacing: Theme.Spacing.xs) {
            badge(
                text: ext.active
                    ? String(localized: "systemExtensions.badge.active")
                    : String(localized: "systemExtensions.badge.inactive"),
                color: ext.active ? Theme.success : Theme.textTertiary
            )
            if ext.securityCritical {
                badge(
                    text: String(localized: "systemExtensions.badge.protected"),
                    color: Theme.warning,
                    icon: "lock.shield.fill"
                )
            }
        }
    }

    private func badge(text: String, color: Color, icon: String? = nil) -> some View {
        HStack(spacing: 3) {
            if let icon {
                Image(systemName: icon).font(.system(size: 9))
            }
            Text(text).font(.system(size: 10, weight: .medium))
        }
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(Capsule().fill(color.opacity(0.15)))
        .foregroundStyle(color)
    }

    @ViewBuilder
    private func deactivateControl(_ ext: FfiSystemExtension) -> some View {
        if viewModel.canDeactivate(ext) {
            if viewModel.deactivatingBundleId == ext.bundleId {
                ProgressView().controlSize(.small)
            } else {
                Button(role: .destructive) {
                    viewModel.requestDeactivate(ext)
                } label: {
                    Text(String(localized: "systemExtensions.deactivate"))
                        .font(Theme.Font.caption)
                }
                .buttonStyle(.bordered)
                .tint(Theme.danger)
                .disabled(viewModel.isDeactivating)
            }
        } else {
            // Endpoint Security — no deactivate action; direct the user to the vendor.
            Text(String(localized: "systemExtensions.vendorManaged"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .frame(maxWidth: 140, alignment: .trailing)
                .multilineTextAlignment(.trailing)
        }
    }

    private var rescanButton: some View {
        EmeraldButton(
            title: String(localized: "systemExtensions.scanAgain"),
            icon: "arrow.clockwise",
            style: .secondary
        ) {
            Task { await viewModel.startScan() }
        }
    }

    // MARK: - Error

    private var errorView: some View {
        ErrorStateView(
            message: statusDescription,
            retryTitle: String(localized: "systemExtensions.tryAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }

    // MARK: - Category display

    private func localizedCategory(_ category: String) -> String {
        switch category {
        case "Endpoint Security": return String(localized: "systemExtensions.category.endpointSecurity")
        case "Network Extension": return String(localized: "systemExtensions.category.networkExtension")
        case "Driver Extension":  return String(localized: "systemExtensions.category.driverExtension")
        default:                  return String(localized: "systemExtensions.category.other")
        }
    }

    private func categoryIcon(_ category: String) -> String {
        switch category {
        case "Endpoint Security": return "lock.shield.fill"
        case "Network Extension": return "network"
        case "Driver Extension":  return "cpu"
        default:                  return "puzzlepiece.extension.fill"
        }
    }

    private func accessibilityLabel(_ ext: FfiSystemExtension) -> String {
        let activeState = ext.active
            ? String(localized: "systemExtensions.badge.active")
            : String(localized: "systemExtensions.badge.inactive")
        let critical = ext.securityCritical ? ", \(String(localized: "systemExtensions.badge.protected"))" : ""
        return "\(ext.name), \(localizedCategory(ext.category)), \(activeState)\(critical)"
    }
}

// MARK: - Previews

#Preview("System Extensions") {
    SystemExtensionsView()
        .frame(width: 800, height: 600)
}
