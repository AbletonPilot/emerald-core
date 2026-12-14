import SwiftUI
import EmeraldRustFFI

protocol ApplicationsRelatedDataService: Sendable {
    func scanRelatedData(inventoryID: String) async throws -> FfiAppLeftovers
}

struct LiveApplicationsRelatedDataService: ApplicationsRelatedDataService {
    func scanRelatedData(inventoryID: String) async throws -> FfiAppLeftovers {
        try await EmeraldBridge.shared.scanAppLeftovers(inventoryID: inventoryID)
    }
}

/// Individual application row with real icon, name, size, App Store badge,
/// leftover scanning, and uninstall action.
///
/// Designed for `UninstallerView`'s `LazyVStack`. Loads the real app icon
/// from `NSWorkspace` and lazily fetches leftover data on expand.
///
/// ```swift
/// AppRow(
///     app: someApp,
///     isUninstalling: false,
///     onUninstall: { /* present confirmation */ }
/// )
/// ```
struct AppRow: View {
    enum PrimaryAction: Equatable {
        case uninstall
        case revealInFinder
    }

    let app: FfiInstalledApp
    /// Vendor / signature / last-used metadata for the uninstaller filters.
    /// `nil` until the classification pass resolves (or if it failed).
    var classification: FfiAppClassification? = nil
    var isRunning: Bool = false
    let isUninstalling: Bool
    let onUninstall: () -> Void
    var primaryAction: PrimaryAction = .uninstall
    var relatedDataService: (any ApplicationsRelatedDataService)? = nil
    var ownsContextMenu = true
    var onShowDetails: (() -> Void)? = nil

    @Environment(AppState.self) private var appState

    @State private var isHovered = false
    @State private var isExpanded = false
    @State private var leftovers: FfiAppLeftovers?
    @State private var isLoadingLeftovers = false
    @State private var leftoverError: String?

    @Environment(\.emeraldReduceMotion) private var reduceMotion

    // MARK: - Body

    var body: some View {
        contextualRow
            .accessibilityElement(children: .contain)
            .accessibilityLabel(accessibilityDescription)
            .accessibilityHint(String(localized: "applications.appRow.a11yHint"))
            .accessibilityIdentifier("applications.inventory.row.\(app.inventoryId)")
    }

    @ViewBuilder
    private var contextualRow: some View {
        if ownsContextMenu {
            rowContent.contextMenu { contextMenuItems }
        } else {
            rowContent
        }
    }

    private var rowContent: some View {
        VStack(spacing: 0) {
            mainRow
            if isExpanded {
                detailSection
            }
        }
        .background(rowBackground)
        .clipShape(RoundedRectangle(cornerRadius: Theme.Radius.md))
        .overlay(
            RoundedRectangle(cornerRadius: Theme.Radius.md)
                .stroke(isExpanded ? Theme.applications.opacity(0.2) : .clear, lineWidth: 1)
        )
        .onHover { hovering in isHovered = hovering }
    }

    // MARK: - Accessibility

    private var accessibilityDescription: String {
        var parts = ["\(app.name), \(app.size.formattedBytes)"]
        if app.isAppStore { parts.append(String(localized: "common.appStore")) }
        if isRunning { parts.append(String(localized: "applications.running", defaultValue: "Running")) }
        if app.excluded { parts.append(String(localized: "exclusions.badge.help")) }
        if let leftovers, leftovers.totalSize > 0 {
            parts.append(String(format: String(localized: "approw.a11y.leftovers"), leftovers.files.count, leftovers.totalSize.formattedBytes))
        }
        return parts.joined(separator: ", ")
    }

    // MARK: - Main Row

