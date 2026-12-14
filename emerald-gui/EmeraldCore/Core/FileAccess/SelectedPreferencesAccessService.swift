import Foundation
@preconcurrency import EmeraldRustFFI

protocol PreferencesTaskService: Sendable {
    func scanBrokenPreferencesSelectedRoot(authorityID: String, cancelToken: CancellationToken) async throws -> FfiSelectedPreferencesReview
    func validateBrokenPreferencesReview(authorityID: String, reviewID: String) async throws -> Bool
}

protocol SelectedPreferencesAccessService: Sendable {
    func scan(grantID: String, cancelToken: CancellationToken) async throws -> FfiSelectedPreferencesReview
    func validate(grantID: String, reviewID: String) async throws -> Bool
}

extension EmeraldBridge: PreferencesTaskService {}

final class LiveSelectedPreferencesAccessService: SelectedPreferencesAccessService, Sendable {
    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering
    private let engine: any PreferencesTaskService

    init(store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
         resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
         registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared,
         engine: any PreferencesTaskService = EmeraldBridge.shared) {
        coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
        self.engine = engine
    }

    func scan(grantID: String, cancelToken: CancellationToken) async throws -> FfiSelectedPreferencesReview {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] root in
            try await engine.scanBrokenPreferencesSelectedRoot(authorityID: root.authorityID, cancelToken: cancelToken)
        }
    }

    func validate(grantID: String, reviewID: String) async throws -> Bool {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] root in
            try await engine.validateBrokenPreferencesReview(authorityID: root.authorityID, reviewID: reviewID)
        }
    }
}
