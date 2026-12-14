import Foundation
import XCTest
import SwiftUI
import AppKit
@preconcurrency import EmeraldRustFFI

@testable import EmeraldCore

final class StorageB3RegressionTests: XCTestCase {
    func testEmptySearchDoesNotSpeakItsDecorativeFolderSymbol() throws {
        let source = try String(contentsOf: storageFeatureRoot.appendingPathComponent("SpaceLensView.swift"), encoding: .utf8)
        let start = try XCTUnwrap(source.range(of: "private var emptyStateView: some View"))
        let end = try XCTUnwrap(source.range(of: "private func errorView", range: start.upperBound..<source.endIndex))
        let empty = source[start.lowerBound..<end.lowerBound]
        XCTAssertTrue(empty.contains(".accessibilityHidden(true)"))
        XCTAssertTrue(empty.contains("\"spaceLens.empty.title\""))
        XCTAssertTrue(empty.contains("\"spaceLens.empty.search\""))
    }
    func testMapKeepsExplorationAndAccessibleSelectionWithoutOverlayControls() throws {
        let source = try String(contentsOf: storageFeatureRoot.appendingPathComponent("SpaceLensComponents.swift"), encoding: .utf8)
        let start = try XCTUnwrap(source.range(of: "struct TreemapCell: View"))
        let end = try XCTUnwrap(source.range(of: "// MARK: - TreemapLayout"))
        let cell = source[start.lowerBound..<end.lowerBound]
        XCTAssertFalse(cell.contains(".accessibilityIdentifier(\"storage.map.selection\")"))
        XCTAssertFalse(cell.contains("storage.map.protectionBadge"))
        XCTAssertFalse(cell.contains("name.prefix(3)"), "Tiny cells show no misleading three-character labels")
        XCTAssertFalse(cell.contains("? 34"), "No phantom badge gutter beside labels")
        XCTAssertTrue(cell.contains(".accessibilityActions"))
        XCTAssertTrue(cell.contains("if presentation.showsSelectionControl"))
        XCTAssertTrue(cell.contains("action: onToggleSelection"))
        XCTAssertTrue(cell.contains("Button(action: onPrimaryAction)"))
        XCTAssertTrue(cell.contains("dash: isSelected ? [5, 3] : []"))
        XCTAssertTrue(source.contains("if item.entry.removable"))
        XCTAssertTrue(source.contains("action: interaction.activateSelectionControl"))
    }
    @MainActor
    func testTreemapPaletteHasReadableBlackLabels() throws {
        for color in TreemapView.cellColors {
            let rgb = try XCTUnwrap(NSColor(color).usingColorSpace(.sRGB))
            let channels = [rgb.redComponent, rgb.greenComponent, rgb.blueComponent].map { c in
                c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
            }
            let luminance = zip(channels, [0.2126, 0.7152, 0.0722]).map(*).reduce(0, +)
            XCTAssertGreaterThanOrEqual((luminance + 0.05) / 0.05, 4.5)
        }
    }
    func testBoundedTreemapTimingSamples() {
        for count in [128, 1_024, 4_096] {
            let entries = (0..<count).map { i in
                FfiDiskUsageEntry(nodeId: "timing-\(i)", displayName: "Synthetic \(i)", locationLabel: "Fixture",
                    size: UInt64((i % 97) + 1), fileCount: 1, folderCount: 0, depth: 1, kind: .file, category: .other, removable: true, sharedContent: nil)
            }
            var samples: [Double] = []
            for _ in 0..<3 {
                let start = Date()
                let result = TreemapLayout.compute(entries: entries, in: CGRect(x: 0, y: 0, width: 800, height: 500))
                samples.append(Date().timeIntervalSince(start) * 1_000)
                XCTAssertEqual(result.count, count)
            }
            print("B3_LAYOUT_SAMPLE count=\(count) milliseconds=\(samples)")
        }
    }
    func testControlsNameTheirTargetsAndScanningHasNoInventedPercentage() throws {
        let components = try String(contentsOf: storageFeatureRoot.appendingPathComponent("SpaceLensComponents.swift"), encoding: .utf8)
        let view = try String(contentsOf: storageFeatureRoot.appendingPathComponent("SpaceLensView.swift"), encoding: .utf8)
        let summary = try String(contentsOf: storageFeatureRoot.appendingPathComponent("StorageSummaryBar.swift"), encoding: .utf8)
        let review = try String(contentsOf: storageFeatureRoot.appendingPathComponent("StorageReviewSheet.swift"), encoding: .utf8)
        XCTAssertTrue(components.contains("selectionLabel(isSelected: isSelected)"))
        let reporter = try XCTUnwrap(components.range(of: "private struct StorageFocusReporter"))
        let reporterEnd = try XCTUnwrap(components.range(of: "private extension View", range: reporter.upperBound..<components.endIndex))
        XCTAssertFalse(components[reporter.lowerBound..<reporterEnd.lowerBound].contains(".focusable()"),
            "Native Buttons already focus; an extra focusable wrapper adds invisible group stops.")
        XCTAssertTrue(view.contains(".accessibilityLabel(String(localized: \"spaceLens.search.placeholder\"))"))
        XCTAssertTrue(view.contains(".accessibilityIdentifier(\"storage.exclusions.open\")"))
        XCTAssertTrue(view.contains("identifier: \"storage.scan.cancel\""))
        XCTAssertFalse(view.contains("ProgressView(value: scanningProgress.percentage"))
        XCTAssertTrue(summary.contains("\"storage.logicalSize\""))
        XCTAssertTrue(summary.contains("\"storage.scope.logical\""))
        XCTAssertTrue(review.contains(".keyboardShortcut(.cancelAction)"))
    }

