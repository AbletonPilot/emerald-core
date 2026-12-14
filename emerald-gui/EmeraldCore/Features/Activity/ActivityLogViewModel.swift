import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "ActivityLog")

/// ViewModel powering ``ActivityLogView``.
///
/// Presents the cleanup-history timeline: a summary (space freed, items
/// removed, event count, per-kind breakdown) plus the individual events over a
/// selectable time range, and a guarded "clear history" action.
///
/// Read-only over the recorded log; the only mutation is clearing the whole
/// history (behind a confirmation). The log itself is local, append-only, and
/// records only completed cleanups — nothing here touches the filesystem.
@MainActor
final class ActivityLogViewModel: ObservableObject {

    /// Selectable look-back window. `all` uses a century so the core returns
    /// everything without a separate "unbounded" code path.
    enum Range: UInt32, CaseIterable, Identifiable {
        case week = 7
        case month = 30
        case quarter = 90
        case all = 36500

        var id: UInt32 { rawValue }
    }

    enum FlowState: Equatable {
        case loading
        case loaded
        case error(String)
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .loading
    @Published var range: Range = .month
    @Published var events: [FfiActivityEvent] = []
    @Published var showClearConfirmation = false
    @Published var isClearing = false

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Derived data

    // The summary is aggregated client-side from the single `events` read rather
    // than via a second `activitySummary` FFI call. That keeps the totals and
    // the timeline perfectly consistent (no read-vs-read skew if a cleanup lands
    // between two calls) — the aggregation is the same trivial sum/group-by the
    // core would do over the identical event set.

    var isEmpty: Bool { events.isEmpty }
    var eventCount: UInt64 { UInt64(events.count) }
    var totalBytesFreed: UInt64 { saturatingSum(events.map(\.bytesFreed)) }
    var totalItemsRemoved: UInt64 { saturatingSum(events.map(\.itemsRemoved)) }

    /// Per-kind stats (count + bytes) sorted by bytes reclaimed, then kind — the
    /// same ordering the core's `summary_since` produces. Kinds are unique by
    /// construction (one entry per grouping key).
    var breakdown: [FfiActivityKindStat] {
        var byKind: [String: (count: UInt64, bytes: UInt64)] = [:]
        for event in events {
            var entry = byKind[event.kind] ?? (0, 0)
            entry.count += 1
            entry.bytes = saturatingAdd(entry.bytes, event.bytesFreed)
            byKind[event.kind] = entry
        }
        return byKind
            .map { FfiActivityKindStat(kind: $0.key, count: $0.value.count, bytesFreed: $0.value.bytes) }
            .sorted { $0.bytesFreed != $1.bytesFreed ? $0.bytesFreed > $1.bytesFreed : $0.kind < $1.kind }
    }

    private func saturatingAdd(_ lhs: UInt64, _ rhs: UInt64) -> UInt64 {
        let (sum, overflow) = lhs.addingReportingOverflow(rhs)
        return overflow ? .max : sum
    }

    private func saturatingSum(_ values: [UInt64]) -> UInt64 {
        values.reduce(0, saturatingAdd)
    }

    // MARK: - Load

    func load() async {
        flowState = .loading
        let days = range.rawValue
        do {
            events = try await engine.scanActivityLog(days: days)
            flowState = .loaded
        } catch {
            logger.error("activity log load failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    /// Switch the look-back window and reload.
    func selectRange(_ newRange: Range) async {
        guard newRange != range else { return }
        range = newRange
        await load()
    }

    // MARK: - Clear

    func requestClear() {
        guard !isEmpty, !isClearing else { return }
        showClearConfirmation = true
    }

    func clearHistory() async {
        guard !isClearing else { return }
        isClearing = true
        defer { isClearing = false }
        do {
            try await engine.clearActivityLog()
            await load() // reflects the now-empty history
        } catch {
            logger.error("clearActivityLog failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }
}
