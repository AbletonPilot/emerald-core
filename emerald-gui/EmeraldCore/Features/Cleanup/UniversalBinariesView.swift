import SwiftUI
import EmeraldRustFFI

/// Universal Binaries screen — finds installed apps whose main executable is a
/// universal (fat) Mach-O still carrying a foreign-architecture slice, and thins
/// the selected ones down to the architecture this Mac runs.
///
/// Flow: Idle → Scan → Review (select) → Thin → Completed.
///
/// Maps to CleanMyMac v5's "universal binaries" reclaim. Thinning is an
/// irreversible, verified transform; originals are never moved to Trash.
/// Hardened-runtime apps are skipped server-side and reported
/// on the completion screen.
struct UniversalBinariesView: View {

    @StateObject private var viewModel: UniversalBinariesViewModel

    init(viewModel: UniversalBinariesViewModel = UniversalBinariesViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var state: UniversalBinariesViewModel.FlowState { viewModel.flowState }
    private var binaries: [FfiUniversalBinary] { viewModel.binaries }
    private var confirmationPresented: Binding<Bool> {
        Binding(
            get: { viewModel.showConfirmation },
            set: { viewModel.confirmationPresentationChanged($0) }
        )
    }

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
        .navigationTitle(String(localized: "universalBinaries.title"))
        .confirmationDialog(
            String(localized: "universalBinaries.confirm.title"),
            isPresented: confirmationPresented,
            titleVisibility: .visible
        ) {
            Button(String(localized: "universalBinaries.confirm.thin"), role: .destructive) {
                viewModel.confirmationWillExecute()
                Task { await viewModel.executeThin() }
            }
            Button(String(localized: "Cancel"), role: .cancel) {
                viewModel.cancelConfirmation()
            }
        } message: {
            Text(confirmationMessage)
        }
    }

    private var confirmationMessage: String {
        String(
            format: String(localized: "universalBinaries.confirm.message"),
            viewModel.confirmationCount,
            viewModel.confirmationReclaimableTotal.formattedBytes
        )
    }

    // MARK: - Idle State

