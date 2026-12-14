import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-15 — fifteenth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the B3-16 banner.
// They share a coherent topic — the Uninstaller feature surface:
//   - UninstallerView VM FlowState transitions,
//   - Sort-order enum + sorting logic,
//   - FFI value types (FfiInstalledApp, FfiUninstallResult),
//   - Filter logic + size classification,
//   - Sidebar routing, theme tokens, a11y, edge cases,
//   - View rendering smoke tests, confirm dialog, context menu.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - B3-16 Uninstaller View Tests

// MARK: - Uninstaller Flow State Tests

final class UninstallerFlowStateTests: XCTestCase {

    func testFlowStateIdleEquality() {
        let a: UninstallerViewModel.FlowState = .idle
        let b: UninstallerViewModel.FlowState = .idle
        XCTAssertEqual(a, b)
    }

    func testFlowStateScanningEquality() {
        let a: UninstallerViewModel.FlowState = .scanning
        let b: UninstallerViewModel.FlowState = .scanning
        XCTAssertEqual(a, b)
    }

    func testFlowStateLoadedEquality() {
        let a: UninstallerViewModel.FlowState = .loaded
        let b: UninstallerViewModel.FlowState = .loaded
        XCTAssertEqual(a, b)
    }

    func testFlowStateErrorEquality() {
        let a: UninstallerViewModel.FlowState = .error
        let b: UninstallerViewModel.FlowState = .error
        XCTAssertEqual(a, b)
    }

    func testFlowStateInequalityIdleVsScanning() {
        XCTAssertNotEqual(UninstallerViewModel.FlowState.idle, .scanning)
    }

    func testFlowStateInequalityLoadedVsError() {
        XCTAssertNotEqual(UninstallerViewModel.FlowState.loaded, .error)
    }

    func testFlowStateInequalityScanningVsLoaded() {
        XCTAssertNotEqual(UninstallerViewModel.FlowState.scanning, .loaded)
    }

    func testAllFourFlowStatesAreDifferent() {
        let states: [UninstallerViewModel.FlowState] = [.idle, .scanning, .loaded, .error]
        for i in 0..<states.count {
            for j in (i + 1)..<states.count {
                XCTAssertNotEqual(states[i], states[j],
                    "\(states[i]) should not equal \(states[j])")
            }
        }
    }
}

// MARK: - Uninstaller Sort Order Tests

final class UninstallerSortOrderTests: XCTestCase {

    func testSortOrderCaseCount() {
        XCTAssertEqual(UninstallerViewModel.SortOrder.allCases.count, 4)
    }

    func testSortOrderSizeDescendingLabel() {
        XCTAssertEqual(UninstallerViewModel.SortOrder.sizeDescending.label, "Largest First")
    }

    func testSortOrderSizeAscendingLabel() {
        XCTAssertEqual(UninstallerViewModel.SortOrder.sizeAscending.label, "Smallest First")
    }

    func testSortOrderNameAscendingLabel() {
        XCTAssertEqual(UninstallerViewModel.SortOrder.nameAscending.label, "Name A→Z")
    }

    func testSortOrderNameDescendingLabel() {
        XCTAssertEqual(UninstallerViewModel.SortOrder.nameDescending.label, "Name Z→A")
    }

    func testSortOrderSizeDescendingIcon() {
        XCTAssertEqual(UninstallerViewModel.SortOrder.sizeDescending.icon, "arrow.down.circle.fill")
    }

    func testSortOrderSizeAscendingIcon() {
        XCTAssertEqual(UninstallerViewModel.SortOrder.sizeAscending.icon, "arrow.up.circle.fill")
    }

    func testSortOrderNameAscendingIcon() {
        XCTAssertEqual(UninstallerViewModel.SortOrder.nameAscending.icon, "textformat.abc")
    }

    func testSortOrderNameDescendingIcon() {
        XCTAssertEqual(UninstallerViewModel.SortOrder.nameDescending.icon, "textformat.abc")
    }

    func testSortOrderIdentifiable() {
        let order = UninstallerViewModel.SortOrder.sizeDescending
        XCTAssertEqual(order.id, order.rawValue)
    }

