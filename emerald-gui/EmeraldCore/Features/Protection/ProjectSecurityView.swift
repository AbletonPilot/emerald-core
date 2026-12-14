import SwiftUI
@preconcurrency import EmeraldRustFFI

/// Protection › Project Security: a read-only check of one saved project folder for exposed
/// secrets, risky install/config/code patterns and, with consent, vulnerable locked versions.
/// Values arrive masked from the engine; nothing here can show, copy or speak a full secret.
struct ProjectSecurityView: View {
    @Environment(AppState.self) private var appState
    private var isShown: Bool { appState.selectedSection == .projectSecurity }
    @State private var viewModel: ProjectSecurityViewModel
    /// Remembered across visits, so returning keeps the chosen folder.
    @AppStorage("appStore.projectSecurity.lastGrant.v1", store: TestProcessIsolation.appStorage) private var storedGrantID = ""

    #if DEBUG
    private let fixture = ProjectSecurityFixture.current()
    #endif

    init(viewModel: ProjectSecurityViewModel? = nil) {
        #if DEBUG
        if viewModel == nil, let fixture = ProjectSecurityFixture.current() {
            _viewModel = State(initialValue: fixture.makeViewModel())
            return
        }
        #endif
        _viewModel = State(initialValue: viewModel ?? ProjectSecurityViewModel())
    }

    /// Saved folder grants the user can pick: `(grant ID, label)`.
    private var folders: [(id: String, label: String)] {
        #if DEBUG
        if let fixture {
            return fixture.hasFolder ? [(ProjectSecurityFixture.grantID, ProjectSecurityFixture.folderLabel)] : []
        }
        #endif
        // A project picked inside the home folder is a location in the home grant, not a saved folder.
        return appState.folderChoices(for: .projectSecurity, selected: storedGrantID).map { ($0.id, appState.folderAccessLabel(for: $0)) }
    }

    private var folderID: String? {
        #if DEBUG
        if fixture != nil { return folders.first?.id }
        #endif
        return folders.first { $0.id == storedGrantID }?.id
    }

