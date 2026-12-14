import AppKit
import Foundation
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

extension FfiMailAttachment {
    init(path: String, size: UInt64, subject: String?, date: String?) {
        self.init(
            path: path,
            size: size,
            subject: subject,
            date: date,
            recoverability: "Recoverable, unmodified copy",
            isSafeToDelete: true
        )
    }
}

extension FfiCleanupResult {
    init(filesDeleted: UInt64, bytesFreed: UInt64, errors: [String], durationSecs: Double) {
        self.init(
            filesDeleted: filesDeleted,
            plannedFiles: filesDeleted,
            isDryRun: false,
            bytesFreed: bytesFreed,
            logicalBytesRemoved: bytesFreed,
            availableCapacityDelta: 0,
            availableCapacityMeasured: false,
            bytesReadyToReclaim: 0,
            mode: .permanentDelete,
            errors: errors,
            durationSecs: durationSecs
        )
    }
}

private func fixtureOpaqueID(_ value: String) -> String {
    var hash: UInt64 = 0xcbf29ce484222325
    for byte in value.utf8 {
        hash ^= UInt64(byte)
        hash &*= 0x100000001b3
    }
    let chunk = String(format: "%016llx", hash)
    return chunk + chunk + chunk
}

extension FfiLargeFile {
    init(fixturePath: String, size: UInt64, ageDays: UInt64) {
        self.init(
            candidateId: fixtureOpaqueID(fixturePath),
            displayName: (fixturePath as NSString).lastPathComponent,
            locationLabel: "Selected Folder",
            size: size,
            ageDays: ageDays
        )
    }
}

extension FfiDiskUsageEntry {
    init(
        fixturePath: String,
        size: UInt64,
        fileCount: UInt64,
        folderCount: UInt64,
        depth: UInt8
    ) {
        self.init(
            nodeId: fixtureOpaqueID(fixturePath),
            displayName: (fixturePath as NSString).lastPathComponent,
            locationLabel: "Selected Folder",
            size: size,
            fileCount: fileCount,
            folderCount: folderCount,
            depth: depth,
            kind: folderCount > 0 ? .folder : .file,
            category: .other,
            removable: true, sharedContent: nil
        )
    }
}

/// A manually driven Storage scan used to prove operation-generation gates.
/// The mock deliberately keeps delivering after cancellation so tests can
/// exercise non-cooperative late progress, result, and error callbacks.
final class ControlledStorageAnalyzeOperation: @unchecked Sendable {
    let progressStream: AsyncStream<FfiProgressInfo>

    private let progressContinuation: AsyncStream<FfiProgressInfo>.Continuation
    private let resultStream: AsyncThrowingStream<FfiDiskAnalysisResult, Error>
    private let resultContinuation: AsyncThrowingStream<FfiDiskAnalysisResult, Error>.Continuation
    private let lock = NSLock()
    private var _cancelToken: CancellationToken?

    var cancelToken: CancellationToken? {
        lock.lock(); defer { lock.unlock() }
        return _cancelToken
    }

    init() {
        let progress = AsyncStream.makeStream(of: FfiProgressInfo.self)
        progressStream = progress.stream
        progressContinuation = progress.continuation

        let result = AsyncThrowingStream.makeStream(of: FfiDiskAnalysisResult.self)
        resultStream = result.stream
        resultContinuation = result.continuation
    }

    fileprivate func attach(cancelToken: CancellationToken) {
        lock.lock(); defer { lock.unlock() }
        _cancelToken = cancelToken
    }

    fileprivate func makeTask() -> Task<FfiDiskAnalysisResult, Error> {
        let resultStream = resultStream
        return Task {
            for try await result in resultStream { return result }
            throw CancellationError()
        }
    }

    func emitProgress(current: UInt64, total: UInt64, percentage: Double, message: String = "private detail") {
        progressContinuation.yield(
            FfiProgressInfo(
                current: current,
                total: total,
                message: message,
                percentage: percentage
            )
        )
    }

    func complete(with result: FfiDiskAnalysisResult) {
        resultContinuation.yield(result)
        resultContinuation.finish()
        progressContinuation.finish()
    }

    func fail(with error: any Error) {
        resultContinuation.finish(throwing: error)
        progressContinuation.finish()
    }
}

/// A manually released cleanup gate for exercising mutations while cleanup is
/// suspended inside the service boundary.
final class ControlledStorageCleanupOperation: @unchecked Sendable {
    private let stream: AsyncStream<Void>
    private let continuation: AsyncStream<Void>.Continuation

    init() {
        let pair = AsyncStream.makeStream(of: Void.self)
        stream = pair.stream
        continuation = pair.continuation
    }

    fileprivate func waitUntilReleased() async {
        for await _ in stream { return }
    }

    func release() {
        continuation.yield(())
        continuation.finish()
    }
}

/// A manually released exclusion-revoke gate for stale-location tests.
final class ControlledStorageRevokeOperation: @unchecked Sendable {
    private let stream: AsyncStream<Void>
    private let continuation: AsyncStream<Void>.Continuation

    init() {
        let pair = AsyncStream.makeStream(of: Void.self)
        stream = pair.stream
        continuation = pair.continuation
    }

    fileprivate func waitUntilReleased() async {
        for await _ in stream { return }
    }

    func release() {
        continuation.yield(())
        continuation.finish()
    }
}

final class ControlledQuarantineReviewOperation: @unchecked Sendable {
    private let stream: AsyncStream<Void>
    private let continuation: AsyncStream<Void>.Continuation

    init() {
        let pair = AsyncStream.makeStream(of: Void.self)
        stream = pair.stream
        continuation = pair.continuation
    }

    fileprivate func waitUntilReleased() async {
        for await _ in stream { return }
    }

    func release() {
        continuation.yield(())
        continuation.finish()
    }
}

extension FfiDuplicateGroup {
    /// Compatibility fixture initializer for tests that only exercise the
    /// pre-v1 display fields. New accounting tests use the generated full
    /// initializer explicitly.
    init(paths: [String], fileCount: UInt64, fileSize: UInt64, bestPath: String) {
        self.init(
            paths: paths,
            fileCount: fileCount,
            fileSize: fileSize,
            logicalWastedBytes: fileSize * fileCount.saturatingSubtractingOne,
            reclaimableCapacity: nil,
            bestPath: bestPath
        )
    }

    init(
        paths: [String],
        fileCount: UInt64,
        fileSize: UInt64,
        logicalWastedBytes: UInt64,
        reclaimableCapacity: UInt64?,
        bestPath: String
    ) {
        let candidates = paths.map { value in
            FfiDuplicateCandidate(
                candidateId: value,
                displayName: URL(fileURLWithPath: value).lastPathComponent,
                locationLabel: "Documents",
                isKeeper: value == bestPath
            )
        }
        self.init(
            candidates: candidates,
            fileCount: fileCount,
            fileSize: fileSize,
            logicalWastedBytes: logicalWastedBytes,
            reclaimableCapacity: reclaimableCapacity,
            keeperCandidateId: bestPath
        )
    }

    var paths: [String] { candidates.map(\.candidateId) }
    var bestPath: String { keeperCandidateId }
}

extension FfiDuplicateScanMetrics {
    static let empty = FfiDuplicateScanMetrics(
        elapsedMs: 0,
        filesSeen: 0,
        cheapFingerprints: 0,
        fullHashes: 0,
        cancellationChecks: 0,
        rssStartBytes: nil,
        rssEndBytes: nil,
        maxObservedOpenFds: nil
    )
}

extension FfiDuplicateScanResult {
    init(
        totalGroups: UInt64,
        totalWastedSpace: UInt64,
        scanDurationMs: UInt64,
        groups: [FfiDuplicateGroup]
    ) {
        self.init(
            totalGroups: totalGroups,
            totalWastedSpace: totalWastedSpace,
            totalLogicalWastedSpace: totalWastedSpace,
            totalReclaimableCapacity: nil,
            scanDurationMs: scanDurationMs,
            metrics: .empty,
            groups: groups
        )
    }
}

private extension UInt64 {
    var saturatingSubtractingOne: UInt64 { self == 0 ? 0 : self - 1 }
}

extension FfiBrokenPreference {
    init(path: String, error: String, size: UInt64) {
        self.init(
            path: path,
            error: error,
            size: size,
            ownerBundleId: nil,
            isSafeToDelete: false
        )
    }
}

/// Deterministic test double for ``EmeraldServiceProtocol``.
///
/// Per-method invocation counters and stub `Result` slots, all guarded
/// by a single `NSLock` so the type satisfies `Sendable` without an
/// actor (view-model tests routinely cross MainActor boundaries from
/// background tasks; awaiting an actor would deadlock or serialize).
///
/// ```swift
/// let mock = MockEmeraldEngine()
/// mock.systemInfoResult = .success(FfiSystemInfo.empty)
/// _ = try await mock.getSystemInfo()
/// ```
///
/// Each new protocol method gets:
/// 1. A `_<method>Invocations: Int` counter (lock-guarded).
/// 2. A `_<method>Result: Result<Out, Error>` slot for throwing methods,
///    or `_<method>Result: Out` for non-throwing.
/// 3. A public read-only counter accessor and a read/write result accessor.
/// 4. The protocol method body that records the invocation and returns
///    the stub.
final class MockEmeraldEngine: @unchecked Sendable, EmeraldServiceProtocol, SelectedStorageAccessService, SelectedDownloadsAccessService, SelectedDuplicateAccessService, SelectedMalwareAccessService {

    private let lock = NSLock()

    private var _deletionPolicyLastFeature: FfiFeature?
    private var _deletionPolicyResult: FfiDeletionPolicy?

    var deletionPolicyLastFeature: FfiFeature? { withLock { _deletionPolicyLastFeature } }
    var deletionPolicyResult: FfiDeletionPolicy {
        get { withLock { _deletionPolicyResult ?? Self.defaultDeletionPolicy(feature: .systemJunkClean) } }
        set { withLock { _deletionPolicyResult = newValue } }
    }

    // MARK: - getSystemInfo

    private var _systemInfoInvocations: Int = 0
    private var _systemInfoResult: Result<FfiSystemInfo, Error> = .success(.empty)

    var systemInfoInvocations: Int { withLock { _systemInfoInvocations } }
    var systemInfoResult: Result<FfiSystemInfo, Error> {
        get { withLock { _systemInfoResult } }
        set { withLock { _systemInfoResult = newValue } }
    }

    // MARK: - getBatteryInfo

    private var _batteryInfoInvocations: Int = 0
    private var _batteryInfoResult: Result<FfiBatteryInfo, Error> = .success(.empty)

    var batteryInfoInvocations: Int { withLock { _batteryInfoInvocations } }
    var batteryInfoResult: Result<FfiBatteryInfo, Error> {
        get { withLock { _batteryInfoResult } }
        set { withLock { _batteryInfoResult = newValue } }
    }

    // MARK: - getNetworkStatus

    private var _networkStatusInvocations: Int = 0
    private var _networkStatusResult: Result<FfiNetworkStatus, Error> = .success(.empty)

    var networkStatusInvocations: Int { withLock { _networkStatusInvocations } }
    var networkStatusResult: Result<FfiNetworkStatus, Error> {
        get { withLock { _networkStatusResult } }
        set { withLock { _networkStatusResult = newValue } }
    }

    // MARK: - getConnectedDevices

    private var _connectedDevicesInvocations: Int = 0
    private var _connectedDevicesResult: Result<FfiDevicesSummary, Error> = .success(.empty)

    var connectedDevicesInvocations: Int { withLock { _connectedDevicesInvocations } }
    var connectedDevicesResult: Result<FfiDevicesSummary, Error> {
        get { withLock { _connectedDevicesResult } }
        set { withLock { _connectedDevicesResult = newValue } }
    }

    // MARK: - scanJunk

    private var _scanJunkInvocations: Int = 0
    private var _scanJunkLastFullScan: Bool?
    private var _scanJunkResult: Result<FfiScanResult, Error> = .success(.empty)

    var scanJunkInvocations: Int { withLock { _scanJunkInvocations } }
    /// `fullScan` value passed on the most recent call (nil if never
    /// called) — lets tests assert the menu-bar quick scan stays on
    /// `false` while the full Cleanup flow uses `true`.
    var scanJunkLastFullScan: Bool? { withLock { _scanJunkLastFullScan } }
    var scanJunkResult: Result<FfiScanResult, Error> {
        get { withLock { _scanJunkResult } }
        set { withLock { _scanJunkResult = newValue } }
    }

    #if DIRECT_DISTRIBUTION
    // MARK: - executePerformanceTask

    private var _executePerformanceTaskInvocations: Int = 0
    private var _executePerformanceTaskLastTask: FfiPerformanceTask?
    private var _executePerformanceTaskLastCancelToken: CancellationToken?
    private var _executePerformanceTaskResult: Result<FfiPerformanceResult, Error> = .success(.empty)
    private var _executePerformanceTaskBeforeReturn: (@Sendable () async -> Void)?

    var executePerformanceTaskInvocations: Int { withLock { _executePerformanceTaskInvocations } }
    var executePerformanceTaskLastTask: FfiPerformanceTask? { withLock { _executePerformanceTaskLastTask } }
    var executePerformanceTaskLastCancelToken: CancellationToken? { withLock { _executePerformanceTaskLastCancelToken } }
    var executePerformanceTaskResult: Result<FfiPerformanceResult, Error> {
        get { withLock { _executePerformanceTaskResult } }
        set { withLock { _executePerformanceTaskResult = newValue } }
    }
    var executePerformanceTaskBeforeReturn: (@Sendable () async -> Void)? {
        get { withLock { _executePerformanceTaskBeforeReturn } }
        set { withLock { _executePerformanceTaskBeforeReturn = newValue } }
    }
    #endif

    // MARK: - getResourceConsumers (observation-only)

    private var _resourceConsumersInvocations: Int = 0
    private var _resourceConsumersLastLimit: UInt32?
    private var _resourceConsumersResult = FfiResourceConsumers(cpu: [], memory: [])

    var resourceConsumersInvocations: Int { withLock { _resourceConsumersInvocations } }
    var resourceConsumersLastLimit: UInt32? { withLock { _resourceConsumersLastLimit } }
    var resourceConsumersResult: FfiResourceConsumers {
        get { withLock { _resourceConsumersResult } }
        set { withLock { _resourceConsumersResult = newValue } }
    }

    // MARK: - getTopNetworkProcesses (non-throwing)

    private var _topNetworkProcessesInvocations: Int = 0
    private var _topNetworkProcessesLastLimit: UInt32?
    private var _topNetworkProcessesResult: [FfiProcessNetworkUsage] = []

    var topNetworkProcessesInvocations: Int { withLock { _topNetworkProcessesInvocations } }
    /// `limit` argument passed on the most recent call (nil if never called) —
    /// lets tests assert the panel requests its configured top-N.
    var topNetworkProcessesLastLimit: UInt32? { withLock { _topNetworkProcessesLastLimit } }
    var topNetworkProcessesResult: [FfiProcessNetworkUsage] {
        get { withLock { _topNetworkProcessesResult } }
        set { withLock { _topNetworkProcessesResult = newValue } }
    }

    // MARK: - getInterfaceTraffic (non-throwing)

    private var _interfaceTrafficInvocations: Int = 0
    /// Queue of canned snapshots so a single test can drive two successive
    /// `getInterfaceTraffic()` calls (baseline then delta) and exercise the
    /// throughput math. Falls back to `_interfaceTrafficResult` once drained,
    /// so single-call tests can ignore the queue.
    private var _interfaceTrafficQueue: [[FfiNetworkTraffic]] = []
    private var _interfaceTrafficResult: [FfiNetworkTraffic] = []

    var interfaceTrafficInvocations: Int { withLock { _interfaceTrafficInvocations } }
    var interfaceTrafficResult: [FfiNetworkTraffic] {
        get { withLock { _interfaceTrafficResult } }
        set { withLock { _interfaceTrafficResult = newValue } }
    }

    /// Stage a snapshot to be returned by the next `getInterfaceTraffic()`
    /// call. Enqueue twice to drive a baseline-then-delta throughput test.
    func enqueueInterfaceTraffic(_ snapshot: [FfiNetworkTraffic]) {
        withLock { _interfaceTrafficQueue.append(snapshot) }
    }

    // MARK: - getTipsReport (throws)

    private var _tipsReportInvocations: Int = 0
    private var _tipsReportResult: Result<FfiTipsReport, Error> = .success(.empty)

    var tipsReportInvocations: Int { withLock { _tipsReportInvocations } }
    var tipsReportResult: Result<FfiTipsReport, Error> {
        get { withLock { _tipsReportResult } }
        set { withLock { _tipsReportResult = newValue } }
    }

    #if DIRECT_DISTRIBUTION
    // MARK: - startRealtimeProtection (throws, no return)

    private var _startRealtimeInvocations: Int = 0
    private var _startRealtimeError: Error?

    var startRealtimeInvocations: Int { withLock { _startRealtimeInvocations } }
    /// Optional error to throw on the next `startRealtimeProtection()` call.
    /// `nil` means succeed.
    var startRealtimeError: Error? {
        get { withLock { _startRealtimeError } }
        set { withLock { _startRealtimeError = newValue } }
    }

    // MARK: - stopRealtimeProtection (non-throwing)

    private var _stopRealtimeInvocations: Int = 0

    var stopRealtimeInvocations: Int { withLock { _stopRealtimeInvocations } }

    // MARK: - isRealtimeRunning (non-throwing)

    private var _isRealtimeRunningInvocations: Int = 0
    private var _isRealtimeRunningResult: Bool = false

    var isRealtimeRunningInvocations: Int { withLock { _isRealtimeRunningInvocations } }
    var isRealtimeRunningResult: Bool {
        get { withLock { _isRealtimeRunningResult } }
        set { withLock { _isRealtimeRunningResult = newValue } }
    }

    // MARK: - getRealtimeStats (non-throwing)

    private var _realtimeStatsInvocations: Int = 0
    private var _realtimeStatsResult: FfiRealtimeStats = .empty

    var realtimeStatsInvocations: Int { withLock { _realtimeStatsInvocations } }
    var realtimeStatsResult: FfiRealtimeStats {
        get { withLock { _realtimeStatsResult } }
        set { withLock { _realtimeStatsResult = newValue } }
    }

    // MARK: - getRealtimeEventPage (non-throwing)

    private var _realtimeEventsInvocations: Int = 0
    private var _realtimeEventsLastCount: UInt16?
    private var _realtimeEventsResult: [FfiRealtimeEvent] = []
    private var _realtimeEventsNextCursor: String?

