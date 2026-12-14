import Foundation
import EmeraldRustFFI

/// Bridges Rust FFI's callback-based progress reporting into Swift's `AsyncStream`.
///
/// Converts `FfiProgressCallback.onProgress()` invocations (fired from any thread
/// by the Rust engine) into a type-safe `AsyncStream<FfiProgressInfo>` suitable
/// for consumption by `@MainActor` SwiftUI views.
///
/// ## Thread Safety
///
/// `onProgress()` is called from the Rust engine's internal thread (not the main
/// thread or any Swift actor). The `AsyncStream.Continuation.yield` is thread-safe
/// by design, making this bridge safe for cross-thread communication.
///
/// ## Usage
///
/// ```swift
/// let (stream, tracker) = ProgressTracker.makeStream()
/// let cancelToken = CancellationToken()
///
/// // Start FFI operation on EmeraldBridge actor
/// let task = Task {
///     defer { tracker.finish() }
///     return try engine.scanJunkWithProgress(
///         fullScan: true,
///         callback: tracker,
///         cancelToken: cancelToken
///     )
/// }
///
/// // Consume progress on @MainActor
/// for await info in stream {
///     progress = info.percentage / 100.0
///     message = info.message
/// }
/// ```
final class ProgressTracker: FfiProgressCallback, @unchecked Sendable {

    private let continuation: AsyncStream<FfiProgressInfo>.Continuation

    init(continuation: AsyncStream<FfiProgressInfo>.Continuation) {
        self.continuation = continuation
    }

    // MARK: - FfiProgressCallback

    func onProgress(progress: FfiProgressInfo) {
        continuation.yield(progress)
    }

    /// Signal that the associated operation has completed.
    /// After calling this, the `AsyncStream` returned by ``makeStream()`` terminates.
    func finish() {
        continuation.finish()
    }

    // MARK: - Factory

    /// Create a paired `(stream, tracker)`.
    ///
    /// Pass the `tracker` as a `FfiProgressCallback` to any Rust FFI
    /// `*_with_progress` method. Iterate the `stream` asynchronously to
    /// receive `FfiProgressInfo` events.
    ///
    /// The stream uses `bufferingNewest(1)` policy — if the consumer is slower
    /// than the producer, intermediate values are dropped and only the latest
    /// progress is retained. This prevents memory pressure during high-frequency
    /// updates while ensuring the UI always reflects the most recent state.
    ///
    /// - Returns: Tuple of (progress stream, tracker callback).
    static func makeStream() -> (stream: AsyncStream<FfiProgressInfo>, tracker: ProgressTracker) {
        let (stream, continuation) = AsyncStream<FfiProgressInfo>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let tracker = ProgressTracker(continuation: continuation)
        return (stream, tracker)
    }
}
