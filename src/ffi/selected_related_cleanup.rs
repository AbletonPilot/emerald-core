//! One-shot, scan-bound Trash authority for strongly attributable related files.
//! Raw paths never cross the UI boundary. A restored bookmark must register the
//! same selected root again for both confirmation and execution.

use super::*;
use crate::cleaner::{
    MutationCandidate, MutationCandidateSnapshot, MutationOperation, MutationPreview, MutationScope,
};
use crate::ffi::types::{
    FfiApplicationRelatedFile, FfiApplicationRelatedTrashItemTerminal,
    FfiApplicationRelatedTrashReceipt, FfiApplicationRelatedTrashResult,
    FfiApplicationRelatedTrashSelection, FfiApplicationRelatedTrashTerminal,
};
use crate::ffi::types::{FfiApplicationRunningState, FfiApplicationRunningStateCallback};
use std::os::unix::fs::MetadataExt;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum RelatedAppIdentity {
    Installed {
        path: PathBuf,
        identity: FileIdentity,
    },
    Historical(crate::uninstaller::HistoricalOwner),
}

impl RelatedAppIdentity {
    pub(super) fn origin(&self) -> FfiApplicationRelatedOrigin {
        match self {
            Self::Installed { .. } => FfiApplicationRelatedOrigin::Installed,
            Self::Historical(_) => FfiApplicationRelatedOrigin::Historical,
        }
    }
}

pub(super) struct StoredCandidate {
    pub(super) path: PathBuf,
    pub(super) identity: FileIdentity,
    pub(super) display: FfiApplicationRelatedFile,
}

pub(super) struct StoredScan {
    pub(super) app_inventory_id: String,
    scan_generation: u64,
    inventory_revision: u64,
    captured_at: Instant,
    root_path: PathBuf,
    root_identity: FileIdentity,
    app_identity: RelatedAppIdentity,
    candidates: HashMap<String, StoredCandidate>,
    preview: MutationPreview,
}

pub(super) struct StoredConfirmation {
    pub(super) app_inventory_id: String,
    scan_generation: u64,
    inventory_revision: u64,
    grant_id: String,
    captured_at: Instant,
    root_path: PathBuf,
    root_identity: FileIdentity,
    app_identity: RelatedAppIdentity,
    selected: Vec<(String, StoredCandidate)>,
    preview: MutationPreview,
}

fn denied() -> EmeraldError {
    EmeraldError::PermissionDenied {
        msg: "Related-data selection changed or expired; scan again".into(),
    }
}

