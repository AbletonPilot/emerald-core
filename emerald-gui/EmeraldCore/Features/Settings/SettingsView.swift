import ServiceManagement
import SwiftUI
import EmeraldRustFFI

/// Application settings view displayed in the Settings scene.
struct SettingsView: View {
    @Environment(AppState.self) private var appState
    /// The open tab in the scene's app storage (the test store in test processes), so SwiftUI
    /// does not keep its own index in the user's preferences.
    @AppStorage("settings.selectedTab") private var selectedTab = 0

    var body: some View {
        TabView(selection: $selectedTab) {
            GeneralSettingsTab()
                .tabItem {
                    Label(String(localized: "settings.tab.general"), systemImage: "gear")
                }
                .tag(0)

            PermissionsSettingsTab(appState: appState)
                .tabItem {
                    Label(String(localized: "settings.tab.permissions"), systemImage: "lock.shield")
                }
                .tag(1)

            ExclusionsSettingsTab(appState: appState)
                .tabItem {
                    Label(String(localized: "settings.tab.exclusions"), systemImage: "nosign")
                }
                .tag(2)

#if DIRECT_DISTRIBUTION
            ScheduleSettingsTab()
                .tabItem {
                    Label(String(localized: "settings.tab.schedule"), systemImage: "calendar.badge.clock")
                }
                .tag(4)
#endif

            AboutSettingsTab()
                .tabItem {
                    Label(String(localized: "settings.tab.about"), systemImage: "info.circle")
                }
                .tag(3)
        }
        .frame(width: 600, height: 480)
    }
}

// MARK: - General

private struct GeneralSettingsTab: View {
    @Environment(AppState.self) private var appState
    @AppStorage(MenuBarConsentPolicy.preferenceKey) private var showMenuBarIcon = true
    @AppStorage(AppLanguage.storageKey) private var languageOverride = AppLanguage.system.rawValue
    @State private var showRelaunchAlert = false
    @StateObject private var loginItem = LoginItemSetting()

    var body: some View {
        Form {
            Section(String(localized: "settings.section.appearance")) {
                Picker(String(localized: "settings.theme"), selection: Binding(
                    get: { appState.appearanceMode },
                    set: { appState.setAppearanceMode($0) }
                )) {
                    ForEach(AppearanceMode.allCases) { mode in
                        Label(mode.localizedName, systemImage: mode.icon)
                            .tag(mode)
                    }
                }
                .pickerStyle(.segmented)
            }

            Section(String(localized: "settings.section.language")) {
                Picker(String(localized: "settings.language.title"), selection: $languageOverride) {
                    ForEach(AppLanguage.allCases) { language in
                        Text(language.displayName).tag(language.rawValue)
                    }
                }
                .onChange(of: languageOverride) { old, new in
                    guard old != new, let language = AppLanguage(rawValue: new) else { return }
                    language.apply()
                    showRelaunchAlert = true
                }
                Text(String(localized: "settings.language.footnote"))
                    .font(.caption)
                    .foregroundStyle(Theme.textSecondary)
            }

            Section(String(localized: "settings.section.general")) {
                Toggle(String(localized: "settings.general.showMenuBar"), isOn: $showMenuBarIcon)
                Text(String(localized: "settings.general.showMenuBar.description"))
                    .font(.caption)
                    .foregroundStyle(Theme.textSecondary)
                // Purge: only with the menu bar icon, the one way back to an app opened at login.
                if showMenuBarIcon {
                    Toggle(String(localized: "settings.general.openAtLogin"),
                           isOn: Binding(get: { loginItem.isEnabled }, set: { loginItem.set($0) }))
                        .accessibilityIdentifier("settings.general.openAtLogin")
                    Text(String(localized: loginItem.needsApproval
                                ? "settings.general.openAtLogin.approval" : "settings.general.openAtLogin.description"))
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)
                }
            }

            Section(String(localized: "applications.title")) {
                Text(String(localized: "applications.workspace.capability.detail"))
                    .font(.callout)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("settings.applications.removalGuidance")
            }
        }
        .formStyle(.grouped)
        .padding()
        .onAppear { loginItem.refresh() }
        .onChange(of: showMenuBarIcon) { _, shown in
            if !shown { loginItem.menuBarTurnedOff() }
        }
        .alert(String(localized: "settings.language.relaunch.title"), isPresented: $showRelaunchAlert) {
            Button(String(localized: "settings.language.relaunch.now")) {
                AppLanguage.relaunchApp()
            }
            Button(String(localized: "settings.language.relaunch.later"), role: .cancel) {}
        } message: {
            Text(String(localized: "settings.language.relaunch.message"))
        }
    }
}

