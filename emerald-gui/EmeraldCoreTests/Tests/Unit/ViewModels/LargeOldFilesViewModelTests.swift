import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

@MainActor
final class LargeOldCriteriaEditingTests: XCTestCase {
    func testSizeEditClearsSelectionAndConfirmationWithoutScanning() async {
        let (vm, mock) = await fixture()
        vm.selectedFiles = ["first"]
        vm.requestDeleteSelected()
        vm.minSizeMb = 200
        XCTAssertTrue(vm.selectedFiles.isEmpty)
        XCTAssertFalse(vm.showDeleteConfirmation)
        XCTAssertEqual(vm.scanResult?.totalSize, 300)
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 1)
    }

    func testAgeEditInvalidatesSingleFileConfirmation() async {
        let (vm, mock) = await fixture()
        vm.requestDeleteSingle(vm.scanResult!.files[0])
        vm.minAgeDays = 400
        XCTAssertFalse(vm.showDeleteConfirmation)
        XCTAssertEqual(vm.deletionTarget, .single(nil))
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 1)
    }

    func testModeEditBlocksStaleSelectionAndCleanup() async {
        let (vm, mock) = await fixture()
        vm.filterMode = .large
        vm.toggleSelection(vm.scanResult!.files[0])
        vm.toggleSelectAllVisible()
        vm.requestDeleteSelected()
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertTrue(vm.selectedFiles.isEmpty)
        XCTAssertFalse(vm.showDeleteConfirmation)
        XCTAssertEqual(mock.cleanupInvocations, 0)
        XCTAssertEqual(mock.scanLargeFilesInvocations, 0)
    }

    func testRevertingCriteriaDoesNotRestoreOldSelection() async {
        let (vm, _) = await fixture()
        vm.selectedFiles = ["first"]
        vm.minSizeMb = 200
        vm.minSizeMb = 100
        XCTAssertTrue(vm.selectedFiles.isEmpty)
        XCTAssertEqual(vm.scanResult?.files.count, 2)
    }

    func testNewScanClearsSearchButPreservesSort() async {
        let (vm, _) = await fixture()
        vm.searchText = "no-match"
        vm.sortMode = .name
        await vm.performScan(grantID: "owned-grant")
        XCTAssertEqual(vm.searchText, "")
        XCTAssertEqual(vm.sortMode, .name)
        XCTAssertEqual(vm.filteredAndSorted.map(\.displayName), ["First", "Second"])
    }

    func testInvalidPositiveSizeDoesNotStartScanOrDiscardResult() async {
        let (vm, mock) = await fixture()
        for value in [4.0, 2049.0, 100.5] {
            vm.minSizeMb = value
            await vm.performScan(grantID: "owned-grant")
        }
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 1)
        XCTAssertEqual(vm.scanResult?.totalSize, 300)
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testApplyUsesPreviousGrantAndCapturesExactEditedCriteria() async {
        let (vm, mock) = await fixture()
        vm.minSizeMb = 250
        vm.minAgeDays = 420
        XCTAssertTrue(vm.hasUnappliedCriteria)
        XCTAssertEqual(vm.resultCriteria?.minSizeMb, 100)
        XCTAssertEqual(vm.resultCriteria?.minAgeDays, 365)
        await vm.applyCriteriaAndRescan()
        XCTAssertEqual(mock.selectedLargeOldLastGrantID, "owned-grant")
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 2)
        XCTAssertEqual(mock.scanLargeOldFilesLastMinSizeBytes, 250_000_000)
        XCTAssertEqual(mock.scanLargeOldFilesLastMinAgeDays, 420)
        XCTAssertEqual(vm.resultCriteria?.minSizeMb, 250)
        XCTAssertEqual(vm.resultCriteria?.minAgeDays, 420)
        XCTAssertFalse(vm.hasUnappliedCriteria)
    }

    func testAllInvalidNumbersAreRejectedWithoutLosingPreviousResult() async {
        let (vm, mock) = await fixture()
        for value in [Double.nan, .infinity, -.infinity, -1, 4, 2049, 100.5] {
            vm.minSizeMb = value
            XCTAssertNotNil(vm.criteriaValidationMessage)
            // The stated range uses the menu label's units, which are the bytes the engine gets.
            XCTAssertTrue(vm.criteriaValidationMessage?.contains("5 MB") == true)
            XCTAssertTrue(vm.criteriaValidationMessage?.contains("2.05 GB") == true)
            XCTAssertFalse(vm.canApplyCriteria)
            await vm.applyCriteriaAndRescan()
        }
        vm.minSizeMb = 100
        for value in [Double.nan, .infinity, -.infinity, -1, 6, 731, 365.5] {
            vm.minAgeDays = value
            XCTAssertNotNil(vm.criteriaValidationMessage)
            await vm.applyCriteriaAndRescan()
        }
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 1)
        XCTAssertEqual(vm.scanResult?.totalSize, 300)
        XCTAssertEqual(vm.resultCriteria?.minAgeDays, 365)
        vm.minAgeDays = 365
        XCTAssertNil(vm.criteriaValidationMessage)
        XCTAssertFalse(vm.hasUnappliedCriteria)
        XCTAssertTrue(vm.canApplyCriteria)
    }

    func testBoundaryIntegersReachScannerExactly() async {
        let (vm, mock) = await fixture()
        for (size, age) in [(5.0, 7.0), (2048.0, 730.0)] {
            vm.minSizeMb = size
            vm.minAgeDays = age
            await vm.applyCriteriaAndRescan()
            XCTAssertEqual(mock.scanLargeOldFilesLastMinSizeBytes, UInt64(size) * 1_000_000)
            XCTAssertEqual(mock.scanLargeOldFilesLastMinAgeDays, UInt64(age))
        }
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 3)
    }

    func testPendingCriteriaBlocksSingleAndForgedCleanupTargets() async {
        let (vm, mock) = await fixture()
        let file = vm.scanResult!.files[0]
        vm.minAgeDays = 400
        vm.requestDeleteSingle(file)
        XCTAssertFalse(vm.showDeleteConfirmation)
        vm.deletionTarget = .single(file)
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(mock.cleanupInvocations, 0)
    }

    func testInFlightApplyIsSingleFlightAndRejectsEdits() async {
        let (vm, mock) = await fixture()
        let started = expectation(description: "scan entered service")
        let gate = LargeOldCriteriaGate<FfiLargeFileScanResult>()
        let result = vm.scanResult!
        mock.selectedLargeOldScanHandler = { _, _, _, _ in
            await gate.wait(started: started)
        }
        vm.minSizeMb = 200
        let task = Task { await vm.applyCriteriaAndRescan() }
        await fulfillment(of: [started], timeout: 2)
        XCTAssertFalse(vm.canEditCriteria)
        XCTAssertNil(vm.scanResult)
        vm.minSizeMb = 500
        vm.minAgeDays = 700
        vm.filterMode = .old
        await vm.applyCriteriaAndRescan()
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 2)
        XCTAssertEqual(vm.minSizeMb, 200)
        XCTAssertEqual(vm.minAgeDays, 365)
        XCTAssertEqual(vm.filterMode, .both)
        await gate.finish(result)
        await task.value
        XCTAssertEqual(vm.resultCriteria?.minSizeMb, 200)
        XCTAssertTrue(vm.canEditCriteria)
    }

    func testCancellationDoesNotPublishLateCompletedResult() async {
        let (vm, mock) = await fixture()
        let started = expectation(description: "scan entered service")
        let gate = LargeOldCriteriaGate<FfiLargeFileScanResult>()
        let result = vm.scanResult!
        mock.selectedLargeOldScanHandler = { _, _, _, _ in
            await gate.wait(started: started)
        }
        let task = Task { await vm.applyCriteriaAndRescan() }
        await fulfillment(of: [started], timeout: 2)
        vm.cancelScan()
        await gate.finish(result)
        await task.value
        XCTAssertNil(vm.scanResult)
        XCTAssertNil(vm.resultCriteria)
        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertTrue(vm.canEditCriteria)
    }

    func testFailedRescanClearsOldResultAndAllowsExplicitRetry() async {
        let (vm, mock) = await fixture()
        struct Failure: Error {}
        mock.scanLargeOldFilesResult = .failure(Failure())
        vm.minSizeMb = 200
        await vm.applyCriteriaAndRescan()
        XCTAssertNil(vm.scanResult)
        XCTAssertNil(vm.resultCriteria)
        if case .error = vm.flowState {} else { XCTFail("Failure must not present old results") }
        mock.scanLargeOldFilesResult = .success(FfiLargeFileScanResult(files: [], totalSize: 0, terminal: .completed, issueReasons: []))
        await vm.applyCriteriaAndRescan()
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.resultCriteria?.minSizeMb, 200)
    }

    func testPartialResultRetainsItsAppliedCriteriaAndCoverage() async {
        let (vm, mock) = await fixture()
        mock.scanLargeOldFilesResult = .success(FfiLargeFileScanResult(files: [], totalSize: 0, terminal: .partial, issueReasons: [.permissionDenied]))
        vm.minAgeDays = 500
        await vm.applyCriteriaAndRescan()
        XCTAssertEqual(vm.scanResult?.terminal, .partial)
        XCTAssertEqual(vm.scanResult?.issueReasons, [.permissionDenied])
        XCTAssertEqual(vm.resultCriteria?.minAgeDays, 500)
    }

    func testCleaningRejectsCriteriaEditsAndApply() async {
        let (vm, mock) = await fixture()
        let started = expectation(description: "cleanup entered service")
        let gate = LargeOldCriteriaGate<FfiCleanupResult>()
        mock.selectedCleanupHandler = { await gate.wait(started: started) }
        vm.selectedFiles = ["first"]
        vm.requestDeleteSelected()
        let task = Task { await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID()) }
        await fulfillment(of: [started], timeout: 2)
        vm.minSizeMb = 200
        await vm.applyCriteriaAndRescan()
        XCTAssertEqual(vm.minSizeMb, 100)
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 1)
        XCTAssertFalse(vm.canEditCriteria)
        await gate.finish(FfiCleanupResult(filesDeleted: 1, bytesFreed: 100, errors: [], durationSecs: 0.1))
        await task.value
        XCTAssertTrue(vm.canEditCriteria)
        XCTAssertFalse(vm.canSelectFiles, "Consumed cleanup preview stays unavailable")
    }

    private func fixture() async -> (LargeOldFilesViewModel, MockEmeraldEngine) {
        let mock = MockEmeraldEngine()
        mock.scanLargeOldFilesResult = .success(FfiLargeFileScanResult(files: [
            FfiLargeFile(candidateId: "first", displayName: "First", locationLabel: "Owned", size: 100, ageDays: 400),
            FfiLargeFile(candidateId: "second", displayName: "Second", locationLabel: "Owned", size: 200, ageDays: 400),
        ], totalSize: 300, terminal: .completed, issueReasons: []))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        await vm.performScan(grantID: "owned-grant")
        return (vm, mock)
    }
}

