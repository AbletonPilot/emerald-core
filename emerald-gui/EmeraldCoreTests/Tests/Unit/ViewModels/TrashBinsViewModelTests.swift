import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``TrashBinsViewModel``.
///
/// Trash Bins uses a custom flow (whole-bin emptying) rather than
/// ScanCleanFlowView, so the VM owns the full FSM. These tests
/// pin down: scan success/failure, empty success/failure, FSM
/// transitions, and the request-confirmation routing.
@MainActor
final class TrashBinsViewModelTests: XCTestCase {

    // MARK: - performScan

    func testPerformScan_success_landsInReviewingWithBins() async {
        let mock = MockEmeraldEngine()
        let bins = [
            makeBin(path: "/Users/test/.Trash", size: 1_048_576, fileCount: 5),
            makeBin(path: "/Volumes/External/.Trashes/501", size: 524_288, fileCount: 2)
        ]
        mock.scanTrashResult = .success(bins)
        let vm = TrashBinsViewModel(engine: mock)

        await vm.performScan()

        XCTAssertEqual(vm.state, .reviewing)
        XCTAssertEqual(vm.trashBins.count, 2)
        XCTAssertEqual(mock.scanTrashInvocations, 1)
        XCTAssertNil(vm.errorMessage)
    }

    func testPerformScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-volume-unavailable" }
        }
        let mock = MockEmeraldEngine()
        mock.scanTrashResult = .failure(ScanFailure())
        let vm = TrashBinsViewModel(engine: mock)

        await vm.performScan()

        XCTAssertEqual(vm.state, .error)
        XCTAssertEqual(vm.errorMessage, "Something went wrong. Try again.")
    }

    // MARK: - performEmpty

    func testPerformEmpty_success_landsInCompletedWithSummary() async {
        let mock = MockEmeraldEngine()
        mock.emptyTrashResult = .success(FfiCleanupResult(
            filesDeleted: 7,
            plannedFiles: 11,
            isDryRun: true,
            bytesFreed: 2_097_152,
            logicalBytesRemoved: 1_900_000,
            availableCapacityDelta: 1_800_000,
            availableCapacityMeasured: true,
            bytesReadyToReclaim: 1_700_000,
            mode: .trash,
            errors: [],
            durationSecs: 0.8
        ))
        let vm = TrashBinsViewModel(engine: mock)

        await vm.performEmpty()

        XCTAssertEqual(vm.state, .completed)
        XCTAssertEqual(vm.cleanResult?.filesDeleted, 7)
        XCTAssertEqual(vm.cleanResult?.plannedFiles, 11)
        XCTAssertEqual(vm.cleanResult?.isDryRun, true)
        XCTAssertEqual(vm.cleanResult?.bytesFreed, 2_097_152)
        XCTAssertEqual(vm.cleanResult?.logicalBytesRemoved, 1_900_000)
        XCTAssertEqual(vm.cleanResult?.availableCapacityDelta, 1_800_000)
        XCTAssertEqual(vm.cleanResult?.availableCapacityMeasured, true)
        XCTAssertEqual(vm.cleanResult?.bytesReadyToReclaim, 1_700_000)
        XCTAssertEqual(vm.cleanResult?.mode, .trash)
        XCTAssertEqual(vm.cleanResult?.durationSecs, 0.8)
        XCTAssertEqual(mock.emptyTrashInvocations, 1)
    }

    func testPerformEmpty_failure_landsInError() async {
        struct EmptyFailure: LocalizedError {
            var errorDescription: String? { "stub-permission-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.emptyTrashResult = .failure(EmptyFailure())
        let vm = TrashBinsViewModel(engine: mock)

        await vm.performEmpty()

        XCTAssertEqual(vm.state, .error)
        XCTAssertEqual(vm.errorMessage, "Something went wrong. Try again.")
        XCTAssertNil(vm.cleanResult, "Failed empty must NOT set cleanResult — that would show a fake success card")
    }

    // MARK: - Confirmation routing

    func testPerformEmpty_partialFailureDoesNotEnterSuccessfulCompletion() async {
        let mock = MockEmeraldEngine()
        mock.emptyTrashResult = .success(FfiCleanupResult(
            filesDeleted: 1, plannedFiles: 2, isDryRun: false,
            bytesFreed: 4, logicalBytesRemoved: 4,
            availableCapacityDelta: 0, availableCapacityMeasured: false,
            bytesReadyToReclaim: 0, mode: .permanentDelete,
            errors: ["fixture deletion failed"], durationSecs: 0.1
        ))
        let vm = TrashBinsViewModel(engine: mock)
        await vm.performEmpty()
        XCTAssertEqual(vm.state, .partial)
        XCTAssertEqual(vm.cleanResult?.filesDeleted, 1)
        XCTAssertEqual(vm.cleanResult?.errors, ["fixture deletion failed"])
        XCTAssertEqual(vm.cleanResult?.isSuccess, false)
    }

    func testPerformEmpty_failedRetryClearsPreviousReceipt() async {
        let mock = MockEmeraldEngine()
        let vm = TrashBinsViewModel(engine: mock)
        vm.cleanResult = CleanSummary(filesDeleted: 1, bytesFreed: 4, durationSecs: 0.1, errors: [])
        mock.emptyTrashResult = .failure(EmeraldError.PermissionDenied(msg: "fixture denied"))
        await vm.performEmpty()
        XCTAssertNil(vm.cleanResult)
        XCTAssertEqual(vm.state, .error)
    }

    func testPerformEmpty_allFailedKeepsZeroSuccessAndFailureReceipt() async {
        let mock = MockEmeraldEngine()
        mock.emptyTrashResult = .success(FfiCleanupResult(
            filesDeleted: 0, plannedFiles: 2, isDryRun: false,
            bytesFreed: 0, logicalBytesRemoved: 0,
            availableCapacityDelta: 0, availableCapacityMeasured: false,
            bytesReadyToReclaim: 0, mode: .permanentDelete,
            errors: ["first failed", "second failed"], durationSecs: 0.1
        ))
        let vm = TrashBinsViewModel(engine: mock)
        await vm.performEmpty()
        XCTAssertEqual(vm.state, .partial)
        XCTAssertEqual(vm.cleanResult?.filesDeleted, 0)
        XCTAssertEqual(vm.cleanResult?.errors.count, 2)
        XCTAssertEqual(vm.cleanResult?.isSuccess, false)
    }

    func testRequestEmpty_opensDialog() {
        let vm = TrashBinsViewModel(engine: MockEmeraldEngine())

        vm.requestEmpty()

        XCTAssertTrue(vm.showEmptyConfirmation)
    }

    // MARK: - Reset

    func testRestartFlow_clearsBinsAndResults() {
        let vm = TrashBinsViewModel(engine: MockEmeraldEngine())
        vm.trashBins = [makeBin(path: "/Users/test/.Trash", size: 100, fileCount: 1)]
        vm.cleanResult = CleanSummary(filesDeleted: 1, bytesFreed: 100, durationSecs: 0.1, errors: [])
        vm.state = .completed

        vm.restartFlow()

        XCTAssertTrue(vm.trashBins.isEmpty)
        XCTAssertNil(vm.cleanResult)
        XCTAssertEqual(vm.state, .idle)
    }

    func testDismissError_clearsErrorAndReturnsToIdle() {
        let vm = TrashBinsViewModel(engine: MockEmeraldEngine())
        vm.errorMessage = "boom"
        vm.state = .error

        vm.dismissError()

        XCTAssertNil(vm.errorMessage)
        XCTAssertEqual(vm.state, .idle)
    }

    // MARK: - Fixture helpers

    private func makeBin(path: String, size: UInt64, fileCount: UInt64) -> FfiTrashBin {
        FfiTrashBin(path: path, size: size, fileCount: fileCount)
    }
}
