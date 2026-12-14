import Foundation
import EmeraldRustFFI

/// User-facing truth for one folder-access grant. A denied selection is kept
/// distinct from a missing request, and a stale bookmark is never presented as
/// healthy access.
enum AccessState: String, Codable, Equatable, Sendable {
    case notRequested
    case granted
    case denied
    case staleBookmark
    case unavailable
}

/// Safe public metadata for a persisted folder grant. The backing URL and
/// bookmark bytes remain private to the file-access subsystem.
struct FolderAccessGrant: Identifiable, Codable, Equatable, Sendable {
    let id: String
    let displayName: String
    let state: AccessState
}

extension FolderAccessGrant {
    /// A folder inside a saved folder, reached through that folder's grant instead of a bookmark
    /// of its own: "<grant id>/<path inside>". Grant ids never contain "/".
    static func locationID(grantID: String, inside relativePath: String) -> String {
        "\(grantID)/\(relativePath)"
    }

    /// The saved grant and the path inside it (nil for the saved folder itself). Nil when a part
    /// is empty, "." or "..", so a location can never leave its saved folder.
    static func splitLocationID(_ id: String) -> (grantID: String, relativePath: String?)? {
        let parts = id.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        guard !parts.contains(where: { $0.isEmpty || $0 == "." || $0 == ".." }) else { return nil }
        return (parts[0], parts.count > 1 ? parts.dropFirst().joined(separator: "/") : nil)
    }

    /// Whether the folder a review was made in changed or went away. A folder that just
    /// appeared granted is the one the scan started on, not a change to it.
    static func reviewAccessChanged(id: String, from old: [FolderAccessGrant], to new: [FolderAccessGrant]) -> Bool {
        let before = old.grant(for: id), after = new.grant(for: id)
        return before != after && (before != nil || after?.state != .granted)
    }
}

extension Array where Element == FolderAccessGrant {
    /// The saved grant a folder, or a location inside it ("<grant id>/<path>"), depends on.
    func grant(for locationID: String) -> FolderAccessGrant? {
        guard let id = FolderAccessGrant.splitLocationID(locationID)?.grantID else { return nil }
        return first { $0.id == id }
    }
}

extension AccessState {
    /// What to say when a review loses its folder: a sentence with the next step, never the
    /// state's own label ("Not requested" read as an internal status).
    var failureMessage: String {
        switch self {
        case .notRequested: String(localized: "folderAccess.error.required")
        case .denied: String(localized: "folderAccess.error.denied")
        case .staleBookmark: String(localized: "folderAccess.error.stale")
        case .granted, .unavailable: String(localized: "folderAccess.error.unavailable")
        }
    }
}

extension FileManager {
    /// The user's home folder. Inside the App Sandbox Foundation's home
    /// directory is the app container, which never holds the user's files.
    static var userHomeDirectory: URL {
        guard let entry = getpwuid(getuid()) else {
            return FileManager.default.homeDirectoryForCurrentUser
        }
        return URL(fileURLWithPath: String(cString: entry.pointee.pw_dir), isDirectory: true)
    }
}

/// Presentation-only metadata resolved from a persisted bookmark.
/// Filesystem operations must continue to use the opaque grant identifier.
struct FolderAccessDisplay: Equatable, Sendable {
    let grantID: String
    let displayName: String
    let displayPath: String
    let canonicalPath: String
    let state: AccessState
}

enum FileAccessError: Error, Equatable, Sendable {
    case grantNotFound
    case denied
    case staleBookmark
    case unavailable
    case volumeUnavailable
    case identityChanged
    case readOnlyVolume
    case persistenceFailure

    static func selectedRootError(_ error: any Error) -> FileAccessError? {
        guard let error = error as? EmeraldError else { return nil }
        switch error {
        case .PermissionDenied: return .denied
        case .InputUnavailable, .NotFound: return .volumeUnavailable
        case .IdentityChanged: return .identityChanged
        case .ScanFailed, .CleanupFailed, .InternalError: return nil
        }
    }
}

struct BookmarkResolution: Equatable, Sendable {
    let url: URL
    let isStale: Bool
}

struct ResolvedFolderAccess: Equatable, Sendable {
    let grant: FolderAccessGrant
    let url: URL
    let wasRenewed: Bool
}

/// Injectable bookmark codec. Production uses Foundation's explicit
/// app-scoped security-scope options; tests provide deterministic bookmark
/// bytes and stale-state transitions.
protocol SecurityScopedBookmarkCoding: Sendable {
    func createBookmark(for url: URL) throws -> Data
    func resolveBookmark(_ data: Data) throws -> BookmarkResolution
}

/// Persists the encoded bookmark registry inside the application container.
/// The encoded payload may contain bookmark bytes and safe labels, never a
/// plain filesystem path used as authority.
protocol BookmarkRegistryPersisting: Sendable {
    func loadRegistryData() throws -> Data?
    func saveRegistryData(_ data: Data?) throws
    /// Runs one load-modify-save. Storage shared between processes must keep another
    /// process from interleaving; private storage can just run `body`.
    func coordinated<T>(_ body: () throws -> T) throws -> T
}

extension BookmarkRegistryPersisting {
    func coordinated<T>(_ body: () throws -> T) throws -> T { try body() }
}

protocol PersistentFileAccessStore: Sendable {
    func saveBookmark(for url: URL) throws -> FolderAccessGrant
    func replaceBookmark(for grantID: String, with url: URL) throws -> FolderAccessGrant
    func resolveBookmark(for grantID: String) throws -> ResolvedFolderAccess
    func accessState(for grantID: String) -> AccessState
    func listGrants() throws -> [FolderAccessGrant]
    func removeBookmark(for grantID: String) throws
}
