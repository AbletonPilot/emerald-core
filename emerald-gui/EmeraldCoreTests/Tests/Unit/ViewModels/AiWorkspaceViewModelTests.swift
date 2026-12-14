import CryptoKit
import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// AI Workspace state and the live read path on synthetic folders in the test's own temporary
/// folder: no real session folder, bookmark, write or network request.
@MainActor
final class AiWorkspaceViewModelTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!

    override func setUp() {
        super.setUp()
        suite = "com.emeraldcore.app.tests.aiWorkspace.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
        super.tearDown()
    }

    private func session(_ tool: FfiAiTool, _ id: String, _ project: String?, bytes: UInt64 = 10,
                         modified: Int64 = 100, conversations: UInt32 = 1) -> FfiAiSession {
        FfiAiSession(tool: tool, id: id, file: "f/\(id).jsonl", project: project, branch: "main", version: nil, started: nil,
                     modified: modified, bytes: bytes, subagentFiles: 0, conversations: conversations)
    }

    private func engine(scans: [FfiAiTool: FfiAiScan] = [:], editors: [FfiAiSession] = [],
                        presence: [String: AiProjectPresence] = [:], failing: Set<FfiAiTool> = [],
                        delay: Duration? = nil) -> AiWorkspaceViewModel.Engine {
        AiWorkspaceViewModel.Engine(
            scan: { _, tool, _ in
                if let delay { try await Task.sleep(for: delay) }
                if failing.contains(tool) { throw FileAccessError.denied }
                return scans[tool] ?? FfiAiScan(foundStore: false, sessions: [], unlinked: 0, compressed: 0,
                                                 compressedBytes: 0, unreadable: 0, truncated: false, cancelled: false)
            },
            editors: { _, _ in editors },
            projects: { EmeraldBridge.shared.aiWorkspaceProjects($0) },
            presence: { paths, _ in paths.reduce(into: [:]) { $0[$1] = presence[$1] ?? .unknown } },
            orphanWorktrees: { _ in (1, 2048) })
    }

    private func found(_ sessions: [FfiAiSession], unlinked: UInt32 = 0) -> FfiAiScan {
        FfiAiScan(foundStore: true, sessions: sessions, unlinked: unlinked, compressed: 0, compressedBytes: 0,
                  unreadable: 0, truncated: false, cancelled: false)
    }

    private func settle(_ model: AiWorkspaceViewModel) async {
        for _ in 0..<200 where model.phase == .scanning {
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    // MARK: - Choosing records and moving them to the Trash

    private let now: Int64 = 100_000_000

    /// Records what the engine was asked; admits every record at 10 bytes; refuses tools in `refuse`.
    private final class TrashRecorder: @unchecked Sendable {
        private let lock = NSLock()
        private var _reviews: [String] = []
        private var _trashes: [String] = []
        private var _refuse: Set<String> = []
        private var _running: Set<FfiAiTool> = []
        var reviews: [String] { lock.withLock { _reviews } }
        var trashes: [String] { lock.withLock { _trashes } }
        var refuse: Set<String> {
            get { lock.withLock { _refuse } }
            set { lock.withLock { _refuse = newValue } }
        }
        var running: Set<FfiAiTool> {
            get { lock.withLock { _running } }
            set { lock.withLock { _running = newValue } }
        }

        func review(_ grant: String, _ tool: FfiAiTool, _ files: [String]) -> FfiDevProjectReview {
            lock.withLock { _reviews.append("\(grant)|\(tool.storageName)|\(files.joined(separator: ","))") }
            return FfiDevProjectReview(reviewId: "r-\(tool.storageName)", entries: files.map {
                FfiDevProjectEntry(candidateId: "id-" + $0, logicalSize: 10, refusal: nil, deletesAtOnce: false)
            }, cleanupAvailable: true)
        }

        func trash(_ grant: String, _ review: String, _ ids: [String]) throws -> FfiSystemJunkCleanupResult {
            if refuse.contains(review) { throw FileAccessError.denied }
            lock.withLock { _trashes.append("\(grant)|\(review)|\(ids.joined(separator: ","))") }
            let moved = UInt64(ids.count)
            return FfiSystemJunkCleanupResult(
                summary: FfiCleanupResult(filesDeleted: moved, plannedFiles: moved, isDryRun: false, bytesFreed: 0,
                                          logicalBytesRemoved: moved * 10, availableCapacityDelta: 0,
                                          availableCapacityMeasured: false, bytesReadyToReclaim: moved * 10,
                                          mode: .trash, errors: [], durationSecs: 0.1),
                terminal: .completed, failedFiles: 0, notAttemptedFiles: 0, failureReason: nil)
        }
    }

    private func cleanable(_ recorder: TrashRecorder, scans: [FfiAiTool: FfiAiScan], editors: [FfiAiSession] = [],
                           presence: [String: AiProjectPresence] = [:]) async -> AiWorkspaceViewModel {
        var engine = engine(scans: scans, editors: editors, presence: presence)
        engine.now = { [now] in now }
        engine.runningEditors = { recorder.running }
        engine.review = { grant, tool, files in recorder.review(grant, tool, files) }
        engine.trash = { grant, review, ids, _ in try recorder.trash(grant, review, ids) }
        let model = AiWorkspaceViewModel(engine: engine, defaults: defaults)
        model.setGrantID("g-claude", for: .claudeCode)
        model.setGrantID("g-codex", for: .codex)
        model.scan(libraryGrantID: "g-library", savedGrantIDs: [])
        await settle(model)
        return model
    }

    func testNothingIsChosenAtFirstAndAToolOrProjectCheckChoosesWhatCanBeChosen() async {
        let recorder = TrashRecorder()
        recorder.running = [.vsCode]
        let model = await cleanable(recorder, scans: [
            .claudeCode: found([session(.claudeCode, "c1", "/w/shop", modified: now - 7_200),
                                session(.claudeCode, "c2", "/w/shop", modified: now - 60)]),
            .codex: found([session(.codex, "x1", "/w/api", modified: now - 7_200),
                           session(.codex, "x2", nil, modified: now - 7_200)], unlinked: 1),
        ], editors: [session(.vsCode, "ws", "/w/shop", modified: now - 7_200)])
        XCTAssertTrue(model.selectedKeys.isEmpty, "nothing is chosen until the user chooses")
        let claude = model.sessions(of: .claudeCode)
        XCTAssertEqual(model.block(claude.first { $0.id == "c2" }!), .inUse, "written a minute ago")
        XCTAssertEqual(model.block(model.sessions(of: .vsCode)[0]), .editorRunning)

        model.toggle(claude)
        XCTAssertEqual(model.selection(of: claude), .all, "all that can be chosen now")
        XCTAssertEqual(model.selectedSessions.map(\.id), ["c1"])
        let codex = model.sessions(of: .codex)
        model.toggle(codex)
        XCTAssertEqual(Set(model.selectedSessions.map(\.id)), ["c1", "x1", "x2"], "all of Codex, no project included")
        model.toggle([codex.first { $0.id == "x1" }!])
        XCTAssertEqual(model.selection(of: codex), .some)
        XCTAssertEqual(model.selection(of: model.sessions(in: "/w/shop")), .all)
        model.toggle(model.sessions(of: .vsCode))
        XCTAssertEqual(model.selection(of: model.sessions(of: .vsCode)), .none, "a running editor's workspace stays")
        XCTAssertEqual(model.selectedBytes, 20)
    }

    func testTheUnusedFilterAndTheNoProjectRow() async {
        let model = await cleanable(TrashRecorder(), scans: [
            .codex: found([session(.codex, "old", "/w/old", modified: now - 200 * 86_400),
                           session(.codex, "new", "/w/new", modified: now - 86_400),
                           session(.codex, "loose", nil, modified: now - 300 * 86_400)], unlinked: 1),
        ], presence: ["/w/old": .present, "/w/new": .present])
        XCTAssertEqual(model.unusedCount, 1)
        XCTAssertEqual(model.rowCount(.all), 3, "two projects and the no-project row")
        XCTAssertEqual(model.rowCount(.unused), 2, "the old project and the old no-project row")
        model.filter = .unused
        XCTAssertEqual(model.visibleProjects.map(\.path), ["/w/old"])
        XCTAssertTrue(model.showsUnlinkedRow, "the no-project row is old too")
        XCTAssertEqual(model.unlinkedProject?.usage.map(\.tool), [.codex])
        model.selectedPath = AiWorkspaceViewModel.noProjectKey
        XCTAssertEqual(model.selected?.path, AiWorkspaceViewModel.noProjectKey)
        XCTAssertEqual(model.sessions(in: AiWorkspaceViewModel.noProjectKey).map(\.id), ["loose"])
        model.filter = .unknown
        XCTAssertFalse(model.showsUnlinkedRow)
    }

    func testReviewAsksTheEngineToolByToolAndOneConfirmationMovesToTheTrash() async throws {
        let recorder = TrashRecorder()
        let model = await cleanable(recorder, scans: [
            .claudeCode: found([session(.claudeCode, "c1", "/w/shop", modified: now - 7_200)]),
            .codex: found([session(.codex, "x1", "/w/shop", modified: now - 7_200),
                           session(.codex, "x2", nil, modified: now - 7_200)], unlinked: 1),
        ], editors: [session(.cursor, "cw", "/w/landing", modified: now - 7_200)])
        model.toggle(model.sessions)
        await model.review()
        XCTAssertEqual(recorder.reviews, ["g-claude|claudeCode|f/c1.jsonl", "g-codex|codex|f/x1.jsonl,f/x2.jsonl",
                                          "g-library|cursor|f/cw.jsonl"])
        let confirmation = try XCTUnwrap(model.confirmation)
        XCTAssertEqual(confirmation.count, 4)
        XCTAssertTrue(confirmation.items.allSatisfy(\.trash), "conversations are never deleted at once")
        XCTAssertTrue(confirmation.items.contains {
            $0.group == String(format: String(localized: "aiWorkspace.confirm.group"), "Codex", FfiAiTool.codex.unitText(2))
        }, "one group per tool, with its count")
        XCTAssertEqual(confirmation.notes, [String(localized: "aiWorkspace.confirm.resume")])
        XCTAssertEqual(recorder.trashes, [], "nothing moves before the confirmation")

        await model.confirm()
        XCTAssertEqual(recorder.trashes, ["g-claude|r-claudeCode|id-f/c1.jsonl",
                                          "g-codex|r-codex|id-f/x1.jsonl,id-f/x2.jsonl",
                                          "g-library|r-cursor|id-f/cw.jsonl"])
        XCTAssertTrue(model.showCleanupResult)
        XCTAssertEqual(model.cleanupResult?.summary.filesDeleted, 4)
        XCTAssertEqual(model.cleanupResult?.terminal, .completed)
        XCTAssertTrue(model.selectedKeys.isEmpty)
        await model.confirm()
        XCTAssertEqual(recorder.trashes.count, 3, "the confirmation runs once")
    }

    func testCancellingTheConfirmationMovesNothingAndKeepsTheChoice() async {
        let recorder = TrashRecorder()
        let model = await cleanable(recorder, scans: [
            .codex: found([session(.codex, "x1", "/w/api", modified: now - 7_200)]),
        ])
        model.toggle(model.sessions)
        await model.review()
        XCTAssertNotNil(model.confirmation)
        model.cancelConfirmation()
        await model.confirm()
        XCTAssertEqual(recorder.trashes, [])
        XCTAssertEqual(model.selectedKeys.count, 1, "Cancel keeps the choice")
    }

    func testTheConfirmationCountsOnlyInUseSessionsACheckedGroupLeftOut() async throws {
        let recorder = TrashRecorder()
        let model = await cleanable(recorder, scans: [
            .claudeCode: found([session(.claudeCode, "c-busy", "/w/shop", modified: now - 60)]),
            .codex: found([session(.codex, "x-busy", "/w/shop", modified: now - 60),
                           session(.codex, "x-old", "/w/shop", modified: now - 7_200)]),
        ])
        let leftOut = { (count: Int) in String(format: String(localized: "aiWorkspace.inUse.leftOut"), count) }

        model.toggle([model.sessions.first { $0.id == "x-old" }!])
        await model.review()
        XCTAssertEqual(try XCTUnwrap(model.confirmation).notes, [String(localized: "aiWorkspace.confirm.resume")],
                       "one session checked by itself leaves nothing out")
        model.cancelConfirmation()

        model.toggle(model.sessions(of: .codex))
        model.toggle(model.sessions(of: .codex))
        XCTAssertEqual(model.selectedSessions.map(\.id), ["x-old"], "Codex checked: its idle session only")
        await model.review()
        XCTAssertEqual(try XCTUnwrap(model.confirmation).notes.last, leftOut(1),
                       "the Codex check left out its own busy session, not Claude Code's")
        model.cancelConfirmation()

        model.toggle(model.sessions(of: .codex))
        XCTAssertTrue(model.selectedSessions.isEmpty, "Codex unchecked")
        model.toggle(model.sessions(in: "/w/shop"))
        await model.review()
        XCTAssertEqual(try XCTUnwrap(model.confirmation).notes.last, leftOut(2), "the project check left out both")
    }

    func testAToolTheEngineRefusesMakesTheReceiptPartial() async {
        let recorder = TrashRecorder()
        recorder.refuse = ["r-codex"]
        let model = await cleanable(recorder, scans: [
            .claudeCode: found([session(.claudeCode, "c1", "/w/shop", modified: now - 7_200)]),
            .codex: found([session(.codex, "x1", "/w/api", modified: now - 7_200),
                           session(.codex, "x2", "/w/api", modified: now - 7_200)]),
        ])
        model.toggle(model.sessions)
        await model.review()
        await model.confirm()
        XCTAssertEqual(model.cleanupResult?.terminal, .partial)
        XCTAssertEqual(model.cleanupResult?.summary.filesDeleted, 1)
        XCTAssertEqual(model.cleanupResult?.summary.plannedFiles, 3)
        XCTAssertEqual(model.cleanupResult?.notAttemptedFiles, 2)
    }

    func testAnEditorOpenedSinceTheScanKeepsItsWorkspacesOutOfTheReview() async {
        let recorder = TrashRecorder()
        let model = await cleanable(recorder, scans: [:],
                                    editors: [session(.vsCode, "ws", "/w/shop", modified: now - 7_200)])
        model.toggle(model.sessions(of: .vsCode))
        XCTAssertEqual(model.selectedKeys.count, 1)
        recorder.running = [.vsCode]
        await model.review()
        XCTAssertEqual(recorder.reviews, [], "the open editor's workspace is not even asked about")
        XCTAssertNil(model.confirmation)
        XCTAssertEqual(model.notice, String(localized: "aiWorkspace.review.none"))
    }

    func testToolsAndEditorsAreGroupedByProjectWithPresence() async {
        let model = AiWorkspaceViewModel(engine: engine(
            scans: [.claudeCode: found([session(.claudeCode, "c1", "/w/shop", modified: 300)]),
                    .codex: found([session(.codex, "x1", "/w/shop/", bytes: 90), session(.codex, "x2", "/w/gone"),
                                   session(.codex, "x3", nil)], unlinked: 1)],
            editors: [session(.vsCode, "ws", "/w/shop", bytes: 5, conversations: 3)],
            presence: ["/w/shop": .present, "/w/gone": .missing]), defaults: defaults)
        model.setGrantID("g-claude", for: .claudeCode)
        model.setGrantID("g-codex", for: .codex)
        model.scan(libraryGrantID: "g-library", savedGrantIDs: [])
        await settle(model)
        XCTAssertEqual(model.phase, .loaded)
        XCTAssertEqual(model.projects.map(\.path), ["/w/shop", "/w/gone"], "most recent first")
        XCTAssertEqual(model.projects[0].usage.map(\.tool), [.claudeCode, .codex, .vsCode])
        XCTAssertEqual(model.sessionsByProject["/w/shop"]?.first?.id, "c1", "latest first")
        XCTAssertEqual(Set(model.sessionsByProject["/w/shop"]?.map(\.id) ?? []), ["c1", "x1", "ws"])
        XCTAssertEqual(model.totals[.codex], .init(conversations: 3, bytes: 110))
        // One meaning of "session" (stage45): a workspace record counts once, whatever chats it holds.
        XCTAssertEqual(model.totals[.vsCode], .init(conversations: 1, bytes: 5))
        XCTAssertEqual(model.unlinked, 1)
        XCTAssertEqual(model.orphanWorktrees.count, 1)
        XCTAssertEqual(model.count(.missing), 1)
        model.filter = .missing
        XCTAssertEqual(model.visibleProjects.map(\.path), ["/w/gone"])
    }

    func testUnknownProjectsAreCountedAndRecheckedAfterAllowingAFolder() async {
        let result = found([session(.codex, "x", "/v/client")])
        let model = AiWorkspaceViewModel(engine: AiWorkspaceViewModel.Engine(
            scan: { _, _, _ in result },
            editors: { _, _ in [] },
            projects: { EmeraldBridge.shared.aiWorkspaceProjects($0) },
            presence: { paths, grants in paths.reduce(into: [:]) { $0[$1] = grants.contains("parent") ? .present : .unknown } },
            orphanWorktrees: { _ in (0, 0) }), defaults: defaults)
        model.setGrantID("g", for: .codex)
        model.scan(libraryGrantID: nil, savedGrantIDs: [])
        await settle(model)
        XCTAssertEqual(model.count(.unknown), 1)
        model.recheckPresence(savedGrantIDs: ["parent"])
        for _ in 0..<100 where model.count(.unknown) > 0 { try? await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(model.count(.unknown), 0)
        XCTAssertEqual(model.count(.present), 1)
    }

    func testAFolderWithoutSessionsIsANoteAndAllFailingIsAFailure() async {
        let model = AiWorkspaceViewModel(engine: engine(scans: [.codex: found([session(.codex, "x", "/w/a")])]),
                                         defaults: defaults)
        model.setGrantID("g1", for: .claudeCode)
        model.setGrantID("g2", for: .codex)
        model.scan(libraryGrantID: nil, savedGrantIDs: [])
        await settle(model)
        XCTAssertEqual(model.emptyFolders, [.claudeCode])
        let failing = AiWorkspaceViewModel(engine: engine(failing: [.claudeCode, .codex]), defaults: defaults)
        failing.scan(libraryGrantID: nil, savedGrantIDs: [])
        await settle(failing)
        XCTAssertEqual(failing.phase, .failed)
    }

    func testStopDropsALateResult() async {
        let model = AiWorkspaceViewModel(engine: engine(scans: [.codex: found([session(.codex, "x", "/w/a")])],
                                                        delay: .milliseconds(150)), defaults: defaults)
        model.setGrantID("g", for: .codex)
        model.scan(libraryGrantID: nil, savedGrantIDs: [])
        XCTAssertEqual(model.phase, .scanning)
        model.stop()
        XCTAssertEqual(model.phase, .idle)
        try? await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(model.phase, .idle)
        XCTAssertTrue(model.projects.isEmpty)
    }

    func testAChoiceWhoseFolderAccessWasRemovedGivesWayToTheHomeFolder() {
        let model = AiWorkspaceViewModel(engine: engine(), defaults: defaults)
        model.homeGrantID = "home"
        model.grantedFolderIDs = ["home", "other"]
        model.setGrantID("removed", for: .claudeCode)
        XCTAssertEqual(model.grantID(for: .claudeCode), "home/.claude")
        model.setGrantID("other", for: .claudeCode)
        XCTAssertEqual(model.grantID(for: .claudeCode), "other")
        model.setGrantID("home/work/.claude", for: .claudeCode)
        XCTAssertEqual(model.grantID(for: .claudeCode), "home/work/.claude", "a folder inside home stays")
    }

    func testTheChosenFolderIsAGrantIdInTheAppsOwnStorage() {
        let model = AiWorkspaceViewModel(engine: engine(), defaults: defaults)
        XCTAssertFalse(model.hasSessionFolder)
        model.setGrantID("grant-1", for: .codex)
        XCTAssertEqual(defaults.string(forKey: "appStore.aiWorkspace.grant.codex.v1"), "grant-1")
        XCTAssertTrue(model.hasSessionFolder)
        model.setGrantID(nil, for: .codex)
        XCTAssertFalse(model.hasSessionFolder)
    }

    // MARK: - Live read path on synthetic folders

    private static let marker = "BODY-MARKER-AIW"

    private func write(_ root: URL, _ path: String, _ text: String) throws {
        let url = root.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(text.utf8).write(to: url)
    }

    private func snapshot(_ root: URL) -> [String: String] {
        var out: [String: String] = [:]
        let enumerator = FileManager.default.enumerator(at: root, includingPropertiesForKeys: [.contentModificationDateKey])
        while let url = enumerator?.nextObject() as? URL {
            guard let data = try? Data(contentsOf: url) else { continue }
            let date = (try? url.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            out[url.path] = SHA256.hash(data: data).description + "@\(date.timeIntervalSince1970)"
        }
        return out
    }

    /// The engine, editor reader and presence check on synthetic folders: no request reaches
    /// URL loading, no file changes, and no body text appears in any result.
    func testLiveReadOfSyntheticFoldersSendsNothingWritesNothingAndKeepsNoBody() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("aiw-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let codex = root.appendingPathComponent(".codex")
        let project = root.appendingPathComponent("work/shop")
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        try write(codex, "sessions/2026/11/02/rollout-1.jsonl",
                  #"{"type":"session_meta","payload":{"id":"c1","cwd":"\#(project.path)","timestamp":"2026-11-02T09:00:00Z","base_instructions":{"text":"\#(Self.marker)"}}}"#
                  + "\n" + #"{"type":"response_item","payload":{"text":"\#(Self.marker)"}}"# + "\n")
        try write(codex, "auth.json", #"{"token":"\#(Self.marker)"}"#)
        let library = root.appendingPathComponent("Library")
        try write(library, "Application Support/Code/User/workspaceStorage/ws1/workspace.json",
                  #"{"folder":"file://\#(root.path)/work/gone"}"#)
        try write(library, "Application Support/Code/User/workspaceStorage/ws1/chatSessions/a.json",
                  #"{"requests":[{"message":"\#(Self.marker)"}]}"#)
        let before = snapshot(root)
        URLProtocol.registerClass(NoNetwork.self)
        defer { URLProtocol.unregisterClass(NoNetwork.self) }
        // The recorder sees URL loading: a request is caught and failed in-process, no socket.
        _ = try? await URLSession.shared.data(from: URL(string: "https://aiw.invalid/probe")!)
        XCTAssertGreaterThan(NoNetwork.count, 0)
        NoNetwork.reset()

        let authority = try await EmeraldBridge.shared.registerSelectedRoot(scopedURL: codex)
        defer { EmeraldBridge.shared.revokeSelectedRoot(authorityID: authority.authorityID) }
        let scan = try await EmeraldBridge.shared.scanAiWorkspaceSelectedRoot(
            authorityId: authority.authorityID, tool: .codex, callback: AiWorkspaceProgress(), cancelToken: CancellationToken())
        let editors = LiveAiWorkspaceAccessService.editorWorkspaces(libraryRoot: library, isCancelled: { false })
        let projects = EmeraldBridge.shared.aiWorkspaceProjects(scan.sessions + editors)
        let presence = await LiveAiWorkspaceAccessService().presence(of: projects.map(\.path), grantIDs: [])

        XCTAssertEqual(scan.sessions.map(\.project), [project.path])
        XCTAssertEqual(scan.sessions.map(\.file), ["sessions/2026/11/02/rollout-1.jsonl"])
        XCTAssertEqual(editors.map(\.conversations), [1], "one workspace")
        XCTAssertEqual(editors.map(\.file), ["Application Support/Code/User/workspaceStorage/ws1"])
        XCTAssertEqual(presence[project.path], .present)
        XCTAssertEqual(presence["\(root.path)/work/gone"], .missing)
        XCTAssertEqual(NoNetwork.count, 0, "no request reached URL loading")
        XCTAssertEqual(snapshot(root), before, "nothing written")
        for value in [String(describing: scan), String(describing: editors), String(describing: projects)] {
            XCTAssertFalse(value.contains(Self.marker))
        }
    }

    /// A Codex worktree whose repository is gone counts once, from `.codex` or from its `sessions`.
    func testCodexOrphanWorktreesUseDevJunksDetection() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("aiw-wt-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let codex = root.appendingPathComponent(".codex")
        try write(codex, "sessions/2026/11/02/rollout-1.jsonl", "{}\n")
        try write(codex, "worktrees/a1/shop/.git", "gitdir: \(root.path)/gone/.git/worktrees/shop\n")
        try write(codex, "worktrees/a1/shop/main.swift", String(repeating: "x", count: 4096))
        let fromRoot = LiveAiWorkspaceAccessService.codexOrphanWorktrees(codexRoot: codex)
        XCTAssertEqual(fromRoot.count, 1)
        XCTAssertGreaterThan(fromRoot.bytes, 0)
        XCTAssertEqual(LiveAiWorkspaceAccessService.codexOrphanWorktrees(codexRoot: codex.appendingPathComponent("sessions")).count, 1)
        try FileManager.default.createDirectory(at: root.appendingPathComponent("gone/.git/worktrees/shop"),
                                                withIntermediateDirectories: true)
        try write(root, "gone/.git/worktrees/shop/gitdir", "\(codex.path)/worktrees/a1/shop/.git\n")
        XCTAssertEqual(LiveAiWorkspaceAccessService.codexOrphanWorktrees(codexRoot: codex).count, 0, "registered again")
    }

    /// Home, a tool's own folder, the Library and settings repositories are not projects;
    /// a tool's worktree inside a hidden folder still is.
    func testHomeAndSettingsFoldersAreToldFromProjects() {
        let home = "/Users/demo"
        for path in ["/Users/demo", "/Users/demo/", "/Users/demo/.claude", "/Users/demo/.codex/sessions",
                     "/Users/demo/.config/tool", "/Users/demo/Library/Application Support/X",
                     "/Users/demo/Projects/agent-config", "/Users/demo/dotfiles", "/Volumes/W/team_config"] {
            XCTAssertTrue(AiWorkspaceViewModel.isSettingsFolder(path, home: home), path)
        }
        for path in ["/Users/demo/Projects/shop-web", "/Users/demo/.codex/worktrees/a1/shop",
                     "/Users/demo/Projects/configurator", "/Users/demonstration", "/Volumes/W/api"] {
            XCTAssertFalse(AiWorkspaceViewModel.isSettingsFolder(path, home: home), path)
        }
    }

    func testEveryAiWorkspaceStringIsTranslated() throws {
        let keys = ["sidebar.item.aiWorkspace", "aiWorkspace.title", "aiWorkspace.info", "aiWorkspace.hiddenHint",
                    "aiWorkspace.unknown.note", "aiWorkspace.allowParent", "aiWorkspace.devJunk", "aiWorkspace.purpose.sessions",
                    "aiWorkspace.purpose.editor", "aiWorkspace.presence.unknown", "aiWorkspace.usage", "folderAccess.panel.hidden"]
        let bundle = Bundle(for: AppState.self)
        for language in ["en", "ko", "ja", "zh-Hans", "fr", "de", "es"] {
            let path = try XCTUnwrap(bundle.path(forResource: language, ofType: "lproj"), language)
            let localized = try XCTUnwrap(Bundle(path: path))
            for key in keys {
                XCTAssertNotEqual(localized.localizedString(forKey: key, value: "∅", table: nil), "∅", "\(language) misses \(key)")
            }
        }
    }
}

/// Counts every request URL loading sees and fails it in-process: no socket is opened.
/// Chips and the detail pane use the same unit: sessions for the CLIs, workspaces for editors.
final class AiWorkspaceUnitTests: XCTestCase {
    func testEachToolCountsInOneUnitEverywhere() {
        XCTAssertEqual(FfiAiTool.claudeCode.unitText(13), "Sessions: 13")
        XCTAssertEqual(FfiAiTool.codex.unitText(20), "Sessions: 20")
        for editor: FfiAiTool in [.vsCode, .cursor, .windsurf] {
            XCTAssertEqual(editor.unitText(1), "Workspaces: 1", "\(editor)")
        }
        let source = try? String(contentsOf: SourceContractResources.root
            .appendingPathComponent("EmeraldCore/Features/Cleanup/AiWorkspaceView.swift"), encoding: .utf8)
        XCTAssertEqual(source?.components(separatedBy: "unitText(").count, 3, "the chip and the detail both use unitText")
        XCTAssertTrue(source?.contains("\"aiWorkspace.chip.empty\"") == true, "an empty tool says No records, not a size")
    }
}

final class NoNetwork: URLProtocol, @unchecked Sendable {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var seen = 0
    static var count: Int { lock.withLock { seen } }
    static func reset() { lock.withLock { seen = 0 } }

    override class func canInit(with request: URLRequest) -> Bool {
        lock.withLock { seen += 1 }
        return true
    }

    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        client?.urlProtocol(self, didFailWithError: URLError(.notConnectedToInternet))
    }

    override func stopLoading() {}
}
