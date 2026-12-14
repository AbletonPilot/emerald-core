import SwiftUI

/// Pre-scan surface shared by feature screens, in the ``StateCard`` shape: the header with the
/// tool's one line, then the status, the tool's own controls (folders, filters) and the one
/// primary action in the same place as every other state.
struct IdleHero<CTA: View, Extra: View>: View {
    let icon: String
    let tint: Color
    let tile: Color
    let title: String
    let subtitle: String
    let status: String
    @ViewBuilder var cta: () -> CTA
    @ViewBuilder var extra: () -> Extra

    init(
        icon: String,
        tint: Color,
        tile: Color? = nil,
        title: String,
        subtitle: String,
        status: String = String(localized: "scan.status.ready"),
        @ViewBuilder cta: @escaping () -> CTA,
        @ViewBuilder extra: @escaping () -> Extra = { EmptyView() }
    ) {
        self.icon = icon
        self.tint = tint
        self.tile = tile ?? tint
        self.title = title
        self.subtitle = subtitle
        self.status = status
        self.cta = cta
        self.extra = extra
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.Spacing.lg) {
                ScreenHeader(icon: icon, tint: tile, title: title, subtitle: subtitle)
                StateCard(
                    title: status,
                    titleIdentifier: "scan.status",
                    extra: AnyView(VStack(spacing: Theme.Spacing.lg) {
                        extra()
                            .multilineTextAlignment(.leading)
                        cta()
                    })
                ) {
                    HeroEmblem(symbol: icon, tint: tile)
                }
                .frame(maxWidth: .infinity)
            }
            .frame(maxWidth: 980, alignment: .leading)
            .padding(.horizontal, Theme.Spacing.xxl)
            .padding(.vertical, Theme.Spacing.xl)
            .frame(maxWidth: .infinity, alignment: .top)
        }
        .scrollBounceBehavior(.basedOnSize)
        .background(Theme.surfacePrimary)
    }
}

/// The one primary action of a screen: a native prominent button in the accent, wide enough
/// to find at a glance. The legacy type name is kept to avoid touching every feature call site.
struct CircularScanButton: View {
    static let accessibilityIdentifier = "scan.primary"
    static let accessibilityHint = String(
        localized: "scan.primary.hint"
    )

    let title: String
    var icon: String?
    var identifier: String = Self.accessibilityIdentifier
    var hint: String? = Self.accessibilityHint
    /// Only a non-destructive action (scan, choose a folder, review) may answer Return.
    var isDefault = true
    let action: () -> Void

    init(
        title: String,
        tint _: Color = Theme.emerald,
        diameter _: CGFloat = 112,
        icon: String? = nil,
        identifier: String = Self.accessibilityIdentifier,
        hint: String? = Self.accessibilityHint,
        isDefault: Bool = true,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.icon = icon
        self.identifier = identifier
        self.hint = hint
        self.isDefault = isDefault
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Label {
                Text(title)
            } icon: {
                if let icon { Image(systemName: icon) }
            }
            .font(.system(size: 15, weight: .semibold))
            .frame(minWidth: 200, minHeight: 32)
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.large)
        .tint(Theme.accent)
        .keyboardShortcut(isDefault ? .defaultAction : nil)
        .accessibilityIdentifier(identifier)
        .accessibilityLabel(title)
        .accessibilityHint(hint ?? "")
        .help(hint ?? title)
    }
}

#Preview("Idle hero — System Junk") {
    IdleHero(
        icon: "sparkles",
        tint: Theme.emerald,
        title: "System Junk",
        subtitle: "Run a comprehensive 5-axis system analysis"
    ) {
        CircularScanButton(title: "Scan") {}
    }
    .frame(width: 720, height: 640)
    .emeraldBackdrop()
}
