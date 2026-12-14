import XCTest

/// The layout gate over every area and state the fixtures reach (Quick Clean included), in 7 languages × Light/Dark ×
/// minimum (1100×720) and normal (1280×800) windows, with the large Storage and Large & Old
/// fixtures. Fixture data only: no folder panel, no real folder, nothing reaches the Trash
/// (the cleanup fixtures answer with a typed result in memory).
final class LayoutQualityMatrixUITests: EmeraldCoreUITestsBase {
    private var locale: (language: String, region: String) {
        for (word, language, region) in [
            ("Korean", "ko", "ko_KR"), ("German", "de", "de_DE"), ("Spanish", "es", "es_ES"),
            ("French", "fr", "fr_FR"), ("Japanese", "ja", "ja_JP"), ("Chinese", "zh-Hans", "zh_CN"),
        ] where name.contains(word) { return (language, region) }
        return ("en", "en_US")
    }

    private var appearance: String { name.contains("Light") ? "Light" : "Dark" }
    private var tag: String { "\(locale.language) \(appearance) \(name.contains("Minimum") ? "1100x720" : "1280x800")" }

    /// `-uiTestOverviewFixture`: a 500 GB demo volume, so no screenshot shows this Mac's own disk.
    private var common: [String] {
        ["-AppleLanguages", "(\(locale.language))", "-AppleLocale", locale.region,
         name.contains("Minimum") ? "-uiTestMinimumProductShellWindow" : "-uiTestProductShellWindow", "YES",
         "-appearanceMode", appearance, "-uiTestOverviewFixture"]
    }

    /// The first launch: cleanup, protection, applications, performance, Downloads and Settings.
    override var additionalLaunchArguments: [String] {
        common + ["-uiTestFixtureFolders", "-uiTestFixtureFoldersHome", "-uiTestSystemJunkFixture", "YES",
                  "-uiTestCleanupFixtures", "-verificationLibrary", "/fixture/Library",
                  "-uiTestMalwareFixture", "YES", "-uiTestApplicationsFixture", "YES", "-uiTestPerformanceFixture", "YES",
                  "-uiTestDevProjectsFixture",
                  // The Downloads fixture accepts its pair only at the end of argv.
                  "-uiTestFolderAccessMatrix", "CLEANUP_PARTIAL"]
    }

    /// Per-screen exceptions, each with its reason. SwiftUI exposes only the spoken string of an
    /// element with its own VoiceOver label, so its drawn text can't be measured: those are
    /// listed here after checking the screenshot.
    static let exceptions: [String: Set<LayoutViolation.Kind>] = LayoutQualityGateUITests.storageRows.merging([
        // Applications: drawn "Select", spoken "Turn on selection mode".
        "applications.inventory.selectionMode": [.truncation, .wrap],
        // AI Workspace detail: a caption over its value, spoken as one "caption, value" line.
        "aiWorkspace.detail.row": [.truncation, .wrap],
    ]) { $0.union($1) }

    func testEnglishLight() { sweep() }
    func testEnglishDark() { sweep() }
    func testEnglishLightMinimum() { sweep() }
    func testEnglishDarkMinimum() { sweep() }
    func testKoreanLight() { sweep() }
    func testKoreanDark() { sweep() }
    func testKoreanLightMinimum() { sweep() }
    func testKoreanDarkMinimum() { sweep() }
    func testGermanLight() { sweep() }
    func testGermanDark() { sweep() }
    func testGermanLightMinimum() { sweep() }
    func testGermanDarkMinimum() { sweep() }
    func testSpanishLight() { sweep() }
    func testSpanishDark() { sweep() }
    func testSpanishLightMinimum() { sweep() }
    func testSpanishDarkMinimum() { sweep() }
    func testFrenchLight() { sweep() }
    func testFrenchDark() { sweep() }
    func testFrenchLightMinimum() { sweep() }
    func testFrenchDarkMinimum() { sweep() }
    func testJapaneseLight() { sweep() }
    func testJapaneseDark() { sweep() }
    func testJapaneseLightMinimum() { sweep() }
    func testJapaneseDarkMinimum() { sweep() }
    func testChineseLight() { sweep() }
    func testChineseDark() { sweep() }
    func testChineseLightMinimum() { sweep() }
    func testChineseDarkMinimum() { sweep() }

