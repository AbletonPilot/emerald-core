import SwiftUI

/// Value-only contract for a complete pre-scan workspace. Feature view models
/// provide facts; this shared component owns layout and accessibility.
struct WorkspacePreflightConfiguration: Equatable {
    let accessibilityPrefix: String
    let icon: String
    let title: String
    let subtitle: String
    let scopeTitle: String
    let scopeItems: [WorkspacePreflightItem]
    let safetyTitle: String
    let safetyItems: [WorkspacePreflightItem]
    let workflowTitle: String
    let workflowSteps: [WorkspaceWorkflowStep]
    let statusTitle: String
    let statusDetail: String

    static let systemJunkFixture = WorkspacePreflightConfiguration(
        accessibilityPrefix: "systemJunk",
        icon: "trash.circle",
        title: "System Junk",
        subtitle: "Review caches and logs inside the Library folder you choose. No other location is scanned.",
        scopeTitle: "What this scan checks",
        scopeItems: [
            .init(
                id: "userCaches",
                icon: "archivebox",
                title: "User caches",
                detail: "Reviews eligible files inside Library/Caches only."
            ),
            .init(
                id: "userLogs",
                icon: "doc.text.magnifyingglass",
                title: "User logs",
                detail: "Reviews regular files inside Library/Logs only."
            ),
            .init(
                id: "libraryAccess",
                icon: "folder.badge.questionmark",
                title: "Library access",
                detail: "Choose your Library folder to start a scoped review."
            ),
        ],
        safetyTitle: "Before you continue",
        safetyItems: [
            .init(
                id: "scanOnly",
                icon: "magnifyingglass",
                title: "Scan only",
                detail: "Scanning does not change files."
            ),
            .init(
                id: "reviewFirst",
                icon: "checklist",
                title: "Review first",
                detail: "You can inspect and change the selection before removal."
            ),
            .init(
                id: "permanentRemoval",
                icon: "exclamationmark.triangle.fill",
                title: "Permanent removal",
                detail: "Current cleanup bypasses Trash and cannot be undone.",
                tone: .warning
            ),
        ],
        workflowTitle: "From scan to cleanup",
        workflowSteps: [
            .init(
                id: "grant",
                icon: "folder.badge.plus",
                title: "Choose Library",
                detail: "Grant revocable access with the standard macOS folder picker."
            ),
            .init(
                id: "review",
                icon: "list.bullet.rectangle",
                title: "Review findings",
                detail: "Inspect size and location, then choose what to remove."
            ),
            .init(
                id: "confirm",
                icon: "checkmark.shield",
                title: "Confirm removal",
                detail: "Approve the exact selection in a separate confirmation step."
            ),
        ],
        statusTitle: "Ready to scan",
        statusDetail: "No files will change until you review the results and confirm removal."
    )
}

struct WorkspaceWorkflowStep: Identifiable, Equatable {
    let id: String
    let icon: String
    let title: String
    let detail: String
}

struct WorkspacePreflightItem: Identifiable, Equatable {
    enum Tone: Equatable {
        case neutral
        case warning
    }

    let id: String
    let icon: String
    let title: String
    let detail: String
    let tone: Tone

    init(
        id: String,
        icon: String,
        title: String,
        detail: String,
        tone: Tone = .neutral
    ) {
        self.id = id
        self.icon = icon
        self.title = title
        self.detail = detail
        self.tone = tone
    }
}

/// Product workspace used before a scan starts, in the shared ``StateCard`` shape: the header,
/// the status as one sentence, the one fact that must stay in view (the first safety item and
/// any warning) as chips, the one primary action, and the scope, safety and steps folded under
/// Details.
struct WorkspacePreflightView<PrimaryAction: View>: View {
    let configuration: WorkspacePreflightConfiguration
    let tint: Color
    /// The area's tile colour for the header and emblem; `tint` stays the ink colour.
    let tile: Color
    private let supplementaryContent: AnyView
    @ViewBuilder let primaryAction: () -> PrimaryAction
    @State private var isDetailsExpanded = false

    init(
        configuration: WorkspacePreflightConfiguration,
        tint: Color,
        tile: Color? = nil,
        @ViewBuilder primaryAction: @escaping () -> PrimaryAction
    ) {
        self.configuration = configuration
        self.tint = tint
        self.tile = tile ?? tint
        self.supplementaryContent = AnyView(EmptyView())
        self.primaryAction = primaryAction
    }

