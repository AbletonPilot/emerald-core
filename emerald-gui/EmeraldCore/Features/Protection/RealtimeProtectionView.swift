import SwiftUI
import EmeraldRustFFI

/// Real-time file system protection dashboard.
///
/// Provides an on/off toggle, watched directories list, live statistics,
/// and a scrollable event log showing detected threats and scanned files.
///
/// Maps to CleanMyMac v5's real-time malware monitoring feature.
struct RealtimeProtectionView: View {

    // MARK: - State

    @StateObject private var viewModel: RealtimeProtectionViewModel
    @State private var refreshTimer: Timer?

    init(viewModel: RealtimeProtectionViewModel = RealtimeProtectionViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var isRunning: Bool { viewModel.isRunning }
    private var isToggling: Bool { viewModel.isToggling }
    private var stats: FfiRealtimeStats? { viewModel.stats }
    private var events: [FfiRealtimeEvent] { viewModel.events }
    private var errorMessage: String? { viewModel.errorMessage }

    var body: some View {
        ScrollView {
            VStack(spacing: Theme.Spacing.xl) {
                headerSection
                toggleSection
                if isRunning {
                    statsSection
                    watchedPathsSection
                    eventLogSection
                }
                if let error = errorMessage {
                    errorBanner(error)
                }
            }
            .padding(Theme.Spacing.xl)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "realtime.title"))
        .task { await viewModel.loadInitialState() }
        .onAppear { startPolling() }
        .onDisappear { stopPolling() }
    }

    // MARK: - Header

    private var headerSection: some View {
        ScreenHeader(
            icon: "shield.checkered",
            tint: Theme.Tile.protection,
            title: String(localized: "realtime.title"),
            subtitle: isRunning
                ? String(localized: "realtime.subtitle.active")
                : String(localized: "realtime.subtitle.inactive")
        )
    }

    // MARK: - Toggle

    private var toggleSection: some View {
        HStack(spacing: Theme.Spacing.lg) {
            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                Text(String(localized: "realtime.status.title"))
                    .font(Theme.Font.cardTitle)

                Text(isRunning ? String(localized: "realtime.status.active") : String(localized: "realtime.status.inactive"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            if isToggling {
                ProgressView()
                    .controlSize(.small)
            }

            Toggle("", isOn: Binding(
                get: { isRunning },
                set: { newValue in
                    Task { await viewModel.toggleProtection(enable: newValue) }
                }
            ))
            .toggleStyle(.switch)
            .labelsHidden()
            .disabled(isToggling)
            .tint(Theme.success)
        }
        .padding(Theme.Spacing.lg)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .fill(isRunning ? Theme.success.opacity(0.06) : Color.secondary.opacity(0.06))
        )
    }

    // MARK: - Stats

    @ViewBuilder
    private var statsSection: some View {
        if let counters = stats?.counters {
            VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                Text(String(localized: "realtime.stats.title"))
                    .font(Theme.Font.sectionHeader)

                LazyVGrid(columns: [
                    GridItem(.flexible()),
                    GridItem(.flexible()),
                    GridItem(.flexible()),
                    GridItem(.flexible())
                ], spacing: Theme.Spacing.md) {
                    StatPill(
                        icon: "doc.text.magnifyingglass",
                        value: "\(counters.filesScanned)",
                        label: String(localized: "realtime.stat.scanned"),
                        color: Theme.protection
                    )
                    StatPill(
                        icon: "exclamationmark.shield.fill",
                        value: "\(counters.threatsDetected)",
                        label: String(localized: "realtime.stat.threats"),
                        color: counters.threatsDetected > 0 ? Theme.danger : Theme.success
                    )
                    StatPill(
                        icon: "lock.shield",
                        value: "\(counters.threatsQuarantined)",
                        label: String(localized: "realtime.stat.quarantined"),
                        color: Theme.warning
                    )
                    StatPill(
                        icon: "clock",
                        value: formattedUptime(milliseconds: counters.uptimeMs),
                        label: String(localized: "realtime.stat.uptime"),
                        color: Theme.protection
                    )
                }

                HStack(spacing: Theme.Spacing.lg) {
                    miniStat(label: String(localized: "realtime.mini.eventsReceived"), value: "\(counters.eventsReceived)")
                    miniStat(label: String(localized: "realtime.mini.debounced"), value: "\(counters.eventsDebounced)")
                    miniStat(label: String(localized: "realtime.mini.rateLimited"), value: "\(counters.eventsRateLimited)")
                    miniStat(label: String(localized: "realtime.mini.errors"), value: "\(counters.scanErrors)")
                }
                .padding(.top, Theme.Spacing.xs)
            }
        }
    }

