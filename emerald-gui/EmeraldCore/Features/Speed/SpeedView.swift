import AppKit
import SwiftUI
import UniformTypeIdentifiers
@preconcurrency import EmeraldRustFFI

/// Capability truth for the App Store Performance surface. This screen
/// observes resource use and hands login-item management to macOS; it never
/// presents privileged maintenance or process-control actions as available.
struct PerformanceCapabilities: Equatable, Sendable {
    enum Availability: Equatable, Sendable {
        case supported
        case unavailable
    }

    let canPurgeMemory: Bool
    let canFlushDNS: Bool
    let canTerminateProcesses: Bool
    let memoryPressure: Availability
}

/// A public macOS pressure notification, never inferred from RAM/swap usage.
enum ObservedMemoryPressure: String, Equatable {
    case awaiting, normal, warning, critical, unavailable, invalidSignal

    init(event: DispatchSource.MemoryPressureEvent) {
        switch event {
        case .normal: self = .normal
        case .warning: self = .warning
        case .critical: self = .critical
        default: self = .invalidSignal // Zero/combined/unknown flags do not establish a current level.
        }
    }

    var title: String { NSLocalizedString("performance.pressure.state." + rawValue, comment: "") }
    var detail: String {
        let key: String
        switch self {
        case .awaiting: key = "waiting"
        case .unavailable: key = "stopped"
        case .invalidSignal: key = "invalid"
        default: key = "observed"
        }
        return NSLocalizedString("performance.pressure.detail." + key, comment: "")
    }
    /// Colour follows what macOS reported: only real pressure warns; no reading is grey.
    var tint: Color {
        switch self {
        case .normal: Theme.success
        case .warning: Theme.warning
        case .critical: Theme.danger
        case .awaiting, .unavailable, .invalidSignal: Theme.textSecondary
        }
    }
}

/// How the Performance lists show a process: the app's own icon and name when it has a bundle, as on
/// the Applications screen; otherwise one generic icon and the program's name, never an initial.
enum ProcessPresentation {
    struct Entry {
        let name: String
        /// Grey, before the PID: the version a program is installed under, or "Command-line program".
        let detail: String?
        let icon: NSImage
    }

    @MainActor static let genericIcon = NSWorkspace.shared.icon(for: .unixExecutable)
    /// Programs installed as one file per version, named after the folder above their versions.
    private static let knownPrograms = ["claude": "Claude Code"]
    private static let genericFolders: Set<String> = ["versions", "version", "bin", "libexec", "lib", "share",
                                                      "current", "latest", "releases", ".local"]

    static func isVersion(_ name: String) -> Bool {
        let parts = (name.hasPrefix("v") ? String(name.dropFirst()) : name)
            .split(separator: ".", omittingEmptySubsequences: false)
        return parts.count >= 2 && parts.allSatisfy { !$0.isEmpty && $0.allSatisfy(\.isNumber) }
    }

    /// A process without an app bundle: its executable's name, unless that is a version
    /// ("2.1.312"), then the program folder above it ("Claude Code"), with the version in grey.
    static func programName(executableName: String, executablePath: String?) -> (name: String, detail: String?) {
        let commandLine = String(localized: "performance.process.commandLine")
        guard isVersion(executableName), let executablePath,
              let program = (executablePath as NSString).pathComponents.dropLast().reversed().first(where: {
                  $0 != "/" && !isVersion($0) && !genericFolders.contains($0.lowercased())
              }) else { return (executableName, commandLine) }
        return (knownPrograms[program.lowercased()] ?? program, executableName)
    }

    /// The outermost app bundle holding an executable (a helper's app), if any.
    static func enclosingBundle(of executablePath: String) -> String? {
        let components = (executablePath as NSString).pathComponents
        guard let index = components.firstIndex(where: { $0.hasSuffix(".app") }) else { return nil }
        return NSString.path(withComponents: Array(components[...index]))
    }

    /// The bundle whose icon a running app shows: the outer app when the app is a helper inside
    /// another one (Firefox's plugin-container.app has only a generic icon), else nil for its own.
    static func iconBundle(forRunningAppAt bundlePath: String) -> String? {
        enclosingBundle(of: bundlePath).flatMap { $0 == bundlePath ? nil : $0 }
    }

