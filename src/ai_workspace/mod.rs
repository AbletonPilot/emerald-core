//! AI Workspace: metadata of AI coding tools' local session stores, grouped by the project
//! folder each session ran in. Only a file's head is read, and only the fields below are kept:
//! the JSON reader skips message bodies, prompts and code without storing them. The scan writes
//! nothing; `cleanup` admits the records a user chooses for the Trash. Store layouts and fields
//! follow agent-sessions (MIT, @555fbfd) and ccusage (MIT, @30b653f); no code is copied.

pub(crate) mod cleanup;

use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tool {
    ClaudeCode,
    Codex,
    VsCode,
    Cursor,
    Windsurf,
}

/// One session file (or, for an editor, one workspace) and what its head says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub tool: Tool,
    pub id: String,
    /// The session file, relative to the chosen folder (for Show in Finder).
    pub file: String,
    /// The folder the session ran in; None when the head does not say.
    pub project: Option<String>,
    pub branch: Option<String>,
    pub version: Option<String>,
    /// Unix seconds, from the session's own timestamp.
    pub started: Option<i64>,
    /// Unix seconds: the file's modification time, i.e. the last activity.
    pub modified: i64,
    /// The session file plus its subagent files.
    pub bytes: u64,
    pub subagent_files: u32,
    /// Conversations this entry stands for: 1 for a session, 0 for a subagent run, the chat
    /// count for an editor workspace.
    pub conversations: u32,
    /// A Codex subagent run (its rollout names a parent thread).
    pub subagent: bool,
    /// Written within the last hour (the session file or anything that goes with it).
    pub in_use: bool,
}

#[derive(Debug, Default)]
pub struct Scan {
    pub sessions: Vec<Session>,
    /// Sessions whose head names no folder.
    pub unlinked: u32,
    /// Codex rollouts compressed after a week (`.jsonl.zst`): counted, not opened.
    pub compressed: u32,
    pub compressed_bytes: u64,
    pub unreadable: u32,
    pub truncated: bool,
    pub cancelled: bool,
}

/// The chosen folder holds no session store for that tool.
#[derive(Debug)]
pub struct NotSessionFolder;

/// Codex's first line embeds its instructions (about 19 KB today), so the head may be long.
pub(crate) const HEAD_BYTES: u64 = 2 * 1024 * 1024;
pub(crate) const HEAD_LINES: usize = 300;
const MAX_FILES: usize = 200_000;
const PROGRESS_EVERY: u64 = 64;

/// Session folders under the chosen root: the store itself, or its parent (`~/.claude`,
/// `~/.config/claude`, `~/.codex`). Credentials and history next to them are never entered.
fn session_dirs(root: &Path, tool: Tool) -> Vec<PathBuf> {
    let names: &[&str] = match tool {
        Tool::ClaudeCode => &["projects"],
        Tool::Codex => &["sessions", "archived_sessions"],
        Tool::VsCode | Tool::Cursor | Tool::Windsurf => &[],
    };
    let is_dir = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_dir());
    if root
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| names.contains(&n))
    {
        return vec![root.to_path_buf()];
    }
    names
        .iter()
        .map(|n| root.join(n))
        .filter(|p| is_dir(p))
        .collect()
}

fn open(path: &Path) -> Option<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()
}

fn modified_secs(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

fn epoch(value: &Value) -> Option<i64> {
    match value {
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|t| t.timestamp()),
        Value::Number(n) => n
            .as_f64()
            .map(|v| if v > 1e12 { v / 1000.0 } else { v } as i64),
        _ => None,
    }
}

/// Up to `HEAD_LINES` lines within `HEAD_BYTES`; a line cut by the limit fails to parse.
fn head_lines(file: File) -> impl Iterator<Item = Vec<u8>> {
    let mut reader = BufReader::new(file.take(HEAD_BYTES));
    std::iter::from_fn(move || {
        let mut line = Vec::new();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(line),
        }
    })
    .take(HEAD_LINES)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeLine {
    session_id: Option<String>,
    cwd: Option<String>,
    /// Older builds (v1.x) named the folder `project`.
    project: Option<String>,
    timestamp: Option<Value>,
    git_branch: Option<String>,
    version: Option<String>,
}

/// The first line naming a folder wins; earlier lines (permission mode, summaries) may only
/// carry the session id.
fn claude_head(file: File) -> ClaudeLine {
    let mut meta = ClaudeLine::default();
    for line in head_lines(file) {
        let Ok(parsed) = serde_json::from_slice::<ClaudeLine>(&line) else {
            continue;
        };
        meta.session_id = meta.session_id.or(parsed.session_id);
        meta.version = meta.version.or(parsed.version);
        meta.git_branch = meta.git_branch.or(parsed.git_branch);
        if let Some(folder) = parsed.cwd.or(parsed.project).filter(|p| p.starts_with('/')) {
            meta.cwd = Some(folder);
            meta.timestamp = parsed.timestamp.or(meta.timestamp);
            break;
        }
        meta.timestamp = meta.timestamp.or(parsed.timestamp);
    }
    meta
}