// MARK: - Open at login

// Adapted from Purge's LoginItemRegistrar and StartupPreferenceStore
// (https://github.com/jithin-sabu/purge-app, commit 7ef669531addc5e8992104895dac23949c2b685f).
// MIT License, Copyright (c) 2026 Jithin Sabu.

protocol LoginItemControlling {
    var status: SMAppService.Status { get }
    func register() throws
    func unregister() throws
}

struct SystemLoginItem: LoginItemControlling {
    var status: SMAppService.Status { SMAppService.mainApp.status }
    func register() throws { try SMAppService.mainApp.register() }
    func unregister() throws { try SMAppService.mainApp.unregister() }
}

#if DEBUG
/// What test processes use, so no test reaches the real login items.
final class InMemoryLoginItem: LoginItemControlling {
    var status: SMAppService.Status = .notRegistered
    func register() throws { status = .enabled }
    func unregister() throws { status = .notRegistered }
}
#endif

/// Open at login: off unless the user turns it on. macOS owns the answer (it can be changed in
/// System Settings), so it is read back from the system, never stored.
@MainActor
final class LoginItemSetting: ObservableObject {
    @Published private(set) var isEnabled = false
    @Published private(set) var needsApproval = false
    private let item: any LoginItemControlling

    init(item: (any LoginItemControlling)? = nil) {
        #if DEBUG
        self.item = item ?? (TestProcessIsolation.isolatesSystemState ? InMemoryLoginItem() : SystemLoginItem())
        #else
        self.item = item ?? SystemLoginItem()
        #endif
        refresh()
    }

    func refresh() {
        let status = item.status
        if isEnabled != (status == .enabled) { isEnabled = status == .enabled }
        if needsApproval != (status == .requiresApproval) { needsApproval = status == .requiresApproval }
    }

    /// Registration can fail (a managed Mac), so the toggle shows what the system did.
    func set(_ enabled: Bool) {
        if enabled { try? item.register() } else { try? item.unregister() }
        refresh()
    }

    /// Without the menu bar icon, an app opened at login has no way back but its window,
    /// so leaving the menu bar removes the item, one still awaiting approval too (Purge #177).
    func menuBarTurnedOff() {
        if item.status == .enabled || item.status == .requiresApproval { set(false) }
    }
}

/// In-app language override (CMM-style): defaults to following the
/// system language (the bundle ships en + ko and macOS picks per the
/// user's preferred-language list); an explicit choice pins the app via
/// the per-app `AppleLanguages` override, applied on next launch.
enum AppLanguage: String, CaseIterable, Identifiable {
    case system
    case english = "en"
    case korean = "ko"
    case japanese = "ja"
    case chinese = "zh-Hans"
    case french = "fr"
    case german = "de"
    case spanish = "es"

    static let storageKey = "appLanguageOverride"

    var id: String { rawValue }

    /// Each language names itself (endonym) — standard language-picker
    /// convention, so users can find their own language regardless of
    /// the currently active UI language.
    var displayName: String {
        switch self {
        case .system:   return String(localized: "settings.language.system")
        case .english:  return "English"
        case .korean:   return "한국어"
        case .japanese: return "日本語"
        case .chinese:  return "简体中文"
        case .french:   return "Français"
        case .german:   return "Deutsch"
        case .spanish:  return "Español"
        }
    }

    /// Writes (or clears) the per-app language override. Takes effect on
    /// the next launch — callers show the relaunch prompt.
    func apply(to defaults: UserDefaults = .standard) {
        switch self {
        case .system:
            defaults.removeObject(forKey: "AppleLanguages")
        case .english, .korean, .japanese, .chinese, .french, .german, .spanish:
            defaults.set([rawValue], forKey: "AppleLanguages")
        }
    }

