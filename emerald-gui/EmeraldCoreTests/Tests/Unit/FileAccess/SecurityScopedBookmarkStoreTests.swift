import Foundation
import EmeraldRustFFI
import SwiftUI
import XCTest
@testable import EmeraldCore

@MainActor
final class AppStoreLegacyReadBoundaryTests: XCTestCase {
    func testLegacyScanReturnsTypedPermissionDenialThroughLiveBridge() async {
        do {
            _ = try await EmeraldBridge.shared.scanJunk(fullScan: true)
            XCTFail("Implicit scan must not succeed")
        } catch EmeraldError.PermissionDenied {
            // Actual App Store UniFFI/Rust guard; no filesystem scan is started.
        } catch {
            XCTFail("Expected typed permission denial, got \(type(of: error))")
        }
    }

    func testCloudDiscoveryIsUnavailableRatherThanEmptySuccess() async {
        do {
            _ = try await EmeraldBridge.shared.detectCloudProviders()
            XCTFail("Unavailable discovery must not return an empty success")
        } catch FileAccessError.unavailable {
        } catch {
            XCTFail("Expected unavailable, got \(type(of: error))")
        }
    }
}

private let fakeSelectedRootAuthorityID = String(repeating: "ab", count: 24)

#if DEBUG
final class SimilarImagesLaunchPersistenceTests: XCTestCase {
    private let key = "uiTest.realSimilarImages.securityScopedBookmarks.v1"
    private let integration = "-uiTestRealSimilarImagesIntegration"
    private let preserve = "-uiTestPreserveRealSimilarImagesGrant"
    private let savedRegistry = Data("opaque-test-registry".utf8)

    private func withDefaults(_ body: (UserDefaults) throws -> Void) rethrows {
        let suite = IsolatedDefaults.suiteName("SimilarImagesLaunchPersistenceTests")
        let defaults = UserDefaults(suiteName: suite)!
        let productionKey = "appStore.securityScopedFolderBookmarks.v1"
        let otherTestKey = "uiTest.realSystemJunk.securityScopedBookmarks.v1"
        defaults.set(Data([1, 2, 3]), forKey: productionKey)
        defaults.set(Data([4, 5, 6]), forKey: otherTestKey)
        defer {
            XCTAssertEqual(defaults.data(forKey: productionKey), Data([1, 2, 3]))
            XCTAssertEqual(defaults.data(forKey: otherTestKey), Data([4, 5, 6]))
            IsolatedDefaults.remove(suite)
        }
        try body(defaults)
    }

    func testInitialIntegrationLaunchClearsOnlyItsRegistry() {
        withDefaults { defaults in
            defaults.set(savedRegistry, forKey: key)
            SimilarImagesRealIntegrationEnvironment.prepareForLaunch(
                defaults: defaults, arguments: [integration, "YES"]
            )
            XCTAssertNil(defaults.data(forKey: key))
        }
    }

    func testExplicitRelaunchPreservesExactExistingRegistry() {
        withDefaults { defaults in
            defaults.set(savedRegistry, forKey: key)
            SimilarImagesRealIntegrationEnvironment.prepareForLaunch(
                defaults: defaults, arguments: [integration, "YES", preserve, "YES"]
            )
            XCTAssertEqual(defaults.data(forKey: key), savedRegistry)
        }
    }

    func testPreservingAbsentRegistryDoesNotInventAccess() {
        withDefaults { defaults in
            SimilarImagesRealIntegrationEnvironment.prepareForLaunch(
                defaults: defaults, arguments: [integration, "YES", preserve, "YES"]
            )
            XCTAssertNil(defaults.data(forKey: key))
        }
    }

    func testNoIntegrationModeNeverChangesRegistry() {
        withDefaults { defaults in
            for arguments in [[], [preserve, "YES"]] {
                defaults.set(savedRegistry, forKey: key)
                SimilarImagesRealIntegrationEnvironment.prepareForLaunch(
                    defaults: defaults, arguments: arguments
                )
                XCTAssertEqual(defaults.data(forKey: key), savedRegistry)
            }
        }
    }

    func testConstructingAnotherServiceStoreDoesNotResetRegistry() {
        withDefaults { defaults in
            defaults.set(savedRegistry, forKey: key)
            _ = SimilarImagesRealIntegrationEnvironment.makeBookmarkStore(defaults: defaults)
            _ = SimilarImagesRealIntegrationEnvironment.makeBookmarkStore(defaults: defaults)
            XCTAssertEqual(defaults.data(forKey: key), savedRegistry)
        }
    }
}
#endif

@MainActor
final class FolderAccessRevocationIsolationTests: XCTestCase {
    func testRevokingTwoGrantsLeavesEveryOtherGrantIncludingUnresolvableOnes() async throws {
        let codec = SelectiveBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: MemoryBookmarkRegistryPersistence(), codec: codec)
        let unavailableURLs = (0..<3).map { URL(fileURLWithPath: "/old/\($0)/Library", isDirectory: true) }
        let unavailable = try unavailableURLs.map { try store.saveBookmark(for: $0) }
        unavailableURLs.forEach(codec.makeUnresolvable)
        let kept = try (0..<5).map { try store.saveBookmark(for: URL(fileURLWithPath: "/kept/\($0)", isDirectory: true)) }
        let mistaken = try (0..<2).map { _ in try store.saveBookmark(for: URL(fileURLWithPath: "/Library", isDirectory: true)) }
        let appState = AppState(folderAccessStore: store)
        XCTAssertEqual(appState.folderAccessGrants.filter { $0.state == .unavailable }.map(\.id), unavailable.map(\.id))

        for grant in mistaken {
            await appState.revokeFolderAccess(grantID: grant.id)
        }

        XCTAssertEqual(appState.folderAccessGrants.map(\.id), (unavailable + kept).map(\.id))
        XCTAssertEqual(appState.folderAccessGrants.filter { $0.state == .unavailable }.count, 3)
    }

    /// Mirrors the Stage 17 incident through the real Settings rows: accessibility presses
    /// on two revoke buttons while sibling rows share names, folders and unavailable states.
    func testSettingsRevokePressesLeaveUnrelatedRowsStoredAndDisplayedUnchanged() async throws {
        let codec = SelectiveBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: MemoryBookmarkRegistryPersistence(), codec: codec)
        let olderLibrary = URL(fileURLWithPath: "/older/Library", isDirectory: true)
        let olderContent = URL(fileURLWithPath: "/older/Content", isDirectory: true)
        let older = try [olderLibrary, olderLibrary, olderContent].map { try store.saveBookmark(for: $0) }
        [olderLibrary, olderContent].forEach(codec.makeUnresolvable)
        let kept = try [
            "/fixtures/related", "/fixtures/mutation", "/fixtures/mutation", "/fixtures/u4/Library", "/fixtures/u4/Content",
        ].map { try store.saveBookmark(for: URL(fileURLWithPath: $0, isDirectory: true)) }
        let mistaken = try (0..<2).map { _ in try store.saveBookmark(for: URL(fileURLWithPath: "/Library", isDirectory: true)) }
        let appState = AppState(folderAccessStore: store)
        let untouched = older + kept
        func labels() -> [String] {
            untouched.map { grant in
                appState.folderAccessGrants.first { $0.id == grant.id }.map(appState.folderAccessLabel(for:)) ?? "missing"
            }
        }
        let labelsBefore = labels()
        let window = hostSettings(appState)
        defer { window.close() }
        try await Task.sleep(for: .milliseconds(300))
        for grant in mistaken {
            let button = try XCTUnwrap(accessibilityElements(window.contentView!).first {
                accessibilityString($0, "accessibilityIdentifier") == "settings.permissions.revoke.\(grant.id)"
            }, "Missing revoke button for a mistaken grant")
            _ = button.perform(NSSelectorFromString("accessibilityPerformPress"))
            try await Task.sleep(for: .milliseconds(300))
        }

        XCTAssertEqual(try store.listGrants().map(\.id), untouched.map(\.id), "persisted registry")
        XCTAssertEqual(appState.folderAccessGrants.map(\.id), untouched.map(\.id), "displayed grants")
        XCTAssertEqual(appState.folderAccessGrants.filter { $0.state == .unavailable }.map(\.id), older.map(\.id))
        XCTAssertEqual(labels(), labelsBefore)
        let shownIDs = accessibilityElements(window.contentView!).compactMap {
            accessibilityString($0, "accessibilityIdentifier")?.split(separator: ".").last.map(String.init)
        }.filter { id in untouched.contains { $0.id == id } || mistaken.contains { $0.id == id } }
        XCTAssertEqual(shownIDs, untouched.map(\.id), "revoke buttons shown after the presses")
    }

    private func hostSettings(_ appState: AppState) -> NSWindow {
        let attributes = ["AXManualAccessibility", "AXEnhancedUserInterface"].map { NSAccessibility.Attribute(rawValue: $0) }
        let previous = attributes.map { NSApp.accessibilityAttributeValue($0) }
        for attribute in attributes { NSApp.accessibilitySetValue(true, forAttribute: attribute) }
        addTeardownBlock { @MainActor in
            for (attribute, value) in zip(attributes, previous) { NSApp.accessibilitySetValue(value, forAttribute: attribute) }
        }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 560, height: 520),
            styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: PermissionsSettingsTab(appState: appState).environment(appState))
        window.makeKeyAndOrderFront(nil)
        window.contentView?.layoutSubtreeIfNeeded()
        return window
    }

    private func accessibilityString(_ object: NSObject, _ name: String) -> String? {
        let selector = NSSelectorFromString(name)
        guard object.responds(to: selector) else { return nil }
        return object.perform(selector)?.takeUnretainedValue() as? String
    }

    private func accessibilityElements(_ object: NSObject, depth: Int = 0) -> [NSObject] {
        guard depth < 30 else { return [] }
        let selector = NSSelectorFromString("accessibilityChildren")
        let children = object.responds(to: selector)
            ? object.perform(selector)?.takeUnretainedValue() as? [NSObject] ?? [] : []
        return [object] + children.flatMap { accessibilityElements($0, depth: depth + 1) }
    }
}

