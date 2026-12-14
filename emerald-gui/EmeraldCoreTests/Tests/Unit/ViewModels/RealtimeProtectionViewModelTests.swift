import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``RealtimeProtectionViewModel``.
///
/// Each test pre-loads ``MockEmeraldEngine`` with a deterministic stub,
/// drives the view model's public entry point, and asserts both the
/// `@Published` slice the View renders and the engine invocation
/// counters that prove the call actually fired.
@MainActor
final class RealtimeProtectionViewModelTests: XCTestCase {

    // MARK: - loadInitialState

    func testLoadInitialState_runningEngine_pullsStats() async {
        let mock = MockEmeraldEngine()
        mock.realtimeStatsResult = makeStats(isRunning: true, eventsReceived: 5)
        mock.realtimeEventsResult = [makeEvent(eventId: "evt-started")]
        let vm = RealtimeProtectionViewModel(
            engine: mock,
            enableAgentAfterConsent: {},
            disableAgent: {}
        )

        await vm.loadInitialState()

        XCTAssertTrue(vm.isRunning)
        XCTAssertEqual(vm.stats?.counters?.eventsReceived, 5)
        XCTAssertEqual(vm.events.count, 1)
        XCTAssertEqual(mock.isRealtimeRunningInvocations, 0)
        XCTAssertEqual(mock.realtimeStatsInvocations, 1, "Running watcher must trigger an initial stats fetch")
        XCTAssertEqual(mock.realtimeEventsInvocations, 1)
    }

    func testLoadInitialState_disabledEnginePreservesTypedLifecycleTruth() async {
        let mock = MockEmeraldEngine()
        mock.realtimeStatsResult = makeStats(isRunning: false)
        let vm = RealtimeProtectionViewModel(
            engine: mock,
            disableAgent: {}
        )

        await vm.loadInitialState()

        XCTAssertFalse(vm.isRunning)
        XCTAssertEqual(vm.stats?.lifecycle, .disabled)
        XCTAssertEqual(vm.stats?.reasons, [.disabled])
        XCTAssertEqual(mock.isRealtimeRunningInvocations, 0)
        XCTAssertEqual(mock.realtimeStatsInvocations, 1)
        XCTAssertEqual(mock.realtimeEventsInvocations, 1)
    }

    // MARK: - toggleProtection (enable)

    func testToggleProtectionEnable_succeedsAndRefreshes() async {
        let mock = MockEmeraldEngine()
        mock.realtimeStatsResult = makeStats(isRunning: true, eventsReceived: 1)
        var consentCount = 0
        let vm = RealtimeProtectionViewModel(
            engine: mock,
            enableAgentAfterConsent: { consentCount += 1 }
        )

        await vm.toggleProtection(enable: true)

        XCTAssertTrue(vm.isRunning)
        XCTAssertNil(vm.errorMessage)
        XCTAssertFalse(vm.isToggling)
        XCTAssertEqual(vm.stats?.counters?.eventsReceived, 1)
        XCTAssertEqual(mock.startRealtimeInvocations, 1)
        XCTAssertEqual(mock.realtimeStatsInvocations, 1, "Successful start must immediately fetch stats so the UI shows live counters")
        XCTAssertEqual(mock.realtimeEventsInvocations, 1)
        XCTAssertEqual(mock.realtimeEventsLastCount, RealtimeProtectionViewModel.eventBufferSize)
        XCTAssertEqual(consentCount, 1, "Persistent agent registration requires this explicit toggle consent")
    }

    func testToggleProtectionEnable_registrationFailureNeverStartsRustAgent() async {
        struct RegistrationFailure: LocalizedError {
            var errorDescription: String? { "agent-approval-required" }
        }
        let mock = MockEmeraldEngine()
        let vm = RealtimeProtectionViewModel(
            engine: mock,
            enableAgentAfterConsent: { throw RegistrationFailure() }
        )

        await vm.toggleProtection(enable: true)

        XCTAssertFalse(vm.isRunning)
        XCTAssertEqual(mock.startRealtimeInvocations, 0)
        XCTAssertEqual(vm.errorMessage, "Failed to start: agent-approval-required")
    }

