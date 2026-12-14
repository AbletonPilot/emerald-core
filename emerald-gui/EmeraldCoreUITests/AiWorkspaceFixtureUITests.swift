import XCTest

/// Cleanup › AI Workspace on the DEBUG fixture: no folder grant, bookmark, session file or
/// network request is involved.
class AiWorkspaceFixtureUITestCase: EmeraldCoreUITestsBase {
    var fixtureMode: String { "results" }

    override var additionalLaunchArguments: [String] {
        [
            "-uiTestAiWorkspaceFixture", fixtureMode,
            "-uiTestProductShellWindow", "YES",
            "-AppleLanguages", "(en)", "-AppleLocale", "en_US",
        ]
    }

    func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier]
    }

    func openAiWorkspace() {
        _ = waitForMainWindow()
        let area = element("sidebar.tool.systemJunk")
        XCTAssertTrue(area.appears(timeout: 10))
        area.click()
        let tool = app.buttons["sidebar.tool.aiWorkspace"]
        XCTAssertTrue(tool.appears(timeout: 10))
        tool.click()
    }
}

final class AiWorkspaceSetupUITests: AiWorkspaceFixtureUITestCase {
    override var fixtureMode: String { "setup" }

    func testSetupAsksForTheSessionFoldersAndExplainsHiddenFolders() {
        openAiWorkspace()
        XCTAssertTrue(element("aiWorkspace.chooseFolder.primary").appears(timeout: 10))
        XCTAssertTrue(element("aiWorkspace.choose.claudeCode").exists)
        XCTAssertTrue(element("aiWorkspace.choose.codex").exists)
        // Text is static text: its words are the accessibility value.
        XCTAssertTrue((element("aiWorkspace.hiddenHint").value as? String)?.contains("⌘⇧.") == true)
        // The editors' Library sentence lives in the header's ⓘ, not on screen.
        XCTAssertFalse(element("aiWorkspace.editors").exists)
    }
}

final class AiWorkspaceResultsUITests: AiWorkspaceFixtureUITestCase {
    func testProjectsShowToolsPresenceAndTheAllowFolderNote() {
        openAiWorkspace()
        let codex = element("aiWorkspace.total.codex")
        XCTAssertTrue(codex.appears(timeout: 10))
        // One unit per tool on the chip, the same one the detail uses.
        // Every record is a session: 21 Codex sessions and one subagent run.
        XCTAssertTrue((codex.value as? String)?.hasPrefix("Codex · Sessions: 22 · ") == true, "\(String(describing: codex.value))")
        XCTAssertTrue((element("aiWorkspace.total.vsCode").value as? String)?.hasPrefix("VS Code · Workspaces: 1 · ") == true)
        XCTAssertFalse(element("aiWorkspace.hiddenHint").exists, "the hidden-folder hint is only for choosing a folder")
        XCTAssertEqual(element("aiWorkspace.result.conclusion").value as? String, "Kept by AI coding tools: 12.59 GB")
        // The header counts the rows the list shows, "No project info" too, as the All chip does.
        XCTAssertEqual(element("aiWorkspace.header.summary").value as? String, "9 items")
        XCTAssertEqual(element("aiWorkspace.unknown.note").value as? String,
                       "Projects that can’t be checked: 1. Allow the parent folder they’re in to check them.")
        XCTAssertTrue(element("aiWorkspace.allowParent").exists)
        XCTAssertTrue(element("aiWorkspace.devJunk").exists)
        let missing = element("aiWorkspace.project.old-prototype")
        XCTAssertTrue(missing.exists)
        XCTAssertTrue(missing.label.contains("Project folder no longer exists"), missing.label)
        missing.click()
        XCTAssertTrue(element("aiWorkspace.detail").exists)
    }

    /// Home and settings folders are not projects: they sit in their own folded group, and each
    /// project can be shown in Finder without anything being changed.
    func testHomeAndSettingsFoldersAreGroupedAndProjectsShowInFinder() {
        openAiWorkspace()
        let group = element("aiWorkspace.settingsGroup")
        XCTAssertTrue(group.appears(timeout: 10))
        XCTAssertFalse(element("aiWorkspace.project.agent-config").exists, "folded at first")
        XCTAssertTrue(element("aiWorkspace.project.shop-web").exists)
        element("aiWorkspace.project.shop-web").click()
        XCTAssertTrue(app.buttons["aiWorkspace.reveal"].appears(timeout: 5))
    }

