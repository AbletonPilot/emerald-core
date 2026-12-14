import SwiftUI

/// Reusable metric pill showing icon + value + label in a colored container.
///
/// Used across Speed, Protection, Cleanup, Applications, and Files sections
/// for consistent stat presentation in result summaries.
///
/// ```swift
/// StatPill(icon: "checkmark.circle.fill", value: "12", label: "Cleaned", color: Theme.success)
/// StatPill(icon: "internaldrive", value: "1.5 GB", label: "Freed", color: Theme.emerald)
/// ```
struct StatPill: View {
    let icon: String
    let value: String
    let label: String
    let color: Color

    /// Visual density variant
    var size: Size = .standard

    /// When set, the value counts up (M2) instead of appearing statically.
    /// `value` still supplies the final string for VoiceOver.
    var countUp: CountUp?

    enum Size {
        /// Standard spacing for full-width result views
        case standard
        /// Compact spacing for sidebar or constrained layouts
        case compact
    }

    enum CountUp {
        case bytes(UInt64)
        case integer(Int)
    }

    var body: some View {
        VStack(spacing: spacing) {
            Image(systemName: icon)
                .font(.system(size: iconSize))
                .foregroundStyle(color.opacity(0.8))

            valueView
                .font(Theme.Font.metricMedium)
                .foregroundStyle(color)
                .monospacedDigit()

            Text(label)
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .frame(minWidth: minWidth)
        .padding(padding)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .fill(color.opacity(0.08))
        )
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(label): \(value)")
    }

    @ViewBuilder
    private var valueView: some View {
        switch countUp {
        case .bytes(let bytes): CountUpText.bytes(bytes)
        case .integer(let count): CountUpText.integer(count)
        case nil: Text(value)
        }
    }

    // MARK: - Size-Dependent Properties

    private var spacing: CGFloat {
        switch size {
        case .standard: return Theme.Spacing.sm
        case .compact:  return Theme.Spacing.xs
        }
    }

    private var iconSize: CGFloat {
        switch size {
        case .standard: return 18
        case .compact:  return 14
        }
    }

    private var minWidth: CGFloat {
        switch size {
        case .standard: return 100
        case .compact:  return 70
        }
    }

    private var padding: CGFloat {
        switch size {
        case .standard: return Theme.Spacing.lg
        case .compact:  return Theme.Spacing.md
        }
    }
}

// MARK: - Previews

#Preview("Standard") {
    HStack(spacing: 12) {
        StatPill(icon: "checkmark.circle.fill", value: "5", label: "Cleaned", color: .green)
        StatPill(icon: "internaldrive", value: "1.2 GB", label: "Freed", color: .blue)
        StatPill(icon: "xmark.circle.fill", value: "2", label: "Failed", color: .red)
    }
    .padding()
}

#Preview("Compact") {
    HStack(spacing: 8) {
        StatPill(icon: "checkmark.circle.fill", value: "3", label: "Done", color: .green, size: .compact)
        StatPill(icon: "internaldrive", value: "512 MB", label: "Freed", color: .blue, size: .compact)
    }
    .padding()
}
