import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

@MainActor
final class MailAttachmentsViewModelTests: XCTestCase {
    private let library = MailScope(grantID: "library", kind: .library, canonicalRootPath: "/fixture/Library")
    private let direct = MailScope(grantID: "direct", kind: .downloads,
                                   canonicalRootPath: "/fixture/Library/Mail Downloads")

    func testSameGrantReplacementInvalidatesFrozenReviewWithoutMutation() async throws {
        let service = MailServiceFixture()
        let vm = MailAttachmentsViewModel(service: service)
        await vm.startScan(scopes: [library])
        vm.selectAll()
        vm.requestClean()
        let old = try XCTUnwrap(vm.confirmation)
        var replaced = library
        replaced.accessRevision = 1
        vm.updateScopes([replaced])
        XCTAssertTrue(vm.rows.isEmpty)
        XCTAssertTrue(vm.selectedIDs.isEmpty)
        XCTAssertNil(vm.confirmation)
        await vm.executeCleanup(scopes: [replaced], confirmationID: old.id)
        XCTAssertTrue(service.cleanups.isEmpty)
        await vm.startScan(scopes: [replaced])
        XCTAssertTrue(vm.selectedIDs.isEmpty)
    }

    func testTypedScanFailuresAreLocalizedWithoutPayloadOrPathInEveryLocale() async throws {
        let failures: [(Error, String)] = [
            (EmeraldError.IdentityChanged(msg: "private English /secret/mail"), "mail.error.changed"),
            (EmeraldError.InputUnavailable(msg: "private English /secret/mail"), "mail.error.unavailable"),
            (EmeraldError.PermissionDenied(msg: "private English /secret/mail"), "mail.error.denied"),
            (EmeraldError.InternalError(msg: "private English /secret/mail"), "mail.error.scan"),
            (FileAccessError.staleBookmark, "folderAccess.error.stale"),
            (FileAccessError.readOnlyVolume, "folderAccess.error.readOnly"),
        ]
        for locale in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let bundle = try XCTUnwrap(Bundle(path: XCTUnwrap(Bundle.main.path(forResource: locale, ofType: "lproj"))))
            for (error, key) in failures {
                let service = MailServiceFixture()
                service.scanError = error
                let vm = MailAttachmentsViewModel(service: service, localizationBundle: bundle)
                await vm.startScan(scopes: [library])
                let expected = bundle.localizedString(forKey: key, value: nil, table: nil)
                XCTAssertNotEqual(expected, key, locale)
                XCTAssertEqual(vm.scanFailures, [expected], locale)
                XCTAssertTrue(vm.rows.isEmpty)
                XCTAssertFalse(vm.scanFailures.joined().contains("/fixture"))
                XCTAssertFalse(vm.scanFailures.joined().contains("private English"))
            }
        }
    }

    func testCleanupFailureReceiptsAreLocalizedAndKeepOutcomeTruthInEveryLocale() async throws {
        let cases: [(FfiSystemJunkCleanupTerminal, FfiSystemJunkCleanupFailureReason?, String)] = [
            (.partial, nil, "mail.error.partial"),
            (.partial, .insufficientSpace, "cleanupResult.remaining.insufficientSpace"),
            (.recoveryRequired, nil, "cleanupResult.recovery.detail"),
            (.cancelled, nil, "mail.error.cancelled"),
        ]
        for locale in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let bundle = try XCTUnwrap(Bundle(path: XCTUnwrap(Bundle.main.path(forResource: locale, ofType: "lproj"))))
            for (terminal, reason, key) in cases {
                let service = MailServiceFixture(terminals: ["library": terminal])
                service.receiptErrors = ["private English /secret/mail"]
                service.failureReason = reason
                let vm = MailAttachmentsViewModel(service: service, localizationBundle: bundle)
                await vm.startScan(scopes: [library])
                vm.selectAll()
                vm.requestClean()
                await vm.executeCleanup(scopes: [library], confirmationID: try XCTUnwrap(vm.confirmation?.id))
                let summary = try XCTUnwrap(vm.summary)
                let expected = bundle.localizedString(forKey: key, value: nil, table: nil)
                XCTAssertNotEqual(expected, key, locale)
                XCTAssertEqual(summary.errors, [expected], locale)
                XCTAssertEqual(summary.controlledOutcome?.terminal, terminal)
                XCTAssertEqual(summary.filesDeleted, 0)
                XCTAssertFalse(summary.isSuccess)
                XCTAssertEqual(summary.controlledOutcome?.failedFiles, terminal == .recoveryRequired ? nil : (terminal == .partial ? 1 : 0))
                XCTAssertEqual(summary.controlledOutcome?.notAttemptedFiles, terminal == .recoveryRequired ? nil : (terminal == .cancelled ? 1 : 0))
            }
            let service = MailServiceFixture()
            service.cleanupError = EmeraldError.PermissionDenied(msg: "private English /secret/mail")
            let vm = MailAttachmentsViewModel(service: service, localizationBundle: bundle)
            await vm.startScan(scopes: [library])
            vm.selectAll()
            vm.requestClean()
            await vm.executeCleanup(scopes: [library], confirmationID: try XCTUnwrap(vm.confirmation?.id))
            XCTAssertEqual(vm.summary?.errors, [bundle.localizedString(forKey: "mail.error.denied", value: nil, table: nil)])
            XCTAssertFalse(vm.summary?.isSuccess == true)
            XCTAssertNil(vm.summary?.controlledOutcome?.failedFiles)
            XCTAssertNil(vm.summary?.controlledOutcome?.notAttemptedFiles)
        }
    }

    func testMissingGrantCannotProduceReviewOrConfirmation() async {
        let service = MailServiceFixture()
        let vm = MailAttachmentsViewModel(service: service)
        await vm.startScan(scopes: [])
        vm.requestClean()
        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertTrue(vm.rows.isEmpty)
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(service.scans.isEmpty)
        XCTAssertFalse(vm.scanFailures.isEmpty)
    }

    func testReviewedRowsStartWithZeroSelectionAndFreezeScanCriteria() async {
        let service = MailServiceFixture()
        let vm = MailAttachmentsViewModel(service: service)
        await vm.startScan(scopes: [library])
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.rows.count, 1)
        XCTAssertEqual(vm.rows.first?.item.displayName, "shared.pdf")
        XCTAssertEqual(vm.rows.first?.displayLocation, "/fixture/Library/Mail Downloads/A/shared.pdf")
        XCTAssertTrue(vm.selectedIDs.isEmpty)
        XCTAssertEqual(vm.reviewCriteria?.minSizeMib, 1)
        XCTAssertEqual(service.scans, ["library|library|1"])
        vm.requestClean()
        XCTAssertNil(vm.confirmation)
    }

    func testExplicitSelectionProducesConfirmationAndCancelNeverMutates() async throws {
        let service = MailServiceFixture()
        let vm = MailAttachmentsViewModel(service: service)
        await vm.startScan(scopes: [library])
        let id = try XCTUnwrap(vm.rows.first?.id)
        vm.toggleSelection(id: id)
        vm.requestClean()
        XCTAssertEqual(vm.confirmation?.items.map(\.location), [
            "/fixture/Library/Mail Downloads/A/shared.pdf",
        ])
        let confirmationID = try XCTUnwrap(vm.confirmation?.id)
        vm.cancelConfirmation()
        await vm.executeCleanup(scopes: [library], confirmationID: confirmationID)
        XCTAssertTrue(service.cleanups.isEmpty)
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testQueuedApprovalCannotExecuteAReplacementConfirmation() async throws {
        let service = MailServiceFixture()
        var review = FfiSelectedMailReview.fixture(reviewID: "review-library")
        review.items.append(FfiSelectedMailItem(candidateId: "second-candidate", displayName: "second.pdf",
            locationLabel: "Mail Downloads/B", sourceId: "mail-downloads", size: 20,
            modifiedAtUnix: 1_700_000_001))
        review.totalSize = 30
        service.reviews["library"] = review
        let vm = MailAttachmentsViewModel(service: service)
        await vm.startScan(scopes: [library])
        let firstID = try XCTUnwrap(vm.rows.first?.id)
        let secondID = try XCTUnwrap(vm.rows.last?.id)
        vm.toggleSelection(id: firstID)
        vm.requestClean()
        let approvedConfirmationID = try XCTUnwrap(vm.confirmation?.id)

        let queuedApproval = Task { @MainActor in
            await vm.executeCleanup(scopes: [library], confirmationID: approvedConfirmationID)
        }
        vm.clearSelection()
        vm.toggleSelection(id: secondID)
        vm.requestClean()
        let replacementConfirmationID = try XCTUnwrap(vm.confirmation?.id)
        vm.cancelConfirmation(id: approvedConfirmationID)

        await queuedApproval.value

        XCTAssertTrue(service.cleanups.isEmpty)
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.selectedIDs, Set([secondID]))
        XCTAssertEqual(vm.confirmation?.id, replacementConfirmationID)
    }

    func testScopeAndThresholdChangesInvalidateReviewSelectionAndConfirmation() async {
        let vm = MailAttachmentsViewModel(service: MailServiceFixture())
        await vm.startScan(scopes: [library])
        vm.selectAll()
        vm.requestClean()
        XCTAssertNotNil(vm.confirmation)
        vm.updateMinSizeMib(10)
        XCTAssertEqual(vm.minSizeMib, 10)
        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertTrue(vm.rows.isEmpty)
        XCTAssertTrue(vm.selectedIDs.isEmpty)
        XCTAssertNil(vm.confirmation)
        XCTAssertNil(vm.reviewCriteria)
        await vm.startScan(scopes: [library])
        vm.selectAll()
        vm.requestClean()
        vm.updateScopes([direct])
        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertTrue(vm.rows.isEmpty)
        XCTAssertNil(vm.confirmation)
    }

    func testOverlappingDirectRootWinsWithoutDuplicatingRowsOrCleanup() async throws {
        let service = MailServiceFixture()
        service.reviews["direct"] = .fixture(reviewID: "review-direct", sourceID: "mail-downloads",
                                               locationRelativePath: "", itemParentPath: "A")
        let vm = MailAttachmentsViewModel(service: service)
        await vm.startScan(scopes: [library, direct])
        XCTAssertEqual(vm.rows.count, 1)
        XCTAssertEqual(vm.rows.first?.scope.grantID, "direct")
        XCTAssertEqual(vm.rows.first?.displayLocation, "/fixture/Library/Mail Downloads/A/shared.pdf")
        vm.selectAll()
        vm.requestClean()
        let confirmationID = try XCTUnwrap(vm.confirmation?.id)
        await vm.executeCleanup(scopes: [library, direct], confirmationID: confirmationID)
        XCTAssertEqual(service.cleanups, ["direct|review-direct|same-candidate"])
    }

    func testDuplicateGrantsForSameCanonicalRootAreScannedOnlyOnce() async {
        let duplicate = MailScope(grantID: "library-duplicate", kind: .library,
                                  canonicalRootPath: "/fixture/Library/../Library")
        let service = MailServiceFixture()
        service.reviews["library-duplicate"] = .fixture(reviewID: "review-library-duplicate")
        let vm = MailAttachmentsViewModel(service: service)

        await vm.startScan(scopes: [library, duplicate])

        XCTAssertEqual(service.scans, ["library|library|1"])
        XCTAssertEqual(vm.roots.count, 1)
        XCTAssertEqual(vm.rows.count, 1)
        XCTAssertEqual(vm.rows.first?.scope.grantID, "library")
    }

    func testUnrelatedLibraryRootsRemainIndependentWithDistinctLocations() async {
        let second = MailScope(grantID: "library-two", kind: .library, canonicalRootPath: "/other/Library")
        let service = MailServiceFixture()
        service.reviews["library-two"] = .fixture(reviewID: "review-library-two")
        let vm = MailAttachmentsViewModel(service: service)
        await vm.startScan(scopes: [library, second])
        XCTAssertEqual(vm.rows.count, 2)
        XCTAssertEqual(Set(vm.rows.map(\.displayLocation)), Set([
            "/fixture/Library/Mail Downloads/A/shared.pdf",
            "/other/Library/Mail Downloads/A/shared.pdf",
        ]))
        vm.selectAll()
        vm.requestClean()
        XCTAssertEqual(Set(vm.confirmation?.items.map(\.location) ?? []), Set([
            "/fixture/Library/Mail Downloads/A/shared.pdf",
            "/other/Library/Mail Downloads/A/shared.pdf",
        ]))
    }

    func testCancelledAndPartialReceiptsNeverBecomeSuccess() async throws {
        let cancelled = MailAttachmentsViewModel(service: MailServiceFixture(terminals: ["library": .cancelled]))
        await cancelled.startScan(scopes: [library])
        cancelled.selectAll()
        cancelled.requestClean()
        let cancelledConfirmationID = try XCTUnwrap(cancelled.confirmation?.id)
        await cancelled.executeCleanup(scopes: [library], confirmationID: cancelledConfirmationID)
        XCTAssertTrue(cancelled.summary?.isCancelled == true)
        XCTAssertFalse(cancelled.summary?.isSuccess == true)
        XCTAssertEqual(cancelled.summary?.filesDeleted, 0)

        let partial = MailAttachmentsViewModel(service: MailServiceFixture(terminals: ["library": .partial]))
        await partial.startScan(scopes: [library])
        partial.selectAll()
        partial.requestClean()
        let partialConfirmationID = try XCTUnwrap(partial.confirmation?.id)
        await partial.executeCleanup(scopes: [library], confirmationID: partialConfirmationID)
        XCTAssertTrue(partial.summary?.isPartial == true)
        XCTAssertFalse(partial.summary?.isSuccess == true)
        XCTAssertEqual(partial.summary?.controlledOutcome?.failedFiles, 1)
    }

    func testRecoveryStopsLaterRootsAndKeepsUnknownCounts() async throws {
        let second = MailScope(grantID: "library-two", kind: .library, canonicalRootPath: "/other/Library")
        let service = MailServiceFixture(terminals: ["library": .recoveryRequired])
        service.reviews["library-two"] = .fixture(reviewID: "review-library-two")
        let vm = MailAttachmentsViewModel(service: service)
        await vm.startScan(scopes: [library, second])
        vm.selectAll()
        vm.requestClean()
        let confirmationID = try XCTUnwrap(vm.confirmation?.id)
        await vm.executeCleanup(scopes: [library, second], confirmationID: confirmationID)
        XCTAssertEqual(service.cleanups.count, 1)
        XCTAssertTrue(vm.summary?.needsRecovery == true)
        XCTAssertNil(vm.summary?.controlledOutcome?.failedFiles)
        XCTAssertNil(vm.summary?.controlledOutcome?.notAttemptedFiles)
    }

    func testUntypedErrorPreservesPriorSummaryButLeavesCountsUnknownAndStopsLaterRoots() async throws {
        let second = MailScope(grantID: "library-two", kind: .library, canonicalRootPath: "/other/Library")
        let third = MailScope(grantID: "library-three", kind: .library, canonicalRootPath: "/third/Library")
        let service = MailServiceFixture()
        service.reviews["library-two"] = .fixture(reviewID: "review-library-two")
        service.reviews["library-three"] = .fixture(reviewID: "review-library-three")
        service.throwingCleanupGrants = ["library-two"]
        let vm = MailAttachmentsViewModel(service: service)
        await vm.startScan(scopes: [library, second, third])
        vm.selectAll()
        vm.requestClean()
        let confirmationID = try XCTUnwrap(vm.confirmation?.id)
        await vm.executeCleanup(scopes: [library, second, third], confirmationID: confirmationID)
        XCTAssertEqual(service.cleanups.map { $0.components(separatedBy: "|")[0] }, ["library", "library-two"])
        XCTAssertEqual(vm.summary?.filesDeleted, 1)
        XCTAssertEqual(vm.summary?.bytesReadyToReclaim, 10)
        XCTAssertFalse(vm.summary?.isSuccess == true)
        XCTAssertNil(vm.summary?.controlledOutcome?.failedFiles)
        XCTAssertNil(vm.summary?.controlledOutcome?.notAttemptedFiles)
    }

    func testStopAfterCompletedRootRetainsReceiptAndCountsLaterBatchNotAttempted() async throws {
        let second = MailScope(grantID: "library-two", kind: .library, canonicalRootPath: "/other/Library")
        let service = MailServiceFixture()
        service.reviews["library-two"] = .fixture(reviewID: "review-library-two")
        let vm = MailAttachmentsViewModel(service: service)
        service.onCleanup = { await vm.stop() }
        await vm.startScan(scopes: [library, second])
        vm.selectAll()
        vm.requestClean()
        let confirmationID = try XCTUnwrap(vm.confirmation?.id)
        await vm.executeCleanup(scopes: [library, second], confirmationID: confirmationID)
        XCTAssertEqual(service.cleanups.count, 1)
        XCTAssertEqual(vm.summary?.filesDeleted, 1)
        XCTAssertEqual(vm.summary?.controlledOutcome?.notAttemptedFiles, 1)
        XCTAssertTrue(vm.summary?.isCancelled == true)
    }
}

