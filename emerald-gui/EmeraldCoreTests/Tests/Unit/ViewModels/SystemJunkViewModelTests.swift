import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

@MainActor
final class SystemJunkViewModelTests: XCTestCase {
    func testProgressCleanupFreezesAndConsumesGrantBeforeTaskSetupAndMapsCancelledReceipt() async throws {
        let service = SystemJunkAccessServiceStub()
        service.review = Self.review()
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)
        _ = try await viewModel.performScan(grantID: "frozen-grant")
        let token = CancellationToken()
        let (_, first) = viewModel.performCleanWithProgress(["one", "two", "three"], cancelToken: token)
        let (_, rejected) = viewModel.performCleanWithProgress(["replay"], cancelToken: CancellationToken())
        _ = try await viewModel.performScan(grantID: "new-grant")
        let summary = try await first.value
        do {
            _ = try await rejected.value
            XCTFail("The consumed grant must not be reused by a queued task")
        } catch { XCTAssertEqual(error as? FileAccessError, .grantNotFound) }
        XCTAssertEqual(service.lastCleanupGrantID, "frozen-grant")
        XCTAssertEqual(service.lastCleanupCandidateIDs, ["one", "two", "three"])
        XCTAssertTrue(service.lastCleanupToken === token)
        XCTAssertEqual(summary.filesDeleted, 1)
        XCTAssertEqual(summary.controlledOutcome?.terminal, .cancelled)
        XCTAssertEqual(summary.controlledOutcome?.failedFiles, 0)
        XCTAssertEqual(summary.controlledOutcome?.notAttemptedFiles, 2)
        XCTAssertFalse(summary.isSuccess)
    }

    func testCleanupConsumesReviewAuthorityBeforeReuse() async throws {
        let service = SystemJunkAccessServiceStub()
        service.review = Self.review()
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)
        _ = try await viewModel.performScan(grantID: "one-shot-grant")
        _ = try await viewModel.performClean(["opaque-candidate"])
        do {
            _ = try await viewModel.performClean(["opaque-candidate"])
            XCTFail("A consumed review must require a fresh scan")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .grantNotFound)
        }
        XCTAssertEqual(service.cleanupInvocations, 1)
    }

    func testScanRequiresAnExplicitLibraryGrant() async {
        let service = SystemJunkAccessServiceStub()
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)

        do {
            _ = try await viewModel.performScan(grantID: nil)
            XCTFail("Expected missing grant to fail closed")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .grantNotFound)
        }
        XCTAssertEqual(service.scanInvocations, 0)
    }

    func testScanUsesSelectedGrantAndPreservesTypedCoverage() async throws {
        let service = SystemJunkAccessServiceStub()
        service.review = Self.review(
            terminal: .partial,
            issues: [.permissionDenied],
            unavailable: 3,
            skipped: 2
        )
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)

        let result = try await viewModel.performScan(grantID: "library-grant")

        XCTAssertEqual(service.scanInvocations, 1)
        XCTAssertEqual(service.lastScanGrantID, "library-grant")
        XCTAssertEqual(result.coverage.terminal, .partial)
        XCTAssertEqual(result.coverage.issueReasons, [.permissionDenied])
        XCTAssertEqual(result.coverage.unavailableEntries, 3)
        XCTAssertEqual(result.coverage.skippedEntries, 2)
    }

    func testProgressScanForwardsGrantAndCancellationToken() async throws {
        let service = SystemJunkAccessServiceStub()
        service.review = Self.review()
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)
        let token = CancellationToken()

        let (_, task) = viewModel.performScanWithProgress(
            grantID: "library-grant",
            cancelToken: token
        )
        let result = try await task.value

        XCTAssertEqual(result.items.count, 1)
        XCTAssertEqual(service.lastScanGrantID, "library-grant")
        XCTAssertTrue(service.lastCancelToken === token)
    }

    func testCleanupSubmitsOnlyOpaqueCandidateIDsAgainstTheScannedGrant() async throws {
        let service = SystemJunkAccessServiceStub()
        service.review = Self.review()
        service.cleanupResult = FfiCleanupResult(
            filesDeleted: 1,
            plannedFiles: 1,
            isDryRun: false,
            bytesFreed: 4_096,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 4_096,
            mode: .trash,
            errors: [],
            durationSecs: 0.1
        )
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)
        _ = try await viewModel.performScan(grantID: "library-grant")

        let summary = try await viewModel.performClean(["opaque-candidate"])

        XCTAssertEqual(service.lastCleanupGrantID, "library-grant")
        XCTAssertEqual(service.lastCleanupCandidateIDs, ["opaque-candidate"])
        XCTAssertEqual(service.lastCleanupOptions?.useTrash, true)
        XCTAssertEqual(service.lastCleanupOptions?.secureDelete, false)
        XCTAssertEqual(service.lastCleanupFeature, .systemJunkClean)
        XCTAssertEqual(summary.filesDeleted, 1)
        XCTAssertEqual(summary.mode, .trash)
        XCTAssertEqual(summary.logicalBytesRemoved, 0)
        XCTAssertEqual(summary.bytesReadyToReclaim, 4_096)
    }

    func testCancellationAtScanReturnCannotAuthorizeCleanup() async {
        let service = SystemJunkAccessServiceStub()
        service.review = Self.review()
        let token = CancellationToken()
        service.beforeReturningScan = { token.cancel() }
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)
        let (_, task) = viewModel.performScanWithProgress(grantID: "cancelled-grant", cancelToken: token)

        do {
            _ = try await task.value
            XCTFail("A completed response must not override a cancellation request")
        } catch {
            XCTAssertTrue(error is CancellationError)
        }
        do {
            _ = try await viewModel.performClean(["opaque-candidate"])
            XCTFail("Cancelled scan must not establish cleanup authority")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .grantNotFound)
        }
        XCTAssertEqual(service.cleanupInvocations, 0)
    }

    func testSystemJunkPolicyRequiresExplicitTrashSelection() {
        let viewModel = SystemJunkViewModel(selectedSystemJunk: SystemJunkAccessServiceStub())

        XCTAssertEqual(viewModel.cleanupActionTitle, "Move to Trash")
        XCTAssertFalse(viewModel.showsTrashSelector)
        XCTAssertEqual(viewModel.selectableCandidateIDs(in: Self.review()), [])
        XCTAssertEqual(
            viewModel.preflightConfiguration(accessState: .granted).safetyItems.map(\.id),
            ["scanOnly", "reviewFirst", "removal"]
        )
    }

    func testPartialTrashResultPreservesCountsRecoverableBytesAndErrors() async throws {
        let service = SystemJunkAccessServiceStub()
        service.review = Self.review()
        service.cleanupResult = FfiCleanupResult(
            filesDeleted: 1,
            plannedFiles: 2,
            isDryRun: false,
            bytesFreed: 4_096,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 4_096,
            mode: .trash,
            errors: ["A selected cache or log item could not be moved to Trash"],
            durationSecs: 0.1
        )
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)
        _ = try await viewModel.performScan(grantID: "library-grant")

        let summary = try await viewModel.performClean(["opaque-candidate"])

        XCTAssertEqual(summary.plannedFiles, 2)
        XCTAssertEqual(summary.filesDeleted, 1)
        XCTAssertEqual(summary.bytesReadyToReclaim, 4_096)
        XCTAssertEqual(summary.errors.count, 1)
        XCTAssertTrue(summary.isPartial)
    }

    func testProgressCleanupCarriesTypedInsufficientSpaceReceiptWithoutRetryOrAuthorityReuse() async throws {
        let service = SystemJunkAccessServiceStub()
        service.review = Self.review()
        service.progressCleanupResult = FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(
                filesDeleted: 1, plannedFiles: 3, isDryRun: false,
                bytesFreed: 0, logicalBytesRemoved: 0, availableCapacityDelta: 0,
                availableCapacityMeasured: false, bytesReadyToReclaim: 8, mode: .trash,
                errors: ["The disk is full"], durationSecs: 0.1
            ),
            terminal: .partial,
            failedFiles: 1,
            notAttemptedFiles: 1,
            failureReason: .insufficientSpace
        )
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)
        _ = try await viewModel.performScan(grantID: "library-grant")

        let (_, task) = viewModel.performCleanWithProgress(
            ["opaque-candidate"], cancelToken: CancellationToken()
        )
        let summary = try await task.value
        let invocationsAfterReceipt = service.progressCleanupInvocations
        do {
            let (_, replay) = viewModel.performCleanWithProgress(
                ["opaque-candidate"], cancelToken: CancellationToken()
            )
            _ = try await replay.value
            XCTFail("Cleanup must require a fresh reviewed grant after the receipt")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .grantNotFound)
        }

        XCTAssertEqual(summary.filesDeleted, 1)
        XCTAssertEqual(summary.bytesReadyToReclaim, 8)
        XCTAssertEqual(summary.controlledOutcome?.failedFiles, 1)
        XCTAssertEqual(summary.controlledOutcome?.notAttemptedFiles, 1)
        XCTAssertEqual(summary.controlledOutcome?.failureReason, .insufficientSpace)
        XCTAssertEqual(
            summary.followUpGuidance,
            "Some items could not be moved to Trash because the disk is full. Free up space, then scan again."
        )
        XCTAssertEqual(invocationsAfterReceipt, 1)
        XCTAssertEqual(service.progressCleanupInvocations, 1)
    }

    func testCleanupWithoutACompletedGrantBoundScanFailsClosed() async {
        let service = SystemJunkAccessServiceStub()
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)

        do {
            _ = try await viewModel.performClean(["opaque-candidate"])
            XCTFail("Expected cleanup without scan authority to fail")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .grantNotFound)
        }
        XCTAssertEqual(service.cleanupInvocations, 0)
    }

    func testPreflightNamesOnlyUserCachesLogsAndLibraryAccess() {
        let viewModel = SystemJunkViewModel(selectedSystemJunk: SystemJunkAccessServiceStub())

        let preflight = viewModel.preflightConfiguration(accessState: .granted)

        XCTAssertEqual(
            preflight.scopeItems.map(\.id),
            ["userCaches", "userLogs", "libraryAccess"]
        )
        let copy = preflight.scopeItems
            .flatMap { [$0.title, $0.detail] }
            .joined(separator: " ")
            .lowercased()
        for forbidden in ["system", "shared", "developer", "update", "trash"] {
            XCTAssertFalse(copy.contains(forbidden), "scope must not claim \(forbidden)")
        }
        XCTAssertTrue(copy.contains("library"))
    }

    func testPreflightKeepsDeniedAndStaleAccessDistinct() {
        let viewModel = SystemJunkViewModel(selectedSystemJunk: SystemJunkAccessServiceStub())

        let denied = viewModel.preflightConfiguration(accessState: .denied)
        let stale = viewModel.preflightConfiguration(accessState: .staleBookmark)

        XCTAssertNotEqual(denied.scopeItems.last?.detail, stale.scopeItems.last?.detail)
        XCTAssertTrue(
            denied.scopeItems.last?.detail.localizedCaseInsensitiveContains("denied") == true
        )
        XCTAssertTrue(
            stale.scopeItems.last?.detail.localizedCaseInsensitiveContains("again") == true
        )
    }

    func testCancelledReviewIsNotCleanupActionable() {
        let service = SystemJunkAccessServiceStub()
        service.review = Self.review(terminal: .cancelled, cleanupAvailable: false)
        let viewModel = SystemJunkViewModel(selectedSystemJunk: service)

        XCTAssertEqual(viewModel.selectableCandidateIDs(in: service.review), [])
    }

    #if DEBUG
    func testInsufficientSpaceScenarioCannotActivateFixtureAndOnlyChangesActivatedReceiptReason() async throws {
        let standalone = SystemJunkViewModel.makeUITestFixture(
            arguments: ["EmeraldCore", "-uiTestCleanupInsufficientSpace"],
            fixtureEnabled: false
        )
        let defaultFixture = try XCTUnwrap(SystemJunkViewModel.makeUITestFixture(
            arguments: ["EmeraldCore"],
            fixtureEnabled: true
        ))
        let spaceFixture = try XCTUnwrap(SystemJunkViewModel.makeUITestFixture(
            arguments: ["EmeraldCore", "-uiTestCleanupInsufficientSpace"],
            fixtureEnabled: true
        ))
        let (_, defaultTracker) = ProgressTracker.makeStream()
        let (_, spaceTracker) = ProgressTracker.makeStream()
        let (_, deleteTracker) = ProgressTracker.makeStream()
        let candidateIDs = [
            "fixture-system-junk-candidate-1",
            "fixture-system-junk-candidate-2",
        ]

        // A full Trash is a reason only for items moved to the Trash ("Check first").
        let defaultReceipt = try await defaultFixture.cleanupWithProgress(
            grantID: "fixture-grant",
            candidateIDs: [],
            trashCandidateIDs: candidateIDs,
            callback: defaultTracker,
            cancelToken: CancellationToken()
        )
        let spaceReceipt = try await spaceFixture.cleanupWithProgress(
            grantID: "fixture-grant",
            candidateIDs: [],
            trashCandidateIDs: candidateIDs,
            callback: spaceTracker,
            cancelToken: CancellationToken()
        )
        let deleteReceipt = try await spaceFixture.cleanupWithProgress(
            grantID: "fixture-grant",
            candidateIDs: candidateIDs,
            trashCandidateIDs: [],
            callback: deleteTracker,
            cancelToken: CancellationToken()
        )

        XCTAssertNil(standalone)
        XCTAssertNil(defaultReceipt.failureReason)
        XCTAssertEqual(spaceReceipt.failureReason, .insufficientSpace)
        XCTAssertNil(deleteReceipt.failureReason, "deleting at once never runs out of Trash space")
        XCTAssertEqual(spaceReceipt.summary.filesDeleted, defaultReceipt.summary.filesDeleted)
        XCTAssertEqual(spaceReceipt.failedFiles, defaultReceipt.failedFiles)
        XCTAssertEqual(spaceReceipt.notAttemptedFiles, defaultReceipt.notAttemptedFiles)
    }
    #endif

    private static func review(
        terminal: FfiScanTerminal = .completed,
        issues: [FfiScanIssueReason] = [],
        unavailable: UInt64 = 0,
        skipped: UInt64 = 0,
        cleanupAvailable: Bool = true
    ) -> FfiSystemJunkReview {
        FfiSystemJunkReview(
            items: [
                FfiSystemJunkItem(
                    candidateId: "opaque-candidate",
                    displayName: "app.log",
                    locationLabel: "Logs",
                    size: 4_096,
                    category: .userLog,
                    defaultSelected: false
                )
            ],
            totalSize: 4_096,
            coverage: FfiStorageCoverage(
                terminal: terminal,
                issueReasons: issues,
                reviewedEntries: 10,
                unavailableEntries: unavailable,
                skippedEntries: skipped
            ),
            cleanupAvailable: cleanupAvailable
        )
    }
}