    /// "All of Codex" in one check takes every Codex record that can be chosen; the one
    /// confirmation says conversations can't be resumed, Return never confirms and Escape cancels.
    func testAllOfAToolInOneCheckAndTheConfirmationCancelsWithEscape() {
        openAiWorkspace()
        let codex = app.checkBoxes["aiWorkspace.select.codex"]
        XCTAssertTrue(codex.appears(timeout: 10))
        XCTAssertEqual(codex.value as? Int, 0, "nothing is chosen at first")
        XCTAssertFalse(app.buttons["aiWorkspace.review"].isEnabled)
        codex.click()
        XCTAssertEqual(codex.value as? Int, 1)
        // 22 Codex sessions (one a subagent run); the one written just now stays out.
        let status = element("aiWorkspace.resultBar.status").value as? String
        XCTAssertTrue(status?.hasPrefix("21 selected · ") == true, String(describing: status))
        app.buttons["aiWorkspace.review"].click()
        let sheet = element("systemJunk.confirm.sheet")
        XCTAssertTrue(sheet.appears(timeout: 10))
        // The first note; sessions in use in the chosen projects are said in one after it.
        XCTAssertEqual(app.descendants(matching: .any).matching(identifier: "systemJunk.confirm.note.extra").firstMatch.value as? String,
                       "These conversations can’t be resumed afterwards.")
        XCTAssertTrue(element("systemJunk.confirm.note.trash").exists, "the Trash frees space only once emptied")
        app.typeKey(.return, modifierFlags: [])
        XCTAssertTrue(sheet.exists, "Return must not move anything")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(sheet.disappears(timeout: 5), "Escape cancels")
        XCTAssertEqual(codex.value as? Int, 1, "Cancel keeps the choice")
    }

    /// A session written in the last hour and a running editor's workspace show why they stay,
    /// and their checkboxes can't be checked.
    func testASessionWrittenJustNowAndARunningEditorCannotBeChosen() {
        openAiWorkspace()
        XCTAssertFalse(app.checkBoxes["aiWorkspace.select.vsCode"].appears(timeout: 10)
                       && app.checkBoxes["aiWorkspace.select.vsCode"].isEnabled, "VS Code is running in the fixture")
        let shop = element("aiWorkspace.project.shop-web")
        XCTAssertTrue(shop.appears(timeout: 10))
        shop.click()
        let blocked = app.staticTexts.matching(identifier: "aiWorkspace.session.blocked")
        XCTAssertTrue(blocked.firstMatch.appears(timeout: 5))
        let reasons = blocked.allElementsBoundByIndex.compactMap { $0.value as? String }
        XCTAssertTrue(reasons.contains("May be in use now"), "\(reasons)")
        XCTAssertTrue(reasons.contains { $0.hasPrefix("VS Code is running") }, "\(reasons)")
    }

    func testDevJunkLinkOpensDevJunk() {
        openAiWorkspace()
        let link = element("aiWorkspace.devJunk")
        XCTAssertTrue(link.appears(timeout: 10))
        link.click()
        XCTAssertTrue(app.buttons["sidebar.tool.devJunk"].appears(timeout: 10))
        XCTAssertTrue(app.buttons["sidebar.tool.devJunk"].isSelected
                      || app.descendants(matching: .any)["workspace.area.cleanup"].exists)
    }
}