    /// Relaunches the app so the language override takes effect.
    static func relaunchApp() {
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.createsNewApplicationInstance = true
        NSWorkspace.shared.openApplication(
            at: Bundle.main.bundleURL,
            configuration: configuration
        ) { _, _ in }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) {
            NSApp.terminate(nil)
        }
    }
}

// MARK: - Permissions

struct PermissionsSettingsTab: View {
    let appState: AppState
    @State private var isSelectingFolder = false
    @State private var requestState: AccessState?
    @State private var confirmsHomeRemoval = false
    /// Project Security's OSV.dev lookup: "" until asked, then granted or declined.
    @AppStorage(OSVConsent.storageKey) private var osvConsent = ""

    var body: some View {
        Form {
            Section {
                // One sentence in view; how access works is behind ⓘ.
                HStack(alignment: .firstTextBaseline, spacing: Theme.Spacing.xs) {
                    Text(String(localized: "folderAccess.explanation"))
                        .font(.callout.weight(.semibold))
                    InfoButton(identifier: "settings.permissions.info") {
                        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                            InfoText(text: String(localized: "settings.permissions.noAccessNeeded"))
                            InfoText(text: String(localized: "folderAccess.scope"))
                            InfoText(text: String(localized: "folderAccess.deletion"))
                        }
                    }
                }
            } header: {
                Text(String(localized: "settings.permissions.folderAccess"))
            }

            Section {
                HStack(alignment: .top) {
                    HomeAccessRequest()
                        .environment(appState)
                    Spacer()
                    if appState.homeGrant() != nil {
                        Button(String(localized: "settings.home.remove"), role: .destructive) {
                            confirmsHomeRemoval = true
                        }
                        .buttonStyle(.borderless)
                        .accessibilityIdentifier("settings.home.remove")
                    }
                }
            } header: {
                Text(String(localized: "settings.home.title"))
            }
            .alert(String(localized: "settings.home.remove.title"), isPresented: $confirmsHomeRemoval) {
                Button(String(localized: "common.cancel"), role: .cancel) {}
                // Destructive, so Return does not choose it.
                Button(String(localized: "settings.home.remove.confirm"), role: .destructive) {
                    if let home = appState.homeGrant() {
                        Task { await appState.revokeFolderAccess(grantID: home.id) }
                    }
                }
            } message: {
                Text(String(localized: "settings.home.remove.message"))
            }

            Section {
                if appState.folderAccessGrants.isEmpty {
                    Label(String(localized: "folderAccess.none"), systemImage: "folder.badge.questionmark")
                        .foregroundStyle(Theme.textSecondary)
                } else {
                    ForEach(appState.folderAccessGrants) { grant in
                        HStack(spacing: Theme.Spacing.sm) {
                            Image(systemName: accessIcon(grant.state))
                                .foregroundStyle(accessColor(grant.state))
                            VStack(alignment: .leading, spacing: 2) {
                                Text(appState.folderAccessLabel(for: grant))
                                Text(accessLabel(grant.state))
                                    .font(.caption)
                                    .foregroundStyle(Theme.textSecondary)
                            }
                            Spacer()
                            if grant.state != .granted {
                                Button(String(localized: "folderAccess.reselect")) {
                                    requestFolder(replacingGrantID: grant.id)
                                }
                                .buttonStyle(.borderless)
                                .disabled(isSelectingFolder)
                            }
                            Button(String(localized: "folderAccess.revoke"), role: .destructive) {
                                Task { await appState.revokeFolderAccess(grantID: grant.id) }
                            }
                            .buttonStyle(.borderless)
                            .accessibilityHint(String(localized: "folderAccess.revoke.explanation"))
                            .accessibilityIdentifier("settings.permissions.revoke.\(grant.id)")
                        }
                    }
                }

                if let requestState, requestState != .granted {
                    Label(accessLabel(requestState), systemImage: accessIcon(requestState))
                        .font(.caption)
                        .foregroundStyle(accessColor(requestState))
                }

                Button {
                    requestFolder()
                } label: {
                    Label(String(localized: "folderAccess.add"), systemImage: "folder.badge.plus")
                }
                .disabled(isSelectingFolder)
                .accessibilityIdentifier("settings.permissions.addFolder")
            } header: {
                Text(String(localized: "settings.permissions.savedAccess"))
            } footer: {
                Text(String(localized: "folderAccess.revoke.explanation"))
            }

            Section {
                Toggle(isOn: Binding(get: { osvConsent == OSVConsent.granted.rawValue },
                                     set: { osvConsent = ($0 ? OSVConsent.granted : .declined).rawValue })) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(String(localized: "settings.osv.title"))
                        Text(String(localized: "settings.osv.detail"))
                            .font(.caption)
                            .foregroundStyle(Theme.textSecondary)
                    }
                }
                .accessibilityIdentifier("settings.permissions.osv")
            } header: {
                Text(String(localized: "settings.osv.section"))
            }
        }
        .formStyle(.grouped)
        .padding()
    }

    private func requestFolder(replacingGrantID: String? = nil) {
        isSelectingFolder = true
        Task {
            let result = await appState.requestFolderAccess(
                replacingGrantID: replacingGrantID
            )
            switch result {
            case .granted:
                requestState = .granted
            case .cancelled:
                requestState = nil
            case .failed(let state):
                requestState = state
            }
            isSelectingFolder = false
        }
    }

    private func accessLabel(_ state: AccessState) -> String {
        switch state {
        case .notRequested: return String(localized: "folderAccess.state.notRequested")
        case .granted: return String(localized: "folderAccess.state.granted")
        case .denied: return String(localized: "folderAccess.state.denied")
        case .staleBookmark: return String(localized: "folderAccess.state.stale")
        case .unavailable: return String(localized: "folderAccess.state.unavailable")
        }
    }

    private func accessIcon(_ state: AccessState) -> String {
        switch state {
        case .granted: return "checkmark.circle.fill"
        case .notRequested: return "circle.dashed"
        case .denied: return "xmark.circle.fill"
        case .staleBookmark: return "arrow.triangle.2.circlepath.circle.fill"
        case .unavailable: return "exclamationmark.triangle.fill"
        }
    }

    private func accessColor(_ state: AccessState) -> Color {
        switch state {
        case .granted: return Theme.success
        case .notRequested: return .secondary
        case .denied: return Theme.danger
        case .staleBookmark, .unavailable: return Theme.warning
        }
    }
}

