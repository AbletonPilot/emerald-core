import SwiftUI
import EmeraldRustFFI

// MARK: - CloudFileRow

/// A single cloud file row showing name, size, age, and eviction toggle.
struct CloudFileRow: View {
    let file: FfiCloudFile
    let isICloud: Bool
    let isSelected: Bool
    let onToggle: () -> Void

    @State private var isHovered = false

    // MARK: - Subviews

    private var checkboxView: some View {
        Group {
            if isICloud && file.isEvictable {
                Button {
                    onToggle()
                } label: {
                    Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                        .font(.title3)
                        .foregroundStyle(isSelected ? .blue : .secondary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isSelected ? "Deselect" : "Select for eviction")
            } else {
                Image(systemName: "minus.circle")
                    .font(.title3)
                    .foregroundStyle(.tertiary)
                    .frame(width: 24)
            }
        }
    }

    private var fileInfoView: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(CloudCleanupView.fileName(for: file.path))
                .font(.subheadline)
                .lineLimit(1)
            Text(file.path)
                .font(.caption2)
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        }
    }

    @ViewBuilder
    private var ageBadge: some View {
        if file.ageDays > 0 {
            let isVeryOld = file.ageDays > 365
            Text("\(file.ageDays)d")
                .font(.caption2.bold())
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(isVeryOld ? Color.red.opacity(0.1) : Color.orange.opacity(0.1))
                .foregroundStyle(isVeryOld ? .red : .orange)
                .clipShape(Capsule())
        }
    }

    private var rowBackground: some View {
        RoundedRectangle(cornerRadius: 6)
            .fill(
                isSelected
                ? Color.blue.opacity(0.08)
                : (isHovered ? Theme.surfaceSecondary.opacity(0.5) : Color.clear)
            )
    }

    private var rowContextMenu: some View {
        Group {
            Button {
                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: file.path)])
            } label: {
                Label(String(localized: "common.revealInFinder"), systemImage: "folder")
            }
            Button {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(file.path, forType: .string)
            } label: {
                Label(String(localized: "common.copyPath"), systemImage: "doc.on.doc")
            }
        }
    }

    private var accessibilityLabelText: String {
        "\(CloudCleanupView.fileName(for: file.path)), "
        + "\(file.size.formattedBytes), "
        + "\(file.ageDays) days old"
        + (file.isEvictable ? ", evictable" : "")
    }

    private var accessibilityHintText: String {
        isICloud && file.isEvictable
        ? "Double-tap to \(isSelected ? "deselect" : "select") for eviction"
        : "Use context menu for more options"
    }

    // MARK: - Body

    var body: some View {
        HStack(spacing: 10) {
            checkboxView

            Image(systemName: CloudCleanupView.fileIcon(for: file.path))
                .font(.body)
                .foregroundStyle(isICloud ? .blue.opacity(0.8) : .secondary)
                .frame(width: 20)

            fileInfoView

            Spacer()

            ageBadge

            Text(file.size.formattedBytes)
                .font(.subheadline.bold())
                .frame(width: 80, alignment: .trailing)

            if file.isEvictable {
                Image(systemName: "arrow.uturn.down.circle.fill")
                    .font(.caption)
                    .foregroundStyle(.blue)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(rowBackground)
        .onHover { isHovered = $0 }
        .contextMenu { rowContextMenu }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(accessibilityLabelText)
        .accessibilityHint(accessibilityHintText)
    }
}
