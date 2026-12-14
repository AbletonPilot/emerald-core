//! Quarantine module
//!
//! Handles threat remediation by isolating detected threats in a
//! secure quarantine directory (~/.emerald/quarantine/) or deleting them.
//! Quarantined files are stored with metadata for later review.

use std::ffi::{CStr, CString, OsStr};
use std::fs;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::cleaner::{
    copy_tree_no_follow_at, deletion_policy, Cleaner, CleanupFeature, DeletionMode, FileIdentity,
    MutationAuthority, MutationCandidate, MutationCandidateSnapshot, MutationExecutionTerminal,
    MutationOperation, MutationPlan, MutationScope, TransformTreeIdentity,
};
use crate::models::protection::ThreatInfo;
use anyhow::{Context, Result};
use chrono::Utc;
use sha2::{Digest, Sha256};

pub const IGNORE_TTL_SECS: u64 = 30 * 24 * 60 * 60;
const MAX_IGNORE_ENTRIES: usize = 1_024;
const MAX_QUARANTINE_METADATA_BYTES: u64 = 64 * 1024;

/// Quarantine actions that can be taken on a threat
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuarantineAction {
    /// Move to secure quarantine directory (~/.emerald/quarantine/)
    Quarantine,
    /// Move the threat to macOS Trash
    MoveToTrash,
    /// Permanently delete the threat
    Delete,
}

/// Result of a quarantine operation
#[derive(Debug, Clone, PartialEq)]
pub struct QuarantineResult {
    pub threat_name: String,
    pub original_path: String,
    pub action_taken: QuarantineAction,
    pub quarantine_path: Option<String>,
    pub success: bool,
    pub error_message: Option<String>,
}

#[derive(Debug, thiserror::Error)]
#[error("original threat removal did not complete: {source}")]
struct RetainedQuarantineError {
    path: PathBuf,
    #[source]
    source: crate::cleaner::CleanError,
}

#[cfg(test)]
struct SourceTreeIdentityConfirmationTestHook {
    before_entry_open: std::sync::Arc<dyn Fn(&Path) + Send + Sync>,
    before_root_confirmation: std::sync::Arc<dyn Fn() + Send + Sync>,
}

#[cfg(test)]
thread_local! {
    static SOURCE_TREE_IDENTITY_CONFIRMATION_TEST_HOOK:
        std::cell::RefCell<Option<SourceTreeIdentityConfirmationTestHook>> = const {
            std::cell::RefCell::new(None)
        };
}

#[cfg(test)]
pub(crate) fn install_source_tree_identity_confirmation_test_hook(
    before_entry_open: std::sync::Arc<dyn Fn(&Path) + Send + Sync>,
    before_root_confirmation: std::sync::Arc<dyn Fn() + Send + Sync>,
) {
    SOURCE_TREE_IDENTITY_CONFIRMATION_TEST_HOOK.with(|slot| {
        let previous = slot
            .borrow_mut()
            .replace(SourceTreeIdentityConfirmationTestHook {
                before_entry_open,
                before_root_confirmation,
            });
        assert!(
            previous.is_none(),
            "source-tree test hook already installed"
        );
    });
}

