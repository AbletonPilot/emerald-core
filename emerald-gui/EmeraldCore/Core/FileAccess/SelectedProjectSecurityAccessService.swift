import Foundation
@preconcurrency import EmeraldRustFFI

protocol ProjectSecurityTaskService: Sendable {
    func scanProjectSecuritySelectedRoot(authorityId: String, callback: FfiProgressCallback,
                                         cancelToken: CancellationToken) async throws -> FfiSecurityReport
    func osvBatches(_ packages: [FfiSecurityPackage]) -> [FfiOsvBatch]
    func osvParseBatch(_ queries: [FfiOsvQuery], response: String) throws -> FfiOsvBatchResult
    func osvParseVulnerability(_ body: String, query: FfiOsvQuery) throws -> FfiOsvAdvisory
    func dependencyFindings(_ packages: [FfiSecurityPackage], matches: [FfiOsvMatch],
                            advisories: [FfiOsvAdvisory]) -> [FfiSecurityFinding]
}

/// Project Security reads inside a saved folder grant; the engine never writes there.
final class LiveSelectedProjectSecurityAccessService: Sendable {
    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering
    private let engine: any ProjectSecurityTaskService

    init(store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
         resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
         registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared,
         engine: any ProjectSecurityTaskService = EmeraldBridge.shared) {
        coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
        self.engine = engine
    }

    func scan(grantID: String, callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSecurityReport {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.scanProjectSecuritySelectedRoot(authorityId: authority.authorityID, callback: callback,
                                                             cancelToken: cancelToken)
        }
    }

    /// Runs `body` with the folder's file URL while its security scope is open
    /// (revealing in Finder or opening in an editor).
    func withFile(grantID: String, path: String, _ body: @escaping @Sendable (URL) async -> Void) async throws {
        try await coordinator.withAccess(grantID: grantID) { root in
            await body(root.appendingPathComponent(path))
        }
    }
}
