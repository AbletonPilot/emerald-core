import SwiftUI
@preconcurrency import EmeraldRustFFI

/// Battery Health detail panel — surfaces every field that the Rust
/// battery monitor returns (cycle count, design vs current capacity,
/// macOS condition, charge level, temperature, time remaining) in a
/// card-based layout. Mirrors CleanMyMac v5's Battery screen.
///
/// State is driven by ``BatteryHealthViewModel`` so the four branches
/// — loading, loaded, unavailable (desktop Mac), and error — stay
/// mutually exclusive. Refresh happens on `.task` and again on a
/// 30-second cadence so cycle count / charge level don't go stale
/// while the panel is visible.
struct BatteryHealthView: View {
    @StateObject private var viewModel = BatteryHealthViewModel()
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    /// Re-poll interval. 30s is well below the 60s rhythm the menubar
    /// uses for battery — short enough to feel live while the detail
    /// panel is open, long enough that we don't hammer `ioreg`.
    private let refreshIntervalSeconds: UInt64 = 30

    var body: some View {
        ScrollView {
            VStack(spacing: Theme.Spacing.xl) {
                switch viewModel.state {
                case .loading:
                    loadingView
                case .loaded(let info):
                    chargeStatusCard(info)
                    healthCard(info)
                    cycleCard(info)
                    detailsCard(info)
                case .unavailable:
                    unavailableView
                case .error(let message):
                    errorView(message)
                }
            }
            .padding(Theme.Spacing.xl)
            .frame(maxWidth: .infinity, alignment: .top)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "battery.title"))
        .task { await viewModel.refresh() }
        .task {
            // Periodic refresh while panel is visible. The `.task`
            // modifier cancels on view disappear, so no manual teardown.
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: refreshIntervalSeconds * 1_000_000_000)
                if Task.isCancelled { return }
                await viewModel.refresh()
            }
        }
    }

    // MARK: - Loading / Empty / Error

    private var loadingView: some View {
        VStack(spacing: Theme.Spacing.md) {
            ProgressView()
                .controlSize(.large)
            Text(String(localized: "battery.loading"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .frame(maxWidth: .infinity, minHeight: 320)
    }

    private var unavailableView: some View {
        VStack(spacing: Theme.Spacing.md) {
            Image(systemName: "desktopcomputer")
                .font(.system(size: 48))
                .foregroundStyle(.tertiary)
            Text(String(localized: "battery.unavailable.title"))
                .font(Theme.Font.sectionHeader)
            Text(String(localized: "battery.unavailable.body"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity, minHeight: 320)
    }

    private func errorView(_ message: String) -> some View {
        VStack(spacing: Theme.Spacing.md) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 40))
                .foregroundStyle(Theme.danger)
            Text(String(localized: "battery.error.title"))
                .font(Theme.Font.sectionHeader)
            Text(message)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
            EmeraldButton(
                title: String(localized: "battery.error.retry"),
                icon: "arrow.clockwise",
                style: .secondary
            ) {
                Task { await viewModel.refresh() }
            }
        }
        .frame(maxWidth: .infinity, minHeight: 320)
    }

    // MARK: - Charge Status (hero)

    private func chargeStatusCard(_ info: FfiBatteryInfo) -> some View {
        HStack(spacing: Theme.Spacing.xl) {
            ChargeGauge(percent: Double(info.chargePercent), isCharging: info.isCharging)
                .frame(width: 140, height: 140)

            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                Text(chargeStatusLabel(info))
                    .font(Theme.Font.sectionHeader)
                    .foregroundStyle(.primary)

                if let remaining = info.timeRemainingMinutes, !info.isCharging {
                    Label(formatTimeRemaining(minutes: remaining), systemImage: "clock")
                        .font(Theme.Font.body)
                        .foregroundStyle(Theme.textSecondary)
                }

                Label(
                    info.isPluggedIn
                        ? String(localized: "battery.source.ac")
                        : String(localized: "battery.source.battery"),
                    systemImage: info.isPluggedIn ? "powerplug.fill" : "battery.50"
                )
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)

                Spacer()
            }
            Spacer()
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: Theme.files)
    }

    // MARK: - Health Card

    private func healthCard(_ info: FfiBatteryInfo) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            sectionHeader(
                icon: "heart.text.square.fill",
                color: ratingColor(info.healthRating),
                title: String(localized: "battery.section.health")
            )

            HStack(alignment: .top, spacing: Theme.Spacing.xl) {
                VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                    Text(formatHealthPercent(info.healthPercent))
                        .font(Theme.Font.metric)
                        .foregroundStyle(ratingColor(info.healthRating))
                        .monospacedDigit()
                    Text(String(localized: "battery.health.subtitle"))
                        .font(Theme.Font.caption)
                        .foregroundStyle(Theme.textSecondary)
                }

                Divider()
                    .frame(height: 60)

                VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                    HStack(spacing: 6) {
                        Circle()
                            .fill(ratingColor(info.healthRating))
                            .frame(width: 8, height: 8)
                        Text(localizedRating(info.healthRating))
                            .font(Theme.Font.cardTitle)
                    }
                    Text(info.condition)
                        .font(Theme.Font.body)
                        .foregroundStyle(Theme.textSecondary)
                }
                Spacer()
            }

            CapacityBar(
                current: info.maxCapacity,
                design: info.designCapacity,
                tint: ratingColor(info.healthRating)
            )
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: Theme.files)
    }

    // MARK: - Cycle Life Card

    private func cycleCard(_ info: FfiBatteryInfo) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            sectionHeader(
                icon: "arrow.triangle.2.circlepath",
                color: Theme.speed,
                title: String(localized: "battery.section.cycles")
            )

            HStack(alignment: .firstTextBaseline, spacing: Theme.Spacing.sm) {
                Text("\(info.cycleCount)")
                    .font(Theme.Font.metric)
                    .monospacedDigit()
                Text(String(localized: "battery.cycles.outOf")
                    .replacingOccurrences(of: "%@", with: String(info.maxCycleCount)))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
            }

            CycleProgressBar(
                used: info.cycleCount,
                maxCycles: info.maxCycleCount,
                tint: cycleTint(info)
            )

            Text(cycleRemainingLabel(info))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: Theme.files)
    }

    // MARK: - Details (temperature, capacity values, condition)

    private func detailsCard(_ info: FfiBatteryInfo) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            sectionHeader(
                icon: "list.bullet.rectangle.portrait",
                color: Theme.info,
                title: String(localized: "battery.section.details")
            )

            detailRow(
                label: String(localized: "battery.detail.designCapacity"),
                value: "\(info.designCapacity) mAh"
            )
            detailRow(
                label: String(localized: "battery.detail.currentCapacity"),
                value: "\(info.maxCapacity) mAh"
            )
            if let temp = info.temperatureCelsius {
                detailRow(
                    label: String(localized: "battery.detail.temperature"),
                    value: String(format: "%.1f °C", Double(temp))
                )
            }
            detailRow(
                label: String(localized: "battery.detail.condition"),
                value: info.condition
            )
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: Theme.files)
    }

    /// Flat `key — value` row for the details card. Avoids reusing
    /// the global `InfoRow` (which is icon-led, intended for the Files
    /// section) so this card stays visually understated next to the
    /// gauge-heavy cards above it.
    private func detailRow(label: String, value: String) -> some View {
        HStack {
            Text(label)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
            Spacer()
            Text(value)
                .font(Theme.Font.body)
                .foregroundStyle(.primary)
                .monospacedDigit()
        }
    }

    // MARK: - Shared Section Header

    private func sectionHeader(icon: String, color: Color, title: String) -> some View {
        HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: icon)
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(color)
            Text(title)
                .font(Theme.Font.sectionHeader)
            Spacer()
        }
    }

    // MARK: - Formatting helpers

    private func chargeStatusLabel(_ info: FfiBatteryInfo) -> String {
        // String(format:) so "%d%%" renders as "58%" — hand-substituting
        // "%d" left the literal "%%" visible (the old "58%%" bug).
        let percent = Int(info.chargePercent.rounded())
        let key: String.LocalizationValue = info.isCharging
            ? "battery.status.charging"
            : "battery.status.discharging"
        return String(format: String(localized: key), percent)
    }

    private func formatHealthPercent(_ value: Float?) -> String {
        guard let value, value > 0 else { return "—" }
        return String(format: "%.0f%%", Double(value))
    }

    private func formatTimeRemaining(minutes: Int32) -> String {
        guard minutes > 0 else { return "—" }
        let h = minutes / 60
        let m = minutes % 60
        if h > 0 {
            return String(format: String(localized: "battery.timeRemaining.hm"), h, m)
        }
        return String(format: String(localized: "battery.timeRemaining.m"), m)
    }

    private func cycleRemainingLabel(_ info: FfiBatteryInfo) -> String {
        let remaining = Int(info.maxCycleCount) - Int(info.cycleCount)
        if remaining <= 0 {
            return String(localized: "battery.cycles.exceeded")
        }
        return String(localized: "battery.cycles.remaining")
            .replacingOccurrences(of: "%d", with: String(remaining))
    }

    /// Map the Rust-rendered rating string (Excellent / Good / Fair /
    /// Poor / Service Recommended) to the localized display name.
    private func localizedRating(_ raw: String) -> String {
        switch raw {
        case "Excellent": return String(localized: "battery.rating.excellent")
        case "Good": return String(localized: "battery.rating.good")
        case "Fair": return String(localized: "battery.rating.fair")
        case "Poor": return String(localized: "battery.rating.poor")
        case "Service Recommended": return String(localized: "battery.rating.serviceRecommended")
        default: return raw
        }
    }

    /// Color the health metric by the rating bucket. Service-recommended
    /// uses the danger tint to draw the eye even though macOS doesn't
    /// always tag the condition string as critical.
    private func ratingColor(_ raw: String) -> Color {
        switch raw {
        case "Excellent": return Theme.scoreExcellent
        case "Good": return Theme.scoreGood
        case "Fair": return Theme.scoreFair
        case "Poor": return Theme.scorePoor
        case "Service Recommended": return Theme.scoreCritical
        default: return Theme.textSecondary
        }
    }

    /// Cycle-life tint shifts with consumption — green up to 50 % used,
    /// orange at 50–80 %, red beyond. Avoids inheriting the health color
    /// because cycles can be high while capacity is still acceptable.
    private func cycleTint(_ info: FfiBatteryInfo) -> Color {
        guard info.maxCycleCount > 0 else { return Theme.speed }
        let fraction = Double(info.cycleCount) / Double(info.maxCycleCount)
        switch fraction {
        case ..<0.5: return Theme.scoreExcellent
        case ..<0.8: return Theme.scoreFair
        default: return Theme.scorePoor
        }
    }
}

