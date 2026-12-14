// Layout and disk bar adapted from Purge (https://github.com/jithin-sabu/purge-app,
// commit 7ef669531addc5e8992104895dac23949c2b685f): Views/OverviewView.swift.
// MIT License, Copyright (c) 2026 Jithin Sabu; see Resources/ThirdPartyNotices.txt.

import AppKit
import SwiftUI

/// The whole disk at a glance: used, free and total from macOS, and how much of the
/// used space each tool has found in the folders the user chose. Every row opens its
/// tool; nothing is cleaned from here.
struct OverviewView: View {
    @Environment(AppState.self) private var appState
    @Environment(\.emeraldReduceMotion) private var reduceMotion
    private var disk: DiskSummary { appState.disk }
    /// The bar segment under the pointer; its row lifts and the others fade.
    @State private var highlightedID: String?

    /// Recomputed only when the findings or the volume change: claiming every item's
    /// path is too much work to redo on each hover.
    @State private var breakdown: OverviewBreakdown?
    #if DEBUG
    @State private var barProbe = ""
    #endif
    @StateObject private var quickClean = QuickCleanModel.makeDefault()
    /// Scan All's read of AI Workspace when its screen was never opened (kept until it reports).
    @State private var aiWorkspaceReader: AiWorkspaceViewModel?

    private func recomputeBreakdown() {
        #if DEBUG
        defer { OverviewFixture.lastRecomputeUptime = ProcessInfo.processInfo.systemUptime }
        #endif
        guard let capacity = disk.capacity, capacity.totalBytes > 0 else {
            breakdown = nil
            return
        }
        breakdown = OverviewBreakdown(
            totalBytes: capacity.totalBytes,
            freeBytes: capacity.availableBytes,
            findings: appState.overviewFindings.mapValues(\.items)
        )
    }

    var body: some View {
        VStack(spacing: 0) {
            content
            quickCleanBar
        }
        .background(Theme.surfacePrimary)
        .onAppear { quickClean.onOverviewReport = { [weak appState] in appState?.updateOverview($0, with: $1) } }
        .sheet(item: Binding(get: { quickClean.confirmation }, set: { value in
            if value == nil, let id = quickClean.confirmation?.id { quickClean.cancelConfirmation(id: id) }
        })) { confirmation in
            SystemJunkConfirmationSheet(
                confirmation: confirmation,
                onCancel: { quickClean.cancelConfirmation(id: confirmation.id) },
                onConfirm: {
                    Task {
                        await quickClean.execute(confirmationID: confirmation.id)
                        disk.refresh()
                    }
                }
            )
        }
        .task(id: appState.quickCleanRequest) {
            // From the menu bar: start Quick Clean as the Overview shows.
            guard appState.quickCleanRequest != nil else { return }
            appState.quickCleanRequest = nil
            // Its own task: clearing the request restarts this one, which would cancel the scan.
            Task { await startQuickClean() }
        }
    }

