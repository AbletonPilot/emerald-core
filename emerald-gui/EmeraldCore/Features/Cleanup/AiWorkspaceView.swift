import SwiftUI
@preconcurrency import EmeraldRustFFI

/// Cleanup › AI Workspace: AI coding tools' sessions by project. A whole tool, a project or one
/// session can be chosen and moved to the Trash after one confirmation; nothing is chosen at
/// first. Build and temporary files are cleaned in Dev Junk.
struct AiWorkspaceView: View {
    @Environment(AppState.self) private var appState
    @State private var viewModel: AiWorkspaceViewModel

    #if DEBUG
    private let fixture = AiWorkspaceFixture.current()
    #endif

    init(viewModel: AiWorkspaceViewModel? = nil) {
        #if DEBUG
        if viewModel == nil, let fixture = AiWorkspaceFixture.current() {
            _viewModel = State(initialValue: fixture.makeViewModel())
            return
        }
        #endif
        _viewModel = State(initialValue: viewModel ?? AiWorkspaceViewModel())
    }

    private var folders: [(id: String, label: String)] {
        #if DEBUG
        if let fixture { return fixture.folders }
        #endif
        let homeFolders = AiWorkspaceViewModel.sessionTools.compactMap { $0.homeFolderName.flatMap(appState.homeLocation) }
        return (homeFolders + appState.folderAccessGrants.filter { $0.state == .granted })
            .map { ($0.id, appState.folderAccessLabel(for: $0)) }
    }

    private var libraryGrantID: String? {
        #if DEBUG
        if let fixture { return fixture.libraryGrantID }
        #endif
        return appState.libraryGrant(accepting: .production())?.id
    }

    private var savedGrantIDs: [String] { folders.map(\.id) }

    /// The size the confirmation promised, shown while the records move.
    @State private var cleaningBytes: UInt64 = 0
    @State private var showsSettingsRows = false

