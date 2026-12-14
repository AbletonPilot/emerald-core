import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction and category-selection coverage for
/// ``PrivacyTracesViewModel``.
///
/// Covers: scan success (pre-selects every item), scan failure, category-level
/// selection (full / partial / toggle), item-level toggle, select-all/clear,
/// selected-bytes math, confirmation gating, cleanup success/failure (path +
/// dry-run propagation), and restart.
@MainActor
final class PrivacyTracesViewModelTests: XCTestCase {

    private func item(_ path: String, size: UInt64, label: String = "x") -> FfiPrivacyTraceItem {
        FfiPrivacyTraceItem(path: path, size: size, label: label)
    }

    private func category(_ id: String, _ items: [FfiPrivacyTraceItem]) -> FfiPrivacyTraceCategory {
        FfiPrivacyTraceCategory(id: id, items: items, totalSize: items.reduce(0) { $0 + $1.size })
    }

    private func result(_ categories: [FfiPrivacyTraceCategory]) -> FfiPrivacyTraceResult {
        FfiPrivacyTraceResult(
            categories: categories,
            totalSize: categories.reduce(0) { $0 + $1.totalSize }
        )
    }

    private func sampleResult() -> FfiPrivacyTraceResult {
        result([
            category("recent_items", [item("/r/1", size: 100), item("/r/2", size: 200)]),
            category("app_caches", [item("/a/1", size: 1000)]),
        ])
    }

    // MARK: - startScan

