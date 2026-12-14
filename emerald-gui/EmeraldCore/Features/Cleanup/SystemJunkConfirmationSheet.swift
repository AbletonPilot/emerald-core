import SwiftUI
@preconcurrency import EmeraldRustFFI

struct ScanCleanConfirmation: Identifiable, Equatable {
    struct Item: Identifiable, Equatable {
        let id: String
        let name: String
        let location: String
        let bytes: UInt64
        /// Moved to the Trash; otherwise deleted at once. Every caller says which.
        let trash: Bool
        /// The category the row sits under in the confirmation, when the tool has one.
        var group: String? = nil
    }

    var deletesAtOnce: Bool { items.contains { !$0.trash } }
    var movesToTrash: Bool { items.contains(where: \.trash) }

    let id: UUID
    let items: [Item]
    let logicalBytes: UInt64?
    /// The rows chosen, when an item groups several (Quick Clean's categories); else one per item.
    var selectedCount: Int? = nil
    /// What else the user should know before confirming (AI Workspace: a conversation cannot be resumed).
    var notes: [String] = []

    var count: Int { selectedCount ?? items.count }

    /// What the run frees, in the words of its mode: deleted at once frees now, the Trash only
    /// once it is emptied.
    var freedLine: String {
        func total(trash: Bool) -> UInt64? {
            let chosen = items.filter { $0.trash == trash }
            return chosen.isEmpty ? nil : chosen.reduce(UInt64(0)) { $0 &+ $1.bytes }
        }
        return RemovalSizeLine.text(toTrash: total(trash: true), deleted: total(trash: false))
    }
}

struct ScanCleanConfirmationContext: Equatable {
    let reviewIdentity: String
    let accessIdentity: String
    let selectedIDs: Set<String>
}

/// A restored permission is not a fresh review. Only a new scan binds both IDs again.
enum ScanCleanReviewAccess: Equatable {
    case current
    case needsFolder
    case needsScan

    init(requiresGrant: Bool, scannedGrantID: String?, currentGrantID: String?) {
        guard requiresGrant else { self = .current; return }
        guard let currentGrantID else { self = .needsFolder; return }
        self = scannedGrantID == currentGrantID ? .current : .needsScan
    }
}

struct ScanCleanConfirmationExecution {
    let id: UUID
    let candidateIDs: [String]
    let context: ScanCleanConfirmationContext
    fileprivate let generation: UInt64
}

@MainActor
final class ScanCleanConfirmationState: ObservableObject {
    @Published private(set) var pending: ScanCleanConfirmation?
    private var pendingContext: ScanCleanConfirmationContext?
    private var queuedExecutionID: UUID?
    private var generation: UInt64 = 0

    @discardableResult
    func prepare(
        items: [ScanCleanConfirmation.Item],
        context: ScanCleanConfirmationContext
    ) -> ScanCleanConfirmation? {
        invalidate()

        let ids = items.map(\.id)
        guard !items.isEmpty,
              !context.reviewIdentity.isEmpty,
              !context.accessIdentity.isEmpty,
              ids.allSatisfy({ !$0.isEmpty }),
              Set(ids).count == ids.count,
              Set(ids) == context.selectedIDs else {
            return nil
        }

        var total: UInt64 = 0
        var didOverflow = false
        for item in items {
            let addition = total.addingReportingOverflow(item.bytes)
            total = addition.partialValue
            didOverflow = didOverflow || addition.overflow
        }

        let confirmation = ScanCleanConfirmation(
            id: UUID(),
            items: items,
            logicalBytes: didOverflow ? nil : total
        )
        pending = confirmation
        pendingContext = context
        return confirmation
    }

    func cancel(id: UUID) {
        guard pending?.id == id else { return }
        invalidate()
    }

    func consume(
        id: UUID,
        context: ScanCleanConfirmationContext
    ) -> [String]? {
        consumeExecution(id: id, context: context)?.candidateIDs
    }

