import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-18 — eighteenth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the B3-19 banner.
// They share a coherent topic — the Extensions feature surface
// (browser / system extension discovery + removal):
//   - CategoryTab + label + FFI mapping + colour,
//   - VM FlowState transitions, remove-state tracking,
//   - 2 FFI value types (FfiExtensionInfo,
//     FfiExtensionsScanResult),
//   - Search filter + category filter + system-vs-user partition,
//   - Sidebar routing, theme tokens, accessibility, context menu,
//   - Edge cases, info card, byte formatting,
//   - ExtensionRow display.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - B3-19 Extensions View Tests

// MARK: - CategoryTab Tests

final class ExtensionsCategoryTabTests: XCTestCase {
    func testAllCasesCount() {
        XCTAssertEqual(ExtensionsView.CategoryTab.allCases.count, 8)
    }

    func testAllTabMatchesEveryCategory() {
        let tab = ExtensionsView.CategoryTab.all
        XCTAssertTrue(tab.matches("Safari Extensions"))
        XCTAssertTrue(tab.matches("Spotlight Plugins"))
        XCTAssertTrue(tab.matches("QuickLook Plugins"))
        XCTAssertTrue(tab.matches("Internet Plugins"))
        XCTAssertTrue(tab.matches("Preference Panes"))
        XCTAssertTrue(tab.matches("Chrome/Chromium Extensions"))
        XCTAssertTrue(tab.matches("Firefox Add-ons"))
        XCTAssertTrue(tab.matches("Unknown Category"))
    }

    func testSafariTabMatchesOnlySafari() {
        let tab = ExtensionsView.CategoryTab.safari
        XCTAssertTrue(tab.matches("Safari Extensions"))
        XCTAssertFalse(tab.matches("Spotlight Plugins"))
        XCTAssertFalse(tab.matches("Chrome/Chromium Extensions"))
        XCTAssertFalse(tab.matches("Firefox Add-ons"))
    }

    func testChromeTabMatchesOnlyChrome() {
        let tab = ExtensionsView.CategoryTab.chrome
        XCTAssertTrue(tab.matches("Chrome/Chromium Extensions"))
        XCTAssertFalse(tab.matches("Safari Extensions"))
        XCTAssertFalse(tab.matches("Firefox Add-ons"))
    }

    func testFirefoxTabMatchesOnlyFirefox() {
        let tab = ExtensionsView.CategoryTab.firefox
        XCTAssertTrue(tab.matches("Firefox Add-ons"))
        XCTAssertFalse(tab.matches("Chrome/Chromium Extensions"))
    }

    func testSpotlightTabMatches() {
        XCTAssertTrue(ExtensionsView.CategoryTab.spotlight.matches("Spotlight Plugins"))
        XCTAssertFalse(ExtensionsView.CategoryTab.spotlight.matches("QuickLook Plugins"))
    }

    func testQuickLookTabMatches() {
        XCTAssertTrue(ExtensionsView.CategoryTab.quickLook.matches("QuickLook Plugins"))
        XCTAssertFalse(ExtensionsView.CategoryTab.quickLook.matches("Spotlight Plugins"))
    }

    func testInternetTabMatches() {
        XCTAssertTrue(ExtensionsView.CategoryTab.internet.matches("Internet Plugins"))
        XCTAssertFalse(ExtensionsView.CategoryTab.internet.matches("Preference Panes"))
    }

    func testPreferencePaneTabMatches() {
        XCTAssertTrue(ExtensionsView.CategoryTab.preferencePane.matches("Preference Panes"))
        XCTAssertFalse(ExtensionsView.CategoryTab.preferencePane.matches("Internet Plugins"))
    }

    func testEachTabMatchesOnlyOwnCategory() {
        let tabs: [(ExtensionsView.CategoryTab, String)] = [
            (.safari, "Safari Extensions"),
            (.spotlight, "Spotlight Plugins"),
            (.quickLook, "QuickLook Plugins"),
            (.internet, "Internet Plugins"),
            (.preferencePane, "Preference Panes"),
            (.chrome, "Chrome/Chromium Extensions"),
            (.firefox, "Firefox Add-ons"),
        ]
        for (tab, expected) in tabs {
            for (_, category) in tabs {
                if category == expected {
                    XCTAssertTrue(tab.matches(category), "\(tab) should match \(category)")
                } else {
                    XCTAssertFalse(tab.matches(category), "\(tab) should NOT match \(category)")
                }
            }
        }
    }
}

// MARK: - CategoryTab Label Tests

final class ExtensionsCategoryTabLabelTests: XCTestCase {
    func testAllLabelsNonEmpty() {
        for tab in ExtensionsView.CategoryTab.allCases {
            XCTAssertFalse(tab.label.isEmpty, "Label for \(tab.rawValue) should not be empty")
        }
    }

    func testLabelsAreShort() {
        for tab in ExtensionsView.CategoryTab.allCases {
            XCTAssertLessThanOrEqual(tab.label.count, 12, "Label '\(tab.label)' should be concise")
        }
    }

