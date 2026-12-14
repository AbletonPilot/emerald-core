import Foundation
import os
@preconcurrency import EmeraldRustFFI

private let logger = Logger(subsystem: "com.emeraldcore.app", category: "Shredder")

/// ViewModel powering ``ShredderView``.
///
/// Owns the queue / security-level / shred-task lifecycle and the
/// path-safety filter that prevents users from feeding system
/// directories into the secure-overwrite engine. The View keeps the
/// AppKit drag-drop and `NSOpenPanel` integration; everything else
/// routes through a named VM method.
@MainActor
final class ShredderViewModel: ObservableObject {

    /// Five-state machine. `completed`/`error` carry payloads; `ready`
    /// is the post-queue-non-empty state where the user picks a
    /// security level. `idle` (empty queue) and `ready` (non-empty
    /// queue) flip automatically as files are added or removed.
    enum FlowState: Equatable {
        case idle
        case ready
        case shredding
        case completed(filesShredded: UInt64, errors: [String])
        case error(String)
    }

    /// A nested value type, so the View's pickers can iterate `.allCases`
    /// off the main actor, and tests can read the per-level pass count
    /// statically.
    enum SecurityLevel: String, CaseIterable, Identifiable {
        case quick = "Quick"
        case standard = "Standard"
        case military = "Military"
        case paranoid = "Paranoid"

        public var id: String { rawValue }

        public var passes: UInt8 {
            switch self {
            case .quick:    return 1
            case .standard: return 3
            case .military: return 7
            case .paranoid: return 35
            }
        }

        public var icon: String {
            switch self {
            case .quick:    return "hare"
            case .standard: return "shield.fill"
            case .military: return "shield.checkered"
            case .paranoid: return "lock.shield.fill"
            }
        }

        public var description: String {
            switch self {
            case .quick:    return "1 pass — Fast, basic overwrite"
            case .standard: return "3 passes — Random + zeros + ones (recommended)"
            case .military: return "7 passes — Repeated overwrite patterns"
            case .paranoid: return "35 passes — Legacy Gutmann pass count"
            }
        }

        /// Localized short name for display; rawValue stays a stable id (and
        /// is pinned by tests), so translating here can't break either.
        public var displayName: String {
            switch self {
            case .quick:    return String(localized: "shredder.securityLevel.quick")
            case .standard: return String(localized: "shredder.securityLevel.standard")
            case .military: return String(localized: "shredder.securityLevel.military")
            case .paranoid: return String(localized: "shredder.securityLevel.paranoid")
            }
        }

        /// Localized long description shown under the level picker. The English
        /// `description` above is kept verbatim for the value-contract tests.
        public var localizedDescription: String {
            switch self {
            case .quick:    return String(localized: "shredder.securityDesc.quick")
            case .standard: return String(localized: "shredder.securityDesc.standard")
            case .military: return String(localized: "shredder.securityDesc.military")
            case .paranoid: return String(localized: "shredder.securityDesc.paranoid")
            }
        }
    }

    /// File queued for shredding. Kept as a struct so it crosses VM
    /// boundaries cleanly. `id` is a UUID rather than the path so
    /// renaming-then-re-adding works without a duplicate-key collision
    /// (path equality is enforced at insert-time via the explicit
    /// equality op).
    struct QueuedFile: Identifiable, Equatable, Hashable {
        let id: UUID
        let url: URL
        let name: String
        let size: UInt64
        let path: String

        init(url: URL) {
            self.id = UUID()
            self.url = url
            self.name = url.lastPathComponent
            self.path = url.path
            // Best-effort size lookup — default to 0 on failure so
            // the row still renders for the user to remove manually.
            let attrs = try? FileManager.default.attributesOfItem(atPath: url.path)
            self.size = (attrs?[.size] as? UInt64) ?? 0
        }

        public static func == (lhs: QueuedFile, rhs: QueuedFile) -> Bool {
            lhs.path == rhs.path
        }

        public func hash(into hasher: inout Hasher) {
            hasher.combine(path)
        }
    }

    // MARK: - Constants

    /// System paths that must never be shredded — overwriting
    /// `/System` or `/usr` can severely damage the OS. Kept as
    /// a `nonisolated` constant so the View and tests share one list
    /// instead of each one cargo-culting their own copy.
    ///
    /// `/var/...` entries are listed once for the canonical form and
    /// once with the `/private` prefix because macOS resolves `/var ↔
    /// /private/var` via `resolvingSymlinksInPath()` — listing both
    /// means a system log path is rejected regardless of which form
    /// the resolver lands on. Bare `/var` is *not* on the list:
    /// `/var/folders/...` is the per-user temp area and a legitimate
    /// shred target.
    nonisolated static let denyListPrefixes: [String] = [
        "/System",
        "/Library",
        "/usr",
        "/bin",
        "/sbin",
        "/etc",
        "/private/etc",
        "/var/log",        "/private/var/log",
        "/var/db",         "/private/var/db",
        "/var/root",       "/private/var/root",
        "/var/audit",      "/private/var/audit",
        "/var/spool",      "/private/var/spool"
    ]

