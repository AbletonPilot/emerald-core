import Foundation
import EmeraldRustFFI
import XCTest
@testable import EmeraldCore

@MainActor
final class StorageItemActionTests: XCTestCase {
    private let grantID = String(repeating: "aa", count: 24)
    private let authorityID = String(repeating: "bb", count: 24)
    private let reviewID = String(repeating: "cc", count: 24)
    private let nodeID = String(repeating: "dd", count: 24)
    private let exclusionID = String(repeating: "ee", count: 24)
    private let candidateIDs = [
        String(repeating: "11", count: 24),
        String(repeating: "22", count: 24),
    ]

    func testFinderDispatchSchedulesValidatedURLAfterReturning() async {
        let presenter = RecordingStorageItemPresenter()
        let adapter = NativeSelectedStorageItemActionAdapter(presenter: presenter)

        XCTAssertTrue(
            adapter.dispatch(
                action: .revealInFinder,
                validatedPath: "/fixture/Selected/report.pdf"
            )
        )
        XCTAssertTrue(presenter.invocations.isEmpty)

        await presenter.waitForInvocation()

        XCTAssertEqual(presenter.invocations.count, 1)
        XCTAssertEqual(presenter.invocations.first?.action, .revealInFinder)
        XCTAssertEqual(presenter.invocations.first?.safeLabel, "report.pdf")
    }

    func testQuickLookRejectsDirectoryWithoutPresenting() async throws {
        let presenter = RecordingStorageItemPresenter()
        let adapter = NativeSelectedStorageItemActionAdapter(presenter: presenter)
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(
            at: directory,
            withIntermediateDirectories: false
        )
        defer { try? FileManager.default.removeItem(at: directory) }

        XCTAssertFalse(
            adapter.dispatch(action: .quickLook, validatedPath: directory.path)
        )
        await Task.yield()

        XCTAssertTrue(presenter.invocations.isEmpty)
    }

    func testActionAdapterDoesNotRetainURLAfterDispatch() async {
        let presenter = RecordingStorageItemPresenter()
        let adapter = NativeSelectedStorageItemActionAdapter(presenter: presenter)

        XCTAssertTrue(
            adapter.dispatch(
                action: .revealInFinder,
                validatedPath: "/fixture/Selected/report.pdf"
            )
        )
        await presenter.waitForInvocation()

        XCTAssertNil(adapter.retainedValidatedPath)
        XCTAssertEqual(presenter.invocations.first?.safeLabel, "report.pdf")
    }

    func testFinderDispatchKeepsInvocationScopeUntilNativeCallReturns() async {
        let events = StorageActionEventRecorder()
        let presenter = RecordingStorageItemPresenter(events: events)
        let engine = MockEmeraldEngine.storageFixture()
        engine.storageItemActionValidatedPath = "/fixture/Selected/report.pdf"
        let service = makeLiveService(engine: engine, presenter: presenter, events: events)

        let result = await service.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID,
            action: .revealInFinder
        )
        await presenter.waitForInvocation()