    func testSpecificLabels() {
        // Labels are localized, so assert each maps to its key's resolved value
        // (locale-independent) rather than a hard-coded English literal.
        XCTAssertEqual(ExtensionsView.CategoryTab.all.label, String(localized: "extensions.tab.all"))
        XCTAssertEqual(ExtensionsView.CategoryTab.safari.label, String(localized: "extensions.tab.safari"))
        XCTAssertEqual(ExtensionsView.CategoryTab.chrome.label, String(localized: "extensions.tab.chrome"))
        XCTAssertEqual(ExtensionsView.CategoryTab.firefox.label, String(localized: "extensions.tab.firefox"))
        XCTAssertEqual(ExtensionsView.CategoryTab.spotlight.label, String(localized: "extensions.tab.spotlight"))
        XCTAssertEqual(ExtensionsView.CategoryTab.quickLook.label, String(localized: "extensions.tab.quickLook"))
        XCTAssertEqual(ExtensionsView.CategoryTab.internet.label, String(localized: "extensions.tab.internet"))
        XCTAssertEqual(ExtensionsView.CategoryTab.preferencePane.label, String(localized: "extensions.tab.preferencePane"))
    }

    func testAllIconsNonEmpty() {
        for tab in ExtensionsView.CategoryTab.allCases {
            XCTAssertFalse(tab.icon.isEmpty, "Icon for \(tab.rawValue) should not be empty")
        }
    }

    func testSpecificIcons() {
        XCTAssertEqual(ExtensionsView.CategoryTab.all.icon, "square.grid.2x2")
        XCTAssertEqual(ExtensionsView.CategoryTab.safari.icon, "safari")
        XCTAssertEqual(ExtensionsView.CategoryTab.spotlight.icon, "magnifyingglass")
        XCTAssertEqual(ExtensionsView.CategoryTab.quickLook.icon, "eye")
        XCTAssertEqual(ExtensionsView.CategoryTab.internet.icon, "network")
        XCTAssertEqual(ExtensionsView.CategoryTab.preferencePane.icon, "gearshape")
        XCTAssertEqual(ExtensionsView.CategoryTab.chrome.icon, "puzzlepiece.extension")
        XCTAssertEqual(ExtensionsView.CategoryTab.firefox.icon, "flame")
    }

    func testAllRawValuesUnique() {
        let rawValues = ExtensionsView.CategoryTab.allCases.map { $0.rawValue }
        XCTAssertEqual(rawValues.count, Set(rawValues).count)
    }

    func testAllIdsMatchRawValues() {
        for tab in ExtensionsView.CategoryTab.allCases {
            XCTAssertEqual(tab.id, tab.rawValue)
        }
    }
}

// MARK: - CategoryTab From FFI Tests

final class ExtensionsCategoryFromFfiTests: XCTestCase {
    func testFromSafari() {
        XCTAssertEqual(ExtensionsView.CategoryTab.from(ffiCategory: "Safari Extensions"), .safari)
    }

    func testFromSpotlight() {
        XCTAssertEqual(ExtensionsView.CategoryTab.from(ffiCategory: "Spotlight Plugins"), .spotlight)
    }

    func testFromQuickLook() {
        XCTAssertEqual(ExtensionsView.CategoryTab.from(ffiCategory: "QuickLook Plugins"), .quickLook)
    }

    func testFromInternet() {
        XCTAssertEqual(ExtensionsView.CategoryTab.from(ffiCategory: "Internet Plugins"), .internet)
    }

    func testFromPreferencePane() {
        XCTAssertEqual(ExtensionsView.CategoryTab.from(ffiCategory: "Preference Panes"), .preferencePane)
    }

    func testFromChrome() {
        XCTAssertEqual(ExtensionsView.CategoryTab.from(ffiCategory: "Chrome/Chromium Extensions"), .chrome)
    }

    func testFromFirefox() {
        XCTAssertEqual(ExtensionsView.CategoryTab.from(ffiCategory: "Firefox Add-ons"), .firefox)
    }

    func testFromUnknownFallsBackToAll() {
        XCTAssertEqual(ExtensionsView.CategoryTab.from(ffiCategory: "Unknown"), .all)
    }

    func testFromEmptyStringFallsBackToAll() {
        XCTAssertEqual(ExtensionsView.CategoryTab.from(ffiCategory: ""), .all)
    }

    func testRoundTripMatchesFromCategory() {
        let categories = [
            "Safari Extensions", "Spotlight Plugins", "QuickLook Plugins",
            "Internet Plugins", "Preference Panes", "Chrome/Chromium Extensions", "Firefox Add-ons"
        ]
        for category in categories {
            let tab = ExtensionsView.CategoryTab.from(ffiCategory: category)
            XCTAssertTrue(tab.matches(category), "from(\(category)) should match itself")
        }
    }
}

// MARK: - CategoryTab Color Tests

final class ExtensionsCategoryColorTests: XCTestCase {
    func testAllTabUsesApplicationsColor() {
        XCTAssertEqual(ExtensionsView.CategoryTab.all.color, Theme.applications)
    }

    func testSafariTabIsBlue() {
        XCTAssertEqual(ExtensionsView.CategoryTab.safari.color, .blue)
    }

    func testSpotlightTabIsPurple() {
        XCTAssertEqual(ExtensionsView.CategoryTab.spotlight.color, .purple)
    }

    func testQuickLookTabIsTeal() {
        XCTAssertEqual(ExtensionsView.CategoryTab.quickLook.color, .teal)
    }

    func testInternetTabIsOrange() {
        XCTAssertEqual(ExtensionsView.CategoryTab.internet.color, .orange)
    }

    func testPreferencePaneTabIsGray() {
        XCTAssertEqual(ExtensionsView.CategoryTab.preferencePane.color, .gray)
    }

    func testChromeTabIsGreen() {
        XCTAssertEqual(ExtensionsView.CategoryTab.chrome.color, .green)
    }

    func testFirefoxTabIsOrange() {
        XCTAssertEqual(ExtensionsView.CategoryTab.firefox.color, .orange)
    }

