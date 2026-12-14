import SwiftUI

/// Menu bar byte formatting, shared with the main window so the same bytes read the same.
enum MenuBarFormatter {
    /// Disk and file sizes (Finder units).
    static func formatBytes(_ bytes: UInt64) -> String {
        bytes.formattedBytes
    }

    /// Physical memory (Activity Monitor units).
    static func formatMemoryBytes(_ bytes: UInt64) -> String {
        bytes.formattedMemoryBytes
    }
}

/// Horizontal usage bar for storage display.
///
/// Threshold colours match disk-pressure semantics: > 90 % full → red,
/// > 75 % → orange, otherwise the brand "files" tint.
struct StorageBar: View {
    let used: UInt64
    let total: UInt64

    private var fraction: Double {
        guard total > 0 else { return 0 }
        return min(Double(used) / Double(total), 1.0)
    }

    var body: some View {
        GeometryReader { geo in
            ZStack(alignment: .leading) {
                Capsule()
                    .fill(Color.gray.opacity(0.2))
                Capsule()
                    .fill(fraction > 0.9 ? Color.red : (fraction > 0.75 ? Color.orange : Theme.files))
                    .frame(width: geo.size.width * fraction)
                    .motionAwareAnimation(.easeInOut(duration: 0.3), value: fraction)
            }
        }
        .accessibilityLabel(String(format: String(localized: "usage.storage.a11y"), Int(fraction * 100)))
    }
}

/// Horizontal usage bar for memory display.
///
/// Memory thresholds run a touch tighter than disk: > 85 % → red, > 70 %
/// → orange, otherwise the brand "speed" tint. macOS aggressively pages
/// once memory pressure climbs past these bands so the colour change is
/// the user-facing signal that "Free Up RAM" is worth running.
struct MemoryBar: View {
    let used: UInt64
    let total: UInt64

    private var fraction: Double {
        guard total > 0 else { return 0 }
        return min(Double(used) / Double(total), 1.0)
    }

    var body: some View {
        GeometryReader { geo in
            ZStack(alignment: .leading) {
                Capsule()
                    .fill(Color.gray.opacity(0.2))
                Capsule()
                    .fill(fraction > 0.85 ? Color.red : (fraction > 0.7 ? Color.orange : Theme.speed))
                    .frame(width: geo.size.width * fraction)
                    .motionAwareAnimation(.easeInOut(duration: 0.3), value: fraction)
            }
        }
        .accessibilityLabel(String(format: String(localized: "usage.memory.a11y"), Int(fraction * 100)))
    }
}
