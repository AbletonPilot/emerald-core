import AppKit
import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "Applications")

enum ApplicationsInventoryState: Equatable, Sendable {
    case loading
    case complete
    case partial
    case changed
    case failed
}

// Presentation only: the Rust enum remains the sole presence/identity truth.
extension FfiApplicationOwnerPresence {
    var observationDescription: String {
        switch self {
        case .present: String(localized: "applications.observations.present")
        case .movedWithinKnownRoots: String(localized: "applications.observations.moved")
        case .changedOrReinstalled: String(localized: "applications.observations.changed")
        case .duplicateBundleIdentifier: String(localized: "applications.observations.duplicate")
        case .unavailable: String(localized: "applications.observations.uncertain")
        case .notFoundInKnownRoots: String(localized: "applications.observations.notFound")
        case .restoredUnverified: String(localized: "applications.observations.restored")
        }
    }
}

@MainActor
protocol RunningApplicationProviding: Sendable {
    func runningBundleIdentifiers() -> Set<String>
}

struct LiveRunningApplicationProvider: RunningApplicationProviding {
    func runningBundleIdentifiers() -> Set<String> {
        Set(NSWorkspace.shared.runningApplications.compactMap(\.bundleIdentifier))
    }
}

@MainActor
protocol MacAppStoreHandoffProviding: Sendable {
    func openMacAppStore() async -> Bool
}

/// Opens Apple's application through LaunchServices. The App Store build must
/// not spawn `/usr/bin/open`, and foregrounding this UI is only a handoff — it
/// is never evidence that an update was installed.
struct LiveMacAppStoreHandoffProvider: MacAppStoreHandoffProviding {
    func openMacAppStore() async -> Bool {
        guard let appStoreURL = NSWorkspace.shared.urlForApplication(
            withBundleIdentifier: "com.apple.AppStore"
        ) else {
            return false
        }
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        return await withCheckedContinuation { continuation in
            NSWorkspace.shared.openApplication(
                at: appStoreURL,
                configuration: configuration
            ) { application, error in
                continuation.resume(returning: application != nil && error == nil)
            }
        }
    }
}

/// Per-item removal truth for the App Store workspace. Discovery and mutation
/// are intentionally separate: finding an app or its related files never means
/// this build is allowed to delete either one.
struct AppRemovalCapabilities: Equatable, Sendable {
    enum PrimaryAction: Equatable, Sendable {
        case removeWithReview
        case revealInFinder
    }

    let canRemoveCoreBundle: Bool
    let canRemoveUserSupportFiles: Bool
    let canRemoveCaches: Bool
    let canRemovePreferences: Bool
    let requiresUserInteraction: Bool
    let primaryAction: PrimaryAction
}

/// ViewModel powering ``ApplicationsView`` and its inner ``AllAppsTabView``.
///
/// Owns the entire All-Apps surface: header overview, list, search +
/// sort, single-app update / uninstall flow, bulk-select flow, and the
/// preview-aware confirmation messages. The view is reduced to layout
/// + bindings + ``FeedbackEvent`` forwarding.
///
/// ### Engine seam
/// All FFI calls go through ``EmeraldServiceProtocol`` so unit tests
/// drive the VM with ``MockEmeraldEngine`` without needing a live Rust
/// engine, filesystem, or update package manager.
///
/// ### AppState bridging
/// The VM never reaches into `AppState` directly. Instead it publishes
/// transient feedback through ``feedbackEvent`` and the view observes
/// that property and forwards into `appState.feedback`. This keeps
/// `AppState` (a `@MainActor @Observable` SwiftUI type) out of the
/// test surface — tests assert `vm.feedbackEvent` instead of building
/// a fake `AppState`.
@MainActor
final class ApplicationsViewModel: ObservableObject {

    // MARK: - Nested types

    /// Sort options surfaced in the list toolbar. A nested value type,
    /// so it doesn't inherit the class's `@MainActor` isolation — test
    /// contexts can read `.allCases` etc. off the main actor.
    enum SortOrder: String, CaseIterable, Identifiable, Sendable {
        case sizeDescending = "Size ↓"
        case sizeAscending = "Size ↑"
        case nameAscending = "Name A–Z"
        case nameDescending = "Name Z–A"

        var id: String { rawValue }

        /// Localized picker label; rawValue stays the stable id.
        var displayName: String {
            switch self {
            case .sizeDescending: return String(localized: "applications.sort.sizeDescending")
            case .sizeAscending:  return String(localized: "applications.sort.sizeAscending")
            case .nameAscending:  return String(localized: "applications.sort.nameAscending")
            case .nameDescending: return String(localized: "applications.sort.nameDescending")
            }
        }
    }

    /// Filter chips above the All-Apps list. `.all` is the default; `.unused`
    /// narrows to the bundle-ID set returned by
    /// ``EmeraldServiceProtocol/unusedAppBundleIds()`` (Spotlight-tracked
    /// 180-day inactivity). Apps with no Spotlight record are intentionally
    /// excluded from `.unused` — the unused-app policy: never-opened ≠ abandoned.
    enum AppFilter: String, CaseIterable, Identifiable, Sendable {
        case all
        case unused

        var id: String { rawValue }
    }

    /// Identifiable wrapper so `FfiInstalledApp` can drive
    /// `.sheet(item:)` and dialog `presenting:` — the FFI struct is
    /// generated and we don't extend it with conformances at module
    /// scope.
    struct AppSelection: Identifiable, Equatable, Sendable {
        let app: FfiInstalledApp
        var id: String { app.inventoryId }

        static func == (lhs: AppSelection, rhs: AppSelection) -> Bool {
            lhs.app.inventoryId == rhs.app.inventoryId
        }
    }

    /// Aggregated dry-run preview for the bulk uninstall confirmation.
    struct BulkPreviewSummary: Equatable, Sendable {
        let appCount: Int
        let leftoverPathCount: Int
        let totalBytes: UInt64
        let warningCount: Int
    }

    /// One-shot feedback message the view forwards into
    /// `appState.feedback`. The VM stays unaware of `AppState` so it
    /// remains testable without SwiftUI environment plumbing.
    enum FeedbackEvent: Equatable, Sendable {
        case success(String)
        case error(String)
    }

    // MARK: - List state

