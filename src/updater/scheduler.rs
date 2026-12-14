//! Background update scheduler — periodic 6-hour update checks.
//!
//! `UpdateScheduler` spawns a background thread that:
//! 1. Runs an initial update check on start (respecting cache TTL)
//! 2. Sleeps for 6 hours, then repeats
//! 3. Posts a macOS notification when updates are found
//!
//! Thread-safe: uses `Arc<AtomicBool>` for shutdown signaling and
//! `Condvar` for interruptible sleep.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use tracing::{debug, error, info, warn};

use super::notification::send_update_notification;
use super::{check_updates_cached, UpdateCache};

/// Interval between update checks (6 hours).
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// Delay before the first check after start (30 seconds).
/// Gives the app time to finish launching before heavy I/O.
const INITIAL_DELAY: Duration = Duration::from_secs(30);

/// Background update scheduler that periodically checks for app updates.
///
/// # Usage
/// ```no_run
/// use emerald_core::updater::scheduler::UpdateScheduler;
///
/// let scheduler = UpdateScheduler::new();
/// scheduler.start(true, true, true); // brew, mas, sparkle
/// // ... later ...
/// scheduler.stop();
/// ```
pub struct UpdateScheduler {
    /// Signals the background thread to stop.
    shutdown: Arc<AtomicBool>,
    /// Condvar pair for interruptible sleep (allows early wake on stop).
    sleep_pair: Arc<(Mutex<bool>, Condvar)>,
    /// Handle to the background thread (if running).
    handle: Mutex<Option<thread::JoinHandle<()>>>,
}

impl Default for UpdateScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateScheduler {
    /// Create a new scheduler (not yet running).
    pub fn new() -> Self {
        Self {
            shutdown: Arc::new(AtomicBool::new(false)),
            sleep_pair: Arc::new((Mutex::new(false), Condvar::new())),
            handle: Mutex::new(None),
        }
    }

    /// Start the background update check loop.
    ///
    /// - `check_brew`: include Homebrew Cask apps
    /// - `check_mas`: include Mac App Store apps
    /// - `check_sparkle`: include Sparkle-based apps
    ///
    /// Does nothing if already running.
    pub fn start(&self, check_brew: bool, check_mas: bool, check_sparkle: bool) {
        let mut handle = self.handle.lock().unwrap_or_else(|e| e.into_inner());

        if handle.as_ref().is_some_and(|h| !h.is_finished()) {
            debug!("UpdateScheduler already running, ignoring start()");
            return;
        }

        info!("Starting background update scheduler (interval: 6h)");
        self.shutdown.store(false, Ordering::SeqCst);

        // Reset the sleep condvar
        if let Ok(mut notified) = self.sleep_pair.0.lock() {
            *notified = false;
        }

        let shutdown = Arc::clone(&self.shutdown);
        let sleep_pair = Arc::clone(&self.sleep_pair);

        let join_handle = thread::Builder::new()
            .name("update-scheduler".into())
            .spawn(move || {
                scheduler_loop(shutdown, sleep_pair, check_brew, check_mas, check_sparkle);
            })
            .unwrap_or_else(|e| {
                error!("Failed to spawn update scheduler thread: {}", e);
                panic!("update-scheduler thread spawn failed");
            });

        *handle = Some(join_handle);
    }

