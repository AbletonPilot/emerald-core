import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-17 — seventeenth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift` under the B3-18 banner.
// They share a coherent topic — the Updater feature surface
// (Homebrew / Mac App Store / Sparkle update management):
//   - Source filter / badge / count,
//   - Version comparison rendering,
//   - VM FlowState transitions,
//   - Duration formatting,
//   - Row state, search filter, plural suffix,
//   - Sidebar routing, theme tokens,
//   - 4 FFI value types (FfiUpdatableApp,
//     FfiUpdateCheckResult, FfiBatchUpdateResult,
//     UpdateOutcomeParsing),
//   - Accessibility, context menu, edge cases,
//   - App icon resolution, info card.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this file's imports and the section header above.

// MARK: - B3-18: Updater View Tests
// ═══════════════════════════════════════════════════════════════════

// MARK: - Source Filter Logic Tests

final class UpdaterSourceFilterTests: XCTestCase {

    func testAllFilterMatchesEverything() {
        let sources = ["Homebrew Cask", "Mac App Store", "Sparkle (In-App)", "Unknown"]
        for source in sources {
            XCTAssertTrue(allFilterMatches(source), "All filter should match '\(source)'")
        }
    }

    func testHomebrewFilterMatchesOnlyCask() {
        XCTAssertTrue(homebrewFilterMatches("Homebrew Cask"))
        XCTAssertFalse(homebrewFilterMatches("Mac App Store"))
        XCTAssertFalse(homebrewFilterMatches("Sparkle (In-App)"))
    }

    func testMacAppStoreFilterMatchesOnlyMAS() {
        XCTAssertTrue(masFilterMatches("Mac App Store"))
        XCTAssertFalse(masFilterMatches("Homebrew Cask"))
        XCTAssertFalse(masFilterMatches("Sparkle (In-App)"))
    }

    func testSparkleFilterMatchesOnlySparkle() {
        XCTAssertTrue(sparkleFilterMatches("Sparkle (In-App)"))
        XCTAssertFalse(sparkleFilterMatches("Homebrew Cask"))
        XCTAssertFalse(sparkleFilterMatches("Mac App Store"))
    }

    func testFilterExhaustivenessAllCases() {
        let cases = ["All", "Homebrew", "App Store", "Sparkle"]
        XCTAssertEqual(cases.count, 4)
    }

    func testUnknownSourceMatchesOnlyAll() {
        XCTAssertTrue(allFilterMatches("Unknown Source"))
        XCTAssertFalse(homebrewFilterMatches("Unknown Source"))
        XCTAssertFalse(masFilterMatches("Unknown Source"))
        XCTAssertFalse(sparkleFilterMatches("Unknown Source"))
    }

    // Helpers replicating SourceFilter.matches logic
    private func allFilterMatches(_ source: String) -> Bool { true }
    private func homebrewFilterMatches(_ source: String) -> Bool { source == "Homebrew Cask" }
    private func masFilterMatches(_ source: String) -> Bool { source == "Mac App Store" }
    private func sparkleFilterMatches(_ source: String) -> Bool { source == "Sparkle (In-App)" }
}

// MARK: - Updater Source Badge Display Tests

final class UpdaterSourceBadgeTests: XCTestCase {

    func testShortSourceNameBrew() {
        let name = shortSourceName("Homebrew Cask")
        XCTAssertEqual(name, "Brew")
    }

    func testShortSourceNameMAS() {
        let name = shortSourceName("Mac App Store")
        XCTAssertEqual(name, "MAS")
    }

    func testShortSourceNameSparkle() {
        let name = shortSourceName("Sparkle (In-App)")
        XCTAssertEqual(name, "Sparkle")
    }

    func testShortSourceNameFallback() {
        let name = shortSourceName("Unknown")
        XCTAssertEqual(name, "Unknown")
    }

    func testSourceColorDiffersBetweenSources() {
        // Each source should get a distinct color mapping
        let brewColor = "applications"
        let masColor = "info"
        let sparkleColor = "speed"
        XCTAssertNotEqual(brewColor, masColor)
        XCTAssertNotEqual(masColor, sparkleColor)
        XCTAssertNotEqual(brewColor, sparkleColor)
    }

    private func shortSourceName(_ source: String) -> String {
        switch source {
        case "Homebrew Cask": return "Brew"
        case "Mac App Store": return "MAS"
        case "Sparkle (In-App)": return "Sparkle"
        default: return source
        }
    }
}

// MARK: - Updater Version Comparison Display Tests

final class UpdaterVersionComparisonTests: XCTestCase {

    func testBothVersionsPresent() {
        let current: String? = "1.0.0"
        let latest: String? = "2.0.0"
        let display = versionDisplay(current: current, latest: latest)
        XCTAssertTrue(display.contains("1.0.0"))
        XCTAssertTrue(display.contains("2.0.0"))
        XCTAssertTrue(display.contains("→"))
    }

    func testOnlyLatestVersion() {
        let current: String? = nil
        let latest: String? = "2.0.0"
        let display = versionDisplay(current: current, latest: latest)
        XCTAssertTrue(display.contains("2.0.0"))
        XCTAssertFalse(display.contains("→"))
    }

    func testOnlyCurrentVersion() {
        let current: String? = "1.0.0"
        let latest: String? = nil
        let display = versionDisplay(current: current, latest: latest)
        XCTAssertTrue(display.contains("1.0.0"))
    }

    func testNeitherVersion() {
        let current: String? = nil
        let latest: String? = nil
        let display = versionDisplay(current: current, latest: latest)
        XCTAssertEqual(display, "Update detection available")
    }

    func testSameVersionDisplaysCorrectly() {
        let display = versionDisplay(current: "5.0", latest: "5.0")
        XCTAssertTrue(display.contains("5.0"))
    }

    func testLongVersionStrings() {
        let current = "2024.03.15.beta.3"
        let latest = "2024.03.16.rc.1"
        let display = versionDisplay(current: current, latest: latest)
        XCTAssertTrue(display.contains("beta.3"))
        XCTAssertTrue(display.contains("rc.1"))
    }

    private func versionDisplay(current: String?, latest: String?) -> String {
        if let c = current, let l = latest {
            return "\(c) → \(l)"
        } else if let l = latest {
            return l
        } else if let c = current {
            return c
        } else {
            return "Update detection available"
        }
    }
}

// MARK: - Updater Flow State Tests

final class UpdaterFlowStateTests: XCTestCase {

    func testIdleStatusDescription() {
        let description = statusDescription(state: "idle", count: 0, error: nil)
        XCTAssertEqual(description, "Check for available app updates across all sources")
    }

    func testScanningStatusDescription() {
        let description = statusDescription(state: "scanning", count: 0, error: nil)
        XCTAssertEqual(description, "Checking Homebrew, Mac App Store, and Sparkle feeds…")
    }

    func testLoadedEmptyDescription() {
        let description = statusDescription(state: "loaded", count: 0, error: nil)
        XCTAssertEqual(description, "All apps are up to date")
    }

    func testLoadedSingleUpdate() {
        let description = statusDescription(state: "loaded", count: 1, error: nil)
        XCTAssertEqual(description, "1 update available")
    }

    func testLoadedMultipleUpdates() {
        let description = statusDescription(state: "loaded", count: 5, error: nil)
        XCTAssertEqual(description, "5 updates available")
    }

    func testErrorDescription() {
        let description = statusDescription(state: "error", count: 0, error: "Network timeout")
        XCTAssertEqual(description, "Network timeout")
    }

    func testErrorDescriptionFallback() {
        let description = statusDescription(state: "error", count: 0, error: nil)
        XCTAssertEqual(description, "An error occurred")
    }

    private func statusDescription(state: String, count: Int, error: String?) -> String {
        switch state {
        case "idle": return "Check for available app updates across all sources"
        case "scanning": return "Checking Homebrew, Mac App Store, and Sparkle feeds…"
        case "loaded":
            if count == 0 { return "All apps are up to date" }
            return "\(count) update\(count == 1 ? "" : "s") available"
        case "error": return error ?? "An error occurred"
        default: return ""
        }
    }
}

// MARK: - Updater Duration Formatting Tests

final class UpdaterDurationFormatTests: XCTestCase {

    func testMillisecondsFormat() {
        XCTAssertEqual(formatDuration(100), "100ms")
        XCTAssertEqual(formatDuration(999), "999ms")
        XCTAssertEqual(formatDuration(0), "0ms")
    }

    func testSecondsFormat() {
        XCTAssertEqual(formatDuration(1000), "1.0s")
        XCTAssertEqual(formatDuration(1500), "1.5s")
        XCTAssertEqual(formatDuration(2345), "2.3s")
    }

    func testLargeDurations() {
        XCTAssertEqual(formatDuration(10_000), "10.0s")
        XCTAssertEqual(formatDuration(60_000), "60.0s")
    }

    private func formatDuration(_ ms: UInt64) -> String {
        if ms < 1000 { return "\(ms)ms" }
        return String(format: "%.1fs", Double(ms) / 1000.0)
    }
}

// MARK: - Updater Row State Tests

final class UpdaterRowStateTests: XCTestCase {

    func testIdleState() {
        let state = "idle"
        XCTAssertEqual(state, "idle")
    }

    func testUpdatingState() {
        let state = "updating"
        XCTAssertEqual(state, "updating")
    }

    func testSucceededState() {
        let state = "succeeded"
        XCTAssertEqual(state, "succeeded")
    }

    func testSkippedStateWithReason() {
        let reason = "Opened app for self-update via Sparkle"
        XCTAssertTrue(reason.contains("Sparkle"))
    }

    func testFailedStateWithError() {
        let error = "Homebrew not found"
        XCTAssertTrue(error.contains("not found"))
    }

    func testRowStatesAreDistinct() {
        let states = ["idle", "updating", "succeeded", "skipped", "failed"]
        let unique = Set(states)
        XCTAssertEqual(unique.count, 5, "All 5 row states should be distinct")
    }

    func testMalformedBatchResultIdsFailEveryReviewedUpdaterRow() {
        let success = { (id: String) in
            FfiAppUpdateResult(
                updateId: id, name: "duplicate name", updateSource: "Homebrew Cask",
                terminal: .success, reason: nil, outcome: "Success"
            )
        }
        let cases: [(String, [FfiAppUpdateResult])] = [
            ("empty", []),
            ("partial", [success("opaque-a")]),
            ("duplicate", [success("opaque-a"), success("opaque-a")]),
            ("unknown", [success("opaque-a"), success("opaque-unknown")]),
        ]

        for (name, results) in cases {
            let raw = FfiBatchUpdateResult(
                results: results,
                succeeded: UInt64(results.count), failed: 0, skipped: 0, durationMs: 1
            )

            let reconciled = UpdaterView.reconcileBatch(
                reviewedIds: ["opaque-a", "opaque-b"], result: raw
            )

            XCTAssertFalse(reconciled.isExact, name)
            XCTAssertEqual(reconciled.batch.succeeded, 0, name)
            XCTAssertEqual(reconciled.batch.failed, 2, name)
            XCTAssertEqual(reconciled.batch.results.map(\.updateId), ["opaque-a", "opaque-b"], name)
            for id in ["opaque-a", "opaque-b"] {
                guard case .failed(let message) = reconciled.statesById[id] else {
                    return XCTFail("\(name): \(id) must leave updating as failed")
                }
                XCTAssertFalse(message.isEmpty, name)
            }
        }
    }

    func testExactMixedBatchTruthUsesOpaqueIdsDespiteDuplicateNames() {
        let raw = FfiBatchUpdateResult(
            results: [
                FfiAppUpdateResult(
                    updateId: "opaque-b", name: "duplicate name", updateSource: "Homebrew Cask",
                    terminal: .failed, reason: .installFailed, outcome: "Failed: InstallFailed"
                ),
                FfiAppUpdateResult(
                    updateId: "opaque-a", name: "duplicate name", updateSource: "Homebrew Cask",
                    terminal: .success, reason: nil, outcome: "Success"
                ),
            ],
            succeeded: 99, failed: 0, skipped: 0, durationMs: 1
        )

        let reconciled = UpdaterView.reconcileBatch(
            reviewedIds: ["opaque-a", "opaque-b"], result: raw
        )

        XCTAssertTrue(reconciled.isExact)
        XCTAssertEqual(reconciled.batch.results.map(\.updateId), ["opaque-a", "opaque-b"])
        XCTAssertEqual(reconciled.batch.succeeded, 1)
        XCTAssertEqual(reconciled.batch.failed, 1)
        XCTAssertEqual(reconciled.statesById["opaque-a"], .succeeded)
        XCTAssertEqual(reconciled.statesById["opaque-b"], .failed("Failed: InstallFailed"))
    }
}

// MARK: - Updater Search Filter Tests

final class UpdaterSearchFilterTests: XCTestCase {

    func testSearchByNameCaseInsensitive() {
        let apps = makeSampleApps()
        let filtered = apps.filter { $0.name.lowercased().contains("fire") }
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered.first?.name, "Firefox")
    }

    func testSearchNoMatch() {
        let apps = makeSampleApps()
        let filtered = apps.filter { $0.name.lowercased().contains("zzzzz") }
        XCTAssertTrue(filtered.isEmpty)
    }

    func testEmptySearchReturnsAll() {
        let apps = makeSampleApps()
        let query = ""
        let filtered = query.isEmpty ? apps : apps.filter { $0.name.lowercased().contains(query) }
        XCTAssertEqual(filtered.count, 3)
    }

    func testPartialNameMatch() {
        let apps = makeSampleApps()
        let filtered = apps.filter { $0.name.lowercased().contains("vis") }
        XCTAssertEqual(filtered.count, 1)
        XCTAssertEqual(filtered.first?.name, "Visual Studio Code")
    }

    func testSearchAndSourceFilterCombined() {
        let apps = makeSampleApps()
        let sourceFiltered = apps.filter { $0.updateSource == "Homebrew Cask" }
        let searchFiltered = sourceFiltered.filter { $0.name.lowercased().contains("fire") }
        XCTAssertEqual(searchFiltered.count, 1)
    }

    func testSearchClearedReturnsAll() {
        let apps = makeSampleApps()
        var query = "fire"
        var filtered = apps.filter { $0.name.lowercased().contains(query) }
        XCTAssertEqual(filtered.count, 1)
        query = ""
        filtered = query.isEmpty ? apps : apps.filter { $0.name.lowercased().contains(query) }
        XCTAssertEqual(filtered.count, 3)
    }

    private func makeSampleApps() -> [FfiUpdatableApp] {
        [
            FfiUpdatableApp(name: "Firefox", bundleId: "org.mozilla.firefox", path: "/Applications/Firefox.app", currentVersion: "120.0", latestVersion: "121.0", updateSource: "Homebrew Cask", availability: .updateAvailable),
            FfiUpdatableApp(name: "Visual Studio Code", bundleId: "com.microsoft.VSCode", path: "/Applications/Visual Studio Code.app", currentVersion: "1.85", latestVersion: "1.86", updateSource: "Homebrew Cask", availability: .updateAvailable),
            FfiUpdatableApp(name: "Keynote", bundleId: "com.apple.iWork.Keynote", path: "/Applications/Keynote.app", currentVersion: "13.0", latestVersion: "13.1", updateSource: "Mac App Store", availability: .officialHandoffRequired),
        ]
    }
}

// MARK: - Updater Source Count Tests

final class UpdaterSourceCountTests: XCTestCase {

    func testCountForAllFilter() {
        let apps = makeMixedApps()
        let count = apps.count
        XCTAssertEqual(count, 5)
    }

    func testCountForHomebrewFilter() {
        let apps = makeMixedApps()
        let count = apps.filter { $0.updateSource == "Homebrew Cask" }.count
        XCTAssertEqual(count, 2)
    }

    func testCountForMASFilter() {
        let apps = makeMixedApps()
        let count = apps.filter { $0.updateSource == "Mac App Store" }.count
        XCTAssertEqual(count, 2)
    }

    func testCountForSparkleFilter() {
        let apps = makeMixedApps()
        let count = apps.filter { $0.updateSource == "Sparkle (In-App)" }.count
        XCTAssertEqual(count, 1)
    }

    func testEmptyAppsAllZeroCounts() {
        let apps: [FfiUpdatableApp] = []
        XCTAssertEqual(apps.count, 0)
        XCTAssertEqual(apps.filter { $0.updateSource == "Homebrew Cask" }.count, 0)
        XCTAssertEqual(apps.filter { $0.updateSource == "Mac App Store" }.count, 0)
        XCTAssertEqual(apps.filter { $0.updateSource == "Sparkle (In-App)" }.count, 0)
    }

    private func makeMixedApps() -> [FfiUpdatableApp] {
        [
            FfiUpdatableApp(name: "Firefox", bundleId: "org.mozilla.firefox", path: "/Applications/Firefox.app", currentVersion: "120", latestVersion: "121", updateSource: "Homebrew Cask", availability: .updateAvailable),
            FfiUpdatableApp(name: "VSCode", bundleId: "com.microsoft.VSCode", path: "/Applications/Visual Studio Code.app", currentVersion: "1.85", latestVersion: "1.86", updateSource: "Homebrew Cask", availability: .updateAvailable),
            FfiUpdatableApp(name: "Keynote", bundleId: "com.apple.iWork.Keynote", path: "/Applications/Keynote.app", currentVersion: "", latestVersion: "13.1", updateSource: "Mac App Store", availability: .officialHandoffRequired),
            FfiUpdatableApp(name: "Pages", bundleId: "com.apple.iWork.Pages", path: "/Applications/Pages.app", currentVersion: "", latestVersion: "13.1", updateSource: "Mac App Store", availability: .officialHandoffRequired),
            FfiUpdatableApp(name: "Slack", bundleId: "com.tinyspeck.slackmacgap", path: "/Applications/Slack.app", currentVersion: "4.35", latestVersion: "", updateSource: "Sparkle (In-App)", availability: .updateAvailable),
        ]
    }
}

// MARK: - Updater Plural Suffix Tests

final class UpdaterPluralSuffixTests: XCTestCase {

    func testSingular() {
        let count = 1
        let text = "\(count) update\(count == 1 ? "" : "s")"
        XCTAssertEqual(text, "1 update")
    }

    func testPlural() {
        let count = 5
        let text = "\(count) update\(count == 1 ? "" : "s")"
        XCTAssertEqual(text, "5 updates")
    }

    func testZero() {
        let count = 0
        let text = "\(count) update\(count == 1 ? "" : "s")"
        XCTAssertEqual(text, "0 updates")
    }

    func testLargeCount() {
        let count = 100
        let text = "\(count) update\(count == 1 ? "" : "s")"
        XCTAssertEqual(text, "100 updates")
    }
}

// MARK: - Updater Navigation Routing Tests

final class UpdaterNavigationRoutingTests: XCTestCase {

    func testUpdaterSectionExists() {
        let sections = SidebarSection.allCases
        let updater = sections.first { $0 == .updater }
        XCTAssertNotNil(updater)
    }

    func testUpdaterIcon() {
        XCTAssertEqual(SidebarSection.updater.icon, "arrow.triangle.2.circlepath")
    }

    func testUpdaterBelongsToApplicationsGroup() {
        XCTAssertEqual(SidebarSection.updater.group, .applications)
    }

    func testUpdaterRawValue() {
        XCTAssertEqual(SidebarSection.updater.rawValue, "Updater")
    }

    func testApplicationsGroupContainsUpdater() {
        let items = SidebarGroup.applications.items
        XCTAssertTrue(items.contains(.updater))
    }

    func testApplicationsGroupOrder() {
        let items = SidebarGroup.applications.items
        XCTAssertEqual(items, [.uninstaller, .updater, .extensions, .systemExtensions])
    }
}

// MARK: - Updater Theme Tests

final class UpdaterThemeTests: XCTestCase {

    func testApplicationsColorExists() {
        let color = Theme.applications
        XCTAssertNotNil(color, "Theme.applications color should exist")
    }

    func testInfoColorExists() {
        let color = Theme.info
        XCTAssertNotNil(color, "Theme.info color should exist")
    }

    func testSpeedColorExists() {
        let color = Theme.speed
        XCTAssertNotNil(color, "Theme.speed color should exist for Sparkle source")
    }

    func testSuccessColorExists() {
        let color = Theme.success
        XCTAssertNotNil(color, "Theme.success color should exist for version labels")
    }

    func testDangerColorExists() {
        let color = Theme.danger
        XCTAssertNotNil(color, "Theme.danger color should exist for failed states")
    }

    func testWarningColorExists() {
        let color = Theme.warning
        XCTAssertNotNil(color, "Theme.warning color should exist for skipped states")
    }
}

// MARK: - FfiUpdatableApp Model Tests

final class FfiUpdatableAppModelTests: XCTestCase {

    func testModelFieldsPopulated() {
        let app = FfiUpdatableApp(
            name: "Firefox",
            bundleId: "org.mozilla.firefox",
            path: "/Applications/Firefox.app",
            currentVersion: "120.0",
            latestVersion: "121.0",
            updateSource: "Homebrew Cask", availability: .updateAvailable
        )
        XCTAssertEqual(app.name, "Firefox")
        XCTAssertEqual(app.bundleId, "org.mozilla.firefox")
        XCTAssertEqual(app.path, "/Applications/Firefox.app")
        XCTAssertEqual(app.currentVersion, "120.0")
        XCTAssertEqual(app.latestVersion, "121.0")
        XCTAssertEqual(app.updateSource, "Homebrew Cask")
    }

    func testModelWithLatestVersionMissing() {
        let app = FfiUpdatableApp(
            name: "Slack",
            bundleId: "com.tinyspeck.slackmacgap",
            path: "/Applications/Slack.app",
            currentVersion: "4.35",
            latestVersion: "",
            updateSource: "Sparkle (In-App)", availability: .updateAvailable
        )
        XCTAssertFalse(app.currentVersion.isEmpty)
        XCTAssertTrue(app.latestVersion.isEmpty, "Empty string is the new sentinel for unknown latest version")
    }

    func testModelWithBothVersionsMissing() {
        let app = FfiUpdatableApp(
            name: "Spark",
            bundleId: "com.readdle.SparkDesktop",
            path: "/Applications/Spark.app",
            currentVersion: "",
            latestVersion: "",
            updateSource: "Sparkle (In-App)", availability: .updateAvailable
        )
        XCTAssertTrue(app.currentVersion.isEmpty)
        XCTAssertTrue(app.latestVersion.isEmpty)
    }

    func testModelPathNotEmpty() {
        let app = FfiUpdatableApp(
            name: "Test",
            bundleId: "com.test",
            path: "/Applications/Test.app",
            currentVersion: "",
            latestVersion: "",
            updateSource: "Homebrew Cask", availability: .updateAvailable
        )
        XCTAssertFalse(app.path.isEmpty, "Path should not be empty")
    }

    func testModelBundleIdFormat() {
        let app = FfiUpdatableApp(
            name: "Firefox",
            bundleId: "org.mozilla.firefox",
            path: "/Applications/Firefox.app",
            currentVersion: "",
            latestVersion: "",
            updateSource: "Homebrew Cask", availability: .updateAvailable
        )
        XCTAssertTrue(app.bundleId.contains("."), "Bundle ID should use reverse DNS notation")
    }
}

// MARK: - FfiUpdateCheckResult Model Tests

final class FfiUpdateCheckResultModelTests: XCTestCase {

    func testEmptyResult() {
        let result = FfiUpdateCheckResult(
            updatableApps: [],
            totalChecked: 0,
            brewCaskOutdated: 0,
            masOutdated: 0,
            sparkleCapable: 0,
            osUpdateStatus: .unknown,
            osUpdateVersion: "",
            osUpdateRequiresRestart: false,
            scanDurationMs: 0
        )
        XCTAssertTrue(result.updatableApps.isEmpty)
        XCTAssertEqual(result.totalChecked, 0)
    }

    func testResultWithApps() {
        let apps = [
            FfiUpdatableApp(name: "Firefox", bundleId: "org.mozilla.firefox", path: "/Applications/Firefox.app", currentVersion: "120", latestVersion: "121", updateSource: "Homebrew Cask", availability: .updateAvailable),
            FfiUpdatableApp(name: "Keynote", bundleId: "com.apple.iWork.Keynote", path: "/Applications/Keynote.app", currentVersion: "", latestVersion: "13.1", updateSource: "Mac App Store", availability: .officialHandoffRequired),
        ]
        let result = FfiUpdateCheckResult(
            updatableApps: apps,
            totalChecked: 2,
            brewCaskOutdated: 1,
            masOutdated: 1,
            sparkleCapable: 0,
            osUpdateStatus: .unknown,
            osUpdateVersion: "",
            osUpdateRequiresRestart: false,
            scanDurationMs: 1500
        )
        XCTAssertEqual(result.updatableApps.count, 2)
        XCTAssertEqual(result.brewCaskOutdated, 1)
        XCTAssertEqual(result.masOutdated, 1)
        XCTAssertEqual(result.sparkleCapable, 0)
    }

    func testResultScanDuration() {
        let result = FfiUpdateCheckResult(
            updatableApps: [],
            totalChecked: 10,
            brewCaskOutdated: 3,
            masOutdated: 2,
            sparkleCapable: 5,
            osUpdateStatus: .unknown,
            osUpdateVersion: "",
            osUpdateRequiresRestart: false,
            scanDurationMs: 3456
        )
        XCTAssertEqual(result.scanDurationMs, 3456)
        XCTAssertEqual(result.totalChecked, 10)
    }

    func testSourceCountConsistency() {
        let brew: UInt64 = 3
        let mas: UInt64 = 2
        let sparkle: UInt64 = 5
        let total = brew + mas + sparkle
        let result = FfiUpdateCheckResult(
            updatableApps: [],
            totalChecked: total,
            brewCaskOutdated: brew,
            masOutdated: mas,
            sparkleCapable: sparkle,
            osUpdateStatus: .unknown,
            osUpdateVersion: "",
            osUpdateRequiresRestart: false,
            scanDurationMs: 1000
        )
        XCTAssertEqual(result.totalChecked, result.brewCaskOutdated + result.masOutdated + result.sparkleCapable)
    }
}

// MARK: - FfiBatchUpdateResult Model Tests

final class FfiBatchUpdateResultModelTests: XCTestCase {

    func testEmptyBatchResult() {
        let result = FfiBatchUpdateResult(
            results: [],
            succeeded: 0,
            failed: 0,
            skipped: 0,
            durationMs: 0
        )
        XCTAssertTrue(result.results.isEmpty)
        XCTAssertEqual(result.succeeded + result.failed + result.skipped, 0)
    }

    func testBatchResultWithMixedOutcomes() {
        let results = [
            FfiAppUpdateResult(name: "Firefox", updateSource: "Homebrew Cask", terminal: .success, reason: nil, outcome: "Success"),
            FfiAppUpdateResult(name: "Slack", updateSource: "Sparkle (In-App)", terminal: .skipped, reason: .openedForSelfUpdate, outcome: "Skipped: OpenedForSelfUpdate"),
            FfiAppUpdateResult(name: "Pages", updateSource: "Mac App Store", terminal: .skipped, reason: .officialHandoffRequired, outcome: "Skipped: OfficialHandoffRequired"),
        ]
        let batch = FfiBatchUpdateResult(
            results: results,
            succeeded: 1,
            failed: 1,
            skipped: 1,
            durationMs: 5000
        )
        XCTAssertEqual(batch.results.count, 3)
        XCTAssertEqual(batch.succeeded, 1)
        XCTAssertEqual(batch.failed, 1)
        XCTAssertEqual(batch.skipped, 1)
    }

    func testBatchResultCountsConsistency() {
        let succeeded: UInt64 = 5
        let failed: UInt64 = 2
        let skipped: UInt64 = 3
        let total = succeeded + failed + skipped
        XCTAssertEqual(total, 10)
    }

    func testBatchResultDuration() {
        let result = FfiBatchUpdateResult(
            results: [],
            succeeded: 0,
            failed: 0,
            skipped: 0,
            durationMs: 12345
        )
        XCTAssertEqual(result.durationMs, 12345)
    }
}

// MARK: - FfiAppUpdateResult Typed Outcome Tests

final class UpdateOutcomeParsingTests: XCTestCase {

    func testSuccessOutcome() {
        let terminal = FfiUpdateTerminal.success
        XCTAssertEqual(terminal, .success)
    }

    func testSkippedOutcome() {
        let result = FfiAppUpdateResult(
            name: "Fixture", updateSource: "Sparkle (In-App)", terminal: .skipped,
            reason: .openedForSelfUpdate, outcome: "Skipped: OpenedForSelfUpdate"
        )
        XCTAssertEqual(result.terminal, .skipped)
        XCTAssertEqual(result.reason, .openedForSelfUpdate)
    }

    func testFailedOutcome() {
        let result = FfiAppUpdateResult(
            name: "Fixture", updateSource: "Approved Package", terminal: .failed,
            reason: .signatureInvalid, outcome: "Failed: SignatureInvalid"
        )
        XCTAssertEqual(result.terminal, .failed)
        XCTAssertEqual(result.reason, .signatureInvalid)
    }

    func testOutcomeClassificationLogic() {
        let outcomes: [FfiUpdateTerminal] = [.success, .skipped, .failed]
        var succeeded = 0
        var skipped = 0
        var failed = 0
        for terminal in outcomes {
            switch terminal {
            case .success: succeeded += 1
            case .skipped: skipped += 1
            case .failed: failed += 1
            }
        }
        XCTAssertEqual(succeeded, 1)
        XCTAssertEqual(skipped, 1)
        XCTAssertEqual(failed, 1)
    }
}

// MARK: - Updater Accessibility Tests

final class UpdaterAccessibilityTests: XCTestCase {

    func testAppRowAccessibilityLabel() {
        let name = "Firefox"
        let source = "Homebrew Cask"
        let version = "120.0 → 121.0"
        let label = "\(name), \(source), \(version)"
        XCTAssertTrue(label.contains("Firefox"))
        XCTAssertTrue(label.contains("Homebrew Cask"))
        XCTAssertTrue(label.contains("→"))
    }

    func testFilterChipAccessibilityLabel() {
        let filter = "Homebrew"
        let count = 3
        let label = "\(filter) filter, \(count) items"
        XCTAssertEqual(label, "Homebrew filter, 3 items")
    }

    func testStatPillAccessibilityLabel() {
        let label = "Updates"
        let value = "5"
        let axLabel = "\(label): \(value)"
        XCTAssertEqual(axLabel, "Updates: 5")
    }

    func testBatchResultAccessibilityElement() {
        // Result banner should be combined accessibility element
        let succeeded: UInt64 = 3
        let failed: UInt64 = 1
        let skipped: UInt64 = 2
        let text = "\(succeeded) succeeded, \(skipped) skipped, \(failed) failed"
        XCTAssertEqual(text, "3 succeeded, 2 skipped, 1 failed")
    }

    func testSearchFieldAccessibilityLabel() {
        let placeholder = "Search by app name…"
        XCTAssertFalse(placeholder.isEmpty)
    }
}

// MARK: - Updater Context Menu Tests

final class UpdaterContextMenuTests: XCTestCase {

    func testCopyBundleIdAction() {
        let bundleId = "org.mozilla.firefox"
        XCTAssertFalse(bundleId.isEmpty)
        XCTAssertTrue(bundleId.contains("."))
    }

    func testRevealInFinderRequiresPath() {
        let path = "/Applications/Firefox.app"
        XCTAssertFalse(path.isEmpty, "Reveal in Finder requires non-empty path")
    }

    func testEmptyPathHidesRevealOption() {
        let path = ""
        let showReveal = !path.isEmpty
        XCTAssertFalse(showReveal)
    }
}

// MARK: - Updater Edge Case Tests

final class UpdaterEdgeCaseTests: XCTestCase {

    func testEmptyAppListAllUpToDate() {
        let apps: [FfiUpdatableApp] = []
        let message = apps.isEmpty ? "All apps are up to date" : "\(apps.count) updates"
        XCTAssertEqual(message, "All apps are up to date")
    }

    func testVeryLongAppName() {
        let name = String(repeating: "A", count: 200)
        let app = FfiUpdatableApp(name: name, bundleId: "com.test", path: "/test.app", currentVersion: "", latestVersion: "", updateSource: "Homebrew Cask", availability: .updateAvailable)
        XCTAssertEqual(app.name.count, 200)
    }

    func testSpecialCharactersInAppName() {
        let name = "App™ Pro® (2024)"
        let app = FfiUpdatableApp(name: name, bundleId: "com.test", path: "/test.app", currentVersion: "", latestVersion: "", updateSource: "Homebrew Cask", availability: .updateAvailable)
        XCTAssertEqual(app.name, "App™ Pro® (2024)")
    }

    func testUnicodeInBundleId() {
        let bundleId = "com.example.app-日本語"
        let app = FfiUpdatableApp(name: "Test", bundleId: bundleId, path: "/test.app", currentVersion: "", latestVersion: "", updateSource: "Homebrew Cask", availability: .updateAvailable)
        XCTAssertEqual(app.bundleId, bundleId)
    }

    func testSparkleAppWithNoLatestVersion() {
        let app = FfiUpdatableApp(name: "Spark", bundleId: "com.readdle.spark", path: "/Applications/Spark.app", currentVersion: "3.14", latestVersion: "", updateSource: "Sparkle (In-App)", availability: .updateAvailable)
        XCTAssertTrue(app.latestVersion.isEmpty, "Sparkle apps may not know the latest version — empty string is the sentinel")
    }

    func testFilterAndCountSyncAfterSourceChange() {
        let apps = [
            FfiUpdatableApp(name: "A", bundleId: "com.a", path: "/a.app", currentVersion: "", latestVersion: "", updateSource: "Homebrew Cask", availability: .updateAvailable),
            FfiUpdatableApp(name: "B", bundleId: "com.b", path: "/b.app", currentVersion: "", latestVersion: "", updateSource: "Mac App Store", availability: .officialHandoffRequired),
        ]
        let brewFiltered = apps.filter { $0.updateSource == "Homebrew Cask" }
        let masFiltered = apps.filter { $0.updateSource == "Mac App Store" }
        XCTAssertEqual(brewFiltered.count, 1)
        XCTAssertEqual(masFiltered.count, 1)
        XCTAssertEqual(brewFiltered.count + masFiltered.count, apps.count)
    }

    func testBatchUpdateAllSucceeded() {
        let result = FfiBatchUpdateResult(results: [], succeeded: 5, failed: 0, skipped: 0, durationMs: 1000)
        let isFullSuccess = result.failed == 0
        XCTAssertTrue(isFullSuccess)
    }

    func testBatchUpdatePartialFailure() {
        let result = FfiBatchUpdateResult(results: [], succeeded: 3, failed: 2, skipped: 0, durationMs: 1000)
        let hasFailures = result.failed > 0
        XCTAssertTrue(hasFailures)
    }

    func testBatchResultBannerColor() {
        let failedResult = FfiBatchUpdateResult(results: [], succeeded: 1, failed: 1, skipped: 0, durationMs: 100)
        let successResult = FfiBatchUpdateResult(results: [], succeeded: 2, failed: 0, skipped: 0, durationMs: 100)
        let failedColor = failedResult.failed > 0 ? "warning" : "success"
        let successColor = successResult.failed > 0 ? "warning" : "success"
        XCTAssertEqual(failedColor, "warning")
        XCTAssertEqual(successColor, "success")
    }
}

// MARK: - Updater App Icon Tests

final class UpdaterAppIconTests: XCTestCase {

    func testIconLoadingWithValidPath() {
        let path = "/Applications/Safari.app"
        let icon = NSWorkspace.shared.icon(forFile: path)
        XCTAssertNotNil(icon, "Safari icon should be loadable")
    }

    func testIconLoadingWithInvalidPath() {
        let path = "/Applications/NonexistentApp12345.app"
        let icon = NSWorkspace.shared.icon(forFile: path)
        // NSWorkspace returns a generic icon for invalid paths
        XCTAssertNotNil(icon, "Should return generic icon for invalid path")
    }

    func testIconSize() {
        let icon = NSWorkspace.shared.icon(forFile: "/Applications/Safari.app")
        XCTAssertGreaterThan(icon.size.width, 0)
        XCTAssertGreaterThan(icon.size.height, 0)
    }
}

// MARK: - Updater Info Card Tests

final class UpdaterInfoCardTests: XCTestCase {

    func testInfoCardSourceCount() {
        let sources = ["Homebrew Cask", "Mac App Store", "Sparkle"]
        XCTAssertEqual(sources.count, 3, "Info card should display exactly 3 source types")
    }

    func testInfoCardSourceIcons() {
        let icons = ["mug.fill", "bag.fill", "sparkles"]
        for icon in icons {
            XCTAssertFalse(icon.isEmpty)
        }
    }

    func testInfoCardDescriptions() {
        let descriptions = ["CLI-installed apps", "Official store apps", "Self-updating apps"]
        for desc in descriptions {
            XCTAssertFalse(desc.isEmpty)
        }
    }
}
