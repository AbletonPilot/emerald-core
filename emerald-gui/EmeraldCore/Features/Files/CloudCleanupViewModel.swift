import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "CloudCleanup")

/// ViewModel powering ``CloudCleanupView``.
///
/// Owns provider scan / per-provider expansion / large-vs-old tab /
/// iCloud-only selection / eviction confirmation routing. Only iCloud
/// Drive supports eviction (`brctl evict`); other providers are
/// scan-only — the VM enforces that invariant so a misclick on a
/// Google Drive row can never reach the engine.
@MainActor
final class CloudCleanupViewModel: ObservableObject {

    /// Six-state machine matching the other batch-cleanup VMs
    /// (Duplicates / Downloads / SimilarImages). `completed` carries
    /// the eviction payload; `error` only fires on the *scan* path
    /// because eviction is non-throwing — partial-success errors
    /// flow through `completed.errors` instead.
    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case evicting
        case completed(filesEvicted: UInt64, bytesFreed: UInt64, errors: [String])
        case error(String)
    }

    /// A nested value type, so the View's tab picker can iterate
    /// `.allCases` off the main actor.
    enum FileTab: String, CaseIterable, Identifiable {
        case large = "Large Files"
        case old = "Old Files"

        public var id: String { rawValue }

        /// Localized tab label; rawValue stays a stable id.
        public var displayName: String {
            switch self {
            case .large: return String(localized: "cloud.tab.large")
            case .old:   return String(localized: "cloud.tab.old")
            }
        }

        public var icon: String {
            switch self {
            case .large: return "arrow.up.square.fill"
            case .old:   return "clock.fill"
            }
        }
    }

    // MARK: - Constants

    /// Engine's display name for iCloud Drive — the eviction-supported
    /// provider. Pinned as a constant so the View, the eviction guard,
    /// and tests all agree on the exact match string.
    nonisolated static let iCloudProviderName: String = "iCloud Drive"

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var scanResult: FfiCloudScanResult?
    @Published var selectedFiles: Set<String> = []
    @Published var expandedProvider: String?
    @Published var showEvictConfirmation: Bool = false
    @Published var showICloudWarning: Bool = true
    @Published var activeTab: FileTab = .large

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Computed — provider helpers

    var iCloudProvider: FfiCloudProviderSummary? {
        scanResult?.providers.first { $0.provider == Self.iCloudProviderName }
    }

    /// Deduped list of every iCloud-Drive file that's actually
    /// evictable (the engine flags `isEvictable=false` for files
    /// that are already remote-only or in a sync state that brctl
    /// can't touch). Used by the action bar to decide whether to
    /// surface the "Free Up Space" button at all.
    var iCloudEvictableFiles: [FfiCloudFile] {
        guard let provider = iCloudProvider else { return [] }
        let combined = provider.largeFiles + provider.oldFiles
        var seen = Set<String>()
        return combined.filter { seen.insert($0.path).inserted && $0.isEvictable }
    }

    /// Bytes-on-disk for the currently-selected iCloud-Drive
    /// evictable files. Non-iCloud paths are filtered out — even if
    /// the View somehow lets a non-iCloud row into `selectedFiles`,
    /// the byte total can't lie about it.
    var selectedEvictableSize: UInt64 {
        guard let result = scanResult else { return 0 }
        let icloudFiles = result.providers.flatMap { provider -> [FfiCloudFile] in
            guard provider.provider == Self.iCloudProviderName else { return [] }
            return provider.largeFiles + provider.oldFiles
        }
        return icloudFiles
            .filter { selectedFiles.contains($0.path) && $0.isEvictable }
            .reduce(0) { $0 + $1.size }
    }

    var selectedEvictableCount: Int {
        selectedFiles.count
    }

    // MARK: - Provider expansion

    /// Toggle the expanded panel for `providerName`. Only one
    /// provider can be expanded at a time — opening another
    /// implicitly collapses the previous one.
    func toggleProviderExpansion(_ providerName: String) {
        expandedProvider = (expandedProvider == providerName) ? nil : providerName
    }

    // MARK: - Tab switch

    func setActiveTab(_ tab: FileTab) {
        activeTab = tab
    }

    // MARK: - Selection

    /// Toggle a single file path in the selection set. The VM does
    /// *not* enforce the iCloud-only rule here — the View only wires
    /// this up for iCloud rows. Selection-set assertions live on
    /// the eviction path, which is the load-bearing safety boundary.
    func toggleSelection(path: String) {
        if selectedFiles.contains(path) {
            selectedFiles.remove(path)
        } else {
            selectedFiles.insert(path)
        }
    }

    /// Per-tab "Select All" toggle for the currently-expanded iCloud
    /// provider. If every evictable file in the current tab is
    /// already selected, deselects them all instead — same smart-
    /// toggle pattern the row checkbox uses.
    func toggleSelectAllForTab(provider: FfiCloudProviderSummary) {
        guard provider.provider == Self.iCloudProviderName else { return }
        let files = (activeTab == .large ? provider.largeFiles : provider.oldFiles)
            .filter { $0.isEvictable }
        guard !files.isEmpty else { return }
        let allSelected = files.allSatisfy { selectedFiles.contains($0.path) }
        if allSelected {
            files.forEach { selectedFiles.remove($0.path) }
        } else {
            files.forEach { selectedFiles.insert($0.path) }
        }
    }

    func deselectAll() {
        selectedFiles.removeAll()
    }

    // MARK: - Confirmation routing

    func requestEvict() {
        showEvictConfirmation = true
    }

    func dismissICloudWarning() {
        showICloudWarning = false
    }

    // MARK: - Reset

    func restartFlow() {
        scanResult = nil
        selectedFiles.removeAll()
        expandedProvider = nil
        flowState = .idle
    }

    func rescan() async {
        scanResult = nil
        selectedFiles.removeAll()
        expandedProvider = nil
        await startScan()
    }

    // MARK: - Scan

    func startScan() async {
        flowState = .scanning
        do {
            let result = try await engine.scanCloud()
            scanResult = result
            flowState = .loaded
        } catch {
            logger.error("scanCloud failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    // MARK: - Eviction

    /// Send the current iCloud-only evictable selection to the
    /// engine. Filters non-iCloud paths and non-evictable files out
    /// of the request — the View's UI affordances should already
    /// prevent these, but defense-in-depth on a destructive op
    /// (local files vanish, even though they're recoverable from
    /// iCloud) is cheap.
    func executeEviction() async {
        let evictable = iCloudEvictableFiles
        let evictableByPath = Dictionary(uniqueKeysWithValues: evictable.map { ($0.path, $0) })
        let paths = selectedFiles.compactMap { path -> String? in
            // Drop any selection that isn't an evictable iCloud file.
            // Existence check on disk is intentionally NOT here —
            // engine handles missing paths and returns an error in
            // `result.errors` so the user sees what was skipped.
            evictableByPath[path] != nil ? path : nil
        }
        guard !paths.isEmpty else { return }

        flowState = .evicting
        let result = await engine.evictIcloudFiles(paths: paths)
        flowState = .completed(
            filesEvicted: result.filesEvicted,
            bytesFreed: result.bytesFreed,
            errors: result.errors
        )
    }
}
