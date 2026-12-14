// The header follows Purge's scan tabs (https://github.com/jithin-sabu/purge-app, commit 291efb5):
// purge/Views/SafetyFilterBar.swift (chips with counts, ⌥⌘1…, the tri-state Select All and the
// sort menu), purge/Models/SafeFirstSelectAll.swift (safe rows first) and
// purge/ContentView.swift:738-740 ("N items · X recoverable").
// MIT License, Copyright (c) 2026 Jithin Sabu.

import AppKit
import SwiftUI

/// Which rows a list shows by how safe they are to clean.
enum SafetyFilter: String, CaseIterable, Identifiable {
    case all, safe, checkFirst

    var id: String { rawValue }

    var title: String {
        switch self {
        case .all: String(localized: "resultHeader.filter.all")
        case .safe: String(localized: "resultHeader.filter.safe")
        case .checkFirst: String(localized: "resultHeader.filter.checkFirst")
        }
    }

    var symbol: String {
        switch self {
        case .all: "square.grid.2x2"
        case .safe: "checkmark.shield"
        case .checkFirst: "exclamationmark.triangle"
        }
    }

    func matches(isSafe: Bool) -> Bool {
        switch self {
        case .all: true
        case .safe: isSafe
        case .checkFirst: !isSafe
        }
    }

    /// The chips for a list, each with how many rows it shows.
    static func chips(safe: Int, checkFirst: Int) -> [ResultChip] {
        [ResultChip(id: SafetyFilter.all.id, title: SafetyFilter.all.title, count: safe + checkFirst, symbol: SafetyFilter.all.symbol),
         ResultChip(id: SafetyFilter.safe.id, title: SafetyFilter.safe.title, count: safe, symbol: SafetyFilter.safe.symbol),
         ResultChip(id: SafetyFilter.checkFirst.id, title: SafetyFilter.checkFirst.title, count: checkFirst,
                    symbol: SafetyFilter.checkFirst.symbol)]
    }
}

/// What Select All does. On the All filter, with Check first rows in the list, the checkbox takes
/// the safe rows only; adding the Check first rows takes a second click, on a link that says how
/// many there are and how much they hold, so one click never sweeps a Check first row into a
/// cleanup. Elsewhere it selects every row, and clears them once all are selected.
struct SafeFirstSelectAll {
    struct Entry {
        let key: String
        let isSafe: Bool
        let isSelected: Bool
        let bytes: UInt64
    }

    struct Change: Equatable {
        var select: [String] = []
        var deselect: [String] = []

        func applied(to selection: Set<String>) -> Set<String> {
            selection.union(select).subtracting(deselect)
        }
    }

    enum State { case none, mixed, all }

    let entries: [Entry]
    /// True on the All filter when the list has Check first rows.
    let isSafeFirst: Bool

    init(entries: [Entry], filter: SafetyFilter) {
        self.entries = entries
        isSafeFirst = filter == .all && entries.contains { !$0.isSafe }
    }

    private var safeEntries: [Entry] { entries.filter(\.isSafe) }

    var state: State {
        let selected = entries.count(where: \.isSelected)
        if selected == 0 { return .none }
        return selected == entries.count ? .all : .mixed
    }

    var title: String {
        String(localized: isSafeFirst && state != .all ? "resultHeader.selectAllSafe" : "common.selectAll")
    }

    /// Off when a click could do nothing: an empty list, or only Check first rows on the All
    /// filter with nothing selected yet.
    var isEnabled: Bool {
        guard !entries.isEmpty else { return false }
        if isSafeFirst, safeEntries.isEmpty { return state != .none }
        return true
    }

    func toggled() -> Change {
        if isSafeFirst {
            if safeEntries.allSatisfy(\.isSelected) {
                return Change(deselect: entries.filter(\.isSelected).map(\.key))
            }
            return Change(select: safeEntries.filter { !$0.isSelected }.map(\.key))
        }
        if state == .all { return Change(deselect: entries.map(\.key)) }
        return Change(select: entries.filter { !$0.isSelected }.map(\.key))
    }

    /// Shows on the All filter once every safe row is selected while some Check first row is not.
    var checkFirstLink: (title: String, change: Change)? {
        guard isSafeFirst, safeEntries.allSatisfy(\.isSelected) else { return nil }
        let rows = entries.filter { !$0.isSafe && !$0.isSelected }
        guard !rows.isEmpty else { return nil }
        let bytes = rows.reduce(UInt64(0)) { $0 &+ $1.bytes }.formattedBytes
        let key = (safeEntries.isEmpty ? "resultHeader.selectCheckFirst" : "resultHeader.alsoSelectCheckFirst")
            + (rows.count == 1 ? ".one" : "")
        let title = rows.count == 1
            ? String(format: String(localized: String.LocalizationValue(key)), bytes)
            : String(format: String(localized: String.LocalizationValue(key)), rows.count, bytes)
        return (title, Change(select: rows.map(\.key)))
    }
}