    private var mainRow: some View {
        HStack(spacing: Theme.Spacing.md) {
            appIcon
            appInfo
            Spacer()
            trailingControls
        }
        .padding(Theme.Spacing.md)
        .contentShape(Rectangle())
        .onTapGesture {
            withMotionAwareAnimation(.easeInOut(duration: 0.2), reduceMotion: reduceMotion) {
                isExpanded.toggle()
            }
            if isExpanded && relatedDataService != nil && leftovers == nil && !isLoadingLeftovers {
                Task { await loadLeftovers() }
            }
        }
    }

    // MARK: - App Icon (async + cached)

    private var appIcon: some View {
        AppIconThumbnail(app: app, fallbackTint: sizeColor)
            .frame(width: 40, height: 40)
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .accessibilityHidden(true)
    }

    // MARK: - App Info

    private var appInfo: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: Theme.Spacing.sm) {
                Text(app.name)
                    .font(Theme.Font.cardTitle)
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                sizeBadge
                if app.isAppStore {
                    appStoreBadge
                }
                if primaryAction == .revealInFinder {
                    manualRemovalBadge
                }
                if isRunning {
                    metaBadge(
                        icon: "play.circle.fill",
                        text: String(localized: "applications.running", defaultValue: "Running"),
                        color: Theme.success
                    )
                }
                if app.excluded {
                    metaBadge(icon: "nosign", text: String(localized: "exclusions.badge"), color: Theme.textSecondary)
                        .help(String(localized: "exclusions.badge.help"))
                        .accessibilityIdentifier("applications.row.excluded")
                }
            }
            HStack(spacing: Theme.Spacing.xs) {
                if !app.version.isEmpty {
                    Text("v\(app.version)")
                        .font(.system(size: 10))
                        .foregroundStyle(.tertiary)
                }
                classificationBadges
                if leftovers != nil || isLoadingLeftovers {
                    leftoverSummaryInline
                }
            }
        }
    }

    // MARK: - Classification Badges

    /// Vendor + signature + unused badges from the uninstaller filter pass.
    /// Renders nothing until `classification` resolves.
    @ViewBuilder
    private var classificationBadges: some View {
        if let classification {
            if !classification.vendor.isEmpty {
                Text(classification.vendor)
                    .font(.system(size: 10))
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
            }
            if classification.isUntrusted {
                metaBadge(
                    icon: "exclamationmark.shield.fill",
                    text: classification.signature == "unsigned"
                        ? String(localized: "approw.badge.unsigned")
                        : String(localized: "approw.badge.adhoc"),
                    color: Theme.warning
                )
            }
            if classification.isUnused {
                metaBadge(
                    icon: "hourglass",
                    text: String(localized: "approw.badge.unused"),
                    color: Theme.info
                )
            }
        }
    }

    private func metaBadge(icon: String, text: String, color: Color) -> some View {
        HStack(spacing: 2) {
            Image(systemName: icon)
                .font(.system(size: 8))
            Text(text)
                .font(.system(size: 9, weight: .semibold))
        }
        .foregroundStyle(color)
        .padding(.horizontal, 5)
        .padding(.vertical, 1)
        .background(Capsule().fill(color.opacity(0.14)))
        .accessibilityLabel(text)
    }

    private var sizeBadge: some View {
        Text(app.size.formattedBytes)
            .font(.system(size: 10, weight: .semibold))
            .foregroundStyle(sizeColor)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(Capsule().fill(sizeColor.opacity(0.12)))
    }

    private var appStoreBadge: some View {
        HStack(spacing: 2) {
            Image(systemName: "applelogo")
                .font(.system(size: 8))
            Text(String(localized: "common.appStore"))
                .font(.system(size: 9, weight: .semibold))
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(Capsule().fill(Color.blue))
        .accessibilityLabel(String(localized: "applications.appStore.a11y"))
    }

    private var manualRemovalBadge: some View {
        HStack(spacing: 2) {
            Image(systemName: "hand.raised.fill")
                .font(.system(size: 8))
            Text(String(localized: "applications.workspace.badge.manual"))
                .font(.system(size: 9, weight: .semibold))
        }
        .foregroundStyle(Theme.warning)
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(Capsule().fill(Theme.warning.opacity(0.14)))
        .accessibilityLabel(String(localized: "applications.workspace.badge.manual.a11y"))
    }

    // MARK: - Leftover Summary Inline

    @ViewBuilder
    private var leftoverSummaryInline: some View {
        if isLoadingLeftovers {
            ProgressView()
                .controlSize(.mini)
        } else if let leftovers, leftovers.totalSize > 0 {
            HStack(spacing: 2) {
                Image(systemName: "doc.on.doc")
                    .font(.system(size: 8))
                Text(String(format: String(localized: leftovers.files.count == 1 ? "approw.leftovers.singular" : "approw.leftovers"), leftovers.files.count, leftovers.totalSize.formattedBytes))
                    .font(.system(size: 10))
            }
            .foregroundStyle(Theme.warning)
        }
    }

    // MARK: - Trailing Controls

    private var trailingControls: some View {
        HStack(spacing: Theme.Spacing.sm) {
            Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                .font(.system(size: 10, weight: .medium))
                .foregroundStyle(.tertiary)
                .motionAwareAnimation(.easeInOut(duration: 0.2), value: isExpanded)

            if isUninstalling {
                ProgressView()
                    .controlSize(.small)
                    .frame(width: 60)
            } else {
                if let onShowDetails {
                    Button(String(localized: "appDetail.section.details"), action: onShowDetails)
                        .buttonStyle(.bordered)
                        .accessibilityLabel(String(format: String(localized: "applications.a11y.openDetails"), app.name))
                        .accessibilityIdentifier("applications.inventory.details.\(app.inventoryId)")
                }
                primaryActionButton
            }
        }
    }

    @ViewBuilder
    private var primaryActionButton: some View {
        switch primaryAction {
        case .uninstall:
            EmeraldButton(
                title: String(localized: "common.uninstall"),
                icon: "trash.fill",
                style: .destructive,
                size: .small,
                action: onUninstall
            )
            .opacity(isHovered || isExpanded ? 1 : 0)
            .motionAwareAnimation(.easeOut(duration: 0.15), value: isHovered)
        case .revealInFinder:
            EmeraldButton(
                title: String(localized: "applications.workspace.action.reveal"),
                icon: "folder",
                style: .secondary,
                size: .small,
                action: onUninstall
            )
            .accessibilityIdentifier("applications.inventory.reveal.\(app.inventoryId)")
        }
    }

    // MARK: - Detail Section

    private var detailSection: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            Divider()
                .padding(.horizontal, Theme.Spacing.md)

            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                detailRow(label: String(localized: "approw.detail.bundleId"), value: app.bundleId)
                detailRow(label: String(localized: "approw.detail.location"), value: app.path)
                if !app.version.isEmpty {
                    detailRow(label: String(localized: "approw.detail.version"), value: app.version)
                }
                detailRow(label: String(localized: "approw.detail.size"), value: app.size.formattedBytes)
                detailRow(label: String(localized: "approw.detail.source"), value: app.isAppStore ? String(localized: "common.appStore") : String(localized: "approw.source.direct"))
                if let classification {
                    if !classification.vendor.isEmpty {
                        detailRow(label: String(localized: "approw.detail.vendor"), value: classification.vendor)
                    }
                    detailRow(label: String(localized: "approw.detail.signature"), value: signatureDisplay(classification.signature))
                    detailRow(label: String(localized: "approw.detail.lastUsed"), value: lastUsedDisplay(classification.daysSinceUsed))
                }
            }
            .padding(.horizontal, Theme.Spacing.lg)

            leftoverDetailSection
                .padding(.horizontal, Theme.Spacing.lg)
                .padding(.bottom, Theme.Spacing.md)
        }
        .motionAwareTransition(.opacity.combined(with: .move(edge: .top)))
    }

    private func detailRow(label: String, value: String) -> some View {
        HStack(alignment: .top, spacing: Theme.Spacing.sm) {
            Text(label)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(Theme.textSecondary)
                .frame(width: 70, alignment: .trailing)
            Text(value)
                .font(.system(size: 11, design: .monospaced))
                .foregroundStyle(.primary)
                .lineLimit(1)
                .truncationMode(.middle)
                .textSelection(.enabled)
                .help(value)
            Spacer()
        }
    }

    // MARK: - Leftover Detail Section

    @ViewBuilder
    private var leftoverDetailSection: some View {
        if isLoadingLeftovers {
            HStack(spacing: Theme.Spacing.sm) {
                ProgressView()
                    .controlSize(.small)
                Text(String(localized: "applications.scanningLeftovers"))
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            .padding(.top, Theme.Spacing.xs)
        } else if let error = leftoverError {
            HStack(spacing: Theme.Spacing.sm) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.system(size: 11))
                    .foregroundStyle(Theme.warning)
                Text(error)
                    .font(Theme.Font.caption)
                    .foregroundStyle(Theme.textSecondary)
            }
            .padding(.top, Theme.Spacing.xs)
        } else if let leftovers {
            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                Divider()
                HStack(spacing: Theme.Spacing.sm) {
                    Image(systemName: "doc.on.doc.fill")
                        .font(.system(size: 12))
                        .foregroundStyle(leftovers.totalSize > 0 ? Theme.warning : Theme.success)
                    if leftovers.files.isEmpty {
                        Text(String(localized: "applications.noLeftovers"))
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(Theme.success)
                    } else {
                        Text(String(format: String(localized: leftovers.files.count == 1 ? "approw.leftover.files.singular" : "approw.leftover.files"), leftovers.files.count, leftovers.totalSize.formattedBytes))
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(Theme.warning)
                    }
                }
                if !leftovers.files.isEmpty {
                    if sharedRelatedItemCount(in: leftovers) > 0 {
                        HStack(spacing: 4) {
                            Image(systemName: "person.2.fill")
                            Text(String(
                                format: String(localized: "applications.leftovers.sharedProtected", defaultValue: "%d shared item(s) · Protected"),
                                sharedRelatedItemCount(in: leftovers)
                            ))
                        }
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(Theme.warning)
                        .accessibilityIdentifier("applications.related.sharedProtected.\(app.inventoryId)")
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        ForEach(leftovers.files.prefix(5), id: \.self) { file in
                            HStack(spacing: 4) {
                                Image(systemName: "doc")
                                    .font(.system(size: 9))
                                    .foregroundStyle(.tertiary)
                                Text(abbreviatedPath(file))
                                    .font(.system(size: 10, design: .monospaced))
                                    .foregroundStyle(Theme.textSecondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .help(file)
                            }
                        }
                        if leftovers.files.count > 5 {
                            Text(String(format: String(localized: "applications.leftovers.more"), leftovers.files.count - 5))
                                .font(.system(size: 10))
                                .foregroundStyle(.tertiary)
                                .padding(.leading, 13)
                        }
                    }
                    .padding(.leading, Theme.Spacing.lg)
                }
            }
            .padding(.top, Theme.Spacing.xs)
        }
    }

    // MARK: - Context Menu

    @ViewBuilder
    private var contextMenuItems: some View {
        if primaryAction == .uninstall {
            Button(String(format: String(localized: "applications.uninstallApp"), app.name)) { onUninstall() }
            Divider()
        }
        Button(String(localized: "common.copyBundleId")) { copyBundleIdToClipboard() }
        if primaryAction == .revealInFinder {
            Button(String(localized: "common.revealInFinder")) { onUninstall() }
        } else if app.path.hasPrefix("/") {
            Button(String(localized: "common.revealInFinder")) { revealInFinder() }
        }
    }

    private func sharedRelatedItemCount(in leftovers: FfiAppLeftovers) -> Int {
        leftovers.files.lazy.filter { $0.hasPrefix("Shared: ") }.count
    }

    private func copyBundleIdToClipboard() {
        NSPasteboard.general.clearContents()
        let didCopy = NSPasteboard.general.setString(app.bundleId, forType: .string)
        appState.feedback = didCopy
            ? .success(String(localized: "approw.feedback.copied"))
            : .error(String(localized: "approw.feedback.copyFailed"))
    }

    private func revealInFinder() {
        guard FileManager.default.fileExists(atPath: app.path) else {
            appState.feedback = .error(String(format: String(localized: "approw.feedback.missing"), app.path))
            return
        }
        NSWorkspace.shared.selectFile(app.path, inFileViewerRootedAtPath: "")
    }

    // MARK: - Appearance

    private var sizeColor: Color {
        if app.size > 500_000_000 { return Theme.danger }
        if app.size > 100_000_000 { return Theme.warning }
        return Theme.applications
    }

    private var rowBackground: Color {
        if isExpanded { return Theme.applications.opacity(0.04) }
        if isHovered { return Theme.applications.opacity(0.03) }
        return .clear
    }

    // MARK: - Helpers

    private func abbreviatedPath(_ path: String) -> String {
        let home = NSHomeDirectory()
        if path.hasPrefix(home) {
            return "~" + path.dropFirst(home.count)
        }
        return path
    }

    /// Human label for a `FfiAppClassification.signature` id.
    private func signatureDisplay(_ signature: String) -> String {
        switch signature {
        case "trusted": return String(localized: "approw.signature.trusted")
        case "ad_hoc": return String(localized: "approw.signature.adhoc")
        case "unsigned": return String(localized: "approw.signature.unsigned")
        default: return String(localized: "approw.signature.unknown")
        }
    }

    /// Human label for "days since last opened", or "Never opened" when nil.
    private func lastUsedDisplay(_ days: UInt64?) -> String {
        guard let days else { return String(localized: "approw.lastUsed.never") }
        if days == 0 { return String(localized: "approw.lastUsed.today") }
        return String(format: String(localized: "approw.lastUsed.days"), days)
    }

    // MARK: - Async Actions

    @MainActor
    private func loadLeftovers() async {
        guard let relatedDataService else { return }
        guard !isLoadingLeftovers else { return }
        isLoadingLeftovers = true
        leftoverError = nil
        do {
            leftovers = try await relatedDataService.scanRelatedData(inventoryID: app.inventoryId)
        } catch {
            leftoverError = String(format: String(localized: "approw.leftover.scanFailed"), error.emeraldUserMessage)
        }
        isLoadingLeftovers = false
    }
}