    @Published var apps: [FfiInstalledApp] = [] {
        didSet {
            onOverviewReport?(apps.isEmpty ? nil : OverviewReport(
                items: apps.map { .init(grantID: nil, path: $0.path, bytes: $0.size) },
                isPartial: false
            ))
        }
    }
    var onOverviewReport: ((OverviewReport?) -> Void)?
    /// Read-only, selected-folder related data. Review selection never mutates files.
    @Published private(set) var relatedScan: FfiApplicationRelatedScanResult?
    @Published private(set) var isScanningRelatedData = false
    @Published private(set) var relatedScanFailure: RelatedScanFailure?
    private var relatedScanGeneration: UInt64 = 0
    /// Read-only observation sink. No authority/selection is exported.
    private var relatedScanGrantID: String?
    private var relatedScanToken: CancellationToken?
    private var relatedCandidatesByID: [String: FfiApplicationRelatedFile] = [:]
    var currentRelatedGrantID: String? { relatedScanGrantID }
    struct RelatedReviewSnapshot: Equatable {
        let appInventoryID: String
        let grantID: String
        let scanGeneration: UInt64
        let sourceAuthorityID: String
        let candidateIDs: Set<String>
    }
    @Published private(set) var isReviewingRelatedData = false
    @Published private(set) var relatedReviewSelectedIDs: Set<String> = []
    @Published private(set) var relatedReviewSnapshot: RelatedReviewSnapshot?
    @Published private(set) var relatedTrashConfirmation: FfiApplicationRelatedTrashSelection?
    @Published private(set) var relatedTrashResult: FfiApplicationRelatedTrashResult?
    @Published private(set) var relatedTrashFailure = false
    @Published private(set) var isPreparingRelatedTrash = false
    @Published private(set) var isMovingRelatedTrash = false
    private var relatedTrashToken: CancellationToken?
    @Published var relatedReviewSearchText = ""
    @Published var relatedReviewSortBySize = false
    @Published var updateIndex: [String: FfiUpdatableApp] = [:]
    @Published var searchText: String = ""
    @Published var sortOrder: SortOrder = .sizeDescending
    @Published var filter: AppFilter = .all
    /// Bundle IDs the engine flagged as unused (Spotlight 180-day rule).
    /// Empty until ``loadAll`` resolves; the view's count chip and the
    /// `.unused` filter both read from it.
    @Published var unusedBundles: Set<String> = []
    @Published var runningBundles: Set<String> = []
    @Published var isLoading: Bool = true
    @Published var inventoryState: ApplicationsInventoryState = .loading
    @Published private(set) var inventoryCoverage: [FfiApplicationInventoryCoverage] = []
    @Published private(set) var inventoryScanStatus: FfiApplicationInventoryStatus?
    // Rust observations only; never substitute these IDs for live inventory
    // IDs or infer cleanup eligibility from an absent known-root entry.
    @Published private(set) var ownerObservations: [FfiApplicationOwnerObservation] = []
    @Published private(set) var historicalSelection: FfiApplicationOwnerObservation?

    var relatedSubjectID: String? { historicalSelection?.ownerId ?? selection?.app.inventoryId }

    func requestHistoricalData(_ owner: FfiApplicationOwnerObservation) {
        guard canReviewHistoricalData(owner) else { return }
        invalidateRelatedScan()
        selection = nil
        historicalSelection = owner
    }

    func dismissHistoricalData() {
        invalidateRelatedScan()
        historicalSelection = nil
    }

    func canReviewHistoricalData(_ owner: FfiApplicationOwnerObservation) -> Bool {
        (ownerHistoryState == .saved || ownerHistoryState == .sessionOnly)
            && ownerObservations.contains(owner)
            // Partial inventory does not establish removal. It may still open
            // inspection; Rust independently requires the exact old path to be
            // absent and revalidates historical evidence before any scan/action.
            && (owner.presence == .notFoundInKnownRoots || owner.presence == .restoredUnverified
                || owner.presence == .unavailable)
            && !apps.contains(where: { $0.bundleId == owner.bundleId })
    }

    private func hasRelatedSubject(_ id: String) -> Bool {
        if let historicalSelection {
            return historicalSelection.ownerId == id && canReviewHistoricalData(historicalSelection)
        }
        return apps.contains(where: { $0.inventoryId == id })
            && (selection == nil || selection?.app.inventoryId == id)
    }

    private var relatedOrigin: FfiApplicationRelatedOrigin {
        historicalSelection == nil ? .installed : .historical
    }
    @Published private(set) var ownerHistoryState: FfiApplicationOwnerHistoryState?
    private var inventoryRequestGeneration: UInt64 = 0

    // MARK: - Header overview state

    @Published var totalApps: Int = 0
    @Published var totalDiskUsage: UInt64 = 0
    @Published var updatesAvailable: Int = 0
    /// Unix timestamp (seconds since epoch). `0` means "never checked"
    /// — the view renders that as a localized "Never" string.
    @Published var lastCheckTimestamp: UInt64 = 0
    @Published var overviewLoaded: Bool = false

    // MARK: - Sheets / dialogs

    @Published var selection: AppSelection?
    @Published var pendingUninstall: AppSelection?
    /// Engine-resolved preview for the single-app dialog. Lazily
    /// populated by ``loadPendingPreview`` after `pendingUninstall`
    /// flips; until then the dialog falls back to the row's own
    /// `app.size` estimate.
    @Published var pendingPreview: FfiUninstallPreview?
    @Published var pendingBulkUninstall: Bool = false
    /// Aggregated preview for bulk uninstall — populated by
    /// ``loadBulkSummary`` once `pendingBulkUninstall` flips to `true`.
    @Published var pendingBulkSummary: BulkPreviewSummary?

    // MARK: - Per-row progress

    /// Exact inventory ID of the row whose uninstall is in flight.
    @Published var uninstallingBundle: String?
    @Published var updatingBundle: String?

    // MARK: - Bulk-select

    @Published var selectionMode: Bool = false
    /// Exact opaque inventory IDs selected from the current scan.
    @Published var selectedBundles: Set<String> = []
    @Published var bulkActionRunning: Bool = false

    // MARK: - Feedback

    /// One-shot feedback the view bridges into `appState.feedback`.
    /// Setting back to `nil` from the view consumes the event without
    /// re-entering this property's `.onChange`.
    @Published var feedbackEvent: FeedbackEvent?

    enum RelatedScanFailure: Equatable {
        case permissionRequired
        case staleBookmark
        case inaccessible
        case failed
    }

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol
    private let relatedAccess: any SelectedApplicationRelatedAccessService
    private let relatedTrash: any SelectedApplicationRelatedTrashService
    private let distributionCapabilities: DistributionCapabilities
    private let finderHandoff: any ApplicationsFinderHandoffService
    private let runningApplications: any RunningApplicationProviding
    private let appStoreHandoff: any MacAppStoreHandoffProviding
    private var confirmedUninstallPreview: FfiUninstallPreview?
    private var uninstallConfirmationAccepted = false
    private struct FrozenBulkUninstall {
        let inventoryIds: [String]
        let previewTokens: [String]
    }
    private var confirmedBulkUninstall: FrozenBulkUninstall?
    private var bulkUninstallConfirmationAccepted = false

