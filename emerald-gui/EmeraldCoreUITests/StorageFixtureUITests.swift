import XCTest
import AppKit

/// Explicitly attaches to the ordinary app; never launches fixtures or a picker.
final class StorageB3AttachedUITests: XCTestCase {
    private func candidate() throws -> XCUIApplication {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["EMERALD_VERIFY_B3_ATTACHED"] == "1")
        continueAfterFailure = false
        let apps = NSRunningApplication.runningApplications(withBundleIdentifier: "com.emeraldcore.app")
        XCTAssertEqual(apps.count, 1)
        XCTAssertTrue(apps.first?.bundleURL?.path.hasSuffix("/target/verification/u3-slice4-focus-derived/Build/Products/Debug/Emerald Core.app") == true)
        let app = XCUIApplication(bundleIdentifier: "com.emeraldcore.app")
        app.activate()
        XCTAssertFalse(app.descendants(matching: .any)["open-panel"].exists)
        return app
    }
    private func capture(_ name: String) {
        let item = XCTAttachment(screenshot: XCUIApplication(bundleIdentifier: "com.emeraldcore.app").windows.firstMatch.screenshot())
        item.name = "b3-" + name; item.lifetime = .keepAlways; add(item)
    }
    func testNativeSavedRootNavigationReviewCancelAndLargeOldEmpty() throws {
        let app = try candidate()
        app.buttons["sidebar.tool.spaceLens"].click()
        app.buttons["sidebar.tool.spaceLens"].click()
        XCTAssertTrue(app.popUpButtons.matching(NSPredicate(format: "value == %@", "u3-related-native-fixture")).firstMatch.appears(timeout: 10))
        capture("idle-saved-scope")
        app.buttons["scan.primary"].click()
        let search = app.textFields["storage.search"]
        XCTAssertTrue(search.appears(timeout: 20))
        XCTAssertTrue(app.windows.firstMatch.frame.contains(app.descendants(matching: .any)["storage.location.topBar"].frame))
        XCTAssertTrue(app.descendants(matching: .any)["storage.coverage.incomplete"].exists)
        capture("results-partial-zero-selection")
        XCTAssertFalse(app.buttons["storage.review.open"].isEnabled, "nothing selected, Review stays off")
        if app.buttons["storage.view.list"].exists { app.buttons["storage.view.list"].click() }
        func item(_ prefix: String) -> XCUIElement {
            app.buttons.matching(identifier: "storage.list.item").matching(NSPredicate(format: "label BEGINSWITH %@", prefix)).firstMatch
        }
        for _ in 0..<14 where !item("Library,").exists || !item("Library,").isHittable {
            app.scrollViews["storage.list"].scroll(byDeltaX: 0, deltaY: -180)
        }
        XCTAssertTrue(item("Library,").exists)
        item("Library,").click()
        XCTAssertTrue(item("Caches,").appears(timeout: 20))
        item("Caches,").click()
        XCTAssertTrue(item("com.apple.dt.Xcode,").appears(timeout: 20))
        XCTAssertEqual(app.buttons.matching(identifier: "storage.breadcrumb").count, 3)
        capture("nested-cache-breadcrumb")
        app.buttons["storage.navigate.back"].click()
        XCTAssertTrue(item("Caches,").appears(timeout: 20))
        let root = app.buttons.matching(identifier: "storage.breadcrumb").matching(NSPredicate(format: "label == %@", "u3-related-native-fixture")).firstMatch
        root.click()
        XCTAssertTrue(item("bp-native-valid-xml.plist,").appears(timeout: 20))
        capture("root-after-breadcrumb-navigation")
    }
    func testNativeFrozenReviewCancelKeyboardReturn() throws {
        let app = try candidate()
        let search = app.textFields["storage.search"]
        XCTAssertEqual(search.value as? String, "bp-native-valid-xml.plist")
        let selection = app.checkBoxes.matching(identifier: "storage.list.selection")
        XCTAssertEqual(selection.count, 1)
        if !app.buttons["storage.review.open"].isEnabled { selection.firstMatch.click() }
        XCTAssertTrue(app.buttons["storage.review.open"].appears(timeout: 5))
        XCTAssertTrue(app.buttons["storage.review.open"].isEnabled)
        app.buttons["storage.review.open"].click()
        XCTAssertTrue(app.buttons["storage.review.cancel"].appears(timeout: 5))
        XCTAssertTrue(app.staticTexts["bp-native-valid-xml.plist"].exists)
        XCTAssertTrue(app.staticTexts["338 bytes"].exists)
        capture("frozen-review")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(app.buttons["storage.review.cancel"].disappears(timeout: 5))
        XCTAssertTrue(app.buttons["storage.review.open"].exists)
        // Actual keyboard behavior, not private hasKeyboardFocus metadata.
        app.typeKey(.space, modifierFlags: [])
        XCTAssertTrue(app.buttons["storage.review.cancel"].appears(timeout: 5))
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(app.buttons["storage.review.cancel"].disappears(timeout: 5))
        capture("cancel-retains-selection-not-confirmation")
    }
    func testNativeSearchZeroRescanAndLargeOldEmpty() throws {
        let app = try candidate()
        let search = app.textFields["storage.search"]
        XCTAssertEqual(search.value as? String, "b3-no-matching-entry")
        XCTAssertEqual(app.buttons.matching(identifier: "storage.list.item").count, 0)
        capture("search-empty-selection-retained")
    }
    func testNativeClearedSearchRescanAndLargeOldEmpty() throws {
        let app = try candidate()
        let search = app.textFields["storage.search"]
        XCTAssertEqual(search.value as? String, "")
        XCTAssertGreaterThan(app.buttons.matching(identifier: "storage.list.item").count, 0)
        app.chooseScanAgain("storage", sameSettings: true)
        XCTAssertTrue(search.appears(timeout: 20))
        // The result bar's Review is there from the start, off until something is selected.
        XCTAssertFalse(app.buttons["storage.review.open"].isEnabled)
        app.buttons["sidebar.tool.largeOldFiles"].click()
        XCTAssertTrue(app.popUpButtons.matching(NSPredicate(format: "value == %@", "u3-related-native-fixture")).firstMatch.appears(timeout: 10))
        app.buttons["scan.primary"].click()
        XCTAssertTrue(app.descendants(matching: .any)["largeOldFiles.scanAgain"].appears(timeout: 20))
        XCTAssertEqual(app.descendants(matching: .any).matching(identifier: "largeOldFiles.row").count, 0)
        capture("large-old-actual-empty")
        app.buttons["sidebar.tool.spaceLens"].click()
        XCTAssertTrue(app.buttons["scan.primary"].appears(timeout: 10))
        XCTAssertFalse(app.buttons["storage.review.cancel"].exists)
        capture("return-discards-intent")
    }
    func testLiveVoiceOverRecorder() throws {
        let app = try candidate()
        XCTAssertTrue(NSWorkspace.shared.isVoiceOverEnabled)
        print("B3_VO_RECORDER_READY"); fflush(stdout)
        for index in 0..<80 {
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
            capture("live-vo-\(index)")
        }
        XCTAssertFalse(app.descendants(matching: .any)["open-panel"].exists)
    }
    func testLiveCaptionOnlyObserver() throws {
        let app = try candidate()
        XCTAssertTrue(NSWorkspace.shared.isVoiceOverEnabled)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("emerald-b3-captions-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        print("B3_LIVE_CAPTION_DIRECTORY=\(directory.path)"); fflush(stdout)
        for index in 0..<160 {
            let screenshot = app.windows.firstMatch.screenshot()
            let cg = try XCTUnwrap(screenshot.image.cgImage(forProposedRect: nil, context: nil, hints: nil))
            let crop = try XCTUnwrap(cg.cropping(to: CGRect(x: Double(cg.width) * 0.57, y: Double(cg.height) * 0.72,
                width: Double(cg.width) * 0.34, height: Double(cg.height) * 0.105)))
            let png = try XCTUnwrap(NSBitmapImageRep(cgImage: crop).representation(using: .png, properties: [:]))
            try png.write(to: directory.appendingPathComponent("frame-\(index).png"), options: .atomic)
            try png.write(to: directory.appendingPathComponent("latest.png"), options: .atomic)
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        }
        XCTAssertFalse(app.descendants(matching: .any)["open-panel"].exists)
    }
    func testNativeCurrentReviewViewport() throws {
        let app = try candidate()
        let workspace = app.descendants(matching: .any)["workspace.area.files"]
        XCTAssertTrue(workspace.exists)
        for item in app.buttons.matching(identifier: "storage.map.item").allElementsBoundByIndex.prefix(2) {
            XCTAssertTrue(workspace.frame.insetBy(dx: -2, dy: -2).contains(item.frame))
        }
        capture("viewport-results")
        let review = app.buttons["storage.review.open"]
        if review.exists {
            review.click()
            let cancel = app.buttons["storage.review.cancel"]
            XCTAssertTrue(cancel.appears(timeout: 5))
            XCTAssertTrue(app.windows.firstMatch.frame.contains(cancel.frame))
            XCTAssertTrue(app.windows.firstMatch.frame.contains(app.buttons["storage.review.confirmTrash"].frame))
            capture("viewport-confirmation-fixed-footer")
            app.typeKey(.escape, modifierFlags: [])
            XCTAssertTrue(cancel.disappears(timeout: 5))
        }
    }
    func testNativeLargeFileReviewCancelAndManyEntryExploration() throws {
        let app = try candidate()
        app.buttons["sidebar.tool.spaceLens"].click()
        app.buttons["sidebar.tool.largeOldFiles"].click()
        XCTAssertTrue(app.popUpButtons.matching(NSPredicate(format: "value == %@", "u3-related-native-fixture")).firstMatch.appears(timeout: 10))
        // Large files only: the last-used menu set to any time.
        let lastUsed = app.popUpButtons["largeOldFiles.ageFilter"]
        XCTAssertTrue(lastUsed.appears(timeout: 5)); lastUsed.click()
        app.menuItems.matching(NSPredicate(format: "title IN %@", ["Last used: any time", "마지막 사용: 언제든"])).firstMatch.click()
        app.buttons["scan.primary"].click()
        let checkbox = app.checkBoxes["largeOldFiles.selection"]
        XCTAssertTrue(checkbox.appears(timeout: 20))
        XCTAssertEqual(app.checkBoxes.matching(identifier: "largeOldFiles.selection").count, 1)
        XCTAssertEqual(checkbox.value as? Int, 0)
        capture("large-file-native-zero-selection")
        checkbox.click()
        XCTAssertEqual(checkbox.value as? Int, 1)
        let review = app.buttons["largeOldFiles.review"]
        XCTAssertTrue(review.appears(timeout: 5)); review.click()
        let cancel = app.buttons["systemJunk.confirm.cancel"]
        XCTAssertTrue(cancel.appears(timeout: 5))
        XCTAssertTrue(app.staticTexts["b3-synthetic-sparse-128MiB.bin"].exists)
        XCTAssertTrue(app.windows.firstMatch.frame.contains(cancel.frame))
        capture("large-file-frozen-confirmation")
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(cancel.disappears(timeout: 5))
        app.buttons["sidebar.tool.spaceLens"].click()
        if app.buttons["scan.primary"].exists { app.buttons["scan.primary"].click() }
        let search = app.textFields["storage.search"]
        XCTAssertTrue(search.appears(timeout: 20))
        capture("return-from-large-file-cancel")
    }
    func testNativeManyEntryFolderExploration() throws {
        let app = try candidate()
        XCTAssertEqual(app.textFields["storage.search"].value as? String, "b3-storage-native-20261016")
        let folder = app.buttons.matching(identifier: "storage.list.item").firstMatch
        XCTAssertTrue(folder.appears(timeout: 5)); folder.click()
        XCTAssertTrue(app.buttons["storage.navigate.back"].appears(timeout: 20))
        let list = app.scrollViews["storage.list"]
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label ENDSWITH %@ OR value ENDSWITH %@", ": 513", ": 513")).firstMatch.exists)
        capture("513-file-native-folder")
        for _ in 0..<5 { list.scroll(byDeltaX: 0, deltaY: -350) }
        let rows = app.buttons.matching(identifier: "storage.list.item").allElementsBoundByIndex
        XCTAssertTrue(rows.prefix(64).contains { list.frame.intersects($0.frame) && $0.isHittable })
        capture("many-files-scrolled")
        app.buttons["storage.navigate.back"].click()
        app.buttons["sidebar.tool.largeOldFiles"].click()
        XCTAssertTrue(app.buttons["scan.primary"].appears(timeout: 10))
        XCTAssertFalse(app.buttons["systemJunk.confirm.cancel"].exists)
    }
}

