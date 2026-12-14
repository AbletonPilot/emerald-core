//! Which AI Workspace records may go to the Trash: a session record the scan lists, and
//! nothing else. Each tool has one allowed shape inside its store; any other path is refused.
//! Login and settings files (as the path or anywhere inside a record's folder), the stores
//! themselves, links, and records written in the last hour (a session that may still be
//! running) are never admitted.

use super::Tool;
use crate::scanner::filesystem_inventory::open_descriptor_child;
use crate::scanner::selected_dev_junk::open_relative;
use crate::scanner::selected_dev_projects::{self as projects, Refusal, Tree};
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// A record written within this many seconds may belong to a session still running.
pub(crate) const IN_USE_SECONDS: i64 = 60 * 60;

/// The tools' login and settings files: refused wherever they appear in a request.
const PROTECTED_NAMES: &[&str] = &[
    "auth.json",
    "config.toml",
    "config.json",
    "settings.json",
    "settings.local.json",
    "credentials",
    "credentials.json",
    ".credentials.json",
    "keybindings.json",
    "mcp.json",
];

/// One path of a record: the session file, or a folder or twin that belongs to it.
pub(crate) struct Part {
    pub relative: PathBuf,
    pub metadata: Metadata,
    /// For a folder: what it held, compared again right before the move.
    pub tree: Option<Tree>,
}

pub(crate) struct Record {
    /// The requested record first, then what belongs to it.
    pub parts: Vec<Part>,
    pub bytes: u64,
}

