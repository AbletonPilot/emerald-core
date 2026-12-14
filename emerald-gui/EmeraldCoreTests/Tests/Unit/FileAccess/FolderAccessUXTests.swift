import Foundation
import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

private final class FakeFolderAccessStore: PersistentFileAccessStore, @unchecked Sendable {
    private let lock = NSLock()
    private var grants: [FolderAccessGrant]
    private var resolvedURLs: [String: URL]
    private let listFailure: Bool
    private(set) var savedURLs: [URL] = []
    private(set) var removedIDs: [String] = []
    private(set) var replacements: [(grantID: String, url: URL)] = []

    init(
        grants: [FolderAccessGrant] = [],
        resolvedURLs: [String: URL] = [:],
        listFailure: Bool = false
    ) {
        self.grants = grants
        self.resolvedURLs = resolvedURLs
        self.listFailure = listFailure
    }

    func saveBookmark(for url: URL) throws -> FolderAccessGrant {
        lock.withLock {
            savedURLs.append(url)
            let grant = FolderAccessGrant(
                id: "grant-\(savedURLs.count)",
                displayName: url.lastPathComponent,
                state: .granted
            )
            grants.append(grant)
            resolvedURLs[grant.id] = url
            return grant
        }
    }

    func resolveBookmark(for grantID: String) throws -> ResolvedFolderAccess {
        try lock.withLock {
            guard let grant = grants.first(where: { $0.id == grantID }) else {
                throw FileAccessError.grantNotFound
            }
            guard let url = resolvedURLs[grantID] else {
                throw FileAccessError.unavailable
            }
            return ResolvedFolderAccess(grant: grant, url: url, wasRenewed: false)
        }
    }

    func replaceBookmark(for grantID: String, with url: URL) throws -> FolderAccessGrant {
        try lock.withLock {
            guard let index = grants.firstIndex(where: { $0.id == grantID }) else {
                throw FileAccessError.grantNotFound
            }
            replacements.append((grantID, url))
            let grant = FolderAccessGrant(
                id: grantID,
                displayName: url.lastPathComponent,
                state: .granted
            )
            grants[index] = grant
            resolvedURLs[grant.id] = url
            return grant
        }
    }

    func accessState(for grantID: String) -> AccessState {
        lock.withLock {
            grants.first(where: { $0.id == grantID })?.state ?? .notRequested
        }
    }

    func listGrants() throws -> [FolderAccessGrant] {
        if listFailure { throw FileAccessError.persistenceFailure }
        return lock.withLock { grants }
    }

    func removeBookmark(for grantID: String) throws {
        try lock.withLock {
            guard grants.contains(where: { $0.id == grantID }) else {
                throw FileAccessError.grantNotFound
            }
            grants.removeAll { $0.id == grantID }
            resolvedURLs.removeValue(forKey: grantID)
            removedIDs.append(grantID)
        }
    }
}

@MainActor
private final class FakeFolderPicker: FolderSelectionProviding {
    var nextResult: FolderSelectionOutcome
    private(set) var selectionCount = 0

    init(nextResult: FolderSelectionOutcome) {
        self.nextResult = nextResult
    }

    func selectFolder() async -> FolderSelectionOutcome {
        selectionCount += 1
        return nextResult
    }
}

@MainActor
private final class RecordingFolderPicker: FolderSelectionProviding {
    let result: FolderSelectionOutcome
    private(set) var startDirectory: URL?
    private(set) var message: String?

    init(result: FolderSelectionOutcome) {
        self.result = result
    }

    func selectFolder() async -> FolderSelectionOutcome { result }

    func selectFolder(startingAt directory: URL?, message: String?) async -> FolderSelectionOutcome {
        startDirectory = directory
        self.message = message
        return result
    }
}

@MainActor
private final class SuspendingFolderPicker: FolderSelectionProviding {
    private(set) var selectionCount = 0
    private var continuations: [CheckedContinuation<FolderSelectionOutcome, Never>] = []

    func selectFolder() async -> FolderSelectionOutcome {
        selectionCount += 1
        return await withCheckedContinuation { continuation in
            continuations.append(continuation)
        }
    }

    func resumeAll(with outcome: FolderSelectionOutcome) {
        let pending = continuations
        continuations.removeAll()
        pending.forEach { $0.resume(returning: outcome) }
    }
}

private final class SelectionScopeRecorder: SecurityScopedResourceAccessing, @unchecked Sendable {
    private let lock = NSLock()
    private let startResult: Bool
    private(set) var startedURLs: [URL] = []
    private(set) var stoppedURLs: [URL] = []

    init(startResult: Bool = true) {
        self.startResult = startResult
    }

    var startCount: Int { lock.withLock { startedURLs.count } }
    var stopCount: Int { lock.withLock { stoppedURLs.count } }

    func startAccessing(_ url: URL) -> Bool {
        lock.withLock { startedURLs.append(url) }
        return startResult
    }

    func stopAccessing(_ url: URL) {
        lock.withLock { stoppedURLs.append(url) }
    }
}

/// Stands in for the macOS folder check so a test never opens the real Desktop.
private final class HomeCheckRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private(set) var homes: [URL] = []

    func record(_ home: URL) -> [ProtectedHomeFolder] {
        lock.withLock { homes.append(home) }
        return []
    }
}

@MainActor
final class FolderAccessUXTests: XCTestCase {
    func testFileAccessErrorsUseActionablePublicMessages() {
        let cases: [(FileAccessError, String)] = [
            (.grantNotFound, "Folder access is required. Choose the folder again and retry."),
            (.denied, "Folder access was denied. Choose the folder again and retry."),
            (.staleBookmark, "Saved folder access expired. Choose the folder again and retry."),
            (.unavailable, "Folder access is unavailable. Check permissions and try again."),
            (.volumeUnavailable, "The selected folder or volume is unavailable. Reconnect it and scan again."),
            (.identityChanged, "The selected folder changed. Choose it again and rescan."),
            (.readOnlyVolume, "The selected folder is read-only. Choose a writable folder to remove items."),
            (.persistenceFailure, "Emerald Core could not save folder access. Choose the folder again and retry."),
        ]

        for (error, expected) in cases {
            XCTAssertEqual(error.emeraldUserMessage, expected)
            XCTAssertFalse(error.emeraldUserMessage.contains("FileAccessError"))
        }
    }

    /// An engine error is said as a plain sentence for its kind. The engine's own text is
    /// English, internal and may name a path; it never reaches the screen.
    func testEngineErrorsAreSaidAsPlainSentencesNeverTheEngineText() {
        let leak = "duplicate operation rejected; scan again: /Users/someone/Private/file.pdf"
        let cases: [EmeraldError] = [
            .ScanFailed(msg: leak), .CleanupFailed(msg: leak), .PermissionDenied(msg: leak),
            .InputUnavailable(msg: leak), .IdentityChanged(msg: leak), .NotFound(msg: leak),
            .InternalError(msg: leak),
        ]
        for error in cases {
            let message = error.emeraldUserMessage
            XCTAssertFalse(message.contains("rejected") || message.contains("/Users/"), "\(error): \(message)")
            XCTAssertTrue(message.hasSuffix("."), "\(error): \(message)")
        }
        XCTAssertEqual(EmeraldError.IdentityChanged(msg: leak).emeraldUserMessage,
                       "Something changed since the scan. Scan again.")
        struct Other: Error {}
        XCTAssertEqual(Other().emeraldUserMessage, "Something went wrong. Try again.")
    }