    var realtimeEventsInvocations: Int { withLock { _realtimeEventsInvocations } }
    /// `count` argument passed on the most recent call (nil if never
    /// called) — lets tests pin down the polling buffer size.
    var realtimeEventsLastCount: UInt16? { withLock { _realtimeEventsLastCount } }
    var realtimeEventsResult: [FfiRealtimeEvent] {
        get { withLock { _realtimeEventsResult } }
        set { withLock { _realtimeEventsResult = newValue } }
    }
    var realtimeEventsNextCursor: String? {
        get { withLock { _realtimeEventsNextCursor } }
        set { withLock { _realtimeEventsNextCursor = newValue } }
    }

    // MARK: - clearRealtimeEvents (non-throwing)

    private var _clearRealtimeEventsInvocations: Int = 0
    private var _clearRealtimeEventsLastCursor: String?

    var clearRealtimeEventsInvocations: Int { withLock { _clearRealtimeEventsInvocations } }
    var clearRealtimeEventsLastCursor: String? { withLock { _clearRealtimeEventsLastCursor } }
    #endif

    // MARK: - Selected-folder malware scan

    private var _scanThreatsInvocations: Int = 0
    private var _scanThreatsLastDepth: FfiScanDepth?
    private var _scanThreatsLastGrantID: String?
    private var _scanThreatsLastAuthorityID: String?
    private var _scanThreatsResult: Result<FfiProtectionResult, Error> = .success(.empty)
    private var _scanThreatsHandler: (@Sendable (CancellationToken) async throws -> FfiProtectionResult)?

    var scanThreatsHandler: (@Sendable (CancellationToken) async throws -> FfiProtectionResult)? {
        get { withLock { _scanThreatsHandler } }
        set { withLock { _scanThreatsHandler = newValue } }
    }

    var scanThreatsInvocations: Int { withLock { _scanThreatsInvocations } }
    /// `depth` argument passed on the most recent call (nil if never
    /// called) — lets tests assert the picker selection actually flows
    /// into the engine.
    var scanThreatsLastDepth: FfiScanDepth? { withLock { _scanThreatsLastDepth } }
    var scanThreatsLastGrantID: String? { withLock { _scanThreatsLastGrantID } }
    var scanThreatsLastAuthorityID: String? { withLock { _scanThreatsLastAuthorityID } }
    var scanThreatsResult: Result<FfiProtectionResult, Error> {
        get { withLock { _scanThreatsResult } }
        set { withLock { _scanThreatsResult = newValue } }
    }

    // MARK: - handleThreat (non-throwing async)

    private var _handleThreatInvocations: Int = 0
    private var _handleThreatLastAction: FfiQuarantineAction?
    private var _handleThreatLastFindingId: String?
    private var _handleThreatLastGrantID: String?
    private var _handleThreatResult: FfiQuarantineResult = .empty
    private var _handleThreatHandler: (@Sendable () async -> FfiQuarantineResult)?

    var handleThreatHandler: (@Sendable () async -> FfiQuarantineResult)? {
        get { withLock { _handleThreatHandler } }
        set { withLock { _handleThreatHandler = newValue } }
    }

    var handleThreatInvocations: Int { withLock { _handleThreatInvocations } }
    var handleThreatLastAction: FfiQuarantineAction? { withLock { _handleThreatLastAction } }
    var handleThreatLastFindingId: String? { withLock { _handleThreatLastFindingId } }
    var handleThreatLastGrantID: String? { withLock { _handleThreatLastGrantID } }
    var handleThreatResult: FfiQuarantineResult {
        get { withLock { _handleThreatResult } }
        set { withLock { _handleThreatResult = newValue } }
    }

    private var _revokeThreatRemediationInvocations: Int = 0
    private var _revokeThreatRemediationLastFindingIds: [String]?
    var revokeThreatRemediationInvocations: Int { withLock { _revokeThreatRemediationInvocations } }
    var revokeThreatRemediationLastFindingIds: [String]? { withLock { _revokeThreatRemediationLastFindingIds } }

    private var _threatDisplaysResult: Result<[FfiProtectionItemDisplay], Error> = .success([])
    private var _threatDisplaysHandler: (@Sendable () async throws -> [FfiProtectionItemDisplay])?
    private var _threatDisplaysLastGrantID: String?
    private var _threatDisplaysLastFindingIDs: [String]?
    var threatDisplaysResult: Result<[FfiProtectionItemDisplay], Error> {
        get { withLock { _threatDisplaysResult } }
        set { withLock { _threatDisplaysResult = newValue } }
    }
    var threatDisplaysHandler: (@Sendable () async throws -> [FfiProtectionItemDisplay])? {
        get { withLock { _threatDisplaysHandler } }
        set { withLock { _threatDisplaysHandler = newValue } }
    }
    var threatDisplaysLastGrantID: String? { withLock { _threatDisplaysLastGrantID } }
    var threatDisplaysLastFindingIDs: [String]? { withLock { _threatDisplaysLastFindingIDs } }

    private var _quarantinedItemsResult: Result<[FfiQuarantineItem], Error> = .success([])
    private var _quarantinedItemsHandler: (@Sendable () async throws -> [FfiQuarantineItem])?
    private var _quarantinedItemDisplays: [FfiProtectionItemDisplay] = []
    private var _quarantinedItemDisplayLastIDs: [String]?
    private var _listQuarantinedItemsInvocations = 0
    private var _handleQuarantinedItemInvocations = 0
    private var _handleQuarantinedItemLastId: String?
    private var _handleQuarantinedItemLastAction: FfiQuarantineReviewAction?
    private var _quarantineReviewResult = FfiQuarantineReviewResult(
        itemId: "quarantine-fixture",
        action: .restore,
        terminal: .completed,
        success: true,
        reason: nil
    )
    var controlledQuarantineReviewOperation: ControlledQuarantineReviewOperation?

    var quarantinedItemsResult: Result<[FfiQuarantineItem], Error> {
        get { withLock { _quarantinedItemsResult } }
        set { withLock { _quarantinedItemsResult = newValue } }
    }
    var quarantinedItemsHandler: (@Sendable () async throws -> [FfiQuarantineItem])? {
        get { withLock { _quarantinedItemsHandler } }
        set { withLock { _quarantinedItemsHandler = newValue } }
    }
    var quarantinedItemDisplays: [FfiProtectionItemDisplay] {
        get { withLock { _quarantinedItemDisplays } }
        set { withLock { _quarantinedItemDisplays = newValue } }
    }
    var quarantinedItemDisplayLastIDs: [String]? { withLock { _quarantinedItemDisplayLastIDs } }
    var listQuarantinedItemsInvocations: Int { withLock { _listQuarantinedItemsInvocations } }
    var handleQuarantinedItemInvocations: Int { withLock { _handleQuarantinedItemInvocations } }
    var handleQuarantinedItemLastId: String? { withLock { _handleQuarantinedItemLastId } }
    var handleQuarantinedItemLastAction: FfiQuarantineReviewAction? { withLock { _handleQuarantinedItemLastAction } }
    var quarantineReviewResult: FfiQuarantineReviewResult {
        get { withLock { _quarantineReviewResult } }
        set { withLock { _quarantineReviewResult = newValue } }
    }

    // MARK: - scanBrowsers (throws)

    private var _scanBrowsersInvocations: Int = 0
    private var _scanBrowsersResult: Result<[FfiBrowserData], Error> = .success([])

    var scanBrowsersInvocations: Int { withLock { _scanBrowsersInvocations } }
    var scanBrowsersResult: Result<[FfiBrowserData], Error> {
        get { withLock { _scanBrowsersResult } }
        set { withLock { _scanBrowsersResult = newValue } }
    }

    // MARK: - isBrowserRunningForClean (non-throwing async)

    private var _isBrowserRunningInvocations: Int = 0
    private var _isBrowserRunningQueriedBrowsers: [FfiBrowser] = []
    /// Per-browser running map. Defaults to `false` — tests that
    /// need a specific browser to report "running" set
    /// `mock.isBrowserRunningMap[.chrome] = true`.
    private var _isBrowserRunningMap: [FfiBrowser: Bool] = [:]

    var isBrowserRunningInvocations: Int { withLock { _isBrowserRunningInvocations } }
    /// Order-preserving log of browser arguments seen on the running
    /// check — lets tests assert pre-flight ran for every batch entry.
    var isBrowserRunningQueriedBrowsers: [FfiBrowser] { withLock { _isBrowserRunningQueriedBrowsers } }
    var isBrowserRunningMap: [FfiBrowser: Bool] {
        get { withLock { _isBrowserRunningMap } }
        set { withLock { _isBrowserRunningMap = newValue } }
    }

    // MARK: - cleanBrowserWithOptions (throws)

    private var _cleanBrowserInvocations: Int = 0
    private var _cleanBrowserLastBrowser: FfiBrowser?
    private var _cleanBrowserLastOpts: FfiPrivacyCleanOptions?
    private var _cleanBrowserResult: Result<FfiPrivacyCleanResult, Error> = .success(.empty)

    var cleanBrowserInvocations: Int { withLock { _cleanBrowserInvocations } }
    var cleanBrowserLastBrowser: FfiBrowser? { withLock { _cleanBrowserLastBrowser } }
    var cleanBrowserLastOpts: FfiPrivacyCleanOptions? { withLock { _cleanBrowserLastOpts } }
    var cleanBrowserResult: Result<FfiPrivacyCleanResult, Error> {
        get { withLock { _cleanBrowserResult } }
        set { withLock { _cleanBrowserResult = newValue } }
    }

    // MARK: - listInstalledApps (throws)

    private var _listInstalledAppsInvocations: Int = 0
    private var _listInstalledAppsResult: Result<[FfiInstalledApp], Error> = .success([])
    private var _listInstalledAppsBeforeReturn: (@Sendable () async -> Void)?
    private var _inventoryReport: FfiApplicationInventoryResult?
    var inventoryReport: FfiApplicationInventoryResult? {
        get { withLock { _inventoryReport } }
        set { withLock { _inventoryReport = newValue } }
    }

    var listInstalledAppsInvocations: Int { withLock { _listInstalledAppsInvocations } }
    var listInstalledAppsResult: Result<[FfiInstalledApp], Error> {
        get { withLock { _listInstalledAppsResult } }
        set { withLock { _listInstalledAppsResult = newValue } }
    }
    /// Optional hook awaited *before* the stub result is returned. Tests
    /// observing in-flight VM state (e.g. `isLoading == true` while
    /// `loadAll()` is suspended on the engine call) capture state inside
    /// this closure — the VM cannot run its `defer { isLoading = false }`
    /// until the engine call resolves, so anything observed here is
    /// guaranteed mid-flight.
    var listInstalledAppsBeforeReturn: (@Sendable () async -> Void)? {
        get { withLock { _listInstalledAppsBeforeReturn } }
        set { withLock { _listInstalledAppsBeforeReturn = newValue } }
    }

    // MARK: - unusedAppBundleIds (throws)

    private var _unusedAppBundleIdsInvocations: Int = 0
    private var _unusedAppBundleIdsResult: Result<[String], Error> = .success([])

    var unusedAppBundleIdsInvocations: Int { withLock { _unusedAppBundleIdsInvocations } }
    var unusedAppBundleIdsResult: Result<[String], Error> {
        get { withLock { _unusedAppBundleIdsResult } }
        set { withLock { _unusedAppBundleIdsResult = newValue } }
    }

    // MARK: - classifyApps (throws)

    private var _classifyAppsInvocations: Int = 0
    private var _classifyAppsResult: Result<[FfiAppClassification], Error> = .success([])

    var classifyAppsInvocations: Int { withLock { _classifyAppsInvocations } }
    var classifyAppsResult: Result<[FfiAppClassification], Error> {
        get { withLock { _classifyAppsResult } }
        set { withLock { _classifyAppsResult = newValue } }
    }

    // MARK: - uninstallApp (throws)

    private var _uninstallAppInvocations: Int = 0
    private var _uninstallAppLastBundleId: String?
    private var _uninstallAppLastRemoveLeftovers: Bool?
    private var _uninstallAppResult: Result<FfiUninstallResult, Error> = .success(.empty)
    private var _uninstallAppBeforeReturn: (@Sendable () async -> Void)?

    var uninstallAppInvocations: Int { withLock { _uninstallAppInvocations } }
    var uninstallAppLastBundleId: String? { withLock { _uninstallAppLastBundleId } }
    var uninstallAppLastRemoveLeftovers: Bool? { withLock { _uninstallAppLastRemoveLeftovers } }
    var uninstallAppResult: Result<FfiUninstallResult, Error> {
        get { withLock { _uninstallAppResult } }
        set { withLock { _uninstallAppResult = newValue } }
    }
    /// See ``listInstalledAppsBeforeReturn`` — same in-flight observation
    /// pattern, applied to single-app uninstall. Lets tests assert
    /// `uninstallingBundle == app.bundleId` while the engine is still
    /// suspended on the underlying call.
    var uninstallAppBeforeReturn: (@Sendable () async -> Void)? {
        get { withLock { _uninstallAppBeforeReturn } }
        set { withLock { _uninstallAppBeforeReturn = newValue } }
    }

    // MARK: - checkUpdatesCached (non-throwing)

    private var _checkUpdatesCachedInvocations: Int = 0
    private var _checkUpdatesCachedLastBrew: Bool?
    private var _checkUpdatesCachedLastMas: Bool?
    private var _checkUpdatesCachedLastSparkle: Bool?
    private var _checkUpdatesCachedResult: FfiUpdateCheckResult = .empty
    private var _checkUpdatesCachedBeforeReturn: (@Sendable () async -> Void)?

    var checkUpdatesCachedBeforeReturn: (@Sendable () async -> Void)? {
        get { withLock { _checkUpdatesCachedBeforeReturn } }
        set { withLock { _checkUpdatesCachedBeforeReturn = newValue } }
    }

    var checkUpdatesCachedInvocations: Int { withLock { _checkUpdatesCachedInvocations } }
    var checkUpdatesCachedLastBrew: Bool? { withLock { _checkUpdatesCachedLastBrew } }
    var checkUpdatesCachedLastMas: Bool? { withLock { _checkUpdatesCachedLastMas } }
    var checkUpdatesCachedLastSparkle: Bool? { withLock { _checkUpdatesCachedLastSparkle } }
    var checkUpdatesCachedResult: FfiUpdateCheckResult {
        get { withLock { _checkUpdatesCachedResult } }
        set { withLock { _checkUpdatesCachedResult = newValue } }
    }

    // MARK: - lastUpdateCheckTimestamp (non-throwing)

    private var _lastUpdateCheckTimestampInvocations: Int = 0
    private var _lastUpdateCheckTimestampResult: UInt64 = 0

    var lastUpdateCheckTimestampInvocations: Int { withLock { _lastUpdateCheckTimestampInvocations } }
    var lastUpdateCheckTimestampResult: UInt64 {
        get { withLock { _lastUpdateCheckTimestampResult } }
        set { withLock { _lastUpdateCheckTimestampResult = newValue } }
    }

    // MARK: - updateSingleApp (non-throwing — outcome encoded in the result)

    private var _updateSingleAppInvocations: Int = 0
    private var _updateSingleAppLastName: String?
    private var _updateSingleAppLastSource: String?
    private var _updateSingleAppResult: FfiAppUpdateResult = .empty
    private var _updateSingleAppBeforeReturn: (@Sendable () async -> Void)?

    var updateSingleAppInvocations: Int { withLock { _updateSingleAppInvocations } }
    var updateSingleAppLastName: String? { withLock { _updateSingleAppLastName } }
    var updateSingleAppLastSource: String? { withLock { _updateSingleAppLastSource } }
    var updateSingleAppResult: FfiAppUpdateResult {
        get { withLock { _updateSingleAppResult } }
        set { withLock { _updateSingleAppResult = newValue } }
    }
    /// See ``listInstalledAppsBeforeReturn``. Lets tests assert
    /// `updatingBundle == app.bundleId` while `runUpdate` is suspended
    /// on the engine call — and verify the reentrancy guard against
    /// concurrent updates by examining the in-flight flag.
    var updateSingleAppBeforeReturn: (@Sendable () async -> Void)? {
        get { withLock { _updateSingleAppBeforeReturn } }
        set { withLock { _updateSingleAppBeforeReturn = newValue } }
    }

    private var _handoffOsUpdateInvocations: Int = 0
    private var _handoffOsUpdateResult = FfiAppUpdateResult(
        updateId: "",
        name: "macOS",
        updateSource: "System Settings",
        terminal: .skipped,
        reason: .officialHandoffRequired,
        outcome: "Skipped: OfficialHandoffRequired"
    )

    var handoffOsUpdateInvocations: Int { withLock { _handoffOsUpdateInvocations } }
    var handoffOsUpdateResult: FfiAppUpdateResult {
        get { withLock { _handoffOsUpdateResult } }
        set { withLock { _handoffOsUpdateResult = newValue } }
    }

    private var _handoffMacAppStoreInvocations: Int = 0
    private var _handoffMacAppStoreResult = FfiAppUpdateResult(
        updateId: "",
        name: "Mac App Store",
        updateSource: "Mac App Store",
        terminal: .skipped,
        reason: .officialHandoffRequired,
        outcome: "Skipped: OfficialHandoffRequired"
    )
    private var _handoffMacAppStoreBeforeReturn: (@Sendable () async -> Void)?
    private var _updateAllAppsInvocations: Int = 0
    #if DIRECT_DISTRIBUTION
    private var _updateAllAppsLastIds: [String] = []
    private var _updateAllAppsResult = FfiBatchUpdateResult(
        results: [], succeeded: 0, failed: 0, skipped: 0, durationMs: 0
    )
    #endif

    var handoffMacAppStoreInvocations: Int { withLock { _handoffMacAppStoreInvocations } }
    var handoffMacAppStoreResult: FfiAppUpdateResult {
        get { withLock { _handoffMacAppStoreResult } }
        set { withLock { _handoffMacAppStoreResult = newValue } }
    }
    var handoffMacAppStoreBeforeReturn: (@Sendable () async -> Void)? {
        get { withLock { _handoffMacAppStoreBeforeReturn } }
        set { withLock { _handoffMacAppStoreBeforeReturn = newValue } }
    }
    var updateAllAppsInvocations: Int { withLock { _updateAllAppsInvocations } }
    #if DIRECT_DISTRIBUTION
    var updateAllAppsLastIds: [String] { withLock { _updateAllAppsLastIds } }
    var updateAllAppsResult: FfiBatchUpdateResult {
        get { withLock { _updateAllAppsResult } }
        set { withLock { _updateAllAppsResult = newValue } }
    }
    #endif

    // MARK: - previewUninstall (throws)

    private var _previewUninstallInvocations: Int = 0
    private var _previewUninstallLastInventoryId: String?
    /// Per-bundle stub map so a single test can preview multiple apps
    /// (bulk uninstall summary) and have each one resolve to a distinct
    /// preview without re-stubbing between calls. Falls back to
    /// `_previewUninstallResult` for unknown bundles so old single-app
    /// tests don't have to populate the map.
    private var _previewUninstallMap: [String: Result<FfiUninstallPreview, Error>] = [:]
    private var _previewTokenInventory: [String: String] = [:]
    private var _previewUninstallResult: Result<FfiUninstallPreview, Error> = .success(.empty)
    private var _revokeAppLifecyclePreviewTokens: [String] = []

