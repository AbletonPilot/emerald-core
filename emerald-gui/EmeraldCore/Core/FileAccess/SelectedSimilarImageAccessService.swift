import Foundation
@preconcurrency import EmeraldRustFFI

/// Runs Similar Images operations inside one restored security-scoped folder.
/// Feature state retains only a bookmark grant ID and scan-local opaque
/// candidate IDs; the selected URL exists only inside the coordinator seam.
protocol SelectedSimilarImageAccessService: Sendable {
    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy

    func scan(
        grantID: String,
        threshold: UInt32,
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> SimilarImageReview

    func chooseKeeper(grantID: String, reviewID: String, candidateID: String) async throws -> SimilarImageReview

    func thumbnail(
        grantID: String,
        candidateID: String,
        maxDimension: UInt32
    ) async throws -> Data

    func cleanup(
        grantID: String,
        reviewID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult
}

final class LiveSelectedSimilarImageAccessService: SelectedSimilarImageAccessService, Sendable {
    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering
    private let engine: any SimilarImageTaskService

    init(
        store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
        resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
        registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared,
        engine: any SimilarImageTaskService = EmeraldBridge.shared
    ) {
        self.coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
        self.engine = engine
    }

    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        engine.deletionPolicy(feature: feature)
    }

    func scan(
        grantID: String,
        threshold: UInt32,
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> SimilarImageReview {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.scanSimilarImagesSelectedRoot(
                authorityId: authority.authorityID,
                threshold: threshold,
                minSize: minSizeBytes,
                cancelToken: cancelToken
            )
        }
    }

    func chooseKeeper(grantID: String, reviewID: String, candidateID: String) async throws -> SimilarImageReview {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.chooseSimilarImageKeeperSelectedRoot(
                authorityId: authority.authorityID, expectedReviewId: reviewID, candidateId: candidateID
            )
        }
    }

    func cleanup(
        grantID: String,
        reviewID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.cleanupSimilarImagesSelectedRoot(
                authorityId: authority.authorityID,
                expectedReviewId: reviewID,
                candidateIds: candidateIDs,
                options: options
            )
        }
    }

    func thumbnail(
        grantID: String,
        candidateID: String,
        maxDimension: UInt32
    ) async throws -> Data {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.similarImageThumbnailSelectedRoot(
                authorityId: authority.authorityID,
                candidateId: candidateID,
                maxDimension: maxDimension
            )
        }
    }
}