    /// Stop the background scheduler. Blocks until the thread exits (with timeout).
    pub fn stop(&self) {
        info!("Stopping background update scheduler");
        self.shutdown.store(true, Ordering::SeqCst);

        // Wake the sleeping thread
        let (lock, cvar) = &*self.sleep_pair;
        if let Ok(mut notified) = lock.lock() {
            *notified = true;
            cvar.notify_one();
        }

        // Join the thread with a timeout
        let mut handle = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = handle.take() {
            // Give the thread up to 15 seconds to finish its current work
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while !h.is_finished() {
                if std::time::Instant::now() >= deadline {
                    warn!("UpdateScheduler thread did not exit within 15s timeout");
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    }

    /// Whether the scheduler is currently running.
    pub fn is_running(&self) -> bool {
        let handle = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        handle.as_ref().is_some_and(|h| !h.is_finished())
    }

    /// Force an immediate check (outside the regular schedule).
    ///
    /// Wakes the sleeping thread so it runs a check right away.
    /// Does nothing if the scheduler is not running.
    pub fn trigger_check(&self) {
        if !self.is_running() {
            debug!("trigger_check called but scheduler is not running");
            return;
        }

        info!("Triggering immediate update check");
        let (lock, cvar) = &*self.sleep_pair;
        if let Ok(mut notified) = lock.lock() {
            *notified = true;
            cvar.notify_one();
        }
    }
}

impl Drop for UpdateScheduler {
    fn drop(&mut self) {
        if self.is_running() {
            self.stop();
        }
    }
}

/// The actual loop running on the background thread.
fn scheduler_loop(
    shutdown: Arc<AtomicBool>,
    sleep_pair: Arc<(Mutex<bool>, Condvar)>,
    check_brew: bool,
    check_mas: bool,
    check_sparkle: bool,
) {
    // Initial delay — let the app finish launching
    if !interruptible_sleep(&shutdown, &sleep_pair, INITIAL_DELAY) {
        info!("UpdateScheduler stopped during initial delay");
        return;
    }

    loop {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }

        info!("UpdateScheduler: running periodic update check");
        run_check_and_notify(check_brew, check_mas, check_sparkle);

        // Sleep until next check (or until woken by stop/trigger)
        if !interruptible_sleep(&shutdown, &sleep_pair, CHECK_INTERVAL) {
            break;
        }
    }

    info!("UpdateScheduler thread exiting");
}

/// Run update check and post notification if updates are found.
fn run_check_and_notify(check_brew: bool, check_mas: bool, check_sparkle: bool) {
    let result = check_updates_cached(check_brew, check_mas, check_sparkle);

    let count = result.updatable_apps.len();
    if count > 0 {
        info!("UpdateScheduler: {} update(s) available", count);

        let names: Vec<String> = result
            .updatable_apps
            .iter()
            .map(|a| a.name.clone())
            .collect();

        let runner = crate::utils::SystemCommandRunner::new();
        send_update_notification(&runner, count, &names);
    } else {
        debug!("UpdateScheduler: all apps are up to date");
    }
}

/// Sleep for `duration`, but return early if shutdown is signaled.
///
/// Returns `true` if the full duration elapsed (or was woken by trigger),
/// `false` if shutdown was requested.
fn interruptible_sleep(
    shutdown: &AtomicBool,
    sleep_pair: &(Mutex<bool>, Condvar),
    duration: Duration,
) -> bool {
    let (lock, cvar) = sleep_pair;
    let mut notified = lock.lock().unwrap_or_else(|e| e.into_inner());

    // Reset notification flag
    *notified = false;

    let result = cvar
        .wait_timeout_while(notified, duration, |n| !*n)
        .unwrap_or_else(|e| e.into_inner());

    // Check if we were woken because of shutdown
    if shutdown.load(Ordering::SeqCst) {
        return false;
    }

    // Reset for next cycle
    let mut notified = result.0;
    *notified = false;

    true
}

/// Get the timestamp of the last successful background check.
///
/// Convenience wrapper around `UpdateCache::last_check_timestamp()`.
pub fn last_background_check_timestamp() -> u64 {
    UpdateCache::last_check_timestamp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scheduler_new_not_running() {
        let scheduler = UpdateScheduler::new();
        assert!(!scheduler.is_running());
    }

    #[test]
    fn test_scheduler_default() {
        let scheduler = UpdateScheduler::default();
        assert!(!scheduler.is_running());
    }

    #[test]
    fn test_scheduler_stop_when_not_running() {
        let scheduler = UpdateScheduler::new();
        // Should not panic
        scheduler.stop();
        assert!(!scheduler.is_running());
    }

    #[test]
    fn test_scheduler_start_and_stop() {
        let scheduler = UpdateScheduler::new();

        // Start with all sources disabled (fast — no actual checking)
        scheduler.start(false, false, false);
        assert!(scheduler.is_running());

        scheduler.stop();
        // Give thread a moment to finish
        std::thread::sleep(Duration::from_millis(200));
        assert!(!scheduler.is_running());
    }

    #[test]
    fn test_scheduler_double_start_ignored() {
        let scheduler = UpdateScheduler::new();

        scheduler.start(false, false, false);
        assert!(scheduler.is_running());

        // Second start should be a no-op
        scheduler.start(false, false, false);
        assert!(scheduler.is_running());

        scheduler.stop();
    }

    #[test]
    fn test_scheduler_drop_stops_thread() {
        {
            let scheduler = UpdateScheduler::new();
            scheduler.start(false, false, false);
            assert!(scheduler.is_running());
            // Drop happens here
        }
        // Thread should have been stopped by Drop
        std::thread::sleep(Duration::from_millis(200));
    }

    #[test]
    fn test_interruptible_sleep_returns_true_on_timeout() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let pair = Arc::new((Mutex::new(false), Condvar::new()));

        let result = interruptible_sleep(&shutdown, &pair, Duration::from_millis(50));
        assert!(result);
    }

    #[test]
    fn test_interruptible_sleep_returns_false_on_shutdown() {
        let shutdown = Arc::new(AtomicBool::new(false));
        let pair = Arc::new((Mutex::new(false), Condvar::new()));

        let shutdown_clone = Arc::clone(&shutdown);
        let pair_clone = Arc::clone(&pair);

        // Signal shutdown from another thread after a short delay
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            shutdown_clone.store(true, Ordering::SeqCst);
            let (lock, cvar) = &*pair_clone;
            if let Ok(mut n) = lock.lock() {
                *n = true;
                cvar.notify_one();
            }
        });

        let result = interruptible_sleep(&shutdown, &pair, Duration::from_secs(60));
        assert!(!result);
    }

    #[test]
    fn test_trigger_check_when_not_running() {
        let scheduler = UpdateScheduler::new();
        // Should not panic
        scheduler.trigger_check();
    }

    #[test]
    fn test_last_background_check_timestamp() {
        // Should return 0 or a valid timestamp (depends on cache state)
        let ts = last_background_check_timestamp();
        // Just verify it doesn't panic
        let _ = ts;
    }
}
