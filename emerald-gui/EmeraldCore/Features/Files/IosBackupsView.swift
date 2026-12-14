import SwiftUI
import EmeraldRustFFI

/// iOS Backups screen — finds local iPhone/iPad backups under MobileSync and
/// reclaims the space they occupy. Backups routinely reach tens of GB and are
/// never pruned automatically, making them one of the largest overlooked
/// reclaimable categories on a Mac that has ever synced a device.
///
/// Because a backup is *irreplaceable*, the flow is deliberately cautious:
/// nothing is pre-selected, backups are grouped by stable device identity, and
/// each device's newest backup is flagged as a protected restore point that the
/// bulk action never touches. Removal uses the selected core-owned reviewed
/// mode behind a truthful confirmation dialog.
///
/// Flow: Idle → Scan → Review (per-device select) → Remove → Completed.
struct IosBackupsView: View {

    @StateObject private var viewModel: IosBackupsViewModel

    init(viewModel: IosBackupsViewModel = IosBackupsViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var state: IosBackupsViewModel.FlowState { viewModel.flowState }
    private var items: [FfiIosBackup] { viewModel.items }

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
        .navigationTitle(String(localized: "iosbackups.title"))
        .confirmationDialog(
            String(localized: "iosbackups.confirm.title"),
            isPresented: $viewModel.showConfirmation,
            titleVisibility: .visible
        ) {
            Button(viewModel.deletionModeTitle, role: .destructive) {
                Task { await viewModel.executeCleanup() }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: {
            Text(confirmationMessage)
        }
    }

    private var confirmationMessage: String {
        let base = String(
            format: String(localized: "iosbackups.confirm.message"),
            viewModel.selectedPaths.count,
            viewModel.selectedBytesTotal.formattedBytes
        )
        // Escalate when the user opted to remove a device's newest backup.
        var message = base + "\n\n" + viewModel.deletionModeWarning
        if viewModel.selectionIncludesProtected {
            message += "\n\n" + String(localized: "iosbackups.confirm.latestWarning")
        }
        return message
    }

    // MARK: - Idle State

    private var idleView: some View {
        IdleHero(
            icon: "iphone",
            tint: Theme.files,
            title: String(localized: "iosbackups.title"),
            subtitle: String(localized: "iosbackups.status.idle")
        ) {
            CircularScanButton(
                title: String(localized: "common.scan"),
                tint: Theme.files
            ) {
                Task { await viewModel.startScan() }
            }
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        VStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "iphone")
                .font(.system(size: 48))
                .foregroundStyle(Theme.files)

            Text(String(localized: "iosbackups.title"))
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
            return String(localized: "iosbackups.status.idle")
        case .scanning:
            return String(localized: "iosbackups.status.scanning")
        case .loaded:
            let total = viewModel.scanResult?.totalSize ?? 0
            return String(
                format: String(localized: "iosbackups.status.found"),
                items.count, total.formattedBytes
            )
        case .cleaning:
            return String(localized: "iosbackups.status.cleaning")
        case .completed:
            return String(localized: "iosbackups.completed.title")
        case let .error(message):
            return message
        }
    }

    // MARK: - Flow content

    @ViewBuilder
    private var flowContent: some View {
        switch state {
        case .idle:
            EmptyView()
        case .scanning:
            progressView(String(localized: "iosbackups.status.scanning"))
        case .loaded:
            loadedView
        case .cleaning:
            progressView(String(localized: "iosbackups.status.cleaning"))
        case .completed:
            completedView
        case .error:
            errorView
        }
    }

    private func progressView(_ label: String) -> some View {
        LoadingStateView(
            message: label,
            color: Theme.files
        )
    }

    // MARK: - Loaded / review

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if items.isEmpty {
                emptyView
            } else {
                summaryHeader
                protectionNote
                ForEach(viewModel.deviceGroups) { group in
                    deviceSection(group)
                }
                actionButtons
            }
        }
    }

    private var emptyView: some View {
        EmptyStateView(
            icon: "checkmark.circle.fill",
            title: String(localized: "iosbackups.empty.title"),
            message: String(localized: "iosbackups.empty.message"),
            actionTitle: String(localized: "iosbackups.scanAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }

    private var summaryHeader: some View {
        HStack(spacing: Theme.Spacing.lg) {
            VStack(alignment: .leading, spacing: 2) {
                Text(viewModel.selectedBytesTotal.formattedBytes)
                    .font(Theme.Font.metricMedium)
                    .foregroundStyle(Theme.files)
                    .monospacedDigit()
                Text(String(
                    format: String(localized: "iosbackups.selected"),
                    "\(viewModel.selectedPaths.count)/\(items.count)"
                ))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            Button(action: toggleSelectAllStale) {
                Text(String(localized: viewModel.allStaleSelected
                    ? "iosbackups.deselectAll" : "iosbackups.selectStale"))
                    .font(Theme.Font.caption)
            }
            .buttonStyle(.plain)
            .foregroundStyle(Theme.files)
            .disabled(viewModel.stalePaths.isEmpty)
        }
        .padding(Theme.Spacing.lg)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .accessibilityElement(children: .combine)
    }

    /// Standing reminder that the newest backup of each device is a restore
    /// point and is excluded from the bulk action.
    private var protectionNote: some View {
        HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "shield.lefthalf.filled")
                .foregroundStyle(Theme.info)
            Text(String(localized: "iosbackups.protectionNote"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            Spacer(minLength: 0)
        }
        .padding(Theme.Spacing.md)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(Theme.info.opacity(0.08)))
    }

    private func toggleSelectAllStale() {
        if viewModel.allStaleSelected {
            viewModel.clearSelection()
        } else {
            viewModel.selectAllStale()
        }
    }

    // MARK: - Device section

    private func deviceSection(_ group: IosBackupsViewModel.DeviceGroup) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Theme.Spacing.sm) {
                Text(group.name)
                    .font(Theme.Font.sectionHeader)
                Spacer()
                Text(group.totalSize.formattedBytes)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .monospacedDigit()
            }
            .padding(.horizontal, Theme.Spacing.md)
            .padding(.vertical, Theme.Spacing.sm)

            LazyVStack(spacing: 0) {
                ForEach(group.backups, id: \.path) { backup in
                    backupRow(backup)
                    if backup.path != group.backups.last?.path {
                        Divider().padding(.leading, 52)
                    }
                }
            }
            .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
            .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
        }
    }

    private func backupRow(_ backup: FfiIosBackup) -> some View {
        let isSelected = viewModel.selectedPaths.contains(backup.path)
        let isProtected = viewModel.isProtected(backup.path)
        return HStack(spacing: Theme.Spacing.md) {
            Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                .font(.system(size: 18))
                .foregroundStyle(isSelected ? Theme.files : Color.secondary)

            Image(systemName: backup.isEncrypted ? "lock.iphone" : "iphone")
                .font(.system(size: 16))
                .foregroundStyle(Theme.files)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(Theme.files.opacity(0.1)))

            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: Theme.Spacing.sm) {
                    Text(backupDateText(backup))
                        .font(Theme.Font.cardTitle)
                        .lineLimit(1)
                    if isProtected {
                        latestBadge
                    }
                    if backup.isEncrypted {
                        encryptedBadge
                    }
                }
                Text(backupSubtitle(backup))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
            }

            Spacer()

            SizeLabel(bytes: backup.size, style: .compact)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
        .hoverHighlight()
        .contentShape(Rectangle())
        .onTapGesture { viewModel.toggleSelection(path: backup.path) }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(backupDateText(backup)), \(backup.size.formattedBytes)\(isProtected ? ", " + String(localized: "iosbackups.badge.latest") : "")")
        .accessibilityAddTraits(isSelected ? [.isSelected, .isButton] : .isButton)
    }

    private var latestBadge: some View {
        Text(String(localized: "iosbackups.badge.latest"))
            .font(Theme.Font.caption)
            .foregroundStyle(Theme.info)
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .background(Capsule().fill(Theme.info.opacity(0.12)))
    }

    private var encryptedBadge: some View {
        Image(systemName: "lock.fill")
            .font(.system(size: 10))
            .foregroundStyle(Theme.textSecondary)
    }

    /// Primary row label: the backup date ("Jan 15, 2024"), or a fallback when
    /// no date could be read.
    private func backupDateText(_ backup: FfiIosBackup) -> String {
        guard let unix = backup.lastBackupUnix else {
            return String(localized: "iosbackups.date.unknown")
        }
        let date = Date(timeIntervalSince1970: TimeInterval(unix))
        return Self.dateFormatter.string(from: date)
    }

    /// Secondary row label: model + iOS version + relative age, omitting any
    /// piece that is missing.
    private func backupSubtitle(_ backup: FfiIosBackup) -> String {
        var parts: [String] = []
        if let model = backup.productType { parts.append(model) }
        if let version = backup.iosVersion {
            parts.append(String(format: String(localized: "iosbackups.iosVersion"), version))
        }
        if let unix = backup.lastBackupUnix {
            let date = Date(timeIntervalSince1970: TimeInterval(unix))
            parts.append(Self.relativeFormatter.localizedString(for: date, relativeTo: Date()))
        }
        return parts.joined(separator: " · ")
    }

    private static let dateFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.dateStyle = .medium
        formatter.timeStyle = .none
        return formatter
    }()

    private static let relativeFormatter: RelativeDateTimeFormatter = {
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .full
        return formatter
    }()

    // MARK: - Action buttons

    private var actionButtons: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: String(localized: "iosbackups.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                Task { await viewModel.startScan() }
            }
            if viewModel.showsDeletionModeSelector {
                DeletionModeSelector(modes: viewModel.availableDeletionModes, selection: $viewModel.deletionMode)
            }
            EmeraldButton(
                title: viewModel.deletionModeTitle,
                icon: viewModel.deletionModeIcon,
                style: .destructive,
                isDisabled: !viewModel.hasSelection
            ) {
                viewModel.requestClean()
            }
        }
    }

    // MARK: - Completed

    private var completedView: some View {
        VStack(spacing: 0) {
            ScrollView {
                if let result = viewModel.cleanupResult {
                    CleanupResultView(
                        summary: CleanSummary(result),
                        title: String(localized: "iosbackups.completed.title"),
                        accentColor: Theme.files
                    )
                }
            }
            ResultBar(tool: "iosBackups", status: String(localized: "iosbackups.completed.title"),
                      sameSettings: {
                          viewModel.restartFlow()
                          Task { await viewModel.startScan() }
                      },
                      changeSettings: viewModel.restartFlow)
        }
    }

    // MARK: - Error

    private var errorView: some View {
        ErrorStateView(
            message: statusDescription,
            retryTitle: String(localized: "iosbackups.tryAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }
}

// MARK: - Previews

#Preview("iOS Backups") {
    IosBackupsView()
        .frame(width: 800, height: 600)
}
