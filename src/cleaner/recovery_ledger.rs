//! Durable record of objects a cleanup left in its private stage because putting them back
//! was not provably safe (another object took the original name, or the staged entry is no
//! longer the approved one). JSON Lines next to the activity log, but never pruned or
//! cleared with it. Resolving a record only hides it; nothing on disk is touched.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Event {
    /// Written before the ownership rename, so an interrupted run still leaves a way back.
    Staged(Entry),
    /// Put back or moved on as planned.
    Settled { id: String },
    /// Left in the stage because putting it back was not safe.
    Retained(Entry),
    /// The user handled it.
    Resolved { id: String, recorded_at: u64 },
    /// Emerald moved this to the Trash, which gave it this location.
    Trashed(TrashEntry),
    /// Emerald put a trashed item back where it came from.
    Restored { id: String, recorded_at: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TrashEntry {
    id: String,
    recorded_at: u64,
    original_path: PathBuf,
    trash_path: PathBuf,
    device: u64,
    inode: u64,
    directory: bool,
    bytes: u64,
}

/// Trash records kept through compaction, newest first.
const KEEP_TRASH_RECORDS: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    id: String,
    recorded_at: u64,
    original_path: PathBuf,
    recovery_path: PathBuf,
    device: u64,
    inode: u64,
    directory: bool,
}

/// A staged object that was neither settled nor marked as handled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Record {
    pub id: String,
    pub recorded_at: u64,
    pub original_path: PathBuf,
    pub recovery_path: PathBuf,
    /// False when the run stopped before deciding (for example the app quit mid-move).
    pub retained: bool,
}

#[cfg(test)]
thread_local! {
    static TEST_PATH: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Above this size the ledger is rewritten with only its open records.
const COMPACT_ABOVE_BYTES: u64 = 256 * 1024;

/// Tests write nowhere unless they choose a file; the app writes in its data directory.
fn ledger_path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        TEST_PATH.with(|path| path.borrow().clone())
    }
    #[cfg(not(test))]
    {
        if let Some(path) = std::env::var_os("EMERALD_RECOVERY_LEDGER").filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(path));
        }
        crate::config::Config::data_dir()
            .ok()
            .map(|dir| dir.join("cleanup-recovery.jsonl"))
    }
}

#[cfg(test)]
pub(crate) struct TestLedger;

#[cfg(test)]
impl Drop for TestLedger {
    fn drop(&mut self) {
        TEST_PATH.with(|path| *path.borrow_mut() = None);
    }
}

#[cfg(test)]
pub(crate) fn use_path_for_tests(path: PathBuf) -> TestLedger {
    TEST_PATH.with(|slot| *slot.borrow_mut() = Some(path));
    TestLedger
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Serializes this process's appends, reads and compaction.
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `durable` syncs the line to disk; the per-item staged/settled pair skips that cost.
fn append(event: &Event, durable: bool) -> bool {
    let Some(path) = ledger_path() else {
        return false;
    };
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > COMPACT_ABOVE_BYTES) {
        compact(&path);
    }
    let written = serde_json::to_string(event).ok().and_then(|line| {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok()?;
        file.write_all(format!("{line}\n").as_bytes()).ok()?;
        if durable {
            file.sync_data().ok()?;
        }
        Some(())
    });
    written.is_some()
}

pub(crate) struct Staged<'a> {
    pub id: &'a str,
    pub original: &'a Path,
    pub recovery: &'a Path,
    pub device: u64,
    pub inode: u64,
    pub directory: bool,
}

impl Staged<'_> {
    fn entry(&self) -> Entry {
        Entry {
            id: self.id.to_string(),
            recorded_at: now(),
            original_path: self.original.to_path_buf(),
            recovery_path: self.recovery.to_path_buf(),
            device: self.device,
            inode: self.inode,
            directory: self.directory,
        }
    }
}

pub(crate) fn record_staged(staged: &Staged) {
    if !append(&Event::Staged(staged.entry()), false) && ledger_path().is_some() {
        tracing::warn!("cleanup stage could not be recorded before moving");
    }
}

pub(crate) fn record_settled(id: &str) {
    append(&Event::Settled { id: id.to_string() }, false);
}

pub(crate) fn record_retained(staged: &Staged) {
    if !append(&Event::Retained(staged.entry()), true) && ledger_path().is_some() {
        tracing::error!(recovery = %staged.recovery.display(), "retained cleanup object could not be recorded durably");
    }
}

/// The still-open events, in order: a staged or retained entry neither settled nor resolved.
fn open_events(path: &Path) -> Vec<Event> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut open: Vec<Event> = Vec::new();
    for event in text
        .lines()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
    {
        let id = match &event {
            Event::Staged(entry) | Event::Retained(entry) => entry.id.clone(),
            Event::Settled { id } | Event::Resolved { id, .. } => id.clone(),
            Event::Trashed(_) | Event::Restored { .. } => continue,
        };
        open.retain(|kept| !matches!(kept, Event::Staged(e) | Event::Retained(e) if e.id == id));
        if matches!(event, Event::Staged(_) | Event::Retained(_)) {
            open.push(event);
        }
    }
    open
}

