import SwiftUI

/// Reusable scanning / cleaning / loading state.
///
/// Standardises the `ProgressRing + narrative + optional Cancel` cluster
/// duplicated across SpeedView, MaintenanceView, PrivacyView, TrashBinsView,
/// and ScanCleanFlowView.
///
/// ```swift
/// LoadingStateView(
///     message: progressMessage ?? "Scanning browsers...",
///     progress: progress,        // nil = indeterminate
///     color: Theme.protection
/// ) {
///     activeScanTask?.cancel()
///     flowState = .idle
/// }
/// ```
///
/// Pass `onCancel: nil` for views where cancellation is unsupported (e.g.,
/// PrivacyView's per-browser cleanup phase).
struct LoadingStateView: View {

    /// Narrative shown below the ring (e.g. "Scanning browsers...").
    let message: String

    /// Optional 0.0–1.0 progress fraction. `nil` renders an indeterminate ring.
    var progress: Double? = nil

    /// Ring tint (default: ``Theme/emerald``).
    var color: Color = Theme.emerald

    /// Ring diameter (default 80pt — matches existing screens).
    var size: CGFloat = 80

    /// When non-nil, a Cancel button is rendered below the message.
    var onCancel: (() -> Void)? = nil

    var body: some View {
        // The scanning state of every tool: the ring in the StateCard's visual place.
        StateCard(
            title: message,
            secondary: onCancel.map {
                StateCardAction(title: String(localized: "Cancel"), identifier: "loading.cancel", action: $0)
            }
        ) {
            ScanHero(color: color, size: max(size + 68, 148)) {
                ProgressRing(progress: progress, lineWidth: 8, size: size, color: Theme.accent)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(accessibilityValue)
    }

    private var accessibilityValue: String {
        if let progress {
            return String(format: String(localized: "loading.a11y"), message, Int(progress * 100))
        }
        return message
    }
}

// MARK: - Previews

#Preview("Indeterminate + cancel") {
    LoadingStateView(
        message: "Scanning browsers...",
        color: Theme.protection
    ) {
        print("cancel")
    }
    .frame(width: 480, height: 280)
    .padding()
}

#Preview("Determinate, no cancel") {
    LoadingStateView(
        message: "Cleaning Chrome cache...",
        progress: 0.42,
        color: Theme.cleanup
    )
    .frame(width: 480, height: 240)
    .padding()
}
