import Charts
import SwiftUI
@preconcurrency import EmeraldRustFFI

/// Network Monitor detail panel — surfaces live per-direction throughput as
/// a rolling chart plus the top network-consuming processes (`nettop`
/// attribution). Mirrors CleanMyMac v5's Network monitor.
///
/// State is driven by ``NetworkMonitorViewModel``. The panel polls every
/// ``refreshIntervalSeconds`` while visible; the `.task` modifier cancels the
/// loop on disappear, so there is no manual teardown.
struct NetworkMonitorView: View {
    @StateObject private var viewModel = NetworkMonitorViewModel()
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    /// Re-poll interval. 2s balances a live feel against the ~200–500 ms
    /// `nettop` subprocess cost the engine pays for per-process attribution.
    private let refreshIntervalSeconds: UInt64 = 2

    var body: some View {
        ScrollView {
            VStack(spacing: Theme.Spacing.xl) {
                ScreenHeader(
                    icon: "network",
                    tint: Theme.Tile.performance,
                    title: String(localized: "network.title"),
                    subtitle: String(localized: "network.subtitle")
                )
                if viewModel.hasLoaded {
                    throughputCard
                    chartCard
                    topProcessesCard
                } else {
                    loadingView
                }
            }
            .padding(Theme.Spacing.xl)
            .frame(maxWidth: .infinity, alignment: .top)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "network.title"))
        .task {
            // One task owns the whole lifecycle: seed, then poll. Combining the
            // initial refresh and the loop into a single `.task` keeps exactly
            // one managed lifetime, so rapid disappear/re-appear can't leave a
            // second polling loop running.
            await viewModel.refresh()
            while !Task.isCancelled {
                do {
                    try await Task.sleep(nanoseconds: refreshIntervalSeconds * 1_000_000_000)
                } catch {
                    return // cancelled on view disappear
                }
                await viewModel.refresh()
            }
        }
    }

    // MARK: - Loading

    private var loadingView: some View {
        VStack(spacing: Theme.Spacing.md) {
            ProgressView()
                .controlSize(.large)
            Text(String(localized: "network.loading"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .frame(maxWidth: .infinity, minHeight: 320)
    }

    // MARK: - Throughput hero

    private var throughputCard: some View {
        HStack(spacing: Theme.Spacing.xl) {
            throughputStat(
                title: String(localized: "network.throughput.download"),
                rate: viewModel.current.bytesInPerSec,
                icon: "arrow.down",
                tint: Theme.info
            )
            Divider().frame(height: 64)
            throughputStat(
                title: String(localized: "network.throughput.upload"),
                rate: viewModel.current.bytesOutPerSec,
                icon: "arrow.up",
                tint: Theme.scoreExcellent
            )
            Spacer()
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: .indigo)
    }

    private func throughputStat(title: String, rate: Double, icon: String, tint: Color) -> some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            Label(title, systemImage: icon)
                .font(Theme.Font.caption)
                .foregroundStyle(tint)
            Text(Self.formatRate(rate))
                .font(Theme.Font.metric)
                .foregroundStyle(.primary)
                .monospacedDigit()
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(title): \(Self.formatRate(rate))")
    }

    // MARK: - Live chart

    private var chartCard: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            sectionHeader(
                icon: "chart.xyaxis.line",
                color: Theme.info,
                title: String(localized: "network.section.throughput")
            )

            if viewModel.history.count < 2 {
                // Need at least two samples before a line is meaningful.
                Text(String(localized: "network.chart.collecting"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .frame(maxWidth: .infinity, minHeight: 160, alignment: .center)
            } else {
                // Plot against the window-relative index (0…maxHistory) rather
                // than the monotonic sample id, so the x-domain stays bounded
                // no matter how long the panel runs.
                Chart(Array(viewModel.history.enumerated()), id: \.element.id) { item in
                    LineMark(
                        x: .value("sample", item.offset),
                        y: .value("bytes/s", item.element.bytesInPerSec),
                        series: .value("dir", "in")
                    )
                    .foregroundStyle(Theme.info)
                    .interpolationMethod(.monotone)

                    LineMark(
                        x: .value("sample", item.offset),
                        y: .value("bytes/s", item.element.bytesOutPerSec),
                        series: .value("dir", "out")
                    )
                    .foregroundStyle(Theme.scoreExcellent)
                    .interpolationMethod(.monotone)
                }
                .transaction { txn in
                    // Honor Reduce Motion — suppress the line-redraw animation.
                    if reduceMotion { txn.animation = nil }
                }
                .chartXAxis(.hidden)
                .chartYAxis {
                    AxisMarks { value in
                        AxisGridLine()
                        AxisValueLabel {
                            if let bytes = value.as(Double.self) {
                                Text(Self.formatRate(bytes))
                                    .font(Theme.Font.caption)
                            }
                        }
                    }
                }
                .frame(height: 160)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(chartAccessibilityLabel)
                chartLegend
            }
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: .indigo)
    }

    /// VoiceOver summary of the otherwise purely-visual chart: the latest
    /// download / upload rate, since per-sample history isn't actionable aloud.
    private var chartAccessibilityLabel: String {
        let down = Self.formatRate(viewModel.current.bytesInPerSec)
        let up = Self.formatRate(viewModel.current.bytesOutPerSec)
        let downLabel = String(localized: "network.throughput.download")
        let upLabel = String(localized: "network.throughput.upload")
        let title = String(localized: "network.section.throughput")
        return "\(title). \(downLabel) \(down), \(upLabel) \(up)."
    }

    private var chartLegend: some View {
        HStack(spacing: Theme.Spacing.lg) {
            legendDot(color: Theme.info, label: String(localized: "network.throughput.download"))
            legendDot(color: Theme.scoreExcellent, label: String(localized: "network.throughput.upload"))
            Spacer()
        }
        .accessibilityHidden(true) // summarized by the chart's accessibilityLabel
    }

    private func legendDot(color: Color, label: String) -> some View {
        HStack(spacing: 6) {
            Circle().fill(color).frame(width: 8, height: 8)
            Text(label)
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
    }

    // MARK: - Top talkers

    private var topProcessesCard: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            sectionHeader(
                icon: "list.number",
                color: Theme.speed,
                title: String(localized: "network.section.topProcesses")
            )

            if viewModel.topProcesses.isEmpty {
                Text(String(localized: "network.topProcesses.empty"))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
                    .frame(maxWidth: .infinity, minHeight: 80, alignment: .center)
            } else {
                VStack(spacing: 0) {
                    // Identity is pid+name: a bare pid can be reused as processes
                    // exit, which would let SwiftUI reuse a row's state across two
                    // unrelated processes.
                    ForEach(Array(viewModel.topProcesses.enumerated()), id: \.element.identityKey) { index, proc in
                        NetworkProcessRow(process: proc)
                        if index < viewModel.topProcesses.count - 1 {
                            Divider()
                        }
                    }
                }
            }
        }
        .padding(Theme.Spacing.lg)
        .glassCard(glow: .indigo)
    }

    // MARK: - Shared section header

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

    // MARK: - Formatting

    /// Human-readable transfer rate. Uses 1000-based units (KB/MB/GB) so the
    /// values read like network speeds rather than storage sizes.
    static func formatRate(_ bytesPerSec: Double) -> String {
        let rate = max(bytesPerSec, 0)
        if rate >= 1_000_000_000 {
            return String(format: "%.1f GB/s", rate / 1_000_000_000)
        } else if rate >= 1_000_000 {
            return String(format: "%.1f MB/s", rate / 1_000_000)
        } else if rate >= 1_000 {
            return String(format: "%.0f KB/s", rate / 1_000)
        }
        return String(format: "%.0f B/s", rate)
    }
}