    init<SupplementaryContent: View>(
        configuration: WorkspacePreflightConfiguration,
        tint: Color,
        tile: Color? = nil,
        @ViewBuilder supplementaryContent: () -> SupplementaryContent,
        @ViewBuilder primaryAction: @escaping () -> PrimaryAction
    ) {
        self.configuration = configuration
        self.tint = tint
        self.tile = tile ?? tint
        self.supplementaryContent = AnyView(supplementaryContent())
        self.primaryAction = primaryAction
    }

    /// Always in view: the first safety item (the tool's key promise or gate, such as
    /// malware definitions) and every warning.
    private var pinnedIDs: Set<String> {
        var ids = Set((configuration.scopeItems + configuration.safetyItems).filter { $0.tone == .warning }.map(\.id))
        if let first = configuration.safetyItems.first { ids.insert(first.id) }
        return ids
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
                WorkspaceHeader(configuration: configuration, tint: tile)

                supplementaryContent

                StateCard(
                    title: configuration.statusTitle,
                    detail: configuration.statusDetail,
                    extra: AnyView(VStack(spacing: Theme.Spacing.lg) {
                        pinnedFacts
                        primaryAction()
                    }),
                    footer: AnyView(details)
                ) {
                    HeroEmblem(symbol: configuration.icon, tint: tile)
                }
                .frame(maxWidth: .infinity)
            }
            .frame(maxWidth: 980, alignment: .leading)
            .padding(.horizontal, Theme.Spacing.xxl)
            .padding(.top, Theme.Spacing.xl)
            .padding(.bottom, Theme.Spacing.xl)
            .frame(maxWidth: .infinity, alignment: .top)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Theme.surfacePrimary)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("\(configuration.accessibilityPrefix).workspace")
    }

    private var pinnedFacts: some View {
        let pinned = (configuration.safetyItems.map { ("safety", $0) } + configuration.scopeItems.map { ("scope", $0) })
            .filter { pinnedIDs.contains($0.1.id) }
        return VStack(spacing: Theme.Spacing.sm) {
            ForEach(pinned, id: \.1.id) { group, item in
                StatusChip(icon: item.icon, text: item.title, detail: item.detail,
                           tint: item.tone == .warning ? Theme.warning : Theme.textSecondary)
                    .accessibilityIdentifier("\(configuration.accessibilityPrefix).\(group).\(item.id)")
            }
        }
    }

    private var details: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Button {
                isDetailsExpanded.toggle()
            } label: {
                HStack(spacing: Theme.Spacing.xs) {
                    Text(String(localized: "common.details"))
                    Image(systemName: isDetailsExpanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .accessibilityHidden(true)
                }
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(Theme.accentText)
            }
            .buttonStyle(.borderless)
            .accessibilityHint(Text(String(localized: isDetailsExpanded ? "common.a11y.collapse" : "common.a11y.expand")))
            .accessibilityIdentifier("\(configuration.accessibilityPrefix).detailsToggle")

            if isDetailsExpanded {
                VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                    ScopeSummary(
                        prefix: configuration.accessibilityPrefix,
                        title: configuration.scopeTitle,
                        items: configuration.scopeItems.filter { !pinnedIDs.contains($0.id) },
                        tint: tint
                    )
                    PermissionNotice(
                        prefix: configuration.accessibilityPrefix,
                        title: configuration.safetyTitle,
                        items: configuration.safetyItems.filter { !pinnedIDs.contains($0.id) },
                        tint: tint
                    )
                    WorkspaceWorkflowGuide(
                        prefix: configuration.accessibilityPrefix,
                        title: configuration.workflowTitle,
                        steps: configuration.workflowSteps,
                        tint: tint
                    )
                }
                .multilineTextAlignment(.leading)
                .frame(maxWidth: 680)
                .motionAwareTransition(.opacity)
            }
        }
    }
}

private struct WorkspaceWorkflowGuide: View {
    let prefix: String
    let title: String
    let steps: [WorkspaceWorkflowStep]
    let tint: Color

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            Text(title)
                .font(Theme.Font.cardTitle)
                .foregroundStyle(Theme.textPrimary)

