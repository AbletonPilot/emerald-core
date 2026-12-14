import AppKit
import SwiftUI
@preconcurrency import EmeraldRustFFI

/// Tips detail panel — surfaces the optimization tips engine's prioritized
/// recommendations behind a system-health hero gauge. Mirrors CleanMyMac v5's
/// recommendations surface.
///
/// State is driven by ``TipsViewModel`` (loading / loaded / failed). Tips load
/// on `.task` and on the retry button; there is no polling — the report is a
/// point-in-time snapshot the user refreshes deliberately.
struct TipsView: View {
    @StateObject private var viewModel = TipsViewModel()

    var body: some View {
        ScrollView {
            VStack(spacing: Theme.Spacing.xl) {
                ScreenHeader(
                    icon: "lightbulb.fill",
                    tint: Theme.Tile.emerald,
                    title: String(localized: "tips.title"),
                    subtitle: String(localized: "tips.subtitle")
                )
                switch viewModel.phase {
                case .loading:
                    loadingView
                case .loaded:
                    healthCard
                    if viewModel.tips.isEmpty {
                        emptyView
                    } else {
                        tipsList
                    }
                case .failed(let message):
                    errorView(message)
                }
            }
            .padding(Theme.Spacing.xl)
            .frame(maxWidth: .infinity, alignment: .top)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "tips.title"))
        .task { await viewModel.refresh() }
    }

    // MARK: - Loading / Empty / Error

    private var loadingView: some View {
        VStack(spacing: Theme.Spacing.md) {
            ProgressView()
                .controlSize(.large)
            Text(String(localized: "tips.loading"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .frame(maxWidth: .infinity, minHeight: 320)
    }

    private var emptyView: some View {
        VStack(spacing: Theme.Spacing.md) {
            Image(systemName: "checkmark.seal.fill")
                .font(.system(size: 48))
                .foregroundStyle(Theme.scoreExcellent)
            Text(String(localized: "tips.empty.title"))
                .font(Theme.Font.sectionHeader)
            Text(String(localized: "tips.empty.body"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity, minHeight: 200)
    }

    private func errorView(_ message: String) -> some View {
        VStack(spacing: Theme.Spacing.md) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 40))
                .foregroundStyle(Theme.danger)
            Text(String(localized: "tips.error.title"))
                .font(Theme.Font.sectionHeader)
            Text(message)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
            EmeraldButton(
                title: String(localized: "tips.error.retry"),
                icon: "arrow.clockwise",
                style: .secondary
            ) {
                Task { await viewModel.refresh() }
            }
        }
        .frame(maxWidth: .infinity, minHeight: 320)
    }

    // MARK: - Health hero

    private var healthCard: some View {
        HStack(spacing: Theme.Spacing.xl) {
            HealthScoreGauge(score: viewModel.healthScore)
                .frame(width: 132, height: 132)

            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                Text(String(localized: "tips.section.health"))
                    .font(Theme.Font.sectionHeader)
                Text(String(localized: "tips.health.subtitle"))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
                if !viewModel.tips.isEmpty {
                    Label(
                        tipsCountLabel(viewModel.tips.count),
                        systemImage: "lightbulb.fill"
                    )
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.warning)
                }
            }
            Spacer()
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: Theme.speed)
    }

    // MARK: - Tips list

    private var tipsList: some View {
        VStack(spacing: Theme.Spacing.md) {
            // Stable identity keyed on the tip's content (not array offset) so
            // priority re-sorting tracks the same logical card across refreshes.
            ForEach(viewModel.tips, id: \.stableTipID) { tip in
                TipCard(tip: tip)
            }
        }
    }

    // MARK: - Formatting

    private func tipsCountLabel(_ count: Int) -> String {
        // localizedStringWithFormat applies the locale's %d rules safely even if
        // a translation reorders or pluralizes — no manual %d substitution.
        String.localizedStringWithFormat(String(localized: "tips.count"), count)
    }
}

// MARK: - FfiTip identity

private extension FfiTip {
    /// Stable per-card identity for the tips list. Pairs priority + title so a
    /// re-sort (or a tip dropping out) doesn't make SwiftUI reuse a card's
    /// state across two different recommendations.
    var stableTipID: String { "\(priority)|\(title)" }
}

// MARK: - HealthScoreGauge

/// Circular health-score ring. Colour escalates as the score drops, matching
/// the score tints used elsewhere (Battery / Speed).
private struct HealthScoreGauge: View {
    let score: Int

    private var fraction: Double { min(max(Double(score) / 100.0, 0), 1) }

    private var tint: Color {
        switch score {
        case 90...: return Theme.scoreExcellent
        case 70..<90: return Theme.scoreGood
        case 50..<70: return Theme.scoreFair
        default: return Theme.scorePoor
        }
    }