    func consumeExecution(
        id: UUID,
        context: ScanCleanConfirmationContext
    ) -> ScanCleanConfirmationExecution? {
        guard let pending,
              pending.id == id,
              pending.logicalBytes != nil,
              pendingContext == context else {
            return nil
        }

        let execution = ScanCleanConfirmationExecution(
            id: UUID(),
            candidateIDs: pending.items.map(\.id),
            context: context,
            generation: generation
        )
        self.pending = nil
        pendingContext = nil
        queuedExecutionID = execution.id
        return execution
    }

    func claimIfCurrent(
        _ execution: ScanCleanConfirmationExecution,
        currentContext: ScanCleanConfirmationContext?
    ) -> [String]? {
        guard execution.generation == generation,
              execution.context == currentContext,
              queuedExecutionID == execution.id else {
            return nil
        }
        queuedExecutionID = nil
        return execution.candidateIDs
    }

    func isCurrent(
        _ execution: ScanCleanConfirmationExecution,
        currentContext: ScanCleanConfirmationContext?
    ) -> Bool {
        execution.generation == generation
            && execution.context == currentContext
            && queuedExecutionID == execution.id
    }

    func beginIfCurrent(
        _ execution: ScanCleanConfirmationExecution,
        currentContext: ScanCleanConfirmationContext?,
        onAuthorized: ([String]) -> Void
    ) -> [String]? {
        guard let candidateIDs = claimIfCurrent(
            execution,
            currentContext: currentContext
        ) else {
            return nil
        }
        onAuthorized(candidateIDs)
        return candidateIDs
    }

    func invalidate() {
        generation &+= 1
        pending = nil
        pendingContext = nil
        queuedExecutionID = nil
    }
}

enum SystemJunkConfirmationSelection {
    static func items(
        from review: FfiSystemJunkReview,
        selectedCandidateIDs: Set<String>,
        trashIDs: Set<String> = []
    ) -> [ScanCleanConfirmation.Item]? {
        guard review.cleanupAvailable,
              review.coverage.terminal != .cancelled,
              !selectedCandidateIDs.isEmpty else {
            return nil
        }

        let reviewIDs = review.items.map(\.candidateId)
        guard reviewIDs.allSatisfy({ !$0.isEmpty }),
              Set(reviewIDs).count == reviewIDs.count,
              selectedCandidateIDs.isSubset(of: Set(reviewIDs)) else {
            return nil
        }

        let selectedItems = review.items.compactMap { item -> ScanCleanConfirmation.Item? in
            guard selectedCandidateIDs.contains(item.candidateId) else { return nil }
            return ScanCleanConfirmation.Item(
                id: item.candidateId,
                name: item.displayName,
                location: LibraryFolderName.display(item.relativeLocation.isEmpty ? item.locationLabel : item.relativeLocation),
                bytes: item.size,
                trash: trashIDs.contains(item.candidateId),
                group: item.category.systemJunkLabel
            )
        }

        guard selectedItems.count == selectedCandidateIDs.count else { return nil }
        return selectedItems
    }
}

/// The Library's own folders a location starts with, in the user's language ("Logs" → "로그"); the
/// rest of the location is the folders' real names.
enum LibraryFolderName {
    static func display(_ location: String) -> String {
        var parts = location.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
        guard let first = parts.first, let name = names[first] else { return location }
        parts[0] = name
        return parts.joined(separator: "/")
    }

    private static var names: [String: String] {
        ["Logs": String(localized: "library.folder.logs"), "Caches": String(localized: "library.folder.caches")]
    }
}

/// The destructive action of every cleanup confirmation. It has no Return shortcut, so only
/// an explicit click or accessibility activation runs it; Cancel owns Escape.
struct ConfirmDestructiveButton<Label: View>: View {
    let identifier: String
    var isDisabled = false
    let action: () -> Void
    @ViewBuilder let label: () -> Label

    var body: some View {
        Button(role: .destructive, action: action, label: label)
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .fixedSize()
            .tint(Theme.dangerFill)
            .disabled(isDisabled)
            .accessibilityIdentifier(identifier)
    }
}