/// Dev Junk › Projects on its synthetic fixture: no folder is read and nothing moves. Safe build
/// output is deleted at once; a "Check first" folder and one too large to delete at once go to
/// the Trash. The review says so and is the one confirmation.
final class DevProjectsFixtureUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        ["-uiTestDevProjectsFixture", "-uiTestProductShellWindow", "YES", "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
    }

    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier]
    }

    func testTheReviewSaysWhatIsDeletedAtOnceAndItsButtonCleansOnce() {
        _ = waitForMainWindow()
        let devJunk = element("sidebar.tool.devJunk")
        XCTAssertTrue(devJunk.appears(timeout: 10))
        devJunk.click()
        element("devJunk.mode").radioButtons.element(boundBy: 1).click()
        for project in ["shop-web", "api-server", "mobile-app"] {
            let card = element("devProjects.group.\(project)")
            XCTAssertTrue(card.appears(timeout: 10), project)
            card.checkBoxes.firstMatch.click()
        }
        let review = app.buttons["devProjects.review"]
        XCTAssertTrue(review.label.hasPrefix("Review · "), review.label)
        review.click()
        let move = app.buttons["devProjects.review.move"]
        XCTAssertTrue(move.appears(timeout: 10))
        // Two folders deleted at once, one Check first and one too large go to the Trash. The
        // button runs the cleanup itself: no ellipsis, no second confirmation.
        XCTAssertEqual(move.label, "Clean 4")
        XCTAssertEqual(element("devProjects.review.irreversible").value as? String, "Folders deleted at once can’t be put back.")
        let note = element("devProjects.review.note").value as? String ?? ""
        XCTAssertTrue(note.contains("go to the Trash"), note)
        let conclusion = element("cleanupResult.conclusion")
        app.typeKey(.return, modifierFlags: [])
        XCTAssertFalse(conclusion.appears(timeout: 2), "Return must not clean")
        XCTAssertTrue(move.exists, "the review stays open")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(move.disappears(timeout: 5), "Escape cancels the review")
        XCTAssertFalse(conclusion.exists, "Cancel cleans nothing")

        review.click()
        XCTAssertTrue(move.appears(timeout: 10))
        move.click()
        XCTAssertTrue(conclusion.appears(timeout: 10), "one click cleans, with no further alert")
    }
}

/// 12/1 defect 2-5 on the `results` fixture. shop-web holds six Claude Code records (claude-shop-0
/// written just now: in use), three Codex sessions and one Codex subagent run, and a VS Code
/// workspace (VS Code is running). One meaning of "session" on every screen; sessions listed
/// under their project; tool, project and session checks agree, mixed included.
final class AiWorkspaceSessionUITests: AiWorkspaceFixtureUITestCase {
    private var shop: XCUIElement { element("aiWorkspace.project.shop-web") }

    private func session(_ id: String) -> XCUIElement { element("aiWorkspace.session.\(id)") }

    private func state(_ box: XCUIElement) -> String { "\(box.value ?? "")" }

    /// A mixed checkbox reads -1 (AppKit's mixed state).
    private func isMixed(_ box: XCUIElement) -> Bool { ["-1", "2", "mixed"].contains(state(box).lowercased()) }

    private func expandShop() {
        XCTAssertTrue(shop.appears(timeout: 10))
        shop.staticTexts["shop-web"].click()
        XCTAssertTrue(session("codex-shop-1").appears(timeout: 5), "the project's name opens its session list")
    }

    func testAProjectListsItsSessionsWithToolDateSizeAndSorts() {
        openAiWorkspace()
        expandShop()
        let row = session("codex-shop-1")
        let words = (row.label + " " + "\(row.value ?? "")")
        XCTAssertTrue(words.contains("Codex"), words)
        XCTAssertTrue(words.contains("700 MB"), words)
        XCTAssertTrue(row.checkBoxes.firstMatch.exists, "each session has its own checkbox")
        XCTAssertTrue(session("codex-shop-sub").exists, "a subagent run is a session of its own")
        let sort = element("aiWorkspace.sessions.sort")
        XCTAssertTrue(sort.exists, "sessions sort by size or by date")
    }

    func testOneSessionChosenMakesProjectAndToolMixedAndConfirmsOne() {
        openAiWorkspace()
        expandShop()
        session("codex-shop-1").checkBoxes.firstMatch.click()
        XCTAssertTrue(isMixed(shop.checkBoxes.firstMatch), "project (−): \(state(shop.checkBoxes.firstMatch))")
        XCTAssertTrue(isMixed(app.checkBoxes["aiWorkspace.select.codex"]), "tool (−)")
        XCTAssertTrue((element("aiWorkspace.resultBar.status").value as? String ?? element("aiWorkspace.resultBar.status").label)
            .hasPrefix("1 selected"))
        app.buttons["aiWorkspace.review"].click()
        let sheet = element("systemJunk.confirm.sheet")
        XCTAssertTrue(sheet.appears(timeout: 10))
        let one = sheet.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", "Sessions: 1")).firstMatch
        XCTAssertTrue(one.exists, "the confirmation counts the one session")
        app.buttons["systemJunk.confirm.cancel"].click()
    }

