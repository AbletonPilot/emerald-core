import XCTest
import SwiftUI
@testable import EmeraldCore

// MARK: - §9.2 Round C-1 — first slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` (a 17,886-line monolith).
// They share a coherent topic — Theme tokens, AppearanceMode,
// AppState's appearance persistence, and NSAppearance dark-mode
// detection — and have no shared fixtures with the rest of the file,
// so they're a safe atomic relocation.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - Theme Score Colors Tests

final class ThemeScoreColorTests: XCTestCase {

    @MainActor
    func testCategoryAndStatusTextContrastOnWorkspaceSurfaces() throws {
        let tokens: [(String, Color)] = [
            ("cleanup", Theme.cleanup), ("protection", Theme.protection),
            ("speed", Theme.speed), ("applications", Theme.applications), ("files", Theme.files),
            ("success", Theme.success), ("warning", Theme.warning),
            ("danger", Theme.danger), ("info", Theme.info), ("secondaryText", Theme.textSecondary),
        ]
        func luminance(_ rgb: [Double]) -> Double {
            let linear = rgb.map { $0 <= 0.04045 ? $0 / 12.92 : pow(($0 + 0.055) / 1.055, 2.4) }
            return zip(linear, [0.2126, 0.7152, 0.0722]).map(*).reduce(0, +)
        }
        var failures: [String] = []
        for (appearanceName, background) in [(NSAppearance.Name.aqua, 1.0), (.darkAqua, 0.18)] {
            let appearance = try XCTUnwrap(NSAppearance(named: appearanceName))
            appearance.performAsCurrentDrawingAppearance {
                for (name, token) in tokens {
                    guard let color = NSColor(token).usingColorSpace(.sRGB) else {
                        failures.append("Unresolved \(name)")
                        continue
                    }
                    let ink = [Double(color.redComponent), Double(color.greenComponent), Double(color.blueComponent)]
                    for tintOpacity in [0.0, 0.14] {
                        let surface = ink.map { $0 * tintOpacity + background * (1 - tintOpacity) }
                        let a = luminance(ink), b = luminance(surface)
                        let contrast = (max(a, b) + 0.05) / (min(a, b) + 0.05)
                        if contrast < 4.5 {
                            failures.append("\(name) \(appearanceName.rawValue) tint=\(tintOpacity): \(contrast)")
                        }
                    }
                }
            }
        }
        XCTAssertTrue(failures.isEmpty, failures.joined(separator: "\n"))
    }

    /// Accent A: white text on the accent 4.8:1 (above the 4.5:1 minimum, as decided for the
    /// near-threshold dark accent) and the accent against the window and the sidebar 3:1, accent
    /// text 4.5:1, tile glyphs 3:1, in Light, Dark and both Increased Contrast appearances.
    /// Surfaces are measured macOS 26 pixels: window #FFFFFF / #1E1E1E, sidebar material over
    /// the default wallpaper #EBEAEA / #272626 (#E6E6E6 used for light, slightly stricter).
    @MainActor
    func testAccentAndTileTokensMeetTheirContrastInEveryAppearance() throws {
        func luminance(_ rgb: [Double]) -> Double {
            let linear = rgb.map { $0 <= 0.04045 ? $0 / 12.92 : pow(($0 + 0.055) / 1.055, 2.4) }
            return zip(linear, [0.2126, 0.7152, 0.0722]).map(*).reduce(0, +)
        }
        func ratio(_ a: [Double], _ b: [Double]) -> Double {
            let la = luminance(a), lb = luminance(b)
            return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)
        }
        let white = [1.0, 1.0, 1.0]
        let tiles: [(String, Color)] = [
            ("emerald", Theme.Tile.emerald), ("cleanup", Theme.Tile.cleanup), ("protection", Theme.Tile.protection),
            ("performance", Theme.Tile.performance), ("applications", Theme.Tile.applications), ("files", Theme.Tile.files),
        ]
        var failures: [String] = []
        for name in [NSAppearance.Name.aqua, .darkAqua, .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua] {
            let appearance = try XCTUnwrap(NSAppearance(named: name))
            let surfaces: [[Double]] = appearance.isDarkMode
                ? [[30, 30, 30], [39, 38, 38]].map { $0.map { $0 / 255 } }
                : [[255, 255, 255], [230, 230, 230]].map { $0.map { $0 / 255 } }
            appearance.performAsCurrentDrawingAppearance {
                func rgb(_ color: Color) -> [Double] {
                    let c = NSColor(color).usingColorSpace(.sRGB)!
                    return [c.redComponent, c.greenComponent, c.blueComponent].map(Double.init)
                }
                let accent = rgb(Theme.accent), accentText = rgb(Theme.accentText)
                if ratio(accent, white) < 4.8 { failures.append("accent/white \(name.rawValue) \(ratio(accent, white))") }
                for surface in surfaces {
                    if ratio(accent, surface) < 3 { failures.append("accent/surface \(name.rawValue) \(ratio(accent, surface))") }
                }
                if ratio(accentText, surfaces[0]) < 4.5 {
                    failures.append("accentText \(name.rawValue) \(ratio(accentText, surfaces[0]))")
                }
                for (tile, color) in tiles where ratio(rgb(color), white) < 3 {
                    failures.append("tile \(tile) \(name.rawValue) \(ratio(rgb(color), white))")
                }
            }
        }
        XCTAssertTrue(failures.isEmpty, failures.joined(separator: "\n"))

