import SwiftUI

/// M3 — one-shot emerald sparkle burst for completion scenes
/// (docs/design-direction.md §3).
///
/// Fire it by incrementing `trigger`. Particles are generated with a
/// deterministic RNG (testable) and drawn in a `Canvas` driven by a
/// `TimelineView` that pauses itself once the burst finishes — zero cost
/// while idle. Entirely skipped when Reduce Motion is on. Decorative only:
/// hidden from accessibility and hit testing.

struct SparkleBurst: View {
    struct Particle: Equatable {
        let angle: Double     // radians
        let speed: Double     // 0.4...1.0 — fraction of max radius
        let size: Double      // 3...7 pt at reference scale
        let spin: Double      // radians over full lifetime
        let brightness: Double // 0.6...1.0 — mixes emerald → white
    }

    /// Deterministic particle set — same seed, same burst (unit-tested).
    static func makeParticles(count: Int, seed: UInt64) -> [Particle] {
        var rng = SplitMix64(state: seed)
        return (0..<max(0, count)).map { index in
            let jitter = Double.random(in: -0.18...0.18, using: &rng)
            let angle = (Double(index) / Double(max(1, count))) * 2 * .pi + jitter
            return Particle(
                angle: angle,
                speed: Double.random(in: 0.4...1.0, using: &rng),
                size: Double.random(in: 3...7, using: &rng),
                spin: Double.random(in: -1.6...1.6, using: &rng),
                brightness: Double.random(in: 0.6...1.0, using: &rng)
            )
        }
    }

    /// Ease-out curve for the radial expansion (0→1, decelerating).
    static func easeOut(_ t: Double) -> Double {
        let clamped = min(max(t, 0), 1)
        return 1 - (1 - clamped) * (1 - clamped)
    }

    /// Miniature brand-crystal silhouette centered on the origin,
    /// scaled to `side` — the burst scatters tiny Emerald crystals.
    static func shardPath(side: CGFloat) -> Path {
        let rect = CGRect(x: -side / 2, y: -side / 2, width: side, height: side)
        return CrystalShape(points: CrystalGeometry.outline).path(in: rect)
    }

    let trigger: Int
    var particleCount: Int = 26
    var duration: Double = 0.9

    @Environment(\.emeraldReduceMotion) private var reduceMotion
    @State private var startDate: Date?
    @State private var particles: [Particle] = []

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 60.0, paused: startDate == nil)) { context in
            Canvas { canvas, size in
                guard let start = startDate else { return }
                let elapsed = context.date.timeIntervalSince(start)
                guard elapsed >= 0, elapsed <= duration else { return }

                let t = elapsed / duration
                let progress = Self.easeOut(t)
                let center = CGPoint(x: size.width / 2, y: size.height / 2)
                let maxRadius = min(size.width, size.height) / 2
                let alpha = 1.0 - t

                for particle in particles {
                    let radius = maxRadius * particle.speed * progress
                    let position = CGPoint(
                        x: center.x + cos(particle.angle) * radius,
                        y: center.y + sin(particle.angle) * radius
                    )
                    let side = particle.size * (1.0 - 0.4 * t)

                    var ctx = canvas
                    ctx.translateBy(x: position.x, y: position.y)
                    ctx.rotate(by: .radians(particle.angle + particle.spin * t))
                    // Emerald→white mix: brighter shards read as glints.
                    let tint = Color(
                        red: 0.20 + 0.70 * particle.brightness,
                        green: 0.78 + 0.20 * particle.brightness,
                        blue: 0.55 + 0.40 * particle.brightness
                    )
                    ctx.opacity = alpha
                    // Signature move: particles are miniature brand
                    // crystals (icon silhouette), not generic squares.
                    ctx.fill(Self.shardPath(side: side), with: .color(tint))
                }
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .onChange(of: trigger) { _, _ in
            guard !reduceMotion else { return }
            particles = Self.makeParticles(
                count: particleCount,
                seed: UInt64(bitPattern: Int64(trigger)) &+ 0x9E37_79B9_7F4A_7C15
            )
            startDate = Date()
            // Pause the timeline after the burst completes.
            Task { @MainActor in
                try? await Task.sleep(for: .seconds(duration + 0.05))
                startDate = nil
            }
        }
    }
}

/// Minimal deterministic RNG (SplitMix64) so bursts are reproducible in
/// tests without pulling in a dependency.
struct SplitMix64: RandomNumberGenerator {
    var state: UInt64

    mutating func next() -> UInt64 {
        state = state &+ 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return z ^ (z >> 31)
    }
}

#Preview("Sparkle burst") {
    struct Demo: View {
        @State private var fires = 0
        var body: some View {
            VStack {
                ZStack {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 56))
                        .foregroundStyle(Theme.emerald)
                    SparkleBurst(trigger: fires)
                        .frame(width: 220, height: 220)
                }
                Button("Fire") { fires += 1 }
            }
            .padding(48)
            .background(Color.black)
        }
    }
    return Demo()
}
