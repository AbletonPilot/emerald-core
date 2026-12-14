import SwiftUI

/// The completion state of every cleanup flow, as a ``ResultSummary``: the outcome in one line,
/// what moved and the sentence that keeps it honest (Trash still uses space) in grey, one next
/// step, and the counts, capacity reading and errors folded under Details. Calm only for a full
/// success; a partial or stopped run is neutral, and only a run that needs recovery asks for
/// attention.
///
/// ```swift
/// CleanupResultView(summary: cleanSummary, originalSize: scanResult.totalRecoverableSpace)
/// ```
/// Scanning again is the screen's ``ResultBar``, never a button in this card.
/// ```swift
/// ```
struct CleanupResultView: View {

    /// Cleanup operation statistics
    let summary: CleanSummary

    /// Headline for a complete success (default: "Cleanup Complete")
    var title: String = String(localized: "cleanupResult.title.default")

    /// SF Symbol for the success emblem
    var icon: String = "checkmark"

    /// Accent for the reclaimed bar
    var accentColor: Color = Theme.accent

    /// Original total recoverable size from scan, for percentage calculation.
    /// When provided, a space-reclaimed percentage bar is displayed.
    var originalSize: UInt64?

    /// Absent where the card is shown on its own (previews, tests).
    @Environment(AppState.self) private var appState: AppState?