    var body: some View {
        VStack(spacing: 0) {
            content
            if viewModel.phase == .loaded { resultBar }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .disabled(viewModel.isCleaning)
        .overlay {
            if viewModel.isCleaning {
                CleaningProgressView(plannedBytes: cleaningBytes, fraction: nil)
                    .background(Theme.surfacePrimary)
            }
        }
        .sheet(item: Binding(get: { viewModel.confirmation }, set: { if $0 == nil { viewModel.cancelConfirmation() } })) {
            confirmation in
            SystemJunkConfirmationSheet(confirmation: confirmation, onCancel: viewModel.cancelConfirmation) {
                cleaningBytes = confirmation.logicalBytes ?? 0
                Task { await viewModel.confirm() }
            }
        }
        .sheet(isPresented: $viewModel.showCleanupResult) {
            if let result = viewModel.cleanupResult {
                VStack(spacing: 0) {
                    ScrollView {
                        CleanupResultView(summary: CleanSummary(result), accentColor: Theme.cleanup)
                            .padding(Theme.Spacing.xl)
                    }
                    ResultBar(tool: "aiWorkspace.completed", status: CleanSummary(result).completionTitle,
                              primary: ResultAction(title: String(localized: "common.done"),
                                                    identifier: "aiWorkspace.completed.done") {
                                  viewModel.finishCleanup(libraryGrantID: libraryGrantID, savedGrantIDs: savedGrantIDs)
                              })
                }
                .frame(minWidth: 620, minHeight: 460)
            }
        }
        .onAppear {
            appState.aiWorkspaceScreenOpened = true
            viewModel.onOverviewReport = { [weak appState] in appState?.updateOverview(.aiWorkspace, with: $0) }
        }
        .task(id: appState.scanHandoff) {
            // From the Overview's Scan All: read the session folders (nothing is chosen or moved).
            guard let handoff = appState.scanHandoff, handoff.tool == .aiWorkspace else { return }
            appState.scanHandoff = nil
            if viewModel.hasSessionFolder, viewModel.phase != .scanning { scan() }
        }
        .onChange(of: appState.folderAccessGrants, initial: true) { _, _ in
            #if DEBUG
            if fixture != nil { return }
            #endif
            viewModel.homeGrantID = appState.homeGrant()?.id
            viewModel.grantedFolderIDs = grantedFolderIDs
        }
        .announcesScan({
            switch viewModel.phase {
            case .idle: return .idle
            case .scanning: return .scanning
            case .loaded: return .finished(String(format: String(localized: "aiWorkspace.summary"), viewModel.projects.count))
            case .failed: return .failed
            }
        }(), tool: String(localized: "aiWorkspace.title"))
    }

    /// The choice in one line and Review as the one primary action, as in every tool.
    private var resultBar: some View {
        ResultBar(tool: "aiWorkspace",
                  status: ResultBar.selection(count: viewModel.selectedKeys.count, bytes: viewModel.selectedBytes),
                  statusIsActive: !viewModel.selectedKeys.isEmpty,
                  sameSettings: viewModel.hasSessionFolder ? { scan() } : nil,
                  changeSettings: viewModel.returnToSetup,
                  isRescanDisabled: viewModel.isReviewing,
                  primary: ResultAction(title: String(localized: "aiWorkspace.review"), icon: "trash",
                                        identifier: "aiWorkspace.review",
                                        isDisabled: viewModel.selectedKeys.isEmpty || viewModel.isReviewing,
                                        bytes: viewModel.selectedBytes) {
                      Task { await viewModel.review() }
                  })
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            ScreenHeader(
                icon: "bubble.left.and.text.bubble.right.fill",
                tint: Theme.Tile.cleanup,
                title: String(localized: "aiWorkspace.title"),
                subtitle: String(localized: "aiWorkspace.subtitle"),
                // Where the editors' data comes from is background: in ⓘ, not on the screen.
                info: String(localized: "aiWorkspace.info") + "\n\n"
                    + String(localized: libraryGrantID == nil ? "aiWorkspace.editors.off" : "aiWorkspace.editors.on"),
                infoIdentifier: "aiWorkspace.info"
            ) { EmptyView() }
            controls
            switch viewModel.phase {
            case .idle:
                stateScroll {
                    StateCard(
                        title: String(localized: viewModel.hasSessionFolder ? "aiWorkspace.ready" : "aiWorkspace.noFolder"),
                        detail: String(localized: viewModel.hasSessionFolder ? "aiWorkspace.ready.detail" : "aiWorkspace.noFolder.detail"),
                        primary: viewModel.hasSessionFolder
                            ? StateCardAction(title: String(localized: "aiWorkspace.scan"), icon: "magnifyingglass",
                                              identifier: "aiWorkspace.scan", isDefault: true) { scan() }
                            : StateCardAction(title: String(localized: "aiWorkspace.chooseFolder"), icon: "folder.badge.plus",
                                              identifier: "aiWorkspace.chooseFolder.primary",
                                              isDisabled: appState.isFolderPickerPresented, isDefault: true) {
                                Task { await choose(for: .claudeCode) }
                            }
                    ) {
                        HeroEmblem(symbol: "bubble.left.and.text.bubble.right", tint: Theme.Tile.cleanup)
                    }
                }
            case .scanning:
                stateScroll {
                    StateCard(
                        title: String(localized: "aiWorkspace.scanning"),
                        detail: String(localized: "aiWorkspace.ready.detail"),
                        secondary: StateCardAction(title: String(localized: "scanFlow.cleaning.stop"),
                                                   identifier: "aiWorkspace.stop", isCancel: true) { viewModel.stop() }
                    ) {
                        ScanHero(color: Theme.Tile.cleanup, size: 148) {
                            ProgressRing(progress: nil, lineWidth: 8, size: 80, color: Theme.accent)
                        }
                    }
                }
            case .failed:
                stateScroll {
                    ErrorStateView(message: String(localized: "aiWorkspace.failed"), onRetry: { scan() })
                }
            case .loaded:
                results
            }
        }
        .padding(Theme.Spacing.xl)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var grantedFolderIDs: Set<String> {
        Set(appState.folderAccessGrants.filter { $0.state == .granted }.map(\.id))
    }

    private func scan() {
        viewModel.homeGrantID = appState.homeGrant()?.id
        viewModel.scan(libraryGrantID: libraryGrantID, savedGrantIDs: savedGrantIDs)
    }

    /// The panel opens at the home folder with dot-folders shown; the pick becomes this tool's folder.
    private func choose(for tool: FfiAiTool) async {
        if case .granted(let grant) = await appState.requestFolderAccess(showingHiddenFilesAtHome: true) {
            viewModel.setGrantID(grant.id, for: tool)
        }
    }

    private var controls: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            HStack(alignment: .top) {
                Grid(alignment: .leading, horizontalSpacing: Theme.Spacing.sm, verticalSpacing: Theme.Spacing.xs) {
                    ForEach(AiWorkspaceViewModel.sessionTools, id: \.self) { tool in
                        GridRow {
                            Text(tool.name)
                            Picker(tool.name, selection: Binding(
                                get: { viewModel.grantID(for: tool).flatMap { id in folders.contains { $0.id == id } ? id : nil } ?? "" },
                                set: { newID in
                                    let changed = (newID.isEmpty ? nil : newID) != viewModel.grantID(for: tool)
                                    viewModel.setGrantID(newID.isEmpty ? nil : newID, for: tool)
                                    // Another folder is scanned at once.
                                    if changed, viewModel.hasSessionFolder { scan() }
                                })) {
                                Text(String(localized: "aiWorkspace.folder.none")).tag("")
                                ForEach(folders, id: \.id) { Text($0.label).tag($0.id) }
                            }
                            .labelsHidden()
                            .frame(maxWidth: 300)
                            .disabled(viewModel.phase == .scanning)
                            .accessibilityIdentifier("aiWorkspace.folder.\(tool.storageName)")
                            Button(String(localized: "aiWorkspace.choose")) { Task { await choose(for: tool) } }
                                .secondaryButtonLabel()
                                .disabled(appState.isFolderPickerPresented || viewModel.phase == .scanning)
                                .accessibilityIdentifier("aiWorkspace.choose.\(tool.storageName)")
                        }
                    }
                }
                Spacer()
            }
            // Only needed until a folder is chosen.
            if !viewModel.hasSessionFolder {
                Text(String(localized: "aiWorkspace.hiddenHint"))
                    .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    .accessibilityIdentifier("aiWorkspace.hiddenHint")
            }
        }
    }

    private func stateScroll<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        ScrollView { content() }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var results: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            // What the tools keep; choosing is below, by tool, project or session.
            ResultSummary(
                tone: .calm,
                conclusion: String(format: String(localized: "aiWorkspace.result.total"),
                                   viewModel.totals.values.reduce(UInt64(0)) { $0 &+ $1.bytes }.formattedBytes),
                nextStep: String(localized: "result.chooseBelow"),
                identifier: "aiWorkspace.result",
                hasDetails: !notes.isEmpty
            ) {
                // Worktrees and empty folders: facts, not things to do here.
                ForEach(notes, id: \.self) { note in ResultDetailLine(text: note) }
            }
            // One row when it fits, else wrapped: a fixed-size row pushed the whole shell.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Theme.Spacing.xs) { toolChips }
                // Each chip at its own width, so a long translation ("· Running") never runs into the next.
                FlowingLegend(spacing: Theme.Spacing.xs) { toolChips }
            }
            ResultHeader(
                tool: "aiWorkspace", count: viewModel.rowCount(.all),
                chips: [ResultChip(id: AiWorkspaceViewModel.Filter.all.rawValue,
                                   title: String(localized: "aiWorkspace.filter.all"), count: viewModel.rowCount(.all)),
                        ResultChip(id: AiWorkspaceViewModel.Filter.missing.rawValue,
                                   title: String(localized: "aiWorkspace.filter.missing"), count: viewModel.rowCount(.missing)),
                        ResultChip(id: AiWorkspaceViewModel.Filter.unknown.rawValue,
                                   title: String(localized: "aiWorkspace.filter.unknown"), count: viewModel.rowCount(.unknown)),
                        ResultChip(id: AiWorkspaceViewModel.Filter.unused.rawValue,
                                   title: String(localized: "aiWorkspace.filter.unused"), count: viewModel.rowCount(.unused))],
                selectedChip: Binding(rawValue: $viewModel.filter)
            )
            if !viewModel.expandedProjects.isEmpty {
                Picker(String(localized: "aiWorkspace.sessions.sort"), selection: $viewModel.sessionOrder) {
                    Text(String(localized: "aiWorkspace.sessions.sort.size")).tag(AiWorkspaceViewModel.SessionOrder.size)
                    Text(String(localized: "aiWorkspace.sessions.sort.date")).tag(AiWorkspaceViewModel.SessionOrder.date)
                }
                .pickerStyle(.menu)
                .fixedSize()
                .accessibilityIdentifier("aiWorkspace.sessions.sort")
            }
            HStack(spacing: Theme.Spacing.md) {
                if let notice = viewModel.notice {
                    Label(notice, systemImage: "exclamationmark.circle")
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.warning)
                        .lineLimit(2)
                        .accessibilityIdentifier("aiWorkspace.notice")
                }
                Spacer(minLength: 0)
                // Build and temporary files are Dev Junk's, one click away.
                Button(String(localized: "aiWorkspace.devJunk")) { appState.openAndScan(.devJunk) }
                    .buttonStyle(.link)
                    .font(Theme.Font.caption)
                    .accessibilityIdentifier("aiWorkspace.devJunk")
            }
            if viewModel.count(.unknown) > 0 {
                HStack(spacing: Theme.Spacing.xs) {
                    Image(systemName: "questionmark.folder").foregroundStyle(Theme.textSecondary)
                    Text(String(format: String(localized: "aiWorkspace.unknown.note"), viewModel.count(.unknown)))
                        .font(Theme.Font.body)
                        .lineLimit(2)
                        .accessibilityIdentifier("aiWorkspace.unknown.note")
                    Button(String(localized: "aiWorkspace.allowParent")) {
                        Task {
                            if case .granted = await appState.requestFolderAccess() {
                                viewModel.recheckPresence(savedGrantIDs: savedGrantIDs)
                            }
                        }
                    }
                    .buttonStyle(.link)
                    .disabled(appState.isFolderPickerPresented)
                    .accessibilityIdentifier("aiWorkspace.allowParent")
                }
            }
            // Sessions that name no project still make a list: their own row.
            if viewModel.projects.isEmpty && viewModel.unlinkedSessions.isEmpty {
                stateScroll {
                    StateCard(title: String(localized: "aiWorkspace.empty"),
                              detail: String(localized: "aiWorkspace.empty.detail"),
                              detailIdentifier: "aiWorkspace.empty") {
                        HeroEmblem(symbol: "tray", tint: Theme.Tile.cleanup)
                    }
                }
            } else {
                HStack(alignment: .top, spacing: Theme.Spacing.md) {
                    List(selection: $viewModel.selectedPath) {
                        ForEach(viewModel.projectRows, id: \.path) { project in
                            projectRow(project)
                            sessionRows(project.path)
                        }
                        if viewModel.showsUnlinkedRow, let unlinked = viewModel.unlinkedProject {
                            projectRow(unlinked)
                            sessionRows(unlinked.path)
                        }
                        if !viewModel.settingsRows.isEmpty {
                            DisclosureGroup(isExpanded: $showsSettingsRows) {
                                ForEach(viewModel.settingsRows, id: \.path, content: projectRow)
                            } label: {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(String(format: String(localized: "aiWorkspace.settingsGroup"),
                                                viewModel.settingsRows.count))
                                        .font(Theme.Font.body.weight(.semibold))
                                    Text(String(localized: "aiWorkspace.settingsGroup.detail"))
                                        .font(Theme.Font.caption).foregroundStyle(.secondary)
                                }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .togglesDisclosure($showsSettingsRows)
                                .accessibilityElement(children: .combine)
                                .accessibilityIdentifier("aiWorkspace.settingsGroup")
                            }
                        }
                    }
                    // Both columns scroll, so they may shrink to nothing rather than push the window.
                    .frame(minWidth: 300, idealWidth: 380, maxWidth: 460, minHeight: 0)
                    .accessibilityIdentifier("aiWorkspace.list")
                    if let project = viewModel.selected {
                        ProjectDetail(project: project, presence: viewModel.presence[project.path] ?? .unknown,
                                      sessions: viewModel.sessions(in: project.path), viewModel: viewModel) {
                            Task { await viewModel.reveal(project, savedGrantIDs: savedGrantIDs) }
                        }
                        .frame(minHeight: 0)
                    } else {
                        Spacer()
                    }
                }
            }
        }
    }

    @ViewBuilder private var toolChips: some View {
        ForEach(FfiAiTool.displayOrder.filter { viewModel.totals[$0] != nil }, id: \.self) { tool in
            let total = viewModel.totals[tool]!
            let records = viewModel.sessions(of: tool)
            let running = tool.isEditor && viewModel.runningEditors.contains(tool)
            // The whole tool in one check ("all of Codex"), the records that can be chosen now.
            HStack(spacing: 2) {
                GroupCheckbox(selection: viewModel.selection(of: records),
                              label: String(format: String(localized: "aiWorkspace.a11y.selectTool"), tool.name),
                              identifier: "aiWorkspace.select.\(tool.storageName)",
                              isEnabled: records.contains(where: viewModel.isSelectable)) {
                    viewModel.toggle(records)
                }
                .padding(.leading, 8)
                // The same unit as the detail; nothing counted reads "No records", not a bare size.
                StatusChip(icon: tool.isEditor ? "chevron.left.forwardslash.chevron.right" : "terminal",
                           text: (total.conversations == 0
                               ? String(format: String(localized: "aiWorkspace.chip.empty"), tool.name)
                               : String(format: String(localized: "aiWorkspace.chip"), tool.name,
                                        tool.unitText(total.conversations), AiWorkspaceFormat.size(total.bytes)))
                               + (running ? " · " + String(localized: "aiWorkspace.chip.running") : ""))
                    .accessibilityIdentifier("aiWorkspace.total.\(tool.storageName)")
            }
            .background(Capsule().fill(Theme.textPrimary.opacity(0.03)))
        }
    }

    private func projectRow(_ project: FfiAiProject) -> some View {
        let records = viewModel.sessions(in: project.path)
        return ProjectRow(project: project, presence: viewModel.presence[project.path] ?? .unknown,
                          isSelected: viewModel.selectedPath == project.path,
                          selection: viewModel.selection(of: records),
                          canChoose: records.contains(where: viewModel.isSelectable),
                          isExpanded: viewModel.expandedProjects.contains(project.path),
                          inUse: viewModel.blockedCount(in: project.path),
                          toggleExpanded: {
                              viewModel.selectedPath = project.path
                              viewModel.toggleExpanded(project.path)
                          }) {
            viewModel.toggle(records)
        }
        .tag(project.path)
    }

    /// A project's sessions, listed under its row once its name is clicked.
    @ViewBuilder private func sessionRows(_ projectPath: String) -> some View {
        if viewModel.expandedProjects.contains(projectPath) {
            ForEach(viewModel.listedSessions(in: projectPath), id: \.file) { session in
                SessionListRow(session: session, block: viewModel.block(session),
                               isSelected: viewModel.isSelected(session),
                               canChoose: viewModel.isSelectable(session)) {
                    viewModel.toggle([session])
                }
            }
        }
    }

    private var notes: [String] {
        var notes: [String] = []
        if viewModel.orphanWorktrees.count > 0 {
            notes.append(String(format: String(localized: "aiWorkspace.worktrees"), viewModel.orphanWorktrees.count,
                                AiWorkspaceFormat.size(UInt64(max(viewModel.orphanWorktrees.bytes, 0)))))
        }
        for tool in viewModel.emptyFolders {
            notes.append(String(format: String(localized: "aiWorkspace.emptyFolder"), tool.name))
        }
        return notes
    }
}

