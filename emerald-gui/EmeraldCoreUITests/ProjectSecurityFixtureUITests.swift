import XCTest

/// Protection › Project Security on the DEBUG fixture: no folder grant, bookmark, engine scan
/// or network request is involved, and every value on screen is already masked.
class ProjectSecurityFixtureUITestCase: EmeraldCoreUITestsBase {
    var fixtureMode: String { "results" }
    /// How long the fixture's scan takes in the "Elsewhere" test, from the moment the tool opens.
    static let elsewhereScanMs = 8000

    override var additionalLaunchArguments: [String] {
        [
            "-uiTestProjectSecurityFixture", fixtureMode,
            "-uiTestProjectSecurityFixtureDelayMs", name.contains("Elsewhere") ? "\(Self.elsewhereScanMs)" : "0",
            "-uiTestProductShellWindow", "YES",
            "-AppleLanguages", "(en)", "-AppleLocale", "en_US",
        ]
    }

    func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier]
    }

    /// Every label, title and string value in one snapshot. A `value CONTAINS` query is evaluated
    /// in the app and aborts it when a value is a number (a checkbox), so text is matched here.
    func screenTexts() throws -> [String] {
        var out: [String] = []
        func walk(_ node: XCUIElementSnapshot) {
            out += [node.label, node.title, (node.value as? String) ?? ""].filter { !$0.isEmpty }
            node.children.forEach(walk)
        }
        walk(try app.windows.firstMatch.snapshot())
        return out
    }

    func openProjectSecurity() {
        _ = waitForMainWindow()
        let area = element("sidebar.tool.malwareRemoval")
        XCTAssertTrue(area.appears(timeout: 10))
        area.click()
        let tool = app.buttons["sidebar.tool.projectSecurity"]
        XCTAssertTrue(tool.appears(timeout: 10))
        tool.click()
    }
}

final class ProjectSecurityResultsUITests: ProjectSecurityFixtureUITestCase {
    /// Purge's sidebar lists every tool in order, Malware Removal and Project Security under
    /// Protect; the Project Security screen itself carries no AI Workspace tab or placeholder.
    func testProtectionShowsOnlyMalwareAndProjectSecurity() throws {
        openProjectSecurity()
        let tools = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'sidebar.tool.'"))
        XCTAssertEqual(tools.allElementsBoundByIndex.map(\.identifier), Self.sidebarTools.map { "sidebar.tool.\($0)" })
        let workspace = element("workspace.area.protection")
        XCTAssertTrue(workspace.appears(timeout: 10))
        var texts: [String] = []
        func walk(_ node: XCUIElementSnapshot) {
            texts += [node.label, node.title, (node.value as? String) ?? ""].filter { !$0.isEmpty }
            node.children.forEach(walk)
        }
        walk(try workspace.snapshot())
        XCTAssertGreaterThan(texts.count, 20, "the screen was read")
        XCTAssertEqual(texts.filter { $0.localizedCaseInsensitiveContains("AI Workspace") }, [],
                       "no AI Workspace tab or placeholder")
    }

    func testRowsSpeakSeverityProblemAndPlaceButNoValues() throws {
        openProjectSecurity()
        let row = element("projectSecurity.finding.fixture-github-pat-2")
        XCTAssertTrue(row.appears(timeout: 10))
        XCTAssertEqual(row.label, "High, A secret key or token is in a file, config/settings.toml, line 2")
        XCTAssertTrue(element("projectSecurity.detail").exists)
        XCTAssertTrue(element("projectSecurity.reveal").exists)
        XCTAssertTrue(element("projectSecurity.open").exists)
        // Only masked text reaches the accessibility tree.
        let texts = try screenTexts()
        XCTAssertTrue(texts.contains { $0.contains("ghp_••••") }, "the masked evidence was read")
        XCTAssertEqual(texts.filter { $0.range(of: "ghp_[A-Za-z0-9]{4,}", options: .regularExpression) != nil }, [])
    }

    /// Test code has its own chip and a folded group; the severity chips leave it out.
    func testTestCodeIsAFoldedGroupOutsideTheCounts() {
        openProjectSecurity()
        XCTAssertTrue(element("projectSecurity.finding.fixture-github-pat-2").appears(timeout: 10))
        // A chip is static text: its words are the accessibility value.
        XCTAssertEqual(element("projectSecurity.count.needsReview").value as? String, "Review 1")
        XCTAssertEqual(element("projectSecurity.count.testCode").value as? String, "Test code 2")
        XCTAssertTrue(element("projectSecurity.testCode").exists)
        XCTAssertFalse(element("projectSecurity.finding.fixture-generic-api-key-268").exists, "folded at first")
    }