    @MainActor
    static func entry(pid: UInt32, name: String, icons: inout [String: NSImage]) -> Entry {
        func bundleIcon(_ path: String) -> NSImage {
            if let cached = icons[path] { return cached }
            let icon = NSWorkspace.shared.icon(forFile: path)
            icons[path] = icon
            return icon
        }
        if let app = NSRunningApplication(processIdentifier: pid_t(pid)), let bundle = app.bundleURL {
            let icon = iconBundle(forRunningAppAt: bundle.path).map(bundleIcon) ?? app.icon ?? bundleIcon(bundle.path)
            return Entry(name: app.localizedName ?? name, detail: nil, icon: icon)
        }
        let path = executablePath(pid)
        if let path, let bundle = enclosingBundle(of: path) {
            return Entry(name: name, detail: nil, icon: bundleIcon(bundle))
        }
        let program = programName(executableName: name, executablePath: path)
        return Entry(name: program.name, detail: program.detail, icon: genericIcon)
    }

    /// The process's executable (the sandbox allows reading other processes' paths).
    static func executablePath(_ pid: UInt32) -> String? {
        var buffer = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
        return proc_pidpath(pid_t(pid), &buffer, UInt32(buffer.count)) > 0 ? String(cString: buffer) : nil
    }
}

@MainActor
final class PerformanceViewModel: ObservableObject {
    enum LoadState: Equatable {
        case loading
        case loaded
        case partial
        case failed
    }

    static let appStoreCapabilities = PerformanceCapabilities(
        canPurgeMemory: false,
        canFlushDNS: false,
        canTerminateProcesses: false,
        memoryPressure: .supported
    )

    @Published private(set) var loadState: LoadState = .loading
    @Published private(set) var systemInfo: FfiSystemInfo?
    @Published private(set) var cpuConsumers: [FfiProcessResourceUsage] = []
    @Published private(set) var memoryConsumers: [FfiProcessResourceUsage] = []
    /// Icon and name per pid, as the Applications screen shows apps.
    @Published private(set) var presentations: [UInt32: ProcessPresentation.Entry] = [:]
    private var bundleIcons: [String: NSImage] = [:]
    @Published private(set) var errorMessage: String?
    @Published private(set) var memoryPressure: ObservedMemoryPressure = .unavailable
    @Published private(set) var pressureObservedAt: Date?
    private(set) var pressureObservationID: UUID?
    private var pressureSource: (any DispatchSourceMemoryPressure)?

    let capabilities: PerformanceCapabilities
    private let engine: any EmeraldServiceProtocol

    init(
        engine: any EmeraldServiceProtocol = EmeraldBridge.shared,
        capabilities: PerformanceCapabilities = PerformanceViewModel.appStoreCapabilities
    ) {
        self.engine = engine
        self.capabilities = capabilities
    }

    deinit { pressureSource?.cancel() }

    func startPressureObservation() {
        guard capabilities.memoryPressure == .supported, pressureSource == nil else { return }
        let id = UUID()
        pressureObservationID = id
        memoryPressure = .awaiting
        pressureObservedAt = nil
        let source = DispatchSource.makeMemoryPressureSource(eventMask: [.normal, .warning, .critical], queue: .main)
        pressureSource = source
        source.setEventHandler { [weak self, weak source] in
            guard let event = source?.data else { return }
            Task { @MainActor [weak self] in
                self?.receivePressure(event, observationID: id)
            }
        }
        source.activate()
    }

    func stopPressureObservation() {
        pressureObservationID = nil
        pressureSource?.cancel()
        pressureSource = nil
        memoryPressure = .unavailable
        pressureObservedAt = nil
    }

    /// The live source and deterministic tests use this same lifetime guard.
    func receivePressure(_ event: DispatchSource.MemoryPressureEvent, observationID: UUID) {
        guard pressureSource != nil, pressureObservationID == observationID else { return }
        memoryPressure = ObservedMemoryPressure(event: event)
        pressureObservedAt = memoryPressure == .invalidSignal ? nil : Date()
    }

    var pressureDetail: String {
        guard let pressureObservedAt else { return memoryPressure.detail }
        return memoryPressure.detail + " " + pressureObservedAt.formatted(date: .abbreviated, time: .standard)
    }

