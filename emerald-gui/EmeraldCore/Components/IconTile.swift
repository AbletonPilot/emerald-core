import SwiftUI

/// The one icon tile: sidebar rows, screen headers, tool and Overview rows. Same corner ratio,
/// gradient, rim, symbol weight and rendering everywhere; only the size and the area's colour
/// (from ``Theme/Tile`` or the chart palette) change. No symbol draws an empty dashed tile.
struct IconTile: View {
    enum Size {
        case small, medium, large

        var side: CGFloat {
            switch self {
            case .small: return 24
            case .medium: return 30
            case .large: return 40
            }
        }
    }

    let symbol: String?
    let color: Color
    var size: Size = .medium
    /// A brighter rim, e.g. on the selected sidebar row.
    var isHighlighted = false

    @Environment(\.colorSchemeContrast) private var contrast

    var body: some View {
        let side = size.side
        let shape = RoundedRectangle(cornerRadius: side * 0.26, style: .continuous)
        Group {
            if let symbol {
                Image(systemName: symbol)
                    .font(.system(size: side * 0.48, weight: .semibold))
                    .symbolRenderingMode(.monochrome)
                    .foregroundStyle(.white)
                    .frame(width: side, height: side)
                    .background {
                        shape.fill(color)
                            .overlay(shape.fill(LinearGradient(
                                colors: [.white.opacity(0.22), .clear, .black.opacity(0.12)],
                                startPoint: .top, endPoint: .bottom
                            )))
                    }
                    .overlay(shape.strokeBorder(
                        .white.opacity(contrast == .increased ? 0.6 : (isHighlighted ? 0.45 : 0.16)),
                        lineWidth: contrast == .increased ? 1 : 0.5
                    ))
            } else {
                shape.strokeBorder(color, style: StrokeStyle(lineWidth: 1.5, dash: [3, 2.5]))
            }
        }
        .frame(width: side, height: side)
        .accessibilityHidden(true)
    }
}

#Preview {
    HStack(spacing: 16) {
        IconTile(symbol: "trash.fill", color: Theme.Tile.cleanup, size: .small)
        IconTile(symbol: "shield.checkered", color: Theme.Tile.protection)
        IconTile(symbol: "folder", color: Theme.Tile.files, size: .large)
        IconTile(symbol: nil, color: Theme.Chart.freeSpace)
    }
    .padding(32)
}
