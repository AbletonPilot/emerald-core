import AppKit
import Foundation
@preconcurrency import QuickLookUI
@preconcurrency import EmeraldRustFFI

@MainActor
protocol SelectedStorageItemPresenting: AnyObject {
    func revealInFinder(_ url: URL)
    func presentQuickLook(
        _ url: URL,
        retaining securityScopeLease: SecurityScopedAccessLease?
    ) -> Bool
}

/// Trusted endpoint for the generated callback. A validated path is converted
/// to a URL, scheduled on the MainActor presenter, and never
/// retained, returned, or logged by the adapter.
final class NativeSelectedStorageItemActionAdapter: FfiStorageItemActionCallback, @unchecked Sendable {
    private let presenter: any SelectedStorageItemPresenting

    init(
        presenter: any SelectedStorageItemPresenting = NativeSelectedStorageItemPresenter()
    ) {
        self.presenter = presenter
    }

    func dispatch(action: FfiStorageItemAction, validatedPath: String) -> Bool {
        NativeSelectedStorageItemActionInvocation(
            presenter: presenter,
            securityScopeLease: nil
        ).dispatch(action: action, validatedPath: validatedPath)
    }

    func makeInvocationCallback(
        retaining securityScopeLease: SecurityScopedAccessLease
    ) -> NativeSelectedStorageItemActionInvocation? {
        guard let invocationLease = securityScopeLease.retained() else { return nil }
        return NativeSelectedStorageItemActionInvocation(
            presenter: presenter,
            securityScopeLease: invocationLease
        )
    }

    var retainedValidatedPath: String? { nil }
}

/// Narrow Applications boundary: callers submit only the latest opaque
/// inventory ID. Rust resolves and revalidates the actual bundle path before
/// invoking the trusted native callback.
protocol ApplicationsFinderHandoffService: Sendable {
    func reveal(inventoryID: String) async -> FfiStorageItemActionResult
}

final class LiveApplicationsFinderHandoffService: ApplicationsFinderHandoffService, Sendable {
    private let bridge: EmeraldBridge
    private let callback: NativeSelectedStorageItemActionAdapter

    init(
        bridge: EmeraldBridge = .shared,
        callback: NativeSelectedStorageItemActionAdapter = .init()
    ) {
        self.bridge = bridge
        self.callback = callback
    }

    func reveal(inventoryID: String) async -> FfiStorageItemActionResult {
        await bridge.dispatchInstalledAppFinderHandoff(
            inventoryID: inventoryID,
            callback: callback
        )
    }
}

/// AppKit sees the validated bundle URL only during this callback. No UI model
/// or long-lived Swift state receives the path.
final class NativeInstalledAppIconCallback: FfiInstalledAppIconCallback, Sendable {
    func loadIcon(validatedPath: String) -> Data {
        var isDirectory: ObjCBool = false
        guard validatedPath.hasPrefix("/"),
              URL(fileURLWithPath: validatedPath).pathExtension == "app",
              FileManager.default.fileExists(atPath: validatedPath, isDirectory: &isDirectory),
              isDirectory.boolValue else { return Data() }

        let icon = NSWorkspace.shared.icon(forFile: validatedPath)
        let thumbnail = NSImage(size: NSSize(width: 80, height: 80))
        thumbnail.lockFocus()
        icon.draw(in: NSRect(x: 0, y: 0, width: 80, height: 80),
                  from: .zero, operation: .sourceOver, fraction: 1)
        thumbnail.unlockFocus()
        return thumbnail.tiffRepresentation ?? Data()
    }
}

/// A single callback invocation owns a single root-scope claim. Once native
/// work is scheduled, ownership moves into that Task and cannot be reused by a
/// concurrent or repeated callback.
final class NativeSelectedStorageItemActionInvocation: FfiStorageItemActionCallback, @unchecked Sendable {
    private let lock = NSLock()
    private let presenter: any SelectedStorageItemPresenting
    private var securityScopeLease: SecurityScopedAccessLease?
    private var dispatched = false

    init(
        presenter: any SelectedStorageItemPresenting,
        securityScopeLease: SecurityScopedAccessLease?
    ) {
        self.presenter = presenter
        self.securityScopeLease = securityScopeLease
    }

