//! **Activity log** — a durable record of every cleanup the app performs, so the
//! user can review what was removed and how much space was reclaimed over time.
//!
//! ## Storage
//!
//! Events are appended as **JSON Lines** to
//! `~/Library/Application Support/EmeraldCore/activity.jsonl`. One independent
//! JSON object per line makes appends cheap and crash-safe (a torn final write
//! costs at most one event), and a malformed line is skipped on read rather than
//! poisoning the whole log.
//!
//! ## Recording contract
//!
//! [`record`] is **fire-and-forget**: it is called right after a cleanup has
//! already completed, never propagates an error, and is a no-op for empty
//! results (zero bytes and zero items) and dry-runs (the caller simply does not
//! record those). Logging must never be able to affect or fail a cleanup.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::cleaner::{Cleaner, DeletionMode};
use crate::models::CleanupResult;

/// The category of cleanup an [`ActivityEvent`] records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    SystemJunk,
    TrashEmpty,
    BrowserPrivacy,
    PrivacyTraces,
    DevJunk,
    BrokenPreferences,
    MailAttachments,
    AppUninstall,
    AppReset,
    IosBackup,
    Screenshots,
    Installers,
    SecureShred,
    CloudEvict,
    /// Anything not covered above.
    Other,
}

impl ActivityKind {
    /// Stable lowercase id for serde / FFI / CLI.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            ActivityKind::SystemJunk => "system_junk",
            ActivityKind::TrashEmpty => "trash_empty",
            ActivityKind::BrowserPrivacy => "browser_privacy",
            ActivityKind::PrivacyTraces => "privacy_traces",
            ActivityKind::DevJunk => "dev_junk",
            ActivityKind::BrokenPreferences => "broken_preferences",
            ActivityKind::MailAttachments => "mail_attachments",
            ActivityKind::AppUninstall => "app_uninstall",
            ActivityKind::AppReset => "app_reset",
            ActivityKind::IosBackup => "ios_backup",
            ActivityKind::Screenshots => "screenshots",
            ActivityKind::Installers => "installers",
            ActivityKind::SecureShred => "secure_shred",
            ActivityKind::CloudEvict => "cloud_evict",
            ActivityKind::Other => "other",
        }
    }
}

/// A single recorded cleanup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEvent {
    /// Seconds since the Unix epoch when the cleanup completed.
    pub timestamp: u64,
    pub kind: ActivityKind,
    /// Short human label, e.g. "Screenshots" or an app name.
    pub label: String,
    /// Deprecated compatibility alias retained for existing JSONL consumers.
    pub bytes_freed: u64,
    #[serde(default)]
    pub logical_bytes_removed: u64,
    #[serde(default)]
    pub available_capacity_delta: Option<u64>,
    #[serde(default)]
    pub bytes_ready_to_reclaim: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<DeletionMode>,
    pub items_removed: u64,
    /// Device-local diagnostic detail. FFI history intentionally never maps
    /// this field, so paths and domain errors remain on the user's Mac.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_details: Vec<String>,
}

/// Explicit typed outcome for dedicated cleanup implementations that do not
/// yet return the core [`CleanupResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityOutcome {
    pub bytes_freed: u64,
    pub logical_bytes_removed: u64,
    pub available_capacity_delta: Option<u64>,
    pub bytes_ready_to_reclaim: u64,
    pub mode: DeletionMode,
    pub items_removed: u64,
}

impl ActivityOutcome {
    #[must_use]
    pub const fn trash(bytes_ready_to_reclaim: u64, items_removed: u64) -> Self {
        Self {
            bytes_freed: bytes_ready_to_reclaim,
            logical_bytes_removed: 0,
            available_capacity_delta: None,
            bytes_ready_to_reclaim,
            mode: DeletionMode::Trash,
            items_removed,
        }
    }
}

impl ActivityEvent {
    /// Build an event stamped at the current time.
    #[must_use]
    pub fn now(kind: ActivityKind, label: String, bytes_freed: u64, items_removed: u64) -> Self {
        Self {
            timestamp: now_secs(),
            kind,
            label,
            bytes_freed,
            logical_bytes_removed: 0,
            available_capacity_delta: None,
            bytes_ready_to_reclaim: 0,
            mode: None,
            items_removed,
            local_details: Vec::new(),
        }
    }

    #[must_use]
    pub fn from_cleanup(kind: ActivityKind, label: String, result: &CleanupResult) -> Self {
        Self {
            timestamp: now_secs(),
            kind,
            label,
            bytes_freed: result.bytes_freed,
            logical_bytes_removed: result.logical_bytes_removed,
            available_capacity_delta: result.available_capacity_delta,
            bytes_ready_to_reclaim: result.bytes_ready_to_reclaim,
            mode: Some(result.mode),
            items_removed: result.files_deleted,
            local_details: Vec::new(),
        }
    }