private final class MailServiceFixture: SelectedMailAccessService, @unchecked Sendable {
    var scans: [String] = []
    var cleanups: [String] = []
    var reviews: [String: FfiSelectedMailReview] = [:]
    var terminals: [String: FfiSystemJunkCleanupTerminal]
    var throwingCleanupGrants: Set<String> = []
    var onCleanup: (@Sendable () async -> Void)?
    var scanError: Error?
    var cleanupError: Error?
    var receiptErrors: [String] = []
    var failureReason: FfiSystemJunkCleanupFailureReason?

    init(terminals: [String: FfiSystemJunkCleanupTerminal] = [:]) { self.terminals = terminals }

    func scan(grantID: String, scope: FfiMailScanScope, minSizeMib: UInt64,
              callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSelectedMailReview {
        scans.append("\(grantID)|\(scope == .library ? "library" : "downloads")|\(minSizeMib)")
        if let scanError { throw scanError }
        return reviews[grantID] ?? .fixture(reviewID: "review-\(grantID)")
    }

    func cleanup(grantID: String, reviewID: String, candidateIDs: [String],
                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        cleanups.append("\(grantID)|\(reviewID)|\(candidateIDs.joined(separator: ","))")
        await onCleanup?()
        if let cleanupError { throw cleanupError }
        if throwingCleanupGrants.contains(grantID) { throw FileAccessError.unavailable }
        let terminal = terminals[grantID] ?? .completed
        let completed = terminal == .completed
        return FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(filesDeleted: completed ? UInt64(candidateIDs.count) : 0,
                plannedFiles: UInt64(candidateIDs.count), isDryRun: false, bytesFreed: 0,
                logicalBytesRemoved: 0, availableCapacityDelta: 0, availableCapacityMeasured: false,
                bytesReadyToReclaim: completed ? 10 * UInt64(candidateIDs.count) : 0,
                mode: .trash, errors: receiptErrors, durationSecs: 0.01),
            terminal: terminal,
            failedFiles: terminal == .recoveryRequired ? nil : (terminal == .partial ? 1 : 0),
            notAttemptedFiles: terminal == .recoveryRequired ? nil : (terminal == .cancelled ? UInt64(candidateIDs.count) : 0),
            failureReason: failureReason)
    }
}

private extension FfiSelectedMailReview {
    static func fixture(reviewID: String, sourceID: String = "mail-downloads",
                        locationRelativePath: String = "Mail Downloads",
                        itemParentPath: String = "Mail Downloads/A") -> Self {
        FfiSelectedMailReview(reviewId: reviewID,
            items: [FfiSelectedMailItem(candidateId: "same-candidate", displayName: "shared.pdf",
                locationLabel: itemParentPath, sourceId: sourceID, size: 10, modifiedAtUnix: 1_700_000_000)],
            totalSize: 10,
            coverage: FfiStorageCoverage(terminal: .completed, issueReasons: [], reviewedEntries: 1,
                unavailableEntries: 0, skippedEntries: 0),
            cleanupAvailable: true,
            locations: [FfiMailLocationStatus(sourceId: sourceID, relativePath: locationRelativePath, state: .scanned)])
    }
}
