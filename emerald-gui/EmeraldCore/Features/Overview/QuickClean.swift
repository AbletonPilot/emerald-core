import AppKit
import SwiftUI
@preconcurrency import EmeraldRustFFI

/// Overview's Quick Clean: one scan of what comes back by itself — app caches and logs (System
/// Junk) and developer caches and build products (Dev Junk) — keeping only the groups marked
/// "Safe to clean". "Check first" items and personal files are never in it, and a running app's
/// cache is left out and said as skipped. Nothing is selected until "Clean Safe Items"; the
/// cleanup runs through each tool's own Rust path (deleted at once, receipts kept).
@MainActor
final class QuickCleanModel: ObservableObject {
    enum Phase: Equatable { case idle, scanning, ready, cleaning, done }

    struct Category: Identifiable, Equatable {
        enum Kind: String { case appCaches, appLogs, developer }
        let kind: Kind
        var bytes: UInt64 = 0
        var items = 0
        var id: String { kind.rawValue }
        var title: String { String(localized: String.LocalizationValue("quickClean.category." + kind.rawValue)) }
    }

    /// A cache left out because the app it belongs to is running.
    struct Skipped: Identifiable, Equatable {
        let name: String
        var bytes: UInt64
        var id: String { name }
    }

    @Published private(set) var phase: Phase = .idle
    @Published private(set) var categories: [Category] = []
    @Published private(set) var skipped: [Skipped] = []
    @Published private(set) var failures: [String] = []
    @Published private(set) var summary: CleanSummary?
    @Published private(set) var confirmation: ScanCleanConfirmation?

    var total: UInt64 { categories.reduce(0) { $0 &+ $1.bytes } }
    var isBusy: Bool { phase == .scanning || phase == .cleaning }
    var onOverviewReport: ((OverviewCategory, OverviewReport?) -> Void)?

    private let systemJunk: any SelectedSystemJunkAccessService
    private let devJunk: any SelectedDevJunkAccessService
    private let appInfo: @MainActor (String) -> AppCacheGrouping.AppInfo?
    private let runningTool: @MainActor (String) -> String?

    private struct SystemPart {
        let grantID: String
        var ids: [String] = []
        /// Candidate → the app folder it belongs to and its size, to recheck running apps.
        var owners: [String: (name: String, owner: String, bytes: UInt64)] = [:]
    }

    private struct DevPart {
        let grantID: String
        let reviewID: String
        var ids: [String] = []
        var items: [String: FfiSelectedDevJunkItem] = [:]
    }

    private var systemPart: SystemPart?
    private var devParts: [DevPart] = []
    private var token: CancellationToken?
    private var lastScan: (libraryGrantID: String, devScopes: [DevJunkScope])?

    init(
        systemJunk: any SelectedSystemJunkAccessService = LiveSelectedSystemJunkAccessService(),
        devJunk: any SelectedDevJunkAccessService = LiveSelectedDevJunkAccessService(),
        appInfo: @escaping @MainActor (String) -> AppCacheGrouping.AppInfo? = AppCacheGrouping.liveAppInfo,
        runningTool: @escaping @MainActor (String) -> String? = QuickCleanModel.runningDeveloperTool
    ) {
        self.systemJunk = systemJunk
        self.devJunk = devJunk
        self.appInfo = appInfo
        self.runningTool = runningTool
    }

    /// The live engine, or under DEBUG the same in-memory fixtures System Junk and Dev Junk use,
    /// so a fixture run never reaches a real folder.
    static func makeDefault() -> QuickCleanModel {
        #if DEBUG
        if let junk = SystemJunkViewModel.makeUITestFixture(
            arguments: ProcessInfo.processInfo.arguments,
            fixtureEnabled: UserDefaults.standard.bool(forKey: "uiTestSystemJunkFixture")
        ) {
            // Xcode "runs" so the skipped row shows too.
            return QuickCleanModel(systemJunk: junk, devJunk: DevJunkUITestFixtureService(),
                                   appInfo: { _ in nil }, runningTool: { $0 == "xcode-derived-data" ? "Xcode" : nil })
        }
        #endif
        return QuickCleanModel()
    }