    private var content: some View {
        // Relative times ("2 min ago") move on their own.
        TimelineView(.periodic(from: .now, by: 60)) { context in
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.Spacing.xl) {
                    ScreenHeader(
                        icon: "chart.pie.fill",
                        tint: Theme.Tile.emerald,
                        title: String(localized: "overview.title"),
                        subtitle: String(localized: "overview.subtitle"),
                        info: String(localized: "overview.footnote"),
                        infoIdentifier: "overview.info"
                    ) {
                        EmeraldButton(
                            title: String(localized: "devjunk.history"),
                            icon: "clock.arrow.circlepath",
                            style: .secondary,
                            size: .small
                        ) { appState.showCleanupHistory() }
                        .help(String(localized: "history.detail"))
                        .accessibilityIdentifier("overview.history")
                        // Purge's two Overview actions; while Quick Clean shows its result, the
                        // result bar below holds the one primary instead.
                        if quickClean.phase == .idle {
                            EmeraldButton(title: String(localized: "overview.scanEverything"), icon: "magnifyingglass",
                                          style: .secondary, size: .small,
                                          isDisabled: quickClean.isBusy || appState.isFolderPickerPresented) {
                                Task { await startQuickClean() }
                            }
                            .help(String(localized: "overview.scanEverything.help"))
                            .accessibilityIdentifier("overview.primaryAction")
                            EmeraldButton(title: String(localized: "overview.cleanSafeItems"), icon: "sparkles",
                                          style: .primary, size: .small,
                                          isDisabled: quickClean.isBusy || appState.isFolderPickerPresented) {
                                Task { await cleanSafeItems() }
                            }
                            .help(String(localized: "overview.cleanSafeItems.help"))
                            .accessibilityIdentifier("overview.cleanSafeItems")
                        }
                    }

                    if quickClean.phase != .idle {
                        QuickCleanSection(model: quickClean)
                        if let breakdown { diskCard(breakdown) }
                        categoriesCard(breakdown, now: context.date)
                        if let breakdown { restOfDiskCard(breakdown) }
                    } else if let breakdown {
                        heroCard(breakdown)
                        diskCard(breakdown)
                        categoriesCard(breakdown, now: context.date)
                        restOfDiskCard(breakdown)
                    } else {
                        unavailableCard
                        categoriesCard(nil, now: context.date)
                    }
                }
                .padding(.horizontal, Theme.Spacing.xxl)
                .padding(.vertical, Theme.Spacing.xl)
                .frame(maxWidth: 920, alignment: .leading)
                .frame(maxWidth: .infinity)
            }
        }
        .animation(reduceMotion ? nil : .easeInOut(duration: 0.15), value: highlightedID)
        .onAppear {
            recomputeBreakdown()
            disk.refresh()
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            disk.refresh()
        }
        // A cleanup changes free space; re-read when any tool's finding changes.
        .onChange(of: appState.overviewFindings) { _, _ in
            recomputeBreakdown()
            disk.refresh()
        }
        .onChange(of: disk.capacity) { _, _ in recomputeBreakdown() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("overview.workspace")
    }

    // MARK: Quick Clean

    /// Library access first (asked once, for the Library folder itself), then one scan of the
    /// caches, logs and developer caches marked "Safe to clean".
    private func startQuickClean() async {
        guard !quickClean.isBusy else { return }
        var library = appState.libraryGrant(accepting: SystemJunkView.libraryPolicy)
        if library == nil {
            switch await appState.requestLibraryAccess(accepting: SystemJunkView.libraryPolicy) {
            case .granted(let grant): library = grant
            case .rejected(let message): appState.feedback = .error(message); return
            case .cancelled: return
            case .failed: appState.feedback = .error(String(localized: "systemJunk.access.unavailable")); return
            }
        }
        guard let library else { return }
        let grants = TestProcessIsolation.appStorage.dictionary(forKey: DevJunkView.externalStorageKey)
            as? [String: String] ?? [:]
        let scopes = [DevJunkScope(grantID: library.id, externalCategory: nil,
                                   accessRevision: appState.folderAccessReplacementRevision)]
            + DevJunkView.externalScopes(appState: appState, grants: grants)
        // AI Workspace reads its session folders too (a read only; nothing is chosen or moved):
        // its own screen when it is open, else a model without a screen.
        if appState.aiWorkspaceScreenOpened {
            appState.scanHandoff = AppState.ScanHandoff(tool: .aiWorkspace, grantID: nil)
        } else {
            aiWorkspaceReader = AiWorkspaceViewModel.overviewReader(appState: appState)
        }
        await quickClean.scan(libraryGrantID: library.id, devScopes: scopes)
    }

    /// Purge's Clean Safe Items: Quick Clean's scan, then its one confirmation when it found
    /// something. Pressing it is the selection; Cancel in the confirmation changes nothing.
    private func cleanSafeItems() async {
        await startQuickClean()
        quickClean.requestClean(whenShown: appState.selectedProductArea == .overview)
    }

    /// The Overview's result bar while Quick Clean shows a result or a receipt.
    @ViewBuilder private var quickCleanBar: some View {
        switch quickClean.phase {
        case .ready:
            ResultBar(
                tool: "quickClean",
                status: quickClean.total > 0
                    ? String(format: String(localized: "quickClean.result.found"), quickClean.total.formattedBytes)
                    : String(localized: "quickClean.result.none"),
                statusIsActive: quickClean.total > 0,
                sameSettings: { Task { await quickClean.rescan() } },
                changeSettings: quickClean.returnToStart,
                primary: quickClean.total > 0 ? ResultAction(
                    title: String(localized: "quickClean.cleanAll"),
                    icon: "sparkles", identifier: "quickClean.cleanAll", bytes: quickClean.total
                ) { quickClean.requestClean() } : nil
            )
        case .done:
            ResultBar(
                tool: "quickClean",
                status: quickClean.summary?.completionTitle ?? String(localized: "scanFlow.status.done"),
                sameSettings: { Task { await quickClean.rescan() } },
                changeSettings: quickClean.returnToStart
            )
        case .idle, .scanning, .cleaning:
            EmptyView()
        }
    }

    // MARK: Found

    /// What the tools found comes first, as one number, with the one thing to do next: Quick
    /// Clean, which scans and cleans what comes back by itself in one go.
    private func heroCard(_ breakdown: OverviewBreakdown) -> some View {
        let found = breakdown.sortedBytes
        let scanned = appState.overviewFindings.count
        return ResultSummary(
            tone: .neutral,
            conclusion: scanned == 0
                ? String(localized: "overview.hero.empty.title")
                : String(format: String(localized: "overview.hero.found"), UInt64(found).formattedBytes),
            note: scanned == 0 ? String(localized: "overview.hero.empty.detail") : nil,
            identifier: "overview.found.total",
            hasDetails: scanned > 0
        ) {
            ResultDetailLine(text: String(format: String(localized: "overview.hero.meta"),
                                          scanned, OverviewCategory.allCases.count))
        }
        .overviewCard()
    }

    // MARK: Disk

    private func diskCard(_ breakdown: OverviewBreakdown) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            HStack(alignment: .firstTextBaseline, spacing: Theme.Spacing.xs) {
                Text(String(format: String(localized: "overview.disk.used"), UInt64(breakdown.usedBytes).formattedBytes))
                    .font(.system(size: 26, weight: .bold, design: .rounded))
                    .overviewNumberTransition(breakdown.usedBytes, reduceMotion: reduceMotion)
                Text(String(format: String(localized: "overview.disk.ofTotal"), UInt64(breakdown.totalBytes).formattedBytes))
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(Theme.textSecondary)
                Spacer(minLength: Theme.Spacing.sm)
                Text(String(format: String(localized: "overview.disk.free"), UInt64(breakdown.freeBytes).formattedBytes))
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Theme.textSecondary)
                    .overviewNumberTransition(breakdown.freeBytes, reduceMotion: reduceMotion)
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("overview.disk.summary")

            OverviewDiskBar(
                segments: barSegments(breakdown),
                highlightedID: highlightedID,
                onHover: { highlightedID = $0 }
            )
            #if DEBUG
            .onPreferenceChange(OverviewBarProbe.self) { barProbe = $0 }
            .overlay(alignment: .topLeading) {
                if ProcessInfo.processInfo.arguments.contains(OverviewFixture.argument), !barProbe.isEmpty {
                    Text(barProbe)
                        .font(.caption2)
                        .foregroundStyle(.clear)
                        .frame(width: 1, height: 1)
                        .accessibilityIdentifier("overview.bar.probe")
                        .accessibilityLabel(barProbe)
                        .accessibilityValue(barProbe)
                }
            }
            #endif

        }
        .padding(Theme.Spacing.xl)
        .overviewCard()
    }

    /// Purge's rest of the disk under the tools: what no tool has sorted, what macOS frees by
    /// itself (from 1 GB), and what is free. The rows are the bar's legend.
    private func restOfDiskCard(_ breakdown: OverviewBreakdown) -> some View {
        let rest = breakdown.restOfDisk(purgeable: disk.capacity?.purgeableBytes ?? 0)
        return VStack(spacing: 0) {
            OverviewPlainRow(color: Theme.Chart.everythingElse, title: String(localized: "overview.everythingElse"),
                             detail: String(localized: "overview.rest.everythingElse.detail"),
                             info: String(localized: "overview.everythingElse.detail"),
                             bytes: breakdown.everythingElseBytes, share: breakdown.share(of: breakdown.everythingElseBytes),
                             identifier: "overview.everythingElse")
                .overviewLinked(linkedState(OverviewDiskBar.everythingElseID))
                .onHover { highlightedID = $0 ? OverviewDiskBar.everythingElseID : nil }
            if let purgeable = rest.purgeable {
                Divider().padding(.leading, 62)
                OverviewPlainRow(color: Theme.Chart.freeSpace.opacity(0.6), title: String(localized: "overview.rest.purgeable"),
                                 detail: String(localized: "overview.rest.purgeable.detail"),
                                 info: String(localized: "overview.rest.purgeable.info"),
                                 bytes: purgeable, share: breakdown.share(of: purgeable), identifier: "overview.purgeable")
            }
            Divider().padding(.leading, 62)
            OverviewPlainRow(color: Theme.Chart.freeSpace, title: String(localized: "overview.free"),
                             detail: String(localized: "overview.rest.free.detail"),
                             bytes: rest.free, share: breakdown.share(of: rest.free), identifier: "overview.free")
                .overviewLinked(linkedState(OverviewDiskBar.freeID))
                .onHover { highlightedID = $0 ? OverviewDiskBar.freeID : nil }
        }
        .overviewCard()
    }

    private func barSegments(_ breakdown: OverviewBreakdown) -> [OverviewDiskBar.Segment] {
        var segments = OverviewCategory.allCases.map { category in
            OverviewDiskBar.Segment(
                id: category.rawValue,
                label: category.title,
                bytes: breakdown.bytes(for: category),
                color: Theme.Chart.color(category)
            )
        }
        // An earlier launch's figure for a tool not scanned this time: in the bar, dimmed, out of
        // "everything else" (no category has a figure for it this time, so nothing counts twice).
        var lastScanBytes: Int64 = 0
        for category in OverviewCategory.allCases where breakdown.bytes(for: category) == 0 {
            guard let previous = appState.previousOverview[category], previous.bytes > 0 else { continue }
            lastScanBytes += previous.bytes
            segments.append(.init(
                id: OverviewDiskBar.lastScanPrefix + category.rawValue,
                label: String(format: String(localized: "overview.lastScan.segment"), category.title),
                bytes: previous.bytes,
                color: Theme.Chart.color(category).opacity(0.4)
            ))
        }
        segments.append(.init(
            id: OverviewDiskBar.everythingElseID,
            label: String(localized: "overview.everythingElse"),
            bytes: max(0, breakdown.everythingElseBytes - lastScanBytes),
            color: Theme.Chart.everythingElse
        ))
        segments.append(.init(
            id: OverviewDiskBar.freeID,
            label: String(localized: "overview.free"),
            bytes: breakdown.freeBytes,
            color: Theme.Chart.freeSpace
        ))
        return segments
    }

    private var unavailableCard: some View {
        Label(String(localized: "overview.disk.unavailable"), systemImage: "exclamationmark.triangle")
            .font(Theme.Font.body)
            .foregroundStyle(Theme.textSecondary)
            .padding(Theme.Spacing.xl)
            .frame(maxWidth: .infinity, alignment: .leading)
            .overviewCard()
    }

    // MARK: Categories

    private func categoriesCard(_ breakdown: OverviewBreakdown?, now: Date) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Text(String(localized: "overview.found.title"))
                .font(Theme.Font.cardTitle)
                .foregroundStyle(Theme.textSecondary)
                .padding(.horizontal, Theme.Spacing.xs)
                .accessibilityAddTraits(.isHeader)
            VStack(spacing: 0) {
                ForEach(Array(OverviewCategory.allCases.enumerated()), id: \.element) { index, category in
                    if index > 0 { Divider().padding(.leading, 62) }
                    OverviewCategoryRow(
                        category: category,
                        finding: appState.overviewFindings[category],
                        previous: appState.previousOverview[category],
                        countedBytes: breakdown?.bytes(for: category),
                        share: breakdown.map { $0.share(of: $0.bytes(for: category)) },
                        now: now,
                        linkedState: linkedState(category.rawValue),
                        open: { appState.open(category.tool) }
                    )
                }
            }
            .overviewCard()
            if !appState.previousOverview.isEmpty {
                Label(String(localized: "overview.previous.note"), systemImage: "clock.arrow.circlepath")
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, Theme.Spacing.xs)
                    .accessibilityIdentifier("overview.previous.note")
            }
        }
    }

    private func linkedState(_ id: String) -> OverviewLinkedRowState {
        guard let highlightedID else { return .normal }
        return highlightedID == id ? .emphasized : .dimmed
    }
}