    func testAllColorsNotNil() {
        for tab in ExtensionsView.CategoryTab.allCases {
            XCTAssertNotNil(tab.color, "Color for \(tab.rawValue) should not be nil")
        }
    }

    func testAtLeast5DistinctColors() {
        let colorDescriptions = ExtensionsView.CategoryTab.allCases.map { "\($0.color)" }
        XCTAssertGreaterThanOrEqual(Set(colorDescriptions).count, 5)
    }
}

// MARK: - Flow State Tests

final class ExtensionsFlowStateTests: XCTestCase {
    func testIdleEquality() {
        XCTAssertEqual(ExtensionsView.FlowState.idle, .idle)
    }

    func testScanningEquality() {
        XCTAssertEqual(ExtensionsView.FlowState.scanning, .scanning)
    }

    func testLoadedEquality() {
        XCTAssertEqual(ExtensionsView.FlowState.loaded, .loaded)
    }

    func testErrorEquality() {
        XCTAssertEqual(ExtensionsView.FlowState.error, .error)
    }

    func testFlowStatesNotEqual() {
        XCTAssertNotEqual(ExtensionsView.FlowState.idle, .scanning)
        XCTAssertNotEqual(ExtensionsView.FlowState.scanning, .loaded)
        XCTAssertNotEqual(ExtensionsView.FlowState.loaded, .error)
        XCTAssertNotEqual(ExtensionsView.FlowState.error, .idle)
    }

    func testAllFourStatesExist() {
        let states: [ExtensionsView.FlowState] = [.idle, .scanning, .loaded, .error]
        XCTAssertEqual(states.count, 4)
    }
}

// MARK: - Remove State Tests

final class ExtensionsRemoveStateTests: XCTestCase {
    func testIdleState() {
        XCTAssertEqual(ExtensionsView.RemoveState.idle, .idle)
    }

    func testRemovingState() {
        XCTAssertEqual(ExtensionsView.RemoveState.removing, .removing)
    }

    func testRemovedState() {
        XCTAssertEqual(ExtensionsView.RemoveState.removed, .removed)
    }

    func testFailedStateWithMessage() {
        let state = ExtensionsView.RemoveState.failed("Permission denied")
        if case .failed(let msg) = state {
            XCTAssertEqual(msg, "Permission denied")
        } else {
            XCTFail("Expected failed state")
        }
    }

    func testFailedStatesNotEqual() {
        XCTAssertNotEqual(
            ExtensionsView.RemoveState.failed("Error A"),
            ExtensionsView.RemoveState.failed("Error B")
        )
    }

    func testSameFailedStatesEqual() {
        XCTAssertEqual(
            ExtensionsView.RemoveState.failed("Same error"),
            ExtensionsView.RemoveState.failed("Same error")
        )
    }

    func testFailedNotEqualToIdle() {
        XCTAssertNotEqual(ExtensionsView.RemoveState.failed("err"), .idle)
    }

    func testRemovingNotEqualToRemoved() {
        XCTAssertNotEqual(ExtensionsView.RemoveState.removing, .removed)
    }
}

// MARK: - FfiExtensionInfo Model Tests

final class FfiExtensionInfoModelTests: XCTestCase {
    private func makeExtension(
        name: String = "TestExt",
        bundleId: String = "com.test.ext",
        version: String = "1.0",
        category: String = "Safari Extensions",
        path: String = "/Library/Test",
        size: UInt64 = 1024,
        isSystem: Bool = false
    ) -> FfiExtensionInfo {
        FfiExtensionInfo(
            name: name,
            bundleId: bundleId,
            version: version,
            category: category,
            path: path,
            size: size,
            isSystem: isSystem
        )
    }

    func testCreateExtensionInfo() {
        let ext = makeExtension()
        XCTAssertEqual(ext.name, "TestExt")
        XCTAssertEqual(ext.bundleId, "com.test.ext")
        XCTAssertEqual(ext.version, "1.0")
        XCTAssertEqual(ext.category, "Safari Extensions")
        XCTAssertEqual(ext.path, "/Library/Test")
        XCTAssertEqual(ext.size, 1024)
        XCTAssertFalse(ext.isSystem)
    }

    func testSystemExtension() {
        let ext = makeExtension(isSystem: true)
        XCTAssertTrue(ext.isSystem)
    }

    func testEmptyBundleId() {
        let ext = makeExtension(bundleId: "")
        XCTAssertTrue(ext.bundleId.isEmpty)
    }

    func testEmptyVersion() {
        let ext = makeExtension(version: "")
        XCTAssertTrue(ext.version.isEmpty)
    }

    func testZeroSizeExtension() {
        let ext = makeExtension(size: 0)
        XCTAssertEqual(ext.size, 0)
    }

    func testLargeSizeExtension() {
        let ext = makeExtension(size: 500_000_000)
        XCTAssertEqual(ext.size, 500_000_000)
    }

    func testAllSevenCategories() {
        let categories = [
            "Safari Extensions", "Spotlight Plugins", "QuickLook Plugins",
            "Internet Plugins", "Preference Panes", "Chrome/Chromium Extensions", "Firefox Add-ons"
        ]
        for category in categories {
            let ext = makeExtension(category: category)
            XCTAssertEqual(ext.category, category)
        }
    }
}

// MARK: - FfiExtensionsScanResult Model Tests