    var previewUninstallInvocations: Int { withLock { _previewUninstallInvocations } }
    var previewUninstallLastInventoryId: String? { withLock { _previewUninstallLastInventoryId } }
    var previewUninstallResult: Result<FfiUninstallPreview, Error> {
        get { withLock { _previewUninstallResult } }
        set { withLock { _previewUninstallResult = newValue } }
    }
    var revokeAppLifecyclePreviewTokens: [String] { withLock { _revokeAppLifecyclePreviewTokens } }

    func setPreviewUninstall(inventoryId: String, result: Result<FfiUninstallPreview, Error>) {
        withLock { _previewUninstallMap[inventoryId] = result }
    }

    // MARK: - uninstallBatch (throws)

    private var _uninstallBatchInvocations: Int = 0
    private var _uninstallBatchLastBundleIds: [String]?
    private var _uninstallBatchLastRemoveLeftovers: Bool?
    private var _uninstallBatchResult: Result<FfiBatchUninstallResult, Error> = .success(.empty)
    private var _uninstallBatchBeforeReturn: (@Sendable () async -> Void)?

    var uninstallBatchInvocations: Int { withLock { _uninstallBatchInvocations } }
    var uninstallBatchLastBundleIds: [String]? { withLock { _uninstallBatchLastBundleIds } }
    var uninstallBatchLastRemoveLeftovers: Bool? { withLock { _uninstallBatchLastRemoveLeftovers } }
    var uninstallBatchResult: Result<FfiBatchUninstallResult, Error> {
        get { withLock { _uninstallBatchResult } }
        set { withLock { _uninstallBatchResult = newValue } }
    }
    /// See ``listInstalledAppsBeforeReturn``. Lets tests assert
    /// `bulkActionRunning == true` while the bulk uninstall is in flight,
    /// and confirm `selectionMode` doesn't drop out from under the user
    /// before the engine call resolves.
    var uninstallBatchBeforeReturn: (@Sendable () async -> Void)? {
        get { withLock { _uninstallBatchBeforeReturn } }
        set { withLock { _uninstallBatchBeforeReturn = newValue } }
    }

    // MARK: - findDuplicates (throws)

    private var _findDuplicatesInvocations: Int = 0
    private var _findDuplicatesLastGrantID: String?
    private var _findDuplicatesLastAuthorityID: String?
    private var _findDuplicatesLastMinSizeBytes: UInt64?
    private var _findDuplicatesLastCancelToken: CancellationToken?
    private var _findDuplicatesResult: Result<FfiDuplicateScanResult, Error> = .success(.empty)
    private var _findDuplicatesBeforeReturn: (@Sendable () async -> Void)?

    var findDuplicatesInvocations: Int { withLock { _findDuplicatesInvocations } }
    var findDuplicatesLastGrantID: String? { withLock { _findDuplicatesLastGrantID } }
    var findDuplicatesLastAuthorityID: String? { withLock { _findDuplicatesLastAuthorityID } }
    var findDuplicatesLastMinSizeBytes: UInt64? { withLock { _findDuplicatesLastMinSizeBytes } }
    var findDuplicatesLastCancelToken: CancellationToken? { withLock { _findDuplicatesLastCancelToken } }
    var findDuplicatesResult: Result<FfiDuplicateScanResult, Error> {
        get { withLock { _findDuplicatesResult } }
        set { withLock { _findDuplicatesResult = newValue } }
    }
    var findDuplicatesBeforeReturn: (@Sendable () async -> Void)? {
        get { withLock { _findDuplicatesBeforeReturn } }
        set { withLock { _findDuplicatesBeforeReturn = newValue } }
    }

    private var _cleanupDuplicatesInvocations: Int = 0
    private var _cleanupDuplicatesLastGrantID: String?
    private var _cleanupDuplicatesLastAuthorityID: String?
    private var _cleanupDuplicatesLastCandidateIds: [String]?
    private var _cleanupDuplicatesLastOptions: FfiCleanupOptions?

    var cleanupDuplicatesInvocations: Int { withLock { _cleanupDuplicatesInvocations } }
    var cleanupDuplicatesLastGrantID: String? { withLock { _cleanupDuplicatesLastGrantID } }
    var cleanupDuplicatesLastAuthorityID: String? { withLock { _cleanupDuplicatesLastAuthorityID } }
    var cleanupDuplicatesLastCandidateIds: [String]? { withLock { _cleanupDuplicatesLastCandidateIds } }
    var cleanupDuplicatesLastOptions: FfiCleanupOptions? { withLock { _cleanupDuplicatesLastOptions } }

    private var _chooseKeeperResult: Result<FfiDuplicateGroup, Error> = .failure(EmeraldError.InternalError(msg: "unset"))
    private var _chooseKeeperCandidateIDs: [String] = []
    var chooseKeeperResult: Result<FfiDuplicateGroup, Error> {
        get { withLock { _chooseKeeperResult } }
        set { withLock { _chooseKeeperResult = newValue } }
    }
    var chooseKeeperCandidateIDs: [String] { withLock { _chooseKeeperCandidateIDs } }

    // MARK: - cleanup (throws)

    private var _cleanupInvocations: Int = 0
    private var _cleanupLastFilePaths: [String]?
    private var _cleanupLastOptions: FfiCleanupOptions?
 var _cleanupLastFeature: FfiFeature?
    private var _cleanupResult: Result<FfiCleanupResult, Error> = .success(.empty)

    var cleanupInvocations: Int { withLock { _cleanupInvocations } }
    var cleanupLastFilePaths: [String]? { withLock { _cleanupLastFilePaths } }
    var cleanupLastOptions: FfiCleanupOptions? { withLock { _cleanupLastOptions } }
    var cleanupLastFeature: FfiFeature? { withLock { _cleanupLastFeature } }
    var cleanupResult: Result<FfiCleanupResult, Error> {
        get { withLock { _cleanupResult } }
        set { withLock { _cleanupResult = newValue } }
    }

    // MARK: - scanJunkWithProgress (non-async, returns stream + task)

    private var _scanJunkProgressInvocations: Int = 0
    private var _scanJunkProgressLastFullScan: Bool?
    /// Stub the FfiScanResult that the returned task resolves to.
    /// Reuses `scanJunkResult` so tests don't have to distinguish
    /// "regular vs progress" scan results — they're the same payload
    /// shape and the same engine call under the hood.
    var scanJunkProgressInvocations: Int { withLock { _scanJunkProgressInvocations } }
    var scanJunkProgressLastFullScan: Bool? { withLock { _scanJunkProgressLastFullScan } }

    // MARK: - cleanupWithProgressStream (non-async, returns stream + task)

    private var _cleanupProgressInvocations: Int = 0
    private var _cleanupProgressLastFilePaths: [String]?
    private var _cleanupProgressLastOptions: FfiCleanupOptions?
    /// Stub the FfiCleanupResult that the returned task resolves
    /// to. Reuses `cleanupResult` for the same reason scanJunk does.
    var cleanupProgressInvocations: Int { withLock { _cleanupProgressInvocations } }
    var cleanupProgressLastFilePaths: [String]? { withLock { _cleanupProgressLastFilePaths } }
    var cleanupProgressLastOptions: FfiCleanupOptions? { withLock { _cleanupProgressLastOptions } }

    // MARK: - scanMailAttachments (throws)

    private var _scanMailAttachmentsInvocations: Int = 0
    private var _scanMailAttachmentsLastMinSizeMb: UInt64?
    private var _scanMailAttachmentsResult: Result<FfiMailScanResult, Error> = .success(.empty)

    var scanMailAttachmentsInvocations: Int { withLock { _scanMailAttachmentsInvocations } }
    var scanMailAttachmentsLastMinSizeMb: UInt64? { withLock { _scanMailAttachmentsLastMinSizeMb } }
    var scanMailAttachmentsResult: Result<FfiMailScanResult, Error> {
        get { withLock { _scanMailAttachmentsResult } }
        set { withLock { _scanMailAttachmentsResult = newValue } }
    }

    // MARK: - scanTrash (throws)

    private var _scanTrashInvocations: Int = 0
    private var _scanTrashResult: Result<[FfiTrashBin], Error> = .success([])

    var scanTrashInvocations: Int { withLock { _scanTrashInvocations } }
    var scanTrashResult: Result<[FfiTrashBin], Error> {
        get { withLock { _scanTrashResult } }
        set { withLock { _scanTrashResult = newValue } }
    }

    // MARK: - emptyTrash (throws)

    private var _emptyTrashInvocations: Int = 0
    private var _emptyTrashResult: Result<FfiCleanupResult, Error> = .success(.empty)

    var emptyTrashInvocations: Int { withLock { _emptyTrashInvocations } }
    var emptyTrashResult: Result<FfiCleanupResult, Error> {
        get { withLock { _emptyTrashResult } }
        set { withLock { _emptyTrashResult = newValue } }
    }

    // MARK: - selected Downloads review (throws)

    private var _scanDownloadsInvocations: Int = 0
    private var _scanDownloadsLastGrantID: String?
    private var _scanDownloadsLastAuthorityID: String?
    private var _scanDownloadsLastOldDays: UInt64?
    private var _scanDownloadsCancelToken: CancellationToken?
    private var _scanDownloadsResult: Result<FfiSelectedDownloadsReview, Error> = .success(.empty)
    private var _scanScreenshotsAuthorityID: String?
    var scanScreenshotsAuthorityID: String? { withLock { _scanScreenshotsAuthorityID } }
    private var _scanDownloadsProgressEvents: [FfiProgressInfo] = []
    private var _scanDownloadsCallbacks: [FfiProgressCallback] = []
    private var _scanDownloadsDelayNanos: UInt64 = 0

    var scanDownloadsInvocations: Int { withLock { _scanDownloadsInvocations } }
    var scanDownloadsLastGrantID: String? { withLock { _scanDownloadsLastGrantID } }
    var scanDownloadsLastAuthorityID: String? { withLock { _scanDownloadsLastAuthorityID } }
    var scanDownloadsLastOldDays: UInt64? { withLock { _scanDownloadsLastOldDays } }
    var scanDownloadsCallbackCount: Int { withLock { _scanDownloadsCallbacks.count } }
    var scanDownloadsResult: Result<FfiSelectedDownloadsReview, Error> {
        get { withLock { _scanDownloadsResult } }
        set { withLock { _scanDownloadsResult = newValue } }
    }
    var scanDownloadsProgressEvents: [FfiProgressInfo] {
        get { withLock { _scanDownloadsProgressEvents } }
        set { withLock { _scanDownloadsProgressEvents = newValue } }
    }
    var scanDownloadsDelayNanos: UInt64 {
        get { withLock { _scanDownloadsDelayNanos } }
        set { withLock { _scanDownloadsDelayNanos = newValue } }
    }

    func emitDownloadsProgress(callbackAt index: Int, progress: FfiProgressInfo) {
        let callback = withLock { _scanDownloadsCallbacks[index] }
        callback.onProgress(progress: progress)
    }

    // MARK: - Dev Junk (throws)

    private var _scanDevJunkInvocations: Int = 0
    private var _scanDevJunkResult: Result<FfiDevJunkScanResult, Error> = .success(.empty)
    private var _cleanDevJunkInvocations: Int = 0
    private var _cleanDevJunkLastPaths: [String]?
    private var _cleanDevJunkLastDryRun: Bool?
    private var _cleanDevJunkResult: Result<FfiDevJunkCleanResult, Error> = .success(.empty)

    var scanDevJunkInvocations: Int { withLock { _scanDevJunkInvocations } }
    var scanDevJunkResult: Result<FfiDevJunkScanResult, Error> {
        get { withLock { _scanDevJunkResult } }
        set { withLock { _scanDevJunkResult = newValue } }
    }
    var cleanDevJunkInvocations: Int { withLock { _cleanDevJunkInvocations } }
    var cleanDevJunkLastPaths: [String]? { withLock { _cleanDevJunkLastPaths } }
    var cleanDevJunkLastDryRun: Bool? { withLock { _cleanDevJunkLastDryRun } }
    var cleanDevJunkResult: Result<FfiDevJunkCleanResult, Error> {
        get { withLock { _cleanDevJunkResult } }
        set { withLock { _cleanDevJunkResult = newValue } }
    }

    // MARK: - Broken Login Items (throws)

    private var _scanBrokenLoginItemsInvocations: Int = 0
    private var _scanBrokenLoginItemsResult: Result<FfiBrokenLoginItemsResult, Error> = .success(.empty)

    var scanBrokenLoginItemsInvocations: Int { withLock { _scanBrokenLoginItemsInvocations } }
    var scanBrokenLoginItemsResult: Result<FfiBrokenLoginItemsResult, Error> {
        get { withLock { _scanBrokenLoginItemsResult } }
        set { withLock { _scanBrokenLoginItemsResult = newValue } }
    }

    // MARK: - Broken Preferences (throws)

    private var _scanBrokenPreferencesInvocations: Int = 0
    private var _scanBrokenPreferencesResult: Result<FfiBrokenPreferencesResult, Error> = .success(.empty)
    private var _cleanBrokenPreferencesInvocations: Int = 0
    private var _cleanBrokenPreferencesLastPaths: [String]?
    private var _cleanBrokenPreferencesLastDryRun: Bool?
    private var _cleanBrokenPreferencesResult: Result<FfiBrokenPreferencesCleanResult, Error> = .success(.empty)

    var scanBrokenPreferencesInvocations: Int { withLock { _scanBrokenPreferencesInvocations } }
    var scanBrokenPreferencesResult: Result<FfiBrokenPreferencesResult, Error> {
        get { withLock { _scanBrokenPreferencesResult } }
        set { withLock { _scanBrokenPreferencesResult = newValue } }
    }
    var cleanBrokenPreferencesInvocations: Int { withLock { _cleanBrokenPreferencesInvocations } }
    var cleanBrokenPreferencesLastPaths: [String]? { withLock { _cleanBrokenPreferencesLastPaths } }
    var cleanBrokenPreferencesLastDryRun: Bool? { withLock { _cleanBrokenPreferencesLastDryRun } }
    var cleanBrokenPreferencesResult: Result<FfiBrokenPreferencesCleanResult, Error> {
        get { withLock { _cleanBrokenPreferencesResult } }
        set { withLock { _cleanBrokenPreferencesResult = newValue } }
    }

    private var _scanIosBackupsInvocations: Int = 0
    private var _scanIosBackupsResult: Result<FfiIosBackupResult, Error> = .success(.empty)

    var scanIosBackupsInvocations: Int { withLock { _scanIosBackupsInvocations } }
    var scanIosBackupsResult: Result<FfiIosBackupResult, Error> {
        get { withLock { _scanIosBackupsResult } }
        set { withLock { _scanIosBackupsResult = newValue } }
    }

    private var _scanScreenshotsInvocations: Int = 0
    private var _scanScreenshotsResult: Result<FfiScreenshotsResult, Error> = .success(.empty)

    var scanScreenshotsInvocations: Int { withLock { _scanScreenshotsInvocations } }
    var scanScreenshotsResult: Result<FfiScreenshotsResult, Error> {
        get { withLock { _scanScreenshotsResult } }
        set { withLock { _scanScreenshotsResult = newValue } }
    }

    private var _scanInstallersInvocations: Int = 0
    private var _scanInstallersResult: Result<FfiInstallersResult, Error> = .success(.empty)
    private var _cleanInstallersInvocations: Int = 0
    private var _cleanInstallersLastPaths: [String]?
    private var _cleanInstallersLastDryRun: Bool?
    private var _cleanInstallersResult: Result<FfiInstallersCleanResult, Error> = .success(.empty)

    var scanInstallersInvocations: Int { withLock { _scanInstallersInvocations } }
    var scanInstallersResult: Result<FfiInstallersResult, Error> {
        get { withLock { _scanInstallersResult } }
        set { withLock { _scanInstallersResult = newValue } }
    }
    var cleanInstallersInvocations: Int { withLock { _cleanInstallersInvocations } }
    var cleanInstallersLastPaths: [String]? { withLock { _cleanInstallersLastPaths } }
    var cleanInstallersLastDryRun: Bool? { withLock { _cleanInstallersLastDryRun } }
    var cleanInstallersResult: Result<FfiInstallersCleanResult, Error> {
        get { withLock { _cleanInstallersResult } }
        set { withLock { _cleanInstallersResult = newValue } }
    }

    #if DIRECT_DISTRIBUTION
    private var _scanUniversalBinariesInvocations: Int = 0
    private var _scanUniversalBinariesResult: Result<FfiUniversalScanResult, Error> = .success(.empty)
    private var _thinUniversalBinariesInvocations: Int = 0
    private var _thinUniversalBinariesLastPaths: [String]?
    private var _thinUniversalBinariesLastDryRun: Bool?
    private var _thinUniversalBinariesResult: Result<FfiUniversalThinResult, Error> = .success(.empty)

    var scanUniversalBinariesInvocations: Int { withLock { _scanUniversalBinariesInvocations } }
    var scanUniversalBinariesResult: Result<FfiUniversalScanResult, Error> {
        get { withLock { _scanUniversalBinariesResult } }
        set { withLock { _scanUniversalBinariesResult = newValue } }
    }
    var thinUniversalBinariesInvocations: Int { withLock { _thinUniversalBinariesInvocations } }
    var thinUniversalBinariesLastPaths: [String]? { withLock { _thinUniversalBinariesLastPaths } }
    var thinUniversalBinariesLastDryRun: Bool? { withLock { _thinUniversalBinariesLastDryRun } }
    var thinUniversalBinariesResult: Result<FfiUniversalThinResult, Error> {
        get { withLock { _thinUniversalBinariesResult } }
        set { withLock { _thinUniversalBinariesResult = newValue } }
    }

    private var _scanSystemExtensionsInvocations: Int = 0
    private var _scanSystemExtensionsResult: Result<FfiSystemExtensionsResult, Error> = .success(.empty)
    private var _deactivateSystemExtensionInvocations: Int = 0
    private var _deactivateSystemExtensionLastBundleId: String?
    private var _deactivateSystemExtensionLastDryRun: Bool?
    private var _deactivateSystemExtensionResult: Result<FfiDeactivateResult, Error> = .success(.empty)

    var scanSystemExtensionsInvocations: Int { withLock { _scanSystemExtensionsInvocations } }
    var scanSystemExtensionsResult: Result<FfiSystemExtensionsResult, Error> {
        get { withLock { _scanSystemExtensionsResult } }
        set { withLock { _scanSystemExtensionsResult = newValue } }
    }
    var deactivateSystemExtensionInvocations: Int { withLock { _deactivateSystemExtensionInvocations } }
    var deactivateSystemExtensionLastBundleId: String? { withLock { _deactivateSystemExtensionLastBundleId } }
    var deactivateSystemExtensionLastDryRun: Bool? { withLock { _deactivateSystemExtensionLastDryRun } }
    var deactivateSystemExtensionResult: Result<FfiDeactivateResult, Error> {
        get { withLock { _deactivateSystemExtensionResult } }
        set { withLock { _deactivateSystemExtensionResult = newValue } }
    }
    #endif

