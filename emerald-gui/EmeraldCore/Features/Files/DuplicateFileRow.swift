import SwiftUI
import EmeraldRustFFI

/// A single file row within a duplicate group.
/// The kept copy shows a star and cannot be selected; any other copy can become the kept one.
struct DuplicateFileRow: View {
    let candidate: FfiDuplicateCandidate
    let fileSize: UInt64
    let isBest: Bool
    let isSelected: Bool
    let onToggle: () -> Void
    let onKeep: () -> Void

    @State private var isHovered = false

    // MARK: - Extracted Subviews

    private var leadingIcon: some View {
        Group {
            if isBest {
                Image(systemName: "star.fill")
                    .font(.body)
                    .foregroundStyle(.yellow)
                    .frame(width: 24)
            } else if candidate.protected {
                Image(systemName: "lock.fill")
                    .font(.body)
                    .foregroundStyle(.secondary)
                    .frame(width: 24)
                    .help(protectionDetail)
            } else {
                Button(action: onToggle) {
                    Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                        .font(.body)
                        .foregroundStyle(isSelected ? .red : .secondary)
                }
                .buttonStyle(.plain)
                .frame(width: 24)
                .accessibilityLabel(String(localized: isSelected ? "duplicates.a11y.deselect" : "duplicates.a11y.select"))
            }
        }
    }

    private var fileInfo: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 4) {
                Text(candidate.displayName)
                    .font(.subheadline)
                    .lineLimit(1)
                if candidate.protected {
                    Text(String(localized: candidate.appManaged ? "duplicates.protected.app" : "duplicates.protected.git"))
                        .font(.system(size: 9, weight: .bold))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(Capsule().fill(Theme.warning.opacity(0.15)))
                        .foregroundStyle(Theme.warning)
                        .help(protectionDetail)
                }
                if isBest {
                    Text(String(localized: "duplicates.keepBadge"))
                        .font(.system(size: 9, weight: .bold))
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(Capsule().fill(Color.green.opacity(0.15)))
                        .foregroundStyle(.green)
                }
            }
            Text(folderLabel)
                .font(.caption2)
                .foregroundStyle(.tertiary)
                .lineLimit(1)
        }
    }

    private var rowBackground: some View {
        RoundedRectangle(cornerRadius: 6)
            .fill(
                isBest
                ? Color.green.opacity(0.04)
                : (isSelected ? Color.red.opacity(0.06) : (isHovered ? Theme.surfaceSecondary.opacity(0.5) : Color.clear))
            )
    }

    /// Why a copy can't be chosen: an app uses it, or it belongs to a Git project.
    private var protectionDetail: String {
        String(localized: candidate.appManaged ? "duplicates.protected.app.detail" : "duplicates.protected.git.detail")
    }

    /// The selected folder's label and the folders below it, so copies with one name can be told apart.
    private var folderLabel: String {
        candidate.relativeLocation.isEmpty
            ? candidate.locationLabel : candidate.locationLabel + "/" + candidate.relativeLocation
    }

    private var accessibilityLabelText: String {
        let role = String(localized: isBest ? "duplicates.a11y.role.keeper"
            : (isSelected ? "duplicates.a11y.role.selected" : "duplicates.a11y.role.copy"))
        let protection = candidate.protected ? ", " + String(localized: "duplicates.protected.git") : ""
        return "\(candidate.displayName), \(folderLabel), \(fileSize.formattedBytes), \(role)\(protection)"
    }

    private var accessibilityHintText: String {
        if candidate.protected && !isBest { return String(localized: "duplicates.protected.git.detail") }
        return String(localized: isBest ? "duplicates.a11y.hint.keeper" : "duplicates.a11y.hint.toggle")
    }

    // MARK: - Body

    var body: some View {
        HStack(spacing: 10) {
            HStack(spacing: 10) {
                leadingIcon

                Image(systemName: DuplicatesView.fileIcon(for: candidate.displayName))
                    .font(.caption)
                    .foregroundStyle(isBest ? Theme.files : .secondary)
                    .frame(width: 16)

                fileInfo

                Spacer()

                Text(fileSize.formattedBytes)
                    .font(.subheadline.bold())
                    .frame(width: 80, alignment: .trailing)
            }
            .accessibilityElement(children: .combine)
            .accessibilityLabel(accessibilityLabelText)
            .accessibilityHint(accessibilityHintText)

            // Outside the combined element so VoiceOver and keyboard users reach it on its own.
            // Nothing to choose among files an app uses: all of them stay.
            if !isBest && !candidate.appManaged {
                Button(String(localized: "duplicates.keeper.choose"), action: onKeep)
                    .buttonStyle(.borderless)
                    .secondaryButtonLabel()
                    .font(.caption)
                    .accessibilityLabel(String(format: String(localized: "duplicates.keeper.choose.a11y"), candidate.displayName))
                    .accessibilityIdentifier("duplicates.keep.\(candidate.candidateId)")
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(rowBackground)
        .onHover { isHovered = $0 }
    }
}
