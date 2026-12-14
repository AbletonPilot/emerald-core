import AppKit
import os
@preconcurrency import EmeraldRustFFI

/// Observes platform state only. Rust retains inventory/file identity, authority,
/// one-shot consumption and the final decision to admit each mutation target.
final class NativeApplicationRunningStateCallback: FfiApplicationRunningStateCallback, Sendable {
    func runningState(validatedPath: String?, bundleIdentifier: String) -> FfiApplicationRunningState {
        guard bundleIdentifier.contains("."), !bundleIdentifier.hasPrefix("com.unknown."),
              bundleIdentifier.unicodeScalars.allSatisfy({
                  CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.-_").contains($0)
              }) else {
            return .unknown
        }
        if let validatedPath {
            let url = URL(fileURLWithPath: validatedPath)
            guard validatedPath.hasPrefix("/"), url.pathExtension.lowercased() == "app",
                  Bundle(url: url)?.bundleIdentifier == bundleIdentifier else { return .unknown }
        }
        // nil is the Rust-validated historical observation branch, not a path
        // guess or proof of removal. Any running copy of the ID blocks cleanup.
        // Public AppKit API, thread-safe and backed by Launch Services rather
        // than sandbox-denied process enumeration. Never match display names.
        // A running duplicate bundle ID also blocks: related data can be shared.
        let state: FfiApplicationRunningState = NSRunningApplication
            .runningApplications(withBundleIdentifier: bundleIdentifier).isEmpty
            ? .notRunning : .running
        #if DEBUG
        Logger(subsystem: "com.emerald.core", category: "related-running-state")
            .debug("AppKit running observation: \(state == .running ? "running" : "not-running", privacy: .public)")
        #endif
        return state
    }
}

/// Read-only related-data scan. The bookmark and Rust authority exist only
/// while this call runs; a result is not a cleanup capability.
protocol SelectedApplicationRelatedAccessService: Sendable {
    func scan(
        grantID: String,
        inventoryID: String,
        cancelToken: CancellationToken
    ) async throws -> FfiApplicationRelatedScanResult
}

final class LiveSelectedApplicationRelatedAccessService: SelectedApplicationRelatedAccessService, Sendable {
    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering

    init(
        store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
        resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
        registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared
    ) {
        coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
    }

    func scan(
        grantID: String,
        inventoryID: String,
        cancelToken: CancellationToken
    ) async throws -> FfiApplicationRelatedScanResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { authority in
            try await EmeraldBridge.shared.scanApplicationRelatedSelectedRoot(
                inventoryID: inventoryID,
                authorityID: authority.authorityID,
                cancelToken: cancelToken
            )
        }
    }
}

/// Re-activates the same persisted grant for each short-lived Rust authority.
/// Neither the UI nor this service receives a path for a mutation target.
protocol SelectedApplicationRelatedTrashService: Sendable {
    func prepare(
        grantID: String, scanID: String, inventoryID: String, candidateIDs: [String]
    ) async throws -> FfiApplicationRelatedTrashSelection
    func execute(
        grantID: String, confirmationID: String, inventoryID: String,
        cancelToken: CancellationToken
    ) async throws -> FfiApplicationRelatedTrashResult
    func cancel(confirmationID: String) async
}

final class LiveSelectedApplicationRelatedTrashService: SelectedApplicationRelatedTrashService, Sendable {
    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering

    init(
        store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
        resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
        registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared
    ) {
        coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
    }

    func prepare(
        grantID: String, scanID: String, inventoryID: String, candidateIDs: [String]
    ) async throws -> FfiApplicationRelatedTrashSelection {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { authority in
            try await EmeraldBridge.shared.prepareApplicationRelatedTrashSelection(
                authorityID: authority.authorityID, scanID: scanID,
                inventoryID: inventoryID, grantID: grantID, candidateIDs: candidateIDs
            )
        }
    }

    func execute(
        grantID: String, confirmationID: String, inventoryID: String,
        cancelToken: CancellationToken
    ) async throws -> FfiApplicationRelatedTrashResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { authority in
            try await EmeraldBridge.shared.executeApplicationRelatedTrashSelection(
                authorityID: authority.authorityID, confirmationID: confirmationID,
                inventoryID: inventoryID, grantID: grantID, cancelToken: cancelToken
            )
        }
    }

    func cancel(confirmationID: String) async {
        await EmeraldBridge.shared.cancelApplicationRelatedTrashSelection(confirmationID: confirmationID)
    }
}