// MARK: - Rows

/// A row for the part of the disk no tool sorts, as Purge's OverviewPlainRow: the color it has
/// in the bar, what it is, its share and size.
private struct OverviewPlainRow: View {
    let color: Color
    let title: String
    let detail: String
    var info: String?
    let bytes: Int64
    let share: Double?
    let identifier: String

    var body: some View {
        HStack(spacing: Theme.Spacing.md) {
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .fill(color)
                .frame(width: 34, height: 34)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(title)
                        .font(Theme.Font.cardTitle)
                        .foregroundStyle(Theme.textPrimary)
                    if let info { InfoButton(text: info, identifier: "\(identifier).info") }
                }
                Text(detail)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: Theme.Spacing.sm)
            if let share {
                Text(OverviewCategoryRow.shareText(share))
                    .font(.system(size: 11, weight: .medium).monospacedDigit())
                    .foregroundStyle(Theme.textSecondary)
            }
            Text(UInt64(max(0, bytes)).formattedBytes)
                .font(.system(size: 15, weight: .semibold, design: .rounded))
                .foregroundStyle(Theme.textPrimary)
                .frame(minWidth: 72, alignment: .trailing)
        }
        .padding(.horizontal, Theme.Spacing.lg)
        .padding(.vertical, 12)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(identifier)
    }
}