    init(
        engine: any EmeraldServiceProtocol = EmeraldBridge.shared,
        relatedAccess: any SelectedApplicationRelatedAccessService = LiveSelectedApplicationRelatedAccessService(),
        relatedTrash: any SelectedApplicationRelatedTrashService = LiveSelectedApplicationRelatedTrashService(),
        distributionCapabilities: DistributionCapabilities = .appStore,
        finderHandoff: any ApplicationsFinderHandoffService = LiveApplicationsFinderHandoffService(),
        runningApplications: any RunningApplicationProviding = LiveRunningApplicationProvider(),
        appStoreHandoff: any MacAppStoreHandoffProviding = LiveMacAppStoreHandoffProvider()
    ) {
        self.engine = engine
        self.relatedAccess = relatedAccess
        self.relatedTrash = relatedTrash
        self.distributionCapabilities = distributionCapabilities
        self.finderHandoff = finderHandoff
        self.runningApplications = runningApplications
        self.appStoreHandoff = appStoreHandoff
    }

#if DEBUG
    /// Deterministic, read-only product state for XCUITest screenshots. It
    /// performs no filesystem scan and owns no mutation capability.
    static func makeUITestFixture() -> ApplicationsViewModel {
        let model = ApplicationsViewModel(
            finderHandoff: ApplicationsFinderUITestHandoff(),
            runningApplications: ApplicationsRunningUITestProvider(),
            appStoreHandoff: ApplicationsMacAppStoreUITestHandoff()
        )
        model.apps = [
            FfiInstalledApp(
                inventoryId: "fixture-pixelmator",
                name: "Pixelmator Pro",
                bundleId: "com.pixelmatorteam.pixelmator.x",
                path: "Applications",
                version: "3.7.1",
                size: 1_932_735_488,
                isAppStore: true
            ),
            FfiInstalledApp(
                inventoryId: "fixture-vscode",
                name: "Visual Studio Code",
                bundleId: "com.microsoft.VSCode",
                path: "Applications",
                version: "1.104.0",
                size: 742_391_808,
                isAppStore: false
            ),
            FfiInstalledApp(
                inventoryId: "fixture-things",
                name: "Things",
                bundleId: "com.culturedcode.ThingsMac",
                path: "Applications",
                version: "3.21.7",
                size: 188_743_680,
                isAppStore: true
            ),
            FfiInstalledApp(
                inventoryId: "fixture-iina",
                name: "IINA",
                bundleId: "com.colliderli.iina",
                path: "Applications",
                version: "1.3.5",
                size: 126_877_696,
                isAppStore: false
            ),
        ]
        // App Store receipt ownership is inventory metadata, not proof that
        // Apple currently offers an update. Keep the visual fixture honest:
        // store-managed apps use the global App Store handoff and no invented
        // per-app version row appears.
        model.updateIndex = [:]
        model.unusedBundles = ["com.colliderli.iina"]
        model.runningBundles = ["com.microsoft.VSCode"]
        model.totalApps = model.apps.count
        model.totalDiskUsage = model.apps.reduce(UInt64(0)) { $0 + $1.size }
        model.updatesAvailable = 0
        model.lastCheckTimestamp = UInt64(Date().timeIntervalSince1970) - 300
        model.overviewLoaded = true
        model.inventoryState = .partial
        model.isLoading = false
        if ProcessInfo.processInfo.arguments.contains("-uiTestOwnerObservationsFixture") {
            model.ownerHistoryState = .saved
            model.ownerObservations = [
                FfiApplicationOwnerObservation(ownerId: "owner-fixture-a", name: "Previously observed app", bundleId: "com.example.previous", presence: .restoredUnverified),
                FfiApplicationOwnerObservation(ownerId: "owner-fixture-b", name: "Previously observed app", bundleId: "com.example.previous", presence: .notFoundInKnownRoots)
            ]
        }
        return model
    }
#endif

    // MARK: - Computed

    var ownerHistoryNotice: String {
        switch ownerHistoryState {
        case .saved: String(localized: "applications.observations.saved")
        case .sessionOnly: String(localized: "applications.observations.session")
        case .unavailable: String(localized: "applications.observations.storeUnavailable")
        case .invalidStore: String(localized: "applications.observations.storeInvalid")
        case .unsupportedVersion: String(localized: "applications.observations.storeVersion")
        case nil: String(localized: "applications.observations.unavailable")
        }
    }

    func filteredOwnerObservations(matching query: String) -> [FfiApplicationOwnerObservation] {
        ownerObservations.filter {
            query.isEmpty || $0.name.localizedCaseInsensitiveContains(query)
                || $0.bundleId.localizedCaseInsensitiveContains(query)
        }.sorted {
            let order = $0.name.localizedStandardCompare($1.name)
            return order == .orderedSame ? $0.ownerId < $1.ownerId : order == .orderedAscending
        }
    }

    /// Search-filtered + sorted view of `apps`. The view binds list
    /// rendering to this so search / sort / filter changes flow through
    /// the VM without separate `.onChange` plumbing.
    var filteredApps: [FfiInstalledApp] {
        let scoped: [FfiInstalledApp]
        switch filter {
        case .all:
            scoped = apps
        case .unused:
            scoped = apps.filter { unusedBundles.contains($0.bundleId) }
        }

        let searched = searchText.isEmpty
            ? scoped
            : scoped.filter {
                $0.name.localizedCaseInsensitiveContains(searchText) ||
                $0.bundleId.localizedCaseInsensitiveContains(searchText)
            }

        return searched.sorted { a, b in
            switch sortOrder {
            case .sizeDescending: return a.size > b.size
            case .sizeAscending:  return a.size < b.size
            case .nameAscending:  return a.name.localizedCompare(b.name) == .orderedAscending
            case .nameDescending: return a.name.localizedCompare(b.name) == .orderedDescending
            }
        }
    }

    /// Count of unused apps still present in `apps`. Drives the chip
    /// label "(N)" so the user sees how many will appear when they
    /// flip to the `.unused` filter without having to flip first.
    var unusedAppCount: Int {
        apps.lazy.filter { self.unusedBundles.contains($0.bundleId) }.count
    }

    /// Sum of `size` across the currently selected bundles, clamped to
    /// apps still in the list — selection survives reload, so the row
    /// could vanish before the user clears it.
    var selectedTotalSize: UInt64 {
        apps.filter { selectedBundles.contains($0.inventoryId) }
            .reduce(UInt64(0)) { $0 + $1.size }
    }

    /// `true` once every visible (post-filter) row is selected — drives
    /// the disabled state of the "Select All" affordance.
    var allFilteredSelected: Bool {
        guard !filteredApps.isEmpty else { return false }
        return filteredApps.allSatisfy { selectedBundles.contains($0.inventoryId) }
    }

    /// Number of bundles in `selectedBundles` that have an available
    /// update — drives the "Update Selected (N)" button label and
    /// disabled state.
    var selectedUpdateCount: Int {
        apps.lazy.filter {
            self.selectedBundles.contains($0.inventoryId) && self.updateIndex[$0.bundleId] != nil
        }.count
    }

