import Foundation
@preconcurrency import EmeraldRustFFI

protocol DevJunkTaskService: Sendable {
    func scanDevJunkSelectedRoot(authorityId: String, externalCategory: String?, callback: FfiProgressCallback,
                                 cancelToken: CancellationToken) async throws -> FfiSelectedDevJunkReview
    func cleanupDevJunkSelectedRoot(authorityId: String, reviewId: String, candidateIds: [String],
                                    trashCandidateIds: [String], callback: FfiProgressCallback,
                                    cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult
    func reviewDevProjectArtifactsSelectedRoot(authorityId: String, artifactPaths: [String], callback: FfiProgressCallback,
                                               cancelToken: CancellationToken) async throws -> FfiDevProjectReview
}

protocol SelectedDevJunkAccessService: Sendable {
    func scan(grantID: String, externalCategory: String?, callback: FfiProgressCallback,
              cancelToken: CancellationToken) async throws -> FfiSelectedDevJunkReview
    /// Caches in `candidateIDs` are deleted at once; `trashCandidateIDs` ("Check first") go to the Trash.
    func cleanup(grantID: String, reviewID: String, candidateIDs: [String], trashCandidateIDs: [String],
                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult
}

final class LiveSelectedDevJunkAccessService: SelectedDevJunkAccessService, Sendable {
    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering
    private let engine: any DevJunkTaskService

    init(store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
         resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
         registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared,
         engine: any DevJunkTaskService = EmeraldBridge.shared) {
        coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
        self.engine = engine
    }

    func scan(grantID: String, externalCategory: String?, callback: FfiProgressCallback,
              cancelToken: CancellationToken) async throws -> FfiSelectedDevJunkReview {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.scanDevJunkSelectedRoot(authorityId: authority.authorityID,
                externalCategory: externalCategory, callback: callback, cancelToken: cancelToken)
        }
    }

    func cleanup(grantID: String, reviewID: String, candidateIDs: [String], trashCandidateIDs: [String],
                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            guard !authority.isReadOnly else { throw FileAccessError.readOnlyVolume }
            return try await engine.cleanupDevJunkSelectedRoot(authorityId: authority.authorityID,
                reviewId: reviewID, candidateIds: candidateIDs, trashCandidateIds: trashCandidateIDs,
                callback: callback, cancelToken: cancelToken)
        }
    }

    /// Dev Junk › Projects: the engine admits each requested folder; `cleanup` then moves the review.
    func reviewProjects(grantID: String, artifactPaths: [String], callback: FfiProgressCallback,
                        cancelToken: CancellationToken) async throws -> FfiDevProjectReview {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            guard !authority.isReadOnly else { throw FileAccessError.readOnlyVolume }
            return try await engine.reviewDevProjectArtifactsSelectedRoot(authorityId: authority.authorityID,
                artifactPaths: artifactPaths, callback: callback, cancelToken: cancelToken)
        }
    }
}

#if DEBUG
/// Real picker and bookmarks, with persistence isolated from production grants.
enum DevJunkRealIntegrationEnvironment {
    static let launchArgument = "-uiTestRealDevJunkIntegration"
    static let storageKey = "uiTest.realDevJunk.securityScopedBookmarks.v1"
    static let roleStorageKey = "uiTest.realDevJunk.accessRoles.v1"
    static let externalStorageKey = "uiTest.realDevJunk.externalGrants.v1"

    static func makeBookmarkStore(defaults: UserDefaults = .standard) -> SecurityScopedBookmarkStore {
        SecurityScopedBookmarkStore(persistence: UserDefaultsBookmarkRegistryPersistence(defaults: defaults, storageKey: storageKey))
    }

    @MainActor
    static func makeFolderPicker(arguments: [String] = ProcessInfo.processInfo.arguments) -> OpenPanelFolderPicker {
        guard let index = arguments.firstIndex(of: "-uiTestRealDevJunkFolderPath"),
              arguments.indices.contains(index + 1), !arguments[index + 1].isEmpty else { return OpenPanelFolderPicker() }
        return OpenPanelFolderPicker(initialDirectoryURL: URL(fileURLWithPath: arguments[index + 1], isDirectory: true))
    }
}
#endif
