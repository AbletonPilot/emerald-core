import SwiftUI
import EmeraldRustFFI

// MARK: - CloudCleanupView

/// Cloud storage cleanup with per-provider scanning and iCloud eviction.
///
/// Detects installed cloud providers (iCloud, Google Drive, OneDrive, Dropbox),
/// scans for large/old files, and supports evicting iCloud files to free local
/// disk space. Files remain in the cloud — only the local cached copy is removed.
///
/// - Note: Only iCloud Drive files can be evicted via `brctl evict`.
///   Other providers are scan-only; users manage them through their native apps.
struct CloudCleanupView: View {

    // MARK: - Types

    /// Visual metadata for each cloud provider. Lives on the View
    /// because `Color` is a SwiftUI type and the VM stays
    /// SwiftUI-free.
    struct ProviderMeta {
        let icon: String
        let color: Color

        static func meta(for name: String) -> ProviderMeta {
            switch name {
            case "iCloud Drive":
                return ProviderMeta(icon: "icloud.fill", color: .blue)
            case "Google Drive":
                return ProviderMeta(icon: "externaldrive.fill.badge.checkmark", color: .green)
            case "OneDrive":
                return ProviderMeta(icon: "person.crop.square.fill", color: .cyan)
            case "Dropbox":
                return ProviderMeta(icon: "shippingbox.fill", color: .blue)
            default:
                return ProviderMeta(icon: "cloud.fill", color: .gray)
            }
        }
    }

    // MARK: - State