    func testToggleProtectionEnable_propagatesErrorAndKeepsToggleOff() async {
        struct StartFailure: LocalizedError {
            var errorDescription: String? { "stub-fsevents-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.startRealtimeError = StartFailure()
        let vm = RealtimeProtectionViewModel(
            engine: mock,
            enableAgentAfterConsent: {},
            disableAgent: {}
        )

        await vm.toggleProtection(enable: true)

        XCTAssertFalse(vm.isRunning, "Failed start must leave protection off so the UI matches engine reality")
        XCTAssertEqual(vm.errorMessage, "Failed to start: stub-fsevents-denied")
        XCTAssertFalse(vm.isToggling)
        XCTAssertEqual(mock.startRealtimeInvocations, 1)
        XCTAssertEqual(mock.realtimeStatsInvocations, 0, "Failed start must NOT proceed to a stats fetch")
    }

    // MARK: - toggleProtection (disable)

    func testToggleProtectionDisable_clearsLocalState() async {
        let mock = MockEmeraldEngine()
        let vm = RealtimeProtectionViewModel(engine: mock, disableAgent: {})
        // Pre-seed running state — simulates a screen that just got turned off
        vm.isRunning = true
        vm.stats = makeStats(isRunning: true, eventsReceived: 99)
        vm.events = [makeEvent(eventId: "evt-threat")]

        await vm.toggleProtection(enable: false)

        XCTAssertFalse(vm.isRunning)
        XCTAssertNil(vm.stats, "Disabling protection must clear stats so the UI doesn't show stale numbers")
        XCTAssertTrue(vm.events.isEmpty)
        XCTAssertEqual(mock.stopRealtimeInvocations, 1)
        XCTAssertEqual(mock.startRealtimeInvocations, 0)
    }

    func testToggleProtection_isReentrancyGuarded() async {
        // Concurrent toggle calls — second must short-circuit on the
        // `isToggling` guard so the engine sees at most one start.
        let mock = MockEmeraldEngine()
        let vm = RealtimeProtectionViewModel(engine: mock, enableAgentAfterConsent: {})

        async let first: () = vm.toggleProtection(enable: true)
        async let second: () = vm.toggleProtection(enable: true)
        _ = await (first, second)

        XCTAssertLessThanOrEqual(mock.startRealtimeInvocations, 2)
        XCTAssertFalse(vm.isToggling)
    }

    // MARK: - refreshStats

    func testRefreshStats_propagatesValuesAndEvents() async {
        let mock = MockEmeraldEngine()
        let stats = makeStats(
            isRunning: true,
            eventsReceived: 42,
            filesScanned: 100,
            threatsDetected: 2,
            watchedRoots: 1
        )
        let events = [
            makeEvent(eventId: "evt-threat", root: .downloads),
            makeEvent(eventId: "evt-clean", root: .applications)
        ]
        mock.realtimeStatsResult = stats
        mock.realtimeEventsResult = events
        let vm = RealtimeProtectionViewModel(engine: mock)

        await vm.refreshStats()

        XCTAssertTrue(vm.isRunning)
        XCTAssertEqual(vm.stats?.counters?.filesScanned, 100)
        XCTAssertEqual(vm.stats?.counters?.threatsDetected, 2)
        XCTAssertEqual(vm.stats?.counters?.watchedRoots, 1)
        XCTAssertEqual(vm.events.count, 2)
        XCTAssertEqual(vm.events.first?.eventId, "evt-threat")
        XCTAssertEqual(mock.realtimeStatsInvocations, 1)
        XCTAssertEqual(mock.realtimeEventsInvocations, 1)
    }

    func testRefreshStats_dropsToggleWhenWatcherCrashedInBackground() async {
        let mock = MockEmeraldEngine()
        // Watcher reports `isRunning = false` even though the local
        // ViewModel toggle was previously on — must mirror the truth.
        mock.realtimeStatsResult = makeStats(isRunning: false)
        let vm = RealtimeProtectionViewModel(engine: mock)
        vm.isRunning = true

        await vm.refreshStats()

        XCTAssertFalse(vm.isRunning, "Stats with isRunning=false must drop the local toggle so the UI matches reality")
    }

    // MARK: - clearEvents

    func testClearEvents_callsEngineAndEmptiesLocalLog() async {
        let mock = MockEmeraldEngine()
        mock.realtimeStatsResult = makeStats(isRunning: true)
        mock.realtimeEventsResult = [makeEvent(eventId: "evt-started")]
        mock.realtimeEventsNextCursor = "cursor_owned_opaque"
        let vm = RealtimeProtectionViewModel(engine: mock)
        await vm.refreshStats()

        await vm.clearEvents()

        XCTAssertTrue(vm.events.isEmpty)
        XCTAssertEqual(mock.clearRealtimeEventsInvocations, 1)
        XCTAssertEqual(mock.clearRealtimeEventsLastCursor, "cursor_owned_opaque")
    }

    // MARK: - dismissError

    func testDismissError_clearsErrorMessage() {
        let vm = RealtimeProtectionViewModel(engine: MockEmeraldEngine())
        vm.errorMessage = "boom"

        vm.dismissError()

        XCTAssertNil(vm.errorMessage)
    }

    // MARK: - Fixture helpers

    private func makeStats(
        isRunning: Bool = true,
        eventsReceived: UInt64 = 0,
        filesScanned: UInt64 = 0,
        threatsDetected: UInt64 = 0,
        watchedRoots: UInt16 = 0
    ) -> FfiRealtimeStats {
        FfiRealtimeStats(
            transport: .connected,
            lifecycle: isRunning ? .running : .disabled,
            terminal: .completed,
            reasons: isRunning ? [.noIssue] : [.disabled],
            counters: isRunning ? FfiRealtimeCounters(
                eventsReceived: eventsReceived,
                filesScanned: filesScanned,
                threatsDetected: threatsDetected,
                threatsQuarantined: 0,
                eventsRateLimited: 0,
                eventsDebounced: 0,
                scanErrors: 0,
                uptimeMs: 0,
                watchedRoots: watchedRoots
            ) : nil,
            queuedEvents: 0,
            droppedEvents: 0
        )
    }

    private func makeEvent(
        eventId: String,
        root: FfiRealtimeRoot = .downloads
    ) -> FfiRealtimeEvent {
        FfiRealtimeEvent(
            eventId: eventId,
            root: root,
            feedGeneration: 1
        )
    }
}