enum AiWorkspaceFormat {
    static func size(_ bytes: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .file)
    }

    static func relative(_ seconds: Int64) -> String {
        guard seconds > 0 else { return "—" }
        return Date(timeIntervalSince1970: TimeInterval(seconds)).formatted(.relative(presentation: .named))
    }

    static func date(_ seconds: Int64?) -> String {
        guard let seconds, seconds > 0 else { return "—" }
        return Date(timeIntervalSince1970: TimeInterval(seconds)).formatted(date: .abbreviated, time: .shortened)
    }

    static func name(_ path: String) -> String {
        (path as NSString).lastPathComponent.isEmpty ? path : (path as NSString).lastPathComponent
    }
}

extension AiProjectPresence {
    var label: String {
        switch self {
        case .present: String(localized: "aiWorkspace.presence.present")
        case .missing: String(localized: "aiWorkspace.presence.missing")
        case .unknown: String(localized: "aiWorkspace.presence.unknown")
        }
    }
}

/// A tool's, a project's or a session's checkbox: mixed when part of it is chosen. Rows keep it
/// out of the Tab loop like other long lists; the tool chips keep it in.
private struct GroupCheckbox: View {
    let selection: AiWorkspaceViewModel.GroupSelection
    let label: String
    let identifier: String
    var isEnabled = true
    var isFocusable = true
    let toggle: () -> Void

