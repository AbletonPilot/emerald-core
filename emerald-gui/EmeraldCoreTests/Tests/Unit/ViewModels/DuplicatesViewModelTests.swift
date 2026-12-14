import Foundation
import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``DuplicatesViewModel``.
///
/// Covers: scan success (auto-select non-best paths + auto-expand
/// first 3 groups + minSizeBytes propagation), scan failure, cleanup
/// success/failure, selection helpers, restart.
@MainActor
final class DuplicatesViewModelTests: XCTestCase {

    func testEmptyResultMessageStatesTheSizeThresholdInsteadOfClaimingNoDuplicates() {
        // Files below the threshold are never compared, so an empty result must
        // not read as "no duplicates at all".
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        vm.minSizeMB = 1
        XCTAssertTrue(vm.emptyResultMessage.contains(vm.minimumSizeDisplayValue))
        XCTAssertFalse(vm.emptyResultMessage.localizedCaseInsensitiveContains("well organized"))
    }

    private let grantID = "opaque-folder-grant"

    /// 1 MB found little and 1 GB (reachable by hand-off from Large & Old Files) found
    /// nothing in a real folder; 10 MB is the starting point, and the result names it.
    func testDefaultMinimumSizeIsTenMegabytesAndTheResultNamesWhatWasCompared() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        XCTAssertEqual(vm.minSizeMB, 10)
        XCTAssertEqual(vm.minimumSizeBytes, 10_000_000)
        XCTAssertEqual(vm.comparedCriterion, "Compared files of 10 MB or larger")
        vm.minSizeMB = 0
        XCTAssertEqual(vm.comparedCriterion, "Compared files of every size")
    }

    func testMinimumSizeStopsAreRoundAmountsInFinderUnits() {
        XCTAssertEqual(DuplicatesViewModel.minimumSizeStops, [0, 1, 10, 50, 100, 500, 1000])
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        let labels = DuplicatesViewModel.minimumSizeStops.map { megabytes -> String in
            vm.minSizeMB = megabytes
            return vm.minimumSizeDisplayValue
        }
        XCTAssertEqual(labels, [String(localized: "duplicates.minSize.all"),
                                UInt64(1_000_000).formattedBytes, UInt64(10_000_000).formattedBytes,
                                UInt64(50_000_000).formattedBytes, UInt64(100_000_000).formattedBytes,
                                UInt64(500_000_000).formattedBytes, UInt64(1_000_000_000).formattedBytes])
    }

    /// The bytes the scanner gets are exactly the amount the label shows (1 MB = 1,000,000 bytes,
    /// as Finder counts); "All" still skips empty files, which are never copies of anything.
    func testEveryStopReachesTheScannerAsTheBytesItShows() async {
        let mock = MockEmeraldEngine()
        mock.findDuplicatesResult = .success(.empty)
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        var sent: [UInt64] = []
        for megabytes in DuplicatesViewModel.minimumSizeStops {
            vm.minSizeMB = megabytes
            await vm.startScan(grantID: grantID)
            sent.append(mock.findDuplicatesLastMinSizeBytes ?? 0)
            XCTAssertTrue(vm.selectedCandidateIds.isEmpty)
        }
        XCTAssertEqual(sent, [1, 1_000_000, 10_000_000, 50_000_000, 100_000_000, 500_000_000, 1_000_000_000])
    }

    func testPreflightExplainsStagedScanKeeperSelectionAndTrashTruth() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())

        let noGrant = vm.preflightConfiguration(
            accessState: .notRequested,
            selectedFolderName: nil
        )
        XCTAssertEqual(noGrant.accessibilityPrefix, "duplicates")
        XCTAssertEqual(noGrant.scopeItems.map(\.id), ["selectedFolder", "stagedScan", "minimumSize"])
        XCTAssertEqual(noGrant.safetyItems.map(\.id), ["visibleKeeper", "explicitSelection", "trashRecovery"])
        XCTAssertEqual(noGrant.workflowSteps.map(\.id), ["choose", "compare", "review"])
        XCTAssertEqual(noGrant.statusTitle, "Choose a folder")
        XCTAssertEqual(noGrant.statusDetail, "No folder selected")
        XCTAssertTrue(noGrant.safetyItems.allSatisfy { $0.tone == .neutral })

        vm.minSizeMB = 10
        let granted = vm.preflightConfiguration(
            accessState: .granted,
            selectedFolderName: "Photos"
        )
        XCTAssertEqual(granted.scopeItems.first?.detail, "Photos")
        XCTAssertEqual(granted.scopeItems.last?.detail, "Files smaller than 10 MB are skipped.")
        XCTAssertEqual(granted.statusTitle, "Ready to scan")
        XCTAssertEqual(granted.statusDetail, "Photos")

        let denied = vm.preflightConfiguration(
            accessState: .denied,
            selectedFolderName: nil
        )
        XCTAssertEqual(denied.statusTitle, "Folder access needed")
        XCTAssertEqual(denied.scopeItems.first?.tone, .warning)
    }

    func testUITestLaunchArgumentsExerciseOpaqueKeeperAndTrashFixture() async throws {
        let vm = DuplicatesViewModel.makeDefault(
            arguments: ["EmeraldCore", "-uiTestTask4Fixture", "YES"]
        )
        XCTAssertTrue(vm.isUITestFixtureReady)

        await vm.startScan(grantID: grantID)

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.selectedCandidateIds.isEmpty)
        let candidates = try XCTUnwrap(vm.scanResult?.groups.first?.candidates)
        XCTAssertEqual(candidates.filter(\.isKeeper).count, 1)
        let removable = try XCTUnwrap(candidates.first { !$0.isKeeper })
        vm.toggleSelection(candidateId: removable.candidateId)
        vm.requestClean()
        await vm.executeCleanup(confirmationID: try XCTUnwrap(vm.confirmation?.id))

        XCTAssertEqual(vm.cleanupResult?.mode, .trash)
        XCTAssertEqual(vm.cleanupResult?.filesDeleted, 1)
        XCTAssertEqual(vm.flowState, .completed(filesDeleted: 1, bytesFreed: 4_096, errors: []))
    }

    // MARK: - startScan

    func testStartScan_success_landsInLoadedWithNoSelection() async {
        let mock = MockEmeraldEngine()
        let group1 = makeGroup(paths: ["/a/best.txt", "/a/dup1.txt", "/a/dup2.txt"], best: "/a/best.txt", size: 1_000)
        let group2 = makeGroup(paths: ["/b/keep.txt", "/b/copy.txt"], best: "/b/keep.txt", size: 500)
        mock.findDuplicatesResult = .success(makeScanResult(groups: [group1, group2]))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)

        await vm.startScan(grantID: grantID)

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.groups.count, 2)
        XCTAssertTrue(vm.selectedCandidateIds.isEmpty, "duplicate review requires explicit user selection")
        XCTAssertEqual(mock.findDuplicatesInvocations, 1)
        XCTAssertEqual(mock.findDuplicatesLastGrantID, grantID)
        XCTAssertNotNil(mock.findDuplicatesLastCancelToken)
    }

    func testStartScan_autoExpandsFirstThreeGroups() async {
        let mock = MockEmeraldEngine()
        let groups = (0..<5).map { i in
            makeGroup(paths: ["/g\(i)/best", "/g\(i)/dup"], best: "/g\(i)/best", size: 100)
        }
        mock.findDuplicatesResult = .success(makeScanResult(groups: groups))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)

        await vm.startScan(grantID: grantID)

        XCTAssertEqual(vm.expandedGroups, [0, 1, 2], "First 3 groups must auto-expand so the user immediately sees what duplicates exist")
    }

    func testStartScan_propagatesMinSizeBytes() async {
        let mock = MockEmeraldEngine()
        mock.findDuplicatesResult = .success(.empty)
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        vm.minSizeMB = 10

        await vm.startScan(grantID: grantID)

        XCTAssertEqual(mock.findDuplicatesLastMinSizeBytes, 10_000_000, "minSizeMB slider value must reach the engine in bytes, not MB")
    }

    func testStartScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-permission-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.findDuplicatesResult = .failure(ScanFailure())
        let vm = DuplicatesViewModel(selectedDuplicates: mock)

        await vm.startScan(grantID: grantID)

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, "The scan didn’t finish. Try again, or choose the folder again.")
            XCTAssertFalse(message.contains("stub-permission-denied"), "Rust error details must remain private")
        } else {
            XCTFail("Expected .error state, got \(vm.flowState)")
        }
    }

    // MARK: - Selection helpers

    func testToggleSelection_addsThenRemovesPath() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        vm.scanResult = makeScanResult(groups: [
            makeGroup(paths: ["/tmp/keep.txt", "/tmp/file.txt"], best: "/tmp/keep.txt", size: 1)
        ])

        vm.toggleSelection(candidateId: "/tmp/file.txt")
        XCTAssertEqual(vm.selectedCandidateIds, ["/tmp/file.txt"])

        vm.toggleSelection(candidateId: "/tmp/file.txt")
        XCTAssertTrue(vm.selectedCandidateIds.isEmpty)
    }

    func testChooseKeeper_movesTheKeeperAndDropsItFromTheSelection() async {
        let mock = MockEmeraldEngine()
        let original = makeGroup(paths: ["/a/best", "/a/d1", "/a/d2"], best: "/a/best", size: 100)
        mock.findDuplicatesResult = .success(makeScanResult(groups: [original]))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        await vm.startScan(grantID: grantID)
        vm.toggleSelection(candidateId: "/a/d1")
        vm.toggleSelection(candidateId: "/a/d2")
        mock.chooseKeeperResult = .success(makeGroup(paths: ["/a/best", "/a/d1", "/a/d2"], best: "/a/d1", size: 100))

        await vm.chooseKeeper(candidateID: "/a/d1")

        XCTAssertEqual(mock.chooseKeeperCandidateIDs, ["/a/d1"])
        XCTAssertEqual(vm.scanResult?.groups.first?.keeperCandidateId, "/a/d1")
        XCTAssertEqual(vm.selectedCandidateIds, ["/a/d2"], "The new keeper leaves the selection")
        vm.toggleSelection(candidateId: "/a/d1")
        XCTAssertFalse(vm.selectedCandidateIds.contains("/a/d1"), "The keeper can't be selected")
        vm.toggleSelection(candidateId: "/a/best")
        XCTAssertTrue(vm.selectedCandidateIds.contains("/a/best"), "The previous keeper becomes selectable")
    }

    func testChooseKeeper_rejectedByRustRequiresANewScan() async {
        let mock = MockEmeraldEngine()
        mock.findDuplicatesResult = .success(makeScanResult(groups: [
            makeGroup(paths: ["/a/best", "/a/d1"], best: "/a/best", size: 100)
        ]))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        await vm.startScan(grantID: grantID)
        vm.toggleSelection(candidateId: "/a/d1")

        await vm.chooseKeeper(candidateID: "/a/d1")

        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedCandidateIds.isEmpty)
        XCTAssertEqual(vm.flowState, .error(DeletionPolicyPresentation.rescanRequiredMessage))
    }

    func testChooseKeeper_currentKeeperOrUnknownCopyNeverReachesRust() async {
        let mock = MockEmeraldEngine()
        mock.findDuplicatesResult = .success(makeScanResult(groups: [
            makeGroup(paths: ["/a/best", "/a/d1"], best: "/a/best", size: 100)
        ]))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        await vm.startScan(grantID: grantID)

        await vm.chooseKeeper(candidateID: "/a/best")
        await vm.chooseKeeper(candidateID: "/elsewhere")

        XCTAssertTrue(mock.chooseKeeperCandidateIDs.isEmpty)
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testToggleGroupExpansion_addsThenRemovesIndex() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())

        vm.toggleGroupExpansion(2)
        XCTAssertEqual(vm.expandedGroups, [2])

        vm.toggleGroupExpansion(2)
        XCTAssertTrue(vm.expandedGroups.isEmpty)
    }

    func testSelectAllDuplicates_skipsBestPaths() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        vm.scanResult = makeScanResult(groups: [
            makeGroup(paths: ["/a/best", "/a/d1", "/a/d2"], best: "/a/best", size: 100),
            makeGroup(paths: ["/b/best", "/b/d1"], best: "/b/best", size: 200)
        ])

        vm.selectAllDuplicates()

        XCTAssertEqual(vm.selectedCandidateIds, ["/a/d1", "/a/d2", "/b/d1"])
        XCTAssertFalse(vm.selectedCandidateIds.contains("/a/best"), "Keeper capabilities must never be auto-selected")
        XCTAssertFalse(vm.selectedCandidateIds.contains("/b/best"))
    }

    /// Copies an app manages (under a Library folder) are shown but never selected, not even by
    /// Select All or a direct toggle, and the conclusion counts only copies that can be moved.
    func testAppManagedCopiesAreNeverSelectedOrCounted() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        let managed = FfiDuplicateGroup(
            candidates: ["Kontakt", "Kontakt 7", "Kontakt 8"].map { version in
                FfiDuplicateCandidate(candidateId: version, displayName: "K4IR.nkx", locationLabel: "Library",
                                      isKeeper: version == "Kontakt", protected: true,
                                      relativeLocation: "Application Support/Native Instruments/\(version)",
                                      appManaged: true)
            },
            fileCount: 3, fileSize: 500, logicalWastedBytes: 1000, reclaimableCapacity: nil,
            keeperCandidateId: "Kontakt"
        )
        let mine = makeGroup(paths: ["/d/best", "/d/copy"], best: "/d/best", size: 100)
        vm.scanResult = makeScanResult(groups: [managed, mine])

        vm.selectAllDuplicates()
        XCTAssertEqual(vm.selectedCandidateIds, ["/d/copy"])
        vm.toggleSelection(candidateId: "Kontakt 7")
        XCTAssertEqual(vm.selectedCandidateIds, ["/d/copy"])
        XCTAssertEqual(vm.movableBytes, 100, "Only copies that can be moved count")
        XCTAssertTrue(DuplicatesViewModel.isAppManagedOnly(managed))
        XCTAssertFalse(DuplicatesViewModel.isAppManagedOnly(mine))
    }

    /// Overview said "Duplicates 33 MB, review first" for copies inside Git projects, which
    /// Duplicates itself never offers: it gets only the copies that can be moved.
    func testOverviewCountsOnlyCopiesThatCanBeMoved() async {
        let mock = MockEmeraldEngine()
        let inProject = FfiDuplicateGroup(
            candidates: ["keep", "git-copy"].map { id in
                FfiDuplicateCandidate(candidateId: id, displayName: "Packages", locationLabel: "Documents",
                                      isKeeper: id == "keep", protected: true, relativeLocation: "repo",
                                      appManaged: false)
            },
            fileCount: 2, fileSize: 19_000_000, logicalWastedBytes: 19_000_000, reclaimableCapacity: nil,
            keeperCandidateId: "keep"
        )
        var result = makeScanResult(groups: [inProject, makeGroup(paths: ["/d/best", "/d/copy"], best: "/d/best", size: 100)])
        result.notCheckedCount = 2
        mock.findDuplicatesResult = .success(result)
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        var report: OverviewReport?
        vm.onOverviewReport = { report = $0 }

        await vm.startScan(grantID: grantID)

        XCTAssertEqual(report?.items.map(\.bytes), [100])
        XCTAssertEqual(report?.isPartial, true, "files it could not read make the summary partial")
    }

    /// Stage45 (12/1 defect 2-7): the Overview counts a file two tools find once, by its path
    /// under the scanned folder. Duplicates gave the folder's name instead of the copy's folder, so
    /// a copy Large Files also lists was counted twice.
    func testOverviewReportsEachCopyByItsFolderUnderTheScannedOne() async {
        let mock = MockEmeraldEngine()
        let group = FfiDuplicateGroup(
            candidates: ["keep", "copy"].map { id in
                FfiDuplicateCandidate(candidateId: id, displayName: "Interview.mov", locationLabel: "Documents",
                                      isKeeper: id == "keep", protected: false,
                                      relativeLocation: id == "keep" ? "Movies" : "Projects/Archive", appManaged: false)
            },
            fileCount: 2, fileSize: 2_600_000_000, logicalWastedBytes: 2_600_000_000, reclaimableCapacity: nil,
            keeperCandidateId: "keep"
        )
        mock.findDuplicatesResult = .success(makeScanResult(groups: [group]))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        var report: OverviewReport?
        vm.onOverviewReport = { report = $0 }

        await vm.startScan(grantID: grantID)

        XCTAssertEqual(report?.items.map(\.path), ["Projects/Archive/Interview.mov"])
    }

    func testSelectedBytesTotal_sumsByGroupSize() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        vm.scanResult = makeScanResult(groups: [
            makeGroup(paths: ["/a/best", "/a/d1"], best: "/a/best", size: 1_000),
            makeGroup(paths: ["/b/best", "/b/d1", "/b/d2"], best: "/b/best", size: 500)
        ])
        vm.selectedCandidateIds = ["/a/d1", "/b/d1"]

        XCTAssertEqual(vm.selectedBytesTotal, 1_500, "Total must aggregate group fileSize across the selected paths (1000 + 500)")
    }

    func testSelectedReclaimableCapacity_isUnmeasuredForCloneAwareGroup() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        vm.scanResult = makeScanResult(groups: [
            makeGroup(
                paths: ["/a/keep", "/a/clone"],
                best: "/a/keep",
                size: 1_000,
                reclaimableCapacity: nil
            )
        ])
        vm.selectedCandidateIds = ["/a/clone"]

        XCTAssertNil(vm.selectedReclaimableCapacity)
        XCTAssertEqual(vm.selectedLogicalBytesTotal, 1_000)
    }

    func testSelectedLogicalBytesTotal_saturatesInsteadOfOverflowing() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        let group = FfiDuplicateGroup(
            paths: ["/a/keep", "/a/d1", "/a/d2"],
            fileCount: 3,
            fileSize: .max,
            logicalWastedBytes: .max,
            reclaimableCapacity: nil,
            bestPath: "/a/keep"
        )
        vm.scanResult = FfiDuplicateScanResult(
            totalGroups: 1,
            totalWastedSpace: .max,
            totalLogicalWastedSpace: .max,
            totalReclaimableCapacity: nil,
            scanDurationMs: 0,
            metrics: .empty,
            groups: [group]
        )
        vm.selectedCandidateIds = ["/a/d1", "/a/d2"]

        XCTAssertEqual(vm.selectedLogicalBytesTotal, .max)
    }

    func testCancelScan_forwardsCancellationToRustToken() async {
        let mock = MockEmeraldEngine()
        mock.findDuplicatesResult = .success(.empty)
        mock.findDuplicatesBeforeReturn = {
            try? await Task.sleep(nanoseconds: 100_000_000)
        }
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        let scan = Task { await vm.startScan(grantID: grantID) }
        while mock.findDuplicatesInvocations == 0 { await Task.yield() }

        vm.cancelScan()
        XCTAssertEqual(
            vm.flowState,
            .error("The scan was stopped. Nothing was changed."),
            "Cancel must publish a truthful terminal state immediately instead of leaving the UI spinning"
        )
        await scan.value

        XCTAssertTrue(mock.findDuplicatesLastCancelToken?.isCancelled() == true)
    }

    // MARK: - executeCleanup

    func testCleanupWithoutFrozenConfirmationCannotInvokeService() async {
        let mock = MockEmeraldEngine()
        mock.findDuplicatesResult = .success(makeScanResult(groups: [
            makeGroup(paths: ["keeper", "copy"], best: "keeper", size: 8)
        ]))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        await vm.startScan(grantID: grantID)
        vm.selectedCandidateIds = ["copy"]

        await vm.executeCleanup(confirmationID: UUID())

        XCTAssertEqual(mock.cleanupDuplicatesInvocations, 0)
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testOverflowCannotPrepareZeroByteConfirmation() async {
        let mock = MockEmeraldEngine()
        var group = makeGroup(paths: ["keeper", "one", "two"], best: "keeper", size: 1)
        group.fileSize = .max
        var result = makeScanResult(groups: [])
        result.groups = [group]
        result.totalGroups = 1
        mock.findDuplicatesResult = .success(result)
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        await vm.startScan(grantID: grantID)
        vm.selectedCandidateIds = ["one", "two"]
        XCTAssertEqual(vm.selectedBytesTotal, .max)
        vm.requestClean()
        XCTAssertNil(vm.confirmation)
        await vm.executeCleanup(confirmationID: UUID())
        XCTAssertEqual(mock.cleanupDuplicatesInvocations, 0)
    }

    func testExecuteCleanup_success_landsInCompletedWithCounts() async {
        let mock = MockEmeraldEngine()
        mock.cleanupResult = .success(FfiCleanupResult(
            filesDeleted: 3,
            bytesFreed: 2_500,
            errors: [],
            durationSecs: 0.5
        ))
        let groups = [
            makeGroup(paths: ["/a/keep", "/a/d1", "/a/d2"], best: "/a/keep", size: 1_000),
            makeGroup(paths: ["/b/keep", "/b/d1"], best: "/b/keep", size: 500),
        ]
        mock.findDuplicatesResult = .success(makeScanResult(groups: groups))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        await vm.startScan(grantID: grantID)
        vm.selectedCandidateIds = ["/a/d1", "/a/d2", "/b/d1"]

        vm.requestClean()
        await vm.executeCleanup(confirmationID: vm.confirmation?.id ?? UUID())

        if case let .completed(filesDeleted, bytesFreed, errors) = vm.flowState {
            XCTAssertEqual(filesDeleted, 3)
            XCTAssertEqual(bytesFreed, 2_500)
            XCTAssertTrue(errors.isEmpty)
        } else {
            XCTFail("Expected .completed state, got \(vm.flowState)")
        }
        XCTAssertEqual(mock.cleanupDuplicatesInvocations, 1)
        XCTAssertEqual(mock.cleanupDuplicatesLastGrantID, grantID)
        XCTAssertEqual(Set(mock.cleanupDuplicatesLastCandidateIds ?? []), ["/a/d1", "/a/d2", "/b/d1"])
        XCTAssertEqual(mock.cleanupDuplicatesLastOptions?.useTrash, true, "Duplicates move explicit selections to Trash")
        XCTAssertEqual(vm.availableDeletionModes, [.trash])
    }

    func testExecuteCleanup_failure_landsInError() async {
        struct CleanFailure: LocalizedError {
            var errorDescription: String? { "stub-locked-file" }
        }
        let mock = MockEmeraldEngine()
        mock.cleanupResult = .failure(CleanFailure())
        let groups = [
            makeGroup(paths: ["/a/keep", "/a/d1"], best: "/a/keep", size: 1)
        ]
        mock.findDuplicatesResult = .success(makeScanResult(groups: groups))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        await vm.startScan(grantID: grantID)
        vm.selectedCandidateIds = ["/a/d1"]

        vm.requestClean()
        await vm.executeCleanup(confirmationID: vm.confirmation?.id ?? UUID())

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, String(localized: "deletionMode.rescanRequired"))
        } else {
            XCTFail("Expected .error state, got \(vm.flowState)")
        }
    }

    func testFrozenConfirmationCancelReplacementAndReplay() async throws {
        let mock = MockEmeraldEngine()
        mock.findDuplicatesResult = .success(makeScanResult(groups: [
            makeGroup(paths: ["keeper", "copy"], best: "keeper", size: 8)
        ]))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        await vm.startScan(grantID: grantID)
        vm.selectedCandidateIds = ["copy"]
        vm.requestClean()
        let first = try XCTUnwrap(vm.confirmation)
        XCTAssertEqual(first.items.map(\.id), ["copy"])
        XCTAssertEqual(first.logicalBytes, 8)
        vm.cancelConfirmation(id: first.id)
        vm.requestClean()
        let second = try XCTUnwrap(vm.confirmation)
        vm.cancelConfirmation(id: first.id)
        await vm.executeCleanup(confirmationID: first.id)
        XCTAssertEqual(vm.confirmation, second)
        XCTAssertEqual(mock.cleanupDuplicatesInvocations, 0)
        await vm.executeCleanup(confirmationID: second.id)
        await vm.executeCleanup(confirmationID: second.id)
        XCTAssertEqual(mock.cleanupDuplicatesInvocations, 1)
        XCTAssertEqual(mock.cleanupDuplicatesLastCandidateIds, ["copy"])
        XCTAssertTrue(vm.selectedCandidateIds.isEmpty)
        XCTAssertNil(vm.confirmation)
        XCTAssertNil(vm.scanResult)
    }

    func testSelectionRevokeAndRescanInvalidateConfirmation() async throws {
        let mock = MockEmeraldEngine()
        mock.findDuplicatesResult = .success(makeScanResult(groups: [
            makeGroup(paths: ["keeper", "copy"], best: "keeper", size: 8)
        ]))
        let vm = DuplicatesViewModel(selectedDuplicates: mock)
        for change in 0..<3 {
            await vm.startScan(grantID: grantID)
            vm.selectedCandidateIds = ["copy"]
            vm.requestClean()
            let id = try XCTUnwrap(vm.confirmation?.id)
            switch change {
            case 0: vm.selectedCandidateIds = ["keeper"]
            case 1: vm.invalidateAccess()
            default: await vm.startScan(grantID: "replacement-grant")
            }
            await vm.executeCleanup(confirmationID: id)
            XCTAssertNil(vm.confirmation)
            XCTAssertEqual(mock.cleanupDuplicatesInvocations, 0)
        }
        vm.selectedCandidateIds = ["copy", "forged"]
        vm.requestClean()
        XCTAssertNil(vm.confirmation)
    }

    // MARK: - Reset

    func testRestartFlow_clearsResultsSelectionAndExpansion() {
        let vm = DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
        vm.scanResult = makeScanResult(groups: [makeGroup(paths: ["/a", "/b"], best: "/a", size: 100)])
        vm.selectedCandidateIds = ["/b"]
        vm.expandedGroups = [0, 1, 2]
        vm.flowState = .loaded

        vm.restartFlow()

        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedCandidateIds.isEmpty)
        XCTAssertTrue(vm.expandedGroups.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }

    // MARK: - Fixture helpers

    private func makeGroup(
        paths: [String],
        best: String,
        size: UInt64,
        reclaimableCapacity: UInt64? = nil
    ) -> FfiDuplicateGroup {
        FfiDuplicateGroup(
            paths: paths,
            fileCount: UInt64(paths.count),
            fileSize: size,
            logicalWastedBytes: UInt64(paths.count.saturatingSubtractingOne) * size,
            reclaimableCapacity: reclaimableCapacity,
            bestPath: best
        )
    }

    private func makeScanResult(groups: [FfiDuplicateGroup]) -> FfiDuplicateScanResult {
        let wasted = groups.reduce(UInt64(0)) { acc, g in
            acc + UInt64(g.paths.count - 1) * g.fileSize
        }
        return FfiDuplicateScanResult(
            totalGroups: UInt64(groups.count),
            totalWastedSpace: wasted,
            totalLogicalWastedSpace: wasted,
            totalReclaimableCapacity: groups.compactMap(\.reclaimableCapacity).count == groups.count
                ? groups.compactMap(\.reclaimableCapacity).reduce(0, +)
                : nil,
            scanDurationMs: 0,
            metrics: .empty,
            groups: groups
        )
    }
}

