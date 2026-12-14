import SwiftUI

/// Navigation destination identifiers matching CleanMyMac v5 sidebar layout.
///
/// Organized into groups: Overview, Cleanup, Protection, Speed, Monitor,
/// Applications, Files.
enum SidebarSection: String, CaseIterable, Identifiable {
    // Dashboard
    case overview = "Overview"
    case tips = "Tips"

    // Cleanup
    case systemJunk = "System Junk"
    case devJunk = "Dev Junk"
    case aiWorkspace = "AI Workspace"
    case mailAttachments = "Mail Attachments"
    case trashBins = "Trash Bins"
    case brokenLoginItems = "Broken Login Items"
    case brokenPreferences = "Broken Preferences"
    case screenshots = "Screenshots"
    case installers = "Installers"
    case universalBinaries = "Universal Binaries"

    // Protection
    case malwareRemoval = "Malware Removal"
    case projectSecurity = "Project Security"
    case realtimeProtection = "Real-time Protection"
    case privacy = "Privacy"
    case privacyTraces = "Privacy Traces"

    // Speed
    case optimization = "Optimization"
    case maintenance = "Maintenance"
    case startupItems = "Startup Items"
    case batteryHealth = "Battery Health"

    // Monitor
    case networkMonitor = "Network Monitor"

    // Activity
    case activityLog = "Activity Log"

    // Applications
    case uninstaller = "Uninstaller"
    case updater = "Updater"
    case extensions = "Extensions"
    case systemExtensions = "System Extensions"

    // Files
    case spaceLens = "Space Lens"
    case largeOldFiles = "Large & Old Files"
    case shredder = "Shredder"
    case cloudCleanup = "Cloud Cleanup"
    case duplicates = "Duplicates"
    case similarImages = "Similar Images"
    case downloadsCleanup = "Downloads Cleanup"
    case iosBackups = "iOS Backups"

    var id: String { rawValue }

    /// Product-facing name. `rawValue` remains the stable route identifier,
    /// so renaming the feature does not invalidate persisted navigation state.
    var productName: String {
        switch self {
        case .spaceLens:
            return String(localized: "storage.title", defaultValue: "Storage")
        default:
            return localizedName
        }
    }

    /// The window title (and what VoiceOver reads for the window) while this tool is shown.
    var windowTitle: String {
        switch self {
        case .systemJunk: return String(localized: "systemJunk.title")
        case .brokenPreferences: return String(localized: "brokenprefs.title")
        case .malwareRemoval: return String(localized: "malware.title")
        case .largeOldFiles: return String(localized: "largeOldFiles.title")
        case .duplicates: return String(localized: "duplicates.title")
        case .similarImages: return String(localized: "similarImages.title")
        case .downloadsCleanup: return String(localized: "downloads.title")
        case .installers: return String(localized: "installers.title")
        case .screenshots: return String(localized: "screenshots.title")
        case .uninstaller, .startupItems:
            // One-tool areas are titled by the area, as the sidebar names them.
            return ProductArea.containing(self)?.title ?? productName
        default: return productName
        }
    }

