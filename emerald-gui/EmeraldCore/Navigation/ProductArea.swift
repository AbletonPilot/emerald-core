import SwiftUI

/// Stable, user-goal navigation for the App Store product.
///
/// Each area is the workspace that keeps its tools mounted; the sidebar lists the tools
/// themselves under `SidebarToolGroup`.
enum ProductArea: String, CaseIterable, Identifiable, Sendable {
    case overview
    case cleanup
    case protection
    case performance
    case applications
    case files

    var id: String { rawValue }

    var title: String {
        switch self {
        case .overview:
            return String(localized: "overview.title")
        case .cleanup:
            return String(localized: "sidebar.group.cleanup")
        case .protection:
            return String(localized: "sidebar.group.protection")
        case .performance:
            return String(localized: "performance.title")
        case .applications:
            return String(localized: "sidebar.group.applications")
        case .files:
            return String(localized: "sidebar.group.files")
        }
    }

    var icon: String {
        switch self {
        case .overview: return "chart.pie.fill"
        case .cleanup: return "sparkles.rectangle.stack"
        case .protection: return "shield.checkered"
        case .performance: return "gauge.with.dots.needle.67percent"
        case .applications: return "square.grid.2x2"
        case .files: return "folder"
        }
    }

    var tint: Color {
        switch self {
        case .overview: return Theme.emerald
        case .cleanup: return Theme.cleanup
        case .protection: return Theme.protection
        case .performance: return Theme.speed
        case .applications: return Theme.applications
        case .files: return Theme.files
        }
    }

    /// The area's tile colour, from the one tile palette.
    var tileColor: Color {
        switch self {
        case .overview: return Theme.Tile.emerald
        case .cleanup: return Theme.Tile.cleanup
        case .protection: return Theme.Tile.protection
        case .performance: return Theme.Tile.performance
        case .applications: return Theme.Tile.applications
        case .files: return Theme.Tile.files
        }
    }

    var accessibilityIdentifier: String {
        "sidebar.area.\(rawValue)"
    }

    /// Actual workspace views compiled into the App Store target. Capability
    /// and release readiness are deliberately applied by `visibleTools`.
    var implementedTools: [SidebarSection] {
        switch self {
        case .overview:
            return [.overview]
        case .cleanup:
            return [
                .systemJunk, .devJunk, .aiWorkspace, .mailAttachments, .installers, .screenshots, .brokenPreferences, .trashBins,
            ]
        case .protection:
            return [.malwareRemoval, .projectSecurity]
        case .performance:
            // CPU/RAM/swap observation, heavy consumers, and the macOS login
            // item handoff live in one Performance workspace. Legacy Battery
            // and nettop-backed monitor screens remain compiled but are not
            // reachable from the App Store product navigation.
            return [.startupItems]
        case .applications:
            // Inventory, removal planning, and official update handoff share a
            // single Applications workspace. A second outer tool selector
            // duplicated the workspace's own navigation.
            return [.uninstaller]
        case .files:
            return [
                .spaceLens, .largeOldFiles, .duplicates, .similarImages,
                .downloadsCleanup,
            ]
        }
    }

    func visibleTools(
        in capabilities: DistributionCapabilities,
        mode: ProductBuildMode
    ) -> [SidebarSection] {
        implementedTools.filter { $0.isVisible(in: capabilities, mode: mode) }
    }

    func defaultTool(
        in capabilities: DistributionCapabilities,
        mode: ProductBuildMode
    ) -> SidebarSection? {
        visibleTools(in: capabilities, mode: mode).first
    }

    static func visibleAreas(
        in capabilities: DistributionCapabilities,
        mode: ProductBuildMode
    ) -> [ProductArea] {
        allCases.filter { !$0.visibleTools(in: capabilities, mode: mode).isEmpty }
    }

    static func containing(_ tool: SidebarSection) -> ProductArea? {
        allCases.first { $0.implementedTools.contains(tool) }
    }

    static func slideDelta(from old: ProductArea, to new: ProductArea) -> CGFloat {
        guard let oldIndex = allCases.firstIndex(of: old),
              let newIndex = allCases.firstIndex(of: new),
              oldIndex != newIndex else {
            return 28
        }
        return newIndex > oldIndex ? 28 : -28
    }
}

/// Purge's sidebar groups: the tools listed under what may be done with what they find. The
/// areas stay as the workspaces behind them; only the sidebar is grouped this way.
enum SidebarToolGroup: String, CaseIterable, Identifiable {
    case clean, review, protect, tools

    var id: String { rawValue }

    var title: String { String(localized: String.LocalizationValue("sidebar.section." + rawValue)) }

    func tools(in capabilities: DistributionCapabilities, mode: ProductBuildMode) -> [SidebarSection] {
        func visible(_ area: ProductArea) -> [SidebarSection] { area.visibleTools(in: capabilities, mode: mode) }
        switch self {
        case .clean: return visible(.cleanup)
        case .review: return visible(.files).filter { $0 != .spaceLens } + visible(.applications)
        case .protect: return visible(.protection)
        case .tools: return visible(.files).filter { $0 == .spaceLens } + visible(.performance)
        }
    }

    /// Every sidebar row in order: the Overview, then each group's tools.
    static func rows(in capabilities: DistributionCapabilities, mode: ProductBuildMode) -> [SidebarSection] {
        ProductArea.overview.visibleTools(in: capabilities, mode: mode)
            + allCases.flatMap { $0.tools(in: capabilities, mode: mode) }
    }

    /// ⌘1 … ⌘9 open the first nine rows; the rows after them have no key.
    static func shortcutNumber(of tool: SidebarSection, in capabilities: DistributionCapabilities,
                               mode: ProductBuildMode) -> Int? {
        rows(in: capabilities, mode: mode).firstIndex(of: tool).flatMap { $0 < 9 ? $0 + 1 : nil }
    }
}