    /// Resolve what this exact app can do in the current distribution. The
    /// This is the legacy app-bundle removal capability only. The separately
    /// reviewed, selected-root Trash flow never grants app-bundle removal.
    func removalCapabilities(for app: FfiInstalledApp) -> AppRemovalCapabilities {
        let coreBundleAllowed = distributionCapabilities.canPermanentlyDelete
            && (!app.isAppStore || distributionCapabilities.canRemoveAppStoreCoreBundle)
        let relatedFilesAllowed = distributionCapabilities.canPermanentlyDelete

        return AppRemovalCapabilities(
            canRemoveCoreBundle: coreBundleAllowed,
            canRemoveUserSupportFiles: relatedFilesAllowed,
            canRemoveCaches: relatedFilesAllowed,
            canRemovePreferences: relatedFilesAllowed,
            requiresUserInteraction: true,
            primaryAction: coreBundleAllowed || relatedFilesAllowed
                ? .removeWithReview
                : .revealInFinder
        )
    }

    // MARK: - Selection helpers

    func toggleSelectionMode() {
        if selectionMode {
            exitSelectionMode()
        } else {
            selectionMode = true
        }
    }

    func exitSelectionMode() {
        selectionMode = false
        selectedBundles.removeAll()
    }

    func toggleSelection(_ app: FfiInstalledApp) {
        guard !app.excluded else { return }
        if selectedBundles.contains(app.inventoryId) {
            selectedBundles.remove(app.inventoryId)
        } else {
            selectedBundles.insert(app.inventoryId)
        }
    }

    /// ⌘A — selects every visible (post-filter) row, leaving rows
    /// hidden by the active search alone. Matches Finder semantics.
    func selectAll() {
        for app in filteredApps where !app.excluded {
            selectedBundles.insert(app.inventoryId)
        }
    }

    func clearSelection() {
        selectedBundles.removeAll()
    }

    // MARK: - Dialog routing

    func requestDetail(_ app: FfiInstalledApp) {
        invalidateRelatedScan()
        historicalSelection = nil
        selection = AppSelection(app: app)
    }

    /// Finder handoff never trusts the public display location. The only input
    /// is the opaque inventory ID; Rust returns typed changed/unavailable truth.
    func revealInFinder(_ app: FfiInstalledApp) async {
        let result = await finderHandoff.reveal(inventoryID: app.inventoryId)
        guard result.terminal == .dispatched else {
            if result.reason == .identityChanged || result.reason == .missingAuthority {
                inventoryState = .changed
                feedbackEvent = .error(
                    String(localized: "applications.feedback.inventoryChanged", defaultValue: "This application changed. Refresh the inventory and try again.")
                )
            } else {
                feedbackEvent = .error(
                    String(localized: "applications.feedback.finderUnavailable", defaultValue: "Finder could not reveal this application. Refresh and try again.")
                )
            }
            return
        }
        feedbackEvent = .success(
            String(format: String(localized: "applications.feedback.revealed", defaultValue: "Opened %@ in Finder."), app.name)
        )
    }

    func dismissDetail() {
        invalidateRelatedScan()
        selection = nil
    }

    func requestUninstall(_ app: FfiInstalledApp) async {
        guard !app.excluded else {
            feedbackEvent = .error(String(localized: "applications.feedback.excluded"))
            return
        }
        guard removalCapabilities(for: app).primaryAction == .removeWithReview else {
            feedbackEvent = .error(String(localized: "applications.feedback.finderRemovalRequired"))
            return
        }
        do {
            let preview = try await engine.previewUninstall(inventoryId: app.inventoryId)
            pendingPreview = preview
            confirmedUninstallPreview = preview
            uninstallConfirmationAccepted = false
            pendingUninstall = AppSelection(app: app)
        } catch {
            feedbackEvent = .error(error.emeraldUserMessage)
        }
    }

    func cancelUninstall() async {
        let token = clearDismissedUninstallConfirmation()
        if let token { _ = await engine.revokeAppLifecyclePreview(token: token) }
    }

    func uninstallConfirmationWillExecute() {
        uninstallConfirmationAccepted = true
    }

    @discardableResult
    func uninstallConfirmationPresentationChanged(_ presented: Bool) -> Task<Void, Never>? {
        guard !presented else { return nil }
        pendingUninstall = nil
        pendingPreview = nil
        if uninstallConfirmationAccepted {
            uninstallConfirmationAccepted = false
            return nil
        }
        guard let token = clearDismissedUninstallConfirmation() else { return nil }
        return Task { [engine] in _ = await engine.revokeAppLifecyclePreview(token: token) }
    }

    private func clearDismissedUninstallConfirmation() -> String? {
        let token = confirmedUninstallPreview?.capabilityToken
        pendingUninstall = nil
        pendingPreview = nil
        confirmedUninstallPreview = nil
        uninstallConfirmationAccepted = false
        return token
    }

    func requestBulkUninstall() async {
        guard !selectedBundles.isEmpty else { return }
        let selectedApps = apps.filter { selectedBundles.contains($0.inventoryId) }
        if selectedApps.contains(where: \.excluded) {
            feedbackEvent = .error(String(localized: "applications.feedback.excluded"))
            return
        }
        guard selectedApps.count == selectedBundles.count,
              selectedApps.allSatisfy({ removalCapabilities(for: $0).primaryAction == .removeWithReview }) else {
            feedbackEvent = .error(String(localized: "applications.feedback.finderRemovalRequired"))
            return
        }
        let inventoryIds = selectedBundles.sorted()
        var previews: [FfiUninstallPreview] = []
        do {
            for inventoryId in inventoryIds {
                previews.append(try await engine.previewUninstall(inventoryId: inventoryId))
            }
            confirmedBulkUninstall = FrozenBulkUninstall(
                inventoryIds: inventoryIds,
                previewTokens: previews.map(\.capabilityToken)
            )
            bulkUninstallConfirmationAccepted = false
            pendingBulkSummary = BulkPreviewSummary(
                appCount: previews.count,
                leftoverPathCount: previews.reduce(0) { $0 + max(0, $1.paths.count - 1) },
                totalBytes: previews.reduce(0) { $0 + $1.totalSize },
                warningCount: previews.reduce(0) { $0 + $1.warnings.count }
            )
            pendingBulkUninstall = true
        } catch {
            for preview in previews {
                _ = await engine.revokeAppLifecyclePreview(token: preview.capabilityToken)
            }
            confirmedBulkUninstall = nil
            feedbackEvent = .error(error.emeraldUserMessage)
        }
    }

    func cancelBulkUninstall() async {
        let tokens = clearDismissedBulkUninstallConfirmation()
        for token in tokens { _ = await engine.revokeAppLifecyclePreview(token: token) }
    }

    func bulkUninstallConfirmationWillExecute() {
        bulkUninstallConfirmationAccepted = true
    }