    /// Localized display name for the sidebar item.
    var localizedName: String {
        switch self {
        case .overview:        return String(localized: "overview.title")
        case .tips:            return String(localized: "sidebar.item.tips")
        case .systemJunk:      return String(localized: "sidebar.item.systemJunk")
        case .devJunk:         return String(localized: "sidebar.item.devJunk")
        case .aiWorkspace:     return String(localized: "sidebar.item.aiWorkspace")
        case .mailAttachments: return String(localized: "sidebar.item.mailAttachments")
        case .trashBins:       return String(localized: "sidebar.item.trashBins")
        case .brokenLoginItems:  return String(localized: "sidebar.item.brokenLoginItems")
        case .brokenPreferences: return String(localized: "sidebar.item.brokenPreferences")
        case .screenshots:       return String(localized: "sidebar.item.screenshots")
        case .installers:        return String(localized: "sidebar.item.installers")
        case .universalBinaries: return String(localized: "sidebar.item.universalBinaries")
        case .malwareRemoval:       return String(localized: "sidebar.item.malwareRemoval")
        case .projectSecurity:      return String(localized: "sidebar.item.projectSecurity")
        case .realtimeProtection:   return String(localized: "sidebar.item.realtimeProtection")
        case .privacy:              return String(localized: "sidebar.item.privacy")
        case .privacyTraces:        return String(localized: "sidebar.item.privacyTraces")
        case .optimization:    return String(localized: "sidebar.item.optimization")
        case .maintenance:     return String(localized: "sidebar.item.maintenance")
        case .startupItems:    return String(localized: "sidebar.item.startupItems")
        case .batteryHealth:   return String(localized: "sidebar.item.batteryHealth")
        case .networkMonitor:  return String(localized: "sidebar.item.networkMonitor")
        case .activityLog:     return String(localized: "sidebar.item.activityLog")
        case .uninstaller:     return String(localized: "sidebar.item.uninstaller")
        case .updater:         return String(localized: "sidebar.item.updater")
        case .extensions:      return String(localized: "sidebar.item.extensions")
        case .systemExtensions: return String(localized: "sidebar.item.systemExtensions")
        case .spaceLens:       return productName
        case .largeOldFiles:   return String(localized: "sidebar.item.largeOldFiles")
        case .shredder:        return String(localized: "sidebar.item.shredder")
        case .cloudCleanup:    return String(localized: "sidebar.item.cloudCleanup")
        case .duplicates:         return String(localized: "sidebar.item.duplicates")
        case .similarImages:      return String(localized: "sidebar.item.similarImages")
        case .downloadsCleanup:   return String(localized: "sidebar.item.downloadsCleanup")
        case .iosBackups:         return String(localized: "sidebar.item.iosBackups")
        }
    }

    var icon: String {
        switch self {
        case .overview:         return "chart.pie.fill"
        case .tips:             return "lightbulb.fill"
        case .systemJunk:       return "trash.circle"
        case .devJunk:          return "hammer.fill"
        case .aiWorkspace:      return "bubble.left.and.text.bubble.right"
        case .mailAttachments:  return "envelope.badge.fill"
        case .trashBins:        return "trash.fill"
        case .brokenLoginItems:  return "person.crop.circle.badge.exclamationmark"
        case .brokenPreferences: return "gearshape.fill"
        case .screenshots:       return "camera.viewfinder"
        case .installers:        return "shippingbox.fill"
        case .universalBinaries: return "memorychip"
        case .malwareRemoval:       return "shield.checkered"
        case .projectSecurity:      return "lock.shield"
        case .realtimeProtection:   return "shield.lefthalf.filled.badge.checkmark"
        case .privacy:              return "hand.raised.fill"
        case .privacyTraces:        return "eye.slash.fill"
        case .optimization:     return "bolt.fill"
        case .maintenance:      return "wrench.and.screwdriver.fill"
        case .startupItems:     return "power"
        case .batteryHealth:    return "battery.100.bolt"
        case .networkMonitor:   return "network"
        case .activityLog:      return "clock.arrow.circlepath"
        case .uninstaller:      return "xmark.app.fill"
        case .updater:          return "arrow.triangle.2.circlepath"
        case .extensions:       return "puzzlepiece.extension.fill"
        case .systemExtensions: return "gearshape.2.fill"
        case .spaceLens:        return "chart.pie.fill"
        case .largeOldFiles:    return "doc.richtext.fill"
        case .shredder:         return "scissors"
        case .cloudCleanup:     return "cloud.fill"
        case .duplicates:       return "doc.on.doc.fill"
        case .similarImages:    return "photo.on.rectangle.angled"
        case .downloadsCleanup: return "arrow.down.circle.fill"
        case .iosBackups:       return "iphone"
        }
    }

    /// Stable accessibility identifier for the sidebar row, derived from
    /// the case symbol (not the localized rawValue) so UI tests can pin
    /// to a single contract that survives translation. Pattern:
    /// `sidebar.<caseName>` — e.g. `sidebar.overview`,
    /// `sidebar.systemJunk`. macOS 26.x SwiftUI does not auto-assign an
    /// identifier to `Label` rows inside a `List(selection:)`, so the
    /// previous `app.staticTexts[<localized name>]` query (which subscripts
    /// by identifier, not label) timed out — see the UITests prerequisite
    /// note in TODO.md §3.5b-5.
    var accessibilityIdentifier: String {
        "sidebar.\(String(describing: self))"
    }