private struct OverviewCategoryRow: View {
    let category: OverviewCategory
    let finding: OverviewFinding?
    /// The earlier launch's figure, shown only while this launch has no finding.
    let previous: OverviewSummary?
    /// Bytes this category adds once overlaps with earlier categories are removed.
    let countedBytes: Int64?
    let share: Double?
    let now: Date
    let linkedState: OverviewLinkedRowState
    let open: () -> Void

    @Environment(\.emeraldReduceMotion) private var reduceMotion
    @State private var isHovering = false

    var body: some View {
        Button(action: open) {
            HStack(spacing: Theme.Spacing.md) {
                IconTile(symbol: category.symbol, color: Theme.Chart.tile(category))

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(category.title)
                            .font(Theme.Font.cardTitle)
                            .foregroundStyle(Theme.textPrimary)
                        if category.needsReview, finding != nil {
                            Text(String(localized: "overview.badge.review"))
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(Theme.warning)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(Capsule().fill(Theme.warning.opacity(0.14)))
                        }
                        if finding == nil, previous != nil {
                            Label(String(localized: "overview.badge.previous"), systemImage: "clock")
                                .labelStyle(.titleAndIcon)
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(Theme.textSecondary)
                        }
                        if (finding?.isPartial ?? previous?.isPartial) == true {
                            Label(String(localized: "overview.badge.partial"), systemImage: "exclamationmark.circle")
                                .labelStyle(.titleAndIcon)
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(Theme.textSecondary)
                        }
                    }
                    Text(statusText)
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }

                Spacer(minLength: Theme.Spacing.sm)

                trailing
            }
            .padding(.horizontal, Theme.Spacing.lg)
            .padding(.vertical, 12)
            .contentShape(Rectangle())
            .background(isHovering || linkedState == .emphasized ? Theme.accent.opacity(0.07) : .clear)
        }
        .buttonStyle(.plain)
        .overviewLinked(linkedState)
        .onHover { isHovering = $0 }
        .help(String(format: String(localized: "overview.row.openHelp"), category.title))
        // Labelled on the Button itself: wrapping it in a new element would drop its press action.
        .accessibilityLabel(category.title)
        .accessibilityValue(accessibilityValue)
        .accessibilityHint(String(format: String(localized: "overview.row.openHelp"), category.title))
        .accessibilityIdentifier("overview.category.\(category.rawValue)")
    }

    @ViewBuilder
    private var trailing: some View {
        if let countedBytes, finding != nil {
            HStack(spacing: Theme.Spacing.md) {
                if let share {
                    Text(Self.shareText(share))
                        .font(.system(size: 11, weight: .medium).monospacedDigit())
                        .foregroundStyle(Theme.textSecondary)
                }
                Text(UInt64(countedBytes).formattedBytes)
                    .font(.system(size: 15, weight: .semibold, design: .rounded))
                    .foregroundStyle(Theme.textPrimary)
                    .overviewNumberTransition(countedBytes, reduceMotion: reduceMotion)
                    .frame(minWidth: 72, alignment: .trailing)
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Theme.textTertiary)
            }
        } else if let previous {
            HStack(spacing: Theme.Spacing.md) {
                Text(UInt64(previous.bytes).formattedBytes)
                    .font(.system(size: 15, weight: .medium, design: .rounded))
                    .foregroundStyle(Theme.textSecondary)
                    .frame(minWidth: 72, alignment: .trailing)
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Theme.textTertiary)
            }
        } else {
            Text(String(localized: "overview.row.scan"))
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(Theme.accentText)
                .padding(.horizontal, Theme.Spacing.md)
                .padding(.vertical, 5)
                .background(Capsule().fill(Theme.accent.opacity(0.12)))
        }
    }

    private var statusText: String {
        let formatter = RelativeDateTimeFormatter()
        formatter.dateTimeStyle = .named
        guard let finding else {
            guard let previous else { return String(localized: "overview.row.notScanned") }
            let count = String(format: String(localized: "overview.row.items"), previous.count)
            let ago = formatter.localizedString(for: previous.completedAt, relativeTo: max(now, previous.completedAt))
            return "\(count) · \(ago) · " + String(localized: "overview.row.scanAgain")
        }
        let count = finding.safeBytes.map(OverviewCategory.safeLine)
            ?? String(format: String(localized: "overview.row.items"), finding.count)
        // The timeline ticks once a minute, so a fresh finding can be newer than `now`;
        // never let it read as a future time.
        let ago = formatter.localizedString(for: finding.completedAt, relativeTo: max(now, finding.completedAt))
        if finding.folderName.isEmpty {
            return "\(count) · \(ago)"
        }
        return "\(count) · \(finding.folderName) · \(ago)"
    }

    private var accessibilityValue: String {
        if finding == nil, let previous {
            var parts = [UInt64(previous.bytes).formattedBytes, String(localized: "overview.badge.previous"), statusText]
            if previous.isPartial { parts.append(String(localized: "overview.badge.partial")) }
            return parts.joined(separator: ", ")
        }
        guard let countedBytes, finding != nil else { return statusText }
        var parts = [UInt64(countedBytes).formattedBytes, statusText]
        if finding?.isPartial == true { parts.append(String(localized: "overview.badge.partial")) }
        return parts.joined(separator: ", ")
    }

    static func shareText(_ share: Double) -> String {
        if share <= 0 { return "0%" }
        if share < 0.001 { return "<0.1%" }
        return share.formatted(.percent.precision(.fractionLength(1)))
    }
}