    private var _malwareFeedStatusInvocations: Int = 0
    private var _malwareFeedStatusValue: FfiRuleFeedStatus = .builtin
    /// When true, `malwareFeedStatus()` yields once before returning — lets a
    /// test park a `load()` mid-read and interleave a concurrent action.
    private var _malwareFeedStatusYields = false
    private var _updateMalwareFeedInvocations: Int = 0
    private var _updateMalwareFeedResult = FfiFeedOperationResult(
        terminal: .completed, reason: .noIssue, status: .builtin
    )
    private var _clearMalwareFeedInvocations: Int = 0
    private var _clearMalwareFeedResult = FfiFeedOperationResult(
        terminal: .completed, reason: .noIssue, status: .builtin
    )

    var malwareFeedStatusInvocations: Int { withLock { _malwareFeedStatusInvocations } }
    var malwareFeedStatusValue: FfiRuleFeedStatus {
        get { withLock { _malwareFeedStatusValue } }
        set { withLock { _malwareFeedStatusValue = newValue } }
    }
    var malwareFeedStatusYields: Bool {
        get { withLock { _malwareFeedStatusYields } }
        set { withLock { _malwareFeedStatusYields = newValue } }
    }
    var updateMalwareFeedInvocations: Int { withLock { _updateMalwareFeedInvocations } }
    var updateMalwareFeedResult: FfiFeedOperationResult {
        get { withLock { _updateMalwareFeedResult } }
        set { withLock { _updateMalwareFeedResult = newValue } }
    }
    var clearMalwareFeedInvocations: Int { withLock { _clearMalwareFeedInvocations } }
    var clearMalwareFeedResult: FfiFeedOperationResult {
        get { withLock { _clearMalwareFeedResult } }
        set { withLock { _clearMalwareFeedResult = newValue } }
    }

    private var _scanActivityLogInvocations: Int = 0
    private var _scanActivityLogLastDays: UInt32?
    private var _scanActivityLogResult: Result<[FfiActivityEvent], Error> = .success([])
    private var _clearActivityLogInvocations: Int = 0
    private var _clearActivityLogResult: Result<Void, Error> = .success(())

    var scanActivityLogInvocations: Int { withLock { _scanActivityLogInvocations } }
    var scanActivityLogLastDays: UInt32? { withLock { _scanActivityLogLastDays } }
    var scanActivityLogResult: Result<[FfiActivityEvent], Error> {
        get { withLock { _scanActivityLogResult } }
        set { withLock { _scanActivityLogResult = newValue } }
    }
    var clearActivityLogInvocations: Int { withLock { _clearActivityLogInvocations } }
    var clearActivityLogResult: Result<Void, Error> {
        get { withLock { _clearActivityLogResult } }
        set { withLock { _clearActivityLogResult = newValue } }
    }

    private var _scanPrivacyTracesInvocations: Int = 0
    private var _scanPrivacyTracesResult: Result<FfiPrivacyTraceResult, Error> = .success(.empty)
    private var _cleanPrivacyTracesInvocations: Int = 0
    private var _cleanPrivacyTracesLastPaths: [String]?
    private var _cleanPrivacyTracesLastDryRun: Bool?
    private var _cleanPrivacyTracesResult: Result<FfiPrivacyTraceCleanResult, Error> = .success(.empty)

    var scanPrivacyTracesInvocations: Int { withLock { _scanPrivacyTracesInvocations } }
    var scanPrivacyTracesResult: Result<FfiPrivacyTraceResult, Error> {
        get { withLock { _scanPrivacyTracesResult } }
        set { withLock { _scanPrivacyTracesResult = newValue } }
    }
    var cleanPrivacyTracesInvocations: Int { withLock { _cleanPrivacyTracesInvocations } }
    var cleanPrivacyTracesLastPaths: [String]? { withLock { _cleanPrivacyTracesLastPaths } }
    var cleanPrivacyTracesLastDryRun: Bool? { withLock { _cleanPrivacyTracesLastDryRun } }
    var cleanPrivacyTracesResult: Result<FfiPrivacyTraceCleanResult, Error> {
        get { withLock { _cleanPrivacyTracesResult } }
        set { withLock { _cleanPrivacyTracesResult = newValue } }
    }

    #if DIRECT_DISTRIBUTION
    // MARK: - App reset

    private var _scanAppResetInvocations: Int = 0
    private var _scanAppResetLastBundleId: String?
    private var _scanAppResetResult: Result<FfiAppResetPreview, Error> = .success(.empty)
    private var _executeAppResetInvocations: Int = 0
    private var _executeAppResetLastBundleId: String?
    private var _executeAppResetLastCategoryIds: [String]?
    private var _executeAppResetLastDryRun: Bool?
    private var _executeAppResetResult: Result<FfiAppResetResult, Error> = .success(.empty)
    private var _executeAppResetBeforeReturn: (@Sendable () async -> Void)?

    var scanAppResetInvocations: Int { withLock { _scanAppResetInvocations } }
    var scanAppResetLastBundleId: String? { withLock { _scanAppResetLastBundleId } }
    var scanAppResetResult: Result<FfiAppResetPreview, Error> {
        get { withLock { _scanAppResetResult } }
        set { withLock { _scanAppResetResult = newValue } }
    }
    var executeAppResetInvocations: Int { withLock { _executeAppResetInvocations } }
    var executeAppResetLastBundleId: String? { withLock { _executeAppResetLastBundleId } }
    var executeAppResetLastCategoryIds: [String]? { withLock { _executeAppResetLastCategoryIds } }
    var executeAppResetLastDryRun: Bool? { withLock { _executeAppResetLastDryRun } }
    var executeAppResetResult: Result<FfiAppResetResult, Error> {
        get { withLock { _executeAppResetResult } }
        set { withLock { _executeAppResetResult = newValue } }
    }
    var executeAppResetBeforeReturn: (@Sendable () async -> Void)? {
        get { withLock { _executeAppResetBeforeReturn } }
        set { withLock { _executeAppResetBeforeReturn = newValue } }
    }
    #endif

    // MARK: - scanLargeFiles (throws)

    private var _scanLargeFilesInvocations: Int = 0
    private var _scanLargeFilesLastMinSizeBytes: UInt64?
    private var _scanLargeFilesLastMaxResults: UInt32?
    private var _scanLargeFilesResult: Result<FfiLargeFileScanResult, Error> = .success(.empty)

    var scanLargeFilesInvocations: Int { withLock { _scanLargeFilesInvocations } }
    var scanLargeFilesLastMinSizeBytes: UInt64? { withLock { _scanLargeFilesLastMinSizeBytes } }
    var scanLargeFilesLastMaxResults: UInt32? { withLock { _scanLargeFilesLastMaxResults } }
    var scanLargeFilesResult: Result<FfiLargeFileScanResult, Error> {
        get { withLock { _scanLargeFilesResult } }
        set { withLock { _scanLargeFilesResult = newValue } }
    }

    // MARK: - scanOldFiles (throws)

    private var _scanOldFilesInvocations: Int = 0
    private var _scanOldFilesLastMinAgeDays: UInt64?
    private var _scanOldFilesLastMaxResults: UInt32?
    private var _scanOldFilesResult: Result<FfiLargeFileScanResult, Error> = .success(.empty)

    var scanOldFilesInvocations: Int { withLock { _scanOldFilesInvocations } }
    var scanOldFilesLastMinAgeDays: UInt64? { withLock { _scanOldFilesLastMinAgeDays } }
    var scanOldFilesLastMaxResults: UInt32? { withLock { _scanOldFilesLastMaxResults } }
    var scanOldFilesResult: Result<FfiLargeFileScanResult, Error> {
        get { withLock { _scanOldFilesResult } }
        set { withLock { _scanOldFilesResult = newValue } }
    }

    // MARK: - scanLargeOldFiles (throws)

    private var _scanLargeOldFilesInvocations: Int = 0
    private var _scanLargeOldFilesLastMinSizeBytes: UInt64?
    private var _scanLargeOldFilesLastMinAgeDays: UInt64?
    private var _scanLargeOldFilesResult: Result<FfiLargeFileScanResult, Error> = .success(.empty)

    var scanLargeOldFilesInvocations: Int { withLock { _scanLargeOldFilesInvocations } }
    var scanLargeOldFilesLastMinSizeBytes: UInt64? { withLock { _scanLargeOldFilesLastMinSizeBytes } }
    var scanLargeOldFilesLastMinAgeDays: UInt64? { withLock { _scanLargeOldFilesLastMinAgeDays } }
    var scanLargeOldFilesResult: Result<FfiLargeFileScanResult, Error> {
        get { withLock { _scanLargeOldFilesResult } }
        set { withLock { _scanLargeOldFilesResult = newValue } }
    }

    // MARK: - scanSimilarImages (throws)

    private var _scanSimilarImagesInvocations: Int = 0
    private var _scanSimilarImagesLastAuthorityID: String?
    private var _scanSimilarImagesLastThreshold: UInt32?
    private var _scanSimilarImagesLastMinSize: UInt64?
    private var _scanSimilarImagesLastCancelToken: CancellationToken?
    private var _scanSimilarImagesResult: Result<SimilarImageReview, Error> = .success(.empty)
    private var _similarKeeperResult: Result<SimilarImageReview, Error> = .success(.empty)
    private var _similarKeeperRequest: [String] = []
    private var _similarCleanupRequest: [String] = []
    var similarKeeperResult: Result<SimilarImageReview, Error> {
        get { withLock { _similarKeeperResult } }
        set { withLock { _similarKeeperResult = newValue } }
    }
    var similarKeeperRequest: [String] { withLock { _similarKeeperRequest } }
    var similarCleanupRequest: [String] { withLock { _similarCleanupRequest } }

    var scanSimilarImagesInvocations: Int { withLock { _scanSimilarImagesInvocations } }
    var scanSimilarImagesLastAuthorityID: String? { withLock { _scanSimilarImagesLastAuthorityID } }
    var scanSimilarImagesLastThreshold: UInt32? { withLock { _scanSimilarImagesLastThreshold } }
    var scanSimilarImagesLastMinSize: UInt64? { withLock { _scanSimilarImagesLastMinSize } }
    var scanSimilarImagesLastCancelToken: CancellationToken? { withLock { _scanSimilarImagesLastCancelToken } }
    var scanSimilarImagesResult: Result<SimilarImageReview, Error> {
        get { withLock { _scanSimilarImagesResult } }
        set { withLock { _scanSimilarImagesResult = newValue } }
    }

    #if DIRECT_DISTRIBUTION
    // MARK: - Shred confirmation capabilities

    private var _prepareShredInvocations = 0
    private var _prepareShredLastPaths: [String]?
    private var _prepareShredLastPasses: UInt8?
    private var _prepareShredResult: Result<String, Error> = .success("shred-token")
    private var _prepareShredBeforeReturn: (@Sendable () async -> Void)?
    private var _executeShredInvocations = 0
    private var _executeShredLastToken: String?
    private var _executeShredResult: Result<FfiShredResult, Error> = .success(.empty)
    private var _revokeShredInvocations = 0
    private var _revokeShredLastToken: String?

    var prepareShredInvocations: Int { withLock { _prepareShredInvocations } }
    var prepareShredLastPaths: [String]? { withLock { _prepareShredLastPaths } }
    var prepareShredLastPasses: UInt8? { withLock { _prepareShredLastPasses } }
    var prepareShredResult: Result<String, Error> {
        get { withLock { _prepareShredResult } }
        set { withLock { _prepareShredResult = newValue } }
    }
    var prepareShredBeforeReturn: (@Sendable () async -> Void)? {
        get { withLock { _prepareShredBeforeReturn } }
        set { withLock { _prepareShredBeforeReturn = newValue } }
    }
    var executeShredInvocations: Int { withLock { _executeShredInvocations } }
    var executeShredLastToken: String? { withLock { _executeShredLastToken } }
    var executeShredResult: Result<FfiShredResult, Error> {
        get { withLock { _executeShredResult } }
        set { withLock { _executeShredResult = newValue } }
    }
    var revokeShredInvocations: Int { withLock { _revokeShredInvocations } }
    var revokeShredLastToken: String? { withLock { _revokeShredLastToken } }
    #endif

    // MARK: - analyzeDisk (throws)

    private var _analyzeDiskInvocations: Int = 0
    private var _analyzeDiskLastPath: String?
    private var _analyzeDiskLastSourceReviewID: String?
    private var _analyzeDiskLastMaxDepth: UInt8?
    private var _analyzeDiskProgressEvents: [FfiProgressInfo] = []
    private var _controlledAnalyzeDiskQueue: [ControlledStorageAnalyzeOperation] = []
    /// Stack of canned results so a sequence of drill-down /
    /// breadcrumb-back navigations can each see a different result
    /// without the test having to swap the result between calls.
    /// Falls back to `.empty` once the stack is drained.
    private var _analyzeDiskResultQueue: [Result<FfiDiskAnalysisResult, Error>] = []

    var analyzeDiskInvocations: Int { withLock { _analyzeDiskInvocations } }
    var analyzeDiskLastPath: String? { withLock { _analyzeDiskLastPath } }
    var analyzeDiskLastSourceReviewID: String? { withLock { _analyzeDiskLastSourceReviewID } }
    var analyzeDiskLastMaxDepth: UInt8? { withLock { _analyzeDiskLastMaxDepth } }
    var analyzeDiskProgressEvents: [FfiProgressInfo] {
        get { withLock { _analyzeDiskProgressEvents } }
        set { withLock { _analyzeDiskProgressEvents = newValue } }
    }

    /// Set the next single result. For multi-call sequences, use
    /// ``enqueueAnalyzeDisk(result:)`` instead.
    var analyzeDiskResult: Result<FfiDiskAnalysisResult, Error> {
        get { withLock { _analyzeDiskResultQueue.first ?? .success(.empty) } }
        set { withLock { _analyzeDiskResultQueue = [newValue] } }
    }

    func enqueueAnalyzeDisk(result: Result<FfiDiskAnalysisResult, Error>) {
        withLock { _analyzeDiskResultQueue.append(result) }
    }

    @discardableResult
    func enqueueControlledAnalyzeDisk() -> ControlledStorageAnalyzeOperation {
        let operation = ControlledStorageAnalyzeOperation()
        withLock { _controlledAnalyzeDiskQueue.append(operation) }
        return operation
    }

    // MARK: - typed Storage actions, exclusions, and cleanup

    private var _storageItemActionInvocations = 0
    private var _storageItemActionLastAuthorityID: String?
    private var _storageItemActionLastReviewID: String?
    private var _storageItemActionLastNodeID: String?
    private var _storageItemActionLastAction: FfiStorageItemAction?
    private var _storageItemActionValidatedPath: String?
    private var _storageItemActionCallbackDispatchCount = 1
    private var _storageItemActionCallbackResults: [Bool] = []
    private var _storageItemActionResult = FfiStorageItemActionResult(
        terminal: .dispatched,
        reason: .notApplicable
    )
    private var _storageExcludeInvocations = 0
    private var _storageExcludeLastAuthorityID: String?
    private var _storageExcludeLastReviewID: String?
    private var _storageExcludeLastNodeID: String?
    private var _storageExclusionResult = FfiStorageExclusion(
        exclusionId: String(repeating: "ee", count: 24),
        safeLabel: "Selected Item"
    )
    private var _storageExclusionsInvocations = 0
    private var _storageExclusionsLastAuthorityID: String?
    private var _storageExclusionsResult: [FfiStorageExclusion] = []
    private var _storageRevokeInvocations = 0
    private var _storageRevokeLastExclusionID: String?
    private var _storageRevokeResult = true
    private var _controlledStorageRevokeQueue: [ControlledStorageRevokeOperation] = []
    private var _storageCleanupInvocations = 0
    private var _storageCleanupLastAuthorityID: String?
    private var _storageCleanupLastReviewID: String?
    private var _storageCleanupLastCandidateIDs: [String]?
    private var _storageCleanupLastOptions: FfiCleanupOptions?
    private var _storageCleanupResult = FfiStorageCleanupResult(
        items: [],
        filesMoved: 0,
        bytesMoved: 0,
        terminal: .completed
    )
    private var _storageCleanupFailure: (any Error)?
    private var _controlledStorageCleanupQueue: [ControlledStorageCleanupOperation] = []

    var storageItemActionInvocations: Int { withLock { _storageItemActionInvocations } }
    var storageItemActionLastAuthorityID: String? { withLock { _storageItemActionLastAuthorityID } }
    var storageItemActionLastReviewID: String? { withLock { _storageItemActionLastReviewID } }
    var storageItemActionLastNodeID: String? { withLock { _storageItemActionLastNodeID } }
    var storageItemActionLastAction: FfiStorageItemAction? { withLock { _storageItemActionLastAction } }
    var storageItemActionValidatedPath: String? {
        get { withLock { _storageItemActionValidatedPath } }
        set { withLock { _storageItemActionValidatedPath = newValue } }
    }
    var storageItemActionCallbackDispatchCount: Int {
        get { withLock { _storageItemActionCallbackDispatchCount } }
        set { withLock { _storageItemActionCallbackDispatchCount = newValue } }
    }
    var storageItemActionCallbackResults: [Bool] {
        withLock { _storageItemActionCallbackResults }
    }
    var storageItemActionResult: FfiStorageItemActionResult {
        get { withLock { _storageItemActionResult } }
        set { withLock { _storageItemActionResult = newValue } }
    }
    var storageExcludeInvocations: Int { withLock { _storageExcludeInvocations } }
    var storageExcludeLastAuthorityID: String? { withLock { _storageExcludeLastAuthorityID } }
    var storageExcludeLastReviewID: String? { withLock { _storageExcludeLastReviewID } }
    var storageExcludeLastNodeID: String? { withLock { _storageExcludeLastNodeID } }
    var storageExclusionResult: FfiStorageExclusion {
        get { withLock { _storageExclusionResult } }
        set { withLock { _storageExclusionResult = newValue } }
    }
    var storageExclusionsInvocations: Int { withLock { _storageExclusionsInvocations } }
    var storageExclusionsLastAuthorityID: String? { withLock { _storageExclusionsLastAuthorityID } }
    var storageExclusionsResult: [FfiStorageExclusion] {
        get { withLock { _storageExclusionsResult } }
        set { withLock { _storageExclusionsResult = newValue } }
    }
    var storageRevokeInvocations: Int { withLock { _storageRevokeInvocations } }
    var storageRevokeLastExclusionID: String? { withLock { _storageRevokeLastExclusionID } }
    var storageRevokeResult: Bool {
        get { withLock { _storageRevokeResult } }
        set { withLock { _storageRevokeResult = newValue } }
    }
    @discardableResult
    func enqueueControlledStorageRevoke() -> ControlledStorageRevokeOperation {
        let operation = ControlledStorageRevokeOperation()
        withLock { _controlledStorageRevokeQueue.append(operation) }
        return operation
    }
    var storageCleanupInvocations: Int { withLock { _storageCleanupInvocations } }
    var storageCleanupLastAuthorityID: String? { withLock { _storageCleanupLastAuthorityID } }
    var storageCleanupLastReviewID: String? { withLock { _storageCleanupLastReviewID } }
    var storageCleanupLastCandidateIDs: [String]? { withLock { _storageCleanupLastCandidateIDs } }
    var storageCleanupLastOptions: FfiCleanupOptions? { withLock { _storageCleanupLastOptions } }
    var storageCleanupResult: FfiStorageCleanupResult {
        get { withLock { _storageCleanupResult } }
        set { withLock { _storageCleanupResult = newValue } }
    }
    var storageCleanupFailure: (any Error)? {
        get { withLock { _storageCleanupFailure } }
        set { withLock { _storageCleanupFailure = newValue } }
    }
    @discardableResult
    func enqueueControlledStorageCleanup() -> ControlledStorageCleanupOperation {
        let operation = ControlledStorageCleanupOperation()
        withLock { _controlledStorageCleanupQueue.append(operation) }
        return operation
    }

