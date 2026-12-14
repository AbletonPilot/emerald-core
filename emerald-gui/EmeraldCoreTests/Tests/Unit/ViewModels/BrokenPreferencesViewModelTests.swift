import AppKit
import SwiftUI
import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

private func preferenceReview(_ id: String = "review", terminal: FfiScanTerminal = .completed,
                              states: [FfiPreferenceValidation] = [.malformed, .validXml, .validBinary]) -> FfiSelectedPreferencesReview {
    .init(reviewId: id, rootLabel: "Synthetic Preferences", terminal: terminal,
          examinedEntries: UInt64(states.count), skippedEntries: 0,
          items: states.enumerated().map { index, state in
              .init(candidateId: "opaque-\(index)", safeName: "com.example.\(index).plist",
                    locationLabel: "Synthetic Preferences", logicalSize: 8, validation: state,
                    owner: .unknown, runningState: .unknown)
          }, issues: terminal == .partial ? [.permissionDenied] : [])
}

private actor PreferenceAccessDouble: SelectedPreferencesAccessService {
    let immediate: Result<FfiSelectedPreferencesReview, Error>?
    let validation: Bool
    private(set) var grants: [String] = []
    private(set) var validationRequests: [(String, String)] = []
    private var pending: [Int: CheckedContinuation<FfiSelectedPreferencesReview, Error>] = [:]
    private var observers: [(Int, CheckedContinuation<Void, Never>)] = []
    init(_ result: Result<FfiSelectedPreferencesReview, Error>? = .success(preferenceReview()), valid: Bool = true) {
        immediate = result; validation = valid
    }
    func scan(grantID: String, cancelToken: CancellationToken) async throws -> FfiSelectedPreferencesReview {
        let index = grants.count
        grants.append(grantID)
        if let immediate { return try immediate.get() }
        return try await withCheckedThrowingContinuation { continuation in
            pending[index] = continuation
            let ready = observers.filter { $0.0 <= grants.count }
            observers.removeAll { $0.0 <= grants.count }
            ready.forEach { $0.1.resume() }
        }
    }
    func waitForScans(_ count: Int) async {
        if grants.count >= count { return }
        await withCheckedContinuation { observers.append((count, $0)) }
    }
    func finish(_ index: Int, _ review: FfiSelectedPreferencesReview) {
        pending.removeValue(forKey: index)!.resume(returning: review)
    }
    func validate(grantID: String, reviewID: String) async throws -> Bool {
        validationRequests.append((grantID, reviewID)); return validation
    }
}

@MainActor
final class BrokenPreferencesViewModelTests: XCTestCase {
    func testExplicitCancelRestoresScanFocusWithoutStealingFocusOnRouteDeparture() throws {
        let source = try String(contentsOf: SourceContractResources.root.appendingPathComponent("EmeraldCore/Features/Cleanup/BrokenPreferencesView.swift"), encoding: .utf8)
        XCTAssertTrue(source.contains("if source == \"cancel\" { scanFocusRevision &+= 1 }"))
        XCTAssertTrue(source.contains(".task(id: scanFocusRevision)"))
        XCTAssertTrue(source.contains("appState.selectedSection == .brokenPreferences"))
        XCTAssertTrue(source.contains("!Task.isCancelled, viewModel.flowState == .idle"))
        XCTAssertTrue(source.contains(".focused($isScanFocused)"))
        XCTAssertTrue(source.contains(".accessibilityFocused($isScanAccessibilityFocused)"))
        XCTAssertTrue(source.contains(".onDisappear { resetReview(\"workspaceDisappeared\") }"))
    }
    func testPermissionRequiredShowsExistingFolderControlsBesideItsRecoveryInstruction() throws {
        let source = try String(contentsOf: SourceContractResources.root.appendingPathComponent("EmeraldCore/Features/Cleanup/BrokenPreferencesView.swift"), encoding: .utf8)
        XCTAssertTrue(source.contains("if viewModel.flowState == .permissionRequired {\n                                folderControls"))
    }
    #if DEBUG
    func testNativeAccessibilityFixturesAreExplicitReadOnlyAndDoNotCreateAuthority() async {
        for mode in ["empty", "denied", "failed"] {
            let model = BrokenPreferencesViewModel.makeDefault(arguments: ["app", "-uiTestPreferencesReadOnlyState", mode])
            XCTAssertEqual(model.accessibilityFixtureMode, mode)
            await model.startScan(grantID: "synthetic-only-grant")
            XCTAssertEqual(model.flowState, mode == "empty" ? .review : mode == "denied" ? .permissionRequired : .failed)
            XCTAssertTrue(model.review?.items.isEmpty ?? true)
            XCTAssertEqual(model.suspectedCount, 0)
            if mode != "empty" { XCTAssertNil(model.reviewGrantID) }
        }
        for args in [["app"], ["app", "-uiTestPreferencesReadOnlyState"],
                     ["app", "-uiTestPreferencesReadOnlyState", "unknown"],
                     ["app", "-uiTestPreferencesReadOnlyState", "empty", "-uiTestPreferencesReadOnlyState", "denied"]] {
            XCTAssertNil(BrokenPreferencesViewModel.makeDefault(arguments: args).accessibilityFixtureMode)
        }
    }
    #endif
    func testReadOnlyScanUsesExactGrantAndReportsStructureNotOwnership() async {
        let service = PreferenceAccessDouble()
        let vm = BrokenPreferencesViewModel(access: service)
        await vm.startScan(grantID: "saved-fixture-grant")
        XCTAssertEqual(vm.flowState, .review)
        XCTAssertEqual(vm.suspectedCount, 1)
        XCTAssertEqual(vm.validCount, 2)
        XCTAssertEqual(vm.reviewGrantID, "saved-fixture-grant")
        let grants = await service.grants
        XCTAssertEqual(grants, ["saved-fixture-grant"])
        XCTAssertTrue(vm.review!.items.allSatisfy { $0.owner == .unknown && $0.runningState == .unknown })
    }

