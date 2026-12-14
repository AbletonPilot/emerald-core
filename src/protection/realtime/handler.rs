//! FSEvents callback pipeline.
//!
//! Pipeline stages: event-kind filter → debounce → rate-limit → scan → quarantine.
//! Owns [`SharedState`] (debounce + rate limiter + event log) behind the
//! mutex held by [`RealtimeProtection`](super::RealtimeProtection).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use notify::{Event, EventKind};
use tracing::{debug, error, info, warn};

use crate::protection::quarantine::quarantine_threat;
use crate::protection::scanner::{MalwareScanner, ScanBudget};

use super::debounce::DebounceCache;
use super::event::RealTimeEvent;
use super::event_log::EventLog;
use super::rate_limiter::RateLimiter;
use super::RealtimeEventSink;

/// Thread-safe shared state accessed by the FSEvents callback.
pub(super) struct SharedState {
    pub(super) debounce: DebounceCache,
    pub(super) rate_limiter: RateLimiter,
    pub(super) event_log: EventLog,
}

/// Handle a file system event from the watcher.
///
/// Pipeline: FSEvent → event filter → debounce → rate limit → scan → quarantine.
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_fs_event(
    event: &Event,
    scanner: &MalwareScanner,
    event_sink: &RealtimeEventSink,
    events_received: &AtomicU64,
    files_scanned: &AtomicU64,
    threats_detected: &AtomicU64,
    threats_quarantined: &AtomicU64,
    events_rate_limited: &AtomicU64,
    events_debounced: &AtomicU64,
    scan_errors: &AtomicU64,
    shared: &Mutex<SharedState>,
    auto_quarantine: bool,
) {
    // Stage 1: Event type filter — only Create and Modify are relevant
    let dominated = matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_));
    if !dominated {
        return;
    }

    events_received.fetch_add(1, Ordering::Relaxed);

    for path in &event.paths {
        // Skip directories, only scan files
        if path.is_dir() {
            continue;
        }

        // Acquire lock for debounce + rate limiter
        let mut state = match shared.lock() {
            Ok(s) => s,
            Err(_) => {
                error!("Shared state lock poisoned, skipping event");
                return;
            }
        };

        // Stage 2: Debounce — skip if scanned within TTL
        if state.debounce.should_skip(path) {
            events_debounced.fetch_add(1, Ordering::Relaxed);
            debug!("Debounced a realtime event within TTL");
            continue;
        }

        // Stage 3: Rate limit — check token bucket
        if !state.rate_limiter.try_acquire() {
            events_rate_limited.fetch_add(1, Ordering::Relaxed);
            let rl_event = RealTimeEvent::RateLimited(path.clone());
            state.event_log.push(rl_event.clone(), Some(path.clone()));
            let _ = event_sink.try_send(rl_event);
            debug!("Rate limited a realtime event");
            continue;
        }

        // Release lock before scanning (scanning can be slow)
        drop(state);

        // Stage 4: use the same frozen, identity-bound four-channel product
        // pipeline as foreground Quick scans.
        match scanner.scan_paths_with_budget(std::slice::from_ref(path), ScanBudget::quick()) {
            Ok(result) => {
                files_scanned.fetch_add(result.files_scanned, Ordering::Relaxed);
                if result.threats.is_empty() {
                    if result.terminal == crate::models::protection::ScanTerminal::Completed {
                        let clean_event = RealTimeEvent::FileClean(path.clone());
                        if let Ok(mut s) = shared.lock() {
                            s.event_log.push(clean_event.clone(), Some(path.clone()));
                        }
                        let _ = event_sink.try_send(clean_event);
                    } else {
                        scan_errors.fetch_add(1, Ordering::Relaxed);
                        let partial_event = RealTimeEvent::Error("scan_incomplete".into());
                        if let Ok(mut s) = shared.lock() {
                            s.event_log.push(partial_event.clone(), Some(path.clone()));
                        }
                        let _ = event_sink.try_send(partial_event);
                    }
                } else {
                    for threat in result.threats {
                        threats_detected.fetch_add(1, Ordering::Relaxed);
                        info!(
                            "Real-time threat signal confirmed (severity: {}, category: {})",
                            threat.severity, threat.category
                        );

                        // Stage 5: Auto-quarantine if enabled
                        if auto_quarantine {
                            let qresult = quarantine_threat(&threat);
                            if qresult.success {
                                threats_quarantined.fetch_add(1, Ordering::Relaxed);
                                let q_path = qresult
                                    .quarantine_path
                                    .unwrap_or_else(|| "unknown".to_string());
                                info!("Real-time threat was quarantined");
                                let q_event = RealTimeEvent::ThreatQuarantined {
                                    threat: threat.clone(),
                                    quarantine_path: q_path,
                                };
                                if let Ok(mut s) = shared.lock() {
                                    s.event_log.push(q_event.clone(), Some(path.clone()));
                                }
                                let _ = event_sink.try_send(q_event);
                            } else {
                                warn!("Auto-quarantine failed with a redacted internal error");
                                // Still emit ThreatDetected even if quarantine fails
                                let t_event = RealTimeEvent::ThreatDetected(threat.clone());
                                if let Ok(mut s) = shared.lock() {
                                    s.event_log.push(t_event.clone(), Some(path.clone()));
                                }
                                let _ = event_sink.try_send(t_event);
                            }
                        } else {
                            let t_event = RealTimeEvent::ThreatDetected(threat.clone());
                            if let Ok(mut s) = shared.lock() {
                                s.event_log.push(t_event.clone(), Some(path.clone()));
                            }
                            let _ = event_sink.try_send(t_event);
                        }
                    }
                }
            }
            Err(_) => {
                scan_errors.fetch_add(1, Ordering::Relaxed);
                debug!("Realtime scan failed");
                let err_event = RealTimeEvent::Error("scan_failed".into());
                if let Ok(mut s) = shared.lock() {
                    s.event_log.push(err_event.clone(), Some(path.clone()));
                }
                let _ = event_sink.try_send(err_event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;
    use tempfile::TempDir;

    fn make_shared_state() -> Arc<Mutex<SharedState>> {
        Arc::new(Mutex::new(SharedState {
            debounce: DebounceCache::new(Duration::from_secs(2), 100),
            rate_limiter: RateLimiter::new(50, 100),
            event_log: EventLog::new(100),
        }))
    }

    #[test]
    fn test_handle_fs_event_skips_non_create_modify() {
        let scanner = MalwareScanner::new();
        let (tx, rx) = RealtimeEventSink::bounded(1000);
        let events = AtomicU64::new(0);
        let scanned = AtomicU64::new(0);
        let threats = AtomicU64::new(0);
        let quarantined = AtomicU64::new(0);
        let rate_limited = AtomicU64::new(0);
        let debounced = AtomicU64::new(0);
        let errors = AtomicU64::new(0);
        let shared = make_shared_state();

        let remove_event = Event {
            kind: EventKind::Remove(notify::event::RemoveKind::File),
            paths: vec![PathBuf::from("/tmp/test.txt")],
            attrs: notify::event::EventAttributes::default(),
        };

        handle_fs_event(
            &remove_event,
            &scanner,
            &tx,
            &events,
            &scanned,
            &threats,
            &quarantined,
            &rate_limited,
            &debounced,
            &errors,
            &shared,
            false,
        );

        assert_eq!(events.load(Ordering::Relaxed), 0);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn test_handle_fs_event_processes_create() {
        let temp_dir = TempDir::new().unwrap();
        let safe_file = temp_dir.path().join("safe.txt");
        fs::write(&safe_file, "hello").unwrap();

        let scanner = MalwareScanner::new();
        let (tx, rx) = RealtimeEventSink::bounded(1000);
        let events = AtomicU64::new(0);
        let scanned = AtomicU64::new(0);
        let threats = AtomicU64::new(0);
        let quarantined = AtomicU64::new(0);
        let rate_limited = AtomicU64::new(0);
        let debounced = AtomicU64::new(0);
        let errors = AtomicU64::new(0);
        let shared = make_shared_state();

        let create_event = Event {
            kind: EventKind::Create(notify::event::CreateKind::File),
            paths: vec![safe_file.clone()],
            attrs: notify::event::EventAttributes::default(),
        };

        handle_fs_event(
            &create_event,
            &scanner,
            &tx,
            &events,
            &scanned,
            &threats,
            &quarantined,
            &rate_limited,
            &debounced,
            &errors,
            &shared,
            false,
        );

        assert_eq!(events.load(Ordering::Relaxed), 1);
        assert_eq!(scanned.load(Ordering::Relaxed), 1);
        let event = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(matches!(event, RealTimeEvent::FileClean(_)));
    }

    #[test]
    fn legal_eicar_handler_event_uses_bounded_all_channel_pipeline() {
        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let temp_dir = TempDir::new().unwrap();
        let path = temp_dir.path().join("legal-eicar.bin");
        fs::write(&path, EICAR).unwrap();
        let scanner = MalwareScanner::new();
        let (tx, rx) = RealtimeEventSink::bounded(8);
        let events = AtomicU64::new(0);
        let scanned = AtomicU64::new(0);
        let threats = AtomicU64::new(0);
        let quarantined = AtomicU64::new(0);
        let rate_limited = AtomicU64::new(0);
        let debounced = AtomicU64::new(0);
        let errors = AtomicU64::new(0);
        let shared = make_shared_state();
        let event = Event {
            kind: EventKind::Create(notify::event::CreateKind::File),
            paths: vec![path],
            attrs: notify::event::EventAttributes::default(),
        };

        handle_fs_event(
            &event,
            &scanner,
            &tx,
            &events,
            &scanned,
            &threats,
            &quarantined,
            &rate_limited,
            &debounced,
            &errors,
            &shared,
            false,
        );

        let detected = rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let RealTimeEvent::ThreatDetected(threat) = detected else {
            panic!("legal EICAR event must be detected by the shared YARA channel");
        };
        assert_eq!(threat.matched_rule, "yara/Legal_EICAR_Test_File");
        assert_eq!(scanned.load(Ordering::Relaxed), 1);
        assert_eq!(threats.load(Ordering::Relaxed), 1);
        assert_eq!(errors.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn test_handle_fs_event_debounce_ttl() {
        let temp_dir = TempDir::new().unwrap();
        let safe_file = temp_dir.path().join("safe.txt");
        fs::write(&safe_file, "hello").unwrap();

        let scanner = MalwareScanner::new();
        let (tx, _rx) = RealtimeEventSink::bounded(1000);
        let events = AtomicU64::new(0);
        let scanned = AtomicU64::new(0);
        let threats = AtomicU64::new(0);
        let quarantined = AtomicU64::new(0);
        let rate_limited = AtomicU64::new(0);
        let debounced_count = AtomicU64::new(0);
        let errors = AtomicU64::new(0);
        let shared = make_shared_state();

        let create_event = Event {
            kind: EventKind::Create(notify::event::CreateKind::File),
            paths: vec![safe_file.clone()],
            attrs: notify::event::EventAttributes::default(),
        };

        // First call — should scan
        handle_fs_event(
            &create_event,
            &scanner,
            &tx,
            &events,
            &scanned,
            &threats,
            &quarantined,
            &rate_limited,
            &debounced_count,
            &errors,
            &shared,
            false,
        );
        assert_eq!(scanned.load(Ordering::Relaxed), 1);

        // Second call — same path within TTL should be debounced
        handle_fs_event(
            &create_event,
            &scanner,
            &tx,
            &events,
            &scanned,
            &threats,
            &quarantined,
            &rate_limited,
            &debounced_count,
            &errors,
            &shared,
            false,
        );
        assert_eq!(scanned.load(Ordering::Relaxed), 1); // Still 1
        assert_eq!(debounced_count.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn test_handle_fs_event_rate_limit() {
        let temp_dir = TempDir::new().unwrap();
        let scanner = MalwareScanner::new();
        let (tx, _rx) = RealtimeEventSink::bounded(1000);
        let events = AtomicU64::new(0);
        let scanned = AtomicU64::new(0);
        let threats = AtomicU64::new(0);
        let quarantined = AtomicU64::new(0);
        let rate_limited_count = AtomicU64::new(0);
        let debounced = AtomicU64::new(0);
        let errors = AtomicU64::new(0);

        // Burst of 2 and no refill, so the 3rd event is rate-limited however long
        // the scans take; refill timing is covered by the rate_limiter tests.
        let shared = Arc::new(Mutex::new(SharedState {
            debounce: DebounceCache::new(Duration::from_secs(2), 100),
            rate_limiter: RateLimiter::new(0, 2), // Only 2 burst tokens
            event_log: EventLog::new(100),
        }));

        for i in 0..3 {
            let file = temp_dir.path().join(format!("file_{i}.txt"));
            fs::write(&file, "data").unwrap();
            let event = Event {
                kind: EventKind::Create(notify::event::CreateKind::File),
                paths: vec![file],
                attrs: notify::event::EventAttributes::default(),
            };
            handle_fs_event(
                &event,
                &scanner,
                &tx,
                &events,
                &scanned,
                &threats,
                &quarantined,
                &rate_limited_count,
                &debounced,
                &errors,
                &shared,
                false,
            );
        }

        assert_eq!(scanned.load(Ordering::Relaxed), 2); // Only 2 got through
        assert_eq!(rate_limited_count.load(Ordering::Relaxed), 1); // 1 rate-limited
    }
}