/// One filter chip and how many rows it shows.
struct ResultChip: Identifiable, Equatable {
    let id: String
    let title: String
    let count: Int
    var symbol: String?
    /// What the chip means, when the title alone does not say.
    var help: String?
}

/// One way to sort a list.
struct ResultSortOption: Identifiable, Equatable {
    let id: String
    let title: String
}

/// The top of every tool's result, as Purge's scan tabs have it: what was found in one line, the
/// filter chips with their counts, Select All and the sort. A tool shows the parts it has; a
/// read-only tool has no Select All.
struct ResultHeader: View {
    let tool: String
    /// nil where the screen already says what it found in its own words.
    let count: Int?
    /// What the rows free; nil for a tool that frees nothing.
    var bytes: UInt64?
    var chips: [ResultChip] = []
    var selectedChip: Binding<String>?
    var selectAll: SafeFirstSelectAll?
    var onSelect: ((SafeFirstSelectAll.Change) -> Void)?
    var sortOptions: [ResultSortOption] = []
    var selectedSort: Binding<String>?
    /// Selected rows a chip or search hides; "Deselect All" clears them too.
    var hiddenSelected = 0
    var deselectAll: (() -> Void)?

    /// One wording for what the rows free in every tool, deleted at once or moved to the Trash.
    static func summary(count: Int, bytes: UInt64?) -> String {
        let items = count == 1
            ? String(localized: "resultHeader.items.one")
            : String.localizedStringWithFormat(String(localized: "resultHeader.items"), count)
        guard let bytes, bytes > 0 else { return items }
        return items + " · " + String(format: String(localized: "resultHeader.toFree"), bytes.formattedBytes)
    }

    static func chipAccessibilityLabel(title: String, count: Int) -> String {
        count == 1 ? String(format: String(localized: "resultHeader.chip.a11y.one"), title)
            : String(format: String(localized: "resultHeader.chip.a11y"), title, count)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            if let count {
                Text(Self.summary(count: count, bytes: bytes))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
                    .monospacedDigit()
                    .accessibilityIdentifier("\(tool).header.summary")
            }
            if let selectedChip, !chips.isEmpty {
                // Wraps rather than scrolls, so no chip is ever out of sight in a long translation.
                FlowingLegend(spacing: Theme.Spacing.xs) {
                    ForEach(Array(chips.enumerated()), id: \.element.id) { index, chip in
                        chipButton(chip, index: index, selection: selectedChip)
                    }
                }
                .padding(.vertical, 2)
            }
            if (selectAll != nil && onSelect != nil) || (selectedSort != nil && !sortOptions.isEmpty) {
                HStack(spacing: Theme.Spacing.sm) {
                    if let selectAll, let onSelect { selectAllControl(selectAll, onSelect) }
                    Spacer(minLength: Theme.Spacing.sm)
                    if let selectedSort, !sortOptions.isEmpty { sortMenu(selectedSort) }
                }
                // As tall as the link, so the checkbox stays put as the link comes and goes.
                .frame(minHeight: 24)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("\(tool).header")
    }

    private func chipButton(_ chip: ResultChip, index: Int, selection: Binding<String>) -> some View {
        let isOn = selection.wrappedValue == chip.id
        return Button { selection.wrappedValue = chip.id } label: {
            HStack(spacing: 5) {
                if let symbol = chip.symbol {
                    Image(systemName: symbol).accessibilityHidden(true)
                }
                Text(chip.title)
                Text(chip.count.formatted()).monospacedDigit()
                    .foregroundStyle(isOn ? Theme.textPrimary : Theme.textSecondary)
            }
            .font(Theme.Font.caption.weight(.semibold))
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Capsule().fill(isOn ? Theme.accent.opacity(0.16) : Theme.surfaceSecondary))
            .overlay(Capsule().strokeBorder(isOn ? Theme.accent : Theme.divider, lineWidth: 1))
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .help(chip.help ?? chip.title)
        .modifier(ChipShortcut(index: index))
        .accessibilityLabel(Self.chipAccessibilityLabel(title: chip.title, count: chip.count))
        .accessibilityAddTraits(isOn ? .isSelected : [])
        .accessibilityIdentifier("\(tool).chip.\(chip.id)")
    }

    private func selectAllControl(_ model: SafeFirstSelectAll,
                                  _ apply: @escaping (SafeFirstSelectAll.Change) -> Void) -> some View {
        HStack(spacing: Theme.Spacing.xs) {
            // The second source holds "something is chosen", so a partial choice draws mixed.
            Toggle(sources: [Binding(get: { model.state == .all }, set: { _ in apply(model.toggled()) }),
                             .constant(model.state != .none)], isOn: \.self) { Text(model.title) }
                .toggleStyle(LightCheckboxStyle(showsLabel: true))
                .fixedSize()
            .disabled(!model.isEnabled)
            .accessibilityIdentifier("\(tool).selectAll")
            if let link = model.checkFirstLink {
                Button(link.title) { apply(link.change) }
                    .buttonStyle(.link)
                    .help(String(localized: "resultHeader.checkFirst.help"))
                    .accessibilityIdentifier("\(tool).selectCheckFirst")
            }
            if hiddenSelected > 0, let deselectAll {
                Button(String(localized: "common.deselectAll"), action: deselectAll)
                    .buttonStyle(.link)
                    .accessibilityIdentifier("\(tool).deselectAll")
            }
        }
    }

    /// Purge's sort: the order in use on the button ("↕ Size"), every order in the menu.
    private func sortMenu(_ selection: Binding<String>) -> some View {
        let current = sortOptions.first { $0.id == selection.wrappedValue } ?? sortOptions[0]
        return Menu {
            Picker(String(localized: "Sort"), selection: selection) {
                ForEach(sortOptions) { Text($0.title).tag($0.id) }
            }
            .pickerStyle(.inline)
            .labelsHidden()
        } label: {
            Label(current.title, systemImage: "arrow.up.arrow.down")
        }
        .menuStyle(.button)
        .fixedSize()
        .accessibilityLabel(String(format: String(localized: "resultHeader.sort.a11y"), current.title))
        .accessibilityIdentifier("\(tool).sort")
    }
}

extension Binding where Value == String {
    /// A filter or sort enum seen through its raw value, for ResultHeader's chips and sort.
    /// A key path, not get/set closures: those would capture the binding in @Sendable closures.
    init<T: RawRepresentable>(rawValue base: Binding<T>) where T.RawValue == String {
        self = base.rawString
    }
}

extension RawRepresentable where RawValue == String {
    /// The raw value, settable; a string that names no case leaves the value as it is.
    var rawString: String {
        get { rawValue }
        set { if let value = Self(rawValue: newValue) { self = value } }
    }
}

/// ⌥⌘1 … ⌥⌘9 pick the chips, as in Purge; ⌘1 … ⌘9 stay with the sidebar.
private struct ChipShortcut: ViewModifier {
    let index: Int