private extension Int {
    var saturatingSubtractingOne: Int { Swift.max(self - 1, 0) }
}

final class DuplicatesWorkspaceContractTests: XCTestCase {
    func testEveryWorkspaceKeyExistsInAllSevenLocales() throws {
        let guiRoot = SourceContractResources.root.path
        let featureRoot = URL(fileURLWithPath: guiRoot)
            .appendingPathComponent("EmeraldCore/Features/Files")
        let resources = URL(fileURLWithPath: guiRoot)
            .appendingPathComponent("EmeraldCore/Resources")
        let expression = try NSRegularExpression(
            pattern: #"localized:\s*\"(duplicates\.workspace\.[^\"]+)\""#
        )
        var required: Set<String> = []

        for name in ["DuplicatesView.swift", "DuplicatesViewModel.swift"] {
            let source = try String(
                contentsOf: featureRoot.appendingPathComponent(name),
                encoding: .utf8
            )
            let range = NSRange(source.startIndex..., in: source)
            for match in expression.matches(in: source, range: range) {
                guard let keyRange = Range(match.range(at: 1), in: source) else { continue }
                required.insert(String(source[keyRange]))
            }
        }

        XCTAssertEqual(required.count, 33, "Update the expected contract when workspace copy changes")
        for locale in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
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

    func testDuplicatesUsesWorkspaceInsteadOfGenericIdleHero() throws {
        let guiRoot = SourceContractResources.root.path
        let source = try String(
            contentsOf: URL(fileURLWithPath: guiRoot)
                .appendingPathComponent("EmeraldCore/Features/Files/DuplicatesView.swift"),
            encoding: .utf8
        )

        XCTAssertFalse(source.contains("IdleHero("))
        XCTAssertTrue(source.contains("WorkspacePreflightView("))
        XCTAssertTrue(source.contains("duplicates.scanSettings"))
    }

    func testLoadedDuplicatesWorkspaceHasCommercialHierarchyAndNoHardCodedResultCopy() throws {
        let guiRoot = SourceContractResources.root.path
        let source = try String(
            contentsOf: URL(fileURLWithPath: guiRoot)
                .appendingPathComponent("EmeraldCore/Features/Files/DuplicatesView.swift"),
            encoding: .utf8
        )

        XCTAssertTrue(source.contains("duplicates.results.heading"))
        XCTAssertTrue(source.contains("duplicates.results.primaryMetric"))
        XCTAssertTrue(source.contains("duplicates.results.list"))
        XCTAssertTrue(source.contains("duplicates.results.actionBar"))

        for legacyCopy in [
            "Logical duplicates",
            "After cleanup",
            "Moving selected copies to Trash…",
            "Rust is revalidating each scanned object before staging",
        ] {
            XCTAssertFalse(source.contains(legacyCopy), "Result copy must be localized: \(legacyCopy)")
        }
    }

    func testLoadedResultCopyExistsInAllSevenLocales() throws {
        let required = [
            "duplicates.results.heading",
            "duplicates.results.detail",
            "duplicates.summary.logical",
            "duplicates.capacity.upTo",
            "duplicates.summary.capacityAfterCleanup",
            "duplicates.results.selectedLogical",
            "duplicates.results.noneSelected",
            "duplicates.results.reviewTrash",
            "duplicates.cleaning.detail",
            "duplicates.group.logicalSize",
            "duplicates.capacity.measured",
            "duplicates.capacity.afterCleanup",
        ]
        let guiRoot = SourceContractResources.root.path
        let resources = URL(fileURLWithPath: guiRoot)
            .appendingPathComponent("EmeraldCore/Resources")

        for locale in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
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
}
