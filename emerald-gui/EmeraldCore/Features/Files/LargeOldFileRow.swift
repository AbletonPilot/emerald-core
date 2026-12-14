import AppKit
import SwiftUI
import EmeraldRustFFI

// MARK: - FileRow

/// One Large Files row, laid out like Purge's `LargeFileRow` (MIT, commit 7ef6695):
/// category icon, name, folder, last used, kind badges and size, with Quick Look,
/// Show in Finder and Copy Path. Every action goes through the engine, which checks
/// the file is still the one the scan reviewed.
struct FileRow: View {
    let file: FfiLargeFile
    let isSelected: Bool
    /// The file moved or changed after the scan: shown, never selectable.
    var isStale = false
    /// The app that downloaded this model is open: shown, never selectable.
    var inUseApp: String?
    /// Under a Library folder: an app uses it, so it is shown but can't be chosen.
    var isAppManaged = false
    private var isBlocked: Bool { isStale || inUseApp != nil || isAppManaged }
    var deletionModeTitle = "Delete Permanently"
    var deletionModeIcon = "trash.slash.fill"
    let onToggle: () -> Void
    let onDelete: () -> Void
    var onAction: (FfiStorageItemAction) -> Void = { _ in }
    /// Exclude the file (`false`) or the folder holding it (`true`) from every scan and cleanup.
    var onExclude: (Bool) -> Void = { _ in }
    /// Changes with every scan, so a row never keeps another scan's picture.
    var thumbnailKey = ""
    /// Purge's QuickLook thumbnail for the icon slot, at (point size, scale); nil keeps the icon.
    var loadThumbnail: ((CGFloat, CGFloat) async -> NSImage?)?

    private var folderName: String {
        (file.folderLabel as NSString).lastPathComponent
    }

