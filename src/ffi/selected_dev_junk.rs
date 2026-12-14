//! Opaque, independently retained developer cache reviews.
use super::*;
use crate::cleaner::{
    MutationCandidate, MutationCandidateSnapshot, MutationOperation, MutationPreview, MutationScope,
};
use crate::ffi::types::{
    FfiDevProjectEntry, FfiDevProjectRefusal, FfiDevProjectReview, FfiSelectedDevJunkItem,
    FfiSelectedDevJunkReview,
};
use crate::scanner::selected_dev_junk as scanner;
use crate::scanner::selected_dev_projects::{self as projects, Refusal};
use std::os::unix::fs::MetadataExt;

pub(super) struct StoredReview {
    captured_at: Instant,
    root_path: PathBuf,
    root_identity: FileIdentity,
    external_category: Option<String>,
    /// Dev Junk › Projects folders: re-admitted immediately before each removal.
    projects: bool,
    candidates: HashMap<String, (PathBuf, FileIdentity)>,
    /// A cache item stands for a category folder's contents: everything the scan captured
    /// inside it, deleted at once; the folder itself is never a target.
    contents: HashMap<String, Vec<(PathBuf, FileIdentity)>>,
    trees: HashMap<PathBuf, projects::Tree>,
    preview: Option<MutationPreview>,
}

