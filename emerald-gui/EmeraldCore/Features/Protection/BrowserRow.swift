import SwiftUI
import EmeraldRustFFI

/// Standalone browser row component for the Privacy cleanup screen.
///
/// Displays browser information (name, icon, data size, path count) with
/// selection toggle, expandable detail section showing data paths, per-row
/// quick action button, and context menu for additional operations.
///
/// ## Usage
/// ```swift
/// BrowserRow(
///     browser: browserData,
///     isSelected: selected.contains(browser.browserName),
///     onToggleSelection: { toggleSelection(browser) },
///     onClean: { requestClean(browser) }
/// )
/// ```
struct BrowserRow: View {

    // MARK: - Properties

    /// Browser data from Rust FFI scan
    let browser: FfiBrowserData

    /// Whether this browser is selected for batch cleanup
    let isSelected: Bool

    /// Callback to toggle selection state
    let onToggleSelection: () -> Void

    /// Callback to request cleaning this individual browser
    let onClean: () -> Void

    // MARK: - Environment

    @Environment(AppState.self) private var appState

    // MARK: - State

    @State private var isExpanded = false
    @State private var isHovered = false

    @Environment(\.emeraldReduceMotion) private var reduceMotion

    // MARK: - Body

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            mainRow
            if isExpanded {
                detailSection
            }
        }
        .background(rowBackground)
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .stroke(rowBorder, lineWidth: 1)
        )
        .onHover { hovering in
            isHovered = hovering
        }
        .contextMenu { contextMenuItems }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(
            String(format: String(localized: "browserRow.a11y"), browser.browserName, browser.humanReadableSize, browser.dataPaths.count)
        )
    }

    // MARK: - Main Row

    private var mainRow: some View {
        HStack(spacing: Theme.Spacing.md) {
            selectionToggle
            browserIcon
            browserInfo
            Spacer()
            trailingControls
        }
        .padding(Theme.Spacing.md)
        .contentShape(Rectangle())
    }

    // MARK: - Selection Toggle

    private var selectionToggle: some View {
        Toggle(isOn: Binding(
            get: { isSelected },
            set: { _ in onToggleSelection() }
        )) {
            EmptyView()
        }
        .toggleStyle(.checkbox)
        .accessibilityLabel(String(format: String(localized: isSelected ? "common.deselectItem" : "common.selectItem"), browser.browserName))
    }

    // MARK: - Browser Icon

    private var browserIcon: some View {
        Image(systemName: Self.browserIcon(browser.browserName))
            .font(.system(size: 24))
            .foregroundStyle(browserIconColor)
            .frame(width: Theme.IconSize.rowLarge, height: Theme.IconSize.rowLarge)
            .background(
                RoundedRectangle(cornerRadius: Theme.Radius.sm)
                    .fill(browserIconColor.opacity(0.12))
            )
    }

    // MARK: - Browser Info

    private var browserInfo: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
            Text(browser.browserName)
                .font(Theme.Font.cardTitle)
                .lineLimit(1)

            HStack(spacing: Theme.Spacing.sm) {
                Label(browser.humanReadableSize, systemImage: "internaldrive")
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)

                Text("•")
                    .font(Theme.Font.caption)
                    .foregroundStyle(.tertiary)

                Label(
                    String(format: String(localized: String.LocalizationValue(browser.dataPaths.count == 1 ? "browserRow.pathCount.singular" : "browserRow.pathCount")), browser.dataPaths.count),
                    systemImage: "folder"
                )
                .font(Theme.Font.caption)
                .foregroundStyle(Theme.textSecondary)
            }
        }
    }

    // MARK: - Trailing Controls

    private var trailingControls: some View {
        HStack(spacing: Theme.Spacing.sm) {
            // Size badge
            Text(browser.humanReadableSize)
                .font(.system(size: 13, weight: .semibold, design: .rounded))
                .foregroundStyle(Theme.protection)
                .monospacedDigit()

            // Expand/collapse button
            Button {
                withMotionAwareAnimation(.spring(response: 0.3, dampingFraction: 0.8), reduceMotion: reduceMotion) {
                    isExpanded.toggle()
                }
            } label: {
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Theme.textSecondary)
                    .rotationEffect(.degrees(isExpanded ? 90 : 0))
                    .motionAwareAnimation(.spring(response: 0.3, dampingFraction: 0.8), value: isExpanded)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(String(localized: isExpanded ? "common.collapseDetails" : "common.expandDetails"))

            // Quick clean button
            quickCleanButton
        }
    }

    private var quickCleanButton: some View {
        Button {
            onClean()
        } label: {
            Image(systemName: "trash.circle.fill")
                .font(.system(size: 20))
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(Theme.protection)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(String(format: String(localized: "browserRow.cleanData.a11y"), browser.browserName))
    }

    // MARK: - Detail Section

    private var detailSection: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Divider()
                .padding(.horizontal, Theme.Spacing.md)

            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                Text(String(localized: "privacy.stat.dataPaths"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
                    .textCase(.uppercase)
                    .padding(.horizontal, Theme.Spacing.lg)

                ForEach(browser.dataPaths, id: \.self) { path in
                    HStack(spacing: Theme.Spacing.sm) {
                        Image(systemName: pathIcon(path))
                            .font(.system(size: 11))
                            .foregroundStyle(.tertiary)
                            .frame(width: 16)

                        Text(abbreviatePath(path))
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(Theme.textSecondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .textSelection(.enabled)
                    }
                    .padding(.horizontal, Theme.Spacing.lg)
                }
            }
            .padding(.vertical, Theme.Spacing.sm)
        }
        .motionAwareTransition(.move(edge: .top).combined(with: .opacity))
    }

    // MARK: - Context Menu

    @ViewBuilder
    private var contextMenuItems: some View {
        Button {
            onClean()
        } label: {
            Label(String(format: String(localized: "browserRow.clean"), browser.browserName), systemImage: "trash")
        }

        Divider()

        Button {
            onToggleSelection()
        } label: {
            Label(
                String(localized: isSelected ? "common.deselect" : "common.select"),
                systemImage: isSelected ? "checkmark.circle" : "circle"
            )
        }

        Divider()

        if let firstPath = browser.dataPaths.first {
            Button {
                copyPathsToClipboard()
            } label: {
                Label(String(localized: "common.copyPaths"), systemImage: "doc.on.doc")
            }

            Button {
                revealInFinder(firstPath)
            } label: {
                Label(String(localized: "common.revealInFinder"), systemImage: "folder")
            }
        }
    }

    // MARK: - Background & Border

    private var rowBackground: Color {
        if isSelected {
            return Theme.protection.opacity(0.08)
        }
        if isHovered {
            return Theme.protection.opacity(0.04)
        }
        return Theme.surfaceSecondary.opacity(0.5)
    }

    private var rowBorder: Color {
        if isSelected {
            return Theme.protection.opacity(0.3)
        }
        return Color.clear
    }

    // MARK: - Helpers

    /// Map browser name to SF Symbol icon
    static func browserIcon(_ name: String) -> String {
        switch name.lowercased() {
        case "safari":  return "safari"
        case "chrome":  return "globe"
        case "firefox": return "flame.fill"
        case "arc":     return "circle.hexagongrid.fill"
        case "edge":    return "globe.americas.fill"
        case "brave":   return "shield.lefthalf.filled"
        case "opera":   return "theatermasks.fill"
        default:        return "globe"
        }
    }

    /// Browser-specific icon tint color
    private var browserIconColor: Color {
        switch browser.browserName.lowercased() {
        case "safari":  return .blue
        case "chrome":  return Color(red: 0.26, green: 0.52, blue: 0.96)
        case "firefox": return .orange
        case "arc":     return Color(red: 0.55, green: 0.35, blue: 0.95)
        case "edge":    return Color(red: 0.0, green: 0.47, blue: 0.84)
        case "brave":   return Color(red: 0.98, green: 0.40, blue: 0.24)
        case "opera":   return .red
        default:        return .secondary
        }
    }

    /// Abbreviate home directory portion of path for display
    private func abbreviatePath(_ path: String) -> String {
        if let home = ProcessInfo.processInfo.environment["HOME"] {
            return path.replacingOccurrences(of: home, with: "~")
        }
        return path
    }

    /// Determine icon for a data path based on its type
    private func pathIcon(_ path: String) -> String {
        let lower = path.lowercased()
        if lower.contains("history") { return "clock" }
        if lower.contains("cookie") { return "cylinder.split.1x2" }
        if lower.contains("cache") { return "internaldrive" }
        if lower.contains("local storage") || lower.contains("localstorage") { return "tray.full" }
        if lower.contains("database") { return "cylinder" }
        return "doc"
    }

    /// Copy all data paths to system clipboard
    private func copyPathsToClipboard() {
        let text = browser.dataPaths.joined(separator: "\n")
        NSPasteboard.general.clearContents()
        let didCopy = NSPasteboard.general.setString(text, forType: .string)
        let count = browser.dataPaths.count
        appState.feedback = didCopy
            ? .success(String(format: String(localized: String.LocalizationValue(count == 1 ? "browserRow.feedback.copied.singular" : "browserRow.feedback.copied")), count))
            : .error(String(localized: "browserRow.feedback.copyFailed"))
    }

    /// Reveal a path in Finder
    private func revealInFinder(_ path: String) {
        guard FileManager.default.fileExists(atPath: path) else {
            appState.feedback = .error(String(format: String(localized: "browserRow.pathMissing"), path))
            return
        }
        let url = URL(fileURLWithPath: path)
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }
}

