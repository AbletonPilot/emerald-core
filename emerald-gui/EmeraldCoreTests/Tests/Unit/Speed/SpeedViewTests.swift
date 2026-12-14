import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

@MainActor
final class PerformanceViewModelTests: XCTestCase {
    func testRefreshPublishesRealSystemAndSeparateConsumerRankings() async {
        let mock = MockEmeraldEngine()
        mock.systemInfoResult = .success(Self.systemInfo)
        mock.resourceConsumersResult = FfiResourceConsumers(
            cpu: [Self.process(pid: 10, name: "Xcode", cpu: 42, memory: 900)],
            memory: [Self.process(pid: 20, name: "Safari", cpu: 8, memory: 2_000)]
        )
        let model = PerformanceViewModel(engine: mock)

        await model.refresh()

        XCTAssertEqual(model.loadState, .loaded)
        XCTAssertEqual(model.systemInfo?.swapUsed, 1_000)
        XCTAssertEqual(model.cpuConsumers.map(\.name), ["Xcode"])
        XCTAssertEqual(model.memoryConsumers.map(\.name), ["Safari"])
        XCTAssertEqual(mock.systemInfoInvocations, 1)
        XCTAssertEqual(mock.resourceConsumersInvocations, 1)
        XCTAssertEqual(mock.resourceConsumersLastLimit, 6)
    }

    func testSystemFailureKeepsConsumerFactsAndReportsPartialCoverage() async {
        struct FixtureError: Error {}
        let mock = MockEmeraldEngine()
        mock.systemInfoResult = .failure(FixtureError())
        mock.resourceConsumersResult = FfiResourceConsumers(
            cpu: [Self.process(pid: 10, name: "Xcode", cpu: 42, memory: 900)],
            memory: []
        )
        let model = PerformanceViewModel(engine: mock)

        await model.refresh()

        XCTAssertEqual(model.loadState, .partial)
        XCTAssertNil(model.systemInfo)
        XCTAssertEqual(model.cpuConsumers.map(\.name), ["Xcode"])
        XCTAssertNotNil(model.errorMessage)
    }

    func testRatiosClampInvalidOrOutOfRangeValues() {
        XCTAssertEqual(PerformanceViewModel.normalizedRatio(used: 50, total: 100), 0.5)
        XCTAssertEqual(PerformanceViewModel.normalizedRatio(used: 150, total: 100), 1)
        XCTAssertEqual(PerformanceViewModel.normalizedRatio(used: 50, total: 0), 0)
    }

    func testAppStorePerformanceCapabilitiesAreObservationOnly() {
        XCTAssertFalse(PerformanceViewModel.appStoreCapabilities.canPurgeMemory)
        XCTAssertFalse(PerformanceViewModel.appStoreCapabilities.canFlushDNS)
        XCTAssertFalse(PerformanceViewModel.appStoreCapabilities.canTerminateProcesses)
        XCTAssertEqual(PerformanceViewModel.appStoreCapabilities.memoryPressure, .supported)
    }

    func testPressureStartsUnknownAndRAMRefreshCannotInventNormal() async throws {
        let mock = MockEmeraldEngine()
        mock.systemInfoResult = .success(Self.systemInfo)
        let model = PerformanceViewModel(engine: mock)
        XCTAssertEqual(model.memoryPressure, .unavailable)
        model.startPressureObservation()
        defer { model.stopPressureObservation() }
        let id = try XCTUnwrap(model.pressureObservationID)
        XCTAssertEqual(model.memoryPressure, .awaiting)
        model.startPressureObservation()
        XCTAssertEqual(model.pressureObservationID, id, "No duplicate source")
        model.stopPressureObservation()
        await model.refresh()
        XCTAssertEqual(model.memoryPressure, .unavailable)
        XCTAssertNil(model.pressureObservedAt)
    }

    func testPressureMapsOnlyExactPublicSignalsAndRejectsUnknownFlags() throws {
        let model = PerformanceViewModel(engine: MockEmeraldEngine())
        model.startPressureObservation()
        defer { model.stopPressureObservation() }
        let id = try XCTUnwrap(model.pressureObservationID)
        for (event, expected) in [(DispatchSource.MemoryPressureEvent.normal, ObservedMemoryPressure.normal),
                                  (.warning, .warning), (.critical, .critical)] {
            model.receivePressure(event, observationID: id)
            XCTAssertEqual(model.memoryPressure, expected)
            XCTAssertNotNil(model.pressureObservedAt)
        }
        for event in [DispatchSource.MemoryPressureEvent(rawValue: 0), [.normal, .critical], .init(rawValue: 128)] {
            model.receivePressure(event, observationID: id)
            XCTAssertEqual(model.memoryPressure, .invalidSignal)
            XCTAssertNil(model.pressureObservedAt)
        }
    }