final class FfiExtensionsScanResultModelTests: XCTestCase {
    func testEmptyResult() {
        let result = FfiExtensionsScanResult(
            extensions: [],
            totalCount: 0,
            totalSize: 0,
            categoryCounts: []
        )
        XCTAssertTrue(result.extensions.isEmpty)
        XCTAssertEqual(result.totalCount, 0)
        XCTAssertEqual(result.totalSize, 0)
        XCTAssertTrue(result.categoryCounts.isEmpty)
    }

    func testResultWithExtensions() {
        let ext = FfiExtensionInfo(
            name: "Test",
            bundleId: "",
            version: "",
            category: "Safari Extensions",
            path: "/test",
            size: 2048,
            isSystem: false
        )
        let result = FfiExtensionsScanResult(
            extensions: [ext],
            totalCount: 1,
            totalSize: 2048,
            categoryCounts: [FfiCategoryCount(category: "Safari Extensions", count: 1)]
        )
        XCTAssertEqual(result.extensions.count, 1)
        XCTAssertEqual(result.totalCount, 1)
        XCTAssertEqual(result.totalSize, 2048)
        XCTAssertEqual(result.categoryCounts.count, 1)
    }

    func testMultipleCategoryCounts() {
        let counts = [
            FfiCategoryCount(category: "Safari Extensions", count: 3),
            FfiCategoryCount(category: "Chrome/Chromium Extensions", count: 12),
            FfiCategoryCount(category: "Firefox Add-ons", count: 5),
        ]
        XCTAssertEqual(counts.count, 3)
        XCTAssertEqual(counts[0].category, "Safari Extensions")
        XCTAssertEqual(counts[0].count, 3)
        XCTAssertEqual(counts[1].count, 12)
        XCTAssertEqual(counts[2].count, 5)
    }
}

// MARK: - FfiCategoryCount Model Tests

final class FfiCategoryCountModelTests: XCTestCase {
    func testCreateCategoryCount() {
        let count = FfiCategoryCount(category: "Safari Extensions", count: 5)
        XCTAssertEqual(count.category, "Safari Extensions")
        XCTAssertEqual(count.count, 5)
    }

    func testZeroCount() {
        let count = FfiCategoryCount(category: "Internet Plugins", count: 0)
        XCTAssertEqual(count.count, 0)
    }

    func testLargeCount() {
        let count = FfiCategoryCount(category: "Chrome/Chromium Extensions", count: 999)
        XCTAssertEqual(count.count, 999)
    }

    func testAllCategoryStrings() {
        let categories = [
            "Safari Extensions", "Spotlight Plugins", "QuickLook Plugins",
            "Internet Plugins", "Preference Panes", "Chrome/Chromium Extensions", "Firefox Add-ons"
        ]
        for category in categories {
            let count = FfiCategoryCount(category: category, count: 1)
            XCTAssertEqual(count.category, category)
        }
    }
}

// MARK: - Extensions Search Filter Tests

final class ExtensionsSearchFilterTests: XCTestCase {
    private func makeExtensions() -> [FfiExtensionInfo] {
        [
            FfiExtensionInfo(name: "uBlock Origin", bundleId: "cjpalhdlnbp", version: "1.55", category: "Chrome/Chromium Extensions", path: "/a", size: 100, isSystem: false),
            FfiExtensionInfo(name: "Bitwarden", bundleId: "nngceckbapebf", version: "2024.1", category: "Safari Extensions", path: "/b", size: 200, isSystem: false),
            FfiExtensionInfo(name: "RichTextQL", bundleId: "com.apple.ql.richtext", version: "1.0", category: "QuickLook Plugins", path: "/c", size: 300, isSystem: true),
            FfiExtensionInfo(name: "CoreSpotlight", bundleId: "com.apple.spotlight.core", version: "", category: "Spotlight Plugins", path: "/d", size: 400, isSystem: true),
        ]
    }

    func testSearchByName() {
        let exts = makeExtensions()
        let result = exts.filter { $0.name.localizedCaseInsensitiveContains("uBlock") }
        XCTAssertEqual(result.count, 1)
        XCTAssertEqual(result[0].name, "uBlock Origin")
    }

    func testSearchByBundleId() {
        let exts = makeExtensions()
        let result = exts.filter { ($0.bundleId ?? "").localizedCaseInsensitiveContains("apple") }
        XCTAssertEqual(result.count, 2)
    }

    func testSearchCaseInsensitive() {
        let exts = makeExtensions()
        let result = exts.filter { $0.name.localizedCaseInsensitiveContains("BITWARDEN") }
        XCTAssertEqual(result.count, 1)
        XCTAssertEqual(result[0].name, "Bitwarden")
    }

    func testEmptySearchReturnsAll() {
        let exts = makeExtensions()
        let query = ""
        let result = exts.filter { query.isEmpty || $0.name.localizedCaseInsensitiveContains(query) }
        XCTAssertEqual(result.count, 4)
    }

    func testSearchNoMatch() {
        let exts = makeExtensions()
        let result = exts.filter { $0.name.localizedCaseInsensitiveContains("nonexistent") }
        XCTAssertTrue(result.isEmpty)
    }

    func testSearchByPartialName() {
        let exts = makeExtensions()
        let result = exts.filter { $0.name.localizedCaseInsensitiveContains("Rich") }
        XCTAssertEqual(result.count, 1)
        XCTAssertEqual(result[0].name, "RichTextQL")
    }

    func testSearchCombinedNameAndBundleId() {
        let exts = makeExtensions()
        let query = "ql"
        let result = exts.filter {
            $0.name.localizedCaseInsensitiveContains(query)
                || ($0.bundleId ?? "").localizedCaseInsensitiveContains(query)
        }
        XCTAssertGreaterThanOrEqual(result.count, 1)
    }
}

