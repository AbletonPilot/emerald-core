import SwiftUI
import EmeraldRustFFI

/// Immutable, path-free selection shown before any Storage mutation.
struct StorageReviewPresentation: Identifiable, Equatable {
    let id = UUID()
    let grantLabel: String
    let items: [FfiDiskUsageEntry]
    let totalBytes: UInt64
}

struct StorageCleanupItemPresentation: Identifiable, Equatable {
    let candidateID: String
    let safeLabel: String
    let bytes: UInt64
    let terminal: FfiStorageCleanupItemTerminal
    let receiptUnverified: Bool

    var isConfirmedMoved: Bool { terminal == .movedToTrash && !receiptUnverified }

    var id: String { candidateID }
}

/// Exact typed cleanup truth projected against the frozen review.
struct StorageCleanupPresentation: Equatable {
    let terminal: FfiStorageCleanupTerminal
    let items: [StorageCleanupItemPresentation]
    let movedCount: UInt64
    let movedBytes: UInt64
    let movedBytesVerified: Bool
    let isCompleteSuccess: Bool

    var requiresFreshReview: Bool { !isCompleteSuccess }
    var hasUnverifiedReceipts: Bool {
        items.contains(where: \.receiptUnverified) || !movedBytesVerified
            || (terminal == .completed && !isCompleteSuccess)
    }

    init(review: StorageReviewPresentation, result: FfiStorageCleanupResult) {
        terminal = result.terminal

        var returnedByID: [String: FfiStorageCleanupItemResult] = [:]
        let reviewedIDs = Set(review.items.map(\.nodeId))
        var duplicateIDs: Set<String> = []
        var hasUnknownResultID = false
        for item in result.items {
            guard reviewedIDs.contains(item.candidateId) else {
                hasUnknownResultID = true
                continue
            }
            guard returnedByID[item.candidateId] == nil else {
                duplicateIDs.insert(item.candidateId)
                continue
            }
            returnedByID[item.candidateId] = item
        }

        items = review.items.map { reviewed in
            let returned = returnedByID[reviewed.nodeId]
            let receiptUnverified = duplicateIDs.contains(reviewed.nodeId)
                || (returned == nil && result.terminal != .rejected)
                || (returned?.terminal == .movedToTrash
                    && (result.terminal == .rejected || returned?.bytes != reviewed.storageContentSize))
            let reportedTerminal = result.terminal == .rejected
                ? FfiStorageCleanupItemTerminal.notAttempted
                : returned?.terminal ?? .notAttempted
            return StorageCleanupItemPresentation(
                candidateID: reviewed.nodeId,
                safeLabel: reviewed.displayName,
                bytes: reportedTerminal == .movedToTrash && !receiptUnverified ? (returned?.bytes ?? 0) : 0,
                terminal: reportedTerminal,
                receiptUnverified: receiptUnverified
            )
        }

        let confirmedItems = items.filter(\.isConfirmedMoved)
        movedCount = UInt64(confirmedItems.count)
        var confirmedBytes: UInt64 = 0
        var confirmedBytesOverflowed = false
        for item in confirmedItems {
            let (sum, overflow) = confirmedBytes.addingReportingOverflow(item.bytes)
            confirmedBytes = sum
            confirmedBytesOverflowed = confirmedBytesOverflowed || overflow
        }
        movedBytes = confirmedBytesOverflowed ? 0 : confirmedBytes
        movedBytesVerified = !confirmedBytesOverflowed

        let everyReviewedItemMoved = !review.items.isEmpty
            && items.count == review.items.count
            && items.allSatisfy(\.isConfirmedMoved)
        let hasExactResultIDs = reviewedIDs.count == review.items.count
            && result.items.count == review.items.count
            && Set(returnedByID.keys) == reviewedIDs
            && duplicateIDs.isEmpty
            && !hasUnknownResultID
        var reportedItemBytes: UInt64 = 0
        var reportedItemBytesOverflowed = false
        var frozenItemBytes: UInt64 = 0
        var frozenItemBytesOverflowed = false
        for reviewed in review.items {
            let (frozenSum, frozenOverflow) = frozenItemBytes.addingReportingOverflow(reviewed.storageContentSize)
            frozenItemBytes = frozenSum
            frozenItemBytesOverflowed = frozenItemBytesOverflowed || frozenOverflow

            guard let returned = returnedByID[reviewed.nodeId],
                  returned.terminal == .movedToTrash else { continue }
            let (reportedSum, reportedOverflow) = reportedItemBytes.addingReportingOverflow(returned.bytes)
            reportedItemBytes = reportedSum
            reportedItemBytesOverflowed = reportedItemBytesOverflowed || reportedOverflow
        }
        let hasExactByteTruth = !reportedItemBytesOverflowed
            && !frozenItemBytesOverflowed
            && review.items.allSatisfy { reviewed in
                returnedByID[reviewed.nodeId]?.bytes == reviewed.storageContentSize
            }
            && result.bytesMoved == reportedItemBytes
            && result.bytesMoved == frozenItemBytes
            && result.bytesMoved == review.totalBytes
        isCompleteSuccess = result.terminal == .completed
            && everyReviewedItemMoved
            && hasExactResultIDs
            && movedCount == UInt64(reviewedIDs.count)
            && result.filesMoved == movedCount
            && hasExactByteTruth
    }
}

