import AppKit
import SwiftUI
import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction coverage for ``ApplicationsViewModel``.
///
/// Covers: header overview load, list filter / sort, single-app
/// update + uninstall paths (success and failure), bulk-select
/// helpers, bulk update + bulk uninstall, preview-aware confirmation
/// message rendering, and the ``ApplicationsViewModel/FeedbackEvent``
/// surface the view bridges into `appState.feedback`.
@MainActor
final class ApplicationsViewModelTests: XCTestCase {

    /// A size nobody measured is not 0 bytes: Firefox's related data read "1 file, 0 bytes".
    func testRelatedDataSizeSaysWhatIsUnknown() {
        func file(_ size: UInt64?) -> FfiApplicationRelatedFile {
            FfiApplicationRelatedFile(candidateId: UUID().uuidString, appInventoryId: "app", sourceAuthorityId: "grant",
                                      safeName: "item", locationLabel: "Cache", logicalSize: size,
                                      classification: .ambiguous, evidenceStrength: .weak, attributionReason: "",
                                      access: .partial, isDirectory: true, trashEligible: false)
        }
        XCTAssertEqual(ApplicationRelatedSize.text([file(nil)]), "size unknown")
        XCTAssertEqual(ApplicationRelatedSize.text([file(1_000_000), file(nil)]), "at least 1 MB")
        XCTAssertEqual(ApplicationRelatedSize.text([file(1_000_000), file(2_000_000)]), "3 MB")
    }

    func testHostedInventorySearchAndSortHaveUnambiguousAccessibleNames() async throws {
        let vm = ApplicationsViewModel.makeUITestFixture()
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
        let window = hostApplicationsView(AllAppsTabView(vm: vm).environment(state),
                                          size: NSSize(width: 820, height: 430), appearance: .aqua)
        await Task.yield()
        let search = try XCTUnwrap(hostedElement("applications.inventory.search", window))
        let sort = try XCTUnwrap(hostedElement("applications.inventory.sort", window))
        XCTAssertEqual(hostedAttribute(search, "accessibilityLabel") as? String,
                       String(localized: "applications.search.placeholder"))
        XCTAssertEqual(hostedAttribute(sort, "accessibilityLabel") as? String,
                       String(localized: "applications.sort"))
    }

    func testHostedDetailAccessibilityLight() async throws {
        try await assertHostedDetailAccessibility(appearance: .aqua)
    }

    func testHostedDetailAccessibilityDark() async throws {
        try await assertHostedDetailAccessibility(appearance: .darkAqua)
    }