// MARK: - About

private struct AboutSettingsTab: View {

    var body: some View {
        VStack(spacing: Theme.Spacing.lg) {
            // App identity
            Image(nsImage: NSApplication.shared.applicationIconImage)
                .resizable()
                .aspectRatio(contentMode: .fit)
                .frame(width: 80, height: 80)

            VStack(spacing: Theme.Spacing.xs) {
                Text("Emerald Core")
                    .font(.title2)
                    .fontWeight(.bold)

                Text(AboutView.versionLabel)
                    .font(.subheadline)
                    .foregroundStyle(Theme.textSecondary)
            }

            Text(String(localized: "settings.about.description"))
                .font(.caption)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)

            Divider()

            // Technical details
            Grid(alignment: .leading, horizontalSpacing: Theme.Spacing.lg, verticalSpacing: Theme.Spacing.xs) {
                GridRow {
                    Text(String(localized: "settings.about.engine"))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                    Text("Rust (UniFFI)")
                        .font(Theme.Font.caption)
                }
                GridRow {
                    Text(String(localized: "settings.about.architecture"))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                    Text(ProcessInfo.processInfo.machineArchitecture)
                        .font(Theme.Font.caption)
                }
                GridRow {
                    Text("macOS")
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                    Text(ProcessInfo.processInfo.operatingSystemVersionString)
                        .font(Theme.Font.caption)
                }
            }

            Spacer()

            Button(String(localized: "menu.checkForUpdates")) { UpdateChecker.checkAndTell() }
                .buttonStyle(.link)
                .accessibilityIdentifier("settings.about.checkForUpdates")

            Text(String(localized: "about.copyright"))
                .font(.caption2)
                .foregroundStyle(.tertiary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding()
    }
}

#if DIRECT_DISTRIBUTION
// MARK: - Schedule

private struct ScheduleSettingsTab: View {
    @State private var isLoading = true
    @State private var isEnabled = false
    @State private var schedule: ScheduleFrequency = .weekly
    @State private var selectedHour: Int = 3
    @State private var selectedMinute: Int = 0
    @State private var selectedWeekday: Int = 1   // 0=Sun..6=Sat (Monday default)
    @State private var selectedDay: Int = 1       // 1..28 day of month (Feb-safe cap)
    @State private var wakeOnSchedule: Bool = false
    @State private var isSaving = false
    @State private var statusMessage: String?
    @State private var errorAlert: String?
    @State private var pendingToggleTask: Task<Void, Never>?