    var body: some View {
        Toggle(sources: [Binding(get: { selection == .all }, set: { _ in toggle() }), .constant(selection != .none)],
               isOn: \.self) { Text(label) }
            .toggleStyle(LightCheckboxStyle(isFocusable: isFocusable))
            .disabled(!isEnabled)
            .accessibilityIdentifier(identifier)
    }
}

private struct ProjectRow: View {
    let project: FfiAiProject
    let presence: AiProjectPresence
    let isSelected: Bool
    let selection: AiWorkspaceViewModel.GroupSelection
    let canChoose: Bool
    var isExpanded = false
    var inUse = 0
    var toggleExpanded: () -> Void = {}
    let toggle: () -> Void

    private var name: String {
        project.path == AiWorkspaceViewModel.noProjectKey ? String(localized: "aiWorkspace.noProject")
            : AiWorkspaceFormat.name(project.path)
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Theme.Spacing.sm) {
            GroupCheckbox(selection: selection, label: name, identifier: "aiWorkspace.project.select",
                          isEnabled: canChoose, isFocusable: false, toggle: toggle)
            // The name, not only the arrow, opens the list of sessions.
            HStack(alignment: .firstTextBaseline, spacing: Theme.Spacing.xs) {
            Image(systemName: isExpanded ? "chevron.down" : "chevron.right")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(.secondary)
                .frame(width: 10)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: Theme.Spacing.xs) {
                    Text(name).font(Theme.Font.body).lineLimit(1)
                    if presence != .present, project.path != AiWorkspaceViewModel.noProjectKey {
                        Text(String(localized: presence == .missing ? "aiWorkspace.badge.missing" : "aiWorkspace.badge.unknown"))
                            .font(Theme.Font.caption)
                            // A tint on the selection colour loses contrast; the selection's own text colour keeps it.
                            .foregroundStyle(isSelected ? AnyShapeStyle(.primary)
                                             : AnyShapeStyle(presence == .missing ? Theme.warning : Theme.textSecondary))
                    }
                }
                Text(project.usage.map(\.tool.name).joined(separator: " · ") + " · "
                     + AiWorkspaceFormat.relative(project.lastActive))
                    .font(Theme.Font.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                if inUse > 0 {
                    Label(String(format: String(localized: "aiWorkspace.inUse.leftOut"), inUse), systemImage: "lock.fill")
                        .font(Theme.Font.caption)
                        .foregroundStyle(isSelected ? AnyShapeStyle(.primary) : AnyShapeStyle(Theme.warning))
                        .lineLimit(1)
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("aiWorkspace.project.inUse")
                }
            }
            }
            .contentShape(Rectangle())
            .onTapGesture(perform: toggleExpanded)
            Spacer(minLength: Theme.Spacing.xs)
            Text(AiWorkspaceFormat.size(project.bytes))
                .font(Theme.Font.caption.monospacedDigit())
                .foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel([name, project.path == AiWorkspaceViewModel.noProjectKey ? nil : presence.label,
                             project.usage.map(\.tool.name).joined(separator: ", "),
                             AiWorkspaceFormat.size(project.bytes)].compactMap { $0 }.joined(separator: ", "))
        .accessibilityIdentifier("aiWorkspace.project.\(project.path == AiWorkspaceViewModel.noProjectKey ? "none" : AiWorkspaceFormat.name(project.path))")
        .accessibilityAction(named: Text(String(localized: isExpanded ? "common.a11y.collapse" : "common.a11y.expand")),
                             toggleExpanded)
    }
}

