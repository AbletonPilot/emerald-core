import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction and tier-selection coverage for ``AppResetViewModel``.
///
/// Covers: scan success (pre-selects only the safe tiers, stores the target),
/// scan failure, tier toggle, select-all / clear, selected-bytes/items math,
/// the sensitive-tier flag, confirmation gating, reset success/failure (tier
/// ids + dry-run propagation), and restart.
@MainActor
final class AppResetViewModelTests: XCTestCase {

    private func item(_ path: String, size: UInt64) -> FfiResetItem {
        FfiResetItem(path: path, size: size, label: path)
    }

    private func category(
        _ id: String,
        _ items: [FfiResetItem],
        safe: Bool
    ) -> FfiResetCategory {
        FfiResetCategory(
            id: id,
            items: items,
            totalSize: items.reduce(0) { $0 + $1.size },
            isSafeDefault: safe
        )
    }

    /// caches (safe, 300B) + logs (safe, 30B) + user_data (opt-in, 500B).
    private func sampleResult() -> FfiAppResetPreview {
        let categories = [
            category("caches", [item("/c/1", size: 100), item("/c/2", size: 200)], safe: true),
            category("logs", [item("/l/1", size: 30)], safe: true),
            category("user_data", [item("/u/1", size: 500)], safe: false),
        ]
        return FfiAppResetPreview(
            capabilityToken: "reset-preview-token",
            appName: "TestApp",
            bundleId: "com.test.app",
            categories: categories,
            totalSize: categories.reduce(0) { $0 + $1.totalSize },
            warnings: []
        )
    }

    // MARK: - startScan

