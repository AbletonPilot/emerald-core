import SwiftUI
import AppKit
@preconcurrency import EmeraldRustFFI

/// Dev Junk › Caches laid out like Purge's Global Dev Tools (DevModeView, MIT, commit 7ef6695):
/// one card per tool with its explanation, safety level, item count and size, the common result
/// header (safety chips with counts, Select All safe rows first, sorting) and search; expand a
/// card for the reviewed items. Items are the engine's review of the allowlisted cache folders;
/// nothing is preselected.
struct DevCacheGroups: View {
    @ObservedObject var viewModel: DevJunkViewModel
    /// The folder a reviewed item sits in.
    let location: (DevJunkRow) -> String

    @State private var search = ""
    @State private var filter: SafetyFilter = .all
    @State private var sort: Sort = .size
    @State private var expanded: Set<String> = []

    enum Sort: String { case size, name }

    private var groups: [(id: String, rows: [DevJunkRow])] {
        let query = search.trimmingCharacters(in: .whitespaces)
        let byTool = Dictionary(grouping: viewModel.rows, by: \.item.categoryId)
        let matched = byTool.compactMap { id, rows -> (id: String, rows: [DevJunkRow])? in
            if !filter.matches(isSafe: DevJunkCategory.safety(id) == .safe) { return nil }
            if query.isEmpty || DevJunkCategory.label(id).localizedCaseInsensitiveContains(query) { return (id, rows) }
            let hits = rows.filter {
                $0.item.displayName.localizedCaseInsensitiveContains(query) || location($0).localizedCaseInsensitiveContains(query)
            }
            return hits.isEmpty ? nil : (id, hits)
        }
        switch sort {
        case .size:
            return matched.sorted { Self.total($0.rows) > Self.total($1.rows) }
        case .name:
            return matched.sorted {
                DevJunkCategory.label($0.id).localizedStandardCompare(DevJunkCategory.label($1.id)) == .orderedAscending
            }
        }
    }

    static func total(_ rows: [DevJunkRow]) -> UInt64 { rows.reduce(0) { $0 &+ $1.item.size } }

    /// Purge's header: everything found, a chip per safety level, Select All for the rows shown
    /// (safe ones first) and the sort.
    private func header(shown: [DevJunkRow]) -> some View {
        let safe = viewModel.rows.count { DevJunkCategory.safety($0.item.categoryId) == .safe }
        return ResultHeader(
            tool: "devJunk", count: viewModel.rows.count, bytes: Self.total(viewModel.rows),
            chips: SafetyFilter.chips(safe: safe, checkFirst: viewModel.rows.count - safe),
            selectedChip: Binding(rawValue: $filter),
            selectAll: SafeFirstSelectAll(entries: shown.filter(\.selectable).map {
                .init(key: $0.id, isSafe: DevJunkCategory.safety($0.item.categoryId) == .safe,
                      isSelected: viewModel.selectedIDs.contains($0.id), bytes: $0.item.size)
            }, filter: filter),
            onSelect: { change in
                viewModel.setSelection(ids: change.select, selected: true)
                viewModel.setSelection(ids: change.deselect, selected: false)
            },
            sortOptions: [ResultSortOption(id: Sort.size.rawValue, title: String(localized: "devprojects.sort.size")),
                          ResultSortOption(id: Sort.name.rawValue, title: String(localized: "devprojects.sort.name"))],
            selectedSort: Binding(rawValue: $sort),
            hiddenSelected: viewModel.selectedIDs.subtracting(shown.map(\.id)).count,
            deselectAll: { viewModel.clearSelection() }
        )
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            TextField(String(localized: "devjunk.search"), text: $search)
                .textFieldStyle(.roundedBorder).frame(maxWidth: 240)
                .accessibilityIdentifier("devJunk.search")
            let shown = groups
            header(shown: shown.flatMap(\.rows))
            if shown.isEmpty && !viewModel.rows.isEmpty {
                Text(String(localized: "devjunk.filterEmpty")).foregroundStyle(Theme.textSecondary).padding(.vertical)
            }
            ForEach(shown, id: \.id) { group in
                DevCacheToolCard(toolID: group.id, rows: group.rows, viewModel: viewModel, location: location,
                                 isExpanded: Binding(get: { expanded.contains(group.id) },
                                                     set: { if $0 { expanded.insert(group.id) } else { expanded.remove(group.id) } }))
            }
        }
    }
}

