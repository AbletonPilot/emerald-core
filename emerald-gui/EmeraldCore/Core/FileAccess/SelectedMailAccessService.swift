import Foundation
@preconcurrency import EmeraldRustFFI

protocol MailTaskService: Sendable {
    func scanMailSelectedRoot(authorityId: String, scope: FfiMailScanScope, minSizeMib: UInt64,
                              callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSelectedMailReview
    func cleanupMailSelectedRoot(authorityId: String, reviewId: String, candidateIds: [String],
                                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult
}

protocol SelectedMailAccessService: Sendable {
    func scan(grantID: String, scope: FfiMailScanScope, minSizeMib: UInt64,
              callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSelectedMailReview
    func cleanup(grantID: String, reviewID: String, candidateIDs: [String],
                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult
}

final class LiveSelectedMailAccessService: SelectedMailAccessService, Sendable {
    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering
    private let engine: any MailTaskService

    init(store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
         resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
         registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared,
         engine: any MailTaskService = EmeraldBridge.shared) {
        coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
        self.engine = engine
    }

    func scan(grantID: String, scope: FfiMailScanScope, minSizeMib: UInt64,
              callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSelectedMailReview {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.scanMailSelectedRoot(
                authorityId: authority.authorityID,
                scope: scope,
                minSizeMib: minSizeMib,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }

    func cleanup(grantID: String, reviewID: String, candidateIDs: [String],
                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            guard !authority.isReadOnly else { throw FileAccessError.readOnlyVolume }
            return try await engine.cleanupMailSelectedRoot(
                authorityId: authority.authorityID,
                reviewId: reviewID,
                candidateIds: candidateIDs,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }
}

#if DEBUG
enum MailRealIntegrationEnvironment {
    static let launchArgument = "-uiTestRealMailIntegration"
    static let storageKey = "uiTest.realMail.securityScopedBookmarks.v1"
    static let roleStorageKey = "uiTest.realMail.accessRoles.v1"
    static let directStorageKey = "uiTest.realMail.downloadGrants.v1"

    static func makeBookmarkStore(defaults: UserDefaults = .standard) -> SecurityScopedBookmarkStore {
        SecurityScopedBookmarkStore(
            persistence: UserDefaultsBookmarkRegistryPersistence(defaults: defaults, storageKey: storageKey)
        )
    }

    @MainActor
    static func makeFolderPicker(arguments: [String] = ProcessInfo.processInfo.arguments) -> OpenPanelFolderPicker {
        guard let index = arguments.firstIndex(of: "-uiTestRealMailFolderPath"),
              arguments.indices.contains(index + 1),
              !arguments[index + 1].isEmpty else { return OpenPanelFolderPicker() }
        return OpenPanelFolderPicker(initialDirectoryURL: URL(fileURLWithPath: arguments[index + 1], isDirectory: true))
    }
}
#endif