    #[must_use]
    pub fn from_outcome(kind: ActivityKind, label: String, outcome: ActivityOutcome) -> Self {
        Self {
            timestamp: now_secs(),
            kind,
            label,
            bytes_freed: outcome.bytes_freed,
            logical_bytes_removed: outcome.logical_bytes_removed,
            available_capacity_delta: outcome.available_capacity_delta,
            bytes_ready_to_reclaim: outcome.bytes_ready_to_reclaim,
            mode: Some(outcome.mode),
            items_removed: outcome.items_removed,
            local_details: Vec::new(),
        }
    }
}

/// Rolled-up totals over a window of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivitySummary {
    pub event_count: u64,
    pub total_bytes_freed: u64,
    pub total_items_removed: u64,
    /// Per-kind breakdown: `(kind id, count, bytes)`, largest bytes first.
    pub by_kind: Vec<(String, u64, u64)>,
}

/// Hard cap on retained events. The append path auto-trims to this once the
/// file grows past [`MAX_LOG_BYTES`], so the log can never grow without bound
/// (and reads never have to load an arbitrarily large file).
const MAX_EVENTS: usize = 5_000;

/// File-size threshold that triggers an auto-trim on the next append. Generous
/// headroom over `MAX_EVENTS` × ~120 bytes/event so trimming is infrequent.
const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// Append-only JSON-Lines activity log.
#[derive(Debug, Clone)]
pub struct ActivityLog {
    path: PathBuf,
}

impl Default for ActivityLog {
    fn default() -> Self {
        Self::new()
    }
}

impl ActivityLog {
    /// Open the log at the default location under the app's data directory.
    /// Falls back to a temp path if the data directory can't be resolved — the
    /// log is best-effort and must never block a cleanup.
    ///
    /// Honors the `EMERALD_ACTIVITY_LOG` environment variable as an explicit
    /// path override, which integration tests use to redirect the FFI recording
    /// path to a sandbox file instead of the real history.
    #[must_use]
    pub fn new() -> Self {
        if let Ok(p) = std::env::var("EMERALD_ACTIVITY_LOG") {
            if !p.is_empty() {
                return Self {
                    path: PathBuf::from(p),
                };
            }
        }
        let path = crate::config::Config::data_dir()
            .map(|d| d.join("activity.jsonl"))
            .unwrap_or_else(|_| PathBuf::from("/tmp/emerald-activity.jsonl"));
        Self { path }
    }

    /// Open the log at a caller-supplied path (tests).
    #[must_use]
    pub fn with_path(path: PathBuf) -> Self {
        Self { path }
    }