            HStack(alignment: .top, spacing: Theme.Spacing.md) {
                ForEach(Array(steps.enumerated()), id: \.element.id) { index, step in
                    HStack(alignment: .top, spacing: Theme.Spacing.md) {
                        RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                            .fill(tint.opacity(0.14))
                            .frame(width: 28, height: 28)
                            .overlay {
                                Image(systemName: step.icon)
                                    .font(.system(size: 13, weight: .semibold))
                                    .foregroundStyle(tint)
                            }
                            .accessibilityHidden(true)

                        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                            Text("\(index + 1). \(step.title)")
                                .font(Theme.Font.body.weight(.medium))
                                .foregroundStyle(Theme.textPrimary)
                            Text(step.detail)
                                .font(Theme.Font.caption)
                                .foregroundStyle(Theme.textSecondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("\(prefix).workflow.\(step.id)")

                    if index < steps.count - 1 {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(Theme.textTertiary)
                            .padding(.top, 8)
                            .accessibilityHidden(true)
                    }
                }
            }
        }
        .padding(.vertical, Theme.Spacing.sm)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("\(prefix).workflow")
    }
}

struct WorkspaceHeader: View {
    let configuration: WorkspacePreflightConfiguration
    /// The area's tile colour.
    let tint: Color

    var body: some View {
        ScreenHeader(icon: configuration.icon, tint: tint, title: configuration.title, subtitle: configuration.subtitle)
            // Contain, not combine: the audit samples a merged element across its tinted icon tile.
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("\(configuration.accessibilityPrefix).workspace.header")
    }
}

struct ScopeSummary: View {
    let prefix: String
    let title: String
    let items: [WorkspacePreflightItem]
    let tint: Color

    var body: some View {
        WorkspaceInformationPanel(title: title, icon: "scope", tint: tint) {
            ForEach(items) { item in
                WorkspaceInformationRow(prefix: "\(prefix).scope", item: item, tint: tint)
            }
        }
    }
}

struct PermissionNotice: View {
    let prefix: String
    let title: String
    let items: [WorkspacePreflightItem]
    let tint: Color

    var body: some View {
        WorkspaceInformationPanel(title: title, icon: "checkmark.shield", tint: tint) {
            ForEach(items) { item in
                WorkspaceInformationRow(prefix: "\(prefix).safety", item: item, tint: tint)
            }
        }
    }
}

private struct WorkspaceInformationPanel<Content: View>: View {
    let title: String
    let icon: String
    let tint: Color
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Label(title, systemImage: icon)
                .font(Theme.Font.cardTitle)
                .foregroundStyle(Theme.textPrimary)
                .symbolRenderingMode(.monochrome)

            VStack(spacing: 0) {
                content()
            }
        }
        .padding(Theme.Spacing.md)
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.lg, style: .continuous)
                .fill(Theme.surfaceSecondary)
        )
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.lg, style: .continuous)
                .strokeBorder(Theme.divider, lineWidth: 1)
        )
    }
}

private struct WorkspaceInformationRow: View {
    let prefix: String
    let item: WorkspacePreflightItem
    let tint: Color

    private var itemTint: Color {
        item.tone == .warning ? Theme.warning : tint
    }

    var body: some View {
        HStack(alignment: .top, spacing: Theme.Spacing.md) {
            RoundedRectangle(cornerRadius: Theme.Radius.sm, style: .continuous)
                .fill(itemTint.opacity(0.12))
                .frame(width: 28, height: 28)
                .overlay {
                    Image(systemName: item.icon)
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(itemTint)
                }
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                Text(item.title)
                    .font(Theme.Font.body.weight(.medium))
                    .foregroundStyle(Theme.textPrimary)

                Text(item.detail)
                    .font(Theme.Font.caption)
                    .foregroundStyle(
                        item.tone == .warning ? Theme.warning : Theme.textSecondary
                    )
                    .fixedSize(horizontal: false, vertical: true)
            }

            Spacer(minLength: 0)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .overlay(alignment: .bottom) {
            Divider()
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("\(prefix).\(item.id)")
    }
}

#Preview("System Junk workspace") {
    WorkspacePreflightView(
        configuration: .systemJunkFixture,
        tint: Theme.cleanup,
        tile: Theme.Tile.cleanup
    ) {
        CircularScanButton(title: "Scan") {}
    }
    .frame(width: 1048, height: 720)
}