// MARK: - Disk bar

/// One bar for the whole disk. Small segments get a minimum width so a 3 GB cache
/// folder on a 500 GB disk is still visible; the space comes out of the largest one.
struct OverviewDiskBar: View {
    struct Segment: Identifiable {
        let id: String
        let label: String
        let bytes: Int64
        let color: Color
    }

    let segments: [Segment]
    var highlightedID: String?
    var onHover: (String?) -> Void = { _ in }

    static let everythingElseID = "everythingElse"
    static let freeID = "free"
    /// An earlier launch's figure, dimmed: "lastScan.<category>".
    static let lastScanPrefix = "lastScan."

    @Environment(\.emeraldReduceMotion) private var reduceMotion

    private static let height: CGFloat = 16
    private static let gap: CGFloat = 2
    private static let minimumWidth: CGFloat = 4

    /// Uncovered once when the bar first appears; the frame itself never moves.
    @State private var filled = false

    var body: some View {
        GeometryReader { geometry in
            let layout = Self.layout(for: segments.map(\.bytes), in: geometry.size.width)
            ZStack(alignment: .leading) {
                #if DEBUG
                // The bar is one element to assistive apps: the probe goes out by preference.
                Color.clear.frame(width: 0, height: 0)
                    .preference(key: OverviewBarProbe.self,
                                value: Self.probeValue(segments: segments, layout: layout, width: geometry.size.width))
                #endif
                // The empty track is the free space, in place from the first frame.
                Capsule(style: .continuous).fill(Theme.Chart.freeSpace)
                // Every segment stays in the bar, empty ones at zero width, so a category that
                // turns up after a scan grows out of its neighbour instead of popping in.
                ZStack(alignment: .leading) {
                    ForEach(Array(segments.enumerated()), id: \.element.id) { index, segment in
                        Rectangle()
                            .fill(segment.color)
                            .opacity(highlightedID == nil || highlightedID == segment.id ? 1 : 0.3)
                            .frame(width: layout[index].width)
                            .offset(x: layout[index].x)
                    }
                }
                .frame(width: geometry.size.width, alignment: .leading)
                // The fill is uncovered from the leading edge; a scale, so a width that changes
                // meanwhile is taken at once and nothing slides in.
                .mask(alignment: .leading) {
                    Rectangle().scaleEffect(x: filled ? 1 : 0, y: 1, anchor: .leading)
                }
            }
            .frame(width: geometry.size.width, height: Self.height, alignment: .leading)
            .clipShape(Capsule(style: .continuous))
            // Only a change in what was found animates. A new width (a window resize, or the saved
            // window frame restored at launch) is laid out at once.
            .animation(reduceMotion ? nil : .easeOut(duration: 0.6), value: segments.map(\.bytes))
            .contentShape(Rectangle())
            .onContinuousHover { phase in
                switch phase {
                case .active(let location):
                    onHover(Self.segmentIndex(at: location.x, in: layout).map { segments[$0].id })
                case .ended:
                    onHover(nil)
                }
            }
        }
        .frame(height: Self.height)
        .onAppear {
            guard !filled else { return }
            if reduceMotion {
                filled = true
            } else {
                // After the first frame: set before it, the change is drawn as the starting state.
                DispatchQueue.main.async { withAnimation(.easeOut(duration: 0.6)) { filled = true } }
            }
        }
        .accessibilityElement()
        .accessibilityAddTraits(.isImage)
        .accessibilityLabel(String(localized: "overview.disk.bar"))
        .accessibilityValue(segments
            .filter { $0.bytes > 0 }
            .map { "\($0.label) \(UInt64($0.bytes).formattedBytes)" }
            .joined(separator: ", "))
        .accessibilityIdentifier("overview.disk.bar")
    }

