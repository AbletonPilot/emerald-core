import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Unit coverage for ``NetworkMonitorViewModel`` and its pure throughput
/// helper ``ThroughputCalculator``, exercised via a ``MockEmeraldEngine``.
///
/// The view model only exposes cumulative byte totals from the engine; the
/// per-second rate is derived here on the UI side, so the load-bearing logic
/// is the snapshot-delta math. These tests inject deterministic timestamps so
/// the rate is asserted without sleeping.
@MainActor
final class NetworkMonitorViewModelTests: XCTestCase {

    // MARK: - Fixtures

    private func traffic(_ interface: String, in bytesIn: UInt64, out bytesOut: UInt64) -> FfiNetworkTraffic {
        FfiNetworkTraffic(interface: interface, bytesIn: bytesIn, bytesOut: bytesOut)
    }

    private func process(
        pid: UInt32,
        name: String,
        in bytesIn: UInt64,
        out bytesOut: UInt64
    ) -> FfiProcessNetworkUsage {
        FfiProcessNetworkUsage(
            pid: pid,
            name: name,
            bytesIn: bytesIn,
            bytesOut: bytesOut,
            bytesInDisplay: "\(bytesIn) B",
            bytesOutDisplay: "\(bytesOut) B"
        )
    }

    // MARK: - ThroughputCalculator (pure)

    func testRate_computesPerSecondDelta() {
        let rate = ThroughputCalculator.rate(
            previousIn: 1_000, previousOut: 500,
            currentIn: 5_000, currentOut: 1_500,
            elapsedSeconds: 2.0
        )
        XCTAssertEqual(rate.bytesInPerSec, 2_000, accuracy: 0.001)
        XCTAssertEqual(rate.bytesOutPerSec, 500, accuracy: 0.001)
    }

    func testRate_clampsToZeroOnCounterReset() {
        // Interface reconnect: cumulative counters go backwards.
        let rate = ThroughputCalculator.rate(
            previousIn: 9_000, previousOut: 9_000,
            currentIn: 100, currentOut: 50,
            elapsedSeconds: 2.0
        )
        XCTAssertEqual(rate.bytesInPerSec, 0)
        XCTAssertEqual(rate.bytesOutPerSec, 0)
    }

    func testRate_zeroElapsedReturnsZero() {
        let rate = ThroughputCalculator.rate(
            previousIn: 0, previousOut: 0,
            currentIn: 5_000, currentOut: 5_000,
            elapsedSeconds: 0
        )
        XCTAssertEqual(rate.bytesInPerSec, 0)
        XCTAssertEqual(rate.bytesOutPerSec, 0)
    }

    // MARK: - Initial state

    func testInitialState_isEmpty() {
        let mock = MockEmeraldEngine()
        let vm = NetworkMonitorViewModel(engine: mock)

        XCTAssertFalse(vm.hasLoaded)
        XCTAssertTrue(vm.history.isEmpty)
        XCTAssertTrue(vm.topProcesses.isEmpty)
        XCTAssertEqual(vm.current, .zero)
    }

    // MARK: - Top talkers

    func testRefresh_populatesTopProcessesAndMarksLoaded() async {
        let mock = MockEmeraldEngine()
        mock.topNetworkProcessesResult = [
            process(pid: 42, name: "Safari", in: 9_000, out: 1_000),
            process(pid: 7, name: "Dropbox", in: 2_000, out: 8_000),
        ]
        let vm = NetworkMonitorViewModel(engine: mock)

        await vm.refresh()

        XCTAssertTrue(vm.hasLoaded)
        XCTAssertEqual(vm.topProcesses.count, 2)
        XCTAssertEqual(vm.topProcesses.first?.name, "Safari")
        XCTAssertEqual(mock.topNetworkProcessesLastLimit, NetworkMonitorViewModel.processLimit)
    }

    // MARK: - Throughput integration (two snapshots)

    func testRefresh_firstCallSeedsBaselineWithoutSample() async {
        let mock = MockEmeraldEngine()
        mock.interfaceTrafficResult = [traffic("en0", in: 1_000, out: 500)]
        let vm = NetworkMonitorViewModel(engine: mock)

        await vm.refresh(now: Date(timeIntervalSince1970: 1_000))

        // A rate needs two snapshots — the first refresh only seeds.
        XCTAssertTrue(vm.history.isEmpty)
        XCTAssertEqual(vm.current, .zero)
        XCTAssertTrue(vm.hasLoaded)
    }

    func testRefresh_secondCallDerivesThroughputAcrossInterfaces() async {
        let mock = MockEmeraldEngine()
        // Two interfaces — totals must be summed before diffing.
        mock.enqueueInterfaceTraffic([
            traffic("en0", in: 1_000, out: 500),
            traffic("en1", in: 0, out: 0),
        ])
        mock.enqueueInterfaceTraffic([
            traffic("en0", in: 5_000, out: 1_500),
            traffic("en1", in: 0, out: 0),
        ])
        let vm = NetworkMonitorViewModel(engine: mock)

        let t0 = Date(timeIntervalSince1970: 1_000)
        await vm.refresh(now: t0)
        await vm.refresh(now: t0.addingTimeInterval(2))

        // (5000 - 1000) / 2s = 2000 B/s in; (1500 - 500) / 2s = 500 B/s out.
        XCTAssertEqual(vm.current.bytesInPerSec, 2_000, accuracy: 0.001)
        XCTAssertEqual(vm.current.bytesOutPerSec, 500, accuracy: 0.001)
        XCTAssertEqual(vm.history.count, 1)
    }

