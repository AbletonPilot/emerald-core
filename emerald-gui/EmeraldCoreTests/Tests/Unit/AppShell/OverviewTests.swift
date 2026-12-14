// Breakdown and disk bar cases adapted from Purge's OverviewBreakdownTests
// (https://github.com/jithin-sabu/purge-app, commit 7ef669531addc5e8992104895dac23949c2b685f).
// MIT License, Copyright (c) 2026 Jithin Sabu.

import SwiftUI
import XCTest
@preconcurrency import EmeraldRustFFI

@testable import EmeraldCore

final class OverviewBreakdownTests: XCTestCase {
    private let gb: Int64 = 1_000_000_000

    private func item(_ path: String, _ bytes: Int64) -> OverviewSizedItem {
        OverviewSizedItem(path: path, bytes: bytes)
    }

    func testUsedAndFreeComeFromTheVolume() {
        let breakdown = OverviewBreakdown(totalBytes: 500 * gb, freeBytes: 180 * gb, findings: [:])
        XCTAssertEqual(breakdown.usedBytes, 320 * gb)
        XCTAssertEqual(breakdown.everythingElseBytes, 320 * gb)
        XCTAssertTrue(breakdown.categoryBytes.isEmpty)
    }

    func testTheOneActionReviewsTheCategoryHoldingTheMostAfterOverlapsAreRemoved() {
        let breakdown = OverviewBreakdown(totalBytes: 500 * gb, freeBytes: 100 * gb, findings: [
            .systemJunk: [item("/Users/a/Library/Caches", 4 * gb)],
            // Larger before overlaps, but most of it is System Junk's folder.
            .largeFiles: [item("/Users/a/Library/Caches/big.bin", 3 * gb), item("/Users/a/Movies/a.mov", 2 * gb)],
            .duplicates: [],
        ])
        XCTAssertEqual(breakdown.largestCategory, .systemJunk)
        XCTAssertNil(OverviewBreakdown(totalBytes: 500 * gb, freeBytes: 100 * gb, findings: [.duplicates: []]).largestCategory)
    }

    func testEverythingElseIsUsedMinusWhatTheToolsSorted() {
        let breakdown = OverviewBreakdown(totalBytes: 500 * gb, freeBytes: 180 * gb, findings: [
            .systemJunk: [item("/Users/a/Library/Caches/com.x", 3 * gb)],
            .largeFiles: [item("/Users/a/Movies/trip.mov", 12 * gb)],
        ])
        XCTAssertEqual(breakdown.bytes(for: .systemJunk), 3 * gb)
        XCTAssertEqual(breakdown.bytes(for: .largeFiles), 12 * gb)
        XCTAssertEqual(breakdown.everythingElseBytes, 305 * gb)
    }

    func testAFileTwoToolsFindIsCountedOnceByTheFirst() {
        // A large file that is also an extra duplicate copy belongs to Large & Old Files.
        let breakdown = OverviewBreakdown(totalBytes: 500 * gb, freeBytes: 100 * gb, findings: [
            .largeFiles: [item("/Users/a/Movies/trip.mov", 4 * gb)],
            .duplicates: [item("/Users/a/Movies/trip.mov", 4 * gb), item("/Users/a/Desktop/b.zip", 1 * gb)],
        ])
        XCTAssertEqual(breakdown.bytes(for: .largeFiles), 4 * gb)
        XCTAssertEqual(breakdown.bytes(for: .duplicates), 1 * gb)
    }

    func testAFileInsideACountedFolderAddsNothing() {
        let breakdown = OverviewBreakdown(totalBytes: 500 * gb, freeBytes: 100 * gb, findings: [
            .devJunk: [item("/Users/a/Library/Developer/Xcode/DerivedData", 4 * gb)],
            .largeFiles: [item("/Users/a/Library/Developer/Xcode/DerivedData/big.o", 1 * gb)],
        ])
        XCTAssertEqual(breakdown.bytes(for: .largeFiles), 0)
    }

    func testAFolderLosesWhatAnEarlierCategoryCountedInsideIt() {
        let breakdown = OverviewBreakdown(totalBytes: 500 * gb, freeBytes: 100 * gb, findings: [
            .systemJunk: [item("/Users/a/Library/Caches/com.app/Cache", 3 * gb)],
            .applications: [item("/Users/a/Library/Caches/com.app", 5 * gb)],
        ])
        XCTAssertEqual(breakdown.bytes(for: .applications), 2 * gb)
    }

    func testSiblingPathsWithASharedPrefixDoNotOverlap() {
        let breakdown = OverviewBreakdown(totalBytes: 500 * gb, freeBytes: 100 * gb, findings: [
            .systemJunk: [item("/L/Caches/App", 1 * gb)],
            .applications: [item("/L/Caches/AppHelper", 2 * gb)],
        ])
        XCTAssertEqual(breakdown.bytes(for: .applications), 2 * gb)
    }

    func testVarAndPrivateVarAndTrailingSlashesAreOnePath() {
        let breakdown = OverviewBreakdown(totalBytes: 500 * gb, freeBytes: 100 * gb, findings: [
            .systemJunk: [item("/var/folders/x/", 2 * gb)],
            .devJunk: [item("/private/var/folders/x", 2 * gb)],
        ])
        XCTAssertEqual(breakdown.bytes(for: .systemJunk), 2 * gb)
        XCTAssertEqual(breakdown.bytes(for: .devJunk), 0)
    }