    // The screens a change touched, Korean and English at the minimum window, each kept as a
    // screenshot for the original-size review (onboarding skipped; of Settings only the tab a change touched).
    func testKoreanLightMinimumChanged() { sweep() }
    func testKoreanDarkMinimumChanged() { sweep() }
    func testEnglishLightMinimumChanged() { sweep() }
    func testEnglishDarkMinimumChanged() { sweep() }

    private var changedOnly: Bool { name.contains("Changed") }

    private func sweep() {
        continueAfterFailure = true
        cleanupProtectionApplications()
        relaunch(["-uiTestFixtureFolders", "-uiTestTask4Fixture", "YES", "-uiTestSimilarImagesFixture", "YES",
                  "-uiTestSimilarImagesFixtureDelayMs", "100", "-uiTestAiWorkspaceFixture", "results",
                  "-uiTestProjectSecurityFixture", "results", "-uiTestStorageFixture", "idle"])
        filesAndProjects()
        relaunch(["-uiTestFixtureFolders", "-uiTestStorageFixture", "largeScan"])
        open("files", "spaceLens")
        scan(until: "storage.scanAgain")
        check("Storage large folder")
        relaunch(["-uiTestStorageFixture", "largeFiles"])
        // The large fixture shows its 1,000-row result at once; Change Settings goes back to the setup.
        open("files", "largeOldFiles")
        XCTAssertTrue(element("largeOldFiles.scanAgain").appears(timeout: 30))
        check("Large & Old results")
        app.chooseScanAgain("largeOldFiles", sameSettings: false)
        check("Large & Old idle")
        guard !changedOnly else { return }
        relaunch(["-uiTestShowOnboarding", "YES"], onboarding: true)
        onboarding()
    }

    private func cleanupProtectionApplications() {
        waitForMainWindow()
        open("overview")
        check("Overview")
        app.buttons["overview.primaryAction"].click()
        XCTAssertTrue(element("quickClean.result").appears(timeout: 20))
        XCTAssertTrue(element("quickClean.skipped").exists)
        check("Quick Clean results")
        review(app.buttons["quickClean.cleanAll"], "Quick Clean")
        XCTAssertTrue(element("cleanupResult.conclusion").appears(timeout: 10))
        check("Quick Clean completed")

        open("cleanup", "systemJunk")
        check("System Junk idle")
        let primary = app.buttons["scan.primary"]
        let results = element("systemJunk.results")
        for _ in 0..<3 where !results.exists {
            primary.click()  // first the fixture Library, then the scan
            _ = results.appears(timeout: 3)
        }
        XCTAssertTrue(results.appears(timeout: 10))
        check("System Junk results")
        element("systemJunk.groupBy").radioButtons.element(boundBy: 1).click()
        check("System Junk results by kind")
        app.checkBoxes["systemJunk.category.userLog.selection"].click()
        review(app.buttons["scan.clean"], "System Junk")
        XCTAssertTrue(element("scan.completed").appears(timeout: 10))
        check("System Junk completed")

        open("cleanup", "devJunk")
        app.buttons["devJunk.scan"].click()
        XCTAssertTrue(element("devJunk.results").appears(timeout: 10))
        check("Dev Junk results")
        app.checkBoxes["devJunk.selectAll"].click()
        review(app.buttons["devJunk.clean"], "Dev Junk")
        XCTAssertTrue(element("cleanupResult.conclusion").appears(timeout: 10))
        check("Dev Junk completed")
        devJunkProjects()

        open("files", "downloadsCleanup")
        let selection = app.checkBoxes["downloads-fixture-selection"]
        XCTAssertTrue(selection.appears(timeout: 10))
        check("Downloads results")
        selection.click()
        review(app.buttons["downloads-review-trash"], "Downloads")
        XCTAssertTrue(element("downloads-cleanup-partial").appears(timeout: 10))
        check("Downloads completed")

        open("protection", "malwareRemoval")
        XCTAssertTrue(element("task5-malware-fixture-ready").appears(timeout: 10))
        check("Malware idle")
        scan(until: "malware.scanAgain")
        check("Malware results")

        open("applications")
        XCTAssertTrue(element("applications.inventory").appears(timeout: 10))
        check("Applications")
        app.buttons["applications.inventory.card.fixture-pixelmator"].click()
        XCTAssertTrue(app.buttons["applications.detail.done"].appears(timeout: 10))
        check("Application detail")
        app.typeKey(.escape, modifierFlags: [])

        open("performance")
        XCTAssertTrue(element("performance.overview").appears(timeout: 10))
        check("Performance")

        // Settings is the front window, the one the gate reads. Of its tabs only About (the last) changed.
        app.typeKey(",", modifierFlags: [.command])
        XCTAssertTrue(app.toolbars.buttons.firstMatch.appears(timeout: 10))
        let tabs = app.toolbars.buttons.allElementsBoundByIndex
        for (index, tab) in tabs.enumerated() {
            tab.click()
            check("Settings \(tab.label)", changed: index == tabs.count - 1)
        }
        app.typeKey("w", modifierFlags: [.command])
        about()
    }

