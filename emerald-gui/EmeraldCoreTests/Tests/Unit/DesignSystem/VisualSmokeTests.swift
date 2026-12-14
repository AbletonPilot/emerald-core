import SwiftUI
import XCTest

@testable import EmeraldCore

/// G5 render-smoke goldens (docs/design-direction.md §4) — renders key
/// design-system components in BOTH color schemes via `ImageRenderer` and
/// asserts they produce a non-empty image. Catches "component crashes or
/// renders to nothing in one theme" regressions without a pixel-diffing
/// dependency (repo rule: no new deps without approval).
///
/// Components under test are bridge-free on purpose: nothing here may touch
/// `EmeraldBridge`/FFI, so the suite stays hermetic.
@MainActor
final class VisualSmokeTests: XCTestCase {

    func testFileConfirmationHidesDecorativeSymbolsAndRestoresReviewFocus() throws {
        let root = SourceContractResources.root.appendingPathComponent("EmeraldCore/Features/Files")
        let preview = try String(contentsOf: root.appendingPathComponent("DuplicatePreviewSheet.swift"), encoding: .utf8)
        XCTAssertEqual(preview.components(separatedBy: ".accessibilityHidden(true)").count - 1, 2,
                       "SF Symbol names must not misidentify a PDF or duplicate the confirmation title")
        // The shared confirm button carries the dangerFill tint and no Return shortcut.
        XCTAssertTrue(preview.contains("ConfirmDestructiveButton("))
        XCTAssertFalse(preview.contains(".foregroundStyle(.tertiary)"), "Confirmation locations are essential file identity context")
        for file in ["DuplicatesView.swift", "SimilarImagesView.swift"] {
            let source = try String(contentsOf: root.appendingPathComponent(file), encoding: .utf8)
            // Review is the shared result bar's primary; focus comes back to it after the sheet.
            XCTAssertTrue(source.contains("@FocusState private var isReviewFocused: Bool"), file)
            XCTAssertTrue(source.contains("primaryFocus: $isReviewFocused"), file)
            XCTAssertTrue(source.contains("onDismiss:"), file)
            XCTAssertTrue(source.contains("isReviewFocused = true"), file)
            XCTAssertTrue(source.contains("primaryAccessibilityFocus: $isReviewAccessibilityFocused"), file)
            XCTAssertTrue(source.contains("isReviewAccessibilityFocused = true"), file)
        }
    }

    func testProminentActionsDoNotUseBrightStatusInkAsTheirFill() throws {
        let files = ["Cleanup/SystemJunkIdleWorkspace", "Cleanup/TrashAccessView", "Cleanup/MailAttachmentsView", "Cleanup/BrokenPreferencesView",
                     "Files/DuplicatesView", "Files/SimilarImagesView", "Files/LargeOldFilesView", "Files/DownloadsCleanupView"]
        let pattern = #"\.buttonStyle\(\.borderedProminent\)[\s\S]{0,140}?\.tint\(Theme\.(cleanup|files)\)"#
        for file in files {
            let url = SourceContractResources.root.appendingPathComponent("EmeraldCore/Features/\(file).swift")
            let source = try String(contentsOf: url, encoding: .utf8)
            XCTAssertNil(source.range(of: pattern, options: .regularExpression), file + ": bright Dark-mode status ink is not a white-label action fill")
        }
        for fill in [Theme.emeraldDeep, Theme.dangerFill] {
            let rgb = try XCTUnwrap(NSColor(fill).usingColorSpace(.sRGB))
            let channels: [Double] = [Double(rgb.redComponent), Double(rgb.greenComponent), Double(rgb.blueComponent)]
            let linear: [Double] = channels.map { value in
                value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
            }
            let luminance = zip(linear, [0.2126, 0.7152, 0.0722]).map(*).reduce(0, +)
            XCTAssertGreaterThanOrEqual(1.05 / (luminance + 0.05), 4.5)
        }
    }

    private let actionMarker = Color(.sRGB, red: 1, green: 0, blue: 1, opacity: 1)
    private let contextMarker = Color(.sRGB, red: 0, green: 1, blue: 1, opacity: 1)

    private func assertRenders(
        _ view: some View,
        _ name: String,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        for scheme in [ColorScheme.light, ColorScheme.dark] {
            let renderer = ImageRenderer(
                content: view
                    .environment(\.colorScheme, scheme)
                    .frame(width: 360, height: 240)
            )
            renderer.scale = 1
            guard let image = renderer.cgImage else {
                XCTFail("\(name) failed to render in \(scheme)", file: file, line: line)
                continue
            }
            XCTAssertGreaterThan(image.width, 0, "\(name) \(scheme) width", file: file, line: line)
            XCTAssertGreaterThan(image.height, 0, "\(name) \(scheme) height", file: file, line: line)
        }
    }