    // MARK: - scanCloud (throws)

    private var _scanCloudInvocations: Int = 0
    private var _scanCloudResult: Result<FfiCloudScanResult, Error> = .success(.empty)

    var scanCloudInvocations: Int { withLock { _scanCloudInvocations } }
    var scanCloudResult: Result<FfiCloudScanResult, Error> {
        get { withLock { _scanCloudResult } }
        set { withLock { _scanCloudResult = newValue } }
    }

    // MARK: - evictIcloudFiles (non-throwing — failures inside result.errors)

    private var _evictIcloudFilesInvocations: Int = 0
    private var _evictIcloudFilesLastPaths: [String]?
    private var _evictIcloudFilesResult: FfiCloudEvictResult = .empty

    var evictIcloudFilesInvocations: Int { withLock { _evictIcloudFilesInvocations } }
    var evictIcloudFilesLastPaths: [String]? { withLock { _evictIcloudFilesLastPaths } }
    var evictIcloudFilesResult: FfiCloudEvictResult {
        get { withLock { _evictIcloudFilesResult } }
        set { withLock { _evictIcloudFilesResult = newValue } }
    }

    // MARK: - EmeraldServiceProtocol

    func getSystemInfo() async throws -> FfiSystemInfo {
        let result: Result<FfiSystemInfo, Error> = withLock {
            _systemInfoInvocations += 1
            return _systemInfoResult
        }
        return try result.get()
    }

    func getResourceConsumers(limit: UInt32) async -> FfiResourceConsumers {
        withLock {
            _resourceConsumersInvocations += 1
            _resourceConsumersLastLimit = limit
            return _resourceConsumersResult
        }
    }

    func getBatteryInfo() async throws -> FfiBatteryInfo {
        let result: Result<FfiBatteryInfo, Error> = withLock {
            _batteryInfoInvocations += 1
            return _batteryInfoResult
        }
        return try result.get()
    }

    func getNetworkStatus() async throws -> FfiNetworkStatus {
        let result: Result<FfiNetworkStatus, Error> = withLock {
            _networkStatusInvocations += 1
            return _networkStatusResult
        }
        return try result.get()
    }

    func getConnectedDevices() async throws -> FfiDevicesSummary {
        let result: Result<FfiDevicesSummary, Error> = withLock {
            _connectedDevicesInvocations += 1
            return _connectedDevicesResult
        }
        return try result.get()
    }

    func scanJunk(fullScan: Bool) async throws -> FfiScanResult {
        let result: Result<FfiScanResult, Error> = withLock {
            _scanJunkInvocations += 1
            _scanJunkLastFullScan = fullScan
            return _scanJunkResult
        }
        return try result.get()
    }

    #if DIRECT_DISTRIBUTION
    func executePerformanceTask(
        task: FfiPerformanceTask,
        cancelToken: CancellationToken
    ) async throws -> FfiPerformanceResult {
        let (result, before): (Result<FfiPerformanceResult, Error>, (@Sendable () async -> Void)?) = withLock {
            _executePerformanceTaskInvocations += 1
            _executePerformanceTaskLastTask = task
            _executePerformanceTaskLastCancelToken = cancelToken
            return (_executePerformanceTaskResult, _executePerformanceTaskBeforeReturn)
        }
        await before?()
        return try result.get()
    }
    #endif

    func getTopNetworkProcesses(limit: UInt32) async -> [FfiProcessNetworkUsage] {
        withLock {
            _topNetworkProcessesInvocations += 1
            _topNetworkProcessesLastLimit = limit
            return _topNetworkProcessesResult
        }
    }

    func getInterfaceTraffic() async -> [FfiNetworkTraffic] {
        withLock {
            _interfaceTrafficInvocations += 1
            if !_interfaceTrafficQueue.isEmpty {
                return _interfaceTrafficQueue.removeFirst()
            }
            return _interfaceTrafficResult
        }
    }

    func getTipsReport() async throws -> FfiTipsReport {
        let result: Result<FfiTipsReport, Error> = withLock {
            _tipsReportInvocations += 1
            return _tipsReportResult
        }
        return try result.get()
    }

    #if DIRECT_DISTRIBUTION
    func startRealtimeProtection() async throws {
        let err: Error? = withLock {
            _startRealtimeInvocations += 1
            return _startRealtimeError
        }
        if let err { throw err }
    }

    func stopRealtimeProtection() async {
        withLock {
            _stopRealtimeInvocations += 1
        }
    }

    func isRealtimeRunning() async -> Bool {
        withLock {
            _isRealtimeRunningInvocations += 1
            return _isRealtimeRunningResult
        }
    }

    func getRealtimeStats() async -> FfiRealtimeStats {
        withLock {
            _realtimeStatsInvocations += 1
            return _realtimeStatsResult
        }
    }

    func getRealtimeEventPage(cursor: String?, limit: UInt16) async -> FfiRealtimeEventPage {
        withLock {
            _realtimeEventsInvocations += 1
            _realtimeEventsLastCount = limit
            return FfiRealtimeEventPage(
                status: _realtimeStatsResult,
                events: _realtimeEventsResult,
                nextCursor: _realtimeEventsNextCursor,
                hasMore: false
            )
        }
    }

    func clearRealtimeEvents(throughCursor: String) async -> FfiRealtimeClearResult {
        withLock {
            _clearRealtimeEventsInvocations += 1
            _clearRealtimeEventsLastCursor = throughCursor
            _realtimeEventsResult = []
            return FfiRealtimeClearResult(
                status: _realtimeStatsResult,
                clearedEvents: 1
            )
        }
    }
    #endif

    func scanThreatsSelectedRoot(
        authorityId: String,
        depth: FfiScanDepth,
        cancelToken: CancellationToken
    ) async throws -> FfiProtectionResult {
        let (result, handler) = withLock {
            _scanThreatsInvocations += 1
            _scanThreatsLastAuthorityID = authorityId
            _scanThreatsLastDepth = depth
            return (_scanThreatsResult, _scanThreatsHandler)
        }
        if let handler { return try await handler(cancelToken) }
        return try result.get()
    }

    func handleThreatSelectedRoot(
        authorityId: String,
        findingId: String,
        action: FfiQuarantineAction
    ) async -> FfiQuarantineResult {
        let (result, handler) = withLock {
            _handleThreatInvocations += 1
            _handleThreatLastAction = action
            _handleThreatLastFindingId = findingId
            return (_handleThreatResult, _handleThreatHandler)
        }
        if let handler { return await handler() }
        return result
    }

    func describeThreatFindingsSelectedRoot(
        authorityId: String,
        findingIds: [String]
    ) async throws -> [FfiProtectionItemDisplay] {
        try await describeThreatFindings(grantID: authorityId, findingIDs: findingIds)
    }

    func scan(
        grantID: String,
        depth: FfiScanDepth,
        cancelToken: CancellationToken
    ) async throws -> FfiProtectionResult {
        withLock { _scanThreatsLastGrantID = grantID }
        return try await scanThreatsSelectedRoot(
            authorityId: "mock-authority",
            depth: depth,
            cancelToken: cancelToken
        )
    }

    func quarantine(grantID: String, findingID: String) async -> FfiQuarantineResult {
        withLock { _handleThreatLastGrantID = grantID }
        return await handleThreatSelectedRoot(
            authorityId: "mock-authority",
            findingId: findingID,
            action: .quarantine
        )
    }

    func revokeThreatRemediationPreviews(findingIDs: [String]) async -> UInt64 {
        await revokeThreatRemediationPreviews(findingIds: findingIDs)
    }

    func describeThreatFindings(
        grantID: String,
        findingIDs: [String]
    ) async throws -> [FfiProtectionItemDisplay] {
        let (result, handler) = withLock {
            _threatDisplaysLastGrantID = grantID
            _threatDisplaysLastFindingIDs = findingIDs
            return (_threatDisplaysResult, _threatDisplaysHandler)
        }
        if let handler { return try await handler() }
        return try result.get()
    }

    func handleQuarantinedItem(
        itemID: String,
        action: FfiQuarantineReviewAction
    ) async -> FfiQuarantineReviewResult {
        await handleQuarantinedItem(itemId: itemID, action: action)
    }

    func revokeThreatRemediationPreviews(findingIds: [String]) async -> UInt64 {
        withLock {
            _revokeThreatRemediationInvocations += 1
            _revokeThreatRemediationLastFindingIds = findingIds
            return UInt64(findingIds.count)
        }
    }

    func listQuarantinedItems() async throws -> [FfiQuarantineItem] {
        let (result, handler) = withLock {
            _listQuarantinedItemsInvocations += 1
            return (_quarantinedItemsResult, _quarantinedItemsHandler)
        }
        if let handler { return try await handler() }
        return try result.get()
    }

    func describeQuarantinedItems(itemIds: [String]) async -> [FfiProtectionItemDisplay] {
        await describeQuarantinedItems(itemIDs: itemIds)
    }

    func describeQuarantinedItems(itemIDs: [String]) async -> [FfiProtectionItemDisplay] {
        withLock {
            _quarantinedItemDisplayLastIDs = itemIDs
            return _quarantinedItemDisplays
        }
    }

    func handleQuarantinedItem(
        itemId: String,
        action: FfiQuarantineReviewAction
    ) async -> FfiQuarantineReviewResult {
        let (result, operation): (FfiQuarantineReviewResult, ControlledQuarantineReviewOperation?) = withLock {
            _handleQuarantinedItemInvocations += 1
            _handleQuarantinedItemLastId = itemId
            _handleQuarantinedItemLastAction = action
            return (_quarantineReviewResult, controlledQuarantineReviewOperation)
        }
        await operation?.waitUntilReleased()
        return result
    }

    func scanBrowsers() async throws -> [FfiBrowserData] {
        let result: Result<[FfiBrowserData], Error> = withLock {
            _scanBrowsersInvocations += 1
            return _scanBrowsersResult
        }
        return try result.get()
    }

    func isBrowserRunningForClean(browser: FfiBrowser) async -> Bool {
        withLock {
            _isBrowserRunningInvocations += 1
            _isBrowserRunningQueriedBrowsers.append(browser)
            return _isBrowserRunningMap[browser] ?? false
        }
    }

    func cleanBrowserWithOptions(
        browser: FfiBrowser,
        opts: FfiPrivacyCleanOptions
    ) async throws -> FfiPrivacyCleanResult {
        let result: Result<FfiPrivacyCleanResult, Error> = withLock {
            _cleanBrowserInvocations += 1
            _cleanBrowserLastBrowser = browser
            _cleanBrowserLastOpts = opts
            return _cleanBrowserResult
        }
        return try result.get()
    }

    func listInstalledApps() async throws -> [FfiInstalledApp] {
        let (result, before): (Result<[FfiInstalledApp], Error>, (@Sendable () async -> Void)?) = withLock {
            _listInstalledAppsInvocations += 1
            return (_listInstalledAppsResult, _listInstalledAppsBeforeReturn)
        }
        await before?()
        return try result.get()
    }

    func scanApplicationInventory() async throws -> FfiApplicationInventoryResult {
        let (report, before) = withLock { (_inventoryReport, _listInstalledAppsBeforeReturn) }
        if let report {
            await before?()
            return report
        }
        // Existing inventory fixture hooks remain the deterministic test seam.
        return FfiApplicationInventoryResult(apps: try await listInstalledApps(),
                                             status: .completeWithinKnownRoots,
                                             coverage: [], owners: [], ownerHistoryState: .sessionOnly)
    }

    func unusedAppBundleIds() async throws -> [String] {
        let result: Result<[String], Error> = withLock {
            _unusedAppBundleIdsInvocations += 1
            return _unusedAppBundleIdsResult
        }
        return try result.get()
    }

    func classifyApps() async throws -> [FfiAppClassification] {
        let result: Result<[FfiAppClassification], Error> = withLock {
            _classifyAppsInvocations += 1
            return _classifyAppsResult
        }
        return try result.get()
    }

    func uninstallApp(previewToken: String, removeLeftovers: Bool) async throws -> FfiUninstallResult {
        let (result, before, inventoryId): (Result<FfiUninstallResult, Error>, (@Sendable () async -> Void)?, String?) = withLock {
            _uninstallAppInvocations += 1
            _uninstallAppLastBundleId = previewToken
            _uninstallAppLastRemoveLeftovers = removeLeftovers
            return (_uninstallAppResult, _uninstallAppBeforeReturn, _previewTokenInventory[previewToken])
        }
        await before?()
        var value = try result.get()
        if value.inventoryId.hasPrefix("fixture-") || value.inventoryId == "inventory-stub",
           let inventoryId {
            value.inventoryId = inventoryId
        }
        return value
    }

    func checkUpdatesCached(
        checkBrew: Bool,
        checkMas: Bool,
        checkSparkle: Bool
    ) async -> FfiUpdateCheckResult {
        let (result, before) = withLock {
            _checkUpdatesCachedInvocations += 1
            _checkUpdatesCachedLastBrew = checkBrew
            _checkUpdatesCachedLastMas = checkMas
            _checkUpdatesCachedLastSparkle = checkSparkle
            return (_checkUpdatesCachedResult, _checkUpdatesCachedBeforeReturn)
        }
        await before?()
        return result
    }

    func lastUpdateCheckTimestamp() async -> UInt64 {
        withLock {
            _lastUpdateCheckTimestampInvocations += 1
            return _lastUpdateCheckTimestampResult
        }
    }

    func updateSingleApp(updateId: String, updateSource: String) async -> FfiAppUpdateResult {
        let (result, before): (FfiAppUpdateResult, (@Sendable () async -> Void)?) = withLock {
            _updateSingleAppInvocations += 1
            _updateSingleAppLastName = updateId
            _updateSingleAppLastSource = updateSource
            return (_updateSingleAppResult, _updateSingleAppBeforeReturn)
        }
        await before?()
        return result
    }

    #if DIRECT_DISTRIBUTION
    func updateAllApps(updateIds: [String]) async -> FfiBatchUpdateResult {
        withLock {
            _updateAllAppsInvocations += 1
            _updateAllAppsLastIds = updateIds
            return _updateAllAppsResult
        }
    }
    #endif

    func handoffMacAppStore() async -> FfiAppUpdateResult {
        let (result, before): (FfiAppUpdateResult, (@Sendable () async -> Void)?) = withLock {
            _handoffMacAppStoreInvocations += 1
            return (_handoffMacAppStoreResult, _handoffMacAppStoreBeforeReturn)
        }
        await before?()
        return result
    }

    func handoffOsUpdate() async -> FfiAppUpdateResult {
        withLock {
            _handoffOsUpdateInvocations += 1
            return _handoffOsUpdateResult
        }
    }

    func previewUninstall(inventoryId: String) async throws -> FfiUninstallPreview {
        let result: Result<FfiUninstallPreview, Error> = withLock {
            _previewUninstallInvocations += 1
            _previewUninstallLastInventoryId = inventoryId
            // Per-bundle map wins over the default slot so bulk-summary
            // tests can stage distinct previews without juggling state.
            if let mapped = _previewUninstallMap[inventoryId] { return mapped }
            return _previewUninstallResult.map { preview in
                guard preview.bundleId == "com.stub" else { return preview }
                return FfiUninstallPreview(
                    capabilityToken: preview.capabilityToken + "-" + inventoryId,
                    inventoryId: inventoryId,
                    appName: preview.appName,
                    bundleId: inventoryId,
                    paths: preview.paths,
                    totalSize: preview.totalSize,
                    warnings: preview.warnings
                )
            }
        }
        let preview = try result.get()
        withLock { _previewTokenInventory[preview.capabilityToken] = inventoryId }
        return preview
    }

    func revokeAppLifecyclePreview(token: String) async -> Bool {
        withLock {
            _revokeAppLifecyclePreviewTokens.append(token)
            return true
        }
    }

    func uninstallBatch(
        previewTokens: [String],
        removeLeftovers: Bool
    ) async throws -> FfiBatchUninstallResult {
        let (result, before): (Result<FfiBatchUninstallResult, Error>, (@Sendable () async -> Void)?) = withLock {
            _uninstallBatchInvocations += 1
            _uninstallBatchLastBundleIds = previewTokens
            _uninstallBatchLastRemoveLeftovers = removeLeftovers
            return (_uninstallBatchResult, _uninstallBatchBeforeReturn)
        }
        await before?()
        return try result.get()
    }

