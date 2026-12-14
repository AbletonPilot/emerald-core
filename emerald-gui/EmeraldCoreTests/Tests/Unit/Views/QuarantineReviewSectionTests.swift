import AppKit
import Combine
import SwiftUI
import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

@MainActor
final class QuarantineReviewSectionTests: XCTestCase {
    func testPendingMessageDistinguishesRestoreFromReadOnlyInventoryRefresh() {
        XCTAssertEqual(
            QuarantineReviewSection.pendingMessage(itemID: "restore-item"),
            "Restoring…"
        )
        XCTAssertEqual(
            QuarantineReviewSection.pendingMessage(itemID: nil),
            "Refreshing list…"
        )
    }

    func testCompletedReceiptRequiresMatchingRequestAndConsistentSuccess() {
        let completed = receipt(terminal: .completed, success: true, reason: nil)
        XCTAssertEqual(
            QuarantineReviewSection.feedback(
                for: completed, requestedItemID: "item-1", requestedAction: .restore
            ),
            .init(message: "Restored to original location", tone: .success, offersRefresh: false)
        )

        let contradictory = receipt(terminal: .completed, success: false, reason: nil)
        XCTAssertEqual(
            QuarantineReviewSection.feedback(
                for: contradictory, requestedItemID: "item-1", requestedAction: .restore
            )?.offersRefresh,
            true
        )
        XCTAssertEqual(
            QuarantineReviewSection.feedback(
                for: completed, requestedItemID: "different", requestedAction: .restore
            )?.tone,
            .warning
        )
    }

    func testPartialReasonsTruthfullyDescribeAlreadyRestoredFile() {
        let cases: [(FfiQuarantineReviewReason, String)] = [
            (.ignoreUnsupported, "The file was restored, but this item cannot be added to the ignore list."),
            (.ignoreStateUnavailable, "The file was restored, but the ignore list could not be updated."),
            (.metadataRetained, "The file was restored, but some quarantine metadata could not be removed."),
        ]

        for (reason, expected) in cases {
            let result = FfiQuarantineReviewResult(
                itemId: "item-1", action: .restoreAndIgnore, terminal: .partial,
                success: false, reason: reason
            )
            let feedback = QuarantineReviewSection.feedback(
                for: result, requestedItemID: "item-1", requestedAction: .restoreAndIgnore
            )
            XCTAssertEqual(feedback?.message, expected)
            XCTAssertEqual(feedback?.tone, .warning)
            XCTAssertEqual(feedback?.offersRefresh, true)
        }
    }

