import SwiftUI

/// Reusable "no results" / first-run empty state.
///
/// Replaces ad-hoc empty layouts (e.g. `PrivacyView.emptyResultsView`) with a
/// consistent visual pattern: large hierarchical glyph → headline → optional
/// supporting copy → optional secondary action.
///
/// ```swift
/// EmptyStateView(
///     icon: "checkmark.shield.fill",
///     title: "No Browser Data Found",
///     message: "No installed browsers with privacy-sensitive data were detected.",
///     iconColor: Theme.success,
///     actionTitle: "Scan Again",
///     actionIcon: "arrow.clockwise"
/// ) {
///     flowState = .idle
/// }
/// ```
struct EmptyStateView: View {

    /// SF Symbol shown above the title.
    let icon: String

    /// Headline text.
    let title: String

    /// Optional supporting copy displayed in secondary text style.
    var message: String? = nil

    /// Tint applied to the icon (default: ``Theme/success`` since most empty
    /// states are positive — "all clear" / "nothing to clean").
    var iconColor: Color = Theme.success

    /// Optional secondary button label. When `nil`, no action button renders.
    var actionTitle: String? = nil

    /// SF Symbol for the action button.
    var actionIcon: String = "arrow.clockwise"

    /// Action handler. Required when ``actionTitle`` is non-nil.
    var action: (() -> Void)? = nil

    var body: some View {
        StateCard(
            title: title,
            detail: message,
            secondary: actionTitle.flatMap { title in
                action.map { StateCardAction(title: title, icon: actionIcon, identifier: "empty.action", action: $0) }
            }
        ) {
            HeroEmblem(symbol: icon, tint: emblemTile)
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(accessibilitySummary)
    }

    /// The tile palette colour for the emblem: ink colours are too light behind a white glyph.
    private var emblemTile: Color {
        if iconColor == Theme.warning { return Theme.Tile.performance }
        if iconColor == Theme.danger { return Theme.Tile.protection }
        if iconColor == Theme.info || iconColor == Theme.cleanup { return Theme.Tile.cleanup }
        return Theme.Tile.emerald
    }

    private var accessibilitySummary: String {
        var parts = [title]
        if let message { parts.append(message) }
        return parts.joined(separator: ". ")
    }
}

// MARK: - Previews

#Preview("All clear") {
    EmptyStateView(
        icon: "checkmark.shield.fill",
        title: "No Browser Data Found",
        message: "No installed browsers with privacy-sensitive data were detected.",
        actionTitle: "Scan Again"
    ) {
        print("scan again")
    }
    .frame(width: 480, height: 360)
    .padding()
}

#Preview("Plain") {
    EmptyStateView(
        icon: "tray",
        title: "Nothing here yet",
        iconColor: Theme.textSecondary
    )
    .frame(width: 480, height: 280)
    .padding()
}