    var body: some View {
        // Read here, not only inside the sheet's binding, so switching tools redraws this view.
        let shown = isShown
        return VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            ScreenHeader(
                icon: "lock.shield.fill",
                tint: Theme.Tile.protection,
                title: String(localized: "projectSecurity.title"),
                subtitle: String(localized: "projectSecurity.subtitle"),
                info: String(localized: "projectSecurity.info"),
                infoIdentifier: "projectSecurity.info"
            ) { EmptyView() }
            controls
            switch viewModel.phase {
            case .idle:
                stateScroll {
                    StateCard(
                        title: String(localized: folderID == nil ? "projectSecurity.noFolder" : "projectSecurity.ready"),
                        detail: String(localized: "projectSecurity.readOnly"),
                        primary: folderID == nil
                            ? StateCardAction(title: String(localized: "projectSecurity.chooseFolder"), icon: "folder.badge.plus",
                                              identifier: "projectSecurity.chooseFolder.primary",
                                              isDisabled: appState.isFolderPickerPresented, isDefault: true) {
                                Task { await chooseFolder() }
                            }
                            : StateCardAction(title: String(localized: "projectSecurity.scan"), icon: "lock.shield",
                                              identifier: "projectSecurity.scan", isDefault: true) {
                                if let folderID { viewModel.scan(grantID: folderID) }
                            }
                    ) {
                        HeroEmblem(symbol: "lock.shield", tint: Theme.Tile.protection)
                    }
                }
            case .scanning:
                stateScroll {
                    StateCard(
                        title: String(localized: "projectSecurity.scanning"),
                        detail: progressText,
                        detailIdentifier: "projectSecurity.progress",
                        secondary: StateCardAction(title: String(localized: "scanFlow.cleaning.stop"),
                                                   identifier: "projectSecurity.stop", isCancel: true) { viewModel.stop() }
                    ) {
                        ScanHero(color: Theme.Tile.protection, size: 148) {
                            ProgressRing(progress: nil, lineWidth: 8, size: 80, color: Theme.accent)
                        }
                    }
                }
            case .failed:
                stateScroll {
                    ErrorStateView(message: String(localized: "projectSecurity.failed"), onRetry: folderID.map { id in
                        { viewModel.scan(grantID: id) }
                    })
                }
            case .loaded:
                results
            }
            }
            .padding(Theme.Spacing.xl)
            if viewModel.phase == .loaded { resultBar }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        // Asked only while this tool is shown: a hidden tool stays mounted, and its sheet sat
        // over whatever tool came next. Leaving answers nothing; the question waits.
        .sheet(isPresented: Binding(
            get: { viewModel.dependencyState == .askConsent && viewModel.phase == .loaded && shown },
            set: { if !$0 && shown && viewModel.dependencyState == .askConsent { viewModel.answerConsent(send: false) } }
        )) {
            OSVConsentSheet(onAnswer: viewModel.answerConsent(send:))
        }
        .environment(\.scannedFolderID, folderID)
        .announcesScan({
            switch viewModel.phase {
            case .idle: return .idle
            case .scanning: return .scanning
            case .loaded: return .finished(summaryText)
            case .failed: return .failed
            }
        }(), tool: String(localized: "projectSecurity.title"))
    }

    private var progressText: String {
        if viewModel.progressPhase == "reading", viewModel.progressTotal > 0 {
            return String(format: String(localized: "projectSecurity.progress.reading"),
                          viewModel.progressCurrent.formatted(), viewModel.progressTotal.formatted())
        }
        return String(format: String(localized: "projectSecurity.progress.listing"), viewModel.progressCurrent.formatted())
    }

    private var summaryText: String {
        String(format: String(localized: "projectSecurity.summary"),
               viewModel.count(.high), viewModel.count(.medium), viewModel.count(.low), viewModel.count(.needsReview))
    }

    private var controls: some View {
        HStack(spacing: Theme.Spacing.sm) {
            Picker(String(localized: "projectSecurity.folder"), selection: Binding(
                get: { folderID ?? "" }, set: { newID in
                    // Another folder is scanned at once.
                    let changed = newID != folderID
                    storedGrantID = newID
                    if changed, !newID.isEmpty { viewModel.scan(grantID: newID) }
                })) {
                Text(String(localized: "projectSecurity.noFolderChosen")).tag("")
                ForEach(folders, id: \.id) { folder in
                    Text(folder.label).tag(folder.id)
                }
            }
            .frame(maxWidth: 320)
            .disabled(viewModel.isBusy)
            .accessibilityIdentifier("projectSecurity.folder")
            Button(String(localized: "projectSecurity.chooseFolder")) { Task { await chooseFolder() } }
                .secondaryButtonLabel()
                .disabled(appState.isFolderPickerPresented || viewModel.isBusy)
                .accessibilityIdentifier("projectSecurity.chooseFolder")
            Spacer()
        }
    }

    /// Read-only: scanning the same folder again or going back is the menu; showing the first
    /// item to check is the one thing to do.
    private var resultBar: some View {
        let count = viewModel.activeFindings.count
        return ResultBar(
            tool: "projectSecurity",
            status: summaryText,
            sameSettings: folderID.map { id in { viewModel.scan(grantID: id) } },
            changeSettings: viewModel.returnToSetup,
            isRescanDisabled: viewModel.isBusy,
            primary: count == 0 ? nil : ResultAction(title: String(localized: "projectSecurity.result.showFirst"),
                                                    icon: "arrow.down.circle",
                                                    identifier: "projectSecurity.result.showFirst") {
                viewModel.filter = .all
                viewModel.selectedID = viewModel.visibleFindings.first?.fingerprint
            }
        )
    }

    private func stateScroll<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        ScrollView { content() }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    /// Conclusion first: how many items to check (or none), one thing to do, the rest folded.
    /// The packages line stays visible while it waits for an answer or offers Allow or Retry.
    private var summary: some View {
        let count = viewModel.activeFindings.count
        let dependenciesNeedYou: Bool = switch viewModel.dependencyState {
        case .askConsent, .checking, .declined, .offline, .failed: true
        case .none, .checked: false
        }
        return VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            ResultSummary(
            tone: viewModel.conclusionTone,
            conclusion: count == 0 ? String(localized: "projectSecurity.result.clean")
                : String(format: String(localized: "projectSecurity.result.items"), count),
            note: viewModel.testCodeCount > 0
                ? String(format: String(localized: "projectSecurity.result.testCodeNote"), viewModel.testCodeCount) : nil,
            nextStep: count == 0 ? String(localized: "result.nothingToDo") : nil,
            identifier: "projectSecurity.result"
        ) {
            if !dependenciesNeedYou { DependencyStatusRow(viewModel: viewModel) }
            ForEach(notes, id: \.self) { note in
                Text(note).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
            }
        }
            if dependenciesNeedYou { DependencyStatusRow(viewModel: viewModel) }
        }
    }

    @ViewBuilder private var severityChips: some View {
        ForEach([FfiSecuritySeverity.high, .medium, .low, .needsReview], id: \.self) { severity in
            StatusChip(icon: severity.symbol,
                       text: String(format: String(localized: "projectSecurity.count"), severity.label,
                                    viewModel.count(severity)),
                       tint: severity.tint)
                .accessibilityIdentifier("projectSecurity.count.\(severity.identifier)")
        }
        if viewModel.testCodeCount > 0 {
            StatusChip(icon: "testtube.2",
                       text: String(format: String(localized: "projectSecurity.count"),
                                    String(localized: "projectSecurity.testCode"), viewModel.testCodeCount))
                .accessibilityIdentifier("projectSecurity.count.testCode")
        }
    }

    private var results: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            summary
            if !viewModel.allFindings.isEmpty {
                // Purge's header (read-only: no Select All); the severity counts stay beside it.
                ResultHeader(
                    tool: "projectSecurity", count: viewModel.activeFindings.count,
                    chips: ProjectSecurityViewModel.Filter.allCases.map { filter in
                        ResultChip(id: filter.rawValue, title: filter.label, count: viewModel.count(filter))
                    },
                    selectedChip: Binding(rawValue: $viewModel.filter)
                )
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 110), alignment: .leading)], alignment: .leading,
                          spacing: Theme.Spacing.xs) { severityChips }
            }
            if !viewModel.allFindings.isEmpty {
                HStack(alignment: .top, spacing: Theme.Spacing.md) {
                    List(selection: $viewModel.selectedID) {
                        ForEach(viewModel.visibleFindings, id: \.fingerprint, content: row)
                        if !viewModel.testCodeFindings.isEmpty {
                            DisclosureGroup(isExpanded: $viewModel.showsTestCode) {
                                ForEach(viewModel.testCodeFindings, id: \.fingerprint, content: row)
                            } label: {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(String(format: String(localized: "projectSecurity.testCode.group"),
                                                viewModel.testCodeFindings.count))
                                        .font(Theme.Font.body.weight(.semibold))
                                    Text(String(localized: "projectSecurity.testCode.detail"))
                                        .font(Theme.Font.caption)
                                        .foregroundStyle(.secondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .togglesDisclosure($viewModel.showsTestCode)
                                .accessibilityElement(children: .combine)
                                .accessibilityIdentifier("projectSecurity.testCode")
                            }
                        }
                        // The last row of the list, so it scrolls into reach at any window height.
                        if viewModel.ignoredCount > 0 {
                            Toggle(String(format: String(localized: "projectSecurity.showIgnored"), viewModel.ignoredCount),
                                   isOn: $viewModel.showsIgnored)
                                .selectionDisabled()
                                .accessibilityIdentifier("projectSecurity.showIgnored")
                        }
                    }
                    // Both columns scroll, so they may shrink rather than push the window.
                    .frame(minWidth: 300, idealWidth: 380, maxWidth: 460, minHeight: 0)
                    .accessibilityIdentifier("projectSecurity.list")
                    if let finding = viewModel.selected {
                        FindingDetail(finding: finding, viewModel: viewModel)
                            .frame(minHeight: 0)
                    } else {
                        Spacer()
                    }
                }
            } else {
                Spacer()
            }
        }
    }

    private func row(_ finding: FfiSecurityFinding) -> some View {
        FindingRow(finding: finding, isIgnored: viewModel.ignored.contains(finding.fingerprint),
                   isSelected: viewModel.selectedID == finding.fingerprint)
            .tag(finding.fingerprint)
    }

    private var notes: [String] {
        guard let report = viewModel.report else { return [] }
        var notes = [String(localized: "projectSecurity.note.currentFiles")]
        if report.skippedFiles > 0 || report.skippedFolders > 0 {
            notes.append(String(format: String(localized: "projectSecurity.note.skipped"),
                                Int(report.skippedFiles), Int(report.skippedFolders)))
        }
        if report.truncated { notes.append(String(localized: "projectSecurity.note.truncated")) }
        return notes
    }

    private func chooseFolder() async {
        if case .granted(let grant) = await appState.requestFolderAccess(projectAtHome: true) {
            storedGrantID = grant.id
            viewModel.scan(grantID: grant.id)
        }
    }
}

