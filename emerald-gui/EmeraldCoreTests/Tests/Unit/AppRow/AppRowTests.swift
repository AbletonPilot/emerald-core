import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-16 — sixteenth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the B3-17 banner.
// They share a coherent topic — the AppRow per-row UI component
// used inside UninstallerView, plus its supporting AppStoreBadge
// and FfiAppLeftovers model:
//   - AppStoreBadge presence flag,
//   - FfiAppLeftovers model construction,
//   - AppRow component layout / icon (NSWorkspace) / size colour
//     classification / accessibility / path abbreviation /
//     leftover display / detail section / edge cases / row
//     background.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - B3-17: App Store Badge Tests

final class AppStoreBadgeTests: XCTestCase {

    func testIsAppStoreFlagTrue() {
        let app = FfiInstalledApp(name: "Pages", bundleId: "com.apple.iWork.Pages", path: "/Applications/Pages.app", version: "14.0", size: 600_000_000, isAppStore: true)
        XCTAssertTrue(app.isAppStore)
    }

    func testIsAppStoreFlagFalse() {
        let app = FfiInstalledApp(name: "Firefox", bundleId: "org.mozilla.firefox", path: "/Applications/Firefox.app", version: "120", size: 250_000_000, isAppStore: false)
        XCTAssertFalse(app.isAppStore)
    }

    func testAppStoreAppleFirstPartyApps() {
        let appleApps = [
            ("Keynote", "com.apple.iWork.Keynote"),
            ("Numbers", "com.apple.iWork.Numbers"),
            ("Pages", "com.apple.iWork.Pages"),
            ("GarageBand", "com.apple.garageband10"),
            ("iMovie", "com.apple.iMovieApp"),
        ]
        for (name, bundleId) in appleApps {
            let app = FfiInstalledApp(name: name, bundleId: bundleId, path: "/Applications/\(name).app", version: "1.0", size: 100_000_000, isAppStore: true)
            XCTAssertTrue(app.isAppStore, "\(name) should be App Store app")
        }
    }

    func testDirectDownloadApps() {
        let directApps = [
            ("Visual Studio Code", "com.microsoft.VSCode"),
            ("Firefox", "org.mozilla.firefox"),
            ("Chrome", "com.google.Chrome"),
            ("Homebrew", "com.homebrew"),
        ]
        for (name, bundleId) in directApps {
            let app = FfiInstalledApp(name: name, bundleId: bundleId, path: "/Applications/\(name).app", version: "1.0", size: 100_000_000, isAppStore: false)
            XCTAssertFalse(app.isAppStore, "\(name) should not be App Store app")
        }
    }

    func testAppStoreSourceLabel() {
        let appStore = FfiInstalledApp(name: "Test", bundleId: "com.test", path: "/test.app", version: "", size: 0, isAppStore: true)
        let direct = FfiInstalledApp(name: "Test", bundleId: "com.test", path: "/test.app", version: "", size: 0, isAppStore: false)
        let storeLabel = appStore.isAppStore ? "App Store" : "Direct Download"
        let directLabel = direct.isAppStore ? "App Store" : "Direct Download"
        XCTAssertEqual(storeLabel, "App Store")
        XCTAssertEqual(directLabel, "Direct Download")
    }

    func testAppStoreBadgeAccessibilityLabel() {
        let label = "Downloaded from App Store"
        XCTAssertFalse(label.isEmpty)
        XCTAssertTrue(label.contains("App Store"))
    }

    func testMixedAppStoreAndDirectAppsInList() {
        let apps = [
            FfiInstalledApp(name: "Pages", bundleId: "com.apple.pages", path: "/a", version: "", size: 100, isAppStore: true),
            FfiInstalledApp(name: "VSCode", bundleId: "com.ms.code", path: "/b", version: "", size: 200, isAppStore: false),
            FfiInstalledApp(name: "Keynote", bundleId: "com.apple.keynote", path: "/c", version: "", size: 300, isAppStore: true),
        ]
        let storeApps = apps.filter(\.isAppStore)
        let directApps = apps.filter { !$0.isAppStore }
        XCTAssertEqual(storeApps.count, 2)
        XCTAssertEqual(directApps.count, 1)
    }
}

