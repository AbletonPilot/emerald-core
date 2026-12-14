import SwiftUI
import EmeraldRustFFI

extension FfiDiskUsageEntry {
    /// Folder-local logical contents; the additive scan/map contribution remains `size`.
    var storageContentSize: UInt64 { sharedContent?.contentSize ?? size }
}

enum StorageEntryContextAction: CaseIterable, Equatable {
    case quickLook
    case revealInFinder
    case exclude

    var title: String {
        switch self {
        case .quickLook:
            return String(localized: "storage.action.quickLook", defaultValue: "Quick Look")
        case .revealInFinder:
            return String(localized: "storage.action.reveal", defaultValue: "Reveal in Finder")
        case .exclude:
            return String(localized: "storage.action.exclude", defaultValue: "Exclude")
        }
    }

    var icon: String {
        switch self {
        case .quickLook: return "eye"
        case .revealInFinder: return "folder"
        case .exclude: return "minus.circle"
        }
    }
}

/// Routes every entry interaction back to the one selection and highlight
/// source owned by `SpaceLensViewModel`.
struct StorageEntryInteraction {
    let entry: FfiDiskUsageEntry
    let onToggleSelection: (String) -> Void
    let onDrillDown: (FfiDiskUsageEntry) -> Void
    let onHighlight: (String?) -> Void

    func activateSelectionControl() {
        guard entry.removable else { return }
        onToggleSelection(entry.nodeId)
    }

    func activatePrimarySurface() {
        if entry.kind == .folder {
            onDrillDown(entry)
        } else {
            onHighlight(entry.nodeId)
        }
    }

    func highlightChanged(_ isHighlighted: Bool) {
        onHighlight(isHighlighted ? entry.nodeId : nil)
    }

    func keyboardFocusChanged(_ isFocused: Bool) {
        highlightChanged(isFocused)
    }
}

private struct StorageFocusReporter: ViewModifier {
    let onFocusChange: (Bool) -> Void
    @FocusState private var isFocused: Bool

    func body(content: Content) -> some View {
        content
            .focused($isFocused)
            .onChange(of: isFocused) { _, focused in
                onFocusChange(focused)
            }
    }
}

private extension View {
    func reportingStorageFocus(_ onFocusChange: @escaping (Bool) -> Void) -> some View {
        modifier(StorageFocusReporter(onFocusChange: onFocusChange))
    }
}

// MARK: - TreemapView

/// Interactive treemap visualization using the squarified treemap algorithm.
///
/// Renders entries as proportionally sized colored rectangles.
/// Supports hover highlighting, tap-to-drill-down, and context menus.
struct TreemapView: View {
    let entries: [FfiDiskUsageEntry]
    let totalSize: UInt64
    @Binding var hoveredNodeID: String?
    let selectedNodeIDs: Set<String>
    let onTap: (FfiDiskUsageEntry) -> Void
    let onToggleSelection: (String) -> Void
    let onAction: (FfiDiskUsageEntry, StorageEntryContextAction) -> Void
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    static let cellColors: [Color] = [
        Color("Treemap1"),  // blue
        Color("Treemap2"),  // green
        Color("Treemap3"),  // orange
        Color("Treemap4"),  // purple
        Color("Treemap5"),  // rose
        Color("Treemap6"),  // teal
        Color("Treemap7"),  // yellow
        Color("Treemap8"),  // lavender
    ]

