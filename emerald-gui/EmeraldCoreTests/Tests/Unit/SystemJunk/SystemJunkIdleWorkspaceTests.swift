import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

@MainActor
final class SystemJunkIdleWorkspaceTests: XCTestCase {
    func testProductionIdleStartsCollapsedWithOneVisibleTitledAction() async throws {
        let service = IdleSystemJunkService()
        let state = AppState(folderAccessStore: IdleLibraryStore(state: .granted))
        let window = host(SystemJunkView(viewModel: SystemJunkViewModel(selectedSystemJunk: service))
            .environment(state))
        defer { window.close() }
        try await Task.sleep(for: .milliseconds(150))
        let labels = labels(window)
        XCTAssertFalse(labels.contains("What this scan checks"), "Scope details must begin folded")
        XCTAssertFalse(labels.contains("Before you continue"), "Safety details must begin folded")
        XCTAssertTrue(labels.contains("Details"), "A visible Details control must expose the folded information")
        XCTAssertEqual(buttons(window, titled: "Scan").count, 1)
        XCTAssertTrue(labels.contains("Scanning does not change files."))
        XCTAssertEqual(service.scanGrantIDs, [])
    }

    func testDetailsTogglesRealInformationWithoutScanningOrOpeningPicker() async throws {
        let service = IdleSystemJunkService()
        let picker = IdleFolderPicker()
        let state = AppState(folderAccessStore: IdleLibraryStore(state: .notRequested), folderPicker: picker)
        let window = host(SystemJunkView(viewModel: SystemJunkViewModel(selectedSystemJunk: service)).environment(state))
        defer { window.close() }
        try await settle()
        try press("Details", in: window)
        try await settle()
        XCTAssertTrue(labels(window).contains("What this scan checks"))
        XCTAssertTrue(labels(window).contains("Before you continue"))
        XCTAssertTrue(labels(window).contains("From scan to cleanup"))
        XCTAssertTrue(labels(window).contains { $0.contains("Trash") })
        XCTAssertFalse(labels(window).contains { $0.contains("Permanent removal") })
        try press("Details", in: window)
        try await settle()
        XCTAssertFalse(labels(window).contains("What this scan checks"))
        XCTAssertFalse(labels(window).contains("Before you continue"))
        XCTAssertNil(element("systemJunk.idle.details", in: window))
        XCTAssertEqual(picker.selectionCount, 0)
        XCTAssertEqual(service.scanGrantIDs, [])
    }

    func testScanRoutesOnceUsingTheGrantedLibraryAndLeavesIdle() async throws {
        let service = IdleSystemJunkService()
        let picker = IdleFolderPicker()
        let state = AppState(folderAccessStore: IdleLibraryStore(state: .granted), folderPicker: picker)
        let window = host(SystemJunkView(viewModel: SystemJunkViewModel(selectedSystemJunk: service)).environment(state))
        defer { window.close() }
        try await settle()
        try press("Scan", in: window)
        try await settle()
        XCTAssertEqual(service.scanGrantIDs, ["idle-library"])
        XCTAssertEqual(picker.selectionCount, 0)
        XCTAssertNil(element("systemJunk.idle.workspace", in: window))
    }

    func testChoosingLibraryDisablesBusyPickerAndDoesNotAutomaticallyScan() async throws {
        let service = IdleSystemJunkService()
        let picker = IdleFolderPicker()
        let state = AppState(folderAccessStore: IdleLibraryStore(state: .notRequested), folderPicker: picker,
            selectionResourceAccess: IdleSelectionScope())
        let window = host(SystemJunkView(viewModel: SystemJunkViewModel(selectedSystemJunk: service)).environment(state))
        defer { picker.finish(.cancelled); window.close() }
        try await settle()
        try press("Choose Library", in: window)
        try await settle()
        XCTAssertTrue(state.isFolderPickerPresented)
        let button = try XCTUnwrap(buttons(window, titled: "Choose Library").first)
        XCTAssertFalse(boolean(button, "isAccessibilityEnabled"))
        XCTAssertEqual(picker.selectionCount, 1)
        XCTAssertEqual(service.scanGrantIDs, [])
        picker.finish(.selected(IdleLibraryStore.userLibrary))
        try await settle()
        XCTAssertFalse(state.isFolderPickerPresented)
        XCTAssertEqual(buttons(window, titled: "Scan").count, 1)
        XCTAssertEqual(service.scanGrantIDs, [], "Choosing access must leave a separate explicit Scan action")
    }

