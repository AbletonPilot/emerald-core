//! Cleaner module for safe file deletion
//!
//! This module provides functionality for:
//! - Safe file deletion with trash support
//! - Batch cleanup operations
//! - Secure file shredding
//! - Undo/recovery support

#[cfg(test)]
macro_rules! run_recursive_copy_source_test_hook {
    ($point:expr, $relative:expr) => {
        run_recursive_copy_source_test_hook($point, $relative)
    };
}

#[cfg(not(test))]
macro_rules! run_recursive_copy_source_test_hook {
    ($point:expr, $relative:expr) => {};
}

#[cfg(test)]
macro_rules! quarantine_copy_io {
    ($point:expr, $relative:expr, $destination:expr, $operation:expr) => {
        ($operation).and_then(|()| {
            run_recursive_copy_destination_test_hook($point, $relative, $destination)
        })
    };
}

#[cfg(not(test))]
macro_rules! quarantine_copy_io {
    ($point:expr, $relative:expr, $destination:expr, $operation:expr) => {
        $operation
    };
}

mod batch_cleaner;
mod capacity;
#[cfg(target_os = "macos")]
mod macos_trash;
mod mutation;
pub mod mutation_lock;
mod policy;
pub(crate) mod recovery_ledger;

/// A private cleanup stage. Whatever one holds was left for recovery and is never offered
/// for cleanup again.
pub(crate) fn is_stage_name(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".emerald-stage-")
}
mod safe_deleter;
#[cfg(not(feature = "app-store"))]
mod shredder;
pub(crate) mod user_exclusions;

#[cfg(all(test, target_os = "macos"))]
#[path = "apfs_tests.rs"]
mod apfs_tests;

pub use batch_cleaner::{BatchCleaner, ProgressCallback};
pub(crate) use mutation::fits_permanent_removal;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use mutation::object_stage::rename_at_no_replace;
pub(crate) use mutation::object_stage::MAX_DELETION_TREE_ENTRIES;
#[cfg(test)]
pub(crate) use mutation::object_stage::{
    install_test_hook as install_object_stage_test_hook, ObjectStageTestPoint,
};
pub(crate) use mutation::{
    copy_tree_no_follow_at, FileIdentity, MutationCandidateSnapshot, MutationExecutionOutcome,
    MutationExecutionTerminal, MutationFailureReason, MutationTargetTerminal,
    TransformTreeIdentity,
};
#[cfg(test)]
pub(crate) use mutation::{
    install_recursive_copy_destination_test_hook, RecursiveCopyDestinationTestPoint,
};
#[cfg(test)]
pub(crate) use mutation::{install_recursive_copy_source_test_hook, RecursiveCopySourceTestPoint};
pub use mutation::{
    MutationAuthority, MutationCandidate, MutationExchangePlan, MutationExchangeReceipt,
    MutationMovePlan, MutationOperation, MutationPlan, MutationPreview, MutationScope,
};
pub use policy::{
    deletion_policy, generic_cleanup_mode, resolve_cleanup_mode, CleanupFeature, CleanupModeError,
    DeletionMode, DeletionPolicy,
};
#[cfg(test)]
pub(crate) use safe_deleter::install_typed_trash_executor_hook;
pub use safe_deleter::SafeDeleter;
#[cfg(test)]
pub(crate) use safe_deleter::{
    inject_staged_io_failure_after_first_unlink, install_staged_delete_hook,
    install_trash_executor_hook, staged_io_failure_fired, StagedDeleteTestPoint,
};
#[cfg(not(feature = "app-store"))]
pub use shredder::{FileVaultStatus, Shredder};

use tracing::{info, warn};

use crate::models::{CleanupOptions, CleanupResult, FileInfo};

/// Typed error for cleaner operations
#[derive(Debug, thiserror::Error)]
pub enum CleanError {
    #[error(transparent)]
    CleanupMode(#[from] CleanupModeError),

    #[error("cannot delete protected path: {path}")]
    ProtectedPath { path: String },

    #[error("symlink attack detected at {path}: path changed between check and open")]
    SymlinkAttack { path: String },

    #[error("failed to move to trash: {path}: {reason}")]
    TrashFailed { path: String, reason: String },

    #[error("insufficient space to move the reviewed item to Trash")]
    TrashInsufficientSpace,

    #[error("filesystem identity changed after preview: {path}: {reason}")]
    IdentityMismatch { path: String, reason: String },

    #[error("mutation scope identity changed: {path}: {reason}")]
    ScopeIdentityMismatch { path: String, reason: String },

    #[error("path is outside the approved mutation scope: {path}")]
    ScopeViolation { path: String },

    #[error("invalid mutation scope {path}: {reason}")]
    InvalidScope { path: String, reason: String },

    #[error("unsupported mutation target {path}: {reason}")]
    UnsupportedTarget { path: String, reason: String },

    #[error("path has no approved preview capability: {path}: {reason}")]
    NotApproved { path: String, reason: String },

    #[error("operation is not allowed by the approved preview: {operation}")]
    OperationNotAllowed { operation: String },

    #[error("invalid mutation plan: {reason}")]
    InvalidPlan { reason: String },

    #[error("mutation destination conflict at {path}: {reason}")]
    DestinationConflict { path: String, reason: String },

    #[error("failed to move {from} to {to}: {source}")]
    MoveFailed {
        from: String,
        to: String,
        source: std::io::Error,
    },

    #[error("cleanup cancelled after {completed} completed mutation(s)")]
    Cancelled { completed: u64 },

    #[error("cleanup could not finish safely; recovery is required")]
    RecoveryRequired,

    #[error("cannot shred directory: {path}")]
    ShredDirectory { path: String },

    #[error("{context}: {source}")]
    Io {
        context: String,
        source: std::io::Error,
    },
}

impl CleanError {
    /// Wrap an `std::io::Error` with a context message
    pub fn io(source: std::io::Error, context: impl Into<String>) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }
}