private actor LargeOldCriteriaGate<Value: Sendable> {
    private var continuation: CheckedContinuation<Value, Never>?
    func wait(started: XCTestExpectation) async -> Value {
        await withCheckedContinuation { continuation in
            self.continuation = continuation
            started.fulfill()
        }
    }
    func finish(_ value: Value) {
        continuation?.resume(returning: value)
        continuation = nil
    }
}

@MainActor
final class LargeOldCleanupTruthTests: XCTestCase {
    func testSingleFileConfirmationUsesExactReviewedMetadata() async throws {
        let (vm, mock) = await fixture()
        let second = try XCTUnwrap(vm.scanResult?.files.last)
        vm.requestDeleteSingle(second)
        let frozen = try XCTUnwrap(vm.confirmation)
        XCTAssertEqual(frozen.items.map(\.id), ["second"])
        XCTAssertEqual(frozen.items.map(\.name), ["Second"])
        XCTAssertEqual(frozen.logicalBytes, 200)
        mock.cleanupResult = .success(receipt(deleted: 1))
        await vm.executeDeletion(confirmationID: frozen.id)
        XCTAssertEqual(mock.cleanupLastFilePaths, ["second"])
        XCTAssertEqual(vm.scanResult?.files.map(\.candidateId), ["first"])
    }

    func testOverflowCannotTrapOrExecuteAndPermanentModeCannotUseTrashSheet() async {
        let (vm, mock) = await fixture()
        var result = vm.scanResult!
        result.files[0].size = .max
        result.files[1].size = 1
        vm.scanResult = result
        XCTAssertEqual(vm.selectedSize, .max)
        vm.requestDeleteSelected()
        XCTAssertNotNil(vm.confirmation)
        XCTAssertNil(vm.confirmation?.logicalBytes)
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(mock.cleanupInvocations, 0)
        vm.deletionMode = .permanentDelete
        vm.requestDeleteSelected()
        XCTAssertNil(vm.confirmation)
    }
    func testSelectionChangeCannotExecuteOldConfirmation() async {
        let (vm, mock) = await fixture()
        let oldID = vm.confirmation?.id ?? UUID()
        vm.selectedFiles = ["first"]
        await vm.executeDeletion(confirmationID: oldID)
        XCTAssertEqual(mock.cleanupInvocations, 0)
        XCTAssertEqual(vm.scanResult?.files.count, 2)
        XCTAssertFalse(vm.showCleanupResult)
    }

    func testCancelledCallbackCannotExecuteNewConfirmation() async throws {
        let (vm, mock) = await fixture()
        let first = try XCTUnwrap(vm.confirmation)
        XCTAssertEqual(first.items.map(\.id), ["first", "second"])
        XCTAssertEqual(first.logicalBytes, 300)
        vm.cancelConfirmation(id: first.id)
        vm.requestDeleteSelected()
        let second = try XCTUnwrap(vm.confirmation)
        vm.cancelConfirmation(id: first.id)
        await vm.executeDeletion(confirmationID: first.id)
        XCTAssertEqual(vm.confirmation, second)
        XCTAssertEqual(mock.cleanupInvocations, 0)
        mock.cleanupResult = .success(receipt(deleted: 2))
        await vm.executeDeletion(confirmationID: second.id)
        await vm.executeDeletion(confirmationID: second.id)
        XCTAssertEqual(mock.cleanupInvocations, 1)
    }

