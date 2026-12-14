import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-14 — fourteenth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the B3-15 banner.
// They share a coherent topic — the Startup Items feature surface:
//   - StartupItemsView VM FlowState transitions,
//   - StartupItem data model,
//   - Type filter (LaunchAgent / LaunchDaemon / LoginItem),
//   - Type sort priority,
//   - Sidebar sub-section + per-row rendering,
//   - Sort logic + filter logic,
//   - Sidebar routing, theme tokens, a11y, edge cases.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - B3-15: Startup Items Tests

// ─────────────────────────────────────────────
// 1. StartupItemsView Flow State Tests
// ─────────────────────────────────────────────

final class StartupItemsFlowStateTests: XCTestCase {

    func testFlowStateIdleEquality() {
        let a: StartupItemsView.FlowState = .idle
        let b: StartupItemsView.FlowState = .idle
        XCTAssertEqual(a, b)
    }

    func testFlowStateLoadingEquality() {
        let a: StartupItemsView.FlowState = .loading
        let b: StartupItemsView.FlowState = .loading
        XCTAssertEqual(a, b)
    }

    func testFlowStateLoadedEquality() {
        let a: StartupItemsView.FlowState = .loaded
        let b: StartupItemsView.FlowState = .loaded
        XCTAssertEqual(a, b)
    }

    func testFlowStateErrorEquality() {
        let a: StartupItemsView.FlowState = .error
        let b: StartupItemsView.FlowState = .error
        XCTAssertEqual(a, b)
    }

    func testFlowStateInequality() {
        XCTAssertNotEqual(StartupItemsView.FlowState.idle, .loading)
        XCTAssertNotEqual(StartupItemsView.FlowState.loading, .loaded)
        XCTAssertNotEqual(StartupItemsView.FlowState.loaded, .error)
        XCTAssertNotEqual(StartupItemsView.FlowState.error, .idle)
    }

    func testAllFourFlowStatesAreDefined() {
        let states: [StartupItemsView.FlowState] = [.idle, .loading, .loaded, .error]
        XCTAssertEqual(states.count, 4)
    }
}

// ─────────────────────────────────────────────
// 2. FfiStartupItem Model Tests
// ─────────────────────────────────────────────

final class StartupItemModelTests: XCTestCase {

    func testFfiStartupItemConstruction() {
        let item = FfiStartupItem(
            name: "com.test.agent",
            path: "/Library/LaunchAgents/com.test.agent.plist",
            itemType: "LaunchAgent",
            enabled: true
        )
        XCTAssertEqual(item.name, "com.test.agent")
        XCTAssertEqual(item.path, "/Library/LaunchAgents/com.test.agent.plist")
        XCTAssertEqual(item.itemType, "LaunchAgent")
        XCTAssertTrue(item.enabled)
    }

    func testFfiStartupItemLoginItem() {
        let item = FfiStartupItem(
            name: "Docker Desktop",
            path: "",
            itemType: "LoginItem",
            enabled: true
        )
        XCTAssertEqual(item.itemType, "LoginItem")
        XCTAssertTrue(item.path.isEmpty)
    }

    func testFfiStartupItemLaunchDaemon() {
        let item = FfiStartupItem(
            name: "com.adobe.fpsaud",
            path: "/Library/LaunchDaemons/com.adobe.fpsaud.plist",
            itemType: "LaunchDaemon",
            enabled: false
        )
        XCTAssertEqual(item.itemType, "LaunchDaemon")
        XCTAssertFalse(item.enabled)
    }

    func testFfiStartupItemDisabled() {
        let item = FfiStartupItem(
            name: "com.disabled.agent",
            path: "/Library/LaunchAgents/com.disabled.agent.plist",
            itemType: "LaunchAgent",
            enabled: false
        )
        XCTAssertFalse(item.enabled)
    }

    func testFfiStartupItemEmptyPathLoginItem() {
        let item = FfiStartupItem(
            name: "Spotify",
            path: "",
            itemType: "LoginItem",
            enabled: true
        )
        XCTAssertTrue(item.path.isEmpty)
        XCTAssertEqual(item.name, "Spotify")
    }

