import SwiftUI
import EmeraldRustFFI

/// Global application state shared across all views.
///
/// Uses `@Observable` macro for automatic SwiftUI state propagation.
/// Holds permission status, cached results, and navigation state.
///
/// Isolated to `@MainActor` to prevent data races — all property
/// mutations occur on the main thread, which is required for SwiftUI
/// observation consistency. (Audit #5 — HIGH fix)
@MainActor
@Observable
final class AppState {

    let distributionCapabilities: DistributionCapabilities

    // MARK: - User-selected folder access

    private let folderAccessStore: any PersistentFileAccessStore
    private let folderPicker: any FolderSelectionProviding
    private let selectionResourceAccess: any SecurityScopedResourceAccessing
    private let homePrivacyCheck: @Sendable (URL) -> [ProtectedHomeFolder]

    private(set) var folderAccessGrants: [FolderAccessGrant]
    private(set) var folderAccessReplacementRevision: UInt64 = 0
    private(set) var folderAccessState: AccessState
    private(set) var isFolderPickerPresented = false

    // MARK: - Appearance

    /// User-selected appearance mode (persisted via @AppStorage in SettingsView)
    var appearanceMode: AppearanceMode = {
        if let raw = TestProcessIsolation.appStorage.string(forKey: "appearanceMode"),
           let mode = AppearanceMode(rawValue: raw) {
            return mode
        }
        return .system
    }()

    // MARK: - Cached Results

    // MARK: - Overview

    /// Startup volume capacity, shared by the Overview and the sidebar meter.
    @ObservationIgnored let disk = DiskSummary()

    /// The latest finding of each Overview category in this session.
    private(set) var overviewFindings: [OverviewCategory: OverviewFinding] = [:]

    /// What Emerald moved to the Trash in the last 30 days, from its own cleanup records. It is
    /// not the Trash's size: an App Store app cannot read the Trash, and it may have been emptied.
    private(set) var trashMovedBytes: UInt64 = 0
    /// Bumped when a cleanup shows its result, so the sidebar reads the records again.
    private(set) var cleanupRevision = 0

    func noteCleanupFinished() { cleanupRevision &+= 1 }

    func refreshTrashMoved(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) async {
        guard let events = try? await engine.scanActivityLog(days: 30) else { return }
        trashMovedBytes = Self.trashMovedBytes(in: events)
    }

    nonisolated static func trashMovedBytes(in events: [FfiActivityEvent]) -> UInt64 {
        events.reduce(0) { $0 &+ $1.bytesReadyToReclaim }
    }

    /// The Cleanup History sheet while it is open, from any screen or the menu.
    var cleanupHistory: CleanupHistoryViewModel?

    func showCleanupHistory() {
        cleanupHistory = CleanupHistoryViewModel(grantCovering: { [weak self] in self?.grantCovering($0) })
    }

    /// The granted saved folder with the deepest location that holds `path`; restore needs one.
    func grantCovering(_ path: String) -> String? {
        folderAccessGrants
            .filter { $0.state == .granted }
            .compactMap { grant in (try? folderAccessDisplay(for: grant.id)).map { (grant.id, $0.canonicalPath) } }
            .filter { path.hasPrefix($0.1.hasSuffix("/") ? $0.1 : $0.1 + "/") }
            .max { $0.1.count < $1.1.count }?.0
    }

    /// What a category found in an earlier launch, until it is scanned again in this one.
    /// A count and a size only: nothing here can select, review or remove a file.
    private(set) var previousOverview: [OverviewCategory: OverviewSummary]
    @ObservationIgnored private let overviewStore: OverviewSummaryStore
    /// Set once the main window closes or the app quits. Screens tearing down then reset
    /// their results, and that must not erase what this launch found.
    @ObservationIgnored private(set) var isEndingSession = false

