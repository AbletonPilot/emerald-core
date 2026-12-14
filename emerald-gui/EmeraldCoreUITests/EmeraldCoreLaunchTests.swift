import AppKit
import Carbon
import XCTest

/// Smoke tests that exercise the cold-launch path end-to-end.
///
/// These are the foundation tests for the UI suite — they intentionally
/// avoid asserting against business state (FFI scan results, etc.) and
/// only verify that the SwiftUI shell renders. Once these are stable,
/// per-feature flows (System Junk scan, malware quarantine, …) can be
/// added without re-validating the launch pipeline.
final class EmeraldCoreLaunchTests: EmeraldCoreUITestsBase {

    override var additionalLaunchArguments: [String] {
        if name.contains("HomeFolder") {
            return ["-uiTestFixtureFolders", "-uiTestFixtureFoldersHome"]
        }
        guard name.contains("ProductAreaShell") else { return [] }

        var arguments = ["-uiTestProductShellWindow", "YES"]
        if name.contains("Light") {
            arguments += ["-appearanceMode", "Light"]
        } else if name.contains("Dark") {
            arguments += ["-appearanceMode", "Dark"]
        }
        return arguments
    }

    /// The app launches, presents a window, and the window has the
    /// product display name from `Info.plist`. This is the absolute
    /// floor for any other UI assertion to make sense.
    func testAppLaunchesWithMainWindow() {
        let window = waitForMainWindow()
        XCTAssertTrue(window.exists, "Main window should be visible after launch")
    }

    /// The UI-tested app shares the real app's bundle id; its Settings must list
    /// none of the user's saved folders. Read-only: nothing is added or revoked.
    func testSettingsListsNoSavedFoldersUnderIsolatedUserRecords() {
        waitForMainWindow()
        app.typeKey(",", modifierFlags: [.command])
        let permissionsTab = app.buttons["Permissions"]
        XCTAssertTrue(permissionsTab.appears(timeout: 10))
        permissionsTab.click()

        XCTAssertTrue(app.staticTexts["No folders have been selected."].appears(timeout: 10))
        XCTAssertEqual(app.buttons.matching(
            NSPredicate(format: "identifier BEGINSWITH %@", "settings.permissions.revoke.")
        ).count, 0)
    }

    /// Settings › Permissions shows the home folder; removing it asks first, Return does nothing
    /// (the alert has no default button), Escape cancels, and only Remove removes. Fixture registry only.
    func testHomeFolderRemovalAsksFirstAndReturnKeepsIt() {
        waitForMainWindow()
        app.typeKey(",", modifierFlags: [.command])
        let permissionsTab = app.buttons["Permissions"]
        XCTAssertTrue(permissionsTab.appears(timeout: 10))
        permissionsTab.click()

        XCTAssertTrue(app.descendants(matching: .any)["home.granted"].appears(timeout: 10))
        let remove = app.buttons["settings.home.remove"]
        XCTAssertTrue(remove.exists)
        remove.click()
        XCTAssertTrue(app.staticTexts["Every tool is affected."].appears(timeout: 5))
        app.typeKey(.return, modifierFlags: [])
        XCTAssertFalse(app.staticTexts["Every tool is affected."].disappears(timeout: 2),
                       "Return must not answer the alert")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(app.staticTexts["Every tool is affected."].disappears(timeout: 5), "Escape cancels")
        XCTAssertTrue(app.descendants(matching: .any)["home.granted"].exists, "Cancel keeps the home folder")

        remove.click()
        XCTAssertTrue(app.staticTexts["Every tool is affected."].appears(timeout: 5))
        app.sheets.buttons["Remove"].firstMatch.click()
        XCTAssertTrue(app.buttons["home.allow"].appears(timeout: 5), "removed: the allow button is back")
    }

    /// With onboarding bypassed, the Overview must be the first product area on
    /// first paint, with the real volume summary.
    func testSidebarShowsTruthfulInitialArea() {
        waitForMainWindow()

        XCTAssertTrue(
            app.descendants(matching: .any)["sidebar.area.overview"].appears(timeout: 10),
            "Overview should be the first product area"
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["workspace.area.overview"]
                .appears(timeout: 10),
            "The initial workspace should render the Overview"
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["overview.disk.summary"].appears(timeout: 10),
            "The Overview must show the volume's used and free space"
        )
    }

    /// Onboarding bypass actually works — the `OnboardingView` sheet
    /// uses `interactiveDismissDisabled()`, so its presence on top of
    /// the main window would block any further UI interaction. We
    /// detect bypass success indirectly: if the sheet were still up, the
    /// sidebar (mounted on the main window beneath it) would be
    /// unreachable, so any sidebar identifier appearing in the AX tree
    /// is proof the sheet has been dismissed.
    func testOnboardingSheetIsBypassedByLaunchArgument() {
        waitForMainWindow()

        // The launch-arg path forced `hasCompletedOnboarding = true`, so the
        // sheet should never appear and the product sidebar is queryable.
        let overviewArea = app.descendants(matching: .any)["sidebar.area.overview"]
        XCTAssertTrue(
            overviewArea.appears(timeout: 10),
            "Sidebar content should be reachable — onboarding sheet must be bypassed"
        )
    }

    /// The Overview's scan is a real, named AX button: Scan Everything (Quick Clean's scan).
    func testPrimaryScanActionPublishesAccessibleButtonContract() {
        waitForMainWindow()
        let scanButton = app.buttons["overview.primaryAction"]
        XCTAssertTrue(
            scanButton.appears(timeout: 10),
            "The primary scan action must be discoverable as a button in the AX tree"
        )
        XCTAssertEqual(scanButton.label, "Scan Everything", "The AX button names what it does")
    }

    /// Pins the new product shell to truthful App Store capabilities and
    /// keeps a rendered artifact for direct visual inspection.
    func testProductAreaShell() {
        assertProductAreaShell(appearance: "system")
    }

    func testProductAreaShellLight() {
        assertProductAreaShell(appearance: "light")
    }

    func testProductAreaShellDark() {
        assertProductAreaShell(appearance: "dark")
    }

    private func assertProductAreaShell(appearance: String) {
        let mainWindow = waitForMainWindow()
        if mainWindow.elementType == .window {
            XCTAssertGreaterThanOrEqual(mainWindow.frame.width, 1100)
            XCTAssertGreaterThanOrEqual(mainWindow.frame.height, 720)
        }

        // Purge's sidebar: the Overview, then every tool under its group.
        for row in ["sidebar.area.overview"] + Self.sidebarTools.map({ "sidebar.tool.\($0)" }) {
            XCTAssertTrue(app.descendants(matching: .any)[row].appears(timeout: 10), "Expected sidebar row: \(row)")
        }
        for group in ["clean", "review", "protect", "tools"] {
            XCTAssertTrue(app.descendants(matching: .any)["sidebar.section.\(group)"].exists, "Expected sidebar group: \(group)")
        }

        XCTAssertFalse(
            app.descendants(matching: .any)["sidebar.systemJunk"].exists,
            "Persistent navigation must not expose legacy leaf-tool rows"
        )
        XCTAssertFalse(
            app.descendants(matching: .any)["sidebar.cluster.cleanup"].exists,
            "Persistent navigation must not expose legacy cluster rows"
        )

        XCTAssertTrue(
            app.descendants(matching: .any)["workspace.area.overview"]
                .appears(timeout: 10),
            "Overview must own the initial non-empty workspace"
        )
        XCTAssertFalse(
            app.descendants(matching: .any)["workspace.toolSelector"].exists,
            "The legacy row of tool chips must stay removed"
        )
        XCTAssertFalse(app.descendants(matching: .any)["sidebar.area.smartCare"].exists, "Smart Care is not in V1")
        XCTAssertTrue(
            app.buttons["overview.primaryAction"].appears(timeout: 10),
            "The initial Overview must expose a real scan action"
        )

        let screenshot = mainWindow.elementType == .window
            ? mainWindow.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "product-shell-\(appearance)-window"
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

/// First-launch journey proving that onboarding explains the sandbox model and
/// reaches the Overview without opening a folder picker or granting access.
final class OnboardingProductUITests: EmeraldCoreUITestsBase {
    override var shouldBypassOnboarding: Bool { false }

    override var additionalLaunchArguments: [String] {
        var arguments = ["-uiTestShowOnboarding", "YES"]
        if name.contains("Minimum") {
            arguments += ["-uiTestMinimumProductShellWindow", "YES", "-appearanceMode", "Dark"]
        } else if name.contains("Light") {
            arguments += ["-uiTestProductShellWindow", "YES", "-appearanceMode", "Light"]
        } else {
            arguments += ["-uiTestProductShellWindow", "YES", "-appearanceMode", "Dark"]
        }
        return arguments
    }

    func testNoPermissionOnboardingDark() {
        assertNoPermissionJourney(appearance: "dark-1280x800")
    }

    func testNoPermissionOnboardingLight() {
        assertNoPermissionJourney(appearance: "light-1280x800")
    }

    func testNoPermissionOnboardingMinimum() {
        assertNoPermissionJourney(appearance: "dark-1100x720")
    }

    private func assertNoPermissionJourney(appearance: String) {
        let window = waitForMainWindow()
        let primaryAction = app.buttons["onboarding.primaryAction"]

        XCTAssertTrue(
            app.descendants(matching: .any)["onboarding.welcome"]
                .appears(timeout: 10)
        )
        XCTAssertTrue(primaryAction.appears(timeout: 5))
        attachOnboarding(window: window, name: "onboarding-welcome-\(appearance)")

        primaryAction.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["onboarding.privacy"]
                .appears(timeout: 5)
        )
        XCTAssertFalse(
            app.buttons["settings.permissions.addFolder"].exists,
            "onboarding must not open the folder-access settings or picker"
        )
        let menuBar = app.checkBoxes["onboarding.menuBar"]
        XCTAssertTrue(menuBar.appears(timeout: 5), "the menu bar choice is offered")
        XCTAssertEqual((menuBar.value as? NSNumber)?.intValue, 1, "and checked by default")
        attachOnboarding(window: window, name: "onboarding-privacy-\(appearance)")

        // The home folder step: one button, the macOS note, and Not Now. The button is never
        // clicked here (a test process answers the panel with Cancel anyway).
        primaryAction.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["onboarding.homeAccess"]
                .appears(timeout: 5)
        )
        XCTAssertTrue(app.buttons["home.allow"].exists)
        XCTAssertTrue(app.staticTexts["macOS asks once more about a few folders. Click Allow."].exists)
        XCTAssertEqual(primaryAction.label, "Not Now")
        attachOnboarding(window: window, name: "onboarding-home-\(appearance)")

        primaryAction.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["onboarding.ready"]
                .appears(timeout: 5)
        )
        attachOnboarding(window: window, name: "onboarding-ready-\(appearance)")