    func testHostedDetailPrimaryTaskVisibleWithoutMetadataScroll() async throws {
        var app = makeApp(bundleId: "com.example.review", name: "Review fixture", isAppStore: true)
        app.path = "Applications"
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine())
        vm.apps = [app]
        vm.requestDetail(app)
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            let window = hostApplicationsView(HostedRelatedDetail(app: app, vm: vm).environment(state),
                                              size: NSSize(width: 560, height: 520), appearance: appearance)
            await Task.yield()
            try assertHostedControlsFit([
                "applications.related.scan.\(app.inventoryId)"
            ], window)
            let done = try XCTUnwrap(window.initialFirstResponder as? ApplicationDetailDoneButton.DoneButton)
            XCTAssertEqual(done.accessibilityIdentifier(), "applications.detail.done")
            XCTAssertTrue(window.contentView!.bounds.contains(done.convert(done.bounds, to: window.contentView)))
            XCTAssertNil(vm.relatedScan, "Presenting a detail must not start a scan")
            XCTAssertNil(vm.relatedReviewSnapshot)
            attachApplicationsView(window, "detail-primary-task-\(appearance.rawValue)")
        }
    }

    private func assertHostedDetailAccessibility(appearance: NSAppearance.Name) async throws {
        var app = makeApp(bundleId: "com.example.review", name: "Review fixture", isAppStore: true)
        app.path = "Applications" // Public inventory location is a safe label, not a raw path.
        let scan = reviewFixture(app: app)
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
            relatedAccess: FixtureRelatedAccess(result: scan))
        vm.apps = [app]
        vm.requestDetail(app)
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
        let window = hostApplicationsView(HostedRelatedDetail(app: app, vm: vm).environment(state),
                                          size: NSSize(width: 640, height: 660), appearance: appearance)
        await Task.yield()
        let done = try XCTUnwrap(window.initialFirstResponder as? ApplicationDetailDoneButton.DoneButton)
        XCTAssertEqual(done.accessibilityIdentifier(), "applications.detail.done")
        XCTAssertEqual(done.accessibilityLabel(), String(localized: "appDetail.action.done"))
        XCTAssertEqual(done.keyEquivalent, "\r")
        XCTAssertEqual(done.keyEquivalentModifierMask, [], "Done must accept Return without Command")
        XCTAssertTrue(window.contentView!.bounds.contains(done.convert(done.bounds, to: window.contentView)))
        let images = hostedElements(window.contentView!).filter {
            hostedAttribute($0, "accessibilityRole") as? String == "AXImage"
        }
        XCTAssertFalse(images.contains { hostedAttribute($0, "accessibilityLabel") as? String == "applelogo" })
        attachApplicationsView(window, "detail-a11y-\(appearance.rawValue)")
    }

    func testHostedPurgeInventoryGridLight() async throws {
        try await assertHostedInventoryGrid(appearance: .aqua)
    }

    func testHostedPurgeInventoryGridDark() async throws {
        try await assertHostedInventoryGrid(appearance: .darkAqua)
    }

    private func assertHostedInventoryGrid(appearance: NSAppearance.Name) async throws {
        let vm = ApplicationsViewModel.makeUITestFixture()
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
        let window = hostApplicationsView(AllAppsTabView(vm: vm).environment(state),
                                          size: NSSize(width: 820, height: 430), appearance: appearance)
        await Task.yield()
        let id = "applications.inventory.card.fixture-pixelmator"
        let card = try XCTUnwrap(hostedElement(id, window))
        XCTAssertEqual(hostedAttribute(card, "accessibilityValue") as? String, "0")
        try assertHostedControlsFit([
            "applications.inventory.search", "applications.inventory.sort",
            "applications.inventory.selectionMode", "applications.inventory.layout.grid",
            "applications.inventory.layout.list"
        ], window)
        attachApplicationsView(window, "purge-grid-\(appearance.rawValue)-zero-selection")
        XCTAssertTrue(hostedPress(try XCTUnwrap(hostedElement("applications.inventory.selectionMode", window))))
        await Task.yield()
        XCTAssertTrue(hostedPress(try XCTUnwrap(hostedElement(id, window))))
        XCTAssertEqual(vm.selectedBundles, ["fixture-pixelmator"])
        vm.searchText = "Pixelmator"
        vm.sortOrder = .nameDescending
        await Task.yield()
        XCTAssertEqual(hostedAttribute(try XCTUnwrap(hostedElement(id, window)), "accessibilityValue") as? String, "1")
        XCTAssertTrue(hostedPress(try XCTUnwrap(hostedElement("applications.inventory.layout.list", window))))
        await Task.yield()
        XCTAssertNotNil(hostedElement("applications.inventory.row.fixture-pixelmator", window))
        XCTAssertTrue(hostedPress(try XCTUnwrap(hostedElement("applications.inventory.layout.grid", window))))
        await Task.yield()
        XCTAssertEqual(vm.selectedBundles, ["fixture-pixelmator"])
        attachApplicationsView(window, "purge-grid-\(appearance.rawValue)-search-sort-selected")
        XCTAssertTrue(hostedPress(try XCTUnwrap(hostedElement(id, window))))
        XCTAssertTrue(vm.selectedBundles.isEmpty)
        vm.exitSelectionMode()
        await Task.yield()
        XCTAssertTrue(hostedPress(try XCTUnwrap(hostedElement(id, window))))
        XCTAssertEqual(vm.selection?.app.inventoryId, "fixture-pixelmator", "One click uses inventory identity, not name/index")
        vm.dismissDetail()
    }

    func testHostedCompactRelatedReviewLight() async throws {
        try await assertHostedCompactRelatedReview(appearance: .aqua)
    }

    func testHostedCompactRelatedReviewDark() async throws {
        try await assertHostedCompactRelatedReview(appearance: .darkAqua)
    }

    func testHostedReviewCloseNamesItsCancelActionAndClearsSelection() async throws {
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            let app = makeApp(bundleId: "com.example.review", name: "Review fixture")
            let scan = reviewFixture(app: app)
            let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
                relatedAccess: FixtureRelatedAccess(result: scan))
            vm.apps = [app]
            vm.requestDetail(app)
            try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-library",
                                         cancelToken: CancellationToken())
            vm.openRelatedReview(inventoryID: app.inventoryId)
            vm.setRelatedCandidate("candidate-0", selected: true)
            XCTAssertNotNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
            let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
            let window = hostApplicationsView(HostedRelatedDetail(app: app, vm: vm).environment(state),
                size: NSSize(width: 640, height: 660), appearance: appearance)
            await Task.yield()
            let close = try XCTUnwrap(hostedElement("applications.detail.close", window)
                ?? hostedElement("xmark.circle.fill", window))
            XCTAssertEqual(hostedAttribute(close, "accessibilityLabel") as? String,
                           String(localized: "applications.related.review.back"),
                           "The header returns to details; it must not announce that it closes details")
            XCTAssertTrue(hostedPress(close))
            XCTAssertFalse(vm.isReviewingRelatedData)
            XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
            XCTAssertNil(vm.relatedReviewSnapshot)
            XCTAssertNil(vm.relatedTrashConfirmation)
            XCTAssertEqual(vm.relatedScan?.sourceAuthorityId, scan.sourceAuthorityId)
            let detailLabel = String(localized: "appDetail.a11y.close")
            let updatedLabel = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
                guard let close = self.hostedElement("applications.detail.close", window) else { return false }
                return self.hostedAttribute(close, "accessibilityLabel") as? String == detailLabel
            }, object: nil)
            await fulfillment(of: [updatedLabel], timeout: 2)
            let returnedClose = try XCTUnwrap(hostedElement("applications.detail.close", window)
                ?? hostedElement("xmark.circle.fill", window))
            XCTAssertEqual(hostedAttribute(returnedClose, "accessibilityLabel") as? String,
                           String(localized: "appDetail.a11y.close"), appearance.rawValue)
        }
    }

    func testHostedReviewSortExposesFixedDirectionWithoutChangingCandidateSelection() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review fixture")
        let scan = reviewFixture(app: app)
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: FixtureRelatedAccess(result: scan))
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-library",
                                     cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
        let window = hostApplicationsView(HostedRelatedDetail(app: app, vm: vm).environment(state),
            size: NSSize(width: 640, height: 660), appearance: .aqua)
        await Task.yield()
        let sort = try XCTUnwrap(hostedElements(window.contentView!).first {
            hostedAttribute($0, "accessibilityRole") as? String == "AXMenuButton"
        })
        XCTAssertEqual(hostedAttribute(sort, "accessibilityLabel") as? String, String(localized: "applications.sort"))
        XCTAssertEqual(hostedAttribute(sort, "accessibilityValue") as? String,
                       String(localized: "applications.related.review.order.nameAscending"))
        vm.relatedReviewSortBySize = true
        await Task.yield()
        let sorted = try XCTUnwrap(hostedElement("applications.related.review.sort", window)
            ?? hostedElements(window.contentView!).first {
                hostedAttribute($0, "accessibilityRole") as? String == "AXMenuButton"
            })
        XCTAssertEqual(hostedAttribute(sorted, "accessibilityValue") as? String,
                       String(localized: "applications.related.review.order.sizeDescending"))
        XCTAssertEqual(vm.relatedReviewSelectedIDs, ["candidate-0"])
        XCTAssertEqual(vm.relatedReviewSelectedLogicalSize, 5)
        XCTAssertEqual(vm.relatedScan?.sourceAuthorityId, scan.sourceAuthorityId)
    }

    func testHostedReviewMetadataRemainsInAccessibilityTreeSeparateFromCheckbox() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review fixture")
        var scan = reviewFixture(app: app)
        scan.files[0].attributionReason = "Exact bundle identifier in an app-specific location"
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: FixtureRelatedAccess(result: scan))
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-library",
                                     cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
        let window = hostApplicationsView(HostedRelatedDetail(app: app, vm: vm).environment(state),
            size: NSSize(width: 640, height: 660), appearance: .aqua)
        await Task.yield()
        let item = hostedElements(window.contentView!).filter {
            hostedAttribute($0, "accessibilityIdentifier") as? String == "applications.related.review.item.candidate-0"
        }
        let values = Set(item.compactMap { hostedAttribute($0, "accessibilityValue") as? String })
        XCTAssertTrue(values.contains(UInt64(5).formattedBytes))
        XCTAssertTrue(values.contains("\(String(localized: "applications.related.location.cache")) · \(String(localized: "applications.related.access.readable"))"))
        XCTAssertTrue(values.contains(String(localized: "applications.related.reason.exact")))
        XCTAssertEqual(item.filter { hostedAttribute($0, "accessibilityRole") as? String == "AXCheckBox" }.count, 1)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        // AX exposure is not proof that actual VoiceOver navigation read these nodes.
    }

    func testHostedRelatedReviewEmptyAndPartialStatesRemainDistinct() async throws {
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            for scenario in 0..<3 {
                var app = makeApp(bundleId: "com.example.dynamic", name: "Dynamic fixture")
                app.path = "Applications"
                var result = reviewFixture(app: app)
                if scenario != 2 { result.files = [] }
                if scenario != 0 {
                    result.status = .partial
                    result.issues = [FfiApplicationRelatedIssue(locationLabel: "Cache",
                        access: .permissionRequired, reason: "Synthetic denied entry")]
                }
                let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: FixtureRelatedAccess(result: result))
                vm.apps = [app]
                vm.requestDetail(app)
                try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-library", cancelToken: CancellationToken())
                vm.openRelatedReview(inventoryID: app.inventoryId)
                let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
                let window = hostApplicationsView(HostedRelatedDetail(app: app, vm: vm).environment(state),
                    size: NSSize(width: 640, height: 660), appearance: appearance)
                await Task.yield()
                let values = hostedElements(window.contentView!).compactMap { hostedAttribute($0, "accessibilityValue") as? String }
                if result.files.isEmpty {
                    XCTAssertTrue(values.contains(String(localized: scenario == 0
                        ? "applications.related.empty" : "applications.related.emptyIncomplete")))
                }
                if scenario != 0 {
                    XCTAssertTrue(values.contains(String(localized: "applications.related.status.partial")))
                    XCTAssertTrue(values.contains("\(String(localized: "applications.related.location.cache")) · \(String(localized: "applications.related.access.permission"))"))
                    XCTAssertTrue(result.files.allSatisfy { !vm.canSelectRelatedCandidate($0) })
                }
                XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
                XCTAssertNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
                let prepare = try XCTUnwrap(hostedElement("applications.related.review.prepare", window))
                let enabledSelector = NSSelectorFromString("isAccessibilityEnabled")
                XCTAssertTrue(prepare.responds(to: enabledSelector))
                typealias Enabled = @convention(c) (AnyObject, Selector) -> Bool
                let enabled = unsafeBitCast(prepare.method(for: enabledSelector), to: Enabled.self)
                XCTAssertFalse(enabled(prepare, enabledSelector))
                try assertHostedControlsFit(["applications.related.review.cancel", "applications.related.review.prepare"], window)
                attachApplicationsView(window, "b1-dynamic-state-\(scenario)-\(appearance.rawValue)")
            }
        }
    }

    func testHostedRelatedReviewLongNamesAndFilteredEmptyPreserveIdentity() async throws {
        for appearance in [NSAppearance.Name.aqua, .darkAqua] {
            var app = makeApp(bundleId: "com.example.long", name: "Long-content fixture")
            app.path = "Applications"
            var result = reviewFixture(app: app)
            let original = result.files
            result.files = (0..<40).map { index in
                var file = original[index % original.count]
                file.candidateId = "long-candidate-\(index)"
                file.safeName = "\(index)-" + String(repeating: "긴 파일 Re\u{301}sume\u{301} ", count: 8) + ".plist"
                // Unexpected path-bearing labels must still map to a safe category.
                file.locationLabel = "/synthetic-only/" + String(repeating: "long-parent/", count: 24)
                return file
            }
            let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: FixtureRelatedAccess(result: result))
            vm.apps = [app]
            vm.requestDetail(app)
            try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-library", cancelToken: CancellationToken())
            vm.openRelatedReview(inventoryID: app.inventoryId)
            let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
            let window = hostApplicationsView(HostedRelatedDetail(app: app, vm: vm).environment(state),
                size: NSSize(width: 640, height: 660), appearance: appearance)
            await Task.yield()
            let selected = result.files[36]
            vm.setRelatedCandidate(selected.candidateId, selected: true)
            vm.relatedReviewSortBySize = true
            vm.relatedReviewSearchText = "no-matching-synthetic-item"
            await Task.yield()
            XCTAssertTrue(vm.visibleRelatedFiles(.attributable).isEmpty)
            XCTAssertNil(hostedElement("applications.related.review.item.\(selected.candidateId)", window))
            XCTAssertEqual(vm.relatedReviewSelectedIDs, [selected.candidateId])
            XCTAssertEqual(vm.relatedReviewSelectedLogicalSize, selected.logicalSize)
            let values = hostedElements(window.contentView!).compactMap { hostedAttribute($0, "accessibilityValue") as? String }
            XCTAssertFalse(values.contains(String(localized: "applications.related.empty")), "Filtered-out items are not an empty scan")
            attachApplicationsView(window, "b1-dynamic-filtered-empty-\(appearance.rawValue)")
            vm.relatedReviewSearchText = selected.safeName
            await Task.yield()
            XCTAssertEqual(vm.visibleRelatedFiles(.attributable).map(\.candidateId), [selected.candidateId])
            let nodes = hostedElements(window.contentView!)
            XCTAssertTrue(nodes.contains { hostedAttribute($0, "accessibilityLabel") as? String == selected.safeName })
            XCTAssertFalse(nodes.compactMap { hostedAttribute($0, "accessibilityValue") as? String }
                .contains { $0.contains("/synthetic-only/") || $0.contains("long-parent/") })
            try assertHostedControlsFit(["applications.related.review.cancel", "applications.related.review.prepare"], window)
            attachApplicationsView(window, "b1-dynamic-long-content-\(appearance.rawValue)")
            vm.cancelRelatedReview()
            XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
            XCTAssertNil(vm.relatedReviewSnapshot)
        }
    }

    func testHostedRelatedScanCancellationThenRescanDoesNotRestoreIntent() async throws {
        var app = makeApp(bundleId: "com.example.cancel", name: "Cancellation fixture")
        app.path = "Applications"
        let access = DeferredRelatedAccess()
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: access)
        vm.apps = [app]
        vm.requestDetail(app)
        let token = CancellationToken()
        let pending = Task { try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-library", cancelToken: token) }
        await access.waitUntilStarted()
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
        let window = hostApplicationsView(HostedRelatedDetail(app: app, vm: vm).environment(state),
            size: NSSize(width: 640, height: 660), appearance: .aqua)
        await Task.yield()
        XCTAssertNotNil(hostedElement("applications.related.scanning", window))
        let cancel = hostedElements(window.contentView!).first {
            hostedAttribute($0, "accessibilityLabel") as? String == String(localized: "applications.related.cancelScan")
        }
        XCTAssertTrue(cancel.map(hostedPress) ?? false)
        XCTAssertTrue(token.isCancelled(), "The production Cancel button must signal the same request token")
        await access.complete(FfiApplicationRelatedScanResult(appInventoryId: app.inventoryId,
            sourceAuthorityId: "cancelled-authority", origin: .installed, status: .cancelled, files: [], issues: []))
        try await pending.value
        XCTAssertEqual(vm.relatedScan?.status, .cancelled)
        XCTAssertFalse(vm.isReviewingRelatedData, "Cancel scan stays in Detail; it does not automatically open Review")
        await Task.yield()
        XCTAssertTrue(hostedElements(window.contentView!).contains {
            hostedAttribute($0, "accessibilityValue") as? String == String(localized: "applications.related.status.cancelled")
        })
        XCTAssertNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
        attachApplicationsView(window, "b1-dynamic-cancelled")
        let rescan = Task { try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-library", cancelToken: CancellationToken()) }
        await access.waitUntilStarted()
        XCTAssertNil(vm.relatedScan)
        XCTAssertFalse(vm.isReviewingRelatedData)
        await access.complete(reviewFixture(app: app))
        try await rescan.value
        vm.openRelatedReview(inventoryID: app.inventoryId)
        XCTAssertEqual(vm.relatedScan?.files.count, 4)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        XCTAssertNil(vm.relatedReviewSnapshot)
        XCTAssertNil(vm.relatedTrashConfirmation)
    }

    func testHostedInstallersReviewLight() async throws {
        try await assertHostedSelectedFileReview(appearance: .aqua, scope: .installers)
    }

    func testHostedInstallersReviewDark() async throws {
        try await assertHostedSelectedFileReview(appearance: .darkAqua, scope: .installers)
    }

    func testHostedScreenshotsReviewLight() async throws {
        try await assertHostedSelectedFileReview(appearance: .aqua, scope: .screenshots)
    }

    func testHostedScreenshotsReviewDark() async throws {
        try await assertHostedSelectedFileReview(appearance: .darkAqua, scope: .screenshots)
    }

    func testHostedSelectedFilePartialAccessUsesTruthfulLocalizedWarning() async throws {
        // Partial also means denied access or changed identity, not just a size/time limit.
        let english = try XCTUnwrap(Bundle.main.path(forResource: "en", ofType: "lproj"))
        let englishBundle = try XCTUnwrap(Bundle(path: english))
        XCTAssertEqual(englishBundle.localizedString(forKey: "downloads.partial.message", value: nil, table: nil),
                       "Some files couldn’t be checked. Only the files listed below were reviewed.")
        for scope in [DownloadsCleanupViewModel.ReviewScope.installers, .screenshots] {
            let mock = MockEmeraldEngine()
            mock.scanDownloadsResult = .success(.init(items: [], totalSize: 0,
                scannedCount: 1, skippedCount: 1, terminal: .partial,
                issueReasons: [.inputUnavailable], cleanupAvailable: false))
            let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: scope)
            await vm.performScan(grantID: "fixture-grant")
            let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
            let window = hostApplicationsView(DownloadsCleanupView(viewModel: vm).environment(state),
                size: NSSize(width: 800, height: 660), appearance: .aqua)
            await Task.yield()
            let warning = try XCTUnwrap(hostedElement("downloads-partial-scan.note", window))
            XCTAssertEqual(hostedAttribute(warning, "accessibilityValue") as? String,
                           String(localized: "downloads.partial.message"))
            XCTAssertEqual(vm.flowState, .partial(.scan(issueReasons: [.inputUnavailable], cleanupAvailable: false)))
            XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
            XCTAssertFalse(vm.canClean)
            XCTAssertNil(vm.confirmation)
            XCTAssertEqual(mock.cleanupInvocations, 0)
            window.close()
        }
    }

    private func assertHostedSelectedFileReview(appearance: NSAppearance.Name,
        scope: DownloadsCleanupViewModel.ReviewScope) async throws {
        let mock = MockEmeraldEngine()
        let items: [FfiDownloadReviewItem] = (0..<30).map { index in
            .init(candidateId: "fixture-installer-\(index)",
                  displayName: "\(scope)-\(index)-long-name-for-readability-check.png",
                  locationLabel: "Selected folder", size: 8,
                  category: scope == .screenshots ? .screenshot : .installer,
                  ageDays: 120, defaultSelected: false)
        }
        mock.scanDownloadsResult = .success(.init(items: items, totalSize: 240,
            scannedCount: 30, skippedCount: 0, terminal: .completed, issueReasons: [], cleanupAvailable: true))
        let vm = DownloadsCleanupViewModel(selectedDownloads: mock, reviewScope: scope)
        await vm.performScan(grantID: "fixture-grant")
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
        let window = hostApplicationsView(DownloadsCleanupView(viewModel: vm).environment(state),
            size: NSSize(width: 800, height: 660), appearance: appearance)
        await Task.yield()
        try assertHostedControlsFit(["downloads.scanAgain", "downloads.review.prepare"], window)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertFalse(vm.canClean)
        attachApplicationsView(window, "\(scope)-review-\(appearance.rawValue)-zero")
        vm.toggleSelection(candidateID: "fixture-installer-0")
        await Task.yield()
        XCTAssertEqual(vm.selectedBytesTotal, 8)
        XCTAssertTrue(hostedPress(try XCTUnwrap(hostedElement("downloads.review.prepare", window))))
        XCTAssertEqual(vm.confirmation?.items.map(\.id), ["fixture-installer-0"])
        vm.cancelConfirmation(id: try XCTUnwrap(vm.confirmation).id)
        await Task.yield()
        XCTAssertTrue(takeScanAgainChoice("Change Settings", on: try XCTUnwrap(hostedElement("downloads.scanAgain", window))))
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(vm.selectedCandidateIDs.isEmpty)
        XCTAssertEqual(mock.cleanupInvocations, 0)
    }

    private func assertHostedCompactRelatedReview(appearance: NSAppearance.Name) async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review fixture")
        let result = reviewFixture(app: app)
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: FixtureRelatedAccess(result: result))
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-library", cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
        let window = hostApplicationsView(HostedRelatedDetail(app: app, vm: vm).environment(state),
                                          size: NSSize(width: 640, height: 660), appearance: appearance)
        await Task.yield()
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        try assertHostedControlsFit([
            "applications.related.review.cancel", "applications.related.review.prepare"
        ], window)
        for file in result.files {
            XCTAssertNotNil(hostedElement("applications.related.review.item.\(file.candidateId)", window))
        }
        let nodes = hostedElements(window.contentView!)
        // Rows only: the header's Select All is the one other checkbox.
        let toggles = nodes.filter {
            hostedAttribute($0, "accessibilityRole") as? String == "AXCheckBox"
                && hostedAttribute($0, "accessibilityIdentifier") as? String != "applications.related.review.selectAll"
        }
        XCTAssertEqual(toggles.count, 1, "Only readable attributable files get a selection control")
        XCTAssertNotNil(hostedElement("applications.related.review.selectAll", window))
        attachApplicationsView(window, "purge-review-\(appearance.rawValue)-zero-selection")
        XCTAssertTrue(hostedPress(try XCTUnwrap(toggles.first)))
        XCTAssertEqual(vm.relatedReviewSelectedIDs, ["candidate-0"])
        XCTAssertEqual(vm.relatedReviewSelectedLogicalSize, 5)
        vm.relatedReviewSearchText = "item-0"
        vm.relatedReviewSortBySize = true
        await Task.yield()
        XCTAssertNil(hostedElement("applications.related.review.group.shared", window), "Search must not leave empty classification cards")
        XCTAssertNotNil(hostedElement("applications.related.review.item.candidate-0", window))
        XCTAssertEqual(vm.relatedReviewSelectedIDs, ["candidate-0"])
        attachApplicationsView(window, "purge-review-\(appearance.rawValue)-filtered-selected")
        let cancel = try XCTUnwrap(hostedElement("applications.related.review.cancel", window))
        XCTAssertTrue(hostedPress(cancel))
        XCTAssertFalse(vm.isReviewingRelatedData)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        XCTAssertNil(vm.relatedReviewSnapshot)
        XCTAssertEqual(vm.relatedScan?.files.count, 4)
    }

    private func hostApplicationsView<V: View>(_ view: V, size: NSSize, appearance: NSAppearance.Name) -> NSWindow {
        print("Applications hosted locale: \(Bundle.main.preferredLocalizations.first ?? "unknown")")
        let attributes = ["AXManualAccessibility", "AXEnhancedUserInterface"].map { NSAccessibility.Attribute(rawValue: $0) }
        let previous = attributes.map { NSApp.accessibilityAttributeValue($0) }
        for attribute in attributes { NSApp.accessibilitySetValue(true, forAttribute: attribute) }
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: appearance)
        window.contentView = NSHostingView(rootView: view)
        window.makeKeyAndOrderFront(nil)
        window.contentView?.layoutSubtreeIfNeeded()
        addTeardownBlock { @MainActor in
            window.close()
            for (attribute, value) in zip(attributes, previous) { NSApp.accessibilitySetValue(value, forAttribute: attribute) }
        }
        return window
    }

    private func hostedElements(_ object: NSObject, depth: Int = 0) -> [NSObject] {
        guard depth < 30 else { return [] }
        return [object] + ((hostedAttribute(object, "accessibilityChildren") as? [NSObject]) ?? []).flatMap { hostedElements($0, depth: depth + 1) }
    }
    private func hostedAttribute(_ object: NSObject, _ name: String) -> Any? {
        let selector = NSSelectorFromString(name)
        return object.responds(to: selector) ? object.perform(selector)?.takeUnretainedValue() : nil
    }
    private func hostedElement(_ id: String, _ window: NSWindow) -> NSObject? {
        window.contentView?.layoutSubtreeIfNeeded()
        return hostedElements(window.contentView!).first { hostedAttribute($0, "accessibilityIdentifier") as? String == id }
    }
    /// "Scan Again ▾" is a menu; its choices are also its accessibility actions, taken here
    /// without opening the menu.
    private func takeScanAgainChoice(_ choice: String, on menu: NSObject) -> Bool {
        let selector = NSSelectorFromString("accessibilityCustomActions")
        guard menu.responds(to: selector),
              let actions = menu.perform(selector)?.takeUnretainedValue() as? [NSAccessibilityCustomAction],
              let action = actions.first(where: { $0.name == choice }) else { return false }
        if let handler = action.handler { return handler() }
        guard let target = action.target as? NSObject, let actionSelector = action.selector else { return false }
        _ = target.perform(actionSelector, with: action)
        return true
    }
    private func hostedPress(_ object: NSObject) -> Bool {
        let selector = NSSelectorFromString("accessibilityPerformPress")
        guard object.responds(to: selector) else { return false }
        typealias Action = @convention(c) (AnyObject, Selector) -> Bool
        return unsafeBitCast(object.method(for: selector), to: Action.self)(object, selector)
    }
    private func assertHostedControlsFit(_ ids: [String], _ window: NSWindow) throws {
        let visible = window.convertToScreen(try XCTUnwrap(window.contentView).bounds).insetBy(dx: -1, dy: -1)
        var frames: [CGRect] = []
        for id in ids {
            let control = try XCTUnwrap(hostedElement(id, window), id)
            let selector = NSSelectorFromString("accessibilityFrame")
            guard control.responds(to: selector) else { XCTFail("Missing frame: \(id)"); continue }
            typealias Frame = @convention(c) (AnyObject, Selector) -> CGRect
            let frame = unsafeBitCast(control.method(for: selector), to: Frame.self)(control, selector)
            XCTAssertGreaterThan(frame.width, 0, id)
            XCTAssertGreaterThan(frame.height, 0, id)
            XCTAssertTrue(visible.contains(frame), "Control outside minimum content area: \(id) \(frame)")
            for previous in frames {
                XCTAssertFalse(previous.insetBy(dx: 1, dy: 1).intersects(frame.insetBy(dx: 1, dy: 1)),
                               "Primary controls overlap: \(id)")
            }
            frames.append(frame)
        }
    }
    private func attachApplicationsView(_ window: NSWindow, _ name: String) {
        guard let view = window.contentView, let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return XCTFail("Missing rendered view") }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let image = NSImage(size: bitmap.size)
        image.addRepresentation(bitmap)
        let attachment = XCTAttachment(image: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testRelatedTrashRunsOnlyAfterConfirmationAndNeverReplays() async throws {
        let app = makeApp(bundleId: "com.example.receipt", name: "Receipt")
        let scan = reviewFixture(app: app)
        let result = FfiApplicationRelatedTrashResult(terminal: .completed, items: [
            .init(candidateId: "candidate-0", safeName: "safe", logicalSize: 5, terminal: .movedToTrash)
        ], confirmedMovedCount: 1, confirmedMovedLogicalBytes: 5)
        let trash = RecordingRelatedTrash(selection: .init(confirmationId: "confirmation", appInventoryId: app.inventoryId,
            items: [scan.files[0]], logicalSize: 5), result: result)
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: FixtureRelatedAccess(result: scan), relatedTrash: trash)
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture", cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        await vm.beginRelatedTrashConfirmation(inventoryID: app.inventoryId)
        vm.cancelRelatedTrashConfirmation(confirmationID: vm.relatedTrashConfirmation?.confirmationId ?? "missing")
        await vm.moveConfirmedRelatedFilesToTrash(inventoryID: app.inventoryId, confirmationID: "confirmation")
        let afterCancel = await trash.executionCount()
        XCTAssertEqual(afterCancel, 0)
        XCTAssertNil(vm.relatedScan, "Confirmation Cancel revokes the old scan")
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture", cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        await vm.beginRelatedTrashConfirmation(inventoryID: app.inventoryId)
        await vm.moveConfirmedRelatedFilesToTrash(inventoryID: app.inventoryId, confirmationID: "confirmation")
        await vm.moveConfirmedRelatedFilesToTrash(inventoryID: app.inventoryId, confirmationID: "confirmation")
        let executions = await trash.executionCount()
        XCTAssertEqual(executions, 1, "Fake service only; a replayed confirmation moves nothing")
    }

    func testDismissDiscardsTheReviewAndItsAuthority() async throws {
        let app = makeApp(bundleId: "com.example.summary", name: "Summary")
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: FixtureRelatedAccess(result: reviewFixture(app: app)))
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "grant", cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        XCTAssertNotNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
        vm.dismissDetail()
        XCTAssertNil(vm.relatedScan)
        XCTAssertNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
        XCTAssertNil(vm.relatedReviewSnapshot)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
    }

    func testALateRelatedScanDoesNotReturnAfterRevokeOrAppChange() async throws {
        for revoke in [true, false] {
            let app = makeApp(bundleId: "com.example.summary", name: "Summary")
            let access = DeferredRelatedAccess()
            let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: access)
            vm.apps = [app]
            vm.requestDetail(app)
            let task = Task { try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "grant", cancelToken: CancellationToken()) }
            await access.waitUntilStarted()
            if revoke { vm.invalidateRelatedScanIfGrantMissing([]) }
            else { vm.requestDetail(app) }
            await access.complete(reviewFixture(app: app))
            try await task.value
            XCTAssertNil(vm.relatedScan)
        }
    }

    private func historicalFixture() -> (FfiApplicationOwnerObservation, FfiApplicationRelatedScanResult, MockEmeraldEngine) {
        let owner = FfiApplicationOwnerObservation(ownerId: "owner-past", name: "Past", bundleId: "com.example.past", presence: .restoredUnverified)
        var result = reviewFixture(app: makeApp(bundleId: owner.bundleId, name: owner.name))
        result.appInventoryId = owner.ownerId
        result.origin = .historical
        result.files = result.files.map { item in
            var copy = item
            copy.appInventoryId = owner.ownerId
            return copy
        }
        let engine = MockEmeraldEngine()
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .partial, coverage: [], owners: [owner], ownerHistoryState: .saved)
        return (owner, result, engine)
    }

    func testHistoricalRelatedUsesOwnerIdentityAndRustEligibilityThroughConfirmation() async throws {
        let (owner, result, engine) = historicalFixture()
        let access = RecordingRelatedAccess(result: result)
        let selection = FfiApplicationRelatedTrashSelection(confirmationId: "historical-confirmation",
            appInventoryId: owner.ownerId, items: [result.files[0]], logicalSize: 5)
        let trash = RecordingRelatedTrash(selection: selection)
        let vm = ApplicationsViewModel(engine: engine, relatedAccess: access, relatedTrash: trash)
        await vm.reloadApps()
        vm.requestHistoricalData(owner)
        XCTAssertNil(vm.selection, "A past observation is not a synthetic installed app")
        try await vm.scanRelatedData(inventoryID: owner.ownerId, grantID: "explicit-grant", cancelToken: CancellationToken())
        let request = await access.capturedRequest()
        XCTAssertEqual(request?.inventoryID, owner.ownerId)
        XCTAssertEqual(request?.grantID, "explicit-grant")
        vm.openRelatedReview(inventoryID: owner.ownerId)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        for item in result.files { vm.setRelatedCandidate(item.candidateId, selected: true) }
        XCTAssertEqual(vm.relatedReviewSelectedIDs, [result.files[0].candidateId])
        XCTAssertEqual(vm.relatedReviewSelectedLogicalSize, 5)
        await vm.beginRelatedTrashConfirmation(inventoryID: owner.ownerId)
        XCTAssertEqual(vm.relatedTrashConfirmation?.confirmationId, selection.confirmationId)
        vm.cancelRelatedTrashConfirmation(confirmationID: vm.relatedTrashConfirmation?.confirmationId ?? "missing")
        await vm.moveConfirmedRelatedFilesToTrash(inventoryID: owner.ownerId, confirmationID: selection.confirmationId)
        let executions = await trash.executionCount()
        XCTAssertEqual(executions, 0)
        XCTAssertNil(vm.relatedReviewSnapshot)
    }

    func testHistoricalRelatedPartialPresenceAllowsInspectionWithoutClaimingRemoval() async throws {
        let (past, result, engine) = historicalFixture()
        let owner = FfiApplicationOwnerObservation(ownerId: past.ownerId, name: past.name,
            bundleId: past.bundleId, presence: .unavailable)
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .partial,
            coverage: [], owners: [owner], ownerHistoryState: .saved)
        let access = RecordingRelatedAccess(result: result)
        let vm = ApplicationsViewModel(engine: engine, relatedAccess: access)
        await vm.reloadApps()
        XCTAssertTrue(vm.canReviewHistoricalData(owner))
        vm.requestHistoricalData(owner)
        XCTAssertEqual(vm.historicalSelection?.presence, .unavailable)
        XCTAssertNil(vm.relatedScan, "A past observation does not itself scan or grant access")
        try await vm.scanRelatedData(inventoryID: owner.ownerId, grantID: "explicit-grant", cancelToken: CancellationToken())
        let request = await access.capturedRequest()
        XCTAssertEqual(request?.inventoryID, owner.ownerId)
        XCTAssertEqual(request?.grantID, "explicit-grant")
        vm.openRelatedReview(inventoryID: owner.ownerId)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
    }

    func testHistoricalRelatedRejectsOriginMismatchAndRustIneligibleFile() async throws {
        let (owner, fixture, engine) = historicalFixture()
        for wrongOrigin in [true, false] {
            var result = fixture
            if wrongOrigin { result.origin = .installed }
            else { result.files[0].trashEligible = false }
            let vm = ApplicationsViewModel(engine: engine, relatedAccess: FixtureRelatedAccess(result: result))
            await vm.reloadApps()
            vm.requestHistoricalData(owner)
            do {
                try await vm.scanRelatedData(inventoryID: owner.ownerId, grantID: "grant", cancelToken: CancellationToken())
                XCTAssertFalse(wrongOrigin)
            } catch { XCTAssertTrue(wrongOrigin) }
            vm.openRelatedReview(inventoryID: owner.ownerId)
            vm.setRelatedCandidate(result.files[0].candidateId, selected: true)
            XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
            XCTAssertNil(vm.prepareRelatedReviewSnapshot(inventoryID: owner.ownerId))
        }
    }

    func testHistoricalRelatedLateResponseCannotRestoreRevokeRefreshOrDifferentOwner() async throws {
        for change in 0..<3 {
            let (owner, result, engine) = historicalFixture()
            let access = DeferredRelatedAccess()
            let vm = ApplicationsViewModel(engine: engine, relatedAccess: access)
            await vm.reloadApps()
            vm.requestHistoricalData(owner)
            let request = Task { try await vm.scanRelatedData(inventoryID: owner.ownerId, grantID: "grant", cancelToken: CancellationToken()) }
            await access.waitUntilStarted()
            switch change {
            case 0: vm.invalidateRelatedScanIfGrantMissing(["unrelated-grant"])
            case 1: await vm.reloadApps()
            default: vm.requestDetail(makeApp(bundleId: "com.example.other", name: "Past"))
            }
            await access.complete(result)
            try await request.value
            XCTAssertNil(vm.relatedScan)
            XCTAssertNil(vm.relatedReviewSnapshot)
            XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
            XCTAssertNil(vm.relatedTrashConfirmation)
        }
    }

    func testHistoricalRelatedPresentDuplicateAndUntrustedHistoryCannotOpen() async {
        let (owner, _, engine) = historicalFixture()
        let vm = ApplicationsViewModel(engine: engine)
        for presence: FfiApplicationOwnerPresence in [.present, .duplicateBundleIdentifier, .changedOrReinstalled] {
            let blocked = FfiApplicationOwnerObservation(ownerId: owner.ownerId, name: owner.name, bundleId: owner.bundleId, presence: presence)
            engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .partial, coverage: [], owners: [blocked], ownerHistoryState: .saved)
            await vm.reloadApps()
            vm.requestHistoricalData(blocked)
            XCTAssertNil(vm.historicalSelection)
        }
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [makeApp(bundleId: owner.bundleId, name: "Renamed")], status: .partial, coverage: [], owners: [owner], ownerHistoryState: .saved)
        await vm.reloadApps()
        XCTAssertFalse(vm.canReviewHistoricalData(owner))
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .partial, coverage: [], owners: [owner], ownerHistoryState: .invalidStore)
        await vm.reloadApps()
        XCTAssertFalse(vm.canReviewHistoricalData(owner))
    }

    func testHistoricalRunningObservationHasNoPathGuessAndBlocksCurrentApp() throws {
        let callback = NativeApplicationRunningStateCallback()
        XCTAssertEqual(callback.runningState(validatedPath: nil, bundleIdentifier: "not an identifier"), .unknown)
        let id = try XCTUnwrap(Bundle.main.bundleIdentifier)
        XCTAssertEqual(callback.runningState(validatedPath: nil, bundleIdentifier: id), .running)
    }

    func testOwnerObservationsPublishBeforeSecondaryUpdateLookupCompletes() async {
        let engine = MockEmeraldEngine()
        let pendingUpdates = DeferredInventoryObservation()
        engine.checkUpdatesCachedBeforeReturn = { await pendingUpdates.pause() }
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .partial, coverage: [], owners: [
            FfiApplicationOwnerObservation(ownerId: "owner-ready", name: "Ready", bundleId: "com.example.ready", presence: .present)
        ], ownerHistoryState: .saved)
        let vm = ApplicationsViewModel(engine: engine)
        let ready = expectation(description: "Primary inventory published without waiting for update provider")
        let subscription = vm.$inventoryState.dropFirst().filter { $0 != .loading }.prefix(1).sink { _ in ready.fulfill() }
        let task = Task { await vm.loadAll() }
        await pendingUpdates.waitUntilStarted()
        await fulfillment(of: [ready], timeout: 3)
        let observedState = vm.inventoryState
        let observedIDs = vm.filteredOwnerObservations(matching: "").map(\.ownerId)
        let secondaryStillPending = vm.isLoading
        let primaryOverviewReady = vm.overviewLoaded
        await pendingUpdates.release()
        await task.value
        subscription.cancel()
        XCTAssertEqual(observedState, .partial)
        XCTAssertEqual(observedIDs, ["owner-ready"])
        XCTAssertTrue(secondaryStillPending, "The record view uses inventoryState, not the secondary-loading flag")
        XCTAssertTrue(primaryOverviewReady, "Header app counts must not spin while a secondary provider is pending")
    }

    func testOwnerObservationSearchPreservesDistinctIDsWithoutChangingLiveSelection() async {
        let engine = MockEmeraldEngine()
        let live = makeApp(bundleId: "com.example.live", name: "Live")
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [live], status: .partial, coverage: [], owners: [
            FfiApplicationOwnerObservation(ownerId: "owner-b", name: "Same", bundleId: "com.example.same", presence: .restoredUnverified),
            FfiApplicationOwnerObservation(ownerId: "owner-a", name: "Same", bundleId: "com.example.same", presence: .notFoundInKnownRoots)
        ], ownerHistoryState: .saved)
        let vm = ApplicationsViewModel(engine: engine)
        await vm.reloadApps()
        vm.selection = .init(app: live)
        XCTAssertEqual(vm.filteredOwnerObservations(matching: "SAME").map(\.ownerId), ["owner-a", "owner-b"])
        XCTAssertEqual(vm.filteredOwnerObservations(matching: "COM.EXAMPLE").map(\.presence), [.notFoundInKnownRoots, .restoredUnverified])
        XCTAssertTrue(vm.filteredOwnerObservations(matching: "no-match").isEmpty)
        XCTAssertEqual(vm.ownerObservations.count, 2)
        XCTAssertEqual(vm.apps.map(\.inventoryId), [live.inventoryId])
        XCTAssertEqual(vm.selection?.id, live.inventoryId)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        XCTAssertNil(vm.relatedTrashConfirmation)
    }

    func testOwnerObservationPresenceDescriptionsPreserveEveryRustState() {
        let states: [FfiApplicationOwnerPresence] = [.present, .movedWithinKnownRoots, .changedOrReinstalled,
            .duplicateBundleIdentifier, .unavailable, .notFoundInKnownRoots, .restoredUnverified]
        let descriptions = states.map(\.observationDescription)
        XCTAssertEqual(Set(descriptions).count, states.count)
        XCTAssertTrue(descriptions.allSatisfy { !$0.isEmpty && !$0.hasPrefix("applications.") })
    }

    func testOwnerObservationStorageFailureHasDistinctNoticeEvenWhenEmpty() async {
        let engine = MockEmeraldEngine()
        let vm = ApplicationsViewModel(engine: engine)
        var notices = [vm.ownerHistoryNotice]
        for state: FfiApplicationOwnerHistoryState in [.saved, .sessionOnly, .unavailable, .invalidStore, .unsupportedVersion] {
            engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .partial, coverage: [], owners: [], ownerHistoryState: state)
            await vm.reloadApps()
            notices.append(vm.ownerHistoryNotice)
            XCTAssertEqual(vm.ownerHistoryState, state)
            XCTAssertEqual(vm.inventoryState, .partial)
            XCTAssertTrue(vm.ownerObservations.isEmpty)
        }
        XCTAssertEqual(Set(notices).count, 6)
        XCTAssertTrue(notices.allSatisfy { !$0.isEmpty && !$0.hasPrefix("applications.") })
    }

    func testOwnerPersistenceRestoredObservationIsNotALiveAppOrCleanupAuthority() async throws {
        let engine = MockEmeraldEngine()
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .completeWithinKnownRoots, coverage: [], owners: [
            FfiApplicationOwnerObservation(ownerId: "owner-restored", name: "Saved", bundleId: "com.example.saved", presence: .restoredUnverified)
        ], ownerHistoryState: .saved)
        let vm = ApplicationsViewModel(engine: engine)
        await vm.reloadApps()
        XCTAssertEqual(vm.ownerHistoryState, .saved)
        XCTAssertEqual(vm.ownerObservations.first?.presence, .restoredUnverified)
        XCTAssertTrue(vm.apps.isEmpty)
        try await vm.scanRelatedData(inventoryID: "owner-restored", grantID: "not-restored", cancelToken: CancellationToken())
        XCTAssertNil(vm.relatedScan)
        XCTAssertNil(vm.relatedReviewSnapshot)
        XCTAssertNil(vm.relatedTrashConfirmation)
    }

    func testOwnerPersistenceFailureDoesNotHideReadableInventoryOrClaimSavedHistory() async {
        let engine = MockEmeraldEngine()
        let app = makeApp(bundleId: "com.example.valid", name: "Valid")
        let vm = ApplicationsViewModel(engine: engine)
        let states: [FfiApplicationOwnerHistoryState] = [.unavailable, .invalidStore, .unsupportedVersion]
        for state in states {
            engine.inventoryReport = FfiApplicationInventoryResult(apps: [app], status: .completeWithinKnownRoots, coverage: [], owners: [], ownerHistoryState: state)
            await vm.reloadApps()
            XCTAssertEqual(vm.apps.map(\.inventoryId), [app.inventoryId])
            XCTAssertEqual(vm.ownerHistoryState, state)
            XCTAssertEqual(vm.inventoryState, .complete)
            XCTAssertNil(vm.relatedTrashConfirmation)
        }
    }

    func testOwnerEvidenceIsReadOnlyAndDoesNotRestoreMissingLiveApp() async throws {
        let engine = MockEmeraldEngine()
        let owners = [
            FfiApplicationOwnerObservation(ownerId: "owner-old", name: "Same", bundleId: "com.example.same", presence: .notFoundInKnownRoots),
            FfiApplicationOwnerObservation(ownerId: "owner-new", name: "Same", bundleId: "com.example.same", presence: .duplicateBundleIdentifier)
        ]
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .completeWithinKnownRoots, coverage: [], owners: owners, ownerHistoryState: .sessionOnly)
        let vm = ApplicationsViewModel(engine: engine)
        await vm.reloadApps()
        XCTAssertEqual(vm.ownerObservations.map(\.ownerId), ["owner-old", "owner-new"])
        XCTAssertTrue(vm.apps.isEmpty)
        XCTAssertEqual(vm.totalApps, 0)
        try await vm.scanRelatedData(inventoryID: "owner-old", grantID: "not-an-authority", cancelToken: CancellationToken())
        XCTAssertNil(vm.relatedScan)
        XCTAssertNil(vm.relatedReviewSnapshot)
        XCTAssertNil(vm.relatedTrashConfirmation)
    }

    func testOwnerEvidenceClearedOnInventoryFailure() async {
        let engine = MockEmeraldEngine()
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .partial, coverage: [], owners: [
            FfiApplicationOwnerObservation(ownerId: "owner-a", name: "A", bundleId: "com.example.a", presence: .unavailable)
        ], ownerHistoryState: .sessionOnly)
        let vm = ApplicationsViewModel(engine: engine)
        await vm.reloadApps()
        XCTAssertEqual(vm.ownerObservations.count, 1)
        engine.inventoryReport = nil
        engine.listInstalledAppsResult = .failure(EmeraldError.ScanFailed(msg: "fixture failure"))
        await vm.reloadApps()
        XCTAssertTrue(vm.ownerObservations.isEmpty)
        XCTAssertNil(vm.ownerHistoryState)
        XCTAssertEqual(vm.inventoryState, .failed)
    }

    func testOwnerEvidenceLateInventoryCannotOverwriteNewerObservation() async {
        let engine = MockEmeraldEngine()
        let gate = DeferredInventoryObservation()
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .completeWithinKnownRoots, coverage: [], owners: [
            FfiApplicationOwnerObservation(ownerId: "owner-old", name: "Same", bundleId: "com.example.same", presence: .notFoundInKnownRoots)
        ], ownerHistoryState: .sessionOnly)
        engine.listInstalledAppsBeforeReturn = { await gate.pause() }
        let vm = ApplicationsViewModel(engine: engine)
        let old = Task { await vm.reloadApps() }
        await gate.waitUntilStarted()
        engine.listInstalledAppsBeforeReturn = nil
        let app = makeApp(bundleId: "com.example.same", name: "Same")
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [app], status: .partial, coverage: [], owners: [
            FfiApplicationOwnerObservation(ownerId: "owner-new", name: "Same", bundleId: "com.example.same", presence: .present)
        ], ownerHistoryState: .sessionOnly)
        await vm.reloadApps()
        await gate.release()
        await old.value
        XCTAssertEqual(vm.apps.map(\.inventoryId), [app.inventoryId])
        XCTAssertEqual(vm.ownerObservations.map(\.ownerId), ["owner-new"])
        XCTAssertEqual(vm.inventoryState, .partial)
        XCTAssertFalse(vm.isLoading)
    }

    func testOwnerEvidenceBridgeDecodesProductionReport() async throws {
        // Its own app-state folder: the real owner history in Application Support stays untouched.
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("owner-evidence-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: directory) }
        let bridge = EmeraldBridge(engine: try EmeraldEngine.withAppStateDirectory(directory: directory.path))
        let report = try await bridge.scanApplicationInventory()
        XCTAssertTrue(FileManager.default.fileExists(atPath: directory.appendingPathComponent("application-owners-v1.json").path))
        XCTAssertEqual(report.coverage.count, 2)
        XCTAssertEqual(report.ownerHistoryState, .saved)
        let liveIDs = Set(report.apps.map(\.inventoryId))
        for owner in report.owners {
            XCTAssertTrue(owner.ownerId.hasPrefix("owner-"))
            XCTAssertFalse(liveIDs.contains(owner.ownerId))
            XCTAssertFalse(owner.ownerId.contains("/"))
            XCTAssertFalse(owner.bundleId.isEmpty)
        }
    }

    func testInventoryCoveragePartialPreservesRowsAndOpaqueIdentity() async {
        let engine = MockEmeraldEngine()
        let app = makeApp(bundleId: "com.example.coverage", name: "Readable")
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [app], status: .partial, coverage: [
            FfiApplicationInventoryCoverage(root: .applications, state: .enumerated),
            FfiApplicationInventoryCoverage(root: .userApplications, state: .permissionRequired)
        ], owners: [], ownerHistoryState: .sessionOnly)
        let vm = ApplicationsViewModel(engine: engine)
        await vm.loadAll()
        XCTAssertEqual(vm.apps.map(\.inventoryId), [app.inventoryId])
        XCTAssertEqual(vm.inventoryState, .partial)
        XCTAssertEqual(vm.inventoryCoverage.last?.state, .permissionRequired)
        XCTAssertEqual(vm.totalApps, 1)
        XCTAssertNil(vm.relatedReviewSnapshot)
    }

    func testInventoryCoverageAllUnavailableIsFailedNotEmptySuccess() async {
        let engine = MockEmeraldEngine()
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .failed, coverage: [
            FfiApplicationInventoryCoverage(root: .applications, state: .inaccessible),
            FfiApplicationInventoryCoverage(root: .userApplications, state: .permissionRequired)
        ], owners: [], ownerHistoryState: .sessionOnly)
        let vm = ApplicationsViewModel(engine: engine)
        await vm.reloadApps()
        XCTAssertEqual(vm.inventoryState, .failed)
        XCTAssertEqual(vm.inventoryScanStatus, .failed)
        XCTAssertTrue(vm.apps.isEmpty)
        XCTAssertFalse(vm.isLoading)
        XCTAssertEqual(vm.inventoryCoverage.count, 2)
    }

    func testInventoryCoverageRefreshReplacesFailureWithoutInventingGlobalAbsence() async {
        let engine = MockEmeraldEngine()
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .failed, coverage: [], owners: [], ownerHistoryState: .sessionOnly)
        let vm = ApplicationsViewModel(engine: engine)
        await vm.reloadApps()
        engine.inventoryReport = FfiApplicationInventoryResult(apps: [], status: .completeWithinKnownRoots, coverage: [
            FfiApplicationInventoryCoverage(root: .applications, state: .enumerated),
            FfiApplicationInventoryCoverage(root: .userApplications, state: .missing)
        ], owners: [], ownerHistoryState: .sessionOnly)
        await vm.reloadApps()
        XCTAssertEqual(vm.inventoryState, .complete)
        XCTAssertEqual(vm.inventoryScanStatus, .completeWithinKnownRoots)
        XCTAssertEqual(vm.inventoryCoverage.last?.state, .missing)
        XCTAssertNil(vm.relatedReviewSnapshot)
        XCTAssertNil(vm.relatedTrashConfirmation)
    }

    func testRelatedRunningStateSandboxProbe() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let url = root.appendingPathComponent("Same Name.app")
        let identifier = "com.emerald.verification.absent.\(UUID().uuidString)"
        try FileManager.default.createDirectory(at: url.appendingPathComponent("Contents"), withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let plist = try PropertyListSerialization.data(fromPropertyList: [
            "CFBundleIdentifier": identifier, "CFBundlePackageType": "APPL"
        ], format: .xml, options: 0)
        try plist.write(to: url.appendingPathComponent("Contents/Info.plist"))
        let callback = NativeApplicationRunningStateCallback()
        XCTAssertEqual(callback.runningState(validatedPath: url.path, bundleIdentifier: identifier), .notRunning)
        XCTAssertEqual(callback.runningState(validatedPath: url.path, bundleIdentifier: "wrong.identity"), .unknown)
        XCTAssertEqual(callback.runningState(validatedPath: root.appendingPathComponent("Missing.app").path,
                                             bundleIdentifier: identifier), .unknown)
    }

    func testRelatedRunningStateRecognizesActualSandboxHostAndDuplicateIdentifier() throws {
        let identifier = try XCTUnwrap(Bundle.main.bundleIdentifier)
        let callback = NativeApplicationRunningStateCallback()
        XCTAssertEqual(callback.runningState(validatedPath: Bundle.main.bundleURL.path,
                                             bundleIdentifier: identifier), .running)
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let duplicate = root.appendingPathComponent("Renamed.app")
        try FileManager.default.createDirectory(at: duplicate.appendingPathComponent("Contents"), withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        try PropertyListSerialization.data(fromPropertyList: ["CFBundleIdentifier": identifier,
            "CFBundlePackageType": "APPL"], format: .xml, options: 0)
            .write(to: duplicate.appendingPathComponent("Contents/Info.plist"))
        XCTAssertEqual(callback.runningState(validatedPath: duplicate.path, bundleIdentifier: identifier), .running,
                       "Another running copy of the same bundle ID must conservatively block related data mutation")
    }

    #if DEBUG
    func testRelatedScanDiagnosticUsesTypedCaseWithoutMessageOrPath() {
        let error = EmeraldError.InputUnavailable(msg: "private /fixture/path")
        XCTAssertEqual(EmeraldBridge.relatedScanErrorCode(error), "input-unavailable")
        XCTAssertEqual(
            EmeraldBridge.relatedScanErrorCode(EmeraldError.IdentityChanged(msg: "private /fixture/path")),
            "identity-changed"
        )
    }
    #endif

    func testSelectedRelatedScanUsesExactAppAndGrant() async throws {
        let app = makeApp(bundleId: "com.example.selected", name: "Selected")
        let result = FfiApplicationRelatedScanResult(
            appInventoryId: app.inventoryId,
            sourceAuthorityId: "opaque-authority",
            origin: .installed,
            status: .completed,
            files: [],
            issues: []
        )
        let access = RecordingRelatedAccess(result: result)
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: access)
        vm.apps = [app]
        vm.requestDetail(app)

        try await vm.scanRelatedData(
            inventoryID: app.inventoryId,
            grantID: "selected-grant",
            cancelToken: CancellationToken()
        )

        let request = await access.capturedRequest()
        XCTAssertEqual(request?.inventoryID, app.inventoryId)
        XCTAssertEqual(request?.grantID, "selected-grant")
        XCTAssertEqual(vm.relatedScan, result)
    }

    func testSelectedRelatedLateResultIsDroppedAfterAppChange() async throws {
        let first = makeApp(bundleId: "com.example.first", name: "First")
        let second = makeApp(bundleId: "com.example.second", name: "Second")
        let access = DeferredRelatedAccess()
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: access)
        vm.apps = [first, second]
        vm.requestDetail(first)

        let task = Task {
            try await vm.scanRelatedData(
                inventoryID: first.inventoryId,
                grantID: "first-grant",
                cancelToken: CancellationToken()
            )
        }
        await access.waitUntilStarted()
        vm.requestDetail(second)
        await access.complete(FfiApplicationRelatedScanResult(
            appInventoryId: first.inventoryId,
            sourceAuthorityId: "old-authority",
            origin: .installed,
            status: .completed,
            files: [],
            issues: []
        ))
        try await task.value

        XCTAssertNil(vm.relatedScan)
        XCTAssertFalse(vm.isScanningRelatedData)
        XCTAssertEqual(vm.selection?.app.inventoryId, second.inventoryId)
    }

    func testSelectedRelatedLateResultIsDroppedAfterGrantRevoke() async throws {
        let app = makeApp(bundleId: "com.example.selected", name: "Selected")
        let access = DeferredRelatedAccess()
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: access)
        vm.apps = [app]
        vm.requestDetail(app)

        let task = Task {
            try await vm.scanRelatedData(
                inventoryID: app.inventoryId,
                grantID: "fixture-grant",
                cancelToken: CancellationToken()
            )
        }
        await access.waitUntilStarted()
        XCTAssertTrue(vm.isScanningRelatedData)

        // The production view passes the remaining granted IDs after Settings revokes one.
        vm.invalidateRelatedScanIfGrantMissing(["unrelated-grant"])
        XCTAssertNil(vm.relatedScan)
        XCTAssertFalse(vm.isScanningRelatedData)

        let classifications: [FfiApplicationRelatedClassification] = [
            .attributable, .shared, .userDocument, .ambiguous
        ]
        let sizes: [UInt64] = [5, 6, 8, 10]
        let files = classifications.enumerated().map { index, classification in
            FfiApplicationRelatedFile(
                candidateId: "candidate-\(index)",
                appInventoryId: app.inventoryId,
                sourceAuthorityId: "old-authority",
                safeName: "item-\(index)",
                locationLabel: "Cache",
                logicalSize: sizes[index],
                classification: classification,
                evidenceStrength: .weak,
                attributionReason: "fixture",
                access: .readable,
                isDirectory: false,
                trashEligible: false
            )
        }
        XCTAssertEqual(files.count, 4)
        XCTAssertEqual(files.compactMap(\.logicalSize).reduce(0, +), 29)
        await access.complete(FfiApplicationRelatedScanResult(
            appInventoryId: app.inventoryId,
            sourceAuthorityId: "old-authority",
            origin: .installed,
            status: .completed,
            files: files,
            issues: []
        ))
        try await task.value

        XCTAssertNil(vm.relatedScan)
        XCTAssertNil(vm.relatedScanFailure)
        XCTAssertFalse(vm.isScanningRelatedData)
        XCTAssertEqual(vm.selection?.app.inventoryId, app.inventoryId)
        XCTAssertEqual(vm.apps.map(\.inventoryId), [app.inventoryId])
    }

    func testSelectedRelatedGrantLossInvalidatesPreviousResult() async throws {
        let app = makeApp(bundleId: "com.example.selected", name: "Selected")
        let result = FfiApplicationRelatedScanResult(
            appInventoryId: app.inventoryId,
            sourceAuthorityId: "opaque-authority",
            origin: .installed,
            status: .partial,
            files: [],
            issues: [FfiApplicationRelatedIssue(
                locationLabel: "Cache",
                access: .permissionRequired,
                reason: "Category could not be listed"
            )]
        )
        let vm = ApplicationsViewModel(
            engine: MockEmeraldEngine(),
            relatedAccess: FixtureRelatedAccess(result: result)
        )
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(
            inventoryID: app.inventoryId,
            grantID: "fixture-grant",
            cancelToken: CancellationToken()
        )
        XCTAssertEqual(vm.relatedScan?.status, .partial)
        XCTAssertEqual(vm.relatedScan?.issues.first?.access, .permissionRequired)

        vm.invalidateRelatedScanIfGrantMissing(["another-grant"])

        XCTAssertNil(vm.relatedScan)
        XCTAssertFalse(vm.isScanningRelatedData)
    }

    func testSelectedRelatedRejectsMismatchedAppResult() async {
        let app = makeApp(bundleId: "com.example.selected", name: "Selected")
        let result = FfiApplicationRelatedScanResult(
            appInventoryId: "different-app",
            sourceAuthorityId: "opaque-authority",
            origin: .installed,
            status: .completed,
            files: [],
            issues: []
        )
        let vm = ApplicationsViewModel(
            engine: MockEmeraldEngine(),
            relatedAccess: FixtureRelatedAccess(result: result)
        )
        vm.apps = [app]
        vm.requestDetail(app)

        do {
            try await vm.scanRelatedData(
                inventoryID: app.inventoryId,
                grantID: "fixture-grant",
                cancelToken: CancellationToken()
            )
            XCTFail("Mismatched result must not appear in another app's detail")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .identityChanged)
        }
        XCTAssertNil(vm.relatedScan)
        XCTAssertEqual(vm.relatedScanFailure, .inaccessible)
    }

    func testSelectedRelatedResultIsBoundToCurrentInventoryItem() async throws {
        let app = makeApp(bundleId: "com.example.selected", name: "Selected")
        let result = FfiApplicationRelatedScanResult(
            appInventoryId: app.inventoryId,
            sourceAuthorityId: "fixture-authority",
            origin: .installed,
            status: .partial,
            files: [],
            issues: [FfiApplicationRelatedIssue(
                locationLabel: "Preferences",
                access: .inaccessible,
                reason: "Category could not be listed"
            )]
        )
        let vm = ApplicationsViewModel(
            engine: MockEmeraldEngine(),
            relatedAccess: FixtureRelatedAccess(result: result)
        )
        vm.apps = [app]
        try await vm.scanRelatedData(
            inventoryID: app.inventoryId,
            grantID: "fixture-grant",
            cancelToken: CancellationToken()
        )
        XCTAssertEqual(vm.relatedScan, result)
        try await vm.scanRelatedData(
            inventoryID: "stale-id",
            grantID: "fixture-grant",
            cancelToken: CancellationToken()
        )
        XCTAssertNil(vm.relatedScan)
    }

    func testRelatedReviewStartsEmptyAndSelectsOnlyStrongReadableAttributableIDs() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review")
        let result = reviewFixture(app: app)
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
                                       relatedAccess: FixtureRelatedAccess(result: result))
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                     cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)

        XCTAssertTrue(vm.isReviewingRelatedData)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        XCTAssertNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
        for file in result.files.dropFirst() {
            vm.setRelatedCandidate(file.candidateId, selected: true)
            XCTAssertFalse(vm.relatedReviewSelectedIDs.contains(file.candidateId))
        }
        vm.setRelatedCandidate("unknown-candidate", selected: true)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)

        let selectedID = try XCTUnwrap(result.files.first?.candidateId)
        vm.setRelatedCandidate(selectedID, selected: true)
        XCTAssertEqual(vm.relatedReviewSelectedIDs, [selectedID])
        XCTAssertEqual(vm.relatedReviewSelectedLogicalSize, 5)
        vm.relatedReviewSearchText = "not visible"
        vm.relatedReviewSortBySize = true
        XCTAssertTrue(vm.visibleRelatedFiles(.attributable).isEmpty)
        XCTAssertEqual(vm.relatedReviewSelectedIDs, [selectedID])
        vm.relatedReviewSearchText = "Cache"
        XCTAssertEqual(vm.visibleRelatedFiles(.attributable).map(\.candidateId), [selectedID])

        let snapshot = try XCTUnwrap(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
        XCTAssertEqual(snapshot.appInventoryID, app.inventoryId)
        XCTAssertEqual(snapshot.grantID, "fixture-grant")
        XCTAssertEqual(snapshot.sourceAuthorityID, "fixture-authority")
        XCTAssertEqual(snapshot.candidateIDs, [selectedID])
        vm.cancelRelatedReview()
        XCTAssertFalse(vm.isReviewingRelatedData)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        XCTAssertNil(vm.relatedReviewSnapshot)
        XCTAssertEqual(vm.currentRelatedGrantID, "fixture-grant")
        XCTAssertEqual(vm.relatedScan?.files.count, 4)
        XCTAssertNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
    }

    func testRelatedReviewInvalidatesForAppGrantAndRescan() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review")
        let other = makeApp(bundleId: "com.example.other", name: "Other")
        let result = reviewFixture(app: app)
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
                                       relatedAccess: FixtureRelatedAccess(result: result))
        vm.apps = [app, other]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                     cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        XCTAssertNotNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))

        vm.invalidateRelatedScanIfGrantMissing(["other-grant"])
        XCTAssertNil(vm.relatedScan)
        XCTAssertNil(vm.currentRelatedGrantID)
        XCTAssertNil(vm.relatedReviewSnapshot)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        XCTAssertNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))

        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                     cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        vm.requestDetail(other)
        XCTAssertFalse(vm.isReviewingRelatedData)
        XCTAssertNil(vm.relatedReviewSnapshot)

        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                     cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                     cancelToken: CancellationToken())
        XCTAssertFalse(vm.isReviewingRelatedData)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
    }

    func testRelatedReviewPartialAndUnreadableAreNotSelectable() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review")
        var result = reviewFixture(app: app)
        result.status = .partial
        result.issues = [FfiApplicationRelatedIssue(locationLabel: "Cache",
            access: .permissionRequired, reason: "Cannot list")]
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
                                       relatedAccess: FixtureRelatedAccess(result: result))
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                     cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        XCTAssertEqual(vm.relatedScan?.status, .partial)
        XCTAssertEqual(vm.relatedScan?.issues.count, 1)
        vm.setRelatedCandidate("candidate-0", selected: true)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        XCTAssertNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
    }

    func testRelatedReviewEmptyAndInaccessibleResultsStayNonActionable() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review")
        var result = reviewFixture(app: app)
        result.files[0].access = .inaccessible
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
                                       relatedAccess: FixtureRelatedAccess(result: result))
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                     cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        XCTAssertNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))

        let empty = ApplicationsViewModel(engine: MockEmeraldEngine(),
            relatedAccess: FixtureRelatedAccess(result: FfiApplicationRelatedScanResult(
                appInventoryId: app.inventoryId, sourceAuthorityId: "fixture-authority",
                origin: .installed, status: .completed, files: [], issues: [])))
        empty.apps = [app]
        empty.requestDetail(app)
        try await empty.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                        cancelToken: CancellationToken())
        empty.openRelatedReview(inventoryID: app.inventoryId)
        XCTAssertTrue(empty.isReviewingRelatedData)
        XCTAssertEqual(empty.relatedScan?.files.count, 0)
        XCTAssertTrue(empty.relatedReviewSelectedIDs.isEmpty)
        XCTAssertNil(empty.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
    }

    func testRelatedReviewRejectsWeakOrDuplicateOpaqueCandidates() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review")
        var result = reviewFixture(app: app)
        result.files[0].evidenceStrength = .weak
        result.files[1].candidateId = result.files[0].candidateId
        result.files[1].classification = .attributable
        result.files[1].evidenceStrength = .strong
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
                                       relatedAccess: FixtureRelatedAccess(result: result))
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                     cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        XCTAssertNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))
    }

    func testCancelledSheetCallbackCannotExecuteReplacementConfirmation() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review")
        let scan = reviewFixture(app: app)
        let first = FfiApplicationRelatedTrashSelection(confirmationId: "confirmation-A",
            appInventoryId: app.inventoryId, items: [scan.files[0]], logicalSize: 5)
        let second = FfiApplicationRelatedTrashSelection(confirmationId: "confirmation-B",
            appInventoryId: app.inventoryId, items: [scan.files[0]], logicalSize: 5)
        let trash = RecordingRelatedTrash(selection: first)
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
            relatedAccess: FixtureRelatedAccess(result: scan), relatedTrash: trash)
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "grant", cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        await vm.beginRelatedTrashConfirmation(inventoryID: app.inventoryId)
        XCTAssertEqual(vm.relatedTrashConfirmation?.confirmationId, first.confirmationId)
        // Same delayed callback shape as the production sheet; do not simulate timing with sleep.
        let oldSheetMove = { await vm.moveConfirmedRelatedFilesToTrash(inventoryID: app.inventoryId, confirmationID: first.confirmationId) }
        vm.cancelRelatedTrashConfirmation(confirmationID: vm.relatedTrashConfirmation?.confirmationId ?? "missing")
        await trash.replaceSelection(second)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "grant", cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        await vm.beginRelatedTrashConfirmation(inventoryID: app.inventoryId)
        XCTAssertEqual(vm.relatedTrashConfirmation?.confirmationId, second.confirmationId)
        vm.cancelRelatedTrashConfirmation(confirmationID: first.confirmationId)
        XCTAssertEqual(vm.relatedTrashConfirmation?.confirmationId, second.confirmationId, "Old Cancel cannot dismiss the new sheet")
        await oldSheetMove()
        let executions = await trash.executionCount()
        XCTAssertEqual(executions, 0, "A cancelled sheet must not execute the new confirmation")
        XCTAssertEqual(vm.relatedTrashConfirmation?.confirmationId, second.confirmationId)
    }

    func testRelatedTrashConfirmationBindsExactCandidateAndCancelCannotExecute() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review")
        let scan = reviewFixture(app: app)
        let trash = RecordingRelatedTrash(selection: FfiApplicationRelatedTrashSelection(
            confirmationId: "confirmation", appInventoryId: app.inventoryId,
            items: [scan.files[0]], logicalSize: 5
        ))
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
            relatedAccess: FixtureRelatedAccess(result: scan), relatedTrash: trash)
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "grant", cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        await vm.beginRelatedTrashConfirmation(inventoryID: app.inventoryId)
        XCTAssertEqual(vm.relatedTrashConfirmation?.items.map(\.candidateId), ["candidate-0"])
        let prepared = await trash.prepared()
        XCTAssertEqual(prepared?.candidateIDs, ["candidate-0"])
        XCTAssertEqual(prepared?.grantID, "grant")
        XCTAssertEqual(prepared?.scanID, "fixture-authority")
        vm.cancelRelatedTrashConfirmation(confirmationID: vm.relatedTrashConfirmation?.confirmationId ?? "missing")
        await vm.moveConfirmedRelatedFilesToTrash(inventoryID: app.inventoryId, confirmationID: "confirmation")
        XCTAssertNil(vm.relatedTrashConfirmation)
        XCTAssertNil(vm.relatedReviewSnapshot)
        let executions = await trash.executionCount()
        XCTAssertEqual(executions, 0)
    }

    func testRelatedTrashPublishesOnlyConfirmedReceiptsAndConsumesReview() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review")
        let scan = reviewFixture(app: app)
        let trash = RecordingRelatedTrash(selection: FfiApplicationRelatedTrashSelection(
            confirmationId: "confirmation", appInventoryId: app.inventoryId,
            items: [scan.files[0]], logicalSize: 5
        ), result: FfiApplicationRelatedTrashResult(
            terminal: .partial,
            items: [FfiApplicationRelatedTrashReceipt(candidateId: "candidate-0", safeName: "item-0",
                logicalSize: 5, terminal: .movedToTrash),
                FfiApplicationRelatedTrashReceipt(candidateId: "other", safeName: "other",
                    logicalSize: 8, terminal: .failed)],
            confirmedMovedCount: 1, confirmedMovedLogicalBytes: 5
        ))
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
            relatedAccess: FixtureRelatedAccess(result: scan), relatedTrash: trash)
        vm.apps = [app]
        vm.requestDetail(app)
        try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "grant", cancelToken: CancellationToken())
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        await vm.beginRelatedTrashConfirmation(inventoryID: app.inventoryId)
        await vm.moveConfirmedRelatedFilesToTrash(inventoryID: app.inventoryId, confirmationID: "confirmation")
        XCTAssertEqual(vm.relatedTrashResult?.confirmedMovedCount, 1)
        XCTAssertEqual(vm.relatedTrashResult?.confirmedMovedLogicalBytes, 5)
        XCTAssertNil(vm.relatedReviewSnapshot)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        await vm.moveConfirmedRelatedFilesToTrash(inventoryID: app.inventoryId, confirmationID: "confirmation")
        let executions = await trash.executionCount()
        XCTAssertEqual(executions, 1)
    }

    func testRelatedTrashRunningStopPreservesConfirmedReceipts() async throws {
        for terminal: FfiApplicationRelatedTrashTerminal in [.runningApp, .runningAppUnavailable] {
            let app = makeApp(bundleId: "com.example.review", name: "Review")
            var scan = reviewFixture(app: app)
            scan.files[1].classification = .attributable
            scan.files[1].evidenceStrength = .strong
            scan.files[1].trashEligible = true
            let selected = Array(scan.files.prefix(2))
            let total = selected.reduce(UInt64(0)) { $0 + ($1.logicalSize ?? 0) }
            let receipts = selected.enumerated().map { index, file in
                FfiApplicationRelatedTrashReceipt(candidateId: file.candidateId, safeName: file.safeName,
                    logicalSize: file.logicalSize ?? 0, terminal: index == 0 ? .movedToTrash : .skipped)
            }
            let trash = RecordingRelatedTrash(selection: FfiApplicationRelatedTrashSelection(
                confirmationId: "confirmation", appInventoryId: app.inventoryId,
                items: selected, logicalSize: total
            ), result: FfiApplicationRelatedTrashResult(terminal: terminal, items: receipts,
                confirmedMovedCount: 1, confirmedMovedLogicalBytes: receipts[0].logicalSize))
            let vm = ApplicationsViewModel(engine: MockEmeraldEngine(),
                relatedAccess: FixtureRelatedAccess(result: scan), relatedTrash: trash)
            vm.apps = [app]
            vm.requestDetail(app)
            try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "grant", cancelToken: CancellationToken())
            vm.openRelatedReview(inventoryID: app.inventoryId)
            selected.forEach { vm.setRelatedCandidate($0.candidateId, selected: true) }
            await vm.beginRelatedTrashConfirmation(inventoryID: app.inventoryId)
            await vm.moveConfirmedRelatedFilesToTrash(inventoryID: app.inventoryId, confirmationID: "confirmation")
            XCTAssertEqual(vm.relatedTrashResult?.terminal, terminal)
            XCTAssertEqual(vm.relatedTrashResult?.items, receipts)
            XCTAssertEqual(vm.relatedTrashResult?.confirmedMovedCount, 1)
            XCTAssertEqual(vm.relatedTrashResult?.confirmedMovedLogicalBytes, receipts[0].logicalSize)
            XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
        }
    }

    func testDetailDoneButtonOwnsInitialAppKitFocus() throws {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 520, height: 460),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let done = ApplicationDetailDoneButton.DoneButton()
        try XCTUnwrap(window.contentView).addSubview(done)
        XCTAssertTrue(window.autorecalculatesKeyViewLoop,
                      "The native footer must not freeze the mixed SwiftUI/AppKit Tab loop")
        XCTAssertTrue(window.initialFirstResponder === done)
        XCTAssertTrue(window.firstResponder === done)
        // A newly mounted detail footer after Review uses the same guard.
        done.removeFromSuperview()
        let replacement = ApplicationDetailDoneButton.DoneButton()
        try XCTUnwrap(window.contentView).addSubview(replacement)
        XCTAssertTrue(window.initialFirstResponder === replacement)
        XCTAssertTrue(window.firstResponder === replacement)
    }

    func testDetailDoneReattachmentDoesNotStealKeyboardFocus() throws {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 520, height: 460),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let content = try XCTUnwrap(window.contentView)
        let done = ApplicationDetailDoneButton.DoneButton()
        content.addSubview(done)
        let other = NSButton(title: "Synthetic next action", target: nil, action: nil)
        content.addSubview(other)
        XCTAssertTrue(window.makeFirstResponder(other))
        done.removeFromSuperview()
        content.addSubview(done)
        XCTAssertTrue(window.firstResponder === other,
                      "Reparenting an existing footer must not undo the user's focus movement")
    }

    func testReviewSearchOwnsAppKitFocusAndPublishesEdits() throws {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 520, height: 460),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let search = ApplicationRelatedSearchField.SearchField()
        var query = ""
        var cancelled = false
        let delegate = ApplicationRelatedSearchField.Coordinator(
            text: Binding(get: { query }, set: { query = $0 }), cancel: { cancelled = true })
        search.delegate = delegate
        try XCTUnwrap(window.contentView).addSubview(search)
        XCTAssertTrue(window.initialFirstResponder === search)
        let editor = try XCTUnwrap(search.currentEditor() as? NSTextView)
        editor.insertText("com.apple.dt.Xcode", replacementRange: NSRange(location: 0, length: 0))
        XCTAssertEqual(query, "com.apple.dt.Xcode")
        ApplicationRelatedSearchField.synchronizeText("co", in: search)
        XCTAssertEqual(editor.string, "com.apple.dt.Xcode", "A queued render must not truncate an active edit")
        editor.doCommand(by: #selector(NSResponder.cancelOperation(_:)))
        XCTAssertTrue(cancelled)
    }

    func testLateScanCannotRestoreCancelledReviewAfterGrantRevoke() async throws {
        let app = makeApp(bundleId: "com.example.review", name: "Review")
        let fixture = reviewFixture(app: app)
        let access = DeferredRelatedAccess()
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), relatedAccess: access)
        vm.apps = [app]
        vm.requestDetail(app)

        let first = Task {
            try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                         cancelToken: CancellationToken())
        }
        await access.waitUntilStarted()
        await access.complete(fixture)
        try await first.value
        vm.openRelatedReview(inventoryID: app.inventoryId)
        vm.setRelatedCandidate("candidate-0", selected: true)
        XCTAssertNotNil(vm.prepareRelatedReviewSnapshot(inventoryID: app.inventoryId))

        let late = Task {
            try await vm.scanRelatedData(inventoryID: app.inventoryId, grantID: "fixture-grant",
                                         cancelToken: CancellationToken())
        }
        await access.waitUntilStarted()
        XCTAssertNil(vm.relatedReviewSnapshot)
        vm.invalidateRelatedScanIfGrantMissing([])
        await access.complete(fixture)
        try await late.value

        XCTAssertNil(vm.relatedScan)
        XCTAssertNil(vm.relatedReviewSnapshot)
        XCTAssertFalse(vm.isReviewingRelatedData)
        XCTAssertTrue(vm.relatedReviewSelectedIDs.isEmpty)
    }

    private func reviewFixture(app: FfiInstalledApp) -> FfiApplicationRelatedScanResult {
        let types: [FfiApplicationRelatedClassification] = [
            .attributable, .shared, .userDocument, .ambiguous
        ]
        let sizes: [UInt64] = [5, 6, 8, 10]
        return FfiApplicationRelatedScanResult(
            appInventoryId: app.inventoryId,
            sourceAuthorityId: "fixture-authority",
            origin: .installed,
            status: .completed,
            files: types.enumerated().map { index, type in
                FfiApplicationRelatedFile(
                    candidateId: "candidate-\(index)",
                    appInventoryId: app.inventoryId,
                    sourceAuthorityId: "fixture-authority",
                    safeName: "item-\(index)",
                    locationLabel: "Cache",
                    logicalSize: sizes[index],
                    classification: type,
                    evidenceStrength: index == 0 ? .strong : .nonExclusive,
                    attributionReason: "fixture",
                    access: .readable,
                    isDirectory: false,
                    trashEligible: index == 0
                )
            }, issues: []
        )
    }

    func testSelectedRelatedBridgeReadsSyntheticFolderOnly() async throws {
        let installed = try await EmeraldBridge.shared.listInstalledApps()
        // A bundle ID that several installed apps share is never attributable (CI runners carry
        // several Xcodes), so the fixture is named after an app whose ID is unique on this Mac.
        let counts = Dictionary(installed.map { ($0.bundleId, 1) }, uniquingKeysWith: +)
        let unique = installed.filter { app in
            counts[app.bundleId] == 1 && app.bundleId.contains(".")
                && !app.bundleId.hasPrefix("com.unknown.")
                && app.bundleId.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || "._-".contains($0)) }
        }
        let app = try XCTUnwrap(unique.first { $0.bundleId == "com.apple.dt.Xcode" } ?? unique.first)
        let fixture = FileManager.default.temporaryDirectory
            .appendingPathComponent("emerald-u3-related-\(UUID().uuidString)", isDirectory: true)
            .resolvingSymlinksInPath()
        defer { try? FileManager.default.removeItem(at: fixture) }
        let caches = fixture.appendingPathComponent("Library/Caches", isDirectory: true)
        try FileManager.default.createDirectory(at: caches, withIntermediateDirectories: true)
        try Data("fixture".utf8).write(to: caches.appendingPathComponent(app.bundleId))
        let group = fixture.appendingPathComponent("Library/Group Containers", isDirectory: true)
        try FileManager.default.createDirectory(at: group, withIntermediateDirectories: true)
        try Data("shared".utf8).write(to: group.appendingPathComponent(app.bundleId))
        let support = fixture.appendingPathComponent("Library/Application Support", isDirectory: true)
        try FileManager.default.createDirectory(at: support, withIntermediateDirectories: true)
        try Data("weak".utf8).write(to: support.appendingPathComponent(app.name))
        let documents = fixture.appendingPathComponent("Documents", isDirectory: true)
        try FileManager.default.createDirectory(at: documents, withIntermediateDirectories: true)
        try Data("personal".utf8).write(to: documents.appendingPathComponent("\(app.name) Notes.txt"))
        try Data("not a directory".utf8).write(
            to: fixture.appendingPathComponent("Library/Preferences")
        )
        let authority = try await EmeraldBridge.shared.registerSelectedRoot(scopedURL: fixture)
        defer { EmeraldBridge.shared.revokeSelectedRoot(authorityID: authority.authorityID) }

        let result = try await EmeraldBridge.shared.scanApplicationRelatedSelectedRoot(
            inventoryID: app.inventoryId,
            authorityID: authority.authorityID,
            cancelToken: CancellationToken()
        )
        XCTAssertEqual(result.status, .partial)
        XCTAssertEqual(result.files.count, 4)
        XCTAssertEqual(
            Set(result.files.map(\.classification)),
            Set([.attributable, .shared, .userDocument, .ambiguous])
        )
        XCTAssertEqual(
            result.files.first(where: { $0.classification == .attributable })?.logicalSize,
            7
        )
        XCTAssertTrue(result.files.allSatisfy { $0.appInventoryId == app.inventoryId })
        XCTAssertTrue(result.issues.contains { $0.access == .inaccessible })
        XCTAssertFalse(String(describing: result).contains(fixture.path))
    }

    // MARK: - App Store workspace capability truth

    func testWorkspaceTabsExposeInventoryHistoricalObservationsAndOfficialUpdates() {
        XCTAssertEqual(ApplicationsView.Tab.allCases, [.inventory, .observations, .updates])
    }

    func testAppStoreApplicationRequiresFinderHandoffAndPromisesNoMutation() {
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine())
        let app = makeApp(
            bundleId: "com.example.store",
            name: "Store App",
            isAppStore: true
        )

        let capabilities = vm.removalCapabilities(for: app)

        XCTAssertFalse(capabilities.canRemoveCoreBundle)
        XCTAssertFalse(capabilities.canRemoveUserSupportFiles)
        XCTAssertFalse(capabilities.canRemoveCaches)
        XCTAssertFalse(capabilities.canRemovePreferences)
        XCTAssertTrue(capabilities.requiresUserInteraction)
        XCTAssertEqual(capabilities.primaryAction, .revealInFinder)
    }

    func testDirectApplicationStillRequiresFinderWhilePermanentMutationIsUnavailable() {
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine())
        let app = makeApp(bundleId: "com.example.direct", name: "Direct App")

        let capabilities = vm.removalCapabilities(for: app)

        XCTAssertFalse(capabilities.canRemoveCoreBundle)
        XCTAssertEqual(capabilities.primaryAction, .revealInFinder)
        XCTAssertTrue(capabilities.requiresUserInteraction)
    }

    func testUnsupportedRemovalDoesNotCapturePreviewOrMutate() async {
        let mock = MockEmeraldEngine()
        let vm = ApplicationsViewModel(engine: mock)
        let app = makeApp(bundleId: "com.example.store", isAppStore: true)

        await vm.requestUninstall(app)

        XCTAssertEqual(mock.previewUninstallInvocations, 0)
        XCTAssertNil(vm.pendingUninstall)
        XCTAssertNil(vm.pendingPreview)
    }

    func testFinderHandoffUsesOpaqueInventoryIDAndReportsDispatch() async {
        let finder = RecordingApplicationsFinderHandoff(
            result: FfiStorageItemActionResult(terminal: .dispatched, reason: .notApplicable)
        )
        let app = makeApp(bundleId: "com.example.finder", name: "Finder App")
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), finderHandoff: finder)

        await vm.revealInFinder(app)

        XCTAssertEqual(finder.inventoryIDs, [app.inventoryId])
        if case .success(let message) = vm.feedbackEvent {
            XCTAssertTrue(message.contains(app.name))
        } else {
            XCTFail("Expected Finder dispatch feedback")
        }
    }

    func testFinderIdentityChangeRequiresInventoryRefresh() async {
        let finder = RecordingApplicationsFinderHandoff(
            result: FfiStorageItemActionResult(terminal: .rejected, reason: .identityChanged)
        )
        let app = makeApp(bundleId: "com.example.changed")
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), finderHandoff: finder)

        await vm.revealInFinder(app)

        XCTAssertEqual(vm.inventoryState, .changed)
        if case .error(let message) = vm.feedbackEvent {
            XCTAssertTrue(message.localizedCaseInsensitiveContains("refresh"))
        } else {
            XCTFail("Expected changed-inventory feedback")
        }
    }

    // MARK: - loadAll

    func testLoadAll_populatesListAndOverview() async {
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success([
            makeApp(bundleId: "com.huge", size: 5_000),
            makeApp(bundleId: "com.tiny", size: 100),
        ])
        mock.checkUpdatesCachedResult = FfiUpdateCheckResult(
            updatableApps: [
                FfiUpdatableApp(name: "Huge", bundleId: "opaque-update-id", path: "com.huge",
                                currentVersion: "1.0", latestVersion: "2.0", updateSource: "Sparkle (In-App)", availability: .officialHandoffRequired),
            ],
            totalChecked: 2,
            brewCaskOutdated: 1,
            masOutdated: 0,
            sparkleCapable: 0,
            osUpdateStatus: .unknown,
            osUpdateVersion: "",
            osUpdateRequiresRestart: false,
            scanDurationMs: 0
        )
        mock.lastUpdateCheckTimestampResult = 1_700_000_000
        let vm = ApplicationsViewModel(engine: mock)

        await vm.loadAll()

        XCTAssertEqual(vm.apps.count, 2)
        XCTAssertEqual(vm.totalApps, 2)
        XCTAssertEqual(vm.totalDiskUsage, 5_100, "Header overview must reflect the same list the All-Apps tab sees so the 'Apps / Disk Usage' counters never drift")
        XCTAssertEqual(vm.updatesAvailable, 1)
        XCTAssertEqual(vm.lastCheckTimestamp, 1_700_000_000)
        XCTAssertTrue(vm.overviewLoaded)
        XCTAssertFalse(vm.isLoading)
        XCTAssertEqual(vm.updateIndex.keys.sorted(), ["com.huge"])
        XCTAssertEqual(mock.listInstalledAppsInvocations, 1)
        XCTAssertEqual(mock.checkUpdatesCachedInvocations, 1)
        XCTAssertEqual(mock.checkUpdatesCachedLastBrew, false)
        XCTAssertEqual(mock.checkUpdatesCachedLastMas, true)
        XCTAssertEqual(mock.checkUpdatesCachedLastSparkle, true)
        XCTAssertEqual(mock.lastUpdateCheckTimestampInvocations, 1)
    }

    func testLoadAll_doesNotClaimReceiptInventoryIsAnAvailableUpdate() async {
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success([
            makeApp(bundleId: "com.apple.iWork.Pages", name: "Pages"),
        ])
        mock.checkUpdatesCachedResult = FfiUpdateCheckResult(
            updatableApps: [
                FfiUpdatableApp(
                    name: "Pages", bundleId: "opaque-update-id", path: "com.apple.iWork.Pages",
                    currentVersion: "14.4", latestVersion: "", updateSource: "Mac App Store",
                    availability: .officialHandoffRequired
                ),
            ],
            totalChecked: 1,
            brewCaskOutdated: 0,
            masOutdated: 0,
            sparkleCapable: 0,
            osUpdateStatus: .unknown,
            osUpdateVersion: "",
            osUpdateRequiresRestart: false,
            scanDurationMs: 0
        )
        let vm = ApplicationsViewModel(engine: mock)

        await vm.loadAll()

        XCTAssertEqual(vm.updatesAvailable, 0)
        XCTAssertNil(
            vm.updateIndex["com.apple.iWork.Pages"],
            "A receipt proves App Store ownership, not that Apple has an update available"
        )
    }

    func testOfficialAppStoreHandoffReportsOpeningWithoutUpdateCompletion() async {
        let handoff = RecordingMacAppStoreHandoff(result: true)
        let vm = ApplicationsViewModel(
            engine: MockEmeraldEngine(),
            appStoreHandoff: handoff
        )

        await vm.openOfficialAppStore()

        XCTAssertEqual(handoff.invocations, 1)
        if case .success(let message) = vm.feedbackEvent {
            XCTAssertEqual(message, String(localized: "updater.openAppStore"))
            XCTAssertFalse(message.localizedCaseInsensitiveContains("updated"))
        } else {
            XCTFail("Expected truthful App Store-open feedback")
        }
    }

    func testLoadAll_listFailureSurfacesFeedbackAndKeepsOverviewLoaded() async {
        struct ListFailure: LocalizedError {
            var errorDescription: String? { "stub-launchservices-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .failure(ListFailure())
        let vm = ApplicationsViewModel(engine: mock)

        await vm.loadAll()

        XCTAssertEqual(vm.apps.count, 0)
        XCTAssertTrue(vm.overviewLoaded, "Even a list-failure must mark overview as loaded so the spinner is replaced with zero-state counters instead of spinning forever")
        if case .error(let msg) = vm.feedbackEvent {
            XCTAssertTrue(msg.contains("Something went wrong"), msg)
            XCTAssertFalse(msg.contains("stub-"), "the engine's own text stays private")
        } else {
            XCTFail("Expected .error feedback, got \(String(describing: vm.feedbackEvent))")
        }
    }

    // MARK: - filteredApps

    func testFilteredApps_searchByNameCaseInsensitive() async {
        let vm = makeLoadedVM(with: [
            makeApp(bundleId: "com.firefox", name: "Firefox"),
            makeApp(bundleId: "com.vscode", name: "Visual Studio Code"),
            makeApp(bundleId: "com.slack", name: "Slack"),
        ])

        vm.searchText = "fire"
        XCTAssertEqual(vm.filteredApps.map(\.name), ["Firefox"])

        vm.searchText = "VIS"
        XCTAssertEqual(vm.filteredApps.map(\.name), ["Visual Studio Code"])
    }

    // MARK: - Unused filter

    func testLoadAll_populatesUnusedBundleSet() async {
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success([
            makeApp(bundleId: "com.fresh"),
            makeApp(bundleId: "com.stale"),
        ])
        mock.unusedAppBundleIdsResult = .success(["com.stale"])
        let vm = ApplicationsViewModel(engine: mock)

        await vm.loadAll()

        XCTAssertEqual(vm.unusedBundles, Set(["com.stale"]))
        XCTAssertEqual(mock.unusedAppBundleIdsInvocations, 1)
        XCTAssertEqual(vm.unusedAppCount, 1, "Count counts only bundle IDs that are still in `apps` — Spotlight may flag a path that LaunchServices forgot")
    }

    func testLoadAll_unusedFailureLeavesEmptySetAndDoesNotEmitFeedback() async {
        struct UnusedFailure: LocalizedError {
            var errorDescription: String? { "stub-spotlight-unavailable" }
        }
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success([makeApp(bundleId: "com.app")])
        mock.unusedAppBundleIdsResult = .failure(UnusedFailure())
        let vm = ApplicationsViewModel(engine: mock)

        await vm.loadAll()

        XCTAssertTrue(vm.unusedBundles.isEmpty, "A Spotlight outage must not break the rest of the panel — the chip just shows 0")
        XCTAssertNil(vm.feedbackEvent, "Unused-fetch failure is non-essential and must not surface as user feedback (would crowd actual list/uninstall errors)")
        XCTAssertTrue(vm.overviewLoaded)
        XCTAssertEqual(vm.inventoryState, .partial, "A metadata outage must remain visible as partial inventory instead of looking fully verified")
    }

    func testLoadAllPublishesRunningApplicationState() async {
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success([
            makeApp(bundleId: "com.example.running"),
            makeApp(bundleId: "com.example.stopped"),
        ])
        let vm = ApplicationsViewModel(
            engine: mock,
            runningApplications: StaticRunningApplicationProvider(["com.example.running"])
        )

        await vm.loadAll()

        XCTAssertEqual(vm.runningBundles, ["com.example.running"])
        XCTAssertEqual(vm.inventoryState, .complete)
    }

    func testFilteredApps_unusedFilterNarrowsToUnusedBundleSet() async {
        let vm = makeLoadedVM(with: [
            makeApp(bundleId: "com.daily", name: "Daily"),
            makeApp(bundleId: "com.abandoned1", name: "Abandoned1"),
            makeApp(bundleId: "com.abandoned2", name: "Abandoned2"),
        ])
        vm.unusedBundles = Set(["com.abandoned1", "com.abandoned2"])

        vm.filter = .unused
        XCTAssertEqual(vm.filteredApps.map(\.bundleId).sorted(),
                       ["com.abandoned1", "com.abandoned2"])

        vm.filter = .all
        XCTAssertEqual(vm.filteredApps.count, 3, "Switching back to .all must restore the full list — filter state is presentation-only, never a destructive trim")
    }

    func testFilteredApps_unusedFilterComposesWithSearch() async {
        let vm = makeLoadedVM(with: [
            makeApp(bundleId: "com.alpha", name: "Alpha"),
            makeApp(bundleId: "com.beta", name: "Beta"),
            makeApp(bundleId: "com.alphabet", name: "Alphabet"),
        ])
        vm.unusedBundles = Set(["com.alpha", "com.alphabet"])
        vm.filter = .unused
        vm.searchText = "alpha"

        XCTAssertEqual(vm.filteredApps.map(\.bundleId).sorted(),
                       ["com.alpha", "com.alphabet"],
                       "Search must run AFTER the filter so 'unused + alpha' returns 2, not 3 (would otherwise leak a non-unused match)")
    }

    func testUnusedAppCount_excludesBundlesNotInList() async {
        let vm = makeLoadedVM(with: [
            makeApp(bundleId: "com.present", name: "Present"),
        ])
        vm.unusedBundles = Set(["com.present", "com.gone-since-last-scan"])

        XCTAssertEqual(vm.unusedAppCount, 1, "Engine snapshot of unused IDs can outlive a list refresh — count must clamp to apps still installed")
    }

    func testFilteredApps_emptySearchReturnsAllSorted() async {
        let vm = makeLoadedVM(with: [
            makeApp(bundleId: "com.small", size: 100, name: "Small"),
            makeApp(bundleId: "com.huge", size: 9_000, name: "Huge"),
            makeApp(bundleId: "com.medium", size: 500, name: "Medium"),
        ])

        vm.sortOrder = .sizeDescending
        XCTAssertEqual(vm.filteredApps.map(\.bundleId), ["com.huge", "com.medium", "com.small"])

        vm.sortOrder = .sizeAscending
        XCTAssertEqual(vm.filteredApps.map(\.bundleId), ["com.small", "com.medium", "com.huge"])

        vm.sortOrder = .nameAscending
        XCTAssertEqual(vm.filteredApps.map(\.name), ["Huge", "Medium", "Small"])

        vm.sortOrder = .nameDescending
        XCTAssertEqual(vm.filteredApps.map(\.name), ["Small", "Medium", "Huge"])
    }

    // MARK: - Selection helpers

    func testSelectAll_respectsSearchFilter() async {
        let vm = makeLoadedVM(with: [
            makeApp(bundleId: "com.firefox", name: "Firefox"),
            makeApp(bundleId: "com.vscode", name: "VSCode"),
            makeApp(bundleId: "com.slack", name: "Slack"),
        ])

        vm.searchText = "fire"
        vm.selectionMode = true
        vm.selectAll()

        XCTAssertEqual(vm.selectedBundles, ["com.firefox"], "⌘A must follow the active filter — Finder semantics — so users don't accidentally select rows they can't see")
    }

    func testToggleSelection_addsAndRemoves() async {
        let vm = makeLoadedVM(with: [makeApp(bundleId: "com.x")])
        let app = vm.apps[0]

        vm.toggleSelection(app)
        XCTAssertTrue(vm.selectedBundles.contains("com.x"))

        vm.toggleSelection(app)
        XCTAssertFalse(vm.selectedBundles.contains("com.x"))
    }

    func testExcludedAppIsShownButCannotBeSelectedOrUninstalled() async {
        var excluded = makeApp(bundleId: "com.kept", name: "Kept")
        excluded.excluded = true
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine(), distributionCapabilities: .applicationMutationTestFixture)
        vm.apps = [excluded, makeApp(bundleId: "com.other", name: "Other")]
        vm.selectionMode = true

        vm.toggleSelection(vm.apps[0])
        XCTAssertTrue(vm.selectedBundles.isEmpty)
        vm.selectAll()
        XCTAssertEqual(vm.selectedBundles, ["com.other"])

        await vm.requestUninstall(excluded)
        XCTAssertNil(vm.pendingUninstall)
        XCTAssertNil(vm.pendingPreview)
    }

    func testExitSelectionMode_clearsSelection() async {
        let vm = makeLoadedVM(with: [makeApp(bundleId: "com.x"), makeApp(bundleId: "com.y")])
        vm.selectionMode = true
        vm.selectedBundles = ["com.x", "com.y"]

        vm.exitSelectionMode()

        XCTAssertFalse(vm.selectionMode)
        XCTAssertTrue(vm.selectedBundles.isEmpty)
    }

    func testSelectedTotalSize_clampsToCurrentList() async {
        let vm = makeLoadedVM(with: [
            makeApp(bundleId: "com.a", size: 100),
            makeApp(bundleId: "com.b", size: 200),
        ])
        vm.selectedBundles = ["com.a", "com.b", "com.ghost"] // ghost not in list

        XCTAssertEqual(vm.selectedTotalSize, 300, "Total must filter out bundles that no longer exist — otherwise stale selection inflates the bulk preview")
    }

    func testAllFilteredSelected_falseWhenListEmpty() async {
        let vm = ApplicationsViewModel(engine: MockEmeraldEngine())
        XCTAssertFalse(vm.allFilteredSelected, "Empty list must not gray out 'Select All' as if work were complete — the button should stay disabled separately")
    }

    func testSelectedUpdateCount_intersectsUpdateIndex() async {
        let vm = makeLoadedVM(with: [
            makeApp(bundleId: "com.a"),
            makeApp(bundleId: "com.b"),
            makeApp(bundleId: "com.c"),
        ])
        vm.updateIndex = [
            "com.b": makeUpdate(bundleId: "com.b"),
            "com.c": makeUpdate(bundleId: "com.c"),
        ]
        vm.selectedBundles = ["com.a", "com.b"]

        XCTAssertEqual(vm.selectedUpdateCount, 1, "Only the intersection of selected bundles AND the update index counts — drives the 'Update Selected (N)' button label")
    }

    // MARK: - Single update

    func testRunUpdate_appStoreHandoffKeepsPendingRowAndNeverExecutesInstaller() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox", name: "Firefox")])
        vm.updateIndex = ["com.firefox": makeUpdate(bundleId: "opaque-update")]
        vm.updatesAvailable = 1

        await vm.runUpdate(vm.apps[0])

        XCTAssertEqual(mock.handoffMacAppStoreInvocations, 1)
        XCTAssertEqual(mock.updateSingleAppInvocations, 0)
        XCTAssertNotNil(vm.updateIndex["com.firefox"], "A handoff is not installation success")
        XCTAssertEqual(vm.updatesAvailable, 1)
        XCTAssertNil(vm.updatingBundle)
        if case .success = vm.feedbackEvent {} else { XCTFail("Expected .success feedback") }
    }

    func testRunUpdate_failedHandoffPreservesRow() async {
        let mock = MockEmeraldEngine()
        mock.handoffMacAppStoreResult = FfiAppUpdateResult(
            updateId: "", name: "App Store", updateSource: "Mac App Store",
            terminal: .failed, reason: .handoffFailed,
            outcome: "Failed: HandoffFailed"
        )
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox", name: "Firefox")])
        vm.updateIndex = ["com.firefox": makeUpdate(bundleId: "com.firefox")]

        await vm.runUpdate(vm.apps[0])

        XCTAssertNotNil(vm.updateIndex["com.firefox"], "Failed update must keep the row in the update index — that is the user's only signal an update is still pending")
        if case .error(let msg) = vm.feedbackEvent {
            XCTAssertTrue(msg.contains("Firefox"))
            XCTAssertTrue(msg.contains("Failed: HandoffFailed"))
        } else {
            XCTFail("Expected .error feedback")
        }
    }

    func testRunUpdate_skipsWhenNotInUpdateIndex() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox")])
        // updateIndex left empty

        await vm.runUpdate(vm.apps[0])

        XCTAssertEqual(mock.handoffMacAppStoreInvocations, 0, "Engine must not be invoked for an app the cache says has no update — the index is the source of truth")
    }

    func testRunUpdate_blockedWhenUpdateAlreadyInProgress() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox")])
        vm.updateIndex = ["com.firefox": makeUpdate(bundleId: "com.firefox")]
        vm.updatingBundle = "com.busy" // simulate in-flight

        await vm.runUpdate(vm.apps[0])

        XCTAssertEqual(mock.handoffMacAppStoreInvocations, 0, "Reentrancy guard must block overlapping handoffs")
    }

    // MARK: - Single uninstall

    func testRunUninstall_success_removesAppAndUpdatesOverview() async {
        let mock = MockEmeraldEngine()
        mock.uninstallAppResult = .success(
            FfiUninstallResult(appName: "Firefox", bytesFreed: 100_000_000, leftoversFound: 4)
        )
        let vm = makeLoadedVM(engine: mock, with: [
            makeApp(bundleId: "com.firefox", size: 100_000_000, name: "Firefox"),
            makeApp(bundleId: "com.other", size: 50_000_000, name: "Other"),
        ])
        vm.updateIndex = ["com.firefox": makeUpdate(bundleId: "com.firefox")]
        vm.updatesAvailable = 1
        vm.totalApps = 2
        vm.totalDiskUsage = 150_000_000

        await vm.requestUninstall(vm.apps[0])
        await vm.runUninstall(vm.apps[0])

        XCTAssertEqual(vm.apps.map(\.bundleId), ["com.other"])
        XCTAssertNil(vm.updateIndex["com.firefox"])
        XCTAssertEqual(vm.updatesAvailable, 0)
        XCTAssertEqual(vm.totalApps, 1)
        XCTAssertEqual(vm.totalDiskUsage, 50_000_000, "Header totals must update in lock-step so the user sees confirmation in the overview, not stale numbers")
        XCTAssertNil(vm.uninstallingBundle)
        if case .success(let msg) = vm.feedbackEvent {
            XCTAssertTrue(msg.contains("Firefox"))
        } else {
            XCTFail("Expected .success feedback")
        }
    }

    func testRunUninstall_failure_keepsRow() async {
        struct UninstallFailure: LocalizedError {
            var errorDescription: String? { "stub-fda-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.uninstallAppResult = .failure(UninstallFailure())
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox", name: "Firefox")])

        await vm.requestUninstall(vm.apps[0])
        await vm.runUninstall(vm.apps[0])

        XCTAssertEqual(vm.apps.count, 1, "Failed uninstall must NOT remove the row — that would lose state without actually deleting anything")
        if case .error(let msg) = vm.feedbackEvent {
            XCTAssertTrue(msg.contains("Firefox"))
            XCTAssertFalse(msg.contains("stub-fda-denied"), "the engine's own text stays private")
        } else {
            XCTFail("Expected .error feedback")
        }
    }

    func testRunUninstall_blockedWhenUpdateInProgress() async {
        let mock = MockEmeraldEngine()
        mock.uninstallAppResult = .success(.empty)
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox")])
        vm.updatingBundle = "com.firefox"

        await vm.requestUninstall(vm.apps[0])
        await vm.runUninstall(vm.apps[0])

        XCTAssertEqual(mock.uninstallAppInvocations, 0, "Reentrancy guard must block — uninstalling mid-update can leave the system in a half-installed state")
    }

    func testRunUninstall_removesOnlyExactInventoryRowWhenBundleIdsDuplicate() async {
        let mock = MockEmeraldEngine()
        let first = FfiInstalledApp(
            inventoryId: "inventory-first", name: "Twin", bundleId: "com.example.twin",
            path: "first-safe-label", version: "1", size: 10, isAppStore: false
        )
        let second = FfiInstalledApp(
            inventoryId: "inventory-second", name: "Twin", bundleId: "com.example.twin",
            path: "second-safe-label", version: "1", size: 20, isAppStore: false
        )
        mock.uninstallAppResult = .success(FfiUninstallResult(
            inventoryId: second.inventoryId,
            appName: second.name,
            bytesFreed: second.size,
            leftoversFound: 0,
            appBundleRemoved: true
        ))
        let vm = makeLoadedVM(engine: mock, with: [first, second])

        await vm.requestUninstall(second)
        await vm.runUninstall(second)

        XCTAssertEqual(mock.previewUninstallLastInventoryId, second.inventoryId)
        XCTAssertEqual(vm.apps.map(\.inventoryId), [first.inventoryId])
    }

    func testRunUninstall_typedBundleFailureKeepsExactRow() async {
        let mock = MockEmeraldEngine()
        let app = makeApp(bundleId: "com.example.failed", name: "Failed")
        mock.uninstallAppResult = .success(FfiUninstallResult(
            inventoryId: app.inventoryId,
            appName: app.name,
            bytesFreed: 0,
            leftoversFound: 0,
            appBundleRemoved: false
        ))
        let vm = makeLoadedVM(engine: mock, with: [app])

        await vm.requestUninstall(app)
        await vm.runUninstall(app)

        XCTAssertEqual(vm.apps.map(\.inventoryId), [app.inventoryId])
        if case .error = vm.feedbackEvent {} else { XCTFail("Typed bundle failure must remain visible") }
    }

    // MARK: - Bulk update

    func testRunBulkUpdate_opensAppStoreOnceAndKeepsEveryPendingRow() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [
            makeApp(bundleId: "com.a", name: "A"),
            makeApp(bundleId: "com.b", name: "B"),
        ])
        vm.updateIndex = [
            "com.a": makeUpdate(bundleId: "com.a"),
            "com.b": makeUpdate(bundleId: "com.b"),
        ]
        vm.selectedBundles = ["com.a", "com.b"]

        await vm.runBulkUpdate()

        XCTAssertEqual(mock.handoffMacAppStoreInvocations, 1)
        XCTAssertEqual(mock.updateAllAppsInvocations, 0)
        XCTAssertEqual(mock.updateSingleAppInvocations, 0)
        XCTAssertFalse(vm.bulkActionRunning)
        XCTAssertEqual(Set(vm.updateIndex.keys), ["com.a", "com.b"], "A handoff never proves installation")
        if case .success = vm.feedbackEvent {} else { XCTFail("Expected official handoff feedback") }
    }

    func testRunBulkUpdate_sparkleOnlyShowsInAppInstructionWithoutExecution() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "app-a")])
        vm.updateIndex = [
            "app-a": makeUpdate(
                bundleId: "opaque-a",
                source: "Sparkle (In-App)",
                availability: .officialHandoffRequired
            ),
        ]
        vm.selectedBundles = ["app-a"]

        await vm.runBulkUpdate()

        XCTAssertEqual(mock.handoffMacAppStoreInvocations, 0)
        XCTAssertEqual(mock.updateAllAppsInvocations, 0)
        XCTAssertNotNil(vm.updateIndex["app-a"])
        if case .error = vm.feedbackEvent {} else { XCTFail("Expected in-app update instruction") }
    }

    func testRunBulkUpdate_emptyTargetsNoOp() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.a")])
        // No selection → no targets

        await vm.runBulkUpdate()

        XCTAssertEqual(mock.updateAllAppsInvocations, 0)
        XCTAssertNil(vm.feedbackEvent, "No-op bulk must not surface a misleading 'success' toast")
    }

    // MARK: - Bulk uninstall

    func testRunBulkUninstall_withoutConfirmation_performsZeroMutations() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.a")])
        vm.selectedBundles = ["com.a"]

        await vm.runBulkUninstall()

        XCTAssertEqual(mock.uninstallBatchInvocations, 0)
        XCTAssertEqual(vm.selectedBundles, ["com.a"])
    }

    func testRunBulkUninstall_usesExactlyConfirmedSelection() async {
        let mock = MockEmeraldEngine()
        mock.uninstallBatchResult = .success(FfiBatchUninstallResult(
            results: [
                FfiUninstallExecResult(appName: "A", bundleId: "com.a", bytesFreed: 0,
                                       succeededCount: 1, failedCount: 0, failedPaths: []),
            ], totalBytesFreed: 0, totalSucceeded: 1, totalFailed: 0
        ))
        let vm = makeLoadedVM(engine: mock, with: [
            makeApp(bundleId: "com.a"), makeApp(bundleId: "com.b"),
        ])
        vm.selectedBundles = ["com.a"]
        await vm.requestBulkUninstall()
        vm.selectedBundles = ["com.b"]

        await vm.runBulkUninstall()

        XCTAssertEqual(mock.uninstallBatchLastBundleIds, ["stub-uninstall-token-com.a"])
    }

    func testRunBulkUninstall_success_clearsSelectionAndExitsMode() async {
        let mock = MockEmeraldEngine()
        mock.uninstallBatchResult = .success(FfiBatchUninstallResult(
            results: [
                FfiUninstallExecResult(appName: "A", bundleId: "com.a", bytesFreed: 100_000_000,
                                       succeededCount: 1, failedCount: 0, failedPaths: []),
                FfiUninstallExecResult(appName: "B", bundleId: "com.b", bytesFreed: 100_000_000,
                                       succeededCount: 1, failedCount: 0, failedPaths: []),
            ],
            totalBytesFreed: 200_000_000,
            totalSucceeded: 2,
            totalFailed: 0
        ))
        let vm = makeLoadedVM(engine: mock, with: [
            makeApp(bundleId: "com.a", size: 100_000_000, name: "A"),
            makeApp(bundleId: "com.b", size: 100_000_000, name: "B"),
        ])
        vm.selectionMode = true
        vm.selectedBundles = ["com.a", "com.b"]
        vm.totalApps = 2
        vm.totalDiskUsage = 200_000_000

        await vm.requestBulkUninstall()
        await vm.runBulkUninstall()

        XCTAssertTrue(vm.apps.isEmpty)
        XCTAssertTrue(vm.selectedBundles.isEmpty)
        XCTAssertFalse(vm.selectionMode, "Empty selection after a successful batch must drop selection mode so the next launch starts clean")
        XCTAssertEqual(vm.totalApps, 0)
        XCTAssertEqual(vm.totalDiskUsage, 0)
        XCTAssertFalse(vm.pendingBulkUninstall)
        XCTAssertNil(vm.pendingBulkSummary)
        if case .success = vm.feedbackEvent {} else { XCTFail("Expected .success feedback") }
        XCTAssertEqual(mock.uninstallBatchLastBundleIds?.sorted(), [
            "stub-uninstall-token-com.a", "stub-uninstall-token-com.b"
        ])
        XCTAssertEqual(mock.uninstallBatchLastRemoveLeftovers, true)
    }

    func testRunBulkUninstall_partialFailure_surfacesPartialFeedback() async {
        let mock = MockEmeraldEngine()
        mock.uninstallBatchResult = .success(FfiBatchUninstallResult(
            results: [
                FfiUninstallExecResult(appName: "A", bundleId: "com.a", bytesFreed: 100_000_000,
                                       succeededCount: 1, failedCount: 0, failedPaths: []),
                FfiUninstallExecResult(appName: "B", bundleId: "com.b", bytesFreed: 0,
                                       succeededCount: 0, failedCount: 1, failedPaths: ["Mutation failed"]),
            ],
            totalBytesFreed: 100_000_000,
            totalSucceeded: 1,
            totalFailed: 1
        ))
        let vm = makeLoadedVM(engine: mock, with: [
            makeApp(bundleId: "com.a", size: 100_000_000),
            makeApp(bundleId: "com.b", size: 100_000_000),
        ])
        vm.selectedBundles = ["com.a", "com.b"]

        await vm.requestBulkUninstall()
        await vm.runBulkUninstall()

        if case .error(let msg) = vm.feedbackEvent {
            XCTAssertTrue(msg.contains("1"), "Partial-failure summary must surface succeeded count so the user knows some work landed")
        } else {
            XCTFail("Expected .error feedback for partial failure")
        }
    }

    // MARK: - Confirmation messages

    func testSingleConfirmMessage_fallbackBeforePreviewLoads() async {
        let vm = makeLoadedVM(with: [makeApp(bundleId: "com.firefox", size: 100_000_000, name: "Firefox")])
        // pendingPreview not set
        let message = vm.singleConfirmMessage(for: vm.apps[0])
        let expectedSize = UInt64(100_000_000).formattedBytes
        XCTAssertTrue(message.contains("Firefox"))
        XCTAssertTrue(message.contains(expectedSize), "Fallback must show the row's app.size as a useful approximation while the preview loads — got \(message)")
    }

    func testSingleConfirmMessage_previewIncludesLeftoverCount() async {
        let vm = makeLoadedVM(with: [makeApp(bundleId: "com.firefox", size: 100_000_000, name: "Firefox")])
        vm.pendingPreview = FfiUninstallPreview(
            capabilityToken: "firefox-token",
            appName: "Firefox",
            bundleId: "com.firefox",
            paths: [
                "/Applications/Firefox.app",
                "/Users/x/Library/Application Support/Firefox",
                "/Users/x/Library/Caches/org.mozilla.firefox",
            ],
            totalSize: 250_000_000,
            warnings: []
        )

        let message = vm.singleConfirmMessage(for: vm.apps[0])

        XCTAssertTrue(message.contains("Firefox"))
        XCTAssertTrue(message.contains("2"), "Leftover count = paths.count - 1 (the .app bundle itself), surfaced so users see the cleanup scope")
    }

    func testSingleConfirmMessage_includesWarningsWhenPresent() async {
        let vm = makeLoadedVM(with: [makeApp(bundleId: "com.firefox", name: "Firefox")])
        vm.pendingPreview = FfiUninstallPreview(
            capabilityToken: "warning-token",
            appName: "Firefox",
            bundleId: "com.firefox",
            paths: ["/Applications/Firefox.app"],
            totalSize: 0,
            warnings: ["App is currently running"]
        )

        let message = vm.singleConfirmMessage(for: vm.apps[0])
        XCTAssertTrue(message.contains("App is currently running"), "Engine warnings must reach the dialog — silently dropping them turns 'running app' into a confused half-uninstall")
    }

    func testConfirmMessage_truthfullyStatesPermanentDeletion() async {
        let vm = makeLoadedVM(with: [makeApp(bundleId: "com.firefox", name: "Firefox")])

        let message = vm.singleConfirmMessage(for: vm.apps[0])

        XCTAssertTrue(message.localizedCaseInsensitiveContains("permanent"))
        XCTAssertFalse(message.localizedCaseInsensitiveContains("restore"))
    }

    // MARK: - loadBulkSummary

    func testLoadBulkSummary_aggregatesPreviews() async throws {
        let mock = MockEmeraldEngine()
        mock.setPreviewUninstall(inventoryId: "com.a", result: .success(FfiUninstallPreview(
            capabilityToken: "token-a",
            appName: "A", bundleId: "com.a",
            paths: ["/Applications/A.app", "/Users/x/Library/Caches/A"],
            totalSize: 100_000, warnings: []
        )))
        mock.setPreviewUninstall(inventoryId: "com.b", result: .success(FfiUninstallPreview(
            capabilityToken: "token-b",
            appName: "B", bundleId: "com.b",
            paths: ["/Applications/B.app"],
            totalSize: 50_000, warnings: ["B is currently running"]
        )))
        let vm = makeLoadedVM(engine: mock, with: [
            makeApp(bundleId: "com.a", name: "A"),
            makeApp(bundleId: "com.b", name: "B"),
        ])
        vm.selectedBundles = ["com.a", "com.b"]
        await vm.requestBulkUninstall()

        let summary = try XCTUnwrap(vm.pendingBulkSummary)
        XCTAssertEqual(summary.appCount, 2)
        XCTAssertEqual(summary.totalBytes, 150_000)
        XCTAssertEqual(summary.leftoverPathCount, 1, "Aggregated leftover count = sum of (paths.count - 1) across previews — A has 1 leftover, B has 0")
        XCTAssertEqual(summary.warningCount, 1)
    }

    func testLoadBulkSummary_abortsIfDialogDismissedMidFetch() async {
        let mock = MockEmeraldEngine()
        mock.previewUninstallResult = .success(.empty)
        let vm = ApplicationsViewModel(engine: mock)
        vm.selectedBundles = ["com.a"]
        // Dialog is NOT pending (user dismissed before fetch landed)
        vm.pendingBulkUninstall = false

        await vm.loadBulkSummary()

        XCTAssertNil(vm.pendingBulkSummary, "Stale preview write must not stomp on the next dialog — guard prevents flicker")
    }

    // MARK: - Dialog routing

    func testRequestUninstall_setsPendingAndClearsStalePreview() async {
        let vm = ApplicationsViewModel(
            engine: MockEmeraldEngine(),
            distributionCapabilities: .applicationMutationTestFixture
        )
        vm.pendingPreview = FfiUninstallPreview(
            capabilityToken: "stale-token",
            appName: "Stale", bundleId: "com.stale",
            paths: [], totalSize: 0, warnings: []
        )
        let app = makeApp(bundleId: "com.firefox")

        await vm.requestUninstall(app)

        XCTAssertEqual(vm.pendingUninstall?.app.bundleId, "com.firefox")
        XCTAssertEqual(vm.pendingPreview?.bundleId, "com.firefox")
        XCTAssertNotEqual(vm.pendingPreview?.capabilityToken, "stale-token")
    }

    func testCancelUninstall_clearsBothFields() async {
        let mock = MockEmeraldEngine()
        let vm = ApplicationsViewModel(
            engine: mock,
            distributionCapabilities: .applicationMutationTestFixture
        )
        await vm.requestUninstall(makeApp(bundleId: "com.x"))

        await vm.cancelUninstall()

        XCTAssertNil(vm.pendingUninstall)
        XCTAssertNil(vm.pendingPreview)
        XCTAssertEqual(mock.revokeAppLifecyclePreviewTokens, ["stub-uninstall-token-com.x"])
    }

    func testSingleUninstallDismissalSynchronouslyClearsAndRevokesFrozenPreview() async {
        let mock = MockEmeraldEngine()
        let vm = ApplicationsViewModel(
            engine: mock,
            distributionCapabilities: .applicationMutationTestFixture
        )
        await vm.requestUninstall(makeApp(bundleId: "com.dismissed"))

        let revoke = vm.uninstallConfirmationPresentationChanged(false)

        XCTAssertNil(vm.pendingUninstall)
        XCTAssertNil(vm.pendingPreview)
        await revoke?.value
        XCTAssertEqual(
            mock.revokeAppLifecyclePreviewTokens,
            ["stub-uninstall-token-com.dismissed"]
        )
        await vm.runUninstall(makeApp(bundleId: "com.dismissed"))
        XCTAssertEqual(mock.uninstallAppInvocations, 0)
    }

    func testAcceptedSingleUninstallSurvivesImmediateFalsePresentationCallback() async {
        let mock = MockEmeraldEngine()
        let app = makeApp(bundleId: "com.accepted", name: "Accepted")
        let vm = makeLoadedVM(engine: mock, with: [app])
        await vm.requestUninstall(app)

        vm.uninstallConfirmationWillExecute()
        let revoke = vm.uninstallConfirmationPresentationChanged(false)
        await vm.runUninstall(app)

        XCTAssertNil(revoke)
        XCTAssertTrue(mock.revokeAppLifecyclePreviewTokens.isEmpty)
        XCTAssertEqual(mock.uninstallAppInvocations, 1)
        XCTAssertEqual(mock.uninstallAppLastBundleId, "stub-uninstall-token-com.accepted")
    }

    func testBulkUninstallDismissalSynchronouslyClearsAndRevokesFrozenPreviews() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [
            makeApp(bundleId: "com.a"), makeApp(bundleId: "com.b"),
        ])
        vm.selectedBundles = ["com.a", "com.b"]
        await vm.requestBulkUninstall()

        let revoke = vm.bulkUninstallConfirmationPresentationChanged(false)

        XCTAssertFalse(vm.pendingBulkUninstall)
        XCTAssertNil(vm.pendingBulkSummary)
        await revoke?.value
        XCTAssertEqual(
            mock.revokeAppLifecyclePreviewTokens.sorted(),
            ["stub-uninstall-token-com.a", "stub-uninstall-token-com.b"]
        )
        await vm.runBulkUninstall()
        XCTAssertEqual(mock.uninstallBatchInvocations, 0)
    }

    func testAcceptedBulkUninstallSurvivesImmediateFalsePresentationCallback() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [
            makeApp(bundleId: "com.a"), makeApp(bundleId: "com.b"),
        ])
        vm.selectedBundles = ["com.a", "com.b"]
        await vm.requestBulkUninstall()

        vm.bulkUninstallConfirmationWillExecute()
        let revoke = vm.bulkUninstallConfirmationPresentationChanged(false)
        await vm.runBulkUninstall()

        XCTAssertNil(revoke)
        XCTAssertTrue(mock.revokeAppLifecyclePreviewTokens.isEmpty)
        XCTAssertEqual(mock.uninstallBatchInvocations, 1)
        XCTAssertEqual(
            mock.uninstallBatchLastBundleIds?.sorted(),
            ["stub-uninstall-token-com.a", "stub-uninstall-token-com.b"]
        )
    }

    // MARK: - In-flight state transitions
    //
    // The endpoint-state tests above (e.g. `testRunUpdate_success_…`)
    // cover idle → loaded transitions. These tests cover the *middle*
    // of each flow: the moment the VM has already published its
    // in-flight flag (`isLoading`, `updatingBundle`, etc.) but the
    // engine call has not yet resolved. The mock's `*BeforeReturn`
    // hook fires while the awaited result is suspended, so anything
    // captured inside the closure is guaranteed mid-flight.

    func testLoadAll_isLoadingFlipsTrueDuringEngineCallAndFalseAfter() async {
        let mock = MockEmeraldEngine()
        mock.listInstalledAppsResult = .success([makeApp(bundleId: "com.x")])
        let vm = ApplicationsViewModel(engine: mock)
        vm.isLoading = false // reset; default is `true`, would mask the flip
        let observed = MainActorObservation<Bool>()

        mock.listInstalledAppsBeforeReturn = { [vm, observed] in
            let snapshot = await MainActor.run { vm.isLoading }
            observed.set(snapshot)
        }

        await vm.loadAll()

        XCTAssertEqual(observed.captured, true, "isLoading must be true while the engine call is suspended — view binds its spinner to this flag")
        XCTAssertFalse(vm.isLoading, "isLoading must clear in `defer` after loadAll resolves")
    }

    func testRunUpdate_setsAndClearsUpdatingBundleAroundEngineCall() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox", name: "Firefox")])
        vm.updateIndex = ["com.firefox": makeUpdate(bundleId: "com.firefox")]
        let observed = MainActorObservation<String>()

        mock.handoffMacAppStoreBeforeReturn = { [vm, observed] in
            if let bundle = await MainActor.run(body: { vm.updatingBundle }) {
                observed.set(bundle)
            }
        }

        await vm.runUpdate(vm.apps[0])

        XCTAssertEqual(observed.captured, "com.firefox", "updatingBundle must equal the row's bundle while the engine update is in flight — drives the per-row progress spinner")
        XCTAssertNil(vm.updatingBundle, "updatingBundle must clear after the engine call resolves so a follow-up update isn't blocked")
    }

    func testRunUpdate_clearsUpdatingBundleEvenOnFailureOutcome() async {
        let mock = MockEmeraldEngine()
        mock.handoffMacAppStoreResult = FfiAppUpdateResult(
            updateId: "", name: "App Store", updateSource: "Mac App Store", terminal: .failed,
            reason: .handoffFailed, outcome: "Failed: HandoffFailed"
        )
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox", name: "Firefox")])
        vm.updateIndex = ["com.firefox": makeUpdate(bundleId: "com.firefox")]
        let observed = MainActorObservation<String>()

        mock.handoffMacAppStoreBeforeReturn = { [vm, observed] in
            if let bundle = await MainActor.run(body: { vm.updatingBundle }) {
                observed.set(bundle)
            }
        }

        await vm.runUpdate(vm.apps[0])

        XCTAssertEqual(observed.captured, "com.firefox", "updatingBundle must be set even on a failing path — the spinner still has to show during the attempt")
        XCTAssertNil(vm.updatingBundle, "Failure path must still clear the flag — otherwise a sticky spinner blocks every subsequent update attempt")
    }

    func testRunUninstall_setsAndClearsUninstallingBundleAroundEngineCall() async {
        let mock = MockEmeraldEngine()
        mock.uninstallAppResult = .success(
            FfiUninstallResult(appName: "Firefox", bytesFreed: 100_000_000, leftoversFound: 0)
        )
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox", name: "Firefox")])
        let observed = MainActorObservation<String>()

        mock.uninstallAppBeforeReturn = { [vm, observed] in
            if let bundle = await MainActor.run(body: { vm.uninstallingBundle }) {
                observed.set(bundle)
            }
        }

        await vm.requestUninstall(vm.apps[0])
        await vm.runUninstall(vm.apps[0])

        XCTAssertEqual(observed.captured, "com.firefox", "uninstallingBundle must equal the row's bundle while the engine uninstall is in flight — drives the per-row destructive spinner")
        XCTAssertNil(vm.uninstallingBundle, "uninstallingBundle must clear after the engine call so the next uninstall isn't blocked by a stale flag")
    }

    func testRunUninstall_clearsUninstallingBundleEvenOnEngineThrow() async {
        struct UninstallFailure: LocalizedError {
            var errorDescription: String? { "stub-fda-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.uninstallAppResult = .failure(UninstallFailure())
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox", name: "Firefox")])
        let observed = MainActorObservation<String>()

        mock.uninstallAppBeforeReturn = { [vm, observed] in
            if let bundle = await MainActor.run(body: { vm.uninstallingBundle }) {
                observed.set(bundle)
            }
        }

        await vm.requestUninstall(vm.apps[0])
        await vm.runUninstall(vm.apps[0])

        XCTAssertEqual(observed.captured, "com.firefox", "uninstallingBundle must be set even when the engine throws — spinner had to render during the attempt")
        XCTAssertNil(vm.uninstallingBundle, "Throwing path must still clear the flag — otherwise a sticky spinner blocks every subsequent uninstall")
    }

    func testRunUninstall_withoutConfirmation_performsZeroMutations() async {
        let mock = MockEmeraldEngine()
        let vm = makeLoadedVM(engine: mock, with: [makeApp(bundleId: "com.firefox")])

        await vm.runUninstall(vm.apps[0])

        XCTAssertEqual(mock.uninstallAppInvocations, 0)
        XCTAssertNil(vm.uninstallingBundle)
    }

    func testRunBulkUninstall_setsBulkActionRunningDuringBatchCall() async {
        let mock = MockEmeraldEngine()
        mock.uninstallBatchResult = .success(FfiBatchUninstallResult(
            results: [
                FfiUninstallExecResult(appName: "A", bundleId: "com.a", bytesFreed: 100_000_000,
                                       succeededCount: 1, failedCount: 0, failedPaths: []),
                FfiUninstallExecResult(appName: "B", bundleId: "com.b", bytesFreed: 100_000_000,
                                       succeededCount: 1, failedCount: 0, failedPaths: []),
            ], totalBytesFreed: 200_000_000, totalSucceeded: 2, totalFailed: 0
        ))
        let vm = makeLoadedVM(engine: mock, with: [
            makeApp(bundleId: "com.a", size: 100_000_000, name: "A"),
            makeApp(bundleId: "com.b", size: 100_000_000, name: "B"),
        ])
        vm.selectionMode = true
        vm.selectedBundles = ["com.a", "com.b"]
        let observed = MainActorObservation<Bool>()

        mock.uninstallBatchBeforeReturn = { [vm, observed] in
            let snapshot = await MainActor.run { vm.bulkActionRunning }
            observed.set(snapshot)
        }

        await vm.requestBulkUninstall()
        await vm.runBulkUninstall()

        XCTAssertEqual(observed.captured, true, "bulkActionRunning must be true while the batch engine call is suspended — Update All / Uninstall Selected buttons disable on this flag")
        XCTAssertFalse(vm.bulkActionRunning, "bulkActionRunning must clear in `defer` after the batch resolves")
    }

    // MARK: - Fixture helpers

    private func makeLoadedVM(
        engine: any EmeraldServiceProtocol = MockEmeraldEngine(),
        with apps: [FfiInstalledApp]
    ) -> ApplicationsViewModel {
        let vm = ApplicationsViewModel(
            engine: engine,
            distributionCapabilities: .applicationMutationTestFixture
        )
        vm.apps = apps
        vm.totalApps = apps.count
        vm.totalDiskUsage = apps.reduce(UInt64(0)) { $0 + $1.size }
        vm.overviewLoaded = true
        vm.isLoading = false
        return vm
    }

    private func makeApp(
        bundleId: String,
        size: UInt64 = 1024,
        name: String = "Stub App",
        isAppStore: Bool = false
    ) -> FfiInstalledApp {
        FfiInstalledApp(
            name: name,
            bundleId: bundleId,
            path: "/Applications/\(name).app",
            version: "1.0.0",
            size: size,
            isAppStore: isAppStore
        )
    }

    private func makeUpdate(
        bundleId: String,
        source: String = "Mac App Store",
        availability: FfiUpdateAvailability = .officialHandoffRequired
    ) -> FfiUpdatableApp {
        FfiUpdatableApp(
            name: "Stub", bundleId: bundleId,
            path: "/Applications/Stub.app",
            currentVersion: "1.0.0", latestVersion: "2.0.0",
            updateSource: source,
            availability: availability
        )
    }
}

final class ApplicationsWorkspaceContractTests: XCTestCase {
    func testReviewSortDirectionsAreLocalizedInAllSevenLocales() throws {
        let root = SourceContractResources.root.appendingPathComponent("EmeraldCore/Resources")
        for locale in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let path = root.appendingPathComponent("\(locale).lproj/Localizable.strings")
            let data = try Data(contentsOf: path)
            let values = try XCTUnwrap(PropertyListSerialization.propertyList(from: data, format: nil) as? [String: String])
            for key in ["applications.related.review.order.nameAscending", "applications.related.review.order.sizeDescending"] {
                let text = try XCTUnwrap(values[key], "\(locale): \(key)")
                XCTAssertFalse(text.isEmpty)
                XCTAssertNotEqual(text, key)
            }
        }
    }

    func testHostInstalledAppIconAndFinderResolveSameInventoryObject() throws {
        let engine = EmeraldEngine()
        let apps = try engine.listInstalledApps()
        let targets = apps.filter { ["Xcode", "Visual Studio Code"].contains($0.name) }
        guard !targets.isEmpty else {
            throw XCTSkip("No known host application is in this inventory")
        }
        var images: [Data] = []
        for app in targets {
            let icon = RecordingHostIconCallback()
            let finder = RecordingHostFinderCallback()
            let data = try engine.loadInstalledAppIcon(inventoryId: app.inventoryId, callback: icon)
            let result = try engine.dispatchInstalledAppFinderHandoff(
                inventoryId: app.inventoryId,
                callback: finder
            )

            XCTAssertNotNil(NSImage(data: data))
            XCTAssertEqual(result.terminal, .dispatched)
            XCTAssertEqual(icon.path, finder.path)
            XCTAssertFalse(app.path.hasPrefix("/"))
            images.append(data)
        }
        if images.count == 2 {
            XCTAssertNotEqual(images[0], images[1], "Distinct installed apps must not share a guessed icon")
        }
    }

    func testRelatedDataUsesOpaqueInventoryIDInsteadOfBundleIDOrDisplayPath() throws {
        let guiRoot = SourceContractResources.root.path
        let source = try String(
            contentsOf: URL(fileURLWithPath: guiRoot)
                .appendingPathComponent("EmeraldCore/Features/Applications/AppRow.swift"),
            encoding: .utf8
        )

        XCTAssertTrue(source.contains("scanRelatedData(inventoryID: app.inventoryId)"))
        XCTAssertFalse(source.contains("scanAppLeftovers(bundleId: app.bundleId)"))
    }

    func testUnavailableApplicationIconUsesNameFallback() {
        XCTAssertEqual(AppIconThumbnail.fallbackInitial(for: "Things 3"), "T")
        XCTAssertEqual(AppIconThumbnail.fallbackInitial(for: ""), "A")
        XCTAssertTrue(NativeInstalledAppIconCallback().loadIcon(validatedPath: "Applications").isEmpty)
        XCTAssertTrue(NativeInstalledAppIconCallback().loadIcon(validatedPath: "/no/such/App.app").isEmpty)
    }

    func testNativeIconLoaderReturnsImageOnlyForExistingAppBundle() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let appURL = root.appendingPathComponent("Actual.app")
        try FileManager.default.createDirectory(at: appURL, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }

        let data = NativeInstalledAppIconCallback().loadIcon(validatedPath: appURL.path)
        XCTAssertNotNil(NSImage(data: data))
    }

    func testLiveIconViewKeysLoaderAndCacheByOpaqueInventoryID() throws {
        let guiRoot = SourceContractResources.root.path
        let source = try String(
            contentsOf: URL(fileURLWithPath: guiRoot)
                .appendingPathComponent("EmeraldCore/Features/Applications/AppRow.swift"),
            encoding: .utf8
        )

        XCTAssertTrue(source.contains(".task(id: app.inventoryId)"))
        XCTAssertTrue(source.contains("Self.cache.object(forKey: inventoryID as NSString)"))
        XCTAssertTrue(source.contains("loadedInventoryID == app.inventoryId"))
        XCTAssertFalse(source.contains("AppIconThumbnail(path: app.path"))
    }

    func testEveryWorkspaceKeyExistsInAllSevenLocales() throws {
        let guiRoot = SourceContractResources.root.path
        let featureRoot = URL(fileURLWithPath: guiRoot)
            .appendingPathComponent("EmeraldCore/Features/Applications")
        let resources = URL(fileURLWithPath: guiRoot)
            .appendingPathComponent("EmeraldCore/Resources")
        let expression = try NSRegularExpression(
            pattern: #"localized:\s*\"(applications\.workspace\.[^\"]+)\""#
        )
        var required: Set<String> = ["applications.feedback.finderRemovalRequired"]

        for name in ["ApplicationsView.swift", "ApplicationsViewModel.swift", "AppRow.swift"] {
            let source = try String(
                contentsOf: featureRoot.appendingPathComponent(name),
                encoding: .utf8
            )
            let range = NSRange(source.startIndex..., in: source)
            for match in expression.matches(in: source, range: range) {
                guard let keyRange = Range(match.range(at: 1), in: source) else { continue }
                required.insert(String(source[keyRange]))
            }
        }

        XCTAssertEqual(required.count, 16, "Update the expected contract when workspace copy changes")
        for locale in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let file = resources.appendingPathComponent("\(locale).lproj/Localizable.strings")
            let data = try Data(contentsOf: file)
            let entries = try XCTUnwrap(
                PropertyListSerialization.propertyList(
                    from: data,
                    options: [],
                    format: nil
                ) as? [String: String]
            )
            for key in required {
                XCTAssertNotNil(entries[key], "Missing \(key) in \(locale)")
            }
        }
    }

    func testReachableWorkspaceExcludesLegacyMutationAndExtensionSurfaces() throws {
        let guiRoot = SourceContractResources.root.path
        let source = try String(
            contentsOf: URL(fileURLWithPath: guiRoot)
                .appendingPathComponent("EmeraldCore/Features/Applications/ApplicationsView.swift"),
            encoding: .utf8
        )

        XCTAssertFalse(source.contains("IdleHero("))
        XCTAssertFalse(source.contains("UpdaterView()"))
        XCTAssertFalse(source.contains("UninstallerView()"))
        XCTAssertFalse(source.contains("ExtensionsView()"))
        XCTAssertTrue(source.contains("ApplicationsUpdatesTabView(vm: vm)"))
        XCTAssertTrue(source.contains("primaryAction: .revealInFinder"))
        XCTAssertTrue(source.contains("vm.revealInFinder(app)"))
        XCTAssertFalse(source.contains("NSWorkspace.shared.selectFile"), "The App Store workspace must never treat the public display location as a filesystem path")
    }
}