    /// Records what a tool found, or clears it when the tool no longer shows a result.
    /// Item paths are joined to their folder's path only to count overlaps between
    /// tools; they are display facts and never reach a file operation.
    func updateOverview(_ category: OverviewCategory, with report: OverviewReport?) {
        if report == nil, isEndingSession { return }
        #if DEBUG
        OverviewFixture.lastReportUptime = ProcessInfo.processInfo.systemUptime
        #endif
        // Whatever happens now replaces the earlier launch's figure.
        previousOverview[category] = nil
        defer {
            overviewStore.save(previousOverview.merging(overviewFindings.mapValues(\.summary)) { _, current in current })
        }
        guard let report else {
            overviewFindings[category] = nil
            return
        }
        var roots: [String: String] = [:]
        func root(_ grantID: String) -> String {
            if let known = roots[grantID] { return known }
            let path = (try? folderAccessDisplay(for: grantID).canonicalPath) ?? "/emerald-grant/\(grantID)"
            roots[grantID] = path
            return path
        }
        let items = report.items.map { item in
            OverviewSizedItem(
                path: item.grantID.map { root($0) + "/" + item.path } ?? item.path,
                bytes: Int64(clamping: item.bytes)
            )
        }
        let folderName = report.items.lazy.compactMap(\.grantID).first.flatMap { id in
            (try? folderAccessDisplay(for: id).displayPath)
                ?? folderAccessGrants.first { $0.id == id }?.displayName
        } ?? ""
        overviewFindings[category] = OverviewFinding(
            items: items,
            count: report.items.count,
            isPartial: report.isPartial,
            folderName: folderName,
            completedAt: Date(),
            grantID: report.items.lazy.compactMap(\.grantID).first,
            safeBytes: report.safeBytes
        )
    }

    #if DEBUG
    /// `-uiTestOverviewFixture`: figures as an earlier launch would have left them.
    func seedPreviousOverview(_ summaries: [OverviewCategory: OverviewSummary]) {
        previousOverview.merge(summaries) { _, new in new }
    }
    #endif

    /// The AI Workspace screen has been opened in this launch (it stays alive afterwards), so
    /// Scan All hands it the scan instead of reading the folders without a screen.
    @ObservationIgnored var aiWorkspaceScreenOpened = false

    /// Cached system info for quick display
    var cachedSystemInfo: FfiSystemInfo?

    /// Total junk size from last scan
    var lastJunkSize: UInt64 = 0

    // MARK: - Navigation

    let productBuildMode: ProductBuildMode

    /// User-goal row selected in the persistent product sidebar.
    private(set) var selectedProductArea: ProductArea

    /// Internal tool selected within the current product workspace.
    private(set) var selectedSection: SidebarSection

    /// Remembers one valid tool per workspace without persisting stale or
    /// unavailable routes across builds.
    private var selectedToolsByArea: [ProductArea: SidebarSection]

    /// Release builds remain explicitly unavailable until at least one complete
    /// App Store workflow has passed its scope-specific evidence gate.
    var hasVisibleProductWorkspace: Bool {
        !ProductArea.visibleAreas(
            in: distributionCapabilities,
            mode: productBuildMode
        ).isEmpty
    }

    // MARK: - Transient UI Feedback

    /// Active transient feedback toast (info / success / error). Set to a
    /// non-nil ``FeedbackToast/State`` value to surface a one-shot message;
    /// the modifier wired at the application root auto-dismisses after the
    /// value's `dismissAfter`. Replacing the value swaps toasts.
    var feedback: FeedbackToast.State?

    // MARK: - Initialization