#if DEBUG
struct ApplicationsRelatedDataUITestService: ApplicationsRelatedDataService {
    func scanRelatedData(inventoryID: String) async throws -> FfiAppLeftovers {
        guard inventoryID == "fixture-pixelmator" else {
            return FfiAppLeftovers(
                appName: "Fixture App",
                bundleId: "fixture",
                files: [],
                totalSize: 0
            )
        }
        return FfiAppLeftovers(
            appName: "Pixelmator Pro",
            bundleId: "com.pixelmatorteam.pixelmator.x",
            files: [
                "Attributable: User cache",
                "Shared: Group container",
            ],
            totalSize: 12_582_912
        )
    }
}
#endif

// MARK: - Previews

#Preview("App Row — Direct Download") {
    AppRow(
        app: FfiInstalledApp(
            inventoryId: "preview-vscode",
            name: "Visual Studio Code",
            bundleId: "com.microsoft.VSCode",
            path: "/Applications/Visual Studio Code.app",
            version: "1.95.0",
            size: 524_288_000,
            isAppStore: false
        ),
        classification: FfiAppClassification(
            bundleId: "com.microsoft.VSCode",
            vendor: "Microsoft Corporation",
            signature: "trusted",
            isUntrusted: false,
            daysSinceUsed: 3,
            isUnused: false
        ),
        isUninstalling: false,
        onUninstall: {}
    )
    .frame(width: 600)
    .padding()
    .environment(AppState())
}

