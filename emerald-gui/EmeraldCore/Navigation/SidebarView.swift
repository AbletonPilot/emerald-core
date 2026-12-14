import SwiftUI

/// Persistent product navigation, as Purge's: the Overview, then every tool under Clean,
/// Review, Protect and Tools, each with what its last check found.
struct SidebarView: View {
    @Environment(AppState.self) private var appState
    @Environment(\.emeraldReduceMotion) private var reduceMotion
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hoveredRow: SidebarSection?
    @FocusState private var focusedRow: SidebarSection?

    private var rows: [SidebarSection] {
        SidebarToolGroup.rows(in: appState.distributionCapabilities, mode: appState.productBuildMode)
    }

    private var selectedRow: SidebarSection {
        appState.selectedProductArea == .overview ? .overview : appState.selectedSection
    }

    /// What the last checks found per tool, for the badges: the Overview's figures.
    static func toolBytes(_ categoryBytes: [OverviewCategory: Int64]) -> [SidebarSection: Int64] {
        categoryBytes.reduce(into: [:]) { result, entry in
            guard entry.value > 0 else { return }
            result[entry.key.tool, default: 0] += entry.value
        }
    }

    private var categoryBytes: [OverviewCategory: Int64] {
        // shortcut: saved totals carry no paths, so a saved tool and a tool checked this session can
        // overlap; the Overview has the exact figure.
        var bytes = appState.previousOverview.mapValues(\.bytes)
        if let capacity = appState.disk.capacity, capacity.totalBytes > 0, !appState.overviewFindings.isEmpty {
            bytes.merge(OverviewBreakdown(totalBytes: capacity.totalBytes, freeBytes: capacity.availableBytes,
                                          findings: appState.overviewFindings.mapValues(\.items)).categoryBytes) { _, current in current }
        }
        return bytes
    }

    var body: some View {
        let badges = Self.toolBytes(categoryBytes)
        let rows = rows
        return VStack(spacing: 0) {
            brandHeader

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    ForEach(rows.filter { $0 == .overview }) { tool in
                        row(tool, number: 1, badge: nil)
                    }
                    ForEach(SidebarToolGroup.allCases) { group in
                        let tools = group.tools(in: appState.distributionCapabilities, mode: appState.productBuildMode)
                        if !tools.isEmpty {
                            groupHeader(group)
                            ForEach(tools) { tool in
                                row(tool, number: rows.firstIndex(of: tool).flatMap { $0 < 9 ? $0 + 1 : nil },
                                    badge: badges[tool])
                            }
                        }
                    }
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 6)
            }
            .scrollIndicators(.hidden)
            // Up and Down move between rows once one has keyboard focus, as in a source list.
            .onMoveCommand { direction in
                guard let current = focusedRow, let index = rows.firstIndex(of: current) else { return }
                let next = direction == .up ? index - 1 : direction == .down ? index + 1 : index
                guard rows.indices.contains(next), next != index else { return }
                let target = rows[next]
                appState.open(target)
                focusedRow = target
                // A tool shown for the first time takes focus as it mounts; hand it back to the row.
                DispatchQueue.main.async { focusedRow = target }
            }
            // A click or ⌘-number moves the selection; focus left in the list follows it.
            .onChange(of: selectedRow) { _, row in
                if focusedRow != nil { focusedRow = row }
            }
            // Keyboard focus starts on the selected row: AppKit otherwise left it in an empty
            // scroll view at launch, where Tab moved nowhere until the user switched tools.
            .onAppear { DispatchQueue.main.async { focusedRow = selectedRow } }
            .accessibilityIdentifier("product.sidebar")

