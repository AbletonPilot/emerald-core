// Adapted from Purge (https://github.com/jithin-sabu/purge-app,
// commit 7ef669531addc5e8992104895dac23949c2b685f): Models/OverviewBreakdown.swift
// and Services/VolumeCapacityReader.swift. MIT License, Copyright (c) 2026 Jithin Sabu;
// see Resources/ThirdPartyNotices.txt.

import Foundation
import SwiftUI

/// What the Overview sorts the disk into: the tools whose findings are files on it.
/// Order matters: a byte goes to the first category that finds it.
enum OverviewCategory: String, CaseIterable, Identifiable, Sendable {
    case systemJunk
    case devJunk
    /// Before Large Files: a Codex session file both list is AI Workspace's, counted once.
    case aiWorkspace
    case largeFiles
    case duplicates
    case applications

    var id: String { rawValue }

    var tool: SidebarSection {
        switch self {
        case .systemJunk: return .systemJunk
        case .devJunk: return .devJunk
        case .aiWorkspace: return .aiWorkspace
        case .largeFiles: return .largeOldFiles
        case .duplicates: return .duplicates
        case .applications: return .uninstaller
        }
    }

    /// The sidebar's name and icon for the tool: one definition for both places.
    var title: String { tool.windowTitle }

    var symbol: String { tool.sidebarIcon }

    /// The user's own files: shown, never cleaned without a per-file review.
    var needsReview: Bool {
        switch self {
        case .systemJunk, .devJunk: return false
        case .aiWorkspace, .largeFiles, .duplicates, .applications: return true
        }
    }

    /// Purge's line under a cache tool: what in it is safe to clean.
    static func safeLine(_ bytes: UInt64) -> String {
        bytes > 0 ? String(format: String(localized: "overview.row.safeToClean"), bytes.formattedBytes)
            : String(localized: "overview.row.nothingSafe")
    }
}

/// A path a tool found and how much space it takes. A folder counts everything under it.
/// The path is display-only: it is used to count overlaps, never to touch a file.
struct OverviewSizedItem: Equatable, Sendable {
    let path: String
    let bytes: Int64

    init(path: String, bytes: Int64) {
        self.path = OverviewSizedItem.normalized(path)
        self.bytes = max(0, bytes)
    }

    /// Trailing slashes dropped, and `/var`, `/tmp` and `/etc` spelled as the
    /// `/private` folders they link to, so one folder reached both ways is counted once.
    static func normalized(_ path: String) -> String {
        var trimmed = path
        while trimmed.count > 1, trimmed.hasSuffix("/") {
            trimmed.removeLast()
        }
        for root in ["/var", "/tmp", "/etc"] where trimmed == root || trimmed.hasPrefix(root + "/") {
            return "/private" + trimmed
        }
        return trimmed
    }
}

/// What a tool tells the Overview after a scan: each item relative to the folder
/// it was found in (no folder for paths that are already absolute, like apps).
struct OverviewReport {
    struct Item {
        let grantID: String?
        let path: String
        let bytes: UInt64
    }

    let items: [Item]
    let isPartial: Bool
    /// What in it is "Safe to clean", for the tools that tell the two apart.
    var safeBytes: UInt64? = nil
}

extension OverviewReport.Item {
    /// An item `name` in `folder`, a display path relative to the scanned folder.
    init(grantID: String, folder: String, name: String, bytes: UInt64) {
        self.init(grantID: grantID, path: folder.isEmpty ? name : folder + "/" + name, bytes: bytes)
    }
}

/// The latest finding of one tool in this session.
struct OverviewFinding: Equatable, Sendable {
    let items: [OverviewSizedItem]
    let count: Int
    /// Some locations could not be read, so the figure is a lower bound.
    let isPartial: Bool
    let folderName: String
    let completedAt: Date
    /// The saved folder the figure came from, so the Overview can scan it again.
    var grantID: String? = nil
    /// What in it is "Safe to clean", for the tools that tell the two apart.
    var safeBytes: UInt64? = nil

    var summary: OverviewSummary {
        OverviewSummary(bytes: items.reduce(0) { $0 + $1.bytes }, count: count, isPartial: isPartial, completedAt: completedAt)
    }
}

/// What a category found, kept across launches without any path or name: how many, how
/// big and when. Like Purge's last-scan figures, it is a record to read, never a selection.
struct OverviewSummary: Codable, Equatable, Sendable {
    let bytes: Int64
    let count: Int
    let isPartial: Bool
    let completedAt: Date
}

/// The summaries in the app's own preferences. Test processes keep none, so a test scan
/// never shows up in the user's app.
struct OverviewSummaryStore {
    static let key = "overview.lastSummaries.v1"
    var defaults: UserDefaults? = TestProcessIsolation.keepsInMemory(.standard, key: key) ? nil : .standard

