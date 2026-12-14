import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-11 — eleventh slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the B3-11 banner.
// They share a coherent topic — the Privacy / Browser cleaner
// feature surface:
//   - FFI value types (FfiBrowserData, FfiBrowserEnum,
//     FfiPrivacyCleanResult),
//   - Privacy ViewModel FlowState transitions,
//   - Browser-name → enum mapping, browser icon mapping, browser
//     row path resolution,
//   - Browser selection + confirmation dialogs,
//   - Privacy clean-results processing, sorting, progress,
//     accessibility summary, status description, view routing.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - B3-11: Privacy Screen Tests

// MARK: FfiBrowserDataTests

/// Tests for ``FfiBrowserData`` FFI data model construction and protocol conformance.
final class FfiBrowserDataTests: XCTestCase {

    private func makeSafari() -> FfiBrowserData {
        FfiBrowserData(
            browserName: "Safari",
            totalSize: 52_428_800,
            isInstalled: true,
            dataPaths: [
                "/Users/test/Library/Safari/History.db",
                "/Users/test/Library/Caches/com.apple.Safari",
            ],
            humanReadableSize: "50.0 MB"
        )
    }

    func testBrowserDataProperties() {
        let data = makeSafari()
        XCTAssertEqual(data.browserName, "Safari")
        XCTAssertEqual(data.totalSize, 52_428_800)
        XCTAssertTrue(data.isInstalled)
        XCTAssertEqual(data.dataPaths.count, 2)
        XCTAssertEqual(data.humanReadableSize, "50.0 MB")
    }

    func testBrowserDataZeroSize() {
        let data = FfiBrowserData(
            browserName: "Chrome",
            totalSize: 0,
            isInstalled: true,
            dataPaths: [],
            humanReadableSize: "0 B"
        )
        XCTAssertEqual(data.totalSize, 0)
        XCTAssertTrue(data.dataPaths.isEmpty)
    }

    func testBrowserDataNotInstalled() {
        let data = FfiBrowserData(
            browserName: "Opera",
            totalSize: 0,
            isInstalled: false,
            dataPaths: [],
            humanReadableSize: "0 B"
        )
        XCTAssertFalse(data.isInstalled)
    }

    func testBrowserDataLargeSize() {
        let largeSize: UInt64 = 10 * 1_073_741_824 // 10 GB
        let data = FfiBrowserData(
            browserName: "Chrome",
            totalSize: largeSize,
            isInstalled: true,
            dataPaths: ["/Users/test/Library/Application Support/Google/Chrome/Default/Cache"],
            humanReadableSize: "10.0 GB"
        )
        XCTAssertEqual(data.totalSize, largeSize)
    }

    func testBrowserDataMultiplePaths() {
        let paths = [
            "/Users/test/Library/Application Support/Google/Chrome/Default/History",
            "/Users/test/Library/Application Support/Google/Chrome/Default/Cookies",
            "/Users/test/Library/Application Support/Google/Chrome/Default/Cache",
            "/Users/test/Library/Application Support/Google/Chrome/Profile 1/History",
            "/Users/test/Library/Application Support/Google/Chrome/Profile 1/Cookies",
        ]
        let data = FfiBrowserData(
            browserName: "Chrome",
            totalSize: 500_000_000,
            isInstalled: true,
            dataPaths: paths,
            humanReadableSize: "476.8 MB"
        )
        XCTAssertEqual(data.dataPaths.count, 5)
    }

    func testBrowserDataEquatable() {
        let a = makeSafari()
        let b = makeSafari()
        XCTAssertEqual(a, b)
    }

    func testBrowserDataNotEqualDifferentBrowser() {
        let a = makeSafari()
        let b = FfiBrowserData(
            browserName: "Chrome",
            totalSize: 52_428_800,
            isInstalled: true,
            dataPaths: ["/Users/test/Library/Safari/History.db"],
            humanReadableSize: "50.0 MB"
        )
        XCTAssertNotEqual(a, b)
    }

    func testBrowserDataHashable() {
        let a = makeSafari()
        let b = makeSafari()
        var set = Set<FfiBrowserData>()
        set.insert(a)
        set.insert(b)
        XCTAssertEqual(set.count, 1, "Equal FfiBrowserData should deduplicate in Set")
    }

    func testAllSevenBrowserNames() {
        let names = ["Safari", "Chrome", "Firefox", "Arc", "Edge", "Brave", "Opera"]
        for name in names {
            let data = FfiBrowserData(
                browserName: name,
                totalSize: 100,
                isInstalled: true,
                dataPaths: ["/path"],
                humanReadableSize: "100 B"
            )
            XCTAssertEqual(data.browserName, name)
        }
    }
}

// MARK: FfiBrowserEnumTests

/// Tests for ``FfiBrowser`` enum — all 7 browser variants.
final class FfiBrowserEnumTests: XCTestCase {

    func testSafariVariant() {
        let browser: FfiBrowser = .safari
        XCTAssertEqual(browser, .safari)
    }

    func testChromeVariant() {
        let browser: FfiBrowser = .chrome
        XCTAssertEqual(browser, .chrome)
    }

    func testFirefoxVariant() {
        let browser: FfiBrowser = .firefox
        XCTAssertEqual(browser, .firefox)
    }

    func testArcVariant() {
        let browser: FfiBrowser = .arc
        XCTAssertEqual(browser, .arc)
    }

