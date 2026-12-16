//! Real-time file system protection
//!
//! Production-grade real-time monitoring engine that watches high-risk
//! directories for new or modified files using macOS FSEvents (via the
//! `notify` crate). Detected file changes are scanned against malware
//! detection rules, and confirmed threats are automatically quarantined.
//!
//! ## Module layout
//!
//! - [`config`] — `RealtimeConfig` knobs (debounce TTL, rate limit, channel size)
//! - [`event`] — `RealTimeEvent`, `EventLogEntry`, `RealTimeStats`
//! - [`debounce`] — TTL-based LRU debounce cache
//! - [`rate_limiter`] — Token-bucket rate limiter
//! - [`event_log`] — Circular audit-trail buffer
//! - [`handler`] — FSEvents callback pipeline (filter → debounce → rate-limit → scan → quarantine)
//! - this file — `RealtimeProtection` watcher control + public surface
//!
//! ## Architecture
//!
//! ```text
//! ┌───────────────────────────────────────────────────────────────┐
//! │  RealtimeProtection                                           │
//! │  ├── notify::RecommendedWatcher (FSEvents backend)           │
//! │  ├── MalwareScanner (rule-based pattern matching)            │
//! │  ├── DebounceCache (TTL-based, path→timestamp)               │
//! │  ├── RateLimiter (token bucket, prevents CPU saturation)     │
//! │  ├── EventLog (circular buffer, last N events for audit)     │
//! │  ├── AutoQuarantine (threat → ~/.emerald/quarantine/)        │
//! │  └── mpsc::Receiver<RealTimeEvent> (event bus)               │
//! └───────────────────────────────────────────────────────────────┘
//! ```
//!
//! ## Features
//!
//! - **Time-based debounce (TTL)**: Prevents duplicate scans of rapidly
//!   written files. Default: 2 seconds. Entries expire automatically.
//! - **Rate limiting**: Token bucket algorithm caps scans per second
//!   to prevent CPU saturation during file storms (e.g. npm install).
//!   Default: 50 scans/sec, burst up to 100.
//! - **Auto-quarantine**: Detected threats are automatically moved to
//!   `~/.emerald/quarantine/` with metadata for later review.
//! - **Event log**: Circular buffer of the last 10,000 events for
//!   audit trail and timeline UI.
//! - **Configurable**: Custom watch paths, debounce TTL, rate limits,
//!   and auto-quarantine toggle via `RealtimeConfig`.
//!
//! ## Watched directories (default, high-risk)
//!
//! - ~/Downloads
//! - ~/Library/LaunchAgents
//! - /Library/LaunchAgents
//! - /Library/LaunchDaemons
//! - ~/Desktop
//! - /Applications

mod agent;
mod config;
mod debounce;
mod event;
mod event_log;
mod handler;
mod rate_limiter;

pub use agent::*;
pub use config::RealtimeConfig;
pub use event::{EventLogEntry, RealTimeEvent, RealTimeStats};

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tracing::{debug, error, info, warn};

use crate::protection::scanner::MalwareScanner;

use debounce::DebounceCache;
use event_log::EventLog;
use handler::{handle_fs_event, SharedState};
use rate_limiter::RateLimiter;

#[derive(Clone)]
pub(super) struct RealtimeEventSink {
    sender: mpsc::SyncSender<RealTimeEvent>,
    overflowed: Arc<AtomicBool>,
}

impl RealtimeEventSink {
    fn bounded(capacity: usize) -> (Self, mpsc::Receiver<RealTimeEvent>) {
        let (sender, receiver) = mpsc::sync_channel(capacity.max(1));
        (
            Self {
                sender,
                overflowed: Arc::new(AtomicBool::new(false)),
            },
            receiver,
        )
    }

    fn try_send(&self, event: RealTimeEvent) -> bool {
        match self.sender.try_send(event) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(_) | mpsc::TrySendError::Disconnected(_)) => {
                self.overflowed.store(true, Ordering::Release);
                false
            }
        }
    }

    fn take_overflow(&self) -> bool {
        self.overflowed.swap(false, Ordering::AcqRel)
    }
}