        let tokens = ["AccentColor", "AccentText", "EmeraldBright", "EmeraldDark", "EmeraldDeep", "EmeraldLighter",
                      "EmeraldTint", "Success", "Warning", "Danger", "DangerFill", "Info", "Speed", "Applications", "Files",
                      "TextSecondary", "TileEmerald", "TileCleanup", "TileProtection", "TilePerformance", "TileApplications",
                      "TileFiles", "ChartSystemJunk", "ChartDevJunk", "ChartLargeFiles", "ChartLargeFilesTile",
                      "ChartDuplicates", "ChartApplications", "ChartEverythingElse", "ChartFree", "ScoreExcellent",
                      "ScoreGood", "ScoreFair", "ScorePoor", "ScoreCritical"] + (1...8).map { "Treemap\($0)" }
        XCTAssertEqual(tokens.filter { NSColor(named: $0) == nil }, [], "Every colour token is in the asset catalog")
    }

    @MainActor
    func testGrantedFolderPreflightSymbolsActuallyExist() {
        let configurations = [
            DuplicatesViewModel(selectedDuplicates: MockEmeraldEngine())
                .preflightConfiguration(accessState: .granted, selectedFolderName: "Fixture"),
            SimilarImagesViewModel()
                .preflightConfiguration(accessState: .granted, selectedFolderName: "Fixture"),
        ]
        let missing = configurations.flatMap { $0.scopeItems + $0.safetyItems }
            .map(\.icon).filter { NSImage(systemSymbolName: $0, accessibilityDescription: nil) == nil }
        XCTAssertTrue(missing.isEmpty, "Missing symbols: \(missing)")
    }

    func testScoreExcellentExists() {
        XCTAssertNotNil(Theme.scoreExcellent)
    }

    func testScoreGoodExists() {
        XCTAssertNotNil(Theme.scoreGood)
    }

    func testScoreFairExists() {
        XCTAssertNotNil(Theme.scoreFair)
    }

    func testScorePoorExists() {
        XCTAssertNotNil(Theme.scorePoor)
    }

    func testScoreCriticalExists() {
        XCTAssertNotNil(Theme.scoreCritical)
    }

    func testAllCategoryColorsExist() {
        XCTAssertNotNil(Theme.cleanup)
        XCTAssertNotNil(Theme.protection)
        XCTAssertNotNil(Theme.speed)
        XCTAssertNotNil(Theme.applications)
        XCTAssertNotNil(Theme.files)
    }

    func testSemanticColorsExist() {
        XCTAssertNotNil(Theme.success)
        XCTAssertNotNil(Theme.warning)
        XCTAssertNotNil(Theme.danger)
        XCTAssertNotNil(Theme.info)
    }
}

// MARK: - Theme Spacing Tests

final class ThemeSpacingTests: XCTestCase {