/// Tests never reach the user's saved folders, and the registry keeps its id-keyed contract
/// under twin bookmark data, failed resolves, renewal races, late picker results and relaunch.
@MainActor
final class BookmarkStoreIsolationTests: XCTestCase {
    private struct IsolationMissing: Error { let key: String }

    private static let userRecordKeys = [
        "appStore.securityScopedFolderBookmarks.v1",
        FoundationTrashAccessService.storageKey,
    ]

    /// Throws before anything is written when this process could reach the user's records.
    private func requireIsolation() throws {
        for key in Self.userRecordKeys where !TestProcessIsolation.keepsInMemory(.standard, key: key) {
            throw IsolationMissing(key: key)
        }
    }

    /// Test suites live in this process's temporary folder: nothing lands in the app's
    /// Library/Preferences, and removing the suite removes its file.
    func testTestDefaultsSuitesStayInTheTemporaryFolderAndLeaveNoFile() throws {
        let name = IsolatedDefaults.suiteName("IsolatedDefaultsProbe")
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defaults.set("probe", forKey: "probe")
        XCTAssertTrue(defaults.synchronize())
        let preferences = FileManager.default.urls(for: .libraryDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Preferences", isDirectory: true)
        let leaked = try FileManager.default.contentsOfDirectory(atPath: preferences.path)
            .filter { $0.hasPrefix("IsolatedDefaultsProbe") }
        XCTAssertEqual(leaked, [], "A test suite must not be written to the app's Preferences")
        XCTAssertTrue(FileManager.default.fileExists(atPath: name + ".plist"))
        XCTAssertEqual(UserDefaults(suiteName: name)?.string(forKey: "probe"), "probe", "Still a persistent suite")
        IsolatedDefaults.remove(name)
        XCTAssertFalse(FileManager.default.fileExists(atPath: name + ".plist"))
    }

    /// A test process answers Cancel instead of opening the real folder panel, which shows the
    /// user's folders and records where it was; only real-picker integration tests open it.
    func testThisTestProcessNeverOpensTheRealFolderPanel() throws {
        XCTAssertTrue(TestProcessIsolation.blocksRealFolderPanel)
        XCTAssertTrue(TestProcessIsolation.allowsRealFolderPanel(arguments: ["-uiTestRealStorageIntegration", "YES"]))
        XCTAssertTrue(TestProcessIsolation.allowsRealFolderPanel(arguments: ["-uiVerifyU3RelatedFixture"]))
        XCTAssertFalse(TestProcessIsolation.allowsRealFolderPanel(arguments: ["-uiTestFixtureFolders", "-uiTestSystemJunkFixture", "YES"]))
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Core/FileAccess/OpenPanelFolderPicker.swift"), encoding: .utf8)
        let guardRange = try XCTUnwrap(source.range(of: "TestProcessIsolation.blocksRealFolderPanel"))
        let panelRange = try XCTUnwrap(source.range(of: "NSOpenPanel()"))
        XCTAssertLessThan(guardRange.lowerBound, panelRange.lowerBound, "The guard runs before any panel exists")
    }

    /// A real-picker test puts AppKit's panel keys back exactly; other keys are left alone.
    func testOpenPanelStateIsPutBackAndOtherKeysAreLeftAlone() throws {
        let name = IsolatedDefaults.suiteName("PanelStateRestore")
        defer { IsolatedDefaults.remove(name) }
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defaults.set(Data([1, 2, 3]), forKey: "NSOSPLastRootDirectory")
        defaults.set("{10, 20}", forKey: "NSNavPanelExpandedSizeForOpenMode")
        defaults.set(1, forKey: "unrelated")
        let snapshot = TestProcessIsolation.panelStateSnapshot(in: defaults, domain: name)
        XCTAssertEqual(snapshot.count, 2)

        defaults.set(Data([9]), forKey: "NSOSPLastRootDirectory")
        defaults.set("{1, 1}", forKey: "NSNavLastRootDirectoryForOpenMode")
        defaults.set(2, forKey: "unrelated")
        TestProcessIsolation.restorePanelState(snapshot, in: defaults, domain: name)

        XCTAssertEqual(defaults.data(forKey: "NSOSPLastRootDirectory"), Data([1, 2, 3]))
        XCTAssertEqual(defaults.string(forKey: "NSNavPanelExpandedSizeForOpenMode"), "{10, 20}")
        XCTAssertNil(defaults.object(forKey: "NSNavLastRootDirectoryForOpenMode"), "A key the panel added is removed")
        XCTAssertEqual(defaults.integer(forKey: "unrelated"), 2, "Only panel keys are put back")
    }

    /// Windows of a test process save no frame, and split views no divider positions, into the
    /// user's preferences; the Settings tab is kept in the scene's (test) app storage.
    func testTestProcessWindowsKeepTheirStateOutOfThePreferences() throws {
        for window in NSApp.windows where window.isVisible && window.contentView != nil {
            XCTAssertTrue(window.frameAutosaveName.isEmpty, "\(window.title) still autosaves its frame")
            var views = [window.contentView].compactMap { $0 }
            while let view = views.popLast() {
                if let split = view as? NSSplitView { XCTAssertNil(split.autosaveName, "split view in \(window.title)") }
                views += view.subviews
            }
        }
        let app = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/App/EmeraldCoreApp.swift"), encoding: .utf8)
        XCTAssertTrue(app.contains("TestProcessIsolation.stopWindowStateAutosave(in: window)"))
        let delegate = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/App/AppDelegate.swift"), encoding: .utf8)
        XCTAssertTrue(delegate.contains("NSWindow.didBecomeKeyNotification"))
        let settings = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Features/Settings/SettingsView.swift"), encoding: .utf8)
        XCTAssertTrue(settings.contains("TabView(selection: $selectedTab)"),
                      "Without a selection SwiftUI keeps the tab index in the user's preferences")
    }

    func testOnlyTheAppsOwnRecordsInStandardDefaultsAreKeptInMemory() throws {
        try requireIsolation()
        let suite = try XCTUnwrap(UserDefaults(suiteName: IsolatedDefaults.suiteName("BookmarkStoreIsolationTests")))
        XCTAssertFalse(TestProcessIsolation.keepsInMemory(suite, key: Self.userRecordKeys[0]))
        XCTAssertFalse(TestProcessIsolation.keepsInMemory(.standard, key: "uiTest.realSystemJunk.securityScopedBookmarks.v1"))
    }

    func testWindowPreferencesTestsClickGoToATestOnlyStore() throws {
        try requireIsolation()
        XCTAssertTrue(TestProcessIsolation.appStorage(isTestProcess: false) === UserDefaults.standard)
        XCTAssertFalse(TestProcessIsolation.appStorage(isTestProcess: true) === UserDefaults.standard)
        XCTAssertFalse(TestProcessIsolation.appStorage === UserDefaults.standard,
                       "a test process must not write the user's window preferences")
    }

    func testTheEngineKeepsTestCleanupHistoryAndExclusionsOutOfTheAppsData() throws {
        try requireIsolation()
        // Rust's data folder holds Cleanup History, the activity log and the exclusion list.
        let dataDir = try XCTUnwrap(ProcessInfo.processInfo.environment["EMERALD_DATA_DIR"])
        XCTAssertTrue(dataDir.hasPrefix(FileManager.default.temporaryDirectory.path), dataDir)
    }

    func testOnlyTestLaunchesAreIsolatedSoANormalDebugLaunchKeepsTheRealStore() {
        let app = "/Applications/Emerald Core.app/Contents/MacOS/Emerald Core"
        XCTAssertFalse(TestProcessIsolation.detectsTestProcess(environment: [:], arguments: [app]))
        XCTAssertFalse(TestProcessIsolation.detectsTestProcess(environment: [:], arguments: [app, "-hasCompletedOnboarding", "YES"]))
        XCTAssertTrue(TestProcessIsolation.detectsTestProcess(
            environment: [:], arguments: [app, "-uiTestIsolatedUserRecords", "-hasCompletedOnboarding", "YES"]))
        XCTAssertTrue(TestProcessIsolation.detectsTestProcess(environment: ["XCInjectBundleInto": "unused"], arguments: [app]))
    }

    /// Checked inside the test store only, and without calling the write: if the write ever went back
    /// to `UserDefaults.standard`, running it would change the user's preference. Direct writes are
    /// caught statically by `testNoProductionCodeWritesTheUsersDefaultsDirectly`.
    func testTheAppearanceComesFromTheTestStore() throws {
        try requireIsolation()
        let store = TestProcessIsolation.appStorage
        defer { store.removeObject(forKey: "appearanceMode") }
        for mode in [AppearanceMode.light, .dark] {
            store.set(mode.rawValue, forKey: "appearanceMode")
            XCTAssertEqual(AppState().appearanceMode, mode)
        }
    }

    /// Writes to the user's defaults go through `TestProcessIsolation`, which a test process
    /// redirects; a direct `UserDefaults.standard` write would land in the user's preferences.
    func testNoProductionCodeWritesTheUsersDefaultsDirectly() throws {
        let sources = SourceContractResources.root.appendingPathComponent("EmeraldCore")
        let files = try XCTUnwrap(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
            .compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" }
        XCTAssertGreaterThan(files.count, 100)
        for file in files {
            let text = try String(contentsOf: file, encoding: .utf8)
            for call in ["UserDefaults.standard.set(", "UserDefaults.standard.removeObject("] {
                XCTAssertFalse(text.contains(call), "\(file.lastPathComponent) writes the user's defaults: \(call)")
            }
        }
    }

    func testTheSettingsWindowKeepsTestClicksInTheTestStore() throws {
        let app = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/App/EmeraldCoreApp.swift"), encoding: .utf8)
        let settingsScene = try XCTUnwrap(app.range(of: "Settings {"))
        let sceneBody = app[settingsScene.upperBound...].prefix(400)
        XCTAssertTrue(sceneBody.contains(".defaultAppStorage(TestProcessIsolation.appStorage)"),
                      "Settings toggles in a test process must not change the user's preferences")
    }

    func testDefaultStoresStartEmptyAndNeverShareGrants() throws {
        try requireIsolation()
        XCTAssertTrue(AppState().folderAccessGrants.isEmpty, "the default AppState must not see real saved folders")
        let first = SecurityScopedBookmarkStore(codec: FakeBookmarkCodec())
        XCTAssertEqual(try first.listGrants(), [])
        let grant = try first.saveBookmark(for: URL(fileURLWithPath: "/synthetic/Library", isDirectory: true))
        XCTAssertEqual(try first.listGrants().map(\.id), [grant.id])
        XCTAssertEqual(try SecurityScopedBookmarkStore(codec: FakeBookmarkCodec()).listGrants(), [])
    }

    func testDefaultTrashGrantStaysInsideItsOwnStore() throws {
        try requireIsolation()
        let trash = UserDefaultsBookmarkRegistryPersistence(storageKey: FoundationTrashAccessService.storageKey)
        XCTAssertNil(try trash.loadRegistryData())
        try trash.saveRegistryData(Data("synthetic".utf8))
        XCTAssertEqual(try trash.loadRegistryData(), Data("synthetic".utf8))
        XCTAssertNil(try UserDefaultsBookmarkRegistryPersistence(storageKey: FoundationTrashAccessService.storageKey)
            .loadRegistryData())
    }

    /// The 2026-10-26 sequence: Reselect on one of two twin grants (identical bookmark bytes),
    /// then revoking the other unavailable grants and the two mistaken `/Library` copies.
    func testTwinBookmarkDataReselectAndRevokesTouchOnlyTheChosenIDs() async throws {
        let codec = SelectiveBookmarkCodec()
        let persistence = MemoryBookmarkRegistryPersistence()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let olderLibrary = URL(fileURLWithPath: "/older/Library", isDirectory: true)
        let olderContent = URL(fileURLWithPath: "/older/Content", isDirectory: true)
        let reselected = try store.saveBookmark(for: olderLibrary).id
        let twin = try addTwin(of: reselected, in: persistence)
        let content = try store.saveBookmark(for: olderContent).id
        [olderLibrary, olderContent].forEach(codec.makeUnresolvable)
        let kept = try ["/fixtures/related", "/fixtures/mutation", "/fixtures/mutation", "/fixtures/u4/Library"]
            .map { try store.saveBookmark(for: URL(fileURLWithPath: $0, isDirectory: true)).id }
        let library = URL(fileURLWithPath: "/Library", isDirectory: true)
        let mistaken = try (0..<2).map { _ in try store.saveBookmark(for: library).id }
        let original = try storedBookmarks(persistence)
        XCTAssertEqual(original[reselected], original[twin], "twins share bookmark bytes")
        let appState = AppState(
            folderAccessStore: store,
            folderPicker: FixedFolderPicker(url: library),
            selectionResourceAccess: FakeScopedResourceAccess()
        )
        XCTAssertEqual(appState.folderAccessGrants.filter { $0.state == .unavailable }.map(\.id), [reselected, twin, content])

        guard case .granted = await appState.requestFolderAccess(replacingGrantID: reselected) else {
            return XCTFail("Reselect must replace the chosen grant")
        }
        var stored = try storedBookmarks(persistence)
        XCTAssertNotEqual(stored[reselected], original[reselected])
        XCTAssertEqual(stored.filter { $0.key != reselected }, original.filter { $0.key != reselected })
        XCTAssertEqual(appState.folderAccessGrants.first { $0.id == twin }?.state, .unavailable, "the twin keeps its bytes")

        for id in [twin, content] + mistaken {
            await appState.revokeFolderAccess(grantID: id)
        }
        stored = try storedBookmarks(persistence)
        XCTAssertEqual(try store.listGrants().map(\.id), [reselected] + kept)
        XCTAssertEqual(stored.filter { kept.contains($0.key) }, original.filter { kept.contains($0.key) })
        XCTAssertEqual(appState.folderAccessGrants.map(\.state), Array(repeating: .granted, count: 5))
    }

    func testFailedResolveWritesNothingAndRenewalRewritesOnlyItsOwnEntry() throws {
        let codec = FakeBookmarkCodec()
        let persistence = MemoryBookmarkRegistryPersistence()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let gone = try store.saveBookmark(for: URL(fileURLWithPath: "/e/gone", isDirectory: true)).id
        let staleURL = URL(fileURLWithPath: "/e/stale", isDirectory: true)
        let stale = try store.saveBookmark(for: staleURL).id
        let kept = try store.saveBookmark(for: URL(fileURLWithPath: "/e/kept", isDirectory: true)).id
        try replaceBookmarkData(of: gone, with: Data("foreign".utf8), in: persistence)
        let before = try XCTUnwrap(persistence.loadRegistryData())

        XCTAssertEqual(store.accessState(for: gone), .unavailable)
        XCTAssertEqual(try persistence.loadRegistryData(), before, "a failed resolve must not write")

        codec.markStale(try XCTUnwrap(codec.latestBookmarkData(for: staleURL)))
        XCTAssertEqual(try store.listGrants().map(\.state), [.unavailable, .granted, .granted])
        let original = try storedBookmarks(before)
        let renewed = try storedBookmarks(persistence)
        XCTAssertEqual(try store.listGrants().map(\.id), [gone, stale, kept])
        XCTAssertNotEqual(renewed[stale], original[stale])
        XCTAssertEqual(renewed.filter { $0.key != stale }, original.filter { $0.key != stale })
    }

    /// Views and services each build their own store over the one registry. A stale renewal
    /// in one must not undo another store's revoke or drop the grant it saved meanwhile.
    func testStaleRenewalKeepsAnotherStoresConcurrentRevokeAndSave() throws {
        let codec = InterleavingBookmarkCodec()
        let persistence = MemoryBookmarkRegistryPersistence()
        let renewing = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let other = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let staleURL = URL(fileURLWithPath: "/race/stale", isDirectory: true)
        let stale = try renewing.saveBookmark(for: staleURL).id
        let revoked = try renewing.saveBookmark(for: URL(fileURLWithPath: "/race/revoked", isDirectory: true)).id
        codec.base.markStale(try XCTUnwrap(codec.base.latestBookmarkData(for: staleURL)))
        let race = RaceOutcome()
        let otherFinished = DispatchSemaphore(value: 0)
        codec.beforeNextResolve {
            DispatchQueue.global().async {
                try? other.removeBookmark(for: revoked)
                race.addedID = try? other.saveBookmark(for: URL(fileURLWithPath: "/race/added", isDirectory: true)).id
                otherFinished.signal()
            }
            // Let the other store finish inside this renewal's read-modify-write if it can.
            race.otherFinishedInside = otherFinished.wait(timeout: .now() + 0.5) == .success
        }

        XCTAssertTrue(try renewing.resolveBookmark(for: stale).wasRenewed)
        if !race.otherFinishedInside { otherFinished.wait() }

        let ids = try renewing.listGrants().map(\.id)
        let added = try XCTUnwrap(race.addedID)
        XCTAssertFalse(ids.contains(revoked), "a renewal must not resurrect a revoked grant")
        XCTAssertEqual(ids, [stale, added], "a renewal must not drop a grant saved meanwhile")
    }

    /// A picker result that arrives after its grant was revoked must not bring the grant back.
    func testLateReselectResultAfterRevokeDoesNotResurrectTheGrant() async throws {
        let store = SecurityScopedBookmarkStore(persistence: MemoryBookmarkRegistryPersistence(), codec: FakeBookmarkCodec())
        let target = try store.saveBookmark(for: URL(fileURLWithPath: "/late/target", isDirectory: true)).id
        let other = try store.saveBookmark(for: URL(fileURLWithPath: "/late/other", isDirectory: true)).id
        let picker = GatedFolderPicker()
        let appState = AppState(folderAccessStore: store, folderPicker: picker, selectionResourceAccess: FakeScopedResourceAccess())
        let reselect = Task { await appState.requestFolderAccess(replacingGrantID: target) }
        for _ in 0..<1_000 where !picker.isWaiting { await Task.yield() }
        XCTAssertTrue(picker.isWaiting)

        await appState.revokeFolderAccess(grantID: target)
        picker.finish(.selected(URL(fileURLWithPath: "/late/new", isDirectory: true)))

        guard case .failed = await reselect.value else { return XCTFail("a late result must fail closed") }
        XCTAssertEqual(try store.listGrants().map(\.id), [other])
        XCTAssertEqual(appState.folderAccessGrants.map(\.id), [other])
    }

    func testANewAppStateOverTheSameRegistryRestoresTheSameGrants() async throws {
        let codec = SelectiveBookmarkCodec()
        let persistence = MemoryBookmarkRegistryPersistence()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let gone = URL(fileURLWithPath: "/relaunch/gone/Library", isDirectory: true)
        let ids = try [gone, URL(fileURLWithPath: "/relaunch/a/Library", isDirectory: true),
                       URL(fileURLWithPath: "/relaunch/b", isDirectory: true),
                       URL(fileURLWithPath: "/relaunch/b", isDirectory: true)]
            .map { try store.saveBookmark(for: $0).id }
        codec.makeUnresolvable(gone)
        let first = AppState(folderAccessStore: store)
        await first.revokeFolderAccess(grantID: ids[2])

        let second = AppState(folderAccessStore: SecurityScopedBookmarkStore(persistence: persistence, codec: codec))
        XCTAssertEqual(second.folderAccessGrants, first.folderAccessGrants)
        XCTAssertEqual(second.folderAccessGrants.map(\.id), [ids[0], ids[1], ids[3]])
        XCTAssertEqual(second.folderAccessGrants.map(second.folderAccessLabel(for:)),
                       first.folderAccessGrants.map(first.folderAccessLabel(for:)))
    }

    func testUnreadableRegistryFailsClosedAndRevokeWritesNothing() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        persistence.seed(Data("not a registry".utf8))
        let appState = AppState(folderAccessStore: SecurityScopedBookmarkStore(persistence: persistence, codec: FakeBookmarkCodec()))
        XCTAssertEqual(appState.folderAccessState, .unavailable)
        XCTAssertTrue(appState.folderAccessGrants.isEmpty)

        await appState.revokeFolderAccess(grantID: UUID().uuidString.lowercased())

        XCTAssertEqual(try persistence.loadRegistryData(), Data("not a registry".utf8))
        XCTAssertEqual(appState.folderAccessState, .unavailable)
    }

    // MARK: - Registry helpers (synthetic data only)

    private func registryJSON(_ data: Data) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    private func storedBookmarks(_ data: Data) throws -> [String: String] {
        let grants = try XCTUnwrap(registryJSON(data)["grants"] as? [[String: Any]])
        return Dictionary(uniqueKeysWithValues: grants.compactMap { grant in
            (grant["id"] as? String).map { ($0, grant["bookmarkData"] as? String ?? "") }
        })
    }

    private func storedBookmarks(_ persistence: MemoryBookmarkRegistryPersistence) throws -> [String: String] {
        try storedBookmarks(XCTUnwrap(persistence.loadRegistryData()))
    }

    private func editGrants(in persistence: MemoryBookmarkRegistryPersistence,
                            _ edit: (inout [[String: Any]]) throws -> Void) throws {
        var registry = try registryJSON(XCTUnwrap(persistence.loadRegistryData()))
        var grants = try XCTUnwrap(registry["grants"] as? [[String: Any]])
        try edit(&grants)
        registry["grants"] = grants
        persistence.seed(try JSONSerialization.data(withJSONObject: registry, options: [.sortedKeys]))
    }

    private func addTwin(of id: String, in persistence: MemoryBookmarkRegistryPersistence) throws -> String {
        let twinID = UUID().uuidString.lowercased()
        try editGrants(in: persistence) { grants in
            var twin = try XCTUnwrap(grants.first { $0["id"] as? String == id })
            twin["id"] = twinID
            grants.append(twin)
        }
        return twinID
    }

    private func replaceBookmarkData(of id: String, with data: Data,
                                     in persistence: MemoryBookmarkRegistryPersistence) throws {
        try editGrants(in: persistence) { grants in
            let index = try XCTUnwrap(grants.firstIndex { $0["id"] as? String == id })
            grants[index]["bookmarkData"] = data.base64EncodedString()
        }
    }
}

/// A second app instance shares the registry: one process's load-modify-save must not
/// interleave with another's. Cross-process runs live in the Stage 18 follow-up harness.
final class BookmarkRegistryCoordinationTests: XCTestCase {
    private func makeSuite() throws -> UserDefaults {
        let name = IsolatedDefaults.suiteName("BookmarkRegistryCoordinationTests")
        let suite = try XCTUnwrap(UserDefaults(suiteName: name))
        addTeardownBlock { IsolatedDefaults.remove(name) }
        return suite
    }