    /// The visible segment under `x`, or the nearest one when `x` falls in a gap.
    static func segmentIndex(at x: CGFloat, in layout: [Placement]) -> Int? {
        let visible = layout.indices.filter { layout[$0].width > 0 }
        if let hit = visible.first(where: { x >= layout[$0].x && x <= layout[$0].x + layout[$0].width }) {
            return hit
        }
        return visible.min { distance(x, to: layout[$0]) < distance(x, to: layout[$1]) }
    }

    private static func distance(_ x: CGFloat, to placement: Placement) -> CGFloat {
        x < placement.x ? placement.x - x : x - (placement.x + placement.width)
    }

    struct Placement: Equatable, Sendable {
        let x: CGFloat
        let width: CGFloat
    }

    /// Where each segment sits, empty ones included at zero width. The gap goes
    /// before every visible segment but the first.
    static func layout(for bytes: [Int64], in totalWidth: CGFloat) -> [Placement] {
        let visibleIndices = bytes.indices.filter { bytes[$0] > 0 }
        let visibleWidths = widths(for: visibleIndices.map { bytes[$0] }, in: totalWidth)
        var placements = [Placement]()
        placements.reserveCapacity(bytes.count)
        var x: CGFloat = 0
        var visibleIndex = 0
        for index in bytes.indices {
            guard bytes[index] > 0 else {
                placements.append(Placement(x: x, width: 0))
                continue
            }
            if visibleIndex > 0 { x += gap }
            let width = visibleWidths[visibleIndex]
            placements.append(Placement(x: x, width: width))
            x += width
            visibleIndex += 1
        }
        return placements
    }