    func testAccessGuidanceAndSafetyRemainVisibleAtMinimumContentSizes() async throws {
        let cases: [(AccessState, String)] = [
            (.granted, "Library access granted. Only Caches and Logs will be reviewed."),
            (.notRequested, "Choose your Library folder to start a scoped review."),
            (.denied, "Library access was denied. Choose the folder again to continue."),
            // An expired bookmark cannot be resolved, so nothing proves it is the user's Library.
            (.staleBookmark, "Choose your Library folder to start a scoped review."),
            (.unavailable, "Library access is unavailable. Check folder permissions and try again.")
        ]
        // Smaller than the complete app windows: leave room for sidebar and top navigation.
        for size in [NSSize(width: 800, height: 620), NSSize(width: 980, height: 700)] {
            for (access, guidance) in cases {
                let service = IdleSystemJunkService()
                let state = AppState(folderAccessStore: IdleLibraryStore(state: access))
                let window = host(SystemJunkView(viewModel: SystemJunkViewModel(selectedSystemJunk: service))
                    .environment(state), size: size)
                defer { window.close() }
                try await settle()
                XCTAssertTrue(labels(window).contains { $0.contains(guidance) }, "Missing \(access) guidance")
                XCTAssertTrue(labels(window).contains("Scanning does not change files."))
                let action = access == .granted ? "Scan" : "Choose Library"
                XCTAssertEqual(buttons(window, titled: action).count, 1)
                try assertVisible("scan.primary", in: window, centered: true)
                try assertVisible("systemJunk.idle.access", in: window)
                try assertVisible("systemJunk.idle.scanOnly", in: window)
                try assertVisible("systemJunk.idle.detailsToggle", in: window)
                XCTAssertEqual(service.scanGrantIDs, [])
            }
        }
    }

    func testChoosingAFolderMerelyNamedLibraryIsRejected() async throws {
        let service = IdleSystemJunkService()
        let picker = IdleFolderPicker()
        let state = AppState(folderAccessStore: IdleLibraryStore(state: .notRequested), folderPicker: picker,
            selectionResourceAccess: IdleSelectionScope())
        let window = host(SystemJunkView(viewModel: SystemJunkViewModel(selectedSystemJunk: service)).environment(state))
        defer { window.close() }
        try await settle()
        try press("Choose Library", in: window)
        try await settle()
        picker.finish(.selected(URL(fileURLWithPath: "/Volumes/Backup/Library", isDirectory: true)))
        try await settle()
        XCTAssertEqual(state.feedback?.message, String(format: String(localized: "systemJunk.access.invalidLibrary"),
            "/Volumes/Backup/Library", AppState.homeLibraryURL.path))
        XCTAssertTrue(state.folderAccessGrants.isEmpty, "The rejected new grant must be removed")
        XCTAssertEqual(buttons(window, titled: "Choose Library").count, 1)
        XCTAssertEqual(service.scanGrantIDs, [])
    }

    func testLongLocalizedCopyKeepsPrimaryAndGuidanceInBounds() async throws {
        let live = SystemJunkViewModel(selectedSystemJunk: IdleSystemJunkService()).preflightConfiguration(accessState: .unavailable)
        let longAccess = WorkspacePreflightItem(id: "libraryAccess", icon: "folder",
            title: "Bibliothekszugriff", detail: String(repeating: live.scopeItems.last!.detail + " ", count: 3))
        let configuration = WorkspacePreflightConfiguration(accessibilityPrefix: live.accessibilityPrefix,
            icon: live.icon, title: "Systemdaten überprüfen", subtitle: live.subtitle, scopeTitle: live.scopeTitle,
            scopeItems: Array(live.scopeItems.dropLast()) + [longAccess], safetyTitle: live.safetyTitle,
            safetyItems: live.safetyItems, workflowTitle: live.workflowTitle, workflowSteps: live.workflowSteps,
            statusTitle: live.statusTitle, statusDetail: live.statusDetail)
        let window = host(SystemJunkIdleWorkspace(configuration: configuration,
            primaryActionTitle: "Bibliotheksordner auswählen", isPrimaryActionDisabled: false,
            onPrimaryAction: { XCTFail("Layout must not invoke an action") }))
        defer { window.close() }
        try await settle()
        XCTAssertEqual(buttons(window, titled: "Bibliotheksordner auswählen").count, 1)
        try assertVisible("scan.primary", in: window, centered: true)
        try assertVisible("systemJunk.idle.access", in: window)
        try assertVisible("systemJunk.idle.scanOnly", in: window)
        try assertVisible("systemJunk.idle.detailsToggle", in: window)
    }

