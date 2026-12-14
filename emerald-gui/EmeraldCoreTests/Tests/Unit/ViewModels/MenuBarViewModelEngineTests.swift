import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

private struct StubBatteryPowerProvider: BatteryPowerProviding {
    let result: BatteryPowerSnapshot?

    func snapshot() async -> BatteryPowerSnapshot? { result }
}

private struct StubNetworkPathProvider: NetworkPathProviding {
    let result: NetworkPathSnapshot?

    func snapshot() async -> NetworkPathSnapshot? { result }
}

final class MenuBarAppStoreContractTests: XCTestCase {
    /// On by default, for an existing install too, unless the user turned it off (2026-11-09).
    func testMenuBarIsOnByDefaultAndAnExplicitOffIsKept() {
        let suite = IsolatedDefaults.suiteName("MenuBarAppStoreContractTests")
        let defaults = UserDefaults(suiteName: suite)!
        defer { IsolatedDefaults.remove(suite) }

        XCTAssertTrue(MenuBarConsentPolicy.isEnabled(in: defaults))
        defaults.set(false, forKey: MenuBarConsentPolicy.preferenceKey)
        XCTAssertFalse(MenuBarConsentPolicy.isEnabled(in: defaults))
        defaults.set(true, forKey: MenuBarConsentPolicy.preferenceKey)
        XCTAssertTrue(MenuBarConsentPolicy.isEnabled(in: defaults))
    }

    /// Closing the window leaves the app in the menu bar, and quits it when the icon is off.
    func testTheAppKeepsRunningAfterTheWindowClosesOnlyWithTheIcon() {
        let suite = IsolatedDefaults.suiteName("MenuBarAppStoreContractTests")
        let defaults = UserDefaults(suiteName: suite)!
        defer { IsolatedDefaults.remove(suite) }

        XCTAssertTrue(MenuBarConsentPolicy.shouldKeepRunningAfterLastWindowCloses(in: defaults))
        defaults.set(false, forKey: MenuBarConsentPolicy.preferenceKey)
        XCTAssertFalse(MenuBarConsentPolicy.shouldKeepRunningAfterLastWindowCloses(in: defaults))
    }

    func testReachableMenuBarSourceHasNoLegacyActionsOrTemperature() throws {
        let guiRoot = SourceContractResources.root.path
        let root = URL(fileURLWithPath: guiRoot)
            .appendingPathComponent("EmeraldCore/Features/MenuBar")
        let view = try String(
            contentsOf: root.appendingPathComponent("MenuBarView.swift"),
            encoding: .utf8
        )
        let viewModel = try String(
            contentsOf: root.appendingPathComponent("MenuBarViewModel.swift"),
            encoding: .utf8
        )

        for forbidden in [
            "runQuickScan", "freeStorage", "batteryTemperature",
            "refreshDevices", "getNetworkStatus", "getBatteryInfo", "smartCare", "SmartCare",
            "moveToTrash", "requestClean"
        ] {
            XCTAssertFalse(view.contains(forbidden) || viewModel.contains(forbidden), forbidden)
        }
    }

    /// Settings and onboarding start with the icon on; open at login stays off.
    func testMenuBarToggleDefaultsOnInSettingsAndOnboarding() throws {
        let root = SourceContractResources.root.appendingPathComponent("EmeraldCore/Features")
        for file in ["Settings/SettingsView.swift", "Onboarding/OnboardingView.swift"] {
            let source = try String(contentsOf: root.appendingPathComponent(file), encoding: .utf8)
            XCTAssertTrue(source.contains("var showMenuBarIcon = true"), file)
        }
    }

    func testSettingsDoesNotOfferInertLaunchAtLoginOrHotkey() throws {
        let guiRoot = SourceContractResources.root.path
        let settingsSource = try String(
            contentsOf: URL(fileURLWithPath: guiRoot)
                .appendingPathComponent("EmeraldCore/Features/Settings/SettingsView.swift"),
            encoding: .utf8
        )
        let appSource = try String(
            contentsOf: URL(fileURLWithPath: guiRoot)
                .appendingPathComponent("EmeraldCore/App/EmeraldCoreApp.swift"),
            encoding: .utf8
        )

        XCTAssertFalse(settingsSource.contains("@AppStorage(\"launchAtLogin\")"))
        XCTAssertFalse(settingsSource.contains("⌃⌥⌘E"))
        XCTAssertFalse(appSource.contains("menu.togglePopover"))
        XCTAssertFalse(appSource.contains("appDelegate.togglePopover()"))
        XCTAssertTrue(settingsSource.contains("MenuBarConsentPolicy.preferenceKey"))
    }

    func testEveryNewMenuBarKeyExistsInAllSevenLocales() throws {
        let guiRoot = SourceContractResources.root.path
        let resources = URL(fileURLWithPath: guiRoot)
            .appendingPathComponent("EmeraldCore/Resources")
        let keys = [
            "settings.general.showMenuBar.description",
            "menubar.monitoring.whileOpen", "menubar.monitoring.live",
            "menubar.monitoring.paused", "menubar.settings",
            "menubar.row.network", "menubar.value.unavailable", "menubar.memory.available",
            "menubar.network.disconnected", "menubar.network.wifi",
            "menubar.network.ethernet", "menubar.network.cellular",
            "menubar.network.connected", "menubar.recommendations.title",
            "menubar.recommendation.memory.title", "menubar.recommendation.memory.detail",
            "menubar.recommendation.storage.title", "menubar.recommendation.storage.detail",
            "menubar.recommendation.network.title", "menubar.recommendation.network.detail",
        ]

        for locale in ["en", "ko", "ja", "zh-Hans", "de", "es", "fr"] {
            let data = try Data(contentsOf: resources
                .appendingPathComponent("\(locale).lproj/Localizable.strings"))
            let entries = try XCTUnwrap(PropertyListSerialization.propertyList(
                from: data,
                options: [],
                format: nil
            ) as? [String: String])
            for key in keys {
                XCTAssertNotNil(entries[key], "Missing \(key) in \(locale)")
            }
        }
    }
}

