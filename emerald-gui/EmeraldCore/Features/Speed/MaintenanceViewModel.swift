import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "Maintenance")

/// ViewModel powering ``MaintenanceView``.
///
/// Owns the maintenance task selection and sequential execution state
/// machine (``FlowState``). The View is reduced to layout + bindings;
/// every action button delegates back here so the engine boundary
/// can be exercised through ``MockEmeraldEngine`` in unit tests
/// without standing up the real Rust speed module.
///
/// Tasks themselves (``MaintenanceTask``) are owned by the View as a
/// static `allTasks` — they are pure UI data, and tests pass the
/// task list explicitly into ``executeTasks(allTasks:)`` so the
/// ViewModel never needs to know about the catalogue layout.
@MainActor
final class MaintenanceViewModel: ObservableObject {

    /// Sequential phases the screen walks through. Owned by the
    /// ViewModel so tests can assert state transitions without
    /// touching the SwiftUI body.
    enum FlowState: Equatable {
        case idle
        case running
        case completed
        case error
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var selectedTasks: Set<String> = []
    @Published var executionResults: [FfiPerformanceResult] = []
    @Published var errorMessage: String?
    @Published var progress: Double?
    @Published var progressMessage: String?
    /// Drives the confirmation `confirmationDialog`. Set indirectly
    /// via ``requestRun(_:)`` / ``cancelConfirmation()``.
    @Published var showRunConfirmation: Bool = false
    /// Non-nil when the dialog was opened from a single row's "Run"
    /// button rather than the batch action bar — keeps the
    /// dialog-message rendering consistent with the source.
    @Published var runSingleTask: MaintenanceTask?

    // MARK: - Engine

    private let engine: any PerformanceTaskService
    private var activeCancellationToken: CancellationToken?

    init(engine: any PerformanceTaskService = EmeraldBridge.shared) {
        self.engine = engine
    }

#if DEBUG
    private(set) var isUITestFixtureReady = false

    static func makeDefault(
        arguments: [String] = ProcessInfo.processInfo.arguments,
        liveService: () -> any PerformanceTaskService = { EmeraldBridge.shared }
    ) -> MaintenanceViewModel {
        guard launchArgumentValue("uiTestTask4Fixture", in: arguments) == "YES" else {
            return MaintenanceViewModel(engine: liveService())
        }
        let viewModel = MaintenanceViewModel(engine: MaintenanceUITestFixtureService())
        viewModel.isUITestFixtureReady = true
        return viewModel
    }

    private static func launchArgumentValue(_ key: String, in arguments: [String]) -> String? {
        guard let index = arguments.firstIndex(of: "-\(key)"), arguments.indices.contains(index + 1) else {
            return nil
        }
        return arguments[index + 1]
    }
#else
    static func makeDefault() -> MaintenanceViewModel {
        MaintenanceViewModel(engine: EmeraldBridge.shared)
    }
#endif

    // MARK: - Selection helpers

    func toggleSelection(_ taskId: String) {
        if selectedTasks.contains(taskId) {
            selectedTasks.remove(taskId)
        } else {
            selectedTasks.insert(taskId)
        }
    }

    /// Toggle a select-all checkbox: if every id is already selected,
    /// clear the subset; otherwise insert the missing ones. Behaviour
    /// matches the previous View-level `Toggle(allSelected)` binding.
    func toggleSelectAll(_ taskIds: Set<String>) {
        if !taskIds.isEmpty, taskIds.isSubset(of: selectedTasks) {
            selectedTasks.subtract(taskIds)
        } else {
            selectedTasks.formUnion(taskIds)
        }
    }

    // MARK: - Confirmation

    /// Open the run confirmation dialog. Pass `nil` for the batch
    /// path (run all currently-selected tasks); pass a single task
    /// to scope the message and execution to that one row.
    func requestRun(_ task: MaintenanceTask? = nil) {
        runSingleTask = task
        showRunConfirmation = true
    }

    /// User tapped Cancel on the confirmation dialog — drop any
    /// pending single-task scoping so the next batch run is clean.
    func cancelConfirmation() {
        runSingleTask = nil
    }