    func testSharedFileReceiptUsesLocalLogicalSizeNotMapContribution() {
        let item = FfiDiskUsageEntry(nodeId: "shared-alias", displayName: "Alias", locationLabel: "Fixture",
            size: 0, fileCount: 1, folderCount: 0, depth: 1, kind: .file, category: .other,
            removable: true, sharedContent: FfiStorageSharedContent(contentSize: 23, hardLinkCount: 1))
        let review = StorageReviewPresentation(grantLabel: "Fixture", items: [item], totalBytes: 23)
        let result = FfiStorageCleanupResult(items: [.init(candidateId: item.nodeId, safeLabel: item.displayName, bytes: 23, terminal: .movedToTrash)],
            filesMoved: 1, bytesMoved: 23, terminal: .completed)
        let presentation = StorageCleanupPresentation(review: review, result: result)
        XCTAssertTrue(presentation.isCompleteSuccess)
        XCTAssertEqual(presentation.movedCount, 1)
        XCTAssertEqual(presentation.movedBytes, 23)
        XCTAssertFalse(presentation.hasUnverifiedReceipts)
    }

    func testTreemapAreasMatchContributionAndStayInsideBounds() {
        let bounds = CGRect(x: 0, y: 0, width: 600, height: 320)
        let entries = [60, 30, 10].enumerated().map { i, size in
            FfiDiskUsageEntry(nodeId: "node-\(i)", displayName: "Entry \(i)", locationLabel: "Fixture",
                size: UInt64(size), fileCount: 1, folderCount: 0, depth: 1, kind: .file, category: .other, removable: true, sharedContent: nil)
        }
        for item in TreemapLayout.compute(entries: entries, in: bounds) {
            XCTAssertEqual(item.rect.width * item.rect.height / (bounds.width * bounds.height), Double(item.entry.size) / 100, accuracy: 0.000001)
            XCTAssertTrue(bounds.insetBy(dx: -0.001, dy: -0.001).contains(item.rect))
        }
    }
}

@MainActor
final class StorageB3HostedTests: XCTestCase {
    /// SwiftUI publishes its in-process AX tree only with both attributes (same as
    /// SystemJunkConfirmationTests); test host only, restored at teardown, no macOS permission change.
    private func enableHostedAccessibility() {
        let attributes = ["AXManualAccessibility", "AXEnhancedUserInterface"].map {
            NSAccessibility.Attribute(rawValue: $0)
        }
        let previous = attributes.map { NSApp.accessibilityAttributeValue($0) }
        for attribute in attributes { NSApp.accessibilitySetValue(true, forAttribute: attribute) }
        addTeardownBlock { @MainActor in
            for (attribute, value) in zip(attributes, previous) {
                NSApp.accessibilitySetValue(value, forAttribute: attribute)
            }
        }
    }