struct StorageItemActionFeedback: Equatable {
    let safeLabel: String
    let terminal: FfiStorageItemActionTerminal
    let reason: FfiStorageItemActionReason

    var succeeded: Bool { terminal == .dispatched }
}

struct StorageExclusionConfirmation: Equatable {
    let safeLabel: String
}

struct StorageExclusionFeedback: Equatable {
    enum Operation: Equatable {
        case exclude
        case revoke
        case list
    }

    let operation: Operation
    let safeLabel: String
    let succeeded: Bool
}

struct StorageReviewSheet: View {
    let review: StorageReviewPresentation
    let isExecuting: Bool
    let onCancel: () -> Void
    let onConfirmTrash: () -> Void
    @FocusState private var cancelFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: Theme.Spacing.md) {
                RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                    .fill(Theme.files.opacity(0.14))
                    .frame(width: 48, height: 48)
                    .overlay {
                        Image(systemName: "trash")
                            .font(.system(size: 21, weight: .semibold))
                            .foregroundStyle(Theme.files)
                    }

                VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                    Text(String(localized: "storage.review.title", defaultValue: "Review selected items"))
                        .font(.title2.bold())
                    Label(review.grantLabel, systemImage: "folder.fill")
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                }

                Spacer()
            }
            .padding(Theme.Spacing.xl)

            HStack(alignment: .center, spacing: Theme.Spacing.xl) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(String(localized: "storage.logicalSize"))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                    Text(review.totalBytes.formattedBytes)
                        .font(.system(size: 38, weight: .semibold, design: .rounded))
                        .monospacedDigit()
                        .foregroundStyle(Theme.textPrimary)
                        .accessibilityIdentifier("storage.review.metric")
                    Text(reviewSummary)
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                }

                Spacer(minLength: Theme.Spacing.lg)

                Label(
                    String(
                        localized: "storage.review.recovery",
                        defaultValue: "Items move to the Trash, where you can put them back."
                    ),
                    systemImage: "arrow.uturn.backward.circle.fill"
                )
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.files)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: 230, alignment: .leading)
            }
            .padding(.horizontal, Theme.Spacing.xl)
            .padding(.vertical, Theme.Spacing.md)
            .background(Theme.surfaceSecondary)

            Text(String(localized: "review.trashNote"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, Theme.Spacing.xl)
                .padding(.vertical, Theme.Spacing.sm)

            Divider()

            ScrollView {
                LazyVStack(spacing: Theme.Spacing.sm) {
                    ForEach(review.items, id: \.nodeId) { item in
                        HStack(spacing: Theme.Spacing.md) {
                            RoundedRectangle(cornerRadius: Theme.Radius.sm, style: .continuous)
                                .fill(Theme.files.opacity(0.12))
                                .frame(width: 36, height: 36)
                                .overlay {
                                    Image(systemName: item.category.storageIcon)
                                        .foregroundStyle(Theme.files)
                                }
                                .accessibilityHidden(true)

                            VStack(alignment: .leading, spacing: 2) {
                                Text(item.displayName)
                                    .font(Theme.Font.body.weight(.semibold))
                                    .lineLimit(2)
                                Text(item.category.storageTitle)
                                    .font(Theme.Font.caption)
                                    .foregroundStyle(Theme.textSecondary)
                                Text(item.locationLabel)
                                    .font(Theme.Font.caption)
                                    .foregroundStyle(Theme.textSecondary)
                            }
                            Spacer()
                            Text(item.storageContentSize.formattedBytes)
                                .font(Theme.Font.body.weight(.semibold))
                                .monospacedDigit()
                        }
                        .padding(.horizontal, Theme.Spacing.md)
                        .padding(.vertical, Theme.Spacing.sm)
                        .background(
                            RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                                .fill(Theme.surfaceSecondary)
                        )
                    }
                }
                .padding(Theme.Spacing.md)
            }
            .frame(maxHeight: 145)

            Divider()
            HStack {
                Text(reviewSummary)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                Spacer()
                Button(String(localized: "Cancel"), action: onCancel)
                    .disabled(isExecuting)
                    .keyboardShortcut(.cancelAction)
                    .focused($cancelFocused)
                    .accessibilityIdentifier("storage.review.cancel")
                Button(
                    String(localized: "storage.moveToTrash", defaultValue: "Move to Trash"),
                    action: onConfirmTrash
                )
                .buttonStyle(.borderedProminent)
                .tint(Theme.dangerFill)
                .disabled(isExecuting)
                .accessibilityIdentifier("storage.review.confirmTrash")
            }
            .padding(.horizontal, Theme.Spacing.xl)
            .padding(.vertical, Theme.Spacing.lg)
            .background(.bar)
            .overlay(alignment: .topLeading) {
                semanticMarker(
                    identifier: "storage.review.actionBar",
                    label: String(localized: "storage.review.title", defaultValue: "Review selected items")
                )
            }
        }
        .frame(width: 600, height: 460)
        .onAppear { cancelFocused = true }
        .overlay(alignment: .topLeading) {
            semanticMarker(
                identifier: "storage.review.sheet",
                label: String(localized: "storage.review.title", defaultValue: "Review selected items")
            )
        }
    }

    private var reviewSummary: String {
        if review.items.count == 1 {
            return String(
                format: String(
                    localized: "storage.review.summary.singular",
                    defaultValue: "1 item · %@"
                ),
                review.totalBytes.formattedBytes
            )
        }
        return String(
            format: String(localized: "storage.review.summary", defaultValue: "%lld items · %@"),
            review.items.count,
            review.totalBytes.formattedBytes
        )
    }

    private func semanticMarker(identifier: String, label: String) -> some View {
        Text(verbatim: label)
            .font(.caption2)
            .accessibilityIdentifier(identifier)
            .accessibilityLabel(label)
            .frame(width: 1, height: 1)
            .allowsHitTesting(false)
    }
}

