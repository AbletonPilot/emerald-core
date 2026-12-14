import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "UniversalBinaries")

/// ViewModel powering ``UniversalBinariesView``.
///
/// Owns the scan → select → thin flow for **universal (fat) Mach-O** app
/// executables that still carry a foreign-architecture slice (e.g. `x86_64`
/// dead weight on an Apple-Silicon Mac). Thinning strips the slice the host can
/// never run, reclaiming disk space.
///
/// ## Safety posture
///
/// Thinning rewrites the Mach-O and re-signs the app, so the heavy guards live
/// **server-side** (host-slice guard, protected-path guard, hardened-runtime
/// skip, TOCTOU re-check) — the client only chooses which *scanned* paths to
/// submit; it never assembles arbitrary paths. Two client-facing consequences:
///
/// 1. The core marks each binary `thinnable`. Hardened-runtime apps can't be
///    ad-hoc re-signed, so the scan flags them `thinnable == false`, keeps them
///    out of the reclaimable total, and this panel lists them read-only (no
///    selection). Only thinnable binaries are pre-selected — this is a pure
///    space-reclaim action over the actionable set, like ``ScreenshotsView``.
/// 2. Thinning is an irreversible, transactional transform: the original is
///    never placed in Trash. The core still re-checks the
///    hardened-runtime guard at thin time, so anything that slips through is
///    skipped and reported in `errors` (surfaced on the completion screen,
///    never swallowed).
@MainActor
final class UniversalBinariesViewModel: ObservableObject {

    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case thinning
        case completed(bytesReclaimed: UInt64, thinned: UInt64)
        case error(String)
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var scanResult: FfiUniversalScanResult?
    @Published var selectedPaths: Set<String> = []
    @Published var showConfirmation: Bool = false
    /// Per-item "<path>: <reason>" outcomes from the last thin pass — includes
    /// hardened-runtime skips as well as real failures.
    @Published var thinErrors: [String] = []

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol
    private struct FrozenConfirmation {
        let paths: [String]
        let count: Int
        let bytes: UInt64
    }
    private var frozenConfirmation: FrozenConfirmation?
    private var confirmationAccepted = false

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Derived data

    var binaries: [FfiUniversalBinary] { scanResult?.binaries ?? [] }
    var totalReclaimable: UInt64 { scanResult?.totalReclaimable ?? 0 }
    var isEmpty: Bool { binaries.isEmpty }

    /// The binaries the user can actually act on (hardened-runtime apps excluded).
    var thinnableBinaries: [FfiUniversalBinary] { binaries.filter(\.thinnable) }
    /// Count of binaries the scan flagged non-thinnable (hardened runtime).
    var skippedCount: Int { binaries.count { !$0.thinnable } }

    // MARK: - Selection

    func isSelected(_ path: String) -> Bool { selectedPaths.contains(path) }

    func isThinnable(_ path: String) -> Bool {
        binaries.first { $0.path == path }?.thinnable ?? false
    }

    func toggleSelection(path: String) {
        // Never let a non-thinnable (hardened) binary enter the selection.
        guard isThinnable(path) else { return }
        if selectedPaths.contains(path) {
            selectedPaths.remove(path)
        } else {
            selectedPaths.insert(path)
        }
    }

    /// Select every thinnable binary (hardened-runtime apps are never selected).
    func selectAll() {
        selectedPaths = Set(thinnableBinaries.map(\.path))
    }

    func clearSelection() {
        selectedPaths.removeAll()
    }

    var hasSelection: Bool { !selectedPaths.isEmpty }

    /// Whether every thinnable binary is currently selected (drives the
    /// select-all / deselect-all toggle).
    var allSelected: Bool {
        let thinnable = thinnableBinaries
        return !thinnable.isEmpty && thinnable.allSatisfy { selectedPaths.contains($0.path) }
    }

    var selectedCount: Int { selectedPaths.count }

    /// Bytes thinning the current selection would reclaim (the sum of each
    /// binary's removable-slice size, not its on-disk total).
    var selectedReclaimableTotal: UInt64 {
        var total: UInt64 = 0
        for binary in binaries where selectedPaths.contains(binary.path) {
            total += binary.reclaimable
        }
        return total
    }
    var confirmationCount: Int { frozenConfirmation?.count ?? 0 }
    var confirmationReclaimableTotal: UInt64 { frozenConfirmation?.bytes ?? 0 }

    // MARK: - Confirmation routing

    func requestThin() {
        guard hasSelection else { return }
        frozenConfirmation = FrozenConfirmation(
            paths: selectedPaths.sorted(),
            count: selectedCount,
            bytes: selectedReclaimableTotal
        )
        confirmationAccepted = false
        showConfirmation = true
    }

    func cancelConfirmation() {
        frozenConfirmation = nil
        confirmationAccepted = false
        showConfirmation = false
    }

    func confirmationWillExecute() {
        confirmationAccepted = true
    }

    func confirmationPresentationChanged(_ presented: Bool) {
        showConfirmation = presented
        guard !presented else { return }
        if confirmationAccepted {
            confirmationAccepted = false
            return
        }
        cancelConfirmation()
    }

    func restartFlow() {
        scanResult = nil
        selectedPaths.removeAll()
        thinErrors = []
        frozenConfirmation = nil
        confirmationAccepted = false
        flowState = .idle
    }

    // MARK: - Scan

    func startScan() async {
        flowState = .scanning
        thinErrors = []
        do {
            let result = try await engine.scanUniversalBinaries()
            scanResult = result
            // Pre-select only thinnable binaries; hardened-runtime apps are listed
            // read-only and must not be submitted for thinning.
            selectedPaths = Set(result.binaries.filter(\.thinnable).map(\.path))
            flowState = .loaded
        } catch {
            logger.error("scanUniversalBinaries failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    // MARK: - Thin

    func executeThin() async {
        // Re-entrancy guard: a re-fired confirmation must not launch a second
        // concurrent thin pass.
        guard flowState != .thinning else { return }
        guard let frozen = frozenConfirmation else { return }
        frozenConfirmation = nil
        showConfirmation = false
        flowState = .thinning
        do {
            let result = try await engine.thinUniversalBinaries(paths: frozen.paths, dryRun: false)
            thinErrors = result.errors
            flowState = .completed(
                bytesReclaimed: result.bytesReclaimed,
                thinned: result.thinned
            )
        } catch {
            logger.error("thinUniversalBinaries failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
            scanResult = nil
            selectedPaths.removeAll()
        }
    }
}