    func testSharedPreflightFallbackStillShowsContextAndRoutesItsAction() async throws {
        var actions = 0
        let configuration = SystemJunkViewModel(selectedSystemJunk: IdleSystemJunkService()).preflightConfiguration
        let window = host(ScanCleanFlowView<String, Text>(title: "Fallback", icon: "folder",
            preflightConfiguration: configuration, idlePrimaryActionTitle: "Choose Library",
            onIdlePrimaryAction: { actions += 1 },
            onScan: { XCTFail("Permission action must not scan"); return "" },
            onClean: { _ in fatalError("Cleanup must never be submitted") }, extractPaths: { _ in [] },
            resultsContent: { result, _ in Text(result) }))
        defer { window.close() }
        try await settle()
        // Scope and safety are folded under Details in the shared preflight too.
        XCTAssertFalse(labels(window).contains("What this scan checks"))
        try press("Details", in: window)
        try await settle()
        XCTAssertTrue(labels(window).contains("What this scan checks"))
        XCTAssertTrue(labels(window).contains("Before you continue"))
        try press("Choose Library", in: window)
        try await settle()
        XCTAssertEqual(actions, 1)
    }

    private func settle() async throws { try await Task.sleep(for: .milliseconds(150)) }

    private func element(_ identifier: String, in window: NSWindow) -> NSObject? {
        elements(window.contentView!).first { attribute($0, "accessibilityIdentifier") as? String == identifier }
    }

    private func boolean(_ object: NSObject, _ name: String) -> Bool {
        let selector = NSSelectorFromString(name)
        guard object.responds(to: selector) else { XCTFail("Missing \(name)"); return false }
        typealias Getter = @convention(c) (AnyObject, Selector) -> Bool
        return unsafeBitCast(object.method(for: selector), to: Getter.self)(object, selector)
    }

    private func press(_ title: String, in window: NSWindow) throws {
        let button = try XCTUnwrap(buttons(window, titled: title).first, "Missing action \(title): \(labels(window))")
        XCTAssertTrue(boolean(button, "accessibilityPerformPress"))
    }

    private func assertVisible(_ identifier: String, in window: NSWindow, centered: Bool = false) throws {
        let object = try XCTUnwrap(element(identifier, in: window), "Missing \(identifier)")
        let selector = NSSelectorFromString("accessibilityFrame")
        typealias Getter = @convention(c) (AnyObject, Selector) -> CGRect
        let frame = unsafeBitCast(object.method(for: selector), to: Getter.self)(object, selector)
        let visible = window.convertToScreen(window.contentView!.bounds)
        XCTAssertGreaterThan(frame.width, 0, identifier)
        XCTAssertGreaterThan(frame.height, 0, identifier)
        XCTAssertTrue(visible.insetBy(dx: -1, dy: -1).contains(frame), "\(identifier) \(frame) exceeds \(visible)")
        if centered {
            XCTAssertEqual(frame.midX, visible.midX, accuracy: 2)
            XCTAssertGreaterThan(frame.height, 32)
            XCTAssertGreaterThan(frame.width, 200)
            XCTAssertGreaterThan(frame.minY, visible.minY + 100, "Primary action must not be a bottom footer")
        }
    }

    private func host<V: View>(_ view: V, size: NSSize = NSSize(width: 800, height: 620)) -> NSWindow {
        let attributes = ["AXManualAccessibility", "AXEnhancedUserInterface"].map { NSAccessibility.Attribute(rawValue: $0) }
        let previous = attributes.map { NSApp.accessibilityAttributeValue($0) }
        for attribute in attributes { NSApp.accessibilitySetValue(true, forAttribute: attribute) }
        addTeardownBlock { @MainActor in
            for (attribute, value) in zip(attributes, previous) { NSApp.accessibilitySetValue(value, forAttribute: attribute) }
        }
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
            styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view)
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

