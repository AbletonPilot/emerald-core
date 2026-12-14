import SwiftUI
import EmeraldRustFFI

/// Maintenance screen — direct-execution maintenance task list with batch support.
///
/// Provides the two verified commercial-v1 operations: Flush DNS Cache and
/// Free Up Memory. Rust returns typed status/measurement facts for each run.
///
/// ## Flow
/// 1. **Idle** — Full task list with descriptions, admin badges, and selection
/// 2. **Running** — Sequential execution with per-task progress indicator
/// 3. **Completed** — Results summary with success/failure breakdown
/// 4. **Error** — Global error display with retry
///
/// Maps to CleanMyMac v5's "Maintenance" sidebar item under Speed.
struct MaintenanceView: View {

    // MARK: - State

    @StateObject private var viewModel: MaintenanceViewModel

    init() {
        _viewModel = StateObject(wrappedValue: MaintenanceViewModel.makeDefault())
    }

    init(viewModel: MaintenanceViewModel) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var flowState: MaintenanceViewModel.FlowState { viewModel.flowState }
    private var selectedTasks: Set<String> { viewModel.selectedTasks }
    private var executionResults: [FfiPerformanceResult] { viewModel.executionResults }
    private var errorMessage: String? { viewModel.errorMessage }
    private var progress: Double? { viewModel.progress }
    private var progressMessage: String? { viewModel.progressMessage }
    private var runSingleTask: MaintenanceTask? { viewModel.runSingleTask }

    var body: some View {
        ScrollView {
            VStack(spacing: Theme.Spacing.xl) {
                headerSection
                flowContent
            }
            .padding(Theme.Spacing.xl)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "maintenance.title"))
#if DEBUG
        .overlay(alignment: .topLeading) {
            if viewModel.isUITestFixtureReady {
                Color.clear
                    .frame(width: 1, height: 1)
                    .accessibilityElement()
                    .accessibilityIdentifier("task4-performance-fixture-ready")
                    .accessibilityLabel("fixture-ready")
            }
        }
#endif
        .confirmationDialog(
            confirmationTitle,
            isPresented: $viewModel.showRunConfirmation,
            titleVisibility: .visible
        ) {
            Button(String(localized: "maintenance.run.button"), role: .destructive) {
                Task { await viewModel.executeTasks(allTasks: Self.v1Tasks) }
            }
            .accessibilityIdentifier("task4-performance-confirm")
            Button(String(localized: "Cancel"), role: .cancel) {
                viewModel.cancelConfirmation()
            }
        } message: {
            Text(confirmationMessage)
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        ScreenHeader(
            icon: "wrench.and.screwdriver.fill",
            tint: Theme.Tile.performance,
            title: String(localized: "maintenance.title"),
            subtitle: statusDescription
        )
    }

    private var statusDescription: String {
        switch flowState {
        case .idle:
            return String(localized: "maintenance.subtitle.idle")
        case .running:
            return progressMessage ?? String(localized: "maintenance.status.running")
        case .completed:
            let succeeded = executionResults.filter(\.isCompleted).count
            let failed = executionResults.count - succeeded
            if failed == 0 {
                let key = succeeded == 1 ? "maintenance.status.completed.singular" : "maintenance.status.completed"
            return String(format: String(localized: String.LocalizationValue(key)), succeeded)
            }
            return String(format: String(localized: "maintenance.status.partial"), succeeded, failed)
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
        case .running:
            runningView
        case .completed:
            completedView
        case .error:
            errorView
        }
    }

    // MARK: - Idle State

    private var idleView: some View {
        VStack(spacing: Theme.Spacing.xl) {
            maintenanceInfoCard
            taskToolbar
            taskList
            actionBar
        }
    }

    private var maintenanceInfoCard: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            Label(String(localized: "maintenance.info.title"), systemImage: "info.circle")
                .font(Theme.Font.cardTitle)
                .foregroundStyle(.primary)

