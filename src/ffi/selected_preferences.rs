//! Read-only reviews are deliberately absent from every mutation preview registry.
use super::*;
use crate::ffi::types::{
    FfiApplicationRunningState, FfiPreferenceObservation, FfiPreferenceOwner,
    FfiPreferenceValidation, FfiSelectedPreferencesReview,
};
use crate::scanner::selected_preferences as scanner;

pub(super) struct StoredReview {
    captured_at: Instant,
    root_path: PathBuf,
    root_identity: FileIdentity,
    inventory_revision: u64,
    generation: u64,
    items: Vec<scanner::Item>,
}

impl From<scanner::State> for FfiPreferenceValidation {
    fn from(state: scanner::State) -> Self {
        use scanner::State as S;
        match state {
            S::ValidXml => Self::ValidXml,
            S::ValidBinary => Self::ValidBinary,
            S::Malformed => Self::Malformed,
            S::PermissionDenied => Self::PermissionDenied,
            S::Unreadable => Self::Unreadable,
            S::NoFollowExcluded => Self::NoFollowExcluded,
            S::NotRegularFile => Self::NotRegularFile,
            S::SizeLimit => Self::SizeLimit,
            S::StructureLimit => Self::StructureLimit,
            S::UnsupportedFormat => Self::UnsupportedFormat,
            S::IdentityChanged => Self::IdentityChanged,
        }
    }
}

fn unavailable() -> EmeraldError {
    EmeraldError::InputUnavailable {
        msg: "Selected preference review is unavailable; scan again".into(),
    }
}

