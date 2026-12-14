import SwiftUI
import EmeraldRustFFI

struct QuarantineReviewSection: View {
    struct Feedback: Equatable {
        enum Tone: Equatable { case success, warning }
        let message: String
        let tone: Tone
        let offersRefresh: Bool
    }

    let items: [FfiQuarantineItem]
    var displays: [String: FfiProtectionItemDisplay] = [:]
    let result: FfiQuarantineReviewResult?
    let requestedItemID: String?
    let requestedAction: FfiQuarantineReviewAction?
    let inventoryError: String?
    let isPending: Bool
    let pendingItemID: String?
    let onRestore: (String, FfiQuarantineReviewAction) -> Void
    let onRefresh: () -> Void

    var body: some View {
        if shouldRender {
            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                Text(String(localized: "malware.quarantine.title"))
                    .font(Theme.Font.sectionHeader)

                if isPending {
                    HStack(spacing: Theme.Spacing.sm) {
                        ProgressView().controlSize(.small)
                        Text(Self.pendingMessage(itemID: pendingItemID))
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("malware.quarantine.feedback")
                } else if let inventoryError {
                    feedbackRow(
                        Feedback(
                            message: String(localized: "malware.quarantine.inventoryError"),
                            tone: .warning,
                            offersRefresh: true
                        ),
                        accessibilityValue: inventoryError
                    )
                } else if let feedback = Self.feedback(
                    for: result,
                    requestedItemID: requestedItemID,
                    requestedAction: requestedAction
                ) {
                    feedbackRow(feedback)
                }

                ForEach(items, id: \.itemId) { item in
                    itemRow(item)
                }
            }
            .padding(Theme.Spacing.md)
            .glassCard(glow: Theme.protection)
        }
    }

    private var shouldRender: Bool {
        !items.isEmpty || result != nil || inventoryError != nil || isPending
    }

    @ViewBuilder
    private func feedbackRow(_ feedback: Feedback, accessibilityValue: String? = nil) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Label(
                feedback.message,
                systemImage: feedback.tone == .success
                    ? "checkmark.circle.fill"
                    : "exclamationmark.triangle.fill"
            )
            .font(Theme.Font.body)
            .foregroundStyle(feedback.tone == .success ? Theme.success : Theme.warning)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityIdentifier("malware.quarantine.feedback")
            .accessibilityValue(accessibilityValue ?? feedback.message)

            if feedback.offersRefresh {
                Button(String(localized: "malware.quarantine.refresh"), action: onRefresh)
                    .disabled(isPending)
                    .accessibilityIdentifier("malware.quarantine.refresh")
            }
        }
    }

    private func itemRow(_ item: FfiQuarantineItem) -> some View {
        HStack(alignment: .top, spacing: Theme.Spacing.sm) {
            VStack(alignment: .leading, spacing: 2) {
                Text(displayName(for: item))
                    .font(Theme.Font.body)
                    .fixedSize(horizontal: false, vertical: true)
                if let parent = display(for: item)?.originalParentPath, !parent.isEmpty {
                    Text(parent)
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .help(parent)
                        .accessibilityLabel(parent)
                } else {
                    Text(String(localized: "protection.fileDetails.unavailable"))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                }
                Text("\(item.threatFamily) · \(item.quarantinedAt)")
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: Theme.Spacing.xs) {
                if item.availableActions.contains(.restore) {
                    Button(String(localized: "malware.quarantine.restore")) {
                        onRestore(item.itemId, .restore)
                    }
                    .accessibilityIdentifier("malware.quarantine.restore")
                }
                if item.availableActions.contains(.restoreAndIgnore) {
                    Button(String(localized: "malware.quarantine.restoreAndIgnore")) {
                        onRestore(item.itemId, .restoreAndIgnore)
                    }
                    .accessibilityIdentifier("malware.quarantine.restoreAndIgnore")
                }
            }
            .fixedSize(horizontal: true, vertical: false)
            .disabled(isPending || pendingItemID != nil)
        }
        .padding(Theme.Spacing.sm)
    }

    private func display(for item: FfiQuarantineItem) -> FfiProtectionItemDisplay? {
        guard let display = displays[item.itemId], display.itemId == item.itemId else { return nil }
        return display
    }

    private func displayName(for item: FfiQuarantineItem) -> String {
        guard let fileName = display(for: item)?.fileName, !fileName.isEmpty else {
            return EngineItemLabel.localized(item.safeLabel)
        }
        return fileName
    }

    static func feedback(
        for result: FfiQuarantineReviewResult?,
        requestedItemID: String?,
        requestedAction: FfiQuarantineReviewAction?
    ) -> Feedback? {
        guard let result else { return nil }
        guard result.itemId == requestedItemID, result.action == requestedAction else {
            return conservativeFeedback
        }

        if result.terminal == .completed, result.success, result.reason == nil {
            let key = result.action == .restoreAndIgnore
                ? "malware.quarantine.completed.restoreAndIgnore"
                : "malware.quarantine.completed.restore"
            return Feedback(message: String(localized: String.LocalizationValue(key)), tone: .success, offersRefresh: false)
        }

        if result.terminal == .partial, !result.success {
            switch result.reason {
            case .ignoreUnsupported where result.action == .restoreAndIgnore:
                return warning("malware.quarantine.partial.ignoreUnsupported")
            case .ignoreStateUnavailable where result.action == .restoreAndIgnore:
                return warning("malware.quarantine.partial.ignoreStateUnavailable")
            case .metadataRetained:
                return warning("malware.quarantine.partial.metadataRetained")
            default:
                return conservativeFeedback
            }
        }

        if result.terminal == .rejected, !result.success {
            let key: String
            switch result.reason {
            case .itemUnavailable: key = "malware.quarantine.rejected.unavailable"
            case .identityChanged: key = "malware.quarantine.rejected.identity"
            case .destinationOccupied: key = "malware.quarantine.rejected.destination"
            default: key = "malware.quarantine.rejected.generic"
            }
            return warning(key)
        }

        return conservativeFeedback
    }

    static func pendingMessage(itemID: String?) -> String {
        String(localized: itemID == nil
            ? "malware.quarantine.refreshing"
            : "malware.quarantine.restoring")
    }

    private static var conservativeFeedback: Feedback {
        warning("malware.quarantine.outcomeUnknown")
    }

    private static func warning(_ key: String) -> Feedback {
        Feedback(
            message: String(localized: String.LocalizationValue(key)),
            tone: .warning,
            offersRefresh: true
        )
    }
}