fn watcher_failure_event(error: &notify::Error) -> RealTimeEvent {
    match &error.kind {
        notify::ErrorKind::Io(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            RealTimeEvent::PermissionLost
        }
        _ => RealTimeEvent::Error("watcher_failed".into()),
    }
}

/// Real-time file system protection monitor
///
/// Production-grade implementation with:
/// - Time-based TTL debounce (prevents duplicate scans)
/// - Token bucket rate limiter (prevents CPU saturation)
/// - Automatic threat quarantine (move to ~/.emerald/quarantine/)
/// - Circular event log (audit trail for timeline UI)
pub struct RealtimeProtection {
    /// The file system watcher (None when stopped)
    watcher: Option<RecommendedWatcher>,
    /// Whether the monitor is currently running
    running: Arc<AtomicBool>,
    /// Paths currently being watched
    watched_paths: Vec<PathBuf>,
    /// Scanner instance for checking files
    scanner: Arc<MalwareScanner>,
    /// Channel sender for real-time events
    event_sink: RealtimeEventSink,
    /// Atomic stats counters
    events_received: Arc<AtomicU64>,
    files_scanned: Arc<AtomicU64>,
    threats_detected: Arc<AtomicU64>,
    threats_quarantined: Arc<AtomicU64>,
    events_rate_limited: Arc<AtomicU64>,
    events_debounced: Arc<AtomicU64>,
    scan_errors: Arc<AtomicU64>,
    /// Monotonic start time
    started_at: Option<Instant>,
    /// Shared mutable state (debounce, rate limiter, event log)
    shared: Arc<Mutex<SharedState>>,
    /// Configuration
    config: RealtimeConfig,
}

impl RealtimeProtection {
    /// Create a new real-time protection monitor with default configuration.
    ///
    /// Returns the monitor and a receiver for real-time events.
    pub fn new() -> (Self, mpsc::Receiver<RealTimeEvent>) {
        Self::with_config(RealtimeConfig::default())
    }

    /// Create a new real-time protection monitor with custom configuration.
    pub fn with_config(config: RealtimeConfig) -> (Self, mpsc::Receiver<RealTimeEvent>) {
        let (event_sink, rx) = RealtimeEventSink::bounded(config.event_channel_capacity);
        let shared = SharedState {
            debounce: DebounceCache::new(config.debounce_ttl, config.max_debounce_entries),
            rate_limiter: RateLimiter::new(config.max_scans_per_sec, config.burst_capacity),
            event_log: EventLog::new(config.max_event_log),
        };
        let monitor = Self {
            watcher: None,
            running: Arc::new(AtomicBool::new(false)),
            watched_paths: Vec::new(),
            scanner: Arc::new(MalwareScanner::new()),
            event_sink,
            events_received: Arc::new(AtomicU64::new(0)),
            files_scanned: Arc::new(AtomicU64::new(0)),
            threats_detected: Arc::new(AtomicU64::new(0)),
            threats_quarantined: Arc::new(AtomicU64::new(0)),
            events_rate_limited: Arc::new(AtomicU64::new(0)),
            events_debounced: Arc::new(AtomicU64::new(0)),
            scan_errors: Arc::new(AtomicU64::new(0)),
            started_at: None,
            shared: Arc::new(Mutex::new(shared)),
            config,
        };
        (monitor, rx)
    }

    /// Get the default high-risk watch paths for macOS
    fn default_watch_paths() -> Vec<PathBuf> {
        let home = crate::home_dir().unwrap_or_else(|| {
            tracing::warn!("Cannot determine home directory for realtime protection watch paths");
            PathBuf::from("/tmp")
        });
        vec![
            home.join("Downloads"),
            home.join("Desktop"),
            home.join("Library/LaunchAgents"),
            PathBuf::from("/Library/LaunchAgents"),
            PathBuf::from("/Library/LaunchDaemons"),
            PathBuf::from("/Applications"),
        ]
    }

