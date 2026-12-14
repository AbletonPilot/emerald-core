import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "NetworkMonitor")

/// A single throughput sample: bytes-per-second in each direction, derived
/// from the delta between two cumulative interface-traffic snapshots.
struct ThroughputSample: Equatable, Identifiable {
    /// Monotonic sequence id used only as SwiftUI identity (the chart plots on
    /// the window-relative array index, not this value).
    let id: Int
    let bytesInPerSec: Double
    let bytesOutPerSec: Double

    static let zero = ThroughputSample(id: 0, bytesInPerSec: 0, bytesOutPerSec: 0)
}

/// Pure throughput math, factored out of the view model so the
/// counter-reset / zero-elapsed edge cases are unit-testable without
/// standing up a `Task`, a clock, or the Rust engine.
enum ThroughputCalculator {
    /// Per-second rates from two cumulative byte counters. Each direction is
    /// clamped independently to zero when its counter goes backwards (interface
    /// reset / reconnect) or when no time has elapsed — both would otherwise
    /// produce garbage spikes.
    static func rate(
        previousIn: UInt64,
        previousOut: UInt64,
        currentIn: UInt64,
        currentOut: UInt64,
        elapsedSeconds: Double
    ) -> (bytesInPerSec: Double, bytesOutPerSec: Double) {
        guard elapsedSeconds > 0 else { return (0, 0) }
        let deltaIn = currentIn >= previousIn ? currentIn - previousIn : 0
        let deltaOut = currentOut >= previousOut ? currentOut - previousOut : 0
        return (Double(deltaIn) / elapsedSeconds, Double(deltaOut) / elapsedSeconds)
    }
}

/// ViewModel powering ``NetworkMonitorView``.
///
/// Polls the Rust monitor on an interval for two things:
/// 1. Per-interface cumulative traffic counters, which it diffs against the
///    previous snapshot to derive live throughput (the backend only exposes
///    totals, not rates — the rate lives here, on the UI side).
/// 2. The top network-consuming processes (`nettop` attribution).
///
/// Throughput is computed **per interface** and then summed. Diffing a single
/// cross-interface total instead would mis-report on interface toggles: when a
/// busy interface drops and a fresh one appears in the same tick, the summed
/// total falls and the clamp would mask the new interface's real traffic.
///
/// The engine dependency is injected so unit tests drive every branch through
/// ``MockEmeraldEngine`` instead of spawning real `nettop` / `netstat`.
@MainActor
final class NetworkMonitorViewModel: ObservableObject {

    /// Newest throughput sample (current in/out bytes per second).
    @Published private(set) var current: ThroughputSample = .zero
    /// Rolling window of recent samples for the live chart, oldest first.
    @Published private(set) var history: [ThroughputSample] = []
    /// Top network-consuming processes, refreshed each tick.
    @Published private(set) var topProcesses: [FfiProcessNetworkUsage] = []
    /// True once the first refresh completes — drives the initial spinner.
    @Published private(set) var hasLoaded: Bool = false

    /// Samples retained for the chart. 60 samples × 2s ≈ a 2-minute window.
    static let maxHistory: Int = 60
    /// How many top talkers to request from the engine.
    static let processLimit: UInt32 = 10

    private let engine: any EmeraldServiceProtocol
    /// Last cumulative counters keyed by interface name, plus the wall-clock
    /// time they were read, used to diff the next tick per interface.
    private var lastSnapshot: (interfaces: [String: (bytesIn: UInt64, bytesOut: UInt64)], time: Date)?
    /// Monotonic id source for chart-sample identity.
    private var nextSampleId: Int = 0

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    /// Pull one cumulative traffic snapshot + the top-talker list, derive
    /// throughput from the per-interface delta against the previous snapshot,
    /// and append it to the chart window.
    ///
    /// The first call only seeds the baseline — a rate needs two snapshots, so
    /// no sample is emitted until the second tick. Interfaces that appear are
    /// counted from their first full interval; interfaces that vanish are
    /// dropped. `now` is injectable so tests drive deterministic elapsed-time
    /// math without sleeping.
    func refresh(now: Date = Date()) async {
        let traffic = await engine.getInterfaceTraffic()
        let currentByIface = traffic.reduce(into: [String: (bytesIn: UInt64, bytesOut: UInt64)]()) { map, t in
            map[t.interface] = (bytesIn: t.bytesIn, bytesOut: t.bytesOut)
        }

        if let last = lastSnapshot {
            let elapsed = now.timeIntervalSince(last.time)
            var inRate = 0.0
            var outRate = 0.0
            // Sum per-interface rates over interfaces present in BOTH snapshots.
            for (name, cur) in currentByIface {
                guard let prev = last.interfaces[name] else { continue }
                let rate = ThroughputCalculator.rate(
                    previousIn: prev.bytesIn,
                    previousOut: prev.bytesOut,
                    currentIn: cur.bytesIn,
                    currentOut: cur.bytesOut,
                    elapsedSeconds: elapsed
                )
                inRate += rate.bytesInPerSec
                outRate += rate.bytesOutPerSec
            }
            let sample = ThroughputSample(id: nextSampleId, bytesInPerSec: inRate, bytesOutPerSec: outRate)
            nextSampleId += 1
            current = sample
            history.append(sample)
            if history.count > Self.maxHistory {
                history.removeFirst(history.count - Self.maxHistory)
            }
        }
        lastSnapshot = (interfaces: currentByIface, time: now)

        topProcesses = await engine.getTopNetworkProcesses(limit: Self.processLimit)
        if !hasLoaded {
            logger.debug("Network monitor first snapshot loaded")
        }
        hasLoaded = true
    }
}