    func scan(libraryGrantID: String, devScopes: [DevJunkScope]) async {
        guard !isBusy else { return }
        lastScan = (libraryGrantID, devScopes)
        reset()
        phase = .scanning
        let cancel = CancellationToken()
        token = cancel
        let (_, tracker) = ProgressTracker.makeStream()
        defer { tracker.finish() }
        var caches = Category(kind: .appCaches), logs = Category(kind: .appLogs), developer = Category(kind: .developer)
        // The Overview's System Junk and Developer Junk rows get all this scan found, as from the tools.
        var junkReport: OverviewReport?
        var devReviews: [(grantID: String, review: FfiSelectedDevJunkReview)] = []
        var devFailed = false
        do {
            let review = try await systemJunk.scan(grantID: libraryGrantID, callback: tracker, cancelToken: cancel)
            if review.cleanupAvailable, review.coverage.terminal != .cancelled {
                junkReport = SystemJunkViewModel.overviewReport(
                    review, grantID: libraryGrantID, checkFirst: SystemJunkViewModel.checkFirstIDs(in: review) { appInfo($0) })
                var part = SystemPart(grantID: libraryGrantID)
                // Safety with no app running: a running app is listed only if it would have been cleaned.
                let idle = Dictionary(AppCacheGrouping.groups(items: review.items) { _ in nil }
                    .map { ($0.id, $0.safety) }, uniquingKeysWith: { first, _ in first })
                for group in AppCacheGrouping.groups(items: review.items, appInfo: appInfo) {
                    if group.isRunning {
                        if idle[group.id] == .safe { skip(group.displayName, bytes: group.totalSize) }
                        continue
                    }
                    guard group.safety == .safe else { continue }
                    for item in group.items {
                        part.ids.append(item.candidateId)
                        part.owners[item.candidateId] = (group.displayName, group.owner, item.size)
                    }
                    if group.category == .userCache {
                        caches.bytes &+= group.totalSize
                        caches.items += group.items.count
                    } else {
                        logs.bytes &+= group.totalSize
                        logs.items += group.items.count
                    }
                }
                systemPart = part.ids.isEmpty ? nil : part
            }
        } catch {
            failures.append(String(localized: "systemJunk.title") + ": " + error.emeraldUserMessage)
        }
        for scope in devScopes where !cancel.isCancelled() {
            do {
                let review = try await devJunk.scan(grantID: scope.grantID, externalCategory: scope.externalCategory,
                                                    callback: tracker, cancelToken: cancel)
                guard review.cleanupAvailable, review.coverage.terminal != .cancelled else { continue }
                devReviews.append((scope.grantID, review))
                var part = DevPart(grantID: scope.grantID, reviewID: review.reviewId)
                for item in review.items where DevJunkCategory.safety(item.categoryId) == .safe {
                    if let app = runningTool(item.categoryId) {
                        skip(app, bytes: item.size)
                        continue
                    }
                    part.ids.append(item.candidateId)
                    part.items[item.candidateId] = item
                    developer.bytes &+= item.size
                    developer.items += 1
                }
                if !part.ids.isEmpty { devParts.append(part) }
            } catch {
                // A cache folder read through the home grant that is not there: nothing to scan.
                if scope.optional, error as? FileAccessError == .volumeUnavailable { continue }
                failures.append(DevJunkCategory.label(scope.externalCategory) + ": " + error.emeraldUserMessage)
                devFailed = true
            }
        }
        guard token === cancel else { return }
        token = nil
        if cancel.isCancelled() {
            reset()
            phase = .idle
            return
        }
        if let junkReport { onOverviewReport?(.systemJunk, junkReport) }
        if let devReport = DevJunkViewModel.overviewReport(devReviews, failed: devFailed) {
            onOverviewReport?(.devJunk, devReport)
        }
        categories = [caches, logs, developer].filter { $0.items > 0 }
        phase = .ready
    }

