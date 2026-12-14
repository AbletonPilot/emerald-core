import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "RealtimeProtection")

/// ViewModel powering ``RealtimeProtectionView``.
///
/// Owns the toggle / polling lifecycle and surfaces a deterministic
/// state slice (`isRunning`, `isToggling`, `stats`, `events`,
/// `errorMessage`) that the View renders without touching
/// `EmeraldBridge.shared` directly. The engine dependency is injected
/// so unit tests can drive the state machine through
/// ``MockEmeraldEngine`` instead of standing up the real Rust watcher.
///
/// ## Polling
///
/// The view triggers ``loadInitialState()`` from `.task` and starts
/// the polling timer with ``startPolling()`` from `.onAppear`. The
/// timer is intentionally driven by the View — the ViewModel exposes
/// ``refreshStats()`` so tests can call it directly without standing
/// up a `Timer`.
@MainActor
final class RealtimeProtectionViewModel: ObservableObject {

    /// Number of recent events to fetch on each poll. Anything older
    /// than this is dropped from the visible log; the running counters
    /// in `stats` still cover the full session.
    static let eventBufferSize: UInt16 = 200

    // MARK: - Published state

    @Published var isRunning: Bool = false
    @Published var isToggling: Bool = false
    @Published var stats: FfiRealtimeStats?
    @Published var events: [FfiRealtimeEvent] = []
    @Published var errorMessage: String?
    private var latestEventCursor: String?

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol
    private let enableAgentAfterConsent: @MainActor () throws -> Void
    private let disableAgent: @MainActor () throws -> Void

    init(
        engine: any EmeraldServiceProtocol = EmeraldBridge.shared,
        enableAgentAfterConsent: @escaping @MainActor () throws -> Void = {
            throw DistributionCapabilityError.unavailableInAppStore
        },
        disableAgent: @escaping @MainActor () throws -> Void = {}
    ) {
        self.engine = engine
        self.enableAgentAfterConsent = enableAgentAfterConsent
        self.disableAgent = disableAgent
    }

    // MARK: - Lifecycle

    /// Reconcile the toggle with the actual watcher state. Called
    /// from `.task` so the screen reflects whatever protection
    /// configuration the engine is in (e.g. left-on across a launch).
    func loadInitialState() async {
        await refreshStats()
    }

    /// Start or stop the watcher. Failures during start surface
    /// through `errorMessage` and leave the toggle off; stop never
    /// fails (FFI is non-throwing). Reentrancy-guarded — a second
    /// toggle that arrives mid-flight is dropped.
    func toggleProtection(enable: Bool) async {
        guard !isToggling else { return }
        isToggling = true
        errorMessage = nil
        defer { isToggling = false }

        if enable {
            var registered = false
            do {
                try enableAgentAfterConsent()
                registered = true
                try await engine.startRealtimeProtection()
                isRunning = true
                await refreshStats()
            } catch {
                if registered {
                    await engine.stopRealtimeProtection()
                    try? disableAgent()
                }
                errorMessage = String(format: String(localized: "realtime.error.startFailed"), error.emeraldUserMessage)
                isRunning = false
                logger.error("Start realtime failed: \(error.emeraldUserMessage)")
            }
        } else {
            await engine.stopRealtimeProtection()
            do {
                try disableAgent()
            } catch {
                errorMessage = String(format: String(localized: "realtime.error.startFailed"), error.emeraldUserMessage)
            }
            isRunning = false
            stats = nil
            events = []
            latestEventCursor = nil
        }
    }

    /// Pull the latest stats + event tail. Mirrors `isRunning` from
    /// the freshly fetched stats so a watcher that crashed in the
    /// background drops the toggle on the next poll.
    func refreshStats() async {
        let newStats = await engine.getRealtimeStats()
        stats = newStats
        isRunning = newStats.transport == .connected && newStats.lifecycle == .running
        if newStats.transport != .connected {
            errorMessage = newStats.reasons.first?.protectionLabel
            return
        }
        let page = await engine.getRealtimeEventPage(cursor: nil, limit: Self.eventBufferSize)
        stats = page.status
        events = page.events
        latestEventCursor = page.nextCursor
    }

    /// Drop the in-memory event log on the engine side and clear the
    /// local mirror in the same hop so the UI updates immediately.
    func clearEvents() async {
        guard let cursor = latestEventCursor else {
            events = []
            return
        }
        let result = await engine.clearRealtimeEvents(throughCursor: cursor)
        stats = result.status
        events = []
        latestEventCursor = nil
    }

    /// Clear the visible error banner. Called from the banner's
    /// dismiss button.
    func dismissError() {
        errorMessage = nil
    }
}