private struct DevCacheToolCard: View {
    let toolID: String
    let rows: [DevJunkRow]
    @ObservedObject var viewModel: DevJunkViewModel
    let location: (DevJunkRow) -> String
    @Binding var isExpanded: Bool

    private var selectable: [DevJunkRow] { rows.filter(\.selectable) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Theme.Spacing.sm) {
                if selectable.isEmpty {
                    Toggle(isOn: .constant(false)) { EmptyView() }.toggleStyle(LightCheckboxStyle()).disabled(true)
                } else {
                    // One source per item, so a partly selected tool shows the mixed state.
                    Toggle(sources: selectable.map { row in
                        Binding(get: { viewModel.selectedIDs.contains(row.id) },
                                set: { viewModel.setSelection(ids: [row.id], selected: $0) })
                    }, isOn: \.self) { EmptyView() }
                        .toggleStyle(LightCheckboxStyle())
                        .accessibilityLabel(Text(String(format: String(localized: "devjunk.a11y.selectTool"),
                                                        DevJunkCategory.label(toolID))))
                }
                Button { isExpanded.toggle() } label: {
                    HStack(alignment: .top, spacing: Theme.Spacing.sm) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(DevJunkCategory.label(toolID)).font(Theme.Font.cardTitle)
                            Text(DevJunkCategory.info(toolID))
                                .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                        }
                        Spacer()
                        Text(appCacheSummary(files: rows.reduce(0) { $0 &+ $1.item.fileCount },
                                             size: DevCacheGroups.total(rows)))
                            .monospacedDigit()
                        DevProjectSafetyBadge(safety: DevJunkCategory.safety(toolID))
                        Image(systemName: "chevron.down")
                            .rotationEffect(.degrees(isExpanded ? 180 : 0))
                            .foregroundStyle(Theme.textSecondary)
                            .accessibilityHidden(true)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint(Text(String(localized: isExpanded ? "common.a11y.collapse" : "common.a11y.expand")))
            }
            .padding(Theme.Spacing.sm)
            if isExpanded {
                Divider()
                ForEach(rows) { row in
                    itemRow(row)
                }
            }
        }
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("devJunk.tool.\(toolID)")
    }

    /// The cache folder the cleanup empties: everything inside it goes, the folder itself stays.
    private func itemRow(_ row: DevJunkRow) -> some View {
        let folder = location(row)
        // A chosen cache folder (~/.npm/_cacache) is the item itself; in Library it sits in `folder`.
        let path = row.item.locationLabel.isEmpty || folder.isEmpty ? folder : folder + "/" + row.item.displayName
        return HStack(alignment: .top, spacing: Theme.Spacing.sm) {
            Toggle(isOn: Binding(get: { viewModel.selectedIDs.contains(row.id) },
                                 set: { viewModel.setSelection(ids: [row.id], selected: $0) })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(path).font(Theme.Font.body).lineLimit(1).truncationMode(.middle)
                    Text(String(localized: "appcaches.wholeFolder"))
                        .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    if row.item.keptCount > 0 {
                        Text(appCacheKept(row.item.keptCount))
                            .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                            .accessibilityIdentifier("devJunk.item.kept")
                    }
                }
            }
            .toggleStyle(LightCheckboxStyle(showsLabel: true)).disabled(!row.selectable)
            Spacer()
            Text(row.item.size.formattedBytes).monospacedDigit()
            Button {
                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
            } label: { Image(systemName: "magnifyingglass") }
                .buttonStyle(.borderless)
                .help(String(localized: "devprojects.recovery.show"))
                .accessibilityLabel(Text(String(localized: "devprojects.recovery.show")))
            Button {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(path, forType: .string)
            } label: { Image(systemName: "doc.on.doc") }
                .buttonStyle(.borderless)
                .help(String(localized: "devjunk.copyPath"))
                .accessibilityLabel(Text(String(localized: "devjunk.copyPath")))
        }
        .padding(.horizontal, Theme.Spacing.md).padding(.vertical, 4)
    }
}
