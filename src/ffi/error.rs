//! FFI error types
//!
//! Maps internal errors to FFI-safe `EmeraldError` variants
//! for consumption by Swift/Kotlin via UniFFI.
//!
//! # Error classification strategy
//!
//! `From<anyhow::Error>` uses a two-tier classification to avoid fragile
//! string matching wherever possible:
//!
//! 1. **Typed downcast (preferred)** — `downcast_ref::<std::io::Error>()` is
//!    attempted first. When the underlying cause is an `io::Error`, its
//!    `ErrorKind` drives the mapping. This is stable across locales and
//!    independent of message wording.
//! 2. **String-pattern fallback (last resort)** — Only when the downcast
//!    fails (e.g., errors surfaced from external commands like
//!    `softwareupdate`, `brew`, `diskutil`, or `osascript` that arrive as
//!    opaque `anyhow!` strings) do we inspect the lowercased message for
//!    `PERMISSION_PATTERNS` / `NOT_FOUND_PATTERNS`. This is intentionally
//!    narrow: it runs last, uses a small curated pattern list, and defaults
//!    to `InternalError` rather than guessing.
//!
//! The fallback exists because `std::process::Command` errors and
//! third-party tool stderr cannot be downcast, so the string tier is the
//! only signal available. Adding a typed wrapper around external commands
//! (e.g., a `CommandError` variant in each subsystem) would let us remove
//! the string tier entirely — tracked under §5.1 in `TODO.md`.

/// FFI-safe error type exposed to Swift/Kotlin.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum EmeraldError {
    #[error("Scan failed: {msg}")]
    ScanFailed { msg: String },
    #[error("Cleanup failed: {msg}")]
    CleanupFailed { msg: String },
    #[error("Permission denied: {msg}")]
    PermissionDenied { msg: String },
    #[error("Selected input unavailable: {msg}")]
    InputUnavailable { msg: String },
    #[error("Selected item changed: {msg}")]
    IdentityChanged { msg: String },
    #[error("Not found: {msg}")]
    NotFound { msg: String },
    #[error("Internal error: {msg}")]
    InternalError { msg: String },
}

impl From<crate::cleaner::CleanError> for EmeraldError {
    fn from(e: crate::cleaner::CleanError) -> Self {
        match &e {
            crate::cleaner::CleanError::ProtectedPath { .. } => {
                EmeraldError::PermissionDenied { msg: e.to_string() }
            }
            crate::cleaner::CleanError::SymlinkAttack { .. } => {
                EmeraldError::PermissionDenied { msg: e.to_string() }
            }
            crate::cleaner::CleanError::IdentityMismatch { .. }
            | crate::cleaner::CleanError::ScopeIdentityMismatch { .. }
            | crate::cleaner::CleanError::ScopeViolation { .. }
            | crate::cleaner::CleanError::InvalidScope { .. }
            | crate::cleaner::CleanError::UnsupportedTarget { .. }
            | crate::cleaner::CleanError::NotApproved { .. }
            | crate::cleaner::CleanError::OperationNotAllowed { .. }
            | crate::cleaner::CleanError::InvalidPlan { .. }
            | crate::cleaner::CleanError::DestinationConflict { .. } => {
                EmeraldError::PermissionDenied { msg: e.to_string() }
            }
            crate::cleaner::CleanError::Cancelled { .. } => {
                EmeraldError::InternalError { msg: e.to_string() }
            }
            crate::cleaner::CleanError::Io { source, .. }
                if source.kind() == std::io::ErrorKind::PermissionDenied =>
            {
                EmeraldError::PermissionDenied { msg: e.to_string() }
            }
            crate::cleaner::CleanError::Io { source, .. }
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                EmeraldError::NotFound { msg: e.to_string() }
            }
            _ => EmeraldError::CleanupFailed { msg: e.to_string() },
        }
    }
}

impl From<anyhow::Error> for EmeraldError {
    fn from(e: anyhow::Error) -> Self {
        // Check the error chain for known types before falling back to string matching
        if let Some(io_err) = e.downcast_ref::<std::io::Error>() {
            return match io_err.kind() {
                std::io::ErrorKind::PermissionDenied => {
                    EmeraldError::PermissionDenied { msg: e.to_string() }
                }
                std::io::ErrorKind::NotFound => EmeraldError::NotFound { msg: e.to_string() },
                _ => EmeraldError::InternalError { msg: e.to_string() },
            };
        }

        // Fallback: string-based classification for messages from external tools
        let msg = e.to_string();
        let lower = msg.to_lowercase();

        const PERMISSION_PATTERNS: &[&str] = &[
            "permission denied",
            "operation not permitted",
            "access denied",
        ];
        const NOT_FOUND_PATTERNS: &[&str] = &["not found", "no such file", "does not exist"];

        if PERMISSION_PATTERNS.iter().any(|p| lower.contains(p)) {
            EmeraldError::PermissionDenied { msg }
        } else if NOT_FOUND_PATTERNS.iter().any(|p| lower.contains(p)) {
            EmeraldError::NotFound { msg }
        } else if lower.contains("scan") {
            EmeraldError::ScanFailed { msg }
        } else if lower.contains("clean") {
            EmeraldError::CleanupFailed { msg }
        } else {
            EmeraldError::InternalError { msg }
        }
    }
}
