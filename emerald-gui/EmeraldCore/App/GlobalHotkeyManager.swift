import AppKit
import os

/// Manages the global keyboard shortcut **⌃⌥⌘E** for toggling the menu bar popover.
///
/// Registers two complementary `NSEvent` monitors:
/// - **Global**: fires when another application is focused (requires Accessibility permission).
/// - **Local**: fires when Emerald Core itself is focused.
///
/// When the shortcut is detected, posts ``toggleNotification`` on the main queue.
/// The ``AppDelegate`` observes this notification and toggles the `NSPopover`.
///
/// ## Security Consideration
/// Global keyboard monitoring requires Accessibility permission. If the permission
/// is not granted, only the local monitor (in-app) will function. A warning is logged
/// but the app continues to operate normally.
final class GlobalHotkeyManager {

    // MARK: - Constants

    /// Notification posted when the global shortcut ⌃⌥⌘E is pressed.
    static let toggleNotification = Notification.Name("com.emeraldcore.toggleMenuBarPopover")

    /// Virtual keycode for the E key.
    private static let keyCodeE: UInt16 = 14

    /// Required modifier combination: Control + Option + Command.
    private static let requiredModifiers: NSEvent.ModifierFlags = [.control, .option, .command]

    private static let logger = Logger(subsystem: "com.emeraldcore.app", category: "Hotkey")

    // MARK: - State

    private var globalMonitor: Any?
    private var localMonitor: Any?

    // MARK: - Lifecycle

    /// Register both global and local event monitors.
    func start() {
        guard globalMonitor == nil, localMonitor == nil else {
            Self.logger.debug("Hotkey monitors already active — skipping registration")
            return
        }

        // Global monitor: fires when OTHER apps are focused.
        // Returns nil if Accessibility permission is not granted.
        globalMonitor = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
            self?.handleKeyEvent(event)
        }

        // Local monitor: fires when OUR app is focused.
        localMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            if self?.isTargetShortcut(event) == true {
                self?.handleKeyEvent(event)
                return nil // Consume the event so it doesn't propagate
            }
            return event
        }

        if globalMonitor != nil {
            Self.logger.info("Global hotkey ⌃⌥⌘E registered (global + local)")
        } else {
            Self.logger.warning(
                "Global hotkey monitor unavailable — Accessibility permission required. Local (in-app) shortcut is still active."
            )
        }
    }

    /// Remove all event monitors.
    func stop() {
        if let global = globalMonitor {
            NSEvent.removeMonitor(global)
            globalMonitor = nil
        }
        if let local = localMonitor {
            NSEvent.removeMonitor(local)
            localMonitor = nil
        }
        Self.logger.info("Global hotkey monitors removed")
    }

    deinit {
        stop()
    }

    // MARK: - Event Handling

    /// Check whether the given event matches ⌃⌥⌘E.
    private func isTargetShortcut(_ event: NSEvent) -> Bool {
        guard event.keyCode == Self.keyCodeE else { return false }
        // Mask to device-independent flags only (ignore caps-lock, function, etc.)
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        return flags == Self.requiredModifiers
    }

    /// Post the toggle notification on the main queue if the event matches.
    private func handleKeyEvent(_ event: NSEvent) {
        guard isTargetShortcut(event) else { return }
        Self.logger.debug("Global shortcut ⌃⌥⌘E triggered")
        DispatchQueue.main.async {
            NotificationCenter.default.post(name: Self.toggleNotification, object: nil)
        }
    }
}
