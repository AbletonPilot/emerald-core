import SwiftUI

/// Local idle presentation; ScanCleanFlowView retains all action and flow state and draws
/// the header. Start and permission-needed are both a StateCard: one sentence, one button,
/// the scope, safety and steps folded under Details.
struct SystemJunkIdleWorkspace: View {
    let configuration: WorkspacePreflightConfiguration
    let primaryActionTitle: String
    let isPrimaryActionDisabled: Bool
    let onPrimaryAction: () -> Void

    @State private var isDetailsExpanded = false

    private var access: WorkspacePreflightItem? {
        configuration.scopeItems.first { $0.id == "libraryAccess" }
    }

    private var scanOnly: WorkspacePreflightItem? {
        configuration.safetyItems.first { $0.id == "scanOnly" }
    }

    /// The Library is granted once its access line stops asking for anything.
    private var isGranted: Bool { access?.icon == "checkmark.shield" }

    var body: some View {
        ScrollView {
            StateCard(
                title: configuration.statusTitle,
                detail: isGranted ? scanOnly?.detail : access?.detail,
                detailIdentifier: isGranted ? "systemJunk.idle.scanOnly" : "systemJunk.idle.access",
                primary: StateCardAction(
                    title: primaryActionTitle,
                    icon: isGranted ? "magnifyingglass" : "folder.badge.plus",
                    identifier: "scan.primary",
                    isDisabled: isPrimaryActionDisabled,
                    // Scanning and choosing a folder change nothing, so Return may start them.
                    isDefault: true,
                    action: onPrimaryAction
                ),
                extra: AnyView(chips),
                footer: AnyView(detailsDisclosure)
            ) {
                HeroEmblem(symbol: isGranted ? "trash.fill" : "folder.badge.plus", tint: Theme.Tile.cleanup)
            }
            .accessibilityIdentifier(isGranted ? "state.start" : "state.permission")
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Theme.surfacePrimary)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("systemJunk.idle.workspace")
    }

    /// The fact the sentence does not carry, as a chip: access when granted, read-only otherwise.
    @ViewBuilder
    private var chips: some View {
        if isGranted, let access {
            StatusChip(icon: "checkmark.shield", text: access.title, detail: access.detail, tint: Theme.success)
                .accessibilityIdentifier("systemJunk.idle.access")
        } else if let scanOnly {
            StatusChip(icon: scanOnly.icon, text: scanOnly.title, detail: scanOnly.detail)
                .accessibilityIdentifier("systemJunk.idle.scanOnly")
        }
    }

    private var detailsDisclosure: some View {
        VStack(spacing: Theme.Spacing.lg) {
            Button {
                isDetailsExpanded.toggle()
            } label: {
                HStack(spacing: Theme.Spacing.xs) {
                    Text(String(localized: "systemJunk.idle.details"))
                    Image(systemName: isDetailsExpanded ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .accessibilityHidden(true)
                }
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(Theme.accentText)
            }
            .buttonStyle(.borderless)
            .accessibilityHint(Text(String(localized: isDetailsExpanded ? "common.a11y.collapse" : "common.a11y.expand")))
            .accessibilityIdentifier("systemJunk.idle.detailsToggle")

            if isDetailsExpanded {
                details
                    .frame(maxWidth: 520)
                    .motionAwareTransition(.opacity)
            }
        }
    }

    private var details: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
            ScopeSummary(prefix: configuration.accessibilityPrefix, title: configuration.scopeTitle,
                items: configuration.scopeItems, tint: Theme.cleanup)
            PermissionNotice(prefix: configuration.accessibilityPrefix, title: configuration.safetyTitle,
                items: configuration.safetyItems, tint: Theme.cleanup)
            VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                Text(configuration.workflowTitle)
                    .font(Theme.Font.cardTitle)
                ForEach(Array(configuration.workflowSteps.enumerated()), id: \.element.id) { index, step in
                    VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                        Text("\(index + 1). \(step.title)")
                            .font(Theme.Font.body.weight(.semibold))
                        Text(step.detail)
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.textSecondary)
                    }
                }
            }
        }
        .multilineTextAlignment(.leading)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("systemJunk.idle.details")
    }
}
