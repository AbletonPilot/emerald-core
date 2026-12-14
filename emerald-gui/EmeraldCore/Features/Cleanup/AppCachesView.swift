import SwiftUI
import AppKit
@preconcurrency import EmeraldRustFFI

// App Caches: Purge's explanation database, tier list and per-app grouping
// (purge/Services/ExplanationDatabase.swift, ExplanationResolver.swift, SafetyTierList.swift,
// purge/Resources/explanations.json — MIT, © 2026 Jithin Sabu, commit 7ef6695) applied to the
// engine's System Junk review. Nothing here selects or removes anything.

/// `explanations.json`, bundled unchanged, indexed by key, alias and bundle ID.
enum AppCacheCatalog {
    struct Record: Decodable, Sendable {
        let key: String
        let displayName: String
        let tag: String
        let explanation: String
        let bundleIds: [String]?
        let aliases: [String]?
        let kind: String?

        enum CodingKeys: String, CodingKey {
            case key, tag, explanation, aliases, kind
            case displayName = "display_name"
            case bundleIds = "bundle_ids"
        }
    }

    /// Lowercased key, alias or bundle ID → record. A later entry wins a shared alias, as in Purge.
    private static let index: [String: Record] = {
        guard let url = Bundle.main.url(forResource: "explanations", withExtension: "json"),
              let data = try? Data(contentsOf: url),
              let records = try? JSONDecoder().decode([Record].self, from: data) else { return [:] }
        var index: [String: Record] = [:]
        for record in records {
            for alias in record.aliases ?? [] { index[alias.lowercased()] = record }
        }
        for record in records {
            for id in record.bundleIds ?? [] where index[id.lowercased()] == nil { index[id.lowercased()] = record }
        }
        for record in records { index[record.key.lowercased()] = record }
        return index
    }()

    static var recordCount: Int { Set(index.values.map(\.key)).count }

    static func record(forFolder folder: String) -> Record? {
        index[folder.lowercased()]
    }

    /// Purge's `Explanations` table: the English text is the key, and stays when no translation exists.
    static func localized(_ english: String, in bundle: Bundle = .main) -> String {
        bundle.localizedString(forKey: english, value: english, table: "Explanations")
    }

    // Purge's SafetyTierList, folder-name rules that apply inside Caches and Logs.
    private static let definitelySafe: Set<String> = [
        "node_modules", "deriveddata", ".next", ".nuxt", ".turbo", ".parcel-cache", "__pycache__", ".gradle",
        "target", "build", "dist", "out", ".cache", "venv", ".venv", "_cacache", "_npx", "_logs", "gpucache",
        "shadercache", "cacheddata", "code cache", "dawnwebgpucache", "component_crx_cache", "cachestorage",
        "scriptcache", "documentationcache", "linkthumbnail", "chatmedia", "appinstallationbinarydeltas",
        "corepack", "homebrew", "yarn", "pnpm", "pip", "cocoapods", "pods", ".dart_tool",
    ]
    private static let definitelySafeBundlePrefixes = [
        "com.google.chrome", "org.mozilla.firefox", "com.brave.browser", "company.thebrowser.browser",
        "com.spotify.client", "com.tinyspeck.slackmacgap", "com.figma.desktop", "us.zoom.xos", "com.microsoft.vscode",
        "com.todesktop", "com.raycast.macos", "com.runningwithcrayons.alfred", "com.hnc.discord", "net.whatsapp.whatsapp",
        "ru.keepcoder.telegram", "notion.id", "com.linear", "com.loom.desktop", "com.grammarly", "com.ollama.ollama",
        "com.microsoft.teams",
    ]
    private static let checkFirst: Set<String> = [
        "com.apple.spotlight", "com.apple.mail", "com.apple.photos", "com.apple.music", "com.apple.maps",
        "com.apple.geoservices", "com.dropbox.client2", "com.google.googledrive", "com.google.drivefs",
        "com.microsoft.onedrive", "com.apple.cloudd", "com.1password.1password", "com.apple.icloud",
    ]

