import XCTest
import SwiftUI
@preconcurrency import EmeraldRustFFI
@testable import EmeraldCore

// MARK: - §9.2 Round C-6 — sixth slice of the EmeraldCoreTests
// monolith split.
//
// Every class in this file used to live in
// `EmeraldCoreTests/EmeraldCoreTests.swift`. They share a coherent
// topic — Progress + Cancellation infrastructure: ProgressTracker
// FFI-callback-to-AsyncStream bridge, CancellationToken integration,
// FfiProgressInfo properties, CleanSummary progress fields, and the
// progress-aware FlowState transitions used by the scan-clean flows.
//
// Behaviour is unchanged. The only mechanical edits are wrapping
// the slice in this files imports and the section header above.

// MARK: - ProgressTrackerTests

/// Tests for ProgressTracker — the FFI callback-to-AsyncStream bridge (B3-07).
///
/// Verifies that Rust FFI's `FfiProgressCallback.onProgress()` invocations
/// are correctly bridged into Swift's `AsyncStream<FfiProgressInfo>` with
/// proper buffering, completion, and thread-safety guarantees.
final class ProgressTrackerTests: XCTestCase {

    func testMakeStreamReturnsPairedStreamAndTracker() {
        let (stream, tracker) = ProgressTracker.makeStream()
        XCTAssertNotNil(stream)
        XCTAssertNotNil(tracker)
    }

    func testOnProgressYieldsToStream() async {
        let (stream, tracker) = ProgressTracker.makeStream()
        let info = FfiProgressInfo(current: 50, total: 100, message: "Half done", percentage: 50.0)

        Task {
            tracker.onProgress(progress: info)
            tracker.finish()
        }

        var received: [FfiProgressInfo] = []
        for await value in stream {
            received.append(value)
        }

        XCTAssertEqual(received.count, 1)
        XCTAssertEqual(received[0].current, 50)
        XCTAssertEqual(received[0].total, 100)
        XCTAssertEqual(received[0].message, "Half done")
        XCTAssertEqual(received[0].percentage, 50.0)
    }

    func testFinishTerminatesStreamImmediately() async {
        let (stream, tracker) = ProgressTracker.makeStream()
        tracker.finish()

        var count = 0
        for await _ in stream {
            count += 1
        }
        XCTAssertEqual(count, 0, "Stream should be empty after immediate finish")
    }

    func testMultipleProgressUpdatesWithDelays() async {
        let (stream, tracker) = ProgressTracker.makeStream()

        Task {
            tracker.onProgress(progress: FfiProgressInfo(current: 0, total: 100, message: "Start", percentage: 0.0))
            try? await Task.sleep(nanoseconds: 10_000_000) // 10ms
            tracker.onProgress(progress: FfiProgressInfo(current: 50, total: 100, message: "Middle", percentage: 50.0))
            try? await Task.sleep(nanoseconds: 10_000_000)
            tracker.onProgress(progress: FfiProgressInfo(current: 100, total: 100, message: "Done", percentage: 100.0))
            tracker.finish()
        }

        var received: [FfiProgressInfo] = []
        for await value in stream {
            received.append(value)
        }

        XCTAssertGreaterThanOrEqual(received.count, 1, "Should receive at least one progress update")
        XCTAssertLessThanOrEqual(received.last!.percentage, 100.0)
    }

    func testProgressPercentageToUIConversion() {
        // FfiProgressInfo.percentage is 0-100, UI progress is 0.0-1.0
        let info = FfiProgressInfo(current: 75, total: 100, message: "Processing", percentage: 75.0)
        let uiProgress = info.percentage / 100.0
        XCTAssertEqual(uiProgress, 0.75, accuracy: 0.001)
    }

    func testProgressBoundaryValues() {
        let start = FfiProgressInfo(current: 0, total: 100, message: "Start", percentage: 0.0)
        let end = FfiProgressInfo(current: 100, total: 100, message: "Done", percentage: 100.0)
        XCTAssertEqual(start.percentage / 100.0, 0.0)
        XCTAssertEqual(end.percentage / 100.0, 1.0)
    }

    func testBufferingNewestPolicyUnderPressure() async {
        // With bufferingNewest(1), rapid-fire events should not cause memory pressure.
        let (stream, tracker) = ProgressTracker.makeStream()

        Task {
            for i in 0..<100 {
                tracker.onProgress(progress: FfiProgressInfo(
                    current: UInt64(i),
                    total: 100,
                    message: "Step \(i)",
                    percentage: Double(i)
                ))
            }
            tracker.finish()
        }

        var received: [FfiProgressInfo] = []
        for await value in stream {
            received.append(value)
        }

        // Due to bufferingNewest(1), we may get fewer than 100 values
        XCTAssertGreaterThanOrEqual(received.count, 1, "Should receive at least one value")
        XCTAssertLessThanOrEqual(received.count, 100, "Should not exceed produced count")
    }