    func testFindingsNeverExceedTheUsedSpace() {
        // A scan of a folder on another volume must not overfill this disk's bar.
        let breakdown = OverviewBreakdown(totalBytes: 100 * gb, freeBytes: 90 * gb, findings: [
            .largeFiles: [item("/Volumes/External/movie.mov", 40 * gb)],
        ])
        XCTAssertEqual(breakdown.bytes(for: .largeFiles), 10 * gb)
        XCTAssertEqual(breakdown.everythingElseBytes, 0)
        XCTAssertEqual(breakdown.sortedBytes + breakdown.everythingElseBytes + breakdown.freeBytes, breakdown.totalBytes)
    }

    func testShareIsAFractionOfTheWholeDisk() {
        let breakdown = OverviewBreakdown(totalBytes: 400 * gb, freeBytes: 100 * gb, findings: [:])
        XCTAssertEqual(breakdown.share(of: 100 * gb), 0.25)
        XCTAssertEqual(breakdown.share(of: 800 * gb), 1)
    }
}

final class OverviewDiskBarTests: XCTestCase {
    /// The bar's frame is in place from the first frame; a new width (window resize or a restored
    /// window frame at launch) must not slide the segments in from the left.
    func testDiskBarAnimatesItsDataNotItsWidth() throws {
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Features/Overview/OverviewView.swift"), encoding: .utf8)
        XCTAssertFalse(source.contains("value: layout)"), "The geometry-driven layout must not be the animated value")
        XCTAssertTrue(source.contains("value: segments.map(\\.bytes))"), "Only a change in what was found animates")
        XCTAssertTrue(source.contains(".mask(alignment: .leading)"), "The fill is uncovered from the leading edge")
    }

    func testSmallSegmentsStayVisibleAndTheBarStillFits() {
        let widths = OverviewDiskBar.widths(for: [1, 1_000_000, 2], in: 400)
        XCTAssertTrue(widths.allSatisfy { $0 >= 4 })
        XCTAssertEqual(widths.reduce(0, +) + 2 * 2, 400, accuracy: 0.001)
    }

    func testAnEmptyDiskDrawsNothing() {
        XCTAssertTrue(OverviewDiskBar.widths(for: [], in: 400).isEmpty)
        XCTAssertEqual(OverviewDiskBar.widths(for: [0, 0], in: 400), [0, 0])
    }

    func testEmptySegmentsKeepTheirPlaceAtZeroWidth() {
        let layout = OverviewDiskBar.layout(for: [100, 0, 300], in: 402)
        XCTAssertEqual(layout.count, 3)
        XCTAssertEqual(layout[0], .init(x: 0, width: 100))
        XCTAssertEqual(layout[1].width, 0)
        XCTAssertEqual(layout[2].x, 102, accuracy: 0.001)
    }

    func testHoveringAGapPicksTheNearestSegment() {
        let layout = OverviewDiskBar.layout(for: [100, 0, 300], in: 402)
        XCTAssertEqual(OverviewDiskBar.segmentIndex(at: 50, in: layout), 0)
        XCTAssertEqual(OverviewDiskBar.segmentIndex(at: 250, in: layout), 2)
        XCTAssertEqual(OverviewDiskBar.segmentIndex(at: 100.5, in: layout), 0)
        XCTAssertEqual(OverviewDiskBar.segmentIndex(at: 101.5, in: layout), 2)
    }
}

@MainActor
final class OverviewNavigationTests: XCTestCase {
    func testOverviewIsTheFirstAreaAndTheLandingScreen() {
        XCTAssertEqual(ProductArea.allCases.first, .overview)
        let state = AppState(productBuildMode: .localReleaseCandidate)
        XCTAssertEqual(state.selectedProductArea, .overview)
    }

    func testEveryCategoryOpensAToolTheReleaseShows() {
        let state = AppState(productBuildMode: .localReleaseCandidate)
        for category in OverviewCategory.allCases {
            state.open(category.tool)
            XCTAssertEqual(state.selectedSection, category.tool, "\(category) must open its tool")
            XCTAssertEqual(state.selectedProductArea, ProductArea.containing(category.tool))
        }
    }

    /// After a scan the Overview's button opens the largest category's tool and asks it to scan
    /// the folder the figure came from again. Only the scan is asked for; nothing is selected.
    func testOpenAndScanAsksTheToolToScanTheFolderTheFigureCameFrom() {
        let state = AppState(productBuildMode: .localReleaseCandidate)
        state.updateOverview(.largeFiles, with: OverviewReport(
            items: [.init(grantID: "g1", folder: "Movies", name: "trip.mov", bytes: 7)], isPartial: false))
        XCTAssertEqual(state.overviewFindings[.largeFiles]?.grantID, "g1")

        state.openAndScan(.largeOldFiles, grantID: state.overviewFindings[.largeFiles]?.grantID)
        XCTAssertEqual(state.selectedSection, .largeOldFiles)
        XCTAssertEqual(state.scanHandoff?.tool, .largeOldFiles)
        XCTAssertEqual(state.scanHandoff?.grantID, "g1")
        let first = state.scanHandoff
        state.openAndScan(.largeOldFiles, grantID: "g1")
        XCTAssertNotEqual(state.scanHandoff, first, "a second request reaches a screen that stayed mounted")
    }