    func testEdgeVariant() {
        let browser: FfiBrowser = .edge
        XCTAssertEqual(browser, .edge)
    }

    func testBraveVariant() {
        let browser: FfiBrowser = .brave
        XCTAssertEqual(browser, .brave)
    }

    func testOperaVariant() {
        let browser: FfiBrowser = .opera
        XCTAssertEqual(browser, .opera)
    }

    func testAllVariantsUnique() {
        let all: [FfiBrowser] = [.safari, .chrome, .firefox, .arc, .edge, .brave, .opera]
        let set = Set(all)
        XCTAssertEqual(set.count, 7, "All FfiBrowser variants should be unique")
    }

    func testFfiBrowserEquality() {
        XCTAssertEqual(FfiBrowser.safari, FfiBrowser.safari)
        XCTAssertNotEqual(FfiBrowser.safari, FfiBrowser.chrome)
        XCTAssertNotEqual(FfiBrowser.firefox, FfiBrowser.opera)
    }
}

// MARK: FfiPrivacyCleanResultTests

/// Tests for ``FfiPrivacyCleanResult`` data model.
final class FfiPrivacyCleanResultTests: XCTestCase {

    private func makeSuccessResult() -> FfiPrivacyCleanResult {
        FfiPrivacyCleanResult(
            browserName: "Safari",
            pathsDeleted: 4,
            bytesFreed: 52_428_800,
            errors: [],
            isSuccess: true, status: .cleaned, statusReason: nil
        )
    }

    private func makeFailureResult() -> FfiPrivacyCleanResult {
        FfiPrivacyCleanResult(
            browserName: "Chrome",
            pathsDeleted: 0,
            bytesFreed: 0,
            errors: ["Permission denied: /Users/test/Library/Application Support/Google/Chrome"],
            isSuccess: false, status: .cleaned, statusReason: nil
        )
    }

    func testSuccessResultProperties() {
        let result = makeSuccessResult()
        XCTAssertEqual(result.browserName, "Safari")
        XCTAssertEqual(result.pathsDeleted, 4)
        XCTAssertEqual(result.bytesFreed, 52_428_800)
        XCTAssertTrue(result.errors.isEmpty)
        XCTAssertTrue(result.isSuccess)
    }

    func testFailureResultProperties() {
        let result = makeFailureResult()
        XCTAssertEqual(result.browserName, "Chrome")
        XCTAssertEqual(result.pathsDeleted, 0)
        XCTAssertEqual(result.bytesFreed, 0)
        XCTAssertEqual(result.errors.count, 1)
        XCTAssertFalse(result.isSuccess)
    }

    func testResultWithMultipleErrors() {
        let result = FfiPrivacyCleanResult(
            browserName: "Firefox",
            pathsDeleted: 1,
            bytesFreed: 1000,
            errors: ["Error 1", "Error 2", "Error 3"],
            isSuccess: false, status: .cleaned, statusReason: nil
        )
        XCTAssertEqual(result.errors.count, 3)
        XCTAssertFalse(result.isSuccess)
        XCTAssertEqual(result.pathsDeleted, 1)
    }

    func testResultEquatable() {
        let a = makeSuccessResult()
        let b = makeSuccessResult()
        XCTAssertEqual(a, b)
    }

    func testResultNotEqualDifferentBrowser() {
        let a = makeSuccessResult()
        let b = makeFailureResult()
        XCTAssertNotEqual(a, b)
    }

    func testResultHashable() {
        let a = makeSuccessResult()
        let b = makeSuccessResult()
        var set = Set<FfiPrivacyCleanResult>()
        set.insert(a)
        set.insert(b)
        XCTAssertEqual(set.count, 1)
    }

    func testResultLargeFreedBytes() {
        let result = FfiPrivacyCleanResult(
            browserName: "Chrome",
            pathsDeleted: 50,
            bytesFreed: 5 * 1_073_741_824, // 5 GB
            errors: [],
            isSuccess: true, status: .cleaned, statusReason: nil
        )
        XCTAssertEqual(result.bytesFreed, 5 * 1_073_741_824)
    }
}

// MARK: PrivacyFlowStateTests

/// Tests for ``PrivacyViewModel.FlowState`` enum — all 6 states with Equatable conformance.
final class PrivacyFlowStateTests: XCTestCase {

    func testIdleState() {
        let state: PrivacyViewModel.FlowState = .idle
        XCTAssertEqual(state, .idle)
    }

    func testScanningState() {
        let state: PrivacyViewModel.FlowState = .scanning
        XCTAssertEqual(state, .scanning)
    }

    func testResultsState() {
        let state: PrivacyViewModel.FlowState = .results
        XCTAssertEqual(state, .results)
    }

    func testCleaningState() {
        let state: PrivacyViewModel.FlowState = .cleaning
        XCTAssertEqual(state, .cleaning)
    }

    func testCompletedState() {
        let state: PrivacyViewModel.FlowState = .completed
        XCTAssertEqual(state, .completed)
    }

    func testErrorState() {
        let state: PrivacyViewModel.FlowState = .error
        XCTAssertEqual(state, .error)
    }

    func testAllStatesUnique() {
        let states: [PrivacyViewModel.FlowState] = [.idle, .scanning, .results, .cleaning, .completed, .error]
        let set = Set(states)
        XCTAssertEqual(set.count, 6, "All FlowState cases should be unique")
    }

