//! Circular event log used as the audit trail for the real-time monitor.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Instant;

use super::event::{EventLogEntry, RealTimeEvent};

/// Circular buffer of recent events for audit trail.
pub(super) struct EventLog {
    pub(super) entries: VecDeque<EventLogEntry>,
    max_size: usize,
}

impl EventLog {
    pub(super) fn new(max_size: usize) -> Self {
        Self {
            entries: VecDeque::with_capacity(max_size),
            max_size,
        }
    }

    pub(super) fn push(&mut self, event: RealTimeEvent, path: Option<PathBuf>) {
        if self.entries.len() >= self.max_size {
            self.entries.pop_front();
        }
        self.entries.push_back(EventLogEntry {
            timestamp: Instant::now(),
            event,
            path,
        });
    }

    pub(super) fn recent(&self, count: usize) -> Vec<EventLogEntry> {
        self.entries.iter().rev().take(count).cloned().collect()
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_event_log_circular() {
        let mut log = EventLog::new(3);
        log.push(RealTimeEvent::Started, None);
        log.push(
            RealTimeEvent::FileClean(PathBuf::from("/a")),
            Some(PathBuf::from("/a")),
        );
        log.push(
            RealTimeEvent::FileClean(PathBuf::from("/b")),
            Some(PathBuf::from("/b")),
        );
        assert_eq!(log.len(), 3);

        // 4th should evict oldest
        log.push(RealTimeEvent::Stopped, None);
        assert_eq!(log.len(), 3);

        // Most recent should be Stopped
        let recent = log.recent(1);
        assert!(matches!(recent[0].event, RealTimeEvent::Stopped));
    }

    #[test]
    fn test_event_log_recent() {
        let mut log = EventLog::new(100);
        log.push(RealTimeEvent::Started, None);
        log.push(
            RealTimeEvent::FileClean(PathBuf::from("/a")),
            Some(PathBuf::from("/a")),
        );
        log.push(RealTimeEvent::Stopped, None);

        let recent = log.recent(2);
        assert_eq!(recent.len(), 2);
        // Most recent first
        assert!(matches!(recent[0].event, RealTimeEvent::Stopped));
    }

    #[test]
    fn test_event_log_clear() {
        let mut log = EventLog::new(100);
        log.push(RealTimeEvent::Started, None);
        log.push(RealTimeEvent::Stopped, None);
        assert_eq!(log.len(), 2);

        log.clear();
        assert_eq!(log.len(), 0);
    }
}