private final class SystemJunkAccessServiceStub: @unchecked Sendable, SelectedSystemJunkAccessService {
    var lastCleanupToken: CancellationToken?
    var lastCleanupTrashCandidateIDs: [String]?
    func cleanupWithProgress(
        grantID: String, candidateIDs: [String], trashCandidateIDs: [String], callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkCleanupResult {
        progressCleanupInvocations += 1
        lastCleanupGrantID = grantID
        lastCleanupCandidateIDs = candidateIDs
        lastCleanupTrashCandidateIDs = trashCandidateIDs
        lastCleanupToken = cancelToken
        return progressCleanupResult
    }

    var beforeReturningScan: (() -> Void)?
    var scanInvocations = 0
    var cleanupInvocations = 0
    var progressCleanupInvocations = 0
    var lastScanGrantID: String?
    var lastCancelToken: CancellationToken?
    var lastCleanupGrantID: String?
    var lastCleanupCandidateIDs: [String] = []
    var lastCleanupOptions: FfiCleanupOptions?
    var lastCleanupFeature: FfiFeature?
    var review = FfiSystemJunkReview(
        items: [],
        totalSize: 0,
        coverage: FfiStorageCoverage(
            terminal: .completed,
            issueReasons: [],
            reviewedEntries: 0,
            unavailableEntries: 0,
            skippedEntries: 0
        ),
        cleanupAvailable: false
    )
    var cleanupResult = FfiCleanupResult(
        filesDeleted: 0,
        plannedFiles: 0,
        isDryRun: false,
        bytesFreed: 0,
        logicalBytesRemoved: 0,
        availableCapacityDelta: 0,
        availableCapacityMeasured: false,
        bytesReadyToReclaim: 0,
        mode: .trash,
        errors: [],
        durationSecs: 0
    )
    var progressCleanupResult = FfiSystemJunkCleanupResult(
        summary: FfiCleanupResult(
            filesDeleted: 1, plannedFiles: 3, isDryRun: false,
            bytesFreed: 0, logicalBytesRemoved: 0, availableCapacityDelta: 0,
            availableCapacityMeasured: false, bytesReadyToReclaim: 8, mode: .trash,
            errors: [], durationSecs: 1
        ),
        terminal: .cancelled,
        failedFiles: 0,
        notAttemptedFiles: 2,
        failureReason: nil
    )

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
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkReview {
        scanInvocations += 1
        lastScanGrantID = grantID
        lastCancelToken = cancelToken
        beforeReturningScan?()
        return review
    }

    func cleanup(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult {
        cleanupInvocations += 1
        lastCleanupGrantID = grantID
        lastCleanupCandidateIDs = candidateIDs
        lastCleanupOptions = options
        lastCleanupFeature = feature
        return cleanupResult
    }
}

/// App Caches: Purge's explanations and tier list (MIT, commit 7ef6695) applied to the
/// System Junk review, grouped by the folder that owns each item.
final class AppCacheGroupingTests: XCTestCase {
    private func item(_ name: String, owner: String, size: UInt64 = 10,
                      category: FfiSystemJunkCategory = .userCache, files: UInt64 = 1,
                      kept: UInt64 = 0) -> FfiSystemJunkItem {
        let root = category == .userCache ? "Caches" : "Logs"
        return FfiSystemJunkItem(candidateId: owner + "/" + name, displayName: name, locationLabel: root, size: size,
                                 category: category, defaultSelected: false, ownerFolder: owner,
                                 relativeLocation: owner.isEmpty ? root : root + "/" + owner,
                                 fileCount: files, keptCount: kept)
    }

    /// Purge's `Explanations` table: the English text is the key and the fallback.
    func testExplanationsShowInTheUserLanguageAndFallBackToPurgesEnglish() throws {
        func lproj(_ locale: String) throws -> Bundle {
            try XCTUnwrap(Bundle(url: try XCTUnwrap(Bundle.main.url(forResource: locale, withExtension: "lproj"))))
        }
        let firefox = try XCTUnwrap(AppCacheCatalog.record(forFolder: "firefox"))
        let korean = AppCacheCatalog.localized(firefox.explanation, in: try lproj("ko"))
        XCTAssertNotEqual(korean, firefox.explanation)
        XCTAssertTrue(korean.contains("Firefox"), korean)
        XCTAssertEqual(AppCacheCatalog.localized(firefox.displayName, in: try lproj("ja")), "Firefox ブラウザ")
        // Not yet translated outside Simplified Chinese: Purge's English stays.
        let adobe = try XCTUnwrap(AppCacheCatalog.record(forFolder: "adobe-media-cache-files"))
        XCTAssertEqual(AppCacheCatalog.localized(adobe.explanation, in: try lproj("ko")), adobe.explanation)
        XCTAssertNotEqual(AppCacheCatalog.localized(adobe.explanation, in: try lproj("zh-Hans")), adobe.explanation)
        XCTAssertEqual(AppCacheCatalog.localized(firefox.explanation, in: try lproj("en")), firefox.explanation)
    }

    func testPurgeExplanationsMatchByBundleIDAliasOrKeyIgnoringCase() {
        XCTAssertGreaterThan(AppCacheCatalog.recordCount, 250)
        XCTAssertEqual(AppCacheCatalog.record(forFolder: "COM.SPOTIFY.CLIENT")?.displayName, "Spotify")
        XCTAssertEqual(AppCacheCatalog.record(forFolder: "com.apple.mail")?.tag, "medium")
        XCTAssertNil(AppCacheCatalog.record(forFolder: "com.example.never-listed"))
    }

    func testItemsAreGroupedByOwningFolderAndClassifiedLikePurge() {
        let items = [
            item("a.cache", owner: "com.spotify.client", size: 30),
            item("b.cache", owner: "com.spotify.client", size: 20),
            item("x.bin", owner: "com.example.never-listed"),
            item("loose.cache", owner: ""),
            item("shipit.zip", owner: "com.raycast.macos"),
            item("sync.db", owner: "com.dropbox.client2"),
            item("run.log", owner: "com.example.App", category: .userLog),
        ]
        let groups = AppCacheGrouping.groups(items: items) { owner in
            switch owner {
            case "com.spotify.client": AppCacheGrouping.AppInfo(name: "Spotify", isRunning: false)
            case "com.raycast.macos": AppCacheGrouping.AppInfo(name: "Raycast", isRunning: true)
            default: nil
            }
        }
        func group(_ owner: String, _ category: FfiSystemJunkCategory = .userCache) -> AppCacheGroup? {
            groups.first { $0.owner == owner && $0.category == category }
        }
        let spotify = group("com.spotify.client")
        XCTAssertEqual(spotify?.items.count, 2)
        XCTAssertEqual(spotify?.totalSize, 50)
        XCTAssertEqual(spotify?.displayName, "Spotify")
        XCTAssertEqual(spotify?.safety, .safe)
        XCTAssertEqual(spotify?.identified, true)
        XCTAssertNotNil(spotify?.explanation)

        XCTAssertEqual(group("com.example.never-listed")?.safety, .checkFirst, "unidentified is never Safe")
        XCTAssertEqual(group("com.example.never-listed")?.identified, false)
        XCTAssertEqual(group("")?.safety, .checkFirst, "files directly in Caches are not tied to one app")
        XCTAssertEqual(group("com.dropbox.client2")?.safety, .checkFirst, "Purge's Check First tier")
        let raycast = group("com.raycast.macos")
        XCTAssertEqual(raycast?.safety, .checkFirst, "a running app is held at Check first")
        XCTAssertEqual(raycast?.isRunning, true)
        XCTAssertEqual(group("com.example.App", .userLog)?.safety, .safe)
        XCTAssertEqual(groups.first?.owner, "com.spotify.client", "largest first")
    }

    /// The engine cleans a whole app folder: a group counts every file in it and what stays.
    func testAGroupCountsEveryFileItCleansAndWhatStays() {
        let groups = AppCacheGrouping.groups(items: [
            item("com.spotify.client", owner: "com.spotify.client", size: 2_048, files: 2_501, kept: 2),
            item("run.log", owner: "com.spotify.client", category: .userLog, files: 3),
        ]) { _ in nil }
        let cache = groups.first { $0.owner == "com.spotify.client" && $0.category == .userCache }
        XCTAssertEqual(cache?.fileCount, 2_501)
        XCTAssertEqual(cache?.keptCount, 2)
        XCTAssertEqual(cache?.totalSize, 2_048)
        let logs = groups.first { $0.category == .userLog }
        XCTAssertEqual(logs?.fileCount, 3)
        XCTAssertEqual(logs?.keptCount, 0)
    }

    /// "Check first" groups (unknown, running, Purge's Check First) go to the Trash; the rest are
    /// deleted at once.
    /// A folder named after its app, not its bundle ID ("Google" is Chrome's), is matched through
    /// the catalog's bundle IDs: a running browser's cache is Check first, its name unchanged.
    func testAFolderNamedAfterItsAppCountsAsRunningThroughTheCatalog() throws {
        let groups = AppCacheGrouping.groups(items: [
            item("Default", owner: "Google"),
            item("Profiles", owner: "Firefox"),
        ]) { id in
            switch id {
            case "com.google.Chrome": AppCacheGrouping.AppInfo(name: "Google Chrome", isRunning: true)
            case "org.mozilla.firefox": AppCacheGrouping.AppInfo(name: "Firefox", isRunning: false)
            default: nil
            }
        }
        let google = try XCTUnwrap(groups.first { $0.owner == "Google" })
        XCTAssertTrue(google.isRunning)
        XCTAssertEqual(google.safety, .checkFirst)
        let chrome = try XCTUnwrap(AppCacheCatalog.record(forFolder: "Google"))
        XCTAssertEqual(google.displayName, AppCacheCatalog.localized(chrome.displayName))
        let firefox = try XCTUnwrap(groups.first { $0.owner == "Firefox" })
        XCTAssertFalse(firefox.isRunning)
        XCTAssertEqual(firefox.safety, .safe)
    }

    func testCheckFirstGroupsAreTheOnesMovedToTheTrash() {
        let review = FfiSystemJunkReview(items: [
            item("com.spotify.client", owner: "com.spotify.client"),
            item("com.example.never-listed", owner: "com.example.never-listed"),
            item("com.raycast.macos", owner: "com.raycast.macos"),
            item("Logs", owner: "", category: .userLog),
        ], totalSize: 40, coverage: FfiStorageCoverage(terminal: .completed, issueReasons: [],
            reviewedEntries: 4, unavailableEntries: 0, skippedEntries: 0), cleanupAvailable: true)
        let trash = SystemJunkViewModel.checkFirstIDs(in: review) { owner in
            owner == "com.raycast.macos" ? AppCacheGrouping.AppInfo(name: "Raycast", isRunning: true) : nil
        }
        XCTAssertEqual(trash, ["com.example.never-listed/com.example.never-listed",
                               "com.raycast.macos/com.raycast.macos"])
    }

    func testSearchAndSafetyFilterFindAppsBundleIDsAndFileNames() {
        let groups = AppCacheGrouping.groups(items: [
            item("a.cache", owner: "com.spotify.client"),
            item("x.bin", owner: "com.example.never-listed"),
        ]) { _ in nil }
        XCTAssertEqual(AppCacheGrouping.visible(groups, query: "spot", filter: .all, sortByName: false).map(\.owner),
                       ["com.spotify.client"])
        XCTAssertEqual(AppCacheGrouping.visible(groups, query: "x.bin", filter: .all, sortByName: false).map(\.owner),
                       ["com.example.never-listed"])
        XCTAssertEqual(AppCacheGrouping.visible(groups, query: "", filter: .checkFirst, sortByName: false).map(\.owner),
                       ["com.example.never-listed"])
        XCTAssertEqual(AppCacheGrouping.visible(groups, query: "", filter: .all, sortByName: true).map(\.displayName),
                       ["com.example.never-listed", "Spotify"])
    }
}
