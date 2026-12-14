import SwiftUI

/// Design system tokens for consistent visual styling across the app.
/// Category and status ink adapts to retain contrast on both workspace themes.
enum Theme {

    // MARK: - Colour tokens
    // Every colour lives in Assets.xcassets (`AccentColor`, `Tokens/`), with Light, Dark and
    // Increased Contrast variants; these names only point at it.

    /// Accent A: buttons, selection, progress, checkboxes and link fills behind white text
    /// (white text 4.5:1 and the window 3:1 in every appearance). The app's global accent.
    static let accent = Color("AccentColor")

    /// The accent as text or a link on window surfaces (4.5:1).
    static let accentText = Color("AccentText")

    /// Bright emerald for icons, decoration and charts only, never behind or as text.
    static let emerald = Color("EmeraldBright")

    /// Dark variant for pressed/hover states
    static let emeraldDark = Color("EmeraldDark")

    /// Deepest shadow tone — matches the app-icon crystal's darkest facet
    /// (design-direction.md §2; used by ``CrystalIcon``).
    static let emeraldDeep = Color("EmeraldDeep")

    /// Brightest lit tone — matches the app-icon crystal's top facet.
    static let emeraldLighter = Color("EmeraldLighter")

    /// Light tint for backgrounds
    static let emeraldLight = Color("EmeraldTint")

    // MARK: - Semantic Colors

    /// Success state (scan complete, no threats)
    static let success = Color("Success")

    /// Warning state (updates available, low score)
    static let warning = Color("Warning")

    /// Danger state (threats found, critical issues)
    static let danger = Color("Danger")

    /// Solid destructive actions keep white-label contrast; do not use the
    /// brighter dark-mode status ink as their background.
    static let dangerFill = Color("DangerFill")

    /// Informational
    static let info = Color("Info")

    // MARK: - Category Colors
    // Ink for labels, selected tabs and status badges: legible on plain surfaces and on
    // the 14%-tinted badge background.

    /// Cleanup-related items
    static let cleanup = Color("Info")

    /// Protection-related items
    static let protection = Color("Danger")

    /// Speed-related items
    static let speed = Color("Speed")

    /// Applications category
    static let applications = Color("Applications")

    /// Files category
    static let files = Color("Files")

    /// Sidebar selection pill.
    static let selectionFill = accent

    /// Area tiles: one palette behind a white glyph (3:1), shared by the sidebar, headers
    /// and tool icons so every area keeps one colour.
    enum Tile {
        static let emerald = Color("TileEmerald")
        static let cleanup = Color("TileCleanup")
        static let protection = Color("TileProtection")
        static let performance = Color("TilePerformance")
        static let applications = Color("TileApplications")
        static let files = Color("TileFiles")
    }

    // MARK: - Storage Chart

    /// Storage breakdown colors. Hues are far apart (blue, violet, amber, rose,
    /// emerald) so neighbouring segments stay distinct with common color-vision
    /// differences; every segment is also named in its row and legend.
    enum Chart {
        /// A tool's colour in the Overview's bar and rows: the sidebar's (user decision 12/14).
        static func color(_ category: OverviewCategory) -> Color {
            (ProductArea.containing(category.tool) ?? .overview).tileColor
        }

        /// The row's icon tile: the same colour as its segment.
        static func tile(_ category: OverviewCategory) -> Color { color(category) }

        /// Quieter than any tool's segment: space no tool has sorted is context, not a finding.
        static let everythingElse = Color("ChartEverythingElse")
        static let freeSpace = Color("ChartFree")
    }

    // MARK: - Score Tier Colors (0–100 gauge)

    /// 90–100: Excellent
    static let scoreExcellent = Color("ScoreExcellent")

    /// 70–89: Good
    static let scoreGood = Color("ScoreGood")

    /// 50–69: Fair
    static let scoreFair = Color("ScoreFair")

    /// 30–49: Poor
    static let scorePoor = Color("ScorePoor")

    /// 0–29: Critical
    static let scoreCritical = Color("ScoreCritical")

    // MARK: - Surface Colors (dark/light adaptive)

    /// Primary window background — matches system window background
    static let surfacePrimary = Color(nsColor: .windowBackgroundColor)

    /// Secondary surface — panels, cards, grouped sections
    static let surfaceSecondary = Color(nsColor: .controlBackgroundColor)

    /// Tertiary surface — subtle separators and inset areas
    static let surfaceTertiary = Color(nsColor: .underPageBackgroundColor)

    /// Elevated surface — popovers, floating panels
    static let surfaceElevated = Color(
        nsColor: NSColor(name: nil) { appearance in
            appearance.isDarkMode
                ? NSColor(white: 0.18, alpha: 1.0)
                : NSColor(white: 0.98, alpha: 1.0)
        }
    )

