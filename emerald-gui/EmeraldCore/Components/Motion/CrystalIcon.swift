import SwiftUI

/// The app-icon crystal vectorized for in-app use
/// (docs/design-direction.md §2 — signature motif for unlock CTAs, the
/// License hero and completion scenes).
///
/// Geometry mirrors `Scripts/generate_icon.py` (main shard only), authored
/// in normalized 0…1 space so it scales to any frame.

enum CrystalGeometry {
    /// Facet luminance tiers, light source top-right.
    enum Tone: CaseIterable {
        case lightest, light, mid, dark, deepest

        var color: Color {
            switch self {
            case .lightest: return Theme.emeraldLighter
            case .light: return Color(red: 0.43, green: 0.89, blue: 0.71)
            case .mid: return Theme.emerald
            case .dark: return Theme.emeraldDark
            case .deepest: return Theme.emeraldDeep
            }
        }
    }

    // Normalized main-shard points (1024-space ÷ 1024).
    static let apex = CGPoint(x: 0.582, y: 0.102)
    static let upperLeft = CGPoint(x: 0.328, y: 0.322)
    static let upperRight = CGPoint(x: 0.719, y: 0.227)
    static let midLeft = CGPoint(x: 0.293, y: 0.561)
    static let midRight = CGPoint(x: 0.730, y: 0.535)
    static let baseLeft = CGPoint(x: 0.389, y: 0.852)
    static let baseRight = CGPoint(x: 0.637, y: 0.865)
    static let basePoint = CGPoint(x: 0.520, y: 0.914)
    static let ridgeUpper = CGPoint(x: 0.527, y: 0.322)
    static let ridgeMid = CGPoint(x: 0.486, y: 0.582)
    static let ridgeLower = CGPoint(x: 0.510, y: 0.859)

    /// Facets back-to-front, matching the icon's light split.
    static let facets: [(points: [CGPoint], tone: Tone)] = [
        ([apex, upperLeft, ridgeUpper], .mid),
        ([apex, ridgeUpper, upperRight], .lightest),
        ([upperLeft, midLeft, ridgeMid, ridgeUpper], .dark),
        ([upperRight, midRight, ridgeMid, ridgeUpper], .light),
        ([midLeft, baseLeft, ridgeLower, ridgeMid], .deepest),
        ([midRight, baseRight, ridgeLower, ridgeMid], .dark),
        ([baseLeft, basePoint, ridgeLower], .deepest),
        ([baseRight, basePoint, ridgeLower], .dark),
    ]

    /// Outer silhouette (clockwise from the apex).
    static let outline: [CGPoint] = [
        apex, upperRight, midRight, baseRight, basePoint, baseLeft, midLeft, upperLeft,
    ]
}

/// A closed polygon in normalized space, scaled to the target rect.
struct CrystalShape: Shape {
    let points: [CGPoint]

    func path(in rect: CGRect) -> Path {
        var path = Path()
        guard let first = points.first else { return path }
        path.move(to: scaled(first, in: rect))
        for point in points.dropFirst() {
            path.addLine(to: scaled(point, in: rect))
        }
        path.closeSubpath()
        return path
    }

    private func scaled(_ point: CGPoint, in rect: CGRect) -> CGPoint {
        CGPoint(
            x: rect.minX + point.x * rect.width,
            y: rect.minY + point.y * rect.height
        )
    }
}

/// The faceted crystal rendered as a vector view, with an optional back glow.
struct CrystalIcon: View {
    var glow: Bool = true

    var body: some View {
        ZStack {
            if glow {
                CrystalShape(points: CrystalGeometry.outline)
                    .fill(Theme.emerald.opacity(0.5))
                    .blur(radius: 14)
            }
            ForEach(Array(CrystalGeometry.facets.enumerated()), id: \.offset) { _, facet in
                CrystalShape(points: facet.points)
                    .fill(facet.tone.color)
            }
            CrystalShape(points: CrystalGeometry.outline)
                .stroke(Theme.emeraldDeep.opacity(0.6), lineWidth: 1)
        }
        .aspectRatio(1, contentMode: .fit)
        .accessibilityHidden(true)
    }
}

#Preview("Crystal icon") {
    HStack(spacing: 40) {
        CrystalIcon()
            .frame(width: 120, height: 120)
        CrystalIcon(glow: false)
            .frame(width: 48, height: 48)
    }
    .padding(48)
    .background(Color.black)
}
