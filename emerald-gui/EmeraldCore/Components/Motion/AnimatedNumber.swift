import SwiftUI

/// M2 — animated numeric text (docs/design-direction.md §3).
///
/// ``AnimatedNumberText`` is the raw `Animatable` view: SwiftUI interpolates
/// `value` across body evaluations, so the text counts through intermediate
/// values. ``CountUpText`` is the everyday wrapper that drives the animation
/// motion-awarely — with Reduce Motion on, the number snaps to its target.

struct AnimatedNumberText: View, Animatable {
    var value: Double
    var formatter: (Double) -> String

    var animatableData: Double {
        get { value }
        set { value = newValue }
    }

    var body: some View {
        Text(formatter(value))
            .monospacedDigit()
    }
}

struct CountUpText: View {
    let value: Double
    let formatter: (Double) -> String
    var animation: Animation = .easeOut(duration: 0.8)

    @Environment(\.emeraldReduceMotion) private var reduceMotion
    @State private var current: Double = 0

    /// Byte counts ("1.2 GB") using the shared `formattedBytes` formatting.
    static func bytes(_ value: UInt64) -> CountUpText {
        CountUpText(value: Double(value)) { UInt64(max(0, $0.rounded())).formattedBytes }
    }

    /// Plain integer counts ("42").
    static func integer(_ value: Int) -> CountUpText {
        CountUpText(value: Double(value)) { "\(Int($0.rounded()))" }
    }

    var body: some View {
        AnimatedNumberText(value: current, formatter: formatter)
            .onChange(of: value, initial: true) { _, newValue in
                if reduceMotion {
                    current = newValue
                } else {
                    withAnimation(animation) { current = newValue }
                }
            }
    }
}

#Preview("Count up") {
    struct Demo: View {
        @State private var bytes: UInt64 = 0
        var body: some View {
            VStack(spacing: 16) {
                CountUpText.bytes(bytes)
                    .font(Theme.Font.metric)
                    .foregroundStyle(Theme.emerald)
                Button("Add 3.2 GB") { bytes += 3_200_000_000 }
            }
            .padding(48)
        }
    }
    return Demo()
}