    func testFfiStartupItemToggleNewValue() {
        let original = FfiStartupItem(
            name: "com.test.agent",
            path: "/path/to/plist",
            itemType: "LaunchAgent",
            enabled: true
        )
        let toggled = FfiStartupItem(
            name: original.name,
            path: original.path,
            itemType: original.itemType,
            enabled: !original.enabled
        )
        XCTAssertEqual(toggled.name, original.name)
        XCTAssertEqual(toggled.path, original.path)
        XCTAssertFalse(toggled.enabled)
    }

    func testFfiStartupItemAllTypeStrings() {
        let types = ["LoginItem", "LaunchAgent", "LaunchDaemon"]
        for t in types {
            let item = FfiStartupItem(name: "test", path: "/test", itemType: t, enabled: true)
            XCTAssertEqual(item.itemType, t)
        }
    }
}

// ─────────────────────────────────────────────
// 3. Item Type Filter Tests
// ─────────────────────────────────────────────

final class StartupItemTypeFilterTests: XCTestCase {

    func testAllCasesCount() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.allCases.count, 4)
    }

    func testAllFilterLabel() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.all.label, "All")
    }

    func testLaunchAgentFilterLabel() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.launchAgent.label, "Launch Agents")
    }

    func testLaunchDaemonFilterLabel() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.launchDaemon.label, "Launch Daemons")
    }

    func testLoginItemFilterLabel() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.loginItem.label, "Login Items")
    }

    func testAllFilterHasNoIcon() {
        XCTAssertNil(StartupItemsView.ItemTypeFilter.all.icon)
    }

    func testLaunchAgentFilterHasIcon() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.launchAgent.icon, "gearshape.fill")
    }

    func testLaunchDaemonFilterHasIcon() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.launchDaemon.icon, "shield.fill")
    }

    func testLoginItemFilterHasIcon() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.loginItem.icon, "person.fill")
    }

    func testAllFilterFfiItemTypeIsNil() {
        XCTAssertNil(StartupItemsView.ItemTypeFilter.all.ffiItemType)
    }

    func testLaunchAgentFfiItemType() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.launchAgent.ffiItemType, "LaunchAgent")
    }

    func testLaunchDaemonFfiItemType() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.launchDaemon.ffiItemType, "LaunchDaemon")
    }

    func testLoginItemFfiItemType() {
        XCTAssertEqual(StartupItemsView.ItemTypeFilter.loginItem.ffiItemType, "LoginItem")
    }

    func testFilterIdentifiersAreUnique() {
        let ids = StartupItemsView.ItemTypeFilter.allCases.map(\.id)
        XCTAssertEqual(Set(ids).count, ids.count, "Filter IDs must be unique")
    }

    func testAllFilterColorIsSpeed() {
        XCTAssertEqual(
            StartupItemsView.ItemTypeFilter.all.color.description,
            Theme.speed.description
        )
    }

    func testLaunchAgentFilterColorIsInfo() {
        XCTAssertEqual(
            StartupItemsView.ItemTypeFilter.launchAgent.color.description,
            Theme.info.description
        )
    }

    func testLaunchDaemonFilterColorIsWarning() {
        XCTAssertEqual(
            StartupItemsView.ItemTypeFilter.launchDaemon.color.description,
            Theme.warning.description
        )
    }

    func testLoginItemFilterColorIsEmerald() {
        XCTAssertEqual(
            StartupItemsView.ItemTypeFilter.loginItem.color.description,
            Theme.emerald.description
        )
    }
}

// ─────────────────────────────────────────────
// 4. Type Sort Priority Tests
// ─────────────────────────────────────────────

final class StartupTypeSortPriorityTests: XCTestCase {

    func testLoginItemHasHighestPriority() {
        XCTAssertEqual(StartupItemsView.typeSortPriority("LoginItem"), 0)
    }

    func testLaunchAgentHasMediumPriority() {
        XCTAssertEqual(StartupItemsView.typeSortPriority("LaunchAgent"), 1)
    }