    func testHostedLongIdentityKeepsRestoreControlVisible() async throws {
        let result = receipt(terminal: .rejected, success: false, reason: .identityChanged)
        var refreshed = false
        var restoreRequested = false
        var restoreAndIgnoreRequested = false
        let item = FfiQuarantineItem(
            itemId: "current-item", safeLabel: "Quarantined item with a long readable label",
            threatFamily: "Stub.Threat", quarantinedAt: "2026-09-09T00:00:00Z",
            availableActions: [.restore, .restoreAndIgnore]
        )
        let display = FfiProtectionItemDisplay(
            itemId: item.itemId,
            fileName: "Quarterly financial report with a deliberately long but readable name.pdf",
            originalParentPath: "/Selected Folder/Very Long Parent Directory/Archive/2026/September"
        )
        let view = QuarantineReviewSection(
            items: [item], displays: [item.itemId: display], result: result, requestedItemID: "item-1", requestedAction: .restore,
            inventoryError: nil, isPending: false, pendingItemID: nil,
            onRestore: { itemID, action in
                restoreRequested = itemID == item.itemId && action == .restore
                restoreAndIgnoreRequested = itemID == item.itemId && action == .restoreAndIgnore
            },
            onRefresh: { refreshed = true }
        )
        let window = host(view, size: NSSize(width: 740, height: 300))
        try await Task.sleep(for: .milliseconds(150))
        attachBitmap(of: window)
        let feedback = try XCTUnwrap(element("malware.quarantine.feedback", in: window))
        let refresh = try XCTUnwrap(element("malware.quarantine.refresh", in: window))
        let restore = try XCTUnwrap(element("malware.quarantine.restore", in: window))
        let restoreAndIgnore = try XCTUnwrap(element("malware.quarantine.restoreAndIgnore", in: window))

        XCTAssertEqual(attribute(feedback, "accessibilityValue") as? String,
                       "This quarantine item changed and could not be restored safely.")
        XCTAssertEqual(attribute(refresh, "accessibilityLabel") as? String, "Refresh List")
        let filenameElement = try XCTUnwrap(elements(window.contentView!).first {
            accessibilityStrings(for: $0).contains(display.fileName)
        })
        let parentElement = try XCTUnwrap(elements(window.contentView!).first {
            accessibilityStrings(for: $0).contains(display.originalParentPath)
        })
        let visible = window.convertToScreen(window.contentView!.bounds)
        XCTAssertTrue(visible.contains(accessibilityFrame(filenameElement)))
        XCTAssertTrue(visible.contains(accessibilityFrame(parentElement)))
        XCTAssertTrue(visible.contains(accessibilityFrame(feedback)))
        let frame = accessibilityFrame(refresh)
        XCTAssertGreaterThan(frame.width, 0)
        XCTAssertGreaterThan(frame.height, 0)
        XCTAssertTrue(visible.contains(frame))
        XCTAssertTrue(press(refresh))
        XCTAssertTrue(refreshed)
        let restoreFrame = accessibilityFrame(restore)
        XCTAssertGreaterThan(restoreFrame.width, 0)
        XCTAssertTrue(visible.contains(restoreFrame))
        XCTAssertTrue(press(restore))
        XCTAssertTrue(restoreRequested)
        let restoreIgnoreFrame = accessibilityFrame(restoreAndIgnore)
        XCTAssertGreaterThan(restoreIgnoreFrame.width, 0)
        XCTAssertTrue(visible.contains(restoreIgnoreFrame))
        XCTAssertTrue(press(restoreAndIgnore))
        XCTAssertTrue(restoreAndIgnoreRequested)
    }

    func testHostedThreatIdentityKeepsFilenameCheckboxAndExpansionVisible() async throws {
        let threat = FfiThreatInfo(
            findingId: "threat-long-identity", safeLabel: "Detected item",
            threatFamily: "Stub.Threat", threatType: .malware, signal: .yara,
            definitionVersion: "fixture-v1", reason: .definitionMatch,
            confidence: .high, remediationAvailable: true
        )
        let display = FfiProtectionItemDisplay(
            itemId: threat.findingId,
            fileName: "Quarterly financial report with a deliberately long but readable name.pdf",
            originalParentPath: "/Selected Folder/Very Long Parent Directory/Archive/2026/September"
        )
        var toggled = false
        let row = ThreatRow(
            threat: threat, display: display, isSelected: false,
            onToggleSelection: { toggled = true }, onAction: { _ in }
        )
        .environment(AppState(folderAccessStore: EmptyProtectionAccessStore()))
        let view = ZStack {
            Theme.surfacePrimary.ignoresSafeArea()
            row.padding(Theme.Spacing.md)
        }
        .preferredColorScheme(.dark)
        let window = host(view, size: NSSize(width: 740, height: 260))
        try await Task.sleep(for: .milliseconds(150))
        attachBitmap(of: window, named: "protection-threat-identity-collapsed")
        dumpAccessibilityTree(of: window)

        let filename = try XCTUnwrap(elements(window.contentView!).first {
            accessibilityStrings(for: $0).contains { $0.contains(display.fileName) }
        })
        let parent = try XCTUnwrap(elements(window.contentView!).first {
            accessibilityStrings(for: $0).contains { $0.contains(display.originalParentPath) }
        })
        let checkbox = try XCTUnwrap(elements(window.contentView!).first {
            (attribute($0, "accessibilityRole") as? String) == "AXCheckBox"
                && accessibilityStrings(for: $0).contains { $0.contains(display.fileName) }
        })
        let expand = try XCTUnwrap(elements(window.contentView!).first {
            accessibilityStrings(for: $0).contains { $0.contains("Expand details") }
        })
        let visible = window.convertToScreen(window.contentView!.bounds)
        for element in [filename, parent, checkbox, expand] {
            let frame = accessibilityFrame(element)
            XCTAssertGreaterThan(frame.width, 0)
            XCTAssertGreaterThan(frame.height, 0)
            XCTAssertTrue(visible.contains(frame))
        }
        XCTAssertTrue(press(checkbox))
        XCTAssertTrue(toggled)
        XCTAssertTrue(press(expand))
        XCTAssertNotNil(elements(window.contentView!).first {
            accessibilityStrings(for: $0).contains { $0.contains("Collapse details") }
        })
        try await Task.sleep(for: .milliseconds(150))
        attachBitmap(of: window, named: "protection-threat-identity-expanded")
    }

