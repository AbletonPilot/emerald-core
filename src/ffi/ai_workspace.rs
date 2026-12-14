//! AI Workspace across UniFFI: session metadata of one registered tool folder, the grouping by
//! project, and moving chosen session records to the Trash. Records carry no message text; the
//! engine never reads it.

use super::selected_dev_junk::SelectedTrashWording;
use super::*;
use crate::ai_workspace::{self, cleanup, Tool};
use crate::cleaner::{
    MutationCandidate, MutationCandidateSnapshot, MutationOperation, MutationPreview, MutationScope,
};
use crate::ffi::types::{FfiDevProjectEntry, FfiDevProjectRefusal, FfiDevProjectReview};
use crate::scanner::selected_dev_junk::open_relative;
use crate::scanner::selected_dev_projects::{Refusal, Tree};
use std::os::unix::fs::MetadataExt;
use std::time::{SystemTime, UNIX_EPOCH};

/// Receipt wording: tool label, item noun, progress message.
const WORDING: SelectedTrashWording = (
    "AI Workspace",
    "session record",
    "Moving selected session records to Trash",
);

/// One review covers at most this many records ("all of Codex" included).
const MAX_RECORDS: usize = 50_000;

/// One path of a reviewed record, as admitted; checked again right before it moves.
pub(super) struct StoredPart {
    path: PathBuf,
    relative: PathBuf,
    identity: FileIdentity,
    tree: Option<Tree>,
}

pub(super) struct StoredReview {
    captured_at: Instant,
    root_path: PathBuf,
    root_identity: FileIdentity,
    tool: Tool,
    candidates: HashMap<String, Vec<StoredPart>>,
    preview: Option<MutationPreview>,
}

fn denied() -> EmeraldError {
    EmeraldError::PermissionDenied {
        msg: "Selected AI Workspace review is unavailable or changed; scan again".into(),
    }
}

fn redact<T>(result: Result<T, EmeraldError>) -> Result<T, EmeraldError> {
    result.map_err(|error| match error {
        EmeraldError::IdentityChanged { .. } => EmeraldError::IdentityChanged {
            msg: "Selected AI tool folder changed; select it again".into(),
        },
        EmeraldError::InputUnavailable { .. } => EmeraldError::InputUnavailable {
            msg: "Selected AI tool folder is unavailable".into(),
        },
        _ => denied(),
    })
}

