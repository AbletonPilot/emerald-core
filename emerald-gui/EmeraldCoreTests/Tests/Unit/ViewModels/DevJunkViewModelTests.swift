import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

@MainActor
final class DevJunkViewModelTests: XCTestCase {
    private let library = DevJunkScope(grantID: "library", externalCategory: nil)
    private let npm = DevJunkScope(grantID: "npm", externalCategory: "npm-cache")

    /// A cache folder read through the home grant that does not exist (the tool is not
    /// installed) is nothing to scan; a chosen folder that is gone is still reported.
    @MainActor
    func testAMissingHomeCacheFolderIsSkippedQuietlyButAChosenOneIsReported() async {
        let service = DevJunkServiceFixture()
        service.missing = ["home/.npm/_cacache", "chosen-yarn"]
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [
            library,
            DevJunkScope(grantID: "home/.npm/_cacache", externalCategory: "npm-cache", optional: true),
            DevJunkScope(grantID: "chosen-yarn", externalCategory: "yarn-cache"),
        ])
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.roots.map(\.scope.grantID), ["library"])
        XCTAssertEqual(vm.scanFailures.count, 1)
        XCTAssertTrue(vm.scanFailures[0].hasPrefix(DevJunkCategory.label("yarn-cache")), vm.scanFailures[0])
    }

    func testSameGrantReplacementInvalidatesFrozenReviewWithoutMutation() async throws {
        let service = DevJunkServiceFixture()
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [library])
        vm.selectAll()
        vm.requestClean()
        let old = try XCTUnwrap(vm.confirmation)
        var replaced = library
        replaced.accessRevision = 1
        vm.updateScopes([replaced])
        XCTAssertTrue(vm.rows.isEmpty)
        XCTAssertTrue(vm.selectedIDs.isEmpty)
        XCTAssertNil(vm.confirmation)
        await vm.executeCleanup(scopes: [replaced], confirmationID: old.id)
        XCTAssertTrue(service.cleanups.isEmpty)
        await vm.startScan(scopes: [replaced])
        XCTAssertTrue(vm.selectedIDs.isEmpty)
    }

    func testCancelledSheetCallbackCannotExecuteReplacementConfirmation() async throws {
        let service = DevJunkServiceFixture()
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [library])
        vm.selectAll()
        vm.requestClean()
        let first = try XCTUnwrap(vm.confirmation)
        let staleCallback = { await vm.executeCleanup(scopes: [self.library], confirmationID: first.id) }
        vm.cancelConfirmation()
        vm.requestClean()
        let replacement = try XCTUnwrap(vm.confirmation)
        XCTAssertNotEqual(first.id, replacement.id)
        vm.cancelConfirmation(id: first.id)
        await staleCallback()
        XCTAssertTrue(service.cleanups.isEmpty)
        XCTAssertEqual(vm.confirmation?.id, replacement.id)
        await vm.executeCleanup(scopes: [library], confirmationID: replacement.id)
        await vm.executeCleanup(scopes: [library], confirmationID: replacement.id)
        XCTAssertEqual(service.cleanups.count, 1)
    }

    func testSelectingAToolSelectsOnlyItsReviewableItemsAndCanBeUndone() async {
        let vm = DevJunkViewModel(service: DevJunkServiceFixture())
        await vm.startScan(scopes: [library])
        let ids = vm.rows.map(\.id)
        vm.setSelection(ids: ids + ["forged"], selected: true)
        XCTAssertEqual(vm.selectedIDs, Set(ids))
        vm.setSelection(ids: ids, selected: false)
        XCTAssertTrue(vm.selectedIDs.isEmpty)
    }

    func testFreshReviewHasZeroSelectionAndUnknownIDsCannotBeSelected() async {
        let vm = DevJunkViewModel(service: DevJunkServiceFixture())
        await vm.startScan(scopes: [library])
        XCTAssertEqual(vm.flowState, .loaded)
        XCTAssertEqual(vm.rows.count, 1)
        XCTAssertTrue(vm.selectedIDs.isEmpty)
        vm.toggleSelection(id: "forged")
        XCTAssertFalse(vm.hasSelection)
        vm.selectAll()
        XCTAssertEqual(vm.selectedBytesTotal, 10)
    }

    func testMissingGrantCannotProduceReviewOrConfirmation() async {
        let service = DevJunkServiceFixture()
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [])
        vm.requestClean()
        XCTAssertTrue(vm.rows.isEmpty)
        XCTAssertNil(vm.confirmation)
        XCTAssertEqual(service.scans, [])
    }

    func testRevocationAndSelectionChangeInvalidateConfirmation() async {
        let vm = DevJunkViewModel(service: DevJunkServiceFixture())
        await vm.startScan(scopes: [library])
        vm.selectAll()
        vm.requestClean()
        XCTAssertNotNil(vm.confirmation)
        vm.clearSelection()
        XCTAssertNil(vm.confirmation)
        vm.selectAll()
        vm.requestClean()
        vm.updateScopes([])
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(vm.rows.isEmpty)
        await vm.executeCleanup(scopes: [], confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertNil(vm.summary)
    }

    func testConfirmationCancelDoesNotMutateAndCannotExecute() async {
        let service = DevJunkServiceFixture()
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [library])
        vm.selectAll()
        vm.requestClean()
        vm.cancelConfirmation()
        await vm.executeCleanup(scopes: [library], confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertTrue(service.cleanups.isEmpty)
        XCTAssertEqual(vm.flowState, .loaded)
    }

    func testOpaqueCandidatesRemainAssociatedWithTheirRootAndReview() async {
        let service = DevJunkServiceFixture()
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [library, npm])
        XCTAssertEqual(vm.rows.count, 2)
        vm.selectAll()
        vm.requestClean()
        await vm.executeCleanup(scopes: [library, npm], confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(service.cleanups, ["library|review-library|same-candidate", "npm|review-npm|same-candidate"])
        XCTAssertEqual(vm.summary?.filesDeleted, 2)
        XCTAssertEqual(vm.summary?.bytesReadyToReclaim, 20)
        XCTAssertEqual(vm.summary?.availableCapacityMeasured, false)
        XCTAssertTrue(vm.summary?.isSuccess == true)
        vm.requestClean()
        await vm.executeCleanup(scopes: [library, npm], confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(service.cleanups.count, 2)
    }

    func testRecoveryStopsLaterRootsAndRetainsUnknownActualCounts() async {
        let service = DevJunkServiceFixture(terminal: .recoveryRequired)
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [library, npm])
        vm.selectAll()
        vm.requestClean()
        await vm.executeCleanup(scopes: [library, npm], confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(service.cleanups.count, 1)
        XCTAssertTrue(vm.summary?.needsRecovery == true)
        XCTAssertFalse(vm.summary?.isSuccess == true)
        XCTAssertNil(vm.summary?.controlledOutcome?.failedFiles)
        XCTAssertNil(vm.summary?.controlledOutcome?.notAttemptedFiles)
    }

    func testCancelledReceiptStopsLaterRootsAndCountsUnattempted() async {
        let service = DevJunkServiceFixture(terminal: .cancelled)
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [library, npm])
        vm.selectAll()
        vm.requestClean()
        await vm.executeCleanup(scopes: [library, npm], confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(service.cleanups.count, 1)
        XCTAssertTrue(vm.summary?.isCancelled == true)
        XCTAssertEqual(vm.summary?.controlledOutcome?.notAttemptedFiles, 2)
        XCTAssertEqual(vm.summary?.filesDeleted, 0)
    }

    func testPartialReceiptDoesNotClaimSuccess() async {
        let vm = DevJunkViewModel(service: DevJunkServiceFixture(terminal: .partial))
        await vm.startScan(scopes: [library])
        vm.selectAll()
        vm.requestClean()
        await vm.executeCleanup(scopes: [library], confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertTrue(vm.summary?.isPartial == true)
        XCTAssertEqual(vm.summary?.controlledOutcome?.failedFiles, 1)
        XCTAssertEqual(vm.summary?.bytesReadyToReclaim, 0)
    }

    func testFirstRootThrowAfterMoveLeavesCountsUnknownAndLaterFileUntouched() async throws {
        let directory = try makeCleanupFiles(grants: ["library", "npm"])
        defer { try? FileManager.default.removeItem(at: directory) }
        let service = DevJunkServiceFixture()
        service.onCleanup = { grant in
            try FileManager.default.moveItem(at: directory.appendingPathComponent(grant),
                to: directory.appendingPathComponent("FixtureTrash/" + grant))
            throw FileAccessError.unavailable
        }
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [library, npm])
        vm.selectAll()
        vm.requestClean()
        await vm.executeCleanup(scopes: [library, npm], confirmationID: vm.confirmation?.id ?? UUID())

        XCTAssertEqual(try Data(contentsOf: directory.appendingPathComponent("FixtureTrash/library")), Data(repeating: 7, count: 10))
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory.appendingPathComponent("library").path))
        XCTAssertEqual(try Data(contentsOf: directory.appendingPathComponent("npm")), Data(repeating: 7, count: 10))
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory.appendingPathComponent("FixtureTrash/npm").path))
        let summary = try XCTUnwrap(vm.summary)
        XCTAssertEqual(vm.flowState, .completed)
        XCTAssertTrue(summary.isPartial)
        XCTAssertFalse(summary.isSuccess)
        XCTAssertFalse(summary.isCancelled)
        XCTAssertEqual(summary.plannedFiles, 2)
        // No receipt confirmed the move: neither success nor a zero-failure count may be invented.
        XCTAssertEqual(summary.filesDeleted, 0)
        XCTAssertEqual(summary.bytesReadyToReclaim, 0)
        XCTAssertNil(summary.controlledOutcome?.failedFiles)
        XCTAssertNil(summary.controlledOutcome?.notAttemptedFiles)
        XCTAssertFalse(summary.errors.isEmpty)
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(vm.selectedIDs.isEmpty)
    }

    func testLaterRootThrowAfterMovePreservesEarlierReceiptAndStopsRemainingRoot() async throws {
        let directory = try makeCleanupFiles(grants: ["library", "npm", "yarn"])
        defer { try? FileManager.default.removeItem(at: directory) }
        let service = DevJunkServiceFixture()
        service.onCleanup = { grant in
            try FileManager.default.moveItem(at: directory.appendingPathComponent(grant),
                to: directory.appendingPathComponent("FixtureTrash/" + grant))
            if grant == "npm" { throw FileAccessError.unavailable }
        }
        let scopes = [library, npm, DevJunkScope(grantID: "yarn", externalCategory: "yarn-cache")]
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: scopes)
        vm.selectAll()
        vm.requestClean()
        await vm.executeCleanup(scopes: scopes, confirmationID: vm.confirmation?.id ?? UUID())

        for grant in ["library", "npm"] {
            XCTAssertEqual(try Data(contentsOf: directory.appendingPathComponent("FixtureTrash/" + grant)), Data(repeating: 7, count: 10))
            XCTAssertFalse(FileManager.default.fileExists(atPath: directory.appendingPathComponent(grant).path))
        }
        XCTAssertEqual(try Data(contentsOf: directory.appendingPathComponent("yarn")), Data(repeating: 7, count: 10))
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory.appendingPathComponent("FixtureTrash/yarn").path))
        let summary = try XCTUnwrap(vm.summary)
        XCTAssertEqual(summary.controlledOutcome?.terminal, .partial)
        XCTAssertFalse(summary.isSuccess)
        XCTAssertEqual(summary.plannedFiles, 3)
        XCTAssertEqual(summary.filesDeleted, 1)
        XCTAssertEqual(summary.logicalBytesRemoved, 10)
        XCTAssertEqual(summary.bytesReadyToReclaim, 10)
        XCTAssertEqual(summary.durationSecs, 0.01)
        XCTAssertEqual(summary.bytesFreed, 0)
        XCTAssertFalse(summary.availableCapacityMeasured)
        XCTAssertNil(summary.controlledOutcome?.failedFiles)
        XCTAssertNil(summary.controlledOutcome?.notAttemptedFiles)
        XCTAssertFalse(summary.errors.isEmpty)
        // The consumed confirmation cannot repeat either move.
        await vm.executeCleanup(scopes: scopes, confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(service.cleanups.count, 2)
    }

    private func makeCleanupFiles(grants: [String]) throws -> URL {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("DevJunkReceiptTests-" + UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: directory.appendingPathComponent("FixtureTrash"), withIntermediateDirectories: true)
        for grant in grants {
            try Data(repeating: 7, count: 10).write(to: directory.appendingPathComponent(grant))
        }
        return directory
    }

    func testFailedRescanDiscardsOldReview() async {
        let service = DevJunkServiceFixture()
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [library])
        vm.selectAll()
        vm.requestClean()
        service.failScan = true
        await vm.startScan(scopes: [library])
        XCTAssertNil(vm.confirmation)
        XCTAssertTrue(vm.rows.isEmpty)
        XCTAssertFalse(vm.scanFailures.isEmpty)
    }

    func testCancelledScanCannotBeSelected() async {
        let service = DevJunkServiceFixture()
        service.cancelScan = true
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [library])
        vm.selectAll()
        XCTAssertFalse(vm.hasSelection)
        vm.requestClean()
        XCTAssertNil(vm.confirmation)
    }

    func testConfirmationUsesDistinctDisplayLocationsWithoutChangingOpaqueAuthority() async {
        let service = DevJunkServiceFixture()
        let vm = DevJunkViewModel(service: service)
        await vm.startScan(scopes: [library, npm])
        vm.selectAll()
        let locations = Dictionary(uniqueKeysWithValues: zip(vm.rows.map(\.id),
            ["/fixture/Library/Developer/Xcode/DerivedData/ProjectA", "/fixture/.npm/_cacache/content-v2"]))
        vm.requestClean(locations: locations)
        XCTAssertEqual(vm.confirmation?.items.map(\.location),
            ["/fixture/Library/Developer/Xcode/DerivedData/ProjectA", "/fixture/.npm/_cacache/content-v2"])
        await vm.executeCleanup(scopes: [library, npm], confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(service.cleanups, ["library|review-library|same-candidate", "npm|review-npm|same-candidate"])
    }

    func testStopAfterOneCompletedRootRetainsActualReceiptAndDoesNotStartNextRoot() async {
        let service = DevJunkServiceFixture()
        let vm = DevJunkViewModel(service: service)
        service.onCleanup = { _ in await vm.stop() }
        await vm.startScan(scopes: [library, npm])
        vm.selectAll()
        vm.requestClean()
        await vm.executeCleanup(scopes: [library, npm], confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(service.cleanups.count, 1)
        XCTAssertEqual(vm.summary?.filesDeleted, 1)
        XCTAssertEqual(vm.summary?.bytesReadyToReclaim, 10)
        XCTAssertEqual(vm.summary?.controlledOutcome?.notAttemptedFiles, 1)
        XCTAssertTrue(vm.summary?.isCancelled == true)
    }

    func testLateStopDoesNotOverrideFinalCompletedReceipt() async {
        let service = DevJunkServiceFixture()
        let vm = DevJunkViewModel(service: service)
        service.onCleanup = { _ in await vm.stop() }
        await vm.startScan(scopes: [library])
        vm.selectAll()
        vm.requestClean()
        await vm.executeCleanup(scopes: [library], confirmationID: vm.confirmation?.id ?? UUID())
        XCTAssertEqual(vm.summary?.filesDeleted, 1)
        XCTAssertTrue(vm.summary?.isSuccess == true)
        XCTAssertFalse(vm.summary?.isCancelled == true)
    }
}

private final class DevJunkServiceFixture: SelectedDevJunkAccessService, @unchecked Sendable {
    var scans: [String] = []
    var cleanups: [String] = []
    var failScan = false
    /// Grants whose folder does not exist (the engine's NotFound).
    var missing: Set<String> = []
    var cancelScan = false
    var onCleanup: (@Sendable (String) async throws -> Void)?
    let terminal: FfiSystemJunkCleanupTerminal
    init(terminal: FfiSystemJunkCleanupTerminal = .completed) { self.terminal = terminal }

    func scan(grantID: String, externalCategory: String?, callback: FfiProgressCallback,
              cancelToken: CancellationToken) async throws -> FfiSelectedDevJunkReview {
        scans.append(grantID)
        if missing.contains(grantID) { throw FileAccessError.volumeUnavailable }
        if failScan { throw FileAccessError.unavailable }
        return FfiSelectedDevJunkReview(reviewId: "review-" + grantID,
            items: [FfiSelectedDevJunkItem(candidateId: "same-candidate", displayName: "fixture.cache",
                locationLabel: "npm-cache", size: 10, categoryId: "npm-cache")], totalSize: 10,
            coverage: FfiStorageCoverage(terminal: cancelScan ? .cancelled : .completed,
                issueReasons: [], reviewedEntries: 1, unavailableEntries: 0, skippedEntries: 0),
            cleanupAvailable: !cancelScan)
    }

    var trashCleanups: [[String]] = []
    func cleanup(grantID: String, reviewID: String, candidateIDs: [String], trashCandidateIDs: [String],
                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        cleanups.append([grantID, reviewID, candidateIDs.joined(separator: ",")].joined(separator: "|"))
        trashCleanups.append(trashCandidateIDs)
        try await onCleanup?(grantID)
        let completed = terminal == .completed
        return FfiSystemJunkCleanupResult(summary: FfiCleanupResult(filesDeleted: completed ? 1 : 0,
            plannedFiles: 1, isDryRun: false, bytesFreed: completed ? 10 : 0,
            logicalBytesRemoved: completed ? 10 : 0, availableCapacityDelta: 0, availableCapacityMeasured: false,
            bytesReadyToReclaim: completed ? 10 : 0, mode: .trash, errors: [], durationSecs: 0.01),
            terminal: terminal, failedFiles: terminal == .recoveryRequired ? nil : (terminal == .partial ? 1 : 0),
            notAttemptedFiles: terminal == .recoveryRequired ? nil : (terminal == .cancelled ? 1 : 0),
            failureReason: nil)
    }
}

@MainActor
final class CleanupHistoryViewModelTests: XCTestCase {
    nonisolated private static func record(_ id: String, _ status: FfiTrashRecordStatus, in folder: String = "/p") -> FfiTrashRecord {
        FfiTrashRecord(id: id, originalPath: folder + "/web/node_modules", trashPath: "/u/.Trash/node_modules",
                       movedAt: 1, isDirectory: true, logicalSize: 5, status: status)
    }

    private final class Engine: @unchecked Sendable {
        var records: [FfiTrashRecord] = []
        var outcome: FfiTrashRestoreOutcome = .restored
        private(set) var restores: [String] = []
        var engine: CleanupHistoryViewModel.Engine {
            .init(records: { [self] in records },
                  restore: { [self] grantID, id in
                      restores.append(grantID + "|" + id)
                      if outcome == .restored {
                          records = records.map { $0.id == id ? CleanupHistoryViewModelTests.record(id, .restored) : $0 }
                      }
                      return outcome
                  })
        }
    }

    private func model(_ engine: Engine) async -> CleanupHistoryViewModel {
        let model = CleanupHistoryViewModel(engine: engine.engine,
                                            grantCovering: { $0.hasPrefix("/p/") ? "projects-grant" : nil })
        await model.load()
        return model
    }

    func testRestoreNeedsTheSameItemInTheTrashAPermissionAndAConfirmation() async {
        let engine = Engine()
        engine.records = [Self.record("a", .inTrash), Self.record("b", .inTrash, in: "/elsewhere"),
                          Self.record("c", .notInTrash), Self.record("d", .notReachable)]
        let model = await model(engine)
        XCTAssertEqual(model.records.map { model.canRestore($0) }, [true, false, false, false])

        XCTAssertNil(model.confirmRestore(), "nothing to confirm yet")
        model.requestRestore(model.records[1])
        XCTAssertNil(model.pendingRestore, "no folder permission covers its original place")
        model.requestRestore(model.records[0])
        XCTAssertEqual(model.pendingRestore?.id, "a")
        model.cancelRestore()
        XCTAssertNil(model.pendingRestore)
        XCTAssertTrue(engine.restores.isEmpty, "Cancel moves nothing")

        model.requestRestore(model.records[0])
        let task = model.confirmRestore()
        XCTAssertNil(model.confirmRestore(), "a second click does nothing")
        await task?.value
        XCTAssertEqual(engine.restores, ["projects-grant|a"])
        XCTAssertEqual(model.records.first?.status, .restored)
        XCTAssertEqual(model.message, String(localized: "history.outcome.restored"))
        XCTAssertFalse(model.canRestore(model.records[0]))
    }

    func testARefusedRestoreIsReportedAndNotRetried() async {
        let engine = Engine()
        engine.records = [Self.record("a", .inTrash)]
        engine.outcome = .originalOccupied
        let model = await model(engine)
        model.requestRestore(model.records[0])
        await model.confirmRestore()?.value
        XCTAssertEqual(engine.restores.count, 1)
        XCTAssertEqual(model.message, String(localized: "history.outcome.occupied"))
        XCTAssertEqual(model.records.first?.status, .inTrash)
    }
}

@MainActor
final class ConfirmDestructiveButtonTests: XCTestCase {
    private final class Taps { var confirmed = 0; var cancelled = 0 }

    func testReturnNeverRunsADestructiveConfirmationAndEscapeCancels() async throws {
        let taps = Taps()
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 420, height: 120),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: HStack {
            Button("Cancel", role: .cancel) { taps.cancelled += 1 }.keyboardShortcut(.cancelAction)
            ConfirmDestructiveButton(identifier: "test.confirm", action: { taps.confirmed += 1 }) {
                Text("Move to Trash")
            }
        })
        defer { window.close() }
        window.makeKeyAndOrderFront(nil)
        await Task.yield()
        window.contentView!.layoutSubtreeIfNeeded()
        func key(_ characters: String, _ code: UInt16) -> NSEvent {
            NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
                             windowNumber: window.windowNumber, context: nil, characters: characters,
                             charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code)!
        }
        _ = window.performKeyEquivalent(with: key("\r", 36))
        await Task.yield()
        XCTAssertEqual(taps.confirmed, 0, "Return must not run the destructive action")
        _ = window.performKeyEquivalent(with: key("\u{1b}", 53))
        await Task.yield()
        XCTAssertEqual(taps.cancelled, 1, "Escape runs Cancel")
        XCTAssertEqual(taps.confirmed, 0)
    }
}
