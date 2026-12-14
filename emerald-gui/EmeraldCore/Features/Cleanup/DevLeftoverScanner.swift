// Orphaned worktree and editor leftover rules adapted from Purge's GitWorktreeRegistration,
// AgentWorktreeScanPolicy and EditorWorkspaceStoragePolicy
// (https://github.com/jithin-sabu/purge-app, commit 7ef669531addc5e8992104895dac23949c2b685f).
// MIT License, Copyright (c) 2026 Jithin Sabu.

import Darwin
import Foundation

/// Something a developer tool left behind inside the chosen folder. Listed for the user to
/// check and remove in Finder: Emerald Core cannot see whether another app is working in
/// it (the sandbox hides other processes' folders), so it never selects or removes one.
struct DevLeftover: Identifiable, Hashable, Sendable {
    enum Kind: String, Hashable, Sendable {
        /// A Git worktree an AI coding tool made, which its repository no longer lists.
        case orphanedWorktree
        /// VS Code's editor state and chats for a project folder that no longer exists.
        case vsCodeWorkspace
        /// Cursor's editor state and chats for a project folder that no longer exists.
        case cursorWorkspace
    }

    var id: String { path.path }
    let kind: Kind
    let path: URL
    /// What proves it was left behind: the repository's missing entry, or the missing project.
    let evidencePath: String
    let sizeBytes: Int64
    let sizeIsLowerBound: Bool
}

/// Whether Git still lists a linked worktree. Age says nothing here: a checkout nobody
/// opened in months can still be registered, and one made this morning can already be
/// cut loose. A linked worktree's `.git` is a file naming `<repo>/.git/worktrees/<id>`,
/// whose `gitdir` file points back at the worktree's `.git`; Git counts it while both
/// ends agree. Anything short of proof is `.unknown`, and unknown is never listed.
enum GitWorktreeRegistration {
    enum State: Equatable {
        case registered
        /// The repository is gone, or no longer lists this folder.
        case orphaned
        case unknown
    }

    static func state(of worktree: URL, scopeRoot: URL) -> State {
        let dotGit = worktree.appendingPathComponent(".git", isDirectory: false)
        // `lstat`: a `.git` directory is a clone with its own history, and a link is never followed.
        guard entryKind(dotGit.path, followingLinks: false) == .regularFile,
              let adminDir = linkedGitDirectory(of: worktree) else { return .unknown }
        // The sandbox grants nothing outside the chosen folder, so nothing there can be proven.
        let scopePath = scopeRoot.standardizedFileURL.path
        guard adminDir.path.hasPrefix(scopePath + "/") else { return .unknown }

        switch entryKind(adminDir.path, followingLinks: true) {
        case .missing:
            // A repository on a drive that is not plugged in looks the same.
            return isOnUnmountedVolume(adminDir.path) ? .unknown : .orphaned
        case .directory:
            break
        case .regularFile, .other, .unreadable:
            return .unknown
        }

        guard let text = try? String(contentsOf: adminDir.appendingPathComponent("gitdir"), encoding: .utf8) else {
            return .unknown
        }
        let recorded = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !recorded.isEmpty else { return .unknown }
        // Relative since Git 2.48 (`worktree.useRelativePaths`), relative to the admin folder.
        let recordedPath = recorded.hasPrefix("/") ? recorded : adminDir.path + "/" + recorded
        // Compared by file identity, so `/var` and `/private/var` cannot make one `.git` look like two.
        guard let ours = fileIdentity(dotGit.path) else { return .unknown }
        switch entryKind(recordedPath, followingLinks: true) {
        case .missing, .unreadable:
            // Most likely moved by hand; `git worktree repair` would take it back.
            return .unknown
        case .regularFile, .directory, .other:
            guard let theirs = fileIdentity(recordedPath) else { return .unknown }
            // The entry belongs to another live checkout; this folder is a stray copy.
            return theirs == ours ? .registered : .orphaned
        }
    }