    /// Day-of-month picker is capped at 28 so February doesn't silently skip
    /// a scheduled run on day 29-31. Users wanting "last day of month" should
    /// use Daily instead — launchd has no semantic for it.
    private let maxDayOfMonth = 28

    var body: some View {
        Form {
            Section {
                Toggle(String(localized: "settings.schedule.enable"), isOn: $isEnabled)
                    .disabled(isSaving)
                    .onChange(of: isEnabled) { _, newValue in
                        // Cancel any in-flight toggle to prevent race conditions
                        pendingToggleTask?.cancel()
                        pendingToggleTask = Task { await toggleSchedule(enabled: newValue) }
                    }
            } header: {
                Label(String(localized: "settings.schedule.title"), systemImage: "calendar.badge.clock")
            } footer: {
                Text(String(localized: "settings.schedule.description"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }

            if isEnabled {
                Section(String(localized: "settings.section.schedule")) {
                    Picker(String(localized: "settings.schedule.frequency"), selection: $schedule) {
                        ForEach(ScheduleFrequency.allCases) { freq in
                            Text(freq.displayName).tag(freq)
                        }
                    }
                    .pickerStyle(.segmented)
                    .disabled(isSaving)

                    if schedule == .weekly {
                        Picker(String(localized: "settings.schedule.dayOfWeek"), selection: $selectedWeekday) {
                            ForEach(0..<7, id: \.self) { wd in
                                Text(weekdayName(wd)).tag(wd)
                            }
                        }
                        .disabled(isSaving)
                    }

                    if schedule == .monthly {
                        Picker(String(localized: "settings.schedule.dayOfMonth"), selection: $selectedDay) {
                            ForEach(1...maxDayOfMonth, id: \.self) { d in
                                Text("\(d)").tag(d)
                            }
                        }
                        .disabled(isSaving)
                    }

                    HStack {
                        Text(String(localized: "settings.schedule.runAt"))
                        Spacer()
                        Picker(String(localized: "settings.schedule.hour"), selection: $selectedHour) {
                            ForEach(0..<24, id: \.self) { hour in
                                Text(String(format: "%02d", hour)).tag(hour)
                            }
                        }
                        .frame(width: 60)
                        Text(":")
                        Picker(String(localized: "settings.schedule.minute"), selection: $selectedMinute) {
                            ForEach([0, 15, 30, 45], id: \.self) { minute in
                                Text(String(format: "%02d", minute)).tag(minute)
                            }
                        }
                        .frame(width: 60)
                    }
                    .disabled(isSaving)
                }

                Section {
                    Toggle(String(localized: "settings.schedule.wake"), isOn: $wakeOnSchedule)
                        .disabled(isSaving)
                } footer: {
                    Text(String(localized: "settings.schedule.wakeHint"))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                }

                Section {
                    Button(String(localized: "settings.schedule.apply")) {
                        Task { await applySchedule() }
                    }
                    .disabled(isSaving)
                }
            }

            if let message = statusMessage {
                Section {
                    Label(message, systemImage: isEnabled ? "checkmark.circle" : "info.circle")
                        .font(Theme.Font.caption)
                        .foregroundStyle(isEnabled ? Theme.success : .secondary)
                }
            }
        }
        .formStyle(.grouped)
        .padding()
        .overlay {
            if isLoading {
                ProgressView()
            }
        }
        .task {
            await loadStatus()
        }
        .alert(String(localized: "settings.schedule.errorTitle"), isPresented: Binding(
            get: { errorAlert != nil },
            set: { if !$0 { errorAlert = nil } }
        )) {
            Button(String(localized: "OK"), role: .cancel) {}
        } message: {
            if let error = errorAlert {
                Text(error)
            }
        }
    }

    // MARK: - Actions

    private func loadStatus() async {
        let status = await EmeraldBridge.shared.schedulerStatus()
        isEnabled = status.enabled
        selectedHour = Int(status.hour ?? 9)
        selectedMinute = Int(status.minute ?? 0)
        if let wd = status.weekday { selectedWeekday = Int(wd) }
        if let d = status.day { selectedDay = min(Int(d), maxDayOfMonth) }
        wakeOnSchedule = status.wakeOnSchedule ?? false
        if let scheduleStr = status.schedule {
            schedule = ScheduleFrequency(fromString: scheduleStr)
        }
        isLoading = false

        if status.enabled {
            let timeStr = String(format: "%02d:%02d", selectedHour, selectedMinute)
            statusMessage = String(localized: "schedule.status.nextRun")
                .replacingOccurrences(of: "%1$@", with: schedule.displayName.lowercased())
                .replacingOccurrences(of: "%2$@", with: timeStr)
        }
    }

    private func toggleSchedule(enabled: Bool) async {
        isSaving = true
        defer { isSaving = false }

        if enabled {
            await applySchedule()
        } else {
            do {
                try await EmeraldBridge.shared.schedulerDisable()
                statusMessage = String(localized: "schedule.status.disabled")
            } catch {
                errorAlert = String(localized: "schedule.error.disable")
                    .replacingOccurrences(of: "%@", with: error.emeraldUserMessage)
                isEnabled = true // rollback toggle state
            }
        }
    }

    private func applySchedule() async {
        isSaving = true
        defer { isSaving = false }

        // Send weekday only for Weekly, day only for Monthly. The FFI ignores
        // these otherwise, but keeping the surface explicit prevents stale
        // values from leaking into a different frequency's plist.
        let weekday: UInt8? = schedule == .weekly ? UInt8(selectedWeekday) : nil
        let day: UInt8? = schedule == .monthly ? UInt8(selectedDay) : nil

        do {
            try await EmeraldBridge.shared.schedulerEnableWithOptions(
                schedule: schedule.ffiValue,
                hour: UInt8(selectedHour),
                minute: UInt8(selectedMinute),
                weekday: weekday,
                day: day,
                wakeOnSchedule: wakeOnSchedule
            )
            let timeStr = String(format: "%02d:%02d", selectedHour, selectedMinute)
            statusMessage = String(localized: "schedule.status.scheduled")
                .replacingOccurrences(of: "%1$@", with: schedule.displayName.lowercased())
                .replacingOccurrences(of: "%2$@", with: timeStr)
        } catch {
            errorAlert = String(localized: "schedule.error.apply")
                .replacingOccurrences(of: "%@", with: error.emeraldUserMessage)
        }
    }

    /// Map 0..6 → localized weekday name. Sunday-first to match launchd.
    private func weekdayName(_ index: Int) -> String {
        let symbols = Calendar.current.weekdaySymbols
        guard symbols.indices.contains(index) else { return "Day \(index)" }
        return symbols[index]
    }
}

/// Schedule frequency options matching `FfiAutoCleanupSchedule`.
private enum ScheduleFrequency: String, CaseIterable, Identifiable {
    case daily
    case weekly
    case monthly

    var id: String { rawValue }

    var displayName: String {
        switch self {
        case .daily:   return String(localized: "schedule.daily")
        case .weekly:  return String(localized: "schedule.weekly")
        case .monthly: return String(localized: "schedule.monthly")
        }
    }

    var ffiValue: FfiAutoCleanupSchedule {
        switch self {
        case .daily:   return .daily
        case .weekly:  return .weekly
        case .monthly: return .monthly
        }
    }

    init(fromString value: String) {
        switch value.lowercased() {
        case "daily":   self = .daily
        case "monthly": self = .monthly
        default:        self = .weekly
        }
    }
}
#endif

// MARK: - ProcessInfo Architecture Helper

extension ProcessInfo {
    /// Human-readable machine architecture string derived from `uname(2)`.
    ///
    /// Uses the full tuple capacity (256 bytes) for the memory rebind
    /// to avoid undefined behavior from under-specified capacity.
    var machineArchitecture: String {
        var sysinfo = utsname()
        uname(&sysinfo)
        let machine = sysinfo.machine
        return withUnsafePointer(to: machine) {
            $0.withMemoryRebound(
                to: CChar.self,
                capacity: MemoryLayout.size(ofValue: machine)
            ) {
                String(cString: $0)
            }
        }
    }
}

#Preview {
    SettingsView()
        .environment(AppState())
}
