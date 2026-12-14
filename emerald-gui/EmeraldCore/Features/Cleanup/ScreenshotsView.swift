import SwiftUI
import AppKit
import ImageIO
import EmeraldRustFFI

/// Screenshots screen — finds macOS screenshots cluttering the Desktop (and the
/// configured capture location) and removes only explicitly selected items.
///
/// Flow: Idle → Scan → Review (select) → Clean → Completed.
///
/// Reviewed results start with no selection. The deletion-mode selector and
/// confirmation describe the core-owned Permanent default or Trash alternative.
struct ScreenshotsView: View {

    @StateObject private var viewModel: ScreenshotsViewModel

    init(viewModel: ScreenshotsViewModel = ScreenshotsViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var state: ScreenshotsViewModel.FlowState { viewModel.flowState }
    private var items: [FfiScreenshotItem] { viewModel.items }

    var body: some View {
        Group {
            if case .idle = state {
                idleView
            } else {
                ScrollView {
                    VStack(spacing: Theme.Spacing.xl) {
                        headerSection
                        flowContent
                    }
                    .padding(Theme.Spacing.xl)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .navigationTitle(String(localized: "screenshots.title"))
        .confirmationDialog(
            String(localized: "screenshots.confirm.title"),
            isPresented: $viewModel.showConfirmation,
            titleVisibility: .visible
        ) {
            Button(viewModel.deletionModeTitle, role: .destructive) {
                Task { await viewModel.executeCleanup() }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: {
            Text(String(
                format: String(localized: "screenshots.confirm.message"),
                viewModel.selectedCount,
                viewModel.selectedBytesTotal.formattedBytes
            ) + "\n\n" + viewModel.deletionModeWarning)
        }
    }

    // MARK: - Idle State

    private var idleView: some View {
        IdleHero(
            icon: "camera.viewfinder",
            tint: Theme.applications,
            title: String(localized: "screenshots.title"),
            subtitle: String(localized: "screenshots.status.idle")
        ) {
            CircularScanButton(
                title: String(localized: "common.scan"),
                tint: Theme.applications
            ) {
                Task { await viewModel.startScan() }
            }
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        VStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "camera.viewfinder")
                .font(.system(size: 48))
                .foregroundStyle(Theme.applications)

            Text(String(localized: "screenshots.title"))
                .font(Theme.Font.screenTitle)

            Text(statusDescription)
                .font(Theme.Font.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .padding(.top, Theme.Spacing.lg)
    }

    private var statusDescription: String {
        switch state {
        case .idle:
            return String(localized: "screenshots.status.idle")
        case .scanning:
            return String(localized: "screenshots.status.scanning")
        case .loaded:
            return String(
                format: String(localized: "screenshots.status.found"),
                items.count, viewModel.totalSize.formattedBytes
            )
        case .cleaning:
            return String(localized: "screenshots.status.cleaning")
        case .completed:
            return String(localized: "screenshots.completed.title")
        case let .error(message):
            return message
        }
    }

    // MARK: - Flow content

    @ViewBuilder
    private var flowContent: some View {
        switch state {
        case .idle:
            // Idle renders as the full-height hero outside this flow.
            EmptyView()
        case .scanning:
            scanningView
        case .loaded:
            loadedView
        case .cleaning:
            cleaningView
        case .completed:
            completedView
        case .error:
            errorView
        }
    }

    // MARK: - Scanning

    private var scanningView: some View {
        LoadingStateView(
            message: String(localized: "screenshots.status.scanning"),
            color: Theme.applications
        )
    }

    // MARK: - Loaded / review

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if items.isEmpty {
                emptyView
            } else {
                summaryHeader
                screenshotList
                actionButtons
            }
        }
    }

    private var emptyView: some View {
        EmptyStateView(
            icon: "checkmark.circle.fill",
            title: String(localized: "screenshots.empty.title"),
            message: String(localized: "screenshots.empty.message"),
            actionTitle: String(localized: "screenshots.scanAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }

    private var summaryHeader: some View {
        HStack(spacing: Theme.Spacing.lg) {
            VStack(alignment: .leading, spacing: 2) {
                Text(viewModel.selectedBytesTotal.formattedBytes)
                    .font(Theme.Font.metricMedium)
                    .foregroundStyle(Theme.applications)
                    .monospacedDigit()
                Text(String(
                    format: String(localized: "screenshots.selected"),
                    "\(viewModel.selectedCount)/\(items.count)"
                ))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            Button(action: toggleSelectAll) {
                Text(String(localized: viewModel.allSelected
                    ? "screenshots.deselectAll" : "screenshots.selectAll"))
                    .font(Theme.Font.caption)
            }
            .buttonStyle(.plain)
            .foregroundStyle(Theme.applications)
        }
        .padding(Theme.Spacing.lg)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .accessibilityElement(children: .combine)
    }

    private func toggleSelectAll() {
        if viewModel.allSelected {
            viewModel.clearSelection()
        } else {
            viewModel.selectAll()
        }
    }

    private var screenshotList: some View {
        LazyVStack(spacing: 0) {
            ForEach(items, id: \.path) { item in
                screenshotRow(item)
                if item.path != items.last?.path {
                    Divider().padding(.leading, 52)
                }
            }
        }
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
    }

    private func screenshotRow(_ item: FfiScreenshotItem) -> some View {
        let isSelected = viewModel.isSelected(item.path)
        let name = (item.path as NSString).lastPathComponent
        return HStack(spacing: Theme.Spacing.md) {
            Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                .font(.system(size: 18))
                .foregroundStyle(isSelected ? Theme.applications : Color.secondary)

            ScreenshotThumbnail(path: item.path)

            VStack(alignment: .leading, spacing: 2) {
                Text(name)
                    .font(Theme.Font.cardTitle)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(ageDescription(item.ageDays))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }

            Spacer()

            SizeLabel(bytes: item.size, style: .compact)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
        .hoverHighlight()
        .contentShape(Rectangle())
        .onTapGesture { viewModel.toggleSelection(path: item.path) }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(name), \(item.size.formattedBytes)")
        .accessibilityAddTraits(isSelected ? [.isSelected, .isButton] : .isButton)
    }

    private func ageDescription(_ days: UInt64) -> String {
        if days == 0 {
            return String(localized: "screenshots.age.today")
        }
        return String(format: String(localized: "screenshots.age.days"), days)
    }

    private var actionButtons: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: String(localized: "screenshots.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                Task { await viewModel.startScan() }
            }
            if viewModel.showsDeletionModeSelector {
                DeletionModeSelector(modes: viewModel.availableDeletionModes, selection: $viewModel.deletionMode)
            }
            EmeraldButton(
                title: viewModel.deletionModeTitle,
                icon: viewModel.deletionModeIcon,
                style: .destructive,
                isDisabled: !viewModel.hasSelection || state == .cleaning
            ) {
                viewModel.requestClean()
            }
        }
    }

    // MARK: - Cleaning

    private var cleaningView: some View {
        LoadingStateView(
            message: String(localized: "screenshots.status.cleaning"),
            color: Theme.applications
        )
    }

    // MARK: - Completed

    private var completedView: some View {
        VStack(spacing: 0) {
            ScrollView {
                if let result = viewModel.cleanupResult {
                    CleanupResultView(
                        summary: CleanSummary(result),
                        title: String(localized: "screenshots.completed.title"),
                        accentColor: Theme.applications
                    )
                }
            }
            ResultBar(tool: "screenshots", status: String(localized: "screenshots.completed.title"),
                      sameSettings: {
                          viewModel.restartFlow()
                          Task { await viewModel.startScan() }
                      },
                      changeSettings: viewModel.restartFlow)
        }
    }

    // MARK: - Error

    private var errorView: some View {
        ErrorStateView(
            message: statusDescription,
            retryTitle: String(localized: "screenshots.tryAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }
}

// MARK: - Thumbnail

/// Async, downsampled, cached thumbnail for a screenshot row.
///
/// Decoding a full-resolution screenshot (often 4K, ~30–50 MB uncompressed)
/// synchronously on the main thread inside a scrolling list janks the UI and
/// blows up memory. Instead this:
/// - generates a small thumbnail off the main thread via ImageIO
///   (`CGImageSourceCreateThumbnailAtIndex`, which decodes only the thumbnail,
///   not the full image),
/// - caches results in a shared `NSCache` that evicts under memory pressure,
/// - shows a distinct glyph for video screen-recordings (which can't be decoded
///   as images) instead of a misleading "broken image" icon.
private struct ScreenshotThumbnail: View {
    let path: String

    private static let renderSize = CGSize(width: 40, height: 28)
    private static let cache = NSCache<NSString, NSImage>()

    @State private var image: NSImage?

    private var isVideo: Bool {
        let ext = (path as NSString).pathExtension.lowercased()
        return ext == "mov" || ext == "mp4"
    }

    var body: some View {
        content
            .frame(width: Self.renderSize.width, height: Self.renderSize.height)
            .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.sm))
            .overlay(
                RoundedRectangle(cornerRadius: Theme.Radius.sm)
                    .stroke(Color.secondary.opacity(0.2), lineWidth: 0.5)
            )
            .accessibilityHidden(true)
            .task(id: path) { await load() }
    }

    @ViewBuilder
    private var content: some View {
        if isVideo {
            Image(systemName: "play.rectangle.fill")
                .font(.system(size: 14))
                .foregroundStyle(Theme.applications)
        } else if let image {
            Image(nsImage: image)
                .resizable()
                .aspectRatio(contentMode: .fill)
        } else {
            Image(systemName: "photo")
                .font(.system(size: 14))
                .foregroundStyle(Theme.applications.opacity(0.5))
        }
    }

    private func load() async {
        guard !isVideo, image == nil else { return }
        let key = path as NSString
        if let cached = Self.cache.object(forKey: key) {
            image = cached
            return
        }
        let p = path
        let maxPixel = Int(max(Self.renderSize.width, Self.renderSize.height) * 3)
        let loaded = await Task.detached(priority: .utility) {
            ScreenshotThumbnail.downsample(path: p, maxPixel: maxPixel)
        }.value
        if let loaded {
            Self.cache.setObject(loaded, forKey: key)
            image = loaded
        }
    }

    /// Decode only a downsampled thumbnail off the main thread.
    nonisolated static func downsample(path: String, maxPixel: Int) -> NSImage? {
        let url = URL(fileURLWithPath: path) as CFURL
        guard let source = CGImageSourceCreateWithURL(url, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixel,
        ]
        guard let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            return nil
        }
        return NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
    }
}

// MARK: - Previews

#Preview("Screenshots") {
    ScreenshotsView()
        .frame(width: 800, height: 600)
}