    var body: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if let heroBytes { hero(heroBytes) }
            ResultSummary(
                tone: tone,
                conclusion: displayTitle,
                note: summaryNote,
                nextStep: summary.isSuccess ? String(localized: "result.nothingToDo") : nil,
                identifier: "cleanupResult"
            ) { details }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(accessibilitySummary)
        // The sidebar's "moved to the Trash by Emerald" reads the records again.
        .onAppear { appState?.noteCleanupFinished() }
    }

    /// Purge's completion: the size the run removed, big, in the words of its mode, with what it
    /// has room for and how long it took. A preview or a run that removed nothing shows none.
    var heroBytes: UInt64? {
        // A core Trash receipt counts its move only as ready to reclaim, not as removed.
        let bytes = max(summary.logicalBytesRemoved, summary.bytesReadyToReclaim)
        guard !summary.isDryRun, bytes > 0 else { return nil }
        return bytes
    }

    var heroCaption: String {
        if summary.isMixed { return String(localized: "cleanupResult.hero.mixed") }
        return String(localized: summary.mode == .trash ? "cleanupResult.hero.trash" : "cleanupResult.hero.deleted")
    }

    /// "Done in 0.3 seconds", "12 seconds", "1 minute, 23 seconds", as Purge words it.
    static func doneInText(seconds: Double) -> String {
        let seconds = max(seconds, 0.1)  // Purge never says "0.0 seconds"
        let taken: String
        if seconds < 60 {
            let shown = seconds < 1 ? (seconds * 10).rounded() / 10 : seconds.rounded(.down)
            taken = Measurement(value: shown, unit: UnitDuration.seconds).formatted(.measurement(
                width: .wide, usage: .asProvided,
                numberFormatStyle: .number.precision(.fractionLength(seconds < 1 ? 1 : 0))))
        } else {
            taken = Duration.seconds(Int(seconds)).formatted(.units(allowed: [.minutes, .seconds], width: .wide))
        }
        return String(format: String(localized: "cleanupResult.doneIn"), taken)
    }

    private func hero(_ bytes: UInt64) -> some View {
        VStack(spacing: Theme.Spacing.sm) {
            Image(systemName: summary.isSuccess ? "checkmark.circle.fill"
                  : (summary.isCancelled ? "stop.circle.fill" : "exclamationmark.circle.fill"))
                .font(.system(size: 52, weight: .semibold))
                .foregroundStyle(summary.isSuccess ? Theme.success : Theme.textSecondary)
                .accessibilityHidden(true)
            Text(bytes.formattedBytes)
                .font(.system(size: 44, weight: .bold, design: .rounded))
                .monospacedDigit()
            Text(heroCaption)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
            if let comparison = SizeComparison.line(for: bytes, afterEmptyingTrash: summary.bytesReadyToReclaim > 0) {
                Label(comparison.text, systemImage: comparison.symbol)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            Text(Self.doneInText(seconds: summary.durationSecs))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, Theme.Spacing.md)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("cleanupResult.hero")
    }

    var tone: ResultTone {
        if summary.needsRecovery { return .attention }
        return summary.isSuccess ? .calm : .neutral
    }

    /// What moved and how much (with what failed or was not tried when the run did not finish),
    /// the guidance for what remains, and the sentence that keeps the size honest.
    var summaryNote: String {
        var counts = ["\(summary.filesMetricLabel): \(summary.displayedFileCount)"]
        if showsOutcomeInNote, let outcome = summary.controlledOutcome {
            counts.append("\(String(localized: "cleanupResult.stat.failed")): \(outcome.failedFiles.map(String.init) ?? "—")")
            counts.append("\(String(localized: "cleanupResult.stat.notAttempted")): \(outcome.notAttemptedFiles.map(String.init) ?? "—")")
        }
        if summary.isMixed {
            counts.append("\(String(localized: "cleanupResult.stat.deletedAtOnce")): \(summary.bytesDeletedAtOnce.formattedBytes)")
            counts.append("\(summary.trashSizeMetricLabel): \(summary.bytesReadyToReclaim.formattedBytes)")
        } else {
            counts.append("\(primaryMetric.label): \(primaryMetric.bytes.formattedBytes)")
        }
        return [counts.joined(separator: " · "), summary.followUpGuidance, coreNote].compactMap { $0 }.joined(separator: "\n")
    }

    /// A run that did not finish says what failed or was not tried up front, not under Details.
    private var showsOutcomeInNote: Bool { !summary.isSuccess }

    private var details: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            // One row when it fits, stacked in long translations.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Theme.Spacing.sm) { pills }
                VStack(alignment: .leading, spacing: Theme.Spacing.sm) { pills }
            }
            if let capacity = capacityReading {
                ResultDetailLine(text: capacity)
                    .accessibilityIdentifier("cleanupResult.capacity")
            }
            if let originalSize, originalSize > 0, reportsLogicalRemoval {
                reclaimedPercentage(original: originalSize)
            }
            if !summary.errors.isEmpty {
                errorSection
            }
        }
    }

    @ViewBuilder
    private var pills: some View {
        if !showsOutcomeInNote, let outcome = summary.controlledOutcome {
            outcomeCount(outcome.failedFiles, label: String(localized: "cleanupResult.stat.failed"),
                         identifier: "cleanupResult.failedFiles")
            outcomeCount(outcome.notAttemptedFiles, label: String(localized: "cleanupResult.stat.notAttempted"),
                         identifier: "cleanupResult.notAttemptedFiles")
        }
        pill(icon: "clock", label: String(localized: "cleanupResult.stat.duration"), value: formattedDuration,
             identifier: "cleanupResult.duration") {
            Text(formattedDuration)
        }
    }

    /// The size the headline counts up to, and what it is.
    private var primaryMetric: (bytes: UInt64, label: String, identifier: String) {
        if summary.isDryRun { return (summary.bytesFreed, previewBytesLabel, "cleanupResult.previewBytes") }
        if summary.mode == .trash {
            return (summary.bytesReadyToReclaim, summary.trashSizeMetricLabel, "cleanupResult.readyToReclaim")
        }
        return (summary.logicalBytesRemoved, String(localized: "cleanupResult.stat.logicalRemoved"), "cleanupResult.logicalRemoved")
    }

    /// The sentence that keeps the size honest: Trash still uses the space, a preview changed
    /// nothing, APFS may not return logically removed bytes at once.
    private var coreNote: String? {
        if summary.isDryRun { return String(localized: "cleanupResult.stat.previewNote") }
        // Anything moved to the Trash: the one line that says the space comes back only later.
        if summary.mode == .trash || summary.isMixed {
            return summary.bytesReadyToReclaim > 0 ? String(localized: "cleanupResult.trashDetail") : nil
        }
        return reportsLogicalRemoval ? String(localized: "cleanupResult.stat.apfsNote") : nil
    }

    /// What macOS reported for free space after the run, or that it could not be measured.
    private var capacityReading: String? {
        guard !summary.isDryRun else { return nil }
        if summary.availableCapacityMeasured {
            return "\(String(localized: "cleanupResult.stat.availableCapacity")): \(summary.availableCapacityDelta.formattedBytes)"
        }
        return String(localized: "cleanupResult.stat.capacityUnavailable")
    }

    private var reportsLogicalRemoval: Bool {
        !summary.isDryRun && (summary.mode == .permanentDelete || summary.mode == .secureDelete)
    }

    var displayTitle: String {
        if summary.controlledOutcome != nil, !summary.isSuccess { return summary.completionTitle }
        if summary.isPartial { return summary.completionTitle }  // "Nothing Was Cleaned" when nothing was
        return summary.isDryRun && title == String(localized: "cleanupResult.title.default")
            ? String(localized: "cleanupResult.title.preview")
            : title
    }

    var displayIcon: String {
        summary.isCancelled ? "stop.fill" : (summary.isPartial ? "exclamationmark.triangle.fill" : icon)
    }

    private func outcomeCount(_ count: UInt64?, label: String, identifier: String) -> some View {
        let value = count.map(String.init) ?? "—"
        return pill(icon: "doc.text", label: label, value: value, identifier: identifier) {
            Text(value)
        }
    }

    private var previewBytesLabel: String {
        if summary.mode == .trash { return String(localized: "cleanupResult.stat.wouldTrash") }
        return String(localized: "cleanupResult.stat.dataWouldRemove")
    }

    /// One fact: the value first, its label after. `value` is read to VoiceOver, so assistive
    /// tech never hears a mid-count-up number.
    private func pill(
        icon: String,
        label: String,
        value: String,
        identifier: String,
        @ViewBuilder content: () -> some View
    ) -> some View {
        HStack(spacing: 6) {
            Image(systemName: icon)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(Theme.textSecondary)
            content()
                .font(.system(size: 14, weight: .semibold, design: .rounded))
                .foregroundStyle(Theme.textPrimary)
                .monospacedDigit()
            Text(label)
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(Capsule().fill(Theme.textPrimary.opacity(0.06)))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(label): \(value)")
        .accessibilityIdentifier(identifier)
    }

    // MARK: - Reclaimed Percentage

    private func reclaimedPercentage(original: UInt64) -> some View {
        let fraction = min(Double(summary.logicalBytesRemoved) / Double(original), 1.0)
        let percentage = Int(fraction * 100)

        return VStack(spacing: Theme.Spacing.sm) {
            HStack {
                Text(String(localized: "cleanupResult.logicalRemoved"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                Spacer()
                Text(String(format: String(localized: "cleanupResult.reclaimedPercent"), percentage))
                    .font(Theme.Font.caption)
                    .foregroundStyle(accentColor)
            }

            GeometryReader { geometry in
                ZStack(alignment: .leading) {
                    RoundedRectangle(cornerRadius: Theme.Radius.sm)
                        .fill(accentColor.opacity(0.15))

                    RoundedRectangle(cornerRadius: Theme.Radius.sm)
                        .fill(accentColor)
                        .frame(width: geometry.size.width * fraction)
                }
            }
            .frame(height: 8)
        }
        .padding(.horizontal, Theme.Spacing.lg)
        .accessibilityLabel(String(format: String(localized: "cleanupResult.reclaimed.a11y"), percentage))
    }

    // MARK: - Error Section

    /// How many items were not moved. The engine's own lines are English and can name a path,
    /// so they are counted here, never shown.
    private var errorSection: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            Text(String(format: String(localized: String.LocalizationValue(summary.errors.count == 1 ? "cleanupResult.errors.singular" : "cleanupResult.errors")), summary.errors.count))
                .font(Theme.Font.caption.weight(.semibold))
                .foregroundStyle(Theme.textSecondary)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(String(format: String(localized: "cleanupResult.errors.a11y"), summary.errors.count))
    }

    // MARK: - Formatting

    private var formattedDuration: String {
        if summary.durationSecs < 1.0 {
            return String(format: "%.0fms", summary.durationSecs * 1000)
        } else if summary.durationSecs < 60.0 {
            return String(format: "%.1fs", summary.durationSecs)
        } else {
            let minutes = Int(summary.durationSecs) / 60
            let seconds = Int(summary.durationSecs) % 60
            return "\(minutes)m \(seconds)s"
        }
    }

    // MARK: - Accessibility

    var accessibilitySummary: String {
        var parts = [displayTitle]
        parts.append("\(summary.filesMetricLabel): \(summary.displayedFileCount)")
        if let outcome = summary.controlledOutcome {
            parts.append("\(String(localized: "cleanupResult.stat.failed")): \(outcome.failedFiles.map(String.init) ?? "—")")
            parts.append("\(String(localized: "cleanupResult.stat.notAttempted")): \(outcome.notAttemptedFiles.map(String.init) ?? "—")")
        }
        if summary.isDryRun {
            parts.append("\(previewBytesLabel): \(summary.bytesFreed.formattedBytes)")
        } else if summary.isMixed {
            parts.append("\(String(localized: "cleanupResult.stat.deletedAtOnce")): \(summary.bytesDeletedAtOnce.formattedBytes)")
            parts.append("\(summary.trashSizeMetricLabel): \(summary.bytesReadyToReclaim.formattedBytes)")
        } else if summary.mode == .trash {
            parts.append("\(summary.trashSizeMetricLabel): \(summary.bytesReadyToReclaim.formattedBytes)")
        } else {
            parts.append("\(String(localized: "cleanupResult.stat.logicalRemoved")): \(summary.logicalBytesRemoved.formattedBytes)")
        }
        if summary.isDryRun {
            parts.append(String(localized: "cleanupResult.stat.previewNote"))
        } else if summary.availableCapacityMeasured {
            parts.append("\(String(localized: "cleanupResult.stat.availableCapacity")): \(summary.availableCapacityDelta.formattedBytes)")
        } else {
            parts.append(String(localized: "cleanupResult.stat.capacityUnavailable"))
        }
        if !summary.isDryRun, summary.mode == .trash || summary.isMixed {
            parts.append(String(localized: "cleanupResult.trashDetail"))
        }
        if let guidance = summary.followUpGuidance { parts.append(guidance) }
        parts.append(String(format: String(localized: "cleanupResult.a11y.in"), formattedDuration))
        if !summary.errors.isEmpty {
            parts.append(String(format: String(localized: "cleanupResult.a11y.errors"), summary.errors.count))
        }
        return parts.joined(separator: ", ")
    }
}

// MARK: - Previews

#Preview("Success — Large Cleanup") {
    CleanupResultView(
        summary: CleanSummary(
            filesDeleted: 1_547,
            bytesFreed: 4_831_838_208,
            durationSecs: 12.3,
            errors: []
        ),
        title: "System Junk Cleaned",
        originalSize: 5_368_709_120
    )
    .frame(width: 600, height: 500)
    .padding()
}

