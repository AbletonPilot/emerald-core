//! Progress reporting and cancellation support for FFI operations.
//!
//! ## Bounded progress forwarding
//!
//! [`BoundedProgressSender`] wraps a [`FfiProgressCallback`] behind a bounded
//! channel so that a slow Swift/Kotlin callback can never block the Rust worker
//! thread. When the channel is full the newest update is silently dropped;
//! the next call will deliver a more recent value.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use super::FfiFeature;

/// Cancellation token for long-running FFI operations.
/// Call `cancel()` from any thread to request cancellation.
#[derive(uniffi::Object)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

#[uniffi::export]
impl CancellationToken {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl CancellationToken {
    /// Return a clone of the inner shared flag.
    ///
    /// Crate-internal — lets non-FFI modules (e.g. `updater`) wire the
    /// same cancel flag into their own [`std::sync::atomic::AtomicBool`]
    /// -based cancel contract without depending on the UniFFI type.
    pub(crate) fn shared(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }
}

/// Progress info reported during long-running operations.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiProgressInfo {
    pub current: u64,
    pub total: u64,
    pub message: String,
    pub percentage: f64,
}

/// Callback trait for receiving progress updates from FFI operations.
/// Implement this in Swift/Kotlin to receive progress notifications.
#[uniffi::export(callback_interface)]
pub trait FfiProgressCallback: Send + Sync {
    fn on_progress(&self, progress: FfiProgressInfo);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSmartCareProgressStage {
    Validating,
    Executing,
    Completed,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSmartCareProgress {
    pub stage: FfiSmartCareProgressStage,
    pub feature: Option<FfiFeature>,
    pub completed_targets: u64,
    pub total_targets: u64,
    pub percentage: f64,
    pub message: String,
}

#[uniffi::export(callback_interface)]
pub trait FfiSmartCareProgressCallback: Send + Sync {
    fn on_progress(&self, progress: FfiSmartCareProgress);
}

// ─────────────────────────────────────────────────────────────
// Bounded progress sender — non-blocking wrapper for callbacks
// ─────────────────────────────────────────────────────────────

/// Default capacity of the bounded progress channel.
const PROGRESS_CHANNEL_CAPACITY: usize = 4;

/// Maximum time `Drop` will wait for the drainer thread to finish before
/// detaching it. A callback stuck inside `on_progress` (deadlock or long
/// sleep on the Swift side) must not stall the Rust FFI return.
const DROP_JOIN_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PROGRESS_DRAINERS: usize = 8;
static ACTIVE_PROGRESS_DRAINERS: AtomicUsize = AtomicUsize::new(0);
#[cfg(test)]
static PROGRESS_TEST_GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) fn progress_test_guard() -> std::sync::MutexGuard<'static, ()> {
    PROGRESS_TEST_GATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct ProgressDrainerSlot;

impl ProgressDrainerSlot {
    fn acquire() -> Option<Self> {
        ACTIVE_PROGRESS_DRAINERS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < MAX_PROGRESS_DRAINERS).then_some(active + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for ProgressDrainerSlot {
    fn drop(&mut self) {
        ACTIVE_PROGRESS_DRAINERS.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
fn active_progress_drainers() -> usize {
    ACTIVE_PROGRESS_DRAINERS.load(Ordering::Acquire)
}

/// Non-blocking wrapper around [`FfiProgressCallback`].
///
/// A dedicated drainer thread reads from a bounded channel and forwards
/// updates to the real callback. The Rust worker calls [`send`](Self::send)
/// which never blocks — when the channel is full the update is silently
/// dropped so the Rust worker keeps running at full speed.
///
/// On [`Drop`] a shutdown signal is sent and the drainer thread is joined
/// (with a 2-second timeout to avoid hanging if the callback is stuck).
pub(crate) struct BoundedProgressSender<T: Send + 'static> {
    tx: mpsc::SyncSender<T>,
    /// `None` once `drop()` has joined the thread.
    drainer: Option<std::thread::JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
}

impl<T: Send + 'static> BoundedProgressSender<T> {
    fn with_forwarder<F>(forward: F) -> Self
    where
        F: Fn(T) + Send + 'static,
    {
        let (tx, rx) = mpsc::sync_channel::<T>(PROGRESS_CHANNEL_CAPACITY);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_flag = Arc::clone(&shutdown);
        let spawn_result = ProgressDrainerSlot::acquire().map(|slot| {
            std::thread::Builder::new()
                .name("emerald-progress-drain".into())
                .spawn(move || {
                    let _slot = slot;
                    while !shutdown_flag.load(Ordering::Relaxed) {
                        match rx.recv_timeout(Duration::from_millis(100)) {
                            Ok(info) => forward(info),
                            Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    for info in rx.try_iter() {
                        forward(info);
                    }
                })
        });
        let drainer = match spawn_result {
            Some(Ok(handle)) => Some(handle),
            Some(Err(e)) => {
                tracing::error!(
                    "failed to spawn progress drainer thread: {e}; progress updates disabled for this operation"
                );
                None
            }
            None => {
                tracing::warn!(
                    "progress callback limit reached; progress updates disabled for this operation"
                );
                None
            }
        };
        Self {
            tx,
            drainer,
            shutdown,
        }
    }

    fn send_value(&self, info: T) {
        match self.tx.try_send(info) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => {}
            Err(mpsc::TrySendError::Disconnected(_)) => {}
        }
    }
}

impl BoundedProgressSender<FfiProgressInfo> {
    /// Create a new sender that forwards to `callback`.
    pub fn new(callback: Box<dyn FfiProgressCallback>) -> Self {
        Self::with_forwarder(move |info| callback.on_progress(info))
    }

    /// Enqueue a progress update without blocking.
    ///
    /// If the channel is full the update is silently dropped. Progress
    /// events are high-frequency, so the next call will deliver a more
    /// recent value. This guarantees the Rust worker is never stalled by
    /// a slow FFI callback.
    pub fn send(&self, info: FfiProgressInfo) {
        self.send_value(info);
    }
}

impl BoundedProgressSender<FfiSmartCareProgress> {
    pub fn new_smart_care(callback: Box<dyn FfiSmartCareProgressCallback>) -> Self {
        Self::with_forwarder(move |info| callback.on_progress(info))
    }

    pub fn send_smart_care(&self, info: FfiSmartCareProgress) {
        self.send_value(info);
    }
}

impl<T: Send + 'static> Drop for BoundedProgressSender<T> {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Drop the sender so the drainer's recv sees Disconnected
        // (tx is dropped when self is dropped, which is right now).
        if let Some(handle) = self.drainer.take() {
            // Enforce a bounded wait. If the callback is stuck inside
            // `on_progress` the drainer cannot observe the shutdown
            // flag until the callback returns, so `join()` alone would
            // stall the Rust worker indefinitely. Poll `is_finished()`
            // against a deadline and detach the thread if it misses.
            let deadline = std::time::Instant::now() + DROP_JOIN_TIMEOUT;
            while !handle.is_finished() {
                if std::time::Instant::now() >= deadline {
                    tracing::warn!(
                        "progress drainer did not exit within {:?} — detaching thread",
                        DROP_JOIN_TIMEOUT
                    );
                    // Drop the handle → thread is detached, continues
                    // until the callback returns on its own. Worker is
                    // free to proceed regardless.
                    drop(handle);
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use std::sync::{Condvar, Mutex};

    /// Test callback that records received progress updates.
    struct RecordingCallback {
        received: Arc<Mutex<Vec<FfiProgressInfo>>>,
    }

    impl FfiProgressCallback for RecordingCallback {
        fn on_progress(&self, progress: FfiProgressInfo) {
            self.received.lock().unwrap().push(progress);
        }
    }

    struct ReleasableSlowCallback {
        delay: Duration,
        release: Arc<AtomicBool>,
        completed: Arc<AtomicBool>,
    }

    impl FfiProgressCallback for ReleasableSlowCallback {
        fn on_progress(&self, _progress: FfiProgressInfo) {
            let deadline = std::time::Instant::now() + self.delay;
            while !self.release.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            self.completed.store(true, Ordering::Release);
        }
    }

    struct BlockingCallback {
        release: Arc<AtomicBool>,
        invocations: Arc<AtomicU64>,
    }

    impl FfiProgressCallback for BlockingCallback {
        fn on_progress(&self, _progress: FfiProgressInfo) {
            self.invocations.fetch_add(1, Ordering::Relaxed);
            while !self.release.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }

    struct PanickingCallback(Arc<AtomicU64>);

    impl FfiProgressCallback for PanickingCallback {
        fn on_progress(&self, _progress: FfiProgressInfo) {
            self.0.fetch_add(1, Ordering::Relaxed);
            panic!("intentional FFI callback panic");
        }
    }

    struct GateCallback {
        started: Arc<AtomicU64>,
        finished: Arc<AtomicU64>,
        gate: Arc<(Mutex<bool>, Condvar)>,
    }

    impl FfiProgressCallback for GateCallback {
        fn on_progress(&self, _progress: FfiProgressInfo) {
            self.started.fetch_add(1, Ordering::SeqCst);
            let (released, wake) = &*self.gate;
            let mut released = released.lock().unwrap();
            while !*released {
                released = wake.wait(released).unwrap();
            }
            self.finished.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn progress(current: u64, total: u64) -> FfiProgressInfo {
        FfiProgressInfo {
            current,
            total,
            message: format!("step {current}"),
            percentage: current as f64 / total.max(1) as f64 * 100.0,
        }
    }

    /// Runs `work` on its own thread. Only a hang fails it (after a minute); speed never does.
    fn finishes<T: Send + 'static>(what: &str, work: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
        rx.recv_timeout(Duration::from_secs(60))
            .unwrap_or_else(|_| panic!("{what} never returned"))
    }

    #[test]
    fn forwards_all_updates_when_callback_is_fast() {
        let _guard = progress_test_guard();
        let received = Arc::new(Mutex::new(Vec::new()));
        let cb = RecordingCallback {
            received: Arc::clone(&received),
        };
        let sender = BoundedProgressSender::new(Box::new(cb));

        for i in 0..5 {
            sender.send(FfiProgressInfo {
                current: i,
                total: 5,
                message: format!("step {i}"),
                percentage: (i as f64 / 5.0) * 100.0,
            });
            // The caller never outpaces the callback: the next update waits for this one.
            let delivered = Arc::clone(&received);
            finishes("delivery", move || {
                while delivered.lock().unwrap().len() <= i as usize {
                    std::thread::yield_now();
                }
            });
        }

        drop(sender);

        let items = received.lock().unwrap();
        assert_eq!(items.len(), 5, "all 5 updates should be delivered");
        assert_eq!(items[0].current, 0);
        assert_eq!(items[4].current, 4);
    }

    #[test]
    fn first_progress_is_observable_within_product_latency_bound() {
        // Delivered while the operation runs, before any second update or the drop. Only a hang
        // fails it (one minute); how fast a thread wakes depends on the machine.
        let _guard = progress_test_guard();
        const FIRST_PROGRESS_BOUND: Duration = Duration::from_secs(60);
        let received = Arc::new((Mutex::new(false), Condvar::new()));
        let received_for_callback = Arc::clone(&received);
        let sender = BoundedProgressSender::with_forwarder(move |_info: FfiProgressInfo| {
            let (seen, wake) = &*received_for_callback;
            *seen.lock().unwrap() = true;
            wake.notify_one();
        });
        sender.send(progress(0, 100));
        let (seen, wake) = &*received;
        let guard = seen.lock().unwrap();
        let (guard, timeout) = wake
            .wait_timeout_while(guard, FIRST_PROGRESS_BOUND, |seen| !*seen)
            .unwrap();
        assert!(*guard, "first progress was not delivered");
        assert!(!timeout.timed_out());
    }

    #[test]
    fn never_blocks_caller_with_slow_callback() {
        let _guard = progress_test_guard();
        let release = Arc::new(AtomicBool::new(false));
        let invocations = Arc::new(AtomicU64::new(0));
        let sender = BoundedProgressSender::new(Box::new(BlockingCallback {
            release: Arc::clone(&release),
            invocations: Arc::clone(&invocations),
        }));

        // The callback holds its first update until released, so all 20 sends return while it
        // is stuck: the caller never waits on it. Channel capacity is 4, so most are dropped.
        let sender = finishes("the send loop", move || {
            for i in 0..20 {
                sender.send(progress(i, 20));
            }
            sender
        });
        assert!(invocations.load(Ordering::Relaxed) <= 1);

        release.store(true, Ordering::Release);
        drop(sender);

        // Some were delivered (a drop that detached may still be delivering), the rest dropped:
        // at most the one in flight and a full channel.
        let counted = Arc::clone(&invocations);
        finishes("a delivery", move || {
            while counted.load(Ordering::Relaxed) == 0 {
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let delivered = invocations.load(Ordering::Relaxed);
        assert!(
            delivered <= 1 + PROGRESS_CHANNEL_CAPACITY as u64,
            "{delivered} delivered"
        );
    }

    #[test]
    fn drop_returns_before_a_five_second_callback_finishes() {
        let _guard = progress_test_guard();
        let release = Arc::new(AtomicBool::new(false));
        let completed = Arc::new(AtomicBool::new(false));
        // The callback runs until released (or ten minutes): drop must not wait for it.
        let sender = BoundedProgressSender::new(Box::new(ReleasableSlowCallback {
            delay: Duration::from_secs(600),
            release: Arc::clone(&release),
            completed: Arc::clone(&completed),
        }));
        sender.send(progress(1, 1));

        finishes("drop", move || drop(sender));
        assert!(
            !completed.load(Ordering::Acquire),
            "drop must detach a callback that exceeds its two-second join bound"
        );

        // The detached callback still finishes once released.
        release.store(true, Ordering::Release);
        let finished = Arc::clone(&completed);
        finishes("the released callback", move || {
            while !finished.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(10));
            }
        });
    }

    #[test]
    fn drop_detaches_an_indefinitely_blocked_callback() {
        let _guard = progress_test_guard();
        let release = Arc::new(AtomicBool::new(false));
        let invocations = Arc::new(AtomicU64::new(0));
        let sender = BoundedProgressSender::new(Box::new(BlockingCallback {
            release: Arc::clone(&release),
            invocations: Arc::clone(&invocations),
        }));
        sender.send(progress(1, 1));

        // The callback never returns until released below, so a drop that waited would hang.
        finishes("drop", move || drop(sender));
        // A detached drainer still hands the update to the callback.
        let counted = Arc::clone(&invocations);
        finishes("the callback", move || {
            while counted.load(Ordering::Relaxed) == 0 {
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        release.store(true, Ordering::Release);
    }

    #[test]
    fn panicking_callback_does_not_unwind_into_sender_drop() {
        let _guard = progress_test_guard();
        let invocations = Arc::new(AtomicU64::new(0));
        let sender =
            BoundedProgressSender::new(Box::new(PanickingCallback(Arc::clone(&invocations))));
        sender.send(progress(1, 1));

        drop(sender);

        assert!(invocations.load(Ordering::Relaxed) >= 1);
    }

    #[test]
    fn drop_flushes_remaining_items() {
        let _guard = progress_test_guard();
        let received = Arc::new(Mutex::new(Vec::new()));
        let cb = RecordingCallback {
            received: Arc::clone(&received),
        };
        let sender = BoundedProgressSender::new(Box::new(cb));

        sender.send(FfiProgressInfo {
            current: 100,
            total: 100,
            message: "complete".into(),
            percentage: 100.0,
        });

        // Drop should join drainer and flush
        drop(sender);

        let items = received.lock().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].percentage, 100.0);
    }

    #[test]
    fn cancellation_token_works() {
        let token = CancellationToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn repeated_blocked_callbacks_use_a_globally_bounded_number_of_threads() {
        let _guard = progress_test_guard();
        const ATTEMPTS: usize = 20;
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let started = Arc::new(AtomicU64::new(0));
        let finished = Arc::new(AtomicU64::new(0));
        let mut senders = Vec::new();

        for _ in 0..ATTEMPTS {
            let sender = BoundedProgressSender::new(Box::new(GateCallback {
                started: Arc::clone(&started),
                finished: Arc::clone(&finished),
                gate: Arc::clone(&gate),
            }));
            sender.send(progress(1, 1));
            senders.push(sender);
        }

        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while started.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        let started = started.load(Ordering::SeqCst) as usize;
        assert!(started > 0);
        assert!(started <= MAX_PROGRESS_DRAINERS);
        assert!(started < ATTEMPTS);
        assert!(active_progress_drainers() <= MAX_PROGRESS_DRAINERS);
        let (released, wake) = &*gate;
        *released.lock().unwrap() = true;
        wake.notify_all();
        drop(senders);
        assert!(finished.load(Ordering::SeqCst) >= started as u64);
        assert!(active_progress_drainers() <= MAX_PROGRESS_DRAINERS);
    }
}
