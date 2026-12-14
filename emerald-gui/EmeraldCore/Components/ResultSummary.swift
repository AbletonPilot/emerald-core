import SwiftUI
@preconcurrency import EmeraldRustFFI

/// A result's colour, chosen from its conclusion: calm for no problem, warning or danger only
/// for real risk. A gap in coverage is a grey note, never a warning.
enum ResultTone: Equatable {
        /// Nothing wrong.
        case calm
        /// Something to look at, not a risk by itself.
        case neutral
        /// A real risk worth acting on.
        case attention
        /// A real, serious risk.
        case danger

        var color: Color {
            switch self {
            case .calm: Theme.success
            case .neutral: Theme.textSecondary
            case .attention: Theme.warning
            case .danger: Theme.danger
            }
        }

        var symbol: String {
            switch self {
            case .calm: "checkmark.circle.fill"
            case .neutral: "info.circle.fill"
            case .attention: "exclamationmark.triangle.fill"
            case .danger: "exclamationmark.octagon.fill"
            }
        }
}

/// The one thing a result asks the user to do. Optional next steps, such as scanning again after a
/// clean result, are drawn as a secondary button so the screen keeps one primary action.
struct ResultAction {
    let title: String
    var icon: String?
    var identifier: String?
    var isDisabled = false
    var isPrimary = true
    /// What VoiceOver says when the title alone leaves out the count or size.
    var accessibilityLabel: String?
    /// The size the action works on, shown after the title as Purge's primary carries it
    /// ("Clean Selected (4.55 GB)"). The titles already end on their count ("Delete (2)"),
    /// so the size follows a dot.
    var bytes: UInt64?
    let perform: () -> Void

    var label: String {
        guard let bytes, bytes > 0 else { return title }
        return "\(title) · \(bytes.formattedBytes)"
    }
}

/// The one bar under every tool result, the same in every tool: "Scan Again ▾" on the left
/// (with the same settings, or back to change them), the selection or result in one line in the
/// middle, and the screen's one primary action on the right. Identifiers: "<tool>.resultBar",
/// "<tool>.scanAgain" (the menu), "<tool>.scanAgain.same", "<tool>.scanAgain.change",
/// "<tool>.resultBar.status" and the primary action's own identifier.
struct ResultBar: View {
    let tool: String
    /// The selection, or the result, in one line.
    let status: String
    var statusIsActive = false
    /// Scans again at once with the settings the last scan used.
    var sameSettings: (() -> Void)?
    /// Back to the tool's start screen with the last folder and settings kept.
    var changeSettings: (() -> Void)?
    var isRescanDisabled = false
    var primary: ResultAction?
    /// Where keyboard and VoiceOver focus come back to after the confirmation closes.
    var primaryFocus: FocusState<Bool>.Binding?
    var primaryAccessibilityFocus: AccessibilityFocusState<Bool>.Binding?
    /// The bar's own identifier when a screen already has one ("<tool>.resultBar" otherwise).
    /// Set here, never as a modifier on the bar: a parent identifier would hide the buttons'.
    var identifier: String?

    var body: some View {
        ViewThatFits(in: .horizontal) {
            // Equal sides keep the status in the middle with or without a primary; the height is
            // the primary's either way, so the bar does not move between a result and its receipt.
            HStack(spacing: Theme.Spacing.lg) {
                HStack(spacing: 0) { rescan; Spacer(minLength: 0) }.frame(maxWidth: .infinity)
                statusText.lineLimit(1).fixedSize()
                // Never empty, so this side keeps its width when there is no primary.
                HStack(spacing: 0) { Spacer(minLength: 0); primaryButton }.frame(maxWidth: .infinity)
            }
            .frame(minHeight: EmeraldButton.ButtonSize.large.height)
            // A long translation in a small window: the line above, the two buttons below.
            VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
                statusText.lineLimit(2)
                HStack(spacing: Theme.Spacing.md) {
                    rescan
                    Spacer(minLength: Theme.Spacing.md)
                    primaryButton
                }
            }
        }
        .padding(.horizontal, Theme.Spacing.xxl)
        .padding(.vertical, Theme.Spacing.lg)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(identifier ?? "\(tool).resultBar")
    }

    private var rescan: some View {
        Menu {
            Button(String(localized: "resultBar.sameSettings")) { sameSettings?() }
                .disabled(sameSettings == nil)
                .accessibilityIdentifier("\(tool).scanAgain.same")
            Button(String(localized: "resultBar.changeSettings")) { changeSettings?() }
                .disabled(changeSettings == nil)
                .accessibilityIdentifier("\(tool).scanAgain.change")
        } label: {
            Label(String(localized: "common.scanAgain"), systemImage: "arrow.clockwise")
        }
        .fixedSize()
        .disabled(isRescanDisabled || (sameSettings == nil && changeSettings == nil))
        // The two choices as actions too, so VoiceOver's actions list reaches them without the menu.
        .accessibilityAction(named: Text(String(localized: "resultBar.sameSettings"))) {
            if !isRescanDisabled { sameSettings?() }
        }
        .accessibilityAction(named: Text(String(localized: "resultBar.changeSettings"))) {
            if !isRescanDisabled { changeSettings?() }
        }
        .accessibilityIdentifier("\(tool).scanAgain")
    }

    private var statusText: some View {
        Text(status)
            .font(Theme.Font.body)
            .foregroundStyle(statusIsActive ? Theme.accentText : Theme.textSecondary)
            .monospacedDigit()
            .accessibilityIdentifier("\(tool).resultBar.status")
    }

    @ViewBuilder private var primaryButton: some View {
        if let primary {
            EmeraldButton(title: primary.label, icon: primary.icon, isDisabled: primary.isDisabled,
                          action: primary.perform)
                .fixedSize()
                .modifier(ReturnFocus(focus: primaryFocus, accessibilityFocus: primaryAccessibilityFocus))
                .accessibilityLabel(primary.accessibilityLabel.map { Text($0) } ?? Text(primary.label))
                .accessibilityIdentifier(primary.identifier ?? "\(tool).resultBar.primary")
        }
    }
}