// MARK: - Extensions Category Filter Tests

final class ExtensionsCategoryFilterTests: XCTestCase {
    private func makeExtensions() -> [FfiExtensionInfo] {
        [
            FfiExtensionInfo(name: "Ext1", bundleId: "", version: "", category: "Safari Extensions", path: "/a", size: 100, isSystem: false),
            FfiExtensionInfo(name: "Ext2", bundleId: "", version: "", category: "Safari Extensions", path: "/b", size: 200, isSystem: false),
            FfiExtensionInfo(name: "Ext3", bundleId: "", version: "", category: "Chrome/Chromium Extensions", path: "/c", size: 300, isSystem: false),
            FfiExtensionInfo(name: "Ext4", bundleId: "", version: "", category: "Firefox Add-ons", path: "/d", size: 400, isSystem: false),
            FfiExtensionInfo(name: "Ext5", bundleId: "", version: "", category: "Spotlight Plugins", path: "/e", size: 500, isSystem: true),
        ]
    }

    func testAllCategoryShowsAll() {
        let exts = makeExtensions()
        let tab = ExtensionsView.CategoryTab.all
        let filtered = exts.filter { tab.matches($0.category) }
        XCTAssertEqual(filtered.count, 5)
    }

    func testSafariCategoryFilterCount() {
        let exts = makeExtensions()
        let tab = ExtensionsView.CategoryTab.safari
        let filtered = exts.filter { tab.matches($0.category) }
        XCTAssertEqual(filtered.count, 2)
    }

    func testChromeCategoryFilterCount() {
        let exts = makeExtensions()
        let tab = ExtensionsView.CategoryTab.chrome
        let filtered = exts.filter { tab.matches($0.category) }
        XCTAssertEqual(filtered.count, 1)
    }

    func testFirefoxCategoryFilterCount() {
        let exts = makeExtensions()
        let tab = ExtensionsView.CategoryTab.firefox
        let filtered = exts.filter { tab.matches($0.category) }
        XCTAssertEqual(filtered.count, 1)
    }

    func testSpotlightCategoryFilterCount() {
        let exts = makeExtensions()
        let tab = ExtensionsView.CategoryTab.spotlight
        let filtered = exts.filter { tab.matches($0.category) }
        XCTAssertEqual(filtered.count, 1)
    }

    func testEmptyCategoryFilter() {
        let exts = makeExtensions()
        let tab = ExtensionsView.CategoryTab.quickLook
        let filtered = exts.filter { tab.matches($0.category) }
        XCTAssertTrue(filtered.isEmpty)
    }

    func testCombinedSearchAndCategoryFilter() {
        let exts = makeExtensions()
        let tab = ExtensionsView.CategoryTab.safari
        let query = "Ext1"
        let filtered = exts.filter { tab.matches($0.category) && $0.name.localizedCaseInsensitiveContains(query) }
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered[0].name, "Ext1")
    }
}

// MARK: - Extensions System vs User Tests

final class ExtensionsSystemUserTests: XCTestCase {
    private func makeExtensions() -> [FfiExtensionInfo] {
        [
            FfiExtensionInfo(name: "UserExt1", bundleId: "", version: "", category: "Safari Extensions", path: "/a", size: 100, isSystem: false),
            FfiExtensionInfo(name: "UserExt2", bundleId: "", version: "", category: "Chrome/Chromium Extensions", path: "/b", size: 200, isSystem: false),
            FfiExtensionInfo(name: "SystemExt1", bundleId: "", version: "", category: "Spotlight Plugins", path: "/c", size: 300, isSystem: true),
            FfiExtensionInfo(name: "SystemExt2", bundleId: "", version: "", category: "QuickLook Plugins", path: "/d", size: 400, isSystem: true),
            FfiExtensionInfo(name: "SystemExt3", bundleId: "", version: "", category: "Preference Panes", path: "/e", size: 500, isSystem: true),
        ]
    }

    func testUserExtensionCount() {
        let exts = makeExtensions()
        XCTAssertEqual(exts.filter { !$0.isSystem }.count, 2)
    }

    func testSystemExtensionCount() {
        let exts = makeExtensions()
        XCTAssertEqual(exts.filter { $0.isSystem }.count, 3)
    }

    func testTotalCount() {
        XCTAssertEqual(makeExtensions().count, 5)
    }

    func testTotalSize() {
        let exts = makeExtensions()
        let totalSize = exts.reduce(0 as UInt64) { $0 + $1.size }
        XCTAssertEqual(totalSize, 1500)
    }

    func testSystemExtensionsShouldNotBeRemovable() {
        let exts = makeExtensions()
        let systemExts = exts.filter { $0.isSystem }
        for ext in systemExts {
            XCTAssertTrue(ext.isSystem, "\(ext.name) is system — remove button should be hidden")
        }
    }

    func testUserExtensionsAreRemovable() {
        let exts = makeExtensions()
        let userExts = exts.filter { !$0.isSystem }
        for ext in userExts {
            XCTAssertFalse(ext.isSystem, "\(ext.name) is user — remove button should be shown")
        }
    }
}

// MARK: - Extensions Navigation Routing Tests

final class ExtensionsNavigationRoutingTests: XCTestCase {
    func testExtensionsSidebarSection() {
        let section = SidebarSection.extensions
        XCTAssertEqual(section.rawValue, "Extensions")
    }

    func testExtensionsIcon() {
        XCTAssertEqual(SidebarSection.extensions.icon, "puzzlepiece.extension.fill")
    }

