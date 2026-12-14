import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "AppReset")

/// ViewModel powering ``AppResetSheet``.
///
/// Owns the scan → select tiers → reset flow that restores one installed app
/// to its first-launch state. Unlike an uninstall, the `.app` bundle is kept;
/// only the app's *support state* is trashed, grouped into safety tiers:
/// caches / saved state / logs (safe, regenerated on next launch) and
/// preferences / user data (opt-in — resets settings or may remove documents).
///
/// Selection is **tier-level**, matching the backend contract: the engine
/// freezes exact paths in an opaque preview and consumes only the confirmed
/// tier subset. The scan
/// pre-selects only the safe tiers; the user opts into the rest deliberately.
/// Every confirmed removal is permanent and cannot be recovered from Trash.
@MainActor
final class AppResetViewModel: ObservableObject {

    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case resetting
        case completed(bytesFreed: UInt64, itemsCleaned: UInt32)
        case error(String)
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var scanResult: FfiAppResetPreview?
    @Published var selectedCategories: Set<String> = []
    @Published var showConfirmation: Bool = false

    // MARK: - Engine + target

    private let engine: any EmeraldServiceProtocol
    private struct FrozenConfirmation {
        let token: String
        let categories: [String]
        let itemCount: Int
        let bytes: UInt64
        let includesSensitive: Bool
    }
    private var frozenConfirmation: FrozenConfirmation?
    private var confirmationAccepted = false
    private(set) var bundleId: String = ""
    private(set) var appName: String = ""

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Derived data

    var categories: [FfiResetCategory] { scanResult?.categories ?? [] }
    var warnings: [String] { scanResult?.warnings ?? [] }

    /// Total number of resettable items across all tiers.
    var totalItemCount: Int { categories.reduce(0) { $0 + $1.items.count } }

    func category(withId id: String) -> FfiResetCategory? {
        categories.first { $0.id == id }
    }

    // MARK: - Tier-level selection

    func isCategorySelected(_ id: String) -> Bool { selectedCategories.contains(id) }

    func toggleCategory(_ id: String) {
        if selectedCategories.contains(id) {
            selectedCategories.remove(id)
        } else {
            selectedCategories.insert(id)
        }
    }

    var allSelected: Bool {
        !categories.isEmpty && categories.allSatisfy { selectedCategories.contains($0.id) }
    }

    func selectAll() {
        selectedCategories = Set(categories.map(\.id))
    }

    func clearSelection() {
        selectedCategories.removeAll()
    }

    var hasSelection: Bool { !selectedCategories.isEmpty }

    /// True when an opt-in (non-safe) tier — preferences or user data — is
    /// selected. Drives the stronger confirmation copy.
    var selectionIncludesSensitive: Bool {
        categories.contains { !$0.isSafeDefault && selectedCategories.contains($0.id) }
    }

    /// Total bytes across the currently-selected tiers.
    var selectedBytesTotal: UInt64 {
        categories
            .filter { selectedCategories.contains($0.id) }
            .reduce(0) { $0 + $1.totalSize }
    }

    /// Number of items contained in the selected tiers.
    var selectedItemCount: Int {
        categories
            .filter { selectedCategories.contains($0.id) }
            .reduce(0) { $0 + $1.items.count }
    }
    var confirmationItemCount: Int { frozenConfirmation?.itemCount ?? 0 }
    var confirmationBytesTotal: UInt64 { frozenConfirmation?.bytes ?? 0 }
    var confirmationIncludesSensitive: Bool { frozenConfirmation?.includesSensitive ?? false }

    // MARK: - Confirmation routing

    func requestReset() {
        guard hasSelection, let preview = scanResult else { return }
        frozenConfirmation = FrozenConfirmation(
            token: preview.capabilityToken,
            categories: selectedCategories.sorted(),
            itemCount: selectedItemCount,
            bytes: selectedBytesTotal,
            includesSensitive: selectionIncludesSensitive
        )
        confirmationAccepted = false
        showConfirmation = true
    }

    func confirmationWillExecute() {
        confirmationAccepted = true
    }

    @discardableResult
    func confirmationPresentationChanged(_ presented: Bool) -> Task<Void, Never>? {
        showConfirmation = presented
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

    func cancelConfirmation() async {
        if let token = clearDismissedConfirmation() {
            _ = await engine.revokeAppLifecyclePreview(token: token)
        }
    }

    private func clearDismissedConfirmation() -> String? {
        let token = frozenConfirmation?.token ?? scanResult?.capabilityToken
        frozenConfirmation = nil
        confirmationAccepted = false
        showConfirmation = false
        scanResult = nil
        selectedCategories.removeAll()
        flowState = .idle
        return token
    }

    func restartFlow() {
        scanResult = nil
        selectedCategories.removeAll()
        frozenConfirmation = nil
        confirmationAccepted = false
        flowState = .idle
    }

    // MARK: - Scan

    func startScan(bundleId: String, appName: String) async {
        self.bundleId = bundleId
        self.appName = appName
        flowState = .scanning
        do {
            let result = try await engine.scanAppReset(bundleId: bundleId)
            scanResult = result
            // Pre-select only the safe tiers; preferences / user data are opt-in.
            selectedCategories = Set(result.categories.filter(\.isSafeDefault).map(\.id))
            flowState = .loaded
        } catch {
            logger.error("scanAppReset failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    // MARK: - Reset

    func executeReset() async {
        guard let frozen = frozenConfirmation else { return }
        frozenConfirmation = nil
        showConfirmation = false
        flowState = .resetting
        do {
            let result = try await engine.executeAppReset(
                previewToken: frozen.token,
                categoryIds: frozen.categories,
                dryRun: false
            )
            scanResult = nil
            selectedCategories.removeAll()
            flowState = .completed(
                bytesFreed: result.bytesFreed,
                itemsCleaned: result.itemsCleaned
            )
        } catch {
            logger.error("executeAppReset failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
            scanResult = nil
            selectedCategories.removeAll()
        }
    }
}