    func testStartScan_success_preSelectsOnlySafeTiers() async {
        let mock = MockEmeraldEngine()
        mock.scanAppResetResult = .success(sampleResult())
        let vm = AppResetViewModel(engine: mock)

        await vm.startScan(bundleId: "com.test.app", appName: "TestApp")

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.bundleId, "com.test.app")
        XCTAssertEqual(vm.appName, "TestApp")
        XCTAssertEqual(vm.selectedCategories, ["caches", "logs"], "only safe tiers pre-selected")
        XCTAssertFalse(vm.selectionIncludesSensitive)
        XCTAssertEqual(vm.totalItemCount, 4)
        XCTAssertEqual(mock.scanAppResetInvocations, 1)
        XCTAssertEqual(mock.scanAppResetLastBundleId, "com.test.app")
    }

    func testStartScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-scan-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.scanAppResetResult = .failure(ScanFailure())
        let vm = AppResetViewModel(engine: mock)

        await vm.startScan(bundleId: "com.test.app", appName: "TestApp")

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, "stub-scan-failed")
        } else {
            XCTFail("Expected .error, got \(vm.flowState)")
        }
    }

    // MARK: - Tier selection

    func testToggleCategory_addsAndRemovesTier() async {
        let mock = MockEmeraldEngine()
        mock.scanAppResetResult = .success(sampleResult())
        let vm = AppResetViewModel(engine: mock)
        await vm.startScan(bundleId: "com.test.app", appName: "TestApp")

        XCTAssertFalse(vm.isCategorySelected("user_data"))
        vm.toggleCategory("user_data")
        XCTAssertTrue(vm.isCategorySelected("user_data"))
        XCTAssertTrue(vm.selectionIncludesSensitive, "opt-in tier flips the sensitive flag")

        vm.toggleCategory("caches")
        XCTAssertFalse(vm.isCategorySelected("caches"))
    }

    func testSelectAllThenClear() async {
        let mock = MockEmeraldEngine()
        mock.scanAppResetResult = .success(sampleResult())
        let vm = AppResetViewModel(engine: mock)
        await vm.startScan(bundleId: "com.test.app", appName: "TestApp")

        vm.selectAll()
        XCTAssertEqual(vm.selectedCategories, ["caches", "logs", "user_data"])
        XCTAssertTrue(vm.allSelected)

        vm.clearSelection()
        XCTAssertTrue(vm.selectedCategories.isEmpty)
        XCTAssertFalse(vm.hasSelection)
        XCTAssertFalse(vm.allSelected)
    }

    func testSelectedMath_sumsOnlySelectedTiers() async {
        let mock = MockEmeraldEngine()
        mock.scanAppResetResult = .success(sampleResult())
        let vm = AppResetViewModel(engine: mock)
        await vm.startScan(bundleId: "com.test.app", appName: "TestApp")

        // Pre-selected: caches (300B, 2 items) + logs (30B, 1 item).
        XCTAssertEqual(vm.selectedBytesTotal, 330)
        XCTAssertEqual(vm.selectedItemCount, 3)

        vm.toggleCategory("user_data")
        XCTAssertEqual(vm.selectedBytesTotal, 830)
        XCTAssertEqual(vm.selectedItemCount, 4)
    }

    // MARK: - Confirmation gating

    func testRequestReset_onlyShowsWhenSelectionPresent() {
        let vm = AppResetViewModel(engine: MockEmeraldEngine())
        vm.scanResult = sampleResult()

        vm.requestReset()
        XCTAssertFalse(vm.showConfirmation, "no selection → no dialog")

        vm.selectedCategories = ["caches"]
        vm.requestReset()
        XCTAssertTrue(vm.showConfirmation)
    }

    // MARK: - Reset

    func testExecuteReset_withoutConfirmation_performsZeroMutations() async {
        let mock = MockEmeraldEngine()
        let vm = AppResetViewModel(engine: mock)
        vm.scanResult = sampleResult()
        vm.selectedCategories = ["caches"]

        await vm.executeReset()

        XCTAssertEqual(mock.executeAppResetInvocations, 0)
        XCTAssertNotEqual(vm.flowState, .resetting)
    }

    func testExecuteReset_usesExactlyTheConfirmedCategorySelection() async {
        let mock = MockEmeraldEngine()
        mock.executeAppResetResult = .success(.empty)
        let vm = AppResetViewModel(engine: mock)
        vm.scanResult = sampleResult()
        vm.selectedCategories = ["caches"]
        vm.requestReset()
        vm.selectedCategories = ["user_data"]

        await vm.executeReset()

        XCTAssertEqual(mock.executeAppResetLastCategoryIds.map(Set.init), Set(["caches"]))
        XCTAssertEqual(mock.executeAppResetLastDryRun, false)
    }

    func testExecuteReset_success_passesTierIdsAndLandsCompleted() async {
        let mock = MockEmeraldEngine()
        mock.scanAppResetResult = .success(sampleResult())
        mock.executeAppResetResult = .success(FfiAppResetResult(bytesFreed: 330, itemsCleaned: 3))
        let vm = AppResetViewModel(engine: mock)
        await vm.startScan(bundleId: "com.test.app", appName: "TestApp")

        vm.requestReset()
        await vm.executeReset()

        if case let .completed(bytesFreed, itemsCleaned) = vm.flowState {
            XCTAssertEqual(bytesFreed, 330)
            XCTAssertEqual(itemsCleaned, 3)
        } else {
            XCTFail("Expected .completed, got \(vm.flowState)")
        }
        XCTAssertEqual(mock.executeAppResetInvocations, 1)
        XCTAssertEqual(mock.executeAppResetLastBundleId, "reset-preview-token")
        XCTAssertEqual(mock.executeAppResetLastCategoryIds.map(Set.init), Set(["caches", "logs"]))
        XCTAssertEqual(mock.executeAppResetLastDryRun, false, "GUI reset is a real removal, not a dry-run")
    }

    func testExecuteReset_failure_landsInError() async {
        struct ResetFailure: LocalizedError {
            var errorDescription: String? { "stub-reset-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.executeAppResetResult = .failure(ResetFailure())
        let vm = AppResetViewModel(engine: mock)
        vm.scanResult = sampleResult()
        vm.selectedCategories = ["caches"]

        vm.requestReset()
        await vm.executeReset()

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, "stub-reset-failed")
        } else {
            XCTFail("Expected .error, got \(vm.flowState)")
        }
    }

    func testCancelConfirmation_revokesTokenAndFrozenCopyDoesNotFollowLiveSelection() async {
        let mock = MockEmeraldEngine()
        let vm = AppResetViewModel(engine: mock)
        vm.scanResult = sampleResult()
        vm.selectedCategories = ["caches"]

        vm.requestReset()
        let frozenBytes = vm.confirmationBytesTotal
        let frozenCount = vm.confirmationItemCount
        vm.selectedCategories = ["user_data"]

        XCTAssertEqual(vm.confirmationBytesTotal, frozenBytes)
        XCTAssertEqual(vm.confirmationItemCount, frozenCount)
        await vm.cancelConfirmation()
        XCTAssertEqual(mock.revokeAppLifecyclePreviewTokens, ["reset-preview-token"])
        XCTAssertNil(vm.scanResult)
        XCTAssertFalse(vm.showConfirmation)
    }

    func testEscapeDismissalSynchronouslyClearsFrozenResetAndRevokesToken() async {
        let mock = MockEmeraldEngine()
        let vm = AppResetViewModel(engine: mock)
        vm.scanResult = sampleResult()
        vm.selectedCategories = ["caches"]
        vm.requestReset()

        let revoke = vm.confirmationPresentationChanged(false)

        XCTAssertFalse(vm.showConfirmation)
        XCTAssertEqual(vm.confirmationItemCount, 0)
        XCTAssertEqual(vm.confirmationBytesTotal, 0)
        XCTAssertNil(vm.scanResult)
        await revoke?.value
        XCTAssertEqual(mock.revokeAppLifecyclePreviewTokens, ["reset-preview-token"])
    }

    func testAcceptedResetFalseCallbackDoesNotRevokeOrOverwriteResettingState() async {
        let mock = MockEmeraldEngine()
        mock.executeAppResetResult = .success(FfiAppResetResult(bytesFreed: 200, itemsCleaned: 1))
        let vm = AppResetViewModel(engine: mock)
        vm.scanResult = sampleResult()
        vm.selectedCategories = ["caches"]
        vm.requestReset()
        vm.confirmationWillExecute()
        mock.executeAppResetBeforeReturn = {
            await MainActor.run {
                let revoke = vm.confirmationPresentationChanged(false)
                XCTAssertNil(revoke)
                XCTAssertEqual(vm.flowState, .resetting)
            }
        }

        await vm.executeReset()

        XCTAssertEqual(vm.flowState, .completed(bytesFreed: 200, itemsCleaned: 1))
        XCTAssertTrue(mock.revokeAppLifecyclePreviewTokens.isEmpty)
    }

    // MARK: - Restart

    func testRestartFlow_resetsState() async {
        let mock = MockEmeraldEngine()
        mock.scanAppResetResult = .success(sampleResult())
        let vm = AppResetViewModel(engine: mock)
        await vm.startScan(bundleId: "com.test.app", appName: "TestApp")

        vm.restartFlow()

        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedCategories.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }
}
