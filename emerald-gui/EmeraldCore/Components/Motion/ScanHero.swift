import SwiftUI

/// M1 — scan hero (docs/design-direction.md §3): two counter-rotating
/// emerald arcs plus orbiting sparks framing a center slot (typically a
/// ``ProgressRing``). Decorative chrome only — the real progress indicator
/// lives in the center slot, so the whole ornament is hidden from
/// accessibility. With Reduce Motion on it renders a single static ring.
///
/// Drawn with `TimelineView` + `Canvas` at 30 fps so all motion is derived
/// from the wall clock — no `repeatForever` animation state to leak when
/// the view leaves the hierarchy.
struct ScanHero<Center: View>: View {
    var color: Color = Theme.emerald
    var size: CGFloat = 168
    @ViewBuilder var center: () -> Center

    @Environment(\.emeraldReduceMotion) private var reduceMotion

    /// Rotation angle (radians, `0..<2π`) at time `t` for one full turn
    /// every `period` seconds. Negative period reverses direction.
    static func angle(at t: TimeInterval, period: Double) -> Double {
        guard period != 0 else { return 0 }
        let turns = t / period
        let wrapped = (turns - turns.rounded(.down)) * 2 * .pi
        return wrapped
    }

    /// Point on the circle of `radius` around `center` at `angle` radians.
    static func orbitPosition(center: CGPoint, radius: Double, angle: Double) -> CGPoint {
        CGPoint(
            x: center.x + CoreGraphics.cos(angle) * radius,
            y: center.y + CoreGraphics.sin(angle) * radius
        )
    }

    var body: some View {
        ZStack {
            decoration
            center()
        }
        .frame(width: size, height: size)
    }

    /// The rotating chrome — decorative only, so hidden from accessibility;
    /// the center slot (the real progress indicator) stays exposed.
    @ViewBuilder
    private var decoration: some View {
        Group {
            if reduceMotion {
                Circle()
                    .stroke(color.opacity(0.18), lineWidth: 2)
            } else {
                TimelineView(.animation(minimumInterval: 1.0 / 30.0)) { context in
                    let t = context.date.timeIntervalSinceReferenceDate
                    Canvas { canvas, canvasSize in
                        let mid = CGPoint(x: canvasSize.width / 2, y: canvasSize.height / 2)
                        let outer = min(canvasSize.width, canvasSize.height) / 2 - 3
                        let inner = outer - 9

                        strokeArc(
                            &canvas, center: mid, radius: outer,
                            start: Self.angle(at: t, period: 6), sweep: 0.9 * .pi,
                            color: color.opacity(0.55), lineWidth: 2.5
                        )
                        strokeArc(
                            &canvas, center: mid, radius: inner,
                            start: Self.angle(at: t, period: -9), sweep: 0.55 * .pi,
                            color: color.opacity(0.3), lineWidth: 1.5
                        )

                        for index in 0..<3 {
                            let phase = Double(index) * 2 * .pi / 3
                            let sparkAngle = Self.angle(at: t, period: 4.5) + phase
                            let point = Self.orbitPosition(center: mid, radius: outer, angle: sparkAngle)
                            let radius: CGFloat = 2.5
                            canvas.addFilter(.shadow(color: color.opacity(0.8), radius: 3))
                            canvas.fill(
                                Path(ellipseIn: CGRect(
                                    x: point.x - radius, y: point.y - radius,
                                    width: radius * 2, height: radius * 2
                                )),
                                with: .color(Theme.emeraldLighter)
                            )
                        }
                    }
                }
            }
        }
        .accessibilityHidden(true)
    }

    private func strokeArc(
        _ canvas: inout GraphicsContext,
        center: CGPoint,
        radius: CGFloat,
        start: Double,
        sweep: Double,
        color: Color,
        lineWidth: CGFloat
    ) {
        var path = Path()
        path.addArc(
            center: center,
            radius: radius,
            startAngle: .radians(start),
            endAngle: .radians(start + sweep),
            clockwise: false
        )
        canvas.stroke(
            path,
            with: .color(color),
            style: StrokeStyle(lineWidth: lineWidth, lineCap: .round)
        )
    }
}

#Preview("Scan hero") {
    ScanHero(size: 168) {
        ProgressRing(progress: 0.6, lineWidth: 10, size: 120, showLabel: true)
    }
    .padding(48)
    .background(Color.black)
}