    /// The About panel, opened from the app menu: version, GitHub, license and notices links.
    private func about() {
        let appMenu = app.menuBars.menuBarItems["Emerald Core"]
        appMenu.click()
        appMenu.menuItems.element(boundBy: 0).click()
        XCTAssertTrue(app.staticTexts["about.version"].appears(timeout: 5))
        check("About")
        app.typeKey("w", modifierFlags: [.command])
    }

    private func filesAndProjects() {
        open("files", "spaceLens")
        check("Storage idle")
        details("storage.detailsToggle", "Storage idle details")
        open("files", "duplicates")
        XCTAssertTrue(element("task4-duplicates-fixture-ready").appears(timeout: 10))
        check("Duplicates idle")
        details("duplicates.detailsToggle", "Duplicates idle details")
        scan(until: "duplicates.scanAgain")
        check("Duplicates results")
        details("duplicates.results.primaryMetric.detailsToggle", "Duplicates results details")
        open("files", "similarImages")
        XCTAssertTrue(element("similarImages-fixture-ready").appears(timeout: 10))
        check("Similar Images idle")
        details("similarImages.detailsToggle", "Similar Images idle details")
        scan(until: "similarImages.scanAgain")
        check("Similar Images results")
        open("cleanup", "aiWorkspace")
        check("AI Workspace results")
        aiWorkspaceChoices()
        open("protection", "projectSecurity")
        check("Project Security results")
    }

    /// Dev Junk › Projects: the review (deleted at once and to the Trash), the one confirmation.
    private func devJunkProjects() {
        element("devJunk.mode").radioButtons.element(boundBy: 1).click()
        for project in ["shop-web", "api-server", "mobile-app"] {
            let card = element("devProjects.group.\(project)")
            XCTAssertTrue(card.appears(timeout: 10), project)
            card.checkBoxes.firstMatch.click()
        }
        check("Dev Junk projects selected")
        app.buttons["devProjects.review"].click()
        let move = app.buttons["devProjects.review.move"]
        XCTAssertTrue(move.appears(timeout: 10))
        check("Dev Junk projects review")
        app.buttons["devProjects.review.cancel"].click()
        XCTAssertTrue(move.disappears(timeout: 5))
        element("devJunk.mode").radioButtons.element(boundBy: 0).click()
    }

    /// AI Workspace: nothing chosen, all of a tool, a project's detail with a session in use and a
    /// running editor, part of a tool, the one confirmation and its completion.
    private func aiWorkspaceChoices() {
        let codex = app.checkBoxes["aiWorkspace.select.codex"]
        XCTAssertTrue(codex.appears(timeout: 10))
        codex.click()
        check("AI Workspace all of Codex")
        element("aiWorkspace.project.shop-web").click()
        let reasons = app.staticTexts.matching(identifier: "aiWorkspace.session.blocked")
        XCTAssertTrue(reasons.firstMatch.appears(timeout: 5))
        // The sessions sit below the project's facts: scroll the detail to them for the screenshots.
        // SwiftUI can report offscreen static text as hittable, so the viewport has to hold it.
        let detail = app.scrollViews["aiWorkspace.detail"]
        func show(_ item: XCUIElement, _ message: String) {
            for _ in 0..<8 where !detail.frame.contains(item.frame) {
                detail.scroll(byDeltaX: 0, deltaY: item.frame.minY < detail.frame.minY ? 200 : -200)
            }
            XCTAssertTrue(detail.frame.contains(item.frame), message)
        }
        show(reasons.element(boundBy: 0), "the session in use is on screen")
        check("AI Workspace in use")
        show(reasons.element(boundBy: reasons.count - 1), "the running editor's workspace is on screen")
        check("AI Workspace editor running")
        element("aiWorkspace.project.api-server").click()
        let session = app.checkBoxes.matching(identifier: "aiWorkspace.session.select").element(boundBy: 1)
        XCTAssertTrue(session.appears(timeout: 5))
        show(session, "a session of api-server is on screen")
        session.click()
        // Mixed reads as -1 (AppKit's mixed state) or 2, never 0 or 1.
        XCTAssertTrue([-1, 2].contains(codex.value as? Int), "part of Codex: mixed, got \(String(describing: codex.value))")
        check("AI Workspace partly chosen")
        review(app.buttons["aiWorkspace.review"], "AI Workspace")
        XCTAssertTrue(element("cleanupResult.conclusion").appears(timeout: 10))
        check("AI Workspace completed")
        app.buttons["aiWorkspace.completed.done"].click()
    }