#[cfg(test)]
fn take_source_tree_identity_confirmation_test_hook(
) -> Option<SourceTreeIdentityConfirmationTestHook> {
    SOURCE_TREE_IDENTITY_CONFIRMATION_TEST_HOOK.with(|slot| slot.borrow_mut().take())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThreatRemediationTerminal {
    Completed,
    OrdinaryFailure,
    CriticalFailure,
    Cancelled { target_started: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThreatRemediationFailureReason {
    InsufficientSpace,
}

#[derive(Debug)]
pub(crate) struct ThreatRemediationExecution {
    pub(crate) result: QuarantineResult,
    pub(crate) terminal: ThreatRemediationTerminal,
    pub(crate) completed_targets: u64,
    pub(crate) retained_recovery_path: Option<PathBuf>,
    pub(crate) logical_bytes_removed: u64,
    pub(crate) failure_reason: Option<ThreatRemediationFailureReason>,
}

/// One-shot authority for permanently deleting exactly the threat object that
/// was captured before confirmation. The opaque mutation plan is consumed by
/// execution, so it cannot be replayed or redirected to another path.
#[derive(Debug)]
pub struct PermanentThreatDeletion {
    capability: ThreatRemediationCapability,
}

impl PermanentThreatDeletion {
    pub fn execute(self) -> QuarantineResult {
        self.capability.execute()
    }

    #[cfg(test)]
    pub(crate) fn execute_with_cancel<C>(self, is_cancelled: C) -> QuarantineResult
    where
        C: FnMut() -> bool,
    {
        self.capability.execute_with_cancel(is_cancelled)
    }
}

#[derive(Debug)]
pub struct ThreatRemediationPreview {
    threat_name: String,
    original_path: String,
    matched_rule: String,
    source_path: PathBuf,
    plan: MutationPlan,
    tree: TransformTreeIdentity,
    #[cfg(test)]
    test_control: Option<ThreatRemediationTestControl>,
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct ThreatRemediationTestControl {
    after_copy: std::sync::Arc<dyn Fn() + Send + Sync>,
    is_cancelled: std::sync::Arc<dyn Fn() -> bool + Send + Sync>,
}

#[cfg(test)]
impl std::fmt::Debug for ThreatRemediationTestControl {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ThreatRemediationTestControl(cross-volume)")
    }
}

#[cfg(test)]
impl ThreatRemediationTestControl {
    pub(crate) fn cross_volume(
        after_copy: std::sync::Arc<dyn Fn() + Send + Sync>,
        is_cancelled: std::sync::Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        Self {
            after_copy,
            is_cancelled,
        }
    }
}

impl ThreatRemediationPreview {
    pub(crate) fn original_path(&self) -> &str {
        &self.original_path
    }

    #[cfg(test)]
    pub(crate) fn set_test_control(&mut self, control: ThreatRemediationTestControl) {
        self.test_control = Some(control);
    }

    #[cfg(test)]
    pub(crate) fn replace_plan_for_test(&mut self, plan: MutationPlan) {
        self.plan = plan;
    }

    pub fn confirm(self, action: QuarantineAction) -> Result<ThreatRemediationCapability> {
        if action == QuarantineAction::MoveToTrash {
            return Err(crate::cleaner::CleanError::OperationNotAllowed {
                operation: "move malware to Trash".into(),
            }
            .into());
        }
        Ok(ThreatRemediationCapability {
            threat_name: self.threat_name,
            original_path: self.original_path,
            matched_rule: self.matched_rule,
            source_path: self.source_path,
            action,
            plan: self.plan,
            tree: self.tree,
            #[cfg(test)]
            test_control: self.test_control,
        })
    }
}

#[derive(Debug)]
pub struct ThreatRemediationCapability {
    threat_name: String,
    original_path: String,
    matched_rule: String,
    source_path: PathBuf,
    action: QuarantineAction,
    plan: MutationPlan,
    tree: TransformTreeIdentity,
    #[cfg(test)]
    test_control: Option<ThreatRemediationTestControl>,
}

impl ThreatRemediationCapability {
    pub fn execute(self) -> QuarantineResult {
        self.execute_controlled(|| false).result
    }

    #[cfg(test)]
    pub(crate) fn execute_with_cancel<C>(self, mut is_cancelled: C) -> QuarantineResult
    where
        C: FnMut() -> bool,
    {
        self.execute_controlled(&mut is_cancelled).result
    }

    pub(crate) fn execute_controlled<C>(self, mut is_cancelled: C) -> ThreatRemediationExecution
    where
        C: FnMut() -> bool,
    {
        match self.action {
            QuarantineAction::Delete => self.execute_delete_controlled(&mut is_cancelled),
            QuarantineAction::Quarantine => match quarantine_home() {
                Some(home) => self.execute_controlled_in_home(&home, &mut is_cancelled),
                None => ThreatRemediationExecution {
                    result: self.failure("Cannot determine home directory for quarantine"),
                    terminal: ThreatRemediationTerminal::OrdinaryFailure,
                    completed_targets: 0,
                    retained_recovery_path: None,
                    logical_bytes_removed: 0,
                    failure_reason: None,
                },
            },
            QuarantineAction::MoveToTrash => ThreatRemediationExecution {
                result: self.failure("moving malware to Trash is not supported"),
                terminal: ThreatRemediationTerminal::CriticalFailure,
                completed_targets: 0,
                retained_recovery_path: None,
                logical_bytes_removed: 0,
                failure_reason: None,
            },
        }
    }

    pub(crate) fn execute_controlled_in_home<C>(
        self,
        home: &Path,
        mut is_cancelled: C,
    ) -> ThreatRemediationExecution
    where
        C: FnMut() -> bool,
    {
        match self.action {
            QuarantineAction::Delete => self.execute_delete_controlled(&mut is_cancelled),
            QuarantineAction::Quarantine => {
                self.execute_in_home_controlled(home, &mut is_cancelled)
            }
            QuarantineAction::MoveToTrash => ThreatRemediationExecution {
                result: self.failure("moving malware to Trash is not supported"),
                terminal: ThreatRemediationTerminal::CriticalFailure,
                completed_targets: 0,
                retained_recovery_path: None,
                logical_bytes_removed: 0,
                failure_reason: None,
            },
        }
    }

    fn execute_delete_controlled<C>(self, is_cancelled: &mut C) -> ThreatRemediationExecution
    where
        C: FnMut() -> bool,
    {
        let Self {
            threat_name,
            original_path,
            plan,
            ..
        } = self;
        if is_cancelled() {
            return ThreatRemediationExecution {
                result: QuarantineResult {
                    threat_name,
                    original_path,
                    action_taken: QuarantineAction::Delete,
                    quarantine_path: None,
                    success: false,
                    error_message: Some("cleanup cancelled before threat deletion".into()),
                },
                terminal: ThreatRemediationTerminal::Cancelled {
                    target_started: false,
                },
                completed_targets: 0,
                retained_recovery_path: None,
                logical_bytes_removed: 0,
                failure_reason: None,
            };
        }
        let outcome =
            MutationAuthority::new().execute_with_outcome(plan, |_, _, _| {}, is_cancelled);
        let completed_targets = outcome.result.files_deleted;
        let (success, error_message, terminal) = match outcome.terminal {
            MutationExecutionTerminal::Completed if outcome.result.errors.is_empty() => {
                (true, None, ThreatRemediationTerminal::Completed)
            }
            MutationExecutionTerminal::Completed | MutationExecutionTerminal::OrdinaryFailure => (
                false,
                Some(outcome.result.errors.join("; ")),
                ThreatRemediationTerminal::OrdinaryFailure,
            ),
            MutationExecutionTerminal::Cancelled { target_started } => (
                false,
                Some("cleanup cancelled during threat deletion".into()),
                ThreatRemediationTerminal::Cancelled { target_started },
            ),
            MutationExecutionTerminal::Critical(error) => (
                false,
                Some(error.to_string()),
                ThreatRemediationTerminal::CriticalFailure,
            ),
        };
        ThreatRemediationExecution {
            result: QuarantineResult {
                threat_name,
                original_path,
                action_taken: QuarantineAction::Delete,
                quarantine_path: None,
                success,
                error_message,
            },
            terminal,
            completed_targets,
            retained_recovery_path: None,
            logical_bytes_removed: outcome.result.logical_bytes_removed,
            failure_reason: None,
        }
    }

    fn failure(self, message: impl Into<String>) -> QuarantineResult {
        QuarantineResult {
            threat_name: self.threat_name,
            original_path: self.original_path,
            action_taken: self.action,
            quarantine_path: None,
            success: false,
            error_message: Some(message.into()),
        }
    }

    #[cfg(test)]
    fn execute_in_home(self, home: &Path) -> QuarantineResult {
        self.execute_in_home_with_cancel(home, &mut || false)
    }

    #[cfg(test)]
    fn execute_in_home_with_cancel<C>(self, home: &Path, is_cancelled: &mut C) -> QuarantineResult
    where
        C: FnMut() -> bool,
    {
        self.execute_in_home_controlled(home, is_cancelled).result
    }

    fn execute_in_home_controlled<C>(
        self,
        home: &Path,
        is_cancelled: &mut C,
    ) -> ThreatRemediationExecution
    where
        C: FnMut() -> bool,
    {
        #[cfg(test)]
        if let Some(control) = self.test_control.clone() {
            let after_copy = std::sync::Arc::clone(&control.after_copy);
            let additional_cancel = std::sync::Arc::clone(&control.is_cancelled);
            let mut combined_cancel = || is_cancelled() || additional_cancel();
            return self.execute_quarantine_controlled_with(
                home,
                |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
                move || after_copy(),
                write_metadata_bytes,
                &mut combined_cancel,
            );
        }
        self.execute_quarantine_controlled_with(
            home,
            rename_absolute_to_dir_no_replace,
            || {},
            write_metadata_bytes,
            is_cancelled,
        )
    }

    #[cfg(test)]
    fn execute_in_home_with_rename<F>(self, home: &Path, rename: F) -> QuarantineResult
    where
        F: FnOnce(libc::c_int, &CStr, &CStr) -> std::io::Result<()>,
    {
        self.execute_quarantine_with(home, rename, || {}, write_metadata_bytes, &mut || false)
    }

    #[cfg(test)]
    fn execute_in_home_with_hooks<F, A>(
        self,
        home: &Path,
        rename: F,
        after_copy: A,
    ) -> QuarantineResult
    where
        F: FnOnce(libc::c_int, &CStr, &CStr) -> std::io::Result<()>,
        A: FnOnce(),
    {
        self.execute_quarantine_with(home, rename, after_copy, write_metadata_bytes, &mut || {
            false
        })
    }

    #[cfg(test)]
    fn execute_in_home_with_metadata_writer<R, W>(
        self,
        home: &Path,
        rename: R,
        metadata_writer: W,
    ) -> QuarantineResult
    where
        R: FnOnce(libc::c_int, &CStr, &CStr) -> std::io::Result<()>,
        W: FnOnce(&mut fs::File, &[u8]) -> std::io::Result<()>,
    {
        self.execute_quarantine_with(home, rename, || {}, metadata_writer, &mut || false)
    }

    #[cfg(test)]
    fn execute_in_home_with_controls<R, A, C>(
        self,
        home: &Path,
        rename: R,
        after_copy: A,
        mut is_cancelled: C,
    ) -> QuarantineResult
    where
        R: FnOnce(libc::c_int, &CStr, &CStr) -> std::io::Result<()>,
        A: FnOnce(),
        C: FnMut() -> bool,
    {
        self.execute_quarantine_with(
            home,
            rename,
            after_copy,
            write_metadata_bytes,
            &mut is_cancelled,
        )
    }

    #[cfg(test)]
    fn execute_quarantine_with<R, A, W, C>(
        self,
        home: &Path,
        rename: R,
        after_copy: A,
        metadata_writer: W,
        is_cancelled: &mut C,
    ) -> QuarantineResult
    where
        R: FnOnce(libc::c_int, &CStr, &CStr) -> std::io::Result<()>,
        A: FnOnce(),
        W: FnOnce(&mut fs::File, &[u8]) -> std::io::Result<()>,
        C: FnMut() -> bool,
    {
        self.execute_quarantine_controlled_with(
            home,
            rename,
            after_copy,
            metadata_writer,
            is_cancelled,
        )
        .result
    }

    fn execute_quarantine_controlled_with<R, A, W, C>(
        self,
        home: &Path,
        rename: R,
        after_copy: A,
        metadata_writer: W,
        is_cancelled: &mut C,
    ) -> ThreatRemediationExecution
    where
        R: FnOnce(libc::c_int, &CStr, &CStr) -> std::io::Result<()>,
        A: FnOnce(),
        W: FnOnce(&mut fs::File, &[u8]) -> std::io::Result<()>,
        C: FnMut() -> bool,
    {
        let threat_name = self.threat_name.clone();
        let original_path = self.original_path.clone();
        let logical_bytes_removed = self.tree.logical_bytes().unwrap_or(0);
        let result = self.quarantine_into(home, rename, after_copy, metadata_writer, is_cancelled);
        match result {
            Ok(destination) => ThreatRemediationExecution {
                result: QuarantineResult {
                    threat_name,
                    original_path,
                    action_taken: QuarantineAction::Quarantine,
                    quarantine_path: Some(destination.to_string_lossy().into_owned()),
                    success: true,
                    error_message: None,
                },
                terminal: ThreatRemediationTerminal::Completed,
                completed_targets: 1,
                retained_recovery_path: None,
                logical_bytes_removed,
                failure_reason: None,
            },
            Err(error) => {
                let retained_recovery_path = error
                    .downcast_ref::<RetainedQuarantineError>()
                    .map(|failure| failure.path.clone());
                ThreatRemediationExecution {
                    terminal: classify_threat_remediation_error(&error),
                    completed_targets: 0,
                    result: QuarantineResult {
                        threat_name,
                        original_path,
                        action_taken: QuarantineAction::Quarantine,
                        quarantine_path: None,
                        success: false,
                        error_message: Some(error.to_string()),
                    },
                    retained_recovery_path,
                    logical_bytes_removed: 0,
                    failure_reason: quarantine_failure_reason(&error),
                }
            }
        }
    }

    fn quarantine_into<R, A, W, C>(
        self,
        home: &Path,
        rename: R,
        after_copy: A,
        metadata_writer: W,
        is_cancelled: &mut C,
    ) -> Result<PathBuf>
    where
        R: FnOnce(libc::c_int, &CStr, &CStr) -> std::io::Result<()>,
        A: FnOnce(),
        W: FnOnce(&mut fs::File, &[u8]) -> std::io::Result<()>,
        C: FnMut() -> bool,
    {
        crate::cleaner::mutation_lock::refuse_if_locked()?;
        if is_cancelled() {
            return Err(crate::cleaner::CleanError::Cancelled { completed: 0 }.into());
        }
        if self.action != QuarantineAction::Quarantine {
            return Err(crate::cleaner::CleanError::OperationNotAllowed {
                operation: format!("{:?} through quarantine execution", self.action),
            }
            .into());
        }
        let qdir = ValidatedQuarantineDir::open(home)?;
        let suffix = Utc::now().format("%Y%m%d_%H%M%S_%f");
        let file_name = self
            .source_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown");
        let quarantined_name = format!("{suffix}_{file_name}");
        let destination = qdir.path().join(&quarantined_name);
        let stage_name = format!(".emerald-quarantine-stage-{suffix}");
        let authority = MutationAuthority::new();
        let scope = MutationScope::confined_to_any([
            self.source_path
                .parent()
                .ok_or_else(|| crate::cleaner::CleanError::InvalidPlan {
                    reason: "threat path has no parent".into(),
                })?
                .to_path_buf(),
            qdir.path().to_path_buf(),
        ])?;
        let move_plan = authority.prepare_move_for_original(
            &self.source_path,
            &destination,
            &self.plan,
            scope,
        )?;
        authority.preflight_move(&move_plan)?;
        let metadata = qdir.write_metadata_with(
            &quarantined_name,
            &self.original_path,
            &self.threat_name,
            &self.matched_rule,
            metadata_writer,
        )?;
        qdir.revalidate()?;
        if is_cancelled() {
            return Err(crate::cleaner::CleanError::Cancelled { completed: 0 }.into());
        }
        match authority.execute_move_with_rename(move_plan, |source, _| {
            qdir.rename_from_path_with(source, OsStr::new(&quarantined_name), rename)
        }) {
            Ok(()) => {
                metadata.commit();
                return Ok(destination);
            }
            Err(crate::cleaner::CleanError::MoveFailed { source, .. })
                if source.raw_os_error() == Some(libc::EXDEV) => {}
            Err(error) => return Err(error.into()),
        }

        qdir.revalidate()?;
        let installed = copy_tree_no_follow_at(
            &self.source_path,
            qdir.as_raw_fd(),
            OsStr::new(&stage_name),
            OsStr::new(&quarantined_name),
            &self.tree,
            is_cancelled,
        )?;
        after_copy();
        if is_cancelled() {
            return Err(crate::cleaner::CleanError::Cancelled { completed: 0 }.into());
        }
        qdir.revalidate()?;
        require_matching_source_tree(
            &self.tree,
            &self.source_path,
            "source tree changed after quarantine copy",
        )?;
        authority.preflight(&self.plan)?;
        require_matching_source_tree(
            &self.tree,
            &self.source_path,
            "source tree changed before original removal",
        )?;
        qdir.revalidate()?;
        require_matching_source_tree(
            &self.tree,
            &self.source_path,
            "source tree changed after quarantine metadata",
        )?;
        if self.plan.len() != 1 || self.plan.operation() != MutationOperation::PermanentDelete {
            return Err(crate::cleaner::CleanError::InvalidPlan {
                reason: "scan-bound original removal plan is not exactly one permanent target"
                    .into(),
            }
            .into());
        }
        let expected_items = 1;
        // Directory permanent-delete accounting is recursive: the authority
        // reports bytes removed from descendant regular files, not the
        // directory entry's metadata length captured by the scanner.
        let expected_bytes = self
            .tree
            .logical_bytes()
            .ok_or(crate::cleaner::CleanError::RecoveryRequired)?;
        if is_cancelled() {
            return Err(crate::cleaner::CleanError::Cancelled { completed: 0 }.into());
        }
        let removal_outcome =
            authority.execute_with_outcome(self.plan, |_, _, _| {}, &mut *is_cancelled);
        let removal = removal_outcome.result;
        let removal_error = match removal_outcome.terminal {
            MutationExecutionTerminal::Completed => None,
            MutationExecutionTerminal::OrdinaryFailure => Some(crate::cleaner::CleanError::io(
                std::io::Error::other(removal.errors.join("; ")),
                "remove original threat after quarantine copy",
            )),
            MutationExecutionTerminal::Cancelled { .. } => {
                Some(crate::cleaner::CleanError::Cancelled {
                    completed: removal.files_deleted,
                })
            }
            MutationExecutionTerminal::Critical(error) => Some(error),
        };
        if let Some(source) = removal_error {
            let retained_source = match self.tree.matches_at(&self.source_path) {
                Ok(true) => {
                    // No destructive work changed the complete original, so
                    // both owned quarantine artifacts may still roll back.
                    return Err(source.into());
                }
                Err(crate::cleaner::CleanError::Io {
                    source: ref match_error,
                    ..
                }) if match_error.kind() == std::io::ErrorKind::NotFound
                    && matches!(
                        self.tree.root_object_matches_at(&self.source_path),
                        Ok(false)
                    ) =>
                {
                    crate::cleaner::CleanError::IdentityMismatch {
                        path: self.source_path.display().to_string(),
                        reason: "source tree changed during original removal".into(),
                    }
                }
                _ => source,
            };
            // Destructive work changed the original. The verified installed
            // copy and metadata are now the last complete copy and must
            // survive cancellation or an operational error.
            installed.commit();
            metadata.commit();
            return Err(RetainedQuarantineError {
                path: destination,
                source: retained_source,
            }
            .into());
        }
        if removal.planned_files != expected_items
            || removal.files_deleted != expected_items
            || removal.is_dry_run
            || removal.bytes_freed != expected_bytes
            || removal.logical_bytes_removed != expected_bytes
            || removal.mode != DeletionMode::PermanentDelete
            || !removal.errors.is_empty()
        {
            return Err(crate::cleaner::CleanError::InvalidPlan {
                reason: "scan-bound original removal did not complete exactly".into(),
            }
            .into());
        }
        installed.commit();
        metadata.commit();
        Ok(destination)
    }
}

fn require_matching_source_tree(
    expected: &TransformTreeIdentity,
    source_path: &Path,
    mismatch_reason: &str,
) -> Result<()> {
    #[cfg(test)]
    let test_hook = take_source_tree_identity_confirmation_test_hook();
    #[cfg(test)]
    let match_result = match test_hook.as_ref() {
        Some(hook) => expected.matches_at_revalidating_root_with_hooks(
            source_path,
            |relative| (hook.before_entry_open)(relative),
            || (hook.before_root_confirmation)(),
        ),
        None => expected.matches_at_revalidating_root(source_path),
    };
    #[cfg(not(test))]
    let match_result = expected.matches_at_revalidating_root(source_path);

    match match_result {
        Ok(true) => Ok(()),
        Ok(false) => Err(crate::cleaner::CleanError::IdentityMismatch {
            path: source_path.display().to_string(),
            reason: mismatch_reason.into(),
        }
        .into()),
        Err(error) => Err(error.into()),
    }
}

fn classify_threat_remediation_error(error: &anyhow::Error) -> ThreatRemediationTerminal {
    if let Some(retained) = error.downcast_ref::<RetainedQuarantineError>() {
        return match retained.source {
            crate::cleaner::CleanError::Cancelled { .. } => ThreatRemediationTerminal::Cancelled {
                target_started: true,
            },
            _ if critical_clean_error(&retained.source) => {
                ThreatRemediationTerminal::CriticalFailure
            }
            _ => ThreatRemediationTerminal::OrdinaryFailure,
        };
    }
    if let Some(clean) = error.downcast_ref::<crate::cleaner::CleanError>() {
        return match clean {
            crate::cleaner::CleanError::Cancelled { .. } => ThreatRemediationTerminal::Cancelled {
                target_started: false,
            },
            _ if critical_clean_error(clean) => ThreatRemediationTerminal::CriticalFailure,
            _ => ThreatRemediationTerminal::OrdinaryFailure,
        };
    }
    ThreatRemediationTerminal::OrdinaryFailure
}

fn quarantine_failure_reason(error: &anyhow::Error) -> Option<ThreatRemediationFailureReason> {
    if error.downcast_ref::<RetainedQuarantineError>().is_some()
        || classify_threat_remediation_error(error) != ThreatRemediationTerminal::OrdinaryFailure
    {
        return None;
    }
    error
        .chain()
        .any(|cause| {
            cause
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.raw_os_error() == Some(libc::ENOSPC))
        })
        .then_some(ThreatRemediationFailureReason::InsufficientSpace)
}

fn critical_clean_error(error: &crate::cleaner::CleanError) -> bool {
    matches!(
        error,
        crate::cleaner::CleanError::CleanupMode(_)
            | crate::cleaner::CleanError::IdentityMismatch { .. }
            | crate::cleaner::CleanError::ScopeIdentityMismatch { .. }
            | crate::cleaner::CleanError::ScopeViolation { .. }
            | crate::cleaner::CleanError::InvalidScope { .. }
            | crate::cleaner::CleanError::ProtectedPath { .. }
            | crate::cleaner::CleanError::SymlinkAttack { .. }
            | crate::cleaner::CleanError::UnsupportedTarget { .. }
            | crate::cleaner::CleanError::NotApproved { .. }
            | crate::cleaner::CleanError::OperationNotAllowed { .. }
            | crate::cleaner::CleanError::InvalidPlan { .. }
            | crate::cleaner::CleanError::DestinationConflict { .. }
            | crate::cleaner::CleanError::ShredDirectory { .. }
    )
}

fn write_metadata_bytes(file: &mut fs::File, bytes: &[u8]) -> std::io::Result<()> {
    file.write_all(bytes)
}

/// Capture the exact threat identity for a later, separately confirmed
/// permanent deletion. Malware policy defaults to quarantine; this capability
/// is the only path to its explicit permanent alternative.
pub fn prepare_permanent_threat_deletion(threat: &ThreatInfo) -> Result<PermanentThreatDeletion> {
    Ok(PermanentThreatDeletion {
        capability: prepare_threat_remediation(threat)?.confirm(QuarantineAction::Delete)?,
    })
}

pub fn prepare_threat_remediation(threat: &ThreatInfo) -> Result<ThreatRemediationPreview> {
    let identity = FileIdentity::capture(&threat.path)
        .with_context(|| format!("cannot capture threat {}", threat.path.display()))?;
    prepare_threat_remediation_matching(threat, &identity)
}

pub(crate) fn prepare_threat_remediation_matching(
    threat: &ThreatInfo,
    expected_identity: &FileIdentity,
) -> Result<ThreatRemediationPreview> {
    let policy = deletion_policy(CleanupFeature::Malware);
    if policy.default_mode != DeletionMode::Quarantine
        || !policy.allowed_modes.contains(&DeletionMode::Quarantine)
    {
        return Err(crate::cleaner::CleanError::OperationNotAllowed {
            operation: "malware quarantine under current policy".into(),
        }
        .into());
    }

    let metadata = fs::symlink_metadata(&threat.path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            crate::cleaner::CleanError::IdentityMismatch {
                path: threat.path.display().to_string(),
                reason: error.to_string(),
            }
        } else {
            crate::cleaner::CleanError::io(
                error,
                format!("capture threat {}", threat.path.display()),
            )
        }
    })?;
    if metadata.file_type().is_symlink() {
        return Err(crate::cleaner::CleanError::UnsupportedTarget {
            path: threat.path.display().to_string(),
            reason: "symlink threats cannot receive remediation authority".into(),
        }
        .into());
    }
    let parent = threat
        .path
        .parent()
        .ok_or_else(|| crate::cleaner::CleanError::InvalidPlan {
            reason: "threat path has no parent".into(),
        })?;
    let tree = TransformTreeIdentity::capture_without_links(&threat.path)?;
    let candidate = MutationCandidate::new(threat.path.clone(), metadata.len());
    let authority = MutationAuthority::new();
    let preview = authority.capture_preview_matching(
        &[MutationCandidateSnapshot::capture(
            candidate,
            expected_identity.clone(),
        )?],
        &[MutationOperation::PermanentDelete],
        MutationScope::confined_to(parent)?,
    )?;
    let plan = authority.approve_preview(
        &preview,
        std::slice::from_ref(&threat.path),
        MutationOperation::PermanentDelete,
    )?;

    Ok(ThreatRemediationPreview {
        threat_name: threat.threat_name.clone(),
        original_path: threat.path.to_string_lossy().into_owned(),
        matched_rule: threat.matched_rule.clone(),
        source_path: threat.path.clone(),
        plan,
        tree,
        #[cfg(test)]
        test_control: None,
    })
}