    func testSortOrderUniqueIds() {
        let ids = UninstallerViewModel.SortOrder.allCases.map(\.id)
        XCTAssertEqual(Set(ids).count, ids.count, "All sort order IDs must be unique")
    }

    func testSortOrderUniqueLabels() {
        let labels = UninstallerViewModel.SortOrder.allCases.map(\.label)
        XCTAssertEqual(Set(labels).count, labels.count, "All sort order labels must be unique")
    }
}

// MARK: - FfiInstalledApp Model Tests

final class FfiInstalledAppModelTests: XCTestCase {

    private func makeSampleApp(
        name: String = "TestApp",
        bundleId: String = "com.test.app",
        path: String = "/Applications/TestApp.app",
        version: String = "1.0",
        size: UInt64 = 1_000_000,
        isAppStore: Bool = false
    ) -> FfiInstalledApp {
        FfiInstalledApp(name: name, bundleId: bundleId, path: path, version: version, size: size, isAppStore: isAppStore)
    }

    func testAppCreation() {
        let app = makeSampleApp()
        XCTAssertEqual(app.name, "TestApp")
        XCTAssertEqual(app.bundleId, "com.test.app")
        XCTAssertEqual(app.path, "/Applications/TestApp.app")
        XCTAssertEqual(app.version, "1.0")
        XCTAssertEqual(app.size, 1_000_000)
    }

    func testAppWithEmptyVersion() {
        let app = makeSampleApp(version: "")
        XCTAssertTrue(app.version.isEmpty)
    }

    func testAppWithZeroSize() {
        let app = makeSampleApp(size: 0)
        XCTAssertEqual(app.size, 0)
    }

    func testAppWithLargeSize() {
        let app = makeSampleApp(size: 10_000_000_000) // 10 GB
        XCTAssertEqual(app.size, 10_000_000_000)
    }

    func testAppWithUnicodeCharacters() {
        let app = makeSampleApp(name: "日本語アプリ", bundleId: "com.jp.アプリ")
        XCTAssertEqual(app.name, "日本語アプリ")
        XCTAssertEqual(app.bundleId, "com.jp.アプリ")
    }

    func testAppWithSpecialCharacters() {
        let app = makeSampleApp(name: "App (2023) — Final [Pro]")
        XCTAssertTrue(app.name.contains("("))
        XCTAssertTrue(app.name.contains("—"))
        XCTAssertTrue(app.name.contains("["))
    }

    func testAppWithLongName() {
        let longName = String(repeating: "A", count: 500)
        let app = makeSampleApp(name: longName)
        XCTAssertEqual(app.name.count, 500)
    }

    func testAppPathWithSpaces() {
        let app = makeSampleApp(
            path: "/Applications/My Favorite App With Spaces.app"
        )
        XCTAssertTrue(app.path.contains(" "))
    }

    func testAppPathUserDirectory() {
        let app = makeSampleApp(
            path: "/Users/testuser/Applications/Custom.app"
        )
        XCTAssertTrue(app.path.hasPrefix("/Users/"))
    }
}

// MARK: - FfiUninstallResult Model Tests

final class FfiUninstallResultModelTests: XCTestCase {

    func testResultCreation() {
        let result = FfiUninstallResult(appName: "TestApp", bytesFreed: 500_000, leftoversFound: 5)
        XCTAssertEqual(result.appName, "TestApp")
        XCTAssertEqual(result.bytesFreed, 500_000)
        XCTAssertEqual(result.leftoversFound, 5)
    }

    func testResultWithZeroLeftovers() {
        let result = FfiUninstallResult(appName: "Clean", bytesFreed: 1_000, leftoversFound: 0)
        XCTAssertEqual(result.leftoversFound, 0)
    }

    func testResultWithLargeFreedSpace() {
        let result = FfiUninstallResult(appName: "HeavyApp", bytesFreed: 5_000_000_000, leftoversFound: 42)
        XCTAssertEqual(result.bytesFreed, 5_000_000_000)
        XCTAssertEqual(result.leftoversFound, 42)
    }

    func testResultWithManyLeftovers() {
        let result = FfiUninstallResult(appName: "Bloated", bytesFreed: 100, leftoversFound: 999)
        XCTAssertEqual(result.leftoversFound, 999)
    }

