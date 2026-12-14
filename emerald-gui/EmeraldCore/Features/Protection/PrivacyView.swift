import SwiftUI
import EmeraldRustFFI

/// Privacy screen — scan installed browsers for privacy-sensitive data and clean selectively.
///
/// Detects 7 browsers (Safari, Chrome, Firefox, Arc, Edge, Brave, Opera),
/// shows per-browser data sizes, and supports individual or batch cleanup.
///
/// ## Flow
/// 1. **Idle** — Header with description, "Scan Browsers" button
/// 2. **Scanning** — Indeterminate progress ring while scanning file system
/// 3. **Results** — Browser list with selection toggles, size badges, expandable paths
/// 4. **Cleaning** — Sequential per-browser cleanup with progress
/// 5. **Completed** — Summary of freed space with per-browser breakdown
/// 6. **Error** — Error display with retry
///
/// Maps to CleanMyMac v5's "Privacy" sidebar item under Protection.
struct PrivacyView: View {

    // MARK: - State

    @StateObject private var viewModel: PrivacyViewModel

    init(viewModel: PrivacyViewModel = PrivacyViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var flowState: PrivacyViewModel.FlowState { viewModel.flowState }
    private var browserData: [FfiBrowserData] { viewModel.browserData }
    private var selectedBrowsers: Set<String> { viewModel.selectedBrowsers }
    private var cleanResults: [FfiPrivacyCleanResult] { viewModel.cleanResults }
    private var errorMessage: String? { viewModel.errorMessage }
    private var progress: Double? { viewModel.progress }
    private var progressMessage: String? { viewModel.progressMessage }
    private var cleanSingleBrowser: FfiBrowserData? { viewModel.cleanSingleBrowser }
    private var runningBrowsersToConfirm: [FfiBrowserData] { viewModel.runningBrowsersToConfirm }
    private var pendingCleanBatch: [FfiBrowserData] { viewModel.pendingCleanBatch }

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
        .navigationTitle(String(localized: "privacy.title"))
        .confirmationDialog(
            confirmationTitle,
            isPresented: $viewModel.showCleanConfirmation,
            titleVisibility: .visible
        ) {
            Button(String(localized: "Clean"), role: .destructive) {
                Task { await viewModel.preflightAndClean() }
            }
            Button(String(localized: "Cancel"), role: .cancel) {
                viewModel.cancelCleanConfirmation()
            }
        } message: {
            Text(confirmationMessage)
        }
        .confirmationDialog(
            quitAndCleanTitle,
            isPresented: $viewModel.showQuitAndCleanConfirmation,
            titleVisibility: .visible
        ) {
            Button(String(localized: "privacy.action.quitAndClean"), role: .destructive) {
                Task { await viewModel.performClean(quitRunning: true) }
            }
            Button(String(localized: "privacy.action.skipRunning"), role: .cancel) {
                Task { await viewModel.performClean(quitRunning: false) }
            }
        } message: {
            Text(quitAndCleanMessage)
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        VStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "hand.raised.fill")
                .font(.system(size: 48))
                .foregroundStyle(Theme.protection)

            Text(String(localized: "privacy.title"))
                .font(Theme.Font.screenTitle)

            Text(statusDescription)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .padding(.top, Theme.Spacing.lg)
    }

    private var statusDescription: String {
        switch flowState {
        case .idle:
            return String(localized: "privacy.subtitle.idle")
        case .scanning:
            return String(localized: "privacy.status.scanning")
        case .results:
            if browserData.isEmpty {
                return String(localized: "privacy.status.empty")
            }
            let total = browserData.filter { selectedBrowsers.contains($0.browserName) }
                .reduce(0 as UInt64) { $0 + $1.totalSize }
            if selectedBrowsers.isEmpty {
                return String(format: String(localized: String.LocalizationValue(browserData.count == 1 ? "privacy.status.loaded.singular" : "privacy.status.loaded")), browserData.count)
            }
            return String(format: String(localized: "privacy.status.selected"), selectedBrowsers.count, total.formattedBytes)
        case .cleaning:
            return String(localized: "privacy.status.cleaning")
        case .completed:
            let totalFreed = cleanResults.reduce(0 as UInt64) { $0 + $1.bytesFreed }
            let succeeded = cleanResults.filter(\.isSuccess).count
            let failed = cleanResults.count - succeeded
            if failed == 0 {
                return String(format: String(localized: String.LocalizationValue(succeeded == 1 ? "privacy.status.cleaned.singular" : "privacy.status.cleaned")), succeeded, totalFreed.formattedBytes)
            }
            return String(format: String(localized: "privacy.status.cleanedPartial"), succeeded, failed, totalFreed.formattedBytes)
        case .error:
            return String(localized: "common.errorOccurred")
        }
    }