    func testRevokeRescanAndForgedTargetCannotExecute() async throws {
        for change in 0..<3 {
            let (vm, mock) = await fixture()
            let id = try XCTUnwrap(vm.confirmation?.id)
            switch change {
            case 0: vm.presentAccessFailure(.notRequested)
            case 1: await vm.performScan(grantID: "new-grant")
            default: vm.selectedFiles.insert("forged"); vm.requestDeleteSelected()
            }
            await vm.executeDeletion(confirmationID: id)
            XCTAssertNil(vm.confirmation)
            XCTAssertEqual(mock.cleanupInvocations, 0)
        }
    }

    func testPartialCleanupKeepsUnverifiedRowsUntilRescan() async {
        let (vm, mock) = await fixture()
        mock.cleanupResult = .success(receipt(deleted: 1, errors: ["one failed"]))
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        print("partial receipt observed remaining rows: \(vm.scanResult?.files.count ?? -1), expected2")
        XCTAssertEqual(vm.scanResult?.files.map(\.displayName), ["First", "Second"])
        XCTAssertEqual(vm.scanResult?.totalSize, 300)
        XCTAssertTrue(vm.selectedFiles.isEmpty)
        XCTAssertTrue(vm.showCleanupResult)
    }

    func testZeroSuccessDoesNotHideFiles() async {
        let (vm, mock) = await fixture()
        mock.cleanupResult = .success(receipt(deleted: 0, errors: ["failed"]))
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(vm.scanResult?.files.count, 2)
        XCTAssertEqual(vm.scanResult?.totalSize, 300)
        XCTAssertTrue(vm.selectedFiles.isEmpty)
    }

    func testDryRunNeverPrunesSourceRows() async {
        let (vm, mock) = await fixture()
        var result = receipt(deleted: 2)
        result.isDryRun = true
        mock.cleanupResult = .success(result)
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(vm.scanResult?.files.count, 2)
        XCTAssertTrue(vm.selectedFiles.isEmpty)
    }

    func testConsumedPreviewCannotBeSubmittedAgainAfterFailure() async {
        let (vm, mock) = await fixture()
        struct Failure: Error {}
        mock.cleanupResult = .failure(Failure())
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        vm.selectedFiles = ["first", "second"]
        vm.requestDeleteSelected()
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(mock.cleanupInvocations, 1)
    }

    func testPartialPreviewCannotBeReusedButFreshScanCanCleanAgain() async {
        let (vm, mock) = await fixture()
        mock.cleanupResult = .success(receipt(deleted: 0, errors: ["failed"]))
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        vm.selectedFiles = ["first"]
        vm.requestDeleteSelected()
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(mock.cleanupInvocations, 1)

        await vm.performScan(grantID: "owned-grant")
        vm.selectedFiles = ["first"]
        vm.requestDeleteSelected()
        mock.cleanupResult = .success(receipt(deleted: 1))
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(mock.cleanupInvocations, 2)
        XCTAssertEqual(vm.scanResult?.files.map(\.displayName), ["Second"])
        XCTAssertEqual(vm.scanResult?.totalSize, 200)
    }

    func testCancelDoesNotInvokeCleanupOrChangeFiles() async {
        let (vm, mock) = await fixture()
        vm.resetDeletionTarget()
        XCTAssertEqual(mock.cleanupInvocations, 0)
        XCTAssertEqual(vm.scanResult?.files.map(\.displayName), ["First", "Second"])
        XCTAssertEqual(vm.selectedFiles, ["first", "second"])
    }

    func testIncompleteReceiptWithoutErrorsStillRequiresRescan() async {
        let (vm, mock) = await fixture()
        mock.cleanupResult = .success(receipt(deleted: 1))
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(vm.scanResult?.files.count, 2)
        XCTAssertFalse(vm.cleanupResult?.errors.isEmpty ?? true)
        XCTAssertTrue(vm.showCleanupResult)
    }

    private func fixture() async -> (LargeOldFilesViewModel, MockEmeraldEngine) {
        let mock = MockEmeraldEngine()
        mock.scanLargeFilesResult = .success(FfiLargeFileScanResult(files: [
            FfiLargeFile(candidateId: "first", displayName: "First", locationLabel: "Owned", size: 100, ageDays: 400),
            FfiLargeFile(candidateId: "second", displayName: "Second", locationLabel: "Owned", size: 200, ageDays: 400),
        ], totalSize: 300, terminal: .completed, issueReasons: []))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.filterMode = .large
        await vm.performScan(grantID: "owned-grant")
        vm.selectedFiles = ["first", "second"]
        vm.requestDeleteSelected()
        return (vm, mock)
    }

    private func receipt(deleted: UInt64, errors: [String] = []) -> FfiCleanupResult {
        FfiCleanupResult(filesDeleted: deleted, bytesFreed: 100, errors: errors, durationSecs: 0.1)
    }
}

/// Engine-interaction + selection-logic coverage for ``LargeOldFilesViewModel``.
@MainActor
final class LargeOldFilesViewModelTests: XCTestCase {

    /// Sizes are shown in Finder's units (1 GB = 1,000 MB): the top size option read
    /// "Over 1.02 GB" because it was 1,024 MB.
    func testSizeOptionsReadAsRoundAmounts() {
        XCTAssertEqual(LargeFileSizeOption.allCases.filter { $0 != .anySize }.map(\.label),
                       ["Larger than 5 MB", "Larger than 10 MB", "Larger than 50 MB", "Larger than 100 MB", "Larger than 250 MB", "Larger than 500 MB", "Larger than 1 GB"])
    }


    // MARK: - performScan: filter mode dispatch
    //
    // The three-mode picker is the bug-prone seam — wrong mode hits
    // the wrong engine method and the user gets an irrelevant result
    // set with no obvious sign anything went sideways. These tests
    // pin the routing so future refactors can't silently swap them.

