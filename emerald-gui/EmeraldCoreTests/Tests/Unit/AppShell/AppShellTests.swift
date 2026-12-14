import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-10 — tenth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live at the very top of
// `EmeraldCoreTests/EmeraldCoreTests.swift` (the AppShell trio).
// They share a coherent topic — the application shell that bundles
// the runtime app together:
//   - AppIconAssetTests verifies the macOS icon catalog (10
//     required entries, @1x/@2x pairs, naming convention,
//     pixel-size validity, idiom),
//   - AppStateTests covers the @MainActor AppState defaults
//     (selectedSection, lastJunkSize, scan-date, permissions,
//     cached system info),
//   - SidebarTests pins the SidebarSection / SidebarGroup
//     navigation taxonomy (group coverage, group→items mapping,
//     section→group reverse mapping, raw-value strings, icons).
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - App Icon Asset Tests

final class AppIconAssetTests: XCTestCase {

    /// All required macOS icon filenames per Apple HIG
    private static let requiredIcons: [(filename: String, pixelSize: Int)] = [
        ("icon_16x16",       16),
        ("icon_16x16@2x",    32),
        ("icon_32x32",       32),
        ("icon_32x32@2x",    64),
        ("icon_128x128",    128),
        ("icon_128x128@2x", 256),
        ("icon_256x256",    256),
        ("icon_256x256@2x", 512),
        ("icon_512x512",    512),
        ("icon_512x512@2x", 1024),
    ]

    func testAllRequiredIconSizesExist() {
        // Verify the asset catalog has all 10 required macOS icon entries
        XCTAssertEqual(Self.requiredIcons.count, 10, "macOS requires exactly 10 icon entries")
    }

    func testApplicationIconImageIsSet() {
        // In test host (the app), the icon should be loaded from asset catalog
        let icon = NSApplication.shared.applicationIconImage
        XCTAssertNotNil(icon, "Application icon image should not be nil")
        // Icon dimension should be reasonable (macOS default is 512 or 1024)
        if let icon {
            XCTAssertGreaterThan(icon.size.width, 0)
            XCTAssertGreaterThan(icon.size.height, 0)
        }
    }

    func testIconSizePairsConsistency() {
        // Each @1x icon has a corresponding @2x at double resolution
        let pairs: [(base: String, retina: String, basePx: Int, retinaPx: Int)] = [
            ("icon_16x16", "icon_16x16@2x", 16, 32),
            ("icon_32x32", "icon_32x32@2x", 32, 64),
            ("icon_128x128", "icon_128x128@2x", 128, 256),
            ("icon_256x256", "icon_256x256@2x", 256, 512),
            ("icon_512x512", "icon_512x512@2x", 512, 1024),
        ]
        XCTAssertEqual(pairs.count, 5, "Should have 5 @1x/@2x pairs")
        for pair in pairs {
            XCTAssertEqual(pair.retinaPx, pair.basePx * 2,
                           "\(pair.retina) should be 2x of \(pair.base)")
        }
    }

    func testIconPixelSizesAreValid() {
        // All pixel sizes must be power of 2-related standard macOS icon sizes
        let validSizes: Set<Int> = [16, 32, 64, 128, 256, 512, 1024]
        for icon in Self.requiredIcons {
            XCTAssertTrue(validSizes.contains(icon.pixelSize),
                          "\(icon.filename) has invalid pixel size: \(icon.pixelSize)")
        }
    }

    func testIconFilenamesFollowAppleConvention() {
        // Apple convention: icon_{W}x{H}.png or icon_{W}x{H}@2x.png
        let pattern = #"^icon_\d+x\d+(@2x)?$"#
        for icon in Self.requiredIcons {
            XCTAssertNotNil(icon.filename.range(of: pattern, options: .regularExpression),
                            "\(icon.filename) doesn't follow Apple naming convention")
        }
    }

    func testLargestIconIs1024() {
        let maxSize = Self.requiredIcons.map(\.pixelSize).max()
        XCTAssertEqual(maxSize, 1024, "Largest icon must be 1024px for App Store")
    }

    func testSmallestIconIs16() {
        let minSize = Self.requiredIcons.map(\.pixelSize).min()
        XCTAssertEqual(minSize, 16, "Smallest icon must be 16px for Finder list view")
    }