// MARK: - ChargeGauge

/// Circular charge gauge. Uses a radial stroke so it reads as a battery
/// indicator at a glance, with a bolt overlay when charging.
private struct ChargeGauge: View {
    let percent: Double
    let isCharging: Bool

    private var clamped: Double { min(max(percent, 0), 100) / 100 }

    var body: some View {
        ZStack {
            Circle()
                .stroke(Theme.surfaceTertiary, lineWidth: 12)

            Circle()
                .trim(from: 0, to: clamped)
                .stroke(
                    tint,
                    style: StrokeStyle(lineWidth: 12, lineCap: .round)
                )
                .rotationEffect(.degrees(-90))

            VStack(spacing: 2) {
                Text("\(Int(percent.rounded()))%")
                    .font(.system(size: 28, weight: .bold, design: .rounded))
                    .monospacedDigit()
                if isCharging {
                    Image(systemName: "bolt.fill")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(Theme.warning)
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(
            isCharging
                ? String(format: String(localized: "battery.a11y.charging"), Int(percent.rounded()))
                : String(format: String(localized: "battery.a11y.percent"), Int(percent.rounded()))
        )
    }

    private var tint: Color {
        if isCharging { return Theme.warning }
        switch percent {
        case 0..<20: return Theme.danger
        case 20..<50: return Theme.warning
        default: return Theme.scoreExcellent
        }
    }
}

// MARK: - CapacityBar

/// Horizontal bar showing current max capacity as a fraction of design
/// capacity. Two-line label so the View doesn't have to format the
/// `X mAh / Y mAh` string itself.
private struct CapacityBar: View {
    let current: UInt32
    let design: UInt32
    let tint: Color

    private var fraction: Double {
        guard design > 0 else { return 0 }
        return min(Double(current) / Double(design), 1.0)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule()
                        .fill(Theme.surfaceTertiary)
                    Capsule()
                        .fill(tint)
                        .frame(width: max(geo.size.width * fraction, 2))
                }
            }
            .frame(height: 8)

            Text("\(current) mAh / \(design) mAh")
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .monospacedDigit()
        }
    }
}

// MARK: - CycleProgressBar

/// Cycle-life progress bar. Mirrors `CapacityBar` shape so the cards
/// rhyme visually, but uses an independent tint that escalates with
/// consumption (see `BatteryHealthView.cycleTint`).
private struct CycleProgressBar: View {
    let used: UInt32
    let maxCycles: UInt32
    let tint: Color

    private var fraction: Double {
        guard maxCycles > 0 else { return 0 }
        return min(Double(used) / Double(maxCycles), 1.0)
    }

    var body: some View {
        GeometryReader { geo in
            ZStack(alignment: .leading) {
                Capsule()
                    .fill(Theme.surfaceTertiary)
                Capsule()
                    .fill(tint)
                    .frame(width: max(geo.size.width * fraction, 2))
            }
        }
        .frame(height: 8)
    }
}