    private func onboarding() {
        waitForMainWindow()
        let primary = app.buttons["onboarding.primaryAction"]
        for step in ["onboarding.welcome", "onboarding.privacy", "onboarding.homeAccess", "onboarding.ready"] {
            XCTAssertTrue(element(step).appears(timeout: 10), step)
            check("Onboarding \(step)")
            primary.click()
        }
    }

    // MARK: - Helpers

    /// `changed: false` marks a screen this change left alone: skipped in the Changed runs.
    private func check(_ screen: String, changed: Bool = true) {
        guard changed || !changedOnly else { return }
        // The screenshot first: the measurement scrolls each list through and leaves it at the top.
        if changedOnly {
            let shot = XCTAttachment(screenshot: settledScreenshot())
            shot.name = "review-\(screen) — \(tag)"
            shot.lifetime = .keepAlways
            add(shot)
        }
        assertLayoutQuality("\(screen) — \(tag)", exceptions: Self.exceptions)
    }

    /// The window once it stops changing: a screen fades in after its first element exists, so a
    /// shot is kept when two in a row are the same (a second at most).
    private func settledScreenshot() -> XCUIScreenshot {
        var shot = app.windows.firstMatch.screenshot()
        let deadline = Date().addingTimeInterval(1)
        while Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.15))
            let next = app.windows.firstMatch.screenshot()
            if next.pngRepresentation == shot.pngRepresentation { return next }
            shot = next
        }
        return shot
    }

    /// A screen's folded Details, opened and checked: the safety notes and measured sizes live there.
    /// Opened low on the screen they start below the window: scrolled up for the screenshot, then back.
    private func details(_ toggle: String, _ screen: String) {
        let button = app.buttons[toggle]
        XCTAssertTrue(button.appears(timeout: 5), toggle)
        button.click()
        let window = app.windows.firstMatch.frame
        let distance = button.frame.minY > window.midY ? button.frame.minY - window.minY - 120 : 0
        if distance > 0 { button.scroll(byDeltaX: 0, deltaY: -distance) }
        check(screen)
        if distance > 0 { button.scroll(byDeltaX: 0, deltaY: distance + 200) }
    }

    private func relaunch(_ fixtures: [String], onboarding: Bool = false) {
        app.terminate()
        app.launchArguments = ["-uiTestIsolatedUserRecords"] + (onboarding ? [] : ["-hasCompletedOnboarding", "YES"])
            + common + fixtures
        app.launch()
        app.activate()
        waitForMainWindow()
    }

    private func open(_ area: String, _ tool: String? = nil) {
        let areaControl = sidebarRow(forArea: area)
        XCTAssertTrue(areaControl.appears(timeout: 10), area)
        areaControl.click()
        guard let tool else { return }
        let control = element("sidebar.tool.\(tool)")
        XCTAssertTrue(control.appears(timeout: 10), tool)
        control.click()
    }

    private func scan(until finished: String) {
        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10), finished)
        scan.click()
        XCTAssertTrue(element(finished).appears(timeout: 30), finished)
    }

    /// Opens the confirmation sheet, checks it, and confirms (the fixtures answer in memory).
    private func review(_ clean: XCUIElement, _ tool: String) {
        XCTAssertTrue(clean.appears(timeout: 10), tool)
        clean.click()
        let execute = app.buttons["systemJunk.confirm.execute"]
        XCTAssertTrue(execute.appears(timeout: 10), tool)
        check("\(tool) review")
        execute.click()
    }

    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier]
    }
}