    func testLaunchDaemonHasLowestKnownPriority() {
        XCTAssertEqual(StartupItemsView.typeSortPriority("LaunchDaemon"), 2)
    }

    func testUnknownTypeHasFallbackPriority() {
        XCTAssertEqual(StartupItemsView.typeSortPriority("UnknownType"), 3)
    }

    func testPriorityOrderIsAscending() {
        let login = StartupItemsView.typeSortPriority("LoginItem")
        let agent = StartupItemsView.typeSortPriority("LaunchAgent")
        let daemon = StartupItemsView.typeSortPriority("LaunchDaemon")
        XCTAssertTrue(login < agent)
        XCTAssertTrue(agent < daemon)
    }

    func testEmptyStringTypeGetsFallback() {
        XCTAssertEqual(StartupItemsView.typeSortPriority(""), 3)
    }

    func testCaseSensitivity() {
        // Types are case-sensitive (matching FFI output format)
        XCTAssertEqual(StartupItemsView.typeSortPriority("loginitem"), 3)
        XCTAssertEqual(StartupItemsView.typeSortPriority("LAUNCHAGENT"), 3)
    }
}

// ─────────────────────────────────────────────
// 5. Sidebar Section Integration Tests
// ─────────────────────────────────────────────

final class StartupItemsSidebarTests: XCTestCase {

    func testStartupItemsSidebarSectionExists() {
        let section = SidebarSection.startupItems
        XCTAssertEqual(section.rawValue, "Startup Items")
    }

    func testStartupItemsIcon() {
        XCTAssertEqual(SidebarSection.startupItems.icon, "power")
    }

    func testStartupItemsGroupIsSpeed() {
        XCTAssertEqual(SidebarSection.startupItems.group, .speed)
    }

    func testSpeedGroupContainsStartupItems() {
        let speedItems = SidebarGroup.speed.items
        XCTAssertTrue(speedItems.contains(.startupItems))
    }

    func testSpeedGroupHasFourItems() {
        let speedItems = SidebarGroup.speed.items
        XCTAssertEqual(speedItems.count, 4, "Speed group: Optimization + Maintenance + Startup Items + Battery Health")
    }

    func testStartupItemsIsAfterMaintenance() {
        let speedItems = SidebarGroup.speed.items
        guard let maintenanceIdx = speedItems.firstIndex(of: .maintenance),
              let startupIdx = speedItems.firstIndex(of: .startupItems) else {
            XCTFail("Both maintenance and startupItems must exist in speed group")
            return
        }
        XCTAssertTrue(startupIdx > maintenanceIdx, "Startup Items should appear after Maintenance")
    }

    func testStartupItemsIdentifier() {
        XCTAssertEqual(SidebarSection.startupItems.id, "Startup Items")
    }

    func testAllSidebarSectionsCountIs35() {
        XCTAssertEqual(SidebarSection.allCases.count, 35, "App Store sidebar taxonomy must stay explicit")
    }

    func testSidebarSectionIdsAreUnique() {
        let ids = SidebarSection.allCases.map(\.id)
        XCTAssertEqual(Set(ids).count, ids.count, "All sidebar section IDs must be unique")
    }
}

// ─────────────────────────────────────────────
// 6. StartupItemRow View Construction Tests
// ─────────────────────────────────────────────

final class StartupItemRowTests: XCTestCase {

    func testRowConstructionWithLaunchAgent() {
        let item = FfiStartupItem(
            name: "com.test.agent",
            path: "/Library/LaunchAgents/com.test.agent.plist",
            itemType: "LaunchAgent",
            enabled: true
        )
        let row = StartupItemRow(item: item)
        XCTAssertEqual(row.item.name, "com.test.agent")
        XCTAssertTrue(row.item.enabled)
    }

    func testRowWithEmptyPathLoginItem() {
        let item = FfiStartupItem(
            name: "Docker",
            path: "",
            itemType: "LoginItem",
            enabled: true
        )
        let row = StartupItemRow(item: item)
        XCTAssertTrue(row.item.path.isEmpty)
    }

