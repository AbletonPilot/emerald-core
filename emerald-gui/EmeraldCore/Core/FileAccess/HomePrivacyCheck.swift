import Foundation

/// Folders macOS asks about once more before an app reads them, even inside a folder the user
/// allowed: Desktop, Documents and Downloads.
enum ProtectedHomeFolder: String, CaseIterable, Sendable {
    case desktop = "Desktop"
    case documents = "Documents"
    case downloads = "Downloads"

    var name: String {
        switch self {
        case .desktop: String(localized: "macPrivacy.folder.desktop")
        case .documents: String(localized: "macPrivacy.folder.documents")
        case .downloads: String(localized: "macPrivacy.folder.downloads")
        }
    }
}

extension ProtectedHomeFolder {
    /// The protected folders a scan of `locationID` reaches when `homeID` is the home grant:
    /// all three for home itself, the one a location is in, none for anything else.
    static func reached(by locationID: String, homeID: String?) -> [ProtectedHomeFolder] {
        guard let homeID, let (grantID, inside) = FolderAccessGrant.splitLocationID(locationID),
              grantID == homeID else { return [] }
        guard let inside else { return allCases }
        return allCases.filter { inside == $0.rawValue || inside.hasPrefix($0.rawValue + "/") }
    }
}

enum HomePrivacyCheck {
    /// Opens each protected folder once, so macOS asks now rather than in the middle of a scan,
    /// and returns the ones it refused. A folder that does not exist is not refused.
    static func blockedFolders(in home: URL, open: (URL) -> Int32 = openOnce) -> [ProtectedHomeFolder] {
        ProtectedHomeFolder.allCases.filter { folder in
            let error = open(home.appendingPathComponent(folder.rawValue, isDirectory: true))
            return error == EPERM || error == EACCES
        }
    }

    /// 0 when the folder opened, else errno. Reads one entry name and nothing else.
    static func openOnce(_ url: URL) -> Int32 {
        guard let directory = opendir(url.path) else { return errno }
        _ = readdir(directory)
        closedir(directory)
        return 0
    }
}