    private var rowContent: some View {
        HStack(spacing: 12) {
            Toggle(accessibilitySummary, isOn: Binding(get: { isSelected }, set: { _ in onToggle() }))
                .toggleStyle(LightCheckboxStyle(isFocusable: false))
                .labelsHidden()
                .disabled(isBlocked)
                .accessibilityIdentifier("largeOldFiles.selection")

            icon
                .contentShape(Rectangle())
                .onTapGesture { if !isStale { onAction(.quickLook) } }
                .help(String(localized: "largeOldFiles.action.quickLook"))

            VStack(alignment: .leading, spacing: 3) {
                Text(file.displayName)
                    .font(.subheadline.bold())
                    .lineLimit(1)
                    .truncationMode(.middle)
                HStack(spacing: 6) {
                    Text(file.folderLabel)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(file.folderLabel)
                    Text(verbatim: "·").accessibilityHidden(true)
                    Text(lastUsedText).lineLimit(1).layoutPriority(-1)
                    if let kind = file.kind {
                        badge(kind.badgeText, tint: Theme.files).help(kind.explanation)
                    }
                    if !file.modelSource.isEmpty {
                        badge(file.modelSource, tint: Theme.files).help(modelDetail)
                    }
                    if let inUseApp {
                        badge(String(localized: "largeOldFiles.badge.inUse"), tint: Theme.warning)
                            .help(String(format: String(localized: "largeOldFiles.model.inUse.detail"), inUseApp))
                    }
                    if file.hardLinked {
                        badge(String(localized: "largeOldFiles.badge.hardLink"), tint: Theme.warning)
                            .help(String(localized: "largeOldFiles.badge.hardLink.detail"))
                    }
                    if isStale {
                        badge(String(localized: "largeOldFiles.badge.changed"), tint: Theme.warning)
                            .help(String(localized: "largeOldFiles.action.changed"))
                    }
                }
                .font(.caption)
                .foregroundStyle(Theme.textSecondary)
            }

            Spacer(minLength: 12)

            Text(file.size.formattedBytes)
                .font(.subheadline.bold())
                .monospacedDigit()

            HStack(spacing: 2) {
                actionButton(.quickLook, symbol: "eye", title: "largeOldFiles.action.quickLook")
                actionButton(.revealInFinder, symbol: "magnifyingglass", title: "largeOldFiles.action.reveal")
                actionButton(.copyPath, symbol: "doc.on.doc", title: "largeOldFiles.action.copyPath")
            }
            .disabled(isStale)
            // The row offers the same three as accessibility actions and in its context menu.
            .accessibilityHidden(true)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(
            RoundedRectangle(cornerRadius: 8)
                // No hover fill: as rows pass under a still pointer while scrolling, per-row hover
                // state re-rendered every row it touched.
                .fill(isSelected ? Theme.accent.opacity(0.10) : Color.clear)
        )
        .opacity(isBlocked ? 0.6 : 1)
        .onTapGesture { if !isBlocked { onToggle() } }
        .contextMenu {
            Button { onAction(.quickLook) } label: {
                Label(String(localized: "largeOldFiles.action.quickLook"), systemImage: "eye")
            }
            Button { onAction(.revealInFinder) } label: {
                Label(String(localized: "largeOldFiles.action.reveal"), systemImage: "magnifyingglass")
            }
            Button { onAction(.copyPath) } label: {
                Label(String(localized: "largeOldFiles.action.copyPath"), systemImage: "doc.on.doc")
            }
            Divider()
            Button { onExclude(false) } label: {
                Label(String(localized: "largeOldFiles.exclude.file"), systemImage: "nosign")
            }
            Button { onExclude(true) } label: {
                Label(String(format: String(localized: "largeOldFiles.exclude.folder"), folderName), systemImage: "folder.badge.minus")
            }
            Divider()
            Button(role: .destructive, action: onDelete) {
                Label(deletionModeTitle, systemImage: deletionModeIcon)
            }
            .disabled(isBlocked)
        }
    }

    var body: some View {
        rowContent
            .accessibilityElement(children: .contain)
            .accessibilityLabel(accessibilitySummary)
            .accessibilityAddTraits(isSelected ? .isSelected : [])
            .accessibilityIdentifier("largeOldFiles.row")
            .accessibilityValue(Text(verbatim: String(localized: isSelected ? "storage.entry.accessibility.selected" : "storage.entry.accessibility.notSelected")))
            .accessibilityAction(named: Text(String(localized: "largeOldFiles.action.quickLook"))) { onAction(.quickLook) }
            .accessibilityAction(named: Text(String(localized: "largeOldFiles.action.reveal"))) { onAction(.revealInFinder) }
            .accessibilityAction(named: Text(String(localized: "largeOldFiles.action.copyPath"))) { onAction(.copyPath) }
            .accessibilityAction(named: Text(String(localized: "largeOldFiles.exclude.file"))) { onExclude(false) }
            .accessibilityAction(named: Text(String(format: String(localized: "largeOldFiles.exclude.folder"), folderName))) { onExclude(true) }
    }

    private var icon: some View {
        LargeFileThumbnailIcon(
            fallback: fallbackIcon,
            key: isStale ? thumbnailKey + "|changed" : thumbnailKey,
            load: isStale ? nil : loadThumbnail
        )
        .accessibilityHidden(true)
    }

    /// The category symbol with a short extension label, Purge's fallback icon.
    private var fallbackIcon: some View {
        let ext = (file.displayName as NSString).pathExtension.lowercased()
        return Image(systemName: file.category.symbolName)
            .font(.title3)
            .foregroundStyle(Theme.files)
            .frame(width: 32, height: 32)
            .overlay(alignment: .bottomTrailing) {
                if !ext.isEmpty {
                    Text(verbatim: ext.count > 4 ? ".\(ext.prefix(3))…" : ".\(ext)")
                        .font(.system(size: 8, weight: .semibold))
                        .lineLimit(1)
                        .padding(.horizontal, 2)
                        .background(Capsule().fill(.regularMaterial))
                }
            }
            .accessibilityHidden(true)
    }

    private func badge(_ text: String, tint: Color) -> some View {
        Text(text)
            .font(.caption2.weight(.semibold))
            .foregroundStyle(tint)
            .padding(.horizontal, 6)
            .padding(.vertical, 1)
            .background(Capsule().fill(tint.opacity(0.12)))
            .fixedSize()
    }

    private func actionButton(_ action: FfiStorageItemAction, symbol: String, title: String.LocalizationValue) -> some View {
        Button { onAction(action) } label: { Image(systemName: symbol) }
            // Out of the Tab loop like the row's checkbox: a thousand rows would stand between the
            // list's controls and Review. VoiceOver and the context menu still reach every action.
            .focusable(false)
            .buttonStyle(.borderless)
            .help(String(localized: title))
            .accessibilityLabel(Text(String(localized: title)))
    }

    /// "Last used 3 months ago": the later of last opened and last changed.
    private var lastUsedText: String {
        String(format: String(localized: "largeOldFiles.lastUsed"), Self.relativeAge(file.ageDays))
    }

    static func relativeAge(_ days: UInt64) -> String {
        let formatter = RelativeDateTimeFormatter()
        formatter.dateTimeStyle = .named
        formatter.unitsStyle = .full
        let days = Int(min(days, 36_500))
        var components = DateComponents()
        if days >= 365 {
            components.year = -(days / 365)
        } else if days >= 30 {
            components.month = -(days / 30)
        } else {
            components.day = -days
        }
        return formatter.localizedString(from: components)
    }

    private var modelDetail: String {
        String(format: String(localized: "largeOldFiles.model.detail"), file.modelSource)
    }

    private var accessibilitySummary: String {
        var parts = [file.displayName, file.folderLabel, file.size.formattedBytes, lastUsedText]
        if let kind = file.kind { parts.append(kind.badgeText) }
        if !file.modelSource.isEmpty { parts.append(file.modelSource) }
        if let inUseApp {
            parts.append(String(format: String(localized: "largeOldFiles.model.inUse.detail"), inUseApp))
        }
        if file.hardLinked { parts.append(String(localized: "largeOldFiles.badge.hardLink")) }
        if isStale { parts.append(String(localized: "largeOldFiles.badge.changed")) }
        return parts.joined(separator: ", ")
    }
}

// MARK: - Thumbnail

/// Purge `LargeFileThumbnailIcon`: the fallback icon renders at once so scrolling never
/// waits, then the QuickLook thumbnail fades in when one can be drawn. `.task` cancels the
/// render when the row scrolls off-screen.
private struct LargeFileThumbnailIcon<Fallback: View>: View {
    let fallback: Fallback
    let key: String
    let load: ((CGFloat, CGFloat) async -> NSImage?)?

