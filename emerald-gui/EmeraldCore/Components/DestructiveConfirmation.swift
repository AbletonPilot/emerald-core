import SwiftUI
import EmeraldRustFFI

struct DeletionModeSelector: View {
    let modes: [FfiDeletionMode]
    @Binding var selection: FfiDeletionMode

    var body: some View {
        Picker(String(localized: "deletionMode.selector.label"), selection: $selection) {
            ForEach(modes, id: \.self) { mode in
                Label(mode.deletionTitle, systemImage: mode.deletionIcon).tag(mode)
            }
        }
        .pickerStyle(.menu)
        // The chosen method stays readable; a search field beside it gives way instead.
        .fixedSize()
        .accessibilityLabel(String(localized: "deletionMode.selector.label"))
    }
}

/// View modifier that adds a standard destructive confirmation dialog.
///
/// Reduces the boilerplate around `confirmationDialog`'s required
/// `actions: { Button(role: .destructive) … Button("Cancel", role: .cancel) … }
/// message: { Text(…) }` triplet for the very common case of "ask before
/// deleting / cleaning". Provides built-in Cancel handling and consistent
/// titling.
///
/// ```swift
/// .destructiveConfirmation(
///     "Clean \(selectedPaths.count) items?",
///     message: "This will permanently remove the selected files.",
///     confirmTitle: "Clean",
///     isPresented: $showCleanConfirmation
/// ) {
///     Task { await performClean() }
/// }
/// ```
///
/// For multi-button dialogs (e.g., `Quit and Clean` / `Skip Running`), keep
/// using `.confirmationDialog` directly — this modifier targets the common
/// "destructive primary + cancel" shape.
struct DestructiveConfirmationModifier: ViewModifier {
    let title: String
    let message: String
    let confirmTitle: String
    let cancelTitle: String
    @Binding var isPresented: Bool
    let onCancel: (() -> Void)?
    let onConfirm: () -> Void

    func body(content: Content) -> some View {
        content.confirmationDialog(
            title,
            isPresented: $isPresented,
            titleVisibility: .visible
        ) {
            Button(confirmTitle, role: .destructive, action: onConfirm)
            Button(cancelTitle, role: .cancel) {
                onCancel?()
            }
        } message: {
            Text(message)
        }
    }
}

extension View {
    /// Attach a destructive confirmation dialog with a single primary action.
    ///
    /// - Parameters:
    ///   - title: Headline shown by the dialog.
    ///   - message: Supporting copy that explains the consequence (irreversible,
    ///     amount of data affected, …).
    ///   - confirmTitle: Label for the destructive button (default: "Delete").
    ///   - cancelTitle: Label for the cancel button (default: "Cancel").
    ///   - isPresented: Binding driving dialog visibility.
    ///   - onCancel: Optional cleanup that fires when the user cancels (e.g.,
    ///     resetting a `pendingSingle…` selection).
    ///   - onConfirm: Action invoked when the user accepts the destructive
    ///     primary button.
    func destructiveConfirmation(
        _ title: String,
        message: String,
        confirmTitle: String = String(localized: "common.delete"),
        cancelTitle: String = String(localized: "Cancel"),
        isPresented: Binding<Bool>,
        onCancel: (() -> Void)? = nil,
        onConfirm: @escaping () -> Void
    ) -> some View {
        modifier(DestructiveConfirmationModifier(
            title: title,
            message: message,
            confirmTitle: confirmTitle,
            cancelTitle: cancelTitle,
            isPresented: isPresented,
            onCancel: onCancel,
            onConfirm: onConfirm
        ))
    }
}