    func testStorageListUsesNativeCheckboxAndMapHasNoSelectionBadgeAtAnyCellSize() async throws {
        let entry = FfiDiskUsageEntry(nodeId: "synthetic-map-cell", displayName: "Long synthetic file name.bin", locationLabel: "Fixture",
            size: 8, fileCount: 1, folderCount: 0, depth: 1, kind: .file, category: .other, removable: true, sharedContent: nil)
        enableHostedAccessibility()
        func attr(_ object: NSObject, _ name: String) -> Any? {
            let selector = NSSelectorFromString(name)
            return object.responds(to: selector) ? object.perform(selector)?.takeUnretainedValue() : nil
        }
        func all(_ object: NSObject, _ depth: Int = 0) -> [NSObject] {
            guard depth < 25 else { return [] }
            return [object] + ((attr(object, "accessibilityChildren") as? [NSObject]) ?? []).flatMap { all($0, depth + 1) }
        }
        for selected in [false, true] {
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 540, height: 140), styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            var toggles = 0
            window.contentView = NSHostingView(rootView: FolderRow(entry: entry, parentSize: 8, isHighlighted: false, isSelected: selected,
                onHighlight: { _ in }, onToggleSelection: { toggles += 1 }, onDrillDown: { XCTFail("Selection must not drill") }, onAction: { _ in }))
            window.makeKeyAndOrderFront(nil); await Task.yield(); window.contentView!.layoutSubtreeIfNeeded()
            defer { window.close() }
            let checkbox = try XCTUnwrap(all(window.contentView!).first { attr($0, "accessibilityRole") as? String == "AXCheckBox" })
            print("B4_NATIVE_CHECKBOX selected=\(selected) role=\(String(describing: attr(checkbox, "accessibilityRole"))) value=\(String(describing: attr(checkbox, "accessibilityValue"))) label=\(String(describing: attr(checkbox, "accessibilityLabel")))")
            fflush(stdout)
            XCTAssertEqual(attr(checkbox, "accessibilityRole") as? String, "AXCheckBox")
            XCTAssertEqual((attr(checkbox, "accessibilityValue") as? NSNumber)?.boolValue, selected)
            XCTAssertTrue((attr(checkbox, "accessibilityLabel") as? String ?? "").contains(entry.displayName))
            let selector = NSSelectorFromString("accessibilityPerformPress")
            XCTAssertTrue(checkbox.responds(to: selector))
            _ = checkbox.perform(selector)
            await Task.yield()
            print("B4_NATIVE_CHECKBOX callbacks=\(toggles)")
            fflush(stdout)
            XCTAssertEqual(toggles, 1)
        }
        for size in [CGSize(width: 24, height: 24), CGSize(width: 44, height: 44), CGSize(width: 180, height: 120)] {
            let cell = TreemapCell(entry: entry, rect: CGRect(origin: .zero, size: size), color: TreemapView.cellColors[0], totalSize: 8, isHovered: false)
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 220, height: 180), styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = NSHostingView(rootView: cell.frame(width: size.width, height: size.height))
            window.makeKeyAndOrderFront(nil); await Task.yield(); window.contentView!.layoutSubtreeIfNeeded()
            defer { window.close() }
            let nodes = all(window.contentView!)
            XCTAssertTrue(nodes.contains { attr($0, "accessibilityRole") as? String == "AXButton" && (attr($0, "accessibilityLabel") as? String ?? "").contains(entry.displayName) })
            XCTAssertFalse(nodes.contains { attr($0, "accessibilityIdentifier") as? String == "storage.map.selection" })
        }
    }
    func testStorageSearchInstallsAnExplicitNativeKeyView() {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 100), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let field = StorageSearchField.SearchField(frame: NSRect(x: 10, y: 10, width: 500, height: 24))
        window.contentView!.addSubview(field)
        window.makeKeyAndOrderFront(nil)
        defer { window.close() }
        XCTAssertTrue(window.initialFirstResponder === field)
        XCTAssertTrue(window.makeFirstResponder(field))
        field.stringValue = "bp-native-valid-xml.plist"
        XCTAssertNotNil(field.currentEditor())
        XCTAssertEqual(field.stringValue, "bp-native-valid-xml.plist")
    }
    func testNativeCheckboxAndLongReviewFooterInBothThemes() async throws {
        let name = String(repeating: "긴이름-LongName-", count: 12).decomposedStringWithCanonicalMapping
        let file = FfiLargeFile(candidateId: "synthetic-only", displayName: name, locationLabel: "Fixture / Deep / Location",
            size: 10_485_760, ageDays: 400)
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            let rowWindow = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 820, height: 150), styleMask: [.titled], backing: .buffered, defer: false)
            rowWindow.isReleasedWhenClosed = false
            rowWindow.appearance = NSAppearance(named: appearance)
            rowWindow.contentView = NSHostingView(rootView: FileRow(file: file, isSelected: false, onToggle: {}, onDelete: { XCTFail("No execution") }))
            rowWindow.makeKeyAndOrderFront(nil)
            await Task.yield()
            enableHostedAccessibility()
            defer { rowWindow.close() }
            func attr(_ object: NSObject, _ name: String) -> Any? {
                let selector = NSSelectorFromString(name)
                return object.responds(to: selector) ? object.perform(selector)?.takeUnretainedValue() : nil
            }
            func all(_ object: NSObject, _ depth: Int = 0) -> [NSObject] {
                guard depth < 25 else { return [] }
                return [object] + ((attr(object, "accessibilityChildren") as? [NSObject]) ?? []).flatMap { all($0, depth + 1) }
            }
            rowWindow.contentView!.layoutSubtreeIfNeeded()
            let checkbox = try XCTUnwrap(all(rowWindow.contentView!).first { attr($0, "accessibilityRole") as? String == "AXCheckBox" })
            XCTAssertTrue((attr(checkbox, "accessibilityLabel") as? String ?? "").contains("Fixture / Deep / Location"))

            let items = (0..<32).map { index in
                FfiDiskUsageEntry(nodeId: "synthetic-\(index)", displayName: name, locationLabel: file.locationLabel,
                    size: 8, fileCount: 1, folderCount: 0, depth: 1, kind: .file, category: .other, removable: true, sharedContent: nil)
            }
            let review = StorageReviewPresentation(grantLabel: "Fixture", items: items, totalBytes: 256)
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 460), styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false; window.appearance = NSAppearance(named: appearance)
            window.contentView = NSHostingView(rootView: StorageReviewSheet(review: review, isExecuting: false, onCancel: {}, onConfirmTrash: { XCTFail("No execution") }))
            window.makeKeyAndOrderFront(nil); await Task.yield()
            window.contentView!.layoutSubtreeIfNeeded()
            let cancel = try XCTUnwrap(all(window.contentView!).first { attr($0, "accessibilityIdentifier") as? String == "storage.review.cancel" })
            XCTAssertEqual(attr(cancel, "accessibilityRole") as? String, "AXButton")
            window.close()
        }
    }
}