    // MARK: - Flow Content

    @ViewBuilder
    private var flowContent: some View {
        switch flowState {
        case .idle:
            idleView
        case .scanning:
            scanningView
        case .results:
            if browserData.isEmpty {
                emptyResultsView
            } else {
                resultsView
            }
        case .cleaning:
            cleaningView
        case .completed:
            completedView
        case .error:
            errorView
        }
    }

    // MARK: - Idle State

    private var idleView: some View {
        IdleHero(
            icon: "hand.raised.fill",
            tint: Theme.protection,
            title: String(localized: "privacy.title"),
            subtitle: String(localized: "privacy.subtitle.idle")
        ) {
            CircularScanButton(
                title: String(localized: "common.scan"),
                tint: Theme.protection
            ) {
                Task { await viewModel.performScan() }
            }
        } extra: {
            privacyInfoCard
        }
    }

    private var privacyInfoCard: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            Label(String(localized: "privacy.info.title"), systemImage: "info.circle")
                .font(Theme.Font.cardTitle)
                .foregroundStyle(.primary)

            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                privacyInfoRow(icon: "clock.arrow.circlepath", text: String(localized: "privacy.info.history"))
                privacyInfoRow(icon: "cylinder.split.1x2", text: String(localized: "privacy.info.cookies"))
                privacyInfoRow(icon: "internaldrive", text: String(localized: "privacy.info.cache"))
                privacyInfoRow(icon: "person.2.fill", text: String(localized: "privacy.info.profiles"))
            }
        }
        .padding(Theme.Spacing.lg)
        .frame(maxWidth: 500, alignment: .leading)
        .glassCard(glow: Theme.protection)
    }

    private func privacyInfoRow(icon: String, text: String) -> some View {
        HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: icon)
                .font(.system(size: 12))
                .foregroundStyle(Theme.protection.opacity(0.8))
                .frame(width: 20)

            Text(text)
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
    }

    // MARK: - Scanning State

    private var scanningView: some View {
        LoadingStateView(
            message: String(localized: "privacy.scanning.message"),
            color: Theme.protection
        ) {
            viewModel.cancelScan()
        }
    }

    // MARK: - Empty Results

    private var emptyResultsView: some View {
        EmptyStateView(
            icon: "checkmark.shield.fill",
            title: String(localized: "privacy.empty.title"),
            message: String(localized: "privacy.empty.message"),
            actionTitle: String(localized: "common.scanAgain")
        ) {
            viewModel.flowState = .idle
        }
    }

    // MARK: - Results State

    private var resultsView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            summaryStats
            browserToolbar
            browserList
            actionBar
        }
    }

    /// Summary stat cards
    private var summaryStats: some View {
        let totalSize = browserData.reduce(0 as UInt64) { $0 + $1.totalSize }
        let totalPaths = browserData.reduce(0) { $0 + $1.dataPaths.count }

        return HStack(spacing: Theme.Spacing.lg) {
            statPill(
                icon: "globe",
                value: "\(browserData.count)",
                label: String(localized: "privacy.stat.browsers"),
                color: Theme.protection
            )
            statPill(
                icon: "internaldrive",
                value: totalSize.formattedBytes,
                label: String(localized: "privacy.stat.totalData"),
                color: Theme.protection
            )
            statPill(
                icon: "folder",
                value: "\(totalPaths)",
                label: String(localized: "privacy.stat.dataPaths"),
                color: Theme.protection
            )
        }
    }

    private func statPill(
        icon: String, value: String, label: String, color: Color,
        countUp: StatPill.CountUp? = nil
    ) -> some View {
        StatPill(icon: icon, value: value, label: label, color: color, countUp: countUp)
    }

    /// Toolbar with select-all toggle and selected count
    private var browserToolbar: some View {
        let allNames = Set(browserData.map(\.browserName))
        let allSelected = !allNames.isEmpty && allNames.isSubset(of: selectedBrowsers)

        return HStack {
            Toggle(isOn: Binding(
                get: { allSelected },
                set: { selectAll in
                    if selectAll {
                        viewModel.selectedBrowsers.formUnion(allNames)
                    } else {
                        viewModel.selectedBrowsers.subtract(allNames)
                    }
                }
            )) {
                Text(String(localized: "common.selectAll"))
                    .font(Theme.Font.caption)
            }
            .toggleStyle(.checkbox)

            Spacer()

            let selectedSize = browserData
                .filter { selectedBrowsers.contains($0.browserName) }
                .reduce(0 as UInt64) { $0 + $1.totalSize }
            Text(String(format: String(localized: "privacy.selectedCount"), selectedBrowsers.count, browserData.count, selectedSize.formattedBytes))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .padding(.horizontal, Theme.Spacing.sm)
    }

    /// Browser list using standalone ``BrowserRow`` component
    private var browserList: some View {
        VStack(spacing: Theme.Spacing.sm) {
            ForEach(browserData, id: \.browserName) { browser in
                BrowserRow(
                    browser: browser,
                    isSelected: selectedBrowsers.contains(browser.browserName),
                    onToggleSelection: {
                        viewModel.toggleSelection(browserName: browser.browserName)
                    },
                    onClean: {
                        viewModel.requestClean(browser)
                    }
                )
            }
        }
    }

    /// Action bar with clean buttons
    private var actionBar: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: String(localized: "common.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                viewModel.flowState = .idle
            }

            Spacer()

            EmeraldButton(
                title: String(format: String(localized: selectedBrowsers.count == 1 ? "privacy.clean.button.singular" : "privacy.clean.button"), selectedBrowsers.count),
                icon: "trash.fill",
                style: .destructive,
                isDisabled: selectedBrowsers.isEmpty
            ) {
                viewModel.requestClean(nil)
            }
        }
    }

    // MARK: - Cleaning State

    private var cleaningView: some View {
        LoadingStateView(
            message: progressMessage ?? String(localized: "privacy.status.cleaning"),
            progress: progress,
            color: Theme.protection
        )
    }

    // MARK: - Completed State

    private var completedView: some View {
        let succeeded = cleanResults.filter(\.isSuccess).count
        let failed = cleanResults.count - succeeded
        let totalFreed = cleanResults.reduce(0 as UInt64) { $0 + $1.bytesFreed }
        // Surface status_reason (BlockedByRunning, QuitFailed) alongside
        // per-file errors so the user can see why a browser was skipped.
        let errors: [String] = cleanResults.flatMap { result -> [String] in
            var lines = result.errors
            if !result.isSuccess, let reason = result.statusReason, !reason.isEmpty {
                lines.append("\(result.browserName): \(reason)")
            }
            return lines
        }

        return VStack(spacing: Theme.Spacing.xl) {
            Image(systemName: failed == 0 ? "checkmark.shield.fill" : "exclamationmark.shield.fill")
                .font(.system(size: 56))
                .foregroundStyle(failed == 0 ? Theme.success : Theme.warning)
                .symbolRenderingMode(.hierarchical)

            Text(failed == 0 ? String(localized: "privacy.result.cleaned") : String(localized: "privacy.result.partial"))
                .font(Theme.Font.sectionHeader)

            HStack(spacing: Theme.Spacing.lg) {
                statPill(
                    icon: "checkmark.circle.fill",
                    value: "\(succeeded)",
                    label: String(localized: "privacy.stat.cleaned"),
                    color: Theme.success,
                    countUp: .integer(succeeded)
                )
                statPill(
                    icon: "internaldrive",
                    value: totalFreed.formattedBytes,
                    label: String(localized: "privacy.stat.freed"),
                    color: Theme.emerald,
                    countUp: .bytes(totalFreed)
                )
                if failed > 0 {
                    statPill(
                        icon: "xmark.circle.fill",
                        value: "\(failed)",
                        label: String(localized: "privacy.stat.failed"),
                        color: Theme.danger
                    )
                }
            }

            // Per-browser breakdown
            if !cleanResults.isEmpty {
                cleanResultsBreakdown
            }

            if !errors.isEmpty {
                DisclosureGroup {
                    VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                        ForEach(errors, id: \.self) { error in
                            HStack(alignment: .top, spacing: Theme.Spacing.sm) {
                                Image(systemName: "exclamationmark.circle.fill")
                                    .font(.system(size: 12))
                                    .foregroundStyle(Theme.warning)

                                Text(error)
                                    .font(Theme.Font.caption)
                                    .foregroundStyle(Theme.textSecondary)
                                    .lineLimit(2)
                            }
                        }
                    }
                    .padding(.top, Theme.Spacing.xs)
                } label: {
                    HStack(spacing: Theme.Spacing.sm) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .font(.system(size: 14))
                            .foregroundStyle(Theme.warning)

                        Text(String(format: String(localized: errors.count == 1 ? "errors.occurred.singular" : "errors.occurred"), errors.count))
                            .font(Theme.Font.body)
                            .foregroundStyle(Theme.warning)
                    }
                }
                .padding(Theme.Spacing.md)
                .background(
                    RoundedRectangle(cornerRadius: Theme.Radius.md)
                        .fill(Theme.warning.opacity(0.08))
                )
            }

            EmeraldButton(title: String(localized: "common.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                viewModel.restartFlow()
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(completedAccessibilitySummary)
    }

    /// Per-browser cleanup results breakdown
    private var cleanResultsBreakdown: some View {
        VStack(spacing: Theme.Spacing.xs) {
            ForEach(Array(cleanResults.enumerated()), id: \.element.browserName) { index, result in
                HStack(spacing: Theme.Spacing.md) {
                    Image(systemName: result.isSuccess ? "checkmark.circle.fill" : "xmark.circle.fill")
                        .font(.system(size: 14))
                        .foregroundStyle(result.isSuccess ? Theme.success : Theme.danger)

                    Image(systemName: BrowserRow.browserIcon(result.browserName))
                        .font(.system(size: 16))
                        .foregroundStyle(Theme.textSecondary)
                        .frame(width: 24)

                    Text(result.browserName)
                        .font(Theme.Font.body)
                        .frame(minWidth: 80, alignment: .leading)

                    Spacer()

                    CountUpText.bytes(result.bytesFreed)
                        .font(Theme.Font.body)
                        .foregroundStyle(Theme.emerald)

                    Text(String(format: String(localized: String.LocalizationValue(result.pathsDeleted == 1 ? "privacy.pathCount.singular" : "privacy.pathCount")), Int(result.pathsDeleted)))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                }
                .padding(.vertical, Theme.Spacing.xs)
                .staggered(index: index)
            }
        }
        .padding(Theme.Spacing.md)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .fill(Theme.surfaceSecondary)
        )
    }

    // MARK: - Error State

    private var errorView: some View {
        ErrorStateView(message: errorMessage) {
            viewModel.dismissError()
        }
    }

    // MARK: - Confirmation Dialog

    private var confirmationTitle: String {
        if let single = cleanSingleBrowser {
            return String(format: String(localized: "privacy.confirm.clean_single"), single.browserName)
        }
        let count = selectedBrowsers.count
        return String(format: String(localized: count == 1 ? "privacy.confirm.title.singular" : "privacy.confirm.title"), count)
    }

    private var confirmationMessage: String {
        if let single = cleanSingleBrowser {
            return String(format: String(localized: "privacy.confirm.message.singular"), single.humanReadableSize, single.browserName)
        }
        let totalSize = browserData
            .filter { selectedBrowsers.contains($0.browserName) }
            .reduce(0 as UInt64) { $0 + $1.totalSize }
        let count = selectedBrowsers.count
        return String(format: String(localized: count == 1 ? "privacy.confirm.message.singular" : "privacy.confirm.message"), totalSize.formattedBytes, count)
    }

    // MARK: - Quit-and-Clean Dialog

    private var quitAndCleanTitle: String {
        let count = runningBrowsersToConfirm.count
        if count == 1, let only = runningBrowsersToConfirm.first {
            return String(format: String(localized: "privacy.confirm.quitOne"), only.browserName)
        }
        return String(format: String(localized: "privacy.confirm.quitMany"), count)
    }

    private var quitAndCleanMessage: String {
        let names = runningBrowsersToConfirm.map(\.browserName).joined(separator: ", ")
        let key = runningBrowsersToConfirm.count == 1 ? "privacy.confirm.running.singular" : "privacy.confirm.running.plural"
        return String(format: String(localized: String.LocalizationValue(key)), names)
    }

    // MARK: - Helpers

    private var completedAccessibilitySummary: String {
        let succeeded = cleanResults.filter(\.isSuccess).count
        let failed = cleanResults.count - succeeded
        let totalFreed = cleanResults.reduce(0 as UInt64) { $0 + $1.bytesFreed }
        var parts = [String(format: String(localized: "privacy.summary.cleaned"), succeeded), String(format: String(localized: "privacy.summary.freed"), totalFreed.formattedBytes)]
        if failed > 0 { parts.append(String(format: String(localized: "privacy.summary.failed"), failed)) }
        return parts.joined(separator: ", ")
    }
}

// MARK: - Previews

#Preview("Idle") {
    PrivacyView()
        .frame(width: 800, height: 700)
}
