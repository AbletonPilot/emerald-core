import SwiftUI

/// The one screen header: the area's tile, the title, a one-line subtitle (the full text
/// stays in the tooltip and VoiceOver), an optional ⓘ for the longer explanation and an
/// optional trailing control such as a secondary button.
struct ScreenHeader<Accessory: View>: View {
    let icon: String
    let tint: Color
    let title: String
    var subtitle: String?
    var info: String?
    var infoIdentifier: String?
    @ViewBuilder var accessory: () -> Accessory

    var body: some View {
        HStack(alignment: .top, spacing: Theme.Spacing.md) {
            IconTile(symbol: icon, color: tint, size: .large)

            VStack(alignment: .leading, spacing: 2) {
                // The controls share the title's row, so the subtitle keeps the full width below.
                HStack(alignment: .center, spacing: Theme.Spacing.xs) {
                    Text(title)
                        .font(.system(size: 22, weight: .bold))
                        .foregroundStyle(Theme.textPrimary)
                        .lineLimit(1)
                        .accessibilityAddTraits(.isHeader)
                    if let info {
                        InfoButton(text: info, identifier: infoIdentifier)
                    }
                    Spacer(minLength: Theme.Spacing.md)
                    // Otherwise the stack splits the free width evenly with the spacer and cuts a button short.
                    accessory()
                        .layoutPriority(1)
                }
                if let subtitle {
                    Text(subtitle)
                        .font(.system(size: 13))
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .help(subtitle)
                }
            }
            .accessibilityElement(children: .contain)
        }
        .padding(.top, Theme.Spacing.sm)
    }
}

extension ScreenHeader where Accessory == EmptyView {
    init(icon: String, tint: Color, title: String, subtitle: String? = nil, info: String? = nil, infoIdentifier: String? = nil) {
        self.init(icon: icon, tint: tint, title: title, subtitle: subtitle, info: info, infoIdentifier: infoIdentifier) { EmptyView() }
    }
}

#Preview {
    VStack(spacing: 24) {
        ScreenHeader(
            icon: "clock.arrow.circlepath",
            tint: Theme.Tile.emerald,
            title: "Activity Log",
            subtitle: "Everything Emerald Core cleaned, and when",
            info: "A longer explanation lives here."
        )
        ScreenHeader(icon: "power", tint: Theme.Tile.performance, title: "Startup Items")
    }
    .padding(32)
    .frame(width: 640)
    .emeraldBackdrop()
}
