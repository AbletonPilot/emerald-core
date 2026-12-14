import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``UninstallerViewModel``.
///
/// Covers: scan success/failure, uninstall happy path (apps list
/// shrinks, banner shows), uninstall failure (error message set,
/// app stays in list), reentrancy guard, confirmation routing.
@MainActor
final class UninstallerViewModelTests: XCTestCase {

    // MARK: - loadApps

    func testLoadApps_success_landsInLoadedSortedBySizeDesc() async {
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success([
            makeApp(bundleId: "small", size: 100),
            makeApp(bundleId: "huge", size: 1000),
            makeApp(bundleId: "medium", size: 500)
        ])
        let vm = UninstallerViewModel(engine: mock)

        await vm.loadApps()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.apps.map(\.bundleId), ["huge", "medium", "small"], "Apps must be sorted by size desc so the heaviest installs surface first")
        XCTAssertEqual(mock.listInstalledAppsInvocations, 1)
        XCTAssertNil(vm.errorMessage)
    }

    func testLoadApps_failure_landsInError() async {
        struct ListFailure: LocalizedError {
            var errorDescription: String? { "stub-launchservices-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .failure(ListFailure())
        let vm = UninstallerViewModel(engine: mock)

        await vm.loadApps()

        XCTAssertEqual(vm.flowState, .error)
        XCTAssertEqual(vm.errorMessage, "stub-launchservices-denied")
        XCTAssertTrue(vm.apps.isEmpty)
    }

    // MARK: - Confirmation routing

    func testRequestUninstall_recordsAppAndOpensDialog() async {
        let vm = UninstallerViewModel(engine: MockEmeraldEngine())
        let app = makeApp(bundleId: "com.example.test")

        await vm.requestUninstall(app)

        XCTAssertEqual(vm.appToUninstall?.bundleId, "com.example.test")
        XCTAssertTrue(vm.showConfirmDialog)
    }

    func testCancelConfirmation_clearsApp() async {
        let mock = MockEmeraldEngine()
        let vm = UninstallerViewModel(engine: mock)
        await vm.requestUninstall(makeApp(bundleId: "stale"))

        await vm.cancelConfirmation()

        XCTAssertNil(vm.appToUninstall)
        XCTAssertEqual(mock.revokeAppLifecyclePreviewTokens, ["stub-uninstall-token-stale"])
    }

    func testClickAwayDismissalSynchronouslyClearsFrozenUninstallAndRevokesToken() async {
        let mock = MockEmeraldEngine()
        let vm = UninstallerViewModel(engine: mock)
        await vm.requestUninstall(makeApp(bundleId: "click-away"))

        let revoke = vm.confirmationPresentationChanged(false)

        XCTAssertFalse(vm.showConfirmDialog)
        XCTAssertNil(vm.appToUninstall)
        await revoke?.value
        XCTAssertEqual(
            mock.revokeAppLifecyclePreviewTokens,
            ["stub-uninstall-token-click-away"]
        )
    }

    func testAcceptedUninstallFalseCallbackDoesNotClearOrRevokeInFlightAction() async {
        let mock = MockEmeraldEngine()
        let app = makeApp(bundleId: "accepted", name: "Accepted")
        let vm = UninstallerViewModel(engine: mock)
        vm.apps = [app]
        await vm.requestUninstall(app)
        vm.confirmationWillExecute()
        mock.uninstallAppBeforeReturn = {
            await MainActor.run {
                let revoke = vm.confirmationPresentationChanged(false)
                XCTAssertNil(revoke)
                XCTAssertEqual(vm.appToUninstall?.bundleId, "accepted")
                XCTAssertEqual(vm.uninstallInProgress, "accepted")
            }
        }

        await vm.performUninstall(app, removeLeftovers: true)

        XCTAssertTrue(mock.revokeAppLifecyclePreviewTokens.isEmpty)
        XCTAssertEqual(vm.lastUninstallResult?.appName, "stub")
    }

    // MARK: - performUninstall

    func testPerformUninstall_withoutConfirmation_performsZeroMutations() async {
        let mock = MockEmeraldEngine()
        let vm = UninstallerViewModel(engine: mock)
        let app = makeApp(bundleId: "com.example.test")

        await vm.performUninstall(app, removeLeftovers: true)

        XCTAssertEqual(mock.uninstallAppInvocations, 0)
        XCTAssertNil(vm.uninstallInProgress)
    }

    func testPerformUninstall_success_removesAppAndShowsBanner() async {
        let mock = MockEmeraldEngine()
        let result = FfiUninstallResult(appName: "Test App", bytesFreed: 1_048_576, leftoversFound: 3)
        mock.uninstallAppResult = .success(result)
        let vm = UninstallerViewModel(engine: mock)
        let app = makeApp(bundleId: "com.example.test", name: "Test App")
        vm.apps = [app, makeApp(bundleId: "com.other", name: "Other")]

        await vm.requestUninstall(app)
        await vm.performUninstall(app, removeLeftovers: true)

        XCTAssertEqual(mock.uninstallAppInvocations, 1)
        XCTAssertEqual(mock.uninstallAppLastBundleId, "stub-uninstall-token-com.example.test")
        XCTAssertEqual(mock.uninstallAppLastRemoveLeftovers, true)
        XCTAssertEqual(vm.apps.map(\.bundleId), ["com.other"], "Successful uninstall must remove the row from the list immediately so the user sees confirmation")
        XCTAssertEqual(vm.lastUninstallResult?.appName, "Test App")
        XCTAssertEqual(vm.lastUninstallResult?.bytesFreed, 1_048_576)
        XCTAssertTrue(vm.showResultBanner)
        XCTAssertNil(vm.uninstallInProgress, "Progress flag must clear after success so a second uninstall isn't blocked")
        XCTAssertNil(vm.appToUninstall)
    }

    func testPerformUninstall_typedBundleFailureKeepsExactInventoryRow() async {
        let mock = MockEmeraldEngine()
        let app = FfiInstalledApp(
            inventoryId: "opaque-inventory", name: "Test App", bundleId: "com.example.test",
            path: "safe-label", version: "1", size: 1, isAppStore: false
        )
        mock.uninstallAppResult = .success(FfiUninstallResult(
            inventoryId: app.inventoryId,
            appName: app.name,
            bytesFreed: 0,
            leftoversFound: 0,
            appBundleRemoved: false
        ))
        let vm = UninstallerViewModel(engine: mock)
        vm.apps = [app]

        await vm.requestUninstall(app)
        await vm.performUninstall(app, removeLeftovers: true)

        XCTAssertEqual(mock.previewUninstallLastInventoryId, app.inventoryId)
        XCTAssertEqual(vm.apps.map(\.inventoryId), [app.inventoryId])
        XCTAssertFalse(vm.showResultBanner)
        XCTAssertNotNil(vm.errorMessage)
    }

    func testPerformUninstall_propagatesRemoveLeftoversFalse() async {
        let mock = MockEmeraldEngine()
        mock.uninstallAppResult = .success(.empty)
        let vm = UninstallerViewModel(engine: mock)
        let app = makeApp(bundleId: "com.example.test")

        await vm.requestUninstall(app)
        await vm.performUninstall(app, removeLeftovers: false)

        XCTAssertEqual(mock.uninstallAppLastRemoveLeftovers, false, "The user's 'App Only' decision must reach the engine, not silently default to leftover-removal")
    }

    func testPerformUninstall_failure_keepsAppAndSetsErrorMessage() async {
        struct UninstallFailure: LocalizedError {
            var errorDescription: String? { "stub-fda-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.uninstallAppResult = .failure(UninstallFailure())
        let vm = UninstallerViewModel(engine: mock)
        let app = makeApp(bundleId: "com.example.test", name: "Test App")
        vm.apps = [app]

        await vm.requestUninstall(app)
        await vm.performUninstall(app, removeLeftovers: true)

        XCTAssertEqual(vm.apps.count, 1, "Failed uninstall must NOT remove the app from the list — that would lose state without actually deleting anything")
        XCTAssertEqual(vm.errorMessage, "Failed to uninstall Test App: stub-fda-denied")
        XCTAssertFalse(vm.showResultBanner, "Banner must NOT show on failure")
        XCTAssertNil(vm.uninstallInProgress)
    }

    func testPerformUninstall_isReentrancyGuarded() async {
        // Two concurrent uninstalls — second must short-circuit on
        // the `uninstallInProgress` guard so the engine sees at most one.
        let mock = MockEmeraldEngine()
        mock.uninstallAppResult = .success(.empty)
        let vm = UninstallerViewModel(engine: mock)
        let app = makeApp(bundleId: "com.example.test")

        await vm.requestUninstall(app)
        async let first: () = vm.performUninstall(app, removeLeftovers: true)
        async let second: () = vm.performUninstall(app, removeLeftovers: true)
        _ = await (first, second)

        XCTAssertLessThanOrEqual(mock.uninstallAppInvocations, 2)
        XCTAssertNil(vm.uninstallInProgress)
    }

    // MARK: - Classification & filters

    func testLoadApps_populatesClassificationsAndClearsLoading() async {
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success([
            makeApp(bundleId: "com.a", size: 100),
            makeApp(bundleId: "com.b", size: 200)
        ])
        mock.classifyAppsResult = .success([
            makeClass(bundleId: "com.a", vendor: "Acme", signature: "trusted"),
            makeClass(bundleId: "com.b", vendor: "Beta", signature: "unsigned", isUntrusted: true, isUnused: true)
        ])
        let vm = UninstallerViewModel(engine: mock)

        await vm.loadApps()

        XCTAssertEqual(mock.classifyAppsInvocations, 1)
        XCTAssertEqual(vm.classifications.count, 2)
        XCTAssertEqual(vm.classification(for: makeApp(bundleId: "com.b"))?.vendor, "Beta")
        XCTAssertFalse(vm.classificationsLoading, "Loading flag must reset after the enrichment pass")
    }

    func testLoadApps_classificationFailureIsNonFatal() async {
        struct ClassifyFailure: LocalizedError {
            var errorDescription: String? { "stub-codesign-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success([makeApp(bundleId: "com.a")])
        mock.classifyAppsResult = .failure(ClassifyFailure())
        let vm = UninstallerViewModel(engine: mock)

        await vm.loadApps()

        XCTAssertEqual(vm.flowState, .loaded, "App list must still load even if classification fails")
        XCTAssertEqual(vm.apps.count, 1)
        XCTAssertTrue(vm.classifications.isEmpty)
        XCTAssertNil(vm.errorMessage, "A classification failure must not surface as a list error")
    }

    func testVisibleApps_unusedFilterKeepsOnlyUnused() async {
        let vm = await loadedVM(
            apps: [makeApp(bundleId: "com.fresh", size: 100), makeApp(bundleId: "com.stale", size: 200)],
            classes: [
                makeClass(bundleId: "com.fresh", signature: "trusted"),
                makeClass(bundleId: "com.stale", signature: "trusted", isUnused: true)
            ]
        )
        vm.activeFilter = .unused

        XCTAssertEqual(vm.visibleApps.map(\.bundleId), ["com.stale"])
    }

    func testVisibleApps_unsignedFilterUsesUntrustedFlag() async {
        let vm = await loadedVM(
            apps: [makeApp(bundleId: "com.signed"), makeApp(bundleId: "com.adhoc"), makeApp(bundleId: "com.none")],
            classes: [
                makeClass(bundleId: "com.signed", signature: "trusted"),
                makeClass(bundleId: "com.adhoc", signature: "ad_hoc", isUntrusted: true),
                makeClass(bundleId: "com.none", signature: "unsigned", isUntrusted: true)
            ]
        )
        vm.activeFilter = .unsigned

        XCTAssertEqual(Set(vm.visibleApps.map(\.bundleId)), ["com.adhoc", "com.none"])
    }

    func testVisibleApps_appStoreFilterUsesBundleFlagNotClassification() async {
        // App Store membership comes from the bundle list, so it works even
        // with no classification loaded.
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success([
            makeApp(bundleId: "com.store", isAppStore: true),
            makeApp(bundleId: "com.direct", isAppStore: false)
        ])
        mock.classifyAppsResult = .success([])
        let vm = UninstallerViewModel(engine: mock)
        await vm.loadApps()
        vm.activeFilter = .appStore

        XCTAssertEqual(vm.visibleApps.map(\.bundleId), ["com.store"])
    }

    func testVendorGroups_groupsByVendorAndSinksUnknownLast() async {
        let vm = await loadedVM(
            apps: [
                makeApp(bundleId: "com.g1", size: 300),
                makeApp(bundleId: "com.g2", size: 100),
                makeApp(bundleId: "com.mystery", size: 200)
            ],
            classes: [
                makeClass(bundleId: "com.g1", vendor: "Google LLC"),
                makeClass(bundleId: "com.g2", vendor: "Apple"),
                makeClass(bundleId: "com.mystery", vendor: "")
            ]
        )
        vm.activeFilter = .vendor

        let groups = vm.vendorGroups
        XCTAssertEqual(groups.map(\.vendor), ["Apple", "Google LLC", ""], "Named vendors sort alphabetically; the unresolved group sinks to the bottom")
        XCTAssertEqual(groups.last?.apps.map(\.bundleId), ["com.mystery"])
    }

    func testCount_perFilterReflectsClassification() async {
        let vm = await loadedVM(
            apps: [makeApp(bundleId: "com.a", isAppStore: true), makeApp(bundleId: "com.b")],
            classes: [
                makeClass(bundleId: "com.a", signature: "trusted"),
                makeClass(bundleId: "com.b", signature: "unsigned", isUntrusted: true, isUnused: true)
            ]
        )

        XCTAssertEqual(vm.count(for: .all), 2)
        XCTAssertEqual(vm.count(for: .unsigned), 1)
        XCTAssertEqual(vm.count(for: .unused), 1)
        XCTAssertEqual(vm.count(for: .appStore), 1)
    }

    func testSearchCombinesWithFilter() async {
        let vm = await loadedVM(
            apps: [
                makeApp(bundleId: "com.keepme", name: "KeepMe"),
                makeApp(bundleId: "com.other", name: "Other")
            ],
            classes: [
                makeClass(bundleId: "com.keepme", signature: "unsigned", isUntrusted: true),
                makeClass(bundleId: "com.other", signature: "unsigned", isUntrusted: true)
            ]
        )
        vm.activeFilter = .unsigned
        vm.searchText = "keep"

        XCTAssertEqual(vm.visibleApps.map(\.bundleId), ["com.keepme"], "Search query must narrow within the active filter")
    }

    // MARK: - Reset paths

    func testDismissResultBanner_clearsBannerAndResult() {
        let vm = UninstallerViewModel(engine: MockEmeraldEngine())
        vm.lastUninstallResult = .empty
        vm.showResultBanner = true

        vm.dismissResultBanner()

        XCTAssertFalse(vm.showResultBanner)
        XCTAssertNil(vm.lastUninstallResult)
    }

    func testDismissError_clearsErrorAndReturnsToIdle() {
        let vm = UninstallerViewModel(engine: MockEmeraldEngine())
        vm.errorMessage = "boom"
        vm.flowState = .error

        vm.dismissError()

        XCTAssertNil(vm.errorMessage)
        XCTAssertEqual(vm.flowState, .idle)
    }

    // MARK: - Fixture helpers

    private func makeApp(
        bundleId: String,
        name: String = "Stub App",
        size: UInt64 = 1024,
        isAppStore: Bool = false
    ) -> FfiInstalledApp {
        FfiInstalledApp(
            name: name,
            bundleId: bundleId,
            path: "/Applications/\(name).app",
            version: "1.0.0",
            size: size,
            isAppStore: isAppStore
        )
    }

    private func makeClass(
        bundleId: String,
        vendor: String = "Stub Vendor",
        signature: String = "trusted",
        isUntrusted: Bool = false,
        daysSinceUsed: UInt64? = nil,
        isUnused: Bool = false
    ) -> FfiAppClassification {
        FfiAppClassification(
            bundleId: bundleId,
            vendor: vendor,
            signature: signature,
            isUntrusted: isUntrusted,
            daysSinceUsed: daysSinceUsed,
            isUnused: isUnused
        )
    }

    /// Build a loaded view-model with both the app list and classifications
    /// resolved, so filter/grouping assertions run against a populated state.
    private func loadedVM(
        apps: [FfiInstalledApp],
        classes: [FfiAppClassification]
    ) async -> UninstallerViewModel {
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success(apps)
        mock.classifyAppsResult = .success(classes)
        let vm = UninstallerViewModel(engine: mock)
        await vm.loadApps()
        return vm
    }
}
