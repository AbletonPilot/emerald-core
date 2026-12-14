import Foundation
@preconcurrency import EmeraldRustFFI

/// Runs Downloads review and cleanup inside one restored security-scoped
/// folder. Feature state contains only a persisted grant ID and opaque Rust
/// candidate IDs.
protocol SelectedDownloadsAccessService: Sendable {
    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy

    func scan(
        grantID: String,
        oldDays: UInt64,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview

    func cleanupDownloads(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult
}

final class LiveSelectedDownloadsAccessService: SelectedDownloadsAccessService, Sendable {
    enum ReviewKind: Sendable { case downloads, screenshots }
    private let kind: ReviewKind
    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering
    private let engine: any DownloadsTaskService

    init(
        store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
        resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
        registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared,
        engine: any DownloadsTaskService = EmeraldBridge.shared,
        kind: ReviewKind = .downloads
    ) {
        self.coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
        self.engine = engine
        self.kind = kind
    }

    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        engine.deletionPolicy(feature: feature)
    }

    func scan(
        grantID: String,
        oldDays: UInt64,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine, kind] authority in
            if kind == .screenshots {
                return try await engine.scanScreenshotsSelectedRoot(
                    authorityId: authority.authorityID, callback: callback, cancelToken: cancelToken
                )
            }
            return try await engine.scanDownloadsSelectedRoot(
                authorityId: authority.authorityID,
                oldDays: oldDays,
                callback: callback,
                cancelToken: cancelToken
            )
        }
    }

    func cleanupDownloads(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine, kind] authority in
            try await engine.cleanupSelectedStorage(
                authorityId: authority.authorityID,
                candidateIds: candidateIDs,
                options: options,
                feature: kind == .screenshots ? .screenshotsClean : .downloadsClean
            )
        }
    }
}