    func findDuplicatesSelectedRoot(
        authorityId: String,
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> FfiDuplicateScanResult {
        let (result, before): (Result<FfiDuplicateScanResult, Error>, (@Sendable () async -> Void)?) = withLock {
            _findDuplicatesInvocations += 1
            _findDuplicatesLastAuthorityID = authorityId
            _findDuplicatesLastMinSizeBytes = minSizeBytes
            _findDuplicatesLastCancelToken = cancelToken
            return (_findDuplicatesResult, _findDuplicatesBeforeReturn)
        }
        await before?()
        return try result.get()
    }

    func cleanupDuplicatesSelectedRoot(
        authorityId: String,
        candidateIds: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        let result: Result<FfiCleanupResult, Error> = withLock {
            _cleanupDuplicatesInvocations += 1
            _cleanupDuplicatesLastAuthorityID = authorityId
            _cleanupDuplicatesLastCandidateIds = candidateIds
            _cleanupDuplicatesLastOptions = options
            return _cleanupResult
        }
        return try result.get()
    }

    func scan(
        grantID: String,
        minSizeBytes: UInt64,
        cancelToken: CancellationToken
    ) async throws -> FfiDuplicateScanResult {
        let (result, before): (Result<FfiDuplicateScanResult, Error>, (@Sendable () async -> Void)?) = withLock {
            _findDuplicatesInvocations += 1
            _findDuplicatesLastGrantID = grantID
            _findDuplicatesLastMinSizeBytes = minSizeBytes
            _findDuplicatesLastCancelToken = cancelToken
            return (_findDuplicatesResult, _findDuplicatesBeforeReturn)
        }
        await before?()
        return try result.get()
    }

    func chooseKeeper(grantID: String, candidateID: String) async throws -> FfiDuplicateGroup {
        try withLock {
            _chooseKeeperCandidateIDs.append(candidateID)
            return _chooseKeeperResult
        }.get()
    }

    func chooseDuplicateKeeperSelectedRoot(authorityId: String, candidateId: String) async throws -> FfiDuplicateGroup {
        try await chooseKeeper(grantID: authorityId, candidateID: candidateId)
    }

    func cleanup(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        let result: Result<FfiCleanupResult, Error> = withLock {
            _cleanupDuplicatesInvocations += 1
            _cleanupDuplicatesLastGrantID = grantID
            _cleanupDuplicatesLastCandidateIds = candidateIDs
            _cleanupDuplicatesLastOptions = options
            return _cleanupResult
        }
        return try result.get()
    }

    func cleanup(
        filePaths: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature
    ) async throws -> FfiCleanupResult {
        let result: Result<FfiCleanupResult, Error> = withLock {
            _cleanupInvocations += 1
            _cleanupLastFilePaths = filePaths
            _cleanupLastOptions = options
            _cleanupLastFeature = feature
            return _cleanupResult
        }
        return try result.get()
    }

    func deletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        withLock {
            _deletionPolicyLastFeature = feature
            return _deletionPolicyResult ?? Self.defaultDeletionPolicy(feature: feature)
        }
    }

    private static func defaultDeletionPolicy(feature: FfiFeature) -> FfiDeletionPolicy {
        let permanentOnly: [FfiDeletionMode] = [.permanentDelete]
        let permanentOrTrash: [FfiDeletionMode] = [.permanentDelete, .trash]
        switch feature {
        case .duplicatesClean:
            return FfiDeletionPolicy(
                defaultMode: .trash,
                allowedModes: [.trash],
                requiresExplicitSelection: true,
                requiresDestructiveConfirmation: true
            )
        case .similarImagesClean:
            return FfiDeletionPolicy(
                defaultMode: .permanentDelete,
                allowedModes: permanentOnly,
                requiresExplicitSelection: true,
                requiresDestructiveConfirmation: true
            )
        case .largeOldFilesClean, .spaceLensDelete:
            return FfiDeletionPolicy(
                defaultMode: .trash,
                allowedModes: [.trash, .permanentDelete],
                requiresExplicitSelection: true,
                requiresDestructiveConfirmation: true
            )
        case .downloadsClean, .screenshotsClean:
            return FfiDeletionPolicy(
                defaultMode: .trash,
                allowedModes: [.trash],
                requiresExplicitSelection: true,
                requiresDestructiveConfirmation: true
            )
        case .iosBackupsClean:
            return FfiDeletionPolicy(
                defaultMode: .permanentDelete,
                allowedModes: permanentOrTrash,
                requiresExplicitSelection: true,
                requiresDestructiveConfirmation: true
            )
        default:
            return FfiDeletionPolicy(
                defaultMode: .permanentDelete,
                allowedModes: permanentOnly,
                requiresExplicitSelection: false,
                requiresDestructiveConfirmation: true
            )
        }
    }

    func scanJunkWithProgress(
        fullScan: Bool,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiScanResult, Error>) {
        let stubResult: Result<FfiScanResult, Error> = withLock {
            _scanJunkProgressInvocations += 1
            _scanJunkProgressLastFullScan = fullScan
            return _scanJunkResult
        }
        let (stream, continuation) = AsyncStream.makeStream(of: FfiProgressInfo.self)
        continuation.finish()
        let task = Task<FfiScanResult, Error> {
            try stubResult.get()
        }
        return (stream, task)
    }

    func cleanupWithProgressStream(
        filePaths: [String],
        options: FfiCleanupOptions,
        feature: FfiFeature,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiCleanupResult, Error>) {
        let stubResult: Result<FfiCleanupResult, Error> = withLock {
            _cleanupProgressInvocations += 1
            _cleanupProgressLastFilePaths = filePaths
            _cleanupProgressLastOptions = options
            _cleanupLastFeature = feature
            return _cleanupResult
        }
        let (stream, continuation) = AsyncStream.makeStream(of: FfiProgressInfo.self)
        continuation.finish()
        let task = Task<FfiCleanupResult, Error> {
            try stubResult.get()
        }
        return (stream, task)
    }

    func scanMailAttachments(minSizeMb: UInt64) async throws -> FfiMailScanResult {
        let result: Result<FfiMailScanResult, Error> = withLock {
            _scanMailAttachmentsInvocations += 1
            _scanMailAttachmentsLastMinSizeMb = minSizeMb
            return _scanMailAttachmentsResult
        }
        return try result.get()
    }

    func scanTrash() async throws -> [FfiTrashBin] {
        let result: Result<[FfiTrashBin], Error> = withLock {
            _scanTrashInvocations += 1
            return _scanTrashResult
        }
        return try result.get()
    }

    func emptyTrash() async throws -> FfiCleanupResult {
        let result: Result<FfiCleanupResult, Error> = withLock {
            _emptyTrashInvocations += 1
            return _emptyTrashResult
        }
        return try result.get()
    }

