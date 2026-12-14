import ServiceManagement
import SwiftUI
import XCTest
@testable import EmeraldCore

final class MenuBarFormatterTests: XCTestCase {
    func testBytesUseCompactReadableUnits() {
        XCTAssertFalse(MenuBarFormatter.formatBytes(0).isEmpty)
        XCTAssertTrue(MenuBarFormatter.formatBytes(1_500_000_000).contains("GB"))
    }
}

@MainActor
final class MenuBarPresentationValueTests: XCTestCase {
    func testUnavailableDebugFixtureNeverPresentsItsSeededMetricsAsMeasuredValues() {
        let vm = MenuBarViewModel.makeUITestFixture(unavailable: true)
        let unavailable = String(localized: "menubar.value.unavailable")
        XCTAssertEqual(vm.systemAvailability, .unavailable)
        XCTAssertEqual(vm.batteryAvailability, .unavailable)
        XCTAssertEqual(vm.networkAvailability, .unavailable)
        XCTAssertEqual(vm.cpuStatus, unavailable)
        XCTAssertEqual(vm.memoryAvailable, unavailable)
        XCTAssertEqual(vm.storageAvailable, unavailable)
        XCTAssertEqual(vm.batteryStatus, unavailable)
        XCTAssertEqual(vm.networkStatus, unavailable)
        vm.startMonitoring()
        XCTAssertTrue(vm.isMonitoring)
        XCTAssertEqual(vm.systemAvailability, .unavailable)
        vm.stopMonitoring()
        XCTAssertFalse(vm.isMonitoring)
    }

    func testAvailableValuesAreRenderedWithoutMutationLanguage() {
        let vm = makeViewModel()
        vm.systemAvailability = .available
        vm.cpuUsage = 42
        vm.cpuCount = 8
        vm.memoryTotal = 16_000
        vm.memoryUsed = 8_000
        vm.memoryAvailableBytes = 8_000
        vm.diskTotal = 100_000
        vm.diskUsed = 75_000
        vm.diskAvailableBytes = 25_000

        XCTAssertTrue(vm.cpuStatus.contains("42"))
        XCTAssertEqual(vm.memoryPercent, 50)
        XCTAssertEqual(vm.storagePercent, 75)
        XCTAssertFalse(vm.memoryAvailable.isEmpty)
        XCTAssertFalse(vm.storageAvailable.isEmpty)
    }

    func testDesktopMacUsesNoBatteryInsteadOfHealthyZero() async {
        let vm = MenuBarViewModel(
            engine: MockEmeraldEngine(),
            batteryProvider: StaticBatteryProvider(value: .init(
                isPresent: false,
                chargePercent: 0,
                isCharging: false,
                timeRemainingMinutes: nil
            )),
            networkProvider: StaticNetworkProvider(value: nil)
        )

        await vm.refreshBattery()

        XCTAssertEqual(vm.batteryAvailability, .available)
        XCTAssertEqual(vm.batteryStatus, String(localized: "menubar.battery.none"))
    }

    func testBatterySubtitleContainsTimeOnlyAndNeverTemperature() async {
        let vm = MenuBarViewModel(
            engine: MockEmeraldEngine(),
            batteryProvider: StaticBatteryProvider(value: .init(
                isPresent: true,
                chargePercent: 60,
                isCharging: false,
                timeRemainingMinutes: 135
            )),
            networkProvider: StaticNetworkProvider(value: nil)
        )

        await vm.refreshBattery()

        XCTAssertNotNil(vm.batterySubtitle)
        XCTAssertFalse(vm.batterySubtitle?.contains("°C") == true)
    }

    private func makeViewModel() -> MenuBarViewModel {
        MenuBarViewModel(
            engine: MockEmeraldEngine(),
            batteryProvider: StaticBatteryProvider(value: nil),
            networkProvider: StaticNetworkProvider(value: nil)
        )
    }
}

final class MenuBarComponentSmokeTests: XCTestCase {
    func testUsageBarsAndOverviewRowConstruct() {
        XCTAssertNotNil(StorageBar(used: 50, total: 100).body)
        XCTAssertNotNil(MemoryBar(used: 40, total: 100).body)
        XCTAssertNotNil(OverviewRow(
            icon: "cpu",
            iconColor: .purple,
            title: "CPU",
            value: "42%",
            valueColor: .secondary
        ).body)
    }
}

private struct StaticBatteryProvider: BatteryPowerProviding {
    let value: BatteryPowerSnapshot?
    func snapshot() async -> BatteryPowerSnapshot? { value }
}

private struct StaticNetworkProvider: NetworkPathProviding {
    let value: NetworkPathSnapshot?
    func snapshot() async -> NetworkPathSnapshot? { value }
}

/// Open at login (Purge `StartupPreferenceStore`): off by default, read back from the system,
/// removed with the menu bar icon, and never the real login items in a test process.
@MainActor
final class LoginItemSettingTests: XCTestCase {
    private final class FakeLoginItem: LoginItemControlling {
        var status: SMAppService.Status
        var registrationFails = false
        private(set) var calls: [String] = []
        init(_ status: SMAppService.Status) { self.status = status }
        func register() throws {
            calls.append("register")
            if registrationFails { throw CocoaError(.featureUnsupported) }
            status = .enabled
        }
        func unregister() throws {
            calls.append("unregister")
            status = .notRegistered
        }
    }

    func testOffUntilTheUserTurnsItOnAndAFailedRegistrationSnapsBack() {
        let item = FakeLoginItem(.notRegistered)
        let setting = LoginItemSetting(item: item)
        XCTAssertFalse(setting.isEnabled)
        XCTAssertTrue(item.calls.isEmpty, "showing the setting registers nothing")

        item.registrationFails = true
        setting.set(true)
        XCTAssertFalse(setting.isEnabled)

        item.registrationFails = false
        setting.set(true)
        XCTAssertTrue(setting.isEnabled)
    }

    func testLeavingTheMenuBarRemovesTheItemEvenWhileItAwaitsApproval() {
        let item = FakeLoginItem(.requiresApproval)
        let setting = LoginItemSetting(item: item)
        XCTAssertTrue(setting.needsApproval)

        setting.menuBarTurnedOff()

        XCTAssertEqual(item.calls, ["unregister"])
        XCTAssertFalse(setting.needsApproval)
    }

    func testLeavingTheMenuBarWithoutAnItemTouchesNothing() {
        let item = FakeLoginItem(.notRegistered)
        LoginItemSetting(item: item).menuBarTurnedOff()
        XCTAssertTrue(item.calls.isEmpty)
    }

    func testATestProcessNeverReachesTheRealLoginItems() {
        let before = SMAppService.mainApp.status
        let setting = LoginItemSetting()
        setting.set(true)
        XCTAssertTrue(setting.isEnabled)
        setting.set(false)
        XCTAssertEqual(SMAppService.mainApp.status, before)
    }
}