    #if DEBUG
    /// "w=<bar width>|<id>:<bytes>:<x>:<width>,…|report=<ms>|recompute=<ms>" (ms since boot).
    static func probeValue(segments: [Segment], layout: [Placement], width: CGFloat) -> String {
        let parts = zip(segments, layout).map { segment, place in
            String(format: "%@:%lld:%.1f:%.1f", segment.id, segment.bytes, place.x, place.width)
        }
        return String(format: "w=%.1f|", width) + parts.joined(separator: ",")
            + String(format: "|report=%.0f|recompute=%.0f", OverviewFixture.lastReportUptime * 1000,
                     OverviewFixture.lastRecomputeUptime * 1000)
    }
    #endif

    static func widths(for bytes: [Int64], in totalWidth: CGFloat) -> [CGFloat] {
        guard !bytes.isEmpty else { return [] }
        let available = max(0, totalWidth - gap * CGFloat(bytes.count - 1))
        let sum = bytes.reduce(0, +)
        guard sum > 0 else { return bytes.map { _ in 0 } }
        var widths = bytes.map { max(minimumWidth, available * CGFloat($0) / CGFloat(sum)) }
        let overflow = widths.reduce(0, +) - available
        if overflow > 0, let largest = widths.indices.max(by: { widths[$0] < widths[$1] }) {
            widths[largest] = max(minimumWidth, widths[largest] - overflow)
        }
        return widths
    }
}