    func testStatesInequality() {
        XCTAssertNotEqual(PrivacyViewModel.FlowState.idle, .scanning)
        XCTAssertNotEqual(PrivacyViewModel.FlowState.results, .cleaning)
        XCTAssertNotEqual(PrivacyViewModel.FlowState.completed, .error)
    }
}

// MARK: PrivacyMapNameToBrowserTests

/// Tests for ``PrivacyViewModel.mapNameToFfiBrowser(_:)`` — static browser name ↔ enum mapping.
final class PrivacyMapNameToBrowserTests: XCTestCase {

    func testMapSafari() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("Safari"), .safari)
    }

    func testMapChrome() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("Chrome"), .chrome)
    }

    func testMapFirefox() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("Firefox"), .firefox)
    }

    func testMapArc() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("Arc"), .arc)
    }

    func testMapEdge() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("Edge"), .edge)
    }

    func testMapBrave() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("Brave"), .brave)
    }

    func testMapOpera() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("Opera"), .opera)
    }

    func testMapCaseInsensitiveLowercase() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("safari"), .safari)
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("chrome"), .chrome)
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("firefox"), .firefox)
    }

    func testMapCaseInsensitiveUppercase() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("SAFARI"), .safari)
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("CHROME"), .chrome)
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("BRAVE"), .brave)
    }

    func testMapCaseInsensitiveMixed() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("SaFaRi"), .safari)
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("FiReFoX"), .firefox)
    }

    func testMapUnknownFallsBackToSafari() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser("UnknownBrowser"), .safari)
    }

    func testMapEmptyStringFallsBackToSafari() {
        XCTAssertEqual(PrivacyViewModel.mapNameToFfiBrowser(""), .safari)
    }
}

// MARK: BrowserIconMappingTests

/// Tests for ``BrowserRow.browserIcon(_:)`` — SF Symbol mapping for each browser.
final class BrowserIconMappingTests: XCTestCase {

    func testSafariIcon() {
        XCTAssertEqual(BrowserRow.browserIcon("Safari"), "safari")
    }

    func testChromeIcon() {
        XCTAssertEqual(BrowserRow.browserIcon("Chrome"), "globe")
    }

    func testFirefoxIcon() {
        XCTAssertEqual(BrowserRow.browserIcon("Firefox"), "flame.fill")
    }

    func testArcIcon() {
        XCTAssertEqual(BrowserRow.browserIcon("Arc"), "circle.hexagongrid.fill")
    }

    func testEdgeIcon() {
        XCTAssertEqual(BrowserRow.browserIcon("Edge"), "globe.americas.fill")
    }

    func testBraveIcon() {
        XCTAssertEqual(BrowserRow.browserIcon("Brave"), "shield.lefthalf.filled")
    }

    func testOperaIcon() {
        XCTAssertEqual(BrowserRow.browserIcon("Opera"), "theatermasks.fill")
    }

    func testUnknownBrowserIcon() {
        XCTAssertEqual(BrowserRow.browserIcon("Lynx"), "globe")
    }

    func testCaseInsensitiveIconMapping() {
        XCTAssertEqual(BrowserRow.browserIcon("safari"), "safari")
        XCTAssertEqual(BrowserRow.browserIcon("FIREFOX"), "flame.fill")
        XCTAssertEqual(BrowserRow.browserIcon("edge"), "globe.americas.fill")
    }

    func testAllBrowsersHaveDistinctIcons() {
        let icons = ["Safari", "Chrome", "Firefox", "Arc", "Edge", "Brave", "Opera"]
            .map { BrowserRow.browserIcon($0) }
        let uniqueIcons = Set(icons)
        XCTAssertEqual(uniqueIcons.count, 7, "Each browser should have a unique icon")
    }
}

// MARK: BrowserRowPathTests

/// Tests for path-related helper logic used in ``BrowserRow``
/// (abbreviation and type-based icon mapping).
final class BrowserRowPathTests: XCTestCase {

    // Replicate BrowserRow's private abbreviatePath logic for testability
    private func abbreviatePath(_ path: String) -> String {
        if let home = ProcessInfo.processInfo.environment["HOME"] {
            return path.replacingOccurrences(of: home, with: "~")
        }
        return path
    }

    // Replicate BrowserRow's private pathIcon logic for testability
    private func pathIcon(_ path: String) -> String {
        let lower = path.lowercased()
        if lower.contains("history") { return "clock" }
        if lower.contains("cookie") { return "cylinder.split.1x2" }
        if lower.contains("cache") { return "internaldrive" }
        if lower.contains("local storage") || lower.contains("localstorage") { return "tray.full" }
        if lower.contains("database") { return "cylinder" }
        return "doc"
    }

    func testAbbreviatePathReplacesHome() {
        if let home = ProcessInfo.processInfo.environment["HOME"] {
            let path = "\(home)/Library/Safari/History.db"
            XCTAssertEqual(abbreviatePath(path), "~/Library/Safari/History.db")
        }
    }

    func testAbbreviatePathLeavesNonHomePaths() {
        let path = "/tmp/some/random/path"
        XCTAssertEqual(abbreviatePath(path), path)
    }

    func testAbbreviatePathHandlesMultipleHomeOccurrences() {
        if let home = ProcessInfo.processInfo.environment["HOME"] {
            let path = "\(home)/Library/\(home)"
            let abbreviated = abbreviatePath(path)
            // Both occurrences should be replaced
            XCTAssertFalse(abbreviated.contains(home))
        }
    }

