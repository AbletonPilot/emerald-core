import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

@MainActor
final class StorageNestedRefreshTests: XCTestCase {
    func testFolderNavigationResetsLocalFiltersInsteadOfHidingNewContents() async {
        let mock = MockEmeraldEngine()
        let child = entry("child", "Folder", kind: .folder)
        let file = entry("file", "File.txt", size: 8)
        mock.enqueueAnalyzeDisk(result: .success(result("root", "Root", "root-review", [child])))
        mock.enqueueAnalyzeDisk(result: .success(result("child", "Folder", "child-review", [file])))
        mock.enqueueAnalyzeDisk(result: .success(result("root-new", "Root", "root-new-review", [child])))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "navigation-fixture")
        vm.searchText = "Folder"; vm.selectedCategory = .other
        await vm.drillDown(child)
        XCTAssertEqual(vm.searchText, "")
        XCTAssertNil(vm.selectedCategory)
        XCTAssertEqual(vm.visibleEntries.map(\.nodeId), [file.nodeId])
        vm.searchText = "File"; vm.selectedCategory = .other
        await vm.navigateBack()
        XCTAssertEqual(vm.searchText, "")
        XCTAssertNil(vm.selectedCategory)
        XCTAssertEqual(vm.visibleEntries.map(\.nodeId), [child.nodeId])
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
        XCTAssertNil(vm.reviewPresentation)
    }
    func testCleanupRefreshUsesFreshRootAndChildIDsAndKeepsEmptyLocation() async {
        let (vm, mock) = await nested()
        let file = vm.currentEntries[0]
        vm.toggleSelection(file.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        mock.storageCleanupResult = FfiStorageCleanupResult(items: [
            FfiStorageCleanupItemResult(candidateId: file.nodeId, safeLabel: file.displayName,
                bytes: file.size, terminal: .movedToTrash),
        ], filesMoved: 1, bytesMoved: file.size, terminal: .completed)
        await vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID())
        XCTAssertEqual(vm.storageFlowState, .result)
        enqueueFreshLocation(mock, entries: [])

        await vm.dismissCleanupResultAndRefresh()

        assertFreshLocation(vm, mock, bytes: 0)
        XCTAssertTrue(vm.currentEntries.isEmpty)
        XCTAssertNil(vm.cleanupPresentation)
        XCTAssertEqual(mock.storageCleanupInvocations, 1)
    }

    func testPartialCleanupRefreshShowsRemainingBytesAndFreshReview() async {
        let (vm, mock) = await nested()
        let file = vm.currentEntries[0]
        vm.toggleSelection(file.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        mock.storageCleanupResult = FfiStorageCleanupResult(items: [
            FfiStorageCleanupItemResult(candidateId: file.nodeId, safeLabel: file.displayName,
                bytes: 0, terminal: .failed),
        ], filesMoved: 0, bytesMoved: 0, terminal: .partial)
        await vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID())
        enqueueFreshLocation(mock, entries: [entry("fresh-file", "Retained.txt", size: 128)])

        await vm.dismissCleanupResultAndRefresh()

        assertFreshLocation(vm, mock, bytes: 128)
        XCTAssertEqual(vm.currentEntries.map(\.displayName), ["Retained.txt"])
        XCTAssertEqual(vm.scanResult?.reviewId, "fresh-child-review")
    }

    func testMissingFolderStopsAtFreshRootWithoutReusingOldIDs() async {
        let (vm, mock) = await nested()
        mock.enqueueAnalyzeDisk(result: .success(result("fresh-root", "Root", "fresh-root-review", [])))

        await vm.applyDeletionAndRefresh()

        XCTAssertEqual(mock.analyzeDiskInvocations, 3)
        XCTAssertEqual(mock.analyzeDiskLastPath, "refresh-grant")
        XCTAssertNil(mock.analyzeDiskLastSourceReviewID)
        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root"])
        XCTAssertTrue(vm.currentEntries.isEmpty)
        XCTAssertEqual(vm.storageFlowState, .results)
    }

    func testPartialParentDoesNotDescendOrHideIncompleteCoverage() async {
        let (vm, mock) = await nested()
        mock.enqueueAnalyzeDisk(result: .success(result("fresh-root", "Root", "fresh-root-review",
            [entry("fresh-child", "Child", kind: .folder)], terminal: .partial)))

        await vm.applyDeletionAndRefresh()

        XCTAssertEqual(mock.analyzeDiskInvocations, 3)
        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root"])
        XCTAssertEqual(vm.scanResult?.coverage.terminal, .partial)
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
    }

    func testExclusionRefreshRebuildsInvalidatedReviewChain() async {
        let (vm, mock) = await nested()
        mock.storageExclusionResult = FfiStorageExclusion(exclusionId: "exclusion", safeLabel: "File.txt")
        enqueueFreshLocation(mock, entries: [])
        XCTAssertTrue(vm.requestExclusion(nodeID: vm.currentEntries[0].nodeId))

        await vm.confirmExclusion()

        assertFreshLocation(vm, mock, bytes: 0)
        XCTAssertEqual(mock.storageExcludeInvocations, 1)
    }

    func testRevokeRefreshRebuildsInvalidatedReviewChain() async {
        let (vm, mock) = await nested()
        mock.storageRevokeResult = true
        mock.storageExclusionsResult = [FfiStorageExclusion(exclusionId: "exclusion", safeLabel: "File.txt")]
        await vm.loadExclusions()
        enqueueFreshLocation(mock, entries: [entry("fresh-file", "File.txt", size: 64)])

        await vm.revokeExclusion(exclusionID: "exclusion")

        assertFreshLocation(vm, mock, bytes: 64)
        XCTAssertEqual(mock.storageRevokeInvocations, 1)
    }

    func testRootRefreshRequestsNoReviewOrNode() async {
        let mock = MockEmeraldEngine()
        mock.enqueueAnalyzeDisk(result: .success(result("root", "Root", "old-review", [])))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "refresh-grant")
        mock.enqueueAnalyzeDisk(result: .success(result("fresh-root", "Root", "fresh-review", [])))

        await vm.applyDeletionAndRefresh()

        XCTAssertEqual(mock.analyzeDiskInvocations, 2)
        XCTAssertNil(mock.analyzeDiskLastSourceReviewID)
        XCTAssertEqual(mock.analyzeDiskLastPath, "refresh-grant")
        XCTAssertEqual(vm.breadcrumbs.first?.reviewID, "fresh-review")
    }

    func testLateRefreshCannotOverwriteNewGrantOrContinueTraversal() async {
        let (vm, mock) = await nested()
        let controlled = mock.enqueueControlledAnalyzeDisk()
        let refresh = Task { @MainActor in await vm.applyDeletionAndRefresh() }
        for _ in 0..<200 where mock.analyzeDiskInvocations < 3 { await Task.yield() }
        XCTAssertEqual(mock.analyzeDiskInvocations, 3)
        mock.enqueueAnalyzeDisk(result: .success(result("other-root", "Other", "other-review", [])))
        await vm.startScan(grantID: "other-grant")
        controlled.complete(with: result("fresh-root", "Root", "fresh-root-review",
            [entry("fresh-child", "Child", kind: .folder)]))

        await refresh.value

        XCTAssertEqual(mock.analyzeDiskInvocations, 4)
        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Other"])
        XCTAssertEqual(vm.scanResult?.reviewId, "other-review")
    }

    func testGrandchildRefreshRebuildsEveryAncestorWithFreshIDs() async {
        let (vm, mock) = await nested()
        let grand = entry("old-grand", "Grand", kind: .folder)
        vm.currentEntries = [grand]
        mock.enqueueAnalyzeDisk(result: .success(result("old-grand", "Grand", "old-grand-review", [])))
        await vm.drillDown(grand)
        enqueueFreshLocation(mock, entries: [entry("fresh-grand", "Grand", kind: .folder)])
        mock.enqueueAnalyzeDisk(result: .success(result("fresh-grand", "Grand", "fresh-grand-review",
            [entry("fresh-file", "Kept.txt", size: 32)])))

        await vm.applyDeletionAndRefresh()

        XCTAssertEqual(mock.analyzeDiskInvocations, 6)
        XCTAssertEqual(mock.analyzeDiskLastSourceReviewID, "fresh-child-review")
        XCTAssertEqual(mock.analyzeDiskLastPath, "fresh-grand")
        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root", "Child", "Grand"])
        XCTAssertEqual(vm.breadcrumbs.map(\.reviewID), ["fresh-root-review", "fresh-child-review", "fresh-grand-review"])
        XCTAssertEqual(vm.totalSizeOfCurrent, 32)
    }

    func testAmbiguousFreshFolderLabelsStopAtParent() async {
        let (vm, mock) = await nested()
        mock.enqueueAnalyzeDisk(result: .success(result("fresh-root", "Root", "fresh-root-review", [
            entry("first", "Child", kind: .folder), entry("second", "Child", kind: .folder),
        ])))
        await vm.applyDeletionAndRefresh()
        XCTAssertEqual(mock.analyzeDiskInvocations, 3)
        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root"])
    }

    func testSameNamedFileDoesNotReplaceFolderNavigation() async {
        let (vm, mock) = await nested()
        mock.enqueueAnalyzeDisk(result: .success(result("fresh-root", "Root", "fresh-root-review",
            [entry("fresh-file", "Child") ])))
        await vm.applyDeletionAndRefresh()
        XCTAssertEqual(mock.analyzeDiskInvocations, 3)
        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root"])
    }

    func testRefreshErrorDoesNotShowOldInventoryAsFresh() async {
        struct Failure: Error {}
        let (vm, mock) = await nested()
        mock.enqueueAnalyzeDisk(result: .failure(Failure()))
        await vm.applyDeletionAndRefresh()
        XCTAssertEqual(vm.storageFlowState, .unavailable(.unavailable))
        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.currentEntries.isEmpty)
        XCTAssertTrue(vm.breadcrumbs.isEmpty)
    }

    func testCancelDuringChildRefreshKeepsFreshAncestorAndDiscardsLateChild() async {
        let (vm, mock) = await nested()
        let rootRefresh = mock.enqueueControlledAnalyzeDisk()
        let childRefresh = mock.enqueueControlledAnalyzeDisk()
        let refresh = Task { @MainActor in await vm.applyDeletionAndRefresh() }
        for _ in 0..<200 where mock.analyzeDiskInvocations < 3 { await Task.yield() }
        rootRefresh.complete(with: result("fresh-root", "Root", "fresh-root-review",
            [entry("fresh-child", "Child", kind: .folder)]))
        for _ in 0..<200 where mock.analyzeDiskInvocations < 4 { await Task.yield() }
        XCTAssertEqual(mock.analyzeDiskInvocations, 4)
        XCTAssertEqual(mock.analyzeDiskLastSourceReviewID, "fresh-root-review")
        vm.cancelScan()
        childRefresh.complete(with: result("fresh-child", "Child", "late-review", []))
        await refresh.value
        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root"])
        XCTAssertEqual(vm.scanResult?.reviewId, "fresh-root-review")
        XCTAssertEqual(vm.currentEntries.map(\.displayName), ["Child"])
        XCTAssertEqual(vm.storageFlowState, .results)
    }

    private func nested() async -> (SpaceLensViewModel, MockEmeraldEngine) {
        let mock = MockEmeraldEngine()
        let child = entry("old-child", "Child", kind: .folder)
        mock.enqueueAnalyzeDisk(result: .success(result("old-root", "Root", "old-root-review", [child])))
        mock.enqueueAnalyzeDisk(result: .success(result("old-child", "Child", "old-child-review",
            [entry("old-file", "File.txt", size: 64)])))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "refresh-grant")
        await vm.drillDown(child)
        return (vm, mock)
    }

    private func enqueueFreshLocation(_ mock: MockEmeraldEngine, entries: [FfiDiskUsageEntry]) {
        mock.enqueueAnalyzeDisk(result: .success(result("fresh-root", "Root", "fresh-root-review",
            [entry("fresh-child", "Child", kind: .folder)])))
        mock.enqueueAnalyzeDisk(result: .success(result("fresh-child", "Child", "fresh-child-review", entries)))
    }

    private func assertFreshLocation(_ vm: SpaceLensViewModel, _ mock: MockEmeraldEngine, bytes: UInt64,
        file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(mock.analyzeDiskInvocations, 4, file: file, line: line)
        XCTAssertEqual(mock.analyzeDiskLastSourceReviewID, "fresh-root-review", file: file, line: line)
        XCTAssertEqual(mock.analyzeDiskLastPath, "fresh-child", file: file, line: line)
        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root", "Child"], file: file, line: line)
        XCTAssertEqual(vm.breadcrumbs.map(\.reviewID), ["fresh-root-review", "fresh-child-review"], file: file, line: line)
        XCTAssertEqual(vm.storageFlowState, .results, file: file, line: line)
        XCTAssertEqual(vm.totalSizeOfCurrent, bytes, file: file, line: line)
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty, file: file, line: line)
    }

    private func entry(_ id: String, _ label: String, kind: FfiStorageEntryKind = .file, size: UInt64 = 0) -> FfiDiskUsageEntry {
        FfiDiskUsageEntry(nodeId: id, displayName: label, locationLabel: "Root", size: size,
            fileCount: kind == .file ? 1 : 0, folderCount: 0, depth: 1,
            kind: kind, category: .other, removable: true, sharedContent: nil)
    }

    private func result(_ id: String, _ label: String, _ review: String, _ entries: [FfiDiskUsageEntry],
        terminal: FfiScanTerminal = .completed) -> FfiDiskAnalysisResult {
        FfiDiskAnalysisResult(currentNodeId: id, currentLabel: label, reviewId: review, entries: entries,
            totalSize: entries.reduce(0) { $0 + $1.size }, totalFiles: entries.reduce(0) { $0 + $1.fileCount },
            totalFolders: 0, categorySummaries: [], coverage: FfiStorageCoverage(terminal: terminal,
                issueReasons: terminal == .partial ? [.entryBudgetExceeded] : [],
                reviewedEntries: UInt64(entries.count), unavailableEntries: 0, skippedEntries: 0))
    }
}