    private func makeDirectory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url
    }

    func testCoordinatedSectionsOnOneRegistryNeverOverlap() throws {
        let suite = try makeSuite()
        let locks = try makeDirectory()
        let first = UserDefaultsBookmarkRegistryPersistence(defaults: suite, storageKey: "registry", lockDirectory: locks)
        let second = UserDefaultsBookmarkRegistryPersistence(defaults: suite, storageKey: "registry", lockDirectory: locks)
        let events = EventRecorder()
        let entered = DispatchSemaphore(value: 0)
        DispatchQueue.global().async {
            try? first.coordinated {
                events.append("first-in")
                entered.signal()
                usleep(300_000)
                events.append("first-out")
            }
        }
        entered.wait()

        try second.coordinated { events.append("second-in") }

        XCTAssertEqual(events.values, ["first-in", "first-out", "second-in"])
    }

    func testIsolatedTestRegistryTakesNoFileLock() throws {
        let locks = try makeDirectory()
        let isolated = UserDefaultsBookmarkRegistryPersistence(lockDirectory: locks)
        XCTAssertTrue(try isolated.coordinated { true })
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: locks.path), [])
        XCTAssertTrue(TestProcessIsolation.registryLockDirectory.path
            .hasPrefix(FileManager.default.temporaryDirectory.path), "test lock files stay out of Application Support")
    }

    func testUnusableLockFailsClosedAndWritesNothing() throws {
        let suite = try makeSuite()
        let notADirectory = try makeDirectory().appendingPathComponent("file")
        try Data().write(to: notADirectory)
        let store = SecurityScopedBookmarkStore(
            persistence: UserDefaultsBookmarkRegistryPersistence(defaults: suite, storageKey: "registry", lockDirectory: notADirectory),
            codec: FakeBookmarkCodec()
        )

        XCTAssertThrowsError(try store.saveBookmark(for: URL(fileURLWithPath: "/synthetic/a", isDirectory: true))) {
            XCTAssertEqual($0 as? FileAccessError, .persistenceFailure)
        }
        XCTAssertThrowsError(try store.listGrants())
        XCTAssertNil(suite.data(forKey: "registry"))
    }
}

