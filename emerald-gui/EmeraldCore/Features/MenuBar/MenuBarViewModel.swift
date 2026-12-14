import Foundation
import IOKit.ps
import Network
import SwiftUI
import EmeraldRustFFI
import os

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "MenuBar")

enum MenuBarMetricAvailability: Equatable, Sendable {
    case loading
    case available
    case unavailable
}

struct BatteryPowerSnapshot: Equatable, Sendable {
    let isPresent: Bool
    let chargePercent: Double
    let isCharging: Bool
    let timeRemainingMinutes: Int?
}

protocol BatteryPowerProviding: Sendable {
    func snapshot() async -> BatteryPowerSnapshot?
}

/// Public IOKit power-source API only. It intentionally does not read SMC,
/// temperature, cycle count, or private registry keys.
struct IOKitBatteryPowerProvider: BatteryPowerProviding {
    func snapshot() async -> BatteryPowerSnapshot? {
        let blob = IOPSCopyPowerSourcesInfo().takeRetainedValue()
        let sources = IOPSCopyPowerSourcesList(blob).takeRetainedValue() as NSArray

        for case let source as AnyObject in sources {
            let description = IOPSGetPowerSourceDescription(blob, source as CFTypeRef).takeUnretainedValue()
                as NSDictionary
            guard description[kIOPSTypeKey] as? String == kIOPSInternalBatteryType else {
                continue
            }

            let current = (description[kIOPSCurrentCapacityKey] as? NSNumber)?.doubleValue ?? 0
            let maximum = (description[kIOPSMaxCapacityKey] as? NSNumber)?.doubleValue ?? 0
            guard maximum > 0 else { return nil }

            let percentage = min(max((current / maximum) * 100, 0), 100)
            let charging = (description[kIOPSIsChargingKey] as? NSNumber)?.boolValue ?? false
            let minutesValue = (description[kIOPSTimeToEmptyKey] as? NSNumber)?.intValue
            let minutes = minutesValue.flatMap { $0 > 0 ? $0 : nil }
            return BatteryPowerSnapshot(
                isPresent: true,
                chargePercent: percentage,
                isCharging: charging,
                timeRemainingMinutes: minutes
            )
        }

        return BatteryPowerSnapshot(
            isPresent: false,
            chargePercent: 0,
            isCharging: false,
            timeRemainingMinutes: nil
        )
    }
}

enum NetworkInterfaceKind: Equatable, Sendable {
    case wifi
    case wiredEthernet
    case cellular
    case other
}

struct NetworkPathSnapshot: Equatable, Sendable {
    let isConnected: Bool
    let interface: NetworkInterfaceKind?
}

protocol NetworkPathProviding: Sendable {
    func snapshot() async -> NetworkPathSnapshot?
}

private actor NetworkPathState {
    private var latest: NetworkPathSnapshot?
    private var waiters: [CheckedContinuation<NetworkPathSnapshot?, Never>] = []

    func update(_ snapshot: NetworkPathSnapshot) {
        latest = snapshot
        let pending = waiters
        waiters.removeAll()
        pending.forEach { $0.resume(returning: snapshot) }
    }

    func snapshot() async -> NetworkPathSnapshot? {
        if let latest { return latest }
        return await withCheckedContinuation { continuation in
            waiters.append(continuation)
        }
    }
}

/// Apple's Network framework supplies reachability and interface class without
/// spawning `curl`, `ping`, `route`, `scutil`, or requesting SSID/location.
final class SystemNetworkPathProvider: NetworkPathProviding, @unchecked Sendable {
    private let monitor = NWPathMonitor()
    private let state = NetworkPathState()
    private let queue = DispatchQueue(label: "com.emeraldcore.network-path", qos: .utility)

    init() {
        let state = self.state
        monitor.pathUpdateHandler = { path in
            let interface: NetworkInterfaceKind?
            if path.usesInterfaceType(.wifi) {
                interface = .wifi
            } else if path.usesInterfaceType(.wiredEthernet) {
                interface = .wiredEthernet
            } else if path.usesInterfaceType(.cellular) {
                interface = .cellular
            } else if path.availableInterfaces.isEmpty {
                interface = nil
            } else {
                interface = .other
            }
            let snapshot = NetworkPathSnapshot(
                isConnected: path.status == .satisfied,
                interface: interface
            )
            Task { await state.update(snapshot) }
        }
        monitor.start(queue: queue)
    }

    deinit {
        monitor.cancel()
    }

    func snapshot() async -> NetworkPathSnapshot? {
        await state.snapshot()
    }
}

struct MenuBarRecommendation: Identifiable, Equatable, Sendable {
    enum Severity: Equatable, Sendable {
        case notice
        case warning
    }

    let id: String
    let title: String
    let detail: String
    let severity: Severity
}

