import SwiftUI
import os
#if DEBUG
import EmeraldRustFFI
#endif

enum MenuBarConsentPolicy {
    static let preferenceKey = "showMenuBarIcon"

    /// On unless the user turned it off: a stored `false` (Settings or onboarding) is respected.
    static func isEnabled(in defaults: UserDefaults = TestProcessIsolation.appStorage) -> Bool {
        defaults.object(forKey: preferenceKey) as? Bool ?? true
    }

    static func shouldKeepRunningAfterLastWindowCloses(
        in defaults: UserDefaults = TestProcessIsolation.appStorage
    ) -> Bool {
        isEnabled(in: defaults)
    }
}

/// Application delegate managing the consent-driven menu bar status item and popover.
///
/// Owns the `NSStatusItem` + `NSPopover` lifecycle instead of relying on SwiftUI's
/// `MenuBarExtra`, so revoking the in-app preference removes the entire monitor.
///
/// ## Architecture
/// ```
/// Settings opt-in → NSStatusItem → NSPopover → MenuBarView (SwiftUI)
/// ```
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {

    private static let logger = Logger(subsystem: "com.emeraldcore.app", category: "AppDelegate")

    // MARK: - Shared State

    /// Application-wide observable state, shared with all SwiftUI views.
    let appState: AppState

    override init() {
        // Before anything creates the engine, which reads its data folder once.
        TestProcessIsolation.isolateEngineData()
        #if DEBUG
        let arguments = ProcessInfo.processInfo.arguments
        if let index = arguments.firstIndex(of: "-uiVerifyU3RelatedFixture") {
            let picker: OpenPanelFolderPicker
            if arguments.indices.contains(index + 3), !arguments[index + 1].isEmpty,
               let device = UInt64(arguments[index + 2]),
               let inode = UInt64(arguments[index + 3]) {
                picker = OpenPanelFolderPicker(
                    verificationFixtureURL: URL(fileURLWithPath: arguments[index + 1], isDirectory: true),
                    device: device,
                    inode: inode
                )
            } else {
                picker = OpenPanelFolderPicker(selectionHandler: { .cancelled })
            }
            appState = AppState(productBuildMode: .development, folderPicker: picker)
        } else if arguments.contains(FixtureFolderAccessEnvironment.launchArgument) {
            appState = FixtureFolderAccessEnvironment.makeAppState(arguments: arguments)
        } else if ProcessInfo.processInfo.arguments.contains(MailRealIntegrationEnvironment.launchArgument) {
            let defaults = UserDefaults.standard
            defaults.removeObject(forKey: MailRealIntegrationEnvironment.storageKey)
            defaults.removeObject(forKey: MailRealIntegrationEnvironment.roleStorageKey)
            defaults.removeObject(forKey: MailRealIntegrationEnvironment.directStorageKey)
            appState = AppState(productBuildMode: .development,
                folderAccessStore: MailRealIntegrationEnvironment.makeBookmarkStore(defaults: defaults),
                folderPicker: MailRealIntegrationEnvironment.makeFolderPicker())
        } else if ProcessInfo.processInfo.arguments.contains(DevJunkRealIntegrationEnvironment.launchArgument) {
            let defaults = UserDefaults.standard
            defaults.removeObject(forKey: DevJunkRealIntegrationEnvironment.storageKey)
            defaults.removeObject(forKey: DevJunkRealIntegrationEnvironment.roleStorageKey)
            defaults.removeObject(forKey: DevJunkRealIntegrationEnvironment.externalStorageKey)
            appState = AppState(productBuildMode: .development,
                folderAccessStore: DevJunkRealIntegrationEnvironment.makeBookmarkStore(defaults: defaults),
                folderPicker: DevJunkRealIntegrationEnvironment.makeFolderPicker())
        } else if ProcessInfo.processInfo.arguments.contains(
            SystemJunkRealIntegrationEnvironment.launchArgument
        ) {
            // Keep the real picker, security-scoped bookmark codec/store, and
            // Rust scanner while isolating this destructive-capable journey
            // from the developer's saved production grants. The key is test-
            // only and cleared before each initial test launch. One explicit
            // test-only argument preserves it across a same-test relaunch so
            // the real bookmark restore/revoke lifecycle can be exercised.
            let defaults = UserDefaults.standard
            if !ProcessInfo.processInfo.arguments.contains(
                SystemJunkRealIntegrationEnvironment.preserveGrantLaunchArgument
            ) {
                defaults.removeObject(forKey: SystemJunkRealIntegrationEnvironment.storageKey)
            }
            appState = AppState(
                productBuildMode: .development,
                folderAccessStore: SystemJunkRealIntegrationEnvironment
                    .makeBookmarkStore(defaults: defaults),
                folderPicker: SystemJunkRealIntegrationEnvironment.makeFolderPicker()
            )
        } else if ProcessInfo.processInfo.arguments.contains(
            MalwareRealIntegrationEnvironment.launchArgument
        ) {
            // Exercise the shipping Malware stack without reading or
            // overwriting the user's saved folder grants.
            let defaults = UserDefaults.standard
            defaults.removeObject(forKey: MalwareRealIntegrationEnvironment.storageKey)
            appState = AppState(
                productBuildMode: .development,
                folderAccessStore: MalwareRealIntegrationEnvironment
                    .makeBookmarkStore(defaults: defaults),
                folderPicker: MalwareRealIntegrationEnvironment.makeFolderPicker()
            )
        } else if ProcessInfo.processInfo.arguments.contains(
            StorageRealIntegrationEnvironment.launchArgument
        ) {
            // Exercise the shipping Storage stack without inheriting or
            // mutating the developer's saved production grants.
            let defaults = UserDefaults.standard
            defaults.removeObject(forKey: StorageRealIntegrationEnvironment.storageKey)
            appState = AppState(
                productBuildMode: .development,
                folderAccessStore: StorageRealIntegrationEnvironment
                    .makeBookmarkStore(defaults: defaults),
                folderPicker: StorageRealIntegrationEnvironment.makeFolderPicker()
            )
        } else if ProcessInfo.processInfo.arguments.contains(
            DuplicatesRealIntegrationEnvironment.launchArgument
        ) {
            // Exercise the shipping Duplicates stack against only the
            // test-owned folder selected through the native picker.
            let defaults = UserDefaults.standard
            defaults.removeObject(forKey: DuplicatesRealIntegrationEnvironment.storageKey)
            appState = AppState(
                productBuildMode: .development,
                folderAccessStore: DuplicatesRealIntegrationEnvironment
                    .makeBookmarkStore(defaults: defaults),
                folderPicker: DuplicatesRealIntegrationEnvironment.makeFolderPicker()
            )
        } else if ProcessInfo.processInfo.arguments.contains(
            SimilarImagesRealIntegrationEnvironment.launchArgument
        ) {
            // Exercise the shipping Similar Images stack against only the
            // temporary folder selected through the native picker, without
            // reading or overwriting the developer's saved folder grants.
            let defaults = UserDefaults.standard
            SimilarImagesRealIntegrationEnvironment.prepareForLaunch(defaults: defaults)
            appState = AppState(
                productBuildMode: .development,
                folderAccessStore: SimilarImagesRealIntegrationEnvironment
                    .makeBookmarkStore(defaults: defaults),
                folderPicker: SimilarImagesRealIntegrationEnvironment.makeFolderPicker()
            )
        } else {
            appState = SystemJunkUITestAccessEnvironment.makeAppStateIfEnabled() ?? AppState()
        }
        #else
        appState = AppState()
        #endif
        super.init()
        ExternalRequests.appState = appState
    }

    // MARK: - Menu Bar

    private var statusItem: NSStatusItem?

    /// Single retained `NSPopover` instance — created once at construction
    /// and held for the lifetime of the delegate. Its `contentViewController`
    /// is set exactly once in [`setupPopover`] (and only re-set if the
    /// status item is toggled off and back on, which discards the previous
    /// hosting controller). This is intentional: recreating the
    /// `NSHostingController(rootView: MenuBarView())` on every
    /// show/hide would discard SwiftUI `@StateObject` view-model state
    /// (`MenuBarViewModel` would lose its refresh cycle and cached
    /// metrics) and leak the previous `MenuBarView` graph until ARC
    /// catches up.
    private let popover = NSPopover()
    private var menuBarViewModel: MenuBarViewModel?

    /// Tracks `showMenuBarIcon` UserDefaults key to show/hide the status item.
    private var defaultsObserver: NSKeyValueObservation?

    /// Kept alive here: `NSApp.servicesProvider` is an unretained reference.
    private let finderService = FinderServiceProvider()

    // MARK: - NSApplicationDelegate

    func applicationWillFinishLaunching(_ notification: Notification) {
        // Set activation policy BEFORE SwiftUI walks the Scene tree.
        // Under `xcodebuild test` on macOS 26.x, deferring this to
        // `applicationDidFinishLaunching` was leaving the SwiftUI scene
        // body uninstantiated — unified-log diagnostics showed AppDelegate
        // launch logs but no `configureWindow() fired` entry. Hoisting it
        // into `willFinish` (which fires before the Scene tree is built)
        // ensures NSApp is in the regular activation regime when SwiftUI
        // attempts to surface the initial window.
        NSApp.setActivationPolicy(.regular)
        // Before SwiftUI builds the window and names its split view.
        TestProcessIsolation.neverAutosaveSplitViews()
        #if DEBUG
        // Before any tool can reach the engine.
        ReadOnlyVerification.engageIfRequested()
        #endif
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Finder's Services menu: a request that launched the app arrives once this returns.
        NSApp.servicesProvider = finderService
        if TestProcessIsolation.keepsWindowStateOutOfPreferences {
            // Every window a test opens (main, Settings, sheets) stops saving its frame.
            for name in [NSWindow.didBecomeKeyNotification, NSWindow.didBecomeMainNotification] {
                NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { note in
                    guard let window = note.object as? NSWindow else { return }
                    MainActor.assumeIsolated { TestProcessIsolation.stopWindowStateAutosave(in: window) }
                }
            }
        }
        setupStatusItem()
        observeMenuBarPreference()
#if DEBUG
        // Screenshots of the popover: open it once the status item exists.
        if ProcessInfo.processInfo.arguments.contains("-uiTestOpenMenuBarPopover") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in self?.togglePopover() }
        }