    func testRowWithLaunchDaemon() {
        let item = FfiStartupItem(
            name: "com.adobe.fpsaud",
            path: "/Library/LaunchDaemons/com.adobe.fpsaud.plist",
            itemType: "LaunchDaemon",
            enabled: false
        )
        let row = StartupItemRow(item: item)
        XCTAssertEqual(row.item.itemType, "LaunchDaemon")
        XCTAssertFalse(row.item.enabled)
    }
}

// ─────────────────────────────────────────────
// 7. Sorting Logic Tests
// ─────────────────────────────────────────────

final class StartupItemSortingTests: XCTestCase {

    private func sortItems(_ items: [FfiStartupItem]) -> [FfiStartupItem] {
        items.sorted { lhs, rhs in
            if lhs.enabled != rhs.enabled {
                return lhs.enabled && !rhs.enabled
            }
            let lhsPriority = StartupItemsView.typeSortPriority(lhs.itemType)
            let rhsPriority = StartupItemsView.typeSortPriority(rhs.itemType)
            if lhsPriority != rhsPriority {
                return lhsPriority < rhsPriority
            }
            return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
        }
    }

    func testEnabledItemsBeforeDisabled() {
        let items = [
            FfiStartupItem(name: "a", path: "/a", itemType: "LaunchAgent", enabled: false),
            FfiStartupItem(name: "b", path: "/b", itemType: "LaunchAgent", enabled: true),
        ]
        let sorted = sortItems(items)
        XCTAssertTrue(sorted[0].enabled)
        XCTAssertFalse(sorted[1].enabled)
    }

    func testLoginItemsBeforeAgents() {
        let items = [
            FfiStartupItem(name: "a", path: "/a", itemType: "LaunchAgent", enabled: true),
            FfiStartupItem(name: "b", path: "", itemType: "LoginItem", enabled: true),
        ]
        let sorted = sortItems(items)
        XCTAssertEqual(sorted[0].itemType, "LoginItem")
        XCTAssertEqual(sorted[1].itemType, "LaunchAgent")
    }

    func testAgentsBeforeDaemons() {
        let items = [
            FfiStartupItem(name: "a", path: "/a", itemType: "LaunchDaemon", enabled: true),
            FfiStartupItem(name: "b", path: "/b", itemType: "LaunchAgent", enabled: true),
        ]
        let sorted = sortItems(items)
        XCTAssertEqual(sorted[0].itemType, "LaunchAgent")
        XCTAssertEqual(sorted[1].itemType, "LaunchDaemon")
    }

    func testAlphabeticalWithinSameTypeAndStatus() {
        let items = [
            FfiStartupItem(name: "zebra", path: "/z", itemType: "LaunchAgent", enabled: true),
            FfiStartupItem(name: "alpha", path: "/a", itemType: "LaunchAgent", enabled: true),
        ]
        let sorted = sortItems(items)
        XCTAssertEqual(sorted[0].name, "alpha")
        XCTAssertEqual(sorted[1].name, "zebra")
    }

    func testCaseInsensitiveAlphabetical() {
        let items = [
            FfiStartupItem(name: "Zebra", path: "/z", itemType: "LaunchAgent", enabled: true),
            FfiStartupItem(name: "alpha", path: "/a", itemType: "LaunchAgent", enabled: true),
        ]
        let sorted = sortItems(items)
        XCTAssertEqual(sorted[0].name, "alpha")
        XCTAssertEqual(sorted[1].name, "Zebra")
    }