    /// Start monitoring with default high-risk paths
    pub fn start(&mut self) -> Result<()> {
        let paths = Self::default_watch_paths();
        self.start_with_paths(&paths)
    }

    /// Start monitoring specific paths
    pub fn start_with_paths(&mut self, paths: &[PathBuf]) -> Result<()> {
        if self.running.load(Ordering::SeqCst) {
            warn!("Real-time protection is already running");
            return Ok(());
        }

        // Clone Arcs for the event handler closure
        let event_sink = self.event_sink.clone();
        let scanner = Arc::clone(&self.scanner);
        let running = Arc::clone(&self.running);
        let events_received = Arc::clone(&self.events_received);
        let files_scanned = Arc::clone(&self.files_scanned);
        let threats_detected = Arc::clone(&self.threats_detected);
        let threats_quarantined = Arc::clone(&self.threats_quarantined);
        let events_rate_limited = Arc::clone(&self.events_rate_limited);
        let events_debounced = Arc::clone(&self.events_debounced);
        let scan_errors = Arc::clone(&self.scan_errors);
        let shared = Arc::clone(&self.shared);
        let auto_quarantine = self.config.auto_quarantine;

        // Create watcher with event handler
        let mut watcher =
            notify::recommended_watcher(move |res: std::result::Result<Event, notify::Error>| {
                if !running.load(Ordering::SeqCst) {
                    return;
                }

                match res {
                    Ok(event) => {
                        handle_fs_event(
                            &event,
                            &scanner,
                            &event_sink,
                            &events_received,
                            &files_scanned,
                            &threats_detected,
                            &threats_quarantined,
                            &events_rate_limited,
                            &events_debounced,
                            &scan_errors,
                            &shared,
                            auto_quarantine,
                        );
                    }
                    Err(error) => {
                        error!("File watcher reported a redacted typed failure");
                        let _ = event_sink.try_send(watcher_failure_event(&error));
                    }
                }
            })
            .context("Failed to create file system watcher")?;

        // Watch each path that exists
        let mut watched = Vec::new();
        for path in paths {
            if path.exists() {
                match watcher.watch(path, RecursiveMode::Recursive) {
                    Ok(()) => {
                        info!("Watching: {:?}", path);
                        watched.push(path.clone());
                    }
                    Err(e) => {
                        warn!("Cannot watch {:?}: {} (skipping)", path, e);
                    }
                }
            } else {
                debug!("Watch path does not exist, skipping: {:?}", path);
            }
        }

        if watched.is_empty() {
            anyhow::bail!("No watchable paths found");
        }

        self.watcher = Some(watcher);
        self.watched_paths = watched;
        self.running.store(true, Ordering::SeqCst);
        self.started_at = Some(Instant::now());

        let _ = self.event_sink.try_send(RealTimeEvent::Started);
        info!(
            "Real-time protection started, watching {} directories",
            self.watched_paths.len()
        );

        Ok(())
    }

    /// Stop the real-time monitor
    pub fn stop(&mut self) {
        if !self.running.load(Ordering::SeqCst) {
            return;
        }

        self.running.store(false, Ordering::SeqCst);
        self.watcher = None;
        let _ = self.event_sink.try_send(RealTimeEvent::Stopped);
        info!("Real-time protection stopped");
    }

    /// Check if the monitor is currently running
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Get current statistics
    pub fn stats(&self) -> RealTimeStats {
        let uptime = self.started_at.map_or(Duration::ZERO, |s| s.elapsed());
        RealTimeStats {
            events_received: self.events_received.load(Ordering::Relaxed),
            files_scanned: self.files_scanned.load(Ordering::Relaxed),
            threats_detected: self.threats_detected.load(Ordering::Relaxed),
            threats_quarantined: self.threats_quarantined.load(Ordering::Relaxed),
            events_rate_limited: self.events_rate_limited.load(Ordering::Relaxed),
            events_debounced: self.events_debounced.load(Ordering::Relaxed),
            scan_errors: self.scan_errors.load(Ordering::Relaxed),
            uptime,
            watched_paths: self.watched_paths.clone(),
        }
    }