// MARK: - B3-17: FfiAppLeftovers Model Tests

final class FfiAppLeftoversModelTests: XCTestCase {

    func testLeftoversCreation() {
        let leftovers = FfiAppLeftovers(
            appName: "TestApp",
            bundleId: "com.test.app",
            files: ["/Library/Caches/com.test.app", "/Library/Preferences/com.test.app.plist"],
            totalSize: 5_242_880
        )
        XCTAssertEqual(leftovers.appName, "TestApp")
        XCTAssertEqual(leftovers.bundleId, "com.test.app")
        XCTAssertEqual(leftovers.files.count, 2)
        XCTAssertEqual(leftovers.totalSize, 5_242_880)
    }

    func testLeftoversEmptyFiles() {
        let leftovers = FfiAppLeftovers(
            appName: "CleanApp",
            bundleId: "com.clean.app",
            files: [],
            totalSize: 0
        )
        XCTAssertTrue(leftovers.files.isEmpty)
        XCTAssertEqual(leftovers.totalSize, 0)
    }

    func testLeftoversWithManyFiles() {
        let files = (0..<50).map { "/Library/Caches/com.test/file_\($0).dat" }
        let leftovers = FfiAppLeftovers(
            appName: "BloatedApp",
            bundleId: "com.bloated",
            files: files,
            totalSize: 100_000_000
        )
        XCTAssertEqual(leftovers.files.count, 50)
    }

    func testLeftoversTotalSizeFormatted() {
        let leftovers = FfiAppLeftovers(
            appName: "App",
            bundleId: "com.app",
            files: ["/Library/Caches/com.app"],
            totalSize: 1_073_741_824
        )
        let formatted = leftovers.totalSize.formattedBytes
        XCTAssertTrue(formatted.contains("GB") || formatted.contains("1.0"))
    }

    func testLeftoversFilePathTypes() {
        let leftovers = FfiAppLeftovers(
            appName: "App",
            bundleId: "com.app",
            files: [
                "/Library/Caches/com.app",
                "/Library/Preferences/com.app.plist",
                "/Library/Application Support/App",
                "/Library/Logs/App",
                "/Library/Containers/com.app",
            ],
            totalSize: 50_000_000
        )
        XCTAssertEqual(leftovers.files.count, 5)
        XCTAssertTrue(leftovers.files[0].contains("Caches"))
        XCTAssertTrue(leftovers.files[1].contains("Preferences"))
        XCTAssertTrue(leftovers.files[2].contains("Application Support"))
        XCTAssertTrue(leftovers.files[3].contains("Logs"))
        XCTAssertTrue(leftovers.files[4].contains("Containers"))
    }

    func testLeftoversLargeSize() {
        let leftovers = FfiAppLeftovers(
            appName: "HeavyApp",
            bundleId: "com.heavy",
            files: ["/big/cache"],
            totalSize: 10_000_000_000
        )
        XCTAssertEqual(leftovers.totalSize, 10_000_000_000)
    }

    func testLeftoversMaxUInt64Size() {
        let leftovers = FfiAppLeftovers(
            appName: "Max",
            bundleId: "com.max",
            files: [],
            totalSize: UInt64.max
        )
        XCTAssertEqual(leftovers.totalSize, UInt64.max)
    }
}

// MARK: - B3-17: AppRow Component Tests

final class AppRowComponentTests: XCTestCase {

    private func makeApp(
        name: String = "TestApp",
        bundleId: String = "com.test.app",
        path: String = "/Applications/TestApp.app",
        version: String = "1.0",
        size: UInt64 = 100_000_000,
        isAppStore: Bool = false
    ) -> FfiInstalledApp {
        FfiInstalledApp(name: name, bundleId: bundleId, path: path, version: version, size: size, isAppStore: isAppStore)
    }