    /// Purge's two Overview actions (user decision 2026-11-19, item 7): Scan Everything is Quick
    /// Clean's scan and Clean Safe Items is Quick Clean with its one confirmation, named in every
    /// language; Smart Care is not brought back.
    func testTheOverviewsButtonsAreScanEverythingAndCleanSafeItems() throws {
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Features/Overview/OverviewView.swift"), encoding: .utf8)
        XCTAssertTrue(source.contains(".accessibilityIdentifier(\"overview.primaryAction\")"))
        XCTAssertTrue(source.contains(".accessibilityIdentifier(\"overview.cleanSafeItems\")"))
        XCTAssertTrue(source.contains("Task { await cleanSafeItems() }"))
        XCTAssertFalse(source.localizedCaseInsensitiveContains("smartCare"))
        for language in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let bundle = try XCTUnwrap(Bundle.main.path(forResource: language, ofType: "lproj").flatMap(Bundle.init(path:)))
            for key in ["overview.scanEverything", "overview.cleanSafeItems"] {
                XCTAssertNotEqual(bundle.localizedString(forKey: key, value: "missing", table: nil), "missing", "\(language) \(key)")
            }
        }
    }

    /// "Quick Clean" is no longer a name on screen: the Overview's card, the Scan Everything
    /// tooltip and the menu bar say Scan Everything, in every language.
    func testNoScreenNamesQuickCleanAnyMore() throws {
        let oldNames = ["en": "Quick Clean", "ko": "빠른 정리", "ja": "クイック整理", "zh-Hans": "快速清理",
                        "fr": "Nettoyage rapide", "de": "Schnell bereinigen", "es": "Limpieza rápida"]
        for (language, name) in oldNames {
            let bundle = try XCTUnwrap(Bundle.main.path(forResource: language, ofType: "lproj").flatMap(Bundle.init(path:)))
            for key in ["overview.hero.empty.detail", "overview.scanEverything.help"] {
                XCTAssertFalse(bundle.localizedString(forKey: key, value: nil, table: nil).contains(name), "\(language) \(key)")
            }
            XCTAssertEqual(bundle.localizedString(forKey: "quickClean.action", value: "gone", table: nil), "gone", language)
        }
        let menuBar = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Features/MenuBar/MenuBarView.swift"), encoding: .utf8)
        XCTAssertTrue(menuBar.contains("String(localized: \"overview.scanEverything\")"))
    }

    func testAnAreaRemembersItsToolWhileAnotherIsShown() {
        let state = AppState(productBuildMode: .development)
        state.open(.duplicates)
        state.selectProductArea(.cleanup)
        XCTAssertEqual(state.selectedTool(in: .files), .duplicates)
        XCTAssertEqual(state.selectedTool(in: .cleanup), state.selectedSection)
    }

    func testAReportJoinsItemsToTheirFolderAndAnEmptyResultClearsIt() {
        let state = AppState(productBuildMode: .development)
        state.updateOverview(.largeFiles, with: OverviewReport(
            items: [.init(grantID: "unknown-grant", folder: "Movies", name: "trip.mov", bytes: 7)],
            isPartial: true
        ))
        let finding = try? XCTUnwrap(state.overviewFindings[.largeFiles])
        XCTAssertEqual(finding?.count, 1)
        XCTAssertEqual(finding?.isPartial, true)
        // An unresolvable folder still gets a stable, folder-unique prefix so overlaps count.
        XCTAssertEqual(finding?.items.first?.path, "/emerald-grant/unknown-grant/Movies/trip.mov")
        XCTAssertEqual(finding?.items.first?.bytes, 7)

        state.updateOverview(.largeFiles, with: nil)
        XCTAssertNil(state.overviewFindings[.largeFiles])
    }

    private func withTemporaryDefaults(_ body: (UserDefaults) throws -> Void) rethrows {
        let name = IsolatedDefaults.suiteName("emerald.tests.overview")
        let defaults = UserDefaults(suiteName: name)!
        defer { IsolatedDefaults.remove(name) }
        try body(defaults)
    }

    func testTheNextLaunchShowsWhatWasFoundButNoPathOrName() throws {
        try withTemporaryDefaults { defaults in
            let store = OverviewSummaryStore(defaults: defaults)
            let first = AppState(productBuildMode: .development, overviewStore: store)
            first.updateOverview(.largeFiles, with: OverviewReport(
                items: [.init(grantID: "g1", folder: "Movies", name: "trip.mov", bytes: 7),
                        .init(grantID: "g1", folder: "Movies", name: "b.mov", bytes: 5)],
                isPartial: true
            ))

            let next = AppState(productBuildMode: .development, overviewStore: store)
            let previous = try XCTUnwrap(next.previousOverview[.largeFiles])
            XCTAssertEqual(previous.bytes, 12)
            XCTAssertEqual(previous.count, 2)
            XCTAssertTrue(previous.isPartial)
            XCTAssertTrue(next.overviewFindings.isEmpty, "an earlier launch is never a current result")
            let raw = String(decoding: try XCTUnwrap(defaults.data(forKey: OverviewSummaryStore.key)), as: UTF8.self)
            XCTAssertFalse(raw.contains("trip") || raw.contains("Movies") || raw.contains("g1"), raw)
        }
    }

    func testANewResultOrAClearedOneReplacesTheEarlierLaunch() throws {
        try withTemporaryDefaults { defaults in
            let store = OverviewSummaryStore(defaults: defaults)
            store.save([.duplicates: OverviewSummary(bytes: 9, count: 1, isPartial: false, completedAt: .distantPast),
                        .devJunk: OverviewSummary(bytes: 3, count: 1, isPartial: false, completedAt: .distantPast)])
            let state = AppState(productBuildMode: .development, overviewStore: store)
            state.updateOverview(.duplicates, with: nil)
            XCTAssertNil(state.previousOverview[.duplicates])
            XCTAssertEqual(store.load().keys.sorted { $0.rawValue < $1.rawValue }, [.devJunk])
        }
    }

    func testScreensResettingAsTheMainWindowClosesKeepWhatThisLaunchFound() throws {
        try withTemporaryDefaults { defaults in
            let store = OverviewSummaryStore(defaults: defaults)
            let state = AppState(productBuildMode: .development, overviewStore: store)
            let report = OverviewReport(items: [.init(grantID: "g", folder: "", name: "a", bytes: 4)], isPartial: false)
            state.updateOverview(.largeFiles, with: report)

            // Another window closing is not the end of the session: a reset still clears.
            let sheet = NSWindow()
            sheet.identifier = NSUserInterfaceItemIdentifier("settings")
            NotificationCenter.default.post(name: NSWindow.willCloseNotification, object: sheet)
            state.updateOverview(.largeFiles, with: nil)
            XCTAssertNil(store.load()[.largeFiles])

            state.updateOverview(.largeFiles, with: report)
            let main = NSWindow()
            main.identifier = NSUserInterfaceItemIdentifier("main")
            NotificationCenter.default.post(name: NSWindow.willCloseNotification, object: main)
            state.updateOverview(.largeFiles, with: nil)
            XCTAssertEqual(store.load()[.largeFiles]?.bytes, 4)
        }
    }

    func testADamagedRecordIsDroppedNotTrusted() {
        withTemporaryDefaults { defaults in
            let store = OverviewSummaryStore(defaults: defaults)
            defaults.set(Data("not json".utf8), forKey: OverviewSummaryStore.key)
            XCTAssertTrue(store.load().isEmpty)
            XCTAssertNil(defaults.data(forKey: OverviewSummaryStore.key))
            let negative = #"{"largeFiles":{"bytes":-1,"count":1,"isPartial":false,"completedAt":0}}"#
            defaults.set(Data(negative.utf8), forKey: OverviewSummaryStore.key)
            XCTAssertTrue(store.load().isEmpty)
        }
    }

    func testEveryWindowTitleMatchesTheSidebarNameInEveryLanguage() throws {
        let titleKeys = [
            "systemJunk": "systemJunk.title", "brokenPreferences": "brokenprefs.title",
            "malwareRemoval": "malware.title", "largeOldFiles": "largeOldFiles.title",
            "duplicates": "duplicates.title", "similarImages": "similarImages.title",
            "downloadsCleanup": "downloads.title", "installers": "installers.title",
            "screenshots": "screenshots.title",
        ]
        let resources = SourceContractResources.root.appendingPathComponent("EmeraldCore/Resources")
        for locale in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let data = try Data(contentsOf: resources.appendingPathComponent("\(locale).lproj/Localizable.strings"))
            let entries = try XCTUnwrap(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: String])
            for (tool, key) in titleKeys {
                XCTAssertEqual(entries[key], entries["sidebar.item.\(tool)"], "\(locale) \(tool)")
            }
        }
    }

    func testLargeFilesReviewButtonSaysTrashNotDeleteInEveryLanguage() throws {
        // Large Files only moves to Trash; VoiceOver read "Delete 1 selected file".
        let deleteWords = ["en": "Delete", "ko": "삭제", "ja": "削除", "zh-Hans": "删除", "fr": "Supprimer", "de": "löschen", "es": "Eliminar"]
        for (language, word) in deleteWords {
            let bundle = try XCTUnwrap(Bundle.main.path(forResource: language, ofType: "lproj").flatMap(Bundle.init(path:)))
            for key in ["largeOldFiles.deleteSelected", "largeOldFiles.a11y.deleteSelected"] {
                let text = bundle.localizedString(forKey: key, value: nil, table: nil)
                XCTAssertFalse(text.localizedCaseInsensitiveContains(word), "\(language) \(key): \(text)")
            }
        }
    }

    func testOneFileOrKeptItemIsSingularInEveryLanguageThatHasOne() throws {
        XCTAssertEqual(appCacheSummary(files: 1, size: 2_048), "1 file · \(UInt64(2_048).formattedBytes)")
        XCTAssertEqual(appCacheSummary(files: 3, size: 2_048), "3 files · \(UInt64(2_048).formattedBytes)")
        XCTAssertEqual(appCacheKept(1), "1 item stays (in use or app data)")
        XCTAssertEqual(appCacheKept(2), "2 items stay (in use or app data)")
        // Counts are grouped as everywhere else on screen ("10,134", not "10134").
        XCTAssertEqual(appCacheSummary(files: 2_501, size: 2_048), "2,501 files · \(UInt64(2_048).formattedBytes)")
        XCTAssertEqual(appCacheKept(1_200), "1,200 items stay (in use or app data)")
        XCTAssertEqual(SystemJunkResultsContent.filesCount(10_134), "10,134 files")
        for (language, one) in [("fr", "1 fichier · %@"), ("de", "1 Datei · %@"), ("es", "1 archivo · %@")] {
            let bundle = try XCTUnwrap(Bundle.main.path(forResource: language, ofType: "lproj").flatMap(Bundle.init(path:)))
            XCTAssertEqual(bundle.localizedString(forKey: "appcaches.summary.one", value: nil, table: nil), one, language)
        }
    }
}

