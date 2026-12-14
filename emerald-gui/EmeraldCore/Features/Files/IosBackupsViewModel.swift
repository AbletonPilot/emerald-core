import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "IosBackups")

/// ViewModel powering ``IosBackupsView``.
///
/// Owns the scan → select → remove flow for local iOS/iPadOS device backups
/// under `~/Library/Application Support/MobileSync/Backup`. These are among the
/// largest reclaimable items on a Mac that has ever synced an iPhone/iPad, but —
/// unlike a regenerable cache — a backup is **irreplaceable**, so the safety
/// posture is deliberately conservative:
///
/// 1. The scan pre-selects **nothing**. The user opts in to every deletion.
/// 2. Backups are grouped by device, and the **newest backup per device** is
///    flagged as a protected restore point. The bulk "select stale" action
///    never touches it — only manual selection can.
/// 3. Removal uses the core-owned reviewed mode and is gated behind a
///    confirmation whose wording escalates for a protected latest backup.
@MainActor
final class IosBackupsViewModel: ObservableObject {

    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case cleaning
        case completed(bytesFreed: UInt64, itemsCleaned: UInt32)
        case error(String)
    }

    /// Backups that share a stable metadata identity, newest first.
    struct DeviceGroup: Identifiable {
        let id: String
        let name: String
        let backups: [FfiIosBackup]

        var totalSize: UInt64 { backups.reduce(0) { $0 + $1.size } }

        /// Path of the newest backup in this group — the recommended-keep
        /// restore point. `nil` only if no backup carries a date.
        var latestPath: String? {
            backups.max(by: { ($0.lastBackupUnix ?? 0) < ($1.lastBackupUnix ?? 0) })?.path
        }
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var scanResult: FfiIosBackupResult?
    @Published var selectedPaths: Set<String> = []
    @Published var showConfirmation: Bool = false
    @Published var deletionMode: FfiDeletionMode
    @Published var cleanupResult: FfiCleanupResult?

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol
    private let deletionPresentation: DeletionPolicyPresentation

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
        let presentation = DeletionPolicyPresentation(policy: engine.deletionPolicy(feature: .iosBackupsClean))
        self.deletionPresentation = presentation
        self.deletionMode = presentation.defaultMode
    }

    var availableDeletionModes: [FfiDeletionMode] { deletionPresentation.availableModes }
    var showsDeletionModeSelector: Bool { deletionPresentation.showsModeSelector }
    var deletionModeTitle: String { deletionPresentation.title(for: deletionMode) }
    var deletionModeWarning: String { deletionPresentation.warning(for: deletionMode) }
    var deletionModeIcon: String { deletionPresentation.icon(for: deletionMode) }

    // MARK: - Derived data

    var items: [FfiIosBackup] { scanResult?.items ?? [] }

    /// Backups grouped by stable device identity, largest group first. An item
    /// without identity gets its own fail-safe group and cannot become stale
    /// merely because another ambiguous item is newer.
    var deviceGroups: [DeviceGroup] {
        let unknown = String(localized: "iosbackups.unknownDevice")
        let grouped = Dictionary(grouping: items) { item in
            guard let id = item.deviceId?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !id.isEmpty else { return "ambiguous:\(item.path)" }
            return "stable:\(id)"
        }
        return grouped
            .map { identity, backups in
                DeviceGroup(
                    id: identity,
                    name: backups.first?.deviceName ?? unknown,
                    backups: backups.sorted { ($0.lastBackupUnix ?? 0) > ($1.lastBackupUnix ?? 0) }
                )
            }
            .sorted { $0.totalSize > $1.totalSize }
    }

    /// The newest backup of every device — the restore points we recommend
    /// keeping. The bulk select action excludes these.
    var protectedPaths: Set<String> {
        Set(deviceGroups.compactMap(\.latestPath))
    }

    func isProtected(_ path: String) -> Bool { protectedPaths.contains(path) }

    /// Backups eligible for the safe bulk action: everything except each
    /// device's newest backup.
    var stalePaths: [String] {
        let protectedSet = protectedPaths
        return items.map(\.path).filter { !protectedSet.contains($0) }
    }

    // MARK: - Selection

    func toggleSelection(path: String) {
        if selectedPaths.contains(path) {
            selectedPaths.remove(path)
        } else {
            selectedPaths.insert(path)
        }
    }

    /// Select every *stale* backup (all but each device's newest). The safe
    /// bulk action — it never selects a protected restore point.
    func selectAllStale() {
        selectedPaths = Set(stalePaths)
    }

    func clearSelection() {
        selectedPaths.removeAll()
        cleanupResult = nil
    }

    var hasSelection: Bool { !selectedPaths.isEmpty }

    /// Whether every stale backup is currently selected (drives the
    /// select-all / deselect-all toggle label).
    var allStaleSelected: Bool {
        let stale = stalePaths
        return !stale.isEmpty && stale.allSatisfy { selectedPaths.contains($0) }
    }

    /// True when the selection includes a device's newest backup — used to
    /// escalate the confirmation wording.
    var selectionIncludesProtected: Bool {
        !selectedPaths.isDisjoint(with: protectedPaths)
    }

    /// Total bytes across the currently-selected backups.
    var selectedBytesTotal: UInt64 {
        var total: UInt64 = 0
        for item in items where selectedPaths.contains(item.path) {
            total += item.size
        }
        return total
    }

    // MARK: - Confirmation routing

    func requestClean() {
        guard hasSelection else { return }
        showConfirmation = true
    }

    /// "Scan Again" from the completed/error screens.
    func restartFlow() {
        scanResult = nil
        selectedPaths.removeAll()
        flowState = .idle
    }

    // MARK: - Scan

    func startScan() async {
        flowState = .scanning
        do {
            let result = try await engine.scanIosBackups()
            scanResult = result
            // Pre-select nothing: a backup is irreplaceable, so every deletion
            // is an explicit opt-in.
            selectedPaths = []
            flowState = .loaded
        } catch {
            logger.error("scanIosBackups failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    // MARK: - Cleanup

    func executeCleanup() async {
        flowState = .cleaning
        let displayed = Set(items.map(\.path))
        let paths = Array(selectedPaths.intersection(displayed))
        guard !paths.isEmpty,
              let options = deletionPresentation.options(for: deletionMode) else {
            flowState = .error(String(localized: "deletionMode.rescanRequired"))
            return
        }
        do {
            let result = try await engine.cleanup(filePaths: paths, options: options, feature: .iosBackupsClean)
            cleanupResult = result
            flowState = .completed(
                bytesFreed: result.bytesFreed,
                itemsCleaned: UInt32(clamping: result.filesDeleted)
            )
        } catch {
            logger.error("cleanup failed: \(error.emeraldUserMessage)")
            flowState = .error(DeletionPolicyPresentation.rescanRequiredMessage)
        }
    }
}
