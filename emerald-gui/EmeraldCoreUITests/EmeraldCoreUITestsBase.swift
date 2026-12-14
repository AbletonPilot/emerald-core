import XCTest

/// Shared base class for Emerald Core UI tests.
///
/// Centralises XCUIApplication construction so individual test cases can
/// focus on user-visible flows. Each test gets a freshly launched app —
/// no shared state across tests, in line with the project test isolation
/// rule.
///
/// ## Onboarding bypass
///
/// `EmeraldCoreApp` gates the main window behind an `OnboardingView`
/// sheet driven by `@AppStorage("hasCompletedOnboarding")`. Standard
/// Cocoa launch-argument passing (`-<defaultKey> <value>`) writes
/// directly to `NSUserDefaults.standardUserDefaults` for the launched
/// process — so the sheet never appears in tests that opt to skip it.
/// Tests targeting onboarding flow should override
/// ``shouldBypassOnboarding`` to `false`.
class EmeraldCoreUITestsBase: XCTestCase {

    /// The launched application instance for the current test.
    var app: XCUIApplication!

    /// The layout gate's scroll views whose content it already saw whole (a scroll moved nothing),
    /// by their content: the same content again needs no second try. One test's own.
    var wholeScrollContents = Set<String>()

    /// When true (default), pass `-hasCompletedOnboarding YES` so the
    /// onboarding sheet is suppressed and the main window is reachable
    /// from the first frame. Override to `false` for onboarding tests.
    var shouldBypassOnboarding: Bool { true }

    /// Additional launch arguments. Override to inject feature flags
    /// or test fixtures. Defaults to empty.
    var additionalLaunchArguments: [String] { [] }

    /// The sidebar's tool rows in order, under Clean, Review, Protect and Tools (the Overview row
    /// comes first and keeps `sidebar.area.overview`).
    static let sidebarTools = ["systemJunk", "devJunk", "aiWorkspace", "brokenPreferences",
                               "largeOldFiles", "duplicates", "similarImages", "downloadsCleanup", "uninstaller",
                               "malwareRemoval", "projectSecurity", "spaceLens", "startupItems"]

    /// The sidebar row that opens an area's workspace: the Overview row, or the area's first tool.
    func sidebarRow(forArea area: String) -> XCUIElement {
        let firstTool = ["cleanup": "systemJunk", "protection": "malwareRemoval", "performance": "startupItems",
                         "applications": "uninstaller", "files": "spaceLens"][area]
        return app.descendants(matching: .any)[firstTool.map { "sidebar.tool.\($0)" } ?? "sidebar.area.\(area)"]
    }

    /// First line of every test that moves a file to the real Trash or the real quarantine: it
    /// skips unless the runner has `EMERALD_ALLOW_REAL_TRASH_TESTS=1`, which only an explicit
    /// `TEST_RUNNER_EMERALD_ALLOW_REAL_TRASH_TESTS=1 xcodebuild test …` gives it. No scheme, plan,
    /// script or CI job sets it, so a full run never needs `-skip-testing` to stay safe.
    func requireRealTrashOptIn() throws {
        try XCTSkipUnless(
            ProcessInfo.processInfo.environment["EMERALD_ALLOW_REAL_TRASH_TESTS"] == "1",
            "Moves a file to the real Trash or quarantine; runs only with EMERALD_ALLOW_REAL_TRASH_TESTS=1"
        )
    }

    /// True for a class whose tests use the real system: the real folder panel (which shows the
    /// user's folders), the installed-app inventory, or real folders picked through it. Such a
    /// class skips before anything launches unless the runner has `EMERALD_ALLOW_REAL_PANEL_TESTS=1`,
    /// given only by an explicit `TEST_RUNNER_EMERALD_ALLOW_REAL_PANEL_TESTS=1 xcodebuild test …`.
    /// No scheme, plan, script or CI job sets it: a full XCUITest run touches nothing real.
    var usesRealSystem: Bool { false }

    /// Skips a `usesRealSystem` class; first line of any `setUpWithError` that prepares fixtures.
    func skipUnlessRealSystemAllowed() throws {
        try XCTSkipIf(
            usesRealSystem && ProcessInfo.processInfo.environment["EMERALD_ALLOW_REAL_PANEL_TESTS"] != "1",
            "Uses the real folder panel or app inventory; runs only with EMERALD_ALLOW_REAL_PANEL_TESTS=1"
        )
    }