@MainActor
final class StorageLeafFolderNavigationTests: XCTestCase {
    func testEmptyFolderOpensAndBackReturnsToRoot() async {
        let folder = entry("Empty", kind: .folder)
        let mock = MockEmeraldEngine()
        mock.enqueueAnalyzeDisk(result: .success(result("Root", review: "root-review", entries: [folder])))
        mock.enqueueAnalyzeDisk(result: .success(result("Empty", review: "empty-review", entries: [])))
        mock.enqueueAnalyzeDisk(result: .success(result("Root", review: "fresh-root-review", entries: [folder])))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        // The level's review is no longer remembered: navigation asks the engine again.
        vm.shownLevelLifetime = .zero
        await vm.startScan(grantID: "leaf-grant")

        await vm.drillDown(folder)

        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root", "Empty"])
        XCTAssertEqual(vm.storageFlowState, .results)
        XCTAssertTrue(vm.currentEntries.isEmpty)
        XCTAssertEqual(vm.scanResult?.reviewId, "empty-review")
        XCTAssertEqual(mock.analyzeDiskLastPath, "Empty")
        XCTAssertEqual(mock.analyzeDiskLastSourceReviewID, "root-review")
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)

        await vm.navigateBack()

        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root"])
        XCTAssertEqual(vm.currentEntries.map(\.displayName), ["Empty"])
        XCTAssertEqual(mock.analyzeDiskLastPath, "leaf-grant")
        XCTAssertNil(mock.analyzeDiskLastSourceReviewID)
        XCTAssertEqual(vm.scanResult?.reviewId, "fresh-root-review")
    }

    func testSingleFileFolderOpensAndBreadcrumbReturnsToRoot() async {
        let folder = entry("Single", kind: .folder, files: 1, size: 512)
        let file = entry("Note.txt", kind: .file, files: 1, size: 512)
        let mock = MockEmeraldEngine()
        mock.enqueueAnalyzeDisk(result: .success(result("Root", review: "root-review", entries: [folder])))
        mock.enqueueAnalyzeDisk(result: .success(result("Single", review: "single-review", entries: [file])))
        mock.enqueueAnalyzeDisk(result: .success(result("Root", review: "fresh-root-review", entries: [folder])))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        // The level's review is no longer remembered: navigation asks the engine again.
        vm.shownLevelLifetime = .zero
        await vm.startScan(grantID: "leaf-grant")

        await vm.drillDown(folder)

        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root", "Single"])
        XCTAssertEqual(vm.currentEntries.map(\.displayName), ["Note.txt"])
        XCTAssertEqual(vm.totalSizeOfCurrent, 512)
        XCTAssertEqual(mock.analyzeDiskLastPath, "Single")
        XCTAssertEqual(mock.analyzeDiskLastSourceReviewID, "root-review")
        XCTAssertEqual(vm.storageFlowState, .results)
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)

        await vm.navigateToBreadcrumb(0)

        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root"])
        XCTAssertEqual(vm.currentEntries.map(\.displayName), ["Single"])
        XCTAssertEqual(mock.analyzeDiskLastPath, "leaf-grant")
        XCTAssertNil(mock.analyzeDiskLastSourceReviewID)
    }

    func testFolderContainingOneZeroByteFileShowsThatFile() async {
        let folder = entry("Single", kind: .folder, files: 1)
        let mock = MockEmeraldEngine()
        mock.enqueueAnalyzeDisk(result: .success(result("Root", review: "root-review", entries: [folder])))
        mock.enqueueAnalyzeDisk(result: .success(result("Single", review: "single-review", entries: [
            entry("Empty.txt", kind: .file, files: 1),
        ])))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "leaf-grant")

        await vm.drillDown(folder)

        XCTAssertEqual(vm.breadcrumbs.last?.name, "Single")
        XCTAssertEqual(vm.visibleEntries.map(\.displayName), ["Empty.txt"])
        XCTAssertEqual(vm.visibleEntries.first?.kind, .file)
        XCTAssertEqual(vm.totalSizeOfCurrent, 0)
    }

    func testFileKindIsNotNavigableEvenWithMisleadingCounts() async {
        let file = entry("File", kind: .file, files: 2, folders: 1)
        await assertRefused(current: file, requested: file)
    }

    func testForgedFolderArgumentCannotNavigateCurrentFile() async {
        await assertRefused(
            current: entry("File", kind: .file, files: 1),
            requested: entry("File", kind: .folder, files: 2, folders: 1)
        )
    }

    func testFolderMissingFromCurrentInventoryIsRefused() async {
        await assertRefused(
            current: entry("Current", kind: .folder),
            requested: entry("Missing", kind: .folder, files: 2, folders: 1)
        )
    }

    private func assertRefused(current: FfiDiskUsageEntry, requested: FfiDiskUsageEntry) async {
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(result("Root", review: "root-review", entries: [current]))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "leaf-grant")

        await vm.drillDown(requested)

        XCTAssertEqual(mock.analyzeDiskInvocations, 1)
        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root"])
        XCTAssertEqual(vm.currentEntries, [current])
        XCTAssertEqual(vm.scanResult?.reviewId, "root-review")
    }

    private func entry(
        _ name: String, kind: FfiStorageEntryKind,
        files: UInt64 = 0, folders: UInt64 = 0, size: UInt64 = 0
    ) -> FfiDiskUsageEntry {
        FfiDiskUsageEntry(nodeId: name, displayName: name, locationLabel: "Root",
            size: size, fileCount: files, folderCount: folders, depth: 1,
            kind: kind, category: .other, removable: true, sharedContent: nil)
    }

    private func result(_ name: String, review: String, entries: [FfiDiskUsageEntry]) -> FfiDiskAnalysisResult {
        FfiDiskAnalysisResult(currentNodeId: name, currentLabel: name, reviewId: review,
            entries: entries, totalSize: entries.reduce(0) { $0 + $1.size },
            totalFiles: entries.reduce(0) { $0 + $1.fileCount },
            totalFolders: entries.reduce(0) { $0 + $1.folderCount + ($1.kind == .folder ? 1 : 0) },
            categorySummaries: [], coverage: FfiStorageCoverage(terminal: .completed,
                issueReasons: [], reviewedEntries: UInt64(entries.count), unavailableEntries: 0, skippedEntries: 0))
    }
}