#[uniffi::export]
impl EmeraldEngine {
    pub fn scan_broken_preferences_selected_root(
        &self,
        authority_id: String,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSelectedPreferencesReview, EmeraldError> {
        super::super::safe_call(AssertUnwindSafe(|| {
            let root = self.resolve_selected_root(&authority_id)?;
            // A cancelled/invalid late request must not revoke a newer review.
            if cancel_token.is_cancelled() {
                return Ok(FfiSelectedPreferencesReview {
                    review_id: Self::new_storage_candidate_id()?,
                    root_label: root.safe_label().to_owned(),
                    terminal: FfiScanTerminal::Cancelled,
                    examined_entries: 0,
                    skipped_entries: 0,
                    items: Vec::new(),
                    issues: Vec::new(),
                });
            }
            let generation = self
                .selected_preferences_generation
                .fetch_add(1, Ordering::SeqCst)
                + 1;
            self.selected_preferences_reviews
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clear();
            let revision = self.installed_app_inventory_revision.load(Ordering::SeqCst);
            let out = scanner::scan(root.handle(), scanner::Budget::default(), || {
                cancel_token.is_cancelled()
            })
            .map_err(|_| unavailable())?;
            if generation != self.selected_preferences_generation.load(Ordering::SeqCst)
                || revision != self.installed_app_inventory_revision.load(Ordering::SeqCst)
                || !self
                    .resolve_selected_root(&authority_id)
                    .is_ok_and(|r| r == root)
            {
                return Err(EmeraldError::IdentityChanged {
                    msg: "Preference review context changed; scan again".into(),
                });
            }
            let mut issues = Vec::new();
            if out.entry_limit {
                issues.push(FfiScanIssueReason::EntryBudgetExceeded);
            }
            if out.result_limit {
                issues.push(FfiScanIssueReason::FindingLimitExceeded);
            }
            if out.byte_limit {
                issues.push(FfiScanIssueReason::TotalBytesExceeded);
            }
            if out.deadline {
                issues.push(FfiScanIssueReason::DeadlineExceeded);
            }
            if out.unavailable {
                issues.push(FfiScanIssueReason::InputUnavailable);
            }
            let mut items = Vec::with_capacity(out.items.len());
            let mut snapshots = out.items;
            for item in &mut snapshots {
                if !scanner::identity_matches(root.handle(), item) {
                    item.state = scanner::State::IdentityChanged;
                }
                let reason = match item.state {
                    scanner::State::ValidXml
                    | scanner::State::ValidBinary
                    | scanner::State::Malformed => None,
                    scanner::State::PermissionDenied => Some(FfiScanIssueReason::PermissionDenied),
                    scanner::State::SizeLimit => Some(FfiScanIssueReason::FileTooLarge),
                    scanner::State::IdentityChanged => Some(FfiScanIssueReason::IdentityChanged),
                    _ => Some(FfiScanIssueReason::InputUnavailable),
                };
                if let Some(reason) = reason {
                    if !issues.contains(&reason) {
                        issues.push(reason);
                    }
                }
                items.push(FfiPreferenceObservation {
                    candidate_id: Self::new_storage_candidate_id()?,
                    safe_name: sanitize_protection_display_text(&item.name.to_string_lossy()),
                    location_label: root.safe_label().to_owned(),
                    logical_size: item.size,
                    validation: item.state.into(),
                    owner: FfiPreferenceOwner::Unknown,
                    running_state: FfiApplicationRunningState::Unknown,
                });
            }
            let review_id = Self::new_storage_candidate_id()?;
            let terminal = if out.cancelled {
                FfiScanTerminal::Cancelled
            } else if !issues.is_empty() {
                FfiScanTerminal::Partial
            } else {
                FfiScanTerminal::Completed
            };
            let mut reviews = self
                .selected_preferences_reviews
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if generation != self.selected_preferences_generation.load(Ordering::SeqCst) {
                return Err(unavailable());
            }
            reviews.insert(
                review_id.clone(),
                StoredReview {
                    captured_at: Instant::now(),
                    root_path: root.path().to_owned(),
                    root_identity: root.identity().clone(),
                    inventory_revision: revision,
                    generation,
                    items: snapshots,
                },
            );
            Ok(FfiSelectedPreferencesReview {
                review_id,
                root_label: root.safe_label().to_owned(),
                terminal,
                examined_entries: out.examined,
                skipped_entries: out.skipped,
                items,
                issues,
            })
        }))
    }

    pub fn validate_broken_preferences_review(
        &self,
        authority_id: String,
        review_id: String,
    ) -> Result<bool, EmeraldError> {
        super::super::safe_call(AssertUnwindSafe(|| {
            let root = self.resolve_selected_root(&authority_id)?;
            let mut reviews = self
                .selected_preferences_reviews
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let valid = reviews.get(&review_id).is_some_and(|r| {
                r.captured_at.elapsed() <= Self::CLEANUP_PREVIEW_TTL
                    && r.generation == self.selected_preferences_generation.load(Ordering::SeqCst)
                    && r.inventory_revision
                        == self.installed_app_inventory_revision.load(Ordering::SeqCst)
                    && r.root_path == root.path()
                    && r.root_identity.matches_scope_root(root.identity())
                    && r.items
                        .iter()
                        .all(|i| scanner::identity_matches(root.handle(), i))
            });
            if !valid {
                reviews.remove(&review_id);
            }
            Ok(valid)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scan(engine: &EmeraldEngine, root: &Path) -> (String, FfiSelectedPreferencesReview) {
        let authority = engine
            .register_selected_root(root.canonicalize().unwrap().display().to_string())
            .unwrap()
            .authority_id;
        let review = engine
            .scan_broken_preferences_selected_root(authority.clone(), &CancellationToken::new())
            .unwrap();
        (authority, review)
    }

    #[test]
    fn selected_preferences_opaque_read_only_review_rejects_mutation_and_unknown_authority() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("com.apple.Finder.plist"), b"<plist><dict>").unwrap();
        let engine = EmeraldEngine::new();
        let (authority, review) = scan(&engine, root.path());
        assert_eq!(review.terminal, FfiScanTerminal::Completed);
        assert_eq!(
            review.items[0].validation,
            FfiPreferenceValidation::Malformed
        );
        assert_eq!(review.items[0].owner, FfiPreferenceOwner::Unknown);
        assert_eq!(
            review.items[0].running_state,
            FfiApplicationRunningState::Unknown
        );
        assert!(!review.items[0].candidate_id.contains("Finder"));
        assert!(!review.root_label.contains('/'));
        assert!(engine.storage_cleanup_previews.lock().unwrap().is_empty());
        assert!(engine
            .cleanup_selected_storage(
                authority.clone(),
                vec![review.items[0].candidate_id.clone()],
                FfiCleanupOptions {
                    use_trash: true,
                    secure_delete: false,
                    force: false,
                    dry_run: true
                },
                FfiFeature::CleanBrokenPreferences
            )
            .is_err());
        assert!(engine
            .scan_broken_preferences_selected_root("unknown".into(), &CancellationToken::new())
            .is_err());
        assert!(root.path().join("com.apple.Finder.plist").exists());
    }

    #[test]
    fn selected_preferences_snapshot_rejects_replacement_wrong_root_revoke_inventory_and_rescan() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let file = root.path().join("a.plist");
        std::fs::write(&file, b"<plist><dict>").unwrap();
        let engine = EmeraldEngine::new();
        let (authority, review) = scan(&engine, root.path());
        assert!(engine
            .validate_broken_preferences_review(authority.clone(), review.review_id.clone())
            .unwrap());
        let wrong = engine
            .register_selected_root(other.path().canonicalize().unwrap().display().to_string())
            .unwrap()
            .authority_id;
        assert!(!engine
            .validate_broken_preferences_review(wrong, review.review_id)
            .unwrap());
        let (_, first) = scan(&engine, root.path());
        let (_, second) = scan(&engine, root.path());
        assert!(!engine
            .validate_broken_preferences_review(authority.clone(), first.review_id)
            .unwrap());
        std::fs::rename(&file, root.path().join("held")).unwrap();
        std::fs::write(&file, b"<plist><dict>").unwrap();
        assert!(!engine
            .validate_broken_preferences_review(authority.clone(), second.review_id)
            .unwrap());
        let (_, fresh) = scan(&engine, root.path());
        engine
            .installed_app_inventory_revision
            .fetch_add(1, Ordering::SeqCst);
        assert!(!engine
            .validate_broken_preferences_review(authority.clone(), fresh.review_id)
            .unwrap());
        engine.revoke_selected_root(authority.clone());
        assert!(engine
            .validate_broken_preferences_review(authority, "old".into())
            .is_err());
    }

    #[test]
    fn selected_preferences_cancel_expiry_and_changed_root_never_validate_as_fresh() {
        let root = tempfile::tempdir().unwrap();
        let engine = EmeraldEngine::new();
        let (authority, review) = scan(&engine, root.path());
        engine
            .selected_preferences_reviews
            .lock()
            .unwrap()
            .get_mut(&review.review_id)
            .unwrap()
            .captured_at =
            Instant::now() - EmeraldEngine::CLEANUP_PREVIEW_TTL - Duration::from_secs(1);
        assert!(!engine
            .validate_broken_preferences_review(authority.clone(), review.review_id)
            .unwrap());
        let token = CancellationToken::new();
        token.cancel();
        let cancelled = engine
            .scan_broken_preferences_selected_root(authority.clone(), &token)
            .unwrap();
        assert_eq!(cancelled.terminal, FfiScanTerminal::Cancelled);
        let held = root.path().with_extension("held");
        std::fs::rename(root.path(), &held).unwrap();
        std::fs::create_dir(root.path()).unwrap();
        assert!(engine
            .validate_broken_preferences_review(authority, cancelled.review_id)
            .is_err());
        std::fs::remove_dir(root.path()).unwrap();
        std::fs::rename(held, root.path()).unwrap();
    }

    #[test]
    fn selected_preferences_cancelled_or_invalid_late_request_preserves_current_review() {
        let root = tempfile::tempdir().unwrap();
        let engine = EmeraldEngine::new();
        let (authority, current) = scan(&engine, root.path());
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let result = engine
            .scan_broken_preferences_selected_root(authority.clone(), &cancelled)
            .unwrap();
        assert_eq!(result.terminal, FfiScanTerminal::Cancelled);
        assert!(engine
            .validate_broken_preferences_review(authority.clone(), current.review_id.clone())
            .unwrap());
        assert!(engine
            .scan_broken_preferences_selected_root("unknown".into(), &CancellationToken::new())
            .is_err());
        assert!(engine
            .validate_broken_preferences_review(authority, current.review_id)
            .unwrap());
    }
}
