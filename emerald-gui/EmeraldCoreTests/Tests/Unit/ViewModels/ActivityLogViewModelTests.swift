import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``ActivityLogViewModel``.
///
/// Covers: load happy path / failure, client-side aggregation (totals +
/// per-kind breakdown from the single events read), range selection + reload
/// (passing the right day window) + same-range no-op, breakdown ordering, clear
/// gating + success (reload to empty) + re-entrancy + failure.
@MainActor
final class ActivityLogViewModelTests: XCTestCase {

    // MARK: - Load + aggregation

    func testLoad_populatesEventsAndAggregatesTotals() async {
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .success([
            event("screenshots", label: "Screenshots", bytes: 1_000, items: 3, timestamp: 200),
            event("system_junk", label: "System Junk", bytes: 5_000, items: 40, timestamp: 100)
        ])
        let vm = ActivityLogViewModel(engine: mock)

        await vm.load()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.events.count, 2)
        // Totals are aggregated client-side from the single events read.
        XCTAssertEqual(vm.eventCount, 2)
        XCTAssertEqual(vm.totalBytesFreed, 6_000)
        XCTAssertEqual(vm.totalItemsRemoved, 43)
        XCTAssertFalse(vm.isEmpty)
        XCTAssertEqual(mock.scanActivityLogLastDays, 30, "Default range is 30 days")
    }

    func testLoad_empty_landsLoadedEmpty() async {
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .success([])
        let vm = ActivityLogViewModel(engine: mock)

        await vm.load()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.isEmpty)
        XCTAssertEqual(vm.totalBytesFreed, 0)
        XCTAssertEqual(vm.eventCount, 0)
        XCTAssertTrue(vm.breakdown.isEmpty)
    }

    func testLoad_failure_landsInError() async {
        struct LoadFailure: LocalizedError {
            var errorDescription: String? { "stub-log-read-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .failure(LoadFailure())
        let vm = ActivityLogViewModel(engine: mock)

        await vm.load()

        XCTAssertEqual(vm.flowState, .error("Something went wrong. Try again."))
        XCTAssertTrue(vm.events.isEmpty)
    }

    // MARK: - Breakdown

    func testBreakdown_aggregatesByKind_sortedByBytesThenKind() async {
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .success([
            event("screenshots", label: "S", bytes: 1_000, items: 1, timestamp: 5),
            event("system_junk", label: "J1", bytes: 3_000, items: 10, timestamp: 4),
            event("system_junk", label: "J2", bytes: 2_000, items: 5, timestamp: 3),
            event("dev_junk", label: "D", bytes: 2_000, items: 2, timestamp: 2)
        ])
        let vm = ActivityLogViewModel(engine: mock)

        await vm.load()

        // system_junk: 2 events, 5_000 bytes; dev_junk: 2_000; screenshots: 1_000.
        // Ties on bytes break by kind ascending (dev_junk before screenshots... but
        // here dev_junk 2_000 vs screenshots 1_000, no tie). system_junk leads.
        XCTAssertEqual(vm.breakdown.map(\.kind), ["system_junk", "dev_junk", "screenshots"])
        let systemJunk = vm.breakdown.first { $0.kind == "system_junk" }
        XCTAssertEqual(systemJunk?.count, 2)
        XCTAssertEqual(systemJunk?.bytesFreed, 5_000)
        // Kinds are unique by construction (one entry per grouping key).
        XCTAssertEqual(Set(vm.breakdown.map(\.kind)).count, vm.breakdown.count)
    }

    func testBreakdown_tieOnBytes_breaksByKindAscending() async {
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .success([
            event("screenshots", label: "S", bytes: 2_000, items: 1, timestamp: 2),
            event("dev_junk", label: "D", bytes: 2_000, items: 1, timestamp: 1)
        ])
        let vm = ActivityLogViewModel(engine: mock)

        await vm.load()

        XCTAssertEqual(vm.breakdown.map(\.kind), ["dev_junk", "screenshots"], "Equal bytes tie-break by kind ascending")
    }

    // MARK: - Range

    func testSelectRange_changesWindowAndReloads() async {
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .success([])
        let vm = ActivityLogViewModel(engine: mock)
        await vm.load()

        await vm.selectRange(.all)

        XCTAssertEqual(vm.range, .all)
        XCTAssertEqual(mock.scanActivityLogLastDays, 36500, "The 'all' window uses a century of days")
        XCTAssertEqual(mock.scanActivityLogInvocations, 2)
    }

    func testSelectRange_sameRange_isNoOp() async {
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .success([])
        let vm = ActivityLogViewModel(engine: mock)
        await vm.load()

        await vm.selectRange(.month) // already .month

        XCTAssertEqual(mock.scanActivityLogInvocations, 1, "Re-selecting the current range must not reload")
    }

    // MARK: - Clear

    func testRequestClear_empty_doesNotOpenDialog() async {
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .success([])
        let vm = ActivityLogViewModel(engine: mock)
        await vm.load()

        vm.requestClear()

        XCTAssertFalse(vm.showClearConfirmation)
    }

    func testRequestClear_withHistory_opensDialog() async {
        let vm = await loadedVM(events: [event("a", label: "A", bytes: 1, items: 1, timestamp: 1)])

        vm.requestClear()

        XCTAssertTrue(vm.showClearConfirmation)
    }

    func testClearHistory_success_reloadsToEmpty() async {
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .success([event("a", label: "A", bytes: 10, items: 1, timestamp: 1)])
        let vm = ActivityLogViewModel(engine: mock)
        await vm.load()
        XCTAssertFalse(vm.isEmpty)
        // After clearing, the engine reports an empty log.
        mock.clearActivityLogResult = .success(())
        mock.scanActivityLogResult = .success([])

        await vm.clearHistory()

        XCTAssertEqual(mock.clearActivityLogInvocations, 1)
        XCTAssertTrue(vm.isEmpty, "After clearing, the timeline must reload empty")
        XCTAssertEqual(vm.totalBytesFreed, 0)
    }

    func testClearHistory_reentrancyGuard_dropsSecondConcurrentClear() async {
        let mock = MockEmeraldEngine()
        let vm = ActivityLogViewModel(engine: mock)
        vm.isClearing = true // simulate an in-flight clear

        await vm.clearHistory()

        XCTAssertEqual(mock.clearActivityLogInvocations, 0, "Re-entrant clear must short-circuit")
    }

    func testClearHistory_failure_landsInError() async {
        struct ClearFailure: LocalizedError {
            var errorDescription: String? { "stub-clear-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .success([event("a", label: "A", bytes: 1, items: 1, timestamp: 1)])
        let vm = ActivityLogViewModel(engine: mock)
        await vm.load()
        mock.clearActivityLogResult = .failure(ClearFailure())

        await vm.clearHistory()

        XCTAssertEqual(vm.flowState, .error("Something went wrong. Try again."))
    }

    // MARK: - Fixtures

    private func event(
        _ kind: String,
        label: String,
        bytes: UInt64,
        items: UInt64,
        timestamp: UInt64
    ) -> FfiActivityEvent {
        FfiActivityEvent(timestamp: timestamp, kind: kind, label: label, bytesFreed: bytes, itemsRemoved: items,
                         bytesReadyToReclaim: 0)
    }

    private func loadedVM(events: [FfiActivityEvent]) async -> ActivityLogViewModel {
        let mock = MockEmeraldEngine()
        mock.scanActivityLogResult = .success(events)
        let vm = ActivityLogViewModel(engine: mock)
        await vm.load()
        return vm
    }
}