        primaryAction.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["workspace.area.overview"]
                .appears(timeout: 10),
            "finishing onboarding without folder access must open the Overview"
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["onboarding.step"]
                .disappears(timeout: 5),
            "the onboarding sheet must finish dismissing before the Overview is used"
        )
    }

    private func attachOnboarding(window: XCUIElement, name: String) {
        let screenshot = window.elementType == .window
            ? window.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

/// Captures the six App Store V1 areas from one deterministic app launch
/// per visual/reduced-motion profile. Every data-producing surface uses an
/// existing DEBUG-only adapter; this class never opens a picker, Finder,
/// System Settings, or a user file.
final class ProductAccessibilityMatrixUITests: EmeraldCoreUITestsBase {
    private var matrixLocale: (language: String, region: String) {
        for (suffix, language, region) in [
            ("Korean", "ko", "ko_KR"), ("German", "de", "de_DE"),
            ("Spanish", "es", "es_ES"), ("French", "fr", "fr_FR"),
            ("Japanese", "ja", "ja_JP"), ("Chinese", "zh-Hans", "zh_CN"),
        ] where name.contains(suffix) { return (language, region) }
        return ("en", "en_US")
    }

    override var additionalLaunchArguments: [String] {
        var arguments = [
            "-AppleLanguages", "(\(matrixLocale.language))",
            "-AppleLocale", matrixLocale.region,
            "-uiTestFixtureFolders",
            "-uiTestMalwareFixture", "YES",
            "-uiTestTask4Fixture", "YES",
            "-uiTestSimilarImagesFixture", "YES",
            "-uiTestSimilarImagesFixtureDelayMs", "100",
            "-uiTestApplicationsFixture", "YES",
            "-uiTestPerformanceFixture", "YES",
        ]

        if name.contains("ReducedMotion") {
            arguments += ["-uiTestReduceMotion", "YES"]
        }
        if name.contains("1100x720") {
            arguments += ["-uiTestMinimumProductShellWindow", "YES", "-appearanceMode", "Dark"]
        } else if name.contains("Light") {
            arguments += ["-uiTestProductShellWindow", "YES", "-appearanceMode", "Light"]
        } else {
            arguments += ["-uiTestProductShellWindow", "YES", "-appearanceMode", "Dark"]
        }

        // StorageFixtureMode intentionally accepts its exact pair only at the
        // end of argv. Keeping it last prevents an invalid fixture from
        // silently falling through to live selected-folder state.
        arguments += ["-uiTestStorageFixture", "idle"]
        return arguments
    }

    func testMatrixDarkAt1280x800() {
        assertProductMatrix(profile: "dark-1280x800")
    }

    func testMatrixLightAt1280x800() {
        assertProductMatrix(profile: "light-1280x800")
    }

    func testMatrixDarkAt1100x720() {
        assertProductMatrix(profile: "dark-1100x720")
    }

    func testMatrixWithReducedMotion() {
        assertProductMatrix(profile: "reduced-motion-dark-1280x800")
    }

    /// Xcode's accessibility audit on each area's first screen. Every issue is printed
    /// with its element so the log names what to fix; `strictAuditTypes` fail the test.
    func testAccessibilityAuditOfProductAreas() throws {
        waitForMainWindow()
        // Strict: a control VoiceOver can't press, an identified element with no name,
        // and low contrast on any area's first screen. Unnamed layout groups SwiftUI adds,
        // and the native menu picker the audit misreads, are only printed.
        let window = waitForMainWindow().frame
        func isStrict(_ issue: XCUIAccessibilityAuditIssue, area: String) -> Bool {
            let id = issue.element?.identifier ?? ""
            // Text scrolled out of the window is sampled against whatever lies behind it.
            let onScreen = issue.element.map { window.contains($0.frame) } ?? false
            switch issue.auditType {
            case .action: return id != "applications.inventory.sort"
            case .sufficientElementDescription: return !id.isEmpty && !id.hasPrefix("task5-")
            case .contrast:
                // The audit has flagged captions whose own pixels measure 8.4:1; its flag stands
                // only when the element's screenshot confirms text under 4.5:1.
                guard onScreen, let element = issue.element else { return false }
                let measured = Self.measuredContrast(element.screenshot().image)
                print("AXAUDIT contrast measured=\(String(format: "%.2f", measured)) id=\(element.identifier) \(element.label.prefix(60))")
                return measured < 4.5
            default: return false
            }
        }
        var strictIssues: [String] = []
        for (area, ready) in [
            ("overview", "overview.disk.summary"),
            ("cleanup", "scan.primary"),
            ("protection", "task5-malware-fixture-ready"),
            ("performance", "performance.overview"),
            ("applications", "applications.inventory"),
            ("files", "storage-fixture-ready"),
        ] {
            openArea(area, ready: ready)
            try app.performAccessibilityAudit(for: .all) { issue in
                let element = issue.element.map { "\($0.elementType.rawValue) id=\($0.identifier) label=\($0.label) value=\(String(describing: $0.value ?? "")) frame=\($0.frame)" } ?? "-"
                let line = "AXAUDIT \(area) type=\(issue.auditType.rawValue) \(issue.compactDescription) | \(element)"
                print(line)
                if isStrict(issue, area: area) { strictIssues.append(line) }
                return true
            }
        }
        XCTAssertTrue(strictIssues.isEmpty, strictIssues.joined(separator: "\n"))
    }

    /// The lowest WCAG ratio between an element's most common colour (its background) and the
    /// colours its text is drawn in.
    static func measuredContrast(_ image: NSImage) -> Double {
        guard let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return 0 }
        // Drawn into RGBA bytes so the channel order is known.
        let width = cg.width, height = cg.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        guard let context = CGContext(data: &pixels, width: width, height: height, bitsPerComponent: 8,
                                      bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return 0 }
        context.draw(cg, in: CGRect(x: 0, y: 0, width: width, height: height))
        func channel(_ v: UInt8) -> Double {
            let c = Double(v) / 255
            return c <= 0.03928 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
        }
        var counts: [UInt32: Int] = [:]
        var luminance: [UInt32: Double] = [:]
        for i in stride(from: 0, to: pixels.count, by: 4) {
            let key = UInt32(pixels[i]) << 16 | UInt32(pixels[i + 1]) << 8 | UInt32(pixels[i + 2])
            counts[key, default: 0] += 1
            if luminance[key] == nil {
                luminance[key] = 0.2126 * channel(pixels[i]) + 0.7152 * channel(pixels[i + 1]) + 0.0722 * channel(pixels[i + 2])
            }
        }
        guard let background = counts.max(by: { $0.value < $1.value })?.key, let bg = luminance[background] else { return 0 }
        counts[background] = nil
        // Every colour drawn as text counts, so a dim subtitle next to a white title still fails;
        // edge blends of anti-aliasing are each far rarer than a text colour and are skipped.
        guard let top = counts.values.max() else { return 0 }
        return counts.filter { $0.value * 10 >= top }.keys
            .map { key -> Double in
                let fg = luminance[key]!
                return (max(bg, fg) + 0.05) / (min(bg, fg) + 0.05)
            }
            .min() ?? 0
    }

    func testLocaleEnglish1100x720() { assertProductMatrix(profile: "en-minimum") }
    func testLocaleKorean1100x720() { assertProductMatrix(profile: "ko-minimum") }
    func testLocaleGerman1100x720() { assertProductMatrix(profile: "de-minimum") }
    func testLocaleSpanish1100x720() { assertProductMatrix(profile: "es-minimum") }
    func testLocaleFrench1100x720() { assertProductMatrix(profile: "fr-minimum") }
    func testLocaleJapanese1100x720() { assertProductMatrix(profile: "ja-minimum") }
    func testLocaleChinese1100x720() { assertProductMatrix(profile: "zh-Hans-minimum") }

    func testWindowTitlesFollowWorkspaceNavigation1100x720() {
        let window = waitForMainWindow()
        openArea("protection", ready: "task5-malware-fixture-ready")
        XCTAssertEqual(window.title, "Malware Removal")
        openArea("applications", ready: "applications.inventory")
        XCTAssertEqual(window.title, "Applications")
        openArea("performance", ready: "performance.overview")
        XCTAssertEqual(window.title, "Performance")
        openArea("overview", ready: "overview.disk.summary")
        XCTAssertEqual(window.title, "Overview")
    }

    /// French names are long; at the minimum window the sidebar still reaches every row, the last
    /// one included, and opens its tool. (The workspace's row of tool chips is gone.)
    func testFrenchSidebarReachesEveryTool1100x720() {
        let window = waitForMainWindow()
        XCTAssertFalse(app.descendants(matching: .any)["workspace.toolSelectorBar"].exists)
        let last = app.buttons["sidebar.tool.startupItems"]
        XCTAssertTrue(last.appears(timeout: 5))
        last.click()
        XCTAssertTrue(last.wait(for: \.isSelected, toEqual: true, timeout: 5))
        XCTAssertTrue(app.descendants(matching: .any)["workspace.area.performance"].appears(timeout: 10))
        XCTAssertTrue(window.frame.contains(last.frame), "The last row ends fully visible")
        attachMatrixScreenshot(window, name: "matrix-sidebar-french-minimum")
        let downloads = app.buttons["sidebar.tool.downloadsCleanup"]
        downloads.click()
        XCTAssertTrue(downloads.wait(for: \.isSelected, toEqual: true, timeout: 5))
        XCTAssertEqual(window.title, "Nettoyage des téléchargements")
    }
    func testSpanishApplicationsToolbarDoesNotOverlap1100x720() {
        let window = waitForMainWindow()
        openArea("applications", ready: "applications.inventory")
        let sort = app.descendants(matching: .any)["applications.inventory.sort"]
        let selection = app.buttons["applications.inventory.selectionMode"]
        XCTAssertTrue(sort.exists)
        XCTAssertTrue(selection.isHittable)
        XCTAssertLessThanOrEqual(sort.frame.maxX, selection.frame.minX)
        XCTAssertLessThanOrEqual(selection.frame.maxX, window.frame.maxX)
        attachMatrixScreenshot(window, name: "matrix-applications-spanish-toolbar-minimum")
    }

    private func assertProductMatrix(profile: String) {
        let window = waitForMainWindow()
        if window.elementType == .window {
            XCTAssertGreaterThanOrEqual(window.frame.width, 1_100)
            XCTAssertGreaterThanOrEqual(window.frame.height, 720)
        }

        openArea("overview", ready: "overview.disk.summary")
        assertTask("overview.primaryAction")
        attachMatrixScreenshot(window, name: "matrix-overview-\(profile)")

        openArea("protection", ready: "task5-malware-fixture-ready")
        assertTask("scan.primary")
        attachMatrixScreenshot(window, name: "matrix-malware-\(profile)")

        openArea("applications", ready: "applications.inventory")
        assertTask("applications.inventory.card.fixture-pixelmator")
        attachMatrixScreenshot(window, name: "matrix-applications-\(profile)")
        app.buttons["applications.inventory.card.fixture-pixelmator"].click()
        assertTask("applications.related.scan.fixture-pixelmator")
        assertTask("applications.detail.done")
        attachMatrixScreenshot(window, name: "matrix-application-detail-\(profile)")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(app.buttons["applications.detail.done"].disappears(timeout: 5))

        openArea("performance", ready: "performance.overview")
        assertTask("performance.refresh")
        attachMatrixScreenshot(window, name: "matrix-performance-\(profile)")

        openArea("files", ready: "storage-fixture-ready")
        assertTask("scan.primary")
        attachMatrixScreenshot(window, name: "matrix-storage-\(profile)")

        openTool("duplicates", ready: "task4-duplicates-fixture-ready")
        assertTask("scan.primary")
        attachMatrixScreenshot(window, name: "matrix-duplicates-\(profile)")

        openTool("similarImages", ready: "similarImages-fixture-ready")
        assertTask("scan.primary")
        attachMatrixScreenshot(window, name: "matrix-similar-images-\(profile)")
    }

    private func openArea(_ area: String, ready identifier: String) {
        let areaControl = sidebarRow(forArea: area)
        XCTAssertTrue(areaControl.appears(timeout: 10), "missing product area \(area)")
        areaControl.click()
        let ready = app.descendants(matching: .any)[identifier]
        XCTAssertTrue(ready.appears(timeout: 10), "\(area) did not publish \(identifier)")
        XCTAssertFalse(ready.frame.isEmpty, "\(area) AX marker must have a visible frame")
    }

    private func openTool(_ tool: String, ready identifier: String) {
        let toolControl = app.descendants(matching: .any)["sidebar.tool.\(tool)"]
        XCTAssertTrue(toolControl.appears(timeout: 10), "missing Files tool \(tool)")
        toolControl.click()
        let ready = app.descendants(matching: .any)[identifier]
        XCTAssertTrue(ready.appears(timeout: 10), "\(tool) did not publish \(identifier)")
        XCTAssertFalse(ready.frame.isEmpty, "\(tool) AX marker must have a visible frame")
    }

    private func assertTask(_ identifier: String) {
        let task = app.buttons[identifier]
        XCTAssertTrue(task.appears(timeout: 10), "missing primary task \(identifier)")
        XCTAssertFalse(task.label.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        XCTAssertTrue(task.isHittable, "primary task \(identifier) must remain reachable")
    }

    private func attachMatrixScreenshot(_ window: XCUIElement, name: String) {
        let screenshot = window.elementType == .window
            ? window.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

/// The Overview's Scan Everything, clicked as a user would: Quick Clean's scan runs at once when the
/// Library is saved and asks once before deleting anything. The System Junk and Dev Junk
/// fixtures answer; nothing is read from disk and nothing is selected.
final class OverviewScanHandoffUITests: EmeraldCoreUITestsBase {

    override var additionalLaunchArguments: [String] {
        var arguments = ["-uiTestSystemJunkFixture", "YES", "-uiTestProductShellWindow", "YES",
                         "-uiTestFixtureFolders"]
        if name.contains("WithoutLibrary") { arguments.append("-uiTestFixtureFoldersEmpty") }
        if name.contains("Stopped") { arguments.append("-uiTestSlowFixture") }
        if name.contains("MenuBar") { arguments.append("-uiTestOpenMenuBarPopover") }
        return arguments
    }

    /// The menu bar's Quick Clean opens the Overview and scans every part: clearing the request
    /// must not stop the scan it started (the fixtures check cancellation as the live services do).
    func testQuickCleanFromTheMenuBarScansEveryPart() {
        waitForMainWindow()
        let entry = app.buttons["menubar.quickClean"]
        XCTAssertTrue(entry.appears(timeout: 10), "the popover opens by itself in this run")
        entry.click()
        XCTAssertTrue(app.descendants(matching: .any)["quickClean.result"].appears(timeout: 20))
        XCTAssertTrue(app.descendants(matching: .any)["quickClean.category.appLogs"].exists, "System Junk was scanned")
        XCTAssertTrue(app.descendants(matching: .any)["quickClean.category.developer"].exists, "Dev Junk was scanned too")
        XCTAssertFalse(app.sheets.firstMatch.exists, "nothing is asked or selected after the scan")
    }

    /// Quick Clean stopped while it scans changes nothing, and the Overview's button scans again.
    func testQuickCleanAfterAStoppedScanScansAgain() {
        waitForMainWindow()
        let primary = app.buttons["overview.primaryAction"]
        XCTAssertTrue(primary.appears(timeout: 10))
        XCTAssertEqual(primary.label, "Scan Everything")
        primary.click()
        let stop = app.buttons["quickClean.stop"]
        XCTAssertTrue(stop.appears(timeout: 5))
        stop.click()
        XCTAssertTrue(primary.appears(timeout: 10), "a stopped scan returns to the Overview")
        primary.click()
        XCTAssertTrue(app.descendants(matching: .any)["quickClean.result"].appears(timeout: 20),
                      "The Overview's button must scan again after a stopped scan")
        XCTAssertFalse(app.sheets.firstMatch.exists, "Nothing is asked or selected after the scan")
    }

    /// One click scans what comes back by itself; nothing is selected until "Clean Safe
    /// Items", and its one confirmation says it deletes at once, never runs on Return, and
    /// Escape cancels without deleting anything.
    func testQuickCleanScansAtOnceAndAsksOnceBeforeDeleting() {
        waitForMainWindow()
        let primary = app.buttons["overview.primaryAction"]
        XCTAssertTrue(primary.appears(timeout: 10))
        XCTAssertEqual(primary.label, "Scan Everything")
        primary.click()

        let result = app.descendants(matching: .any)["quickClean.result"]
        XCTAssertTrue(result.appears(timeout: 20), "The Overview's button must start Quick Clean")
        XCTAssertTrue(app.descendants(matching: .any)["quickClean.category.appLogs"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["quickClean.total"].exists)
        let cleanAll = app.buttons["quickClean.cleanAll"]
        XCTAssertTrue(cleanAll.appears(timeout: 10))
        XCTAssertTrue(cleanAll.isEnabled)
        XCTAssertFalse(app.sheets.firstMatch.exists, "Nothing is selected before the button")

        cleanAll.click()
        let execute = app.buttons["systemJunk.confirm.execute"]
        XCTAssertTrue(execute.appears(timeout: 10), "One confirmation before anything changes")
        XCTAssertEqual(execute.label, "Delete")
        XCTAssertTrue(app.descendants(matching: .any)["systemJunk.confirm.note.delete"].exists,
                      "It says the items are deleted at once and cannot be undone")
        XCTAssertFalse(app.descendants(matching: .any)["systemJunk.confirm.note.trash"].exists)
        app.typeKey(.return, modifierFlags: [])
        XCTAssertTrue(execute.exists, "Return must not delete")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(execute.disappears(timeout: 5), "Escape cancels")
        XCTAssertTrue(result.exists, "Cancel deletes nothing and keeps the result")
        XCTAssertFalse(app.descendants(matching: .any)["cleanupResult.conclusion"].exists)
    }

    /// Without the Library folder, Quick Clean asks for that folder alone. The panel it opens is
    /// real, so here the button is only checked; System Junk keeps its own "Choose Library".
    func testQuickCleanWithoutLibraryIsOfferedAndSystemJunkAsksForTheLibrary() {
        waitForMainWindow()
        let primary = app.buttons["overview.primaryAction"]
        XCTAssertTrue(primary.appears(timeout: 10))
        XCTAssertEqual(primary.label, "Scan Everything")
        XCTAssertTrue(primary.isEnabled)
        app.descendants(matching: .any)["sidebar.tool.systemJunk"].click()
        let access = app.buttons["scan.primary"]
        XCTAssertTrue(access.appears(timeout: 10))
        // Never clicked here: without the stand-in it would open the real folder panel.
        XCTAssertEqual(access.label, "Choose Library")
        XCTAssertFalse(app.descendants(matching: .any)["systemJunk.results"].exists)
    }
}

/// Drives the real System Junk SwiftUI flow against a deterministic DEBUG-only
/// service. The fixture rejects cleanup unless the flow submits only its
/// scanner output with the current System Junk recovery-first Trash contract.
final class SystemJunkFlowUITests: EmeraldCoreUITestsBase {

    override var additionalLaunchArguments: [String] {
        var arguments = ["-uiTestSystemJunkFixture", "YES"]
        if name.contains("MinimumWindow") {
            arguments += ["-uiTestMinimumProductShellWindow", "YES", "-appearanceMode", "Dark"]
        } else if name.contains("IdleLight") {
            arguments += ["-uiTestProductShellWindow", "YES", "-appearanceMode", "Light"]
        } else if name.contains("IdleDark") {
            arguments += ["-uiTestProductShellWindow", "YES", "-appearanceMode", "Dark"]
        } else {
            arguments += ["-uiTestProductShellWindow", "YES", "-appearanceMode", "Dark"]
        }
        return arguments
    }

    func testSystemJunkIdleLight() {
        assertSystemJunkIdleWorkspace(appearance: "light", captureSize: "1280x800")
    }

    func testSystemJunkIdleDark() {
        assertSystemJunkIdleWorkspace(appearance: "dark", captureSize: "1280x800")
    }

    func testSystemJunkIdleMinimumWindow() {
        let mainWindow = assertSystemJunkIdleWorkspace(
            appearance: "dark-minimum",
            captureSize: "1100x720"
        )
        guard mainWindow.elementType == .window else { return }
        XCTAssertLessThanOrEqual(mainWindow.frame.width, 1120)
        XCTAssertLessThanOrEqual(
            mainWindow.frame.height,
            760,
            "A 720pt content area includes the macOS title-bar height in XCUIElement.frame"
        )
    }

    func testScanReviewConfirmAndComplete() {
        runTrashJourney(captureSize: "1280x800")
    }

    func testTrashPartialResultMinimumWindow() {
        runTrashJourney(captureSize: "1100x720")
    }

    private func runTrashJourney(captureSize: String) {
        let mainWindow = waitForMainWindow()
        if captureSize == "1100x720", mainWindow.elementType == .window {
            XCTAssertLessThanOrEqual(mainWindow.frame.width, 1120)
            XCTAssertLessThanOrEqual(mainWindow.frame.height, 760)
        }

        let cleanupArea = app.descendants(matching: .any)["sidebar.tool.systemJunk"]
        XCTAssertTrue(
            cleanupArea.appears(timeout: 10),
            "Cleanup product area should be visible"
        )
        cleanupArea.click()

        XCTAssertTrue(
            app.descendants(matching: .any)["systemJunk.idle.workspace"]
                .appears(timeout: 10),
            "System Junk must open its current idle workspace"
        )
        let details = app.buttons["systemJunk.idle.detailsToggle"]
        XCTAssertTrue(details.exists)
        details.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["systemJunk.scope.userCaches"].exists
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["systemJunk.scope.userLogs"].exists
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["systemJunk.scope.libraryAccess"].exists
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["systemJunk.safety.removal"].exists,
            "How caches and logs are removed must be said before scanning"
        )
        details.click()

        let primaryButton = app.buttons["scan.primary"]
        XCTAssertTrue(primaryButton.appears(timeout: 10), "Library selection should be reachable")
        XCTAssertEqual(primaryButton.label, "Choose Library")
        primaryButton.click()
        let scanReady = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == %@", "Scan"),
            object: primaryButton
        )
        XCTAssertEqual(
            XCTWaiter().wait(for: [scanReady], timeout: 10),
            .completed,
            "The primary action should become Scan after the Library grant"
        )
        primaryButton.click()

        let results = app.descendants(matching: .any)["systemJunk.results"]
        XCTAssertTrue(results.appears(timeout: 10), "Fixture scan should reach the review results")
        XCTAssertTrue(
            app.descendants(matching: .any)["scan.review.workspace"].exists,
            "Review must use the full product workspace instead of a floating content stack"
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["scan.review.actionBar"].exists,
            "The destructive review action must remain in a stable bottom bar"
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["systemJunk.results.conclusion"].exists,
            "The actual recoverable size must lead the review as its conclusion"
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["systemJunk.review.items"].exists,
            "The exact review list needs an explicit product section"
        )
        let partialCoverage = app.descendants(matching: .any)["storage.coverage.incomplete"]
        XCTAssertTrue(
            partialCoverage.appears(timeout: 5),
            "Partial fixture coverage must be disclosed in review"
        )

        let reviewScreenshot = mainWindow.elementType == .window
            ? mainWindow.screenshot()
            : app.windows.firstMatch.screenshot()
        let reviewAttachment = XCTAttachment(screenshot: reviewScreenshot)
        reviewAttachment.name = "system-junk-review-\(captureSize)"
        reviewAttachment.lifetime = .keepAlways
        add(reviewAttachment)

        let cleanButton = app.buttons["scan.clean"]
        XCTAssertTrue(cleanButton.appears(timeout: 10), "Review should expose the removal action")
        XCTAssertFalse(cleanButton.isEnabled, "System Junk must require an explicit selection")
        // The category checkboxes live in the By type view; App Caches (By app) is the default.
        app.radioButtons["By type"].firstMatch.click()
        let logSelection = app.checkBoxes["systemJunk.category.userLog.selection"]
        XCTAssertTrue(logSelection.appears(timeout: 10))
        logSelection.click()
        let cleanupReady = XCTNSPredicateExpectation(
            predicate: NSPredicate(
                format: "enabled == true AND label == %@",
                "Delete (2) · 2 KB"
            ),
            object: cleanButton
        )
        XCTAssertEqual(
            XCTWaiter().wait(for: [cleanupReady], timeout: 5),
            .completed,
            "Selecting the Logs group should explicitly select both reviewed items and show their size"
        )
        cleanButton.click()

        let confirmationSheet = app.sheets.firstMatch
        XCTAssertTrue(
            confirmationSheet.appears(timeout: 10),
            "Cleanup must use an explicit confirmation sheet"
        )
        let confirmButton = confirmationSheet.buttons["systemJunk.confirm.execute"]
        XCTAssertTrue(confirmButton.appears(timeout: 10), "Exact removal confirmation should be presented")
        XCTAssertEqual(confirmButton.label, "Delete", "Logs are deleted at once")
        confirmButton.click()

        let completed = app.descendants(matching: .any)["scan.completed"]
        XCTAssertTrue(completed.appears(timeout: 10), "Fixture cleanup should reach its typed result")
        XCTAssertTrue(
            app.descendants(matching: .any)["scan.completed.workspace"].exists,
            "Completion must use the full product workspace instead of stacking a second centered title"
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["scan.completed.actionBar"].exists,
            "The next action must remain in a stable bottom bar after cleanup"
        )
        XCTAssertTrue(
            app.staticTexts["Cleanup Partially Completed"].appears(timeout: 10),
            "A partial result must not display an unconditional success title"
        )
        let movedMetric = app.descendants(matching: .any)["cleanupResult.note"]
        XCTAssertTrue(
            movedMetric.appears(timeout: 10),
            "The combined metric must report the number of items actually deleted"
        )

        let screenshot = mainWindow.elementType == .window
            ? mainWindow.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "system-junk-partial-\(captureSize)"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    @discardableResult
    private func assertSystemJunkIdleWorkspace(
        appearance: String,
        captureSize: String
    ) -> XCUIElement {
        let mainWindow = waitForMainWindow()
        if mainWindow.elementType == .window {
            XCTAssertGreaterThanOrEqual(mainWindow.frame.width, 1100)
            XCTAssertGreaterThanOrEqual(mainWindow.frame.height, 720)
        }

        let cleanupArea = app.descendants(matching: .any)["sidebar.tool.systemJunk"]
        XCTAssertTrue(cleanupArea.appears(timeout: 10))
        cleanupArea.click()

        // Current single-form idle: workspace, access state, scan-only safety and details disclosure.
        XCTAssertTrue(
            app.descendants(matching: .any)["systemJunk.idle.workspace"]
                .appears(timeout: 10)
        )
        XCTAssertTrue(app.descendants(matching: .any)["systemJunk.idle.access"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["systemJunk.idle.scanOnly"].exists)
        XCTAssertTrue(app.buttons["systemJunk.idle.detailsToggle"].exists)
        XCTAssertEqual(app.buttons["scan.primary"].label, "Choose Library")
        XCTAssertTrue(app.buttons["scan.primary"].isHittable)
        for tool in ["devJunk", "aiWorkspace", "brokenPreferences"] {
            XCTAssertTrue(app.descendants(matching: .any)["sidebar.tool.\(tool)"].exists,
                          "The sidebar keeps every shipping cleanup tool discoverable: \(tool)")
        }

        let screenshot = mainWindow.elementType == .window
            ? mainWindow.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "system-junk-idle-\(appearance)-\(captureSize)"
        attachment.lifetime = .keepAlways
        add(attachment)
        return mainWindow
    }
}

/// Exercises the shipping System Junk stack rather than the deterministic UI
/// fixture: real NSOpenPanel selection, a real security-scoped bookmark, the
/// real Rust scanner, and (in the explicitly named cleanup test only) a real
/// recoverable macOS Trash move of the isolated temporary log.
final class SystemJunkRealIntegrationUITests: EmeraldCoreUITestsBase {
    override var usesRealSystem: Bool { true }

    private var fixtureRootURL: URL!
    private var libraryURL: URL!
    private var restoreLogURL: URL!
    private var outsideScopeURL: URL!

    override var additionalLaunchArguments: [String] {
        [
            "-uiTestRealSystemJunkIntegration", "YES",
            "-uiTestRealSystemJunkLibraryPath", libraryURL.path,
            "-uiTestProductShellWindow", "YES",
            "-appearanceMode", "Dark",
        ]
    }

    override func setUpWithError() throws {
        try skipUnlessRealSystemAllowed()
        let fixtureRoot = FileManager.default.temporaryDirectory.appendingPathComponent(
            "EmeraldCore-SystemJunk-\(UUID().uuidString)",
            isDirectory: true
        )
        let library = fixtureRoot.appendingPathComponent("Library", isDirectory: true)
        XCTAssertEqual(library.lastPathComponent, "Library")
        fixtureRootURL = fixtureRoot
        libraryURL = library
        restoreLogURL = library.appendingPathComponent("Logs/bookmark-restore-check.log")
        outsideScopeURL = fixtureRoot.appendingPathComponent("Outside Scope/keep.txt")

        let fileManager = FileManager.default
        try fileManager.createDirectory(
            at: restoreLogURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        try fileManager.createDirectory(
            at: library.appendingPathComponent("Caches/com.emeraldcore.fixture"),
            withIntermediateDirectories: true
        )
        try fileManager.createDirectory(
            at: outsideScopeURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        try Data(repeating: 0x4C, count: 64 * 1_024).write(to: restoreLogURL)
        try Data("outside scope must remain unchanged".utf8).write(to: outsideScopeURL)
        try super.setUpWithError()
    }

    override func tearDownWithError() throws {
        defer {
            if let fixtureRootURL {
                try? FileManager.default.removeItem(at: fixtureRootURL)
            }
        }
        try super.tearDownWithError()
    }

    func testRealFolderPickerAndRustScannerReachReviewWithoutMutation() {
        _ = reachRealRustReview()
        // Screen capture avoids a second deep AX traversal of the SwiftUI
        // outline, which can stall the macOS 26 test runner after results land.
        let screenshot = app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "system-junk-real-picker-rust-review-1280x800"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testRealFolderPickerCancelReturnsToIdleWithoutGrantOrScan() {
        _ = waitForMainWindow()
        let cleanupArea = app.descendants(matching: .any)["sidebar.tool.systemJunk"]
        XCTAssertTrue(cleanupArea.appears(timeout: 10))
        cleanupArea.click()

        let primaryButton = app.buttons["scan.primary"]
        XCTAssertTrue(primaryButton.appears(timeout: 10))
        XCTAssertEqual(primaryButton.label, "Choose Library")
        primaryButton.click()

        let openPanel = app.windows["open-panel"]
        XCTAssertTrue(
            openPanel.appears(timeout: 10),
            "Choose Library must open the real macOS folder picker"
        )
        let cancelButton = openPanel.buttons["Cancel"]
        XCTAssertTrue(
            cancelButton.appears(timeout: 10),
            "The real macOS folder picker must expose its Cancel button"
        )
        cancelButton.click()

        let panelClosed = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "exists == false"),
            object: openPanel
        )
        XCTAssertEqual(
            XCTWaiter().wait(for: [panelClosed], timeout: 10),
            .completed,
            "Cancel must close the folder picker"
        )

        XCTAssertTrue(
            app.descendants(matching: .any)["systemJunk.idle.workspace"]
                .appears(timeout: 10),
            "Cancel must return to the unchanged System Junk preflight workspace"
        )
        XCTAssertEqual(
            primaryButton.label,
            "Choose Library",
            "Cancel must not create a persisted folder grant"
        )
        XCTAssertFalse(
            app.descendants(matching: .any)["systemJunk.results"].exists,
            "Cancel must not start the Rust scanner or publish findings"
        )
        XCTAssertFalse(
            app.buttons["scan.cancel"].exists,
            "Cancel must not leave a scan task running"
        )
    }

    func testRealBookmarkRestoresAfterRelaunchAndRevocationRemovesAccess() {
        _ = waitForMainWindow()
        let cleanupArea = app.descendants(matching: .any)["sidebar.tool.systemJunk"]
        XCTAssertTrue(cleanupArea.appears(timeout: 10))
        cleanupArea.click()

        var primaryButton = app.buttons["scan.primary"]
        XCTAssertTrue(primaryButton.appears(timeout: 10))
        XCTAssertEqual(primaryButton.label, "Choose Library")
        primaryButton.click()

        let openPanel = app.windows["open-panel"]
        XCTAssertTrue(openPanel.appears(timeout: 10))
        let chooseFolder = openPanel.buttons["Choose Folder"]
        XCTAssertTrue(chooseFolder.appears(timeout: 10))
        chooseFolder.click()

        let grantReady = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == %@", "Scan"),
            object: primaryButton
        )
        XCTAssertEqual(
            XCTWaiter().wait(for: [grantReady], timeout: 10),
            .completed,
            "Choosing the isolated Library must persist a real bookmark"
        )

        relaunchPreservingRealSystemJunkGrant()
        let restoredCleanupArea = app.descendants(matching: .any)["sidebar.tool.systemJunk"]
        XCTAssertTrue(restoredCleanupArea.appears(timeout: 10))
        restoredCleanupArea.click()

        primaryButton = app.buttons["scan.primary"]
        XCTAssertTrue(primaryButton.appears(timeout: 10))
        XCTAssertEqual(
            primaryButton.label,
            "Scan",
            "A real security-scoped bookmark must restore after relaunch"
        )
        primaryButton.click()

        let restoredResult = app.descendants(matching: .any)["systemJunk.results"]
        XCTAssertTrue(
            restoredResult.appears(timeout: 20),
            "The restored bookmark must authorize the real Rust selected-root scan"
        )
        // Results open "By app" since 2026-10-26; User Logs is a "By type" group.
        app.descendants(matching: .any)["systemJunk.groupBy"].radioButtons.element(boundBy: 1).click()
        let userLogsDisclosure = app.buttons["User Logs"]
        XCTAssertTrue(
            userLogsDisclosure.appears(timeout: 10),
            "The restored Rust scan must publish the fixture's User Logs category"
        )
        userLogsDisclosure.click()
        XCTAssertTrue(
            app.staticTexts[restoreLogURL.lastPathComponent].appears(timeout: 10),
            "The restored scan must publish the exact isolated fixture file"
        )

        let screenshot = app.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "system-junk-real-restored-bookmark-result-1280x800"
        attachment.lifetime = .keepAlways
        add(attachment)

        app.typeKey(",", modifierFlags: [.command])
        let permissionsTab = app.buttons["Permissions"]
        XCTAssertTrue(
            permissionsTab.appears(timeout: 10),
            "The app Settings window must expose its Permissions tab"
        )
        permissionsTab.click()

        let revokeButton = app.buttons.matching(
            NSPredicate(format: "identifier BEGINSWITH %@", "settings.permissions.revoke.")
        ).firstMatch
        XCTAssertTrue(
            revokeButton.appears(timeout: 10),
            "The restored grant must expose a real Revoke action"
        )
        revokeButton.click()
        XCTAssertTrue(
            app.staticTexts["No folders have been selected."].appears(timeout: 10),
            "Revocation must remove the persisted grant from Settings"
        )

        relaunchPreservingRealSystemJunkGrant()
        let revokedCleanupArea = app.descendants(matching: .any)["sidebar.tool.systemJunk"]
        XCTAssertTrue(revokedCleanupArea.appears(timeout: 10))
        revokedCleanupArea.click()

        primaryButton = app.buttons["scan.primary"]
        XCTAssertTrue(primaryButton.appears(timeout: 10))
        XCTAssertEqual(
            primaryButton.label,
            "Choose Library",
            "A revoked bookmark must not restore access on the next launch"
        )
        XCTAssertFalse(app.descendants(matching: .any)["systemJunk.results"].exists)
        XCTAssertTrue(FileManager.default.fileExists(atPath: restoreLogURL.path))
    }

    /// Logs are deleted at once (ADR 0003). The log is the one this test made in its fixture
    /// Library; the opt-in stays because the run mutates through the real panel's grant.
    func testRealSelectedLogIsDeletedAtOnceAfterExplicitConfirmation() throws {
        try requireRealTrashOptIn()
        let outsideContents = try Data(contentsOf: outsideScopeURL)
        _ = reachRealRustReview()

        let cleanButton = app.buttons["scan.clean"]
        XCTAssertTrue(cleanButton.appears(timeout: 10))
        XCTAssertFalse(cleanButton.isEnabled, "A real candidate must never be selected implicitly")

        // The category checkboxes live in the By type view; App Caches (By app) is the default.
        app.radioButtons["By type"].firstMatch.click()
        let logSelection = app.checkBoxes["systemJunk.category.userLog.selection"]
        XCTAssertTrue(logSelection.appears(timeout: 10))
        logSelection.click()

        let cleanupReady = XCTNSPredicateExpectation(
            predicate: NSPredicate(
                // The size follows the count; the real log's size is not fixed.
                format: "enabled == true AND label BEGINSWITH %@",
                "Delete (1) · "
            ),
            object: cleanButton
        )
        XCTAssertEqual(
            XCTWaiter().wait(for: [cleanupReady], timeout: 10),
            .completed,
            "One explicitly selected real log must enable an exact delete action"
        )
        cleanButton.click()

        let confirmationSheet = app.sheets.firstMatch
        XCTAssertTrue(
            confirmationSheet.appears(timeout: 10),
            "The real delete action must require a separate confirmation"
        )
        let confirmButton = confirmationSheet.buttons["systemJunk.confirm.execute"]
        XCTAssertTrue(confirmButton.appears(timeout: 10))
        XCTAssertEqual(confirmButton.label, "Delete")
        confirmButton.click()

        let completed = app.descendants(matching: .any)["scan.completed"]
        XCTAssertTrue(
            completed.appears(timeout: 20),
            "The production Rust cleanup must publish its terminal result"
        )
        XCTAssertTrue(
            app.staticTexts["Cleanup Complete"].appears(timeout: 10),
            "A one-of-one deletion must be reported as an exact completion"
        )
        let processed = app.descendants(matching: .any)["cleanupResult.note"]
        XCTAssertTrue(processed.appears(timeout: 10))
        XCTAssertTrue((processed.value as? String)?.hasPrefix("Items Deleted: 1 ·") == true)
        XCTAssertFalse(
            FileManager.default.fileExists(atPath: restoreLogURL.path),
            "The exact selected log must be gone after it is deleted"
        )
        XCTAssertEqual(
            try Data(contentsOf: outsideScopeURL),
            outsideContents,
            "System Junk cleanup must not mutate a sibling outside the selected Library"
        )

        let screenshot = app.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "system-junk-real-delete-completed-1280x800"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    @discardableResult
    private func reachRealRustReview() -> XCUIElement {
        _ = waitForMainWindow()
        let cleanupArea = app.descendants(matching: .any)["sidebar.tool.systemJunk"]
        XCTAssertTrue(cleanupArea.appears(timeout: 10))
        cleanupArea.click()

        let primaryButton = app.buttons["scan.primary"]
        XCTAssertTrue(primaryButton.appears(timeout: 10))
        XCTAssertEqual(
            primaryButton.label,
            "Choose Library",
            "This real integration run must start without a pre-authorized Library"
        )
        primaryButton.click()

        let openPanel = app.windows["open-panel"]
        XCTAssertTrue(
            openPanel.appears(timeout: 10),
            "Choose Library must open the real macOS folder picker"
        )
        let chooseFolder = openPanel.buttons["Choose Folder"]
        XCTAssertTrue(
            chooseFolder.appears(timeout: 10),
            "The production folder picker must expose its localized confirmation action"
        )
        chooseFolder.click()

        let scanReady = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == %@", "Scan"),
            object: primaryButton
        )
        XCTAssertEqual(XCTWaiter().wait(for: [scanReady], timeout: 10), .completed)
        primaryButton.click()

        let results = app.descendants(matching: .any)["systemJunk.results"]
        XCTAssertTrue(
            results.appears(timeout: 20),
            "The real Rust scanner must publish a review for the selected Library"
        )
        return results
    }

    private func relaunchPreservingRealSystemJunkGrant() {
        app.terminate()
        let stopped = XCTNSPredicateExpectation(
            predicate: NSPredicate(
                format: "state == %d",
                XCUIApplication.State.notRunning.rawValue
            ),
            object: app
        )
        XCTAssertEqual(XCTWaiter().wait(for: [stopped], timeout: 10), .completed)

        if !app.launchArguments.contains("-uiTestPreserveRealSystemJunkGrant") {
            app.launchArguments += ["-uiTestPreserveRealSystemJunkGrant", "YES"]
        }
        app.launch()
        app.activate()
        _ = waitForMainWindow()
    }
}

/// Drives the Duplicates flow through a deterministic DEBUG-only adapter. The
/// fixture-ready marker is mandatory before any action, so these tests cannot
/// fall through to the user's filesystem.
final class DuplicatesSurfaceUITests: EmeraldCoreUITestsBase {

    override var additionalLaunchArguments: [String] {
        [
            "-uiTestTask4Fixture", "YES",
            "-uiTestDuplicatesFixtureDelayMs",
            name.contains("CancellableProgress") ? "120000" : "100",
            "-uiTestProductShellWindow", "YES",
            "-appearanceMode", "Dark",
        ]
    }

    func testDuplicatesIdleWorkspaceExplainsScopeSafetyAndNextSteps() {
        let mainWindow = openDuplicates()

        XCTAssertTrue(
            app.descendants(matching: .any)["duplicates.workspace.header"].appears(timeout: 10)
        )
        // Scope, safety and steps are folded under Details; the key promise stays in view.
        XCTAssertTrue(app.descendants(matching: .any)["duplicates.safety.visibleKeeper"].exists)
        app.buttons["duplicates.detailsToggle"].click()
        for identifier in [
            "duplicates.scope.selectedFolder",
            "duplicates.scope.stagedScan",
            "duplicates.scope.minimumSize",
            "duplicates.safety.visibleKeeper",
            "duplicates.safety.explicitSelection",
            "duplicates.safety.trashRecovery",
            "duplicates.workflow.choose",
            "duplicates.workflow.compare",
            "duplicates.workflow.review",
            "duplicates.scanSettings",
            "duplicates.detailsToggle",
        ] {
            XCTAssertTrue(
                app.descendants(matching: .any)[identifier].exists,
                "Missing workspace contract: \(identifier)"
            )
        }
        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        XCTAssertEqual(scan.label, "Scan")

        let screenshot = mainWindow.elementType == .window
            ? mainWindow.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "duplicates-idle-dark-1280x800"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testDuplicateFixtureRequiresSelectionKeepsOneCopyAndConfirmsTrash() {
        openDuplicates()
        requireDebugFixtureReady(identifier: "task4-duplicates-fixture-ready")

        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        scan.click()

        let selection = app.descendants(matching: .any)["task4-duplicates-selection"]
        XCTAssertTrue(selection.appears(timeout: 10))
        XCTAssertEqual(selection.label, "0", "No duplicate may be selected by default")
        XCTAssertTrue(app.descendants(matching: .any)["task4-duplicates-visible-keeper"].exists)

        app.checkBoxes["duplicates.selectAll"].click()
        XCTAssertEqual(selection.label, "1", "Removal must follow an explicit user selection")
        app.buttons["task4-duplicates-review-trash"].click()

        let confirm = app.buttons["task4-duplicates-confirm-trash"]
        XCTAssertTrue(confirm.appears(timeout: 10))
        app.buttons["Cancel"].click()
        XCTAssertTrue(app.buttons["task4-duplicates-review-trash"].appears(timeout: 10))
        XCTAssertEqual(selection.label, "1", "Cancel retains selection without executing")
        XCTAssertFalse(app.descendants(matching: .any)["task4-duplicates-completed"].exists)
        app.buttons["task4-duplicates-review-trash"].click()
        XCTAssertTrue(confirm.appears(timeout: 10))
        confirm.click()

        let completed = app.descendants(matching: .any)["task4-duplicates-completed"]
        XCTAssertTrue(completed.appears(timeout: 10))
        let contract = app.descendants(matching: .any)["task4-duplicates-completed-contract"]
        XCTAssertTrue(contract.appears(timeout: 10))
        XCTAssertEqual(contract.value as? String, "files=1;mode=trash")
    }

    func testDuplicateScanPublishesCancellableProgressBeforeResults() {
        openDuplicates()
        requireDebugFixtureReady(identifier: "task4-duplicates-fixture-ready")

        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        scan.click()

        XCTAssertTrue(
            app.descendants(matching: .any)["duplicates.scanning"]
                .appears(timeout: 2),
            "The scan must publish visible progress before returning results"
        )
        let cancel = app.buttons["duplicates.scan.cancel"]
        XCTAssertTrue(cancel.appears(timeout: 2))
        cancel.click()
        let note = app.staticTexts["duplicates.error.note"]
        XCTAssertTrue(note.appears(timeout: 5),
                      "Cancelling visible progress must end in a truthful cancelled state")
        XCTAssertEqual((note.value as? String).flatMap { $0.isEmpty ? nil : $0 } ?? note.label,
                       "The scan was stopped. Nothing was changed.")
        XCTAssertTrue(app.descendants(matching: .any)["duplicates.scanAgain"].exists, "and the way back to the setup screen")
        XCTAssertFalse(app.descendants(matching: .any)["task4-duplicates-selection"].exists)
    }

    @discardableResult
    private func openDuplicates() -> XCUIElement {
        let mainWindow = waitForMainWindow()
        let filesArea = app.descendants(matching: .any)["sidebar.tool.spaceLens"]
        XCTAssertTrue(filesArea.appears(timeout: 10))
        filesArea.click()

        let duplicatesTool = app.descendants(matching: .any)["sidebar.tool.duplicates"]
        XCTAssertTrue(duplicatesTool.appears(timeout: 10))
        duplicatesTool.click()
        return mainWindow
    }
}

/// Exercises the standalone Duplicates product through its shipping picker,
/// security-scoped bookmark, Rust staged hash scan, opaque candidate review,
/// and recoverable macOS Trash mutation. All files are test-owned temporary
/// data, and a sibling outside the selected folder is checked byte-for-byte.
final class DuplicatesRealIntegrationUITests: EmeraldCoreUITestsBase {
    override var usesRealSystem: Bool { true }

    private var fixtureRootURL: URL!
    private var selectedFolderURL: URL!
    private var duplicateAURL: URL!
    private var duplicateBURL: URL!
    private var outsideScopeURL: URL!

    override var additionalLaunchArguments: [String] {
        [
            "-AppleLanguages", "(en)",
            "-AppleLocale", "en_US",
            "-uiTestRealDuplicatesIntegration", "YES",
            "-uiTestRealDuplicatesFolderPath", selectedFolderURL.path,
            "-uiTestProductShellWindow", "YES",
            "-appearanceMode", "Dark",
        ]
    }

    override func setUpWithError() throws {
        try skipUnlessRealSystemAllowed()
        let fixtureRoot = FileManager.default.temporaryDirectory.appendingPathComponent(
            "EmeraldCore-Duplicates-\(UUID().uuidString)",
            isDirectory: true
        )
        let selectedFolder = fixtureRoot.appendingPathComponent("Selected Folder", isDirectory: true)
        fixtureRootURL = fixtureRoot
        selectedFolderURL = selectedFolder
        duplicateAURL = selectedFolder.appendingPathComponent("duplicate-original.bin")
        duplicateBURL = selectedFolder.appendingPathComponent("duplicate-copy.bin")
        outsideScopeURL = fixtureRoot.appendingPathComponent("Outside Scope/keep.txt")

        let fileManager = FileManager.default
        try fileManager.createDirectory(at: selectedFolder, withIntermediateDirectories: true)
        try fileManager.createDirectory(
            at: outsideScopeURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        let duplicateData = Data(repeating: 0x44, count: 1_048_576)
        try duplicateData.write(to: duplicateAURL)
        try duplicateData.write(to: duplicateBURL)
        try Data("outside scope must remain unchanged".utf8).write(to: outsideScopeURL)
        try super.setUpWithError()
    }

    override func tearDownWithError() throws {
        defer {
            if let fixtureRootURL {
                try? FileManager.default.removeItem(at: fixtureRootURL)
            }
        }
        try super.tearDownWithError()
    }

    func testRealPickerRustReviewExplicitSelectionAndTrashResult() throws {
        try requireRealTrashOptIn()
        let duplicateContents = try Data(contentsOf: duplicateAURL)
        let outsideContents = try Data(contentsOf: outsideScopeURL)
        _ = waitForMainWindow()
        openDuplicates()

        let primaryButton = app.buttons["scan.primary"]
        XCTAssertTrue(primaryButton.appears(timeout: 10))
        XCTAssertEqual(primaryButton.label, "Choose Folder")
        primaryButton.click()

        let openPanel = app.windows["open-panel"]
        XCTAssertTrue(
            openPanel.appears(timeout: 10),
            "Duplicates must request scope through the real macOS folder picker"
        )
        let chooseFolder = openPanel.buttons["Choose Folder"]
        XCTAssertTrue(chooseFolder.appears(timeout: 10))
        chooseFolder.click()

        let selection = app.descendants(matching: .any)["task4-duplicates-selection"]
        XCTAssertTrue(
            selection.appears(timeout: 60),
            "The real Rust duplicate scanner must publish a review"
        )
        XCTAssertTrue(app.descendants(matching: .any)["duplicates.results.heading"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["duplicates.results.primaryMetric"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["duplicates.results.list"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["duplicates.results.actionBar"].exists)
        XCTAssertEqual(selection.label, "0", "Real duplicate results must start unselected")
        XCTAssertTrue(
            duplicateRow(named: duplicateAURL.lastPathComponent).appears(timeout: 10),
            "The real scanner review must expose the original candidate"
        )
        XCTAssertTrue(
            duplicateRow(named: duplicateBURL.lastPathComponent).appears(timeout: 10),
            "The real scanner review must expose the copied candidate"
        )
        XCTAssertEqual(try Data(contentsOf: duplicateAURL), duplicateContents)
        XCTAssertEqual(try Data(contentsOf: duplicateBURL), duplicateContents)
        XCTAssertEqual(try Data(contentsOf: outsideScopeURL), outsideContents)

        attachScreenshot(name: "duplicates-real-review-1280x800")

        let selectCopies = app.checkBoxes["duplicates.selectAll"]
        XCTAssertTrue(selectCopies.appears(timeout: 10))
        selectCopies.click()
        XCTAssertEqual(selection.label, "1", "Only the non-keeper copy may become selected")
        attachScreenshot(name: "duplicates-real-selected-1280x800")

        let reviewAction = app.buttons["task4-duplicates-review-trash"]
        XCTAssertTrue(reviewAction.appears(timeout: 10))
        XCTAssertTrue(reviewAction.isEnabled)
        reviewAction.click()

        let confirm = app.buttons["task4-duplicates-confirm-trash"]
        XCTAssertTrue(
            confirm.appears(timeout: 10),
            "A separate exact-file review must precede the Trash mutation"
        )
        XCTAssertTrue(
            app.staticTexts["Review Copies Before Moving to Trash"].exists,
            "The confirmation title must describe the recoverable Trash operation truthfully"
        )
        attachScreenshot(name: "duplicates-real-confirm-trash-1280x800")
        confirm.click()

        XCTAssertTrue(
            app.descendants(matching: .any)["task4-duplicates-completed"]
                .appears(timeout: 30),
            "The real Trash operation must publish a terminal result"
        )
        let survivingDuplicates = [duplicateAURL!, duplicateBURL!].filter {
            FileManager.default.fileExists(atPath: $0.path)
        }
        XCTAssertEqual(survivingDuplicates.count, 1, "Exactly one protected keeper must remain")
        guard let survivingDuplicate = survivingDuplicates.first else { return }
        XCTAssertEqual(try Data(contentsOf: survivingDuplicate), duplicateContents)
        XCTAssertEqual(
            try Data(contentsOf: outsideScopeURL),
            outsideContents,
            "Duplicate cleanup must not mutate a sibling outside the selected folder"
        )
        XCTAssertTrue(app.staticTexts["Cleanup Complete"].appears(timeout: 10))

        attachScreenshot(name: "duplicates-real-trash-completed-1280x800")
    }

    private func openDuplicates() {
        let filesArea = app.descendants(matching: .any)["sidebar.tool.spaceLens"]
        XCTAssertTrue(filesArea.appears(timeout: 10))
        filesArea.click()

        let duplicatesTool = app.descendants(matching: .any)["sidebar.tool.duplicates"]
        XCTAssertTrue(duplicatesTool.appears(timeout: 10))
        duplicatesTool.click()
    }

    private func duplicateRow(named fileName: String) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS[c] %@", fileName))
            .firstMatch
    }

    private func attachScreenshot(name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

/// Drives Similar Images through a deterministic DEBUG-only selected-folder
/// adapter. No test in this class can reach the user's filesystem.
/// Exercises Similar Images through the shipping native picker, app-scoped
/// bookmark, Rust perceptual-hash scanner, explicit review, and recoverable
/// macOS Trash mutation. The images and outside-scope sentinel are created in
/// a unique temporary directory owned by this test.
final class SimilarImagesRealIntegrationUITests: EmeraldCoreUITestsBase {
    override var usesRealSystem: Bool { true }

    private var fixtureRootURL: URL!
    private var selectedFolderURL: URL!
    private var originalImageURL: URL!
    private var similarImageURL: URL!
    private var outsideScopeURL: URL!

    override var additionalLaunchArguments: [String] {
        [
            "-AppleLanguages", "(en)",
            "-AppleLocale", "en_US",
            "-uiTestRealSimilarImagesIntegration", "YES",
            "-uiTestRealSimilarImagesFolderPath", selectedFolderURL.path,
            "-uiTestProductShellWindow", "YES",
            "-appearanceMode", "Dark",
        ]
    }

    override func setUpWithError() throws {
        try skipUnlessRealSystemAllowed()
        let fixtureRoot = FileManager.default.temporaryDirectory.appendingPathComponent(
            "EmeraldCore-SimilarImages-\(UUID().uuidString)",
            isDirectory: true
        )
        let selectedFolder = fixtureRoot.appendingPathComponent("Selected Photos", isDirectory: true)
        fixtureRootURL = fixtureRoot
        selectedFolderURL = selectedFolder
        originalImageURL = selectedFolder.appendingPathComponent("coast-original.png")
        similarImageURL = selectedFolder.appendingPathComponent("coast-edited.png")
        outsideScopeURL = fixtureRoot.appendingPathComponent("Outside Scope/keep.txt")

        let fileManager = FileManager.default
        try fileManager.createDirectory(at: selectedFolder, withIntermediateDirectories: true)
        try fileManager.createDirectory(
            at: outsideScopeURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        let imageData = try makeDeterministicPNG()
        XCTAssertGreaterThan(imageData.count, 10 * 1_024)
        try imageData.write(to: originalImageURL)
        try imageData.write(to: similarImageURL)
        try Data("outside scope must remain unchanged".utf8).write(to: outsideScopeURL)
        try super.setUpWithError()
    }

    override func tearDownWithError() throws {
        defer {
            if let fixtureRootURL {
                try? FileManager.default.removeItem(at: fixtureRootURL)
            }
        }
        try super.tearDownWithError()
    }

    func testLoadedSquareThumbnailsDoNotBlockHeaderMouseCollapse() throws {
        let imageContents = try Data(contentsOf: originalImageURL)
        let outsideContents = try Data(contentsOf: outsideScopeURL)
        _ = waitForMainWindow()
        openSimilarImages()
        let primary = app.buttons["scan.primary"]
        XCTAssertTrue(primary.appears(timeout: 10))
        primary.click()
        let panel = app.windows["open-panel"]
        XCTAssertTrue(panel.appears(timeout: 10))
        panel.buttons["Choose Folder"].click()

        let selection = app.descendants(matching: .any)["similarImages.selectionCount"]
        XCTAssertTrue(selection.appears(timeout: 60))
        XCTAssertEqual(selection.label, "0")
        let thumbnails = app.descendants(matching: .any)["similarImages.thumbnailCount"]
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == '2'"), object: thumbnails
        )], timeout: 15), .completed)

        let group = app.descendants(matching: .any)
            .matching(identifier: "similarImages.group").firstMatch
        let header = group.buttons.matching(
            NSPredicate(format: "label CONTAINS %@", "similar images,")
        ).firstMatch
        XCTAssertTrue(header.appears(timeout: 10))
        let copySelection = app.buttons["similarImages.candidate.selection"].firstMatch
        XCTAssertTrue(copySelection.appears(timeout: 10))
        copySelection.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
        XCTAssertEqual(selection.label, "1")

        for _ in 0..<2 {
            XCTAssertTrue(header.isHittable)
            // Coordinate clicks are essential: AXPress bypasses the clipped
            // thumbnail's hit region and would miss this regression entirely.
            header.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
            XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(
                predicate: NSPredicate(format: "exists == false"), object: copySelection
            )], timeout: 5), .completed, "Loaded thumbnail must not intercept the header click")
            XCTAssertEqual(selection.label, "1", "Collapsing must preserve explicit selection")
            header.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
            XCTAssertTrue(copySelection.appears(timeout: 5))
            XCTAssertEqual(selection.label, "1")
        }

        app.buttons["similarImages.reviewTrash"].click()
        XCTAssertTrue(app.buttons["similarImages.confirmTrash"].appears(timeout: 5))
        app.sheets.buttons["Cancel"].firstMatch.click()
        XCTAssertEqual(XCTWaiter().wait(for: [XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "exists == false"),
            object: app.buttons["similarImages.confirmTrash"]
        )], timeout: 5), .completed)
        XCTAssertEqual(selection.label, "1")
        XCTAssertEqual(try Data(contentsOf: originalImageURL), imageContents)
        XCTAssertEqual(try Data(contentsOf: similarImageURL), imageContents)
        XCTAssertEqual(try Data(contentsOf: outsideScopeURL), outsideContents)
    }

    func testRealPickerRustReviewExplicitSelectionAndTrashResult() throws {
        try requireRealTrashOptIn()
        let imageContents = try Data(contentsOf: originalImageURL)
        let outsideContents = try Data(contentsOf: outsideScopeURL)
        _ = waitForMainWindow()
        openSimilarImages()

        let primaryButton = app.buttons["scan.primary"]
        XCTAssertTrue(primaryButton.appears(timeout: 10))
        XCTAssertEqual(primaryButton.label, "Choose Folder")
        primaryButton.click()

        let openPanel = app.windows["open-panel"]
        XCTAssertTrue(
            openPanel.appears(timeout: 10),
            "Similar Images must request scope through the real macOS folder picker"
        )
        let chooseFolder = openPanel.buttons["Choose Folder"]
        XCTAssertTrue(chooseFolder.appears(timeout: 10))
        chooseFolder.click()

        let selection = app.descendants(matching: .any)["similarImages.selectionCount"]
        XCTAssertTrue(
            selection.appears(timeout: 60),
            "The real Rust perceptual-hash scanner must publish a review"
        )
        XCTAssertEqual(selection.label, "0", "Real similar-image results must start unselected")
        XCTAssertTrue(app.descendants(matching: .any)["similarImages.visibleKeeper"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["similarImages.keeperRow"].exists)
        for identifier in [
            "similarImages.results.heading",
            "similarImages.results.primaryMetric",
            "similarImages.results.list",
            "similarImages.results.actionBar",
        ] {
            XCTAssertTrue(
                app.descendants(matching: .any)[identifier].appears(timeout: 10),
                "Missing Similar Images result workspace contract: \(identifier)"
            )
        }
        XCTAssertTrue(imageRow(named: originalImageURL.lastPathComponent).appears(timeout: 10))
        XCTAssertTrue(imageRow(named: similarImageURL.lastPathComponent).appears(timeout: 10))
        let thumbnailCount = app.descendants(matching: .any)["similarImages.thumbnailCount"]
        XCTAssertTrue(thumbnailCount.appears(timeout: 10))
        let thumbnailsLoaded = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == %@", "2"),
            object: thumbnailCount
        )
        XCTAssertEqual(
            XCTWaiter().wait(for: [thumbnailsLoaded], timeout: 15),
            .completed,
            "Both reviewed images must render verified thumbnails"
        )
        XCTAssertEqual(try Data(contentsOf: originalImageURL), imageContents)
        XCTAssertEqual(try Data(contentsOf: similarImageURL), imageContents)
        XCTAssertEqual(try Data(contentsOf: outsideScopeURL), outsideContents)
        attachScreenshot(name: "similar-images-real-review-1280x800")

        let selectCopies = app.checkBoxes["similarImages.selectAll"]
        XCTAssertTrue(selectCopies.appears(timeout: 10))
        selectCopies.click()
        XCTAssertEqual(selection.label, "1", "Only the non-keeper image may become selected")
        attachScreenshot(name: "similar-images-real-selected-1280x800")

        let reviewAction = app.buttons["similarImages.reviewTrash"]
        XCTAssertTrue(reviewAction.appears(timeout: 10))
        XCTAssertTrue(reviewAction.isEnabled)
        reviewAction.click()

        let confirm = app.buttons["similarImages.confirmTrash"]
        XCTAssertTrue(
            confirm.appears(timeout: 10),
            "A separate review must precede the Trash mutation"
        )
        attachScreenshot(name: "similar-images-real-confirm-trash-1280x800")
        confirm.click()

        let completed = app.descendants(matching: .any)["similarImages.completedContract"]
        XCTAssertTrue(completed.appears(timeout: 30))
        XCTAssertEqual(completed.value as? String, "files=1;mode=trash")

        let survivors = [originalImageURL!, similarImageURL!].filter {
            FileManager.default.fileExists(atPath: $0.path)
        }
        XCTAssertEqual(survivors.count, 1, "Exactly one protected keeper must remain")
        guard let survivor = survivors.first else { return }
        XCTAssertEqual(try Data(contentsOf: survivor), imageContents)
        XCTAssertEqual(
            try Data(contentsOf: outsideScopeURL),
            outsideContents,
            "Similar-image cleanup must not mutate a sibling outside the selected folder"
        )
        XCTAssertTrue(app.staticTexts["Cleanup Complete"].appears(timeout: 10))
        attachScreenshot(name: "similar-images-real-trash-completed-1280x800")
    }

    private func openSimilarImages() {
        let filesArea = app.descendants(matching: .any)["sidebar.tool.spaceLens"]
        XCTAssertTrue(filesArea.appears(timeout: 10))
        filesArea.click()

        let tool = app.descendants(matching: .any)["sidebar.tool.similarImages"]
        XCTAssertTrue(
            tool.appears(timeout: 10),
            "Files workspace must expose Similar Images as a visible tool"
        )
        tool.click()
    }

    private func imageRow(named fileName: String) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS[c] %@", fileName))
            .firstMatch
    }

    private func attachScreenshot(name: String) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private func makeDeterministicPNG() throws -> Data {
        let width = 512
        let height = 512
        guard let bitmap = NSBitmapImageRep(
            bitmapDataPlanes: nil,
            pixelsWide: width,
            pixelsHigh: height,
            bitsPerSample: 8,
            samplesPerPixel: 4,
            hasAlpha: true,
            isPlanar: false,
            colorSpaceName: .deviceRGB,
            bytesPerRow: width * 4,
            bitsPerPixel: 32
        ) else {
            throw FixtureImageError.bitmapCreationFailed
        }

        guard let bitmapData = bitmap.bitmapData else {
            throw FixtureImageError.bitmapCreationFailed
        }
        var state: UInt32 = 0xEC0A_57A1
        for offset in stride(from: 0, to: width * height * 4, by: 4) {
            state ^= state << 13
            state ^= state >> 17
            state ^= state << 5
            bitmapData[offset] = UInt8(truncatingIfNeeded: state)
            bitmapData[offset + 1] = UInt8(truncatingIfNeeded: state >> 8)
            bitmapData[offset + 2] = UInt8(truncatingIfNeeded: state >> 16)
            bitmapData[offset + 3] = 255
        }
        guard let png = bitmap.representation(using: .png, properties: [:]) else {
            throw FixtureImageError.pngEncodingFailed
        }
        return png
    }

    private enum FixtureImageError: Error {
        case bitmapCreationFailed
        case pngEncodingFailed
    }
}

final class SimilarImagesSurfaceUITests: EmeraldCoreUITestsBase {

    override var additionalLaunchArguments: [String] {
        var arguments = [
            "-AppleLanguages", "(en)",
            "-AppleLocale", "en_US",
            "-uiTestSimilarImagesFixture", "YES",
            "-uiTestSimilarImagesFixtureDelayMs",
            name.contains("CancellableProgress") ? "30000" : "100",
            "-appearanceMode", name.contains("Light") ? "Light" : "Dark",
        ]
        arguments += [
            name.contains("Minimum")
                ? "-uiTestMinimumProductShellWindow"
                : "-uiTestProductShellWindow",
            "YES",
        ]
        return arguments
    }

    func testSimilarImagesIdleWorkspaceLight() {
        assertIdleWorkspace(appearance: "light")
    }

    func testSimilarImagesIdleWorkspaceDark() {
        assertIdleWorkspace(appearance: "dark")
    }

    func testSimilarImagesIdleWorkspaceMinimumDark() {
        let window = assertIdleWorkspace(appearance: "dark", captureSize: "1100x720")
        if window.elementType == .window {
            XCTAssertGreaterThanOrEqual(window.frame.width, 1100)
            XCTAssertGreaterThanOrEqual(window.frame.height, 720)
        }
    }

    func testSimilarImagesScanPublishesCancellableProgress() {
        openSimilarImages()
        requireDebugFixtureReady(identifier: "similarImages-fixture-ready")

        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        scan.click()

        XCTAssertTrue(
            app.descendants(matching: .any)["similarImages.scanning"]
                .appears(timeout: 2),
            "Similar Images must publish visible progress before returning results"
        )
        let cancel = app.buttons["similarImages.scan.cancel"]
        XCTAssertTrue(cancel.appears(timeout: 2))
        cancel.click()
        XCTAssertTrue(
            app.staticTexts["Similar image scan cancelled"].appears(timeout: 5),
            "Cancelling visible progress must end in a truthful cancelled state"
        )
        XCTAssertFalse(app.descendants(matching: .any)["similarImages.selectionCount"].exists)
    }

    func testSimilarImagesRequiresExplicitSelectionProtectsKeeperAndConfirmsTrash() {
        openSimilarImages()
        requireDebugFixtureReady(identifier: "similarImages-fixture-ready")

        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        scan.click()

        let selection = app.descendants(matching: .any)["similarImages.selectionCount"]
        XCTAssertTrue(selection.appears(timeout: 10))
        XCTAssertEqual(selection.label, "0", "No similar image may be selected by default")
        XCTAssertTrue(app.descendants(matching: .any)["similarImages.visibleKeeper"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["similarImages.keeperRow"].exists)

        let removable = app.buttons["similarImages.candidate.selection"]
        XCTAssertTrue(removable.appears(timeout: 10))
        XCTAssertEqual(removable.label, "Select image for Trash review")
        removable.click()

        let selectedExpectation = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == %@", "1"),
            object: selection
        )
        XCTAssertEqual(XCTWaiter().wait(for: [selectedExpectation], timeout: 5), .completed)

        let review = app.buttons["similarImages.reviewTrash"]
        XCTAssertTrue(review.appears(timeout: 10))
        review.click()

        let confirm = app.buttons["similarImages.confirmTrash"]
        XCTAssertTrue(confirm.appears(timeout: 10))
        confirm.click()

        let completed = app.descendants(matching: .any)["similarImages.completedContract"]
        XCTAssertTrue(completed.appears(timeout: 10))
        XCTAssertEqual(completed.value as? String, "files=1;mode=trash")
    }

    @discardableResult
    private func assertIdleWorkspace(
        appearance: String,
        captureSize: String = "1280x800"
    ) -> XCUIElement {
        let mainWindow = openSimilarImages()
        requireDebugFixtureReady(identifier: "similarImages-fixture-ready")
        // Scope, safety and steps are folded under Details; the key promise stays in view.
        XCTAssertTrue(app.descendants(matching: .any)["similarImages.safety.visibleKeeper"].appears(timeout: 10))
        app.buttons["similarImages.detailsToggle"].click()

        for identifier in [
            "similarImages.workspace.header",
            "similarImages.scope.selectedFolder",
            "similarImages.scope.perceptualComparison",
            "similarImages.scope.threshold",
            "similarImages.safety.visibleKeeper",
            "similarImages.safety.explicitSelection",
            "similarImages.safety.trashRecovery",
            "similarImages.workflow.choose",
            "similarImages.workflow.compare",
            "similarImages.workflow.review",
            "similarImages.scanSettings",
            "similarImages.detailsToggle",
        ] {
            XCTAssertTrue(
                app.descendants(matching: .any)[identifier].exists,
                "Missing Similar Images workspace contract: \(identifier)"
            )
        }
        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        XCTAssertEqual(scan.label, "Scan")

        let screenshot = mainWindow.elementType == .window
            ? mainWindow.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "similar-images-idle-\(appearance)-\(captureSize)"
        attachment.lifetime = .keepAlways
        add(attachment)
        return mainWindow
    }

    @discardableResult
    private func openSimilarImages() -> XCUIElement {
        let mainWindow = waitForMainWindow()
        let filesArea = app.descendants(matching: .any)["sidebar.tool.spaceLens"]
        XCTAssertTrue(filesArea.appears(timeout: 10))
        filesArea.click()

        let tool = app.descendants(matching: .any)["sidebar.tool.similarImages"]
        XCTAssertTrue(tool.appears(timeout: 10))
        tool.click()
        return mainWindow
    }
}

/// Opt-in observation of an already-running product. The B-1 journey can scan
/// only the existing synthetic grant; no method opens a picker or executes mutation.
final class ApplicationsAttachedReviewUITests: XCTestCase {
    /// Opt-in manual TCC handshake before attaching to the real app. Keep this
    /// same built runner for the following checks so approval survives signing.
    func testB1RunnerDocumentsConsentPreflight() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["EMERALD_VERIFY_B1_RUNNER_CONSENT"] == "1")
        continueAfterFailure = false
        XCTAssertEqual(Bundle.main.bundleIdentifier, "com.emeraldcore.app.uitests.xctrunner")
        let source = URL(fileURLWithPath: #filePath)
        XCTAssertTrue(source.path.hasSuffix("/emerald-gui/EmeraldCoreUITests/EmeraldCoreLaunchTests.swift"))
        print("B1 runner PID=\(ProcessInfo.processInfo.processIdentifier): read-only test-source access; waiting for a manual OS decision if prompted.")
        XCTAssertFalse(try Data(contentsOf: source).isEmpty)
    }

    /// Actual VoiceOver captions must be inspected; passing this method alone
    /// proves navigation/Cancel only, never that a particular phrase was spoken.
    func testAttachedB1VoiceOverConfirmationAndCancel() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["EMERALD_VERIFY_B1_VOICEOVER"] == "1")
        continueAfterFailure = false
        XCTAssertTrue(NSWorkspace.shared.isVoiceOverEnabled)
        let candidates = NSRunningApplication.runningApplications(withBundleIdentifier: "com.emeraldcore.app")
        XCTAssertEqual(candidates.count, 1)
        XCTAssertTrue(candidates.first?.bundleURL?.path.hasSuffix("/target/verification/u3-slice4-focus-derived/Build/Products/Debug/Emerald Core.app") == true)
        let app = XCUIApplication(bundleIdentifier: "com.emeraldcore.app")
        app.activate()
        XCTAssertFalse(app.descendants(matching: .any)["open-panel"].exists)
        XCTAssertTrue(app.buttons["Cancel"].exists)
        XCTAssertTrue(app.staticTexts["Files: 1 · 8 B"].exists)
        func capture(_ name: String) {
            // Allow the real caption panel to draw after each navigation key.
            // No safety assertion or speech verdict depends on this interval.
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
            let attachment = XCTAttachment(screenshot: app.windows.firstMatch.screenshot())
            attachment.name = name
            attachment.lifetime = .keepAlways
            add(attachment)
        }
        // The already-authorized terminal drives only VO navigation/Escape.
        // This runner observes, avoiding a new input-control permission request.
        print("B1_VO_RECORDER_READY")
        fflush(stdout)
        for index in 0..<36 {
            XCTAssertTrue(candidates[0].isActive)
            capture("b1-vo-live-\(index)")
        }
        XCTAssertTrue(app.buttons["Cancel"].disappears(timeout: 5))
        XCTAssertFalse(app.textFields["applications.related.review.search"].exists)
        XCTAssertFalse(app.buttons["Review Related Data"].exists, "Cancel must invalidate the frozen scan")
        XCTAssertTrue(app.buttons["applications.detail.done"].exists)
        capture("b1-vo-after-escape-detail-focus")
    }

    /// Current production Review only: no picker, scan, confirmation or mutation.
    func testAttachedB1ReviewEmptySearchAndMinimumScroll() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["EMERALD_VERIFY_B1_CLOSURE"] == "1")
        continueAfterFailure = false
        let candidates = NSRunningApplication.runningApplications(withBundleIdentifier: "com.emeraldcore.app")
        XCTAssertEqual(candidates.count, 1)
        XCTAssertTrue(candidates.first?.bundleURL?.path.hasSuffix("/target/verification/u3-slice4-focus-derived/Build/Products/Debug/Emerald Core.app") == true)
        let app = XCUIApplication(bundleIdentifier: "com.emeraldcore.app")
        app.activate()
        XCTAssertFalse(app.descendants(matching: .any)["open-panel"].exists)
        let search = app.textFields["applications.related.review.search"]
        XCTAssertTrue(search.appears(timeout: 5))
        XCTAssertTrue(app.staticTexts["Checked: 4 items, 29 B · Places it couldn’t read: 0"].exists)
        XCTAssertTrue(app.staticTexts["0 selected · 0 B"].exists)
        let window = app.windows.firstMatch
        XCTAssertEqual(window.frame.width, 1100, accuracy: 1)
        XCTAssertEqual(window.frame.height, 752, accuracy: 1) // 720 content + title bar.
        let pasteboard = NSPasteboard.general
        let previous = (pasteboard.pasteboardItems ?? []).map { item in
            item.types.compactMap { type in item.data(forType: type).map { (type, $0) } }
        }
        var lastClipboardChange: Int?
        defer {
            if pasteboard.changeCount == lastClipboardChange {
                pasteboard.clearContents()
                pasteboard.writeObjects(previous.map { entries in
                    let item = NSPasteboardItem()
                    for (type, data) in entries { item.setData(data, forType: type) }
                    return item
                })
            }
        }
        search.click()
        app.typeKey("a", modifierFlags: .command)
        pasteboard.clearContents()
        pasteboard.setString("no-matching-synthetic-item", forType: .string)
        lastClipboardChange = pasteboard.changeCount
        app.typeKey("v", modifierFlags: .command)
        XCTAssertEqual(search.value as? String, "no-matching-synthetic-item")
        XCTAssertEqual(app.checkBoxes.count, 0)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@ OR value BEGINSWITH %@",
            "No Results for", "No Results for")).firstMatch.exists)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label == %@ OR value == %@",
            "Check the spelling or try a new search.", "Check the spelling or try a new search.")).firstMatch.exists)
        XCTAssertTrue(app.staticTexts["Checked: 4 items, 29 B · Places it couldn’t read: 0"].exists)
        XCTAssertFalse(app.buttons["applications.related.review.prepare"].isEnabled)
        let emptyCapture = XCTAttachment(screenshot: app.screenshot())
        emptyCapture.name = "b1-closure-actual-filtered-empty"
        emptyCapture.lifetime = .keepAlways
        add(emptyCapture)
        app.typeKey("a", modifierFlags: .command)
        app.typeKey(.delete, modifierFlags: [])
        XCTAssertEqual(app.checkBoxes.count, 1)
        let scroll = app.scrollViews["applications.related.review"]
        XCTAssertTrue(scroll.exists)
        let group = app.descendants(matching: .any).matching(identifier: "applications.related.review.group.ambiguous").firstMatch
        let lastName = group.staticTexts["Xcode"]
        let lastReason = group.staticTexts["A matching app name does not prove ownership"]
        XCTAssertTrue(lastName.exists)
        XCTAssertTrue(lastReason.exists)
        // SwiftUI can report offscreen static text as hittable; require its
        // final explanation to fit inside the actual scroll viewport.
        for _ in 0..<4 where !scroll.frame.contains(lastReason.frame) {
            scroll.scroll(byDeltaX: 0, deltaY: -250)
        }
        XCTAssertTrue(lastName.isHittable, "The last group must be reachable above the fixed actions")
        XCTAssertTrue(scroll.frame.contains(lastReason.frame), "The last explanation must be visible, not hidden behind the footer")
        for id in ["applications.related.review.cancel", "applications.related.review.prepare"] {
            XCTAssertTrue(window.frame.contains(app.buttons[id].frame), id)
        }
        XCTAssertTrue(app.buttons["applications.related.review.cancel"].isHittable)
        let scrollCapture = XCTAttachment(screenshot: app.screenshot())
        scrollCapture.name = "b1-closure-actual-minimum-last-group"
        scrollCapture.lifetime = .keepAlways
        add(scrollCapture)
        app.buttons["applications.related.review.cancel"].click()
        XCTAssertTrue(search.disappears(timeout: 5))
        XCTAssertFalse(app.descendants(matching: .any)["applications.related.trash.confirmation"].exists)
        app.buttons["applications.detail.done"].click()
        let inventorySearch = app.textFields["applications.inventory.search"]
        XCTAssertTrue(inventorySearch.appears(timeout: 5))
        for query in ["no-matching-synthetic-item", "Xcode"] {
            inventorySearch.click()
            app.typeKey("a", modifierFlags: .command)
            pasteboard.clearContents()
            pasteboard.setString(query, forType: .string)
            lastClipboardChange = pasteboard.changeCount
            app.typeKey("v", modifierFlags: .command)
            let cards = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "applications.inventory.card."))
            XCTAssertEqual(cards.count, query == "Xcode" ? 1 : 0)
            if query != "Xcode" {
                XCTAssertTrue(app.staticTexts["Apps: 0"].exists)
                let capture = XCTAttachment(screenshot: app.screenshot())
                capture.name = "b1-closure-actual-inventory-search-empty"
                capture.lifetime = .keepAlways
                add(capture)
            }
        }
    }

    /// Opt-in real-app journey. Attaches without launching or injecting services.
    /// The execution button is inspected but never activated.
    func testAttachedB1ApplicationsReadOnlyJourney() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["EMERALD_VERIFY_B1_JOURNEY"] == "1")
        continueAfterFailure = false
        let candidates = NSRunningApplication.runningApplications(withBundleIdentifier: "com.emeraldcore.app")
        XCTAssertEqual(candidates.count, 1)
        let candidate = try XCTUnwrap(candidates.first)
        XCTAssertTrue(candidate.bundleURL?.path.hasSuffix("/target/verification/u3-slice4-focus-derived/Build/Products/Debug/Emerald Core.app") == true)
        let locale = ProcessInfo.processInfo.environment["EMERALD_VERIFY_B1_LOCALE"] ?? "en"
        XCTAssertTrue(["en", "ko"].contains(locale))
        let resources = try XCTUnwrap(Bundle(url: try XCTUnwrap(candidate.bundleURL)
            .appendingPathComponent("Contents/Resources/\(locale).lproj")))
        func text(_ key: String, _ arguments: CVarArg...) -> String {
            String(format: resources.localizedString(forKey: key, value: nil, table: nil), arguments: arguments)
        }
        let app = XCUIApplication(bundleIdentifier: "com.emeraldcore.app")
        app.activate()
        XCTAssertFalse(app.descendants(matching: .any)["open-panel"].exists)
        XCTAssertEqual(app.sheets.count, 0, "Begin at the real Applications inventory")
        let search = app.textFields["applications.inventory.search"]
        XCTAssertTrue(search.appears(timeout: 10))

        let pasteboard = NSPasteboard.general
        let previous = (pasteboard.pasteboardItems ?? []).map { item in
            item.types.compactMap { type in item.data(forType: type).map { (type, $0) } }
        }
        var lastClipboardChange: Int?
        defer {
            if pasteboard.changeCount == lastClipboardChange {
                pasteboard.clearContents()
                pasteboard.writeObjects(previous.map { entries in
                    let item = NSPasteboardItem()
                    for (type, data) in entries { item.setData(data, forType: type) }
                    return item
                })
            }
        }
        func capture(_ name: String) {
            let image = XCTAttachment(screenshot: app.screenshot())
            image.name = "b1-actual-sandbox-\(name)"
            image.lifetime = .keepAlways
            add(image)
        }
        func paste(_ query: String, into field: XCUIElement) {
            field.click()
            app.typeKey("a", modifierFlags: .command)
            pasteboard.clearContents()
            pasteboard.setString(query, forType: .string)
            lastClipboardChange = pasteboard.changeCount
            app.typeKey("v", modifierFlags: .command)
            XCTAssertEqual(field.value as? String, query)
        }

        paste("Xcode", into: search)
        // Replacing a nonempty query must use text editing, not the inventory's
        // bulk-selection shortcut, both outside and inside selection mode.
        paste("Xcode", into: search)
        let selectionMode = app.buttons["applications.inventory.selectionMode"]
        selectionMode.click()
        let selectionStarted = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == %@", text("applications.a11y.exitSelection")),
            object: selectionMode)
        XCTAssertEqual(XCTWaiter.wait(for: [selectionStarted], timeout: 3), .completed)
        paste("Xcode", into: search)
        selectionMode.click()
        let selectionEnded = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label == %@", text("applications.a11y.enterSelection")),
            object: selectionMode)
        XCTAssertEqual(XCTWaiter.wait(for: [selectionEnded], timeout: 3), .completed)
        let card = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@ AND label BEGINSWITH %@",
            "applications.inventory.card.", "Xcode, com.apple.dt.Xcode,")).firstMatch
        XCTAssertTrue(card.appears(timeout: 5))
        let inventoryID = card.identifier
        capture("inventory-search")
        card.click()
        let done = app.buttons["applications.detail.done"]
        XCTAssertTrue(done.appears(timeout: 5))
        capture("detail-before-scan")
        app.menuButtons[text("applications.related.savedFolders")].click()
        let grant = app.menuItems["applications.related.savedGrant.72009902-3b98-466f-aedb-790aed3e447f"]
        XCTAssertTrue(grant.appears(timeout: 3))
        grant.click()
        XCTAssertTrue(app.staticTexts[text("applications.related.selectedFolder", "u3-related-native-fixture")].appears(timeout: 5))

        func scanAndReview() {
            let scan = app.buttons[text("applications.related.scan")]
            XCTAssertTrue(scan.isEnabled)
            scan.click()
            XCTAssertTrue(app.staticTexts[text("applications.related.summary", 4, "29 bytes")].appears(timeout: 20))
            app.buttons[text("applications.related.review.open")].click()
            XCTAssertTrue(app.staticTexts[text("applications.related.review.summary", 4, "29 bytes", 0)].appears(timeout: 5))
            XCTAssertTrue(app.staticTexts[text("applications.related.review.selected", 0, "0 bytes")].exists)
            XCTAssertEqual(app.checkBoxes.count, 1)
        }
        scanAndReview()
        capture("review-zero")
        let selected = app.checkBoxes.matching(NSPredicate(format: "label == %@", "com.apple.dt.Xcode")).firstMatch
        let candidateID = selected.identifier
        selected.click()
        XCTAssertTrue(app.staticTexts[text("applications.related.review.selected", 1, "8 bytes")].exists)
        let reviewSearch = app.textFields["applications.related.review.search"]
        paste("com.apple.dt.Xcode", into: reviewSearch)
        paste("com.apple.dt.Xcode", into: reviewSearch)
        app.menuButtons["applications.related.review.sort"].click()
        app.menuItems[text("applications.related.review.sortSize")].click()
        XCTAssertTrue(app.checkBoxes[candidateID].exists)
        let selectedValue = app.checkBoxes[candidateID].value
        XCTAssertTrue((selectedValue as? NSNumber)?.intValue == 1 || selectedValue as? String == "1")
        XCTAssertTrue(app.staticTexts[text("applications.related.review.selected", 1, "8 bytes")].exists)
        capture("review-selected-search-sort")
        app.buttons["applications.related.review.prepare"].click()
        let confirmation = app.descendants(matching: .any).matching(identifier: "applications.related.trash.confirmation").firstMatch
        XCTAssertTrue(confirmation.appears(timeout: 10))
        XCTAssertTrue(app.staticTexts[text("applications.related.trash.summary", 1, "8 bytes")].exists)
        XCTAssertTrue(app.buttons[text("applications.related.trash.move")].isEnabled)
        capture("confirmation-no-execution")
        app.buttons[text("applications.related.trash.cancel")].click()
        XCTAssertTrue(confirmation.disappears(timeout: 5))
        XCTAssertFalse(app.textFields["applications.related.review.search"].exists)
        XCTAssertFalse(app.buttons[text("applications.related.review.open")].exists, "Confirmation Cancel invalidates the frozen scan")
        XCTAssertTrue(app.staticTexts[text("applications.related.selectedFolder", "u3-related-native-fixture")].exists)
        capture("confirmation-cancel")
        scanAndReview()
        app.buttons["applications.related.review.cancel"].click()
        XCTAssertTrue(reviewSearch.disappears(timeout: 5))
        app.buttons[text("applications.related.review.open")].click()
        XCTAssertTrue(app.staticTexts[text("applications.related.review.selected", 0, "0 bytes")].exists)
        XCTAssertFalse(app.buttons["applications.related.review.prepare"].isEnabled)
        capture("review-reentered-zero")
        app.buttons["applications.related.review.cancel"].click()
        done.click()
        XCTAssertTrue(app.buttons[inventoryID].appears(timeout: 5))
        XCTAssertEqual(app.sheets.count, 0)
        XCTAssertFalse(app.descendants(matching: .any)["open-panel"].exists)
        capture("inventory-return")
    }

    func testAttachedSyntheticReviewSearchAndSort() throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["EMERALD_VERIFY_ATTACHED_REVIEW"] == "1")
        continueAfterFailure = false
        let candidates = NSRunningApplication.runningApplications(withBundleIdentifier: "com.emeraldcore.app")
        XCTAssertEqual(candidates.count, 1)
        let candidate = try XCTUnwrap(candidates.first)
        XCTAssertTrue(candidate.isActive)
        let app = XCUIApplication(bundleIdentifier: "com.emeraldcore.app")
        XCTAssertTrue(app.staticTexts["Checked: 4 items, 29 B · Places it couldn’t read: 0"].exists)
        let selected = app.checkBoxes.matching(NSPredicate(format: "label == %@", "com.apple.dt.Xcode")).firstMatch
        XCTAssertTrue(selected.exists)
        let identifier = selected.identifier
        func isChecked(_ element: XCUIElement) -> Bool {
            if let value = element.value as? NSNumber { return value.intValue == 1 }
            return element.value as? String == "1"
        }
        if !isChecked(selected) { selected.click() }
        XCTAssertTrue(app.staticTexts["1 selected · 8 B"].exists)
        let search = app.textFields["applications.related.review.search"]
        search.click()
        // Use the real field editor's Paste action, independent of the host IME.
        // Preserve the user's clipboard without logging or retaining its content.
        let pasteboard = NSPasteboard.general
        let previous = (pasteboard.pasteboardItems ?? []).map { item in
            item.types.compactMap { type in item.data(forType: type).map { (type, $0) } }
        }
        defer {
            pasteboard.clearContents()
            let restored = previous.map { entries in
                let item = NSPasteboardItem()
                for (type, data) in entries { item.setData(data, forType: type) }
                return item
            }
            pasteboard.writeObjects(restored)
        }
        pasteboard.clearContents()
        pasteboard.setString("com.apple.dt.Xcode", forType: .string)
        app.menuBars.menuBarItems["Edit"].click()
        app.menuItems["Paste"].click()
        XCTAssertEqual(search.value as? String, "com.apple.dt.Xcode")
        XCTAssertFalse(app.staticTexts["Xcode Notes.txt"].exists)
        app.menuButtons["applications.related.review.sort"].click()
        app.menuItems["Size"].click()
        XCTAssertTrue(isChecked(app.checkBoxes[identifier]))
        XCTAssertTrue(app.staticTexts["1 selected · 8 B"].exists)
        let image = XCTAttachment(screenshot: app.screenshot())
        image.name = "actual-sandbox-related-review-search-sort"
        image.lifetime = .keepAlways
        add(image)
        search.click()
        app.typeKey(XCUIKeyboardKey.escape.rawValue, modifierFlags: [])
        XCTAssertTrue(search.disappears(timeout: 5))
        XCTAssertTrue(app.buttons["applications.detail.done"].exists)
        XCTAssertTrue(app.buttons["Review Related Data"].exists)
    }
}