    /// The Applications screen is called what the sidebar calls it (it said "애플리케이션" under
    /// "응용 프로그램").
    func testApplicationsScreenUsesTheSidebarNameInKorean() throws {
        let path = try XCTUnwrap(Bundle.main.path(forResource: "Localizable", ofType: "strings",
                                                  inDirectory: nil, forLocalization: "ko"))
        let table = try XCTUnwrap(NSDictionary(contentsOfFile: path) as? [String: String])
        XCTAssertEqual(table["applications.title"], table["sidebar.group.applications"])
        XCTAssertFalse(table.values.contains { $0.contains("애플리케이션") })
    }

    /// A test or check process remembers its last folder in its own preferences: the real-data
    /// check left Project Security's real "last folder" pointing at a folder of its own.
    func testLastFolderChoicesStayInTheIsolatedStore() throws {
        for file in ["Protection/ProjectSecurityView.swift", "Cleanup/DevProjectsView.swift"] {
            let source = try String(contentsOf: SourceContractResources.root
                .appendingPathComponent("EmeraldCore/Features/\(file)"), encoding: .utf8)
            let line = try XCTUnwrap(source.split(separator: "\n").first { $0.contains(".lastGrant.v1") }, file)
            XCTAssertTrue(line.contains("store: TestProcessIsolation.appStorage"), "\(file): \(line)")
        }
    }

    /// Read-only verification turns on only for EMERALD_READONLY_VERIFICATION=1 (the lock is
    /// passed in: the real one cannot be undone and would stop this test process's cleanups).
    func testReadOnlyVerificationLocksOnlyWhenAsked() {
        var locks = 0
        XCTAssertFalse(ReadOnlyVerification.engageIfRequested(environment: [:]) { locks += 1 })
        XCTAssertFalse(ReadOnlyVerification.engageIfRequested(
            environment: ["EMERALD_READONLY_VERIFICATION": "0"]) { locks += 1 })
        XCTAssertEqual(locks, 0)
        XCTAssertTrue(ReadOnlyVerification.engageIfRequested(
            environment: ["EMERALD_READONLY_VERIFICATION": "1"]) { locks += 1 })
        XCTAssertEqual(locks, 1)
        // Its isolated launch opens the real panel so the user can pick the folders to check.
        XCTAssertTrue(TestProcessIsolation.allowsRealFolderPanel(
            arguments: [], environment: ["EMERALD_READONLY_VERIFICATION": "1"]))
        XCTAssertFalse(TestProcessIsolation.allowsRealFolderPanel(arguments: [], environment: [:]))
    }

    /// A folder the user just allowed is the one the scan started on: it is not a change that
    /// cancels that scan (Downloads showed "Scan Failed / Not requested" right after Allow).
    func testOnlyARealChangeToTheReviewedFolderCountsAsAnAccessChange() {
        let granted = FolderAccessGrant(id: "g", displayName: "Downloads", state: .granted)
        let stale = FolderAccessGrant(id: "g", displayName: "Downloads", state: .staleBookmark)
        XCTAssertFalse(FolderAccessGrant.reviewAccessChanged(id: "g", from: [], to: [granted]))
        XCTAssertFalse(FolderAccessGrant.reviewAccessChanged(id: "g", from: [granted], to: [granted]))
        XCTAssertTrue(FolderAccessGrant.reviewAccessChanged(id: "g", from: [granted], to: []))
        XCTAssertTrue(FolderAccessGrant.reviewAccessChanged(id: "g", from: [granted], to: [stale]))
        XCTAssertTrue(FolderAccessGrant.reviewAccessChanged(id: "g", from: [], to: [stale]))
    }

    /// A lost grant is said as a sentence with what to do, never as a status label.
    func testAccessFailuresAreSentencesNotStatusLabels() {
        for state in [AccessState.notRequested, .granted, .denied, .staleBookmark, .unavailable] {
            let message = state.failureMessage
            XCTAssertTrue(message.hasSuffix("."), "\(state): \(message)")
            XCTAssertFalse(["Not requested", "Access granted", "Access denied", "Folder unavailable"].contains(message))
        }
        XCTAssertEqual(AccessState.notRequested.failureMessage,
                       "Folder access is required. Choose the folder again and retry.")
    }

    func testOpenPanelPolicyIsTheSingleSafeFolderSelectionPolicy() {
        XCTAssertFalse(OpenPanelFolderPicker.policy.canChooseFiles)
        XCTAssertTrue(OpenPanelFolderPicker.policy.canChooseDirectories)
        XCTAssertFalse(OpenPanelFolderPicker.policy.allowsMultipleSelection)
        XCTAssertFalse(OpenPanelFolderPicker.policy.resolvesAliases)
        XCTAssertFalse(OpenPanelFolderPicker.policy.canCreateDirectories)
    }

#if DEBUG
    func testU4FixtureVerifierRejectsParentSiblingAndWrongIdentity() throws {
        let temporary = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let parent = temporary.appendingPathComponent("u4-native-fixture")
        defer { try? FileManager.default.removeItem(at: temporary) }
        for name in ["Library", "Content"] {
            let fixture = parent.appendingPathComponent(name)
            try FileManager.default.createDirectory(at: fixture, withIntermediateDirectories: true)
            var identity = stat()
            XCTAssertEqual(lstat(fixture.path, &identity), 0)
            let verifier = try XCTUnwrap(FixtureSelectionVerifier(expectedURL: fixture,
                device: UInt64(identity.st_dev), inode: UInt64(identity.st_ino)))
            for wrong in [parent, parent.appendingPathComponent(name == "Library" ? "Content" : "Library")] {
                verifier.observeSelection([wrong])
                XCTAssertThrowsError(try verifier.panel(self, validate: wrong))
                XCTAssertFalse(verifier.approvedSelection(wrong))
            }
            verifier.observeSelection([fixture])
            try verifier.panel(self, validate: fixture)
            XCTAssertTrue(verifier.approvedSelection(fixture))
            let stale = try XCTUnwrap(FixtureSelectionVerifier(expectedURL: fixture,
                device: UInt64(identity.st_dev), inode: UInt64(identity.st_ino) + 1))
            stale.observeSelection([fixture])
            XCTAssertThrowsError(try stale.panel(self, validate: fixture))
            XCTAssertFalse(stale.approvedSelection(fixture))
        }
        XCTAssertNil(FixtureSelectionVerifier(expectedURL: temporary.appendingPathComponent("Library"), device: 0, inode: 0))
    }

