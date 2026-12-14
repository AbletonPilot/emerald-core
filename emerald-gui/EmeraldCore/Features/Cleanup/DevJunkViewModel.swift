import Foundation
@preconcurrency import EmeraldRustFFI

struct DevJunkScope: Hashable, Sendable {
    let grantID: String
    let externalCategory: String?
    var accessRevision: UInt64 = 0
    /// A cache folder read through the home grant: when it does not exist (the tool is not
    /// installed), there is simply nothing to scan.
    var optional = false
}

struct DevJunkReviewedRoot: Identifiable {
    let id = UUID()
    let scope: DevJunkScope
    let review: FfiSelectedDevJunkReview
}

struct DevJunkRow: Identifiable {
    /// A local identity keeps even equal opaque candidate strings in separate reviews separate.
    let id: String
    let rootID: UUID
    let item: FfiSelectedDevJunkItem
    let selectable: Bool
}

@MainActor
final class DevJunkViewModel: ObservableObject {
    enum FlowState: Equatable { case idle, scanning, loaded, cleaning, completed }
    @Published private(set) var flowState: FlowState = .idle
    @Published private(set) var roots: [DevJunkReviewedRoot] = [] {
        didSet {
            onOverviewReport?(Self.overviewReport(roots.map { ($0.scope.grantID, $0.review) }, failed: !scanFailures.isEmpty))
        }
    }
    var onOverviewReport: ((OverviewReport?) -> Void)?

    /// The Overview's Developer Junk row: everything the reviews found, and what is safe to clean;
    /// nil when nothing was reviewed. Quick Clean reports its scan through this too.
    static func overviewReport(_ reviews: [(grantID: String, review: FfiSelectedDevJunkReview)],
                               failed: Bool) -> OverviewReport? {
        reviews.isEmpty ? nil : OverviewReport(
            items: reviews.flatMap { part in
                part.review.items.map {
                    .init(grantID: part.grantID, folder: $0.locationLabel, name: $0.displayName, bytes: $0.size)
                }
            },
            isPartial: failed || reviews.contains { $0.review.coverage.terminal != .completed },
            safeBytes: reviews.flatMap { $0.review.items }
                .filter { DevJunkCategory.safety($0.categoryId) == .safe }.reduce(0) { $0 &+ $1.size }
        )
    }
    @Published private(set) var selectedIDs: Set<String> = []
    @Published private(set) var confirmation: ScanCleanConfirmation?
    @Published private(set) var summary: CleanSummary?
    @Published private(set) var scanFailures: [String] = []
    @Published private(set) var progress: Double = 0
    private let service: any SelectedDevJunkAccessService
    private var scopes: [DevJunkScope] = []
    private var generation = UUID()
    private var token: CancellationToken?

    init(service: any SelectedDevJunkAccessService = LiveSelectedDevJunkAccessService()) { self.service = service }

    static func makeDefault() -> DevJunkViewModel {
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains(CleanupUITestFixture.launchArgument) {
            return DevJunkViewModel(service: DevJunkUITestFixtureService())
        }
        if ProcessInfo.processInfo.arguments.contains(DevJunkRealIntegrationEnvironment.launchArgument) {
            return DevJunkViewModel(service: LiveSelectedDevJunkAccessService(store: DevJunkRealIntegrationEnvironment.makeBookmarkStore()))
        }
        #endif
        return DevJunkViewModel()
    }

    var rows: [DevJunkRow] {
        roots.flatMap { root in
            root.review.items.enumerated().map { index, item in
                DevJunkRow(id: root.id.uuidString + ":" + String(index), rootID: root.id, item: item,
                    selectable: root.review.cleanupAvailable && root.review.coverage.terminal != .cancelled)
            }
        }
    }
    var hasSelection: Bool { !selectedIDs.isEmpty }
    var selectedBytesTotal: UInt64 { rows.filter { selectedIDs.contains($0.id) }.reduce(0) { $0 &+ $1.item.size } }
    var isBusy: Bool { flowState == .scanning || flowState == .cleaning }

    func toggleSelection(id: String) {
        guard flowState == .loaded, rows.contains(where: { $0.id == id && $0.selectable }) else { return }
        confirmation = nil
        if !selectedIDs.insert(id).inserted { selectedIDs.remove(id) }
    }
    /// Selects or clears reviewable items only; unknown or unreviewable ids are ignored.
    func setSelection(ids: [String], selected: Bool) {
        guard flowState == .loaded else { return }
        confirmation = nil
        let allowed = Set(rows.filter(\.selectable).map(\.id)).intersection(ids)
        if selected { selectedIDs.formUnion(allowed) } else { selectedIDs.subtract(allowed) }
    }