    func testASessionInUseIsLockedAndLeftOutOfItsProject() {
        openAiWorkspace()
        expandShop()
        let busy = session("claude-shop-0")
        XCTAssertTrue(busy.descendants(matching: .any)["aiWorkspace.session.lock"].exists, "a lock on a session in use")
        XCTAssertTrue(busy.descendants(matching: .any)["aiWorkspace.session.lockReason"].exists, "and its reason")
        XCTAssertFalse(busy.checkBoxes.firstMatch.isEnabled, "it cannot be checked")
        shop.checkBoxes.firstMatch.click()
        XCTAssertEqual(state(busy.checkBoxes.firstMatch), "0", "checking the project leaves it out")
        let note = shop.descendants(matching: .any)["aiWorkspace.project.inUse"]
        XCTAssertTrue(note.exists, "the project says some are left out")
        XCTAssertTrue((note.value as? String ?? note.label).contains("in use"))
        app.buttons["aiWorkspace.review"].click()
        XCTAssertTrue(element("systemJunk.confirm.sheet").appears(timeout: 10))
        let sheet = element("systemJunk.confirm.sheet")
        XCTAssertTrue(sheet.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", "in use, left out", "in use, left out"))
            .firstMatch.exists, "the confirmation says it too")
        app.buttons["systemJunk.confirm.cancel"].click()
    }

    func testEveryScreenCountsTheSameSessions() {
        openAiWorkspace()
        expandShop()
        // The project checked: every selectable session (not the one in use, not VS Code while it runs).
        shop.checkBoxes.firstMatch.click()
        let status = element("aiWorkspace.resultBar.status")
        let footer = status.value as? String ?? status.label
        // 5 Claude Code + 3 Codex + 1 Codex subagent run.
        XCTAssertTrue(footer.hasPrefix("9 selected · "), footer)
        let size = String(footer.dropFirst("9 selected · ".count))
        let detail = app.scrollViews["aiWorkspace.detail"]
        XCTAssertTrue(detail.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", "Sessions: 4 ", "Sessions: 4 ")).firstMatch.exists,
                      "the detail counts Codex sessions as the list does (3 + 1 subagent run)")
        app.buttons["aiWorkspace.review"].click()
        let sheet = element("systemJunk.confirm.sheet")
        XCTAssertTrue(sheet.appears(timeout: 10))
        XCTAssertTrue(sheet.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", "Sessions: 4")).firstMatch.exists)
        XCTAssertTrue(sheet.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", "Sessions: 5")).firstMatch.exists)
        let freed = element("systemJunk.confirm.freed")
        XCTAssertTrue((freed.value as? String ?? freed.label).contains(size), "one size, one rounding: \(size)")
        app.buttons["systemJunk.confirm.cancel"].click()
    }
}

/// 12/1 defects 2-6 and 2-8 on the Projects fixture with the fixture folders: the fixture starts
/// scanned from Documents; Library holds legacy-tool (unused 400 days), prototype (120 days),
/// notes-app (changed 10 days ago) and emerald-demo (in use right now).
final class DevProjectsFolderAndPeriodUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        ["-uiTestDevProjectsFixture", "-uiTestFixtureFolders", "-uiTestProductShellWindow", "YES",
         "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
    }

    private func element(_ identifier: String) -> XCUIElement { app.descendants(matching: .any)[identifier] }

    private var scans: String { element("devProjects-fixture-scans").value as? String ?? "" }

    /// Library's projects on screen: scanned when the folder changed, or by Scan here, so the
    /// period checks below test the period alone.
    private func libraryScanned() {
        choose("Library", in: "devProjects.folder")
        let legacy = element("devProjects.group.legacy-tool")
        if !legacy.appears(timeout: 3) { app.buttons["devProjects.scan"].click() }
        XCTAssertTrue(legacy.appears(timeout: 10))
    }

    private func openProjects() {
        _ = waitForMainWindow()
        let devJunk = element("sidebar.tool.devJunk")
        XCTAssertTrue(devJunk.appears(timeout: 10))
        devJunk.click()
        element("devJunk.mode").radioButtons.element(boundBy: 1).click()
        XCTAssertTrue(element("devProjects.group.shop-web").appears(timeout: 10))
    }

    private func choose(_ title: String, in popup: String) {
        let menu = app.popUpButtons[popup]
        XCTAssertTrue(menu.appears(timeout: 5), popup)
        menu.click()
        // A folder reads "<name> — <where it is>"; a period is its name alone.
        let item = app.menuItems.matching(NSPredicate(format: "title == %@ OR title BEGINSWITH %@", title, title + " —")).firstMatch
        XCTAssertTrue(item.appears(timeout: 5), title)
        item.click()
    }

    func testTheFolderMenuNamesTheScannedFolder() {
        openProjects()
        XCTAssertTrue((app.popUpButtons["devProjects.folder"].value as? String ?? "").hasPrefix("Documents"),
                      "the menu shows the folder the results came from, never an empty bar: \(String(describing: app.popUpButtons["devProjects.folder"].value))")
        XCTAssertTrue(app.buttons["devProjects.scan"].isEnabled)
    }

    func testChangingTheFolderClearsAndScansIt() {
        openProjects()
        choose("Library", in: "devProjects.folder")
        XCTAssertTrue(element("devProjects.group.legacy-tool").appears(timeout: 10), "the new folder is scanned at once")
        XCTAssertFalse(element("devProjects.group.shop-web").exists, "the old folder's results are gone")
    }

    func testChangingThePeriodFiltersAgainWithoutScanning() {
        openProjects()
        libraryScanned()
        let before = scans
        XCTAssertFalse(element("devProjects.group.prototype").exists, "used 120 days ago: hidden at 6 months")
        choose("3 months", in: "devProjects.stale")
        XCTAssertTrue(element("devProjects.group.prototype").appears(timeout: 2), "shown at once for 3 months")
        XCTAssertEqual(scans, before, "no new scan for a period change")
    }

    func testRecentProjectsCanBeShownAndTheInUseOneIsNamed() {
        openProjects()
        libraryScanned()
        let inUse = app.staticTexts["In use, skipped (1): emerald-demo"]
        XCTAssertTrue(inUse.exists, "the project skipped as in use is named")
        // A link-style button.
        let showRecent = app.descendants(matching: .any).matching(identifier: "devProjects.showRecent").firstMatch
        XCTAssertTrue(showRecent.exists, "a real control shows recently changed projects")
        let before = scans
        showRecent.click()
        XCTAssertTrue(element("devProjects.group.notes-app").appears(timeout: 2))
        XCTAssertEqual(scans, before)
    }

    func testTheProjectsTabHasItsOwnSubtitle() {
        openProjects()
        let caches = app.staticTexts["Review developer caches in folders you choose."]
        XCTAssertFalse(caches.exists, "the Projects tab says what Projects does")
    }
}

/// 2-8: with no saved folder at all, Projects shows no empty folder bar.
final class DevProjectsNoFolderUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        ["-uiTestFixtureFolders", "-uiTestFixtureFoldersEmpty", "-uiTestProductShellWindow", "YES",
         "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
    }

