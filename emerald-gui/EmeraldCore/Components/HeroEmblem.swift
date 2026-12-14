import SwiftUI

/// The large emblem at the top of an idle screen: the tool's color as a glossy tile
/// with a white glyph and a soft glow. It settles in once when first shown (a plain
/// fade under Reduce Motion) and never animates continuously.
struct HeroEmblem: View {
    let symbol: String
    let tint: Color
    var size: CGFloat = 76

    @Environment(\.emeraldReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var isSettled = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: size * 0.27, style: .continuous)
        ZStack {
            Circle()
                .fill(tint.opacity(0.32))
                .frame(width: size * 1.4, height: size * 1.4)
                .blur(radius: size * 0.32)

            shape
                .fill(LinearGradient(colors: [tint, tint.opacity(0.82)], startPoint: .top, endPoint: .bottom))
                // A darker foot keeps the white glyph legible on the light dark-mode inks.
                .overlay(shape.fill(LinearGradient(
                    colors: [.white.opacity(0.30), .clear, .black.opacity(0.22)],
                    startPoint: .top, endPoint: .bottom
                )))
                .overlay(shape.strokeBorder(.white.opacity(contrast == .increased ? 0.6 : 0.22), lineWidth: 1))
                .frame(width: size, height: size)
                .shadow(color: tint.opacity(0.40), radius: size * 0.18, y: size * 0.08)

            Image(systemName: symbol)
                .font(.system(size: size * 0.42, weight: .semibold))
                .foregroundStyle(.white)
                .shadow(color: .black.opacity(0.22), radius: 1, y: 1)
        }
        .frame(width: size * 1.4, height: size * 1.4)
        .scaleEffect(isSettled || reduceMotion ? 1 : 0.88)
        .opacity(isSettled ? 1 : 0)
        .onAppear {
            withAnimation(reduceMotion ? .easeOut(duration: 0.2) : .spring(response: 0.5, dampingFraction: 0.78)) {
                isSettled = true
            }
        }
        .accessibilityHidden(true)
    }
}

#Preview {
    HStack(spacing: 32) {
        HeroEmblem(symbol: "trash.circle", tint: Theme.cleanup)
        HeroEmblem(symbol: "hammer.fill", tint: .indigo)
        HeroEmblem(symbol: "shield.lefthalf.filled", tint: Theme.protection, size: 56)
    }
    .padding(40)
}
