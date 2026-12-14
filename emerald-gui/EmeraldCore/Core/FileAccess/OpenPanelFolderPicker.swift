import AppKit

/// The only App Store production boundary allowed to construct `NSOpenPanel`.
/// A cancelled panel creates no grant; callers decide whether to persist a
/// selected URL and must balance any security-scoped access they acquire.
@MainActor
final class OpenPanelFolderPicker: FolderSelectionProviding {
    static let policy = FolderPickerPolicy(
        canChooseFiles: false,
        canChooseDirectories: true,
        allowsMultipleSelection: false,
        resolvesAliases: false,
        canCreateDirectories: false
    )

    private static var isPresenting = false

    private var initialDirectoryURLs: [URL]
    private let selectionHandler: (@MainActor @Sendable () async -> FolderSelectionOutcome)?
    private let prompt: String
    private let message: String
    private let showsHiddenFiles: Bool
#if DEBUG
    private var verificationFixture: (url: URL, device: UInt64, inode: UInt64)?

    convenience init(verificationFixtureURL: URL, device: UInt64, inode: UInt64) {
        self.init(initialDirectoryURL: verificationFixtureURL.deletingLastPathComponent())
        self.verificationFixture = (verificationFixtureURL, device, inode)
    }
#endif

    init(
        initialDirectoryURL: URL? = nil,
        prompt: String = String(localized: "folderAccess.choose"),
        message: String = String(localized: "folderAccess.panel.message"),
        showsHiddenFiles: Bool = false,
        selectionHandler: (@MainActor @Sendable () async -> FolderSelectionOutcome)? = nil
    ) {
        self.initialDirectoryURLs = initialDirectoryURL.map { [$0] } ?? []
        self.prompt = prompt
        self.message = message
        self.showsHiddenFiles = showsHiddenFiles
        self.selectionHandler = selectionHandler
    }

    func selectFolder() async -> FolderSelectionOutcome {
        await selectFolder(startingAt: nil, message: nil)
    }

    /// A picker built with its own start folders (UI verification) keeps them.
    func selectFolder(startingAt directory: URL?, message suggestedMessage: String?) async -> FolderSelectionOutcome {
        await selectFolder(startingAt: directory, message: suggestedMessage, showingHiddenFiles: showsHiddenFiles)
    }

    func selectFolder(startingAt directory: URL?, message suggestedMessage: String?,
                      showingHiddenFiles: Bool) async -> FolderSelectionOutcome {
        guard !Self.isPresenting else { return .cancelled }
        Self.isPresenting = true
        defer { Self.isPresenting = false }

        if let selectionHandler {
            return await selectionHandler()
        }
#if DEBUG
        // A test process never shows the user's real folders unless it is a real-picker test.
        if TestProcessIsolation.blocksRealFolderPanel {
            if ProcessInfo.processInfo.arguments.contains("-uiTestStandInFolderPanel") { await Self.showStandInPanel() }
            return .cancelled
        }
        let panelState = TestProcessIsolation.keepsWindowStateOutOfPreferences ? TestProcessIsolation.panelStateSnapshot() : nil
        defer {
            if let panelState {
                // AppKit may record the panel once more as it goes away.
                TestProcessIsolation.restorePanelState(panelState)
                DispatchQueue.main.asyncAfter(deadline: .now() + 1) { TestProcessIsolation.restorePanelState(panelState) }
            }
        }
        let verifier: FixtureSelectionVerifier?
        if let verificationFixture {
            guard let validVerifier = FixtureSelectionVerifier(
                expectedURL: verificationFixture.url,
                device: verificationFixture.device,
                inode: verificationFixture.inode
            ) else {
                return .cancelled
            }
            verifier = validVerifier
        } else {
            verifier = nil
        }
#endif
        let panel = NSOpenPanel()
        panel.canChooseFiles = Self.policy.canChooseFiles
        panel.canChooseDirectories = Self.policy.canChooseDirectories
        panel.allowsMultipleSelection = Self.policy.allowsMultipleSelection
        panel.resolvesAliases = Self.policy.resolvesAliases
        panel.canCreateDirectories = Self.policy.canCreateDirectories
        panel.treatsFilePackagesAsDirectories = false
        panel.showsHiddenFiles = showingHiddenFiles
        panel.prompt = prompt
        panel.message = suggestedMessage ?? message
        panel.directoryURL = initialDirectoryURLs.isEmpty ? directory : nextInitialDirectoryURL()
#if DEBUG
        if let verifier {
            panel.delegate = verifier
            panel.message = "Select the fixture folder once. Wait for identity verification before choosing."
        }
#endif

        let response = await withCheckedContinuation { continuation in
            panel.begin { result in continuation.resume(returning: result) }
        }
#if DEBUG
        withExtendedLifetime(verifier) {}
#endif
        guard response == .OK, let url = panel.url else { return .cancelled }
#if DEBUG
        if let verifier, !verifier.approvedSelection(url) { return .cancelled }
#endif
        return .selected(url)
    }

#if DEBUG
    /// `-uiTestStandInFolderPanel`: an empty window where the open panel would be, so a UI test can
    /// check that only one picker runs at a time without showing the user's folders. Closing it is Cancel.
    private static func showStandInPanel() async {
        // A window, not an NSPanel, so assistive apps see a window as they do the open panel.
        let panel = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 420, height: 160),
                             styleMask: [.titled, .closable], backing: .buffered, defer: false)
        panel.title = "Folder picker stand-in"
        panel.setAccessibilityIdentifier("open-panel")
        panel.isReleasedWhenClosed = false
        panel.center()
        let delegate = StandInPanelDelegate()
        panel.delegate = delegate
        await withCheckedContinuation { continuation in
            delegate.onClose = { continuation.resume() }
            panel.makeKeyAndOrderFront(nil)
        }
        withExtendedLifetime(delegate) {}
    }