/// Engine-interaction + breadcrumb / drill-down navigation coverage
/// for ``SpaceLensViewModel``.
@MainActor
final class SpaceLensViewModelTests: XCTestCase {
    func testCancelledReviewCallbackCannotExecuteReplacementReview() async throws {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        vm.toggleSelection(try XCTUnwrap(vm.currentEntries.first?.nodeId))
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        let oldID = try XCTUnwrap(vm.reviewPresentation?.id)
        let oldCallback = { await vm.confirmMoveToTrash(confirmationID: oldID) }
        vm.cancelReview()
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        let replacement = try XCTUnwrap(vm.reviewPresentation)

        vm.cancelReview(confirmationID: oldID)
        await oldCallback()

        XCTAssertEqual(mock.storageCleanupInvocations, 0)
        XCTAssertEqual(vm.reviewPresentation, replacement)
        XCTAssertEqual(vm.storageFlowState, .reviewing)
        await vm.confirmMoveToTrash(confirmationID: replacement.id)
        await vm.confirmMoveToTrash(confirmationID: replacement.id)
        XCTAssertEqual(mock.storageCleanupInvocations, 1)
    }


    // MARK: - analyzePath

    func testAnalyzePath_success_filtersDepthOneEntries() async {
        let mock = MockEmeraldEngine()
        // The engine returns a flat depth=1..2 inventory; the VM
        // must keep depth==1 only — leaking depth==2 into
        // `currentEntries` would render the user's grandchildren as
        // peers of their children, which is wrong.
        mock.analyzeDiskResult = .success(makeResult(entries: [
            makeEntry(path: "/Users/me/Documents", size: 5_000, depth: 1, files: 10, folders: 3),
            makeEntry(path: "/Users/me/Downloads", size: 3_000, depth: 1, files: 50, folders: 0),
            makeEntry(path: "/Users/me/Documents/Reports", size: 2_000, depth: 2, files: 5, folders: 0),
            makeEntry(path: "/Users/me/Downloads/installers", size: 1_000, depth: 2, files: 5, folders: 0)
        ], totalSize: 11_000, totalFiles: 70, totalFolders: 5))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)

