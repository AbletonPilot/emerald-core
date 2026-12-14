//! Cleanup-related data types

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::cleaner::{CleanupModeError, DeletionMode};

/// Result of a cleanup operation
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleanupResult {
    /// Number of files actually mutated. Always zero for a preview.
    pub files_deleted: u64,
    /// Number of files bound to the plan, whether previewed or executed.
    #[serde(default)]
    pub planned_files: u64,
    /// True when this result describes a non-mutating preview.
    #[serde(default)]
    pub is_dry_run: bool,
    /// Deprecated compatibility alias for the logical bytes represented by a
    /// successful operation (or by a preview).
    pub bytes_freed: u64,
    /// Logical bytes permanently removed by the completed operation.
    #[serde(default)]
    pub logical_bytes_removed: u64,
    /// Best-effort increase in available capacity across affected volumes.
    #[serde(default)]
    pub available_capacity_delta: Option<u64>,
    /// Logical bytes moved to Trash and ready for later reclamation.
    #[serde(default)]
    pub bytes_ready_to_reclaim: u64,
    /// Deletion mode actually executed, or bound to a preview.
    #[serde(default)]
    pub mode: DeletionMode,
    /// Errors encountered during cleanup
    pub errors: Vec<String>,
    /// Time taken for cleanup
    #[serde(with = "super::duration_serde")]
    pub duration: Duration,
}

impl CleanupResult {
    pub(crate) fn preview(files: u64, logical_bytes: u64, mode: DeletionMode) -> Self {
        Self {
            files_deleted: 0,
            planned_files: files,
            is_dry_run: true,
            bytes_freed: logical_bytes,
            logical_bytes_removed: 0,
            available_capacity_delta: None,
            bytes_ready_to_reclaim: 0,
            mode,
            errors: Vec::new(),
            duration: Duration::ZERO,
        }
    }

    pub(crate) fn completed(
        files_deleted: u64,
        logical_bytes: u64,
        available_capacity_delta: Option<u64>,
        mode: DeletionMode,
        errors: Vec<String>,
        duration: Duration,
    ) -> Self {
        Self::completed_from_plan(
            files_deleted,
            files_deleted,
            logical_bytes,
            available_capacity_delta,
            mode,
            errors,
            duration,
        )
    }

    pub(crate) fn completed_from_plan(
        planned_files: u64,
        files_deleted: u64,
        logical_bytes: u64,
        available_capacity_delta: Option<u64>,
        mode: DeletionMode,
        errors: Vec<String>,
        duration: Duration,
    ) -> Self {
        let (logical_bytes_removed, bytes_ready_to_reclaim) = match mode {
            DeletionMode::Trash => (0, logical_bytes),
            DeletionMode::PermanentDelete | DeletionMode::SecureDelete => (logical_bytes, 0),
            DeletionMode::Quarantine | DeletionMode::PlatformManaged | DeletionMode::Transform => {
                (0, 0)
            }
        };
        Self {
            files_deleted,
            planned_files,
            is_dry_run: false,
            bytes_freed: logical_bytes,
            logical_bytes_removed,
            available_capacity_delta,
            bytes_ready_to_reclaim,
            mode,
            errors,
            duration,
        }
    }

    /// Get human-readable freed space
    pub fn human_readable_freed(&self) -> String {
        bytesize::ByteSize(self.bytes_freed).to_string()
    }

    /// Check if cleanup was successful (no errors)
    pub fn is_success(&self) -> bool {
        self.errors.is_empty()
    }

    /// Get error count
    pub fn error_count(&self) -> usize {
        self.errors.len()
    }
}

/// Options for cleanup operations
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CleanupOptions {
    /// Move files to trash instead of permanent delete
    pub use_trash: bool,
    /// Use secure deletion (overwrite before delete)
    pub secure_delete: bool,
    /// Force deletion even for non-safe files
    pub force: bool,
    /// Dry run (don't actually delete)
    pub dry_run: bool,
}

impl Default for CleanupOptions {
    fn default() -> Self {
        Self {
            use_trash: true, // Legacy default: request recoverable Trash cleanup
            secure_delete: false,
            force: false,
            dry_run: false,
        }
    }
}

impl CleanupOptions {
    /// Create compatibility options for one generic deletion mode.
    pub fn for_mode(mode: DeletionMode) -> Result<Self, CleanupModeError> {
        match mode {
            DeletionMode::Trash => Ok(Self::safe()),
            DeletionMode::PermanentDelete => Ok(Self::permanent()),
            DeletionMode::SecureDelete => Ok(Self::secure()),
            DeletionMode::Quarantine | DeletionMode::PlatformManaged | DeletionMode::Transform => {
                Err(CleanupModeError::UnsupportedGenericMode)
            }
        }
    }
    /// Create options that request recoverable Trash cleanup.
    pub fn safe() -> Self {
        Self {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        }
    }

