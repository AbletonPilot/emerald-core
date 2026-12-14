import Foundation
import Observation
@preconcurrency import EmeraldRustFFI

/// Cleanup › AI Workspace: where AI coding tools keep their sessions, by project. Session files
/// are read at their head for a few fields and nothing is sent. Records the user chooses go to
/// the Trash through the engine, never deleted at once; nothing is chosen until the user chooses.
/// A record written in the last hour, or an editor's workspace while that editor runs, stays.
@MainActor
@Observable
final class AiWorkspaceViewModel {
    enum Phase: Equatable {
        case idle, scanning, loaded, failed
    }

    enum Filter: String, Hashable, CaseIterable {
        case all, missing, unknown, unused
    }

    /// Why a record cannot be chosen now.
    enum Block: Equatable {
        /// Written in the last hour: the session may still be running.
        case inUse
        /// Its editor is open.
        case editorRunning
    }

    enum GroupSelection: Equatable {
        case none, some, all
    }

    /// A record written this recently may belong to a session still running (the engine refuses it too).
    static let inUseSeconds: Int64 = 60 * 60
    /// "Not used for 6 months".
    static let unusedSeconds: Int64 = 183 * 86_400
    /// The list row of sessions whose head names no project (and compressed Codex sessions).
    static let noProjectKey = ""

    /// The two tools whose session folders the user chooses.
    static let sessionTools: [FfiAiTool] = [.claudeCode, .codex]

    struct ToolTotal: Equatable {
        var conversations = 0
        var bytes: UInt64 = 0
    }