    func testCombinedSortingOrder() {
        let items = [
            FfiStartupItem(name: "daemon-disabled", path: "/d1", itemType: "LaunchDaemon", enabled: false),
            FfiStartupItem(name: "agent-enabled", path: "/a1", itemType: "LaunchAgent", enabled: true),
            FfiStartupItem(name: "login-enabled", path: "", itemType: "LoginItem", enabled: true),
            FfiStartupItem(name: "agent-disabled", path: "/a2", itemType: "LaunchAgent", enabled: false),
        ]
        let sorted = sortItems(items)
        // 1. login-enabled (enabled, priority 0)
        // 2. agent-enabled (enabled, priority 1)
        // 3. agent-disabled (disabled, priority 1)
        // 4. daemon-disabled (disabled, priority 2)
        XCTAssertEqual(sorted[0].name, "login-enabled")
        XCTAssertEqual(sorted[1].name, "agent-enabled")
        XCTAssertEqual(sorted[2].name, "agent-disabled")
        XCTAssertEqual(sorted[3].name, "daemon-disabled")
    }

    func testEmptyArraySorts() {
        let sorted = sortItems([])
        XCTAssertTrue(sorted.isEmpty)
    }

    func testSingleItemSorts() {
        let items = [FfiStartupItem(name: "only", path: "/only", itemType: "LaunchAgent", enabled: true)]
        let sorted = sortItems(items)
        XCTAssertEqual(sorted.count, 1)
        XCTAssertEqual(sorted[0].name, "only")
    }
}

// ─────────────────────────────────────────────
// 8. Filter Logic Tests
// ─────────────────────────────────────────────

final class StartupItemFilterLogicTests: XCTestCase {

    private let sampleItems: [FfiStartupItem] = [
        FfiStartupItem(name: "com.apple.agent1", path: "/Library/LaunchAgents/com.apple.agent1.plist", itemType: "LaunchAgent", enabled: true),
        FfiStartupItem(name: "com.apple.agent2", path: "/Library/LaunchAgents/com.apple.agent2.plist", itemType: "LaunchAgent", enabled: false),
        FfiStartupItem(name: "com.apple.daemon1", path: "/Library/LaunchDaemons/com.apple.daemon1.plist", itemType: "LaunchDaemon", enabled: true),
        FfiStartupItem(name: "Docker Desktop", path: "", itemType: "LoginItem", enabled: true),
        FfiStartupItem(name: "Spotify", path: "", itemType: "LoginItem", enabled: false),
    ]

    private func applyFilter(_ filter: StartupItemsView.ItemTypeFilter, search: String = "", items: [FfiStartupItem]? = nil) -> [FfiStartupItem] {
        var result = items ?? sampleItems

        if let ffiType = filter.ffiItemType {
            result = result.filter { $0.itemType == ffiType }
        }

        if !search.isEmpty {
            let query = search.lowercased()
            result = result.filter {
                $0.name.lowercased().contains(query) ||
                $0.path.lowercased().contains(query)
            }
        }

        return result
    }

    func testAllFilterReturnsAll() {
        let filtered = applyFilter(.all)
        XCTAssertEqual(filtered.count, 5)
    }

    func testLaunchAgentFilter() {
        let filtered = applyFilter(.launchAgent)
        XCTAssertEqual(filtered.count, 2)
        XCTAssertTrue(filtered.allSatisfy { $0.itemType == "LaunchAgent" })
    }

    func testLaunchDaemonFilter() {
        let filtered = applyFilter(.launchDaemon)
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered[0].name, "com.apple.daemon1")
    }

    func testLoginItemFilter() {
        let filtered = applyFilter(.loginItem)
        XCTAssertEqual(filtered.count, 2)
        XCTAssertTrue(filtered.allSatisfy { $0.itemType == "LoginItem" })
    }

    func testSearchByName() {
        let filtered = applyFilter(.all, search: "Docker")
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered[0].name, "Docker Desktop")
    }

    func testSearchByPath() {
        let filtered = applyFilter(.all, search: "LaunchDaemons")
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered[0].itemType, "LaunchDaemon")
    }

    func testSearchCaseInsensitive() {
        let filtered = applyFilter(.all, search: "docker")
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered[0].name, "Docker Desktop")
    }

    func testSearchWithFilterCombined() {
        let filtered = applyFilter(.launchAgent, search: "agent1")
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered[0].name, "com.apple.agent1")
    }

    func testSearchNoResults() {
        let filtered = applyFilter(.all, search: "nonexistent")
        XCTAssertTrue(filtered.isEmpty)
    }

    func testEmptySearchReturnsAll() {
        let filtered = applyFilter(.all, search: "")
        XCTAssertEqual(filtered.count, 5)
    }

    func testFilterWithNoMatchingType() {
        let items = [
            FfiStartupItem(name: "agent", path: "/a", itemType: "LaunchAgent", enabled: true),
        ]
        let filtered = applyFilter(.loginItem, items: items)
        XCTAssertTrue(filtered.isEmpty)
    }
}