/// 12/1 defects 2-3 and 2-4 on the fixtures: a "Details" disclosure opens from its words, not only
/// its arrow, and checking a row or a chip moves nothing on screen (0.5 pt at most).
final class SelectionStabilityUITests: EmeraldCoreUITestsBase {
    /// The first element with the identifier: a disclosure group and its label can share one.
    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    private var common: [String] {
        ["-AppleLanguages", "(en)", "-AppleLocale", "en_US", "-uiTestProductShellWindow", "YES"]
    }

    override var additionalLaunchArguments: [String] {
        common + ["-uiTestFixtureFolders", "-uiTestFixtureFoldersHome", "-uiTestSystemJunkFixture", "YES",
                  "-uiTestCleanupFixtures", "-verificationLibrary", "/fixture/Library",
                  "-uiTestApplicationsFixture", "YES", "-uiTestDevProjectsFixture",
                  "-uiTestFolderAccessMatrix", "CLEANUP_PARTIAL"]
    }

    private func relaunch(_ fixtures: [String]) {
        app.terminate()
        app.launchArguments = ["-uiTestIsolatedUserRecords", "-hasCompletedOnboarding", "YES"] + common + fixtures
        app.launch()
        app.activate()
        waitForMainWindow()
    }

    private func open(_ area: String, _ tool: String? = nil) {
        let areaControl = sidebarRow(forArea: area)
        XCTAssertTrue(areaControl.appears(timeout: 10), area)
        areaControl.click()
        guard let tool else { return }
        let control = element("sidebar.tool.\(tool)")
        XCTAssertTrue(control.appears(timeout: 10), tool)
        control.click()
    }