    func testFixtureVerifierRequiresSelectedURLNotStartingDirectory() throws {
        let parent = FileManager.default.temporaryDirectory
            .appendingPathComponent("emerald-u3-picker-\(UUID().uuidString)", isDirectory: true)
        let fixture = parent.appendingPathComponent("u3-slice4-mutation-fixture", isDirectory: true)
        try FileManager.default.createDirectory(at: fixture, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: parent) }
        var identity = stat()
        XCTAssertEqual(lstat(fixture.path, &identity), 0)
        let verifier = try XCTUnwrap(FixtureSelectionVerifier(
            expectedURL: fixture,
            device: UInt64(identity.st_dev),
            inode: UInt64(identity.st_ino)
        ))

        verifier.observeSelection([parent])
        XCTAssertFalse(verifier.selectedExactFixture)
        XCTAssertThrowsError(try verifier.panel(self, validate: parent))
        XCTAssertFalse(verifier.approvedSelection(parent))

        verifier.observeSelection([fixture])
        XCTAssertTrue(verifier.selectedExactFixture)
        try verifier.panel(self, validate: fixture)
        XCTAssertTrue(verifier.approvedSelection(fixture))
        XCTAssertTrue(verifier.approvedSelection(URL(fileURLWithPath: fixture.path, isDirectory: false)))
        XCTAssertFalse(verifier.approvedSelection(parent))
    }

    func testFixtureVerifierRejectsChangedIdentityAndSymlinkAlias() throws {
        let parent = FileManager.default.temporaryDirectory
            .appendingPathComponent("emerald-u3-identity-\(UUID().uuidString)", isDirectory: true)
        let fixture = parent.appendingPathComponent("u3-related-native-fixture", isDirectory: true)
        let alias = parent.appendingPathComponent("alias", isDirectory: true)
        try FileManager.default.createDirectory(at: fixture, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: parent) }
        var identity = stat()
        XCTAssertEqual(lstat(fixture.path, &identity), 0)
        let verifier = try XCTUnwrap(FixtureSelectionVerifier(
            expectedURL: fixture,
            device: UInt64(identity.st_dev),
            inode: UInt64(identity.st_ino)
        ))
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: fixture)
        XCTAssertFalse(verifier.matches(alias))

        try FileManager.default.removeItem(at: fixture)
        try FileManager.default.createDirectory(at: fixture, withIntermediateDirectories: true)
        verifier.observeSelection([fixture])
        XCTAssertTrue(verifier.selectedExactFixture)
        XCTAssertThrowsError(try verifier.panel(self, validate: fixture))
        XCTAssertFalse(verifier.approvedSelection(fixture))
    }