/// Pins the App Store Applications product surface to the read-only inventory
/// and truthful update-owner handoff contract. The deterministic fixture never
/// invents Mac App Store update availability from receipt ownership.
final class ApplicationsWorkspaceUITests: EmeraldCoreUITestsBase {

    override var additionalLaunchArguments: [String] {
        var arguments = [
            "-AppleLanguages", "(en)",
            "-AppleLocale", "en_US",
            "-uiTestApplicationsFixture", "YES",
            "-uiTestFixtureFolders", "YES", // Isolated in-memory grants; never reconcile real bookmarks.
        ]
        if name.contains("OwnerObservations") {
            arguments += ["-uiTestOwnerObservationsFixture", "YES"]
        }
        if name.contains("Light") {
            arguments += ["-uiTestProductShellWindow", "YES", "-appearanceMode", "Light"]
        } else if name.contains("Minimum") {
            arguments += ["-uiTestMinimumProductShellWindow", "YES", "-appearanceMode", "Dark"]
        } else {
            arguments += ["-uiTestProductShellWindow", "YES", "-appearanceMode", "Dark"]
        }
        return arguments
    }

    func testOwnerObservationsReadOnlyMinimum() {
        assertOwnerObservationsReadOnly()
    }

    func testOwnerObservationsReadOnlyLight() {
        assertOwnerObservationsReadOnly()
    }

