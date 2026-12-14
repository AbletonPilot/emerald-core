import SwiftUI

/// Colored pill badge displaying a junk/feature category label.
///
/// Used in file lists, scan results, and dashboard cards to identify
/// the category of a detected item (e.g., "System Cache", "User Log").
///
/// ```swift
/// CategoryBadge(label: "System Cache", category: .cleanup)
/// CategoryBadge(label: "Malware", category: .protection)
/// ```
struct CategoryBadge: View {
    /// Display text for the badge
    let label: String

    /// Semantic category that determines the color scheme
    var category: Category = .cleanup

    /// Badge size variant
    var size: Size = .standard

    enum Category {
        case cleanup
        case protection
        case speed
        case applications
        case files
        case info

        var color: Color {
            switch self {
            case .cleanup:      return Theme.cleanup
            case .protection:   return Theme.protection
            case .speed:        return Theme.speed
            case .applications: return Theme.applications
            case .files:        return Theme.files
            case .info:         return Theme.info
            }
        }
    }

    enum Size {
        case compact
        case standard

        var font: Font {
            switch self {
            case .compact: return .system(size: 10, weight: .medium)
            case .standard: return .system(size: 11, weight: .medium)
            }
        }

        var horizontalPadding: CGFloat {
            switch self {
            case .compact: return 6
            case .standard: return 8
            }
        }

        var verticalPadding: CGFloat {
            switch self {
            case .compact: return 2
            case .standard: return 3
            }
        }
    }

    var body: some View {
        Text(label)
            .font(size.font)
            .foregroundStyle(category.color)
            .padding(.horizontal, size.horizontalPadding)
            .padding(.vertical, size.verticalPadding)
            .background(
                RoundedRectangle(cornerRadius: Theme.Radius.sm)
                    .fill(category.color.opacity(0.12))
            )
            .accessibilityLabel(String(format: String(localized: "categoryBadge.a11y"), label))
            // Drawn as one word, spoken as a sentence: the layout gate knows it by this name.
            .accessibilityIdentifier("categoryBadge")
    }

    // MARK: - Factory Methods

    /// Create a badge from a junk category string returned by the FFI layer
    static func fromFFICategory(_ categoryString: String) -> CategoryBadge {
        let (label, category) = mapFFICategory(categoryString)
        return CategoryBadge(label: label, category: category)
    }

    /// Maps an FFI category string to a semantic label and ``Category`` enum.
    /// Exposed as `internal` so other components (e.g. ``JunkFileRow``) can
    /// resolve category colors directly without instantiating a View. (Audit #5 — MEDIUM fix)
    static func mapFFICategory(_ raw: String) -> (String, Category) {
        let lower = raw.lowercased()

        // Cleanup: caches, logs, temporary files, mail attachments, trash
        if lower.contains("cache") || lower.contains("log") || lower.contains("junk")
            || lower.contains("temp") || lower.contains("mail") || lower.contains("trash") {
            return (raw, .cleanup)
        }
        // Protection: malware, threats, privacy
        if lower.contains("malware") || lower.contains("threat") || lower.contains("privacy") {
            return (raw, .protection)
        }
        // Speed: optimization, startup items, maintenance
        if lower.contains("speed") || lower.contains("startup") || lower.contains("maintenance") {
            return (raw, .speed)
        }
        // Applications: apps, extensions, updates
        if lower.contains("app") || lower.contains("extension") || lower.contains("update") {
            return (raw, .applications)
        }
        // Files: generic files, duplicates, images, downloads
        if lower.contains("file") || lower.contains("duplicate") || lower.contains("image")
            || lower.contains("download") || lower.contains("large") || lower.contains("old") {
            return (raw, .files)
        }
        return (raw, .info)
    }
}

// MARK: - Severity Badge

/// Specialized badge for threat severity levels.
struct SeverityBadge: View {
    let severity: String

    var body: some View {
        Text(severity.capitalized)
            .font(.system(size: 10, weight: .bold))
            .foregroundStyle(.white)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(
                RoundedRectangle(cornerRadius: Theme.Radius.sm)
                    .fill(severityColor)
            )
            .accessibilityLabel(String(format: String(localized: "severityBadge.a11y"), severity))
    }

    private var severityColor: Color {
        switch severity.lowercased() {
        case "critical": return Theme.danger
        case "high":     return Theme.danger
        case "medium":   return Theme.warning
        case "low":      return Theme.info
        default:         return .secondary
        }
    }
}

// MARK: - Previews

#Preview("Categories") {
    VStack(spacing: 12) {
        CategoryBadge(label: "System Cache", category: .cleanup)
        CategoryBadge(label: "Malware", category: .protection)
        CategoryBadge(label: "Startup Item", category: .speed)
        CategoryBadge(label: "Outdated App", category: .applications)
        CategoryBadge(label: "Duplicate", category: .files)
        CategoryBadge(label: "Information", category: .info)
    }
    .padding()
}

#Preview("Sizes") {
    HStack(spacing: 8) {
        CategoryBadge(label: "Compact", category: .cleanup, size: .compact)
        CategoryBadge(label: "Standard", category: .cleanup, size: .standard)
    }
    .padding()
}

#Preview("Severity") {
    HStack(spacing: 8) {
        SeverityBadge(severity: "Critical")
        SeverityBadge(severity: "High")
        SeverityBadge(severity: "Medium")
        SeverityBadge(severity: "Low")
    }
    .padding()
}
