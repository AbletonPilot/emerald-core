import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "Screenshots")

/// ViewModel powering ``ScreenshotsView``.
///
/// Owns the scan → select → remove flow for macOS screenshots on the Desktop
/// (and the configured capture location). Unlike an irreplaceable iOS backup, a
/// screenshot is recoverable clutter, so the posture is the standard cleanup
/// one: the scan **pre-selects everything**, the user deselects anything worth
/// keeping, and removal routes to the **Trash** (recoverable) behind a
/// confirmation dialog.
@MainActor
final class ScreenshotsViewModel: ObservableObject {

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
    @Published var scanResult: FfiScreenshotsResult?
    @Published var selectedPaths: Set<String> = []
    @Published var showConfirmation: Bool = false
    /// Per-item "<path>: <reason>" failures from the last cleanup. Non-empty
    /// when some screenshots could not be moved — surfaced in the completed view
    /// so a partial failure is never shown as a clean success.
    @Published var cleanErrors: [String] = []
    @Published var deletionMode: FfiDeletionMode
    @Published var cleanupResult: FfiCleanupResult?

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol
    private let deletionPresentation: DeletionPolicyPresentation

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
        let presentation = DeletionPolicyPresentation(policy: engine.deletionPolicy(feature: .screenshotsClean))
        self.deletionPresentation = presentation
        self.deletionMode = presentation.defaultMode
    }

    var availableDeletionModes: [FfiDeletionMode] { deletionPresentation.availableModes }
    var showsDeletionModeSelector: Bool { deletionPresentation.showsModeSelector }
    var deletionModeTitle: String { deletionPresentation.title(for: deletionMode) }
    var deletionModeWarning: String { deletionPresentation.warning(for: deletionMode) }
    var deletionModeIcon: String { deletionPresentation.icon(for: deletionMode) }

    // MARK: - Derived data

    var items: [FfiScreenshotItem] { scanResult?.items ?? [] }
    var totalSize: UInt64 { scanResult?.totalSize ?? 0 }
    var isEmpty: Bool { items.isEmpty }

    // MARK: - Selection

    func isSelected(_ path: String) -> Bool { selectedPaths.contains(path) }

    func toggleSelection(path: String) {
        if selectedPaths.contains(path) {
            selectedPaths.remove(path)
        } else {
            selectedPaths.insert(path)
        }
    }

    func selectAll() {
        selectedPaths = Set(items.map(\.path))
    }

    func clearSelection() {
        selectedPaths.removeAll()
    }

    var hasSelection: Bool { !selectedPaths.isEmpty }

    /// Whether every screenshot is selected (drives the select-all/none toggle).
    var allSelected: Bool {
        !items.isEmpty && items.allSatisfy { selectedPaths.contains($0.path) }
    }

    var selectedCount: Int { selectedPaths.count }

    /// Total bytes across the currently-selected screenshots.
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
        cleanErrors = []
        cleanupResult = nil
        flowState = .idle
    }

    // MARK: - Scan

    func startScan() async {
        flowState = .scanning
        cleanErrors = []
        do {
            let result = try await engine.scanScreenshots()
            scanResult = result
            selectedPaths = []
            flowState = .loaded
        } catch {
            logger.error("scanScreenshots failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    // MARK: - Cleanup

    func executeCleanup() async {
        // Re-entrancy guard: the confirmation dialog can be re-triggered before
        // the first cleanup starts. The first call flips to `.cleaning`
        // synchronously (before the FFI await), so a second concurrent call
        // short-circuits here — preventing a double-delete race.
        guard flowState != .cleaning else { return }
        flowState = .cleaning
        let displayed = Set(items.map(\.path))
        let paths = Array(selectedPaths.intersection(displayed))
        guard !paths.isEmpty,
              let options = deletionPresentation.options(for: deletionMode) else {
            flowState = .error(String(localized: "deletionMode.rescanRequired"))
            return
        }
        do {
            let result = try await engine.cleanup(filePaths: paths, options: options, feature: .screenshotsClean)
            cleanupResult = result
            cleanErrors = result.errors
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