            if rows.contains(.overview) {
                SidebarDiskMeter(disk: appState.disk, trashMoved: appState.trashMovedBytes) {
                    appState.selectProductArea(.overview)
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 12)
            }
        }
        // At the end of the sidebar Tab goes on into the tool: SwiftUI otherwise cycled Tab through
        // the sidebar's own buttons, never reaching the tool. Tab from a row passes the rows below it.
        .onKeyPress(keys: [.tab], phases: .down) { press in
            guard !press.modifiers.contains(.shift) else { return .ignored }
            NSApp.keyWindow?.selectNextKeyView(nil)
            return .handled
        }
        .task(id: appState.cleanupRevision) { await appState.refreshTrashMoved() }
        .background(.regularMaterial)
        // Wide enough for "대용량 및 오래된 파일" or "Large & Old Files" beside a size on one line.
        .frame(minWidth: 250, idealWidth: 262, maxWidth: 280)
        .navigationSplitViewColumnWidth(min: 250, ideal: 262, max: 280)
        .navigationTitle("Emerald Core")
        .toolbar(removing: .sidebarToggle)
    }

    /// Purge's group label: what may be done with what the tools below find.
    private func groupHeader(_ group: SidebarToolGroup) -> some View {
        Text(group.title)
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(Theme.textSecondary)
            .padding(.horizontal, 10)
            .padding(.top, 8)
            .padding(.bottom, 2)
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier("sidebar.section.\(group.rawValue)")
    }

    private var brandHeader: some View {
        HStack(spacing: 8) {
            Image(nsImage: NSApplication.shared.applicationIconImage)
                .resizable()
                .interpolation(.high)
                .frame(width: 22, height: 22)
                .accessibilityHidden(true)
            Text(verbatim: "Emerald Core")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(Theme.textSecondary)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 22)
        .padding(.top, 2)
        .padding(.bottom, 8)
        .accessibilityHidden(true)
    }

    private func row(_ tool: SidebarSection, number: Int?, badge: Int64?) -> some View {
        let isSelected = tool == selectedRow
        let title = tool.windowTitle
        let badgeText = badge.map { UInt64($0).formattedBytes }
        return Button {
            appState.open(tool)
        } label: {
            HStack(spacing: 10) {
                IconTile(symbol: tool.sidebarIcon, color: (ProductArea.containing(tool) ?? .overview).tileColor,
                         size: .small, isHighlighted: isSelected)

                // A long name wraps rather than hiding behind the size (French, Spanish).
                Text(title)
                    .font(.system(size: 13.5, weight: isSelected ? .semibold : .medium))
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)

                // Purge's sidebar size: what the last check found here.
                if let badgeText {
                    Text(badgeText)
                        .font(.system(size: 11, weight: .medium).monospacedDigit())
                        .foregroundStyle(isSelected ? Color.white.opacity(0.9) : Theme.textSecondary)
                        .lineLimit(1)
                        .fixedSize()
                        .accessibilityHidden(true)
                }
            }
            .foregroundStyle(isSelected ? Color.white : Theme.textPrimary)
            .padding(.horizontal, 8)
            // All fourteen rows fit the minimum window (720 pt) above the disk meter.
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
            .background {
                if isSelected {
                    selectionPill
                } else if hoveredRow == tool {
                    RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                        .fill(Theme.textPrimary.opacity(0.06))
                }
            }
            // The system ring is a rectangle around the whole row; this one follows the pill.
            .overlay {
                if focusedRow == tool {
                    RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                        .strokeBorder(Color(nsColor: .keyboardFocusIndicatorColor), lineWidth: 2.5)
                }
            }
        }
        .buttonStyle(.plain)
        .focused($focusedRow, equals: tool)
        .focusEffectDisabled()
        .onHover { hoveredRow = $0 ? tool : (hoveredRow == tool ? nil : hoveredRow) }
        .help(number.map { "\(title)  ⌘\($0)" } ?? title)
        .accessibilityLabel(Text(verbatim: title))
        .accessibilityValue(badgeText.map { String(format: String(localized: "sidebar.badge.a11y"), $0) } ?? "")
        .accessibilityAddTraits(isSelected ? .isSelected : [])
        .accessibilityIdentifier(tool == .overview ? ProductArea.overview.accessibilityIdentifier
                                 : "sidebar.tool.\(String(describing: tool))")
        .animation(reduceMotion ? nil : .spring(response: 0.3, dampingFraction: 0.86), value: selectedRow)
    }

    /// The selected row's pill, drawn inside that row only: a pill gliding between rows made the
    /// row it left report a frame stretching over its neighbours to VoiceOver and to clicks.
    private var selectionPill: some View {
        let shape = RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
        return shape
            .fill(LinearGradient(
                colors: [Theme.selectionFill, Theme.selectionFill.opacity(0.92)],
                startPoint: .top, endPoint: .bottom
            ))
            .overlay(shape.strokeBorder(.white.opacity(contrast == .increased ? 0.7 : 0.12), lineWidth: contrast == .increased ? 1.5 : 0.5))
            .shadow(color: Theme.selectionFill.opacity(0.28), radius: 4, y: 1)
    }
}

