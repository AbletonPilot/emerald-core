import SwiftUI

/// Standardized error display used by every flow-based view.
///
/// Replaces the duplicated `errorView` body that previously appeared in
/// SpeedView, MaintenanceView, PrivacyView, and
/// ScanCleanFlowView. Renders a warning glyph, the localized message, and
/// a "Try Again" secondary button when ``onRetry`` is non-nil.
///
/// ```swift
/// ErrorStateView(message: errorMessage) {
///     errorMessage = nil
///     flowState = .idle
/// }
/// ```
struct ErrorStateView: View {

    /// Error description shown below the icon. When `nil`, falls back to a
    /// generic message — callers should always pass the underlying
    /// `error.emeraldUserMessage` when available.
    let message: String?

    /// Custom icon (default: warning triangle).
    var icon: String = "exclamationmark.triangle.fill"

    /// Icon tint (default: ``Theme/danger``).
    var color: Color = Theme.danger

    /// Title for the retry button (default: localized "Try Again").
    var retryTitle: String = String(localized: "common.tryAgain")

    /// Retry action. When `nil`, the button is hidden — useful for terminal
    /// errors that the user must dismiss via navigation.
    var onRetry: (() -> Void)?

    var body: some View {
        StateCard(
            title: String(localized: "common.errorOccurred"),
            detail: message ?? String(localized: "common.unexpectedError"),
            primary: onRetry.map {
                StateCardAction(title: retryTitle, icon: "arrow.clockwise", identifier: "error.retry",
                                isDefault: false, action: $0)
            }
        ) {
            HeroEmblem(symbol: icon, tint: Theme.Tile.protection)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(String(format: String(localized: "errorState.a11y"), message ?? String(localized: "common.unexpectedError")))
    }

}

// MARK: - Previews

#Preview("With retry") {
    ErrorStateView(message: "Failed to scan browsers: timeout after 30s") {
        print("retry tapped")
    }
    .frame(width: 480, height: 280)
    .padding()
}

#Preview("No retry") {
    ErrorStateView(message: "Folder access is unavailable. Choose the folder again.")
        .frame(width: 480, height: 240)
        .padding()
}

#Preview("Nil message") {
    ErrorStateView(message: nil) {}
        .frame(width: 480, height: 240)
        .padding()
}