    func testHostedConfirmationCancelRetiresLongIdentity() async throws {
        guard ProcessInfo.processInfo.environment["EMERALD_ENABLE_NATIVE_CONFIRMATION_AX"] == "1" else {
            throw XCTSkip(
                "This macOS XCTest host reports native confirmation Cancel as non-pressable; "
                    + "run with EMERALD_ENABLE_NATIVE_CONFIRMATION_AX=1 on a compatible candidate host."
            )
        }
        let mock = MockEmeraldEngine()
        let threat = FfiThreatInfo(
            findingId: "confirmation-long-identity", safeLabel: "Detected item",
            threatFamily: "Stub.Threat", threatType: .malware, signal: .yara,
            definitionVersion: "fixture-v1", reason: .definitionMatch,
            confidence: .high, remediationAvailable: true
        )
        let display = FfiProtectionItemDisplay(
            itemId: threat.findingId,
            fileName: "Quarterly financial report with a deliberately long but readable name.pdf",
            originalParentPath: "/Selected Folder/Very Long Parent Directory/Archive/2026/September"
        )
        mock.scanThreatsResult = .success(FfiProtectionResult(
            threats: [threat], filesScanned: 1, directoriesScanned: 1, scanDurationSecs: 0.1,
            status: .threatsFound, terminal: .completed, issueReasons: []
        ))
        mock.threatDisplaysResult = .success([display])
        let vm = MalwareRemovalViewModel(engine: mock)
        await vm.performScan(grantID: "hosted-confirmation-grant")
        let window = host(
            MalwareRemovalView(viewModel: vm)
                .environment(AppState(folderAccessStore: EmptyProtectionAccessStore())),
            size: NSSize(width: 850, height: 720)
        )
        addTeardownBlock { @MainActor in
            if vm.showActionConfirmation { vm.cancelActionConfirmation() }
        }

        var dialogWasVisible = false
        var filenameWasVisible = false
        var cancelWasPressed = false
        let dialogHandled = expectation(description: "Native confirmation dialog handled")
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(150)) { [self] in
            defer { dialogHandled.fulfill() }
            guard let dialog = confirmationDialog(attachedTo: window) else {
                vm.cancelActionConfirmation()
                return
            }
            dialogWasVisible = true
            attachBitmap(of: dialog, named: "protection-confirmation-long-identity")
            filenameWasVisible = elements(dialog.contentView!).contains {
                accessibilityStrings(for: $0).contains { $0.contains(display.fileName) }
                    && accessibilityFrame($0).width > 0
            }
            if let cancel = elements(dialog.contentView!).first(where: {
                (attribute($0, "accessibilityRole") as? String) == "AXButton"
                    && accessibilityStrings(for: $0).contains("Cancel")
            }) {
                cancelWasPressed = press(cancel)
            }
            if !cancelWasPressed { vm.cancelActionConfirmation() }
        }
        vm.requestAction(.quarantine, single: threat)
        await fulfillment(of: [dialogHandled], timeout: 2)