    @discardableResult
    func bulkUninstallConfirmationPresentationChanged(_ presented: Bool) -> Task<Void, Never>? {
        pendingBulkUninstall = presented
        guard !presented else { return nil }
        pendingBulkSummary = nil
        if bulkUninstallConfirmationAccepted {
            bulkUninstallConfirmationAccepted = false
            return nil
        }
        let tokens = clearDismissedBulkUninstallConfirmation()
        guard !tokens.isEmpty else { return nil }
        return Task { [engine] in
            for token in tokens { _ = await engine.revokeAppLifecyclePreview(token: token) }
        }
    }

    private func clearDismissedBulkUninstallConfirmation() -> [String] {
        let tokens = confirmedBulkUninstall?.previewTokens ?? []
        pendingBulkUninstall = false
        pendingBulkSummary = nil
        confirmedBulkUninstall = nil
        bulkUninstallConfirmationAccepted = false
        return tokens
    }

    // MARK: - Data loading

    /// Single round-trip load that powers both the list and the
    /// overview header. Combines `listInstalledApps`,
    /// `checkUpdatesCached`, and `lastUpdateCheckTimestamp` into one
    /// `task` instead of the three separate ones the view used to fan
    /// out — saves a duplicate `listInstalledApps` call.
    func loadAll() async {
        inventoryRequestGeneration &+= 1
        let generation = inventoryRequestGeneration
        isLoading = true
        inventoryState = .loading
        invalidateRelatedScan()
        defer { if generation == inventoryRequestGeneration { isLoading = false } }

        // The App Store edition never discovers Homebrew execution targets.
        // It retains only official, non-installing handoffs managed by the
        // App Store or by the application's own updater UI.
        async let updatesTask = engine.checkUpdatesCached(checkBrew: false, checkMas: true, checkSparkle: true)
        async let timestampTask = engine.lastUpdateCheckTimestamp()
        async let unusedTask = loadUnusedBundleIds()

        guard let listLoad = await loadInstalledApps(generation: generation) else { return }
        let list = listLoad.apps

        // Publish the primary product value as soon as the local inventory is
        // ready. App Store/Sparkle ownership discovery and Spotlight metadata
        // can legitimately take much longer (or wait on an unavailable
        // provider); holding `apps` behind those secondary tasks left the paid
        // product on “Scanning applications…” for minutes even though Rust had
        // already returned the installed-app snapshot.
        apps = list
        totalApps = list.count
        totalDiskUsage = list.reduce(UInt64(0)) { $0 + $1.size }
        runningBundles = runningApplications.runningBundleIdentifiers()
        inventoryState = listLoad.state
        overviewLoaded = true

        let (updates, timestamp, unusedLoad) = await (updatesTask, timestampTask, unusedTask)
        guard generation == inventoryRequestGeneration else { return }

        var idx: [String: FfiUpdatableApp] = [:]
        for u in updates.updatableApps
        where u.availability == .officialHandoffRequired
            && u.updateSource != "Mac App Store"
            && !u.latestVersion.isEmpty
            && !u.path.isEmpty
            && !u.bundleId.isEmpty {
            idx[u.path] = u
        }
        updateIndex = idx
        updatesAvailable = idx.count

        unusedBundles = unusedLoad.bundleIDs
        lastCheckTimestamp = timestamp
        inventoryState = if listLoad.state == .failed {
            .failed
        } else if listLoad.state == .partial || !unusedLoad.succeeded {
            .partial
        } else {
            .complete
        }
    }

    /// Read-only selected-folder scan. A changed app, grant, or request can
    /// never publish a late result into another app's detail view.
    func scanRelatedData(
        inventoryID: String,
        grantID: String,
        cancelToken: CancellationToken
    ) async throws {
        invalidateRelatedScan()
        guard hasRelatedSubject(inventoryID) else { return }
        let generation = relatedScanGeneration
        relatedScanGrantID = grantID
        relatedScanToken = cancelToken
        isScanningRelatedData = true
        do {
            let result = try await relatedAccess.scan(
                grantID: grantID,
                inventoryID: inventoryID,
                cancelToken: cancelToken
            )
            guard relatedScanGeneration == generation,
                  relatedScanGrantID == grantID,
                  hasRelatedSubject(inventoryID) else { return }
            guard result.appInventoryId == inventoryID, result.origin == relatedOrigin else {
                throw FileAccessError.identityChanged
            }
            var candidates: [String: FfiApplicationRelatedFile] = [:]
            var duplicateIDs: Set<String> = []
            for file in result.files {
                if candidates.removeValue(forKey: file.candidateId) != nil {
                    duplicateIDs.insert(file.candidateId)
                } else if !duplicateIDs.contains(file.candidateId) {
                    candidates[file.candidateId] = file
                }
            }
            relatedCandidatesByID = candidates
            relatedScan = result
            isScanningRelatedData = false
            relatedScanToken = nil
        } catch {
            if relatedScanGeneration == generation {
                relatedScanFailure = Self.relatedFailure(for: error)
                isScanningRelatedData = false
                relatedScanToken = nil
            }
            throw error
        }
    }

    func cancelRelatedScan() {
        relatedScanToken?.cancel()
    }

    func openRelatedReview(inventoryID: String) {
        guard reviewResult(inventoryID: inventoryID) != nil else { return }
        relatedReviewSelectedIDs.removeAll()
        relatedReviewSnapshot = nil
        relatedReviewSearchText = ""
        relatedReviewSortBySize = false
        isReviewingRelatedData = true
    }

    func cancelRelatedReview() {
        if isPreparingRelatedTrash || relatedTrashConfirmation != nil {
            if let confirmationID = relatedTrashConfirmation?.confirmationId {
                Task { await relatedTrash.cancel(confirmationID: confirmationID) }
            }
            relatedTrashConfirmation = nil
            isPreparingRelatedTrash = false
            invalidateRelatedScan()
            return
        }
        isReviewingRelatedData = false
        relatedReviewSelectedIDs.removeAll()
        relatedReviewSnapshot = nil
    }

    func canSelectRelatedCandidate(_ file: FfiApplicationRelatedFile) -> Bool {
        guard let result = reviewResult(inventoryID: file.appInventoryId),
              result.status == .completed,
              file.sourceAuthorityId == result.sourceAuthorityId,
              relatedCandidatesByID[file.candidateId] == file else { return false }
        return file.trashEligible && file.classification == .attributable
            && file.evidenceStrength == .strong
            && file.access == .readable
            && !file.isDirectory
            && file.logicalSize != nil
    }

    func setRelatedCandidate(_ candidateID: String, selected: Bool) {
        guard isReviewingRelatedData,
              let file = relatedCandidatesByID[candidateID],
              canSelectRelatedCandidate(file) else { return }
        if selected {
            relatedReviewSelectedIDs.insert(candidateID)
        } else {
            relatedReviewSelectedIDs.remove(candidateID)
        }
        relatedReviewSnapshot = nil
    }

