//! Opaque reviews for selected Mail Downloads copies.
use super::*;
use crate::cleaner::{
    MutationCandidate, MutationCandidateSnapshot, MutationOperation, MutationPreview, MutationScope,
};
use crate::ffi::types::{
    FfiMailLocationState, FfiMailLocationStatus, FfiMailScanScope, FfiSelectedMailItem,
    FfiSelectedMailReview,
};
use crate::scanner::selected_dev_junk::open_relative;
use crate::scanner::selected_mail as scanner;
use std::os::unix::fs::MetadataExt;

pub(super) struct StoredReview {
    captured_at: Instant,
    root_path: PathBuf,
    root_identity: FileIdentity,
    candidates: HashMap<String, (PathBuf, FileIdentity)>,
    preview: Option<MutationPreview>,
}

fn denied() -> EmeraldError {
    EmeraldError::PermissionDenied {
        msg: "Selected Mail copies review is unavailable or changed; scan again".into(),
    }
}

fn admitted_target_identity(
    root_handle: &std::fs::File,
    root_path: &Path,
    path: &Path,
) -> Result<FileIdentity, EmeraldError> {
    scanner::validate_package_ancestors(root_handle, root_path).map_err(|_| denied())?;
    let relative = path.strip_prefix(root_path).map_err(|_| denied())?;
    let parent = scanner::open_package_free_relative(
        root_handle,
        root_path,
        relative.parent().ok_or_else(denied)?,
    )
    .map_err(|_| denied())?;
    let current = open_relative(&parent, Path::new(relative.file_name().ok_or_else(denied)?))
        .map_err(|_| denied())?
        .ok_or_else(denied)?;
    let metadata = current.metadata().map_err(|_| denied())?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(denied());
    }
    Ok(FileIdentity::from_metadata(&metadata))
}

fn redact<T>(result: Result<T, EmeraldError>) -> Result<T, EmeraldError> {
    result.map_err(|error| match error {
        EmeraldError::IdentityChanged { .. } => EmeraldError::IdentityChanged {
            msg: "Selected Mail copies folder changed; select it again".into(),
        },
        EmeraldError::InputUnavailable { .. } => EmeraldError::InputUnavailable {
            msg: "Selected Mail copies folder is unavailable".into(),
        },
        _ => denied(),
    })
}