    /// The section group this item belongs to
    var group: SidebarGroup {
        switch self {
        case .overview, .tips:
            return .overview
        case .systemJunk, .devJunk, .aiWorkspace, .mailAttachments, .trashBins,
             .brokenLoginItems, .brokenPreferences, .screenshots, .installers,
             .universalBinaries:
            return .cleanup
        case .malwareRemoval, .projectSecurity, .realtimeProtection, .privacy, .privacyTraces:
            return .protection
        case .optimization, .maintenance, .startupItems, .batteryHealth:
            return .speed
        case .networkMonitor:
            return .monitor
        case .activityLog:
            return .activity
        case .uninstaller, .updater, .extensions, .systemExtensions:
            return .applications
        case .spaceLens, .largeOldFiles, .shredder, .cloudCleanup, .duplicates,
             .similarImages, .downloadsCleanup, .iosBackups:
            return .files
        }
    }
}

/// Top-level sidebar group headers
enum SidebarGroup: String, CaseIterable {
    case overview = "Overview"
    case cleanup = "Cleanup"
    case protection = "Protection"
    case speed = "Speed"
    case monitor = "Monitor"
    case activity = "Activity"
    case applications = "Applications"
    case files = "Files"

    /// Localized display name for the sidebar group header.
    var localizedName: String {
        switch self {
        case .overview:     return String(localized: "overview.title")
        case .cleanup:      return String(localized: "sidebar.group.cleanup")
        case .protection:   return String(localized: "sidebar.group.protection")
        case .speed:        return String(localized: "sidebar.group.speed")
        case .monitor:      return String(localized: "sidebar.group.monitor")
        case .activity:     return String(localized: "sidebar.group.activity")
        case .applications: return String(localized: "sidebar.group.applications")
        case .files:        return String(localized: "sidebar.group.files")
        }
    }

    var icon: String {
        switch self {
        case .overview:     return "chart.pie.fill"
        case .cleanup:      return "paintbrush.fill"
        case .protection:   return "shield.fill"
        case .speed:        return "bolt.fill"
        case .monitor:      return "chart.xyaxis.line"
        case .activity:     return "clock.arrow.circlepath"
        case .applications: return "square.grid.2x2.fill"
        case .files:        return "folder.fill"
        }
    }

    var items: [SidebarSection] {
        SidebarSection.allCases.filter { $0.group == self }
    }

    /// Items shown under the injected distribution capability. `items`
    /// remains the complete source catalogue for structural verification.
    func visibleItems(for capabilities: DistributionCapabilities) -> [SidebarSection] {
        items.filter { $0.isAvailable(in: capabilities) }
    }
}

extension SidebarSection {
    /// Product candidates remain visible while legacy or privileged Direct
    /// Distribution modules are unreachable in the App Store channel.
    func isAvailable(in capabilities: DistributionCapabilities) -> Bool {
        switch self {
        case .universalBinaries:
            return capabilities.canThinUniversalBinaries
        case .realtimeProtection:
            return capabilities.canRunPersistentProtection
        case .optimization, .maintenance:
            return capabilities.canUsePrivilegedMaintenance
        case .systemExtensions:
            return capabilities.canMutateSystemExtensions
        case .shredder:
            return capabilities.canPermanentlyDelete
        case .brokenLoginItems, .privacy, .privacyTraces, .activityLog,
             .extensions, .cloudCleanup, .iosBackups:
            return false
        default:
            return true
        }
    }

    /// Per-item icon-tile color (CMM-style colored sidebar glyphs).
    /// Varies within a group so the rail doesn't read as a monochrome
    /// block; anchored on the group color for the group's flagship item.
    var tint: Color {
        // One palette: a tool takes its area's colour.
        ProductArea.containing(self)?.tint ?? Theme.emerald
    }
}

extension SidebarSection {
    /// Per-module window atmosphere (CMM-style): the wash behind a
    /// module takes that module's hue and crossfades on navigation.
    /// Overview stays on the deep brand emerald.
    var atmosphereTint: Color {
        switch group {
        case .overview: return Theme.emeraldDeep
        default: return tint
        }
    }

    /// Vertical slide direction for the module-switch transition, from
    /// the sidebar ordering: navigating to a section further down the
    /// rail slides content up from below (+), and vice versa (−).
    static func slideDelta(from old: SidebarSection, to new: SidebarSection) -> CGFloat {
        guard let oldIndex = allCases.firstIndex(of: old),
              let newIndex = allCases.firstIndex(of: new),
              oldIndex != newIndex
        else { return 36 }
        return newIndex > oldIndex ? 36 : -36
    }
}

