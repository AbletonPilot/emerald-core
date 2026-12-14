import Foundation

struct FoundationSecurityScopedBookmarkCodec: SecurityScopedBookmarkCoding {
    func createBookmark(for url: URL) throws -> Data {
        do {
            return try url.bookmarkData(
                options: [.withSecurityScope],
                includingResourceValuesForKeys: nil,
                relativeTo: nil
            )
        } catch {
            throw FileAccessError.unavailable
        }
    }

    func resolveBookmark(_ data: Data) throws -> BookmarkResolution {
        var isStale = false
        do {
            let url = try URL(
                resolvingBookmarkData: data,
                options: [.withSecurityScope, .withoutUI],
                relativeTo: nil,
                bookmarkDataIsStale: &isStale
            )
            return BookmarkResolution(url: url, isStale: isStale)
        } catch {
            throw FileAccessError.unavailable
        }
    }
}

/// Debug test processes run as `com.emeraldcore.app`, so `UserDefaults.standard` there can be
/// the app's real store of the user's saved folders.
/// Unit-test hosts and XCUITest launches keep those records in memory instead; test-owned
/// `uiTest.` keys still persist. Release builds never isolate.
enum TestProcessIsolation {
    static func keepsInMemory(_ defaults: UserDefaults, key: String) -> Bool {
        #if DEBUG
        return isTestProcess && defaults === UserDefaults.standard && !key.hasPrefix("uiTest.")
        #else
        return false
        #endif
    }

    /// Where the main window's `@AppStorage` lives: a test-only suite in test processes,
    /// so a UI test that clicks a remembered choice never changes what the user's app shows.
    static var appStorage: UserDefaults { appStorage(isTestProcess: isActive) }

    static func appStorage(isTestProcess: Bool) -> UserDefaults {
        guard isTestProcess else { return .standard }
        // A constant name that is neither the bundle ID nor the global domain, so it always opens.
        return UserDefaults(suiteName: "com.emeraldcore.app.tests")!
    }

    /// Rust keeps Cleanup History, the activity log and the exclusion list in its data folder:
    /// a test process gets its own, so tests never read or add to the user's.
    static func isolateEngineData() {
        guard isActive else { return }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("EmeraldCoreTestData", isDirectory: true)
        setenv("EMERALD_DATA_DIR", folder.path, 0)
    }

    /// Test processes never change system state such as the login items.
    static var isolatesSystemState: Bool { isActive }

    /// Test processes keep window, split-view and folder-panel state out of the user's preferences.
    static var keepsWindowStateOutOfPreferences: Bool { isActive }

    /// A test process opens the real folder panel (which shows the user's folders and records
    /// where it was) only for the real-picker integration tests; elsewhere it answers Cancel.
    static var blocksRealFolderPanel: Bool {
        isActive && !allowsRealFolderPanel(arguments: ProcessInfo.processInfo.arguments)
    }

    static func allowsRealFolderPanel(arguments: [String],
                                      environment: [String: String] = ProcessInfo.processInfo.environment) -> Bool {
        arguments.contains { ($0.hasPrefix("-uiTestReal") && $0.hasSuffix("Integration")) || $0 == "-uiVerifyU3RelatedFixture" }
            || readOnlyVerification(environment)
    }

    /// Read-only verification against real folders the user picks (DEBUG): the real panel
    /// opens, and the picked folders persist across its launches in a list of their own,
    /// never in the app's real one.
    static func readOnlyVerification(_ environment: [String: String] = ProcessInfo.processInfo.environment) -> Bool {
        #if DEBUG
        return ReadOnlyVerification.isRequested(environment)
        #else
        return false
        #endif
    }

    static let readOnlyVerificationSuite = "com.emeraldcore.app.readonly-verification"

    /// AppKit records the open panel's last folder and size in the app's own preferences.
    /// A real-picker test takes a snapshot before the panel and puts it back afterwards.
    static let panelStateKeyPrefixes = ["NSOSP", "NSNav", "NSWindow Frame GoToSheet", "NSWindow Frame NSNavPanel"]

    /// Only the domain's own stored values, never ones read from the global domain.
    static func panelStateSnapshot(in defaults: UserDefaults = .standard,
                                   domain: String = Bundle.main.bundleIdentifier ?? "") -> [String: Any] {
        (defaults.persistentDomain(forName: domain) ?? [:])
            .filter { key, _ in panelStateKeyPrefixes.contains { key.hasPrefix($0) } }
    }

    static func restorePanelState(_ snapshot: [String: Any], in defaults: UserDefaults = .standard,
                                  domain: String = Bundle.main.bundleIdentifier ?? "") {
        let current = panelStateSnapshot(in: defaults, domain: domain)
        for key in current.keys where snapshot[key] == nil {
            defaults.removeObject(forKey: key)
        }
        for (key, value) in snapshot where !(current[key].map { ($0 as AnyObject).isEqual(value) } ?? false) {
            defaults.set(value, forKey: key)
        }
    }