    /// Records the control and the words on its line, clicks, and checks none of them moved.
    /// `after` finds the control again when clicking changes its name (a select button).
    private func assertClickMovesNothing(_ control: XCUIElement, in container: XCUIElement, _ name: String,
                                         after: (() -> XCUIElement)? = nil,
                                         file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertTrue(control.appears(timeout: 10), "\(name): control on screen", file: file, line: line)
        let box = control.frame
        let before = container.staticTexts.allElementsBoundByIndex
            .filter { abs($0.frame.midY - box.midY) <= 12 && !$0.label.isEmpty }
            .map { ($0.label, $0.frame) }
        let value = "\(control.value ?? "")" + control.label
        control.click()
        let clicked = after?() ?? control
        let changed = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            "\(clicked.value ?? "")" + clicked.label != value
        }, object: nil)
        _ = XCTWaiter.wait(for: [changed], timeout: 2)
        func shift(_ a: CGRect, _ b: CGRect) -> CGFloat { max(abs(a.minX - b.minX), abs(a.minY - b.minY)) }
        XCTAssertLessThanOrEqual(shift(box, clicked.frame), 0.5, "\(name): the checkbox stays put", file: file, line: line)
        for (label, frame) in before {
            let now = container.staticTexts.matching(NSPredicate(format: "label == %@", label)).allElementsBoundByIndex
                .min { shift($0.frame, frame) < shift($1.frame, frame) }?.frame ?? .zero
            XCTAssertLessThanOrEqual(shift(frame, now), 0.5, "\(name): “\(label)” stays put", file: file, line: line)
        }
    }

    func testCheckingRowsAndChipsMovesNothing() {
        waitForMainWindow()
        open("cleanup", "systemJunk")
        let results = element("systemJunk.results")
        for _ in 0..<3 where !results.exists {
            app.buttons["scan.primary"].click()
            _ = results.appears(timeout: 3)
        }
        XCTAssertTrue(results.appears(timeout: 10))
        // The kinds of junk, each with its checkbox, are the second grouping.
        element("systemJunk.groupBy").radioButtons.element(boundBy: 1).click()
        assertClickMovesNothing(app.checkBoxes["systemJunk.category.userLog.selection"], in: results, "System Junk")

        open("cleanup", "devJunk")
        app.buttons["devJunk.scan"].click()
        let devResults = element("devJunk.results")
        XCTAssertTrue(devResults.appears(timeout: 10))
        let cacheBox = devResults.checkBoxes.allElementsBoundByIndex.first { $0.identifier != "devJunk.selectAll" }
        XCTAssertNotNil(cacheBox, "a developer cache row")
        if let cacheBox { assertClickMovesNothing(cacheBox, in: devResults, "Dev Junk caches") }
        element("devJunk.mode").radioButtons.element(boundBy: 1).click()
        let card = element("devProjects.group.shop-web")
        XCTAssertTrue(card.appears(timeout: 10))
        assertClickMovesNothing(card.checkBoxes.firstMatch, in: card, "Dev Junk projects")

        open("applications")
        XCTAssertTrue(element("applications.inventory").appears(timeout: 10))
        app.buttons["applications.inventory.selectionMode"].click()
        let appCard = app.buttons["applications.inventory.card.fixture-pixelmator"]
        assertClickMovesNothing(appCard, in: element("applications.inventory.items"), "Applications")

        relaunch(["-uiTestFixtureFolders", "-uiTestTask4Fixture", "YES", "-uiTestSimilarImagesFixture", "YES",
                  "-uiTestSimilarImagesFixtureDelayMs", "100", "-uiTestAiWorkspaceFixture", "results",
                  "-uiTestStorageFixture", "largeFiles"])
        open("cleanup", "aiWorkspace")
        let shop = element("aiWorkspace.project.shop-web")
        XCTAssertTrue(shop.appears(timeout: 10))
        assertClickMovesNothing(shop.checkBoxes.firstMatch, in: element("aiWorkspace.list"), "AI Workspace project")
        assertClickMovesNothing(shop.checkBoxes.firstMatch, in: element("aiWorkspace.list"), "AI Workspace project, unchecked")
        assertClickMovesNothing(app.checkBoxes["aiWorkspace.select.codex"], in: app.windows.firstMatch, "AI Workspace tool chip")
        open("files", "duplicates")
        XCTAssertTrue(element("task4-duplicates-fixture-ready").appears(timeout: 10))
        app.buttons["scan.primary"].click()
        let list = element("duplicates.results.list")
        XCTAssertTrue(list.appears(timeout: 30))
        // A copy's row is one element to assistive apps (its select circle sits at its leading edge).
        let copyRow = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label ENDSWITH %@", ", duplicate copy")).firstMatch
        XCTAssertTrue(copyRow.appears(timeout: 10), "Duplicates: a copy row")
        let fileName = copyRow.label.components(separatedBy: ",").first ?? ""
        let sameRow = { self.app.descendants(matching: .any)
            .matching(NSPredicate(format: "label BEGINSWITH %@ AND (label ENDSWITH %@ OR label ENDSWITH %@)",
                                  fileName + ",", ", duplicate copy", ", selected to move to Trash")).firstMatch }
        let before = copyRow.frame
        copyRow.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 12, dy: before.height / 2)).click()
        let selected = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in sameRow().label.hasSuffix("selected to move to Trash") },
                                                 object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [selected], timeout: 3), .completed, "Duplicates: the copy is chosen")
        let after = sameRow().frame
        XCTAssertLessThanOrEqual(max(abs(after.minX - before.minX), abs(after.minY - before.minY)), 0.5,
                                 "Duplicates: the row stays put")
        open("files", "similarImages")
        XCTAssertTrue(element("similarImages-fixture-ready").appears(timeout: 10))
        app.buttons["scan.primary"].click()
        let group = element("similarImages.group")
        XCTAssertTrue(group.appears(timeout: 30))
        assertClickMovesNothing(app.buttons.matching(identifier: "similarImages.candidate.selection").firstMatch,
                                in: app.windows.firstMatch, "Similar Images")
        open("files", "largeOldFiles")
        let row = element("largeOldFiles.row")
        XCTAssertTrue(row.appears(timeout: 30))
        assertClickMovesNothing(app.checkBoxes.matching(identifier: "largeOldFiles.selection").firstMatch,
                                in: app.windows.firstMatch, "Large & Old Files")
    }

    /// A point inside the control's line that is neither its words' ink nor its arrow.
    private func clickBesideTheWords(_ control: XCUIElement) {
        control.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.08)).click()
    }

    func testDetailsOpensFromItsWordsAndSpace() {
        relaunch(["-uiTestFixtureFolders", "-uiTestStorageFixture", "largeScan"])
        open("files", "spaceLens")
        app.buttons["scan.primary"].click()
        XCTAssertTrue(app.textFields["storage.search"].appears(timeout: 30))
        let sizeDetails = element("storage.sizeDetails")
        XCTAssertTrue(sizeDetails.appears(timeout: 5))
        // The word "Details" sits right of the arrow; the group grows when its note opens.
        let words = sizeDetails.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 40, dy: 8))
        let closed = sizeDetails.frame.height
        words.click()
        let opened = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in sizeDetails.frame.height > closed + 4 }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [opened], timeout: 3), .completed, "the size details open from the word “Details”")
        words.click()
        let shut = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in sizeDetails.frame.height <= closed + 1 }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [shut], timeout: 3), .completed, "and close from it")
        // The shared Details toggle: its whole line, words and the space around them, opens it.
        relaunch(["-uiTestFixtureFolders", "-uiTestStorageFixture", "idle"])
        open("files", "spaceLens")
        let toggle = app.buttons["storage.detailsToggle"]
        XCTAssertTrue(toggle.appears(timeout: 10))
        clickBesideTheWords(toggle)
        XCTAssertTrue(element("storage.scope.selectedFolder").appears(timeout: 3), "opened by its line")
        clickBesideTheWords(toggle)
        XCTAssertTrue(element("storage.scope.selectedFolder").disappears(timeout: 3), "closed by its line")
        // A real button: Tab reaches it and Space presses it. XCUITest's Space does not press a
        // focused button in this app (Purge report §34); the stage45 user check presses the real key.
        XCTExpectFailure("XCUITest's Space does not press the focused Details; real key events do") {
            toggle.typeKey(" ", modifierFlags: [])
            XCTAssertTrue(element("storage.scope.selectedFolder").appears(timeout: 3), "Space opens it")
        }
    }

    func testDisclosureGroupsOpenFromTheirWords() {
        relaunch(["-uiTestFixtureFolders", "-uiTestAiWorkspaceFixture", "results",
                  "-uiTestProjectSecurityFixture", "results"])
        open("cleanup", "aiWorkspace")
        let settingsGroup = element("aiWorkspace.settingsGroup")
        XCTAssertTrue(settingsGroup.appears(timeout: 10))
        let before = element("aiWorkspace.list").descendants(matching: .any).matching(identifier: "aiWorkspace.project.agent-config").count
        settingsGroup.click()
        let after = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            self.element("aiWorkspace.list").descendants(matching: .any).matching(identifier: "aiWorkspace.project.agent-config").count > before
        }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [after], timeout: 3), .completed, "the settings group opens from its words")
        open("protection", "projectSecurity")
        let more = element("projectSecurity.detail.more")
        if more.appears(timeout: 10) {
            let height = more.frame.height
            // The word "Details", right of the arrow.
            more.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 40, dy: height / 2)).click()
            let opened = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in more.frame.height > height + 4 }, object: nil)
            XCTAssertEqual(XCTWaiter.wait(for: [opened], timeout: 3), .completed, "Project Security details open from their words")
        }
    }
}

