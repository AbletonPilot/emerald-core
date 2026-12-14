import SwiftUI

/// One layout for every tool state: start, permission needed, scanning, empty, partial,
/// error and done. The visual sits in a fixed box at a fixed distance from the top, so the
/// title, the one-sentence detail and the buttons land in the same place in every state and
/// every tool. Longer explanations go into the ⓘ popover, not the card. The caller scrolls.
struct StateCard<Visual: View>: View {
    let title: String
    var titleIdentifier: String?
    /// At most one sentence.
    var detail: String?
    var detailIdentifier: String?
    /// A big number above the title (sizes, counts), shown first.
    var metric: AnyView?
    /// ⓘ content: ``InfoText`` or richer detail.
    var info: AnyView?
    var infoIdentifier: String?
    var primary: StateCardAction?
    var secondary: StateCardAction?
    /// Facts under the detail (stat pills, a warning line).
    var extra: AnyView?
    /// Under the buttons: a "Details" disclosure.
    var footer: AnyView?
    @ViewBuilder let visual: () -> Visual

    static var visualHeight: CGFloat { 132 }

    var body: some View {
        VStack(spacing: Theme.Spacing.lg) {
            visual()
                .frame(height: Self.visualHeight)

            VStack(spacing: Theme.Spacing.sm) {
                if let metric {
                    metric
                        .font(.system(size: 40, weight: .bold, design: .rounded))
                        .foregroundStyle(Theme.textPrimary)
                }
                HStack(alignment: .firstTextBaseline, spacing: Theme.Spacing.xs) {
                    Text(title)
                        .font(.system(size: 20, weight: .semibold))
                        .foregroundStyle(Theme.textPrimary)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier(titleIdentifier ?? "state.title")
                    if let info {
                        InfoButton(identifier: infoIdentifier) { info }
                    }
                }
                if let detail {
                    Text(detail)
                        .font(.system(size: 14))
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(3)
                        .accessibilityIdentifier(detailIdentifier ?? "state.detail")
                }
            }
            .fixedSize(horizontal: false, vertical: true)

            if let extra { extra }

            if primary != nil || secondary != nil {
                VStack(spacing: Theme.Spacing.md) {
                    if let primary {
                        primary.button(style: .primary, size: .large)
                    }
                    if let secondary {
                        secondary.button(style: .secondary, size: .medium)
                    }
                }
                .padding(.top, Theme.Spacing.xs)
            }

            if let footer { footer }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: 560)
        .padding(.horizontal, Theme.Spacing.xl)
        .padding(.top, 28)
        .padding(.bottom, Theme.Spacing.xl)
        .frame(maxWidth: .infinity)
        // No fade of its own: the card is readable (and in the accessibility tree) the moment it
        // appears; the emblem's settle, the count-up and the ring carry the motion.
        .accessibilityElement(children: .contain)
    }
}

/// A StateCard button. Only a non-destructive action may be the Return default.
struct StateCardAction {
    let title: String
    var icon: String?
    let identifier: String
    var isDisabled = false
    var isDefault = false
    /// Escape answers it (stopping a scan).
    var isCancel = false
    let action: () -> Void

    @ViewBuilder
    func button(style: EmeraldButton.Style, size: EmeraldButton.ButtonSize) -> some View {
        if style == .primary {
            CircularScanButton(title: title, icon: icon, identifier: identifier, hint: nil,
                               isDefault: isDefault, action: action)
                .disabled(isDisabled)
        } else {
            EmeraldButton(title: title, icon: icon, style: style, size: size, isDisabled: isDisabled, action: action)
                .keyboardShortcut(isCancel ? .cancelAction : nil)
                .accessibilityIdentifier(identifier)
        }
    }
}

/// ⓘ: a short explanation on demand, reachable with Tab and read by VoiceOver.
struct InfoButton<Content: View>: View {
    var identifier: String?
    @ViewBuilder let content: () -> Content
    @State private var isPresented = false

    var body: some View {
        Button {
            isPresented.toggle()
        } label: {
            Image(systemName: "info.circle")
                .font(.system(size: 14, weight: .regular))
                .foregroundStyle(Theme.textSecondary)
                .frame(width: 22, height: 22)
                .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .help(String(localized: "common.moreInfo"))
        .accessibilityLabel(String(localized: "common.moreInfo"))
        .accessibilityIdentifier(identifier ?? "info.button")
        .popover(isPresented: $isPresented, arrowEdge: .bottom) {
            ScrollView {
                content()
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(Theme.Spacing.lg)
            }
            .frame(width: 360)
            .frame(maxHeight: 420)
        }
    }
}

extension InfoButton where Content == InfoText {
    init(text: String, identifier: String? = nil) {
        self.identifier = identifier
        self.content = { InfoText(text: text) }
    }
}

/// A short fact as structure rather than prose: an icon and a few words, the sentence
/// behind it in the tooltip and VoiceOver.
struct StatusChip: View {
    let icon: String
    let text: String
    var detail: String?
    var tint: Color = Theme.textSecondary

    var body: some View {
        Label(text, systemImage: icon)
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(tint)
            .lineLimit(1)
            // A chip is a few words: it keeps them whole rather than shrinking into "…".
            .fixedSize()
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Capsule().fill(Theme.textPrimary.opacity(0.06)))
            .help(detail ?? text)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(detail ?? text)
            .accessibilityAddTraits(.isStaticText)
    }
}

struct InfoText: View {
    let text: String

    var body: some View {
        Text(text)
            .font(Theme.Font.body)
            .foregroundStyle(Theme.textPrimary)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}

#Preview("States") {
    HStack(spacing: 0) {
        StateCard(title: "Ready to scan", detail: "Only Caches and Logs are read; nothing is removed.",
                  info: AnyView(InfoText(text: "Longer explanation")),
                  primary: StateCardAction(title: "Scan", identifier: "p", isDefault: true, action: {})) {
            HeroEmblem(symbol: "trash.fill", tint: Theme.Tile.cleanup)
        }
        StateCard(title: "Scanning…", detail: "Reviewing Library",
                  secondary: StateCardAction(title: "Cancel", identifier: "c", action: {})) {
            ProgressRing(progress: 0.4, size: 80)
        }
    }
    .frame(width: 1000, height: 560)
}