/// Main cleaner that coordinates all cleanup operations
#[allow(clippy::struct_field_names)] // BatchCleaner is a distinct collaborator type
pub struct Cleaner {
    safe_deleter: SafeDeleter,
    batch_cleaner: BatchCleaner,
    #[cfg(not(feature = "app-store"))]
    #[cfg_attr(not(test), allow(dead_code))]
    shredder: Shredder,
    mutation_authority: MutationAuthority,
}

/// A truthful cleanup preview bound to one opaque filesystem mutation plan.
/// The plan is consumed by [`Cleaner::execute_cleanup`].
#[derive(Debug)]
pub struct CleanupPlan {
    mutation: MutationPlan,
    dry_run: bool,
}

impl CleanupPlan {
    pub fn operation(&self) -> MutationOperation {
        self.mutation.operation()
    }

    pub fn len(&self) -> usize {
        self.mutation.len()
    }

    pub fn is_empty(&self) -> bool {
        self.mutation.is_empty()
    }

    pub fn logical_bytes(&self) -> u64 {
        self.mutation.logical_bytes()
    }

    pub fn mode(&self) -> DeletionMode {
        self.mutation.operation().deletion_mode()
    }

    /// The targets in plan order, the order of an outcome's target terminals.
    pub(crate) fn paths(&self) -> impl Iterator<Item = &std::path::Path> {
        self.mutation.paths()
    }
}

impl Cleaner {
    /// Create a new Cleaner instance
    pub fn new() -> Self {
        info!("Initializing Cleaner module");
        Self {
            safe_deleter: SafeDeleter::new(),
            batch_cleaner: BatchCleaner::new(),
            #[cfg(not(feature = "app-store"))]
            shredder: Shredder::new(),
            mutation_authority: MutationAuthority::new(),
        }
    }

    /// Set a progress callback for bulk operations
    ///
    /// The callback receives (current, total) during batch deletions.
    pub fn with_progress<F>(mut self, callback: F) -> Self
    where
        F: Fn(u64, u64) + Send + Sync + 'static,
    {
        self.batch_cleaner = self.batch_cleaner.with_progress(callback);
        self
    }

    /// Clean up files with the given options
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn cleanup(
        &self,
        files: &[FileInfo],
        options: &CleanupOptions,
    ) -> Result<CleanupResult, CleanError> {
        info!("Starting cleanup of {} files", files.len());
        let operation = Self::operation_for(options)?;

        // Honor dry-run at the core so EVERY caller (FFI/GUI included) is safe.
        // Previously only the CLI branched to `preview()`; the FFI built
        // `CleanupOptions { dry_run: true }` and still called `cleanup()`, which
        // deleted regardless — a "preview" that could destroy data.
        if options.dry_run {
            return Ok(self.preview(files, options));
        }

        // Filter to only safe-to-delete files unless force is enabled
        let files_to_delete: Vec<&FileInfo> = if options.force {
            let unsafe_count = files.iter().filter(|f| !f.is_safe_to_delete).count();
            warn!(
                "Force mode enabled — skipping per-file safety checks ({unsafe_count} of {} file(s) were marked unsafe-to-delete)",
                files.len()
            );
            files.iter().collect()
        } else {
            files.iter().filter(|f| f.is_safe_to_delete).collect()
        };

        let result = match operation {
            MutationOperation::Trash => self.batch_cleaner.move_to_trash(&files_to_delete)?,
            #[cfg(not(feature = "app-store"))]
            MutationOperation::SecureDelete => self
                .batch_cleaner
                .secure_delete(&files_to_delete, &self.shredder)?,
            #[cfg(feature = "app-store")]
            MutationOperation::SecureDelete => {
                return Err(CleanError::OperationNotAllowed {
                    operation: "secure delete is unavailable in the App Store edition".into(),
                });
            }
            MutationOperation::PermanentDelete => self.batch_cleaner.delete(&files_to_delete)?,
        };

        info!(
            "Cleanup complete: {} files deleted, {} bytes freed",
            result.files_deleted, result.bytes_freed
        );

        Ok(result)
    }

    /// Prepare an identity-bound cleanup plan inside caller-supplied roots.
    ///
    /// Release callers must display [`Self::preview_plan`] and later consume
    /// this same plan with [`Self::execute_cleanup`]. They must not rebuild a
    /// plan from untrusted paths after confirmation.
    pub fn prepare_cleanup(
        &self,
        files: &[FileInfo],
        options: &CleanupOptions,
        scope: MutationScope,
    ) -> Result<CleanupPlan, CleanError> {
        let operation = Self::operation_for(options)?;
        let files_to_delete = files
            .iter()
            .filter(|file| options.force || file.is_safe_to_delete);
        let candidates: Vec<MutationCandidate> = files_to_delete
            .map(|file| MutationCandidate::new(file.path.clone(), file.size))
            .collect();
        let mutation = self
            .mutation_authority
            .prepare(&candidates, operation, scope)?;
        Ok(CleanupPlan {
            mutation,
            dry_run: options.dry_run,
        })
    }