    func testOwnerObservationsHistoricalDetailMinimum() {
        _ = waitForMainWindow()
        app.buttons["sidebar.tool.uninstaller"].click()
        let tab = app.buttons["applications.workspace.tab.observations"]
        XCTAssertTrue(tab.appears(timeout: 10))
        tab.click()
        let entry = app.buttons["applications.historical.open.owner-fixture-a"]
        XCTAssertTrue(entry.appears(timeout: 5))
        entry.click()
        let sheet = app.descendants(matching: .any)["applications.historical.detail"]
        XCTAssertTrue(sheet.appears(timeout: 5))
        XCTAssertTrue(app.staticTexts["Previously observed app"].exists)
        // The Library is saved (fixture): the scan asks for no folder.
        XCTAssertTrue(app.buttons["Scan Related Files"].isHittable)
        XCTAssertFalse(app.buttons["Choose Folder & Scan"].exists)
        XCTAssertFalse(app.buttons["Allow Library Folder"].exists)
        XCTAssertFalse(app.buttons["Move to Trash"].exists)
        XCTAssertFalse(app.buttons["Reveal in Finder"].exists)
        XCTAssertFalse(app.debugDescription.contains("/Users/"))
        let capture = XCTAttachment(screenshot: app.screenshot())
        capture.name = "historical-related-data-no-picker-minimum"
        capture.lifetime = .keepAlways
        add(capture)
        app.buttons["applications.detail.done"].click()
        XCTAssertTrue(sheet.disappears(timeout: 5))
        XCTAssertTrue(entry.exists)
    }