    func refresh() async {
        loadState = .loading
        errorMessage = nil

        do {
            systemInfo = try await engine.getSystemInfo()
        } catch {
            systemInfo = nil
            errorMessage = String(localized: "performance.error.system")
        }

        let consumers = await engine.getResourceConsumers(limit: 6)
        cpuConsumers = consumers.cpu
        memoryConsumers = consumers.memory
        var entries: [UInt32: ProcessPresentation.Entry] = [:]
        for row in consumers.cpu + consumers.memory where entries[row.pid] == nil {
            entries[row.pid] = ProcessPresentation.entry(pid: row.pid, name: row.name, icons: &bundleIcons)
        }
        presentations = entries

        if systemInfo != nil {
            loadState = .loaded
        } else if !cpuConsumers.isEmpty || !memoryConsumers.isEmpty {
            loadState = .partial
        } else {
            loadState = .failed
        }
    }

    static func normalizedRatio(used: UInt64, total: UInt64) -> Double {
        guard total > 0 else { return 0 }
        return min(max(Double(used) / Double(total), 0), 1)
    }

#if DEBUG
    static func makeUITestFixture() -> PerformanceViewModel {
        let model = PerformanceViewModel()
        model.systemInfo = FfiSystemInfo(
            cpuUsage: 37,
            cpuCount: 10,
            memoryTotal: 17_179_869_184,
            memoryUsed: 10_737_418_240,
            memoryAvailable: 6_442_450_944,
            swapTotal: 4_294_967_296,
            swapUsed: 1_073_741_824,
            diskTotal: 1_000_204_886_016,
            diskUsed: 612_032_839_680,
            diskAvailable: 388_172_046_336,
            batteryPercentage: 78,
            batteryCharging: false,
            uptimeSeconds: 277_200,
            osName: "macOS",
            osVersion: "26.0",
            hostname: "Emerald Mac"
        )
        model.cpuConsumers = [
            .init(pid: 812, name: "Xcode", cpuUsage: 31.8, memoryBytes: 2_147_483_648),
            .init(pid: 422, name: "Safari", cpuUsage: 14.2, memoryBytes: 1_503_238_144),
            .init(pid: 205, name: "WindowServer", cpuUsage: 8.6, memoryBytes: 724_566_016),
            .init(pid: 991, name: "Figma", cpuUsage: 5.1, memoryBytes: 1_288_490_188),
        ]
        model.memoryConsumers = [
            .init(pid: 812, name: "Xcode", cpuUsage: 31.8, memoryBytes: 2_147_483_648),
            .init(pid: 422, name: "Safari", cpuUsage: 14.2, memoryBytes: 1_503_238_144),
            .init(pid: 991, name: "Figma", cpuUsage: 5.1, memoryBytes: 1_288_490_188),
            .init(pid: 205, name: "WindowServer", cpuUsage: 8.6, memoryBytes: 724_566_016),
        ]
        model.loadState = .loaded
        return model
    }
#endif
}

/// One product-level Performance workspace. The hierarchy follows the useful
/// monitor pattern users expect from a commercial Mac utility, while every
/// value and action remains honest about the App Store sandbox.
struct SpeedView: View {
    enum Tab: String, CaseIterable, Identifiable {
        case overview
        case consumers
        case loginItems

        var id: String { rawValue }

        var title: String {
            switch self {
            case .overview: return String(localized: "performance.tab.overview")
            case .consumers: return String(localized: "performance.tab.consumers")
            case .loginItems: return String(localized: "performance.tab.loginItems")
            }
        }

        var icon: String {
            switch self {
            case .overview: return "gauge.with.dots.needle.67percent"
            case .consumers: return "list.bullet.rectangle"
            case .loginItems: return "power"
            }
        }
    }

    @StateObject private var model: PerformanceViewModel
    @State private var selectedTab: Tab = .overview
    @Environment(\.emeraldReduceMotion) private var reduceMotion
    @Environment(AppState.self) private var appState