#[uniffi::export]
impl EmeraldEngine {
    pub fn scan_mail_selected_root(
        &self,
        authority_id: String,
        scope: FfiMailScanScope,
        min_size_mib: u64,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSelectedMailReview, EmeraldError> {
        redact(crate::ffi::safe_call(AssertUnwindSafe(|| {
            self.scan_mail_inner(&authority_id, scope, min_size_mib, callback, cancel_token)
        })))
    }

    pub fn cleanup_mail_selected_root(
        &self,
        authority_id: String,
        review_id: String,
        candidate_ids: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        redact(crate::ffi::safe_call(AssertUnwindSafe(|| {
            self.cleanup_mail_inner(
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
    fn scan_mail_inner(
        &self,
        authority_id: &str,
        scope: FfiMailScanScope,
        min_size_mib: u64,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSelectedMailReview, EmeraldError> {
        let root = self.resolve_selected_root(authority_id)?;
        let review_id = Self::new_storage_candidate_id()?;
        {
            let mut reviews = self
                .selected_mail_reviews
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            reviews.retain(|_, review| {
                review.captured_at.elapsed() <= Self::CLEANUP_PREVIEW_TTL
                    && review.root_path != root.path()
            });
            if reviews.len() >= 16 {
                if let Some(oldest) = reviews
                    .iter()
                    .min_by_key(|(_, r)| r.captured_at)
                    .map(|(id, _)| id.clone())
                {
                    reviews.remove(&oldest);
                }
            }
            // Reserve before traversal so a later scan also invalidates an in-flight review.
            reviews.insert(
                review_id.clone(),
                StoredReview {
                    captured_at: Instant::now(),
                    root_path: root.path().to_owned(),
                    root_identity: root.identity().clone(),
                    candidates: HashMap::new(),
                    preview: None,
                },
            );
        }
        let progress = BoundedProgressSender::new(callback);
        let mut outcome = scanner::scan(
            root.path(),
            root.identity(),
            scope == FfiMailScanScope::Downloads,
            min_size_mib,
            || cancel_token.is_cancelled(),
            |current| {
                progress.send(FfiProgressInfo {
                    current,
                    total: 20_000,
                    message: "Reviewing selected Mail copies".into(),
                    percentage: (current as f64 / 20_000.0 * 99.0).min(99.0),
                })
            },
        )
        .map_err(|_| denied())?;
        let exclusions = self.path_exclusions()?;
        let before = outcome.candidates.len();
        outcome
            .candidates
            .retain(|candidate| !exclusions.touches(&candidate.path));
        let excluded_count = (before - outcome.candidates.len()) as u64;
        let mut cleanup_available = !root.is_read_only()
            && root
                .handle()
                .metadata()
                .is_ok_and(|m| !m.permissions().readonly())
            && !outcome.cancelled
            && !outcome.identity_changed
            && !outcome.candidates.is_empty();
        let mut items = Vec::new();
        let mut candidates = HashMap::new();
        let mut snapshots = Vec::new();
        for candidate in &outcome.candidates {
            let id = Self::new_storage_candidate_id()?;
            let relative = candidate
                .path
                .strip_prefix(root.path())
                .map_err(|_| denied())?;
            let location_label = relative
                .parent()
                .ok_or_else(denied)?
                .components()
                .map(|c| sanitize_protection_display_text(&c.as_os_str().to_string_lossy()))
                .collect::<Vec<_>>()
                .join("/");
            items.push(FfiSelectedMailItem {
                candidate_id: id.clone(),
                display_name: Self::selected_system_junk_safe_label(&candidate.path),
                location_label,
                source_id: candidate.source_id.into(),
                size: candidate.size,
                modified_at_unix: candidate.modified_at_unix,
            });
            if cleanup_available
                && !open_relative(root.handle(), relative)
                    .ok()
                    .flatten()
                    .and_then(|f| f.metadata().ok())
                    .is_some_and(|m| {
                        m.is_file()
                            && m.nlink() == 1
                            && FileIdentity::from_metadata(&m) == candidate.identity
                    })
            {
                cleanup_available = false;
                outcome.identity_changed = true;
            }
            snapshots.push(
                MutationCandidateSnapshot::capture(
                    MutationCandidate::new(candidate.path.clone(), candidate.size),
                    candidate.identity.clone(),
                )
                .map_err(|_| denied())?,
            );
            candidates.insert(id, (candidate.path.clone(), candidate.identity.clone()));
        }
        let preview = if cleanup_available {
            match MutationScope::confined_to(root.path()).and_then(|scope| {
                Cleaner::new().capture_cleanup_preview_matching(
                    &snapshots,
                    &[MutationOperation::Trash],
                    scope,
                )
            }) {
                Ok(preview) if self.resolve_selected_root(authority_id).is_ok() => Some(preview),
                _ => {
                    cleanup_available = false;
                    outcome.identity_changed = true;
                    None
                }
            }
        } else {
            None
        };
        #[cfg(test)]
        tests::before_publication();
        // Drain queued callbacks before sealing so a progress-triggered Stop cannot publish a capability.
        drop(progress);
        if self.resolve_selected_root(authority_id).is_err() {
            cleanup_available = false;
            outcome.identity_changed = true;
        }
        if !root
            .handle()
            .metadata()
            .is_ok_and(|m| !m.permissions().readonly())
        {
            cleanup_available = false;
        }
        if cancel_token.is_cancelled() {
            outcome.cancelled = true;
            cleanup_available = false;
        }
        {
            let mut reviews = self
                .selected_mail_reviews
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if cleanup_available {
                if let Some(stored) = reviews.get_mut(&review_id) {
                    stored.candidates = candidates;
                    stored.preview = preview;
                } else {
                    cleanup_available = false;
                    outcome.identity_changed = true;
                }
            } else {
                reviews.remove(&review_id);
            }
        }
        let mut issue_reasons = Vec::new();
        if outcome.unavailable > 0 {
            issue_reasons.push(FfiScanIssueReason::InputUnavailable);
        }
        if outcome.identity_changed {
            issue_reasons.push(FfiScanIssueReason::IdentityChanged);
        }
        if outcome.entry_limit {
            issue_reasons.push(FfiScanIssueReason::EntryBudgetExceeded);
        }
        if outcome.finding_limit {
            issue_reasons.push(FfiScanIssueReason::FindingLimitExceeded);
        }
        let terminal = if outcome.cancelled {
            FfiScanTerminal::Cancelled
        } else if issue_reasons.is_empty() {
            FfiScanTerminal::Completed
        } else {
            FfiScanTerminal::Partial
        };
        let total_size = items
            .iter()
            .try_fold(0u64, |sum, item| sum.checked_add(item.size))
            .ok_or_else(denied)?;
        let locations = outcome
            .locations
            .into_iter()
            .map(|location| FfiMailLocationStatus {
                source_id: location.source_id.into(),
                relative_path: location.relative_path.to_string_lossy().into_owned(),
                state: match location.state {
                    scanner::LocationState::Pending => FfiMailLocationState::Pending,
                    scanner::LocationState::Scanned => FfiMailLocationState::Scanned,
                    scanner::LocationState::Missing => FfiMailLocationState::Missing,
                    scanner::LocationState::Unavailable => FfiMailLocationState::Unavailable,
                    scanner::LocationState::Partial => FfiMailLocationState::Partial,
                    scanner::LocationState::Cancelled => FfiMailLocationState::Cancelled,
                },
            })
            .collect();
        Ok(FfiSelectedMailReview {
            review_id,
            items,
            total_size,
            cleanup_available,
            locations,
            excluded_count,
            coverage: FfiStorageCoverage {
                terminal,
                issue_reasons,
                reviewed_entries: outcome.reviewed,
                unavailable_entries: outcome.unavailable,
                skipped_entries: outcome.skipped,
                consent_guarded_entries: 0,
            },
        })
    }

    fn cleanup_mail_inner(
        &self,
        authority_id: String,
        review_id: String,
        candidate_ids: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
        fixture_trash: Option<&Path>,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        // Consume before validating; invalid selections and failed attempts cannot replay.
        let stored = self
            .selected_mail_reviews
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
        let mut paths = Vec::new();
        let mut identities = HashMap::new();
        for id in candidate_ids {
            if !seen.insert(id.clone()) {
                return Err(denied());
            }
            let (path, identity) = stored.candidates.get(&id).ok_or_else(denied)?;
            if admitted_target_identity(root.handle(), root.path(), path)? != *identity {
                return Err(denied());
            }
            paths.push(path.clone());
            identities.insert(path.clone(), identity.clone());
        }
        self.execute_selected_preview(
            authority_id,
            stored.preview.ok_or_else(denied)?,
            Vec::new(),
            // Each Mail copy is its own item.
            paths.into_iter().map(|path| vec![path]).collect(),
            callback,
            cancel_token,
            fixture_trash,
            FfiFeature::MailAttachmentsClean,
            (
                "Mail copies",
                "Mail copy",
                "Moving selected Mail copies to Trash",
            ),
            |path| {
                let admitted = admitted_target_identity(root.handle(), root.path(), path);
                if admitted.is_ok_and(|identity| identities.get(path) == Some(&identity)) {
                    Ok(())
                } else {
                    Err(CleanError::IdentityMismatch {
                        path: path.display().to_string(),
                        reason: "selected Mail copy admission changed".into(),
                    })
                }
            },
        )
    }
}

#[cfg(test)]
#[path = "selected_mail_tests.rs"]
mod tests;