/// Read-only App Store monitor. Metric failures are typed as unavailable and
/// no cleanup, purge, DNS, process, device-enumeration, or protection action is
/// reachable from this model.
@MainActor
final class MenuBarViewModel: ObservableObject {
    @Published var systemAvailability: MenuBarMetricAvailability = .loading
    @Published var batteryAvailability: MenuBarMetricAvailability = .loading
    @Published var networkAvailability: MenuBarMetricAvailability = .loading

    @Published var cpuUsage: Float = 0
    @Published var cpuCount: UInt32 = 0
    @Published var memoryTotal: UInt64 = 0
    @Published var memoryUsed: UInt64 = 0
    @Published var memoryAvailableBytes: UInt64 = 0
    @Published var diskTotal: UInt64 = 0
    @Published var diskUsed: UInt64 = 0
    @Published var diskAvailableBytes: UInt64 = 0

    @Published var batteryPresent = false
    @Published var batteryPercent: Double = 0
    @Published var batteryIsCharging = false
    @Published var batteryTimeRemaining: Int?

    @Published var networkConnected = false
    @Published var networkInterface: NetworkInterfaceKind?

    private let engine: any EmeraldServiceProtocol
    private let batteryProvider: any BatteryPowerProviding
    private let networkProvider: any NetworkPathProviding
    private let allowsLiveRefresh: Bool
    private var monitoringTask: Task<Void, Never>?

    init(
        engine: any EmeraldServiceProtocol = EmeraldBridge.shared,
        batteryProvider: any BatteryPowerProviding = IOKitBatteryPowerProvider(),
        networkProvider: any NetworkPathProviding = SystemNetworkPathProvider(),
        allowsLiveRefresh: Bool = true
    ) {
        self.engine = engine
        self.batteryProvider = batteryProvider
        self.networkProvider = networkProvider
        self.allowsLiveRefresh = allowsLiveRefresh
    }

#if DEBUG
    static func makeUITestFixture(unavailable: Bool = false) -> MenuBarViewModel {
        let model = MenuBarViewModel(allowsLiveRefresh: false)
        model.systemAvailability = unavailable ? .unavailable : .available
        model.batteryAvailability = unavailable ? .unavailable : .available
        model.networkAvailability = unavailable ? .unavailable : .available
        model.cpuUsage = 37
        model.cpuCount = 10
        model.memoryTotal = 24 * 1_073_741_824
        model.memoryUsed = 21 * 1_073_741_824
        model.memoryAvailableBytes = 3 * 1_073_741_824
        model.diskTotal = 512 * 1_073_741_824
        model.diskUsed = 470 * 1_073_741_824
        model.diskAvailableBytes = 42 * 1_073_741_824
        model.batteryPresent = true
        model.batteryPercent = 78
        model.batteryIsCharging = false
        model.batteryTimeRemaining = 270
        model.networkConnected = false
        model.networkInterface = .wifi
        return model
    }
#endif

    var cpuStatus: String {
        guard systemAvailability == .available else { return unavailableText }
        return String(
            format: String(localized: String.LocalizationValue(
                cpuCount == 1 ? "menubar.cpu.value.singular" : "menubar.cpu.value"
            )),
            Int(cpuUsage),
            Int(cpuCount)
        )
    }

    var memoryAvailable: String {
        guard systemAvailability == .available else { return unavailableText }
        return String(
            format: String(localized: "menubar.memory.available"),
            MenuBarFormatter.formatMemoryBytes(memoryAvailableBytes)
        )
    }

    var storageAvailable: String {
        guard systemAvailability == .available else { return unavailableText }
        return String(
            format: String(localized: "menubar.value.free"),
            MenuBarFormatter.formatBytes(diskAvailableBytes)
        )
    }

    var batteryStatus: String {
        guard batteryAvailability == .available else { return unavailableText }
        guard batteryPresent else { return String(localized: "menubar.battery.none") }
        let percent = "\(Int(batteryPercent))%"
        return batteryIsCharging
            ? String(format: String(localized: "menubar.battery.charging"), percent)
            : percent
    }

    var batterySubtitle: String? {
        guard batteryAvailability == .available,
              batteryPresent,
              !batteryIsCharging,
              let minutes = batteryTimeRemaining,
              minutes > 0 else { return nil }
        if minutes >= 60 {
            return String(
                format: String(localized: "menubar.battery.timeLeft"),
                minutes / 60,
                minutes % 60
            )
        }
        return String(format: String(localized: "menubar.battery.minsLeft"), minutes)
    }

    var networkStatus: String {
        guard networkAvailability == .available else { return unavailableText }
        guard networkConnected else { return String(localized: "menubar.network.disconnected") }
        switch networkInterface {
        case .wifi: return String(localized: "menubar.network.wifi")
        case .wiredEthernet: return String(localized: "menubar.network.ethernet")
        case .cellular: return String(localized: "menubar.network.cellular")
        case .other, .none: return String(localized: "menubar.network.connected")
        }
    }