#endif

    func testFreshAppStartsUsefulWithoutPretendingUserFolderAccess() {
        let store = FakeFolderAccessStore()
        let picker = FakeFolderPicker(nextResult: .cancelled)
        let state = AppState(folderAccessStore: store, folderPicker: picker)

        XCTAssertEqual(state.folderAccessState, .notRequested)
        XCTAssertTrue(state.folderAccessGrants.isEmpty)
        XCTAssertNil(state.homeGrant(), "the onboarding home step is skippable; nothing is granted up front")
    }

    func testUnreadableGrantRegistryStartsUnavailableInsteadOfNotRequested() {
        let store = FakeFolderAccessStore(listFailure: true)
        let picker = FakeFolderPicker(nextResult: .cancelled)
        let state = AppState(folderAccessStore: store, folderPicker: picker)

        XCTAssertEqual(state.folderAccessState, .unavailable)
        XCTAssertTrue(state.folderAccessGrants.isEmpty)
    }

    func testFolderAccessDisplayUsesResolvedBookmarkPathWithoutChangingAuthority() throws {
        let grant = FolderAccessGrant(
            id: "library-id",
            displayName: "Library",
            state: .granted
        )
        // The user's real home: inside the sandbox Foundation's home is the app container.
        let selectedURL = FileManager.userHomeDirectory
            .appendingPathComponent("Library", isDirectory: true)
        let state = AppState(
            folderAccessStore: FakeFolderAccessStore(
                grants: [grant],
                resolvedURLs: [grant.id: selectedURL]
            )
        )

        let display = try state.folderAccessDisplay(for: grant.id)

        XCTAssertEqual(display.grantID, grant.id)
        XCTAssertEqual(display.displayName, "Library")
        XCTAssertEqual(display.displayPath, "~/Library")
        XCTAssertEqual(
            display.canonicalPath,
            selectedURL.resolvingSymlinksInPath().standardizedFileURL.path
        )
        XCTAssertEqual(display.state, .granted)
    }

    func testLibraryGrantIsChosenByResolvedLocationNotByFolderName() {
        let home = FileManager.userHomeDirectory
        let policy = LibrarySelectionPolicy.production(homeDirectory: home, arguments: [])
        let fixture = FolderAccessGrant(id: "fixture", displayName: "Library", state: .granted)
        let real = FolderAccessGrant(id: "real", displayName: "Library", state: .granted)
        let fixtureURL = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("stage17-fixture/Library", isDirectory: true)

        let onlyFixture = AppState(folderAccessStore: FakeFolderAccessStore(
            grants: [fixture], resolvedURLs: ["fixture": fixtureURL]
        ))
        XCTAssertNil(onlyFixture.libraryGrant(accepting: policy))

        let both = AppState(folderAccessStore: FakeFolderAccessStore(
            grants: [fixture, real],
            resolvedURLs: [
                "fixture": fixtureURL,
                "real": home.appendingPathComponent("Library", isDirectory: true),
            ]
        ))
        XCTAssertEqual(both.libraryGrant(accepting: policy)?.id, "real")
    }

    /// Every saved folder reads as its name and where it is from the home folder; an internal
    /// id is never shown (the system /Library and ~/Library used to differ only by an id).
    func testFolderLabelsShowNameAndHomeRelativePathNeverAnId() throws {
        let home = FileManager.userHomeDirectory
        let grants = [
            FolderAccessGrant(id: "f173f05f-aaaa", displayName: "Library", state: .granted),
            FolderAccessGrant(id: "b2", displayName: "Library", state: .granted),
            FolderAccessGrant(id: "c3", displayName: "Photos", state: .granted),
        ]
        let state = AppState(folderAccessStore: FakeFolderAccessStore(grants: grants, resolvedURLs: [
            "f173f05f-aaaa": URL(fileURLWithPath: "/Library", isDirectory: true),
            "b2": home.appendingPathComponent("Library", isDirectory: true),
            "c3": home.appendingPathComponent("Photos", isDirectory: true),
        ]))
        XCTAssertEqual(grants.map(state.folderAccessLabel(for:)),
                       ["Library — /Library", "Library — ~/Library", "Photos — ~/Photos"])
    }

    /// The same folder saved more than once: a plain number, no id.
    func testCopiesOfOneFolderAreNumberedWithoutAnId() async {
        let folder = FileManager.userHomeDirectory.appendingPathComponent("Work/Fixture", isDirectory: true)
        let ids = ["a1b2c3d4-1111", "e5f6a7b8-2222", "c9d0e1f2-3333"]
        let grants = ids.map { FolderAccessGrant(id: $0, displayName: "Fixture", state: .granted) }
        let state = AppState(folderAccessStore: FakeFolderAccessStore(
            grants: grants, resolvedURLs: Dictionary(uniqueKeysWithValues: ids.map { ($0, folder) })
        ))
        XCTAssertEqual(grants.map(state.folderAccessLabel(for:)), [
            "Fixture — ~/Work/Fixture", "Fixture — ~/Work/Fixture (2)", "Fixture — ~/Work/Fixture (3)",
        ])

        await state.revokeFolderAccess(grantID: ids[1])

        XCTAssertEqual([grants[0], grants[2]].map(state.folderAccessLabel(for:)), [
            "Fixture — ~/Work/Fixture", "Fixture — ~/Work/Fixture (2)",
        ])
    }

    /// Downloads Cleanup starts on the saved Downloads folder only; another saved folder (the
    /// Library above all) is never its default.
    func testDownloadsDefaultsOnlyToTheSavedDownloadsFolder() {
        let home = FileManager.userHomeDirectory
        let library = FolderAccessGrant(id: "lib", displayName: "Library", state: .granted)
        let downloads = FolderAccessGrant(id: "dl", displayName: "Downloads", state: .granted)
        let withBoth = AppState(folderAccessStore: FakeFolderAccessStore(grants: [library, downloads], resolvedURLs: [
            "lib": home.appendingPathComponent("Library", isDirectory: true),
            "dl": home.appendingPathComponent("Downloads", isDirectory: true),
        ]))
        XCTAssertEqual(withBoth.downloadsGrant()?.id, "dl")
        let libraryOnly = AppState(folderAccessStore: FakeFolderAccessStore(grants: [library], resolvedURLs: [
            "lib": home.appendingPathComponent("Library", isDirectory: true),
        ]))
        XCTAssertNil(libraryOnly.downloadsGrant())
    }

    /// Duplicates starts in the user's own folders, Purge's Large Files roots
    /// (`LargeFileScanPolicy.swift:6-14`); a saved Library is never its default.
    func testDuplicatesDefaultsToAPersonalFolderNeverTheLibrary() {
        let home = FileManager.userHomeDirectory
        let library = FolderAccessGrant(id: "lib", displayName: "Library", state: .granted)
        let photos = FolderAccessGrant(id: "pics", displayName: "Trip", state: .granted)
        let state = AppState(folderAccessStore: FakeFolderAccessStore(grants: [library, photos], resolvedURLs: [
            "lib": home.appendingPathComponent("Library", isDirectory: true),
            "pics": home.appendingPathComponent("Pictures/Trip", isDirectory: true),
        ]))
        XCTAssertEqual(state.personalFolderGrant()?.id, "pics")
        XCTAssertTrue(state.isInLibrary(library))
        XCTAssertFalse(state.isInLibrary(photos))
        let libraryOnly = AppState(folderAccessStore: FakeFolderAccessStore(grants: [library], resolvedURLs: [
            "lib": home.appendingPathComponent("Library", isDirectory: true),
        ]))
        XCTAssertNil(libraryOnly.personalFolderGrant())
    }

    func testDownloadsPickerOpensInTheDownloadsFolder() async {
        let picker = RecordingFolderPicker(result: .cancelled)
        let state = AppState(folderAccessStore: FakeFolderAccessStore(), folderPicker: picker,
                             selectionResourceAccess: SelectionScopeRecorder())
        _ = await state.requestFolderAccess(startingInDownloads: true)
        XCTAssertEqual(picker.startDirectory, FileManager.userHomeDirectory.appendingPathComponent("Downloads", isDirectory: true))
    }

    func testLibraryPickerOpensInTheHomeLibraryWithGuidance() async {
        let picker = RecordingFolderPicker(result: .cancelled)
        let state = AppState(folderAccessStore: FakeFolderAccessStore(), folderPicker: picker,
                             selectionResourceAccess: SelectionScopeRecorder())

        let result = await state.requestLibraryAccess(accepting: .production())

        XCTAssertEqual(result, .cancelled)
        let homeLibrary = FileManager.userHomeDirectory.appendingPathComponent("Library", isDirectory: true)
        XCTAssertEqual(picker.startDirectory, homeLibrary)
        XCTAssertTrue(picker.message?.contains(homeLibrary.path) == true)
    }

    func testRejectedLibraryPickRevokesOnlyTheGrantItCreated() async {
        let systemLibrary = URL(fileURLWithPath: "/Library", isDirectory: true)
        let older = FolderAccessGrant(id: "older", displayName: "Library", state: .granted)
        let store = FakeFolderAccessStore(grants: [older], resolvedURLs: ["older": systemLibrary])
        let state = AppState(folderAccessStore: store, folderPicker: RecordingFolderPicker(result: .selected(systemLibrary)),
                             selectionResourceAccess: SelectionScopeRecorder())

        guard case .rejected(let message) = await state.requestLibraryAccess(accepting: .production()) else {
            return XCTFail("the system Library must be rejected")
        }

        XCTAssertEqual(store.removedIDs, ["grant-1"])
        XCTAssertEqual(state.folderAccessGrants.map(\.id), ["older"])
        XCTAssertTrue(message.contains("/Library"))
        XCTAssertTrue(message.contains(FileManager.userHomeDirectory.appendingPathComponent("Library").path))
    }

    func testAcceptedLibraryPickIsKept() async {
        let homeLibrary = FileManager.userHomeDirectory.appendingPathComponent("Library", isDirectory: true)
        let store = FakeFolderAccessStore()
        let state = AppState(folderAccessStore: store, folderPicker: RecordingFolderPicker(result: .selected(homeLibrary)),
                             selectionResourceAccess: SelectionScopeRecorder())

        guard case .granted(let grant) = await state.requestLibraryAccess(accepting: .production()) else {
            return XCTFail("the home Library must be accepted")
        }

        XCTAssertEqual(store.removedIDs, [])
        XCTAssertEqual(state.folderAccessGrants.map(\.id), [grant.id])
    }

    func testFolderAccessDisplayDoesNotInventPathWhenBookmarkCannotResolve() {
        let grant = FolderAccessGrant(
            id: "stale-id",
            displayName: "Library",
            state: .staleBookmark
        )
        let state = AppState(
            folderAccessStore: FakeFolderAccessStore(grants: [grant])
        )

        XCTAssertThrowsError(try state.folderAccessDisplay(for: grant.id)) { error in
            XCTAssertEqual(error as? FileAccessError, .staleBookmark)
        }
    }

    func testPickerCancellationDoesNotCreateGrantOrStartScope() async {
        let store = FakeFolderAccessStore()
        let picker = FakeFolderPicker(nextResult: .cancelled)
        let scope = SelectionScopeRecorder()
        let state = AppState(
            folderAccessStore: store,
            folderPicker: picker,
            selectionResourceAccess: scope
        )

        let result = await state.requestFolderAccess()

        XCTAssertEqual(result, .cancelled)
        XCTAssertTrue(store.savedURLs.isEmpty)
        XCTAssertEqual(scope.startCount, 0)
        XCTAssertEqual(scope.stopCount, 0)
        XCTAssertEqual(state.folderAccessState, .notRequested)
    }

    func testConcurrentFolderAccessRequestsPresentOnlyOnePicker() async {
        let picker = SuspendingFolderPicker()
        let state = AppState(
            folderAccessStore: FakeFolderAccessStore(),
            folderPicker: picker
        )

        let firstRequest = Task { await state.requestFolderAccess() }
        await Task.yield()
        let secondRequest = Task { await state.requestFolderAccess() }
        await Task.yield()

        let presentationCount = picker.selectionCount
        picker.resumeAll(with: .cancelled)
        let firstResult = await firstRequest.value
        let secondResult = await secondRequest.value

        XCTAssertEqual(presentationCount, 1)
        XCTAssertEqual(firstResult, .cancelled)
        XCTAssertEqual(secondResult, .cancelled)
    }

    func testSelectedFolderStoresSafeGrantAndEndsImplicitPanelScope() async {
        let url = URL(fileURLWithPath: "/fixture/Documents", isDirectory: true)
        let store = FakeFolderAccessStore()
        let picker = FakeFolderPicker(nextResult: .selected(url))
        let scope = SelectionScopeRecorder()
        let state = AppState(
            folderAccessStore: store,
            folderPicker: picker,
            selectionResourceAccess: scope
        )

        let result = await state.requestFolderAccess()

        XCTAssertEqual(
            result,
            .granted(FolderAccessGrant(id: "grant-1", displayName: "Documents", state: .granted))
        )
        XCTAssertEqual(store.savedURLs, [url])
        XCTAssertEqual(scope.startCount, 1)
        XCTAssertEqual(scope.stopCount, 1)
        XCTAssertEqual(state.folderAccessState, .granted)
        XCTAssertEqual(state.folderAccessGrants.map(\.displayName), ["Documents"])
    }

    func testStartAccessingFalseIsDeniedNotUnavailable() async {
        let url = URL(fileURLWithPath: "/fixture/Documents", isDirectory: true)
        let store = FakeFolderAccessStore()
        let picker = FakeFolderPicker(nextResult: .selected(url))
        let scope = SelectionScopeRecorder(startResult: false)
        let state = AppState(
            folderAccessStore: store,
            folderPicker: picker,
            selectionResourceAccess: scope
        )

        let result = await state.requestFolderAccess()

        XCTAssertEqual(result, .failed(.denied))
        XCTAssertTrue(store.savedURLs.isEmpty)
        XCTAssertEqual(scope.startCount, 1)
        XCTAssertEqual(scope.stopCount, 0)
        XCTAssertEqual(state.folderAccessState, .denied)
    }

    func testStaleGrantCanBeReselectedWithoutChangingOpaqueGrantID() async {
        let stale = FolderAccessGrant(
            id: "opaque-stale-grant",
            displayName: "Old Folder",
            state: .staleBookmark
        )
        let replacement = URL(fileURLWithPath: "/fixture/Documents", isDirectory: true)
        let store = FakeFolderAccessStore(grants: [stale])
        let picker = FakeFolderPicker(nextResult: .selected(replacement))
        let scope = SelectionScopeRecorder()
        let state = AppState(
            folderAccessStore: store,
            folderPicker: picker,
            selectionResourceAccess: scope
        )

        let result = await state.requestFolderAccess(replacingGrantID: stale.id)

        XCTAssertEqual(
            result,
            .granted(
                FolderAccessGrant(
                    id: stale.id,
                    displayName: "Documents",
                    state: .granted
                )
            )
        )
        XCTAssertEqual(store.replacements.count, 1)
        XCTAssertEqual(store.replacements.first?.grantID, stale.id)
        XCTAssertEqual(store.replacements.first?.url, replacement)
        XCTAssertEqual(scope.startCount, 1)
        XCTAssertEqual(scope.stopCount, 1)
        XCTAssertEqual(state.folderAccessGrants.map(\.id), [stale.id])
        XCTAssertEqual(state.folderAccessState, .granted)
        XCTAssertEqual(state.folderAccessReplacementRevision, 1)
    }

    func testSameLabelGrantReplacementSignalsReviewInvalidation() async {
        let existing = FolderAccessGrant(id: "fixture-grant", displayName: "Data", state: .granted)
        let replacement = URL(fileURLWithPath: "/other-parent/Data", isDirectory: true)
        let state = AppState(
            folderAccessStore: FakeFolderAccessStore(grants: [existing]),
            folderPicker: FakeFolderPicker(nextResult: .selected(replacement)),
            selectionResourceAccess: SelectionScopeRecorder()
        )
        let priorGrants = state.folderAccessGrants
        XCTAssertEqual(state.folderAccessReplacementRevision, 0)

        let result = await state.requestFolderAccess(replacingGrantID: existing.id)

        XCTAssertEqual(result, .granted(existing))
        XCTAssertEqual(state.folderAccessGrants, priorGrants)
        XCTAssertEqual(state.folderAccessReplacementRevision, 1)
    }

    func testRevokeUsesOpaqueGrantIDAndReturnsToNoGrantState() async {
        let existing = FolderAccessGrant(id: "opaque-grant", displayName: "Downloads", state: .granted)
        let store = FakeFolderAccessStore(grants: [existing])
        let picker = FakeFolderPicker(nextResult: .cancelled)
        let state = AppState(folderAccessStore: store, folderPicker: picker)

        await state.revokeFolderAccess(grantID: existing.id)

        XCTAssertEqual(store.removedIDs, ["opaque-grant"])
        XCTAssertTrue(state.folderAccessGrants.isEmpty)
        XCTAssertEqual(state.folderAccessState, .notRequested)
    }
}

