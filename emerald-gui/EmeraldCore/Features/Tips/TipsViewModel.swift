import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "Tips")

/// ViewModel powering ``TipsView``.
///
/// Loads the optimization tips report (health score + prioritized
/// recommendations) from the Rust tips engine and exposes a deterministic
/// `phase` plus the sorted tips so the View renders without touching
/// `EmeraldBridge.shared` directly. The engine is injected so unit tests drive
/// every branch through ``MockEmeraldEngine`` instead of reading the live
/// system snapshot.
@MainActor
final class TipsViewModel: ObservableObject {

    /// Discrete load states. Mutually exclusive so the View can't show a
    /// spinner over stale content.
    enum LoadPhase: Equatable {
        case loading
        case loaded
        case failed(String)
    }

    // MARK: - Published state

    @Published private(set) var phase: LoadPhase = .loading
    /// Overall system health (0–100, higher is better) for the hero gauge.
    @Published private(set) var healthScore: Int = 0
    /// Recommendations, highest priority first.
    @Published private(set) var tips: [FfiTip] = []

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Lifecycle

    /// Pull a fresh tips report. Resets to `.loading` first so a retry shows
    /// progress rather than the stale error. On success the tips are sorted by
    /// priority (Critical → Low); a thrown FFI error becomes `.failed`.
    ///
    /// `tips` / `healthScore` retain their last successful values across a
    /// failed refresh (they are not cleared on error) — the View currently
    /// renders only the error in `.failed`, but preserving them keeps the data
    /// available for a future "show last results under the error" treatment and
    /// avoids a blank flash if that UI is added.
    func refresh() async {
        phase = .loading
        do {
            let report = try await engine.getTipsReport()
            healthScore = min(max(Int(report.healthScore), 0), 100)
            tips = Self.sortedByPriority(report.tips)
            phase = .loaded
        } catch {
            logger.warning("Tips report refresh failed: \(error.emeraldUserMessage)")
            phase = .failed(error.emeraldUserMessage)
        }
    }

    // MARK: - Pure helpers (unit-tested directly)

    /// Highest-priority tips first, stable within a priority bucket so the
    /// engine's own ordering is preserved for ties.
    static func sortedByPriority(_ tips: [FfiTip]) -> [FfiTip] {
        tips.enumerated()
            .sorted { lhs, rhs in
                let lr = priorityRank(lhs.element.priority)
                let rr = priorityRank(rhs.element.priority)
                return lr != rr ? lr > rr : lhs.offset < rhs.offset
            }
            .map(\.element)
    }

    /// Rank for the Rust `TipPriority` Debug string. Unknown values sort last.
    static func priorityRank(_ priority: String) -> Int {
        switch priority {
        case "Critical": return 4
        case "High": return 3
        case "Medium": return 2
        case "Low": return 1
        default: return 0
        }
    }
}