/// Remove a detected threat using the default action (quarantine)
pub fn quarantine_threat(threat: &ThreatInfo) -> QuarantineResult {
    quarantine_threat_with_action(threat, QuarantineAction::Quarantine)
}

/// Remove a detected threat with a specific action
pub fn quarantine_threat_with_action(
    threat: &ThreatInfo,
    action: QuarantineAction,
) -> QuarantineResult {
    let threat_name = threat.threat_name.clone();
    let original_path = threat.path.to_string_lossy().into_owned();
    if action != QuarantineAction::Quarantine {
        let message = if action == QuarantineAction::MoveToTrash {
            "moving malware to Trash is not supported"
        } else {
            "permanent malware deletion requires a prepared capability"
        };
        return QuarantineResult {
            threat_name,
            original_path,
            action_taken: action,
            quarantine_path: None,
            success: false,
            error_message: Some(message.into()),
        };
    }
    match prepare_threat_remediation(threat).and_then(|preview| preview.confirm(action)) {
        Ok(capability) => capability.execute(),
        Err(error) => QuarantineResult {
            threat_name,
            original_path,
            action_taken: action,
            quarantine_path: None,
            success: false,
            error_message: Some(error.to_string()),
        },
    }
}

/// The folder that holds `.emerald/quarantine` and its ignore list: the home folder, or the
/// data folder a test process sets with `EMERALD_DATA_DIR`, so a test's quarantine never
/// mixes with the user's. None (no quarantine) when that test folder cannot be made.
pub(crate) fn quarantine_home() -> Option<PathBuf> {
    quarantine_home_from(std::env::var_os("EMERALD_DATA_DIR"), crate::home_dir())
}

