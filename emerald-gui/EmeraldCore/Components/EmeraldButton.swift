import SwiftUI

/// Primary action button matching CleanMyMac v5's large pill button style.
///
/// Provides consistent styling for scan, clean, and other primary actions
/// across all feature screens.
///
/// ```swift
/// EmeraldButton("Scan", icon: "play.fill") { await scan() }
/// EmeraldButton("Clean", style: .destructive) { await clean() }
/// EmeraldButton("Cancel", style: .secondary) { cancel() }
/// ```
struct EmeraldButton: View {
    /// Button label text
    let title: String

    /// Optional SF Symbol name
    var icon: String?

    /// Visual style variant
    var style: Style = .primary

    /// Button size variant
    var size: ButtonSize = .large

    /// Whether the button shows a loading indicator
    var isLoading: Bool = false

    /// Whether the button is disabled
    var isDisabled: Bool = false

    /// A screen's one primary action is wide enough to find at a glance.
    var minWidth: CGFloat?

    /// Action to perform on tap
    let action: () -> Void

    @State private var isHovered = false
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    enum Style {
        case primary
        case secondary
        case destructive
        case ghost

        var backgroundColor: Color {
            switch self {
            case .primary:     return Theme.accent
            case .secondary:   return Color(.controlBackgroundColor)
            case .destructive: return Theme.dangerFill
            case .ghost:       return .clear
            }
        }

        var foregroundColor: Color {
            switch self {
            case .primary:     return .white
            case .secondary:   return .primary
            case .destructive: return .white
            case .ghost:       return Theme.accentText
            }
        }

        var disabledBackground: Color {
            switch self {
            case .primary, .destructive: return .gray.opacity(0.3)
            case .secondary:             return Color(.controlBackgroundColor).opacity(0.5)
            case .ghost:                 return .clear
            }
        }

        var hoverBackground: Color {
            switch self {
            // Hover never lightens a fill behind white text below its 4.5:1.
            case .primary:     return Theme.accent
            case .secondary:   return Color(.controlBackgroundColor).opacity(0.8)
            case .destructive: return Theme.dangerFill
            case .ghost:       return Theme.accent.opacity(0.12)
            }
        }
    }

    enum ButtonSize {
        case small
        case medium
        case large

        var height: CGFloat {
            switch self {
            case .small:  return 28
            case .medium: return 36
            case .large:  return 44
            }
        }

        var horizontalPadding: CGFloat {
            switch self {
            case .small:  return 12
            case .medium: return 20
            case .large:  return 32
            }
        }

        var font: Font {
            switch self {
            case .small:  return .system(size: 12, weight: .semibold)
            case .medium: return .system(size: 14, weight: .semibold)
            case .large:  return .system(size: 16, weight: .semibold)
            }
        }

        var cornerRadius: CGFloat {
            switch self {
            case .small:  return 6
            case .medium: return 8
            case .large:  return 10
            }
        }
    }

    var body: some View {
        Button(action: action) {
            HStack(spacing: Theme.Spacing.sm) {
                if isLoading {
                    ProgressView()
                        .controlSize(.small)
                        .tint(style.foregroundColor)
                } else if let icon {
                    Image(systemName: icon)
                        .font(size.font)
                }

                Text(title)
                    .font(size.font)
            }
            .foregroundStyle(effectiveDisabled ? .secondary : style.foregroundColor)
            .frame(height: size.height)
            .padding(.horizontal, size.horizontalPadding)
            .frame(minWidth: minWidth)
            .background(
                RoundedRectangle(cornerRadius: size.cornerRadius)
                    .fill(effectiveBackground)
            )
            .overlay {
                if style == .secondary || style == .ghost {
                    RoundedRectangle(cornerRadius: size.cornerRadius)
                        .stroke(
                            style == .ghost ? Theme.accent.opacity(0.5) : Color.gray.opacity(0.3),
                            lineWidth: 1
                        )
                }
            }
            .scaleEffect(isHovered && !effectiveDisabled && !reduceMotion ? 1.02 : 1.0)
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.15), value: isHovered)
        }
        .buttonStyle(.plain)
        .focusable()
        .focusEffectDisabled(false)
        .disabled(effectiveDisabled)
        .onHover { hovering in
            isHovered = hovering
        }
        .accessibilityLabel(title)
        .accessibilityAddTraits(.isButton)
        .accessibilityValue(isLoading ? String(localized: "common.loading") : "")
    }

    private var effectiveDisabled: Bool {
        isDisabled || isLoading
    }

    private var effectiveBackground: Color {
        if effectiveDisabled { return style.disabledBackground }
        if isHovered { return style.hoverBackground }
        return style.backgroundColor
    }
}

// MARK: - Convenience Initializers

extension EmeraldButton {
    /// Create a primary scan/run button
    static func scan(_ title: String = String(localized: "common.scan"), isLoading: Bool = false, action: @escaping () -> Void) -> EmeraldButton {
        EmeraldButton(title: title, icon: "play.fill", isLoading: isLoading, action: action)
    }

    /// Create a destructive clean/delete button
    static func clean(_ title: String = String(localized: "Clean"), isLoading: Bool = false, action: @escaping () -> Void) -> EmeraldButton {
        EmeraldButton(title: title, icon: "trash.fill", style: .destructive, isLoading: isLoading, action: action)
    }

    /// Create a secondary cancel button
    static func cancel(action: @escaping () -> Void) -> EmeraldButton {
        EmeraldButton(title: String(localized: "Cancel"), style: .secondary, size: .medium, action: action)
    }
}

// MARK: - Previews

#Preview("Styles") {
    VStack(spacing: 16) {
        EmeraldButton(title: "Scan", icon: "play.fill", action: {})
        EmeraldButton(title: "Clean Selected", icon: "trash.fill", style: .destructive, action: {})
        EmeraldButton(title: "Cancel", style: .secondary, action: {})
        EmeraldButton(title: "View Details", style: .ghost, action: {})
    }
    .padding()
}

#Preview("Sizes") {
    VStack(spacing: 16) {
        EmeraldButton(title: "Small", size: .small, action: {})
        EmeraldButton(title: "Medium", size: .medium, action: {})
        EmeraldButton(title: "Large", size: .large, action: {})
    }
    .padding()
}

#Preview("States") {
    VStack(spacing: 16) {
        EmeraldButton(title: "Normal", action: {})
        EmeraldButton(title: "Loading", isLoading: true, action: {})
        EmeraldButton(title: "Disabled", isDisabled: true, action: {})
    }
    .padding()
}

#Preview("Factory Methods") {
    VStack(spacing: 16) {
        EmeraldButton.scan(action: {})
        EmeraldButton.clean(action: {})
        EmeraldButton.cancel(action: {})
    }
    .padding()
}
