import SwiftUI
import EmeraldRustFFI

/// Activity Log screen — a timeline of completed cleanups with a summary
/// (space freed, items removed, per-kind breakdown) over a selectable window,
/// plus a guarded "clear history" action.
///
/// Read-only over a local, append-only log that records only finished cleanups.
struct ActivityLogView: View {

    @StateObject private var viewModel: ActivityLogViewModel

    init(viewModel: ActivityLogViewModel = ActivityLogViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var state: ActivityLogViewModel.FlowState { viewModel.flowState }

    var body: some View {
        ScrollView {
            VStack(spacing: Theme.Spacing.xl) {
                ScreenHeader(
                    icon: "clock.arrow.circlepath",
                    tint: Theme.Tile.emerald,
                    title: String(localized: "activity.title"),
                    subtitle: String(localized: "activity.subtitle")
                )
                rangePicker
                content
            }
            .padding(Theme.Spacing.xl)
            .frame(maxWidth: 720)
            .frame(maxWidth: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "activity.title"))
        .task { await viewModel.load() }
        .confirmationDialog(
            String(localized: "activity.confirm.title"),
            isPresented: $viewModel.showClearConfirmation,
            titleVisibility: .visible
        ) {
            Button(String(localized: "activity.confirm.clear"), role: .destructive) {
                Task { await viewModel.clearHistory() }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: {
            Text(String(localized: "activity.confirm.message"))
        }
    }

    private var rangePicker: some View {
        Picker("", selection: rangeBinding) {
            ForEach(ActivityLogViewModel.Range.allCases) { range in
                Text(rangeLabel(range)).tag(range)
            }
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .disabled(state == .loading)
    }

    private var rangeBinding: Binding<ActivityLogViewModel.Range> {
        Binding(
            get: { viewModel.range },
            set: { newRange in Task { await viewModel.selectRange(newRange) } }
        )
    }

    private func rangeLabel(_ range: ActivityLogViewModel.Range) -> String {
        switch range {
        case .week:    return String(localized: "activity.range.week")
        case .month:   return String(localized: "activity.range.month")
        case .quarter: return String(localized: "activity.range.quarter")
        case .all:     return String(localized: "activity.range.all")
        }
    }

    // MARK: - Content

    @ViewBuilder
    private var content: some View {
        switch state {
        case .loading:
            loadingView
        case .loaded:
            if viewModel.isEmpty {
                emptyView
            } else {
                summaryCard
                if !viewModel.breakdown.isEmpty {
                    breakdownSection
                }
                timelineSection
                clearButton
            }
        case .error:
            errorView
        }
    }

    private var loadingView: some View {
        LoadingStateView(
            message: String(localized: "activity.loading"),
            color: .teal
        )
        .padding(.top, Theme.Spacing.xl)
    }

    private var emptyView: some View {
        EmptyStateView(
            icon: "clock.badge.checkmark",
            title: String(localized: "activity.empty.title"),
            message: String(localized: "activity.empty.message")
        )
    }

    // MARK: - Summary

    private var summaryCard: some View {
        HStack(spacing: Theme.Spacing.md) {
            metric(
                value: viewModel.totalBytesFreed.formattedBytes,
                label: String(localized: "activity.metric.freed"),
                color: Theme.emerald
            )
            metric(
                value: "\(viewModel.totalItemsRemoved)",
                label: String(localized: "activity.metric.items"),
                color: Theme.cleanup
            )
            metric(
                value: "\(viewModel.eventCount)",
                label: String(localized: "activity.metric.events"),
                color: Theme.info
            )
        }
    }

    private func metric(value: String, label: String, color: Color) -> some View {
        VStack(spacing: 4) {
            Text(value)
                .font(Theme.Font.metricMedium)
                .foregroundStyle(color)
                .monospacedDigit()
                .lineLimit(1)
                .minimumScaleFactor(0.6)
            Text(label)
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
        }
        .frame(maxWidth: .infinity)
        .padding(Theme.Spacing.lg)
        .glassCard(glow: .teal)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(value) \(label)")
    }

    // MARK: - Breakdown

    private var breakdownSection: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Text(String(localized: "activity.breakdown.title"))
                .font(Theme.Font.sectionHeader)
            LazyVStack(spacing: 0) {
                ForEach(viewModel.breakdown, id: \.kind) { stat in
                    breakdownRow(stat)
                    if stat.kind != viewModel.breakdown.last?.kind {
                        Divider().padding(.leading, 40)
                    }
                }
            }
            .glassCard(glow: .teal)
        }
    }

    private func breakdownRow(_ stat: FfiActivityKindStat) -> some View {
        HStack(spacing: Theme.Spacing.md) {
            Image(systemName: kindIcon(stat.kind))
                .font(.system(size: 13))
                .foregroundStyle(Theme.emerald)
                .frame(width: 24)
            Text(kindName(stat.kind))
                .font(Theme.Font.body)
            Spacer()
            Text(String(format: String(localized: "activity.breakdown.count"), "\(stat.count)"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            SizeLabel(bytes: stat.bytesFreed, style: .compact)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
        .accessibilityElement(children: .combine)
    }

    // MARK: - Timeline

    private var timelineSection: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Text(String(localized: "activity.timeline.title"))
                .font(Theme.Font.sectionHeader)
            LazyVStack(spacing: 0) {
                // Identity by position: the timeline is a static, wholesale-
                // replaced list of stateless rows (no per-row state or animation),
                // and events carry no unique key — timestamps are second-grained
                // so two same-second cleanups collide. Position gives unique,
                // never-dropped ids; a natural key (timestamp/self) could drop rows.
                ForEach(Array(viewModel.events.enumerated()), id: \.offset) { index, event in
                    eventRow(event)
                    if index != viewModel.events.count - 1 {
                        Divider().padding(.leading, 52)
                    }
                }
            }
            .glassCard(glow: .teal)
        }
    }

    private func eventRow(_ event: FfiActivityEvent) -> some View {
        HStack(spacing: Theme.Spacing.md) {
            Image(systemName: kindIcon(event.kind))
                .font(.system(size: 15))
                .foregroundStyle(Theme.emerald)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(Theme.emerald.opacity(0.1)))

            VStack(alignment: .leading, spacing: 2) {
                Text(event.label.isEmpty ? kindName(event.kind) : event.label)
                    .font(Theme.Font.cardTitle)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(timeAndItems(event))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            if event.bytesFreed > 0 {
                SizeLabel(bytes: event.bytesFreed, style: .compact)
            }
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
        .accessibilityElement(children: .combine)
    }

    private func timeAndItems(_ event: FfiActivityEvent) -> String {
        let time = Self.relativeFormatter.localizedString(
            for: Date(timeIntervalSince1970: TimeInterval(event.timestamp)),
            relativeTo: .now
        )
        if event.itemsRemoved > 0 {
            return time + " · " + String(format: String(localized: "activity.items"), "\(event.itemsRemoved)")
        }
        return time
    }

    // MARK: - Clear

    private var clearButton: some View {
        EmeraldButton(
            title: String(localized: "activity.clear"),
            icon: "trash",
            style: .secondary,
            isDisabled: viewModel.isClearing
        ) {
            viewModel.requestClear()
        }
    }

    // MARK: - Error

    private var errorView: some View {
        ErrorStateView(
            message: {
                if case let .error(message) = state { return message }
                return ""
            }(),
            retryTitle: String(localized: "activity.tryAgain")
        ) {
            Task { await viewModel.load() }
        }
    }

    // MARK: - Kind mapping

    private static let knownKinds: Set<String> = [
        "system_junk", "trash_empty", "browser_privacy", "privacy_traces", "dev_junk",
        "broken_preferences", "mail_attachments", "app_uninstall", "app_reset", "ios_backup",
        "screenshots", "installers", "secure_shred", "cloud_evict", "other"
    ]

    private func kindName(_ kind: String) -> String {
        let key = Self.knownKinds.contains(kind) ? kind : "other"
        return String(localized: String.LocalizationValue("activity.kind.\(key)"))
    }

    private func kindIcon(_ kind: String) -> String {
        switch kind {
        case "system_junk":        return "trash.circle"
        case "trash_empty":        return "trash.fill"
        case "browser_privacy":    return "safari.fill"
        case "privacy_traces":     return "eye.slash.fill"
        case "dev_junk":           return "hammer.fill"
        case "broken_preferences": return "gearshape.fill"
        case "mail_attachments":   return "envelope.badge.fill"
        case "app_uninstall":      return "xmark.app.fill"
        case "app_reset":          return "arrow.counterclockwise.circle.fill"
        case "ios_backup":         return "iphone"
        case "screenshots":        return "camera.viewfinder"
        case "installers":         return "shippingbox.fill"
        case "secure_shred":       return "scissors"
        case "cloud_evict":        return "cloud.fill"
        default:                   return "sparkles"
        }
    }

    private static let relativeFormatter: RelativeDateTimeFormatter = {
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .abbreviated
        return formatter
    }()
}

// MARK: - Previews

#Preview("Activity Log") {
    ActivityLogView()
        .frame(width: 800, height: 640)
}
