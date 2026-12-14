import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "Privacy")

/// ViewModel powering ``PrivacyView``.
///
/// Owns the two-stage clean flow:
/// 1. **Confirm** — user accepts the regular clean dialog
/// 2. **Pre-flight** — running browsers are detected
/// 3. **Quit-and-Clean** — second dialog if any browsers were running
/// 4. **Clean** — sequential per-browser FFI clean call
///
/// The State / View split lets us test the running-browser pre-flight
/// branch (which routes between the second dialog vs. straight to
/// clean) without standing up a real LaunchServices probe.
@MainActor
final class PrivacyViewModel: ObservableObject {

    /// Phases the screen walks through. Six cases — `cleaning` is the
    /// in-flight FFI batch state which lives between `results` and
    /// `completed`.
    enum FlowState: Equatable {
        case idle
        case scanning
        case results
        case cleaning
        case completed
        case error
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var browserData: [FfiBrowserData] = []
    @Published var selectedBrowsers: Set<String> = []
    @Published var cleanResults: [FfiPrivacyCleanResult] = []
    @Published var errorMessage: String?
    @Published var progress: Double?
    @Published var progressMessage: String?
    @Published var showCleanConfirmation: Bool = false
    @Published var cleanSingleBrowser: FfiBrowserData?
    @Published var runningBrowsersToConfirm: [FfiBrowserData] = []
    @Published var showQuitAndCleanConfirmation: Bool = false
    @Published var pendingCleanBatch: [FfiBrowserData] = []

    // MARK: - Engine + lifecycle

    private let engine: any EmeraldServiceProtocol
    private var activeScanTask: Task<Void, Never>?

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Selection helpers

    func toggleSelection(browserName: String) {
        if selectedBrowsers.contains(browserName) {
            selectedBrowsers.remove(browserName)
        } else {
            selectedBrowsers.insert(browserName)
        }
    }

    /// Toggle the select-all checkbox. If every name is already in
    /// the selection, clear that subset; otherwise insert the
    /// missing ones.
    func toggleSelectAll(_ names: Set<String>) {
        if !names.isEmpty, names.isSubset(of: selectedBrowsers) {
            selectedBrowsers.subtract(names)
        } else {
            selectedBrowsers.formUnion(names)
        }
    }

    // MARK: - Confirmation routing

    /// Open the first-stage clean dialog. Pass `nil` for the batch
    /// path; pass a single `FfiBrowserData` to route the dialog
    /// (and the eventual FFI call) to that one row.
    func requestClean(_ browser: FfiBrowserData? = nil) {
        cleanSingleBrowser = browser
        showCleanConfirmation = true
    }

    /// User tapped Cancel on the first dialog — drop any pending
    /// single-browser scoping.
    func cancelCleanConfirmation() {
        cleanSingleBrowser = nil
    }

    // MARK: - Reset paths

    /// "Done" tap from the completed screen.
    func restartFlow() {
        cleanResults = []
        selectedBrowsers = []
        browserData = []
        flowState = .idle
    }

    /// Clear the error banner and return to idle.
    func dismissError() {
        errorMessage = nil
        flowState = .idle
    }

    // MARK: - Scan

    /// Kick off the browser-data scan. Cancels any in-flight scan
    /// task first — the user can re-trigger from the idle screen
    /// without leaking the prior FFI call.
    func performScan() async {
        activeScanTask?.cancel()
        flowState = .scanning
        browserData = []
        selectedBrowsers = []

        let task = Task { [weak self, engine] in
            do {
                try Task.checkCancellation()
                let results = try await engine.scanBrowsers()
                try Task.checkCancellation()
                guard let self else { return }
                self.browserData = results.sorted { $0.totalSize > $1.totalSize }
                // Default-select every detected browser so the user
                // can hit "Clean N" immediately.
                self.selectedBrowsers = Set(self.browserData.map(\.browserName))
                self.flowState = .results
            } catch is CancellationError {
                guard let self else { return }
                if self.flowState == .scanning { self.flowState = .idle }
            } catch {
                guard let self else { return }
                logger.error("Browser scan failed: \(error.emeraldUserMessage)")
                self.errorMessage = error.emeraldUserMessage
                self.flowState = .error
            }
            self?.activeScanTask = nil
        }
        activeScanTask = task
        await task.value
    }