private struct FixedFolderPicker: FolderSelectionProviding {
    let url: URL

    func selectFolder() async -> FolderSelectionOutcome { .selected(url) }
}

@MainActor
private final class GatedFolderPicker: FolderSelectionProviding {
    private var continuation: CheckedContinuation<FolderSelectionOutcome, Never>?

    var isWaiting: Bool { continuation != nil }

    func selectFolder() async -> FolderSelectionOutcome {
        await withCheckedContinuation { continuation = $0 }
    }

    func finish(_ outcome: FolderSelectionOutcome) {
        continuation?.resume(returning: outcome)
        continuation = nil
    }
}

private final class RaceOutcome: @unchecked Sendable {
    var addedID: String?
    var otherFinishedInside = false
}

/// Runs a hook once inside the next resolve, i.e. inside the store's read-modify-write.
private final class InterleavingBookmarkCodec: SecurityScopedBookmarkCoding, @unchecked Sendable {
    let base = FakeBookmarkCodec()
    private let lock = NSLock()
    private var hook: (() -> Void)?

    func beforeNextResolve(_ hook: @escaping () -> Void) {
        lock.withLock { self.hook = hook }
    }

    func createBookmark(for url: URL) throws -> Data {
        try base.createBookmark(for: url)
    }

    func resolveBookmark(_ data: Data) throws -> BookmarkResolution {
        let pending = lock.withLock {
            defer { hook = nil }
            return hook
        }
        pending?()
        return try base.resolveBookmark(data)
    }
}

private final class SelectiveBookmarkCodec: SecurityScopedBookmarkCoding, @unchecked Sendable {
    private let lock = NSLock()
    private var urlsByData: [Data: URL] = [:]
    private var unresolvable: Set<URL> = []

    func makeUnresolvable(_ url: URL) {
        _ = lock.withLock { unresolvable.insert(url) }
    }

    func createBookmark(for url: URL) throws -> Data {
        lock.withLock {
            let data = Data(UUID().uuidString.utf8)
            urlsByData[data] = url
            return data
        }
    }

    func resolveBookmark(_ data: Data) throws -> BookmarkResolution {
        try lock.withLock {
            guard let url = urlsByData[data], !unresolvable.contains(url) else {
                throw FileAccessError.unavailable
            }
            return BookmarkResolution(url: url, isStale: false)
        }
    }
}

private final class MemoryBookmarkRegistryPersistence: BookmarkRegistryPersisting, @unchecked Sendable {
    private let lock = NSLock()
    private var storedData: Data?

    func loadRegistryData() throws -> Data? {
        lock.withLock { storedData }
    }

    func saveRegistryData(_ data: Data?) throws {
        lock.withLock { storedData = data }
    }

    func seed(_ data: Data) {
        lock.withLock { storedData = data }
    }
}

private final class FakeBookmarkCodec: SecurityScopedBookmarkCoding, @unchecked Sendable {
    private let lock = NSLock()
    private var urlsByData: [Data: URL] = [:]
    private var redirectedURLsByData: [Data: URL] = [:]
    private var staleData: Set<Data> = []
    private var createFailure = false
    private var sequence: UInt64 = 0

    func createBookmark(for url: URL) throws -> Data {
        try lock.withLock {
            if createFailure {
                throw FileAccessError.unavailable
            }
            sequence += 1
            let data = Data("bookmark-\(sequence)".utf8)
            urlsByData[data] = url
            return data
        }
    }

    func resolveBookmark(_ data: Data) throws -> BookmarkResolution {
        try lock.withLock {
            guard let original = urlsByData[data] else {
                throw FileAccessError.unavailable
            }
            return BookmarkResolution(
                url: redirectedURLsByData[data] ?? original,
                isStale: staleData.contains(data)
            )
        }
    }

    func redirectBookmark(_ data: Data, to url: URL) {
        lock.withLock { redirectedURLsByData[data] = url }
    }

    func markStale(_ data: Data) {
        _ = lock.withLock { staleData.insert(data) }
    }

    func failBookmarkCreation() {
        lock.withLock { createFailure = true }
    }

    func latestBookmarkData(for url: URL) -> Data? {
        lock.withLock {
            urlsByData
                .filter { $0.value == url }
                .map(\.key)
                .max { String(decoding: $0, as: UTF8.self) < String(decoding: $1, as: UTF8.self) }
        }
    }
}

private final class FakeScopedResourceAccess: SecurityScopedResourceAccessing, @unchecked Sendable {
    private let lock = NSLock()
    private var shouldStart = true
    private var storedStartCount = 0
    private var storedStopCount = 0

    var startCount: Int { lock.withLock { storedStartCount } }
    var stopCount: Int { lock.withLock { storedStopCount } }

    func startAccessing(_ url: URL) -> Bool {
        lock.withLock {
            storedStartCount += 1
            return shouldStart
        }
    }

    func stopAccessing(_ url: URL) {
        lock.withLock { storedStopCount += 1 }
    }

    func rejectStarts() {
        lock.withLock { shouldStart = false }
    }
}

private final class OrderedAccessRecorder: SecurityScopedResourceAccessing, @unchecked Sendable {
    private let events: EventRecorder

    init(events: EventRecorder) {
        self.events = events
    }

    func startAccessing(_ url: URL) -> Bool {
        events.append("start")
        return true
    }

    func stopAccessing(_ url: URL) {
        events.append("stop")
    }
}

private final class EventRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: [String] = []

    var values: [String] { lock.withLock { stored } }

    func append(_ event: String) {
        lock.withLock { stored.append(event) }
    }
}

private final class FakeSelectedRootRegistrar: SelectedRootAuthorityRegistering, @unchecked Sendable {
    private let events: EventRecorder
    private let registrationError: (any Error)?
    private let isReadOnly: Bool

