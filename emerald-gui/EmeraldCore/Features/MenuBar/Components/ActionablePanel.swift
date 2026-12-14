import SwiftUI

/// An overview row with an inline action button and optional bar/subtitle.
///
/// Used for Storage ("Free Up"), Memory ("Free Up"), and Wi-Fi ("Test Speed")
/// — anywhere the menu bar needs a one-shot action attached to a metric. The
/// generic `BarContent` parameter mirrors `OverviewRow`'s slot so the same
/// `StorageBar` / `MemoryBar` visualizations can be reused.
struct ActionablePanel<BarContent: View>: View {
    let icon: String
    let iconColor: Color
    let title: String
    let value: String
    let valueColor: Color
    let subtitle: String?
    let actionLabel: String?
    let isActionLoading: Bool
    let onAction: () -> Void
    let barContent: BarContent?

    @State private var isHovered = false

    init(
        icon: String,
        iconColor: Color,
        title: String,
        value: String,
        valueColor: Color,
        subtitle: String? = nil,
        actionLabel: String?,
        isActionLoading: Bool,
        onAction: @escaping () -> Void,
        @ViewBuilder bar: () -> BarContent
    ) {
        self.icon = icon
        self.iconColor = iconColor
        self.title = title
        self.value = value
        self.valueColor = valueColor
        self.subtitle = subtitle
        self.actionLabel = actionLabel
        self.isActionLoading = isActionLoading
        self.onAction = onAction
        self.barContent = bar()
    }

    var body: some View {
        VStack(spacing: 4) {
            HStack(spacing: 10) {
                Image(systemName: icon)
                    .font(.body)
                    .foregroundStyle(iconColor)
                    .frame(width: 20)

                Text(title)
                    .font(.subheadline)

                Spacer()

                Text(value)
                    .font(.subheadline)
                    .foregroundStyle(valueColor)
                    .monospacedDigit()
                    .contentTransition(.numericText())
                    .motionAwareAnimation(.easeInOut(duration: 0.3), value: value)

                if let label = actionLabel {
                    PanelActionButton(
                        label: label,
                        isLoading: isActionLoading,
                        action: onAction
                    )
                }
            }

            if let sub = subtitle {
                Text(sub)
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 30)
            }

            if let bar = barContent {
                bar.padding(.leading, 30)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(isHovered ? Theme.surfaceSecondary.opacity(0.5) : Color.clear)
        .onHover { isHovered = $0 }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(title): \(value)")
    }
}

// Convenience init without bar content
extension ActionablePanel where BarContent == EmptyView {
    init(
        icon: String,
        iconColor: Color,
        title: String,
        value: String,
        valueColor: Color,
        subtitle: String? = nil,
        actionLabel: String?,
        isActionLoading: Bool,
        onAction: @escaping () -> Void
    ) {
        self.icon = icon
        self.iconColor = iconColor
        self.title = title
        self.value = value
        self.valueColor = valueColor
        self.subtitle = subtitle
        self.actionLabel = actionLabel
        self.isActionLoading = isActionLoading
        self.onAction = onAction
        self.barContent = nil
    }
}

/// Compact inline action button for menu bar panels.
///
/// Renders as a ghost-style capsule ("Free Up", "Test", etc.) — only used
/// from inside `ActionablePanel`, kept in this file so the two components
/// move together when either is touched.
struct PanelActionButton: View {
    let label: String
    let isLoading: Bool
    let action: () -> Void

    @State private var isHovered = false

    var body: some View {
        Button(action: action) {
            Group {
                if isLoading {
                    ProgressView()
                        .scaleEffect(0.5)
                        .frame(width: 12, height: 12)
                } else {
                    Text(label)
                        .font(.system(size: 10, weight: .medium))
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(
                Capsule()
                    .fill(isHovered ? Theme.emerald.opacity(0.15) : Color.clear)
                    .strokeBorder(Theme.emerald.opacity(0.4), lineWidth: 1)
            )
            .foregroundStyle(Theme.emerald)
        }
        .buttonStyle(.plain)
        .disabled(isLoading)
        .onHover { isHovered = $0 }
        .accessibilityLabel(isLoading ? String(format: String(localized: "panel.a11y.inProgress"), label) : label)
    }
}