    var relatedReviewSelectedLogicalSize: UInt64 {
        return relatedReviewSelectedIDs.compactMap { relatedCandidatesByID[$0] }
            .reduce(0) { total, file in
                let (sum, overflow) = total.addingReportingOverflow(file.logicalSize ?? 0)
                return overflow ? .max : sum
            }
    }

    func visibleRelatedFiles(_ classification: FfiApplicationRelatedClassification) -> [FfiApplicationRelatedFile] {
        guard let result = relatedScan else { return [] }
        let query = relatedReviewSearchText.trimmingCharacters(in: .whitespacesAndNewlines)
        let files = result.files.filter {
            $0.classification == classification && (query.isEmpty
                || $0.safeName.localizedCaseInsensitiveContains(query)
                || $0.locationLabel.localizedCaseInsensitiveContains(query))
        }
        return files.sorted {
            if relatedReviewSortBySize, $0.logicalSize != $1.logicalSize {
                return ($0.logicalSize ?? 0) > ($1.logicalSize ?? 0)
            }
            return $0.safeName.localizedStandardCompare($1.safeName) == .orderedAscending
        }
    }

    @discardableResult
    func prepareRelatedReviewSnapshot(inventoryID: String) -> RelatedReviewSnapshot? {
        guard isReviewingRelatedData,
              let result = reviewResult(inventoryID: inventoryID),
              result.status == .completed,
              !relatedReviewSelectedIDs.isEmpty,
              relatedReviewSelectedIDs.allSatisfy({ id in
                  relatedCandidatesByID[id].map(canSelectRelatedCandidate) == true
              }), let grantID = relatedScanGrantID else { return nil }
        let snapshot = RelatedReviewSnapshot(
            appInventoryID: inventoryID,
            grantID: grantID,
            scanGeneration: relatedScanGeneration,
            sourceAuthorityID: result.sourceAuthorityId,
            candidateIDs: relatedReviewSelectedIDs
        )
        relatedReviewSnapshot = snapshot
        return snapshot
    }

    func beginRelatedTrashConfirmation(inventoryID: String) async {
        guard !isPreparingRelatedTrash, !isMovingRelatedTrash,
              let snapshot = prepareRelatedReviewSnapshot(inventoryID: inventoryID) else { return }
        isPreparingRelatedTrash = true
        relatedTrashFailure = false
        defer { isPreparingRelatedTrash = false }
        do {
            let confirmation = try await relatedTrash.prepare(
                grantID: snapshot.grantID, scanID: snapshot.sourceAuthorityID,
                inventoryID: snapshot.appInventoryID,
                candidateIDs: snapshot.candidateIDs.sorted()
            )
            guard relatedReviewSnapshot == snapshot,
                  relatedScanGeneration == snapshot.scanGeneration,
                  reviewResult(inventoryID: inventoryID) != nil,
                  confirmation.appInventoryId == inventoryID,
                  Set(confirmation.items.map(\.candidateId)) == snapshot.candidateIDs,
                  confirmation.items.count == snapshot.candidateIDs.count,
                  confirmation.logicalSize == relatedReviewSelectedLogicalSize,
                  confirmation.items.allSatisfy({ file in
                      file.classification == .attributable && canSelectRelatedCandidate(file)
                  }) else {
                await relatedTrash.cancel(confirmationID: confirmation.confirmationId)
                return
            }
            relatedTrashConfirmation = confirmation
        } catch {
            if relatedReviewSnapshot == snapshot {
                invalidateRelatedScan()
                relatedTrashFailure = true
            }
        }
    }

    func cancelRelatedTrashConfirmation(confirmationID: String) {
        guard !isMovingRelatedTrash,
              relatedTrashConfirmation?.confirmationId == confirmationID else { return }
        cancelRelatedReview()
    }

    func moveConfirmedRelatedFilesToTrash(inventoryID: String, confirmationID: String) async {
        guard !isMovingRelatedTrash,
              let snapshot = relatedReviewSnapshot,
              let confirmation = relatedTrashConfirmation,
              confirmation.confirmationId == confirmationID,
              confirmation.appInventoryId == inventoryID,
              relatedScanGeneration == snapshot.scanGeneration,
              relatedScanGrantID == snapshot.grantID,
              reviewResult(inventoryID: inventoryID) != nil else { return }
        // Close and consume the visible request before awaiting FFI. A second
        // button press or an old sheet callback has no confirmation to replay.
        relatedTrashConfirmation = nil
        relatedReviewSnapshot = nil
        isMovingRelatedTrash = true
        let token = CancellationToken()
        relatedTrashToken = token
        defer {
            relatedTrashToken = nil
            isMovingRelatedTrash = false
        }
        do {
            let result = try await relatedTrash.execute(
                grantID: snapshot.grantID, confirmationID: confirmation.confirmationId,
                inventoryID: inventoryID, cancelToken: token
            )
            if relatedSubjectID == inventoryID {
                invalidateRelatedScan()
                relatedTrashResult = result
            }
            // The receipt remains truthful even if Settings revoked access
            // while the operation ran; only confirmed moves are counted.
            let summary = String(format: String(localized: "applications.related.trash.resultSummary"),
                                 Int(result.confirmedMovedCount),
                                 result.confirmedMovedLogicalBytes.formattedBytes)
            feedbackEvent = result.terminal == .completed ? .success(summary) : .error(summary)
        } catch {
            await relatedTrash.cancel(confirmationID: confirmation.confirmationId)
            if relatedSubjectID == inventoryID {
                invalidateRelatedScan()
                relatedTrashFailure = true
            }
        }
    }

    private func reviewResult(inventoryID: String) -> FfiApplicationRelatedScanResult? {
        guard let result = relatedScan,
              relatedScanGrantID != nil,
              result.origin == relatedOrigin,
              result.appInventoryId == inventoryID,
              hasRelatedSubject(inventoryID),
              relatedSubjectID == inventoryID else { return nil }
        return result
    }

    func invalidateRelatedScan() {
        // Every executable handle, candidate and selection below is discarded.
        relatedScanToken?.cancel()
        relatedTrashToken?.cancel()
        if let confirmationID = relatedTrashConfirmation?.confirmationId {
            Task { await relatedTrash.cancel(confirmationID: confirmationID) }
        }
        relatedTrashConfirmation = nil
        relatedTrashResult = nil
        relatedTrashFailure = false
        relatedScanGeneration &+= 1
        relatedScanToken = nil
        relatedScanGrantID = nil
        relatedCandidatesByID = [:]
        relatedScan = nil
        relatedScanFailure = nil
        isScanningRelatedData = false
        cancelRelatedReview()
    }

    func invalidateRelatedScanIfGrantMissing(_ validGrantIDs: Set<String>) {
        // A location inside a saved folder ("<grant id>/<path>") lasts as long as that folder's grant.
        if let relatedScanGrantID,
           !validGrantIDs.contains(FolderAccessGrant.splitLocationID(relatedScanGrantID)?.grantID ?? relatedScanGrantID) {
            invalidateRelatedScan()
        }
    }

