import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

final class SelectedMailAccessServiceTests: XCTestCase {
    func testScopeStaysActiveForScanAndCleanupThrowAndBalancesInReverseOrder() async throws {
        let events = MailAccessEventRecorder()
        let engine = MailAccessEngine(events: events)
        engine.cleanupError = FileAccessError.identityChanged
        let service = LiveSelectedMailAccessService(store: MailFixedAccessStore(),
            resourceAccess: MailResourceAccess(events: events),
            registrar: MailAuthorityRegistrar(events: events), engine: engine)
        let (_, progress) = ProgressTracker.makeStream()
        defer { progress.finish() }
        _ = try await service.scan(grantID: "grant", scope: .library, minSizeMib: 10,
            callback: progress, cancelToken: CancellationToken())
        do {
            _ = try await service.cleanup(grantID: "grant", reviewID: "review", candidateIDs: ["opaque"],
                callback: progress, cancelToken: CancellationToken())
            XCTFail("Expected cleanup error")
        } catch { XCTAssertEqual(error as? FileAccessError, .identityChanged) }
        XCTAssertEqual(events.values, [
            "start", "register", "scan:library:10", "revoke", "stop",
            "start", "register", "cleanup:review:opaque", "revoke", "stop",
        ])
    }

    func testTaskCancellationBalancesAuthorityAndSecurityScope() async throws {
        let events = MailAccessEventRecorder()
        let engine = MailAccessEngine(events: events)
        engine.waitForCancellation = true
        let started = expectation(description: "Mail engine scan began")
        engine.onScan = { started.fulfill() }
        let service = LiveSelectedMailAccessService(store: MailFixedAccessStore(),
            resourceAccess: MailResourceAccess(events: events),
            registrar: MailAuthorityRegistrar(events: events), engine: engine)
        let (_, progress) = ProgressTracker.makeStream()
        defer { progress.finish() }
        let task = Task {
            try await service.scan(grantID: "grant", scope: .downloads, minSizeMib: 1,
                callback: progress, cancelToken: CancellationToken())
        }
        defer { task.cancel() }
        await fulfillment(of: [started], timeout: 2)
        task.cancel()
        do { _ = try await task.value; XCTFail("Expected cancellation") } catch is CancellationError {}
        XCTAssertEqual(events.values, ["start", "register", "scan:downloads:1", "revoke", "stop"])
    }

    func testReadOnlyRootCanScanButRejectsCleanupBeforeEngineMutation() async throws {
        let events = MailAccessEventRecorder()
        let engine = MailAccessEngine(events: events)
        let service = LiveSelectedMailAccessService(store: MailFixedAccessStore(),
            resourceAccess: MailResourceAccess(events: events),
            registrar: MailAuthorityRegistrar(events: events, isReadOnly: true), engine: engine)
        let (_, progress) = ProgressTracker.makeStream()
        defer { progress.finish() }
        _ = try await service.scan(grantID: "grant", scope: .downloads, minSizeMib: 1,
            callback: progress, cancelToken: CancellationToken())
        do {
            _ = try await service.cleanup(grantID: "grant", reviewID: "review", candidateIDs: ["opaque"],
                callback: progress, cancelToken: CancellationToken())
            XCTFail("Read-only scope must reject mutation")
        } catch { XCTAssertEqual(error as? FileAccessError, .readOnlyVolume) }
        XCTAssertEqual(events.values, [
            "start", "register", "scan:downloads:1", "revoke", "stop",
            "start", "register", "revoke", "stop",
        ])
    }
}

private final class MailAccessEventRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var events: [String] = []
    var values: [String] { lock.withLock { events } }
    func append(_ event: String) { lock.withLock { events.append(event) } }
}

private struct MailFixedAccessStore: PersistentFileAccessStore {
    private let url = URL(fileURLWithPath: "/tmp/Library", isDirectory: true)
    private var grant: FolderAccessGrant { FolderAccessGrant(id: "grant", displayName: "Library", state: .granted) }
    func saveBookmark(for url: URL) throws -> FolderAccessGrant { grant }
    func replaceBookmark(for grantID: String, with url: URL) throws -> FolderAccessGrant { grant }
    func resolveBookmark(for grantID: String) throws -> ResolvedFolderAccess {
        guard grantID == "grant" else { throw FileAccessError.grantNotFound }
        return ResolvedFolderAccess(grant: grant, url: url, wasRenewed: false)
    }
    func accessState(for grantID: String) -> AccessState { grantID == "grant" ? .granted : .notRequested }
    func listGrants() throws -> [FolderAccessGrant] { [grant] }
    func removeBookmark(for grantID: String) throws {}
}

private struct MailResourceAccess: SecurityScopedResourceAccessing {
    let events: MailAccessEventRecorder
    func startAccessing(_ url: URL) -> Bool { events.append("start"); return true }
    func stopAccessing(_ url: URL) { events.append("stop") }
}

private struct MailAuthorityRegistrar: SelectedRootAuthorityRegistering {
    let events: MailAccessEventRecorder
    var isReadOnly = false
    func registerSelectedRoot(scopedURL: URL) async throws -> SelectedRootAuthorityGrant {
        events.append("register")
        return SelectedRootAuthorityGrant(authorityID: "authority", safeLabel: "Library", isReadOnly: isReadOnly)
    }
    func revokeSelectedRoot(authorityID: String) { events.append("revoke") }
}

private final class MailAccessEngine: MailTaskService, @unchecked Sendable {
    let events: MailAccessEventRecorder
    var cleanupError: FileAccessError?
    var waitForCancellation = false
    var onScan: (() -> Void)?
    init(events: MailAccessEventRecorder) { self.events = events }

    func scanMailSelectedRoot(authorityId: String, scope: FfiMailScanScope, minSizeMib: UInt64,
                              callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSelectedMailReview {
        events.append("scan:\(scope == .library ? "library" : "downloads"):\(minSizeMib)")
        onScan?()
        if waitForCancellation { try await Task.sleep(for: .seconds(30)) }
        return FfiSelectedMailReview(reviewId: "review", items: [], totalSize: 0,
            coverage: FfiStorageCoverage(terminal: .completed, issueReasons: [], reviewedEntries: 0,
                unavailableEntries: 0, skippedEntries: 0), cleanupAvailable: true, locations: [])
    }

    func cleanupMailSelectedRoot(authorityId: String, reviewId: String, candidateIds: [String],
                                 callback: FfiProgressCallback, cancelToken: CancellationToken) async throws -> FfiSystemJunkCleanupResult {
        events.append("cleanup:\(reviewId):\(candidateIds.joined(separator: ","))")
        if let cleanupError { throw cleanupError }
        fatalError("Cleanup success is not exercised by this boundary test")
    }
}