@MainActor
final class MenuBarPublicProviderTests: XCTestCase {
    func testSystemRefreshPublishesRealSnapshot() async {
        let mock = MockEmeraldEngine()
        mock.systemInfoResult = .success(FfiSystemInfo(
            cpuUsage: 42.5,
            cpuCount: 8,
            memoryTotal: 16_000_000_000,
            memoryUsed: 8_000_000_000,
            memoryAvailable: 8_000_000_000,
            swapTotal: 4_000_000_000,
            swapUsed: 1_000_000_000,
            diskTotal: 500_000_000_000,
            diskUsed: 250_000_000_000,
            diskAvailable: 250_000_000_000,
            batteryPercentage: nil,
            batteryCharging: nil,
            uptimeSeconds: 0,
            osName: "macOS",
            osVersion: "26.0",
            hostname: "test"
        ))
        let vm = makeViewModel(engine: mock)

        await vm.refreshSystemInfo()

        XCTAssertEqual(vm.systemAvailability, .available)
        XCTAssertEqual(vm.cpuUsage, 42.5)
        XCTAssertEqual(vm.memoryPercent, 50)
        XCTAssertEqual(vm.storagePercent, 50)
        XCTAssertEqual(mock.systemInfoInvocations, 1)
    }

    func testSystemFailureIsUnavailableInsteadOfFakeZero() async {
        struct StubError: Error {}
        let mock = MockEmeraldEngine()
        mock.systemInfoResult = .failure(StubError())
        let vm = makeViewModel(engine: mock)

        await vm.refreshSystemInfo()

        XCTAssertEqual(vm.systemAvailability, .unavailable)
        XCTAssertEqual(vm.cpuStatus, String(localized: "menubar.value.unavailable"))
        XCTAssertEqual(vm.memoryAvailable, String(localized: "menubar.value.unavailable"))
        XCTAssertEqual(vm.storageAvailable, String(localized: "menubar.value.unavailable"))
    }

    func testBatteryAndNetworkUseInjectedSystemProvidersInsteadOfEngineCommands() async {
        let mock = MockEmeraldEngine()
        let battery = BatteryPowerSnapshot(
            isPresent: true,
            chargePercent: 73,
            isCharging: true,
            timeRemainingMinutes: 90
        )
        let network = NetworkPathSnapshot(isConnected: true, interface: .wifi)
        let vm = MenuBarViewModel(
            engine: mock,
            batteryProvider: StubBatteryPowerProvider(result: battery),
            networkProvider: StubNetworkPathProvider(result: network)
        )

        await vm.refreshBattery()
        await vm.refreshNetwork()

        XCTAssertEqual(vm.batteryAvailability, .available)
        XCTAssertEqual(vm.batteryPercent, 73)
        XCTAssertEqual(vm.networkAvailability, .available)
        XCTAssertEqual(vm.networkInterface, .wifi)
        XCTAssertEqual(mock.batteryInfoInvocations, 0)
        XCTAssertEqual(mock.networkStatusInvocations, 0)
    }

    func testUnavailableProvidersNeverRenderFakeZeroOrDisconnected() async {
        let vm = MenuBarViewModel(
            engine: MockEmeraldEngine(),
            batteryProvider: StubBatteryPowerProvider(result: nil),
            networkProvider: StubNetworkPathProvider(result: nil)
        )

        await vm.refreshBattery()
        await vm.refreshNetwork()

        XCTAssertEqual(vm.batteryAvailability, .unavailable)
        XCTAssertEqual(vm.networkAvailability, .unavailable)
        XCTAssertEqual(vm.batteryStatus, String(localized: "menubar.value.unavailable"))
        XCTAssertEqual(vm.networkStatus, String(localized: "menubar.value.unavailable"))
    }

    func testRecommendationsAreReadOnlyThresholdGuidance() {
        let vm = makeViewModel()
        vm.systemAvailability = .available
        vm.memoryTotal = 100
        vm.memoryUsed = 90
        vm.diskTotal = 100
        vm.diskUsed = 95
        vm.networkAvailability = .available
        vm.networkConnected = false

        XCTAssertEqual(
            vm.recommendations.map(\.id),
            ["memory-pressure", "storage-pressure", "network-offline"]
        )
    }

    func testPercentageClampsOverflowAndZeroTotal() {
        let vm = makeViewModel()
        vm.memoryTotal = 10
        vm.memoryUsed = UInt64.max
        vm.diskTotal = 0
        vm.diskUsed = UInt64.max

        XCTAssertEqual(vm.memoryPercent, 100)
        XCTAssertEqual(vm.storagePercent, 0)
    }

    func testMonitoringLifecycleIsIdempotentAndRevocable() {
        let vm = makeViewModel()
        XCTAssertFalse(vm.isMonitoring)
        vm.startMonitoring()
        vm.startMonitoring()
        XCTAssertTrue(vm.isMonitoring)
        vm.stopMonitoring()
        XCTAssertFalse(vm.isMonitoring)
    }

    private func makeViewModel(
        engine: any EmeraldServiceProtocol = MockEmeraldEngine()
    ) -> MenuBarViewModel {
        MenuBarViewModel(
            engine: engine,
            batteryProvider: StubBatteryPowerProvider(result: nil),
            networkProvider: StubNetworkPathProvider(result: nil)
        )
    }
}
