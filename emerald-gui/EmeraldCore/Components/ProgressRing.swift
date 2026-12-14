import SwiftUI

/// Animated circular progress indicator with percentage display.
///
/// Used across scan/cleanup flows to show operation progress.
/// Supports determinate (0.0–1.0) and indeterminate modes.
///
/// ```swift
/// ProgressRing(progress: 0.75, lineWidth: 8)
/// ProgressRing(progress: nil, lineWidth: 4)  // indeterminate
/// ```
struct ProgressRing: View {
    /// Progress value from 0.0 to 1.0. Pass `nil` for indeterminate.
    let progress: Double?

    /// Stroke width of the ring
    var lineWidth: CGFloat = 8

    /// Ring diameter
    var size: CGFloat = 80

    /// Whether to show the percentage label
    var showLabel: Bool = true

    /// Accent color for the filled portion
    var color: Color = Theme.emerald

    /// Track color for the unfilled portion
    var trackColor: Color = Color.gray.opacity(0.2)

    @State private var indeterminateRotation: Double = 0
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            // Background track
            Circle()
                .stroke(trackColor, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))

            if let progress {
                // Determinate arc
                Circle()
                    .trim(from: 0, to: CGFloat(min(max(progress, 0), 1)))
                    .stroke(color, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))
                    .rotationEffect(.degrees(-90))
                    .animation(reduceMotion ? nil : .easeInOut(duration: 0.3), value: progress)

                if showLabel {
                    Text("\(Int(progress * 100))%")
                        .font(labelFont)
                        .fontWeight(.semibold)
                        .foregroundStyle(color)
                        .monospacedDigit()
                }
            } else {
                // Indeterminate mode
                if reduceMotion {
                    // Static fallback: show system ProgressView for clear activity indication
                    // instead of a frozen arc that provides no visual feedback (audit #5 — MEDIUM fix)
                    ProgressView()
                        .controlSize(size >= 60 ? .regular : .small)
                        .scaleEffect(size >= 80 ? 1.5 : 1.0)
                } else {
                    // Spinning arc animation
                    Circle()
                        .trim(from: 0, to: 0.3)
                        .stroke(color, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))
                        .rotationEffect(.degrees(indeterminateRotation))
                        .onAppear {
                            withAnimation(.linear(duration: 1.0).repeatForever(autoreverses: false)) {
                                indeterminateRotation = 360
                            }
                        }
                }
            }
        }
        .frame(width: size, height: size)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityDescription)
        .accessibilityValue(progressAccessibilityValue)
    }

    // MARK: - Computed Properties

    private var labelFont: Font {
        if size >= 80 {
            return .system(size: size * 0.22, weight: .semibold, design: .rounded)
        } else if size >= 48 {
            return .system(size: size * 0.25, weight: .semibold, design: .rounded)
        } else {
            return .system(size: size * 0.28, weight: .semibold, design: .rounded)
        }
    }

    private var accessibilityDescription: String {
        if progress != nil {
            return String(localized: "progressRing.progress")
        }
        return String(localized: "progressRing.loading")
    }

    private var progressAccessibilityValue: String {
        if let progress {
            return String(format: String(localized: "progressRing.percent"), Int(progress * 100))
        }
        return String(localized: "progressRing.inProgress")
    }
}

// MARK: - Previews

#Preview("Determinate States") {
    HStack(spacing: 24) {
        ProgressRing(progress: 0.0, size: 60)
        ProgressRing(progress: 0.25, size: 60)
        ProgressRing(progress: 0.5, size: 60)
        ProgressRing(progress: 0.75, size: 60)
        ProgressRing(progress: 1.0, size: 60, color: Theme.success)
    }
    .padding()
}

#Preview("Indeterminate") {
    ProgressRing(progress: nil, size: 60)
        .padding()
}

#Preview("Large") {
    ProgressRing(progress: 0.72, lineWidth: 12, size: 120)
        .padding()
}