// MARK: - FfiProcessNetworkUsage identity

private extension FfiProcessNetworkUsage {
    /// Stable row identity for the top-talkers list. Pairing pid with the
    /// process name keeps SwiftUI from carrying a row's state across two
    /// different processes that briefly share a recycled pid.
    var identityKey: String { "\(pid)-\(name)" }
}

// MARK: - NetworkProcessRow

/// One row in the Top Talkers list: process name + pid on the left, the
/// pre-formatted ↓in / ↑out byte totals (from the Rust side) on the right.
private struct NetworkProcessRow: View {
    let process: FfiProcessNetworkUsage

    var body: some View {
        HStack(spacing: Theme.Spacing.md) {
            VStack(alignment: .leading, spacing: 2) {
                Text(process.name)
                    .font(Theme.Font.cardTitle)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(verbatim: "\(String(localized: "network.row.pidLabel")) \(process.pid)")
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .monospacedDigit()
            }
            Spacer()
            directionTotal(icon: "arrow.down", value: process.bytesInDisplay, tint: Theme.info)
            directionTotal(icon: "arrow.up", value: process.bytesOutDisplay, tint: Theme.scoreExcellent)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(
            String(format: String(localized: "network.row.a11y"), process.name, process.bytesInDisplay, process.bytesOutDisplay)
        )
    }

    private func directionTotal(icon: String, value: String, tint: Color) -> some View {
        Label(value, systemImage: icon)
            .font(Theme.Font.body)
            .foregroundStyle(tint)
            .monospacedDigit()
            .frame(minWidth: 90, alignment: .trailing)
    }
}