// MARK: - Previews

#Preview("Browser Row — Default") {
    VStack(spacing: 8) {
        BrowserRow(
            browser: FfiBrowserData(
                browserName: "Safari",
                totalSize: 52_428_800,
                isInstalled: true,
                dataPaths: [
                    "/Users/user/Library/Safari/History.db",
                    "/Users/user/Library/Safari/LocalStorage",
                    "/Users/user/Library/Caches/com.apple.Safari",
                    "/Users/user/Library/Cookies/Cookies.binarycookies",
                ],
                humanReadableSize: "50.0 MB"
            ),
            isSelected: true,
            onToggleSelection: {},
            onClean: {}
        )

        BrowserRow(
            browser: FfiBrowserData(
                browserName: "Chrome",
                totalSize: 157_286_400,
                isInstalled: true,
                dataPaths: [
                    "/Users/user/Library/Application Support/Google/Chrome/Default/History",
                    "/Users/user/Library/Application Support/Google/Chrome/Default/Cookies",
                    "/Users/user/Library/Caches/Google/Chrome",
                ],
                humanReadableSize: "150.0 MB"
            ),
            isSelected: false,
            onToggleSelection: {},
            onClean: {}
        )

        BrowserRow(
            browser: FfiBrowserData(
                browserName: "Firefox",
                totalSize: 31_457_280,
                isInstalled: true,
                dataPaths: [
                    "/Users/user/Library/Application Support/Firefox/Profiles/abc123/places.sqlite",
                    "/Users/user/Library/Application Support/Firefox/Profiles/abc123/cookies.sqlite",
                ],
                humanReadableSize: "30.0 MB"
            ),
            isSelected: true,
            onToggleSelection: {},
            onClean: {}
        )
    }
    .padding()
    .frame(width: 700)
    .environment(AppState())
}

#Preview("All Browsers") {
    VStack(spacing: 8) {
        ForEach(
            [
                ("Safari", "safari", 52_428_800, "50.0 MB"),
                ("Chrome", "globe", 157_286_400, "150.0 MB"),
                ("Firefox", "flame.fill", 31_457_280, "30.0 MB"),
                ("Arc", "circle.hexagongrid.fill", 20_971_520, "20.0 MB"),
                ("Edge", "globe.americas.fill", 10_485_760, "10.0 MB"),
                ("Brave", "shield.lefthalf.filled", 5_242_880, "5.0 MB"),
                ("Opera", "theatermasks.fill", 2_097_152, "2.0 MB"),
            ],
            id: \.0
        ) { name, _, size, readable in
            BrowserRow(
                browser: FfiBrowserData(
                    browserName: name,
                    totalSize: UInt64(size),
                    isInstalled: true,
                    dataPaths: ["/Users/user/Library/\(name)/data"],
                    humanReadableSize: readable
                ),
                isSelected: true,
                onToggleSelection: {},
                onClean: {}
            )
        }
    }
    .padding()
    .frame(width: 700)
    .environment(AppState())
}