    static func tierLevel(forFolder folder: String) -> ProjectArtifactSafety? {
        let lower = folder.lowercased()
        if lower.contains("obsolete") && lower.contains("extension") { return .safe }
        if lower.hasSuffix(".shipit") || definitelySafe.contains(lower) { return .safe }
        if definitelySafeBundlePrefixes.contains(where: { lower.hasPrefix($0) }) { return .safe }
        if checkFirst.contains(lower) { return .checkFirst }
        return nil
    }

    /// Purge's `CacheKind` symbols, so an app without an installed icon still shows what its cache is.
    static func symbol(forKind kind: String?) -> String {
        switch kind {
        case "updater": "arrow.down.circle"
        case "browser": "globe"
        case "messaging": "bubble.left.and.bubble.right"
        case "calls": "video"
        case "ai": "sparkles"
        case "media": "play.rectangle"
        case "photos": "photo"
        case "store": "bag"
        case "design": "paintbrush.pointed"
        case "documents": "doc.text"
        case "cloud": "icloud"
        case "code": "chevron.left.forwardslash.chevron.right"
        case "terminal": "terminal"
        case "packages": "shippingbox"
        case "build": "hammer"
        case "devices": "iphone"
        case "logs": "list.bullet.rectangle"
        case "utilities": "wrench.and.screwdriver"
        case "games": "gamecontroller"
        default: "folder"
        }
    }
}

/// One owning folder's items in one category (Caches or Logs).
struct AppCacheGroup: Identifiable {
    /// The folder directly under Caches or Logs; empty for items sitting there directly.
    let owner: String
    let category: FfiSystemJunkCategory
    let items: [FfiSystemJunkItem]
    let displayName: String
    /// Purge's explanation for this app or folder, when it is known.
    let explanation: String?
    let kind: String?
    let safety: ProjectArtifactSafety
    /// Matched in Purge's database or tier list; otherwise held at Check first.
    let identified: Bool
    let isRunning: Bool
    let totalSize: UInt64
    /// Every file the cleanup removes from this folder.
    let fileCount: UInt64
    /// Items left in place: app state, links, or anything in use.
    let keptCount: UInt64

    var id: String { (category == .userCache ? "c:" : "l:") + owner }
    /// A bundle ID shown under the name, when the folder looks like one.
    var bundleID: String? { owner.contains(".") && !owner.contains(" ") ? owner : nil }
}

enum AppCacheGrouping {
    struct AppInfo: Equatable {
        let name: String
        let isRunning: Bool
    }


    static func groups(items: [FfiSystemJunkItem], appInfo: (String) -> AppInfo?) -> [AppCacheGroup] {
        let byOwner = Dictionary(grouping: items) { "\($0.category == .userCache ? "c" : "l")|\($0.ownerFolder)" }
        return byOwner.values.compactMap { items -> AppCacheGroup? in
            guard let first = items.first else { return nil }
            let owner = first.ownerFolder
            let info = owner.isEmpty ? nil : appInfo(owner)
            let running = !owner.isEmpty && isRunning(owner: owner, appInfo)
            let record = owner.isEmpty ? nil : AppCacheCatalog.record(forFolder: owner)
            let tier = owner.isEmpty ? nil : AppCacheCatalog.tierLevel(forFolder: owner)
            var safety: ProjectArtifactSafety
            let explanation: String?
            if first.category == .userLog {
                safety = .safe
                explanation = String(localized: "appcaches.logs")
            } else if let record {
                safety = record.tag.lowercased() == "safe" ? .safe : .checkFirst
                explanation = AppCacheCatalog.localized(record.explanation)
            } else if let tier {
                safety = tier
                explanation = String(localized: tier == .safe ? "appcaches.tier.safe" : "appcaches.tier.checkFirst")
            } else {
                safety = .checkFirst
                explanation = String(localized: owner.isEmpty ? "appcaches.unattributed.detail" : "appcaches.unknown")
            }
            if running { safety = .checkFirst }
            let name = info?.name ?? record.map { AppCacheCatalog.localized($0.displayName) }
                ?? (owner.isEmpty ? String(localized: "appcaches.unattributed") : owner)
            return AppCacheGroup(owner: owner, category: first.category,
                                 items: items.sorted { $0.size > $1.size },
                                 displayName: name, explanation: explanation, kind: record?.kind,
                                 safety: safety, identified: first.category == .userLog || record != nil || tier != nil,
                                 isRunning: running,
                                 totalSize: items.reduce(0) { $0 &+ $1.size },
                                 fileCount: items.reduce(0) { $0 &+ $1.fileCount },
                                 keptCount: items.reduce(0) { $0 &+ $1.keptCount })
        }
        .sorted { $0.totalSize != $1.totalSize ? $0.totalSize > $1.totalSize : $0.owner < $1.owner }
    }