private struct ReturnFocus: ViewModifier {
    let focus: FocusState<Bool>.Binding?
    let accessibilityFocus: AccessibilityFocusState<Bool>.Binding?

    func body(content: Content) -> some View {
        switch (focus, accessibilityFocus) {
        case let (focus?, accessibility?): content.focused(focus).accessibilityFocused(accessibility)
        case let (focus?, nil): content.focused(focus)
        case let (nil, accessibility?): content.accessibilityFocused(accessibility)
        case (nil, nil): content
        }
    }
}

extension ResultBar {
    /// "3 selected · 1.2 GB", or nothing selected yet.
    static func selection(count: Int, bytes: UInt64?) -> String {
        guard count > 0 else { return String(localized: "resultBar.noneSelected") }
        let selected = String(format: String(localized: "common.selectedCount"), count)
        return bytes.map { "\(selected) · \($0.formattedBytes)" } ?? selected
    }
}

extension EnvironmentValues {
    /// The folder the tool on screen scanned (a grant or location id), so its result can say
    /// when macOS kept part of the home folder out.
    @Entry var scannedFolderID: String?
}

/// Names the protected home folders macOS refused for the scanned folder, if any.
private struct MacPrivacyBanner: View {
    let folderID: String
    // Optional: a result shown in a sheet or window without the app state says nothing.
    @Environment(AppState.self) private var appState: AppState?
    @State private var blocked: [ProtectedHomeFolder] = []

    var body: some View {
        Group {
            if !blocked.isEmpty { MacPrivacyNotice(blocked: blocked) }
        }
        .task(id: folderID) { blocked = await appState?.macBlockedFolders(for: folderID) ?? [] }
    }
}

/// The top of every result, completion or partial screen, in one shape for every tool:
/// one conclusion line, one thing to do (a button, or a plain line such as "Nothing to do"),
/// and the rest folded under Details.
struct ResultSummary<Details: View>: View {
    let tone: ResultTone
    let conclusion: String
    /// Grey lines under the conclusion, e.g. files that could not be checked.
    var note: String?
    var action: ResultAction?
    /// Said instead of a button: "Nothing to do", or what to do below ("Choose items below").
    var nextStep: String?
    var identifier = "result.summary"
    /// False when the details happen to be empty this time, so no empty Details toggle shows.
    var hasDetails = true
    @ViewBuilder var details: () -> Details

