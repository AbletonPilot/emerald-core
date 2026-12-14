#if DEBUG
import Foundation

/// Shared configuration for the real-service System Junk UI gate. AppState
/// and SystemJunkViewModel intentionally create separate store objects, just
/// like production, but both must address the same isolated bookmark registry.
enum SystemJunkRealIntegrationEnvironment {
    static let launchArgument = "-uiTestRealSystemJunkIntegration"
    static let selectedLibraryPathArgument = "-uiTestRealSystemJunkLibraryPath"
    static let preserveGrantLaunchArgument = "-uiTestPreserveRealSystemJunkGrant"
    static let storageKey = "uiTest.realSystemJunk.securityScopedBookmarks.v1"

    static func makeBookmarkStore(
        defaults: UserDefaults = .standard
    ) -> SecurityScopedBookmarkStore {
        SecurityScopedBookmarkStore(
            persistence: UserDefaultsBookmarkRegistryPersistence(
                defaults: defaults,
                storageKey: storageKey
            )
        )
    }

    @MainActor
    static func makeFolderPicker(
        arguments: [String] = ProcessInfo.processInfo.arguments
    ) -> OpenPanelFolderPicker {
        guard let argumentIndex = arguments.firstIndex(of: selectedLibraryPathArgument),
              arguments.indices.contains(argumentIndex + 1) else {
            return OpenPanelFolderPicker()
        }
        let path = arguments[argumentIndex + 1]
        guard !path.isEmpty else { return OpenPanelFolderPicker() }
        return OpenPanelFolderPicker(
            initialDirectoryURL: URL(fileURLWithPath: path, isDirectory: true)
        )
    }

}

/// Isolated bookmark registry for the production-stack Malware UI gate. The
/// picker, bookmark codec, selected-root authority, Rust scanner, and Rust
/// quarantine implementation remain real; only the persistence key is kept
/// separate from the user's saved grants.
enum MalwareRealIntegrationEnvironment {
    static let launchArgument = "-uiTestRealMalwareIntegration"
    static let selectedFolderPathArgument = "-uiTestRealMalwareFolderPath"
    static let storageKey = "uiTest.realMalware.securityScopedBookmarks.v1"

    static func makeBookmarkStore(
        defaults: UserDefaults = .standard
    ) -> SecurityScopedBookmarkStore {
        SecurityScopedBookmarkStore(
            persistence: UserDefaultsBookmarkRegistryPersistence(
                defaults: defaults,
                storageKey: storageKey
            )
        )
    }

    @MainActor
    static func makeFolderPicker(
        arguments: [String] = ProcessInfo.processInfo.arguments
    ) -> OpenPanelFolderPicker {
        guard let argumentIndex = arguments.firstIndex(of: selectedFolderPathArgument),
              arguments.indices.contains(argumentIndex + 1) else {
            return OpenPanelFolderPicker()
        }
        let path = arguments[argumentIndex + 1]
        guard !path.isEmpty else { return OpenPanelFolderPicker() }
        return OpenPanelFolderPicker(
            initialDirectoryURL: URL(fileURLWithPath: path, isDirectory: true)
        )
    }
}

/// Isolated bookmark registry for the read-only production-stack Storage UI
/// gate. Native picker, bookmark creation/restoration, Rust analysis, Quick
/// Look, and Finder remain the shipping implementations.
enum StorageRealIntegrationEnvironment {
    static let launchArgument = "-uiTestRealStorageIntegration"
    static let selectedFolderPathArgument = "-uiTestRealStorageFolderPath"
    static let storageKey = "uiTest.realStorage.securityScopedBookmarks.v1"

    static func makeBookmarkStore(
        defaults: UserDefaults = .standard
    ) -> SecurityScopedBookmarkStore {
        SecurityScopedBookmarkStore(
            persistence: UserDefaultsBookmarkRegistryPersistence(
                defaults: defaults,
                storageKey: storageKey
            )
        )
    }

    @MainActor
    static func makeFolderPicker(
        arguments: [String] = ProcessInfo.processInfo.arguments
    ) -> OpenPanelFolderPicker {
        guard let argumentIndex = arguments.firstIndex(of: selectedFolderPathArgument),
              arguments.indices.contains(argumentIndex + 1) else {
            return OpenPanelFolderPicker()
        }
        let path = arguments[argumentIndex + 1]
        guard !path.isEmpty else { return OpenPanelFolderPicker() }
        return OpenPanelFolderPicker(
            initialDirectoryURL: URL(fileURLWithPath: path, isDirectory: true)
        )
    }
}

/// Isolated bookmark registry for the production-stack Duplicates UI gate.
/// The native picker, security-scoped bookmark, Rust staged hash scanner, and
/// recoverable Trash mutation remain the shipping implementations.
enum DuplicatesRealIntegrationEnvironment {
    static let launchArgument = "-uiTestRealDuplicatesIntegration"
    static let selectedFolderPathArgument = "-uiTestRealDuplicatesFolderPath"
    static let storageKey = "uiTest.realDuplicates.securityScopedBookmarks.v1"

    static func makeBookmarkStore(
        defaults: UserDefaults = .standard
    ) -> SecurityScopedBookmarkStore {
        SecurityScopedBookmarkStore(
            persistence: UserDefaultsBookmarkRegistryPersistence(
                defaults: defaults,
                storageKey: storageKey
            )
        )
    }