fn quarantine_home_from(
    data_dir: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let Some(dir) = data_dir.filter(|dir| !dir.is_empty()) else {
        return home;
    };
    let dir = PathBuf::from(dir);
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// List all quarantined threats
pub fn list_quarantined() -> Result<Vec<QuarantineEntry>> {
    let home = match quarantine_home() {
        Some(home) => home,
        None => return Ok(Vec::new()),
    };
    let qdir = ValidatedQuarantineDir::open(&home)?;
    let mut entries = Vec::new();

    for entry in fs::read_dir(qdir.path())? {
        let entry = entry?;
        let meta_path = entry.path();
        if meta_path.extension().and_then(|e| e.to_str()) == Some("json") {
            if let Ok(content) = fs::read_to_string(&meta_path) {
                if let Ok(qe) = serde_json::from_str::<QuarantineEntry>(&content) {
                    entries.push(qe);
                }
            }
        }
    }

    Ok(entries)
}

/// Metadata stored alongside quarantined file
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct QuarantineEntry {
    pub original_path: String,
    pub threat_name: String,
    pub matched_rule: String,
    pub quarantined_at: String,
    pub quarantine_file: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuarantineReviewAction {
    Restore,
    Delete,
    RestoreAndIgnore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuarantineReviewTerminal {
    Completed,
    Rejected,
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuarantineReviewReason {
    IdentityChanged,
    DestinationOccupied,
    IgnoreUnsupported,
    IgnoreStateUnavailable,
    MetadataRetained,
    OperationFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuarantineReviewResult {
    pub action: QuarantineReviewAction,
    pub terminal: QuarantineReviewTerminal,
    pub success: bool,
    pub reason: Option<QuarantineReviewReason>,
}

#[derive(Debug)]
pub struct QuarantineReviewPreview {
    home: PathBuf,
    entry: QuarantineEntry,
    source_path: PathBuf,
    metadata_path: PathBuf,
    source_plan: MutationPlan,
    metadata_plan: MutationPlan,
    source_tree: TransformTreeIdentity,
    metadata_tree: TransformTreeIdentity,
    source_digest: Option<[u8; 32]>,
}

#[derive(Debug)]
pub struct QuarantineReviewCapability {
    action: QuarantineReviewAction,
    home: PathBuf,
    entry: QuarantineEntry,
    source_path: PathBuf,
    metadata_path: PathBuf,
    source_plan: Option<MutationPlan>,
    metadata_plan: MutationPlan,
    restore_plan: Option<crate::cleaner::MutationMovePlan>,
    source_tree: TransformTreeIdentity,
    metadata_tree: TransformTreeIdentity,
    source_digest: Option<[u8; 32]>,
}

impl QuarantineReviewPreview {
    pub(crate) fn original_path(&self) -> &str {
        &self.entry.original_path
    }

    pub(crate) fn threat_family(&self) -> &str {
        &self.entry.threat_name
    }

    pub(crate) fn quarantined_at(&self) -> &str {
        &self.entry.quarantined_at
    }

    /// Consume the preview into one exact action. Restore uses the original
    /// local destination and a native no-replace move; delete is never an
    /// implicit fallback.
    pub fn confirm(self, action: QuarantineReviewAction) -> Result<QuarantineReviewCapability> {
        let restore_plan = if matches!(
            action,
            QuarantineReviewAction::Restore | QuarantineReviewAction::RestoreAndIgnore
        ) {
            let destination = PathBuf::from(&self.entry.original_path);
            let destination_parent =
                destination
                    .parent()
                    .ok_or_else(|| crate::cleaner::CleanError::InvalidPlan {
                        reason: "quarantine restore destination has no parent".into(),
                    })?;
            let qdir = self.source_path.parent().ok_or_else(|| {
                crate::cleaner::CleanError::InvalidPlan {
                    reason: "quarantine source has no parent".into(),
                }
            })?;
            let scope = MutationScope::confined_to_any([
                qdir.to_path_buf(),
                destination_parent.to_path_buf(),
            ])?;
            Some(MutationAuthority::new().prepare_move_for_original(
                &self.source_path,
                &destination,
                &self.source_plan,
                scope,
            )?)
        } else {
            None
        };
        if action == QuarantineReviewAction::RestoreAndIgnore && self.source_digest.is_none() {
            return Err(crate::cleaner::CleanError::UnsupportedTarget {
                path: "quarantined object".into(),
                reason: "ignore requires a regular-file content digest".into(),
            }
            .into());
        }
        Ok(QuarantineReviewCapability {
            action,
            home: self.home,
            entry: self.entry,
            source_path: self.source_path,
            metadata_path: self.metadata_path,
            source_plan: (action == QuarantineReviewAction::Delete).then_some(self.source_plan),
            metadata_plan: self.metadata_plan,
            restore_plan,
            source_tree: self.source_tree,
            metadata_tree: self.metadata_tree,
            source_digest: self.source_digest,
        })
    }
}

pub(crate) fn prepare_quarantine_reviews() -> Result<Vec<QuarantineReviewPreview>> {
    let home = quarantine_home().ok_or_else(|| anyhow::anyhow!("home unavailable"))?;
    let home = home.canonicalize()?;
    let qdir = ValidatedQuarantineDir::open(&home)?;
    let mut names = Vec::new();
    for entry in fs::read_dir(qdir.path())? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Some(quarantine_file) = name.strip_suffix(".json") else {
            continue;
        };
        if quarantine_file == "ignore-list" || !qdir.path().join(quarantine_file).exists() {
            continue;
        }
        names.push(quarantine_file.to_string());
    }
    names.sort();
    names
        .iter()
        .map(|name| prepare_quarantine_review_in_home(&home, name, quarantine_unix_now()))
        .collect()
}

impl QuarantineReviewCapability {
    pub fn execute(self) -> QuarantineReviewResult {
        self.execute_at(quarantine_unix_now())
    }

    fn failure(
        action: QuarantineReviewAction,
        terminal: QuarantineReviewTerminal,
        reason: QuarantineReviewReason,
    ) -> QuarantineReviewResult {
        QuarantineReviewResult {
            action,
            terminal,
            success: false,
            reason: Some(reason),
        }
    }

    pub(crate) fn execute_at(self, now_unix: u64) -> QuarantineReviewResult {
        let action = self.action;
        if !matches!(self.source_tree.matches_at(&self.source_path), Ok(true))
            || !matches!(self.metadata_tree.matches_at(&self.metadata_path), Ok(true))
        {
            return Self::failure(
                action,
                QuarantineReviewTerminal::Rejected,
                QuarantineReviewReason::IdentityChanged,
            );
        }
        let authority = MutationAuthority::new();
        if authority.preflight(&self.metadata_plan).is_err() {
            return Self::failure(
                action,
                QuarantineReviewTerminal::Rejected,
                QuarantineReviewReason::IdentityChanged,
            );
        }

        if action == QuarantineReviewAction::Delete {
            let Some(source_plan) = self.source_plan else {
                return Self::failure(
                    action,
                    QuarantineReviewTerminal::Rejected,
                    QuarantineReviewReason::OperationFailed,
                );
            };
            if authority.preflight(&source_plan).is_err()
                || execute_exact_deletion(&authority, source_plan).is_err()
            {
                return Self::failure(
                    action,
                    QuarantineReviewTerminal::Rejected,
                    QuarantineReviewReason::IdentityChanged,
                );
            }
            if execute_exact_deletion(&authority, self.metadata_plan).is_err() {
                return Self::failure(
                    action,
                    QuarantineReviewTerminal::Partial,
                    QuarantineReviewReason::MetadataRetained,
                );
            }
            return QuarantineReviewResult {
                action,
                terminal: QuarantineReviewTerminal::Completed,
                success: true,
                reason: None,
            };
        }

        let Some(restore_plan) = self.restore_plan else {
            return Self::failure(
                action,
                QuarantineReviewTerminal::Rejected,
                QuarantineReviewReason::OperationFailed,
            );
        };
        if authority.execute_move(restore_plan).is_err() {
            return Self::failure(
                action,
                QuarantineReviewTerminal::Rejected,
                QuarantineReviewReason::DestinationOccupied,
            );
        }
        let restored_path = PathBuf::from(&self.entry.original_path);
        if action == QuarantineReviewAction::RestoreAndIgnore {
            let Some(expected_digest) = self.source_digest else {
                return Self::failure(
                    action,
                    QuarantineReviewTerminal::Partial,
                    QuarantineReviewReason::IgnoreUnsupported,
                );
            };
            if digest_regular_file_no_follow(&restored_path).ok() != Some(expected_digest)
                || record_ignore_in_home(
                    &self.home,
                    &self.entry.matched_rule,
                    expected_digest,
                    now_unix,
                )
                .is_err()
            {
                return Self::failure(
                    action,
                    QuarantineReviewTerminal::Partial,
                    QuarantineReviewReason::IgnoreStateUnavailable,
                );
            }
        }
        if execute_exact_deletion(&authority, self.metadata_plan).is_err() {
            return Self::failure(
                action,
                QuarantineReviewTerminal::Partial,
                QuarantineReviewReason::MetadataRetained,
            );
        }
        QuarantineReviewResult {
            action,
            terminal: QuarantineReviewTerminal::Completed,
            success: true,
            reason: None,
        }
    }
}

fn execute_exact_deletion(authority: &MutationAuthority, plan: MutationPlan) -> Result<()> {
    let result = authority.execute(plan)?;
    if result.files_deleted != 1 || !result.errors.is_empty() {
        anyhow::bail!("object-bound deletion did not complete exactly");
    }
    Ok(())
}

fn capture_quarantine_object_plan(
    path: &Path,
    scope: MutationScope,
) -> Result<(MutationPlan, TransformTreeIdentity, Option<[u8; 32]>)> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || (!metadata.is_file() && !metadata.is_dir()) {
        return Err(crate::cleaner::CleanError::UnsupportedTarget {
            path: "quarantined object".into(),
            reason: "must be a no-follow regular file or directory".into(),
        }
        .into());
    }
    let identity = FileIdentity::capture(path)?;
    let digest = metadata
        .is_file()
        .then(|| digest_regular_file_no_follow(path))
        .transpose()?;
    let candidate = MutationCandidate::new(path.to_path_buf(), metadata.len());
    let snapshot = match digest {
        Some(digest) => {
            MutationCandidateSnapshot::capture_with_digest(candidate, identity, digest)?
        }
        None => MutationCandidateSnapshot::capture(candidate, identity)?,
    };
    let authority = MutationAuthority::new();
    let preview = authority.capture_preview_matching(
        &[snapshot],
        &[MutationOperation::PermanentDelete],
        scope,
    )?;
    let plan = authority.approve_preview(
        &preview,
        std::slice::from_ref(&path.to_path_buf()),
        MutationOperation::PermanentDelete,
    )?;
    Ok((
        plan,
        TransformTreeIdentity::capture_without_links(path)?,
        digest,
    ))
}

pub(crate) fn prepare_quarantine_review_in_home(
    home: &Path,
    quarantine_file: &str,
    _now_unix: u64,
) -> Result<QuarantineReviewPreview> {
    let relative = Path::new(quarantine_file);
    if quarantine_file.is_empty()
        || quarantine_file.starts_with('.')
        || relative.components().count() != 1
        || relative.file_name() != Some(OsStr::new(quarantine_file))
    {
        anyhow::bail!("invalid opaque quarantine item name");
    }
    let qdir = ValidatedQuarantineDir::open(home)?;
    let source_path = qdir.path().join(quarantine_file);
    let metadata_name = CString::new(format!("{quarantine_file}.json"))?;
    let metadata_fd = open_file_at(qdir.as_raw_fd(), &metadata_name)?;
    let mut metadata_file = fs::File::from(metadata_fd);
    let mut metadata_bytes = Vec::new();
    Read::by_ref(&mut metadata_file)
        .take(MAX_QUARANTINE_METADATA_BYTES + 1)
        .read_to_end(&mut metadata_bytes)?;
    if metadata_bytes.len() as u64 > MAX_QUARANTINE_METADATA_BYTES {
        anyhow::bail!("quarantine metadata exceeds bounded size");
    }
    let entry: QuarantineEntry = serde_json::from_slice(&metadata_bytes)?;
    if entry.quarantine_file != quarantine_file {
        anyhow::bail!("quarantine metadata does not bind the selected object");
    }
    let original = PathBuf::from(&entry.original_path);
    if !original.is_absolute() {
        anyhow::bail!("quarantine restore destination is not absolute");
    }
    let metadata_path = qdir.path().join(format!("{quarantine_file}.json"));
    let scope = MutationScope::confined_to(qdir.path())?;
    let (source_plan, source_tree, source_digest) =
        capture_quarantine_object_plan(&source_path, scope.clone())?;
    let (metadata_plan, metadata_tree, _) = capture_quarantine_object_plan(&metadata_path, scope)?;
    Ok(QuarantineReviewPreview {
        home: home.to_path_buf(),
        entry,
        source_path,
        metadata_path,
        source_plan,
        metadata_plan,
        source_tree,
        metadata_tree,
        source_digest,
    })
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct IgnoreEntry {
    digest_hex: String,
    matched_rule: String,
    expires_unix: u64,
}

fn ignore_entries(qdir: &ValidatedQuarantineDir) -> Vec<IgnoreEntry> {
    let Ok(fd) = open_file_at(qdir.as_raw_fd(), c"ignore-list.json") else {
        return Vec::new();
    };
    let mut file = fs::File::from(fd);
    let mut bytes = Vec::new();
    if Read::by_ref(&mut file)
        .take(MAX_QUARANTINE_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_QUARANTINE_METADATA_BYTES
    {
        return Vec::new();
    }
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn record_ignore_in_home(
    home: &Path,
    matched_rule: &str,
    digest: [u8; 32],
    now_unix: u64,
) -> Result<()> {
    let qdir = ValidatedQuarantineDir::open(home)?;
    let digest_hex = hex::encode(digest);
    let mut entries = ignore_entries(&qdir);
    entries.retain(|entry| entry.expires_unix > now_unix);
    entries.retain(|entry| !(entry.digest_hex == digest_hex && entry.matched_rule == matched_rule));
    entries.push(IgnoreEntry {
        digest_hex,
        matched_rule: matched_rule.to_string(),
        expires_unix: now_unix.saturating_add(IGNORE_TTL_SECS),
    });
    if entries.len() > MAX_IGNORE_ENTRIES {
        entries.drain(..entries.len() - MAX_IGNORE_ENTRIES);
    }
    let tmp_name = format!(
        ".ignore-list-{}-{}.tmp",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    );
    let tmp_path = qdir.path().join(&tmp_name);
    let mut tmp = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp_path)?;
    tmp.write_all(&serde_json::to_vec(&entries)?)?;
    tmp.sync_all()?;
    qdir.revalidate()?;
    Cleaner::new().replace_internal_state(&tmp_path, &qdir.path().join("ignore-list.json"))?;
    Ok(())
}

#[cfg(test)]
pub(crate) fn record_ignore_for_path_in_home_at(
    home: &Path,
    path: &Path,
    matched_rule: &str,
    now_unix: u64,
) -> Result<()> {
    let digest = digest_regular_file_no_follow(path)?;
    record_ignore_in_home(home, matched_rule, digest, now_unix)
}

#[cfg(test)]
pub(crate) fn is_ignored_in_home_at(
    home: &Path,
    path: &Path,
    matched_rule: &str,
    now_unix: u64,
) -> bool {
    is_ignored_in_home_at_controlled(home, path, matched_rule, now_unix, &|| false).0
}

pub(crate) fn is_ignored_in_home_at_controlled(
    home: &Path,
    path: &Path,
    matched_rule: &str,
    now_unix: u64,
    is_cancelled: &dyn Fn() -> bool,
) -> (bool, bool) {
    let digest = match digest_regular_file_no_follow_controlled(path, is_cancelled) {
        Ok(Some(digest)) => digest,
        Ok(None) => return (false, true),
        Err(_) => return (false, false),
    };
    if is_cancelled() {
        return (false, true);
    }
    let Ok(qdir) = ValidatedQuarantineDir::open(home) else {
        return (false, false);
    };
    let digest_hex = hex::encode(digest);
    let ignored = ignore_entries(&qdir).iter().any(|entry| {
        entry.expires_unix > now_unix
            && entry.matched_rule == matched_rule
            && entry.digest_hex == digest_hex
    });
    (ignored, is_cancelled())
}

fn digest_regular_file_no_follow(path: &Path) -> Result<[u8; 32]> {
    let Some(digest) = digest_regular_file_no_follow_controlled(path, &|| false)? else {
        anyhow::bail!("content digest cancelled");
    };
    Ok(digest)
}

fn digest_regular_file_no_follow_controlled(
    path: &Path,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Option<[u8; 32]>> {
    if is_cancelled() {
        return Ok(None);
    }
    let expected = FileIdentity::capture(path)?;
    if !expected.is_file() {
        anyhow::bail!("content digest requires a regular file");
    }
    let encoded = CString::new(path.as_os_str().as_bytes())?;
    let raw = unsafe {
        libc::open(
            encoded.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if raw < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut file = unsafe { fs::File::from_raw_fd(raw) };
    if FileIdentity::from_metadata(&file.metadata()?) != expected {
        anyhow::bail!("content object identity changed before digest");
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if is_cancelled() {
            return Ok(None);
        }
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    if is_cancelled() {
        return Ok(None);
    }
    if FileIdentity::from_metadata(&file.metadata()?) != expected
        || FileIdentity::capture(path)? != expected
    {
        anyhow::bail!("content object identity changed during digest");
    }
    Ok(Some(hasher.finalize().into()))
}

fn quarantine_unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DirectoryIdentity {
    device: u64,
    inode: u64,
}

impl DirectoryIdentity {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }

    fn matches(self, metadata: &fs::Metadata) -> bool {
        metadata.is_dir()
            && !metadata.file_type().is_symlink()
            && self == Self::from_metadata(metadata)
    }
}

struct ValidatedQuarantineDir {
    home_path: PathBuf,
    path: PathBuf,
    home: OwnedFd,
    emerald: OwnedFd,
    quarantine: OwnedFd,
    home_identity: DirectoryIdentity,
    emerald_identity: DirectoryIdentity,
    quarantine_identity: DirectoryIdentity,
}

impl ValidatedQuarantineDir {
    fn open(home_path: &Path) -> Result<Self> {
        let canonical_home = home_path.canonicalize().with_context(|| {
            format!("cannot canonicalize home directory {}", home_path.display())
        })?;
        if canonical_home != home_path {
            return Err(crate::cleaner::CleanError::InvalidScope {
                path: home_path.display().to_string(),
                reason: "home directory path is not canonical".into(),
            }
            .into());
        }
        let home = open_absolute_directory(home_path)?;
        let home_metadata = metadata_for_fd(home.as_raw_fd())?;
        validate_owned_directory(&home_metadata, false, "home")?;
        let emerald = open_or_create_owned_directory_at(home.as_raw_fd(), c".emerald")?;
        let quarantine = open_or_create_owned_directory_at(emerald.as_raw_fd(), c"quarantine")?;
        let result = Self {
            home_path: canonical_home.clone(),
            path: canonical_home.join(".emerald/quarantine"),
            home_identity: DirectoryIdentity::from_metadata(&home_metadata),
            emerald_identity: DirectoryIdentity::from_metadata(&metadata_for_fd(
                emerald.as_raw_fd(),
            )?),
            quarantine_identity: DirectoryIdentity::from_metadata(&metadata_for_fd(
                quarantine.as_raw_fd(),
            )?),
            home,
            emerald,
            quarantine,
        };
        result.revalidate()?;
        Ok(result)
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn as_raw_fd(&self) -> libc::c_int {
        self.quarantine.as_raw_fd()
    }

    fn revalidate(&self) -> Result<()> {
        let named_home = fs::symlink_metadata(&self.home_path).map_err(|error| {
            crate::cleaner::CleanError::ScopeIdentityMismatch {
                path: self.home_path.display().to_string(),
                reason: error.to_string(),
            }
        })?;
        if !self.home_identity.matches(&named_home)
            || !self
                .home_identity
                .matches(&metadata_for_fd(self.home.as_raw_fd())?)
        {
            return Err(crate::cleaner::CleanError::ScopeIdentityMismatch {
                path: self.home_path.display().to_string(),
                reason: "home directory identity changed".into(),
            }
            .into());
        }
        let current_emerald =
            open_directory_at(self.home.as_raw_fd(), c".emerald").map_err(|error| {
                crate::cleaner::CleanError::ScopeIdentityMismatch {
                    path: self.home_path.join(".emerald").display().to_string(),
                    reason: error.to_string(),
                }
            })?;
        let current_emerald_metadata = metadata_for_fd(current_emerald.as_raw_fd())?;
        validate_owned_directory(&current_emerald_metadata, true, ".emerald")?;
        if !self.emerald_identity.matches(&current_emerald_metadata)
            || !self
                .emerald_identity
                .matches(&metadata_for_fd(self.emerald.as_raw_fd())?)
        {
            return Err(crate::cleaner::CleanError::ScopeIdentityMismatch {
                path: self.home_path.join(".emerald").display().to_string(),
                reason: ".emerald directory identity changed".into(),
            }
            .into());
        }
        let current_quarantine = open_directory_at(current_emerald.as_raw_fd(), c"quarantine")
            .map_err(|error| crate::cleaner::CleanError::ScopeIdentityMismatch {
                path: self.path.display().to_string(),
                reason: error.to_string(),
            })?;
        let current_quarantine_metadata = metadata_for_fd(current_quarantine.as_raw_fd())?;
        validate_owned_directory(&current_quarantine_metadata, true, "quarantine")?;
        if !self
            .quarantine_identity
            .matches(&current_quarantine_metadata)
            || !self
                .quarantine_identity
                .matches(&metadata_for_fd(self.quarantine.as_raw_fd())?)
        {
            return Err(crate::cleaner::CleanError::ScopeIdentityMismatch {
                path: self.path.display().to_string(),
                reason: "quarantine directory identity changed".into(),
            }
            .into());
        }
        Ok(())
    }

    fn rename_from_path_with<R>(
        &self,
        source: &Path,
        destination_name: &OsStr,
        rename: R,
    ) -> std::io::Result<()>
    where
        R: FnOnce(libc::c_int, &CStr, &CStr) -> std::io::Result<()>,
    {
        let source = CString::new(source.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "source path contains NUL")
        })?;
        let destination = CString::new(destination_name.as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "destination name contains NUL",
            )
        })?;
        rename(self.quarantine.as_raw_fd(), &source, &destination)
    }

    fn write_metadata_with<W>(
        &self,
        quarantined_name: &str,
        original_path: &str,
        threat_name: &str,
        rule_id: &str,
        writer: W,
    ) -> Result<OwnedQuarantineMetadata>
    where
        W: FnOnce(&mut fs::File, &[u8]) -> std::io::Result<()>,
    {
        self.write_metadata_with_reader(
            quarantined_name,
            original_path,
            threat_name,
            rule_id,
            writer,
            fs::File::metadata,
        )
    }

    fn write_metadata_with_reader<W, M>(
        &self,
        quarantined_name: &str,
        original_path: &str,
        threat_name: &str,
        rule_id: &str,
        writer: W,
        metadata_reader: M,
    ) -> Result<OwnedQuarantineMetadata>
    where
        W: FnOnce(&mut fs::File, &[u8]) -> std::io::Result<()>,
        M: FnOnce(&fs::File) -> std::io::Result<fs::Metadata>,
    {
        let meta = QuarantineEntry {
            original_path: original_path.to_string(),
            threat_name: threat_name.to_string(),
            matched_rule: rule_id.to_string(),
            quarantined_at: Utc::now().to_rfc3339(),
            quarantine_file: quarantined_name.to_string(),
        };
        let json = serde_json::to_string_pretty(&meta)
            .context("Failed to serialize quarantine metadata")?;
        let name = CString::new(format!("{quarantined_name}.json"))?;
        let parent = duplicate_owned_fd(self.quarantine.as_raw_fd())?;
        let raw = unsafe {
            libc::openat(
                self.quarantine.as_raw_fd(),
                name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if raw < 0 {
            return Err(std::io::Error::last_os_error())
                .context("Failed to create quarantine metadata");
        }
        let file = unsafe { fs::File::from_raw_fd(raw) };
        // Establish cleanup ownership before the first fallible metadata read.
        // If that read fails, Drop re-derives the held descriptor's identity
        // and removes only the still-matching name.
        let mut owned = OwnedQuarantineMetadata {
            parent,
            name,
            file,
            identity: None,
            committed: false,
        };
        let metadata = metadata_reader(&owned.file)?;
        let identity = MetadataIdentity::from_metadata(&metadata);
        if !identity.matches(&metadata) {
            return Err(crate::cleaner::CleanError::IdentityMismatch {
                path: format!("quarantine metadata {quarantined_name}.json"),
                reason: "metadata descriptor is not a regular file".into(),
            }
            .into());
        }
        owned.identity = Some(identity);
        writer(&mut owned.file, json.as_bytes())
            .and_then(|_| owned.file.sync_all())
            .context("Failed to write quarantine metadata")?;
        owned.revalidate()?;
        Ok(owned)
    }
}

#[derive(Clone, Copy)]
struct MetadataIdentity {
    device: u64,
    inode: u64,
}

impl MetadataIdentity {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }

    fn matches(self, metadata: &fs::Metadata) -> bool {
        metadata.is_file()
            && !metadata.file_type().is_symlink()
            && self.device == metadata.dev()
            && self.inode == metadata.ino()
    }
}

struct OwnedQuarantineMetadata {
    parent: OwnedFd,
    name: CString,
    file: fs::File,
    identity: Option<MetadataIdentity>,
    committed: bool,
}

impl OwnedQuarantineMetadata {
    fn revalidate(&mut self) -> Result<()> {
        let identity = self
            .identity
            .ok_or_else(|| crate::cleaner::CleanError::InvalidPlan {
                reason: "quarantine metadata identity was not captured".into(),
            })?;
        if !identity.matches(&metadata_for_fd(self.file.as_raw_fd())?) {
            return Err(crate::cleaner::CleanError::IdentityMismatch {
                path: self.name.to_string_lossy().into_owned(),
                reason: "owned quarantine metadata identity changed".into(),
            }
            .into());
        }
        let named = open_file_at(self.parent.as_raw_fd(), &self.name).map_err(|error| {
            crate::cleaner::CleanError::IdentityMismatch {
                path: self.name.to_string_lossy().into_owned(),
                reason: error.to_string(),
            }
        })?;
        if !identity.matches(&metadata_for_fd(named.as_raw_fd())?) {
            return Err(crate::cleaner::CleanError::IdentityMismatch {
                path: self.name.to_string_lossy().into_owned(),
                reason: "quarantine metadata name no longer identifies the owned file".into(),
            }
            .into());
        }
        Ok(())
    }

    fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for OwnedQuarantineMetadata {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Some(identity) = self.identity {
            cleanup_owned_metadata(
                self.parent.as_raw_fd(),
                &self.name,
                self.file.as_raw_fd(),
                identity,
            );
        } else {
            cleanup_new_metadata_from_fd(
                self.parent.as_raw_fd(),
                &self.name,
                self.file.as_raw_fd(),
            );
        }
    }
}

fn cleanup_new_metadata_from_fd(parent_fd: libc::c_int, name: &CStr, fd: libc::c_int) {
    let Ok(metadata) = metadata_for_fd(fd) else {
        return;
    };
    let identity = MetadataIdentity::from_metadata(&metadata);
    if identity.matches(&metadata) {
        cleanup_owned_metadata(parent_fd, name, fd, identity);
    }
}

fn cleanup_owned_metadata(
    parent_fd: libc::c_int,
    name: &CStr,
    fd: libc::c_int,
    identity: MetadataIdentity,
) {
    let Ok(held_metadata) = metadata_for_fd(fd) else {
        return;
    };
    if !identity.matches(&held_metadata) {
        return;
    }
    let Ok(named) = open_file_at(parent_fd, name) else {
        return;
    };
    let Ok(named_metadata) = metadata_for_fd(named.as_raw_fd()) else {
        return;
    };
    if identity.matches(&named_metadata) {
        unsafe {
            libc::unlinkat(parent_fd, name.as_ptr(), 0);
        }
    }
}

fn duplicate_owned_fd(fd: libc::c_int) -> std::io::Result<OwnedFd> {
    let duplicate = unsafe { libc::dup(fd) };
    if duplicate < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(duplicate) })
    }
}

fn open_file_at(parent_fd: libc::c_int, name: &CStr) -> std::io::Result<OwnedFd> {
    let raw = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(raw) })
    }
}

