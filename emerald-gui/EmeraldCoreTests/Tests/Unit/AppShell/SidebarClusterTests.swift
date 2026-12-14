import SwiftUI
import XCTest
@preconcurrency import EmeraldRustFFI

@testable import EmeraldCore

/// Product-area invariants for the App Store shell. The final model has an
/// Overview and six user goals; visibility then applies capability and release truth.
final class ProductAreaTests: XCTestCase {

    func testCollapsedSidebarHasNativeMenuAndKeyboardRecovery() throws {
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/App/EmeraldCoreApp.swift"), encoding: .utf8)
        XCTAssertTrue(source.contains("SidebarCommands()"),
                      "A collapsed navigation sidebar must remain recoverable without a mouse")
    }

    func testMainWindowRecalculatesTheMixedNativeSwiftUIKeyboardLoop() throws {
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/App/EmeraldCoreApp.swift"), encoding: .utf8)
        XCTAssertTrue(source.contains("window.autorecalculatesKeyViewLoop = true"))
        XCTAssertTrue(source.contains("window.recalculateKeyViewLoop()"))
    }

    func testProductAreaOrderMatchesApprovedInformationArchitecture() {
        XCTAssertEqual(ProductArea.allCases, [
            .overview, .cleanup, .protection,
            .performance, .applications, .files,
        ])
    }

    func testImplementedToolMembershipIsExact() {
        XCTAssertEqual(ProductArea.overview.implementedTools, [.overview])
        XCTAssertEqual(ProductArea.cleanup.implementedTools, [
            .systemJunk, .devJunk, .aiWorkspace, .mailAttachments, .installers, .screenshots, .brokenPreferences, .trashBins,
        ])
        XCTAssertEqual(ProductArea.protection.implementedTools, [.malwareRemoval, .projectSecurity])
        XCTAssertEqual(
            ProductArea.performance.implementedTools,
            [.startupItems],
            "Performance must be one read-only workspace; legacy Battery and nettop screens are not separate App Store product routes"
        )
        XCTAssertEqual(
            ProductArea.applications.implementedTools,
            [.uninstaller],
            "Applications must be one unified product workspace; update handoff belongs inside it, not in a duplicate outer tool menu"
        )
        XCTAssertEqual(ProductArea.files.implementedTools, [
            .spaceLens, .largeOldFiles, .duplicates, .similarImages,
            .downloadsCleanup,
        ])

        let allTools = ProductArea.allCases.flatMap(\.implementedTools)
        XCTAssertEqual(allTools.count, 18)
        XCTAssertEqual(Set(allTools).count, allTools.count)
        XCTAssertTrue(allTools.allSatisfy(\.hasImplementedWorkspace))
    }

    func testVisibilityAppliesCapabilityAndReleaseTruth() {
        XCTAssertEqual(
            ProductArea.visibleAreas(in: .appStore, mode: .shipping),
            []
        )
        XCTAssertEqual(
            ProductArea.visibleAreas(in: .appStore, mode: .development),
            [.overview, .cleanup, .protection, .performance, .applications, .files]
        )
    }

    func testLocalReleaseCandidateExposesOnlyTheCuratedNativeScope() {
        XCTAssertEqual(ProductArea.visibleAreas(in: .appStore, mode: .localReleaseCandidate),
                       [.overview, .cleanup, .protection, .performance, .applications, .files])
        XCTAssertEqual(ProductArea.cleanup.visibleTools(in: .appStore, mode: .localReleaseCandidate),
                       [.systemJunk, .devJunk, .aiWorkspace, .brokenPreferences])
        let tools = ProductArea.allCases.flatMap {
            $0.visibleTools(in: .appStore, mode: .localReleaseCandidate)
        }
        XCTAssertEqual(tools.count, 14)
        XCTAssertFalse(SidebarSection.mailAttachments.isVisible(in: .appStore, mode: .development),
                       "Mail Attachments is not in V1 in any build")
        XCTAssertEqual(Set(tools).count, tools.count)
        for tool in tools {
            XCTAssertEqual(tool.appStoreReleaseState, .blocked,
                           "Local acceptance must not promote shipping truth")
        }
        XCTAssertTrue(ProductArea.visibleAreas(in: .appStore, mode: .shipping).isEmpty)
    }

