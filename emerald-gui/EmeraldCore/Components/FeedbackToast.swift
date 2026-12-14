import SwiftUI

/// Lightweight transient feedback toast for non-undoable outcomes
/// (clipboard copy result, error surfaces from background work, etc).
///
/// Distinct from ``UndoToast`` — there is no Undo affordance, only an
/// info/success/error severity tint and a close glyph. Auto-dismisses
/// after ``State/dismissAfter`` seconds.
///
/// Publish from any view via ``AppState/feedback`` — the modifier wired
/// at the application root renders a single toast at a time, replacing
/// the previous occurrence on update:
///
/// ```swift
/// @Environment(AppState.self) private var appState
///
/// // After an action whose result the user should see:
/// appState.feedback = .success("Path copied")
/// appState.feedback = .error("File no longer exists")
/// ```
struct FeedbackToast: View {

    enum Severity: Equatable {
        case info
        case success
        case error

        var icon: String {
            switch self {
            case .info:    return "info.circle.fill"
            case .success: return "checkmark.circle.fill"
            case .error:   return "exclamationmark.triangle.fill"
            }
        }

        var accent: Color {
            switch self {
            case .info:    return Theme.info
            case .success: return Theme.success
            case .error:   return Theme.danger
            }
        }
    }

    /// Snapshot describing a single toast occurrence.
    struct State: Equatable {
        var message: String
        var severity: Severity = .info
        var dismissAfter: TimeInterval = 3

        static func info(_ message: String) -> State {
            State(message: message, severity: .info)
        }
        static func success(_ message: String) -> State {
            State(message: message, severity: .success)
        }
        static func error(_ message: String) -> State {
            State(message: message, severity: .error, dismissAfter: 5)
        }
    }

    let state: State
    let onDismiss: () -> Void

    var body: some View {
        HStack(spacing: Theme.Spacing.md) {
            Image(systemName: state.severity.icon)
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(state.severity.accent)

            Text(state.message)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textPrimary)
                .lineLimit(3)
                .fixedSize(horizontal: false, vertical: true)

            Spacer(minLength: Theme.Spacing.md)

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
        .accessibilityLabel("\(severityLabel): \(state.message)")
    }

    private var severityLabel: String {
        switch state.severity {
        case .info:    return String(localized: "toast.info")
        case .success: return String(localized: "toast.success")
        case .error:   return String(localized: "toast.error")
        }
    }
}

private struct FeedbackToastModifier: ViewModifier {
    @Binding var state: FeedbackToast.State?
    @SwiftUI.State private var dismissTask: Task<Void, Never>?

    func body(content: Content) -> some View {
        content.overlay(alignment: .bottom) {
            if let value = state {
                FeedbackToast(state: value, onDismiss: dismiss)
                    .padding(.horizontal, Theme.Spacing.xl)
                    .padding(.bottom, Theme.Spacing.xl)
                    .motionAwareTransition(.move(edge: .bottom).combined(with: .opacity))
                    .onAppear { scheduleAutoDismiss(for: value) }
                    .onDisappear { dismissTask?.cancel() }
            }
        }
        .motionAwareAnimation(.easeOut(duration: 0.25), value: state)
    }

    private func scheduleAutoDismiss(for value: FeedbackToast.State) {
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
    /// Overlay a transient feedback toast at the bottom of the receiver.
    /// The toast is shown while ``state`` is non-nil and auto-dismisses
    /// after the value's `dismissAfter`.
    func feedbackToast(_ state: Binding<FeedbackToast.State?>) -> some View {
        modifier(FeedbackToastModifier(state: state))
    }
}

// MARK: - Previews

#Preview("Success") {
    FeedbackToast(
        state: .success("Path copied to clipboard"),
        onDismiss: {}
    )
    .padding()
    .frame(width: 600, height: 120)
}

#Preview("Error") {
    FeedbackToast(
        state: .error("File no longer exists at this path"),
        onDismiss: {}
    )
    .padding()
    .frame(width: 600, height: 120)
}

#Preview("Info") {
    FeedbackToast(
        state: .info("Scanning leftovers…"),
        onDismiss: {}
    )
    .padding()
    .frame(width: 600, height: 120)
}
