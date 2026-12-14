import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

private actor DeferredDownloadsScan: SelectedDownloadsAccessService {
    let review: FfiSelectedDownloadsReview
    private var pending: CheckedContinuation<FfiSelectedDownloadsReview, Never>?
    private var started: CheckedContinuation<Void, Never>?
    init(review: FfiSelectedDownloadsReview) { self.review = review }

    nonisolated func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        .init(defaultMode: .trash, allowedModes: [.trash],
              requiresExplicitSelection: true, requiresDestructiveConfirmation: true)
    }

    func scan(grantID: String, oldDays: UInt64, callback: FfiProgressCallback,
              cancelToken: CancellationToken) async throws -> FfiSelectedDownloadsReview {
        await withCheckedContinuation { continuation in
            pending = continuation
            started?.resume()
            started = nil
        }
    }

    func waitUntilStarted() async {
        if pending != nil { return }
        await withCheckedContinuation { started = $0 }
    }

    func finish() {
        pending?.resume(returning: review)
        pending = nil
    }

    func cleanupDownloads(grantID: String, candidateIDs: [String],
                          options: FfiCleanupOptions) async throws -> FfiCleanupResult {
        XCTFail("This scan-only fixture must never execute cleanup")
        throw FileAccessError.denied
    }
}

/// Selected-folder, opaque-ID coverage for ``DownloadsCleanupViewModel``.
@MainActor
final class DownloadsCleanupViewModelTests: XCTestCase {
    func testScreenshotsScopeUsesExplicitOpaqueSelectionAndBlocksOtherCategories() async throws {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "Screenshot 2026-10-15.png", size: 8, category: .screenshot),
            makeItem(id: opaqueID("b"), name: "Installer.dmg", size: 20, category: .installer)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: .screenshots)
        await vm.performScan(grantID: "fixture-captures")
        XCTAssertEqual(vm.reviewScope.feature, .screenshotsClean)
        XCTAssertEqual(vm.deletionMode, .trash)
        XCTAssertEqual(vm.availableDeletionModes, [.trash])
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertFalse(vm.canClean)
        XCTAssertEqual(vm.reviewItems.map(\.candidateId), [opaqueID("a")])
        XCTAssertEqual(vm.reviewLogicalBytes, 8)
        vm.toggleSelection(candidateID: opaqueID("b"))
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        vm.toggleSelection(candidateID: opaqueID("a"))
        XCTAssertEqual(vm.selectedBytesTotal, 8)
        vm.requestClean()
        let frozen = try XCTUnwrap(vm.confirmation)
        XCTAssertEqual(frozen.items.map(\.id), [opaqueID("a")])
        XCTAssertEqual(frozen.logicalBytes, 8)
        vm.selectedCandidateIDs.insert(opaqueID("b"))
        XCTAssertFalse(vm.canClean)
        await vm.executeCleanup(confirmationID: frozen.id)
        XCTAssertEqual(mock.cleanupInvocations, 0)
    }

    func testScreenshotsCancelRescanAndRevokeRejectOldConfirmation() async throws {
        for boundary in ["cancel", "rescan", "revoke"] {
            let mock = MockEmeraldEngine()
            mock.scanDownloadsResult = .success(makeResult(items: [
                makeItem(id: opaqueID("a"), name: "Screenshot 2026-10-15.png", size: 8, category: .screenshot)
            ]))
            let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: .screenshots)
            await vm.performScan(grantID: "fixture-captures")
            selectAllShown(vm)
            vm.requestClean()
            let frozen = try XCTUnwrap(vm.confirmation)
            switch boundary {
            case "cancel": vm.cancelConfirmation(id: frozen.id)
            case "rescan": await vm.performScan(grantID: "fixture-captures")
            default: vm.invalidateAccess()
            }
            await vm.executeCleanup(confirmationID: frozen.id)
            XCTAssertNil(vm.confirmation, boundary)
            XCTAssertEqual(mock.cleanupInvocations, 0, boundary)
        }
    }

    func testScreenshotsSortKeepsIdentityAndCancelReviewClearsSelection() async {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "Screenshot 2026-10-15.png", size: 8, category: .screenshot),
            makeItem(id: opaqueID("b"), name: "Screenshot 2026-10-15.png", size: 16, category: .screenshot)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: .screenshots)
        await vm.performScan(grantID: "fixture-captures")
        vm.toggleSelection(candidateID: opaqueID("a"))
        for order in DownloadsCleanupViewModel.SortOrder.allCases {
            vm.sortOrder = order
            _ = vm.filteredAndSorted(vm.reviewItems)
            XCTAssertEqual(vm.selectedCandidateIDs, [opaqueID("a")])
            XCTAssertEqual(vm.selectedBytesTotal, 8)
        }
        vm.restartFlow()
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertNil(vm.confirmation)
        XCTAssertNil(vm.reviewGrantID)
        XCTAssertEqual(mock.cleanupInvocations, 0)
    }

    func testScreenshotsLateResultCannotRestoreRevokedReview() async {
        let service = DeferredDownloadsScan(review: makeResult(items: [
            makeItem(id: opaqueID("a"), name: "Screenshot 2026-10-15.png", size: 8, category: .screenshot)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: service, reviewScope: .screenshots)
        let task = Task { await vm.performScan(grantID: "fixture-captures") }
        await service.waitUntilStarted()
        vm.invalidateAccess()
        await service.finish()
        await task.value
        XCTAssertNil(vm.scanResult)
        XCTAssertNil(vm.reviewGrantID)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        guard case .error = vm.flowState else { return XCTFail("Revoked access is not empty success") }
    }

    func testScreenshotsPartialEmptyRemainsPartialAndDoesNotEnableCleanup() async {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(.init(items: [], totalSize: 0, scannedCount: 1,
            skippedCount: 1, terminal: .partial, issueReasons: [.inputUnavailable], cleanupAvailable: false))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: .screenshots)
        await vm.performScan(grantID: "fixture-captures")
        guard case .partial(.scan) = vm.flowState else { return XCTFail("Partial access is not empty success") }
        XCTAssertFalse(vm.canClean)
        XCTAssertTrue(vm.reviewItems.isEmpty)
    }

    func testInstallersScopeStartsUnselectedAndCannotIncludeOtherCategories() async throws {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "A.dmg", size: 8, category: .installer),
            makeItem(id: opaqueID("b"), name: "A.zip", size: 16, category: .archiveRemnant)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: .installers)
        await vm.performScan(grantID: "fixture-grant")
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertEqual(vm.reviewItems.map(\.candidateId), [opaqueID("a")])
        XCTAssertEqual(vm.reviewLogicalBytes, 8)
        XCTAssertEqual(vm.exportTable().rows.count, 1)
        vm.toggleSelection(candidateID: opaqueID("b"))
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        selectAllShown(vm)
        XCTAssertEqual(vm.selectedCandidateIDs, [opaqueID("a")])
        vm.requestClean()
        let confirmation = try XCTUnwrap(vm.confirmation)
        XCTAssertEqual(confirmation.items.map(\.id), [opaqueID("a")])
        XCTAssertEqual(confirmation.logicalBytes, 8)
        vm.selectedCandidateIDs.insert(opaqueID("b"))
        XCTAssertFalse(vm.canClean)
        vm.requestClean()
        XCTAssertNil(vm.confirmation)
        await vm.executeCleanup(confirmationID: confirmation.id)
        XCTAssertEqual(mock.cleanupInvocations, 0)
    }

    func testSelectionSummaryReadsLikeEveryOtherToolsBar() async {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "A.dmg", size: 8, category: .installer),
            makeItem(id: opaqueID("b"), name: "B.dmg", size: 16, category: .installer)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: .installers)
        await vm.performScan(grantID: "fixture-grant")
        // The same "N selected · size" line as every other tool's bar.
        vm.toggleSelection(candidateID: opaqueID("a"))
        XCTAssertEqual(vm.selectionSummary, "1 selected · \(UInt64(8).formattedBytes)")
        selectAllShown(vm)
        XCTAssertEqual(vm.selectionSummary, "2 selected · \(UInt64(24).formattedBytes)")
    }

    func testInstallersCancelAndReplayUseExistingFrozenConfirmationGuard() async throws {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "A.dmg", size: 8, category: .installer)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: .installers)
        await vm.performScan(grantID: "fixture-grant")
        selectAllShown(vm)
        vm.requestClean()
        let cancelled = try XCTUnwrap(vm.confirmation)
        vm.cancelConfirmation(id: cancelled.id)
        await vm.executeCleanup(confirmationID: cancelled.id)
        XCTAssertEqual(mock.cleanupInvocations, 0)
        vm.requestClean()
        let current = try XCTUnwrap(vm.confirmation)
        await vm.executeCleanup(confirmationID: current.id)
        await vm.executeCleanup(confirmationID: current.id)
        XCTAssertEqual(mock.cleanupInvocations, 1)
        XCTAssertEqual(mock.cleanupLastFilePaths, [opaqueID("a")])
        XCTAssertEqual(mock.cleanupLastFeature, .downloadsClean)
        XCTAssertEqual(mock.cleanupLastOptions?.useTrash, true)
        XCTAssertEqual(mock.cleanupLastOptions?.secureDelete, false)
    }

    func testInstallersSortKeepsIdentityAndReviewCancelClearsIntent() async {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "Same.dmg", size: 8, category: .installer),
            makeItem(id: opaqueID("b"), name: "Same.dmg", size: 16, category: .installer)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: .installers)
        await vm.performScan(grantID: "fixture-grant")
        vm.toggleSelection(candidateID: opaqueID("a"))
        for order in DownloadsCleanupViewModel.SortOrder.allCases {
            vm.sortOrder = order
            _ = vm.filteredAndSorted(vm.reviewItems)
            XCTAssertEqual(vm.selectedCandidateIDs, [opaqueID("a")])
            XCTAssertEqual(vm.selectedBytesTotal, 8)
        }
        vm.requestClean()
        vm.restartFlow()
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }

    func testInstallersEmptyPartialDoesNotBecomeCompletedSuccess() async {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("b"), name: "A.zip", size: 16, category: .archiveRemnant)
        ], terminal: .partial, issueReasons: [.identityChanged], cleanupAvailable: false))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: .installers)
        await vm.performScan(grantID: "fixture-grant")
        XCTAssertTrue(vm.reviewItems.isEmpty)
        XCTAssertEqual(vm.reviewLogicalBytes, 0)
        XCTAssertEqual(vm.flowState, .partial(.scan(issueReasons: [.identityChanged], cleanupAvailable: false)))
        XCTAssertFalse(vm.canClean)
    }

    func testInstallersLateScanCannotRestoreRevokedReview() async {
        let service = DeferredDownloadsScan(review: makeResult(items: [
            makeItem(id: opaqueID("a"), name: "A.dmg", size: 8, category: .installer)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: service, reviewScope: .installers)
        let scan = Task { await vm.performScan(grantID: "fixture-grant") }
        await service.waitUntilStarted()
        vm.invalidateAccess()
        let state = vm.flowState
        await service.finish()
        await scan.value
        XCTAssertEqual(vm.flowState, state)
        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.reviewItems.isEmpty)
        XCTAssertFalse(vm.canClean)
    }

    func testLateSuccessfulScanCannotRestoreRevokedOrCancelledReview() async {
        for revoke in [true, false] {
            let service = DeferredDownloadsScan(review: makeResult(items: [
                makeItem(id: opaqueID("a"), name: "fixture.dmg", size: 8, category: .installer)
            ]))
            let vm = DownloadsCleanupViewModel(selectedDownloads: service)
            let scan = Task { await vm.performScan(grantID: "fixture-grant") }
            await service.waitUntilStarted()
            if revoke { vm.invalidateAccess() } else { vm.cancelScan() }
            let terminal = vm.flowState
            await service.finish()
            await scan.value
            XCTAssertEqual(vm.flowState, terminal)
            XCTAssertNil(vm.scanResult)
            XCTAssertNil(vm.confirmation)
            XCTAssertFalse(vm.canClean)
        }
    }

    func testCleanupWithoutConfirmationCannotInvokeService() async {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "a.dmg", size: 8, category: .installer)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        await vm.performScan(grantID: "fixture-grant")
        vm.selectedCandidateIDs = [opaqueID("a")]
        await vm.executeCleanup(confirmationID: UUID())
        XCTAssertEqual(mock.cleanupInvocations, 0)
    }

    func testSelectionChangeAfterConfirmationCannotInvokeService() async {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "a.dmg", size: 8, category: .installer),
            makeItem(id: opaqueID("b"), name: "b.dmg", size: 16, category: .installer)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        await vm.performScan(grantID: "fixture-grant")
        vm.selectedCandidateIDs = [opaqueID("a")]
        vm.requestClean()
        let id = vm.confirmation!.id
        vm.selectedCandidateIDs = [opaqueID("b")]
        await vm.executeCleanup(confirmationID: id)
        XCTAssertEqual(mock.cleanupInvocations, 0)
    }

    func testCancelledCallbackCannotExecuteReplacementAndReplayCannotMutate() async throws {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "a.dmg", size: 8, category: .installer)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        await vm.performScan(grantID: "fixture-grant")
        vm.selectedCandidateIDs = [opaqueID("a")]
        vm.requestClean()
        let first = try XCTUnwrap(vm.confirmation)
        XCTAssertEqual(first.items.map(\.id), [opaqueID("a")])
        XCTAssertEqual(first.logicalBytes, 8)
        vm.cancelConfirmation(id: first.id)
        await vm.executeCleanup(confirmationID: first.id)
        XCTAssertEqual(mock.cleanupInvocations, 0)
        vm.requestClean()
        let replacement = try XCTUnwrap(vm.confirmation)
        vm.cancelConfirmation(id: first.id)
        await vm.executeCleanup(confirmationID: first.id)
        XCTAssertEqual(vm.confirmation?.id, replacement.id)
        XCTAssertEqual(mock.cleanupInvocations, 0)
        await vm.executeCleanup(confirmationID: replacement.id)
        await vm.executeCleanup(confirmationID: replacement.id)
        XCTAssertEqual(mock.cleanupInvocations, 1)
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertFalse(vm.canClean)
    }

    func testRevokeAndRescanInvalidateFrozenConfirmation() async throws {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "a.dmg", size: 8, category: .installer)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        for invalidate in [false, true] {
            await vm.performScan(grantID: "fixture-grant")
            vm.selectedCandidateIDs = [opaqueID("a")]
            vm.requestClean()
            let old = try XCTUnwrap(vm.confirmation)
            if invalidate { vm.invalidateAccess() }
            else { await vm.performScan(grantID: "different-grant") }
            await vm.executeCleanup(confirmationID: old.id)
            XCTAssertNil(vm.confirmation)
            XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
            XCTAssertEqual(mock.cleanupInvocations, 0)
        }
    }

    func testForgedSelectionAndDuplicateCandidateIDsCannotPrepare() async {
        let mock = MockEmeraldEngine()
        let item = makeItem(id: opaqueID("a"), name: "a.dmg", size: 8, category: .installer)
        mock.scanDownloadsResult = .success(makeResult(items: [item]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        await vm.performScan(grantID: "fixture-grant")
        vm.selectedCandidateIDs = [opaqueID("a"), opaqueID("b")]
        vm.requestClean()
        XCTAssertNil(vm.confirmation)
        vm.scanResult = makeResult(items: [item, item])
        vm.selectedCandidateIDs = [opaqueID("a")]
        vm.requestClean()
        XCTAssertNil(vm.confirmation)
    }

    #if DEBUG
    func testFolderAccessScanPartialFixtureHasSafeRowsAndDisablesCleanup() {
        let vm = DownloadsCleanupViewModel.makeFixture(mode: .scanPartial)

        let result = try! XCTUnwrap(vm.scanResult)
        XCTAssertFalse(result.items.isEmpty)
        XCTAssertTrue(result.items.allSatisfy { item in
            !item.displayName.contains("/")
                && !item.locationLabel.contains("/")
                && !item.displayName.contains("file:")
                && !item.locationLabel.contains("file:")
        })
        XCTAssertEqual(result.terminal, .partial)
        XCTAssertEqual(result.issueReasons, [.identityChanged])
        XCTAssertFalse(result.cleanupAvailable)
        XCTAssertEqual(vm.folderAccessMatrixFixtureMarker, "downloads-partial-scan")
        XCTAssertEqual(
            vm.flowState,
            .partial(.scan(issueReasons: [.identityChanged], cleanupAvailable: false))
        )

        vm.selectedCandidateIDs = Set(result.items.map(\.candidateId))
        XCTAssertFalse(vm.canClean)
        vm.requestClean()
        XCTAssertFalse(vm.showConfirmation)
    }

    func testFolderAccessCleanupPartialRequiresSelectionAndTrashConfirmation() async {
        let vm = DownloadsCleanupViewModel.makeFixture(mode: .cleanupPartial)
        let result = try! XCTUnwrap(vm.scanResult)
        let candidateID = try! XCTUnwrap(result.items.first?.candidateId)

        XCTAssertEqual(result.terminal, .partial)
        XCTAssertEqual(result.issueReasons, [.entryBudgetExceeded])
        XCTAssertTrue(result.cleanupAvailable)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertFalse(vm.canClean)
        XCTAssertEqual(vm.deletionMode, .trash)

        vm.toggleSelection(candidateID: candidateID)
        XCTAssertTrue(vm.canClean)
        vm.requestClean()
        XCTAssertTrue(vm.showConfirmation)

        await vm.executeCleanup(confirmationID: vm.confirmation!.id)

        XCTAssertEqual(
            vm.flowState,
            .partial(.cleanup(
                filesDeleted: 0,
                bytesFreed: 0,
                errors: ["Selected item could not be moved to Trash"]
            ))
        )
        XCTAssertEqual(vm.cleanupResult?.errors, ["Selected item could not be moved to Trash"])
        XCTAssertEqual(vm.folderAccessMatrixFixtureMarker, "downloads-cleanup-partial")
    }

    func testFolderAccessFixtureServiceNeverCreatesURLs() {
        let service = FolderAccessMatrixFixtureService(mode: .cleanupPartial)
        let storedValues = Mirror(reflecting: service).children.map(\.value)

        XCTAssertFalse(storedValues.isEmpty)
        XCTAssertTrue(storedValues.allSatisfy {
            !String(reflecting: type(of: $0)).contains("URL")
        })
        XCTAssertTrue(storedValues.compactMap { $0 as? String }.allSatisfy {
            !$0.contains("/") && !$0.contains("file:")
        })
        XCTAssertTrue(service.review.items.allSatisfy {
            !$0.candidateId.contains("/")
                && !$0.displayName.contains("/")
                && !$0.locationLabel.contains("/")
        })
    }

    func testFolderAccessUnknownLaunchArgumentsUseDefaultConstruction() {
        XCTAssertEqual(
            folderAccessMatrixFixtureMode(arguments: [
                "EmeraldCore", "-hasCompletedOnboarding", "YES",
                "-uiTestFolderAccessMatrix", "PARTIAL"
            ]),
            .scanPartial
        )
        XCTAssertEqual(
            folderAccessMatrixFixtureMode(arguments: [
                "EmeraldCore", "-uiTestFolderAccessMatrix", "CLEANUP_PARTIAL"
            ]),
            .cleanupPartial
        )

        XCTAssertNil(folderAccessMatrixFixtureMode(arguments: ["EmeraldCore"]))
        XCTAssertNil(folderAccessMatrixFixtureMode(arguments: [
            "EmeraldCore", "-uiTestFolderAccessMatrix"
        ]))
        XCTAssertNil(folderAccessMatrixFixtureMode(arguments: [
            "EmeraldCore", "-uiTestFolderAccessMatrix", "UNKNOWN"
        ]))
        XCTAssertNil(folderAccessMatrixFixtureMode(arguments: [
            "EmeraldCore", "-uiTestFolderAccessMatrix", "PARTIAL", "EXTRA"
        ]))
    }
    #endif

    func testPerformScanUsesGrantAndStartsDefaultUnselected() async {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "installer.dmg", size: 100, category: .installer, ageDays: 365),
            makeItem(id: opaqueID("b"), name: "archive.zip", size: 50, category: .archiveRemnant, ageDays: 30)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        vm.oldThresholdDays = 90

        await vm.performScan(grantID: "bookmark-grant")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.items.count, 2)
        XCTAssertEqual(mock.scanDownloadsInvocations, 1)
        XCTAssertEqual(mock.scanDownloadsLastGrantID, "bookmark-grant")
        XCTAssertEqual(mock.scanDownloadsLastOldDays, 90)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
    }

    func testPerformScanPublishesBoundedProgress() async {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsProgressEvents = [
            progress(current: 0, percentage: 0),
            progress(current: 2, percentage: 32),
            progress(current: 2, percentage: 100)
        ]
        mock.scanDownloadsResult = .success(makeResult(items: [
            makeItem(id: opaqueID("a"), name: "installer.dmg", size: 100, category: .installer),
            makeItem(id: opaqueID("b"), name: "archive.zip", size: 50, category: .archiveRemnant)
        ]))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)

        await vm.performScan(grantID: "bookmark-grant")

        XCTAssertEqual(vm.reviewedEntryCount, 2)
        XCTAssertEqual(vm.scanProgress, 1, accuracy: 0.001)
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testLateProgressFromPreviousScanCannotOverwriteCurrentScan() async {
        let mock = MockEmeraldEngine()
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        await vm.performScan(grantID: "grant-a")
        XCTAssertEqual(mock.scanDownloadsCallbackCount, 1)

        mock.scanDownloadsDelayNanos = 200_000_000
        let currentScan = Task { await vm.performScan(grantID: "grant-b") }
        while mock.scanDownloadsCallbackCount < 2 { await Task.yield() }
        mock.emitDownloadsProgress(callbackAt: 1, progress: progress(current: 32, percentage: 32))
        try? await Task.sleep(nanoseconds: 20_000_000)
        XCTAssertEqual(vm.reviewedEntryCount, 32)
        XCTAssertEqual(vm.scanProgress, 0.32, accuracy: 0.001)

        mock.emitDownloadsProgress(callbackAt: 0, progress: progress(current: 9_999, percentage: 99))
        try? await Task.sleep(nanoseconds: 20_000_000)
        XCTAssertEqual(vm.reviewedEntryCount, 32)
        XCTAssertEqual(vm.scanProgress, 0.32, accuracy: 0.001)
        await currentScan.value
    }

    func testPerformScanFailureIsTypedAsErrorState() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-permission-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .failure(ScanFailure())
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)

        await vm.performScan(grantID: "bookmark-grant")

        XCTAssertEqual(vm.flowState, .error("Something went wrong. Try again."))
    }

    func testCancelledScanNeverClaimsLoaded() async {
        let mock = MockEmeraldEngine()
        mock.scanDownloadsResult = .success(makeResult(items: [], terminal: .cancelled))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)

        await vm.performScan(grantID: "bookmark-grant")

        XCTAssertEqual(vm.flowState, .idle)
    }

    func testToggleSelectionUsesOpaqueCandidateID() {
        let vm = DownloadsCleanupViewModel(selectedDownloads: MockEmeraldEngine())
        let id = opaqueID("a")
        vm.scanResult = makeResult(items: [makeItem(id: id, name: "A.dmg", size: 8, category: .installer)])
        vm.toggleSelection(candidateID: id)
        XCTAssertEqual(vm.selectedCandidateIDs, [id])
        vm.toggleSelection(candidateID: id)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
    }

    func testSelectAllVisibleObeysTypedCategoryFilter() {
        let vm = DownloadsCleanupViewModel(selectedDownloads: MockEmeraldEngine())
        let installerA = opaqueID("a")
        let archive = opaqueID("b")
        let installerC = opaqueID("c")
        vm.scanResult = makeResult(items: [
            makeItem(id: installerA, name: "a.dmg", size: 100, category: .installer),
            makeItem(id: archive, name: "b.zip", size: 200, category: .archiveRemnant),
            makeItem(id: installerC, name: "c.dmg", size: 300, category: .installer)
        ])
        vm.categoryFilter = .installer

        selectAllShown(vm)

        XCTAssertEqual(vm.selectedCandidateIDs, [installerA, installerC])
    }

    func testSelectedBytesTotalUsesOpaqueSelection() {
        let vm = DownloadsCleanupViewModel(selectedDownloads: MockEmeraldEngine())
        let first = opaqueID("a")
        let second = opaqueID("b")
        vm.scanResult = makeResult(items: [
            makeItem(id: first, name: "a", size: 1_000, category: .installer),
            makeItem(id: second, name: "b", size: 3_000, category: .oldDownload)
        ])
        vm.selectedCandidateIDs = [first, second]

        XCTAssertEqual(vm.selectedBytesTotal, 4_000)
    }

    func testOverflowCannotTrapOrProduceExecutableZeroByteConfirmation() async {
        let mock = MockEmeraldEngine()
        var result = makeResult(items: [
            makeItem(id: "first", name: "First", size: 0, category: .installer),
            makeItem(id: "second", name: "Second", size: 0, category: .installer),
        ])
        result.items[0].size = .max
        result.items[1].size = 1
        result.totalSize = .max
        mock.scanDownloadsResult = .success(result)
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        await vm.performScan(grantID: "grant")
        vm.selectedCandidateIDs = ["first", "second"]
        XCTAssertEqual(vm.selectedBytesTotal, .max)
        vm.requestClean()
        XCTAssertNotNil(vm.confirmation)
        XCTAssertNil(vm.confirmation?.logicalBytes)
        await vm.executeCleanup(confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(mock.cleanupInvocations, 0)
    }

    func testFilteredAndSortedUsesTypedCategoryAndSafeName() {
        let vm = DownloadsCleanupViewModel(selectedDownloads: MockEmeraldEngine())
        vm.sortOrder = .size
        let items = [
            makeItem(id: opaqueID("a"), name: "small", size: 100, category: .installer),
            makeItem(id: opaqueID("b"), name: "big", size: 1_000, category: .installer),
            makeItem(id: opaqueID("c"), name: "archive", size: 500, category: .archiveRemnant)
        ]
        vm.categoryFilter = .installer

        XCTAssertEqual(vm.filteredAndSorted(items).map(\.displayName), ["big", "small"])
    }

    func testIdentityPartialShowsRowsAndDisablesCleanup() async {
        let mock = MockEmeraldEngine()
        let candidateID = opaqueID("a")
        mock.scanDownloadsResult = .success(makeResult(
            items: [
                makeItem(
                    id: candidateID,
                    name: "retained.dmg",
                    size: 100,
                    category: .installer
                )
            ],
            terminal: .partial,
            issueReasons: [.identityChanged],
            cleanupAvailable: false
        ))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)

        await vm.performScan(grantID: "bookmark-grant")

        XCTAssertEqual(vm.scanResult?.items.map(\.candidateId), [candidateID])
        XCTAssertEqual(
            vm.flowState,
            .partial(.scan(issueReasons: [.identityChanged], cleanupAvailable: false))
        )
        XCTAssertEqual(vm.scanResult?.issueReasons.map(\.protectionLabel), ["Item changed during scan"])
        vm.selectedCandidateIDs = [candidateID]
        XCTAssertFalse(vm.canClean)
        vm.requestClean()
        XCTAssertFalse(vm.showConfirmation)
        await vm.executeCleanup(confirmationID: UUID())
        XCTAssertEqual(mock.cleanupInvocations, 0)
        XCTAssertEqual(
            vm.flowState,
            .partial(.scan(issueReasons: [.identityChanged], cleanupAvailable: false))
        )
    }

    func testBudgetPartialShowsRowsAndAllowsExplicitCleanup() async {
        let mock = MockEmeraldEngine()
        let candidateID = opaqueID("a")
        mock.scanDownloadsResult = .success(makeResult(
            items: [
                makeItem(
                    id: candidateID,
                    name: "budgeted.dmg",
                    size: 100,
                    category: .installer
                )
            ],
            terminal: .partial,
            issueReasons: [.entryBudgetExceeded],
            cleanupAvailable: true
        ))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)

        await vm.performScan(grantID: "bookmark-grant")

        XCTAssertEqual(vm.scanResult?.items.map(\.candidateId), [candidateID])
        XCTAssertEqual(
            vm.flowState,
            .partial(.scan(issueReasons: [.entryBudgetExceeded], cleanupAvailable: true))
        )
        XCTAssertFalse(vm.canClean)
        vm.selectedCandidateIDs = [candidateID]
        XCTAssertTrue(vm.canClean)
        vm.requestClean()
        XCTAssertTrue(vm.showConfirmation)
    }

    func testCleanupPerItemErrorsBecomePartialNotCompleted() async {
        let mock = MockEmeraldEngine()
        mock.cleanupResult = .success(FfiCleanupResult(
            filesDeleted: 1,
            bytesFreed: 200,
            errors: ["A selected item could not be moved to Trash"],
            durationSecs: 0.1
        ))
        let candidateID = opaqueID("a")
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        await vm.performScan(grantID: "bookmark-grant")
        vm.scanResult = makeResult(items: [
            makeItem(id: candidateID, name: "old.dmg", size: 200, category: .installer)
        ])
        vm.selectedCandidateIDs = [candidateID]

        vm.requestClean()
        await vm.executeCleanup(confirmationID: vm.confirmation!.id)

        XCTAssertEqual(
            vm.flowState,
            .partial(.cleanup(
                filesDeleted: 1,
                bytesFreed: 200,
                errors: ["A selected item could not be moved to Trash"]
            ))
        )
        XCTAssertEqual(vm.cleanupResult?.errors, ["A selected item could not be moved to Trash"])
        XCTAssertNotEqual(
            vm.flowState,
            .completed(
                filesDeleted: 1,
                bytesFreed: 200,
                errors: ["A selected item could not be moved to Trash"]
            )
        )
    }

    func testExecuteCleanupUsesSameGrantOpaqueIDsAndTrashOnly() async {
        let mock = MockEmeraldEngine()
        mock.cleanupResult = .success(FfiCleanupResult(
            filesDeleted: 1, plannedFiles: 1, isDryRun: false,
            bytesFreed: 0, logicalBytesRemoved: 0, availableCapacityDelta: 0,
            availableCapacityMeasured: false, bytesReadyToReclaim: 200, mode: .trash,
            errors: [],
            durationSecs: 0.1
        ))
        let candidateID = opaqueID("a")
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        await vm.performScan(grantID: "bookmark-grant")
        vm.scanResult = makeResult(items: [
            makeItem(id: candidateID, name: "old.dmg", size: 200, category: .installer)
        ])
        vm.selectedCandidateIDs = [candidateID]

        vm.requestClean()
        await vm.executeCleanup(confirmationID: vm.confirmation!.id)

        XCTAssertEqual(vm.flowState, .completed(filesDeleted: 1, bytesFreed: 0, errors: []))
        XCTAssertEqual(mock.cleanupInvocations, 1)
        XCTAssertEqual(mock.cleanupLastFilePaths, [candidateID])
        XCTAssertEqual(mock.cleanupLastFeature, .downloadsClean)
        XCTAssertEqual(mock.cleanupLastOptions?.useTrash, true)
        XCTAssertEqual(vm.deletionMode, .trash)
        XCTAssertEqual(vm.availableDeletionModes, [.trash])
    }

    func testCleanupFailureRequiresFreshReviewWithoutRawCause() async {
        struct PreviewMismatch: LocalizedError {
            var errorDescription: String? { "identity mismatch: /private/path" }
        }
        let mock = MockEmeraldEngine()
        mock.cleanupResult = .failure(PreviewMismatch())
        let candidateID = opaqueID("a")
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock)
        await vm.performScan(grantID: "bookmark-grant")
        vm.scanResult = makeResult(items: [
            makeItem(id: candidateID, name: "old.dmg", size: 1, category: .oldDownload)
        ])
        vm.selectedCandidateIDs = [candidateID]

        vm.requestClean()
        await vm.executeCleanup(confirmationID: vm.confirmation!.id)

        XCTAssertEqual(vm.flowState, .error(String(localized: "deletionMode.rescanRequired")))
    }

    func testExportContainsSafeLabelsAndNoOpaqueIDOrPath() {
        let vm = DownloadsCleanupViewModel(selectedDownloads: MockEmeraldEngine())
        vm.scanResult = makeResult(items: [
            makeItem(id: opaqueID("a"), name: "installer.dmg", location: "Selected Downloads", size: 10, category: .installer)
        ])

        let export = vm.exportTable()

        XCTAssertEqual(export.headers, ["Name", "Location", "Category", "Size (bytes)", "Age (days)"])
        XCTAssertEqual(export.rows[0][0], "installer.dmg")
        XCTAssertEqual(export.rows[0][1], "Selected Downloads")
        XCTAssertFalse(export.rows.flatMap { $0 }.contains(opaqueID("a")))
        XCTAssertFalse(export.rows.flatMap { $0 }.contains { $0.contains("/") })
    }

    func testRestartFlowRevokesLocalSelectionState() {
        let vm = DownloadsCleanupViewModel(selectedDownloads: MockEmeraldEngine())
        vm.scanResult = makeResult(items: [])
        vm.selectedCandidateIDs = [opaqueID("a")]
        vm.flowState = .loaded

        vm.restartFlow()

        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }

    private func opaqueID(_ character: Character) -> String {
        String(repeating: String(character), count: 48)
    }

    private func makeItem(
        id: String,
        name: String,
        location: String = "Selected Folder",
        size: UInt64,
        category: FfiDownloadReviewCategory,
        ageDays: UInt64 = 1
    ) -> FfiDownloadReviewItem {
        FfiDownloadReviewItem(
            candidateId: id,
            displayName: name,
            locationLabel: location,
            size: size,
            category: category,
            ageDays: ageDays,
            defaultSelected: false
        )
    }

    private func makeResult(
        items: [FfiDownloadReviewItem],
        terminal: FfiScanTerminal = .completed,
        issueReasons: [FfiScanIssueReason] = [],
        cleanupAvailable: Bool = true
    ) -> FfiSelectedDownloadsReview {
        FfiSelectedDownloadsReview(
            items: items,
            totalSize: items.reduce(0) { $0 + $1.size },
            scannedCount: UInt64(items.count),
            skippedCount: 0,
            terminal: terminal,
            issueReasons: issueReasons,
            cleanupAvailable: cleanupAvailable
        )
    }

    private func progress(current: UInt64, percentage: Double) -> FfiProgressInfo {
        FfiProgressInfo(
            current: current,
            total: 10_000,
            message: "redacted fixture progress",
            percentage: percentage
        )
    }
}

/// Select All as the header does it: every row the category filter shows.
@MainActor
private func selectAllShown(_ vm: DownloadsCleanupViewModel) {
    vm.selectedCandidateIDs.formUnion(vm.filteredAndSorted(vm.scanResult?.items ?? []).map(\.candidateId))
}
