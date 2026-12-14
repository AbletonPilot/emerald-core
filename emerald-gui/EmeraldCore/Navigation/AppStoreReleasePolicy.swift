import Foundation

/// App Store release truth mirrored from
/// `verification/app_store_v1_scope.json`.
///
/// `verification/features.json` records implementation-layer evidence and must
/// never promote a workflow into the App Store build by itself. Capability
/// answers whether an implementation is permitted in this distribution
/// channel. Release state separately answers whether the complete App Store
/// workflow has enough evidence to ship. Both must be true before a tool may
/// appear in App Store Release navigation.
enum AppStoreReleaseState: String, Codable, Sendable {
    case verified
    case blocked
    case disabled
}

/// Debug builds may expose incomplete, implemented workflows for focused
/// development. Ordinary Release is verified-only; the explicitly approved
/// optimized local-candidate profile has a separate, narrower acceptance list.
enum ProductBuildMode: Sendable, Equatable {
    case shipping
    case development
    /// Optimized local acceptance only; never final App Store shipping approval.
    case localReleaseCandidate

    static var current: Self {
#if DEBUG
        .development
#elseif EMERALD_LOCAL_RELEASE_CANDIDATE
        .localReleaseCandidate
#else
        .shipping
#endif
    }
}

#if DEBUG && EMERALD_LOCAL_RELEASE_CANDIDATE
#error("Local Release acceptance must not include DEBUG fixtures")
#endif

/// What V1 leaves out, in every build. A hidden tool is not drawn anywhere and no route opens it;
/// its code stays compiled for its own tests.
enum V1Visibility {
    /// Mail Attachments, Trash Bins (U2), iCloud download removal (Cloud Cleanup), and Installers and
    /// Screenshots (no V1 Trash or receipt path, and they preselect items).
    static let hiddenTools: Set<SidebarSection> = [.mailAttachments, .trashBins, .cloudCleanup, .installers, .screenshots]
}

extension SidebarSection {
    /// Explicit local-candidate scope, mirrored by the scope manifest. This
    /// does not change any blocked/deferred shipping state or grant authority.
    var isAvailableForLocalReleaseCandidate: Bool {
        switch self {
        case .overview, .malwareRemoval, .projectSecurity, .largeOldFiles,
             .systemJunk, .devJunk, .aiWorkspace,
             .brokenPreferences, .startupItems,
             .uninstaller, .spaceLens, .duplicates,
             .similarImages, .downloadsCleanup:
            return true
        // Mail Attachments: not in V1 (2026-10-30 decision); kept compiled, never shown.
        case .mailAttachments, .tips, .trashBins, .brokenLoginItems, .screenshots, .installers,
             .universalBinaries, .realtimeProtection, .privacy, .privacyTraces,
             .optimization, .maintenance, .batteryHealth, .networkMonitor,
             .activityLog, .updater, .extensions, .systemExtensions,
             .shredder, .cloudCleanup, .iosBackups:
            return false
        }
    }

    /// Stable identifier used by the App Store-specific scope manifest.
    /// Keep this exhaustive so route renames cannot silently detach policy.
    var appStoreManifestID: String {
        switch self {
        case .overview: return "overview"
        case .tips: return "tips"
        case .systemJunk: return "system-junk"
        case .devJunk: return "dev-junk"
        case .mailAttachments: return "mail-attachments"
        case .trashBins: return "trash-bins"
        case .brokenLoginItems: return "broken-login-items"
        case .brokenPreferences: return "broken-preferences"
        case .screenshots: return "screenshots"
        case .installers: return "installers"
        case .universalBinaries: return "universal-binaries"
        case .malwareRemoval: return "malware-removal"
        case .projectSecurity: return "project-security"
        case .aiWorkspace: return "ai-workspace"
        case .realtimeProtection: return "realtime-protection"
        case .privacy: return "privacy"
        case .privacyTraces: return "privacy-traces"
        case .optimization: return "optimization"
        case .maintenance: return "maintenance"
        case .startupItems: return "startup-items"
        case .batteryHealth: return "battery-health"
        case .networkMonitor: return "network-monitor"
        case .activityLog: return "activity-log"
        case .uninstaller: return "uninstaller"
        case .updater: return "updater"
        case .extensions: return "extensions"
        case .systemExtensions: return "system-extensions"
        case .spaceLens: return "space-lens"
        case .largeOldFiles: return "large-old-files"
        case .shredder: return "shredder"
        case .cloudCleanup: return "cloud-cleanup"
        case .duplicates: return "duplicates"
        case .similarImages: return "similar-images"
        case .downloadsCleanup: return "downloads-cleanup"
        case .iosBackups: return "ios-backups"
        }
    }

    /// Keep this exhaustive so a new destination cannot silently inherit a
    /// shipping state. `SidebarTests` compares every value with the manifest.
    var appStoreReleaseState: AppStoreReleaseState {
        switch self {
        case .overview, .tips, .systemJunk, .devJunk, .aiWorkspace,
             .trashBins, .brokenPreferences, .screenshots, .installers,
             .malwareRemoval, .projectSecurity, .startupItems, .batteryHealth, .networkMonitor,
             .uninstaller, .updater, .spaceLens, .largeOldFiles, .duplicates,
             .similarImages, .downloadsCleanup:
            return .blocked
        case .mailAttachments, .brokenLoginItems, .universalBinaries, .realtimeProtection,
             .privacy, .privacyTraces, .optimization, .maintenance,
             .activityLog, .extensions, .systemExtensions, .shredder,
             .cloudCleanup, .iosBackups:
            return .disabled
        }
    }

    /// True only for workspaces that the App Store target can render as an
    /// actual user task. It says nothing about release readiness or capability.
    var hasImplementedWorkspace: Bool {
        switch self {
        case .overview, .tips,
             .systemJunk, .devJunk, .aiWorkspace, .mailAttachments, .trashBins,
             .malwareRemoval, .projectSecurity,
             .startupItems, .batteryHealth, .networkMonitor,
             .uninstaller, .updater,
             .spaceLens, .largeOldFiles, .duplicates, .similarImages,
             .downloadsCleanup, .installers, .screenshots, .brokenPreferences:
            return true
        // Legacy views still compile for isolated tests, but implicit-home
        // scans and path-based cleanup are not implemented App Store tasks.
        // Their release state stays blocked until scope/implementation is resolved.
        case .brokenLoginItems, .universalBinaries,
             .realtimeProtection, .privacy, .privacyTraces,
             .optimization, .maintenance, .activityLog,
             .extensions, .systemExtensions,
             .shredder, .cloudCleanup, .iosBackups:
            return false
        }
    }

    func isVisible(
        in capabilities: DistributionCapabilities,
        mode: ProductBuildMode
    ) -> Bool {
        guard !V1Visibility.hiddenTools.contains(self), isAvailable(in: capabilities), hasImplementedWorkspace else {
            return false
        }

        switch mode {
        case .shipping:
            return appStoreReleaseState == .verified
        case .development:
            return appStoreReleaseState != .disabled
        case .localReleaseCandidate:
            return appStoreReleaseState != .disabled && isAvailableForLocalReleaseCandidate
        }
    }
}
