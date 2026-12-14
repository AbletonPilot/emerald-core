import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Exercises the real hosted flow; only the external scan completion is gated.
/// A late successful scan must never replace the user's cancellation screen.
@MainActor
final class ScanCleanCancellationTests: XCTestCase {
    func testSharedFlowDoesNotAdvertiseAnUnboundedReviewHeightToTheSplitView() throws {
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Components/ScanCleanFlowView.swift"), encoding: .utf8)
        let body = try XCTUnwrap(source.range(of: "var body: some View {"))
        XCTAssertTrue(source[body.upperBound...].trimmingCharacters(in: .whitespacesAndNewlines)
            .hasPrefix("GeometryReader { _ in"))
    }

    func testSameGrantReplacementInvalidatesReviewAndKeepsStartedReceipt() async throws {
        let gate = DeferredFlowCleanup()
        let lifecycle = CleanupHostLifecycle()
        let window = hostCleanup(gate: gate, usesProgress: true, lifecycle: lifecycle)
        defer { window.close() }
        try await press("Scan", in: window)
        try await waitForLabel("fresh cleanup review", in: window)
        lifecycle.grantRevision += 1
        try await waitForLabel("Folder access changed. Scan again before selecting files.", in: window)
        XCTAssertEqual(lifecycle.grantID, "test-grant")
        XCTAssertTrue(labels(in: window).contains("Nothing selected"))
        try await scanAgain(in: window)
        try await waitForLabel("fresh cleanup review", in: window)
        try await press("Move to Trash (1)", in: window)
        try await press("Move to Trash", in: window)
        try await waitForLabel("Cleaning up…", in: window)
        lifecycle.grantRevision += 1
        try await waitForLabel("Stopping…", in: window)
        let token = await gate.waitForToken()
        XCTAssertTrue(token.isCancelled())
        await gate.finish(.success(CleanSummary(filesDeleted: 1, bytesFreed: 0, durationSecs: 0,
            errors: [], bytesReadyToReclaim: 8, mode: .trash)))
        try await waitForLabel("Cleanup Complete", in: window)
        XCTAssertTrue(shown(in: window).contains("Items Moved to Trash: 1"))
    }

