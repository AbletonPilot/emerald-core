import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Pure resource-copy verification deliberately remains off `@MainActor`.
/// Binding synchronous disk reads to the application actor made this test the
/// sole full-suite timeout even though the same body completes immediately in
/// isolation.
final class PermanentOperationCopyTests: XCTestCase {
    func testPermanentTransformAndResetCopyNeverPromisesTrashAcrossLocales() throws {
        let guiRoot = SourceContractResources.root.path
        let resources = URL(fileURLWithPath: guiRoot)
            .appendingPathComponent("EmeraldCore/Resources")
        let locales = ["en", "de", "es", "fr", "ja", "ko", "zh-Hans"]
        let forbidden = ["Trash", "Papierkorb", "Papelera", "Corbeille", "ゴミ箱", "휴지통", "废纸篓"]

        for locale in locales {
            let url = resources.appendingPathComponent("\(locale).lproj/Localizable.strings")
            let strings = try String(contentsOf: url, encoding: .utf8)
            let relevant = strings.split(separator: "\n").filter {
                $0.contains("universalBinaries.status.completed") ||
                $0.contains("appReset.status.resetting")
            }.joined(separator: "\n")
            XCTAssertEqual(relevant.split(separator: "\n").count, 2, "missing permanent copy in \(locale)")
            for word in forbidden {
                XCTAssertFalse(relevant.localizedCaseInsensitiveContains(word), "\(locale) still promises Trash: \(relevant)")
            }
        }
    }
}

/// Engine-interaction coverage for ``UniversalBinariesViewModel``.
///
/// Covers: scan pre-selects every (safe) candidate, selection math + reclaimable
/// totals, select-all / clear toggle, confirmation gating, thin happy path /
/// re-entrancy guard / partial-failure (hardened-runtime skip) surfacing,
/// restart, and scan-failure routing.
@MainActor
final class UniversalBinariesViewModelTests: XCTestCase {
    // MARK: - Scan

    func testStartScan_preSelectsAllCandidatesAndSumsReclaimable() async {
        let mock = MockEmeraldEngine()
        mock.scanUniversalBinariesResult = .success(
            FfiUniversalScanResult(
                binaries: [
                    binary("/Applications/Foo.app/Contents/MacOS/Foo", app: "Foo", total: 10_000, reclaimable: 4_000),
                    binary("/Applications/Bar.app/Contents/MacOS/Bar", app: "Bar", total: 6_000, reclaimable: 2_500)
                ],
                totalReclaimable: 6_500
            )
        )
        let vm = UniversalBinariesViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(mock.scanUniversalBinariesInvocations, 1)
        XCTAssertEqual(
            vm.selectedPaths,
            ["/Applications/Foo.app/Contents/MacOS/Foo", "/Applications/Bar.app/Contents/MacOS/Bar"],
            "Every scanned binary is a safe candidate and must be pre-selected"
        )
        XCTAssertTrue(vm.allSelected)
        XCTAssertEqual(vm.selectedReclaimableTotal, 6_500, "Selection total sums the removable-slice bytes, not on-disk totals")
        XCTAssertEqual(vm.totalReclaimable, 6_500)
    }

    func testStartScan_empty_landsLoadedWithNoSelection() async {
        let mock = MockEmeraldEngine()
        mock.scanUniversalBinariesResult = .success(.empty)
        let vm = UniversalBinariesViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertTrue(vm.isEmpty)
        XCTAssertTrue(vm.selectedPaths.isEmpty)
        XCTAssertFalse(vm.allSelected, "allSelected must be false when there is nothing to select")
    }