    func dispatch(action: FfiStorageItemAction, validatedPath: String) -> Bool {
        // Thumbnails go to `ThumbnailPathCapture`; nothing here opens for one.
        guard action != .thumbnail, validatedPath.hasPrefix("/") else { return false }

        if action == .quickLook {
            var isDirectory: ObjCBool = false
            guard FileManager.default.fileExists(
                atPath: validatedPath,
                isDirectory: &isDirectory
            ), !isDirectory.boolValue else {
                return false
            }
        }

        let transfer = lock.withLock { () -> (accepted: Bool, lease: SecurityScopedAccessLease?) in
            guard !dispatched else { return (false, nil) }
            dispatched = true
            defer { securityScopeLease = nil }
            return (true, securityScopeLease)
        }
        guard transfer.accepted else { return false }
        let lease = transfer.lease

        let url = URL(fileURLWithPath: validatedPath)
        switch action {
        case .revealInFinder:
            Task { @MainActor [presenter, url, lease] in
                defer { lease?.release() }
                presenter.revealInFinder(url)
            }
        case .quickLook:
            Task { @MainActor [presenter, url, lease] in
                if !presenter.presentQuickLook(url, retaining: lease) {
                    lease?.release()
                }
            }
        case .copyPath:
            Task { @MainActor [validatedPath, lease] in
                defer { lease?.release() }
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(validatedPath, forType: .string)
            }
        case .thumbnail:
            lease?.release()
        }
        return true
    }

    func cancel() {
        let lease = lock.withLock { () -> SecurityScopedAccessLease? in
            guard !dispatched else { return nil }
            dispatched = true
            defer { securityScopeLease = nil }
            return securityScopeLease
        }
        lease?.release()
    }

    deinit {
        cancel()
    }
}

@MainActor
final class SelectedStorageQuickLookSession {
    private(set) var activePreviewURL: URL?
    private var securityScopeLease: SecurityScopedAccessLease?

    func replace(
        url: URL,
        securityScopeLease: SecurityScopedAccessLease?
    ) {
        let previousLease = self.securityScopeLease
        activePreviewURL = url
        self.securityScopeLease = securityScopeLease
        previousLease?.release()
    }

    func close() {
        let previousLease = securityScopeLease
        activePreviewURL = nil
        securityScopeLease = nil
        previousLease?.release()
    }
}

@MainActor
final class NativeSelectedStorageItemPresenter: NSObject, SelectedStorageItemPresenting {
    private let previewSession = SelectedStorageQuickLookSession()

    nonisolated override init() {
        super.init()
    }

    func revealInFinder(_ url: URL) {
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    func presentQuickLook(
        _ url: URL,
        retaining securityScopeLease: SecurityScopedAccessLease?
    ) -> Bool {
        guard let panel = QLPreviewPanel.shared() else { return false }
        previewSession.replace(url: url, securityScopeLease: securityScopeLease)
        panel.dataSource = self
        panel.delegate = self
        panel.currentPreviewItemIndex = 0
        panel.reloadData()
        panel.makeKeyAndOrderFront(nil)
        return true
    }
}

extension NativeSelectedStorageItemPresenter: @preconcurrency QLPreviewPanelDataSource {
    func numberOfPreviewItems(in panel: QLPreviewPanel!) -> Int {
        previewSession.activePreviewURL == nil ? 0 : 1
    }

    func previewPanel(
        _ panel: QLPreviewPanel!,
        previewItemAt index: Int
    ) -> (any QLPreviewItem)! {
        guard index == 0 else { return nil }
        return previewSession.activePreviewURL as NSURL?
    }
}

extension NativeSelectedStorageItemPresenter: QLPreviewPanelDelegate {
    func windowWillClose(_ notification: Notification) {
        if let panel = notification.object as? QLPreviewPanel {
            panel.dataSource = nil
            panel.delegate = nil
        }
        previewSession.close()
    }
}

/// Receives the path the engine validated for one row thumbnail. It lives only for that
/// render: never shown, kept in a model or logged.
final class ThumbnailPathCapture: FfiStorageItemActionCallback, @unchecked Sendable {
    private let lock = NSLock()
    private var captured: URL?

    var url: URL? { lock.withLock { captured } }

    func dispatch(action: FfiStorageItemAction, validatedPath: String) -> Bool {
        guard action == .thumbnail, validatedPath.hasPrefix("/") else { return false }
        lock.withLock { captured = URL(fileURLWithPath: validatedPath) }
        return true
    }

    /// The file's data is on this Mac: QuickLook reading a cloud placeholder would
    /// download it just to draw an icon.
    static func isLocal(_ url: URL) -> Bool {
        let values = try? url.resourceValues(forKeys: [.isUbiquitousItemKey, .ubiquitousItemDownloadingStatusKey])
        if values?.isUbiquitousItem == true, values?.ubiquitousItemDownloadingStatus != .current { return false }
        var info = stat()
        guard lstat(url.path, &info) == 0 else { return false }
        let dataless: UInt32 = 0x4000_0000  // SF_DATALESS: a File Provider placeholder
        return info.st_flags & dataless == 0
    }
}
