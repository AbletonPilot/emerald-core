import SwiftUI
import EmeraldRustFFI

/// A single row displaying an extension with category badge and remove action.
///
/// Extracted from ``ExtensionsView`` to keep the parent under the 800L file cap.
struct ExtensionRow: View {
    let extension_: FfiExtensionInfo
    let state: ExtensionsView.RemoveState
    let onRemove: () -> Void

    @State private var isHovered = false

    var body: some View {
        HStack(spacing: Theme.Spacing.md) {
            categoryIcon
            extensionInfo
            Spacer()
            systemBadge
            removeAction
        }
        .padding(Theme.Spacing.md)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .fill(isHovered ? Theme.surfaceSecondary : Color.clear)
        )
        .onHover { isHovered = $0 }
        .contextMenu { contextMenuItems }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(extension_.name), \(extension_.category), \(sizeDescription)")
    }

    // MARK: - Category Icon

    private var categoryIcon: some View {
        let tab = ExtensionsView.CategoryTab.from(ffiCategory: extension_.category)
        return Image(systemName: tab.icon)
            .font(.system(size: 20))
            .foregroundStyle(tab.color)
            .frame(width: 36, height: 36)
            .background(
                RoundedRectangle(cornerRadius: 8)
                    .fill(tab.color.opacity(0.12))
            )
    }

    // MARK: - Extension Info

    private var extensionInfo: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(extension_.name)
                .font(Theme.Font.cardTitle)
                .lineLimit(1)
            HStack(spacing: Theme.Spacing.sm) {
                if !extension_.version.isEmpty {
                    Text("v\(extension_.version)")
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textTertiary)
                }
                Text(extension_.category)
                    .font(Theme.Font.caption)
                    .foregroundStyle(categoryTabColor)
                Text(sizeDescription)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textTertiary)
            }
            if !extension_.bundleId.isEmpty {
                Text(extension_.bundleId)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textTertiary)
                    .lineLimit(1)
            }
        }
    }

    private var categoryTabColor: Color {
        ExtensionsView.CategoryTab.from(ffiCategory: extension_.category).color
    }

    private var sizeDescription: String {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        return formatter.string(fromByteCount: Int64(extension_.size))
    }

    // MARK: - System Badge

    @ViewBuilder
    private var systemBadge: some View {
        if extension_.isSystem {
            Text(String(localized: "extensions.badge.system"))
                .font(Theme.Font.caption)
                .foregroundStyle(.white)
                .padding(.horizontal, 8)
                .padding(.vertical, 3)
                .background(Capsule().fill(Theme.textTertiary))
        }
    }

    // MARK: - Remove Action

    @ViewBuilder
    private var removeAction: some View {
        switch state {
        case .idle:
            if !extension_.isSystem {
                Button {
                    onRemove()
                } label: {
                    Image(systemName: "trash")
                        .font(.system(size: 14))
                        .foregroundStyle(Theme.danger)
                }
                .buttonStyle(.plain)
                .help(String(localized: "extensions.row.remove.help"))
            }
        case .removing:
            ProgressView()
                .controlSize(.small)
        case .removed:
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(Theme.success)
        case .failed(let msg):
            Image(systemName: "xmark.circle.fill")
                .foregroundStyle(Theme.danger)
                .help(msg)
        }
    }

    // MARK: - Context Menu

    @ViewBuilder
    private var contextMenuItems: some View {
        if !extension_.bundleId.isEmpty {
            Button {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(extension_.bundleId, forType: .string)
            } label: {
                Label(String(localized: "extensions.row.copyBundleId"), systemImage: "doc.on.doc")
            }
        }

        Button {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(extension_.path, forType: .string)
        } label: {
            Label(String(localized: "extensions.row.copyPath"), systemImage: "link")
        }

        Button {
            NSWorkspace.shared.selectFile(extension_.path, inFileViewerRootedAtPath: "")
        } label: {
            Label(String(localized: "extensions.row.revealInFinder"), systemImage: "folder")
        }

        if !extension_.isSystem {
            Divider()
            Button(role: .destructive) {
                onRemove()
            } label: {
                Label(String(localized: "Remove"), systemImage: "trash")
            }
        }
    }
}
