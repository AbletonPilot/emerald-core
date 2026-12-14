import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``InstallersViewModel``.
///
/// Covers: scan pre-selects only already-installed installers, selection math,
/// safe bulk select, not-installed escalation flag, confirmation gating,
/// cleanup happy path / re-entrancy guard / partial-failure surfacing, restart.
@MainActor
final class InstallersViewModelTests: XCTestCase {

    // MARK: - Scan

    func testStartScan_preSelectsOnlyAlreadyInstalled() async {
        let mock = MockEmeraldEngine()
        mock.scanInstallersResult = .success(
            FfiInstallersResult(
                items: [
                    installer("/D/Slack-4.dmg", 900, matchedApp: "Slack"),
                    installer("/D/Foobar-2.pkg", 500, matchedApp: nil)
                ],
                totalSize: 1400,
                reclaimableSize: 900
            )
        )
        let vm = InstallersViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(mock.scanInstallersInvocations, 1)
        XCTAssertEqual(vm.selectedPaths, ["/D/Slack-4.dmg"], "Only the already-installed installer is pre-selected; the not-found one is left for the user")
        XCTAssertEqual(vm.alreadyInstalledCount, 1)
        XCTAssertEqual(vm.selectedBytesTotal, 900)
        XCTAssertTrue(vm.allInstalledSelected)
    }