    func testStartScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-scan-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.scanUniversalBinariesResult = .failure(ScanFailure())
        let vm = UniversalBinariesViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .error("stub-scan-denied"))
        XCTAssertTrue(vm.binaries.isEmpty)
    }

    // MARK: - Selection

    func testToggleAndClearAndSelectAll() async {
        let vm = await loadedVM([
            binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4),
            binary("/A/Bar", app: "Bar", total: 6, reclaimable: 2)
        ], totalReclaimable: 6)

        vm.clearSelection()
        XCTAssertFalse(vm.hasSelection)
        XCTAssertEqual(vm.selectedReclaimableTotal, 0)

        vm.toggleSelection(path: "/A/Foo")
        XCTAssertTrue(vm.isSelected("/A/Foo"))
        XCTAssertEqual(vm.selectedReclaimableTotal, 4)
        XCTAssertFalse(vm.allSelected)

        vm.selectAll()
        XCTAssertTrue(vm.allSelected)
        XCTAssertEqual(vm.selectedCount, 2)

        vm.toggleSelection(path: "/A/Foo") // deselect one
        XCTAssertFalse(vm.allSelected)
        XCTAssertEqual(vm.selectedReclaimableTotal, 2)
    }

    // MARK: - Thinnable (hardened-runtime) filtering

    func testStartScan_preSelectsOnlyThinnable_excludesHardened() async {
        let mock = MockEmeraldEngine()
        mock.scanUniversalBinariesResult = .success(
            FfiUniversalScanResult(
                binaries: [
                    binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4, thinnable: true),
                    binary("/A/Locked", app: "Locked", total: 8, reclaimable: 3, thinnable: false)
                ],
                totalReclaimable: 4 // core excludes the hardened app
            )
        )
        let vm = UniversalBinariesViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.selectedPaths, ["/A/Foo"], "The hardened (non-thinnable) app must not be pre-selected")
        XCTAssertEqual(vm.thinnableBinaries.map(\.path), ["/A/Foo"])
        XCTAssertEqual(vm.skippedCount, 1)
        XCTAssertEqual(vm.selectedReclaimableTotal, 4)
        XCTAssertTrue(vm.allSelected, "allSelected is over the thinnable set")
    }

    func testToggleSelection_ignoresHardenedBinary() async {
        let vm = await loadedVM([
            binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4, thinnable: true),
            binary("/A/Locked", app: "Locked", total: 8, reclaimable: 3, thinnable: false)
        ], totalReclaimable: 4)
        vm.clearSelection()

        vm.toggleSelection(path: "/A/Locked") // attempt to select a hardened app

        XCTAssertFalse(vm.isSelected("/A/Locked"), "A hardened app can never enter the selection")
        XCTAssertTrue(vm.selectedPaths.isEmpty)
    }

    func testSelectAll_selectsOnlyThinnable() async {
        let vm = await loadedVM([
            binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4, thinnable: true),
            binary("/A/Locked", app: "Locked", total: 8, reclaimable: 3, thinnable: false)
        ], totalReclaimable: 4)
        vm.clearSelection()

        vm.selectAll()

        XCTAssertEqual(vm.selectedPaths, ["/A/Foo"])
        XCTAssertTrue(vm.allSelected)
    }

    func testAllHardened_nothingThinnableOrSelected() async {
        let vm = await loadedVM([
            binary("/A/Locked", app: "Locked", total: 8, reclaimable: 3, thinnable: false)
        ], totalReclaimable: 0)

        XCTAssertTrue(vm.thinnableBinaries.isEmpty)
        XCTAssertEqual(vm.skippedCount, 1)
        XCTAssertTrue(vm.selectedPaths.isEmpty)
        XCTAssertFalse(vm.allSelected)
        XCTAssertFalse(vm.hasSelection)
    }

    // MARK: - Confirmation gating

    func testRequestThin_noSelection_doesNotOpenDialog() async {
        let vm = await loadedVM([binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4)], totalReclaimable: 4)
        vm.clearSelection()

        vm.requestThin()

        XCTAssertFalse(vm.showConfirmation)
    }

    func testRequestThin_withSelection_opensDialog() async {
        let vm = await loadedVM([binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4)], totalReclaimable: 4)

        vm.requestThin()

        XCTAssertTrue(vm.showConfirmation)
    }

    func testCancelThin_clearsFrozenSnapshotAndCopyDoesNotFollowLiveSelection() async {
        let vm = await loadedVM([
            binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4),
            binary("/A/Bar", app: "Bar", total: 6, reclaimable: 2),
        ], totalReclaimable: 6)
        vm.selectedPaths = ["/A/Foo"]
        vm.requestThin()
        vm.selectedPaths = ["/A/Bar"]

        XCTAssertEqual(vm.confirmationCount, 1)
        XCTAssertEqual(vm.confirmationReclaimableTotal, 4)
        vm.cancelConfirmation()
        XCTAssertEqual(vm.confirmationCount, 0)
        XCTAssertEqual(vm.confirmationReclaimableTotal, 0)
        XCTAssertFalse(vm.showConfirmation)
    }

    func testClickAwayDismissalSynchronouslyClearsFrozenUniversalSnapshot() async {
        let vm = await loadedVM([
            binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4)
        ], totalReclaimable: 4)
        vm.requestThin()

        vm.confirmationPresentationChanged(false)

        XCTAssertFalse(vm.showConfirmation)
        XCTAssertEqual(vm.confirmationCount, 0)
        XCTAssertEqual(vm.confirmationReclaimableTotal, 0)
    }

    // MARK: - Thin

    func testExecuteThin_withoutConfirmation_performsZeroMutations() async {
        let mock = MockEmeraldEngine()
        let vm = UniversalBinariesViewModel(engine: mock)
        vm.selectedPaths = ["/A/Foo"]

        await vm.executeThin()

        XCTAssertEqual(mock.thinUniversalBinariesInvocations, 0)
        XCTAssertNotEqual(vm.flowState, .thinning)
    }

    func testExecuteThin_usesExactlyTheConfirmedSelection() async {
        let mock = MockEmeraldEngine()
        mock.thinUniversalBinariesResult = .success(.empty)
        let vm = UniversalBinariesViewModel(engine: mock)
        vm.scanResult = FfiUniversalScanResult(
            binaries: [
                binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4),
                binary("/A/Bar", app: "Bar", total: 6, reclaimable: 2),
            ],
            totalReclaimable: 6
        )
        vm.selectedPaths = ["/A/Foo"]
        vm.requestThin()
        vm.selectedPaths = ["/A/Bar"]

        await vm.executeThin()

        XCTAssertEqual(Set(mock.thinUniversalBinariesLastPaths ?? []), ["/A/Foo"])
        XCTAssertEqual(mock.thinUniversalBinariesLastDryRun, false)
    }

    func testExecuteThin_success_passesPathsAndReportsActualCount() async {
        let mock = MockEmeraldEngine()
        mock.scanUniversalBinariesResult = .success(
            FfiUniversalScanResult(binaries: [binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4)], totalReclaimable: 4)
        )
        mock.thinUniversalBinariesResult = .success(
            FfiUniversalThinResult(bytesReclaimed: 4, thinned: 1, errors: [])
        )
        let vm = UniversalBinariesViewModel(engine: mock)
        await vm.startScan()

        vm.requestThin()
        await vm.executeThin()

        XCTAssertEqual(vm.flowState, .completed(bytesReclaimed: 4, thinned: 1))
        XCTAssertEqual(mock.thinUniversalBinariesInvocations, 1)
        XCTAssertEqual(mock.thinUniversalBinariesLastDryRun, false, "Real thinning must execute, not dry-run")
        XCTAssertEqual(Set(mock.thinUniversalBinariesLastPaths ?? []), ["/A/Foo"])
        XCTAssertTrue(vm.thinErrors.isEmpty)
    }

    func testExecuteThin_reentrancyGuard_dropsSecondConcurrentThin() async {
        let mock = MockEmeraldEngine()
        mock.thinUniversalBinariesResult = .success(.empty)
        let vm = UniversalBinariesViewModel(engine: mock)
        vm.flowState = .thinning // simulate an in-flight thin

        await vm.executeThin()

        XCTAssertEqual(mock.thinUniversalBinariesInvocations, 0, "Re-entrant thinning must short-circuit")
    }

    func testExecuteThin_surfacesHardenedSkipAndFailures() async {
        let mock = MockEmeraldEngine()
        mock.scanUniversalBinariesResult = .success(
            FfiUniversalScanResult(
                binaries: [
                    binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4),
                    binary("/A/Locked", app: "Locked", total: 8, reclaimable: 3)
                ],
                totalReclaimable: 7
            )
        )
        mock.thinUniversalBinariesResult = .success(
            FfiUniversalThinResult(
                bytesReclaimed: 4,
                thinned: 1,
                errors: ["/A/Locked: uses hardened runtime; thinning would break launch (skipped)"]
            )
        )
        let vm = UniversalBinariesViewModel(engine: mock)
        await vm.startScan()

        vm.requestThin()
        await vm.executeThin()

        XCTAssertEqual(vm.flowState, .completed(bytesReclaimed: 4, thinned: 1))
        XCTAssertEqual(
            vm.thinErrors,
            ["/A/Locked: uses hardened runtime; thinning would break launch (skipped)"],
            "Hardened-runtime skips and failures must be surfaced, never swallowed"
        )
    }

    func testExecuteThin_failure_landsInError() async {
        struct ThinFailure: LocalizedError {
            var errorDescription: String? { "stub-thin-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.scanUniversalBinariesResult = .success(
            FfiUniversalScanResult(binaries: [binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4)], totalReclaimable: 4)
        )
        mock.thinUniversalBinariesResult = .failure(ThinFailure())
        let vm = UniversalBinariesViewModel(engine: mock)
        await vm.startScan()

        vm.requestThin()
        await vm.executeThin()

        XCTAssertEqual(vm.flowState, .error("stub-thin-failed"))
    }

    // MARK: - Restart

    func testRestartFlow_resetsToIdle() async {
        let vm = await loadedVM([binary("/A/Foo", app: "Foo", total: 10, reclaimable: 4)], totalReclaimable: 4)

        vm.restartFlow()

        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedPaths.isEmpty)
        XCTAssertTrue(vm.thinErrors.isEmpty)
    }

    // MARK: - Fixtures

    private func binary(
        _ path: String,
        app: String,
        total: UInt64,
        reclaimable: UInt64,
        thinnable: Bool = true
    ) -> FfiUniversalBinary {
        FfiUniversalBinary(
            path: path,
            appName: app,
            totalSize: total,
            reclaimable: reclaimable,
            archs: ["x86_64", "arm64"],
            removableArchs: ["x86_64"],
            thinnable: thinnable
        )
    }

    private func loadedVM(_ binaries: [FfiUniversalBinary], totalReclaimable: UInt64) async -> UniversalBinariesViewModel {
        let mock = MockEmeraldEngine()
        mock.scanUniversalBinariesResult = .success(
            FfiUniversalScanResult(binaries: binaries, totalReclaimable: totalReclaimable)
        )
        let vm = UniversalBinariesViewModel(engine: mock)
        await vm.startScan()
        return vm
    }
}