fn metadata_for_fd(fd: libc::c_int) -> std::io::Result<fs::Metadata> {
    let duplicate = unsafe { libc::dup(fd) };
    if duplicate < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let file = unsafe { fs::File::from_raw_fd(duplicate) };
    file.metadata()
}

fn validate_owned_directory(metadata: &fs::Metadata, secure_mode: bool, label: &str) -> Result<()> {
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(crate::cleaner::CleanError::UnsupportedTarget {
            path: label.into(),
            reason: "must be a real directory".into(),
        }
        .into());
    }
    if metadata.uid() != unsafe { libc::geteuid() } {
        return Err(crate::cleaner::CleanError::ProtectedPath { path: label.into() }.into());
    }
    if secure_mode && metadata.mode() & 0o077 != 0 {
        return Err(crate::cleaner::CleanError::ProtectedPath { path: label.into() }.into());
    }
    Ok(())
}

fn open_absolute_directory(path: &Path) -> Result<OwnedFd> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    let raw = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        Err(std::io::Error::last_os_error()).context("open canonical home directory")
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(raw) })
    }
}

fn open_directory_at(parent_fd: libc::c_int, name: &CStr) -> Result<OwnedFd> {
    let raw = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        Err(std::io::Error::last_os_error()).context("open quarantine directory component")
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(raw) })
    }
}

fn open_or_create_owned_directory_at(parent_fd: libc::c_int, name: &CStr) -> Result<OwnedFd> {
    let directory = match open_directory_at(parent_fd, name) {
        Ok(directory) => directory,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
        {
            let status = unsafe { libc::mkdirat(parent_fd, name.as_ptr(), 0o700) };
            if status != 0 {
                let source = std::io::Error::last_os_error();
                if source.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(source).context("create quarantine directory component");
                }
            }
            open_directory_at(parent_fd, name)?
        }
        Err(error) => return Err(error),
    };
    validate_owned_directory(
        &metadata_for_fd(directory.as_raw_fd())?,
        true,
        "quarantine component",
    )?;
    Ok(directory)
}