@MainActor
final class UnitTestHostIsolationTests: XCTestCase {
#if DEBUG
    /// SwiftUI names the sidebar split view after the window has appeared, so a frame saved on
    /// its first layout reached the user's preferences from a capture. In a test process no split
    /// view can take an autosave name at all. (Never laid out or windowed: nothing is saved.)
    @MainActor
    func testATestProcessSplitViewNeverTakesAnAutosaveName() {
        XCTAssertTrue(TestProcessIsolation.keepsWindowStateOutOfPreferences)
        let split = NSSplitView()
        split.autosaveName = "emerald-isolation-probe"
        XCTAssertNil(split.autosaveName)
    }

    func testHostedUnitSchemeStartsWithAnEmptyInMemoryFolderRegistry() {
        // The scheme's TestAction arguments reach the same AppDelegate factory as the host window.
        let arguments = ProcessInfo.processInfo.arguments
        XCTAssertTrue(arguments.contains(FixtureFolderAccessEnvironment.launchArgument))
        XCTAssertTrue(arguments.contains(FixtureFolderAccessEnvironment.emptyArgument))
        let delegate = AppDelegate()
        XCTAssertTrue(delegate.appState.folderAccessGrants.isEmpty)
        XCTAssertEqual(delegate.appState.folderAccessState, .notRequested)
    }