    func rescan() async {
        guard let lastScan else { return }
        await scan(libraryGrantID: lastScan.libraryGrantID, devScopes: lastScan.devScopes)
    }

    func stop() { token?.cancel() }

    /// Back to the Overview as it was before Quick Clean.
    func returnToStart() {
        guard !isBusy else { return }
        reset()
        phase = .idle
    }

    /// The one confirmation: each category with its size; everything in it is deleted at once.
    func requestClean() {
        guard phase == .ready, total > 0 else { return }
        confirmation = ScanCleanConfirmation(id: UUID(), items: categories.map {
            .init(id: $0.id, name: $0.title,
                  location: Self.itemsText($0.items),
                  bytes: $0.bytes, trash: false)
        }, logicalBytes: total, selectedCount: categories.reduce(0) { $0 + $1.items })
    }

    /// Clean Safe Items' second step. A sheet never opens over another tool: if the person moved
    /// on during the scan, the result waits on the Overview with its own button.
    func requestClean(whenShown shown: Bool) {
        guard shown else { return }
        requestClean()
    }

    func cancelConfirmation(id: UUID) {
        if confirmation?.id == id { confirmation = nil }
    }

    func execute(confirmationID: UUID) async {
        guard phase == .ready, let confirmation, confirmation.id == confirmationID else { return }
        self.confirmation = nil
        phase = .cleaning
        // What the scan found is no longer there, as after each tool's own cleanup.
        if systemPart != nil { onOverviewReport?(.systemJunk, nil) }
        if !devParts.isEmpty { onOverviewReport?(.devJunk, nil) }
        let cancel = CancellationToken()
        token = cancel
        let (_, tracker) = ProgressTracker.makeStream()
        defer { tracker.finish() }
        var receipts: [FfiSystemJunkCleanupResult] = []
        var errors: [String] = []
        var unknownReceipt = false
        var planned: UInt64 = 0
        // An app started since the scan: its cache is left out as well.
        if var part = systemPart {
            let started = part.ids.filter { id in
                part.owners[id].map { AppCacheGrouping.isRunning(owner: $0.owner, appInfo) } ?? false
            }
            for id in started {
                if let owner = part.owners[id] { skip(owner.name, bytes: owner.bytes) }
            }
            part.ids.removeAll { started.contains($0) }
            planned += UInt64(part.ids.count)
            if !part.ids.isEmpty {
                do {
                    receipts.append(try await systemJunk.cleanupWithProgress(
                        grantID: part.grantID, candidateIDs: part.ids, trashCandidateIDs: [],
                        callback: tracker, cancelToken: cancel))
                } catch {
                    errors.append(error.emeraldUserMessage)
                    unknownReceipt = true
                }
            }
        }
        for part in devParts {
            let ids = part.ids.filter { id in
                guard let item = part.items[id], let app = runningTool(item.categoryId) else { return true }
                skip(app, bytes: item.size)
                return false
            }
            planned += UInt64(ids.count)
            // A stop, a recovery or an unknown outcome ends the cleanup before the next folder.
            guard !ids.isEmpty, !unknownReceipt, !cancel.isCancelled(),
                  !receipts.contains(where: { $0.terminal == .recoveryRequired || $0.terminal == .cancelled }) else { continue }
            do {
                receipts.append(try await devJunk.cleanup(
                    grantID: part.grantID, reviewID: part.reviewID, candidateIDs: ids, trashCandidateIDs: [],
                    callback: tracker, cancelToken: cancel))
            } catch {
                errors.append(error.emeraldUserMessage)
                unknownReceipt = true
            }
        }
        if token === cancel { token = nil }
        summary = Self.summary(receipts: receipts, errors: errors, unknownReceipt: unknownReceipt, planned: planned)
        systemPart = nil
        devParts = []
        phase = .done
    }