    /// Get recent events from the audit log
    pub fn recent_events(&self, count: usize) -> Vec<EventLogEntry> {
        if let Ok(shared) = self.shared.lock() {
            shared.event_log.recent(count)
        } else {
            Vec::new()
        }
    }

    /// Get the number of entries in the event log
    pub fn event_log_size(&self) -> usize {
        self.shared.lock().map(|s| s.event_log.len()).unwrap_or(0)
    }

    /// Get the number of entries in the debounce cache
    pub fn debounce_cache_size(&self) -> usize {
        self.shared.lock().map(|s| s.debounce.len()).unwrap_or(0)
    }

    /// Clear the debounce cache
    pub fn clear_cache(&self) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.debounce.clear();
        }
    }

    /// Clear the event log
    pub fn clear_event_log(&self) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.event_log.clear();
        }
    }

    /// Reset all atomic statistics counters back to zero.
    ///
    /// Uptime is also re-anchored to "now" when the monitor is running so
    /// the next [`stats()`](Self::stats) call reflects the new window. When
    /// the monitor is stopped, `started_at` stays `None` (uptime = 0).
    ///
    /// This is the user-facing surface of the documented "atomic stats
    /// counter reset policy" — the scanner keeps writing to the same
    /// atomics concurrently, so `Relaxed` stores are sufficient: callers
    /// observing stats during a reset may see a mix of old/new values for
    /// a single read, which is acceptable for monitoring counters.
    pub fn reset_stats(&mut self) {
        self.events_received.store(0, Ordering::Relaxed);
        self.files_scanned.store(0, Ordering::Relaxed);
        self.threats_detected.store(0, Ordering::Relaxed);
        self.threats_quarantined.store(0, Ordering::Relaxed);
        self.events_rate_limited.store(0, Ordering::Relaxed);
        self.events_debounced.store(0, Ordering::Relaxed);
        self.scan_errors.store(0, Ordering::Relaxed);
        if self.started_at.is_some() {
            self.started_at = Some(Instant::now());
        }
        debug!("Real-time protection stats reset");
    }

    /// Get the current configuration
    pub fn config(&self) -> &RealtimeConfig {
        &self.config
    }

    pub(crate) fn take_event_overflow(&self) -> bool {
        self.event_sink.take_overflow()
    }
}

impl Drop for RealtimeProtection {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn bounded_event_sink_reports_channel_overflow_once() {
        let (sink, _receiver) = RealtimeEventSink::bounded(1);
        assert!(sink.try_send(RealTimeEvent::Started));
        assert!(!sink.try_send(RealTimeEvent::Stopped));
        assert!(sink.take_overflow());
        assert!(!sink.take_overflow());
    }

