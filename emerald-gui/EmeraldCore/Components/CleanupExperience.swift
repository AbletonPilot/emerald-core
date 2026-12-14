// The size comparison follows Purge's SizeComparisonCatalog (https://github.com/jithin-sabu/purge-app,
// commit 291efb5, purge/Utilities/SizeComparisonCatalog.swift) and the cleaning view its cleanup
// overlay (purge/Views/AppChrome.swift). MIT License, Copyright (c) 2026 Jithin Sabu.
// Emerald's anchors are generic things, never other companies' products.

import SwiftUI

/// What the freed space has room for ("Room for 2 HD movies"). Purge's rules: nothing under 5 MB,
/// counts from 1 to 20,000 rounded down, the anchor whose count lands nearest 2, and among the
/// near-best few the size itself picks one, so the same size always gives the same line.
enum SizeComparison {
    private struct Anchor {
        let bytes: Double
        let symbol: String
        /// "sizeCompare.<key>.one" and ".many".
        let key: String
    }

    private static let mib = 1024.0 * 1024
    private static let gib = 1024.0 * 1024 * 1024
    private static let anchors = [
        Anchor(bytes: 3 * mib, symbol: "photo", key: "photo"),
        Anchor(bytes: 8 * mib, symbol: "music.note", key: "song"),
        Anchor(bytes: 500 * mib, symbol: "app.badge", key: "app"),
        Anchor(bytes: 4 * gib, symbol: "film", key: "hdMovie"),
        Anchor(bytes: 12 * gib, symbol: "arrow.down.circle", key: "systemUpdate"),
        Anchor(bytes: 25 * gib, symbol: "tv", key: "movie4K"),
        Anchor(bytes: 100 * gib, symbol: "gamecontroller.fill", key: "game"),
    ]

    /// After a move to the Trash the room comes only once the Trash is emptied, and it says so.
    static func line(for bytes: UInt64, afterEmptyingTrash: Bool = false) -> (symbol: String, text: String)? {
        guard Double(bytes) >= 5 * mib else { return nil }
        let scored = anchors.compactMap { anchor -> (anchor: Anchor, count: Double, score: Double)? in
            let count = Double(bytes) / anchor.bytes
            guard count >= 1, count <= 20_000 else { return nil }
            return (anchor, count, abs(log10(count) - log10(2)))
        }
        guard let best = scored.min(by: { $0.score < $1.score }) else { return nil }
        let near = Array(scored.filter { $0.score <= best.score + 0.3 }.sorted { $0.score < $1.score }.prefix(3))
        // A hand-mixed index: Swift's Hasher is seeded per launch.
        let pick = near[Int(((UInt64(bytes) &* 2_654_435_761) >> 32) % UInt64(near.count))]
        let count = max(1, Int(pick.count.rounded(.down)))
        // Built as a plain String first: interpolating into a LocalizationValue makes it an argument.
        let key = "sizeCompare.\(pick.anchor.key)." + (count == 1 ? "one" : "many")
        let thing = String(format: String(localized: String.LocalizationValue(key)), count.formatted())
        return (pick.anchor.symbol, String(format: String(localized: afterEmptyingTrash ? "sizeCompare.roomForAfterTrash"
                                                                                         : "sizeCompare.roomFor"), thing))
    }
}

/// The size line beside a confirmation's buttons, as Purge's RemovalSizeLine words it: a move
/// to the Trash frees nothing until the Trash is emptied, so only what is deleted at once is
/// called freed. Each total is nil when nothing goes that way.
enum RemovalSizeLine {
    static func text(toTrash trash: UInt64?, deleted: UInt64?) -> String {
        switch (trash, deleted) {
        case let (trash?, deleted?):
            String(format: String(localized: "cleanupConfirm.freed.mixed"), trash.formattedBytes, deleted.formattedBytes)
        case let (nil, deleted?):
            String(format: String(localized: "cleanupConfirm.freed.delete"), deleted.formattedBytes)
        case let (trash, nil):
            String(format: String(localized: "cleanupConfirm.freed.trash"), (trash ?? 0).formattedBytes)
        }
    }
}

/// Cleaning, as Purge shows it: the size counting up to what is planned, a thin bar and what is
/// being cleaned. The running figure is the share of items done times the planned size; the
/// receipt gives the exact figure afterwards. Without progress from the engine the planned size
/// stays still and the bar runs on its own.
struct CleaningProgressView: View {
    let plannedBytes: UInt64
    let fraction: Double?
    var status: String?
    var stop: StateCardAction?
    var footnote: String?
    var identifier = "state.cleaning"

    @Environment(\.emeraldReduceMotion) private var reduceMotion
    /// Without progress the figure counts up once to the planned size as the view appears.
    @State private var appeared = false

    static func shownBytes(planned: UInt64, fraction: Double?) -> UInt64 {
        guard let fraction else { return planned }
        return UInt64(Double(planned) * min(max(fraction, 0), 1))
    }

    private var shown: UInt64 {
        if fraction == nil, !appeared, !reduceMotion { return 0 }
        return Self.shownBytes(planned: plannedBytes, fraction: fraction)
    }

    var body: some View {
        VStack(spacing: Theme.Spacing.md) {
            Spacer(minLength: 0)
            Text(String(localized: "scanFlow.status.cleaning"))
                .font(Theme.Font.sectionHeader)
            Text(shown.formattedBytes)
                .font(.system(size: 48, weight: .bold, design: .rounded))
                .monospacedDigit()
                .contentTransition(reduceMotion ? .identity : .numericText(value: Double(shown)))
                .animation(reduceMotion ? nil : .easeOut(duration: fraction == nil ? 0.8 : 0.3), value: shown)
                .accessibilityIdentifier("cleaning.figure")
            if fraction != nil {
                Text(String(format: String(localized: "cleaning.ofTotal"), plannedBytes.formattedBytes))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
            }
            Group {
                if let fraction {
                    ProgressView(value: min(max(fraction, 0), 1))
                } else {
                    ProgressView()
                }
            }
            .progressViewStyle(.linear)
            .tint(Theme.accent)
            .frame(maxWidth: 320)
            if let status {
                Text(status)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(2)
                    .multilineTextAlignment(.center)
            }
            if let stop {
                stop.button(style: .secondary, size: .medium)
            }
            if let footnote {
                Text(footnote)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .multilineTextAlignment(.center)
            }
            Spacer(minLength: 0)
        }
        .padding(Theme.Spacing.xl)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onAppear { appeared = true }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(identifier)
    }
}
