import Foundation
@preconcurrency import EmeraldRustFFI

struct MailScope: Hashable, Sendable {
    let grantID: String
    let kind: FfiMailScanScope
    /// Display and overlap metadata resolved freshly from a bookmark. It is
    /// never sent to Rust and never authorizes a scan or mutation.
    let canonicalRootPath: String
    var accessRevision: UInt64 = 0
}

struct MailReviewCriteria: Equatable, Sendable {
    let minSizeMib: UInt64
}

struct MailReviewedRoot: Identifiable {
    let id = UUID()
    let scope: MailScope
    let review: FfiSelectedMailReview
}

struct MailRow: Identifiable {
    /// Local UI identity keeps equal opaque candidate strings in separate
    /// root reviews distinct.
    let id: String
    let rootID: UUID
    let scope: MailScope
    let item: FfiSelectedMailItem
    let displayLocation: String
    let selectable: Bool
}

@MainActor
final class MailAttachmentsViewModel: ObservableObject {
    enum FlowState: Equatable { case idle, scanning, loaded, cleaning, completed }

    static let thresholdOptions: [UInt64] = [1, 10, 25, 100]

    @Published private(set) var flowState: FlowState = .idle
    @Published private(set) var roots: [MailReviewedRoot] = []
    @Published private(set) var scopes: [MailScope] = []
    @Published private(set) var selectedIDs: Set<String> = []
    @Published private(set) var confirmation: ScanCleanConfirmation?
    @Published private(set) var summary: CleanSummary?
    @Published private(set) var scanFailures: [String] = []
    @Published private(set) var progress: Double = 0
    @Published private(set) var minSizeMib: UInt64 = 1
    @Published private(set) var reviewCriteria: MailReviewCriteria?

    private let service: any SelectedMailAccessService
    private let localizationBundle: Bundle
    private var generation = UUID()
    private var token: CancellationToken?

    init(service: any SelectedMailAccessService = LiveSelectedMailAccessService(),
         localizationBundle: Bundle = .main) {
        self.service = service
        self.localizationBundle = localizationBundle
    }

    static func makeDefault() -> MailAttachmentsViewModel {
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains(CleanupUITestFixture.launchArgument) {
            return MailAttachmentsViewModel(service: MailUITestFixtureService())
        }
        if ProcessInfo.processInfo.arguments.contains(MailRealIntegrationEnvironment.launchArgument) {
            return MailAttachmentsViewModel(
                service: LiveSelectedMailAccessService(store: MailRealIntegrationEnvironment.makeBookmarkStore())
            )
        }
        #endif
        return MailAttachmentsViewModel()
    }

    var rows: [MailRow] {
        let preferredSources = preferredSourceReviews
        return roots.flatMap { root in
            root.review.items.enumerated().compactMap { index, item in
                guard let source = root.review.locations.first(where: { $0.sourceId == item.sourceId }) else {
                    return nil
                }
                let sourceKey = Self.sourceKey(scope: root.scope, relativePath: source.relativePath)
                guard preferredSources[sourceKey]?.rootID == root.id,
                      preferredSources[sourceKey]?.sourceID == item.sourceId else { return nil }
                let location = Self.displayLocation(scope: root.scope, item: item)
                return MailRow(
                    id: root.id.uuidString + ":" + String(index),
                    rootID: root.id,
                    scope: root.scope,
                    item: item,
                    displayLocation: location,
                    selectable: root.review.cleanupAvailable && root.review.coverage.terminal != .cancelled
                )
            }
        }
    }

    var isBusy: Bool { flowState == .scanning || flowState == .cleaning }
    var hasSelection: Bool { !selectedIDs.isEmpty }
    var selectedBytesTotal: UInt64 {
        rows.filter { selectedIDs.contains($0.id) }.reduce(0) { total, row in
            let sum = total.addingReportingOverflow(row.item.size)
            return sum.overflow ? UInt64.max : sum.partialValue
        }
    }

    func toggleSelection(id: String) {
        guard flowState == .loaded,
              rows.contains(where: { $0.id == id && $0.selectable }) else { return }
        confirmation = nil
        if !selectedIDs.insert(id).inserted { selectedIDs.remove(id) }
    }

    func selectAll() {
        guard flowState == .loaded else { return }
        confirmation = nil
        selectedIDs = Set(rows.filter(\.selectable).map(\.id))
    }

