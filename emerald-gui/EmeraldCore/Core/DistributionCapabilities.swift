import Foundation

enum DistributionChannel: Sendable, Equatable {
    case appStore
}

enum DistributionCapabilityError: LocalizedError {
    case unavailableInAppStore

    var errorDescription: String? {
        String(localized: "This action isn’t available in this version of Emerald Core.")
    }
}

/// The single distribution boundary consumed by application state and UI.
/// App Store code asks this value what is possible; views never infer the
/// channel from environment variables, strings, receipts, or build paths.
struct DistributionCapabilities: Sendable, Equatable {
    let channel: DistributionChannel
    let canUsePrivilegedMaintenance: Bool
    let canRunPersistentProtection: Bool
    let canInstallUpdatesDirectly: Bool
    let canPermanentlyDelete: Bool
    let canResetApplications: Bool
    let canThinUniversalBinaries: Bool
    let canMutateSystemExtensions: Bool
    let canRemoveAppStoreCoreBundle: Bool
    let supportsUserSelectedFiles: Bool
    let supportsOfficialUpdateHandoff: Bool
    let supportsStorageAnalysis: Bool
    let supportsDuplicateReview: Bool
    let supportsOnDemandSelectedFolderMalware: Bool

    static let appStore = DistributionCapabilities(
        channel: .appStore,
        canUsePrivilegedMaintenance: false,
        canRunPersistentProtection: false,
        canInstallUpdatesDirectly: false,
        canPermanentlyDelete: false,
        canResetApplications: false,
        canThinUniversalBinaries: false,
        canMutateSystemExtensions: false,
        canRemoveAppStoreCoreBundle: false,
        supportsUserSelectedFiles: true,
        supportsOfficialUpdateHandoff: true,
        supportsStorageAnalysis: true,
        supportsDuplicateReview: true,
        supportsOnDemandSelectedFolderMalware: true
    )

#if DEBUG
    /// Test-only capability used by legacy mutation-flow unit tests. It must
    /// never be selected by the App Store application or compiled into Release.
    static let applicationMutationTestFixture = DistributionCapabilities(
        channel: .appStore,
        canUsePrivilegedMaintenance: false,
        canRunPersistentProtection: false,
        canInstallUpdatesDirectly: false,
        canPermanentlyDelete: true,
        canResetApplications: false,
        canThinUniversalBinaries: false,
        canMutateSystemExtensions: false,
        canRemoveAppStoreCoreBundle: false,
        supportsUserSelectedFiles: true,
        supportsOfficialUpdateHandoff: true,
        supportsStorageAnalysis: true,
        supportsDuplicateReview: true,
        supportsOnDemandSelectedFolderMalware: true
    )
#endif
}