/// The record a request names, with what belongs to it, if the request is one.
/// `root_name` is the chosen folder's own name (`.claude`, `projects`, `sessions`, `Library`).
pub(crate) fn admit(
    root: &File,
    root_name: &OsStr,
    tool: Tool,
    request: &str,
    now: i64,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Record, Refusal> {
    let relative = projects::parse_request(request).ok_or(Refusal::NotAllowed)?;
    if relative.iter().any(is_protected_name) {
        return Err(Refusal::Protected);
    }
    let (companion, is_folder) = shape(tool, root_name, &relative)?;
    let mut parts = vec![part(root, &relative, is_folder, true, cancelled)?];
    if tool.is_editor() {
        // An editor's workspace names its folder in `workspace.json`; without one it is not
        // a workspace the scan listed.
        let folder = open_relative(root, &relative)
            .map_err(|_| Refusal::Unverifiable)?
            .ok_or(Refusal::NotAllowed)?;
        let marker = open_descriptor_child(&folder, OsStr::new("workspace.json"))
            .map_err(|_| Refusal::NotAllowed)?
            .ok_or(Refusal::NotAllowed)?;
        if !marker
            .metadata()
            .map_err(|_| Refusal::Unverifiable)?
            .is_file()
        {
            return Err(Refusal::NotAllowed);
        }
    }
    if let Some(companion) = companion {
        match part(root, &companion, !tool_twin_is_file(tool), false, cancelled) {
            Ok(part) => parts.push(part),
            Err(Refusal::Changed) => {}
            Err(refusal) => return Err(refusal),
        }
    }
    if parts.iter().any(|part| in_use(part, now)) {
        return Err(Refusal::InUse);
    }
    let bytes = parts
        .iter()
        .map(|part| part.tree.map_or(part.metadata.len(), |tree| tree.bytes))
        .sum();
    Ok(Record { parts, bytes })
}

impl Tool {
    pub(crate) fn is_editor(self) -> bool {
        matches!(self, Tool::VsCode | Tool::Cursor | Tool::Windsurf)
    }
}

/// Codex's companion is the compressed twin (a file); Claude's is the session's folder.
fn tool_twin_is_file(tool: Tool) -> bool {
    tool == Tool::Codex
}

fn is_protected_name(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_lowercase();
    PROTECTED_NAMES.contains(&name.as_str())
}

/// The allowed shape of a record for `tool`: what belongs to it, and whether it is a folder.
fn shape(
    tool: Tool,
    root_name: &OsStr,
    relative: &Path,
) -> Result<(Option<PathBuf>, bool), Refusal> {
    let names: Vec<&str> = relative
        .iter()
        .map(|name| name.to_str().ok_or(Refusal::NotAllowed))
        .collect::<Result<_, _>>()?;
    let root_name = root_name.to_str().unwrap_or_default();
    // Inside the store: the chosen folder is the store itself, or holds it under its name.
    let inside = |stores: &[&str]| -> Option<usize> {
        if stores.contains(&root_name) {
            Some(0)
        } else {
            names
                .first()
                .is_some_and(|first| stores.contains(first))
                .then_some(1)
        }
    };
    let file_name = *names.last().ok_or(Refusal::NotAllowed)?;
    match tool {
        // `projects/<project>/<id>.jsonl`; a session id's own folder `<id>/` (its subagents)
        // goes with it. Any other folder beside it, Claude's `memory/` included, stays.
        Tool::ClaudeCode => {
            let start = inside(&["projects"]).ok_or(Refusal::NotAllowed)?;
            let stem = file_name
                .strip_suffix(".jsonl")
                .filter(|stem| !stem.is_empty() && file_name != "journal.jsonl")
                .ok_or(Refusal::NotAllowed)?;
            if names.len() - start != 2 {
                return Err(Refusal::NotAllowed);
            }
            Ok((
                is_session_id(stem).then(|| relative.with_file_name(stem)),
                false,
            ))
        }
        // `sessions/YYYY/MM/DD/<rollout>.jsonl[.zst]` or `archived_sessions/<rollout>...`; a plain
        // rollout takes its compressed twin with it.
        Tool::Codex => {
            let start = inside(&["sessions", "archived_sessions"]).ok_or(Refusal::NotAllowed)?;
            if !(1..=4).contains(&(names.len() - start)) || !file_name.starts_with("rollout-") {
                return Err(Refusal::NotAllowed);
            }
            if let Some(stem) = file_name.strip_suffix(".jsonl.zst") {
                return if stem.is_empty() {
                    Err(Refusal::NotAllowed)
                } else {
                    Ok((None, false))
                };
            }
            match file_name.strip_suffix(".jsonl") {
                Some(stem) if !stem.is_empty() => Ok((
                    Some(relative.with_file_name(format!("{file_name}.zst"))),
                    false,
                )),
                _ => Err(Refusal::NotAllowed),
            }
        }
        // `Application Support/<app>/User/workspaceStorage/<workspace>`: the whole workspace.
        Tool::VsCode | Tool::Cursor | Tool::Windsurf => {
            let app = match tool {
                Tool::VsCode => "Code",
                Tool::Cursor => "Cursor",
                _ => "Windsurf",
            };
            match names.as_slice() {
                ["Application Support", folder, "User", "workspaceStorage", workspace]
                    if *folder == app && !workspace.is_empty() =>
                {
                    Ok((None, true))
                }
                _ => Err(Refusal::NotAllowed),
            }
        }
    }
}

/// Written within the last hour, inside too for a folder. A time in the future counts as now,
/// so a clock that moved never makes a session look old.
pub(crate) fn in_use(part: &Part, now: i64) -> bool {
    let newest = part.tree.map_or(part.metadata.mtime(), |tree| {
        tree.newest.max(part.metadata.mtime())
    });
    now.saturating_sub(newest) < IN_USE_SECONDS
}

/// A Claude session id: `8-4-4-4-12` hexadecimal digits.
pub(crate) fn is_session_id(stem: &str) -> bool {
    let groups: Vec<&str> = stem.split('-').collect();
    groups.len() == 5
        && groups.iter().zip([8, 4, 4, 4, 12]).all(|(group, length)| {
            group.len() == length && group.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

/// Opens one path without following links; a folder is walked so a change inside shows, and
/// refused whole when it holds a login or settings file. A missing companion is `Changed` (the
/// caller skips it); a missing record is `NotAllowed`. Also used again right before the move.
pub(crate) fn part(
    root: &File,
    relative: &Path,
    folder: bool,
    required: bool,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Part, Refusal> {
    let missing = if required {
        Refusal::NotAllowed
    } else {
        Refusal::Changed
    };
    let file = match open_relative(root, relative) {
        Ok(Some(file)) => file,
        // A link or a special file at this place.
        Ok(None) => return Err(Refusal::NotAllowed),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(missing),
        Err(_) => return Err(Refusal::Unverifiable),
    };
    let metadata = file.metadata().map_err(|_| Refusal::Unverifiable)?;
    let tree = if folder {
        if !metadata.is_dir() {
            return Err(Refusal::NotAllowed);
        }
        Some(projects::inspect_refusing(
            &file,
            &is_protected_name,
            cancelled,
            &mut |_| {},
        )?)
    } else {
        // A hard-linked file has another name somewhere else: not this record's to move.
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(Refusal::NotAllowed);
        }
        None
    };
    Ok(Part {
        relative: relative.to_path_buf(),
        metadata,
        tree,
    })
}
