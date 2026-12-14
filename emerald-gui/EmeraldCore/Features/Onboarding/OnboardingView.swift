import SwiftUI

/// First-launch product orientation for the sandboxed App Store edition.
///
/// One step offers the home folder once (the standard open panel, skippable); nothing else
/// opens a picker or asks for a system permission. Skipped, each tool asks when it needs a folder.
struct OnboardingView: View {
    let onComplete: () -> Void

    @State private var currentStep: OnboardingStep = .welcome
    @State private var animateContent = false
    @AppStorage(MenuBarConsentPolicy.preferenceKey, store: TestProcessIsolation.appStorage)
    private var showMenuBarIcon = true

    @Environment(\.emeraldReduceMotion) private var reduceMotion
    @Environment(AppState.self) private var appState

    var body: some View {
        VStack(spacing: 0) {
            stepIndicator
                .padding(.top, Theme.Spacing.lg)
                .padding(.bottom, Theme.Spacing.md)

            Divider()

            ScrollView {
                Group {
                    switch currentStep {
                    case .welcome:
                        welcomeStep
                    case .privacy:
                        privacyStep
                    case .homeAccess:
                        HomeAccessStep()
                    case .ready:
                        readyStep
                    }
                }
                .frame(maxWidth: .infinity, minHeight: 390, alignment: .top)
                .padding(.horizontal, Theme.Spacing.xxl)
                .padding(.vertical, Theme.Spacing.xl)
                .opacity(animateContent ? 1 : 0)
                .offset(y: animateContent ? 0 : 10)
            }

            Divider()
            actionBar
        }
        .frame(width: 640, height: 580)
        .background(Theme.surfacePrimary)
        .onAppear { revealCurrentStep() }
        .onChange(of: currentStep) { _, _ in revealCurrentStep() }
    }