private final class RecordingHostIconCallback: FfiInstalledAppIconCallback {
    private(set) var path: String?

    func loadIcon(validatedPath: String) -> Data {
        path = validatedPath
        return NativeInstalledAppIconCallback().loadIcon(validatedPath: validatedPath)
    }
}

private final class RecordingHostFinderCallback: FfiStorageItemActionCallback {
    private(set) var path: String?

    func dispatch(action: FfiStorageItemAction, validatedPath: String) -> Bool {
        guard action == .revealInFinder else { return false }
        path = validatedPath
        return true
    }
}

private final class RecordingApplicationsFinderHandoff: ApplicationsFinderHandoffService, @unchecked Sendable {
    private let lock = NSLock()
    private let result: FfiStorageItemActionResult
    private var storedInventoryIDs: [String] = []

    init(result: FfiStorageItemActionResult) {
        self.result = result
    }

    var inventoryIDs: [String] { lock.withLock { storedInventoryIDs } }

    func reveal(inventoryID: String) async -> FfiStorageItemActionResult {
        lock.withLock { storedInventoryIDs.append(inventoryID) }
        return result
    }
}

@MainActor
private final class RecordingMacAppStoreHandoff: MacAppStoreHandoffProviding, @unchecked Sendable {
    private(set) var invocations = 0
    private let result: Bool

