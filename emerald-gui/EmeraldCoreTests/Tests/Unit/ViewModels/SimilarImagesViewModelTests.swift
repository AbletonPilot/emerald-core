import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

@MainActor
final class SimilarImagesViewModelTests: XCTestCase {

    func testEmptyResultMessageDescribesTheSelectedFolderNotThePhotosLibrary() {
        // The scan reads only the chosen folder; Photos is never inspected.
        let message = String(localized: "similarImages.empty.message")
        XCTAssertFalse(message.localizedCaseInsensitiveContains("photo library"))
        XCTAssertTrue(message.localizedCaseInsensitiveContains("selected folder"))
    }

    func testDeniedScanDoesNotCollapseIntoGenericScanFailure() async {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .failure(FileAccessError.denied)
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "revoked-grant")
        XCTAssertNotEqual(vm.flowState, .error(.init(operation: .scan, grantID: "revoked-grant")),
                          "Known access denial needs folder-reselection guidance, not generic retry")
    }

    func testScanPreservesKnownAccessFailureKindsOnly() async {
        let cases: [(FileAccessError, AccessState)] = [
            (.denied, .denied), (.grantNotFound, .notRequested),
            (.staleBookmark, .staleBookmark), (.unavailable, .unavailable),
            (.volumeUnavailable, .unavailable),
        ]
        for (error, expected) in cases {
            let service = keeperService()
            service.scanResult = .failure(error)
            let vm = SimilarImagesViewModel(selectedImages: service)
            await vm.startScan(grantID: "grant")
            XCTAssertEqual(vm.flowState, .accessRequired(expected))
            XCTAssertNil(vm.review)
            XCTAssertNil(vm.confirmation)
            XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        }
        for error in [FileAccessError.identityChanged, .readOnlyVolume, .persistenceFailure] {
            let service = keeperService()
            service.scanResult = .failure(error)
            let vm = SimilarImagesViewModel(selectedImages: service)
            await vm.startScan(grantID: "grant")
            XCTAssertEqual(vm.flowState, .error(.init(operation: .scan, grantID: "grant")))
        }
    }

    func testRevocationPreservesActualStateAndInvalidatesOldConfirmation() async throws {
        for state in [AccessState.denied, .staleBookmark, .unavailable] {
            let service = keeperService()
            let vm = SimilarImagesViewModel(selectedImages: service)
            await vm.startScan(grantID: "old")
            await vm.loadThumbnail(candidateID: "keeper")
            vm.selectAllDuplicates()
            vm.requestClean()
            let frozen = try XCTUnwrap(vm.confirmation)
            vm.validateFolderAccess([FolderAccessGrant(id: "old", displayName: "Photos", state: state)])
            XCTAssertEqual(vm.flowState, .accessRequired(state))
            XCTAssertNil(vm.review)
            XCTAssertNil(vm.confirmation)
            XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
            XCTAssertTrue(vm.thumbnailDataByCandidateID.isEmpty)
            await vm.executeCleanup(confirmationID: frozen.id)
            XCTAssertEqual(service.cleanupInvocations, 0)
        }
    }

    func testRecoveryCancelKeepsGuidanceWithoutScanningOrCleanup() async {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        vm.presentAccessFailure(.denied)
        let selected = await vm.recoverFolderAccess { .cancelled }
        XCTAssertNil(selected)
        XCTAssertEqual(vm.flowState, .accessRequired(.denied))
        XCTAssertFalse(vm.isRequestingFolderAccess)
        XCTAssertNil(vm.review)
        XCTAssertEqual(service.scanInvocations, 0)
        XCTAssertEqual(service.cleanupInvocations, 0)
    }

    func testRecoveryScansOnlyReturnedGrantAndResetsKeeperSelectionAndConfirmation() async throws {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "old")
        await vm.chooseKeeper(candidateID: "copy")
        vm.selectAllDuplicates()
        vm.requestClean()
        let old = try XCTUnwrap(vm.confirmation)
        vm.validateFolderAccess([FolderAccessGrant(id: "other-saved", displayName: "Other", state: .granted)])
        let selected = await vm.recoverFolderAccess {
            .granted(FolderAccessGrant(id: "explicit-new", displayName: "New Photos", state: .granted))
        }
        XCTAssertEqual(selected, "explicit-new")
        XCTAssertEqual(service.scanGrantID, "explicit-new")
        XCTAssertEqual(service.scanInvocations, 2)
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.review?.groups.first?.keeperCandidateId, "keeper")
        XCTAssertEqual(vm.review?.groups.first?.reason, .highestResolution)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertNil(vm.confirmation)
        XCTAssertNil(vm.keeperNotice)
        await vm.executeCleanup(confirmationID: old.id)
        XCTAssertEqual(service.cleanupInvocations, 0)
    }

    func testRecoveryIsSingleFlightAndLatePickerCannotRestartInvalidatedFlow() async {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        let gate = SimilarImageAsyncGate()
        vm.presentAccessFailure(.denied)
        var pickerRequests = 0
        let task = Task {
            await vm.recoverFolderAccess {
                pickerRequests += 1
                await gate.pause()
                return .granted(FolderAccessGrant(id: "late", displayName: "Late", state: .granted))
            }
        }
        await gate.waitUntilPaused()
        XCTAssertTrue(vm.isRequestingFolderAccess)
        let duplicate = await vm.recoverFolderAccess {
            pickerRequests += 1
            return .cancelled
        }
        XCTAssertNil(duplicate)
        XCTAssertEqual(pickerRequests, 1)
        vm.presentAccessFailure(.staleBookmark)
        await gate.resume()
        let late = await task.value
        XCTAssertNil(late)
        XCTAssertEqual(vm.flowState, .accessRequired(.staleBookmark))
        XCTAssertFalse(vm.isRequestingFolderAccess)
        XCTAssertEqual(service.scanInvocations, 0)
        XCTAssertEqual(service.cleanupInvocations, 0)
    }

    func testSmallerFolderCancelPreservesLimitedReviewSelectionAndGrant() async {
        let service = keeperService(fileLimit: 2, fileLimitReached: true)
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "old-grant")
        vm.toggleSelection(candidateID: "copy")
        let reviewID = vm.review?.reviewId
        let selected = vm.selectedCandidateIDs

        let chosen = await vm.chooseSmallerFolder(
            using: { .cancelled },
            isFolderPickerPresented: false
        )

        XCTAssertNil(chosen)
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.review?.reviewId, reviewID)
        XCTAssertEqual(vm.selectedCandidateIDs, selected)
        XCTAssertEqual(service.scanInvocations, 1)
        XCTAssertEqual(service.scanGrantID, "old-grant")
        XCTAssertTrue(vm.canEditReview)
    }

    func testSmallerFolderApprovalScansChosenGrantAndClearsOldSelection() async {
        let service = keeperService(fileLimit: 2, fileLimitReached: true)
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "old-grant")
        vm.toggleSelection(candidateID: "copy")

        let chosen = await vm.chooseSmallerFolder(
            using: {
                .granted(FolderAccessGrant(id: "replacement-grant", displayName: "Smaller", state: .granted))
            },
            isFolderPickerPresented: false
        )

        XCTAssertEqual(chosen, "replacement-grant")
        XCTAssertEqual(service.scanInvocations, 2)
        XCTAssertEqual(service.scanGrantID, "replacement-grant")
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertNil(vm.confirmation)
    }

    func testSmallerFolderFailureUsesAccessGuidanceAndRequiresGrantedState() async {
        for (result, expected) in [
            (FolderAccessRequestResult.failed(.staleBookmark), AccessState.staleBookmark),
            (
                FolderAccessRequestResult.granted(
                    FolderAccessGrant(id: "not-granted", displayName: "Unavailable", state: .denied)
                ),
                AccessState.denied
            ),
        ] {
            let service = keeperService(fileLimit: 2, fileLimitReached: true)
            let vm = SimilarImagesViewModel(selectedImages: service)
            await vm.startScan(grantID: "old-grant")

            let chosen = await vm.chooseSmallerFolder(
                using: { result },
                isFolderPickerPresented: false
            )

            XCTAssertNil(chosen)
            XCTAssertEqual(vm.flowState, .accessRequired(expected))
            XCTAssertNil(vm.review)
            XCTAssertEqual(service.scanInvocations, 1)
        }
    }

    func testSmallerFolderRequestIsSingleFlightAndDisablesReviewEditing() async {
        let service = keeperService(fileLimit: 2, fileLimitReached: true)
        let vm = SimilarImagesViewModel(selectedImages: service)
        let gate = SimilarImageAsyncGate()
        await vm.startScan(grantID: "old-grant")
        var requests = 0
        let task = Task {
            await vm.chooseSmallerFolder(
                using: {
                    requests += 1
                    await gate.pause()
                    return .cancelled
                },
                isFolderPickerPresented: false
            )
        }
        await gate.waitUntilPaused()

        XCTAssertTrue(vm.isRequestingFolderAccess)
        XCTAssertFalse(vm.canEditReview)
        let duplicate = await vm.chooseSmallerFolder(
            using: { requests += 1; return .cancelled },
            isFolderPickerPresented: false
        )
        XCTAssertNil(duplicate)
        XCTAssertEqual(requests, 1)

        await gate.resume()
        let result = await task.value
        XCTAssertNil(result)
        XCTAssertFalse(vm.isRequestingFolderAccess)
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testSmallerFolderRequestRejectsModalAndPresentedPicker() async {
        let service = keeperService(fileLimit: 2, fileLimitReached: true)
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "old-grant")
        vm.toggleSelection(candidateID: "copy")
        vm.requestClean()
        var requests = 0

        let modalResult = await vm.chooseSmallerFolder(
            using: { requests += 1; return .cancelled },
            isFolderPickerPresented: false
        )
        XCTAssertNil(modalResult)
        vm.cancelConfirmation()
        let pickerResult = await vm.chooseSmallerFolder(
            using: { requests += 1; return .cancelled },
            isFolderPickerPresented: true
        )
        XCTAssertNil(pickerResult)

        XCTAssertEqual(requests, 0)
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testSmallerFolderRequestRequiresLoadedLimitedReview() async {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        var requests = 0

        let idleResult = await vm.chooseSmallerFolder(
            using: { requests += 1; return .cancelled },
            isFolderPickerPresented: false
        )
        await vm.startScan(grantID: "complete-grant")
        let completeResult = await vm.chooseSmallerFolder(
            using: { requests += 1; return .cancelled },
            isFolderPickerPresented: false
        )

        XCTAssertNil(idleResult)
        XCTAssertNil(completeResult)
        XCTAssertEqual(requests, 0)
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testSmallerFolderRequestRejectsKeeperChangeAndCleanup() async throws {
        let keeperBoundary = keeperService(fileLimit: 2, fileLimitReached: true)
        let keeperVM = SimilarImagesViewModel(selectedImages: keeperBoundary)
        let keeperGate = SimilarImageAsyncGate()
        keeperBoundary.beforeKeeper = { await keeperGate.pause() }
        await keeperVM.startScan(grantID: "old-grant")
        let keeperTask = Task { await keeperVM.chooseKeeper(candidateID: "copy") }
        await keeperGate.waitUntilPaused()
        var requests = 0
        let keeperResult = await keeperVM.chooseSmallerFolder(
            using: { requests += 1; return .cancelled },
            isFolderPickerPresented: false
        )
        XCTAssertNil(keeperResult)
        await keeperGate.resume()
        await keeperTask.value

        let cleanupService = keeperService(fileLimit: 2, fileLimitReached: true)
        let cleanupVM = SimilarImagesViewModel(selectedImages: cleanupService)
        let cleanupGate = SimilarImageAsyncGate()
        cleanupService.beforeCleanup = { await cleanupGate.pause() }
        await cleanupVM.startScan(grantID: "old-grant")
        cleanupVM.toggleSelection(candidateID: "copy")
        cleanupVM.requestClean()
        let confirmation = try XCTUnwrap(cleanupVM.confirmation)
        let cleanupTask = Task { await cleanupVM.executeCleanup(confirmationID: confirmation.id) }
        await cleanupGate.waitUntilPaused()
        XCTAssertEqual(cleanupVM.flowState, .cleaning)
        let cleanupResult = await cleanupVM.chooseSmallerFolder(
            using: { requests += 1; return .cancelled },
            isFolderPickerPresented: false
        )
        XCTAssertNil(cleanupResult)
        await cleanupGate.resume()
        await cleanupTask.value

        XCTAssertEqual(requests, 0)
    }

    func testLateSmallerFolderReplyCannotReviveInvalidatedReview() async {
        let service = keeperService(fileLimit: 2, fileLimitReached: true)
        let vm = SimilarImagesViewModel(selectedImages: service)
        let gate = SimilarImageAsyncGate()
        await vm.startScan(grantID: "old-grant")
        let task = Task {
            await vm.chooseSmallerFolder(
                using: {
                    await gate.pause()
                    return .granted(
                        FolderAccessGrant(id: "late-grant", displayName: "Late", state: .granted)
                    )
                },
                isFolderPickerPresented: false
            )
        }
        await gate.waitUntilPaused()

        vm.invalidateReview()
        await gate.resume()

        let result = await task.value
        XCTAssertNil(result)
        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertNil(vm.review)
        XCTAssertEqual(service.scanInvocations, 1)
        XCTAssertFalse(vm.isRequestingFolderAccess)
    }

    func testPickerFailureRemainsRetryableAndGenericRetryNeverOpensPicker() async {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        vm.presentAccessFailure(.denied)
        _ = await vm.recoverFolderAccess { .failed(.unavailable) }
        XCTAssertEqual(vm.flowState, .accessRequired(.unavailable))
        XCTAssertFalse(vm.isRequestingFolderAccess)
        XCTAssertEqual(service.scanInvocations, 0)
        _ = await vm.recoverFolderAccess {
            .granted(FolderAccessGrant(id: "retry", displayName: "Retry", state: .granted))
        }
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(service.scanGrantID, "retry")
        let failure = SimilarImagesViewModel.Failure(operation: .scan, grantID: "grant")
        vm.flowState = .error(failure)
        var requested = false
        _ = await vm.recoverFolderAccess { requested = true; return .cancelled }
        XCTAssertFalse(requested)
        XCTAssertEqual(vm.flowState, .error(failure))
        vm.restartFlow()
        XCTAssertEqual(vm.flowState, .idle)
    }

    func testThumbnailAccessFailureInvalidatesReviewButDecodeFailureDoesNot() async throws {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        service.thumbnailResult = .failure(CancellationError())
        await vm.loadThumbnail(candidateID: "keeper")
        XCTAssertEqual(vm.flowState, .loaded)
        vm.selectAllDuplicates()
        vm.requestClean()
        let frozen = try XCTUnwrap(vm.confirmation)
        service.thumbnailResult = .failure(FileAccessError.denied)
        await vm.loadThumbnail(candidateID: "copy")
        XCTAssertEqual(vm.flowState, .accessRequired(.denied))
        XCTAssertNil(vm.review)
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertTrue(vm.thumbnailDataByCandidateID.isEmpty)
        await vm.executeCleanup(confirmationID: frozen.id)
        XCTAssertEqual(service.cleanupInvocations, 0)
    }

    func testKeeperAndCleanupAccessFailuresRequireReselectionWithoutOldReview() async throws {
        let service = keeperService()
        service.keeperResult = .failure(FileAccessError.staleBookmark)
        service.cleanupResult = .failure(FileAccessError.denied)
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        await vm.chooseKeeper(candidateID: "copy")
        XCTAssertEqual(vm.flowState, .accessRequired(.staleBookmark))
        XCTAssertNil(vm.review)
        await vm.startScan(grantID: "grant")
        vm.selectAllDuplicates()
        vm.requestClean()
        let frozen = try XCTUnwrap(vm.confirmation)
        await vm.executeCleanup(confirmationID: frozen.id)
        XCTAssertEqual(vm.flowState, .accessRequired(.denied))
        XCTAssertNil(vm.review)
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertNil(vm.cleanupResult)
        await vm.executeCleanup(confirmationID: frozen.id)
        XCTAssertEqual(service.cleanupInvocations, 1)
    }

    func testCleanupFailureDiscardsStaleReviewBeforeRetry() async throws {
        let service = keeperService()
        service.thumbnailResult = .success(Data([1, 2, 3]))
        service.cleanupResult = .failure(FileAccessError.identityChanged)
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "failed-folder")
        await vm.loadThumbnail(candidateID: "copy")
        vm.selectAllDuplicates()
        vm.requestClean()
        let frozen = try XCTUnwrap(vm.confirmation)

        await vm.executeCleanup(confirmationID: frozen.id)

        XCTAssertNil(vm.review)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(vm.thumbnailDataByCandidateID.isEmpty)
        await vm.executeCleanup(confirmationID: frozen.id)
        XCTAssertEqual(service.cleanupInvocations, 1)
    }

    func testFailuresPreserveOperationAndGrantWithApprovedCopy() async throws {
        let scanService = keeperService()
        scanService.scanResult = .failure(FileAccessError.identityChanged)
        let scanVM = SimilarImagesViewModel(selectedImages: scanService)
        await scanVM.startScan(grantID: "scan-folder")
        XCTAssertEqual(scanVM.flowState, .error(.init(operation: .scan, grantID: "scan-folder")))

        let keeperStub = keeperService()
        keeperStub.keeperResult = .failure(FileAccessError.identityChanged)
        let keeperVM = SimilarImagesViewModel(selectedImages: keeperStub)
        await keeperVM.startScan(grantID: "keeper-folder")
        await keeperVM.chooseKeeper(candidateID: "copy")
        let keeperFailure = SimilarImagesViewModel.Failure(operation: .keeperChange, grantID: "keeper-folder")
        XCTAssertEqual(keeperVM.flowState, .error(keeperFailure))
        XCTAssertEqual(keeperFailure.title, "Could not change the kept photo")
        XCTAssertEqual(keeperFailure.message, "A photo or the folder may have changed. Scan again before choosing a photo to keep.")

        let cleanupService = keeperService()
        cleanupService.cleanupResult = .failure(FileAccessError.identityChanged)
        let cleanupVM = SimilarImagesViewModel(selectedImages: cleanupService)
        await cleanupVM.startScan(grantID: "cleanup-folder")
        cleanupVM.selectAllDuplicates()
        cleanupVM.requestClean()
        let confirmation = try XCTUnwrap(cleanupVM.confirmation)
        await cleanupVM.executeCleanup(confirmationID: confirmation.id)
        let cleanupFailure = SimilarImagesViewModel.Failure(operation: .cleanup, grantID: "cleanup-folder")
        XCTAssertEqual(cleanupVM.flowState, .error(cleanupFailure))
        XCTAssertEqual(cleanupFailure.title, "Cleanup could not be completed")
        XCTAssertEqual(cleanupFailure.message, "Scan again to review the latest results before choosing photos to remove.")
    }

    func testRetryScansOnlyFailedGrantWithSameThresholdAndNeverReplaysMutation() async throws {
        let service = keeperService()
        service.cleanupResult = .failure(FileAccessError.identityChanged)
        let vm = SimilarImagesViewModel(selectedImages: service)
        vm.threshold = 13
        await vm.startScan(grantID: "failed-folder")
        vm.selectAllDuplicates()
        vm.requestClean()
        await vm.executeCleanup(confirmationID: try XCTUnwrap(vm.confirmation).id)
        service.cleanupResult = .success(.empty)

        await vm.retryFailedScan(grants: [
            FolderAccessGrant(id: "other", displayName: "Other", state: .granted),
            FolderAccessGrant(id: "failed-folder", displayName: "Photos", state: .granted),
        ], isFolderPickerPresented: false)

        XCTAssertEqual(service.scanGrantID, "failed-folder")
        XCTAssertEqual(service.scanThreshold, 13)
        XCTAssertEqual(service.scanInvocations, 2)
        XCTAssertEqual(service.cleanupInvocations, 1)
        XCTAssertEqual(service.keeperInvocations, 0)
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
    }

    func testRetryRequiresExactCurrentlyGrantedFailureGrant() async {
        let states: [(FolderAccessGrant?, AccessState)] = [
            (nil, .notRequested),
            (FolderAccessGrant(id: "failed-folder", displayName: "Photos", state: .denied), .denied),
            (FolderAccessGrant(id: "failed-folder", displayName: "Photos", state: .staleBookmark), .staleBookmark),
            (FolderAccessGrant(id: "failed-folder", displayName: "Photos", state: .unavailable), .unavailable),
        ]
        for (failedGrant, expectedState) in states {
            let service = keeperService()
            service.scanResult = .failure(FileAccessError.identityChanged)
            let vm = SimilarImagesViewModel(selectedImages: service)
            await vm.startScan(grantID: "failed-folder")
            service.scanResult = .success(.empty)
            var grants = [FolderAccessGrant(id: "other", displayName: "Other", state: .granted)]
            if let failedGrant { grants.append(failedGrant) }

            await vm.retryFailedScan(grants: grants, isFolderPickerPresented: false)

            XCTAssertEqual(vm.flowState, .accessRequired(expectedState))
            XCTAssertEqual(service.scanInvocations, 1, "Must not fall back to another grant")
        }
    }

    func testRetryHonorsPickerAndSingleFlightGuards() async {
        let service = keeperService()
        service.scanResult = .failure(FileAccessError.identityChanged)
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "failed-folder")
        service.scanResult = .success(.empty)
        let grants = [FolderAccessGrant(id: "failed-folder", displayName: "Photos", state: .granted)]

        await vm.retryFailedScan(grants: grants, isFolderPickerPresented: true)
        XCTAssertEqual(service.scanInvocations, 1)

        let gate = SimilarImageAsyncGate()
        service.beforeScan = { await gate.pause() }
        let retry = Task { await vm.retryFailedScan(grants: grants, isFolderPickerPresented: false) }
        await gate.waitUntilPaused()
        await vm.retryFailedScan(grants: grants, isFolderPickerPresented: false)
        XCTAssertEqual(service.scanInvocations, 2)
        await gate.resume()
        await retry.value
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testRetryKeepsAccessFailuresExplicitAndRevocationRejectsLateResponse() async {
        let service = keeperService()
        service.scanResult = .failure(FileAccessError.identityChanged)
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "failed-folder")
        let grants = [FolderAccessGrant(id: "failed-folder", displayName: "Photos", state: .granted)]

        service.scanResult = .failure(FileAccessError.denied)
        await vm.retryFailedScan(grants: grants, isFolderPickerPresented: false)
        XCTAssertEqual(vm.flowState, .accessRequired(.denied))

        service.scanResult = .failure(FileAccessError.identityChanged)
        await vm.startScan(grantID: "failed-folder")
        service.scanResult = .success(.empty)
        let gate = SimilarImageAsyncGate()
        service.beforeScan = { await gate.pause() }
        let retry = Task { await vm.retryFailedScan(grants: grants, isFolderPickerPresented: false) }
        await gate.waitUntilPaused()
        vm.validateFolderAccess([FolderAccessGrant(id: "failed-folder", displayName: "Photos", state: .denied)])
        await gate.resume()
        await retry.value
        XCTAssertEqual(vm.flowState, .accessRequired(.denied))
        XCTAssertNil(vm.review)
    }

    func testRetryFailureStaysScanFailureAndCancellationStaysNeutral() async {
        let service = keeperService()
        service.scanResult = .failure(FileAccessError.identityChanged)
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "failed-folder")
        let grants = [FolderAccessGrant(id: "failed-folder", displayName: "Photos", state: .granted)]

        await vm.retryFailedScan(grants: grants, isFolderPickerPresented: false)
        XCTAssertEqual(vm.flowState, .error(.init(operation: .scan, grantID: "failed-folder")))

        let gate = SimilarImageAsyncGate()
        service.beforeScan = { await gate.pause() }
        service.scanResult = .success(.empty)
        let retry = Task { await vm.retryFailedScan(grants: grants, isFolderPickerPresented: false) }
        await gate.waitUntilPaused()
        vm.cancelScan()
        await gate.resume()
        await retry.value
        XCTAssertEqual(vm.flowState, .cancelled)
    }

    func testKeeperChangeClearsSelectionAndOldConfirmationAndProtectsNewKeeper() async throws {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        await vm.chooseKeeper(candidateID: "keeper")
        XCTAssertEqual(service.keeperInvocations, 0)
        XCTAssertEqual(vm.flowState, .loaded)
        vm.toggleSelection(candidateID: "copy")
        vm.requestClean()
        let old = try XCTUnwrap(vm.confirmation)
        await vm.chooseKeeper(candidateID: "copy")
        XCTAssertEqual(service.keeperReviewID, "review-1")
        XCTAssertEqual(service.keeperCandidateID, "copy")
        XCTAssertEqual(vm.review?.reviewId, "review-2")
        XCTAssertEqual(vm.review?.groups.first?.reason, .chosenByUser)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertNil(vm.confirmation)
        XCTAssertEqual(vm.expandedGroups, ["group-0"])
        vm.toggleSelection(candidateID: "copy")
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        vm.toggleSelection(candidateID: "keeper")
        XCTAssertEqual(vm.selectedCandidateIDs, ["keeper"])
        vm.requestClean()
        let current = try XCTUnwrap(vm.confirmation)
        await vm.executeCleanup(confirmationID: old.id)
        XCTAssertEqual(service.cleanupInvocations, 0)
        await vm.executeCleanup(confirmationID: current.id)
        XCTAssertEqual(service.cleanupReviewID, "review-2")
        XCTAssertEqual(service.cleanupCandidateIDs, ["keeper"])
    }

    func testKeeperRequestIsSingleFlightAndInvalidationRejectsLateReply() async {
        let service = keeperService()
        let gate = SimilarImageAsyncGate()
        service.beforeKeeper = { await gate.pause() }
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        let task = Task { await vm.chooseKeeper(candidateID: "copy") }
        await gate.waitUntilPaused()
        XCTAssertTrue(vm.isChangingKeeper)
        XCTAssertFalse(vm.canRescan(isFolderPickerPresented: false))
        await vm.rescan()
        vm.selectAllDuplicates()
        vm.toggleSelection(candidateID: "copy")
        vm.restartFlow()
        vm.setSortOrder(.count)
        await vm.startScan(grantID: "other")
        await vm.chooseKeeper(candidateID: "copy")
        XCTAssertEqual(service.keeperInvocations, 1)
        XCTAssertEqual(service.scanInvocations, 1)
        XCTAssertEqual(vm.sortOrder, .recoverable)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        vm.validateFolderAccess([FolderAccessGrant(id: "grant", displayName: "Photos", state: .denied)])
        await gate.resume()
        await task.value
        XCTAssertNil(vm.review)
        XCTAssertFalse(vm.isChangingKeeper)
        XCTAssertEqual(vm.flowState, .accessRequired(.denied))
    }

    func testKeeperFailureDiscardsReviewAndDoesNotReportSuccess() async {
        let service = keeperService()
        service.keeperResult = .failure(CancellationError())
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        vm.selectAllDuplicates()
        await vm.chooseKeeper(candidateID: "copy")
        XCTAssertNil(vm.review)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertNil(vm.confirmation)
        XCTAssertNil(vm.keeperNotice)
        guard case .error = vm.flowState else { return XCTFail("Rescan must be required") }
    }

    func testLateScanAndThumbnailCannotRestoreInvalidatedReview() async {
        let service = keeperService()
        let scanGate = SimilarImageAsyncGate()
        service.beforeScan = { await scanGate.pause() }
        let vm = SimilarImagesViewModel(selectedImages: service)
        let scan = Task { await vm.startScan(grantID: "grant") }
        await scanGate.waitUntilPaused()
        vm.invalidateReview()
        await scanGate.resume()
        await scan.value
        XCTAssertNil(vm.review)
        XCTAssertEqual(vm.flowState, .idle)
        service.beforeScan = nil
        await vm.startScan(grantID: "grant")
        let thumbnailGate = SimilarImageAsyncGate()
        service.beforeThumbnail = { await thumbnailGate.pause() }
        service.thumbnailResult = .success(Data([1, 2, 3]))
        let thumbnail = Task { await vm.loadThumbnail(candidateID: "keeper") }
        await thumbnailGate.waitUntilPaused()
        vm.invalidateReview()
        await thumbnailGate.resume()
        await thumbnail.value
        XCTAssertTrue(vm.thumbnailDataByCandidateID.isEmpty)
    }

    func testExpansionUsesStableGroupIdentityAcrossSortAndKeeperChange() async {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        vm.toggleGroupExpansion("group-0")
        XCTAssertTrue(vm.expandedGroups.isEmpty)
        vm.setSortOrder(.totalSize)
        await vm.chooseKeeper(candidateID: "copy")
        XCTAssertEqual(vm.reviewedGroups.map(\.id), ["group-0"])
        XCTAssertEqual(vm.expandedGroups, ["group-0"])
        XCTAssertEqual(vm.reviewedGroups.first?.group.recoverableSize, 300)
    }

    private func keeperService(
        fileLimit: UInt64 = 50_000,
        fileLimitReached: Bool = false,
        totalImagesScanned: UInt64? = nil,
        totalImagesFailed: UInt64 = 0,
        totalFilesUnverified: UInt64 = 0,
        issues: [FfiSimilarImageIssue] = []
    ) -> StubSelectedSimilarImageAccessService {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(makeResult(groups: [makeGroup(images: [
            makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: true),
            makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: false),
        ])], totalImagesScanned: totalImagesScanned, totalImagesFailed: totalImagesFailed,
        totalFilesUnverified: totalFilesUnverified, issues: issues,
        fileLimit: fileLimit, fileLimitReached: fileLimitReached))
        let updated = makeResult(groups: [makeGroup(images: [
            makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: false),
            makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: true),
        ])], totalImagesScanned: totalImagesScanned, totalImagesFailed: totalImagesFailed,
        totalFilesUnverified: totalFilesUnverified, issues: issues,
        fileLimit: fileLimit, fileLimitReached: fileLimitReached)
        service.keeperResult = .success(SimilarImageReview(
            reviewId: "review-2",
            groups: [SimilarImageReviewGroup(groupId: "group-0", keeperCandidateId: "copy", reason: .chosenByUser)],
            result: updated
        ))
        return service
    }

    func testConfirmationFreezesSelectedFilesInsteadOfRereadingSelection() async {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(makeResult(groups: [makeGroup(images: [
            makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: true),
            makeImage(id: "first", name: "first.jpg", size: 200, keeper: false),
            makeImage(id: "second", name: "second.jpg", size: 100, keeper: false),
        ])]))
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        vm.toggleSelection(candidateID: "first")
        vm.requestClean()
        let frozen = vm.confirmation!
        vm.selectedCandidateIDs = ["second"]
        await vm.executeCleanup(confirmationID: frozen.id)
        XCTAssertEqual(service.cleanupCandidateIDs, ["first"])
    }

    func testCancelConfirmationRejectsLateCleanup() async {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(makeResult(groups: [makeGroup(images: [
            makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: true),
            makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: false),
        ])]))
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        vm.toggleSelection(candidateID: "copy")
        vm.requestClean()
        let frozen = vm.confirmation!
        vm.cancelConfirmation()
        await vm.executeCleanup(confirmationID: frozen.id)
        XCTAssertEqual(service.cleanupInvocations, 0)
        vm.requestClean()
        let replacementID = vm.confirmation?.id
        XCTAssertNotNil(replacementID)
        vm.cancelConfirmation(id: frozen.id)
        XCTAssertEqual(vm.confirmation?.id, replacementID)
    }

    func testRestartCancelsPendingConfirmation() async {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(makeResult(groups: [makeGroup(images: [
            makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: true),
            makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: false),
        ])]))
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        vm.toggleSelection(candidateID: "copy")
        vm.requestClean()
        vm.restartFlow()
        XCTAssertFalse(vm.showConfirmation)
    }

    func testPreflightExplainsPerceptualComparisonKeeperSelectionAndTrashTruth() {
        let vm = SimilarImagesViewModel(selectedImages: StubSelectedSimilarImageAccessService())

        let noGrant = vm.preflightConfiguration(
            accessState: .notRequested,
            selectedFolderName: nil
        )
        XCTAssertEqual(noGrant.accessibilityPrefix, "similarImages")
        XCTAssertEqual(noGrant.scopeItems.map(\.id), ["selectedFolder", "perceptualComparison", "threshold"])
        XCTAssertEqual(noGrant.safetyItems.map(\.id), ["visibleKeeper", "explicitSelection", "trashRecovery"])
        XCTAssertEqual(noGrant.workflowSteps.map(\.id), ["choose", "compare", "review"])
        XCTAssertEqual(noGrant.statusTitle, "Choose a folder")
        XCTAssertEqual(noGrant.statusDetail, "No folder selected")
        XCTAssertTrue(noGrant.safetyItems.allSatisfy { $0.tone == .neutral })

        vm.threshold = 6
        let granted = vm.preflightConfiguration(
            accessState: .granted,
            selectedFolderName: "Photos"
        )
        XCTAssertEqual(granted.scopeItems.first?.detail, "Photos")
        XCTAssertEqual(
            granted.scopeItems.last?.detail,
            "Similarity distance 6 of 16. Lower values match more strictly."
        )
        XCTAssertEqual(granted.statusTitle, "Ready to scan")
        XCTAssertEqual(granted.statusDetail, "Photos")

        let stale = vm.preflightConfiguration(
            accessState: .staleBookmark,
            selectedFolderName: nil
        )
        XCTAssertEqual(stale.statusTitle, "Choose the folder again")
        XCTAssertEqual(stale.scopeItems.first?.tone, .warning)
    }

    func testUITestLaunchArgumentsExerciseOpaqueKeeperAndTrashFixture() async throws {
        let vm = SimilarImagesViewModel.makeDefault(
            arguments: [
                "EmeraldCore",
                "-uiTestSimilarImagesFixture", "YES",
                "-uiTestSimilarImagesFixtureDelayMs", "1",
            ]
        )
        XCTAssertTrue(vm.isUITestFixtureReady)

        await vm.startScan(grantID: "selected-folder-grant")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        let images = try XCTUnwrap(vm.scanResult?.groups.first?.images)
        XCTAssertEqual(images.filter(\.isKeeper).count, 1)
        let removable = try XCTUnwrap(images.first { !$0.isKeeper })
        vm.toggleSelection(candidateID: removable.candidateId)
        vm.requestClean()
        await vm.executeCleanup(confirmationID: vm.confirmation!.id)

        XCTAssertEqual(vm.cleanupResult?.mode, .trash)
        XCTAssertEqual(vm.cleanupResult?.filesDeleted, 1)
        XCTAssertEqual(vm.flowState, .completed(filesDeleted: 1, bytesFreed: 2_097_152, errors: []))
    }

    func testLimitUITestFixtureIsIgnoredWithoutBaseFixtureOptIn() {
        let liveService = StubSelectedSimilarImageAccessService()
        let vm = SimilarImagesViewModel.makeDefault(
            arguments: [
                "EmeraldCore",
                "-uiTestSimilarImagesLimitFixture", "grouped",
            ],
            liveService: { liveService }
        )

        XCTAssertFalse(vm.isUITestFixtureReady)
    }

    func testRealIntegrationKeepsPriorityOverLimitFixture() {
        let vm = SimilarImagesViewModel.makeDefault(arguments: [
            "EmeraldCore",
            SimilarImagesRealIntegrationEnvironment.launchArgument,
            "-uiTestSimilarImagesFixture", "YES",
            "-uiTestSimilarImagesLimitFixture", "grouped",
        ])

        XCTAssertFalse(vm.isUITestFixtureReady)
    }

    func testLimitUITestFixturesPublishGroupedEmptyAndMixedStates() async throws {
        struct Expected {
            let mode: String
            let groups: Int
            let checked: UInt64
            let failed: UInt64
            let limit: UInt64
        }
        for expected in [
            Expected(mode: "grouped", groups: 1, checked: 2, failed: 0, limit: 2),
            Expected(mode: "empty", groups: 0, checked: 1, failed: 0, limit: 1),
            Expected(mode: "mixed", groups: 1, checked: 2, failed: 1, limit: 3),
        ] {
            let vm = SimilarImagesViewModel.makeDefault(arguments: [
                "EmeraldCore",
                "-uiTestSimilarImagesFixture", "YES",
                "-uiTestSimilarImagesFixtureDelayMs", "1",
                "-uiTestSimilarImagesLimitFixture", expected.mode,
            ])

            await vm.startScan(grantID: "fixture-grant")

            XCTAssertEqual(vm.flowState, .loaded, expected.mode)
            XCTAssertEqual(vm.scanResult?.groups.count, expected.groups, expected.mode)
            XCTAssertEqual(vm.scanResult?.totalImagesScanned, expected.checked, expected.mode)
            XCTAssertEqual(vm.scanResult?.totalImagesFailed, expected.failed, expected.mode)
            XCTAssertEqual(vm.scanResult?.fileLimit, expected.limit, expected.mode)
            XCTAssertTrue(vm.hasFileLimitReached, expected.mode)
            if expected.mode == "mixed" {
                let issue = try XCTUnwrap(vm.scanResult?.issues.first)
                XCTAssertEqual(issue.displayName, "Sample unreadable.png")
                XCTAssertEqual(issue.reason, .readFailed)
            }
        }
    }

    func testUnverifiedUITestFixtureIsIgnoredWithoutBaseFixtureOptIn() {
        let liveService = StubSelectedSimilarImageAccessService()
        let vm = SimilarImagesViewModel.makeDefault(
            arguments: [
                "EmeraldCore",
                "-uiTestSimilarImagesUnverifiedFixture", "grouped",
            ],
            liveService: { liveService }
        )

        XCTAssertFalse(vm.isUITestFixtureReady)
    }

    func testRealIntegrationKeepsPriorityOverUnverifiedFixture() {
        let vm = SimilarImagesViewModel.makeDefault(arguments: [
            "EmeraldCore",
            SimilarImagesRealIntegrationEnvironment.launchArgument,
            "-uiTestSimilarImagesFixture", "YES",
            "-uiTestSimilarImagesUnverifiedFixture", "grouped",
        ])

        XCTAssertFalse(vm.isUITestFixtureReady)
    }

    func testUnverifiedUITestFixturesPublishGroupedEmptyAndMixedStates() async throws {
        struct Expected {
            let mode: String
            let groups: Int
            let checked: UInt64
            let failed: UInt64
            let unverified: UInt64
            let limit: UInt64
            let reachedLimit: Bool
            let issueNames: [String]
            let issueReasons: [FfiSimilarImageFailureReason]
            let allImagesFailed: Bool
        }
        for expected in [
            Expected(
                mode: "grouped", groups: 1, checked: 2, failed: 0, unverified: 1,
                limit: 50_000, reachedLimit: false,
                issueNames: ["Sample unavailable.png"],
                issueReasons: [.changedOrUnavailable], allImagesFailed: false
            ),
            Expected(
                mode: "empty", groups: 0, checked: 0, failed: 0, unverified: 1,
                limit: 50_000, reachedLimit: false,
                issueNames: ["Sample unavailable.png"],
                issueReasons: [.changedOrUnavailable], allImagesFailed: true
            ),
            Expected(
                mode: "mixed", groups: 1, checked: 2, failed: 1, unverified: 1,
                limit: 3, reachedLimit: true,
                issueNames: ["Sample unavailable.png", "Sample unreadable.png"],
                issueReasons: [.changedOrUnavailable, .readFailed], allImagesFailed: false
            ),
        ] {
            let vm = SimilarImagesViewModel.makeDefault(arguments: [
                "EmeraldCore",
                "-uiTestSimilarImagesFixture", "YES",
                "-uiTestSimilarImagesFixtureDelayMs", "1",
                "-uiTestSimilarImagesUnverifiedFixture", expected.mode,
            ])

            await vm.startScan(grantID: "fixture-grant")

            XCTAssertEqual(vm.flowState, .loaded, expected.mode)
            XCTAssertEqual(vm.scanResult?.groups.count, expected.groups, expected.mode)
            XCTAssertEqual(vm.scanResult?.totalImagesScanned, expected.checked, expected.mode)
            XCTAssertEqual(vm.scanResult?.totalImagesFailed, expected.failed, expected.mode)
            XCTAssertEqual(vm.scanResult?.totalFilesUnverified, expected.unverified, expected.mode)
            XCTAssertEqual(vm.scanResult?.fileLimit, expected.limit, expected.mode)
            XCTAssertEqual(vm.hasFileLimitReached, expected.reachedLimit, expected.mode)
            XCTAssertEqual(vm.scanResult?.issues.map(\.displayName), expected.issueNames, expected.mode)
            XCTAssertEqual(vm.scanResult?.issues.map(\.reason), expected.issueReasons, expected.mode)
            XCTAssertEqual(vm.allImagesFailed, expected.allImagesFailed, expected.mode)
        }
    }

    func testSimilarImagesUsesWorkspaceInsteadOfCenteredLegacyIdleLayout() throws {
        let guiRoot = SourceContractResources.root.path
        let source = try String(
            contentsOf: URL(fileURLWithPath: guiRoot)
                .appendingPathComponent("EmeraldCore/Features/Files/SimilarImagesView.swift"),
            encoding: .utf8
        )

        XCTAssertTrue(source.contains("WorkspacePreflightView("))
        XCTAssertTrue(source.contains("similarImages.scanSettings"))
        XCTAssertTrue(source.contains("similarImages.scanning"))
        XCTAssertTrue(source.contains("similarImages.scan.cancel"))
        XCTAssertTrue(source.contains("similarImages.results.primaryMetric"))
        XCTAssertTrue(source.contains("similarImages.results.list"))
        XCTAssertTrue(source.contains("similarImages.results.actionBar"))
        XCTAssertTrue(source.contains("GeometryReader"))
        XCTAssertTrue(source.contains("DuplicatePreviewSheet("))
        XCTAssertFalse(source.contains(".confirmationDialog("))
    }

    func testSharedPrimaryScanButtonUsesNativeProminentStyle() throws {
        let guiRoot = SourceContractResources.root.path
        let source = try String(
            contentsOf: URL(fileURLWithPath: guiRoot)
                .appendingPathComponent("EmeraldCore/Components/IdleHero.swift"),
            encoding: .utf8
        )

        XCTAssertTrue(source.contains("Button(action: action)"))
        XCTAssertTrue(source.contains(".buttonStyle(.borderedProminent)"))
        XCTAssertTrue(source.contains(".tint(Theme.accent)"))
        XCTAssertFalse(source.contains(".buttonStyle(.plain)"))
    }

    func testWorkspaceCopyExistsInEverySupportedLocale() throws {
        let required = [
            "similarImages.workspace.subtitle",
            "similarImages.workspace.scope.title",
            "similarImages.workspace.scope.selectedFolder.title",
            "similarImages.workspace.scope.selectedFolder.none",
            "similarImages.workspace.scope.comparison.title",
            "similarImages.workspace.scope.comparison.detail",
            "similarImages.workspace.scope.threshold.title",
            "similarImages.workspace.scope.threshold.detail",
            "similarImages.workspace.safety.title",
            "similarImages.workspace.safety.keeper.title",
            "similarImages.workspace.safety.keeper.detail",
            "similarImages.workspace.safety.selection.title",
            "similarImages.workspace.safety.selection.detail",
            "similarImages.workspace.safety.trash.title",
            "similarImages.workspace.safety.trash.detail",
            "similarImages.workspace.workflow.title",
            "similarImages.workspace.workflow.choose.title",
            "similarImages.workspace.workflow.choose.detail",
            "similarImages.workspace.workflow.compare.title",
            "similarImages.workspace.workflow.compare.detail",
            "similarImages.workspace.workflow.review.title",
            "similarImages.workspace.workflow.review.detail",
            "similarImages.workspace.status.ready",
            "similarImages.workspace.status.stale",
            "similarImages.workspace.status.stale.detail",
            "similarImages.workspace.status.denied",
            "similarImages.workspace.status.denied.detail",
            "similarImages.workspace.status.unavailable",
            "similarImages.workspace.status.unavailable.detail",
            "similarImages.workspace.status.chooseFolder",
            "similarImages.workspace.settings.title",
            "similarImages.workspace.settings.detail",
            "similarImages.results.title",
            "similarImages.results.detail",
            "similarImages.results.potentialTrash",
            "similarImages.results.capacityAfterTrash",
            "similarImages.results.noneSelected",
            "similarImages.results.reviewTrash",
            "similarImages.results.reviewTrash.one",
            "similarImages.preview.title",
            "similarImages.preview.subtitle",
            "similarImages.preview.subtitle.one",
            "similarImages.selected.one",
            "similarImages.a11y.deselect",
            "similarImages.a11y.selectForTrash",
            "similarImages.threshold.veryStrict",
            "similarImages.threshold.strict",
            "similarImages.threshold.balanced",
            "similarImages.threshold.permissive",
            "similarImages.threshold.veryPermissive",
            "similarImages.scan.cancelled",
            "similarImages.scan.failed",
            "similarImages.scanIssues.partial.title",
            "similarImages.scanIssues.allFailed.title",
            "similarImages.scanIssues.summary",
            "similarImages.scanIssues.disclosure",
            "similarImages.scanIssues.more",
            "similarImages.scanIssues.rescan",
            "similarImages.scanIssues.reason.readFailed",
            "similarImages.scanIssues.reason.changedOrUnavailable",
            "similarImages.scanIssues.reason.decodeFailed",
            "similarImages.allImagesFailed.title",
            "similarImages.allImagesFailed.message",
            "similarImages.partialEmpty.title",
            "similarImages.partialEmpty.message",
            "similarImages.scanLimit.title",
            "similarImages.scanLimit.summary",
            "similarImages.scanLimit.instruction",
            "similarImages.scanLimit.chooseFolder",
            "similarImages.scanLimit.empty.message",
        ]
        let guiRoot = SourceContractResources.root.path
        let resources = URL(fileURLWithPath: guiRoot).appendingPathComponent("EmeraldCore/Resources")

        for locale in ["en", "de", "es", "fr", "ja", "ko", "zh-Hans"] {
            let file = resources.appendingPathComponent("\(locale).lproj/Localizable.strings")
            let data = try Data(contentsOf: file)
            let entries = try XCTUnwrap(
                PropertyListSerialization.propertyList(
                    from: data,
                    options: [],
                    format: nil
                ) as? [String: String]
            )
            for key in required {
                XCTAssertNotNil(entries[key], "Missing \(key) in \(locale)")
            }
        }
    }

    func testStartScanUsesSelectedGrantAndStartsWithZeroSelection() async {
        let selectedImages = StubSelectedSimilarImageAccessService()
        selectedImages.scanResult = .success(makeResult(groups: [
            makeGroup(images: [
                makeImage(id: opaqueID("1"), name: "keeper.jpg", size: 100, keeper: true),
                makeImage(id: opaqueID("2"), name: "similar.jpg", size: 50, keeper: false),
            ])
        ]))
        let vm = SimilarImagesViewModel(selectedImages: selectedImages)
        vm.threshold = 6

        await vm.startScan(grantID: "selected-folder-grant")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(selectedImages.scanInvocations, 1)
        XCTAssertEqual(selectedImages.scanGrantID, "selected-folder-grant")
        XCTAssertEqual(selectedImages.scanThreshold, 6)
        XCTAssertEqual(selectedImages.scanMinSize, SimilarImagesViewModel.minImageSizeBytes)
        XCTAssertNotNil(selectedImages.scanCancelToken)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
    }

    func testPartialScanPreservesHealthyReviewAndStartsWithZeroSelection() async {
        let service = StubSelectedSimilarImageAccessService()
        let issue = FfiSimilarImageIssue(displayName: "unreadable.heic", reason: .readFailed)
        service.scanResult = .success(makeResult(
            groups: [makeGroup(images: [
                makeImage(id: opaqueID("keeper"), name: "keeper.jpg", size: 100, keeper: true),
                makeImage(id: opaqueID("copy"), name: "copy.jpg", size: 50, keeper: false),
            ])],
            totalImagesFailed: 1,
            issues: [issue]
        ))
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "selected-folder-grant")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.totalImagesScanned, 2)
        XCTAssertEqual(vm.scanResult?.totalImagesFailed, 1)
        XCTAssertEqual(vm.scanResult?.issues, [issue])
        XCTAssertTrue(vm.hasScanFailures)
        XCTAssertFalse(vm.allImagesFailed)
        XCTAssertTrue(vm.canEditReview)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
    }

    func testAllFailedScanBlocksReviewEditingAndCleanup() async {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(makeResult(
            groups: [],
            totalImagesScanned: 0,
            totalImagesFailed: 1,
            issues: [FfiSimilarImageIssue(displayName: "broken.jpg", reason: .decodeFailed)]
        ))
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "selected-folder-grant")
        vm.selectedCandidateIDs = [opaqueID("untrusted")]
        vm.requestClean()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.hasScanFailures)
        XCTAssertTrue(vm.allImagesFailed)
        XCTAssertFalse(vm.canEditReview)
        XCTAssertNil(vm.confirmation)
        XCTAssertEqual(service.cleanupInvocations, 0)
    }

    func testAllUnverifiedScanIsReportedAsAllImagesFailed() async {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(makeResult(
            groups: [],
            totalImagesScanned: 0,
            totalFilesUnverified: 1,
            issues: [FfiSimilarImageIssue(
                displayName: "Sample unavailable.png",
                reason: .changedOrUnavailable
            )]
        ))
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "scope")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.totalFilesUnverified, 1)
        XCTAssertTrue(vm.hasScanFailures)
        XCTAssertTrue(vm.allImagesFailed)
        XCTAssertFalse(vm.canEditReview)
    }

    func testUnverifiedOnlyCoveragePreservesHealthyGroups() async {
        let issue = FfiSimilarImageIssue(
            displayName: "Sample unavailable.png",
            reason: .changedOrUnavailable
        )
        let service = keeperService(
            totalFilesUnverified: 1,
            issues: [issue]
        )
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "scope")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.groups.count, 1)
        XCTAssertEqual(vm.scanProblemCount, 1)
        XCTAssertTrue(vm.hasScanFailures)
        XCTAssertFalse(vm.allImagesFailed)
        XCTAssertTrue(vm.canEditReview)
    }

    func testMixedReadAndUnverifiedFailuresUseCombinedProblemCount() async {
        let issues = [
            FfiSimilarImageIssue(displayName: "Sample unreadable.png", reason: .readFailed),
            FfiSimilarImageIssue(displayName: "Sample unavailable.png", reason: .changedOrUnavailable),
        ]
        let service = keeperService(
            totalImagesFailed: 1,
            totalFilesUnverified: 1,
            issues: issues
        )
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "scope")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanProblemCount, 2)
        XCTAssertEqual(vm.scanResult?.issues, issues)
        XCTAssertTrue(vm.hasScanFailures)
        XCTAssertFalse(vm.allImagesFailed)
    }

    func testReachedLimitExcludesUnverifiedFilesFromProcessedBudget() async {
        let issues = [
            FfiSimilarImageIssue(displayName: "Sample unreadable.png", reason: .readFailed),
            FfiSimilarImageIssue(displayName: "Sample unavailable.png", reason: .changedOrUnavailable),
        ]
        let service = keeperService(
            fileLimit: 3,
            fileLimitReached: true,
            totalImagesScanned: 2,
            totalImagesFailed: 1,
            totalFilesUnverified: 1,
            issues: issues
        )
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "scope")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.hasFileLimitReached)
        XCTAssertEqual(vm.scanProblemCount, 2)
        XCTAssertTrue(vm.canEditReview)
    }

    func testReachedLimitWithProcessedCountBelowLimitDoesNotBecomeEditable() async {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(makeResult(
            groups: [],
            totalImagesScanned: 1,
            fileLimit: 2,
            fileLimitReached: true
        ))
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "scope")

        XCTAssertFalse(vm.canEditReview)
    }

    func testReachedLimitPublishesGroupedAndQualifiedEmptyCoverage() async {
        let grouped = keeperService(fileLimit: 2, fileLimitReached: true)
        let groupedVM = SimilarImagesViewModel(selectedImages: grouped)
        await groupedVM.startScan(grantID: "grouped")
        XCTAssertEqual(groupedVM.flowState, .loaded)
        XCTAssertTrue(groupedVM.hasFileLimitReached)
        XCTAssertEqual(groupedVM.scanResult?.groups.count, 1)

        let empty = StubSelectedSimilarImageAccessService()
        empty.scanResult = .success(makeResult(
            groups: [],
            totalImagesScanned: 1,
            fileLimit: 1,
            fileLimitReached: true
        ))
        let emptyVM = SimilarImagesViewModel(selectedImages: empty)
        await emptyVM.startScan(grantID: "empty")
        XCTAssertEqual(emptyVM.flowState, .loaded)
        XCTAssertTrue(emptyVM.hasFileLimitReached)
        XCTAssertTrue(emptyVM.scanResult?.groups.isEmpty == true)
        XCTAssertFalse(emptyVM.allImagesFailed)
    }

    func testExactLimitWithoutFurtherCandidateRemainsComplete() async {
        let service = keeperService(fileLimit: 2, fileLimitReached: false)
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "exact-limit")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertFalse(vm.hasFileLimitReached)
        XCTAssertTrue(vm.canEditReview)
    }

    func testReachedLimitCanCoexistWithFileFailures() async {
        let issue = FfiSimilarImageIssue(displayName: "Sample unreadable.png", reason: .readFailed)
        let service = keeperService(
            fileLimit: 3,
            fileLimitReached: true,
            totalImagesScanned: 2,
            totalImagesFailed: 1,
            issues: [issue]
        )
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "mixed")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.hasFileLimitReached)
        XCTAssertTrue(vm.hasScanFailures)
        XCTAssertEqual(vm.scanResult?.issues, [issue])
        XCTAssertTrue(vm.canEditReview)
    }

    func testInvalidFileLimitMetadataFailsScanSafely() async {
        let issue = FfiSimilarImageIssue(displayName: "unreadable.png", reason: .readFailed)
        let malformedResults = [
            makeResult(groups: [], totalImagesScanned: 0, fileLimit: 0),
            makeResult(
                groups: [],
                totalImagesScanned: UInt64.max,
                totalImagesFailed: 1,
                issues: [issue],
                fileLimit: UInt64.max
            ),
            makeResult(groups: [], totalImagesScanned: 2, fileLimit: 1),
        ]

        for result in malformedResults {
            let service = StubSelectedSimilarImageAccessService()
            service.scanResult = .success(result)
            let vm = SimilarImagesViewModel(selectedImages: service)

            await vm.startScan(grantID: "malformed")

            XCTAssertEqual(vm.flowState, .error(.init(operation: .scan, grantID: "malformed")))
            XCTAssertNil(vm.scanResult)
            XCTAssertFalse(vm.canEditReview)
        }
    }

    func testKeeperResponseCannotChangeFileLimitCoverage() async {
        let initial = makeResult(
            groups: [makeGroup(images: [
                makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: true),
                makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: false),
            ])],
            fileLimit: 2,
            fileLimitReached: false
        )
        let changedResults = [
            makeResult(
                groups: [makeGroup(images: [
                    makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: false),
                    makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: true),
                ])],
                fileLimit: 3,
                fileLimitReached: false
            ),
            makeResult(
                groups: [makeGroup(images: [
                    makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: false),
                    makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: true),
                ])],
                fileLimit: 2,
                fileLimitReached: true
            ),
        ]

        for changed in changedResults {
            let service = StubSelectedSimilarImageAccessService()
            service.scanResult = .success(initial)
            service.keeperResult = .success(SimilarImageReview(
                reviewId: "review-2",
                groups: [SimilarImageReviewGroup(
                    groupId: "group-0",
                    keeperCandidateId: "copy",
                    reason: .chosenByUser
                )],
                result: changed
            ))
            let vm = SimilarImagesViewModel(selectedImages: service)
            await vm.startScan(grantID: "same-grant")

            await vm.chooseKeeper(candidateID: "copy")

            XCTAssertEqual(vm.flowState, .error(.init(operation: .keeperChange, grantID: "same-grant")))
            XCTAssertNil(vm.review)
        }
    }

    func testKeeperResponseCannotChangeUnverifiedCoverage() async {
        let unavailable = FfiSimilarImageIssue(
            displayName: "Sample unavailable.png",
            reason: .changedOrUnavailable
        )
        let initial = makeResult(
            groups: [makeGroup(images: [
                makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: true),
                makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: false),
            ])],
            totalFilesUnverified: 1,
            issues: [unavailable]
        )
        let changed = makeResult(
            groups: [makeGroup(images: [
                makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: false),
                makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: true),
            ])],
            totalFilesUnverified: 2,
            issues: [unavailable]
        )
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(initial)
        service.keeperResult = .success(SimilarImageReview(
            reviewId: "review-2",
            groups: [SimilarImageReviewGroup(
                groupId: "group-0",
                keeperCandidateId: "copy",
                reason: .chosenByUser
            )],
            result: changed
        ))
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "same-grant")

        await vm.chooseKeeper(candidateID: "copy")

        XCTAssertEqual(vm.flowState, .error(.init(operation: .keeperChange, grantID: "same-grant")))
        XCTAssertNil(vm.review)
    }

    func testPartialEmptyScanPreservesIssueCoverage() async {
        let service = StubSelectedSimilarImageAccessService()
        let issue = FfiSimilarImageIssue(displayName: "changed.png", reason: .changedOrUnavailable)
        service.scanResult = .success(makeResult(
            groups: [],
            totalImagesScanned: 3,
            totalImagesFailed: 1,
            issues: [issue]
        ))
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "selected-folder-grant")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.scanResult?.groups.isEmpty == true)
        XCTAssertEqual(vm.scanResult?.totalImagesScanned, 3)
        XCTAssertEqual(vm.scanResult?.totalImagesFailed, 1)
        XCTAssertEqual(vm.scanResult?.issues, [issue])
        XCTAssertTrue(vm.hasScanFailures)
        XCTAssertFalse(vm.allImagesFailed)
    }

    func testCleanEmptyScanHasNoFailureCoverage() async {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(.empty)
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "selected-folder-grant")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.totalImagesFailed, 0)
        XCTAssertTrue(vm.scanResult?.issues.isEmpty == true)
        XCTAssertFalse(vm.hasScanFailures)
        XCTAssertFalse(vm.allImagesFailed)
    }

    func testSecondScanReplacesPriorFailureCoverage() async {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(makeResult(
            groups: [],
            totalImagesScanned: 1,
            totalImagesFailed: 1,
            issues: [FfiSimilarImageIssue(displayName: "old.heic", reason: .readFailed)]
        ))
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "same-grant")
        XCTAssertEqual(vm.scanResult?.totalImagesFailed, 1)

        service.scanResult = .success(makeResult(groups: [], totalImagesScanned: 2))
        await vm.rescan()

        XCTAssertEqual(service.scanInvocations, 2)
        XCTAssertEqual(service.scanGrantID, "same-grant")
        XCTAssertEqual(vm.scanResult?.totalImagesScanned, 2)
        XCTAssertEqual(vm.scanResult?.totalImagesFailed, 0)
        XCTAssertTrue(vm.scanResult?.issues.isEmpty == true)
    }

    func testRescanClearsUnverifiedIssuesAndOldSelection() async {
        let service = keeperService(
            totalFilesUnverified: 1,
            issues: [FfiSimilarImageIssue(
                displayName: "Sample unavailable.png",
                reason: .changedOrUnavailable
            )]
        )
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "same-grant")
        vm.toggleSelection(candidateID: "copy")
        XCTAssertEqual(vm.selectedCandidateIDs, ["copy"])

        service.scanResult = .success(.empty)
        await vm.rescan()

        XCTAssertEqual(service.scanInvocations, 2)
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.totalFilesUnverified, 0)
        XCTAssertTrue(vm.scanResult?.issues.isEmpty == true)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertFalse(vm.hasScanFailures)
    }

    func testRescanGuardRejectsModalPickerAndNonLoadedStates() async {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "same-grant")
        XCTAssertTrue(vm.canRescan(isFolderPickerPresented: false))

        vm.selectAllDuplicates()
        vm.requestClean()
        XCTAssertFalse(vm.canRescan(isFolderPickerPresented: false))
        await vm.rescan()
        XCTAssertEqual(service.scanInvocations, 1)
        vm.cancelConfirmation()

        XCTAssertFalse(vm.canRescan(isFolderPickerPresented: true))
        await vm.rescan(isFolderPickerPresented: true)
        XCTAssertEqual(service.scanInvocations, 1)

        vm.flowState = .scanning
        XCTAssertFalse(vm.canRescan(isFolderPickerPresented: false))
        vm.flowState = .cleaning
        XCTAssertFalse(vm.canRescan(isFolderPickerPresented: false))
    }

    func testKeeperChangeRetainsScanFailureCoverage() async {
        let service = StubSelectedSimilarImageAccessService()
        let issue = FfiSimilarImageIssue(displayName: "unreadable.heic", reason: .readFailed)
        let initial = makeResult(
            groups: [makeGroup(images: [
                makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: true),
                makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: false),
            ])],
            totalImagesFailed: 1,
            issues: [issue]
        )
        let updated = makeResult(
            groups: [makeGroup(images: [
                makeImage(id: "keeper", name: "keeper.jpg", size: 300, keeper: false),
                makeImage(id: "copy", name: "copy.jpg", size: 100, keeper: true),
            ])],
            totalImagesFailed: 1,
            issues: [issue]
        )
        service.scanResult = .success(initial)
        service.keeperResult = .success(SimilarImageReview(
            reviewId: "review-2",
            groups: [SimilarImageReviewGroup(
                groupId: "group-0",
                keeperCandidateId: "copy",
                reason: .chosenByUser
            )],
            result: updated
        ))
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "same-grant")

        await vm.chooseKeeper(candidateID: "copy")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.totalImagesFailed, 1)
        XCTAssertEqual(vm.scanResult?.issues, [issue])
    }

    func testCancelledLateScanCannotRestoreFailureCoverage() async {
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(makeResult(
            groups: [],
            totalImagesScanned: 1,
            totalImagesFailed: 1,
            issues: [FfiSimilarImageIssue(displayName: "late.jpg", reason: .readFailed)]
        ))
        let gate = SimilarImageAsyncGate()
        service.beforeScan = { await gate.pause() }
        let vm = SimilarImagesViewModel(selectedImages: service)
        let scan = Task { await vm.startScan(grantID: "same-grant") }
        await gate.waitUntilPaused()

        vm.cancelScan()
        await gate.resume()
        await scan.value

        XCTAssertEqual(vm.flowState, .cancelled)
        XCTAssertNil(vm.scanResult)
    }

    func testMalformedFailureCoverageFailsScanSafely() async {
        let malformedResults = [
            makeResult(groups: [], totalImagesScanned: 1, totalImagesFailed: 1, issues: []),
            makeResult(
                groups: [],
                totalImagesScanned: 1,
                issues: [FfiSimilarImageIssue(displayName: "unexpected.jpg", reason: .readFailed)]
            ),
            makeResult(
                groups: [],
                totalImagesScanned: 1,
                totalImagesFailed: 1,
                issues: [
                    FfiSimilarImageIssue(displayName: "first.jpg", reason: .readFailed),
                    FfiSimilarImageIssue(displayName: "second.jpg", reason: .decodeFailed),
                ]
            ),
            makeResult(
                groups: [],
                totalImagesScanned: 1,
                totalImagesFailed: 101,
                issues: (0...100).map {
                    FfiSimilarImageIssue(displayName: "issue-\($0).jpg", reason: .readFailed)
                }
            ),
        ]

        for result in malformedResults {
            let service = StubSelectedSimilarImageAccessService()
            service.scanResult = .success(result)
            let vm = SimilarImagesViewModel(selectedImages: service)

            await vm.startScan(grantID: "selected-folder-grant")

            XCTAssertEqual(vm.flowState, .error(.init(operation: .scan, grantID: "selected-folder-grant")))
            XCTAssertNil(vm.scanResult)
            XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        }
    }

    func testMalformedUnverifiedCoverageFailsScanSafely() async {
        let unavailable = FfiSimilarImageIssue(
            displayName: "Sample unavailable.png",
            reason: .changedOrUnavailable
        )
        let malformedResults = [
            makeResult(
                groups: [],
                totalImagesScanned: 0,
                totalImagesFailed: UInt64.max,
                totalFilesUnverified: 1,
                issues: [unavailable],
                fileLimit: UInt64.max
            ),
            makeResult(
                groups: [],
                totalImagesScanned: 0,
                totalFilesUnverified: 1,
                issues: []
            ),
            makeResult(
                groups: [],
                totalImagesScanned: 0,
                totalFilesUnverified: 1,
                issues: [
                    unavailable,
                    FfiSimilarImageIssue(displayName: "second.png", reason: .changedOrUnavailable),
                ]
            ),
        ]

        for result in malformedResults {
            let service = StubSelectedSimilarImageAccessService()
            service.scanResult = .success(result)
            let vm = SimilarImagesViewModel(selectedImages: service)

            await vm.startScan(grantID: "scope")

            XCTAssertEqual(vm.flowState, .error(.init(operation: .scan, grantID: "scope")))
            XCTAssertNil(vm.scanResult)
        }
    }

    func testCombinedProblemCountDrivesMoreCountAfterHundredIssues() async {
        let issues = (0..<100).map {
            FfiSimilarImageIssue(displayName: "issue-\($0).png", reason: .readFailed)
        }
        let service = StubSelectedSimilarImageAccessService()
        service.scanResult = .success(makeResult(
            groups: [],
            totalImagesScanned: 0,
            totalImagesFailed: 60,
            totalFilesUnverified: 41,
            issues: issues
        ))
        let vm = SimilarImagesViewModel(selectedImages: service)

        await vm.startScan(grantID: "scope")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanProblemCount, 101)
        XCTAssertEqual(vm.unlistedScanProblemCount, 1)
    }

    func testStartScanAutoExpandsOnlyExistingFirstThreeGroups() async {
        let selectedImages = StubSelectedSimilarImageAccessService()
        selectedImages.scanResult = .success(makeResult(groups: (0..<4).map { index in
            makeGroup(images: [
                makeImage(id: opaqueID("k\(index)"), name: "keeper-\(index).jpg", size: 2, keeper: true),
                makeImage(id: opaqueID("r\(index)"), name: "similar-\(index).jpg", size: 1, keeper: false),
            ])
        }))
        let vm = SimilarImagesViewModel(selectedImages: selectedImages)

        await vm.startScan(grantID: "grant")

        XCTAssertEqual(vm.expandedGroups, ["group-0", "group-1", "group-2"])
    }

    func testThumbnailUsesActiveGrantCachesVerifiedBytesAndIgnoresUnknownCandidate() async {
        let selectedImages = StubSelectedSimilarImageAccessService()
        let keeper = makeImage(id: opaqueID("keeper"), name: "keeper.jpg", size: 200, keeper: true)
        let removable = makeImage(id: opaqueID("remove"), name: "similar.jpg", size: 100, keeper: false)
        selectedImages.scanResult = .success(makeResult(groups: [makeGroup(images: [keeper, removable])]))
        selectedImages.thumbnailResult = .success(Data([0xFF, 0xD8, 0xFF, 0xD9]))
        let vm = SimilarImagesViewModel(selectedImages: selectedImages)

        await vm.startScan(grantID: "selected-folder-grant")
        await vm.loadThumbnail(candidateID: keeper.candidateId)
        await vm.loadThumbnail(candidateID: keeper.candidateId)
        await vm.loadThumbnail(candidateID: opaqueID("outside-preview"))

        XCTAssertEqual(selectedImages.thumbnailInvocations, 1)
        XCTAssertEqual(selectedImages.thumbnailGrantID, "selected-folder-grant")
        XCTAssertEqual(selectedImages.thumbnailCandidateID, keeper.candidateId)
        XCTAssertEqual(selectedImages.thumbnailMaxDimension, 256)
        XCTAssertEqual(vm.thumbnailDataByCandidateID[keeper.candidateId], Data([0xFF, 0xD8, 0xFF, 0xD9]))
    }

    func testStartScanFailureUsesRedactedMessage() async {
        struct PrivateFailure: LocalizedError {
            var errorDescription: String? { "/Users/private/selected/photo.jpg" }
        }
        let selectedImages = StubSelectedSimilarImageAccessService()
        selectedImages.scanResult = .failure(PrivateFailure())
        let vm = SimilarImagesViewModel(selectedImages: selectedImages)

        await vm.startScan(grantID: "grant")

        XCTAssertEqual(vm.flowState, .error(.init(operation: .scan, grantID: "grant")))
    }

    func testCancelScanPublishesNonFailureAndRejectsLateResult() async {
        let service = keeperService()
        let gate = SimilarImageAsyncGate()
        service.beforeScan = { await gate.pause() }
        let vm = SimilarImagesViewModel(selectedImages: service)
        let scan = Task { await vm.startScan(grantID: "grant") }
        await gate.waitUntilPaused()

        vm.cancelScan()

        XCTAssertTrue(service.scanCancelToken?.isCancelled() == true)
        XCTAssertEqual(vm.flowState, .cancelled, "Keep a non-failure cancellation acknowledgement visible")
        let cancelledState = vm.flowState
        XCTAssertNil(vm.review)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertTrue(vm.thumbnailDataByCandidateID.isEmpty)
        XCTAssertNil(vm.confirmation)
        await gate.resume()
        await scan.value
        XCTAssertEqual(vm.flowState, cancelledState)
        XCTAssertNil(vm.review)
    }

    func testAccessInvalidationDuringCleanupPreservesConfirmedReceipt() async throws {
        let service = keeperService()
        let gate = SimilarImageAsyncGate()
        service.beforeCleanup = { await gate.pause() }
        service.cleanupResult = .success(FfiCleanupResult(filesDeleted: 1, plannedFiles: 1, isDryRun: false,
            bytesFreed: 0, logicalBytesRemoved: 0, availableCapacityDelta: 0, availableCapacityMeasured: false,
            bytesReadyToReclaim: 8, mode: .trash, errors: [], durationSecs: 0))
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        vm.selectAllDuplicates()
        vm.requestClean()
        let confirmation = try XCTUnwrap(vm.confirmation)
        let cleanup = Task { await vm.executeCleanup(confirmationID: confirmation.id) }
        await gate.waitUntilPaused()
        vm.validateFolderAccess([])
        await gate.resume()
        await cleanup.value
        XCTAssertEqual(vm.cleanupResult?.filesDeleted, 1, "Revocation cannot erase a receipt for an already-started operation")
        XCTAssertEqual(vm.flowState, .completed(filesDeleted: 1, bytesFreed: 0, errors: []))
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
    }

    func testBookmarkReplacementRejectsFrozenSelectionAndLateScan() async throws {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        await vm.startScan(grantID: "grant")
        vm.selectAllDuplicates()
        vm.requestClean()
        let old = try XCTUnwrap(vm.confirmation)
        vm.invalidateFolderAccess()
        await vm.executeCleanup(confirmationID: old.id)
        XCTAssertEqual(service.cleanupInvocations, 0)
        XCTAssertNil(vm.review)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertEqual(vm.flowState, .accessRequired(.notRequested))
        let gate = SimilarImageAsyncGate()
        service.beforeScan = { await gate.pause() }
        let scan = Task { await vm.startScan(grantID: "grant") }
        await gate.waitUntilPaused()
        vm.invalidateFolderAccess()
        await gate.resume()
        await scan.value
        XCTAssertNil(vm.review)
        XCTAssertEqual(vm.flowState, .accessRequired(.notRequested))
    }

    func testCancelledScanReplyCannotReplaceNewScan() async {
        let service = keeperService()
        let gate = SimilarImageAsyncGate()
        service.beforeScan = { await gate.pause() }
        let vm = SimilarImagesViewModel(selectedImages: service)
        let oldScan = Task { await vm.startScan(grantID: "grant") }
        await gate.waitUntilPaused()
        vm.cancelScan()
        service.beforeScan = nil
        await vm.startScan(grantID: "grant")
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertFalse(service.scanCancelToken?.isCancelled() ?? true)
        await gate.resume()
        await oldScan.value
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertNotNil(vm.review)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertNil(vm.confirmation)
    }

    func testCancelledTokenDoesNotPresentFailureForReturnOrThrow() async {
        for throwsError in [false, true] {
            let service = keeperService()
            if throwsError { service.scanResult = .failure(CancellationError()) }
            let gate = SimilarImageAsyncGate()
            service.beforeScan = { await gate.pause() }
            let vm = SimilarImagesViewModel(selectedImages: service)
            let scan = Task { await vm.startScan(grantID: "grant") }
            await gate.waitUntilPaused()
            service.scanCancelToken?.cancel()
            await gate.resume()
            await scan.value
            XCTAssertEqual(vm.flowState, .cancelled, "Cancelled token is not scan failure, throws=\(throwsError)")
            XCTAssertNil(vm.review)
        }
    }

    func testCancelOutsideScanningPreservesActualFailureAndReview() async {
        let service = keeperService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        let failure = SimilarImagesViewModel.Failure(operation: .scan, grantID: "grant")
        vm.flowState = .error(failure)
        vm.cancelScan()
        XCTAssertEqual(vm.flowState, .error(failure))
        await vm.startScan(grantID: "grant")
        vm.selectAllDuplicates()
        let selected = vm.selectedCandidateIDs
        vm.cancelScan()
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.selectedCandidateIDs, selected)
        XCTAssertNotNil(vm.review)
    }

    func testSelectAllAndToggleNeverSelectKeeper() async {
        let service = StubSelectedSimilarImageAccessService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        let keeper = makeImage(id: opaqueID("keeper"), name: "keeper.jpg", size: 500, keeper: true)
        let first = makeImage(id: opaqueID("first"), name: "similar-a.jpg", size: 200, keeper: false)
        let second = makeImage(id: opaqueID("second"), name: "similar-b.jpg", size: 100, keeper: false)
        service.scanResult = .success(makeResult(groups: [makeGroup(images: [first, keeper, second])]))
        await vm.startScan(grantID: "grant")

        vm.toggleSelection(candidateID: keeper.candidateId)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)

        vm.selectAllDuplicates()
        XCTAssertEqual(vm.selectedCandidateIDs, [first.candidateId, second.candidateId])

        vm.toggleSelection(candidateID: first.candidateId)
        XCTAssertEqual(vm.selectedCandidateIDs, [second.candidateId])
    }

    func testSelectedBytesSumOpaqueCandidatesAcrossGroups() async {
        let service = StubSelectedSimilarImageAccessService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        let first = makeImage(id: opaqueID("first"), name: "one.jpg", size: 200, keeper: false)
        let second = makeImage(id: opaqueID("second"), name: "two.jpg", size: 500, keeper: false)
        service.scanResult = .success(makeResult(groups: [
            makeGroup(images: [makeImage(id: opaqueID("keep1"), name: "keep.jpg", size: 900, keeper: true), first]),
            makeGroup(images: [makeImage(id: opaqueID("keep2"), name: "keep.jpg", size: 800, keeper: true), second]),
        ]))
        await vm.startScan(grantID: "grant")
        vm.selectedCandidateIDs = [first.candidateId, second.candidateId]

        XCTAssertEqual(vm.selectedBytesTotal, 700)
    }

    func testCleanupUsesSameGrantOpaqueIDsAndTrashOnly() async {
        let selectedImages = StubSelectedSimilarImageAccessService()
        selectedImages.cleanupResult = .success(FfiCleanupResult(
            filesDeleted: 1,
            bytesFreed: 50,
            errors: [],
            durationSecs: 0.1
        ))
        let keeper = makeImage(id: opaqueID("keeper"), name: "keeper.jpg", size: 100, keeper: true)
        let removable = makeImage(id: opaqueID("remove"), name: "similar.jpg", size: 50, keeper: false)
        selectedImages.scanResult = .success(makeResult(groups: [makeGroup(images: [keeper, removable])]))
        let vm = SimilarImagesViewModel(selectedImages: selectedImages)
        await vm.startScan(grantID: "selected-folder-grant")
        vm.selectedCandidateIDs = [removable.candidateId]

        vm.requestClean()
        await vm.executeCleanup(confirmationID: vm.confirmation!.id)

        XCTAssertEqual(selectedImages.cleanupInvocations, 1)
        XCTAssertEqual(selectedImages.cleanupGrantID, "selected-folder-grant")
        XCTAssertEqual(selectedImages.cleanupCandidateIDs, [removable.candidateId])
        XCTAssertEqual(selectedImages.cleanupOptions?.useTrash, true)
        XCTAssertEqual(selectedImages.cleanupOptions?.secureDelete, false)
        XCTAssertEqual(vm.availableDeletionModes, [.trash])
        XCTAssertEqual(vm.flowState, .completed(filesDeleted: 1, bytesFreed: 50, errors: []))
    }

    func testCleanupWithoutActiveReviewDoesNothing() async {
        let service = StubSelectedSimilarImageAccessService()
        let vm = SimilarImagesViewModel(selectedImages: service)
        vm.selectedCandidateIDs = ["untrusted"]
        vm.requestClean()
        await vm.executeCleanup(confirmationID: UUID())
        XCTAssertNil(vm.confirmation)
        XCTAssertEqual(service.cleanupInvocations, 0)
        XCTAssertEqual(vm.flowState, .idle)
    }

    func testRestartFlowClearsScanLocalAuthorityAndSelection() async {
        let selectedImages = StubSelectedSimilarImageAccessService()
        selectedImages.scanResult = .success(.empty)
        let vm = SimilarImagesViewModel(selectedImages: selectedImages)
        await vm.startScan(grantID: "grant")
        vm.selectedCandidateIDs = [opaqueID("stale")]
        vm.expandedGroups = ["group-0", "group-1"]

        vm.restartFlow()

        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertTrue(vm.expandedGroups.isEmpty)
    }

    func testSortedGroupsAndThresholdBuckets() {
        let vm = SimilarImagesViewModel(selectedImages: StubSelectedSimilarImageAccessService())
        vm.setSortOrder(.recoverable)
        let groups = [
            makeGroup(images: [], recoverable: 100),
            makeGroup(images: [], recoverable: 9_000),
            makeGroup(images: [], recoverable: 500),
        ]

        XCTAssertEqual(vm.sortedGroups(groups).map(\.recoverableSize), [9_000, 500, 100])
        XCTAssertEqual(SimilarImagesViewModel.thresholdLabel(for: 1), "very strict")
        XCTAssertEqual(SimilarImagesViewModel.thresholdLabel(for: 7), "balanced")
        XCTAssertEqual(SimilarImagesViewModel.thresholdLabel(for: 16), "very permissive")
    }

    private func opaqueID(_ seed: String) -> String {
        let encoded = seed.utf8.map { String(format: "%02x", $0) }.joined()
        return String((encoded + String(repeating: "0", count: 48)).prefix(48))
    }

    private func makeImage(
        id: String,
        name: String,
        size: UInt64,
        keeper: Bool
    ) -> FfiSimilarImageInfo {
        FfiSimilarImageInfo(
            candidateId: id,
            displayName: name,
            locationLabel: "Selected Folder",
            size: size,
            width: 100,
            height: 100,
            isKeeper: keeper
        )
    }

    private func makeGroup(
        images: [FfiSimilarImageInfo],
        recoverable: UInt64? = nil
    ) -> FfiSimilarImageGroup {
        let total = images.reduce(UInt64(0)) { $0 + $1.size }
        let removable = images.lazy.filter { !$0.isKeeper }.reduce(UInt64(0)) { $0 + $1.size }
        return FfiSimilarImageGroup(
            images: images,
            totalSize: total,
            recoverableSize: recoverable ?? removable,
            keeperCandidateId: images.first(where: \.isKeeper)?.candidateId ?? ""
        )
    }

    private func makeResult(
        groups: [FfiSimilarImageGroup],
        totalImagesScanned: UInt64? = nil,
        totalImagesFailed: UInt64 = 0,
        totalFilesUnverified: UInt64 = 0,
        issues: [FfiSimilarImageIssue] = [],
        fileLimit: UInt64 = 50_000,
        fileLimitReached: Bool = false
    ) -> FfiSimilarImagesResult {
        FfiSimilarImagesResult(
            groups: groups,
            totalImagesScanned: totalImagesScanned ?? UInt64(groups.flatMap(\.images).count),
            totalImagesFailed: totalImagesFailed,
            totalFilesUnverified: totalFilesUnverified,
            issues: issues,
            fileLimit: fileLimit,
            fileLimitReached: fileLimitReached,
            totalGroups: UInt64(groups.count),
            totalSimilarImages: UInt64(groups.flatMap(\.images).count),
            totalRecoverableSize: groups.reduce(UInt64(0)) { $0 + $1.recoverableSize },
            scanDurationMs: 1
        )
    }
}

