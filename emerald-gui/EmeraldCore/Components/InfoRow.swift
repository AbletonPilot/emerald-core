import SwiftUI

/// Reusable information row used across Files section views: the icon and the title; the
/// description is in the tooltip and read by VoiceOver, not printed under every row.
struct InfoRow: View {
    let icon: String
    let color: Color
    let title: String
    let description: String

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: icon)
                .font(.title3)
                .foregroundStyle(color)
                .frame(width: 32)
            Text(title)
                .font(Theme.Font.cardTitle)
        }
        .help(description)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(title): \(description)")
        .accessibilityIdentifier("infoRow")
    }
}
