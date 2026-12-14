import SwiftUI
import EmeraldRustFFI

/// Broken Login Items screen — a **detection-only** view of orphaned macOS
/// Background Task Management (BTM) records: login items / launch agents whose
/// target executable or app bundle no longer exists.
///
/// There is no in-app removal button: safely deleting a BTM record is a
/// privileged operation Apple reserves for System Settings → General → Login
/// Items. The screen lists the orphans and opens that pane for the user.
///
/// Flow: Idle → Scan → Review (read-only) ↘ Open Settings.
struct BrokenLoginItemsView: View {

    @StateObject private var viewModel: BrokenLoginItemsViewModel

    init(viewModel: BrokenLoginItemsViewModel = BrokenLoginItemsViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    private var state: BrokenLoginItemsViewModel.FlowState { viewModel.flowState }
    private var items: [FfiBrokenLoginItem] { viewModel.items }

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
        .navigationTitle(String(localized: "brokenlogin.title"))
    }

    // MARK: - Idle State

    private var idleView: some View {
        IdleHero(
            icon: "person.crop.circle.badge.exclamationmark",
            tint: .orange,
            title: String(localized: "brokenlogin.title"),
            subtitle: String(localized: "brokenlogin.status.idle")
        ) {
            CircularScanButton(
                title: String(localized: "common.scan"),
                tint: .orange
            ) {
                Task { await viewModel.startScan() }
            }
        }
    }

    // MARK: - Header

    private var headerSection: some View {
        VStack(spacing: Theme.Spacing.sm) {
            Image(systemName: "person.crop.circle.badge.exclamationmark")
                .font(.system(size: 48))
                .foregroundStyle(Theme.cleanup)

            Text(String(localized: "brokenlogin.title"))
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
            return String(localized: "brokenlogin.status.idle")
        case .scanning:
            return String(localized: "brokenlogin.status.scanning")
        case .loaded:
            return String(
                format: String(localized: "brokenlogin.status.found"),
                items.count, Int(viewModel.totalScanned)
            )
        case let .error(message):
            return message
        }
    }

    // MARK: - Flow content

    @ViewBuilder
    private var flowContent: some View {
        switch state {
        case .idle:
            EmptyView()
        case .scanning:
            scanningView
        case .loaded:
            loadedView
        case .error:
            errorView
        }
    }

    // MARK: - Scanning

    private var scanningView: some View {
        LoadingStateView(
            message: String(localized: "brokenlogin.status.scanning"),
            color: .orange
        )
    }

    // MARK: - Loaded / review (read-only)

    private var loadedView: some View {
        VStack(spacing: Theme.Spacing.lg) {
            if items.isEmpty {
                emptyView
            } else {
                infoBanner
                itemList
                actionButtons
            }
        }
    }

    private var emptyView: some View {
        EmptyStateView(
            icon: "checkmark.circle.fill",
            title: String(localized: "brokenlogin.empty.title"),
            message: String(
                format: String(localized: "brokenlogin.empty.message"),
                Int(viewModel.totalScanned)
            ),
            actionTitle: String(localized: "brokenlogin.scanAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }

    /// Explains that removal happens in System Settings — these records are
    /// not safe to delete programmatically.
    private var infoBanner: some View {
        HStack(alignment: .top, spacing: Theme.Spacing.md) {
            Image(systemName: "info.circle.fill")
                .foregroundStyle(Theme.cleanup)
            Text(String(localized: "brokenlogin.banner"))
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .padding(Theme.Spacing.lg)
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .accessibilityElement(children: .combine)
    }

    private var itemList: some View {
        LazyVStack(spacing: 0) {
            ForEach(items, id: \.identifier) { item in
                itemRow(item)
                if item.identifier != items.last?.identifier {
                    Divider().padding(.leading, 52)
                }
            }
        }
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(.ultraThinMaterial))
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
    }

    private func itemRow(_ item: FfiBrokenLoginItem) -> some View {
        HStack(spacing: Theme.Spacing.md) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 16))
                .foregroundStyle(Theme.warning)
                .frame(width: 28, height: 28)
                .background(RoundedRectangle(cornerRadius: Theme.Radius.sm).fill(Theme.warning.opacity(0.1)))

            VStack(alignment: .leading, spacing: 2) {
                Text(item.name)
                    .font(Theme.Font.cardTitle)
                    .lineLimit(1)
                Text(subtitle(for: item))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
                Text(String(format: String(localized: "brokenlogin.missing"), item.missingPath))
                    .font(Theme.Font.caption)
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.head)
            }

            Spacer()

            Text(String(localized: item.enabled ? "brokenlogin.enabled" : "brokenlogin.disabled"))
                .font(Theme.Font.caption)
                .foregroundStyle(item.enabled ? Theme.warning : Color.secondary)
        }
        .padding(.vertical, Theme.Spacing.sm)
        .padding(.horizontal, Theme.Spacing.md)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityLabel("\(item.name), \(subtitle(for: item))")
    }

    /// "<item type> · <developer>", dropping the developer when BTM omits it.
    private func subtitle(for item: FfiBrokenLoginItem) -> String {
        if let developer = item.developer, !developer.isEmpty {
            return "\(item.itemType) · \(developer)"
        }
        return item.itemType
    }

    private var actionButtons: some View {
        HStack(spacing: Theme.Spacing.md) {
            EmeraldButton(title: String(localized: "brokenlogin.scanAgain"), icon: "arrow.clockwise", style: .secondary) {
                Task { await viewModel.startScan() }
            }
            EmeraldButton(
                title: String(localized: "brokenlogin.openSettings"),
                icon: "gearshape",
                style: .primary
            ) {
                viewModel.openLoginItemsSettings()
            }
        }
    }

    // MARK: - Error

    private var errorView: some View {
        ErrorStateView(
            message: statusDescription,
            retryTitle: String(localized: "brokenlogin.tryAgain")
        ) {
            Task { await viewModel.startScan() }
        }
    }
}

// MARK: - Previews

#Preview("Broken Login Items") {
    BrokenLoginItemsView()
        .frame(width: 800, height: 600)
}