#Preview("With Errors") {
    CleanupResultView(
        summary: CleanSummary(
            filesDeleted: 42,
            bytesFreed: 536_870_912,
            durationSecs: 2.1,
            errors: [
                "Permission denied: /Library/Caches/system.db",
                "File in use: /tmp/locked.plist"
            ]
        ),
        accentColor: Theme.cleanup
    )
    .frame(width: 600, height: 500)
    .padding()
}

#Preview("Trash Emptied") {
    CleanupResultView(
        summary: CleanSummary(
            filesDeleted: 203,
            bytesFreed: 1_073_741_824,
            durationSecs: 0.8,
            errors: []
        ),
        title: "Trash Emptied",
        icon: "trash.fill"
    )
    .frame(width: 600, height: 500)
    .padding()
}

#Preview("Sub-second Duration") {
    CleanupResultView(
        summary: CleanSummary(
            filesDeleted: 3,
            bytesFreed: 1024,
            durationSecs: 0.045,
            errors: []
        )
    )
    .frame(width: 600, height: 400)
    .padding()
}

#Preview("Long Duration") {
    CleanupResultView(
        summary: CleanSummary(
            filesDeleted: 50_000,
            bytesFreed: 21_474_836_480,
            durationSecs: 185.7,
            errors: []
        ),
        title: "Deep Clean Complete",
        originalSize: 21_474_836_480
    )
    .frame(width: 600, height: 500)
    .padding()
}
