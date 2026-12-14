import Foundation
@preconcurrency import EmeraldRustFFI

/// Runs System Junk review and cleanup while a persisted Library bookmark and
/// its short-lived Rust selected-root authority are both active.
protocol SelectedSystemJunkAccessService: Sendable {
    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy
    /// `candidateIDs` are deleted at once; `trashCandidateIDs` ("Check first") go to the Trash.
    func cleanupWithProgress(
        grantID: String,
        candidateIDs: [String],
        trashCandidateIDs: [String],
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkCleanupResult
    func scan(
        grantID: String,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkReview
    func cleanup(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult
}

final class LiveSelectedSystemJunkAccessService: SelectedSystemJunkAccessService, Sendable {
    func cleanupWithProgress(
        grantID: String,
        candidateIDs: [String],
        trashCandidateIDs: [String],
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkCleanupResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            guard !authority.isReadOnly else { throw FileAccessError.readOnlyVolume }
            return try await engine.cleanupSystemJunkSelectedRoot(
                authorityId: authority.authorityID,
                candidateIds: candidateIDs,
                trashCandidateIds: trashCandidateIDs,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }

    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering
    private let engine: any SystemJunkTaskService

    init(
        store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
        resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
        registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared,
        engine: any SystemJunkTaskService = EmeraldBridge.shared
    ) {
        coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
        self.engine = engine
    }

    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        engine.deletionPolicy(feature: feature)
    }

    func scan(
        grantID: String,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSystemJunkReview {
        try await coordinator.withRegisteredAccess(
            grantID: grantID,
            registrar: registrar
        ) { [engine] authority in
            try await engine.scanSystemJunkSelectedRoot(
                authorityId: authority.authorityID,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }

    func cleanup(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult {
        try await coordinator.withRegisteredAccess(
            grantID: grantID,
            registrar: registrar
        ) { [engine] authority in
            guard !authority.isReadOnly else { throw FileAccessError.readOnlyVolume }
            return try await engine.cleanupSelectedStorage(
                authorityId: authority.authorityID,
                candidateIds: candidateIDs,
                options: options,
                feature: feature
            )
        }
    }
}