    private func render(
        _ view: some View,
        width: CGFloat,
        height: CGFloat
    ) -> CGImage? {
        let renderer = ImageRenderer(
            content: view.frame(width: width, height: height)
        )
        renderer.scale = 1
        return renderer.cgImage
    }

    private func countPixels(
        in image: CGImage,
        matching predicate: (UInt8, UInt8, UInt8, UInt8) -> Bool
    ) -> Int {
        let width = image.width
        let height = image.height
        let bytesPerRow = width * 4
        var pixels = [UInt8](repeating: 0, count: bytesPerRow * height)
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGBitmapInfo.byteOrder32Big.rawValue
            | CGImageAlphaInfo.premultipliedLast.rawValue

        let drewImage = pixels.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress,
                width: width,
                height: height,
                bitsPerComponent: 8,
                bytesPerRow: bytesPerRow,
                space: colorSpace,
                bitmapInfo: bitmapInfo
            ) else {
                return false
            }
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }

        guard drewImage else { return 0 }

        var count = 0
        for offset in stride(from: 0, to: pixels.count, by: 4) {
            if predicate(
                pixels[offset],
                pixels[offset + 1],
                pixels[offset + 2],
                pixels[offset + 3]
            ) {
                count += 1
            }
        }
        return count
    }

    func testCrystalIconRendersBothSchemes() {
        assertRenders(CrystalIcon().frame(width: 96, height: 96), "CrystalIcon")
    }

    func testStatPillRendersBothSchemes() {
        assertRenders(
            StatPill(
                icon: "internaldrive",
                value: "1.2 GB",
                label: "Freed",
                color: Theme.emerald,
                countUp: .bytes(1_200_000_000)
            ),
            "StatPill"
        )
    }

    func testScanHeroRendersBothSchemes() {
        assertRenders(
            ScanHero(size: 168) { Text("42%") },
            "ScanHero"
        )
    }

    #if DIRECT_DISTRIBUTION
    func testLockedBadgeRendersBothSchemes() {
        assertRenders(LockedBadge(), "LockedBadge")
    }
    #endif

    func testIdleHeroRendersBothSchemes() {
        assertRenders(
            IdleHero(
                icon: "sparkles",
                tint: Theme.emerald,
                title: "System Junk",
                subtitle: "Run a comprehensive scan"
            ) {
                CircularScanButton(title: "Scan") {}
            },
            "IdleHero"
        )
    }

    func testIdleHeroKeepsOneScrollableFormDuringNativeControlChanges() throws {
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Components/IdleHero.swift"), encoding: .utf8)
        let start = try XCTUnwrap(source.range(of: "var body: some View"))
        let end = try XCTUnwrap(source.range(of: "struct CircularScanButton"))
        let body = String(source[start.lowerBound..<end.lowerBound])
        // Stable logical assertion locations; XCTest may still consult compiler
        // source context when collecting a failure's diagnostics.
        XCTAssertFalse(body.contains("ViewThatFits"), "Do not measure competing native form trees", file: #fileID)
        XCTAssertEqual(body.components(separatedBy: "StateCard(").count - 1, 1, "One mounted form", file: #fileID)
        XCTAssertEqual(body.components(separatedBy: "cta()").count - 1, 1, "One primary action", file: #fileID)
        XCTAssertTrue(body.contains("ScrollView"), "Small windows scroll instead of clipping", file: #fileID)
    }

    func testIdleHeroKeepsCompleteContextAndPrimaryActionVisibleAtDefaultWindowHeight() throws {
        let actionSize = CGSize(width: 220, height: 44)
        let contextSize = CGSize(width: 640, height: 300)
        let hero = IdleHero(
            icon: "sparkles",
            tint: .red,
            title: "System Scan",
            subtitle: "Review what will be checked before starting"
        ) {
            Rectangle()
                .fill(self.actionMarker)
                .frame(width: actionSize.width, height: actionSize.height)
        } extra: {
            Rectangle()
                .fill(self.contextMarker)
                .frame(width: contextSize.width, height: contextSize.height)
        }

        // ScrollView contains an AppKit scroll view; ImageRenderer does not
        // rasterize that platform hierarchy. Inspect the mounted native form.
        let hosting = NSHostingView(rootView: hero.frame(width: 820, height: 720))
        hosting.frame = NSRect(x: 0, y: 0, width: 820, height: 720)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = hosting
        window.orderFront(nil)
        defer { window.close() }
        hosting.layoutSubtreeIfNeeded()
        hosting.displayIfNeeded()
        let bitmap = try XCTUnwrap(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
        hosting.cacheDisplay(in: hosting.bounds, to: bitmap)
        let image = try XCTUnwrap(bitmap.cgImage)
        let actionPixels = countPixels(in: image) { red, green, blue, alpha in
            red > 180 && green < 80 && blue > 180 && alpha > 245
        }
        let contextPixels = countPixels(in: image) { red, green, blue, alpha in
            red < 80 && green > 180 && blue > 180 && alpha > 245
        }
        print("IdleHero native visible marker pixels: action=\(actionPixels), context=\(contextPixels), image=\(image.width)x\(image.height)")
        let pixelScale = Double(image.width * image.height) / (820 * 720)

        XCTAssertGreaterThan(
            actionPixels,
            Int(actionSize.width * actionSize.height * pixelScale * 0.98),
            "The primary action must be fully visible without scrolling at the app's default height"
        )
        XCTAssertGreaterThan(
            contextPixels,
            Int(contextSize.width * contextSize.height * pixelScale * 0.98),
            "The complete safety/context slot must stay above the fold with the primary action"
        )
    }

    func testWorkspacePreflightRendersBothSchemes() {
        assertRenders(
            WorkspacePreflightView(
                configuration: .systemJunkFixture,
                tint: Theme.cleanup
            ) {
                CircularScanButton(title: "Scan") {}
            },
            "WorkspacePreflight"
        )
    }

    func testWorkspacePreflightKeepsFixedActionVisibleAtMinimumContentHeight() throws {
        let actionSize = CGSize(width: 220, height: 44)
        let preflight = WorkspacePreflightView(
            configuration: .systemJunkFixture,
            tint: Theme.cleanup
        ) {
            Rectangle()
                .fill(self.actionMarker)
                .frame(width: actionSize.width, height: actionSize.height)
        }

        // The action sits in the state card inside a scroll view, which ImageRenderer does not
        // rasterize: inspect the mounted native form, as the IdleHero test does.
        let hosting = NSHostingView(rootView: preflight.frame(width: 1048, height: 650))
        hosting.frame = NSRect(x: 0, y: 0, width: 1048, height: 650)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = hosting
        window.orderFront(nil)
        defer { window.close() }
        hosting.layoutSubtreeIfNeeded()
        hosting.displayIfNeeded()
        let bitmap = try XCTUnwrap(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
        hosting.cacheDisplay(in: hosting.bounds, to: bitmap)
        let image = try XCTUnwrap(bitmap.cgImage)
        let actionPixels = countPixels(in: image) { red, green, blue, alpha in
            red > 180 && green < 80 && blue > 180 && alpha > 245
        }
        let pixelScale = Double(image.width * image.height) / (1048 * 650)

        XCTAssertGreaterThan(
            actionPixels,
            Int(actionSize.width * actionSize.height * pixelScale * 0.98),
            "The workspace action must be fully visible without scrolling at minimum window height"
        )
    }

    func testWorkspaceStatusUsesReadableTextInsteadOfBrightCategoryTint() throws {
        var rendered: CGImage?
        try XCTUnwrap(NSAppearance(named: .aqua)).performAsCurrentDrawingAppearance {
            // The status is the state card's title now; only the emblem carries the category colour.
            rendered = render(
                StateCard(title: "Ready to scan") {
                    HeroEmblem(symbol: "folder", tint: Color(red: 0, green: 1, blue: 0))
                }
                .tint(Color(red: 0, green: 1, blue: 0))
                .environment(\.colorScheme, .light)
                .background(Color.white),
                width: 680, height: 260
            )
        }
        let image = try XCTUnwrap(rendered)
        // Dark neutral ink must come from the status text, not the bright category colour.
        let readableTextPixels = countPixels(in: image) { red, green, blue, alpha in
            alpha > 240 && red < 100 && green < 100 && blue < 100
                && abs(Int(red) - Int(green)) < 5 && abs(Int(green) - Int(blue)) < 5
        }
        XCTAssertGreaterThan(readableTextPixels, 20)
    }

    func testPrimaryScanActionUsesBrandAccentAcrossFeatureTints() throws {
        let image = try XCTUnwrap(render(
            CircularScanButton(title: "Scan", tint: .red) {},
            width: 240,
            height: 100
        ))
        let emeraldPixels = countPixels(in: image) { red, green, blue, alpha in
            red < 80
                && (55...130).contains(green)
                && (30...115).contains(blue)
                && alpha > 245
        }
        let redFeatureTintPixels = countPixels(in: image) { red, green, blue, alpha in
            red > 140 && green < 100 && blue < 100 && alpha > 245
        }

        XCTAssertGreaterThan(
            emeraldPixels,
            1_000,
            "The compact native primary action must retain a substantial emeraldDeep fill"
        )
        XCTAssertLessThan(
            redFeatureTintPixels,
            100,
            "Feature tint must not replace emeraldDeep as the primary action color"
        )
    }

    func testPrimaryScanActionAccessibilityContractUsesClearSafetyLanguage() {
        XCTAssertEqual(CircularScanButton.accessibilityIdentifier, "scan.primary")
        XCTAssertTrue(
            CircularScanButton.accessibilityHint.localizedCaseInsensitiveContains(
                "review results before"
            ),
            "The scan hint must set the expectation that users review results before changes"
        )
    }

    func testCircularScanButtonRendersBothSchemes() {
        assertRenders(CircularScanButton(title: "Scan") {}, "CircularScanButton")
    }

    func testAboutViewRendersBothSchemes() {
        assertRenders(AboutView(), "AboutView")
    }

    func testCleanupResultViewRendersBothSchemes() {
        let summary = CleanSummary(
            filesDeleted: 128,
            bytesFreed: 2_400_000_000,
            durationSecs: 3.5,
            errors: []
        )
        assertRenders(
            CleanupResultView(summary: summary, originalSize: 3_000_000_000),
            "CleanupResultView"
        )
    }
}

final class ScanControlLocalizationTests: XCTestCase {
    func testEverySupportedLocaleProvidesScanAndPreflightCopy() throws {
        let locales = ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"]
        let keys = [
            "scan.status.ready",
            "scan.primary.hint",
            "systemJunk.preflight.subtitle",
            "systemJunk.preflight.scope.userCaches.title",
            "systemJunk.preflight.scope.userCaches.detail",
            "systemJunk.preflight.scope.userLogs.title",
            "systemJunk.preflight.scope.userLogs.detail",
            "systemJunk.preflight.scope.library.title",
            "systemJunk.preflight.status.ready",
            "systemJunk.preflight.status.permission",
            "systemJunk.preflight.workflow.title",
            "systemJunk.preflight.workflow.grant.title",
            "systemJunk.preflight.workflow.grant.detail",
            "systemJunk.preflight.workflow.review.title",
            "systemJunk.preflight.workflow.review.detail",
            "systemJunk.preflight.workflow.confirm.title",
            "systemJunk.preflight.workflow.confirm.detail",
            "systemJunk.access.chooseLibrary",
            "systemJunk.access.denied",
            "systemJunk.access.stale",
            "systemJunk.review.rescanRequired",
            "systemJunk.category.userCache",
            "systemJunk.category.userLog",
        ]

        for locale in locales {
            let localizationURL = try XCTUnwrap(
                Bundle.main.url(forResource: locale, withExtension: "lproj"),
                "Missing \(locale).lproj from the app bundle"
            )
            let bundle = try XCTUnwrap(Bundle(url: localizationURL))

            for key in keys {
                let sentinel = "__missing_\(key)__"
                XCTAssertNotEqual(
                    bundle.localizedString(forKey: key, value: sentinel, table: "Localizable"),
                    sentinel,
                    "Missing \(key) in \(locale).lproj"
                )
            }
        }
    }

    func testEnglishScanSafetyCopyPromisesReviewBeforeChanges() throws {
        let localizationURL = try XCTUnwrap(
            Bundle.main.url(forResource: "en", withExtension: "lproj")
        )
        let bundle = try XCTUnwrap(Bundle(url: localizationURL))

        XCTAssertEqual(
            bundle.localizedString(forKey: "scan.status.ready", value: nil, table: "Localizable"),
            "Ready to scan"
        )
        XCTAssertEqual(
            bundle.localizedString(forKey: "scan.primary.hint", value: nil, table: "Localizable"),
            "Starts the scan. You can review results before changes are made."
        )
    }
}

final class NetworkMonitorLocalizationTests: XCTestCase {
    func testEverySupportedLocaleResolvesNetworkSubtitleInsteadOfShowingItsKey() throws {
        let locales = ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"]
        let key = "network.subtitle"

        for locale in locales {
            let localizationURL = try XCTUnwrap(
                Bundle.main.url(forResource: locale, withExtension: "lproj"),
                "Missing \(locale).lproj from the app bundle"
            )
            let bundle = try XCTUnwrap(Bundle(url: localizationURL))

            XCTAssertNotEqual(
                bundle.localizedString(forKey: key, value: key, table: "Localizable"),
                key,
                "Missing \(key) in \(locale).lproj"
            )
        }
    }
}

/// Every translation must take the same arguments as English, by position and type.
/// A Korean string that reordered `%@` and `%lld` without positions crashed the
/// single-app uninstall confirmation (an object read from an integer slot).
final class LocalizationFormatContractTests: XCTestCase {
    private static let translations = ["ko", "ja", "zh-Hans", "fr", "de", "es"]
    private static let pattern = try! NSRegularExpression(
        pattern: #"%(?:(\d+)\$)?[-+ #0']*(?:\d+|\*)?(?:\.(?:\d+|\*))?(hh|h|ll|l|q|L|z|t|j)?([diouxXcCfFeEgGaAsSp@%])"#)

    /// Each argument's position and conversion (`lld`, `@`, …). Nil when a string
    /// mixes numbered and unnumbered arguments, which is undefined.
    static func arguments(_ format: String) -> [Int: String]? {
        var result: [Int: String] = [:]
        var implicit = 0, numbered = false, unnumbered = false
        let text = format as NSString
        for match in pattern.matches(in: format, range: NSRange(location: 0, length: text.length)) {
            let conversion = text.substring(with: match.range(at: 3))
            if conversion == "%" { continue }
            let length = match.range(at: 2).location == NSNotFound ? "" : text.substring(with: match.range(at: 2))
            let position: Int
            if match.range(at: 1).location != NSNotFound {
                position = Int(text.substring(with: match.range(at: 1)))!
                numbered = true
            } else {
                implicit += 1
                position = implicit
                unnumbered = true
            }
            result[position] = length + conversion
        }
        return numbered && unnumbered ? nil : result
    }

    private func table(_ locale: String) throws -> [String: String] {
        let url = try XCTUnwrap(Bundle.main.url(forResource: "Localizable", withExtension: "strings",
                                                subdirectory: nil, localization: locale), locale)
        return try XCTUnwrap(NSDictionary(contentsOf: url) as? [String: String], locale)
    }

    func testEveryTranslationTakesTheSameArgumentsAsEnglish() throws {
        let english = try table("en")
        var failures: [String] = []
        for locale in Self.translations {
            let translated = try table(locale)
            for (key, base) in english {
                guard let text = translated[key] else { failures.append("\(locale) missing \(key)"); continue }
                let expected = Self.arguments(base), actual = Self.arguments(text)
                if expected == nil || actual == nil || expected != actual {
                    failures.append("\(locale) \(key): \(text)")
                }
            }
        }
        XCTAssertEqual(failures, [], failures.joined(separator: "\n"))
    }

    /// The call sites as the app makes them, rendered in every language. Guarded by the
    /// contract check so a broken string fails here instead of crashing the test host.
    func testUninstallAndTrashSummariesRenderInEveryLanguage() throws {
        let english = try table("en")
        for locale in ["en"] + Self.translations {
            let strings = try table(locale)
            func render(_ key: String, _ arguments: CVarArg...) -> String? {
                guard let format = strings[key], let base = english[key],
                      Self.arguments(format) == Self.arguments(base) else {
                    XCTFail("\(locale) \(key) does not take the English arguments")
                    return nil
                }
                return String(format: format, arguments: arguments)
            }
            if let text = render("applications.confirm.uninstall.messagePreview", "Safari", "12.3 MB", 3) {
                XCTAssertTrue(text.contains("Safari") && text.contains("12.3 MB") && text.contains("3"), "\(locale): \(text)")
            }
            if let text = render("trashbins.status.freed", "1.2 GB", UInt64(40)) {
                XCTAssertTrue(text.contains("1.2 GB") && text.contains("40"), "\(locale): \(text)")
            }
            if let text = render("trashbins.status.found", 2, UInt64(40)) {
                XCTAssertTrue(text.contains("2") && text.contains("40"), "\(locale): \(text)")
            }
            if let text = render("applications.bulk.uninstall.messagePreview", 2, 7, "3.4 GB") {
                XCTAssertTrue(text.contains("3.4 GB") && text.contains("7"), "\(locale): \(text)")
            }
        }
    }
}
