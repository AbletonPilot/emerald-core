import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``MaintenanceViewModel``.
///
/// Verifies that commercial-v1 execution uses the typed two-task Rust API,
/// preserves terminal/measurement facts, and forwards cancellation.
@MainActor
final class MaintenanceViewModelTests: XCTestCase {

    func testUITestLaunchArgumentsSelectTypedFixtureWithoutHelperRegistration() async {
        let vm = MaintenanceViewModel.makeDefault(
            arguments: ["EmeraldCore", "-uiTestTask4Fixture", "YES"]
        )
        XCTAssertTrue(vm.isUITestFixtureReady)
        vm.runSingleTask = MaintenanceView.v1Tasks.first { $0.performanceTask == .freeUpMemory }

        await vm.executeTasks(allTasks: [])

        XCTAssertEqual(vm.executionResults.map(\.task), [.freeUpMemory])
        XCTAssertEqual(vm.executionResults.map(\.status), [.completed])
        XCTAssertEqual(vm.executionResults.map(\.measurement), [.unmeasured])
    }

    // MARK: - Selection

    func testToggleSelection_addsThenRemovesId() {
        let vm = MaintenanceViewModel(engine: MockEmeraldEngine())

        vm.toggleSelection("daily-maintenance")
        XCTAssertEqual(vm.selectedTasks, ["daily-maintenance"])

        vm.toggleSelection("daily-maintenance")
        XCTAssertTrue(vm.selectedTasks.isEmpty)
    }

    func testToggleSelectAll_addsMissingThenClearsAll() {
        let vm = MaintenanceViewModel(engine: MockEmeraldEngine())
        let allIds: Set<String> = ["a", "b", "c"]

        vm.toggleSelectAll(allIds)
        XCTAssertEqual(vm.selectedTasks, allIds, "First toggle on a partially-empty set must select everything")

        vm.toggleSelectAll(allIds)
        XCTAssertTrue(vm.selectedTasks.isEmpty, "Second toggle while everything is selected must clear the subset")
    }

    func testToggleSelectAll_emptySet_isNoOp() {
        let vm = MaintenanceViewModel(engine: MockEmeraldEngine())
        vm.selectedTasks = ["preset"]

        vm.toggleSelectAll([])

        XCTAssertEqual(vm.selectedTasks, ["preset"], "Empty input must not wipe an unrelated existing selection")
    }

    // MARK: - Confirmation routing

    func testRequestRun_singleTask_recordsTaskAndOpensDialog() {
        let vm = MaintenanceViewModel(engine: MockEmeraldEngine())
        let task = makeTask(id: "free-up-ram")

        vm.requestRun(task)

        XCTAssertEqual(vm.runSingleTask?.id, "free-up-ram")
        XCTAssertTrue(vm.showRunConfirmation)
    }

    func testRequestRun_batch_clearsAnyPriorSingleTask() {
        let vm = MaintenanceViewModel(engine: MockEmeraldEngine())
        vm.runSingleTask = makeTask(id: "stale")

        vm.requestRun(nil)

        XCTAssertNil(vm.runSingleTask, "Switching from single to batch path must clear the prior single-task scoping")
        XCTAssertTrue(vm.showRunConfirmation)
    }

    func testCancelConfirmation_clearsSingleTask() {
        let vm = MaintenanceViewModel(engine: MockEmeraldEngine())
        vm.runSingleTask = makeTask(id: "x")

        vm.cancelConfirmation()

        XCTAssertNil(vm.runSingleTask)
    }

    // MARK: - Execution

    func testExecuteTasks_singleTask_runsOnceAndCompletes() async {
        let mock = MockEmeraldEngine()
        mock.executePerformanceTaskResult = .success(makeResult())
        let vm = MaintenanceViewModel(engine: mock)
        let task = makeTask(id: "free-up-ram", performanceTask: .freeUpMemory)
        vm.runSingleTask = task

        await vm.executeTasks(allTasks: [])

        XCTAssertEqual(mock.executePerformanceTaskInvocations, 1)
        XCTAssertEqual(mock.executePerformanceTaskLastTask, .freeUpMemory)
        XCTAssertEqual(vm.executionResults.count, 1)
        XCTAssertEqual(vm.flowState, .completed)
        XCTAssertNil(vm.runSingleTask, "runSingleTask must be cleared after the dialog hand-off so the next batch run is clean")
    }

    func testExecuteTasks_batchTasks_runsAllInSelection() async {
        let mock = MockEmeraldEngine()
        mock.executePerformanceTaskResult = .success(makeResult())
        let vm = MaintenanceViewModel(engine: mock)
        let tasks = [
            makeTask(id: "a", performanceTask: .freeUpMemory),
            makeTask(id: "b", performanceTask: .flushDnsCache),
            makeTask(id: "c", performanceTask: .freeUpMemory)
        ]
        vm.selectedTasks = ["a", "c"] // skip b

        await vm.executeTasks(allTasks: tasks)

        XCTAssertEqual(mock.executePerformanceTaskInvocations, 2, "Only the selected v1 tasks must run, not every catalogue entry")
        XCTAssertEqual(vm.executionResults.count, 2)
        XCTAssertEqual(vm.flowState, .completed)
    }

    func testExecuteTasks_emptySelection_isNoOpAndStaysIdle() async {
        let mock = MockEmeraldEngine()
        let vm = MaintenanceViewModel(engine: mock)
        // Neither runSingleTask nor selectedTasks set
        XCTAssertEqual(vm.flowState, .idle)

        await vm.executeTasks(allTasks: [makeTask(id: "x")])

        XCTAssertEqual(mock.executePerformanceTaskInvocations, 0)
        XCTAssertEqual(vm.flowState, .idle, "Empty selection must not flip the screen into running/completed")
    }

