import SwiftUI

/// The menu bar popover, kept to three things: free disk space, what the last checks found to
/// clean up, and a way into the app. It never cleans or moves anything itself.
struct MenuBarView: View {
    @StateObject private var viewModel: MenuBarViewModel
    @Environment(AppState.self) private var appState
    @Environment(\.openWindow) private var openWindow

    init(viewModel: MenuBarViewModel = MenuBarViewModel()) {
        _viewModel = StateObject(wrappedValue: viewModel)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                CrystalIcon(glow: false)
                    .frame(width: 22, height: 22)
                    .accessibilityHidden(true)
                Text("Emerald Core").font(.headline)
            }
            disk
            Text(cleanableLine)
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("menubar.cleanable")
            // Opens the Overview and starts its scan; cleaning still waits for its one confirmation.
            Button {
                appState.quickCleanRequest = UUID()
                openOverview()
            } label: {
                Text(String(localized: "overview.scanEverything"))
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .controlSize(.large)
            .accessibilityIdentifier("menubar.quickClean")
            Button(action: openOverview) {
                Text(String(localized: "menubar.openApp"))
                    .fontWeight(.semibold)
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.large)
            .tint(Theme.emerald)
            .accessibilityIdentifier("menubar.openMain")
        }
        .padding(16)
        .frame(width: 280)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("menubar.workspace")
    }

    private var disk: some View {
        let total = Double(viewModel.diskTotal), used = Double(min(viewModel.diskUsed, viewModel.diskTotal))
        return VStack(alignment: .leading, spacing: 6) {
            Text(total > 0
                 ? String(format: String(localized: "menubar.disk.free"),
                          ByteCountFormatter.string(fromByteCount: Int64(total - used), countStyle: .file),
                          ByteCountFormatter.string(fromByteCount: Int64(total), countStyle: .file))
                 : String(localized: "menubar.disk.unavailable"))
                .font(.body)
            GeometryReader { proxy in
                ZStack(alignment: .leading) {
                    Capsule().fill(Color.secondary.opacity(0.2))
                    Capsule().fill(Theme.emerald)
                        .frame(width: total > 0 ? proxy.size.width * used / total : 0)
                }
            }
            .frame(height: 8)
            .accessibilityHidden(true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("menubar.disk")
    }

    /// The last checks' total, overlaps removed when this session has the paths; otherwise the
    /// saved per-tool totals. Before any check, it says so.
    private var cleanableLine: String {
        let bytes: Int64
        if !appState.overviewFindings.isEmpty, viewModel.diskTotal > 0 {
            bytes = OverviewBreakdown(totalBytes: Int64(viewModel.diskTotal),
                                      freeBytes: Int64(viewModel.diskTotal - min(viewModel.diskUsed, viewModel.diskTotal)),
                                      findings: appState.overviewFindings.mapValues(\.items)).sortedBytes
        } else if !appState.previousOverview.isEmpty {
            // shortcut: saved totals carry no paths, so overlaps between tools are not removed here.
            bytes = appState.previousOverview.values.reduce(0) { $0 + $1.bytes }
        } else {
            return String(localized: "menubar.notChecked")
        }
        return String(format: String(localized: "menubar.cleanable"), ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file))
    }

    /// Opens Overview, bringing the main window back if it was closed.
    private func openOverview() {
        appState.selectProductArea(.overview)
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        let window = NSApp.windows.first { window in
            window.level == .normal && !window.isSheet
                && window.identifier?.rawValue != "com_apple_SwiftUI_Settings_window"
                && window.contentView != nil && window.styleMask.contains(.titled)
        }
        if let window {
            window.makeKeyAndOrderFront(nil)
        } else {
            openWindow(id: "main")
        }
    }
}