    /// One receipt for the whole run; counts that a missing receipt makes unknown stay unknown.
    static func summary(receipts: [FfiSystemJunkCleanupResult], errors: [String], unknownReceipt: Bool,
                        planned: UInt64) -> CleanSummary {
        let deleted = receipts.reduce(UInt64(0)) { $0 + $1.summary.filesDeleted }
        let attempted = receipts.reduce(UInt64(0)) { $0 + $1.summary.plannedFiles }
        let recovery = receipts.contains { $0.terminal == .recoveryRequired }
        let cancelled = receipts.contains { $0.terminal == .cancelled }
        let partial = unknownReceipt || !errors.isEmpty || attempted < planned
            || receipts.contains { $0.terminal != .completed || !$0.summary.errors.isEmpty }
        let terminal: FfiSystemJunkCleanupTerminal = recovery ? .recoveryRequired
            : (cancelled ? .cancelled : (partial ? .partial : .completed))
        let countsKnown = !recovery && !unknownReceipt
            && !receipts.contains { $0.failedFiles == nil || $0.notAttemptedFiles == nil }
        return CleanSummary(
            filesDeleted: deleted,
            bytesFreed: receipts.reduce(0) { $0 + $1.summary.bytesFreed },
            durationSecs: receipts.reduce(0) { $0 + $1.summary.durationSecs },
            errors: receipts.flatMap(\.summary.errors) + errors,
            plannedFiles: planned,
            logicalBytesRemoved: receipts.reduce(0) { $0 + $1.summary.logicalBytesRemoved },
            bytesReadyToReclaim: receipts.reduce(0) { $0 + $1.summary.bytesReadyToReclaim },
            mode: .permanentDelete,
            controlledOutcome: .init(
                terminal: terminal,
                failedFiles: countsKnown ? receipts.reduce(0) { $0 + ($1.failedFiles ?? 0) } : nil,
                notAttemptedFiles: countsKnown
                    ? (planned - min(planned, attempted)) + receipts.reduce(0) { $0 + ($1.notAttemptedFiles ?? 0) }
                    : nil,
                failureReason: receipts.compactMap(\.failureReason).first))
    }

    /// "3 items", and "1 item" where a language has a singular.
    nonisolated static func itemsText(_ count: Int) -> String {
        count == 1 ? String(localized: "quickClean.items.one")
            : String(format: String(localized: "quickClean.items"), count)
    }

    /// The app a developer cache belongs to, when it is running; command-line tools have no app.
    static func runningDeveloperTool(_ category: String) -> String? {
        let bundleIDs: [String] = switch category {
        case "xcode-derived-data", "xcode-device-support", "xcode-caches", "xcode-documentation-cache",
             "xcode-test-devices": ["com.apple.dt.Xcode"]
        case "core-simulator-cache": ["com.apple.iphonesimulator"]
        case "vscode-cache": ["com.microsoft.VSCode"]
        case "cursor-cache": ["com.todesktop.230313mzl4w4u92"]
        case "zed-cache": ["dev.zed.Zed"]
        default: []
        }
        for bundleID in bundleIDs {
            if let app = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID).first {
                return app.localizedName ?? bundleID
            }
        }
        guard category == "jetbrains-cache" else { return nil }
        return NSWorkspace.shared.runningApplications
            .first { $0.bundleIdentifier?.hasPrefix("com.jetbrains.") == true }?.localizedName
    }

    private func skip(_ name: String, bytes: UInt64) {
        guard bytes > 0 else { return }  // nothing to clean is not news
        if let index = skipped.firstIndex(where: { $0.name == name }) {
            skipped[index].bytes &+= bytes
        } else {
            skipped.append(Skipped(name: name, bytes: bytes))
        }
    }

    private func reset() {
        categories = []
        skipped = []
        failures = []
        summary = nil
        confirmation = nil
        systemPart = nil
        devParts = []
    }
}