    @StateObject private var viewModel: CloudCleanupViewModel
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    init(viewModel: CloudCleanupViewModel = CloudCleanupViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    // Read-only projections so the body code reads as if these were
    // still local @State.
    private var flowState: CloudCleanupViewModel.FlowState { viewModel.flowState }
    private var scanResult: FfiCloudScanResult? { viewModel.scanResult }
    private var selectedFiles: Set<String> { viewModel.selectedFiles }
    private var activeTab: CloudCleanupViewModel.FileTab { viewModel.activeTab }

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
        .navigationTitle(String(localized: "cloud.title"))
        .confirmationDialog(
            String(format: String(localized: viewModel.selectedEvictableCount == 1 ? "cloud.confirm.title.singular" : "cloud.confirm.title"), viewModel.selectedEvictableCount),
            isPresented: $viewModel.showEvictConfirmation,
            titleVisibility: .visible
        ) {
            Button(String(localized: "cloud.freeUpSpace"), role: .destructive) {
                Task { await viewModel.executeEviction() }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: {
            Text(
                String(format: String(localized: viewModel.selectedEvictableCount == 1 ? "cloud.confirm.message.singular" : "cloud.confirm.message"), viewModel.selectedEvictableCount)
                + " (\(viewModel.selectedEvictableSize.formattedBytes))\n\n"
                + "☁️ " + String(localized: viewModel.selectedEvictableCount == 1
                    ? "The file will remain safely in iCloud and can be re-downloaded anytime."
                    : "Files will remain safely in iCloud and can be re-downloaded anytime.")
            )
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        VStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "cloud.fill")
                .font(.system(size: 48))
                .foregroundStyle(.cyan)

            Text(String(localized: "cloud.title"))
                .font(Theme.Font.screenTitle)

            Text(String(localized: "cloud.subtitle"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .padding(.top, Theme.Spacing.lg)
    }

    @ViewBuilder
    private var flowContent: some View {
        switch flowState {
        case .idle:
            EmptyView()
        case .scanning:
            scanningView
        case .loaded:
            loadedView
        case .evicting:
            evictingView
        case .completed(let filesEvicted, let bytesFreed, let errors):
            completedView(filesEvicted: filesEvicted, bytesFreed: bytesFreed, errors: errors)
        case .error(let message):
            errorView(message)
        }
    }

    // MARK: - Idle View

    private var idleView: some View {
        IdleHero(
            icon: "cloud.fill",
            tint: .cyan,
            title: String(localized: "cloud.title"),
            subtitle: String(localized: "cloud.subtitle")
        ) {
            CircularScanButton(
                title: String(localized: "common.scan"),
                tint: .cyan
            ) {
                Task { await viewModel.startScan() }
            }
        } extra: {
            VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                // Provider info grid
                LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 12) {
                    providerInfoCard(name: "iCloud Drive", icon: "icloud.fill", color: .blue, canEvict: true)
                    providerInfoCard(name: "Google Drive", icon: "externaldrive.fill.badge.checkmark", color: .green, canEvict: false)
                    providerInfoCard(name: "OneDrive", icon: "person.crop.square.fill", color: .cyan, canEvict: false)
                    providerInfoCard(name: "Dropbox", icon: "shippingbox.fill", color: .blue, canEvict: false)
                }

                // Info rows
                VStack(alignment: .leading, spacing: 12) {
                    infoRow(
                        icon: "cloud.fill",
                        color: .blue,
                        title: "Multi-Provider Scan",
                        description: "Detects iCloud, Google Drive, OneDrive, and Dropbox"
                    )
                    infoRow(
                        icon: "arrow.uturn.down.circle.fill",
                        color: .green,
                        title: "iCloud Eviction",
                        description: "Free local space — files stay safely in the cloud"
                    )
                    infoRow(
                        icon: "exclamationmark.triangle.fill",
                        color: .orange,
                        title: "Non-iCloud Providers",
                        description: "Scan results only — manage via their native apps"
                    )
                }
                .padding(Theme.Spacing.lg)
                .glassCard(glow: .cyan)
            }
            .frame(maxWidth: 500, alignment: .leading)
        }
    }

    private func providerInfoCard(name: String, icon: String, color: Color, canEvict: Bool) -> some View {
        HStack(spacing: 10) {
            Image(systemName: icon)
                .font(.title2)
                .foregroundStyle(color)
                .frame(width: 32)

            VStack(alignment: .leading, spacing: 2) {
                Text(name)
                    .font(.subheadline.bold())
                if canEvict {
                    Text(String(localized: "cloud.evictionSupported"))
                        .font(.caption2)
                        .foregroundStyle(.green)
                } else {
                    Text(String(localized: "cloud.scanOnly"))
                        .font(.caption2)
                        .foregroundStyle(Theme.textSecondary)
                }
            }

            Spacer()
        }
        .padding(10)
        .background(Theme.surfaceSecondary.opacity(0.5))
        .clipShape(RoundedRectangle(cornerRadius: 8))
    }

    // MARK: - Scanning View

    private var scanningView: some View {
        VStack(spacing: 24) {
            Spacer()

            ZStack {
                Circle()
                    .fill(Theme.files.opacity(0.1))
                    .frame(width: 120, height: 120)

                Image(systemName: "cloud.fill")
                    .font(.system(size: 48))
                    .foregroundStyle(Theme.files)
                    .symbolEffect(.pulse, isActive: true)
            }

            Text(String(localized: "cloud.scanning.title"))
                .font(.title2.bold())

            Text(String(localized: "cloud.scanning.detail"))
                .font(.subheadline)
                .foregroundStyle(Theme.textSecondary)

            ProgressView()
                .scaleEffect(1.3)

            Text(String(localized: "cloud.scanning.hint"))
                .font(.caption)
                .foregroundStyle(.tertiary)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 60)

            Spacer()
        }
    }

    // MARK: - Loaded View

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            // iCloud Warning Banner
            if viewModel.showICloudWarning, viewModel.iCloudProvider != nil {
                iCloudWarningBanner
            }

            // Summary bar
            if let result = scanResult {
                summaryBar(result)
            }

            // Provider cards + file lists
            VStack(spacing: Theme.Spacing.sm) {
                if let result = scanResult {
                    ForEach(result.providers, id: \.provider) { provider in
                        providerCard(provider)
                    }
                }

                if let result = scanResult, result.providers.isEmpty {
                    emptyProvidersView
                }
            }

            // Action bar
            actionBar
        }
    }

    // MARK: - iCloud Warning Banner

    private var iCloudWarningBanner: some View {
        HStack(spacing: 10) {
            Image(systemName: "info.circle.fill")
                .foregroundStyle(.blue)

            VStack(alignment: .leading, spacing: 2) {
                Text(String(localized: "cloud.evictionInfo.title"))
                    .font(.caption.bold())
                Text(String(localized: "cloud.evictionInfo.desc"))
                    .font(.caption2)
                    .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            Button {
                withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.dismissICloudWarning() }
            } label: {
                Image(systemName: "xmark")
                    .font(.caption2)
                    .foregroundStyle(Theme.textSecondary)
            }
            .buttonStyle(.plain)
        }
        .padding(10)
        .background(Color.blue.opacity(0.1))
        .clipShape(RoundedRectangle(cornerRadius: 8))
    }

    // MARK: - Summary Bar

    private func summaryBar(_ result: FfiCloudScanResult) -> some View {
        HStack(spacing: 16) {
            summaryPill(label: "Providers", value: "\(result.providers.count)", icon: "cloud.fill")
            summaryPill(label: "Cloud Size", value: result.totalCloudSize.formattedBytes, icon: "internaldrive.fill")
            summaryPill(label: "Evictable", value: result.totalEvictableSize.formattedBytes, icon: "arrow.uturn.down.circle.fill")
            summaryPill(label: "Large Files", value: "\(result.totalLargeFiles)", icon: "arrow.up.square.fill")
            summaryPill(label: "Scan Time", value: "\(result.scanDurationMs)ms", icon: "clock.fill")

            Spacer()
        }
    }

    private func summaryPill(label: String, value: String, icon: String) -> some View {
        SummaryPill(label: label, value: value, icon: icon)
    }

    // MARK: - Provider Card

    private func providerCard(_ provider: FfiCloudProviderSummary) -> some View {
        let meta = ProviderMeta.meta(for: provider.provider)
        let isExpanded = viewModel.expandedProvider == provider.provider
        let isICloud = provider.provider == CloudCleanupViewModel.iCloudProviderName
        let hasFiles = !provider.largeFiles.isEmpty || !provider.oldFiles.isEmpty

        return VStack(alignment: .leading, spacing: 0) {
            // Card header — tap to expand
            Button {
                withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                    viewModel.toggleProviderExpansion(provider.provider)
                }
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: meta.icon)
                        .font(.title2)
                        .foregroundStyle(meta.color)
                        .frame(width: 36)

                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 8) {
                            Text(provider.provider)
                                .font(.headline)

                            if isICloud {
                                Text(String(localized: "cloud.badge.eviction"))
                                    .font(.system(size: 9, weight: .bold))
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(.blue.opacity(0.15))
                                    .foregroundStyle(.blue)
                                    .clipShape(Capsule())
                            } else {
                                Text(String(localized: "cloud.badge.scanOnly"))
                                    .font(.system(size: 9, weight: .bold))
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(.secondary.opacity(0.15))
                                    .foregroundStyle(Theme.textSecondary)
                                    .clipShape(Capsule())
                            }
                        }
                        Text(provider.rootPath)
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                            .lineLimit(1)
                    }

                    Spacer()

                    // Stats
                    VStack(alignment: .trailing, spacing: 3) {
                        Text(provider.totalSize.formattedBytes)
                            .font(.subheadline.bold())
                        Text("\(provider.totalFiles) files")
                            .font(.caption2)
                            .foregroundStyle(Theme.textSecondary)
                    }

                    if isICloud {
                        VStack(alignment: .trailing, spacing: 3) {
                            Text(provider.evictableSize.formattedBytes)
                                .font(.subheadline.bold())
                                .foregroundStyle(.blue)
                            Text("\(provider.evictableFiles) evictable")
                                .font(.caption2)
                                .foregroundStyle(.blue.opacity(0.8))
                        }
                    }

                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)
                }
                .padding(12)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(
                "\(provider.provider), \(provider.totalSize.formattedBytes), "
                + "\(provider.totalFiles) files"
                + (isICloud ? ", \(provider.evictableSize.formattedBytes) evictable" : "")
            )
            .accessibilityHint(isExpanded ? "Collapse" : "Expand to see files")

            // Expanded file lists
            if isExpanded && hasFiles {
                Divider().padding(.leading, 12)

                // Tab picker for large vs old files
                fileTabPicker(provider: provider)

                // File list
                fileListForProvider(provider, isICloud: isICloud)
            }

            if isExpanded && !hasFiles {
                Divider().padding(.leading, 12)
                HStack {
                    Image(systemName: "checkmark.circle")
                        .foregroundStyle(.green)
                    Text(String(localized: "cloud.provider.empty"))
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)
                }
                .padding(12)
            }
        }
        .background(Theme.surfaceSecondary.opacity(0.3))
        .clipShape(RoundedRectangle(cornerRadius: 12))
        .overlay(
            RoundedRectangle(cornerRadius: 12)
                .stroke(
                    isExpanded ? meta.color.opacity(0.3) : Color.clear,
                    lineWidth: 1
                )
        )
    }

    private func fileTabPicker(provider: FfiCloudProviderSummary) -> some View {
        HStack(spacing: 8) {
            ForEach(CloudCleanupViewModel.FileTab.allCases) { tab in
                let count = tab == .large ? provider.largeFiles.count : provider.oldFiles.count
                Button {
                    withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.setActiveTab(tab) }
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: tab.icon)
                            .font(.caption2)
                        Text(String(format: String(localized: "cloud.tab"), tab.displayName, count))
                            .font(.caption.bold())
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .background(
                        activeTab == tab
                        ? Theme.files.opacity(0.15)
                        : Theme.surfaceSecondary.opacity(0.5)
                    )
                    .clipShape(RoundedRectangle(cornerRadius: 6))
                    .overlay(
                        RoundedRectangle(cornerRadius: 6)
                            .stroke(activeTab == tab ? Theme.files : Color.clear, lineWidth: 1)
                    )
                }
                .buttonStyle(.plain)
                .foregroundStyle(activeTab == tab ? Theme.files : .secondary)
            }

            Spacer()

            if provider.provider == CloudCleanupViewModel.iCloudProviderName {
                let files = activeTab == .large ? provider.largeFiles : provider.oldFiles
                let evictable = files.filter { $0.isEvictable }
                let allSelected = !evictable.isEmpty && evictable.allSatisfy { selectedFiles.contains($0.path) }

                Button {
                    viewModel.toggleSelectAllForTab(provider: provider)
                } label: {
                    Text(allSelected ? "Deselect All" : "Select All")
                        .font(.caption)
                }
                .buttonStyle(.plain)
                .foregroundStyle(.blue)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    private func fileListForProvider(_ provider: FfiCloudProviderSummary, isICloud: Bool) -> some View {
        let files = activeTab == .large
            ? provider.largeFiles.sorted(by: { $0.size > $1.size })
            : provider.oldFiles.sorted(by: { $0.ageDays > $1.ageDays })

        return LazyVStack(spacing: 1) {
            ForEach(files, id: \.path) { file in
                CloudFileRow(
                    file: file,
                    isICloud: isICloud,
                    isSelected: selectedFiles.contains(file.path),
                    onToggle: { viewModel.toggleSelection(path: file.path) }
                )
            }
        }
        .padding(.horizontal, 8)
        .padding(.bottom, 8)
    }

    private var emptyProvidersView: some View {
        VStack(spacing: 12) {
            Image(systemName: "cloud.slash")
                .font(.system(size: 36))
                .foregroundStyle(Theme.textSecondary)
            Text(String(localized: "cloud.noProviders.title"))
                .font(.headline)
            Text(String(localized: "cloud.noProviders.message"))
                .font(.caption)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .padding(40)
    }

    // MARK: - Action Bar

    private var actionBar: some View {
        HStack(spacing: 16) {
            Button(String(localized: "common.rescan")) {
                Task { await viewModel.rescan() }
            }
            .buttonStyle(.bordered)
            .foregroundStyle(Theme.textSecondary)

            Spacer()

            if !viewModel.iCloudEvictableFiles.isEmpty {
                VStack(alignment: .trailing, spacing: 2) {
                    Text("\(viewModel.selectedEvictableCount) selected")
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)
                    Text(viewModel.selectedEvictableSize.formattedBytes)
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                }

                Button(role: .destructive) {
                    viewModel.requestEvict()
                } label: {
                    Label(
                        "Free Up Space",
                        systemImage: "arrow.uturn.down.circle.fill"
                    )
                    .font(.headline)
                    .frame(minWidth: 180, minHeight: 40)
                }
                .buttonStyle(.borderedProminent)
                .tint(.blue)
                .disabled(viewModel.selectedEvictableCount == 0)
                .accessibilityLabel(
                    "Free up \(viewModel.selectedEvictableSize.formattedBytes) by evicting \(viewModel.selectedEvictableCount) iCloud files"
                )
            }
        }
    }

    // MARK: - Evicting View

    private var evictingView: some View {
        VStack(spacing: 24) {
            Spacer()

            ZStack {
                Circle()
                    .fill(Color.blue.opacity(0.1))
                    .frame(width: 120, height: 120)

                Image(systemName: "icloud.and.arrow.down.fill")
                    .font(.system(size: 48))
                    .foregroundStyle(.blue)
                    .symbolEffect(.pulse, isActive: true)
            }

            Text(String(localized: "cloud.evicting.title"))
                .font(.title2.bold())

            Text(String(localized: "cloud.evicting.detail"))
                .font(.subheadline)
                .foregroundStyle(Theme.textSecondary)

            ProgressView()
                .scaleEffect(1.3)

            VStack(spacing: 4) {
                Text(String(format: String(localized: viewModel.selectedEvictableCount == 1 ? "cloud.selected.singular" : "cloud.selected"), viewModel.selectedEvictableCount, viewModel.selectedEvictableSize.formattedBytes))
                    .font(.caption)
                    .foregroundStyle(.tertiary)
                Text(String(localized: "cloud.evicting.hint"))
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            }

            Spacer()
        }
    }

    // MARK: - Completed View

    private func completedView(filesEvicted: UInt64, bytesFreed: UInt64, errors: [String]) -> some View {
        VStack(spacing: 24) {
            Spacer()

            ZStack {
                Circle()
                    .fill(errors.isEmpty ? Color.green.opacity(0.1) : Color.orange.opacity(0.1))
                    .frame(width: 120, height: 120)

                Image(systemName: errors.isEmpty ? "checkmark.icloud.fill" : "exclamationmark.icloud.fill")
                    .font(.system(size: 48))
                    .foregroundStyle(errors.isEmpty ? .green : .orange)
            }

            Text(String(localized: errors.isEmpty ? "cloud.completed.title" : "cloud.completed.titleErrors"))
                .font(.title2.bold())

            Text(String(format: String(localized: filesEvicted == 1 ? "cloud.result.singular" : "cloud.result"), filesEvicted, bytesFreed.formattedBytes))
                .font(.subheadline)
                .foregroundStyle(Theme.textSecondary)

            VStack(spacing: 12) {
                resultRow(
                    icon: "checkmark.circle.fill",
                    color: .green,
                    label: String(localized: "cloud.result.filesEvicted"),
                    value: "\(filesEvicted)"
                )
                resultRow(
                    icon: "internaldrive.fill",
                    color: .blue,
                    label: String(localized: "cloud.result.spaceFreed"),
                    value: bytesFreed.formattedBytes
                )
                resultRow(
                    icon: "icloud.fill",
                    color: .blue,
                    label: String(localized: "cloud.result.cloudStatus"),
                    value: String(localized: "cloud.result.remainValue")
                )

                if !errors.isEmpty {
                    Divider()
                    VStack(alignment: .leading, spacing: 4) {
                        Label(String(format: String(localized: errors.count == 1 ? "cloud.errors.singular" : "cloud.errors"), errors.count), systemImage: "xmark.circle.fill")
                            .font(.caption.bold())
                            .foregroundStyle(.red)
                        ForEach(errors, id: \.self) { error in
                            Text("• \(error)")
                                .font(.caption2)
                                .foregroundStyle(Theme.textSecondary)
                                .lineLimit(2)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .padding(20)
            .background(Theme.surfaceSecondary.opacity(0.5))
            .clipShape(RoundedRectangle(cornerRadius: 12))
            .padding(.horizontal, 40)

            Button(String(localized: "common.scanAgain")) {
                withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.restartFlow() }
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.files)

            Spacer()
        }
    }

    private func resultRow(icon: String, color: Color, label: String, value: String) -> some View {
        HStack(spacing: 12) {
            Image(systemName: icon)
                .font(.title3)
                .foregroundStyle(color)
                .frame(width: 28)
            Text(label)
                .font(.subheadline)
                .foregroundStyle(Theme.textSecondary)
            Spacer()
            Text(value)
                .font(.subheadline.bold())
        }
    }

    // MARK: - Error View

    private func errorView(_ message: String) -> some View {
        VStack(spacing: 16) {
            Spacer()
            Image(systemName: "exclamationmark.icloud.fill")
                .font(.system(size: 40))
                .foregroundStyle(.red)
            Text(String(localized: "cloud.failed"))
                .font(.headline)
            Text(message)
                .font(.subheadline)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 40)
            Button(String(localized: "common.tryAgain")) {
                withMotionAwareAnimation(reduceMotion: reduceMotion) { viewModel.flowState = .idle }
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.files)
            Spacer()
        }
    }

    // MARK: - Info Row

    private func infoRow(icon: String, color: Color, title: String, description: String) -> some View {
        InfoRow(icon: icon, color: color, title: title, description: description)
    }

    // MARK: - View-side formatting helpers
    //
    // Static wrappers so existing monolith tests
    // (`CloudCleanupView.formatBytes`/`fileName`/`fileIcon`) keep
    // compiling. Behaviour lives in `UInt64.formattedBytes` /
    // `FileIconMapper`.

    static func formatBytes(_ bytes: UInt64) -> String {
        bytes.formattedBytes
    }

    static func fileName(for path: String) -> String {
        (path as NSString).lastPathComponent
    }

    static func fileIcon(for path: String) -> String {
        FileIconMapper.icon(for: path)
    }
}
