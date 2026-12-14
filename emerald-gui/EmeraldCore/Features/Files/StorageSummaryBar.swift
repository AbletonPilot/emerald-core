import SwiftUI
import EmeraldRustFFI

/// A single projection of the filtered entries used by every loaded-workspace
/// surface, so map, list, totals, and category chips cannot disagree.
struct StorageWorkspacePresentation: Equatable {
    let entries: [FfiDiskUsageEntry]
    let totalSize: UInt64
    let totalFiles: UInt64
    let totalFolders: UInt64
    /// The folder's categories, whatever chip or search narrows the list: the chip row stays.
    let categorySummaries: [FfiStorageCategorySummary]
    /// The whole folder, for the All chip.
    let folderSize: UInt64

    var itemCount: Int { entries.count }

    init(visibleEntries: [FfiDiskUsageEntry], folderEntries: [FfiDiskUsageEntry]? = nil) {
        let folderEntries = folderEntries ?? visibleEntries
        let categoryOrder: [FfiStorageCategory] = [
            .applications,
            .photos,
            .audio,
            .video,
            .documents,
            .archives,
            .developer,
            .caches,
            .appData,
            .other,
        ]
        entries = visibleEntries
        totalSize = Self.saturatedSum(visibleEntries.map(\.size))
        totalFiles = Self.saturatedSum(visibleEntries.map(\.fileCount))
        totalFolders = Self.saturatedSum(visibleEntries.map { entry in
            guard entry.kind == .folder else { return 0 }
            // The engine counts descendants, excluding this visible folder itself.
            return Self.saturatedSum([entry.folderCount, 1])
        })
        folderSize = Self.saturatedSum(folderEntries.map(\.size))
        categorySummaries = categoryOrder.compactMap { category in
            let matchingEntries = folderEntries.filter { $0.category == category }
            guard !matchingEntries.isEmpty else { return nil }
            return FfiStorageCategorySummary(
                category: category,
                bytes: Self.saturatedSum(matchingEntries.map(\.size)),
                fileCount: Self.saturatedSum(matchingEntries.map(\.fileCount))
            )
        }
    }

    private static func saturatedSum(_ values: [UInt64]) -> UInt64 {
        values.reduce(into: 0) { result, value in
            let (sum, overflow) = result.addingReportingOverflow(value)
            result = overflow ? .max : sum
        }
    }
}

struct StorageSummaryBar: View {
    let locationLabel: String
    let totalSize: UInt64
    let itemCount: Int
    let totalFiles: UInt64
    let totalFolders: UInt64
    let categorySummaries: [FfiStorageCategorySummary]
    /// The whole folder, shown on the All chip.
    var folderSize: UInt64? = nil
    @Binding var selectedCategory: FfiStorageCategory?
    @State private var showsSizeDetails = false

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            HStack(spacing: Theme.Spacing.lg) {
                Label(locationLabel, systemImage: "folder.fill")
                    .font(Theme.Font.body.weight(.semibold))
                    .lineLimit(1)
                    .accessibilityIdentifier("storage.location.label")

                Spacer()

                SummaryPill(
                    label: String(localized: "storage.logicalSize"),
                    value: totalSize.formattedBytes,
                    icon: "internaldrive.fill"
                )
                SummaryPill(
                    label: String(localized: "storage.items", defaultValue: "Items"),
                    value: "\(itemCount)",
                    icon: "square.stack.3d.up.fill"
                )
                SummaryPill(
                    label: String(localized: "storage.files", defaultValue: "Files"),
                    value: SpaceLensView.formatCount(totalFiles),
                    icon: "doc.fill"
                )
                SummaryPill(
                    label: String(localized: "storage.folders", defaultValue: "Folders"),
                    value: SpaceLensView.formatCount(totalFolders),
                    icon: "folder.badge.gearshape"
                )
            }

            DisclosureGroup(isExpanded: $showsSizeDetails) {
                Text(String(localized: "storage.scope.logical"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } label: {
                Text(String(localized: "result.details"))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .togglesDisclosure($showsSizeDetails)
            }
            .font(Theme.Font.caption)
            .accessibilityIdentifier("storage.sizeDetails")

            // One category is no filter: the chips appear once there are two to choose from.
            // They wrap onto a second line: scrolled sideways, the last chip was cut in German.
            if categorySummaries.count > 1 {
                FlowingLegend(spacing: Theme.Spacing.sm) {
                    categoryButton(
                        title: String(localized: "storage.category.all", defaultValue: "All"),
                        icon: "square.grid.2x2",
                        bytes: folderSize ?? totalSize,
                        category: nil
                    )
                    ForEach(categorySummaries, id: \.category) { summary in
                        categoryButton(
                            title: summary.category.storageTitle,
                            icon: summary.category.storageIcon,
                            bytes: summary.bytes,
                            category: summary.category
                        )
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("storage.categoryChips")
            }
        }
        .padding(.horizontal, Theme.Spacing.lg)
        .padding(.vertical, Theme.Spacing.md)
    }

    private func categoryButton(
        title: String,
        icon: String,
        bytes: UInt64,
        category: FfiStorageCategory?
    ) -> some View {
        let selected = selectedCategory == category
        return Button {
            selectedCategory = category
        } label: {
            HStack(spacing: Theme.Spacing.xs) {
                Image(systemName: icon)
                Text(title)
                Text(bytes.formattedBytes)
                    .foregroundStyle(Theme.textSecondary)
            }
            .font(Theme.Font.caption)
            .padding(.horizontal, Theme.Spacing.sm)
            .padding(.vertical, 6)
            .background(selected ? Theme.files.opacity(0.16) : Theme.surfaceSecondary)
            .clipShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityValue(selected ? String(localized: "storage.entry.accessibility.selected") : String(localized: "storage.entry.accessibility.notSelected"))
    }
}

extension FfiStorageCategory {
    var storageTitle: String {
        switch self {
        case .applications: return String(localized: "storage.category.applications", defaultValue: "Applications")
        case .photos: return String(localized: "storage.category.photos", defaultValue: "Photos")
        case .audio: return String(localized: "storage.category.audio", defaultValue: "Audio")
        case .video: return String(localized: "storage.category.video", defaultValue: "Video")
        case .documents: return String(localized: "storage.category.documents", defaultValue: "Documents")
        case .archives: return String(localized: "storage.category.archives", defaultValue: "Archives")
        case .developer: return String(localized: "storage.category.developer", defaultValue: "Developer")
        case .caches: return String(localized: "storage.category.caches")
        case .appData: return String(localized: "storage.category.appData")
        case .other: return String(localized: "storage.category.other", defaultValue: "Other")
        }
    }

    var storageIcon: String {
        switch self {
        case .applications: return "app.fill"
        case .photos: return "photo.fill"
        case .audio: return "music.note"
        case .video: return "film.fill"
        case .documents: return "doc.fill"
        case .archives: return "archivebox.fill"
        case .developer: return "hammer.fill"
        case .caches: return "tray.full.fill"
        case .appData: return "folder.badge.gearshape"
        case .other: return "square.dashed"
        }
    }
}
