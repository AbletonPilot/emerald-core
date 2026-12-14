import Foundation
@preconcurrency import EmeraldRustFFI

/// Swift presentation for the policy returned by the Rust mutation authority.
/// Feature defaults and allowed alternatives are never reproduced in Swift.
struct DeletionPolicyPresentation {
    static var rescanRequiredMessage: String {
        String(localized: "deletionMode.rescanRequired")
    }

    let policy: FfiDeletionPolicy

    var defaultMode: FfiDeletionMode { policy.defaultMode }
    var availableModes: [FfiDeletionMode] { policy.allowedModes }
    var showsModeSelector: Bool { policy.allowedModes.count > 1 }

    func supports(_ mode: FfiDeletionMode) -> Bool {
        policy.allowedModes.contains(mode)
    }

    func options(for mode: FfiDeletionMode, dryRun: Bool = false) -> FfiCleanupOptions? {
        guard supports(mode) else { return nil }
        switch mode {
        case .permanentDelete:
            return FfiCleanupOptions(useTrash: false, secureDelete: false, force: false, dryRun: dryRun)
        case .trash:
            return FfiCleanupOptions(useTrash: true, secureDelete: false, force: false, dryRun: dryRun)
        case .secureDelete:
            return FfiCleanupOptions(useTrash: false, secureDelete: true, force: false, dryRun: dryRun)
        case .quarantine, .platformManaged, .transform:
            return nil
        }
    }

    func title(for mode: FfiDeletionMode) -> String {
        mode.deletionTitle
    }

    func warning(for mode: FfiDeletionMode) -> String {
        switch mode {
        case .permanentDelete, .secureDelete:
            return String(localized: "deletionMode.permanent.warning")
        case .trash:
            return String(localized: "deletionMode.trash.warning")
        case .quarantine, .platformManaged, .transform:
            return ""
        }
    }

    func icon(for mode: FfiDeletionMode) -> String {
        mode.deletionIcon
    }
}

extension FfiDeletionMode {
    var deletionTitle: String {
        switch self {
        case .permanentDelete: return String(localized: "deletionMode.permanent.title")
        case .trash: return String(localized: "deletionMode.trash.title")
        case .secureDelete: return String(localized: "deletionMode.secure.title")
        case .quarantine: return String(localized: "deletionMode.quarantine.title")
        case .platformManaged: return String(localized: "deletionMode.platformManaged.title")
        case .transform: return String(localized: "deletionMode.transform.title")
        }
    }

    var deletionIcon: String {
        switch self {
        case .permanentDelete: return "trash.slash.fill"
        case .trash: return "trash.fill"
        case .secureDelete: return "lock.shield.fill"
        case .quarantine: return "cross.case.fill"
        case .platformManaged: return "gearshape.2.fill"
        case .transform: return "wand.and.stars"
        }
    }
}
