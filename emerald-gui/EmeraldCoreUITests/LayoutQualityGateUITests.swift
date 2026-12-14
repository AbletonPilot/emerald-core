import XCTest

/// The layout gate over fixture screens. Fixture data only: no folder panel, no real folder.
final class LayoutQualityGateUITests: EmeraldCoreUITestsBase {
    override var additionalLaunchArguments: [String] {
        ["-AppleLanguages", "(de)", "-AppleLocale", "de_DE", "-uiTestFixtureFolders",
         "-uiTestMinimumProductShellWindow", "YES", "-appearanceMode", "Dark",
         // StorageFixtureMode accepts its exact pair only at the end of argv.
         "-uiTestStorageFixture", "largeScan"]
    }

    /// The gate's proof screen: the Storage list of a large folder, German, minimum window.
    /// With the stage34 Storage row restored it must fail (wrap, overlap, columns).
    func testStorageLargeFolderGerman1100x720() {
        waitForMainWindow()
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        app.descendants(matching: .any)["sidebar.tool.spaceLens"].click()
        let scan = app.buttons["scan.primary"]
        XCTAssertTrue(scan.appears(timeout: 10))
        scan.click()
        XCTAssertTrue(app.descendants(matching: .any)["storage.scanAgain"].appears(timeout: 30))
        assertLayoutQuality("Storage large folder de 1100x720", exceptions: Self.storageRows)
    }

    /// Storage rows. Names are cut on purpose with the full name as the tooltip; the counts are
    /// drawn short ("1,2 Mio.") and spoken in full, and only the spoken text is exposed; the
    /// folder count follows the file count on the same line, so it is not a column.
    static let storageRows: [String: Set<LayoutViolation.Kind>] = [
        "storage.list.item": [.truncation],
        "storage.list.fileCount": [.truncation],
        "storage.list.folderCount": [.truncation, .columns],
    ]
}