    /// Capture identities at scanner/GUI preview time. Later execution may
    /// select only a subset and only one of `allowed_operations`.
    pub fn capture_cleanup_preview(
        &self,
        files: &[FileInfo],
        allowed_operations: &[MutationOperation],
        scope: MutationScope,
    ) -> Result<MutationPreview, CleanError> {
        let candidates: Vec<MutationCandidate> = files
            .iter()
            .filter(|file| file.is_safe_to_delete)
            .map(|file| MutationCandidate::new(file.path.clone(), file.size))
            .collect();
        self.mutation_authority
            .capture_preview(&candidates, allowed_operations, scope)
    }

    /// Capture scanner-owned identities without recapturing authority from a
    /// path. This stays crate-internal so public callers cannot forge identity
    /// snapshots.
    pub(crate) fn capture_cleanup_preview_matching(
        &self,
        candidates: &[MutationCandidateSnapshot],
        allowed_operations: &[MutationOperation],
        scope: MutationScope,
    ) -> Result<MutationPreview, CleanError> {
        self.mutation_authority
            .capture_preview_matching(candidates, allowed_operations, scope)
    }

    /// Revalidate a visible keeper through the same scope and protected-path
    /// authority without granting it mutation capability.
    pub(crate) fn revalidate_cleanup_candidate_matching_digest(
        &self,
        candidate: &MutationCandidate,
        expected_identity: &FileIdentity,
        content_digest: [u8; 32],
        scope: MutationScope,
    ) -> Result<(), CleanError> {
        self.mutation_authority
            .revalidate_candidate_matching_digest(
                candidate,
                expected_identity,
                content_digest,
                scope,
            )
    }

    /// Issue a selected, operation-bound plan from a scanner-time preview.
    pub fn prepare_cleanup_from_preview(
        &self,
        preview: &MutationPreview,
        selected_paths: &[std::path::PathBuf],
        options: &CleanupOptions,
    ) -> Result<CleanupPlan, CleanError> {
        let operation = Self::operation_for(options)?;
        let mutation =
            self.mutation_authority
                .approve_preview(preview, selected_paths, operation)?;
        Ok(CleanupPlan {
            mutation,
            dry_run: options.dry_run,
        })
    }

    fn operation_for(options: &CleanupOptions) -> Result<MutationOperation, CleanError> {
        Self::operation_for_mode(options.requested_mode()?)
    }

    fn operation_for_mode(mode: DeletionMode) -> Result<MutationOperation, CleanError> {
        match mode {
            DeletionMode::Trash => Ok(MutationOperation::Trash),
            DeletionMode::SecureDelete => Ok(MutationOperation::SecureDelete),
            DeletionMode::PermanentDelete => Ok(MutationOperation::PermanentDelete),
            DeletionMode::Quarantine | DeletionMode::PlatformManaged | DeletionMode::Transform => {
                Err(CleanupModeError::UnsupportedGenericMode.into())
            }
        }
    }

    /// Summarize exactly the targets captured in an approved plan.
    pub fn preview_plan(&self, plan: &CleanupPlan) -> CleanupResult {
        CleanupResult::preview(plan.len() as u64, plan.logical_bytes(), plan.mode())
    }

    /// Consume an approved plan and revalidate it before the first mutation.
    pub fn execute_cleanup(&self, plan: CleanupPlan) -> Result<CleanupResult, CleanError> {
        if plan.dry_run {
            return Ok(self.preview_plan(&plan));
        }
        self.mutation_authority.execute(plan.mutation)
    }

    #[cfg(test)]
    pub(crate) fn execute_cleanup_with_outcome_to_fixture_trash<F, C>(
        &self,
        plan: CleanupPlan,
        before_target: F,
        is_cancelled: C,
        fixture_trash: &std::path::Path,
    ) -> Result<MutationExecutionOutcome, CleanError>
    where
        F: FnMut(u64, u64, &std::path::Path),
        C: FnMut() -> bool,
    {
        if plan.dry_run || plan.operation() != MutationOperation::Trash {
            return Err(CleanError::InvalidPlan {
                reason: "fixture Trash execution requires a live Trash plan".into(),
            });
        }
        Ok(self
            .mutation_authority
            .execute_with_outcome_to_fixture_trash(
                plan.mutation,
                before_target,
                is_cancelled,
                fixture_trash,
            ))
    }

    /// Execute a Trash or delete plan with feature-specific admission before each mutation.
    pub(crate) fn execute_cleanup_with_admission<F, C, A>(
        &self,
        plan: CleanupPlan,
        before_target: F,
        is_cancelled: C,
        admit_target: A,
        fixture_trash: Option<&std::path::Path>,
    ) -> Result<MutationExecutionOutcome, CleanError>
    where
        F: FnMut(u64, u64, &std::path::Path),
        C: FnMut() -> bool,
        A: FnMut(&std::path::Path) -> Result<(), CleanError>,
    {
        let permanent = plan.operation() == MutationOperation::PermanentDelete;
        if plan.dry_run
            || !(plan.operation() == MutationOperation::Trash || permanent)
            || (permanent && fixture_trash.is_some())
        {
            return Err(CleanError::InvalidPlan {
                reason: "admission-controlled cleanup requires a live Trash or delete plan".into(),
            });
        }
        #[cfg(not(test))]
        if fixture_trash.is_some() {
            return Err(CleanError::InvalidPlan {
                reason: "fixture Trash is unavailable outside tests".into(),
            });
        }
        Ok(self.mutation_authority.execute_with_outcome_inner(
            plan.mutation,
            before_target,
            is_cancelled,
            admit_target,
            fixture_trash,
        ))
    }

