import SwiftUI

/// Hosts one product area: the tool the sidebar chose, with the area's other opened tools
/// kept mounted behind it. The sidebar lists every tool, so there is no tool bar here.
struct ProductAreaDetailView: View {
    @Environment(AppState.self) private var appState

    let area: ProductArea
    /// Tools opened in this area stay mounted, like the areas themselves.
    @State private var openedTools: [SidebarSection] = []

    private var currentTool: SidebarSection? { appState.selectedTool(in: area) }

    var body: some View {
        ZStack {
            ForEach(ContentView.activeFirst(openedTools, currentTool)) { tool in
                toolView(for: tool)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .keptAlive(tool == currentTool)
            }
        }
        .onAppear { open(currentTool) }
        .onChange(of: currentTool) { _, tool in open(tool) }
        .background(Theme.surfacePrimary)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(area.title)
        .accessibilityIdentifier("workspace.area.\(area.rawValue)")
    }

    private func open(_ tool: SidebarSection?) {
        if let tool, !openedTools.contains(tool) { openedTools.append(tool) }
    }

    @ViewBuilder
    private func toolView(for section: SidebarSection) -> some View {
        switch section {
        case .overview:
            OverviewView()
        case .tips:
            TipsView()
        case .systemJunk:
            SystemJunkView()
        case .devJunk:
            DevJunkView()
        case .aiWorkspace:
            AiWorkspaceView()
        case .mailAttachments:
            MailAttachmentsView()
        case .trashBins:
            TrashAccessView()
        case .malwareRemoval:
            MalwareRemovalView()
        case .projectSecurity:
            ProjectSecurityView()
        case .startupItems:
            SpeedView()
        case .batteryHealth:
            SpeedView()
        case .networkMonitor:
            SpeedView()
        case .uninstaller:
            ApplicationsView(initialTab: .inventory)
        case .updater:
            ApplicationsView(initialTab: .updates)
        case .spaceLens:
            SpaceLensView()
        case .largeOldFiles:
            LargeOldFilesView()
        case .duplicates:
            DuplicatesView()
        case .similarImages:
            SimilarImagesView()
        case .downloadsCleanup:
#if DEBUG
            if let mode = folderAccessMatrixFixtureMode(arguments: ProcessInfo.processInfo.arguments) {
                DownloadsCleanupView(viewModel: .makeFixture(mode: mode))
            } else {
                DownloadsCleanupView()
            }
#else
            DownloadsCleanupView()
#endif
        case .installers:
            // Reuse selected-root authority and central Trash, never the legacy
            // implicit-Downloads/permanent-cleanup InstallersViewModel.
            DownloadsCleanupView(viewModel: .init(reviewScope: .installers))
        case .screenshots:
            DownloadsCleanupView(viewModel: .init(reviewScope: .screenshots))
        case .brokenPreferences:
            BrokenPreferencesView()
        case .brokenLoginItems, .universalBinaries,
             .realtimeProtection, .privacy, .privacyTraces,
             .optimization, .maintenance, .activityLog,
             .extensions, .systemExtensions,
             .shredder, .cloudCleanup, .iosBackups:
            UnsupportedRouteView(section: section)
        }
    }
}

/// Defensive fallback for programmer error. ProductArea membership prevents
/// this from being selected in the product UI.
private struct UnsupportedRouteView: View {
    let section: SidebarSection

    var body: some View {
        ContentUnavailableView {
            Label(
                String(localized: "This feature isn’t available in this version of Emerald Core."),
                systemImage: "exclamationmark.shield"
            )
        } description: {
            Text(section.productName)
        }
        .accessibilityIdentifier("workspace.unsupported")
    }
}
