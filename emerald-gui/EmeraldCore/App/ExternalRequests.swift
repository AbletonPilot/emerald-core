import AppIntents
import AppKit

/// Shortcuts, Spotlight, Siri and Finder's Services menu, adapted from Purge 7ef6695 (MIT,
/// `Intents/`). Each opens a tool, at most starting its read-only scan: nothing is selected or
/// moved from outside the window, and every cleanup still goes through Review and its confirmation.
/// Purge's Clean Safe Junk, which trashes without asking, is deliberately not adapted.
@MainActor
enum ExternalRequests {
    /// Set by `AppDelegate` when it creates the app's state.
    static weak var appState: AppState?

    static func open(_ tool: SidebarSection, applicationsSearch: String? = nil, in state: AppState? = appState) {
        guard let state else { return }
        state.applicationsSearch = applicationsSearch
        state.open(tool)
    }

    /// System Junk, starting its scan at once. The scan only reads; nothing is selected or moved.
    static func scanJunk(in state: AppState? = appState) {
        state?.openAndScan(.systemJunk)
    }

    /// Applications, filtered to the app Finder handed over (its bundle ID, else its name).
    static func reviewApp(urls: [URL], in state: AppState? = appState) {
        let app = urls.first { $0.isFileURL && $0.pathExtension == "app" }
        let search = app.map { Bundle(url: $0)?.bundleIdentifier ?? $0.deletingPathExtension().lastPathComponent }
        open(.uninstaller, applicationsSearch: search, in: state)
    }
}

struct ScanForJunkIntent: AppIntent {
    static let title: LocalizedStringResource = "intent.scanForJunk.title"
    static let description = IntentDescription("intent.scanForJunk.description")
    static let openAppWhenRun = true

    @MainActor
    func perform() async throws -> some IntentResult {
        ExternalRequests.scanJunk()
        return .result()
    }
}

struct ReviewAppIntent: AppIntent {
    static let title: LocalizedStringResource = "intent.reviewApp.title"
    static let description = IntentDescription("intent.reviewApp.description")
    static let openAppWhenRun = true

    @Parameter(title: "intent.reviewApp.app")
    var appName: String

    @MainActor
    func perform() async throws -> some IntentResult {
        ExternalRequests.open(.uninstaller, applicationsSearch: appName)
        return .result()
    }
}

struct EmeraldAppShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: ScanForJunkIntent(),
            phrases: [
                "Scan for junk with \(.applicationName)",
                "Free up space with \(.applicationName)",
                "Check my storage with \(.applicationName)",
            ],
            shortTitle: "intent.scanForJunk.title",
            systemImageName: "magnifyingglass"
        )
        AppShortcut(
            intent: ReviewAppIntent(),
            phrases: [
                "Review an app with \(.applicationName)",
                "Uninstall an app with \(.applicationName)",
            ],
            shortTitle: "intent.reviewApp.title",
            systemImageName: "app.badge"
        )
    }
}

/// `NSApp.servicesProvider`; the selector is `NSMessage` in AppInfo.plist.
final class FinderServiceProvider: NSObject {
    @MainActor @objc func reviewAppInEmeraldCore(
        _ pboard: NSPasteboard,
        userData: String,
        error: AutoreleasingUnsafeMutablePointer<NSString>
    ) {
        let urls = pboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        ExternalRequests.reviewApp(urls: urls)
        NSApp.activate(ignoringOtherApps: true)
    }
}