    /// Primary text color — system-adaptive foreground
    static let textPrimary = Color(nsColor: .labelColor)

    /// Readable secondary captions/metadata. The system's translucent Light
    /// secondary label resolves below 4.5:1 on our white workspace surface.
    static let textSecondary = Color("TextSecondary")

    /// Tertiary text color — hints, placeholders
    static let textTertiary = Color(nsColor: .tertiaryLabelColor)

    /// Subtle divider line — adapts to dark/light mode
    static let divider = Color(nsColor: .separatorColor)

    // MARK: - Typography

    enum Font {
        /// Large screen titles (e.g., "System Junk")
        static let screenTitle = SwiftUI.Font.system(size: 28, weight: .bold)

        /// Section headers
        static let sectionHeader = SwiftUI.Font.system(size: 18, weight: .semibold)

        /// Card titles
        static let cardTitle = SwiftUI.Font.system(size: 15, weight: .semibold)

        /// Body text
        static let body = SwiftUI.Font.system(size: 13, weight: .regular)

        /// Secondary / metadata
        static let caption = SwiftUI.Font.system(size: 11, weight: .regular)

        /// Large numeric displays (file sizes, scores)
        static let metric = SwiftUI.Font.system(size: 36, weight: .bold, design: .rounded)

        /// Medium numeric displays
        static let metricMedium = SwiftUI.Font.system(size: 24, weight: .semibold, design: .rounded)
    }

    // MARK: - Spacing

    enum Spacing {
        /// Minimum padding (4pt)
        static let xs: CGFloat = 4

        /// Small padding (8pt)
        static let sm: CGFloat = 8

        /// Medium padding (12pt)
        static let md: CGFloat = 12

        /// Standard padding (16pt)
        static let lg: CGFloat = 16

        /// Large padding (24pt)
        static let xl: CGFloat = 24

        /// Extra large padding (32pt)
        static let xxl: CGFloat = 32
    }

    // MARK: - Corner Radius

    enum Radius {
        /// Small elements (badges, chips)
        static let sm: CGFloat = 6

        /// Standard cards and panels
        static let md: CGFloat = 10

        /// Large cards
        static let lg: CGFloat = 14

        /// Drop zones, hero containers
        static let xl: CGFloat = 16

        /// Circular
        static let full: CGFloat = 999
    }

    // MARK: - Icon Container Sizes

    /// Square icon-container dimensions for list rows, badges, and dot indicators.
    /// Use over ad-hoc `frame(width: N, height: N)` so all rows share the same scale.
    enum IconSize {
        /// Status / severity dot (10pt)
        static let dot: CGFloat = 10

        /// Compact icon button — chevron, disclosure (22pt)
        static let compact: CGFloat = 22

        /// Standard list-row icon container (28pt)
        static let row: CGFloat = 28

        /// Large list-row icon container — browsers, app tiles (36pt)
        static let rowLarge: CGFloat = 36
    }

    // MARK: - Drop Zone Stroke

    /// Dashed stroke style for drag-and-drop targets.
    enum DropZone {
        static let cornerRadius: CGFloat = Radius.xl
        static let lineWidth: CGFloat = 2
        static let dash: [CGFloat] = [8, 4]
    }

    // MARK: - Control Sizing

    /// Fixed widths for segmented controls and other size-constrained controls.
    enum Control {
        /// Segmented picker holding 2–3 short labels
        static let segmentedPickerWidth: CGFloat = 180
    }

    // MARK: - Slider Ranges

    /// Bounded ranges for `Slider` controls.
    /// Centralized so duplicate scan, large-file finder, and similar tools share semantics.
}

// MARK: - Size Formatting Extension

extension UInt64 {
    /// Display-only text: raw byte counts stay the source of truth for totals and safety.
    /// Same Foundation formatter as Finder (`.file`) and Activity Monitor (`.memory`),
    /// localized for the user's language and region.
    // Configured once and only read afterwards; Foundation formatters are thread-safe for formatting.
    private nonisolated(unsafe) static let fileFormatter = makeByteFormatter(.file)
    private nonisolated(unsafe) static let fileCountFormatter = makeByteFormatter(.file, includesUnit: false)
    private nonisolated(unsafe) static let fileUnitFormatter = makeByteFormatter(.file, includesCount: false)
    private nonisolated(unsafe) static let memoryFormatter = makeByteFormatter(.memory)