    func selectAll() {
        guard flowState == .loaded else { return }
        confirmation = nil
        selectedIDs = Set(rows.filter(\.selectable).map(\.id))
    }
    func clearSelection() { confirmation = nil; selectedIDs = [] }
    func cancelConfirmation() { confirmation = nil }
    func cancelConfirmation(id: UUID) {
        guard confirmation?.id == id else { return }
        confirmation = nil
    }

    func updateScopes(_ current: [DevJunkScope]) {
        guard current != scopes else { return }
        token?.cancel()
        confirmation = nil
        selectedIDs = []
        scopes = current
        // A cleanup already owns its frozen batch; Stop prevents later roots.
        guard flowState != .cleaning else { return }
        generation = UUID()
        roots = []
        flowState = .idle
    }

    func stop() { token?.cancel() }

    /// "New Scan": back to the start screen; the folders stay chosen.
    func returnToSetup() {
        guard flowState != .cleaning else { return }
        token?.cancel()
        confirmation = nil
        selectedIDs = []
        generation = UUID()
        roots = []
        flowState = .idle
    }

    func startScan(scopes current: [DevJunkScope]) async {
        guard !isBusy else { return }
        scopes = current
        generation = UUID()
        let run = generation
        roots = []; selectedIDs = []; confirmation = nil; summary = nil; scanFailures = []
        guard !current.isEmpty else {
            flowState = .idle
            scanFailures = [String(localized: "devjunk.scope.unscanned")]
            return
        }
        flowState = .scanning
        progress = 0
        let cancellation = CancellationToken()
        token = cancellation
        let (stream, tracker) = ProgressTracker.makeStream()
        let progressTask = Task { [weak self] in
            for await value in stream {
                guard self?.generation == run else { return }
                self?.progress = value.percentage
            }
        }
        defer { tracker.finish(); progressTask.cancel(); if generation == run { token = nil } }
        for scope in current {
            guard generation == run else { return }
            if cancellation.isCancelled() { break }
            do {
                let review = try await service.scan(grantID: scope.grantID, externalCategory: scope.externalCategory,
                    callback: tracker, cancelToken: cancellation)
                guard generation == run else { return }
                let ids = review.items.map(\.candidateId)
                guard !review.reviewId.isEmpty, ids.allSatisfy({ !$0.isEmpty }), Set(ids).count == ids.count else {
                    throw FileAccessError.unavailable
                }
                roots.append(DevJunkReviewedRoot(scope: scope, review: review))
            } catch {
                guard generation == run else { return }
                if scope.optional, error as? FileAccessError == .volumeUnavailable { continue }
                scanFailures.append(DevJunkCategory.label(scope.externalCategory) + ": " + error.emeraldUserMessage)
            }
        }
        guard generation == run else { return }
        if cancellation.isCancelled() {
            // Retain visible coverage, but never grant cleanup from a stopped multi-root scan.
            roots = roots.map { root in
                var review = root.review
                review.cleanupAvailable = false
                return DevJunkReviewedRoot(scope: root.scope, review: review)
            }
            scanFailures.append(String(localized: "storage.coverage.cancelled"))
        }
        flowState = .loaded
    }

    func requestClean(locations: [String: String] = [:]) {
        guard flowState == .loaded, !selectedIDs.isEmpty else { return }
        let chosen = rows.filter { selectedIDs.contains($0.id) && $0.selectable }
        guard chosen.count == selectedIDs.count else { return }
        var total: UInt64 = 0
        for row in chosen {
            let sum = total.addingReportingOverflow(row.item.size)
            guard !sum.overflow else { return }
            total = sum.partialValue
        }
        // Caches come back: deleted at once; a "Check first" category goes to the Trash.
        confirmation = ScanCleanConfirmation(id: UUID(), items: chosen.map {
            .init(id: $0.id, name: DevJunkCategory.label($0.item.categoryId),
                location: locations[$0.id] ?? $0.item.locationLabel, bytes: $0.item.size,
                trash: DevJunkCategory.safety($0.item.categoryId) == .checkFirst)
        }, logicalBytes: total)
    }

