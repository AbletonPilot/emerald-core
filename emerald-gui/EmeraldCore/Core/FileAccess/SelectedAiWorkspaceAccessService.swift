import AppKit
import Darwin
import Foundation
@preconcurrency import EmeraldRustFFI

protocol AiWorkspaceTaskService: Sendable {
    func scanAiWorkspaceSelectedRoot(authorityId: String, tool: FfiAiTool, callback: FfiProgressCallback,
                                     cancelToken: CancellationToken) async throws -> FfiAiScan
    func aiWorkspaceProjects(_ sessions: [FfiAiSession]) -> [FfiAiProject]
    func reviewAiWorkspaceCleanupSelectedRoot(authorityId: String, tool: FfiAiTool, records: [String],
                                              callback: FfiProgressCallback,
                                              cancelToken: CancellationToken) async throws -> FfiDevProjectReview
    func cleanupAiWorkspaceSelectedRoot(authorityId: String, reviewId: String, candidateIds: [String],
                                        callback: FfiProgressCallback,
                                        cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult
}

/// Whether a session's project folder is still there. Only a lookup that says "not there" is
/// `missing`; a folder the app may not look into is `unknown`, never guessed.
enum AiProjectPresence: Hashable, Sendable {
    case present, missing, unknown
}

/// AI Workspace reads inside saved folder grants only. The one change it makes is moving session
/// records the user chose to the Trash, through the engine's review and central Trash path.
final class LiveAiWorkspaceAccessService: Sendable {
    /// Each editor's per-project storage under the Library: its `workspace.json` names the folder.
    static let editorStores: [(FfiAiTool, String)] = [
        (.vsCode, "Application Support/Code/User/workspaceStorage"),
        (.cursor, "Application Support/Cursor/User/workspaceStorage"),
        (.windsurf, "Application Support/Windsurf/User/workspaceStorage"),
    ]

    private let coordinator: ScopedAccessCoordinator
    private let registrar: any SelectedRootAuthorityRegistering
    private let engine: any AiWorkspaceTaskService

    init(store: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
         resourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
         registrar: any SelectedRootAuthorityRegistering = EmeraldBridge.shared,
         engine: any AiWorkspaceTaskService = EmeraldBridge.shared) {
        coordinator = ScopedAccessCoordinator(store: store, resourceAccess: resourceAccess)
        self.registrar = registrar
        self.engine = engine
    }

    func scan(grantID: String, tool: FfiAiTool, callback: FfiProgressCallback,
              cancelToken: CancellationToken) async throws -> FfiAiScan {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            try await engine.scanAiWorkspaceSelectedRoot(authorityId: authority.authorityID, tool: tool,
                                                          callback: callback, cancelToken: cancelToken)
        }
    }