    /// Append one event as a JSON line. Returns an error on I/O failure; callers
    /// that must not fail should use [`record`] instead.
    pub fn append(&self, event: &ActivityEvent) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut line = serde_json::to_string(event)?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(line.as_bytes())?;
        drop(file);
        self.enforce_size_cap();
        Ok(())
    }

    /// Auto-trim to [`MAX_EVENTS`] once the file exceeds [`MAX_LOG_BYTES`].
    /// Best-effort — a stat or trim failure only warns; it must never fail an
    /// append (and thus never a cleanup).
    fn enforce_size_cap(&self) {
        let over = std::fs::metadata(&self.path)
            .map(|m| m.len() > MAX_LOG_BYTES)
            .unwrap_or(false);
        if over {
            if let Err(e) = self.truncate_to_last(MAX_EVENTS) {
                warn!("Activity log auto-trim failed: {e}");
            }
        }
    }

    /// Keep only the most recent `max_events`, atomically (temp write + rename).
    /// No-op when already within the cap.
    pub fn truncate_to_last(&self, max_events: usize) -> Result<()> {
        let all = self.all();
        if all.len() <= max_events {
            return Ok(());
        }
        let kept = &all[all.len() - max_events..];
        self.rewrite(kept)
    }

    /// Read every event, skipping malformed lines. Order matches the file
    /// (oldest first). A missing file yields an empty vector.
    #[must_use]
    pub fn all(&self) -> Vec<ActivityEvent> {
        let Ok(content) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        content
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| match serde_json::from_str::<ActivityEvent>(l) {
                Ok(ev) => Some(ev),
                Err(e) => {
                    warn!("Skipping malformed activity line: {e}");
                    None
                }
            })
            .collect()
    }

    /// Events from the last `days`, newest first.
    #[must_use]
    pub fn recent(&self, days: u64) -> Vec<ActivityEvent> {
        let cutoff = now_secs().saturating_sub(days.saturating_mul(crate::SECS_PER_DAY));
        self.recent_since(cutoff)
    }

    /// Events with `timestamp >= cutoff`, newest first. Pure — the unit tests
    /// drive it with a fixed cutoff.
    #[must_use]
    pub fn recent_since(&self, cutoff: u64) -> Vec<ActivityEvent> {
        let mut events: Vec<ActivityEvent> = self
            .all()
            .into_iter()
            .filter(|e| e.timestamp >= cutoff)
            .collect();
        events.sort_by_key(|e| std::cmp::Reverse(e.timestamp));
        events
    }

    /// Roll up the last `days` into an [`ActivitySummary`].
    #[must_use]
    pub fn summary(&self, days: u64) -> ActivitySummary {
        let cutoff = now_secs().saturating_sub(days.saturating_mul(crate::SECS_PER_DAY));
        self.summary_since(cutoff)
    }

    /// Roll up events with `timestamp >= cutoff`.
    #[must_use]
    pub fn summary_since(&self, cutoff: u64) -> ActivitySummary {
        let events = self.recent_since(cutoff);
        let mut by_kind: std::collections::HashMap<&'static str, (u64, u64)> =
            std::collections::HashMap::new();
        let mut total_bytes = 0u64;
        let mut total_items = 0u64;
        for ev in &events {
            total_bytes = total_bytes.saturating_add(ev.bytes_freed);
            total_items = total_items.saturating_add(ev.items_removed);
            let entry = by_kind.entry(ev.kind.id()).or_default();
            entry.0 += 1;
            entry.1 = entry.1.saturating_add(ev.bytes_freed);
        }
        let mut by_kind: Vec<(String, u64, u64)> = by_kind
            .into_iter()
            .map(|(k, (count, bytes))| (k.to_string(), count, bytes))
            .collect();
        by_kind.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        ActivitySummary {
            event_count: events.len() as u64,
            total_bytes_freed: total_bytes,
            total_items_removed: total_items,
            by_kind,
        }
    }

    /// Delete the log file entirely. A missing file is a no-op success.
    pub fn clear(&self) -> Result<()> {
        crate::cleaner::Cleaner::new()
            .delete_file(&self.path, crate::cleaner::DeletionMode::PermanentDelete)?;
        Ok(())
    }

    /// Rewrite the log keeping only events from the last `keep_days`. No-op when
    /// nothing is older than the window.
    pub fn prune(&self, keep_days: u64) -> Result<()> {
        let cutoff = now_secs().saturating_sub(keep_days.saturating_mul(crate::SECS_PER_DAY));
        let all = self.all();
        let kept: Vec<ActivityEvent> = all
            .iter()
            .filter(|e| e.timestamp >= cutoff)
            .cloned()
            .collect();
        if kept.len() == all.len() {
            return Ok(());
        }
        self.rewrite(&kept)
    }

    /// Atomically replace the log with `events` (temp write + rename), so a
    /// crash mid-rewrite leaves either the old file or the new one, never a
    /// torn one.
    fn rewrite(&self, events: &[ActivityEvent]) -> Result<()> {
        let mut buf = String::new();
        for ev in events {
            buf.push_str(&serde_json::to_string(ev)?);
            buf.push('\n');
        }
        let tmp = self.path.with_extension("jsonl.tmp");
        std::fs::write(&tmp, buf)?;
        Cleaner::new().replace_internal_state(&tmp, &self.path)?;
        Ok(())
    }
}

/// Seconds since the Unix epoch, or 0 if the clock is before the epoch.
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Fire-and-forget recording for the FFI/CLI cleanup paths.
///
/// No-op for empty results. Never propagates an error — a logging failure must
/// not surface as a cleanup failure; it is only traced.
pub fn record(kind: ActivityKind, label: impl Into<String>, bytes_freed: u64, items_removed: u64) {
    record_to(&ActivityLog::new(), kind, label, bytes_freed, items_removed);
}

/// Record the typed outcome produced by the central cleanup authority.
pub fn record_cleanup(kind: ActivityKind, label: impl Into<String>, result: &CleanupResult) {
    record_cleanup_to(&ActivityLog::new(), kind, label, result);
}

pub(crate) fn record_cleanup_to(
    log: &ActivityLog,
    kind: ActivityKind,
    label: impl Into<String>,
    result: &CleanupResult,
) {
    if result.bytes_freed == 0 && result.files_deleted == 0 {
        return;
    }
    let event = ActivityEvent::from_cleanup(kind, label.into(), result);
    if let Err(error) = log.append(&event) {
        warn!("Failed to record activity event: {error}");
    }
}