    func testResultBytesFreedFormattedBytes() {
        let result = FfiUninstallResult(appName: "App", bytesFreed: 1_073_741_824, leftoversFound: 0)
        let formatted = result.bytesFreed.formattedBytes
        XCTAssertTrue(formatted.contains("GB") || formatted.contains("1"),
            "1 GB should format properly: got \(formatted)")
    }
}

// MARK: - Uninstaller Sorting Logic Tests

final class UninstallerSortingLogicTests: XCTestCase {

    private let sampleApps: [FfiInstalledApp] = [
        FfiInstalledApp(name: "Alpha", bundleId: "com.alpha", path: "/Applications/Alpha.app", version: "1.0", size: 500_000, isAppStore: false),
        FfiInstalledApp(name: "Bravo", bundleId: "com.bravo", path: "/Applications/Bravo.app", version: "2.0", size: 5_000_000, isAppStore: false),
        FfiInstalledApp(name: "Charlie", bundleId: "com.charlie", path: "/Applications/Charlie.app", version: "3.0", size: 1_000_000, isAppStore: false),
        FfiInstalledApp(name: "Delta", bundleId: "com.delta", path: "/Applications/Delta.app", version: "", size: 50_000_000, isAppStore: false),
    ]

    func testSortBySizeDescending() {
        let sorted = sampleApps.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted.first?.name, "Delta")
        XCTAssertEqual(sorted.last?.name, "Alpha")
    }

    func testSortBySizeAscending() {
        let sorted = sampleApps.sorted { $0.size < $1.size }
        XCTAssertEqual(sorted.first?.name, "Alpha")
        XCTAssertEqual(sorted.last?.name, "Delta")
    }

    func testSortByNameAscending() {
        let sorted = sampleApps.sorted {
            $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending
        }
        XCTAssertEqual(sorted.first?.name, "Alpha")
        XCTAssertEqual(sorted.last?.name, "Delta")
    }

    func testSortByNameDescending() {
        let sorted = sampleApps.sorted {
            $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedDescending
        }
        XCTAssertEqual(sorted.first?.name, "Delta")
        XCTAssertEqual(sorted.last?.name, "Alpha")
    }

    func testSortBySizeStability() {
        let apps = [
            FfiInstalledApp(name: "A", bundleId: "a", path: "/a", version: "", size: 1000, isAppStore: false),
            FfiInstalledApp(name: "B", bundleId: "b", path: "/b", version: "", size: 1000, isAppStore: false),
        ]
        let sorted = apps.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted.count, 2)
    }

    func testSortEmptyArray() {
        let apps: [FfiInstalledApp] = []
        let sorted = apps.sorted { $0.size > $1.size }
        XCTAssertTrue(sorted.isEmpty)
    }

    func testSortSingleElement() {
        let apps = [FfiInstalledApp(name: "Solo", bundleId: "com.solo", path: "/solo", version: "", size: 100, isAppStore: false)]
        let sorted = apps.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted.count, 1)
        XCTAssertEqual(sorted.first?.name, "Solo")
    }
}

// MARK: - Uninstaller Filter Logic Tests

final class UninstallerFilterLogicTests: XCTestCase {

    private let sampleApps: [FfiInstalledApp] = [
        FfiInstalledApp(name: "Xcode", bundleId: "com.apple.dt.Xcode", path: "/Applications/Xcode.app", version: "15.0", size: 10_000_000_000, isAppStore: false),
        FfiInstalledApp(name: "Slack", bundleId: "com.tinyspeck.slackmacgap", path: "/Applications/Slack.app", version: "4.36", size: 300_000_000, isAppStore: false),
        FfiInstalledApp(name: "Firefox", bundleId: "org.mozilla.firefox", path: "/Applications/Firefox.app", version: "120", size: 250_000_000, isAppStore: false),
        FfiInstalledApp(name: "Visual Studio Code", bundleId: "com.microsoft.VSCode", path: "/Applications/Visual Studio Code.app", version: "1.85", size: 400_000_000, isAppStore: false),
    ]