    /// The engine admits chosen records of one tool (`files` relative to its folder) for the Trash.
    func review(grantID: String, tool: FfiAiTool, files: [String]) async throws -> FfiDevProjectReview {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            guard !authority.isReadOnly else { throw FileAccessError.readOnlyVolume }
            return try await engine.reviewAiWorkspaceCleanupSelectedRoot(authorityId: authority.authorityID, tool: tool,
                records: files, callback: AiWorkspaceProgress(), cancelToken: CancellationToken())
        }
    }

    /// Moves a reviewed set to the Trash; the engine checks each record again right before it moves.
    func trash(grantID: String, reviewID: String, candidateIDs: [String],
               cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        try await coordinator.withRegisteredAccess(grantID: grantID, registrar: registrar) { [engine] authority in
            guard !authority.isReadOnly else { throw FileAccessError.readOnlyVolume }
            return try await engine.cleanupAiWorkspaceSelectedRoot(authorityId: authority.authorityID, reviewId: reviewID,
                candidateIds: candidateIDs, callback: AiWorkspaceProgress(), cancelToken: cancelToken)
        }
    }

    /// Editors open now: their workspaces are in use and cannot be chosen.
    static func runningEditors(bundleIDs: Set<String> = Set(NSWorkspace.shared.runningApplications
        .compactMap(\.bundleIdentifier))) -> Set<FfiAiTool> {
        Set(FfiAiTool.editorBundleIDs.filter { bundleIDs.contains($0.value) }.map(\.key))
    }

    /// Editor workspaces under the saved Library grant: the folder each names, its size and last
    /// activity, one workspace each (the same unit on the chip and in the detail). No chat or
    /// state database is opened.
    func editorWorkspaces(libraryGrantID: String, isCancelled: @escaping @Sendable () -> Bool) async throws -> [FfiAiSession] {
        try await coordinator.withAccess(grantID: libraryGrantID) { library in
            Self.editorWorkspaces(libraryRoot: library, isCancelled: isCancelled)
        }
    }

    static func editorWorkspaces(libraryRoot: URL, isCancelled: () -> Bool) -> [FfiAiSession] {
        var sessions: [FfiAiSession] = []
        for (tool, relative) in editorStores {
            let root = libraryRoot.appendingPathComponent(relative, isDirectory: true)
            for entry in DevLeftoverScanner.subdirectories(of: root, includingHidden: false) {
                guard !isCancelled() else { return sessions }
                guard let project = DevLeftoverScanner.editorProjectPath(entry) else { continue }
                let size = DevProjectScanner.directorySize(entry, entryLimit: 20_000)
                let modified = ["state.vscdb", "workspace.json"]
                    .compactMap { modificationTime(entry.appendingPathComponent($0).path) }
                    .max() ?? 0
                sessions.append(FfiAiSession(tool: tool, id: entry.lastPathComponent,
                                             file: relative + "/" + entry.lastPathComponent, project: project,
                                             branch: nil, version: nil, started: nil, modified: modified,
                                             bytes: UInt64(max(size.bytes, 0)), subagentFiles: 0, conversations: 1))
            }
        }
        return sessions
    }

    private static func modificationTime(_ path: String) -> Int64? {
        var info = stat()
        guard lstat(path, &info) == 0 else { return nil }
        return Int64(info.st_mtimespec.tv_sec)
    }

    /// Presence of each folder, checked inside the saved grant that contains it (its scope open),
    /// else as the sandbox allows. Uses Dev Junk's rule: only "no such file" is missing.
    func presence(of paths: [String], grantIDs: [String]) async -> [String: AiProjectPresence] {
        var result: [String: AiProjectPresence] = [:]
        var remaining = Set(paths)
        for grantID in grantIDs where !remaining.isEmpty {
            let checked: [String: AiProjectPresence]? = try? await coordinator.withAccess(grantID: grantID) { [remaining] root in
                let base = root.standardizedFileURL.path
                return remaining.filter { $0 == base || $0.hasPrefix(base.hasSuffix("/") ? base : base + "/") }
                    .reduce(into: [:]) { $0[$1] = Self.presence($1) }
            }
            for (path, value) in checked ?? [:] {
                result[path] = value
                remaining.remove(path)
            }
        }
        for path in remaining { result[path] = Self.presence(path) }
        return result
    }

    static func presence(_ path: String) -> AiProjectPresence {
        if DevLeftoverScanner.isConfirmedMissing(path) { return .missing }
        switch GitWorktreeRegistration.entryKind(path, followingLinks: true) {
        case .directory: return .present
        case .missing, .regularFile, .other, .unreadable: return .unknown
        }
    }

    /// Show in Finder: a session file (or editor workspace) inside its tool's grant.
    func revealSession(grantID: String, file: String) async {
        _ = try? await coordinator.withAccess(grantID: grantID) { root in
            await MainActor.run { NSWorkspace.shared.activateFileViewerSelecting([root.appendingPathComponent(file)]) }
        }
    }

    /// Show in Finder: a project folder, with the scope of the saved grant that holds it open.
    func revealProject(path: String, grantIDs: [String]) async {
        let url = URL(fileURLWithPath: path, isDirectory: true)
        for grantID in grantIDs {
            let shown = try? await coordinator.withAccess(grantID: grantID) { root -> Bool in
                let base = root.standardizedFileURL.path
                guard path == base || path.hasPrefix(base.hasSuffix("/") ? base : base + "/") else { return false }
                await MainActor.run { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                return true
            }
            if shown == true { return }
        }
        await MainActor.run { NSWorkspace.shared.activateFileViewerSelecting([url]) }
    }

    /// Codex worktrees under the chosen Codex folder that their repository no longer lists
    /// (Dev Junk's detection; read-only, Git-locked ones skipped).
    func codexOrphanWorktrees(grantID: String) async -> (count: Int, bytes: Int64) {
        (try? await coordinator.withAccess(grantID: grantID) { Self.codexOrphanWorktrees(codexRoot: $0) }) ?? (0, 0)
    }

    /// `codexRoot` is the chosen `.codex` folder or its `sessions` folder.
    static func codexOrphanWorktrees(codexRoot root: URL) -> (count: Int, bytes: Int64) {
        let base = root.lastPathComponent == "sessions" ? root.deletingLastPathComponent() : root
        let scope = base.appendingPathComponent("worktrees", isDirectory: true)
        // The repositories live outside the Codex folder, as with Dev Junk's home scope: a missing
        // one is proven by lookup alone (the sandbox answers "no such file" there, measured
        // 2026-11-06); anything that needs reading a file there stays unknown and is not counted.
        let home = FileManager.userHomeDirectory.standardizedFileURL
        let scopeRoot = base.standardizedFileURL.path.hasPrefix(home.path + "/") ? home : base
        let orphans = DevLeftoverScanner.twoLevelLeaves(in: scope).filter {
            GitWorktreeRegistration.state(of: $0, scopeRoot: scopeRoot) == .orphaned && !DevLeftoverScanner.hasGitLock($0)
        }
        let bytes = orphans.reduce(Int64(0)) { $0 + DevProjectScanner.directorySize($1, entryLimit: 20_000).bytes }
        return (orphans.count, bytes)
    }
}