    var body: some View {
        GeometryReader { geometry in
            let items = TreemapLayout.compute(
                entries: entries,
                in: CGRect(origin: .zero, size: geometry.size)
            )
            ZStack(alignment: .topLeading) {
                ForEach(Array(items.enumerated()), id: \.element.entry.nodeId) { index, item in
                    let interaction = StorageEntryInteraction(
                        entry: item.entry,
                        onToggleSelection: onToggleSelection,
                        onDrillDown: onTap,
                        onHighlight: { hoveredNodeID = $0 }
                    )
                    TreemapCell(
                        entry: item.entry,
                        rect: item.rect,
                        color: Self.cellColors[index % Self.cellColors.count],
                        totalSize: totalSize,
                        isHovered: hoveredNodeID == item.entry.nodeId,
                        isSelected: selectedNodeIDs.contains(item.entry.nodeId),
                        onPrimaryAction: interaction.activatePrimarySurface,
                        onToggleSelection: interaction.activateSelectionControl,
                        onKeyboardFocusChange: interaction.keyboardFocusChanged
                    )
                    .onHover { hovering in
                        interaction.highlightChanged(hovering)
                    }
                    .contextMenu {
                        if item.entry.removable {
                            Button(StorageRowPresentation(entry: item.entry).selectionLabel(
                                isSelected: selectedNodeIDs.contains(item.entry.nodeId)
                            ), action: interaction.activateSelectionControl)
                            Divider()
                        }
                        ForEach(StorageEntryContextAction.allCases, id: \.self) { action in
                            if action != .quickLook || item.entry.kind == .file {
                                Button { onAction(item.entry, action) } label: {
                                    Label(action.title, systemImage: action.icon)
                                }
                            }
                        }
                    }
                }
            }
            .frame(width: geometry.size.width, height: geometry.size.height, alignment: .topLeading)
        }
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .transaction { transaction in
            if reduceMotion {
                transaction.animation = nil
            }
        }
    }
}

// MARK: - TreemapCell

/// A single colored rectangle in the treemap with adaptive text overlay.
struct TreemapCell: View {
    let entry: FfiDiskUsageEntry
    let rect: CGRect
    let color: Color
    let totalSize: UInt64
    let isHovered: Bool
    var isSelected = false
    var onPrimaryAction: () -> Void = {}
    var onToggleSelection: () -> Void = {}
    var onKeyboardFocusChange: (Bool) -> Void = { _ in }

    @Environment(\.emeraldReduceMotion) private var reduceMotion

    private var name: String { entry.displayName }
    private var sizeText: String { SpaceLensView.formatBytes(entry.storageContentSize) }
    private var pct: String {
        String(format: "%.1f%%", SpaceLensView.percentage(of: entry.size, in: totalSize))
    }
    private var presentation: StorageRowPresentation { StorageRowPresentation(entry: entry) }

    var body: some View {
        ZStack(alignment: .topLeading) {
            Button(action: onPrimaryAction) {
                ZStack(alignment: .topLeading) {
                    RoundedRectangle(cornerRadius: 4)
                        .fill(color)
                        .overlay(
                            RoundedRectangle(cornerRadius: 4)
                                .stroke(
                                    isSelected ? Color.black : (isHovered ? Color.black.opacity(0.7) : Color.black.opacity(0.15)),
                                    style: StrokeStyle(
                                        lineWidth: isSelected ? 3 : (isHovered ? 2 : 1),
                                        dash: isSelected ? [5, 3] : []
                                    )
                                )
                        )

                    // Adaptive text: show more detail in larger cells.
                    if rect.width > 60 && rect.height > 40 {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(name)
                                .font(.caption.bold())
                                .foregroundStyle(.black)
                                .lineLimit(1)
                            if rect.width > 80 && rect.height > 55 {
                                Text(sizeText)
                                    .font(.caption2)
                                    .foregroundStyle(.black)
                            }
                            if rect.width > 100 && rect.height > 70 {
                                Text(pct)
                                    .font(.caption2)
                                .foregroundStyle(.black)
                            }
                        }
                        .padding(6)
                    }
                }
            }
            .buttonStyle(.plain)
            .reportingStorageFocus(onKeyboardFocusChange)
            .accessibilityIdentifier("storage.map.item")
            .accessibilityLabel(presentation.accessibilityLabel)
            .accessibilityValue(presentation.accessibilityValue(isSelected: isSelected))
            .accessibilityHint(presentation.showsSelectionControl
                ? String(localized: "storage.map.selectionHint") : presentation.accessibilityHint)
            .accessibilityActions {
                if presentation.showsSelectionControl {
                    Button(presentation.selectionLabel(isSelected: isSelected), action: onToggleSelection)
                }
            }
            .help(presentation.helpText ?? presentation.accessibilityLabel)
        }
        .frame(width: max(rect.width, 0), height: max(rect.height, 0))
        .clipped()
        .offset(x: rect.minX, y: rect.minY)
        .shadow(color: isHovered ? .black.opacity(0.3) : .clear, radius: 4)
        .motionAwareAnimation(.easeInOut(duration: 0.15), value: isHovered)
    }
}