    /// Mail Attachments, Trash Bins (U2), iCloud download removal, Installers and Screenshots are not
    /// in V1: no build draws them, and no route (tool bar, ⌘-keys, Shortcuts, Finder) opens them.
    @MainActor
    func testV1HiddenToolsAreNeitherShownNorOpenedInAnyBuild() {
        let hidden: Set<SidebarSection> = [.mailAttachments, .trashBins, .cloudCleanup, .installers, .screenshots]
        XCTAssertEqual(V1Visibility.hiddenTools, hidden)
        XCTAssertEqual(ProductArea.cleanup.visibleTools(in: .appStore, mode: .development),
                       [.systemJunk, .devJunk, .aiWorkspace, .brokenPreferences], "Debug shows the V1 Cleanup tools")
        for mode in [ProductBuildMode.shipping, .development, .localReleaseCandidate] {
            let tools = ProductArea.allCases.flatMap { $0.visibleTools(in: .appStore, mode: mode) }
            XCTAssertTrue(hidden.isDisjoint(with: tools), "tool bars in \(mode)")
            let state = AppState(productBuildMode: mode)
            let start = state.selectedSection
            for tool in hidden {
                ExternalRequests.open(tool, in: state)
                XCTAssertEqual(state.selectedSection, start, "\(tool) opened in \(mode)")
            }
        }
    }

    func testLocalCandidateRestoresRepairedScannersWithoutPromotingShipping() {
        for tool: SidebarSection in [.malwareRemoval] {
            XCTAssertTrue(tool.isVisible(in: .appStore, mode: .localReleaseCandidate))
            XCTAssertFalse(tool.isVisible(in: .appStore, mode: .shipping))
        }
    }

    /// Project Security is a LocalRelease route only; its scope manifest state stays blocked.
    func testProjectSecurityIsLocalCandidateOnly() {
        XCTAssertEqual(ProductArea.protection.visibleTools(in: .appStore, mode: .localReleaseCandidate),
                       [.malwareRemoval, .projectSecurity])
        XCTAssertFalse(SidebarSection.projectSecurity.isVisible(in: .appStore, mode: .shipping))
        XCTAssertEqual(SidebarSection.projectSecurity.appStoreReleaseState, .blocked)
        XCTAssertEqual(SidebarSection.projectSecurity.appStoreManifestID, "project-security")
    }

    func testLocalCandidateRestoresLargeOldOnlyForLocalAcceptance() {
        XCTAssertTrue(SidebarSection.largeOldFiles.isVisible(in: .appStore, mode: .localReleaseCandidate))
        XCTAssertFalse(SidebarSection.largeOldFiles.isVisible(in: .appStore, mode: .shipping))
    }

    func testEveryImplementedToolHasOneProductArea() {
        for tool in ProductArea.allCases.flatMap(\.implementedTools) {
            let owners = ProductArea.allCases.filter { $0.implementedTools.contains(tool) }
            XCTAssertEqual(owners.count, 1, "\(tool.rawValue) must have one product owner")
            XCTAssertEqual(ProductArea.containing(tool), owners.first)
        }
    }

    func testEveryAreaHasProductMetadata() {
        for area in ProductArea.allCases {
            XCTAssertFalse(area.title.isEmpty)
            XCTAssertFalse(area.icon.isEmpty)
            XCTAssertEqual(area.accessibilityIdentifier, "sidebar.area.\(area.rawValue)")
        }
    }

    /// Purge's sidebar: the Overview, then every tool under Clean, Review, Protect and Tools, each
    /// tool once; a workspace has no second row of tool chips.
    func testTheSidebarListsEveryToolUnderPurgesGroups() throws {
        XCTAssertEqual(SidebarToolGroup.allCases, [.clean, .review, .protect, .tools])
        XCTAssertEqual(SidebarToolGroup.rows(in: .appStore, mode: .localReleaseCandidate), [
            .overview,
            .systemJunk, .devJunk, .aiWorkspace, .brokenPreferences,
            .largeOldFiles, .duplicates, .similarImages, .downloadsCleanup, .uninstaller,
            .malwareRemoval, .projectSecurity,
            .spaceLens, .startupItems,
        ])
        for mode in [ProductBuildMode.development, .localReleaseCandidate, .shipping] {
            let rows = SidebarToolGroup.rows(in: .appStore, mode: mode)
            let visible = ProductArea.allCases.flatMap { $0.visibleTools(in: .appStore, mode: mode) }
            XCTAssertEqual(Set(rows), Set(visible), "\(mode): every visible tool has a row")
            XCTAssertEqual(rows.count, Set(rows).count, "\(mode): no tool twice")
        }
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Navigation/ProductAreaDetailView.swift"), encoding: .utf8)
        XCTAssertFalse(source.contains("workspace.toolSelector"), "no tool chips inside a workspace")
    }