    /// Whether the app a cache folder belongs to runs: the folder's own bundle ID, or the catalog's
    /// bundle IDs for a folder named after its app ("Google" is Chrome's, "Firefox" Firefox's).
    static func isRunning(owner: String, _ appInfo: (String) -> AppInfo?) -> Bool {
        ([owner] + (AppCacheCatalog.record(forFolder: owner)?.bundleIds ?? []))
            .contains { appInfo($0)?.isRunning == true }
    }

    static func visible(_ groups: [AppCacheGroup], query: String, filter: SafetyFilter, sortByName: Bool) -> [AppCacheGroup] {
        let query = query.trimmingCharacters(in: .whitespaces)
        let matched = groups.filter { group in
            if !filter.matches(isSafe: group.safety == .safe) { return false }
            return query.isEmpty
                || group.displayName.localizedCaseInsensitiveContains(query)
                || group.owner.localizedCaseInsensitiveContains(query)
                || group.items.contains { $0.displayName.localizedCaseInsensitiveContains(query) }
        }
        guard sortByName else { return matched }
        return matched.sorted { $0.displayName.localizedStandardCompare($1.displayName) == .orderedAscending }
    }

    /// Installed app name and running state, from LaunchServices; nil when no app has this bundle ID.
    @MainActor
    static func liveAppInfo(_ owner: String) -> AppInfo? {
        guard owner.contains(".") else {
            // A folder named after a running app with no bundle ID in the catalog ("Cursor").
            return NSWorkspace.shared.runningApplications
                .first { $0.localizedName?.caseInsensitiveCompare(owner) == .orderedSame }
                .map { AppInfo(name: $0.localizedName ?? owner, isRunning: true) }
        }
        guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: owner) else {
            return nil
        }
        let name = FileManager.default.displayName(atPath: url.path)
        return AppInfo(name: name.hasSuffix(".app") ? String(name.dropLast(4)) : name,
                       isRunning: !NSRunningApplication.runningApplications(withBundleIdentifier: owner).isEmpty)
    }
}

/// The System Junk review grouped by app, laid out like Purge's App Caches: one card per app with
/// its icon, bundle ID, explanation, safety and size; expand for the items with their paths.
struct AppCacheGroupsView: View {
    let result: FfiSystemJunkReview
    @Binding var selectedCandidateIDs: Set<String>
    /// The chosen Library folder's path, for Show in Finder and Copy Path.
    let libraryPath: String?