    var memoryPercent: Int { percentage(used: memoryUsed, total: memoryTotal) }
    var storagePercent: Int { percentage(used: diskUsed, total: diskTotal) }

    var cpuColor: Color {
        guard systemAvailability == .available else { return .secondary }
        if cpuUsage >= 85 { return .red }
        if cpuUsage >= 65 { return .orange }
        return Theme.speed
    }

    var batteryColor: Color {
        guard batteryAvailability == .available, batteryPresent else { return .secondary }
        if batteryIsCharging { return .green }
        if batteryPercent < 20 { return .red }
        if batteryPercent < 40 { return .orange }
        return .green
    }

    var batteryIcon: String {
        guard batteryAvailability == .available, batteryPresent else { return "minus.circle" }
        if batteryIsCharging { return "battery.100.bolt" }
        switch batteryPercent {
        case 75...: return "battery.100"
        case 50..<75: return "battery.75"
        case 25..<50: return "battery.50"
        default: return "battery.25"
        }
    }

    var networkIcon: String {
        guard networkAvailability == .available else { return "network.slash" }
        guard networkConnected else { return "wifi.slash" }
        switch networkInterface {
        case .wifi: return "wifi"
        case .wiredEthernet: return "cable.connector"
        case .cellular: return "antenna.radiowaves.left.and.right"
        case .other, .none: return "network"
        }
    }

    var recommendations: [MenuBarRecommendation] {
        var items: [MenuBarRecommendation] = []
        if systemAvailability == .available, memoryPercent >= 85 {
            items.append(.init(
                id: "memory-pressure",
                title: String(localized: "menubar.recommendation.memory.title"),
                detail: String(localized: "menubar.recommendation.memory.detail"),
                severity: .warning
            ))
        }
        if systemAvailability == .available, storagePercent >= 90 {
            items.append(.init(
                id: "storage-pressure",
                title: String(localized: "menubar.recommendation.storage.title"),
                detail: String(localized: "menubar.recommendation.storage.detail"),
                severity: .warning
            ))
        }
        if networkAvailability == .available, !networkConnected {
            items.append(.init(
                id: "network-offline",
                title: String(localized: "menubar.recommendation.network.title"),
                detail: String(localized: "menubar.recommendation.network.detail"),
                severity: .notice
            ))
        }
        return items
    }

    var isMonitoring: Bool { monitoringTask != nil }

    func startMonitoring() {
        guard monitoringTask == nil else { return }
        guard allowsLiveRefresh else {
            monitoringTask = Task {}
            return
        }
        monitoringTask = Task { [weak self] in
            guard let self else { return }
            await self.refreshAll()
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(5))
                guard !Task.isCancelled else { return }
                await self.refreshSystemInfo()
            }
        }
    }

    func stopMonitoring() {
        monitoringTask?.cancel()
        monitoringTask = nil
    }

    func refreshAll() async {
        async let system: Void = refreshSystemInfo()
        async let battery: Void = refreshBattery()
        async let network: Void = refreshNetwork()
        _ = await (system, battery, network)
    }

    func refreshSystemInfo() async {
        do {
            let info = try await engine.getSystemInfo()
            cpuUsage = info.cpuUsage
            cpuCount = info.cpuCount
            memoryTotal = info.memoryTotal
            memoryUsed = info.memoryUsed
            memoryAvailableBytes = info.memoryAvailable
            diskTotal = info.diskTotal
            diskUsed = info.diskUsed
            diskAvailableBytes = info.diskAvailable
            systemAvailability = .available
        } catch {
            systemAvailability = .unavailable
            logger.warning("System info refresh unavailable: \(error.emeraldUserMessage)")
        }
    }

    func refreshBattery() async {
        guard let battery = await batteryProvider.snapshot() else {
            batteryAvailability = .unavailable
            return
        }
        batteryPresent = battery.isPresent
        batteryPercent = battery.chargePercent
        batteryIsCharging = battery.isCharging
        batteryTimeRemaining = battery.timeRemainingMinutes
        batteryAvailability = .available
    }

    func refreshNetwork() async {
        guard let network = await networkProvider.snapshot() else {
            networkAvailability = .unavailable
            return
        }
        networkConnected = network.isConnected
        networkInterface = network.interface
        networkAvailability = .available
    }

    private var unavailableText: String {
        String(localized: "menubar.value.unavailable")
    }

    private func percentage(used: UInt64, total: UInt64) -> Int {
        guard total > 0 else { return 0 }
        return Int(min(max(Double(used) / Double(total), 0), 1) * 100)
    }
}