// ─────────────────────────────────────────────
// 9. Navigation Routing Tests
// ─────────────────────────────────────────────

@MainActor
final class StartupItemsRoutingTests: XCTestCase {

    func testContentViewHasStartupItemsCase() {
        let appState = AppState(productBuildMode: .development)
        appState.selectProductArea(.performance)
        appState.selectTool(.startupItems)
        XCTAssertEqual(appState.selectedSection, .startupItems)
    }

    func testStartupItemsIsNavigable() {
        let allSections = SidebarSection.allCases
        XCTAssertTrue(allSections.contains(.startupItems))
    }

    func testSpeedGroupItemOrder() {
        let speedItems = SidebarGroup.speed.items
        XCTAssertEqual(speedItems[0], .optimization)
        XCTAssertEqual(speedItems[1], .maintenance)
        XCTAssertEqual(speedItems[2], .startupItems)
    }

    func testNavigationFromDefaultOverviewToReadOnlyStartupItems() {
        let appState = AppState(productBuildMode: .development)
        XCTAssertEqual(appState.selectedSection, .overview)

        appState.selectProductArea(.performance)
        appState.selectTool(.startupItems)
        XCTAssertEqual(appState.selectedSection.group, .speed)
    }

    func testAllSpeedGroupShareSameGroup() {
        let speedItems = SidebarGroup.speed.items
        for item in speedItems {
            XCTAssertEqual(item.group, .speed, "\(item.rawValue) should be in speed group")
        }
    }
}

// ─────────────────────────────────────────────
// 10. Theme Integration Tests
// ─────────────────────────────────────────────

final class StartupItemsThemeTests: XCTestCase {

    func testSpeedColorUsedForHeader() {
        let speedColor = Theme.speed
        XCTAssertNotNil(speedColor)
    }

    func testFilterColorsExist() {
        for filter in StartupItemsView.ItemTypeFilter.allCases {
            XCTAssertNotNil(filter.color, "Filter \(filter.rawValue) must have a color")
        }
    }

    func testTypeColorsMatchFilters() {
        // LaunchAgent filter and type icon should use same color (info)
        XCTAssertEqual(
            StartupItemsView.ItemTypeFilter.launchAgent.color.description,
            Theme.info.description
        )
    }

    func testSuccessColorForEnabledIndicator() {
        XCTAssertNotNil(Theme.success, "Success color needed for enabled status indicator")
    }

    func testDangerColorForErrors() {
        XCTAssertNotNil(Theme.danger, "Danger color needed for error state")
    }

    func testSurfaceSecondaryForRowBackground() {
        XCTAssertNotNil(Theme.surfaceSecondary, "Surface secondary needed for row backgrounds")
    }

    func testWarningColorForDaemonBadge() {
        XCTAssertNotNil(Theme.warning, "Warning color needed for daemon admin badge")
    }
}

// ─────────────────────────────────────────────
// 11. Accessibility Tests
// ─────────────────────────────────────────────

final class StartupItemsAccessibilityTests: XCTestCase {

    func testStatPillAccessibilityLabel() {
        // Stat pills should combine icon + value + label for VoiceOver
        let label = "Enabled: 5"
        XCTAssertFalse(label.isEmpty, "Stat pill accessibility labels must not be empty")
    }

