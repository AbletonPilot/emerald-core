//! Real-time protection configuration knobs.

use std::time::Duration;

/// Configuration for the real-time protection monitor
#[derive(Debug, Clone)]
pub struct RealtimeConfig {
    /// Debounce TTL: ignore repeated events for the same path within this window
    pub debounce_ttl: Duration,
    /// Maximum scans per second (rate limiter steady state)
    pub max_scans_per_sec: u32,
    /// Burst capacity: allows short bursts above max_scans_per_sec
    pub burst_capacity: u32,
    /// Automatically quarantine detected threats
    pub auto_quarantine: bool,
    /// Maximum event log size (circular buffer)
    pub max_event_log: usize,
    /// Debounce cache capacity (evict oldest when exceeded)
    pub max_debounce_entries: usize,
    /// Bounded event channel capacity. When full, new events are dropped
    /// with a warning instead of causing unbounded memory growth.
    pub event_channel_capacity: usize,
}

impl Default for RealtimeConfig {
    fn default() -> Self {
        Self {
            debounce_ttl: Duration::from_secs(2),
            max_scans_per_sec: 50,
            burst_capacity: 100,
            auto_quarantine: true,
            max_event_log: 10_000,
            max_debounce_entries: 50_000,
            event_channel_capacity: 10_000,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_realtime_config_default() {
        let config = RealtimeConfig::default();
        assert_eq!(config.debounce_ttl, Duration::from_secs(2));
        assert_eq!(config.max_scans_per_sec, 50);
        assert_eq!(config.burst_capacity, 100);
        assert!(config.auto_quarantine);
        assert_eq!(config.max_event_log, 10_000);
        assert_eq!(config.max_debounce_entries, 50_000);
    }
}