    init() {
#if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-uiTestPerformanceFixture") {
            _model = StateObject(wrappedValue: .makeUITestFixture())
        } else {
            _model = StateObject(wrappedValue: PerformanceViewModel())
        }
#else
        _model = StateObject(wrappedValue: PerformanceViewModel())
#endif
    }

    var body: some View {
        GeometryReader { proxy in
            VStack(spacing: 0) {
                workspaceHeader
                tabBar
                Divider()
                tabContent
                    .frame(minHeight: 0, maxHeight: .infinity)
            }
            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .top)
            .clipped()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Theme.surfacePrimary)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("performance.workspace")
        .task {
#if DEBUG
            guard !ProcessInfo.processInfo.arguments.contains("-uiTestPerformanceFixture") else { return }
#endif
            model.startPressureObservation()
            await model.refresh()
        }
        .onDisappear { model.stopPressureObservation() }
    }

    private var workspaceHeader: some View {
        // The read-only promise is a chip; what it means is behind ⓘ.
        ScreenHeader(
            icon: "gauge.with.dots.needle.67percent",
            tint: Theme.Tile.performance,
            title: String(localized: "performance.title"),
            subtitle: String(localized: "performance.subtitle"),
            info: String(localized: "performance.readOnly.detail"),
            infoIdentifier: "performance.info"
        ) {
            HStack(spacing: Theme.Spacing.sm) {
                StatusChip(icon: "eye.fill", text: String(localized: "performance.readOnly.title"),
                           detail: String(localized: "performance.readOnly.detail"))
                    .accessibilityIdentifier("performance.readOnlyNotice")
                EmeraldButton(title: String(localized: "performance.refresh"), icon: "arrow.clockwise",
                              style: .secondary, size: .small, isDisabled: model.loadState == .loading) {
                    Task { await model.refresh() }
                }
                .accessibilityIdentifier("performance.refresh")
            }
        }
        .padding(.horizontal, Theme.Spacing.xl)
        .padding(.top, Theme.Spacing.md)
        .padding(.bottom, Theme.Spacing.sm)
    }

    private var tabBar: some View {
        HStack(spacing: 2) {
            ForEach(Tab.allCases) { tab in
                Button {
                    withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                        selectedTab = tab
                    }
                } label: {
                    Label(tab.title, systemImage: tab.icon)
                        .font(.system(size: 13, weight: .medium))
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                        .background(
                            selectedTab == tab ? Theme.speed.opacity(0.14) : Color.clear,
                            in: RoundedRectangle(cornerRadius: 8)
                        )
                        .foregroundStyle(selectedTab == tab ? Theme.speed : .secondary)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selectedTab == tab ? .isSelected : [])
                .accessibilityIdentifier("performance.tab.\(tab.rawValue)")
            }

            Spacer()
        }
        .padding(.horizontal, Theme.Spacing.xl)
        .padding(.vertical, Theme.Spacing.xs)
    }

    @ViewBuilder
    private var tabContent: some View {
        switch selectedTab {
        case .overview:
            overview
        case .consumers:
            consumers
        case .loginItems:
            loginItems
        }
    }

    private var overview: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
                if let info = model.systemInfo {
                    summary
                    LazyVGrid(
                        columns: Array(repeating: GridItem(.flexible(), spacing: Theme.Spacing.md), count: 4),
                        spacing: Theme.Spacing.md
                    ) {
                        metricCard(
                            title: String(localized: "performance.metric.cpu"),
                            value: String(format: "%.0f%%", clampedCPU(info.cpuUsage)),
                            detail: String(format: String(localized: "performance.metric.cpu.detail"), info.cpuCount),
                            progress: Double(clampedCPU(info.cpuUsage)) / 100,
                            icon: "cpu",
                            tint: Theme.speed,
                            identifier: "performance.metric.cpu"
                        )
                        metricCard(
                            title: String(localized: "performance.metric.memory"),
                            value: info.memoryUsed.formattedMemoryBytes,
                            detail: String(format: String(localized: "performance.metric.memory.detail"), info.memoryTotal.formattedMemoryBytes),
                            progress: PerformanceViewModel.normalizedRatio(used: info.memoryUsed, total: info.memoryTotal),
                            icon: "memorychip",
                            tint: Theme.applications,
                            identifier: "performance.metric.memory"
                        )
                        metricCard(
                            title: String(localized: "performance.metric.swap"),
                            value: info.swapUsed.formattedMemoryBytes,
                            detail: String(format: String(localized: "performance.metric.swap.detail"), info.swapTotal.formattedMemoryBytes),
                            progress: PerformanceViewModel.normalizedRatio(used: info.swapUsed, total: info.swapTotal),
                            icon: "arrow.left.arrow.right.square",
                            tint: Theme.info,
                            identifier: "performance.metric.swap"
                        )
                        metricCard(
                            title: String(localized: "performance.metric.uptime"),
                            value: uptimeValue(info.uptimeSeconds),
                            detail: String(localized: "performance.metric.uptime.detail"),
                            progress: nil,
                            icon: "clock.arrow.circlepath",
                            tint: Theme.speed,
                            identifier: "performance.metric.uptime"
                        )
                    }

                    HStack(alignment: .top, spacing: Theme.Spacing.md) {
                        statusCard(
                            icon: "waveform.path.ecg",
                            title: String(localized: "performance.pressure.title"),
                            status: model.memoryPressure.title,
                            detail: model.pressureDetail,
                            tint: model.memoryPressure.tint,
                            identifier: "performance.pressure." + model.memoryPressure.rawValue
                        )
                        statusCard(
                            icon: "internaldrive",
                            title: String(localized: "performance.storage.title"),
                            // The sidebar's figure (space for important use, purgeable included), so
                            // the two never disagree; the engine's own reading only when that is unknown.
                            status: appState.disk.capacity.map { UInt64(clamping: $0.availableBytes) }
                                .map(\.formattedBytes) ?? info.diskAvailable.formattedBytes,
                            detail: String(localized: "performance.storage.detail"),
                            tint: Theme.files,
                            identifier: "performance.storage"
                        )
                        statusCard(
                            icon: "shield.checkered",
                            title: String(localized: "performance.safety.title"),
                            status: String(localized: "performance.safety.status"),
                            detail: String(localized: "performance.safety.detail"),
                            tint: Theme.success,
                            identifier: "performance.safety"
                        )
                    }
                } else if model.loadState == .loading {
                    ProgressView(String(localized: "performance.loading"))
                        .frame(maxWidth: .infinity, minHeight: 260)
                } else {
                    // Nothing could be read: neutral, nothing was changed; refreshing is the one thing to do.
                    ResultSummary(
                        tone: .neutral,
                        conclusion: String(localized: "performance.error.title"),
                        note: model.errorMessage ?? String(localized: "performance.error.system"),
                        action: ResultAction(title: String(localized: "performance.refresh"), icon: "arrow.clockwise",
                                             identifier: "performance.error.refresh") {
                            Task { await model.refresh() }
                        },
                        identifier: "performance.error"
                    ) { EmptyView() }
                }
            }
            .padding(Theme.Spacing.xl)
        }
        .accessibilityIdentifier("performance.overview")
    }

    /// What macOS says about memory, in one line, coloured by that reading only. Real pressure
    /// offers the apps using memory; readings that could not be taken are the grey note.
    private var summary: some View {
        let pressure = model.memoryPressure
        let conclusion: String.LocalizationValue
        let tone: ResultTone
        switch pressure {
        case .normal: (conclusion, tone) = ("performance.result.normal", .calm)
        case .warning: (conclusion, tone) = ("performance.result.warning", .attention)
        case .critical: (conclusion, tone) = ("performance.result.critical", .danger)
        case .awaiting, .unavailable, .invalidSignal: (conclusion, tone) = ("performance.result.noReading", .neutral)
        }
        let isPressured = pressure == .warning || pressure == .critical
        return ResultSummary(
            tone: tone,
            conclusion: String(localized: conclusion),
            note: model.loadState == .partial || model.loadState == .failed
                ? model.errorMessage ?? String(localized: "performance.error.system") : nil,
            action: isPressured
                ? ResultAction(title: String(localized: "performance.result.seeConsumers"), icon: "list.bullet",
                               identifier: "performance.summary.consumers") { selectedTab = .consumers }
                : nil,
            nextStep: isPressured ? nil : String(localized: "result.nothingToDo"),
            identifier: "performance.summary"
        ) {
            ResultDetailLine(text: model.pressureDetail)
        }
    }

    private func metricCard(
        title: String,
        value: String,
        detail: String,
        progress: Double?,
        icon: String,
        tint: Color,
        identifier: String
    ) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            HStack {
                Image(systemName: icon)
                    .foregroundStyle(tint)
                Text(title)
                    .font(Theme.Font.cardTitle)
                Spacer()
            }

            Text(value)
                .font(.system(size: 25, weight: .bold, design: .rounded))
                .monospacedDigit()
                .lineLimit(1)
                .minimumScaleFactor(0.75)

            if let progress {
                ProgressView(value: progress)
                    .tint(tint)
            } else {
                Rectangle()
                    .fill(tint.opacity(0.25))
                    .frame(height: 4)
                    .clipShape(Capsule())
            }

            Text(detail)
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .lineLimit(1)
        }
        .padding(Theme.Spacing.lg)
        .frame(maxWidth: .infinity, minHeight: 145, alignment: .topLeading)
        .background(Theme.surfaceSecondary, in: RoundedRectangle(cornerRadius: Theme.Radius.lg))
        .overlay {
            RoundedRectangle(cornerRadius: Theme.Radius.lg)
                .stroke(Theme.divider, lineWidth: 1)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(identifier)
    }

    private func statusCard(
        icon: String,
        title: String,
        status: String,
        detail: String,
        tint: Color,
        identifier: String
    ) -> some View {
        HStack(alignment: .top, spacing: Theme.Spacing.md) {
            RoundedRectangle(cornerRadius: 8)
                .fill(tint.opacity(0.14))
                .frame(width: 38, height: 38)
                .overlay {
                    Image(systemName: icon)
                        .foregroundStyle(tint)
                }
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 4) {
                Text(title)
                    .font(Theme.Font.cardTitle)
                Text(status)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(tint)
                Text(detail)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Spacer(minLength: 0)
        }
        .padding(Theme.Spacing.lg)
        .frame(maxWidth: .infinity, minHeight: 118, alignment: .topLeading)
        .background(Theme.surfaceSecondary, in: RoundedRectangle(cornerRadius: Theme.Radius.lg))
        .overlay {
            RoundedRectangle(cornerRadius: Theme.Radius.lg)
                .stroke(Theme.divider, lineWidth: 1)
        }
        // Contain, not combine: the audit samples a merged element across its tinted icon tile.
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(identifier)
    }

    private var consumers: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                HStack {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(String(localized: "performance.consumers.title"))
                            .font(Theme.Font.sectionHeader)
                        Text(String(localized: "performance.consumers.detail"))
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.textSecondary)
                    }
                    Spacer()
                    Label(String(localized: "performance.readOnly.badge"), systemImage: "eye")
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.speed)
                }

                HStack(alignment: .top, spacing: Theme.Spacing.md) {
                    consumerPanel(
                        title: String(localized: "performance.consumers.cpu"),
                        icon: "cpu",
                        rows: model.cpuConsumers,
                        tint: Theme.speed,
                        mode: .cpu
                    )
                    consumerPanel(
                        title: String(localized: "performance.consumers.memory"),
                        icon: "memorychip",
                        rows: model.memoryConsumers,
                        tint: Theme.applications,
                        mode: .memory
                    )
                }
            }
            .padding(Theme.Spacing.xl)
        }
        .accessibilityIdentifier("performance.consumers")
    }

    private enum ConsumerMode {
        case cpu
        case memory
    }

    private func consumerPanel(
        title: String,
        icon: String,
        rows: [FfiProcessResourceUsage],
        tint: Color,
        mode: ConsumerMode
    ) -> some View {
        VStack(spacing: 0) {
            HStack {
                Label(title, systemImage: icon)
                    .font(Theme.Font.cardTitle)
                    .foregroundStyle(tint)
                Spacer()
            }
            .padding(Theme.Spacing.lg)

            Divider()

            if rows.isEmpty {
                ContentUnavailableView(
                    String(localized: "performance.consumers.empty"),
                    systemImage: "list.bullet.rectangle",
                    description: Text(String(localized: "performance.consumers.empty.detail"))
                )
                .frame(minHeight: 220)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(rows.enumerated()), id: \.element.pid) { index, row in
                        consumerRow(row, rank: index + 1, tint: tint, mode: mode)
                        if index < rows.count - 1 {
                            Divider().padding(.leading, 54)
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .top)
        .background(Theme.surfaceSecondary, in: RoundedRectangle(cornerRadius: Theme.Radius.lg))
        .overlay {
            RoundedRectangle(cornerRadius: Theme.Radius.lg)
                .stroke(Theme.divider, lineWidth: 1)
        }
    }

    private func consumerRow(
        _ row: FfiProcessResourceUsage,
        rank: Int,
        tint: Color,
        mode: ConsumerMode
    ) -> some View {
        HStack(spacing: Theme.Spacing.md) {
            Text("\(rank)")
                .font(.system(size: 11, weight: .semibold, design: .rounded))
                .foregroundStyle(Theme.textSecondary)
                .frame(width: 18)

            let presentation = model.presentations[row.pid]
            Image(nsImage: presentation?.icon ?? ProcessPresentation.genericIcon)
                .resizable()
                .interpolation(.high)
                .frame(width: 32, height: 32)
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(presentation?.name ?? row.name)
                    .font(.system(size: 13, weight: .medium))
                    .lineLimit(1)
                Text([presentation?.detail, "PID \(row.pid)"].compactMap { $0 }.joined(separator: " · "))
                    .font(.system(size: 10))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
            }

            Spacer()

            Text(mode == .cpu ? String(format: "%.1f%%", row.cpuUsage) : row.memoryBytes.formattedMemoryBytes)
                .font(.system(size: 12, weight: .semibold, design: .rounded))
                .monospacedDigit()
        }
        .padding(.horizontal, Theme.Spacing.lg)
        .frame(height: 54)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("performance.consumer.\(mode == .cpu ? "cpu" : "memory").\(row.pid)")
    }

    private var loginItems: some View {
        ScrollView {
            HStack(alignment: .top, spacing: Theme.Spacing.xl) {
                VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
                    RoundedRectangle(cornerRadius: Theme.Radius.lg)
                        .fill(Theme.speed.opacity(0.14))
                        .frame(width: 64, height: 64)
                        .overlay {
                            Image(systemName: "power")
                                .font(.system(size: 28, weight: .semibold))
                                .foregroundStyle(Theme.speed)
                        }

                    Text(String(localized: "performance.loginItems.title"))
                        .font(Theme.Font.screenTitle)
                    Text(String(localized: "performance.loginItems.detail"))
                        .font(Theme.Font.body)
                        .foregroundStyle(Theme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)

                    Button {
                        openLoginItemsSettings()
                    } label: {
                        Label(String(localized: "performance.loginItems.open"), systemImage: "arrow.up.forward.app")
                            .frame(minWidth: 180)
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.speed)
                    .controlSize(.large)
                    .accessibilityIdentifier("performance.loginItems.openSettings")
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(Theme.Spacing.xl)
                .background(Theme.surfaceSecondary, in: RoundedRectangle(cornerRadius: Theme.Radius.lg))

                VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
                    Text(String(localized: "performance.loginItems.review.title"))
                        .font(Theme.Font.sectionHeader)
                    loginStep(
                        number: 1,
                        title: String(localized: "performance.loginItems.step1.title"),
                        detail: String(localized: "performance.loginItems.step1.detail")
                    )
                    loginStep(
                        number: 2,
                        title: String(localized: "performance.loginItems.step2.title"),
                        detail: String(localized: "performance.loginItems.step2.detail")
                    )
                    loginStep(
                        number: 3,
                        title: String(localized: "performance.loginItems.step3.title"),
                        detail: String(localized: "performance.loginItems.step3.detail")
                    )
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(Theme.Spacing.xl)
                .background(Theme.surfaceSecondary, in: RoundedRectangle(cornerRadius: Theme.Radius.lg))
            }
            .padding(Theme.Spacing.xl)
        }
        .accessibilityIdentifier("performance.loginItems")
    }

    private func loginStep(number: Int, title: String, detail: String) -> some View {
        HStack(alignment: .top, spacing: Theme.Spacing.md) {
            Text("\(number)")
                .font(.system(size: 12, weight: .bold, design: .rounded))
                .foregroundStyle(Theme.speed)
                .frame(width: 28, height: 28)
                .background(Circle().fill(Theme.speed.opacity(0.14)))

            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(Theme.Font.cardTitle)
                Text(detail)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func openLoginItemsSettings() {
        guard let url = URL(string: "x-apple.systempreferences:com.apple.LoginItems-Settings.extension") else { return }
        NSWorkspace.shared.open(url)
    }

    private func clampedCPU(_ value: Float) -> Float {
        min(max(value, 0), 100)
    }

    private func uptimeValue(_ seconds: UInt64) -> String {
        let days = seconds / 86_400
        let hours = (seconds % 86_400) / 3_600
        return String(format: String(localized: "performance.metric.uptime.value"), days, hours)
    }
}

#Preview {
    SpeedView()
        .environment(AppState())
        .frame(width: 1000, height: 720)
}