    func testFixtureFoldersHoldOnlyTheTwoStandInGrants() {
        let state = FixtureFolderAccessEnvironment.makeAppState(arguments: [FixtureFolderAccessEnvironment.launchArgument])
        XCTAssertEqual(state.folderAccessGrants.map(\.id).sorted(), ["fixture-content", "fixture-library"])
    }
#endif
}

private final class RecordingRootRegistrar: SelectedRootAuthorityRegistering, @unchecked Sendable {
    private let lock = NSLock()
    private var registered: [URL] = []
    var registeredURLs: [URL] { lock.withLock { registered } }

    func registerSelectedRoot(scopedURL: URL) async throws -> SelectedRootAuthorityGrant {
        lock.withLock { registered.append(scopedURL) }
        return SelectedRootAuthorityGrant(authorityID: "authority-\(scopedURL.lastPathComponent)", safeLabel: scopedURL.lastPathComponent)
    }

    func revokeSelectedRoot(authorityID: String) {}
}

/// One home-folder grant serves every tool: a folder inside it is "<grant id>/<path inside>",
/// opened through the home grant's scope, never a bookmark of its own.
@MainActor
final class HomeFolderAccessTests: XCTestCase {
    private let home = FileManager.userHomeDirectory

    func testLocationIDRoundTripsAndRejectsTraversal() {
        XCTAssertEqual(FolderAccessGrant.locationID(grantID: "g", inside: "Library"), "g/Library")
        XCTAssertEqual(FolderAccessGrant.splitLocationID("g/Library")?.grantID, "g")
        XCTAssertEqual(FolderAccessGrant.splitLocationID("g/Library")?.relativePath, "Library")
        XCTAssertEqual(FolderAccessGrant.splitLocationID("g")?.grantID, "g")
        XCTAssertNil(FolderAccessGrant.splitLocationID("g")?.relativePath)
        XCTAssertEqual(FolderAccessGrant.splitLocationID("g/.claude/projects")?.relativePath, ".claude/projects")
        for invalid in ["g/../x", "g//x", "g/./x", "g/", "/x", ""] {
            XCTAssertNil(FolderAccessGrant.splitLocationID(invalid), invalid)
        }
    }

    func testCoordinatorStartsTheSavedFolderScopeAndWorksInsideIt() async throws {
        let base = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("home-fixture", isDirectory: true)
        let store = FakeFolderAccessStore(grants: [FolderAccessGrant(id: "g", displayName: "home", state: .granted)],
                                          resolvedURLs: ["g": base])
        let scope = SelectionScopeRecorder()
        let registrar = RecordingRootRegistrar()
        let coordinator = ScopedAccessCoordinator(store: store, resourceAccess: scope)

        let seen = try await coordinator.withAccess(grantID: "g/Library") { $0 }
        XCTAssertEqual(seen, base.appendingPathComponent("Library", isDirectory: true))
        XCTAssertEqual(scope.startedURLs, [base])
        XCTAssertEqual(scope.stoppedURLs, [base])

        let label = try await coordinator.withRegisteredAccess(grantID: "g/Downloads", registrar: registrar) { $0.safeLabel }
        XCTAssertEqual(label, "Downloads")
        XCTAssertEqual(registrar.registeredURLs, [base.appendingPathComponent("Downloads", isDirectory: true)])
        XCTAssertEqual(scope.startedURLs, [base, base])
        XCTAssertEqual(scope.stoppedURLs, [base, base])
    }

    func testAHomeScanLetsMacOSAskBeforeTheScanStarts() async throws {
        let store = FakeFolderAccessStore(grants: [FolderAccessGrant(id: "g", displayName: "home", state: .granted)],
                                          resolvedURLs: ["g": home])
        let asked = HomeCheckRecorder()
        let coordinator = ScopedAccessCoordinator(store: store, resourceAccess: SelectionScopeRecorder(),
                                                  beforeHomeScan: { _ = asked.record($0) })
        let askedBeforeTheScan = try await coordinator.withRegisteredAccess(grantID: "g", registrar: RecordingRootRegistrar()) { _ in
            asked.homes
        }
        XCTAssertEqual(askedBeforeTheScan, [home])
        _ = try await coordinator.withRegisteredAccessLease(grantID: "g", registrar: RecordingRootRegistrar()) { _, _ in true }
        XCTAssertEqual(asked.homes.count, 2)
        _ = try await coordinator.withRegisteredAccess(grantID: "g/Pictures", registrar: RecordingRootRegistrar()) { _ in true }
        XCTAssertEqual(asked.homes.count, 2, "a folder inside home reaches none of the three")
    }

