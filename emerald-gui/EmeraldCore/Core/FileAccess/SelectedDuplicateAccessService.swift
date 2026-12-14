import Foundation
@preconcurrency import EmeraldRustFFI

/// Runs Duplicates operations inside one restored security-scoped folder.
/// Feature state contains only the persisted grant ID and opaque candidate
/// IDs; the selected URL exists only inside the coordinator/registrar seam.
protocol SelectedDuplicateAccessService: Sendable {
    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy

    func scan(
        grantID: String,
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> FfiDuplicateScanResult

    func cleanup(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult

    /// The scan's group with `candidateID` as its keeper, after Rust checked that copy.
    func chooseKeeper(grantID: String, candidateID: String) async throws -> FfiDuplicateGroup
}

final class LiveSelectedDuplicateAccessService: SelectedDuplicateAccessService, Sendable {
    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering
    private let engine: any DuplicateTaskService

    init(
        store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
        resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
        registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared,
        engine: any DuplicateTaskService = EmeraldBridge.shared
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
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> FfiDuplicateScanResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.findDuplicatesSelectedRoot(
                authorityId: authority.authorityID,
                minSizeBytes: minSizeBytes,
                cancelToken: cancelToken
            )
        }
    }

    func cleanup(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            guard !authority.isReadOnly else { throw FileAccessError.readOnlyVolume }
            return try await engine.cleanupDuplicatesSelectedRoot(
                authorityId: authority.authorityID,
                candidateIds: candidateIDs,
                options: options
            )
        }
    }

    func chooseKeeper(grantID: String, candidateID: String) async throws -> FfiDuplicateGroup {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.chooseDuplicateKeeperSelectedRoot(
                authorityId: authority.authorityID,
                candidateId: candidateID
            )
        }
    }
}
