import SwiftUI
import EmeraldRustFFI

// MARK: - Flow State

extension StartupItemsView {
    enum FlowState: Equatable {
        case idle
        /// Fetching item metadata from the system
        case loading
        /// Actively scanning launch agents, daemons, and login items
        case scanning
        case loaded
        case error
    }
}

// MARK: - Item Type Filter

extension StartupItemsView {
    enum ItemTypeFilter: String, CaseIterable, Identifiable {
        case all = "All"
        case launchAgent = "Launch Agents"
        case launchDaemon = "Launch Daemons"
        case loginItem = "Login Items"

        var id: String { rawValue }

        var label: String { rawValue }

        /// Localized chip label; `label`/rawValue stay verbatim for the
        /// value-contract tests and as the stable id.
        var displayName: String {
            switch self {
            case .all:          return String(localized: "startup.filter.all")
            case .launchAgent:  return String(localized: "startup.filter.launchAgents")
            case .launchDaemon: return String(localized: "startup.filter.launchDaemons")
            case .loginItem:    return String(localized: "startup.filter.loginItems")
            }
        }

        var icon: String? {
            switch self {
            case .all:          return nil
            case .launchAgent:  return "gearshape.fill"
            case .launchDaemon: return "shield.fill"
            case .loginItem:    return "person.fill"
            }
        }

        var color: Color {
            switch self {
            case .all:          return Theme.speed
            case .launchAgent:  return Theme.info
            case .launchDaemon: return Theme.warning
            case .loginItem:    return Theme.emerald
            }
        }

        var ffiItemType: String? {
            switch self {
            case .all:          return nil
            case .launchAgent:  return "LaunchAgent"
            case .launchDaemon: return "LaunchDaemon"
            case .loginItem:    return "LoginItem"
            }
        }
    }
}

// MARK: - Startup Item Row

/// Individual startup item row with type badge and a read-only status indicator.
struct StartupItemRow: View {
    let item: FfiStartupItem

    @State private var isHovered = false

    var body: some View {
        HStack(spacing: Theme.Spacing.md) {
            // Type icon
            typeIcon

            // Name + path
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: Theme.Spacing.sm) {
                    Text(item.name)
                        .font(Theme.Font.cardTitle)
                        .foregroundStyle(.primary)
                        .lineLimit(1)

                    typeBadge

                    if item.itemType == "LaunchDaemon" {
                        adminBadge
                    }
                }

                if !item.path.isEmpty {
                    Text(item.path)
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(item.path)
                }
            }

            Spacer()

            // Read-only status
            HStack(spacing: Theme.Spacing.sm) {
                statusIndicator
                Text(String(localized: item.enabled ? "startup.state.enabled" : "startup.state.disabled"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
        }
        .padding(Theme.Spacing.md)
        .background(rowBackground)
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .stroke(
                    item.enabled ? Theme.speed.opacity(0.15) : Color.clear,
                    lineWidth: 1
                )
        )
        .onHover { hovering in
            isHovered = hovering
        }
        .contextMenu {
            if !item.path.isEmpty {
                Button(String(localized: "common.copyPath")) {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(item.path, forType: .string)
                }
                Button(String(localized: "common.revealInFinder")) {
                    NSWorkspace.shared.selectFile(
                        item.path,
                        inFileViewerRootedAtPath: ""
                    )
                }
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(String(format: String(localized: "startup.row.a11y"), item.name, itemTypeLabel, String(localized: item.enabled ? "startup.state.enabled" : "startup.state.disabled")))
    }

    // MARK: - Type Icon

    private var typeIcon: some View {
        Image(systemName: itemTypeIcon)
            .font(.system(size: 16, weight: .medium))
            .foregroundStyle(itemTypeColor)
            .frame(width: 28, height: 28)
            .background(
                RoundedRectangle(cornerRadius: Theme.Radius.sm)
                    .fill(itemTypeColor.opacity(0.12))
            )
    }

    // MARK: - Type Badge

    private var typeBadge: some View {
        Text(itemTypeLabel)
            .font(.system(size: 9, weight: .medium))
            .foregroundStyle(itemTypeColor)
            .padding(.horizontal, 5)
            .padding(.vertical, 2)
            .background(
                Capsule()
                    .fill(itemTypeColor.opacity(0.10))
            )
    }

    // MARK: - Admin Badge

    private var adminBadge: some View {
        HStack(spacing: 2) {
            Image(systemName: "lock.fill")
                .font(.system(size: 8))
            Text(String(localized: "startup.badge.system"))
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

    // MARK: - Status Indicator

    private var statusIndicator: some View {
        Circle()
            .fill(item.enabled ? Theme.success : Theme.textSecondary.opacity(0.5))
            .frame(width: 8, height: 8)
            .accessibilityHidden(true)
    }

    // MARK: - Computed Properties

    private var itemTypeIcon: String {
        switch item.itemType {
        case "LoginItem":    return "person.fill"
        case "LaunchAgent":  return "gearshape.fill"
        case "LaunchDaemon": return "shield.fill"
        default:             return "questionmark.circle"
        }
    }

    private var itemTypeLabel: String {
        switch item.itemType {
        case "LoginItem":    return String(localized: "startup.type.loginItem")
        case "LaunchAgent":  return String(localized: "startup.type.agent")
        case "LaunchDaemon": return String(localized: "startup.type.daemon")
        default:             return item.itemType
        }
    }

    private var itemTypeColor: Color {
        switch item.itemType {
        case "LoginItem":    return Theme.emerald
        case "LaunchAgent":  return Theme.info
        case "LaunchDaemon": return Theme.warning
        default:             return Theme.textSecondary
        }
    }

    private var rowBackground: some View {
        RoundedRectangle(cornerRadius: Theme.Radius.md)
            .fill(
                isHovered
                    ? Theme.speed.opacity(0.04)
                    : Theme.surfaceSecondary.opacity(0.5)
            )
    }
}