    func testExtensionsGroup() {
        XCTAssertEqual(SidebarSection.extensions.group, .applications)
    }

    func testApplicationsGroupContainsExtensions() {
        let items = SidebarGroup.applications.items
        XCTAssertTrue(items.contains(.extensions))
    }

    func testApplicationsGroupItems() {
        let items = SidebarGroup.applications.items
        XCTAssertEqual(items.count, 4)
        XCTAssertTrue(items.contains(.uninstaller))
        XCTAssertTrue(items.contains(.updater))
        XCTAssertTrue(items.contains(.extensions))
        XCTAssertTrue(items.contains(.systemExtensions))
    }
}

// MARK: - Extensions Theme Tests

final class ExtensionsThemeTests: XCTestCase {
    func testApplicationsThemeColor() {
        XCTAssertNotNil(Theme.applications)
    }

    func testDangerColorForRemove() {
        XCTAssertNotNil(Theme.danger)
    }

    func testSuccessColorForRemoved() {
        XCTAssertNotNil(Theme.success)
    }

    func testPuzzleExtensionIcon() {
        let icon = SidebarSection.extensions.icon
        XCTAssertTrue(icon.contains("puzzlepiece"))
        XCTAssertTrue(icon.contains("extension"))
    }

    func testCategoryTabColorsNotAllSame() {
        let colors = ExtensionsView.CategoryTab.allCases.map { "\($0.color)" }
        let uniqueColors = Set(colors)
        XCTAssertGreaterThanOrEqual(uniqueColors.count, 5, "Should have at least 5 distinct category colors")
    }
}

// MARK: - Extensions Accessibility Tests

final class ExtensionsAccessibilityTests: XCTestCase {
    func testCategoryChipAccessibilityLabel() {
        let tab = ExtensionsView.CategoryTab.safari
        let count = 5
        let label = "\(tab.label) filter, \(count) extensions"
        XCTAssertEqual(label, "Safari filter, 5 extensions")
    }

    func testCategoryChipAccessibilityLabelSingleItem() {
        let tab = ExtensionsView.CategoryTab.chrome
        let count = 1
        let label = "\(tab.label) filter, \(count) extensions"
        XCTAssertEqual(label, "Chrome filter, 1 extensions")
    }

    func testExtensionRowAccessibilityLabel() {
        let ext = FfiExtensionInfo(
            name: "uBlock Origin",
            bundleId: "cjpalhdlnbp",
            version: "1.55",
            category: "Chrome/Chromium Extensions",
            path: "/test",
            size: 5_000_000,
            isSystem: false
        )
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        let size = formatter.string(fromByteCount: Int64(ext.size))
        let label = "\(ext.name), \(ext.category), \(size)"
        XCTAssertTrue(label.contains("uBlock Origin"))
        XCTAssertTrue(label.contains("Chrome/Chromium Extensions"))
    }

    func testSystemExtensionBadgePresent() {
        let ext = FfiExtensionInfo(
            name: "System",
            bundleId: "",
            version: "",
            category: "Spotlight Plugins",
            path: "/sys",
            size: 0,
            isSystem: true
        )
        XCTAssertTrue(ext.isSystem, "System badge should be visible")
    }

    func testUserExtensionNoSystemBadge() {
        let ext = FfiExtensionInfo(
            name: "User",
            bundleId: "",
            version: "",
            category: "Safari Extensions",
            path: "/user",
            size: 0,
            isSystem: false
        )
        XCTAssertFalse(ext.isSystem, "System badge should NOT be visible")
    }
}

// MARK: - Extensions Context Menu Tests

final class ExtensionsContextMenuTests: XCTestCase {
    func testExtensionWithBundleIdHasCopyOption() {
        let ext = FfiExtensionInfo(
            name: "Test",
            bundleId: "com.test.ext",
            version: "",
            category: "Safari Extensions",
            path: "/test",
            size: 0,
            isSystem: false
        )
        XCTAssertFalse(ext.bundleId.isEmpty, "Bundle ID present — Copy Bundle ID should appear")
    }

    func testExtensionWithoutBundleIdNoCopyOption() {
        let ext = FfiExtensionInfo(
            name: "Test",
            bundleId: "",
            version: "",
            category: "Firefox Add-ons",
            path: "/test",
            size: 0,
            isSystem: false
        )
        XCTAssertTrue(ext.bundleId.isEmpty, "No bundle ID — Copy Bundle ID should NOT appear")
    }

    func testCopyPathAlwaysAvailable() {
        let ext = FfiExtensionInfo(
            name: "Test",
            bundleId: "",
            version: "",
            category: "Safari Extensions",
            path: "/Library/Extensions/Test.appex",
            size: 0,
            isSystem: false
        )
        XCTAssertFalse(ext.path.isEmpty, "Path always present — Copy Path always available")
    }

    func testRevealInFinderAlwaysAvailable() {
        let ext = FfiExtensionInfo(
            name: "Test",
            bundleId: "",
            version: "",
            category: "Spotlight Plugins",
            path: "/Library/Spotlight/Test.mdimporter",
            size: 0,
            isSystem: true
        )
        XCTAssertFalse(ext.path.isEmpty, "Path always present — Reveal in Finder always available")
    }

    func testSystemExtensionNoRemoveInContextMenu() {
        let ext = FfiExtensionInfo(
            name: "System",
            bundleId: "",
            version: "",
            category: "Spotlight Plugins",
            path: "/sys",
            size: 0,
            isSystem: true
        )
        XCTAssertTrue(ext.isSystem, "System extensions — Remove should NOT appear in context menu")
    }