private final class StubSelectedSimilarImageAccessService: SelectedSimilarImageAccessService, @unchecked Sendable {
    var beforeScan: (@Sendable () async -> Void)?
    var beforeKeeper: (@Sendable () async -> Void)?
    var beforeThumbnail: (@Sendable () async -> Void)?
    var beforeCleanup: (@Sendable () async -> Void)?
    var keeperInvocations = 0
    var keeperReviewID: String?
    var keeperCandidateID: String?
    var keeperResult: Result<SimilarImageReview, Error> = .failure(CancellationError())
    var cleanupReviewID: String?
    var scanInvocations = 0
    var scanGrantID: String?
    var scanThreshold: UInt32?
    var scanMinSize: UInt64?
    var scanCancelToken: CancellationToken?
    var scanResult: Result<FfiSimilarImagesResult, Error> = .success(.empty)

    var cleanupInvocations = 0
    var cleanupGrantID: String?
    var cleanupCandidateIDs: [String]?
    var cleanupOptions: FfiCleanupOptions?
    var cleanupResult: Result<FfiCleanupResult, Error> = .success(.empty)

    var thumbnailInvocations = 0
    var thumbnailGrantID: String?
    var thumbnailCandidateID: String?
    var thumbnailMaxDimension: UInt32?
    var thumbnailResult: Result<Data, Error> = .success(Data())

    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        FfiDeletionPolicy(
            defaultMode: .trash,
            allowedModes: [.trash],
            requiresExplicitSelection: true,
            requiresDestructiveConfirmation: true
        )
    }

    func scan(
        grantID: String,
        threshold: UInt32,
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> SimilarImageReview {
        scanInvocations += 1
        scanGrantID = grantID
        scanThreshold = threshold
        scanMinSize = minSizeBytes
        scanCancelToken = cancelToken
        await beforeScan?()
        let result = try scanResult.get()
        return SimilarImageReview(reviewId: "review-1", groups: result.groups.enumerated().map {
            SimilarImageReviewGroup(groupId: "group-\($0.offset)", keeperCandidateId: $0.element.keeperCandidateId, reason: .highestResolution)
        }, result: result)
    }

    func chooseKeeper(grantID: String, reviewID: String, candidateID: String) async throws -> SimilarImageReview {
        keeperInvocations += 1
        keeperReviewID = reviewID
        keeperCandidateID = candidateID
        await beforeKeeper?()
        return try keeperResult.get()
    }

    func cleanup(
        grantID: String,
        reviewID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        cleanupInvocations += 1
        cleanupReviewID = reviewID
        cleanupGrantID = grantID
        cleanupCandidateIDs = candidateIDs
        cleanupOptions = options
        await beforeCleanup?()
        return try cleanupResult.get()
    }

    func thumbnail(
        grantID: String,
        candidateID: String,
        maxDimension: UInt32
    ) async throws -> Data {
        thumbnailInvocations += 1
        thumbnailGrantID = grantID
        thumbnailCandidateID = candidateID
        thumbnailMaxDimension = maxDimension
        await beforeThumbnail?()
        return try thumbnailResult.get()
    }
}

private actor SimilarImageAsyncGate {
    private var continuation: CheckedContinuation<Void, Never>?
    private var observers: [CheckedContinuation<Void, Never>] = []

    func pause() async {
        await withCheckedContinuation { continuation in
            self.continuation = continuation
            observers.forEach { $0.resume() }
            observers.removeAll()
        }
    }

    func waitUntilPaused() async {
        if continuation != nil { return }
        await withCheckedContinuation { observers.append($0) }
    }

    func resume() {
        continuation?.resume()
        continuation = nil
    }
}
