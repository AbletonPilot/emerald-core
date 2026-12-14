import AppKit
import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "BrokenLoginItems")

/// ViewModel powering ``BrokenLoginItemsView``.
///
/// Owns a **detection-only** scan of macOS's Background Task Management (BTM)
/// database for login items, launch agents, and background services whose
/// target executable or app bundle no longer exists. These leak login noise
/// ("an item was added…") long after the owning app is gone.
///
/// There is deliberately no in-app removal: safely deleting a BTM record is a
/// privileged, fragile operation that Apple routes through System Settings →
/// General → Login Items. The View surfaces the orphans and opens that pane so
/// the user can remove them — see ``openLoginItemsSettings()``.
@MainActor
final class BrokenLoginItemsViewModel: ObservableObject {

    enum FlowState: Equatable {
        case idle
        case scanning
        case loaded
        case error(String)
    }

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var scanResult: FfiBrokenLoginItemsResult?

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    var items: [FfiBrokenLoginItem] { scanResult?.items ?? [] }

    var totalScanned: UInt32 { scanResult?.totalScanned ?? 0 }

    // MARK: - Scan

    func startScan() async {
        flowState = .scanning
        do {
            let result = try await engine.scanBrokenLoginItems()
            scanResult = result
            flowState = .loaded
        } catch {
            logger.error("scanBrokenLoginItems failed: \(error.emeraldUserMessage)")
            flowState = .error(error.emeraldUserMessage)
        }
    }

    /// Open System Settings → General → Login Items so the user can remove the
    /// orphaned entries. Safe BTM removal is user-driven, not programmatic.
    func openLoginItemsSettings() {
        guard let url = URL(string: "x-apple.systempreferences:com.apple.LoginItems-Settings.extension") else {
            logger.error("Failed to build Login Items settings URL")
            return
        }
        NSWorkspace.shared.open(url)
    }
}
