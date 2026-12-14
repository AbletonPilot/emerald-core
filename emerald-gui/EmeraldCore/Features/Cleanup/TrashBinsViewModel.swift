import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "TrashBins")

/// ViewModel powering ``TrashBinsView``.
///
/// Trash Bins uses a custom flow (whole-bin emptying, no per-file
/// selection) rather than ``ScanCleanFlowView``, so the VM owns
/// the full FSM (idle → scanning → reviewing → emptying →
/// completed/error) plus the empty-confirmation dialog state.
@MainActor
final class TrashBinsViewModel: ObservableObject {

    /// Phases the screen walks through. Six cases — `reviewing`
    /// shows the bin list before the user taps "Empty Trash";
    /// `emptying` is in-flight FFI; `completed` shows the freed
    /// summary.
    enum FlowState: Equatable {
        case idle
        case scanning
        case reviewing
        case emptying
        case completed
        case partial
        case error
    }

    // MARK: - Published state

    @Published var state: FlowState = .idle
    @Published var trashBins: [FfiTrashBin] = []
    @Published var cleanResult: CleanSummary?
    @Published var errorMessage: String?
    @Published var showEmptyConfirmation: Bool = false

    // MARK: - Engine + lifecycle

    private let engine: any EmeraldServiceProtocol
    private var activeScanTask: Task<Void, Never>?

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Confirmation routing

    /// Open the empty-confirmation dialog.
    func requestEmpty() {
        showEmptyConfirmation = true
    }

    // MARK: - Reset paths

    /// "Scan Again" / "Done" tap from the completed/error screens.
    func restartFlow() {
        trashBins = []
        cleanResult = nil
        errorMessage = nil
        state = .idle
    }

    /// Clear the error banner and return to idle.
    func dismissError() {
        errorMessage = nil
        state = .idle
    }

    // MARK: - Scan

    /// Enumerate every trash bin. Cancellation is cooperative —
    /// ``cancelScan`` cancels the inflight task.
    func performScan() async {
        state = .scanning

        let task = Task { [weak self, engine] in
            do {
                try Task.checkCancellation()
                let bins = try await engine.scanTrash()
                try Task.checkCancellation()
                guard let self else { return }
                self.trashBins = bins
                self.state = .reviewing
            } catch is CancellationError {
                guard let self else { return }
                if self.state == .scanning { self.state = .idle }
            } catch {
                guard let self else { return }
                logger.error("scanTrash failed: \(error.emeraldUserMessage)")
                self.errorMessage = error.emeraldUserMessage
                self.state = .error
            }
            self?.activeScanTask = nil
        }
        activeScanTask = task
        await task.value
    }

    /// Cancel an in-flight scan. Idempotent.
    func cancelScan() {
        activeScanTask?.cancel()
        activeScanTask = nil
        if state == .scanning { state = .idle }
    }

    // MARK: - Empty

    /// Empty every trash bin. Failure surfaces through `errorMessage`
    /// + `state = .error` rather than throwing — the View doesn't
    /// have a try/catch wrapping its dialog action.
    func performEmpty() async {
        cleanResult = nil
        errorMessage = nil
        state = .emptying

        do {
            let result = try await engine.emptyTrash()
            cleanResult = CleanSummary(result)
            state = cleanResult?.isSuccess == true ? .completed : .partial
        } catch {
            logger.error("emptyTrash failed: \(error.emeraldUserMessage)")
            errorMessage = error.emeraldUserMessage
            state = .error
        }
    }

    // MARK: - Helpers

    /// Extract a human-readable volume name from a trash bin path.
    /// `nonisolated` so monolith tests can call it without crossing
    /// MainActor isolation.
    ///
    /// - `~/.Trash` → "User Trash"
    /// - `/Volumes/ExternalDrive/.Trashes/501` → "ExternalDrive"
    /// - Unknown paths → last meaningful path component
    nonisolated static func volumeName(for bin: FfiTrashBin) -> String {
        let path = bin.path

        // User trash: ~/.Trash or /Users/<name>/.Trash
        if path.hasSuffix("/.Trash") || path.hasSuffix("/.Trash/") {
            return String(localized: "trashbins.volume.user")
        }

        // Volume trash: /Volumes/<VolumeName>/.Trashes/<uid>
        if path.contains("/Volumes/") && path.contains("/.Trashes") {
            let components = path.split(separator: "/")
            if let volumesIndex = components.firstIndex(where: { $0 == "Volumes" }),
               volumesIndex + 1 < components.count {
                return String(components[volumesIndex + 1])
            }
        }

        // Fallback: use the parent directory name
        let nsPath = path as NSString
        let parent = (nsPath.deletingLastPathComponent as NSString).lastPathComponent
        if !parent.isEmpty && parent != "/" {
            return parent
        }
        return String(localized: "trashbins.volume.default")
    }
}