    struct Engine: Sendable {
        var scan: @Sendable (_ grantID: String, _ tool: FfiAiTool, _ cancel: CancellationToken) async throws -> FfiAiScan
        var editors: @Sendable (_ libraryGrantID: String, _ cancel: CancellationToken) async throws -> [FfiAiSession]
        var projects: @Sendable ([FfiAiSession]) -> [FfiAiProject]
        var presence: @Sendable (_ paths: [String], _ grantIDs: [String]) async -> [String: AiProjectPresence]
        var orphanWorktrees: @Sendable (_ codexGrantID: String) async -> (count: Int, bytes: Int64)
        var revealSession: @Sendable (_ grantID: String, _ file: String) async -> Void = { _, _ in }
        var revealProject: @Sendable (_ path: String, _ grantIDs: [String]) async -> Void = { _, _ in }
        /// The engine admits chosen records of one tool for the Trash.
        var review: @Sendable (_ grantID: String, _ tool: FfiAiTool, _ files: [String]) async throws
            -> FfiDevProjectReview = { _, _, _ in throw FileAccessError.denied }
        /// Moves a reviewed set to the Trash.
        var trash: @Sendable (_ grantID: String, _ reviewID: String, _ candidateIDs: [String],
                              _ cancel: CancellationToken) async throws -> FfiSystemJunkCleanupResult = { _, _, _, _ in
            throw FileAccessError.denied
        }
        var runningEditors: @Sendable () -> Set<FfiAiTool> = { [] }
        var now: @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970) }

        static func live(service: LiveAiWorkspaceAccessService = LiveAiWorkspaceAccessService(),
                         tasks: any AiWorkspaceTaskService = EmeraldBridge.shared) -> Engine {
            Engine(
                scan: { try await service.scan(grantID: $0, tool: $1, callback: AiWorkspaceProgress(), cancelToken: $2) },
                editors: { grantID, cancel in
                    try await service.editorWorkspaces(libraryGrantID: grantID, isCancelled: { cancel.isCancelled() })
                },
                projects: { tasks.aiWorkspaceProjects($0) },
                presence: { await service.presence(of: $0, grantIDs: $1) },
                orphanWorktrees: { await service.codexOrphanWorktrees(grantID: $0) },
                revealSession: { await service.revealSession(grantID: $0, file: $1) },
                revealProject: { await service.revealProject(path: $0, grantIDs: $1) },
                review: { try await service.review(grantID: $0, tool: $1, files: $2) },
                trash: { try await service.trash(grantID: $0, reviewID: $1, candidateIDs: $2, cancelToken: $3) },
                runningEditors: { LiveAiWorkspaceAccessService.runningEditors() })
        }
    }

    /// One tool's admitted records, waiting for the confirmation.
    private struct PendingReview {
        let grantID: String
        let reviewID: String
        let candidateIDs: [String]
    }

    private(set) var phase: Phase = .idle
    private(set) var projects: [FfiAiProject] = []
    private(set) var presence: [String: AiProjectPresence] = [:]
    private(set) var sessionsByProject: [String: [FfiAiSession]] = [:]
    private(set) var totals: [FfiAiTool: ToolTotal] = [:]
    /// Chosen folders that hold no session store for their tool.
    private(set) var emptyFolders: [FfiAiTool] = []
    private(set) var unlinked = 0
    private(set) var compressed = 0
    private(set) var orphanWorktrees: (count: Int, bytes: Int64) = (0, 0)
    /// Every record the scan listed.
    private(set) var sessions: [FfiAiSession] = []
    /// Chosen records, by `key(_:)`.
    private(set) var selectedKeys: Set<String> = []
    private(set) var runningEditors: Set<FfiAiTool> = []
    /// The one confirmation, once the engine admitted the chosen records.
    private(set) var confirmation: ScanCleanConfirmation?
    private var pendingReviews: [PendingReview] = []
    private(set) var isReviewing = false
    private(set) var isCleaning = false
    private(set) var cleanupResult: FfiSystemJunkCleanupResult?
    var showCleanupResult = false
    /// Why the last review or cleanup did not go ahead.
    private(set) var notice: String?

    /// The Overview's AI Workspace row and segment: every listed session, under the folder it
    /// was read from. Set by the screen; a report made before it was set is handed over then.
    @ObservationIgnored var onOverviewReport: ((OverviewReport?) -> Void)? {
        didSet { if let lastOverviewReport { onOverviewReport?(lastOverviewReport) } }
    }
    @ObservationIgnored private var lastOverviewReport: OverviewReport?

    private func reportToOverview() {
        let items = sessions.compactMap { session -> OverviewReport.Item? in
            guard let grantID = grant(for: session) else { return nil }
            return OverviewReport.Item(grantID: grantID, path: session.file, bytes: session.bytes)
        }
        let report = OverviewReport(items: items, isPartial: false)
        lastOverviewReport = report
        onOverviewReport?(report)
    }
    var filter: Filter = .all
    var selectedPath: String?

    private let engine: Engine
    private let defaults: UserDefaults
    /// The user's home folder, for telling projects from home and settings folders.
    let home: String
    /// The grant each tool's sessions were read from, for Show in Finder.
    private var scannedGrants: [FfiAiTool: String] = [:]
    private var scanTask: Task<Void, Never>?
    private var cancelToken: CancellationToken?
    private var generation = 0

    init(engine: Engine = .live(), defaults: UserDefaults = TestProcessIsolation.appStorage,
         home: String = FileManager.userHomeDirectory.path) {
        self.engine = engine
        self.defaults = defaults
        self.home = home
    }

    static func grantKey(_ tool: FfiAiTool) -> String { "appStore.aiWorkspace.grant.\(tool.storageName).v1" }

    /// The saved home folder's grant: a tool with no folder chosen reads its usual folder in it.
    var homeGrantID: String?

    /// The folder grants still allowed; nil when not known yet.
    var grantedFolderIDs: Set<String>?

    /// The saved folder grant chosen for a tool's sessions (an id only, in the app's own storage),
    /// else the tool's own folder in the saved home folder (`~/.claude`, `~/.codex`).
    func grantID(for tool: FfiAiTool) -> String? {
        let chosen = defaults.string(forKey: Self.grantKey(tool)).flatMap { $0.isEmpty ? nil : $0 }
        // A choice whose folder access was removed since gives way to the tool's usual folder.
        if let chosen, grantedFolderIDs?.contains(FolderAccessGrant.splitLocationID(chosen)?.grantID ?? chosen) ?? true {
            return chosen
        }
        return homeGrantID.flatMap { home in tool.homeFolderName.map { FolderAccessGrant.locationID(grantID: home, inside: $0) } }
    }

    func setGrantID(_ grantID: String?, for tool: FfiAiTool) {
        defaults.set(grantID ?? "", forKey: Self.grantKey(tool))
    }

    var hasSessionFolder: Bool { Self.sessionTools.contains { grantID(for: $0) != nil } }

    var visibleProjects: [FfiAiProject] {
        projects.filter { project in
            switch filter {
            case .all: true
            case .missing: presence[project.path] == .missing
            case .unknown: (presence[project.path] ?? .unknown) == .unknown
            case .unused: isUnused(project.lastActive)
            }
        }
    }

    func count(_ state: AiProjectPresence) -> Int {
        projects.filter { (presence[$0.path] ?? .unknown) == state }.count
    }

    var unusedCount: Int { projects.filter { isUnused($0.lastActive) }.count }

    /// Rows a filter shows, the no-project row included: the chips' numbers.
    func rowCount(_ filter: Filter) -> Int {
        let unlinked = unlinkedSessions.isEmpty ? 0 : 1
        switch filter {
        case .all: return projects.count + unlinked
        case .missing: return count(.missing) + unlinked
        case .unknown: return count(.unknown)
        case .unused: return unusedCount + (unlinkedSessions.allSatisfy { isUnused($0.modified) } ? unlinked : 0)
        }
    }

    private func isUnused(_ lastActive: Int64) -> Bool { engine.now() - lastActive >= Self.unusedSeconds }

    // MARK: - Choosing records

    /// Records whose head names no project, compressed Codex sessions included: one row of their own.
    var unlinkedSessions: [FfiAiSession] {
        sessions.filter { $0.project == nil }.sorted { $0.modified > $1.modified }
    }

    /// The no-project row shows under All, "No project" and the unused filter (when all of it is unused).
    var showsUnlinkedRow: Bool {
        guard !unlinkedSessions.isEmpty else { return false }
        switch filter {
        case .all, .missing: return true
        case .unknown: return false
        case .unused: return unlinkedSessions.allSatisfy { isUnused($0.modified) }
        }
    }

    static func key(_ session: FfiAiSession) -> String { session.tool.storageName + "|" + session.file }

    func sessions(of tool: FfiAiTool) -> [FfiAiSession] { sessions.filter { $0.tool == tool } }

    func sessions(in projectPath: String) -> [FfiAiSession] {
        projectPath == Self.noProjectKey ? unlinkedSessions : sessionsByProject[projectPath] ?? []
    }

    func block(_ session: FfiAiSession) -> Block? {
        if session.tool.isEditor, runningEditors.contains(session.tool) { return .editorRunning }
        // The engine looks at everything that goes with the record (its folder, its twin), as the
        // review does; the file's own time is checked too. A time in the future counts as now.
        return session.inUse || engine.now() - session.modified < Self.inUseSeconds ? .inUse : nil
    }

    // MARK: - Sessions under their project

    enum SessionOrder: String, CaseIterable, Identifiable {
        case size, date
        var id: String { rawValue }
    }

    /// Scan All when the AI Workspace screen was never opened: a model without a screen reads
    /// the saved session folders (nothing is chosen or moved) and reports to the Overview.
    @MainActor
    static func overviewReader(appState: AppState) -> AiWorkspaceViewModel? {
        let report: (OverviewReport?) -> Void = { [weak appState] in appState?.updateOverview(.aiWorkspace, with: $0) }
        #if DEBUG
        if let fixture = AiWorkspaceFixture.current() {
            let model = fixture.makeViewModel()
            model.onOverviewReport = report
            return model
        }
        #endif
        let model = AiWorkspaceViewModel()
        guard model.hasSessionFolder else { return nil }
        let homeFolders = sessionTools.compactMap { $0.homeFolderName.flatMap(appState.homeLocation) }
        let saved = homeFolders + appState.folderAccessGrants.filter { $0.state == .granted }
        model.homeGrantID = appState.homeGrant()?.id
        model.grantedFolderIDs = Set(appState.folderAccessGrants.filter { $0.state == .granted }.map(\.id))
        model.onOverviewReport = report
        model.scan(libraryGrantID: appState.libraryGrant(accepting: .production())?.id, savedGrantIDs: saved.map(\.id))
        return model
    }

    /// Projects whose sessions are listed under their row.
    var expandedProjects: Set<String> = []
    /// After a scan the first project's detail opens; the scrolling measurement keeps it closed.
    var selectsFirstProject = true
    var sessionOrder: SessionOrder = .size

    func toggleExpanded(_ projectPath: String) {
        if expandedProjects.insert(projectPath).inserted == false { expandedProjects.remove(projectPath) }
    }

    /// A project's sessions in the chosen order (largest first, or most recently used first).
    func listedSessions(in projectPath: String) -> [FfiAiSession] {
        let records = sessions(in: projectPath)
        switch sessionOrder {
        case .size: return records.sorted { $0.bytes != $1.bytes ? $0.bytes > $1.bytes : $0.modified > $1.modified }
        case .date: return records.sorted { $0.modified > $1.modified }
        }
    }

    /// Sessions in a project that no check chooses now (in use, or an editor running).
    func blockedCount(in projectPath: String) -> Int { sessions(in: projectPath).filter { block($0) != nil }.count }

    func isSelectable(_ session: FfiAiSession) -> Bool { block(session) == nil && grant(for: session) != nil }

    func isSelected(_ session: FfiAiSession) -> Bool { selectedKeys.contains(Self.key(session)) }

    /// Chosen of the records that can be chosen; none when nothing can be.
    func selection(of records: [FfiAiSession]) -> GroupSelection {
        let selectable = records.filter(isSelectable)
        let chosen = selectable.filter(isSelected).count
        return chosen == 0 ? .none : chosen == selectable.count ? .all : .some
    }

    func setSelected(_ records: [FfiAiSession], _ isOn: Bool) {
        for record in records where isSelectable(record) {
            if isOn { selectedKeys.insert(Self.key(record)) } else { selectedKeys.remove(Self.key(record)) }
        }
    }

    /// Sessions a checked tool or project could not take (in use, or its editor running): the
    /// confirmation says how many it left out.
    private(set) var leftOutKeys: Set<String> = []

    /// A tool, a project or one record: all of it when not all is chosen, else none.
    func toggle(_ records: [FfiAiSession]) {
        let choosing = selection(of: records) != .all
        setSelected(records, choosing)
        let blocked = records.filter { block($0) != nil }.map(Self.key)
        if choosing { leftOutKeys.formUnion(blocked) } else { leftOutKeys.subtract(blocked) }
    }

    var selectedSessions: [FfiAiSession] { sessions.filter(isSelected) }
    var selectedBytes: UInt64 { selectedSessions.reduce(0) { $0 &+ $1.bytes } }

    private func grant(for session: FfiAiSession) -> String? { scannedGrants[session.tool.isEditor ? .vsCode : session.tool] }

    // MARK: - Review, confirmation, Trash

    /// The engine admits each chosen record; the confirmation then shows what will go, by tool.
    func review() async {
        guard phase == .loaded, !isReviewing, !isCleaning, confirmation == nil else { return }
        // An editor opened since the scan keeps its workspaces; so does a record written since.
        runningEditors = engine.runningEditors()
        selectedKeys = Set(selectedSessions.filter(isSelectable).map(Self.key))
        let chosen = selectedSessions
        guard !chosen.isEmpty else {
            notice = String(localized: "aiWorkspace.review.none")
            return
        }
        notice = nil
        isReviewing = true
        defer { isReviewing = false }
        let current = generation
        var items: [ScanCleanConfirmation.Item] = []
        var reviews: [PendingReview] = []
        var admitted = 0
        for tool in FfiAiTool.displayOrder {
            let records = chosen.filter { $0.tool == tool }
            guard let first = records.first, let grantID = grant(for: first) else { continue }
            let admission = try? await engine.review(grantID, tool, records.map(\.file))
            guard current == generation else { return }
            guard let admission, admission.cleanupAvailable, admission.entries.count == records.count else { continue }
            var ids: [String] = []
            var byProject: [String: (count: Int, bytes: UInt64)] = [:]
            for (record, entry) in zip(records, admission.entries) {
                guard let id = entry.candidateId, !id.isEmpty else { continue }
                ids.append(id)
                let project = record.project.map(Self.normalized) ?? Self.noProjectKey
                byProject[project, default: (0, 0)].count += 1
                byProject[project, default: (0, 0)].bytes &+= entry.logicalSize
            }
            guard !ids.isEmpty else { continue }
            admitted += ids.count
            reviews.append(PendingReview(grantID: grantID, reviewID: admission.reviewId, candidateIDs: ids))
            let group = String(format: String(localized: "aiWorkspace.confirm.group"), tool.name, tool.unitText(ids.count))
            for (project, total) in byProject {
                items.append(.init(id: tool.storageName + "|" + project,
                                   name: project == Self.noProjectKey ? String(localized: "aiWorkspace.noProject")
                                       : AiWorkspaceFormat.name(project),
                                   location: tool.unitText(total.count), bytes: total.bytes, trash: true, group: group))
            }
        }
        guard !items.isEmpty else {
            notice = String(localized: "aiWorkspace.review.none")
            return
        }
        let left = chosen.count - admitted
        var notes = [String(localized: "aiWorkspace.confirm.resume")]
        if left > 0 { notes.append(String(format: String(localized: "aiWorkspace.confirm.left"), left)) }
        // What the checked tools and projects could not take (still in use now): said here too.
        let inUse = sessions.filter { leftOutKeys.contains(Self.key($0)) && block($0) != nil }.count
        if inUse > 0 { notes.append(String(format: String(localized: "aiWorkspace.inUse.leftOut"), inUse)) }
        pendingReviews = reviews
        confirmation = ScanCleanConfirmation(id: UUID(), items: items,
                                             logicalBytes: items.reduce(UInt64(0)) { $0 &+ $1.bytes },
                                             selectedCount: admitted, notes: notes)
    }

    func cancelConfirmation() {
        confirmation = nil
        pendingReviews = []
    }

    /// Moves the confirmed records to the Trash, tool by tool, and keeps one receipt for all.
    func confirm() async {
        guard confirmation != nil, !pendingReviews.isEmpty, !isCleaning else { return }
        let reviews = pendingReviews
        confirmation = nil
        pendingReviews = []
        isCleaning = true
        let token = CancellationToken()
        var receipts: [FfiSystemJunkCleanupResult] = []
        var refused: UInt64 = 0
        for review in reviews {
            do {
                receipts.append(try await engine.trash(review.grantID, review.reviewID, review.candidateIDs, token))
            } catch {
                // The engine refuses before anything moves.
                refused += UInt64(review.candidateIDs.count)
            }
        }
        isCleaning = false
        selectedKeys = []
        leftOutKeys = []
        if let receipt = Self.combined(receipts, refused: refused) {
            cleanupResult = receipt
            showCleanupResult = true
        } else {
            notice = String(localized: "aiWorkspace.clean.refused")
        }
    }

    /// One receipt for several tools: counts and sizes add up; anything short of every record
    /// moving is partial.
    static func combined(_ receipts: [FfiSystemJunkCleanupResult], refused: UInt64) -> FfiSystemJunkCleanupResult? {
        guard var result = receipts.first else { return nil }
        for receipt in receipts.dropFirst() {
            result.summary.filesDeleted += receipt.summary.filesDeleted
            result.summary.plannedFiles += receipt.summary.plannedFiles
            result.summary.bytesFreed &+= receipt.summary.bytesFreed
            result.summary.logicalBytesRemoved &+= receipt.summary.logicalBytesRemoved
            result.summary.bytesReadyToReclaim &+= receipt.summary.bytesReadyToReclaim
            result.summary.errors += receipt.summary.errors
            result.summary.durationSecs += receipt.summary.durationSecs
            result.failedFiles = (result.failedFiles ?? 0) + (receipt.failedFiles ?? 0)
            result.notAttemptedFiles = (result.notAttemptedFiles ?? 0) + (receipt.notAttemptedFiles ?? 0)
            result.failureReason = result.failureReason ?? receipt.failureReason
            if receipt.terminal == .recoveryRequired || result.terminal == .recoveryRequired {
                result.terminal = .recoveryRequired
            } else if receipt.terminal != .completed {
                result.terminal = .partial
            }
        }
        if refused > 0 {
            result.summary.plannedFiles += refused
            result.notAttemptedFiles = (result.notAttemptedFiles ?? 0) + refused
            if result.terminal == .completed { result.terminal = .partial }
        }
        return result
    }

    /// The completion closes: scan again, so what moved is gone from the list.
    func finishCleanup(libraryGrantID: String?, savedGrantIDs: [String]) {
        showCleanupResult = false
        cleanupResult = nil
        scan(libraryGrantID: libraryGrantID, savedGrantIDs: savedGrantIDs)
    }

    /// Projects first; home and settings folders go to their own group below.
    var projectRows: [FfiAiProject] { visibleProjects.filter { !Self.isSettingsFolder($0.path, home: home) } }
    var settingsRows: [FfiAiProject] { visibleProjects.filter { Self.isSettingsFolder($0.path, home: home) } }

    /// Not a project: the home folder; a hidden folder in it (`~/.claude`, `~/.codex`, `~/.config`)
    /// or anything inside one except a tool's worktrees; the Library; a folder named for settings
    /// (`config`, `dotfiles`, `settings`, or ending in `-config`, `_config`, `.config`, `-settings`,
    /// `-dotfiles`). Anything else is a project.
    static func isSettingsFolder(_ path: String, home: String) -> Bool {
        let home = normalized(home), path = normalized(path)
        if path == home { return true }
        if path.hasPrefix(home + "/") {
            let parts = path.dropFirst(home.count + 1).split(separator: "/")
            if parts.first == "Library" { return true }
            if parts.first?.hasPrefix(".") == true, !parts.contains("worktrees") { return true }
        }
        let name = (path as NSString).lastPathComponent.lowercased()
        return ["config", "dotfiles", "settings"].contains(name)
            || ["-config", "_config", ".config", "-settings", "-dotfiles"].contains { name.hasSuffix($0) }
    }

    var selected: FfiAiProject? {
        if selectedPath == Self.noProjectKey, showsUnlinkedRow { return unlinkedProject }
        return visibleProjects.first { $0.path == selectedPath }
    }

    /// The no-project row as a project: its tools, size and last activity.
    var unlinkedProject: FfiAiProject? {
        let records = unlinkedSessions
        guard !records.isEmpty else { return nil }
        let usage = FfiAiTool.displayOrder.compactMap { tool -> FfiAiUsage? in
            let mine = records.filter { $0.tool == tool }
            guard !mine.isEmpty else { return nil }
            return FfiAiUsage(tool: tool, conversations: mine.reduce(0) { $0 + $1.conversations },
                              subagentFiles: mine.reduce(0) { $0 + $1.subagentFiles },
                              bytes: mine.reduce(0) { $0 &+ $1.bytes }, lastActive: mine.map(\.modified).max() ?? 0)
        }
        return FfiAiProject(path: Self.noProjectKey, usage: usage, bytes: records.reduce(0) { $0 &+ $1.bytes },
                            lastActive: records.map(\.modified).max() ?? 0, branch: nil)
    }

    /// Show in Finder: the project folder while it exists, else the latest session's file.
    func reveal(_ project: FfiAiProject, savedGrantIDs: [String]) async {
        if presence[project.path] == .present {
            await engine.revealProject(project.path, savedGrantIDs)
        } else if let latest = sessionsByProject[project.path]?.first,
                  let grantID = scannedGrants[latest.tool.isEditor ? .vsCode : latest.tool] {
            await engine.revealSession(grantID, latest.file)
        }
    }

    func scan(libraryGrantID: String?, savedGrantIDs: [String]) {
        stop()
        generation += 1
        let current = generation
        let token = CancellationToken()
        cancelToken = token
        phase = .scanning
        selectedKeys = []
        leftOutKeys = []
        cancelConfirmation()
        notice = nil
        let chosen = Self.sessionTools.compactMap { tool in grantID(for: tool).map { (tool, $0) } }
        let codexGrant = grantID(for: .codex)
        scannedGrants = Dictionary(uniqueKeysWithValues: chosen)
        scannedGrants[.vsCode] = libraryGrantID
        scanTask = Task { [engine] in
            var sessions: [FfiAiSession] = []
            var empty: [FfiAiTool] = []
            var unlinked = 0, compressed = 0, failures = 0
            for (tool, grantID) in chosen {
                do {
                    let scan = try await engine.scan(grantID, tool, token)
                    if scan.foundStore {
                        sessions += scan.sessions
                        unlinked += Int(scan.unlinked)
                        compressed += Int(scan.compressed)
                    } else {
                        empty.append(tool)
                    }
                } catch {
                    failures += 1
                }
            }
            if let libraryGrantID, !token.isCancelled() {
                sessions += (try? await engine.editors(libraryGrantID, token)) ?? []
            }
            let worktrees = codexGrant == nil || token.isCancelled() ? (0, 0) : await engine.orphanWorktrees(codexGrant!)
            let projects = engine.projects(sessions)
            let presence = token.isCancelled() ? [:] : await engine.presence(projects.map(\.path), savedGrantIDs)
            guard current == self.generation, !token.isCancelled() else { return }
            if failures == chosen.count, !chosen.isEmpty, sessions.isEmpty {
                self.phase = .failed
                return
            }
            self.projects = projects
            self.presence = presence
            self.sessions = sessions
            self.runningEditors = engine.runningEditors()
            self.sessionsByProject = Dictionary(grouping: sessions.filter { $0.project != nil }) { Self.normalized($0.project!) }
                .mapValues { $0.sorted { $0.modified > $1.modified } }
            self.totals = sessions.reduce(into: [:]) { totals, session in
                // One meaning of "session" on every screen: each record the scan lists counts once.
                totals[session.tool, default: ToolTotal()].conversations += 1
                totals[session.tool, default: ToolTotal()].bytes += session.bytes
            }
            self.emptyFolders = empty
            self.unlinked = unlinked
            self.compressed = compressed
            self.orphanWorktrees = worktrees
            self.selectedPath = !selectsFirstProject ? nil
                : projects.first?.path ?? (sessions.contains { $0.project == nil } ? Self.noProjectKey : nil)
            self.phase = .loaded
            self.reportToOverview()
        }
    }

    /// After the user allows a parent folder: presence again, without reading sessions again.
    func recheckPresence(savedGrantIDs: [String]) {
        let paths = projects.map(\.path)
        let current = generation
        Task { [engine] in
            let presence = await engine.presence(paths, savedGrantIDs)
            guard current == self.generation else { return }
            self.presence = presence
        }
    }

    func stop() {
        cancelToken?.cancel()
        scanTask?.cancel()
        scanTask = nil
        if phase == .scanning { phase = .idle }
    }

    /// "New Scan": back to the start screen; the chosen folders stay.
    func returnToSetup() {
        stop()
        generation += 1
        phase = .idle
        selectedKeys = []
        leftOutKeys = []
        cancelConfirmation()
    }

    /// Rust's grouping key: the folder without a trailing slash.
    static func normalized(_ path: String) -> String {
        var trimmed = path
        while trimmed.count > 1, trimmed.hasSuffix("/") { trimmed.removeLast() }
        return trimmed
    }
}