    func testSpacingValuesAscending() {
        XCTAssertLessThan(Theme.Spacing.xs, Theme.Spacing.sm)
        XCTAssertLessThan(Theme.Spacing.sm, Theme.Spacing.md)
        XCTAssertLessThan(Theme.Spacing.md, Theme.Spacing.lg)
        XCTAssertLessThan(Theme.Spacing.lg, Theme.Spacing.xl)
        XCTAssertLessThan(Theme.Spacing.xl, Theme.Spacing.xxl)
    }

    func testRadiusValuesAscending() {
        XCTAssertLessThan(Theme.Radius.sm, Theme.Radius.md)
        XCTAssertLessThan(Theme.Radius.md, Theme.Radius.lg)
        XCTAssertLessThan(Theme.Radius.lg, Theme.Radius.full)
    }
}

// MARK: - EmeraldButton Style Tests

final class EmeraldButtonStyleTests: XCTestCase {

    @MainActor
    func testWhiteActionLabelsRetainContrastInBothThemesAndHover() throws {
        for name in [NSAppearance.Name.aqua, .darkAqua] {
            try XCTUnwrap(NSAppearance(named: name)).performAsCurrentDrawingAppearance {
                for style in [EmeraldButton.Style.primary, .destructive] {
                    for token in [style.backgroundColor, style.hoverBackground] {
                        guard let color = NSColor(token).usingColorSpace(.sRGB) else {
                            XCTFail("Unresolved action fill")
                            continue
                        }
                        // White is the more conservative surface for a translucent fill.
                        let alpha = Double(color.alphaComponent)
                        let rgb = [Double(color.redComponent), Double(color.greenComponent), Double(color.blueComponent)]
                        let blended = rgb.map { $0 * alpha + (1.0 - alpha) }
                        let channels = blended.map { $0 <= 0.04045 ? $0 / 12.92 : pow(($0 + 0.055) / 1.055, 2.4) }
                        let luminance = zip(channels, [0.2126, 0.7152, 0.0722]).map(*).reduce(0, +)
                        XCTAssertGreaterThanOrEqual(1.05 / (luminance + 0.05), 4.5)
                    }
                }
            }
        }
    }

    func testPrimaryStyleColors() {
        let style = EmeraldButton.Style.primary
        XCTAssertEqual(style.foregroundColor, .white)
        // Background should be the theme emerald color
        XCTAssertNotNil(style.backgroundColor)
        XCTAssertNotNil(style.hoverBackground)
    }

    func testDestructiveStyleColors() {
        let style = EmeraldButton.Style.destructive
        XCTAssertEqual(style.foregroundColor, .white)
        XCTAssertNotNil(style.backgroundColor)
    }

    func testSecondaryStyleColors() {
        let style = EmeraldButton.Style.secondary
        XCTAssertEqual(style.foregroundColor, .primary)
    }

    func testGhostStyleHasClearBackground() {
        let style = EmeraldButton.Style.ghost
        XCTAssertEqual(style.backgroundColor, .clear)
    }

    func testButtonSizeHeights() {
        XCTAssertLessThan(EmeraldButton.ButtonSize.small.height, EmeraldButton.ButtonSize.medium.height)
        XCTAssertLessThan(EmeraldButton.ButtonSize.medium.height, EmeraldButton.ButtonSize.large.height)
    }

    func testButtonSizePadding() {
        XCTAssertLessThan(EmeraldButton.ButtonSize.small.horizontalPadding, EmeraldButton.ButtonSize.medium.horizontalPadding)
        XCTAssertLessThan(EmeraldButton.ButtonSize.medium.horizontalPadding, EmeraldButton.ButtonSize.large.horizontalPadding)
    }
}

// MARK: - AppearanceMode Tests

final class AppearanceModeTests: XCTestCase {

    func testSystemModeMapsToNilColorScheme() {
        XCTAssertNil(AppearanceMode.system.colorScheme)
    }

    func testLightModeMapsToLightScheme() {
        XCTAssertEqual(AppearanceMode.light.colorScheme, .light)
    }

    func testDarkModeMapsToDarkScheme() {
        XCTAssertEqual(AppearanceMode.dark.colorScheme, .dark)
    }