final class StorageLocalizationTests: XCTestCase {
    func testEveryStorageKeyExistsInAllSevenLocales() throws {
        let required = Set([
            "File size limit reached", "Scan byte limit reached", "File count limit reached",
            "Scan time limit reached", "Archive depth limit reached", "Archive entry limit reached",
            "Archive inspection unsupported", "Encrypted archive unsupported", "Permission denied",
            "Input unavailable", "Item changed during scan", "Candidate memory limit reached",
            "Finding display limit reached",
            "storage.title",
            "storage.chooseFolder",
            "storage.reviewAndTrash",
            "storage.moveToTrash",
            "storage.coverage.partial",
            "storage.action.quickLook",
            "storage.action.reveal",
            "storage.action.exclude",
            "storage.entry.accessibility.label",
            "storage.entry.accessibility.selected",
            "storage.entry.accessibility.notSelected",
            "storage.entry.accessibility.protected",
            "storage.entry.accessibility.protectedHint",
            "storage.entry.accessibility.fileHint",
            "storage.entry.accessibility.folderHint",
        ]).union(try storageLocalizationKeysUsedByViews())

        try assertLocalizationKeys(
            required.sorted(),
            locales: ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"]
        )
    }

    func testCommentedStringsKeysAreNotActiveLocalizationEntries() throws {
        let source = #"""
        // "storage.comment.single" = "Not active";
        /* "storage.comment.block" = "Not active"; */
        "storage.active" = "Active";
        """#

        let entries = try activeLocalizationEntries(in: source)

        XCTAssertEqual(entries, ["storage.active": "Active"])
    }

    private func assertLocalizationKeys(_ keys: [String], locales: [String]) throws {
        let resources = guiRoot.appendingPathComponent("EmeraldCore/Resources")
        XCTAssertEqual(
            try FileManager.default.contentsOfDirectory(atPath: resources.path)
                .filter { $0.hasSuffix(".lproj") && $0 != "Base.lproj" }
                .sorted(),
            locales.map { "\($0).lproj" }.sorted()
        )

        for locale in locales {
            let file = resources
                .appendingPathComponent("\(locale).lproj/Localizable.strings")
            let source = try String(contentsOf: file, encoding: .utf8)
            let entries = try activeLocalizationEntries(in: source)
            for key in keys {
                XCTAssertTrue(
                    entries.keys.contains(key),
                    "Missing \(key) in \(locale)"
                )
            }
        }
    }

    private func activeLocalizationEntries(in source: String) throws -> [String: String] {
        let propertyList = try PropertyListSerialization.propertyList(
            from: Data(source.utf8),
            options: [],
            format: nil
        )
        return try XCTUnwrap(propertyList as? [String: String])
    }

    private func storageLocalizationKeysUsedByViews() throws -> Set<String> {
        let files = [
            "SpaceLensView.swift",
            "SpaceLensComponents.swift",
            "StorageResultsSplitView.swift",
            "StorageReviewSheet.swift",
            "StorageCoverageBanner.swift",
            "StorageSelectionBar.swift",
            "StorageSummaryBar.swift",
        ]
        let expression = try NSRegularExpression(
            pattern: #"String\(\s*localized:\s*\"((?:storage|spaceLens)\.[^\"]+)\""#
        )
        var keys: Set<String> = []
        for file in files {
            let source = try String(
                contentsOf: storageFeatureRoot.appendingPathComponent(file),
                encoding: .utf8
            )
            let range = NSRange(source.startIndex..., in: source)
            for match in expression.matches(in: source, range: range) {
                guard let keyRange = Range(match.range(at: 1), in: source) else { continue }
                keys.insert(String(source[keyRange]))
            }
        }
        return keys
    }
}

final class StorageAccessibilityTests: XCTestCase {
    func testFixtureLayoutStrategySupportsBothValidLayoutsAndRejectsHalfASwitch() {
        XCTAssertEqual(
            StorageFixtureLayoutStrategy.resolve(hasMapSwitch: true, hasListSwitch: true),
            .switchable
        )
        XCTAssertEqual(
            StorageFixtureLayoutStrategy.resolve(hasMapSwitch: false, hasListSwitch: false),
            .simultaneous
        )
        XCTAssertNil(
            StorageFixtureLayoutStrategy.resolve(hasMapSwitch: true, hasListSwitch: false)
        )
        XCTAssertNil(
            StorageFixtureLayoutStrategy.resolve(hasMapSwitch: false, hasListSwitch: true)
        )
    }

    func testProtectedEntryHintUsesSafeReasonWithoutSelectionInstructions() {
        let entry = FfiDiskUsageEntry(
            nodeId: String(repeating: "a", count: 48),
            displayName: "System Data",
            locationLabel: "Selected Storage",
            size: 1_024,
            fileCount: 1,
            folderCount: 0,
            depth: 1,
            kind: .file,
            category: .other,
            removable: false, sharedContent: nil
        )

        let presentation = StorageRowPresentation(entry: entry)
        let hint = presentation.accessibilityHint

        XCTAssertTrue(hint.contains(presentation.protectionReason))
        XCTAssertFalse(hint.localizedCaseInsensitiveContains("select"))
        XCTAssertFalse(hint.localizedCaseInsensitiveContains("deselect"))
    }

    func testStorageAccessibilityIdentifiersContainNoFixtureOrPath() throws {
        let files = [
            "SpaceLensView.swift",
            "SpaceLensComponents.swift",
            "StorageResultsSplitView.swift",
            "StorageReviewSheet.swift",
            "StorageCoverageBanner.swift",
            "StorageSelectionBar.swift",
            "StorageSummaryBar.swift",
        ]
        let expression = try NSRegularExpression(
            pattern: #"(?:\.accessibilityIdentifier\(|identifier: )\"([^\"]+)\""#
        )
        var identifiers: Set<String> = []
        for file in files {
            let source = try String(
                contentsOf: storageFeatureRoot.appendingPathComponent(file),
                encoding: .utf8
            )
            let range = NSRange(source.startIndex..., in: source)
            for match in expression.matches(in: source, range: range) {
                guard let identifierRange = Range(match.range(at: 1), in: source) else { continue }
                identifiers.insert(String(source[identifierRange]))
            }
        }

        XCTAssertTrue(identifiers.contains("storage.map.item"))
        XCTAssertTrue(identifiers.contains("storage.list.item"))
        XCTAssertTrue(identifiers.contains("storage.review.open"))
        XCTAssertTrue(identifiers.contains("storage.review.cancel"))
        XCTAssertTrue(identifiers.contains("storage.review.confirmTrash"))
        XCTAssertTrue(identifiers.contains("storage.cleanup.item"))
        let resultsSource = try String(
            contentsOf: storageFeatureRoot.appendingPathComponent("StorageResultsSplitView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(resultsSource.contains("\"storage.view.map\""))
        XCTAssertTrue(resultsSource.contains("\"storage.view.list\""))
        let reviewSource = try String(
            contentsOf: storageFeatureRoot.appendingPathComponent("StorageReviewSheet.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(reviewSource.contains("identifier: \"storage.review.sheet\""))
        XCTAssertTrue(reviewSource.contains("identifier: \"storage.cleanup.result\""))
        XCTAssertFalse(
            reviewSource.contains(
                ".frame(minWidth: 520, minHeight: 420)\n        .accessibilityIdentifier(\"storage.review.sheet\")"
            ),
            "A sheet-level identifier overrides its actionable button identifiers on macOS"
        )
        XCTAssertFalse(
            reviewSource.contains(
                ".frame(minWidth: 480, minHeight: 360)\n        .accessibilityIdentifier(\"storage.cleanup.result\")"
            ),
            "A result-level identifier overrides its item identifiers on macOS"
        )
        XCTAssertFalse(
            reviewSource.contains("Text(exclusion.exclusionId)"),
            "Storage UI must never render opaque exclusion authority"
        )
        XCTAssertTrue(identifiers.allSatisfy { identifier in
            identifier == "storage-fixture-ready"
                || (identifier.hasPrefix("storage.")
                    && !identifier.localizedCaseInsensitiveContains("fixture")
                    && !identifier.contains("/")
                    && identifier.range(of: #"[0-9a-f]{48}"#, options: .regularExpression) == nil)
        })
    }

    func testNarrowStorageViewSwitchIdentifiersBelongToClickableButtons() throws {
        let source = try String(
            contentsOf: storageFeatureRoot.appendingPathComponent("StorageResultsSplitView.swift"),
            encoding: .utf8
        )
        let narrowStart = try XCTUnwrap(source.range(of: "private var narrowWorkspace"))
        let narrowEnd = try XCTUnwrap(source.range(of: "private func handlePrimaryTap"))
        let narrowSource = source[narrowStart.lowerBound..<narrowEnd.lowerBound]

        XCTAssertTrue(narrowSource.contains("Button { viewMode = mode }"))
        XCTAssertTrue(
            narrowSource.contains(".accessibilityIdentifier(mode.storageAccessibilityIdentifier)")
        )
    }

    func testStorageListRowSemanticsBelongToPrimaryNameButton() throws {
        let source = try String(
            contentsOf: storageFeatureRoot.appendingPathComponent("SpaceLensComponents.swift"),
            encoding: .utf8
        )
        let rowStart = try XCTUnwrap(source.range(of: "struct FolderRow: View"))
        let rowSource = source[rowStart.lowerBound...]
        let primaryStart = try XCTUnwrap(
            rowSource.range(of: "Button(action: interaction.activatePrimarySurface) {")
        )
        let primaryTail = rowSource[primaryStart.lowerBound...]
        let primaryEnd = try XCTUnwrap(
            primaryTail.range(of: "\n\n                // One line that fits any language")
        )
        let primaryControl = primaryTail[..<primaryEnd.lowerBound]
        let containerStart = try XCTUnwrap(rowSource.range(of: "\n        .onHover"))
        let containerModifiers = rowSource[containerStart.lowerBound...]

        XCTAssertTrue(primaryControl.contains(".accessibilityIdentifier(\"storage.list.item\")"))
        XCTAssertTrue(primaryControl.contains(".accessibilityLabel(presentation.accessibilityLabel)"))
        XCTAssertTrue(
            primaryControl.contains(
                ".accessibilityValue(presentation.accessibilityValue(isSelected: isSelected))"
            )
        )
        XCTAssertTrue(primaryControl.contains(".accessibilityHint(presentation.accessibilityHint)"))
        XCTAssertFalse(containerModifiers.contains(".accessibilityElement(children: .contain)"))
        XCTAssertFalse(containerModifiers.contains(".accessibilityElement(children: .combine)"))
        XCTAssertFalse(containerModifiers.contains(".accessibilityIdentifier(\"storage.list.item\")"))
        XCTAssertFalse(
            containerModifiers.contains(
                ".accessibilityValue(presentation.accessibilityValue(isSelected: isSelected))"
            )
        )
    }

    /// Storage's selection lives in the shared result bar. Its own identifier is set on the bar's
    /// container, after it becomes one, so it never hides Review's identifier (a parent identifier
    /// on a plain view overrides the actionable button on macOS); Storage adds none on top.
    func testStorageSelectionSummaryDoesNotOverrideReviewButtonIdentifier() throws {
        let bar = try String(
            contentsOf: storageFeatureRoot.deletingLastPathComponent().deletingLastPathComponent()
                .appendingPathComponent("Components/ResultSummary.swift"),
            encoding: .utf8
        )
        let barBody = try XCTUnwrap(bar.range(of: "struct ResultBar: View {")).lowerBound
        let containerTail = bar[barBody...]
        let contain = try XCTUnwrap(containerTail.range(of: ".accessibilityElement(children: .contain)"))
        let barIdentifier = try XCTUnwrap(containerTail.range(of: ".accessibilityIdentifier(identifier ?? "))
        XCTAssertLessThan(contain.lowerBound, barIdentifier.lowerBound,
                          "The bar becomes its own element before it is named")
        XCTAssertTrue(containerTail.contains(".accessibilityIdentifier(primary.identifier ?? "))

        let view = try String(contentsOf: storageFeatureRoot.appendingPathComponent("SpaceLensView.swift"),
                              encoding: .utf8)
        let selection = try XCTUnwrap(view.range(of: "private var selectionBar: some View {"))
        let selectionTail = view[selection.lowerBound...]
        let selectionEnd = try XCTUnwrap(selectionTail.range(of: "\n    }\n"))
        let selectionBar = selectionTail[..<selectionEnd.upperBound]
        XCTAssertTrue(selectionBar.contains("identifier: \"storage.review.open\""))
        XCTAssertFalse(selectionBar.contains(".accessibilityIdentifier("),
                       "A parent identifier overrides the actionable review button on macOS")
    }

    func testStorageTreemapDisablesAnimationForReduceMotion() throws {
        let source = try String(
            contentsOf: storageFeatureRoot.appendingPathComponent("SpaceLensComponents.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(source.contains("emeraldReduceMotion"))
        XCTAssertTrue(source.contains("transaction.animation = nil"))
    }

    func testStorageFixtureIsCompiledOnlyInDebug() throws {
        let files = ["SpaceLensView.swift", "SpaceLensViewModel.swift"]
        let forbiddenReleaseTokens = [
            "-uiTestStorageFixture",
            "StorageFixtureMode",
            "StorageFixtureService",
            "storage-fixture-ready",
            "mode=idle",
            "mode=complete",
            "mode=partial",
        ]

        for file in files {
            let source = try String(
                contentsOf: storageFeatureRoot.appendingPathComponent(file),
                encoding: .utf8
            )
            let releaseSource = try sourceRemovingDebugBlocks(source)
            for token in forbiddenReleaseTokens {
                XCTAssertFalse(
                    releaseSource.contains(token),
                    "Release-visible fixture token \(token) in \(file)"
                )
            }
        }

        let projectSource = try String(
            contentsOf: guiRoot.appendingPathComponent("project.yml"),
            encoding: .utf8
        )
        let releaseStart = try XCTUnwrap(projectSource.range(of: "        Release:"))
        let releaseTail = projectSource[releaseStart.lowerBound...]
        let releaseEnd = try XCTUnwrap(releaseTail.range(of: "    dependencies:"))
        let releaseSettings = releaseTail[..<releaseEnd.lowerBound]
        XCTAssertTrue(
            releaseSettings.contains("SWIFT_ACTIVE_COMPILATION_CONDITIONS: \"\""),
            "Release must explicitly compile without DEBUG fixture code"
        )
    }

    #if DEBUG
    func testStorageFixtureParserAcceptsOnlyExactFinalPair() {
        XCTAssertEqual(
            StorageFixtureMode.parse(arguments: [
                "Emerald Core", "-uiTestProductShellWindow", "YES",
                "-uiTestStorageFixture", "idle",
            ]),
            .idle
        )
        XCTAssertEqual(
            StorageFixtureMode.parse(arguments: [
                "Emerald Core", "-hasCompletedOnboarding", "YES",
                "-uiTestStorageFixture", "complete",
            ]),
            .complete
        )
        XCTAssertEqual(
            StorageFixtureMode.parse(arguments: [
                "Emerald Core", "-uiTestStorageFixture", "partial",
            ]),
            .partial
        )

        let rejectedArguments = [
            ["Emerald Core"],
            ["Emerald Core", "-uiTestStorageFixture"],
            ["Emerald Core", "-uiTestStorageFixture", "unknown"],
            ["Emerald Core", "-uiTestStorageFixture", "complete", "extra"],
            [
                "Emerald Core", "-uiTestStorageFixture", "complete",
                "-uiTestStorageFixture", "partial",
            ],
        ]
        for arguments in rejectedArguments {
            XCTAssertNil(StorageFixtureMode.parse(arguments: arguments), "Accepted \(arguments)")
        }
    }

    @MainActor
    func testCompleteFixtureCancellationRecordsZeroCleanup() async {
        let service = StorageFixtureService(mode: .complete)
        let viewModel = SpaceLensViewModel(selectedStorage: service)

        await viewModel.startScan(grantID: StorageFixtureService.grantID)
        XCTAssertTrue(viewModel.selectedNodeIDs.isEmpty)
        viewModel.toggleSelection(StorageFixtureService.eligibleCandidateID)
        do { let began = await viewModel.beginReview(); XCTAssertTrue(began) }
        viewModel.cancelReview()

        XCTAssertEqual(service.cleanupCandidateRequests, [])
        XCTAssertNil(viewModel.cleanupPresentation)
        XCTAssertEqual(viewModel.storageFlowState, .results)
    }

    @MainActor
    func testPartialCoverageFixtureMovesOneFixedIDWithCompletedCleanupTruth() async throws {
        let service = StorageFixtureService(mode: .partial)
        let viewModel = SpaceLensViewModel(selectedStorage: service)

        await viewModel.startScan(grantID: StorageFixtureService.grantID)
        XCTAssertEqual(viewModel.scanResult?.coverage.terminal, .partial)
        let fixedIDs = [
            StorageFixtureService.grantID,
            StorageFixtureService.reviewID,
            StorageFixtureService.rootNodeID,
            StorageFixtureService.eligibleCandidateID,
            StorageFixtureService.protectedCandidateID,
        ]
        XCTAssertTrue(fixedIDs.allSatisfy {
            $0.range(of: #"^[0-9a-f]{48}$"#, options: .regularExpression) != nil
        })
        XCTAssertTrue(viewModel.currentEntries.allSatisfy {
            $0.nodeId.range(of: #"^[0-9a-f]{48}$"#, options: .regularExpression) != nil
        })
        viewModel.toggleSelection(StorageFixtureService.eligibleCandidateID)
        do { let began = await viewModel.beginReview(); XCTAssertTrue(began) }
        await viewModel.confirmMoveToTrash(confirmationID: viewModel.reviewPresentation?.id ?? UUID())

        XCTAssertEqual(
            service.cleanupCandidateRequests,
            [[StorageFixtureService.eligibleCandidateID]]
        )
        XCTAssertEqual(viewModel.cleanupPresentation?.terminal, .completed)
        XCTAssertEqual(viewModel.cleanupPresentation?.movedCount, 1)
        XCTAssertEqual(viewModel.cleanupPresentation?.items.map(\.terminal), [.movedToTrash])
        XCTAssertEqual(viewModel.cleanupPresentation?.isCompleteSuccess, true)

        let invalid = try await service.cleanupSpaceLens(
            grantID: StorageFixtureService.grantID,
            reviewID: StorageFixtureService.reviewID,
            candidateIDs: [String(repeating: "a", count: 47)]
        )
        XCTAssertEqual(invalid.terminal, .rejected)
        XCTAssertEqual(invalid.filesMoved, 0)
    }

    func testStorageFixtureBlockContainsNoLiveFileMutationAPI() throws {
        let source = try String(
            contentsOf: storageFeatureRoot.appendingPathComponent("SpaceLensViewModel.swift"),
            encoding: .utf8
        )
        let debugSource = source.components(separatedBy: "#if DEBUG").dropFirst().joined()
        for token in [
            "FileManager", "bookmark", "securityScope", "trashItem", "moveItem", "removeItem",
        ] {
            XCTAssertFalse(debugSource.contains(token), "Fixture contains live API token \(token)")
        }
    }
    #endif

    private func sourceRemovingDebugBlocks(_ source: String) throws -> String {
        struct Conditional {
            let isDebug: Bool
            let parentIsKept: Bool
        }

        var conditionals: [Conditional] = []
        var isKept = true
        var keptLines: [Substring] = []
        for line in source.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed == "#if DEBUG" {
                conditionals.append(Conditional(isDebug: true, parentIsKept: isKept))
                isKept = false
                continue
            }
            if trimmed.hasPrefix("#if ") {
                conditionals.append(Conditional(isDebug: false, parentIsKept: isKept))
                if isKept { keptLines.append(line) }
                continue
            }
            if trimmed == "#else", let conditional = conditionals.last {
                if conditional.isDebug {
                    isKept = conditional.parentIsKept
                } else if isKept {
                    keptLines.append(line)
                }
                continue
            }
            if trimmed == "#endif", let conditional = conditionals.popLast() {
                if !conditional.isDebug, isKept { keptLines.append(line) }
                isKept = conditional.parentIsKept
                continue
            }
            if isKept { keptLines.append(line) }
        }
        XCTAssertTrue(conditionals.isEmpty, "Unbalanced compilation block")
        return keptLines.joined(separator: "\n")
    }
}

private let guiRoot = SourceContractResources.root

private let storageFeatureRoot = guiRoot
    .appendingPathComponent("EmeraldCore/Features/Files")