        XCTAssertEqual(result.terminal, .dispatched)
        assertNativeDispatchEvents(events.values, nativeEvent: "finder")
    }

    func testNoCallbackReleasesInvocationScopeExactlyOnce() async {
        let events = StorageActionEventRecorder()
        let presenter = RecordingStorageItemPresenter(events: events)
        let engine = MockEmeraldEngine.storageFixture()
        let service = makeLiveService(engine: engine, presenter: presenter, events: events)

        _ = await service.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID,
            action: .revealInFinder
        )
        await Task.yield()

        XCTAssertTrue(presenter.invocations.isEmpty)
        XCTAssertEqual(events.values, ["start", "register", "revoke", "stop"])
    }

    func testRejectedCallbackReleasesInvocationScopeExactlyOnce() async {
        let events = StorageActionEventRecorder()
        let presenter = RecordingStorageItemPresenter(events: events)
        let engine = MockEmeraldEngine.storageFixture()
        engine.storageItemActionValidatedPath = "relative/untrusted-path"
        let service = makeLiveService(engine: engine, presenter: presenter, events: events)

        _ = await service.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID,
            action: .revealInFinder
        )
        await Task.yield()

        XCTAssertTrue(presenter.invocations.isEmpty)
        XCTAssertEqual(events.values, ["start", "register", "revoke", "stop"])
    }

    func testRepeatedGeneratedCallbackRejectsSecondDispatchAndStopsScopeOnce() async {
        let events = StorageActionEventRecorder()
        let presenter = RecordingStorageItemPresenter(events: events)
        let engine = MockEmeraldEngine.storageFixture()
        engine.storageItemActionValidatedPath = "/fixture/Selected/report.pdf"
        engine.storageItemActionCallbackDispatchCount = 2
        let resourceAccess = StorageActionResourceAccess(events: events)
        let service = LiveSelectedStorageAccessService(
            store: StorageActionAccessStore(
                grantID: grantID,
                selectedURL: URL(fileURLWithPath: "/fixture/Selected", isDirectory: true)
            ),
            resourceAccess: resourceAccess,
            registrar: StorageActionRegistrar(authorityID: authorityID, events: events),
            engine: engine,
            actionAdapter: NativeSelectedStorageItemActionAdapter(presenter: presenter)
        )

        let result = await service.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID,
            action: .revealInFinder
        )
        await presenter.waitForInvocation()
        await Task.yield()

        XCTAssertEqual(result.terminal, .dispatched)
        XCTAssertEqual(engine.storageItemActionInvocations, 1)
        XCTAssertEqual(engine.storageItemActionCallbackResults, [true, false])
        XCTAssertEqual(presenter.invocations.count, 1)
        XCTAssertEqual(resourceAccess.startCount, 1)
        XCTAssertEqual(resourceAccess.stopCount, 1)
        assertNativeDispatchEvents(events.values, nativeEvent: "finder")
    }

    func testQuickLookKeepsInvocationScopeUntilClose() async throws {
        let events = StorageActionEventRecorder()
        let presenter = RecordingStorageItemPresenter(events: events)
        let engine = MockEmeraldEngine.storageFixture()
        let selected = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: selected, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: selected) }
        let preview = selected.appendingPathComponent("preview.pdf")
        try Data("preview".utf8).write(to: preview)
        engine.storageItemActionValidatedPath = preview.path
        let service = makeLiveService(
            engine: engine,
            presenter: presenter,
            events: events,
            selectedURL: selected
        )

        _ = await service.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID,
            action: .quickLook
        )
        await presenter.waitForInvocation()

        assertNativeDispatchEvents(
            events.values,
            nativeEvent: "quick-look",
            expectsStop: false
        )
        presenter.closeQuickLook()
        assertNativeDispatchEvents(events.values, nativeEvent: "quick-look")
    }

    func testQuickLookFailureReleasesInvocationScope() async throws {
        let events = StorageActionEventRecorder()
        let presenter = RecordingStorageItemPresenter(events: events, acceptsQuickLook: false)
        let engine = MockEmeraldEngine.storageFixture()
        let preview = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString)
        try Data("preview".utf8).write(to: preview)
        defer { try? FileManager.default.removeItem(at: preview) }
        engine.storageItemActionValidatedPath = preview.path
        let service = makeLiveService(engine: engine, presenter: presenter, events: events)

        _ = await service.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID,
            action: .quickLook
        )
        await presenter.waitForInvocation()

        assertNativeDispatchEvents(events.values, nativeEvent: "quick-look")
    }

    func testQuickLookReplacementReleasesOnlyPreviousInvocationScope() async throws {
        let events = StorageActionEventRecorder()
        let presenter = RecordingStorageItemPresenter(events: events)
        let engine = MockEmeraldEngine.storageFixture()
        let preview = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString)
        try Data("preview".utf8).write(to: preview)
        defer { try? FileManager.default.removeItem(at: preview) }
        engine.storageItemActionValidatedPath = preview.path
        let service = makeLiveService(engine: engine, presenter: presenter, events: events)

        _ = await service.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID,
            action: .quickLook
        )
        await presenter.waitForInvocation(count: 1)
        _ = await service.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID,
            action: .quickLook
        )
        await presenter.waitForInvocation(count: 2)

        XCTAssertEqual(events.values.filter { $0 == "stop" }.count, 1)
        presenter.closeQuickLook()
        XCTAssertEqual(events.values.filter { $0 == "stop" }.count, 2)
    }

    func testConcurrentActionsOwnIndependentInvocationScopes() async {
        let presenter = RecordingStorageItemPresenter()
        let adapter = NativeSelectedStorageItemActionAdapter(presenter: presenter)
        let engineA = MockEmeraldEngine.storageFixture()
        let engineB = MockEmeraldEngine.storageFixture()
        engineA.storageItemActionValidatedPath = "/fixture/A/report-a.pdf"
        engineB.storageItemActionValidatedPath = "/fixture/B/report-b.pdf"
        let accessA = StorageActionResourceAccess()
        let accessB = StorageActionResourceAccess()
        let serviceA = LiveSelectedStorageAccessService(
            store: StorageActionAccessStore(
                grantID: grantID,
                selectedURL: URL(fileURLWithPath: "/fixture/A", isDirectory: true)
            ),
            resourceAccess: accessA,
            registrar: StorageActionRegistrar(authorityID: authorityID),
            engine: engineA,
            actionAdapter: adapter
        )
        let serviceB = LiveSelectedStorageAccessService(
            store: StorageActionAccessStore(
                grantID: grantID,
                selectedURL: URL(fileURLWithPath: "/fixture/B", isDirectory: true)
            ),
            resourceAccess: accessB,
            registrar: StorageActionRegistrar(authorityID: authorityID),
            engine: engineB,
            actionAdapter: adapter
        )

        async let resultA = serviceA.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID,
            action: .revealInFinder
        )
        async let resultB = serviceB.dispatchItemAction(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID,
            action: .revealInFinder
        )
        _ = await (resultA, resultB)
        await presenter.waitForInvocation(count: 2)

        XCTAssertEqual(accessA.startCount, 1)
        XCTAssertEqual(accessA.stopCount, 1)
        XCTAssertEqual(accessB.startCount, 1)
        XCTAssertEqual(accessB.stopCount, 1)
        XCTAssertEqual(Set(presenter.invocations.map(\.safeLabel)), ["report-a.pdf", "report-b.pdf"])
    }

    func testExclusionsAndCleanupSubmitOpaqueIDsOnly() async throws {
        let engine = MockEmeraldEngine.storageFixture()
        let store = StorageActionAccessStore(
            grantID: grantID,
            selectedURL: URL(fileURLWithPath: "/fixture/Selected", isDirectory: true)
        )
        let resourceAccess = StorageActionResourceAccess()
        let registrar = StorageActionRegistrar(authorityID: authorityID)
        let service = LiveSelectedStorageAccessService(
            store: store,
            resourceAccess: resourceAccess,
            registrar: registrar,
            engine: engine,
            actionAdapter: NativeSelectedStorageItemActionAdapter(
                presenter: RecordingStorageItemPresenter()
            )
        )

        engine.storageExclusionResult = FfiStorageExclusion(
            exclusionId: exclusionID,
            safeLabel: "Report.pdf"
        )
        engine.storageExclusionsResult = [engine.storageExclusionResult]
        engine.storageCleanupResult = FfiStorageCleanupResult(
            items: [],
            filesMoved: 0,
            bytesMoved: 0,
            terminal: .completed
        )

        let exclusion = try await service.excludeItem(
            grantID: grantID,
            reviewID: reviewID,
            nodeID: nodeID
        )
        let exclusions = try await service.listExclusions(grantID: grantID)
        let revoked = await service.revokeExclusion(exclusionID: exclusionID)
        _ = try await service.cleanupSpaceLens(
            grantID: grantID,
            reviewID: reviewID,
            candidateIDs: candidateIDs
        )

        XCTAssertEqual(exclusion.exclusionId, exclusionID)
        XCTAssertEqual(exclusions.map(\.exclusionId), [exclusionID])
        XCTAssertTrue(revoked)
        XCTAssertEqual(engine.storageExcludeLastAuthorityID, authorityID)
        XCTAssertEqual(engine.storageExcludeLastReviewID, reviewID)
        XCTAssertEqual(engine.storageExcludeLastNodeID, nodeID)
        XCTAssertEqual(engine.storageExclusionsLastAuthorityID, authorityID)
        XCTAssertEqual(engine.storageRevokeLastExclusionID, exclusionID)
        XCTAssertEqual(engine.storageCleanupLastAuthorityID, authorityID)
        XCTAssertEqual(engine.storageCleanupLastReviewID, reviewID)
        XCTAssertEqual(engine.storageCleanupLastCandidateIDs, candidateIDs)
        XCTAssertEqual(engine.storageCleanupLastOptions?.useTrash, true)
        XCTAssertEqual(engine.storageCleanupLastOptions?.secureDelete, false)
        XCTAssertEqual(engine.storageCleanupLastOptions?.force, false)
        XCTAssertEqual(engine.storageCleanupLastOptions?.dryRun, false)
        XCTAssertEqual(resourceAccess.startCount, 3)
        XCTAssertEqual(resourceAccess.stopCount, 3)
    }

    func testQuickLookDoesNotChangeSelection() async {
        let engine = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: engine, selectedStorage: engine)
        await vm.startScan(grantID: grantID)
        let entry = try! XCTUnwrap(vm.currentEntries.first)
        vm.toggleSelection(entry.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        let frozenReview = vm.reviewPresentation

        await vm.performItemAction(nodeID: entry.nodeId, action: .quickLook)

        XCTAssertEqual(engine.storageItemActionInvocations, 1)
        XCTAssertEqual(engine.storageItemActionLastAuthorityID, grantID)
        XCTAssertEqual(engine.storageItemActionLastReviewID, reviewIDForFixture)
        XCTAssertEqual(engine.storageItemActionLastNodeID, entry.nodeId)
        XCTAssertEqual(engine.storageItemActionLastAction, .quickLook)
        XCTAssertEqual(vm.selectedNodeIDs, [entry.nodeId])
        XCTAssertEqual(vm.reviewPresentation, frozenReview)
        XCTAssertEqual(vm.actionFeedback?.safeLabel, entry.displayName)
        XCTAssertEqual(vm.actionFeedback?.terminal, .dispatched)
        XCTAssertEqual(vm.actionFeedback?.reason, .notApplicable)
    }

    func testExcludeRemovesRowAndIncrementsSkippedCoverageOnRefresh() async {
        let engine = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: engine, selectedStorage: engine)
        await vm.startScan(grantID: grantID)
        let excluded = try! XCTUnwrap(vm.currentEntries.first)
        let retained = try! XCTUnwrap(vm.currentEntries.last)
        let exclusion = FfiStorageExclusion(exclusionId: exclusionID, safeLabel: excluded.displayName)
        engine.storageExclusionResult = exclusion
        engine.storageExclusionsResult = [exclusion]
        engine.enqueueAnalyzeDisk(result: .success(makeStorageResult(
            reviewID: String(repeating: "99", count: 24),
            entries: [retained],
            reviewedEntries: 1,
            skippedEntries: 1
        )))

        XCTAssertTrue(vm.requestExclusion(nodeID: excluded.nodeId))
        XCTAssertEqual(vm.exclusionConfirmation?.safeLabel, excluded.displayName)
        await vm.confirmExclusion()

        XCTAssertEqual(engine.storageExcludeInvocations, 1)
        XCTAssertEqual(engine.storageExcludeLastAuthorityID, grantID)
        XCTAssertEqual(engine.storageExcludeLastReviewID, reviewIDForFixture)
        XCTAssertEqual(engine.storageExcludeLastNodeID, excluded.nodeId)
        XCTAssertEqual(engine.analyzeDiskInvocations, 2)
        XCTAssertEqual(vm.currentEntries.map(\.nodeId), [retained.nodeId])
        XCTAssertEqual(vm.scanResult?.coverage.skippedEntries, 1)
        XCTAssertEqual(vm.exclusions, [exclusion])
    }

    func testConfirmedExclusionSurvivesAlertDismissalBeforeTaskRuns() async throws {
        let engine = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: engine, selectedStorage: engine)
        await vm.startScan(grantID: grantID)
        let excluded = try XCTUnwrap(vm.currentEntries.first)
        let retained = try XCTUnwrap(vm.currentEntries.last)
        let exclusion = FfiStorageExclusion(exclusionId: exclusionID, safeLabel: excluded.displayName)
        engine.storageExclusionResult = exclusion
        engine.storageExclusionsResult = [exclusion]
        engine.enqueueAnalyzeDisk(result: .success(makeStorageResult(
            reviewID: String(repeating: "98", count: 24), entries: [retained],
            reviewedEntries: 1, skippedEntries: 1
        )))
        vm.toggleSelection(retained.nodeId)
        XCTAssertTrue(vm.requestExclusion(nodeID: excluded.nodeId))

        // The button must freeze its authorized request synchronously. SwiftUI then
        // dismisses the alert before the asynchronous service call starts.
        let action = try XCTUnwrap(vm.beginConfirmedExclusion())
        vm.cancelExclusionConfirmation()
        await action.value

        XCTAssertEqual(engine.storageExcludeInvocations, 1)
        XCTAssertEqual(engine.storageExcludeLastNodeID, excluded.nodeId)
        XCTAssertEqual(vm.currentEntries.map(\.nodeId), [retained.nodeId])
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
        XCTAssertNil(vm.exclusionConfirmation)
        XCTAssertEqual(vm.exclusions, [exclusion])
    }

    func testCancelledExclusionCannotScheduleAnAction() async {
        let engine = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: engine, selectedStorage: engine)
        await vm.startScan(grantID: grantID)
        let entry = vm.currentEntries[0]
        vm.toggleSelection(entry.nodeId)
        XCTAssertTrue(vm.requestExclusion(nodeID: entry.nodeId))
        vm.cancelExclusionConfirmation()

        XCTAssertNil(vm.beginConfirmedExclusion())
        XCTAssertEqual(engine.storageExcludeInvocations, 0)
        XCTAssertEqual(vm.currentEntries.count, 2)
        XCTAssertEqual(vm.selectedNodeIDs, [entry.nodeId])
    }

    func testConfirmedExclusionCanOnlyBeScheduledOnce() async throws {
        let engine = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: engine, selectedStorage: engine)
        await vm.startScan(grantID: grantID)
        XCTAssertTrue(vm.requestExclusion(nodeID: vm.currentEntries[0].nodeId))

        let action = try XCTUnwrap(vm.beginConfirmedExclusion())
        XCTAssertNil(vm.beginConfirmedExclusion())
        await action.value

        XCTAssertEqual(engine.storageExcludeInvocations, 1)
        XCTAssertNil(vm.exclusionConfirmation)
    }

    func testConfirmedExclusionRejectsChangedGrantBeforeSubmission() async throws {
        let engine = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: engine, selectedStorage: engine)
        await vm.startScan(grantID: grantID)
        XCTAssertTrue(vm.requestExclusion(nodeID: vm.currentEntries[0].nodeId))
        let action = try XCTUnwrap(vm.beginConfirmedExclusion())

        await vm.startScan(grantID: "changed-grant")
        await action.value

        XCTAssertEqual(engine.storageExcludeInvocations, 0)
        XCTAssertNil(vm.exclusionFeedback)
        XCTAssertEqual(engine.analyzeDiskLastPath, "changed-grant")
    }

    func testActionFailurePreservesSelectionAndUsesOnlyTypedSafeFeedback() async {
        let engine = MockEmeraldEngine.storageFixture()
        engine.storageItemActionResult = FfiStorageItemActionResult(
            terminal: .rejected,
            reason: .identityChanged
        )
        let vm = SpaceLensViewModel(engine: engine, selectedStorage: engine)
        await vm.startScan(grantID: grantID)
        let entry = try! XCTUnwrap(vm.currentEntries.first)
        vm.toggleSelection(entry.nodeId)

        await vm.performItemAction(nodeID: entry.nodeId, action: .revealInFinder)

        XCTAssertEqual(vm.selectedNodeIDs, [entry.nodeId])
        XCTAssertEqual(vm.currentEntries.count, 2)
        XCTAssertEqual(vm.actionFeedback?.safeLabel, entry.displayName)
        XCTAssertEqual(vm.actionFeedback?.terminal, .rejected)
        XCTAssertEqual(vm.actionFeedback?.reason, .identityChanged)
    }

    func testRevokeFailureDoesNotRefreshOrMutateExclusions() async {
        let engine = MockEmeraldEngine.storageFixture()
        let exclusion = FfiStorageExclusion(exclusionId: exclusionID, safeLabel: "Report.pdf")
        engine.storageExclusionsResult = [exclusion]
        engine.storageRevokeResult = false
        let vm = SpaceLensViewModel(engine: engine, selectedStorage: engine)
        await vm.startScan(grantID: grantID)
        await vm.loadExclusions()
        let scansBeforeRevoke = engine.analyzeDiskInvocations

        await vm.revokeExclusion(exclusionID: exclusionID)

        XCTAssertEqual(engine.storageRevokeInvocations, 1)
        XCTAssertEqual(engine.storageRevokeLastExclusionID, exclusionID)
        XCTAssertEqual(engine.analyzeDiskInvocations, scansBeforeRevoke)
        XCTAssertEqual(vm.exclusions, [exclusion])
        XCTAssertEqual(vm.exclusionFeedback?.succeeded, false)
    }

    func testLateRevokeSuccessCannotRefreshAChangedLocation() async {
        let engine = MockEmeraldEngine.storageFixture()
        let exclusion = FfiStorageExclusion(exclusionId: exclusionID, safeLabel: "Report.pdf")
        engine.storageExclusionsResult = [exclusion]
        let vm = SpaceLensViewModel(engine: engine, selectedStorage: engine)
        await vm.startScan(grantID: grantID)
        await vm.loadExclusions()
        let controlledRevoke = engine.enqueueControlledStorageRevoke()
        let revoke = Task { @MainActor in await vm.revokeExclusion(exclusionID: exclusionID) }
        await waitForRevokeInvocations(engine, count: 1)
        engine.analyzeDiskResult = .success(makeStorageResult(
            reviewID: String(repeating: "cd", count: 24),
            entries: [],
            reviewedEntries: 0,
            skippedEntries: 0
        ))

        await vm.startScan(grantID: "grant-b")
        controlledRevoke.release()
        await revoke.value

        XCTAssertEqual(engine.analyzeDiskInvocations, 2)
        XCTAssertEqual(engine.analyzeDiskLastPath, "grant-b")
        XCTAssertTrue(vm.exclusions.isEmpty)
        XCTAssertNil(vm.exclusionFeedback)
    }

    func testSuccessfulRevokeRefreshesExactCurrentTruth() async {
        let engine = MockEmeraldEngine.storageFixture()
        let exclusion = FfiStorageExclusion(exclusionId: exclusionID, safeLabel: "Report.pdf")
        engine.storageExclusionsResult = [exclusion]
        let vm = SpaceLensViewModel(engine: engine, selectedStorage: engine)
        await vm.startScan(grantID: grantID)
        await vm.loadExclusions()
        let controlledRefresh = engine.enqueueControlledAnalyzeDisk()

        let revoke = Task { @MainActor in await vm.revokeExclusion(exclusionID: exclusionID) }
        await waitForAnalyzeInvocations(engine, count: 2)
        XCTAssertEqual(vm.exclusions, [exclusion], "No optimistic exclusion-list mutation before refreshed truth")
        engine.storageExclusionsResult = []
        controlledRefresh.complete(with: makeStorageResult(
            reviewID: String(repeating: "ab", count: 24),
            entries: vm.currentEntries,
            reviewedEntries: 2,
            skippedEntries: 0
        ))
        await revoke.value

        XCTAssertEqual(engine.storageRevokeInvocations, 1)
        XCTAssertEqual(engine.storageRevokeLastExclusionID, exclusionID)
        XCTAssertEqual(engine.analyzeDiskLastPath, grantID)
        XCTAssertEqual(vm.scanResult?.coverage.skippedEntries, 0)
        XCTAssertTrue(vm.exclusions.isEmpty)
    }

    private var reviewIDForFixture: String { String(repeating: "11", count: 24) }

    private func makeLiveService(
        engine: MockEmeraldEngine,
        presenter: RecordingStorageItemPresenter,
        events: StorageActionEventRecorder,
        selectedURL: URL = URL(fileURLWithPath: "/fixture/Selected", isDirectory: true)
    ) -> LiveSelectedStorageAccessService {
        LiveSelectedStorageAccessService(
            store: StorageActionAccessStore(
                grantID: grantID,
                selectedURL: selectedURL
            ),
            resourceAccess: StorageActionResourceAccess(events: events),
            registrar: StorageActionRegistrar(authorityID: authorityID, events: events),
            engine: engine,
            actionAdapter: NativeSelectedStorageItemActionAdapter(presenter: presenter)
        )
    }

    private func makeStorageResult(
        reviewID: String,
        entries: [FfiDiskUsageEntry],
        reviewedEntries: UInt64,
        skippedEntries: UInt64
    ) -> FfiDiskAnalysisResult {
        FfiDiskAnalysisResult(
            currentNodeId: String(repeating: "44", count: 24),
            currentLabel: "Selected Folder",
            reviewId: reviewID,
            entries: entries,
            totalSize: entries.reduce(0) { $0 + $1.size },
            totalFiles: entries.reduce(0) { $0 + $1.fileCount },
            totalFolders: entries.reduce(0) { $0 + $1.folderCount },
            categorySummaries: [],
            coverage: FfiStorageCoverage(
                terminal: .completed,
                issueReasons: [],
                reviewedEntries: reviewedEntries,
                unavailableEntries: 0,
                skippedEntries: skippedEntries
            )
        )
    }

    private func waitForAnalyzeInvocations(_ mock: MockEmeraldEngine, count: Int) async {
        for _ in 0..<10_000 {
            if mock.analyzeDiskInvocations >= count { return }
            await Task.yield()
        }
        XCTFail("Timed out waiting for \(count) Storage analyze invocations")
    }

    private func waitForRevokeInvocations(_ mock: MockEmeraldEngine, count: Int) async {
        for _ in 0..<10_000 {
            if mock.storageRevokeInvocations >= count { return }
            await Task.yield()
        }
        XCTFail("Timed out waiting for \(count) Storage revoke invocations")
    }

    private func assertNativeDispatchEvents(
        _ values: [String],
        nativeEvent: String,
        expectsStop: Bool = true,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        let required = ["start", "register", "revoke", nativeEvent]
            + (expectsStop ? ["stop"] : [])
        XCTAssertEqual(values.count, required.count, file: file, line: line)
        XCTAssertEqual(Set(values), Set(required), file: file, line: line)
        for event in required {
            XCTAssertEqual(
                values.filter { $0 == event }.count,
                1,
                "\(event) must occur exactly once",
                file: file,
                line: line
            )
        }

        guard let start = values.firstIndex(of: "start"),
              let register = values.firstIndex(of: "register"),
              let native = values.firstIndex(of: nativeEvent),
              let revoke = values.firstIndex(of: "revoke") else {
            return
        }
        XCTAssertLessThan(start, register, file: file, line: line)
        XCTAssertLessThan(register, native, file: file, line: line)
        XCTAssertLessThan(register, revoke, file: file, line: line)

        if expectsStop, let stop = values.firstIndex(of: "stop") {
            XCTAssertLessThan(native, stop, file: file, line: line)
            XCTAssertLessThan(revoke, stop, file: file, line: line)
        } else {
            XCTAssertFalse(values.contains("stop"), file: file, line: line)
        }
    }
}