    func testPathIconHistory() {
        XCTAssertEqual(pathIcon("/Library/Safari/History.db"), "clock")
    }

    func testPathIconCookie() {
        XCTAssertEqual(pathIcon("/Library/Cookies/Cookies.binarycookies"), "cylinder.split.1x2")
    }

    func testPathIconCache() {
        XCTAssertEqual(pathIcon("/Library/Caches/com.apple.Safari"), "internaldrive")
    }

    func testPathIconLocalStorage() {
        XCTAssertEqual(pathIcon("/Library/Safari/LocalStorage"), "tray.full")
    }

    func testPathIconLocalStorageJoined() {
        XCTAssertEqual(pathIcon("/Library/Safari/localstorage"), "tray.full")
    }

    func testPathIconDatabase() {
        XCTAssertEqual(pathIcon("/Library/Safari/Databases"), "cylinder")
    }

    func testPathIconDefaultDoc() {
        XCTAssertEqual(pathIcon("/Library/Safari/SomeOtherFile"), "doc")
    }

    func testPathIconPriorityHistoryBeforeCookie() {
        // History check comes first in the chain
        XCTAssertEqual(pathIcon("/History/Cookie"), "clock")
    }
}

// MARK: PrivacyBrowserSelectionTests

/// Tests for browser selection logic — select all, deselect, toggle, and batch operations.
final class PrivacyBrowserSelectionTests: XCTestCase {

    private func makeBrowserList() -> [FfiBrowserData] {
        [
            FfiBrowserData(browserName: "Safari", totalSize: 50_000_000, isInstalled: true, dataPaths: ["/a"], humanReadableSize: "47.7 MB"),
            FfiBrowserData(browserName: "Chrome", totalSize: 200_000_000, isInstalled: true, dataPaths: ["/b", "/c"], humanReadableSize: "190.7 MB"),
            FfiBrowserData(browserName: "Firefox", totalSize: 30_000_000, isInstalled: true, dataPaths: ["/d"], humanReadableSize: "28.6 MB"),
        ]
    }

    func testSelectAllBrowsers() {
        let browsers = makeBrowserList()
        let allNames = Set(browsers.map(\.browserName))
        var selected = Set<String>()
        selected.formUnion(allNames)
        XCTAssertEqual(selected.count, 3)
        XCTAssertTrue(selected.contains("Safari"))
        XCTAssertTrue(selected.contains("Chrome"))
        XCTAssertTrue(selected.contains("Firefox"))
    }

    func testDeselectAllBrowsers() {
        let browsers = makeBrowserList()
        let allNames = Set(browsers.map(\.browserName))
        var selected = allNames
        selected.subtract(allNames)
        XCTAssertTrue(selected.isEmpty)
    }

    func testToggleSelection() {
        var selected: Set<String> = ["Safari", "Chrome"]
        // Toggle Safari off
        if selected.contains("Safari") {
            selected.remove("Safari")
        } else {
            selected.insert("Safari")
        }
        XCTAssertFalse(selected.contains("Safari"))
        XCTAssertTrue(selected.contains("Chrome"))
    }

    func testToggleSelectionAddsNew() {
        var selected: Set<String> = ["Safari"]
        // Toggle Firefox on
        if selected.contains("Firefox") {
            selected.remove("Firefox")
        } else {
            selected.insert("Firefox")
        }
        XCTAssertTrue(selected.contains("Firefox"))
        XCTAssertEqual(selected.count, 2)
    }

    func testAllSelectedCheck() {
        let browsers = makeBrowserList()
        let allNames = Set(browsers.map(\.browserName))
        let selected = allNames
        let allSelected = !allNames.isEmpty && allNames.isSubset(of: selected)
        XCTAssertTrue(allSelected)
    }

    func testNotAllSelectedCheck() {
        let browsers = makeBrowserList()
        let allNames = Set(browsers.map(\.browserName))
        let selected: Set<String> = ["Safari", "Chrome"] // missing Firefox
        let allSelected = !allNames.isEmpty && allNames.isSubset(of: selected)
        XCTAssertFalse(allSelected)
    }

    func testEmptySelectionNotAllSelected() {
        let browsers = makeBrowserList()
        let allNames = Set(browsers.map(\.browserName))
        let selected = Set<String>()
        let allSelected = !allNames.isEmpty && allNames.isSubset(of: selected)
        XCTAssertFalse(allSelected)
    }

    func testSelectedSizeCalculation() {
        let browsers = makeBrowserList()
        let selected: Set<String> = ["Safari", "Chrome"]
        let selectedSize = browsers
            .filter { selected.contains($0.browserName) }
            .reduce(0 as UInt64) { $0 + $1.totalSize }
        XCTAssertEqual(selectedSize, 250_000_000) // 50M + 200M
    }

    func testFilterBrowsersBySelection() {
        let browsers = makeBrowserList()
        let selected: Set<String> = ["Chrome"]
        let filtered = browsers.filter { selected.contains($0.browserName) }
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered.first?.browserName, "Chrome")
    }
}

// MARK: PrivacyConfirmationTests

/// Tests for confirmation dialog title and message generation.
final class PrivacyConfirmationTests: XCTestCase {