    init(
        distributionCapabilities: DistributionCapabilities = .appStore,
        productBuildMode: ProductBuildMode = .current,
        folderAccessStore: any PersistentFileAccessStore = SecurityScopedBookmarkStore(),
        folderPicker: any FolderSelectionProviding = OpenPanelFolderPicker(),
        selectionResourceAccess: any SecurityScopedResourceAccessing = FoundationSecurityScopedResourceAccess(),
        overviewStore: OverviewSummaryStore = OverviewSummaryStore(),
        homePrivacyCheck: @escaping @Sendable (URL) -> [ProtectedHomeFolder] = { HomePrivacyCheck.blockedFolders(in: $0) }
    ) {
        self.overviewStore = overviewStore
        self.previousOverview = overviewStore.load()
        self.distributionCapabilities = distributionCapabilities
        self.productBuildMode = productBuildMode
        let initialArea = ProductArea.visibleAreas(
            in: distributionCapabilities,
            mode: productBuildMode
        ).first ?? .cleanup
        let initialTool = initialArea.defaultTool(
            in: distributionCapabilities,
            mode: productBuildMode
        ) ?? .systemJunk
        self.selectedProductArea = initialArea
        self.selectedSection = initialTool
        self.selectedToolsByArea = [initialArea: initialTool]
        self.folderAccessStore = folderAccessStore
        self.folderPicker = folderPicker
        self.selectionResourceAccess = selectionResourceAccess
        self.homePrivacyCheck = homePrivacyCheck
        do {
            let grants = try folderAccessStore.listGrants()
            self.folderAccessGrants = grants
            self.folderAccessState = Self.combinedAccessState(grants)
        } catch {
            self.folderAccessGrants = []
            self.folderAccessState = .unavailable
        }

        let center = NotificationCenter.default
        center.addObserver(forName: NSWindow.willCloseNotification, object: nil, queue: .main) { [weak self] note in
            // Only the main window ends the session; Settings, sheets and open panels do not.
            guard (note.object as? NSWindow)?.identifier?.rawValue == "main" else { return }
            MainActor.assumeIsolated { self?.isEndingSession = true }
        }
        center.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.isEndingSession = true }
        }
    }

    func selectProductArea(_ area: ProductArea) {
        let visibleAreas = ProductArea.visibleAreas(
            in: distributionCapabilities,
            mode: productBuildMode
        )
        guard visibleAreas.contains(area) else { return }

        let visibleTools = area.visibleTools(
            in: distributionCapabilities,
            mode: productBuildMode
        )
        let selectedTool = selectedToolsByArea[area].flatMap { remembered in
            visibleTools.contains(remembered) ? remembered : nil
        } ?? visibleTools.first
        guard let selectedTool else { return }

        selectedProductArea = area
        selectedSection = selectedTool
        selectedToolsByArea[area] = selectedTool
    }

    /// The tool an area shows: the current one for the selected area, else the one it remembers.
    func selectedTool(in area: ProductArea) -> SidebarSection? {
        area == selectedProductArea
            ? selectedSection
            : selectedToolsByArea[area] ?? area.defaultTool(in: distributionCapabilities, mode: productBuildMode)
    }

    func selectTool(_ tool: SidebarSection) {
        let visibleTools = selectedProductArea.visibleTools(
            in: distributionCapabilities,
            mode: productBuildMode
        )
        guard visibleTools.contains(tool) else { return }

        selectedSection = tool
        selectedToolsByArea[selectedProductArea] = tool
    }

    /// Opens a tool from anywhere, such as an Overview row.
    func open(_ tool: SidebarSection) {
        // Checked first: a tool this build hides must not move the window to its area either.
        guard tool.isVisible(in: distributionCapabilities, mode: productBuildMode),
              let area = ProductArea.containing(tool) else { return }
        selectProductArea(area)
        selectTool(tool)
    }

    /// One-shot hand-off from Large Files: the folder and minimum size the
    /// Duplicates scan starts with. Duplicates consumes and clears it.
    struct DuplicatesHandoff: Equatable {
        let grantID: String
        let minSizeMB: Double
    }

    var duplicatesHandoff: DuplicatesHandoff?

    /// One-shot request to scan a tool again as soon as it shows: from Siri (System Junk), the
    /// Overview's largest category, or AI Workspace (Dev Junk). Only the scan is asked for; findings,
    /// selection and confirmation stay with the tool, which consumes and clears it.
    struct ScanHandoff: Equatable {
        let tool: SidebarSection
        let grantID: String?
        /// Tells two requests for the same tool apart, so a second one is seen by a screen still mounted.
        let id = UUID()
    }

    var scanHandoff: ScanHandoff?

    /// One-shot request from the menu bar: the Overview starts Quick Clean as it shows.
    var quickCleanRequest: UUID?

    /// Opens `tool` and has it scan at once, in `grantID` when given. Without access the tool
    /// shows its usual request instead; nothing is selected either way.
    func openAndScan(_ tool: SidebarSection, grantID: String? = nil) {
        scanHandoff = ScanHandoff(tool: tool, grantID: grantID)
        open(tool)
    }

    /// One-shot filter for Applications from Shortcuts or Finder's Services menu.
    /// Applications consumes and clears it.
    var applicationsSearch: String?

    func openDuplicates(grantID: String, minSizeMB: Double) {
        // The nearest stop not above Large Files' size, so no file it listed is skipped.
        duplicatesHandoff = DuplicatesHandoff(
            grantID: grantID,
            minSizeMB: DuplicatesViewModel.minimumSizeStops.last { $0 <= minSizeMB } ?? 0
        )
        selectTool(.duplicates)
    }

    func refreshFolderAccess() {
        do {
            let grants = try folderAccessStore.listGrants()
            folderAccessGrants = grants
            folderAccessState = Self.combinedAccessState(grants)
        } catch {
            folderAccessGrants = []
            folderAccessState = .unavailable
        }
    }

    /// The first granted saved folder that `policy` accepts as the user's Library,
    /// judged by its resolved location rather than its folder name.
    func libraryGrant(accepting policy: LibrarySelectionPolicy) -> FolderAccessGrant? {
        (folderAccessGrants + [homeLocation("Library")].compactMap { $0 }).first { grant in
            guard grant.state == .granted, let display = try? folderAccessDisplay(for: grant.id) else {
                return false
            }
            return policy.accepts(display)
        }
    }

    /// The saved grant for the user's home folder itself: one grant every tool starts from.
    /// Kept per grant list, since views ask on every update and each check resolves bookmarks.
    func homeGrant() -> FolderAccessGrant? {
        if let cache = homeGrantCache, cache.grants == folderAccessGrants { return cache.home }
        let home = FileManager.userHomeDirectory.resolvingSymlinksInPath().standardizedFileURL.path
        let grant = folderAccessGrants.first { grant in
            grant.state == .granted && (try? folderAccessDisplay(for: grant.id))?.canonicalPath == home
        }
        homeGrantCache = (folderAccessGrants, grant)
        return grant
    }

    @ObservationIgnored private var homeGrantCache: (grants: [FolderAccessGrant], home: FolderAccessGrant?)?

    /// Folders the user picked inside the home folder this session: no bookmark, so menus keep them here.
    private(set) var pickedHomeLocations: [FolderAccessGrant] = []

    /// Where a tool starts when nothing was picked in it: the home folder for the tools that look
    /// through all of it, Pictures for Similar Images. Nil without a home grant.
    func defaultFolder(for tool: SidebarSection) -> FolderAccessGrant? {
        switch tool {
        case .largeOldFiles, .duplicates, .spaceLens, .malwareRemoval: homeGrant()
        case .similarImages: homeLocation("Pictures")
        case .brokenPreferences: homeLocation("Library/Preferences")
        default: nil
        }
    }

    /// What a tool's folder menu offers: its default first, folders picked inside home, the current
    /// selection when it is such a folder, then every other granted saved folder.
    func folderChoices(for tool: SidebarSection, selected: String? = nil) -> [FolderAccessGrant] {
        var current: [FolderAccessGrant] = []
        if let selected, selected.contains("/"), isGranted(selected), let display = try? folderAccessDisplay(for: selected) {
            current = [FolderAccessGrant(id: selected, displayName: display.displayName, state: .granted)]
        }
        var seen = Set<String>()
        return ([defaultFolder(for: tool)].compactMap { $0 } + current + pickedHomeLocations.filter { isGranted($0.id) }
                + folderAccessGrants.filter { $0.state == .granted })
            .filter { seen.insert($0.id).inserted }
    }

    /// A folder inside the saved home folder, opened through the home grant: no bookmark of its own.
    func homeLocation(_ relativePath: String) -> FolderAccessGrant? {
        homeGrant().map {
            FolderAccessGrant(id: FolderAccessGrant.locationID(grantID: $0.id, inside: relativePath),
                              displayName: (relativePath as NSString).lastPathComponent, state: .granted)
        }
    }

    /// Whether a saved folder, or the saved folder a location is inside, is granted.
    func isGranted(_ id: String) -> Bool {
        folderAccessGrants.grant(for: id)?.state == .granted
    }

    /// Menu and list label for a saved folder: its name and where it is from the home folder
    /// ("Library — ~/Library", never an internal id). The same folder saved more than once gets
    /// a plain number after the first copy.
    func folderAccessLabel(for grant: FolderAccessGrant) -> String {
        guard let display = try? folderAccessDisplay(for: grant.id) else { return grant.displayName }
        let label = "\(grant.displayName) — \(display.displayPath)"
        let copies = folderAccessGrants.filter {
            (try? folderAccessDisplay(for: $0.id))?.canonicalPath == display.canonicalPath
        }
        guard let position = copies.firstIndex(where: { $0.id == grant.id }), position > 0 else { return label }
        return "\(label) (\(position + 1))"
    }

    /// Purge's Large Files folders (purge-app `LargeFileScanPolicy.swift:6-14`), where
    /// Duplicates starts. Purge never looks in a Library folder at all.
    static let personalFolderNames = ["Documents", "Desktop", "Downloads", "Movies", "Music", "Pictures"]

    /// The first saved folder that is one of the personal folders or inside one.
    func personalFolderGrant() -> FolderAccessGrant? {
        let home = FileManager.userHomeDirectory.resolvingSymlinksInPath().standardizedFileURL.path
        let roots = Self.personalFolderNames.map { home + "/" + $0 }
        return folderAccessGrants.first { grant in
            guard grant.state == .granted, let path = (try? folderAccessDisplay(for: grant.id))?.canonicalPath else {
                return false
            }
            return roots.contains { path == $0 || path.hasPrefix($0 + "/") }
        }
    }

    /// A saved folder that is a Library folder or inside one (`~/Library`, `/Library`).
    func isInLibrary(_ grant: FolderAccessGrant) -> Bool {
        guard let path = (try? folderAccessDisplay(for: grant.id))?.canonicalPath else { return false }
        return path.hasSuffix("/Library") || path.contains("/Library/")
    }

    /// The saved folder that is the user's Downloads folder itself, if any: Downloads Cleanup's
    /// only default. A parent folder is not used, since the scan would then cover all of it.
    func downloadsGrant() -> FolderAccessGrant? {
        let downloads = Self.homeDownloadsURL.resolvingSymlinksInPath().standardizedFileURL.path
        return folderAccessGrants.first { grant in
            grant.state == .granted && (try? folderAccessDisplay(for: grant.id))?.canonicalPath == downloads
        } ?? homeLocation("Downloads")
    }

    /// Resolves a persisted bookmark into user-facing location metadata.
    /// The returned strings are display facts only and never grant authority.
    func folderAccessDisplay(for locationID: String) throws -> FolderAccessDisplay {
        guard let (grantID, inside) = FolderAccessGrant.splitLocationID(locationID) else {
            throw FileAccessError.unavailable
        }
        guard let grant = folderAccessGrants.first(where: { $0.id == grantID }) else {
            throw FileAccessError.grantNotFound
        }

        switch grant.state {
        case .granted:
            break
        case .staleBookmark:
            throw FileAccessError.staleBookmark
        case .denied:
            throw FileAccessError.denied
        case .notRequested, .unavailable:
            throw FileAccessError.unavailable
        }

        do {
            let resolved = try folderAccessStore.resolveBookmark(for: grantID)
            let canonicalURL = (inside.map { resolved.url.appendingPathComponent($0, isDirectory: true) } ?? resolved.url)
                .resolvingSymlinksInPath()
                .standardizedFileURL
            let homePath = FileManager.userHomeDirectory
                .resolvingSymlinksInPath()
                .standardizedFileURL
                .path
            let canonicalPath = canonicalURL.path
            let displayPath: String
            if canonicalPath == homePath {
                displayPath = "~"
            } else if canonicalPath.hasPrefix(homePath + "/") {
                displayPath = "~" + canonicalPath.dropFirst(homePath.count)
            } else {
                displayPath = canonicalPath
            }

            return FolderAccessDisplay(
                grantID: locationID,
                displayName: inside.map { ($0 as NSString).lastPathComponent } ?? resolved.grant.displayName,
                displayPath: displayPath,
                canonicalPath: canonicalPath,
                state: .granted
            )
        } catch let error as FileAccessError {
            throw error
        } catch {
            throw FileAccessError.unavailable
        }
    }

    /// Opens the sole folder picker, explicitly starts its security scope, and
    /// balances that scope after bookmark persistence succeeds or fails.
    /// Later scans restore and balance their own scope through
    /// `ScopedAccessCoordinator`.
    func requestFolderAccess(
        replacingGrantID: String? = nil,
        startingInHomeLibrary: Bool = false,
        startingInDownloads: Bool = false,
        showingHiddenFilesAtHome: Bool = false,
        startingAtHome: Bool = false,
        projectAtHome: Bool = false
    ) async -> FolderAccessRequestResult {
        guard !isFolderPickerPresented else { return .cancelled }
        isFolderPickerPresented = true
        defer { isFolderPickerPresented = false }
        // The home grant serves every tool: never overwrite it with another folder.
        let replacingGrantID = replacingGrantID == homeGrant()?.id ? nil : replacingGrantID

        // The home Library is hidden in Finder and easy to confuse with the system /Library.
        // AI tools keep their sessions in dot-folders (`~/.claude`, `~/.codex`), which a panel hides.
        let selection = startingInHomeLibrary
            ? await folderPicker.selectFolder(
                startingAt: Self.homeLibraryURL,
                message: String(format: String(localized: "folderAccess.panel.library"), Self.homeLibraryURL.path)
            )
            : startingInDownloads
            ? await folderPicker.selectFolder(
                startingAt: Self.homeDownloadsURL,
                message: String(format: String(localized: "folderAccess.panel.downloads"), Self.homeDownloadsURL.path)
            )
            : projectAtHome
            ? await folderPicker.selectFolder(
                startingAt: FileManager.userHomeDirectory,
                message: String(localized: "projectSecurity.panel")
            )
            : startingAtHome
            ? await folderPicker.selectFolder(
                startingAt: FileManager.userHomeDirectory,
                message: String(format: String(localized: "folderAccess.panel.home"), FileManager.userHomeDirectory.path)
            )
            : showingHiddenFilesAtHome
            ? await folderPicker.selectFolder(
                startingAt: FileManager.userHomeDirectory,
                message: String(localized: "folderAccess.panel.hidden"),
                showingHiddenFiles: true
            )
            : await folderPicker.selectFolder()
        switch selection {
        case .cancelled:
            return .cancelled
        case .selected(let url):
            // Inside the saved home folder nothing new is saved: the home grant already covers it.
            if replacingGrantID == nil, let location = locationInsideHome(url) {
                if location.id.contains("/"), !pickedHomeLocations.contains(location) { pickedHomeLocations.append(location) }
                return .granted(location)
            }
            guard selectionResourceAccess.startAccessing(url) else {
                if folderAccessGrants.isEmpty { folderAccessState = .denied }
                return .failed(.denied)
            }
            defer { selectionResourceAccess.stopAccessing(url) }
            do {
                let grant: FolderAccessGrant
                if let replacingGrantID {
                    grant = try folderAccessStore.replaceBookmark(
                        for: replacingGrantID,
                        with: url
                    )
                } else {
                    grant = try folderAccessStore.saveBookmark(for: url)
                }
                refreshFolderAccess()
                // The panel's own access counts as the user's consent, so macOS would not ask
                // about Desktop, Documents and Downloads before the next launch. Picking the home
                // folder lets it go; the check reads through the saved bookmark, and macOS asks
                // then. Onboarding and Settings run that check themselves; a tool's picker here.
                if grant.id == homeGrant()?.id {
                    selectionResourceAccess.stopAccessing(url)
                    if !startingAtHome { _ = await checkHomePrivacy() }
                }
                if replacingGrantID != nil {
                    folderAccessReplacementRevision &+= 1
                }
                return .granted(grant)
            } catch FileAccessError.denied {
                if folderAccessGrants.isEmpty { folderAccessState = .denied }
                return .failed(.denied)
            } catch FileAccessError.staleBookmark {
                if folderAccessGrants.isEmpty { folderAccessState = .staleBookmark }
                return .failed(.staleBookmark)
            } catch {
                if folderAccessGrants.isEmpty { folderAccessState = .unavailable }
                return .failed(.unavailable)
            }
        }
    }

    /// The home grant itself for the home folder, a location for a folder inside it, else nil.
    private func locationInsideHome(_ url: URL) -> FolderAccessGrant? {
        guard let home = homeGrant() else { return nil }
        let homePath = FileManager.userHomeDirectory.resolvingSymlinksInPath().standardizedFileURL.path
        let path = url.resolvingSymlinksInPath().standardizedFileURL.path
        if path == homePath { return home }
        guard path.hasPrefix(homePath + "/") else { return nil }
        let id = FolderAccessGrant.locationID(grantID: home.id, inside: String(path.dropFirst(homePath.count + 1)))
        guard FolderAccessGrant.splitLocationID(id) != nil else { return nil }
        return FolderAccessGrant(id: id, displayName: url.lastPathComponent, state: .granted)
    }

    /// Asks for the home folder with the panel opened there. Another folder is explained, and a
    /// grant this request saved for it is revoked again.
    func requestHomeAccess() async -> LibraryAccessResult {
        let saved = Set(folderAccessGrants.map(\.id))
        switch await requestFolderAccess(startingAtHome: true) {
        case .granted(let grant):
            if grant.id == homeGrant()?.id { return .granted(grant) }
            let shown = (try? folderAccessDisplay(for: grant.id))?.displayPath ?? grant.displayName
            if !saved.contains(grant.id), !grant.id.contains("/") { await revokeFolderAccess(grantID: grant.id) }
            return .rejected(message: String(format: String(localized: "onboarding.home.wrongFolder"),
                                             shown, FileManager.userHomeDirectory.path))
        case .cancelled:
            return .cancelled
        case .failed(let state):
            return .failed(state)
        }
    }

    /// Opens Desktop, Documents and Downloads once through the home grant so macOS asks about
    /// them now; returns the ones it refused. Runs off the main actor: a prompt blocks the read.
    func checkHomePrivacy() async -> [ProtectedHomeFolder] {
        guard let home = homeGrant() else { return [] }
        let coordinator = ScopedAccessCoordinator(store: folderAccessStore, resourceAccess: selectionResourceAccess)
        let check = homePrivacyCheck
        return (try? await coordinator.withAccess(grantID: home.id) { url in
            await Task.detached { check(url) }.value
        }) ?? []
    }

    /// The protected folders macOS kept out of a scan of `locationID` (home or a folder in it).
    func macBlockedFolders(for locationID: String) async -> [ProtectedHomeFolder] {
        let reached = ProtectedHomeFolder.reached(by: locationID, homeID: homeGrant()?.id)
        guard !reached.isEmpty else { return [] }
        return await checkHomePrivacy().filter(reached.contains)
    }

    static var homeLibraryURL: URL {
        FileManager.userHomeDirectory.appendingPathComponent("Library", isDirectory: true)
    }

    static var homeDownloadsURL: URL {
        FileManager.userHomeDirectory.appendingPathComponent("Downloads", isDirectory: true)
    }

    enum LibraryAccessResult: Equatable {
        case granted(FolderAccessGrant)
        case rejected(message: String)
        case cancelled
        case failed(AccessState)
    }

    /// Asks for the user's Library with the picker opened there. A pick `policy` rejects is
    /// revoked again (only the grant this request created) and explained with the chosen folder.
    func requestLibraryAccess(accepting policy: LibrarySelectionPolicy) async -> LibraryAccessResult {
        switch await requestFolderAccess(startingInHomeLibrary: true) {
        case .granted(let grant):
            // The home folder covers its Library: keep it and serve Library from it.
            if grant.id == homeGrant()?.id, let library = homeLocation("Library"),
               let display = try? folderAccessDisplay(for: library.id), policy.accepts(display) {
                return .granted(library)
            }
            let display = try? folderAccessDisplay(for: grant.id)
            guard let display, policy.accepts(display) else {
                await revokeFolderAccess(grantID: grant.id)
                guard let display else { return .failed(.unavailable) }
                return .rejected(message: String(
                    format: String(localized: "systemJunk.access.invalidLibrary"),
                    display.displayPath, Self.homeLibraryURL.path
                ))
            }
            return .granted(grant)
        case .cancelled:
            return .cancelled
        case .failed(let state):
            return .failed(state)
        }
    }

    func revokeFolderAccess(grantID: String) async {
        do {
            try folderAccessStore.removeBookmark(for: grantID)
        } catch {
            // Revocation is fail-closed: refresh from persisted truth and show
            // unavailable if the store itself cannot be read.
        }
        refreshFolderAccess()
    }

    /// Update and persist the appearance mode preference
    func setAppearanceMode(_ mode: AppearanceMode) {
        appearanceMode = mode
        TestProcessIsolation.appStorage.set(mode.rawValue, forKey: "appearanceMode")
    }

    private static func combinedAccessState(_ grants: [FolderAccessGrant]) -> AccessState {
        guard !grants.isEmpty else { return .notRequested }
        if grants.contains(where: { $0.state == .granted }) { return .granted }
        if grants.contains(where: { $0.state == .staleBookmark }) { return .staleBookmark }
        if grants.contains(where: { $0.state == .denied }) { return .denied }
        return .unavailable
    }
}