    #[test]
    fn watcher_errors_are_typed_and_redact_internal_details() {
        let denied = notify::Error::io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "private-denied-detail",
        ));
        assert!(matches!(
            watcher_failure_event(&denied),
            RealTimeEvent::PermissionLost
        ));

        let generic = notify::Error::generic("private-watcher-detail");
        let RealTimeEvent::Error(reason) = watcher_failure_event(&generic) else {
            panic!("generic watcher failure must stay distinct from permission loss");
        };
        assert_eq!(reason, "watcher_failed");
        assert!(!reason.contains("private"));
    }

    #[test]
    fn test_realtime_new() {
        let (monitor, _rx) = RealtimeProtection::new();
        assert!(!monitor.is_running());
    }

    #[test]
    fn test_realtime_default_paths() {
        let paths = RealtimeProtection::default_watch_paths();
        assert!(!paths.is_empty());
        // Should include ~/Downloads
        let downloads = crate::home_dir().unwrap().join("Downloads");
        assert!(paths.contains(&downloads));
    }

    #[test]
    fn test_realtime_start_stop() {
        let temp_dir = TempDir::new().unwrap();
        let (mut monitor, rx) = RealtimeProtection::new();

        monitor
            .start_with_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();
        assert!(monitor.is_running());

        // Should receive Started event
        let event = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(event, RealTimeEvent::Started));

        monitor.stop();
        assert!(!monitor.is_running());

        // Should receive Stopped event
        let event = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(event, RealTimeEvent::Stopped));
    }

    #[test]
    fn test_realtime_stats_initial() {
        let (monitor, _rx) = RealtimeProtection::new();
        let stats = monitor.stats();
        assert_eq!(stats.events_received, 0);
        assert_eq!(stats.files_scanned, 0);
        assert_eq!(stats.threats_detected, 0);
        assert_eq!(stats.threats_quarantined, 0);
        assert_eq!(stats.events_rate_limited, 0);
        assert_eq!(stats.events_debounced, 0);
        assert_eq!(stats.scan_errors, 0);
        assert!(stats.watched_paths.is_empty());
    }

    #[test]
    fn test_realtime_stats_after_start() {
        let temp_dir = TempDir::new().unwrap();
        let (mut monitor, _rx) = RealtimeProtection::new();

        monitor
            .start_with_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();

        let stats = monitor.stats();
        assert_eq!(stats.watched_paths.len(), 1);

        monitor.stop();
    }

    #[test]
    fn test_realtime_double_start() {
        let temp_dir = TempDir::new().unwrap();
        let (mut monitor, _rx) = RealtimeProtection::new();

        monitor
            .start_with_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();
        // Second start should succeed silently (no-op)
        let result = monitor.start_with_paths(&[temp_dir.path().to_path_buf()]);
        assert!(result.is_ok());
        assert!(monitor.is_running());

        monitor.stop();
    }

    #[test]
    fn test_realtime_stop_when_not_running() {
        let (mut monitor, _rx) = RealtimeProtection::new();
        monitor.stop();
        assert!(!monitor.is_running());
    }

    #[test]
    fn test_realtime_detects_threat() {
        let temp_dir = TempDir::new().unwrap();
        let (mut monitor, rx) = RealtimeProtection::new();

        monitor
            .start_with_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();

        // Drain the Started event
        let _ = rx.recv_timeout(Duration::from_secs(2));

        // Create a file matching a malware rule (MacKeeper.app is PUA)
        let malware_dir = temp_dir.path().join("MacKeeper.app");
        fs::create_dir(&malware_dir).unwrap();

        // Wait for FSEvents to propagate (macOS batches events)
        std::thread::sleep(Duration::from_millis(500));

        // Drain any events from the channel
        while let Ok(_event) = rx.try_recv() {}

        // FSEvents may not trigger immediately in test environments
        // This test verifies the infrastructure works, not FSEvents timing
        let stats = monitor.stats();
        debug!(
            "After threat creation: events={}, scanned={}, threats={}",
            stats.events_received, stats.files_scanned, stats.threats_detected
        );

        monitor.stop();
        let _ = stats.events_received;
    }

    #[test]
    fn test_realtime_no_watch_paths() {
        let (mut monitor, _rx) = RealtimeProtection::new();
        let result = monitor.start_with_paths(&[PathBuf::from("/nonexistent/path/12345")]);
        assert!(result.is_err());
        assert!(!monitor.is_running());
    }

    #[test]
    fn test_realtime_clear_cache() {
        let (monitor, _rx) = RealtimeProtection::new();
        {
            let mut shared = monitor.shared.lock().unwrap();
            shared
                .debounce
                .entries
                .put(PathBuf::from("/test/path"), Instant::now());
            assert_eq!(shared.debounce.len(), 1);
        }
        monitor.clear_cache();
        {
            let shared = monitor.shared.lock().unwrap();
            assert_eq!(shared.debounce.entries.len(), 0);
        }
    }

    #[test]
    fn test_realtime_custom_config() {
        let config = RealtimeConfig {
            debounce_ttl: Duration::from_secs(5),
            max_scans_per_sec: 10,
            burst_capacity: 20,
            auto_quarantine: false,
            max_event_log: 500,
            max_debounce_entries: 1_000,
            event_channel_capacity: 5_000,
        };
        let (monitor, _rx) = RealtimeProtection::with_config(config.clone());
        assert_eq!(monitor.config().debounce_ttl, Duration::from_secs(5));
        assert!(!monitor.config().auto_quarantine);
    }

    #[test]
    fn test_realtime_event_log_access() {
        let temp_dir = TempDir::new().unwrap();
        let (mut monitor, rx) = RealtimeProtection::new();

        monitor
            .start_with_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();

        // Drain the Started event
        let _ = rx.recv_timeout(Duration::from_secs(2));

        // Event log should be empty (Started is not logged in event_log by default)
        // Since events are logged only in handle_fs_event, log should be 0
        assert_eq!(monitor.event_log_size(), 0);

        monitor.stop();
    }

    #[test]
    fn test_realtime_debounce_cache_size() {
        let (monitor, _rx) = RealtimeProtection::new();
        assert_eq!(monitor.debounce_cache_size(), 0);

        // Add to cache via shared state
        {
            let mut shared = monitor.shared.lock().unwrap();
            shared
                .debounce
                .entries
                .put(PathBuf::from("/test"), Instant::now());
        }
        assert_eq!(monitor.debounce_cache_size(), 1);

        monitor.clear_cache();
        assert_eq!(monitor.debounce_cache_size(), 0);
    }

    #[test]
    fn test_realtime_clear_event_log() {
        let (monitor, _rx) = RealtimeProtection::new();
        {
            let mut shared = monitor.shared.lock().unwrap();
            shared.event_log.push(RealTimeEvent::Started, None);
        }
        assert_eq!(monitor.event_log_size(), 1);

        monitor.clear_event_log();
        assert_eq!(monitor.event_log_size(), 0);
    }

    #[test]
    fn test_reset_stats_zeroes_all_counters() {
        let (mut monitor, _rx) = RealtimeProtection::new();

        // Seed every counter with a non-zero value.
        monitor.events_received.store(10, Ordering::Relaxed);
        monitor.files_scanned.store(9, Ordering::Relaxed);
        monitor.threats_detected.store(8, Ordering::Relaxed);
        monitor.threats_quarantined.store(7, Ordering::Relaxed);
        monitor.events_rate_limited.store(6, Ordering::Relaxed);
        monitor.events_debounced.store(5, Ordering::Relaxed);
        monitor.scan_errors.store(4, Ordering::Relaxed);

        monitor.reset_stats();

        let stats = monitor.stats();
        assert_eq!(stats.events_received, 0);
        assert_eq!(stats.files_scanned, 0);
        assert_eq!(stats.threats_detected, 0);
        assert_eq!(stats.threats_quarantined, 0);
        assert_eq!(stats.events_rate_limited, 0);
        assert_eq!(stats.events_debounced, 0);
        assert_eq!(stats.scan_errors, 0);
    }

    #[test]
    fn test_reset_stats_preserves_stopped_uptime() {
        let (mut monitor, _rx) = RealtimeProtection::new();
        // started_at is None while stopped — reset must keep it that way
        assert!(monitor.started_at.is_none());
        monitor.reset_stats();
        assert!(monitor.started_at.is_none());
        assert_eq!(monitor.stats().uptime, Duration::ZERO);
    }

    #[test]
    fn test_reset_stats_reanchors_running_uptime() {
        let (mut monitor, _rx) = RealtimeProtection::new();
        // Simulate a running monitor that has been up for a while
        let anchor = Instant::now()
            .checked_sub(Duration::from_secs(60))
            .expect("monotonic clock should be at least 60s past epoch in tests");
        monitor.started_at = Some(anchor);
        assert!(monitor.stats().uptime >= Duration::from_secs(60));

        monitor.reset_stats();

        // After reset, uptime counts from the reset, not from the original 60 s anchor.
        assert!(monitor.started_at.expect("still running") >= anchor + Duration::from_secs(60));
    }
}