#Preview("App Row — Unused & Unsigned") {
    AppRow(
        app: FfiInstalledApp(
            inventoryId: "preview-old-tool",
            name: "Old Tool",
            bundleId: "com.example.oldtool",
            path: "/Applications/Old Tool.app",
            version: "0.3.1",
            size: 84_000_000,
            isAppStore: false
        ),
        classification: FfiAppClassification(
            bundleId: "com.example.oldtool",
            vendor: "Example",
            signature: "unsigned",
            isUntrusted: true,
            daysSinceUsed: 412,
            isUnused: true
        ),
        isUninstalling: false,
        onUninstall: {}
    )
    .frame(width: 600)
    .padding()
    .environment(AppState())
}

#Preview("App Row — App Store") {
    AppRow(
        app: FfiInstalledApp(
            inventoryId: "preview-xcode",
            name: "Xcode",
            bundleId: "com.apple.dt.Xcode",
            path: "/Applications/Xcode.app",
            version: "16.0",
            size: 12_884_901_888,
            isAppStore: true
        ),
        isUninstalling: false,
        onUninstall: {}
    )
    .frame(width: 600)
    .padding()
    .environment(AppState())
}

#Preview("App Row — Uninstalling") {
    AppRow(
        app: FfiInstalledApp(
            inventoryId: "preview-slack",
            name: "Slack",
            bundleId: "com.tinyspeck.slackmacgap",
            path: "/Applications/Slack.app",
            version: "4.40.120",
            size: 312_000_000,
            isAppStore: false
        ),
        isUninstalling: true,
        onUninstall: {}
    )
    .frame(width: 600)
    .padding()
    .environment(AppState())
}