            Text(String(localized: "maintenance.info"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(Theme.Spacing.lg)
        .frame(maxWidth: .infinity, alignment: .leading)
        .glassCard(glow: .mint)
    }

    // MARK: - Task Toolbar

    private var taskToolbar: some View {
        let allIds = Set(Self.v1Tasks.map(\.id))
        let allSelected = !allIds.isEmpty && allIds.isSubset(of: selectedTasks)

        return HStack {
            Toggle(isOn: Binding(
                get: { allSelected },
                set: { selectAll in
                    if selectAll {
                        viewModel.selectedTasks.formUnion(allIds)
                    } else {
                        viewModel.selectedTasks.subtract(allIds)
                    }
                }
            )) {
                Text(String(localized: "common.selectAll"))
                    .font(Theme.Font.caption)
            }
            .toggleStyle(.checkbox)

            Spacer()

            Text(String(format: String(localized: "common.selectedOfCount"), selectedTasks.count, Self.v1Tasks.count))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .padding(.horizontal, Theme.Spacing.sm)
    }

    // MARK: - Task List

    private var taskList: some View {
        VStack(spacing: Theme.Spacing.sm) {
            ForEach(Self.v1Tasks) { task in
                MaintenanceTaskRow(
                    task: task,
                    isSelected: selectedTasks.contains(task.id),
                    onToggleSelection: {
                        viewModel.toggleSelection(task.id)
                    },
                    onRun: {
                        viewModel.requestRun(task)
                    }
                )
            }
        }
    }

    // MARK: - Action Bar

    private var actionBar: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: "Select All", icon: "checklist", style: .secondary) {
                viewModel.toggleSelectAll(Set(Self.v1Tasks.map(\.id)))
            }

            Spacer()

            EmeraldButton(
                title: String(format: String(localized: String.LocalizationValue(selectedTasks.count == 1 ? "maintenance.runCount.singular" : "maintenance.runCount")), selectedTasks.count),
                icon: "play.fill",
                style: .primary,
                isDisabled: selectedTasks.isEmpty
            ) {
                viewModel.requestRun(nil)
            }
        }
    }

    // MARK: - Running State

    private var runningView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            LoadingStateView(
                message: progressMessage ?? String(localized: "maintenance.preparing"),
                progress: progress,
                color: .mint
            )
            Button(String(localized: "Cancel"), role: .cancel) {
                viewModel.cancelExecution()
            }
            .buttonStyle(.bordered)
        }
    }

    // MARK: - Completed State

    private var completedView: some View {
        let succeeded = executionResults.filter(\.isCompleted).count
        let failed = executionResults.count - succeeded
        let totalFreed = executionResults
            .filter { $0.isCompleted && $0.measurement == .measured }
            .compactMap(\.freedBytes)
            .reduce(0, +)
        let errors = executionResults.filter { !$0.isCompleted }.map(\.message)

        return VStack(spacing: Theme.Spacing.xl) {
            Image(systemName: failed == 0 ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                .font(.system(size: 56))
                .foregroundStyle(failed == 0 ? Theme.success : Theme.warning)
                .symbolRenderingMode(.hierarchical)

            Text(failed == 0 ? String(localized: "maintenance.completed.title") : String(localized: "maintenance.completed.partial"))
                .font(Theme.Font.sectionHeader)

            // Stat pills
            HStack(spacing: Theme.Spacing.lg) {
                statPill(
                    icon: "checkmark.circle.fill",
                    value: "\(succeeded)",
                    label: String(localized: "common.completed"),
                    color: Theme.success,
                    countUp: .integer(succeeded)
                )
                if totalFreed > 0 {
                    statPill(
                        icon: "internaldrive",
                        value: totalFreed.formattedBytes,
                        label: String(localized: "common.stat.freed"),
                        color: Theme.emerald,
                        countUp: .bytes(totalFreed)
                    )
                }
                if failed > 0 {
                    statPill(
                        icon: "xmark.circle.fill",
                        value: "\(failed)",
                        label: String(localized: "common.failed"),
                        color: Theme.danger
                    )
                }
            }

            // Per-task breakdown
            if !executionResults.isEmpty {
                taskBreakdown
            }

            // Error disclosure
            if !errors.isEmpty {
                errorDisclosure(errors)
            }

            HStack(spacing: Theme.Spacing.md) {
                EmeraldButton(title: "Done", icon: "checkmark", style: .secondary) {
                    viewModel.resetToIdle()
                }

                EmeraldButton(title: "Run Again", icon: "arrow.clockwise", style: .primary) {
                    viewModel.resetForRunAgain(allTasks: Self.v1Tasks)
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(completedAccessibilitySummary)
        .accessibilityIdentifier("task4-performance-completed")
        .overlay(alignment: .topLeading) {
            Color.clear
                .frame(width: 1, height: 1)
                .accessibilityElement()
                .accessibilityIdentifier("task4-performance-completed-contract")
                .accessibilityLabel(completedContractValue)
        }
    }

    /// Per-task results breakdown
    private var taskBreakdown: some View {
        VStack(spacing: Theme.Spacing.xs) {
            ForEach(Array(executionResults.enumerated()), id: \.offset) { index, result in
                HStack(spacing: Theme.Spacing.md) {
                    Image(systemName: result.statusIcon)
                        .font(.system(size: 14))
                        .foregroundStyle(result.statusColor)

                    Text(result.taskName)
                        .font(Theme.Font.body)
                        .frame(minWidth: 120, alignment: .leading)

                    Spacer()

                    if result.measurement == .measured,
                       let freed = result.freedBytes,
                       freed > 0 {
                        CountUpText.bytes(freed)
                            .font(Theme.Font.body)
                            .foregroundStyle(Theme.emerald)
                    }

                    VStack(alignment: .trailing, spacing: 2) {
                        Text(result.statusTitle)
                            .font(Theme.Font.caption)
                            .foregroundStyle(result.statusColor)
                        if result.measurement == .unmeasured {
                            Text("Unmeasured")
                                .font(.caption2)
                                .foregroundStyle(Theme.textSecondary)
                        }
                    }
                }
                .padding(.vertical, Theme.Spacing.xs)
                .staggered(index: index)
            }
        }
        .padding(Theme.Spacing.md)
        .glassCard(glow: .mint)
    }

    // MARK: - Error Disclosure

    private func errorDisclosure(_ errors: [String]) -> some View {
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

    // MARK: - Error State

    private var errorView: some View {
        ErrorStateView(message: errorMessage) {
            viewModel.dismissError()
        }
    }

    // MARK: - Stat Pill

    private func statPill(
        icon: String, value: String, label: String, color: Color,
        countUp: StatPill.CountUp? = nil
    ) -> some View {
        StatPill(icon: icon, value: value, label: label, color: color, countUp: countUp)
    }

    // MARK: - Confirmation Dialog

    private var confirmationTitle: String {
        if let single = runSingleTask {
            return String(format: String(localized: "maintenance.confirm.single"), single.title)
        }
        let count = selectedTasks.count
        return String(format: String(localized: count == 1 ? "maintenance.confirm.title.singular" : "maintenance.confirm.title"), count)
    }

    private var confirmationMessage: String {
        if let single = runSingleTask {
            var message = String(format: String(localized: "maintenance.confirm.message.singular"), single.title)
            if single.requiresAdmin {
                message += String(localized: "maintenance.admin.suffix")
            }
            return message
        }
        let count = selectedTasks.count
        let adminCount = Self.v1Tasks.filter { selectedTasks.contains($0.id) && $0.requiresAdmin }.count
        var message = String(format: String(localized: count == 1 ? "maintenance.confirm.message.singular" : "maintenance.confirm.message"), count)
        if adminCount > 0 {
            message += String(format: String(localized: adminCount == 1 ? "maintenance.admin.note.singular" : "maintenance.admin.note"), adminCount)
        }
        return message
    }

    // MARK: - Helpers

    private var completedAccessibilitySummary: String {
        let succeeded = executionResults.filter(\.isCompleted).count
        let failed = executionResults.count - succeeded
        let totalFreed = executionResults
            .filter { $0.isCompleted && $0.measurement == .measured }
            .compactMap(\.freedBytes)
            .reduce(0, +)
        var parts = [String(format: String(localized: "maintenance.summary.completed"), succeeded)]
        if totalFreed > 0 { parts.append(String(format: String(localized: "common.summary.freed"), totalFreed.formattedBytes)) }
        if failed > 0 { parts.append(String(format: String(localized: "common.summary.failed"), failed)) }
        return parts.joined(separator: ", ")
    }

    /// Stable, redacted UI automation fact. It carries only Rust's typed
    /// operation/status/measurement and never helper or host details.
    private var completedContractValue: String {
        guard executionResults.count == 1, let result = executionResults.first else {
            return "tasks=\(executionResults.count)"
        }
        let task = switch result.task {
        case .flushDnsCache: "flushDnsCache"
        case .freeUpMemory: "freeUpMemory"
        }
        let status = switch result.status {
        case .completed: "completed"
        case .partial: "partial"
        case .permissionDenied: "permissionDenied"
        case .cancelled: "cancelled"
        case .timedOut: "timedOut"
        case .failed: "failed"
        }
        let measurement = switch result.measurement {
        case .measured: "measured"
        case .unmeasured: "unmeasured"
        }
        return "task=\(task);status=\(status);measurement=\(measurement)"
    }

    private func pluralSuffix(_ count: Int) -> String {
        count.pluralSuffix
    }

    // MARK: - Task Definitions

    /// The complete shipped Performance v1 catalogue. No hidden legacy
    /// operations exist behind this commercial surface.
    static let allTasks: [MaintenanceTask] = [
        MaintenanceTask(
            id: "free-up-ram",
            title: String(localized: "maintenance.task.freeRam.title"),
            description: String(localized: "maintenance.task.freeRam.desc"),
            icon: "memorychip",
            category: .memory,
            requiresAdmin: true,
            performanceTask: .freeUpMemory
        ),
        MaintenanceTask(
            id: "flush-dns-cache",
            title: String(localized: "maintenance.task.flushDns.title"),
            description: String(localized: "maintenance.task.flushDns.desc"),
            icon: "network",
            category: .network,
            requiresAdmin: true,
            performanceTask: .flushDnsCache
        ),
    ]

    static let v1Tasks: [MaintenanceTask] = allTasks

    /// Look up a MaintenanceTask by its unique ID.
    static func taskById(_ id: String) -> MaintenanceTask? {
        allTasks.first { $0.id == id }
    }

    /// Return tasks filtered by category.
    static func tasks(for category: MaintenanceTask.Category) -> [MaintenanceTask] {
        allTasks.filter { $0.category == category }
    }

    /// Count of tasks requiring admin privileges.
    static var adminTaskCount: Int {
        allTasks.filter(\.requiresAdmin).count
    }
}

private extension FfiPerformanceResult {
    var isCompleted: Bool { status == .completed }

    var statusTitle: String {
        switch status {
        case .completed: return String(localized: "common.done")
        case .partial: return "Partially Completed"
        case .permissionDenied: return "Permission Denied"
        case .cancelled: return "Cancelled"
        case .timedOut: return "Timed Out"
        case .failed: return String(localized: "common.failed")
        }
    }

    var statusIcon: String {
        switch status {
        case .completed: return "checkmark.circle.fill"
        case .partial: return "exclamationmark.circle.fill"
        case .permissionDenied: return "lock.circle.fill"
        case .cancelled: return "xmark.circle"
        case .timedOut: return "clock.badge.exclamationmark.fill"
        case .failed: return "xmark.circle.fill"
        }
    }

    var statusColor: Color {
        switch status {
        case .completed: return Theme.success
        case .partial: return Theme.warning
        case .permissionDenied, .timedOut: return Theme.warning
        case .cancelled: return .secondary
        case .failed: return Theme.danger
        }
    }
}
