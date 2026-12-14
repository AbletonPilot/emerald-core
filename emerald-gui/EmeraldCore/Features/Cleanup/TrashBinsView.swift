import SwiftUI
import EmeraldRustFFI

/// Trash Bins cleanup screen — scans all system trash bins and empties them.
///
/// Displays discovered trash bins grouped by volume with file counts and sizes.
/// Uses a custom flow instead of ``ScanCleanFlowView`` because trash bins
/// are emptied as whole units (not per-file selection).
///
/// Flow: Idle → Scan → Review → Empty All → Completed
///
/// Maps to CleanMyMac v5's "Trash Bins" sidebar item.
struct TrashBinsView: View {

    @StateObject private var viewModel: TrashBinsViewModel

    init(viewModel: TrashBinsViewModel = TrashBinsViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var state: TrashBinsViewModel.FlowState { viewModel.state }
    private var trashBins: [FfiTrashBin] { viewModel.trashBins }
    private var cleanResult: CleanSummary? { viewModel.cleanResult }
    private var errorMessage: String? { viewModel.errorMessage }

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
        .navigationTitle(String(localized: "trashbins.title"))
        .confirmationDialog(
            String(localized: "trashbins.confirm.title"),
            isPresented: $viewModel.showEmptyConfirmation,
            titleVisibility: .visible
        ) {
            Button(String(localized: "trashbins.confirm.button"), role: .destructive) {
                Task { await viewModel.performEmpty() }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: {
            let totalFiles = trashBins.reduce(0 as UInt64) { $0 + $1.fileCount }
            let totalSize = trashBins.reduce(0 as UInt64) { $0 + $1.size }
            Text(String(format: String(localized: "trashbins.confirm.message"), Int(totalFiles), totalSize.formattedBytes, trashBins.count))
        }
    }

    // MARK: - Idle State

    private var idleView: some View {
        IdleHero(
            icon: "trash.fill",
            tint: .cyan,
            title: String(localized: "trashbins.title"),
            subtitle: String(localized: "trashbins.status.idle")
        ) {
            CircularScanButton(
                title: String(localized: "common.scan"),
                tint: .cyan
            ) {
                Task { await viewModel.performScan() }
            }
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        VStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "trash.fill")
                .font(.system(size: 48))
                .foregroundStyle(.cyan)

            Text(String(localized: "trashbins.title"))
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
            return String(localized: "trashbins.status.idle")
        case .scanning:
            return String(localized: "trashbins.status.scanning")
        case .reviewing:
            let totalFiles = trashBins.reduce(0 as UInt64) { $0 + $1.fileCount }
            return String(format: String(localized: "trashbins.status.found"), trashBins.count, totalFiles)
        case .emptying:
            return String(localized: "trashbins.status.emptying")
        case .completed:
            if let summary = cleanResult {
                return String(format: String(localized: "trashbins.status.freed"), summary.bytesFreed.formattedBytes, summary.filesDeleted)
            }
            return String(localized: "trashbins.status.emptied")
        case .partial:
            return cleanResult?.completionTitle ?? String(localized: "cleanupResult.title.partial")
        case .error:
            return String(localized: "trashbins.status.error")
        }
    }

    // MARK: - Flow Content

    @ViewBuilder
    private var flowContent: some View {
        switch state {
        case .idle:
            idleView
        case .scanning:
            scanningView
        case .reviewing:
            reviewView
        case .emptying:
            emptyingView
        case .completed, .partial:
            completedView
        case .error:
            errorView
        }
    }

    // MARK: - Scanning State

    private var scanningView: some View {
        LoadingStateView(
            message: String(localized: "trashbins.scanning.message"),
            color: .cyan
        ) {
            viewModel.cancelScan()
        }
    }

    // MARK: - Review State

    private var reviewView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if trashBins.isEmpty {
                emptyTrashView
            } else {
                trashBinsSummaryHeader
                trashBinsList

                HStack(spacing: Theme.Spacing.md) {
                    EmeraldButton(title: String(localized: "common.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                        Task { await viewModel.performScan() }
                    }
                    EmeraldButton(title: String(localized: "trashbins.emptyAll"), icon: "trash.fill", style: .destructive) {
                        viewModel.requestEmpty()
                    }
                }
            }
        }
    }