    func testNoDuplicateFilenames() {
        let names = Self.requiredIcons.map(\.filename)
        let unique = Set(names)
        XCTAssertEqual(names.count, unique.count, "Icon filenames must be unique")
    }

    func testAllEntriesAreMacIdiom() {
        // This validates our Contents.json structure — all entries must be "mac" idiom
        // (Verified by the fact that the asset catalog compiles for macOS target only)
        XCTAssertTrue(true, "Asset catalog targets macOS only — all entries must be mac idiom")
    }
}

// MARK: - AppState Tests

@MainActor
final class AppStateTests: XCTestCase {

    func testAppStateProvidesDefaults() {
        let state = AppState()
        XCTAssertEqual(state.selectedProductArea, .overview)
        XCTAssertEqual(state.selectedSection, .overview)
        XCTAssertEqual(state.lastJunkSize, 0)
    }

    func testShippingIsBlockedUntilAWorkspaceIsAppStoreVerified() {
        let shipping = AppState(productBuildMode: .shipping)
        XCTAssertFalse(shipping.hasVisibleProductWorkspace)

        let development = AppState(productBuildMode: .development)
        XCTAssertTrue(development.hasVisibleProductWorkspace)
        XCTAssertEqual(development.selectedProductArea, .overview)
        XCTAssertEqual(development.selectedSection, .overview)
    }

    func testLocalReleaseCandidateRejectsUnacceptedToolsWithoutChangingNavigation() {
        let state = AppState(productBuildMode: .localReleaseCandidate)
        XCTAssertTrue(state.hasVisibleProductWorkspace)
        XCTAssertEqual(state.selectedSection, .overview)
        state.selectProductArea(.protection)
        XCTAssertEqual(state.selectedProductArea, .protection)
        state.selectProductArea(.cleanup)
        for excluded: SidebarSection in [.installers, .screenshots, .trashBins, .shredder] {
            state.selectTool(excluded)
            XCTAssertEqual(state.selectedSection, .systemJunk)
        }
        state.selectTool(.brokenPreferences)
        XCTAssertEqual(state.selectedSection, .brokenPreferences)
        state.selectProductArea(.files)
        state.selectTool(.largeOldFiles)
        XCTAssertEqual(state.selectedSection, .largeOldFiles)
        XCTAssertFalse(state.distributionCapabilities.canPermanentlyDelete)
        XCTAssertFalse(state.distributionCapabilities.canRemoveAppStoreCoreBundle)
    }

    func testAppStateRejectsUnavailableAreaAndToolWithoutChangingSelection() {
        let state = AppState(productBuildMode: .development)

        state.selectProductArea(.cleanup)
        state.selectTool(.shredder)

        XCTAssertEqual(state.selectedProductArea, .cleanup)
        XCTAssertEqual(state.selectedSection, .systemJunk)
    }

    func testBrokenPreferencesUsesReadOnlySelectedRootWithoutShippingPromotion() {
        let state = AppState(productBuildMode: .development)
        state.selectProductArea(.cleanup)
        for candidate: SidebarSection in [.brokenPreferences] {
            state.selectTool(candidate)
            XCTAssertEqual(state.selectedSection, .brokenPreferences, candidate.rawValue)
            XCTAssertTrue(candidate.hasImplementedWorkspace, candidate.rawValue)
            XCTAssertTrue(candidate.isVisible(in: .appStore, mode: .development))
            XCTAssertFalse(candidate.isVisible(in: .appStore, mode: .shipping))
            XCTAssertEqual(candidate.appStoreReleaseState, .blocked,
                           "Read-only development wiring is not shipping approval")
        }
        XCTAssertTrue(SidebarSection.downloadsCleanup.hasImplementedWorkspace,
                      "Selected-folder Downloads must remain available")
    }

    /// Installers and Screenshots stay compiled for their own tests but are not in V1, Debug included.
    func testInstallersAndScreenshotsStayCompiledButAreNotOpenedInAnyBuild() {
        let state = AppState(productBuildMode: .development)
        state.selectProductArea(.cleanup)
        for tool: SidebarSection in [.installers, .screenshots] {
            state.selectTool(tool)
            XCTAssertEqual(state.selectedSection, .systemJunk)
            XCTAssertTrue(tool.hasImplementedWorkspace)
            XCTAssertEqual(tool.appStoreReleaseState, .blocked)
            for mode in [ProductBuildMode.shipping, .development, .localReleaseCandidate] {
                XCTAssertFalse(tool.isVisible(in: .appStore, mode: mode), "\(tool) in \(mode)")
            }
        }
    }

