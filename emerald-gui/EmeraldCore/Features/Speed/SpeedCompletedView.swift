import SwiftUI
import EmeraldRustFFI

/// Completed-state summary for the Speed flow — success/fail breakdown,
/// per-recommendation status rows, and an error disclosure list.
///
/// Pure presentational component — owns no state, takes results + a restart
/// closure. Extracted from ``SpeedView`` to keep the parent under the 800L
/// file cap.
struct SpeedCompletedView: View {
    let results: [FfiPerformanceResult]
    let onRestart: () -> Void

    var body: some View {
        let succeeded = results.filter { $0.status == .completed }.count
        let failed = results.count - succeeded
        let totalFreed = results
            .filter { $0.measurement == .measured }
            .compactMap(\.freedBytes)
            .reduce(0, +)
        let errors = results.filter { $0.status != .completed }.map(\.message)

        return VStack(spacing: Theme.Spacing.xl) {
            Image(systemName: failed == 0 ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                .font(.system(size: 56))
                .foregroundStyle(failed == 0 ? Theme.success : Theme.warning)
                .symbolRenderingMode(.hierarchical)

            Text(failed == 0 ? String(localized: "speed.completed.title") : String(localized: "speed.completed.partial"))
                .font(Theme.Font.sectionHeader)

            HStack(spacing: Theme.Spacing.lg) {
                StatPill(
                    icon: "checkmark.circle.fill",
                    value: "\(succeeded)",
                    label: String(localized: "common.completed"),
                    color: Theme.success,
                    countUp: .integer(succeeded)
                )
                if totalFreed > 0 {
                    StatPill(
                        icon: "internaldrive",
                        value: totalFreed.formattedBytes,
                        label: String(localized: "common.stat.freed"),
                        color: Theme.emerald,
                        countUp: .bytes(totalFreed)
                    )
                }
                if failed > 0 {
                    StatPill(
                        icon: "xmark.circle.fill",
                        value: "\(failed)",
                        label: String(localized: "common.failed"),
                        color: Theme.danger
                    )
                }
            }

            if !results.isEmpty {
                optimizationBreakdown
            }

            if !errors.isEmpty {
                errorDisclosure(errors)
            }

            EmeraldButton(title: "Diagnose Again", icon: "arrow.clockwise", style: .secondary) {
                onRestart()
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(accessibilitySummary)
    }

    /// Per-optimization results breakdown
    private var optimizationBreakdown: some View {
        VStack(spacing: Theme.Spacing.xs) {
            ForEach(Array(results.enumerated()), id: \.offset) { index, result in
                HStack(spacing: Theme.Spacing.md) {
                    Image(systemName: result.status == .completed ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                        .font(.system(size: 14))
                        .foregroundStyle(result.status == .completed ? Theme.success : Theme.warning)

                    Text(result.taskName)
                        .font(Theme.Font.body)
                        .frame(minWidth: 120, alignment: .leading)

                    Spacer()

                    if result.measurement == .measured, let freed = result.freedBytes, freed > 0 {
                        CountUpText.bytes(freed)
                            .font(Theme.Font.body)
                            .foregroundStyle(Theme.emerald)
                    }

                    Text(statusLabel(result.status))
                        .font(Theme.Font.caption)
                        .foregroundStyle(result.status == .completed ? Theme.success : Theme.warning)
                }
                .padding(.vertical, Theme.Spacing.xs)
                .staggered(index: index)
            }
        }
        .padding(Theme.Spacing.md)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .fill(Theme.surfaceSecondary)
        )
    }

    private func statusLabel(_ status: FfiPerformanceStatus) -> String {
        switch status {
        case .completed: return String(localized: "common.done")
        case .partial: return "Partially completed"
        case .permissionDenied: return "Permission denied"
        case .cancelled: return String(localized: "common.cancelled")
        case .timedOut: return "Timed out"
        case .failed: return String(localized: "common.failed")
        }
    }

    private func errorDisclosure(_ errors: [String]) -> some View {
        DisclosureGroup {
            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                ForEach(errors, id: \.self) { error in
                    HStack(alignment: .top, spacing: Theme.Spacing.sm) {
                        Image(systemName: "exclamationmark.circle.fill")
                            .font(.system(size: 12))
                            .foregroundStyle(Theme.warning)

                        Text(error)
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.textSecondary)
                            .lineLimit(2)
                    }
                }
            }
            .padding(.top, Theme.Spacing.xs)
        } label: {
            HStack(spacing: Theme.Spacing.sm) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.system(size: 14))
                    .foregroundStyle(Theme.warning)

                Text(String(format: String(localized: errors.count == 1 ? "errors.occurred.singular" : "errors.occurred"), errors.count))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.warning)
            }
        }
        .padding(Theme.Spacing.md)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .fill(Theme.warning.opacity(0.08))
        )
    }

    private var accessibilitySummary: String {
        let succeeded = results.filter { $0.status == .completed }.count
        let failed = results.count - succeeded
        let totalFreed = results
            .filter { $0.measurement == .measured }
            .compactMap(\.freedBytes)
            .reduce(0, +)
        var parts = [String(format: String(localized: "speed.summary.completed"), succeeded)]
        if totalFreed > 0 { parts.append(String(format: String(localized: "common.summary.freed"), totalFreed.formattedBytes)) }
        if failed > 0 { parts.append(String(format: String(localized: "common.summary.failed"), failed)) }
        return parts.joined(separator: ", ")
    }
}
