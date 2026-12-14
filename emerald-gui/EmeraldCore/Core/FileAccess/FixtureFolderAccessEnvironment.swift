import Foundation

#if DEBUG
/// `-uiTestFixtureFolders`: an in-memory folder registry holding a Library and a Documents grant,
/// so fixture screens behave as if both were saved without reading or writing the user's
/// bookmarks. Nothing is ever read from the two folders.
enum FixtureFolderAccessEnvironment {
    static let launchArgument = "-uiTestFixtureFolders"
    /// With it the registry starts empty: the unit-test host, which must never see a grant.
    static let emptyArgument = "-uiTestFixtureFoldersEmpty"
    /// Adds the system /Library and a second copy of the Library, as on a Mac where both were
    /// saved: the folder menus must tell them apart without an internal id.
    static let namesakesArgument = "-uiTestFixtureFoldersNamesakes"
    /// Adds the home folder itself, so the home-grant screens show. Never read: in a test
    /// process its scope never starts.
    static let homeArgument = "-uiTestFixtureFoldersHome"
    // Never read: these stand in for the user's real folders, which the production
    // Library policy requires (inside the sandbox Foundation's home is the container).
    static let libraryURL = FileManager.userHomeDirectory
        .appendingPathComponent("Library", isDirectory: true)
    static let contentURL = FileManager.userHomeDirectory
        .appendingPathComponent("Documents", isDirectory: true)

    @MainActor
    static func makeAppState(arguments: [String] = ProcessInfo.processInfo.arguments) -> AppState {
        AppState(productBuildMode: .development,
                 folderAccessStore: FixtureFolderAccessStore(empty: arguments.contains(emptyArgument),
                                                             namesakes: arguments.contains(namesakesArgument),
                                                             home: arguments.contains(homeArgument)))
    }
}

private final class FixtureFolderAccessStore: PersistentFileAccessStore, @unchecked Sendable {
    private let lock = NSLock()
    private var grants: [FolderAccessGrant]
    private var URLsByGrantID: [String: URL]
    private var nextGrantNumber = 1

    init(empty: Bool, namesakes: Bool = false, home: Bool = false) {
        guard !empty else {
            grants = []
            URLsByGrantID = [:]
            return
        }
        grants = [
            FolderAccessGrant(id: "fixture-content", displayName: "Documents", state: .granted),
            FolderAccessGrant(id: "fixture-library", displayName: "Library", state: .granted),
        ]
        URLsByGrantID = [
            "fixture-content": FixtureFolderAccessEnvironment.contentURL,
            "fixture-library": FixtureFolderAccessEnvironment.libraryURL,
        ]
        if home {
            // A real home grant shows the folder's own name (the account name), never a fixed word.
            grants.append(FolderAccessGrant(id: "fixture-home", displayName: FileManager.userHomeDirectory.lastPathComponent,
                                            state: .granted))
            URLsByGrantID["fixture-home"] = FileManager.userHomeDirectory
        }
        guard namesakes else { return }
        grants += [
            FolderAccessGrant(id: "fixture-system-library", displayName: "Library", state: .granted),
            FolderAccessGrant(id: "fixture-library-copy", displayName: "Library", state: .granted),
        ]
        URLsByGrantID["fixture-system-library"] = URL(fileURLWithPath: "/Library", isDirectory: true)
        URLsByGrantID["fixture-library-copy"] = FixtureFolderAccessEnvironment.libraryURL
    }

    func saveBookmark(for url: URL) throws -> FolderAccessGrant {
        lock.withLock {
            let grant = FolderAccessGrant(
                id: "fixture-selected-\(nextGrantNumber)",
                displayName: url.lastPathComponent,
                state: .granted
            )
            nextGrantNumber += 1
            grants.append(grant)
            URLsByGrantID[grant.id] = url
            return grant
        }
    }

    func replaceBookmark(for grantID: String, with url: URL) throws -> FolderAccessGrant {
        try lock.withLock {
            guard let index = grants.firstIndex(where: { $0.id == grantID }) else {
                throw FileAccessError.grantNotFound
            }
            let replacement = FolderAccessGrant(
                id: grantID,
                displayName: url.lastPathComponent,
                state: .granted
            )
            grants[index] = replacement
            URLsByGrantID[grantID] = url
            return replacement
        }
    }

    func resolveBookmark(for grantID: String) throws -> ResolvedFolderAccess {
        try lock.withLock {
            guard let grant = grants.first(where: { $0.id == grantID }),
                  let url = URLsByGrantID[grantID] else {
                throw FileAccessError.grantNotFound
            }
            return ResolvedFolderAccess(grant: grant, url: url, wasRenewed: false)
        }
    }

    func accessState(for grantID: String) -> AccessState {
        lock.withLock {
            grants.first(where: { $0.id == grantID })?.state ?? .notRequested
        }
    }

    func listGrants() throws -> [FolderAccessGrant] {
        lock.withLock { grants }
    }

    func removeBookmark(for grantID: String) throws {
        try lock.withLock {
            guard grants.contains(where: { $0.id == grantID }) else {
                throw FileAccessError.grantNotFound
            }
            grants.removeAll { $0.id == grantID }
            URLsByGrantID.removeValue(forKey: grantID)
        }
    }
}
#endif
