#if DEBUG
import Foundation
@preconcurrency import EmeraldRustFFI

/// Synthetic AI Workspace states for UI tests and screenshots: no folder grant, bookmark,
/// session file or network request; review and the Trash are simulated, nothing moves.
/// `-uiTestAiWorkspaceFixture <setup|ready|scanning|results|empty|probe>`. In `results`, VS Code
/// counts as running and one Claude Code session was written just now (in use).
/// `probe` checks presence of synthetic paths in and beside the saved grants (no session folder)
/// and writes only per-class counts to the app's temporary folder.
enum AiWorkspaceFixture: String {
    /// `manySessions`: one project with 1,000 Codex sessions, listed open, for the scrolling
    /// measurement (`-uiTestFrameProbe`); no project is selected, so the list is the scroll view.
    case setup, ready, scanning, results, empty, probe, manySessions

    static let argument = "-uiTestAiWorkspaceFixture"

    static func current(arguments: [String] = ProcessInfo.processInfo.arguments) -> Self? {
        guard let index = arguments.firstIndex(of: argument), arguments.indices.contains(index + 1) else { return nil }
        return Self(rawValue: arguments[index + 1])
    }

    var folders: [(id: String, label: String)] {
        self == .setup ? [] : [("fixture-claude", ".claude"), ("fixture-codex", ".codex")]
    }

    var libraryGrantID: String? { self == .setup ? nil : "fixture-library" }

    @MainActor
    func makeViewModel() -> AiWorkspaceViewModel {
        let suite = "com.emeraldcore.app.tests.aiWorkspace"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        let mode = self
        let engine = AiWorkspaceViewModel.Engine(
            scan: { _, tool, cancel in
                if mode == .scanning {
                    while !cancel.isCancelled() { try await Task.sleep(for: .milliseconds(200)) }
                    throw CancellationError()
                }
                // `-uiTestAiWorkspaceFixtureDelayMs <ms>`: the scan ends later, while another screen is open.
                let arguments = ProcessInfo.processInfo.arguments
                if let index = arguments.firstIndex(of: "-uiTestAiWorkspaceFixtureDelayMs"), arguments.indices.contains(index + 1),
                   let delay = Int(arguments[index + 1]) {
                    try await Task.sleep(for: .milliseconds(delay))
                }
                let all = mode == .manySessions ? Self.thousandSessions : Self.sessions
                let sessions = mode == .empty ? [] : all.filter { $0.tool == tool }
                return FfiAiScan(foundStore: true, sessions: sessions, unlinked: tool == .codex && mode == .results ? 1 : 0,
                                 compressed: 0, compressedBytes: 0, unreadable: 0, truncated: false, cancelled: false)
            },
            editors: { _, _ in mode == .empty ? [] : Self.sessions.filter(\.tool.isEditor) },
            projects: { EmeraldBridge.shared.aiWorkspaceProjects($0) },
            presence: { paths, _ in
                paths.reduce(into: [:]) { $0[$1] = Self.presence[$1] ?? .present }
            },
            orphanWorktrees: { _ in mode == .results ? (2, 1_288_490_188) : (0, 0) },
            review: { _, _, files in
                // Every chosen record is admitted at its listed size; nothing is read.
                FfiDevProjectReview(reviewId: "fixture-review", entries: files.map { file in
                    FfiDevProjectEntry(candidateId: "fixture|" + file,
                                       logicalSize: Self.sessions.first { $0.file == file }?.bytes ?? 0,
                                       refusal: nil, deletesAtOnce: false)
                }, cleanupAvailable: true)
            },
            trash: { _, _, ids, _ in
                let bytes = ids.compactMap { id in Self.sessions.first { "fixture|" + $0.file == id }?.bytes }
                    .reduce(UInt64(0), +)
                return FfiSystemJunkCleanupResult(
                    summary: FfiCleanupResult(filesDeleted: UInt64(ids.count), plannedFiles: UInt64(ids.count),
                                              isDryRun: false, bytesFreed: 0, logicalBytesRemoved: bytes,
                                              availableCapacityDelta: 0, availableCapacityMeasured: false,
                                              bytesReadyToReclaim: bytes, mode: .trash, errors: [], durationSecs: 0.4),
                    terminal: .completed, failedFiles: 0, notAttemptedFiles: 0, failureReason: nil)
            },
            runningEditors: { mode == .results ? [.vsCode] : [] })
        let model = AiWorkspaceViewModel(engine: engine, defaults: defaults, home: Self.home)
        if self != .setup {
            model.setGrantID("fixture-claude", for: .claudeCode)
            model.setGrantID("fixture-codex", for: .codex)
        }
        if self == .manySessions {
            model.expandedProjects = [Self.bigRepo]
            model.selectsFirstProject = false
        }
        if [.scanning, .results, .empty, .manySessions].contains(self) {
            model.scan(libraryGrantID: libraryGrantID, savedGrantIDs: [])
        }
        if self == .probe { Task { await Self.runPresenceProbe() } }
        return model
    }

    private static let day: Int64 = 86_400
    private static let now = Int64(Date().timeIntervalSince1970)