    func testAppRowCreationWithAppStore() {
        let app = makeApp(isAppStore: true)
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row)
    }

    func testAppRowCreationWithDirectDownload() {
        let app = makeApp(isAppStore: false)
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row)
    }

    func testAppRowUninstallingState() {
        let app = makeApp()
        let row = AppRow(app: app, isUninstalling: true, onUninstall: {})
        XCTAssertNotNil(row)
    }

    func testAppRowNotUninstallingState() {
        let app = makeApp()
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row)
    }

    func testAppRowBodyRenderable() {
        let app = makeApp()
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row.body)
    }

    func testAppRowWithNilVersion() {
        let app = makeApp(version: "")
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row.body)
    }

    func testAppRowWithEmptyVersion() {
        let app = makeApp(version: "")
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row.body)
    }

    func testAppRowLargeAppSize() {
        let app = makeApp(size: 5_000_000_000)
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row.body)
    }

    func testAppRowZeroSize() {
        let app = makeApp(size: 0)
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row.body)
    }

    func testAppRowUnicodeAppName() {
        let app = makeApp(name: "日本語アプリ 한국어앱")
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row.body)
    }

    func testAppRowLongAppName() {
        let longName = String(repeating: "VeryLongAppName", count: 20)
        let app = makeApp(name: longName)
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row.body)
    }

    func testAppRowSpecialCharacterPath() {
        let app = makeApp(path: "/Applications/My App (2024) [Pro].app")
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row.body)
    }
}

// MARK: - B3-17: AppRow NSWorkspace Icon Tests

final class AppRowIconTests: XCTestCase {

    func testNSWorkspaceIconForValidApp() {
        let path = "/Applications/Safari.app"
        if FileManager.default.fileExists(atPath: path) {
            let icon = NSWorkspace.shared.icon(forFile: path)
            XCTAssertNotNil(icon)
            XCTAssertGreaterThan(icon.size.width, 0)
            XCTAssertGreaterThan(icon.size.height, 0)
        }
    }

    func testNSWorkspaceIconForNonexistentApp() {
        let path = "/Applications/NonexistentApp12345.app"
        // NSWorkspace returns a generic icon for missing files, not nil
        let icon = NSWorkspace.shared.icon(forFile: path)
        XCTAssertNotNil(icon, "NSWorkspace should return generic icon for missing files")
    }

    func testNSWorkspaceIconForFinderApp() {
        let path = "/System/Library/CoreServices/Finder.app"
        if FileManager.default.fileExists(atPath: path) {
            let icon = NSWorkspace.shared.icon(forFile: path)
            XCTAssertNotNil(icon)
            XCTAssertGreaterThan(icon.size.width, 0)
        }
    }

    func testNSWorkspaceIconForSystemPreferences() {
        // System Settings on macOS Ventura+
        let paths = [
            "/System/Applications/System Settings.app",
            "/System/Applications/System Preferences.app",
        ]
        for path in paths {
            if FileManager.default.fileExists(atPath: path) {
                let icon = NSWorkspace.shared.icon(forFile: path)
                XCTAssertNotNil(icon)
                break
            }
        }
    }

    func testNSWorkspaceIconForUserApp() {
        let homeApps = NSHomeDirectory() + "/Applications"
        if FileManager.default.fileExists(atPath: homeApps) {
            let icon = NSWorkspace.shared.icon(forFile: homeApps)
            XCTAssertNotNil(icon)
        }
    }

    func testIconImageConversion() {
        let nsImage = NSWorkspace.shared.icon(forFile: "/Applications/Safari.app")
        // Ensure SwiftUI Image(nsImage:) can be constructed
        let swiftUIImage = Image(nsImage: nsImage)
        XCTAssertNotNil(swiftUIImage)
    }
}

// MARK: - B3-17: AppRow Size Color Classification Tests

final class AppRowSizeColorTests: XCTestCase {

    func testLargeAppColorIsDanger() {
        let size: UInt64 = 600_000_000
        let color = sizeColorFor(size)
        XCTAssertEqual(color, "danger")
    }