    func testPerformScan_largeMode_callsScanLargeFilesOnly() async {
        let mock = MockEmeraldEngine()
        mock.scanLargeFilesResult = .success(makeResult(files: [
            makeFile(path: "/a", size: 200_000_000, ageDays: 5)
        ], totalSize: 200_000_000))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.filterMode = .large
        vm.minSizeMb = 150

        await vm.performScan(grantID: "folder-grant")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.files.count, 1)
        XCTAssertEqual(mock.scanLargeFilesInvocations, 1)
        XCTAssertEqual(mock.scanLargeFilesLastMinSizeBytes, 150_000_000,
                       "The slider's 150 MB must reach scanLargeFiles as exactly 150,000,000 bytes")
        XCTAssertEqual(mock.scanLargeFilesLastMaxResults, LargeOldFilesViewModel.maxResults)
        XCTAssertEqual(mock.scanOldFilesInvocations, 0,
                       ".large must NOT route to scanOldFiles")
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 0,
                       ".large must NOT route to scanLargeOldFiles")
    }

    func testPerformScan_oldMode_callsScanOldFilesOnly() async {
        let mock = MockEmeraldEngine()
        mock.scanOldFilesResult = .success(makeResult(files: [
            makeFile(path: "/old", size: 1_000, ageDays: 800)
        ], totalSize: 1_000))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.filterMode = .old
        vm.minAgeDays = 600

        await vm.performScan(grantID: "folder-grant")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(mock.scanOldFilesInvocations, 1)
        XCTAssertEqual(mock.scanOldFilesLastMinAgeDays, 600,
                       "minAgeDays slider value must reach scanOldFiles as UInt64")
        XCTAssertEqual(mock.scanOldFilesLastMaxResults, LargeOldFilesViewModel.maxResults)
        XCTAssertEqual(mock.scanLargeFilesInvocations, 0,
                       ".old must NOT route to scanLargeFiles")
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 0,
                       ".old must NOT route to scanLargeOldFiles")
    }

    func testPerformScan_bothMode_callsScanLargeOldFilesOnly() async {
        let mock = MockEmeraldEngine()
        mock.scanLargeOldFilesResult = .success(makeResult(files: [
            makeFile(path: "/big-old", size: 500_000_000, ageDays: 400)
        ], totalSize: 500_000_000))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.filterMode = .both
        vm.minSizeMb = 300
        vm.minAgeDays = 365

        await vm.performScan(grantID: "folder-grant")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, 1)
        XCTAssertEqual(mock.scanLargeOldFilesLastMinSizeBytes, 300_000_000)
        XCTAssertEqual(mock.scanLargeOldFilesLastMinAgeDays, 365)
        XCTAssertEqual(mock.scanLargeFilesInvocations, 0,
                       ".both must NOT route to scanLargeFiles")
        XCTAssertEqual(mock.scanOldFilesInvocations, 0,
                       ".both must NOT route to scanOldFiles")
    }

    func testPerformScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-fda-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.scanLargeOldFilesResult = .failure(ScanFailure())
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.filterMode = .both

        await vm.performScan(grantID: "folder-grant")

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, "Something went wrong. Try again.")
        } else {
            XCTFail("Expected .error state, got \(vm.flowState)")
        }
    }

    func testPerformScan_clearsPriorSelectionBeforeScan() async {
        let mock = MockEmeraldEngine()
        mock.scanLargeFilesResult = .success(makeResult(files: [], totalSize: 0))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.filterMode = .large
        vm.selectedFiles = ["/stale-from-previous-scan"]

        await vm.performScan(grantID: "folder-grant")

        XCTAssertTrue(vm.selectedFiles.isEmpty,
                      "performScan must clear selection — stale paths from a prior scan would otherwise haunt the new result set")
    }

    // MARK: - filteredAndSorted

    func testFilteredAndSorted_searchText_filtersByLastPathComponent() {
        let vm = LargeOldFilesViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(files: [
            makeFile(path: "/Users/me/Movies/avengers.mp4", size: 100, ageDays: 1),
            makeFile(path: "/Users/me/Documents/report.pdf", size: 200, ageDays: 1),
            makeFile(path: "/Users/me/Documents/REPORT-final.pdf", size: 150, ageDays: 1)
        ], totalSize: 450)
        vm.searchText = "report"
        vm.sortMode = .name

        let result = vm.filteredAndSorted

        // Case-insensitive sort puts "REPORT-final.pdf" before "report.pdf"
        // because '-' (0x2D) < '.' (0x2E) once cases collapse.
        XCTAssertEqual(result.map(\.displayName), [
            "REPORT-final.pdf",
            "report.pdf"
        ], "Search must be case-insensitive and match against the file name, not the full path")
    }

    func testFilteredAndSorted_size_sortsLargestFirst() {
        let vm = LargeOldFilesViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(files: [
            makeFile(path: "/small", size: 100, ageDays: 1),
            makeFile(path: "/big", size: 9_000, ageDays: 1),
            makeFile(path: "/mid", size: 500, ageDays: 1)
        ], totalSize: 9_600)
        vm.sortMode = .size

        let paths = vm.filteredAndSorted.map(\.displayName)

        XCTAssertEqual(paths, ["big", "mid", "small"],
                       "Size sort must descend — biggest reclaim first")
    }

    func testFilteredAndSorted_age_sortsOldestFirst() {
        let vm = LargeOldFilesViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(files: [
            makeFile(path: "/new", size: 1, ageDays: 7),
            makeFile(path: "/ancient", size: 1, ageDays: 1500),
            makeFile(path: "/mid", size: 1, ageDays: 200)
        ], totalSize: 3)
        vm.sortMode = .age

        let paths = vm.filteredAndSorted.map(\.displayName)

        XCTAssertEqual(paths, ["ancient", "mid", "new"])
    }

    // MARK: - Select-all-visible

    func testToggleSelectAllVisible_obeysSearchFilter() {
        let vm = LargeOldFilesViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(files: [
            makeFile(path: "/Movies/foo.mp4", size: 1, ageDays: 1),
            makeFile(path: "/Movies/bar.mp4", size: 1, ageDays: 1),
            makeFile(path: "/Documents/spreadsheet.xlsx", size: 1, ageDays: 1)
        ], totalSize: 3)
        vm.searchText = ".mp4"

        vm.toggleSelectAllVisible()

        let expected = Set((vm.scanResult?.files ?? []).filter { $0.displayName.hasSuffix(".mp4") }.map(\.candidateId))
        XCTAssertEqual(vm.selectedFiles, expected,
                       "Select-all must respect the search filter — the spreadsheet must NOT get selected when the user has typed .mp4")
    }

    func testToggleSelectAllVisible_secondTap_deselectsOnlyVisibleSubset() {
        let vm = LargeOldFilesViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(files: [
            makeFile(path: "/a.mp4", size: 1, ageDays: 1),
            makeFile(path: "/b.mp4", size: 1, ageDays: 1),
            makeFile(path: "/keep.pdf", size: 1, ageDays: 1)
        ], totalSize: 3)
        // Pre-select the PDF — it lives outside the search filter and
        // a second select-all-tap must NOT touch it.
        let files = vm.scanResult?.files ?? []
        vm.selectedFiles = Set(files.map(\.candidateId))
        vm.searchText = ".mp4"

        vm.toggleSelectAllVisible()

        XCTAssertEqual(vm.selectedFiles, Set(files.filter { $0.displayName == "keep.pdf" }.map(\.candidateId)),
                       "Second tap of select-all-visible must deselect ONLY the visible rows — selections that live outside the current filter must survive")
    }

    // MARK: - selectedSize

    func testSelectedSize_sumsSelectedFiles() {
        let vm = LargeOldFilesViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(files: [
            makeFile(path: "/a", size: 1_000, ageDays: 1),
            makeFile(path: "/b", size: 2_000, ageDays: 1),
            makeFile(path: "/c", size: 4_000, ageDays: 1)
        ], totalSize: 7_000)
        let selected = vm.scanResult?.files.filter { ["a", "c"].contains($0.displayName) } ?? []
        vm.selectedFiles = Set(selected.map(\.candidateId))

        XCTAssertEqual(vm.selectedSize, 5_000)
    }

    // MARK: - applyDeletion

    func testApplyDeletion_prunesScanResultAndRecomputesTotal() {
        let vm = LargeOldFilesViewModel(engine: MockEmeraldEngine())
        vm.scanResult = makeResult(files: [
            makeFile(path: "/a", size: 1_000, ageDays: 1),
            makeFile(path: "/b", size: 2_000, ageDays: 1),
            makeFile(path: "/c", size: 4_000, ageDays: 1)
        ], totalSize: 7_000)
        let deletedIDs = vm.scanResult?.files.filter { ["a", "b"].contains($0.displayName) }.map(\.candidateId) ?? []
        vm.selectedFiles = Set(deletedIDs)

        vm.applyDeletion(candidateIDs: deletedIDs)

        XCTAssertEqual(vm.scanResult?.files.map(\.displayName), ["c"])
        XCTAssertEqual(vm.scanResult?.totalSize, 4_000,
                       "totalSize must be recomputed from remaining files — leaving the pre-deletion total would lie about reclaimable space")
        XCTAssertTrue(vm.selectedFiles.isEmpty,
                      "Deleted paths must drop out of the selection set")
    }

    // MARK: - Confirmation routing

    func testRequestDeleteSelectedWithoutScanCannotOpenDialog() {
        let vm = LargeOldFilesViewModel(engine: MockEmeraldEngine())

        vm.requestDeleteSelected()

        XCTAssertEqual(vm.deletionTarget, .single(nil))
        XCTAssertFalse(vm.showDeleteConfirmation)
    }

    func testRequestDeleteSingleOutsideReviewCannotOpenDialog() {
        let vm = LargeOldFilesViewModel(engine: MockEmeraldEngine())
        let file = makeFile(path: "/Users/me/movie.mov", size: 500_000_000, ageDays: 100)

        vm.requestDeleteSingle(file)

        XCTAssertEqual(vm.deletionTarget, .single(nil))
        XCTAssertFalse(vm.showDeleteConfirmation)
    }

    func testExecuteDeletion_usesCorePreviewAndRecoverableTrashDefault() async {
        let mock = MockEmeraldEngine()
        mock.cleanupResult = .success(FfiCleanupResult(filesDeleted: 1, bytesFreed: 500, errors: [], durationSecs: 0.1))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        let file = makeFile(path: "/Users/me/movie.mov", size: 500, ageDays: 100)
        vm.scanResult = makeResult(files: [file], totalSize: 500)
        vm.selectedFiles = [file.candidateId]
        vm.requestDeleteSelected()
        await vm.performScan(grantID: "folder-grant")
        vm.scanResult = makeResult(files: [file], totalSize: 500)
        vm.selectedFiles = [file.candidateId]
        vm.requestDeleteSelected()

        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())

        XCTAssertEqual(mock.cleanupInvocations, 1)
        XCTAssertEqual(mock.cleanupLastFilePaths, [file.candidateId])
        XCTAssertEqual(mock.cleanupLastOptions?.useTrash, true)
        XCTAssertEqual(vm.availableDeletionModes, [.trash, .permanentDelete])
        XCTAssertTrue(vm.showCleanupResult)
        XCTAssertEqual(vm.cleanupResult?.filesDeleted, 1)
    }

    func testCleanupPermissionFailureRequiresRescan() async {
        struct PreviewMismatch: LocalizedError { var errorDescription: String? { "operation mismatch" } }
        let mock = MockEmeraldEngine()
        mock.cleanupResult = .failure(PreviewMismatch())
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        let file = makeFile(path: "/Users/me/movie.mov", size: 1, ageDays: 100)
        await vm.performScan(grantID: "folder-grant")
        vm.scanResult = makeResult(files: [file], totalSize: 1)
        vm.selectedFiles = [file.candidateId]
        vm.requestDeleteSelected()

        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())

        XCTAssertEqual(vm.flowState, .error(String(localized: "deletionMode.rescanRequired")))
    }

    // MARK: - Fixture helpers

    private func makeFile(path: String, size: UInt64, ageDays: UInt64) -> FfiLargeFile {
        FfiLargeFile(fixturePath: path, size: size, ageDays: ageDays)
    }

    private func makeResult(files: [FfiLargeFile], totalSize: UInt64) -> FfiLargeFileScanResult {
        FfiLargeFileScanResult(files: files, totalSize: totalSize)
    }
}