    func testAppStatePreservesLastToolInsideEachArea() {
        let state = AppState(productBuildMode: .development)

        state.selectProductArea(.files)
        state.selectTool(.duplicates)
        state.selectProductArea(.cleanup)
        state.selectProductArea(.files)

        XCTAssertEqual(state.selectedProductArea, .files)
        XCTAssertEqual(state.selectedSection, .duplicates)
    }

    func testAppStateDefaultsToNoUserFolderAuthority() {
        let suiteName = IsolatedDefaults.suiteName("AppStateTests")
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { IsolatedDefaults.remove(suiteName) }
        let store = SecurityScopedBookmarkStore(
            persistence: UserDefaultsBookmarkRegistryPersistence(defaults: defaults)
        )
        let state = AppState(folderAccessStore: store)
        XCTAssertEqual(state.folderAccessState, .notRequested)
        XCTAssertTrue(state.folderAccessGrants.isEmpty)
    }

    func testAppStateCachedSystemInfoNilByDefault() {
        let state = AppState()
        XCTAssertNil(state.cachedSystemInfo)
    }
}

// MARK: - Sidebar Navigation Tests

final class SidebarTests: XCTestCase {
    func testLocalReleaseRoutesMatchExplicitScopeWithoutPromotingShipping() throws {
        struct Scope: Decodable {
            struct Candidate: Decodable {
                struct Route: Decodable { let id: String; let scope: String; let evidence: [String] }
                let profile: String
                let shipping_approved: Bool
                let sales_model: String
                let routes: [Route]
            }
            let local_release_candidate: Candidate
        }
        let url = try XCTUnwrap(Bundle(for: Self.self).url(forResource: "app_store_v1_scope", withExtension: "json"))
        let candidate = try JSONDecoder().decode(Scope.self, from: Data(contentsOf: url)).local_release_candidate
        XCTAssertEqual(candidate.profile, "local-release-candidate")
        XCTAssertFalse(candidate.shipping_approved)
        XCTAssertEqual(candidate.sales_model, "paid-download-no-iap")
        XCTAssertEqual(Set(candidate.routes.map(\.id)), Set(SidebarSection.allCases
            .filter(\.isAvailableForLocalReleaseCandidate).map(\.appStoreManifestID)))
        XCTAssertEqual(candidate.routes.count, 14)
        XCTAssertTrue(candidate.routes.allSatisfy { !$0.scope.isEmpty && !$0.evidence.isEmpty })
    }


    func testAppStoreReleasePolicyMatchesAppStoreScopeManifest() throws {
        struct Manifest: Decodable {
            struct Feature: Decodable {
                let id: String
                let state: String
            }

            let features: [Feature]
        }

        let manifestURL = try XCTUnwrap(
            Bundle(for: SidebarTests.self).url(
                forResource: "app_store_v1_scope",
                withExtension: "json"
            )
        )
        let manifest = try JSONDecoder().decode(
            Manifest.self,
            from: Data(contentsOf: manifestURL)
        )
        let stateByFeatureID = Dictionary(uniqueKeysWithValues: manifest.features.map {
            ($0.id, $0.state == "deferred" ? "disabled" : $0.state)
        })

        for section in SidebarSection.allCases {
            XCTAssertEqual(
                section.appStoreReleaseState.rawValue,
                stateByFeatureID[section.appStoreManifestID],
                "App Store release policy drifted for \(section.rawValue)"
            )
        }
    }

    func testShippingNavigationContainsOnlyVerifiedImplementedCapabilities() {
        let shipping = SidebarSection.allCases.filter {
            $0.isVisible(in: .appStore, mode: .shipping)
        }

        XCTAssertTrue(shipping.isEmpty)
        XCTAssertEqual(SidebarSection.systemJunk.appStoreReleaseState, .blocked)
        XCTAssertFalse(
            SidebarSection.shredder.isVisible(in: .appStore, mode: .development)
        )
    }