    init(result: Bool) {
        self.result = result
    }

    func openMacAppStore() async -> Bool {
        invocations += 1
        return result
    }
}

@MainActor
private struct StaticRunningApplicationProvider: RunningApplicationProviding {
    let identifiers: Set<String>

    init(_ identifiers: Set<String>) {
        self.identifiers = identifiers
    }

    func runningBundleIdentifiers() -> Set<String> { identifiers }
}

// MARK: - MainActorObservation

/// Thread-safe single-shot capture cell for observing MainActor-isolated
/// VM state from inside a `@Sendable` mock hook closure. Tests stage the
/// observation, run the VM async flow, then assert against `captured`
/// after the flow resolves.
///
/// `captured` returns `nil` when the closure either never ran or read
/// a `nil` source value — distinguish via the closure's own `if let`
/// guard (set only when the source was non-nil) so a missed call and a
/// nil read aren't conflated.
private final class MainActorObservation<T: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var _captured: T?

    var captured: T? { lock.withLock { _captured } }

    func set(_ value: T) {
        lock.withLock { _captured = value }
    }
}

private struct HostedRelatedDetail: View {
    let app: FfiInstalledApp
    @ObservedObject var vm: ApplicationsViewModel
    var body: some View {
        AppDetailSheet(app: app, updateInfo: nil, isUninstalling: false, isUpdating: false,
                       onUpdate: {}, onUninstall: {}, allowsUninstall: false, allowsOpen: false,
                       relatedScanViewModel: vm)
    }
}

