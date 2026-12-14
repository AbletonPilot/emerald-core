import Foundation
import EmeraldRustFFI

/// Mail exposes typed, localized failures only. Engine and receipt payloads
/// may contain filesystem paths and are never presentation copy.
enum MailFailurePresentation {
    static func message(for error: Error, cleanup: Bool, bundle: Bundle) -> String {
        let key: String
        if let error = error as? FileAccessError {
            key = switch error {
            case .grantNotFound: "folderAccess.error.required"
            case .denied: "folderAccess.error.denied"
            case .staleBookmark: "folderAccess.error.stale"
            case .unavailable: "folderAccess.error.unavailable"
            case .volumeUnavailable: "folderAccess.error.volumeUnavailable"
            case .identityChanged: "folderAccess.error.identityChanged"
            case .readOnlyVolume: "folderAccess.error.readOnly"
            case .persistenceFailure: "folderAccess.error.persistence"
            }
        } else if let error = error as? EmeraldError {
            key = switch error {
            case .IdentityChanged: "mail.error.changed"
            case .InputUnavailable, .NotFound: "mail.error.unavailable"
            case .PermissionDenied: "mail.error.denied"
            case .ScanFailed, .CleanupFailed, .InternalError:
                cleanup ? "mail.error.cleanup" : "mail.error.scan"
            }
        } else {
            key = cleanup ? "mail.error.cleanup" : "mail.error.scan"
        }
        return bundle.localizedString(forKey: key, value: nil, table: nil)
    }

    static func messages(for receipt: FfiSystemJunkCleanupResult, bundle: Bundle) -> [String] {
        let key: String
        switch receipt.terminal {
        case .recoveryRequired:
            key = "cleanupResult.recovery.detail"
        case .cancelled:
            key = "mail.error.cancelled"
        case .partial:
            key = receipt.failureReason == .insufficientSpace
                ? "cleanupResult.remaining.insufficientSpace" : "mail.error.partial"
        case .completed:
            guard !receipt.summary.errors.isEmpty else { return [] }
            key = "mail.error.partial"
        }
        return [bundle.localizedString(forKey: key, value: nil, table: nil)]
    }
}

/// User-facing error presentation: one plain sentence per kind of error, in the user's
/// language. The engine's own text (English, internal, sometimes a path) and Foundation's
/// "The operation couldn't be completed" wrapper never reach the screen.
extension Error {
    var emeraldUserMessage: String {
        if let error = self as? FileAccessError {
            let key: String.LocalizationValue = switch error {
            case .grantNotFound: "folderAccess.error.required"
            case .denied: "folderAccess.error.denied"
            case .staleBookmark: "folderAccess.error.stale"
            case .unavailable: "folderAccess.error.unavailable"
            case .volumeUnavailable: "folderAccess.error.volumeUnavailable"
            case .identityChanged: "folderAccess.error.identityChanged"
            case .readOnlyVolume: "folderAccess.error.readOnly"
            case .persistenceFailure: "folderAccess.error.persistence"
            }
            return String(localized: key)
        }
        if let error = self as? EmeraldError {
            let key: String.LocalizationValue = switch error {
            case .ScanFailed: "error.plain.scanFailed"
            case .CleanupFailed: "error.plain.cleanupFailed"
            case .PermissionDenied: "error.plain.notAllowed"
            case .InputUnavailable: "error.plain.unavailable"
            case .IdentityChanged: "error.plain.changed"
            case .NotFound: "error.plain.notFound"
            case .InternalError: "error.plain.internal"
            }
            return String(localized: key)
        }
        return String(localized: "error.plain.internal")
    }
}
