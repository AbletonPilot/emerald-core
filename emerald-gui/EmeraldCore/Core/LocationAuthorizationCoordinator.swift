import CoreLocation
import Foundation
import os

/// Authorization-status surface used by ``WiFiInfoProvider`` to decide
/// whether SSID / BSSID can be read on macOS 14 (Sonoma) and later.
///
/// Apple gates `CWInterface.ssid()` / `bssid()` behind Core Location
/// "When In Use" permission starting in macOS 14, citing user-tracking
/// concerns. On older macOS releases (pre-14) the SSID is readable
/// without authorization, but requesting it there is harmless — the
/// coordinator simply observes `notDetermined → authorizedWhenInUse`
/// once and then no-ops on subsequent calls.
public protocol LocationAuthorizationCoordinating: Sendable {
    /// Current `CLAuthorizationStatus`, read on the main actor.
    func currentStatus() async -> CLAuthorizationStatus

    /// Trigger the system permission prompt if status is
    /// `.notDetermined`. No-op otherwise. Awaits the delegate
    /// callback so callers can branch on the resolved status.
    func ensureAuthorization() async
}

extension CLAuthorizationStatus {
    /// True iff the app may read precise Wi-Fi network identifiers
    /// (SSID / BSSID) under the macOS 14+ privacy model.
    public var allowsWiFiIdentifierAccess: Bool {
        switch self {
        case .authorizedAlways, .authorizedWhenInUse: return true
        default: return false
        }
    }
}

/// Default `CLLocationManager`-backed coordinator. Safe to share as a
/// process-wide singleton. Universal: `CoreLocation` ships with every
/// macOS the project supports (14+) and runs on Intel and Apple
/// Silicon without architecture-specific code paths.
public final class CoreLocationCoordinator: NSObject, LocationAuthorizationCoordinating, @unchecked Sendable {

    private let manager: CLLocationManager
    private let lock = NSLock()
    private var pendingContinuation: CheckedContinuation<Void, Never>?
    private let logger = Logger(subsystem: "com.emeraldcore.app", category: "location")

    public override init() {
        // CLLocationManager() must be created on a thread with a run
        // loop; the main thread always has one. Callers that already
        // sit on @MainActor (e.g. MenuBarViewModel.init) satisfy this
        // implicitly.
        self.manager = CLLocationManager()
        super.init()
        self.manager.delegate = self
    }

    public func currentStatus() async -> CLAuthorizationStatus {
        await MainActor.run { manager.authorizationStatus }
    }

    public func ensureAuthorization() async {
        let status = await currentStatus()
        guard status == .notDetermined else { return }

        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            lock.lock()
            // If two callers race the first prompt, only the first
            // gets a real continuation; the second resumes
            // immediately so it doesn't dangle forever.
            if pendingContinuation != nil {
                lock.unlock()
                continuation.resume()
                return
            }
            pendingContinuation = continuation
            lock.unlock()

            Task { @MainActor in
                self.logger.info("Requesting Location-when-in-use authorization for Wi-Fi SSID access")
                self.manager.requestWhenInUseAuthorization()
            }
        }
    }

    private func resumePending() {
        lock.lock()
        let cont = pendingContinuation
        pendingContinuation = nil
        lock.unlock()
        cont?.resume()
    }
}

extension CoreLocationCoordinator: CLLocationManagerDelegate {

    public func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        let raw = manager.authorizationStatus.rawValue
        logger.info("Location authorization changed: \(raw, privacy: .public)")
        resumePending()
    }
}