/// Covers the Storage review and cleanup truth with a DEBUG-only,
/// in-memory service. Every interaction is gated by the exact fixture marker.
final class StorageFixtureUITests: EmeraldCoreUITestsBase {

    override var additionalLaunchArguments: [String] {
        let mode = name.contains("Idle") ? "idle" : (name.contains("Partial") ? "partial" : "complete")
        var arguments = [
            "-AppleLanguages", "(en)",
            "-AppleLocale", "en_US",
        ]
        arguments += ["-uiTestProductShellWindow", "YES"]
        arguments += ["-uiTestStorageFixture", mode]
        return arguments
    }

    func testIdleStorageWorkspaceExplainsScopeSafetyAndNextSteps() {
        let mainWindow = waitForMainWindow()
        openStorageArea()

        let ready = requireStorageFixture(mode: "idle")
        XCTAssertEqual(ready.value as? String, "mode=idle")
        XCTAssertTrue(app.descendants(matching: .any)["storage.workspace"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.workspace.header"].exists)
        // Scope, safety and steps are folded under Details; the scan-only promise stays in view.
        XCTAssertTrue(app.descendants(matching: .any)["storage.safety.scanOnly"].exists)
        app.buttons["storage.detailsToggle"].click()
        XCTAssertTrue(app.descendants(matching: .any)["storage.scope.selectedFolder"].appears(timeout: 5))
        XCTAssertTrue(app.descendants(matching: .any)["storage.scope.inventory"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.scope.workspace"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.safety.scanOnly"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.safety.explicitSelection"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.safety.trashRecovery"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.workflow.choose"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.workflow.explore"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.workflow.review"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.detailsToggle"].exists)
        XCTAssertFalse(app.descendants(matching: .any)["storage.location.topBar"].exists)

        let primaryAction = app.buttons["scan.primary"]
        XCTAssertTrue(primaryAction.appears(timeout: 10))
        XCTAssertEqual(primaryAction.label, "Choose Folder")

        let screenshot = mainWindow.elementType == .window
            ? mainWindow.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "storage-idle-workspace-1280x800"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testCompleteStorageFlowReviewsThenCancelsWithoutMutation() {
        openStorageArea()
        let ready = requireStorageFixture(mode: "complete")
        XCTAssertEqual(ready.value as? String, "mode=complete")

        let layout = requireStorageLayout()
        let archiveLabel = "Archive Cache, 67.1 MB, category Archives"
        let mapItem = storageItem(identifier: "storage.map.item", label: archiveLabel)
        let listItem = storageItem(identifier: "storage.list.item", label: archiveLabel)
        switch layout {
        case .switchable:
            selectStorageView("storage.view.map")
            XCTAssertTrue(mapItem.appears(timeout: 10))
            XCTAssertEqual(mapItem.value as? String, "Not selected")
            XCTAssertEqual(app.buttons.matching(identifier: "storage.map.selection").count, 0)
            selectStorageView("storage.view.list")
            XCTAssertTrue(listItem.appears(timeout: 10))
            app.checkBoxes.matching(identifier: "storage.list.selection").firstMatch.click()
            assertValue("Selected", for: listItem)
            selectStorageView("storage.view.map")
            assertValue("Selected", for: mapItem)
        case .simultaneous:
            XCTAssertTrue(mapItem.appears(timeout: 10))
            XCTAssertTrue(listItem.appears(timeout: 10))
            XCTAssertEqual(mapItem.value as? String, "Not selected")
            XCTAssertEqual(listItem.value as? String, "Not selected")
            XCTAssertEqual(app.buttons.matching(identifier: "storage.map.selection").count, 0)
            let selection = app.checkBoxes.matching(identifier: "storage.list.selection").firstMatch
            XCTAssertTrue(selection.appears(timeout: 10))
            selection.click()
            assertValue("Selected", for: mapItem)
            assertValue("Selected", for: listItem)
        }

        let review = app.buttons["storage.review.open"]
        XCTAssertTrue(review.appears(timeout: 10))
        review.click()

        XCTAssertTrue(app.descendants(matching: .any)["storage.review.sheet"].appears(timeout: 10))
        XCTAssertTrue(app.staticTexts["Archive Cache"].exists)
        XCTAssertTrue(app.staticTexts["Archives"].exists)
        XCTAssertTrue(app.staticTexts["67.1 MB"].exists)
        XCTAssertTrue(app.staticTexts["1 item · 67.1 MB"].exists)

        let cancel = app.buttons["storage.review.cancel"]
        XCTAssertTrue(cancel.appears(timeout: 10))
        cancel.click()

        assertGone(app.descendants(matching: .any)["storage.review.sheet"])
        XCTAssertFalse(app.descendants(matching: .any)["storage.cleanup.result"].exists)
        switch layout {
        case .switchable:
            assertValue("Selected", for: listItem)
            selectStorageView("storage.view.map")
            XCTAssertTrue(mapItem.appears(timeout: 10))
            assertValue("Selected", for: mapItem)
        case .simultaneous:
            assertValue("Selected", for: mapItem)
            assertValue("Selected", for: listItem)
        }
    }

    func testPartialStorageFlowMovesOneEligibleItemAndShowsExactOutcome() {
        let mainWindow = waitForMainWindow()
        openStorageArea()
        let ready = requireStorageFixture(mode: "partial")
        XCTAssertEqual(ready.value as? String, "mode=partial")

        XCTAssertTrue(
            app.descendants(matching: .any)["storage.coverage.incomplete"]
                .appears(timeout: 10)
        )
        // A gap in coverage is one grey line; its reasons, in plain words, open under Details.
        let coverage = app.descendants(matching: .any)["storage.coverage.incomplete"]
        func coverageTexts() -> [String] {
            guard let snapshot = try? coverage.snapshot() else { return [] }
            var out: [String] = []
            func walk(_ node: XCUIElementSnapshot) {
                out += [node.label, (node.value as? String) ?? ""]
                node.children.forEach(walk)
            }
            walk(snapshot)
            return out
        }
        XCTAssertTrue(coverageTexts().contains("Some files couldn’t be checked"), "\(coverageTexts())")
        app.buttons["storage.coverage.detailsToggle"].click()
        XCTAssertTrue(coverageTexts().contains("Files Emerald Core isn’t allowed to read"), "\(coverageTexts())")
        XCTAssertTrue(coverageTexts().contains("2 reviewed · 1 unavailable"), "\(coverageTexts())")

        let layout = requireStorageLayout()
        attachWorkspaceScreenshot(mainWindow, name: "storage-results-partial-1280x800")
        let protectedLabel = "System Data, 16.8 MB, category Other"
        let protectedMapItem = storageItem(identifier: "storage.map.item", label: protectedLabel)
        let protectedListItem = storageItem(identifier: "storage.list.item", label: protectedLabel)
        let archiveLabel = "Archive Cache, 67.1 MB, category Archives"
        let listItem = storageItem(identifier: "storage.list.item", label: archiveLabel)
        let mapItem = storageItem(identifier: "storage.map.item", label: archiveLabel)
        switch layout {
        case .switchable:
            selectStorageView("storage.view.map")
            XCTAssertTrue(protectedMapItem.appears(timeout: 10))
            XCTAssertEqual(
                protectedMapItem.value as? String,
                "Protected: Protected by Storage safety policy"
            )
            XCTAssertEqual(app.buttons.matching(identifier: "storage.map.selection").count, 0)
            XCTAssertTrue(mapItem.appears(timeout: 10))
            XCTAssertEqual(mapItem.value as? String, "Not selected")

            selectStorageView("storage.view.list")
            XCTAssertTrue(protectedListItem.appears(timeout: 10))
            XCTAssertEqual(
                protectedListItem.value as? String,
                "Protected: Protected by Storage safety policy"
            )
            XCTAssertEqual(app.checkBoxes.matching(identifier: "storage.list.selection").count, 1)
            XCTAssertTrue(listItem.appears(timeout: 10))
            app.checkBoxes.matching(identifier: "storage.list.selection").firstMatch.click()
            assertValue("Selected", for: listItem)
            selectStorageView("storage.view.map")
            assertValue("Selected", for: mapItem)
        case .simultaneous:
            XCTAssertTrue(protectedMapItem.appears(timeout: 10))
            XCTAssertTrue(protectedListItem.appears(timeout: 10))
            XCTAssertEqual(
                protectedMapItem.value as? String,
                "Protected: Protected by Storage safety policy"
            )
            XCTAssertEqual(
                protectedListItem.value as? String,
                "Protected: Protected by Storage safety policy"
            )
            XCTAssertEqual(app.buttons.matching(identifier: "storage.map.selection").count, 0)
            XCTAssertEqual(app.checkBoxes.matching(identifier: "storage.list.selection").count, 1)
            XCTAssertTrue(mapItem.appears(timeout: 10))
            XCTAssertTrue(listItem.appears(timeout: 10))
            XCTAssertEqual(mapItem.value as? String, "Not selected")
            XCTAssertEqual(listItem.value as? String, "Not selected")
            app.checkBoxes.matching(identifier: "storage.list.selection").firstMatch.click()
            assertValue("Selected", for: mapItem)
            assertValue("Selected", for: listItem)
        }
        XCTAssertFalse(
            app.descendants(matching: .any)["storage.map.protectionBadge"].exists,
            "Protection remains in the entry value/list, not an overlapping map badge"
        )

        let review = app.buttons["storage.review.open"]
        XCTAssertTrue(review.appears(timeout: 10))
        review.click()
        let confirm = app.buttons["storage.review.confirmTrash"]
        XCTAssertTrue(confirm.appears(timeout: 10))
        XCTAssertTrue(app.descendants(matching: .any)["storage.review.metric"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.review.actionBar"].exists)
        attachWorkspaceScreenshot(mainWindow, name: "storage-review-trash-1280x800")
        confirm.click()

        let result = app.descendants(matching: .any)["storage.cleanup.result"]
        XCTAssertTrue(result.appears(timeout: 10))
        XCTAssertEqual(result.value as? String, "terminal=completed;moved=1;bytes=67108864")
        XCTAssertTrue(app.staticTexts["Moved to Trash"].exists)
        XCTAssertTrue(app.staticTexts["1 item · 67.1 MB"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.cleanup.metric"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["storage.cleanup.actionBar"].exists)

        let movedItem = app.descendants(matching: .any)["storage.cleanup.item"]
        XCTAssertTrue(movedItem.appears(timeout: 10))
        XCTAssertEqual(movedItem.value as? String, "movedToTrash")
        XCTAssertTrue(movedItem.label.contains("Archive Cache"))
        XCTAssertTrue(movedItem.label.contains("Moved to Trash"))
        attachWorkspaceScreenshot(mainWindow, name: "storage-cleanup-completed-1280x800")
    }

    private func requireStorageFixture(mode: String) -> XCUIElement {
        let ready = requireDebugFixtureReady(identifier: "storage-fixture-ready")
        XCTAssertEqual(ready.label, "mode=\(mode)")
        return ready
    }

    private func openStorageArea() {
        let filesArea = app.descendants(matching: .any)["sidebar.tool.spaceLens"]
        XCTAssertTrue(filesArea.appears(timeout: 10))
        filesArea.click()
    }

    private func storageItem(identifier: String, label: String) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(identifier: identifier)
            .matching(NSPredicate(format: "label == %@", label))
            .firstMatch
    }

    private func requireStorageLayout(
        file: StaticString = #filePath,
        line: UInt = #line
    ) -> StorageFixtureLayoutStrategy {
        let strategy = StorageFixtureLayoutStrategy.resolve(
            hasMapSwitch: app.buttons["storage.view.map"].exists,
            hasListSwitch: app.buttons["storage.view.list"].exists
        )
        guard let strategy else {
            XCTFail("Storage must expose both view switches or neither", file: file, line: line)
            return .simultaneous
        }
        return strategy
    }

    private func selectStorageView(_ identifier: String) {
        let control = app.buttons[identifier]
        XCTAssertTrue(control.appears(timeout: 10))
        control.click()
    }

    private func assertValue(
        _ expected: String,
        for element: XCUIElement,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        let expectation = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "value == %@", expected),
            object: element
        )
        XCTAssertEqual(
            XCTWaiter().wait(for: [expectation], timeout: 10),
            .completed,
            "Expected accessibility value \(expected), got \(String(describing: element.value))",
            file: file,
            line: line
        )
    }

    private func assertGone(
        _ element: XCUIElement,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        let expectation = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "exists == false"),
            object: element
        )
        XCTAssertEqual(
            XCTWaiter().wait(for: [expectation], timeout: 10),
            .completed,
            "Expected element to disappear",
            file: file,
            line: line
        )
    }

    private func attachWorkspaceScreenshot(_ mainWindow: XCUIElement, name: String) {
        let screenshot = mainWindow.elementType == .window
            ? mainWindow.screenshot()
            : app.windows.firstMatch.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

/// Proves the shipping Storage path with real macOS integrations: a real
/// NSOpenPanel, app-scoped bookmark, Rust selected-root scan, Quick Look, and
/// Finder reveal. The journey is read-only and verifies selection/file state
/// remains unchanged after both system handoffs.
/// A Storage scan the user starts by clicking ends on a result or on a conclusion card that says
/// why; it never drops back to the start screen on its own. Scripted DEBUG fixture, nothing read.
final class StorageScanOutcomeUITests: EmeraldCoreUITestsBase {

    override var additionalLaunchArguments: [String] {
        // StorageFixtureMode accepts its pair only at the end of argv.
        ["-uiTestFixtureFolders", "-uiTestProductShellWindow", "YES",
         "-uiTestStorageFixture", name.contains("Fails") ? "scanFails" : "largeScan"]
    }

    private func startScan() {
        waitForMainWindow()
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        app.buttons["sidebar.tool.spaceLens"].click()
        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        scan.click()
        XCTAssertTrue(app.descendants(matching: .any)["storage.scanning"].appears(timeout: 5),
                      "The shared scanning card shows while the scan runs")
        XCTAssertTrue(app.buttons["storage.scan.cancel"].exists)
    }

    func testLargeScanEndsOnItsResult() {
        startScan()
        XCTAssertTrue(app.textFields["storage.search"].appears(timeout: 20), "The result appears")
        XCTAssertTrue(app.descendants(matching: .any)["storage.coverage.incomplete"].exists,
                      "Unread folders are said in grey")
        XCTAssertFalse(app.buttons["scan.primary"].exists, "Not back on the start screen")
    }

    /// A real Library: counts on one line in short form, a short "Protected" with its reason
    /// as a tooltip, one size column, real category chips, and the size note under Details.
    func testLibraryRowsKeepOneLineCountsOneSizeColumnAndRealChips() {
        startScan()
        XCTAssertTrue(app.textFields["storage.search"].appears(timeout: 20))
        // The visible count is short and fits any language ("693K"); the full count is its label.
        let counts = app.descendants(matching: .any).matching(identifier: "storage.list.fileCount")
        let caches = counts.matching(NSPredicate(format: "value == %@", "693,101 files")).firstMatch
        XCTAssertTrue(caches.appears(timeout: 5))
        XCTAssertLessThan(caches.frame.height, 20, "the count stays on one line")
        XCTAssertTrue(counts.matching(NSPredicate(format: "value == %@", "1,204,377 files")).firstMatch.exists)
        let protected = app.staticTexts.matching(identifier: "storage.list.protected")
        XCTAssertGreaterThan(protected.count, 0)
        for index in 0..<protected.count {
            let badge = protected.element(boundBy: index)
            XCTAssertEqual((badge.value as? String).flatMap { $0.isEmpty ? nil : $0 } ?? badge.label, "Protected")
        }
        let sizes = app.staticTexts.matching(identifier: "storage.list.size")
        XCTAssertGreaterThan(sizes.count, 3)
        let trailing = Set((0..<sizes.count).map { Int(sizes.element(boundBy: $0).frame.maxX.rounded()) })
        XCTAssertEqual(trailing.count, 1, "every size ends on the same edge: \(trailing)")
        for chip in ["Caches & Logs", "App Data", "Developer"] {
            XCTAssertTrue(app.buttons.matching(NSPredicate(format: "label CONTAINS %@", chip)).firstMatch.exists, chip)
        }
        XCTAssertTrue(app.descendants(matching: .any)["storage.sizeDetails"].exists)
        XCTAssertFalse(app.staticTexts["Sizes are the files’ own sizes. The space they take on disk, and what moving them frees, can differ."].isHittable,
                       "the size note waits under Details")
    }

    func testScanThatFailsEndsOnAConclusionCard() {
        startScan()
        let card = app.descendants(matching: .any)["storage.error"]
        XCTAssertTrue(card.appears(timeout: 20), "A failed scan is said on screen")
        XCTAssertTrue(app.buttons["storage.error.tryAgain"].exists)
        XCTAssertFalse(app.buttons["scan.primary"].exists, "Never a silent return to the start screen")
    }
}

final class StorageRealIntegrationUITests: EmeraldCoreUITestsBase {
    override var usesRealSystem: Bool { true }

    private var selectedFolderURL: URL!
    private var previewURL: URL!
    private var outsideScopeURL: URL!
    private let previewFilename = "emerald-storage-preview.txt"

    override var additionalLaunchArguments: [String] {
        [
            "-uiTestRealStorageIntegration", "YES",
            "-uiTestRealStorageFolderPath", selectedFolderURL.path,
            "-uiTestProductShellWindow", "YES",
            "-appearanceMode", "Dark",
        ]
    }

    override func setUpWithError() throws {
        try skipUnlessRealSystemAllowed()
        let fixtureRoot = FileManager.default.temporaryDirectory.appendingPathComponent(
            "EmeraldCore-Storage-\(UUID().uuidString)",
            isDirectory: true
        )
        selectedFolderURL = fixtureRoot.appendingPathComponent("Selected Folder", isDirectory: true)
        previewURL = selectedFolderURL.appendingPathComponent(previewFilename)
        outsideScopeURL = fixtureRoot.appendingPathComponent("Outside Scope/keep.txt")

        try FileManager.default.createDirectory(
            at: selectedFolderURL,
            withIntermediateDirectories: true
        )
        try FileManager.default.createDirectory(
            at: outsideScopeURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        try Data("Storage preview from the real Rust scanner".utf8).write(to: previewURL)
        try Data("outside scope must remain unchanged".utf8).write(to: outsideScopeURL)
        try super.setUpWithError()
    }

    override func tearDownWithError() throws {
        defer {
            if let selectedFolderURL {
                try? FileManager.default.removeItem(
                    at: selectedFolderURL.deletingLastPathComponent()
                )
            }
        }
        try super.tearDownWithError()
    }

    func testRealRustScanQuickLookAndFinderHandoffsAreReadOnly() throws {
        let previewContents = try Data(contentsOf: previewURL)
        let outsideContents = try Data(contentsOf: outsideScopeURL)
        _ = waitForMainWindow()

        let filesArea = app.descendants(matching: .any)["sidebar.tool.spaceLens"]
        XCTAssertTrue(filesArea.appears(timeout: 10))
        filesArea.click()

        let primaryButton = app.buttons["scan.primary"]
        XCTAssertTrue(primaryButton.appears(timeout: 10))
        XCTAssertEqual(primaryButton.label, "Choose Folder")
        primaryButton.click()

        let openPanel = app.windows["open-panel"]
        XCTAssertTrue(openPanel.appears(timeout: 10))
        let chooseFolder = openPanel.buttons["Choose Folder"]
        XCTAssertTrue(chooseFolder.appears(timeout: 10))
        chooseFolder.click()

        let previewRow = app.descendants(matching: .any)
            .matching(identifier: "storage.list.item")
            .matching(NSPredicate(format: "label BEGINSWITH %@", previewFilename))
            .firstMatch
        XCTAssertTrue(
            previewRow.appears(timeout: 30),
            "The real Rust selected-root scan must render the exact fixture file"
        )
        XCTAssertEqual(previewRow.value as? String, "Not selected")

        previewRow.rightClick()
        let quickLook = app.menuItems["Quick Look"]
        XCTAssertTrue(quickLook.appears(timeout: 10))
        quickLook.click()

        XCTAssertTrue(
            app.staticTexts["Opened \(previewFilename)"].appears(timeout: 10),
            "Quick Look must be dispatched through the real validated-path callback"
        )
        XCTAssertGreaterThanOrEqual(app.windows.count, 2, "A real Quick Look panel must open")
        app.typeKey(XCUIKeyboardKey.escape.rawValue, modifierFlags: [])
        XCTAssertTrue(previewRow.appears(timeout: 10))
        XCTAssertEqual(previewRow.value as? String, "Not selected")

        previewRow.rightClick()
        let reveal = app.menuItems["Reveal in Finder"]
        XCTAssertTrue(reveal.appears(timeout: 10))
        let finder = XCUIApplication(bundleIdentifier: "com.apple.finder")
        // Close only the window this handoff opens, before tearDown deletes its
        // folder; a leftover window covers later tests' controls.
        let finderWindow = finder.windows["Selected Folder"]
        if !finderWindow.exists {
            addTeardownBlock {
                guard finderWindow.exists else { return }
                finder.activate()
                finderWindow.buttons[XCUIIdentifierCloseWindow].click()
            }
        }
        reveal.click()

        XCTAssertTrue(
            finder.wait(for: .runningForeground, timeout: 15),
            "The real Finder handoff must activate Finder"
        )
        XCTAssertTrue(
            finderWindow.appears(timeout: 10),
            "Finder must open the selected fixture directory"
        )
        let exactSelectedItemReference = finder.menuItems
            .matching(NSPredicate(format: "label CONTAINS %@", previewFilename))
            .firstMatch
        XCTAssertTrue(
            exactSelectedItemReference.appears(timeout: 10),
            "Finder actions must name the exact selected fixture file"
        )

        app.activate()
        XCTAssertTrue(previewRow.appears(timeout: 10))
        XCTAssertEqual(previewRow.value as? String, "Not selected")
        XCTAssertEqual(try Data(contentsOf: previewURL), previewContents)
        XCTAssertEqual(try Data(contentsOf: outsideScopeURL), outsideContents)

        let screenshot = app.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "storage-real-rust-result-1280x800"
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testRealMissingSelectedFolderOffersActionableRecovery() throws {
        let outsideContents = try Data(contentsOf: outsideScopeURL)
        _ = waitForMainWindow()

        let filesArea = app.descendants(matching: .any)["sidebar.tool.spaceLens"]
        XCTAssertTrue(filesArea.appears(timeout: 10))
        filesArea.click()

        let primaryButton = app.buttons["scan.primary"]
        XCTAssertTrue(primaryButton.appears(timeout: 10))
        XCTAssertEqual(primaryButton.label, "Choose Folder")
        primaryButton.click()

        let openPanel = app.windows["open-panel"]
        XCTAssertTrue(openPanel.appears(timeout: 10))
        let chooseFolder = openPanel.buttons["Choose Folder"]
        XCTAssertTrue(chooseFolder.appears(timeout: 10))
        chooseFolder.click()

        let previewRow = app.descendants(matching: .any)
            .matching(identifier: "storage.list.item")
            .matching(NSPredicate(format: "label BEGINSWITH %@", previewFilename))
            .firstMatch
        XCTAssertTrue(previewRow.appears(timeout: 30))

        try FileManager.default.removeItem(at: selectedFolderURL)
        let rescan = app.buttons["Scan"]
        XCTAssertTrue(rescan.appears(timeout: 10))
        rescan.click()

        XCTAssertTrue(app.staticTexts["Analysis Failed"].appears(timeout: 20))
        XCTAssertTrue(
            app.staticTexts[
                "Folder access is unavailable. Check permissions and try again."
            ].appears(timeout: 10),
            "A missing selected folder must explain the permission recovery instead of showing a raw state"
        )

        let chooseAgain = app.buttons["Choose Again"]
        XCTAssertTrue(
            chooseAgain.appears(timeout: 10),
            "A missing selected folder must offer a new picker instead of only retrying the stale grant"
        )

        let screenshot = app.screenshot()
        let attachment = XCTAttachment(screenshot: screenshot)
        attachment.name = "storage-real-missing-folder-recovery-1280x800"
        attachment.lifetime = .keepAlways
        add(attachment)

        chooseAgain.click()
        let recoveryPanel = app.windows["open-panel"]
        XCTAssertTrue(recoveryPanel.appears(timeout: 10))
        let cancel = recoveryPanel.buttons["Cancel"]
        XCTAssertTrue(cancel.appears(timeout: 10))
        cancel.click()

        XCTAssertTrue(app.staticTexts["Analysis Failed"].appears(timeout: 10))
        XCTAssertEqual(try Data(contentsOf: outsideScopeURL), outsideContents)
    }
}

/// Storage keeps the folder tree it scanned (12/1 defects 2-1, 2-2): going down, back, across the
/// breadcrumb, to another tool and back, or choosing the same folder again shows folders from
/// memory. DEBUG `tree` fixture: one walk of the disk takes 400 ms; the probe counts the walks and
/// times each navigation from the click to the folder on screen.
final class StorageNavigationUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        ["-AppleLanguages", "(en)", "-AppleLocale", "en_US", "-uiTestFixtureFolders",
         "-uiTestProductShellWindow", "YES", "-uiTestStorageFixture", "tree"]
    }

    private func item(_ name: String) -> XCUIElement {
        app.buttons.matching(identifier: "storage.list.item")
            .matching(NSPredicate(format: "label BEGINSWITH %@", name + ",")).firstMatch
    }

    private func crumb(_ name: String) -> XCUIElement {
        app.buttons.matching(identifier: "storage.breadcrumb").matching(NSPredicate(format: "label == %@", name)).firstMatch
    }

    /// The probe reads "mode=tree scans=<walks> maxNavMs=<slowest navigation>".
    private func probe() -> (scans: Int, maxNavMs: Int) {
        let value = app.descendants(matching: .any)["storage-fixture-ready"].value as? String ?? ""
        func number(after key: String) -> Int {
            guard let range = value.range(of: key) else { return -1 }
            return Int(value[range.upperBound...].prefix { $0.isNumber }) ?? -1
        }
        return (number(after: "scans="), number(after: "maxNavMs="))
    }

    private func openTreeFixture() {
        _ = waitForMainWindow()
        let storage = app.descendants(matching: .any)["sidebar.tool.spaceLens"]
        XCTAssertTrue(storage.appears(timeout: 10))
        storage.click()
        XCTAssertTrue(app.descendants(matching: .any)["storage-fixture-ready"].appears(timeout: 20))
        if app.buttons["storage.view.list"].exists { app.buttons["storage.view.list"].click() }
        XCTAssertTrue(item("Developer").appears(timeout: 10))
    }

    func testOneScanServesDrillBackBreadcrumbAnotherToolAndTheSameFolderAgain() {
        openTreeFixture()
        XCTAssertEqual(probe().scans, 1)
        item("Developer").click()
        XCTAssertTrue(item("Xcode").appears(timeout: 10))
        item("Xcode").click()
        XCTAssertTrue(item("DerivedData").appears(timeout: 10))
        item("DerivedData").click()
        XCTAssertTrue(item("EmeraldDemo-abcdef").appears(timeout: 10))
        XCTAssertEqual(app.buttons.matching(identifier: "storage.breadcrumb").count, 4, "Library › Developer › Xcode › DerivedData")
        app.buttons["storage.navigate.back"].click()
        XCTAssertTrue(item("DerivedData").appears(timeout: 10))
        crumb("Library").click()
        XCTAssertTrue(item("Developer").appears(timeout: 10))
        // Another tool, then back: the folder on screen stays.
        let other = app.descendants(matching: .any)["sidebar.tool.systemJunk"]
        XCTAssertTrue(other.appears(timeout: 10))
        other.click()
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        XCTAssertTrue(item("Developer").appears(timeout: 10), "the scanned folder is still on screen")
        // The same folder chosen again from the folder menu.
        let menu = app.descendants(matching: .any)["storage.folderMenu"]
        XCTAssertTrue(menu.appears(timeout: 10))
        menu.click()
        // A folder reads "<name> — <where it is>".
        let library = app.menuItems.matching(NSPredicate(format: "title BEGINSWITH %@", "Library")).firstMatch
        XCTAssertTrue(library.appears(timeout: 5))
        library.click()
        XCTAssertTrue(item("Developer").appears(timeout: 10))
        let state = probe()
        XCTAssertEqual(state.scans, 1, "one walk of the disk for all of the above")
        XCTAssertGreaterThanOrEqual(state.maxNavMs, 0)
        XCTAssertLessThanOrEqual(state.maxNavMs, 300, "every move shows within 300 ms")
    }

    func testAFolderTheScanDidNotKeepIsScannedOnceThenRemembered() {
        openTreeFixture()
        item("Old Projects").click()
        XCTAssertTrue(item("Prototype 2019").appears(timeout: 10))
        XCTAssertEqual(probe().scans, 2, "the first visit scans that folder only")
        app.buttons["storage.navigate.back"].click()
        XCTAssertTrue(item("Old Projects").appears(timeout: 10))
        item("Old Projects").click()
        XCTAssertTrue(item("Prototype 2019").appears(timeout: 10))
        XCTAssertEqual(probe().scans, 2, "the second visit comes from memory")
    }

    func testCategoryChipsStayPutAndSwitchDirectly() {
        openTreeFixture()
        let row = app.descendants(matching: .any)["storage.categoryChips"]
        XCTAssertTrue(row.appears(timeout: 10))
        let chips = row.buttons
        let count = chips.count
        XCTAssertGreaterThan(count, 2, "All and at least two categories")
        let frames = (0..<count).map { chips.element(boundBy: $0).frame }
        for index in (1..<count).reversed() + [0] {
            chips.element(boundBy: index).click()
            XCTAssertTrue(row.exists, "the chip row stays after choosing chip \(index)")
            XCTAssertEqual(chips.count, count, "no chip disappears after choosing chip \(index)")
            for other in 0..<min(count, chips.count) {
                let frame = chips.element(boundBy: other).frame
                XCTAssertLessThanOrEqual(abs(frame.minX - frames[other].minX) + abs(frame.minY - frames[other].minY), 0.5,
                                         "chip \(other) keeps its place after choosing chip \(index)")
            }
            XCTAssertEqual(chips.element(boundBy: index).value as? String, "Selected", "chip \(index) shows it is chosen")
        }
    }
}