/// One session under its project: checkbox, tool, last use and size; a lock and why, when no
/// check can choose it now.
private struct SessionListRow: View {
    let session: FfiAiSession
    let block: AiWorkspaceViewModel.Block?
    let isSelected: Bool
    let canChoose: Bool
    let toggle: () -> Void

    private var reason: String? {
        switch block {
        case .inUse: String(localized: "aiWorkspace.inUse")
        case .editorRunning: String(format: String(localized: "aiWorkspace.editorRunning"), session.tool.name)
        case nil: nil
        }
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Theme.Spacing.sm) {
            GroupCheckbox(selection: isSelected ? .all : .none,
                          label: session.tool.name + ", " + AiWorkspaceFormat.date(session.modified),
                          identifier: "aiWorkspace.session.select",
                          isEnabled: canChoose, isFocusable: false, toggle: toggle)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: Theme.Spacing.xs) {
                    Text(session.tool.name).font(Theme.Font.caption.weight(.semibold))
                    if session.subagent {
                        Text(String(localized: "aiWorkspace.session.subagent"))
                            .font(Theme.Font.caption).foregroundStyle(.secondary)
                    }
                }
                Text(String(format: String(localized: "aiWorkspace.session.modified"), AiWorkspaceFormat.date(session.modified)))
                    .font(Theme.Font.caption).foregroundStyle(.secondary)
                if let reason {
                    HStack(spacing: 4) {
                        Image(systemName: "lock.fill")
                            .accessibilityLabel(String(localized: "aiWorkspace.session.locked"))
                            .accessibilityIdentifier("aiWorkspace.session.lock")
                        Text(reason).accessibilityIdentifier("aiWorkspace.session.lockReason")
                    }
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.warning)
                }
            }
            Spacer(minLength: Theme.Spacing.xs)
            Text(AiWorkspaceFormat.size(session.bytes))
                .font(Theme.Font.caption.monospacedDigit())
                .foregroundStyle(.secondary)
        }
        .padding(.leading, 28)
        .accessibilityElement(children: .contain)
        .accessibilityLabel([session.tool.name, session.subagent ? String(localized: "aiWorkspace.session.subagent") : nil,
                             AiWorkspaceFormat.date(session.modified), AiWorkspaceFormat.size(session.bytes), reason]
                                .compactMap { $0 }.joined(separator: ", "))
        .accessibilityIdentifier("aiWorkspace.session.\(session.id)")
    }
}

