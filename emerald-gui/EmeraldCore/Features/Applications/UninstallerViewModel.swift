import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "Uninstaller")

/// ViewModel powering ``UninstallerView``.
///
/// Owns the scan-list-uninstall flow: load installed apps,
/// search/sort the list, request a confirmation dialog, perform the
/// uninstall, and surface a success banner. The View is reduced to
/// layout + bindings.
///
/// `FlowState` and `SortOrder` move with the state machine into the
/// VM — the View used to host them as nested types, but unit tests
/// need them callable from non-MainActor contexts and from a stable
/// type that doesn't change identity when the View struct does.
@MainActor
final class UninstallerViewModel: ObservableObject {

    /// Phases the screen walks through. Four cases — there is no
    /// "uninstalling" state because uninstalls happen in-place
    /// (``uninstallInProgress`` carries the per-row spinner state).
    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case error
    }

    /// Sort options exposed in the toolbar Picker. A nested value type,
    /// so it doesn't inherit the class's `@MainActor` isolation — tests
    /// read `.allCases` etc. off the main actor.
    enum SortOrder: String, CaseIterable, Identifiable {
        case sizeDescending = "Largest First"
        case sizeAscending = "Smallest First"
        case nameAscending = "Name A→Z"
        case nameDescending = "Name Z→A"

        public var id: String { rawValue }
        public var label: String { rawValue }

        /// Localized label for the sort UI; `label`/rawValue stay verbatim for
        /// the value-contract tests and as the stable id.
        public var displayName: String {
            switch self {
            case .sizeDescending: return String(localized: "uninstaller.sort.sizeDescending")
            case .sizeAscending:  return String(localized: "uninstaller.sort.sizeAscending")
            case .nameAscending:  return String(localized: "uninstaller.sort.nameAscending")
            case .nameDescending: return String(localized: "uninstaller.sort.nameDescending")
            }
        }
        public var icon: String {
            switch self {
            case .sizeDescending: return "arrow.down.circle.fill"
            case .sizeAscending:  return "arrow.up.circle.fill"
            case .nameAscending:  return "textformat.abc"
            case .nameDescending: return "textformat.abc"
            }
        }
    }

    /// Filter chips above the app list. `vendor` switches the list into
    /// vendor-grouped sections; the rest are flat predicate filters that hide
    /// non-matching rows. A nested value type, so tests reach `.allCases`
    /// off the main actor.
    enum AppFilter: String, CaseIterable, Identifiable {
        case all
        case vendor
        case unused
        case unsigned
        case appStore

        public var id: String { rawValue }

        /// Localized-string key for the chip label.
        public var labelKey: String {
            switch self {
            case .all: return "uninstaller.filter.all"
            case .vendor: return "uninstaller.filter.vendor"
            case .unused: return "uninstaller.filter.unused"
            case .unsigned: return "uninstaller.filter.unsigned"
            case .appStore: return "uninstaller.filter.appstore"
            }
        }

        public var icon: String {
            switch self {
            case .all: return "square.grid.2x2"
            case .vendor: return "building.2"
            case .unused: return "hourglass"
            case .unsigned: return "exclamationmark.shield"
            case .appStore: return "bag"
            }
        }
    }

    /// One vendor's apps, for the `.vendor` filter's grouped layout.
    struct VendorGroup: Identifiable {
        /// Display vendor name; empty string means "could not resolve".
        let vendor: String
        let apps: [FfiInstalledApp]
        var id: String { vendor.isEmpty ? "∅unknown" : vendor }
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var apps: [FfiInstalledApp] = []
    @Published var searchText: String = ""
    @Published var sortOrder: SortOrder = .sizeDescending
    @Published var activeFilter: AppFilter = .all
    /// Classification keyed by bundle ID, loaded lazily after the app list.
    /// Empty until `classifyApps` returns; filters degrade to "no match"
    /// rather than blocking the list on a slower `codesign` sweep.
    @Published var classifications: [String: FfiAppClassification] = [:]
    @Published var classificationsLoading: Bool = false
    @Published var errorMessage: String?
    @Published var appToUninstall: FfiInstalledApp?
    @Published var showConfirmDialog: Bool = false
    @Published var removeLeftovers: Bool = true
    /// Exact inventory ID of the row whose uninstall is in flight.
    @Published var uninstallInProgress: String?
    @Published var lastUninstallResult: FfiUninstallResult?
    @Published var showResultBanner: Bool = false

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol
    private var confirmedPreview: FfiUninstallPreview?
    private var confirmationAccepted = false

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Confirmation routing

    /// Open the per-row uninstall confirmation dialog.
    func requestUninstall(_ app: FfiInstalledApp) async {
        do {
            let preview = try await engine.previewUninstall(inventoryId: app.inventoryId)
            appToUninstall = app
            confirmedPreview = preview
            confirmationAccepted = false
            showConfirmDialog = true
        } catch {
            errorMessage = error.emeraldUserMessage
        }
    }

    /// User tapped Cancel on the dialog — drop the pending app so
    /// the next confirmation starts clean.
    func cancelConfirmation() async {
        if let token = clearDismissedConfirmation() {
            _ = await engine.revokeAppLifecyclePreview(token: token)
        }
    }

    func confirmationWillExecute() {
        confirmationAccepted = true
    }

    @discardableResult
    func confirmationPresentationChanged(_ presented: Bool) -> Task<Void, Never>? {
        showConfirmDialog = presented
        guard !presented else { return nil }
        if confirmationAccepted {
            confirmationAccepted = false
            return nil
        }
        return dismissConfirmation()
    }

    @discardableResult
    func dismissConfirmation() -> Task<Void, Never>? {
        guard let token = clearDismissedConfirmation() else { return nil }
        return Task { [engine] in _ = await engine.revokeAppLifecyclePreview(token: token) }
    }

    private func clearDismissedConfirmation() -> String? {
        let token = confirmedPreview?.capabilityToken
        appToUninstall = nil
        confirmedPreview = nil
        confirmationAccepted = false
        showConfirmDialog = false
        return token
    }

    /// "Dismiss" tap on the post-uninstall success banner.
    func dismissResultBanner() {
        showResultBanner = false
        lastUninstallResult = nil
    }

    /// "Try Again" tap on the error state.
    func dismissError() {
        errorMessage = nil
        flowState = .idle
    }

    // MARK: - Scan

    /// Pull the installed-app list from the engine and sort it
    /// largest-first so the heavy hitters surface immediately.
    ///
    /// Classification (vendor / signature / last-used) loads in a second pass
    /// after the list is on screen — it runs a `codesign` per app and must not
    /// hold the list hostage. A classification failure is non-fatal.
    func loadApps() async {
        flowState = .scanning
        errorMessage = nil
        classifications = [:]
        do {
            let installed = try await engine.listInstalledApps()
            apps = installed.sorted { $0.size > $1.size }
            flowState = .loaded
        } catch {
            logger.error("listInstalledApps failed: \(error.emeraldUserMessage)")
            errorMessage = error.emeraldUserMessage
            flowState = .error
            return
        }
        await loadClassifications()
    }

    /// Second-pass enrichment for the filters. Best-effort: on failure the map
    /// stays empty and the Unused/Unsigned filters simply match nothing.
    func loadClassifications() async {
        classificationsLoading = true
        defer { classificationsLoading = false }
        do {
            let list = try await engine.classifyApps()
            classifications = Dictionary(list.map { ($0.bundleId, $0) }) { first, _ in first }
        } catch {
            logger.error("classifyApps failed: \(error.emeraldUserMessage)")
        }
    }

    // MARK: - Filtering & grouping

    /// Classification for `app`, if the enrichment pass has resolved it.
    func classification(for app: FfiInstalledApp) -> FfiAppClassification? {
        classifications[app.bundleId]
    }

    /// Display vendor for `app`; empty string when unresolved.
    func vendorName(for app: FfiInstalledApp) -> String {
        classification(for: app)?.vendor ?? ""
    }

    private func matches(_ app: FfiInstalledApp, _ filter: AppFilter) -> Bool {
        switch filter {
        case .all, .vendor: return true
        case .unused: return classification(for: app)?.isUnused ?? false
        case .unsigned: return classification(for: app)?.isUntrusted ?? false
        case .appStore: return app.isAppStore
        }
    }

    private func passesSearch(_ app: FfiInstalledApp) -> Bool {
        guard !searchText.isEmpty else { return true }
        let query = searchText.lowercased()
        return app.name.lowercased().contains(query)
            || app.bundleId.lowercased().contains(query)
    }

    private func sortApps(_ items: [FfiInstalledApp]) -> [FfiInstalledApp] {
        switch sortOrder {
        case .sizeDescending:
            return items.sorted { $0.size > $1.size }
        case .sizeAscending:
            return items.sorted { $0.size < $1.size }
        case .nameAscending:
            return items.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
        case .nameDescending:
            return items.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedDescending }
        }
    }

    /// Flat list after search + active filter + sort. The View renders this for
    /// every filter except `.vendor`.
    var visibleApps: [FfiInstalledApp] {
        sortApps(apps.filter { passesSearch($0) && matches($0, activeFilter) })
    }

    /// Vendor-grouped sections for the `.vendor` filter. Each section is sorted
    /// by the active sort order; sections are alphabetical with the unresolved
    /// ("") group sunk to the bottom.
    var vendorGroups: [VendorGroup] {
        let visible = apps.filter { passesSearch($0) }
        let grouped = Dictionary(grouping: visible) { vendorName(for: $0) }
        return grouped
            .map { VendorGroup(vendor: $0.key, apps: sortApps($0.value)) }
            .sorted { lhs, rhs in
                if lhs.vendor.isEmpty != rhs.vendor.isEmpty {
                    return !lhs.vendor.isEmpty
                }
                return lhs.vendor.localizedCaseInsensitiveCompare(rhs.vendor) == .orderedAscending
            }
    }

    /// Number of apps a filter would surface — drives the chip count badges.
    func count(for filter: AppFilter) -> Int {
        apps.filter { matches($0, filter) }.count
    }

    // MARK: - Uninstall

    /// Uninstall the app captured by the dialog. Reentrancy-guarded
    /// — `uninstallInProgress` is set to the bundle ID for the
    /// duration so a second tap on a different row's button is
    /// dropped on the floor.
    func performUninstall(_ app: FfiInstalledApp, removeLeftovers: Bool) async {
        guard uninstallInProgress == nil else { return }
        guard let preview = confirmedPreview, preview.inventoryId == app.inventoryId else { return }
        confirmedPreview = nil
        uninstallInProgress = app.inventoryId
        do {
            let result = try await engine.uninstallApp(
                previewToken: preview.capabilityToken,
                removeLeftovers: removeLeftovers
            )
            if result.appBundleRemoved, result.inventoryId == app.inventoryId {
                apps.removeAll { $0.inventoryId == result.inventoryId }
                lastUninstallResult = result
                showResultBanner = true
            } else {
                errorMessage = String(
                    format: String(localized: "uninstaller.error.uninstallIncomplete"), app.name
                )
            }
        } catch {
            logger.error("uninstallApp failed for \(app.bundleId): \(error.emeraldUserMessage)")
            errorMessage = String(format: String(localized: "uninstaller.error.uninstallFailed"), app.name, error.emeraldUserMessage)
        }
        uninstallInProgress = nil
        appToUninstall = nil
    }
}
