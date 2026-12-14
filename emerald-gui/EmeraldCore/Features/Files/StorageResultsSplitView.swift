import SwiftUI
import EmeraldRustFFI

enum StorageResultsPane: Equatable {
    case map
    case list
}

enum StorageResultsLayout: Equatable {
    case normal
    case narrow(SpaceLensViewModel.ViewMode)

    var panes: [StorageResultsPane] {
        switch self {
        case .normal:
            return [.map, .list]
        case .narrow(.treemap):
            return [.map]
        case .narrow(.list):
            return [.list]
        }
    }
}

struct StorageResultsPresentation: Equatable {
    let selectedNodeIDs: Set<String>

    func selectedNodeIDs(in layout: StorageResultsLayout) -> Set<String> {
        selectedNodeIDs
    }
}

/// Responsive Storage workspace backed entirely by its parent's result,
/// selection, and highlight state. The narrow fallback changes only which
/// pane is visible; it does not create a second state owner.
struct StorageResultsSplitView: View {
    let entries: [FfiDiskUsageEntry]
    let totalSize: UInt64
    @Binding var highlightedNodeID: String?
    let selectedNodeIDs: Set<String>
    @Binding var viewMode: SpaceLensViewModel.ViewMode
    let onToggleSelection: (String) -> Void
    let onDrillDown: (FfiDiskUsageEntry) -> Void
    let onAction: (FfiDiskUsageEntry, StorageEntryContextAction) -> Void

    private var selection: StorageResultsPresentation {
        StorageResultsPresentation(selectedNodeIDs: selectedNodeIDs)
    }

    var body: some View {
        // Keep intrinsic measurement (including the wrapping sharing label) from
        // raising the containing window's minimum height. Panes use the space
        // remaining after the explanation and switch, rather than a fixed floor.
        GeometryReader { geometry in
            workspace(width: geometry.size.width)
                .frame(width: geometry.size.width, height: geometry.size.height, alignment: .topLeading)
        }
    }

    private func workspace(width: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if entries.contains(where: { $0.sharedContent != nil }) {
                Label(
                    String(localized: "storage.sharedExplanation",
                        defaultValue: "Shared files count once in the total. Folder sizes include shared files; map areas show their contribution. See List for all paths."),
                    systemImage: "link"
                )
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(Theme.Spacing.md)
                .accessibilityIdentifier("storage.sharing.summary")
            }
            // Measuring an AppKit split view with ViewThatFits gives it its
            // unconstrained ideal width and can replace its siblings while typing.
            // Use the same breakpoint, but pass the actual available width.
            if width >= 760 {
                normalWidthWorkspace
                    .frame(width: width)
            } else {
                narrowWorkspace
            }
        }
    }

    private var normalWidthWorkspace: some View {
        // HSplitView retained a window-wide AppKit minimum even inside the
        // bounded detail column, hiding the map's leading labels under Sidebar.
        HStack(spacing: 0) {
            TreemapView(
                entries: entries,
                totalSize: totalSize,
                hoveredNodeID: $highlightedNodeID,
                selectedNodeIDs: selection.selectedNodeIDs(in: .normal),
                onTap: handlePrimaryTap,
                onToggleSelection: onToggleSelection,
                onAction: onAction
            )
            .padding(Theme.Spacing.md)
            .frame(minWidth: 380, maxWidth: .infinity, maxHeight: .infinity)

            Divider()

            StorageEntryList(
                entries: entries,
                totalSize: totalSize,
                highlightedNodeID: $highlightedNodeID,
                selectedNodeIDs: selection.selectedNodeIDs(in: .normal),
                onToggleSelection: onToggleSelection,
                onDrillDown: onDrillDown,
                onAction: onAction
            )
            .frame(minWidth: 340, maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var narrowWorkspace: some View {
        VStack(spacing: 0) {
            HStack(spacing: 2) {
                ForEach(SpaceLensViewModel.ViewMode.allCases) { mode in
                    Button { viewMode = mode } label: {
                        Label(mode.displayName, systemImage: mode.icon)
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 6)
                            .contentShape(Rectangle())
                    }
                        .buttonStyle(.plain)
                        .background(
                            viewMode == mode ? Theme.surfacePrimary : Color.clear,
                            in: RoundedRectangle(cornerRadius: 6)
                        )
                        .accessibilityIdentifier(mode.storageAccessibilityIdentifier)
                        .accessibilityValue(
                            viewMode == mode
                                ? String(localized: "storage.entry.accessibility.selected")
                                : String(localized: "storage.entry.accessibility.notSelected")
                        )
                }
            }
            .padding(3)
            .background(Theme.surfaceSecondary, in: RoundedRectangle(cornerRadius: 8))
            .padding(.horizontal, Theme.Spacing.md)
            .padding(.vertical, Theme.Spacing.sm)

            switch viewMode {
            case .treemap:
                TreemapView(
                    entries: entries,
                    totalSize: totalSize,
                    hoveredNodeID: $highlightedNodeID,
                    selectedNodeIDs: selection.selectedNodeIDs(in: .narrow(.treemap)),
                    onTap: handlePrimaryTap,
                    onToggleSelection: onToggleSelection,
                    onAction: onAction
                )
                .padding(Theme.Spacing.md)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            case .list:
                StorageEntryList(
                    entries: entries,
                    totalSize: totalSize,
                    highlightedNodeID: $highlightedNodeID,
                    selectedNodeIDs: selection.selectedNodeIDs(in: .narrow(.list)),
                    onToggleSelection: onToggleSelection,
                    onDrillDown: onDrillDown,
                    onAction: onAction
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private func handlePrimaryTap(_ entry: FfiDiskUsageEntry) {
        if entry.kind == .folder {
            onDrillDown(entry)
        } else {
            highlightedNodeID = entry.nodeId
        }
    }
}

private extension SpaceLensViewModel.ViewMode {
    var storageAccessibilityIdentifier: String {
        switch self {
        case .treemap: "storage.view.map"
        case .list: "storage.view.list"
        }
    }
}

struct StorageEntryList: View {
    let entries: [FfiDiskUsageEntry]
    let totalSize: UInt64
    @Binding var highlightedNodeID: String?
    let selectedNodeIDs: Set<String>
    let onToggleSelection: (String) -> Void
    let onDrillDown: (FfiDiskUsageEntry) -> Void
    let onAction: (FfiDiskUsageEntry, StorageEntryContextAction) -> Void

    var body: some View {
        ScrollView {
            LazyVStack(spacing: 2) {
                ForEach(entries, id: \.nodeId) { entry in
                    FolderRow(
                        entry: entry,
                        parentSize: totalSize,
                        isHighlighted: highlightedNodeID == entry.nodeId,
                        isSelected: selectedNodeIDs.contains(entry.nodeId),
                        onHighlight: { highlightedNodeID = $0 },
                        onToggleSelection: { onToggleSelection(entry.nodeId) },
                        onDrillDown: { onDrillDown(entry) },
                        onAction: { onAction(entry, $0) }
                    )
                }
            }
            .padding(Theme.Spacing.sm)
        }
        .background(Theme.surfaceSecondary.opacity(0.35))
        .accessibilityIdentifier("storage.list")
    }
}
