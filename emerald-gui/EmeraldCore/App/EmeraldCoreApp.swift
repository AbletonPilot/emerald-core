import SwiftUI
import os

/// Emerald Core — Main Application Entry Point
///
/// A blazing-fast, memory-safe system optimization app for macOS.
/// Built with SwiftUI frontend and Rust engine via UniFFI.
///
/// Provides two scenes:
/// 1. **WindowGroup** — Main sidebar-detail window
/// 2. **Settings** — Preferences window
///
/// The menu bar status item + popover is managed by ``AppDelegate``
/// (via `NSStatusItem` + `NSPopover`) after explicit user consent.
@main
struct EmeraldCoreApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var appDelegate

    private static let logger = Logger(subsystem: "com.emeraldcore.app", category: "EmeraldCoreApp")

    /// Application state shared across all views.
    /// Owned by ``AppDelegate`` and forwarded to SwiftUI via `.environment()`.
    private var appState: AppState { appDelegate.appState }

    var body: some Scene {
        // Use `Window` (singleton) rather than `WindowGroup`:
        // - Emerald Core is a single-window app; users can't open multiple
        //   instances of ContentView.
        // - Under `xcodebuild test` on macOS 26.x, `WindowGroup` was not
        //   producing the initial window in the AX tree (zero Window
        //   descendants of the Application element), leaving XCUITest
        //   unable to query sidebar identifiers. `Window` is documented to
        //   always create exactly one window at launch, which fixes the
        //   harness path without changing user-visible behavior.
        Window("Emerald Core", id: "main") {
            MainWindowRootView(appState: appState)
                .defaultAppStorage(TestProcessIsolation.appStorage)
                .onAppear {
                    configureWindow()
                }
        }
        .windowStyle(.titleBar)
        .windowToolbarStyle(.unifiedCompact(showsTitle: false))
        .defaultSize(width: 1280, height: 800)
        .commands {
            SidebarCommands()
            // View ▸ every sidebar row in its order, ⌘1…⌘9 on the first nine, so every tool is
            // reachable without the pointer.
            CommandGroup(after: .sidebar) {
                let capabilities = appState.distributionCapabilities, mode = appState.productBuildMode
                let menuItem = { (tool: SidebarSection) in
                    Button(tool.windowTitle) { appState.open(tool) }
                        .keyboardShortcut(SidebarToolGroup.shortcutNumber(of: tool, in: capabilities, mode: mode)
                            .map { KeyboardShortcut(KeyEquivalent(Character(String($0))), modifiers: .command) })
                }
                ForEach(ProductArea.overview.visibleTools(in: capabilities, mode: mode)) { menuItem($0) }
                ForEach(SidebarToolGroup.allCases) { group in
                    Divider()
                    ForEach(group.tools(in: capabilities, mode: mode)) { menuItem($0) }
                }
                Divider()
                Button(String(localized: "history.menu")) { appState.showCleanupHistory() }
                    .keyboardShortcut("y", modifiers: .command)
            }
            // Note: previously included `CommandGroup(replacing: .newItem) {}`
            // to suppress the File ▸ New Window menu. That intercept caused
            // SwiftUI on macOS 26.x to skip initial-window auto-instantiation
            // under `xcodebuild test`, leaving XCUITest with only menubar /
            // status-item descendants and no Window node in the AX tree.
            // One extra menu entry in production is preferable to a totally
            // unreachable UI test suite — so the default new-item commands
            // stay.
            CommandGroup(replacing: .appInfo) {
                Button(String(localized: "menu.aboutEmeraldCore")) {
                    appDelegate.showAboutPanel()
                }
                // Asks GitHub for the latest release when clicked; never on its own.
                Button(String(localized: "menu.checkForUpdates")) {
                    UpdateChecker.checkAndTell()
                }
            }
        }

        Settings {
            SettingsView()
                .defaultAppStorage(TestProcessIsolation.appStorage)
                .environment(appState)
                .preferredColorScheme(appState.appearanceMode.colorScheme)
                .tint(Theme.accent)
        }
    }

    private func configureWindow() {
        // Fires from `.onAppear` of the root view — proves the WindowGroup
        // body actually instantiated. Logging this lets a failing UITest
        // pinpoint whether the window pipeline ran or SwiftUI never even
        // built the scene under `xcodebuild test`.
        Self.logger.info("configureWindow() fired — \(NSApplication.shared.windows.count) NSApp windows present")

        // Ensure single window instance
        if let window = NSApplication.shared.windows.first {
            // Before any test resize: a test window's frame never lands in the user's preferences.
            TestProcessIsolation.stopWindowStateAutosave(in: window)
#if DEBUG
            let arguments = ProcessInfo.processInfo.arguments
            let usesMinimumUITestWindow = arguments.contains("-uiTestMinimumProductShellWindow")
            let usesProductUITestWindow = arguments.contains("-uiTestProductShellWindow")

            if usesMinimumUITestWindow {
                window.setContentSize(NSSize(width: 1100, height: 720))
            } else if usesProductUITestWindow {
                window.setContentSize(NSSize(width: 1280, height: 800))
            }
            TestProcessIsolation.placeUITestWindow(window)
#endif
            // CMM-style full-bleed chrome: the emerald wash runs to the very
            // top of the window; only the traffic lights float over it.
            // AppKit-level (not .hiddenTitleBar) to avoid the fragile
            // XCUITest window-instantiation path documented above.
            window.titlebarAppearsTransparent = true
            window.titleVisibility = .hidden
            window.styleMask.insert(.fullSizeContentView)
            // Only the title bar moves the window; a drag in the content (a slider, the
            // space around it) belonged to the content and moved the whole window.
            window.isMovableByWindowBackground = false
            // Native controls mount dynamically inside SwiftUI workspaces.
            window.autorecalculatesKeyViewLoop = true
            window.recalculateKeyViewLoop()
            // Force the window to surface in the AX tree under
            // `xcodebuild test` on macOS 26.x: the test runner steals
            // focus during launch, leaving the SwiftUI WindowGroup window
            // alive but not key/ordered-front, so XCUITest sees only
            // menu/status descendants and no Window in the Application
            // element. `makeKeyAndOrderFront(nil)` + `NSApp.activate()`
            // is a no-op in production (the user already foregrounded
            // the app by launching it) and a fix in the test harness.
            window.makeKeyAndOrderFront(nil)
        }
        NSApp.activate()
    }
}