    func testNoEmptyFolderBarWithoutFolders() {
        _ = waitForMainWindow()
        let devJunk = app.descendants(matching: .any)["sidebar.tool.devJunk"]
        XCTAssertTrue(devJunk.appears(timeout: 10))
        devJunk.click()
        app.descendants(matching: .any)["devJunk.mode"].radioButtons.element(boundBy: 1).click()
        XCTAssertTrue(app.buttons["devProjects.chooseFolder.primary"].appears(timeout: 10))
        let menu = app.popUpButtons["devProjects.folder"]
        XCTAssertFalse(menu.exists && (menu.value as? String ?? "").trimmingCharacters(in: .whitespaces).isEmpty,
                       "no blank folder menu")
        XCTAssertFalse(menu.exists, "nothing to choose from: only Choose Folder")
    }
}

/// Measurement for the stage45 report (12/1 defect 2-5): 1,000 sessions listed under one project,
/// scrolled down and back by the DEBUG frame probe for 8 s; the probe writes frame-probe.txt in the
/// app's temporary folder. Nothing is asserted here: the numbers go to the report.
final class AiWorkspaceManySessionsScrollUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        ["-uiTestAiWorkspaceFixture", "manySessions", "-uiTestOpenTool", "aiWorkspace",
         "-uiTestFrameProbe", "6,9", "-uiTestProbeScroll", "40", "-uiTestProductShellWindow", "YES",
         "-AppleLanguages", "(en)", "-AppleLocale", "en_US"]
    }

    func testAThousandSessionsScroll() {
        _ = waitForMainWindow()
        let row = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH %@", "aiWorkspace.session.codex-big-")).firstMatch
        XCTAssertTrue(row.appears(timeout: 15), "the 1,000 sessions are listed")
        // From 6 s to 15 s after launch the probe scrolls the list down 40 pt a frame and back up,
        // recording each frame; nothing else touches the app meanwhile.
        _ = XCTWaiter.wait(for: [XCTestExpectation(description: "probe window")], timeout: 16)
    }
}