    @State private var groups: [AppCacheGroup] = []
    @State private var search = ""
    @State private var filter: SafetyFilter = .all
    @State private var sortByName = false
    @State private var expanded: Set<String> = []

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.sm) {
            TextField(String(localized: "appcaches.search"), text: $search)
                .textFieldStyle(.roundedBorder).frame(maxWidth: 240)
                .accessibilityIdentifier("appCaches.search")
            let shown = AppCacheGrouping.visible(groups, query: search, filter: filter, sortByName: sortByName)
            header(shown: shown)
            if shown.isEmpty && !groups.isEmpty {
                Text(String(localized: "appcaches.filterEmpty")).foregroundStyle(Theme.textSecondary).padding(.vertical)
            }
            LazyVStack(spacing: Theme.Spacing.sm) {
                ForEach(shown) { group in
                    AppCacheCard(group: group, selectable: result.cleanupAvailable,
                                 selectedCandidateIDs: $selectedCandidateIDs, libraryPath: libraryPath,
                                 isExpanded: Binding(get: { expanded.contains(group.id) },
                                                     set: { if $0 { expanded.insert(group.id) } else { expanded.remove(group.id) } }))
                }
            }
        }
        .task(id: result.items.map(\.candidateId)) {
            groups = AppCacheGrouping.groups(items: result.items) {
                AppCacheGrouping.liveAppInfo($0)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("appCaches.groups")
    }

    /// Purge's header: everything found, a chip per safety level, Select All for the apps shown
    /// (safe ones first) and the sort.
    private func header(shown: [AppCacheGroup]) -> some View {
        let safe = groups.filter { $0.safety == .safe }.reduce(0) { $0 + $1.items.count }
        return ResultHeader(
            tool: "systemJunk", count: result.items.count, bytes: result.totalSize,
            chips: SafetyFilter.chips(safe: safe, checkFirst: result.items.count - safe),
            selectedChip: Binding(rawValue: $filter),
            selectAll: result.cleanupAvailable ? SafeFirstSelectAll(entries: shown.flatMap { group in
                group.items.map {
                    .init(key: $0.candidateId, isSafe: group.safety == .safe,
                          isSelected: selectedCandidateIDs.contains($0.candidateId), bytes: $0.size)
                }
            }, filter: filter) : nil,
            onSelect: { selectedCandidateIDs = $0.applied(to: selectedCandidateIDs) },
            sortOptions: [ResultSortOption(id: "size", title: String(localized: "devprojects.sort.size")),
                          ResultSortOption(id: "name", title: String(localized: "devprojects.sort.name"))],
            selectedSort: Binding(get: { sortByName ? "name" : "size" }, set: { sortByName = $0 == "name" }),
            hiddenSelected: selectedCandidateIDs.subtracting(shown.flatMap { $0.items.map(\.candidateId) }).count,
            deselectAll: { selectedCandidateIDs.removeAll() }
        )
    }
}

private struct AppCacheCard: View {
    let group: AppCacheGroup
    let selectable: Bool
    @Binding var selectedCandidateIDs: Set<String>
    let libraryPath: String?
    @Binding var isExpanded: Bool