    @Environment(\.displayScale) private var displayScale
    @Environment(\.emeraldReduceMotion) private var reduceMotion
    @State private var thumbnail: NSImage?

    private let slotSize: CGFloat = 32
    private let cornerRadius: CGFloat = 6

    var body: some View {
        ZStack {
            fallback
                .opacity(thumbnail == nil ? 1 : 0)
            if let thumbnail {
                Image(nsImage: thumbnail)
                    .resizable()
                    .interpolation(.high)
                    .aspectRatio(contentMode: .fill)
                    .frame(width: slotSize, height: slotSize)
                    .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                            .strokeBorder(Theme.divider, lineWidth: 0.5)
                    }
                    .transition(.opacity)
            }
        }
        .frame(width: slotSize, height: slotSize)
        .task(id: key) {
            thumbnail = nil
            guard let load else { return }
            let image = await load(slotSize, displayScale > 0 ? displayScale : 2)
            guard !Task.isCancelled, let image else { return }
            withMotionAwareAnimation(.easeInOut(duration: 0.25), reduceMotion: reduceMotion) {
                thumbnail = image
            }
        }
    }
}

// MARK: - Skipped summary

/// What the scan stepped over on purpose (Purge `LargeFileScanSummaryCard`): downloaded AI
/// models, virtual machines and media libraries whole, and cloud-only files that use no
/// space here. Nothing here can be selected; a folder can be shown in Finder.
struct LargeFileSkippedSummary: View {
    let result: FfiLargeFileScanResult
    var onReveal: (FfiLargeFileSkippedFolder) -> Void = { _ in }