/// Quick Clean in the Overview: the scan, its result by category and what was left out, or the
/// cleanup's receipt. The one primary action is the Overview's result bar.
struct QuickCleanSection: View {
    @ObservedObject var model: QuickCleanModel

    var body: some View {
        switch model.phase {
        case .idle:
            EmptyView()
        case .cleaning:
            CleaningProgressView(plannedBytes: model.total, fraction: nil, identifier: "quickClean.cleaningState")
        case .scanning:
            StateCard(
                title: String(localized: "quickClean.scanning"),
                secondary: StateCardAction(title: String(localized: "scanFlow.cleaning.stop"),
                                           identifier: "quickClean.stop", isCancel: true) { model.stop() }
            ) {
                ScanHero(color: Theme.emerald, size: 120) {
                    ProgressRing(progress: nil, lineWidth: 8, size: 64, color: Theme.accent)
                }
            }
            .accessibilityIdentifier("quickClean.scanningState")
        case .ready:
            result
        case .done:
            if let summary = model.summary {
                VStack(alignment: .leading, spacing: Theme.Spacing.md) {
                    CleanupResultView(summary: summary, title: summary.completionTitle)
                    skippedList  // also an app that started after the scan
                }
                .overviewCard()
            }
        }
    }

    private var result: some View {
        VStack(alignment: .leading, spacing: Theme.Spacing.md) {
            ResultSummary(
                tone: model.total > 0 ? .neutral : .calm,
                conclusion: model.total > 0
                    ? String(format: String(localized: "quickClean.result.found"), model.total.formattedBytes)
                    : String(localized: "quickClean.result.none"),
                note: String(localized: "quickClean.excluded")
                    + (model.failures.isEmpty ? "" : "\n" + String(localized: "result.note.someUnchecked")),
                nextStep: model.total > 0 ? nil : String(localized: "result.nothingToDo"),
                identifier: "quickClean.result",
                hasDetails: !model.failures.isEmpty
            ) {
                ForEach(model.failures, id: \.self) { ResultDetailLine(text: $0) }
            }
            if !model.categories.isEmpty {
                VStack(spacing: 0) {
                    ForEach(model.categories) { category in
                        row(category.title,
                            detail: QuickCleanModel.itemsText(category.items),
                            bytes: category.bytes, identifier: "quickClean.category.\(category.id)")
                        Divider()
                    }
                    row(String(localized: "quickClean.total"), detail: nil, bytes: model.total,
                        identifier: "quickClean.total", isTotal: true)
                }
                .background(RoundedRectangle(cornerRadius: Theme.Radius.md).fill(Theme.surfaceSecondary))
            }
            skippedList
        }
        .overviewCard()
    }

    @ViewBuilder private var skippedList: some View {
        if !model.skipped.isEmpty {
            VStack(alignment: .leading, spacing: Theme.Spacing.xs) {
                Text(String(localized: "quickClean.skipped"))
                    .font(Theme.Font.body.weight(.semibold))
                ForEach(model.skipped) { item in
                    ResultDetailLine(text: item.name, value: item.bytes.formattedBytes)
                }
            }
            // Inside the card's rounded edge, aligned with the category rows.
            .padding([.horizontal, .bottom], Theme.Spacing.md)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("quickClean.skipped")
        }
    }

    private func row(_ title: String, detail: String?, bytes: UInt64, identifier: String,
                     isTotal: Bool = false) -> some View {
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(isTotal ? Theme.Font.cardTitle : Theme.Font.body)
                if let detail {
                    Text(detail).font(Theme.Font.caption).foregroundStyle(Theme.textSecondary)
                }
            }
            Spacer(minLength: Theme.Spacing.md)
            Text(bytes.formattedBytes)
                .font(isTotal ? Theme.Font.cardTitle : Theme.Font.body)
                .monospacedDigit()
        }
        .padding(.horizontal, Theme.Spacing.md)
        .padding(.vertical, Theme.Spacing.sm)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(identifier)
    }
}