    func testFilterByNameExactMatch() {
        let query = "xcode"
        let filtered = sampleApps.filter { $0.name.lowercased().contains(query) }
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered.first?.name, "Xcode")
    }

    func testFilterByNamePartialMatch() {
        let query = "code"
        let filtered = sampleApps.filter {
            $0.name.lowercased().contains(query) ||
            $0.bundleId.lowercased().contains(query)
        }
        XCTAssertEqual(filtered.count, 2) // Xcode + Visual Studio Code
    }

    func testFilterByBundleId() {
        let query = "mozilla"
        let filtered = sampleApps.filter { $0.bundleId.lowercased().contains(query) }
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered.first?.name, "Firefox")
    }

    func testFilterCaseInsensitive() {
        let query = "SLACK"
        let filtered = sampleApps.filter { $0.name.lowercased().contains(query.lowercased()) }
        XCTAssertEqual(filtered.count, 1)
    }

    func testFilterNoResults() {
        let query = "nonexistent"
        let filtered = sampleApps.filter {
            $0.name.lowercased().contains(query) ||
            $0.bundleId.lowercased().contains(query)
        }
        XCTAssertTrue(filtered.isEmpty)
    }

    func testFilterEmptyQuery() {
        let query = ""
        let filtered = query.isEmpty ? sampleApps : sampleApps.filter { $0.name.lowercased().contains(query) }
        XCTAssertEqual(filtered.count, sampleApps.count)
    }

    func testFilterWithSpacesInName() {
        let query = "visual studio"
        let filtered = sampleApps.filter { $0.name.lowercased().contains(query) }
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered.first?.bundleId, "com.microsoft.VSCode")
    }

    func testFilterByBundleIdDomain() {
        let query = "com.apple"
        let filtered = sampleApps.filter { $0.bundleId.lowercased().contains(query) }
        XCTAssertEqual(filtered.count, 1)
    }
}

// MARK: - Uninstaller Size Classification Tests

final class UninstallerSizeClassificationTests: XCTestCase {

    func testLargeAppClassification() {
        let size: UInt64 = 600_000_000 // 600 MB
        XCTAssertTrue(size > 500_000_000, "600 MB should be classified as large")
    }

    func testMediumAppClassification() {
        let size: UInt64 = 200_000_000 // 200 MB
        XCTAssertTrue(size > 100_000_000 && size <= 500_000_000, "200 MB should be classified as medium")
    }

    func testSmallAppClassification() {
        let size: UInt64 = 50_000_000 // 50 MB
        XCTAssertTrue(size <= 100_000_000, "50 MB should be classified as small")
    }

    func testBoundaryExactly500MB() {
        let size: UInt64 = 500_000_000
        XCTAssertFalse(size > 500_000_000, "Exactly 500 MB is not large")
        XCTAssertTrue(size > 100_000_000 && size <= 500_000_000, "Exactly 500 MB is medium")
    }

    func testBoundaryExactly100MB() {
        let size: UInt64 = 100_000_000
        XCTAssertFalse(size > 100_000_000, "Exactly 100 MB is not medium")
        XCTAssertTrue(size <= 100_000_000, "Exactly 100 MB is small")
    }

    func testZeroSizeClassification() {
        let size: UInt64 = 0
        XCTAssertTrue(size <= 100_000_000, "Zero size should be classified as small")
    }

    func testVeryLargeAppClassification() {
        let size: UInt64 = 15_000_000_000 // 15 GB
        XCTAssertTrue(size > 500_000_000, "15 GB should be classified as large")
    }

    func testSizeCountsInAppList() {
        let apps = [
            FfiInstalledApp(name: "Tiny", bundleId: "a", path: "/a", version: "", size: 10_000, isAppStore: false),
            FfiInstalledApp(name: "Medium", bundleId: "b", path: "/b", version: "", size: 200_000_000, isAppStore: false),
            FfiInstalledApp(name: "Large", bundleId: "c", path: "/c", version: "", size: 600_000_000, isAppStore: false),
            FfiInstalledApp(name: "Huge", bundleId: "d", path: "/d", version: "", size: 2_000_000_000, isAppStore: false),
        ]
        let large = apps.filter { $0.size > 500_000_000 }.count
        let medium = apps.filter { $0.size > 100_000_000 && $0.size <= 500_000_000 }.count
        let small = apps.count - large - medium
        XCTAssertEqual(large, 2)
        XCTAssertEqual(medium, 1)
        XCTAssertEqual(small, 1)
    }
}