    init(
        events: EventRecorder,
        registrationError: (any Error)? = nil,
        isReadOnly: Bool = false
    ) {
        self.events = events
        self.registrationError = registrationError
        self.isReadOnly = isReadOnly
    }

    func registerSelectedRoot(scopedURL: URL) async throws -> SelectedRootAuthorityGrant {
        events.append("register")
        if let registrationError { throw registrationError }
        return SelectedRootAuthorityGrant(
            authorityID: fakeSelectedRootAuthorityID,
            safeLabel: scopedURL.lastPathComponent,
            isReadOnly: isReadOnly
        )
    }

    func revokeSelectedRoot(authorityID: String) {
        XCTAssertEqual(authorityID, fakeSelectedRootAuthorityID)
        events.append("revoke")
    }
}

private struct PreferencesAccessEngine: PreferencesTaskService {
    let fail: Bool
    func scanBrokenPreferencesSelectedRoot(authorityID: String, cancelToken: CancellationToken) async throws -> FfiSelectedPreferencesReview {
        XCTAssertEqual(authorityID, fakeSelectedRootAuthorityID)
        if fail { throw FileAccessError.unavailable }
        return .init(reviewId: "opaque-review", rootLabel: "Selected Folder", terminal: .completed,
                     examinedEntries: 0, skippedEntries: 0, items: [], issues: [])
    }
    func validateBrokenPreferencesReview(authorityID: String, reviewID: String) async throws -> Bool {
        XCTAssertEqual(authorityID, fakeSelectedRootAuthorityID)
        XCTAssertEqual(reviewID, "opaque-review")
        return true
    }
}

private final class DevJunkAccessEngine: DevJunkTaskService, @unchecked Sendable {
    let events: EventRecorder
    init(events: EventRecorder) { self.events = events }
    func scanDevJunkSelectedRoot(authorityId: String, externalCategory: String?, callback: FfiProgressCallback,
                                cancelToken: CancellationToken) async throws -> FfiSelectedDevJunkReview {
        XCTAssertEqual(authorityId, fakeSelectedRootAuthorityID)
        XCTAssertEqual(externalCategory, "npm-cache")
        events.append("scan")
        return FfiSelectedDevJunkReview(reviewId: "review", items: [], totalSize: 0,
            coverage: FfiStorageCoverage(terminal: .completed, issueReasons: [], reviewedEntries: 0,
                unavailableEntries: 0, skippedEntries: 0), cleanupAvailable: true)
    }
    func cleanupDevJunkSelectedRoot(authorityId: String, reviewId: String, candidateIds: [String],
                                   trashCandidateIds: [String], callback: FfiProgressCallback,
                                   cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        XCTAssertEqual(authorityId, fakeSelectedRootAuthorityID)
        XCTAssertEqual(reviewId, "review")
        XCTAssertEqual(candidateIds, ["opaque"])
        events.append("cleanup")
        throw FileAccessError.identityChanged
    }
    func reviewDevProjectArtifactsSelectedRoot(authorityId: String, artifactPaths: [String], callback: FfiProgressCallback,
                                               cancelToken: CancellationToken) async throws -> FfiDevProjectReview {
        XCTAssertEqual(authorityId, fakeSelectedRootAuthorityID)
        XCTAssertEqual(artifactPaths, ["web/node_modules"])
        events.append("review")
        return FfiDevProjectReview(reviewId: "projects", entries: [], cleanupAvailable: false)
    }
}

final class SelectedDevJunkAccessServiceTests: XCTestCase {
    func testScopeRemainsActiveForScanAndCleanupAndBalancesOnThrow() async throws {
        let store = SecurityScopedBookmarkStore(persistence: MemoryBookmarkRegistryPersistence(), codec: FakeBookmarkCodec())
        let grant = try store.saveBookmark(for: URL(fileURLWithPath: "/tmp/Library"))
        let events = EventRecorder()
        let service = LiveSelectedDevJunkAccessService(store: store, resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events), engine: DevJunkAccessEngine(events: events))
        let (_, tracker) = ProgressTracker.makeStream()
        defer { tracker.finish() }
        let review = try await service.scan(grantID: grant.id, externalCategory: "npm-cache", callback: tracker, cancelToken: CancellationToken())
        XCTAssertEqual(review.reviewId, "review")
        do {
            _ = try await service.cleanup(grantID: grant.id, reviewID: "review", candidateIDs: ["opaque"],
                                          trashCandidateIDs: [], callback: tracker, cancelToken: CancellationToken())
            XCTFail("Expected identity change")
        } catch { XCTAssertEqual(error as? FileAccessError, .identityChanged) }
        XCTAssertEqual(events.values, ["start", "register", "scan", "revoke", "stop", "start", "register", "cleanup", "revoke", "stop"])
    }

    func testProjectReviewRunsInsideTheRegisteredScope() async throws {
        let store = SecurityScopedBookmarkStore(persistence: MemoryBookmarkRegistryPersistence(), codec: FakeBookmarkCodec())
        let grant = try store.saveBookmark(for: URL(fileURLWithPath: "/tmp/Projects"))
        let events = EventRecorder()
        let service = LiveSelectedDevJunkAccessService(store: store, resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events), engine: DevJunkAccessEngine(events: events))
        let (_, tracker) = ProgressTracker.makeStream()
        defer { tracker.finish() }
        let review = try await service.reviewProjects(grantID: grant.id, artifactPaths: ["web/node_modules"],
                                                      callback: tracker, cancelToken: CancellationToken())
        XCTAssertEqual(review.reviewId, "projects")
        XCTAssertEqual(events.values, ["start", "register", "review", "revoke", "stop"])
    }

    func testMissingBookmarkNeverStartsScopeOrEngine() async throws {
        let store = SecurityScopedBookmarkStore(persistence: MemoryBookmarkRegistryPersistence(), codec: FakeBookmarkCodec())
        let events = EventRecorder()
        let service = LiveSelectedDevJunkAccessService(store: store, resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events), engine: DevJunkAccessEngine(events: events))
        let (_, tracker) = ProgressTracker.makeStream()
        defer { tracker.finish() }
        do {
            _ = try await service.scan(grantID: "missing", externalCategory: nil, callback: tracker, cancelToken: CancellationToken())
            XCTFail("Missing bookmark must fail")
        } catch { XCTAssertEqual(error as? FileAccessError, .grantNotFound) }
        XCTAssertTrue(events.values.isEmpty)
    }

    func testReadOnlyAuthorityRejectsMutationAndBalancesScope() async throws {
        let store = SecurityScopedBookmarkStore(persistence: MemoryBookmarkRegistryPersistence(), codec: FakeBookmarkCodec())
        let grant = try store.saveBookmark(for: URL(fileURLWithPath: "/tmp/Library"))
        let events = EventRecorder()
        let service = LiveSelectedDevJunkAccessService(store: store, resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events, isReadOnly: true), engine: DevJunkAccessEngine(events: events))
        let (_, tracker) = ProgressTracker.makeStream()
        defer { tracker.finish() }
        do {
            _ = try await service.cleanup(grantID: grant.id, reviewID: "review", candidateIDs: ["opaque"],
                                          trashCandidateIDs: [], callback: tracker, cancelToken: CancellationToken())
            XCTFail("Read-only scope must fail")
        } catch { XCTAssertEqual(error as? FileAccessError, .readOnlyVolume) }
        XCTAssertEqual(events.values, ["start", "register", "revoke", "stop"])
    }
}

private final class SystemJunkTaskServiceSpy: SystemJunkTaskService, @unchecked Sendable {
    var cleanupGate: ScopedCleanupReceiptGate?
    func cleanupSystemJunkSelectedRoot(
        authorityId: String, candidateIds: [String], trashCandidateIds: [String], callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkCleanupResult {
        cleanupAuthorityID = authorityId
        cleanupCandidateIDs = candidateIds
        events.append("operation")
        callback.onProgress(progress: FfiProgressInfo(current: 1, total: 3, message: "moving", percentage: 33))
        if let cleanupGate { await cleanupGate.wait() }
        events.append("receipt")
        return FfiSystemJunkCleanupResult(
            summary: FfiCleanupResult(filesDeleted: 1, plannedFiles: 3, isDryRun: false,
                bytesFreed: 0, logicalBytesRemoved: 0, availableCapacityDelta: 0,
                availableCapacityMeasured: false, bytesReadyToReclaim: 8, mode: .trash,
                errors: [], durationSecs: 1),
            terminal: cancelToken.isCancelled() ? .cancelled : .completed,
            failedFiles: 0, notAttemptedFiles: 2, failureReason: nil
        )
    }

    private let events: EventRecorder
    private(set) var scanAuthorityID: String?
    private(set) var cleanupAuthorityID: String?
    private(set) var cleanupCandidateIDs: [String] = []

    init(events: EventRecorder) {
        self.events = events
    }

    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        FfiDeletionPolicy(
            defaultMode: .permanentDelete,
            allowedModes: [.permanentDelete],
            requiresExplicitSelection: false,
            requiresDestructiveConfirmation: true
        )
    }