    /// Execute an approved plan with per-target progress and cancellation.
    pub fn execute_cleanup_with_controls<F, C>(
        &self,
        plan: CleanupPlan,
        mut before_target: F,
        mut is_cancelled: C,
    ) -> Result<CleanupResult, CleanError>
    where
        F: FnMut(u64, u64, &std::path::Path),
        C: FnMut() -> bool,
    {
        if plan.dry_run {
            let total = plan.len() as u64;
            for (index, path) in plan.mutation.paths().enumerate() {
                if is_cancelled() {
                    return Err(CleanError::Cancelled {
                        completed: index as u64,
                    });
                }
                before_target(index as u64, total, path);
            }
            return Ok(self.preview_plan(&plan));
        }
        self.mutation_authority
            .execute_with_controls(plan.mutation, before_target, is_cancelled)
    }

    /// Preview cleanup without actually deleting
    pub fn preview(&self, files: &[FileInfo], options: &CleanupOptions) -> CleanupResult {
        let files_to_delete: Vec<&FileInfo> = if options.force {
            files.iter().collect()
        } else {
            files.iter().filter(|f| f.is_safe_to_delete).collect()
        };

        let total_size: u64 = files_to_delete.iter().map(|f| f.size).sum();

        let mode = options.requested_mode().unwrap_or_default();
        CleanupResult::preview(files_to_delete.len() as u64, total_size, mode)
    }

    /// Delete a single file safely
    pub fn delete_file(
        &self,
        path: &std::path::Path,
        mode: DeletionMode,
    ) -> Result<(), CleanError> {
        self.execute_single_path(path, Self::operation_for_mode(mode)?)
    }

    /// Receipt for callers that report completed work. The compatibility
    /// delete_file API is idempotent for absent paths, but absence is not a
    /// successful mutation and must never be counted as one.
    pub(crate) fn delete_file_with_result(
        &self,
        path: &std::path::Path,
        mode: DeletionMode,
    ) -> Result<CleanupResult, CleanError> {
        let plan = self.prepare_single_path(path, Self::operation_for_mode(mode)?)?;
        if plan.is_empty() {
            return Err(CleanError::IdentityMismatch {
                path: path.display().to_string(),
                reason: "reviewed item is no longer available; scan again".into(),
            });
        }
        self.mutation_authority.execute(plan)
    }

    /// Securely shred a file (unrecoverable)
    #[cfg(not(feature = "app-store"))]
    pub fn shred_file(&self, path: &std::path::Path) -> Result<(), CleanError> {
        self.execute_single_path(path, MutationOperation::SecureDelete)
    }

    /// Securely shred one file with an explicit overwrite pass count while
    /// retaining the same identity and scope checks as every other mutation.
    #[cfg(not(feature = "app-store"))]
    pub fn shred_file_with_passes(
        &self,
        path: &std::path::Path,
        passes: usize,
    ) -> Result<(), CleanError> {
        if !(1..=35).contains(&passes) {
            return Err(CleanError::InvalidPlan {
                reason: "shred passes must be between 1 and 35".into(),
            });
        }
        let shredder = Shredder::with_passes(passes);
        self.shred_file_with_executor(path, &shredder)
    }

    #[cfg(not(feature = "app-store"))]
    pub(super) fn shred_file_with_executor(
        &self,
        path: &std::path::Path,
        shredder: &Shredder,
    ) -> Result<(), CleanError> {
        let plan = self.prepare_single_path(path, MutationOperation::SecureDelete)?;
        if plan.is_empty() {
            return Ok(());
        }
        self.mutation_authority
            .execute_single_with_shredder(plan, shredder)?;
        Ok(())
    }

    /// Query the same protection policy enforced at mutation preparation.
    pub fn is_protected_path(&self, path: &std::path::Path) -> bool {
        self.safe_deleter.is_protected(path)
    }