/// Record an explicitly typed dedicated cleanup outcome.
pub fn record_outcome(kind: ActivityKind, label: impl Into<String>, outcome: ActivityOutcome) {
    record_outcome_to(&ActivityLog::new(), kind, label, outcome);
}

pub(crate) fn record_outcome_to(
    log: &ActivityLog,
    kind: ActivityKind,
    label: impl Into<String>,
    outcome: ActivityOutcome,
) {
    if outcome.bytes_freed == 0 && outcome.items_removed == 0 {
        return;
    }
    let event = ActivityEvent::from_outcome(kind, label.into(), outcome);
    if let Err(error) = log.append(&event) {
        warn!("Failed to record activity event: {error}");
    }
}

/// [`record`] against an explicit log — the unit-testable core (no real I/O to
/// the user's data directory).
fn record_to(
    log: &ActivityLog,
    kind: ActivityKind,
    label: impl Into<String>,
    bytes_freed: u64,
    items_removed: u64,
) {
    if bytes_freed == 0 && items_removed == 0 {
        return;
    }
    let event = ActivityEvent::now(kind, label.into(), bytes_freed, items_removed);
    if let Err(e) = log.append(&event) {
        warn!("Failed to record activity event: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn ev(ts: u64, kind: ActivityKind, bytes: u64, items: u64) -> ActivityEvent {
        ActivityEvent {
            timestamp: ts,
            kind,
            label: kind.id().to_string(),
            bytes_freed: bytes,
            logical_bytes_removed: bytes,
            available_capacity_delta: None,
            bytes_ready_to_reclaim: 0,
            mode: Some(DeletionMode::PermanentDelete),
            items_removed: items,
            local_details: Vec::new(),
        }
    }

    fn staged() -> (TempDir, ActivityLog) {
        let tmp = TempDir::new().unwrap();
        let log = ActivityLog::with_path(tmp.path().join("activity.jsonl"));
        (tmp, log)
    }

    #[test]
    fn append_then_read_roundtrips() {
        let (_tmp, log) = staged();
        let e = ev(1000, ActivityKind::Screenshots, 500, 3);
        log.append(&e).unwrap();
        let all = log.all();
        assert_eq!(all, vec![e]);
    }

    #[test]
    fn all_is_empty_for_missing_file() {
        let log = ActivityLog::with_path(PathBuf::from("/tmp/emerald-no-such-activity-xyz.jsonl"));
        assert!(log.all().is_empty());
    }

    #[test]
    fn all_skips_malformed_lines() {
        let (_tmp, log) = staged();
        log.append(&ev(1000, ActivityKind::DevJunk, 100, 1))
            .unwrap();
        // Corrupt a line in the middle.
        std::fs::write(
            &log.path,
            "{not json}\n{\"timestamp\":2000,\"kind\":\"trash_empty\",\"label\":\"Trash\",\"bytes_freed\":200,\"items_removed\":2}\n",
        )
        .unwrap();
        let all = log.all();
        assert_eq!(
            all.len(),
            1,
            "the malformed line is skipped, the valid one kept"
        );
        assert_eq!(all[0].kind, ActivityKind::TrashEmpty);
        assert_eq!(all[0].mode, None, "legacy JSON must not invent a mode");
        assert_eq!(all[0].logical_bytes_removed, 0);
        assert_eq!(all[0].bytes_ready_to_reclaim, 0);
    }

    #[test]
    fn recent_since_filters_and_sorts_newest_first() {
        let (_tmp, log) = staged();
        log.append(&ev(1000, ActivityKind::DevJunk, 10, 1)).unwrap();
        log.append(&ev(3000, ActivityKind::Screenshots, 30, 3))
            .unwrap();
        log.append(&ev(2000, ActivityKind::Installers, 20, 2))
            .unwrap();

        let recent = log.recent_since(2000);
        assert_eq!(recent.len(), 2, "the ts=1000 event is below the cutoff");
        assert_eq!(recent[0].timestamp, 3000, "newest first");
        assert_eq!(recent[1].timestamp, 2000);
    }

    #[test]
    fn summary_since_rolls_up_totals_and_by_kind() {
        let (_tmp, log) = staged();
        log.append(&ev(1000, ActivityKind::Screenshots, 100, 2))
            .unwrap();
        log.append(&ev(1100, ActivityKind::Screenshots, 50, 1))
            .unwrap();
        log.append(&ev(1200, ActivityKind::TrashEmpty, 500, 10))
            .unwrap();
        // Below the cutoff — excluded.
        log.append(&ev(10, ActivityKind::DevJunk, 9999, 9)).unwrap();

        let s = log.summary_since(1000);
        assert_eq!(s.event_count, 3);
        assert_eq!(s.total_bytes_freed, 650);
        assert_eq!(s.total_items_removed, 13);
        // Largest bytes first → trash_empty (500) before screenshots (150).
        assert_eq!(s.by_kind[0], ("trash_empty".to_string(), 1, 500));
        assert_eq!(s.by_kind[1], ("screenshots".to_string(), 2, 150));
    }

    #[test]
    fn clear_removes_the_log_and_is_idempotent() {
        let (_tmp, log) = staged();
        log.append(&ev(1000, ActivityKind::DevJunk, 1, 1)).unwrap();
        log.clear().unwrap();
        assert!(log.all().is_empty());
        log.clear().unwrap(); // missing file → still Ok
    }

    #[test]
    fn summary_saturates_on_huge_byte_counts() {
        let (_tmp, log) = staged();
        let huge = u64::MAX / 2 + 1000;
        log.append(&ev(1000, ActivityKind::Screenshots, huge, 1))
            .unwrap();
        log.append(&ev(1100, ActivityKind::DevJunk, huge, 1))
            .unwrap();

        let s = log.summary_since(0);
        assert_eq!(s.total_bytes_freed, u64::MAX, "totals saturate, never wrap");
    }

    #[test]
    fn truncate_to_last_keeps_most_recent() {
        let (_tmp, log) = staged();
        for ts in 1..=10u64 {
            log.append(&ev(ts, ActivityKind::Screenshots, ts, 1))
                .unwrap();
        }
        log.truncate_to_last(3).unwrap();

        let all = log.all();
        assert_eq!(all.len(), 3, "only the most recent 3 are kept");
        // `all()` preserves file order (oldest-first), so the kept tail is ts 8,9,10.
        assert_eq!(
            all.iter().map(|e| e.timestamp).collect::<Vec<_>>(),
            vec![8, 9, 10]
        );
    }

    #[test]
    fn prune_drops_events_older_than_window() {
        let (_tmp, log) = staged();
        let recent_ts = now_secs();
        log.append(&ev(100, ActivityKind::DevJunk, 10, 1)).unwrap(); // ancient
        log.append(&ev(recent_ts, ActivityKind::Screenshots, 20, 2))
            .unwrap();

        log.prune(30).unwrap();

        let all = log.all();
        assert_eq!(all.len(), 1, "the ancient event is pruned");
        assert_eq!(all[0].kind, ActivityKind::Screenshots);
    }

    #[test]
    fn record_to_writes_non_empty_and_skips_empty() {
        let (_tmp, log) = staged();

        // A zero/zero no-op must not be recorded.
        record_to(&log, ActivityKind::Other, "noop", 0, 0);
        assert!(log.all().is_empty(), "an empty result must not be recorded");

        // A real cleanup is appended with its label and totals.
        record_to(&log, ActivityKind::Screenshots, "Screenshots", 1234, 5);
        let all = log.all();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].kind, ActivityKind::Screenshots);
        assert_eq!(all[0].label, "Screenshots");
        assert_eq!(all[0].bytes_freed, 1234);
        assert_eq!(all[0].items_removed, 5);
        assert_eq!(all[0].mode, None, "legacy recorder has no typed mode");
        assert_eq!(all[0].logical_bytes_removed, 0);
        assert_eq!(all[0].available_capacity_delta, None);
        assert_eq!(all[0].bytes_ready_to_reclaim, 0);
        assert!(
            serde_json::to_value(&all[0]).unwrap().get("mode").is_none(),
            "legacy events omit unknown mode so older readers retain their serde default"
        );
    }

    #[test]
    fn explicit_trash_outcome_records_recoverable_space_without_fabrication() {
        let (_tmp, log) = staged();
        record_outcome_to(
            &log,
            ActivityKind::Screenshots,
            "Screenshots",
            ActivityOutcome {
                bytes_freed: 1234,
                logical_bytes_removed: 0,
                available_capacity_delta: None,
                bytes_ready_to_reclaim: 1234,
                mode: DeletionMode::Trash,
                items_removed: 5,
            },
        );

        let event = &log.all()[0];
        assert_eq!(event.mode, Some(DeletionMode::Trash));
        assert_eq!(event.logical_bytes_removed, 0);
        assert_eq!(event.available_capacity_delta, None);
        assert_eq!(event.bytes_ready_to_reclaim, 1234);
    }
}
