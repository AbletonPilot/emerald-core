import SwiftUI

/// Displays a byte count in human-readable format with optional icon.
///
/// Automatically formats raw byte values into KB/MB/GB/TB with
/// consistent typography and color coding by size threshold.
///
/// ```swift
/// SizeLabel(bytes: 1_073_741_824)           // "1.07 GB" (Finder units)
/// SizeLabel(bytes: 524_288, style: .compact) // "524 KB"
/// ```
struct SizeLabel: View {
    /// Raw byte count to display
    let bytes: UInt64

    /// Display style variant
    var style: Style = .standard

    /// Optional color override. Defaults to adaptive color based on size.
    var color: Color?

    /// Whether to show the size unit suffix
    var showUnit: Bool = true

    enum Style {
        /// Full size with standard font
        case standard
        /// Compact single-line with smaller font
        case compact
        /// Large metric display (e.g., dashboard cards)
        case metric
        /// Caption-sized for secondary information
        case caption
    }

    var body: some View {
        Text(formattedText)
            .font(font)
            .foregroundStyle(resolvedColor)
            .monospacedDigit()
            .accessibilityLabel(accessibilityDescription)
    }

    /// VoiceOver description (e.g., "1.07 GB of storage"); the localized unit is spoken by VoiceOver.
    private var accessibilityDescription: String {
        let parts = bytes.formattedByteParts
        return String(format: String(localized: "sizeLabel.a11y"), parts.count, parts.unit)
    }

    // MARK: - Formatting

    private var formattedText: String {
        if showUnit {
            return bytes.formattedBytes
        }
        // Value only, no unit suffix
        return bytes.formattedByteParts.count
    }

    private var font: Font {
        switch style {
        case .standard:
            return Theme.Font.cardTitle
        case .compact:
            return Theme.Font.body
        case .metric:
            return Theme.Font.metricMedium
        case .caption:
            return Theme.Font.caption
        }
    }

    private var resolvedColor: Color {
        if let color { return color }
        return adaptiveColor
    }

    /// Color based on size magnitude
    private var adaptiveColor: Color {
        let gb = Double(bytes) / 1_073_741_824
        if gb >= 5.0 { return Theme.danger }
        if gb >= 1.0 { return Theme.warning }
        return .primary
    }
}

// MARK: - Previews

#Preview("Sizes") {
    VStack(alignment: .leading, spacing: 12) {
        SizeLabel(bytes: 0)
        SizeLabel(bytes: 512)
        SizeLabel(bytes: 1_048_576)                  // 1 MB
        SizeLabel(bytes: 536_870_912)                // 512 MB
        SizeLabel(bytes: 1_073_741_824)              // 1 GB
        SizeLabel(bytes: 5_368_709_120)              // 5 GB — danger
    }
    .padding()
}

#Preview("Styles") {
    VStack(spacing: 12) {
        SizeLabel(bytes: 2_147_483_648, style: .standard)
        SizeLabel(bytes: 2_147_483_648, style: .compact)
        SizeLabel(bytes: 2_147_483_648, style: .metric)
        SizeLabel(bytes: 2_147_483_648, style: .caption)
    }
    .padding()
}