// MARK: - Uninstaller Navigation Routing Tests

final class UninstallerNavigationRoutingTests: XCTestCase {

    func testUninstallerNavigationCase() {
        let section = SidebarSection.uninstaller
        XCTAssertNotNil(section)
    }

    func testUninstallerDisplayName() {
        XCTAssertEqual(SidebarSection.uninstaller.rawValue, "Uninstaller")
    }

    func testUninstallerIcon() {
        XCTAssertEqual(SidebarSection.uninstaller.icon, "xmark.app.fill")
    }

    func testUninstallerGroup() {
        XCTAssertEqual(SidebarSection.uninstaller.group, .applications)
    }

    func testUninstallerIdentifiable() {
        let section = SidebarSection.uninstaller
        XCTAssertEqual(section.id, section.rawValue)
    }

    func testApplicationsGroupContainsUninstaller() {
        let appGroup = SidebarGroup.applications
        XCTAssertTrue(appGroup.items.contains(.uninstaller))
    }
}

// MARK: - Uninstaller Theme Tests

final class UninstallerThemeTests: XCTestCase {

    func testApplicationsColorExists() {
        let color = Theme.applications
        XCTAssertNotNil(color)
    }

    func testApplicationsColorIsPurple() {
        // Theme.applications = Color(red: 0.65, green: 0.55, blue: 0.95)
        // Verify it's distinguishable by checking it's not the same as other category colors
        XCTAssertNotEqual(
            Theme.applications.description,
            Theme.cleanup.description,
            "Applications color should differ from cleanup"
        )
    }

    func testFormattedBytesKB() {
        let size: UInt64 = 1_500
        let formatted = size.formattedBytes
        XCTAssertTrue(
            formatted.contains("KB") || formatted.contains("kB") || formatted.contains("1"),
            "1.5 KB should format: got \(formatted)"
        )
    }

    func testFormattedBytesMB() {
        let size: UInt64 = 5_242_880
        let formatted = size.formattedBytes
        XCTAssertTrue(
            formatted.contains("MB") || formatted.contains("5"),
            "5 MB should format: got \(formatted)"
        )
    }

    func testFormattedBytesGB() {
        let size: UInt64 = 2_147_483_648
        let formatted = size.formattedBytes
        XCTAssertTrue(
            formatted.contains("GB") || formatted.contains("2"),
            "2 GB should format: got \(formatted)"
        )
    }

    func testFormattedBytesZero() {
        let size: UInt64 = 0
        let formatted = size.formattedBytes
        XCTAssertFalse(formatted.isEmpty, "Zero bytes should still produce a string")
    }

    func testDangerColorForLargeApps() {
        // > 500 MB apps use Theme.danger color
        XCTAssertNotNil(Theme.danger)
    }

    func testWarningColorForMediumApps() {
        // 100-500 MB apps use Theme.warning color
        XCTAssertNotNil(Theme.warning)
    }

    func testSuccessColorForSmallApps() {
        // < 100 MB apps use Theme.success
        XCTAssertNotNil(Theme.success)
    }
}

// MARK: - Uninstaller Accessibility Tests

final class UninstallerAccessibilityTests: XCTestCase {

    func testAppRowAccessibilityLabelFormat() {
        let app = FfiInstalledApp(name: "Slack", bundleId: "com.slack", path: "/Applications/Slack.app", version: "4.0", size: 300_000_000, isAppStore: false)
        let label = "\(app.name), \(app.size.formattedBytes)"
        XCTAssertTrue(label.contains("Slack"))
        XCTAssertFalse(label.isEmpty)
    }

    func testAppRowAccessibilityHintContent() {
        let hint = "Double-tap to expand details. Option-tap to uninstall."
        XCTAssertTrue(hint.contains("expand"))
        XCTAssertTrue(hint.contains("uninstall"))
    }