/// Purge Large Files parity (MIT, commit 7ef6695): categories, search, chips,
/// sorting, the size and last-used menus, and Rust-checked item actions.
@MainActor
final class LargeFilePurgeParityTests: XCTestCase {
    private func file(_ id: String, _ name: String, folder: String = "", size: UInt64 = 100,
                      age: UInt64 = 400) -> FfiLargeFile {
        FfiLargeFile(candidateId: id, displayName: name, locationLabel: "Selected", size: size,
                     ageDays: age, relativeLocation: folder, hardLinked: false)
    }

    private func loaded(_ files: [FfiLargeFile]) async -> (LargeOldFilesViewModel, MockEmeraldEngine) {
        let mock = MockEmeraldEngine()
        mock.scanLargeOldFilesResult = .success(FfiLargeFileScanResult(
            files: files, totalSize: files.reduce(0) { $0 + $1.size }, terminal: .completed, issueReasons: []))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        await vm.performScan(grantID: "grant")
        return (vm, mock)
    }

    private func model(_ id: String, _ name: String, source: String) -> FfiLargeFile {
        FfiLargeFile(candidateId: id, displayName: name, locationLabel: "Selected", size: 8_000,
                     ageDays: 10, relativeLocation: ".lmstudio/models", hardLinked: false, modelSource: source)
    }

    /// Files under a Library folder are shown but never offered: Select All leaves them out and
    /// a row's checkbox and single-file action refuse them (Duplicates' rule).
    func testFilesAnAppUsesCannotBeSelected() async {
        let managed = FfiLargeFile(candidateId: "lib", displayName: "K4IR.nkx", locationLabel: "Selected", size: 900,
                                   ageDays: 400, relativeLocation: "Library/Application Support", hardLinked: false,
                                   appManaged: true)
        let (vm, _) = await loaded([file("own", "report.pdf"), managed])

        vm.toggleSelectAllVisible()
        XCTAssertEqual(vm.selectedFiles, ["own"])
        vm.toggleSelection(managed)
        XCTAssertEqual(vm.selectedFiles, ["own"])
        vm.requestDeleteSingle(managed)
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(!vm.selectableVisibleIDs.isEmpty && vm.selectableVisibleIDs.isSubset(of: vm.selectedFiles),
                      "Select All counts only rows that can be chosen")
    }

    /// The header counts the rows the filter and search show that can be chosen, as Purge's
    /// Large Files line does; files an app uses are never "to review".
    /// The header counts every row the list shows, as the All chip does, an app's own files
    /// included; only rows that can be chosen count toward the size to review.
    func testTheHeaderCountsWhatTheListShowsAndSizesOnlyWhatCanBeChosen() async {
        let managed = FfiLargeFile(candidateId: "lib", displayName: "K4IR.nkx", locationLabel: "Selected", size: 900,
                                   ageDays: 400, relativeLocation: "Library/Application Support", hardLinked: false,
                                   appManaged: true)
        let (vm, _) = await loaded([file("own", "report.pdf", size: 300), file("clip", "clip.mov", size: 200), managed])
        XCTAssertEqual(vm.headerCount, 3)
        XCTAssertEqual(vm.headerCount, vm.searchMatchCount, "the All chip's number")
        XCTAssertEqual(vm.headerReviewBytes, 500, "an app's own file is never offered for review")
        vm.searchText = "clip"
        XCTAssertEqual(vm.headerCount, 1)
        XCTAssertEqual(vm.headerReviewBytes, 200)
    }