struct StorageCleanupResultSheet: View {
    let result: StorageCleanupPresentation
    let onDismiss: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            VStack(spacing: Theme.Spacing.sm) {
                Image(systemName: result.isCompleteSuccess
                      ? "checkmark.circle.fill"
                      : "exclamationmark.triangle.fill")
                    .font(.system(size: 44, weight: .semibold))
                    .foregroundStyle(result.isCompleteSuccess ? Theme.success : Theme.warning)

                Text(resultTitle)
                    .font(.title2.bold())

                Text(movedSizeLabel)
                    .font(.system(size: 38, weight: .semibold, design: .rounded))
                    .monospacedDigit()
                    .foregroundStyle(Theme.textPrimary)
                    .accessibilityIdentifier("storage.cleanup.metric")

                Text(cleanupSummary)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)

                Label(
                    String(
                        localized: "storage.cleanup.recovery",
                        defaultValue: "You can restore these items from Trash."
                    ),
                    systemImage: "arrow.uturn.backward.circle"
                )
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.files)
            }
            .padding(.horizontal, Theme.Spacing.xl)
            .padding(.top, Theme.Spacing.xl)
            .padding(.bottom, Theme.Spacing.lg)

            ScrollView {
                LazyVStack(spacing: Theme.Spacing.sm) {
                    ForEach(result.items) { item in
                        HStack(spacing: Theme.Spacing.md) {
                            Image(systemName: item.isConfirmedMoved
                                  ? "checkmark.circle.fill"
                                  : "exclamationmark.circle.fill")
                                .foregroundStyle(item.isConfirmedMoved ? Theme.success : Theme.warning)

                            Text(item.safeLabel)
                                .font(Theme.Font.body.weight(.semibold))
                                .lineLimit(1)
                            Spacer()
                            Text(item.receiptUnverified
                                 ? String(localized: "storage.cleanup.item.unverified", defaultValue: "Outcome unknown")
                                 : Self.statusTitle(item.terminal))
                                .font(Theme.Font.caption)
                                .foregroundStyle(item.isConfirmedMoved ? Theme.success : Theme.warning)
                        }
                        .padding(.horizontal, Theme.Spacing.md)
                        .padding(.vertical, Theme.Spacing.sm)
                        .background(
                            RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                                .fill(Theme.surfaceSecondary)
                        )
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("storage.cleanup.item")
                        .accessibilityValue(item.receiptUnverified ? "unverified" : Self.itemTerminalToken(item.terminal))
                    }
                }
                .padding(.horizontal, Theme.Spacing.xl)
            }
            .frame(maxHeight: 100)

            Divider()

            HStack {
                Text(resultTitle)
                    .font(Theme.Font.caption)
                    .foregroundStyle(result.isCompleteSuccess ? Theme.success : Theme.warning)
                Spacer()
                Button(String(localized: "common.done", defaultValue: "Done"), action: onDismiss)
                    .buttonStyle(.borderedProminent)
                    .tint(Theme.accent)
            }
            .padding(.horizontal, Theme.Spacing.xl)
            .padding(.vertical, Theme.Spacing.lg)
            .background(.bar)
            .overlay(alignment: .topLeading) {
                semanticMarker(
                    identifier: "storage.cleanup.actionBar",
                    label: resultTitle
                )
            }
        }
        .frame(width: 540, height: 390)
        .overlay(alignment: .topLeading) {
            semanticMarker(
                identifier: "storage.cleanup.result",
                label: resultTitle,
                value: resultAccessibilityValue
            )
        }
    }

    private var resultTitle: String {
        if result.hasUnverifiedReceipts {
            return String(localized: "storage.cleanup.unverified", defaultValue: "Some results could not be verified")
        }
        return result.isCompleteSuccess
            ? String(localized: "storage.cleanup.completed", defaultValue: "Moved to Trash")
            : String(localized: "storage.cleanup.incomplete", defaultValue: "Some items were not moved")
    }

    private var movedSizeLabel: String {
        result.movedBytesVerified ? result.movedBytes.formattedBytes
            : String(localized: "storage.cleanup.sizeUnavailable", defaultValue: "Size unavailable")
    }

    private var cleanupSummary: String {
        if result.movedCount == 1 {
            return String(
                format: String(
                    localized: "storage.cleanup.summary.singular",
                    defaultValue: "1 item · %@"
                ),
                movedSizeLabel
            )
        }
        return String(
            format: String(localized: "storage.cleanup.summary", defaultValue: "%llu items · %@"),
            result.movedCount,
            movedSizeLabel
        )
    }

    private func semanticMarker(identifier: String, label: String, value: String? = nil) -> some View {
        Text(verbatim: value ?? label)
            .font(.caption2)
            .accessibilityIdentifier(identifier)
            .accessibilityLabel(label)
            .accessibilityValue(Text(verbatim: value ?? ""))
            .frame(width: 1, height: 1)
            .allowsHitTesting(false)
    }

    private var resultAccessibilityValue: String {
        "terminal=\(Self.terminalToken(result.terminal));moved=\(result.movedCount);bytes=\(result.movedBytes)"
    }

    private static func terminalToken(_ terminal: FfiStorageCleanupTerminal) -> String {
        switch terminal {
        case .completed: "completed"
        case .partial: "partial"
        case .rejected: "rejected"
        }
    }

    private static func itemTerminalToken(_ terminal: FfiStorageCleanupItemTerminal) -> String {
        switch terminal {
        case .movedToTrash: "movedToTrash"
        case .failed: "failed"
        case .identityChanged: "identityChanged"
        case .notAttempted: "notAttempted"
        }
    }

    private static func statusTitle(_ terminal: FfiStorageCleanupItemTerminal) -> String {
        switch terminal {
        case .movedToTrash:
            return String(localized: "storage.cleanup.item.moved", defaultValue: "Moved to Trash")
        case .failed:
            return String(localized: "storage.cleanup.item.failed", defaultValue: "Not moved")
        case .identityChanged:
            return String(localized: "storage.cleanup.item.changed", defaultValue: "Item changed")
        case .notAttempted:
            return String(localized: "storage.cleanup.item.notAttempted", defaultValue: "Not attempted")
        }
    }
}

struct StorageExclusionsSheet: View {
    let exclusions: [FfiStorageExclusion]
    let onRevoke: (String) -> Void
    let onDismiss: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
            Text(String(localized: "storage.exclusions.title", defaultValue: "Excluded items"))
                .font(.title2.bold())

            if exclusions.isEmpty {
                ContentUnavailableView(
                    String(localized: "storage.exclusions.empty", defaultValue: "No excluded items"),
                    systemImage: "minus.circle"
                )
            } else {
                List(exclusions, id: \.exclusionId) { exclusion in
                    HStack {
                        Text(exclusion.safeLabel)
                        Spacer()
                        Button(String(localized: "storage.exclusions.revoke", defaultValue: "Include again")) {
                            onRevoke(exclusion.exclusionId)
                        }
                    }
                }
            }

            HStack {
                Spacer()
                Button(String(localized: "common.done", defaultValue: "Done"), action: onDismiss)
            }
        }
        .padding(Theme.Spacing.xl)
        .frame(minWidth: 500, minHeight: 360)
    }
}