/// The one confirmation before a cleanup. Its words match how each item goes: deleted at once
/// (cannot be undone) or moved to the Trash (space comes back only when the Trash is emptied).
/// Cancel owns Escape; the destructive button needs an explicit click, never Return.
struct SystemJunkConfirmationSheet: View {
    let confirmation: ScanCleanConfirmation
    let onCancel: () -> Void
    let onConfirm: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            itemList
            Divider()
            footer
        }
        .frame(width: 620)
        .background(Theme.surfacePrimary)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("systemJunk.confirm.sheet")
        .onDisappear(perform: onCancel)
    }

    private var header: some View {
        HStack(alignment: .top, spacing: Theme.Spacing.md) {
            Image(systemName: confirmation.movesToTrash ? "trash" : "xmark.bin")
                .font(.system(size: 24, weight: .semibold))
                .foregroundStyle(Theme.cleanup)
                .frame(width: 42, height: 42)
                .background(Circle().fill(Theme.cleanup.opacity(0.12)))
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                Text(title)
                    .font(Theme.Font.sectionHeader)
                    .accessibilityIdentifier("systemJunk.confirm.title")
                Text(summary)
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Spacer(minLength: Theme.Spacing.sm)
        }
        .padding(Theme.Spacing.xl)
    }

    private var title: String {
        switch (confirmation.deletesAtOnce, confirmation.movesToTrash) {
        case (true, false): String(localized: "cleanupConfirm.title.delete")
        case (false, true): String(localized: "cleanupConfirm.title.trash")
        default: String(localized: "cleanupConfirm.title.mixed")
        }
    }

    private var itemList: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                // With both ways in one cleanup, each item sits under how it goes.
                if confirmation.deletesAtOnce && confirmation.movesToTrash {
                    section(String(localized: "cleanupConfirm.section.delete"),
                            items: confirmation.items.filter { !$0.trash }, identifier: "delete")
                    section(String(localized: "cleanupConfirm.section.trash"),
                            items: confirmation.items.filter(\.trash), identifier: "trash")
                } else {
                    grouped(confirmation.items)
                }
            }
            .padding(Theme.Spacing.xl)
        }
        .frame(maxHeight: 320)
    }

    private func section(_ title: String, items: [ScanCleanConfirmation.Item], identifier: String) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            HStack {
                Text(title).font(Theme.Font.body.weight(.semibold))
                Spacer()
                Text(items.reduce(UInt64(0)) { $0 &+ $1.bytes }.formattedBytes)
                    .font(Theme.Font.caption.weight(.semibold))
                    .foregroundStyle(Theme.textSecondary)
                    .monospacedDigit()
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("systemJunk.confirm.section.\(identifier)")
            grouped(items)
        }
    }

    /// Rows under their category, the largest category first and the largest row first in it;
    /// rows without a category form one untitled group in their own order.
    static func groups(_ items: [ScanCleanConfirmation.Item])
        -> [(title: String?, bytes: UInt64, items: [ScanCleanConfirmation.Item])] {
        func total(_ items: [ScanCleanConfirmation.Item]) -> UInt64 { items.reduce(0) { $0 &+ $1.bytes } }
        guard items.contains(where: { $0.group != nil }) else { return [(nil, total(items), items)] }
        return Dictionary(grouping: items, by: \.group)
            .map { (title: $0.key, bytes: total($0.value),
                    items: $0.value.sorted { $0.bytes != $1.bytes ? $0.bytes > $1.bytes : $0.name < $1.name }) }
            .sorted { $0.bytes != $1.bytes ? $0.bytes > $1.bytes : ($0.title ?? "") < ($1.title ?? "") }
    }

    private func grouped(_ items: [ScanCleanConfirmation.Item]) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            ForEach(Array(Self.groups(items).enumerated()), id: \.offset) { _, group in
                VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                    if let title = group.title {
                        HStack {
                            Text(title)
                            Spacer()
                            Text(group.bytes.formattedBytes).monospacedDigit()
                        }
                        .font(Theme.Font.caption.weight(.semibold))
                        .foregroundStyle(Theme.textSecondary)
                        .accessibilityElement(children: .combine)
                        .accessibilityAddTraits(.isHeader)
                    }
                    rows(group.items)
                }
            }
        }
    }

    private func rows(_ items: [ScanCleanConfirmation.Item]) -> some View {
        LazyVStack(spacing: 0) {
            ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                itemRow(item)
                if index < items.count - 1 {
                    Divider()
                }
            }
        }
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                .fill(Theme.surfaceSecondary)
        )
    }

    private func itemRow(_ item: ScanCleanConfirmation.Item) -> some View {
        HStack(alignment: .top, spacing: Theme.Spacing.md) {
            Image(systemName: "folder")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Theme.warning)
                .frame(width: 22, height: 22)

            VStack(alignment: .leading, spacing: 3) {
                Text(item.name)
                    .font(Theme.Font.body.weight(.semibold))
                    .fixedSize(horizontal: false, vertical: true)
                Text(item.location)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .help(item.location)
            .layoutPriority(1)

            Spacer(minLength: Theme.Spacing.sm)

            Text(item.bytes.formattedBytes)
                .font(Theme.Font.caption.weight(.semibold))
                .foregroundStyle(Theme.textSecondary)
                .monospacedDigit()
                .frame(minWidth: 72, alignment: .trailing)
        }
        .padding(.horizontal, Theme.Spacing.md)
        .padding(.vertical, Theme.Spacing.sm)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: "\(item.name), \(item.location)"))
        .accessibilityValue(Text(verbatim: item.bytes.formattedBytes))
        .accessibilityIdentifier("systemJunk.confirm.item.\(item.id)")
    }

    private var footer: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                ForEach(confirmation.notes, id: \.self) { note in
                    Text(note)
                        .font(Theme.Font.caption.weight(.semibold))
                        .accessibilityIdentifier("systemJunk.confirm.note.extra")
                }
                if confirmation.deletesAtOnce {
                    Text(String(localized: "cleanupConfirm.note.delete"))
                        .font(Theme.Font.caption.weight(.semibold))
                        .accessibilityIdentifier("systemJunk.confirm.note.delete")
                }
                if confirmation.movesToTrash {
                    Text(String(localized: "systemJunk.confirm.sheet.trashNote"))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                        .accessibilityIdentifier("systemJunk.confirm.note.trash")
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: Theme.Spacing.md) {
                if confirmation.logicalBytes != nil {
                    Text(confirmation.freedLine)
                        .font(Theme.Font.body.weight(.semibold))
                        .monospacedDigit()
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("systemJunk.confirm.freed")
                }
                Spacer(minLength: 0)

                Button(String(localized: "common.cancel"), role: .cancel, action: onCancel)
                    .buttonStyle(.bordered)
                    .controlSize(.large)
                    .fixedSize()
                    .keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("systemJunk.confirm.cancel")

                ConfirmDestructiveButton(identifier: "systemJunk.confirm.execute",
                                         isDisabled: confirmation.logicalBytes == nil, action: onConfirm) {
                    Text(executeTitle)
                }
            }
        }
        .padding(Theme.Spacing.xl)
    }

    private var executeTitle: String {
        switch (confirmation.deletesAtOnce, confirmation.movesToTrash) {
        case (true, false): String(localized: "cleanupConfirm.execute.delete")
        case (false, true): String(localized: "systemJunk.confirm.sheet.execute")
        default: String(localized: "cleanupConfirm.execute.mixed")
        }
    }

    private var summary: String {
        guard let logicalBytes = confirmation.logicalBytes else {
            return String(
                format: String(localized: "systemJunk.confirm.sheet.summary.unavailable"),
                UInt64(confirmation.count)
            )
        }
        return String(
            format: String(localized: "systemJunk.confirm.sheet.summary"),
            UInt64(confirmation.count),
            logicalBytes.formattedBytes
        )
    }
}