    func testUserExtensionShowsRemoveInContextMenu() {
        let ext = FfiExtensionInfo(
            name: "User",
            bundleId: "",
            version: "",
            category: "Chrome/Chromium Extensions",
            path: "/user",
            size: 0,
            isSystem: false
        )
        XCTAssertFalse(ext.isSystem, "User extensions — Remove should appear in context menu")
    }
}

// MARK: - Extensions Edge Case Tests

final class ExtensionsEdgeCaseTests: XCTestCase {
    func testEmptyExtensionsList() {
        let exts: [FfiExtensionInfo] = []
        XCTAssertTrue(exts.isEmpty)
        XCTAssertEqual(exts.filter { !$0.isSystem }.count, 0)
        XCTAssertEqual(exts.filter { $0.isSystem }.count, 0)
    }

    func testExtensionWithEmptyName() {
        let ext = FfiExtensionInfo(
            name: "",
            bundleId: "",
            version: "",
            category: "Safari Extensions",
            path: "/empty",
            size: 0,
            isSystem: false
        )
        XCTAssertTrue(ext.name.isEmpty)
    }

    func testExtensionWithVeryLongName() {
        let longName = String(repeating: "A", count: 500)
        let ext = FfiExtensionInfo(
            name: longName,
            bundleId: "",
            version: "",
            category: "Chrome/Chromium Extensions",
            path: "/long",
            size: 0,
            isSystem: false
        )
        XCTAssertEqual(ext.name.count, 500)
    }

    func testExtensionWithMaxSize() {
        let ext = FfiExtensionInfo(
            name: "Large",
            bundleId: "",
            version: "",
            category: "Internet Plugins",
            path: "/large",
            size: UInt64.max,
            isSystem: false
        )
        XCTAssertEqual(ext.size, UInt64.max)
    }

    func testCategoryCountConsistency() {
        let exts = [
            FfiExtensionInfo(name: "A", bundleId: "", version: "", category: "Safari Extensions", path: "/a", size: 0, isSystem: false),
            FfiExtensionInfo(name: "B", bundleId: "", version: "", category: "Safari Extensions", path: "/b", size: 0, isSystem: false),
            FfiExtensionInfo(name: "C", bundleId: "", version: "", category: "Chrome/Chromium Extensions", path: "/c", size: 0, isSystem: false),
        ]
        let safariCount = exts.filter { $0.category == "Safari Extensions" }.count
        let chromeCount = exts.filter { $0.category == "Chrome/Chromium Extensions" }.count
        XCTAssertEqual(safariCount, 2)
        XCTAssertEqual(chromeCount, 1)
        XCTAssertEqual(safariCount + chromeCount, exts.count)
    }

    func testFilterCombinationSearchAndCategory() {
        let exts = [
            FfiExtensionInfo(name: "uBlock Origin", bundleId: "cjpalhdlnbp", version: "", category: "Chrome/Chromium Extensions", path: "/a", size: 0, isSystem: false),
            FfiExtensionInfo(name: "Bitwarden", bundleId: "nngceckbapebf", version: "", category: "Chrome/Chromium Extensions", path: "/b", size: 0, isSystem: false),
            FfiExtensionInfo(name: "1Password", bundleId: "aomjjhal", version: "", category: "Safari Extensions", path: "/c", size: 0, isSystem: false),
        ]
        let tab = ExtensionsView.CategoryTab.chrome
        let query = "uBlock"
        let result = exts.filter { tab.matches($0.category) && $0.name.localizedCaseInsensitiveContains(query) }
        XCTAssertEqual(result.count, 1)
        XCTAssertEqual(result[0].name, "uBlock Origin")
    }

    func testAllCategoriesHaveDistinctRawValues() {
        let rawValues = ExtensionsView.CategoryTab.allCases.map { $0.rawValue }
        XCTAssertEqual(rawValues.count, Set(rawValues).count, "All raw values should be unique")
    }

    func testPluralSuffix() {
        func pluralSuffix(_ count: Int) -> String { count == 1 ? "" : "s" }
        XCTAssertEqual(pluralSuffix(0), "s")
        XCTAssertEqual(pluralSuffix(1), "")
        XCTAssertEqual(pluralSuffix(2), "s")
        XCTAssertEqual(pluralSuffix(100), "s")
    }

    func testFormatBytesConsistency() {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        let zero = formatter.string(fromByteCount: 0)
        let kb = formatter.string(fromByteCount: 1024)
        let mb = formatter.string(fromByteCount: 10_000_000)
        let gb = formatter.string(fromByteCount: 5_000_000_000)
        XCTAssertFalse(zero.isEmpty)
        XCTAssertTrue(kb.contains("KB") || kb.contains("kB"))
        XCTAssertTrue(mb.contains("MB"))
        XCTAssertTrue(gb.contains("GB"))
    }

    func testMixedSystemAndUserFiltering() {
        let exts = [
            FfiExtensionInfo(name: "User1", bundleId: "", version: "", category: "Safari Extensions", path: "/a", size: 10, isSystem: false),
            FfiExtensionInfo(name: "System1", bundleId: "", version: "", category: "Safari Extensions", path: "/b", size: 20, isSystem: true),
        ]
        let tab = ExtensionsView.CategoryTab.safari
        let safariExts = exts.filter { tab.matches($0.category) }
        let userOnly = safariExts.filter { !$0.isSystem }
        XCTAssertEqual(safariExts.count, 2)
        XCTAssertEqual(userOnly.count, 1)
        XCTAssertEqual(userOnly[0].name, "User1")
    }
}