    private func miniStat(label: String, value: String) -> some View {
        VStack(spacing: 2) {
            Text(value)
                .font(.system(.body, design: .monospaced, weight: .semibold))
            Text(label)
                .font(Theme.Font.caption)
                .foregroundStyle(.tertiary)
        }
        .frame(maxWidth: .infinity)
    }

    // MARK: - Watched roots

    @ViewBuilder
    private var watchedPathsSection: some View {
        if let watchedRoots = stats?.counters?.watchedRoots, watchedRoots > 0 {
            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                Text(String(localized: "realtime.watched.title"))
                    .font(Theme.Font.sectionHeader)

                HStack(spacing: Theme.Spacing.sm) {
                    Image(systemName: "folder.fill")
                        .foregroundStyle(Theme.protection.opacity(0.7))
                    Text("\(watchedRoots) protected root classes")
                        .font(.callout)
                    Spacer()
                    Image(systemName: "eye.fill")
                        .foregroundStyle(Theme.success.opacity(0.6))
                }
                .padding(Theme.Spacing.md)
                .background(
                    RoundedRectangle(cornerRadius: Theme.Radius.md)
                        .fill(Color.secondary.opacity(0.04))
                )
                .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
            }
        }
    }

    // MARK: - Event Log

    private var eventLogSection: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            HStack {
                Text(String(localized: "realtime.eventLog.title"))
                    .font(Theme.Font.sectionHeader)

                Spacer()

                Button {
                    Task { await viewModel.clearEvents() }
                } label: {
                    Image(systemName: "trash")
                        .font(.system(size: 12))
                }
                .buttonStyle(.borderless)
                .help(String(localized: "realtime.eventLog.clear"))
            }

            if events.isEmpty {
                HStack {
                    Spacer()
                    VStack(spacing: Theme.Spacing.sm) {
                        Image(systemName: "text.page.badge.magnifyingglass")
                            .font(.system(size: 28))
                            .foregroundStyle(.tertiary)
                        Text(String(localized: "realtime.eventLog.empty"))
                            .font(Theme.Font.body)
                            .foregroundStyle(.tertiary)
                    }
                    .padding(.vertical, Theme.Spacing.xl)
                    Spacer()
                }
            } else {
                VStack(spacing: 0) {
                    ForEach(events.prefix(100), id: \.eventId) { event in
                        eventRow(event)
                        Divider().padding(.leading, 40)
                    }
                }
                .background(
                    RoundedRectangle(cornerRadius: Theme.Radius.md)
                        .fill(Color.secondary.opacity(0.04))
                )
                .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))

                if events.count > 100 {
                    Text(String(format: String(localized: "realtime.eventLog.showing"), events.count))
                        .font(Theme.Font.caption)
                        .foregroundStyle(.tertiary)
                }
            }
        }
    }

    private func eventRow(_ event: FfiRealtimeEvent) -> some View {
        HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "shield.checkered")
                .font(.system(size: 13))
                .foregroundStyle(Theme.protection)
                .frame(width: 24)

            VStack(alignment: .leading, spacing: 1) {
                Text("Protection event")
                    .font(.system(.callout, weight: .medium))
                    .lineLimit(1)

                Text(event.root.protectionLabel)
                    .font(.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)

                Text("Feed generation \(event.feedGeneration)")
                    .font(.caption2)
                    .foregroundStyle(.tertiary)
            }

            Spacer()

            Text("EVENT")
                .font(.system(.caption2, weight: .semibold))
                .foregroundStyle(Theme.protection)
                .padding(.horizontal, 6)
                .padding(.vertical, 2)
                .background(
                    Capsule().fill(Theme.protection.opacity(0.12))
                )
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
    }

    // MARK: - Error Banner

    private func errorBanner(_ message: String) -> some View {
        HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(Theme.danger)
            Text(message)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
            Spacer()
            Button(String(localized: "common.dismiss")) { viewModel.dismissError() }
                .buttonStyle(.borderless)
                .font(Theme.Font.caption)
        }
        .padding(Theme.Spacing.md)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .fill(Theme.danger.opacity(0.08))
        )
    }

    // MARK: - Polling

    private func startPolling() {
        refreshTimer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: true) { _ in
            Task { @MainActor in
                guard viewModel.isRunning else { return }
                await viewModel.refreshStats()
            }
        }
    }

    private func stopPolling() {
        refreshTimer?.invalidate()
        refreshTimer = nil
    }

    // MARK: - Helpers

    private func formattedUptime(milliseconds: UInt64) -> String {
        let total = Int(milliseconds / 1_000)
        if total < 60 { return "\(total)s" }
        let m = total / 60
        let s = total % 60
        if m < 60 { return "\(m)m \(s)s" }
        let h = m / 60
        return "\(h)h \(m % 60)m"
    }
}

// MARK: - Previews

#Preview("Inactive") {
    RealtimeProtectionView()
        .frame(width: 800, height: 600)
}