    private func makeBrowser(_ name: String, size: UInt64, readable: String) -> FfiBrowserData {
        FfiBrowserData(
            browserName: name,
            totalSize: size,
            isInstalled: true,
            dataPaths: ["/path"],
            humanReadableSize: readable
        )
    }

    // Replicate PrivacyView's private confirmationTitle logic
    private func confirmationTitle(singleBrowser: FfiBrowserData?, selectedCount: Int) -> String {
        if let single = singleBrowser {
            return "Clean \(single.browserName) data?"
        }
        return "Clean \(selectedCount) browser\(selectedCount == 1 ? "" : "s")?"
    }

    // Replicate PrivacyView's private confirmationMessage logic
    private func confirmationMessage(
        singleBrowser: FfiBrowserData?,
        browserData: [FfiBrowserData],
        selectedBrowsers: Set<String>
    ) -> String {
        if let single = singleBrowser {
            return "This will permanently delete \(single.humanReadableSize) of \(single.browserName) browsing history, cookies, cache, and local storage. This action cannot be undone."
        }
        let totalSize = browserData
            .filter { selectedBrowsers.contains($0.browserName) }
            .reduce(0 as UInt64) { $0 + $1.totalSize }
        return "This will permanently delete \(totalSize.formattedBytes) of browsing history, cookies, cache, and local storage from \(selectedBrowsers.count) browser\(selectedBrowsers.count == 1 ? "" : "s"). This action cannot be undone."
    }

    func testSingleBrowserConfirmationTitle() {
        let safari = makeBrowser("Safari", size: 50_000_000, readable: "47.7 MB")
        let title = confirmationTitle(singleBrowser: safari, selectedCount: 0)
        XCTAssertEqual(title, "Clean Safari data?")
    }

    func testBatchConfirmationTitlePlural() {
        let title = confirmationTitle(singleBrowser: nil, selectedCount: 3)
        XCTAssertEqual(title, "Clean 3 browsers?")
    }

    func testBatchConfirmationTitleSingular() {
        let title = confirmationTitle(singleBrowser: nil, selectedCount: 1)
        XCTAssertEqual(title, "Clean 1 browser?")
    }

    func testSingleBrowserConfirmationMessage() {
        let safari = makeBrowser("Safari", size: 50_000_000, readable: "47.7 MB")
        let message = confirmationMessage(singleBrowser: safari, browserData: [], selectedBrowsers: [])
        XCTAssertTrue(message.contains("47.7 MB"))
        XCTAssertTrue(message.contains("Safari"))
        XCTAssertTrue(message.contains("cannot be undone"))
    }

    func testBatchConfirmationMessageContainsCount() {
        let browsers = [
            makeBrowser("Safari", size: 50_000_000, readable: "47.7 MB"),
            makeBrowser("Chrome", size: 200_000_000, readable: "190.7 MB"),
        ]
        let selected: Set<String> = ["Safari", "Chrome"]
        let message = confirmationMessage(singleBrowser: nil, browserData: browsers, selectedBrowsers: selected)
        XCTAssertTrue(message.contains("2 browsers"))
        XCTAssertTrue(message.contains("cannot be undone"))
    }

    func testBatchConfirmationMessageSingular() {
        let browsers = [
            makeBrowser("Firefox", size: 30_000_000, readable: "28.6 MB"),
        ]
        let selected: Set<String> = ["Firefox"]
        let message = confirmationMessage(singleBrowser: nil, browserData: browsers, selectedBrowsers: selected)
        XCTAssertTrue(message.contains("1 browser"))
        XCTAssertFalse(message.contains("1 browsers"))
    }
}

// MARK: PrivacyCleanResultsProcessingTests

/// Tests for clean results aggregation — succeeded/failed counts, total freed bytes.
final class PrivacyCleanResultsProcessingTests: XCTestCase {

