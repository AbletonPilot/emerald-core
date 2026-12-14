import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "BatteryHealth")

/// ViewModel powering ``BatteryHealthView``.
///
/// Owns the load lifecycle and surfaces a deterministic `state` so the
/// View renders without touching `EmeraldBridge.shared` directly. The
/// engine dependency is injected so unit tests can drive every branch
/// (loading → loaded → error → unavailable) through ``MockEmeraldEngine``
/// instead of standing up the real Rust battery monitor.
@MainActor
final class BatteryHealthViewModel: ObservableObject {

    /// Discrete view states. The View pattern-matches on this to render
    /// the correct screen — keeping the four cases mutually exclusive
    /// prevents the "stuck spinner while showing stale data" bug.
    enum State: Equatable {
        case loading
        case loaded(FfiBatteryInfo)
        case unavailable
        case error(String)

        static func == (lhs: State, rhs: State) -> Bool {
            switch (lhs, rhs) {
            case (.loading, .loading), (.unavailable, .unavailable):
                return true
            case (.loaded(let a), .loaded(let b)):
                // FfiBatteryInfo doesn't conform to Equatable from UniFFI;
                // compare the load-bearing fields the View renders.
                return a.available == b.available
                    && a.chargePercent == b.chargePercent
                    && a.cycleCount == b.cycleCount
                    && a.maxCycleCount == b.maxCycleCount
                    && a.designCapacity == b.designCapacity
                    && a.maxCapacity == b.maxCapacity
                    && a.condition == b.condition
                    && a.healthRating == b.healthRating
            case (.error(let a), .error(let b)):
                return a == b
            default:
                return false
            }
        }
    }

    // MARK: - Published state

    @Published private(set) var state: State = .loading

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Lifecycle

    /// Pull a fresh snapshot from the Rust battery monitor. Maps
    /// `info.available == false` to `.unavailable` rather than `.loaded`
    /// so the View can show a desktop-Mac empty state without testing
    /// `info.available` inline. Thrown FFI errors become `.error`.
    func refresh() async {
        do {
            let info = try await engine.getBatteryInfo()
            state = info.available ? .loaded(info) : .unavailable
        } catch {
            logger.warning("Battery info refresh failed: \(error.emeraldUserMessage)")
            state = .error(error.emeraldUserMessage)
        }
    }
}
