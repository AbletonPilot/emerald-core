import SwiftUI

#if DEBUG
func folderAccessMatrixFixtureMode(arguments: [String]) -> FolderAccessMatrixFixtureMode? {
    let flag = "-uiTestFolderAccessMatrix"
    let flagIndexes = arguments.indices.filter { arguments[$0] == flag }
    guard flagIndexes.count == 1,
          let flagIndex = flagIndexes.first,
          arguments.index(after: flagIndex) < arguments.endIndex,
          arguments.index(flagIndex, offsetBy: 2) == arguments.endIndex else {
        return nil
    }
    return FolderAccessMatrixFixtureMode(rawValue: arguments[arguments.index(after: flagIndex)])
}
#endif

/// Root split view driven by user-goal product areas.
struct ContentView: View {
    @Environment(AppState.self) private var appState
    @Environment(\.emeraldReduceMotion) private var reduceMotion

    @State private var displayedArea: ProductArea = .cleanup
    @State private var slideDelta: CGFloat = 28
    /// Areas opened so far stay mounted, so a scan keeps running and its results,
    /// filters and scroll position are still there when the user comes back.
    @State private var openedAreas: [ProductArea] = []

    var body: some View {
        @Bindable var appState = appState

        NavigationSplitView {
            SidebarView()
        } detail: {
            if appState.hasVisibleProductWorkspace {
                ZStack {
                    // The shown area goes first: the window takes its title from
                    // the first navigation title in the tree.
                    ForEach(Self.activeFirst(openedAreas, displayedArea)) { area in
                        ProductAreaDetailView(area: area)
                            .keptAlive(area == displayedArea)
                            .transition(reduceMotion ? .opacity : .asymmetric(
                                insertion: .offset(y: slideDelta).combined(with: .opacity),
                                removal: .opacity
                            ))
                    }
                }
                // One title for the window, from the shown tool. Hidden workspaces stay
                // mounted, so screens no longer set their own navigation titles.
                .navigationTitle(appState.selectedSection.windowTitle)
            } else {
                AppStoreReleaseBlockedView()
            }
        }
        .background(Theme.surfacePrimary)
        .onAppear {
            displayedArea = appState.selectedProductArea
            openedAreas = [displayedArea]
        }
        .onChange(of: appState.selectedProductArea) { old, new in
            slideDelta = ProductArea.slideDelta(from: old, to: new)
            withMotionAwareAnimation(
                .spring(response: 0.32, dampingFraction: 0.92),
                reduceMotion: reduceMotion
            ) {
                if !openedAreas.contains(new) { openedAreas.append(new) }
                displayedArea = new
            }
        }
        .toolbarBackground(.hidden, for: .windowToolbar)
        .feedbackToast($appState.feedback)
    }
}

extension ContentView {
    static func activeFirst<T: Equatable>(_ items: [T], _ active: T?) -> [T] {
        items.filter { $0 == active } + items.filter { $0 != active }
    }
}

extension View {
    /// Keeps a workspace mounted while another one is shown. The hidden one takes no
    /// clicks, keyboard shortcuts or VoiceOver focus, so a Return meant for the
    /// visible screen can never press a button on a hidden one.
    func keptAlive(_ isActive: Bool) -> some View {
        opacity(isActive ? 1 : 0)
            .allowsHitTesting(isActive)
            .disabled(!isActive)
            .accessibilityHidden(!isActive)
            .zIndex(isActive ? 1 : 0)
    }
}

/// Fail-closed shipping surface used while every App Store workflow is still
/// blocked by its product-specific evidence gate. This is intentionally not a
/// success or feature screen.
private struct AppStoreReleaseBlockedView: View {
    var body: some View {
        ContentUnavailableView {
            Label("App Store build not ready", systemImage: "shippingbox.and.arrow.backward")
        } description: {
            Text("No workflow has completed App Store release verification yet.")
        }
        .accessibilityIdentifier("workspace.releaseBlocked")
    }
}

#Preview {
    ContentView()
        .environment(AppState(productBuildMode: .development))
        .frame(width: 1280, height: 800)
}