// MARK: - TreemapLayout

/// Squarified treemap layout algorithm.
///
/// Takes a list of entries with sizes and computes the optimal rectangular layout
/// where each rectangle's area is proportional to its entry's size.
/// Uses the Bruls-Huizing-van Wijk squarified treemap algorithm for aesthetic aspect ratios.
enum TreemapLayout {
    struct LayoutItem {
        let entry: FfiDiskUsageEntry
        let rect: CGRect
    }

    /// Compute the treemap layout for the given entries within the bounding rectangle.
    static func compute(entries: [FfiDiskUsageEntry], in bounds: CGRect) -> [LayoutItem] {
        guard !entries.isEmpty else { return [] }

        let totalSize = entries.reduce(UInt64(0)) { $0 + $1.size }
        guard totalSize > 0, bounds.width > 0, bounds.height > 0 else { return [] }

        let totalArea = Double(bounds.width) * Double(bounds.height)
        let items: [(entry: FfiDiskUsageEntry, area: Double)] = entries
            // Shared aliases stay in the list; they have no additional map area.
            .filter { $0.size > 0 || $0.sharedContent == nil }
            .sorted { $0.size > $1.size }
            .map { ($0, Double($0.size) / Double(totalSize) * totalArea) }

        var result: [LayoutItem] = []
        squarify(items: items, in: bounds, result: &result)
        return result
    }

    private static func squarify(
        items: [(entry: FfiDiskUsageEntry, area: Double)],
        in bounds: CGRect,
        result: inout [LayoutItem]
    ) {
        guard !items.isEmpty else { return }
        guard bounds.width > 0, bounds.height > 0 else { return }

        if items.count == 1 {
            result.append(LayoutItem(entry: items[0].entry, rect: bounds))
            return
        }

        let isVertical = bounds.width >= bounds.height
        let sideLength = isVertical ? Double(bounds.height) : Double(bounds.width)
        guard sideLength > 0 else { return }

        var currentRow: [(entry: FfiDiskUsageEntry, area: Double)] = []
        var remaining = items

        while !remaining.isEmpty {
            let next = remaining[0]
            let testRow = currentRow + [next]

            if currentRow.isEmpty ||
               worstAspect(testRow, sideLength: sideLength) <= worstAspect(currentRow, sideLength: sideLength) {
                currentRow.append(next)
                remaining.removeFirst()
            } else {
                break
            }
        }

        // Layout the committed row
        let rowArea = currentRow.reduce(0.0) { $0 + $1.area }
        let rowThickness = sideLength > 0 ? rowArea / sideLength : 0

        var offset: Double = 0
        for item in currentRow {
            let itemLength = rowThickness > 0 ? item.area / rowThickness : 0
            let cellRect: CGRect
            if isVertical {
                cellRect = CGRect(
                    x: Double(bounds.minX),
                    y: Double(bounds.minY) + offset,
                    width: rowThickness,
                    height: itemLength
                )
            } else {
                cellRect = CGRect(
                    x: Double(bounds.minX) + offset,
                    y: Double(bounds.minY),
                    width: itemLength,
                    height: rowThickness
                )
            }
            result.append(LayoutItem(entry: item.entry, rect: cellRect))
            offset += itemLength
        }

        // Recursively layout remaining items in the leftover space
        if !remaining.isEmpty {
            let remainingBounds: CGRect
            if isVertical {
                remainingBounds = CGRect(
                    x: Double(bounds.minX) + rowThickness,
                    y: Double(bounds.minY),
                    width: max(Double(bounds.width) - rowThickness, 0),
                    height: Double(bounds.height)
                )
            } else {
                remainingBounds = CGRect(
                    x: Double(bounds.minX),
                    y: Double(bounds.minY) + rowThickness,
                    width: Double(bounds.width),
                    height: max(Double(bounds.height) - rowThickness, 0)
                )
            }
            squarify(items: remaining, in: remainingBounds, result: &result)
        }
    }