    private func labels(_ window: NSWindow) -> [String] {
        elements(window.contentView!).flatMap {
            [attribute($0, "accessibilityLabel") as? String, attribute($0, "accessibilityValue") as? String].compactMap { $0 }
        }
    }

    private func buttons(_ window: NSWindow, titled title: String) -> [NSObject] {
        elements(window.contentView!).filter {
            attribute($0, "accessibilityRole") as? String == "AXButton"
                && attribute($0, "accessibilityLabel") as? String == title
        }
    }
}

private final class IdleLibraryStore: PersistentFileAccessStore, @unchecked Sendable {
    /// Never touched on disk; System Junk only accepts the user's real Library location.
    static let userLibrary = FileManager.userHomeDirectory.appendingPathComponent("Library", isDirectory: true)
    private let lock = NSLock()
    private var state: AccessState
    private var url = IdleLibraryStore.userLibrary
    init(state: AccessState) { self.state = state }
    func listGrants() throws -> [FolderAccessGrant] {
        lock.withLock { state == .notRequested ? [] : [FolderAccessGrant(id: "idle-library", displayName: "Library", state: state)] }
    }
    func accessState(for grantID: String) -> AccessState { lock.withLock { state } }
    func saveBookmark(for url: URL) throws -> FolderAccessGrant {
        lock.withLock { state = .granted; self.url = url }
        return FolderAccessGrant(id: "idle-library", displayName: url.lastPathComponent, state: .granted)
    }
    func replaceBookmark(for grantID: String, with url: URL) throws -> FolderAccessGrant { throw FileAccessError.unavailable }
    func resolveBookmark(for grantID: String) throws -> ResolvedFolderAccess {
        try lock.withLock {
            guard state == .granted else { throw FileAccessError.unavailable }
            let grant = FolderAccessGrant(id: grantID, displayName: url.lastPathComponent, state: state)
            return ResolvedFolderAccess(grant: grant, url: url, wasRenewed: false)
        }
    }
    func removeBookmark(for grantID: String) throws { lock.withLock { state = .notRequested } }
}

@MainActor
private final class IdleFolderPicker: FolderSelectionProviding {
    private(set) var selectionCount = 0
    private var continuation: CheckedContinuation<FolderSelectionOutcome, Never>?
    func selectFolder() async -> FolderSelectionOutcome {
        selectionCount += 1
        return await withCheckedContinuation { continuation = $0 }
    }
    func finish(_ result: FolderSelectionOutcome) {
        continuation?.resume(returning: result)
        continuation = nil
    }
}

private struct IdleSelectionScope: SecurityScopedResourceAccessing {
    func startAccessing(_ url: URL) -> Bool { true }
    func stopAccessing(_ url: URL) {}
}

private final class IdleSystemJunkService: SelectedSystemJunkAccessService, @unchecked Sendable {
    private let lock = NSLock()
    private var recordedGrantIDs: [String] = []
    var scanGrantIDs: [String] { lock.withLock { recordedGrantIDs } }
    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        FfiDeletionPolicy(defaultMode: .trash, allowedModes: [.trash],
            requiresExplicitSelection: true, requiresDestructiveConfirmation: true)
    }
    func scan(grantID: String, callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkReview {
        lock.withLock { recordedGrantIDs.append(grantID) }
        return FfiSystemJunkReview(items: [], totalSize: 0,
            coverage: FfiStorageCoverage(terminal: .completed, issueReasons: [], reviewedEntries: 0,
                unavailableEntries: 0, skippedEntries: 0), cleanupAvailable: false)
    }
    func cleanup(grantID: String, candidateIDs: [String], options: FfiCleanupOptions, feature: FfiFeature) async throws -> FfiCleanupResult {
        XCTFail("Idle interaction must never execute cleanup")
        throw FileAccessError.denied
    }
    func cleanupWithProgress(grantID: String, candidateIDs: [String], trashCandidateIDs: [String],
        callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        XCTFail("Idle interaction must never execute cleanup")
        throw FileAccessError.denied
    }
}