    func scanSystemJunkSelectedRoot(
        authorityId: String,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkReview {
        scanAuthorityID = authorityId
        events.append("operation")
        return FfiSystemJunkReview(
            items: [],
            totalSize: 0,
            coverage: FfiStorageCoverage(
                terminal: .completed,
                issueReasons: [],
                reviewedEntries: 0,
                unavailableEntries: 0,
                skippedEntries: 0
            ),
            cleanupAvailable: false
        )
    }

    func cleanupSelectedStorage(
        authorityId: String,
        candidateIds: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult {
        cleanupAuthorityID = authorityId
        cleanupCandidateIDs = candidateIds
        events.append("operation")
        return FfiCleanupResult(
            filesDeleted: 0,
            plannedFiles: 0,
            isDryRun: false,
            bytesFreed: 0,
            logicalBytesRemoved: 0,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 0,
            mode: .permanentDelete,
            errors: [],
            durationSecs: 0
        )
    }
}

final class SecurityScopedBookmarkStoreTests: XCTestCase {
    func testSystemJunkProgressCleanupHoldsScopeAfterStopAndRevocationUntilReceipt() async throws {
        let store = SecurityScopedBookmarkStore(
            persistence: MemoryBookmarkRegistryPersistence(), codec: FakeBookmarkCodec()
        )
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = SystemJunkTaskServiceSpy(events: events)
        let gate = ScopedCleanupReceiptGate()
        engine.cleanupGate = gate
        let service = LiveSelectedSystemJunkAccessService(store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events), engine: engine)
        let (stream, tracker) = ProgressTracker.makeStream()
        defer { tracker.finish() }
        let token = CancellationToken()
        let task = Task {
            try await service.cleanupWithProgress(grantID: grant.id, candidateIDs: ["one", "two", "three"],
                trashCandidateIDs: [], callback: tracker, cancelToken: token)
        }
        for await _ in stream { break }
        token.cancel()
        try store.removeBookmark(for: grant.id)
        XCTAssertEqual(events.values, ["start", "register", "operation"])
        await gate.finish()
        let receipt = try await task.value
        XCTAssertEqual(receipt.terminal, .cancelled)
        XCTAssertEqual(receipt.summary.filesDeleted, 1)
        XCTAssertEqual(engine.cleanupAuthorityID, fakeSelectedRootAuthorityID)
        XCTAssertEqual(engine.cleanupCandidateIDs, ["one", "two", "three"])
        XCTAssertEqual(events.values, ["start", "register", "operation", "receipt", "revoke", "stop"])
    }

    func testSystemJunkProgressCleanupRejectsRevokedAndReadOnlyAccessBeforeEngine() async throws {
        for revoked in [true, false] {
            let store = SecurityScopedBookmarkStore(
                persistence: MemoryBookmarkRegistryPersistence(), codec: FakeBookmarkCodec()
            )
            let grant = try store.saveBookmark(for: selectedURL)
            let events = EventRecorder()
            let engine = SystemJunkTaskServiceSpy(events: events)
            let service = LiveSelectedSystemJunkAccessService(store: store,
                resourceAccess: OrderedAccessRecorder(events: events),
                registrar: FakeSelectedRootRegistrar(events: events, isReadOnly: !revoked), engine: engine)
            if revoked { try store.removeBookmark(for: grant.id) }
            let (_, tracker) = ProgressTracker.makeStream()
            defer { tracker.finish() }
            do {
                _ = try await service.cleanupWithProgress(grantID: grant.id, candidateIDs: ["one"],
                    trashCandidateIDs: [], callback: tracker, cancelToken: CancellationToken())
                XCTFail("Unavailable authority must never reach the engine")
            } catch { XCTAssertEqual(error as? FileAccessError, revoked ? .grantNotFound : .readOnlyVolume) }
            XCTAssertNil(engine.cleanupAuthorityID)
            XCTAssertEqual(events.values, revoked ? [] : ["start", "register", "revoke", "stop"])
        }
    }

    func testSelectedRootErrorsPreservePermissionUnavailableAndIdentityTruth() {
        XCTAssertEqual(
            FileAccessError.selectedRootError(EmeraldError.PermissionDenied(msg: "private")),
            .denied
        )
        XCTAssertEqual(
            FileAccessError.selectedRootError(EmeraldError.InputUnavailable(msg: "private")),
            .volumeUnavailable
        )
        XCTAssertEqual(
            FileAccessError.selectedRootError(EmeraldError.NotFound(msg: "private")),
            .volumeUnavailable
        )
        XCTAssertEqual(
            FileAccessError.selectedRootError(EmeraldError.IdentityChanged(msg: "private")),
            .identityChanged
        )
    }
    private let selectedURL = URL(fileURLWithPath: "/fixture/Selected Folder", isDirectory: true)

    func testSaveAndRestorePersistsBookmarkBytesButNoPlainPath() throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let first = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)

        let grant = try first.saveBookmark(for: selectedURL)
        let restored = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let resolution = try restored.resolveBookmark(for: grant.id)