#[derive(Deserialize)]
struct CodexLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    payload: Option<CodexMeta>,
}

#[derive(Deserialize)]
struct CodexMeta {
    id: Option<String>,
    cwd: Option<String>,
    timestamp: Option<Value>,
    cli_version: Option<String>,
    git: Option<CodexGit>,
    source: Option<Value>,
    parent_thread_id: Option<String>,
}

#[derive(Deserialize)]
struct CodexGit {
    branch: Option<String>,
}

/// Line 1 is `session_meta` since 0.50; older rollouts have none and stay unlinked.
fn codex_head(file: File) -> Option<CodexMeta> {
    let line = head_lines(file).next()?;
    let parsed: CodexLine = serde_json::from_slice(&line).ok()?;
    (parsed.kind.as_deref() == Some("session_meta"))
        .then_some(parsed.payload)
        .flatten()
}

struct Entry {
    path: PathBuf,
    /// What a cleanup of this record moves, measured as the review measures it.
    bytes: u64,
    modified: i64,
    /// The newest modification time of the record and of everything that goes with it.
    newest: i64,
    subagent_files: u32,
    /// A compressed Codex rollout: listed by name, size and time, never opened.
    compressed: bool,
}

fn jsonl_files(dir: &Path) -> impl Iterator<Item = walkdir::DirEntry> {
    walkdir::WalkDir::new(dir)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
}

/// Claude: `projects/<encoded>/<id>.jsonl`, its subagents in `projects/<encoded>/<id>/**`.
fn claude_entries(dir: &Path, cancelled: &dyn Fn() -> bool, out: &mut Vec<Entry>) -> bool {
    for project in walkdir::WalkDir::new(dir)
        .min_depth(1)
        .max_depth(1)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_dir())
    {
        for file in walkdir::WalkDir::new(project.path())
            .min_depth(1)
            .max_depth(1)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_file())
        {
            if cancelled() || out.len() >= MAX_FILES {
                return false;
            }
            let name = file.file_name().to_string_lossy();
            if !name.ends_with(".jsonl") || name == "journal.jsonl" {
                continue;
            }
            let Ok(meta) = file.metadata() else { continue };
            let (mut bytes, mut newest, mut subagent_files) = (meta.len(), modified_secs(&meta), 0);
            let stem = name.trim_end_matches(".jsonl");
            // The session's own folder goes with it to the Trash when its name is a session id:
            // every file in it counts, as the review counts it.
            let folder = project.path().join(stem);
            let goes_with_it = cleanup::is_session_id(stem);
            if goes_with_it {
                if let Ok(folder_meta) = std::fs::symlink_metadata(&folder) {
                    if folder_meta.is_dir() {
                        newest = newest.max(modified_secs(&folder_meta));
                    }
                }
            }
            for sub in jsonl_files(&folder) {
                let Ok(sub_meta) = sub.metadata() else {
                    continue;
                };
                if goes_with_it {
                    bytes += sub_meta.len();
                    newest = newest.max(modified_secs(&sub_meta));
                }
                if sub.file_name().to_string_lossy().ends_with(".jsonl") {
                    subagent_files += 1;
                }
            }
            out.push(Entry {
                path: file.into_path(),
                bytes,
                modified: modified_secs(&meta),
                newest,
                subagent_files,
                compressed: false,
            });
        }
    }
    true
}

/// Codex: `sessions/YYYY/MM/DD/rollout-*.jsonl` and `archived_sessions/`; a `.jsonl.zst`
/// with no plain twin is counted and listed without being opened.
fn codex_entries(
    dir: &Path,
    cancelled: &dyn Fn() -> bool,
    out: &mut Vec<Entry>,
    scan: &mut Scan,
) -> bool {
    for file in jsonl_files(dir) {
        if cancelled() || out.len() >= MAX_FILES {
            return false;
        }
        let name = file.file_name().to_string_lossy().into_owned();
        let Ok(meta) = file.metadata() else { continue };
        let compressed = name.ends_with(".jsonl.zst");
        if compressed {
            let stem = name.trim_end_matches(".jsonl.zst");
            if file.path().with_file_name(format!("{stem}.jsonl")).exists() {
                continue;
            }
            scan.compressed += 1;
            scan.compressed_bytes += meta.len();
        } else if !name.ends_with(".jsonl") {
            continue;
        }
        // A plain rollout takes its compressed twin with it.
        let twin = (!compressed)
            .then(|| {
                std::fs::symlink_metadata(file.path().with_file_name(format!("{name}.zst"))).ok()
            })
            .flatten()
            .filter(std::fs::Metadata::is_file);
        out.push(Entry {
            path: file.into_path(),
            bytes: meta.len() + twin.as_ref().map_or(0, std::fs::Metadata::len),
            modified: modified_secs(&meta),
            newest: modified_secs(&meta).max(twin.as_ref().map_or(i64::MIN, modified_secs)),
            subagent_files: 0,
            compressed,
        });
    }
    true
}