// MARK: - Sidebar consolidation (CMM-style clusters)

/// One rendered sidebar row: either a leaf destination or an expandable
/// cluster of related destinations. Display layer ONLY — feature flags,
/// tests, and v2 work keep `SidebarGroup.items` / `visibleItems` as the
/// flat source of truth.
enum SidebarEntry: Identifiable {
    case item(SidebarSection)
    case cluster(SidebarCluster)

    var id: String {
        switch self {
        case .item(let section): return section.id
        case .cluster(let cluster): return "cluster.\(cluster.rawValue)"
        }
    }
}

/// Expandable sidebar clusters that fold sibling utilities into one row
/// (click to reveal 2–3 children), CleanMyMac-style.
enum SidebarCluster: String, CaseIterable, Identifiable {
    case leftovers
    case clutter
    case malware
    case privacySuite
    case extensionsSuite
    case bigFiles

    var id: String { rawValue }

    var localizedName: String {
        switch self {
        case .leftovers:       return String(localized: "sidebar.cluster.leftovers")
        case .clutter:         return String(localized: "sidebar.cluster.clutter")
        case .malware:         return String(localized: "sidebar.cluster.malware")
        case .privacySuite:    return String(localized: "sidebar.cluster.privacySuite")
        case .extensionsSuite: return String(localized: "sidebar.cluster.extensionsSuite")
        case .bigFiles:        return String(localized: "sidebar.cluster.bigFiles")
        }
    }

    var icon: String {
        switch self {
        case .leftovers:       return "bandage.fill"
        case .clutter:         return "archivebox.fill"
        case .malware:         return "shield.fill"
        case .privacySuite:    return "hand.raised.fill"
        case .extensionsSuite: return "puzzlepiece.extension.fill"
        case .bigFiles:        return "externaldrive.fill"
        }
    }

    var tint: Color {
        switch self {
        case .leftovers:       return .orange
        case .clutter:         return Theme.applications
        case .malware:         return Theme.protection
        case .privacySuite:    return .orange
        case .extensionsSuite: return Theme.applications
        case .bigFiles:        return Theme.files
        }
    }

    /// Full child list (v2 members included) — single source for
    /// membership checks.
    var allChildren: [SidebarSection] {
        switch self {
        case .leftovers:       return [.brokenLoginItems, .brokenPreferences]
        case .clutter:         return [.screenshots, .installers, .universalBinaries]
        case .malware:         return [.malwareRemoval, .realtimeProtection]
        case .privacySuite:    return [.privacy, .privacyTraces]
        case .extensionsSuite: return [.extensions, .systemExtensions]
        case .bigFiles:        return [.largeOldFiles, .downloadsCleanup, .iosBackups]
        }
    }

    /// Children visible under the injected distribution capability.
    func children(for capabilities: DistributionCapabilities) -> [SidebarSection] {
        allChildren.filter { $0.isAvailable(in: capabilities) }
    }

    var accessibilityIdentifier: String {
        "sidebar.cluster.\(rawValue)"
    }

    /// The cluster containing `section`, if any — used to auto-expand
    /// when navigation lands on a nested destination.
    static func containing(_ section: SidebarSection) -> SidebarCluster? {
        allCases.first { $0.allChildren.contains(section) }
    }
}

extension SidebarGroup {
    /// Rendered rows for this group. Empty clusters disappear when every
    /// child is unavailable under the injected capability.
    func entries(for capabilities: DistributionCapabilities) -> [SidebarEntry] {
        let candidates: [SidebarEntry] = switch self {
        case .cleanup:
            [
                .item(.systemJunk), .item(.devJunk), .item(.mailAttachments),
                .item(.trashBins), .cluster(.leftovers), .cluster(.clutter),
            ]
        case .protection:
            [.cluster(.malware), .cluster(.privacySuite)]
        case .applications:
            [.item(.uninstaller), .item(.updater), .cluster(.extensionsSuite)]
        case .files:
            [
                .item(.spaceLens), .cluster(.bigFiles),
                .item(.duplicates), .item(.similarImages), .item(.cloudCleanup),
            ]
        default:
            items.map(SidebarEntry.item)
        }

        return candidates.compactMap { entry in
            switch entry {
            case .item(let section):
                section.isAvailable(in: capabilities) ? entry : nil
            case .cluster(let cluster):
                cluster.children(for: capabilities).isEmpty ? nil : entry
            }
        }
    }
}
