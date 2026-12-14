import SwiftUI

/// Surface & micro-interaction effects for the "Dark Luxury + Emerald Glow"
/// design language (docs/design-direction.md §2, M9).
///
/// Everything here is compositor-friendly (opacity/scale/shadow only) and
/// honors Reduce Motion via the shared `MotionAware` conventions.

extension View {
    /// Glassy card surface: material fill, hairline glow border, soft shadow.
    ///
    /// The glow color defaults to the brand emerald; feature screens may pass
    /// their group color (`Theme.cleanup`, `Theme.protection`, …).
    func glassCard(
        cornerRadius: CGFloat = Theme.Radius.md,
        glow: Color = Theme.emerald
    ) -> some View {
        self
            .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: cornerRadius))
            .overlay(
                RoundedRectangle(cornerRadius: cornerRadius)
                    .strokeBorder(
                        LinearGradient(
                            colors: [glow.opacity(0.35), glow.opacity(0.08)],
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        ),
                        lineWidth: 1
                    )
            )
            .shadow(color: .black.opacity(0.25), radius: 10, y: 4)
    }

    /// M9 hover micro-interaction: subtle lift (scale + shadow) on hover.
    /// Snaps without animation when Reduce Motion is on.
    func hoverLift(scale: CGFloat = 1.01) -> some View {
        modifier(HoverLiftModifier(scale: scale))
    }

    /// Ambient screen backdrop (design-direction §2): a real atmospheric
    /// wash — colored gradient from the top, a bloom behind the hero
    /// area, and a bottom vignette for depth. The tint is per-module
    /// (CMM-style): pass the section's atmosphere color and drive it
    /// from animated state so switching modules crossfades the wash.
    func atmosphere(_ tint: Color) -> some View {
        background(
            ZStack {
                Color(nsColor: .windowBackgroundColor)
                LinearGradient(
                    stops: [
                        .init(color: tint.opacity(0.50), location: 0),
                        .init(color: tint.opacity(0.20), location: 0.38),
                        .init(color: .clear, location: 0.75),
                    ],
                    startPoint: .top,
                    endPoint: .bottom
                )
                RadialGradient(
                    colors: [tint.opacity(0.15), .clear],
                    center: .init(x: 0.5, y: 0.18),
                    startRadius: 30,
                    endRadius: 520
                )
                LinearGradient(
                    colors: [.clear, .black.opacity(0.28)],
                    startPoint: .init(x: 0.5, y: 0.62),
                    endPoint: .bottom
                )
            }
            .ignoresSafeArea()
        )
    }

    /// Brand-emerald atmosphere — for standalone surfaces (About panel,
    /// license sheet) that don't follow a module tint.
    func emeraldBackdrop() -> some View {
        atmosphere(Theme.emeraldDeep)
    }

    /// M9 hover highlight for interactive rows and expandable headers:
    /// a faint fill wash instead of a lift, so dense lists stay calm.
    /// Static color change only — safe under Reduce Motion.
    func hoverHighlight(cornerRadius: CGFloat = Theme.Radius.sm) -> some View {
        modifier(HoverHighlightModifier(cornerRadius: cornerRadius))
    }
}

private struct HoverHighlightModifier: ViewModifier {
    let cornerRadius: CGFloat
    @State private var hovering = false

    func body(content: Content) -> some View {
        content
            .background(
                RoundedRectangle(cornerRadius: cornerRadius)
                    .fill(.primary.opacity(hovering ? 0.05 : 0))
                    .allowsHitTesting(false)
            )
            .motionAwareAnimation(.easeOut(duration: 0.15), value: hovering)
            .onHover { hovering = $0 }
    }
}

private struct HoverLiftModifier: ViewModifier {
    @Environment(\.emeraldReduceMotion) private var reduceMotion
    let scale: CGFloat
    @State private var hovering = false

    func body(content: Content) -> some View {
        content
            .scaleEffect(hovering && !reduceMotion ? scale : 1.0)
            .shadow(
                color: .black.opacity(hovering ? 0.30 : 0.0),
                radius: hovering ? 12 : 0,
                y: hovering ? 6 : 0
            )
            .motionAwareAnimation(.spring(response: 0.3, dampingFraction: 0.8), value: hovering)
            .onHover { hovering = $0 }
    }
}

#Preview("Glass card + hover lift") {
    VStack(spacing: 24) {
        Text("Glass Card")
            .padding(32)
            .glassCard()
        Text("Hover me")
            .padding(32)
            .glassCard(glow: Theme.applications)
            .hoverLift()
    }
    .padding(48)
    .background(Color.black)
}