    /// Registry lock files: test processes keep theirs out of the app's Application Support.
    static var registryLockDirectory: URL {
        let base = isActive
            ? FileManager.default.temporaryDirectory
            : FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        return base.appendingPathComponent("BookmarkRegistryLocks", isDirectory: true)
    }

    private static var isActive: Bool {
        #if DEBUG
        return isTestProcess
        #else
        return false
        #endif
    }

    #if DEBUG
    private static let isTestProcess = detectsTestProcess(
        environment: ProcessInfo.processInfo.environment,
        arguments: ProcessInfo.processInfo.arguments
    )

    static func detectsTestProcess(environment: [String: String], arguments: [String]) -> Bool {
        environment["XCInjectBundleInto"] != nil
            || environment["XCTestConfigurationFilePath"] != nil
            || arguments.contains("-uiTestIsolatedUserRecords")
    }
    #endif
}

final class UserDefaultsBookmarkRegistryPersistence: BookmarkRegistryPersisting, @unchecked Sendable {
    /// Nil while `TestProcessIsolation` keeps this registry in `memory`.
    private let defaults: UserDefaults?
    private let storageKey: String
    private let lock = NSLock()
    private var memory: Data?
    /// Nil while in memory: nothing outside this process can reach the registry.
    private let lockFileURL: URL?

    init(
        defaults: UserDefaults = .standard,
        storageKey: String = "appStore.securityScopedFolderBookmarks.v1",
        lockDirectory: URL? = nil
    ) {
        let inMemory = TestProcessIsolation.keepsInMemory(defaults, key: storageKey)
        let verification = inMemory && TestProcessIsolation.readOnlyVerification()
            ? UserDefaults(suiteName: TestProcessIsolation.readOnlyVerificationSuite) : nil
        self.defaults = verification ?? (inMemory ? nil : defaults)
        self.storageKey = storageKey
        self.lockFileURL = inMemory && verification == nil ? nil
            : (lockDirectory ?? TestProcessIsolation.registryLockDirectory).appendingPathComponent("\(storageKey).lock")
    }

    /// Every process using this container (e.g. a second app instance) takes the same file lock,
    /// so one process's load-modify-save can't undo another's revoke or drop its new grant.
    /// Fails closed when the lock can't be taken.
    func coordinated<T>(_ body: () throws -> T) throws -> T {
        guard let lockFileURL else { return try body() }
        try? FileManager.default.createDirectory(
            at: lockFileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        let descriptor = open(lockFileURL.path, O_RDWR | O_CREAT | O_CLOEXEC, 0o600)
        guard descriptor >= 0 else { throw FileAccessError.persistenceFailure }
        defer { close(descriptor) }  // closing releases the lock
        while flock(descriptor, LOCK_EX) != 0 {
            guard errno == EINTR else { throw FileAccessError.persistenceFailure }
        }
        return try body()
    }

    func loadRegistryData() throws -> Data? {
        lock.withLock { defaults?.data(forKey: storageKey) ?? memory }
    }

    func saveRegistryData(_ data: Data?) throws {
        lock.withLock {
            guard let defaults else {
                memory = data
                return
            }
            if let data {
                defaults.set(data, forKey: storageKey)
            } else {
                defaults.removeObject(forKey: storageKey)
            }
        }
    }
}

final class SecurityScopedBookmarkStore: PersistentFileAccessStore, @unchecked Sendable {
    private struct StoredGrant: Codable, Equatable {
        let id: String
        let displayName: String
        let bookmarkData: Data
    }

    private struct Registry: Codable, Equatable {
        static let currentSchema = 1

        let schema: Int
        var grants: [StoredGrant]
    }

    private let persistence: any BookmarkRegistryPersisting
    private let codec: any SecurityScopedBookmarkCoding
    // Shared by every instance: views and services each build their own store over the one
    // registry, and per-instance locks let one store's renewal save undo another's revoke.
    private static let lock = NSLock()

    init(
        persistence: any BookmarkRegistryPersisting = UserDefaultsBookmarkRegistryPersistence(),
        codec: any SecurityScopedBookmarkCoding = FoundationSecurityScopedBookmarkCodec()
    ) {
        self.persistence = persistence
        self.codec = codec
    }

    func saveBookmark(for url: URL) throws -> FolderAccessGrant {
        guard url.isFileURL else { throw FileAccessError.unavailable }
        let bookmarkData = try normalizedError { try codec.createBookmark(for: url) }
        let displayName = url.lastPathComponent.isEmpty ? "Selected Folder" : url.lastPathComponent
        let stored = StoredGrant(
            id: UUID().uuidString.lowercased(),
            displayName: displayName,
            bookmarkData: bookmarkData
        )

        try exclusively {
            var registry = try loadRegistryUnlocked()
            registry.grants.append(stored)
            try saveRegistryUnlocked(registry)
        }
        return FolderAccessGrant(id: stored.id, displayName: displayName, state: .granted)
    }