    func testAModelRowIsAnAIModelWhateverItsName() {
        XCTAssertEqual(model("m", "lmstudio-community/gemma-4-GGUF", source: "LM Studio").category, .aiModel)
    }

    func testAModelWhoseAppIsOpenIsShownButNeverSelected() async {
        let rows = [model("m", "lmstudio-community/gemma-4-GGUF", source: "LM Studio"),
                    model("h", "mlx-community/gemma-4", source: "Hugging Face"), file("f", "clip.mov")]
        let mock = MockEmeraldEngine()
        mock.scanLargeOldFilesResult = .success(FfiLargeFileScanResult(
            files: rows, totalSize: 16_100, terminal: .completed, issueReasons: []))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.runningAppNames = { ["LM Studio", "Finder"] }
        await vm.performScan(grantID: "grant")

        XCTAssertEqual(vm.inUseApp(for: rows[0]), "LM Studio")
        XCTAssertNil(vm.inUseApp(for: rows[1]), "a library has no app to be open")
        vm.toggleSelection(rows[0])
        XCTAssertTrue(vm.selectedFiles.isEmpty)
        vm.toggleSelectAllVisible()
        XCTAssertEqual(vm.selectedFiles, ["h", "f"])
    }

    func testOpeningTheAppAfterSelectingDropsItsModelBeforeReview() async {
        let rows = [model("m", "lmstudio-community/gemma-4-GGUF", source: "LM Studio"), file("f", "clip.mov")]
        let mock = MockEmeraldEngine()
        mock.scanLargeOldFilesResult = .success(FfiLargeFileScanResult(
            files: rows, totalSize: 8_100, terminal: .completed, issueReasons: []))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.runningAppNames = { [] }
        await vm.performScan(grantID: "grant")
        vm.toggleSelectAllVisible()
        XCTAssertEqual(vm.selectedFiles, ["m", "f"])

        vm.runningAppNames = { ["LM Studio"] }
        vm.requestDeleteSelected()

        XCTAssertEqual(vm.selectedFiles, ["f"])
        XCTAssertEqual(vm.confirmation?.items.map(\.id), ["f"])
        XCTAssertEqual(vm.itemActionMessage, "Quit LM Studio to move this model.")
    }

