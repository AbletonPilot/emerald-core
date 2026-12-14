import SwiftUI
import EmeraldRustFFI

/// A card representing one group of duplicate files.
/// The "best" file is highlighted with a star; others are selectable for deletion.
///
/// Path / size / icon helpers live as static methods on
/// ``DuplicatesView`` so this card and ``DuplicateFileRow`` can share
/// the same formatting without importing a separate utility.
struct DuplicateGroupCard: View {
    let group: FfiDuplicateGroup
    let index: Int
    let isExpanded: Bool
    @Binding var selectedCandidateIds: Set<String>
    let onToggleExpand: () -> Void
    let onKeep: (String) -> Void

    private var logicalDuplicateSize: UInt64 { group.logicalWastedBytes }
    private var keeper: FfiDuplicateCandidate? {
        group.candidates.first { $0.candidateId == group.keeperCandidateId && $0.isKeeper }
    }
    private var bestFileName: String { keeper?.displayName ?? "Duplicate group" }

    var body: some View {
        VStack(spacing: 0) {
            cardHeader
            if isExpanded {
                Divider()
                    .padding(.horizontal)
                fileList
            }
        }
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.surfaceSecondary))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Color.primary.opacity(0.06), lineWidth: 1))
    }

    // MARK: - Header

    private var cardHeader: some View {
        Button(action: onToggleExpand) {
            HStack(spacing: 10) {
                Image(systemName: DuplicatesView.fileIcon(for: bestFileName))
                    .font(.title3)
                    .foregroundStyle(Theme.files)
                    .frame(width: 28)

                VStack(alignment: .leading, spacing: 2) {
                    Text(bestFileName)
                        .font(.subheadline.bold())
                        .lineLimit(1)
                    Text(String(format: String(localized: "duplicates.group.copies"), Int(group.fileCount), DuplicatesView.formatBytes(group.fileSize)))
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)
                }

                Spacer()

                // Logical duplicate bytes; physical capacity may be shared by
                // APFS clones and is disclosed separately by the parent view.
                Text(String(
                    format: String(localized: "duplicates.group.logicalSize"),
                    DuplicatesView.formatBytes(logicalDuplicateSize)
                ))
                    .font(.caption.bold())
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    // Space, not a risk: grey like every other figure.
                    .background(Capsule().fill(Theme.textPrimary.opacity(0.06)))
                    .foregroundStyle(Theme.textSecondary)

                // Selected count badge
                let groupSelected = group.candidates.filter { selectedCandidateIds.contains($0.candidateId) }.count
                if groupSelected > 0 {
                    Text("\(groupSelected)")
                        .font(.caption2.bold())
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Circle().fill(Color.blue.opacity(0.15)))
                        .foregroundStyle(.blue)
                }

                Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                    .font(.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(String(format: String(localized: "duplicates.group.a11y"), bestFileName, Int(group.fileCount), DuplicatesView.formatBytes(logicalDuplicateSize)))
        .accessibilityHint(String(localized: isExpanded ? "common.a11y.collapse" : "common.a11y.expand"))
    }

    // MARK: - File List

    private var fileList: some View {
        VStack(spacing: 0) {
            ForEach(group.candidates, id: \.candidateId) { candidate in
                let isBest = candidate.isKeeper
                DuplicateFileRow(
                    candidate: candidate,
                    fileSize: group.fileSize,
                    isBest: isBest,
                    isSelected: selectedCandidateIds.contains(candidate.candidateId),
                    onToggle: {
                        if DuplicatesViewModel.isMovable(candidate) {
                            if selectedCandidateIds.contains(candidate.candidateId) {
                                selectedCandidateIds.remove(candidate.candidateId)
                            } else {
                                selectedCandidateIds.insert(candidate.candidateId)
                            }
                        }
                    },
                    onKeep: { onKeep(candidate.candidateId) }
                )
                if candidate.candidateId != group.candidates.last?.candidateId {
                    Divider().padding(.leading, 44)
                }
            }
        }
        .padding(.vertical, 4)
    }
}