    private var stepIndicator: some View {
        HStack(spacing: Theme.Spacing.sm) {
            ForEach(OnboardingStep.allCases) { step in
                Capsule()
                    .fill(step == currentStep ? Theme.emeraldDeep : Theme.emerald.opacity(0.25))
                    .frame(width: step == currentStep ? 30 : 9, height: 8)
                    .motionAwareAnimation(.spring(response: 0.35), value: currentStep)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(String(
            format: String(localized: "onboarding.step.progress"),
            currentStep.rawValue + 1,
            OnboardingStep.allCases.count
        ))
        .accessibilityValue(currentStep.accessibilityName)
        .accessibilityIdentifier("onboarding.step")
    }

    private var welcomeStep: some View {
        VStack(spacing: Theme.Spacing.lg) {
            // The app's own mark: the single crystal of the app icon.
            CrystalIcon()
                .frame(width: 56, height: 56)
                .accessibilityHidden(true)

            VStack(spacing: Theme.Spacing.xs) {
                Text(String(localized: "onboarding.welcome.title"))
                    .font(Theme.Font.screenTitle)
                    .foregroundStyle(Theme.textPrimary)

                Text(String(localized: "onboarding.welcome.subtitle"))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }

            VStack(spacing: Theme.Spacing.sm) {
                featureRow(
                    icon: "sparkles",
                    title: String(localized: "onboarding.feature.clean.title"),
                    description: String(localized: "onboarding.feature.clean.desc"),
                    color: Theme.cleanup
                )
                featureRow(
                    icon: "shield.checkered",
                    title: String(localized: "onboarding.feature.protect.title"),
                    description: String(localized: "onboarding.feature.protect.desc"),
                    color: Theme.protection
                )
                featureRow(
                    icon: "chart.bar.xaxis",
                    title: String(localized: "onboarding.feature.insight.title"),
                    description: String(localized: "onboarding.feature.insight.desc"),
                    color: Theme.files
                )
            }
        }
        .accessibilityIdentifier("onboarding.welcome")
    }

    private func featureRow(
        icon: String,
        title: String,
        description: String,
        color: Color
    ) -> some View {
        HStack(alignment: .top, spacing: Theme.Spacing.md) {
            Image(systemName: icon)
                .font(.title3)
                .foregroundStyle(color)
                .frame(width: 28)
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(Theme.Font.cardTitle)
                    .foregroundStyle(Theme.textPrimary)
                Text(description)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .padding(Theme.Spacing.md)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Theme.surfaceSecondary)
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
        .accessibilityElement(children: .combine)
    }

    private var privacyStep: some View {
        VStack(spacing: Theme.Spacing.lg) {
            VStack(spacing: Theme.Spacing.xs) {
                Image(systemName: "hand.raised.fill")
                    .font(.system(size: 44))
                    .foregroundStyle(Theme.emerald)
                    .accessibilityHidden(true)

                Text(String(localized: "onboarding.privacy.title"))
                    .font(Theme.Font.screenTitle)
                    .foregroundStyle(Theme.textPrimary)
                Text(String(localized: "onboarding.privacy.subtitle"))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }

            VStack(spacing: Theme.Spacing.sm) {
                privacyRow(
                    icon: "laptopcomputer",
                    titleKey: "onboarding.privacy.local.title",
                    detailKey: "onboarding.privacy.local.detail"
                )
                privacyRow(
                    icon: "folder.badge.plus",
                    titleKey: "onboarding.privacy.folder.title",
                    detailKey: "onboarding.privacy.folder.detail"
                )
                privacyRow(
                    icon: "checklist",
                    titleKey: "onboarding.privacy.review.title",
                    detailKey: "onboarding.privacy.review.detail"
                )
                // Checked by default; leaving it checked stores nothing, so the default stays on.
                // A titled toggle stays one checkbox for VoiceOver and UI tests; the detail is its hint.
                // Laid out like the rows above, with the checkbox in place of the icon.
                HStack(alignment: .top, spacing: Theme.Spacing.md) {
                    Toggle(String(localized: "onboarding.menuBar.toggle"), isOn: $showMenuBarIcon)
                        .toggleStyle(.checkbox)
                        .labelsHidden()
                        .frame(width: 24)
                        .accessibilityHint(Text(String(localized: "onboarding.menuBar.detail")))
                        .accessibilityIdentifier("onboarding.menuBar")
                    VStack(alignment: .leading, spacing: 2) {
                        Text(String(localized: "onboarding.menuBar.toggle"))
                            .font(Theme.Font.cardTitle)
                            .foregroundStyle(Theme.textPrimary)
                        Text(String(localized: "onboarding.menuBar.detail"))
                            .font(Theme.Font.caption)
                            .foregroundStyle(Theme.textSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .accessibilityHidden(true)
                    .onTapGesture { showMenuBarIcon.toggle() }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        // A container, so the checkbox inside keeps its own identifier.
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("onboarding.privacy")
    }

    private func privacyRow(icon: String, titleKey: String, detailKey: String) -> some View {
        HStack(alignment: .top, spacing: Theme.Spacing.md) {
            Image(systemName: icon)
                .font(.body.weight(.semibold))
                .foregroundStyle(Theme.emerald)
                .frame(width: 24)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(String(localized: String.LocalizationValue(titleKey)))
                    .font(Theme.Font.cardTitle)
                    .foregroundStyle(Theme.textPrimary)
                Text(String(localized: String.LocalizationValue(detailKey)))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }

    private var readyStep: some View {
        VStack(spacing: Theme.Spacing.xl) {
            Spacer(minLength: Theme.Spacing.md)

            Image(systemName: "checkmark.seal.fill")
                .font(.system(size: 60))
                .foregroundStyle(Theme.emerald)
                .accessibilityHidden(true)

            VStack(spacing: Theme.Spacing.sm) {
                Text(String(localized: "onboarding.ready.title"))
                    .font(Theme.Font.screenTitle)
                    .foregroundStyle(Theme.textPrimary)
                Text(String(localized: "onboarding.ready.subtitle"))
                    .font(Theme.Font.body)
                    .foregroundStyle(Theme.textSecondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Label {
                Text(String(localized: "onboarding.ready.noPermission"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "lock.open")
                    .foregroundStyle(Theme.emerald)
            }
            .padding(Theme.Spacing.lg)
            .frame(maxWidth: 460, alignment: .leading)
            .background(Theme.surfaceSecondary)
            .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))

            Spacer(minLength: Theme.Spacing.md)
        }
        .accessibilityIdentifier("onboarding.ready")
    }

    private var actionBar: some View {
        HStack(spacing: Theme.Spacing.md) {
            if currentStep != .welcome {
                Button(String(localized: "onboarding.back")) {
                    moveBackward()
                }
                .controlSize(.large)
                .accessibilityIdentifier("onboarding.back")
            }

            Spacer()

            Button(currentStep == .ready
                   ? String(localized: "onboarding.ready.button")
                   : currentStep == .homeAccess && appState.homeGrant() == nil
                   ? String(localized: "onboarding.home.skip")
                   : String(localized: "onboarding.continue")) {
                if currentStep == .ready {
                    onComplete()
                } else {
                    moveForward()
                }
            }
            .buttonStyle(.borderedProminent)
            .tint(Theme.accent)
            .controlSize(.large)
            .keyboardShortcut(.defaultAction)
            .accessibilityIdentifier("onboarding.primaryAction")
        }
        .padding(.horizontal, Theme.Spacing.xl)
        .padding(.vertical, Theme.Spacing.md)
    }

    private func moveForward() {
        guard let next = OnboardingStep(rawValue: currentStep.rawValue + 1) else { return }
        currentStep = next
    }

    private func moveBackward() {
        guard let previous = OnboardingStep(rawValue: currentStep.rawValue - 1) else { return }
        currentStep = previous
    }

    private func revealCurrentStep() {
        animateContent = false
        withMotionAwareAnimation(.easeOut(duration: 0.3), reduceMotion: reduceMotion) {
            animateContent = true
        }
    }
}

enum OnboardingStep: Int, CaseIterable, Identifiable {
    case welcome
    case privacy
    case homeAccess
    case ready

    var id: Int { rawValue }

    var accessibilityName: String {
        switch self {
        case .welcome: return String(localized: "onboarding.step.welcome")
        case .privacy: return String(localized: "onboarding.step.privacy")
        case .homeAccess: return String(localized: "onboarding.step.home")
        case .ready: return String(localized: "onboarding.step.ready")
        }
    }
}

#if DEBUG
#Preview {
    OnboardingView(onComplete: {})
        .environment(FixtureFolderAccessEnvironment.makeAppState(arguments: [FixtureFolderAccessEnvironment.emptyArgument]))
}
#endif