    func testStoppedOrRestartedObserverRejectsLateEvents() throws {
        let model = PerformanceViewModel(engine: MockEmeraldEngine())
        model.startPressureObservation()
        let old = try XCTUnwrap(model.pressureObservationID)
        model.receivePressure(.warning, observationID: old)
        model.stopPressureObservation()
        model.receivePressure(.critical, observationID: old)
        XCTAssertEqual(model.memoryPressure, .unavailable)
        XCTAssertNil(model.pressureObservedAt)
        model.startPressureObservation()
        defer { model.stopPressureObservation() }
        let fresh = try XCTUnwrap(model.pressureObservationID)
        XCTAssertNotEqual(old, fresh)
        model.receivePressure(.normal, observationID: old)
        XCTAssertEqual(model.memoryPressure, .awaiting)
        model.receivePressure(.normal, observationID: fresh)
        XCTAssertEqual(model.memoryPressure, .normal)
    }

    func testDisabledPressureCapabilityCannotStartObserver() {
        let model = PerformanceViewModel(engine: MockEmeraldEngine(), capabilities: .init(
            canPurgeMemory: false, canFlushDNS: false, canTerminateProcesses: false, memoryPressure: .unavailable))
        model.startPressureObservation()
        XCTAssertNil(model.pressureObservationID)
        XCTAssertEqual(model.memoryPressure, .unavailable)
    }

    func testAllLocalesDescribePressureAsAnObservedSignal() throws {
        let keys = ["awaiting", "normal", "warning", "critical", "unavailable", "invalidSignal"]
            .map { "performance.pressure.state." + $0 }
            + ["waiting", "stopped", "invalid", "observed"].map { "performance.pressure.detail." + $0 }
        for locale in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let path = try XCTUnwrap(Bundle.main.path(forResource: locale, ofType: "lproj"))
            let bundle = try XCTUnwrap(Bundle(path: path))
            for key in keys { XCTAssertNotEqual(bundle.localizedString(forKey: key, value: nil, table: nil), key) }
        }
    }

    func testWorkspaceTabsMatchProductHierarchy() {
        XCTAssertEqual(SpeedView.Tab.allCases, [.overview, .consumers, .loginItems])
    }

    private static let systemInfo = FfiSystemInfo(
        cpuUsage: 37,
        cpuCount: 10,
        memoryTotal: 16_000,
        memoryUsed: 10_000,
        memoryAvailable: 6_000,
        swapTotal: 4_000,
        swapUsed: 1_000,
        diskTotal: 1_000_000,
        diskUsed: 600_000,
        diskAvailable: 400_000,
        batteryPercentage: nil,
        batteryCharging: nil,
        uptimeSeconds: 259_200,
        osName: "macOS",
        osVersion: "26.0",
        hostname: "fixture-mac"
    )

    private static func process(
        pid: UInt32,
        name: String,
        cpu: Float,
        memory: UInt64
    ) -> FfiProcessResourceUsage {
        FfiProcessResourceUsage(
            pid: pid,
            name: name,
            cpuUsage: cpu,
            memoryBytes: memory
        )
    }
}

/// A process with no app bundle is named by its program, never by a version number, and never
/// drawn as an initial.
final class ProcessPresentationTests: XCTestCase {
    /// A helper app inside another app (Firefox's plugin-container.app) shows the outer app's
    /// icon, not its own generic one; an app on its own keeps its icon.
    func testAHelperAppInsideAnotherAppShowsTheOuterAppsIcon() {
        XCTAssertEqual(ProcessPresentation.iconBundle(
            forRunningAppAt: "/Applications/Firefox.app/Contents/MacOS/plugin-container.app"), "/Applications/Firefox.app")
        XCTAssertNil(ProcessPresentation.iconBundle(forRunningAppAt: "/Applications/Firefox.app"))
    }

    func testAVersionNamedExecutableIsNamedByItsProgramFolder() {
        let claude = ProcessPresentation.programName(executableName: "2.1.312",
                                                     executablePath: "/Users/me/.local/share/claude/versions/2.1.312")
        XCTAssertEqual(claude.name, "Claude Code")
        XCTAssertEqual(claude.detail, "2.1.312")
        let tool = ProcessPresentation.programName(executableName: "1.4.0", executablePath: "/opt/tools/rgx/bin/1.4.0")
        XCTAssertEqual(tool.name, "rgx")
        XCTAssertEqual(tool.detail, "1.4.0")
    }

    func testAnOrdinaryExecutableKeepsItsNameAndSaysItIsACommandLineProgram() {
        let node = ProcessPresentation.programName(executableName: "node", executablePath: "/opt/homebrew/bin/node")
        XCTAssertEqual(node.name, "node")
        XCTAssertEqual(node.detail, String(localized: "performance.process.commandLine"))
    }

    func testAVersionWithoutAProgramFolderStaysTheExecutableName() {
        let bare = ProcessPresentation.programName(executableName: "2.0", executablePath: "/2.0")
        XCTAssertEqual(bare.name, "2.0")
        XCTAssertEqual(bare.detail, String(localized: "performance.process.commandLine"))
    }

    func testTheAppBundleAroundAHelperIsFound() {
        XCTAssertEqual(ProcessPresentation.enclosingBundle(
            of: "/Applications/Claude.app/Contents/Frameworks/Claude Helper.app/Contents/MacOS/Claude Helper"),
                       "/Applications/Claude.app")
        XCTAssertNil(ProcessPresentation.enclosingBundle(of: "/opt/homebrew/bin/node"))
    }
}