    /// A damaged record is dropped rather than half-trusted.
    func load() -> [OverviewCategory: OverviewSummary] {
        guard let data = defaults?.data(forKey: Self.key) else { return [:] }
        guard let saved = try? JSONDecoder().decode([String: OverviewSummary].self, from: data),
              saved.values.allSatisfy({ $0.bytes >= 0 && $0.count >= 0 }) else {
            defaults?.removeObject(forKey: Self.key)
            return [:]
        }
        return Dictionary(uniqueKeysWithValues: saved.compactMap { key, value in
            OverviewCategory(rawValue: key).map { ($0, value) }
        })
    }

    func save(_ summaries: [OverviewCategory: OverviewSummary]) {
        let keyed = Dictionary(uniqueKeysWithValues: summaries.map { ($0.key.rawValue, $0.value) })
        defaults?.set(try? JSONEncoder().encode(keyed), forKey: Self.key)
    }
}

/// The whole disk split into what the tools found and everything else.
///
/// Used, free and total come straight from the volume, so they match what macOS
/// reports. Each byte is counted once, by the first category in
/// `OverviewCategory.allCases` order that finds it. Everything else is the used
/// space no tool has sorted.
struct OverviewBreakdown: Equatable, Sendable {
    let totalBytes: Int64
    let usedBytes: Int64
    let freeBytes: Int64
    let categoryBytes: [OverviewCategory: Int64]

    var sortedBytes: Int64 { categoryBytes.values.reduce(0, +) }

    var everythingElseBytes: Int64 { max(0, usedBytes - sortedBytes) }

    func bytes(for category: OverviewCategory) -> Int64 { categoryBytes[category] ?? 0 }

    /// The category holding the most once overlaps are removed: the Overview's one action.
    var largestCategory: OverviewCategory? {
        OverviewCategory.allCases.filter { bytes(for: $0) > 0 }.max { bytes(for: $0) < bytes(for: $1) }
    }

    /// Share of the whole disk, 0...1.
    func share(of bytes: Int64) -> Double {
        guard totalBytes > 0 else { return 0 }
        return min(1, max(0, Double(bytes) / Double(totalBytes)))
    }

    init(totalBytes: Int64, freeBytes: Int64, findings: [OverviewCategory: [OverviewSizedItem]]) {
        self.totalBytes = max(0, totalBytes)
        self.freeBytes = min(max(0, freeBytes), self.totalBytes)
        self.usedBytes = self.totalBytes - self.freeBytes

        var claims = ClaimedPaths()
        var result: [OverviewCategory: Int64] = [:]
        for category in OverviewCategory.allCases {
            guard let items = findings[category] else { continue }
            result[category] = items.reduce(0) { $0 + claims.claim($1) }
        }
        // Findings are capped at the used space, so the bar still describes this disk
        // even if a scan read a folder on another volume.
        var unsorted = usedBytes
        for category in OverviewCategory.allCases {
            guard let bytes = result[category] else { continue }
            let counted = min(bytes, unsorted)
            result[category] = counted
            unsorted -= counted
        }
        categoryBytes = result
    }

    /// Purge's rest of the disk: purgeable space shows from 1 GB, never more than the free space,
    /// and Free is what is left of it.
    func restOfDisk(purgeable: Int64) -> (purgeable: Int64?, free: Int64) {
        let shown = purgeable >= 1_000_000_000 ? min(purgeable, freeBytes) : 0
        return (shown > 0 ? shown : nil, freeBytes - shown)
    }
}

/// Paths already counted, kept sorted so the folders under a new path can be found
/// with a binary search instead of a scan of every earlier claim.
struct ClaimedPaths {
    private var set = Set<String>()
    private var sorted: [String] = []
    /// What each claimed path added, after its own overlaps were taken out.
    private var contribution: [String: Int64] = [:]

    /// Counts the item and returns how many bytes it adds.
    mutating func claim(_ item: OverviewSizedItem) -> Int64 {
        guard !item.path.isEmpty, !isCovered(item.path) else { return 0 }
        let alreadyCounted = bytesClaimed(under: item.path)
        let added = max(0, item.bytes - alreadyCounted)
        insert(item.path)
        contribution[item.path] = added
        return added
    }

    /// True when the path, or a folder above it, is already counted.
    private func isCovered(_ path: String) -> Bool {
        var candidate = path
        while true {
            if set.contains(candidate) { return true }
            guard let slash = candidate.lastIndex(of: "/"), slash != candidate.startIndex else {
                return candidate != "/" && set.contains("/")
            }
            candidate = String(candidate[..<slash])
        }
    }

    /// Bytes already counted for paths inside this folder.
    private func bytesClaimed(under folder: String) -> Int64 {
        let prefix = folder == "/" ? "/" : folder + "/"
        var index = lowerBound(prefix)
        var total: Int64 = 0
        while index < sorted.count, sorted[index].hasPrefix(prefix) {
            total += contribution[sorted[index]] ?? 0
            index += 1
        }
        return total
    }

    private mutating func insert(_ path: String) {
        set.insert(path)
        sorted.insert(path, at: lowerBound(path))
    }