    func testStartScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-fda-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.scanInstallersResult = .failure(ScanFailure())
        let vm = InstallersViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .error("Something went wrong. Try again."))
        XCTAssertTrue(vm.items.isEmpty)
    }

    // MARK: - Selection

    func testSelectAllInstalled_neverSelectsNotFoundInstallers() async {
        let vm = await loadedVM([
            installer("/D/Slack-4.dmg", 900, matchedApp: "Slack"),
            installer("/D/Foobar-2.pkg", 500, matchedApp: nil)
        ], reclaimable: 900)

        vm.clearSelection()
        vm.selectAllInstalled()

        XCTAssertEqual(vm.selectedPaths, ["/D/Slack-4.dmg"], "The safe bulk action must never select a not-installed installer")
        XCTAssertFalse(vm.selectionIncludesNotInstalled)
    }

    func testSelectionIncludesNotInstalled_flagsManualSelectionOfUnmatched() async {
        let vm = await loadedVM([
            installer("/D/Slack-4.dmg", 900, matchedApp: "Slack"),
            installer("/D/Foobar-2.pkg", 500, matchedApp: nil)
        ], reclaimable: 900)

        vm.toggleSelection(path: "/D/Foobar-2.pkg") // manually pick the unmatched one
        XCTAssertTrue(vm.selectionIncludesNotInstalled, "Manually selecting an unmatched installer must raise the escalation flag")
    }

    // MARK: - Confirmation gating

    func testFixedPolicyHidesTrashSelectorAndWarnsThatCleanupBypassesTrash() {
        let vm = InstallersViewModel(engine: MockEmeraldEngine())

        XCTAssertFalse(vm.showsTrashSelector)
        XCTAssertTrue(vm.confirmationMessage.localizedCaseInsensitiveContains("bypasses Trash"))
    }

    func testFullLocalizedPermanentCopyIsTruthful() async {
        let vm = await loadedVM([
            installer("/D/Slack-4.dmg", 900, matchedApp: "Slack")
        ], reclaimable: 900)

        XCTAssertTrue(vm.confirmationMessage.localizedCaseInsensitiveContains("1 installer"))
        XCTAssertTrue(vm.confirmationMessage.localizedCaseInsensitiveContains("permanent"))
        XCTAssertTrue(vm.confirmationMessage.localizedCaseInsensitiveContains("bypasses Trash"))

        for copy in [
            vm.confirmationTitle,
            vm.confirmationActionTitle,
            vm.cleanupActionTitle,
            vm.cleaningMessage,
        ] {
            XCTAssertFalse(copy.localizedCaseInsensitiveContains("Trash"))
            XCTAssertTrue(copy.localizedCaseInsensitiveContains("permanent"))
        }
    }

    func testCompletedCopyReportsPermanentDeletionWithoutTrashRecoveryPromise() {
        let vm = InstallersViewModel(engine: MockEmeraldEngine())

        let copy = vm.completedMessage(bytesFreed: 1_024)

        XCTAssertTrue(copy.localizedCaseInsensitiveContains("1 KB"))
        XCTAssertTrue(copy.localizedCaseInsensitiveContains("permanent"))
        XCTAssertFalse(copy.localizedCaseInsensitiveContains("Trash"))
        XCTAssertFalse(copy.localizedCaseInsensitiveContains("moved"))
    }

    func testFailureCopyReportsPermanentDeletionFailureWithoutMovePromise() {
        let vm = InstallersViewModel(engine: MockEmeraldEngine())
        vm.cleanErrors = ["first", "second"]

        let copy = vm.failedCleanupMessage

        XCTAssertNotNil(copy)
        XCTAssertTrue(copy?.localizedCaseInsensitiveContains("2 item") == true)
        XCTAssertTrue(copy?.localizedCaseInsensitiveContains("permanently deleted") == true)
        XCTAssertFalse(copy?.localizedCaseInsensitiveContains("Trash") == true)
        XCTAssertFalse(copy?.localizedCaseInsensitiveContains("moved") == true)
    }

    func testRequestClean_noSelection_doesNotOpenDialog() async {
        let vm = await loadedVM([installer("/D/Slack-4.dmg", 900, matchedApp: "Slack")], reclaimable: 900)
        vm.clearSelection()

        vm.requestClean()

        XCTAssertFalse(vm.showConfirmation)
    }

    // MARK: - Cleanup

    func testExecuteCleanup_success_passesPathsAndReportsActualCount() async {
        let mock = MockEmeraldEngine()
        mock.scanInstallersResult = .success(
            FfiInstallersResult(items: [installer("/D/Slack-4.dmg", 900, matchedApp: "Slack")], totalSize: 900, reclaimableSize: 900)
        )
        mock.cleanInstallersResult = .success(
            FfiInstallersCleanResult(bytesFreed: 900, itemsCleaned: 1, errors: [])
        )
        let vm = InstallersViewModel(engine: mock)
        await vm.startScan()

        await vm.executeCleanup()

        XCTAssertEqual(vm.flowState, .completed(bytesFreed: 900, itemsCleaned: 1))
        XCTAssertEqual(mock.cleanInstallersInvocations, 1)
        XCTAssertEqual(mock.cleanInstallersLastDryRun, false, "Real cleanup must execute, not dry-run")
        XCTAssertEqual(Set(mock.cleanInstallersLastPaths ?? []), ["/D/Slack-4.dmg"])
        XCTAssertTrue(vm.cleanErrors.isEmpty)
    }

    func testExecuteCleanup_reentrancyGuard_dropsSecondConcurrentCleanup() async {
        let mock = MockEmeraldEngine()
        mock.cleanInstallersResult = .success(.empty)
        let vm = InstallersViewModel(engine: mock)
        vm.flowState = .cleaning  // simulate an in-flight cleanup

        await vm.executeCleanup()

        XCTAssertEqual(mock.cleanInstallersInvocations, 0, "Re-entrant cleanup must short-circuit")
    }

    func testExecuteCleanup_surfacesPartialFailureErrors() async {
        let mock = MockEmeraldEngine()
        mock.scanInstallersResult = .success(
            FfiInstallersResult(items: [installer("/D/Slack-4.dmg", 900, matchedApp: "Slack")], totalSize: 900, reclaimableSize: 900)
        )
        mock.cleanInstallersResult = .success(
            FfiInstallersCleanResult(bytesFreed: 0, itemsCleaned: 0, errors: ["/D/Slack-4.dmg: permission denied"])
        )
        let vm = InstallersViewModel(engine: mock)
        await vm.startScan()

        await vm.executeCleanup()

        XCTAssertEqual(vm.flowState, .completed(bytesFreed: 0, itemsCleaned: 0))
        XCTAssertEqual(vm.cleanErrors, ["/D/Slack-4.dmg: permission denied"], "Partial failures must be surfaced, never swallowed")
    }

    // MARK: - Restart

    func testRestartFlow_resetsToIdle() async {
        let vm = await loadedVM([installer("/D/Slack-4.dmg", 900, matchedApp: "Slack")], reclaimable: 900)

        vm.restartFlow()

        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedPaths.isEmpty)
    }

    // MARK: - Fixtures

    private func installer(_ path: String, _ size: UInt64, matchedApp: String?) -> FfiInstallerItem {
        FfiInstallerItem(path: path, size: size, kind: "dmg", ageDays: 10, matchedApp: matchedApp)
    }

    private func loadedVM(_ items: [FfiInstallerItem], reclaimable: UInt64) async -> InstallersViewModel {
        let mock = MockEmeraldEngine()
        let total = items.reduce(UInt64(0)) { $0 + $1.size }
        mock.scanInstallersResult = .success(
            FfiInstallersResult(items: items, totalSize: total, reclaimableSize: reclaimable)
        )
        let vm = InstallersViewModel(engine: mock)
        await vm.startScan()
        return vm
    }
}