fn ffi_refusal(refusal: Refusal) -> FfiDevProjectRefusal {
    match refusal {
        Refusal::NotAllowed => FfiDevProjectRefusal::NotAllowed,
        Refusal::Protected => FfiDevProjectRefusal::Protected,
        Refusal::InUse => FfiDevProjectRefusal::InUse,
        Refusal::Changed => FfiDevProjectRefusal::Changed,
        Refusal::TooLarge => FfiDevProjectRefusal::TooLarge,
        Refusal::Unverifiable => FfiDevProjectRefusal::Unverifiable,
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiAiTool {
    ClaudeCode,
    Codex,
    VsCode,
    Cursor,
    Windsurf,
}

impl From<FfiAiTool> for Tool {
    fn from(tool: FfiAiTool) -> Self {
        match tool {
            FfiAiTool::ClaudeCode => Tool::ClaudeCode,
            FfiAiTool::Codex => Tool::Codex,
            FfiAiTool::VsCode => Tool::VsCode,
            FfiAiTool::Cursor => Tool::Cursor,
            FfiAiTool::Windsurf => Tool::Windsurf,
        }
    }
}

impl From<Tool> for FfiAiTool {
    fn from(tool: Tool) -> Self {
        match tool {
            Tool::ClaudeCode => FfiAiTool::ClaudeCode,
            Tool::Codex => FfiAiTool::Codex,
            Tool::VsCode => FfiAiTool::VsCode,
            Tool::Cursor => FfiAiTool::Cursor,
            Tool::Windsurf => FfiAiTool::Windsurf,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAiSession {
    pub tool: FfiAiTool,
    pub id: String,
    /// The session file (or editor workspace folder), relative to the chosen folder.
    pub file: String,
    /// The folder the session ran in; None when its head does not say.
    pub project: Option<String>,
    pub branch: Option<String>,
    pub version: Option<String>,
    /// Unix seconds.
    pub started: Option<i64>,
    /// Unix seconds: last activity (file modification time).
    pub modified: i64,
    pub bytes: u64,
    pub subagent_files: u32,
    /// 1 for a session (a Codex subagent run included), the chat count for an editor workspace.
    pub conversations: u32,
    /// A Codex subagent run: a session of its own, marked as one.
    #[uniffi(default = false)]
    pub subagent: bool,
    /// Written within the last hour (the file or anything that goes with it): the review
    /// refuses it, so it is shown locked and never chosen by a project's or a tool's check.
    #[uniffi(default = false)]
    pub in_use: bool,
}

impl From<ai_workspace::Session> for FfiAiSession {
    fn from(s: ai_workspace::Session) -> Self {
        Self {
            tool: s.tool.into(),
            id: s.id,
            file: s.file,
            project: s.project,
            branch: s.branch,
            version: s.version,
            started: s.started,
            modified: s.modified,
            bytes: s.bytes,
            subagent_files: s.subagent_files,
            conversations: s.conversations,
            subagent: s.subagent,
            in_use: s.in_use,
        }
    }
}

impl From<FfiAiSession> for ai_workspace::Session {
    fn from(s: FfiAiSession) -> Self {
        Self {
            tool: s.tool.into(),
            id: s.id,
            file: s.file,
            project: s.project,
            branch: s.branch,
            version: s.version,
            started: s.started,
            modified: s.modified,
            bytes: s.bytes,
            subagent_files: s.subagent_files,
            conversations: s.conversations,
            subagent: s.subagent,
            in_use: s.in_use,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAiScan {
    /// False when the chosen folder holds no session store for the tool.
    pub found_store: bool,
    pub sessions: Vec<FfiAiSession>,
    pub unlinked: u32,
    pub compressed: u32,
    pub compressed_bytes: u64,
    pub unreadable: u32,
    pub truncated: bool,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAiUsage {
    pub tool: FfiAiTool,
    pub conversations: u32,
    pub subagent_files: u32,
    pub bytes: u64,
    pub last_active: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAiProject {
    pub path: String,
    pub usage: Vec<FfiAiUsage>,
    pub bytes: u64,
    pub last_active: i64,
    pub branch: Option<String>,
}

#[uniffi::export]
impl EmeraldEngine {
    /// Session metadata in a registered Claude Code or Codex folder: heads only, read-only.
    pub fn scan_ai_workspace_selected_root(
        &self,
        authority_id: String,
        tool: FfiAiTool,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiAiScan, EmeraldError> {
        crate::ffi::safe_call(AssertUnwindSafe(|| {
            let root = self.resolve_selected_root(&authority_id)?;
            let progress = BoundedProgressSender::new(callback);
            let scan = ai_workspace::scan(
                root.path(),
                tool.into(),
                &|| cancel_token.is_cancelled(),
                &|current| {
                    progress.send(FfiProgressInfo {
                        current,
                        total: 0,
                        message: "reading".into(),
                        percentage: 0.0,
                    })
                },
            );
            Ok(match scan {
                Ok(scan) => FfiAiScan {
                    found_store: true,
                    sessions: scan.sessions.into_iter().map(Into::into).collect(),
                    unlinked: scan.unlinked,
                    compressed: scan.compressed,
                    compressed_bytes: scan.compressed_bytes,
                    unreadable: scan.unreadable,
                    truncated: scan.truncated,
                    cancelled: scan.cancelled,
                },
                Err(ai_workspace::NotSessionFolder) => FfiAiScan {
                    found_store: false,
                    sessions: Vec::new(),
                    unlinked: 0,
                    compressed: 0,
                    compressed_bytes: 0,
                    unreadable: 0,
                    truncated: false,
                    cancelled: false,
                },
            })
        }))
    }

    /// Sessions (and editor workspaces) grouped by project folder, most recent first.
    pub fn ai_workspace_projects(&self, sessions: Vec<FfiAiSession>) -> Vec<FfiAiProject> {
        let sessions: Vec<ai_workspace::Session> = sessions.into_iter().map(Into::into).collect();
        ai_workspace::projects(&sessions)
            .into_iter()
            .map(|p| FfiAiProject {
                path: p.path,
                usage: p
                    .usage
                    .into_iter()
                    .map(|u| FfiAiUsage {
                        tool: u.tool.into(),
                        conversations: u.conversations,
                        subagent_files: u.subagent_files,
                        bytes: u.bytes,
                        last_active: u.last_active,
                    })
                    .collect(),
                bytes: p.bytes,
                last_active: p.last_active,
                branch: p.branch,
            })
            .collect()
    }
}

#[uniffi::export]
impl EmeraldEngine {
    /// Admit session records of one tool, chosen in AI Workspace, to a review that
    /// `cleanup_ai_workspace_selected_root` moves to the Trash. `records` are the scan's
    /// relative paths: requests, not authority. Only a tool's session record (and what belongs
    /// to it) is admitted; login and settings files, links, excluded places and records written
    /// in the last hour are refused.
    pub fn review_ai_workspace_cleanup_selected_root(
        &self,
        authority_id: String,
        tool: FfiAiTool,
        records: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiDevProjectReview, EmeraldError> {
        redact(crate::ffi::safe_call(AssertUnwindSafe(|| {
            self.review_ai_workspace_inner(
                &authority_id,
                tool.into(),
                records,
                callback,
                cancel_token,
            )
        })))
    }

    /// Moves reviewed records to the Trash, never deleting them: each part is checked again
    /// (same identity, same contents, not written in the last hour) right before it moves.
    pub fn cleanup_ai_workspace_selected_root(
        &self,
        authority_id: String,
        review_id: String,
        candidate_ids: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        redact(crate::ffi::safe_call(AssertUnwindSafe(|| {
            self.cleanup_ai_workspace_inner(
                authority_id,
                review_id,
                candidate_ids,
                callback,
                cancel_token,
                None,
            )
        })))
    }
}

impl EmeraldEngine {
    fn review_ai_workspace_inner(
        &self,
        authority_id: &str,
        tool: Tool,
        requests: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiDevProjectReview, EmeraldError> {
        if requests.is_empty() || requests.len() > MAX_RECORDS {
            return Err(denied());
        }
        let root = self.resolve_selected_root(authority_id)?;
        let exclusions = self.path_exclusions()?;
        let review_id = Self::new_storage_candidate_id()?;
        {
            // A newer review of the same tool folder replaces an older one.
            let mut reviews = self
                .selected_ai_workspace_reviews
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            reviews.retain(|_, review| {
                review.captured_at.elapsed() <= Self::CLEANUP_PREVIEW_TTL
                    && !(review.root_path == root.path() && review.tool == tool)
            });
            if reviews.len() >= 16 {
                if let Some(oldest) = reviews
                    .iter()
                    .min_by_key(|(_, review)| review.captured_at)
                    .map(|(id, _)| id.clone())
                {
                    reviews.remove(&oldest);
                }
            }
            reviews.insert(
                review_id.clone(),
                StoredReview {
                    captured_at: Instant::now(),
                    root_path: root.path().to_owned(),
                    root_identity: root.identity().clone(),
                    tool,
                    candidates: HashMap::new(),
                    preview: None,
                },
            );
        }
        let progress = BoundedProgressSender::new(callback);
        let now = unix_now();
        let root_name = root.path().file_name().unwrap_or_default().to_owned();
        let mut cancelled = || cancel_token.is_cancelled();
        let mut entries = Vec::with_capacity(requests.len());
        let mut candidates = HashMap::new();
        let mut snapshots: Vec<(String, MutationCandidateSnapshot)> = Vec::new();
        for (index, request) in requests.iter().enumerate() {
            if index % 64 == 0 {
                progress.send(FfiProgressInfo {
                    current: index as u64,
                    total: requests.len() as u64,
                    message: "Checking selected session records".into(),
                    percentage: index as f64 / requests.len() as f64 * 100.0,
                });
            }
            let admitted = (|| {
                if requests[..index].contains(request) {
                    return Err(Refusal::NotAllowed);
                }
                let record = cleanup::admit(
                    root.handle(),
                    &root_name,
                    tool,
                    request,
                    now,
                    &mut cancelled,
                )?;
                let mut parts = Vec::new();
                let mut captured = Vec::new();
                for part in &record.parts {
                    let path = root.path().join(&part.relative);
                    if exclusions.touches(&path) {
                        return Err(Refusal::Protected);
                    }
                    let identity = FileIdentity::from_metadata(&part.metadata);
                    let bytes = part.tree.map_or(part.metadata.len(), |tree| tree.bytes);
                    captured.push(
                        MutationCandidateSnapshot::capture(
                            MutationCandidate::new(path.clone(), bytes),
                            identity.clone(),
                        )
                        .map_err(|_| Refusal::Unverifiable)?,
                    );
                    parts.push(StoredPart {
                        path,
                        relative: part.relative.clone(),
                        identity,
                        tree: part.tree,
                    });
                }
                Ok((record.bytes, parts, captured))
            })();
            entries.push(match admitted {
                Ok((bytes, parts, captured)) => {
                    let id = Self::new_storage_candidate_id()?;
                    snapshots.extend(captured.into_iter().map(|snapshot| (id.clone(), snapshot)));
                    candidates.insert(id.clone(), parts);
                    FfiDevProjectEntry {
                        candidate_id: Some(id),
                        logical_size: bytes,
                        refusal: None,
                        deletes_at_once: false,
                    }
                }
                Err(refusal) => FfiDevProjectEntry {
                    candidate_id: None,
                    logical_size: 0,
                    refusal: Some(ffi_refusal(refusal)),
                    deletes_at_once: false,
                },
            });
        }
        let writable = !root.is_read_only()
            && root
                .handle()
                .metadata()
                .is_ok_and(|m| !m.permissions().readonly());
        let capture = |snapshots: &[(String, MutationCandidateSnapshot)]| {
            MutationScope::confined_to(root.path()).and_then(|scope| {
                let snapshots: Vec<_> = snapshots
                    .iter()
                    .map(|(_, snapshot)| snapshot.clone())
                    .collect();
                // Conversations are the user's own: the Trash only, never deleted at once.
                Cleaner::new().capture_cleanup_preview_matching(
                    &snapshots,
                    &[MutationOperation::Trash],
                    scope,
                )
            })
        };
        let preview = (writable && !snapshots.is_empty() && !cancel_token.is_cancelled())
            .then(|| {
                capture(&snapshots).or_else(|_| {
                    // A record that changed since its check is refused as changed; it no longer
                    // turns cleanup off for every other record.
                    let failed: HashSet<String> = snapshots
                        .iter()
                        .filter(|item| capture(std::slice::from_ref(item)).is_err())
                        .map(|item| item.0.clone())
                        .collect();
                    snapshots.retain(|item| !failed.contains(&item.0));
                    for id in &failed {
                        candidates.remove(id);
                        if let Some(entry) = entries
                            .iter_mut()
                            .find(|entry| entry.candidate_id.as_deref() == Some(id.as_str()))
                        {
                            *entry = FfiDevProjectEntry {
                                candidate_id: None,
                                logical_size: 0,
                                refusal: Some(FfiDevProjectRefusal::Changed),
                                deletes_at_once: false,
                            };
                        }
                    }
                    capture(&snapshots)
                })
            })
            .and_then(Result::ok)
            .filter(|_| !candidates.is_empty())
            .filter(|_| self.resolve_selected_root(authority_id).is_ok());
        let mut reviews = self
            .selected_ai_workspace_reviews
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let stored = match (preview, reviews.get_mut(&review_id)) {
            (Some(preview), Some(stored)) => {
                stored.candidates = candidates;
                stored.preview = Some(preview);
                true
            }
            _ => {
                reviews.remove(&review_id);
                false
            }
        };
        Ok(FfiDevProjectReview {
            review_id,
            entries,
            cleanup_available: stored,
        })
    }

    pub(super) fn cleanup_ai_workspace_inner(
        &self,
        authority_id: String,
        review_id: String,
        candidate_ids: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
        fixture_trash: Option<&Path>,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        // Consume before validation: rejected, cancelled and failed requests cannot replay.
        let stored = self
            .selected_ai_workspace_reviews
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&review_id)
            .ok_or_else(denied)?;
        let root = self.resolve_selected_root(&authority_id)?;
        if root.is_read_only()
            || root
                .handle()
                .metadata()
                .map_err(|_| denied())?
                .permissions()
                .readonly()
            || stored.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
            || root.path() != stored.root_path
            || !stored.root_identity.matches_scope_root(root.identity())
            || candidate_ids.is_empty()
        {
            return Err(denied());
        }
        let mut seen = HashSet::new();
        let mut trash_items = Vec::new();
        for id in &candidate_ids {
            if !seen.insert(id.clone()) {
                return Err(denied());
            }
            let parts = stored.candidates.get(id).ok_or_else(denied)?;
            let mut paths = Vec::new();
            // Still the reviewed objects: same identity, size and modification time.
            for part in parts {
                let current = open_relative(root.handle(), &part.relative)
                    .map_err(|_| denied())?
                    .ok_or_else(denied)?;
                let metadata = current.metadata().map_err(|_| denied())?;
                if (!metadata.is_dir() && metadata.nlink() != 1)
                    || FileIdentity::from_metadata(&metadata) != part.identity
                {
                    return Err(denied());
                }
                paths.push(part.path.clone());
            }
            trash_items.push(paths);
        }
        let preview = stored.preview.ok_or_else(denied)?;
        let handle = root.handle().try_clone().map_err(|_| denied())?;
        // Each path with its whole record, the record's own path first.
        let parts: HashMap<&Path, (&StoredPart, &[StoredPart])> = candidate_ids
            .iter()
            .filter_map(|id| stored.candidates.get(id))
            .flat_map(|record| {
                record
                    .iter()
                    .map(move |part| (part.path.as_path(), (part, record.as_slice())))
            })
            .collect();
        let refused = |reason: &str| CleanError::UnsupportedTarget {
            path: "reviewed session record".into(),
            reason: reason.into(),
        };
        // Same object, same contents, not written in the last hour.
        let check = |stored: &StoredPart| -> Result<(), CleanError> {
            let part = cleanup::part(
                &handle,
                &stored.relative,
                stored.tree.is_some(),
                true,
                &mut || cancel_token.is_cancelled(),
            )
            .map_err(|_| refused("can no longer be verified"))?;
            if FileIdentity::from_metadata(&part.metadata) != stored.identity
                || part.tree != stored.tree
            {
                return Err(refused("changed after review"));
            }
            if cleanup::in_use(&part, unix_now()) {
                return Err(refused("written in the last hour"));
            }
            Ok(())
        };
        // Right before each move. Before a record's first path moves, every path of the record
        // is checked, so a record never goes in halves; the central path then proves each tree
        // is still the one reviewed.
        let readmit = |path: &Path| -> Result<(), CleanError> {
            let (part, record) = parts
                .get(path)
                .ok_or_else(|| refused("not part of the review"))?;
            if std::ptr::eq(*part, &record[0]) {
                record.iter().try_for_each(check)
            } else {
                check(part)
            }
        };
        self.execute_selected_preview(
            authority_id,
            preview,
            Vec::new(),
            trash_items,
            callback,
            cancel_token,
            fixture_trash,
            FfiFeature::AiWorkspaceClean,
            WORDING,
            readmit,
        )
    }
}

#[cfg(test)]
#[path = "ai_workspace_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "ai_workspace_cleanup_tests.rs"]
mod cleanup_tests;