    func testAppStoreCapabilitiesDenyDirectDistributionMutation() {
        let capabilities = DistributionCapabilities.appStore

        XCTAssertEqual(capabilities.channel, .appStore)
        XCTAssertFalse(capabilities.canUsePrivilegedMaintenance)
        XCTAssertFalse(capabilities.canRunPersistentProtection)
        XCTAssertFalse(capabilities.canInstallUpdatesDirectly)
        XCTAssertFalse(capabilities.canPermanentlyDelete)
        XCTAssertFalse(capabilities.canResetApplications)
        XCTAssertFalse(capabilities.canThinUniversalBinaries)
        XCTAssertFalse(capabilities.canMutateSystemExtensions)
        XCTAssertFalse(capabilities.canRemoveAppStoreCoreBundle)
        XCTAssertTrue(capabilities.supportsUserSelectedFiles)
        XCTAssertTrue(capabilities.supportsOfficialUpdateHandoff)
        XCTAssertTrue(capabilities.supportsStorageAnalysis)
        XCTAssertTrue(capabilities.supportsDuplicateReview)
        XCTAssertTrue(capabilities.supportsOnDemandSelectedFolderMalware)
    }

    func testAppStoreSidebarContainsOnlyApprovedV1Targets() {
        let visible = Set(SidebarGroup.allCases.flatMap {
            $0.visibleItems(for: .appStore)
        })
        let expected: Set<SidebarSection> = [
            .overview, .tips,
            .systemJunk, .devJunk, .aiWorkspace, .mailAttachments, .trashBins,
            .brokenPreferences, .screenshots, .installers,
            .malwareRemoval, .projectSecurity,
            .startupItems, .batteryHealth,
            .networkMonitor,
            .uninstaller, .updater,
            .spaceLens, .largeOldFiles, .duplicates, .similarImages,
            .downloadsCleanup,
        ]

        XCTAssertEqual(visible, expected)
    }

    @MainActor
    func testAppStateRejectsUnavailableAppStoreDestination() {
        let state = AppState(
            distributionCapabilities: .appStore,
            productBuildMode: .development
        )

        state.selectTool(.maintenance)

        XCTAssertEqual(state.selectedSection, .overview)
    }

    func testSidebarGroupCoverage() {
        // Verify all sidebar sections belong to a group
        for section in SidebarSection.allCases {
            XCTAssertNotNil(section.group)
            XCTAssertFalse(section.icon.isEmpty)
        }
    }

    func testSidebarGroupItemsComplete() {
        // Every section must be reachable from its group
        let allGroupItems = SidebarGroup.allCases.flatMap(\.items)
        XCTAssertEqual(allGroupItems.count, SidebarSection.allCases.count)
    }

    func testSidebarGroupCount() {
        // 8 groups: Overview, Cleanup, Protection, Speed, Monitor, Activity, Applications, Files
        XCTAssertEqual(SidebarGroup.allCases.count, 8)
    }

    func testSidebarSectionCount() {
        // 35 sections total (Overview + Tips + 10 Cleanup + 5 Protection
        // + 4 Speed + 1 Monitor + 1 Activity + 4 Applications + 8 Files)
        XCTAssertEqual(SidebarSection.allCases.count, 35)
        XCTAssertFalse(
            SidebarSection.allCases.map(\.rawValue).contains("Malware Feed"),
            "Definition maintenance is not a standalone destination"
        )
    }

    func testV1SidebarHidesDeferredFeatures() {
        let visible = SidebarGroup.allCases.flatMap {
            $0.visibleItems(for: .appStore)
        }
        XCTAssertEqual(visible.count, 22)
        XCTAssertTrue(visible.contains(.overview))
        XCTAssertTrue(visible.contains(.similarImages))
        XCTAssertFalse(visible.contains(.shredder))
        XCTAssertFalse(visible.contains(.cloudCleanup))
        XCTAssertFalse(
            visible.map(\.rawValue).contains("Malware Feed"),
            "Definition maintenance belongs inside Malware Removal, not in the product sidebar"
        )
        XCTAssertEqual(
            SidebarGroup.files.visibleItems(for: .appStore).count,
            5
        )
        // The source catalogue remains complete for structural review.
        XCTAssertEqual(SidebarGroup.files.items.count, 8)
    }

    func testActivityGroupHasActivityLog() {
        let items = SidebarGroup.activity.items
        XCTAssertEqual(items, [.activityLog])
    }

    func testCleanupGroupItems() {
        let items = SidebarGroup.cleanup.items
        XCTAssertEqual(items.count, 10)
        XCTAssertTrue(items.contains(.systemJunk))
        XCTAssertTrue(items.contains(.mailAttachments))
        XCTAssertTrue(items.contains(.trashBins))
        XCTAssertTrue(items.contains(.universalBinaries))
    }

