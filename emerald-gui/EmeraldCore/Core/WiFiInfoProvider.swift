import CoreWLAN
import Foundation
import os

/// Native, framework-backed Wi-Fi snapshot. Mirrors the historical
/// shape used by ``MenuBarViewModel`` so downstream rendering code
/// keeps working unchanged across the data-source migration.
///
/// `nil` SSID / BSSID means the user has not granted Core Location
/// permission (macOS 14+ privacy gate). Other fields (RSSI, channel,
/// transmit rate, security) remain readable in that case so the menu
/// bar can still display "Connected" with a signal indicator.
public struct WiFiSnapshot: Sendable, Equatable {
    public let ssid: String?
    public let bssid: String?
    public let rssi: Int
    public let noise: Int
    public let channel: UInt32
    public let txRate: Double
    public let security: String
    public let signalQuality: UInt8

    public init(
        ssid: String?,
        bssid: String?,
        rssi: Int,
        noise: Int,
        channel: UInt32,
        txRate: Double,
        security: String,
        signalQuality: UInt8
    ) {
        self.ssid = ssid
        self.bssid = bssid
        self.rssi = rssi
        self.noise = noise
        self.channel = channel
        self.txRate = txRate
        self.security = security
        self.signalQuality = signalQuality
    }
}

/// Source of Wi-Fi information for the menu-bar surface.
///
/// Implementations must be `Sendable` because the menu-bar view model
/// is `@MainActor` and shapes its data flow as `async let` for
/// parallel acquisition with other system signals.
public protocol WiFiInfoProviding: Sendable {
    /// Current snapshot, or `nil` if Wi-Fi is off / hardware absent.
    func snapshot() async -> WiFiSnapshot?
}

/// Production provider backed by Apple's `CWWiFiClient`. Works on
/// every macOS the project supports (14+) and on both Intel and
/// Apple Silicon — `CoreWLAN` is part of the system frameworks and
/// has no architecture-specific code paths.
///
/// SSID / BSSID disclosure has been gated by Core Location since
/// macOS 14, so the first call lazily prompts the user for
/// `When In Use` authorization. Subsequent calls reuse the resolved
/// status. RSSI / channel / transmit rate / security come back
/// regardless of authorization, so the UI can still report
/// "connected" with a signal bar even when the user denies Location.
public actor CoreWLANWiFiInfoProvider: WiFiInfoProviding {

    private let client: CWWiFiClient
    private let locationCoordinator: any LocationAuthorizationCoordinating
    private let logger = Logger(subsystem: "com.emeraldcore.app", category: "wifi")

    public init(
        locationCoordinator: any LocationAuthorizationCoordinating = CoreLocationCoordinator(),
        client: CWWiFiClient = .shared()
    ) {
        self.client = client
        self.locationCoordinator = locationCoordinator
    }

    public func snapshot() async -> WiFiSnapshot? {
        guard let interface = client.interface() else {
            logger.debug("No CoreWLAN interface available — Wi-Fi hardware absent")
            return nil
        }
        guard interface.powerOn() else {
            logger.debug("Wi-Fi radio is powered off")
            return nil
        }

        // First-call permission prompt; subsequent calls return
        // immediately once the status is non-`notDetermined`.
        await locationCoordinator.ensureAuthorization()
        let canReadIdentifiers = await locationCoordinator
            .currentStatus()
            .allowsWiFiIdentifierAccess

        let rssi = interface.rssiValue()
        let noise = interface.noiseMeasurement()
        let channel = UInt32(interface.wlanChannel()?.channelNumber ?? 0)
        let txRate = interface.transmitRate()
        let security = interface.security().displayName

        let ssid = canReadIdentifiers ? Self.nonEmpty(interface.ssid()) : nil
        let bssid = canReadIdentifiers ? Self.nonEmpty(interface.bssid()) : nil

        // Treat as "not connected" only if every signal is missing.
        // RSSI 0 + 0 channel + missing identifiers ≡ unassociated.
        if rssi == 0 && channel == 0 && ssid == nil && bssid == nil {
            return nil
        }

        return WiFiSnapshot(
            ssid: ssid,
            bssid: bssid,
            rssi: rssi,
            noise: noise,
            channel: channel,
            txRate: txRate,
            security: security,
            signalQuality: Self.rssiToQuality(rssi)
        )
    }

    private static func nonEmpty(_ s: String?) -> String? {
        guard let s, !s.isEmpty else { return nil }
        return s
    }

    /// Convert RSSI (dBm) to a 0–100 quality percentage. Mirrors the
    /// previous Rust implementation so the menu-bar quality indicator
    /// stays consistent during the cross-language transition.
    static func rssiToQuality(_ rssi: Int) -> UInt8 {
        guard rssi != 0 else { return 0 }
        let clamped = max(-100, min(-30, rssi))
        let q = Double(clamped + 100) / 70.0 * 100.0
        return UInt8(min(100.0, max(0.0, q.rounded())))
    }
}

private extension CWSecurity {
    var displayName: String {
        switch self {
        case .none: return "Open"
        case .WEP: return "WEP"
        case .wpaPersonal: return "WPA Personal"
        case .wpaPersonalMixed: return "WPA/WPA2 Personal"
        case .wpa2Personal: return "WPA2 Personal"
        case .wpa3Personal: return "WPA3 Personal"
        case .wpa3Transition: return "WPA2/WPA3 Personal"
        case .wpaEnterprise: return "WPA Enterprise"
        case .wpaEnterpriseMixed: return "WPA/WPA2 Enterprise"
        case .wpa2Enterprise: return "WPA2 Enterprise"
        case .wpa3Enterprise: return "WPA3 Enterprise"
        case .personal: return "Personal"
        case .enterprise: return "Enterprise"
        case .dynamicWEP: return "Dynamic WEP"
        case .OWE: return "Enhanced Open"
        case .oweTransition: return "Enhanced Open (transition)"
        case .unknown: return "Unknown"
        @unknown default: return "Unknown"
        }
    }
}
