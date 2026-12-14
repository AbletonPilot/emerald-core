// Cases adapted from Purge's GitWorktreeRegistrationTests, AgentWorktreeScanPolicyTests and
// editor workspace storage tests (https://github.com/jithin-sabu/purge-app,
// commit 7ef669531addc5e8992104895dac23949c2b685f). MIT License, Copyright (c) 2026 Jithin Sabu.

import XCTest

@testable import EmeraldCore

final class DevLeftoverScannerTests: XCTestCase {
    private var scope: URL!
    private let fm = FileManager.default

    override func setUpWithError() throws {
        scope = fm.temporaryDirectory.appendingPathComponent("leftovers-\(UUID().uuidString)", isDirectory: true)
        try fm.createDirectory(at: scope, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? fm.removeItem(at: scope)
    }

    private func write(_ text: String, to url: URL) throws {
        try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try text.write(to: url, atomically: true, encoding: .utf8)
    }

    /// `repo` with a linked worktree at `worktree`, registered the way `git worktree add` does.
    @discardableResult
    private func link(_ worktree: URL, repo: URL, id: String) throws -> URL {
        let admin = repo.appendingPathComponent(".git/worktrees/\(id)", isDirectory: true)
        try write("gitdir: \(admin.path)\n", to: worktree.appendingPathComponent(".git"))
        try write("\(worktree.path)/.git\n", to: admin.appendingPathComponent("gitdir"))
        try write("ref: refs/heads/main\n", to: repo.appendingPathComponent(".git/HEAD"))
        return admin
    }

    private func scan(projects: [URL] = []) -> DevLeftoverScanner.Result {
        DevLeftoverScanner.scan(scopeRoot: scope, projectRoots: projects, sizeEntryLimit: 1_000)
    }

    func testARegisteredWorktreeIsNeverListedHoweverOld() throws {
        let repo = scope.appendingPathComponent("app")
        let worktree = repo.appendingPathComponent(".claude/worktrees/feature")
        try link(worktree, repo: repo, id: "feature")
        try fm.setAttributes([.modificationDate: Date.distantPast], ofItemAtPath: worktree.path)
        XCTAssertEqual(GitWorktreeRegistration.state(of: worktree, scopeRoot: scope), .registered)
        XCTAssertTrue(scan(projects: [repo]).items.isEmpty)
    }

    func testAWorktreeItsRepositoryDroppedIsListedWithTheMissingEntry() throws {
        let repo = scope.appendingPathComponent("app")
        let worktree = repo.appendingPathComponent(".claude/worktrees/feature")
        let admin = try link(worktree, repo: repo, id: "feature")
        try write("x", to: worktree.appendingPathComponent("main.swift"))
        try fm.removeItem(at: admin)

        let items = scan(projects: [repo]).items
        XCTAssertEqual(items.map(\.path.lastPathComponent), ["feature"])
        XCTAssertEqual(items.first?.kind, .orphanedWorktree)
        XCTAssertEqual(items.first?.evidencePath, admin.standardizedFileURL.path)
    }

    func testAStrayCopyOfALiveWorktreeIsOrphaned() throws {
        let repo = scope.appendingPathComponent("app")
        let live = scope.appendingPathComponent(".cursor/worktrees/app/live")
        let admin = try link(live, repo: repo, id: "live")
        let copy = scope.appendingPathComponent(".cursor/worktrees/app/copy")
        try write("gitdir: \(admin.path)\n", to: copy.appendingPathComponent(".git"))

        XCTAssertEqual(GitWorktreeRegistration.state(of: live, scopeRoot: scope), .registered)
        XCTAssertEqual(GitWorktreeRegistration.state(of: copy, scopeRoot: scope), .orphaned)
        XCTAssertEqual(scan().items.map(\.path.lastPathComponent), ["copy"])
    }

    func testAnythingShortOfProofStaysUnknown() throws {
        // A full clone has its own history.
        let clone = scope.appendingPathComponent(".codex/worktrees/1a2b/clone")
        try fm.createDirectory(at: clone.appendingPathComponent(".git"), withIntermediateDirectories: true)
        XCTAssertEqual(GitWorktreeRegistration.state(of: clone, scopeRoot: scope), .unknown)
        // A repository outside the chosen folder cannot be checked.
        let outside = fm.temporaryDirectory.appendingPathComponent("outside-\(UUID().uuidString)")
        defer { try? fm.removeItem(at: outside) }
        let worktree = scope.appendingPathComponent(".codex/worktrees/9z/app")
        try write("gitdir: \(outside.path)/.git/worktrees/app\n", to: worktree.appendingPathComponent(".git"))
        XCTAssertEqual(GitWorktreeRegistration.state(of: worktree, scopeRoot: scope), .unknown)
        XCTAssertTrue(scan().items.isEmpty)
    }

    func testAWorktreeGitHoldsALockOnIsSkippedAsInUse() throws {
        let repo = scope.appendingPathComponent("app")
        let live = scope.appendingPathComponent("conductor/workspaces/app/live")
        let admin = try link(live, repo: repo, id: "live")
        let copy = scope.appendingPathComponent("conductor/workspaces/app/copy")
        try write("gitdir: \(admin.path)\n", to: copy.appendingPathComponent(".git"))
        try write("", to: admin.appendingPathComponent("index.lock"))

        let result = scan()
        XCTAssertTrue(result.items.isEmpty)
        XCTAssertEqual(result.skippedInUse, 1)
    }

    func testEditorDataIsListedOnlyWhenItsProjectIsProvablyGone() throws {
        let storage = scope.appendingPathComponent("Library/Application Support/Code/User/workspaceStorage")
        let existing = scope.appendingPathComponent("Projects/kept")
        try fm.createDirectory(at: existing, withIntermediateDirectories: true)
        let gone = scope.appendingPathComponent("Projects/deleted")
        try write(#"{"folder":"\#(existing.absoluteString)"}"#, to: storage.appendingPathComponent("aaa/workspace.json"))
        try write(#"{"folder":"\#(gone.absoluteString)"}"#, to: storage.appendingPathComponent("bbb/workspace.json"))
        try write(#"{"folder":"vscode-remote://ssh-remote+box/home/me/app"}"#, to: storage.appendingPathComponent("ccc/workspace.json"))
        try fm.createDirectory(at: storage.appendingPathComponent("ddd"), withIntermediateDirectories: true)

        let items = scan().items
        XCTAssertEqual(items.map(\.path.lastPathComponent), ["bbb"])
        XCTAssertEqual(items.first?.kind, .vsCodeWorkspace)
        XCTAssertEqual(items.first?.evidencePath, gone.path)
    }

    func testTheProjectsScreenLooksUpEveryLeftoverStringByItsFullKey() throws {
        // An interpolated LocalizationValue looks up "devleftovers.kind.%@" and shows the raw key.
        let source = try String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Features/Cleanup/DevProjectsView.swift"), encoding: .utf8)
        XCTAssertFalse(source.contains(#"LocalizationValue("devleftovers"#))
        for kind in ["orphanedWorktree", "vsCodeWorkspace", "cursorWorkspace"] {
            XCTAssertTrue(source.contains(#"String(localized: "devleftovers.kind.\#(kind)")"#), kind)
            let key = "devleftovers.kind.\(kind)"
            XCTAssertNotEqual(Bundle.main.localizedString(forKey: key, value: nil, table: nil), key)
        }
    }

    func testCursorDataIsFoundWhenTheChosenFolderIsTheLibrary() throws {
        let storage = scope.appendingPathComponent("Application Support/Cursor/User/workspaceStorage")
        let gone = scope.appendingPathComponent("gone")
        try write(#"{"folder":"\#(gone.absoluteString)"}"#, to: storage.appendingPathComponent("e1/workspace.json"))
        XCTAssertEqual(scan().items.map(\.kind), [.cursorWorkspace])
    }
}