private struct DependencyStatusRow: View {
    let viewModel: ProjectSecurityViewModel

    var body: some View {
        HStack(spacing: Theme.Spacing.xs) {
            Image(systemName: "shippingbox").foregroundStyle(Theme.textSecondary)
            Text(text)
                .font(Theme.Font.body)
                .accessibilityIdentifier("projectSecurity.dependencies")
            if viewModel.dependencyState == .checking {
                ProgressView().controlSize(.small)
            }
            switch viewModel.dependencyState {
            case .declined:
                Button(String(localized: "projectSecurity.deps.allow")) { viewModel.askConsentAgain() }
                    .buttonStyle(.link)
                    .accessibilityIdentifier("projectSecurity.deps.allow")
            case .offline, .failed:
                Button(String(localized: "projectSecurity.deps.retry")) { viewModel.startDependencyCheck() }
                    .buttonStyle(.link)
                    .accessibilityIdentifier("projectSecurity.deps.retry")
            default:
                EmptyView()
            }
            Spacer()
        }
    }

    private var text: String {
        let unsupported = (viewModel.report?.lockfiles ?? []).filter { $0.state == .unsupported }.map(\.path)
        let suffix = unsupported.isEmpty ? "" : " · " + String(format: String(localized: "projectSecurity.deps.unsupported"),
                                                               unsupported.joined(separator: ", "))
        switch viewModel.dependencyState {
        case .none:
            return String(localized: "projectSecurity.deps.none") + suffix
        case .askConsent:
            return String(localized: "projectSecurity.deps.asking") + suffix
        case .declined:
            return String(localized: "projectSecurity.deps.declined") + suffix
        case .checking:
            return String(localized: "projectSecurity.deps.checking")
        case .checked(let packages, let vulnerable, let partial):
            let line = String(format: String(localized: "projectSecurity.deps.checked"), packages, vulnerable)
            return line + (partial ? " · " + String(localized: "projectSecurity.deps.partial") : "") + suffix
        case .offline:
            return String(localized: "projectSecurity.deps.offline") + suffix
        case .failed:
            return String(localized: "projectSecurity.deps.failed") + suffix
        }
    }
}

