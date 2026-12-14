import SwiftUI
import EmeraldRustFFI

struct MailAttachmentsView: View {
    @Environment(AppState.self) private var appState
    @StateObject private var viewModel: MailAttachmentsViewModel
    @State private var directGrantIDs: [String]
    @State private var showFolders = false
    @State private var accessMessage: String?

    init(viewModel: MailAttachmentsViewModel? = nil) {
        _viewModel = StateObject(wrappedValue: viewModel ?? .makeDefault())
        _directGrantIDs = State(initialValue: TestProcessIsolation.appStorage.stringArray(forKey: Self.directStorageKey) ?? [])
    }

    private static var directStorageKey: String {
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains(MailRealIntegrationEnvironment.launchArgument) {
            return MailRealIntegrationEnvironment.directStorageKey
        }
        #endif
        return "appStore.mailAttachments.downloadGrants.v1"
    }

    private var libraryPolicy: LibrarySelectionPolicy {
        #if DEBUG
        let arguments = ProcessInfo.processInfo.arguments
        if arguments.contains(MailRealIntegrationEnvironment.launchArgument),
           let index = arguments.firstIndex(of: "-uiTestRealMailFolderPath"), arguments.indices.contains(index + 1) {
            let path = arguments[index + 1]
            return LibrarySelectionPolicy(allowedCanonicalPaths:
                URL(fileURLWithPath: path).lastPathComponent == "Library" ? [path] : [])
        }
        #endif
        return .production()
    }

    private var scopes: [MailScope] {
        var seen: Set<String> = []
        return appState.folderAccessGrants.compactMap { grant in
            guard grant.state == .granted,
                  let display = try? appState.folderAccessDisplay(for: grant.id) else { return nil }
            if libraryPolicy.accepts(display) {
                guard seen.insert(display.canonicalPath).inserted else { return nil }
                return MailScope(grantID: grant.id, kind: .library, canonicalRootPath: display.canonicalPath,
                    accessRevision: appState.folderAccessReplacementRevision)
            }
            if directGrantIDs.contains(grant.id), Self.isDownloadsPath(display.canonicalPath) {
                guard seen.insert(display.canonicalPath).inserted else { return nil }
                return MailScope(grantID: grant.id, kind: .downloads, canonicalRootPath: display.canonicalPath,
                    accessRevision: appState.folderAccessReplacementRevision)
            }
            return nil
        }
    }