    func replaceBookmark(for grantID: String, with url: URL) throws -> FolderAccessGrant {
        guard url.isFileURL else { throw FileAccessError.unavailable }
        let bookmarkData = try normalizedError { try codec.createBookmark(for: url) }
        let displayName = url.lastPathComponent.isEmpty ? "Selected Folder" : url.lastPathComponent

        try exclusively {
            var registry = try loadRegistryUnlocked()
            guard let index = registry.grants.firstIndex(where: { $0.id == grantID }) else {
                throw FileAccessError.grantNotFound
            }
            registry.grants[index] = StoredGrant(
                id: grantID,
                displayName: displayName,
                bookmarkData: bookmarkData
            )
            try saveRegistryUnlocked(registry)
        }
        return FolderAccessGrant(id: grantID, displayName: displayName, state: .granted)
    }

    func resolveBookmark(for grantID: String) throws -> ResolvedFolderAccess {
        try exclusively {
            var registry = try loadRegistryUnlocked()
            guard let index = registry.grants.firstIndex(where: { $0.id == grantID }) else {
                throw FileAccessError.grantNotFound
            }
            let stored = registry.grants[index]
            let resolution = try normalizedError {
                try codec.resolveBookmark(stored.bookmarkData)
            }

            guard resolution.isStale else {
                return ResolvedFolderAccess(
                    grant: FolderAccessGrant(
                        id: stored.id,
                        displayName: stored.displayName,
                        state: .granted
                    ),
                    url: resolution.url,
                    wasRenewed: false
                )
            }

            let renewedData: Data
            do {
                renewedData = try codec.createBookmark(for: resolution.url)
            } catch {
                throw FileAccessError.staleBookmark
            }
            let renewedDisplayName = resolution.url.lastPathComponent.isEmpty
                ? "Selected Folder"
                : resolution.url.lastPathComponent
            registry.grants[index] = StoredGrant(
                id: stored.id,
                displayName: renewedDisplayName,
                bookmarkData: renewedData
            )
            do {
                try saveRegistryUnlocked(registry)
            } catch {
                throw FileAccessError.staleBookmark
            }
            return ResolvedFolderAccess(
                grant: FolderAccessGrant(
                    id: stored.id,
                    displayName: renewedDisplayName,
                    state: .granted
                ),
                url: resolution.url,
                wasRenewed: true
            )
        }
    }

    func accessState(for grantID: String) -> AccessState {
        do {
            _ = try resolveBookmark(for: grantID)
            return .granted
        } catch FileAccessError.grantNotFound {
            return .notRequested
        } catch FileAccessError.denied {
            return .denied
        } catch FileAccessError.staleBookmark {
            return .staleBookmark
        } catch {
            return .unavailable
        }
    }

    func listGrants() throws -> [FolderAccessGrant] {
        let stored = try exclusively { try loadRegistryUnlocked().grants }
        return stored.map { item in
            FolderAccessGrant(
                id: item.id,
                displayName: item.displayName,
                state: accessState(for: item.id)
            )
        }
    }

    func removeBookmark(for grantID: String) throws {
        try exclusively {
            var registry = try loadRegistryUnlocked()
            guard registry.grants.contains(where: { $0.id == grantID }) else {
                throw FileAccessError.grantNotFound
            }
            registry.grants.removeAll { $0.id == grantID }
            try saveRegistryUnlocked(registry)
        }
    }

    /// One registry read-modify-write, serialized across this process's stores and, through
    /// the persistence, across processes sharing the registry.
    private func exclusively<T>(_ body: () throws -> T) throws -> T {
        try Self.lock.withLock { try persistence.coordinated(body) }
    }

    private func loadRegistryUnlocked() throws -> Registry {
        let data: Data?
        do {
            data = try persistence.loadRegistryData()
        } catch {
            throw FileAccessError.persistenceFailure
        }
        guard let data else {
            return Registry(schema: Registry.currentSchema, grants: [])
        }
        do {
            let registry = try JSONDecoder().decode(Registry.self, from: data)
            guard registry.schema == Registry.currentSchema else {
                throw FileAccessError.persistenceFailure
            }
            return registry
        } catch let error as FileAccessError {
            throw error
        } catch {
            throw FileAccessError.persistenceFailure
        }
    }

    private func saveRegistryUnlocked(_ registry: Registry) throws {
        do {
            if registry.grants.isEmpty {
                try persistence.saveRegistryData(nil)
                return
            }
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys]
            try persistence.saveRegistryData(try encoder.encode(registry))
        } catch {
            throw FileAccessError.persistenceFailure
        }
    }

    private func normalizedError<T>(_ operation: () throws -> T) throws -> T {
        do {
            return try operation()
        } catch let error as FileAccessError {
            throw error
        } catch {
            throw FileAccessError.unavailable
        }
    }
}