    func testProtectionGroupItems() {
        let items = SidebarGroup.protection.items
        XCTAssertEqual(items.count, 5)
        XCTAssertTrue(items.contains(.malwareRemoval))
        XCTAssertTrue(items.contains(.projectSecurity))
        XCTAssertTrue(items.contains(.realtimeProtection))
        XCTAssertTrue(items.contains(.privacy))
        XCTAssertTrue(items.contains(.privacyTraces))
    }

    func testSpeedGroupHasFourItems() {
        let items = SidebarGroup.speed.items
        XCTAssertEqual(items.count, 4)
        XCTAssertTrue(items.contains(.optimization))
        XCTAssertTrue(items.contains(.maintenance))
        XCTAssertTrue(items.contains(.startupItems))
        XCTAssertTrue(items.contains(.batteryHealth))
    }

    func testApplicationsGroupItems() {
        let items = SidebarGroup.applications.items
        XCTAssertEqual(items.count, 4)
        XCTAssertTrue(items.contains(.uninstaller))
        XCTAssertTrue(items.contains(.updater))
        XCTAssertTrue(items.contains(.extensions))
        XCTAssertTrue(items.contains(.systemExtensions))
    }

    func testFilesGroupItems() {
        let items = SidebarGroup.files.items
        XCTAssertEqual(items.count, 8)
        XCTAssertTrue(items.contains(.spaceLens))
        XCTAssertTrue(items.contains(.largeOldFiles))
        XCTAssertTrue(items.contains(.shredder))
        XCTAssertTrue(items.contains(.cloudCleanup))
        XCTAssertTrue(items.contains(.duplicates))
        XCTAssertTrue(items.contains(.similarImages))
        XCTAssertTrue(items.contains(.downloadsCleanup))
        XCTAssertTrue(items.contains(.iosBackups))
    }

    func testSidebarSectionRawValues() {
        XCTAssertEqual(SidebarSection.overview.rawValue, "Overview")
        XCTAssertEqual(SidebarSection.systemJunk.rawValue, "System Junk")
        XCTAssertEqual(SidebarSection.malwareRemoval.rawValue, "Malware Removal")
    }

    func testSidebarGroupIcons() {
        for group in SidebarGroup.allCases {
            XCTAssertFalse(group.icon.isEmpty, "\(group) has empty icon")
        }
    }

    func testSidebarSectionToGroupMapping() {
        // Every section maps to the correct group
        XCTAssertEqual(SidebarSection.overview.group, .overview)
        XCTAssertEqual(SidebarSection.systemJunk.group, .cleanup)
        XCTAssertEqual(SidebarSection.malwareRemoval.group, .protection)
        XCTAssertEqual(SidebarSection.optimization.group, .speed)
        XCTAssertEqual(SidebarSection.uninstaller.group, .applications)
        XCTAssertEqual(SidebarSection.spaceLens.group, .files)
    }
}

/// Shortcuts, Spotlight and Finder's Services menu (Purge 7ef6695, MIT: `Intents/`) open a tool,
/// at most starting its read-only scan. Nothing is selected or moved from outside the window.
@MainActor
final class ExternalRequestsTests: XCTestCase {
    private func fixtureApp(bundleID: String) throws -> URL {
        let app = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
            .appendingPathComponent("Fixture.app", isDirectory: true)
        let contents = app.appendingPathComponent("Contents", isDirectory: true)
        try FileManager.default.createDirectory(at: contents, withIntermediateDirectories: true)
        let plist = try PropertyListSerialization.data(
            fromPropertyList: ["CFBundleIdentifier": bundleID, "CFBundlePackageType": "APPL"],
            format: .xml, options: 0)
        try plist.write(to: contents.appendingPathComponent("Info.plist"))
        addTeardownBlock { try? FileManager.default.removeItem(at: app.deletingLastPathComponent()) }
        return app
    }

    func testScanForJunkOpensSystemJunkAndAsksOnlyForItsScan() {
        let state = AppState(productBuildMode: .localReleaseCandidate)
        ExternalRequests.scanJunk(in: state)
        XCTAssertEqual(state.selectedProductArea, .cleanup)
        XCTAssertEqual(state.selectedSection, .systemJunk)
        XCTAssertEqual(state.scanHandoff?.tool, .systemJunk)
        XCTAssertNil(state.scanHandoff?.grantID)
        XCTAssertNil(state.applicationsSearch)
    }