    func testSortChipAccessibilityLabel() {
        let order = UninstallerViewModel.SortOrder.sizeDescending
        let label = "Sort by \(order.label)"
        XCTAssertEqual(label, "Sort by Largest First")
    }

    func testUninstallResultAccessibilityLabel() {
        let result = FfiUninstallResult(appName: "TestApp", bytesFreed: 1_000_000, leftoversFound: 3)
        let label = "Uninstall complete: \(result.appName) removed, \(result.bytesFreed.formattedBytes) freed"
        XCTAssertTrue(label.contains("TestApp"))
        XCTAssertTrue(label.contains("freed"))
    }

    func testClearSearchAccessibilityLabel() {
        let label = "Clear search"
        XCTAssertEqual(label, "Clear search")
    }

    func testDismissResultAccessibilityLabel() {
        let label = "Dismiss result"
        XCTAssertEqual(label, "Dismiss result")
    }
}

// MARK: - Uninstaller Edge Case Tests

final class UninstallerEdgeCaseTests: XCTestCase {

    func testEmptyAppList() {
        let apps: [FfiInstalledApp] = []
        XCTAssertTrue(apps.isEmpty)
        XCTAssertEqual(apps.reduce(UInt64(0)) { $0 + $1.size }, 0)
    }

    func testSingleAppInList() {
        let apps = [FfiInstalledApp(name: "Solo", bundleId: "com.solo", path: "/solo.app", version: "", size: 100, isAppStore: false)]
        XCTAssertEqual(apps.count, 1)
    }

    func testVeryLongAppName() {
        let longName = String(repeating: "X", count: 1000)
        let app = FfiInstalledApp(name: longName, bundleId: "com.test", path: "/test.app", version: "", size: 0, isAppStore: false)
        XCTAssertEqual(app.name.count, 1000)
    }

    func testEmptyBundleId() {
        let app = FfiInstalledApp(name: "NoBundle", bundleId: "", path: "/test.app", version: "", size: 0, isAppStore: false)
        XCTAssertTrue(app.bundleId.isEmpty)
    }

    func testDuplicateBundleIds() {
        let apps = [
            FfiInstalledApp(name: "App1", bundleId: "com.dup", path: "/a", version: "1.0", size: 100, isAppStore: false),
            FfiInstalledApp(name: "App2", bundleId: "com.dup", path: "/b", version: "2.0", size: 200, isAppStore: false),
        ]
        let uniqueIds = Set(apps.map(\.bundleId))
        XCTAssertEqual(uniqueIds.count, 1, "Duplicate bundle IDs exist")
        XCTAssertEqual(apps.count, 2)
    }

    func testTotalSizeOverflow() {
        // Ensure UInt64 can handle many large apps without overflow
        let apps = (0..<100).map {
            FfiInstalledApp(name: "App\($0)", bundleId: "com.\($0)", path: "/\($0)", version: "", size: 10_000_000_000, isAppStore: false)
        }
        let total = apps.reduce(UInt64(0)) { $0 + $1.size }
        XCTAssertEqual(total, 1_000_000_000_000) // 1 TB total
    }

    func testFilterAndSortCombined() {
        let apps = [
            FfiInstalledApp(name: "Xcode", bundleId: "com.apple.xcode", path: "/a", version: "", size: 10_000_000_000, isAppStore: false),
            FfiInstalledApp(name: "Xterm", bundleId: "com.xterm", path: "/b", version: "", size: 5_000_000, isAppStore: false),
            FfiInstalledApp(name: "Slack", bundleId: "com.slack", path: "/c", version: "", size: 300_000_000, isAppStore: false),
        ]
        let query = "x"
        let filtered = apps.filter {
            $0.name.lowercased().contains(query) ||
            $0.bundleId.lowercased().contains(query)
        }
        let sorted = filtered.sorted { $0.size > $1.size }
        XCTAssertEqual(sorted.count, 2)
        XCTAssertEqual(sorted.first?.name, "Xcode")
        XCTAssertEqual(sorted.last?.name, "Xterm")
    }

    func testMaxUInt64Size() {
        let app = FfiInstalledApp(name: "Max", bundleId: "com.max", path: "/max", version: "", size: UInt64.max, isAppStore: false)
        XCTAssertEqual(app.size, UInt64.max)
    }