    private func assertOwnerObservationsReadOnly() {
        _ = waitForMainWindow()
        app.buttons["sidebar.tool.uninstaller"].click()
        let tab = app.buttons["applications.workspace.tab.observations"]
        XCTAssertTrue(tab.appears(timeout: 10))
        tab.click()
        let list = app.descendants(matching: .any)["applications.observations.list"]
        XCTAssertTrue(list.appears(timeout: 5))
        for id in ["owner-fixture-a", "owner-fixture-b"] {
            let row = app.descendants(matching: .any)["applications.observations.row.\(id)"]
            XCTAssertTrue(row.exists)
            XCTAssertTrue(row.isHittable, "Both observations must be readable at the minimum window")
        }
        let text = app.debugDescription
        XCTAssertTrue(list.staticTexts["Restored record; the app here now may be a different copy"].exists)
        XCTAssertTrue(list.staticTexts["Not found in the checked locations; it may be installed elsewhere"].exists)
        XCTAssertTrue(app.staticTexts["2 observations"].exists)
        XCTAssertEqual(list.buttons.count, 2, "Historical review entry points do not grant access or mutate files")
        XCTAssertEqual(list.checkBoxes.count, 0)
        XCTAssertFalse(app.buttons["Move to Trash"].exists)
        XCTAssertFalse(app.buttons["Scan Related Files"].exists)
        XCTAssertFalse(app.descendants(matching: .any)["open-panel"].exists)
        XCTAssertFalse(text.contains("/Users/"))
        let capture = XCTAttachment(screenshot: app.screenshot())
        capture.name = name
        capture.lifetime = .keepAlways
        add(capture)
        app.buttons["applications.workspace.tab.inventory"].click()
        app.buttons["applications.inventory.layout.list"].click()
        XCTAssertTrue(app.descendants(matching: .any)["applications.inventory.row.fixture-pixelmator"].appears(timeout: 5))
        XCTAssertFalse(list.exists)
    }