final class ScanAnnouncementTests: XCTestCase {
    func testOnlyStateChangesThatMatterAreSpokenAndTheyNameTheTool() {
        XCTAssertNil(ScanAnnouncementPhase.idle.message(tool: "Duplicates"))
        for phase: ScanAnnouncementPhase in [.scanning, .finished(nil), .stopped, .failed, .cleaning, .cleaned] {
            let text = phase.message(tool: "Duplicates")
            XCTAssertEqual(text?.contains("Duplicates"), true, "\(phase)")
        }
        XCTAssertNotEqual(ScanAnnouncementPhase.scanning.message(tool: "X"), ScanAnnouncementPhase.stopped.message(tool: "X"))
    }

    func testAFinishedScanSaysWhatItFound() {
        let summary = String(format: String(localized: "a11y.scan.summary"), 13, UInt64(1_800_000_000).formattedBytes)
        let text = ScanAnnouncementPhase.finished(summary).message(tool: "Large & Old Files")
        XCTAssertEqual(text?.contains(summary), true)
        XCTAssertEqual(text?.contains("13"), true)
    }

    func testEveryMainToolAnnouncesItsScan() throws {
        let root = SourceContractResources.root.appendingPathComponent("EmeraldCore")
        for file in [
            "Components/ScanCleanFlowView.swift", "Features/Files/LargeOldFilesView.swift",
            "Features/Files/DuplicatesView.swift", "Features/Files/SimilarImagesView.swift",
            "Features/Files/SpaceLensView.swift", "Features/Files/DownloadsCleanupView.swift",
            "Features/Protection/MalwareRemovalView.swift",
            "Features/Cleanup/MailAttachmentsView.swift", "Features/Cleanup/DevJunkView.swift",
            "Features/Cleanup/BrokenPreferencesView.swift",
        ] {
            let source = try String(contentsOf: root.appendingPathComponent(file), encoding: .utf8)
            XCTAssertTrue(source.contains(".announcesScan("), file)
        }
    }
}