    func testMediumAppColorIsWarning() {
        let size: UInt64 = 200_000_000
        let color = sizeColorFor(size)
        XCTAssertEqual(color, "warning")
    }

    func testSmallAppColorIsApplications() {
        let size: UInt64 = 50_000_000
        let color = sizeColorFor(size)
        XCTAssertEqual(color, "applications")
    }

    func testBoundary500MBIsNotDanger() {
        let size: UInt64 = 500_000_000
        let color = sizeColorFor(size)
        XCTAssertEqual(color, "warning", "Exactly 500 MB is medium, not large")
    }

    func testBoundary100MBIsNotWarning() {
        let size: UInt64 = 100_000_000
        let color = sizeColorFor(size)
        XCTAssertEqual(color, "applications", "Exactly 100 MB is small, not medium")
    }

    func testBoundary501MBIsDanger() {
        let size: UInt64 = 500_000_001
        let color = sizeColorFor(size)
        XCTAssertEqual(color, "danger")
    }

    func testBoundary101MBIsWarning() {
        let size: UInt64 = 100_000_001
        let color = sizeColorFor(size)
        XCTAssertEqual(color, "warning")
    }

    func testZeroSizeIsApplications() {
        let size: UInt64 = 0
        let color = sizeColorFor(size)
        XCTAssertEqual(color, "applications")
    }

    func testVeryLargeAppIsDanger() {
        let size: UInt64 = 15_000_000_000
        let color = sizeColorFor(size)
        XCTAssertEqual(color, "danger")
    }

    /// Mirrors the size color logic in AppRow
    private func sizeColorFor(_ size: UInt64) -> String {
        if size > 500_000_000 { return "danger" }
        if size > 100_000_000 { return "warning" }
        return "applications"
    }
}

// MARK: - B3-17: AppRow Accessibility Tests

final class AppRowAccessibilityTests: XCTestCase {

    func testAccessibilityLabelIncludesName() {
        let app = FfiInstalledApp(name: "Spotify", bundleId: "com.spotify", path: "/Applications/Spotify.app", version: "1.2", size: 200_000_000, isAppStore: false)
        let label = "\(app.name), \(app.size.formattedBytes)"
        XCTAssertTrue(label.contains("Spotify"))
    }

    func testAccessibilityLabelIncludesSize() {
        let app = FfiInstalledApp(name: "Test", bundleId: "com.test", path: "/test.app", version: "", size: 1_073_741_824, isAppStore: false)
        let label = "\(app.name), \(app.size.formattedBytes)"
        XCTAssertTrue(label.contains("GB") || label.contains("1.0"))
    }

    func testAccessibilityLabelWithAppStore() {
        let app = FfiInstalledApp(name: "Pages", bundleId: "com.apple.pages", path: "/Applications/Pages.app", version: "14.0", size: 500_000_000, isAppStore: true)
        var parts = ["\(app.name), \(app.size.formattedBytes)"]
        if app.isAppStore { parts.append("App Store") }
        let label = parts.joined(separator: ", ")
        XCTAssertTrue(label.contains("App Store"))
        XCTAssertTrue(label.contains("Pages"))
    }

    func testAccessibilityLabelWithoutAppStore() {
        let app = FfiInstalledApp(name: "Firefox", bundleId: "org.mozilla", path: "/Applications/Firefox.app", version: "", size: 200_000_000, isAppStore: false)
        var parts = ["\(app.name), \(app.size.formattedBytes)"]
        if app.isAppStore { parts.append("App Store") }
        let label = parts.joined(separator: ", ")
        XCTAssertFalse(label.contains("App Store"))
    }

    func testAccessibilityHintContent() {
        let hint = "Double-tap to expand details. Option-tap to uninstall."
        XCTAssertTrue(hint.contains("expand"))
        XCTAssertTrue(hint.contains("uninstall"))
    }