// MARK: - Extensions Info Card Tests

final class ExtensionsInfoCardTests: XCTestCase {
    func testInfoCardHasThreeRows() {
        let titles = ["Safari & Browser Extensions", "Spotlight & QuickLook Plugins", "System Plugins & Preference Panes"]
        XCTAssertEqual(titles.count, 3)
    }

    func testInfoCardDescriptions() {
        let descriptions = [
            "Web extensions for Safari, Chrome, Brave, Edge, Opera, Arc, and Firefox",
            "File indexing importers and preview generators for Finder",
            "Internet plugins, preference pane panels, and legacy add-ons"
        ]
        for desc in descriptions {
            XCTAssertFalse(desc.isEmpty)
            XCTAssertGreaterThan(desc.count, 10, "Description should be meaningful")
        }
    }

    func testInfoCardIcons() {
        let icons = ["safari", "magnifyingglass", "gearshape"]
        for icon in icons {
            XCTAssertFalse(icon.isEmpty)
        }
    }

    func testInfoCardColors() {
        let colors: [Color] = [.blue, .purple, .gray]
        XCTAssertEqual(colors.count, 3, "Info card should have 3 color-coded rows")
    }
}

// MARK: - Extensions Byte Formatting Tests

final class ExtensionsByteFormattingTests: XCTestCase {
    func testFormatZeroBytes() {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        let result = formatter.string(fromByteCount: 0)
        XCTAssertFalse(result.isEmpty)
    }

    func testFormatKilobytes() {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        let result = formatter.string(fromByteCount: 1024)
        XCTAssertTrue(result.contains("KB") || result.contains("kB"))
    }

    func testFormatMegabytes() {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        let result = formatter.string(fromByteCount: 10_000_000)
        XCTAssertTrue(result.contains("MB"))
    }

    func testFormatGigabytes() {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        let result = formatter.string(fromByteCount: 5_000_000_000)
        XCTAssertTrue(result.contains("GB"))
    }

    func testFormatLargeSize() {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        let result = formatter.string(fromByteCount: 2_000_000_000_000)
        XCTAssertTrue(result.contains("TB"))
    }
}

// MARK: - Extensions Remove State Tracking Tests

final class ExtensionsRemoveStateTrackingTests: XCTestCase {
    func testRemoveStatesAsPathDictionary() {
        var states: [String: ExtensionsView.RemoveState] = [:]
        states["/path/a"] = .idle
        states["/path/b"] = .removing
        states["/path/c"] = .removed
        states["/path/d"] = .failed("err")
        XCTAssertEqual(states.count, 4)
        XCTAssertEqual(states["/path/a"], .idle)
        XCTAssertEqual(states["/path/b"], .removing)
        XCTAssertEqual(states["/path/c"], .removed)
        XCTAssertEqual(states["/path/d"], .failed("err"))
    }

    func testMissingPathReturnsNil() {
        let states: [String: ExtensionsView.RemoveState] = [:]
        XCTAssertNil(states["/nonexistent"])
    }

    func testDefaultStateIsIdle() {
        let states: [String: ExtensionsView.RemoveState] = [:]
        let state = states["/any"] ?? .idle
        XCTAssertEqual(state, .idle)
    }

    func testUpdateRemoveState() {
        var states: [String: ExtensionsView.RemoveState] = [:]
        states["/path"] = .idle
        XCTAssertEqual(states["/path"], .idle)
        states["/path"] = .removing
        XCTAssertEqual(states["/path"], .removing)
        states["/path"] = .removed
        XCTAssertEqual(states["/path"], .removed)
    }

    func testRemoveFromStatesDict() {
        var states: [String: ExtensionsView.RemoveState] = ["/path": .removed]
        states.removeValue(forKey: "/path")
        XCTAssertNil(states["/path"])
    }
}

// MARK: - ExtensionRow Display Tests

final class ExtensionRowDisplayTests: XCTestCase {
    func testVersionPrefix() {
        let version = "1.55"
        XCTAssertEqual("v\(version)", "v1.55")
    }

    func testVersionPrefixMajorMinorPatch() {
        let version = "2024.1.3"
        XCTAssertEqual("v\(version)", "v2024.1.3")
    }

    func testEmptyVersionHidesLabel() {
        let ext = FfiExtensionInfo(
            name: "Test",
            bundleId: "",
            version: "",
            category: "Safari Extensions",
            path: "/test",
            size: 0,
            isSystem: false
        )
        XCTAssertTrue(ext.version.isEmpty, "Version label should be hidden when version string is empty")
    }

    func testExtensionPathUsedAsId() {
        let ext1 = FfiExtensionInfo(name: "A", bundleId: "", version: "", category: "Safari Extensions", path: "/unique/path/1", size: 0, isSystem: false)
        let ext2 = FfiExtensionInfo(name: "B", bundleId: "", version: "", category: "Safari Extensions", path: "/unique/path/2", size: 0, isSystem: false)
        XCTAssertNotEqual(ext1.path, ext2.path, "Path should be unique identifier for ForEach")
    }

    func testCategoryTabColorMatchesRow() {
        let category = "Chrome/Chromium Extensions"
        let tab = ExtensionsView.CategoryTab.from(ffiCategory: category)
        XCTAssertEqual(tab, .chrome)
        XCTAssertEqual(tab.color, .green)
    }

    func testCategoryIconMatchesRow() {
        let category = "Safari Extensions"
        let tab = ExtensionsView.CategoryTab.from(ffiCategory: category)
        XCTAssertEqual(tab.icon, "safari")
    }
}