    func testInventoryRowRightClickKeepsDetailsAfterFocus() {
        _ = waitForMainWindow()
        let applicationsArea = app.descendants(matching: .any)["sidebar.tool.uninstaller"]
        XCTAssertTrue(applicationsArea.appears(timeout: 10))
        applicationsArea.click()
        app.buttons["applications.inventory.layout.list"].click()

        let row = app.descendants(matching: .any)["applications.inventory.row.fixture-pixelmator"]
        XCTAssertTrue(row.appears(timeout: 10))
        // Menu items expose their name as the AX title, not the label.
        let showDetails = app.menuItems.matching(
            NSPredicate(format: "title BEGINSWITH %@", "Show Details")
        ).firstMatch

        row.rightClick()
        XCTAssertTrue(showDetails.appears(timeout: 3), "The row must expose its parent Details action")
        app.typeKey(XCUIKeyboardKey.escape.rawValue, modifierFlags: [])

        row.click()
        row.rightClick()
        XCTAssertTrue(showDetails.appears(timeout: 3), "Focus must not replace the Details menu")
    }

    func testVisibleDetailsEntryAndKeyboardDismissalMinimum() {
        assertVisibleDetailsEntryAndKeyboardDismissal()
    }

    func testVisibleDetailsEntryAndKeyboardDismissalLight() {
        assertVisibleDetailsEntryAndKeyboardDismissal()
    }

    private func assertVisibleDetailsEntryAndKeyboardDismissal() {
        _ = waitForMainWindow()
        let applications = app.descendants(matching: .any)["sidebar.tool.uninstaller"]
        XCTAssertTrue(applications.appears(timeout: 10))
        applications.click()
        app.buttons["applications.inventory.layout.list"].click()
        let details = app.buttons["applications.inventory.details.fixture-pixelmator"]
        XCTAssertTrue(details.appears(timeout: 10))
        XCTAssertTrue(details.isHittable, "Details must not require a hidden double-click or context menu")
        details.click()
        let done = app.buttons["applications.detail.done"]
        XCTAssertTrue(done.appears(timeout: 5))
        XCTAssertTrue(done.isHittable)
        XCTAssertTrue(app.staticTexts["Related data"].exists)
        XCTAssertFalse(app.staticTexts["Related data (read-only)"].exists)
        let image = XCTAttachment(screenshot: app.screenshot())
        image.name = name
        image.lifetime = .keepAlways
        add(image)

        // Keyboard dismissal regression. Exact initial focus is separately
        // observed through the authorized native AX verifier, not this runner.
        app.typeKey(XCUIKeyboardKey.space.rawValue, modifierFlags: [])
        XCTAssertTrue(done.disappears(timeout: 5))
        details.click()
        XCTAssertTrue(done.appears(timeout: 5))
        app.typeKey(XCUIKeyboardKey.escape.rawValue, modifierFlags: [])
        XCTAssertTrue(done.disappears(timeout: 5))
    }

    func testInventoryAndOfficialUpdatesStayTruthfulAt1280x800() {
        let mainWindow = waitForMainWindow()
        if mainWindow.elementType == .window {
            XCTAssertGreaterThanOrEqual(mainWindow.frame.width, 1_270)
            XCTAssertGreaterThanOrEqual(mainWindow.frame.height, 790)
        }
        let productSidebar = app.descendants(matching: .any)["product.sidebar"]
        XCTAssertTrue(productSidebar.appears(timeout: 10))
        XCTAssertGreaterThanOrEqual(
            productSidebar.frame.width,
            215,
            "Product-area names must not be compressed into ellipses"
        )
        let applicationsArea = app.descendants(matching: .any)["sidebar.tool.uninstaller"]
        XCTAssertTrue(applicationsArea.appears(timeout: 10))
        applicationsArea.click()
        app.buttons["applications.inventory.layout.list"].click()

        XCTAssertTrue(
            app.descendants(matching: .any)["applications.inventory"]
                .appears(timeout: 10),
            "Applications navigation must reach the Inventory product surface"
        )
        XCTAssertFalse(
            app.staticTexts["Sort"].exists,
            "The segmented sort control must not render a wrapping field label"
        )
        XCTAssertTrue(app.descendants(matching: .any)["applications.workspace.overview"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["applications.workspace.capability"].exists)
        XCTAssertTrue(
            app.descendants(matching: .any)["applications.inventory.status.partial"].exists,
            "Incomplete usage metadata must remain visibly partial"
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["applications.inventory.row.fixture-pixelmator"].exists
        )
        XCTAssertTrue(
            app.buttons["applications.inventory.reveal.fixture-pixelmator"].exists,
            "App Store inventory must hand removal to Finder instead of claiming in-app uninstall"
        )
        XCTAssertTrue(
            app.descendants(matching: .any)["applications.inventory.row.fixture-vscode"]
                .label.contains("Running"),
            "A currently running application must be labeled in the inventory"
        )
        XCTAssertFalse(app.descendants(matching: .any)["applications.workspace.tab.uninstall"].exists)
        XCTAssertFalse(app.descendants(matching: .any)["applications.workspace.tab.extensions"].exists)

        attachWindowScreenshot(mainWindow, name: "applications-inventory-dark-1280x800")

        let pixelmatorRow = app.descendants(matching: .any)["applications.inventory.row.fixture-pixelmator"]
        pixelmatorRow.coordinate(withNormalizedOffset: CGVector(dx: 0.30, dy: 0.50)).click()
        XCTAssertTrue(
            app.descendants(matching: .any)["applications.related.sharedProtected.fixture-pixelmator"]
                .appears(timeout: 3),
            "Shared related data must be visible and explicitly protected"
        )
        attachWindowScreenshot(mainWindow, name: "applications-shared-related-data-protected-dark-1280x800")

        app.buttons["applications.inventory.reveal.fixture-pixelmator"].click()
        XCTAssertTrue(
            app.staticTexts["Opened Pixelmator Pro in Finder."].appears(timeout: 3),
            "Finder handoff success must be reported only after native dispatch"
        )

        let updatesTab = app.buttons["applications.workspace.tab.updates"]
        XCTAssertTrue(updatesTab.appears(timeout: 10))
        updatesTab.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["applications.updates"]
                .appears(timeout: 10)
        )
        XCTAssertFalse(
            app.buttons["applications.updates.open.fixture-pixelmator"].exists,
            "A receipt-backed fixture must not invent per-app update availability"
        )
        XCTAssertTrue(
            app.buttons["applications.updates.openAppStore"].exists,
            "Store-managed update checks must hand off to Apple's App Store"
        )
        XCTAssertTrue(
            app.staticTexts["No in-app update handoffs found"].exists,
            "The empty state must describe only the update sources Emerald actually checked"
        )
        XCTAssertFalse(
            app.staticTexts["You're up to date"].exists,
            "Unknown App Store availability must never be presented as fully up to date"
        )
        XCTAssertFalse(app.buttons.matching(NSPredicate(format: "label CONTAINS[c] %@", "Install")).firstMatch.exists)

        attachWindowScreenshot(mainWindow, name: "applications-updates-dark-1280x800")
    }

    func testIconGridSelectionSearchSortAndDetailsMinimum() {
        assertIconGridSelectionSearchSortAndDetails()
    }

    func testIconGridSelectionSearchSortAndDetailsLight() {
        assertIconGridSelectionSearchSortAndDetails()
    }

    private func assertIconGridSelectionSearchSortAndDetails() {
        let window = openInventory()
        let card = app.buttons["applications.inventory.card.fixture-pixelmator"]
        XCTAssertTrue(card.appears(timeout: 5))
        XCTAssertTrue(card.isHittable)
        XCTAssertEqual(card.value as? String, "0")
        attachWindowScreenshot(window, name: "\(name)-grid-zero-selection")

        card.click()
        let done = app.buttons["applications.detail.done"]
        XCTAssertTrue(done.appears(timeout: 5), "One ordinary click opens the exact app details")
        XCTAssertTrue(app.staticTexts["com.pixelmatorteam.pixelmator.x"].firstMatch.exists)
        done.click()
        XCTAssertTrue(done.disappears(timeout: 5))

        app.buttons["applications.inventory.selectionMode"].click()
        card.click()
        XCTAssertEqual(card.value as? String, "1")
        let search = app.textFields["applications.inventory.search"]
        search.click()
        // typeText maps characters through the current input source; one without
        // Latin letters on its base layer (e.g. Korean 2-Set) turns them into
        // ⌘-shortcuts such as ⌘M, which minimizes the window mid-test.
        let inputSource = TISCopyCurrentKeyboardInputSource().takeRetainedValue()
        let asciiCapable = TISGetInputSourceProperty(inputSource, kTISPropertyInputSourceIsASCIICapable)
            .map { CFBooleanGetValue(Unmanaged<CFBoolean>.fromOpaque($0).takeUnretainedValue()) } ?? false
        XCTAssertTrue(asciiCapable, "UI typing needs an ASCII-capable input source (for example ABC or U.S.)")
        search.typeText("Pixelmator")
        // Check the received text itself, so an altered query (for example a key
        // auto-repeat under a short InitialKeyRepeat) is not misread as a lost card.
        XCTAssertEqual(search.value as? String, "Pixelmator", "The search field must contain exactly the typed query")
        let sort = app.popUpButtons["applications.inventory.sort"]
        sort.click()
        // SortOrder.allCases order is Size ↓, Size ↑, Name A–Z, Name Z–A; the index avoids
        // matching a translated title, and the popup must then report that exact choice.
        let nameDescending = sort.menuItems.element(boundBy: 3)
        XCTAssertTrue(nameDescending.appears(timeout: 5))
        let chosenTitle = nameDescending.title
        nameDescending.click()
        XCTAssertEqual(sort.value as? String, chosenTitle)
        XCTAssertEqual(card.value as? String, "1", "Search/sort preserves the opaque app identity")
        app.buttons["applications.inventory.layout.list"].click()
        XCTAssertTrue(app.descendants(matching: .any)["applications.inventory.row.fixture-pixelmator"].exists)
        app.buttons["applications.inventory.layout.grid"].click()
        XCTAssertEqual(card.value as? String, "1", "Changing layout must not reinterpret selection by row index")
        attachWindowScreenshot(window, name: "\(name)-filtered-selected")
        search.click()
        search.typeKey("a", modifierFlags: .command)
        search.typeKey(XCUIKeyboardKey.delete.rawValue, modifierFlags: [])
        XCTAssertEqual(app.buttons["applications.inventory.card.fixture-vscode"].value as? String, "0")
        card.click()
        XCTAssertEqual(card.value as? String, "0")
        XCTAssertFalse(app.buttons["Move to Trash"].exists)
        XCTAssertFalse(app.buttons["Delete"].exists)
        XCTAssertFalse(app.dialogs.firstMatch.exists, "No folder picker is needed for inventory review")
    }

    func testInventoryLightAt1280x800() {
        let mainWindow = openInventory()
        XCTAssertTrue(app.descendants(matching: .any)["applications.inventory.status.partial"].exists)
        attachWindowScreenshot(mainWindow, name: "applications-inventory-light-1280x800")
    }

    func testInventoryMinimumDarkAt1100x720() {
        let mainWindow = openInventory()
        if mainWindow.elementType == .window {
            XCTAssertLessThanOrEqual(mainWindow.frame.width, 1120)
            XCTAssertLessThanOrEqual(mainWindow.frame.height, 760)
        }
        XCTAssertTrue(app.descendants(matching: .any)["applications.inventory.status.partial"].exists)
        attachWindowScreenshot(mainWindow, name: "applications-inventory-dark-1100x720")
    }

    private func openInventory() -> XCUIElement {
        let mainWindow = waitForMainWindow()
        let applicationsArea = app.descendants(matching: .any)["sidebar.tool.uninstaller"]
        XCTAssertTrue(applicationsArea.appears(timeout: 10))
        applicationsArea.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["applications.inventory"]
                .appears(timeout: 10)
        )
        return mainWindow
    }

    private func attachWindowScreenshot(_ mainWindow: XCUIElement, name: String) {
        let screenshot = mainWindow.elementType == .window
            ? mainWindow.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

/// Exercises the shipping Applications stack against this Mac's actual
/// `/Applications` inventory. Unlike `ApplicationsWorkspaceUITests`, this
/// class injects no inventory, Finder, or updater fixture: Rust creates the
/// opaque inventory IDs, AppKit reveals the validated bundle in Finder, and
/// the fixed App Store handoff opens Apple's application. The journey is
/// read-only and must keep the reviewed row after both handoffs.
final class ApplicationsRealIntegrationUITests: EmeraldCoreUITestsBase {
    override var usesRealSystem: Bool { true }


    override var additionalLaunchArguments: [String] {
        [
            "-AppleLanguages", "(en)",
            "-AppleLocale", "en_US",
            "-uiTestProductShellWindow", "YES",
            "-appearanceMode", "Dark",
        ]
    }

    func testLiveInventoryIconScreenshot() {
        _ = waitForMainWindow(timeout: 30)
        let applicationsArea = app.descendants(matching: .any)["sidebar.tool.uninstaller"]
        XCTAssertTrue(applicationsArea.appears(timeout: 10))
        applicationsArea.click()

        // The default inventory layout is the icon grid, so live icons render on cards.
        let xcodeRow = app.descendants(matching: .any).matching(
            NSPredicate(
                format: "identifier BEGINSWITH %@ AND label BEGINSWITH[c] %@",
                "applications.inventory.card.",
                "Xcode,"
            )
        ).firstMatch
        XCTAssertTrue(xcodeRow.appears(timeout: 120))

        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = "u3-slice1-live-applications-icons"
        attachment.lifetime = .keepAlways
        add(attachment)

        // The icon-grid inventory is exposed as a group, not a scroll view.
        let inventory = app.descendants(matching: .any)["applications.inventory"]
        XCTAssertTrue(inventory.exists)
        inventory.swipeUp()
        inventory.swipeDown()
        XCTAssertTrue(xcodeRow.appears(timeout: 10))

        let reusedRows = XCTAttachment(screenshot: app.screenshot())
        reusedRows.name = "u3-slice1-icons-after-scroll"
        reusedRows.lifetime = .keepAlways
        add(reusedRows)
    }

    func testRealInventoryFinderAndAppStoreHandoffsStayReadOnly() {
        _ = waitForMainWindow(timeout: 30)

        let applicationsArea = app.descendants(matching: .any)["sidebar.tool.uninstaller"]
        XCTAssertTrue(applicationsArea.appears(timeout: 10))
        applicationsArea.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["applications.inventory"]
                .appears(timeout: 10)
        )
        // Reveal actions live on list rows; the default layout is the icon grid.
        let listLayout = app.buttons["applications.inventory.layout.list"]
        XCTAssertTrue(listLayout.appears(timeout: 10))
        listLayout.click()

        // Xcode is a receipt-backed application installed in /Applications on
        // this verification Mac. Find it by user-visible identity, then carry
        // only the opaque ID emitted by the real Rust inventory into actions.
        let xcodeRow = app.descendants(matching: .any).matching(
            NSPredicate(
                format: "identifier BEGINSWITH %@ AND label BEGINSWITH[c] %@",
                "applications.inventory.row.",
                "Xcode,"
            )
        ).firstMatch
        XCTAssertTrue(
            xcodeRow.appears(timeout: 120),
            "The real Rust inventory must render the installed Xcode bundle"
        )
        let inventoryID = String(
            xcodeRow.identifier.dropFirst("applications.inventory.row.".count)
        )
        XCTAssertFalse(inventoryID.isEmpty)

        let revealButton = app.buttons["applications.inventory.reveal.\(inventoryID)"]
        XCTAssertTrue(revealButton.appears(timeout: 10))
        let finder = XCUIApplication(bundleIdentifier: "com.apple.finder")
        // A Finder window left open covers later tests' controls; close only
        // the window this handoff opened, never Finder itself.
        let revealedWindow = finder.windows["Applications"]
        if !revealedWindow.exists {
            addTeardownBlock {
                guard revealedWindow.exists else { return }
                finder.activate()
                revealedWindow.buttons[XCUIIdentifierCloseWindow].click()
            }
        }
        revealButton.click()

        XCTAssertTrue(
            finder.windows["Applications"].appears(timeout: 15),
            "The real Finder handoff must open the Applications directory"
        )
        let selectedXcode = finder.images["Xcode"]
        XCTAssertTrue(
            selectedXcode.appears(timeout: 10),
            "Finder must expose the exact Xcode bundle item"
        )
        XCTAssertTrue(
            selectedXcode.isSelected,
            "Finder must select the exact Xcode bundle, not just open its directory"
        )

        app.activate()
        XCTAssertTrue(
            app.descendants(matching: .any)[xcodeRow.identifier]
                .appears(timeout: 10),
            "A Finder handoff must not remove or mutate the inventory row"
        )

        let updatesTab = app.buttons["applications.workspace.tab.updates"]
        XCTAssertTrue(updatesTab.appears(timeout: 10))
        updatesTab.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["applications.updates"]
                .appears(timeout: 10)
        )

        let appStoreButton = app.buttons["applications.updates.openAppStore"]
        XCTAssertTrue(
            appStoreButton.appears(timeout: 10),
            "The product must expose Apple's official App Store handoff without claiming a per-app update"
        )
        let appStore = XCUIApplication(bundleIdentifier: "com.apple.AppStore")
        // An App Store left running keeps re-activating itself and steals focus
        // from later UI tests; quit it only when this handoff launched it.
        if appStore.state == .notRunning {
            addTeardownBlock { appStore.terminate() }
        }
        appStoreButton.click()

        let foreground = NSPredicate(
            format: "state == %d",
            XCUIApplication.State.runningForeground.rawValue
        )
        XCTAssertEqual(
            XCTWaiter().wait(
                for: [XCTNSPredicateExpectation(predicate: foreground, object: appStore)],
                timeout: 15
            ),
            .completed,
            "The handoff must foreground Apple's App Store rather than run an installer"
        )

        app.activate()
        XCTAssertTrue(
            app.buttons["applications.updates.openAppStore"]
                .appears(timeout: 10),
            "Handoff is not update completion; the official handoff must remain available"
        )
        XCTAssertFalse(
            app.staticTexts.matching(
                NSPredicate(format: "label CONTAINS[c] %@", "updated successfully")
            ).firstMatch.exists,
            "The App Store handoff must never be presented as an installed update"
        )
    }
}

/// Verifies the App Store Performance workspace at the product window size.
/// The fixture is observation-only and never opens System Settings or invokes
/// process control, privileged maintenance, or the user's live system monitor.
final class PerformanceWorkspaceUITests: EmeraldCoreUITestsBase {

    override var additionalLaunchArguments: [String] {
        [
            "-AppleLanguages", "(en)",
            "-AppleLocale", "en_US",
            "-uiTestProductShellWindow", "YES",
            "-uiTestPerformanceFixture", "YES",
            "-appearanceMode", "Dark",
        ]
    }

