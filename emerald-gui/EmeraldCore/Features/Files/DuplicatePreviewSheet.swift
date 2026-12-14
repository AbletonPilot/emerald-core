import SwiftUI
import EmeraldRustFFI

/// One row in the preview list shown before deletion is confirmed.
struct SelectedDuplicateFile: Identifiable, Hashable {
    let candidateId: String
    let displayName: String
    let locationLabel: String
    let size: UInt64

    var id: String { candidateId }
}

/// Pre-deletion preview sheet — shows every file selected for the
/// core-authorized deletion mode so the user can spot-check before committing. Replaces the
/// terse confirmation dialog with a scrollable list (path + size, with
/// Reveal in Finder per row) so deletion is auditable.
struct DuplicatePreviewSheet: View {
    let files: [SelectedDuplicateFile]
    let totalBytes: UInt64
    let actionTitle: String
    let actionIcon: String
    let warning: String
    let title: String
    let subtitle: String
    let confirmationIdentifier: String
    let onCancel: () -> Void
    let onConfirm: () -> Void

    /// Purge's size line, in the words of the mode: a move to the Trash frees nothing yet.
    static func sizeLine(_ bytes: UInt64, mode: FfiDeletionMode) -> String {
        RemovalSizeLine.text(toTrash: mode == .trash ? bytes : nil, deleted: mode == .trash ? nil : bytes)
    }

    var mode: FfiDeletionMode = .trash

    init(
        files: [SelectedDuplicateFile],
        totalBytes: UInt64,
        actionTitle: String,
        mode: FfiDeletionMode = .trash,
        actionIcon: String,
        warning: String,
        title: String = String(localized: "duplicates.preview.title"),
        subtitle: String? = nil,
        confirmationIdentifier: String = "task4-duplicates-confirm-trash",
        onCancel: @escaping () -> Void,
        onConfirm: @escaping () -> Void
    ) {
        self.mode = mode
        self.files = files
        self.totalBytes = totalBytes
        self.actionTitle = actionTitle
        self.actionIcon = actionIcon
        self.warning = warning
        self.title = title
        self.subtitle = subtitle ?? String(
            format: String(localized: "duplicates.preview.subtitle"),
            files.count,
            DuplicatesView.formatBytes(totalBytes)
        )
        self.confirmationIdentifier = confirmationIdentifier
        self.onCancel = onCancel
        self.onConfirm = onConfirm
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            fileList
            Divider()
            footer
        }
        .background(Theme.surfacePrimary)
    }

    // MARK: - Header

    private var header: some View {
        HStack(spacing: 12) {
            Image(systemName: actionIcon)
                .font(.title2)
                .foregroundStyle(.red)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.headline)
                Text(subtitle)
                    .font(.subheadline)
                    .foregroundStyle(Theme.textSecondary)
            }
            Spacer()
        }
        .padding()
    }

    // MARK: - File List

    private var fileList: some View {
        List(files) { file in
            HStack(spacing: 10) {
                Image(systemName: DuplicatesView.fileIcon(for: file.displayName))
                    .font(.body)
                    .foregroundStyle(Theme.files)
                    .frame(width: 22)
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 2) {
                    Text(file.displayName)
                        .font(.subheadline)
                        .lineLimit(1)
                    Text(file.locationLabel)
                        .font(.caption2)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }

                Spacer()

                Text(file.size.formattedBytes)
                    .font(.subheadline.bold())
                    .monospacedDigit()
                    .frame(width: 80, alignment: .trailing)
            }
            .padding(.vertical, 2)
        }
        .listStyle(.inset)
    }

    // MARK: - Footer

    private var footer: some View {
        HStack {
            VStack(alignment: .leading, spacing: 2) {
                Text(Self.sizeLine(totalBytes, mode: mode))
                    .font(Theme.Font.body.weight(.semibold))
                    .monospacedDigit()
                    .accessibilityIdentifier("\(confirmationIdentifier).size")
                Text(warning)
                    .font(.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            .fixedSize(horizontal: false, vertical: true)

            Spacer()

            Button(String(localized: "Cancel"), role: .cancel, action: onCancel)
                .keyboardShortcut(.cancelAction)

            ConfirmDestructiveButton(identifier: confirmationIdentifier, isDisabled: files.isEmpty, action: onConfirm) {
                Label(actionTitle, systemImage: actionIcon)
            }
        }
        .padding()
    }
}