    private func lowerBound(_ value: String) -> Int {
        var low = 0
        var high = sorted.count
        while low < high {
            let mid = (low + high) / 2
            if sorted[mid] < value {
                low = mid + 1
            } else {
                high = mid
            }
        }
        return low
    }
}

/// A single reading of the volume's real state.
struct VolumeCapacity: Equatable, Sendable {
    let totalBytes: Int64
    let availableBytes: Int64
    /// Space macOS frees by itself when it needs room (counted in `availableBytes`).
    var purgeableBytes: Int64 = 0

    var usedBytes: Int64 { max(0, totalBytes - availableBytes) }
}

/// Reads actual available bytes for the volume backing a URL. The app container sits
/// on the same volume as the user's files, so no folder grant is needed.
enum VolumeCapacityReader {
    /// `nil` when the volume could not be read, which must stay distinct from zero.
    static func read(for url: URL = FileManager.default.homeDirectoryForCurrentUser) -> VolumeCapacity? {
        guard let values = try? url.resourceValues(forKeys: [
            .volumeTotalCapacityKey,
            .volumeAvailableCapacityForImportantUsageKey,
            .volumeAvailableCapacityKey,
        ]),
            let total = values.volumeTotalCapacity,
            let available = values.volumeAvailableCapacityForImportantUsage
        else { return nil }
        // What important usage may take beyond the empty space is what macOS can purge.
        let empty = values.volumeAvailableCapacity.map(Int64.init) ?? available
        return VolumeCapacity(totalBytes: Int64(total), availableBytes: available, purgeableBytes: max(0, available - empty))
    }
}

/// The volume figures the Overview shows. Read once on creation so the first frame
/// has real numbers; later reads run off the main thread.
@MainActor
@Observable
final class DiskSummary {
    private(set) var capacity: VolumeCapacity?
    @ObservationIgnored private var readTask: Task<Void, Never>?
    @ObservationIgnored private let read: @Sendable () -> VolumeCapacity?

    init(read: @escaping @Sendable () -> VolumeCapacity? = { VolumeCapacityReader.read() }) {
        self.read = read
        capacity = read()
    }

    #if DEBUG
    /// `-uiTestOverviewFixture`: a fixed volume, never re-read.
    private var fixtureCapacity: VolumeCapacity?
    func useFixtureCapacity(_ capacity: VolumeCapacity) {
        fixtureCapacity = capacity
        self.capacity = capacity
    }
    #endif

    /// A failed read keeps the previous figures rather than showing zero.
    func refresh() {
        #if DEBUG
        if fixtureCapacity != nil { return }
        #endif
        guard readTask == nil else { return }
        let read = read
        readTask = Task {
            let reading = await Task.detached(priority: .utility) { read() }.value
            if let reading { capacity = reading }
            readTask = nil
        }
    }
}

#if DEBUG
/// `-uiTestOverviewFixture`: a 500 GB volume with 120 GB free; this session's System Junk (12 GB),
/// Dev Junk (50 MB, a sliver) and Large & Old Files (8 GB); Duplicates (4 GB) and Applications
/// (20 GB) known only from an earlier session. Nothing is read from the disk.
enum OverviewFixture {
    static let argument = "-uiTestOverviewFixture"
    /// Seconds since boot when a tool last reported and when the Overview last recomputed (the
    /// probe shows both, so a test can check the Overview follows within a second).
    nonisolated(unsafe) static var lastReportUptime: TimeInterval = 0
    nonisolated(unsafe) static var lastRecomputeUptime: TimeInterval = 0

    @MainActor
    static func apply(to appState: AppState) {
        guard ProcessInfo.processInfo.arguments.contains(argument) else { return }
        appState.disk.useFixtureCapacity(VolumeCapacity(totalBytes: 500_000_000_000, availableBytes: 120_000_000_000))
        let gb: UInt64 = 1_000_000_000
        func report(_ items: [(String, UInt64)]) -> OverviewReport {
            OverviewReport(items: items.map { .init(grantID: nil, path: $0.0, bytes: $0.1) }, isPartial: false)
        }
        appState.updateOverview(.systemJunk, with: report([("/Users/demo/Library/Caches/com.example.app", 12 * gb)]))
        appState.updateOverview(.devJunk, with: report([("/Users/demo/Projects/tool/.build", 50_000_000)]))
        appState.updateOverview(.largeFiles, with: report([("/Users/demo/Movies/Interview.mov", 6 * gb),
                                                           ("/Users/demo/Downloads/backup.zip", 2 * gb)]))
        let yesterday = Date(timeIntervalSinceNow: -86_400)
        appState.seedPreviousOverview([
            .duplicates: OverviewSummary(bytes: 4_000_000_000, count: 12, isPartial: false, completedAt: yesterday),
            .applications: OverviewSummary(bytes: 20_000_000_000, count: 7, isPartial: false, completedAt: yesterday),
        ])
    }
}
#endif