    func testOverviewConsumersAndLoginItemsStayObservationOnlyAt1280x800() {
        let mainWindow = waitForMainWindow()
        let performanceArea = app.descendants(matching: .any)["sidebar.tool.startupItems"]
        XCTAssertTrue(performanceArea.appears(timeout: 10))
        performanceArea.click()

        XCTAssertTrue(
            app.descendants(matching: .any)["performance.overview"]
                .appears(timeout: 10)
        )
        XCTAssertTrue(app.descendants(matching: .any)["performance.metric.cpu"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["performance.metric.memory"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["performance.metric.swap"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["performance.pressure.unavailable"].exists)
        assertForbiddenMutationButtonsAreAbsent()
        attachWindowScreenshot(mainWindow, name: "performance-overview-dark-1280x800")

        let consumersTab = app.buttons["performance.tab.consumers"]
        XCTAssertTrue(consumersTab.appears(timeout: 10))
        consumersTab.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["performance.consumers"]
                .appears(timeout: 10)
        )
        XCTAssertTrue(app.descendants(matching: .any)["performance.consumer.cpu.812"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["performance.consumer.memory.812"].exists)
        assertForbiddenMutationButtonsAreAbsent()
        attachWindowScreenshot(mainWindow, name: "performance-consumers-dark-1280x800")

        let loginItemsTab = app.buttons["performance.tab.loginItems"]
        XCTAssertTrue(loginItemsTab.appears(timeout: 10))
        loginItemsTab.click()
        XCTAssertTrue(
            app.descendants(matching: .any)["performance.loginItems"]
                .appears(timeout: 10)
        )
        XCTAssertTrue(
            app.buttons["performance.loginItems.openSettings"].exists,
            "Login-item changes must be handed to the macOS-owned settings surface"
        )
        assertForbiddenMutationButtonsAreAbsent()
        attachWindowScreenshot(mainWindow, name: "performance-login-items-dark-1280x800")
    }

    private func assertForbiddenMutationButtonsAreAbsent() {
        for title in ["Free Up RAM", "Flush DNS", "Quit", "Terminate", "Kill"] {
            XCTAssertFalse(
                app.buttons.matching(NSPredicate(format: "label CONTAINS[c] %@", title)).firstMatch.exists,
                "App Store Performance must not expose a \(title) mutation"
            )
        }
    }

    private func attachWindowScreenshot(_ mainWindow: XCUIElement, name: String) {
        let screenshot = mainWindow.elementType == .window
            ? mainWindow.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

/// Verifies the consent-driven App Store Menu Bar surface against a
/// deterministic read-only fixture. The launch arguments opt in only inside
/// this DEBUG process and never register login/background persistence.
final class MenuBarWorkspaceUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        [
            "-AppleLanguages", "(en)",
            "-AppleLocale", "en_US",
            "-uiTestProductShellWindow", "YES",
            "-uiTestMenuBarPopover", "YES",
            "-showMenuBarIcon", "YES",
            "-appearanceMode", "Dark",
        ]
    }

    /// The popover: free space, what the last checks found (or that nothing was checked), Quick
    /// Clean (it opens the Overview and scans; nothing is cleaned without the Overview's one
    /// confirmation) and a way into the app. No Trash action and no Smart Care route.
    func testConsentDrivenReadOnlyMonitorAt1280x800() {
        _ = waitForMainWindow()
        let statusItem = app.statusItems["Emerald Core"]
        XCTAssertTrue(statusItem.appears(timeout: 10), "The menu bar status item is shown")
        statusItem.click()
        let workspace = app.descendants(matching: .any)["menubar.workspace"]
        XCTAssertTrue(workspace.appears(timeout: 10), "Clicking the item opens the popover")
        XCTAssertTrue(workspace.descendants(matching: .any)["menubar.disk"].exists)
        XCTAssertEqual(workspace.descendants(matching: .any)["menubar.cleanable"].value as? String, "Not checked yet")
        let open = workspace.buttons["menubar.openMain"]
        XCTAssertEqual(open.label, "Open Emerald Core")
        // Never clicked here: without a saved Library it would open the real folder panel.
        XCTAssertEqual(workspace.buttons["menubar.quickClean"].label, "Scan Everything")
        XCTAssertEqual(workspace.buttons.count, 2, "Scan Everything and the way into the app")
        for forbidden in ["Trash", "Delete", "Free Up", "Smart Care", "Quit", "Kill"] {
            XCTAssertFalse(
                workspace.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS[c] %@", forbidden))
                    .firstMatch.exists,
                "Menu Bar must not expose \(forbidden)"
            )
        }
        let attachment = XCTAttachment(screenshot: workspace.screenshot())
        attachment.name = "menu-bar-popover-dark"
        attachment.lifetime = .keepAlways
        add(attachment)

        open.click()
        XCTAssertTrue(app.descendants(matching: .any)["workspace.area.overview"].appears(timeout: 10),
                      "Open Emerald Core shows the Overview")
    }
}

/// Hitches while scrolling a thousand Large Files rows and three hundred duplicate groups.
/// Fixture rows only: no file behind them and no folder access, so nothing can change.
final class ListScrollPerformanceUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        [
            "-uiTestTask4Fixture", "YES",
            "-uiTestDuplicatesFixtureDelayMs", "1",
            "-uiTestDuplicatesFixtureGroups", "300",
            "-uiTestProductShellWindow", "YES",
            // StorageFixtureMode accepts its pair only at the end of argv.
            "-uiTestStorageFixture", "largeFiles",
        ]
    }

    func testLargeFilesThousandRowScroll() throws {
        waitForMainWindow()
        let started = Date()
        openFilesTool("largeOldFiles")
        let row = app.descendants(matching: .any)["largeOldFiles.row"].firstMatch
        XCTAssertTrue(row.appears(timeout: 60))
        let firstRow = Int(Date().timeIntervalSince(started) * 1_000)
        print("PERF largeFiles firstRow=\(firstRow)ms")
        // A List measured all 1,000 rows first (6.3 s here); the lazy stack shows them in about 3.6 s.
        XCTAssertLessThan(firstRow, 5_000, "the first rows must not wait for every row to be measured")
        try measureScrolling()
    }

    func testDuplicatesThreeHundredGroupScroll() throws {
        waitForMainWindow()
        openFilesTool("duplicates")
        requireDebugFixtureReady(identifier: "task4-duplicates-fixture-ready")
        let started = Date()
        app.buttons["scan.primary"].click()
        XCTAssertTrue(app.descendants(matching: .any)["duplicates.results.list"].appears(timeout: 60))
        print("PERF duplicates firstGroups=\(Int(Date().timeIntervalSince(started) * 1_000))ms")
        try measureScrolling()
    }

    private func openFilesTool(_ tool: String) {
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        let control = app.descendants(matching: .any)["sidebar.tool.\(tool)"]
        XCTAssertTrue(control.appears(timeout: 10))
        control.click()
    }

    private func measureScrolling() throws {
        guard #available(macOS 26.0, *) else { throw XCTSkip("XCTHitchMetric needs macOS 26") }
        // A wheel event goes to the view under the pointer: the lower middle of the results.
        let point = app.windows.firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.6, dy: 0.75))
        point.hover()
        let options = XCTMeasureOptions()
        options.invocationOptions = [.manuallyStop]
        options.iterationCount = 5
        measure(metrics: [XCTHitchMetric(application: app), XCTOSSignpostMetric.scrollingAndDecelerationMetric],
                options: options) {
            for _ in 0..<10 { point.scroll(byDeltaX: 0, deltaY: -500) }
            stopMeasuring()
            for _ in 0..<10 { point.scroll(byDeltaX: 0, deltaY: 500) }
        }
    }
}

/// Every screen at the minimum window, kept as attachments for review, and the keyboard paths
/// a user without a mouse takes. Fixture data only: no folder access, nothing can change.
final class ScreenTourUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        [
            "-uiTestFixtureFolders",
            "-uiTestTask4Fixture", "YES",
            "-uiTestDuplicatesFixtureDelayMs", "1",
            "-uiTestDuplicatesFixtureGroups", "40",
            "-uiTestMalwareFixture", "YES",
            "-uiTestSimilarImagesFixture", "YES",
            "-uiTestApplicationsFixture", "YES",
            "-uiTestPerformanceFixture", "YES",
            "-uiTestMinimumProductShellWindow", "YES",
            "-appearanceMode", name.contains("Light") ? "Light" : "Dark",
            // StorageFixtureMode accepts its pair only at the end of argv.
            "-uiTestStorageFixture", "largeFiles",
        ]
    }

    private let tools: [(area: String, tools: [String])] = [
        ("overview", []),
        ("cleanup", ["systemJunk", "devJunk", "brokenPreferences"]),
        ("protection", []), ("performance", []), ("applications", []),
        ("files", ["spaceLens", "largeOldFiles", "duplicates", "similarImages", "downloadsCleanup"]),
    ]

    func testEveryScreenLight() { tour() }
    func testEveryScreenDark() { tour() }

    func testKeyboardOnlyPathsDark() {
        let window = waitForMainWindow()
        // Focus starts on the sidebar's selected row: Down opens the next one (System Junk) at once.
        XCTAssertTrue(app.descendants(matching: .any)["workspace.area.overview"].appears(timeout: 5))
        app.typeKey(.downArrow, modifierFlags: [])
        XCTAssertTrue(app.descendants(matching: .any)["workspace.area.cleanup"].appears(timeout: 5),
                      "Down right after launch must move to System Junk")
        // ⌘1 … ⌘9 open the first nine sidebar rows.
        var titles: [String] = []
        let rows = ["sidebar.area.overview"] + Self.sidebarTools.prefix(8).map { "sidebar.tool.\($0)" }
        for (index, row) in rows.enumerated() {
            app.typeKey(String(index + 1), modifierFlags: .command)
            let selected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "selected == true"),
                                                     object: app.descendants(matching: .any)[row])
            XCTAssertEqual(XCTWaiter().wait(for: [selected], timeout: 5), .completed, "⌘\(index + 1)")
            titles.append(window.title)
        }
        print("KEYBOARD titles=\(titles)")
        XCTAssertEqual(Set(titles).count, 9, "Each of ⌘1–⌘9 opens its own tool and window title: \(titles)")

        pressCommandY()
        let history = app.buttons["history.done"]
        XCTAssertTrue(history.appears(timeout: 5), "⌘Y opens Cleanup History")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(history.disappears(timeout: 5), "Escape closes Cleanup History")

        // Review and back: Escape cancels and Return never confirms.
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        app.descendants(matching: .any)["sidebar.tool.largeOldFiles"].click()
        let checkbox = app.checkBoxes["largeOldFiles.selection"].firstMatch
        XCTAssertTrue(checkbox.appears(timeout: 30))
        checkbox.click()
        // Reach Review with Tab alone, open it with Space, and come back with Escape.
        let reviewFocused = app.buttons.matching(
            NSPredicate(format: "identifier == 'largeOldFiles.review' AND hasKeyboardFocus == true"))
        var tabs = 0
        while reviewFocused.count == 0, tabs < 80 {
            app.typeKey(.tab, modifierFlags: [])
            tabs += 1
        }
        print("KEYBOARD tabsToReview=\(tabs)")
        XCTAssertEqual(reviewFocused.count, 1, "Tab reaches Review")
        app.typeKey(" ", modifierFlags: [])
        let sheet = app.descendants(matching: .any)["systemJunk.confirm.sheet"]
        // Known XCUITest-only failure (stage41, 2026-11-23). Under XCUITest an unnamed Tab stop sits
        // between Scan Again and Review (25 Tabs, 24 otherwise), and Space on the focused Review never
        // calls its action: the event arrives as key 49 with no modifiers at the same first responder,
        // and a click opens the review. Outside XCUITest, in the same Debug build, Tab reaches Review in
        // 24 and Space opens the review every time: events posted to the HID tap or to the process,
        // 0/30/100 ms between key down and up, this class's launch arguments, a full accessibility walk
        // after each Tab. Not the result bar's ViewThatFits (removing it changes nothing). Review is
        // EmeraldButton (.plain + .focusable()) since stage39; stage34's .borderedProminent Review passed.
        // Strict: once Space works here this reports an unmatched expected failure; then drop the block.
        XCTExpectFailure("XCUITest's Space does not press the focused Review; real key events do") {
            XCTAssertTrue(sheet.appears(timeout: 10), "Space opens the review")
        }
        // The click opens it so Return and Escape are still checked.
        if !sheet.exists { app.buttons["largeOldFiles.review"].click() }
        XCTAssertTrue(sheet.appears(timeout: 10))
        attach(window, "keyboard-review-sheet")
        app.typeKey(.return, modifierFlags: [])
        XCTAssertTrue(sheet.exists, "Return must not run the destructive action")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(sheet.disappears(timeout: 5), "Escape cancels the review")
        XCTAssertEqual(checkbox.value as? Int, 1, "Cancel keeps the selection")
        XCTAssertEqual(reviewFocused.count, 1, "Focus returns to Review after Escape")
    }

    private func tour() {
        let window = waitForMainWindow()
        let appearance = name.contains("Light") ? "light" : "dark"
        for (area, areaTools) in tools {
            sidebarRow(forArea: area).click()
            XCTAssertTrue(app.descendants(matching: .any)["workspace.area.\(area)"].appears(timeout: 10))
            if areaTools.isEmpty {
                settle()
                attach(window, "\(appearance)-\(area)")
            }
            for tool in areaTools {
                let control = app.descendants(matching: .any)["sidebar.tool.\(tool)"]
                guard control.appears(timeout: 5) else {
                    print("TOUR hidden tool \(tool)")
                    continue
                }
                control.click()
                settle()
                attach(window, "\(appearance)-\(area)-\(tool)")
                if tool == "largeOldFiles" {
                    XCTAssertTrue(app.descendants(matching: .any)["largeOldFiles.row"].firstMatch.appears(timeout: 30))
                    attach(window, "\(appearance)-files-largeOldFiles-loaded")
                }
                if tool == "duplicates" {
                    app.buttons["scan.primary"].click()
                    XCTAssertTrue(app.descendants(matching: .any)["duplicates.results.list"].appears(timeout: 30))
                    attach(window, "\(appearance)-files-duplicates-results")
                }
            }
        }
        pressCommandY()
        if app.buttons["history.done"].appears(timeout: 5) {
            attach(window, "\(appearance)-history")
        }
        app.typeKey(.escape, modifierFlags: [])
        app.typeKey(",", modifierFlags: .command)
        let settings = app.windows.element(boundBy: 0)
        settle()
        // No tab clicks: SwiftUI saves the Settings tab in the app's real preferences.
        attach(settings, "\(appearance)-settings")
    }

    private func settle() { _ = XCTWaiter().wait(for: [XCTestExpectation()], timeout: 0.8) }

    /// ⌘Y. XCUITest can only type characters, so under the Korean 2-Set input source this arrives
    /// as "ㅛ" and matches no shortcut; run with an ASCII input source (ABC/U.S.). A key-code event
    /// (CGEvent, key code 16) would not depend on it, but the runner may not post one without an
    /// Accessibility grant, and tests never change TCC or the input source.
    private func pressCommandY() {
        app.typeKey("y", modifierFlags: .command)
    }

    private func attach(_ window: XCUIElement, _ name: String) {
        let attachment = XCTAttachment(screenshot: window.elementType == .window ? window.screenshot() : app.windows.firstMatch.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}


/// Results, review and finished screens of System Junk, Dev Junk and Downloads in all seven
/// languages, Light and Dark. DEBUG fixtures only: the folder picker, reviews and cleanups are
/// synthetic, and no cleanup reaches Rust, a real folder or the Trash.
final class CleanupResultMatrixUITests: EmeraldCoreUITestsBase {
    private var locale: (language: String, region: String) {
        for (suffix, language, region) in [
            ("Korean", "ko", "ko_KR"), ("German", "de", "de_DE"), ("Spanish", "es", "es_ES"),
            ("French", "fr", "fr_FR"), ("Japanese", "ja", "ja_JP"), ("Chinese", "zh-Hans", "zh_CN"),
        ] where name.contains(suffix) { return (language, region) }
        return ("en", "en_US")
    }

    private var appearance: String { name.contains("Light") ? "Light" : "Dark" }

    override var additionalLaunchArguments: [String] {
        [
            "-AppleLanguages", "(\(locale.language))", "-AppleLocale", locale.region,
            "-uiTestSystemJunkFixture", "YES", "-uiTestCleanupFixtures",
            "-verificationLibrary", "/fixture/Library",
            "-uiTestProductShellWindow", "YES", "-appearanceMode", appearance,
            // The Downloads fixture accepts its pair only at the end of argv.
            "-uiTestFolderAccessMatrix", "CLEANUP_PARTIAL",
        ]
    }

    func testEnglishLight() { journey() }
    func testEnglishDark() { journey() }
    func testKoreanLight() { journey() }
    func testKoreanDark() { journey() }
    func testJapaneseLight() { journey() }
    func testJapaneseDark() { journey() }
    func testChineseLight() { journey() }
    func testChineseDark() { journey() }
    func testFrenchLight() { journey() }
    func testFrenchDark() { journey() }
    func testGermanLight() { journey() }
    func testGermanDark() { journey() }
    func testSpanishLight() { journey() }
    func testSpanishDark() { journey() }

    private func journey() {
        let window = waitForMainWindow()
        let tag = "\(locale.language)-\(appearance.lowercased())"

        open("cleanup", "systemJunk")
        let primary = app.buttons["scan.primary"]
        XCTAssertTrue(primary.appears(timeout: 10))
        let results = element("systemJunk.results")
        for _ in 0..<3 where !results.exists {
            primary.click()  // first the fixture Library, then the scan
            _ = results.appears(timeout: 3)
        }
        XCTAssertTrue(results.appears(timeout: 10))
        capture(window, "\(tag)-systemJunk-results")
        element("systemJunk.groupBy").radioButtons.element(boundBy: 1).click()
        let logs = app.checkBoxes["systemJunk.category.userLog.selection"]
        XCTAssertTrue(logs.appears(timeout: 10))
        logs.click()
        review(window, clean: app.buttons["scan.clean"], name: "\(tag)-systemJunk")
        XCTAssertTrue(element("scan.completed").appears(timeout: 10))
        capture(window, "\(tag)-systemJunk-completed")

        for (tool, prefix) in [("devJunk", "devJunk")] {
            open("cleanup", tool)
            let scan = app.buttons["\(prefix).scan"]
            XCTAssertTrue(scan.appears(timeout: 10), tool)
            scan.click()
            XCTAssertTrue(element("\(prefix).results").appears(timeout: 10), tool)
            capture(window, "\(tag)-\(tool)-results")
            app.checkBoxes["\(prefix).selectAll"].click()
            review(window, clean: app.buttons["\(prefix).clean"], name: "\(tag)-\(tool)")
            XCTAssertTrue(element("cleanupResult.conclusion").appears(timeout: 10), tool)
            capture(window, "\(tag)-\(tool)-completed")
        }

        open("files", "downloadsCleanup")
        let selection = app.checkBoxes["downloads-fixture-selection"]
        XCTAssertTrue(selection.appears(timeout: 10))
        capture(window, "\(tag)-downloads-results")
        selection.click()
        review(window, clean: app.buttons["downloads-review-trash"], name: "\(tag)-downloads")
        XCTAssertTrue(element("downloads-cleanup-partial").appears(timeout: 10))
        capture(window, "\(tag)-downloads-completed")
    }

    /// Opens the frozen review, checks Return does nothing and Cancel is reachable, then confirms.
    private func review(_ window: XCUIElement, clean: XCUIElement, name: String) {
        XCTAssertTrue(clean.appears(timeout: 10), name)
        XCTAssertTrue(clean.isEnabled, name)
        clean.click()
        let execute = app.buttons["systemJunk.confirm.execute"]
        XCTAssertTrue(execute.appears(timeout: 10), name)
        XCTAssertTrue(app.buttons["systemJunk.confirm.cancel"].isHittable, name)
        app.typeKey(.return, modifierFlags: [])
        XCTAssertTrue(execute.exists, "\(name): Return must not confirm a move to Trash")
        capture(window, "\(name)-review")
        execute.click()
    }

    private func open(_ area: String, _ tool: String) {
        let control = element("sidebar.tool.\(tool)")
        XCTAssertTrue(control.appears(timeout: 10), tool)
        control.click()
    }

    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier]
    }

    private func capture(_ window: XCUIElement, _ name: String) {
        _ = XCTWaiter().wait(for: [XCTestExpectation()], timeout: 0.6)
        let attachment = XCTAttachment(screenshot: window.elementType == .window ? window.screenshot() : app.windows.firstMatch.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

/// Duplicates: the user picks which copy stays (Purge keeper flow), against the DEBUG fixture.
/// Files an app uses (Library copies, as the Rust scan marks them): shown, folded under their own
/// heading, never selectable and never part of Select All. The user's own copy behaves as before.
final class DuplicatesAppManagedUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        ["-uiTestTask4Fixture", "YES", "-uiTestDuplicatesFixtureDelayMs", "1", "-uiTestDuplicatesAppManaged", "YES",
         "-uiTestProductShellWindow", "YES", "-appearanceMode", "Dark"]
    }

    func testFilesAnAppUsesAreFoldedAndNeverSelectable() {
        waitForMainWindow()
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        app.descendants(matching: .any)["sidebar.tool.duplicates"].click()
        app.buttons["scan.primary"].click()
        let section = app.buttons["duplicates.appManaged.toggle"]
        XCTAssertTrue(section.appears(timeout: 30), "The app-managed groups have their own folded heading")
        XCTAssertFalse(app.descendants(matching: .any)["duplicates.keep.fixture-managed-Kontakt 7"].exists,
                       "Folded: nothing of those groups is on screen")

        app.checkBoxes["duplicates.selectAll"].click()
        let selection = app.descendants(matching: .any)["task4-duplicates-selection"]
        XCTAssertEqual(selection.label, "1", "Select All takes only the user's own extra copy")

        section.click()
        XCTAssertTrue(app.descendants(matching: .any)["duplicates.appManaged"].exists)
        XCTAssertFalse(app.buttons["duplicates.keep.fixture-managed-Kontakt 7"].exists, "No keep choice among app files")
        XCTAssertFalse(app.buttons["duplicates.keep.fixture-font-simulator"].exists)
        XCTAssertEqual(selection.label, "1", "Opening the section selects nothing")
        let shot = XCTAttachment(screenshot: app.windows.firstMatch.screenshot())
        shot.name = "duplicates-app-managed"; shot.lifetime = .keepAlways; add(shot)
    }
}