/// Rewrites the ledger with only its open events; on any failure the old file stays.
fn compact(path: &Path) {
    let mut kept = open_events(path);
    for (entry, restored) in trash_entries(path)
        .into_iter()
        .take(KEEP_TRASH_RECORDS)
        .rev()
    {
        let id = entry.id.clone();
        kept.push(Event::Trashed(entry));
        if let Some(recorded_at) = restored {
            kept.push(Event::Restored { id, recorded_at });
        }
    }
    let lines: Vec<String> = kept
        .iter()
        .filter_map(|event| serde_json::to_string(event).ok())
        .collect();
    let temporary = path.with_extension("jsonl.compacting");
    let written = std::fs::write(
        &temporary,
        lines.iter().map(|l| format!("{l}\n")).collect::<String>(),
    )
    .and_then(|()| std::fs::File::open(&temporary)?.sync_all())
    .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// Trash entries newest first, each with when it was restored, if it was.
fn trash_entries(path: &Path) -> Vec<(TrashEntry, Option<u64>)> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut entries: Vec<(TrashEntry, Option<u64>)> = Vec::new();
    for event in text
        .lines()
        .filter_map(|line| serde_json::from_str::<Event>(line).ok())
    {
        match event {
            Event::Trashed(entry) => entries.push((entry, None)),
            Event::Restored { id, recorded_at } => {
                if let Some(found) = entries.iter_mut().rev().find(|(e, _)| e.id == id) {
                    found.1 = Some(recorded_at);
                }
            }
            _ => {}
        }
    }
    entries.reverse();
    entries
}

pub(crate) struct Trashed<'a> {
    pub original: &'a Path,
    pub trash: &'a Path,
    pub device: u64,
    pub inode: u64,
    pub directory: bool,
    pub bytes: u64,
}

/// An item Emerald moved to the Trash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrashRecord {
    pub id: String,
    pub moved_at: u64,
    pub original_path: PathBuf,
    pub trash_path: PathBuf,
    pub device: u64,
    pub inode: u64,
    pub directory: bool,
    pub bytes: u64,
    pub restored: bool,
}

pub(crate) fn record_trashed(trashed: &Trashed) {
    let recorded_at = now();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let entry = TrashEntry {
        id: format!(
            "trash-{:x}-{:x}-{recorded_at:x}{nanos:08x}",
            trashed.device, trashed.inode
        ),
        recorded_at,
        original_path: trashed.original.to_path_buf(),
        trash_path: trashed.trash.to_path_buf(),
        device: trashed.device,
        inode: trashed.inode,
        directory: trashed.directory,
        bytes: trashed.bytes,
    };
    if !append(&Event::Trashed(entry), true) && ledger_path().is_some() {
        tracing::warn!("Trash location could not be recorded");
    }
}

/// Items Emerald moved to the Trash, newest first, at most `limit`.
pub(crate) fn trash_records(limit: usize) -> Vec<TrashRecord> {
    let Some(path) = ledger_path() else {
        return Vec::new();
    };
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    trash_entries(&path)
        .into_iter()
        .take(limit)
        .map(|(entry, restored)| TrashRecord {
            id: entry.id,
            moved_at: entry.recorded_at,
            original_path: entry.original_path,
            trash_path: entry.trash_path,
            device: entry.device,
            inode: entry.inode,
            directory: entry.directory,
            bytes: entry.bytes,
            restored: restored.is_some(),
        })
        .collect()
}

/// The record if it exists and was not restored yet.
pub(crate) fn open_trash_record(id: &str) -> Option<TrashRecord> {
    trash_records(KEEP_TRASH_RECORDS)
        .into_iter()
        .find(|record| record.id == id && !record.restored)
}

pub(crate) fn record_restored(id: &str) -> bool {
    append(
        &Event::Restored {
            id: id.to_string(),
            recorded_at: now(),
        },
        true,
    )
}

/// Unsettled, unresolved records, newest first. Unreadable lines are skipped.
pub(crate) fn unresolved() -> Vec<Record> {
    let Some(path) = ledger_path() else {
        return Vec::new();
    };
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut records: Vec<Record> = open_events(&path)
        .into_iter()
        .filter_map(|event| {
            let (entry, retained) = match event {
                Event::Staged(entry) => (entry, false),
                Event::Retained(entry) => (entry, true),
                _ => return None,
            };
            Some(Record {
                id: entry.id,
                recorded_at: entry.recorded_at,
                original_path: entry.original_path,
                recovery_path: entry.recovery_path,
                retained,
            })
        })
        .collect();
    records.reverse();
    records
}

/// Hides an unresolved record after the user handled it; false for unknown ids.
pub(crate) fn resolve(id: &str) -> bool {
    unresolved().iter().any(|record| record.id == id)
        && append(
            &Event::Resolved {
                id: id.to_string(),
                recorded_at: now(),
            },
            true,
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staged(id: &str) -> Staged<'static> {
        Staged {
            id: Box::leak(id.to_string().into_boxed_str()),
            original: Path::new("/p/node_modules"),
            recovery: Path::new("/p/.emerald-stage-x/node_modules"),
            device: 1,
            inode: 2,
            directory: true,
        }
    }

    #[test]
    fn settled_entries_do_not_grow_the_ledger_without_bound() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("recovery.jsonl");
        let _ledger = use_path_for_tests(path.clone());
        record_retained(&staged("kept"));
        for index in 0..5_000 {
            let id = format!("done-{index}");
            record_staged(&staged(&id));
            record_settled(&id);
        }
        assert!(std::fs::metadata(&path).unwrap().len() < 2 * COMPACT_ABOVE_BYTES);
        let open = unresolved();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, "kept");
        assert!(open[0].retained);
    }
}