    func clearSelection() {
        confirmation = nil
        selectedIDs = []
    }

    func cancelConfirmation() { confirmation = nil }
    func cancelConfirmation(id: UUID) {
        guard confirmation?.id == id else { return }
        cancelConfirmation()
    }

    func updateScopes(_ current: [MailScope]) {
        let current = Self.distinctScopes(current)
        guard current != scopes else { return }
        token?.cancel()
        scopes = current
        invalidateReviewUnlessCleaning()
    }

    func updateMinSizeMib(_ value: UInt64) {
        guard Self.thresholdOptions.contains(value), value != minSizeMib else { return }
        token?.cancel()
        minSizeMib = value
        invalidateReviewUnlessCleaning()
    }

    func stop() { token?.cancel() }

    func startScan(scopes current: [MailScope]) async {
        guard !isBusy else { return }
        let current = Self.distinctScopes(current)
        scopes = current
        generation = UUID()
        let run = generation
        let frozenCriteria = MailReviewCriteria(minSizeMib: minSizeMib)
        roots = []
        selectedIDs = []
        confirmation = nil
        summary = nil
        scanFailures = []
        progress = 0
        reviewCriteria = nil

        guard !current.isEmpty else {
            flowState = .idle
            scanFailures = [String(localized: "mail.scope.unscanned")]
            return
        }

        flowState = .scanning
        reviewCriteria = frozenCriteria
        let cancellation = CancellationToken()
        token = cancellation
        let (stream, tracker) = ProgressTracker.makeStream()
        let progressTask = Task { [weak self] in
            for await value in stream {
                guard self?.generation == run else { return }
                self?.progress = value.percentage
            }
        }
        defer {
            tracker.finish()
            progressTask.cancel()
            if generation == run { token = nil }
        }

        for scope in current {
            guard generation == run else { return }
            if cancellation.isCancelled() { break }
            do {
                let review = try await service.scan(
                    grantID: scope.grantID,
                    scope: scope.kind,
                    minSizeMib: frozenCriteria.minSizeMib,
                    callback: tracker,
                    cancelToken: cancellation
                )
                guard generation == run else { return }
                guard Self.isValid(review) else { throw FileAccessError.unavailable }
                roots.append(MailReviewedRoot(scope: scope, review: review))
            } catch {
                guard generation == run else { return }
                scanFailures.append(MailFailurePresentation.message(
                    for: error, cleanup: false, bundle: localizationBundle
                ))
            }
        }

        guard generation == run else { return }
        if cancellation.isCancelled() {
            roots = roots.map { root in
                var review = root.review
                review.cleanupAvailable = false
                return MailReviewedRoot(scope: root.scope, review: review)
            }
            scanFailures.append(String(localized: "storage.coverage.cancelled"))
        }
        flowState = .loaded
    }

    func requestClean() {
        guard flowState == .loaded, !selectedIDs.isEmpty else { return }
        let chosen = rows.filter { selectedIDs.contains($0.id) && $0.selectable }
        guard chosen.count == selectedIDs.count else { return }
        var total: UInt64 = 0
        for row in chosen {
            let sum = total.addingReportingOverflow(row.item.size)
            guard !sum.overflow else { return }
            total = sum.partialValue
        }
        confirmation = ScanCleanConfirmation(
            id: UUID(),
            items: chosen.map {
                .init(id: $0.id, name: $0.item.displayName, location: $0.displayLocation, bytes: $0.item.size,
                      trash: true)
            },
            logicalBytes: total
        )
    }