extension SidebarSection {
    /// The sidebar's icon: a one-tool area keeps its area's icon, as its row keeps the area's
    /// name; Storage gets a drive, since the pie is the Overview's.
    var sidebarIcon: String {
        switch self {
        case .uninstaller, .startupItems: return ProductArea.containing(self)?.icon ?? icon
        case .spaceLens: return "internaldrive.fill"
        default: return icon
        }
    }
}

/// Free space on the startup volume, always in view. Opens the Overview.
private struct SidebarDiskMeter: View {
    let disk: DiskSummary
    /// What Emerald moved to the Trash (its own records), never called the Trash's size.
    let trashMoved: UInt64
    let open: () -> Void

    private var trashLine: String? {
        trashMoved > 0 ? String(format: String(localized: "sidebar.trashMoved"), trashMoved.formattedBytes) : nil
    }

    var body: some View {
        if let capacity = disk.capacity, capacity.totalBytes > 0 {
            let used = Double(capacity.usedBytes) / Double(capacity.totalBytes)
            Button(action: open) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        // A symbol, not only the bar's color, says the disk is nearly full.
                        Image(systemName: used >= 0.9 ? "exclamationmark.triangle.fill" : "internaldrive")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(used >= 0.9 ? Theme.warning : Theme.textSecondary)
                        Text(String(format: String(localized: "overview.disk.free"), UInt64(capacity.availableBytes).formattedBytes))
                            .font(.system(size: 11.5, weight: .semibold).monospacedDigit())
                            .foregroundStyle(Theme.textPrimary)
                        Spacer(minLength: 0)
                    }
                    GeometryReader { geometry in
                        ZStack(alignment: .leading) {
                            Capsule().fill(Theme.Chart.freeSpace)
                            Capsule()
                                .fill(used >= 0.9
                                    // Nearly full: amber, and the label below says how much is left.
                                    ? LinearGradient(colors: [Theme.warning.opacity(0.8), Theme.warning], startPoint: .leading, endPoint: .trailing)
                                    : LinearGradient(colors: [Theme.emerald, Theme.emeraldDark], startPoint: .leading, endPoint: .trailing))
                                .frame(width: max(4, geometry.size.width * used))
                        }
                    }
                    .frame(height: 5)
                    Text(String(format: String(localized: "overview.disk.capacity"), UInt64(capacity.totalBytes).formattedBytes))
                        .font(.system(size: 10.5).monospacedDigit())
                        .foregroundStyle(Theme.textSecondary)
                    if let trashLine {
                        Label(trashLine, systemImage: "trash")
                            .font(.system(size: 10.5).monospacedDigit())
                            .foregroundStyle(Theme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                            .help(String(localized: "sidebar.trashMoved.help"))
                            .accessibilityIdentifier("sidebar.trashMoved")
                    }
                }
                .padding(10)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous).fill(Theme.textPrimary.opacity(0.05)))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "overview.disk.bar"))
            .accessibilityValue(String(format: String(localized: "overview.disk.free"), UInt64(capacity.availableBytes).formattedBytes)
                + ", " + String(format: String(localized: "overview.disk.capacity"), UInt64(capacity.totalBytes).formattedBytes)
                + (trashLine.map { ", " + $0 } ?? ""))
            .accessibilityHint(String(format: String(localized: "overview.row.openHelp"), String(localized: "overview.title")))
            .accessibilityIdentifier("sidebar.diskMeter")
        }
    }
}

#Preview {
    SidebarView()
        .environment(AppState(productBuildMode: .development))
        .frame(width: 232, height: 720)
}