    // MARK: - Published state

    @Published var flowState: FlowState = .idle
    @Published var queuedFiles: [QueuedFile] = []
    /// Matches the Rust Shredder policy: ordinary permanent deletion is the
    /// default; overwrite-based secure deletion is a separate explicit choice.
    @Published var deletionMode: FfiDeletionMode = .permanentDelete
    @Published var securityLevel: SecurityLevel = .standard
    @Published var showConfirmation: Bool = false
    @Published var isDragTargeted: Bool = false
    @Published var showAPFSWarning: Bool = true

    private struct FrozenConfirmation {
        let token: String
        let files: [QueuedFile]
        let deletionMode: FfiDeletionMode
        let securityLevel: SecurityLevel
        let passes: UInt8
        let totalSize: UInt64
    }
    private var frozenConfirmation: FrozenConfirmation?
    private var executedConfirmation: FrozenConfirmation?
    private var confirmationAccepted = false
    private var confirmationRequestID: UUID?

    /// Active shred task — kept on the VM so `cancelShred` and the
    /// View's `.onDisappear` can both reach for the same handle. The
    /// View doesn't need it directly anymore.
    private var activeShredTask: Task<Void, Never>?

    // MARK: - Engine

    private let engine: any EmeraldServiceProtocol

    init(engine: any EmeraldServiceProtocol = EmeraldBridge.shared) {
        self.engine = engine
    }

    // MARK: - Computed

    var totalSize: UInt64 {
        queuedFiles.reduce(0) { $0 + $1.size }
    }

    var isReady: Bool {
        !queuedFiles.isEmpty
    }

    var confirmationCount: Int { frozenConfirmation?.files.count ?? 0 }
    var confirmationTotalSize: UInt64 { frozenConfirmation?.totalSize ?? 0 }
    var confirmationDeletionMode: FfiDeletionMode? { frozenConfirmation?.deletionMode }
    var confirmationSecurityLevel: SecurityLevel? { frozenConfirmation?.securityLevel }
    var confirmationPasses: UInt8 { frozenConfirmation?.passes ?? 0 }
    var operationDeletionMode: FfiDeletionMode {
        executedConfirmation?.deletionMode ?? deletionMode
    }
    var operationSecurityLevel: SecurityLevel {
        executedConfirmation?.securityLevel ?? securityLevel
    }
    var operationPasses: UInt8 {
        executedConfirmation?.passes ?? (deletionMode == .secureDelete ? securityLevel.passes : 0)
    }

    // MARK: - Path safety
    //
    // Keep the safety filter on the VM so it's testable. The View
    // calls `addFiles(from:)` and the VM enforces the policy — there
    // is no path that lets an unfiltered URL into `queuedFiles`.

    /// Whether `url` is safe to add to the shred queue. Rejects
    /// system paths, `.app` bundles (whole-app shredding is too
    /// destructive to expose as a feature), symlinks pointing outside
    /// allowed paths, and directories (the engine works on regular
    /// files only).
    nonisolated static func isShreddable(_ url: URL, fileManager: FileManager = .default) -> Bool {
        // Resolve symlinks so users can't bypass the deny-list with
        // a symlink they made themselves.
        let resolved = url.resolvingSymlinksInPath()

        for denied in denyListPrefixes where resolved.path.hasPrefix(denied) {
            return false
        }

        if resolved.pathExtension == "app" {
            return false
        }

        var isDir: ObjCBool = false
        guard fileManager.fileExists(atPath: resolved.path, isDirectory: &isDir),
              !isDir.boolValue else {
            return false
        }

        return true
    }

    /// Add every URL from `urls` that passes ``isShreddable`` and
    /// isn't already in the queue. Returns the count actually added
    /// so the View can decide whether to show "rejected N files"
    /// feedback.
    @discardableResult
    func addFiles(from urls: [URL]) -> Int {
        let newFiles = urls
            .compactMap { url -> QueuedFile? in
                guard Self.isShreddable(url) else { return nil }
                return QueuedFile(url: url.resolvingSymlinksInPath())
            }
            .filter { newFile in
                !queuedFiles.contains(where: { $0.path == newFile.path })
            }

        guard !newFiles.isEmpty else { return 0 }

        queuedFiles.append(contentsOf: newFiles)
        if flowState == .idle {
            flowState = .ready
        }
        return newFiles.count
    }

