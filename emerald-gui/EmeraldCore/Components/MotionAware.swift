import SwiftUI

private struct EmeraldReduceMotionOverrideKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// The live macOS preference combined with a DEBUG-only UI-test override.
    /// Production callers cannot force this value because the override is only
    /// installed by `UITestAccessibilityOverrideModifier` in DEBUG builds.
    var emeraldReduceMotion: Bool {
        get {
            accessibilityReduceMotion || self[EmeraldReduceMotionOverrideKey.self]
        }
        set {
            self[EmeraldReduceMotionOverrideKey.self] = newValue
        }
    }
}

/// Motion-aware modifiers and helpers that honor
/// `emeraldReduceMotion`. Use these instead of `.animation(_:value:)`,
/// `.transition(_:)`, and `withAnimation { ... }` so that users with
/// "Reduce Motion" enabled in System Settings → Accessibility don't get
/// scale/move/spring effects.
///
/// Falls back to:
/// - `.animation` → `nil` (snap to final value)
/// - `.transition` → `.opacity` (cross-fade is the recommended substitute)
/// - `withAnimation { ... }` → call the body directly (no animation wrap)

extension View {
    /// Animate `value` changes only when reduce-motion is OFF.
    /// Reads `\.emeraldReduceMotion` from the environment at body time
    /// so this works correctly when the user toggles the preference live.
    func motionAwareAnimation<V: Equatable>(
        _ animation: Animation?,
        value: V
    ) -> some View {
        modifier(MotionAwareAnimation(animation: animation, value: value))
    }

    /// Use `transition` only when reduce-motion is OFF; substitutes
    /// `.opacity` (a fade) when it's ON.
    func motionAwareTransition(_ transition: AnyTransition) -> some View {
        modifier(MotionAwareTransition(transition: transition))
    }
}

/// Free-function equivalent of `withAnimation { ... }` that skips the
/// animation wrap when the caller's `reduceMotion` env value is `true`.
/// The caller is responsible for reading
/// `@Environment(\.emeraldReduceMotion) private var reduceMotion`
/// in the surrounding view and forwarding it.
@MainActor
func withMotionAwareAnimation<Result>(
    _ animation: Animation? = .default,
    reduceMotion: Bool,
    _ body: () throws -> Result
) rethrows -> Result {
    if reduceMotion {
        return try body()
    }
    return try withAnimation(animation, body)
}

/// System-level reduce-motion preference for non-View contexts (ViewModels,
/// Tasks, actors). View code should prefer `@Environment(\.emeraldReduceMotion)`
/// — it tracks live preference toggles and works in previews/tests.
///
/// On macOS this reads `NSWorkspace.shared.accessibilityDisplayShouldReduceMotion`,
/// which mirrors System Settings → Accessibility → Display → Reduce motion.
@MainActor
func systemReduceMotionPreference() -> Bool {
    NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
}

/// Overload of `withMotionAwareAnimation` for non-View call sites that can't
/// read `@Environment`. Falls back to the system-level preference via
/// `systemReduceMotionPreference()`. Prefer the `reduceMotion:`-bearing overload
/// from inside View code.
@MainActor
func withMotionAwareAnimation<Result>(
    _ animation: Animation? = .default,
    _ body: () throws -> Result
) rethrows -> Result {
    try withMotionAwareAnimation(animation, reduceMotion: systemReduceMotionPreference(), body)
}

private struct MotionAwareAnimation<V: Equatable>: ViewModifier {
    @Environment(\.emeraldReduceMotion) private var reduceMotion
    let animation: Animation?
    let value: V

    func body(content: Content) -> some View {
        content.animation(reduceMotion ? nil : animation, value: value)
    }
}

private struct MotionAwareTransition: ViewModifier {
    @Environment(\.emeraldReduceMotion) private var reduceMotion
    let transition: AnyTransition

    func body(content: Content) -> some View {
        content.transition(reduceMotion ? .opacity : transition)
    }
}