/// Off-main-thread, cached app-icon loader. The old inline
/// `NSWorkspace.icon(forFile:)` call ran on every row render — heavy
/// enough that fast scrolling left blank stretches while LazyVStack
/// materialized rows. Rows now render instantly with a placeholder and
/// the icon fades in from a shared cache.
struct AppIconThumbnail: View {
    let app: FfiInstalledApp
    var fallbackTint: Color = .secondary

    @State private var image: NSImage?
    @State private var loadedInventoryID: String?

    private static let cache: NSCache<NSString, NSImage> = {
        let cache = NSCache<NSString, NSImage>()
        cache.countLimit = 256
        return cache
    }()

    var body: some View {
        ZStack {
            if loadedInventoryID == app.inventoryId, let image {
                Image(nsImage: image)
                    .resizable()
                    .aspectRatio(contentMode: .fit)
                    .transition(.opacity)
            } else {
                RoundedRectangle(cornerRadius: 8)
                    .fill(
                        LinearGradient(
                            colors: [fallbackTint.opacity(0.30), fallbackTint.opacity(0.12)],
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        )
                    )
                    .overlay(
                        Text(Self.fallbackInitial(for: app.name))
                            .font(.system(size: 18, weight: .bold, design: .rounded))
                            .foregroundStyle(fallbackTint)
                    )
            }
        }
        .task(id: app.inventoryId) {
            let inventoryID = app.inventoryId
            loadedInventoryID = nil
            image = nil
            if let cached = Self.cache.object(forKey: inventoryID as NSString) {
                image = cached
                loadedInventoryID = inventoryID
                return
            }
            guard let data = await EmeraldBridge.shared.installedAppIconData(inventoryID: inventoryID),
                  !Task.isCancelled,
                  let loaded = NSImage(data: data) else { return }
            Self.cache.setObject(loaded, forKey: inventoryID as NSString)
            withAnimation(.easeOut(duration: 0.15)) {
                image = loaded
                loadedInventoryID = inventoryID
            }
        }
    }

    static func fallbackInitial(for name: String) -> String {
        name.first.map { String($0).uppercased() } ?? "A"
    }
}