    func testPluralSuffixLogic() {
        // 1 item → no suffix, other → "s"
        XCTAssertEqual(1 == 1 ? "" : "s", "")
        XCTAssertEqual(2 == 1 ? "" : "s", "s")
        XCTAssertEqual(0 == 1 ? "" : "s", "s")
    }

    func testAppRemovalFromList() {
        var apps = [
            FfiInstalledApp(name: "Keep", bundleId: "com.keep", path: "/k", version: "", size: 100, isAppStore: false),
            FfiInstalledApp(name: "Remove", bundleId: "com.remove", path: "/r", version: "", size: 200, isAppStore: false),
        ]
        apps.removeAll { $0.bundleId == "com.remove" }
        XCTAssertEqual(apps.count, 1)
        XCTAssertEqual(apps.first?.name, "Keep")
    }
}

// MARK: - Uninstaller View Rendering Tests

final class UninstallerViewRenderingTests: XCTestCase {

    func testUninstallerViewCreation() {
        let view = UninstallerView()
        XCTAssertNotNil(view)
    }

    func testUninstallerViewInNavigationStack() {
        let view = NavigationStack {
            UninstallerView()
        }
        XCTAssertNotNil(view)
    }

    func testAppRowCreation() {
        let app = FfiInstalledApp(name: "Test", bundleId: "com.test", path: "/test.app", version: "1.0", size: 100, isAppStore: false)
        let row = AppRow(app: app, isUninstalling: false, onUninstall: {})
        XCTAssertNotNil(row)
    }

    func testAppRowWhileUninstalling() {
        let app = FfiInstalledApp(name: "Test", bundleId: "com.test", path: "/test.app", version: "", size: 0, isAppStore: false)
        let row = AppRow(app: app, isUninstalling: true, onUninstall: {})
        XCTAssertNotNil(row)
    }

    func testUninstallerViewBodyType() {
        let view = UninstallerView()
        let body = view.body
        XCTAssertNotNil(body)
    }
}

// MARK: - Uninstaller Confirm Dialog Tests

final class UninstallerConfirmDialogTests: XCTestCase {

    func testConfirmDialogTitleFormat() {
        let appName = "Slack"
        let title = "Uninstall \(appName)?"
        XCTAssertEqual(title, "Uninstall Slack?")
    }

    func testConfirmDialogMessageFormat() {
        let app = FfiInstalledApp(name: "Slack", bundleId: "com.slack", path: "/Applications/Slack.app", version: "4.0", size: 300_000_000, isAppStore: false)
        let message = "\"\(app.name)\" (\(app.size.formattedBytes)) will be moved to Trash. This action can be undone from Trash."
        XCTAssertTrue(message.contains("Slack"))
        XCTAssertTrue(message.contains("Trash"))
        XCTAssertTrue(message.contains("undone"))
    }

    func testUninstallOptionsAvailable() {
        // Two destructive options: "Uninstall and Remove Leftovers" and "Uninstall App Only"
        let options = ["Uninstall and Remove Leftovers", "Uninstall App Only", "Cancel"]
        XCTAssertEqual(options.count, 3)
        XCTAssertTrue(options.contains("Cancel"))
    }

    func testConfirmDialogWithSpecialCharacterAppName() {
        let appName = "App (2023) [Pro]"
        let title = "Uninstall \(appName)?"
        XCTAssertEqual(title, "Uninstall App (2023) [Pro]?")
    }
}

// MARK: - Uninstaller Context Menu Tests

final class UninstallerContextMenuTests: XCTestCase {

    func testContextMenuCopyBundleId() {
        let bundleId = "com.apple.dt.Xcode"
        XCTAssertFalse(bundleId.isEmpty)
        XCTAssertTrue(bundleId.contains("."))
    }

    func testContextMenuRevealInFinderPath() {
        let path = "/Applications/Xcode.app"
        XCTAssertTrue(path.hasPrefix("/"))
        XCTAssertTrue(path.hasSuffix(".app"))
    }

    func testContextMenuUninstallLabel() {
        let appName = "TestApp"
        let label = "Uninstall \(appName)"
        XCTAssertEqual(label, "Uninstall TestApp")
    }
}