private struct FindingRow: View {
    let finding: FfiSecurityFinding
    let isIgnored: Bool
    let isSelected: Bool

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Theme.Spacing.sm) {
            Image(systemName: finding.severity.symbol)
                .foregroundStyle(finding.severity.tint)
                // The selection colour behind a tinted symbol loses contrast; a white disc keeps it.
                .background(Circle().fill(Color.white).padding(1).opacity(isSelected ? 1 : 0))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(ProjectSecurityText.problem(finding))
                    .font(Theme.Font.body)
                    .lineLimit(2)
                Text(finding.location)
                    .font(.system(size: 11, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        }
        .opacity(isIgnored ? 0.5 : 1)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([finding.severity.label, ProjectSecurityText.problem(finding), finding.spokenLocation,
                             isIgnored ? String(localized: "projectSecurity.ignored") : nil]
            .compactMap { $0 }.joined(separator: ", "))
        .accessibilityIdentifier("projectSecurity.finding.\(finding.fingerprint)")
    }
}

private struct FindingDetail: View {
    @State private var showsRule = false
    let finding: FfiSecurityFinding
    let viewModel: ProjectSecurityViewModel

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                HStack(spacing: Theme.Spacing.xs) {
                    StatusChip(icon: finding.severity.symbol, text: finding.severity.label, tint: finding.severity.tint)
                    StatusChip(icon: "tag", text: finding.category.label)
                    if finding.category != .dependency {
                        StatusChip(icon: "point.3.connected.trianglepath.dotted", text: finding.git.label)
                    }
                    if finding.testCode {
                        StatusChip(icon: "testtube.2", text: String(localized: "projectSecurity.testCode"))
                    }
                }
                Text(ProjectSecurityText.problem(finding))
                    .font(Theme.Font.cardTitle)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("projectSecurity.detail.problem")
                row("projectSecurity.detail.location", finding.location, monospaced: true)
                row("projectSecurity.detail.reason", ProjectSecurityText.reason(finding))
                row("projectSecurity.detail.fix", ProjectSecurityText.fix(finding))
                if !finding.evidence.isEmpty {
                    row("projectSecurity.detail.evidence", finding.evidence, monospaced: true)
                }
                row("projectSecurity.detail.falsePositive", finding.falsePositive.label)
                // Rule ids are for people who want them: folded.
                DisclosureGroup(isExpanded: $showsRule) {
                    row("projectSecurity.detail.rule", finding.ruleId, monospaced: true)
                        .padding(.top, Theme.Spacing.xs)
                } label: {
                    Text(String(localized: "result.details")).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .togglesDisclosure($showsRule)
                }
                .accessibilityIdentifier("projectSecurity.detail.more")
                // One button per line: the detail is narrow in German and French, and a measuring
                // layout (ViewThatFits, a grid) here stops the scroll view from shrinking.
                VStack(alignment: .leading, spacing: Theme.Spacing.sm) { actions }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(Theme.Spacing.md)
        }
        .background(RoundedRectangle(cornerRadius: 12).fill(Theme.textPrimary.opacity(0.04)))
        .accessibilityIdentifier("projectSecurity.detail")
    }

    @ViewBuilder private var actions: some View {
        EmeraldButton(title: String(localized: "projectSecurity.reveal"), icon: "folder",
                      style: .secondary, size: .small) { Task { await viewModel.reveal(finding) } }
            .accessibilityIdentifier("projectSecurity.reveal")
        EmeraldButton(title: String(localized: "projectSecurity.open"), icon: "doc.text",
                      style: .secondary, size: .small, isDisabled: !finding.canOpenInEditor) {
            Task { await viewModel.open(finding) }
        }
        .accessibilityIdentifier("projectSecurity.open")
        EmeraldButton(title: String(localized: viewModel.ignored.contains(finding.fingerprint)
                                    ? "projectSecurity.unignore" : "projectSecurity.ignore"),
                      icon: "eye.slash", style: .secondary, size: .small) { viewModel.toggleIgnored(finding) }
            .accessibilityIdentifier("projectSecurity.ignore")
    }

    private func row(_ titleKey: String.LocalizationValue, _ value: String, monospaced: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(String(localized: titleKey))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            Text(value)
                .font(monospaced ? .system(size: 12, design: .monospaced) : Theme.Font.body)
                .textSelection(.disabled)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}