    /// Displayed when scan finds no trash bins with content.
    private var emptyTrashView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 48))
                .foregroundStyle(Theme.success)

            Text(String(localized: "trashbins.empty.title"))
                .font(Theme.Font.sectionHeader)

            Text(String(localized: "trashbins.empty.message"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)

            EmeraldButton(title: String(localized: "common.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                Task { await viewModel.performScan() }
            }
        }
    }

    // MARK: - Summary Header

    private var trashBinsSummaryHeader: some View {
        let totalFiles = trashBins.reduce(0 as UInt64) { $0 + $1.fileCount }
        let totalSize = trashBins.reduce(0 as UInt64) { $0 + $1.size }

        return HStack(spacing: Theme.Spacing.lg) {
            // Total trash found
            VStack(alignment: .leading, spacing: 2) {
                Text(totalSize.formattedBytes)
                    .font(Theme.Font.metricMedium)
                    .foregroundStyle(.cyan)
                    .monospacedDigit()
                Text(String(format: String(localized: "trashbins.summary"), Int(totalFiles), trashBins.count))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            // All bins will be emptied indicator
            HStack(spacing: Theme.Spacing.xs) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.system(size: 12))
                    .foregroundStyle(Theme.warning)
                Text(String(localized: "trashbins.allEmptied"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: .cyan)
        .accessibilityElement(children: .combine)
    }

    // MARK: - Trash Bins List

    private var trashBinsList: some View {
        LazyVStack(spacing: 0) {
            ForEach(sortedBins, id: \.path) { bin in
                trashBinRow(bin)
                if bin.path != sortedBins.last?.path {
                    Divider()
                        .padding(.leading, 52)
                }
            }
        }
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .fill(.ultraThinMaterial)
        )
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
    }

    /// Bins sorted by size descending
    private var sortedBins: [FfiTrashBin] {
        trashBins.sorted { $0.size > $1.size }
    }

    // MARK: - Trash Bin Row

    private func trashBinRow(_ bin: FfiTrashBin) -> some View {
        HStack(spacing: Theme.Spacing.md) {
            // Volume icon
            volumeIcon(for: bin)
                .frame(width: 28, height: 28)

            // Bin info
            VStack(alignment: .leading, spacing: 2) {
                Text(volumeName(for: bin))
                    .font(Theme.Font.cardTitle)
                    .lineLimit(1)

                Text(bin.path)
                    .font(Theme.Font.caption)
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.head)
            }

            Spacer()

            // File count
            Text(String(format: String(localized: String.LocalizationValue(bin.fileCount == 1 ? "common.filesCount.singular" : "common.filesCount")), Int(bin.fileCount)))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)

            // Category badge
            CategoryBadge(label: String(localized: "trashbins.badge"), category: .cleanup, size: .compact)

            // Bin size
            SizeLabel(bytes: bin.size, style: .compact)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityLabel(String(format: String(localized: "trashbins.row.a11y"), volumeName(for: bin), Int(bin.fileCount), bin.size.formattedBytes))
    }

    // MARK: - Emptying State

    private var emptyingView: some View {
        LoadingStateView(
            message: String(localized: "trashbins.emptying.message"),
            color: .cyan
        )
    }

    // MARK: - Completed State

    private var completedView: some View {
        VStack(spacing: 0) {
            ScrollView {
                CleanupResultView(
                    summary: cleanResult ?? CleanSummary(filesDeleted: 0, bytesFreed: 0, durationSecs: 0, errors: []),
                    title: String(localized: "trashbins.completed.title"),
                    icon: "trash.circle.fill",
                    accentColor: Theme.cleanup
                )
            }
            ResultBar(tool: "trashBins", status: String(localized: "trashbins.completed.title"),
                      sameSettings: {
                          viewModel.restartFlow()
                          Task { await viewModel.performScan() }
                      },
                      changeSettings: viewModel.restartFlow)
        }
    }

    // MARK: - Error State

    private var errorView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 36))
                .foregroundStyle(Theme.danger)

            Text(errorMessage ?? String(localized: "common.unexpectedError"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)

            EmeraldButton(title: String(localized: "common.tryAgain"), icon: "arrow.clockwise", style: .secondary) {
                viewModel.dismissError()
                Task { await viewModel.performScan() }
            }
        }
    }

    // MARK: - Volume Helpers

    /// Instance method wrapping the VM's static for view usage.
    private func volumeName(for bin: FfiTrashBin) -> String {
        TrashBinsViewModel.volumeName(for: bin)
    }

    /// SF Symbol icon for a trash bin's volume type.
    static func volumeIconName(for bin: FfiTrashBin) -> String {
        let path = bin.path

        // User trash
        if path.hasSuffix("/.Trash") || path.hasSuffix("/.Trash/") {
            return "house.fill"
        }

        // External volume
        if path.contains("/Volumes/") {
            return "externaldrive.fill"
        }

        return "trash.fill"
    }

    /// Instance view method for volume icon.
    private func volumeIcon(for bin: FfiTrashBin) -> some View {
        let iconName = Self.volumeIconName(for: bin)
        return Image(systemName: iconName)
            .font(.system(size: 16))
            .foregroundStyle(.cyan)
            .frame(width: 28, height: 28)
            .background(
                RoundedRectangle(cornerRadius: Theme.Radius.sm)
                    .fill(Color.cyan.opacity(0.1))
            )
    }
}

// MARK: - Previews

#Preview("Trash Bins") {
    TrashBinsView()
        .frame(width: 800, height: 600)
}