    func testTrackerConformsFfiProgressCallback() {
        let (_, tracker) = ProgressTracker.makeStream()
        let callback: FfiProgressCallback = tracker
        XCTAssertNotNil(callback)
    }

    func testTrackerSendableAcrossTasks() {
        let (_, tracker) = ProgressTracker.makeStream()
        let expectation = XCTestExpectation(description: "Tracker used from detached task")

        Task.detached {
            tracker.onProgress(progress: FfiProgressInfo(
                current: 1, total: 1, message: "detached", percentage: 100.0
            ))
            tracker.finish()
            expectation.fulfill()
        }

        wait(for: [expectation], timeout: 2.0)
    }

    func testStreamCompletesAfterFinishWithPendingValue() async {
        let (stream, tracker) = ProgressTracker.makeStream()
        let info = FfiProgressInfo(current: 100, total: 100, message: "Final", percentage: 100.0)

        // Yield then immediately finish
        tracker.onProgress(progress: info)
        tracker.finish()

        var received: [FfiProgressInfo] = []
        for await value in stream {
            received.append(value)
        }

        XCTAssertEqual(received.count, 1)
        XCTAssertEqual(received[0].message, "Final")
    }
}

// MARK: - CancellationTokenIntegrationTests

/// Tests for CancellationToken — the Rust AtomicBool-based cooperative cancellation (B3-07).
///
/// Verifies the dual-cancellation pattern: Swift Task.cancel() + Rust
/// CancellationToken.cancel() used in ScanCleanFlowView for consistent
/// cleanup across both runtimes.
final class CancellationTokenIntegrationTests: XCTestCase {

    func testInitialStateNotCancelled() {
        let token = CancellationToken()
        XCTAssertFalse(token.isCancelled())
    }

    func testCancelSetsCancelledState() {
        let token = CancellationToken()
        token.cancel()
        XCTAssertTrue(token.isCancelled())
    }

    func testDoubleCancelIsIdempotent() {
        let token = CancellationToken()
        token.cancel()
        token.cancel()
        XCTAssertTrue(token.isCancelled(), "Double cancel should remain cancelled")
    }

    func testCancellationTokenCrossThread() {
        let token = CancellationToken()
        let expectation = XCTestExpectation(description: "Cross-thread cancellation")

        DispatchQueue.global().async {
            token.cancel()
            expectation.fulfill()
        }

        wait(for: [expectation], timeout: 2.0)
        XCTAssertTrue(token.isCancelled(), "Token should be cancelled from background thread")
    }

    func testDualCancellationPattern() async {
        // Test the pattern used in ScanCleanFlowView: both Swift Task and Rust CancellationToken
        let token = CancellationToken()
        var taskCancelled = false

        let task = Task {
            while !Task.isCancelled && !token.isCancelled() {
                try? await Task.sleep(nanoseconds: 1_000_000) // 1ms
            }
            taskCancelled = Task.isCancelled
        }

        // Cancel both (as ScanCleanFlowView does)
        task.cancel()
        token.cancel()

        // Wait for task to acknowledge
        await task.value

        XCTAssertTrue(token.isCancelled())
        XCTAssertTrue(taskCancelled)
    }

    func testMultipleTokensIndependent() {
        let token1 = CancellationToken()
        let token2 = CancellationToken()

        token1.cancel()

        XCTAssertTrue(token1.isCancelled())
        XCTAssertFalse(token2.isCancelled(), "Cancelling one token should not affect another")
    }
}

// MARK: - FfiProgressInfoPropertyTests

/// Tests for FfiProgressInfo struct properties and conformances (B3-07).
final class FfiProgressInfoPropertyTests: XCTestCase {

    func testProgressInfoEquality() {
        let a = FfiProgressInfo(current: 50, total: 100, message: "half", percentage: 50.0)
        let b = FfiProgressInfo(current: 50, total: 100, message: "half", percentage: 50.0)
        XCTAssertEqual(a, b)
    }

    func testProgressInfoInequality() {
        let a = FfiProgressInfo(current: 50, total: 100, message: "half", percentage: 50.0)
        let b = FfiProgressInfo(current: 75, total: 100, message: "three quarters", percentage: 75.0)
        XCTAssertNotEqual(a, b)
    }

    func testProgressInfoHashable() {
        let info = FfiProgressInfo(current: 50, total: 100, message: "half", percentage: 50.0)
        var set = Set<FfiProgressInfo>()
        set.insert(info)
        XCTAssertTrue(set.contains(info))
    }

    func testProgressInfoProperties() {
        let info = FfiProgressInfo(current: 42, total: 200, message: "Scanning junk files", percentage: 21.0)
        XCTAssertEqual(info.current, 42)
        XCTAssertEqual(info.total, 200)
        XCTAssertEqual(info.message, "Scanning junk files")
        XCTAssertEqual(info.percentage, 21.0)
    }

    func testProgressInfoZeroState() {
        let info = FfiProgressInfo(current: 0, total: 0, message: "", percentage: 0.0)
        XCTAssertEqual(info.current, 0)
        XCTAssertEqual(info.total, 0)
        XCTAssertEqual(info.message, "")
        XCTAssertEqual(info.percentage, 0.0)
    }