    @MainActor
    static func makeFolderPicker(
        arguments: [String] = ProcessInfo.processInfo.arguments
    ) -> OpenPanelFolderPicker {
        guard let argumentIndex = arguments.firstIndex(of: selectedFolderPathArgument),
              arguments.indices.contains(argumentIndex + 1) else {
            return OpenPanelFolderPicker()
        }
        let path = arguments[argumentIndex + 1]
        guard !path.isEmpty else { return OpenPanelFolderPicker() }
        return OpenPanelFolderPicker(
            initialDirectoryURL: URL(fileURLWithPath: path, isDirectory: true)
        )
    }
}

/// Isolated bookmark registry for the production-stack Similar Images gate.
/// The native picker, security-scoped bookmark, Rust perceptual-hash scanner,
/// opaque review candidates, and recoverable Trash implementation remain the
/// shipping implementations; only the bookmark key and selected test folder
/// are isolated from the developer's saved production grants.
enum SimilarImagesRealIntegrationEnvironment {
    static let launchArgument = "-uiTestRealSimilarImagesIntegration"
    static let selectedFolderPathArgument = "-uiTestRealSimilarImagesFolderPath"
    static let preserveGrantLaunchArgument = "-uiTestPreserveRealSimilarImagesGrant"
    static let storageKey = "uiTest.realSimilarImages.securityScopedBookmarks.v1"

    /// Only AppDelegate prepares a test launch. Creating a VM's store must
    /// never clear the registry AppState has already restored.
    static func prepareForLaunch(
        defaults: UserDefaults = .standard,
        arguments: [String] = ProcessInfo.processInfo.arguments
    ) {
        guard arguments.contains(launchArgument),
              !arguments.contains(preserveGrantLaunchArgument) else { return }
        defaults.removeObject(forKey: storageKey)
    }

    static func makeBookmarkStore(
        defaults: UserDefaults = .standard
    ) -> SecurityScopedBookmarkStore {
        SecurityScopedBookmarkStore(
            persistence: UserDefaultsBookmarkRegistryPersistence(
                defaults: defaults,
                storageKey: storageKey
            )
        )
    }

    @MainActor
    static func makeFolderPicker(
        arguments: [String] = ProcessInfo.processInfo.arguments
    ) -> OpenPanelFolderPicker {
        guard let argumentIndex = arguments.firstIndex(of: selectedFolderPathArgument),
              arguments.indices.contains(argumentIndex + 1) else {
            return OpenPanelFolderPicker()
        }
        let path = arguments[argumentIndex + 1]
        guard !path.isEmpty else { return OpenPanelFolderPicker() }
        return OpenPanelFolderPicker(
            initialDirectoryURL: URL(fileURLWithPath: path, isDirectory: true)
        )
    }
}

/// Deterministic folder-picker environment for the System Junk UI journey.
/// It starts with no grant, then models one explicit Library selection without
/// persisting a real bookmark or touching the developer's filesystem.
@MainActor
enum SystemJunkUITestAccessEnvironment {
    static func makeAppStateIfEnabled() -> AppState? {
        guard UserDefaults.standard.bool(forKey: "uiTestSystemJunkFixture") else {
            return nil
        }
        return AppState(
            productBuildMode: .development,
            folderAccessStore: SystemJunkUITestAccessStore(),
            folderPicker: SystemJunkUITestFolderPicker(),
            selectionResourceAccess: SystemJunkUITestResourceAccess()
        )
    }
}

private struct SystemJunkUITestFolderPicker: FolderSelectionProviding {
    func selectFolder() async -> FolderSelectionOutcome {
        .selected(URL(fileURLWithPath: "/fixture/Library", isDirectory: true))
    }
}

private struct SystemJunkUITestResourceAccess: SecurityScopedResourceAccessing {
    func startAccessing(_ url: URL) -> Bool { true }
    func stopAccessing(_ url: URL) {}
}

private final class SystemJunkUITestAccessStore: PersistentFileAccessStore, @unchecked Sendable {
    private let lock = NSLock()
    private var selectedURL: URL?
    private var grant: FolderAccessGrant?

    func saveBookmark(for url: URL) throws -> FolderAccessGrant {
        lock.withLock {
            let saved = FolderAccessGrant(
                id: "fixture-library-grant",
                displayName: url.lastPathComponent,
                state: .granted
            )
            selectedURL = url
            grant = saved
            return saved
        }
    }

    func replaceBookmark(for grantID: String, with url: URL) throws -> FolderAccessGrant {
        try lock.withLock {
            guard grant?.id == grantID else { throw FileAccessError.grantNotFound }
            let replacement = FolderAccessGrant(
                id: grantID,
                displayName: url.lastPathComponent,
                state: .granted
            )
            selectedURL = url
            grant = replacement
            return replacement
        }
    }

    func resolveBookmark(for grantID: String) throws -> ResolvedFolderAccess {
        try lock.withLock {
            guard let grant, grant.id == grantID, let selectedURL else {
                throw FileAccessError.grantNotFound
            }
            return ResolvedFolderAccess(grant: grant, url: selectedURL, wasRenewed: false)
        }
    }

    func accessState(for grantID: String) -> AccessState {
        lock.withLock { grant?.id == grantID ? .granted : .notRequested }
    }

    func listGrants() throws -> [FolderAccessGrant] {
        lock.withLock { grant.map { [$0] } ?? [] }
    }

    func removeBookmark(for grantID: String) throws {
        try lock.withLock {
            guard grant?.id == grantID else { throw FileAccessError.grantNotFound }
            grant = nil
            selectedURL = nil
        }
    }
}
#endif
