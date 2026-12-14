import AppKit
import Combine
import SwiftUI
@preconcurrency import EmeraldRustFFI

// Settings › Exclusions, after Purge's excluded-folders sheet (`SettingsView.excludedFoldersSheet`,
// MIT, © 2026 Jithin Sabu, commit 7ef6695): add files or folders, see each one's full path and
// date, show it in Finder, remove the rule. The list lives in the Rust engine, which applies it
// to scans and refuses excluded items in every cleanup.

extension Notification.Name {
    /// Posted after the exclusion list changes, so a shown result rescans instead
    /// of offering what the list now covers.
    static let emeraldExclusionsDidChange = Notification.Name("com.emeraldcore.exclusionsDidChange")
}

/// How many results the engine left out because the user excluded them. Kept apart from
/// access problems and partial scans, which say what could not be read.
struct ExcludedItemsNotice: View {
    let count: UInt64

    var body: some View {
        if count > 0 {
            Label(String(format: String(localized: "exclusions.hidden.count"), Int64(count)), systemImage: "nosign")
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("results.excluded-notice")
        }
    }
}

enum ExclusionPresence: Equatable {
    case found
    case missing
    case unreadable
    /// Not inside a saved folder, so Emerald Core can't look. The rule still applies.
    case outsideSavedFolders

    init(_ presence: FfiExclusionPresence) {
        switch presence {
        case .found: self = .found
        case .missing: self = .missing
        case .unreadable: self = .unreadable
        }
    }
}

@MainActor
final class ExclusionsViewModel: ObservableObject {
    @Published private(set) var entries: [FfiExclusion] = []
    @Published private(set) var presence: [String: ExclusionPresence] = [:]
    @Published private(set) var loadFailed = false
    @Published var message: String?

    private let engine: any EmeraldServiceProtocol
    private let storage: any SelectedStorageAccessService
    private let grants: () -> [FolderAccessGrant]

    init(
        engine: any EmeraldServiceProtocol = EmeraldBridge.shared,
        storage: any SelectedStorageAccessService = LiveSelectedStorageAccessService(),
        grants: @escaping () -> [FolderAccessGrant]
    ) {
        self.engine = engine
        self.storage = storage
        self.grants = grants
    }

    func load() async {
        do {
            entries = try await engine.listAllExclusions()
            loadFailed = false
        } catch {
            entries = []
            presence = [:]
            loadFailed = true
            message = String(localized: "exclusions.message.unreadable")
            return
        }
        await refreshPresence()
    }

    /// Each saved folder is opened in turn to look for the exclusions inside it.
    private func refreshPresence() async {
        var seen: [String: ExclusionPresence] = [:]
        for grant in grants() where grant.state == .granted {
            guard let states = try? await storage.exclusionStates(grantID: grant.id) else { continue }
            for state in states { seen[state.exclusionId] = ExclusionPresence(state.presence) }
        }
        presence = Dictionary(uniqueKeysWithValues: entries.filter { $0.kind == .path }.map {
            ($0.exclusionId, seen[$0.exclusionId] ?? .outsideSavedFolders)
        })
    }

    func add(_ urls: [URL]) async {
        guard !urls.isEmpty else { return }
        var added = 0, covered = 0, failed = 0
        for url in urls {
            do {
                switch try await engine.addExclusionPath(path: url.path).outcome {
                case .added: added += 1
                case .coveredByFolder: covered += 1
                case .alreadyExcluded: break
                }
            } catch {
                failed += 1
            }
        }
        if failed > 0 {
            message = String(localized: "exclusions.message.saveFailed")
        } else if added > 0 {
            message = String(format: String(localized: "exclusions.message.added"), added)
        } else if covered > 0 {
            message = String(localized: "exclusions.message.covered")
        } else {
            message = String(localized: "exclusions.message.already")
        }
        if added > 0 { NotificationCenter.default.post(name: .emeraldExclusionsDidChange, object: nil) }
        await load()
    }

    /// Drops the rule only; the file stays where it is.
    func remove(_ entry: FfiExclusion) async {
        guard await engine.revokeSelectedStorageExclusion(exclusionId: entry.exclusionId) else {
            message = String(localized: "exclusions.message.removeFailed")
            return
        }
        message = String(format: String(localized: "exclusions.message.removed"), entry.displayName)
        NotificationCenter.default.post(name: .emeraldExclusionsDidChange, object: nil)
        await load()
    }
}