    private static func makeByteFormatter(
        _ style: ByteCountFormatter.CountStyle,
        includesUnit: Bool = true,
        includesCount: Bool = true
    ) -> ByteCountFormatter {
        let formatter = ByteCountFormatter()
        formatter.countStyle = style
        formatter.allowsNonnumericFormatting = false // "0 bytes", never "Zero KB"
        formatter.includesUnit = includesUnit
        formatter.includesCount = includesCount
        return formatter
    }

    private var clampedByteCount: Int64 { Int64(clamping: self) }

    /// File, disk and storage size in Finder's decimal units (1 KB = 1,000 bytes).
    var formattedBytes: String {
        Self.fileFormatter.string(fromByteCount: clampedByteCount)
    }

    /// Physical memory or swap in Activity Monitor's binary units (1 GB = 1,073,741,824 bytes).
    var formattedMemoryBytes: String {
        Self.memoryFormatter.string(fromByteCount: clampedByteCount)
    }

    /// `formattedBytes` split into localized number and unit, e.g. for VoiceOver templates.
    var formattedByteParts: (count: String, unit: String) {
        (Self.fileCountFormatter.string(fromByteCount: clampedByteCount),
         Self.fileUnitFormatter.string(fromByteCount: clampedByteCount))
    }
}

// MARK: - Pluralization

extension Int {
    /// Returns "s" for counts other than 1, enabling `"\(count) item\(count.pluralSuffix)"`.
    var pluralSuffix: String {
        self == 1 ? "" : "s"
    }
}

// MARK: - File Icon Utility

/// Shared SF Symbol mapping for file extensions.
/// Eliminates duplicate `fileIcon(for:)` implementations across views.
enum FileIconMapper {
    static func icon(for path: String) -> String {
        let ext = (path as NSString).pathExtension.lowercased()
        switch ext {
        case "mp4", "mov", "avi", "mkv", "wmv":
            return "film"
        case "mp3", "wav", "aac", "flac", "m4a":
            return "music.note"
        case "jpg", "jpeg", "png", "gif", "heic", "tiff", "bmp", "webp":
            return "photo"
        case "pdf":
            return "doc.richtext"
        case "zip", "tar", "gz", "rar", "7z", "dmg", "iso":
            return "doc.zipper"
        case "app":
            return "app"
        case "pkg", "installer":
            return "shippingbox"
        case "doc", "docx", "txt", "rtf", "pages":
            return "doc.text"
        case "xls", "xlsx", "csv", "numbers":
            return "tablecells"
        case "ppt", "pptx", "key":
            return "rectangle.split.3x3"
        case "swift", "rs", "py", "js", "ts", "c", "cpp", "h", "java":
            return "chevron.left.forwardslash.chevron.right"
        default:
            return "doc"
        }
    }
}

// MARK: - Appearance Mode

/// User preference for application appearance.
///
/// Persisted via `@AppStorage` and applied at the WindowGroup level.
enum AppearanceMode: String, CaseIterable, Identifiable {
    /// Follow macOS system appearance setting
    case system = "System"

    /// Always use light mode
    case light = "Light"

    /// Always use dark mode
    case dark = "Dark"

    var id: String { rawValue }

    /// Localized display name for UI presentation.
    var localizedName: String {
        switch self {
        case .system: return String(localized: "appearance.system")
        case .light:  return String(localized: "appearance.light")
        case .dark:   return String(localized: "appearance.dark")
        }
    }

    /// Convert to SwiftUI `ColorScheme` for `preferredColorScheme`.
    /// Returns `nil` for `.system` to let the OS decide.
    var colorScheme: ColorScheme? {
        switch self {
        case .system: return nil
        case .light:  return .light
        case .dark:   return .dark
        }
    }

    /// SF Symbol icon for settings display
    var icon: String {
        switch self {
        case .system: return "circle.lefthalf.filled"
        case .light:  return "sun.max.fill"
        case .dark:   return "moon.fill"
        }
    }
}

// MARK: - NSAppearance Dark Mode Detection

extension NSAppearance {
    /// Whether this appearance represents a dark mode variant.
    var isDarkMode: Bool {
        bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
    }
}

extension View {
    /// The label of a tinted secondary button ("Choose…", "Export", "Keep this copy"): in Dark the
    /// accent text green, 4.5:1 or more on the button, where the tint's own green reads 3.3:1.
    /// A system-drawn button takes its label colour from the tint, a borderless one from the
    /// foreground style, so this button gets both. Light and the app's accent stay as they are.
    func secondaryButtonLabel() -> some View { modifier(SecondaryButtonLabel()) }
}

private struct SecondaryButtonLabel: ViewModifier {
    @Environment(\.colorScheme) private var colorScheme

    func body(content: Content) -> some View {
        if colorScheme == .dark {
            content.foregroundStyle(Theme.accentText).tint(Theme.accentText)
        } else {
            content
        }
    }
}