impl StoredScan {
    pub(super) fn capture(
        root: &SelectedRootLease,
        app_inventory_id: String,
        app_identity: RelatedAppIdentity,
        candidates: HashMap<String, StoredCandidate>,
        scan_generation: u64,
        inventory_revision: u64,
    ) -> Result<(Self, HashSet<String>), EmeraldError> {
        let mut candidates = candidates;
        let mut snapshots = candidates
            .iter()
            .map(|(id, candidate)| {
                MutationCandidateSnapshot::capture(
                    MutationCandidate::new(
                        candidate.path.clone(),
                        candidate.display.logical_size.ok_or_else(denied)?,
                    ),
                    candidate.identity.clone(),
                )
                .map(|snapshot| (id.clone(), snapshot))
                .map_err(|_| denied())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let scope = MutationScope::confined_to(root.path()).map_err(|_| denied())?;
        let capture = |snapshots: &[(String, MutationCandidateSnapshot)]| {
            let snapshots: Vec<_> = snapshots
                .iter()
                .map(|(_, snapshot)| snapshot.clone())
                .collect();
            Cleaner::new().capture_cleanup_preview_matching(
                &snapshots,
                &[MutationOperation::Trash],
                scope.clone(),
            )
        };
        // A file that changed since the walk (a live cache) loses its own authority; it no
        // longer fails the scan. The batch is tried whole first.
        let mut dropped = HashSet::new();
        let preview = match capture(&snapshots) {
            Ok(preview) => preview,
            Err(_) => {
                snapshots.retain(|item| {
                    let captured = capture(std::slice::from_ref(item)).is_ok();
                    if !captured {
                        dropped.insert(item.0.clone());
                    }
                    captured
                });
                candidates.retain(|id, _| !dropped.contains(id));
                capture(&snapshots).map_err(|_| denied())?
            }
        };
        Ok((
            Self {
                app_inventory_id,
                scan_generation,
                inventory_revision,
                captured_at: Instant::now(),
                root_path: root.path().to_owned(),
                root_identity: root.identity().clone(),
                app_identity,
                candidates,
                preview,
            },
            dropped,
        ))
    }
}

impl EmeraldEngine {
    /// The two ID namespaces never fall back to each other or resolve by name.
    /// Historical paths are private evidence only; they cannot resolve icons/Finder.
    pub(super) fn related_app_target(
        &self,
        id: &str,
    ) -> Result<(crate::uninstaller::InstalledApp, RelatedAppIdentity), EmeraldError> {
        if id.starts_with("owner-") {
            let changed = || EmeraldError::IdentityChanged {
                msg: "Historical app evidence is unavailable or changed; refresh observations"
                    .into(),
            };
            // Match inventory publication lock order: history, then live inventory.
            let history = self
                .application_owner_history
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let owner = history.historical_target(id).ok_or_else(changed)?;
            let app = owner.app();
            if self
                .installed_app_inventory
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .values()
                .any(|stored| stored.app.bundle_id == app.bundle_id)
            {
                return Err(changed());
            }
            Ok((app, RelatedAppIdentity::Historical(owner)))
        } else {
            let (mut app, path, identity) = self
                .installed_app_inventory_target(id)
                .map_err(Self::installed_app_icon_error)?;
            app.path = Self::validate_installed_app_path(&path, &identity)
                .map_err(Self::installed_app_icon_error)?;
            Ok((app, RelatedAppIdentity::Installed { path, identity }))
        }
    }

    fn related_selection_identity_valid(
        &self,
        inventory_id: &str,
        app_identity: &RelatedAppIdentity,
        root: &SelectedRootLease,
        root_path: &Path,
        root_identity: &FileIdentity,
    ) -> bool {
        if root.is_read_only()
            || root.path() != root_path
            || !root_identity.matches_scope_root(root.identity())
        {
            return false;
        }
        self.related_app_target(inventory_id)
            .is_ok_and(|(_, now)| now == *app_identity)
    }

    fn related_app_running_state(
        &self,
        inventory_id: &str,
        observer: &dyn FfiApplicationRunningStateCallback,
    ) -> FfiApplicationRunningState {
        let Ok((app, identity)) = self.related_app_target(inventory_id) else {
            return FfiApplicationRunningState::Unknown;
        };
        let path = match identity {
            RelatedAppIdentity::Installed { path, .. } => {
                let Some(path) = path.to_str() else {
                    return FfiApplicationRunningState::Unknown;
                };
                Some(path.to_owned())
            }
            RelatedAppIdentity::Historical(_) => None,
        };
        observer.running_state(path, app.bundle_id)
    }

    fn prepare_related_trash_inner(
        &self,
        authority_id: String,
        scan_id: String,
        inventory_id: String,
        grant_id: String,
        candidate_ids: Vec<String>,
    ) -> Result<FfiApplicationRelatedTrashSelection, EmeraldError> {
        // Consume the scan capability even for invalid input; no stale subset can replay.
        let stored = self
            .selected_related_reviews
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&scan_id)
            .ok_or_else(denied)?;
        let root = self.resolve_selected_root(&authority_id)?;
        if stored.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
            || self.selected_related_generation.load(Ordering::SeqCst) != stored.scan_generation
            || self.installed_app_inventory_revision.load(Ordering::SeqCst)
                != stored.inventory_revision
            || stored.app_inventory_id != inventory_id
            || grant_id.is_empty()
            || candidate_ids.is_empty()
            || !self.related_selection_identity_valid(
                &inventory_id,
                &stored.app_identity,
                &root,
                &stored.root_path,
                &stored.root_identity,
            )
        {
            return Err(denied());
        }
        let mut seen = HashSet::new();
        let mut selected = Vec::with_capacity(candidate_ids.len());
        let mut logical_size = 0_u64;
        for id in candidate_ids {
            if !seen.insert(id.clone()) {
                return Err(denied());
            }
            let candidate = stored.candidates.get(&id).ok_or_else(denied)?;
            if !candidate.display.trash_eligible
                || candidate.display.classification
                    != FfiApplicationRelatedClassification::Attributable
                || candidate.display.evidence_strength
                    != FfiApplicationRelatedEvidenceStrength::Strong
                || candidate.display.access != FfiApplicationRelatedAccess::Readable
                || candidate.display.is_directory
                || candidate.display.app_inventory_id != inventory_id
                || candidate.display.source_authority_id != scan_id
            {
                return Err(denied());
            }
            let size = candidate.display.logical_size.ok_or_else(denied)?;
            logical_size = logical_size.checked_add(size).ok_or_else(denied)?;
            selected.push((
                id,
                StoredCandidate {
                    path: candidate.path.clone(),
                    identity: candidate.identity.clone(),
                    display: candidate.display.clone(),
                },
            ));
        }
        let confirmation_id = Self::new_storage_candidate_id()?;
        let items = selected
            .iter()
            .map(|(_, candidate)| candidate.display.clone())
            .collect();
        let mut confirmations = self
            .selected_related_confirmations
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if self.selected_related_generation.load(Ordering::SeqCst) != stored.scan_generation
            || self.installed_app_inventory_revision.load(Ordering::SeqCst)
                != stored.inventory_revision
        {
            return Err(denied());
        }
        confirmations.insert(
            confirmation_id.clone(),
            StoredConfirmation {
                app_inventory_id: inventory_id.clone(),
                grant_id,
                scan_generation: stored.scan_generation,
                inventory_revision: stored.inventory_revision,
                captured_at: stored.captured_at,
                root_path: stored.root_path,
                root_identity: stored.root_identity,
                app_identity: stored.app_identity,
                selected,
                preview: stored.preview,
            },
        );
        Ok(FfiApplicationRelatedTrashSelection {
            confirmation_id,
            app_inventory_id: inventory_id,
            items,
            logical_size,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_related_trash_inner(
        &self,
        authority_id: String,
        confirmation_id: String,
        inventory_id: String,
        grant_id: String,
        cancel_token: &CancellationToken,
        fixture_trash: Option<&Path>,
        running_state: &impl Fn(&str) -> FfiApplicationRunningState,
        before_target: impl FnMut(u64, u64, &Path),
    ) -> Result<FfiApplicationRelatedTrashResult, EmeraldError> {
        // One-shot before any validation or mutation. A failed attempt needs a new scan.
        let stored = self
            .selected_related_confirmations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&confirmation_id)
            .ok_or_else(denied)?;
        let root = self.resolve_selected_root(&authority_id)?;
        if stored.captured_at.elapsed() > Self::CLEANUP_PREVIEW_TTL
            || self.selected_related_generation.load(Ordering::SeqCst) != stored.scan_generation
            || self.installed_app_inventory_revision.load(Ordering::SeqCst)
                != stored.inventory_revision
            || stored.app_inventory_id != inventory_id
            || stored.grant_id != grant_id
            || cancel_token.is_cancelled()
            || !self.related_selection_identity_valid(
                &inventory_id,
                &stored.app_identity,
                &root,
                &stored.root_path,
                &stored.root_identity,
            )
        {
            return Err(denied());
        }
        let state = running_state(&inventory_id);
        if state != FfiApplicationRunningState::NotRunning {
            return Ok(FfiApplicationRelatedTrashResult {
                terminal: if state == FfiApplicationRunningState::Running {
                    FfiApplicationRelatedTrashTerminal::RunningApp
                } else {
                    FfiApplicationRelatedTrashTerminal::RunningAppUnavailable
                },
                items: stored
                    .selected
                    .iter()
                    .map(|(id, candidate)| FfiApplicationRelatedTrashReceipt {
                        candidate_id: id.clone(),
                        safe_name: candidate.display.safe_name.clone(),
                        logical_size: candidate.display.logical_size.unwrap_or(0),
                        terminal: FfiApplicationRelatedTrashItemTerminal::Skipped,
                    })
                    .collect(),
                confirmed_moved_count: 0,
                confirmed_moved_logical_bytes: 0,
            });
        }
        let mut nodes = HashMap::new();
        let mut identities = HashMap::new();
        let mut paths = Vec::with_capacity(stored.selected.len());
        for (_, candidate) in &stored.selected {
            if !candidate.identity.is_file() {
                return Err(denied());
            }
            let node = self
                .selected_roots
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .register_node_matching(
                    &authority_id,
                    &candidate.path,
                    &candidate.identity,
                    SelectedNodeKind::File,
                )
                .map_err(|_| denied())?;
            let metadata = std::fs::symlink_metadata(&candidate.path).map_err(|_| denied())?;
            if !metadata.is_file() || metadata.nlink() != 1 {
                return Err(denied());
            }
            nodes.insert(candidate.path.clone(), node.node_id);
            identities.insert(candidate.path.clone(), candidate.identity.clone());
            paths.push(candidate.path.clone());
        }
        let cleaner = Cleaner::new();
        let plan = cleaner
            .prepare_cleanup_from_preview(&stored.preview, &paths, &CleanupOptions::safe())
            .map_err(|_| denied())?;
        let outcome = cleaner
            .execute_cleanup_with_admission(
                plan,
                before_target,
                || {
                    cancel_token.is_cancelled()
                        || self.selected_related_generation.load(Ordering::SeqCst)
                            != stored.scan_generation
                        || self.installed_app_inventory_revision.load(Ordering::SeqCst)
                            != stored.inventory_revision
                        || self.resolve_selected_root(&authority_id).is_err()
                },
                |path| {
                    if self.selected_related_generation.load(Ordering::SeqCst)
                        != stored.scan_generation
                        || self.installed_app_inventory_revision.load(Ordering::SeqCst)
                            != stored.inventory_revision
                        || running_state(&inventory_id) != FfiApplicationRunningState::NotRunning
                        || !self.related_selection_identity_valid(
                            &inventory_id,
                            &stored.app_identity,
                            &root,
                            &stored.root_path,
                            &stored.root_identity,
                        )
                    {
                        return Err(CleanError::IdentityMismatch {
                            path: "related item".into(),
                            reason: "application or grant changed".into(),
                        });
                    }
                    let node_id = nodes
                        .get(path)
                        .ok_or_else(|| CleanError::IdentityMismatch {
                            path: "related item".into(),
                            reason: "candidate was not reviewed".into(),
                        })?;
                    let lease = self
                        .selected_roots
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .resolve_item(&authority_id, node_id)
                        .map_err(|_| CleanError::IdentityMismatch {
                            path: "related item".into(),
                            reason: "candidate changed".into(),
                        })?;
                    let metadata =
                        lease
                            .handle()
                            .metadata()
                            .map_err(|_| CleanError::IdentityMismatch {
                                path: "related item".into(),
                                reason: "candidate unavailable".into(),
                            })?;
                    if !metadata.is_file()
                        || metadata.nlink() != 1
                        || identities.get(path) != Some(lease.identity())
                    {
                        return Err(CleanError::IdentityMismatch {
                            path: "related item".into(),
                            reason: "candidate changed".into(),
                        });
                    }
                    Ok(())
                },
                fixture_trash,
            )
            .map_err(|_| denied())?;
        let indeterminate = matches!(
            outcome.terminal,
            MutationExecutionTerminal::Critical(CleanError::RecoveryRequired)
        );
        let terminal = if indeterminate {
            FfiApplicationRelatedTrashTerminal::Indeterminate
        } else {
            match outcome.terminal {
                MutationExecutionTerminal::Completed => {
                    FfiApplicationRelatedTrashTerminal::Completed
                }
                MutationExecutionTerminal::Cancelled { .. } => {
                    FfiApplicationRelatedTrashTerminal::Cancelled
                }
                _ => FfiApplicationRelatedTrashTerminal::Partial,
            }
        };
        let uncertain_index = indeterminate
            .then(|| {
                outcome
                    .target_terminals
                    .iter()
                    .position(|state| *state != MutationTargetTerminal::Completed)
            })
            .flatten();
        let items: Vec<_> = stored
            .selected
            .iter()
            .enumerate()
            .map(|(index, (id, candidate))| {
                let state = outcome
                    .target_terminals
                    .get(index)
                    .copied()
                    .unwrap_or(MutationTargetTerminal::NotAttempted);
                let terminal = if Some(index) == uncertain_index {
                    FfiApplicationRelatedTrashItemTerminal::Indeterminate
                } else {
                    match state {
                        MutationTargetTerminal::Completed => {
                            FfiApplicationRelatedTrashItemTerminal::MovedToTrash
                        }
                        MutationTargetTerminal::IdentityChanged => {
                            FfiApplicationRelatedTrashItemTerminal::Rejected
                        }
                        MutationTargetTerminal::OrdinaryFailure => {
                            FfiApplicationRelatedTrashItemTerminal::Failed
                        }
                        MutationTargetTerminal::NotAttempted => {
                            FfiApplicationRelatedTrashItemTerminal::Skipped
                        }
                    }
                };
                FfiApplicationRelatedTrashReceipt {
                    candidate_id: id.clone(),
                    safe_name: candidate.display.safe_name.clone(),
                    logical_size: candidate.display.logical_size.unwrap_or(0),
                    terminal,
                }
            })
            .collect();
        let confirmed_moved_count = items
            .iter()
            .filter(|item| item.terminal == FfiApplicationRelatedTrashItemTerminal::MovedToTrash)
            .count() as u64;
        let confirmed_moved_logical_bytes = items
            .iter()
            .filter(|item| item.terminal == FfiApplicationRelatedTrashItemTerminal::MovedToTrash)
            .fold(0_u64, |sum, item| sum.saturating_add(item.logical_size));
        Ok(FfiApplicationRelatedTrashResult {
            terminal,
            items,
            confirmed_moved_count,
            confirmed_moved_logical_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A related file that changed after the walk (a live cache) loses its own cleanup
    /// authority; the scan and every other file keep theirs.
    #[test]
    fn a_related_file_changed_before_capture_is_dropped_not_a_failed_scan() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::write(root.join("kept"), b"one").unwrap();
        std::fs::write(root.join("busy"), b"two").unwrap();
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap()
            .authority_id;
        let lease = engine.resolve_selected_root(&authority).unwrap();
        let candidate = |name: &str| {
            let path = root.join(name);
            let display = FfiApplicationRelatedFile {
                candidate_id: name.into(),
                app_inventory_id: "app".into(),
                source_authority_id: authority.clone(),
                safe_name: name.into(),
                location_label: "Cache".into(),
                logical_size: Some(3),
                classification: FfiApplicationRelatedClassification::Attributable,
                evidence_strength: FfiApplicationRelatedEvidenceStrength::Strong,
                attribution_reason: String::new(),
                access: FfiApplicationRelatedAccess::Readable,
                is_directory: false,
                trash_eligible: true,
                excluded: false,
            };
            let identity = FileIdentity::capture(&path).unwrap();
            (
                name.to_string(),
                StoredCandidate {
                    path,
                    identity,
                    display,
                },
            )
        };
        let candidates = HashMap::from([candidate("kept"), candidate("busy")]);
        std::fs::write(root.join("busy"), b"two grew").unwrap();
        let app_identity = RelatedAppIdentity::Installed {
            path: root.clone(),
            identity: FileIdentity::capture(&root).unwrap(),
        };

        let (stored, dropped) =
            StoredScan::capture(&lease, "app".into(), app_identity, candidates, 1, 1)
                .expect("one changed file must not fail the related-data scan");

        assert_eq!(dropped, HashSet::from(["busy".to_string()]));
        assert_eq!(stored.candidates.len(), 1);
        assert!(stored.candidates.contains_key("kept"));
    }

    struct Fixture {
        _temp: tempfile::TempDir,
        engine: EmeraldEngine,
        inventory_id: String,
        root: PathBuf,
        candidate_ids: Vec<String>,
        shared_id: String,
        scan_id: String,
        trash: PathBuf,
    }

    impl Fixture {
        fn historical() -> Self {
            let mut fixture = Self::new(true);
            let (mut app, path, _) = fixture
                .engine
                .installed_app_inventory_target(&fixture.inventory_id)
                .unwrap();
            app.path = path.clone();
            std::fs::create_dir(path.join("Contents")).unwrap();
            let mut plist = plist::Dictionary::new();
            plist.insert(
                "CFBundleIdentifier".into(),
                plist::Value::String(app.bundle_id.clone()),
            );
            plist::Value::Dictionary(plist)
                .to_file_xml(path.join("Contents/Info.plist"))
                .unwrap();
            let report = fixture
                .engine
                .publicize_application_inventory(crate::uninstaller::InventoryReport {
                    apps: vec![app],
                    roots: vec![(
                        crate::uninstaller::InventoryRoot::Applications,
                        crate::uninstaller::InventoryRootState::Enumerated,
                    )],
                })
                .unwrap();
            let owner = report.owners[0].owner_id.clone();
            // Merely move a synthetic bundle outside known roots; we must NOT
            // claim global removal. Never touch a real installed application.
            std::fs::rename(&path, fixture._temp.path().join("StillExists.app")).unwrap();
            fixture
                .engine
                .publicize_application_inventory(crate::uninstaller::InventoryReport {
                    apps: vec![],
                    roots: vec![(
                        crate::uninstaller::InventoryRoot::Applications,
                        crate::uninstaller::InventoryRootState::Enumerated,
                    )],
                })
                .unwrap();
            fixture.inventory_id = owner;
            let scan = fixture.historical_scan();
            assert_eq!(scan.origin, FfiApplicationRelatedOrigin::Historical);
            fixture.scan_id = scan.source_authority_id;
            fixture.candidate_ids = scan
                .files
                .iter()
                .filter(|file| file.trash_eligible)
                .map(|file| file.candidate_id.clone())
                .collect();
            fixture.shared_id = scan
                .files
                .iter()
                .find(|file| file.classification == FfiApplicationRelatedClassification::Shared)
                .unwrap()
                .candidate_id
                .clone();
            fixture
        }

        fn historical_scan(&self) -> FfiApplicationRelatedScanResult {
            let authority = self.authority();
            let scan = self
                .engine
                .scan_application_related_selected_root(
                    self.inventory_id.clone(),
                    authority.clone(),
                    &CancellationToken::new(),
                )
                .unwrap();
            self.engine.revoke_selected_root(authority);
            scan
        }

        fn new(two_owned: bool) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let app_path = temp.path().join("Example.app");
            std::fs::create_dir(&app_path).unwrap();
            let root = temp.path().join("selected");
            std::fs::create_dir_all(root.join("Library/Caches")).unwrap();
            std::fs::create_dir_all(root.join("Library/Group Containers")).unwrap();
            std::fs::write(root.join("Library/Caches/com.example.editor"), b"one").unwrap();
            std::fs::write(
                root.join("Library/Group Containers/com.example.editor"),
                b"shared",
            )
            .unwrap();
            if two_owned {
                std::fs::create_dir_all(root.join("Library/Preferences")).unwrap();
                std::fs::write(
                    root.join("Library/Preferences/com.example.editor.plist"),
                    b"two",
                )
                .unwrap();
            }
            let trash = temp.path().join("fixture-trash");
            std::fs::create_dir(&trash).unwrap();
            let engine = EmeraldEngine::new();
            let inventory_id = engine
                .publicize_installed_apps(vec![crate::uninstaller::InstalledApp {
                    name: "Example".into(),
                    bundle_id: "com.example.editor".into(),
                    path: app_path,
                    version: None,
                    size: 1,
                    is_app_store: false,
                }])
                .unwrap()[0]
                .inventory_id
                .clone();
            let root = root.canonicalize().unwrap();
            let authority = engine
                .register_selected_root(root.display().to_string())
                .unwrap();
            let scan = engine
                .scan_application_related_selected_root(
                    inventory_id.clone(),
                    authority.authority_id.clone(),
                    &CancellationToken::new(),
                )
                .unwrap();
            assert_eq!(scan.status, FfiApplicationRelatedStatus::Completed);
            let candidate_ids = scan
                .files
                .iter()
                .filter(|item| {
                    item.classification == FfiApplicationRelatedClassification::Attributable
                })
                .map(|item| item.candidate_id.clone())
                .collect();
            let shared_id = scan
                .files
                .iter()
                .find(|item| item.classification == FfiApplicationRelatedClassification::Shared)
                .unwrap()
                .candidate_id
                .clone();
            assert!(engine.revoke_selected_root(authority.authority_id.clone()));
            Self {
                _temp: temp,
                engine,
                inventory_id,
                root,
                candidate_ids,
                shared_id,
                scan_id: authority.authority_id,
                trash,
            }
        }

        fn authority(&self) -> String {
            self.engine
                .register_selected_root(self.root.display().to_string())
                .unwrap()
                .authority_id
        }

        fn prepare(
            &self,
            ids: Vec<String>,
        ) -> Result<FfiApplicationRelatedTrashSelection, EmeraldError> {
            let authority = self.authority();
            let result = self.engine.prepare_related_trash_inner(
                authority.clone(),
                self.scan_id.clone(),
                self.inventory_id.clone(),
                "grant".into(),
                ids,
            );
            self.engine.revoke_selected_root(authority);
            result
        }

        fn execute(
            &self,
            selection: &FfiApplicationRelatedTrashSelection,
        ) -> Result<FfiApplicationRelatedTrashResult, EmeraldError> {
            let authority = self.authority();
            let result = self.engine.execute_related_trash_inner(
                authority.clone(),
                selection.confirmation_id.clone(),
                self.inventory_id.clone(),
                "grant".into(),
                &CancellationToken::new(),
                Some(&self.trash),
                &|_| FfiApplicationRunningState::NotRunning,
                |_, _, _| {},
            );
            self.engine.revoke_selected_root(authority);
            result
        }
    }

    #[test]
    fn historical_related_trash_only_cache_exact_receipts_and_replay() {
        let fixture = Fixture::historical();
        assert_eq!(fixture.candidate_ids.len(), 1);
        // Historical ID can never become a live icon/Finder identity.
        assert!(fixture
            .engine
            .installed_app_inventory_target(&fixture.inventory_id)
            .is_err());
        let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
        assert_eq!(selection.logical_size, 3);
        let result = fixture.execute(&selection).unwrap();
        assert_eq!(result.confirmed_moved_count, 1);
        assert_eq!(result.confirmed_moved_logical_bytes, 3);
        assert!(fixture.trash.join("com.example.editor").is_file());
        assert!(fixture
            .root
            .join("Library/Preferences/com.example.editor.plist")
            .is_file());
        assert!(fixture
            .root
            .join("Library/Group Containers/com.example.editor")
            .is_file());
        assert!(fixture._temp.path().join("StillExists.app").is_dir());
        assert!(fixture.execute(&selection).is_err());
    }

    #[test]
    fn historical_related_nested_cache_flows_through_production_review_and_central_trash() {
        let mut fixture = Fixture::historical();
        let cache = fixture.root.join("Library/Caches/com.example.editor");
        std::fs::rename(&cache, cache.with_extension("old-fixture")).unwrap();
        std::fs::create_dir_all(cache.join("nested")).unwrap();
        std::fs::write(cache.join("nested/data.cache"), b"12345678").unwrap();
        let scan = fixture.historical_scan();
        assert_eq!(scan.status, FfiApplicationRelatedStatus::Completed);
        let file = scan.files.iter().find(|file| file.trash_eligible).unwrap();
        assert_eq!(file.safe_name, "data.cache");
        assert_eq!(file.logical_size, Some(8));
        assert!(!file.safe_name.contains('/'));
        assert!(!file.location_label.contains('/'));
        fixture.candidate_ids = vec![file.candidate_id.clone()];
        fixture.scan_id = scan.source_authority_id;
        let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
        let result = fixture.execute(&selection).unwrap();
        assert_eq!(result.confirmed_moved_count, 1);
        assert_eq!(result.confirmed_moved_logical_bytes, 8);
        assert!(!cache.join("nested/data.cache").exists());
        assert!(
            cache.join("nested").is_dir(),
            "Directories are never mutation targets"
        );
        assert_eq!(
            std::fs::read(fixture.trash.join("data.cache")).unwrap(),
            b"12345678"
        );
        assert!(fixture
            .historical_scan()
            .files
            .iter()
            .all(|file| !file.trash_eligible));
    }

    #[test]
    fn historical_related_known_live_copy_is_typed_rejection_not_fallback() {
        let fixture = Fixture::historical();
        let mut live = fixture
            .engine
            .related_app_target(&fixture.inventory_id)
            .unwrap()
            .0;
        live.path = fixture
            ._temp
            .path()
            .join("StillExists.app")
            .canonicalize()
            .unwrap();
        let fresh = fixture.engine.publicize_installed_apps(vec![live]).unwrap();
        assert_ne!(fresh[0].inventory_id, fixture.inventory_id);
        assert!(matches!(
            fixture.engine.related_app_target(&fixture.inventory_id),
            Err(EmeraldError::IdentityChanged { .. })
        ));
        assert!(fixture
            .engine
            .related_app_target(&fresh[0].inventory_id)
            .is_ok());
        assert!(matches!(
            fixture.engine.related_app_target("owner-unknown"),
            Err(EmeraldError::IdentityChanged { .. })
        ));
    }

    #[test]
    fn historical_related_partial_inventory_keeps_uncertainty_and_requires_original_absence() {
        let fixture = Fixture::historical();
        let report = fixture
            .engine
            .publicize_application_inventory(crate::uninstaller::InventoryReport {
                apps: vec![],
                roots: vec![
                    (
                        crate::uninstaller::InventoryRoot::Applications,
                        crate::uninstaller::InventoryRootState::Enumerated,
                    ),
                    (
                        crate::uninstaller::InventoryRoot::UserApplications,
                        crate::uninstaller::InventoryRootState::PermissionRequired,
                    ),
                ],
            })
            .unwrap();
        assert_eq!(
            report.owners[0].presence,
            crate::ffi::types::FfiApplicationOwnerPresence::Unavailable
        );
        let scan = fixture.historical_scan();
        assert_eq!(scan.origin, FfiApplicationRelatedOrigin::Historical);
        assert_eq!(
            scan.files.iter().filter(|file| file.trash_eligible).count(),
            1
        );
        let (app, _) = fixture
            .engine
            .related_app_target(&fixture.inventory_id)
            .unwrap();
        std::fs::create_dir(&app.path).unwrap();
        assert!(matches!(
            fixture.engine.related_app_target(&fixture.inventory_id),
            Err(EmeraldError::IdentityChanged { .. })
        ));
    }

    #[test]
    fn historical_related_rejects_non_cache_cancel_and_replaced_bundle() {
        let fixture = Fixture::historical();
        let scan = fixture.historical_scan();
        let preference = scan
            .files
            .iter()
            .find(|file| file.location_label == "Preferences")
            .unwrap();
        assert!(!preference.trash_eligible);
        assert!(fixture
            .engine
            .prepare_related_trash_inner(
                fixture.authority(),
                scan.source_authority_id,
                fixture.inventory_id.clone(),
                "grant".into(),
                vec![preference.candidate_id.clone()]
            )
            .is_err());
        for ids in [
            vec![],
            vec![fixture.shared_id.clone()],
            vec!["outside-root".into()],
        ] {
            let fixture = Fixture::historical();
            assert!(fixture.prepare(ids).is_err());
        }
        let fixture = Fixture::historical();
        let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
        fixture
            .engine
            .cancel_application_related_trash_selection(selection.confirmation_id.clone());
        assert!(fixture.execute(&selection).is_err());
        assert!(fixture
            .root
            .join("Library/Caches/com.example.editor")
            .is_file());
        let fixture = Fixture::historical();
        let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
        std::fs::create_dir(fixture._temp.path().join("Example.app")).unwrap();
        assert!(fixture.execute(&selection).is_err());
        assert!(fixture
            .root
            .join("Library/Caches/com.example.editor")
            .is_file());
    }

    #[test]
    fn historical_related_rejects_changed_files_root_grant_and_inventory() {
        for change in 0..5 {
            let fixture = Fixture::historical();
            let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
            let cache = fixture.root.join("Library/Caches/com.example.editor");
            let authority = fixture.authority();
            match change {
                0 => {
                    std::fs::rename(&cache, cache.with_extension("old")).unwrap();
                    std::fs::write(&cache, b"replacement").unwrap();
                }
                1 => {
                    std::fs::rename(&cache, cache.with_extension("old")).unwrap();
                    std::os::unix::fs::symlink(cache.with_extension("old"), &cache).unwrap();
                }
                2 => {
                    fixture.engine.revoke_selected_root(authority.clone());
                }
                3 => {
                    fixture.engine.publicize_installed_apps(vec![]).unwrap();
                }
                _ => {
                    std::fs::rename(&fixture.root, fixture.root.with_extension("old")).unwrap();
                    std::fs::create_dir(&fixture.root).unwrap();
                }
            }
            let result = fixture.engine.execute_related_trash_inner(
                authority,
                selection.confirmation_id,
                fixture.inventory_id.clone(),
                "grant".into(),
                &CancellationToken::new(),
                Some(&fixture.trash),
                &|_| FfiApplicationRunningState::NotRunning,
                |_, _, _| {},
            );
            assert!(result.is_err(), "change {change}");
            assert_eq!(std::fs::read_dir(&fixture.trash).unwrap().count(), 0);
        }
    }

    #[test]
    fn historical_related_running_observer_receives_no_historical_path_and_blocks_unknown() {
        struct Observer;
        impl FfiApplicationRunningStateCallback for Observer {
            fn running_state(
                &self,
                path: Option<String>,
                bundle: String,
            ) -> FfiApplicationRunningState {
                assert!(path.is_none());
                assert_eq!(bundle, "com.example.editor");
                FfiApplicationRunningState::Unknown
            }
        }
        let fixture = Fixture::historical();
        let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
        let result = fixture
            .engine
            .execute_related_trash_inner(
                fixture.authority(),
                selection.confirmation_id,
                fixture.inventory_id.clone(),
                "grant".into(),
                &CancellationToken::new(),
                Some(&fixture.trash),
                &|id| fixture.engine.related_app_running_state(id, &Observer),
                |_, _, _| {},
            )
            .unwrap();
        assert_eq!(
            result.terminal,
            FfiApplicationRelatedTrashTerminal::RunningAppUnavailable
        );
        assert_eq!(result.confirmed_moved_count, 0);
        assert!(fixture
            .root
            .join("Library/Caches/com.example.editor")
            .is_file());
    }

    #[test]
    fn related_trash_selection_is_exact_one_shot_and_receipt_backed() {
        let fixture = Fixture::new(false);
        let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
        assert_eq!(selection.items.len(), 1);
        assert_eq!(selection.logical_size, 3);
        let result = fixture.execute(&selection).unwrap();
        assert_eq!(
            result.terminal,
            FfiApplicationRelatedTrashTerminal::Completed
        );
        assert_eq!(result.confirmed_moved_count, 1);
        assert_eq!(result.confirmed_moved_logical_bytes, 3);
        assert_eq!(
            result.items[0].terminal,
            FfiApplicationRelatedTrashItemTerminal::MovedToTrash
        );
        assert!(!fixture
            .root
            .join("Library/Caches/com.example.editor")
            .exists());
        assert!(fixture.trash.join("com.example.editor").exists());
        assert!(fixture.execute(&selection).is_err());
    }

    #[test]
    fn related_trash_rejects_empty_shared_unknown_and_cancel_without_mutation() {
        let empty = Fixture::new(false);
        assert!(empty.prepare(vec![]).is_err());
        let shared = Fixture::new(false);
        assert!(shared.prepare(vec![shared.shared_id.clone()]).is_err());
        let outside = Fixture::new(false);
        let outside_file = outside._temp.path().join("outside-selected-root");
        std::fs::write(&outside_file, b"outside").unwrap();
        let outside_authority = outside.authority();
        assert!(outside
            .engine
            .selected_roots
            .lock()
            .unwrap()
            .register_node(&outside_authority, &outside_file)
            .is_err());
        assert!(outside
            .prepare(vec!["outside-selected-root".into()])
            .is_err());
        assert!(outside_file.exists());
        let fixture = Fixture::new(false);
        let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
        fixture
            .engine
            .cancel_application_related_trash_selection(selection.confirmation_id.clone());
        assert!(fixture.execute(&selection).is_err());
        assert!(fixture
            .root
            .join("Library/Caches/com.example.editor")
            .exists());
    }

    #[test]
    fn related_trash_rejects_replaced_symlink_root_grant_and_inventory() {
        let replaced = Fixture::new(false);
        let selection = replaced.prepare(replaced.candidate_ids.clone()).unwrap();
        let file = replaced.root.join("Library/Caches/com.example.editor");
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&file, b"one").unwrap();
        assert!(replaced.execute(&selection).is_err());

        let symlink = Fixture::new(false);
        let selection = symlink.prepare(symlink.candidate_ids.clone()).unwrap();
        let file = symlink.root.join("Library/Caches/com.example.editor");
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(symlink.trash.join("outside"), &file).unwrap();
        assert!(symlink.execute(&selection).is_err());

        let wrong = Fixture::new(false);
        let selection = wrong.prepare(wrong.candidate_ids.clone()).unwrap();
        let other_root = wrong._temp.path().join("other");
        std::fs::create_dir(&other_root).unwrap();
        let other_authority = wrong
            .engine
            .register_selected_root(other_root.canonicalize().unwrap().display().to_string())
            .unwrap()
            .authority_id;
        assert!(wrong
            .engine
            .execute_related_trash_inner(
                other_authority,
                selection.confirmation_id.clone(),
                wrong.inventory_id.clone(),
                "grant".into(),
                &CancellationToken::new(),
                Some(&wrong.trash),
                &|_| FfiApplicationRunningState::NotRunning,
                |_, _, _| {},
            )
            .is_err());

        let grant = Fixture::new(false);
        let selection = grant.prepare(grant.candidate_ids.clone()).unwrap();
        assert!(grant
            .engine
            .execute_related_trash_inner(
                grant.authority(),
                selection.confirmation_id.clone(),
                grant.inventory_id.clone(),
                "other-grant".into(),
                &CancellationToken::new(),
                Some(&grant.trash),
                &|_| FfiApplicationRunningState::NotRunning,
                |_, _, _| {},
            )
            .is_err());

        let app = Fixture::new(false);
        let selection = app.prepare(app.candidate_ids.clone()).unwrap();
        app.engine
            .installed_app_inventory
            .lock()
            .unwrap()
            .remove(&app.inventory_id);
        assert!(app.execute(&selection).is_err());
    }

    #[test]
    fn related_trash_preserves_first_receipt_when_later_identity_changes() {
        let fixture = Fixture::new(true);
        let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
        let second = selection.items[1].safe_name.clone();
        let authority = fixture.authority();
        let result = fixture
            .engine
            .execute_related_trash_inner(
                authority,
                selection.confirmation_id,
                fixture.inventory_id.clone(),
                "grant".into(),
                &CancellationToken::new(),
                Some(&fixture.trash),
                &|_| FfiApplicationRunningState::NotRunning,
                |index, _, path| {
                    if index == 1 {
                        assert_eq!(path.file_name().unwrap().to_string_lossy(), second);
                        std::fs::remove_file(path).unwrap();
                        std::fs::write(path, b"new").unwrap();
                    }
                },
            )
            .unwrap();
        assert_eq!(result.terminal, FfiApplicationRelatedTrashTerminal::Partial);
        assert_eq!(result.confirmed_moved_count, 1);
        assert_eq!(result.items.iter().filter(|item| item.terminal == FfiApplicationRelatedTrashItemTerminal::MovedToTrash).count(), 1);
        assert_eq!(
            result
                .items
                .iter()
                .filter(|item| item.terminal == FfiApplicationRelatedTrashItemTerminal::Rejected)
                .count(),
            1
        );
    }

    #[test]
    fn related_trash_blocks_running_app_revoked_authority_and_new_scan() {
        let running = Fixture::new(false);
        let selection = running.prepare(running.candidate_ids.clone()).unwrap();
        let authority = running.authority();
        let result = running
            .engine
            .execute_related_trash_inner(
                authority,
                selection.confirmation_id,
                running.inventory_id.clone(),
                "grant".into(),
                &CancellationToken::new(),
                Some(&running.trash),
                &|_| FfiApplicationRunningState::Running,
                |_, _, _| {},
            )
            .unwrap();
        assert_eq!(
            result.terminal,
            FfiApplicationRelatedTrashTerminal::RunningApp
        );
        assert_eq!(result.confirmed_moved_count, 0);
        assert!(running
            .root
            .join("Library/Caches/com.example.editor")
            .exists());

        let revoked = Fixture::new(false);
        let selection = revoked.prepare(revoked.candidate_ids.clone()).unwrap();
        let authority = revoked.authority();
        assert!(revoked.engine.revoke_selected_root(authority.clone()));
        assert!(revoked
            .engine
            .execute_related_trash_inner(
                authority,
                selection.confirmation_id,
                revoked.inventory_id.clone(),
                "grant".into(),
                &CancellationToken::new(),
                Some(&revoked.trash),
                &|_| FfiApplicationRunningState::NotRunning,
                |_, _, _| {},
            )
            .is_err());

        let rescanned = Fixture::new(false);
        let selection = rescanned.prepare(rescanned.candidate_ids.clone()).unwrap();
        let authority = rescanned.authority();
        rescanned
            .engine
            .scan_application_related_selected_root(
                rescanned.inventory_id.clone(),
                authority.clone(),
                &CancellationToken::new(),
            )
            .unwrap();
        assert!(rescanned
            .engine
            .execute_related_trash_inner(
                authority,
                selection.confirmation_id,
                rescanned.inventory_id.clone(),
                "grant".into(),
                &CancellationToken::new(),
                Some(&rescanned.trash),
                &|_| FfiApplicationRunningState::NotRunning,
                |_, _, _| {},
            )
            .is_err());
    }

    #[test]
    fn related_running_observer_uses_validated_inventory_and_unknown_fails_closed() {
        struct Observer {
            expected_path: PathBuf,
            calls: std::sync::atomic::AtomicUsize,
        }
        impl FfiApplicationRunningStateCallback for Observer {
            fn running_state(
                &self,
                path: Option<String>,
                bundle: String,
            ) -> FfiApplicationRunningState {
                assert_eq!(PathBuf::from(path.unwrap()), self.expected_path);
                assert_eq!(bundle, "com.example.editor");
                self.calls.fetch_add(1, Ordering::SeqCst);
                FfiApplicationRunningState::Unknown
            }
        }
        let fixture = Fixture::new(false);
        let (_, app_path, _) = fixture
            .engine
            .installed_app_inventory_target(&fixture.inventory_id)
            .unwrap();
        let observer = Observer {
            expected_path: app_path,
            calls: Default::default(),
        };
        assert_eq!(
            fixture
                .engine
                .related_app_running_state("stale-id", &observer),
            FfiApplicationRunningState::Unknown
        );
        assert_eq!(observer.calls.load(Ordering::SeqCst), 0);
        let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
        let authority = fixture.authority();
        let result = fixture
            .engine
            .execute_related_trash_inner(
                authority.clone(),
                selection.confirmation_id.clone(),
                fixture.inventory_id.clone(),
                "grant".into(),
                &CancellationToken::new(),
                Some(&fixture.trash),
                &|id| fixture.engine.related_app_running_state(id, &observer),
                |_, _, _| {},
            )
            .unwrap();
        assert_eq!(observer.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            result.terminal,
            FfiApplicationRelatedTrashTerminal::RunningAppUnavailable
        );
        assert_eq!(result.confirmed_moved_count, 0);
        assert_eq!(
            result.items[0].terminal,
            FfiApplicationRelatedTrashItemTerminal::Skipped
        );
        assert!(fixture
            .root
            .join("Library/Caches/com.example.editor")
            .exists());
        assert!(
            fixture.execute(&selection).is_err(),
            "Unknown consumes the one-shot selection too"
        );
    }

    #[test]
    fn related_running_state_is_rechecked_at_each_target() {
        let fixture = Fixture::new(true);
        let selection = fixture.prepare(fixture.candidate_ids.clone()).unwrap();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let result = fixture
            .engine
            .execute_related_trash_inner(
                fixture.authority(),
                selection.confirmation_id,
                fixture.inventory_id.clone(),
                "grant".into(),
                &CancellationToken::new(),
                Some(&fixture.trash),
                &|_| {
                    if calls.fetch_add(1, Ordering::SeqCst) < 2 {
                        FfiApplicationRunningState::NotRunning
                    } else {
                        FfiApplicationRunningState::Running
                    }
                },
                |_, _, _| {},
            )
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(result.terminal, FfiApplicationRelatedTrashTerminal::Partial);
        assert_eq!(result.confirmed_moved_count, 1);
        assert_eq!(result.items.iter().filter(|item| item.terminal == FfiApplicationRelatedTrashItemTerminal::MovedToTrash).count(), 1);
        assert_eq!(
            result
                .items
                .iter()
                .filter(|item| item.terminal == FfiApplicationRelatedTrashItemTerminal::Rejected)
                .count(),
            1
        );
    }
}

#[uniffi::export]
impl EmeraldEngine {
    pub fn prepare_application_related_trash_selection(
        &self,
        authority_id: String,
        scan_id: String,
        inventory_id: String,
        grant_id: String,
        candidate_ids: Vec<String>,
    ) -> Result<FfiApplicationRelatedTrashSelection, EmeraldError> {
        crate::ffi::safe_call(AssertUnwindSafe(|| {
            self.prepare_related_trash_inner(
                authority_id,
                scan_id,
                inventory_id,
                grant_id,
                candidate_ids,
            )
        }))
    }

    pub fn cancel_application_related_trash_selection(&self, confirmation_id: String) {
        self.selected_related_confirmations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&confirmation_id);
    }

    pub fn execute_application_related_trash_selection(
        &self,
        authority_id: String,
        confirmation_id: String,
        inventory_id: String,
        grant_id: String,
        cancel_token: &CancellationToken,
        running_state_observer: Box<dyn FfiApplicationRunningStateCallback>,
    ) -> Result<FfiApplicationRelatedTrashResult, EmeraldError> {
        crate::ffi::safe_call(AssertUnwindSafe(|| {
            self.execute_related_trash_inner(
                authority_id,
                confirmation_id,
                inventory_id,
                grant_id,
                cancel_token,
                None,
                &|id| self.related_app_running_state(id, running_state_observer.as_ref()),
                |_, _, _| {},
            )
        }))
    }
}
