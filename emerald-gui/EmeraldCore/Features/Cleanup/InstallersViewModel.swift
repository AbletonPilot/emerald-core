import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "Installers")

/// ViewModel powering ``InstallersView``.
///
/// Owns the scan → select → remove flow for installer files (`.dmg` / `.pkg` /
/// `.mpkg`) in `~/Downloads`. The actionable set is installers whose app is
/// **already installed** — redundant clutter that's safe to remove. Safety
/// posture:
///
/// 1. The scan pre-selects **only already-installed** installers. An installer
///    with no matching installed app is left unselected — the user may still
///    need it.
/// 2. Removal uses the core permanent policy behind explicit confirmation.
@MainActor
final class InstallersViewModel: ObservableObject {

    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case cleaning
        case completed(bytesFreed: UInt64, itemsCleaned: UInt32)
        case error(String)
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var scanResult: FfiInstallersResult?
    @Published var selectedPaths: Set<String> = []
    @Published var showConfirmation: Bool = false
    /// Per-item "<path>: <reason>" failures from the last cleanup.
    @Published var cleanErrors: [String] = []

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol
    private let deletionPolicy: FfiDeletionPolicy

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
        self.deletionPolicy = engine.deletionPolicy(feature: .installersClean)
    }

    var showsTrashSelector: Bool {
        deletionPolicy.allowedModes.count > 1 && deletionPolicy.allowedModes.contains(.trash)
    }

    var confirmationMessage: String {
        var message = String(
            format: String(localized: "installers.confirm.message"),
            selectedCount,
            selectedBytesTotal.formattedBytes
        )
        if selectionIncludesNotInstalled {
            message += "\n\n" + String(localized: "installers.confirm.notInstalledWarning")
        }
        return message
    }

    var confirmationTitle: String {
        String(localized: "installers.confirm.title")
    }

    var confirmationActionTitle: String {
        String(localized: "installers.confirm.clean")
    }

    var cleanupActionTitle: String {
        String(localized: "installers.clean")
    }

    var cleaningMessage: String {
        String(localized: "installers.status.cleaning")
    }

    func completedMessage(bytesFreed: UInt64) -> String {
        String(
            format: String(localized: "installers.status.completed"),
            bytesFreed.formattedBytes
        )
    }

    var failedCleanupMessage: String? {
        guard !cleanErrors.isEmpty else { return nil }
        return String(
            format: String(localized: "installers.completed.failed"),
            cleanErrors.count
        )
    }

    // MARK: - Derived data

    var items: [FfiInstallerItem] { scanResult?.items ?? [] }
    var reclaimableSize: UInt64 { scanResult?.reclaimableSize ?? 0 }
    var isEmpty: Bool { items.isEmpty }

    /// Paths of installers whose app is already installed — the safe set.
    private var installedPaths: [String] {
        items.filter { $0.matchedApp != nil }.map(\.path)
    }

    var alreadyInstalledCount: Int { installedPaths.count }

    func isAlreadyInstalled(_ item: FfiInstallerItem) -> Bool { item.matchedApp != nil }

    // MARK: - Selection

    func isSelected(_ path: String) -> Bool { selectedPaths.contains(path) }

    func toggleSelection(path: String) {
        if selectedPaths.contains(path) {
            selectedPaths.remove(path)
        } else {
            selectedPaths.insert(path)
        }
    }

    /// Select the safe set: every already-installed installer (never the
    /// not-found ones, which the user may still need).
    func selectAllInstalled() {
        selectedPaths = Set(installedPaths)
    }

    func clearSelection() {
        selectedPaths.removeAll()
    }

    var hasSelection: Bool { !selectedPaths.isEmpty }

    /// Whether every already-installed installer is currently selected (drives
    /// the select-all / deselect-all toggle).
    var allInstalledSelected: Bool {
        let installed = installedPaths
        return !installed.isEmpty && installed.allSatisfy { selectedPaths.contains($0) }
    }

    var selectedCount: Int { selectedPaths.count }

    var selectedBytesTotal: UInt64 {
        var total: UInt64 = 0
        for item in items where selectedPaths.contains(item.path) {
            total += item.size
        }
        return total
    }

    /// True when the selection includes an installer whose app was NOT found
    /// installed — used to escalate the confirmation wording.
    var selectionIncludesNotInstalled: Bool {
        items.contains { selectedPaths.contains($0.path) && $0.matchedApp == nil }
    }

    // MARK: - Confirmation routing

    func requestClean() {
        guard hasSelection else { return }
        showConfirmation = true
    }

    func restartFlow() {
        scanResult = nil
        selectedPaths.removeAll()
        cleanErrors = []
        flowState = .idle
    }

    // MARK: - Scan

    func startScan() async {
        flowState = .scanning
        cleanErrors = []
        do {
            let result = try await engine.scanInstallers()
            scanResult = result
            // Pre-select only the already-installed (safe) set.
            selectedPaths = Set(result.items.filter { $0.matchedApp != nil }.map(\.path))
            flowState = .loaded
        } catch {
            logger.error("scanInstallers failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    // MARK: - Cleanup

    func executeCleanup() async {
        // Re-entrancy guard: a re-fired confirmation must not launch a second
        // concurrent delete pass.
        guard flowState != .cleaning else { return }
        flowState = .cleaning
        let paths = Array(selectedPaths)
        do {
            let result = try await engine.cleanInstallers(paths: paths, dryRun: false)
            cleanErrors = result.errors
            flowState = .completed(
                bytesFreed: result.bytesFreed,
                itemsCleaned: result.itemsCleaned
            )
        } catch {
            logger.error("cleanInstallers failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }
}