        XCTAssertTrue(dialogWasVisible)
        XCTAssertTrue(filenameWasVisible)
        XCTAssertTrue(cancelWasPressed)
        XCTAssertFalse(vm.showActionConfirmation)
        XCTAssertNil(vm.scanResult)
        XCTAssertTrue(vm.threatDisplays.isEmpty)
        XCTAssertEqual(mock.revokeThreatRemediationLastFindingIds, [threat.findingId])
    }

    private func receipt(
        terminal: FfiQuarantineReviewTerminal,
        success: Bool,
        reason: FfiQuarantineReviewReason?
    ) -> FfiQuarantineReviewResult {
        FfiQuarantineReviewResult(
            itemId: "item-1", action: .restore, terminal: terminal,
            success: success, reason: reason
        )
    }

    func testPartialEmptyScanNeverAnnouncesCleanAndRescanClearsOldResult() async throws {
        let mock = MockEmeraldEngine()
        let vm = MalwareRemovalViewModel(engine: mock)
        vm.scanResult = FfiProtectionResult(
            threats: [], filesScanned: 3, directoriesScanned: 1, scanDurationSecs: 0.1,
            status: .incomplete, terminal: .partial, issueReasons: [.permissionDenied]
        )
        vm.flowState = .results
        let window = host(
            MalwareRemovalView(viewModel: vm).environment(AppState(folderAccessStore: EmptyProtectionAccessStore())),
            size: NSSize(width: 850, height: 720)
        )
        try await Task.sleep(for: .milliseconds(150))
        let labels = elements(window.contentView!).flatMap {
            [attribute($0, "accessibilityLabel") as? String,
             attribute($0, "accessibilityValue") as? String].compactMap { $0 }
        }
        XCTAssertFalse(labels.contains { $0.contains("No Threats Found") }, "An incomplete scan is not a clean result")
        XCTAssertFalse(labels.contains { $0.contains("No threats were detected in the selected folder") })
        let ready = expectation(description: "Initial inventory loading settled")
        let readiness = vm.$isQuarantineReviewPending.filter { !$0 }.prefix(1).sink { _ in ready.fulfill() }
        await fulfillment(of: [ready], timeout: 2)
        readiness.cancel()
        // @Published completion precedes SwiftUI's next AX tree update. Never
        // keep an element from the disabled/loading tree across that update.
        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        var currentButton: NSObject?
        repeat {
            await Task.yield()
            window.contentView?.layoutSubtreeIfNeeded()
            currentButton = elements(window.contentView!).first {
                attribute($0, "accessibilityIdentifier") as? String == "malware.scanAgain"
                    && isAccessibilityEnabled($0)
            }
        } while currentButton == nil && ContinuousClock.now < deadline
        let again = try XCTUnwrap(currentButton, "Current enabled Scan Again menu must be accessible")
        let restarted = expectation(description: "Hosted AX press delivered restart action")
        let restart = vm.$flowState.filter { $0 == .idle }.prefix(1).sink { _ in restarted.fulfill() }
        defer { restart.cancel() }
        XCTAssertTrue(takeScanAgainChoice("Change Settings", on: again))
        await fulfillment(of: [restarted], timeout: 2)
        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertNil(vm.scanResult, "Review restart must retire the old result")
        XCTAssertEqual(mock.handleThreatInvocations, 0)
    }

    /// No threat found reads as calm even when some files went unread; that gap is one grey note.
    /// A scan that was stopped or could not run never reads as "no threats".
    func testHostedEmptyResultsSayNoThreatsAndNoteUncheckedFiles() async throws {
        let vm = MalwareRemovalViewModel(engine: MockEmeraldEngine())
        vm.flowState = .results
        let window = host(
            MalwareRemovalView(viewModel: vm).environment(AppState(folderAccessStore: EmptyProtectionAccessStore())),
            size: NSSize(width: 850, height: 720)
        )
        let clean = "No threats found", unchecked = "Some files couldn’t be checked"
        let cases: [(FfiScanTerminal, FfiProtectionStatus, [FfiScanIssueReason], String, Bool)] = [
            (.completed, .clean, [], clean, false),
            (.partial, .incomplete, [.permissionDenied], clean, true),
            (.cancelled, .incomplete, [], "Scan cancelled", false),
            (.unsupported, .incomplete, [], "Scan not supported", false),
            (.completed, .clean, [.permissionDenied], clean, true),
            (.completed, .incomplete, [], clean, true),
        ]
        for (terminal, status, issues, title, notesUnchecked) in cases {
            vm.scanResult = FfiProtectionResult(
                threats: [], filesScanned: 3, directoriesScanned: 1, scanDurationSecs: 0.1,
                status: status, terminal: terminal, issueReasons: issues
            )
            try await Task.sleep(for: .milliseconds(150))
            let labels = elements(window.contentView!).flatMap {
                [attribute($0, "accessibilityLabel") as? String,
                 attribute($0, "accessibilityValue") as? String].compactMap { $0 }
            }
            XCTAssertTrue(labels.contains { $0.contains(title) }, "Missing \(title)")
            XCTAssertEqual(labels.contains { $0.contains(clean) }, title == clean, "\(terminal)")
            XCTAssertEqual(labels.contains { $0.contains(unchecked) }, notesUnchecked, "\(terminal) \(issues)")
        }
    }

    func testHostedCancelKeepsStoppingFeedbackUntilEngineSettles() async throws {
        let mock = MockEmeraldEngine()
        let gate = PendingMalwareScanResult()
        let started = expectation(description: "Engine scan started")
        mock.scanThreatsHandler = { _ in
            started.fulfill()
            return try await gate.wait()
        }
        let vm = MalwareRemovalViewModel(engine: mock)
        let scan = Task { await vm.performScan(grantID: "hosted-cancel-grant") }
        await fulfillment(of: [started], timeout: 2)
        let window = host(
            MalwareRemovalView(viewModel: vm).environment(AppState(folderAccessStore: EmptyProtectionAccessStore(
                grants: [FolderAccessGrant(id: "hosted-cancel-grant", displayName: "Synthetic folder", state: .granted)]
            ))),
            size: NSSize(width: 850, height: 720)
        )
        // Always release the controlled service, even if an AX lookup fails.
        addTeardownBlock { await gate.finish(.success(.empty)); await scan.value }
        try await Task.sleep(for: .milliseconds(150))
        let cancel = try XCTUnwrap(elements(window.contentView!).first {
            attribute($0, "accessibilityLabel") as? String == "Cancel"
        })
        XCTAssertTrue(press(cancel))
        try await Task.sleep(for: .milliseconds(150))
        let stoppingLabels = elements(window.contentView!).compactMap {
            attribute($0, "accessibilityLabel") as? String
        }
        XCTAssertTrue(stoppingLabels.contains { $0.contains("Stopping scan…") })
        XCTAssertFalse(stoppingLabels.contains("Cancel"))
        XCTAssertTrue(vm.isQuarantineInteractionPending)
        await gate.finish(.success(.empty))
        await scan.value
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertEqual(vm.flowState, .idle)
        XCTAssertTrue(vm.scanWasCancelled)
        XCTAssertFalse(vm.isQuarantineInteractionPending)
        let idleLabels = elements(window.contentView!).flatMap {
            [attribute($0, "accessibilityLabel") as? String,
             attribute($0, "accessibilityValue") as? String].compactMap { $0 }
        }
        XCTAssertTrue(idleLabels.contains { $0.contains("Scan cancelled") })
        XCTAssertEqual(mock.handleThreatInvocations, 0)
    }

    private func host<V: View>(_ view: V, size: NSSize) -> NSWindow {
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
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: size),
            styleMask: [.titled, .closable], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = NSHostingView(rootView: view)
        window.makeKeyAndOrderFront(nil)
        window.contentView?.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        window.contentView?.displayIfNeeded()
        addTeardownBlock { @MainActor in window.close() }
        return window
    }

    private func attachBitmap(of window: NSWindow, named: String = "protection-quarantine-long-identity") {
        guard let contentView = window.contentView,
              let bitmap = contentView.bitmapImageRepForCachingDisplay(in: contentView.bounds) else { return }
        contentView.displayIfNeeded()
        contentView.cacheDisplay(in: contentView.bounds, to: bitmap)
        let image = NSImage(size: bitmap.size)
        image.addRepresentation(bitmap)
        let attachment = XCTAttachment(image: image)
        attachment.name = named
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private func confirmationDialog(attachedTo window: NSWindow) -> NSWindow? {
        window.attachedSheet ?? NSApp.windows.first { candidate in
            candidate !== window && candidate.isVisible && candidate.sheetParent === window
        }
    }

    private func element(_ identifier: String, in window: NSWindow) -> NSObject? {
        elements(window.contentView!).first {
            attribute($0, "accessibilityIdentifier") as? String == identifier
        }
    }

    private func elements(_ object: NSObject, depth: Int = 0) -> [NSObject] {
        guard depth < 24 else { return [] }
        let children = attribute(object, "accessibilityChildren") as? [NSObject] ?? []
        return [object] + children.flatMap { elements($0, depth: depth + 1) }
    }

    private func attribute(_ object: NSObject, _ name: String) -> Any? {
        let selector = NSSelectorFromString(name)
        guard object.responds(to: selector) else { return nil }
        return object.perform(selector)?.takeUnretainedValue()
    }

    private func accessibilityStrings(for object: NSObject) -> [String] {
        ["accessibilityLabel", "accessibilityValue"].compactMap { attribute(object, $0) as? String }
    }

    private func dumpAccessibilityTree(of window: NSWindow) {
        let rows = elements(window.contentView!).enumerated().map { index, element in
            let role = attribute(element, "accessibilityRole") as? String ?? "-"
            let identifier = attribute(element, "accessibilityIdentifier") as? String ?? "-"
            let strings = accessibilityStrings(for: element).joined(separator: " | ")
            return "[\(index)] role=\(role) id=\(identifier) strings=\(strings)"
        }
        print("[ProtectionIdentityAX]\n\(rows.joined(separator: "\n"))")
    }

    private func accessibilityFrame(_ object: NSObject) -> CGRect {
        let selector = NSSelectorFromString("accessibilityFrame")
        typealias Getter = @convention(c) (AnyObject, Selector) -> CGRect
        return unsafeBitCast(object.method(for: selector), to: Getter.self)(object, selector)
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
    private func press(_ object: NSObject) -> Bool {
        let selector = NSSelectorFromString("accessibilityPerformPress")
        typealias Action = @convention(c) (AnyObject, Selector) -> Bool
        return unsafeBitCast(object.method(for: selector), to: Action.self)(object, selector)
    }

    private func isAccessibilityEnabled(_ object: NSObject) -> Bool {
        let selector = NSSelectorFromString("isAccessibilityEnabled")
        guard object.responds(to: selector) else { return false }
        typealias Getter = @convention(c) (AnyObject, Selector) -> Bool
        return unsafeBitCast(object.method(for: selector), to: Getter.self)(object, selector)
    }
}

private struct EmptyProtectionAccessStore: PersistentFileAccessStore {
    var grants: [FolderAccessGrant] = []
    func saveBookmark(for url: URL) throws -> FolderAccessGrant { throw FileAccessError.grantNotFound }
    func replaceBookmark(for grantID: String, with url: URL) throws -> FolderAccessGrant {
        throw FileAccessError.grantNotFound
    }
    func resolveBookmark(for grantID: String) throws -> ResolvedFolderAccess {
        throw FileAccessError.grantNotFound
    }
    func accessState(for grantID: String) -> AccessState {
        grants.first { $0.id == grantID }?.state ?? .notRequested
    }
    func listGrants() throws -> [FolderAccessGrant] { grants }
    func removeBookmark(for grantID: String) throws { throw FileAccessError.grantNotFound }
}