    // Picker guidance only. Rust validates the authorized root and all package boundaries.
    private static func isDownloadsPath(_ path: String) -> Bool {
        let url = URL(fileURLWithPath: path, isDirectory: true)
        return url.lastPathComponent == "Mail Downloads" && url.deletingLastPathComponent().lastPathComponent == "Library"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            HStack(alignment: .top) {
                Label(String(localized: "mailAttachments.title"), systemImage: "envelope.badge.fill")
                    .font(Theme.Font.screenTitle)
                Spacer()
                Button(String(localized: "mail.folders")) { showFolders.toggle() }
                    .disabled(viewModel.isBusy || appState.isFolderPickerPresented)
            }
            Text(String(localized: "mail.intro")).foregroundStyle(Theme.textSecondary)
            HStack(alignment: .top) {
                Text(scopes.first?.canonicalRootPath ?? String(localized: "mail.scope.unscanned"))
                    .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary).textSelection(.enabled)
                    .accessibilityIdentifier("mail.library.path")
                Spacer(minLength: 12)
                thresholdMenu
            }
            if let accessMessage { Text(accessMessage).font(Theme.Font.caption).foregroundStyle(Theme.warning) }
            if showFolders { folderManagement }
            switch viewModel.flowState {
            case .idle:
                VStack(spacing: Theme.Spacing.lg) {
                    Spacer()
                    Image(systemName: "envelope.circle.fill").font(.system(size: 72)).foregroundStyle(Theme.cleanup)
                        .accessibilityHidden(true)
                    Text(String(localized: "mail.ready")).font(Theme.Font.cardTitle)
                    Text(String(localized: "mail.safety")).foregroundStyle(Theme.textSecondary)
                        .multilineTextAlignment(.center).frame(maxWidth: 580)
                    scanButton
                    Spacer()
                }
                .frame(maxWidth: .infinity)
                .accessibilityElement(children: .contain).accessibilityIdentifier("mail.idle")
            case .scanning, .cleaning:
                Spacer()
                ProgressView().frame(maxWidth: .infinity)
                Text(String(localized: viewModel.flowState == .scanning ? "mail.scanning" : "mail.cleaning"))
                    .frame(maxWidth: .infinity)
                Button(String(localized: "scanFlow.cleaning.stop")) { viewModel.stop() }
                    .frame(maxWidth: .infinity)
                Spacer()
            case .loaded:
                results
            case .completed:
                if let summary = viewModel.summary {
                    ScrollView {
                        CleanupResultView(summary: summary, title: summary.completionTitle, accentColor: Theme.cleanup)
                    }
                    ResultBar(tool: "mail", status: summary.completionTitle,
                              sameSettings: { Task { await scan() } })
                }
            }
        }
        .padding(Theme.Spacing.xl).frame(maxWidth: .infinity, maxHeight: .infinity)
        .sheet(item: Binding(get: { viewModel.confirmation }, set: { if $0 == nil { viewModel.cancelConfirmation() } })) { confirmation in
            SystemJunkConfirmationSheet(confirmation: confirmation,
                onCancel: { viewModel.cancelConfirmation(id: confirmation.id) },
                onConfirm: {
                    Task {
                        appState.refreshFolderAccess()
                        viewModel.updateScopes(scopes)
                        await viewModel.executeCleanup(scopes: scopes, confirmationID: confirmation.id)
                    }
                })
        }
        .onChange(of: scopes) { _, current in viewModel.updateScopes(current) }
        .announcesScan({
            switch viewModel.flowState {
            case .idle: return .idle
            case .scanning: return .scanning
            case .loaded: return .finished(nil)
            case .cleaning: return .cleaning
            case .completed: return .cleaned
            }
        }(), tool: String(localized: "sidebar.item.mailAttachments"))
        .onDisappear { viewModel.stop(); viewModel.cancelConfirmation() }
    }

    private var thresholdMenu: some View {
        Menu {
            ForEach(MailAttachmentsViewModel.thresholdOptions, id: \.self) { value in
                Button(String(format: String(localized: "mail.minimum"), String(value))) {
                    viewModel.updateMinSizeMib(value)
                }.accessibilityIdentifier("mail.threshold.\(value)")
            }
        } label: {
            Text(String(format: String(localized: "mail.minimum"), String(viewModel.minSizeMib)))
                .fixedSize()
        }
        .disabled(viewModel.isBusy || appState.isFolderPickerPresented)
        .accessibilityIdentifier("mail.threshold")
    }

    private var scanButton: some View {
        Button(String(localized: scopes.isEmpty ? "mail.chooseAndScan" :
            (viewModel.flowState == .loaded ? "devjunk.scanAgain" : "common.scan"))) { Task { await scan() } }
            .buttonStyle(.borderedProminent).tint(Theme.accent).fixedSize()
            .disabled(viewModel.isBusy || appState.isFolderPickerPresented).accessibilityIdentifier("mail.scan")
    }

    private var results: some View {
        VStack(spacing: Theme.Spacing.md) {
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                    Text(String(format: String(localized: "mail.criteria"), String(viewModel.reviewCriteria?.minSizeMib ?? 1)))
                        .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    ForEach(Array(viewModel.scanFailures.enumerated()), id: \.offset) { _, message in
                        Text(message).foregroundStyle(Theme.warning)
                    }
                    ForEach(viewModel.roots) { root in
                        StorageCoverageBanner(presentation: StorageCoveragePresentation(coverage: root.review.coverage))
                        ExcludedItemsNotice(count: root.review.excludedCount)
                        ForEach(root.review.locations, id: \.sourceId) { location in
                            HStack(alignment: .top) {
                                Text(root.scope.canonicalRootPath + (location.relativePath.isEmpty ? "" : "/" + location.relativePath))
                                    .textSelection(.enabled)
                                Spacer()
                                Text(locationStatus(location)).fixedSize(horizontal: true, vertical: false)
                            }.font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                        }
                    }
                    if viewModel.rows.isEmpty { Text(String(localized: "mail.empty")).padding(.vertical) }
                    ForEach(viewModel.rows) { row in
                        Toggle(isOn: Binding(get: { viewModel.selectedIDs.contains(row.id) },
                                             set: { _ in viewModel.toggleSelection(id: row.id) })) {
                            HStack(alignment: .top) {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(row.item.displayName).font(Theme.Font.body)
                                    Text(row.displayLocation).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                                    if let timestamp = row.item.modifiedAtUnix {
                                        Text(String(format: String(localized: "mail.modified"),
                                            Date(timeIntervalSince1970: TimeInterval(timestamp)).formatted(date: .abbreviated, time: .shortened)))
                                            .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                                    }
                                }
                                Spacer(minLength: 8)
                                Text(row.item.size.formattedBytes).monospacedDigit().fixedSize()
                            }
                        }
                        .toggleStyle(.checkbox).disabled(!row.selectable)
                        .padding(Theme.Spacing.md).frame(maxWidth: .infinity, alignment: .leading)
                        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            Divider()
            Text(String(localized: "mail.safety")).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
            HStack {
                Button(String(localized: "devjunk.selectAll")) { viewModel.selectAll() }
                    .accessibilityIdentifier("mail.selectAll")
                Button(String(localized: "devjunk.deselectAll")) { viewModel.clearSelection() }
                Spacer()
                Text(viewModel.selectedBytesTotal.formattedBytes).monospacedDigit()
                Text(String(format: String(localized: "devjunk.selected"), String(viewModel.selectedIDs.count)))
                    .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
            }
            HStack {
                Spacer()
                scanButton
                Button(String(localized: "deletionMode.trash.title")) {
                    appState.refreshFolderAccess()
                    viewModel.updateScopes(scopes)
                    viewModel.requestClean()
                }
                .buttonStyle(.borderedProminent).tint(Theme.accent).fixedSize()
                .disabled(!viewModel.hasSelection).accessibilityIdentifier("mail.clean")
            }
        }
        .accessibilityElement(children: .contain).accessibilityIdentifier("mail.results")
    }

    private var folderManagement: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            ScrollView {
                VStack(alignment: .leading) {
                    ForEach(scopes, id: \.grantID) { scope in
                        HStack {
                            Text(scope.canonicalRootPath).font(Theme.Font.caption).textSelection(.enabled)
                            Spacer()
                            if scope.kind == .downloads {
                                Button(String(localized: "devjunk.scope.remove")) {
                                    directGrantIDs.removeAll {
                                        $0 == scope.grantID || (try? appState.folderAccessDisplay(for: $0).canonicalPath) == scope.canonicalRootPath
                                    }
                                    persistDirectGrants()
                                    viewModel.updateScopes(scopes)
                                }
                            }
                        }
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }.frame(maxHeight: 85)
            Button(String(localized: "mail.addFolder")) { Task { await chooseFolder(directOnly: true) } }
            Text(String(localized: "mail.folderHint")).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
        }.disabled(viewModel.isBusy || appState.isFolderPickerPresented)
    }

    private func locationStatus(_ location: FfiMailLocationStatus) -> String {
        // Mail's own container needs Full Disk Access, which this App Store app never requests.
        if location.state == .unavailable, location.sourceId == "container-mail-downloads" {
            return String(localized: "mail.location.protected")
        }
        let suffix: String
        switch location.state {
        case .pending: suffix = "pending"
        case .scanned: suffix = "scanned"
        case .missing: suffix = "missing"
        case .unavailable: suffix = "unavailable"
        case .partial: suffix = "partial"
        case .cancelled: suffix = "cancelled"
        }
        return String(localized: String.LocalizationValue("mail.location." + suffix))
    }

    private func persistDirectGrants() { TestProcessIsolation.appStorage.set(directGrantIDs, forKey: Self.directStorageKey) }

    private func chooseFolder(directOnly: Bool) async {
        accessMessage = nil
        viewModel.cancelConfirmation()
        switch await appState.requestFolderAccess(startingInHomeLibrary: !directOnly) {
        case .granted(let grant):
            guard let display = try? appState.folderAccessDisplay(for: grant.id) else {
                await appState.revokeFolderAccess(grantID: grant.id)
                accessMessage = String(localized: "systemJunk.access.unavailable"); return
            }
            if Self.isDownloadsPath(display.canonicalPath) {
                directGrantIDs.removeAll {
                    (try? appState.folderAccessDisplay(for: $0).canonicalPath) == display.canonicalPath
                }
                directGrantIDs.append(grant.id)
                persistDirectGrants()
            } else if directOnly || !libraryPolicy.accepts(display) {
                // Remove only the grant this pick just created.
                await appState.revokeFolderAccess(grantID: grant.id)
                accessMessage = directOnly
                    ? String(format: String(localized: "mail.invalidDirectFolder"), display.displayPath)
                    : String(format: String(localized: "mail.invalidFolder"),
                             display.displayPath, AppState.homeLibraryURL.path)
                return
            }
            viewModel.updateScopes(scopes)
        case .cancelled: break
        case .failed: accessMessage = String(localized: "systemJunk.access.unavailable")
        }
    }

    private func scan() async {
        accessMessage = nil
        appState.refreshFolderAccess()
        if scopes.isEmpty { await chooseFolder(directOnly: false) }
        guard accessMessage == nil, !scopes.isEmpty else { return }
        let current = scopes
        viewModel.updateScopes(current)
        await viewModel.startScan(scopes: current)
    }
}