    /// Calculate the worst (largest) aspect ratio among all items in a candidate row.
    static func worstAspect(
        _ row: [(entry: FfiDiskUsageEntry, area: Double)],
        sideLength: Double
    ) -> Double {
        let totalArea = row.reduce(0.0) { $0 + $1.area }
        guard totalArea > 0, sideLength > 0 else { return Double.infinity }

        let rowWidth = totalArea / sideLength
        guard rowWidth > 0 else { return Double.infinity }

        var worst: Double = 0
        for item in row {
            let h = item.area / rowWidth
            guard h > 0 else { continue }
            let aspect = max(rowWidth / h, h / rowWidth)
            worst = max(worst, aspect)
        }
        return worst
    }
}

// MARK: - FolderRow

struct StorageRowPresentation: Equatable {
    let showsSelectionControl: Bool
    let protectionReason: String

    var visibleProtectionReason: String? {
        showsSelectionControl ? nil : protectionReason
    }

    /// The row shows one short word; the full reason is its tooltip.
    var protectionBadge: String? {
        showsSelectionControl ? nil : String(localized: "storage.protected.short")
    }

    /// "1,234", or "129K" once a full number would crowd the row.
    static func compactCount(_ count: UInt64) -> String {
        count < 10_000 ? SpaceLensViewModel.formatCount(count)
            : Int(clamping: count).formatted(.number.notation(.compactName))
    }

    var sharingLabel: String? {
        entry.sharedContent == nil ? nil
            : String(localized: "storage.sharedFiles", defaultValue: "Shared files")
    }
    var contributionLabel: String? {
        guard entry.sharedContent != nil else { return nil }
        return String(
            format: String(localized: "storage.sharedContribution", defaultValue: "Counted in total: %@"),
            entry.size.formattedBytes
        )
    }
    var helpText: String? {
        let parts = [visibleProtectionReason, sharingLabel, contributionLabel].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: ". ")
    }
    var accessibilityReason: String? { visibleProtectionReason }
    var accessibilityLabel: String {
        String(
            format: String(
                localized: "storage.entry.accessibility.label",
                defaultValue: "%1$@, %2$@, category %3$@"
            ),
            entry.displayName,
            entry.storageContentSize.formattedBytes,
            entry.category.storageTitle
        )
    }
    var accessibilityHint: String {
        [actionHint, sharingLabel, contributionLabel].compactMap { $0 }.joined(separator: ". ")
    }
    private var actionHint: String {
        guard showsSelectionControl else {
            return String(
                format: String(
                    localized: "storage.entry.accessibility.protectedHint",
                    defaultValue: "Protected and unavailable. %@."
                ),
                protectionReason
            )
        }
        return String(
            localized: entry.kind == .folder
                ? "storage.entry.accessibility.folderHint"
                : "storage.entry.accessibility.fileHint"
        )
    }

    func accessibilityValue(isSelected: Bool) -> String {
        guard showsSelectionControl else {
            return String(
                format: String(
                    localized: "storage.entry.accessibility.protected",
                    defaultValue: "Protected: %@"
                ),
                protectionReason
            )
        }
        return isSelected
            ? String(localized: "storage.entry.accessibility.selected", defaultValue: "Selected")
            : String(localized: "storage.entry.accessibility.notSelected", defaultValue: "Not selected")
    }
    var selectionAccessibilityLabel: String? {
        showsSelectionControl
            ? String(localized: "storage.select", defaultValue: "Select")
            : nil
    }

    func selectionLabel(isSelected: Bool) -> String {
        let action = isSelected ? String(localized: "storage.deselect") : String(localized: "storage.select")
        return "\(action): \(entry.displayName), \(entry.storageContentSize.formattedBytes), \(entry.locationLabel)"
    }

    private let entry: FfiDiskUsageEntry

    init(entry: FfiDiskUsageEntry) {
        self.entry = entry
        showsSelectionControl = entry.removable
        protectionReason = entry.removable
            ? ""
            : String(localized: "storage.protected.reason", defaultValue: "Protected by Storage safety policy")
    }
}

