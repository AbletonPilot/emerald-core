//! Versioned review API shared by the engine and sandboxed Swift UI.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SimilarImageKeeperReason {
    HighestResolution,
    LargerSameResolution,
    TiedNeedsComparison,
    ChosenByUser,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SimilarImageReviewGroup {
    pub group_id: String,
    pub keeper_candidate_id: String,
    pub reason: SimilarImageKeeperReason,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SimilarImageReview {
    pub review_id: String,
    pub groups: Vec<SimilarImageReviewGroup>,
    pub result: FfiSimilarImagesResult,
}

impl SimilarImageKeeperReason {
    fn recommendation(images: &[FfiSimilarImageInfo]) -> Result<Self, EmeraldError> {
        let first = images
            .first()
            .ok_or_else(EmeraldEngine::similar_image_rejected)?;
        let pixels = u64::from(first.width) * u64::from(first.height);
        let peers: Vec<_> = images
            .iter()
            .filter(|image| u64::from(image.width) * u64::from(image.height) == pixels)
            .collect();
        Ok(if peers.len() == 1 {
            Self::HighestResolution
        } else if peers
            .iter()
            .filter(|image| image.size == first.size)
            .count()
            == 1
        {
            Self::LargerSameResolution
        } else {
            Self::TiedNeedsComparison
        })
    }
}

// Owns a freshly prepared, unpublished preview. No mutation occurs during preparation.
pub(super) struct PreparedSimilarImageKeeperChange {
    authority_id: String,
    expected_review_id: String,
    replacement: StoredSimilarImagePreview,
}

impl EmeraldEngine {
    fn issue_similar_review_id(issued: &mut HashSet<String>) -> Result<String, EmeraldError> {
        for _ in 0..8 {
            let id = Self::new_similar_image_candidate_id()?;
            if issued.insert(id.clone()) {
                return Ok(id);
            }
        }
        Err(Self::similar_image_rejected())
    }
    /// Removes images whose cleanup authority can no longer be captured (changed since they
    /// were hashed), recounts every total, and records each one as not checked.
    pub(super) fn drop_changed_similar_images(
        result: &mut crate::scanner::similar_images::SimilarImagesResult,
        root: &Path,
    ) {
        let cleaner = Cleaner::new();
        let scope = crate::cleaner::MutationScope::confined_to(root).ok();
        let mut changed = Vec::new();
        for group in &mut result.groups {
            let images = std::mem::take(&mut group.images);
            for (index, image) in images.into_iter().enumerate() {
                let capturable = scope.as_ref().is_some_and(|scope| {
                    let (Some(identity), Some(digest)) =
                        (image.identity.as_ref(), image.content_digest)
                    else {
                        return false;
                    };
                    let candidate =
                        crate::cleaner::MutationCandidate::new(image.path.clone(), image.size);
                    if index == 0 {
                        cleaner
                            .revalidate_cleanup_candidate_matching_digest(
                                &candidate,
                                identity,
                                digest,
                                scope.clone(),
                            )
                            .is_ok()
                    } else {
                        crate::cleaner::MutationCandidateSnapshot::capture_with_digest(
                            candidate,
                            identity.clone(),
                            digest,
                        )
                        .ok()
                        .is_some_and(|snapshot| {
                            cleaner
                                .capture_cleanup_preview_matching(
                                    &[snapshot],
                                    &[crate::cleaner::MutationOperation::Trash],
                                    scope.clone(),
                                )
                                .is_ok()
                        })
                    }
                });
                if capturable {
                    group.images.push(image);
                } else {
                    changed.push(image.path);
                }
            }
            group.total_size = group.images.iter().map(|image| image.size).sum();
            group.recoverable_size = group.images.iter().skip(1).map(|image| image.size).sum();
        }
        result.groups.retain(|group| group.images.len() >= 2);
        result.total_groups = result.groups.len();
        result.total_similar_images = result.groups.iter().map(|group| group.images.len()).sum();
        result.total_recoverable_size = result
            .groups
            .iter()
            .map(|group| group.recoverable_size)
            .sum();
        result.total_files_unverified += changed.len();
        for path in changed {
            if result.issues.len() < 100 {
                result.issues.push(crate::scanner::similar_images::SimilarImageIssue {
                    display_name: crate::scanner::similar_images::similar_image_display_name(&path),
                    reason: crate::scanner::similar_images::SimilarImageFailureReason::ChangedOrUnavailable,
                });
            }
        }
    }

    pub(super) fn build_similar_review(
        &self,
        result: &crate::scanner::similar_images::SimilarImagesResult,
        root_path: &Path,
        root_label: &str,
    ) -> Result<BuiltSimilarReview, EmeraldError> {
        let mut issued_ids = HashSet::new();
        let scope = if result.groups.is_empty() {
            crate::cleaner::MutationScope::empty()
        } else {
            crate::cleaner::MutationScope::confined_to(root_path)
                .map_err(|_| Self::similar_image_rejected())?
        };
        let cleaner = Cleaner::new();
        let mut snapshots = Vec::new();
        let mut removable_paths = HashMap::new();
        let mut candidates = HashMap::new();
        let mut ffi_groups = Vec::with_capacity(result.groups.len());
        let mut review_groups = Vec::with_capacity(result.groups.len());
        for group in &result.groups {
            if group.images.len() < 2 {
                return Err(Self::similar_image_rejected());
            }
            let group_id = Self::issue_similar_review_id(&mut issued_ids)?;
            let mut ffi_images = Vec::with_capacity(group.images.len());
            let mut keeper_candidate_id = None;
            for (index, image) in group.images.iter().enumerate() {
                let identity = image
                    .identity
                    .as_ref()
                    .ok_or_else(Self::similar_image_rejected)?;
                let digest = image
                    .content_digest
                    .ok_or_else(Self::similar_image_rejected)?;
                let candidate =
                    crate::cleaner::MutationCandidate::new(image.path.clone(), image.size);
                let candidate_id = loop {
                    let candidate_id = Self::new_similar_image_candidate_id()?;
                    if issued_ids.insert(candidate_id.clone()) {
                        break candidate_id;
                    }
                };
                let is_keeper = index == 0;
                candidates.insert(
                    candidate_id.clone(),
                    StoredSimilarImageCandidate {
                        path: image.path.clone(),
                        identity: identity.clone(),
                        content_digest: digest,
                        size: image.size,
                        group_id: group_id.clone(),
                    },
                );
                if is_keeper {
                    cleaner
                        .revalidate_cleanup_candidate_matching_digest(
                            &candidate,
                            identity,
                            digest,
                            scope.clone(),
                        )
                        .map_err(|_| Self::similar_image_rejected())?;
                    keeper_candidate_id = Some(candidate_id.clone());
                } else {
                    snapshots.push(
                        crate::cleaner::MutationCandidateSnapshot::capture_with_digest(
                            candidate,
                            identity.clone(),
                            digest,
                        )
                        .map_err(|_| Self::similar_image_rejected())?,
                    );
                    removable_paths.insert(candidate_id.clone(), image.path.clone());
                }
                ffi_images.push(FfiSimilarImageInfo {
                    candidate_id,
                    display_name: image
                        .path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .filter(|name| !name.is_empty())
                        .unwrap_or("Image")
                        .to_owned(),
                    location_label: root_label.to_owned(),
                    size: image.size,
                    width: image.width,
                    height: image.height,
                    is_keeper,
                });
            }
            review_groups.push(SimilarImageReviewGroup {
                group_id,
                keeper_candidate_id: keeper_candidate_id
                    .clone()
                    .ok_or_else(Self::similar_image_rejected)?,
                reason: SimilarImageKeeperReason::recommendation(&ffi_images)?,
            });
            ffi_groups.push(FfiSimilarImageGroup {
                images: ffi_images,
                total_size: group.total_size,
                recoverable_size: group.recoverable_size,
                keeper_candidate_id: keeper_candidate_id
                    .ok_or_else(Self::similar_image_rejected)?,
            });
        }
        let preview = cleaner
            .capture_cleanup_preview_matching(
                &snapshots,
                &[crate::cleaner::MutationOperation::Trash],
                scope,
            )
            .map_err(|_| Self::similar_image_rejected())?;
        Ok(BuiltSimilarReview {
            issued_ids,
            preview,
            removable_paths,
            candidates,
            ffi_groups,
            review_groups,
        })
    }

    pub(super) fn scan_similar_images_review_selected_root_with_config(
        &self,
        authority_id: String,
        config: SimilarImageConfig,
        cancel_token: &CancellationToken,
    ) -> Result<SimilarImageReview, EmeraldError> {
        super::super::safe_call(AssertUnwindSafe(|| {
            let root = self.resolve_selected_root(&authority_id)?;
            if Self::is_photos_library_path(root.path()) {
                return Err(Self::similar_image_rejected());
            }
            let scanner = SimilarImageScanner::new(config);
            let cancelled = cancel_token.shared();
            let mut result = scanner
                .scan_controlled(&[root.path().to_path_buf()], cancelled.as_ref())
                .map_err(|_| EmeraldError::ScanFailed {
                    msg: "similar image scan did not complete".into(),
                })?;
            let current = self.resolve_selected_root(&authority_id)?;
            if current.identity() != root.identity() {
                return Err(Self::similar_image_rejected());
            }
            // Excluded images leave their group like Photos-library ones; sizes follow.
            let exclusions = self.path_exclusions()?;
            let mut excluded_count = 0_u64;
            for group in &mut result.groups {
                let before = group.images.len();
                group
                    .images
                    .retain(|image| !exclusions.touches(&image.path));
                excluded_count += (before - group.images.len()) as u64;
                group
                    .images
                    .retain(|image| !Self::is_photos_library_path(&image.path));
                group.total_size = group.images.iter().map(|image| image.size).sum();
                group.recoverable_size = group.images.iter().skip(1).map(|image| image.size).sum();
            }
            result.groups.retain(|group| group.images.len() >= 2);
            result.total_groups = result.groups.len();
            result.total_similar_images =
                result.groups.iter().map(|group| group.images.len()).sum();
            result.total_recoverable_size = result
                .groups
                .iter()
                .map(|group| group.recoverable_size)
                .sum();

            // An image that changed since it was hashed cannot get cleanup authority. The first
            // pass takes the batch whole; if it fails, changed images leave their groups, are
            // counted as not checked, and the review is built from the rest (as Storage does).
            let built = match self.build_similar_review(&result, root.path(), root.safe_label()) {
                Ok(built) => built,
                Err(_) => {
                    Self::drop_changed_similar_images(&mut result, root.path());
                    self.build_similar_review(&result, root.path(), root.safe_label())?
                }
            };
            let BuiltSimilarReview {
                mut issued_ids,
                preview,
                removable_paths,
                candidates,
                ffi_groups,
                review_groups,
            } = built;
            let review = SimilarImageReview {
                review_id: Self::issue_similar_review_id(&mut issued_ids)?,
                groups: review_groups,
                result: FfiSimilarImagesResult {
                    groups: ffi_groups,
                    total_images_scanned: result.total_images_scanned as u64,
                    total_images_failed: result.total_images_failed as u64,
                    total_files_unverified: result.total_files_unverified as u64,
                    issues: result
                        .issues
                        .iter()
                        .map(|issue| super::super::types::FfiSimilarImageIssue {
                            display_name: issue.display_name.clone(),
                            reason: match issue.reason {
                                crate::scanner::similar_images::SimilarImageFailureReason::ReadFailed => {
                                    super::super::types::FfiSimilarImageFailureReason::ReadFailed
                                }
                                crate::scanner::similar_images::SimilarImageFailureReason::ChangedOrUnavailable => {
                                    super::super::types::FfiSimilarImageFailureReason::ChangedOrUnavailable
                                }
                                crate::scanner::similar_images::SimilarImageFailureReason::DecodeFailed => {
                                    super::super::types::FfiSimilarImageFailureReason::DecodeFailed
                                }
                            },
                        })
                        .collect(),
                    file_limit: result.file_limit as u64,
                    file_limit_reached: result.file_limit_reached,
                    total_groups: result.total_groups as u64,
                    total_similar_images: result.total_similar_images as u64,
                    total_recoverable_size: result.total_recoverable_size,
                    scan_duration_ms: result.scan_duration_ms,
                    excluded_count,
                },
            };
            // Do not publish a scan after its selected-root authority was revoked.
            let mut roots = self
                .selected_roots
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let current = roots
                .resolve(&authority_id)
                .map_err(Self::selected_root_error)?;
            if current.identity() != root.identity() {
                return Err(Self::similar_image_rejected());
            }
            *self
                .similar_image_preview
                .lock()
                .unwrap_or_else(|p| p.into_inner()) = Some(StoredSimilarImagePreview {
                captured_at: Instant::now(),
                root_identity: root.identity().clone(),
                preview,
                removable_paths,
                candidates,
                review: review.clone(),
            });
            Ok(review)
        }))
    }
}

#[uniffi::export]
impl EmeraldEngine {
    pub fn scan_similar_images_review_selected_root(
        &self,
        authority_id: String,
        threshold: u32,
        min_size: u64,
        cancel_token: &CancellationToken,
    ) -> Result<SimilarImageReview, EmeraldError> {
        let config = SimilarImageConfig {
            threshold,
            min_size,
            ..SimilarImageConfig::default()
        };
        self.scan_similar_images_review_selected_root_with_config(
            authority_id,
            config,
            cancel_token,
        )
    }

    pub fn choose_similar_image_keeper_selected_root(
        &self,
        authority_id: String,
        expected_review_id: String,
        candidate_id: String,
    ) -> Result<SimilarImageReview, EmeraldError> {
        super::super::safe_call(AssertUnwindSafe(|| {
            let prepared = self.prepare_similar_image_keeper_change(
                authority_id,
                expected_review_id,
                candidate_id,
            )?;
            self.publish_similar_image_keeper_change(prepared)
        }))
    }

    pub fn cleanup_similar_images_review_selected_root(
        &self,
        authority_id: String,
        expected_review_id: String,
        candidate_ids: Vec<String>,
        options: FfiCleanupOptions,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        self.cleanup_similar_image_review(
            authority_id,
            Some(expected_review_id),
            candidate_ids,
            options,
        )
    }
}

impl EmeraldEngine {
    pub(super) fn prepare_similar_image_keeper_change(
        &self,
        authority_id: String,
        expected_review_id: String,
        candidate_id: String,
    ) -> Result<PreparedSimilarImageKeeperChange, EmeraldError> {
        let root = self.resolve_selected_root(&authority_id)?;
        let (captured_at, mut review, candidates) = {
            let slot = self
                .similar_image_preview
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let stored = slot.as_ref().ok_or_else(Self::similar_image_rejected)?;
            if stored.review.review_id != expected_review_id
                || stored.root_identity != *root.identity()
                || stored.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
            {
                return Err(Self::similar_image_rejected());
            }
            (
                stored.captured_at,
                stored.review.clone(),
                stored.candidates.clone(),
            )
        };
        let candidate = candidates
            .get(&candidate_id)
            .ok_or_else(Self::similar_image_rejected)?;
        let group_index = review
            .groups
            .iter()
            .position(|group| group.group_id == candidate.group_id)
            .ok_or_else(Self::similar_image_rejected)?;
        let group = &mut review.groups[group_index];
        if group.keeper_candidate_id != candidate_id {
            group.keeper_candidate_id = candidate_id.clone();
            group.reason = SimilarImageKeeperReason::ChosenByUser;
            let result_group = &mut review.result.groups[group_index];
            result_group.keeper_candidate_id = candidate_id.clone();
            for image in &mut result_group.images {
                image.is_keeper = image.candidate_id == candidate_id;
            }
            result_group.recoverable_size = result_group
                .total_size
                .checked_sub(candidate.size)
                .ok_or_else(Self::similar_image_rejected)?;
            review.result.total_recoverable_size = review
                .result
                .groups
                .iter()
                .map(|group| group.recoverable_size)
                .sum();
            let mut issued: HashSet<_> = candidates
                .keys()
                .cloned()
                .chain(review.groups.iter().map(|group| group.group_id.clone()))
                .chain(std::iter::once(review.review_id.clone()))
                .collect();
            review.review_id = Self::issue_similar_review_id(&mut issued)?;
        }
        // Rebuild only from scan-time identities/digests. This validates both old/new
        // keepers and every other candidate, never adopting a modified file as new truth.
        let scope = crate::cleaner::MutationScope::confined_to(root.path())
            .map_err(|_| Self::similar_image_rejected())?;
        let cleaner = Cleaner::new();
        let mut snapshots = Vec::new();
        let mut removable_paths = HashMap::new();
        let keepers: HashSet<_> = review
            .groups
            .iter()
            .map(|g| &g.keeper_candidate_id)
            .collect();
        for (id, stored) in &candidates {
            let candidate =
                crate::cleaner::MutationCandidate::new(stored.path.clone(), stored.size);
            if keepers.contains(id) {
                cleaner
                    .revalidate_cleanup_candidate_matching_digest(
                        &candidate,
                        &stored.identity,
                        stored.content_digest,
                        scope.clone(),
                    )
                    .map_err(|_| Self::similar_image_rejected())?;
            } else {
                snapshots.push(
                    crate::cleaner::MutationCandidateSnapshot::capture_with_digest(
                        candidate,
                        stored.identity.clone(),
                        stored.content_digest,
                    )
                    .map_err(|_| Self::similar_image_rejected())?,
                );
                removable_paths.insert(id.clone(), stored.path.clone());
            }
        }
        let preview = cleaner
            .capture_cleanup_preview_matching(
                &snapshots,
                &[crate::cleaner::MutationOperation::Trash],
                scope,
            )
            .map_err(|_| Self::similar_image_rejected())?;
        Ok(PreparedSimilarImageKeeperChange {
            authority_id,
            expected_review_id,
            replacement: StoredSimilarImagePreview {
                captured_at,
                root_identity: root.identity().clone(),
                preview,
                removable_paths,
                candidates,
                review,
            },
        })
    }

    pub(super) fn publish_similar_image_keeper_change(
        &self,
        prepared: PreparedSimilarImageKeeperChange,
    ) -> Result<SimilarImageReview, EmeraldError> {
        // Match the same registry -> review lock order as scan publication.
        // No file hashing runs while either lock is held.
        let mut roots = self
            .selected_roots
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let root = roots
            .resolve(&prepared.authority_id)
            .map_err(Self::selected_root_error)?;
        let mut slot = self
            .similar_image_preview
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let current = slot.as_ref().ok_or_else(Self::similar_image_rejected)?;
        if current.review.review_id != prepared.expected_review_id
            || current.root_identity != *root.identity()
            || prepared.replacement.root_identity != *root.identity()
            || current.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
            || prepared.replacement.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
        {
            return Err(Self::similar_image_rejected());
        }
        let review = prepared.replacement.review.clone();
        *slot = Some(prepared.replacement);
        Ok(review)
    }

    pub(super) fn cleanup_similar_image_review(
        &self,
        authority_id: String,
        expected_review_id: Option<String>,
        candidate_ids: Vec<String>,
        options: FfiCleanupOptions,
    ) -> Result<FfiCleanupResult, EmeraldError> {
        super::super::safe_call(AssertUnwindSafe(|| {
            let (cleaner, plan) = self.prepare_similar_image_cleanup_plan_for_root(
                candidate_ids,
                &options,
                &authority_id,
                expected_review_id.as_deref(),
            )?;
            let operation = plan.operation();
            let result = cleaner
                .execute_cleanup(plan)
                .map_err(|_| Self::similar_image_rejected())?;
            let mut result = Self::ffi_cleanup_result(result, operation, options.dry_run);
            result.errors = result
                .errors
                .iter()
                .map(|_| "A selected similar image could not be moved to Trash".into())
                .collect();
            Ok(result)
        }))
    }

    pub(super) fn prepare_similar_image_cleanup_plan_for_root(
        &self,
        candidate_ids: Vec<String>,
        options: &FfiCleanupOptions,
        authority_id: &str,
        expected_review_id: Option<&str>,
    ) -> Result<(Cleaner, crate::cleaner::CleanupPlan), EmeraldError> {
        let (root, stored) = {
            // Authority validation and review consumption are one acceptance point.
            // Revocation before acceptance wins; a previously resolved lease cannot
            // authorize a new operation. Keep registry -> review ordering consistent
            // with publication, releasing both locks before hashing/cleanup work.
            let mut roots = self
                .selected_roots
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let root = roots
                .resolve(authority_id)
                .map_err(Self::selected_root_error)?;
            let mut slot = self
                .similar_image_preview
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let stored = slot.as_ref().ok_or_else(Self::similar_image_rejected)?;
            // A stale/legacy request must not consume a newer, changed review.
            let matches_review = match expected_review_id {
                Some(id) => id == stored.review.review_id,
                None => !stored
                    .review
                    .groups
                    .iter()
                    .any(|group| group.reason == SimilarImageKeeperReason::ChosenByUser),
            };
            if !matches_review || stored.root_identity != *root.identity() {
                return Err(Self::similar_image_rejected());
            }
            let stored = slot.take().ok_or_else(Self::similar_image_rejected)?;
            (root, stored)
        };
        if stored.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL || candidate_ids.is_empty() {
            return Err(Self::similar_image_rejected());
        }
        let opts = Self::core_cleanup_options(options, FfiFeature::SimilarImagesClean)
            .map_err(|_| Self::similar_image_rejected())?;
        let cleaner = Cleaner::new();
        let mut seen = HashSet::new();
        let mut affected_groups = HashSet::new();
        let mut selected_paths = Vec::with_capacity(candidate_ids.len());
        for id in candidate_ids {
            if !seen.insert(id.clone()) {
                return Err(Self::similar_image_rejected());
            }
            let path = stored
                .removable_paths
                .get(&id)
                .ok_or_else(Self::similar_image_rejected)?;
            let candidate = stored
                .candidates
                .get(&id)
                .ok_or_else(Self::similar_image_rejected)?;
            affected_groups.insert(candidate.group_id.clone());
            selected_paths.push(path.clone());
        }
        let scope = crate::cleaner::MutationScope::confined_to(root.path())
            .map_err(|_| Self::similar_image_rejected())?;
        for group in &stored.review.groups {
            if !affected_groups.contains(&group.group_id) {
                continue;
            }
            let keeper = stored
                .candidates
                .get(&group.keeper_candidate_id)
                .ok_or_else(Self::similar_image_rejected)?;
            cleaner
                .revalidate_cleanup_candidate_matching_digest(
                    &crate::cleaner::MutationCandidate::new(keeper.path.clone(), keeper.size),
                    &keeper.identity,
                    keeper.content_digest,
                    scope.clone(),
                )
                .map_err(|_| Self::similar_image_rejected())?;
        }
        let plan = cleaner
            .prepare_cleanup_from_preview(&stored.preview, &selected_paths, &opts)
            .map_err(|_| Self::similar_image_rejected())?;
        Ok((cleaner, plan))
    }
}

/// The groups, capabilities and preview of one similar-image review, built in one pass.
pub(super) struct BuiltSimilarReview {
    issued_ids: HashSet<String>,
    preview: crate::cleaner::MutationPreview,
    removable_paths: HashMap<String, PathBuf>,
    candidates: HashMap<String, StoredSimilarImageCandidate>,
    pub(super) ffi_groups: Vec<FfiSimilarImageGroup>,
    review_groups: Vec<SimilarImageReviewGroup>,
}
