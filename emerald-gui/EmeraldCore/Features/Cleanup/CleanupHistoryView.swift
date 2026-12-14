import SwiftUI
@preconcurrency import EmeraldRustFFI

/// Items Emerald itself moved to the Trash, with the location the Trash gave each one.
/// Separate from stage recovery: these moves completed. Restore goes through the engine,
/// which checks the item is still the same object, the original name is free, and a saved
/// folder permission covers the original place; anything else stays as it is.
@MainActor
@Observable
final class CleanupHistoryViewModel {
    struct Engine: Sendable {
        var records: @Sendable () async -> [FfiTrashRecord]
        var restore: @Sendable (_ grantID: String, _ recordID: String) async throws -> FfiTrashRestoreOutcome

        static func live(store: any PersistentFileAccessStore = SecurityScopedBookmarkStore()) -> Engine {
            let coordinator = ScopedAccessCoordinator(store: store)
            return Engine(
                records: { await EmeraldBridge.shared.trashHistoryRecords() },
                restore: { grantID, recordID in
                    try await coordinator.withRegisteredAccess(grantID: grantID, registrar: EmeraldBridge.shared) { authority in
                        guard !authority.isReadOnly else { throw FileAccessError.readOnlyVolume }
                        return try await EmeraldBridge.shared.restoreTrashedItem(authorityId: authority.authorityID,
                                                                                 recordId: recordID)
                    }
                })
        }
    }

    private(set) var records: [FfiTrashRecord] = []
    private(set) var pendingRestore: FfiTrashRecord?
    private(set) var restoringID: String?
    /// What the last restore did.
    private(set) var message: String?

    private let engine: Engine
    /// The saved folder whose permission covers an original path, if any.
    private let grantCovering: (String) -> String?

    init(engine: Engine = .live(), grantCovering: @escaping (String) -> String?) {
        self.engine = engine
        self.grantCovering = grantCovering
    }

    func load() async {
        records = await engine.records()
    }

    func canRestore(_ record: FfiTrashRecord) -> Bool {
        record.status == .inTrash && restoringID == nil && grantCovering(record.originalPath) != nil
    }

    func hasPermission(for record: FfiTrashRecord) -> Bool {
        grantCovering(record.originalPath) != nil
    }

    func requestRestore(_ record: FfiTrashRecord) {
        guard canRestore(record) else { return }
        pendingRestore = record
    }

    func cancelRestore() {
        pendingRestore = nil
    }

    /// Starts synchronously, so a second click finds nothing left to confirm.
    @discardableResult
    func confirmRestore() -> Task<Void, Never>? {
        guard let record = pendingRestore, restoringID == nil,
              let grantID = grantCovering(record.originalPath) else { return nil }
        pendingRestore = nil
        restoringID = record.id
        message = nil
        return Task { [engine] in
            let outcome = try? await engine.restore(grantID, record.id)
            message = Self.text(for: outcome)
            restoringID = nil
            await load()
        }
    }

    static func text(for outcome: FfiTrashRestoreOutcome?) -> String {
        switch outcome {
        case .restored: return String(localized: "history.outcome.restored")
        case .notInTrash: return String(localized: "history.outcome.notInTrash")
        case .differentItem: return String(localized: "history.outcome.different")
        case .originalOccupied: return String(localized: "history.outcome.occupied")
        case .outsideFolder: return String(localized: "history.outcome.outside")
        case .notReachable: return String(localized: "history.outcome.unreachable")
        case .failed, nil: return String(localized: "history.outcome.failed")
        }
    }

    static func text(for status: FfiTrashRecordStatus) -> String {
        switch status {
        case .inTrash: return String(localized: "history.status.inTrash")
        case .notInTrash: return String(localized: "history.status.notInTrash")
        case .differentItem: return String(localized: "history.status.different")
        case .notReachable: return String(localized: "history.status.unreachable")
        case .restored: return String(localized: "history.status.restored")
        }
    }
}

