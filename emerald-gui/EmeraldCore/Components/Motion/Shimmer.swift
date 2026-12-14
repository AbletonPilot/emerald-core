import SwiftUI

/// M5 — shimmer sweep for unlock CTAs (docs/design-direction.md §3).
///
/// A diagonal highlight band sweeps across the content on a slow cycle,
/// drawing the eye to purchase/unlock affordances without being frantic.
/// Fully disabled (no overlay at all) when Reduce Motion is on.

extension View {
    /// Overlay a periodic diagonal shimmer sweep. `cornerRadius` clips the
    /// band to the content's rounded shape.
    func shimmer(
        active: Bool = true,
        period: Double = 3.0,
        cornerRadius: CGFloat = Theme.Radius.md
    ) -> some View {
        modifier(ShimmerModifier(active: active, period: period, cornerRadius: cornerRadius))
    }
}

private struct ShimmerModifier: ViewModifier {
    @Environment(\.emeraldReduceMotion) private var reduceMotion
    let active: Bool
    let period: Double
    let cornerRadius: CGFloat
    @State private var phase: CGFloat = -0.7

    func body(content: Content) -> some View {
        content.overlay {
            if active && !reduceMotion {
                GeometryReader { geo in
                    LinearGradient(
                        stops: [
                            .init(color: .clear, location: 0.0),
                            .init(color: .white.opacity(0.26), location: 0.5),
                            .init(color: .clear, location: 1.0),
                        ],
                        startPoint: .leading,
                        endPoint: .trailing
                    )
                    .frame(width: geo.size.width * 0.45, height: geo.size.height * 2.4)
                    .rotationEffect(.degrees(18))
                    .offset(
                        x: phase * geo.size.width * 1.7,
                        y: -geo.size.height * 0.7
                    )
                    .blendMode(.screen)
                }
                .clipShape(RoundedRectangle(cornerRadius: cornerRadius))
                .allowsHitTesting(false)
                .onAppear {
                    withAnimation(.linear(duration: period).repeatForever(autoreverses: false)) {
                        phase = 1.0
                    }
                }
            }
        }
    }
}

#Preview("Shimmer CTA") {
    Text("잠금 해제")
        .font(Theme.Font.cardTitle)
        .foregroundStyle(.white)
        .padding(.horizontal, 24)
        .padding(.vertical, 12)
        .background(Theme.emeraldDark, in: RoundedRectangle(cornerRadius: Theme.Radius.md))
        .shimmer()
        .padding(48)
        .background(Color.black)
}