    /// The admin folder a linked worktree's `.git` file names.
    static func linkedGitDirectory(of worktree: URL) -> URL? {
        let dotGit = worktree.appendingPathComponent(".git", isDirectory: false)
        guard let text = try? String(contentsOf: dotGit, encoding: .utf8),
              let line = text.split(whereSeparator: \.isNewline).first(where: {
                  $0.trimmingCharacters(in: .whitespaces).lowercased().hasPrefix("gitdir:")
              }) else { return nil }
        let path = line.trimmingCharacters(in: .whitespaces).dropFirst("gitdir:".count)
            .trimmingCharacters(in: .whitespaces)
        guard !path.isEmpty else { return nil }
        return (path.hasPrefix("/") ? URL(fileURLWithPath: path) : worktree.appendingPathComponent(path))
            .standardizedFileURL
    }

    enum EntryKind { case missing, regularFile, directory, other, unreadable }

    static func entryKind(_ path: String, followingLinks: Bool) -> EntryKind {
        var info = stat()
        guard (followingLinks ? stat(path, &info) : lstat(path, &info)) == 0 else {
            // Only "not there" is missing; permission denied and I/O errors are unreadable.
            return errno == ENOENT || errno == ENOTDIR ? .missing : .unreadable
        }
        switch info.st_mode & S_IFMT {
        case S_IFREG: return .regularFile
        case S_IFDIR: return .directory
        default: return .other
        }
    }

    private static func fileIdentity(_ path: String) -> [UInt64]? {
        var info = stat()
        guard stat(path, &info) == 0 else { return nil }
        return [UInt64(info.st_dev), UInt64(info.st_ino)]
    }

    /// `/Volumes/<name>/…` whose volume is not there right now.
    static func isOnUnmountedVolume(_ path: String) -> Bool {
        let parts = path.split(separator: "/", omittingEmptySubsequences: true)
        guard parts.count >= 2, parts[0] == "Volumes" else { return false }
        var info = stat()
        return stat("/Volumes/\(parts[1])", &info) != 0
    }
}

enum DevLeftoverScanner {
    /// Folders AI coding tools keep worktrees in, relative to the home folder:
    /// `<root>/<repo>/<name>`, or `<root>/<id>/<repo>` for Codex.
    static let homeWorktreeRoots = [".cursor/worktrees", ".codex/worktrees", "conductor/workspaces", ".t3/worktrees"]
    /// Claude Code keeps them inside the project.
    static let projectWorktreeRoot = ".claude/worktrees"
    /// Each editor's per-project storage, relative to the Library folder.
    static let editorStorageRoots: [(DevLeftover.Kind, String)] = [
        (.vsCodeWorkspace, "Application Support/Code/User/workspaceStorage"),
        (.cursorWorkspace, "Application Support/Cursor/User/workspaceStorage"),
    ]

    struct Result: Sendable {
        var items: [DevLeftover] = []
        /// Orphaned worktrees Git holds a lock on: someone is working there.
        var skippedInUse = 0
    }

    /// Leftovers inside `scopeRoot`. The home-folder locations count when the chosen folder
    /// is the home folder; the editors' when it is the home folder or the Library.
    static func scan(
        scopeRoot: URL,
        projectRoots: [URL],
        sizeEntryLimit: Int,
        isCancelled: () -> Bool = { false }
    ) -> Result {
        var result = Result()
        var seen: Set<String> = []
        for worktree in worktreeCandidates(scopeRoot: scopeRoot, projectRoots: projectRoots) {
            guard !isCancelled() else { break }
            guard seen.insert(worktree.path).inserted,
                  GitWorktreeRegistration.state(of: worktree, scopeRoot: scopeRoot) == .orphaned else { continue }
            guard !hasGitLock(worktree) else {
                result.skippedInUse += 1
                continue
            }
            let size = DevProjectScanner.directorySize(worktree, entryLimit: sizeEntryLimit)
            let admin = GitWorktreeRegistration.linkedGitDirectory(of: worktree)?.path ?? ""
            result.items.append(DevLeftover(kind: .orphanedWorktree, path: worktree, evidencePath: admin,
                                            sizeBytes: size.bytes, sizeIsLowerBound: !size.complete))
        }
        for (kind, root) in editorRoots(scopeRoot: scopeRoot) {
            for entry in subdirectories(of: root, includingHidden: false) {
                guard !isCancelled() else { break }
                guard let project = editorProjectPath(entry), isConfirmedMissing(project) else { continue }
                let size = DevProjectScanner.directorySize(entry, entryLimit: sizeEntryLimit)
                result.items.append(DevLeftover(kind: kind, path: entry, evidencePath: project,
                                                sizeBytes: size.bytes, sizeIsLowerBound: !size.complete))
            }
        }
        result.items.sort { $0.sizeBytes > $1.sizeBytes }
        return result
    }