    @State private var showsDetails = false
    @Environment(\.scannedFolderID) private var scannedFolderID

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            HStack(alignment: .center, spacing: Theme.Spacing.md) {
                Image(systemName: tone.symbol)
                    .font(.system(size: 26))
                    .foregroundStyle(tone.color)
                    .symbolRenderingMode(.hierarchical)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(conclusion)
                        .font(Theme.Font.sectionHeader)
                        .lineLimit(2)
                        .accessibilityIdentifier("\(identifier).conclusion")
                    if let note {
                        Text(note)
                            .font(Theme.Font.body)
                            .foregroundStyle(Theme.textSecondary)
                            // No fixedSize: measured at a narrow width it reports a tall height and
                            // pushes small windows past their bottom edge.
                            .lineLimit(nil)
                            .accessibilityIdentifier("\(identifier).note")
                    }
                }
                Spacer(minLength: Theme.Spacing.md)
                if let action {
                    EmeraldButton(title: action.title, icon: action.icon, style: action.isPrimary ? .primary : .secondary,
                                  size: .small, isDisabled: action.isDisabled, action: action.perform)
                        .fixedSize()
                        .accessibilityIdentifier(action.identifier ?? "\(identifier).action")
                } else if let nextStep {
                    Text(nextStep)
                        .font(Theme.Font.body)
                        .foregroundStyle(Theme.textSecondary)
                        .multilineTextAlignment(.trailing)
                        .accessibilityIdentifier("\(identifier).nextStep")
                }
            }
            let showsToggle = Details.self != EmptyView.self && hasDetails
            if showsToggle {
                ResultDetailsToggle(isExpanded: $showsDetails, identifier: "\(identifier).detailsToggle")
            }
            if let scannedFolderID {
                MacPrivacyBanner(folderID: scannedFolderID)
            }
            if showsToggle {
                if showsDetails {
                    VStack(alignment: .leading, spacing: Theme.Spacing.xs) { details() }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityElement(children: .contain)
                        .accessibilityIdentifier("\(identifier).details")
                }
            }
        }
        .padding(Theme.Spacing.md)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md)
            .fill((tone == .neutral ? Theme.textPrimary : tone.color).opacity(tone == .neutral ? 0.04 : 0.08)))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(identifier)
    }
}

/// "Details ›", the same toggle as the preflight screens': a real button, so keyboard and
/// VoiceOver users open it like any other control.
struct ResultDetailsToggle: View {
    @Binding var isExpanded: Bool
    let identifier: String

    var body: some View {
        Button { isExpanded.toggle() } label: {
            HStack(spacing: Theme.Spacing.xs) {
                Text(String(localized: "result.details"))
                Image(systemName: isExpanded ? "chevron.down" : "chevron.right")
                    .font(.system(size: 10, weight: .semibold))
                    .accessibilityHidden(true)
            }
            .font(Theme.Font.body)
            .foregroundStyle(Theme.textSecondary)
            .padding(.vertical, 2)
            // The whole line, words, arrow and the space between them, opens it.
            .contentShape(Rectangle())
        }
        .buttonStyle(.borderless)
        .accessibilityHint(Text(String(localized: isExpanded ? "common.a11y.collapse" : "common.a11y.expand")))
        .accessibilityIdentifier(identifier)
    }
}

extension View {
    /// A DisclosureGroup's label that opens and closes it from its words too: macOS's group
    /// answers only its small triangle. The triangle keeps working; assistive apps keep the
    /// group's own expand action.
    func togglesDisclosure(_ isExpanded: Binding<Bool>) -> some View {
        contentShape(Rectangle())
            .onTapGesture { isExpanded.wrappedValue.toggle() }
    }
}

/// One fact inside Details: a label and its value, or a plain line.
struct ResultDetailLine: View {
    let text: String
    var value: String?

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(text).foregroundStyle(Theme.textSecondary)
            if let value {
                Spacer(minLength: Theme.Spacing.sm)
                Text(value).monospacedDigit()
            }
        }
        .font(Theme.Font.caption)
        .accessibilityElement(children: .combine)
    }
}

extension FfiScanIssueReason {
    /// Why files were not checked, in plain words. Engine reasons that mean the same thing to a
    /// person share one sentence, and each sentence appears once, in first-seen order.
    static func plainLabels(_ reasons: [FfiScanIssueReason]) -> [String] {
        var seen = Set<String>()
        return reasons.map(\.plainLabel).filter { seen.insert($0).inserted }
    }

    var plainLabel: String {
        switch self {
        case .fileTooLarge: String(localized: "scanIssue.plain.tooLarge")
        case .totalBytesExceeded, .entryBudgetExceeded, .deadlineExceeded, .findingLimitExceeded:
            String(localized: "scanIssue.plain.limit")
        case .archiveDepthExceeded, .archiveEntryBudgetExceeded, .archiveInspectionUnsupported:
            String(localized: "scanIssue.plain.archive")
        case .encryptedArchiveUnsupported: String(localized: "scanIssue.plain.encrypted")
        case .permissionDenied: String(localized: "scanIssue.plain.permission")
        case .inputUnavailable: String(localized: "scanIssue.plain.unavailable")
        case .identityChanged: String(localized: "scanIssue.plain.changed")
        case .candidatePathBytesExceeded: String(localized: "scanIssue.plain.longPath")
        }
    }
}