/// Progress is not shown per file; the engine's callback is accepted and dropped.
final class AiWorkspaceProgress: FfiProgressCallback, @unchecked Sendable {
    func onProgress(progress: FfiProgressInfo) {}
}

extension FfiAiTool {
    static let displayOrder: [FfiAiTool] = [.claudeCode, .codex, .vsCode, .cursor, .windsurf]

    /// Where the tool keeps its sessions in the home folder.
    var homeFolderName: String? {
        switch self {
        case .claudeCode: ".claude"
        case .codex: ".codex"
        case .vsCode, .cursor, .windsurf: nil
        }
    }

    var storageName: String {
        switch self {
        case .claudeCode: "claudeCode"
        case .codex: "codex"
        case .vsCode: "vsCode"
        case .cursor: "cursor"
        case .windsurf: "windsurf"
        }
    }

    /// Product names stay untranslated.
    var name: String {
        switch self {
        case .claudeCode: "Claude Code"
        case .codex: "Codex"
        case .vsCode: "VS Code"
        case .cursor: "Cursor"
        case .windsurf: "Windsurf"
        }
    }

    var isEditor: Bool { [.vsCode, .cursor, .windsurf].contains(self) }

    /// The editors' apps, by bundle identifier: one open keeps its workspaces in use.
    static let editorBundleIDs: [FfiAiTool: String] = [
        .vsCode: "com.microsoft.VSCode", .cursor: "com.todesktop.230313mzl4w4u92", .windsurf: "com.exafunction.windsurf",
    ]

    /// One unit everywhere: sessions for Claude Code and Codex, workspaces for the editors.
    func unitText(_ count: Int) -> String {
        String(format: String(localized: isEditor ? "aiWorkspace.unit.workspaces" : "aiWorkspace.unit.sessions"), count)
    }

    /// What this data is for, in one line.
    var purpose: String {
        String(localized: isEditor ? "aiWorkspace.purpose.editor" : "aiWorkspace.purpose.sessions")
    }
}
