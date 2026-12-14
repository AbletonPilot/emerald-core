//! Event types emitted by the real-time protection pipeline.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::models::protection::ThreatInfo;

/// Event emitted by the real-time protection monitor
#[derive(Debug, Clone)]
pub enum RealTimeEvent {
    /// A new threat was detected in a watched directory
    ThreatDetected(ThreatInfo),
    /// Threat was automatically quarantined
    ThreatQuarantined {
        threat: ThreatInfo,
        quarantine_path: String,
    },
    /// File was scanned and found clean
    FileClean(PathBuf),
    /// An error occurred while processing an event
    Error(String),
    /// The watcher lost permission to one or more configured roots.
    PermissionLost,
    /// Event was rate-limited (skipped)
    RateLimited(PathBuf),
    /// Watcher started successfully
    Started,
    /// Watcher stopped
    Stopped,
}

/// A logged event entry with timestamp for audit trail
#[derive(Debug, Clone)]
pub struct EventLogEntry {
    /// When the event occurred
    pub timestamp: Instant,
    /// The event
    pub event: RealTimeEvent,
    /// Path that triggered the event (if applicable)
    pub path: Option<PathBuf>,
}

/// Statistics for the real-time protection monitor
#[derive(Debug, Clone, Default)]
pub struct RealTimeStats {
    /// Total file events received from FSEvents
    pub events_received: u64,
    /// Total files actually scanned (after debounce + rate limit)
    pub files_scanned: u64,
    /// Total threats detected
    pub threats_detected: u64,
    /// Total threats auto-quarantined
    pub threats_quarantined: u64,
    /// Events dropped by rate limiter
    pub events_rate_limited: u64,
    /// Events dropped by debounce
    pub events_debounced: u64,
    /// Scan errors encountered
    pub scan_errors: u64,
    /// Uptime since start
    pub uptime: Duration,
    /// Directories being watched
    pub watched_paths: Vec<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_realtime_event_variants() {
        let clean = RealTimeEvent::FileClean(PathBuf::from("/test"));
        assert!(matches!(clean, RealTimeEvent::FileClean(_)));

        let error = RealTimeEvent::Error("test error".to_string());
        assert!(matches!(error, RealTimeEvent::Error(_)));

        let started = RealTimeEvent::Started;
        assert!(matches!(started, RealTimeEvent::Started));

        let stopped = RealTimeEvent::Stopped;
        assert!(matches!(stopped, RealTimeEvent::Stopped));

        let rate_limited = RealTimeEvent::RateLimited(PathBuf::from("/test"));
        assert!(matches!(rate_limited, RealTimeEvent::RateLimited(_)));
    }

    #[test]
    fn test_realtime_stats_default() {
        let stats = RealTimeStats::default();
        assert_eq!(stats.events_received, 0);
        assert_eq!(stats.files_scanned, 0);
        assert_eq!(stats.threats_detected, 0);
        assert_eq!(stats.threats_quarantined, 0);
        assert_eq!(stats.events_rate_limited, 0);
        assert_eq!(stats.events_debounced, 0);
        assert_eq!(stats.scan_errors, 0);
        assert_eq!(stats.uptime, Duration::ZERO);
        assert!(stats.watched_paths.is_empty());
    }
}