    func body(content: Content) -> some View {
        if index < 9 {
            content.keyboardShortcut(KeyEquivalent(Character("\(index + 1)")), modifiers: [.command, .option])
        } else {
            content
        }
    }
}

/// The app's checkbox: an emerald box when on or mixed, a clear outline when off, readable on
/// a dark window too (AppKit's box is about 1.3:1 there). Drawn by SwiftUI, so long lists keep no
/// AppKit button per row; one Tab stop that Space toggles. To assistive apps it is the native
/// checkbox, with its label and state, mixed included.
struct LightCheckboxStyle: ToggleStyle {
    /// Draws the label beside the box; off where the row lays its content out itself.
    var showsLabel = false
    /// Off for rows of a long list, so Tab goes from the list to the result bar's actions.
    var isFocusable = true
    @Environment(\.isEnabled) private var isEnabled
    /// Increased on a selected list row: the emerald box would vanish into the selection colour.
    @Environment(\.backgroundProminence) private var backgroundProminence

    func makeBody(configuration: Configuration) -> some View {
        let isMarked = configuration.isOn || configuration.isMixed
        HStack(spacing: 6) {
            Image(systemName: configuration.isMixed ? "minus.square.fill"
                  : configuration.isOn ? "checkmark.square.fill" : "square")
                .font(.system(size: 15))
                .foregroundStyle(backgroundProminence == .increased ? AnyShapeStyle(.white)
                                 : AnyShapeStyle(isMarked ? Theme.accent : Theme.textSecondary))
                .frame(width: 18, height: 18)
            if showsLabel { configuration.label }
        }
        .contentShape(Rectangle())
        .onTapGesture { if isEnabled { configuration.isOn.toggle() } }
        .opacity(isEnabled ? 1 : 0.4)
        .accessibilityRepresentation {
            // A second source holding the marked value makes a mixed box read as mixed.
            Toggle(sources: [configuration.$isOn, .constant(isMarked)], isOn: \.self) { configuration.label }
                .toggleStyle(.checkbox)
        }
        // Outside the representation, so keyboard focus lands on the checkbox VoiceOver reads.
        .focusable(isFocusable && isEnabled)
        .onKeyPress(.space) {
            configuration.isOn.toggle()
            return .handled
        }
    }
}