    func testAllCasesCount() {
        XCTAssertEqual(AppearanceMode.allCases.count, 3)
    }

    func testRawValues() {
        XCTAssertEqual(AppearanceMode.system.rawValue, "System")
        XCTAssertEqual(AppearanceMode.light.rawValue, "Light")
        XCTAssertEqual(AppearanceMode.dark.rawValue, "Dark")
    }

    func testIdentifiableId() {
        for mode in AppearanceMode.allCases {
            XCTAssertEqual(mode.id, mode.rawValue)
        }
    }

    func testIconsNotEmpty() {
        for mode in AppearanceMode.allCases {
            XCTAssertFalse(mode.icon.isEmpty, "\(mode) icon should not be empty")
        }
    }

    func testRoundTripFromRawValue() {
        for mode in AppearanceMode.allCases {
            let restored = AppearanceMode(rawValue: mode.rawValue)
            XCTAssertEqual(restored, mode)
        }
    }
}

// MARK: - AppState Appearance Tests

@MainActor
final class AppStateAppearanceTests: XCTestCase {

    /// The appearance lives in the test-only store in a test process; these tests never touch the
    /// user's preferences (they once removed and rewrote the real `appearanceMode`).
    func testDefaultAppearanceModeIsSystem() {
        TestProcessIsolation.appStorage.removeObject(forKey: "appearanceMode")
        let state = AppState()
        XCTAssertEqual(state.appearanceMode, .system)
    }

    func testSetAppearanceModePersists() {
        let state = AppState()
        state.setAppearanceMode(.dark)
        XCTAssertEqual(state.appearanceMode, .dark)
        let stored = TestProcessIsolation.appStorage.string(forKey: "appearanceMode")
        XCTAssertEqual(stored, "Dark")

        // Restore to system for test isolation
        state.setAppearanceMode(.system)
    }

    func testSetAppearanceModeLight() {
        let state = AppState()
        state.setAppearanceMode(.light)
        XCTAssertEqual(state.appearanceMode, .light)
        let stored = TestProcessIsolation.appStorage.string(forKey: "appearanceMode")
        XCTAssertEqual(stored, "Light")

        // Restore
        state.setAppearanceMode(.system)
    }
}

// MARK: - Theme Surface Colors Tests

final class ThemeSurfaceColorTests: XCTestCase {

    func testSurfacePrimaryExists() {
        XCTAssertNotNil(Theme.surfacePrimary)
    }

    func testSurfaceSecondaryExists() {
        XCTAssertNotNil(Theme.surfaceSecondary)
    }

    func testSurfaceTertiaryExists() {
        XCTAssertNotNil(Theme.surfaceTertiary)
    }

    func testSurfaceElevatedExists() {
        XCTAssertNotNil(Theme.surfaceElevated)
    }

    func testTextPrimaryExists() {
        XCTAssertNotNil(Theme.textPrimary)
    }

    func testTextSecondaryExists() {
        XCTAssertNotNil(Theme.textSecondary)
    }

    func testTextTertiaryExists() {
        XCTAssertNotNil(Theme.textTertiary)
    }

    func testDividerColorExists() {
        XCTAssertNotNil(Theme.divider)
    }

    func testEmeraldLightExists() {
        XCTAssertNotNil(Theme.emeraldLight)
    }
}

// MARK: - NSAppearance Dark Mode Detection Tests

final class NSAppearanceDarkModeTests: XCTestCase {

    func testAquaIsNotDarkMode() {
        let aqua = NSAppearance(named: .aqua)!
        XCTAssertFalse(aqua.isDarkMode)
    }

    func testDarkAquaIsDarkMode() {
        let darkAqua = NSAppearance(named: .darkAqua)!
        XCTAssertTrue(darkAqua.isDarkMode)
    }

    func testVibrantLightIsNotDarkMode() {
        let vibrantLight = NSAppearance(named: .vibrantLight)!
        XCTAssertFalse(vibrantLight.isDarkMode)
    }

    func testVibrantDarkIsDarkMode() {
        let vibrantDark = NSAppearance(named: .vibrantDark)!
        XCTAssertTrue(vibrantDark.isDarkMode)
    }
}