/// Receipt wording: tool label, item noun, progress message.
pub(super) type SelectedTrashWording = (&'static str, &'static str, &'static str);
const DEV_JUNK_WORDING: SelectedTrashWording = (
    "Dev Junk",
    "developer cache",
    "Cleaning selected developer caches",
);
const PROJECT_WORDING: SelectedTrashWording = (
    "Project folder",
    "project folder",
    "Cleaning selected project folders",
);

fn denied() -> EmeraldError {
    EmeraldError::PermissionDenied {
        msg: "Selected Dev Junk review is unavailable or changed; scan again".into(),
    }
}

fn redact<T>(result: Result<T, EmeraldError>) -> Result<T, EmeraldError> {
    result.map_err(|error| match error {
        EmeraldError::IdentityChanged { .. } => EmeraldError::IdentityChanged {
            msg: "Selected developer cache folder changed; select it again".into(),
        },
        EmeraldError::InputUnavailable { .. } => EmeraldError::InputUnavailable {
            msg: "Selected developer cache folder is unavailable".into(),
        },
        _ => denied(),
    })
}

#[uniffi::export]
impl EmeraldEngine {
    pub fn scan_dev_junk_selected_root(
        &self,
        authority_id: String,
        external_category: Option<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSelectedDevJunkReview, EmeraldError> {
        redact(crate::ffi::safe_call(AssertUnwindSafe(|| {
            self.scan_dev_junk_inner(
                &authority_id,
                external_category,
                callback,
                cancel_token,
                || {},
            )
        })))
    }

    /// Admit project build folders (Dev Junk › Projects) to a review that
    /// `cleanup_dev_junk_selected_root` executes. Paths are requests, not authority.
    pub fn review_dev_project_artifacts_selected_root(
        &self,
        authority_id: String,
        artifact_paths: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<crate::ffi::types::FfiDevProjectReview, EmeraldError> {
        redact(crate::ffi::safe_call(AssertUnwindSafe(|| {
            self.review_dev_projects_inner(
                &authority_id,
                artifact_paths,
                callback,
                cancel_token,
                || {},
            )
        })))
    }

    /// Items in `candidate_ids` are deleted at once; `trash_candidate_ids` ("Check first") go
    /// to the Trash, and so does a project folder over the bound of deleting at once.
    pub fn cleanup_dev_junk_selected_root(
        &self,
        authority_id: String,
        review_id: String,
        candidate_ids: Vec<String>,
        trash_candidate_ids: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        redact(crate::ffi::safe_call(AssertUnwindSafe(|| {
            self.cleanup_dev_junk_inner(
                authority_id,
                review_id,
                candidate_ids,
                trash_candidate_ids,
                callback,
                cancel_token,
                None,
            )
        })))
    }
}

impl EmeraldEngine {
    fn reserve_dev_junk_review(
        &self,
        root: &SelectedRootLease,
        external_category: Option<String>,
        projects: bool,
    ) -> Result<String, EmeraldError> {
        let review_id = Self::new_storage_candidate_id()?;
        let mut reviews = self
            .selected_dev_junk_reviews
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        reviews.retain(|_, review| {
            review.captured_at.elapsed() <= Self::CLEANUP_PREVIEW_TTL
                && !(review.root_path == root.path()
                    && review.external_category == external_category
                    && review.projects == projects)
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
        // A reservation makes a newer same-scope scan invalidate even an in-flight scan.
        reviews.insert(
            review_id.clone(),
            StoredReview {
                captured_at: Instant::now(),
                root_path: root.path().to_owned(),
                root_identity: root.identity().clone(),
                external_category,
                projects,
                candidates: HashMap::new(),
                contents: HashMap::new(),
                trees: HashMap::new(),
                preview: None,
            },
        );
        Ok(review_id)
    }

    fn review_dev_projects_inner(
        &self,
        authority_id: &str,
        requests: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
        before_final_validation: impl FnOnce(),
    ) -> Result<FfiDevProjectReview, EmeraldError> {
        let progress = BoundedProgressSender::new(callback);
        let mut walked = 0_u64;
        if requests.is_empty() || requests.len() > 1_000 {
            return Err(denied());
        }
        let root = self.resolve_selected_root(authority_id)?;
        let exclusions = self.path_exclusions()?;
        let review_id = self.reserve_dev_junk_review(&root, None, true)?;
        let requests: Vec<_> = requests
            .iter()
            .map(|r| projects::parse_request(r))
            .collect();
        let mut cancelled = || cancel_token.is_cancelled();
        let mut entries = Vec::with_capacity(requests.len());
        let mut candidates = HashMap::new();
        let mut trees = HashMap::new();
        let mut snapshots = Vec::new();
        for (index, request) in requests.iter().enumerate() {
            let admitted = (|| {
                let relative = request.as_ref().ok_or(Refusal::NotAllowed)?;
                // Repeated, or inside another requested folder that already takes it.
                if requests[..index].contains(request)
                    || requests
                        .iter()
                        .flatten()
                        .any(|other| other != relative && relative.starts_with(other))
                {
                    return Err(Refusal::NotAllowed);
                }
                // Excluded, inside an excluded folder, or holding an excluded item.
                if exclusions.touches(&root.path().join(relative)) {
                    return Err(Refusal::Protected);
                }
                let folder = projects::check_anchor(root.handle(), root.path(), relative)?;
                let metadata = folder.metadata().map_err(|_| Refusal::Unverifiable)?;
                let tree = projects::inspect(&folder, &mut cancelled, &mut |entries| {
                    progress.send(FfiProgressInfo {
                        current: walked + entries,
                        total: 0,
                        message: "Checking selected project folders".into(),
                        percentage: 0.0,
                    })
                })?;
                walked += tree.entries;
                let path = root.path().join(relative);
                let identity = FileIdentity::from_metadata(&metadata);
                // The entry cap was already enforced by the walk above; anything else the
                // central capture refuses (for example a special file) is not verifiable.
                let snapshot = MutationCandidateSnapshot::capture(
                    MutationCandidate::new(path.clone(), tree.bytes),
                    identity.clone(),
                )
                .map_err(|_| Refusal::Unverifiable)?;
                Ok((path, identity, tree, snapshot))
            })();
            entries.push(match admitted {
                Ok((path, identity, tree, snapshot)) => {
                    let id = Self::new_storage_candidate_id()?;
                    trees.insert(path.clone(), tree);
                    candidates.insert(id.clone(), (path, identity));
                    snapshots.push((id.clone(), snapshot));
                    FfiDevProjectEntry {
                        candidate_id: Some(id),
                        logical_size: tree.bytes,
                        refusal: None,
                        deletes_at_once: crate::cleaner::fits_permanent_removal(
                            tree.entries,
                            tree.bytes,
                        ),
                    }
                }
                Err(refusal) => FfiDevProjectEntry {
                    candidate_id: None,
                    logical_size: 0,
                    deletes_at_once: false,
                    refusal: Some(match refusal {
                        Refusal::NotAllowed => FfiDevProjectRefusal::NotAllowed,
                        Refusal::Protected => FfiDevProjectRefusal::Protected,
                        Refusal::InUse => FfiDevProjectRefusal::InUse,
                        Refusal::Changed => FfiDevProjectRefusal::Changed,
                        Refusal::TooLarge => FfiDevProjectRefusal::TooLarge,
                        Refusal::Unverifiable => FfiDevProjectRefusal::Unverifiable,
                    }),
                },
            });
        }
        before_final_validation();
        let writable = !root.is_read_only()
            && root
                .handle()
                .metadata()
                .is_ok_and(|m| !m.permissions().readonly());
        let preview = (writable && !snapshots.is_empty() && !cancel_token.is_cancelled())
            .then(|| {
                MutationScope::confined_to(root.path()).and_then(|scope| {
                    let capture = |snapshots: &[(String, MutationCandidateSnapshot)]| {
                        let snapshots: Vec<_> = snapshots
                            .iter()
                            .map(|(_, snapshot)| snapshot.clone())
                            .collect();
                        // Build output comes back: deleted at once; "Check first" folders and
                        // folders over the bound of deleting at once go to the Trash (user
                        // decisions 2026-11-19 and 2026-11-27).
                        Cleaner::new().capture_cleanup_preview_matching(
                            &snapshots,
                            &[MutationOperation::PermanentDelete, MutationOperation::Trash],
                            scope.clone(),
                        )
                    };
                    capture(&snapshots).or_else(|_| {
                        // A folder that changed since its check is refused as changed; it no
                        // longer turns cleanup off for every other folder.
                        snapshots.retain(|item| {
                            let captured = capture(std::slice::from_ref(item)).is_ok();
                            if !captured {
                                if let Some((path, _)) = candidates.remove(&item.0) {
                                    trees.remove(&path);
                                }
                                if let Some(entry) = entries
                                    .iter_mut()
                                    .find(|entry| entry.candidate_id.as_deref() == Some(&item.0))
                                {
                                    *entry = FfiDevProjectEntry {
                                        candidate_id: None,
                                        logical_size: 0,
                                        refusal: Some(FfiDevProjectRefusal::Changed),
                                        deletes_at_once: false,
                                    };
                                }
                            }
                            captured
                        });
                        capture(&snapshots)
                    })
                })
            })
            .and_then(Result::ok)
            .filter(|_| !candidates.is_empty())
            .filter(|_| self.resolve_selected_root(authority_id).is_ok());
        let mut reviews = self
            .selected_dev_junk_reviews
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let stored = match (preview, reviews.get_mut(&review_id)) {
            (Some(preview), Some(stored)) => {
                stored.candidates = candidates;
                stored.trees = trees;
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

    fn scan_dev_junk_inner(
        &self,
        authority_id: &str,
        external_category: Option<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
        before_final_validation: impl FnOnce(),
    ) -> Result<FfiSelectedDevJunkReview, EmeraldError> {
        let root = self.resolve_selected_root(authority_id)?;
        let review_id = self.reserve_dev_junk_review(&root, external_category.clone(), false)?;
        let progress = BoundedProgressSender::new(callback);
        let mut outcome = scanner::scan(
            root.path(),
            root.identity(),
            external_category.as_deref(),
            || cancel_token.is_cancelled(),
            |current| {
                progress.send(FfiProgressInfo {
                    current,
                    total: 20_000,
                    message: "Reviewing selected developer caches".into(),
                    percentage: (current as f64 / 20_000.0 * 99.0).min(99.0),
                })
            },
        )
        .map_err(|_| denied())?;
        // An item an exclusion touches stays in place; a folder left with nothing is not shown.
        let exclusions = self.path_exclusions()?;
        for unit in &mut outcome.units {
            let before = unit.members.len();
            unit.members
                .retain(|member| !exclusions.touches(&member.path));
            unit.kept += (before - unit.members.len()) as u64;
        }
        outcome.units.retain(|unit| !unit.members.is_empty());
        before_final_validation();
        let mut items = Vec::with_capacity(outcome.units.len());
        let mut contents = HashMap::new();
        let mut snapshots = Vec::new();
        let writable = !root.is_read_only()
            && root
                .handle()
                .metadata()
                .is_ok_and(|m| !m.permissions().readonly());
        let mut cleanup_available = writable
            && !outcome.cancelled
            && !outcome.identity_changed
            && !outcome.units.is_empty();
        for unit in &mut outcome.units {
            // An item changed since the walk leaves its folder (and its size), never everyone's
            // cleanup.
            if cleanup_available {
                unit.members.retain(|member| {
                    let valid = member
                        .path
                        .strip_prefix(root.path())
                        .ok()
                        .and_then(|relative| {
                            scanner::open_relative(root.handle(), relative)
                                .ok()
                                .flatten()
                        })
                        .and_then(|file| file.metadata().ok())
                        .is_some_and(|m| {
                            (m.is_dir() || m.nlink() == 1)
                                && FileIdentity::from_metadata(&m) == member.identity
                        });
                    if !valid {
                        outcome.identity_changed = true;
                    }
                    valid
                });
                if unit.members.is_empty() {
                    continue;
                }
            }
            let id = Self::new_storage_candidate_id()?;
            let location_label = unit
                .folder
                .parent()
                .and_then(|parent| parent.strip_prefix(root.path()).ok())
                .map(|relative| {
                    relative
                        .components()
                        .map(|component| {
                            sanitize_protection_display_text(
                                &component.as_os_str().to_string_lossy(),
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_default();
            items.push(FfiSelectedDevJunkItem {
                candidate_id: id.clone(),
                display_name: Self::selected_system_junk_safe_label(&unit.folder),
                location_label,
                size: unit.size(),
                category_id: unit.category_id.into(),
                file_count: unit.files(),
                kept_count: unit.kept,
            });
            for member in &unit.members {
                snapshots.push((
                    id.clone(),
                    MutationCandidateSnapshot::capture(
                        MutationCandidate::new(member.path.clone(), member.size),
                        member.identity.clone(),
                    )
                    .map_err(|_| denied())?,
                ));
            }
            contents.insert(
                id,
                unit.members
                    .iter()
                    .map(|member| (member.path.clone(), member.identity.clone()))
                    .collect::<Vec<_>>(),
            );
        }
        cleanup_available &= !items.is_empty();
        let preview = if cleanup_available {
            let result = MutationScope::confined_to(root.path()).and_then(|scope| {
                let capture = |snapshots: &[(String, MutationCandidateSnapshot)]| {
                    let snapshots: Vec<_> = snapshots
                        .iter()
                        .map(|(_, snapshot)| snapshot.clone())
                        .collect();
                    // Caches come back: deleted at once; "Check first" ones go to the Trash
                    // (user decision 2026-11-19).
                    Cleaner::new().capture_cleanup_preview_matching(
                        &snapshots,
                        &[MutationOperation::PermanentDelete, MutationOperation::Trash],
                        scope.clone(),
                    )
                };
                capture(&snapshots).or_else(|_| {
                    // Changed between the check above and the capture: drop just those folders.
                    let failed: HashSet<String> = snapshots
                        .iter()
                        .filter(|item| capture(std::slice::from_ref(item)).is_err())
                        .map(|item| item.0.clone())
                        .collect();
                    if !failed.is_empty() {
                        outcome.identity_changed = true;
                    }
                    snapshots.retain(|item| !failed.contains(&item.0));
                    contents.retain(|id, _| !failed.contains(id));
                    items.retain(|row| !failed.contains(&row.candidate_id));
                    capture(&snapshots)
                })
            });
            match result {
                Ok(preview)
                    if self.resolve_selected_root(authority_id).is_ok()
                        && !cancel_token.is_cancelled() =>
                {
                    Some(preview)
                }
                _ => {
                    cleanup_available = false;
                    outcome.identity_changed = true;
                    None
                }
            }
        } else {
            None
        };
        if cancel_token.is_cancelled() {
            outcome.cancelled = true;
            cleanup_available = false;
        }
        {
            let mut reviews = self
                .selected_dev_junk_reviews
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if cleanup_available {
                if let Some(stored) = reviews.get_mut(&review_id) {
                    stored.contents = contents;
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
        let terminal = if outcome.cancelled {
            FfiScanTerminal::Cancelled
        } else if issue_reasons.is_empty() {
            FfiScanTerminal::Completed
        } else {
            FfiScanTerminal::Partial
        };
        let total_size = items
            .iter()
            .try_fold(0_u64, |sum, item| sum.checked_add(item.size))
            .ok_or_else(denied)?;
        Ok(FfiSelectedDevJunkReview {
            review_id,
            items,
            total_size,
            cleanup_available,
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

    #[allow(clippy::too_many_arguments)]
    fn cleanup_dev_junk_inner(
        &self,
        authority_id: String,
        review_id: String,
        candidate_ids: Vec<String>,
        trash_candidate_ids: Vec<String>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
        fixture_trash: Option<&Path>,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        // Consume before validation: rejected, cancelled and failed requests cannot replay.
        let stored = self
            .selected_dev_junk_reviews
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
            || (candidate_ids.is_empty() && trash_candidate_ids.is_empty())
        {
            return Err(denied());
        }
        let mut seen = HashSet::new();
        // Caches and build output come back: deleted at once, unless Swift shows them as "Check
        // first". A project folder too large to delete at once goes to the Trash instead. Each
        // item keeps its paths together.
        let (mut delete_items, mut trash_items) = (Vec::new(), Vec::new());
        let delete_count = candidate_ids.len();
        for (index, id) in candidate_ids
            .into_iter()
            .chain(trash_candidate_ids)
            .enumerate()
        {
            if !seen.insert(id.clone()) {
                return Err(denied());
            }
            let mut paths = Vec::new();
            // A cache item stands for everything captured inside its folder.
            let targets = match stored.contents.get(&id) {
                Some(members) => members.clone(),
                None => vec![stored.candidates.get(&id).ok_or_else(denied)?.clone()],
            };
            for (path, identity) in targets {
                let relative = path.strip_prefix(root.path()).map_err(|_| denied())?;
                let current = scanner::open_relative(root.handle(), relative)
                    .map_err(|_| denied())?
                    .ok_or_else(denied)?;
                let metadata = current.metadata().map_err(|_| denied())?;
                if (!metadata.is_dir() && metadata.nlink() != 1)
                    || FileIdentity::from_metadata(&metadata) != identity
                {
                    return Err(denied());
                }
                paths.push(path);
            }
            let fits = !stored.projects
                || paths.iter().all(|path| {
                    stored.trees.get(path).is_some_and(|tree| {
                        crate::cleaner::fits_permanent_removal(tree.entries, tree.bytes)
                    })
                });
            if index >= delete_count || !fits {
                trash_items.push(paths);
            } else {
                delete_items.push(paths);
            }
        }
        let preview = stored.preview.ok_or_else(denied)?;
        let root_path = root.path().to_owned();
        let handle = root.handle().try_clone().map_err(|_| denied())?;
        // Rules, refusals, git locks and protected contents, again, right before the move;
        // the central path then proves the tree is still the one reviewed.
        let readmit = |path: &Path| -> Result<(), CleanError> {
            if !stored.projects {
                return Ok(());
            }
            let refused = |reason: &str| CleanError::UnsupportedTarget {
                path: "reviewed project folder".into(),
                reason: reason.into(),
            };
            let relative = path
                .strip_prefix(&root_path)
                .map_err(|_| refused("outside the chosen folder"))?;
            let folder = projects::check_anchor(&handle, &root_path, relative)
                .map_err(|_| refused("no longer a regenerable project folder"))?;
            let tree = projects::inspect(&folder, &mut || cancel_token.is_cancelled(), &mut |_| {})
                .map_err(|_| refused("contents can no longer be verified"))?;
            if stored.trees.get(path) != Some(&tree) {
                return Err(refused("contents changed after review"));
            }
            Ok(())
        };
        self.execute_selected_preview(
            authority_id,
            preview,
            delete_items,
            trash_items,
            callback,
            cancel_token,
            fixture_trash,
            FfiFeature::DevJunkClean,
            if stored.projects {
                PROJECT_WORDING
            } else {
                DEV_JUNK_WORDING
            },
            readmit,
        )
    }

    /// Shared sealed-preview execution keeps license, Stop and receipts identical for the
    /// Trash (mail, "Check first" items) and for deleting at once (caches, build output).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_selected_preview<A>(
        &self,
        authority_id: String,
        preview: MutationPreview,
        delete_items: Vec<Vec<PathBuf>>,
        trash_items: Vec<Vec<PathBuf>>,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
        fixture_trash: Option<&Path>,
        feature: FfiFeature,
        wording: SelectedTrashWording,
        mut admit_target: A,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError>
    where
        A: FnMut(&Path) -> Result<(), CleanError>,
    {
        if !matches!(
            feature,
            FfiFeature::DevJunkClean
                | FfiFeature::MailAttachmentsClean
                | FfiFeature::AiWorkspaceClean
        ) {
            return Err(denied());
        }
        let (label, noun, progress_message) = wording;
        let cleaner = Cleaner::new();
        let items: Vec<Vec<PathBuf>> = delete_items.iter().chain(&trash_items).cloned().collect();
        // Both parts are approved before anything changes.
        let mut plans = Vec::new();
        for (paths, options) in [
            (delete_items.concat(), CleanupOptions::permanent()),
            (trash_items.concat(), CleanupOptions::safe()),
        ] {
            if !paths.is_empty() {
                plans.push(
                    cleaner
                        .prepare_cleanup_from_preview(&preview, &paths, &options)
                        .map_err(|_| denied())?,
                );
            }
        }
        let total = plans.iter().map(|plan| plan.len() as u64).sum::<u64>();
        let send_progress = |current, _: &Path| {
            let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
                callback.on_progress(FfiProgressInfo {
                    current,
                    total,
                    message: progress_message.into(),
                    percentage: current as f64 / total.max(1) as f64 * 100.0,
                })
            }));
        };
        let mut stopped =
            || cancel_token.is_cancelled() || self.resolve_selected_root(&authority_id).is_err();
        let (outcomes, terminals) = Self::execute_cleanup_parts(plans, |plan, offset| {
            // Deleting at once never touches a Trash, real or fixture.
            let trash = fixture_trash.filter(|_| plan.operation() == MutationOperation::Trash);
            cleaner.execute_cleanup_with_admission(
                plan,
                |current, _, path| send_progress(offset + current, path),
                &mut stopped,
                &mut admit_target,
                trash,
            )
        })
        .map_err(|_| denied())?;
        for outcome in &outcomes {
            if fixture_trash.is_none()
                && (feature != FfiFeature::MailAttachmentsClean
                    || (outcome.result.errors.is_empty()
                        && outcome.result.files_deleted == outcome.result.planned_files))
            {
                record_cleanup_for_feature_to(
                    &crate::activity::ActivityLog::new(),
                    feature,
                    &outcome.result,
                );
            }
        }
        let mut receipt = Self::ffi_cleanup_result_from_parts(outcomes, &items, &terminals);
        for error in &mut receipt.summary.errors {
            *error = error
                .replace("System Junk", label)
                .replace("cache or log", noun);
        }
        Ok(receipt)
    }
}

#[cfg(test)]
#[path = "selected_dev_junk_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "selected_dev_projects_tests.rs"]
mod project_tests;