struct ExclusionsSettingsTab: View {
    @StateObject private var model: ExclusionsViewModel

    init(appState: AppState) {
        _model = StateObject(wrappedValue: ExclusionsViewModel(grants: { [weak appState] in
            appState?.folderAccessGrants ?? []
        }))
    }

    var body: some View {
        Form {
            Section {
                VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                    Text(String(localized: "exclusions.explanation"))
                        .font(.callout)
                    Text(String(localized: "exclusions.scope"))
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)
                    Text(String(localized: "exclusions.access"))
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)
                }
                .fixedSize(horizontal: false, vertical: true)
                Button(action: chooseItems) {
                    Label(String(localized: "exclusions.add"), systemImage: "plus")
                }
                .accessibilityIdentifier("settings.exclusions.add")
                if let message = model.message {
                    Label(message, systemImage: "info.circle")
                        .font(.caption)
                        .accessibilityIdentifier("settings.exclusions.message")
                }
            } header: {
                Text(String(localized: "settings.tab.exclusions"))
            }

            Section {
                if model.entries.isEmpty {
                    Text(String(localized: model.loadFailed ? "exclusions.message.unreadable" : "exclusions.empty"))
                        .foregroundStyle(Theme.textSecondary)
                }
                ForEach(model.entries, id: \.exclusionId) { entry in
                    row(entry)
                }
            } header: {
                Text(String(localized: "exclusions.list"))
            } footer: {
                Text(String(localized: "exclusions.remove.explanation"))
            }
        }
        .formStyle(.grouped)
        .padding()
        .task { await model.load() }
    }

    private func row(_ entry: FfiExclusion) -> some View {
        let presence = model.presence[entry.exclusionId]
        return HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: entry.kind == .spaceLens ? "chart.pie" : "nosign")
                .foregroundStyle(Theme.textSecondary)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(entry.displayName)
                    .lineLimit(1)
                Text(entry.kind == .path ? entry.path : String(localized: "exclusions.spaceLensOnly"))
                    .font(.caption.monospaced())
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                    .help(entry.path)
                Text(details(entry, presence))
                    .font(.caption2)
                    .foregroundStyle(presence == .missing ? Theme.warning : .secondary)
            }
            Spacer(minLength: Theme.Spacing.sm)
            Button {
                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: entry.path)])
            } label: {
                Image(systemName: "magnifyingglass")
            }
            .buttonStyle(.borderless)
            .disabled(entry.kind != .path || presence == .missing)
            .help(String(localized: "largeOldFiles.action.reveal"))
            .accessibilityLabel(Text(String(localized: "largeOldFiles.action.reveal")))
            Button(role: .destructive) {
                Task { await model.remove(entry) }
            } label: {
                Image(systemName: "minus.circle")
            }
            .buttonStyle(.borderless)
            .help(String(format: String(localized: "exclusions.remove.help"), entry.displayName))
            .accessibilityLabel(Text(String(format: String(localized: "exclusions.remove.a11y"), entry.displayName)))
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("settings.exclusions.row")
    }

    private func details(_ entry: FfiExclusion, _ presence: ExclusionPresence?) -> String {
        let date = Date(timeIntervalSince1970: Double(entry.createdUnixMs) / 1000)
            .formatted(date: .abbreviated, time: .omitted)
        let state: String? = switch presence {
        case .found: String(localized: "exclusions.state.found")
        case .missing: String(localized: "exclusions.state.missing")
        case .unreadable: String(localized: "exclusions.state.unreadable")
        case .outsideSavedFolders: String(localized: "exclusions.state.outside")
        case nil: nil
        }
        return String(format: String(localized: "exclusions.added.on"), date) + (state.map { " · " + $0 } ?? "")
    }

    /// Any file or folder: an exclusion only takes things away, so the panel's
    /// access is used once to find the real path and never kept.
    private func chooseItems() {
        ExclusionItemPicker.choose(
            prompt: String(localized: "exclusions.panel.prompt"),
            message: String(localized: "exclusions.panel.message")
        ) { urls in Task { await model.add(urls) } }
    }
}