    private var idleView: some View {
        IdleHero(
            icon: "memorychip",
            tint: Theme.applications,
            title: String(localized: "universalBinaries.title"),
            subtitle: String(localized: "universalBinaries.status.idle")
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
            Image(systemName: "memorychip")
                .font(.system(size: 48))
                .foregroundStyle(Theme.applications)

            Text(String(localized: "universalBinaries.title"))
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
            return String(localized: "universalBinaries.status.idle")
        case .scanning:
            return String(localized: "universalBinaries.status.scanning")
        case .loaded:
            return String(
                format: String(localized: "universalBinaries.status.found"),
                binaries.count, viewModel.totalReclaimable.formattedBytes
            )
        case .thinning:
            return String(localized: "universalBinaries.status.thinning")
        case let .completed(bytesReclaimed, thinned):
            return String(
                format: String(localized: "universalBinaries.status.completed"),
                Int(thinned), bytesReclaimed.formattedBytes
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
            // Idle renders as the full-height hero outside this flow.
            EmptyView()
        case .scanning:
            scanningView
        case .loaded:
            loadedView
        case .thinning:
            thinningView
        case .completed:
            completedView
        case .error:
            errorView
        }
    }

    private var scanningView: some View {
        LoadingStateView(
            message: String(localized: "universalBinaries.status.scanning"),
            color: Theme.applications
        )
    }

    // MARK: - Loaded / review

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if viewModel.thinnableBinaries.isEmpty {
                emptyView
            } else {
                summaryHeader
                binaryList
                skippedFootnote
                actionButtons
            }
        }
    }

    /// Shown when there is nothing to act on. The message adapts when the reason
    /// is "everything found is hardened-runtime" rather than "nothing found".
    private var emptyView: some View {
        EmptyStateView(
            icon: "checkmark.circle.fill",
            title: String(localized: "universalBinaries.empty.title"),
            message: viewModel.skippedCount > 0
                ? String(format: String(localized: "universalBinaries.empty.allHardened"), viewModel.skippedCount)
                : String(localized: "universalBinaries.empty.message"),
            actionTitle: String(localized: "universalBinaries.scanAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }

    /// A quiet note when some universal apps were listed but can't be thinned.
    @ViewBuilder
    private var skippedFootnote: some View {
        if viewModel.skippedCount > 0 {
            HStack(spacing: Theme.Spacing.xs) {
                Image(systemName: "lock.shield")
                    .font(.system(size: 11))
                Text(String(format: String(localized: "universalBinaries.skipped"), viewModel.skippedCount))
                    .font(Theme.Font.caption)
            }
            .foregroundStyle(Theme.textSecondary)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var summaryHeader: some View {
        HStack(spacing: Theme.Spacing.lg) {
            VStack(alignment: .leading, spacing: 2) {
                Text(viewModel.selectedReclaimableTotal.formattedBytes)
                    .font(Theme.Font.metricMedium)
                    .foregroundStyle(Theme.applications)
                    .monospacedDigit()
                Text(String(
                    format: String(localized: "universalBinaries.selected"),
                    "\(viewModel.selectedCount)/\(viewModel.thinnableBinaries.count)"
                ))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            Button(action: toggleSelectAll) {
                Text(String(localized: viewModel.allSelected
                    ? "universalBinaries.deselectAll" : "universalBinaries.selectAll"))
                    .font(Theme.Font.caption)
            }
            .buttonStyle(.plain)
            .foregroundStyle(Theme.applications)
            .disabled(viewModel.thinnableBinaries.isEmpty)
        }
        .padding(Theme.Spacing.lg)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .accessibilityElement(children: .combine)
    }

    private func toggleSelectAll() {
        if viewModel.allSelected {
            viewModel.clearSelection()
        } else {
            viewModel.selectAll()
        }
    }

    private var binaryList: some View {
        let rows = viewModel.thinnableBinaries
        return LazyVStack(spacing: 0) {
            ForEach(rows, id: \.path) { binary in
                binaryRow(binary)
                if binary.path != rows.last?.path {
                    Divider().padding(.leading, 52)
                }
            }
        }
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
    }

    private func binaryRow(_ binary: FfiUniversalBinary) -> some View {
        let isSelected = viewModel.isSelected(binary.path)
        return HStack(spacing: Theme.Spacing.md) {
            Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                .font(.system(size: 18))
                .foregroundStyle(isSelected ? Theme.applications : Color.secondary)

            Image(systemName: "cpu")
                .font(.system(size: 16))
                .foregroundStyle(Theme.applications)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(Theme.applications.opacity(0.1)))

            VStack(alignment: .leading, spacing: 2) {
                Text(binary.appName)
                    .font(Theme.Font.cardTitle)
                    .lineLimit(1)
                    .truncationMode(.middle)
                archBadge(binary)
            }

            Spacer()

            SizeLabel(bytes: binary.reclaimable, style: .compact)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
        .hoverHighlight()
        .contentShape(Rectangle())
        .onTapGesture { viewModel.toggleSelection(path: binary.path) }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(binary.appName), \(binary.reclaimable.formattedBytes)")
        .accessibilityAddTraits(isSelected ? [.isSelected, .isButton] : .isButton)
    }

    /// Shows the removable slice(s) that thinning would strip, e.g. "Removes
    /// x86_64". `removableArchs` is guaranteed non-empty by the scanner.
    private func archBadge(_ binary: FfiUniversalBinary) -> some View {
        HStack(spacing: 3) {
            Image(systemName: "scissors")
                .font(.system(size: 9))
            Text(String(
                format: String(localized: "universalBinaries.badge.removes"),
                binary.removableArchs.joined(separator: ", ")
            ))
            .font(.system(size: 10, weight: .medium))
        }
        .foregroundStyle(Theme.textSecondary)
    }

    private var actionButtons: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: String(localized: "universalBinaries.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                Task { await viewModel.startScan() }
            }
            EmeraldButton(
                title: String(localized: "universalBinaries.thin"),
                icon: "scissors",
                style: .destructive,
                isDisabled: !viewModel.hasSelection || state == .thinning
            ) {
                viewModel.requestThin()
            }
        }
    }

    // MARK: - Thinning

    private var thinningView: some View {
        LoadingStateView(
            message: String(localized: "universalBinaries.status.thinning"),
            color: Theme.applications
        )
    }

    // MARK: - Completed

    private var completedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Image(systemName: viewModel.thinErrors.isEmpty ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                .font(.system(size: 48))
                .foregroundStyle(viewModel.thinErrors.isEmpty ? Theme.success : Theme.warning)
            Text(String(localized: "universalBinaries.completed.title"))
                .font(Theme.Font.sectionHeader)
            Text(statusDescription)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
            if !viewModel.thinErrors.isEmpty {
                Text(String(format: String(localized: "universalBinaries.completed.skipped"), viewModel.thinErrors.count))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.warning)
                    .multilineTextAlignment(.center)
            }
            EmeraldButton(title: String(localized: "universalBinaries.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                viewModel.restartFlow()
                Task { await viewModel.startScan() }
            }
        }
    }

    // MARK: - Error

    private var errorView: some View {
        ErrorStateView(
            message: statusDescription,
            retryTitle: String(localized: "universalBinaries.tryAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }
}

// MARK: - Previews

#Preview("Universal Binaries") {
    UniversalBinariesView()
        .frame(width: 800, height: 600)
}