        await vm.analyze(grantID: "folder-grant")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.currentEntries.count, 2,
                       "Only depth==1 entries are visible at this drill level — depth==2 leakage would show grandchildren as peers")
        XCTAssertEqual(Set(vm.currentEntries.map(\.displayName)), [
            "Documents",
            "Downloads"
        ])
        XCTAssertEqual(mock.analyzeDiskInvocations, 1)
        XCTAssertEqual(mock.analyzeDiskLastPath, "folder-grant")
        XCTAssertEqual(mock.analyzeDiskLastMaxDepth, SpaceLensViewModel.scanMaxDepth)
    }

    func testAnalyzePath_emptyBreadcrumbs_seedsRootCrumb() async {
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(.empty)
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)

        await vm.analyze(grantID: "folder-grant")

        XCTAssertEqual(vm.breadcrumbs.count, 1)
        XCTAssertEqual(
            vm.breadcrumbs.first?.id,
            String(repeating: "44", count: 24)
        )
        XCTAssertEqual(vm.breadcrumbs.first?.name, "Selected Folder")
    }

    func testAnalyzePath_existingBreadcrumbs_doesNotReseed() async {
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(.empty)
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        // Pretend the user already navigated 2 levels deep.
        vm.breadcrumbs = [
            .init(name: "me", nodeID: "root-node"),
            .init(name: "Documents", nodeID: "documents-node")
        ]

        await vm.analyze(grantID: "folder-grant", nodeID: "documents-node")

        XCTAssertEqual(vm.breadcrumbs.count, 2,
                       "analyzePath must not reseed the breadcrumb when the stack is already populated — drill-down / back navigation manage the stack themselves")
    }

    /// A failed scan is said on screen in plain words, never a silent return to the start
    /// screen, and never the engine's own error text.
    func testAnalyzePath_nonAccessFailureShowsAFailureWithoutExposingErrorText() async {
        struct Failure: LocalizedError {
            var errorDescription: String? { "stub-disk-permission-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .failure(Failure())
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)

        await vm.analyze(grantID: "folder-grant")

        XCTAssertEqual(vm.storageFlowState, .failed(grantID: "folder-grant"))
        XCTAssertEqual(vm.flowState, .error(String(localized: "storage.failed.detail")))
    }

    // MARK: - drillDown

    func testDrillDown_validEntry_pushesBreadcrumbAndReanalyzes() async {
        let mock = MockEmeraldEngine()
        // First call seeds /Users/me (1 entry: Documents).
        mock.enqueueAnalyzeDisk(result: .success(makeResult(entries: [
            makeEntry(path: "/Users/me/Documents", size: 5_000, depth: 1, files: 10, folders: 3)
        ], totalSize: 5_000, totalFiles: 10, totalFolders: 3)))
        // Second call (drill-down) returns Documents' children.
        mock.enqueueAnalyzeDisk(result: .success(makeResult(entries: [
            makeEntry(path: "/Users/me/Documents/Reports", size: 2_000, depth: 1, files: 5, folders: 0)
        ], totalSize: 2_000, totalFiles: 5, totalFolders: 0,
           currentNodeID: fixtureNodeID("/Users/me/Documents"), currentLabel: "Documents")))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.analyze(grantID: "folder-grant")
        let documents = vm.currentEntries[0]

        await vm.drillDown(documents)

        XCTAssertEqual(vm.breadcrumbs.count, 2,
                       "Drill-down must push exactly one breadcrumb — anything else corrupts the back-navigation stack")
        XCTAssertEqual(vm.breadcrumbs.last?.id, documents.nodeId)
        XCTAssertEqual(vm.breadcrumbs.last?.name, "Documents")
        XCTAssertEqual(mock.analyzeDiskInvocations, 2)
        XCTAssertEqual(mock.analyzeDiskLastPath, documents.nodeId)
    }

    func testDrillDown_regularFile_doesNothing() async {
        // A regular file is not a navigable folder, regardless of its counts.
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(makeResult(entries: [
            makeEntry(path: "/Users/me/single-file.txt", size: 100, depth: 1, files: 1, folders: 0)
        ], totalSize: 100, totalFiles: 1, totalFolders: 0))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.analyze(grantID: "folder-grant")
        let leaf = vm.currentEntries[0]
        let invocationsBeforeDrill = mock.analyzeDiskInvocations

        await vm.drillDown(leaf)

        XCTAssertEqual(vm.breadcrumbs.count, 1,
                       "Regular files must not push a folder breadcrumb")
        XCTAssertEqual(mock.analyzeDiskInvocations, invocationsBeforeDrill,
                       "Refusing a regular file must also skip the folder scan request")
    }

    // MARK: - Breadcrumb navigation

    func testNavigateToBreadcrumb_truncatesStackAndReanalyzes() async {
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(.empty)
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        // The level's review is no longer remembered: navigation asks the engine again.
        vm.shownLevelLifetime = .zero
        await vm.analyze(grantID: "folder-grant")
        vm.breadcrumbs = [
            .init(name: "me", nodeID: "root-node", reviewID: opaqueID("b1")),
            .init(name: "Documents", nodeID: "documents-node", reviewID: opaqueID("b2")),
            .init(name: "Reports", nodeID: "reports-node", reviewID: opaqueID("b3")),
            .init(name: "2024", nodeID: "year-node", reviewID: opaqueID("b4"))
        ]

        await vm.navigateToBreadcrumb(1)  // jump to "Documents"

        XCTAssertEqual(vm.breadcrumbs.count, 2,
                       "Jumping back to crumb at index 1 must truncate the stack to [0, 1] — leaving deeper crumbs around would leave the back button pointing at a path that's no longer 'current'")
        XCTAssertEqual(vm.breadcrumbs.last?.id, String(repeating: "44", count: 24),
                       "The returned authority replaces the expired breadcrumb authority")
        XCTAssertEqual(mock.analyzeDiskLastPath, "documents-node")
        XCTAssertEqual(mock.analyzeDiskLastSourceReviewID, opaqueID("b1"),
                       "The ancestor node belongs to its parent's review, not its own child listing")
    }

    func testNavigateToBreadcrumb_currentCrumb_isNoOp() async {
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(.empty)
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.analyze(grantID: "folder-grant")
        vm.breadcrumbs = [
            .init(name: "me", nodeID: "root-node"),
            .init(name: "Documents", nodeID: "documents-node")
        ]
        let invocations = mock.analyzeDiskInvocations

        await vm.navigateToBreadcrumb(1)  // tap on the *current* crumb

        XCTAssertEqual(mock.analyzeDiskInvocations, invocations,
                       "Tapping the current crumb must be a no-op — refreshing on a tap costs an engine round-trip with no UI change")
        XCTAssertEqual(vm.breadcrumbs.count, 2)
    }

    /// Stage45 (12/1 defect 2-1): back and the breadcrumb show the remembered folder at once,
    /// without asking the engine again; a drill into a folder not seen yet browses the kept tree.
    func testBackAndBreadcrumbShowTheRememberedFolderWithoutAnotherEngineCall() async {
        let mock = MockEmeraldEngine()
        let child = String(repeating: "c1", count: 24)
        mock.enqueueAnalyzeDisk(result: .success(makeStorageResult(
            currentNodeID: String(repeating: "a0", count: 24), label: "Root", reviewID: String(repeating: "a1", count: 24),
            entries: [makeStorageEntry(nodeID: child, label: "Child", size: 4_096, category: .other, folderCount: 1)])))
        mock.enqueueAnalyzeDisk(result: .success(makeStorageResult(
            currentNodeID: child, label: "Child", reviewID: String(repeating: "b1", count: 24),
            entries: [makeStorageEntry(nodeID: String(repeating: "d1", count: 24), label: "Leaf", size: 4_096, category: .other)])))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        await vm.drillDown(try! XCTUnwrap(vm.currentEntries.first))
        XCTAssertEqual(mock.analyzeDiskInvocations, 2)
        await vm.navigateBack()
        XCTAssertEqual(vm.scanResult?.currentLabel, "Root")
        XCTAssertEqual(vm.currentEntries.map(\.displayName), ["Child"])
        await vm.drillDown(try! XCTUnwrap(vm.currentEntries.first))
        XCTAssertEqual(vm.scanResult?.currentLabel, "Child")
        XCTAssertEqual(vm.breadcrumbs.map(\.name), ["Root", "Child"])
        await vm.navigateToBreadcrumb(0)
        XCTAssertEqual(vm.currentEntries.map(\.displayName), ["Child"])
        XCTAssertEqual(mock.analyzeDiskInvocations, 2, "back, the folder again and the breadcrumb asked the engine nothing")
    }

    func testNavigateBack_popsAndReanalyzes() async {
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(.empty)
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        // The level's review is no longer remembered: navigation asks the engine again.
        vm.shownLevelLifetime = .zero
        await vm.analyze(grantID: "folder-grant")
        vm.breadcrumbs = [
            .init(name: "me", nodeID: "root-node", reviewID: opaqueID("c1")),
            .init(name: "Documents", nodeID: "documents-node", reviewID: opaqueID("c2")),
            .init(name: "Reports", nodeID: "reports-node", reviewID: opaqueID("c3"))
        ]

        await vm.navigateBack()

        XCTAssertEqual(vm.breadcrumbs.count, 2)
        XCTAssertEqual(vm.breadcrumbs.last?.id, String(repeating: "44", count: 24),
                       "The returned authority replaces the expired breadcrumb authority")
        XCTAssertEqual(mock.analyzeDiskLastPath, "documents-node")
        XCTAssertEqual(mock.analyzeDiskLastSourceReviewID, opaqueID("c1"))
    }

    func testNavigateBack_atRoot_isNoOp() async {
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(.empty)
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.analyze(grantID: "folder-grant")
        vm.breadcrumbs = [.init(name: "me", nodeID: "root-node")]
        let invocations = mock.analyzeDiskInvocations

        await vm.navigateBack()

        XCTAssertEqual(vm.breadcrumbs.count, 1,
                       "navigateBack at root must NOT pop the only crumb — leaving the stack empty would orphan the next analyzePath into reseeding root, losing the user's drill history if they did pop too far")
        XCTAssertEqual(mock.analyzeDiskInvocations, invocations,
                       "No engine call when there's nowhere to navigate")
    }

    func testRootBreadcrumbRequestsGrantedRootWithoutChildReviewAuthority() async {
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(.empty)
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        vm.breadcrumbs = [
            .init(name: "Root", nodeID: opaqueID("d1"), reviewID: opaqueID("d2")),
            .init(name: "Child", nodeID: opaqueID("d3"), reviewID: opaqueID("d4")),
        ]

        await vm.navigateToBreadcrumb(0)

        XCTAssertNil(mock.analyzeDiskLastSourceReviewID)
        XCTAssertEqual(mock.analyzeDiskLastPath, "grant-a")
        XCTAssertEqual(vm.breadcrumbs.count, 1)
        XCTAssertEqual(vm.storageFlowState, .results)
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
    }

    func testAncestorNavigationWithoutParentReviewDoesNotDispatchOrTruncate() async {
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(.empty)
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        // The level's review is no longer remembered: navigation asks the engine again.
        vm.shownLevelLifetime = .zero
        await vm.startScan(grantID: "grant-a")
        vm.breadcrumbs = [
            .init(name: "Root", nodeID: opaqueID("d1")),
            .init(name: "Child", nodeID: opaqueID("d3"), reviewID: opaqueID("d4")),
            .init(name: "Grandchild", nodeID: opaqueID("d5"), reviewID: opaqueID("d6")),
        ]
        let before = vm.breadcrumbs
        let invocations = mock.analyzeDiskInvocations

        await vm.navigateToBreadcrumb(1)

        XCTAssertEqual(mock.analyzeDiskInvocations, invocations)
        XCTAssertEqual(vm.breadcrumbs, before)
    }

    func testRootReturnStillRejectsRevokedGrantAndClearsOldRows() async {
        let mock = MockEmeraldEngine()
        let row = makeStorageEntry(nodeID: opaqueID("d7"), label: "Old file", size: 128, category: .documents)
        mock.analyzeDiskResult = .success(makeStorageResult(entries: [row]))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        vm.breadcrumbs = [
            .init(name: "Root", nodeID: opaqueID("d1"), reviewID: opaqueID("d2")),
            .init(name: "Child", nodeID: opaqueID("d3"), reviewID: opaqueID("d4")),
        ]
        vm.toggleSelection(row.nodeId)
        mock.analyzeDiskResult = .failure(FileAccessError.grantNotFound)

        await vm.navigateBack()

        XCTAssertNil(mock.analyzeDiskLastSourceReviewID)
        XCTAssertEqual(vm.storageFlowState, .unavailable(.notRequested))
        XCTAssertTrue(vm.currentEntries.isEmpty)
        XCTAssertTrue(vm.breadcrumbs.isEmpty)
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
        do { let began = await vm.beginReview(); XCTAssertFalse(began) }
    }

    func testAncestorIdentityFailureRemainsUnavailableWithoutRootFallback() async {
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(.empty)
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        // The level's review is no longer remembered: navigation asks the engine again.
        vm.shownLevelLifetime = .zero
        await vm.startScan(grantID: "grant-a")
        vm.breadcrumbs = [
            .init(name: "Root", nodeID: opaqueID("d1"), reviewID: opaqueID("d2")),
            .init(name: "Child", nodeID: opaqueID("d3"), reviewID: opaqueID("d4")),
            .init(name: "Grandchild", nodeID: opaqueID("d5"), reviewID: opaqueID("d6")),
        ]
        mock.analyzeDiskResult = .success(makeStorageResult(entries: [], terminal: .partial, issueReasons: [.identityChanged]))
        let invocations = mock.analyzeDiskInvocations

        await vm.navigateToBreadcrumb(1)

        XCTAssertEqual(mock.analyzeDiskLastSourceReviewID, opaqueID("d2"))
        XCTAssertEqual(mock.analyzeDiskLastPath, opaqueID("d3"))
        XCTAssertEqual(mock.analyzeDiskInvocations, invocations + 1)
        XCTAssertEqual(vm.storageFlowState, .unavailable(.unavailable))
        XCTAssertTrue(vm.currentEntries.isEmpty)
        XCTAssertTrue(vm.breadcrumbs.isEmpty)
        do { let began = await vm.beginReview(); XCTAssertFalse(began) }
    }

    // MARK: - filteredEntries

    func testFilteredEntries_size_sortsLargestFirst() {
        let vm = SpaceLensViewModel(engine: MockEmeraldEngine())
        vm.currentEntries = [
            makeEntry(path: "/small",  size: 100, depth: 1, files: 1, folders: 0),
            makeEntry(path: "/big",    size: 9_000, depth: 1, files: 1, folders: 0),
            makeEntry(path: "/medium", size: 500, depth: 1, files: 1, folders: 0)
        ]

        let paths = vm.filteredEntries.map(\.displayName)

        XCTAssertEqual(paths, ["big", "medium", "small"],
                       "Default sort must descend by size — Space Lens's whole purpose is finding the largest space hogs first")
    }

    func testFilteredEntries_searchText_filtersByFolderName() {
        let vm = SpaceLensViewModel(engine: MockEmeraldEngine())
        vm.currentEntries = [
            makeEntry(path: "/Users/me/Pictures",  size: 1, depth: 1, files: 1, folders: 0),
            makeEntry(path: "/Users/me/Documents", size: 1, depth: 1, files: 1, folders: 0),
            makeEntry(path: "/Users/me/PHOTOS",    size: 1, depth: 1, files: 1, folders: 0)
        ]
        vm.searchText = "pic"

        let paths = vm.filteredEntries.map(\.displayName)

        XCTAssertEqual(paths, ["Pictures"],
                       "Search must be case-insensitive and match against the folder name only — 'pic' must NOT also match '/Users/me/PHOTOS' just because both are sibling folders")
    }

    // MARK: - Confirmation routing

    func testRequestDelete_setsTargetAndOpensDialog() async {
        let mock = MockEmeraldEngine()
        let entry = makeEntry(path: "/Users/me/Trash", size: 999, depth: 1, files: 5, folders: 0)
        mock.analyzeDiskResult = .success(makeResult(
            entries: [entry], totalSize: 999, totalFiles: 5, totalFolders: 0
        ))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "folder-grant")

        await vm.requestDelete(try! XCTUnwrap(vm.currentEntries.first))

        XCTAssertEqual(vm.selectedEntry?.displayName, "Trash")
        XCTAssertTrue(vm.showDeleteConfirmation)
    }

    func testExecuteDeletion_usesSelectedDisplayedEntryAndRecoverableTrashDefault() async {
        let mock = MockEmeraldEngine()
        let entry = makeEntry(path: "/Users/me/Trash", size: 999, depth: 1, files: 5, folders: 0)
        mock.analyzeDiskResult = .success(makeResult(
            entries: [entry], totalSize: 999, totalFiles: 5, totalFolders: 0
        ))
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [FfiStorageCleanupItemResult(
                candidateId: entry.nodeId,
                safeLabel: entry.displayName,
                bytes: entry.size,
                terminal: .movedToTrash
            )],
            filesMoved: 1,
            bytesMoved: 999,
            terminal: .completed
        )
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "folder-grant")
        await vm.requestDelete(try! XCTUnwrap(vm.currentEntries.first))

        await vm.executeDeletion(confirmationID: vm.reviewPresentation?.id ?? UUID())

        XCTAssertEqual(mock.storageCleanupLastCandidateIDs, [entry.nodeId])
        XCTAssertEqual(mock.storageCleanupLastReviewID, vm.scanResult?.reviewId)
        XCTAssertEqual(vm.availableDeletionModes, [.trash, .permanentDelete])
        XCTAssertTrue(vm.showCleanupResult)
        XCTAssertEqual(vm.cleanupResult?.filesDeleted, 1)
    }

    func testCleanupPermissionFailureRequiresRescan() async {
        struct PreviewMismatch: LocalizedError { var errorDescription: String? { "preview consumed" } }
        let mock = MockEmeraldEngine()
        mock.storageCleanupFailure = PreviewMismatch()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.analyze(grantID: "folder-grant")
        let entry = makeEntry(path: "/Users/me/Trash", size: 1, depth: 1, files: 1, folders: 0)
        vm.currentEntries = [entry]
        await vm.requestDelete(entry)

        await vm.executeDeletion(confirmationID: vm.reviewPresentation?.id ?? UUID())

        XCTAssertEqual(vm.storageFlowState, .result)
        XCTAssertEqual(vm.currentEntries.map(\.nodeId), [entry.nodeId])
        XCTAssertEqual(vm.cleanupPresentation?.terminal, .rejected)
        XCTAssertEqual(vm.cleanupPresentation?.isCompleteSuccess, false)
        XCTAssertEqual(vm.cleanupPresentation?.requiresFreshReview, true)
    }

    // MARK: - Complete Storage review flow

    func testNewScanStartsWithEmptySelection() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let selectedID = try! XCTUnwrap(vm.currentEntries.first?.nodeId)
        vm.toggleSelection(selectedID)
        XCTAssertEqual(vm.selectedNodeIDs, [selectedID])

        let pending = mock.enqueueControlledAnalyzeDisk()
        let rescan = Task { @MainActor in await vm.startScan(grantID: "grant-a") }
        await waitForAnalyzeInvocations(mock, count: 2)

        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
        pending.complete(with: .empty)
        await rescan.value
    }

    func testLocationChangeCancelsOldScanAndClearsBreadcrumbs() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let folder = makeStorageEntry(
            nodeID: opaqueID("55"),
            label: "Folder",
            size: 2_048,
            category: .documents,
            folderCount: 1
        )
        vm.currentEntries = [folder]
        vm.toggleSelection(folder.nodeId)
        vm.setHoveredNodeID(folder.nodeId)

        let oldOperation = mock.enqueueControlledAnalyzeDisk()
        let oldScan = Task { @MainActor in await vm.drillDown(folder) }
        await waitForAnalyzeInvocations(mock, count: 2)
        mock.enqueueAnalyzeDisk(result: .success(makeStorageResult(
            currentNodeID: opaqueID("66"),
            label: "Other Folder",
            reviewID: opaqueID("77"),
            entries: []
        )))

        await vm.startScan(grantID: "grant-b")

        XCTAssertEqual(oldOperation.cancelToken?.isCancelled(), true)
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
        XCTAssertNil(vm.highlightedNodeID)
        XCTAssertEqual(vm.breadcrumbs.map(\.reviewID), [opaqueID("77")])
        XCTAssertNil(mock.analyzeDiskLastSourceReviewID)

        oldOperation.complete(with: makeStorageResult(
            currentNodeID: folder.nodeId,
            label: folder.displayName,
            reviewID: opaqueID("88"),
            entries: [folder]
        ))
        await oldScan.value
        XCTAssertEqual(vm.breadcrumbs.map(\.reviewID), [opaqueID("77")])
    }

    func testLateProgressFromOldScanCannotOverwriteCurrentScan() async {
        let mock = MockEmeraldEngine()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        let oldOperation = mock.enqueueControlledAnalyzeDisk()
        let oldScan = Task { @MainActor in await vm.startScan(grantID: "grant-a") }
        await waitForAnalyzeInvocations(mock, count: 1)
        oldOperation.emitProgress(current: 20, total: 100, percentage: 20)
        await settleAsyncDelivery()

        let newOperation = mock.enqueueControlledAnalyzeDisk()
        let newScan = Task { @MainActor in await vm.startScan(grantID: "grant-b") }
        await waitForAnalyzeInvocations(mock, count: 2)
        oldOperation.emitProgress(current: 99, total: 100, percentage: 99)
        await settleAsyncDelivery()

        XCTAssertEqual(scanningProgress(vm)?.reviewedEntries, 0)
        XCTAssertEqual(scanningProgress(vm)?.percentage, 0)

        newOperation.emitProgress(current: 200, total: 100, percentage: 125)
        await settleAsyncDelivery()
        XCTAssertEqual(scanningProgress(vm)?.reviewedEntries, 100)
        XCTAssertEqual(scanningProgress(vm)?.percentage, 100)

        newOperation.complete(with: .empty)
        oldOperation.complete(with: .empty)
        await newScan.value
        await oldScan.value
    }

    func testPartialResultRetainsConfirmedRowsAndCoverage() async {
        let mock = MockEmeraldEngine()
        let confirmed = makeStorageEntry(
            nodeID: opaqueID("21"),
            label: "Confirmed.mov",
            size: 8_192,
            category: .video
        )
        let partial = makeStorageResult(
            reviewID: opaqueID("31"),
            entries: [confirmed],
            terminal: .partial,
            issueReasons: [.permissionDenied],
            reviewedEntries: 7,
            unavailableEntries: 2,
            skippedEntries: 1
        )
        mock.analyzeDiskResult = .success(partial)
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)

        await vm.startScan(grantID: "grant-a")

        XCTAssertEqual(vm.storageFlowState, .results)
        XCTAssertEqual(vm.currentEntries.map(\.nodeId), [confirmed.nodeId])
        XCTAssertEqual(vm.scanResult?.coverage, partial.coverage)
    }

    func testCategoryFilterPreservesHiddenSelection() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let video = try! XCTUnwrap(vm.currentEntries.first { $0.category == .video })

        vm.toggleSelection(video.nodeId)
        vm.selectedCategory = .documents

        XCTAssertEqual(vm.selectedNodeIDs, [video.nodeId])
        XCTAssertEqual(vm.selectedBytes, 8_192)
        XCTAssertFalse(vm.visibleEntries.contains { $0.nodeId == video.nodeId })
    }

    func testHoverAndKeyboardFocusShareOneHighlightedNode() {
        let vm = SpaceLensViewModel(engine: MockEmeraldEngine())
        let hoverID = opaqueID("41")
        let focusID = opaqueID("42")

        vm.setHoveredNodeID(hoverID)
        XCTAssertEqual(vm.highlightedNodeID, hoverID)
        vm.setKeyboardFocusedNodeID(focusID)
        XCTAssertEqual(vm.highlightedNodeID, focusID)
        vm.setHoveredNodeID(nil)
        XCTAssertNil(vm.highlightedNodeID)
    }

    func testReviewRequiresNonemptyEligibleSelection() async {
        let mock = MockEmeraldEngine()
        let eligible = makeStorageEntry(
            nodeID: opaqueID("51"),
            label: "Eligible",
            size: 100,
            category: .documents
        )
        let ineligible = makeStorageEntry(
            nodeID: opaqueID("52"),
            label: "Protected",
            size: 200,
            category: .documents,
            removable: false
        )
        mock.analyzeDiskResult = .success(makeStorageResult(entries: [eligible, ineligible]))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")

        do { let began = await vm.beginReview(); XCTAssertFalse(began) }
        XCTAssertEqual(vm.storageFlowState, .results)
        vm.toggleSelection(ineligible.nodeId)
        do { let began = await vm.beginReview(); XCTAssertFalse(began) }
        vm.toggleSelection(eligible.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        XCTAssertEqual(vm.storageFlowState, .reviewing)
    }

    func testReviewContainsEverySelectedOpaqueItemAndTotalBytes() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let originalEntries = vm.currentEntries
        let document = try! XCTUnwrap(originalEntries.first { $0.category == .documents })
        let video = try! XCTUnwrap(originalEntries.first { $0.category == .video })

        vm.toggleSelection(video.nodeId)
        vm.toggleSelection(document.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        vm.currentEntries = []

        XCTAssertEqual(vm.reviewPresentation?.grantLabel, "Selected Folder")
        XCTAssertEqual(
            vm.reviewPresentation?.items.map(\.nodeId),
            originalEntries.map(\.nodeId),
            "The review must freeze selected items in current result order, not Set or display-sort order"
        )
        XCTAssertEqual(vm.reviewPresentation?.items.map(\.displayName), ["Report.pdf", "Movie.mov"])
        XCTAssertEqual(vm.reviewPresentation?.items.map(\.category), [.documents, .video])
        XCTAssertEqual(vm.reviewPresentation?.items.map(\.size), [4_096, 8_192])
        XCTAssertEqual(vm.reviewPresentation?.totalBytes, 12_288)
    }

    func testReviewCancelPerformsNoCleanup() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let selectedID = try! XCTUnwrap(vm.currentEntries.first?.nodeId)
        vm.toggleSelection(selectedID)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }

        vm.cancelReview()

        XCTAssertEqual(mock.storageCleanupInvocations, 0)
        XCTAssertEqual(vm.storageFlowState, .results)
        XCTAssertNil(vm.reviewPresentation)
        XCTAssertEqual(vm.selectedNodeIDs, [selectedID], "Cancel must not silently change the selection")
    }

    func testConfirmSubmitsExactUniqueIDsOnce() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let ids = vm.currentEntries.map(\.nodeId)
        vm.toggleSelection(ids[1])
        vm.toggleSelection(ids[0])
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        let controlled = mock.enqueueControlledStorageCleanup()
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [],
            filesMoved: 0,
            bytesMoved: 0,
            terminal: .rejected
        )

        let firstConfirm = Task { @MainActor in await vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID()) }
        await waitForStorageCleanupInvocation(mock)
        await vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID())

        XCTAssertEqual(mock.storageCleanupInvocations, 1)
        XCTAssertEqual(mock.storageCleanupLastReviewID, String(repeating: "11", count: 24))
        XCTAssertEqual(mock.storageCleanupLastCandidateIDs, ids)
        controlled.release()
        await firstConfirm.value
    }

    func testDoubleConfirmReentryCannotSubmitCleanupTwice() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        vm.toggleSelection(try! XCTUnwrap(vm.currentEntries.first?.nodeId))
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        let controlled = mock.enqueueControlledStorageCleanup()

        let firstConfirm = Task { @MainActor in await vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID()) }
        await waitForStorageCleanupInvocation(mock)
        async let secondConfirm: Void = vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID())
        await secondConfirm

        XCTAssertEqual(mock.storageCleanupInvocations, 1)
        controlled.release()
        await firstConfirm.value
    }

    func testFailedAndNotAttemptedRowsRemainAfterPartialCleanup() async {
        let moved = makeStorageEntry(nodeID: opaqueID("e1"), label: "Moved.pdf", size: 100, category: .documents)
        let failed = makeStorageEntry(nodeID: opaqueID("e2"), label: "Failed.mov", size: 200, category: .video)
        let notAttempted = makeStorageEntry(nodeID: opaqueID("e3"), label: "Waiting.zip", size: 300, category: .archives)
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(makeStorageResult(entries: [moved, failed, notAttempted]))
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [
                cleanupItem(moved, terminal: .movedToTrash),
                cleanupItem(failed, terminal: .failed),
                cleanupItem(notAttempted, terminal: .notAttempted),
            ],
            filesMoved: 1,
            bytesMoved: moved.size,
            terminal: .partial
        )
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        [moved, failed, notAttempted].forEach { vm.toggleSelection($0.nodeId) }
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }

        await vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID())

        XCTAssertEqual(vm.currentEntries.map(\.nodeId), [failed.nodeId, notAttempted.nodeId])
        XCTAssertEqual(
            vm.cleanupPresentation?.items.map(\.terminal),
            [.movedToTrash, .failed, .notAttempted]
        )
        XCTAssertEqual(vm.cleanupPresentation?.movedCount, 1)
        XCTAssertEqual(vm.cleanupPresentation?.movedBytes, moved.size)
        XCTAssertEqual(vm.cleanupPresentation?.isCompleteSuccess, false)
        XCTAssertEqual(vm.cleanupPresentation?.requiresFreshReview, true)
    }

    func testSuccessfulRowsDisappearOnlyAfterTypedResult() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let moved = try! XCTUnwrap(vm.currentEntries.first)
        vm.toggleSelection(moved.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [cleanupItem(moved, terminal: .movedToTrash)],
            filesMoved: 1,
            bytesMoved: moved.size,
            terminal: .completed
        )
        let controlled = mock.enqueueControlledStorageCleanup()

        let cleanup = Task { @MainActor in await vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID()) }
        await waitForStorageCleanupInvocation(mock)
        XCTAssertTrue(vm.currentEntries.contains { $0.nodeId == moved.nodeId })

        controlled.release()
        await cleanup.value
        XCTAssertFalse(vm.currentEntries.contains { $0.nodeId == moved.nodeId })
    }

    func testPartialWithMissingItemResultKeepsMissingRowAsNotAttempted() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let moved = vm.currentEntries[0]
        let missing = vm.currentEntries[1]
        vm.toggleSelection(moved.nodeId)
        vm.toggleSelection(missing.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [cleanupItem(moved, terminal: .movedToTrash)],
            filesMoved: 1,
            bytesMoved: moved.size,
            terminal: .partial
        )

        await vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID())

        XCTAssertEqual(vm.currentEntries.map(\.nodeId), [missing.nodeId])
        XCTAssertEqual(
            vm.cleanupPresentation?.items.first { $0.candidateID == missing.nodeId }?.terminal,
            .notAttempted
        )
        XCTAssertEqual(vm.cleanupPresentation?.isCompleteSuccess, false)
    }

    func testRejectedCleanupRemovesZeroRowsEvenWithMovedPayload() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let originalIDs = vm.currentEntries.map(\.nodeId)
        let claimedMoved = vm.currentEntries[0]
        vm.toggleSelection(claimedMoved.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [cleanupItem(claimedMoved, terminal: .movedToTrash)],
            filesMoved: 1,
            bytesMoved: claimedMoved.size,
            terminal: .rejected
        )

        await vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID())

        XCTAssertEqual(vm.currentEntries.map(\.nodeId), originalIDs)
        XCTAssertEqual(vm.cleanupPresentation?.movedCount, 0)
        XCTAssertEqual(vm.cleanupPresentation?.movedBytes, 0)
        XCTAssertEqual(vm.cleanupPresentation?.isCompleteSuccess, false)
    }

    func testCompletedDuplicateRequestedRowsCannotReportSuccess() {
        let fixture = cleanupNormalizationFixture()
        let result = FfiStorageCleanupResult(
            items: [
                cleanupItem(fixture.first, terminal: .movedToTrash),
                cleanupItem(fixture.first, terminal: .movedToTrash),
                cleanupItem(fixture.second, terminal: .movedToTrash),
            ],
            filesMoved: 2,
            bytesMoved: 300,
            terminal: .completed
        )

        let presentation = StorageCleanupPresentation(review: fixture.review, result: result)

        XCTAssertEqual(presentation.items.map(\.candidateID), [fixture.first.nodeId, fixture.second.nodeId])
        XCTAssertFalse(presentation.isCompleteSuccess)
        XCTAssertTrue(presentation.requiresFreshReview)
        XCTAssertEqual(presentation.movedCount, 1)
        XCTAssertEqual(presentation.movedBytes, 200)
        XCTAssertTrue(presentation.items[0].receiptUnverified)
    }

    func testCompletedUnknownResultRowCannotReportSuccess() {
        let fixture = cleanupNormalizationFixture()
        let unknown = makeStorageEntry(
            nodeID: opaqueID("e3"),
            label: "Unknown.dat",
            size: 500,
            category: .other
        )
        let result = FfiStorageCleanupResult(
            items: [
                cleanupItem(fixture.first, terminal: .movedToTrash),
                cleanupItem(fixture.second, terminal: .movedToTrash),
                cleanupItem(unknown, terminal: .movedToTrash),
            ],
            filesMoved: 2,
            bytesMoved: 300,
            terminal: .completed
        )

        let presentation = StorageCleanupPresentation(review: fixture.review, result: result)

        XCTAssertEqual(presentation.items.map(\.candidateID), [fixture.first.nodeId, fixture.second.nodeId])
        XCTAssertFalse(presentation.isCompleteSuccess)
        XCTAssertTrue(presentation.requiresFreshReview)
        XCTAssertEqual(presentation.movedCount, 2)
        XCTAssertEqual(presentation.movedBytes, 300)
    }

    func testCompletedMissingRequestedRowCannotReportSuccess() {
        let fixture = cleanupNormalizationFixture()
        let result = FfiStorageCleanupResult(
            items: [cleanupItem(fixture.first, terminal: .movedToTrash)],
            filesMoved: 2,
            bytesMoved: 300,
            terminal: .completed
        )

        let presentation = StorageCleanupPresentation(review: fixture.review, result: result)

        XCTAssertEqual(presentation.items.map(\.terminal), [.movedToTrash, .notAttempted])
        XCTAssertFalse(presentation.isCompleteSuccess)
        XCTAssertTrue(presentation.requiresFreshReview)
        XCTAssertEqual(presentation.movedCount, 1)
        XCTAssertEqual(presentation.movedBytes, 100)
        XCTAssertTrue(presentation.items[1].receiptUnverified)
    }

    func testCompletedAggregateCountMismatchCannotReportSuccess() {
        let fixture = cleanupNormalizationFixture()
        let result = FfiStorageCleanupResult(
            items: [
                cleanupItem(fixture.first, terminal: .movedToTrash),
                cleanupItem(fixture.second, terminal: .movedToTrash),
            ],
            filesMoved: 3,
            bytesMoved: 300,
            terminal: .completed
        )

        let presentation = StorageCleanupPresentation(review: fixture.review, result: result)

        XCTAssertFalse(presentation.isCompleteSuccess)
        XCTAssertTrue(presentation.requiresFreshReview)
        XCTAssertEqual(presentation.movedCount, 2, "Only the two exact item receipts establish moves")
    }

    func testCompletedAggregateBytesMismatchCannotReportSuccess() {
        let fixture = cleanupNormalizationFixture()
        let result = FfiStorageCleanupResult(
            items: [
                cleanupItem(fixture.first, terminal: .movedToTrash),
                cleanupItem(fixture.second, terminal: .movedToTrash),
            ],
            filesMoved: 2,
            bytesMoved: 299,
            terminal: .completed
        )

        let presentation = StorageCleanupPresentation(review: fixture.review, result: result)

        XCTAssertFalse(presentation.isCompleteSuccess)
        XCTAssertTrue(presentation.requiresFreshReview)
        XCTAssertEqual(presentation.movedBytes, 300, "Known item receipts, not contradictory aggregate bytes")
    }

    func testCompletedResultItemByteSumMismatchCannotReportSuccess() {
        let fixture = cleanupNormalizationFixture()
        let result = FfiStorageCleanupResult(
            items: [
                cleanupItem(fixture.first, terminal: .movedToTrash),
                FfiStorageCleanupItemResult(
                    candidateId: fixture.second.nodeId,
                    safeLabel: fixture.second.displayName,
                    bytes: 199,
                    terminal: .movedToTrash
                ),
            ],
            filesMoved: 2,
            bytesMoved: 300,
            terminal: .completed
        )

        let presentation = StorageCleanupPresentation(review: fixture.review, result: result)

        XCTAssertFalse(presentation.isCompleteSuccess)
        XCTAssertTrue(presentation.requiresFreshReview)
    }

    func testCompletedPerItemBytesMismatchCannotReportSuccess() {
        let fixture = cleanupNormalizationFixture()
        let result = FfiStorageCleanupResult(
            items: [
                FfiStorageCleanupItemResult(
                    candidateId: fixture.first.nodeId,
                    safeLabel: fixture.first.displayName,
                    bytes: 99,
                    terminal: .movedToTrash
                ),
                FfiStorageCleanupItemResult(
                    candidateId: fixture.second.nodeId,
                    safeLabel: fixture.second.displayName,
                    bytes: 201,
                    terminal: .movedToTrash
                ),
            ],
            filesMoved: 2,
            bytesMoved: 300,
            terminal: .completed
        )

        let presentation = StorageCleanupPresentation(review: fixture.review, result: result)

        XCTAssertFalse(presentation.isCompleteSuccess)
        XCTAssertTrue(presentation.requiresFreshReview)
        XCTAssertEqual(presentation.movedCount, 0)
        XCTAssertTrue(presentation.items.allSatisfy(\.receiptUnverified))
    }

    func testMalformedReceiptCannotRemoveRowOrInflateLegacySuccess() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let item = try! XCTUnwrap(vm.currentEntries.first { $0.category == .documents })
        vm.toggleSelection(item.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        let receipt = cleanupItem(item, terminal: .movedToTrash)
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [receipt, receipt], filesMoved: 2, bytesMoved: item.size * 2, terminal: .completed
        )
        await vm.confirmMoveToTrash(confirmationID: vm.reviewPresentation?.id ?? UUID())
        XCTAssertTrue(vm.currentEntries.contains { $0.nodeId == item.nodeId })
        XCTAssertEqual(vm.cleanupPresentation?.movedCount, 0)
        XCTAssertEqual(vm.cleanupResult?.filesDeleted, 0)
        XCTAssertEqual(vm.cleanupResult?.logicalBytesRemoved, 0)
        XCTAssertFalse(vm.cleanupResult?.errors.isEmpty ?? true)
        XCTAssertFalse(vm.cleanupSucceededFully)
    }

    func testReceiptByteOverflowIsUnknownNotZeroByteSuccess() {
        let first = makeStorageEntry(nodeID: opaqueID("e1"), label: "A", size: .max, category: .other)
        let second = makeStorageEntry(nodeID: opaqueID("e2"), label: "B", size: 1, category: .other)
        let review = StorageReviewPresentation(grantLabel: "Fixture", items: [first, second], totalBytes: 0)
        let result = FfiStorageCleanupResult(
            items: [cleanupItem(first, terminal: .movedToTrash), cleanupItem(second, terminal: .movedToTrash)],
            filesMoved: 2, bytesMoved: 0, terminal: .completed
        )
        let presentation = StorageCleanupPresentation(review: review, result: result)
        XCTAssertEqual(presentation.movedCount, 2)
        XCTAssertFalse(presentation.movedBytesVerified)
        XCTAssertFalse(presentation.isCompleteSuccess)
    }

    func testCleanupPartialKeepsFailedRowsVisible() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let document = try! XCTUnwrap(vm.currentEntries.first { $0.category == .documents })
        let video = try! XCTUnwrap(vm.currentEntries.first { $0.category == .video })
        vm.toggleSelection(document.nodeId)
        vm.toggleSelection(video.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [
                FfiStorageCleanupItemResult(
                    candidateId: document.nodeId,
                    safeLabel: document.displayName,
                    bytes: document.size,
                    terminal: .movedToTrash
                ),
                FfiStorageCleanupItemResult(
                    candidateId: video.nodeId,
                    safeLabel: video.displayName,
                    bytes: 0,
                    terminal: .failed
                ),
            ],
            filesMoved: 1,
            bytesMoved: document.size,
            terminal: .partial
        )

        await vm.executeCleanup(confirmationID: vm.reviewPresentation?.id ?? UUID())

        XCTAssertEqual(vm.storageFlowState, .result)
        XCTAssertEqual(vm.currentEntries.map(\.nodeId), [video.nodeId])
        XCTAssertEqual(vm.cleanupItemResults[video.nodeId]?.terminal, .failed)
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
        XCTAssertFalse(vm.cleanupSucceededFully)
    }

    func testRequestDeleteWhileReviewingKeepsOriginalTargetAndCleanupSnapshot() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let original = try! XCTUnwrap(vm.currentEntries.first { $0.category == .documents })
        let replacement = try! XCTUnwrap(vm.currentEntries.first { $0.category == .video })
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [FfiStorageCleanupItemResult(
                candidateId: original.nodeId,
                safeLabel: original.displayName,
                bytes: original.size,
                terminal: .movedToTrash
            )],
            filesMoved: 1,
            bytesMoved: original.size,
            terminal: .completed
        )

        await vm.requestDelete(original)
        await vm.requestDelete(replacement)

        XCTAssertEqual(vm.selectedEntry?.nodeId, original.nodeId)
        XCTAssertEqual(vm.selectedNodeIDs, [original.nodeId])
        XCTAssertTrue(vm.showDeleteConfirmation)

        await vm.executeCleanup(confirmationID: vm.reviewPresentation?.id ?? UUID())

        XCTAssertEqual(mock.storageCleanupLastCandidateIDs, [original.nodeId])
        XCTAssertEqual(vm.currentEntries.map(\.nodeId), [replacement.nodeId])
    }

    func testRequestDeleteDuringActiveScanCannotRecreateSelectionOrTarget() async {
        let mock = MockEmeraldEngine()
        let leaf = makeStorageEntry(
            nodeID: opaqueID("d1"),
            label: "Leaf",
            size: 100,
            category: .documents
        )
        let folder = makeStorageEntry(
            nodeID: opaqueID("d2"),
            label: "Folder",
            size: 200,
            category: .other,
            folderCount: 1
        )
        mock.analyzeDiskResult = .success(makeStorageResult(entries: [leaf, folder]))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let operation = mock.enqueueControlledAnalyzeDisk()
        let scan = Task { @MainActor in await vm.drillDown(folder) }
        await waitForAnalyzeInvocations(mock, count: 2)

        await vm.requestDelete(leaf)

        XCTAssertNotNil(scanningProgress(vm))
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
        XCTAssertNil(vm.selectedEntry)
        XCTAssertFalse(vm.showDeleteConfirmation)

        operation.complete(with: .empty)
        await scan.value
    }

    func testRequestDeleteDuringExecutionCannotRecreateSelectionOrTarget() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let original = try! XCTUnwrap(vm.currentEntries.first { $0.category == .documents })
        let replacement = try! XCTUnwrap(vm.currentEntries.first { $0.category == .video })
        await vm.requestDelete(original)
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [FfiStorageCleanupItemResult(
                candidateId: original.nodeId,
                safeLabel: original.displayName,
                bytes: original.size,
                terminal: .movedToTrash
            )],
            filesMoved: 1,
            bytesMoved: original.size,
            terminal: .completed
        )
        let operation = mock.enqueueControlledStorageCleanup()
        let cleanup = Task { @MainActor in await vm.executeCleanup(confirmationID: vm.reviewPresentation?.id ?? UUID()) }
        await waitForStorageCleanupInvocation(mock)

        await vm.requestDelete(replacement)

        XCTAssertEqual(vm.storageFlowState, .executing)
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
        XCTAssertNil(vm.selectedEntry)
        XCTAssertFalse(vm.showDeleteConfirmation)

        operation.release()
        await cleanup.value
    }

    func testPartialCleanupProjectionAccountsForOmittedRequestedItem() async {
        let mock = MockEmeraldEngine.storageFixture()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let completed = try! XCTUnwrap(vm.currentEntries.first { $0.category == .documents })
        let omitted = try! XCTUnwrap(vm.currentEntries.first { $0.category == .video })
        vm.toggleSelection(completed.nodeId)
        vm.toggleSelection(omitted.nodeId)
        do { let began = await vm.beginReview(); XCTAssertTrue(began) }
        mock.storageCleanupResult = FfiStorageCleanupResult(
            items: [FfiStorageCleanupItemResult(
                candidateId: completed.nodeId,
                safeLabel: completed.displayName,
                bytes: completed.size,
                terminal: .movedToTrash
            )],
            filesMoved: 1,
            bytesMoved: completed.size,
            terminal: .partial
        )

        await vm.executeCleanup(confirmationID: vm.reviewPresentation?.id ?? UUID())

        XCTAssertFalse(vm.cleanupSucceededFully)
        XCTAssertEqual(vm.cleanupResult?.plannedFiles, 2)
        XCTAssertFalse(vm.cleanupResult?.errors.isEmpty ?? true)
        XCTAssertEqual(vm.currentEntries.map(\.nodeId), [omitted.nodeId])
        XCTAssertEqual(vm.storageCleanupResult?.terminal, .partial)
    }

    // MARK: - Adversarial generation and authority coverage

    func testLateResultFromOldScanCannotOverwriteCurrentRows() async {
        let mock = MockEmeraldEngine()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        let oldOperation = mock.enqueueControlledAnalyzeDisk()
        let oldScan = Task { @MainActor in await vm.startScan(grantID: "grant-a") }
        await waitForAnalyzeInvocations(mock, count: 1)
        let newOperation = mock.enqueueControlledAnalyzeDisk()
        let newScan = Task { @MainActor in await vm.startScan(grantID: "grant-b") }
        await waitForAnalyzeInvocations(mock, count: 2)
        let current = makeStorageEntry(nodeID: opaqueID("61"), label: "Current", size: 1, category: .other)
        let stale = makeStorageEntry(nodeID: opaqueID("62"), label: "Stale", size: 2, category: .other)

        newOperation.complete(with: makeStorageResult(reviewID: opaqueID("63"), entries: [current]))
        await newScan.value
        oldOperation.complete(with: makeStorageResult(reviewID: opaqueID("64"), entries: [stale]))
        await oldScan.value

        XCTAssertEqual(vm.currentEntries.map(\.nodeId), [current.nodeId])
        XCTAssertEqual(vm.scanResult?.reviewId, opaqueID("63"))
    }

    func testLateErrorFromOldScanCannotOverwriteCurrentState() async {
        struct LateFailure: LocalizedError { var errorDescription: String? { "late failure" } }
        let mock = MockEmeraldEngine()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        let oldOperation = mock.enqueueControlledAnalyzeDisk()
        let oldScan = Task { @MainActor in await vm.startScan(grantID: "grant-a") }
        await waitForAnalyzeInvocations(mock, count: 1)
        mock.analyzeDiskResult = .success(makeStorageResult(reviewID: opaqueID("71"), entries: []))

        await vm.startScan(grantID: "grant-b")
        oldOperation.fail(with: LateFailure())
        await oldScan.value

        XCTAssertEqual(vm.storageFlowState, .results)
        XCTAssertEqual(vm.scanResult?.reviewId, opaqueID("71"))
    }

    func testCancelBeforeResultRejectsLateMutation() async {
        let mock = MockEmeraldEngine()
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        let operation = mock.enqueueControlledAnalyzeDisk()
        let scan = Task { @MainActor in await vm.startScan(grantID: "grant-a") }
        await waitForAnalyzeInvocations(mock, count: 1)

        vm.cancelScan()
        operation.emitProgress(current: 100, total: 100, percentage: 100)
        operation.complete(with: makeStorageResult(entries: [
            makeStorageEntry(nodeID: opaqueID("81"), label: "Late", size: 1, category: .other)
        ]))
        await scan.value

        XCTAssertEqual(vm.storageFlowState, .idle(grantID: "grant-a"))
        XCTAssertTrue(vm.currentEntries.isEmpty)
    }

    func testReviewCannotInterruptActiveScan() async {
        let folder = makeStorageEntry(
            nodeID: opaqueID("82"),
            label: "Folder",
            size: 1,
            category: .other,
            folderCount: 1
        )
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(makeStorageResult(entries: [folder]))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")
        let operation = mock.enqueueControlledAnalyzeDisk()
        let drill = Task { @MainActor in await vm.drillDown(folder) }
        await waitForAnalyzeInvocations(mock, count: 2)

        vm.toggleSelection(folder.nodeId)

        do { let began = await vm.beginReview(); XCTAssertFalse(began) }
        XCTAssertTrue(vm.selectedNodeIDs.isEmpty)
        XCTAssertNotNil(scanningProgress(vm))
        operation.complete(with: .empty)
        await drill.value
    }

    func testCancelledBreadcrumbScanClearsExpiredAuthorityAndRows() async {
        let current = makeStorageEntry(
            nodeID: opaqueID("83"),
            label: "Current",
            size: 1,
            category: .documents
        )
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(makeStorageResult(entries: [current]))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        // The level's review is no longer remembered: navigation asks the engine again.
        vm.shownLevelLifetime = .zero
        await vm.startScan(grantID: "grant-a")
        vm.breadcrumbs = [
            .init(name: "Root", nodeID: opaqueID("84"), reviewID: opaqueID("85")),
            .init(name: "Child", nodeID: opaqueID("86"), reviewID: opaqueID("87")),
        ]
        let operation = mock.enqueueControlledAnalyzeDisk()
        let navigation = Task { @MainActor in await vm.navigateBack() }
        await waitForAnalyzeInvocations(mock, count: 2)

        vm.cancelScan()

        XCTAssertEqual(vm.breadcrumbs.last?.reviewID, "")
        XCTAssertTrue(vm.currentEntries.isEmpty)
        operation.complete(with: .empty)
        await navigation.value
    }

    func testSelectionRequiresExactCurrentRemovableOpaqueNodeID() async {
        let firstID = opaqueID("91")
        let secondID = opaqueID("92")
        let mock = MockEmeraldEngine()
        mock.analyzeDiskResult = .success(makeStorageResult(entries: [
            makeStorageEntry(nodeID: firstID, label: "Duplicate", size: 1_024, category: .documents),
            makeStorageEntry(nodeID: secondID, label: "Duplicate", size: 2_048, category: .documents, removable: false),
        ]))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        await vm.startScan(grantID: "grant-a")

        vm.toggleSelection("Duplicate")
        vm.toggleSelection(opaqueID("93"))
        vm.toggleSelection(secondID)
        vm.toggleSelection(firstID)

        XCTAssertEqual(vm.selectedNodeIDs, [firstID])
        XCTAssertEqual(vm.selectedBytes, 1_024)
    }

    func testBreadcrumbNavigationReplacesExpiredReviewAuthority() async {
        let rootReview = opaqueID("a1")
        let childReview = opaqueID("a2")
        let refreshedRootReview = opaqueID("a3")
        let nextChildReview = opaqueID("a4")
        let folder = makeStorageEntry(
            nodeID: opaqueID("a5"),
            label: "Folder",
            size: 1_024,
            category: .documents,
            folderCount: 1
        )
        let mock = MockEmeraldEngine()
        mock.enqueueAnalyzeDisk(result: .success(makeStorageResult(reviewID: rootReview, entries: [folder])))
        mock.enqueueAnalyzeDisk(result: .success(makeStorageResult(
            currentNodeID: folder.nodeId,
            label: folder.displayName,
            reviewID: childReview,
            entries: []
        )))
        mock.enqueueAnalyzeDisk(result: .success(makeStorageResult(reviewID: refreshedRootReview, entries: [folder])))
        mock.enqueueAnalyzeDisk(result: .success(makeStorageResult(
            currentNodeID: folder.nodeId,
            label: folder.displayName,
            reviewID: nextChildReview,
            entries: []
        )))
        let vm = SpaceLensViewModel(engine: mock, selectedStorage: mock)
        // The level's review is no longer remembered: navigation asks the engine again.
        vm.shownLevelLifetime = .zero
        await vm.startScan(grantID: "grant-a")
        await vm.drillDown(folder)
        XCTAssertEqual(mock.analyzeDiskLastSourceReviewID, rootReview)
        XCTAssertEqual(vm.breadcrumbs.last?.reviewID, childReview)

        await vm.navigateBack()
        XCTAssertNil(mock.analyzeDiskLastSourceReviewID)
        XCTAssertEqual(mock.analyzeDiskLastPath, "grant-a")
        XCTAssertEqual(vm.breadcrumbs.last?.reviewID, refreshedRootReview)
        await vm.drillDown(folder)

        XCTAssertEqual(mock.analyzeDiskLastSourceReviewID, refreshedRootReview)
        XCTAssertEqual(vm.breadcrumbs.last?.reviewID, nextChildReview)
    }

    // MARK: - Static helpers

    func testFolderName_lastPathComponent() {
        XCTAssertEqual(SpaceLensViewModel.folderName(for: "/Users/me/Documents"), "Documents")
        XCTAssertEqual(SpaceLensViewModel.folderName(for: "/Users/me"), "me")
        XCTAssertEqual(SpaceLensViewModel.folderName(for: "/"), "/")
    }

    func testFormatCount_localeAware() {
        XCTAssertEqual(SpaceLensViewModel.formatCount(0),    "0")
        XCTAssertEqual(SpaceLensViewModel.formatCount(1),    "1")
        // 1234 -> some locale-aware grouped form ("1,234" in en_US).
        // The test asserts non-empty + non-bare to avoid coupling
        // to a specific locale's grouping separator.
        let formatted = SpaceLensViewModel.formatCount(1234)
        XCTAssertNotEqual(formatted, "1234",
                          "formatCount must apply locale-aware grouping — bare digit run is the un-formatted fallback")
    }

    func testPercentage_zeroTotal_returnsZero() {
        XCTAssertEqual(SpaceLensViewModel.percentage(of: 100, in: 0), 0.0,
                       "Zero total must return 0% — leaking a div-by-zero into the UI would render NaN bars")
    }

    func testPercentage_basicMath() {
        XCTAssertEqual(SpaceLensViewModel.percentage(of: 50, in: 200), 25.0)
    }

    // MARK: - Fixture helpers

    private func makeEntry(path: String, size: UInt64, depth: UInt8, files: UInt64, folders: UInt64) -> FfiDiskUsageEntry {
        FfiDiskUsageEntry(fixturePath: path, size: size, fileCount: files, folderCount: folders, depth: depth)
    }

    private func makeResult(
        entries: [FfiDiskUsageEntry],
        totalSize: UInt64,
        totalFiles: UInt64,
        totalFolders: UInt64,
        currentNodeID: String = String(repeating: "44", count: 24),
        currentLabel: String = "Selected Folder"
    ) -> FfiDiskAnalysisResult {
        FfiDiskAnalysisResult(
            currentNodeId: currentNodeID,
            currentLabel: currentLabel,
            reviewId: String(repeating: "11", count: 24),
            entries: entries,
            totalSize: totalSize,
            totalFiles: totalFiles,
            totalFolders: totalFolders,
            categorySummaries: [],
            coverage: FfiStorageCoverage(
                terminal: .completed,
                issueReasons: [],
                reviewedEntries: UInt64(entries.count),
                unavailableEntries: 0,
                skippedEntries: 0
            )
        )
    }

    private func fixtureNodeID(_ value: String) -> String {
        FfiDiskUsageEntry(
            fixturePath: value,
            size: 0,
            fileCount: 0,
            folderCount: 0,
            depth: 1
        ).nodeId
    }

    private func makeStorageEntry(
        nodeID: String,
        label: String,
        size: UInt64,
        category: FfiStorageCategory,
        removable: Bool = true,
        folderCount: UInt64 = 0
    ) -> FfiDiskUsageEntry {
        FfiDiskUsageEntry(
            nodeId: nodeID,
            displayName: label,
            locationLabel: "Selected Folder",
            size: size,
            fileCount: folderCount == 0 ? 1 : 0,
            folderCount: folderCount,
            depth: 1,
            kind: folderCount == 0 ? .file : .folder,
            category: category,
            removable: removable, sharedContent: nil
        )
    }

    private func makeStorageResult(
        currentNodeID: String = String(repeating: "44", count: 24),
        label: String = "Selected Folder",
        reviewID: String = String(repeating: "11", count: 24),
        entries: [FfiDiskUsageEntry],
        terminal: FfiScanTerminal = .completed,
        issueReasons: [FfiScanIssueReason] = [],
        reviewedEntries: UInt64? = nil,
        unavailableEntries: UInt64 = 0,
        skippedEntries: UInt64 = 0
    ) -> FfiDiskAnalysisResult {
        FfiDiskAnalysisResult(
            currentNodeId: currentNodeID,
            currentLabel: label,
            reviewId: reviewID,
            entries: entries,
            totalSize: entries.reduce(0) { $0 + $1.size },
            totalFiles: entries.reduce(0) { $0 + $1.fileCount },
            totalFolders: entries.reduce(0) { $0 + $1.folderCount },
            categorySummaries: [],
            coverage: FfiStorageCoverage(
                terminal: terminal,
                issueReasons: issueReasons,
                reviewedEntries: reviewedEntries ?? UInt64(entries.count),
                unavailableEntries: unavailableEntries,
                skippedEntries: skippedEntries
            )
        )
    }

    private func cleanupItem(
        _ entry: FfiDiskUsageEntry,
        terminal: FfiStorageCleanupItemTerminal
    ) -> FfiStorageCleanupItemResult {
        FfiStorageCleanupItemResult(
            candidateId: entry.nodeId,
            safeLabel: entry.displayName,
            bytes: terminal == .movedToTrash ? entry.size : 0,
            terminal: terminal
        )
    }

    private func cleanupNormalizationFixture() -> (
        review: StorageReviewPresentation,
        first: FfiDiskUsageEntry,
        second: FfiDiskUsageEntry
    ) {
        let first = makeStorageEntry(
            nodeID: opaqueID("e1"),
            label: "First.dat",
            size: 100,
            category: .other
        )
        let second = makeStorageEntry(
            nodeID: opaqueID("e2"),
            label: "Second.dat",
            size: 200,
            category: .other
        )
        return (
            review: StorageReviewPresentation(
                grantLabel: "Selected Folder",
                items: [first, second],
                totalBytes: 300
            ),
            first: first,
            second: second
        )
    }

    private func opaqueID(_ byte: String) -> String {
        String(repeating: byte, count: 24)
    }

    private func scanningProgress(_ vm: SpaceLensViewModel) -> SpaceLensViewModel.StorageScanProgress? {
        guard case let .scanning(_, progress) = vm.storageFlowState else { return nil }
        return progress
    }

    private func waitForAnalyzeInvocations(_ mock: MockEmeraldEngine, count: Int) async {
        for _ in 0..<10_000 {
            if mock.analyzeDiskInvocations >= count { return }
            await Task.yield()
        }
        XCTFail("Timed out waiting for \(count) Storage analyze invocations")
    }

    private func waitForStorageCleanupInvocation(_ mock: MockEmeraldEngine) async {
        for _ in 0..<10_000 {
            if mock.storageCleanupLastCandidateIDs != nil { return }
            await Task.yield()
        }
        XCTFail("Timed out waiting for Storage cleanup invocation")
    }

    private func settleAsyncDelivery() async {
        for _ in 0..<20 { await Task.yield() }
    }
}