/// Shared content for both the declared SwiftUI scene and the AppKit fallback
/// window used by macOS UI tests. Keeping onboarding here prevents either
/// launch path from bypassing the first-run privacy explanation.
struct MainWindowRootView: View {
    let appState: AppState

    @AppStorage("hasCompletedOnboarding") private var hasCompletedOnboarding = false
    @State private var isOnboardingPresented: Bool
    /// A UI test that forces onboarding must not persist completion into the
    /// shared com.emeraldcore.app defaults domain.
    private let isForcedOnboardingTest: Bool

    init(appState: AppState) {
        self.appState = appState
#if DEBUG
        let forceOnboarding = ProcessInfo.processInfo.arguments.contains("-uiTestShowOnboarding")
#else
        let forceOnboarding = false
#endif
        isForcedOnboardingTest = forceOnboarding
        _isOnboardingPresented = State(
            initialValue: forceOnboarding
                || !UserDefaults.standard.bool(forKey: "hasCompletedOnboarding")
        )
    }

    var body: some View {
        ContentView()
            .environment(appState)
            .preferredColorScheme(appState.appearanceMode.colorScheme)
            // The app's own accent, also when the user picked another system accent colour.
            .tint(Theme.accent)
            .uiTestMotionOverride()
            .frame(minWidth: 1100, minHeight: 720)
            .task {
                appState.refreshFolderAccess()
                #if DEBUG
                DebugFrameProbe.start(appState: appState)
                OverviewFixture.apply(to: appState)
                #endif
            }
            .background {
                // Its own host view, so it never competes with the onboarding sheet.
                Color.clear.sheet(isPresented: Binding(get: { appState.cleanupHistory != nil },
                                                       set: { if !$0 { appState.cleanupHistory = nil } })) {
                    if let history = appState.cleanupHistory {
                        CleanupHistorySheet(viewModel: history, onDone: { appState.cleanupHistory = nil })
                            .preferredColorScheme(appState.appearanceMode.colorScheme)
                    }
                }
            }
            .sheet(isPresented: $isOnboardingPresented) {
                OnboardingView {
                    if !isForcedOnboardingTest { hasCompletedOnboarding = true }
                    isOnboardingPresented = false
                }
                    .environment(appState)
                    .preferredColorScheme(appState.appearanceMode.colorScheme)
                    .interactiveDismissDisabled()
            }
    }
}

private extension View {
    @ViewBuilder
    func uiTestMotionOverride() -> some View {
#if DEBUG
        modifier(UITestReduceMotionOverrideModifier(
            reduceMotion: ProcessInfo.processInfo.arguments.contains("-uiTestReduceMotion")
        ))
#else
        self
#endif
    }
}

#if DEBUG
private struct UITestReduceMotionOverrideModifier: ViewModifier {
    let reduceMotion: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        if reduceMotion {
            content.environment(\.emeraldReduceMotion, true)
        } else {
            content
        }
    }
}
#endif
