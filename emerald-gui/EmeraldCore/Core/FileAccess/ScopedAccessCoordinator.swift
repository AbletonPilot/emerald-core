import Foundation

protocol SecurityScopedResourceAccessing: Sendable {
    func startAccessing(_ url: URL) -> Bool
    func stopAccessing(_ url: URL)
}

struct FoundationSecurityScopedResourceAccess: SecurityScopedResourceAccessing {
    func startAccessing(_ url: URL) -> Bool {
        url.startAccessingSecurityScopedResource()
    }

    func stopAccessing(_ url: URL) {
        url.stopAccessingSecurityScopedResource()
    }
}

/// One independently releasable claim on a security-scoped root. Retained
/// claims share only the root access count; each invocation owns and releases
/// its own claim exactly once.
final class SecurityScopedAccessLease: @unchecked Sendable {
    private final class State: @unchecked Sendable {
        private let lock = NSLock()
        private let url: URL
        private let resourceAccess: any SecurityScopedResourceAccessing
        private var claims = 1
        private var stopped = false

        init(url: URL, resourceAccess: any SecurityScopedResourceAccessing) {
            self.url = url
            self.resourceAccess = resourceAccess
        }

        func retain() -> Bool {
            lock.withLock {
                guard !stopped, claims > 0 else { return false }
                claims += 1
                return true
            }
        }

        func release() {
            let shouldStop = lock.withLock {
                guard !stopped, claims > 0 else { return false }
                claims -= 1
                guard claims == 0 else { return false }
                stopped = true
                return true
            }
            if shouldStop {
                resourceAccess.stopAccessing(url)
            }
        }
    }

    private let lock = NSLock()
    private let state: State
    private var released = false

    private init(state: State) {
        self.state = state
    }

    static func start(
        url: URL,
        resourceAccess: any SecurityScopedResourceAccessing
    ) -> SecurityScopedAccessLease? {
        guard resourceAccess.startAccessing(url) else { return nil }
        return SecurityScopedAccessLease(
            state: State(url: url, resourceAccess: resourceAccess)
        )
    }

    func retained() -> SecurityScopedAccessLease? {
        lock.withLock {
            guard !released, state.retain() else { return nil }
            return SecurityScopedAccessLease(state: state)
        }
    }

    func release() {
        let shouldRelease = lock.withLock {
            guard !released else { return false }
            released = true
            return true
        }
        if shouldRelease {
            state.release()
        }
    }

    deinit {
        release()
    }
}

/// Runs one asynchronous operation while its restored security scope remains
/// active. `defer` is deliberately inside this boundary so callers cannot
/// forget to stop access on cancellation or error paths.
final class ScopedAccessCoordinator: Sendable {
    private let store: any PersistentFileAccessStore
    private let resourceAccess: any SecurityScopedResourceAccessing
    private let beforeHomeScan: @Sendable (URL) -> Void

    init(
        store: any PersistentFileAccessStore,
        resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
        beforeHomeScan: @escaping @Sendable (URL) -> Void = ScopedAccessCoordinator.opensProtectedHomeFolders
    ) {
        self.store = store
        self.resourceAccess = resourceAccess
        self.beforeHomeScan = beforeHomeScan
    }

    /// Opens Desktop, Documents and Downloads once, so macOS asks before a home-wide scan starts
    /// rather than in the middle of it. A unit test host never touches them: no one is there to answer.
    static let opensProtectedHomeFolders: @Sendable (URL) -> Void = { home in
        #if DEBUG
        guard ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] == nil else { return }
        #endif
        _ = HomePrivacyCheck.blockedFolders(in: home)
    }

    private func askMacOSFirstIfHome(_ url: URL) {
        let path = url.resolvingSymlinksInPath().standardizedFileURL.path
        if path == FileManager.userHomeDirectory.resolvingSymlinksInPath().standardizedFileURL.path {
            beforeHomeScan(url)
        }
    }

    func withAccess<T: Sendable>(
        grantID: String,
        operation: @Sendable (URL) async throws -> T
    ) async throws -> T {
        try Task.checkCancellation()
        let (lease, url) = try startLease(for: grantID)
        defer { lease.release() }
        return try await operation(url)
    }

    /// Starts the saved folder's scope; a location inside it ("<grant id>/<path>") works in
    /// that sub-folder under the saved folder's scope.
    private func startLease(for locationID: String) throws -> (SecurityScopedAccessLease, URL) {
        guard let (grantID, inside) = FolderAccessGrant.splitLocationID(locationID) else {
            throw FileAccessError.unavailable
        }
        let resolved = try store.resolveBookmark(for: grantID)
        try Task.checkCancellation()
        guard let lease = SecurityScopedAccessLease.start(
            url: resolved.url,
            resourceAccess: resourceAccess
        ) else {
            throw FileAccessError.denied
        }
        return (lease, inside.map { resolved.url.appendingPathComponent($0, isDirectory: true) } ?? resolved.url)
    }

    func withRegisteredAccessLease<T: Sendable>(
        grantID: String,
        registrar: any SelectedRootAuthorityRegistering,
        operation: @Sendable (
            SelectedRootAuthorityGrant,
            SecurityScopedAccessLease
        ) async throws -> T
    ) async throws -> T {
        try Task.checkCancellation()
        let (lease, url) = try startLease(for: grantID)
        defer { lease.release() }
        askMacOSFirstIfHome(url)
        let authority: SelectedRootAuthorityGrant
        do {
            authority = try await registrar.registerSelectedRoot(scopedURL: url)
        } catch {
            if let normalized = FileAccessError.selectedRootError(error) {
                throw normalized
            }
            throw error
        }
        defer { registrar.revokeSelectedRoot(authorityID: authority.authorityID) }
        try Task.checkCancellation()
        return try await operation(authority, lease)
    }

    /// Resolves and activates a persisted bookmark, registers the selected
    /// directory with Rust, and guarantees both authorities are released in
    /// reverse order on success, error, or task cancellation.
    func withRegisteredAccess<T: Sendable>(
        grantID: String,
        registrar: any SelectedRootAuthorityRegistering,
        operation: @Sendable (SelectedRootAuthorityGrant) async throws -> T
    ) async throws -> T {
        try await withAccess(grantID: grantID) { scopedURL in
            askMacOSFirstIfHome(scopedURL)
            let authority: SelectedRootAuthorityGrant
            do {
                authority = try await registrar.registerSelectedRoot(scopedURL: scopedURL)
            } catch {
                if let normalized = FileAccessError.selectedRootError(error) {
                    throw normalized
                }
                throw error
            }
            defer { registrar.revokeSelectedRoot(authorityID: authority.authorityID) }
            try Task.checkCancellation()
            return try await operation(authority)
        }
    }
}
