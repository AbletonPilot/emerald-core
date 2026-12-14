import XCTest
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

/// Engine-interaction + path-safety + queue-lifecycle coverage for
/// ``ShredderViewModel``. Path-safety tests touch the file system
/// because `addFiles(from:)` calls `FileManager.fileExists`; we use
/// `NSTemporaryDirectory()` to stay sandbox-clean.
@MainActor
final class ShredderViewModelTests: XCTestCase {

    private var tempDir: URL!

    override func setUp() async throws {
        tempDir = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("shredder-vm-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(
            at: tempDir, withIntermediateDirectories: true
        )
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: tempDir)
    }

    // MARK: - SecurityLevel.passes contract
    //
    // Pin the exact user-selected pass count sent to the engine.

    func testSecurityLevel_passCounts_match() {
        XCTAssertEqual(ShredderViewModel.SecurityLevel.quick.passes,    1)
        XCTAssertEqual(ShredderViewModel.SecurityLevel.standard.passes, 3)
        XCTAssertEqual(ShredderViewModel.SecurityLevel.military.passes, 7)
        XCTAssertEqual(ShredderViewModel.SecurityLevel.paranoid.passes, 35)
    }

    func testDeletionMode_defaultsToPermanent() {
        let vm = ShredderViewModel(engine: MockEmeraldEngine())

        XCTAssertEqual(vm.deletionMode, .permanentDelete)
    }

    // MARK: - Path safety
    //
    // The deny-list is the load-bearing safety boundary for this
    // feature. If a system path slips through, secure-overwrite of
    // `/System` or `/usr` would brick the OS.

    func testIsShreddable_rejectsSystemPaths() {
        let denied = [
            "/System/Library/file",
            "/Library/Frameworks/lib",
            "/usr/local/bin/tool",
            "/bin/sh",
            "/sbin/launchd",
            "/private/var/log/system.log"
        ]
        for path in denied {
            let url = URL(fileURLWithPath: path)
            XCTAssertFalse(
                ShredderViewModel.isShreddable(url),
                "Path \(path) is on the system deny-list and MUST NOT be shreddable"
            )
        }
    }

    func testIsShreddable_rejectsAppBundles() throws {
        // `.app` is a directory by default, but we want the deny check
        // to fire even before the directory check — because the user
        // might somehow synthesise a regular file named `Foo.app`.
        let appURL = tempDir.appendingPathComponent("Demo.app")
        try FileManager.default.createDirectory(at: appURL, withIntermediateDirectories: true)
        XCTAssertFalse(
            ShredderViewModel.isShreddable(appURL),
            "An .app bundle MUST NOT be shreddable — the entire application would be destroyed in one click"
        )
    }

    func testIsShreddable_rejectsDirectories() throws {
        let dirURL = tempDir.appendingPathComponent("just-a-folder")
        try FileManager.default.createDirectory(at: dirURL, withIntermediateDirectories: true)
        XCTAssertFalse(
            ShredderViewModel.isShreddable(dirURL),
            "Directories MUST NOT be shreddable — the engine works on regular files only and recursively shredding a directory is a much bigger commitment than this UI promises"
        )
    }

    func testIsShreddable_acceptsRegularFile() throws {
        let fileURL = tempDir.appendingPathComponent("user-file.txt")
        try "regular file content".write(to: fileURL, atomically: true, encoding: .utf8)
        XCTAssertTrue(ShredderViewModel.isShreddable(fileURL))
    }

    func testIsShreddable_rejectsSymlinkPointingAtSystemPath() throws {
        // Even if the user creates a symlink in their home dir
        // pointing into /System, resolving it must hit the deny-list.
        let symlinkURL = tempDir.appendingPathComponent("trojan-link")
        try FileManager.default.createSymbolicLink(
            at: symlinkURL,
            withDestinationURL: URL(fileURLWithPath: "/System/Library/CoreServices")
        )
        XCTAssertFalse(
            ShredderViewModel.isShreddable(symlinkURL),
            "A user-controlled symlink pointing into a denied path MUST be rejected — otherwise users could bypass the deny-list trivially"
        )
    }

    // MARK: - addFiles

    func testAddFiles_acceptsValidFile_andTransitionsIdleToReady() throws {
        let vm = ShredderViewModel(engine: MockEmeraldEngine())
        let fileURL = tempDir.appendingPathComponent("a.txt")
        try "hello".write(to: fileURL, atomically: true, encoding: .utf8)

        let added = vm.addFiles(from: [fileURL])

        XCTAssertEqual(added, 1)
        XCTAssertEqual(vm.queuedFiles.count, 1)
        XCTAssertEqual(vm.flowState, .ready,
                       "Adding the first file must flip idle→ready so the user sees the security picker")
    }

    func testAddFiles_rejectsDeniedAndDuplicates() throws {
        let vm = ShredderViewModel(engine: MockEmeraldEngine())
        let valid = tempDir.appendingPathComponent("ok.txt")
        try "hello".write(to: valid, atomically: true, encoding: .utf8)
        let denied = URL(fileURLWithPath: "/System/Library/CoreServices/Finder.app")

        // First insertion: 1 valid + 1 denied → 1 added.
        let firstAdd = vm.addFiles(from: [valid, denied])
        XCTAssertEqual(firstAdd, 1)

        // Re-adding the same valid path: dedup prevents a second copy.
        let secondAdd = vm.addFiles(from: [valid])
        XCTAssertEqual(secondAdd, 0,
                       "Adding a path that's already queued must dedupe — otherwise the user shreds the same file twice and the second pass races against the unlinked file")
        XCTAssertEqual(vm.queuedFiles.count, 1)
    }

    func testRemoveFile_lastFile_returnsToIdle() throws {
        let vm = ShredderViewModel(engine: MockEmeraldEngine())
        let fileURL = tempDir.appendingPathComponent("only.txt")
        try "x".write(to: fileURL, atomically: true, encoding: .utf8)
        vm.addFiles(from: [fileURL])
        let queued = vm.queuedFiles[0]
        XCTAssertEqual(vm.flowState, .ready)

        vm.removeFile(queued)

        XCTAssertTrue(vm.queuedFiles.isEmpty)
        XCTAssertEqual(vm.flowState, .idle,
                       "Removing the last file must flip ready→idle — the security picker / shred bar would lie about the state otherwise")
    }

    func testClearAll_returnsToIdle() throws {
        let vm = ShredderViewModel(engine: MockEmeraldEngine())
        let f1 = tempDir.appendingPathComponent("a.txt")
        let f2 = tempDir.appendingPathComponent("b.txt")
        try "1".write(to: f1, atomically: true, encoding: .utf8)
        try "2".write(to: f2, atomically: true, encoding: .utf8)
        vm.addFiles(from: [f1, f2])

        vm.clearAll()

        XCTAssertTrue(vm.queuedFiles.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }

    // MARK: - executeShred

    func testExecuteShred_success_landsInCompletedAndForwardsPasses() async throws {
        let mock = MockEmeraldEngine()
        mock.executeShredResult = .success(FfiShredResult(filesShredded: 2, errors: []))
        let vm = ShredderViewModel(engine: mock)
        let f1 = tempDir.appendingPathComponent("a.txt")
        let f2 = tempDir.appendingPathComponent("b.txt")
        try "1".write(to: f1, atomically: true, encoding: .utf8)
        try "2".write(to: f2, atomically: true, encoding: .utf8)
        vm.addFiles(from: [f1, f2])
        vm.deletionMode = .secureDelete
        vm.securityLevel = .military

        await vm.requestShred()
        vm.executeShred()
        // Drain the launched task. Sleeping forever is wrong; loop on
        // flow-state transition so the test stays fast.
        for _ in 0..<200 {
            if case .completed = vm.flowState { break }
            try await Task.sleep(nanoseconds: 5_000_000)
        }

        if case let .completed(filesShredded, errors) = vm.flowState {
            XCTAssertEqual(filesShredded, 2)
            XCTAssertTrue(errors.isEmpty)
        } else {
            XCTFail("Expected .completed, got \(vm.flowState)")
        }
        XCTAssertEqual(mock.prepareShredInvocations, 1)
        XCTAssertEqual(mock.prepareShredLastPasses, 7)
        XCTAssertEqual(Set(mock.prepareShredLastPaths ?? []), [f1.path, f2.path])
        XCTAssertEqual(mock.executeShredInvocations, 1)
        XCTAssertEqual(mock.executeShredLastToken, "shred-token")
    }

    func testExecuteShred_permanentModeForwardsZeroPasses() async throws {
        let mock = MockEmeraldEngine()
        mock.executeShredResult = .success(FfiShredResult(filesShredded: 1, errors: []))
        let vm = ShredderViewModel(engine: mock)
        let file = tempDir.appendingPathComponent("permanent.txt")
        try "delete me".write(to: file, atomically: true, encoding: .utf8)
        vm.addFiles(from: [file])

        await vm.requestShred()
        vm.executeShred()
        for _ in 0..<200 {
            if case .completed = vm.flowState { break }
            try await Task.sleep(nanoseconds: 5_000_000)
        }

        XCTAssertEqual(mock.prepareShredLastPasses, 0)
    }

    func testExecuteShred_failure_landsInError() async throws {
        struct ShredFailure: LocalizedError {
            var errorDescription: String? { "stub-overwrite-denied" }
        }
        let mock = MockEmeraldEngine()
        mock.executeShredResult = .failure(ShredFailure())
        let vm = ShredderViewModel(engine: mock)
        let f = tempDir.appendingPathComponent("a.txt")
        try "x".write(to: f, atomically: true, encoding: .utf8)
        vm.addFiles(from: [f])

        await vm.requestShred()
        vm.executeShred()
        for _ in 0..<200 {
            if case .error = vm.flowState { break }
            try await Task.sleep(nanoseconds: 5_000_000)
        }

        if case let .error(message) = vm.flowState {
            XCTAssertEqual(message, "stub-overwrite-denied")
        } else {
            XCTFail("Expected .error, got \(vm.flowState)")
        }
    }

    // MARK: - cancelShred

    func testCancelShred_emptyQueue_landsInIdle() {
        let vm = ShredderViewModel(engine: MockEmeraldEngine())
        vm.flowState = .shredding

        vm.cancelShred()

        XCTAssertEqual(vm.flowState, .idle)
    }

    func testCancelShred_populatedQueue_landsInReady() throws {
        let vm = ShredderViewModel(engine: MockEmeraldEngine())
        let f = tempDir.appendingPathComponent("a.txt")
        try "x".write(to: f, atomically: true, encoding: .utf8)
        vm.addFiles(from: [f])
        vm.flowState = .shredding

        vm.cancelShred()

        XCTAssertEqual(vm.flowState, .ready,
                       "Cancelling a shred while files remain queued must return to .ready — flipping to .idle would discard the queue silently and force the user to re-add files")
    }

    // MARK: - restartFlow

    func testRestartFlow_clearsQueueAndReturnsToIdle() throws {
        let vm = ShredderViewModel(engine: MockEmeraldEngine())
        let f = tempDir.appendingPathComponent("a.txt")
        try "x".write(to: f, atomically: true, encoding: .utf8)
        vm.addFiles(from: [f])
        vm.flowState = .completed(filesShredded: 1, errors: [])

        vm.restartFlow()

        XCTAssertTrue(vm.queuedFiles.isEmpty)
        XCTAssertEqual(vm.flowState, .idle)
    }

    // MARK: - Confirmation routing

    func testRequestShred_opensConfirmationWithFrozenCapability() async throws {
        let mock = MockEmeraldEngine()
        let vm = ShredderViewModel(engine: mock)
        let file = tempDir.appendingPathComponent("confirm.txt")
        try "x".write(to: file, atomically: true, encoding: .utf8)
        vm.addFiles(from: [file])

        await vm.requestShred()

        XCTAssertTrue(vm.showConfirmation)
        XCTAssertEqual(vm.confirmationCount, 1)
        XCTAssertEqual(mock.prepareShredInvocations, 1)
    }

    func testConfirmationFreezesFilesModeAndPassesWhenLiveInputsChange() async throws {
        let mock = MockEmeraldEngine()
        let vm = ShredderViewModel(engine: mock)
        let approved = tempDir.appendingPathComponent("approved.txt")
        let later = tempDir.appendingPathComponent("later.txt")
        try "approved".write(to: approved, atomically: true, encoding: .utf8)
        try "later".write(to: later, atomically: true, encoding: .utf8)
        vm.addFiles(from: [approved])
        vm.deletionMode = .secureDelete
        vm.securityLevel = .military

        await vm.requestShred()
        vm.clearAll()
        vm.addFiles(from: [later])
        vm.deletionMode = .permanentDelete
        vm.securityLevel = .quick

        XCTAssertEqual(vm.confirmationCount, 1)
        XCTAssertEqual(vm.confirmationDeletionMode, .secureDelete)
        XCTAssertEqual(vm.confirmationPasses, 7)
        vm.executeShred()
        for _ in 0..<50 where mock.executeShredInvocations == 0 { await Task.yield() }

        XCTAssertEqual(mock.prepareShredLastPaths, [approved.path])
        XCTAssertEqual(mock.prepareShredLastPasses, 7)
        XCTAssertEqual(mock.executeShredLastToken, "shred-token")
        XCTAssertEqual(vm.operationDeletionMode, .secureDelete)
        XCTAssertEqual(vm.operationSecurityLevel, .military)
        XCTAssertEqual(vm.operationPasses, 7)
    }

    func testRequestSnapshotsSecurityLevelBeforePrepareAwait() async throws {
        let mock = MockEmeraldEngine()
        let vm = ShredderViewModel(engine: mock)
        let approved = tempDir.appendingPathComponent("snapshot-level.txt")
        try "approved".write(to: approved, atomically: true, encoding: .utf8)
        vm.addFiles(from: [approved])
        vm.deletionMode = .secureDelete
        vm.securityLevel = .military
        mock.prepareShredBeforeReturn = {
            await MainActor.run { vm.securityLevel = .quick }
        }

        await vm.requestShred()

        XCTAssertEqual(mock.prepareShredLastPasses, 7)
        XCTAssertEqual(vm.confirmationPasses, 7)
        XCTAssertEqual(vm.confirmationSecurityLevel, .military)
        vm.executeShred()
        for _ in 0..<50 where mock.executeShredInvocations == 0 { await Task.yield() }
        XCTAssertEqual(vm.operationSecurityLevel, .military)
        XCTAssertEqual(vm.operationPasses, 7)
    }

    func testClickAwayClearsSnapshotAndRevokesCapability() async throws {
        let mock = MockEmeraldEngine()
        let vm = ShredderViewModel(engine: mock)
        let file = tempDir.appendingPathComponent("dismissed.txt")
        try "x".write(to: file, atomically: true, encoding: .utf8)
        vm.addFiles(from: [file])
        await vm.requestShred()

        vm.confirmationPresentationChanged(false)
        for _ in 0..<50 where mock.revokeShredInvocations == 0 { await Task.yield() }

        XCTAssertEqual(vm.confirmationCount, 0)
        XCTAssertEqual(mock.revokeShredLastToken, "shred-token")
        vm.executeShred()
        XCTAssertEqual(mock.executeShredInvocations, 0)
    }

    // MARK: - APFS warning dismissal

    func testDismissAPFSWarning() {
        let vm = ShredderViewModel(engine: MockEmeraldEngine())
        XCTAssertTrue(vm.showAPFSWarning)

        vm.dismissAPFSWarning()

        XCTAssertFalse(vm.showAPFSWarning)
    }

    // MARK: - totalSize

    func testTotalSize_sumsQueuedFiles() throws {
        let vm = ShredderViewModel(engine: MockEmeraldEngine())
        let f1 = tempDir.appendingPathComponent("a.txt")
        let f2 = tempDir.appendingPathComponent("b.txt")
        try String(repeating: "a", count: 100).write(to: f1, atomically: true, encoding: .utf8)
        try String(repeating: "b", count: 50).write(to: f2, atomically: true, encoding: .utf8)
        vm.addFiles(from: [f1, f2])

        XCTAssertEqual(vm.totalSize, 150)
    }
}