    func testIgnoreHidesTheFindingAndShowAgainBringsItBack() {
        openProjectSecurity()
        let row = element("projectSecurity.finding.fixture-github-pat-2")
        XCTAssertTrue(row.appears(timeout: 10))
        app.buttons["projectSecurity.ignore"].click()
        XCTAssertTrue(row.disappears(timeout: 5))
        let showIgnored = element("projectSecurity.showIgnored")
        XCTAssertTrue(showIgnored.appears(timeout: 5))
        showIgnored.click()
        XCTAssertTrue(row.appears(timeout: 5))
        row.click()
        app.buttons["projectSecurity.ignore"].click()
        XCTAssertFalse(showIgnored.appears(timeout: 2), "nothing ignored any more")
    }
}

final class ProjectSecurityConsentUITests: ProjectSecurityFixtureUITestCase {
    override var fixtureMode: String { "consent" }

    /// Return answers the default, Don't Send; the other checks' results stay.
    func testReturnDeclinesAndTheRowOffersAllowAgain() {
        openProjectSecurity()
        let sheet = element("projectSecurity.consent")
        XCTAssertTrue(sheet.appears(timeout: 10))
        XCTAssertEqual(element("projectSecurity.dependencies").value as? String, "Packages: waiting for your answer · not supported: Gemfile.lock")
        app.typeKey(.return, modifierFlags: [])
        XCTAssertTrue(sheet.disappears(timeout: 5))
        XCTAssertEqual(element("projectSecurity.dependencies").value as? String,
                       "Packages: not checked (sending not allowed) · not supported: Gemfile.lock")
        XCTAssertTrue(element("projectSecurity.finding.fixture-github-pat-2").exists)

        element("projectSecurity.deps.allow").click()
        XCTAssertTrue(sheet.appears(timeout: 5))
        app.buttons["projectSecurity.consent.send"].click()
        XCTAssertTrue(sheet.disappears(timeout: 5))
        // Once checked, the packages line needs nothing from the user and folds under Details.
        let details = app.buttons["projectSecurity.result.detailsToggle"]
        XCTAssertTrue(details.appears(timeout: 5))
        details.click()
        let checked = element("projectSecurity.dependencies")
        let predicate = NSPredicate(format: "value BEGINSWITH 'Packages: 412 checked'")
        wait(for: [expectation(for: predicate, evaluatedWith: checked)], timeout: 5)
        XCTAssertTrue(element("projectSecurity.finding.fixture-GHSA-35jh-r3h4-6jhm-1520").exists)
    }

    /// The question belongs to Project Security. A scan that finishes while another tool is
    /// shown keeps its question for when the user comes back (it opened over Duplicates), and
    /// leaving answers nothing.
    func testAQuestionFromAScanThatFinishesElsewhereWaitsForTheTool() {
        openProjectSecurity()
        // The fixture's scan starts when the tool opens and ends this long after.
        let scanEnds = Date().addingTimeInterval(Double(Self.elsewhereScanMs) / 1000 + 1)
        // A click right after the previous one can land while the selection glides; the tool must
        // really be another one before the scan finishes.
        let malware = app.buttons["sidebar.tool.malwareRemoval"]
        malware.click()
        if !malware.wait(for: \.isSelected, toEqual: true, timeout: 2) { malware.click() }
        XCTAssertTrue(malware.wait(for: \.isSelected, toEqual: true, timeout: 3), "Malware Removal is shown")
        let sheet = element("projectSecurity.consent")
        // Until the scan has ended (a second after its length), not a fixed sleep.
        RunLoop.current.run(until: scanEnds)
        XCTAssertFalse(sheet.exists, "not over another tool")
        app.buttons["sidebar.tool.projectSecurity"].click()
        XCTAssertTrue(sheet.appears(timeout: 5), "asked on return")
        XCTAssertEqual(element("projectSecurity.dependencies").value as? String,
                       "Packages: waiting for your answer · not supported: Gemfile.lock",
                       "leaving answered nothing")
    }

    func testEscapeAlsoDeclines() {
        openProjectSecurity()
        let sheet = element("projectSecurity.consent")
        XCTAssertTrue(sheet.appears(timeout: 10))
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(sheet.disappears(timeout: 5))
        XCTAssertTrue(element("projectSecurity.deps.allow").exists)
    }
}

final class ProjectSecurityOfflineUITests: ProjectSecurityFixtureUITestCase {
    override var fixtureMode: String { "offline" }

    func testOfflineIsAStatusWithRetryNotAnError() {
        openProjectSecurity()
        let status = element("projectSecurity.dependencies")
        XCTAssertTrue(status.appears(timeout: 10))
        XCTAssertEqual(status.value as? String, "Packages: not checked (offline) · not supported: Gemfile.lock")
        XCTAssertTrue(element("projectSecurity.deps.retry").exists)
        XCTAssertTrue(element("projectSecurity.finding.fixture-github-pat-2").exists)
    }
}
