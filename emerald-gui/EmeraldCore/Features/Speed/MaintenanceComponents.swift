import SwiftUI
import EmeraldRustFFI

// MARK: - Maintenance Task Model

/// Represents a single maintenance operation with metadata for display and execution.
struct MaintenanceTask: Identifiable, Equatable, Hashable {
    let id: String
    let title: String
    let description: String
    let icon: String
    let category: Category
    let requiresAdmin: Bool
    /// Required Rust-owned commercial-v1 identity. A row cannot exist without
    /// one of the two typed operations.
    let performanceTask: FfiPerformanceTask

    /// Grouping category for visual organization.
    enum Category: String, CaseIterable, Identifiable {
        case routine = "Routine"
        case memory = "Memory"
        case network = "Network"
        case index = "Indexes"
        case disk = "Disk"

        var id: String { rawValue }

        /// Localized category label; rawValue stays verbatim for the
        /// value-contract tests.
        var displayName: String {
            switch self {
            case .routine: return String(localized: "maintenance.category.routine")
            case .memory:  return String(localized: "maintenance.category.memory")
            case .network: return String(localized: "maintenance.category.network")
            case .index:   return String(localized: "maintenance.category.index")
            case .disk:    return String(localized: "maintenance.category.disk")
            }
        }

        var icon: String {
            switch self {
            case .routine: return "clock.arrow.circlepath"
            case .memory:  return "memorychip"
            case .network: return "network"
            case .index:   return "magnifyingglass"
            case .disk:    return "internaldrive"
            }
        }

        var color: Color {
            switch self {
            case .routine: return Theme.speed
            case .memory:  return Theme.info
            case .network: return Theme.emerald
            case .index:   return Theme.applications
            case .disk:    return Theme.files
            }
        }
    }

    static func == (lhs: MaintenanceTask, rhs: MaintenanceTask) -> Bool {
        lhs.id == rhs.id
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(id)
    }
}

// MARK: - Maintenance Task Row

/// Individual task row with selection, metadata, and quick-run action.
struct MaintenanceTaskRow: View {
    let task: MaintenanceTask
    let isSelected: Bool
    let onToggleSelection: () -> Void
    let onRun: () -> Void

    @State private var isHovered = false

    var body: some View {
        HStack(spacing: Theme.Spacing.md) {
            // Checkbox
            Toggle(isOn: Binding(
                get: { isSelected },
                set: { _ in onToggleSelection() }
            )) {
                EmptyView()
            }
            .toggleStyle(.checkbox)
            .labelsHidden()

            // Task icon with category color
            Image(systemName: task.icon)
                .font(.system(size: 18, weight: .medium))
                .foregroundStyle(task.category.color)
                .frame(width: 28, height: 28)
                .background(
                    RoundedRectangle(cornerRadius: Theme.Radius.sm)
                        .fill(task.category.color.opacity(0.12))
                )

            // Title + description
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: Theme.Spacing.sm) {
                    Text(task.title)
                        .font(Theme.Font.cardTitle)
                        .foregroundStyle(.primary)

                    if task.requiresAdmin {
                        adminBadge
                    }

                    categoryBadge
                }

                Text(task.description)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(2)
            }

            Spacer()

            // Quick run button
            Button {
                onRun()
            } label: {
                Image(systemName: "play.circle.fill")
                    .font(.system(size: 22))
                    .foregroundStyle(Theme.speed)
                    .symbolRenderingMode(.hierarchical)
            }
            .buttonStyle(.plain)
            .help(String(format: String(localized: "maintenance.runTask"), task.title))
            .accessibilityIdentifier("task4-performance-run-\(task.id)")
        }
        .padding(Theme.Spacing.md)
        .background(rowBackground)
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .stroke(
                    isSelected ? Theme.speed.opacity(0.3) : Color.clear,
                    lineWidth: 1
                )
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("maintenance.task.\(task.id)")
        .onHover { hovering in
            isHovered = hovering
        }
        .contextMenu {
            Button(String(format: String(localized: "maintenance.runTask"), task.title)) {
                onRun()
            }
            Divider()
            Button(String(localized: isSelected ? "common.deselect" : "common.select")) {
                onToggleSelection()
            }
        }
    }

    private var adminBadge: some View {
        HStack(spacing: 2) {
            Image(systemName: "lock.fill")
                .font(.system(size: 8))
            Text(String(localized: "maintenance.admin"))
                .font(.system(size: 9, weight: .semibold))
        }
        .foregroundStyle(Theme.warning)
        .padding(.horizontal, 5)
        .padding(.vertical, 2)
        .background(
            Capsule()
                .fill(Theme.warning.opacity(0.12))
        )
    }

    private var categoryBadge: some View {
        Text(task.category.displayName)
            .font(.system(size: 9, weight: .medium))
            .foregroundStyle(task.category.color)
            .padding(.horizontal, 5)
            .padding(.vertical, 2)
            .background(
                Capsule()
                    .fill(task.category.color.opacity(0.10))
            )
    }

    private var rowBackground: some View {
        RoundedRectangle(cornerRadius: Theme.Radius.md)
            .fill(
                isSelected
                    ? Theme.speed.opacity(0.08)
                    : isHovered
                        ? Theme.speed.opacity(0.04)
                        : Theme.surfaceSecondary.opacity(0.5)
            )
    }
}