    func testPartialAndUnreadableAreNotEmptySuccess() async {
        let vm = BrokenPreferencesViewModel(access: PreferenceAccessDouble(.success(preferenceReview(terminal: .partial,
            states: [.permissionDenied, .unreadable, .unsupportedFormat, .noFollowExcluded]))))
        await vm.startScan(grantID: "fixture")
        XCTAssertEqual(vm.review?.terminal, .partial)
        XCTAssertEqual(vm.review?.items.count, 4)
        XCTAssertEqual(vm.validCount, 0)
        XCTAssertEqual(vm.suspectedCount, 0)
        XCTAssertFalse(vm.review!.issues.isEmpty)
    }

    func testEmptyIsOnlyAnObservationAndCancelledIsSeparate() async {
        for terminal: FfiScanTerminal in [.completed, .partial, .cancelled] {
            let vm = BrokenPreferencesViewModel(access: PreferenceAccessDouble(.success(preferenceReview(terminal: terminal, states: []))))
            await vm.startScan(grantID: "fixture")
            XCTAssertEqual(vm.review?.terminal, terminal)
            XCTAssertEqual(vm.flowState, terminal == .cancelled ? .cancelled : .review)
            XCTAssertEqual(vm.suspectedCount, 0)
        }
    }

    func testTypedPermissionIdentityAndOtherFailuresNeverBecomeEmptyReview() async {
        struct Failure: Error {}
        for (error, state): (any Error, BrokenPreferencesViewModel.FlowState) in [
            (FileAccessError.denied, .permissionRequired), (FileAccessError.grantNotFound, .permissionRequired),
            (FileAccessError.identityChanged, .stale), (CancellationError(), .cancelled), (Failure(), .failed)
        ] {
            let vm = BrokenPreferencesViewModel(access: PreferenceAccessDouble(.failure(error)))
            await vm.startScan(grantID: "fixture")
            XCTAssertEqual(vm.flowState, state)
            XCTAssertNil(vm.review)
        }
    }

    func testLateResultAfterRevokeReplacementAppChangeCancelAndDismissIsIgnored() async {
        let invalidate: [(BrokenPreferencesViewModel) -> Void] = [
            { $0.permissionFailed() }, { $0.contextChanged() }, { $0.cancelScan() }, { $0.restartFlow() }
        ]
        for action in invalidate {
            let service = PreferenceAccessDouble(nil)
            let vm = BrokenPreferencesViewModel(access: service)
            let request = Task { await vm.startScan(grantID: "old-grant") }
            await service.waitForScans(1)
            action(vm)
            let invalidatedState = vm.flowState
            await service.finish(0, preferenceReview("late"))
            await request.value
            XCTAssertNil(vm.review)
            XCTAssertNil(vm.reviewGrantID)
            XCTAssertEqual(vm.flowState, invalidatedState)
        }
    }

    func testRescanBCannotBeOverwrittenByOldResultA() async {
        let service = PreferenceAccessDouble(nil)
        let vm = BrokenPreferencesViewModel(access: service)
        let a = Task { await vm.startScan(grantID: "grant-a") }
        await service.waitForScans(1)
        let b = Task { await vm.startScan(grantID: "grant-b") }
        await service.waitForScans(2)
        await service.finish(1, preferenceReview("new")); await b.value
        await service.finish(0, preferenceReview("old")); await a.value
        XCTAssertEqual(vm.review?.reviewId, "new")
        XCTAssertEqual(vm.reviewGrantID, "grant-b")
    }