    /// ⌘1 … ⌘9 open the first nine rows in sidebar order; the rows after them have no key.
    func testCommandNumbersFollowTheSidebarRows() {
        let number = { SidebarToolGroup.shortcutNumber(of: $0, in: .appStore, mode: .localReleaseCandidate) }
        XCTAssertEqual(number(.overview), 1)
        XCTAssertEqual(number(.systemJunk), 2)
        XCTAssertEqual(number(.downloadsCleanup), 9)
        XCTAssertNil(number(.uninstaller))
        XCTAssertNil(number(.startupItems))
    }

    func testDownloadsCleanupShowsNoEnglishOnlySummaryOrIssueLabels() throws {
        let source = try String(
            contentsOf: URL(fileURLWithPath: SourceContractResources.root.path)
                .appendingPathComponent("EmeraldCore/Features/Files/DownloadsCleanupView.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(source.contains("SummaryPill(label: \""), "summary labels must be localized")
        XCTAssertFalse(source.contains(".protectionLabel"), "issue reasons use the localized storageIssueLabel")
    }
}

/// Smart Care is gone from V1 (2026-11-09): no type, route, string or word for it is left in the app.
final class SmartCareRemovalTests: XCTestCase {
    func testNoSmartCareCodeOrWordingRemainsInTheApp() throws {
        let app = SourceContractResources.root.appendingPathComponent("EmeraldCore")
        let files = FileManager.default.enumerator(at: app, includingPropertiesForKeys: nil)?
            .compactMap { $0 as? URL }
            .filter { ["swift", "strings", "plist"].contains($0.pathExtension) } ?? []
        XCTAssertGreaterThan(files.count, 100, "the sources were read")
        for file in files {
            let text = try String(contentsOf: file, encoding: .utf8)
            for word in ["SmartCare", "smartCare", "smartcare", "Smart Care"] {
                XCTAssertFalse(text.contains(word), "\(word) in \(file.lastPathComponent)")
            }
        }
        XCTAssertNil(ProductArea(rawValue: "smartCare"))
        XCTAssertNil(SidebarSection(rawValue: "Smart Care"))
    }
}

/// M7 v2 module-switch direction (rail-order slide).
final class SlideDirectionTests: XCTestCase {
    func testDownTheRailSlidesUpFromBelow() {
        XCTAssertEqual(SidebarSection.slideDelta(from: .tips, to: .systemJunk), 36)
        XCTAssertEqual(SidebarSection.slideDelta(from: .systemJunk, to: .iosBackups), 36)
    }

    func testUpTheRailSlidesDownFromAbove() {
        XCTAssertEqual(SidebarSection.slideDelta(from: .systemJunk, to: .tips), -36)
        XCTAssertEqual(SidebarSection.slideDelta(from: .iosBackups, to: .privacy), -36)
    }

    func testOverviewKeepsBrandAtmosphere() {
        XCTAssertEqual(SidebarSection.overview.atmosphereTint, Theme.emeraldDeep)
        XCTAssertEqual(SidebarSection.malwareRemoval.atmosphereTint, SidebarSection.malwareRemoval.tint)
    }
}

// MARK: - Sidebar B (2026-11-19)

/// The sidebar's sizes: each area's badge adds up what the last checks found in its tools, and
/// the Trash line adds up only what Emerald itself moved there.
final class SidebarSizeTests: XCTestCase {
    /// Each tool row carries what its last check found, as the Overview shows it.
    func testEachToolRowShowsWhatItsLastCheckFound() {
        let bytes = SidebarView.toolBytes([.systemJunk: 3, .devJunk: 4, .largeFiles: 5, .duplicates: 0, .applications: 7])
        XCTAssertEqual(bytes, [.systemJunk: 3, .devJunk: 4, .largeOldFiles: 5, .uninstaller: 7],
                       "a tool that found nothing shows nothing")
    }

    /// Only what each recorded cleanup moved to the Trash; what was deleted at once is not in it.
    func testTheTrashLineAddsUpOnlyWhatEmeraldMovedThere() {
        let events = [
            FfiActivityEvent(timestamp: 1, kind: "system_junk", label: "", bytesFreed: 900, itemsRemoved: 3, bytesReadyToReclaim: 0),
            FfiActivityEvent(timestamp: 2, kind: "downloads", label: "", bytesFreed: 40, itemsRemoved: 1, bytesReadyToReclaim: 40),
            FfiActivityEvent(timestamp: 3, kind: "large_files", label: "", bytesFreed: 60, itemsRemoved: 2, bytesReadyToReclaim: 60),
        ]
        XCTAssertEqual(AppState.trashMovedBytes(in: events), 100)
    }
}