    func testExecuteTasks_transportFailureDoesNotFabricateRustResult() async {
        struct ActionFailure: LocalizedError {
            var errorDescription: String? { "stub-permission-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.executePerformanceTaskResult = .failure(ActionFailure())
        let vm = MaintenanceViewModel(engine: mock)
        let task = makeTask(id: "needs-admin", title: "Free Up Memory", performanceTask: .freeUpMemory)
        vm.runSingleTask = task

        await vm.executeTasks(allTasks: [])

        XCTAssertTrue(vm.executionResults.isEmpty, "Only Rust-returned records may populate typed task outcomes")
        XCTAssertEqual(vm.errorMessage, "Performance helper could not be reached")
        XCTAssertEqual(vm.flowState, .error, "Transport failure is screen state, not a fabricated Rust task result")
    }

    func testMaintenanceTaskStoresRequiredTypedPerformanceIdentity() {
        XCTAssertEqual(makeTask(id: "memory", performanceTask: .freeUpMemory).performanceTask, .freeUpMemory)
        XCTAssertEqual(makeTask(id: "dns", performanceTask: .flushDnsCache).performanceTask, .flushDnsCache)
    }

    func testExecuteTasks_preservesDeniedAndUnmeasuredFacts() async {
        let mock = MockEmeraldEngine()
        mock.executePerformanceTaskResult = .success(makeResult(
            status: .permissionDenied,
            measurement: .unmeasured,
            freedBytes: nil
        ))
        let vm = MaintenanceViewModel(engine: mock)
        vm.runSingleTask = makeTask(id: "free-up-ram", performanceTask: .freeUpMemory)

        await vm.executeTasks(allTasks: [])

        XCTAssertEqual(vm.executionResults.first?.status, .permissionDenied)
        XCTAssertEqual(vm.executionResults.first?.measurement, .unmeasured)
        XCTAssertNil(vm.executionResults.first?.freedBytes)
    }

    func testCancelExecution_forwardsCancellationToRustToken() async {
        let mock = MockEmeraldEngine()
        mock.executePerformanceTaskResult = .success(makeResult(status: .cancelled))
        mock.executePerformanceTaskBeforeReturn = {
            try? await Task.sleep(nanoseconds: 100_000_000)
        }
        let vm = MaintenanceViewModel(engine: mock)
        vm.runSingleTask = makeTask(id: "free-up-ram", performanceTask: .freeUpMemory)
        let execution = Task { await vm.executeTasks(allTasks: []) }
        while mock.executePerformanceTaskInvocations == 0 { await Task.yield() }

        vm.cancelExecution()
        await execution.value

        XCTAssertTrue(mock.executePerformanceTaskLastCancelToken?.isCancelled() == true)
        XCTAssertEqual(vm.executionResults.first?.status, .cancelled)
    }

    // MARK: - Reset paths

    func testResetToIdle_clearsResultsAndSelection() {
        let vm = MaintenanceViewModel(engine: MockEmeraldEngine())
        vm.executionResults = [makeResult(taskName: "Daily Maintenance")]
        vm.selectedTasks = ["a", "b"]
        vm.flowState = .completed

        vm.resetToIdle()

        XCTAssertTrue(vm.executionResults.isEmpty)
        XCTAssertTrue(vm.selectedTasks.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }

    func testResetForRunAgain_reselectsTasksFromPreviousResults() {
        let vm = MaintenanceViewModel(engine: MockEmeraldEngine())
        let allTasks = [
            makeTask(id: "a", title: "Daily Maintenance"),
            makeTask(id: "b", title: "Free Up RAM"),
            makeTask(id: "c", title: "Flush DNS Cache")
        ]
        vm.executionResults = [
            makeResult(taskName: "Daily Maintenance"),
            makeResult(task: .flushDnsCache, taskName: "Flush DNS Cache")
        ]
        vm.flowState = .completed

        vm.resetForRunAgain(allTasks: allTasks)

        XCTAssertEqual(vm.selectedTasks, ["a", "c"], "Run-again must re-select exactly the tasks that just ran")
        XCTAssertTrue(vm.executionResults.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }

    func testDismissError_clearsErrorAndReturnsToIdle() {
        let vm = MaintenanceViewModel(engine: MockEmeraldEngine())
        vm.errorMessage = "boom"
        vm.flowState = .error

        vm.dismissError()

        XCTAssertNil(vm.errorMessage)
        XCTAssertEqual(vm.flowState, .idle)
    }

    // MARK: - Fixture helpers

    private func makeTask(
        id: String,
        title: String = "Stub",
        performanceTask: FfiPerformanceTask = .freeUpMemory
    ) -> MaintenanceTask {
        MaintenanceTask(
            id: id,
            title: title,
            description: "stub description",
            icon: "wrench",
            category: .routine,
            requiresAdmin: false,
            performanceTask: performanceTask
        )
    }

    private func makeResult(
        task: FfiPerformanceTask = .freeUpMemory,
        taskName: String = "Free Up Memory",
        status: FfiPerformanceStatus = .completed,
        measurement: FfiPerformanceMeasurement = .unmeasured,
        freedBytes: UInt64? = nil
    ) -> FfiPerformanceResult {
        FfiPerformanceResult(
            task: task,
            taskName: taskName,
            status: status,
            measurement: measurement,
            message: "",
            beforeBytes: nil,
            afterBytes: nil,
            freedBytes: freedBytes,
            steps: []
        )
    }
}
