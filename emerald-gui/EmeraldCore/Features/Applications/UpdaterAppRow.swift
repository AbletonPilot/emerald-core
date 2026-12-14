import SwiftUI
import EmeraldRustFFI
import UniformTypeIdentifiers

/// A single row displaying an updatable app with version comparison and update action.
///
/// Extracted from ``UpdaterView`` to keep the parent under the 800L file cap.
/// Pure presentational — receives state + a closure, owns no shared mutation.
struct UpdaterAppRow: View {
    let app: FfiUpdatableApp
    let state: UpdaterView.UpdateRowState
    let onUpdate: () -> Void

    @State private var isHovered = false

    var body: some View {
        HStack(spacing: Theme.Spacing.md) {
            appIcon
            appInfo
            Spacer()
            sourceBadge
            updateAction
        }
        .padding(Theme.Spacing.md)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .fill(isHovered ? Theme.surfaceSecondary : Color.clear)
        )
        .onHover { isHovered = $0 }
        .contextMenu { contextMenuItems }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(app.name), \(app.updateSource), \(versionDescription)")
    }

    // MARK: - App Icon

    private var appIcon: some View {
        Group {
            let nsImage = NSWorkspace.shared.icon(for: .applicationBundle)
            Image(nsImage: nsImage)
                .resizable()
                .frame(width: 40, height: 40)
                .clipShape(RoundedRectangle(cornerRadius: 8))
        }
    }

    // MARK: - App Info

    private var appInfo: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(app.name)
                .font(Theme.Font.cardTitle)
                .lineLimit(1)
            versionComparison
        }
    }

    private var versionComparison: some View {
        HStack(spacing: 4) {
            if app.availability == .officialHandoffRequired {
                Text(officialHandoffLabel)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            if !app.currentVersion.isEmpty {
                Text(app.currentVersion)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            if app.availability == .updateAvailable && !app.currentVersion.isEmpty && !app.latestVersion.isEmpty {
                Image(systemName: "arrow.right")
                    .font(.system(size: 9))
                    .foregroundStyle(.tertiary)
            }
            if app.availability == .updateAvailable && !app.latestVersion.isEmpty {
                Text(app.latestVersion)
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(Theme.success)
            }
            if app.availability == .updateAvailable && app.currentVersion.isEmpty && app.latestVersion.isEmpty {
                Text(String(localized: "updater.detectionAvailable"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(.tertiary)
            }
        }
    }

    private var versionDescription: String {
        if app.availability == .officialHandoffRequired {
            return officialHandoffLabel
        }
        let current = app.currentVersion.isEmpty ? String(localized: "updater.version.unknown") : app.currentVersion
        let latest = app.latestVersion.isEmpty ? String(localized: "updater.version.available") : app.latestVersion
        return "\(current) → \(latest)"
    }

    // MARK: - Source Badge

    private var sourceBadge: some View {
        Text(shortSourceName)
            .font(.system(size: 10, weight: .medium))
            .foregroundStyle(sourceColor)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(Capsule().fill(sourceColor.opacity(0.1)))
    }

    private var shortSourceName: String {
        switch app.updateSource {
        case "Homebrew Cask": return "Brew"
        case "Mac App Store": return "MAS"
        case "Sparkle (In-App)": return "Sparkle"
        default: return app.updateSource
        }
    }

    private var isAppStoreHandoff: Bool {
        app.availability == .officialHandoffRequired && app.updateSource == "Mac App Store"
    }

    private var officialHandoffLabel: String {
        String(localized: isAppStoreHandoff
            ? "updater.officialHandoff.appStore"
            : "updater.officialHandoff.appManaged")
    }

    private var handoffActionLabel: String {
        String(localized: isAppStoreHandoff
            ? "updater.openAppStore"
            : "updater.useInAppUpdate")
    }

    private var sourceColor: Color {
        switch app.updateSource {
        case "Homebrew Cask": return Theme.applications
        case "Mac App Store": return Theme.info
        case "Sparkle (In-App)": return Theme.speed
        default: return Theme.textSecondary
        }
    }

    // MARK: - Update Action

    @ViewBuilder
    private var updateAction: some View {
        switch state {
        case .idle:
            Button(action: onUpdate) {
                Label(
                    app.availability == .officialHandoffRequired ? handoffActionLabel : String(localized: "updater.update"),
                    systemImage: app.availability == .officialHandoffRequired ? "arrow.up.forward.app.fill" : "arrow.down.circle.fill"
                )
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(.white)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .background(Capsule().fill(Theme.applications))
            }
            .buttonStyle(.plain)
            .accessibilityLabel(
                app.availability == .officialHandoffRequired
                    ? handoffActionLabel
                    : String(format: String(localized: "updater.updateApp"), app.name)
            )
        case .updating:
            HStack(spacing: 6) {
                ProgressView()
                    .controlSize(.small)
                Text(String(localized: "updater.updating"))
                    .font(.system(size: 11))
                    .foregroundStyle(Theme.textSecondary)
            }
            .frame(minWidth: 90)
        case .succeeded:
            Label(String(localized: "updater.updated"), systemImage: "checkmark.circle.fill")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(Theme.success)
        case .skipped(let reason):
            HStack(spacing: 4) {
                Image(systemName: "arrow.uturn.right.circle.fill")
                    .foregroundStyle(Theme.warning)
                Text(String(localized: "updater.skipped"))
                    .font(.system(size: 11))
                    .foregroundStyle(Theme.textSecondary)
            }
            .help(reason)
        case .failed(let error):
            HStack(spacing: 4) {
                Image(systemName: "xmark.circle.fill")
                    .foregroundStyle(Theme.danger)
                Text(String(localized: "updater.failed"))
                    .font(.system(size: 11))
                    .foregroundStyle(Theme.textSecondary)
            }
            .help(error)
        }
    }

    // MARK: - Context Menu

    @ViewBuilder
    private var contextMenuItems: some View {
        Button(String(localized: "common.copyBundleId")) {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(app.path, forType: .string)
        }
        Divider()
        Button(
            app.availability == .officialHandoffRequired
                ? handoffActionLabel
                : String(format: String(localized: "updater.updateApp"), app.name)
        ) {
            onUpdate()
        }
    }
}