        XCTAssertEqual(grant.displayName, "Selected Folder")
        XCTAssertEqual(grant.state, .granted)
        XCTAssertEqual(resolution.url, selectedURL)
        XCTAssertEqual(resolution.grant.state, .granted)
        let rawRegistry = try XCTUnwrap(persistence.loadRegistryData())
        XCTAssertFalse(String(decoding: rawRegistry, as: UTF8.self).contains(selectedURL.path))
    }

    func testStaleBookmarkIsRenewedAtomically() throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let firstData = try XCTUnwrap(persistence.loadRegistryData())
        let originalBookmark = try XCTUnwrap(codec.latestBookmarkData(for: selectedURL))
        codec.markStale(originalBookmark)

        let resolution = try store.resolveBookmark(for: grant.id)
        let renewedData = try XCTUnwrap(persistence.loadRegistryData())

        XCTAssertTrue(resolution.wasRenewed)
        XCTAssertEqual(resolution.grant.state, .granted)
        XCTAssertNotEqual(firstData, renewedData)
    }

    func testStaleMovedBookmarkRenewsOpaqueGrantAndRefreshesSafeLabel() throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let original = try store.saveBookmark(for: selectedURL)
        let oldData = try XCTUnwrap(codec.latestBookmarkData(for: selectedURL))
        let movedURL = URL(
            fileURLWithPath: "/fixture/Renamed Downloads",
            isDirectory: true
        )
        codec.markStale(oldData)
        codec.redirectBookmark(oldData, to: movedURL)

        let resolved = try store.resolveBookmark(for: original.id)

        XCTAssertEqual(resolved.grant.id, original.id)
        XCTAssertEqual(resolved.grant.displayName, "Renamed Downloads")
        XCTAssertFalse(resolved.grant.displayName.contains("/"))
        let renewedData = try XCTUnwrap(codec.latestBookmarkData(for: movedURL))
        XCTAssertNotEqual(renewedData, oldData)
    }

    func testStaleRenewalFailurePreservesGrantAndReportsStaleBookmark() throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        codec.markStale(try XCTUnwrap(codec.latestBookmarkData(for: selectedURL)))
        codec.failBookmarkCreation()

        XCTAssertThrowsError(try store.resolveBookmark(for: grant.id)) { error in
            XCTAssertEqual(error as? FileAccessError, .staleBookmark)
        }
        XCTAssertEqual(store.accessState(for: grant.id), .staleBookmark)
        XCTAssertEqual(try store.listGrants().map(\.id), [grant.id])
    }

    func testRemovingGrantMakesFutureResolutionUnavailable() throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)

        try store.removeBookmark(for: grant.id)

        XCTAssertEqual(store.accessState(for: grant.id), .notRequested)
        XCTAssertThrowsError(try store.resolveBookmark(for: grant.id)) { error in
            XCTAssertEqual(error as? FileAccessError, .grantNotFound)
        }
    }

    func testReplacingBookmarkPreservesOpaqueGrantIDAndUpdatesSafeLabel() throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let original = try store.saveBookmark(for: selectedURL)
        let replacementURL = URL(
            fileURLWithPath: "/fixture/Renamed Folder",
            isDirectory: true
        )

        let replacement = try store.replaceBookmark(
            for: original.id,
            with: replacementURL
        )
        let restored = try store.resolveBookmark(for: original.id)

        XCTAssertEqual(replacement.id, original.id)
        XCTAssertEqual(replacement.displayName, "Renamed Folder")
        XCTAssertEqual(restored.url, replacementURL)
        XCTAssertEqual(try store.listGrants().map(\.id), [original.id])
        let rawRegistry = try XCTUnwrap(persistence.loadRegistryData())
        XCTAssertFalse(String(decoding: rawRegistry, as: UTF8.self).contains(replacementURL.path))
    }

    func testCorruptRegistryListingFailsInsteadOfPretendingNoRequest() {
        let persistence = MemoryBookmarkRegistryPersistence()
        persistence.seed(Data("not-a-bookmark-registry".utf8))
        let store = SecurityScopedBookmarkStore(
            persistence: persistence,
            codec: FakeBookmarkCodec()
        )

        XCTAssertThrowsError(try store.listGrants()) { error in
            XCTAssertEqual(error as? FileAccessError, .persistenceFailure)
        }
    }

    func testScopedCoordinatorBalancesSuccessAndThrownFailure() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let access = FakeScopedResourceAccess()
        let coordinator = ScopedAccessCoordinator(store: store, resourceAccess: access)
        let grant = try store.saveBookmark(for: selectedURL)
        let expectedURL = selectedURL

        let value = try await coordinator.withAccess(grantID: grant.id) { url in
            XCTAssertEqual(url, expectedURL)
            return 42
        }
        XCTAssertEqual(value, 42)
        XCTAssertEqual(access.startCount, 1)
        XCTAssertEqual(access.stopCount, 1)

        await XCTAssertThrowsErrorAsync {
            let _: Void = try await coordinator.withAccess(grantID: grant.id) { _ in
                throw FileAccessError.denied
            }
        }
        XCTAssertEqual(access.startCount, 2)
        XCTAssertEqual(access.stopCount, 2)
    }

    func testStartAccessingFalseIsDeniedNotUnavailable() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let access = FakeScopedResourceAccess()
        access.rejectStarts()
        let coordinator = ScopedAccessCoordinator(store: store, resourceAccess: access)
        let grant = try store.saveBookmark(for: selectedURL)

        do {
            try await coordinator.withAccess(grantID: grant.id) { _ in () }
            XCTFail("Expected scope refusal to throw")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .denied)
        }

        XCTAssertEqual(access.startCount, 1)
        XCTAssertEqual(access.stopCount, 0)
    }

    func testMissingResolvedFolderInvokesRustZeroTimes() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let events = EventRecorder()
        let engine = MockEmeraldEngine()
        let service = LiveSelectedStorageAccessService(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events),
            engine: engine
        )

        await XCTAssertThrowsErrorAsync {
            let operation = service.analyze(
                grantID: "missing-grant",
                sourceReviewID: nil,
                nodeID: nil,
                maxDepth: 3,
                cancelToken: CancellationToken()
            )
            _ = try await operation.task.value
        }

        XCTAssertEqual(engine.analyzeDiskInvocations, 0)
        XCTAssertTrue(events.values.isEmpty)
    }

    func testScopedCoordinatorStopsAfterTaskCancellation() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let access = FakeScopedResourceAccess()
        let coordinator = ScopedAccessCoordinator(store: store, resourceAccess: access)
        let grant = try store.saveBookmark(for: selectedURL)

        let task = Task {
            try await coordinator.withAccess(grantID: grant.id) { _ in
                try await Task.sleep(for: .seconds(30))
            }
        }
        while access.startCount == 0 {
            await Task.yield()
        }
        task.cancel()

        await XCTAssertThrowsErrorAsync { try await task.value }
        XCTAssertEqual(access.startCount, 1)
        XCTAssertEqual(access.stopCount, 1)
    }

    func testRegisteredAccessOrdersScopeAuthorityOperationRevokeAndStop() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let coordinator = ScopedAccessCoordinator(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events)
        )
        let registrar = FakeSelectedRootRegistrar(events: events)

        let value = try await coordinator.withRegisteredAccess(
            grantID: grant.id,
            registrar: registrar
        ) { authority in
            XCTAssertEqual(authority.authorityID, fakeSelectedRootAuthorityID)
            XCTAssertEqual(authority.safeLabel, "Selected Folder")
            events.append("operation")
            return 42
        }

        XCTAssertEqual(value, 42)
        XCTAssertEqual(events.values, ["start", "register", "operation", "revoke", "stop"])
    }

    @MainActor
    func testPreferencesContainerFixtureUsesLiveBridgeRustFFIAndViewModelWithoutUserGrant() async throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent("emerald-preferences-\(UUID().uuidString)", isDirectory: true)
        try files.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? files.removeItem(at: root) }
        let contents: [String: Data] = [
            "xml.plist": Data("<plist version=\"1.0\"><dict><key>a</key><true/></dict></plist>".utf8),
            "binary.plist": try PropertyListSerialization.data(fromPropertyList: ["a": true], format: .binary, options: 0),
            "suspected.plist": Data("<plist><dict>".utf8)
        ]
        for (name, bytes) in contents { try bytes.write(to: root.appendingPathComponent(name)) }
        let persistence = MemoryBookmarkRegistryPersistence()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: FakeBookmarkCodec())
        let grant = try store.saveBookmark(for: root.resolvingSymlinksInPath().standardizedFileURL)
        let before = try persistence.loadRegistryData()
        let resource = FakeScopedResourceAccess()
        // Only bookmark/scope are doubles; production coordinator, registrar,
        // offload bridge, generated UniFFI, Rust scanner and VM all run here.
        let service = LiveSelectedPreferencesAccessService(store: store, resourceAccess: resource)
        let vm = BrokenPreferencesViewModel(access: service)
        await vm.startScan(grantID: grant.id)
        XCTAssertEqual(vm.flowState, .review)
        XCTAssertEqual(vm.review?.terminal, .completed)
        XCTAssertEqual(vm.review?.items.count, 3)
        XCTAssertEqual(vm.validCount, 2)
        XCTAssertEqual(vm.suspectedCount, 1)
        XCTAssertEqual(resource.startCount, 1)
        XCTAssertEqual(resource.stopCount, 1)
        await vm.validateReview()
        XCTAssertEqual(vm.flowState, .review, "Fresh authority must validate the same private Rust snapshot")
        XCTAssertEqual(resource.startCount, 2)
        XCTAssertEqual(resource.stopCount, 2)
        XCTAssertEqual(try persistence.loadRegistryData(), before)
        XCTAssertTrue(vm.review!.items.allSatisfy { !$0.safeName.contains("/") && !$0.locationLabel.contains("/") })
        for (name, bytes) in contents { XCTAssertEqual(try Data(contentsOf: root.appendingPathComponent(name)), bytes) }
        try store.removeBookmark(for: grant.id)
        await vm.validateReview()
        XCTAssertEqual(vm.flowState, .permissionRequired)
        XCTAssertNil(vm.review)
        XCTAssertEqual(resource.startCount, 2, "Revoked in-memory grant must not activate another scope")
    }

    func testPreferencesReadOnlyAdapterBalancesScopeAndPreservesGrantsIncludingErrors() async throws {
        for fail in [false, true] {
            let persistence = MemoryBookmarkRegistryPersistence()
            let store = SecurityScopedBookmarkStore(persistence: persistence, codec: FakeBookmarkCodec())
            let grant = try store.saveBookmark(for: selectedURL)
            let before = try persistence.loadRegistryData()
            let events = EventRecorder()
            let service = LiveSelectedPreferencesAccessService(store: store,
                resourceAccess: OrderedAccessRecorder(events: events),
                registrar: FakeSelectedRootRegistrar(events: events), engine: PreferencesAccessEngine(fail: fail))
            do {
                _ = try await service.scan(grantID: grant.id, cancelToken: CancellationToken())
                XCTAssertFalse(fail)
            } catch { XCTAssertTrue(fail) }
            XCTAssertEqual(events.values, ["start", "register", "revoke", "stop"])
            XCTAssertEqual(try persistence.loadRegistryData(), before)
            if !fail {
                let valid = try await service.validate(grantID: grant.id, reviewID: "opaque-review")
                XCTAssertTrue(valid)
                XCTAssertEqual(events.values.count, 8)
                try store.removeBookmark(for: grant.id)
                do {
                    _ = try await service.scan(grantID: grant.id, cancelToken: CancellationToken())
                    XCTFail("Revoked grant must not register an authority")
                } catch {}
                XCTAssertEqual(events.values.count, 8)
            }
        }
    }

    func testScreenshotsLiveAdapterUsesScopeAndCorrectFeatureWithoutChangingGrants() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: FakeBookmarkCodec())
        let grant = try store.saveBookmark(for: selectedURL)
        let before = try store.listGrants()
        let events = EventRecorder()
        let engine = MockEmeraldEngine()
        let service = LiveSelectedDownloadsAccessService(store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events), engine: engine, kind: .screenshots)
        let (_, progress) = ProgressTracker.makeStream()
        defer { progress.finish() }
        _ = try await service.scan(grantID: grant.id, oldDays: 90, callback: progress,
            cancelToken: CancellationToken())
        XCTAssertEqual(engine.scanScreenshotsAuthorityID, fakeSelectedRootAuthorityID)
        XCTAssertEqual(engine.scanDownloadsInvocations, 0, "Never substitute a Downloads or home scan")
        XCTAssertEqual(events.values, ["start", "register", "revoke", "stop"])
        _ = try await service.cleanupDownloads(grantID: grant.id, candidateIDs: ["opaque-capture"],
            options: .init(useTrash: true, secureDelete: false, force: false, dryRun: true))
        XCTAssertEqual(engine.cleanupLastFeature, .screenshotsClean)
        XCTAssertEqual(engine.cleanupLastFilePaths, ["opaque-capture"])
        XCTAssertEqual(try store.listGrants(), before)
        try store.removeBookmark(for: grant.id)
        await XCTAssertThrowsErrorAsync {
            _ = try await service.scan(grantID: grant.id, oldDays: 90, callback: progress,
                cancelToken: CancellationToken())
        }
        XCTAssertEqual(events.values.count, 8, "Revoked access never starts scope or registers authority")
    }

    func testSelectedStorageProgressBalancesScopeAndFinishesStream() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = MockEmeraldEngine()
        let service = LiveSelectedStorageAccessService(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events),
            engine: engine
        )

        engine.analyzeDiskProgressEvents = [
            FfiProgressInfo(
                current: 1,
                total: 2,
                message: "Reviewing selected folder",
                percentage: 50
            ),
        ]

        let operation = service.analyze(
            grantID: grant.id,
            sourceReviewID: nil,
            nodeID: nil,
            maxDepth: 3,
            cancelToken: CancellationToken()
        )
        let result = try await operation.task.value
        var progress = operation.stream.makeAsyncIterator()
        let firstProgress = await progress.next()
        let finishedProgress = await progress.next()

        XCTAssertEqual(result.terminal, .completed)
        XCTAssertEqual(firstProgress?.percentage, 50)
        XCTAssertNil(finishedProgress, "progress stream must finish with the operation")
        XCTAssertEqual(engine.analyzeDiskInvocations, 1)
        XCTAssertEqual(engine.analyzeDiskLastPath, fakeSelectedRootAuthorityID)
        XCTAssertEqual(engine.analyzeDiskLastMaxDepth, 3)
        XCTAssertEqual(events.values, ["start", "register", "revoke", "stop"])
    }

    func testSelectedDownloadsServicePassesOnlyOpaqueAuthorityAndBalancesEveryOperation() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = MockEmeraldEngine()
        let service = LiveSelectedDownloadsAccessService(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events),
            engine: engine
        )
        let (_, progressTracker) = ProgressTracker.makeStream()

        _ = try await service.scan(
            grantID: grant.id,
            oldDays: 90,
            callback: progressTracker,
            cancelToken: CancellationToken()
        )
        progressTracker.finish()
        _ = try await service.cleanupDownloads(
            grantID: grant.id,
            candidateIDs: [String(repeating: "a", count: 48)],
            options: FfiCleanupOptions(
                useTrash: true,
                secureDelete: false,
                force: false,
                dryRun: true
            )
        )

        XCTAssertEqual(engine.scanDownloadsLastAuthorityID, fakeSelectedRootAuthorityID)
        XCTAssertNil(engine.scanDownloadsLastGrantID)
        XCTAssertEqual(engine.scanDownloadsLastOldDays, 90)
        XCTAssertEqual(engine.cleanupLastFeature, .downloadsClean)
        XCTAssertEqual(engine.cleanupLastFilePaths, [String(repeating: "a", count: 48)])
        XCTAssertEqual(
            events.values,
            ["start", "register", "revoke", "stop", "start", "register", "revoke", "stop"]
        )
    }

    func testSelectedDuplicateServiceKeepsScopeAndOpaqueAuthorityForScan() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = MockEmeraldEngine()
        engine.findDuplicatesBeforeReturn = { events.append("operation") }
        let service = LiveSelectedDuplicateAccessService(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events),
            engine: engine
        )

        let result = try await service.scan(
            grantID: grant.id,
            minSizeBytes: 1,
            cancelToken: CancellationToken()
        )

        XCTAssertEqual(result, .empty)
        XCTAssertEqual(engine.findDuplicatesLastAuthorityID, fakeSelectedRootAuthorityID)
        XCTAssertNil(engine.findDuplicatesLastGrantID)
        XCTAssertEqual(
            events.values,
            ["start", "register", "operation", "revoke", "stop"]
        )
    }

    func testSelectedSimilarImageServicePassesOnlyOpaqueAuthorityAndBalancesScope() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = MockEmeraldEngine()
        let service = LiveSelectedSimilarImageAccessService(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events),
            engine: engine
        )

        let token = CancellationToken()
        let result = try await service.scan(
            grantID: grant.id,
            threshold: 8,
            minSizeBytes: 10_240,
            cancelToken: token
        )

        XCTAssertEqual(result, .empty)
        XCTAssertEqual(engine.scanSimilarImagesLastAuthorityID, fakeSelectedRootAuthorityID)
        XCTAssertEqual(engine.scanSimilarImagesLastThreshold, 8)
        XCTAssertEqual(engine.scanSimilarImagesLastMinSize, 10_240)
        XCTAssertTrue(engine.scanSimilarImagesLastCancelToken === token)
        XCTAssertEqual(events.values, ["start", "register", "revoke", "stop"])
    }

    func testSimilarKeeperAndCleanupPassReviewAndBalanceScopeOnSuccessAndFailure() async throws {
        let store = SecurityScopedBookmarkStore(
            persistence: MemoryBookmarkRegistryPersistence(), codec: FakeBookmarkCodec()
        )
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = MockEmeraldEngine()
        let service = LiveSelectedSimilarImageAccessService(
            store: store, resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events), engine: engine
        )
        _ = try await service.chooseKeeper(grantID: grant.id, reviewID: "review", candidateID: "photo")
        XCTAssertEqual(engine.similarKeeperRequest, [fakeSelectedRootAuthorityID, "review", "photo"])
        engine.similarKeeperResult = .failure(CancellationError())
        do {
            _ = try await service.chooseKeeper(grantID: grant.id, reviewID: "stale", candidateID: "photo")
            XCTFail("Expected failure")
        } catch {}
        let options = FfiCleanupOptions(useTrash: true, secureDelete: false, force: false, dryRun: false)
        _ = try await service.cleanup(grantID: grant.id, reviewID: "new-review", candidateIDs: ["old-keeper"], options: options)
        XCTAssertEqual(engine.similarCleanupRequest, [fakeSelectedRootAuthorityID, "new-review", "old-keeper"])
        engine.cleanupResult = .failure(CancellationError())
        do {
            _ = try await service.cleanup(grantID: grant.id, reviewID: "expired", candidateIDs: ["photo"], options: options)
            XCTFail("Expected failure")
        } catch {}
        XCTAssertEqual(events.values, Array(repeating: ["start", "register", "revoke", "stop"], count: 4).flatMap { $0 })
    }

    func testSelectedMalwareServicePassesOnlyOpaqueAuthorityAndBalancesScope() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = MockEmeraldEngine()
        let service = LiveSelectedMalwareAccessService(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events),
            engine: engine
        )

        let token = CancellationToken()
        let result = try await service.scan(
            grantID: grant.id,
            depth: .deep,
            cancelToken: token
        )

        XCTAssertEqual(result, .empty)
        XCTAssertEqual(engine.scanThreatsLastAuthorityID, fakeSelectedRootAuthorityID)
        XCTAssertEqual(engine.scanThreatsLastDepth, .deep)
        XCTAssertEqual(events.values, ["start", "register", "revoke", "stop"])
    }

    func testSelectedSystemJunkServiceBalancesScopeForScanAndCleanup() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = SystemJunkTaskServiceSpy(events: events)
        let service = LiveSelectedSystemJunkAccessService(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events),
            engine: engine
        )
        let (_, progressTracker) = ProgressTracker.makeStream()

        _ = try await service.scan(
            grantID: grant.id,
            callback: progressTracker,
            cancelToken: CancellationToken()
        )
        _ = try await service.cleanup(
            grantID: grant.id,
            candidateIDs: ["opaque-candidate"],
            options: FfiCleanupOptions(
                useTrash: false,
                secureDelete: false,
                force: false,
                dryRun: false
            ),
            feature: .systemJunkClean
        )

        XCTAssertEqual(engine.scanAuthorityID, fakeSelectedRootAuthorityID)
        XCTAssertEqual(engine.cleanupAuthorityID, fakeSelectedRootAuthorityID)
        XCTAssertEqual(engine.cleanupCandidateIDs, ["opaque-candidate"])
        XCTAssertEqual(events.values, [
            "start", "register", "operation", "revoke", "stop",
            "start", "register", "operation", "revoke", "stop",
        ])
    }

    func testSelectedSystemJunkCleanupRejectsReadOnlyAuthorityBeforeMutation() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = SystemJunkTaskServiceSpy(events: events)
        let service = LiveSelectedSystemJunkAccessService(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events, isReadOnly: true),
            engine: engine
        )

        do {
            _ = try await service.cleanup(
                grantID: grant.id,
                candidateIDs: ["opaque-candidate"],
                options: FfiCleanupOptions(
                    useTrash: false,
                    secureDelete: false,
                    force: false,
                    dryRun: false
                ),
                feature: .systemJunkClean
            )
            XCTFail("read-only selected roots must reject mutation")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .readOnlyVolume)
        }

        XCTAssertNil(engine.cleanupAuthorityID)
        XCTAssertEqual(events.values, ["start", "register", "revoke", "stop"])
    }

    func testSelectedSystemJunkCleanupAfterRevocationDoesNotAcquireScopeOrReachEngine() async throws {
        let store = SecurityScopedBookmarkStore(
            persistence: MemoryBookmarkRegistryPersistence(), codec: FakeBookmarkCodec()
        )
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = SystemJunkTaskServiceSpy(events: events)
        let service = LiveSelectedSystemJunkAccessService(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events),
            engine: engine
        )
        let (_, progress) = ProgressTracker.makeStream()
        defer { progress.finish() }
        _ = try await service.scan(grantID: grant.id, callback: progress, cancelToken: CancellationToken())
        try store.removeBookmark(for: grant.id)

        do {
            _ = try await service.cleanup(
                grantID: grant.id, candidateIDs: ["previously-scanned-candidate"],
                options: FfiCleanupOptions(useTrash: true, secureDelete: false, force: false, dryRun: false),
                feature: .systemJunkClean
            )
            XCTFail("Revoked grant must reject cleanup")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .grantNotFound)
        }

        XCTAssertNil(engine.cleanupAuthorityID)
        XCTAssertEqual(engine.cleanupCandidateIDs, [])
        XCTAssertEqual(events.values, ["start", "register", "operation", "revoke", "stop"])
    }

    func testSelectedDuplicateCleanupRejectsReadOnlyAuthorityBeforeMutation() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let engine = MockEmeraldEngine()
        let service = LiveSelectedDuplicateAccessService(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events),
            registrar: FakeSelectedRootRegistrar(events: events, isReadOnly: true),
            engine: engine
        )

        do {
            _ = try await service.cleanup(
                grantID: grant.id,
                candidateIDs: [String(repeating: "a", count: 48)],
                options: FfiCleanupOptions(
                    useTrash: true,
                    secureDelete: false,
                    force: false,
                    dryRun: false
                )
            )
            XCTFail("read-only selected roots must reject mutation")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .readOnlyVolume)
        }

        XCTAssertEqual(engine.cleanupDuplicatesInvocations, 0)
        XCTAssertEqual(events.values, ["start", "register", "revoke", "stop"])
    }

    func testRegisteredAccessRevokesAndStopsAfterThrowAndCancellation() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)

        let thrownEvents = EventRecorder()
        let thrownCoordinator = ScopedAccessCoordinator(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: thrownEvents)
        )
        await XCTAssertThrowsErrorAsync {
            try await thrownCoordinator.withRegisteredAccess(
                grantID: grant.id,
                registrar: FakeSelectedRootRegistrar(events: thrownEvents)
            ) { _ in
                thrownEvents.append("operation")
                throw FileAccessError.denied
            }
        }
        XCTAssertEqual(
            thrownEvents.values,
            ["start", "register", "operation", "revoke", "stop"]
        )

        let cancelledEvents = EventRecorder()
        let cancelledCoordinator = ScopedAccessCoordinator(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: cancelledEvents)
        )
        let task = Task {
            try await cancelledCoordinator.withRegisteredAccess(
                grantID: grant.id,
                registrar: FakeSelectedRootRegistrar(events: cancelledEvents)
            ) { _ in
                cancelledEvents.append("operation")
                try await Task.sleep(for: .seconds(30))
            }
        }
        while !cancelledEvents.values.contains("operation") { await Task.yield() }
        task.cancel()
        await XCTAssertThrowsErrorAsync { try await task.value }
        XCTAssertEqual(
            cancelledEvents.values,
            ["start", "register", "operation", "revoke", "stop"]
        )
    }

    func testRegistrationFailureStopsScopeWithoutFabricatingRevoke() async throws {
        let persistence = MemoryBookmarkRegistryPersistence()
        let codec = FakeBookmarkCodec()
        let store = SecurityScopedBookmarkStore(persistence: persistence, codec: codec)
        let grant = try store.saveBookmark(for: selectedURL)
        let events = EventRecorder()
        let coordinator = ScopedAccessCoordinator(
            store: store,
            resourceAccess: OrderedAccessRecorder(events: events)
        )

        await XCTAssertThrowsErrorAsync {
            try await coordinator.withRegisteredAccess(
                grantID: grant.id,
                registrar: FakeSelectedRootRegistrar(
                    events: events,
                    registrationError: FileAccessError.unavailable
                )
            ) { _ in
                XCTFail("operation must not start")
            }
        }

        XCTAssertEqual(events.values, ["start", "register", "stop"])
    }
}

private actor ScopedCleanupReceiptGate {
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

private func XCTAssertThrowsErrorAsync<T>(
    _ expression: () async throws -> T,
    file: StaticString = #filePath,
    line: UInt = #line
) async {
    do {
        _ = try await expression()
        XCTFail("Expected async expression to throw", file: file, line: line)
    } catch {}
}
