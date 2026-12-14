import AppKit
import SwiftUI

/// Where the project lives: the About window, the app menu and Settings link here.
enum ProjectLinks {
    static let repository = URL(string: "https://github.com/AbletonPilot/emerald-core")!
    static let releases = repository.appendingPathComponent("releases")
    static let license = repository.appendingPathComponent("blob/main/LICENSE")
}

/// "Check for Updates": asks GitHub for the latest release, only when the person clicks it (app
/// menu, About window, Settings › About). No background check. The request carries the app's
/// name and version and nothing about the person or the Mac.
enum UpdateChecker {
    enum Outcome: Equatable {
        case upToDate(String)
        case available(String)
        case failed
    }

    static let latestRelease = URL(string: "https://api.github.com/repos/AbletonPilot/emerald-core/releases/latest")!

    static var currentVersion: String {
        Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0"
    }

    /// Numeric parts of "v1.2.3" or "1.2.3-beta"; nil when there are none.
    private static func parts(_ version: String) -> [Int]? {
        let trimmed = version.hasPrefix("v") ? String(version.dropFirst()) : version
        let numbers = trimmed.split(separator: ".").map { $0.prefix { $0.isNumber } }
        guard let first = numbers.first, !first.isEmpty else { return nil }
        return numbers.map { Int($0) ?? 0 }
    }

    static func isNewer(_ candidate: String, than current: String) -> Bool {
        guard let new = parts(candidate), let old = parts(current) else { return false }
        for index in 0..<max(new.count, old.count) {
            let a = index < new.count ? new[index] : 0
            let b = index < old.count ? old[index] : 0
            if a != b { return a > b }
        }
        return false
    }

    static func request(currentVersion: String) -> URLRequest {
        var request = URLRequest(url: latestRelease, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
        request.httpMethod = "GET"
        request.httpShouldHandleCookies = false
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        request.setValue("EmeraldCore/\(currentVersion)", forHTTPHeaderField: "User-Agent")
        return request
    }

    static func check(currentVersion: String = UpdateChecker.currentVersion,
                      session: URLSession = .shared) async -> Outcome {
        guard let (data, response) = try? await session.data(for: request(currentVersion: currentVersion)),
              (response as? HTTPURLResponse)?.statusCode == 200,
              let release = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let tag = release["tag_name"] as? String,
              parts(tag) != nil else { return .failed }
        let latest = tag.hasPrefix("v") ? String(tag.dropFirst()) : tag
        return isNewer(latest, than: currentVersion) ? .available(latest) : .upToDate(currentVersion)
    }

    /// Asks, then says what it found; "Open Releases Page" opens the project's releases.
    @MainActor
    static func checkAndTell() {
        Task { @MainActor in
            let outcome = await check()
            let alert = NSAlert()
            switch outcome {
            case .available(let version):
                alert.messageText = String(format: String(localized: "update.available.title"), version)
                alert.informativeText = String(format: String(localized: "update.available.message"), currentVersion)
                alert.addButton(withTitle: String(localized: "update.openReleases"))
                alert.addButton(withTitle: String(localized: "update.later"))
            case .upToDate(let version):
                alert.messageText = String(localized: "update.upToDate.title")
                alert.informativeText = String(format: String(localized: "update.upToDate.message"), version)
                alert.addButton(withTitle: String(localized: "common.ok"))
            case .failed:
                alert.alertStyle = .warning
                alert.messageText = String(localized: "update.failed.title")
                alert.informativeText = String(localized: "update.failed.message")
                alert.addButton(withTitle: String(localized: "update.openReleases"))
                alert.addButton(withTitle: String(localized: "update.later"))
            }
            let answer = alert.runModal()
            if answer == .alertFirstButtonReturn, outcome != .upToDate(currentVersion) {
                NSWorkspace.shared.open(ProjectLinks.releases)
            }
        }
    }
}

/// Custom About panel — crystal branding over the emerald wash instead
/// of the plain AppKit about box. Opened from the app menu
/// ("About Emerald Core") via ``AppDelegate/showAboutPanel()``.
struct AboutView: View {
    /// "Version 0.1.0 (Beta)", shared with Settings › About.
    static let versionLabel: String = {
        let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0"
        return String(format: String(localized: "about.version"), version)
    }()

    var body: some View {
        VStack(spacing: Theme.Spacing.md) {
            CrystalIcon()
                .frame(width: 96, height: 96)
                .padding(.top, Theme.Spacing.xl)

            Text("Emerald Core")
                .font(.system(size: 24, weight: .bold, design: .rounded))

            Text(Self.versionLabel)
                .font(.subheadline)
                .foregroundStyle(Theme.textSecondary)
                .accessibilityIdentifier("about.version")

            Text(String(localized: "about.tagline"))
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
                .padding(.horizontal, Theme.Spacing.xl)

            Divider()
                .padding(.horizontal, Theme.Spacing.xxl)

            Grid(alignment: .leading, horizontalSpacing: Theme.Spacing.lg, verticalSpacing: 4) {
                GridRow {
                    Text(String(localized: "settings.about.engine"))
                        .foregroundStyle(Theme.textSecondary)
                    Text("Rust (UniFFI)")
                }
                GridRow {
                    Text("macOS")
                        .foregroundStyle(Theme.textSecondary)
                    Text(ProcessInfo.processInfo.operatingSystemVersionString)
                }
            }
            .font(Theme.Font.caption)

            VStack(spacing: 4) {
                Link(destination: ProjectLinks.repository) { Text(verbatim: "GitHub") }
                Link(String(localized: "about.license"), destination: ProjectLinks.license)
                Button(String(localized: "about.notices")) { Self.openNotices() }
                    .buttonStyle(.link)
                Button(String(localized: "menu.checkForUpdates")) { UpdateChecker.checkAndTell() }
                    .buttonStyle(.link)
                    .accessibilityIdentifier("about.checkForUpdates")
            }
            .font(Theme.Font.caption)

            Spacer(minLength: Theme.Spacing.sm)

            Text(String(localized: "about.copyright"))
                .font(.caption2)
                .foregroundStyle(.tertiary)
                .padding(.bottom, Theme.Spacing.lg)
        }
        .frame(width: 340, height: 500)
        .emeraldBackdrop()
    }

    /// The bundled third-party notices (Purge, Gitleaks rules, Rust crates), opened in the text viewer.
    private static func openNotices() {
        guard let notices = Bundle.main.url(forResource: "ThirdPartyNotices", withExtension: "txt") else { return }
        NSWorkspace.shared.open(notices)
    }
}

#Preview {
    AboutView()
}