    private static func relatedFailure(for error: Error) -> RelatedScanFailure {
        if let access = error as? FileAccessError {
            switch access {
            case .denied: return .permissionRequired
            case .staleBookmark: return .staleBookmark
            case .grantNotFound, .unavailable, .volumeUnavailable,
                 .identityChanged, .readOnlyVolume: return .inaccessible
            case .persistenceFailure: return .failed
            }
        }
        if let emerald = error as? EmeraldError {
            switch emerald {
            case .PermissionDenied: return .permissionRequired
            case .InputUnavailable, .NotFound, .IdentityChanged: return .inaccessible
            case .ScanFailed, .CleanupFailed, .InternalError: return .failed
            }
        }
        return .failed
    }

    /// Best-effort fetch of the unused-app bundle ID set. Failure here
    /// is non-fatal — the chip just shows "0" and the `.unused` filter
    /// renders an empty list, which is the right read for a Spotlight
    /// outage. The error is logged for diagnosis but not surfaced as
    /// user-facing feedback because the rest of the panel still works.
    private func loadUnusedBundleIds() async -> (bundleIDs: Set<String>, succeeded: Bool) {
        do {
            let ids = try await engine.unusedAppBundleIds()
            return (Set(ids), true)
        } catch {
            logger.error("unusedAppBundleIds failed: \(error.emeraldUserMessage)")
            return ([], false)
        }
    }

    /// Re-fetch just the installed-app list — used when the user
    /// triggers a manual refresh after a known mutation (e.g. an
    /// uninstall failed mid-batch).
    func reloadApps() async {
        inventoryRequestGeneration &+= 1
        let generation = inventoryRequestGeneration
        isLoading = true
        inventoryState = .loading
        invalidateRelatedScan()
        defer { if generation == inventoryRequestGeneration { isLoading = false } }
        guard let load = await loadInstalledApps(generation: generation) else { return }
        apps = load.apps
        totalApps = load.apps.count
        totalDiskUsage = load.apps.reduce(UInt64(0)) { $0 + $1.size }
        runningBundles = runningApplications.runningBundleIdentifiers()
        inventoryState = load.state
    }

    private func loadInstalledApps(generation: UInt64) async -> (apps: [FfiInstalledApp], state: ApplicationsInventoryState)? {
        do {
            let report = try await engine.scanApplicationInventory()
            guard generation == inventoryRequestGeneration else { return nil }
            inventoryCoverage = report.coverage
            inventoryScanStatus = report.status
            ownerObservations = report.owners
            ownerHistoryState = report.ownerHistoryState
            if let owner = historicalSelection,
               !report.owners.contains(owner) || report.apps.contains(where: { $0.bundleId == owner.bundleId }) {
                historicalSelection = nil
            }
            let state: ApplicationsInventoryState = switch report.status {
            case .completeWithinKnownRoots: .complete
            case .partial: .partial
            case .failed: .failed
            }
            return (report.apps, state)
        } catch {
            guard generation == inventoryRequestGeneration else { return nil }
            inventoryCoverage = []
            ownerObservations = []
            ownerHistoryState = nil
            historicalSelection = nil
            inventoryScanStatus = .failed
            logger.error("scanApplicationInventory failed: \(error.emeraldUserMessage)")
            feedbackEvent = .error(
                String(format: String(localized: "applications.feedback.listFailed"),
                       error.emeraldUserMessage)
            )
            return ([], .failed)
        }
    }

    /// Fetch the dry-run preview for the currently pending single-app
    /// uninstall. View calls this from `.task(id: vm.pendingUninstall?.id)`
    /// so the fetch restarts when the user picks a new app, and is
    /// cancelled if they dismiss before it resolves.
    func loadPendingPreview() async {
        // Preview is captured before the confirmation is presented.
    }

    /// Fan-out preview fetches for every selected bundle, then
    /// aggregate. Concurrency is naturally capped via `TaskGroup`.
    /// Aborts cleanly if the user dismisses the dialog mid-fetch.
    func loadBulkSummary() async {
        // Summary is frozen from the same previews before presentation.
    }

    // MARK: - Single actions

    /// Open Apple's update owner without claiming that any particular app has
    /// an available update. Receipt inventory proves management, not version
    /// availability; Apple performs that check in the App Store UI.
    func openOfficialAppStore() async {
        if await appStoreHandoff.openMacAppStore() {
            feedbackEvent = .success(String(localized: "updater.openAppStore"))
        } else {
            feedbackEvent = .error(
                String(localized: "applications.feedback.appStoreUnavailable")
            )
        }
    }

    /// Hand an update to its official owner. The App Store edition never
    /// installs an application update and never removes the pending row as if
    /// installation had succeeded.
    func runUpdate(_ app: FfiInstalledApp) async {
        guard updatingBundle == nil, uninstallingBundle == nil else { return }
        guard let info = updateIndex[app.bundleId] else { return }
        guard info.availability == .officialHandoffRequired else {
            feedbackEvent = .error(String(localized: "updater.refreshRequired"))
            return
        }

        guard info.updateSource == "Mac App Store" else {
            feedbackEvent = .error(String(localized: "updater.useInAppUpdate"))
            return
        }

        updatingBundle = app.bundleId
        defer { updatingBundle = nil }

        let result = await engine.handoffMacAppStore()
        if result.terminal == .skipped && result.reason == .officialHandoffRequired {
            feedbackEvent = .success(
                String(localized: "updater.openAppStore")
            )
        } else {
            feedbackEvent = .error(
                String(format: String(localized: "applications.feedback.updateFailed"),
                       app.name, result.outcome)
            )
        }
    }

    /// Uninstall one app. On success the row is removed from the list
    /// + update index immediately so the user sees confirmation; on
    /// failure the row stays.
    func runUninstall(_ app: FfiInstalledApp) async {
        guard uninstallingBundle == nil, updatingBundle == nil else { return }
        guard let preview = confirmedUninstallPreview, preview.inventoryId == app.inventoryId else { return }
        confirmedUninstallPreview = nil
        uninstallConfirmationAccepted = false
        uninstallingBundle = app.inventoryId
        pendingUninstall = nil
        pendingPreview = nil
        defer { uninstallingBundle = nil }

        do {
            let result = try await engine.uninstallApp(
                previewToken: preview.capabilityToken,
                removeLeftovers: true
            )
            guard result.appBundleRemoved, result.inventoryId == app.inventoryId else {
                feedbackEvent = .error(
                    String(format: String(localized: "applications.feedback.uninstallIncomplete"), app.name)
                )
                return
            }
            apps.removeAll { $0.inventoryId == result.inventoryId }
            updateIndex.removeValue(forKey: app.bundleId)
            updatesAvailable = updateIndex.count
            totalApps = apps.count
            totalDiskUsage = apps.reduce(UInt64(0)) { $0 + $1.size }
            feedbackEvent = .success(
                String(format: String(localized: "applications.feedback.uninstalled"),
                       result.appName, result.bytesFreed.formattedBytes)
            )
        } catch {
            feedbackEvent = .error(
                String(format: String(localized: "applications.feedback.uninstallFailed"),
                       app.name, error.emeraldUserMessage)
            )
        }
    }

