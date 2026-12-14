import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "SystemExtensions")

/// ViewModel powering ``SystemExtensionsView``.
///
/// Inventories installed macOS **System Extensions** (DriverKit drivers,
/// Network Extensions, Endpoint Security agents) grouped by category, and
/// exposes a **per-extension**, heavily-guarded deactivation action. Distinct
/// from ``ExtensionsView`` (Safari / browser / Spotlight app extensions).
///
/// ## Safety posture
///
/// A system extension is not junk — deactivating the wrong one can disable a
/// VPN, an antivirus, or a driver. So this screen is inventory-first and the
/// deactivation path is guarded on both sides:
///
/// - **Endpoint Security extensions are never deactivatable** here
///   (`securityCritical == true`). The UI offers no deactivate action for them;
///   the core also refuses server-side as a backstop.
/// - Deactivation is **per-bundle and opt-in**, always behind a confirmation.
///   A real run triggers the **native administrator prompt**
///   (`systemextensionsctl uninstall`); the core re-checks a fresh scan and
///   requires shell-safe identifiers before touching anything.
/// - Refusals and failures come back in `FfiDeactivateResult.errors` and are
///   surfaced to the user, never swallowed. On success the inventory is
///   re-scanned so the list reflects reality.
@MainActor
final class SystemExtensionsViewModel: ObservableObject {

    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case error(String)
    }

    /// Category groups, ordered most-security-relevant first. Matches the
    /// `category` strings the core emits.
    static let categoryOrder = [
        "Endpoint Security",
        "Network Extension",
        "Driver Extension",
        "Other"
    ]

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var scanResult: FfiSystemExtensionsResult?
    /// The extension awaiting deactivation confirmation (drives the dialog).
    @Published var pendingDeactivation: FfiSystemExtension?
    @Published var showDeactivateConfirmation: Bool = false
    /// Bundle ID of the extension currently being deactivated — in-flight guard
    /// and per-row spinner source.
    @Published var deactivatingBundleId: String?
    /// A refusal / failure message from the last deactivation, shown as an alert.
    @Published var deactivateError: String?

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Derived data

    var extensions: [FfiSystemExtension] { scanResult?.extensions ?? [] }
    var isEmpty: Bool { extensions.isEmpty }

    /// Extensions grouped by category in ``categoryOrder``. Only non-empty
    /// groups are returned; an unrecognized category (should not happen — the
    /// core normalizes to the four known labels) is appended under "Other".
    var groupedExtensions: [(category: String, items: [FfiSystemExtension])] {
        Self.categoryOrder.compactMap { category in
            let items = extensions.filter { normalizedCategory($0.category) == category }
            return items.isEmpty ? nil : (category, items)
        }
    }

    private func normalizedCategory(_ raw: String) -> String {
        Self.categoryOrder.contains(raw) ? raw : "Other"
    }

    /// Whether this extension can be deactivated by this tool. Endpoint Security
    /// agents are never deactivatable here.
    func canDeactivate(_ ext: FfiSystemExtension) -> Bool { !ext.securityCritical }

    /// Count of extensions the user could deactivate — drives the header summary.
    var deactivatableCount: Int { extensions.filter { !$0.securityCritical }.count }

    /// True while any deactivation is in flight.
    var isDeactivating: Bool { deactivatingBundleId != nil }

    // MARK: - Scan

    func startScan() async {
        flowState = .scanning
        deactivateError = nil
        do {
            let result = try await engine.scanSystemExtensions()
            scanResult = result
            flowState = .loaded
        } catch {
            logger.error("scanSystemExtensions failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    // MARK: - Deactivation

    /// Ask to deactivate `ext`. No-op for security-critical extensions.
    func requestDeactivate(_ ext: FfiSystemExtension) {
        guard canDeactivate(ext) else { return }
        pendingDeactivation = ext
        showDeactivateConfirmation = true
    }

    func cancelDeactivate() {
        pendingDeactivation = nil
        showDeactivateConfirmation = false
    }

    /// Confirm and run the pending deactivation. Triggers the native admin
    /// prompt (real run). On success re-scans; on refusal/failure surfaces the
    /// message. Re-entrancy-guarded so a re-fired confirmation cannot launch a
    /// second concurrent deactivation.
    func confirmDeactivate() async {
        guard let ext = pendingDeactivation else { return }
        guard deactivatingBundleId == nil else { return }
        deactivatingBundleId = ext.bundleId
        pendingDeactivation = nil
        defer { deactivatingBundleId = nil }
        do {
            let result = try await engine.deactivateSystemExtension(bundleId: ext.bundleId, dryRun: false)
            if let firstError = result.errors.first {
                // A refusal or failure — surface it verbatim, do not pretend success.
                deactivateError = firstError
            } else if result.deactivated >= 1 {
                // Re-scan so the inventory reflects the new state.
                await startScan()
            }
        } catch {
            logger.error("deactivateSystemExtension failed: \(error.emeraldUserMessage)")
            deactivateError = error.emeraldUserMessage
        }
    }
}