#endif

        Self.logger.info("Application launched — menu bar follows explicit user preference")

        // Under `xcodebuild test` on macOS 26.x, SwiftUI's Scene body
        // sometimes doesn't instantiate on its own — the AX tree ends
        // up containing only the menu bar + status item, no Window
        // node, leaving XCUITest unable to query sidebar identifiers.
        // Forcing activation on the next runloop turn (after SwiftUI
        // has had a chance to walk the Scene tree) is a no-op in
        // production but kicks the Scene into rendering under test.
        DispatchQueue.main.async {
            NSApp.activate(ignoringOtherApps: true)

            // Detect whether SwiftUI's Scene body actually created the
            // main window. Under `xcodebuild test` on macOS 26.x the
            // SwiftUI `WindowGroup`/`Window` scene body sometimes never
            // instantiates — `NSApp.windows` ends up containing only
            // the menu-bar `NSStatusBarWindow`. We can detect this by
            // looking for a window backed by an NSHostingController
            // hosting our ContentView; if absent, we create one
            // programmatically so XCUITest has a real Window AX node
            // and the user-visible UI is identical.
            let hasMainWindow = NSApp.windows.contains { window in
                !String(describing: type(of: window)).contains("StatusBar") && window.contentViewController != nil
            }
            if !hasMainWindow {
                Self.logger.warning("SwiftUI scene body did not produce a main window — creating one programmatically")
                self.createMainWindowProgrammatically()
            }

            if let mainWindow = NSApp.windows.first(where: { !String(describing: type(of: $0)).contains("StatusBar") && $0.contentViewController != nil }) {
                mainWindow.makeKeyAndOrderFront(nil)
            }

        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        menuBarViewModel?.stopMonitoring()
        defaultsObserver?.invalidate()
        defaultsObserver = nil
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        !MenuBarConsentPolicy.shouldKeepRunningAfterLastWindowCloses()
    }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool {
        true
    }

    // MARK: - About Panel

    private var aboutPanel: NSPanel?

    /// Shows the custom crystal About panel (replaces the plain AppKit
    /// about box via the app menu command).
    @MainActor
    func showAboutPanel() {
        if let panel = aboutPanel {
            panel.makeKeyAndOrderFront(nil)
            NSApp.activate()
            return
        }
        let hosting = NSHostingController(rootView: AboutView())
        let panel = NSPanel(contentViewController: hosting)
        panel.styleMask = [.titled, .closable, .fullSizeContentView]
        panel.titlebarAppearsTransparent = true
        panel.titleVisibility = .hidden
        panel.isMovableByWindowBackground = true
        panel.isReleasedWhenClosed = false
        panel.setContentSize(NSSize(width: 340, height: 500))
        panel.center()
        aboutPanel = panel
        panel.makeKeyAndOrderFront(nil)
        NSApp.activate()
    }

    // MARK: - Status Item Setup

    private func setupStatusItem() {
        guard MenuBarConsentPolicy.isEnabled() else { return }
        createStatusItem()
        setupPopover()
    }

    private func createStatusItem() {
        guard statusItem == nil else { return }
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        if let button = item.button {
            button.image = MenuBarIcon.image()
            button.image?.accessibilityDescription = "Emerald Core"
            button.action = #selector(statusItemClicked(_:))
            button.target = self
        }
        statusItem = item
    }

    private func removeStatusItem() {
        guard let item = statusItem else { return }
        menuBarViewModel?.stopMonitoring()
        NSStatusBar.system.removeStatusItem(item)
        statusItem = nil
        popover.performClose(nil)
        popover.contentViewController = nil
        menuBarViewModel = nil
    }

    // MARK: - Popover Setup

    private func setupPopover() {
        guard popover.contentViewController == nil else { return }
#if DEBUG
        let viewModel = ProcessInfo.processInfo.arguments.contains("-uiTestMenuBarPopover")
            ? MenuBarViewModel.makeUITestFixture(
                unavailable: ProcessInfo.processInfo.arguments.contains("-uiTestMenuBarUnavailable")
            )
            : MenuBarViewModel()
#else
        let viewModel = MenuBarViewModel()
#endif
        menuBarViewModel = viewModel
        popover.contentSize = NSSize(width: 280, height: 210)
        popover.behavior = .transient
        popover.animates = true
        popover.delegate = self
        popover.contentViewController = NSHostingController(
            rootView: MenuBarView(viewModel: viewModel)
                .environment(appState)
        )
    }

    // MARK: - Preference Observer

    /// Observe changes to the "Show menu bar icon" preference from Settings.
    private func observeMenuBarPreference() {
        // Use KVO on the specific key instead of the broad didChangeNotification
        // to avoid unnecessary syncStatusItemVisibility() calls (audit #5 — MEDIUM fix)
        defaultsObserver = TestProcessIsolation.appStorage.observe(
            \.showMenuBarIcon,
            options: [.new]
        ) { [weak self] _, _ in
            DispatchQueue.main.async {
                self?.syncStatusItemVisibility()
            }
        }
    }

    private func syncStatusItemVisibility() {
        let isEnabled = MenuBarConsentPolicy.isEnabled()
        if isEnabled {
            createStatusItem()
            setupPopover()
        } else {
            removeStatusItem()
        }
    }

    // MARK: - Main Window Fallback

    /// Window retained by AppDelegate so it survives past the
    /// applicationDidFinishLaunching scope. Without this, the locally
    /// scoped NSWindow would be deallocated and the AX tree would lose
    /// its Window node before XCUITest could query it.
    private var fallbackMainWindow: NSWindow?

    /// Build a programmatic NSWindow that hosts the shared main-window root via
    /// NSHostingController, used when SwiftUI's Scene body fails to
    /// instantiate the declared `Window`/`WindowGroup` (observed under
    /// `xcodebuild test` on macOS 26.x). This path retains onboarding and its
    /// permission education. Production launches normally hit the SwiftUI path.
    private func createMainWindowProgrammatically() {
        let hostingController = NSHostingController(
            rootView: MainWindowRootView(appState: appState)
        )
        let window = NSWindow(contentViewController: hostingController)
        window.title = "Emerald Core"
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable]
        window.styleMask.insert(.fullSizeContentView)
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.isMovableByWindowBackground = false
        window.setContentSize(fallbackMainWindowContentSize)
        window.isReleasedWhenClosed = false
        window.center()
        TestProcessIsolation.placeUITestWindow(window)
        fallbackMainWindow = window

        Task { @MainActor in
            appState.refreshFolderAccess()
        }
    }

    private var fallbackMainWindowContentSize: NSSize {
#if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-uiTestMinimumProductShellWindow") {
            return NSSize(width: 1100, height: 720)
        }