    func testAppStoreBadgeAccessibility() {
        let label = "Downloaded from App Store"
        XCTAssertTrue(label.contains("App Store"))
    }

    func testLeftoverAccessibilityCombined() {
        let app = FfiInstalledApp(name: "TestApp", bundleId: "com.test", path: "/test.app", version: "", size: 100_000_000, isAppStore: true)
        let leftovers = FfiAppLeftovers(appName: "TestApp", bundleId: "com.test", files: ["/a", "/b", "/c"], totalSize: 5_000_000)
        var parts = ["\(app.name), \(app.size.formattedBytes)"]
        if app.isAppStore { parts.append("App Store") }
        if leftovers.totalSize > 0 {
            parts.append("\(leftovers.files.count) leftover files, \(leftovers.totalSize.formattedBytes)")
        }
        let label = parts.joined(separator: ", ")
        XCTAssertTrue(label.contains("TestApp"))
        XCTAssertTrue(label.contains("App Store"))
        XCTAssertTrue(label.contains("3 leftover files"))
    }
}

// MARK: - B3-17: AppRow Path Abbreviation Tests

final class AppRowPathAbbreviationTests: XCTestCase {

    func testAbbreviateHomePath() {
        let home = NSHomeDirectory()
        let path = "\(home)/Library/Caches/com.test.app"
        let abbreviated = abbreviatePath(path)
        XCTAssertTrue(abbreviated.hasPrefix("~"))
        XCTAssertFalse(abbreviated.contains(home))
    }

    func testAbbreviateNonHomePath() {
        let path = "/Library/Caches/com.test.app"
        let abbreviated = abbreviatePath(path)
        XCTAssertEqual(abbreviated, path)
    }

    func testAbbreviateSystemPath() {
        let path = "/System/Library/Frameworks/AppKit.framework"
        let abbreviated = abbreviatePath(path)
        XCTAssertEqual(abbreviated, path)
    }

    func testAbbreviateApplicationsPath() {
        let path = "/Applications/TestApp.app"
        let abbreviated = abbreviatePath(path)
        XCTAssertEqual(abbreviated, path)
    }

    func testAbbreviateUserApplicationsPath() {
        let home = NSHomeDirectory()
        let path = "\(home)/Applications/MyApp.app"
        let abbreviated = abbreviatePath(path)
        XCTAssertTrue(abbreviated.hasPrefix("~/"))
        XCTAssertTrue(abbreviated.contains("Applications/MyApp.app"))
    }

    func testAbbreviateEmptyPath() {
        let path = ""
        let abbreviated = abbreviatePath(path)
        XCTAssertEqual(abbreviated, "")
    }

    /// Mirrors the abbreviatedPath logic in AppRow
    private func abbreviatePath(_ path: String) -> String {
        let home = NSHomeDirectory()
        if path.hasPrefix(home) {
            return "~" + path.dropFirst(home.count)
        }
        return path
    }
}

// MARK: - B3-17: AppRow Leftover Display Tests

final class AppRowLeftoverDisplayTests: XCTestCase {

    func testLeftoverCountSingular() {
        let count = 1
        let text = "\(count) leftover\(count == 1 ? "" : "s")"
        XCTAssertEqual(text, "1 leftover")
    }

    func testLeftoverCountPlural() {
        let count = 5
        let text = "\(count) leftover\(count == 1 ? "" : "s")"
        XCTAssertEqual(text, "5 leftovers")
    }

    func testLeftoverCountZero() {
        let count = 0
        let text = "\(count) leftover\(count == 1 ? "" : "s")"
        XCTAssertEqual(text, "0 leftovers")
    }

    func testLeftoverSizeFormatted() {
        let leftovers = FfiAppLeftovers(appName: "A", bundleId: "com.a", files: ["/x"], totalSize: 10_485_760)
        let formatted = leftovers.totalSize.formattedBytes
        XCTAssertTrue(formatted.contains("MB") || formatted.contains("10"))
    }

