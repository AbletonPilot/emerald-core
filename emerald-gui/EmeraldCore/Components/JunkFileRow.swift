import SwiftUI

/// File list row displaying path, size, category, and selection state.
///
/// Used in System Junk, Large Files, Mail Attachments, Downloads,
/// and other file-listing screens for consistent file display.
///
/// Matches CleanMyMac v5's checkbox + icon + name + size pattern.
struct JunkFileRow: View {
    /// File information from FFI
    let file: FileRowItem

    /// Whether this file is currently selected for cleanup
    @Binding var isSelected: Bool

    /// Whether the row allows selection toggling
    var selectable: Bool = true

    var body: some View {
        HStack(spacing: Theme.Spacing.md) {
            // Selection checkbox
            if selectable {
                Toggle(isOn: $isSelected) {
                    EmptyView()
                }
                .toggleStyle(LightCheckboxStyle())
                .accessibilityIdentifier("file.select.\(file.id)")
                .accessibilityLabel(String(format: String(localized: "common.selectItem"), file.displayName))
            }

            // File icon
            fileIcon
                .frame(width: 28, height: 28)

            // File info
            VStack(alignment: .leading, spacing: 2) {
                Text(file.displayName)
                    .font(Theme.Font.cardTitle)
                    .lineLimit(1)
                    .truncationMode(.middle)

                Text(file.path)
                    .font(Theme.Font.caption)
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.head)
            }

            Spacer()

            // Category badge
            CategoryBadge.fromFFICategory(file.category)

            // File size
            SizeLabel(bytes: file.size, style: .compact)
        }
        .padding(.vertical, Theme.Spacing.xs)
        .padding(.horizontal, Theme.Spacing.md)
        .contentShape(Rectangle())
        .accessibilityElement(children: .contain)
    }

    // MARK: - File Icon

    @ViewBuilder
    private var fileIcon: some View {
        let iconName = iconForCategory(file.category)
        Image(systemName: iconName)
            .font(.system(size: 16))
            .foregroundStyle(iconColor)
            .frame(width: 28, height: 28)
            .background(
                RoundedRectangle(cornerRadius: Theme.Radius.sm)
                    .fill(iconColor.opacity(0.1))
            )
    }

    private var iconColor: Color {
        // Use the static mapper directly instead of instantiating a View (audit #5 — MEDIUM fix)
        let (_, category) = CategoryBadge.mapFFICategory(file.category)
        return category.color
    }

    private func iconForCategory(_ category: String) -> String {
        let lower = category.lowercased()
        if lower.contains("cache") { return "archivebox.fill" }
        if lower.contains("log")   { return "doc.text.fill" }
        if lower.contains("temp")  { return "clock.fill" }
        if lower.contains("mail")  { return "envelope.fill" }
        if lower.contains("trash") { return "trash.fill" }
        if lower.contains("download") { return "arrow.down.circle.fill" }
        if lower.contains("duplicate") { return "doc.on.doc.fill" }
        if lower.contains("image") || lower.contains("photo") { return "photo.fill" }
        if lower.contains("music") || lower.contains("audio") { return "music.note" }
        if lower.contains("xcode") { return "hammer.fill" }
        return "doc.fill"
    }
}

// MARK: - Data Model

/// Lightweight model for displaying a file row, bridging FFI types.
struct FileRowItem: Identifiable, Hashable {
    let id: String
    let path: String
    let size: UInt64
    let category: String
    let isSafeToDelete: Bool
    private let explicitDisplayName: String?

    /// Extracted filename from the path
    var displayName: String {
        explicitDisplayName ?? (path as NSString).lastPathComponent
    }

    /// Create from FFI scan result
    init(path: String, size: UInt64, category: String, isSafeToDelete: Bool = true) {
        self.id = path
        self.path = path
        self.size = size
        self.category = category
        self.isSafeToDelete = isSafeToDelete
        self.explicitDisplayName = nil
    }

    /// Redacted review row whose identity is opaque and whose location is a
    /// safe category label rather than a filesystem path.
    init(
        id: String,
        displayName: String,
        locationLabel: String,
        size: UInt64,
        category: String,
        isSafeToDelete: Bool = true
    ) {
        self.id = id
        self.path = locationLabel
        self.size = size
        self.category = category
        self.isSafeToDelete = isSafeToDelete
        self.explicitDisplayName = displayName
    }

    // MARK: - Hashable (identity by path)

    static func == (lhs: FileRowItem, rhs: FileRowItem) -> Bool {
        lhs.id == rhs.id
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(id)
    }
}

// MARK: - Previews

#Preview("File List") {
    List {
        JunkFileRow(
            file: FileRowItem(path: "/Users/dev/Library/Caches/com.apple.Safari/WebKitCache", size: 524_288_000, category: "System Cache"),
            isSelected: .constant(true)
        )
        JunkFileRow(
            file: FileRowItem(path: "/Users/dev/Library/Logs/DiagnosticReports/crash.log", size: 2_048_000, category: "System Log"),
            isSelected: .constant(false)
        )
        JunkFileRow(
            file: FileRowItem(path: "/Users/dev/Library/Mail Downloads/attachment.pdf", size: 15_728_640, category: "Mail Attachment"),
            isSelected: .constant(true)
        )
        JunkFileRow(
            file: FileRowItem(path: "/Users/dev/Downloads/installer.dmg", size: 209_715_200, category: "Download"),
            isSelected: .constant(false)
        )
        JunkFileRow(
            file: FileRowItem(path: "/Users/dev/Library/Developer/Xcode/DerivedData", size: 2_147_483_648, category: "Xcode Cache"),
            isSelected: .constant(true)
        )
    }
    .frame(width: 700, height: 400)
}