final class OverviewRelativeTimeTests: XCTestCase {
    func testAFindingNewerThanTheTimelineClockNeverReadsAsTheFuture() throws {
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Features/Overview/OverviewView.swift"), encoding: .utf8)
        XCTAssertTrue(source.contains("relativeTo: max(now, finding.completedAt)"))
        let formatter = RelativeDateTimeFormatter()
        formatter.dateTimeStyle = .named
        formatter.locale = Locale(identifier: "en_US")
        let completed = Date()
        let text = formatter.localizedString(for: completed, relativeTo: max(completed.addingTimeInterval(-30), completed))
        XCTAssertFalse(text.hasPrefix("in "), text)
    }
}

/// Quick Clean: only "Safe to clean" items that come back by themselves, nothing selected until
/// its one button, one confirmation that deletes at once, and a running app's cache left out.
@MainActor
final class QuickCleanModelTests: XCTestCase {
    nonisolated private static func receipt(_ ids: [String]) -> FfiSystemJunkCleanupResult {
        FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(filesDeleted: UInt64(ids.count), plannedFiles: UInt64(ids.count),
                isDryRun: false, bytesFreed: 10 * UInt64(ids.count), logicalBytesRemoved: 10 * UInt64(ids.count),
                availableCapacityDelta: 0, availableCapacityMeasured: false, bytesReadyToReclaim: 0,
                mode: .permanentDelete, errors: [], durationSecs: 0.01),
            terminal: .completed, failedFiles: 0, notAttemptedFiles: 0, failureReason: nil)
    }

    private final class Junk: SelectedSystemJunkAccessService, @unchecked Sendable {
        var cleanups: [(ids: [String], trash: [String])] = []
        /// Cache folders in place of the default four, 10 bytes each unless sized here.
        var owners: [String]?
        var sizes: [String: UInt64] = [:]
        /// How the cleanup ends: a stop deletes the first item and leaves the rest.
        var stops = false
        func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
            FfiDeletionPolicy(defaultMode: .permanentDelete, allowedModes: [.permanentDelete, .trash],
                              requiresExplicitSelection: true, requiresDestructiveConfirmation: true)
        }
        func scan(grantID: String, callback: FfiProgressCallback,
                  cancelToken: CancellationToken) async throws -> FfiSystemJunkReview {
            func item(_ owner: String, _ size: UInt64, _ category: FfiSystemJunkCategory = .userCache) -> FfiSystemJunkItem {
                let root = category == .userCache ? "Caches" : "Logs"
                return FfiSystemJunkItem(candidateId: "sj-" + (owner.isEmpty ? root : owner), displayName: owner.isEmpty ? root : owner,
                    locationLabel: root, size: size, category: category, defaultSelected: false, ownerFolder: owner,
                    relativeLocation: owner.isEmpty ? root : root + "/" + owner, fileCount: 3)
            }
            return FfiSystemJunkReview(items: owners.map { $0.map { item($0, sizes[$0] ?? 10) } } ?? [
                item("com.spotify.client", 100),       // Safe to clean
                item("com.example.never-listed", 50),  // unknown: Check first
                item("org.mozilla.firefox", 70),       // safe, but running
                item("", 5, .userLog),                 // logs: safe
            ], totalSize: 225, coverage: FfiStorageCoverage(terminal: .completed, issueReasons: [],
                reviewedEntries: 4, unavailableEntries: 0, skippedEntries: 0), cleanupAvailable: true)
        }
        func cleanupWithProgress(grantID: String, candidateIDs: [String], trashCandidateIDs: [String],
                                 callback: FfiProgressCallback,
                                 cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
            cleanups.append((candidateIDs, trashCandidateIDs))
            guard stops else { return QuickCleanModelTests.receipt(candidateIDs) }
            var receipt = QuickCleanModelTests.receipt(candidateIDs)
            receipt.summary.filesDeleted = 1
            receipt.terminal = .cancelled
            receipt.notAttemptedFiles = UInt64(candidateIDs.count - 1)
            return receipt
        }
        func cleanup(grantID: String, candidateIDs: [String], options: FfiCleanupOptions,
                     feature: FfiFeature) async throws -> FfiCleanupResult {
            throw FileAccessError.denied
        }
    }

    private final class Dev: SelectedDevJunkAccessService, @unchecked Sendable {
        var missing: Set<String> = []
        var cleanups: [(review: String, ids: [String], trash: [String])] = []
        func scan(grantID: String, externalCategory: String?, callback: FfiProgressCallback,
                  cancelToken: CancellationToken) async throws -> FfiSelectedDevJunkReview {
            if missing.contains(grantID) { throw FileAccessError.volumeUnavailable }
            let items: [FfiSelectedDevJunkItem] = switch externalCategory {
            case nil:
                [FfiSelectedDevJunkItem(candidateId: "dd", displayName: "DerivedData", locationLabel: "Developer/Xcode",
                                        size: 300, categoryId: "xcode-derived-data", fileCount: 9)]
            case "gradle-cache":  // Check first
                [FfiSelectedDevJunkItem(candidateId: "gradle", displayName: "caches", locationLabel: "",
                                        size: 40, categoryId: "gradle-cache", fileCount: 2)]
            default:
                [FfiSelectedDevJunkItem(candidateId: "npm", displayName: "_cacache", locationLabel: "",
                                        size: 20, categoryId: "npm-cache", fileCount: 4)]
            }
            return FfiSelectedDevJunkReview(reviewId: "review-" + grantID, items: items,
                totalSize: items.reduce(0) { $0 + $1.size },
                coverage: FfiStorageCoverage(terminal: .completed, issueReasons: [], reviewedEntries: 2,
                                             unavailableEntries: 0, skippedEntries: 0), cleanupAvailable: true)
        }
        func cleanup(grantID: String, reviewID: String, candidateIDs: [String], trashCandidateIDs: [String],
                     callback: FfiProgressCallback,
                     cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
            cleanups.append((reviewID, candidateIDs, trashCandidateIDs))
            return QuickCleanModelTests.receipt(candidateIDs)
        }
    }

    private var running: Set<String> = ["org.mozilla.firefox"]
    private let scopes = [DevJunkScope(grantID: "library", externalCategory: nil),
                          DevJunkScope(grantID: "home/.npm/_cacache", externalCategory: "npm-cache", optional: true),
                          DevJunkScope(grantID: "home/.gradle/caches", externalCategory: "gradle-cache", optional: true)]

    private func model(_ junk: Junk, _ dev: Dev) -> QuickCleanModel {
        QuickCleanModel(systemJunk: junk, devJunk: dev, appInfo: { [unowned self] owner in
            owner.contains(".") ? AppCacheGrouping.AppInfo(name: owner, isRunning: running.contains(owner)) : nil
        }, runningTool: { _ in nil })
    }

    /// Clean Safe Items scans, then asks; if the person moved to another tool meanwhile, the
    /// result waits on the Overview and no sheet opens over that tool.
    func testCleanSafeItemsAsksOnlyWhileTheOverviewIsShown() async {
        let quickClean = model(Junk(), Dev())
        await quickClean.scan(libraryGrantID: "library", devScopes: scopes)
        quickClean.requestClean(whenShown: false)
        XCTAssertNil(quickClean.confirmation)
        XCTAssertEqual(quickClean.phase, .ready)
        quickClean.requestClean(whenShown: true)
        XCTAssertNotNil(quickClean.confirmation)
    }

    /// Scan Everything fills the Overview's System Junk and Developer Junk rows the way the
    /// tools' own scans do (all they found, and what is safe to clean); a cleanup clears them,
    /// as the tools' cleanups do.
    func testTheScanFillsTheSystemJunkAndDevJunkRowsAndACleanupClearsThem() async throws {
        let quickClean = model(Junk(), Dev())
        var reports: [OverviewCategory: OverviewReport?] = [:]
        quickClean.onOverviewReport = { reports[$0] = $1 }
        await quickClean.scan(libraryGrantID: "library", devScopes: scopes)

        let junk = try XCTUnwrap(reports[.systemJunk] ?? nil)
        XCTAssertEqual(junk.items.count, 4, "Check first and the running app's cache count as found")
        XCTAssertEqual(junk.items.reduce(0) { $0 + $1.bytes }, 225)
        XCTAssertEqual(junk.safeBytes, 105, "the unknown folder and the running app are Check first")
        let dev = try XCTUnwrap(reports[.devJunk] ?? nil)
        XCTAssertEqual(dev.items.count, 3)
        XCTAssertEqual(dev.safeBytes, 320, "Gradle is Check first")

        quickClean.requestClean()
        await quickClean.execute(confirmationID: try XCTUnwrap(quickClean.confirmation).id)
        XCTAssertEqual(reports.count, 2)
        XCTAssertTrue(reports.values.allSatisfy { $0 == nil }, "what was found is no longer there")
    }

    func testOnlySafeItemsAreCountedAndARunningAppIsSkipped() async {
        let dev = Dev()
        dev.missing = ["home/.gradle/caches"]
        let quickClean = model(Junk(), dev)
        await quickClean.scan(libraryGrantID: "library", devScopes: scopes)

        XCTAssertEqual(quickClean.phase, .ready)
        XCTAssertEqual(quickClean.categories.map(\.kind), [.appCaches, .appLogs, .developer])
        XCTAssertEqual(quickClean.categories.map(\.bytes), [100, 5, 320], "Check first and running left out")
        XCTAssertEqual(quickClean.total, 425)
        XCTAssertEqual(quickClean.skipped.map(\.name), ["org.mozilla.firefox"])
        XCTAssertEqual(quickClean.skipped.first?.bytes, 70)
        XCTAssertTrue(quickClean.failures.isEmpty, "a missing home cache folder is nothing to scan")
        XCTAssertNil(quickClean.confirmation, "nothing is selected until Clean Safe Items")
    }

    func testTheOneConfirmationDeletesAtOnceAndCleansOnlyTheSafeItems() async throws {
        let junk = Junk(), dev = Dev()
        let quickClean = model(junk, dev)
        await quickClean.scan(libraryGrantID: "library", devScopes: scopes)
        quickClean.requestClean()
        let confirmation = try XCTUnwrap(quickClean.confirmation)
        XCTAssertEqual(confirmation.items.map(\.id), ["appCaches", "appLogs", "developer"])
        XCTAssertEqual(confirmation.count, 4, "the rows chosen, as the receipt counts them, not the 3 categories")
        XCTAssertTrue(confirmation.deletesAtOnce)
        XCTAssertFalse(confirmation.movesToTrash)
        XCTAssertEqual(confirmation.logicalBytes, quickClean.total)

        await quickClean.execute(confirmationID: confirmation.id)

        XCTAssertEqual(junk.cleanups.map(\.ids), [["sj-com.spotify.client", "sj-Logs"]])
        XCTAssertEqual(junk.cleanups.map(\.trash), [[]])
        XCTAssertEqual(dev.cleanups.map(\.ids), [["dd"], ["npm"]], "Check first developer caches stay")
        XCTAssertTrue(dev.cleanups.allSatisfy { $0.trash.isEmpty })
        XCTAssertEqual(quickClean.phase, .done)
        XCTAssertEqual(quickClean.summary?.mode, .permanentDelete)
        XCTAssertEqual(quickClean.summary?.filesDeleted, 4)
    }

    func testAnAppStartedAfterTheScanIsLeftOutAtCleanup() async throws {
        let junk = Junk(), dev = Dev()
        let quickClean = model(junk, dev)
        await quickClean.scan(libraryGrantID: "library", devScopes: [scopes[0]])
        quickClean.requestClean()
        let confirmation = try XCTUnwrap(quickClean.confirmation)
        running.insert("com.spotify.client")

        await quickClean.execute(confirmationID: confirmation.id)

        XCTAssertEqual(junk.cleanups.map(\.ids), [["sj-Logs"]])
        XCTAssertTrue(quickClean.skipped.map(\.name).contains("com.spotify.client"))
    }

    /// Chrome keeps its cache in "Google": a browser started after the scan is found through the
    /// catalog's bundle IDs and left out at cleanup.
    func testABrowserStartedAfterTheScanIsLeftOutThoughItsFolderIsNamedAfterIt() async throws {
        let junk = Junk(), dev = Dev()
        junk.owners = ["Google", "com.spotify.client"]
        let quickClean = model(junk, dev)
        await quickClean.scan(libraryGrantID: "library", devScopes: [scopes[0]])
        XCTAssertTrue(quickClean.skipped.isEmpty)
        quickClean.requestClean()
        let confirmation = try XCTUnwrap(quickClean.confirmation)
        running.insert("com.google.Chrome")

        await quickClean.execute(confirmationID: confirmation.id)

        XCTAssertEqual(junk.cleanups.map(\.ids), [["sj-com.spotify.client"]])
        XCTAssertEqual(quickClean.skipped.count, 1)
    }

    /// The receipt also says what was left out because its app started after the scan.
    func testTheReceiptListsWhatWasSkippedBecauseItsAppStarted() async throws {
        let junk = Junk(), dev = Dev()
        junk.owners = ["com.spotify.client", "com.raycast.macos"]
        let quickClean = model(junk, dev)
        await quickClean.scan(libraryGrantID: "library", devScopes: [scopes[0]])
        quickClean.requestClean()
        let confirmation = try XCTUnwrap(quickClean.confirmation)
        running.insert("com.spotify.client")
        await quickClean.execute(confirmationID: confirmation.id)
        XCTAssertEqual(quickClean.phase, .done)

        let attributes = ["AXManualAccessibility", "AXEnhancedUserInterface"].map { NSAccessibility.Attribute(rawValue: $0) }
        let previous = attributes.map { NSApp.accessibilityAttributeValue($0) }
        for attribute in attributes { NSApp.accessibilitySetValue(true, forAttribute: attribute) }
        defer { for (attribute, value) in zip(attributes, previous) { NSApp.accessibilitySetValue(value, forAttribute: attribute) } }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 900, height: 700), styleMask: [.titled],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        window.contentView = NSHostingView(rootView: QuickCleanSection(model: quickClean))
        window.makeKeyAndOrderFront(nil)
        window.contentView?.layoutSubtreeIfNeeded()
        func attr(_ object: NSObject, _ name: String) -> Any? {
            let selector = NSSelectorFromString(name)
            return object.responds(to: selector) ? object.perform(selector)?.takeUnretainedValue() : nil
        }
        func all(_ object: NSObject, _ depth: Int = 0) -> [NSObject] {
            guard depth < 25 else { return [] }
            return [object] + ((attr(object, "accessibilityChildren") as? [NSObject]) ?? []).flatMap { all($0, depth + 1) }
        }
        let ids = all(try XCTUnwrap(window.contentView)).compactMap { attr($0, "accessibilityIdentifier") as? String }
        XCTAssertTrue(ids.contains("cleanupResult"), "the receipt shows: \(ids)")
        XCTAssertTrue(ids.contains("quickClean.skipped"), "and under it what was skipped: \(ids)")
    }

    /// A stop ends the run before the next folder; what was never sent counts as not attempted,
    /// in the same unit as the rows the confirmation showed.
    func testAStopLeavesTheLaterFoldersNotAttemptedAndCounted() async throws {
        let junk = Junk(), dev = Dev()
        junk.stops = true
        let quickClean = model(junk, dev)
        await quickClean.scan(libraryGrantID: "library", devScopes: Array(scopes.prefix(2)))
        quickClean.requestClean()
        await quickClean.execute(confirmationID: try XCTUnwrap(quickClean.confirmation).id)

        XCTAssertTrue(dev.cleanups.isEmpty, "nothing after the stop")
        let summary = try XCTUnwrap(quickClean.summary)
        XCTAssertEqual(summary.controlledOutcome?.terminal, .cancelled)
        XCTAssertEqual(summary.filesDeleted, 1)
        XCTAssertEqual(summary.plannedFiles, 4, "2 System Junk rows + DerivedData + npm")
        XCTAssertEqual(summary.controlledOutcome?.notAttemptedFiles, 3)
    }

    /// "Skipped — the app is running" lists only what Quick Clean would have cleaned: a running
    /// app's Check first cache, or an empty folder, is not news.
    func testOnlyWhatWouldHaveBeenCleanedIsListedAsSkipped() async {
        let junk = Junk(), dev = Dev()
        junk.owners = ["com.spotify.client", "com.example.never-listed", "com.raycast.macos"]
        junk.sizes = ["com.raycast.macos": 0]
        running = ["com.spotify.client", "com.example.never-listed", "com.raycast.macos"]
        let quickClean = model(junk, dev)
        await quickClean.scan(libraryGrantID: "library", devScopes: [scopes[0]])
        XCTAssertEqual(quickClean.skipped.map(\.name), ["com.spotify.client"])
    }

    func testNothingRunsWithoutTheConfirmationItShowed() async {
        let junk = Junk(), dev = Dev()
        let quickClean = model(junk, dev)
        await quickClean.scan(libraryGrantID: "library", devScopes: [scopes[0]])
        await quickClean.execute(confirmationID: UUID())
        XCTAssertTrue(junk.cleanups.isEmpty)
        XCTAssertTrue(dev.cleanups.isEmpty)
        XCTAssertEqual(quickClean.phase, .ready)
    }
}