    /// Models first, then machines: the order Purge's summary uses.
    private var folders: [FfiLargeFileSkippedFolder] {
        let rank: (FfiLargeFileSkippedKind) -> Int = { kind in
            switch kind {
            case .modelStore: 0
            case .virtualMachine: 1
            }
        }
        return result.skippedFolders.sorted { (rank($0.kind), $1.size) < (rank($1.kind), $0.size) }
    }

    static func hasRows(_ result: FfiLargeFileScanResult) -> Bool {
        !result.skippedFolders.isEmpty || result.cloudOnlyCount > 0
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Text(String(localized: "largeOldFiles.skipped.title"))
                .font(Theme.Font.body.weight(.semibold))
            ForEach(Array(folders.enumerated()), id: \.offset) { _, folder in
                row(
                    symbol: Self.symbol(folder.kind),
                    title: folder.relativeLocation.isEmpty
                        ? folder.displayName : folder.relativeLocation + "/" + folder.displayName,
                    detail: Self.detail(folder),
                    size: folder.sizeComplete
                        ? folder.size.formattedBytes
                        : String(format: String(localized: "largeOldFiles.skipped.partialSize"), folder.size.formattedBytes),
                    reveal: folder.folderId.isEmpty ? nil : { onReveal(folder) }
                )
            }
            if result.cloudOnlyCount > 0 {
                row(
                    symbol: "icloud",
                    title: String(format: String(localized: "largeOldFiles.skipped.cloudCount"), result.cloudOnlyCount),
                    detail: String(localized: "largeOldFiles.skipped.cloud"),
                    size: result.cloudOnlyBytes.formattedBytes
                )
            }
            Text(String(localized: "largeOldFiles.skipped.scope"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("largeOldFiles.skipped.scope")
        }
        .padding(Theme.Spacing.md)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("largeOldFiles.skipped")
    }

    private static func symbol(_ kind: FfiLargeFileSkippedKind) -> String {
        switch kind {
        case .modelStore: "cpu"
        case .virtualMachine: "pc"
        }
    }

    /// The app that owns it, then why its contents aren't rows.
    private static func detail(_ folder: FfiLargeFileSkippedFolder) -> String {
        let reason = switch folder.kind {
        case .modelStore: String(localized: "largeOldFiles.skipped.modelStore")
        case .virtualMachine: String(localized: "largeOldFiles.skipped.virtualMachine")
        }
        return folder.source.isEmpty ? reason : "\(folder.source) · \(reason)"
    }

    private func row(symbol: String, title: String, detail: String, size: String,
                     reveal: (() -> Void)? = nil) -> some View {
        HStack(alignment: .top, spacing: Theme.Spacing.sm) {
            Image(systemName: symbol)
                .foregroundStyle(Theme.textSecondary)
                .frame(width: 20)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(Theme.Font.body).lineLimit(1).truncationMode(.middle).help(title)
                Text(detail).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: Theme.Spacing.sm)
            Text(size).font(Theme.Font.caption.weight(.semibold)).monospacedDigit()
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.trailing)
            if let reveal {
                Button(action: reveal) { Image(systemName: "magnifyingglass") }
                    .buttonStyle(.borderless)
                    .help(String(localized: "largeOldFiles.action.reveal"))
                    .accessibilityLabel(Text(String(localized: "largeOldFiles.action.reveal")))
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("largeOldFiles.skipped.row")
        .accessibilityAction(named: Text(String(localized: "largeOldFiles.action.reveal"))) { reveal?() }
    }
}