@MainActor
private final class RecordingStorageItemPresenter: SelectedStorageItemPresenting {
    struct Invocation {
        let action: FfiStorageItemAction
        let safeLabel: String
    }

    private(set) var invocations: [Invocation] = []
    private let events: StorageActionEventRecorder?
    private let acceptsQuickLook: Bool
    private var quickLookLease: SecurityScopedAccessLease?

    init(
        events: StorageActionEventRecorder? = nil,
        acceptsQuickLook: Bool = true
    ) {
        self.events = events
        self.acceptsQuickLook = acceptsQuickLook
    }

    func revealInFinder(_ url: URL) {
        events?.append("finder")
        invocations.append(
            Invocation(action: .revealInFinder, safeLabel: url.lastPathComponent)
        )
    }

    func presentQuickLook(
        _ url: URL,
        retaining securityScopeLease: SecurityScopedAccessLease?
    ) -> Bool {
        events?.append("quick-look")
        invocations.append(
            Invocation(action: .quickLook, safeLabel: url.lastPathComponent)
        )
        guard acceptsQuickLook else { return false }
        let previousLease = quickLookLease
        quickLookLease = securityScopeLease
        previousLease?.release()
        return true
    }

    func closeQuickLook() {
        let lease = quickLookLease
        quickLookLease = nil
        lease?.release()
    }