    func testLeftoverFilePrefixDisplay() {
        let files = (0..<10).map { "/Library/Caches/com.test/file_\($0)" }
        let displayed = Array(files.prefix(5))
        let remaining = files.count - 5
        XCTAssertEqual(displayed.count, 5)
        XCTAssertEqual(remaining, 5)
    }

    func testLeftoverFilesFitWithinLimit() {
        let files = ["/Library/Caches/com.test", "/Library/Preferences/com.test.plist"]
        let displayed = Array(files.prefix(5))
        XCTAssertEqual(displayed.count, 2)
        XCTAssertEqual(files.count - min(files.count, 5), 0)
    }

    func testLeftoverNoFilesMessage() {
        let leftovers = FfiAppLeftovers(appName: "Clean", bundleId: "com.clean", files: [], totalSize: 0)
        XCTAssertTrue(leftovers.files.isEmpty)
        let message = leftovers.files.isEmpty ? "No leftover files detected" : "\(leftovers.files.count) files"
        XCTAssertEqual(message, "No leftover files detected")
    }

    func testLeftoverOverflowMessage() {
        let files = (0..<20).map { "/cache/\($0)" }
        let overflowCount = files.count - 5
        let message = "… and \(overflowCount) more"
        XCTAssertEqual(message, "… and 15 more")
    }

    func testLeftoverSummaryInlineFormat() {
        let leftovers = FfiAppLeftovers(appName: "Test", bundleId: "com.test", files: ["/a", "/b"], totalSize: 1_048_576)
        let text = "\(leftovers.files.count) leftover\(leftovers.files.count == 1 ? "" : "s") (\(leftovers.totalSize.formattedBytes))"
        XCTAssertTrue(text.contains("2 leftovers"))
        XCTAssertTrue(text.contains("("))
    }
}

// MARK: - B3-17: AppRow Detail Section Tests

final class AppRowDetailSectionTests: XCTestCase {

    func testDetailRowLabels() {
        let labels = ["Bundle ID", "Location", "Version", "Size", "Source"]
        XCTAssertEqual(labels.count, 5)
        for label in labels {
            XCTAssertFalse(label.isEmpty)
        }
    }

    func testSourceLabelForAppStoreApp() {
        let app = FfiInstalledApp(name: "Test", bundleId: "com.test", path: "/test.app", version: "", size: 0, isAppStore: true)
        let source = app.isAppStore ? "App Store" : "Direct Download"
        XCTAssertEqual(source, "App Store")
    }

    func testSourceLabelForDirectApp() {
        let app = FfiInstalledApp(name: "Test", bundleId: "com.test", path: "/test.app", version: "", size: 0, isAppStore: false)
        let source = app.isAppStore ? "App Store" : "Direct Download"
        XCTAssertEqual(source, "Direct Download")
    }

    func testDetailRowBundleIdIsSelectable() {
        let bundleId = "com.apple.dt.Xcode"
        XCTAssertFalse(bundleId.isEmpty)
        XCTAssertTrue(bundleId.contains("."))
    }

    func testDetailRowPathTruncation() {
        let longPath = "/Users/testuser/Applications/Some Very Long Application Name With Many Words.app"
        XCTAssertGreaterThan(longPath.count, 50)
    }

    func testDetailSectionIncludesVersion() {
        let app = FfiInstalledApp(name: "App", bundleId: "com.app", path: "/app", version: "3.2.1", size: 0, isAppStore: false)
        XCTAssertEqual(app.version, "3.2.1")
    }

    func testDetailSectionSkipsEmptyVersion() {
        let app = FfiInstalledApp(name: "App", bundleId: "com.app", path: "/app", version: "", size: 0, isAppStore: false)
        XCTAssertTrue(app.version.isEmpty)
    }
}

// MARK: - B3-17: AppRow Edge Cases Tests

final class AppRowEdgeCaseTests: XCTestCase {