    func scanScreenshotsSelectedRoot(
        authorityId: String, callback: FfiProgressCallback, cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview {
        let result = withLock {
            _scanScreenshotsAuthorityID = authorityId
            return _scanDownloadsResult
        }
        return try result.get()
    }

    func scanDownloadsSelectedRoot(
        authorityId: String,
        oldDays: UInt64,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview {
        let (result, progressEvents, delayNanos): (
            Result<FfiSelectedDownloadsReview, Error>, [FfiProgressInfo], UInt64
        ) = withLock {
            _scanDownloadsInvocations += 1
            _scanDownloadsLastAuthorityID = authorityId
            _scanDownloadsLastOldDays = oldDays
            _scanDownloadsCancelToken = cancelToken
            _scanDownloadsCallbacks.append(callback)
            return (_scanDownloadsResult, _scanDownloadsProgressEvents, _scanDownloadsDelayNanos)
        }
        progressEvents.forEach { callback.onProgress(progress: $0) }
        if delayNanos > 0 { try? await Task.sleep(nanoseconds: delayNanos) }
        return try result.get()
    }

    func scan(
        grantID: String,
        oldDays: UInt64,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiSelectedDownloadsReview {
        let (result, progressEvents, delayNanos): (
            Result<FfiSelectedDownloadsReview, Error>, [FfiProgressInfo], UInt64
        ) = withLock {
            _scanDownloadsInvocations += 1
            _scanDownloadsLastGrantID = grantID
            _scanDownloadsLastOldDays = oldDays
            _scanDownloadsCancelToken = cancelToken
            _scanDownloadsCallbacks.append(callback)
            return (_scanDownloadsResult, _scanDownloadsProgressEvents, _scanDownloadsDelayNanos)
        }
        progressEvents.forEach { callback.onProgress(progress: $0) }
        if delayNanos > 0 { try? await Task.sleep(nanoseconds: delayNanos) }
        return try result.get()
    }

    func cleanupDownloads(
        grantID: String,
        candidateIDs: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        try await cleanup(filePaths: candidateIDs, options: options, feature: .downloadsClean)
    }

    func scanDevJunk() async throws -> FfiDevJunkScanResult {
        let result: Result<FfiDevJunkScanResult, Error> = withLock {
            _scanDevJunkInvocations += 1
            return _scanDevJunkResult
        }
        return try result.get()
    }

    func cleanDevJunk(paths: [String], dryRun: Bool) async throws -> FfiDevJunkCleanResult {
        let result: Result<FfiDevJunkCleanResult, Error> = withLock {
            _cleanDevJunkInvocations += 1
            _cleanDevJunkLastPaths = paths
            _cleanDevJunkLastDryRun = dryRun
            return _cleanDevJunkResult
        }
        return try result.get()
    }

    func scanBrokenLoginItems() async throws -> FfiBrokenLoginItemsResult {
        let result: Result<FfiBrokenLoginItemsResult, Error> = withLock {
            _scanBrokenLoginItemsInvocations += 1
            return _scanBrokenLoginItemsResult
        }
        return try result.get()
    }

    func scanBrokenPreferences() async throws -> FfiBrokenPreferencesResult {
        let result: Result<FfiBrokenPreferencesResult, Error> = withLock {
            _scanBrokenPreferencesInvocations += 1
            return _scanBrokenPreferencesResult
        }
        return try result.get()
    }

    func cleanBrokenPreferences(paths: [String], dryRun: Bool) async throws -> FfiBrokenPreferencesCleanResult {
        let result: Result<FfiBrokenPreferencesCleanResult, Error> = withLock {
            _cleanBrokenPreferencesInvocations += 1
            _cleanBrokenPreferencesLastPaths = paths
            _cleanBrokenPreferencesLastDryRun = dryRun
            return _cleanBrokenPreferencesResult
        }
        return try result.get()
    }

    func scanIosBackups() async throws -> FfiIosBackupResult {
        let result: Result<FfiIosBackupResult, Error> = withLock {
            _scanIosBackupsInvocations += 1
            return _scanIosBackupsResult
        }
        return try result.get()
    }

    func scanScreenshots() async throws -> FfiScreenshotsResult {
        let result: Result<FfiScreenshotsResult, Error> = withLock {
            _scanScreenshotsInvocations += 1
            return _scanScreenshotsResult
        }
        return try result.get()
    }

    func scanInstallers() async throws -> FfiInstallersResult {
        let result: Result<FfiInstallersResult, Error> = withLock {
            _scanInstallersInvocations += 1
            return _scanInstallersResult
        }
        return try result.get()
    }

    func cleanInstallers(paths: [String], dryRun: Bool) async throws -> FfiInstallersCleanResult {
        let result: Result<FfiInstallersCleanResult, Error> = withLock {
            _cleanInstallersInvocations += 1
            _cleanInstallersLastPaths = paths
            _cleanInstallersLastDryRun = dryRun
            return _cleanInstallersResult
        }
        return try result.get()
    }

    #if DIRECT_DISTRIBUTION
    func scanUniversalBinaries() async throws -> FfiUniversalScanResult {
        let result: Result<FfiUniversalScanResult, Error> = withLock {
            _scanUniversalBinariesInvocations += 1
            return _scanUniversalBinariesResult
        }
        return try result.get()
    }

    func thinUniversalBinaries(paths: [String], dryRun: Bool) async throws -> FfiUniversalThinResult {
        let result: Result<FfiUniversalThinResult, Error> = withLock {
            _thinUniversalBinariesInvocations += 1
            _thinUniversalBinariesLastPaths = paths
            _thinUniversalBinariesLastDryRun = dryRun
            return _thinUniversalBinariesResult
        }
        return try result.get()
    }

    func scanSystemExtensions() async throws -> FfiSystemExtensionsResult {
        let result: Result<FfiSystemExtensionsResult, Error> = withLock {
            _scanSystemExtensionsInvocations += 1
            return _scanSystemExtensionsResult
        }
        return try result.get()
    }

    func deactivateSystemExtension(bundleId: String, dryRun: Bool) async throws -> FfiDeactivateResult {
        let result: Result<FfiDeactivateResult, Error> = withLock {
            _deactivateSystemExtensionInvocations += 1
            _deactivateSystemExtensionLastBundleId = bundleId
            _deactivateSystemExtensionLastDryRun = dryRun
            return _deactivateSystemExtensionResult
        }
        return try result.get()
    }
    #endif

    func malwareFeedStatus() async -> FfiRuleFeedStatus {
        if withLock({ _malwareFeedStatusYields }) {
            await Task.yield()
        }
        return withLock {
            _malwareFeedStatusInvocations += 1
            return _malwareFeedStatusValue
        }
    }

    func updateMalwareFeedDefault() async -> FfiFeedOperationResult {
        withLock {
            _updateMalwareFeedInvocations += 1
            return _updateMalwareFeedResult
        }
    }

    func clearMalwareFeed() async -> FfiFeedOperationResult {
        withLock {
            _clearMalwareFeedInvocations += 1
            return _clearMalwareFeedResult
        }
    }

    func scanActivityLog(days: UInt32) async throws -> [FfiActivityEvent] {
        let result: Result<[FfiActivityEvent], Error> = withLock {
            _scanActivityLogInvocations += 1
            _scanActivityLogLastDays = days
            return _scanActivityLogResult
        }
        return try result.get()
    }

    func clearActivityLog() async throws {
        let result: Result<Void, Error> = withLock {
            _clearActivityLogInvocations += 1
            return _clearActivityLogResult
        }
        return try result.get()
    }

    func scanPrivacyTraces() async throws -> FfiPrivacyTraceResult {
        let result: Result<FfiPrivacyTraceResult, Error> = withLock {
            _scanPrivacyTracesInvocations += 1
            return _scanPrivacyTracesResult
        }
        return try result.get()
    }

    func cleanPrivacyTraces(paths: [String], dryRun: Bool) async throws -> FfiPrivacyTraceCleanResult {
        let result: Result<FfiPrivacyTraceCleanResult, Error> = withLock {
            _cleanPrivacyTracesInvocations += 1
            _cleanPrivacyTracesLastPaths = paths
            _cleanPrivacyTracesLastDryRun = dryRun
            return _cleanPrivacyTracesResult
        }
        return try result.get()
    }

    #if DIRECT_DISTRIBUTION
    func scanAppReset(bundleId: String) async throws -> FfiAppResetPreview {
        let result: Result<FfiAppResetPreview, Error> = withLock {
            _scanAppResetInvocations += 1
            _scanAppResetLastBundleId = bundleId
            return _scanAppResetResult
        }
        return try result.get()
    }

    func executeAppReset(previewToken: String, categoryIds: [String], dryRun: Bool) async throws -> FfiAppResetResult {
        let (result, before): (Result<FfiAppResetResult, Error>, (@Sendable () async -> Void)?) = withLock {
            _executeAppResetInvocations += 1
            _executeAppResetLastBundleId = previewToken
            _executeAppResetLastCategoryIds = categoryIds
            _executeAppResetLastDryRun = dryRun
            return (_executeAppResetResult, _executeAppResetBeforeReturn)
        }
        await before?()
        return try result.get()
    }
    #endif

    private func recordedLargeFiles(minSizeBytes: UInt64, maxResults: UInt32) throws -> FfiLargeFileScanResult {
        let result: Result<FfiLargeFileScanResult, Error> = withLock {
            _scanLargeFilesInvocations += 1
            _scanLargeFilesLastMinSizeBytes = minSizeBytes
            _scanLargeFilesLastMaxResults = maxResults
            return _scanLargeFilesResult
        }
        return try result.get()
    }

    private func recordedOldFiles(minAgeDays: UInt64, maxResults: UInt32) throws -> FfiLargeFileScanResult {
        let result: Result<FfiLargeFileScanResult, Error> = withLock {
            _scanOldFilesInvocations += 1
            _scanOldFilesLastMinAgeDays = minAgeDays
            _scanOldFilesLastMaxResults = maxResults
            return _scanOldFilesResult
        }
        return try result.get()
    }

    private func recordedLargeOldFiles(minSizeBytes: UInt64, minAgeDays: UInt64) throws -> FfiLargeFileScanResult {
        let result: Result<FfiLargeFileScanResult, Error> = withLock {
            _scanLargeOldFilesInvocations += 1
            _scanLargeOldFilesLastMinSizeBytes = minSizeBytes
            _scanLargeOldFilesLastMinAgeDays = minAgeDays
            return _scanLargeOldFilesResult
        }
        return try result.get()
    }

    func scanLargeFilesSelectedRoot(authorityId: String, minSizeBytes: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try recordedLargeFiles(minSizeBytes: minSizeBytes, maxResults: maxResults)
    }

    func scanOldFilesSelectedRoot(authorityId: String, minAgeDays: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try recordedOldFiles(minAgeDays: minAgeDays, maxResults: maxResults)
    }

    func scanLargeOldFilesSelectedRoot(authorityId: String, minSizeBytes: UInt64, minAgeDays: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try recordedLargeOldFiles(minSizeBytes: minSizeBytes, minAgeDays: minAgeDays)
    }

    func scanLargeFiles(grantID: String, minSizeBytes: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try recordedLargeFiles(minSizeBytes: minSizeBytes, maxResults: maxResults)
    }

    func scanOldFiles(grantID: String, minAgeDays: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        try recordedOldFiles(minAgeDays: minAgeDays, maxResults: maxResults)
    }

    typealias SelectedLargeOldScanHandler = @Sendable (String, UInt64, UInt64, CancellationToken) async throws -> FfiLargeFileScanResult
    private var _selectedLargeOldScanHandler: SelectedLargeOldScanHandler?
    var selectedLargeOldScanHandler: SelectedLargeOldScanHandler? {
        get { withLock { _selectedLargeOldScanHandler } }
        set { withLock { _selectedLargeOldScanHandler = newValue } }
    }
    private var _selectedLargeOldLastGrantID: String?
    var selectedLargeOldLastGrantID: String? { withLock { _selectedLargeOldLastGrantID } }

    func scanLargeOldFiles(grantID: String, minSizeBytes: UInt64, minAgeDays: UInt64, maxResults: UInt32, cancelToken: CancellationToken) async throws -> FfiLargeFileScanResult {
        withLock { _selectedLargeOldLastGrantID = grantID }
        let result = try recordedLargeOldFiles(minSizeBytes: minSizeBytes, minAgeDays: minAgeDays)
        if let handler = selectedLargeOldScanHandler {
            return try await handler(grantID, minSizeBytes, minAgeDays, cancelToken)
        }
        return result
    }

    func scanSimilarImagesSelectedRoot(
        authorityId: String,
        threshold: UInt32,
        minSize: UInt64,
        cancelToken: CancellationToken
    ) async throws -> SimilarImageReview {
        let result: Result<SimilarImageReview, Error> = withLock {
            _scanSimilarImagesInvocations += 1
            _scanSimilarImagesLastAuthorityID = authorityId
            _scanSimilarImagesLastThreshold = threshold
            _scanSimilarImagesLastMinSize = minSize
            _scanSimilarImagesLastCancelToken = cancelToken
            return _scanSimilarImagesResult
        }
        return try result.get()
    }

    func chooseSimilarImageKeeperSelectedRoot(
        authorityId: String, expectedReviewId: String, candidateId: String
    ) async throws -> SimilarImageReview {
        let result = withLock {
            _similarKeeperRequest = [authorityId, expectedReviewId, candidateId]
            return _similarKeeperResult
        }
        return try result.get()
    }

    func cleanupSimilarImagesSelectedRoot(
        authorityId: String,
        expectedReviewId: String,
        candidateIds: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiCleanupResult {
        let result: Result<FfiCleanupResult, Error> = withLock {
            _similarCleanupRequest = [authorityId, expectedReviewId] + candidateIds
            _cleanupInvocations += 1
            _cleanupLastFilePaths = candidateIds
            _cleanupLastOptions = options
            _cleanupLastFeature = .similarImagesClean
            return _cleanupResult
        }
        return try result.get()
    }

    func similarImageThumbnailSelectedRoot(
        authorityId: String,
        candidateId: String,
        maxDimension: UInt32
    ) async throws -> Data {
        Data()
    }

    #if DIRECT_DISTRIBUTION
    func prepareShredFiles(paths: [String], passes: UInt8) async throws -> String {
        let (result, before): (Result<String, Error>, (@Sendable () async -> Void)?) = withLock {
            _prepareShredInvocations += 1
            _prepareShredLastPaths = paths
            _prepareShredLastPasses = passes
            return (_prepareShredResult, _prepareShredBeforeReturn)
        }
        await before?()
        return try result.get()
    }

    func executeShredFiles(token: String) async throws -> FfiShredResult {
        let result: Result<FfiShredResult, Error> = withLock {
            _executeShredInvocations += 1
            _executeShredLastToken = token
            return _executeShredResult
        }
        return try result.get()
    }

    func revokeShredFiles(token: String) async -> Bool {
        withLock {
            _revokeShredInvocations += 1
            _revokeShredLastToken = token
            return true
        }
    }
    #endif

    private func recordedDiskAnalysis(maxDepth: UInt8) throws -> FfiDiskAnalysisResult {
        let result: Result<FfiDiskAnalysisResult, Error> = withLock {
            _analyzeDiskInvocations += 1
            _analyzeDiskLastMaxDepth = maxDepth
            // Pop the head of the queue so successive calls see
            // successive results. Empty queue → fallback to .empty.
            if !_analyzeDiskResultQueue.isEmpty {
                return _analyzeDiskResultQueue.removeFirst()
            }
            return .success(.empty)
        }
        return try result.get()
    }

    func analyzeSelectedRoot(authorityId: String, nodeId: String?, maxDepth: UInt8, cancelToken: CancellationToken) async throws -> FfiDiskAnalysisResult {
        withLock { _analyzeDiskLastPath = nodeId ?? authorityId }
        return try recordedDiskAnalysis(maxDepth: maxDepth)
    }

    func analyzeSelectedRoot(
        authorityId: String,
        sourceReviewId: String?,
        nodeId: String?,
        maxDepth: UInt8,
        callback: FfiProgressCallback,
        cancelToken: CancellationToken
    ) async throws -> FfiDiskAnalysisResult {
        let progressEvents = withLock {
            _analyzeDiskLastPath = nodeId ?? authorityId
            _analyzeDiskLastSourceReviewID = sourceReviewId
            return _analyzeDiskProgressEvents
        }
        for progress in progressEvents {
            callback.onProgress(progress: progress)
        }
        return try recordedDiskAnalysis(maxDepth: maxDepth)
    }

    func analyze(grantID: String, nodeID: String?, maxDepth: UInt8, cancelToken: CancellationToken) async throws -> FfiDiskAnalysisResult {
        withLock { _analyzeDiskLastPath = nodeID ?? grantID }
        return try recordedDiskAnalysis(maxDepth: maxDepth)
    }

    func analyze(
        grantID: String,
        sourceReviewID: String?,
        nodeID: String?,
        maxDepth: UInt8,
        cancelToken: CancellationToken
    ) -> (stream: AsyncStream<FfiProgressInfo>, task: Task<FfiDiskAnalysisResult, Error>) {
        let controlled: ControlledStorageAnalyzeOperation? = withLock {
            guard !_controlledAnalyzeDiskQueue.isEmpty else { return nil }
            _analyzeDiskInvocations += 1
            _analyzeDiskLastPath = nodeID ?? grantID
            _analyzeDiskLastSourceReviewID = sourceReviewID
            _analyzeDiskLastMaxDepth = maxDepth
            return _controlledAnalyzeDiskQueue.removeFirst()
        }
        if let controlled {
            controlled.attach(cancelToken: cancelToken)
            return (controlled.progressStream, controlled.makeTask())
        }

        let (stream, tracker) = ProgressTracker.makeStream()
        let task = Task<FfiDiskAnalysisResult, Error> { [self] in
            defer { tracker.finish() }
            return try await analyzeSelectedRoot(
                authorityId: grantID,
                sourceReviewId: sourceReviewID,
                nodeId: nodeID,
                maxDepth: maxDepth,
                callback: tracker,
                cancelToken: cancelToken
            )
        }
        return (stream, task)
    }

    func dispatchSelectedStorageItemAction(
        authorityId: String,
        reviewId: String,
        nodeId: String,
        action: FfiStorageItemAction,
        callback: FfiStorageItemActionCallback
    ) async -> FfiStorageItemActionResult {
        let (result, validatedPath, callbackDispatchCount) = withLock {
            _storageItemActionInvocations += 1
            _storageItemActionLastAuthorityID = authorityId
            _storageItemActionLastReviewID = reviewId
            _storageItemActionLastNodeID = nodeId
            _storageItemActionLastAction = action
            _storageItemActionCallbackResults = []
            return (
                _storageItemActionResult,
                _storageItemActionValidatedPath,
                _storageItemActionCallbackDispatchCount
            )
        }
        if let validatedPath {
            let callbackResults = (0..<max(0, callbackDispatchCount)).map { _ in
                callback.dispatch(action: action, validatedPath: validatedPath)
            }
            withLock { _storageItemActionCallbackResults = callbackResults }
        }
        return result
    }

    func dispatchItemAction(
        grantID: String,
        reviewID: String,
        nodeID: String,
        action: FfiStorageItemAction
    ) async -> FfiStorageItemActionResult {
        withLock {
            _storageItemActionInvocations += 1
            _storageItemActionLastAuthorityID = grantID
            _storageItemActionLastReviewID = reviewID
            _storageItemActionLastNodeID = nodeID
            _storageItemActionLastAction = action
            return _storageItemActionResult
        }
    }

    private var _largeFileItemActionResult = FfiStorageItemActionResult(terminal: .dispatched, reason: .notApplicable)
    private var _largeFileItemActionLastGrantID: String?
    private var _largeFileItemActionLastCandidateID: String?
    private var _largeFileItemActionLastAction: FfiStorageItemAction?
    var largeFileItemActionResult: FfiStorageItemActionResult {
        get { withLock { _largeFileItemActionResult } }
        set { withLock { _largeFileItemActionResult = newValue } }
    }
    var largeFileItemActionLastGrantID: String? { withLock { _largeFileItemActionLastGrantID } }
    var largeFileItemActionLastCandidateID: String? { withLock { _largeFileItemActionLastCandidateID } }
    var largeFileItemActionLastAction: FfiStorageItemAction? { withLock { _largeFileItemActionLastAction } }

    func dispatchLargeFileItemAction(
        grantID: String,
        candidateID: String,
        action: FfiStorageItemAction
    ) async -> FfiStorageItemActionResult {
        withLock {
            _largeFileItemActionLastGrantID = grantID
            _largeFileItemActionLastCandidateID = candidateID
            _largeFileItemActionLastAction = action
            return _largeFileItemActionResult
        }
    }

    func dispatchLargeFileItemAction(
        authorityId: String,
        candidateId: String,
        action: FfiStorageItemAction,
        callback: FfiStorageItemActionCallback
    ) async -> FfiStorageItemActionResult {
        await dispatchLargeFileItemAction(grantID: authorityId, candidateID: candidateId, action: action)
    }

    private var _largeFileThumbnailImage: NSImage?
    private var _largeFileThumbnailRequests: [String] = []
    var largeFileThumbnailImage: NSImage? {
        get { withLock { _largeFileThumbnailImage } }
        set { withLock { _largeFileThumbnailImage = newValue } }
    }
    var largeFileThumbnailRequests: [String] { withLock { _largeFileThumbnailRequests } }

    func largeFileThumbnail(grantID: String, candidateID: String, cacheKey: String,
                            pointSize: CGFloat, scale: CGFloat) async -> NSImage? {
        withLock {
            _largeFileThumbnailRequests.append(candidateID)
            return _largeFileThumbnailImage
        }
    }

    private var _largeFileFolderActionResult = FfiStorageItemActionResult(terminal: .dispatched, reason: .notApplicable)
    private var _largeFileFolderActionLastGrantID: String?
    private var _largeFileFolderActionLastFolderID: String?
    var largeFileFolderActionResult: FfiStorageItemActionResult {
        get { withLock { _largeFileFolderActionResult } }
        set { withLock { _largeFileFolderActionResult = newValue } }
    }
    var largeFileFolderActionLastGrantID: String? { withLock { _largeFileFolderActionLastGrantID } }
    var largeFileFolderActionLastFolderID: String? { withLock { _largeFileFolderActionLastFolderID } }

    func revealLargeFileFolder(grantID: String, folderID: String) async -> FfiStorageItemActionResult {
        withLock {
            _largeFileFolderActionLastGrantID = grantID
            _largeFileFolderActionLastFolderID = folderID
            return _largeFileFolderActionResult
        }
    }

    func dispatchLargeFileFolderAction(
        authorityId: String,
        folderId: String,
        action: FfiStorageItemAction,
        callback: FfiStorageItemActionCallback
    ) async -> FfiStorageItemActionResult {
        await revealLargeFileFolder(grantID: authorityId, folderID: folderId)
    }

    // MARK: Exclusions

    private var _allExclusionsResult: Result<[FfiExclusion], Error> = .success([])
    private var _addExclusionResults: [String: Result<FfiExclusionAdd, Error>] = [:]
    private var _addExclusionPaths: [String] = []
    private var _exclusionStatesByGrant: [String: [FfiExclusionState]] = [:]
    private var _excludeLargeFileResult: Result<FfiExclusionAdd, Error> = .failure(EmeraldError.InternalError(msg: "unset"))
    private var _excludeLargeFileLast: (grantID: String, candidateID: String, folder: Bool)?
    var allExclusionsResult: Result<[FfiExclusion], Error> {
        get { withLock { _allExclusionsResult } }
        set { withLock { _allExclusionsResult = newValue } }
    }
    var addExclusionResults: [String: Result<FfiExclusionAdd, Error>] {
        get { withLock { _addExclusionResults } }
        set { withLock { _addExclusionResults = newValue } }
    }
    var addExclusionPaths: [String] { withLock { _addExclusionPaths } }
    var exclusionStatesByGrant: [String: [FfiExclusionState]] {
        get { withLock { _exclusionStatesByGrant } }
        set { withLock { _exclusionStatesByGrant = newValue } }
    }
    var excludeLargeFileResult: Result<FfiExclusionAdd, Error> {
        get { withLock { _excludeLargeFileResult } }
        set { withLock { _excludeLargeFileResult = newValue } }
    }
    var excludeLargeFileLast: (grantID: String, candidateID: String, folder: Bool)? { withLock { _excludeLargeFileLast } }

    func listAllExclusions() async throws -> [FfiExclusion] {
        try withLock { _allExclusionsResult }.get()
    }

    func addExclusionPath(path: String) async throws -> FfiExclusionAdd {
        let result = withLock { () -> Result<FfiExclusionAdd, Error> in
            _addExclusionPaths.append(path)
            return _addExclusionResults[path] ?? .failure(EmeraldError.InternalError(msg: "unset"))
        }
        return try result.get()
    }

    func excludeLargeFileCandidate(authorityId: String, candidateId: String, folder: Bool) async throws -> FfiExclusionAdd {
        try await excludeLargeFile(grantID: authorityId, candidateID: candidateId, folder: folder)
    }

    func exclusionStatesSelectedRoot(authorityId: String) async throws -> [FfiExclusionState] {
        try await exclusionStates(grantID: authorityId)
    }

    func excludeLargeFile(grantID: String, candidateID: String, folder: Bool) async throws -> FfiExclusionAdd {
        let result = withLock { () -> Result<FfiExclusionAdd, Error> in
            _excludeLargeFileLast = (grantID, candidateID, folder)
            return _excludeLargeFileResult
        }
        return try result.get()
    }

    func exclusionStates(grantID: String) async throws -> [FfiExclusionState] {
        withLock { _exclusionStatesByGrant[grantID] ?? [] }
    }

    func excludeSelectedStorageItem(
        authorityId: String,
        reviewId: String,
        nodeId: String
    ) async throws -> FfiStorageExclusion {
        withLock {
            _storageExcludeInvocations += 1
            _storageExcludeLastAuthorityID = authorityId
            _storageExcludeLastReviewID = reviewId
            _storageExcludeLastNodeID = nodeId
            return _storageExclusionResult
        }
    }

    func excludeItem(
        grantID: String,
        reviewID: String,
        nodeID: String
    ) async throws -> FfiStorageExclusion {
        try await excludeSelectedStorageItem(
            authorityId: grantID,
            reviewId: reviewID,
            nodeId: nodeID
        )
    }

    func listSelectedStorageExclusions(authorityId: String) async throws -> [FfiStorageExclusion] {
        withLock {
            _storageExclusionsInvocations += 1
            _storageExclusionsLastAuthorityID = authorityId
            return _storageExclusionsResult
        }
    }

    func listExclusions(grantID: String) async throws -> [FfiStorageExclusion] {
        try await listSelectedStorageExclusions(authorityId: grantID)
    }

    func revokeSelectedStorageExclusion(exclusionId: String) async -> Bool {
        let snapshot: (ControlledStorageRevokeOperation?, Bool) = withLock {
            _storageRevokeInvocations += 1
            _storageRevokeLastExclusionID = exclusionId
            let controlled = _controlledStorageRevokeQueue.isEmpty
                ? nil
                : _controlledStorageRevokeQueue.removeFirst()
            return (controlled, _storageRevokeResult)
        }
        await snapshot.0?.waitUntilReleased()
        return snapshot.1
    }

    func revokeExclusion(exclusionID: String) async -> Bool {
        await revokeSelectedStorageExclusion(exclusionId: exclusionID)
    }

    func cleanupSpaceLensSelection(
        authorityId: String,
        reviewId: String,
        candidateIds: [String],
        options: FfiCleanupOptions
    ) async throws -> FfiStorageCleanupResult {
        let snapshot: (
            ControlledStorageCleanupOperation?,
            Result<FfiStorageCleanupResult, any Error>
        ) = withLock {
            _storageCleanupInvocations += 1
            _storageCleanupLastAuthorityID = authorityId
            _storageCleanupLastReviewID = reviewId
            _storageCleanupLastCandidateIDs = candidateIds
            _storageCleanupLastOptions = options
            let controlled = _controlledStorageCleanupQueue.isEmpty
                ? nil
                : _controlledStorageCleanupQueue.removeFirst()
            let outcome: Result<FfiStorageCleanupResult, any Error> = if let failure = _storageCleanupFailure {
                .failure(failure)
            } else {
                .success(_storageCleanupResult)
            }
            return (controlled, outcome)
        }
        await snapshot.0?.waitUntilReleased()
        return try snapshot.1.get()
    }

    func cleanupSpaceLens(
        grantID: String,
        reviewID: String,
        candidateIDs: [String]
    ) async throws -> FfiStorageCleanupResult {
        try await cleanupSpaceLensSelection(
            authorityId: grantID,
            reviewId: reviewID,
            candidateIds: candidateIDs,
            options: FfiCleanupOptions(
                useTrash: true,
                secureDelete: false,
                force: false,
                dryRun: false
            )
        )
    }

    func cleanupSelectedStorage(authorityId: String, candidateIds: [String], options: FfiCleanupOptions, feature: FfiFeature) async throws -> FfiCleanupResult {
        try await cleanup(filePaths: candidateIds, options: options, feature: feature)
    }

    private var _selectedCleanupHandler: (@Sendable () async throws -> FfiCleanupResult)?
    var selectedCleanupHandler: (@Sendable () async throws -> FfiCleanupResult)? {
        get { withLock { _selectedCleanupHandler } }
        set { withLock { _selectedCleanupHandler = newValue } }
    }

    func cleanup(grantID: String, candidateIDs: [String], options: FfiCleanupOptions, feature: FfiFeature) async throws -> FfiCleanupResult {
        let result = try await cleanup(filePaths: candidateIDs, options: options, feature: feature)
        if let handler = selectedCleanupHandler { return try await handler() }
        return result
    }

    func scanCloud() async throws -> FfiCloudScanResult {
        let result: Result<FfiCloudScanResult, Error> = withLock {
            _scanCloudInvocations += 1
            return _scanCloudResult
        }
        return try result.get()
    }

    func evictIcloudFiles(paths: [String]) async -> FfiCloudEvictResult {
        return withLock {
            _evictIcloudFilesInvocations += 1
            _evictIcloudFilesLastPaths = paths
            return _evictIcloudFilesResult
        }
    }

    // MARK: - Locking helper

    private func withLock<T>(_ body: () -> T) -> T {
        lock.lock(); defer { lock.unlock() }
        return body()
    }
}

// MARK: - FFI test fixtures

extension MockEmeraldEngine {
    static func storageFixture() -> MockEmeraldEngine {
        let mock = MockEmeraldEngine()
        let document = FfiDiskUsageEntry(
            nodeId: String(repeating: "22", count: 24),
            displayName: "Report.pdf",
            locationLabel: "Selected Folder",
            size: 4_096,
            fileCount: 1,
            folderCount: 0,
            depth: 1,
            kind: .file,
            category: .documents,
            removable: true, sharedContent: nil
        )
        let video = FfiDiskUsageEntry(
            nodeId: String(repeating: "33", count: 24),
            displayName: "Movie.mov",
            locationLabel: "Selected Folder",
            size: 8_192,
            fileCount: 1,
            folderCount: 0,
            depth: 1,
            kind: .file,
            category: .video,
            removable: true, sharedContent: nil
        )
        mock.analyzeDiskResult = .success(FfiDiskAnalysisResult(
            currentNodeId: String(repeating: "44", count: 24),
            currentLabel: "Selected Folder",
            reviewId: String(repeating: "11", count: 24),
            entries: [document, video],
            totalSize: 12_288,
            totalFiles: 2,
            totalFolders: 0,
            categorySummaries: [
                FfiStorageCategorySummary(category: .documents, bytes: 4_096, fileCount: 1),
                FfiStorageCategorySummary(category: .video, bytes: 8_192, fileCount: 1),
            ],
            coverage: FfiStorageCoverage(
                terminal: .completed,
                issueReasons: [],
                reviewedEntries: 2,
                unavailableEntries: 0,
                skippedEntries: 0
            )
        ))
        return mock
    }
}

extension FfiSystemInfo {
    static let empty = FfiSystemInfo(
        cpuUsage: 0,
        cpuCount: 0,
        memoryTotal: 0,
        memoryUsed: 0,
        memoryAvailable: 0,
        swapTotal: 0,
        swapUsed: 0,
        diskTotal: 0,
        diskUsed: 0,
        diskAvailable: 0,
        batteryPercentage: nil,
        batteryCharging: nil,
        uptimeSeconds: 0,
        osName: "macOS",
        osVersion: "0.0",
        hostname: "test-host"
    )
}

extension FfiBatteryInfo {
    static let empty = FfiBatteryInfo(
        available: false,
        chargePercent: 0,
        isCharging: false,
        isPluggedIn: false,
        cycleCount: 0,
        maxCycleCount: 0,
        designCapacity: 0,
        maxCapacity: 0,
        healthPercent: nil,
        temperatureCelsius: nil,
        timeRemainingMinutes: nil,
        condition: "Unknown",
        healthRating: "Unknown"
    )
}

extension FfiNetworkStatus {
    static let empty = FfiNetworkStatus(
        interfaces: [],
        internetReachable: false,
        dnsServers: [],
        gateway: nil,
        qualityScore: 0,
        qualityRating: "Unknown"
    )
}

extension FfiDevicesSummary {
    static let empty = FfiDevicesSummary(
        devices: [],
        usbStorageCount: 0,
        usbPeripheralCount: 0,
        externalDiskCount: 0,
        diskImageCount: 0,
        totalExternalCapacity: 0,
        totalExternalUsed: 0
    )
}

extension FfiScanResult {
    static let empty = FfiScanResult(
        junkFiles: [],
        largeFiles: [],
        totalRecoverableSpace: 0,
        scanDurationSecs: 0
    )
}

extension FfiTipsReport {
    /// Healthy empty report — perfect score, no outstanding tips. Tests that
    /// need recommendations build a fresh report with `FfiTip` rows.
    static let empty = FfiTipsReport(tips: [], healthScore: 100)
}

#if DIRECT_DISTRIBUTION
extension FfiRealtimeStats {
    /// Idle realtime watcher snapshot — protection off, all counters
    /// at zero, no watched paths. Tests that exercise the running
    /// state should override individual fields rather than build a
    /// fresh struct each time.
    static let empty = FfiRealtimeStats(
        transport: .connected,
        lifecycle: .disabled,
        terminal: .notRequested,
        reasons: [.disabled],
        counters: nil,
        queuedEvents: 0,
        droppedEvents: 0
    )
}
#endif

extension FfiProtectionResult {
    /// Clean malware-scan result — zero threats, zero counters.
    /// Tests that need threats should build a fresh struct so the
    /// fixture stays self-documenting as the "no threats" baseline.
    static let empty = FfiProtectionResult(
        threats: [],
        filesScanned: 0,
        directoriesScanned: 0,
        scanDurationSecs: 0,
        status: .clean,
        terminal: .completed,
        issueReasons: []
    )
}

extension FfiQuarantineResult {
    /// Successful quarantine of a synthetic threat. Suitable for the
    /// "happy path" in `MalwareRemovalViewModel.performAction` tests
    /// where what matters is the success/failure split, not the
    /// specific quarantine path.
    static let empty = FfiQuarantineResult(
        findingId: "finding-stub",
        threatFamily: "stub",
        action: .quarantine,
        terminal: .completed,
        success: true,
        reason: nil
    )

}

extension FfiPrivacyCleanResult {
    /// Successful privacy clean of a synthetic browser. Tests that
    /// need a specific failure case (`status: .quitFailed` etc.)
    /// should build a fresh struct so the fixture stays the
    /// "happy path" baseline.
    static let empty = FfiPrivacyCleanResult(
        browserName: "stub",
        pathsDeleted: 0,
        bytesFreed: 0,
        errors: [],
        isSuccess: true,
        status: .cleaned,
        statusReason: nil
    )
}

extension FfiUninstallResult {
    /// Successful uninstall fixture — zero-byte placeholder. Tests
    /// that care about the freed-bytes display should build a
    /// fresh struct with realistic values.
    static let empty = FfiUninstallResult(
        inventoryId: "inventory-stub",
        appName: "stub",
        bytesFreed: 0,
        leftoversFound: 0,
        appBundleRemoved: true
    )
}

extension FfiUpdateCheckResult {
    /// "No updates available" fixture — zero updatable apps across all
    /// sources. Tests that need outdated apps should build a fresh
    /// struct so the fixture stays the "all up to date" baseline.
    static let empty = FfiUpdateCheckResult(
        updatableApps: [],
        totalChecked: 0,
        brewCaskOutdated: 0,
        masOutdated: 0,
        sparkleCapable: 0,
        osUpdateStatus: .unknown,
        osUpdateVersion: "",
        osUpdateRequiresRestart: false,
        scanDurationMs: 0
    )
}

extension FfiAppUpdateResult {
    /// Successful single-app update fixture. Tests that exercise the
    /// skipped/failed branches should build a fresh struct with the
    /// appropriate `outcome` prefix (`Skipped:` / `Failed:`).
    static let empty = FfiAppUpdateResult(
        updateId: "update-stub",
        name: "stub",
        updateSource: "Homebrew Cask",
        terminal: .success,
        reason: nil,
        outcome: "Success"
    )
}

extension FfiUninstallPreview {
    /// Empty dry-run preview — single bundle path, zero leftovers,
    /// zero size, no warnings. Tests that need leftovers / warnings
    /// should build a fresh struct so the fixture stays the
    /// "happy path" baseline.
    static let empty = FfiUninstallPreview(
        capabilityToken: "stub-uninstall-token",
        inventoryId: "inventory-stub",
        appName: "stub",
        bundleId: "com.stub",
        paths: ["/Applications/stub.app"],
        totalSize: 0,
        warnings: []
    )
}

extension FfiBatchUninstallResult {
    /// Successful empty batch — zero entries, all-zero counters. Tests
    /// that need partial-failure / partial-success cases should build
    /// a fresh struct so the fixture stays the "no-op" baseline.
    static let empty = FfiBatchUninstallResult(
        results: [],
        totalBytesFreed: 0,
        totalSucceeded: 0,
        totalFailed: 0
    )
}

// MARK: - Legacy fixture conveniences

// Generated production records deliberately require the new opaque IDs and
// typed truth fields. These overloads live only in the test target so older
// presentation-only fixtures stay concise without weakening production call
// sites or making a raw bundle ID an execution authority.
extension FfiInstalledApp {
    init(name: String, bundleId: String, path: String, version: String, size: UInt64, isAppStore: Bool) {
        self.init(
            inventoryId: bundleId,
            name: name,
            bundleId: bundleId,
            path: path,
            version: version,
            size: size,
            isAppStore: isAppStore
        )
    }
}

extension FfiUpdatableApp {
    init(
        name: String,
        bundleId: String,
        path: String,
        currentVersion: String,
        latestVersion: String,
        updateSource: String,
        availability: FfiUpdateAvailability
    ) {
        self.init(
            name: name,
            bundleId: bundleId,
            path: path,
            currentVersion: currentVersion,
            latestVersion: latestVersion,
            updateSource: updateSource,
            availability: availability,
            executionReady: true
        )
    }
}

extension FfiAppUpdateResult {
    init(
        name: String,
        updateSource: String,
        terminal: FfiUpdateTerminal,
        reason: FfiUpdateReason?,
        outcome: String
    ) {
        self.init(
            updateId: name,
            name: name,
            updateSource: updateSource,
            terminal: terminal,
            reason: reason,
            outcome: outcome
        )
    }
}

extension FfiUninstallPreview {
    init(
        capabilityToken: String,
        appName: String,
        bundleId: String,
        paths: [String],
        totalSize: UInt64,
        warnings: [String]
    ) {
        self.init(
            capabilityToken: capabilityToken,
            inventoryId: bundleId,
            appName: appName,
            bundleId: bundleId,
            paths: paths,
            totalSize: totalSize,
            warnings: warnings
        )
    }
}

extension FfiUninstallResult {
    init(appName: String, bytesFreed: UInt64, leftoversFound: UInt64) {
        self.init(
            inventoryId: "fixture-result-\(appName)",
            appName: appName,
            bytesFreed: bytesFreed,
            leftoversFound: leftoversFound,
            appBundleRemoved: true
        )
    }
}

extension FfiUninstallExecResult {
    init(
        appName: String,
        bundleId: String,
        bytesFreed: UInt64,
        succeededCount: UInt64,
        failedCount: UInt64,
        failedPaths: [String]
    ) {
        self.init(
            inventoryId: bundleId,
            appName: appName,
            bundleId: bundleId,
            bytesFreed: bytesFreed,
            succeededCount: succeededCount,
            failedCount: failedCount,
            failedPaths: failedPaths,
            appBundleRemoved: failedCount == 0 && succeededCount > 0,
            targetResults: []
        )
    }
}

extension FfiDuplicateScanResult {
    /// Empty duplicate-scan result — zero groups. Tests that need
    /// real groups should build a fresh struct so the fixture stays
    /// the "no duplicates" baseline.
    static let empty = FfiDuplicateScanResult(
        totalGroups: 0,
        totalWastedSpace: 0,
        totalLogicalWastedSpace: 0,
        totalReclaimableCapacity: 0,
        scanDurationMs: 0,
        metrics: .empty,
        groups: []
    )
}

#if DIRECT_DISTRIBUTION
extension FfiPerformanceResult {
    static let empty = FfiPerformanceResult(
        task: .freeUpMemory,
        taskName: "Free Up Memory",
        status: .completed,
        measurement: .unmeasured,
        message: "",
        beforeBytes: nil,
        afterBytes: nil,
        freedBytes: nil,
        steps: []
    )
}
#endif

extension FfiCleanupResult {
    /// Successful cleanup fixture — zero files / zero bytes. Tests
    /// that care about the freed-bytes display should build a
    /// fresh struct with realistic values.
    static let empty = FfiCleanupResult(
        filesDeleted: 0,
        bytesFreed: 0,
        errors: [],
        durationSecs: 0
    )
}

extension FfiMailScanResult {
    /// Empty mail-attachment scan — no attachments, zero size.
    /// Tests that need real attachments should build a fresh struct.
    static let empty = FfiMailScanResult(
        attachments: [],
        totalSize: 0
    )
}

extension FfiSelectedDownloadsReview {
    /// Empty selected-folder Downloads review.
    static let empty = FfiSelectedDownloadsReview(
        items: [],
        totalSize: 0,
        scannedCount: 0,
        skippedCount: 0,
        terminal: .completed,
        issueReasons: [],
        cleanupAvailable: true
    )
}

extension FfiLargeFileScanResult {
    init(files: [FfiLargeFile], totalSize: UInt64) {
        self.init(files: files, totalSize: totalSize, terminal: .completed, issueReasons: [])
    }

    /// Empty large/old file scan — zero files, zero bytes. Tests that
    /// need real files should build a fresh struct so the fixture
    /// stays the "no files" baseline.
    static let empty = FfiLargeFileScanResult(
        files: [],
        totalSize: 0,
        terminal: .completed,
        issueReasons: []
    )
}

extension SimilarImageReview {
    static var empty: SimilarImageReview {
        SimilarImageReview(reviewId: "empty-test-review", groups: [], result: .empty)
    }
}

extension FfiSimilarImagesResult {
    /// Empty similar-images scan — zero groups, zero scanned. Tests
    /// that need real groups should build a fresh struct so the
    /// fixture stays the "no near-duplicates" baseline.
    static let empty = FfiSimilarImagesResult(
        groups: [],
        totalImagesScanned: 0,
        totalImagesFailed: 0,
        totalFilesUnverified: 0,
        issues: [],
        fileLimit: 50_000,
        fileLimitReached: false,
        totalGroups: 0,
        totalSimilarImages: 0,
        totalRecoverableSize: 0,
        scanDurationMs: 0
    )
}

#if DIRECT_DISTRIBUTION
extension FfiShredResult {
    /// Successful shred fixture — zero files, zero errors. Tests that
    /// care about the per-error reporting path should build a fresh
    /// struct so the fixture stays the "happy path" baseline.
    static let empty = FfiShredResult(
        filesShredded: 0,
        errors: []
    )
}
#endif

extension FfiDiskAnalysisResult {
    init(entries: [FfiDiskUsageEntry], totalSize: UInt64, totalFiles: UInt64, totalFolders: UInt64) {
        self.init(
            currentNodeId: String(repeating: "44", count: 24),
            currentLabel: "Selected Folder",
            reviewId: String(repeating: "11", count: 24),
            entries: entries,
            totalSize: totalSize,
            totalFiles: totalFiles,
            totalFolders: totalFolders,
            categorySummaries: [],
            coverage: FfiStorageCoverage(
                terminal: .completed,
                issueReasons: [],
                reviewedEntries: UInt64(entries.count),
                unavailableEntries: 0,
                skippedEntries: 0
            )
        )
    }

    /// Empty disk-analysis fixture — zero entries, zero size. Tests
    /// that need real entries should build a fresh struct so the
    /// fixture stays the "no usage" baseline.
    static let empty = FfiDiskAnalysisResult(
        currentNodeId: String(repeating: "44", count: 24),
        currentLabel: "Selected Folder",
        reviewId: String(repeating: "11", count: 24),
        entries: [],
        totalSize: 0,
        totalFiles: 0,
        totalFolders: 0,
        categorySummaries: [],
        coverage: FfiStorageCoverage(
            terminal: .completed,
            issueReasons: [],
            reviewedEntries: 0,
            unavailableEntries: 0,
            skippedEntries: 0
        )
    )
}

extension FfiCloudScanResult {
    /// Empty cloud-scan fixture — no providers detected. Tests that
    /// need real providers should build a fresh struct so the
    /// fixture stays the "no cloud installed" baseline.
    static let empty = FfiCloudScanResult(
        providers: [],
        totalCloudSize: 0,
        totalEvictableSize: 0,
        totalLargeFiles: 0,
        totalOldFiles: 0,
        scanDurationMs: 0
    )
}

extension FfiCloudEvictResult {
    /// Successful eviction fixture — zero files, zero errors. Tests
    /// that care about the partial-success error reporting should
    /// build a fresh struct.
    static let empty = FfiCloudEvictResult(
        filesEvicted: 0,
        bytesFreed: 0,
        errors: [],
        durationMs: 0
    )
}

extension FfiDevJunkScanResult {
    /// Empty dev-junk scan — no cache locations found. Tests that need
    /// real items should build a fresh struct.
    static let empty = FfiDevJunkScanResult(
        items: [],
        totalSize: 0,
        categoryBreakdown: []
    )
}

extension FfiDevJunkCleanResult {
    /// Zero-reclaim cleanup fixture.
    static let empty = FfiDevJunkCleanResult(
        bytesFreed: 0,
        locationsCleaned: 0
    )
}

extension FfiBrokenLoginItemsResult {
    /// Empty broken-login-items scan — nothing orphaned.
    static let empty = FfiBrokenLoginItemsResult(
        items: [],
        totalScanned: 0
    )
}

extension FfiBrokenPreferencesResult {
    /// Empty broken-preferences scan — every plist valid.
    static let empty = FfiBrokenPreferencesResult(
        items: [],
        totalScanned: 0,
        totalSize: 0
    )
}

extension FfiBrokenPreferencesCleanResult {
    /// Zero-reclaim cleanup fixture.
    static let empty = FfiBrokenPreferencesCleanResult(
        bytesFreed: 0,
        itemsCleaned: 0
    )
}

extension FfiIosBackupResult {
    /// Empty iOS-backup scan — no device backups present.
    static let empty = FfiIosBackupResult(
        items: [],
        totalSize: 0
    )
}

extension FfiIosBackupCleanResult {
    /// Zero-reclaim cleanup fixture.
    static let empty = FfiIosBackupCleanResult(
        bytesFreed: 0,
        itemsCleaned: 0
    )
}

extension FfiScreenshotsResult {
    /// Empty screenshot scan — no captures present.
    static let empty = FfiScreenshotsResult(
        items: [],
        totalSize: 0
    )
}

extension FfiScreenshotsCleanResult {
    /// Zero-reclaim cleanup fixture.
    static let empty = FfiScreenshotsCleanResult(
        bytesFreed: 0,
        itemsCleaned: 0,
        errors: []
    )
}

extension FfiInstallersResult {
    /// Empty installer scan — no installers present.
    static let empty = FfiInstallersResult(
        items: [],
        totalSize: 0,
        reclaimableSize: 0
    )
}

extension FfiInstallersCleanResult {
    /// Zero-reclaim cleanup fixture.
    static let empty = FfiInstallersCleanResult(
        bytesFreed: 0,
        itemsCleaned: 0,
        errors: []
    )
}

#if DIRECT_DISTRIBUTION
extension FfiUniversalScanResult {
    /// Empty universal-binary scan — nothing thinnable found.
    static let empty = FfiUniversalScanResult(
        binaries: [],
        totalReclaimable: 0
    )
}

extension FfiUniversalThinResult {
    /// Zero-reclaim thinning fixture.
    static let empty = FfiUniversalThinResult(
        bytesReclaimed: 0,
        thinned: 0,
        errors: []
    )
}

extension FfiSystemExtensionsResult {
    /// Empty inventory — no system extensions installed.
    static let empty = FfiSystemExtensionsResult(extensions: [])
}
#endif

extension FfiRuleFeedStatus {
    /// Built-in rules active (no signed feed installed) — the default state.
    static let builtin = FfiRuleFeedStatus(
        terminal: .available,
        reason: .noIssue,
        source: .builtin,
        bundleVersion: nil,
        createdUnix: nil,
        ruleCount: 42,
        freshness: .builtin,
        emergencyDisabled: false,
        connectivity: .notChecked
    )
}

#if DIRECT_DISTRIBUTION
extension FfiDeactivateResult {
    /// No-op deactivation fixture.
    static let empty = FfiDeactivateResult(deactivated: 0, errors: [])
}
#endif

extension FfiPrivacyTraceResult {
    /// Empty privacy-traces scan — no traces present.
    static let empty = FfiPrivacyTraceResult(
        categories: [],
        totalSize: 0
    )
}

extension FfiPrivacyTraceCleanResult {
    /// Zero-reclaim cleanup fixture.
    static let empty = FfiPrivacyTraceCleanResult(
        bytesFreed: 0,
        itemsCleaned: 0
    )
}

#if DIRECT_DISTRIBUTION
extension FfiAppResetPreview {
    /// Empty app-reset preview — nothing resettable.
    static let empty = FfiAppResetPreview(
        capabilityToken: "stub-reset-token",
        appName: "",
        bundleId: "",
        categories: [],
        totalSize: 0,
        warnings: []
    )
}

extension FfiAppResetResult {
    /// Zero-reclaim reset fixture.
    static let empty = FfiAppResetResult(
        bytesFreed: 0,
        itemsCleaned: 0
    )
}
#endif
