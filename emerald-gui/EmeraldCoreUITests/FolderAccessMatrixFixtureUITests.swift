import XCTest

/// Exercises Selected Downloads partial truth through a deterministic,
/// DEBUG-only in-memory service. The fixture-ready contract is required before
/// any interaction so neither test can fall through to live folder access.
final class FolderAccessMatrixFixtureUITests: EmeraldCoreUITestsBase {

    override var additionalLaunchArguments: [String] {
        let mode = name.contains("CleanupPartial") ? "CLEANUP_PARTIAL" : "PARTIAL"
        return ["-uiTestFolderAccessMatrix", mode]
    }

    func testPartialScanShowsRowsAndDisablesCleanup() {
        openDownloadsCleanup()

        let ready = requireDebugFixtureReady(
            identifier: "app-store-folder-access-fixture-ready"
        )
        XCTAssertEqual(ready.label, "mode=PARTIAL;source=in-memory;filesystem=none")

        XCTAssertTrue(
            app.descendants(matching: .any)["downloads-partial-scan"]
                .appears(timeout: 10)
        )
        let safeName = app.staticTexts["Retained Installer"]
        XCTAssertTrue(safeName.appears(timeout: 10))
        XCTAssertFalse(safeName.label.contains("/"))
        XCTAssertFalse(safeName.label.contains("file:"))
        let safeLocation = app.staticTexts["Selected Downloads"]
        XCTAssertTrue(safeLocation.appears(timeout: 10))
        XCTAssertFalse(safeLocation.label.contains("/"))
        XCTAssertFalse(safeLocation.label.contains("file:"))
        // The reason in plain words, folded under Details like every other result.
        XCTAssertFalse(app.staticTexts["Files that changed during the check"].exists)
        app.buttons["downloads-partial-scan.detailsToggle"].click()
        XCTAssertTrue(app.staticTexts["Files that changed during the check"].appears(timeout: 5))

        let reviewTrash = app.buttons["downloads-review-trash"]
        XCTAssertTrue(reviewTrash.appears(timeout: 10))
        XCTAssertFalse(reviewTrash.isEnabled)
    }

    func testCleanupPartialRequiresSelectionAndTrashConfirmation() {
        openDownloadsCleanup()

        let ready = requireDebugFixtureReady(
            identifier: "app-store-folder-access-fixture-ready"
        )
        XCTAssertEqual(
            ready.label,
            "mode=CLEANUP_PARTIAL;source=in-memory;filesystem=none"
        )

        let selection = app.checkBoxes["downloads-fixture-selection"]
        XCTAssertTrue(selection.appears(timeout: 10))
        let reviewTrash = app.buttons["downloads-review-trash"]
        XCTAssertTrue(reviewTrash.appears(timeout: 10))
        XCTAssertFalse(reviewTrash.isEnabled, "Cleanup must require explicit selection")

        selection.click()
        XCTAssertTrue(reviewTrash.isEnabled)
        reviewTrash.click()

        let confirmTrash = app.buttons["systemJunk.confirm.execute"]
        XCTAssertTrue(confirmTrash.appears(timeout: 10))
        let confirmedItem = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH %@", "systemJunk.confirm.item.")).firstMatch
        XCTAssertTrue(confirmedItem.exists)
        XCTAssertEqual(confirmedItem.label, "Retained Archive, Selected Downloads")
        let cancel = app.buttons["systemJunk.confirm.cancel"]
        XCTAssertTrue(cancel.isHittable)
        XCTAssertTrue(confirmTrash.isHittable)
        XCTAssertFalse(cancel.frame.intersects(confirmTrash.frame))
        let capture = XCTAttachment(screenshot: app.screenshot())
        capture.name = "downloads-frozen-confirmation"
        capture.lifetime = .keepAlways
        add(capture)
        cancel.click()
        XCTAssertTrue(reviewTrash.appears(timeout: 10))
        XCTAssertTrue(reviewTrash.isEnabled, "Cancel retains explicit selection without executing")
        XCTAssertFalse(app.descendants(matching: .any)["downloads-cleanup-partial"].exists)
        reviewTrash.click()
        XCTAssertTrue(confirmTrash.appears(timeout: 10))
        confirmTrash.click()

        XCTAssertTrue(
            app.descendants(matching: .any)["downloads-cleanup-partial"]
                .appears(timeout: 10)
        )
        XCTAssertFalse(app.descendants(matching: .any)["scan.completed"].exists)
    }

    private func openDownloadsCleanup() {
        waitForMainWindow()
        let filesArea = app.descendants(matching: .any)["sidebar.tool.spaceLens"]
        XCTAssertTrue(filesArea.appears(timeout: 10))
        filesArea.click()

        let downloads = app.descendants(matching: .any)["sidebar.tool.downloadsCleanup"]
        XCTAssertTrue(downloads.appears(timeout: 10))
        downloads.click()
    }
}
