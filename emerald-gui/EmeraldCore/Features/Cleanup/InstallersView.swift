import SwiftUI
import EmeraldRustFFI

/// Installers screen — finds `.dmg` / `.pkg` / `.mpkg` files in `~/Downloads`
/// whose app is already installed, and permanently removes selected safe items.
///
/// Flow: Idle → Scan → Review (select) → Clean → Completed.
///
/// Maps to CleanMyMac v5's "already-installed installers" cleanup. Only
/// installers whose app is present are pre-selected; everything routes to the
/// permanent policy behind a confirmation dialog.
struct InstallersView: View {

    @StateObject private var viewModel: InstallersViewModel

    init(viewModel: InstallersViewModel = InstallersViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var state: InstallersViewModel.FlowState { viewModel.flowState }
    private var items: [FfiInstallerItem] { viewModel.items }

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
        .navigationTitle(String(localized: "installers.title"))
        .confirmationDialog(
            viewModel.confirmationTitle,
            isPresented: $viewModel.showConfirmation,
            titleVisibility: .visible
        ) {
            Button(viewModel.confirmationActionTitle, role: .destructive) {
                Task { await viewModel.executeCleanup() }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: {
            Text(viewModel.confirmationMessage)
        }
    }

    // MARK: - Idle State

    private var idleView: some View {
        IdleHero(
            icon: "shippingbox.fill",
            tint: Theme.applications,
            title: String(localized: "installers.title"),
            subtitle: String(localized: "installers.status.idle")
        ) {
            CircularScanButton(
                title: String(localized: "common.scan"),
                tint: Theme.applications
            ) {
                Task { await viewModel.startScan() }
            }
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        VStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "shippingbox.fill")
                .font(.system(size: 48))
                .foregroundStyle(Theme.applications)

            Text(String(localized: "installers.title"))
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
            return String(localized: "installers.status.idle")
        case .scanning:
            return String(localized: "installers.status.scanning")
        case .loaded:
            return String(
                format: String(localized: "installers.status.found"),
                viewModel.alreadyInstalledCount, viewModel.reclaimableSize.formattedBytes
            )
        case .cleaning:
            return viewModel.cleaningMessage
        case let .completed(bytesFreed, _):
            return viewModel.completedMessage(bytesFreed: bytesFreed)
        case let .error(message):
            return message
        }
    }

    // MARK: - Flow content

    @ViewBuilder
    private var flowContent: some View {
        switch state {
        case .idle:
            // Idle renders as the full-height hero outside this flow.
            EmptyView()
        case .scanning:
            scanningView
        case .loaded:
            loadedView
        case .cleaning:
            cleaningView
        case .completed:
            completedView
        case .error:
            errorView
        }
    }

    private var scanningView: some View {
        LoadingStateView(
            message: String(localized: "installers.status.scanning"),
            color: Theme.applications
        )
    }

    // MARK: - Loaded / review

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if items.isEmpty {
                emptyView
            } else {
                summaryHeader
                installerList
                actionButtons
            }
        }
    }

    private var emptyView: some View {
        EmptyStateView(
            icon: "checkmark.circle.fill",
            title: String(localized: "installers.empty.title"),
            message: String(localized: "installers.empty.message"),
            actionTitle: String(localized: "installers.scanAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }

    private var summaryHeader: some View {
        HStack(spacing: Theme.Spacing.lg) {
            VStack(alignment: .leading, spacing: 2) {
                Text(viewModel.selectedBytesTotal.formattedBytes)
                    .font(Theme.Font.metricMedium)
                    .foregroundStyle(Theme.applications)
                    .monospacedDigit()
                Text(String(
                    format: String(localized: "installers.selected"),
                    "\(viewModel.selectedCount)/\(items.count)"
                ))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            Button(action: toggleSelectAll) {
                Text(String(localized: viewModel.allInstalledSelected
                    ? "installers.deselectAll" : "installers.selectInstalled"))
                    .font(Theme.Font.caption)
            }
            .buttonStyle(.plain)
            .foregroundStyle(Theme.applications)
            .disabled(viewModel.alreadyInstalledCount == 0)
        }
        .padding(Theme.Spacing.lg)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .accessibilityElement(children: .combine)
    }

    private func toggleSelectAll() {
        if viewModel.allInstalledSelected {
            viewModel.clearSelection()
        } else {
            viewModel.selectAllInstalled()
        }
    }

    private var installerList: some View {
        LazyVStack(spacing: 0) {
            ForEach(items, id: \.path) { item in
                installerRow(item)
                if item.path != items.last?.path {
                    Divider().padding(.leading, 52)
                }
            }
        }
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
    }

    private func installerRow(_ item: FfiInstallerItem) -> some View {
        let isSelected = viewModel.isSelected(item.path)
        let name = (item.path as NSString).lastPathComponent
        return HStack(spacing: Theme.Spacing.md) {
            Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                .font(.system(size: 18))
                .foregroundStyle(isSelected ? Theme.applications : Color.secondary)

            Image(systemName: kindIcon(item.kind))
                .font(.system(size: 16))
                .foregroundStyle(Theme.applications)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(Theme.applications.opacity(0.1)))

            VStack(alignment: .leading, spacing: 2) {
                Text(name)
                    .font(Theme.Font.cardTitle)
                    .lineLimit(1)
                    .truncationMode(.middle)
                installedBadge(item)
            }

            Spacer()

            SizeLabel(bytes: item.size, style: .compact)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
        .hoverHighlight()
        .contentShape(Rectangle())
        .onTapGesture { viewModel.toggleSelection(path: item.path) }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(name), \(item.size.formattedBytes)")
        .accessibilityAddTraits(isSelected ? [.isSelected, .isButton] : .isButton)
    }

    @ViewBuilder
    private func installedBadge(_ item: FfiInstallerItem) -> some View {
        if let app = item.matchedApp {
            HStack(spacing: 3) {
                Image(systemName: "checkmark.seal.fill")
                    .font(.system(size: 9))
                Text(String(format: String(localized: "installers.badge.installed"), app))
                    .font(.system(size: 10, weight: .medium))
            }
            .foregroundStyle(Theme.success)
        } else {
            Text(String(localized: "installers.badge.notFound"))
                .font(.system(size: 10))
                .foregroundStyle(Theme.textSecondary)
        }
    }

    private func kindIcon(_ kind: String) -> String {
        switch kind {
        case "dmg": return "opticaldiscdrive.fill"
        case "pkg", "mpkg": return "shippingbox.fill"
        default: return "doc.fill"
        }
    }

    private var actionButtons: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: String(localized: "installers.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                Task { await viewModel.startScan() }
            }
            EmeraldButton(
                title: viewModel.cleanupActionTitle,
                icon: "delete.left.fill",
                style: .destructive,
                isDisabled: !viewModel.hasSelection || state == .cleaning
            ) {
                viewModel.requestClean()
            }
        }
    }

    // MARK: - Cleaning

    private var cleaningView: some View {
        LoadingStateView(
            message: viewModel.cleaningMessage,
            color: Theme.applications
        )
    }

    // MARK: - Completed

    private var completedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Image(systemName: viewModel.cleanErrors.isEmpty ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                .font(.system(size: 48))
                .foregroundStyle(viewModel.cleanErrors.isEmpty ? Theme.success : Theme.warning)
            Text(String(localized: "installers.completed.title"))
                .font(Theme.Font.sectionHeader)
            Text(statusDescription)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
            if let failedCleanupMessage = viewModel.failedCleanupMessage {
                Text(failedCleanupMessage)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.warning)
                    .multilineTextAlignment(.center)
            }
            EmeraldButton(title: String(localized: "installers.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                viewModel.restartFlow()
                Task { await viewModel.startScan() }
            }
        }
    }

    // MARK: - Error

    private var errorView: some View {
        ErrorStateView(
            message: statusDescription,
            retryTitle: String(localized: "installers.tryAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }
}

// MARK: - Previews

#Preview("Installers") {
    InstallersView()
        .frame(width: 800, height: 600)
}