/// 12/1 defect 2-7 on the Overview fixture: a 500 GB volume with 120 GB free; this session System
/// Junk 12 GB, Dev Junk 50 MB and Large & Old 8 GB; Duplicates 4 GB and Applications 20 GB known
/// from an earlier session; the AI Workspace fixture's scan ends 2.5 s after launch, while the
/// Overview is open.
final class OverviewBarUITests: EmeraldCoreUITestsBase {
    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier]
    }

    override var additionalLaunchArguments: [String] {
        ["-AppleLanguages", "(en)", "-AppleLocale", "en_US", "-uiTestProductShellWindow", "YES",
         "-uiTestFixtureFolders", "-uiTestOverviewFixture", "-uiTestAiWorkspaceFixture", "results",
         "-uiTestAiWorkspaceFixtureDelayMs", "2500"]
    }

    private struct Segment {
        let id: String
        let bytes: Int64
        let x: Double
        let width: Double
    }

    /// "w=<bar width>|<id>:<bytes>:<x>:<width>,…|report=<ms>|recompute=<ms>"
    private func probe() -> (width: Double, segments: [Segment], report: Double, recompute: Double) {
        let value = element("overview.bar.probe").value as? String ?? ""
        let parts = value.split(separator: "|").map(String.init)
        func number(_ prefix: String) -> Double {
            parts.first { $0.hasPrefix(prefix) }.flatMap { Double($0.dropFirst(prefix.count)) } ?? -1
        }
        let segments = (parts.count > 1 ? parts[1] : "").split(separator: ",").compactMap { field -> Segment? in
            let f = field.split(separator: ":").map(String.init)
            guard f.count == 4, let bytes = Int64(f[1]), let x = Double(f[2]), let width = Double(f[3]) else { return nil }
            return Segment(id: f[0], bytes: bytes, x: x, width: width)
        }
        return (number("w="), segments, number("report="), number("recompute="))
    }

    /// The bar's rule: shares of the width after the gaps, 4 pt at least, the overflow taken from the largest.
    private static func widths(_ bytes: [Int64], in total: Double) -> [Double] {
        let available = max(0, total - 2 * Double(bytes.count - 1))
        let sum = Double(bytes.reduce(0, +))
        var widths = bytes.map { max(4, available * Double($0) / sum) }
        let overflow = widths.reduce(0, +) - available
        if overflow > 0, let largest = widths.indices.max(by: { widths[$0] < widths[$1] }) {
            widths[largest] = max(4, widths[largest] - overflow)
        }
        return widths
    }

    private func openOverview() {
        waitForMainWindow()
        let overview = sidebarRow(forArea: "overview")
        XCTAssertTrue(overview.appears(timeout: 10))
        overview.click()
        XCTAssertTrue(element("overview.bar.probe").appears(timeout: 10))
    }

    func testSegmentsFollowTheirSizesKeepAMinimumAndShowTheLastScan() {
        openOverview()
        let bar = probe()
        // The bar's numbers for the report: every segment's bytes, place and width.
        let record = XCTAttachment(string: element("overview.bar.probe").value as? String ?? "")
        record.name = "overview-bar-probe"
        record.lifetime = .keepAlways
        add(record)
        XCTAssertGreaterThan(bar.width, 100, "the probe reads the bar")
        let visible = bar.segments.filter { $0.bytes > 0 }
        for (segment, width) in zip(visible, Self.widths(visible.map(\.bytes), in: bar.width)) {
            XCTAssertEqual(segment.width, width, accuracy: 1, "\(segment.id): its share of the bar")
            XCTAssertGreaterThanOrEqual(segment.width, 3.99, "\(segment.id) stays visible")
        }
        XCTAssertNotNil(bar.segments.first { $0.id == "devJunk" && $0.bytes == 50_000_000 }, "the 50 MB sliver is in the bar")
        XCTAssertNotNil(bar.segments.first { $0.id.contains("duplicates") && $0.id != "duplicates" && $0.bytes == 4_000_000_000 },
                        "the earlier scan's Duplicates stay in the bar as their own, dimmed segment: \(bar.segments.map(\.id))")
        XCTAssertNotNil(bar.segments.first { $0.id.contains("applications") && $0.id != "applications" && $0.bytes == 20_000_000_000 },
                        "and the earlier scan's Applications")
    }

    func testAiWorkspaceJoinsTheOverviewWithinASecondOfItsScan() {
        // AI Workspace starts its scan when opened (it ends 2.5 s later); the Overview is open by then.
        waitForMainWindow()
        let cleanup = sidebarRow(forArea: "cleanup")
        XCTAssertTrue(cleanup.appears(timeout: 10))
        cleanup.click()
        let tool = element("sidebar.tool.aiWorkspace")
        XCTAssertTrue(tool.appears(timeout: 10))
        tool.click()
        openOverview()
        XCTAssertFalse(probe().segments.contains { $0.id == "aiWorkspace" && $0.bytes > 0 }, "not scanned yet")
        let joined = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            self.probe().segments.contains { $0.id == "aiWorkspace" && $0.bytes > 0 }
        }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [joined], timeout: 15), .completed, "AI Workspace joins the bar")
        let bar = probe()
        XCTAssertGreaterThan(bar.report, 0)
        XCTAssertLessThanOrEqual(bar.recompute - bar.report, 1000, "the Overview follows a tool's scan within a second")
        XCTAssertTrue(element("overview.category.aiWorkspace").exists, "and its row is listed")
    }
}