    // MARK: - Reset paths

    /// Tap "Done" after a completed batch — drop results, clear
    /// selection, return to idle.
    func resetToIdle() {
        activeCancellationToken?.cancel()
        activeCancellationToken = nil
        executionResults = []
        selectedTasks = []
        flowState = .idle
    }

    /// Tap "Run Again" — re-select the same tasks that just ran so
    /// the user can repeat the batch with one click.
    func resetForRunAgain(allTasks: [MaintenanceTask]) {
        let previousTasks = executionResults.map(\.taskName)
        executionResults = []
        selectedTasks = Set(allTasks.filter { task in
            previousTasks.contains(task.title)
        }.map(\.id))
        flowState = .idle
    }

    /// Dismiss the error state and return to idle.
    func dismissError() {
        errorMessage = nil
        flowState = .idle
    }

    /// Requests cooperative cancellation from the Rust process controller.
    /// The typed `.cancelled` result is still rendered in the result list.
    func cancelExecution() {
        activeCancellationToken?.cancel()
    }

    // MARK: - Execution

    /// Run selected typed tasks sequentially. Rust-returned terminal records
    /// populate `executionResults`; transport/setup failures are separate UI
    /// state and never masquerade as Rust facts.
    func executeTasks(allTasks: [MaintenanceTask]) async {
        let toRun: [MaintenanceTask]
        if let single = runSingleTask {
            toRun = [single]
            runSingleTask = nil
        } else {
            guard !selectedTasks.isEmpty else { return }
            toRun = allTasks.filter { selectedTasks.contains($0.id) }
        }

        flowState = .running
        progress = 0.0
        progressMessage = String(localized: "common.preparing")
        var results: [FfiPerformanceResult] = []
        let cancelToken = CancellationToken()
        activeCancellationToken = cancelToken
        defer { activeCancellationToken = nil }

        for (index, task) in toRun.enumerated() {
            guard !Task.isCancelled, !cancelToken.isCancelled() else { break }
            let fraction = Double(index) / Double(max(toRun.count, 1))
            progress = fraction
            progressMessage = String(format: String(localized: "maintenance.running"), task.title)

            do {
                let result = try await engine.executePerformanceTask(
                    task: task.performanceTask,
                    cancelToken: cancelToken
                )
                results.append(result)
                if result.status == .cancelled { break }
            } catch {
                logger.error("Performance transport failed; detail redacted")
                executionResults = results
                progress = nil
                progressMessage = nil
                errorMessage = "Performance helper could not be reached"
                flowState = .error
                return
            }
        }

        progress = 1.0
        executionResults = results
        flowState = .completed
    }
}

#if DEBUG
/// Deterministic typed adapter for UI automation. It never contacts the
/// privileged helper and can represent only the two public v1 operations.
private struct MaintenanceUITestFixtureService: PerformanceTaskService {
    func executePerformanceTask(
        task: FfiPerformanceTask,
        cancelToken: CancellationToken
    ) async throws -> FfiPerformanceResult {
        let cancelled = cancelToken.isCancelled()
        let details: (String, [FfiPerformanceStepDetail]) = switch task {
        case .freeUpMemory:
            (
                "Free Up Memory",
                [FfiPerformanceStepDetail(
                    step: .memoryReclaim,
                    status: cancelled ? .notStarted : .completed
                )]
            )
        case .flushDnsCache:
            (
                "Flush DNS Cache",
                [
                    FfiPerformanceStepDetail(
                        step: .dnsCacheFlush,
                        status: cancelled ? .notStarted : .completed
                    ),
                    FfiPerformanceStepDetail(
                        step: .mdnsResponderReload,
                        status: cancelled ? .notStarted : .completed
                    ),
                ]
            )
        }
        return FfiPerformanceResult(
            task: task,
            taskName: details.0,
            status: cancelled ? .cancelled : .completed,
            measurement: .unmeasured,
            message: cancelled ? "Cancelled before fixture execution" : "Fixture execution acknowledged",
            beforeBytes: nil,
            afterBytes: nil,
            freedBytes: nil,
            steps: details.1
        )
    }
}
#endif