    /// Create options for permanent deletion
    pub fn permanent() -> Self {
        Self {
            use_trash: false,
            secure_delete: false,
            force: false,
            dry_run: false,
        }
    }

    /// Create options for secure deletion
    pub fn secure() -> Self {
        Self {
            use_trash: false,
            secure_delete: true,
            force: false,
            dry_run: false,
        }
    }

    /// Create options for dry run (preview only)
    pub fn preview() -> Self {
        Self {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: true,
        }
    }

    /// Convert legacy boolean options into one unambiguous requested mode.
    ///
    /// A feature policy must separately approve the returned mode before any
    /// mutation occurs.
    pub fn requested_mode(&self) -> Result<DeletionMode, CleanupModeError> {
        match (self.use_trash, self.secure_delete) {
            (true, false) => Ok(DeletionMode::Trash),
            (false, false) => Ok(DeletionMode::PermanentDelete),
            (false, true) => Ok(DeletionMode::SecureDelete),
            (true, true) => Err(CleanupModeError::ConflictingModes),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cleanup_result_human_readable_freed() {
        let result = CleanupResult::completed(
            5,
            1_073_741_824,
            None,
            DeletionMode::PermanentDelete,
            vec![],
            Duration::from_secs(2),
        );
        let readable = result.human_readable_freed();
        assert!(readable.contains('1'), "Expected '1' in '{readable}'");
    }

    #[test]
    fn preview_separates_planned_files_from_actual_mutations() {
        for mode in [DeletionMode::PermanentDelete, DeletionMode::Trash] {
            let result = CleanupResult::preview(3, 42, mode);
            assert_eq!(result.files_deleted, 0);
            assert_eq!(result.planned_files, 3);
            assert!(result.is_dry_run);
        }
    }

    #[test]
    fn test_cleanup_result_is_success() {
        let success = CleanupResult::completed(
            3,
            1000,
            None,
            DeletionMode::PermanentDelete,
            vec![],
            Duration::from_millis(100),
        );
        assert!(success.is_success());
        assert_eq!(success.error_count(), 0);

        let failure = CleanupResult::completed(
            2,
            500,
            None,
            DeletionMode::PermanentDelete,
            vec!["file locked".into(), "permission denied".into()],
            Duration::from_millis(200),
        );
        assert!(!failure.is_success());
        assert_eq!(failure.error_count(), 2);
    }

    #[test]
    fn test_cleanup_options_defaults() {
        let opts = CleanupOptions::default();
        assert!(opts.use_trash);
        assert!(!opts.secure_delete);
        assert!(!opts.force);
        assert!(!opts.dry_run);
    }

    #[test]
    fn test_cleanup_options_presets() {
        let safe = CleanupOptions::safe();
        assert!(safe.use_trash);
        assert!(!safe.secure_delete);

        let permanent = CleanupOptions::permanent();
        assert!(!permanent.use_trash);
        assert!(!permanent.secure_delete);

        let secure = CleanupOptions::secure();
        assert!(!secure.use_trash);
        assert!(secure.secure_delete);

        let preview = CleanupOptions::preview();
        assert!(preview.use_trash);
        assert!(preview.dry_run);
    }

    #[test]
    fn cleanup_options_reject_conflicting_trash_and_secure_flags() {
        let cases = [
            (false, false, Ok(DeletionMode::PermanentDelete)),
            (true, false, Ok(DeletionMode::Trash)),
            (false, true, Ok(DeletionMode::SecureDelete)),
            (true, true, Err(CleanupModeError::ConflictingModes)),
        ];

        for (use_trash, secure_delete, expected) in cases {
            let options = CleanupOptions {
                use_trash,
                secure_delete,
                force: false,
                dry_run: false,
            };
            assert_eq!(options.requested_mode(), expected);
        }
    }

    #[test]
    fn test_cleanup_result_serde_roundtrip() {
        let result = CleanupResult::completed(
            10,
            2048,
            Some(1024),
            DeletionMode::PermanentDelete,
            vec!["test error".to_string()],
            Duration::from_millis(1500),
        );
        let json = serde_json::to_string(&result).unwrap();
        let deserialized: CleanupResult = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.files_deleted, 10);
        assert_eq!(deserialized.bytes_freed, 2048);
        assert_eq!(deserialized.errors.len(), 1);
    }
}
