import SwiftUI

/// Reusable summary pill used across Files section views.
/// Displays an SF Symbol icon alongside a bold value and caption label
/// inside a rounded surface container.
struct SummaryPill: View {
    let label: String
    let value: String
    let icon: String
    var color: Color = Theme.files

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: icon)
                .font(.caption)
                .foregroundStyle(color)
            VStack(alignment: .leading, spacing: 1) {
                Text(value)
                    .font(Theme.Font.cardTitle)
                Text(label)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(Theme.surfaceSecondary.opacity(0.5))
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(label): \(value)")
        // Read as one sentence, drawn as two lines: the layout gate knows it by this name.
        .accessibilityIdentifier("summaryPill")
    }
}
