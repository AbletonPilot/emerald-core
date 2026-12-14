import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Unit coverage for ``TipsViewModel`` and its pure sorting helpers, exercised
/// via a ``MockEmeraldEngine``. The load-bearing logic is priority ordering and
/// the load/empty/error state machine; both are asserted without touching the
/// real Rust tips engine.
@MainActor
final class TipsViewModelTests: XCTestCase {

    // MARK: - Fixtures

    private func tip(_ priority: String, category: String = "Cleanup", title: String) -> FfiTip {
        FfiTip(
            category: category,
            title: title,
            description: "desc",
            priority: priority,
            action: "do-something"
        )
    }

    // MARK: - priorityRank (pure)

    func testPriorityRank_ordersKnownBucketsDescending() {
        XCTAssertGreaterThan(
            TipsViewModel.priorityRank("Critical"), TipsViewModel.priorityRank("High"))
        XCTAssertGreaterThan(
            TipsViewModel.priorityRank("High"), TipsViewModel.priorityRank("Medium"))
        XCTAssertGreaterThan(
            TipsViewModel.priorityRank("Medium"), TipsViewModel.priorityRank("Low"))
        // Unknown sorts below every known bucket.
        XCTAssertEqual(TipsViewModel.priorityRank("Bogus"), 0)
    }

    // MARK: - sortedByPriority (pure)

    func testSortedByPriority_highestFirstStableWithinBucket() {
        let input = [
            tip("Low", title: "low-1"),
            tip("Critical", title: "crit-1"),
            tip("Medium", title: "med-1"),
            tip("Critical", title: "crit-2"),  // same bucket as crit-1, must stay after it
            tip("High", title: "high-1"),
        ]

        let sorted = TipsViewModel.sortedByPriority(input)

        XCTAssertEqual(
            sorted.map(\.title),
            ["crit-1", "crit-2", "high-1", "med-1", "low-1"],
            "Critical→Low, preserving input order within a bucket"
        )
    }

    // MARK: - refresh: loaded

    func testRefresh_loadedSortsTipsAndSetsHealthScore() async {
        let mock = MockEmeraldEngine()
        mock.tipsReportResult = .success(
            FfiTipsReport(
                tips: [tip("Low", title: "low"), tip("Critical", title: "crit")],
                healthScore: 72
            )
        )
        let vm = TipsViewModel(engine: mock)

        await vm.refresh()

        XCTAssertEqual(vm.phase, .loaded)
        XCTAssertEqual(vm.healthScore, 72)
        XCTAssertEqual(vm.tips.map(\.title), ["crit", "low"])
        XCTAssertEqual(mock.tipsReportInvocations, 1)
    }

    // MARK: - refresh: empty

    func testRefresh_emptyReportIsLoadedWithNoTips() async {
        let mock = MockEmeraldEngine()
        mock.tipsReportResult = .success(.empty)  // healthScore 100, no tips
        let vm = TipsViewModel(engine: mock)

        await vm.refresh()

        XCTAssertEqual(vm.phase, .loaded)
        XCTAssertEqual(vm.healthScore, 100)
        XCTAssertTrue(vm.tips.isEmpty)
    }

    // MARK: - refresh: error

    func testRefresh_engineErrorSetsFailedPhase() async {
        struct TipsError: Error {}
        let mock = MockEmeraldEngine()
        mock.tipsReportResult = .failure(TipsError())
        let vm = TipsViewModel(engine: mock)

        await vm.refresh()

        guard case .failed = vm.phase else {
            return XCTFail("expected .failed, got \(vm.phase)")
        }
    }

    func testRefresh_errorPreservesPriorContent() async {
        struct TipsError: Error {}
        let mock = MockEmeraldEngine()
        mock.tipsReportResult = .success(
            FfiTipsReport(tips: [tip("High", title: "cached")], healthScore: 75)
        )
        let vm = TipsViewModel(engine: mock)

        await vm.refresh()
        XCTAssertEqual(vm.phase, .loaded)
        let cachedTitles = vm.tips.map(\.title)

        // A subsequent transient failure surfaces .failed but must keep the
        // last good tips + health score (the docstring's preservation contract).
        mock.tipsReportResult = .failure(TipsError())
        await vm.refresh()

        guard case .failed = vm.phase else {
            return XCTFail("expected .failed, got \(vm.phase)")
        }
        XCTAssertEqual(vm.tips.map(\.title), cachedTitles, "tips preserved on error")
        XCTAssertEqual(vm.healthScore, 75, "healthScore preserved on error")
    }

    // MARK: - health score clamping

    func testRefresh_clampsOutOfRangeHealthScore() async {
        let mock = MockEmeraldEngine()
        mock.tipsReportResult = .success(FfiTipsReport(tips: [], healthScore: 250))
        let vm = TipsViewModel(engine: mock)

        await vm.refresh()

        XCTAssertEqual(vm.healthScore, 100, "score is clamped to the 0–100 range")
    }
}