    func testProgressInfoFullState() {
        let info = FfiProgressInfo(current: 1000, total: 1000, message: "Complete", percentage: 100.0)
        XCTAssertEqual(info.current, info.total)
        XCTAssertEqual(info.percentage, 100.0)
    }

    func testProgressInfoMessageVariety() {
        // Verify various message strings from Rust FFI are preserved
        let messages = [
            "Scanning junk files...",
            "Processing results...",
            "Cleaning up temporary files...",
            "Operation cancelled by user",
            ""
        ]
        for msg in messages {
            let info = FfiProgressInfo(current: 0, total: 0, message: msg, percentage: 0.0)
            XCTAssertEqual(info.message, msg, "Message should be preserved: '\(msg)'")
        }
    }
}

// MARK: - CleanSummaryProgressTests

/// Tests for CleanSummary data model used in progress-enabled cleanup flows (B3-07).
final class CleanSummaryProgressTests: XCTestCase {

    func testCleanSummarySuccessNoErrors() {
        let summary = CleanSummary(
            filesDeleted: 42,
            bytesFreed: 1_073_741_824,
            durationSecs: 2.5,
            errors: []
        )
        XCTAssertTrue(summary.isSuccess)
        XCTAssertEqual(summary.filesDeleted, 42)
        XCTAssertEqual(summary.bytesFreed, 1_073_741_824)
        XCTAssertEqual(summary.durationSecs, 2.5, accuracy: 0.01)
    }

    func testCleanSummaryWithErrors() {
        let summary = CleanSummary(
            filesDeleted: 10,
            bytesFreed: 500_000,
            durationSecs: 1.0,
            errors: ["Permission denied: /System/file.txt"]
        )
        XCTAssertFalse(summary.isSuccess)
        XCTAssertEqual(summary.errors.count, 1)
    }

    func testCleanSummaryZeroResults() {
        let summary = CleanSummary(
            filesDeleted: 0,
            bytesFreed: 0,
            durationSecs: 0.0,
            errors: []
        )
        XCTAssertTrue(summary.isSuccess)
        XCTAssertEqual(summary.filesDeleted, 0)
        XCTAssertEqual(summary.bytesFreed, 0)
    }

    func testCleanSummaryLargeCleanup() {
        // Simulate cleaning 10GB+ of data
        let summary = CleanSummary(
            filesDeleted: 15_000,
            bytesFreed: 10_737_418_240, // 10 GB
            durationSecs: 45.7,
            errors: []
        )
        XCTAssertTrue(summary.isSuccess)
        XCTAssertEqual(summary.filesDeleted, 15_000)
        XCTAssertEqual(summary.bytesFreed, 10_737_418_240)
    }

    func testCleanSummaryMultipleErrors() {
        let summary = CleanSummary(
            filesDeleted: 5,
            bytesFreed: 1000,
            durationSecs: 0.1,
            errors: [
                "Permission denied: /usr/file1",
                "File not found: /tmp/file2",
                "I/O error: /var/file3"
            ]
        )
        XCTAssertFalse(summary.isSuccess)
        XCTAssertEqual(summary.errors.count, 3)
    }
}

// MARK: - FlowStateProgressTests

/// Tests for FlowState enum with progress tracking integration (B3-07).
final class FlowStateProgressTests: XCTestCase {

    // Use a typealias for readability
    typealias State = ScanCleanFlowView<String, Text>.FlowState

    func testAllFlowStatesExist() {
        let states: [State] = [.idle, .scanning, .reviewing, .cleaning, .completed, .error]
        XCTAssertEqual(states.count, 6)
    }

    func testFlowStateEquality() {
        let a: State = .scanning
        let b: State = .scanning
        XCTAssertEqual(a, b)
    }

    func testFlowStateInequality() {
        XCTAssertNotEqual(State.scanning, State.cleaning)
        XCTAssertNotEqual(State.idle, State.completed)
        XCTAssertNotEqual(State.reviewing, State.error)
    }

    func testIdleToScanningTransition() {
        let initial: State = .idle
        let scanning: State = .scanning
        XCTAssertNotEqual(initial, scanning)
    }

    func testProgressFlowSequence() {
        // Verify the expected state flow with progress:
        // idle → scanning → reviewing → cleaning → completed
        let flow: [State] = [.idle, .scanning, .reviewing, .cleaning, .completed]
        for i in 0..<flow.count - 1 {
            XCTAssertNotEqual(flow[i], flow[i + 1],
                "Adjacent states should differ: \(flow[i]) vs \(flow[i + 1])")
        }
    }

    func testErrorStateDistinctFromAll() {
        let nonErrorStates: [State] = [.idle, .scanning, .reviewing, .cleaning, .completed]
        for state in nonErrorStates {
            XCTAssertNotEqual(state, .error, "\(state) should not equal .error")
        }
    }
}