    func testChangedBackendSnapshotClearsReviewWithoutAutomaticRescan() async {
        let service = PreferenceAccessDouble(valid: false)
        let vm = BrokenPreferencesViewModel(access: service)
        await vm.startScan(grantID: "fixture")
        await vm.validateReview()
        XCTAssertEqual(vm.flowState, .stale)
        XCTAssertNil(vm.review)
        let grants = await service.grants
        let validation = await service.validationRequests
        XCTAssertEqual(grants, ["fixture"])
        XCTAssertEqual(validation.first?.0, "fixture")
        XCTAssertEqual(validation.first?.1, "review")
    }

    func testCancelThenReenterDoesNotRestoreAnyReview() async {
        let vm = BrokenPreferencesViewModel(access: PreferenceAccessDouble())
        await vm.startScan(grantID: "fixture")
        vm.restartFlow()
        XCTAssertNil(vm.review)
        XCTAssertEqual(vm.flowState, .idle)
        await vm.startScan(grantID: "fixture")
        XCTAssertEqual(vm.flowState, .review)
    }

    func testDuplicateOpaqueIDsAreRejectedInsteadOfRenderingAmbiguousRows() async {
        var review = preferenceReview()
        review.items.append(review.items[0])
        let vm = BrokenPreferencesViewModel(access: PreferenceAccessDouble(.success(review)))
        await vm.startScan(grantID: "fixture")
        XCTAssertEqual(vm.flowState, .failed)
        XCTAssertNil(vm.review)
    }

    func testEveryValidationStateHasLocalizedReasonAndNoEligibilityClaim() {
        let states: [FfiPreferenceValidation] = [.validXml, .validBinary, .malformed, .permissionDenied,
            .unreadable, .noFollowExcluded, .notRegularFile, .sizeLimit, .structureLimit, .unsupportedFormat, .identityChanged]
        for state in states { XCTAssertFalse(validationReason(state).hasPrefix("brokenprefs.review.")) }
    }

    func testHostedReadOnlyReviewLight() async throws { try await hostedReview(.aqua) }
    func testHostedReadOnlyReviewDark() async throws { try await hostedReview(.darkAqua) }