// MARK: - Purge's Overview list (2026-11-19)

/// The Overview reads like Purge's: the cache tools say what is safe to clean (the others already
/// say "Review first"), and the rest of the disk is Everything else, Purgeable (from 1 GB) and Free.
final class OverviewPurgeListTests: XCTestCase {
    func testTheCacheRowsSayWhatIsSafeToClean() {
        XCTAssertEqual(OverviewCategory.safeLine(4_000_000_000), "4 GB safe to clean")
        XCTAssertEqual(OverviewCategory.safeLine(0), "Nothing safe to clean")
    }

    func testPurgeableShowsFromOneGigabyteAndFreeIsWhatIsLeft() {
        let breakdown = OverviewBreakdown(totalBytes: 100_000_000_000, freeBytes: 40_000_000_000, findings: [:])
        XCTAssertNil(breakdown.restOfDisk(purgeable: 900_000_000).purgeable)
        XCTAssertEqual(breakdown.restOfDisk(purgeable: 900_000_000).free, 40_000_000_000)
        XCTAssertEqual(breakdown.restOfDisk(purgeable: 5_000_000_000).purgeable, 5_000_000_000)
        XCTAssertEqual(breakdown.restOfDisk(purgeable: 5_000_000_000).free, 35_000_000_000)
        XCTAssertEqual(breakdown.restOfDisk(purgeable: 90_000_000_000).purgeable, 40_000_000_000, "never more than the free space")
    }
}