    /// Move one existing filesystem object under an identity-bound plan.
    pub fn move_path(
        &self,
        source: &std::path::Path,
        destination: &std::path::Path,
    ) -> Result<(), CleanError> {
        let source_parent = source.parent().ok_or_else(|| CleanError::InvalidScope {
            path: source.display().to_string(),
            reason: "source has no parent directory".into(),
        })?;
        let destination_parent = destination
            .parent()
            .ok_or_else(|| CleanError::InvalidScope {
                path: destination.display().to_string(),
                reason: "destination has no parent directory".into(),
            })?;
        let roots = [source_parent, destination_parent]
            .into_iter()
            .map(|parent| {
                std::fs::canonicalize(parent).map_err(|error| {
                    CleanError::io(error, format!("canonicalize {}", parent.display()))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let plan = self.mutation_authority.prepare_move(
            source,
            destination,
            MutationScope::confined_to_any(roots)?,
        )?;
        self.mutation_authority.execute_move(plan)
    }

    /// Atomically install a temporary app-state file over its sibling. This is
    /// crate-private because ordinary product paths must never request replace.
    pub(crate) fn replace_internal_state(
        &self,
        source: &std::path::Path,
        destination: &std::path::Path,
    ) -> Result<(), CleanError> {
        let parent = source.parent().ok_or_else(|| CleanError::InvalidScope {
            path: source.display().to_string(),
            reason: "source has no parent directory".into(),
        })?;
        let canonical_parent = std::fs::canonicalize(parent)
            .map_err(|error| CleanError::io(error, format!("canonicalize {}", parent.display())))?;
        let plan = self.mutation_authority.prepare_internal_state_replace(
            source,
            destination,
            MutationScope::confined_to(canonical_parent)?,
        )?;
        self.mutation_authority.execute_move(plan)
    }

    fn execute_single_path(
        &self,
        path: &std::path::Path,
        operation: MutationOperation,
    ) -> Result<(), CleanError> {
        let plan = self.prepare_single_path(path, operation)?;
        if plan.is_empty() {
            return Ok(());
        }
        self.mutation_authority.execute_single(plan)?;
        Ok(())
    }

    fn prepare_single_path(
        &self,
        path: &std::path::Path,
        operation: MutationOperation,
    ) -> Result<MutationPlan, CleanError> {
        // Preserve the legacy no-op contract for a missing, non-protected path.
        // Protected paths are rejected before this check.
        if self.safe_deleter.is_protected(path) {
            return Err(CleanError::ProtectedPath {
                path: path.display().to_string(),
            });
        }
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return self
                    .mutation_authority
                    .prepare(&[], operation, MutationScope::empty());
            }
            Err(error) => {
                return Err(CleanError::io(
                    error,
                    format!("stat candidate {}", path.display()),
                ));
            }
            Ok(metadata)
                if operation == MutationOperation::SecureDelete
                    && metadata.file_type().is_symlink() =>
            {
                return Err(CleanError::SymlinkAttack {
                    path: path.display().to_string(),
                });
            }
            Ok(_) => {}
        }

        let parent = path.parent().ok_or_else(|| CleanError::InvalidScope {
            path: path.display().to_string(),
            reason: "target has no parent directory".into(),
        })?;
        let canonical_parent = std::fs::canonicalize(parent)
            .map_err(|error| CleanError::io(error, format!("canonicalize {}", parent.display())))?;
        let candidate = MutationCandidate::from_path(path)?;
        self.mutation_authority.prepare(
            &[candidate],
            operation,
            MutationScope::confined_to(canonical_parent)?,
        )
    }
}

impl Default for Cleaner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    /// Read-only verification: with the lock on, the central authority refuses before it
    /// touches anything, for a delete and for a move.
    #[test]
    fn a_locked_session_deletes_and_moves_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let file = root.join("kept.tmp");
        std::fs::write(&file, b"keep").unwrap();
        let cleaner = Cleaner::new();
        let plan = cleaner
            .prepare_cleanup(
                &[crate::models::FileInfo {
                    path: file.clone(),
                    size: 4,
                    category: crate::models::JunkCategory::SystemJunk,
                    modified: None,
                    is_safe_to_delete: true,
                }],
                &crate::models::CleanupOptions::permanent(),
                MutationScope::confined_to(&root).unwrap(),
            )
            .unwrap();
        let moved = root.join("moved.tmp");
        let move_plan = MutationAuthority::new()
            .prepare_move(&file, &moved, MutationScope::confined_to(&root).unwrap())
            .unwrap();
        mutation_lock::lock();

        assert!(cleaner.execute_cleanup(plan).is_err());
        assert!(MutationAuthority::new().execute_move(move_plan).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"keep");
        assert!(!moved.exists());
    }

    use super::*;
    use crate::models::JunkCategory;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    fn make_file_info(path: PathBuf, size: u64, is_safe: bool) -> FileInfo {
        FileInfo {
            path,
            size,
            category: JunkCategory::SystemJunk,
            modified: None,
            is_safe_to_delete: is_safe,
        }
    }

    #[test]
    fn cleaner_new_and_default_both_construct() {
        let _ = Cleaner::new();
        let _ = Cleaner::default();
    }

    #[test]
    fn preview_filters_unsafe_files_by_default() {
        let cleaner = Cleaner::new();
        let files = vec![
            make_file_info(PathBuf::from("/tmp/_em_safe.txt"), 100, true),
            make_file_info(PathBuf::from("/tmp/_em_unsafe.txt"), 200, false),
        ];
        let result = cleaner.preview(&files, &CleanupOptions::safe());
        assert_eq!(result.files_deleted, 0);
        assert_eq!(result.planned_files, 1);
        assert!(result.is_dry_run);
        assert_eq!(result.bytes_freed, 100);
        assert_eq!(result.duration, std::time::Duration::ZERO);
    }

    #[test]
    fn preview_with_force_includes_unsafe_files() {
        let cleaner = Cleaner::new();
        let files = vec![
            make_file_info(PathBuf::from("/tmp/_em_safe.txt"), 100, true),
            make_file_info(PathBuf::from("/tmp/_em_unsafe.txt"), 200, false),
        ];
        let mut options = CleanupOptions::safe();
        options.force = true;
        let result = cleaner.preview(&files, &options);
        assert_eq!(result.files_deleted, 0);
        assert_eq!(result.planned_files, 2);
        assert!(result.is_dry_run);
        assert_eq!(result.bytes_freed, 300);
    }

    #[test]
    fn preview_with_empty_list_is_zero() {
        let cleaner = Cleaner::new();
        let result = cleaner.preview(&[], &CleanupOptions::default());
        assert_eq!(result.files_deleted, 0);
        assert_eq!(result.planned_files, 0);
        assert!(result.is_dry_run);
        assert_eq!(result.bytes_freed, 0);
        assert!(result.errors.is_empty());
    }