    /// Cancel an in-flight scan. Idempotent — no-op when no scan is
    /// active.
    func cancelScan() {
        activeScanTask?.cancel()
        activeScanTask = nil
        if flowState == .scanning { flowState = .idle }
    }

    // MARK: - Pre-flight

    /// Resolve which browsers the user wants to clean (single vs
    /// batch), then ask the engine which of them are currently
    /// running. If any are, surface the second "Quit and Clean?"
    /// dialog — otherwise drop straight into ``performClean``.
    func preflightAndClean() async {
        let batch: [FfiBrowserData]
        if let single = cleanSingleBrowser {
            batch = [single]
            cleanSingleBrowser = nil
        } else {
            guard !selectedBrowsers.isEmpty else { return }
            batch = browserData.filter { selectedBrowsers.contains($0.browserName) }
        }
        pendingCleanBatch = batch

        var running: [FfiBrowserData] = []
        for browser in batch {
            let ffiBrowser = Self.mapNameToFfiBrowser(browser.browserName)
            if await engine.isBrowserRunningForClean(browser: ffiBrowser) {
                running.append(browser)
            }
        }

        if running.isEmpty {
            await performClean(quitRunning: false)
        } else {
            runningBrowsersToConfirm = running
            showQuitAndCleanConfirmation = true
        }
    }

    // MARK: - Clean

    /// Execute the clean batch captured by ``preflightAndClean``.
    ///
    /// - Parameter quitRunning: When `true`, browsers in
    ///   ``runningBrowsersToConfirm`` are cleaned with
    ///   `quit_if_running = true`. When `false`, those browsers
    ///   are skipped and only the already-stopped ones run.
    func performClean(quitRunning: Bool) async {
        let runningSet = Set(runningBrowsersToConfirm.map(\.browserName))
        let batch: [FfiBrowserData]
        if quitRunning {
            batch = pendingCleanBatch
        } else {
            batch = pendingCleanBatch.filter { !runningSet.contains($0.browserName) }
        }
        pendingCleanBatch = []
        runningBrowsersToConfirm = []

        guard !batch.isEmpty else {
            // User chose "Skip Running" but every browser was running —
            // fall back to the results screen so they can adjust the
            // selection rather than staring at an empty progress ring.
            flowState = .results
            return
        }

        flowState = .cleaning
        progress = 0.0
        progressMessage = String(localized: "common.preparing")
        var results: [FfiPrivacyCleanResult] = []

        for (index, browser) in batch.enumerated() {
            guard !Task.isCancelled else { break }
            let fraction = Double(index) / Double(max(batch.count, 1))
            progress = fraction
            progressMessage = String(format: String(localized: "privacy.progress.cleaning"), browser.browserName)

            do {
                let ffiBrowser = Self.mapNameToFfiBrowser(browser.browserName)
                let opts = FfiPrivacyCleanOptions(
                    quitIfRunning: quitRunning && runningSet.contains(browser.browserName),
                    waitAfterQuitMs: 3_000
                )
                let result = try await engine.cleanBrowserWithOptions(
                    browser: ffiBrowser,
                    opts: opts
                )
                results.append(result)
            } catch {
                logger.error("Clean failed for \(browser.browserName): \(error.emeraldUserMessage)")
                results.append(FfiPrivacyCleanResult(
                    browserName: browser.browserName,
                    pathsDeleted: 0,
                    bytesFreed: 0,
                    errors: [error.emeraldUserMessage],
                    isSuccess: false,
                    status: .quitFailed,
                    statusReason: error.emeraldUserMessage
                ))
            }
        }

        progress = 1.0
        cleanResults = results
        flowState = .completed
    }

    // MARK: - Helpers

    /// Map a browser name string to the matching `FfiBrowser` enum.
    /// Lives here (not in the View) so the same mapping the FFI
    /// receives is what tests can inspect via
    /// `mock.cleanBrowserLastBrowser`.
    ///
    /// `nonisolated` because it is a pure value-to-value function —
    /// the surrounding class is `@MainActor`, but tests in
    /// non-MainActor XCTestCase classes need to call this directly.
    nonisolated static func mapNameToFfiBrowser(_ name: String) -> FfiBrowser {
        switch name.lowercased() {
        case "safari":  return .safari
        case "chrome":  return .chrome
        case "firefox": return .firefox
        case "arc":     return .arc
        case "edge":    return .edge
        case "brave":   return .brave
        case "opera":   return .opera
        default:        return .safari
        }
    }
}