/// First use of the dependency check: what is sent and where, in one line. "Don't Send" is the
/// default; Return and Escape both answer it.
struct OSVConsentSheet: View {
    let onAnswer: (Bool) -> Void
    @FocusState private var dontSendFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            Text(String(localized: "projectSecurity.consent.title"))
                .font(.title3.weight(.semibold))
                .fixedSize(horizontal: false, vertical: true)
            Text(String(localized: "projectSecurity.consent.body"))
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("projectSecurity.consent.body")
            Text(String(localized: "projectSecurity.consent.note"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button(String(localized: "projectSecurity.consent.send")) { onAnswer(true) }
                    .fixedSize()
                    .accessibilityIdentifier("projectSecurity.consent.send")
                Button(String(localized: "projectSecurity.consent.dontSend")) { onAnswer(false) }
                    .keyboardShortcut(.defaultAction)
                    .focused($dontSendFocused)
                    .fixedSize()
                    .accessibilityIdentifier("projectSecurity.consent.dontSend")
            }
        }
        .padding(Theme.Spacing.xl)
        .frame(width: 460)
        .defaultFocus($dontSendFocused, true)
        // AppKit puts the sheet's first key view (Send) in focus; Space must not send.
        .onAppear { DispatchQueue.main.async { dontSendFocused = true } }
        .onExitCommand { onAnswer(false) }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("projectSecurity.consent")
    }
}

/// Every user-facing sentence about a finding. Gitleaks' English rule descriptions are never
/// shown; a secret is described by where it is, with its rule id as a code-style label.
enum ProjectSecurityText {
    static func problem(_ finding: FfiSecurityFinding) -> String {
        switch finding.category {
        case .secret:
            if finding.line == 0 { return String(localized: "projectSecurity.secret.file.problem") }
            return String(localized: finding.isGenericSecret ? "projectSecurity.secret.generic.problem"
                                                             : "projectSecurity.secret.problem")
        case .dependency:
            let dependency = finding.dependency
            return String(format: String(localized: "projectSecurity.dependency.problem"),
                          dependency?.name ?? "", dependency?.version ?? "")
        case .pattern:
            return localized("projectSecurity.rule.\(finding.ruleId).problem")
        }
    }

