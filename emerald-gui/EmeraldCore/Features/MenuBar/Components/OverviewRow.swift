import SwiftUI

/// A single row in the Mac Overview section.
///
/// Read-only metric row: leading icon, title, trailing value, plus an
/// optional descriptive subtitle and an optional bar chart slot. The
/// generic `BarContent` parameter lets callers inject `StorageBar`,
/// `MemoryBar`, or any other compatible visualization without forcing
/// every consumer to wrap an `EmptyView`. The convenience init below
/// covers the common no-bar case so callers don't have to spell
/// `.init(bar: { EmptyView() })` themselves.
struct OverviewRow<BarContent: View>: View {
    let icon: String
    let iconColor: Color
    let title: String
    let value: String
    let valueColor: Color
    let subtitle: String?
    let barContent: BarContent?

    @State private var isHovered = false

    init(
        icon: String,
        iconColor: Color,
        title: String,
        value: String,
        valueColor: Color,
        subtitle: String? = nil,
        @ViewBuilder bar: () -> BarContent
    ) {
        self.icon = icon
        self.iconColor = iconColor
        self.title = title
        self.value = value
        self.valueColor = valueColor
        self.subtitle = subtitle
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

// Convenience init without bar
extension OverviewRow where BarContent == EmptyView {
    init(
        icon: String,
        iconColor: Color,
        title: String,
        value: String,
        valueColor: Color,
        subtitle: String? = nil
    ) {
        self.icon = icon
        self.iconColor = iconColor
        self.title = title
        self.value = value
        self.valueColor = valueColor
        self.subtitle = subtitle
        self.barContent = nil
    }
}