/// Legend items that wrap onto more lines at narrow widths instead of clipping.
/// Items left to right, wrapping onto the next line instead of running past the edge.
struct FlowingLegend: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = arrange(subviews, width: proposal.width ?? .infinity)
        return CGSize(width: proposal.width ?? rows.width, height: rows.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let rows = arrange(subviews, width: bounds.width)
        for (index, point) in rows.origins.enumerated() {
            subviews[index].place(at: CGPoint(x: bounds.minX + point.x, y: bounds.minY + point.y), proposal: .unspecified)
        }
    }

    private func arrange(_ subviews: Subviews, width: CGFloat) -> (origins: [CGPoint], width: CGFloat, height: CGFloat) {
        var origins: [CGPoint] = []
        var x: CGFloat = 0, y: CGFloat = 0, lineHeight: CGFloat = 0, maxX: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > 0, x + size.width > width {
                x = 0
                y += lineHeight + 6
                lineHeight = 0
            }
            origins.append(CGPoint(x: x, y: y))
            x += size.width + spacing
            maxX = max(maxX, x - spacing)
            lineHeight = max(lineHeight, size.height)
        }
        return (origins, maxX, y + lineHeight)
    }
}

// MARK: - Shared styling

enum OverviewLinkedRowState: Equatable {
    case normal
    case emphasized
    case dimmed
}

extension View {
    func overviewLinked(_ state: OverviewLinkedRowState) -> some View {
        saturation(state == .dimmed ? 0 : 1)
            .opacity(state == .dimmed ? 0.4 : 1)
    }

    /// The card surface. Rows are clipped to its rounded shape so a row's hover fill
    /// stays inside the corners.
    func overviewCard() -> some View {
        let shape = RoundedRectangle(cornerRadius: Theme.Radius.lg, style: .continuous)
        return background(shape.fill(Theme.surfaceSecondary))
            .clipShape(shape)
            .overlay(shape.strokeBorder(Theme.divider.opacity(0.7)))
            .shadow(color: .black.opacity(0.05), radius: 6, y: 2)
    }

    /// Rolls a size to its new value instead of snapping on each update.
    func overviewNumberTransition<V: Equatable>(_ value: V, reduceMotion: Bool) -> some View {
        monospacedDigit()
            .contentTransition(reduceMotion ? .identity : .numericText())
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.45), value: value)
    }
}

#if DEBUG
/// `-uiTestOverviewFixture`: the bar's segments as the UI tests read them.
struct OverviewBarProbe: PreferenceKey {
    static let defaultValue = ""
    static func reduce(value: inout String, nextValue: () -> String) {
        let next = nextValue()
        if !next.isEmpty { value = next }
    }
}
#endif