    private func makeResults() -> [FfiPrivacyCleanResult] {
        [
            FfiPrivacyCleanResult(browserName: "Safari", pathsDeleted: 4, bytesFreed: 52_428_800, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
            FfiPrivacyCleanResult(browserName: "Chrome", pathsDeleted: 8, bytesFreed: 209_715_200, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
            FfiPrivacyCleanResult(browserName: "Firefox", pathsDeleted: 0, bytesFreed: 0, errors: ["Permission denied"], isSuccess: false, status: .cleaned, statusReason: nil),
        ]
    }

    func testSucceededCount() {
        let results = makeResults()
        let succeeded = results.filter(\.isSuccess).count
        XCTAssertEqual(succeeded, 2)
    }

    func testFailedCount() {
        let results = makeResults()
        let failed = results.filter { !$0.isSuccess }.count
        XCTAssertEqual(failed, 1)
    }

    func testTotalFreedBytes() {
        let results = makeResults()
        let totalFreed = results.reduce(0 as UInt64) { $0 + $1.bytesFreed }
        XCTAssertEqual(totalFreed, 262_144_000) // 52428800 + 209715200
    }

    func testTotalPathsDeleted() {
        let results = makeResults()
        let totalPaths = results.reduce(0 as UInt64) { $0 + $1.pathsDeleted }
        XCTAssertEqual(totalPaths, 12)
    }

    func testFlatMapErrors() {
        let results = makeResults()
        let errors = results.flatMap(\.errors)
        XCTAssertEqual(errors.count, 1)
        XCTAssertEqual(errors.first, "Permission denied")
    }

    func testAllSucceeded() {
        let results: [FfiPrivacyCleanResult] = [
            FfiPrivacyCleanResult(browserName: "Safari", pathsDeleted: 4, bytesFreed: 100, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
            FfiPrivacyCleanResult(browserName: "Chrome", pathsDeleted: 2, bytesFreed: 200, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
        ]
        let failed = results.count - results.filter(\.isSuccess).count
        XCTAssertEqual(failed, 0)
    }

    func testAllFailed() {
        let results: [FfiPrivacyCleanResult] = [
            FfiPrivacyCleanResult(browserName: "Safari", pathsDeleted: 0, bytesFreed: 0, errors: ["err1"], isSuccess: false, status: .cleaned, statusReason: nil),
            FfiPrivacyCleanResult(browserName: "Chrome", pathsDeleted: 0, bytesFreed: 0, errors: ["err2"], isSuccess: false, status: .cleaned, statusReason: nil),
        ]
        let succeeded = results.filter(\.isSuccess).count
        XCTAssertEqual(succeeded, 0)
        let errors = results.flatMap(\.errors)
        XCTAssertEqual(errors.count, 2)
    }

    func testEmptyResultsProcessing() {
        let results: [FfiPrivacyCleanResult] = []
        let totalFreed = results.reduce(0 as UInt64) { $0 + $1.bytesFreed }
        let succeeded = results.filter(\.isSuccess).count
        XCTAssertEqual(totalFreed, 0)
        XCTAssertEqual(succeeded, 0)
    }
}

// MARK: PrivacySortingTests

/// Tests for browser data sorting — descending by total size.
final class PrivacySortingTests: XCTestCase {

    func testBrowsersSortedByTotalSizeDescending() {
        let browsers = [
            FfiBrowserData(browserName: "Firefox", totalSize: 30_000_000, isInstalled: true, dataPaths: [], humanReadableSize: "28.6 MB"),
            FfiBrowserData(browserName: "Chrome", totalSize: 200_000_000, isInstalled: true, dataPaths: [], humanReadableSize: "190.7 MB"),
            FfiBrowserData(browserName: "Safari", totalSize: 50_000_000, isInstalled: true, dataPaths: [], humanReadableSize: "47.7 MB"),
        ]
        let sorted = browsers.sorted { $0.totalSize > $1.totalSize }
        XCTAssertEqual(sorted[0].browserName, "Chrome")
        XCTAssertEqual(sorted[1].browserName, "Safari")
        XCTAssertEqual(sorted[2].browserName, "Firefox")
    }

    func testSortingWithEqualSizes() {
        let browsers = [
            FfiBrowserData(browserName: "Arc", totalSize: 100_000, isInstalled: true, dataPaths: [], humanReadableSize: "97.7 KB"),
            FfiBrowserData(browserName: "Brave", totalSize: 100_000, isInstalled: true, dataPaths: [], humanReadableSize: "97.7 KB"),
        ]
        let sorted = browsers.sorted { $0.totalSize > $1.totalSize }
        XCTAssertEqual(sorted.count, 2)
        // Both are present (order of equal elements is stable but non-deterministic)
        XCTAssertTrue(sorted.contains { $0.browserName == "Arc" })
        XCTAssertTrue(sorted.contains { $0.browserName == "Brave" })
    }

    func testSortingPreservesAllItems() {
        let browsers = [
            FfiBrowserData(browserName: "Safari", totalSize: 1, isInstalled: true, dataPaths: [], humanReadableSize: "1 B"),
            FfiBrowserData(browserName: "Chrome", totalSize: 3, isInstalled: true, dataPaths: [], humanReadableSize: "3 B"),
            FfiBrowserData(browserName: "Firefox", totalSize: 2, isInstalled: true, dataPaths: [], humanReadableSize: "2 B"),
            FfiBrowserData(browserName: "Arc", totalSize: 7, isInstalled: true, dataPaths: [], humanReadableSize: "7 B"),
            FfiBrowserData(browserName: "Edge", totalSize: 5, isInstalled: true, dataPaths: [], humanReadableSize: "5 B"),
            FfiBrowserData(browserName: "Brave", totalSize: 4, isInstalled: true, dataPaths: [], humanReadableSize: "4 B"),
            FfiBrowserData(browserName: "Opera", totalSize: 6, isInstalled: true, dataPaths: [], humanReadableSize: "6 B"),
        ]
        let sorted = browsers.sorted { $0.totalSize > $1.totalSize }
        XCTAssertEqual(sorted.count, 7)
        XCTAssertEqual(sorted.first?.browserName, "Arc")
        XCTAssertEqual(sorted.last?.browserName, "Safari")
    }
}

// MARK: PrivacyCleanProgressTests

/// Tests for per-browser cleaning progress fraction calculation.
final class PrivacyCleanProgressTests: XCTestCase {

    func testProgressFractionForSingleBrowser() {
        let total = 1
        let fraction = Double(0) / Double(max(total, 1))
        XCTAssertEqual(fraction, 0.0)
    }

    func testProgressFractionMidway() {
        let total = 4
        let fraction = Double(2) / Double(max(total, 1))
        XCTAssertEqual(fraction, 0.5)
    }

    func testProgressFractionNearEnd() {
        let total = 5
        let fraction = Double(4) / Double(max(total, 1))
        XCTAssertEqual(fraction, 0.8, accuracy: 0.001)
    }

    func testProgressFractionNeverExceedsOne() {
        for total in 1...10 {
            for i in 0..<total {
                let fraction = Double(i) / Double(max(total, 1))
                XCTAssertLessThan(fraction, 1.0)
                XCTAssertGreaterThanOrEqual(fraction, 0.0)
            }
        }
    }

    func testProgressMessageForEachBrowser() {
        let browsers = ["Safari", "Chrome", "Firefox"]
        for browser in browsers {
            let message = "Cleaning \(browser)..."
            XCTAssertTrue(message.contains(browser))
        }
    }
}

// MARK: PrivacyAccessibilitySummaryTests

/// Tests for accessibility summary generation from clean results.
final class PrivacyAccessibilitySummaryTests: XCTestCase {

    // Replicate PrivacyView's private completedAccessibilitySummary logic
    private func accessibilitySummary(from results: [FfiPrivacyCleanResult]) -> String {
        let succeeded = results.filter(\.isSuccess).count
        let failed = results.count - succeeded
        let totalFreed = results.reduce(0 as UInt64) { $0 + $1.bytesFreed }
        var parts = ["\(succeeded) browsers cleaned", "\(totalFreed.formattedBytes) freed"]
        if failed > 0 { parts.append("\(failed) failed") }
        return parts.joined(separator: ", ")
    }

    func testAllSucceededSummary() {
        let results = [
            FfiPrivacyCleanResult(browserName: "Safari", pathsDeleted: 4, bytesFreed: 52_428_800, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
            FfiPrivacyCleanResult(browserName: "Chrome", pathsDeleted: 8, bytesFreed: 209_715_200, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
        ]
        let summary = accessibilitySummary(from: results)
        XCTAssertTrue(summary.contains("2 browsers cleaned"))
        XCTAssertFalse(summary.contains("failed"))
    }

    func testPartialFailureSummary() {
        let results = [
            FfiPrivacyCleanResult(browserName: "Safari", pathsDeleted: 4, bytesFreed: 100, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
            FfiPrivacyCleanResult(browserName: "Chrome", pathsDeleted: 0, bytesFreed: 0, errors: ["err"], isSuccess: false, status: .cleaned, statusReason: nil),
        ]
        let summary = accessibilitySummary(from: results)
        XCTAssertTrue(summary.contains("1 browsers cleaned"))
        XCTAssertTrue(summary.contains("1 failed"))
    }

    func testAllFailedSummary() {
        let results = [
            FfiPrivacyCleanResult(browserName: "Safari", pathsDeleted: 0, bytesFreed: 0, errors: ["err"], isSuccess: false, status: .cleaned, statusReason: nil),
        ]
        let summary = accessibilitySummary(from: results)
        XCTAssertTrue(summary.contains("0 browsers cleaned"))
        XCTAssertTrue(summary.contains("1 failed"))
    }
}

// MARK: PrivacyStatusDescriptionTests

/// Tests for status description text generation per flow state.
final class PrivacyStatusDescriptionTests: XCTestCase {

    // Replicate PrivacyView's private statusDescription logic for testability
    private func statusDescription(
        flowState: PrivacyViewModel.FlowState,
        browserData: [FfiBrowserData] = [],
        selectedBrowsers: Set<String> = [],
        cleanResults: [FfiPrivacyCleanResult] = [],
        errorMessage: String? = nil
    ) -> String {
        switch flowState {
        case .idle:
            return "Scan your browsers for history, cookies, cache, and other privacy-sensitive data"
        case .scanning:
            return "Checking installed browsers for privacy data..."
        case .results:
            if browserData.isEmpty {
                return "No browsers with privacy data found"
            }
            let total = browserData.filter { selectedBrowsers.contains($0.browserName) }
                .reduce(0 as UInt64) { $0 + $1.totalSize }
            if selectedBrowsers.isEmpty {
                return "\(browserData.count) browser\(browserData.count == 1 ? "" : "s") found — select browsers to clean"
            }
            return "\(selectedBrowsers.count) selected — \(total.formattedBytes) to clean"
        case .cleaning:
            return "Cleaning browser data..."
        case .completed:
            let totalFreed = cleanResults.reduce(0 as UInt64) { $0 + $1.bytesFreed }
            let succeeded = cleanResults.filter(\.isSuccess).count
            let failed = cleanResults.count - succeeded
            if failed == 0 {
                return "Cleaned \(succeeded) browser\(succeeded == 1 ? "" : "s") — \(totalFreed.formattedBytes) freed"
            }
            return "\(succeeded) cleaned, \(failed) failed — \(totalFreed.formattedBytes) freed"
        case .error:
            return errorMessage ?? "An error occurred"
        }
    }

    func testIdleDescription() {
        let desc = statusDescription(flowState: .idle)
        XCTAssertTrue(desc.contains("Scan your browsers"))
    }

    func testScanningDescription() {
        let desc = statusDescription(flowState: .scanning)
        XCTAssertTrue(desc.contains("Checking installed browsers"))
    }

    func testResultsEmptyDescription() {
        let desc = statusDescription(flowState: .results, browserData: [])
        XCTAssertEqual(desc, "No browsers with privacy data found")
    }

    func testResultsNoneSelectedDescription() {
        let browsers = [
            FfiBrowserData(browserName: "Safari", totalSize: 100, isInstalled: true, dataPaths: [], humanReadableSize: "100 B"),
        ]
        let desc = statusDescription(flowState: .results, browserData: browsers, selectedBrowsers: [])
        XCTAssertTrue(desc.contains("1 browser found"))
        XCTAssertTrue(desc.contains("select browsers to clean"))
    }

    func testResultsMultipleBrowsersNoneSelected() {
        let browsers = [
            FfiBrowserData(browserName: "Safari", totalSize: 100, isInstalled: true, dataPaths: [], humanReadableSize: "100 B"),
            FfiBrowserData(browserName: "Chrome", totalSize: 200, isInstalled: true, dataPaths: [], humanReadableSize: "200 B"),
            FfiBrowserData(browserName: "Firefox", totalSize: 300, isInstalled: true, dataPaths: [], humanReadableSize: "300 B"),
        ]
        let desc = statusDescription(flowState: .results, browserData: browsers, selectedBrowsers: [])
        XCTAssertTrue(desc.contains("3 browsers found"))
    }

    func testResultsWithSelectionDescription() {
        let browsers = [
            FfiBrowserData(browserName: "Safari", totalSize: 50_000_000, isInstalled: true, dataPaths: [], humanReadableSize: "47.7 MB"),
            FfiBrowserData(browserName: "Chrome", totalSize: 200_000_000, isInstalled: true, dataPaths: [], humanReadableSize: "190.7 MB"),
        ]
        let desc = statusDescription(flowState: .results, browserData: browsers, selectedBrowsers: ["Safari", "Chrome"])
        XCTAssertTrue(desc.contains("2 selected"))
        XCTAssertTrue(desc.contains("to clean"))
    }

    func testCleaningDescription() {
        let desc = statusDescription(flowState: .cleaning)
        XCTAssertEqual(desc, "Cleaning browser data...")
    }

    func testCompletedAllSuccessDescription() {
        let results = [
            FfiPrivacyCleanResult(browserName: "Safari", pathsDeleted: 4, bytesFreed: 100, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
            FfiPrivacyCleanResult(browserName: "Chrome", pathsDeleted: 3, bytesFreed: 200, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
        ]
        let desc = statusDescription(flowState: .completed, cleanResults: results)
        XCTAssertTrue(desc.contains("Cleaned 2 browsers"))
        XCTAssertTrue(desc.contains("freed"))
    }

    func testCompletedSingleBrowserSuccessDescription() {
        let results = [
            FfiPrivacyCleanResult(browserName: "Safari", pathsDeleted: 4, bytesFreed: 100, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
        ]
        let desc = statusDescription(flowState: .completed, cleanResults: results)
        XCTAssertTrue(desc.contains("Cleaned 1 browser"))
        XCTAssertFalse(desc.contains("1 browsers")) // singular
    }

    func testCompletedWithFailuresDescription() {
        let results = [
            FfiPrivacyCleanResult(browserName: "Safari", pathsDeleted: 4, bytesFreed: 100, errors: [], isSuccess: true, status: .cleaned, statusReason: nil),
            FfiPrivacyCleanResult(browserName: "Chrome", pathsDeleted: 0, bytesFreed: 0, errors: ["err"], isSuccess: false, status: .cleaned, statusReason: nil),
        ]
        let desc = statusDescription(flowState: .completed, cleanResults: results)
        XCTAssertTrue(desc.contains("1 cleaned"))
        XCTAssertTrue(desc.contains("1 failed"))
    }

    func testErrorDescriptionWithMessage() {
        let desc = statusDescription(flowState: .error, errorMessage: "Network error")
        XCTAssertEqual(desc, "Network error")
    }

    func testErrorDescriptionFallback() {
        let desc = statusDescription(flowState: .error)
        XCTAssertEqual(desc, "An error occurred")
    }
}

// MARK: PrivacyViewRoutingTests

/// Tests for Privacy sidebar section and ContentView navigation routing.
final class PrivacyViewRoutingTests: XCTestCase {

    func testPrivacySidebarSection() {
        XCTAssertEqual(SidebarSection.privacy.rawValue, "Privacy")
    }

    func testPrivacySidebarIcon() {
        XCTAssertEqual(SidebarSection.privacy.icon, "hand.raised.fill")
    }

    func testPrivacyIsInProtectionGroup() {
        let protectionItems = SidebarGroup.protection.items
        XCTAssertTrue(protectionItems.contains(.privacy))
    }

    func testPrivacySidebarSectionId() {
        let section = SidebarSection.privacy
        XCTAssertEqual(section.id, "Privacy")
        XCTAssertFalse(section.icon.isEmpty)
    }

    func testProtectionColorMatchesThemeForPrivacy() {
        // Protection retains its red identity with appearance-specific readable ink.
        for (name, expected) in [(NSAppearance.Name.aqua, [172.0, 48.0, 56.0]),
                                 (.darkAqua, [255.0, 146.0, 143.0])] {
            NSAppearance(named: name)?.performAsCurrentDrawingAppearance {
                guard let actual = NSColor(Theme.protection).usingColorSpace(.sRGB) else {
                    XCTFail("Protection ink must resolve")
                    return
                }
                XCTAssertEqual(Double(actual.redComponent), expected[0] / 255, accuracy: 0.001)
                XCTAssertEqual(Double(actual.greenComponent), expected[1] / 255, accuracy: 0.001)
                XCTAssertEqual(Double(actual.blueComponent), expected[2] / 255, accuracy: 0.001)
            }
        }
    }
}