    func waitForInvocation(count: Int = 1) async {
        while invocations.count < count { await Task.yield() }
    }
}

private final class StorageActionEventRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: [String] = []

    var values: [String] { lock.withLock { stored } }

    func append(_ event: String) {
        lock.withLock { stored.append(event) }
    }
}

private final class StorageActionAccessStore: PersistentFileAccessStore, @unchecked Sendable {
    private let grant: FolderAccessGrant
    private let selectedURL: URL

    init(grantID: String, selectedURL: URL) {
        self.grant = FolderAccessGrant(
            id: grantID,
            displayName: "Selected Folder",
            state: .granted
        )
        self.selectedURL = selectedURL
    }

    func saveBookmark(for url: URL) throws -> FolderAccessGrant { grant }
    func replaceBookmark(for grantID: String, with url: URL) throws -> FolderAccessGrant { grant }

    func resolveBookmark(for grantID: String) throws -> ResolvedFolderAccess {
        guard grantID == grant.id else { throw FileAccessError.grantNotFound }
        return ResolvedFolderAccess(grant: grant, url: selectedURL, wasRenewed: false)
    }

    func accessState(for grantID: String) -> AccessState {
        grantID == grant.id ? .granted : .notRequested
    }

    func listGrants() throws -> [FolderAccessGrant] { [grant] }
    func removeBookmark(for grantID: String) throws {}
}