    private static func session(_ tool: FfiAiTool, _ id: String, _ project: String?, _ bytes: UInt64, daysAgo: Int64,
                                subagent: Bool = false, branch: String? = "main") -> FfiAiSession {
        // As the engine lists them: every record is one session; one written today is in use.
        FfiAiSession(tool: tool, id: id, file: "fixture/\(id).jsonl", project: project, branch: branch,
                     version: tool == .codex ? "0.146.0" : "2.1.30",
                     started: now - (daysAgo + 1) * day, modified: now - daysAgo * day, bytes: bytes, subagentFiles: 0,
                     conversations: 1, subagent: subagent, inUse: daysAgo == 0 && !tool.isEditor)
    }

    static let shop = "/Users/demo/Projects/shop-web"
    static let api = "/Users/demo/Projects/api-server"
    static let prototype = "/Users/demo/Archive/old-prototype"
    static let client = "/Volumes/Work/client-demo"
    static let landing = "/Users/demo/Projects/landing-page"
    /// Not projects: the home folder, a tool's own folder and a settings repository.
    static let home = "/Users/demo"
    static let codexHome = "/Users/demo/.codex"
    static let settings = "/Users/demo/Projects/agent-config"

    static let sessions: [FfiAiSession] = {
        var all: [FfiAiSession] = []
        for i: Int64 in 0..<6 { all.append(session(.claudeCode, "claude-shop-\(i)", shop, 8_000_000, daysAgo: i)) }
        for i: Int64 in 0..<3 {
            all.append(session(.codex, "codex-shop-\(i)", shop, 700_000_000, daysAgo: i + 1, branch: "feat/cart"))
        }
        // A Codex subagent run the first shop session started: its own rollout file.
        all.append(session(.codex, "codex-shop-sub", shop, 90_000_000, daysAgo: 1, subagent: true, branch: "feat/cart"))
        for i: Int64 in 0..<12 { all.append(session(.codex, "codex-api-\(i)", api, 780_000_000, daysAgo: i * 2)) }
        for i: Int64 in 0..<2 { all.append(session(.claudeCode, "claude-proto-\(i)", prototype, 60_000_000, daysAgo: 40 + i)) }
        for i: Int64 in 0..<4 { all.append(session(.codex, "codex-client-\(i)", client, 200_000_000, daysAgo: 12 + i)) }
        all.append(session(.vsCode, "vscode-shop", shop, 30_000_000, daysAgo: 3, branch: nil))
        all.append(session(.cursor, "cursor-landing", landing, 22_000_000, daysAgo: 70, branch: nil))
        for i: Int64 in 0..<3 { all.append(session(.claudeCode, "claude-home-\(i)", home, 4_000_000, daysAgo: 5 + i, branch: nil)) }
        all.append(session(.codex, "codex-self", codexHome, 1_500_000, daysAgo: 9, branch: nil))
        for i: Int64 in 0..<2 { all.append(session(.claudeCode, "claude-settings-\(i)", settings, 2_000_000, daysAgo: 20 + i)) }
        // A Codex session whose start names no folder: the "No project info" row.
        all.append(session(.codex, "codex-unlinked", nil, 3_000_000, daysAgo: 200, branch: nil))
        return all
    }()

    static let bigRepo = "/Users/demo/Projects/big-monorepo"

    /// 1,000 Codex sessions in one project, of different sizes and days.
    static let thousandSessions: [FfiAiSession] = (0..<1_000).map { (i: Int) -> FfiAiSession in
        let bytes = UInt64(40_000_000 + (i * 7_919) % 900_000_000)
        return session(.codex, "codex-big-\(i)", bigRepo, bytes, daysAgo: Int64(1 + i % 300), subagent: i % 7 == 0)
    }

    static let presence: [String: AiProjectPresence] = [prototype: .missing, landing: .missing, client: .unknown]

    /// Presence of synthetic paths: each saved grant's own folder and a missing child of it, and
    /// paths outside every grant. Writes `<class>=<present|missing|unknown>` lines only, no paths.
    static func runPresenceProbe() async {
        let store = SecurityScopedBookmarkStore()
        let coordinator = ScopedAccessCoordinator(store: store, resourceAccess: FoundationSecurityScopedResourceAccess())
        let grantIDs = ((try? store.listGrants()) ?? []).filter { $0.state == .granted }.map(\.id)
        var classes: [(String, String)] = []
        for grantID in grantIDs {
            if let root = try? await coordinator.withAccess(grantID: grantID, operation: { $0.standardizedFileURL.path }) {
                classes += [("grant-root", root), ("grant-missing-child", root + "/emerald-aiw-probe-missing")]
            }
        }
        let home = FileManager.userHomeDirectory.path
        classes += [("home-missing", home + "/emerald-aiw-probe-missing"), ("users-shared", "/Users/Shared"),
                    ("unmounted-volume", "/Volumes/EmeraldProbeNoVolume/project"),
                    ("documents-missing-child", home + "/Documents/emerald-aiw-probe-missing"),
                    ("documents", home + "/Documents"), ("tmp", "/tmp")]
        let presence = await LiveAiWorkspaceAccessService().presence(of: classes.map(\.1), grantIDs: grantIDs)
        let lines = classes.map { "\($0.0)=\(presence[$0.1].map { "\($0)" } ?? "none")" }
        let out = FileManager.default.temporaryDirectory.appendingPathComponent("aiw-presence-probe.txt")
        try? (lines.joined(separator: "\n") + "\n").write(to: out, atomically: true, encoding: .utf8)
    }
}
#endif