    func testOpeningTheAppWhileTheReviewIsOpenStopsTheMoveBeforeTheEngine() async {
        let rows = [model("m", "lmstudio-community/gemma-4-GGUF", source: "LM Studio"), file("f", "clip.mov")]
        let mock = MockEmeraldEngine()
        mock.scanLargeOldFilesResult = .success(FfiLargeFileScanResult(
            files: rows, totalSize: 8_100, terminal: .completed, issueReasons: []))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.runningAppNames = { [] }
        await vm.performScan(grantID: "grant")
        vm.toggleSelectAllVisible()
        vm.requestDeleteSelected()
        XCTAssertEqual(vm.confirmation?.items.map(\.id).sorted(), ["f", "m"])

        vm.runningAppNames = { ["LM Studio"] }
        await vm.executeDeletion(confirmationID: vm.confirmation?.id ?? UUID())

        XCTAssertEqual(mock.cleanupInvocations, 0, "nothing reaches the engine while the model's app is open")
        XCTAssertEqual(vm.itemActionMessage, "Quit LM Studio to move this model.")
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testCategoryComesFromTheExtensionLikePurge() {
        let expected: [(String, LargeFileCategory)] = [
            ("Trip.MOV", .video), ("song.flac", .audio), ("photo.heic", .image), ("scan.pdf", .pdf),
            ("installer.dmg", .archive), ("budget.numbers", .document), ("llama.gguf", .aiModel),
            ("data.bin", .other), ("README", .other),
        ]
        for (name, category) in expected {
            XCTAssertEqual(LargeFileCategory.category(forFileName: name), category, name)
        }
        XCTAssertEqual(LargeFileKind.kind(forFileName: "iPhone.ipsw"), .restoreImage)
        XCTAssertEqual(LargeFileKind.kind(forFileName: "movie.mp4.crdownload"), .unfinishedDownload)
        XCTAssertNil(LargeFileKind.kind(forFileName: "movie.mp4"))
    }

    func testEveryFileCountsInExactlyOneCategory() async {
        let (vm, _) = await loaded([file("a", "a.mov"), file("b", "b.pdf"), file("c", "c.pdf"), file("d", "d.xyz")])
        XCTAssertEqual(vm.availableCategories, [.video, .pdf, .other])
        XCTAssertEqual(vm.availableCategories.map { vm.matchCount(in: $0) }.reduce(0, +), 4)
        XCTAssertEqual(vm.matchCount(in: .pdf), 2)
    }

    func testSearchNeedsEveryWordSomewhereInNameOrFolderIgnoringAccents() async {
        let (vm, _) = await loaded([file("a", "Résumé.pdf", folder: "Work/2024"), file("b", "notes.pdf", folder: "Home")])
        vm.searchText = "resume work"
        XCTAssertEqual(vm.filteredAndSorted.map(\.candidateId), ["a"])
        vm.searchText = "resume home"
        XCTAssertTrue(vm.filteredAndSorted.isEmpty)
        vm.searchText = "  "
        XCTAssertEqual(vm.filteredAndSorted.count, 2)
    }

    func testCategoryChipNarrowsTheListAndFallsBackToAllWhenItHasNoRows() async {
        let (vm, _) = await loaded([file("a", "a.mov"), file("b", "b.pdf")])
        vm.categoryFilter = LargeFileCategory.video.rawValue
        XCTAssertEqual(vm.filteredAndSorted.map(\.candidateId), ["a"])
        vm.categoryFilter = LargeFileCategory.audio.rawValue
        XCTAssertEqual(vm.activeCategoryFilter, LargeFileCategoryFilter.all)
        XCTAssertEqual(vm.filteredAndSorted.count, 2)
    }

    func testSelectionSurvivesFilterChangesAndSelectAllTouchesOnlyVisibleRows() async {
        let (vm, _) = await loaded([file("a", "a.mov"), file("b", "b.pdf"), file("c", "c.pdf")])
        XCTAssertTrue(vm.selectedFiles.isEmpty, "nothing is selected by default")
        vm.toggleSelection(vm.scanResult!.files[0])
        vm.categoryFilter = LargeFileCategory.pdf.rawValue
        vm.toggleSelectAllVisible()
        XCTAssertEqual(vm.selectedFiles, ["a", "b", "c"])
        XCTAssertEqual(vm.hiddenSelectedCount, 1)
        vm.toggleSelectAllVisible()
        XCTAssertEqual(vm.selectedFiles, ["a"])
        vm.categoryFilter = LargeFileCategoryFilter.all
        XCTAssertEqual(vm.hiddenSelectedCount, 0)
    }

    func testSortOffersPurgesFiveOrders() async {
        let (vm, _) = await loaded([file("small-old", "b.mov", size: 10, age: 900),
                                    file("big-new", "a.mov", size: 900, age: 10)])
        vm.sortMode = .smallest
        XCTAssertEqual(vm.filteredAndSorted.first?.candidateId, "small-old")
        vm.sortMode = .newest
        XCTAssertEqual(vm.filteredAndSorted.first?.candidateId, "big-new")
        vm.sortMode = .age
        XCTAssertEqual(vm.filteredAndSorted.first?.candidateId, "small-old")
    }

    func testSizeAndLastUsedMenusReachEachScanMode() async {
        let mock = MockEmeraldEngine()
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.selectSize(.mb250)
        vm.selectAge(.anyTime)
        XCTAssertEqual(vm.filterMode, .large)
        XCTAssertEqual(vm.minSizeMb, 250)
        XCTAssertEqual(vm.sizeOption, .mb250)
        XCTAssertEqual(vm.ageOption, .anyTime)
        vm.selectAge(.months6)
        XCTAssertEqual(vm.filterMode, .both)
        XCTAssertEqual(vm.minAgeDays, 180)
        vm.selectSize(.anySize)
        XCTAssertEqual(vm.filterMode, .old)
        XCTAssertEqual(vm.sizeOption, .anySize)
        // Any size with any time would list every file: the other menu steps in.
        vm.selectAge(.anyTime)
        XCTAssertEqual(vm.filterMode, .large)
        XCTAssertEqual(vm.sizeOption, .mb100)
        vm.selectSize(.anySize)
        XCTAssertEqual(vm.filterMode, .old)
        XCTAssertEqual(vm.ageOption, .year1)

        await vm.performScan(grantID: "grant")
        XCTAssertEqual(mock.scanOldFilesLastMinAgeDays, 365)
    }

    func testItemActionsUseTheReviewedCandidateAndGrant() async {
        let (vm, mock) = await loaded([file("a", "a.mov")])
        await vm.performItemAction(vm.scanResult!.files[0], action: .quickLook)
        XCTAssertEqual(mock.largeFileItemActionLastGrantID, "grant")
        XCTAssertEqual(mock.largeFileItemActionLastCandidateID, "a")
        XCTAssertEqual(mock.largeFileItemActionLastAction, .quickLook)
        XCTAssertTrue(vm.staleIDs.isEmpty)
    }

    func testAFileThatChangedSinceTheScanBecomesStaleAndCannotBeSelected() async {
        let (vm, mock) = await loaded([file("a", "a.mov"), file("b", "b.mov")])
        let changed = vm.scanResult!.files[0]
        vm.toggleSelection(changed)
        mock.largeFileItemActionResult = FfiStorageItemActionResult(terminal: .rejected, reason: .identityChanged)

        await vm.performItemAction(changed, action: .revealInFinder)

        XCTAssertEqual(vm.staleIDs, ["a"])
        XCTAssertTrue(vm.selectedFiles.isEmpty)
        vm.toggleSelection(changed)
        vm.toggleSelectAllVisible()
        XCTAssertEqual(vm.selectedFiles, ["b"])
    }

    func testReviewNamesEachFilesFolderSoSameNamedFilesAreDistinct() async throws {
        let (vm, _) = await loaded([file("a", "clip.mov", folder: "Trips/2024"), file("b", "clip.mov")])
        vm.toggleSelectAllVisible()
        vm.requestDeleteSelected()
        let review = try XCTUnwrap(vm.confirmation)
        XCTAssertEqual(Set(review.items.map(\.location)), ["Selected/Trips/2024", "Selected"])
    }

    func testAnExpiredReviewAsksForANewScanWithoutMarkingRowsStale() async {
        let (vm, mock) = await loaded([file("a", "a.mov")])
        mock.largeFileItemActionResult = FfiStorageItemActionResult(terminal: .rejected, reason: .missingAuthority)

        await vm.performItemAction(vm.scanResult!.files[0], action: .quickLook)

        XCTAssertTrue(vm.staleIDs.isEmpty)
        XCTAssertEqual(vm.itemActionMessage, String(localized: "largeOldFiles.action.rescan"))
    }
}

@MainActor
final class LargeFilesDuplicatesHandoffTests: XCTestCase {
    func testFindDuplicatesOpensDuplicatesForTheSameFolderWithinItsSizeRange() {
        let state = AppState(productBuildMode: .development)
        state.selectProductArea(.files)
        state.selectTool(.largeOldFiles)

        state.openDuplicates(grantID: "grant", minSizeMB: 250)

        XCTAssertEqual(state.selectedSection, .duplicates)
        // The nearest stop not above Large Files' size, so no file it listed is skipped.
        XCTAssertEqual(state.duplicatesHandoff, AppState.DuplicatesHandoff(grantID: "grant", minSizeMB: 100))
        state.openDuplicates(grantID: "grant", minSizeMB: 5)
        XCTAssertEqual(state.duplicatesHandoff?.minSizeMB, 1)
    }
}

/// Exclusions reached from Large Files rows (Purge "Exclude from scans").
@MainActor
final class LargeFileExclusionTests: XCTestCase {
    private func loaded() async -> (LargeOldFilesViewModel, MockEmeraldEngine) {
        let mock = MockEmeraldEngine()
        mock.scanLargeOldFilesResult = .success(FfiLargeFileScanResult(files: [
            FfiLargeFile(candidateId: "a", displayName: "clip.mov", locationLabel: "Selected", size: 100,
                         ageDays: 400, relativeLocation: "Movies", hardLinked: false),
        ], totalSize: 100, terminal: .completed, issueReasons: []))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        await vm.performScan(grantID: "grant")
        return (vm, mock)
    }

    func testExcludingARowGoesThroughItsCandidateAndRescans() async {
        let (vm, mock) = await loaded()
        let scansBefore = mock.scanLargeOldFilesInvocations
        mock.excludeLargeFileResult = .success(FfiExclusionAdd(
            exclusion: FfiExclusion(exclusionId: "x", displayName: "Movies", path: "/Users/me/Movies",
                                    createdUnixMs: 1, kind: .path),
            outcome: .added))

        await vm.exclude(vm.scanResult!.files[0], folder: true)

        XCTAssertEqual(mock.excludeLargeFileLast?.grantID, "grant")
        XCTAssertEqual(mock.excludeLargeFileLast?.candidateID, "a")
        XCTAssertEqual(mock.excludeLargeFileLast?.folder, true)
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, scansBefore + 1)
        XCTAssertEqual(vm.itemActionMessage, String(format: String(localized: "largeOldFiles.exclude.done"), "Movies"))
    }

    func testAFailedExclusionIsNotReportedAsDone() async {
        let (vm, mock) = await loaded()
        let scansBefore = mock.scanLargeOldFilesInvocations
        mock.excludeLargeFileResult = .failure(EmeraldError.InternalError(msg: "unavailable"))

        await vm.exclude(vm.scanResult!.files[0], folder: false)

        XCTAssertEqual(vm.itemActionMessage, String(localized: "exclusions.message.saveFailed"))
        XCTAssertEqual(mock.scanLargeOldFilesInvocations, scansBefore)
    }