/// Saved folders named alike (the system /Library, the home Library twice, Documents): every menu
/// names them by place, never by an internal id; Downloads asks for the Downloads folder; the
/// sliders stop only on round values. Fixture folders only: no folder panel ever opens.
final class FolderLabelsAndSlidersUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        ["-uiTestFixtureFolders", "-uiTestFixtureFoldersNamesakes", "-uiTestProductShellWindow", "YES"]
    }

    private func open(_ tool: String) {
        waitForMainWindow()
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        app.descendants(matching: .any)["sidebar.tool.\(tool)"].click()
    }

    func testFolderMenusNameEachSavedFolderByPlaceNeverById() {
        open("duplicates")
        let menu = app.descendants(matching: .any)["duplicates.folderMenu"]
        XCTAssertTrue(menu.appears(timeout: 10))
        XCTAssertEqual(menu.value as? String, "Documents — ~/Documents", "Duplicates starts in the user's own folder")
        menu.click()
        let titles = app.menuItems.allElementsBoundByIndex.map(\.title)
        app.typeKey(.escape, modifierFlags: [])
        for expected in ["Documents — ~/Documents", "Library — ~/Library", "Library — /Library", "Library — ~/Library (2)"] {
            XCTAssertTrue(titles.contains(expected), "\(expected) in \(titles)")
        }
        XCTAssertFalse(titles.contains { $0.contains("(fixture") || $0.contains("fixture-") }, "no internal id: \(titles)")
    }

    func testDownloadsAsksForTheDownloadsFolderInsteadOfAnotherSavedFolder() {
        open("downloadsCleanup")
        let primary = app.buttons["scan.primary"]
        XCTAssertTrue(primary.appears(timeout: 10))
        // Never clicked here: it would open the real folder panel.
        XCTAssertEqual(primary.label, "Allow Downloads Folder")
        // One request: a folder menu and "Add Folder" beside it asked for the same thing again.
        XCTAssertFalse(app.popUpButtons["downloads.folderMenu"].exists)
        XCTAssertFalse(app.buttons["Add Folder"].exists)
    }

    func testSlidersStopOnlyOnRoundValues() {
        open("duplicates")
        let size = app.sliders["duplicates.minimumSize"]
        XCTAssertTrue(size.appears(timeout: 10))
        // The amount shown next to the slider is the one the scan uses.
        let shown = { (id: String) -> String in
            let text = self.app.staticTexts[id]
            return (text.value as? String).flatMap { $0.isEmpty ? nil : $0 } ?? text.label
        }
        var seen: [String] = []
        for position in [0.0, 1.0 / 6, 2.0 / 6, 3.0 / 6, 4.0 / 6, 5.0 / 6, 1.0] {
            size.adjust(toNormalizedSliderPosition: position)
            seen.append(shown("duplicates.minimumSize.value"))
        }
        XCTAssertEqual(seen, ["All sizes", "1 MB", "10 MB", "50 MB", "100 MB", "500 MB", "1 GB"])
        app.descendants(matching: .any)["sidebar.tool.downloadsCleanup"].click()
        let age = app.sliders["downloads.oldThreshold"]
        XCTAssertTrue(age.appears(timeout: 10))
        var days: [String] = []
        // A click on the track, as a user would; the knob lands on the nearest stop.
        for position in [0.01, 0.2, 0.4, 0.6, 0.8, 0.99] {
            age.coordinate(withNormalizedOffset: CGVector(dx: position, dy: 0.5)).click()
            days.append(shown("downloads.oldThreshold.value"))
        }
        XCTAssertEqual(days, ["7 days", "30 days", "60 days", "90 days", "180 days", "1 year"])
    }

    /// Dragging a slider, or the empty space around it, changes only the value; the window
    /// moves only by its title bar (the whole background used to drag the window).
    func testDraggingASliderOrTheSpaceAroundItNeverMovesTheWindow() {
        let window = waitForMainWindow()
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        for (tool, slider) in [("duplicates", "duplicates.minimumSize"),
                               ("downloadsCleanup", "downloads.oldThreshold"),
                               ("similarImages", "similarImages.threshold")] {
            app.descendants(matching: .any)["sidebar.tool.\(tool)"].click()
            let control = app.sliders[slider]
            XCTAssertTrue(control.appears(timeout: 10), slider)
            control.coordinate(withNormalizedOffset: CGVector(dx: 0.01, dy: 0.5)).click()
            let frame = window.frame
            let value = String(describing: control.value)

            control.coordinate(withNormalizedOffset: CGVector(dx: 0.01, dy: 0.5))
                .press(forDuration: 0.3, thenDragTo: control.coordinate(withNormalizedOffset: CGVector(dx: 0.99, dy: 0.5)))

            XCTAssertEqual(window.frame, frame, "dragging \(slider) moved the window")
            XCTAssertNotEqual(String(describing: control.value), value, "dragging \(slider) changed nothing")
            let below = control.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 3))
            below.press(forDuration: 0.3, thenDragTo: below.withOffset(CGVector(dx: 120, dy: 60)))
            XCTAssertEqual(window.frame, frame, "dragging the space near \(slider) moved the window")
        }
        // The title bar strip still moves it.
        let before = window.frame
        let titleBar = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0))
            .withOffset(CGVector(dx: 0, dy: 12))
        titleBar.press(forDuration: 0.3, thenDragTo: titleBar.withOffset(CGVector(dx: 80, dy: 40)))
        XCTAssertNotEqual(window.frame.origin, before.origin, "the title bar no longer moves the window")
    }
}

final class DuplicatesKeeperUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        ["-uiTestTask4Fixture", "YES", "-uiTestDuplicatesFixtureDelayMs", "1",
         "-uiTestProductShellWindow", "YES", "-appearanceMode", "Dark"]
    }

    func testChoosingAnotherCopyKeepsItAndOffersThePreviousKeeper() {
        let window = waitForMainWindow()
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        app.descendants(matching: .any)["sidebar.tool.duplicates"].click()
        app.buttons["scan.primary"].click()
        let keepCopy = app.buttons["duplicates.keep.fixture-opaque-removable"]
        XCTAssertTrue(keepCopy.appears(timeout: 30))
        XCTAssertFalse(app.buttons["duplicates.keep.fixture-opaque-keeper"].exists, "the kept copy has no keep button")

        keepCopy.click()

        let keepOriginal = app.buttons["duplicates.keep.fixture-opaque-keeper"]
        XCTAssertTrue(keepOriginal.appears(timeout: 10), "the previous keeper can be kept again")
        XCTAssertFalse(keepCopy.exists, "the chosen copy is now the kept one")
        let attachment = XCTAttachment(screenshot: window.screenshot())
        attachment.name = "duplicates-keeper-chosen"
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

/// V1 shows no hidden feature, no Smart Care and no internal status wording in any language: not in
/// the sidebar, a tool bar, the Overview or the menus, and the ⌘ keys run from ⌘1 with no gap.
final class V1VisibilityUITests: EmeraldCoreUITestsBase {
    private static let hiddenTools = ["mailAttachments", "trashBins", "cloudCleanup", "installers", "screenshots"]
    /// Each hidden tool's name and the old "waiting" label, as each language spelled them. Korean,
    /// Japanese and Chinese name Trash Bins with the same word as the Trash itself, which V1 shows;
    /// there the identifier checks alone cover that tool.
    private static let hiddenWords: [String: [String]] = [
        "en": ["Mail Attachments", "Trash Bins", "Cloud Cleanup", "Installers", "Screenshots", "Verification pending"],
        "ko": ["메일 첨부파일", "클라우드 정리", "설치 파일", "스크린샷", "확인 대기"],
        "ja": ["メール添付ファイル", "クラウドクリーニング", "インストーラー", "スクリーンショット", "確認待ち"],
        "zh-Hans": ["邮件附件", "云清洁", "安装程序", "截图", "待验证"],
        "fr": ["Pièces jointes du courrier", "Corbeilles", "Nettoyage cloud", "Installeurs", "Captures d'écran", "Vérification en attente"],
        "de": ["E-Mail-Anhänge", "Papierkörbe", "Cloud-Bereinigung", "Installer", "Screenshots", "Prüfung ausstehend"],
        "es": ["Archivos adjuntos de correo", "Papeleras", "Limpiar nube", "Instaladores", "Capturas de pantalla", "Verificación pendiente"],
    ]
    /// Internal status words that must never reach an English screen.
    private static let internalWords = ["pending", "deferred", "blocked", "not verified", "unverified", "shipping",
                                        "capabilit", "this build", "this edition", "not established"]

    override var additionalLaunchArguments: [String] {
        [
            "-AppleLanguages", "(\(configuration.language))", "-AppleLocale", configuration.locale,
            "-uiTestFixtureFolders", "-uiTestCleanupFixtures",
            "-uiTestProductShellWindow", "YES",
        ]
    }

    private var configuration: (language: String, locale: String) {
        if name.contains("Korean") { return ("ko", "ko_KR") }
        if name.contains("German") { return ("de", "de_DE") }
        if name.contains("Spanish") { return ("es", "es_ES") }
        if name.contains("French") { return ("fr", "fr_FR") }
        if name.contains("Japanese") { return ("ja", "ja_JP") }
        if name.contains("SimplifiedChinese") { return ("zh-Hans", "zh_CN") }
        return ("en", "en_US")
    }

    func testNoHiddenFeatureOrInternalWordingEnglish() { assertV1Surface() }
    func testNoHiddenFeatureOrInternalWordingKorean() { assertV1Surface() }
    func testNoHiddenFeatureOrInternalWordingJapanese() { assertV1Surface() }
    func testNoHiddenFeatureOrInternalWordingSimplifiedChinese() { assertV1Surface() }
    func testNoHiddenFeatureOrInternalWordingFrench() { assertV1Surface() }
    func testNoHiddenFeatureOrInternalWordingGerman() { assertV1Surface() }
    func testNoHiddenFeatureOrInternalWordingSpanish() { assertV1Surface() }

    /// One accessibility snapshot per screen: every label, title and value under the window.
    private func texts(_ element: XCUIElement) -> [String] {
        guard let snapshot = try? element.snapshot() else { return [] }
        var out: [String] = []
        func walk(_ node: XCUIElementSnapshot) {
            out += [node.label, node.title, (node.value as? String) ?? ""].filter { !$0.isEmpty }
            node.children.forEach(walk)
        }
        walk(snapshot)
        return out
    }

    private func assertV1Surface() {
        let window = waitForMainWindow()
        var seen: [String] = []
        // Every sidebar row: the first nine by ⌘1…⌘9, as a keyboard user reaches them, the rest by a
        // click; no hidden tool in the sidebar.
        let rows = ["sidebar.area.overview"] + Self.sidebarTools.map { "sidebar.tool.\($0)" }
        for (index, row) in rows.enumerated() {
            let control = app.descendants(matching: .any)[row]
            if index < 9 {
                app.typeKey(String(index + 1), modifierFlags: .command)
            } else {
                control.click()
            }
            XCTAssertTrue(control.appears(timeout: 10), row)
            let selected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "selected == true"), object: control)
            XCTAssertEqual(XCTWaiter().wait(for: [selected], timeout: 10), .completed, "\(row) opens by ⌘\(index + 1) or a click")
            for tool in Self.hiddenTools {
                XCTAssertFalse(app.descendants(matching: .any)["sidebar.tool.\(tool)"].exists, "\(tool) in the sidebar")
            }
            seen += texts(window)
        }
        // No route leads to Smart Care.
        XCTAssertFalse(app.descendants(matching: .any)["sidebar.area.smartCare"].exists)
        XCTAssertFalse(app.descendants(matching: .any)["workspace.area.smartCare"].exists)
        let menuTitles = app.menuBars.menuItems.allElementsBoundByIndex.map(\.title)
        seen += menuTitles

        let words = Self.hiddenWords[configuration.language] ?? []
        // A hidden tool would be a sidebar row or a menu item. Its name may still be a word on a
        // screen: Downloads Cleanup's "Installers" category is V1's own.
        let navigation = texts(app.descendants(matching: .any)["product.sidebar"]) + menuTitles
        for text in Set(navigation) {
            for word in words {
                // Whole names: "휴지통" is also part of "휴지통으로 이동" (Move to Trash), which stays.
                XCTAssertNotEqual(text, word, "Hidden feature in the sidebar or menus: \(text)")
            }
        }
        for text in Set(seen) {
            XCTAssertFalse(text.contains(words.last ?? "\u{0}"), "Waiting label on screen: \(text)")
            XCTAssertFalse(text.contains("Smart Care"), "Smart Care on screen: \(text)")
            if configuration.language == "en" {
                for word in Self.internalWords {
                    XCTAssertFalse(text.lowercased().contains(word), "Internal wording on screen: \(text)")
                }
            }
        }
        XCTAssertGreaterThan(seen.count, 100, "The screens were read")
    }
}

/// Every result bar has "Scan Again ▾"; its "Change Settings" goes back to the setup screen with
/// the last folder and settings kept, a second scan with a changed setting, then another tool and back.
final class NewScanUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        var arguments = ["-uiTestProductShellWindow", "YES", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
        if name.contains("Duplicates") {
            arguments += ["-uiTestTask4Fixture", "YES", "-uiTestDuplicatesFixtureDelayMs", "1"]
        } else if name.contains("SimilarImages") {
            arguments += ["-uiTestSimilarImagesFixture", "YES", "-uiTestSimilarImagesFixtureDelayMs", "100"]
        } else if name.contains("SystemJunk") {
            arguments += ["-uiTestSystemJunkFixture", "YES", "-uiTestFixtureFolders"]
        } else if name.contains("Malware") {
            arguments += ["-uiTestMalwareFixture", "YES"]
        } else if name.contains("Storage") {
            // StorageFixtureMode accepts its pair only at the end of argv.
            arguments += ["-uiTestFixtureFolders", "-uiTestStorageFixture", "largeScan"]
        }
        return arguments
    }

    private func open(_ area: String, _ tool: String) {
        let button = app.buttons["sidebar.tool.\(tool)"]
        if button.appears(timeout: 5) { button.click() }
    }

    private func shown(_ id: String) -> String {
        let text = app.staticTexts[id]
        return (text.value as? String).flatMap { $0.isEmpty ? nil : $0 } ?? text.label
    }

    func testDuplicatesNewScanKeepsTheSizeAndScansAgain() {
        waitForMainWindow()
        open("files", "duplicates")
        requireDebugFixtureReady(identifier: "task4-duplicates-fixture-ready")
        let size = app.sliders["duplicates.minimumSize"]
        XCTAssertTrue(size.appears(timeout: 10))
        XCTAssertEqual(shown("duplicates.minimumSize.value"), "10 MB", "Duplicates starts at 10 MB")
        size.adjust(toNormalizedSliderPosition: 3.0 / 6)
        XCTAssertEqual(shown("duplicates.minimumSize.value"), "50 MB")
        app.buttons["scan.primary"].click()
        let note = app.staticTexts["duplicates.results.primaryMetric.note"]
        XCTAssertTrue(note.appears(timeout: 30))
        XCTAssertTrue(shown("duplicates.results.primaryMetric.note").contains("50 MB"),
                      "the result names what was compared: \(shown("duplicates.results.primaryMetric.note"))")

        app.chooseScanAgain("duplicates", sameSettings: false)
        XCTAssertTrue(app.buttons["scan.primary"].appears(timeout: 10), "back on the setup screen")
        XCTAssertEqual(shown("duplicates.minimumSize.value"), "50 MB", "the size is kept")
        size.adjust(toNormalizedSliderPosition: 2.0 / 6)
        app.buttons["scan.primary"].click()
        XCTAssertTrue(note.appears(timeout: 30))
        XCTAssertTrue(shown("duplicates.results.primaryMetric.note").contains("10 MB"))
        XCTAssertTrue(app.descendants(matching: .any)["duplicates.scanAgain"].exists, "the same scan once more stays offered")

        open("files", "similarImages")
        open("files", "duplicates")
        XCTAssertTrue(note.appears(timeout: 10) || app.buttons["scan.primary"].exists)
        XCTAssertFalse(app.descendants(matching: .any)["duplicates.error"].exists)
    }

    func testSimilarImagesNewScanKeepsTheSimilarityAndScansAgain() {
        waitForMainWindow()
        open("files", "similarImages")
        let threshold = app.sliders["similarImages.threshold"]
        XCTAssertTrue(threshold.appears(timeout: 10))
        threshold.adjust(toNormalizedSliderPosition: 0.9)
        let chosen = String(describing: threshold.value)
        app.buttons["scan.primary"].click()
        let newScan = app.descendants(matching: .any)["similarImages.scanAgain"]
        XCTAssertTrue(newScan.appears(timeout: 30))

        app.chooseScanAgain("similarImages", sameSettings: false)
        XCTAssertTrue(threshold.appears(timeout: 10), "back on the setup screen")
        XCTAssertEqual(String(describing: threshold.value), chosen, "the similarity is kept")
        threshold.adjust(toNormalizedSliderPosition: 0.2)
        app.buttons["scan.primary"].click()
        XCTAssertTrue(newScan.appears(timeout: 30))

        open("files", "duplicates")
        open("files", "similarImages")
        XCTAssertTrue(newScan.appears(timeout: 10) || app.buttons["scan.primary"].exists)
        XCTAssertFalse(app.descendants(matching: .any)["similarImages.error"].exists)
    }

    func testSystemJunkNewScanReturnsToTheStartScreen() {
        waitForMainWindow()
        app.descendants(matching: .any)["sidebar.tool.systemJunk"].click()
        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        scan.click()
        let newScan = app.descendants(matching: .any)["scan.scanAgain"]
        XCTAssertTrue(newScan.appears(timeout: 30))
        app.chooseScanAgain("scan", sameSettings: false)
        XCTAssertTrue(scan.appears(timeout: 10), "back on the start screen")
        scan.click()
        XCTAssertTrue(newScan.appears(timeout: 30), "a second scan ends on its result")
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        app.descendants(matching: .any)["sidebar.tool.systemJunk"].click()
        XCTAssertTrue(newScan.appears(timeout: 10) || scan.exists)
    }

    func testMalwareNewScanReturnsToTheStartScreenAndScanAgainStays() {
        waitForMainWindow()
        open("protection", "malwareRemoval")
        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        scan.click()
        XCTAssertTrue(app.descendants(matching: .any)["malware.scanAgain"].appears(timeout: 30))
        app.chooseScanAgain("malware", sameSettings: false)
        XCTAssertTrue(scan.appears(timeout: 10), "back on the start screen")
    }

    func testStorageNewScanKeepsTheFolderAndScansAgain() {
        waitForMainWindow()
        open("files", "spaceLens")
        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        let menu = app.descendants(matching: .any)["storage.folderMenu"]
        XCTAssertTrue(menu.appears(timeout: 10))
        let folder = menu.value as? String
        scan.click()
        let newScan = app.descendants(matching: .any)["storage.scanAgain"]
        XCTAssertTrue(newScan.appears(timeout: 20))
        app.chooseScanAgain("storage", sameSettings: false)
        XCTAssertTrue(scan.appears(timeout: 10), "back on the start screen")
        XCTAssertEqual(menu.value as? String, folder, "the folder is kept")
        scan.click()
        XCTAssertTrue(newScan.appears(timeout: 20))
        open("files", "largeOldFiles")
        open("files", "spaceLens")
        XCTAssertTrue(newScan.appears(timeout: 10) || scan.exists)
        XCTAssertFalse(app.descendants(matching: .any)["storage.error"].exists)
    }
}