    static func worktreeCandidates(scopeRoot: URL, projectRoots: [URL]) -> [URL] {
        let fromHome = homeWorktreeRoots.flatMap { twoLevelLeaves(in: scopeRoot.appendingPathComponent($0, isDirectory: true)) }
        let fromProjects = projectRoots.flatMap {
            subdirectories(of: $0.appendingPathComponent(projectWorktreeRoot, isDirectory: true), includingHidden: false)
                .filter(hasGitMarker)
        }
        return fromHome + fromProjects
    }

    static func editorRoots(scopeRoot: URL) -> [(DevLeftover.Kind, URL)] {
        editorStorageRoots.flatMap { kind, relative in
            ["Library/" + relative, relative].map { (kind, scopeRoot.appendingPathComponent($0, isDirectory: true)) }
        }
        .filter { GitWorktreeRegistration.entryKind($0.1.path, followingLinks: false) == .directory }
    }

    /// The local project folder an editor entry's `workspace.json` names. Nil for an empty
    /// window or a remote workspace, whose existence cannot be checked.
    static func editorProjectPath(_ entry: URL) -> String? {
        guard let data = FileManager.default.contents(atPath: entry.appendingPathComponent("workspace.json").path),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let raw = (json["folder"] as? String) ?? (json["workspace"] as? String),
              let url = URL(string: raw), url.isFileURL, !url.path.isEmpty else { return nil }
        return url.path
    }

    /// True only when the lookup itself says the path does not exist; a folder the app cannot
    /// reach, or one on a drive that is not plugged in, counts as still there.
    static func isConfirmedMissing(_ path: String) -> Bool {
        guard !GitWorktreeRegistration.isOnUnmountedVolume(path) else { return false }
        return GitWorktreeRegistration.entryKind(path, followingLinks: false) == .missing
    }

    /// `<root>/<a>/<b>` leaves with a `.git`, or `<root>/<a>` itself when it has one and no
    /// child does. Grouping folders are never leaves, so a live checkout is never swept with an orphan.
    static func twoLevelLeaves(in root: URL) -> [URL] {
        subdirectories(of: root, includingHidden: false).flatMap { group -> [URL] in
            let children = subdirectories(of: group, includingHidden: false).filter(hasGitMarker)
            if !children.isEmpty { return children }
            return hasGitMarker(group) ? [group] : []
        }
    }

    /// Dot-names are skipped by name: `.skipsHiddenFiles` also drops folders with the hidden flag.
    static func subdirectories(of url: URL, includingHidden: Bool) -> [URL] {
        guard let entries = try? FileManager.default.contentsOfDirectory(
            at: url, includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey]
        ) else { return [] }
        return entries.compactMap { entry -> URL? in
            guard includingHidden || !entry.lastPathComponent.hasPrefix(".") else { return nil }
            let values = try? entry.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
            guard values?.isDirectory == true, values?.isSymbolicLink != true else { return nil }
            return url.appendingPathComponent(entry.lastPathComponent, isDirectory: true)
        }
        .sorted { $0.path < $1.path }
    }

    static func hasGitMarker(_ url: URL) -> Bool {
        FileManager.default.fileExists(atPath: url.appendingPathComponent(".git").path)
    }

    static func hasGitLock(_ worktree: URL) -> Bool {
        guard let admin = GitWorktreeRegistration.linkedGitDirectory(of: worktree) else { return false }
        return ["index.lock", "HEAD.lock", "locked"].contains {
            FileManager.default.fileExists(atPath: admin.appendingPathComponent($0).path)
        }
    }
}