struct CleanupHistorySheet: View {
    @Bindable var viewModel: CleanupHistoryViewModel
    let onDone: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            ScreenHeader(icon: "clock.arrow.circlepath", tint: Theme.Tile.emerald,
                         title: String(localized: "history.title"),
                         subtitle: String(localized: "history.subtitle"),
                         info: String(localized: "history.detail"),
                         infoIdentifier: "history.info")
            summary
            ScrollView {
                LazyVStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                    ForEach(viewModel.records, id: \.id) { record in
                        row(record)
                    }
                }
            }
            .frame(minHeight: 200, maxHeight: 380)
            HStack {
                Spacer()
                Button(String(localized: "history.done"), action: onDone)
                    .keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("history.done")
            }
        }
        .padding(Theme.Spacing.xl)
        .frame(width: 640)
        .task { await viewModel.load() }
        .alert(String(localized: "history.confirm.title"),
               isPresented: Binding(get: { viewModel.pendingRestore != nil },
                                    set: { if !$0 { viewModel.cancelRestore() } })) {
            Button(String(localized: "common.cancel"), role: .cancel) { viewModel.cancelRestore() }
            // Destructive, so Return does not choose it.
            Button(String(localized: "history.confirm.restore"), role: .destructive) { viewModel.confirmRestore() }
        } message: {
            if let record = viewModel.pendingRestore {
                Text(String(format: String(localized: "history.confirm.message"), record.originalPath))
            }
        }
    }

    /// How many items Emerald moved, then the one thing to do: restore an item below, or nothing.
    /// The last restore's outcome is the grey note; the records themselves are the details.
    private var summary: some View {
        let records = viewModel.records
        let restorable = records.contains(where: viewModel.canRestore)
        return ResultSummary(
            tone: records.isEmpty ? .calm : .neutral,
            conclusion: records.isEmpty
                ? String(localized: "history.empty.title")
                : String(format: String(localized: "history.result.count"), records.count),
            note: viewModel.message ?? (records.isEmpty ? String(localized: "history.empty.detail") : nil),
            nextStep: String(localized: restorable ? "history.result.restoreBelow" : "result.nothingToDo"),
            identifier: records.isEmpty ? "history.empty" : "history.summary"
        ) { EmptyView() }
    }

    private func row(_ record: FfiTrashRecord) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Image(systemName: record.isDirectory ? "folder.fill" : "doc.fill")
                    .foregroundStyle(Theme.accentText)
                    .accessibilityHidden(true)
                Text(URL(fileURLWithPath: record.originalPath).lastPathComponent).font(Theme.Font.cardTitle)
                Text(String(localized: record.isDirectory ? "history.kind.folder" : "history.kind.file"))
                    .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                Spacer()
                Text(record.logicalSize.formattedBytes).monospacedDigit()
            }
            Text(String(format: String(localized: "history.original"), record.originalPath))
            Text(String(format: String(localized: "history.trashPath"), record.trashPath))
                .foregroundStyle(Theme.textSecondary)
            HStack {
                Text(String(format: String(localized: "history.moved"),
                            Date(timeIntervalSince1970: TimeInterval(record.movedAt))
                                .formatted(date: .abbreviated, time: .shortened)))
                    .foregroundStyle(Theme.textSecondary)
                Text(CleanupHistoryViewModel.text(for: record.status))
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(statusInk(record.status))
                    .padding(.horizontal, 6).padding(.vertical, 2)
                    .background(Capsule().fill(statusInk(record.status).opacity(0.12)))
                if record.status == .inTrash && !viewModel.hasPermission(for: record) {
                    Text(String(localized: "history.noPermission")).foregroundStyle(Theme.textSecondary)
                }
                Spacer()
                Button(String(localized: "devprojects.recovery.show")) {
                    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: record.trashPath)])
                }
                .disabled(record.status != .inTrash && record.status != .notReachable)
                Button(String(localized: "history.restore")) { viewModel.requestRestore(record) }
                    .disabled(!viewModel.canRestore(record))
                    .accessibilityIdentifier("history.restore.\(record.id)")
            }
        }
        .font(Theme.Font.caption)
        .lineLimit(1).truncationMode(.middle)
        .textSelection(.enabled)
        .padding(Theme.Spacing.sm)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
        .accessibilityElement(children: .contain)
    }

    private func statusInk(_ status: FfiTrashRecordStatus) -> Color {
        switch status {
        case .inTrash: return Theme.success
        // Not being in the Trash any more is a state, not a risk: grey.
        default: return Theme.textSecondary
        }
    }
}