private struct FixtureRelatedAccess: SelectedApplicationRelatedAccessService {
    let result: FfiApplicationRelatedScanResult

    func scan(
        grantID: String,
        inventoryID: String,
        cancelToken: CancellationToken
    ) async throws -> FfiApplicationRelatedScanResult {
        result
    }
}

private actor RecordingRelatedTrash: SelectedApplicationRelatedTrashService {
    var selection: FfiApplicationRelatedTrashSelection
    let result: FfiApplicationRelatedTrashResult
    private var request: (grantID: String, scanID: String, inventoryID: String, candidateIDs: [String])?
    private var executions = 0

    func replaceSelection(_ selection: FfiApplicationRelatedTrashSelection) { self.selection = selection }

    init(selection: FfiApplicationRelatedTrashSelection, result: FfiApplicationRelatedTrashResult? = nil) {
        self.selection = selection
        self.result = result ?? FfiApplicationRelatedTrashResult(
            terminal: .completed, items: [], confirmedMovedCount: 0, confirmedMovedLogicalBytes: 0
        )
    }

    func prepare(grantID: String, scanID: String, inventoryID: String,
                 candidateIDs: [String]) async throws -> FfiApplicationRelatedTrashSelection {
        request = (grantID, scanID, inventoryID, candidateIDs)
        return selection
    }

    func execute(grantID: String, confirmationID: String, inventoryID: String,
                 cancelToken: CancellationToken) async throws -> FfiApplicationRelatedTrashResult {
        executions += 1
        return result
    }

    func cancel(confirmationID: String) async {}
    func prepared() -> (grantID: String, scanID: String, inventoryID: String, candidateIDs: [String])? { request }
    func executionCount() -> Int { executions }
}