    func executeCleanup(scopes current: [DevJunkScope], confirmationID: UUID) async {
        guard confirmation?.id == confirmationID else { return }
        guard flowState == .loaded, let confirmation, current == scopes,
              Set(confirmation.items.map(\.id)) == selectedIDs else {
            self.confirmation = nil
            if current != scopes { updateScopes(current) }
            return
        }
        let selectedRows = rows.filter { selectedIDs.contains($0.id) && $0.selectable }
        guard selectedRows.count == confirmation.items.count else { self.confirmation = nil; return }
        // How each item goes was frozen in the confirmation.
        let trashRows = Set(confirmation.items.filter(\.trash).map(\.id))
        let batches = roots.compactMap { root -> (DevJunkReviewedRoot, [String], [String])? in
            let rows = selectedRows.filter { $0.rootID == root.id }
            let delete = rows.filter { !trashRows.contains($0.id) }.map(\.item.candidateId)
            let trash = rows.filter { trashRows.contains($0.id) }.map(\.item.candidateId)
            return delete.isEmpty && trash.isEmpty ? nil : (root, delete, trash)
        }
        self.confirmation = nil
        roots = []; selectedIDs = []
        flowState = .cleaning
        let cancellation = CancellationToken()
        token = cancellation
        let (_, tracker) = ProgressTracker.makeStream()
        defer { tracker.finish(); token = nil }
        var receipts: [FfiSystemJunkCleanupResult] = []
        var unattempted: UInt64 = 0
        var hasUnknownReceipt = false
        var errors: [String] = []
        for (index, batch) in batches.enumerated() {
            if cancellation.isCancelled() {
                unattempted += UInt64(batches[index...].reduce(0) { $0 + $1.1.count + $1.2.count })
                break
            }
            do {
                let receipt = try await service.cleanup(grantID: batch.0.scope.grantID,
                    reviewID: batch.0.review.reviewId, candidateIDs: batch.1, trashCandidateIDs: batch.2,
                    callback: tracker, cancelToken: cancellation)
                receipts.append(receipt)
                if receipt.terminal == .recoveryRequired || receipt.terminal == .cancelled {
                    unattempted += UInt64(batches.dropFirst(index + 1).reduce(0) { $0 + $1.1.count + $1.2.count })
                    break
                }
            } catch {
                // The invoked root may already have moved files. Without its receipt,
                // aggregate failure/unattempted counts are unknown, even if later roots never ran.
                errors.append(error.emeraldUserMessage)
                hasUnknownReceipt = true
                break
            }
        }
        let recovery = receipts.contains { $0.terminal == .recoveryRequired }
        let cancelled = receipts.contains { $0.terminal == .cancelled } || (cancellation.isCancelled() && unattempted > 0)
        let partial = hasUnknownReceipt || unattempted > 0 || !errors.isEmpty || receipts.contains { $0.terminal != .completed || !$0.summary.errors.isEmpty }
        let terminal: FfiSystemJunkCleanupTerminal = recovery ? .recoveryRequired : (cancelled ? .cancelled : (partial ? .partial : .completed))
        summary = CleanSummary(filesDeleted: receipts.reduce(0) { $0 + $1.summary.filesDeleted },
            bytesFreed: 0, durationSecs: receipts.reduce(0) { $0 + $1.summary.durationSecs },
            errors: receipts.flatMap(\.summary.errors) + errors, plannedFiles: UInt64(selectedRows.count),
            logicalBytesRemoved: receipts.reduce(0) { $0 + $1.summary.logicalBytesRemoved },
            bytesReadyToReclaim: receipts.reduce(0) { $0 + $1.summary.bytesReadyToReclaim },
            mode: trashRows.count == selectedRows.count ? .trash : .permanentDelete,
            controlledOutcome: .init(terminal: terminal,
                failedFiles: recovery || hasUnknownReceipt || receipts.contains(where: { $0.failedFiles == nil }) ? nil : receipts.reduce(0) { $0 + ($1.failedFiles ?? 0) },
                notAttemptedFiles: recovery || hasUnknownReceipt || receipts.contains(where: { $0.notAttemptedFiles == nil }) ? nil : unattempted + receipts.reduce(0) { $0 + ($1.notAttemptedFiles ?? 0) },
                failureReason: receipts.compactMap(\.failureReason).first))
        flowState = .completed
    }
}

enum DevJunkCategory {
    static let external = ["npm-cache", "yarn-cache", "pnpm-store", "bun-cache", "cargo-registry", "go-mod-cache", "gradle-cache"]
    /// Picker guidance only. The selected bookmark and Rust allowlist grant authority.
    static let externalPaths = ["npm-cache": "~/.npm/_cacache", "yarn-cache": "~/.cache/yarn",
        "pnpm-store": "~/.pnpm-store", "bun-cache": "~/.bun/install/cache",
        "cargo-registry": "~/.cargo/registry/cache", "go-mod-cache": "~/go/pkg/mod/cache/download",
        "gradle-cache": "~/.gradle/caches"]
    static func label(_ id: String?) -> String {
        guard let id else { return "Library" }
        return String(localized: String.LocalizationValue("devjunk.category." + id))
    }

    /// What the cache holds and what removing it costs (Purge's explanations, MIT, commit 7ef6695).
    static func info(_ id: String) -> String {
        String(localized: String.LocalizationValue("devjunk.info." + id))
    }

