import SwiftUI
import EmeraldRustFFI

/// Standalone recommendation row component for the Speed Optimization screen.
///
/// Displays optimization recommendation information (priority badge, title,
/// description, estimated improvement) with selection toggle, expandable detail
/// section, per-row quick run button, and context menu for additional operations.
///
/// ## Usage
/// ```swift
/// RecommendationRow(
///     recommendation: rec,
///     isSelected: selected.contains(rec.title),
///     onToggleSelection: { toggleSelection(rec) },
///     onRun: { requestRun(rec) }
/// )
/// ```
struct RecommendationRow: View {

    // MARK: - Properties

    /// Recommendation data from Rust FFI diagnosis
    let recommendation: FfiSpeedRecommendation

    /// Whether this recommendation is selected for batch optimization
    let isSelected: Bool

    /// Callback to toggle selection state
    let onToggleSelection: () -> Void

    /// Callback to request running this individual optimization
    let onRun: () -> Void

    // MARK: - State

    @State private var isExpanded = false
    @State private var isHovered = false
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    // MARK: - Body

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            mainRow
            if isExpanded {
                detailSection
            }
        }
        .background(rowBackground)
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .stroke(rowBorder, lineWidth: 1)
        )
        .onHover { hovering in
            isHovered = hovering
        }
        .contextMenu { contextMenuItems }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(
            String(format: String(localized: "recommendation.a11y"), recommendation.title, recommendation.priority, recommendation.description)
        )
    }

    // MARK: - Main Row

    private var mainRow: some View {
        HStack(spacing: Theme.Spacing.md) {
            selectionToggle
            priorityBadge
            recommendationInfo
            Spacer()
            trailingControls
        }
        .padding(Theme.Spacing.md)
        .contentShape(Rectangle())
    }

    // MARK: - Selection Toggle

    private var selectionToggle: some View {
        Toggle(isOn: Binding(
            get: { isSelected },
            set: { _ in onToggleSelection() }
        )) {
            EmptyView()
        }
        .toggleStyle(.checkbox)
        .accessibilityLabel(
            String(format: String(localized: isSelected ? "common.deselectItem" : "common.selectItem"), recommendation.title)
        )
    }

    // MARK: - Priority Badge

    private var priorityBadge: some View {
        let color = SpeedView.priorityColor(for: recommendation.priority)
        let icon = SpeedView.priorityIcon(for: recommendation.priority)

        return Image(systemName: icon)
            .font(.system(size: 22))
            .foregroundStyle(color)
            .frame(width: 36, height: 36)
            .background(
                RoundedRectangle(cornerRadius: Theme.Radius.sm)
                    .fill(color.opacity(0.12))
            )
            .accessibilityLabel(String(format: String(localized: "recommendation.priority.a11y"), recommendation.priority))
    }

    // MARK: - Recommendation Info

    private var recommendationInfo: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            Text(recommendation.title)
                .font(Theme.Font.cardTitle)
                .lineLimit(1)

            HStack(spacing: Theme.Spacing.sm) {
                priorityLabel

                Text("•")
                    .font(Theme.Font.caption)
                    .foregroundStyle(.tertiary)

                Text(recommendation.description)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
            }
        }
    }

    /// Colored priority text label
    private var priorityLabel: some View {
        Text(recommendation.priority)
            .font(.system(size: 10, weight: .semibold))
            .foregroundStyle(SpeedView.priorityColor(for: recommendation.priority))
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(
                Capsule()
                    .fill(SpeedView.priorityColor(for: recommendation.priority).opacity(0.15))
            )
    }

    // MARK: - Trailing Controls

    private var trailingControls: some View {
        HStack(spacing: Theme.Spacing.sm) {
            // Estimated improvement badge
            if !recommendation.action.isEmpty {
                Text(recommendation.action)
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(Theme.speed)
                    .lineLimit(1)
                    .frame(maxWidth: 150, alignment: .trailing)
            }

            // Expand/collapse button
            Button {
                withMotionAwareAnimation(.spring(response: 0.3, dampingFraction: 0.8), reduceMotion: reduceMotion) {
                    isExpanded.toggle()
                }
            } label: {
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Theme.textSecondary)
                    .rotationEffect(.degrees(isExpanded ? 90 : 0))
                    .motionAwareAnimation(.spring(response: 0.3, dampingFraction: 0.8), value: isExpanded)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: isExpanded ? "common.collapseDetails" : "common.expandDetails"))

            // Quick run button
            quickRunButton
        }
    }

    private var quickRunButton: some View {
        Button {
            onRun()
        } label: {
            Image(systemName: "bolt.circle.fill")
                .font(.system(size: 20))
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(Theme.speed)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(String(format: String(localized: "recommendation.run.a11y"), recommendation.title))
    }

    // MARK: - Detail Section

    private var detailSection: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Divider()
                .padding(.horizontal, Theme.Spacing.md)

            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                detailRow(label: String(localized: "recommendation.detail.priority"), value: recommendation.priority)
                detailRow(label: String(localized: "recommendation.detail.description"), value: recommendation.description)

                if !recommendation.action.isEmpty {
                    detailRow(label: String(localized: "recommendation.detail.improvement"), value: recommendation.action)
                }

                if let actionType = SpeedView.mapTitleToPerformanceTask(recommendation.title) {
                    detailRow(label: String(localized: "recommendation.detail.action"), value: actionDisplayName(actionType))
                }
            }
            .padding(.horizontal, Theme.Spacing.lg)
            .padding(.vertical, Theme.Spacing.sm)
        }
        .motionAwareTransition(.move(edge: .top).combined(with: .opacity))
    }

    private func detailRow(label: String, value: String) -> some View {
        HStack(alignment: .top, spacing: Theme.Spacing.md) {
            Text(label)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Theme.textSecondary)
                .textCase(.uppercase)
                .frame(width: 120, alignment: .leading)

            Text(value)
                .font(.system(size: 12))
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    /// Human-readable display name for an action type
    private func actionDisplayName(_ action: FfiPerformanceTask) -> String {
        switch action {
        case .freeUpMemory: return String(localized: "recommendation.action.freeUpRam")
        case .flushDnsCache: return String(localized: "recommendation.action.flushDnsCache")
        }
    }

    // MARK: - Context Menu

    @ViewBuilder
    private var contextMenuItems: some View {
        Button {
            onRun()
        } label: {
            Label(String(format: String(localized: "recommendation.run.a11y"), recommendation.title), systemImage: "bolt")
        }

        Divider()

        Button {
            onToggleSelection()
        } label: {
            Label(
                String(localized: isSelected ? "common.deselect" : "common.select"),
                systemImage: isSelected ? "checkmark.circle" : "circle"
            )
        }

        Divider()

        Button {
            copyDetailsToClipboard()
        } label: {
            Label(String(localized: "recommendation.copyDetails"), systemImage: "doc.on.doc")
        }
    }

    // MARK: - Background & Border

    private var rowBackground: Color {
        if isSelected {
            return Theme.speed.opacity(0.08)
        }
        if isHovered {
            return Theme.speed.opacity(0.04)
        }
        return Theme.surfaceSecondary.opacity(0.5)
    }

    private var rowBorder: Color {
        if isSelected {
            return Theme.speed.opacity(0.3)
        }
        return Color.clear
    }

    // MARK: - Helpers

    /// Copy recommendation details to system clipboard
    private func copyDetailsToClipboard() {
        let text = """
        \(recommendation.title)
        Priority: \(recommendation.priority)
        Description: \(recommendation.description)
        Expected Improvement: \(recommendation.action)
        """
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}

// MARK: - Previews

#Preview("Recommendation Row — Default") {
    VStack(spacing: 8) {
        RecommendationRow(
            recommendation: FfiSpeedRecommendation(
                title: "Free Up RAM",
                description: "Memory usage is above 90%",
                priority: "Critical",
                action: "Could free several GB of RAM"
            ),
            isSelected: true,
            onToggleSelection: {},
            onRun: {}
        )

        RecommendationRow(
            recommendation: FfiSpeedRecommendation(
                title: "Flush DNS Cache",
                description: "Periodic DNS cache flush recommended",
                priority: "Low",
                action: "May improve DNS resolution speed"
            ),
            isSelected: false,
            onToggleSelection: {},
            onRun: {}
        )

        RecommendationRow(
            recommendation: FfiSpeedRecommendation(
                title: "Thin Time Machine Snapshots",
                description: "More than 5 local snapshots detected",
                priority: "Medium",
                action: "Could free disk space from old snapshots"
            ),
            isSelected: true,
            onToggleSelection: {},
            onRun: {}
        )
    }
    .padding()
    .frame(width: 700)
}

#Preview("All Priorities") {
    VStack(spacing: 8) {
        ForEach(
            [
                ("Free Up RAM", "Memory usage above 90%", "Critical", "Free several GB"),
                ("Run Maintenance", "Maintenance overdue", "High", "Clean up system files"),
                ("Thin Snapshots", "Old snapshots found", "Medium", "Free disk space"),
                ("Flush DNS", "Periodic recommendation", "Low", "Improve DNS speed"),
            ],
            id: \.0
        ) { title, desc, priority, action in
            RecommendationRow(
                recommendation: FfiSpeedRecommendation(
                    title: title,
                    description: desc,
                    priority: priority,
                    action: action
                ),
                isSelected: priority == "Critical" || priority == "High",
                onToggleSelection: {},
                onRun: {}
            )
        }
    }
    .padding()
    .frame(width: 700)
}
