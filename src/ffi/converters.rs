//! FFI enum types with internal ↔ FFI conversions
//!
//! Each FFI enum mirrors an internal type and provides
//! `to_internal()` or `From` impl for conversion.

use crate::config::AutoCleanupSchedule;
use crate::models::protection::ScanDepth;
// ─────────────────────────────────────────────
// Quarantine action enum
// ─────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQuarantineAction {
    Quarantine,
    MoveToTrash,
    Delete,
}

impl FfiQuarantineAction {
    pub(crate) fn to_internal(self) -> crate::protection::quarantine::QuarantineAction {
        match self {
            Self::Quarantine => crate::protection::quarantine::QuarantineAction::Quarantine,
            Self::MoveToTrash => crate::protection::quarantine::QuarantineAction::MoveToTrash,
            Self::Delete => crate::protection::quarantine::QuarantineAction::Delete,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiQuarantineReviewAction {
    Restore,
    Delete,
    RestoreAndIgnore,
}

impl FfiQuarantineReviewAction {
    pub(crate) fn to_internal(self) -> crate::protection::quarantine::QuarantineReviewAction {
        match self {
            Self::Restore => crate::protection::quarantine::QuarantineReviewAction::Restore,
            Self::Delete => crate::protection::quarantine::QuarantineReviewAction::Delete,
            Self::RestoreAndIgnore => {
                crate::protection::quarantine::QuarantineReviewAction::RestoreAndIgnore
            }
        }
    }
}

// ─────────────────────────────────────────────
// Scan depth enum
// ─────────────────────────────────────────────

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum FfiScanDepth {
    Quick,
    Normal,
    Deep,
}

impl From<FfiScanDepth> for ScanDepth {
    fn from(d: FfiScanDepth) -> Self {
        match d {
            FfiScanDepth::Quick => ScanDepth::Quick,
            FfiScanDepth::Normal => ScanDepth::Normal,
            FfiScanDepth::Deep => ScanDepth::Deep,
        }
    }
}

// ─────────────────────────────────────────────
// Browser enum
// ─────────────────────────────────────────────

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum FfiBrowser {
    Safari,
    Chrome,
    Firefox,
    Arc,
    Edge,
    Brave,
    Opera,
}

impl FfiBrowser {
    pub(crate) fn to_internal(self) -> crate::privacy::Browser {
        match self {
            FfiBrowser::Safari => crate::privacy::Browser::Safari,
            FfiBrowser::Chrome => crate::privacy::Browser::Chrome,
            FfiBrowser::Firefox => crate::privacy::Browser::Firefox,
            FfiBrowser::Arc => crate::privacy::Browser::Arc,
            FfiBrowser::Edge => crate::privacy::Browser::Edge,
            FfiBrowser::Brave => crate::privacy::Browser::Brave,
            FfiBrowser::Opera => crate::privacy::Browser::Opera,
        }
    }
}

// ─────────────────────────────────────────────
// Auto cleanup schedule enum
// ─────────────────────────────────────────────

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum FfiAutoCleanupSchedule {
    Daily,
    Weekly,
    Monthly,
}

impl FfiAutoCleanupSchedule {
    pub(crate) fn to_internal(self) -> AutoCleanupSchedule {
        match self {
            FfiAutoCleanupSchedule::Daily => AutoCleanupSchedule::Daily,
            FfiAutoCleanupSchedule::Weekly => AutoCleanupSchedule::Weekly,
            FfiAutoCleanupSchedule::Monthly => AutoCleanupSchedule::Monthly,
        }
    }
}