    private func setSelected(_ ids: [String], _ selected: Bool) {
        guard selectable else { return }
        if selected { selectedCandidateIDs.formUnion(ids) } else { selectedCandidateIDs.subtract(ids) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Theme.Spacing.sm) {
                // One source per item, so a partly selected app shows the mixed state.
                Toggle(sources: group.items.map { item in
                    Binding(get: { selectedCandidateIDs.contains(item.candidateId) },
                            set: { setSelected([item.candidateId], $0) })
                }, isOn: \.self) { EmptyView() }
                    .toggleStyle(LightCheckboxStyle()).disabled(!selectable)
                    .accessibilityLabel(Text(String(format: String(localized: "appcaches.a11y.select"), group.displayName)))
                Button { isExpanded.toggle() } label: {
                    HStack(alignment: .top, spacing: Theme.Spacing.sm) {
                        icon.frame(width: 28, height: 28)
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: Theme.Spacing.xs) {
                                Text(group.displayName).font(Theme.Font.cardTitle)
                                if group.category == .userLog {
                                    Text(String(localized: "systemJunk.category.userLog"))
                                        .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                                }
                                if group.isRunning {
                                    Text(String(localized: "appcaches.running"))
                                        .font(Theme.Font.caption).foregroundStyle(Theme.warning)
                                }
                            }
                            if let bundleID = group.bundleID {
                                Text(bundleID).font(Theme.Font.caption.monospaced()).foregroundStyle(Theme.textSecondary)
                            }
                            if group.keptCount > 0 {
                                Text(appCacheKept(group.keptCount))
                                    .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                                    .accessibilityIdentifier("appCaches.group.\(group.id).kept")
                            }
                            if let explanation = group.explanation {
                                Text(explanation).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                                    .lineLimit(isExpanded ? nil : 1)
                            }
                        }
                        Spacer()
                        Text(appCacheSummary(files: group.fileCount, size: group.totalSize))
                            .monospacedDigit()
                        DevProjectSafetyBadge(safety: group.safety)
                        Image(systemName: "chevron.down")
                            .rotationEffect(.degrees(isExpanded ? 180 : 0))
                            .foregroundStyle(Theme.textSecondary)
                            .accessibilityHidden(true)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint(Text(String(localized: isExpanded ? "common.a11y.collapse" : "common.a11y.expand")))
            }
            .padding(Theme.Spacing.sm)
            if isExpanded {
                Divider()
                ForEach(group.items, id: \.candidateId) { item in
                    row(item)
                }
            }
        }
        .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("appCaches.group.\(group.id)")
    }

    @ViewBuilder private var icon: some View {
        if let bundleID = group.bundleID,
           let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID) {
            Image(nsImage: NSWorkspace.shared.icon(forFile: url.path)).resizable().accessibilityHidden(true)
        } else {
            Image(systemName: AppCacheCatalog.symbol(forKind: group.category == .userLog ? "logs" : group.kind))
                .font(.system(size: 18)).foregroundStyle(Theme.textSecondary).accessibilityHidden(true)
        }
    }

    /// The folder the cleanup empties: everything inside it goes, the folder itself stays.
    private func row(_ item: FfiSystemJunkItem) -> some View {
        let folder = item.relativeLocation.isEmpty ? item.locationLabel : item.relativeLocation
        let path = [libraryPath, folder].compactMap { $0 }.joined(separator: "/")
        return HStack(alignment: .top, spacing: Theme.Spacing.sm) {
            Toggle(isOn: Binding(get: { selectedCandidateIDs.contains(item.candidateId) },
                                 set: { setSelected([item.candidateId], $0) })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(folder).font(Theme.Font.body).lineLimit(1).truncationMode(.middle)
                    Text(String(localized: "appcaches.wholeFolder"))
                        .font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                        .lineLimit(2)
                }
            }
            .toggleStyle(LightCheckboxStyle(showsLabel: true)).disabled(!selectable)
            Spacer()
            Text(item.size.formattedBytes).monospacedDigit()
            if libraryPath != nil {
                Button {
                    NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
                } label: { Image(systemName: "magnifyingglass") }
                    .buttonStyle(.borderless)
                    .help(String(localized: "devprojects.recovery.show"))
                    .accessibilityLabel(Text(String(localized: "devprojects.recovery.show")))
                Button {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(path, forType: .string)
                } label: { Image(systemName: "doc.on.doc") }
                    .buttonStyle(.borderless)
                    .help(String(localized: "devjunk.copyPath"))
                    .accessibilityLabel(Text(String(localized: "devjunk.copyPath")))
            }
        }
        .padding(.horizontal, Theme.Spacing.md).padding(.vertical, 4)
    }
}

/// "2,501 files · 1.2 GB" (and "1 file · …" where a language has a singular): what one cleanup
/// of the folder removes.
func appCacheSummary(files: UInt64, size: UInt64) -> String {
    files == 1
        ? String(format: String(localized: "appcaches.summary.one"), size.formattedBytes)
        : String.localizedStringWithFormat(String(localized: "appcaches.summary"), files, size.formattedBytes)
}

/// What stays in the folder: in use, app data or a link.
func appCacheKept(_ count: UInt64) -> String {
    count == 1
        ? String(localized: "appcaches.kept.one")
        : String.localizedStringWithFormat(String(localized: "appcaches.kept"), count)
}