    func removeFile(_ file: QueuedFile) {
        queuedFiles.removeAll { $0.id == file.id }
        // Empty queue → idle. The View's old `.onChange` handler did
        // this; centralising it on the VM means tests can verify the
        // transition without driving SwiftUI.
        if queuedFiles.isEmpty && flowState == .ready {
            flowState = .idle
        }
    }

    func clearAll() {
        queuedFiles.removeAll()
        flowState = .idle
    }

    func dismissAPFSWarning() {
        showAPFSWarning = false
    }

    // MARK: - Confirmation routing

    func requestShred() async {
        guard !queuedFiles.isEmpty else { return }
        let files = queuedFiles
        let mode = deletionMode
        let level = securityLevel
        let passes: UInt8
        switch mode {
        case .permanentDelete: passes = 0
        case .secureDelete: passes = level.passes
        case .trash, .quarantine, .platformManaged, .transform:
            flowState = .error(String(localized: "deletionMode.rescanRequired"))
            return
        }
        let requestID = UUID()
        confirmationRequestID = requestID
        do {
            let token = try await engine.prepareShredFiles(
                paths: files.map(\.path),
                passes: passes
            )
            guard confirmationRequestID == requestID else {
                _ = await engine.revokeShredFiles(token: token)
                return
            }
            frozenConfirmation = FrozenConfirmation(
                token: token,
                files: files,
                deletionMode: mode,
                securityLevel: level,
                passes: passes,
                totalSize: files.reduce(0) { $0 + $1.size }
            )
            confirmationAccepted = false
            showConfirmation = true
        } catch {
            guard confirmationRequestID == requestID else { return }
            flowState = .error(error.emeraldUserMessage)
        }
    }

    func confirmationPresentationChanged(_ isPresented: Bool) {
        showConfirmation = isPresented
        guard !isPresented else { return }
        if confirmationAccepted {
            confirmationAccepted = false
        } else {
            clearConfirmation(revoke: true)
        }
    }

    func cancelConfirmation() {
        showConfirmation = false
        clearConfirmation(revoke: true)
    }

    private func clearConfirmation(revoke: Bool) {
        confirmationRequestID = nil
        let token = frozenConfirmation?.token
        frozenConfirmation = nil
        guard revoke, let token else { return }
        Task { [engine] in _ = await engine.revokeShredFiles(token: token) }
    }

    // MARK: - Shred

    /// Kick off the shred task. Stores the task handle so
    /// ``cancelShred`` (the in-flight cancel button) and the View's
    /// `.onDisappear` can both cancel it cleanly.
    func executeShred() {
        guard let confirmation = frozenConfirmation else { return }
        executedConfirmation = confirmation
        confirmationAccepted = true
        showConfirmation = false
        frozenConfirmation = nil
        confirmationRequestID = nil

        flowState = .shredding

        activeShredTask = Task { [weak self, engine] in
            do {
                let result = try await engine.executeShredFiles(token: confirmation.token)
                guard let self else { return }
                if Task.isCancelled {
                    self.flowState = self.queuedFiles.isEmpty ? .idle : .ready
                } else {
                    self.flowState = .completed(
                        filesShredded: result.filesShredded,
                        errors: result.errors
                    )
                }
            } catch {
                guard let self else { return }
                if Task.isCancelled {
                    self.flowState = self.queuedFiles.isEmpty ? .idle : .ready
                } else {
                    logger.error("shredFiles failed: \(error.emeraldUserMessage)")
                    self.flowState = .error(error.emeraldUserMessage)
                }
            }
        }
    }

    /// Cancel the in-flight shred task and snap the flow back to
    /// `idle` (empty queue) or `ready` (queue still populated).
    func cancelShred() {
        activeShredTask?.cancel()
        activeShredTask = nil
        flowState = queuedFiles.isEmpty ? .idle : .ready
    }

    /// Called from the View's `.onDisappear` so a navigation-away
    /// during shredding doesn't leave the engine running.
    func onDisappear() {
        clearConfirmation(revoke: true)
        activeShredTask?.cancel()
        activeShredTask = nil
    }

    // MARK: - Reset

    /// "Shred More Files" / "Try Again" tap from the completed/error
    /// screens. Clears the queue and snaps to `idle`.
    func restartFlow() {
        clearConfirmation(revoke: true)
        executedConfirmation = nil
        queuedFiles.removeAll()
        flowState = .idle
    }
}