    func testAppStoreWithZeroSize() {
        let app = FfiInstalledApp(name: "TinyStore", bundleId: "com.tiny", path: "/Applications/Tiny.app", version: "", size: 0, isAppStore: true)
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row.body)
    }

    func testDirectDownloadMaxSize() {
        let app = FfiInstalledApp(name: "Huge", bundleId: "com.huge", path: "/Applications/Huge.app", version: "", size: UInt64.max, isAppStore: false)
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row.body)
    }

    func testBothBadgesVisible() {
        let app = FfiInstalledApp(name: "Large Store App", bundleId: "com.large.store", path: "/Applications/LargeStore.app", version: "2.0", size: 5_000_000_000, isAppStore: true)
        // Should show both sizeBadge (danger color for > 500 MB) and App Store badge
        XCTAssertTrue(app.isAppStore)
        XCTAssertTrue(app.size > 500_000_000)
    }

    func testLeftoversWithSpecialCharacterPaths() {
        let leftovers = FfiAppLeftovers(
            appName: "App",
            bundleId: "com.app",
            files: [
                "/Library/Application Support/My App (2024)/cache",
                "/Library/Caches/com.app — temp",
                "/Library/Preferences/com.app [backup].plist",
            ],
            totalSize: 1_000_000
        )
        XCTAssertEqual(leftovers.files.count, 3)
        for file in leftovers.files {
            XCTAssertTrue(file.hasPrefix("/Library"))
        }
    }

    func testContextMenuCopyBundleIdFormat() {
        let bundleId = "com.apple.dt.Xcode"
        // Pasteboard operations — verify format
        XCTAssertTrue(bundleId.contains("."))
        XCTAssertFalse(bundleId.contains(" "))
    }

    func testContextMenuRevealInFinderPathFormat() {
        let path = "/Applications/TestApp.app"
        XCTAssertTrue(path.hasPrefix("/"))
        XCTAssertTrue(path.hasSuffix(".app"))
    }

    func testUninstallCallbackIsInvoked() {
        var callbackInvoked = false
        let app = FfiInstalledApp(name: "Test", bundleId: "com.test", path: "/test.app", version: "", size: 0, isAppStore: false)
        let callback = { callbackInvoked = true }
        _ = AppRow(app: app, isUninstalling: false, onUninstall: callback)
        callback()
        XCTAssertTrue(callbackInvoked)
    }

    func testMultipleAppRowsInList() {
        let apps = (0..<100).map {
            FfiInstalledApp(name: "App\($0)", bundleId: "com.app.\($0)", path: "/Applications/App\($0).app", version: "\($0).0", size: UInt64($0) * 10_000_000, isAppStore: $0 % 3 == 0)
        }
        let rows = apps.map { AppRow(app: $0, isUninstalling: false, onUninstall: {}) }
        XCTAssertEqual(rows.count, 100)
    }
}

// MARK: - B3-17: AppRow Row Background Tests

final class AppRowBackgroundTests: XCTestCase {

    func testDefaultBackgroundIsClear() {
        // Not expanded, not hovered → clear
        let isExpanded = false
        let isHovered = false
        let result: String
        if isExpanded { result = "expanded" }
        else if isHovered { result = "hovered" }
        else { result = "clear" }
        XCTAssertEqual(result, "clear")
    }

    func testHoveredBackgroundIsSubtle() {
        let isExpanded = false
        let isHovered = true
        let result: String
        if isExpanded { result = "expanded" }
        else if isHovered { result = "hovered" }
        else { result = "clear" }
        XCTAssertEqual(result, "hovered")
    }

    func testExpandedBackgroundOverridesHover() {
        let isExpanded = true
        let isHovered = true
        let result: String
        if isExpanded { result = "expanded" }
        else if isHovered { result = "hovered" }
        else { result = "clear" }
        XCTAssertEqual(result, "expanded", "Expanded state should take priority over hover")
    }

    func testExpandedNotHovered() {
        let isExpanded = true
        let isHovered = false
        let result: String
        if isExpanded { result = "expanded" }
        else if isHovered { result = "hovered" }
        else { result = "clear" }
        XCTAssertEqual(result, "expanded")
    }
}
