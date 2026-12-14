import SwiftUI

/// Asks for the home folder once, then opens Desktop, Documents and Downloads so macOS asks
/// about them now, while this explains it, never in the middle of a scan. Used by the
/// onboarding step and Settings › Folder Access.
struct HomeAccessRequest: View {
    @Environment(AppState.self) private var appState
    @State private var phase: Phase = .idle

    enum Phase: Equatable {
        case idle, asking, checking
        case checked(blocked: [ProtectedHomeFolder])
        case explained(String)
    }

    private var isBusy: Bool { phase == .asking || phase == .checking }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            if appState.homeGrant() == nil || isBusy {
                Button {
                    Task { await request() }
                } label: {
                    Label(String(localized: "onboarding.home.button"), systemImage: "house")
                }
                .controlSize(.large)
                .disabled(isBusy || appState.isFolderPickerPresented)
                .accessibilityIdentifier("home.allow")
            } else {
                Label(String(localized: "onboarding.home.granted"), systemImage: "checkmark.circle.fill")
                    .foregroundStyle(Theme.emerald)
                    .accessibilityIdentifier("home.granted")
            }
            HStack(spacing: Theme.Spacing.xs) {
                if phase == .checking { ProgressView().controlSize(.small) }
                Text(String(localized: "onboarding.home.macOSAsks"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            switch phase {
            case .checked(let blocked) where !blocked.isEmpty:
                MacPrivacyNotice(blocked: blocked)
            case .explained(let message):
                Label(message, systemImage: "exclamationmark.triangle.fill")
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textPrimary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("home.explained")
            default:
                EmptyView()
            }
        }
    }

    private func request() async {
        phase = .asking
        switch await appState.requestHomeAccess() {
        case .granted:
            phase = .checking
            phase = .checked(blocked: await appState.checkHomePrivacy())
        case .rejected(let message):
            phase = .explained(message)
        case .cancelled:
            phase = .idle
        case .failed(let state):
            phase = .explained(state.failureMessage)
        }
    }
}

/// Onboarding: one line, one button, skippable with Not Now.
struct HomeAccessStep: View {
    var body: some View {
        VStack(spacing: Theme.Spacing.lg) {
            VStack(spacing: Theme.Spacing.xs) {
                Image(systemName: "house.fill")
                    .font(.system(size: 44))
                    .foregroundStyle(Theme.emerald)
                    .accessibilityHidden(true)
                Text(String(localized: "onboarding.home.title"))
                    .font(Theme.Font.screenTitle)
                    .foregroundStyle(Theme.textPrimary)
                Text(String(localized: "onboarding.home.detail"))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HomeAccessRequest()
                .frame(maxWidth: 460, alignment: .leading)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("onboarding.homeAccess")
    }
}