    override func setUpWithError() throws {
        try super.setUpWithError()
        try skipUnlessRealSystemAllowed()
        continueAfterFailure = false

        // Belt-and-braces: terminate any stale process left behind by a
        // crashed prior test before we attempt our own launch. macOS
        // launch services will otherwise reuse a half-dead instance.
        XCUIApplication().terminate()

        app = XCUIApplication()
        // The Debug app has the real app's bundle id: keep its saved folders out of reach
        // (routes with their own `uiTest.` stores are unaffected).
        var args: [String] = ["-uiTestIsolatedUserRecords"]
        if shouldBypassOnboarding {
            args += ["-hasCompletedOnboarding", "YES"]
        }
        let testArguments = additionalLaunchArguments
        // English unless the test chooses: the real app's language setting is shared (same bundle id).
        if !testArguments.contains("-AppleLanguages") {
            args += ["-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        }
        // The test's own arguments go last: fixture pairs such as -uiTestStorageFixture count only there.
        args += testArguments
        app.launchArguments = args
        app.launch()
        // macOS 26.x XCUITest can leave a SwiftUI app behind the active
        // workspace even after `launch()` — `activate()` nudges it to
        // the front. macOS Sonoma+ may still keep us in
        // `.runningBackground`; that's fine, the AX tree is queryable
        // in either state.
        app.activate()
    }

    /// Format a `XCTFail` message that names the macOS system permissions
    /// XCUITest depends on. Surfaced from any helper IPC failure so the
    /// developer reading the failure log gets a one-line resolution path
    /// instead of decoding the raw "Not authorized for performing UI
    /// testing actions" diagnostic.
    static let systemPermissionsHint = """
    ┃ macOS UI testing requires the test runner to be granted accessibility
    ┃ control over the host app. This is a one-time per-machine system
    ┃ consent that cannot be granted programmatically.
    ┃
    ┃ First-run setup (any macOS 14 / 15 / 26+, Apple Silicon or Intel):
    ┃   1. Run the suite once: `xcodebuild test -scheme EmeraldCoreUITests …`
    ┃   2. macOS will prompt for "Accessibility" / "Automation" — click Allow.
    ┃   3. If no prompt appears, open
    ┃      System Settings ▸ Privacy & Security ▸ Accessibility,
    ┃      add Xcode (or the running Terminal/iTerm) and toggle ON.
    ┃   4. Re-run. The grant persists across reboots.
    ┃
    ┃ CI: GitHub Actions macOS runners ship with this grant enabled
    ┃ for `xcodebuild test`, so swift.yml does not need additional setup.
    """

    override func tearDownWithError() throws {
        if let app {
            app.terminate()
            // `terminate()` is asynchronous; without an explicit wait the
            // next test's `launch()` can race against the previous app
            // process, leaving the activate/windows query timing out
            // against a stale instance. Block until the application
            // actually reaches .notRunning before clearing the handle.
            let predicate = NSPredicate(
                format: "state == %d",
                XCUIApplication.State.notRunning.rawValue
            )
            let expectation = XCTNSPredicateExpectation(
                predicate: predicate,
                object: app
            )
            _ = XCTWaiter().wait(for: [expectation], timeout: 10)
        }
        app = nil
        try super.tearDownWithError()
    }

    /// Wait until the app reports it is at least *running* (background
    /// or foreground). macOS Sonoma+ enforces stricter activation
    /// rules — XCUITest sometimes leaves a SwiftUI app in the
    /// `.runningBackground` state even after `activate()`, but the
    /// accessibility tree is still queryable in that state. So we
    /// accept either running-state and proceed.
    func waitForAppRunning(timeout: TimeInterval = 30) {
        let predicate = NSPredicate(
            format: "state == %d OR state == %d",
            XCUIApplication.State.runningForeground.rawValue,
            XCUIApplication.State.runningBackground.rawValue
        )
        let expectation = XCTNSPredicateExpectation(predicate: predicate, object: app)
        let result = XCTWaiter().wait(for: [expectation], timeout: timeout)
        if result != .completed {
            attachLaunchDiagnostics()
            XCTFail("App did not reach a running state within \(timeout)s — current state: \(app.state.rawValue)")
        }
    }

    /// Wait until the app's UI is reachable. Tries several query types
    /// in order — SwiftUI on macOS 26.x does not always populate the
    /// `windows` collection on time, but UI descendants of the main
    /// window (sidebar entries, static texts, navigation chrome) are
    /// queryable as soon as the first frame paints. Returns the first
    /// query that resolves so callers can keep going.
    @discardableResult
    func waitForMainWindow(timeout: TimeInterval = 30) -> XCUIElement {
        waitForAppRunning(timeout: timeout)

        // A previous app-under-test crash can leave AppKit's system-owned
        // "Reopen / Don't Reopen" restoration alert in front of the next
        // healthy launch. Clear only that recovery alert so it cannot mask
        // the product window and turn a resolved crash into a false UI
        // regression. The alert comes with the first window when it comes at
        // all: wait for whichever shows first (2 s at most), not the whole
        // 2 s on every launch.
        let window = app.windows.firstMatch
        _ = dismissCrashRecoveryAlertIfPresent(timeout: min(2, timeout), orUntil: window)

        // 1. Standard windows query — preferred when it works.
        if window.appears(timeout: 5) {
            return window
        }

        // 2. Descendants typed as `.window`.
        let descendantWindow = app.descendants(matching: .window).firstMatch
        if descendantWindow.appears(timeout: 5) {
            return descendantWindow
        }

        // AppKit can publish the recovery alert several seconds after the
        // process reaches a running state. Check once more after both normal
        // window queries, then give the real product window a fresh wait.
        if dismissCrashRecoveryAlertIfPresent(timeout: min(5, timeout)) {
            if window.appears(timeout: 5) {
                return window
            }
            if descendantWindow.appears(timeout: 5) {
                return descendantWindow
            }
        }

        // 3. Any product content — SwiftUI on macOS 26.x sometimes never
        //    publishes a top-level window element while still rendering its
        //    content tree fully. The menu bar and Touch Bar exist even when no
        //    window was ever shown, so they do not count as a ready UI.
        let systemChrome: [XCUIElement.ElementType] = [.menuBar, .menuBarItem, .menu, .menuItem, .touchBar]
        let productContent = app.descendants(matching: .any).matching(
            NSPredicate(format: "NOT (elementType IN %@)", systemChrome.map(\.rawValue))
        ).firstMatch
        if productContent.appears(timeout: timeout) {
            return productContent
        }

        attachLaunchDiagnostics()
        XCTFail("No product window or content appeared within \(timeout)s after launch")
        return window
    }

    @discardableResult
    private func dismissCrashRecoveryAlertIfPresent(timeout: TimeInterval, orUntil other: XCUIElement? = nil) -> Bool {
        let recoveryButton = app.buttons.matching(
            NSPredicate(
                format: "identifier == %@ OR title == %@ OR title == %@ OR label == %@ OR label == %@",
                "action-button--999",
                "Don’t Reopen",
                "Don't Reopen",
                "Don’t Reopen",
                "Don't Reopen"
            )
        ).firstMatch
        let deadline = Date().addingTimeInterval(timeout)
        while !recoveryButton.exists {
            if Date() >= deadline || other?.exists == true { return false }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        recoveryButton.click()
        app.activate()
        return true
    }

    /// Fail closed before a fixture-backed test performs any action that
    /// could otherwise dispatch into a live service.
    @discardableResult
    func requireDebugFixtureReady(
        identifier: String,
        timeout: TimeInterval = 10,
        file: StaticString = #filePath,
        line: UInt = #line
    ) -> XCUIElement {
        waitForMainWindow()
        let marker = app.descendants(matching: .any)[identifier]
        XCTAssertTrue(
            marker.appears(timeout: timeout),
            "DEBUG fixture-ready marker is required before the flow can start",
            file: file,
            line: line
        )
        return marker
    }

    /// Attach app debug description and a screenshot to the test result
    /// when a launch-related assertion fails — invaluable for diagnosing
    /// CI-only flakes. Also prints the system-permissions hint inline
    /// so it reaches developers who scan log tails before xcresult.
    private func attachLaunchDiagnostics() {
        let dump = XCTAttachment(string: app.debugDescription)
        dump.name = "app.debugDescription"
        dump.lifetime = .keepAlways
        add(dump)

        let screenshot = app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "screen-on-failure"
        attachment.lifetime = .keepAlways
        add(attachment)

        let hintAttachment = XCTAttachment(string: Self.systemPermissionsHint)
        hintAttachment.name = "system-permissions-hint"
        hintAttachment.lifetime = .keepAlways
        add(hintAttachment)
        print(Self.systemPermissionsHint)
    }
}

extension XCUIApplication {
    /// The shared result bar's "Scan Again ▾": opens its menu and takes one choice, by identifier
    /// ("<tool>.scanAgain.same" / ".change") or, failing that, by its English title.
    func chooseScanAgain(_ tool: String, sameSettings: Bool, file: StaticString = #filePath, line: UInt = #line) {
        let menu = descendants(matching: .any)["\(tool).scanAgain"]
        XCTAssertTrue(menu.appears(timeout: 10), "\(tool).scanAgain", file: file, line: line)
        menu.click()
        let id = "\(tool).scanAgain." + (sameSettings ? "same" : "change")
        let byID = menuItems[id]
        let item = byID.appears(timeout: 3) ? byID : menuItems[sameSettings ? "Same Settings" : "Change Settings"]
        XCTAssertTrue(item.appears(timeout: 5), id, file: file, line: line)
        item.click()
    }
}

extension XCUIElement {
    /// `waitForExistence(timeout:)` without its first poll a second late: an element already
    /// there answers at once, one that comes later is seen within a tenth of a second.
    func appears(timeout: TimeInterval) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while !exists {
            if Date() >= deadline { return false }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        return true
    }

    /// `waitForNonExistence(timeout:)` the same way.
    func disappears(timeout: TimeInterval) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while exists {
            if Date() >= deadline { return false }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        return true
    }
}