    static func reason(_ finding: FfiSecurityFinding) -> String {
        switch finding.category {
        case .secret:
            if finding.isGenericSecret { return String(localized: "projectSecurity.secret.generic.reason") }
            switch finding.git {
            case .tracked: return String(localized: "projectSecurity.secret.reason.tracked")
            case .localOnly: return String(localized: "projectSecurity.secret.reason.localOnly")
            case .unknown: return String(localized: "projectSecurity.secret.reason.unknown")
            }
        case .dependency:
            return String(format: String(localized: "projectSecurity.dependency.reason"), finding.ruleId)
        case .pattern:
            return localized("projectSecurity.rule.\(finding.ruleId).reason")
        }
    }

    static func fix(_ finding: FfiSecurityFinding) -> String {
        switch finding.category {
        case .secret:
            if finding.line == 0 { return String(localized: "projectSecurity.secret.file.fix") }
            // A key Git never saw only needs keeping safe; one in Git needs replacing.
            switch finding.git {
            case .tracked: return String(localized: "projectSecurity.secret.fix")
            case .localOnly: return String(localized: "projectSecurity.secret.fix.localOnly")
            case .unknown: return String(localized: "projectSecurity.secret.fix.unknown")
            }
        case .dependency:
            if let fixed = finding.dependency?.fixedVersion {
                return String(format: String(localized: "projectSecurity.dependency.fix"), fixed)
            }
            return String(localized: "projectSecurity.dependency.fix.unknown")
        case .pattern:
            return localized("projectSecurity.rule.\(finding.ruleId).fix")
        }
    }

    private static func localized(_ key: String) -> String {
        String(localized: String.LocalizationValue(key))
    }
}

extension FfiSecurityFinding {
    var isGenericSecret: Bool { category == .secret && ruleId.contains("generic") }

    var location: String { line > 0 ? "\(path):\(line)" : path }

    var spokenLocation: String {
        line > 0 ? String(format: String(localized: "projectSecurity.spokenLocation"), path, Int(line)) : path
    }
}

extension FfiSecuritySeverity {
    var label: String {
        switch self {
        case .high: return String(localized: "projectSecurity.severity.high")
        case .medium: return String(localized: "projectSecurity.severity.medium")
        case .low: return String(localized: "projectSecurity.severity.low")
        case .needsReview: return String(localized: "projectSecurity.severity.needsReview")
        }
    }

    var symbol: String {
        switch self {
        case .high: return "exclamationmark.octagon.fill"
        case .medium: return "exclamationmark.triangle.fill"
        case .low: return "info.circle.fill"
        case .needsReview: return "questionmark.circle.fill"
        }
    }

    var tint: Color {
        switch self {
        case .high: return Theme.danger
        case .medium: return Theme.warning
        case .low: return Theme.info
        case .needsReview: return Theme.textSecondary
        }
    }

    var identifier: String {
        switch self {
        case .high: return "high"
        case .medium: return "medium"
        case .low: return "low"
        case .needsReview: return "needsReview"
        }
    }
}

extension FfiSecurityCategory {
    var label: String {
        switch self {
        case .secret: return String(localized: "projectSecurity.category.secret")
        case .dependency: return String(localized: "projectSecurity.category.dependency")
        case .pattern: return String(localized: "projectSecurity.category.pattern")
        }
    }
}

extension FfiSecurityGitState {
    var label: String {
        switch self {
        case .tracked: return String(localized: "projectSecurity.git.tracked")
        case .localOnly: return String(localized: "projectSecurity.git.localOnly")
        case .unknown: return String(localized: "projectSecurity.git.unknown")
        }
    }
}

extension FfiSecurityLikelihood {
    var label: String {
        switch self {
        case .low: return String(localized: "projectSecurity.falsePositive.low")
        case .medium: return String(localized: "projectSecurity.falsePositive.medium")
        case .high: return String(localized: "projectSecurity.falsePositive.high")
        }
    }
}

extension ProjectSecurityViewModel.Filter {
    var label: String {
        switch self {
        case .all: return String(localized: "projectSecurity.category.all")
        case .secret: return String(localized: "projectSecurity.category.secret")
        case .dependency: return String(localized: "projectSecurity.category.dependency")
        case .pattern: return String(localized: "projectSecurity.category.pattern")
        }
    }
}
