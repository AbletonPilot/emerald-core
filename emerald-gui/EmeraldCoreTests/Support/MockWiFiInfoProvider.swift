import Foundation
@testable import EmeraldCore

/// Deterministic test double for ``WiFiInfoProviding``.
///
/// Mirrors the lock-guarded pattern of ``MockEmeraldEngine`` so the
/// mock can satisfy `Sendable` without forcing tests onto an actor.
/// Use it to stub `snapshot()` from view-model tests:
///
/// ```swift
/// let wifi = MockWiFiInfoProvider()
/// wifi.snapshotResult = WiFiSnapshot(
///     ssid: "Emerald-5G", bssid: "aa:bb:cc:dd:ee:ff",
///     rssi: -55, noise: -90, channel: 36, txRate: 866,
///     security: "WPA3 Personal", signalQuality: 64
/// )
/// let vm = MenuBarViewModel(engine: mock, wifiProvider: wifi)
/// ```
final class MockWiFiInfoProvider: @unchecked Sendable, WiFiInfoProviding {

    private let lock = NSLock()

    private var _snapshotInvocations: Int = 0
    private var _snapshotResult: WiFiSnapshot?

    var snapshotInvocations: Int { withLock { _snapshotInvocations } }

    var snapshotResult: WiFiSnapshot? {
        get { withLock { _snapshotResult } }
        set { withLock { _snapshotResult = newValue } }
    }

    func snapshot() async -> WiFiSnapshot? {
        withLock {
            _snapshotInvocations += 1
            return _snapshotResult
        }
    }

    private func withLock<T>(_ block: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return block()
    }
}