    func testSplitViewReviewFooterFitsMinimumWindowAfterResize() async throws {
        let vm = BrokenPreferencesViewModel(access: PreferenceAccessDouble(.success(preferenceReview(
            terminal: .partial, states: [.permissionDenied, .malformed, .noFollowExcluded, .malformed,
                                        .unsupportedFormat, .validBinary, .validXml]))))
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
        state.selectProductArea(.cleanup)
        state.selectTool(.brokenPreferences)
        XCTAssertEqual(state.selectedSection, .brokenPreferences)
        let root = NavigationSplitView {
            SidebarView()
        } detail: {
            VStack(spacing: 0) {
                Text("Cleanup tools").frame(height: 52)
                Divider()
                BrokenPreferencesView(viewModel: vm)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .environment(state)
        .frame(minWidth: 1100, minHeight: 720)
        let attrs = ["AXManualAccessibility", "AXEnhancedUserInterface"].map { NSAccessibility.Attribute(rawValue: $0) }
        let previous = attrs.map { NSApp.accessibilityAttributeValue($0) }
        attrs.forEach { NSApp.accessibilitySetValue(true, forAttribute: $0) }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1100, height: 720),
                              styleMask: [.titled, .closable, .resizable, .fullSizeContentView],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentViewController = NSHostingController(rootView: root)
        window.makeKeyAndOrderFront(nil)
        defer {
            window.close()
            for (attribute, value) in zip(attrs, previous) { NSApp.accessibilitySetValue(value, forAttribute: attribute) }
        }
        await Task.yield()
        window.contentView?.layoutSubtreeIfNeeded()
        // Exercise the real idle → scan → review branch, not only an already-built Review.
        await vm.startScan(grantID: "in-memory")
        for size in [NSSize(width: 1100, height: 720), NSSize(width: 1280, height: 800), NSSize(width: 1100, height: 720)] {
            window.setContentSize(size)
            await Task.yield()
            window.contentView?.layoutSubtreeIfNeeded()
            XCTAssertEqual(vm.flowState, .review)
            XCTAssertEqual(vm.review?.items.count, 7)
            let content = try XCTUnwrap(window.contentView)
            let visible = window.convertToScreen(content.bounds)
            let elements = accessibilityElements(content)
            for id in ["preferences.scanAgain"] {
                let control = try XCTUnwrap(elements.first { attribute($0, "accessibilityIdentifier") as? String == id })
                let selector = NSSelectorFromString("accessibilityFrame")
                typealias Frame = @convention(c) (AnyObject, Selector) -> CGRect
                let frame = unsafeBitCast(control.method(for: selector), to: Frame.self)(control, selector)
                XCTAssertTrue(visible.insetBy(dx: -2, dy: -2).contains(frame), "\(id) outside split-view window: \(frame) / \(visible)")
                XCTAssertGreaterThan(frame.height, 0)
                XCTAssertLessThan(frame.minY - visible.minY, 150)
            }
        }
    }

    private func hostedReview(_ appearance: NSAppearance.Name) async throws {
        print("Preferences hosted locale: \(Bundle.main.preferredLocalizations.first ?? "unknown")")
        for result: Result<FfiSelectedPreferencesReview, Error> in [
            .success(preferenceReview(states: Array(repeating: .malformed, count: 150))),
            .success(preferenceReview(terminal: .partial, states: [.permissionDenied])),
            .success(preferenceReview(states: [])), .failure(FileAccessError.denied)
        ] {
            let vm = BrokenPreferencesViewModel(access: PreferenceAccessDouble(result))
            await vm.startScan(grantID: "in-memory")
            let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [])
            let attrs = ["AXManualAccessibility", "AXEnhancedUserInterface"].map { NSAccessibility.Attribute(rawValue: $0) }
            let previous = attrs.map { NSApp.accessibilityAttributeValue($0) }
            attrs.forEach { NSApp.accessibilitySetValue(true, forAttribute: $0) }
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 800, height: 660),
                                  styleMask: [.titled, .closable], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.appearance = NSAppearance(named: appearance)
            window.contentView = NSHostingView(rootView: BrokenPreferencesView(viewModel: vm).environment(state))
            window.makeKeyAndOrderFront(nil)
            defer {
                window.close()
                for (attribute, value) in zip(attrs, previous) { NSApp.accessibilitySetValue(value, forAttribute: attribute) }
            }
            await Task.yield()
            window.contentView?.layoutSubtreeIfNeeded()
            switch result {
            case .success(let expected):
                XCTAssertEqual(vm.review?.items.count, expected.items.count)
                XCTAssertEqual(vm.review?.terminal, expected.terminal)
            case .failure:
                XCTAssertEqual(vm.flowState, .permissionRequired)
                XCTAssertNil(vm.review)
            }
            let elements = accessibilityElements(try XCTUnwrap(window.contentView))
            let ids = elements.compactMap { attribute($0, "accessibilityIdentifier") as? String }
            // One shared result bar: "Scan Again ▾" is the way to scan again or go back.
            XCTAssertTrue(ids.contains("preferences.scanAgain"))
            XCTAssertTrue(ids.contains("preferences.review.status"))
            let buttons = elements.filter { attribute($0, "accessibilityRole") as? String == "AXButton" }
            for button in buttons {
                let label = attribute(button, "accessibilityLabel") as? String ?? ""
                XCTAssertFalse(["Move to Trash", "Delete", "Remove Permanently"].contains(label))
            }
            let visible = window.convertToScreen(try XCTUnwrap(window.contentView).bounds)
            // The read-only result bar has one control: "Scan Again ▾".
            let control = try XCTUnwrap(elements.first {
                attribute($0, "accessibilityIdentifier") as? String == "preferences.scanAgain"
            })
            let selector = NSSelectorFromString("accessibilityFrame")
            XCTAssertTrue(control.responds(to: selector))
            typealias Frame = @convention(c) (AnyObject, Selector) -> CGRect
            let frame = unsafeBitCast(control.method(for: selector), to: Frame.self)(control, selector)
            XCTAssertTrue(visible.insetBy(dx: -2, dy: -2).contains(frame))
            XCTAssertGreaterThan(frame.height, 0)
            XCTAssertLessThan(frame.minY - visible.minY, 150, "Actions stay in the fixed bottom area")
        }
    }

    private func attribute(_ object: NSObject, _ name: String) -> Any? {
        let selector = NSSelectorFromString(name)
        return object.responds(to: selector) ? object.perform(selector)?.takeUnretainedValue() : nil
    }
    private func accessibilityElements(_ object: NSObject, depth: Int = 0) -> [NSObject] {
        guard depth < 35 else { return [] }
        return [object] + ((attribute(object, "accessibilityChildren") as? [NSObject]) ?? []).flatMap {
            accessibilityElements($0, depth: depth + 1)
        }
    }
}