    func executeCleanup(scopes current: [MailScope], confirmationID: UUID) async {
        let current = Self.distinctScopes(current)
        guard confirmation?.id == confirmationID else { return }
        guard flowState == .loaded,
              let confirmation,
              current == scopes,
              Set(confirmation.items.map(\.id)) == selectedIDs else {
            self.confirmation = nil
            if current != scopes { updateScopes(current) }
            return
        }

        let selectedRows = rows.filter { selectedIDs.contains($0.id) && $0.selectable }
        guard selectedRows.count == confirmation.items.count else {
            self.confirmation = nil
            return
        }
        let batches = roots.compactMap { root -> (MailReviewedRoot, [String])? in
            let ids = selectedRows.filter { $0.rootID == root.id }.map(\.item.candidateId)
            return ids.isEmpty ? nil : (root, ids)
        }
        guard !batches.isEmpty else { self.confirmation = nil; return }

        self.confirmation = nil
        roots = []
        selectedIDs = []
        reviewCriteria = nil
        flowState = .cleaning
        let cancellation = CancellationToken()
        token = cancellation
        let (_, tracker) = ProgressTracker.makeStream()
        defer { tracker.finish(); token = nil }

        var receipts: [FfiSystemJunkCleanupResult] = []
        var knownNotAttempted: UInt64 = 0
        var errors: [String] = []
        var hasUnknownReceipt = false

        for (index, batch) in batches.enumerated() {
            if cancellation.isCancelled() {
                knownNotAttempted = knownNotAttempted &+ UInt64(
                    batches[index...].reduce(0) { $0 + $1.1.count }
                )
                break
            }
            do {
                let receipt = try await service.cleanup(
                    grantID: batch.0.scope.grantID,
                    reviewID: batch.0.review.reviewId,
                    candidateIDs: batch.1,
                    callback: tracker,
                    cancelToken: cancellation
                )
                receipts.append(receipt)
                if receipt.terminal == .recoveryRequired || receipt.terminal == .cancelled {
                    knownNotAttempted = knownNotAttempted &+ UInt64(
                        batches.dropFirst(index + 1).reduce(0) { $0 + $1.1.count }
                    )
                    break
                }
            } catch {
                // An untyped failure could occur after mutation. Retain earlier
                // real receipts, but keep this batch's outcome counts unknown.
                errors.append(MailFailurePresentation.message(
                    for: error, cleanup: true, bundle: localizationBundle
                ))
                hasUnknownReceipt = true
                break
            }
        }

        let recovery = receipts.contains { $0.terminal == .recoveryRequired }
        let cancelled = receipts.contains { $0.terminal == .cancelled }
            || (cancellation.isCancelled() && knownNotAttempted > 0)
        let partial = hasUnknownReceipt || knownNotAttempted > 0 || !errors.isEmpty
            || receipts.contains { $0.terminal != .completed || !$0.summary.errors.isEmpty }
        let terminal: FfiSystemJunkCleanupTerminal = recovery ? .recoveryRequired
            : (cancelled ? .cancelled : (partial ? .partial : .completed))
        let countsKnown = !recovery && !hasUnknownReceipt
            && receipts.allSatisfy { $0.failedFiles != nil && $0.notAttemptedFiles != nil }

        summary = CleanSummary(
            filesDeleted: receipts.reduce(0) { $0 &+ $1.summary.filesDeleted },
            bytesFreed: 0,
            durationSecs: receipts.reduce(0) { $0 + $1.summary.durationSecs },
            errors: receipts.flatMap {
                MailFailurePresentation.messages(for: $0, bundle: localizationBundle)
            } + errors,
            plannedFiles: UInt64(selectedRows.count),
            logicalBytesRemoved: receipts.reduce(0) { $0 &+ $1.summary.logicalBytesRemoved },
            bytesReadyToReclaim: receipts.reduce(0) { $0 &+ $1.summary.bytesReadyToReclaim },
            mode: .trash,
            controlledOutcome: .init(
                terminal: terminal,
                failedFiles: countsKnown ? receipts.reduce(0) { $0 &+ ($1.failedFiles ?? 0) } : nil,
                notAttemptedFiles: countsKnown
                    ? knownNotAttempted &+ receipts.reduce(0) { $0 &+ ($1.notAttemptedFiles ?? 0) }
                    : nil,
                failureReason: receipts.compactMap(\.failureReason).first
            )
        )
        flowState = .completed
    }

    private func invalidateReviewUnlessCleaning() {
        confirmation = nil
        selectedIDs = []
        reviewCriteria = nil
        guard flowState != .cleaning else { return }
        generation = UUID()
        roots = []
        summary = nil
        flowState = .idle
    }

    private struct PreferredSource {
        let rootID: UUID
        let sourceID: String
        let priority: Int
    }