    func testStartScan_success_preSelectsEveryItem() async {
        let mock = MockEmeraldEngine()
        mock.scanPrivacyTracesResult = .success(sampleResult())
        let vm = PrivacyTracesViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.totalItemCount, 3)
        XCTAssertEqual(vm.selectedPaths, ["/r/1", "/r/2", "/a/1"], "scan pre-selects everything")
        XCTAssertTrue(vm.allSelected)
        XCTAssertEqual(mock.scanPrivacyTracesInvocations, 1)
    }

    func testStartScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-scan-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.scanPrivacyTracesResult = .failure(ScanFailure())
        let vm = PrivacyTracesViewModel(engine: mock)

        await vm.startScan()

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, "Something went wrong. Try again.")
        } else {
            XCTFail("Expected .error, got \(vm.flowState)")
        }
    }

    // MARK: - Category selection

    func testToggleCategory_deselectsAndReselectsAllItems() async {
        let mock = MockEmeraldEngine()
        mock.scanPrivacyTracesResult = .success(sampleResult())
        let vm = PrivacyTracesViewModel(engine: mock)
        await vm.startScan()

        let recent = vm.categories.first { $0.id == "recent_items" }!
        XCTAssertTrue(vm.isCategorySelected(recent))

        vm.toggleCategory(recent)
        XCTAssertFalse(vm.isCategorySelected(recent))
        XCTAssertFalse(vm.selectedPaths.contains("/r/1"))
        XCTAssertFalse(vm.selectedPaths.contains("/r/2"))
        // The other category is untouched.
        XCTAssertTrue(vm.selectedPaths.contains("/a/1"))

        vm.toggleCategory(recent)
        XCTAssertTrue(vm.isCategorySelected(recent))
    }

    func testPartialSelection_reportedAndNotFullySelected() async {
        let mock = MockEmeraldEngine()
        mock.scanPrivacyTracesResult = .success(sampleResult())
        let vm = PrivacyTracesViewModel(engine: mock)
        await vm.startScan()

        let recent = vm.categories.first { $0.id == "recent_items" }!
        vm.toggleItem(path: "/r/1") // deselect one of two

        XCTAssertFalse(vm.isCategorySelected(recent))
        XCTAssertTrue(vm.isCategoryPartiallySelected(recent))
        XCTAssertFalse(vm.allSelected)
    }

    func testSelectAllThenClear() async {
        let mock = MockEmeraldEngine()
        mock.scanPrivacyTracesResult = .success(sampleResult())
        let vm = PrivacyTracesViewModel(engine: mock)
        await vm.startScan()

        vm.clearSelection()
        XCTAssertTrue(vm.selectedPaths.isEmpty)
        XCTAssertFalse(vm.hasSelection)
        XCTAssertFalse(vm.allSelected)

        vm.selectAll()
        XCTAssertEqual(vm.selectedPaths, ["/r/1", "/r/2", "/a/1"])
        XCTAssertTrue(vm.allSelected)
    }

    func testSelectedBytesTotal_sumsOnlySelected() async {
        let mock = MockEmeraldEngine()
        mock.scanPrivacyTracesResult = .success(sampleResult())
        let vm = PrivacyTracesViewModel(engine: mock)
        await vm.startScan()

        vm.selectedPaths = ["/r/2", "/a/1"]
        XCTAssertEqual(vm.selectedBytesTotal, 1200, "only selected items count")
    }

    // MARK: - Confirmation gating

    func testRequestClean_onlyShowsWhenSelectionPresent() {
        let vm = PrivacyTracesViewModel(engine: MockEmeraldEngine())

        vm.requestClean()
        XCTAssertFalse(vm.showConfirmation, "no selection → no dialog")

        vm.selectedPaths = ["/r/1"]
        vm.requestClean()
        XCTAssertTrue(vm.showConfirmation)
    }

    func testPermanentPolicyHidesTrashAndUsesTruthfulConfirmation() {
        let mock = MockEmeraldEngine()
        let vm = PrivacyTracesViewModel(engine: mock)

        XCTAssertEqual(mock.deletionPolicyLastFeature, .privacyTracesClean)
        XCTAssertFalse(vm.showsTrashSelector)
        XCTAssertTrue(vm.confirmationMessage.contains("bypasses Trash"))
    }

    func testPermanentActionAndProgressCopyNeverPromisesTrash() {
        let vm = PrivacyTracesViewModel(engine: MockEmeraldEngine())

        for copy in [vm.cleanupActionTitle, vm.cleaningMessage] {
            XCTAssertFalse(copy.localizedCaseInsensitiveContains("Trash"))
            XCTAssertTrue(copy.localizedCaseInsensitiveContains("permanent"))
        }
    }

    // MARK: - Cleanup

    func testExecuteCleanup_success_passesPathsAndLandsCompleted() async {
        let mock = MockEmeraldEngine()
        mock.cleanPrivacyTracesResult = .success(FfiPrivacyTraceCleanResult(bytesFreed: 1300, itemsCleaned: 3))
        let vm = PrivacyTracesViewModel(engine: mock)
        vm.selectedPaths = ["/r/1", "/r/2", "/a/1"]

        await vm.executeCleanup()

        if case let .completed(bytesFreed, itemsCleaned) = vm.flowState {
            XCTAssertEqual(bytesFreed, 1300)
            XCTAssertEqual(itemsCleaned, 3)
        } else {
            XCTFail("Expected .completed, got \(vm.flowState)")
        }
        XCTAssertEqual(mock.cleanPrivacyTracesInvocations, 1)
        XCTAssertEqual(mock.cleanPrivacyTracesLastPaths.map(Set.init), Set(["/r/1", "/r/2", "/a/1"]))
        XCTAssertEqual(mock.cleanPrivacyTracesLastDryRun, false, "GUI cleanup is a real removal, not a dry-run")
    }

    func testExecuteCleanup_failure_landsInError() async {
        struct CleanFailure: LocalizedError {
            var errorDescription: String? { "stub-clean-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.cleanPrivacyTracesResult = .failure(CleanFailure())
        let vm = PrivacyTracesViewModel(engine: mock)
        vm.selectedPaths = ["/r/1"]

        await vm.executeCleanup()

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, "Something went wrong. Try again.")
        } else {
            XCTFail("Expected .error, got \(vm.flowState)")
        }
    }

    // MARK: - Restart

    func testRestartFlow_resetsState() async {
        let mock = MockEmeraldEngine()
        mock.scanPrivacyTracesResult = .success(sampleResult())
        let vm = PrivacyTracesViewModel(engine: mock)
        await vm.startScan()

        vm.restartFlow()

        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedPaths.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }
}