#endif

    private func nextInitialDirectoryURL() -> URL? {
        guard let first = initialDirectoryURLs.first else { return nil }
        if initialDirectoryURLs.count > 1 {
            initialDirectoryURLs.removeFirst()
        }
        return first
    }
}

#if DEBUG
@MainActor
private final class StandInPanelDelegate: NSObject, NSWindowDelegate {
    var onClose: (() -> Void)?

    func windowWillClose(_ notification: Notification) {
        onClose?()
        onClose = nil
    }
}

/// Verification-only guard. The parent is merely the panel's starting place;
/// only the exact, unchanged fixture directory may be returned as a grant.
@MainActor
final class FixtureSelectionVerifier: NSObject, NSOpenSavePanelDelegate {
    let expectedURL: URL
    private let expectedIdentity: (device: UInt64, inode: UInt64)
    private(set) var selectedExactFixture = false
    private var validatedExactFixture = false

    init?(expectedURL: URL, device: UInt64, inode: UInt64) {
        let standardized = expectedURL.standardizedFileURL
        let isU4Fixture = standardized.deletingLastPathComponent().lastPathComponent == "u4-native-fixture"
            && ["Library", "Content"].contains(standardized.lastPathComponent)
        guard standardized.isFileURL,
              isU4Fixture || ["u3-related-native-fixture", "u3-slice4-mutation-fixture"].contains(standardized.lastPathComponent) else { return nil }
        self.expectedURL = URL(fileURLWithPath: standardized.path, isDirectory: true)
        self.expectedIdentity = (device, inode)
    }

    private func matchesSelectedURL(_ url: URL) -> Bool {
        url.isFileURL && url.standardizedFileURL.path == expectedURL.path
    }

    func matches(_ url: URL) -> Bool {
        let standardized = url.standardizedFileURL
        guard matchesSelectedURL(url),
              standardized.resolvingSymlinksInPath().path == expectedURL.path,
              let identity = Self.directoryIdentity(standardized) else { return false }
        return identity == expectedIdentity
    }

    func observeSelection(_ urls: [URL]) {
        selectedExactFixture = urls.count == 1 && matchesSelectedURL(urls[0])
        validatedExactFixture = false
    }

    func panelSelectionDidChange(_ sender: Any?) {
        guard let panel = sender as? NSOpenPanel else { return }
        observeSelection(panel.urls)
        panel.message = selectedExactFixture
            ? "Fixture URL selected. Wait for identity verification before choosing."
            : "Select the exact fixture folder; no other folder will be accepted."
    }

    func panel(_ sender: Any, validate url: URL) throws {
        let readableIdentity = Self.directoryIdentity(url.standardizedFileURL)
        guard selectedExactFixture, matchesSelectedURL(url),
              readableIdentity.map({ $0 == expectedIdentity }) ?? true else {
            throw NSError(domain: "EmeraldFixtureVerification", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "Only the exact fixture folder can be selected."
            ])
        }
        validatedExactFixture = true
    }

    func approvedSelection(_ url: URL) -> Bool {
        validatedExactFixture && matches(url)
    }

    private static func directoryIdentity(_ url: URL) -> (device: UInt64, inode: UInt64)? {
        var info = stat()
        guard url.isFileURL, lstat(url.path, &info) == 0,
              info.st_mode & S_IFMT == S_IFDIR else { return nil }
        return (UInt64(info.st_dev), UInt64(info.st_ino))
    }
}
#endif

/// The Exclusions picker: any files or folders, never kept as a grant. Lives here so every
/// `NSOpenPanel` stays inside this one boundary.
@MainActor
enum ExclusionItemPicker {
    static func choose(prompt: String, message: String, completion: @escaping @MainActor ([URL]) -> Void) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = true
        panel.canCreateDirectories = false
        panel.prompt = prompt
        panel.message = message
        panel.begin { response in
            guard response == .OK else { return }
            completion(panel.urls)
        }
    }
}