    func testAChangeToTheListElsewhereRescansAShownResult() async {
        let (vm, mock) = await loaded()
        let scansBefore = mock.scanLargeOldFilesInvocations

        NotificationCenter.default.post(name: .emeraldExclusionsDidChange, object: nil)
        for _ in 0..<50 where mock.scanLargeOldFilesInvocations == scansBefore { await Task.yield() }

        XCTAssertEqual(mock.scanLargeOldFilesInvocations, scansBefore + 1)
        _ = vm
    }

    func testSizeMenuHasPurgesFiveMegabyteStep() async {
        let mock = MockEmeraldEngine()
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        vm.selectSize(.mb5)
        XCTAssertEqual(vm.minSizeMb, 5)
        XCTAssertEqual(vm.sizeOption, .mb5)
        XCTAssertNil(vm.criteriaValidationMessage)
    }
}

@MainActor
final class DuplicateProtectionTests: XCTestCase {
    func testCopiesInAGitProjectCannotBeSelectedOneByOneOrAllAtOnce() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        vm.scanResult = FfiDuplicateScanResult(
            totalGroups: 1, totalWastedSpace: 10, totalLogicalWastedSpace: 10, totalReclaimableCapacity: nil,
            scanDurationMs: 1,
            metrics: FfiDuplicateScanMetrics(elapsedMs: 1, filesSeen: 3, cheapFingerprints: 0, fullHashes: 0,
                                             cancellationChecks: 0, rssStartBytes: nil, rssEndBytes: nil,
                                             maxObservedOpenFds: nil),
            groups: [FfiDuplicateGroup(candidates: [
                FfiDuplicateCandidate(candidateId: "keep", displayName: "logo.png", locationLabel: "Selected", isKeeper: true, protected: false),
                FfiDuplicateCandidate(candidateId: "free", displayName: "logo.png", locationLabel: "Selected", isKeeper: false, protected: false),
                FfiDuplicateCandidate(candidateId: "git", displayName: "logo.png", locationLabel: "Selected", isKeeper: false, protected: true),
            ], fileCount: 3, fileSize: 5, logicalWastedBytes: 10, reclaimableCapacity: nil, keeperCandidateId: "keep")])

        vm.toggleSelection(candidateId: "git")
        XCTAssertTrue(vm.selectedCandidateIds.isEmpty)
        vm.selectAllDuplicates()
        XCTAssertEqual(vm.selectedCandidateIds, ["free"])
    }
}

// Purge `LargeFileThumbnailServiceTests` (MIT, © 2026 Jithin Sabu, commit 7ef6695), on XCTest.
final class LargeFileThumbnailServiceTests: XCTestCase {
    func testOversizedQuickLookBitmapsShrinkToTheRowSlot() throws {
        let fitted = LargeFileThumbnailService.fittedThumbnail(try solidImage(pixels: 512), pointSize: 28, scale: 2)
        let cg = try XCTUnwrap(fitted.cgImage(forProposedRect: nil, context: nil, hints: nil))
        XCTAssertLessThanOrEqual(cg.width, 56)
        XCTAssertLessThanOrEqual(cg.height, 56)
        XCTAssertEqual(fitted.size, NSSize(width: 28, height: 28))
        XCTAssertLessThanOrEqual(LargeFileThumbnailService.pixelCost(of: fitted), 56 * 56 * 4)
    }

    func testThumbnailsAlreadyAtSlotSizeAreLeftAsIs() throws {
        let fitted = LargeFileThumbnailService.fittedThumbnail(try solidImage(pixels: 32), pointSize: 28, scale: 2)
        let cg = try XCTUnwrap(fitted.cgImage(forProposedRect: nil, context: nil, hints: nil))
        XCTAssertEqual(cg.width, 32)
        XCTAssertEqual(cg.height, 32)
    }

    private func solidImage(pixels: Int) throws -> NSImage {
        let context = try XCTUnwrap(CGContext(
            data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(CGColor(red: 0.2, green: 0.4, blue: 0.8, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: pixels, height: pixels))
        return NSImage(cgImage: try XCTUnwrap(context.makeImage()), size: NSSize(width: pixels, height: pixels))
    }
}

@MainActor
final class LargeFileThumbnailAndSummaryTests: XCTestCase {
    private let first = FfiLargeFile(candidateId: "first", displayName: "beach.jpg", locationLabel: "Owned", size: 100, ageDays: 400)
    private let second = FfiLargeFile(candidateId: "second", displayName: "clip.mov", locationLabel: "Owned", size: 200, ageDays: 400)
    private let machine = FfiLargeFileSkippedFolder(displayName: "Windows.pvm", relativeLocation: "VMs", size: 4096,
                                                    kind: .virtualMachine, folderId: "vm-folder", source: "Parallels Desktop",
                                                    sizeComplete: true)

    private func loaded() async -> (LargeOldFilesViewModel, MockEmeraldEngine) {
        let mock = MockEmeraldEngine()
        mock.scanLargeOldFilesResult = .success(FfiLargeFileScanResult(
            files: [first, second], totalSize: 300, terminal: .completed, issueReasons: [], skippedFolders: [machine]))
        let vm = LargeOldFilesViewModel(engine: mock, selectedStorage: mock)
        await vm.performScan(grantID: "owned-grant")
        return (vm, mock)
    }

    func testThumbnailsLoadThroughTheEngineOnlyForCurrentRows() async {
        let (vm, mock) = await loaded()
        mock.largeFileThumbnailImage = NSImage(size: NSSize(width: 4, height: 4))

        let image = await vm.thumbnail(for: first, pointSize: 32, scale: 2)
        XCTAssertNotNil(image)
        XCTAssertEqual(mock.largeFileThumbnailRequests, ["first"])

        // Changed since the scan: the row keeps its plain icon and asks for nothing more.
        mock.largeFileItemActionResult = FfiStorageItemActionResult(terminal: .rejected, reason: .identityChanged)
        await vm.performItemAction(second, action: .quickLook)
        let stale = await vm.thumbnail(for: second, pointSize: 32, scale: 2)
        XCTAssertNil(stale)
        let foreign = FfiLargeFile(candidateId: "other", displayName: "x.png", locationLabel: "Owned", size: 1, ageDays: 1)
        let notInScan = await vm.thumbnail(for: foreign, pointSize: 32, scale: 2)
        XCTAssertNil(notInScan)
        XCTAssertEqual(mock.largeFileThumbnailRequests, ["first"])
    }

    func testThumbnailKeysBelongToOneScan() async {
        let (vm, _) = await loaded()
        let before = vm.thumbnailKey(for: first)
        await vm.performScan(grantID: "owned-grant")
        XCTAssertNotEqual(vm.thumbnailKey(for: first), before)
    }

    func testSummaryFoldersOpenInFinderThroughTheEngineByTheirOpaqueID() async {
        let (vm, mock) = await loaded()

        await vm.revealFolder(machine)
        XCTAssertEqual(mock.largeFileFolderActionLastFolderID, "vm-folder")
        XCTAssertEqual(mock.largeFileFolderActionLastGrantID, "owned-grant")
        XCTAssertNil(vm.itemActionMessage)

        mock.largeFileFolderActionResult = FfiStorageItemActionResult(terminal: .rejected, reason: .identityChanged)
        await vm.revealFolder(machine)
        XCTAssertEqual(vm.itemActionMessage, String(localized: "largeOldFiles.action.changed"))
    }
}