    func testInvalidLocationIDIsUnavailableAndRegistersNothing() async {
        let store = FakeFolderAccessStore(grants: [FolderAccessGrant(id: "g", displayName: "home", state: .granted)],
                                          resolvedURLs: ["g": home])
        let scope = SelectionScopeRecorder()
        let registrar = RecordingRootRegistrar()
        let coordinator = ScopedAccessCoordinator(store: store, resourceAccess: scope)
        do {
            _ = try await coordinator.withRegisteredAccess(grantID: "g/../etc", registrar: registrar) { _ in true }
            XCTFail("a path out of the saved folder must be refused")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .unavailable)
        }
        XCTAssertTrue(registrar.registeredURLs.isEmpty)
        XCTAssertEqual(scope.startCount, 0)
    }

    func testRevokedBaseGrantMakesTheLocationNotFound() async {
        let coordinator = ScopedAccessCoordinator(store: FakeFolderAccessStore(), resourceAccess: SelectionScopeRecorder())
        do {
            _ = try await coordinator.withAccess(grantID: "gone/Library") { $0 }
            XCTFail("a location whose saved folder is gone must fail")
        } catch {
            XCTAssertEqual(error as? FileAccessError, .grantNotFound)
        }
    }

    func testDisplayOfALocationInsideHome() throws {
        let state = AppState(folderAccessStore: FakeFolderAccessStore(
            grants: [FolderAccessGrant(id: "h", displayName: "home", state: .granted)], resolvedURLs: ["h": home]))
        let display = try state.folderAccessDisplay(for: "h/Library")
        XCTAssertEqual(display.displayPath, "~/Library")
        XCTAssertEqual(display.displayName, "Library")
        XCTAssertEqual(display.grantID, "h/Library")
        XCTAssertEqual(display.canonicalPath,
                       home.appendingPathComponent("Library").resolvingSymlinksInPath().standardizedFileURL.path)
        XCTAssertThrowsError(try state.folderAccessDisplay(for: "h/../x"))
    }

    private func homeState(extra: [FolderAccessGrant] = [], urls: [String: URL] = [:],
                           picker: (any FolderSelectionProviding)? = nil) -> (AppState, FakeFolderAccessStore) {
        let store = FakeFolderAccessStore(grants: [FolderAccessGrant(id: "h", displayName: "me", state: .granted)] + extra,
                                          resolvedURLs: ["h": home].merging(urls) { $1 })
        return (AppState(folderAccessStore: store, folderPicker: picker ?? FakeFolderPicker(nextResult: .cancelled),
                         selectionResourceAccess: SelectionScopeRecorder()), store)
    }

    func testHomeGrantIsTheSavedHomeFolder() {
        let (state, _) = homeState(extra: [FolderAccessGrant(id: "lib", displayName: "Library", state: .granted)],
                                   urls: ["lib": home.appendingPathComponent("Library", isDirectory: true)])
        XCTAssertEqual(state.homeGrant()?.id, "h")
        XCTAssertEqual(state.homeLocation("Pictures")?.id, "h/Pictures")
        XCTAssertEqual(state.homeLocation("Pictures")?.displayName, "Pictures")
        let noHome = AppState(folderAccessStore: FakeFolderAccessStore(
            grants: [FolderAccessGrant(id: "lib", displayName: "Library", state: .granted)],
            resolvedURLs: ["lib": home.appendingPathComponent("Library", isDirectory: true)]))
        XCTAssertNil(noHome.homeGrant())
        XCTAssertNil(noHome.homeLocation("Pictures"))
    }

    func testLibraryAndDownloadsFallBackToTheHomeGrant() {
        let policy = LibrarySelectionPolicy.production(homeDirectory: home, arguments: [])
        let (onlyHome, _) = homeState()
        XCTAssertEqual(onlyHome.libraryGrant(accepting: policy)?.id, "h/Library")
        XCTAssertEqual(onlyHome.downloadsGrant()?.id, "h/Downloads")
        let (withLibrary, _) = homeState(extra: [FolderAccessGrant(id: "lib", displayName: "Library", state: .granted)],
                                         urls: ["lib": home.appendingPathComponent("Library", isDirectory: true)])
        XCTAssertEqual(withLibrary.libraryGrant(accepting: policy)?.id, "lib")
    }

    func testALibraryRequestAnsweredWithTheHomeFolderUsesItsLibrary() async {
        // Without a home grant, picking home in the Library panel saves home and serves Library from it.
        let store = FakeFolderAccessStore()
        let state = AppState(folderAccessStore: store, folderPicker: RecordingFolderPicker(result: .selected(home)),
                             selectionResourceAccess: SelectionScopeRecorder(), homePrivacyCheck: { _ in [] })
        let policy = LibrarySelectionPolicy.production(homeDirectory: home, arguments: [])
        guard case .granted(let grant) = await state.requestLibraryAccess(accepting: policy) else {
            return XCTFail("home covers the Library folder")
        }
        XCTAssertEqual(grant.id, FolderAccessGrant.locationID(grantID: state.homeGrant()?.id ?? "", inside: "Library"))
        XCTAssertTrue(store.removedIDs.isEmpty, "the home folder is kept")
    }

    func testPickInsideHomeReusesTheHomeGrant() async {
        let picked = home.appendingPathComponent("Work/Fixture", isDirectory: true)
        let (state, store) = homeState(picker: FakeFolderPicker(nextResult: .selected(picked)))
        let result = await state.requestFolderAccess()
        XCTAssertEqual(result, .granted(FolderAccessGrant(id: "h/Work/Fixture", displayName: "Fixture", state: .granted)))
        XCTAssertTrue(store.savedURLs.isEmpty)
        XCTAssertEqual(state.folderAccessGrants.map(\.id), ["h"])
    }

    func testPickingHomeAgainSavesNothing() async {
        let (state, store) = homeState(picker: FakeFolderPicker(nextResult: .selected(home)))
        let result = await state.requestFolderAccess()
        XCTAssertEqual(result, .granted(FolderAccessGrant(id: "h", displayName: "me", state: .granted)))
        XCTAssertTrue(store.savedURLs.isEmpty)
    }

    func testPickOutsideHomeSavesABookmark() async {
        let outside = URL(fileURLWithPath: "/Volumes/Fixture/Media", isDirectory: true)
        let (state, store) = homeState(picker: FakeFolderPicker(nextResult: .selected(outside)))
        guard case .granted(let grant) = await state.requestFolderAccess() else { return XCTFail("expected a grant") }
        XCTAssertEqual(store.savedURLs, [outside])
        XCTAssertFalse(grant.id.contains("/"))
    }

    func testHomeRequestOpensAtHomeAndRejectsAnotherFolder() async {
        let documents = home.appendingPathComponent("Documents", isDirectory: true)
        let picker = RecordingFolderPicker(result: .selected(documents))
        let store = FakeFolderAccessStore()
        let state = AppState(folderAccessStore: store, folderPicker: picker, selectionResourceAccess: SelectionScopeRecorder())

        let result = await state.requestHomeAccess()

        XCTAssertEqual(picker.startDirectory, home)
        XCTAssertTrue(picker.message?.contains(home.path) == true)
        guard case .rejected(let message) = result else { return XCTFail("another folder must be explained") }
        XCTAssertTrue(message.contains("~/Documents"), message)
        XCTAssertEqual(store.removedIDs, ["grant-1"])
        XCTAssertTrue(state.folderAccessGrants.isEmpty)
    }

    func testHomeRequestKeepsTheHomeFolder() async {
        let store = FakeFolderAccessStore()
        let state = AppState(folderAccessStore: store, folderPicker: RecordingFolderPicker(result: .selected(home)),
                             selectionResourceAccess: SelectionScopeRecorder())
        guard case .granted(let grant) = await state.requestHomeAccess() else { return XCTFail("home must be kept") }
        XCTAssertEqual(state.homeGrant()?.id, grant.id)
        XCTAssertTrue(store.removedIDs.isEmpty)
    }

    func testHomeRequestLetsGoOfThePanelsOwnAccessSoMacOSAsksDuringOnboarding() async {
        // The panel's access to the folder the user picked counts as their consent, so macOS
        // would not ask about Desktop, Documents and Downloads until the next launch.
        let scope = SelectionScopeRecorder()
        let state = AppState(folderAccessStore: FakeFolderAccessStore(),
                             folderPicker: RecordingFolderPicker(result: .selected(home)), selectionResourceAccess: scope)
        guard case .granted = await state.requestHomeAccess() else { return XCTFail("home must be kept") }
        XCTAssertEqual(scope.stoppedURLs, [home, home])
        XCTAssertEqual(scope.startedURLs, [home])

        let other = SelectionScopeRecorder()
        let outside = URL(fileURLWithPath: "/Volumes/Fixture/Media", isDirectory: true)
        let picked = AppState(folderAccessStore: FakeFolderAccessStore(),
                              folderPicker: RecordingFolderPicker(result: .selected(outside)), selectionResourceAccess: other)
        guard case .granted = await picked.requestFolderAccess() else { return XCTFail("expected a grant") }
        XCTAssertEqual(other.stopCount, other.startCount, "any other pick keeps the panel's access")
    }

    func testPickingHomeFromAToolAlsoLetsMacOSAskNowNotMidScan() async {
        // After "Not Now" in onboarding, a tool's own picker is where the home folder is chosen.
        let scope = SelectionScopeRecorder()
        let checked = HomeCheckRecorder()
        let state = AppState(folderAccessStore: FakeFolderAccessStore(),
                             folderPicker: RecordingFolderPicker(result: .selected(home)), selectionResourceAccess: scope,
                             homePrivacyCheck: { checked.record($0) })
        guard case .granted(let grant) = await state.requestFolderAccess() else { return XCTFail("expected a grant") }
        XCTAssertEqual(state.homeGrant()?.id, grant.id)
        XCTAssertEqual(scope.stopCount, scope.startCount + 1, "the panel's own access is let go")
        XCTAssertEqual(checked.homes.count, 1, "Desktop, Documents and Downloads are opened right after the pick")
    }

    func testIsGrantedFollowsTheBaseGrant() async {
        let (state, _) = homeState()
        XCTAssertTrue(state.isGranted("h"))
        XCTAssertTrue(state.isGranted("h/Library"))
        XCTAssertFalse(state.isGranted("h/../x"))
        XCTAssertFalse(state.isGranted("other/Library"))
        await state.revokeFolderAccess(grantID: "h")
        XCTAssertFalse(state.isGranted("h/Library"))
    }

    func testDefaultFolderPerTool() {
        let (state, _) = homeState()
        for tool in [SidebarSection.largeOldFiles, .duplicates, .spaceLens, .malwareRemoval] {
            XCTAssertEqual(state.defaultFolder(for: tool)?.id, "h", "\(tool)")
        }
        XCTAssertEqual(state.defaultFolder(for: .similarImages)?.id, "h/Pictures")
        // Broken Preferences reads plists directly inside the folder: the home grant's Preferences.
        XCTAssertEqual(state.defaultFolder(for: .brokenPreferences)?.id, "h/Library/Preferences")
        XCTAssertNil(state.defaultFolder(for: .systemJunk))
        let noHome = AppState(folderAccessStore: FakeFolderAccessStore())
        XCTAssertNil(noHome.defaultFolder(for: .largeOldFiles))
    }

    func testFolderChoicesListHomeFirstAndKeepEveryOtherGrant() async {
        let others = (1...13).map { FolderAccessGrant(id: "g\($0)", displayName: "F\($0)", state: .granted) }
        let urls = Dictionary(uniqueKeysWithValues: others.map { ($0.id, home.appendingPathComponent("F/\($0.displayName)", isDirectory: true)) })
        let picked = home.appendingPathComponent("Work/Fixture", isDirectory: true)
        let (state, _) = homeState(extra: others, urls: urls, picker: FakeFolderPicker(nextResult: .selected(picked)))

        XCTAssertEqual(state.folderChoices(for: .largeOldFiles).map(\.id), ["h"] + others.map(\.id))
        XCTAssertEqual(state.folderChoices(for: .similarImages).map(\.id), ["h/Pictures", "h"] + others.map(\.id))
        XCTAssertEqual(state.folderChoices(for: .duplicates, selected: "h/Music").map(\.id).prefix(2), ["h", "h/Music"])

        _ = await state.requestFolderAccess()
        XCTAssertEqual(state.folderChoices(for: .largeOldFiles).map(\.id).prefix(2), ["h", "h/Work/Fixture"],
                       "a folder picked inside home stays in the menu without a bookmark")
        await state.revokeFolderAccess(grantID: "h")
        XCTAssertEqual(state.folderChoices(for: .largeOldFiles).map(\.id), others.map(\.id))
    }

    /// "Choose a smaller folder" replaces the current folder's bookmark; the home grant serves every
    /// tool, so a pick inside home becomes a location instead.
    func testReplacingTheHomeGrantNeverOverwritesIt() async {
        let smaller = home.appendingPathComponent("Pictures/Trip", isDirectory: true)
        let (state, store) = homeState(picker: FakeFolderPicker(nextResult: .selected(smaller)))
        let result = await state.requestFolderAccess(replacingGrantID: "h")
        XCTAssertEqual(result, .granted(FolderAccessGrant(id: "h/Pictures/Trip", displayName: "Trip", state: .granted)))
        XCTAssertTrue(store.replacements.isEmpty)
        XCTAssertEqual(state.homeGrant()?.id, "h")
    }

    /// Each protected folder is opened once so macOS asks now; refused ones are named, a
    /// missing one is not.
    func testBlockedFoldersReadsErrnoAndIgnoresMissing() {
        var opened: [String] = []
        let blocked = HomePrivacyCheck.blockedFolders(in: home) { url in
            opened.append(url.lastPathComponent)
            switch url.lastPathComponent {
            case "Desktop": return EPERM
            case "Documents": return ENOENT
            default: return 0
            }
        }
        XCTAssertEqual(opened, ["Desktop", "Documents", "Downloads"])
        XCTAssertEqual(blocked, [.desktop])
        XCTAssertEqual(HomePrivacyCheck.blockedFolders(in: home) { _ in EACCES }, ProtectedHomeFolder.allCases)
    }

    func testOnboardingAsksForTheHomeFolderBetweenPrivacyAndReady() {
        XCTAssertEqual(OnboardingStep.allCases, [.welcome, .privacy, .homeAccess, .ready])
    }

    /// A scan of home reaches all three protected folders; a folder in one of them reaches that
    /// one; a saved folder that is not the home grant reaches none.
    func testProtectedFoldersAScanReaches() {
        XCTAssertEqual(ProtectedHomeFolder.reached(by: "h", homeID: "h"), ProtectedHomeFolder.allCases)
        XCTAssertEqual(ProtectedHomeFolder.reached(by: "h/Downloads", homeID: "h"), [.downloads])
        XCTAssertEqual(ProtectedHomeFolder.reached(by: "h/Documents/Work", homeID: "h"), [.documents])
        XCTAssertEqual(ProtectedHomeFolder.reached(by: "h/Pictures", homeID: "h"), [])
        XCTAssertEqual(ProtectedHomeFolder.reached(by: "h/DocumentsOld", homeID: "h"), [])
        XCTAssertEqual(ProtectedHomeFolder.reached(by: "other", homeID: "h"), [])
        XCTAssertEqual(ProtectedHomeFolder.reached(by: "h", homeID: nil), [])
    }

    /// Folders macOS guards are said on their own line, never as a gap in coverage.
    func testConsentGuardedFoldersAreTheirOwnLineNotAGap() {
        let coverage = FfiStorageCoverage(terminal: .completed, issueReasons: [], reviewedEntries: 10,
                                          unavailableEntries: 0, skippedEntries: 0, consentGuardedEntries: 2)
        let presentation = StorageCoveragePresentation(coverage: coverage)
        XCTAssertTrue(presentation.claimsCompleteCoverage)
        XCTAssertTrue(presentation.isVisible)
    }

    func testReviewAccessChangedFollowsTheBaseGrant() {
        let granted = FolderAccessGrant(id: "g", displayName: "home", state: .granted)
        XCTAssertTrue(FolderAccessGrant.reviewAccessChanged(id: "g/Library", from: [granted], to: []))
        XCTAssertFalse(FolderAccessGrant.reviewAccessChanged(id: "g/Library", from: [granted], to: [granted]))
    }
}
