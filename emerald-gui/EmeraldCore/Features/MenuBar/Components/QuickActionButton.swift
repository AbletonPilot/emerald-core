import SwiftUI

/// A compact quick-action button for the menu bar popover.
///
/// Used by the top quick-action row (Free Up RAM / Empty Trash).
/// Renders an SF Symbol over a label, swaps the symbol for a `ProgressView`
/// while `isLoading`, and disables interaction during loading so the user
/// can't double-fire a long-running action.
struct QuickActionButton: View {
    let icon: String
    let label: String
    let color: Color
    let isLoading: Bool
    let action: () -> Void

    @State private var isHovered = false

    var body: some View {
        Button(action: action) {
            VStack(spacing: 4) {
                if isLoading {
                    ProgressView()
                        .scaleEffect(0.7)
                        .frame(width: 20, height: 20)
                } else {
                    Image(systemName: icon)
                        .font(.system(size: 16))
                        .foregroundStyle(color)
                }
                Text(label)
                    .font(.system(size: 10))
                    .foregroundStyle(isHovered ? .primary : .secondary)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 8)
            .background(
                RoundedRectangle(cornerRadius: Theme.Radius.sm)
                    .fill(isHovered ? Theme.surfaceSecondary : Color.clear)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isLoading)
        .onHover { isHovered = $0 }
        .accessibilityLabel(label)
        .accessibilityHint(String(format: String(localized: "quickAction.a11yHint"), label.lowercased()))
    }
}