pub fn scan(
    root: &Path,
    tool: Tool,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(u64),
) -> Result<Scan, NotSessionFolder> {
    let dirs = session_dirs(root, tool);
    if dirs.is_empty() {
        return Err(NotSessionFolder);
    }
    let mut scan = Scan::default();
    let mut entries = Vec::new();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64);
    for dir in &dirs {
        let complete = match tool {
            Tool::ClaudeCode => claude_entries(dir, cancelled, &mut entries),
            _ => codex_entries(dir, cancelled, &mut entries, &mut scan),
        };
        if !complete {
            scan.truncated = entries.len() >= MAX_FILES;
            break;
        }
    }
    for (index, entry) in entries.into_iter().enumerate() {
        if cancelled() {
            break;
        }
        if (index as u64).is_multiple_of(PROGRESS_EVERY) {
            progress(index as u64);
        }
        let stem = entry
            .path
            .file_name()
            .map(|n| {
                let name = n.to_string_lossy();
                name.trim_end_matches(".zst")
                    .trim_end_matches(".jsonl")
                    .to_string()
            })
            .unwrap_or_default();
        let relative = entry
            .path
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut session = Session {
            tool,
            id: stem,
            file: relative,
            project: None,
            branch: None,
            version: None,
            started: None,
            modified: entry.modified,
            bytes: entry.bytes,
            subagent_files: entry.subagent_files,
            conversations: 1,
            subagent: false,
            // As the review refuses it; a time in the future counts as now.
            in_use: now.saturating_sub(entry.newest) < cleanup::IN_USE_SECONDS,
        };
        if entry.compressed {
            scan.sessions.push(session);
            continue;
        }
        let Some(file) = open(&entry.path) else {
            scan.unreadable += 1;
            continue;
        };
        match tool {
            Tool::ClaudeCode => {
                let head = claude_head(file);
                session.id = head.session_id.unwrap_or(session.id);
                session.project = head.cwd;
                session.branch = head.git_branch.filter(|b| !b.is_empty());
                session.version = head.version;
                session.started = head.timestamp.as_ref().and_then(epoch);
            }
            _ => {
                if let Some(meta) = codex_head(file) {
                    let subagent = meta.parent_thread_id.is_some()
                        || meta
                            .source
                            .as_ref()
                            .is_some_and(|s| s.get("subagent").is_some());
                    session.id = meta.id.unwrap_or(session.id);
                    session.project = meta.cwd.filter(|p| p.starts_with('/'));
                    session.branch = meta.git.and_then(|g| g.branch);
                    session.version = meta.cli_version;
                    session.started = meta.timestamp.as_ref().and_then(epoch);
                    // A subagent run is a session of its own (one record, one Trash move).
                    if subagent {
                        session.subagent = true;
                        session.subagent_files = 1;
                    }
                }
            }
        }
        scan.unlinked += u32::from(session.project.is_none());
        scan.sessions.push(session);
    }
    scan.cancelled = cancelled();
    if scan.cancelled {
        scan.sessions.clear();
    }
    Ok(scan)
}

/// One tool's share of a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub tool: Tool,
    pub conversations: u32,
    pub subagent_files: u32,
    pub bytes: u64,
    pub last_active: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub path: String,
    pub usage: Vec<Usage>,
    pub bytes: u64,
    pub last_active: i64,
    /// The branch of the latest session that names one.
    pub branch: Option<String>,
}

/// Sessions grouped by the folder they ran in, most recent first. Unlinked ones are left out.
pub fn projects(sessions: &[Session]) -> Vec<Project> {
    let mut grouped: BTreeMap<&str, BTreeMap<Tool, Usage>> = BTreeMap::new();
    let mut branches: BTreeMap<&str, (i64, &str)> = BTreeMap::new();
    for session in sessions {
        let Some(path) = session.project.as_deref() else {
            continue;
        };
        let path = match path.trim_end_matches('/') {
            "" => "/",
            trimmed => trimmed,
        };
        let usage = grouped
            .entry(path)
            .or_default()
            .entry(session.tool)
            .or_insert(Usage {
                tool: session.tool,
                conversations: 0,
                subagent_files: 0,
                bytes: 0,
                last_active: 0,
            });
        usage.conversations += session.conversations;
        usage.subagent_files += session.subagent_files;
        usage.bytes += session.bytes;
        usage.last_active = usage.last_active.max(session.modified);
        if let Some(branch) = session.branch.as_deref() {
            let latest = branches.entry(path).or_insert((i64::MIN, branch));
            if session.modified >= latest.0 {
                *latest = (session.modified, branch);
            }
        }
    }
    let mut projects: Vec<Project> = grouped
        .into_iter()
        .map(|(path, usage)| {
            let usage: Vec<Usage> = usage.into_values().collect();
            Project {
                path: path.to_string(),
                bytes: usage.iter().map(|u| u.bytes).sum(),
                last_active: usage.iter().map(|u| u.last_active).max().unwrap_or(0),
                branch: branches.get(path).map(|(_, b)| b.to_string()),
                usage,
            }
        })
        .collect();
    projects.sort_by(|a, b| b.last_active.cmp(&a.last_active).then(a.path.cmp(&b.path)));
    projects
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