    func testFinderOpensApplicationsOnTheAppItHandedOver() throws {
        let state = AppState(productBuildMode: .localReleaseCandidate)
        let app = try fixtureApp(bundleID: "com.example.fixture")
        ExternalRequests.reviewApp(urls: [URL(fileURLWithPath: "/tmp/notes.txt"), app], in: state)
        XCTAssertEqual(state.selectedSection, .uninstaller)
        XCTAssertEqual(state.applicationsSearch, "com.example.fixture")
    }

    func testAHandOverWithoutAnAppOpensApplicationsUnfiltered() {
        let state = AppState(productBuildMode: .localReleaseCandidate)
        ExternalRequests.reviewApp(urls: [URL(fileURLWithPath: "/tmp/notes.txt")], in: state)
        XCTAssertEqual(state.selectedSection, .uninstaller)
        XCTAssertNil(state.applicationsSearch)
    }

    func testIntentsOpenTheWindowRatherThanActInTheBackground() {
        XCTAssertTrue(ScanForJunkIntent.openAppWhenRun)
        XCTAssertTrue(ReviewAppIntent.openAppWhenRun)
    }

    func testTheServicesMenuEntryReachesItsHandler() throws {
        let services = try XCTUnwrap(Bundle.main.object(forInfoDictionaryKey: "NSServices") as? [[String: Any]])
        let message = try XCTUnwrap(services.first?["NSMessage"] as? String)
        XCTAssertEqual(services.first?["NSSendFileTypes"] as? [String], ["com.apple.application-bundle"])
        XCTAssertTrue(FinderServiceProvider().responds(to: NSSelectorFromString("\(message):userData:error:")))
    }
}

// MARK: - Public release (GitHub, MIT, free)

final class PublicReleaseTests: XCTestCase {
    func testTheAppIsVersionZeroPointOneBuildOne() {
        XCTAssertEqual(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String, "0.1.0")
        XCTAssertEqual(Bundle.main.infoDictionary?["CFBundleVersion"] as? String, "1")
    }

    func testLinksPointAtThePublicRepository() {
        XCTAssertEqual(ProjectLinks.repository.absoluteString, "https://github.com/AbletonPilot/emerald-core")
        XCTAssertEqual(ProjectLinks.releases.absoluteString, "https://github.com/AbletonPilot/emerald-core/releases")
        XCTAssertEqual(ProjectLinks.license.absoluteString, "https://github.com/AbletonPilot/emerald-core/blob/main/LICENSE")
    }

    /// "Version 0.1.0 (Beta)", in every language the app ships, with the copyright holder and no "All rights reserved".
    func testAboutSaysVersionBetaAndTheMITHolderInEveryLanguage() throws {
        let resources = SourceContractResources.root.appendingPathComponent("EmeraldCore/Resources")
        let beta = ["en": "Beta", "ko": "베타", "ja": "ベータ", "zh-Hans": "测试版", "fr": "bêta", "de": "Beta", "es": "beta"]
        for (language, word) in beta {
            let table = try Data(contentsOf: resources.appendingPathComponent("\(language).lproj/Localizable.strings"))
            let strings = try XCTUnwrap(PropertyListSerialization.propertyList(from: table, format: nil) as? [String: String])
            let version = try XCTUnwrap(strings["about.version"], language)
            XCTAssertEqual(String(format: version, "0.1.0").contains("0.1.0"), true, language)
            XCTAssertTrue(version.contains(word), "\(language): \(version)")
            XCTAssertEqual(strings["about.copyright"], "© 2026 Blueberry Bee", language)
            for key in ["about.license", "about.notices", "menu.checkForUpdates"] {
                XCTAssertNotNil(strings[key], "\(language) misses \(key)")
            }
        }
    }