    // MARK: - History window cap

    func testRefresh_historyIsCappedAtMax() async {
        let mock = MockEmeraldEngine()
        mock.interfaceTrafficResult = [traffic("en0", in: 1_000, out: 1_000)]
        let vm = NetworkMonitorViewModel(engine: mock)

        // First refresh seeds, then maxHistory + 5 produce samples.
        let base = Date(timeIntervalSince1970: 1_000)
        for i in 0...(NetworkMonitorViewModel.maxHistory + 5) {
            await vm.refresh(now: base.addingTimeInterval(Double(i)))
        }

        XCTAssertEqual(vm.history.count, NetworkMonitorViewModel.maxHistory)
    }

    func testRefresh_historyKeepsChronologicalOrder() async {
        let mock = MockEmeraldEngine()
        mock.interfaceTrafficResult = [traffic("en0", in: 1_000, out: 1_000)]
        let vm = NetworkMonitorViewModel(engine: mock)

        let base = Date(timeIntervalSince1970: 1_000)
        for i in 0...(NetworkMonitorViewModel.maxHistory + 3) {
            await vm.refresh(now: base.addingTimeInterval(Double(i)))
        }

        // FIFO trim from the front → ids stay strictly ascending (oldest first).
        let ids = vm.history.map(\.id)
        XCTAssertEqual(ids, ids.sorted(), "history must stay oldest→newest")
        let contiguous = Array(stride(from: ids.first!, through: ids.last!, by: 1))
        XCTAssertEqual(ids, contiguous, "history ids must be contiguous (no gaps / reordering)")
    }

    // MARK: - Asymmetric counter reset (pure)

    func testRate_clampsResetDirectionIndependently() {
        // RX counter resets (reconnect) while TX keeps climbing — each
        // direction must clamp independently, not poison the other.
        let rate = ThroughputCalculator.rate(
            previousIn: 9_000, previousOut: 500,
            currentIn: 100, currentOut: 1_500,
            elapsedSeconds: 2.0
        )
        XCTAssertEqual(rate.bytesInPerSec, 0, "reset direction clamps to 0")
        XCTAssertEqual(rate.bytesOutPerSec, 500, accuracy: 0.001, "normal direction unaffected")
    }

    // MARK: - Top talkers replacement (not append)

    func testRefresh_replacesTopProcessesNotAppend() async {
        let mock = MockEmeraldEngine()
        mock.topNetworkProcessesResult = [process(pid: 42, name: "Safari", in: 9_000, out: 1_000)]
        let vm = NetworkMonitorViewModel(engine: mock)

        await vm.refresh()
        XCTAssertEqual(vm.topProcesses.map(\.name), ["Safari"])

        // A different app becomes the top talker — the list must be replaced,
        // not accumulated.
        mock.topNetworkProcessesResult = [
            process(pid: 99, name: "Chrome", in: 4_000, out: 2_000),
            process(pid: 5, name: "Firefox", in: 1_000, out: 1_000),
        ]
        await vm.refresh()
        XCTAssertEqual(vm.topProcesses.count, 2)
        XCTAssertEqual(vm.topProcesses.map(\.name), ["Chrome", "Firefox"])
    }

    // MARK: - Per-interface throughput on interface toggle (HIGH-fix regression)

    func testRefresh_interfaceSwapDoesNotMaskNewInterfaceThroughput() async {
        let mock = MockEmeraldEngine()
        // Tick 1: only en0, busy. Tick 2: en0 gone, en1 appears, then
        // tick 3: en1 advances. The summed-counter approach would clamp the
        // aggregate drop to 0; per-interface deltas must report en1's rate.
        mock.enqueueInterfaceTraffic([traffic("en0", in: 100_000, out: 100_000)])
        mock.enqueueInterfaceTraffic([traffic("en1", in: 1_000, out: 1_000)])
        mock.enqueueInterfaceTraffic([traffic("en1", in: 5_000, out: 3_000)])
        let vm = NetworkMonitorViewModel(engine: mock)

        let t0 = Date(timeIntervalSince1970: 1_000)
        await vm.refresh(now: t0)                          // seed en0
        await vm.refresh(now: t0.addingTimeInterval(2))    // en0→en1 swap: new iface, no baseline yet → 0
        XCTAssertEqual(vm.current.bytesInPerSec, 0, "swap tick has no en1 baseline yet")

        await vm.refresh(now: t0.addingTimeInterval(4))    // en1 advances 1000→5000, 1000→3000 over 2s
        XCTAssertEqual(vm.current.bytesInPerSec, 2_000, accuracy: 0.001)
        XCTAssertEqual(vm.current.bytesOutPerSec, 1_000, accuracy: 0.001)
    }
}