    var body: some View {
        ZStack {
            Circle()
                .stroke(Theme.surfaceTertiary, lineWidth: 12)
            Circle()
                .trim(from: 0, to: fraction)
                .stroke(tint, style: StrokeStyle(lineWidth: 12, lineCap: .round))
                .rotationEffect(.degrees(-90))
            VStack(spacing: 0) {
                Text("\(score)")
                    .font(.system(size: 34, weight: .bold, design: .rounded))
                    .monospacedDigit()
                    .foregroundStyle(tint)
                Text(String(localized: "tips.score.denominator"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(String(localized: "tips.section.health"))
        .accessibilityValue("\(score) \(String(localized: "tips.score.denominator"))")
    }
}

// MARK: - TipCard

/// One recommendation: priority chip + category, title, description, and the
/// suggested CLI action with a copy button.
private struct TipCard: View {
    let tip: FfiTip

    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            HStack(spacing: Theme.Spacing.sm) {
                priorityChip
                Label(localizedCategory(tip.category), systemImage: categoryIcon(tip.category))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                Spacer()
            }

            Text(tip.title)
                .font(Theme.Font.cardTitle)

            Text(tip.description)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)

            if let action = tip.action, !action.isEmpty {
                actionRow(action)
            }
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: Theme.speed)
        .accessibilityElement(children: .combine)
    }

    /// Tinted badge: saturated priority colour on a light tint of itself. This
    /// keeps strong contrast for every priority (white-on-orange/green failed
    /// WCAG AA) while still colour-coding severity.
    private var priorityChip: some View {
        let color = priorityColor(tip.priority)
        return Text(localizedPriority(tip.priority))
            .font(Theme.Font.caption.weight(.semibold))
            .foregroundStyle(color)
            .padding(.horizontal, Theme.Spacing.sm)
            .padding(.vertical, 2)
            .background(Capsule().fill(color.opacity(0.16)))
    }

    private func actionRow(_ action: String) -> some View {
        HStack(spacing: Theme.Spacing.sm) {
            Text(action)
                .font(.system(.caption, design: .monospaced))
                .foregroundStyle(.primary)
                .textSelection(.enabled)
                .lineLimit(2)
                .truncationMode(.middle)
            Spacer()
            Button {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(action, forType: .string)
                copied = true
                // Transient confirmation — revert after 2s so the button
                // doesn't read "Copied" forever.
                Task {
                    try? await Task.sleep(nanoseconds: 2_000_000_000)
                    copied = false
                }
            } label: {
                Label(
                    copied ? String(localized: "tips.action.copied") : String(localized: "tips.action.copy"),
                    systemImage: copied ? "checkmark" : "doc.on.doc"
                )
                .font(Theme.Font.caption)
            }
            .buttonStyle(.borderless)
            .foregroundStyle(copied ? Theme.scoreExcellent : Theme.info)
        }
        .padding(Theme.Spacing.sm)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .fill(Theme.surfaceTertiary)
        )
    }

    // MARK: - String mapping (Rust → localized / SF Symbol)

    private func localizedPriority(_ priority: String) -> String {
        switch priority {
        case "Critical": return String(localized: "tips.priority.critical")
        case "High": return String(localized: "tips.priority.high")
        case "Medium": return String(localized: "tips.priority.medium")
        case "Low": return String(localized: "tips.priority.low")
        default: return priority
        }
    }

    private func priorityColor(_ priority: String) -> Color {
        switch priority {
        case "Critical": return Theme.danger
        case "High": return Theme.warning
        case "Medium": return Theme.info
        case "Low": return Theme.scoreExcellent
        default: return Theme.textSecondary
        }
    }

    /// Map the Rust `TipCategory::name()` string to a localized label.
    private func localizedCategory(_ category: String) -> String {
        switch category {
        case "Memory": return String(localized: "tips.category.memory")
        case "Disk Space": return String(localized: "tips.category.diskSpace")
        case "Cleanup": return String(localized: "tips.category.cleanup")
        case "Startup": return String(localized: "tips.category.startup")
        case "Maintenance": return String(localized: "tips.category.maintenance")
        case "Security": return String(localized: "tips.category.security")
        case "Battery": return String(localized: "tips.category.battery")
        case "Network": return String(localized: "tips.category.network")
        case "Applications": return String(localized: "tips.category.applications")
        default: return category
        }
    }

    private func categoryIcon(_ category: String) -> String {
        switch category {
        case "Memory": return "memorychip"
        case "Disk Space": return "internaldrive"
        case "Cleanup": return "paintbrush"
        case "Startup": return "power"
        case "Maintenance": return "wrench.and.screwdriver"
        case "Security": return "shield"
        case "Battery": return "battery.100"
        case "Network": return "network"
        case "Applications": return "square.grid.2x2"
        default: return "lightbulb"
        }
    }
}