    func testEnabledItemAccessibilityLabel() {
        let item = FfiStartupItem(
            name: "com.test.agent",
            path: "/path",
            itemType: "LaunchAgent",
            enabled: true
        )
        let label = "\(item.name), Agent, enabled"
        XCTAssertTrue(label.contains("enabled"))
        XCTAssertTrue(label.contains("Agent"))
    }

    func testDisabledItemAccessibilityLabel() {
        let item = FfiStartupItem(
            name: "com.test.agent",
            path: "/path",
            itemType: "LaunchAgent",
            enabled: false
        )
        let label = "\(item.name), Agent, disabled"
        XCTAssertTrue(label.contains("disabled"))
    }

    func testLoginItemTypeLabelForAccessibility() {
        let typeLabel: String
        switch "LoginItem" {
        case "LoginItem": typeLabel = "Login Item"
        case "LaunchAgent": typeLabel = "Agent"
        case "LaunchDaemon": typeLabel = "Daemon"
        default: typeLabel = "Unknown"
        }
        XCTAssertEqual(typeLabel, "Login Item")
    }

    func testDaemonTypeLabelForAccessibility() {
        let typeLabel: String
        switch "LaunchDaemon" {
        case "LoginItem": typeLabel = "Login Item"
        case "LaunchAgent": typeLabel = "Agent"
        case "LaunchDaemon": typeLabel = "Daemon"
        default: typeLabel = "Unknown"
        }
        XCTAssertEqual(typeLabel, "Daemon")
    }
}

// ─────────────────────────────────────────────
// 12. Edge Case Tests
// ─────────────────────────────────────────────

final class StartupItemsEdgeCaseTests: XCTestCase {

    func testVeryLongItemName() {
        let longName = String(repeating: "a", count: 500)
        let item = FfiStartupItem(name: longName, path: "/test", itemType: "LaunchAgent", enabled: true)
        XCTAssertEqual(item.name.count, 500)
    }

    func testSpecialCharactersInName() {
        let item = FfiStartupItem(
            name: "com.test.agent (v2.0) [beta]",
            path: "/test",
            itemType: "LaunchAgent",
            enabled: true
        )
        XCTAssertTrue(item.name.contains("("))
        XCTAssertTrue(item.name.contains("["))
    }

    func testUnicodeInName() {
        let item = FfiStartupItem(
            name: "日本語テスト.agent",
            path: "/test",
            itemType: "LaunchAgent",
            enabled: true
        )
        XCTAssertEqual(item.name, "日本語テスト.agent")
    }

    func testPathWithSpaces() {
        let item = FfiStartupItem(
            name: "test",
            path: "/Library/Launch Agents/com.test agent.plist",
            itemType: "LaunchAgent",
            enabled: true
        )
        XCTAssertTrue(item.path.contains(" "))
    }

    func testEmptyItemList() {
        let items: [FfiStartupItem] = []
        XCTAssertTrue(items.isEmpty)
        XCTAssertEqual(items.filter(\.enabled).count, 0)
    }

    func testAllItemsEnabled() {
        let items = [
            FfiStartupItem(name: "a", path: "/a", itemType: "LaunchAgent", enabled: true),
            FfiStartupItem(name: "b", path: "/b", itemType: "LaunchAgent", enabled: true),
        ]
        XCTAssertTrue(items.allSatisfy(\.enabled))
    }

    func testAllItemsDisabled() {
        let items = [
            FfiStartupItem(name: "a", path: "/a", itemType: "LaunchAgent", enabled: false),
            FfiStartupItem(name: "b", path: "/b", itemType: "LaunchAgent", enabled: false),
        ]
        XCTAssertTrue(items.allSatisfy { !$0.enabled })
    }

    func testMixedTypesInSameList() {
        let items = [
            FfiStartupItem(name: "agent", path: "/a", itemType: "LaunchAgent", enabled: true),
            FfiStartupItem(name: "daemon", path: "/d", itemType: "LaunchDaemon", enabled: true),
            FfiStartupItem(name: "login", path: "", itemType: "LoginItem", enabled: true),
        ]
        let types = Set(items.map(\.itemType))
        XCTAssertEqual(types.count, 3)
    }
}
