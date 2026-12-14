import SwiftUI

/// Lightweight overlay toast with a single "Undo" affordance.
///
/// Used after destructive operations that move items to the system Trash —
/// the user can recover the action within a short window without diving into
/// Finder. Auto-dismisses after ``dismissAfter`` seconds when no Undo is
/// pressed.
///
/// Attach via the ``View/undoToast(_:onUndo:)`` modifier so the overlay sits
/// inside the host view's coordinate space and inherits its safe-area padding:
///
/// ```swift
/// @State private var pendingUndo: UndoToast.State?
///
/// var body: some View {
///     content
///         .undoToast($pendingUndo) {
///             // restore deleted paths from Trash, refresh state, …
///         }
/// }
///
/// // After deletion:
/// pendingUndo = .init(
///     message: "Moved \(count) items to Trash",
///     icon: "trash",
///     accent: Theme.cleanup
/// )
/// ```
struct UndoToast: View {

    /// Snapshot describing a single toast occurrence. Treated as immutable;
    /// callers replace the binding with a new value to swap toasts.
    struct State: Equatable {
        var message: String
        var icon: String = "trash"
        var accent: Color = Theme.cleanup
        var dismissAfter: TimeInterval = 6
    }

    let state: State
    let onUndo: () -> Void
    let onDismiss: () -> Void

    var body: some View {
        HStack(spacing: Theme.Spacing.md) {
            Image(systemName: state.icon)
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(state.accent)

            Text(state.message)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textPrimary)
                .lineLimit(2)

            Spacer(minLength: Theme.Spacing.md)

            Button {
                onUndo()
                onDismiss()
            } label: {
                Text(String(localized: "undo.button"))
                    .font(Theme.Font.body.weight(.semibold))
                    .foregroundStyle(state.accent)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(format: String(localized: "undo.a11y"), state.message))

            Button {
                onDismiss()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Theme.textSecondary)
                    .padding(6)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: "common.dismiss"))
        }
        .padding(.horizontal, Theme.Spacing.lg)
        .padding(.vertical, Theme.Spacing.md)
        .background(
            RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                .fill(Theme.surfaceElevated)
                .shadow(color: .black.opacity(0.18), radius: 12, x: 0, y: 4)
        )
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.md, style: .continuous)
                .stroke(Theme.divider, lineWidth: 0.5)
        )
        .frame(maxWidth: 480)
        .accessibilityElement(children: .contain)
    }
}

private struct UndoToastModifier: ViewModifier {
    @Binding var state: UndoToast.State?
    let onUndo: () -> Void
    @State private var dismissTask: Task<Void, Never>?

    func body(content: Content) -> some View {
        content.overlay(alignment: .bottom) {
            if let value = state {
                UndoToast(
                    state: value,
                    onUndo: onUndo,
                    onDismiss: dismiss
                )
                .padding(.horizontal, Theme.Spacing.xl)
                .padding(.bottom, Theme.Spacing.xl)
                .motionAwareTransition(.move(edge: .bottom).combined(with: .opacity))
                .onAppear { scheduleAutoDismiss(for: value) }
                .onDisappear { dismissTask?.cancel() }
            }
        }
        .motionAwareAnimation(.easeOut(duration: 0.25), value: state)
    }

    private func scheduleAutoDismiss(for value: UndoToast.State) {
        dismissTask?.cancel()
        let delay = value.dismissAfter
        dismissTask = Task {
            try? await Task.sleep(nanoseconds: UInt64(delay * 1_000_000_000))
            if !Task.isCancelled {
                await MainActor.run { dismiss() }
            }
        }
    }

    private func dismiss() {
        dismissTask?.cancel()
        dismissTask = nil
        state = nil
    }
}

extension View {
    /// Overlay an Undo toast at the bottom of the receiver. The toast is
    /// shown while ``state`` is non-nil and auto-dismisses after the value's
    /// `dismissAfter`. Pressing Undo invokes ``onUndo`` then clears the
    /// binding; pressing the close glyph just clears the binding.
    func undoToast(
        _ state: Binding<UndoToast.State?>,
        onUndo: @escaping () -> Void
    ) -> some View {
        modifier(UndoToastModifier(state: state, onUndo: onUndo))
    }
}

// MARK: - Previews

#Preview("Trash undo") {
    StatefulPreviewWrapper(UndoToast.State?.some(.init(
        message: "Moved 12 items to Trash",
        accent: Theme.cleanup
    ))) { binding in
        Color.gray.opacity(0.1)
            .undoToast(binding) { print("undo!") }
    }
    .frame(width: 720, height: 360)
}

#Preview("No toast") {
    StatefulPreviewWrapper(UndoToast.State?.none) { binding in
        VStack {
            Button("Show toast") {
                binding.wrappedValue = .init(
                    message: "Moved 3 files to Trash",
                    accent: Theme.cleanup
                )
            }
            Spacer()
        }
        .padding()
        .undoToast(binding) { print("undo!") }
    }
    .frame(width: 720, height: 360)
}

private struct StatefulPreviewWrapper<Value, Content: View>: View {
    @State private var value: Value
    let content: (Binding<Value>) -> Content

    init(_ initial: Value, @ViewBuilder content: @escaping (Binding<Value>) -> Content) {
        _value = SwiftUI.State(initialValue: initial)
        self.content = content
    }

    var body: some View {
        content($value)
    }
}