private final class StorageActionResourceAccess: SecurityScopedResourceAccessing, @unchecked Sendable {
    private let lock = NSLock()
    private var starts = 0
    private var stops = 0
    private let events: StorageActionEventRecorder?

    init(events: StorageActionEventRecorder? = nil) {
        self.events = events
    }

    var startCount: Int { lock.withLock { starts } }
    var stopCount: Int { lock.withLock { stops } }

    func startAccessing(_ url: URL) -> Bool {
        events?.append("start")
        lock.withLock { starts += 1 }
        return true
    }

    func stopAccessing(_ url: URL) {
        events?.append("stop")
        lock.withLock { stops += 1 }
    }
}

private final class StorageActionRegistrar: SelectedRootAuthorityRegistering, @unchecked Sendable {
    private let authorityID: String
    private let events: StorageActionEventRecorder?

    init(authorityID: String, events: StorageActionEventRecorder? = nil) {
        self.authorityID = authorityID
        self.events = events
    }

    func registerSelectedRoot(scopedURL: URL) async throws -> SelectedRootAuthorityGrant {
        events?.append("register")
        return SelectedRootAuthorityGrant(
            authorityID: authorityID,
            safeLabel: "Selected Folder"
        )
    }

    func revokeSelectedRoot(authorityID: String) {
        events?.append("revoke")
    }
}
