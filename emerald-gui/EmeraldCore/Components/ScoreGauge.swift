import SwiftUI

/// Circular 0–100 score gauge with color-coded segments.
///
/// Matches CleanMyMac v5's speed/health score display pattern.
/// Color transitions through 5 tiers: Critical → Poor → Fair → Good → Excellent.
///
/// ```swift
/// ScoreGauge(score: 72, label: "Speed")
/// ScoreGauge(score: 95, label: "Health", size: 160)
/// ```
struct ScoreGauge: View {
    /// Score value from 0 to 100
    let score: Int

    /// Label displayed below the score
    var label: String = ""

    /// Gauge diameter
    var size: CGFloat = 120

    /// Ring stroke width
    var lineWidth: CGFloat = 10

    /// Whether to animate the score on appear
    var animated: Bool = true

    @State private var displayedScore: Int = 0
    @State private var trimEnd: CGFloat = 0
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    var body: some View {
        VStack(spacing: Theme.Spacing.sm) {
            ZStack {
                // Background track
                Circle()
                    .stroke(Color.gray.opacity(0.15), style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))

                // Colored arc
                Circle()
                    .trim(from: 0, to: trimEnd)
                    .stroke(
                        scoreGradient,
                        style: StrokeStyle(lineWidth: lineWidth, lineCap: .round)
                    )
                    .rotationEffect(.degrees(-90))

                // Score display
                VStack(spacing: 2) {
                    Text("\(displayedScore)")
                        .font(scoreFont)
                        .fontDesign(.rounded)
                        .fontWeight(.bold)
                        .foregroundStyle(scoreColor)
                        .monospacedDigit()
                        .contentTransition(.numericText())

                    Text(ratingLabel)
                        .font(ratingFont)
                        .foregroundStyle(Theme.textSecondary)
                }
            }
            .frame(width: size, height: size)

            if !label.isEmpty {
                Text(label)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
        }
        .onAppear {
            if animated && !reduceMotion {
                withAnimation(.easeOut(duration: 0.8)) {
                    trimEnd = CGFloat(clampedScore) / 100.0
                }
                withAnimation(.easeOut(duration: 0.8)) {
                    displayedScore = clampedScore
                }
            } else {
                trimEnd = CGFloat(clampedScore) / 100.0
                displayedScore = clampedScore
            }
        }
        .onChange(of: score) { _, newValue in
            let clamped = min(max(newValue, 0), 100)
            if reduceMotion {
                trimEnd = CGFloat(clamped) / 100.0
                displayedScore = clamped
            } else {
                withAnimation(.easeOut(duration: 0.5)) {
                    trimEnd = CGFloat(clamped) / 100.0
                    displayedScore = clamped
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(String(format: String(localized: "scoreGauge.a11yLabel"), label))
        .accessibilityValue(String(format: String(localized: "scoreGauge.a11yValue"), clampedScore, ratingLabel))
    }

    // MARK: - Score Properties

    private var clampedScore: Int {
        min(max(score, 0), 100)
    }

    /// Score tier definition — single source of truth for thresholds,
    /// colors, and labels used by both scoreColor and ratingLabel.
    private enum ScoreTier {
        case excellent, good, fair, poor, critical

        init(score: Int) {
            switch score {
            case 90...100: self = .excellent
            case 70..<90:  self = .good
            case 50..<70:  self = .fair
            case 30..<50:  self = .poor
            default:       self = .critical
            }
        }

        var color: Color {
            switch self {
            case .excellent: return Theme.scoreExcellent
            case .good:      return Theme.scoreGood
            case .fair:      return Theme.scoreFair
            case .poor:      return Theme.scorePoor
            case .critical:  return Theme.scoreCritical
            }
        }

        var label: String {
            switch self {
            case .excellent: return String(localized: "speedScore.excellent")
            case .good:      return String(localized: "speedScore.good")
            case .fair:      return String(localized: "speedScore.fair")
            case .poor:      return String(localized: "speedScore.poor")
            case .critical:  return String(localized: "speedScore.critical")
            }
        }
    }

    private var currentTier: ScoreTier {
        ScoreTier(score: clampedScore)
    }

    private var scoreColor: Color {
        currentTier.color
    }

    private var scoreGradient: AngularGradient {
        AngularGradient(
            colors: [scoreColor.opacity(0.6), scoreColor],
            center: .center,
            startAngle: .degrees(0),
            endAngle: .degrees(360 * Double(clampedScore) / 100)
        )
    }

    private var ratingLabel: String {
        currentTier.label
    }

    private var scoreFont: Font {
        if size >= 120 {
            return .system(size: size * 0.28, weight: .bold, design: .rounded)
        } else if size >= 80 {
            return .system(size: size * 0.30, weight: .bold, design: .rounded)
        } else {
            return .system(size: size * 0.33, weight: .bold, design: .rounded)
        }
    }

    private var ratingFont: Font {
        if size >= 120 {
            return .system(size: 11, weight: .medium)
        } else {
            return .system(size: 9, weight: .medium)
        }
    }
}

// MARK: - Previews

#Preview("All Tiers") {
    HStack(spacing: 24) {
        ScoreGauge(score: 15, label: "Critical", size: 80, animated: false)
        ScoreGauge(score: 40, label: "Poor", size: 80, animated: false)
        ScoreGauge(score: 60, label: "Fair", size: 80, animated: false)
        ScoreGauge(score: 80, label: "Good", size: 80, animated: false)
        ScoreGauge(score: 95, label: "Excellent", size: 80, animated: false)
    }
    .padding()
}

#Preview("Large") {
    ScoreGauge(score: 72, label: "Speed Score", size: 160, lineWidth: 14, animated: false)
        .padding()
}

#Preview("Animated") {
    ScoreGauge(score: 85, label: "Health")
        .padding()
}