/// Stage45 (12/1 defect 2-7). User decision 12/14: the Overview names, icons and colours each tool
/// as the sidebar does ("사이드바 색으로 통일"); AI Workspace is one of its categories and a file two
/// tools find is counted once.
@MainActor
final class OverviewToolIdentityTests: XCTestCase {
    func testOverviewNamesIconsAndColoursEachToolAsTheSidebarDoes() {
        for category in OverviewCategory.allCases {
            let tool = category.tool
            let color = (ProductArea.containing(tool) ?? .overview).tileColor
            XCTAssertEqual(category.title, tool.windowTitle, "\(category) name")
            XCTAssertEqual(category.symbol, tool.sidebarIcon, "\(category) icon")
            XCTAssertEqual(Theme.Chart.color(category), color, "\(category) bar segment")
            XCTAssertEqual(Theme.Chart.tile(category), color, "\(category) row icon")
        }
    }

    func testAiWorkspaceIsAnOverviewCategoryAndAFileTwoToolsFindCountsOnce() throws {
        let aiWorkspace = try XCTUnwrap(OverviewCategory(rawValue: "aiWorkspace"), "AI Workspace is in the Overview")
        XCTAssertEqual(aiWorkspace.tool, .aiWorkspace)
        let rollout = "/Users/demo/.codex/sessions/2026/12/01/rollout-a.jsonl"
        let breakdown = OverviewBreakdown(totalBytes: 500_000_000_000, freeBytes: 100_000_000_000, findings: [
            .largeFiles: [OverviewSizedItem(path: rollout, bytes: 2_000_000_000),
                          OverviewSizedItem(path: "/Users/demo/Movies/a.mov", bytes: 6_000_000_000)],
            aiWorkspace: [OverviewSizedItem(path: rollout, bytes: 2_000_000_000)],
        ])
        XCTAssertEqual(breakdown.sortedBytes, 8_000_000_000, "the Codex session Large Files also lists counts once")
    }
}