/// One synchronized Storage list row. Selection, highlight, and actions are
/// supplied by the parent workspace; the row owns hover appearance only.
struct FolderRow: View {
    let entry: FfiDiskUsageEntry
    let parentSize: UInt64
    let isHighlighted: Bool
    let isSelected: Bool
    let onHighlight: (String?) -> Void
    let onToggleSelection: () -> Void
    let onDrillDown: () -> Void
    let onAction: (StorageEntryContextAction) -> Void

    private var name: String { entry.displayName }
    private var isFolder: Bool { entry.kind == .folder }
    private var pct: Double { SpaceLensView.percentage(of: entry.size, in: parentSize) }
    private var presentation: StorageRowPresentation { StorageRowPresentation(entry: entry) }
    private var interaction: StorageEntryInteraction {
        StorageEntryInteraction(
            entry: entry,
            onToggleSelection: { _ in onToggleSelection() },
            onDrillDown: { _ in onDrillDown() },
            onHighlight: onHighlight
        )
    }

    var body: some View {
        HStack(spacing: 12) {
            if presentation.showsSelectionControl {
                Toggle(presentation.selectionLabel(isSelected: isSelected), isOn: Binding(
                    get: { isSelected },
                    set: { value in
                        if value != isSelected { interaction.activateSelectionControl() }
                    }
                ))
                .toggleStyle(LightCheckboxStyle())
                .frame(width: 20)
                .reportingStorageFocus(interaction.keyboardFocusChanged)
                .accessibilityIdentifier("storage.list.selection")
            } else {
                Image(systemName: "lock.fill")
                    .font(.subheadline)
                    .foregroundStyle(Theme.textSecondary)
                    .frame(width: 20)
                    .help(presentation.helpText ?? "")
                    .accessibilityLabel(presentation.accessibilityReason ?? "")
            }

            // Icon
            Image(systemName: isFolder ? "folder.fill" : "doc.fill")
                .font(.title3)
                .foregroundStyle(Theme.files)
                .frame(width: 28)
                .accessibilityHidden(true)

            // Name and metadata
            VStack(alignment: .leading, spacing: 3) {
                // The protection reason is one short word beside the name, the full reason its
                // tooltip: on the counts line it ran under the size column in German.
                HStack(spacing: 6) {
                    Button(action: interaction.activatePrimarySurface) {
                        Text(name)
                            .font(.subheadline.bold())
                            .lineLimit(1)
                    }
                    .buttonStyle(.plain)
                    .reportingStorageFocus(interaction.keyboardFocusChanged)
                    .accessibilityIdentifier("storage.list.item")
                    .accessibilityLabel(presentation.accessibilityLabel)
                    .accessibilityValue(presentation.accessibilityValue(isSelected: isSelected))
                    .accessibilityHint(presentation.accessibilityHint)
                    .help(presentation.helpText ?? presentation.accessibilityLabel)
                    if let badge = presentation.protectionBadge {
                        Text(badge)
                            .font(.caption2)
                            .foregroundStyle(Theme.textSecondary)
                            .fixedSize()
                            .help(presentation.protectionReason)
                            .accessibilityIdentifier("storage.list.protected")
                    }
                }

                Text(entry.locationLabel)
                    .font(.caption2)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
                    .help(entry.locationLabel)

                // One line that fits any language: the icon says files or folders, the number is
                // short ("1.2M"); the full wording is the tooltip and what VoiceOver reads.
                HStack(spacing: 8) {
                    if entry.fileCount > 0 {
                        let files = entry.fileCount == 1
                            ? String(format: String(localized: "common.filesCount.singular"), Int32(1))
                            : String(format: String(localized: "storage.count.filesShort"),
                                     SpaceLensView.formatCount(entry.fileCount))
                        Label(StorageRowPresentation.compactCount(entry.fileCount), systemImage: "doc")
                            .help(files)
                            .accessibilityLabel(files)
                            .accessibilityIdentifier("storage.list.fileCount")
                    }
                    if entry.folderCount > 0 {
                        let folders = String(format: String(localized: "storage.count.foldersShort"),
                                             SpaceLensView.formatCount(entry.folderCount))
                        Label(StorageRowPresentation.compactCount(entry.folderCount), systemImage: "folder")
                            .help(folders)
                            .accessibilityLabel(folders)
                            .accessibilityIdentifier("storage.list.folderCount")
                    }
                }
                .font(.caption2)
                .foregroundStyle(Theme.textSecondary)
                .lineLimit(1)
                if let sharing = presentation.sharingLabel, let contribution = presentation.contributionLabel {
                    Text("\(sharing) · \(contribution)")
                        .font(.caption2)
                        .foregroundStyle(Theme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("storage.list.sharing")
                }
            }
            .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)

            // Size + percentage bar, one fixed column so every row lines up.
            VStack(alignment: .trailing, spacing: 3) {
                Text(SpaceLensView.formatBytes(entry.storageContentSize))
                    .font(.subheadline.bold())
                    .accessibilityIdentifier("storage.list.size")

                HStack(spacing: 4) {
                    GeometryReader { geo in
                        RoundedRectangle(cornerRadius: 2)
                            .fill(Theme.files.opacity(0.3))
                            .frame(width: geo.size.width)
                            .overlay(alignment: .leading) {
                                RoundedRectangle(cornerRadius: 2)
                                    .fill(Theme.files)
                                    .frame(width: max(geo.size.width * CGFloat(pct / 100.0), 2))
                            }
                    }
                    .frame(width: 80, height: 6)

                    Text(String(format: "%.1f%%", pct))
                        .font(.caption2)
                        .foregroundStyle(Theme.textSecondary)
                        .frame(width: 42, alignment: .trailing)
                }
            }
            .frame(width: 132, alignment: .trailing)

            // Drill-down chevron; a file keeps the same space so the size column stays put.
            if isFolder {
                Button(action: interaction.activatePrimarySurface) {
                    Image(systemName: "chevron.right")
                        .font(.caption)
                        .foregroundStyle(Theme.textSecondary)
                }
                .buttonStyle(.plain)
                .frame(width: 12)
                .reportingStorageFocus(interaction.keyboardFocusChanged)
                .accessibilityLabel(String(format: String(localized: "storage.folder.open"), entry.displayName))
            } else {
                Color.clear.frame(width: 12, height: 1)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(
            RoundedRectangle(cornerRadius: 8)
                .fill(isHighlighted ? Theme.files.opacity(0.08) : Color.clear)
                .overlay {
                    RoundedRectangle(cornerRadius: 8)
                        .stroke(isSelected ? Theme.files.opacity(0.7) : .clear, lineWidth: 1.5)
                }
        )
        .onHover(perform: interaction.highlightChanged)
        .contextMenu {
            ForEach(StorageEntryContextAction.allCases, id: \.self) { action in
                if action != .quickLook || entry.kind == .file {
                    Button { onAction(action) } label: {
                        Label(action.title, systemImage: action.icon)
                    }
                }
            }
        }
    }
}