#[cfg(target_os = "macos")]
fn rename_absolute_to_dir_no_replace(
    destination_dir_fd: libc::c_int,
    source: &CStr,
    destination: &CStr,
) -> std::io::Result<()> {
    let status = unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            source.as_ptr(),
            destination_dir_fd,
            destination.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn rename_absolute_to_dir_no_replace(
    destination_dir_fd: libc::c_int,
    source: &CStr,
    destination: &CStr,
) -> std::io::Result<()> {
    let status = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            destination_dir_fd,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::protection::{ThreatCategory, ThreatSeverity};
    use std::cell::Cell;
    use std::rc::Rc;
    use tempfile::TempDir;

    #[test]
    fn a_test_process_keeps_its_quarantine_in_its_own_data_folder() {
        let data = TempDir::new().unwrap();
        let redirected = data.path().join("EmeraldCoreTestData");
        let home = Some(PathBuf::from("/Users/someone"));

        assert_eq!(
            quarantine_home_from(Some(redirected.clone().into()), home.clone()),
            Some(redirected.clone())
        );
        assert!(redirected.is_dir());
        assert_eq!(quarantine_home_from(None, home.clone()), home);
        assert_eq!(quarantine_home_from(Some("".into()), home.clone()), home);
    }

    fn make_test_threat(path: PathBuf) -> ThreatInfo {
        ThreatInfo {
            path,
            threat_name: "TestThreat".to_string(),
            severity: ThreatSeverity::Low,
            category: ThreatCategory::PUA,
            description: "Test threat".to_string(),
            matched_rule: "test_rule".to_string(),
        }
    }

    fn assert_entry_unchanged(path: &Path, before: &fs::Metadata, content: Option<&[u8]>) {
        let after = fs::symlink_metadata(path).unwrap();
        assert_eq!((after.dev(), after.ino()), (before.dev(), before.ino()));
        assert_eq!(after.len(), before.len());
        assert_eq!(after.is_file(), before.is_file());
        assert_eq!(after.is_dir(), before.is_dir());
        if let Some(content) = content {
            assert_eq!(fs::read(path).unwrap(), content);
        }
    }

    fn quarantine_entry_names(directory: &Path) -> Vec<std::ffi::OsString> {
        let mut names = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    fn assert_cross_volume_payload_enospc(
        point: crate::cleaner::RecursiveCopyDestinationTestPoint,
        tree: bool,
        expected_staged_len: u64,
    ) {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        let home = home.canonicalize().unwrap();
        let payload = vec![0x43; 65_539];
        let source = if tree {
            let source = temp.path().join("Threat.app");
            fs::create_dir(&source).unwrap();
            fs::create_dir(source.join("nested")).unwrap();
            fs::write(source.join("nested/payload.bin"), &payload).unwrap();
            fs::write(source.join("keep.txt"), b"keep").unwrap();
            source
        } else {
            let source = temp.path().join("threat.bin");
            fs::write(&source, &payload).unwrap();
            source
        };
        let source_before = fs::symlink_metadata(&source).unwrap();
        let (nested_before, payload_before, keep_before) = if tree {
            (
                Some(fs::symlink_metadata(source.join("nested")).unwrap()),
                Some(fs::symlink_metadata(source.join("nested/payload.bin")).unwrap()),
                Some(fs::symlink_metadata(source.join("keep.txt")).unwrap()),
            )
        } else {
            (None, None, None)
        };

        let qdir = ValidatedQuarantineDir::open(&home).unwrap();
        let sentinel = qdir.path().join("existing.keep");
        fs::write(&sentinel, b"unrelated preserved entry").unwrap();
        let sentinel_before = fs::symlink_metadata(&sentinel).unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        let relative = if tree {
            PathBuf::from("nested/payload.bin")
        } else {
            PathBuf::new()
        };
        let hook_fired = Rc::new(Cell::new(false));
        let callback_hook_fired = Rc::clone(&hook_fired);
        let _hook = crate::cleaner::install_recursive_copy_destination_test_hook(
            point,
            relative,
            move |destination| {
                callback_hook_fired.set(true);
                assert_eq!(destination.metadata()?.len(), expected_staged_len);
                Err(std::io::Error::from_raw_os_error(libc::ENOSPC))
            },
        );

        let outcome = capability.execute_quarantine_controlled_with(
            &home,
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || {},
            write_metadata_bytes,
            &mut || false,
        );

        assert!(matches!(
            outcome.terminal,
            ThreatRemediationTerminal::OrdinaryFailure
        ));
        assert!(hook_fired.get(), "destination I/O hook did not fire");
        assert!(!outcome.result.success);
        assert_eq!(outcome.completed_targets, 0);
        assert_eq!(outcome.logical_bytes_removed, 0);
        assert!(outcome.result.quarantine_path.is_none());
        assert!(outcome.retained_recovery_path.is_none());
        assert!(matches!(
            outcome.result.error_message.as_deref(),
            Some(message) if !message.is_empty()
        ));
        assert_entry_unchanged(
            &source,
            &source_before,
            (!tree).then_some(payload.as_slice()),
        );
        if tree {
            assert_entry_unchanged(
                &source.join("nested"),
                nested_before.as_ref().unwrap(),
                None,
            );
            assert_entry_unchanged(
                &source.join("nested/payload.bin"),
                payload_before.as_ref().unwrap(),
                Some(&payload),
            );
            assert_entry_unchanged(
                &source.join("keep.txt"),
                keep_before.as_ref().unwrap(),
                Some(b"keep"),
            );
            assert_eq!(quarantine_entry_names(&source), ["keep.txt", "nested"]);
            assert_eq!(
                quarantine_entry_names(&source.join("nested")),
                ["payload.bin"]
            );
        }
        assert_eq!(quarantine_entry_names(qdir.path()), ["existing.keep"]);
        assert_entry_unchanged(
            &sentinel,
            &sentinel_before,
            Some(b"unrelated preserved entry"),
        );
        assert_eq!(
            outcome.failure_reason,
            Some(ThreatRemediationFailureReason::InsufficientSpace)
        );
        let public = crate::ffi::FfiQuarantineResult::from_execution(
            "reviewed-finding".into(),
            crate::ffi::FfiQuarantineAction::Quarantine,
            outcome,
        );
        assert_eq!(
            public.reason,
            Some(crate::ffi::FfiQuarantineReason::InsufficientSpace)
        );
        assert!(!public.success);
        assert_eq!(public.terminal, crate::ffi::FfiQuarantineTerminal::Failed);
        let debug = format!("{public:?}");
        assert!(!debug.contains(source.to_string_lossy().as_ref()));
        assert!(!debug.contains(home.to_string_lossy().as_ref()));
        assert!(!debug.contains("partial"));
        assert!(!debug.contains("recovery"));
    }

    #[test]
    fn cross_volume_payload_enospc_file_write() {
        assert_cross_volume_payload_enospc(
            crate::cleaner::RecursiveCopyDestinationTestPoint::Write,
            false,
            65_536,
        );
    }

    #[test]
    fn cross_volume_payload_enospc_file_flush() {
        assert_cross_volume_payload_enospc(
            crate::cleaner::RecursiveCopyDestinationTestPoint::Flush,
            false,
            65_539,
        );
    }

    #[test]
    fn cross_volume_payload_enospc_file_sync() {
        assert_cross_volume_payload_enospc(
            crate::cleaner::RecursiveCopyDestinationTestPoint::Sync,
            false,
            65_539,
        );
    }

    #[test]
    fn cross_volume_payload_enospc_tree_write() {
        assert_cross_volume_payload_enospc(
            crate::cleaner::RecursiveCopyDestinationTestPoint::Write,
            true,
            65_536,
        );
    }

    #[test]
    fn cross_volume_payload_enospc_tree_flush() {
        assert_cross_volume_payload_enospc(
            crate::cleaner::RecursiveCopyDestinationTestPoint::Flush,
            true,
            65_539,
        );
    }

    #[test]
    fn cross_volume_payload_enospc_tree_sync() {
        assert_cross_volume_payload_enospc(
            crate::cleaner::RecursiveCopyDestinationTestPoint::Sync,
            true,
            65_539,
        );
    }

    #[test]
    fn test_quarantine_nonexistent_file() {
        let threat = make_test_threat(PathBuf::from("/nonexistent/path/malware.app"));
        let result = quarantine_threat(&threat);
        assert!(!result.success);
        assert!(result.error_message.is_some());
    }

    #[test]
    fn test_quarantine_delete_file() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("test_malware.txt");
        fs::write(&file_path, "malicious content").unwrap();

        let threat = make_test_threat(file_path.clone());
        let result = prepare_permanent_threat_deletion(&threat)
            .unwrap()
            .execute();

        assert!(result.success, "{:?}", result.error_message);
        assert!(!file_path.exists());
    }

    #[test]
    fn test_quarantine_delete_directory() {
        let temp_dir = TempDir::new().unwrap();
        let dir_path = temp_dir.path().join("Malware.app");
        fs::create_dir_all(&dir_path).unwrap();
        fs::write(dir_path.join("payload"), "bad").unwrap();

        let threat = make_test_threat(dir_path.clone());
        let result = prepare_permanent_threat_deletion(&threat)
            .unwrap()
            .execute();

        assert!(result.success);
        assert!(!dir_path.exists());
    }

    #[test]
    fn test_quarantine_to_quarantine_dir() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("suspicious.bin");
        fs::write(&file_path, "suspicious data").unwrap();

        let threat = make_test_threat(file_path.clone());
        let result = quarantine_threat_with_action(&threat, QuarantineAction::Quarantine);

        assert!(result.success);
        assert!(!file_path.exists(), "Original file should be moved");
        assert!(
            result.quarantine_path.is_some(),
            "Should have quarantine path"
        );
    }

    #[test]
    fn test_list_quarantined_empty() {
        let result = list_quarantined();
        assert!(result.is_ok());
    }

    #[test]
    fn test_quarantine_result_fields() {
        let threat = make_test_threat(PathBuf::from("/nonexistent/12345"));
        let result = quarantine_threat_with_action(&threat, QuarantineAction::Quarantine);
        assert_eq!(result.threat_name, "TestThreat");
        assert_eq!(result.action_taken, QuarantineAction::Quarantine);
    }

    #[test]
    fn quarantine_review_is_object_bound_no_replace_and_digest_scoped_with_expiry() {
        let home = TempDir::new().unwrap();
        let home_path = home.path().canonicalize().unwrap();
        let source = home_path.join("false-positive.bin");
        fs::write(&source, b"reviewed-content-v1").unwrap();
        let threat = make_test_threat(source.clone());
        let quarantined = prepare_threat_remediation(&threat)
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap()
            .execute_in_home(&home_path);
        assert!(quarantined.success, "{quarantined:?}");
        let quarantine_path = PathBuf::from(quarantined.quarantine_path.unwrap());
        let quarantine_name = quarantine_path.file_name().unwrap().to_str().unwrap();
        let now = 1_700_000_000;

        let restore = prepare_quarantine_review_in_home(&home_path, quarantine_name, now)
            .unwrap()
            .confirm(QuarantineReviewAction::Restore)
            .unwrap();
        fs::write(&source, b"innocent late replacement").unwrap();
        let result = restore.execute_at(now);
        assert!(!result.success, "late destination must fail closed");
        assert_eq!(fs::read(&source).unwrap(), b"innocent late replacement");
        assert!(quarantine_path.exists(), "approved source must be retained");

        let delete = prepare_quarantine_review_in_home(&home_path, quarantine_name, now)
            .unwrap()
            .confirm(QuarantineReviewAction::Delete)
            .unwrap();
        let result = delete.execute_at(now);
        assert!(result.success, "explicit delete failed: {result:?}");
        assert!(!quarantine_path.exists());
        assert!(!quarantine_path.with_extension("bin.json").exists());
        assert_eq!(fs::read(&source).unwrap(), b"innocent late replacement");

        fs::write(&source, b"reviewed-content-v2").unwrap();
        let threat = make_test_threat(source.clone());
        let quarantined = prepare_threat_remediation(&threat)
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap()
            .execute_in_home(&home_path);
        let quarantine_path = PathBuf::from(quarantined.quarantine_path.unwrap());
        let quarantine_name = quarantine_path.file_name().unwrap().to_str().unwrap();
        let restore_and_ignore =
            prepare_quarantine_review_in_home(&home_path, quarantine_name, now)
                .unwrap()
                .confirm(QuarantineReviewAction::RestoreAndIgnore)
                .unwrap();
        let result = restore_and_ignore.execute_at(now);
        assert!(result.success, "restore-and-ignore failed: {result:?}");
        assert!(is_ignored_in_home_at(
            &home_path,
            &source,
            "test_rule",
            now + 1
        ));
        assert!(!is_ignored_in_home_at(
            &home_path,
            &source,
            "another_rule",
            now + 1
        ));
        fs::write(&source, b"changed after review").unwrap();
        assert!(!is_ignored_in_home_at(
            &home_path,
            &source,
            "test_rule",
            now + 1
        ));
        fs::write(&source, b"reviewed-content-v2").unwrap();
        assert!(!is_ignored_in_home_at(
            &home_path,
            &source,
            "test_rule",
            now + IGNORE_TTL_SECS + 1
        ));
    }

    #[test]
    fn ignore_digest_reader_observes_cooperative_cancellation() {
        let home = TempDir::new().unwrap();
        let path = home.path().join("large-reviewed.bin");
        fs::write(&path, vec![b'x'; 4 * 1024 * 1024]).unwrap();
        let polls = std::cell::Cell::new(0_u32);

        let (ignored, cancelled) = is_ignored_in_home_at_controlled(
            home.path(),
            &path,
            "test_rule",
            1_700_000_000,
            &|| {
                let next = polls.get() + 1;
                polls.set(next);
                next >= 3
            },
        );

        assert!(!ignored);
        assert!(cancelled);
        assert!(polls.get() <= 4);
    }

    #[test]
    fn permanent_deletion_capability_rejects_replaced_identity() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("captured-threat.bin");
        let original_path = temp_dir.path().join("original-threat.bin");
        fs::write(&file_path, "captured malicious content").unwrap();

        let threat = make_test_threat(file_path.clone());
        let capability = prepare_permanent_threat_deletion(&threat).unwrap();

        fs::rename(&file_path, &original_path).unwrap();
        fs::write(&file_path, "innocent replacement").unwrap();

        let result = capability.execute();
        assert!(!result.success);
        assert!(file_path.exists(), "replacement must not be deleted");
        assert!(
            original_path.exists(),
            "captured object must remain after mismatch"
        );
        assert!(result
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("identity changed")));
    }

    #[test]
    fn move_to_trash_is_not_a_supported_threat_action() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("threat.bin");
        fs::write(&file_path, "malicious content").unwrap();

        let threat = make_test_threat(file_path.clone());
        let result = quarantine_threat_with_action(&threat, QuarantineAction::MoveToTrash);

        assert!(!result.success);
        assert!(file_path.exists());
        assert!(result
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("not supported")));
    }

    #[test]
    fn delete_action_requires_a_prepared_capability() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("threat.bin");
        fs::write(&file_path, "malicious content").unwrap();

        let threat = make_test_threat(file_path.clone());
        let result = quarantine_threat_with_action(&threat, QuarantineAction::Delete);

        assert!(!result.success);
        assert!(file_path.exists());
        assert!(result
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("prepared capability")));
    }

    #[test]
    fn quarantine_capability_rejects_scan_time_source_replacement() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let displaced = temp.path().join("captured.bin");
        fs::write(&source, b"captured threat").unwrap();
        let preview = prepare_threat_remediation(&make_test_threat(source.clone())).unwrap();
        let capability = preview.confirm(QuarantineAction::Quarantine).unwrap();

        fs::rename(&source, &displaced).unwrap();
        fs::write(&source, b"replacement").unwrap();
        let result = capability.execute_in_home(temp.path());

        assert!(!result.success);
        assert!(source.exists());
        assert!(displaced.exists());
    }

    #[test]
    fn pre_cancelled_threat_performs_no_mutation() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"captured threat").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();

        let result = capability.execute_in_home_with_controls(
            &home.canonicalize().unwrap(),
            |_, _, _| panic!("pre-cancelled quarantine must not attempt a rename"),
            || {},
            || true,
        );

        assert!(!result.success);
        assert_eq!(fs::read(&source).unwrap(), b"captured threat");
        assert!(!home.join(".emerald").exists());
        assert!(result
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("cancelled")));
    }

    #[test]
    fn cross_volume_recursive_copy_cancellation_preserves_original_and_cleans_owned_artifacts() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let temp = TempDir::new().unwrap();
        let source = temp.path().join("Threat.app");
        let home = temp.path().join("home");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&home).unwrap();
        for index in 0..8 {
            fs::write(
                source.join(format!("payload-{index}")),
                vec![index as u8; 128],
            )
            .unwrap();
        }
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        let checks = AtomicUsize::new(0);

        let result = capability.execute_in_home_with_controls(
            &home.canonicalize().unwrap(),
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || panic!("copy cancellation must stop before the after-copy boundary"),
            || checks.fetch_add(1, Ordering::SeqCst) >= 4,
        );

        assert!(!result.success);
        assert!(checks.load(Ordering::SeqCst) >= 5);
        for index in 0..8 {
            assert_eq!(
                fs::read(source.join(format!("payload-{index}"))).unwrap(),
                vec![index as u8; 128]
            );
        }
        assert_eq!(
            fs::read_dir(home.join(".emerald/quarantine"))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn cancellation_after_copy_before_original_removal_preserves_original_and_cleans_owned_artifacts(
    ) {
        use std::sync::atomic::{AtomicBool, Ordering};

        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"exact threat bytes").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        let cancelled = AtomicBool::new(false);

        let result = capability.execute_in_home_with_controls(
            &home.canonicalize().unwrap(),
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || cancelled.store(true, Ordering::SeqCst),
            || cancelled.load(Ordering::SeqCst),
        );

        assert!(!result.success);
        assert_eq!(fs::read(&source).unwrap(), b"exact threat bytes");
        assert_eq!(
            fs::read_dir(home.join(".emerald/quarantine"))
                .unwrap()
                .count(),
            0
        );
        assert!(result
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("cancelled")));
    }

    #[test]
    fn cancellation_polling_stops_at_the_owned_commit_boundary() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };

        let temp = TempDir::new().unwrap();
        let source = temp.path().join("Threat.app");
        let home = temp.path().join("home");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&home).unwrap();
        for index in 0..160 {
            fs::write(
                source.join(format!("payload-{index:03}")),
                vec![index as u8; 32],
            )
            .unwrap();
        }
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        let committed = Arc::new(AtomicBool::new(false));
        let commit_hook = committed.clone();
        crate::cleaner::install_object_stage_test_hook(
            crate::cleaner::ObjectStageTestPoint::AfterVerify,
            move || commit_hook.store(true, Ordering::SeqCst),
        );
        let mut is_cancelled = || committed.load(Ordering::SeqCst);
        let outcome = capability.execute_quarantine_controlled_with(
            &home.canonicalize().unwrap(),
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || {},
            write_metadata_bytes,
            &mut is_cancelled,
        );

        assert!(outcome.result.success);
        assert!(committed.load(Ordering::SeqCst));
        assert!(outcome.result.quarantine_path.is_some());
        assert!(
            !source.exists(),
            "cancellation is deferred after copy commit"
        );
        assert!(outcome.retained_recovery_path.is_none());
    }

    #[test]
    fn post_copy_callback_cannot_mutate_the_owned_commit_midflight() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };

        let temp = TempDir::new().unwrap();
        let source = temp.path().join("Threat.app");
        let home = temp.path().join("home");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&home).unwrap();
        for index in 0..160 {
            fs::write(
                source.join(format!("payload-{index:03}")),
                vec![index as u8; 8],
            )
            .unwrap();
        }
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        let committed = Arc::new(AtomicBool::new(false));
        let commit_hook = committed.clone();
        crate::cleaner::install_object_stage_test_hook(
            crate::cleaner::ObjectStageTestPoint::AfterVerify,
            move || commit_hook.store(true, Ordering::SeqCst),
        );
        let mut is_cancelled = || {
            if committed.load(Ordering::SeqCst) {
                fs::set_permissions(&source, fs::Permissions::from_mode(0o500)).unwrap();
            }
            false
        };
        let outcome = capability.execute_quarantine_controlled_with(
            &home.canonicalize().unwrap(),
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || {},
            write_metadata_bytes,
            &mut is_cancelled,
        );
        if source.exists() {
            fs::set_permissions(&source, fs::Permissions::from_mode(0o700)).unwrap();
        }

        assert!(outcome.result.success);
        assert!(committed.load(Ordering::SeqCst));
        assert!(outcome.result.quarantine_path.is_some());
        assert!(
            !source.exists(),
            "post-copy removal is an uninterruptible boundary"
        );
        assert!(outcome.retained_recovery_path.is_none());
    }

    #[test]
    fn permanent_delete_threat_uses_guarded_cancellation() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("Threat.app");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("payload"), b"captured threat").unwrap();
        let capability =
            prepare_permanent_threat_deletion(&make_test_threat(source.clone())).unwrap();

        let result = capability.execute_with_cancel(|| true);

        assert!(!result.success);
        assert_eq!(
            fs::read(source.join("payload")).unwrap(),
            b"captured threat"
        );
        assert!(result
            .error_message
            .as_deref()
            .is_some_and(|message| message.contains("cancelled")));
    }

    #[test]
    fn permanent_delete_defers_cancellation_after_the_target_starts() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };

        let temp = TempDir::new().unwrap();
        let source = temp.path().join("Threat.app");
        fs::create_dir(&source).unwrap();
        for index in 0..160 {
            fs::write(source.join(format!("payload-{index:03}")), b"bad").unwrap();
        }
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Delete)
            .unwrap();
        let committed = Arc::new(AtomicBool::new(false));
        let commit_hook = committed.clone();
        crate::cleaner::install_object_stage_test_hook(
            crate::cleaner::ObjectStageTestPoint::AfterVerify,
            move || commit_hook.store(true, Ordering::SeqCst),
        );
        let outcome = capability.execute_controlled(|| committed.load(Ordering::SeqCst));

        assert!(matches!(
            outcome.terminal,
            ThreatRemediationTerminal::Completed
        ));
        assert_eq!(outcome.completed_targets, 1);
        assert!(committed.load(Ordering::SeqCst));
        assert!(
            !source.exists(),
            "verified permanent deletion completes its target"
        );
    }

    #[test]
    fn a_locked_session_quarantines_nothing() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::write(&source, b"bad").unwrap();
        fs::create_dir(&home).unwrap();
        let confirmed = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        crate::cleaner::mutation_lock::lock();

        let outcome = confirmed.execute_controlled_in_home(&home.canonicalize().unwrap(), || false);

        assert!(!outcome.result.success);
        assert_eq!(fs::read(&source).unwrap(), b"bad");
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
    }

    #[test]
    fn controlled_quarantine_classifies_io_as_ordinary_and_identity_as_critical() {
        let temp = TempDir::new().unwrap();
        let ordinary_source = temp.path().join("ordinary.bin");
        let invalid_home = temp.path().join("not-a-directory");
        fs::write(&ordinary_source, b"bad").unwrap();
        fs::write(&invalid_home, b"file").unwrap();
        let ordinary = prepare_threat_remediation(&make_test_threat(ordinary_source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap()
            .execute_controlled_in_home(&invalid_home.canonicalize().unwrap(), || false);
        assert!(matches!(
            ordinary.terminal,
            ThreatRemediationTerminal::OrdinaryFailure
        ));
        assert!(ordinary_source.exists());

        let critical_source = temp.path().join("critical.bin");
        let displaced = temp.path().join("captured.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&critical_source, b"captured").unwrap();
        let critical = prepare_threat_remediation(&make_test_threat(critical_source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        fs::rename(&critical_source, displaced).unwrap();
        fs::write(&critical_source, b"replacement").unwrap();
        let critical = critical.execute_controlled_in_home(&home.canonicalize().unwrap(), || false);
        assert!(matches!(
            critical.terminal,
            ThreatRemediationTerminal::CriticalFailure
        ));
        assert_eq!(fs::read(critical_source).unwrap(), b"replacement");
    }

    #[test]
    fn late_source_tree_change_is_a_critical_trust_boundary_failure() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("Threat.app");
        let home = temp.path().join("home");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&home).unwrap();
        fs::write(source.join("payload"), b"captured").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();

        let outcome = capability.execute_quarantine_controlled_with(
            &home.canonicalize().unwrap(),
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || fs::write(source.join("late-replacement"), b"changed").unwrap(),
            write_metadata_bytes,
            &mut || false,
        );

        assert!(matches!(
            outcome.terminal,
            ThreatRemediationTerminal::CriticalFailure
        ));
        assert!(source.join("payload").exists());
        assert!(source.join("late-replacement").exists());
    }

    #[test]
    fn late_source_root_rename_is_a_critical_identity_failure() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("Threat.app");
        let displaced = temp.path().join("renamed-Threat.app");
        let home = temp.path().join("home");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&home).unwrap();
        fs::write(source.join("payload"), b"captured").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();

        let outcome = capability.execute_quarantine_controlled_with(
            &home.canonicalize().unwrap(),
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || fs::rename(&source, &displaced).unwrap(),
            write_metadata_bytes,
            &mut || false,
        );

        assert!(matches!(
            outcome.terminal,
            ThreatRemediationTerminal::CriticalFailure
        ));
        assert!(displaced.join("payload").exists());
    }

    #[test]
    fn late_source_root_removal_is_a_critical_identity_failure() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"captured").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();

        let outcome = capability.execute_quarantine_controlled_with(
            &home.canonicalize().unwrap(),
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || fs::remove_file(&source).unwrap(),
            write_metadata_bytes,
            &mut || false,
        );

        assert!(matches!(
            outcome.terminal,
            ThreatRemediationTerminal::CriticalFailure
        ));
        assert!(!source.exists());
    }

    #[test]
    fn wrong_original_removal_plan_is_a_critical_trust_boundary_failure() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"captured").unwrap();
        let mut capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        let authority = MutationAuthority::new();
        let wrong_preview = authority
            .capture_preview(
                &[MutationCandidate::new(source.clone(), 8)],
                &[MutationOperation::Trash],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        capability.plan = authority
            .approve_preview(
                &wrong_preview,
                std::slice::from_ref(&source),
                MutationOperation::Trash,
            )
            .unwrap();

        let outcome = capability.execute_quarantine_controlled_with(
            &home.canonicalize().unwrap(),
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || {},
            write_metadata_bytes,
            &mut || false,
        );

        assert!(matches!(
            outcome.terminal,
            ThreatRemediationTerminal::CriticalFailure
        ));
        assert_eq!(fs::read(source).unwrap(), b"captured");
    }

    #[test]
    fn quarantine_preview_rejects_nested_symlinks_and_hardlinks() {
        let temp = TempDir::new().unwrap();
        let tree = temp.path().join("Threat.app");
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join("payload"), b"bad").unwrap();
        std::os::unix::fs::symlink("payload", tree.join("linked-payload")).unwrap();
        let symlink_error =
            prepare_threat_remediation(&make_test_threat(tree.clone())).unwrap_err();
        assert!(symlink_error.to_string().contains("symlink"));

        fs::remove_file(tree.join("linked-payload")).unwrap();
        fs::hard_link(tree.join("payload"), tree.join("hard-payload")).unwrap();
        let hardlink_error = prepare_threat_remediation(&make_test_threat(tree)).unwrap_err();
        assert!(hardlink_error.to_string().contains("hard-linked"));
    }

    #[test]
    fn quarantine_root_symlink_fails_without_chmodding_followed_target() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        fs::write(&source, b"bad").unwrap();
        let home = temp.path().join("home");
        let outside = temp.path().join("outside");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&outside, home.join(".emerald")).unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();

        let result = capability.execute_in_home(&home);

        assert!(!result.success);
        assert!(source.exists());
        assert_eq!(
            fs::metadata(&outside).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[test]
    fn quarantine_cross_filesystem_copy_is_bounded_verified_and_uses_original_authority() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"exact threat bytes").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();

        let canonical_home = home.canonicalize().unwrap();
        let result = capability.execute_in_home_with_rename(&canonical_home, |_, _, _| {
            Err(std::io::Error::from_raw_os_error(libc::EXDEV))
        });

        assert!(result.success, "{:?}", result.error_message);
        assert!(!source.exists());
        let destination = PathBuf::from(result.quarantine_path.unwrap());
        assert_eq!(fs::read(&destination).unwrap(), b"exact threat bytes");
        use std::os::unix::fs::PermissionsExt;
        let metadata_path = destination.with_file_name(format!(
            "{}.json",
            destination.file_name().unwrap().to_string_lossy()
        ));
        assert_eq!(
            fs::metadata(metadata_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn cross_volume_quarantine_reports_metadata_logical_bytes_for_file_and_dirs() {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();

        let file = temp.path().join("regular.bin");
        fs::write(&file, b"12345").unwrap();
        let file_result = prepare_threat_remediation(&make_test_threat(file.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap()
            .execute_quarantine_controlled_with(
                &home.canonicalize().unwrap(),
                |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
                || {},
                write_metadata_bytes,
                &mut || false,
            );
        assert!(file_result.result.success);
        assert_eq!(file_result.logical_bytes_removed, 5);

        let directory = temp.path().join("nonempty.app");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("a"), b"123").unwrap();
        fs::write(directory.join("b"), b"1234567").unwrap();
        let directory_result = prepare_threat_remediation(&make_test_threat(directory.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap()
            .execute_quarantine_controlled_with(
                &home.canonicalize().unwrap(),
                |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
                || {},
                write_metadata_bytes,
                &mut || false,
            );
        assert!(directory_result.result.success);
        assert_eq!(directory_result.logical_bytes_removed, 10);

        let empty = temp.path().join("empty.app");
        fs::create_dir(&empty).unwrap();
        let empty_result = prepare_threat_remediation(&make_test_threat(empty.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap()
            .execute_quarantine_controlled_with(
                &home.canonicalize().unwrap(),
                |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
                || {},
                write_metadata_bytes,
                &mut || false,
            );
        assert!(empty_result.result.success);
        assert_eq!(empty_result.logical_bytes_removed, 0);
    }

    #[test]
    fn quarantine_descriptor_relative_rename_exdev_routes_to_guarded_copy() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"exact threat bytes").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();

        let result = capability.execute_in_home_with_rename(
            &home.canonicalize().unwrap(),
            |quarantine_fd, _, destination| {
                let metadata_name =
                    CString::new(format!("{}.json", destination.to_string_lossy())).unwrap();
                let error = if open_file_at(quarantine_fd, &metadata_name).is_ok() {
                    libc::EXDEV
                } else {
                    libc::EACCES
                };
                Err(std::io::Error::from_raw_os_error(error))
            },
        );

        assert!(result.success, "{:?}", result.error_message);
        assert!(!source.exists());
        let destination = PathBuf::from(result.quarantine_path.unwrap());
        assert_eq!(fs::read(destination).unwrap(), b"exact threat bytes");
    }

    #[test]
    fn quarantine_descriptor_relative_rename_non_exdev_fails_closed() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"exact threat bytes").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();

        let result = capability
            .execute_in_home_with_rename(&home.canonicalize().unwrap(), |_, _, _| {
                Err(std::io::Error::from_raw_os_error(libc::EACCES))
            });

        assert!(!result.success);
        assert_eq!(fs::read(&source).unwrap(), b"exact threat bytes");
        assert_eq!(
            fs::read_dir(home.join(".emerald/quarantine"))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn quarantine_space_reason_classifies_raw_and_contextualized_enospc() {
        let raw = anyhow::Error::new(std::io::Error::from_raw_os_error(libc::ENOSPC));
        assert_eq!(
            quarantine_failure_reason(&raw),
            Some(ThreatRemediationFailureReason::InsufficientSpace)
        );

        let contextualized = anyhow::Error::new(std::io::Error::from_raw_os_error(libc::ENOSPC))
            .context("writing quarantine payload");
        assert_eq!(
            quarantine_failure_reason(&contextualized),
            Some(ThreatRemediationFailureReason::InsufficientSpace)
        );
    }

    #[test]
    fn quarantine_space_reason_classifies_clean_error_source_chains() {
        let io = anyhow::Error::new(crate::cleaner::CleanError::Io {
            context: "copying quarantine payload".into(),
            source: std::io::Error::from_raw_os_error(libc::ENOSPC),
        });
        let moved = anyhow::Error::new(crate::cleaner::CleanError::MoveFailed {
            from: "source".into(),
            to: "destination".into(),
            source: std::io::Error::from_raw_os_error(libc::ENOSPC),
        });
        assert_eq!(
            quarantine_failure_reason(&io),
            Some(ThreatRemediationFailureReason::InsufficientSpace)
        );
        assert_eq!(
            quarantine_failure_reason(&moved),
            Some(ThreatRemediationFailureReason::InsufficientSpace)
        );
    }

    #[test]
    fn quarantine_space_reason_does_not_parse_messages_or_other_io_codes() {
        for code in [libc::EACCES, libc::EIO] {
            let error = anyhow::Error::new(std::io::Error::from_raw_os_error(code));
            assert_eq!(quarantine_failure_reason(&error), None);
        }
        let message = anyhow::anyhow!("ENOSPC No space left on device");
        assert_eq!(quarantine_failure_reason(&message), None);
    }

    #[test]
    fn quarantine_space_reason_retained_cancelled_and_recovery_required_take_priority() {
        let retained = anyhow::Error::new(RetainedQuarantineError {
            path: PathBuf::from("retained-copy"),
            source: crate::cleaner::CleanError::Io {
                context: "removing original".into(),
                source: std::io::Error::from_raw_os_error(libc::ENOSPC),
            },
        });
        let cancelled = anyhow::Error::new(crate::cleaner::CleanError::Cancelled { completed: 0 });
        let recovery = anyhow::Error::new(crate::cleaner::CleanError::RecoveryRequired);
        assert_eq!(quarantine_failure_reason(&retained), None);
        assert_eq!(quarantine_failure_reason(&cancelled), None);
        assert_eq!(quarantine_failure_reason(&recovery), None);
    }

    fn quarantine_space_reason_execution(
        success: bool,
        terminal: ThreatRemediationTerminal,
        retained_recovery_path: Option<PathBuf>,
        failure_reason: Option<ThreatRemediationFailureReason>,
    ) -> ThreatRemediationExecution {
        ThreatRemediationExecution {
            result: QuarantineResult {
                threat_name: "TestThreat".into(),
                original_path: "/private/source".into(),
                action_taken: QuarantineAction::Quarantine,
                quarantine_path: None,
                success,
                error_message: None,
            },
            terminal,
            completed_targets: u64::from(success),
            retained_recovery_path,
            logical_bytes_removed: 0,
            failure_reason,
        }
    }

    #[test]
    fn quarantine_space_reason_public_mapping_requires_ordinary_unretained_failure() {
        let execution = quarantine_space_reason_execution(
            false,
            ThreatRemediationTerminal::OrdinaryFailure,
            None,
            Some(ThreatRemediationFailureReason::InsufficientSpace),
        );
        let public = crate::ffi::FfiQuarantineResult::from_execution(
            "finding".into(),
            crate::ffi::FfiQuarantineAction::Quarantine,
            execution,
        );
        assert_eq!(
            public.reason,
            Some(crate::ffi::FfiQuarantineReason::InsufficientSpace)
        );
        assert_eq!(public.terminal, crate::ffi::FfiQuarantineTerminal::Failed);
        assert!(!public.success);
    }

    #[test]
    fn quarantine_space_reason_public_mapping_does_not_override_higher_priority_outcomes() {
        for (terminal, retained_recovery_path) in [
            (ThreatRemediationTerminal::CriticalFailure, None),
            (
                ThreatRemediationTerminal::Cancelled {
                    target_started: false,
                },
                None,
            ),
            (
                ThreatRemediationTerminal::OrdinaryFailure,
                Some(PathBuf::from("retained-copy")),
            ),
        ] {
            let execution = quarantine_space_reason_execution(
                false,
                terminal,
                retained_recovery_path,
                Some(ThreatRemediationFailureReason::InsufficientSpace),
            );
            let public = crate::ffi::FfiQuarantineResult::from_execution(
                "finding".into(),
                crate::ffi::FfiQuarantineAction::Quarantine,
                execution,
            );
            assert_eq!(
                public.reason,
                Some(crate::ffi::FfiQuarantineReason::RemediationFailed)
            );
        }
    }

    #[test]
    fn quarantine_space_reason_successful_public_conversion_stays_completed_without_reason() {
        let execution = quarantine_space_reason_execution(
            true,
            ThreatRemediationTerminal::Completed,
            None,
            None,
        );
        let public = crate::ffi::FfiQuarantineResult::from_execution(
            "finding".into(),
            crate::ffi::FfiQuarantineAction::Quarantine,
            execution,
        );
        assert_eq!(
            public.terminal,
            crate::ffi::FfiQuarantineTerminal::Completed
        );
        assert!(public.success);
        assert_eq!(public.reason, None);
    }

    #[test]
    fn quarantine_metadata_failure_same_filesystem_preserves_original_and_owned_artifacts() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"exact threat bytes").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        let canonical_home = home.canonicalize().unwrap();

        let result = capability.execute_in_home_with_metadata_writer(
            &canonical_home,
            |_, _, _| Ok(()),
            |file, _| {
                file.write_all(b"partial metadata")?;
                Err(std::io::Error::other("injected metadata write failure"))
            },
        );

        assert!(!result.success);
        assert_eq!(fs::read(&source).unwrap(), b"exact threat bytes");
        let quarantine = home.join(".emerald/quarantine");
        let entries = fs::read_dir(&quarantine)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert!(
            entries.is_empty(),
            "owned metadata and data artifacts remain"
        );
    }

    #[test]
    fn quarantine_partial_metadata_enospc_preserves_source_identity_and_cleans_artifacts() {
        use std::io::Write;

        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"literal threat bytes").unwrap();
        let before = fs::metadata(&source).unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();

        let outcome = capability.execute_quarantine_controlled_with(
            &home.canonicalize().unwrap(),
            |_, _, _| panic!("rename must not run after metadata ENOSPC"),
            || panic!("copy fallback must not run after metadata ENOSPC"),
            |file, _| {
                file.write_all(b"short prefix")?;
                Err(std::io::Error::from_raw_os_error(libc::ENOSPC))
            },
            &mut || false,
        );

        let after = fs::metadata(&source).unwrap();
        assert!(matches!(
            outcome.terminal,
            ThreatRemediationTerminal::OrdinaryFailure
        ));
        assert!(!outcome.result.success);
        assert_eq!(outcome.completed_targets, 0);
        assert_eq!(outcome.logical_bytes_removed, 0);
        assert!(outcome.result.quarantine_path.is_none());
        assert!(outcome.retained_recovery_path.is_none());
        assert_eq!(fs::read(&source).unwrap(), b"literal threat bytes");
        assert_eq!((after.dev(), after.ino()), (before.dev(), before.ino()));
        assert_eq!(
            fs::read_dir(home.join(".emerald/quarantine"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(
            outcome.failure_reason,
            Some(ThreatRemediationFailureReason::InsufficientSpace)
        );
        let public = crate::ffi::FfiQuarantineResult::from_execution(
            "reviewed-finding".into(),
            crate::ffi::FfiQuarantineAction::Quarantine,
            outcome,
        );
        assert_eq!(
            public.reason,
            Some(crate::ffi::FfiQuarantineReason::InsufficientSpace)
        );
        assert!(!public.success);
        assert_eq!(public.terminal, crate::ffi::FfiQuarantineTerminal::Failed);
        let debug = format!("{public:?}");
        assert!(!debug.contains(source.to_string_lossy().as_ref()));
        assert!(!debug.contains(home.to_string_lossy().as_ref()));
        assert!(!debug.contains("partial"));
        assert!(!debug.contains("recovery"));
    }

    #[test]
    fn quarantine_rename_enospc_does_not_fall_back_to_copy_and_cleans_artifacts() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"literal threat bytes").unwrap();
        let before = fs::metadata(&source).unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();

        let outcome = capability.execute_quarantine_controlled_with(
            &home.canonicalize().unwrap(),
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::ENOSPC)),
            || panic!("ENOSPC must not fall through to the EXDEV copy path"),
            write_metadata_bytes,
            &mut || false,
        );

        let after = fs::metadata(&source).unwrap();
        assert!(matches!(
            outcome.terminal,
            ThreatRemediationTerminal::OrdinaryFailure
        ));
        assert!(!outcome.result.success);
        assert_eq!(outcome.completed_targets, 0);
        assert_eq!(outcome.logical_bytes_removed, 0);
        assert!(outcome.result.quarantine_path.is_none());
        assert!(outcome.retained_recovery_path.is_none());
        assert_eq!(fs::read(&source).unwrap(), b"literal threat bytes");
        assert_eq!((after.dev(), after.ino()), (before.dev(), before.ino()));
        assert_eq!(
            fs::read_dir(home.join(".emerald/quarantine"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(
            outcome.failure_reason,
            Some(ThreatRemediationFailureReason::InsufficientSpace)
        );
        let public = crate::ffi::FfiQuarantineResult::from_execution(
            "reviewed-finding".into(),
            crate::ffi::FfiQuarantineAction::Quarantine,
            outcome,
        );
        assert_eq!(
            public.reason,
            Some(crate::ffi::FfiQuarantineReason::InsufficientSpace)
        );
        assert!(!public.success);
        assert_eq!(public.terminal, crate::ffi::FfiQuarantineTerminal::Failed);
        let debug = format!("{public:?}");
        assert!(!debug.contains(source.to_string_lossy().as_ref()));
        assert!(!debug.contains(home.to_string_lossy().as_ref()));
        assert!(!debug.contains("partial"));
        assert!(!debug.contains("recovery"));
    }

    #[test]
    fn quarantine_metadata_fstat_failure_removes_new_empty_file() {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        let canonical_home = home.canonicalize().unwrap();
        let qdir = ValidatedQuarantineDir::open(&canonical_home).unwrap();

        let result = qdir.write_metadata_with_reader(
            "owned.bin",
            "/tmp/original.bin",
            "threat",
            "rule",
            write_metadata_bytes,
            |_| Err(std::io::Error::other("injected fstat failure")),
        );

        assert!(result.is_err());
        assert_eq!(fs::read_dir(qdir.path()).unwrap().count(), 0);
    }

    #[test]
    fn quarantine_metadata_failure_forced_exdev_preserves_original_and_owned_artifacts() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"exact threat bytes").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        let canonical_home = home.canonicalize().unwrap();

        let result = capability.execute_in_home_with_metadata_writer(
            &canonical_home,
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            |file, _| {
                file.write_all(b"partial metadata")?;
                Err(std::io::Error::other("injected metadata write failure"))
            },
        );

        assert!(!result.success);
        assert_eq!(fs::read(&source).unwrap(), b"exact threat bytes");
        let quarantine = home.join(".emerald/quarantine");
        let entries = fs::read_dir(&quarantine)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert!(
            entries.is_empty(),
            "owned metadata and data artifacts remain"
        );
    }

    #[test]
    fn quarantine_exdev_original_removal_failure_rolls_back_owned_artifacts() {
        use std::os::unix::fs::PermissionsExt;

        let temp = TempDir::new().unwrap();
        let source_dir = temp.path().join("source");
        let source = source_dir.join("threat.bin");
        let home = temp.path().join("home");
        fs::create_dir(&source_dir).unwrap();
        fs::create_dir(&home).unwrap();
        fs::write(&source, b"exact threat bytes").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        let canonical_home = home.canonicalize().unwrap();

        let result = capability.execute_in_home_with_hooks(
            &canonical_home,
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || {
                fs::set_permissions(&source_dir, fs::Permissions::from_mode(0o500)).unwrap();
            },
        );
        fs::set_permissions(&source_dir, fs::Permissions::from_mode(0o700)).unwrap();

        assert!(!result.success, "removal failure was reported as success");
        assert_eq!(fs::read(&source).unwrap(), b"exact threat bytes");
        let quarantine = home.join(".emerald/quarantine");
        assert_eq!(
            fs::read_dir(quarantine).unwrap().count(),
            0,
            "installed data or metadata was committed after removal failure"
        );
    }

    #[test]
    fn quarantine_destination_swap_does_not_touch_external_tree_or_leave_owned_artifacts() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("threat.bin");
        let home = temp.path().join("home");
        let displaced_emerald = home.join(".emerald-approved");
        let external = temp.path().join("external");
        let external_quarantine = external.join("quarantine");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&external).unwrap();
        fs::create_dir(&external_quarantine).unwrap();
        fs::write(&source, b"exact threat bytes").unwrap();
        fs::write(external.join("sentinel"), b"untouched").unwrap();
        let capability = prepare_threat_remediation(&make_test_threat(source.clone()))
            .unwrap()
            .confirm(QuarantineAction::Quarantine)
            .unwrap();
        let canonical_home = home.canonicalize().unwrap();

        let result = capability.execute_in_home_with_hooks(
            &canonical_home,
            |_, _, _| Err(std::io::Error::from_raw_os_error(libc::EXDEV)),
            || {
                fs::rename(home.join(".emerald"), &displaced_emerald).unwrap();
                std::os::unix::fs::symlink(&external, home.join(".emerald")).unwrap();
            },
        );

        assert!(!result.success);
        assert_eq!(fs::read(external.join("sentinel")).unwrap(), b"untouched");
        assert_eq!(fs::read_dir(&external_quarantine).unwrap().count(), 0);
        assert_eq!(
            fs::read_dir(displaced_emerald.join("quarantine"))
                .unwrap()
                .count(),
            0
        );
        assert!(source.exists());
    }

    // ── Security tests ────────────────────────────────────────

    #[test]
    fn test_quarantine_rejects_symlink() {
        let temp_dir = TempDir::new().unwrap();
        let real_file = temp_dir.path().join("real.txt");
        let symlink = temp_dir.path().join("link.txt");
        fs::write(&real_file, "data").unwrap();
        std::os::unix::fs::symlink(&real_file, &symlink).unwrap();

        let threat = make_test_threat(symlink.clone());
        let result = quarantine_threat(&threat);
        assert!(!result.success);
        assert!(result.error_message.as_ref().unwrap().contains("symlink"));

        // Original file must not be affected
        assert!(real_file.exists());
    }
}
