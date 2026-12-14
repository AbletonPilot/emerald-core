import SwiftUI

/// M4 — staggered list/grid entrance (docs/design-direction.md §3).
///
/// Rows fade+slide in with a small per-index delay. With Reduce Motion on,
/// content appears immediately with no offset or delay.

enum Stagger {
    /// Per-item entrance delay: linear in `index`, capped so long lists
    /// don't keep the tail invisible for seconds.
    static func delay(index: Int, base: Double = 0.05, cap: Double = 0.6) -> Double {
        min(Double(max(0, index)) * base, cap)
    }
}

extension View {
    /// Staggered entrance for the `index`-th element of a list/grid.
    func staggered(index: Int, base: Double = 0.05) -> some View {
        modifier(StaggeredModifier(index: index, base: base))
    }
}

private struct StaggeredModifier: ViewModifier {
    @Environment(\.emeraldReduceMotion) private var reduceMotion
    let index: Int
    let base: Double
    @State private var appeared = false

    func body(content: Content) -> some View {
        content
            .opacity(appeared ? 1 : 0)
            .offset(y: appeared || reduceMotion ? 0 : 10)
            .onAppear {
                if reduceMotion {
                    appeared = true
                } else {
                    withAnimation(
                        .spring(response: 0.45, dampingFraction: 0.85)
                            .delay(Stagger.delay(index: index, base: base))
                    ) {
                        appeared = true
                    }
                }
            }
    }
}

#Preview("Staggered entrance") {
    VStack(spacing: 8) {
        ForEach(0..<6, id: \.self) { i in
            Text("Row \(i)")
                .frame(maxWidth: .infinity)
                .padding()
                .glassCard()
                .staggered(index: i)
        }
    }
    .padding(32)
    .background(Color.black)
}