    private var preferredSourceReviews: [String: PreferredSource] {
        var result: [String: PreferredSource] = [:]
        for root in roots {
            for location in root.review.locations {
                let key = Self.sourceKey(scope: root.scope, relativePath: location.relativePath)
                let priority = Self.locationPriority(location.state)
                    + (root.scope.kind == .downloads ? 1 : 0)
                if result[key].map({ priority > $0.priority }) ?? true {
                    result[key] = PreferredSource(rootID: root.id, sourceID: location.sourceId, priority: priority)
                }
            }
        }
        return result
    }

    private static func locationPriority(_ state: FfiMailLocationState) -> Int {
        switch state {
        case .scanned: return 20
        case .partial: return 10
        case .pending, .missing, .unavailable, .cancelled: return 0
        }
    }

    private static func sourceKey(scope: MailScope, relativePath: String) -> String {
        let root = URL(fileURLWithPath: scope.canonicalRootPath, isDirectory: true).standardizedFileURL
        guard !relativePath.isEmpty else { return root.path }
        return root.appendingPathComponent(relativePath, isDirectory: true).standardizedFileURL.path
    }

    private static func distinctScopes(_ scopes: [MailScope]) -> [MailScope] {
        var seen: Set<String> = []
        return scopes.filter { scope in
            let path = URL(fileURLWithPath: scope.canonicalRootPath, isDirectory: true)
                .standardizedFileURL.path
            return seen.insert(path).inserted
        }
    }

    private static func displayLocation(scope: MailScope, item: FfiSelectedMailItem) -> String {
        var url = URL(fileURLWithPath: scope.canonicalRootPath, isDirectory: true)
        if !item.locationLabel.isEmpty {
            url.appendPathComponent(item.locationLabel, isDirectory: true)
        }
        url.appendPathComponent(item.displayName, isDirectory: false)
        return url.standardizedFileURL.path
    }

    private static func isValid(_ review: FfiSelectedMailReview) -> Bool {
        let candidateIDs = review.items.map(\.candidateId)
        let sourceIDs = Set(review.locations.map(\.sourceId))
        return !review.reviewId.isEmpty
            && candidateIDs.allSatisfy { !$0.isEmpty }
            && Set(candidateIDs).count == candidateIDs.count
            && review.items.allSatisfy { !$0.sourceId.isEmpty && sourceIDs.contains($0.sourceId) }
    }
}

#if DEBUG
private struct MailUITestFixtureService: SelectedMailAccessService {
    private static let items = [
        FfiSelectedMailItem(candidateId: "fixture-mail-deck", displayName: "Quarterly deck.key",
                            locationLabel: "Mail Downloads", sourceId: "fixture-mail-source", size: 412_090_368,
                            modifiedAtUnix: 1_719_800_000),
        FfiSelectedMailItem(candidateId: "fixture-mail-video", displayName: "Site visit.mov",
                            locationLabel: "Mail Downloads", sourceId: "fixture-mail-source", size: 268_435_456,
                            modifiedAtUnix: 1_712_000_000),
        FfiSelectedMailItem(candidateId: "fixture-mail-scan", displayName: "Contract scan.pdf",
                            locationLabel: "Mail Downloads", sourceId: "fixture-mail-source", size: 18_874_368,
                            modifiedAtUnix: 1_706_000_000),
    ]

    func scan(grantID: String, scope: FfiMailScanScope, minSizeMib: UInt64,
              callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSelectedMailReview {
        FfiSelectedMailReview(reviewId: "fixture-mail-review", items: Self.items,
                              totalSize: Self.items.reduce(0) { $0 + $1.size },
                              coverage: CleanupUITestFixture.coverage, cleanupAvailable: true,
                              locations: [FfiMailLocationStatus(sourceId: "fixture-mail-source",
                                                                relativePath: "Containers/com.apple.mail/Data/Library/Mail Downloads",
                                                                state: .scanned)],
                              excludedCount: 0)
    }

    func cleanup(grantID: String, reviewID: String, candidateIDs: [String],
                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        let sizes = Dictionary(uniqueKeysWithValues: Self.items.map { ($0.candidateId, $0.size) })
        guard reviewID == "fixture-mail-review", !candidateIDs.isEmpty,
              Set(candidateIDs).isSubset(of: Set(sizes.keys)) else { throw CleanupUITestFixture.Rejected() }
        return CleanupUITestFixture.result([], trash: candidateIDs, sizes: sizes)
    }
}
#endif