    func testCancelledReceiptShowsExactPartitionAndFreshScanStartsUnselected() async throws {
        let gate = DeferredFlowCleanup()
        let window = hostCleanup(gate: gate, usesProgress: true, startsUnselected: true,
                                 candidateIDs: ["one", "two", "three"])
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Select test file", in: window)
        try await press("Move to Trash (3)", in: window)
        try await press("Move to Trash", in: window)
        try await press("Stop", in: window)
        await gate.finish(.success(CleanSummary(FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(filesDeleted: 1, plannedFiles: 3, isDryRun: false,
                bytesFreed: 0, logicalBytesRemoved: 0, availableCapacityDelta: 0,
                availableCapacityMeasured: false, bytesReadyToReclaim: 8, mode: .trash,
                errors: [], durationSecs: 1),
            terminal: .cancelled, failedFiles: 0, notAttemptedFiles: 2,
            failureReason: nil
        ))))
        try await waitForLabel("Cleanup Stopped", in: window)
        XCTAssertTrue(shown(in: window).contains("Items Moved to Trash: 1"))
        XCTAssertTrue(shown(in: window).contains("Failed: 0"))
        XCTAssertTrue(shown(in: window).contains("Not Attempted: 2"))
        XCTAssertTrue(shown(in: window).contains("Size moved to Trash: 8 bytes"))
        XCTAssertTrue(shown(in: window).contains("Empty the Trash to gain the space."))
        XCTAssertTrue(shown(in: window).contains("Already moved files remain in Trash. Scan again to review the remaining items; nothing else is moved automatically."))
        XCTAssertFalse(labels(in: window).contains("Cleanup Complete"))
        try assertCompletedFooterFits(in: window)
        try await scanAgain(in: window)
        try await waitForLabel("fresh cleanup review", in: window)
        XCTAssertTrue(labels(in: window).contains("Nothing selected"))
        XCTAssertFalse(labels(in: window).contains("Cleanup Stopped"))
    }

    func testUnknownReceiptCountsAreUnavailableAndRequireRecovery() async throws {
        let gate = DeferredFlowCleanup()
        let window = hostCleanup(gate: gate, usesProgress: true, candidateIDs: ["one", "two", "three"])
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Move to Trash (3)", in: window)
        try await press("Move to Trash", in: window)
        try await waitForLabel("Cleaning up…", in: window)
        await gate.finish(.success(CleanSummary(FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(filesDeleted: 1, plannedFiles: 3, isDryRun: false,
                bytesFreed: 0, logicalBytesRemoved: 0, availableCapacityDelta: 0,
                availableCapacityMeasured: false, bytesReadyToReclaim: 8, mode: .trash,
                errors: [], durationSecs: 1),
            terminal: .recoveryRequired, failedFiles: nil, notAttemptedFiles: nil,
            failureReason: nil
        ))))
        try await waitForLabel("Cleanup Needs Review", in: window)
        // Unknown receipts must qualify these as confirmed counts/bytes,
        // never imply they are the complete set of possible moves.
        for label in ["Failed: —", "Not Attempted: —", "Confirmed Moves to Trash: 1", "Confirmed Size in Trash: 8 bytes"] {
            XCTAssertTrue(shown(in: window).contains(label), label)
        }
        XCTAssertTrue(shown(in: window).contains("Confirmed Moves to Trash: 1"))
        XCTAssertTrue(shown(in: window).contains("Confirmed Size in Trash: 8 bytes"))
        XCTAssertTrue(shown(in: window).contains("Failed: —"))
        XCTAssertTrue(shown(in: window).contains("Not Attempted: —"))
        XCTAssertTrue(shown(in: window).contains("Only confirmed moves are shown. Additional files may have moved; failed and not-attempted counts are unknown. Scan again before making changes."))
        XCTAssertFalse(labels(in: window).contains("Cleanup Complete"))
        try assertCompletedFooterFits(in: window)
    }

    func testCooperativeStopRetainsReceiptObserverUntilCompletedResult() async throws {
        let gate = DeferredFlowCleanup()
        let window = hostCleanup(gate: gate, usesProgress: true)
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Move to Trash (1)", in: window)
        try await press("Move to Trash", in: window)
        try await press("Stop", in: window)
        let token = await gate.waitForToken()
        XCTAssertTrue(token.isCancelled())
        try await waitForLabel("Stopping…", in: window)
        let stop = try XCTUnwrap(windowElements(window).first {
            attribute($0, "accessibilityRole") as? String == "AXButton"
                && attribute($0, "accessibilityLabel") as? String == "Stopping…"
        })
        let enabledSelector = NSSelectorFromString("isAccessibilityEnabled")
        guard stop.responds(to: enabledSelector) else {
            XCTFail("Stop must expose its enabled state")
            throw CancellationError()
        }
        typealias Enabled = @convention(c) (AnyObject, Selector) -> Bool
        let isEnabled = unsafeBitCast(stop.method(for: enabledSelector), to: Enabled.self)
        XCTAssertFalse(isEnabled(stop, enabledSelector))
        XCTAssertFalse(labels(in: window).contains("Scan Again"))
        XCTAssertFalse(labels(in: window).contains("Move to Trash (1)"))
        await gate.finish(.success(CleanSummary(FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(filesDeleted: 1, plannedFiles: 1, isDryRun: false,
                bytesFreed: 0, logicalBytesRemoved: 0, availableCapacityDelta: 0,
                availableCapacityMeasured: false, bytesReadyToReclaim: 8, mode: .trash,
                errors: [], durationSecs: 1),
            terminal: .completed, failedFiles: 0, notAttemptedFiles: 0,
            failureReason: nil
        ))))
        try await waitForLabel("Cleanup Complete", in: window)
        XCTAssertTrue(shown(in: window).contains("Items Moved to Trash: 1"))
        XCTAssertTrue(labels(in: window).contains("Scan Again"))
        XCTAssertTrue(shown(in: window).contains("Size moved to Trash: 8 bytes"))
        XCTAssertTrue(shown(in: window).contains("Empty the Trash to gain the space."))
        XCTAssertFalse(shown(in: window).contains("Already moved files remain in Trash. Scan again to review the remaining items; nothing else is moved automatically."))
    }

    func testPartialReceiptShowsFailedAndUnattemptedSeparatelyAndRequiresFreshReview() async throws {
        let gate = DeferredFlowCleanup()
        let window = hostCleanup(gate: gate, usesProgress: true, startsUnselected: true,
                                 candidateIDs: ["one", "two", "three"])
        defer { window.close() }
        window.setContentSize(NSSize(width: 780, height: 720))
        try await press("Scan", in: window)
        try await press("Select test file", in: window)
        try await press("Move to Trash (3)", in: window)
        try await press("Move to Trash", in: window)
        try await waitForLabel("Cleaning up…", in: window)
        await gate.finish(.success(CleanSummary(FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(filesDeleted: 1, plannedFiles: 3, isDryRun: false,
                bytesFreed: 8, logicalBytesRemoved: 8, availableCapacityDelta: 0,
                availableCapacityMeasured: false, bytesReadyToReclaim: 8, mode: .trash,
                errors: ["A selected cache or log item could not be moved to Trash"], durationSecs: 1),
            terminal: .partial, failedFiles: 1, notAttemptedFiles: 1,
            failureReason: nil
        ))))
        try await waitForLabel("Cleanup Partially Completed", in: window)
        for expected in ["Items Moved to Trash: 1", "Failed: 1", "Not Attempted: 1",
                         "Size moved to Trash: 8 bytes", "Available-capacity measurement unavailable",
                         "Already moved files remain in Trash. Scan again to review the remaining items; nothing else is moved automatically."] {
            XCTAssertTrue(shown(in: window).contains(expected), expected)
        }
        XCTAssertFalse(labels(in: window).contains("Cleanup Complete"))
        try assertCompletedFooterFits(in: window)
        try await scanAgain(in: window)
        try await waitForLabel("fresh cleanup review", in: window)
        XCTAssertTrue(labels(in: window).contains("Nothing selected"))
        XCTAssertFalse(labels(in: window).contains("Cleanup Partially Completed"))
    }

    func testStopBeforeFirstMoveDoesNotClaimAnyFilesWereMoved() async throws {
        let gate = DeferredFlowCleanup()
        let window = hostCleanup(gate: gate, usesProgress: true)
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Move to Trash (1)", in: window)
        try await press("Move to Trash", in: window)
        try await press("Stop", in: window)
        await gate.finish(.success(CleanSummary(FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(filesDeleted: 0, plannedFiles: 1, isDryRun: false,
                bytesFreed: 0, logicalBytesRemoved: 0, availableCapacityDelta: 0,
                availableCapacityMeasured: false, bytesReadyToReclaim: 0, mode: .trash,
                errors: [], durationSecs: 1),
            terminal: .cancelled, failedFiles: 0, notAttemptedFiles: 1,
            failureReason: nil
        ))))
        try await waitForLabel("Cleanup Stopped", in: window)
        XCTAssertTrue(shown(in: window).contains("Items Moved to Trash: 0"))
        XCTAssertTrue(shown(in: window).contains("Not Attempted: 1"))
        XCTAssertTrue(shown(in: window).contains("Size moved to Trash: 0 bytes"))
        XCTAssertTrue(shown(in: window).contains("No files were moved to Trash. Scan again to review the remaining items; nothing else is moved automatically."))
        XCTAssertFalse(labels(in: window).contains("Cleanup Complete"))
    }

    func testScopeRemovalDuringAsyncSetupRequestsStopAndStillPublishesReceipt() async throws {
        let gate = DeferredFlowCleanup()
        let setup = DeferredCleanupSetup()
        let lifecycle = CleanupHostLifecycle()
        let window = hostCleanup(gate: gate, usesProgress: true, lifecycle: lifecycle, setup: setup)
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Move to Trash (1)", in: window)
        try await press("Move to Trash", in: window)
        try await waitForLabel("Cleaning up…", in: window)
        lifecycle.grantID = nil
        try await waitForLabel("Stopping…", in: window)
        let token = await gate.waitForToken()
        XCTAssertTrue(token.isCancelled())
        XCTAssertFalse(labels(in: window).contains("Scan Again"))
        await setup.finish()
        await gate.finish(.success(CleanSummary(filesDeleted: 1, bytesFreed: 0, durationSecs: 1,
                                               errors: [], bytesReadyToReclaim: 8, mode: .trash)))
        try await waitForLabel("Cleanup Complete", in: window)
        XCTAssertTrue(shown(in: window).contains("Items Moved to Trash: 1"))
    }

    func testDisappearanceDuringSetupStopsOldExecutionAndLateErrorCannotReplaceNewFlow() async throws {
        let gate = DeferredFlowCleanup()
        let setup = DeferredCleanupSetup()
        let lifecycle = CleanupHostLifecycle()
        let window = hostCleanup(gate: gate, usesProgress: true, lifecycle: lifecycle, setup: setup)
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Move to Trash (1)", in: window)
        try await press("Move to Trash", in: window)
        try await waitForLabel("Cleaning up…", in: window)
        lifecycle.visible = false
        try await waitForLabel("Away", in: window)
        let token = await gate.waitForToken()
        XCTAssertTrue(token.isCancelled())
        lifecycle.visible = true
        try await press("Scan", in: window)
        try await waitForLabel("fresh cleanup review", in: window)
        await setup.finish()
        await gate.finish(.failure(NSError(domain: "late-cleanup-error", code: 1)))
        await gate.emit("stale cleanup progress")
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertTrue(labels(in: window).contains("fresh cleanup review"))
        XCTAssertFalse(labels(in: window).contains("stale cleanup progress"))
        XCTAssertFalse(labels(in: window).contains(where: { $0.contains("Error:") }))
    }

    func testProgressAfterTerminalCannotReplaceFreshScan() async throws {
        let gate = DeferredFlowCleanup()
        let scanGate = DeferredFlowScan()
        await scanGate.succeed("fresh cleanup review")
        let window = hostCleanup(gate: gate, usesProgress: true, scanGate: scanGate)
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Move to Trash (1)", in: window)
        try await press("Move to Trash", in: window)
        try await waitForLabel("Cleaning up…", in: window)
        await gate.finish(.success(CleanSummary(filesDeleted: 1, bytesFreed: 0, durationSecs: 1,
                                               errors: [], bytesReadyToReclaim: 8, mode: .trash)))
        try await scanAgain(in: window)
        try await waitForLabel("Analyzing your system…", in: window)
        await gate.emit("stale cleanup progress")
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertTrue(labels(in: window).contains("Analyzing your system…"))
        XCTAssertFalse(labels(in: window).contains("stale cleanup progress"))
        await scanGate.succeed("new scan result", scan: 1)
        try await waitForLabel("new scan result", in: window)
    }

    func testCooperativeCleanupWithoutReceiptRequiresFreshScan() async throws {
        let gate = DeferredFlowCleanup()
        let window = hostCleanup(gate: gate, usesProgress: true)
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Move to Trash (1)", in: window)
        try await press("Move to Trash", in: window)
        try await waitForLabel("Cleaning up…", in: window)
        await gate.finish(.failure(CancellationError()))
        try await waitForLabel("Error: Cleanup ended without a verified result. Some files may have moved. Scan again before making changes.", in: window)
        XCTAssertFalse(labels(in: window).contains("Move to Trash (1)"))
    }

    func testNonCancellableCleanupKeepsConfirmationCancelButWaitsForActualResult() async throws {
        let gate = DeferredFlowCleanup()
        let window = hostCleanup(gate: gate)
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Move to Trash (1)", in: window)
        try await press("Cancel", in: window)
        let callsAfterConfirmationCancel = await gate.calls
        XCTAssertTrue(callsAfterConfirmationCancel.isEmpty)
        try await press("Move to Trash (1)", in: window)
        try await press("Move to Trash", in: window)
        try await waitForLabel("Cleaning up…", in: window)

        XCTAssertFalse(labels(in: window).contains("Cancel"), "The selected-root engine cannot cancel an in-flight batch")
        XCTAssertFalse(labels(in: window).contains("Scan Again"))
        XCTAssertFalse(labels(in: window).contains("Move to Trash (1)"))
        await gate.finish(.success(CleanSummary(filesDeleted: 1, bytesFreed: 0, durationSecs: 1,
                                               errors: [], bytesReadyToReclaim: 8, mode: .trash)))
        try await waitForLabel("Cleanup Complete", in: window)
        XCTAssertTrue(shown(in: window).contains("Items Moved to Trash: 1"))
        XCTAssertTrue(labels(in: window).contains("Scan Again"))
    }

    func testCleanupCancellationWithoutReceiptRequiresFreshScanNotStaleReview() async throws {
        let gate = DeferredFlowCleanup()
        let window = hostCleanup(gate: gate)
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Move to Trash (1)", in: window)
        try await press("Move to Trash", in: window)
        try await waitForLabel("Cleaning up…", in: window)
        await gate.finish(.failure(CancellationError()))
        try await waitForLabel("Error: Cleanup ended without a verified result. Some files may have moved. Scan again before making changes.", in: window)
        XCTAssertFalse(labels(in: window).contains("Move to Trash (1)"))
        XCTAssertFalse(labels(in: window).contains("Cleanup Complete"))
    }

    func testLateProgressScanResultCannotReplaceCancellation() async throws {
        let gate = DeferredFlowScan()
        let window = host(gate: gate)
        defer { window.close() }
        try await press("Scan", in: window)
        try await press("Cancel", in: window)
        await gate.succeed("late result must not be reviewed")
        // Drain the released operation and SwiftUI rendering, not a real scanner delay.
        try await Task.sleep(for: .milliseconds(200))

        XCTAssertFalse(labels(in: window).contains("late result must not be reviewed"))
        XCTAssertTrue(labels(in: window).contains("Scan cancelled"))
        XCTAssertTrue(labels(in: window).contains("Scan Again"))
        XCTAssertFalse(labels(in: window).contains("Move to Trash (1)"))
    }

    func testRestartIsNotOverwrittenByThePreviousScanInEitherPath() async throws {
        for usesProgress in [true, false] {
            let gate = DeferredFlowScan()
            let window = host(gate: gate, usesProgress: usesProgress)
            defer { window.close() }
            try await press("Scan", in: window)
            try await press("Cancel", in: window)
            // The stopped scan's own card offers "Scan Again" as a button.
            try await press("Scan Again", in: window)
            await gate.succeed("stale result", scan: 0)
            try await Task.sleep(for: .milliseconds(200))
            XCTAssertTrue(labels(in: window).contains("Cancel"))
            XCTAssertFalse(labels(in: window).contains("stale result"))
            await gate.succeed("fresh result", scan: 1)
            try await waitForLabel("fresh result", in: window)
            XCTAssertFalse(labels(in: window).contains("Scan cancelled"))
            XCTAssertFalse(labels(in: window).contains("stale result"))
        }
    }

    func testLateErrorCannotReplaceOrDisableCancellationOfTheNewScan() async throws {
        for usesProgress in [true, false] {
            let gate = DeferredFlowScan()
            let window = host(gate: gate, usesProgress: usesProgress)
            defer { window.close() }
            try await press("Scan", in: window)
            try await press("Cancel", in: window)
            // The stopped scan's own card offers "Scan Again" as a button.
            try await press("Scan Again", in: window)
            await gate.fail(scan: 0)
            try await Task.sleep(for: .milliseconds(200))
            try await press("Cancel", in: window)
            await gate.succeed("second cancelled result", scan: 1)
            try await Task.sleep(for: .milliseconds(200))
            XCTAssertTrue(labels(in: window).contains("Scan cancelled"))
            XCTAssertFalse(labels(in: window).contains("second cancelled result"))
        }
    }

    private func host(gate: DeferredFlowScan, usesProgress: Bool = true) -> NSWindow {
        enableHostedAccessibility()
        let flow = ScanCleanFlowView<String, Text>(
            title: "Cancellation test", icon: "trash", destructiveActionTitle: "Move to Trash",
            onScan: { try await gate.result() },
            onClean: { _ in fatalError("Cleanup must never be submitted") },
            extractPaths: { _ in [] },
            onScanWithProgress: usesProgress ? { _ in
                (AsyncStream { $0.finish() }, Task { try await gate.result() })
            } : nil,
            resultsContent: { result, _ in Text(result) }
        )
        return hostWindow(flow)
    }

    private func hostCleanup(
        gate: DeferredFlowCleanup, usesProgress: Bool = false, startsUnselected: Bool = false,
        candidateIDs: [String] = ["opaque-test-file"], scanGate: DeferredFlowScan? = nil,
        lifecycle: CleanupHostLifecycle? = nil, setup: DeferredCleanupSetup? = nil
    ) -> NSWindow {
        enableHostedAccessibility()
        let lifecycle = lifecycle ?? CleanupHostLifecycle()
        let content = {
            ScanCleanFlowView<String, AnyView>(
                title: "Cleanup lifecycle test", icon: "trash", destructiveActionTitle: "Move to Trash",
                confirmationAccessIdentity: lifecycle.grantID.map { "\($0):\(lifecycle.grantRevision)" },
                confirmationItems: { _, selected in selected.map {
                    ScanCleanConfirmation.Item(id: $0, name: "Test log", location: "Logs", bytes: 8, trash: true)
                } },
                confirmationContent: { confirmation, cancel, confirm in
                    AnyView(SystemJunkConfirmationSheet(confirmation: confirmation, onCancel: cancel, onConfirm: confirm))
                },
                onScan: {
                    if let scanGate { return try await scanGate.result() }
                    return "fresh cleanup review"
                },
                onClean: { ids in try await gate.result(ids: ids) },
                extractPaths: { _ in startsUnselected ? [] : candidateIDs },
                onCleanWithProgress: usesProgress ? { ids, token in
                    let (stream, tracker) = ProgressTracker.makeStream()
                    await gate.setProgress(tracker)
                    let task = Task {
                        return try await gate.result(ids: ids, token: token)
                    }
                    if let setup { await setup.wait() }
                    return (stream, task)
                } : nil,
                resultsContent: { result, selection in AnyView(VStack {
                    Text(result)
                    Button("Select test file") { selection.wrappedValue = Set(candidateIDs) }
                }) }
            )
        }
        addTeardownBlock {
            await setup?.finish()
            await gate.finish(.failure(CancellationError()))
            await gate.finishProgress()
        }
        return hostWindow(CleanupLifecycleHost(lifecycle: lifecycle, content: content))
    }

    private func enableHostedAccessibility() {
        // SwiftUI lazily publishes its in-process AX tree. Enable it for this
        // test host only, then restore; this does not change macOS permissions.
        let attributes = ["AXManualAccessibility", "AXEnhancedUserInterface"].map {
            NSAccessibility.Attribute(rawValue: $0)
        }
        let previous = attributes.map { NSApp.accessibilityAttributeValue($0) }
        for attribute in attributes { NSApp.accessibilitySetValue(true, forAttribute: attribute) }
        addTeardownBlock { @MainActor in
            for (attribute, value) in zip(attributes, previous) {
                NSApp.accessibilitySetValue(value, forAttribute: attribute)
            }
        }
    }

    private func hostWindow<V: View>(_ flow: V) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1000, height: 760),
                              styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: flow)
        window.makeKeyAndOrderFront(nil)
        window.contentView?.layoutSubtreeIfNeeded()
        return window
    }

    private func attribute(_ object: NSObject, _ name: String) -> Any? {
        let selector = NSSelectorFromString(name)
        guard object.responds(to: selector) else { return nil }
        return object.perform(selector)?.takeUnretainedValue()
    }

    private func elements(_ object: NSObject, depth: Int = 0) -> [NSObject] {
        guard depth < 24 else { return [] }
        let children = attribute(object, "accessibilityChildren") as? [NSObject] ?? []
        return [object] + children.flatMap { elements($0, depth: depth + 1) }
    }

    private func labels(in window: NSWindow) -> [String] {
        windowElements(window).flatMap {
            [attribute($0, "accessibilityLabel") as? String, attribute($0, "accessibilityValue") as? String].compactMap { $0 }
        }
    }

    /// Everything the screen says, label or value: one result line can carry several facts, and
    /// the result's own label carries what Details folds away.
    private func shown(in window: NSWindow) -> String {
        labels(in: window).joined(separator: "\n")
    }

    private func press(_ label: String, in window: NSWindow) async throws {
        for _ in 0..<100 {
            if let button = windowElements(window).first(where: {
                attribute($0, "accessibilityRole") as? String == "AXButton"
                    && attribute($0, "accessibilityLabel") as? String == label
            }) {
                let selector = NSSelectorFromString("accessibilityPerformPress")
                typealias Press = @convention(c) (AnyObject, Selector) -> Bool
                let action = unsafeBitCast(button.method(for: selector), to: Press.self)
                XCTAssertTrue(action(button, selector))
                return
            }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Missing action \(label); labels=\(labels(in: window))")
        throw CancellationError()
    }

    /// "Scan Again ▾" is a menu; its choices are also the menu's accessibility actions, which a
    /// test can take without opening the menu.
    private func scanAgain(_ choice: String = "Same Settings", in window: NSWindow) async throws {
        for _ in 0..<100 {
            if let menu = windowElements(window).first(where: {
                attribute($0, "accessibilityLabel") as? String == "Scan Again"
                    && attribute($0, "accessibilityCustomActions") != nil
            }), let action = (attribute(menu, "accessibilityCustomActions") as? [NSAccessibilityCustomAction])?
                .first(where: { $0.name == choice }) {
                if let handler = action.handler {
                    XCTAssertTrue(handler())
                } else if let target = action.target as? NSObject, let selector = action.selector {
                    _ = target.perform(selector, with: action)
                } else {
                    XCTFail("\(choice) has no way to run")
                }
                return
            }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Missing \(choice) under Scan Again; labels=\(labels(in: window))")
        throw CancellationError()
    }

    private func windowElements(_ window: NSWindow) -> [NSObject] {
        elements(window.contentView!) + window.sheets.flatMap { windowElements($0) }
    }

    private func assertCompletedFooterFits(in window: NSWindow) throws {
        window.contentView?.layoutSubtreeIfNeeded()
        let footer = try XCTUnwrap(windowElements(window).first {
            attribute($0, "accessibilityIdentifier") as? String == "scan.completed.actionBar"
        })
        let children = elements(footer)
        // One shared bar: "Scan Again ▾" on the left, no "New Scan" button beside it.
        XCTAssertFalse(children.contains { attribute($0, "accessibilityLabel") as? String == "New Scan" })
        let again = try XCTUnwrap(children.first {
            attribute($0, "accessibilityLabel") as? String == "Scan Again"
                && attribute($0, "accessibilityRole") as? String != "AXStaticText"
        })
        func frame(_ object: NSObject) -> CGRect {
            let selector = NSSelectorFromString("accessibilityFrame")
            typealias Getter = @convention(c) (AnyObject, Selector) -> CGRect
            guard object.responds(to: selector) else { return .zero }
            return unsafeBitCast(object.method(for: selector), to: Getter.self)(object, selector)
        }
        let visible = window.convertToScreen(window.contentView!.bounds)
        let againFrame = frame(again)
        XCTAssertTrue(visible.insetBy(dx: -1, dy: -1).contains(againFrame))
        XCTAssertGreaterThanOrEqual(againFrame.width, ("Scan Again" as NSString).size(withAttributes: [
            .font: NSFont.systemFont(ofSize: NSFont.systemFontSize)
        ]).width, "the whole title shows")
        for text in children where attribute(text, "accessibilityRole") as? String == "AXStaticText" {
            let textFrame = frame(text)
            XCTAssertTrue(visible.insetBy(dx: -1, dy: -1).contains(textFrame))
            XCTAssertFalse(textFrame.intersects(againFrame))
        }
    }

    private func waitForLabel(_ label: String, in window: NSWindow) async throws {
        for _ in 0..<100 {
            if labels(in: window).contains(label) { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("Missing result \(label); labels=\(labels(in: window))")
        throw CancellationError()
    }
}

private actor DeferredFlowCleanup {
    private var continuation: CheckedContinuation<CleanSummary, Error>?
    private(set) var calls: [[String]] = []
    private(set) var token: CancellationToken?
    private var tokenWaiters: [CheckedContinuation<CancellationToken, Never>] = []
    private var progress: ProgressTracker?
    private var completed: Result<CleanSummary, Error>?

    func setProgress(_ tracker: ProgressTracker) { progress = tracker }
    func emit(_ message: String) {
        progress?.onProgress(progress: FfiProgressInfo(current: 1, total: 3, message: message, percentage: 33))
    }
    func finishProgress() { progress?.finish(); progress = nil }
    func waitForToken() async -> CancellationToken {
        if let token { return token }
        return await withCheckedContinuation { tokenWaiters.append($0) }
    }

    func result(ids: [String], token: CancellationToken? = nil) async throws -> CleanSummary {
        calls.append(ids)
        self.token = token
        if let token {
            tokenWaiters.forEach { $0.resume(returning: token) }
            tokenWaiters = []
        }
        if let completed { return try completed.get() }
        return try await withCheckedThrowingContinuation { continuation = $0 }
    }

    func finish(_ result: Result<CleanSummary, Error>) {
        completed = result
        continuation?.resume(with: result)
        continuation = nil
    }
}

@MainActor
private final class CleanupHostLifecycle: ObservableObject {
    @Published var grantID: String? = "test-grant"
    @Published var grantRevision: UInt64 = 0
    @Published var visible = true
}

private struct CleanupLifecycleHost<Content: View>: View {
    @ObservedObject var lifecycle: CleanupHostLifecycle
    let content: () -> Content
    var body: some View {
        if lifecycle.visible { content() }
        else { Text("Away") }
    }
}

private actor DeferredCleanupSetup {
    private var continuation: CheckedContinuation<Void, Never>?
    private var finished = false
    func wait() async {
        if finished { return }
        await withCheckedContinuation { continuation = $0 }
    }
    func finish() {
        finished = true
        continuation?.resume()
        continuation = nil
    }
}

private actor DeferredFlowScan {
    private var nextID = 0
    private var continuations: [Int: CheckedContinuation<String, Error>] = [:]
    private var completed: [Int: Result<String, Error>] = [:]

    func result() async throws -> String {
        let id = nextID
        nextID += 1
        if let result = completed[id] { return try result.get() }
        return try await withCheckedThrowingContinuation { continuations[id] = $0 }
    }

    func succeed(_ value: String, scan: Int = 0) {
        complete(.success(value), scan: scan)
    }

    func fail(scan: Int) {
        complete(.failure(NSError(domain: "CancelledTestScan", code: 1)), scan: scan)
    }

    private func complete(_ result: Result<String, Error>, scan: Int) {
        completed[scan] = result
        continuations.removeValue(forKey: scan)?.resume(with: result)
    }
}

@MainActor
final class SystemJunkConfirmationTests: XCTestCase {
    func testSelectionMapsOnlySelectedItemsInReviewOrderWithoutCollapsingDuplicateNames() throws {
        let result = review(items: [
            item(id: "opaque-a", name: "shared.log", location: "Logs", size: 12),
            item(id: "opaque-b", name: "ignored.cache", location: "Caches", size: 99),
            item(id: "opaque-c", name: "shared.log", location: "Caches", size: 30),
        ])

        let selected = try XCTUnwrap(SystemJunkConfirmationSelection.items(
            from: result,
            selectedCandidateIDs: ["opaque-c", "opaque-a"]
        ))

        XCTAssertEqual(selected.map(\.id), ["opaque-a", "opaque-c"])
        XCTAssertEqual(selected.map(\.name), ["shared.log", "shared.log"])
        XCTAssertEqual(selected.map(\.location), ["Logs", "Caches"])
        XCTAssertEqual(selected.map(\.bytes), [12, 30])
    }

    func testReviewNamesTheFolderEachItemSitsInSoSameNamedFilesAreDistinct() throws {
        var first = item(id: "opaque-a", name: "en_US.cshelpindex", location: "Caches", size: 12)
        first.relativeLocation = "Caches/com.apple.helpd/Generated/a"
        var second = item(id: "opaque-b", name: "en_US.cshelpindex", location: "Caches", size: 30)
        second.relativeLocation = "Caches/com.apple.helpd/Generated/b"
        let older = item(id: "opaque-c", name: "run.log", location: "Logs", size: 4)

        let selected = try XCTUnwrap(SystemJunkConfirmationSelection.items(
            from: review(items: [first, second, older]),
            selectedCandidateIDs: ["opaque-a", "opaque-b", "opaque-c"]
        ))

        XCTAssertEqual(selected.map(\.location),
                       ["Caches/com.apple.helpd/Generated/a", "Caches/com.apple.helpd/Generated/b", "Logs"])
    }

    func testSelectionRejectsAnEmptySelection() {
        let result = review(items: [
            item(id: "opaque-a", name: "a.log", location: "Logs", size: 12),
        ])

        XCTAssertNil(SystemJunkConfirmationSelection.items(
            from: result,
            selectedCandidateIDs: []
        ))
    }

    func testSelectionRejectsForeignCandidateIDsInsteadOfExecutingASubset() {
        let result = review(items: [
            item(id: "opaque-a", name: "a.log", location: "Logs", size: 12),
        ])

        XCTAssertNil(SystemJunkConfirmationSelection.items(
            from: result,
            selectedCandidateIDs: ["opaque-a", "foreign-id"]
        ))
    }

    func testSelectionRejectsDuplicateCandidateIDsInTheReview() {
        let result = review(items: [
            item(id: "opaque-a", name: "first.log", location: "Logs", size: 12),
            item(id: "opaque-a", name: "second.log", location: "Logs", size: 30),
        ])

        XCTAssertNil(SystemJunkConfirmationSelection.items(
            from: result,
            selectedCandidateIDs: ["opaque-a"]
        ))
    }

    func testSelectionRejectsUnavailableAndCancelledReviews() {
        let candidate = item(id: "opaque-a", name: "a.log", location: "Logs", size: 12)

        XCTAssertNil(SystemJunkConfirmationSelection.items(
            from: review(items: [candidate], cleanupAvailable: false),
            selectedCandidateIDs: ["opaque-a"]
        ))
        XCTAssertNil(SystemJunkConfirmationSelection.items(
            from: review(items: [candidate], terminal: .cancelled),
            selectedCandidateIDs: ["opaque-a"]
        ))
    }

    func testPreparationComputesHandDerivedTotalIncludingZeroSizedItems() throws {
        let state = ScanCleanConfirmationState()

        let confirmation = try XCTUnwrap(state.prepare(
            items: [
                confirmationItem(id: "opaque-a", bytes: 0),
                confirmationItem(id: "opaque-b", bytes: 42),
            ],
            context: context(review: "review-a", access: "grant-a", selected: ["opaque-a", "opaque-b"])
        ))

        XCTAssertEqual(confirmation.logicalBytes, 42)
        XCTAssertEqual(confirmation.items.map(\.bytes), [0, 42])
    }

    func testRevokedAccessBlocksReviewAndRequestsFolderRecovery() {
        XCTAssertEqual(ScanCleanReviewAccess(
            requiresGrant: true, scannedGrantID: "grant-a", currentGrantID: nil
        ), .needsFolder)
    }

    func testRestoredOrChangedGrantDoesNotReauthorizeOldReviewWithoutRescan() {
        XCTAssertEqual(ScanCleanReviewAccess(
            requiresGrant: true, scannedGrantID: "grant-a", currentGrantID: "grant-b"
        ), .needsScan)
        XCTAssertEqual(ScanCleanReviewAccess(
            requiresGrant: true, scannedGrantID: nil, currentGrantID: "grant-a"
        ), .needsScan)
    }

    func testSameScannedGrantAndNonGrantFlowsRemainCurrent() {
        XCTAssertEqual(ScanCleanReviewAccess(
            requiresGrant: true, scannedGrantID: "grant-a", currentGrantID: "grant-a"
        ), .current)
        XCTAssertEqual(ScanCleanReviewAccess(
            requiresGrant: false, scannedGrantID: nil, currentGrantID: nil
        ), .current)
    }

    func testRevokedContextRejectsQueuedExecutionWithoutInvokingSideEffect() throws {
        let state = ScanCleanConfirmationState()
        let scope = context(review: "review-a", access: "grant-a", selected: ["opaque-a"])
        let confirmation = try XCTUnwrap(state.prepare(
            items: [confirmationItem(id: "opaque-a", bytes: 76)], context: scope
        ))
        let execution = try XCTUnwrap(state.consumeExecution(id: confirmation.id, context: scope))
        var didSubmit = false

        let result = state.beginIfCurrent(execution, currentContext: nil) { _ in didSubmit = true }

        XCTAssertNil(result)
        XCTAssertFalse(didSubmit)
    }

    func testPreparationKeepsAnAllZeroSelectionExecutable() throws {
        let state = ScanCleanConfirmationState()
        let scope = context(review: "review-a", access: "grant-a", selected: ["opaque-a"])

        let confirmation = try XCTUnwrap(state.prepare(
            items: [confirmationItem(id: "opaque-a", bytes: 0)],
            context: scope
        ))

        XCTAssertEqual(confirmation.logicalBytes, 0)
        XCTAssertEqual(state.consume(id: confirmation.id, context: scope), ["opaque-a"])
    }

    func testPreparationMarksOverflowUnavailableAndBlocksExecution() throws {
        let state = ScanCleanConfirmationState()
        let scope = context(review: "review-a", access: "grant-a", selected: ["opaque-a", "opaque-b"])

        let confirmation = try XCTUnwrap(state.prepare(
            items: [
                confirmationItem(id: "opaque-a", bytes: UInt64.max),
                confirmationItem(id: "opaque-b", bytes: 1),
            ],
            context: scope
        ))

        XCTAssertNil(confirmation.logicalBytes)
        XCTAssertNil(state.consume(id: confirmation.id, context: scope))
    }

    func testCancellationIsIdentityScopedAndAnOldCallbackCannotCancelANewerConfirmation() throws {
        let state = ScanCleanConfirmationState()
        let scope = context(review: "review-a", access: "grant-a", selected: ["opaque-a"])
        let old = try XCTUnwrap(state.prepare(
            items: [confirmationItem(id: "opaque-a", bytes: 12)],
            context: scope
        ))
        state.cancel(id: old.id)
        XCTAssertNil(state.consume(id: old.id, context: scope))

        let next = try XCTUnwrap(state.prepare(
            items: [confirmationItem(id: "opaque-a", bytes: 12)],
            context: scope
        ))
        state.cancel(id: old.id)

        XCTAssertEqual(state.consume(id: next.id, context: scope), ["opaque-a"])
    }

    func testConsumeReturnsFrozenIDsOnceEvenIfTheOriginalItemsChange() throws {
        let state = ScanCleanConfirmationState()
        let scope = context(review: "review-a", access: "grant-a", selected: ["opaque-a"])
        var mutableItems = [confirmationItem(id: "opaque-a", bytes: 12)]
        let confirmation = try XCTUnwrap(state.prepare(items: mutableItems, context: scope))

        mutableItems[0] = confirmationItem(id: "opaque-b", bytes: 99)

        XCTAssertEqual(state.pending?.items.first?.name, "item-opaque-a")
        XCTAssertEqual(state.pending?.items.first?.bytes, 12)
        XCTAssertEqual(state.consume(id: confirmation.id, context: scope), ["opaque-a"])
        XCTAssertNil(state.consume(id: confirmation.id, context: scope))
    }

    func testConsumeRejectsChangedReviewAccessOrSelectionContext() throws {
        let item = confirmationItem(id: "opaque-a", bytes: 12)
        let original = context(review: "review-a", access: "grant-a", selected: ["opaque-a"])
        let changedContexts = [
            context(review: "review-b", access: "grant-a", selected: ["opaque-a"]),
            context(review: "review-a", access: "grant-b", selected: ["opaque-a"]),
            context(review: "review-a", access: "grant-a", selected: ["opaque-b"]),
        ]

        for changed in changedContexts {
            let state = ScanCleanConfirmationState()
            let confirmation = try XCTUnwrap(state.prepare(items: [item], context: original))

            XCTAssertNil(state.consume(id: confirmation.id, context: changed))
        }
    }

    func testInvalidationAndLateCallbacksCannotAffectANewerConfirmation() throws {
        let state = ScanCleanConfirmationState()
        let oldScope = context(review: "review-a", access: "grant-a", selected: ["opaque-a"])
        let newScope = context(review: "review-b", access: "grant-b", selected: ["opaque-b"])
        let old = try XCTUnwrap(state.prepare(
            items: [confirmationItem(id: "opaque-a", bytes: 12)],
            context: oldScope
        ))
        state.invalidate()
        XCTAssertNil(state.consume(id: old.id, context: oldScope))

        let next = try XCTUnwrap(state.prepare(
            items: [confirmationItem(id: "opaque-b", bytes: 30)],
            context: newScope
        ))
        state.cancel(id: old.id)

        XCTAssertEqual(state.consume(id: next.id, context: newScope), ["opaque-b"])
    }

    func testInvalidationAfterConsumeRevokesQueuedFallbackSubmission() async throws {
        let state = ScanCleanConfirmationState()
        let scope = context(review: "review-a", access: "grant-a", selected: ["opaque-a"])
        let confirmation = try XCTUnwrap(state.prepare(
            items: [confirmationItem(id: "opaque-a", bytes: 12)],
            context: scope
        ))
        let execution = try XCTUnwrap(state.consumeExecution(
            id: confirmation.id,
            context: scope
        ))
        var submittedIDs: [String] = []

        let queuedFallback = Task { @MainActor in
            guard let candidateIDs = state.claimIfCurrent(
                execution,
                currentContext: scope
            ) else { return nil as Int? }
            submittedIDs = candidateIDs
            return 1
        }
        state.invalidate()

        let result = await queuedFallback.value
        XCTAssertNil(result)
        XCTAssertEqual(submittedIDs, [])
    }

    func testConsumedExecutionSurvivesSheetDismissCallbackAndSubmitsOnlyOnce() async throws {
        let state = ScanCleanConfirmationState()
        let scope = context(review: "review-a", access: "grant-a", selected: ["opaque-a"])
        let confirmation = try XCTUnwrap(state.prepare(
            items: [confirmationItem(id: "opaque-a", bytes: 12)],
            context: scope
        ))
        let execution = try XCTUnwrap(state.consumeExecution(
            id: confirmation.id,
            context: scope
        ))
        state.cancel(id: confirmation.id)
        var submittedIDs: [String] = []

        let first = state.claimIfCurrent(
            execution,
            currentContext: scope
        )
        submittedIDs = first ?? []
        let replay = state.claimIfCurrent(
            execution,
            currentContext: scope
        )

        XCTAssertEqual(first, ["opaque-a"])
        XCTAssertNil(replay)
        XCTAssertEqual(submittedIDs, ["opaque-a"])
    }

    func testChangedContextAfterConsumeBlocksFinalSubmission() async throws {
        let state = ScanCleanConfirmationState()
        let original = context(review: "review-a", access: "grant-a", selected: ["opaque-a"])
        let changedAccess = context(review: "review-a", access: "grant-b", selected: ["opaque-a"])
        let confirmation = try XCTUnwrap(state.prepare(
            items: [confirmationItem(id: "opaque-a", bytes: 12)],
            context: original
        ))
        let execution = try XCTUnwrap(state.consumeExecution(
            id: confirmation.id,
            context: original
        ))
        var submittedIDs: [String] = []

        let result = state.claimIfCurrent(
            execution,
            currentContext: changedAccess
        )
        if let result { submittedIDs = result }

        XCTAssertNil(result)
        XCTAssertEqual(submittedIDs, [])
    }

    func testRejectedQueuedExecutionPreservesNewerFlowProgressAndTaskState() async throws {
        let state = ScanCleanConfirmationState()
        let scope = context(review: "review-a", access: "grant-a", selected: ["opaque-a"])
        let confirmation = try XCTUnwrap(state.prepare(
            items: [confirmationItem(id: "opaque-a", bytes: 12)],
            context: scope
        ))
        let execution = try XCTUnwrap(state.consumeExecution(
            id: confirmation.id,
            context: scope
        ))
        var flowMarker = "scanning-new-review"
        var progressMarker: Double? = 0.4
        var taskMarker = "new-scan-task"

        let rejectedRequest = Task { @MainActor in
            state.beginIfCurrent(
                execution,
                currentContext: scope
            ) { _ in
                flowMarker = "cleaning-old-review"
                progressMarker = nil
                taskMarker = "old-clean-task"
            }
        }
        state.invalidate()

        let result = await rejectedRequest.value
        XCTAssertNil(result)
        XCTAssertEqual(flowMarker, "scanning-new-review")
        XCTAssertEqual(progressMarker, 0.4)
        XCTAssertEqual(taskMarker, "new-scan-task")
    }

    private func context(
        review: String,
        access: String,
        selected: Set<String>
    ) -> ScanCleanConfirmationContext {
        ScanCleanConfirmationContext(
            reviewIdentity: review,
            accessIdentity: access,
            selectedIDs: selected
        )
    }

    private func confirmationItem(id: String, bytes: UInt64) -> ScanCleanConfirmation.Item {
        ScanCleanConfirmation.Item(
            id: id,
            name: "item-\(id)",
            location: "Logs",
            bytes: bytes,
            trash: true
        )
    }

    private func item(
        id: String,
        name: String,
        location: String,
        size: UInt64
    ) -> FfiSystemJunkItem {
        FfiSystemJunkItem(
            candidateId: id,
            displayName: name,
            locationLabel: location,
            size: size,
            category: .userLog,
            defaultSelected: true
        )
    }

    private func review(
        items: [FfiSystemJunkItem],
        terminal: FfiScanTerminal = .completed,
        cleanupAvailable: Bool = true
    ) -> FfiSystemJunkReview {
        FfiSystemJunkReview(
            items: items,
            totalSize: 0,
            coverage: FfiStorageCoverage(
                terminal: terminal,
                issueReasons: [],
                reviewedEntries: UInt64(items.count),
                unavailableEntries: 0,
                skippedEntries: 0
            ),
            cleanupAvailable: cleanupAvailable
        )
    }
}
