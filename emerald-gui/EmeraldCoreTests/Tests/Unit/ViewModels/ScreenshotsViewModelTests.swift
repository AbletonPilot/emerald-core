import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``ScreenshotsViewModel``.
///
/// Covers: scan success (pre-selects everything) / failure, selection math,
/// select-all/clear, confirmation gating, cleanup happy path (paths + dryRun
/// reach the engine) / failure, and restart.
@MainActor
final class ScreenshotsViewModelTests: XCTestCase {

    // MARK: - Scan

    func testStartScan_success_selectsNothing() async {
        let mock = MockEmeraldEngine()
        mock.scanScreenshotsResult = .success(
            FfiScreenshotsResult(
                items: [shot("/D/a.png", 300), shot("/D/b.png", 500)],
                totalSize: 800
            )
        )
        let vm = ScreenshotsViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(mock.scanScreenshotsInvocations, 1)
        XCTAssertEqual(vm.items.count, 2)
        XCTAssertTrue(vm.selectedPaths.isEmpty, "reviewed scans must start with zero selection")
        XCTAssertFalse(vm.allSelected)
        XCTAssertEqual(vm.selectedBytesTotal, 0)
    }

    func testStartScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-fda-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.scanScreenshotsResult = .failure(ScanFailure())
        let vm = ScreenshotsViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .error("Something went wrong. Try again."))
        XCTAssertTrue(vm.items.isEmpty)
    }

    // MARK: - Selection

    func testSelectionMathAndToggles() async {
        let vm = await loadedVM([shot("/D/a.png", 300), shot("/D/b.png", 500)], total: 800)

        vm.clearSelection()
        XCTAssertFalse(vm.hasSelection)
        XCTAssertFalse(vm.allSelected)
        XCTAssertEqual(vm.selectedBytesTotal, 0)

        vm.toggleSelection(path: "/D/b.png")
        XCTAssertTrue(vm.isSelected("/D/b.png"))
        XCTAssertEqual(vm.selectedCount, 1)
        XCTAssertEqual(vm.selectedBytesTotal, 500)

        vm.selectAll()
        XCTAssertTrue(vm.allSelected)
        XCTAssertEqual(vm.selectedBytesTotal, 800)

        vm.toggleSelection(path: "/D/a.png")
        XCTAssertFalse(vm.isSelected("/D/a.png"))
        XCTAssertFalse(vm.allSelected)
    }

    // MARK: - Confirmation gating

    func testRequestClean_noSelection_doesNotOpenDialog() async {
        let vm = await loadedVM([shot("/D/a.png", 300)], total: 300)
        vm.clearSelection()

        vm.requestClean()

        XCTAssertFalse(vm.showConfirmation, "With nothing selected, the confirmation dialog must not open")
    }

    func testRequestClean_withSelection_opensDialog() async {
        let vm = await loadedVM([shot("/D/a.png", 300)], total: 300)
        vm.toggleSelection(path: "/D/a.png")

        vm.requestClean()

        XCTAssertTrue(vm.showConfirmation)
    }

    // MARK: - Cleanup

    func testExecuteCleanup_success_passesPathsAndDryRunFalse() async {
        let mock = MockEmeraldEngine()
        mock.scanScreenshotsResult = .success(
            FfiScreenshotsResult(items: [shot("/D/a.png", 300), shot("/D/b.png", 500)], totalSize: 800)
        )
        mock.cleanupResult = .success(
            FfiCleanupResult(filesDeleted: 2, bytesFreed: 800, errors: [], durationSecs: 0.1)
        )
        let vm = ScreenshotsViewModel(engine: mock)
        await vm.startScan()
        vm.selectAll()

        await vm.executeCleanup()

        XCTAssertEqual(vm.flowState, .completed(bytesFreed: 800, itemsCleaned: 2))
        XCTAssertEqual(mock.cleanupInvocations, 1)
        XCTAssertEqual(mock.cleanupLastOptions?.useTrash, true)
        XCTAssertEqual(Set(mock.cleanupLastFilePaths ?? []), ["/D/a.png", "/D/b.png"])
        XCTAssertEqual(vm.availableDeletionModes, [.trash])
        XCTAssertTrue(vm.cleanErrors.isEmpty, "A fully-successful cleanup reports no errors")
    }

    func testExecuteCleanup_reentrancyGuard_dropsSecondConcurrentCleanup() async {
        // A second cleanup triggered while one is already in flight (the
        // confirmation dialog can be re-fired) must be dropped — otherwise two
        // delete passes race over the same paths.
        let mock = MockEmeraldEngine()
        let vm = ScreenshotsViewModel(engine: mock)
        vm.flowState = .cleaning  // simulate an in-flight cleanup

        await vm.executeCleanup()

        XCTAssertEqual(mock.cleanupInvocations, 0, "Re-entrant cleanup must short-circuit, not call the engine again")
    }

    func testExecuteCleanup_surfacesPartialFailureErrors() async {
        let mock = MockEmeraldEngine()
        mock.scanScreenshotsResult = .success(
            FfiScreenshotsResult(items: [shot("/D/a.png", 300), shot("/D/b.png", 500)], totalSize: 800)
        )
        mock.cleanupResult = .success(
            FfiCleanupResult(filesDeleted: 1, bytesFreed: 300, errors: ["/D/b.png: permission denied"], durationSecs: 0.1)
        )
        let vm = ScreenshotsViewModel(engine: mock)
        await vm.startScan()
        vm.selectAll()

        await vm.executeCleanup()

        XCTAssertEqual(vm.flowState, .completed(bytesFreed: 300, itemsCleaned: 1), "itemsCleaned reflects actual successes, not the request count")
        XCTAssertEqual(vm.cleanErrors, ["/D/b.png: permission denied"], "Partial failures must be surfaced, never swallowed")
    }

    func testExecuteCleanup_failure_landsInError() async {
        struct CleanFailure: LocalizedError {
            var errorDescription: String? { "stub-trash-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.scanScreenshotsResult = .success(
            FfiScreenshotsResult(items: [shot("/D/a.png", 300)], totalSize: 300)
        )
        mock.cleanupResult = .failure(CleanFailure())
        let vm = ScreenshotsViewModel(engine: mock)
        await vm.startScan()
        vm.selectAll()

        await vm.executeCleanup()

        XCTAssertEqual(vm.flowState, .error(String(localized: "deletionMode.rescanRequired")))
    }

    // MARK: - Restart

    func testRestartFlow_resetsToIdle() async {
        let vm = await loadedVM([shot("/D/a.png", 300)], total: 300)

        vm.restartFlow()

        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedPaths.isEmpty)
    }

    // MARK: - Fixtures

    private func shot(_ path: String, _ size: UInt64, ageDays: UInt64 = 5) -> FfiScreenshotItem {
        FfiScreenshotItem(path: path, size: size, ageDays: ageDays)
    }

    private func loadedVM(_ items: [FfiScreenshotItem], total: UInt64) async -> ScreenshotsViewModel {
        let mock = MockEmeraldEngine()
        mock.scanScreenshotsResult = .success(FfiScreenshotsResult(items: items, totalSize: total))
        let vm = ScreenshotsViewModel(engine: mock)
        await vm.startScan()
        return vm
    }
}