    /// Purge's level for each tool, stricter where removal could break running work.
    static func safety(_ id: String) -> ProjectArtifactSafety {
        checkFirst.contains(id) || !known.contains(id) ? .checkFirst : .safe
    }

    private static let checkFirst: Set<String> = ["xcode-device-support", "gradle-cache", "xcode-test-devices",
                                                   "playwright-browsers"]
    private static let known: Set<String> = [
        "xcode-derived-data", "xcode-device-support", "core-simulator-cache", "cocoapods", "swift-pm", "npm-cache",
        "yarn-cache", "pnpm-store", "bun-cache", "cargo-registry", "go-build-cache", "go-mod-cache", "gradle-cache",
        "jetbrains-cache", "xcode-caches", "xcode-documentation-cache", "xcode-test-devices", "homebrew-cache",
        "deno-cache", "vscode-cache", "cursor-cache", "zed-cache", "playwright-browsers",
    ]
}

#if DEBUG
/// Screenshot fixtures for the Cleanup tools (`-uiTestCleanupFixtures`, with the System Junk
/// fixture's folder picker): synthetic reviews whose cleanup returns a typed result and never
/// reaches Rust or the Trash.
enum CleanupUITestFixture {
    static let launchArgument = "-uiTestCleanupFixtures"

    static let coverage = FfiStorageCoverage(terminal: .completed, issueReasons: [], reviewedEntries: 3,
                                             unavailableEntries: 0, skippedEntries: 0)

    /// `trash` items go to the Trash; the rest are deleted at once (same counting as the engine's
    /// receipt: removed bytes include both, ready-to-reclaim only the Trash part).
    static func result(_ candidateIDs: [String], trash: [String] = [], sizes: [String: UInt64],
                       mode: FfiDeletionMode? = nil) -> FfiSystemJunkCleanupResult {
        let all = candidateIDs + trash
        let bytes = all.reduce(UInt64(0)) { $0 + (sizes[$1] ?? 0) }
        let trashBytes = trash.reduce(UInt64(0)) { $0 + (sizes[$1] ?? 0) }
        let summary = FfiCleanupResult(filesDeleted: UInt64(all.count), plannedFiles: UInt64(all.count),
                                       isDryRun: false, bytesFreed: bytes, logicalBytesRemoved: bytes,
                                       availableCapacityDelta: 0, availableCapacityMeasured: false,
                                       bytesReadyToReclaim: trashBytes,
                                       mode: mode ?? (candidateIDs.isEmpty ? .trash : .permanentDelete),
                                       errors: [], durationSecs: 0.01)
        return FfiSystemJunkCleanupResult(summary: summary, terminal: .completed, failedFiles: 0,
                                          notAttemptedFiles: 0, failureReason: nil)
    }

    struct Rejected: Error {}
}

struct DevJunkUITestFixtureService: SelectedDevJunkAccessService {
    private static let items = [
        FfiSelectedDevJunkItem(candidateId: "fixture-dev-derived", displayName: "DerivedData",
                               locationLabel: "Library/Developer/Xcode", size: 3_221_225_472, categoryId: "xcode-derived-data"),
        FfiSelectedDevJunkItem(candidateId: "fixture-dev-cargo", displayName: "registry",
                               locationLabel: ".cargo", size: 1_288_490_188, categoryId: "cargo-registry"),
        FfiSelectedDevJunkItem(candidateId: "fixture-dev-npm", displayName: "_cacache",
                               locationLabel: ".npm", size: 734_003_200, categoryId: "npm-cache"),
    ]

    func scan(grantID: String, externalCategory: String?, callback: FfiProgressCallback,
              cancelToken: CancellationToken) async throws -> FfiSelectedDevJunkReview {
        try Task.checkCancellation()  // as the live service's scoped access does
        return FfiSelectedDevJunkReview(reviewId: "fixture-dev-review", items: externalCategory == nil ? Self.items : [],
                                 totalSize: Self.items.reduce(0) { $0 + $1.size },
                                 coverage: CleanupUITestFixture.coverage, cleanupAvailable: true)
    }

    func cleanup(grantID: String, reviewID: String, candidateIDs: [String], trashCandidateIDs: [String],
                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        let sizes = Dictionary(uniqueKeysWithValues: Self.items.map { ($0.candidateId, $0.size) })
        let all = candidateIDs + trashCandidateIDs
        guard reviewID == "fixture-dev-review", !all.isEmpty,
              Set(all).isSubset(of: Set(sizes.keys)) else { throw CleanupUITestFixture.Rejected() }
        return CleanupUITestFixture.result(candidateIDs, trash: trashCandidateIDs, sizes: sizes)
    }
}
#endif