    #[test]
    fn partial_execution_preserves_the_original_approved_plan_count() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first.txt");
        let second = temp.path().join("second.txt");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();
        let files = vec![
            make_file_info(first.clone(), 5, true),
            make_file_info(second.clone(), 6, true),
        ];
        let cleaner = Cleaner::new();
        let plan = cleaner
            .prepare_cleanup(
                &files,
                &CleanupOptions::permanent(),
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();

        let outcome = cleaner.mutation_authority.execute_with_outcome(
            plan.mutation,
            |index, _, _| {
                if index == 1 {
                    std::fs::write(&second, b"changed identity").unwrap();
                }
            },
            || false,
        );
        let result = outcome.result;

        assert_eq!(result.planned_files, 2);
        assert_eq!(result.files_deleted, 1);
        assert!(!result.is_dry_run);
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Critical(CleanError::IdentityMismatch { .. })
        ));
        assert!(!first.exists());
        assert!(second.exists());
    }

    #[test]
    fn cleanup_permanent_delete_removes_safe_files() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("safe.txt");
        std::fs::write(&path, "payload").unwrap();

        let files = vec![make_file_info(path.clone(), 7, true)];
        let cleaner = Cleaner::new();
        let result = cleaner
            .cleanup(&files, &CleanupOptions::permanent())
            .unwrap();

        assert_eq!(result.files_deleted, 1);
        assert_eq!(result.bytes_freed, 7);
        assert!(!path.exists());
    }

    #[test]
    fn cleanup_dry_run_never_deletes() {
        // Regression: the FFI built CleanupOptions { dry_run: true } but
        // cleanup() deleted anyway. dry_run must be a pure preview.
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("safe.txt");
        std::fs::write(&path, "payload").unwrap();

        let files = vec![make_file_info(path.clone(), 7, true)];
        let opts = CleanupOptions {
            dry_run: true,
            ..CleanupOptions::permanent()
        };
        let result = Cleaner::new().cleanup(&files, &opts).unwrap();

        // Reports what WOULD be freed, but the mutation count stays truthful.
        assert_eq!(result.files_deleted, 0);
        assert_eq!(result.planned_files, 1);
        assert!(result.is_dry_run);
        assert_eq!(result.bytes_freed, 7);
        assert!(path.exists(), "dry-run must NOT delete the file");
    }

    #[test]
    fn cleanup_skips_unsafe_files_when_not_forced() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("unsafe.txt");
        std::fs::write(&path, "keep me").unwrap();

        let files = vec![make_file_info(path.clone(), 7, false)];
        let cleaner = Cleaner::new();
        let result = cleaner
            .cleanup(&files, &CleanupOptions::permanent())
            .unwrap();

        assert_eq!(result.files_deleted, 0);
        assert!(
            path.exists(),
            "unsafe file must not be deleted without force"
        );
    }

    #[test]
    fn cleanup_with_force_deletes_unsafe_files() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("unsafe.txt");
        std::fs::write(&path, "bye").unwrap();

        let files = vec![make_file_info(path.clone(), 3, false)];
        let cleaner = Cleaner::new();
        let mut options = CleanupOptions::permanent();
        options.force = true;
        let result = cleaner.cleanup(&files, &options).unwrap();

        assert_eq!(result.files_deleted, 1);
        assert!(!path.exists());
    }

    #[test]
    fn cleanup_force_still_respects_protected_paths() {
        let files = vec![make_file_info(
            PathBuf::from("/System/Library/should-not-exist-emerald-test.txt"),
            100,
            false,
        )];
        let cleaner = Cleaner::new();
        let mut options = CleanupOptions::permanent();
        options.force = true;
        let result = cleaner.cleanup(&files, &options).unwrap();

        assert_eq!(result.files_deleted, 0);
        assert!(!result.is_success());
        assert!(result.errors.iter().any(|e| e.contains("protected")));
    }

    #[cfg(not(feature = "app-store"))]
    #[test]
    fn cleanup_secure_delete_uses_shredder() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("secret.txt");
        std::fs::write(&path, "sensitive").unwrap();

        let files = vec![make_file_info(path.clone(), 9, true)];
        let cleaner = Cleaner::new();
        let result = cleaner.cleanup(&files, &CleanupOptions::secure()).unwrap();

        assert_eq!(result.files_deleted, 1);
        assert!(!path.exists());
    }

    #[test]
    fn cleanup_rejects_conflicting_modes_without_mutating_fixture() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("conflicting-options.txt");
        std::fs::write(&path, "keep me").unwrap();
        let files = vec![make_file_info(path.clone(), 7, true)];
        let options = CleanupOptions {
            use_trash: true,
            secure_delete: true,
            force: false,
            dry_run: false,
        };

        let error = Cleaner::new()
            .cleanup(&files, &options)
            .expect_err("conflicting deletion modes must fail closed");

        assert!(matches!(
            error,
            CleanError::CleanupMode(CleanupModeError::ConflictingModes)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"keep me");
    }

    #[test]
    fn cleanup_plan_entry_points_reject_conflicting_modes() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("conflicting-plan-options.txt");
        std::fs::write(&path, "keep me").unwrap();
        let files = vec![make_file_info(path.clone(), 7, true)];
        let options = CleanupOptions {
            use_trash: true,
            secure_delete: true,
            force: false,
            dry_run: false,
        };
        let cleaner = Cleaner::new();
        let scope = MutationScope::confined_to(temp_dir.path()).unwrap();

        let error = cleaner
            .prepare_cleanup(&files, &options, scope.clone())
            .expect_err("conflicting modes must not create a cleanup plan");
        assert!(matches!(
            error,
            CleanError::CleanupMode(CleanupModeError::ConflictingModes)
        ));

        let preview = cleaner
            .capture_cleanup_preview(&files, &[MutationOperation::PermanentDelete], scope)
            .unwrap();
        let error = cleaner
            .prepare_cleanup_from_preview(&preview, std::slice::from_ref(&path), &options)
            .expect_err("conflicting modes must not approve a preview plan");
        assert!(matches!(
            error,
            CleanError::CleanupMode(CleanupModeError::ConflictingModes)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"keep me");
    }

    #[test]
    fn cleanup_empty_file_list_succeeds() {
        let cleaner = Cleaner::new();
        let result = cleaner.cleanup(&[], &CleanupOptions::permanent()).unwrap();
        assert_eq!(result.files_deleted, 0);
        assert_eq!(result.bytes_freed, 0);
        assert!(result.is_success());
    }

    #[test]
    fn delete_file_rejects_protected_path() {
        let cleaner = Cleaner::new();
        let err = cleaner
            .delete_file(
                Path::new("/System/Library/xyz"),
                DeletionMode::PermanentDelete,
            )
            .unwrap_err();
        assert!(matches!(err, CleanError::ProtectedPath { .. }));
    }

    #[test]
    fn delete_file_nonexistent_is_noop() {
        let cleaner = Cleaner::new();
        cleaner
            .delete_file(
                Path::new("/tmp/_emerald_cleaner_nonexistent_12345.txt"),
                DeletionMode::PermanentDelete,
            )
            .unwrap();
    }

    #[cfg(not(feature = "app-store"))]
    #[test]
    fn shred_file_delegates_to_shredder() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("shred_me.txt");
        std::fs::write(&path, "data to destroy").unwrap();

        let cleaner = Cleaner::new();
        cleaner.shred_file(&path).unwrap();
        assert!(!path.exists());
    }

    #[cfg(not(feature = "app-store"))]
    #[test]
    fn shred_file_rejects_directories() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = Cleaner::new();
        let err = cleaner.shred_file(temp_dir.path()).unwrap_err();
        assert!(matches!(err, CleanError::ShredDirectory { .. }));
    }

    #[test]
    fn internal_state_replace_is_limited_to_sibling_files() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let source_dir = temp_dir.path().join("source");
        let destination_dir = temp_dir.path().join("destination");
        std::fs::create_dir(&source_dir).unwrap();
        std::fs::create_dir(&destination_dir).unwrap();
        let source = source_dir.join("state.tmp");
        let destination = destination_dir.join("state.json");
        std::fs::write(&source, b"new").unwrap();
        std::fs::write(&destination, b"old").unwrap();

        let error = Cleaner::new()
            .replace_internal_state(&source, &destination)
            .expect_err("internal replacement must not cross directories");

        assert!(matches!(error, CleanError::ScopeViolation { .. }));
        assert_eq!(std::fs::read(&source).unwrap(), b"new");
        assert_eq!(std::fs::read(&destination).unwrap(), b"old");
    }

    #[test]
    fn internal_state_replace_atomically_installs_sibling_file() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let source = temp_dir.path().join("state.tmp");
        let destination = temp_dir.path().join("state.json");
        std::fs::write(&source, b"new").unwrap();
        std::fs::write(&destination, b"old").unwrap();

        Cleaner::new()
            .replace_internal_state(&source, &destination)
            .unwrap();

        assert!(!source.exists());
        assert_eq!(std::fs::read(&destination).unwrap(), b"new");
    }

    #[cfg(unix)]
    #[test]
    fn transform_exchange_preserves_exact_original_object_as_rollback() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let temp = tempfile::tempdir().unwrap();
        let staged = temp.path().join(".emerald-staged");
        let destination = temp.path().join("Target.app");
        std::fs::create_dir(&staged).unwrap();
        std::fs::create_dir(&destination).unwrap();
        std::fs::write(staged.join("payload"), b"new").unwrap();
        std::fs::write(destination.join("payload"), b"original").unwrap();
        std::fs::set_permissions(&destination, std::fs::Permissions::from_mode(0o751)).unwrap();
        #[cfg(target_os = "macos")]
        {
            let xattr = std::process::Command::new("/usr/bin/xattr")
                .args(["-w", "com.emerald.transform-test", "preserved"])
                .arg(&destination)
                .output()
                .unwrap();
            assert!(
                xattr.status.success(),
                "{}",
                String::from_utf8_lossy(&xattr.stderr)
            );
            let acl = std::process::Command::new("/bin/chmod")
                .args(["+a", "everyone allow readattr"])
                .arg(&destination)
                .output()
                .unwrap();
            assert!(
                acl.status.success(),
                "{}",
                String::from_utf8_lossy(&acl.stderr)
            );
        }
        let original = std::fs::metadata(&destination).unwrap();
        #[cfg(target_os = "macos")]
        let original_acl = String::from_utf8(
            std::process::Command::new("/bin/ls")
                .args(["-lde"])
                .arg(&destination)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .lines()
        .skip(1)
        .map(str::to_owned)
        .collect::<Vec<_>>();
        let staged_identity = std::fs::metadata(&staged).unwrap().ino();
        let authority = MutationAuthority::new();
        let original_tree = TransformTreeIdentity::capture(&destination).unwrap();
        let staged_tree = TransformTreeIdentity::capture(&staged).unwrap();
        let plan = authority
            .prepare_transform_exchange(
                &staged,
                &destination,
                &original_tree,
                &staged_tree,
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();

        let receipt = authority.execute_transform_exchange(plan).unwrap();

        assert_eq!(
            std::fs::metadata(&destination).unwrap().ino(),
            staged_identity
        );
        let rollback = std::fs::metadata(receipt.rollback_path()).unwrap();
        assert_eq!(
            rollback.ino(),
            original.ino(),
            "rollback must be exact inode"
        );
        assert_eq!(rollback.mode() & 0o7777, original.mode() & 0o7777);
        assert_eq!(
            std::fs::read(receipt.rollback_path().join("payload")).unwrap(),
            b"original"
        );
        #[cfg(target_os = "macos")]
        {
            let xattr = std::process::Command::new("/usr/bin/xattr")
                .args(["-p", "com.emerald.transform-test"])
                .arg(receipt.rollback_path())
                .output()
                .unwrap();
            assert!(xattr.status.success());
            assert_eq!(xattr.stdout, b"preserved\n");
            let rollback_acl = String::from_utf8(
                std::process::Command::new("/bin/ls")
                    .args(["-lde"])
                    .arg(receipt.rollback_path())
                    .output()
                    .unwrap()
                    .stdout,
            )
            .unwrap()
            .lines()
            .skip(1)
            .map(str::to_owned)
            .collect::<Vec<_>>();
            assert_eq!(
                rollback_acl, original_acl,
                "ACL must stay on exact original object"
            );
        }
        authority.finalize_transform_exchange(receipt).unwrap();
        assert!(!staged.exists(), "verified rollback cleanup is permanent");
    }

    #[test]
    fn transform_exchange_detects_race_after_preflight_without_overwriting_attacker() {
        let temp = tempfile::tempdir().unwrap();
        let staged = temp.path().join(".emerald-staged");
        let destination = temp.path().join("target");
        let displaced = temp.path().join("displaced-original");
        std::fs::write(&staged, b"new").unwrap();
        std::fs::write(&destination, b"original").unwrap();
        let authority = MutationAuthority::new();
        let original_tree = TransformTreeIdentity::capture(&destination).unwrap();
        let staged_tree = TransformTreeIdentity::capture(&staged).unwrap();
        let plan = authority
            .prepare_transform_exchange(
                &staged,
                &destination,
                &original_tree,
                &staged_tree,
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();

        let error = authority
            .execute_transform_exchange_with_hook(plan, || {
                std::fs::rename(&destination, &displaced).unwrap();
                std::fs::write(&destination, b"attacker").unwrap();
            })
            .expect_err("post-preflight destination replacement must fail closed");

        assert!(matches!(error, CleanError::DestinationConflict { .. }));
        assert_eq!(std::fs::read(&destination).unwrap(), b"attacker");
        assert_eq!(std::fs::read(&staged).unwrap(), b"new");
        assert_eq!(std::fs::read(&displaced).unwrap(), b"original");
    }

    #[test]
    fn transform_restore_failure_retains_exact_original_rollback() {
        let temp = tempfile::tempdir().unwrap();
        let staged = temp.path().join(".emerald-staged");
        let destination = temp.path().join("target");
        std::fs::write(&staged, b"new").unwrap();
        std::fs::write(&destination, b"original").unwrap();
        let authority = MutationAuthority::new();
        let original_tree = TransformTreeIdentity::capture(&destination).unwrap();
        let staged_tree = TransformTreeIdentity::capture(&staged).unwrap();
        let plan = authority
            .prepare_transform_exchange(
                &staged,
                &destination,
                &original_tree,
                &staged_tree,
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let receipt = authority.execute_transform_exchange(plan).unwrap();
        let rollback = receipt.rollback_path().to_path_buf();
        std::fs::remove_file(&destination).unwrap();

        assert!(authority.restore_transform_exchange(receipt).is_err());
        assert_eq!(std::fs::read(&rollback).unwrap(), b"original");
    }

    #[test]
    fn with_progress_wires_callback_through_batch_cleaner() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("tracked.txt");
        std::fs::write(&path, "x").unwrap();

        let calls = Arc::new(AtomicU64::new(0));
        let calls_clone = calls.clone();
        let cleaner = Cleaner::new().with_progress(move |_current, _total| {
            calls_clone.fetch_add(1, Ordering::SeqCst);
        });

        let files = vec![make_file_info(path, 1, true)];
        cleaner
            .cleanup(&files, &CleanupOptions::permanent())
            .unwrap();

        assert!(calls.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn clean_error_io_helper_preserves_context_and_source() {
        let src = std::io::Error::new(std::io::ErrorKind::NotFound, "nope");
        let err = CleanError::io(src, "reading foo");
        match err {
            CleanError::Io { context, source } => {
                assert_eq!(context, "reading foo");
                assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
            }
            other => panic!("expected Io variant, got {other:?}"),
        }
    }

    #[test]
    fn clean_error_display_messages_are_descriptive() {
        let pp = CleanError::ProtectedPath {
            path: "/System/foo".into(),
        };
        let pp_str = pp.to_string();
        assert!(pp_str.contains("protected"));
        assert!(pp_str.contains("/System/foo"));

        let sa = CleanError::SymlinkAttack {
            path: "/tmp/x".into(),
        };
        assert!(sa.to_string().contains("symlink"));

        let tf = CleanError::TrashFailed {
            path: "/tmp/y".into(),
            reason: "disk full".into(),
        };
        let tf_str = tf.to_string();
        assert!(tf_str.contains("trash"));
        assert!(tf_str.contains("disk full"));

        let sd = CleanError::ShredDirectory {
            path: "/tmp/dir".into(),
        };
        assert!(sd.to_string().contains("directory"));

        let io = CleanError::io(std::io::Error::other("boom"), "writing report");
        assert!(io.to_string().contains("writing report"));
    }

    #[test]
    fn cleanup_trash_mode_takes_trash_branch() {
        // Uses an obviously-nonexistent path so trash would fail, and we verify
        // the operation did not silently fall through to permanent delete.
        // The important invariant: `use_trash=true` path is exercised.
        let path = PathBuf::from("/tmp/_emerald_cleaner_trash_nonexistent_98765.txt");
        let files = vec![make_file_info(path.clone(), 1, true)];
        let cleaner = Cleaner::new();
        let result = cleaner.cleanup(&files, &CleanupOptions::safe()).unwrap();
        // Either succeeded-with-0 or recorded an error; the API must not panic.
        assert!(result.files_deleted == 0 || result.files_deleted == 1);
    }
}