private struct ProjectDetail: View {
    let project: FfiAiProject
    let presence: AiProjectPresence
    let sessions: [FfiAiSession]
    let viewModel: AiWorkspaceViewModel
    let reveal: () -> Void
    private static let listed = 50

    private var hasProject: Bool { project.path != AiWorkspaceViewModel.noProjectKey }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                Text(hasProject ? AiWorkspaceFormat.name(project.path) : String(localized: "aiWorkspace.noProject"))
                    .font(Theme.Font.cardTitle)
                    .accessibilityIdentifier("aiWorkspace.detail.name")
                if hasProject {
                    row("aiWorkspace.detail.location", project.path, monospaced: true)
                    row("aiWorkspace.detail.presence", presence.label)
                } else {
                    Text(String(localized: "aiWorkspace.noProject.detail"))
                        .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                ForEach(project.usage, id: \.tool) { usage in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(usage.tool.name).font(Theme.Font.body.weight(.semibold))
                        // The same count as the list, the chip and the confirmation: the records.
                        Text(String(format: String(localized: "aiWorkspace.usage"),
                                    usage.tool.unitText(sessions.filter { $0.tool == usage.tool }.count),
                                    AiWorkspaceFormat.size(usage.bytes), AiWorkspaceFormat.relative(usage.lastActive)))
                            .font(Theme.Font.body)
                        Text(usage.tool.purpose).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    }
                    .accessibilityElement(children: .combine)
                }
                if let branch = project.branch {
                    row("aiWorkspace.detail.branch", branch, monospaced: true)
                }
                // Opens Finder only.
                if hasProject {
                    EmeraldButton(title: String(localized: "aiWorkspace.reveal"), icon: "folder",
                                  style: .secondary, size: .small, action: reveal)
                        .accessibilityIdentifier("aiWorkspace.reveal")
                }
                VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                    Text(String(localized: "aiWorkspace.detail.sessions"))
                        .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    ForEach(sessions.prefix(Self.listed), id: \.file) { session in
                        sessionRow(session)
                    }
                    if sessions.count > Self.listed {
                        Text(String(format: String(localized: "aiWorkspace.moreSessions"), sessions.count - Self.listed))
                            .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(Theme.Spacing.md)
        }
        .background(RoundedRectangle(cornerRadius: 12).fill(Theme.textPrimary.opacity(0.04)))
        .accessibilityIdentifier("aiWorkspace.detail")
    }

    /// One session: its checkbox, tool, start and size; why it cannot be chosen now, if so.
    private func sessionRow(_ session: FfiAiSession) -> some View {
        let block = viewModel.block(session)
        return VStack(alignment: .leading, spacing: 2) {
            HStack {
                GroupCheckbox(selection: viewModel.isSelected(session) ? .all : .none,
                              label: session.tool.name + ", " + String(format: String(localized: "aiWorkspace.session.started"),
                                                                        AiWorkspaceFormat.date(session.started)),
                              identifier: "aiWorkspace.session.select",
                              isEnabled: viewModel.isSelectable(session), isFocusable: false) {
                    viewModel.toggle([session])
                }
                Text(session.tool.name).frame(width: 96, alignment: .leading)
                Text(session.started == nil
                     ? String(format: String(localized: "aiWorkspace.session.modified"), AiWorkspaceFormat.date(session.modified))
                     : String(format: String(localized: "aiWorkspace.session.started"), AiWorkspaceFormat.date(session.started)))
                Spacer()
                Text(AiWorkspaceFormat.size(session.bytes)).monospacedDigit()
            }
            if let block {
                Text(block == .inUse ? String(localized: "aiWorkspace.inUse")
                     : String(format: String(localized: "aiWorkspace.editorRunning"), session.tool.name))
                    .foregroundStyle(Theme.warning)
                    .padding(.leading, 24)
                    .accessibilityIdentifier("aiWorkspace.session.blocked")
            }
        }
        .font(Theme.Font.caption)
        .accessibilityElement(children: .contain)
    }

    private func row(_ titleKey: String.LocalizationValue, _ value: String, monospaced: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(String(localized: titleKey)).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
            Text(value)
                .font(monospaced ? .system(size: 12, design: .monospaced) : Theme.Font.body)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("aiWorkspace.detail.row")
    }
}