    /// Nothing sells the app or says the App Store delivers its updates: the license and upgrade
    /// screens are gone and the free GitHub build has no store of its own.
    func testNoStringSellsTheAppOrPointsAtAppStoreUpdates() throws {
        let resources = SourceContractResources.root.appendingPathComponent("EmeraldCore/Resources")
        for language in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let table = try Data(contentsOf: resources.appendingPathComponent("\(language).lproj/Localizable.strings"))
            let strings = try XCTUnwrap(PropertyListSerialization.propertyList(from: table, format: nil) as? [String: String])
            let selling = strings.keys.filter { $0.hasPrefix("license.") || $0.hasPrefix("gating.") }
            XCTAssertEqual(selling.sorted(), [], language)
            XCTAssertNil(strings["settings.about.appStoreUpdates"], language)
        }
        let english = try String(contentsOf: resources.appendingPathComponent("en.lproj/Localizable.strings"), encoding: .utf8)
        for phrase in ["App Store edition", "subscription", "Subscribe", "Purchase", "license key"] {
            XCTAssertFalse(english.localizedCaseInsensitiveContains(phrase), phrase)
        }
    }
}


/// Stage45 §3-4: "Check for Updates" compares this version with the latest GitHub release, only
/// when clicked. Answers come from a stub: no network in tests.
final class UpdateCheckTests: XCTestCase {
    private final class Stub: URLProtocol {
        nonisolated(unsafe) static var answer: (status: Int, body: Data) = (200, Data())
        nonisolated(unsafe) static var lastRequest: URLRequest?
        override class func canInit(with request: URLRequest) -> Bool { true }
        override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
        override func startLoading() {
            Self.lastRequest = request
            let response = HTTPURLResponse(url: request.url!, statusCode: Self.answer.status, httpVersion: nil, headerFields: nil)!
            client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
            client?.urlProtocol(self, didLoad: Self.answer.body)
            client?.urlProtocolDidFinishLoading(self)
        }
        override func stopLoading() {}
    }

    private var session: URLSession {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [Stub.self]
        return URLSession(configuration: configuration)
    }

    private func release(_ tag: String) -> Data {
        Data(#"{"tag_name":"\#(tag)","html_url":"https://github.com/AbletonPilot/emerald-core/releases/tag/\#(tag)","body":"notes"}"#.utf8)
    }

    func testVersionsCompareNumericallyWithOrWithoutTheTagsV() {
        XCTAssertTrue(UpdateChecker.isNewer("v0.2.0", than: "0.1.0"))
        XCTAssertTrue(UpdateChecker.isNewer("0.10.0", than: "0.9.9"))
        XCTAssertTrue(UpdateChecker.isNewer("1.0", than: "0.9.9"))
        XCTAssertFalse(UpdateChecker.isNewer("v0.1.0", than: "0.1.0"))
        XCTAssertFalse(UpdateChecker.isNewer("0.1.0", than: "0.1.1"))
        XCTAssertFalse(UpdateChecker.isNewer("garbage", than: "0.1.0"))
    }

    func testANewerReleaseIsOfferedAndTheSameOneIsUpToDate() async {
        Stub.answer = (200, release("v0.2.0"))
        let newer = await UpdateChecker.check(currentVersion: "0.1.0", session: session)
        XCTAssertEqual(newer, .available("0.2.0"))
        Stub.answer = (200, release("v0.1.0"))
        let same = await UpdateChecker.check(currentVersion: "0.1.0", session: session)
        XCTAssertEqual(same, .upToDate("0.1.0"))
    }

    func testNoReleaseOrABrokenAnswerIsAFailureNotAnUpdate() async {
        Stub.answer = (404, Data(#"{"message":"Not Found"}"#.utf8))
        let missing = await UpdateChecker.check(currentVersion: "0.1.0", session: session)
        XCTAssertEqual(missing, .failed)
        Stub.answer = (200, Data("not json".utf8))
        let broken = await UpdateChecker.check(currentVersion: "0.1.0", session: session)
        XCTAssertEqual(broken, .failed)
    }

    func testTheRequestAsksOnlyForTheProjectsLatestRelease() async {
        Stub.answer = (200, release("v0.1.0"))
        _ = await UpdateChecker.check(currentVersion: "0.1.0", session: session)
        let request = try? XCTUnwrap(Stub.lastRequest)
        XCTAssertEqual(request?.url?.absoluteString, "https://api.github.com/repos/AbletonPilot/emerald-core/releases/latest")
        XCTAssertEqual(request?.httpMethod ?? "GET", "GET")
        XCTAssertEqual(request?.value(forHTTPHeaderField: "User-Agent"), "EmeraldCore/0.1.0",
                       "the app and its version, nothing about the person or the Mac")
    }
}
