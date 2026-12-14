import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction and protection-logic coverage for ``IosBackupsViewModel``.
///
/// Covers: scan success (pre-selects nothing), stable-identity device grouping,
/// per-device latest-backup protection (`protectedPaths` / `stalePaths` /
/// `selectAllStale`), selected-bytes math, the protected-selection escalation
/// flag, confirmation gating, cleanup success/failure (path + dry-run
/// propagation), and restart.
@MainActor
final class IosBackupsViewModelTests: XCTestCase {

    private func makeBackup(
        _ path: String,
        device: String?,
        deviceID: String? = nil,
        size: UInt64,
        lastBackup: UInt64?,
        encrypted: Bool = false
    ) -> FfiIosBackup {
        FfiIosBackup(
            path: path,
            deviceName: device,
            deviceId: deviceID ?? device.map { "stable:\($0)" },
            productType: "iPhone15,2",
            iosVersion: "17.1.1",
            lastBackupUnix: lastBackup,
            size: size,
            isEncrypted: encrypted
        )
    }

    private func makeResult(_ items: [FfiIosBackup]) -> FfiIosBackupResult {
        FfiIosBackupResult(items: items, totalSize: items.reduce(0) { $0 + $1.size })
    }

    // MARK: - startScan

    func testStartScan_success_landsInLoadedAndSelectsNothing() async {
        let mock = MockEmeraldEngine()
        let items = [
            makeBackup("/b/old", device: "iPhone", size: 1000, lastBackup: 100),
            makeBackup("/b/new", device: "iPhone", size: 500, lastBackup: 200),
        ]
        mock.scanIosBackupsResult = .success(makeResult(items))
        let vm = IosBackupsViewModel(engine: mock)

        await vm.startScan()

        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.scanResult?.items.count, 2)
        XCTAssertTrue(vm.selectedPaths.isEmpty, "irreplaceable backups are never auto-selected")
        XCTAssertEqual(mock.scanIosBackupsInvocations, 1)
    }

    func testStartScan_failure_landsInError() async {
        struct ScanFailure: LocalizedError {
            var errorDescription: String? { "stub-scan-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.scanIosBackupsResult = .failure(ScanFailure())
        let vm = IosBackupsViewModel(engine: mock)

        await vm.startScan()

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, "Something went wrong. Try again.")
        } else {
            XCTFail("Expected .error, got \(vm.flowState)")
        }
    }

    // MARK: - Grouping & protection

    func testDeviceGroups_groupByDeviceAndSortBySizeDescending() async {
        let mock = MockEmeraldEngine()
        mock.scanIosBackupsResult = .success(makeResult([
            makeBackup("/ipad/1", device: "iPad", size: 300, lastBackup: 50),
            makeBackup("/iphone/old", device: "iPhone", size: 1000, lastBackup: 100),
            makeBackup("/iphone/new", device: "iPhone", size: 800, lastBackup: 200),
        ]))
        let vm = IosBackupsViewModel(engine: mock)
        await vm.startScan()

        let groups = vm.deviceGroups
        XCTAssertEqual(groups.count, 2)
        // iPhone group total (1800) > iPad group (300), so iPhone sorts first.
        XCTAssertEqual(groups.first?.name, "iPhone")
        XCTAssertEqual(groups.first?.totalSize, 1800)
        // Within a group, newest backup is first.
        XCTAssertEqual(groups.first?.backups.first?.path, "/iphone/new")
        XCTAssertEqual(groups.first?.latestPath, "/iphone/new")
    }

    func testProtectedAndStale_excludeNewestPerDevice() async {
        let mock = MockEmeraldEngine()
        mock.scanIosBackupsResult = .success(makeResult([
            makeBackup("/iphone/old", device: "iPhone", size: 1000, lastBackup: 100),
            makeBackup("/iphone/new", device: "iPhone", size: 800, lastBackup: 200),
            makeBackup("/ipad/only", device: "iPad", size: 300, lastBackup: 50),
        ]))
        let vm = IosBackupsViewModel(engine: mock)
        await vm.startScan()

        // Newest of each device is protected: iPhone's "/iphone/new" and the
        // iPad's lone backup.
        XCTAssertEqual(vm.protectedPaths, ["/iphone/new", "/ipad/only"])
        XCTAssertTrue(vm.isProtected("/ipad/only"))
        // Only the older iPhone backup is stale.
        XCTAssertEqual(vm.stalePaths, ["/iphone/old"])
    }

    func testSelectAllStale_selectsOnlyNonLatest() async {
        let mock = MockEmeraldEngine()
        mock.scanIosBackupsResult = .success(makeResult([
            makeBackup("/iphone/old", device: "iPhone", size: 1000, lastBackup: 100),
            makeBackup("/iphone/new", device: "iPhone", size: 800, lastBackup: 200),
        ]))
        let vm = IosBackupsViewModel(engine: mock)
        await vm.startScan()

        vm.selectAllStale()

        XCTAssertEqual(vm.selectedPaths, ["/iphone/old"], "bulk action never selects a restore point")
        XCTAssertTrue(vm.allStaleSelected)
        XCTAssertFalse(vm.selectionIncludesProtected)
    }

    func testProtectionUsesStableIdentityAndFailsSafeForAmbiguousBackups() async {
        let mock = MockEmeraldEngine()
        mock.scanIosBackupsResult = .success(makeResult([
            makeBackup("/a/old", device: "iPhone", deviceID: "device-a", size: 100, lastBackup: 1),
            makeBackup("/a/new", device: "iPhone", deviceID: "device-a", size: 100, lastBackup: 2),
            makeBackup("/b/only", device: "iPhone", deviceID: "device-b", size: 100, lastBackup: 3),
            makeBackup("/unknown/one", device: nil, deviceID: "device-c", size: 100, lastBackup: 4),
            makeBackup("/unknown/two", device: nil, deviceID: "device-d", size: 100, lastBackup: 5),
            makeBackup("/ambiguous", device: nil, deviceID: nil, size: 100, lastBackup: nil),
        ]))
        let vm = IosBackupsViewModel(engine: mock)

        await vm.startScan()
        XCTAssertTrue(vm.selectedPaths.isEmpty)
        vm.selectAllStale()

        XCTAssertEqual(vm.selectedPaths, ["/a/old"])
        XCTAssertTrue(vm.protectedPaths.isSuperset(of: [
            "/a/new", "/b/only", "/unknown/one", "/unknown/two", "/ambiguous",
        ]))
    }

    func testSelectionIncludesProtected_whenLatestManuallyPicked() async {
        let mock = MockEmeraldEngine()
        mock.scanIosBackupsResult = .success(makeResult([
            makeBackup("/iphone/old", device: "iPhone", size: 1000, lastBackup: 100),
            makeBackup("/iphone/new", device: "iPhone", size: 800, lastBackup: 200),
        ]))
        let vm = IosBackupsViewModel(engine: mock)
        await vm.startScan()

        vm.toggleSelection(path: "/iphone/new") // the protected latest
        XCTAssertTrue(vm.selectionIncludesProtected, "escalation flag trips on a protected pick")
    }

    func testSelectedBytesTotal_sumsOnlySelected() async {
        let mock = MockEmeraldEngine()
        mock.scanIosBackupsResult = .success(makeResult([
            makeBackup("/a", device: "iPhone", size: 1000, lastBackup: 300),
            makeBackup("/b", device: "iPhone", size: 500, lastBackup: 200),
            makeBackup("/c", device: "iPhone", size: 250, lastBackup: 100),
        ]))
        let vm = IosBackupsViewModel(engine: mock)
        await vm.startScan()

        vm.selectedPaths = ["/a", "/c"]
        XCTAssertEqual(vm.selectedBytesTotal, 1250, "only selected backups count")
    }

    // MARK: - Confirmation gating

    func testRequestClean_onlyShowsWhenSelectionPresent() {
        let vm = IosBackupsViewModel(engine: MockEmeraldEngine())

        vm.requestClean()
        XCTAssertFalse(vm.showConfirmation, "no selection → no dialog")

        vm.selectedPaths = ["/a"]
        vm.requestClean()
        XCTAssertTrue(vm.showConfirmation)
    }

    // MARK: - Cleanup

    func testExecuteCleanup_success_passesPathsAndLandsCompleted() async {
        let mock = MockEmeraldEngine()
        mock.cleanupResult = .success(FfiCleanupResult(filesDeleted: 2, bytesFreed: 8192, errors: [], durationSecs: 0.1))
        let vm = IosBackupsViewModel(engine: mock)
        vm.scanResult = makeResult([
            makeBackup("/a", device: "iPhone", size: 4096, lastBackup: 2),
            makeBackup("/b", device: "iPhone", size: 4096, lastBackup: 1),
        ])
        vm.selectedPaths = ["/a", "/b"]

        await vm.executeCleanup()

        if case let .completed(bytesFreed, itemsCleaned) = vm.flowState {
            XCTAssertEqual(bytesFreed, 8192)
            XCTAssertEqual(itemsCleaned, 2)
        } else {
            XCTFail("Expected .completed, got \(vm.flowState)")
        }
        XCTAssertEqual(mock.cleanupInvocations, 1)
        XCTAssertEqual(mock.cleanupLastFilePaths.map(Set.init), Set(["/a", "/b"]))
        XCTAssertEqual(mock.cleanupLastOptions?.useTrash, false, "core-owned policy defaults iOS backup cleanup to Permanent")
        XCTAssertEqual(vm.availableDeletionModes, [.permanentDelete, .trash])
    }

    func testExecuteCleanup_failure_landsInError() async {
        struct CleanFailure: LocalizedError {
            var errorDescription: String? { "stub-clean-failed" }
        }
        let mock = MockEmeraldEngine()
        mock.cleanupResult = .failure(CleanFailure())
        let vm = IosBackupsViewModel(engine: mock)
        vm.scanResult = makeResult([makeBackup("/a", device: "iPhone", size: 1, lastBackup: 1)])
        vm.selectedPaths = ["/a"]

        await vm.executeCleanup()

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, String(localized: "deletionMode.rescanRequired"))
        } else {
            XCTFail("Expected .error, got \(vm.flowState)")
        }
    }

    // MARK: - Restart

    func testRestartFlow_resetsState() async {
        let mock = MockEmeraldEngine()
        mock.scanIosBackupsResult = .success(makeResult([makeBackup("/a", device: "iPhone", size: 1, lastBackup: 1)]))
        let vm = IosBackupsViewModel(engine: mock)
        await vm.startScan()

        vm.restartFlow()

        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.selectedPaths.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }
}
