import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "PrivacyTraces")

/// ViewModel powering ``PrivacyTracesView``.
///
/// Owns the scan → select → remove flow for non-browser privacy traces:
/// macOS recent-items shared file lists, the Messages preview cache, and
/// chat-app (Slack/Discord) caches. Every category is regenerable metadata or
/// cache, so all are safe under the fixed permanent policy — the scan therefore
/// pre-selects everything for a one-gesture clear, and the user can
/// deselect any category they want to keep. The backend re-validates each path
/// before removing it, so the View only ever passes back paths the scanner
/// itself surfaced.
@MainActor
final class PrivacyTracesViewModel: ObservableObject {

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
    @Published var scanResult: FfiPrivacyTraceResult?
    @Published var selectedPaths: Set<String> = []
    @Published var showConfirmation: Bool = false

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol
    private let deletionPolicy: FfiDeletionPolicy

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
        self.deletionPolicy = engine.deletionPolicy(feature: .privacyTracesClean)
    }

    // MARK: - Derived data

    var categories: [FfiPrivacyTraceCategory] { scanResult?.categories ?? [] }

    /// Every trace item across all categories.
    private var allItems: [FfiPrivacyTraceItem] { categories.flatMap(\.items) }

    /// Total number of trace items surfaced.
    var totalItemCount: Int { allItems.count }

    // MARK: - Category-level selection

    func isCategorySelected(_ category: FfiPrivacyTraceCategory) -> Bool {
        let paths = category.items.map(\.path)
        return !paths.isEmpty && paths.allSatisfy { selectedPaths.contains($0) }
    }

    /// True when some — but not all — of a category's items are selected.
    func isCategoryPartiallySelected(_ category: FfiPrivacyTraceCategory) -> Bool {
        let selectedCount = category.items.filter { selectedPaths.contains($0.path) }.count
        return selectedCount > 0 && selectedCount < category.items.count
    }

    func toggleCategory(_ category: FfiPrivacyTraceCategory) {
        let paths = category.items.map(\.path)
        if isCategorySelected(category) {
            paths.forEach { selectedPaths.remove($0) }
        } else {
            paths.forEach { selectedPaths.insert($0) }
        }
    }

    func toggleItem(path: String) {
        if selectedPaths.contains(path) {
            selectedPaths.remove(path)
        } else {
            selectedPaths.insert(path)
        }
    }

    var allSelected: Bool {
        !categories.isEmpty && categories.allSatisfy { isCategorySelected($0) }
    }

    func selectAll() {
        selectedPaths = Set(allItems.map(\.path))
    }

    func clearSelection() {
        selectedPaths.removeAll()
    }

    var hasSelection: Bool { !selectedPaths.isEmpty }

    /// Total bytes across the currently-selected items.
    var selectedBytesTotal: UInt64 {
        var total: UInt64 = 0
        for item in allItems where selectedPaths.contains(item.path) {
            total += item.size
        }
        return total
    }

    var showsTrashSelector: Bool {
        deletionPolicy.allowedModes.count > 1 && deletionPolicy.allowedModes.contains(.trash)
    }

    var confirmationMessage: String {
        String(localized: "privacytraces.confirm.message")
    }

    var cleanupActionTitle: String {
        String(localized: "privacytraces.clean")
    }

    var cleaningMessage: String {
        String(localized: "privacytraces.status.cleaning")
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
            let result = try await engine.scanPrivacyTraces()
            scanResult = result
            // Pre-select everything: each category is regenerable under the
            // fixed permanent policy.
            selectedPaths = Set(result.categories.flatMap { $0.items.map(\.path) })
            flowState = .loaded
        } catch {
            logger.error("scanPrivacyTraces failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    // MARK: - Cleanup

    func executeCleanup() async {
        flowState = .cleaning
        let paths = Array(selectedPaths)
        do {
            let result = try await engine.cleanPrivacyTraces(paths: paths, dryRun: false)
            flowState = .completed(
                bytesFreed: result.bytesFreed,
                itemsCleaned: result.itemsCleaned
            )
        } catch {
            logger.error("cleanPrivacyTraces failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }
}