#endif
        return NSSize(width: 1280, height: 800)
    }

    // MARK: - Popover Toggle

    @objc private func statusItemClicked(_ sender: Any?) {
        togglePopover()
    }

    @objc func togglePopover() {
        if popover.isShown {
            popover.performClose(nil)
        } else {
            guard let button = statusItem?.button else {
                Self.logger.warning("Cannot show popover — status item button unavailable")
                return
            }
            menuBarViewModel?.startMonitoring()
            popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
            // Bring the popover to the front when triggered via global shortcut
            popover.contentViewController?.view.window?.makeKey()
            NSApp.activate(ignoringOtherApps: true)
        }
    }
}

extension AppDelegate: NSPopoverDelegate {
    func popoverDidClose(_ notification: Notification) {
        menuBarViewModel?.stopMonitoring()
    }
}

// MARK: - UserDefaults KVO Extension

extension UserDefaults {
    /// KVO-compatible property for the "showMenuBarIcon" preference key.
    @objc dynamic var showMenuBarIcon: Bool {
        MenuBarConsentPolicy.isEnabled(in: self)
    }
}

extension TestProcessIsolation {
    /// SwiftUI names the sidebar split view after the window appears, too late for the walk
    /// below, and its first layout then saved a frame in the user's preferences (a capture at
    /// 1100×720 did). In a test process a split view takes no autosave name at all.
    static func neverAutosaveSplitViews() {
        #if DEBUG
        guard keepsWindowStateOutOfPreferences, !splitViewAutosaveIgnored,
              let setter = class_getInstanceMethod(NSSplitView.self, #selector(setter: NSSplitView.autosaveName)),
              let ignore = class_getInstanceMethod(NSSplitView.self, #selector(NSSplitView.emeraldIgnoreAutosaveName(_:)))
        else { return }
        method_exchangeImplementations(setter, ignore)
        splitViewAutosaveIgnored = true
        #endif
    }

    /// A UI-test window (1100×720 or 1280×800) sits at the left of the screen, away from the top
    /// right where menu-bar apps open their own windows over the product's top-right actions (a
    /// disk-space alert there took the clicks of nine tests on 12/14). Every UI-test launch builds
    /// its window in the fallback path, so both paths place it here. DEBUG only.
    @MainActor static func placeUITestWindow(_ window: NSWindow) {
        #if DEBUG
        let arguments = ProcessInfo.processInfo.arguments
        guard arguments.contains("-uiTestMinimumProductShellWindow") || arguments.contains("-uiTestProductShellWindow"),
              let visibleFrame = window.screen?.visibleFrame ?? NSScreen.main?.visibleFrame else { return }
        let inset: CGFloat = 24
        window.setFrameOrigin(NSPoint(x: visibleFrame.minX + inset,
                                      y: max(visibleFrame.minY + inset, visibleFrame.midY - window.frame.height / 2)))
        #endif
    }

    /// Test processes keep the window's and its split views' frames out of the user's preferences.
    @MainActor static func stopWindowStateAutosave(in window: NSWindow) {
        guard keepsWindowStateOutOfPreferences else { return }
        if !window.frameAutosaveName.isEmpty { window.setFrameAutosaveName("") }
        var views = [window.contentView].compactMap { $0 }
        while let view = views.popLast() {
            if let split = view as? NSSplitView, split.autosaveName != nil { split.autosaveName = nil }
            views += view.subviews
        }
    }
}

#if DEBUG
nonisolated(unsafe) private var splitViewAutosaveIgnored = false

extension NSSplitView {
    /// Stands in for the autosave-name setter in test processes: the name is dropped.
    @objc func emeraldIgnoreAutosaveName(_ name: NSSplitView.AutosaveName?) {}
}
#endif

#if DEBUG
/// Read-only verification for checking the app against real data: with
/// EMERALD_READONLY_VERIFICATION=1 the Rust engine refuses every Trash, delete, quarantine,
/// restore and exclusion write for the rest of the run. Debug builds only; it never turns off.
enum ReadOnlyVerification {
    static func isRequested(_ environment: [String: String] = ProcessInfo.processInfo.environment) -> Bool {
        environment["EMERALD_READONLY_VERIFICATION"] == "1"
    }

    @discardableResult
    static func engageIfRequested(environment: [String: String] = ProcessInfo.processInfo.environment,
                                  lock: () -> Void = lockAllChanges) -> Bool {
        guard isRequested(environment) else { return false }
        lock()
        return true
    }
}
#endif
