import SwiftUI

// MARK: - ShredFileRow

/// A single file row in the shredder queue showing name, size, and removal button.
struct ShredFileRow: View {
    let file: ShredderViewModel.QueuedFile
    let totalSize: UInt64
    let onRemove: () -> Void
    let onReveal: () -> Void

    @State private var isHovered = false

    private var pct: Double {
        guard totalSize > 0 else { return 0 }
        return Double(file.size) / Double(totalSize) * 100.0
    }

    var body: some View {
        HStack(spacing: 12) {
            // File icon
            Image(systemName: ShredderView.fileIcon(for: file.path))
                .font(.title3)
                .foregroundStyle(.red.opacity(0.8))
                .frame(width: 28)

            // File info
            VStack(alignment: .leading, spacing: 3) {
                Text(file.name)
                    .font(.subheadline.bold())
                    .lineLimit(1)
                Text(file.path)
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
            }

            Spacer()

            // Size + percentage bar
            VStack(alignment: .trailing, spacing: 3) {
                Text(ShredderView.formatBytes(file.size))
                    .font(.subheadline.bold())

                HStack(spacing: 4) {
                    GeometryReader { geo in
                        RoundedRectangle(cornerRadius: 2)
                            .fill(Color.red.opacity(0.2))
                            .frame(width: geo.size.width)
                            .overlay(alignment: .leading) {
                                RoundedRectangle(cornerRadius: 2)
                                    .fill(Color.red.opacity(0.7))
                                    .frame(width: max(geo.size.width * CGFloat(pct / 100.0), 2))
                            }
                    }
                    .frame(width: 60, height: 6)

                    Text(String(format: "%.1f%%", pct))
                        .font(.caption2)
                        .foregroundStyle(Theme.textSecondary)
                        .frame(width: 42, alignment: .trailing)
                }
            }

            // Remove button
            Button {
                onRemove()
            } label: {
                Image(systemName: "xmark.circle.fill")
                    .font(.title3)
                    .foregroundStyle(Theme.textSecondary)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(format: String(localized: "shredder.row.remove.a11y"), file.name))
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(
            RoundedRectangle(cornerRadius: 8)
                .fill(isHovered ? Color.red.opacity(0.06) : Color.clear)
        )
        .onHover { isHovered = $0 }
        .contextMenu {
            Button { onReveal() } label: {
                Label(String(localized: "common.revealInFinder"), systemImage: "folder")
            }
            Button {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(file.path, forType: .string)
            } label: {
                Label(String(localized: "common.copyPath"), systemImage: "doc.on.doc")
            }
            Divider()
            Button(role: .destructive, action: onRemove) {
                Label(String(localized: "common.removeFromQueue"), systemImage: "xmark.circle")
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(
            "\(file.name), \(ShredderView.formatBytes(file.size)), "
            + "\(String(format: "%.1f percent", pct))"
        )
        .accessibilityHint("Use context menu for more options")
    }
}