private actor RecordingRelatedAccess: SelectedApplicationRelatedAccessService {
    let result: FfiApplicationRelatedScanResult
    private var request: (inventoryID: String, grantID: String)?

    init(result: FfiApplicationRelatedScanResult) { self.result = result }

    func scan(
        grantID: String,
        inventoryID: String,
        cancelToken: CancellationToken
    ) async throws -> FfiApplicationRelatedScanResult {
        request = (inventoryID, grantID)
        return result
    }

    func capturedRequest() -> (inventoryID: String, grantID: String)? { request }
}

private actor DeferredRelatedAccess: SelectedApplicationRelatedAccessService {
    private var pending: CheckedContinuation<FfiApplicationRelatedScanResult, Error>?
    private var started: CheckedContinuation<Void, Never>?

    func scan(
        grantID: String,
        inventoryID: String,
        cancelToken: CancellationToken
    ) async throws -> FfiApplicationRelatedScanResult {
        try await withCheckedThrowingContinuation { continuation in
            pending = continuation
            started?.resume()
            started = nil
        }
    }

    func waitUntilStarted() async {
        if pending != nil { return }
        await withCheckedContinuation { continuation in started = continuation }
    }

    func complete(_ result: FfiApplicationRelatedScanResult) {
        pending?.resume(returning: result)
        pending = nil
    }
}

private actor DeferredInventoryObservation {
    private var pending: CheckedContinuation<Void, Never>?
    private var started: CheckedContinuation<Void, Never>?

    func pause() async {
        await withCheckedContinuation { continuation in
            pending = continuation
            started?.resume()
            started = nil
        }
    }

    func waitUntilStarted() async {
        if pending != nil { return }
        await withCheckedContinuation { started = $0 }
    }

    func release() {
        pending?.resume()
        pending = nil
    }
}