    // MARK: - Bulk actions

    /// Open the App Store once for selected store-managed applications.
    /// Sparkle-managed applications remain visible with an in-app instruction;
    /// no batch installer exists in the App Store edition.
    func runBulkUpdate() async {
        guard !bulkActionRunning else { return }
        let targets = apps
            .filter { selectedBundles.contains($0.inventoryId) }
            .compactMap { app -> (FfiInstalledApp, FfiUpdatableApp)? in
                guard let info = updateIndex[app.bundleId] else { return nil }
                return (app, info)
            }
        guard !targets.isEmpty else { return }

        bulkActionRunning = true
        defer { bulkActionRunning = false }

        if targets.contains(where: { $0.1.updateSource == "Mac App Store" }) {
            let result = await engine.handoffMacAppStore()
            if result.terminal == .skipped && result.reason == .officialHandoffRequired {
                feedbackEvent = .success(String(localized: "updater.openAppStore"))
            } else {
                feedbackEvent = .error(result.outcome)
            }
        } else {
            feedbackEvent = .error(String(localized: "updater.useInAppUpdate"))
        }
    }

    /// Bulk uninstall via the engine's batch path — the engine reports
    /// per-row success/failure so a partial batch still surfaces a
    /// useful summary instead of aborting on the first error.
    func runBulkUninstall() async {
        guard !bulkActionRunning else { return }
        guard let frozen = confirmedBulkUninstall, !frozen.inventoryIds.isEmpty else { return }
        confirmedBulkUninstall = nil
        bulkUninstallConfirmationAccepted = false

        bulkActionRunning = true
        pendingBulkUninstall = false
        pendingBulkSummary = nil
        defer { bulkActionRunning = false }

        do {
            let result = try await engine.uninstallBatch(
                previewTokens: frozen.previewTokens,
                removeLeftovers: true
            )
            let succeededInventoryIds = Set(result.results.compactMap { item in
                item.appBundleRemoved ? item.inventoryId : nil
            })
            let removedBundleIds = apps.compactMap {
                succeededInventoryIds.contains($0.inventoryId) ? $0.bundleId : nil
            }
            apps.removeAll { succeededInventoryIds.contains($0.inventoryId) }
            for bundleId in removedBundleIds { updateIndex.removeValue(forKey: bundleId) }
            selectedBundles.subtract(succeededInventoryIds)
            updatesAvailable = updateIndex.count
            totalApps = apps.count
            totalDiskUsage = apps.reduce(UInt64(0)) { $0 + $1.size }

            let totalFreed = result.totalBytesFreed
            if Int(result.totalFailed) == 0 {
                feedbackEvent = .success(
                    String(format: String(localized: "applications.bulk.uninstallSuccess"),
                           Int(result.totalSucceeded), totalFreed.formattedBytes)
                )
            } else {
                feedbackEvent = .error(
                    String(format: String(localized: "applications.bulk.uninstallPartial"),
                           Int(result.totalSucceeded), Int(result.totalFailed),
                           totalFreed.formattedBytes)
                )
            }

            if selectedBundles.isEmpty { selectionMode = false }
        } catch {
            feedbackEvent = .error(
                String(format: String(localized: "applications.bulk.uninstallFailed"),
                       error.emeraldUserMessage)
            )
        }
    }

    // MARK: - Confirmation message helpers

    /// Single-app confirmation. Two-tier:
    /// - **Without preview**: row's `app.size` estimate (immediate).
    /// - **With preview**: precise `totalSize`, leftover path count,
    ///   and any warnings the engine surfaces (e.g. "App is currently
    ///   running").
    /// The closing line truthfully states that confirmed removal is permanent.
    func singleConfirmMessage(for app: FfiInstalledApp) -> String {
        let permanentLine = String(localized: "applications.confirm.uninstall.permanent")
        if let preview = pendingPreview, preview.inventoryId == app.inventoryId {
            // App bundle counts as one path; leftovers = paths.count - 1.
            let leftoverCount = max(0, preview.paths.count - 1)
            let base = String(
                format: String(localized: "applications.confirm.uninstall.messagePreview"),
                app.name,
                preview.totalSize.formattedBytes,
                leftoverCount
            )
            if preview.warnings.isEmpty {
                return base + "\n\n" + permanentLine
            }
            let warnings = preview.warnings.joined(separator: "\n• ")
            return base
                + "\n\n"
                + String(localized: "applications.confirm.uninstall.warningsHeader")
                + "\n• " + warnings
                + "\n\n" + permanentLine
        }
        // Fallback while the preview is still loading.
        let base = String(
            format: String(localized: "applications.confirm.uninstall.messageFallback"),
            app.name, app.size.formattedBytes
        )
        return base + "\n\n" + permanentLine
    }

    /// Bulk confirmation. Mirrors the single-app two-tier strategy:
    /// app-size sum first, then engine-aggregated totals (including
    /// leftovers) once the parallel preview fetch resolves.
    var bulkConfirmMessage: String {
        let permanentLine = String(localized: "applications.confirm.uninstall.permanent")
        if let summary = pendingBulkSummary {
            let base = String(
                format: String(localized: "applications.bulk.uninstall.messagePreview"),
                summary.appCount,
                summary.leftoverPathCount,
                summary.totalBytes.formattedBytes
            )
            if summary.warningCount > 0 {
                return base
                    + "\n\n"
                    + String(format: String(localized: "applications.bulk.uninstall.warnings"),
                             summary.warningCount)
                    + "\n\n" + permanentLine
            }
            return base + "\n\n" + permanentLine
        }
        // Fallback before previews land — sum of app.size only.
        let fallback = String(
            format: String(localized: "applications.bulk.uninstall.messageFallback"),
            selectedBundles.count, selectedTotalSize.formattedBytes
        )
        return fallback + "\n\n" + permanentLine
    }

}

#if DEBUG
private struct ApplicationsFinderUITestHandoff: ApplicationsFinderHandoffService {
    func reveal(inventoryID: String) async -> FfiStorageItemActionResult {
        FfiStorageItemActionResult(terminal: .dispatched, reason: .notApplicable)
    }
}

@MainActor
private struct ApplicationsRunningUITestProvider: RunningApplicationProviding {
    func runningBundleIdentifiers() -> Set<String> {
        ["com.microsoft.VSCode"]
    }
}

@MainActor
private struct ApplicationsMacAppStoreUITestHandoff: MacAppStoreHandoffProviding {
    func openMacAppStore() async -> Bool { true }
}
#endif
