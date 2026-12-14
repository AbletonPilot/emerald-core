import SwiftUI

/// A slider that stops only on the given values, so the amount it shows is the amount used.
/// One tick per stop: a stepped slider with hundreds of steps drew its ticks as a second line.
struct StopSlider<Value: Hashable>: View {
    let stops: [Value]
    @Binding var value: Value
    let label: (Value) -> String

    var body: some View {
        Slider(
            value: Binding(
                get: { Double(stops.firstIndex(of: value) ?? 0) },
                set: { value = stops[min(max(Int($0.rounded()), 0), stops.count - 1)] }
            ),
            in: 0...Double(stops.count - 1),
            step: 1
        )
        .accessibilityValue(Text(label(value)))
    }
}
