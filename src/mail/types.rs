//! Mail attachment and result types.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Scanner-owned classification of the attachment copy on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailAttachmentSourceKind {
    /// A Quick Look/export copy under one of Mail's Downloads directories.
    QuickLookDownload,
    /// Mail.app's internal message store. Visibility does not imply authority.
    MailInternal,
}

/// Whether the scanner can prove that the exact local copy is replaceable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailAttachmentRecoverability {
    RecoverableUnmodified,
    UserModified,
    Unsafe,
}

impl MailAttachmentRecoverability {
    pub const fn label(self) -> &'static str {
        match self {
            Self::RecoverableUnmodified => "Recoverable, unmodified copy",
            Self::UserModified => "Recoverable source, locally modified",
            Self::Unsafe => "Recovery source not proven",
        }
    }

    pub const fn is_recoverable_unmodified(self) -> bool {
        matches!(self, Self::RecoverableUnmodified)
    }
}

/// Mail attachment info
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MailAttachment {
    pub path: PathBuf,
    pub size: u64,
    /// Email subject extracted from the associated .emlx file
    pub subject: Option<String>,
    /// Human-readable date string (e.g. "2024-09-08 23:28")
    pub date: Option<String>,
    pub source_kind: MailAttachmentSourceKind,
    pub recoverability: MailAttachmentRecoverability,
}

impl MailAttachment {
    /// Permanent removal is limited to scanner-proven derivative copies that
    /// have not been locally modified.
    pub const fn is_safe_to_delete(&self) -> bool {
        matches!(
            self.source_kind,
            MailAttachmentSourceKind::QuickLookDownload
        ) && self.recoverability.is_recoverable_unmodified()
    }
    /// Human-readable file size
    pub fn human_readable_size(&self) -> String {
        bytesize::ByteSize(self.size).to_string()
    }

    /// File name only (without directory)
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    }
}

/// Result of a mail cleanup operation
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MailCleanResult {
    /// Number of attachments deleted
    pub files_deleted: u64,
    /// Total bytes freed
    pub bytes_freed: u64,
    /// Errors encountered during deletion
    pub errors: Vec<String>,
}

impl MailCleanResult {
    /// Human-readable freed space
    pub fn human_readable_freed(&self) -> String {
        bytesize::ByteSize(self.bytes_freed).to_string()
    }

    /// Whether all deletions succeeded
    pub fn is_success(&self) -> bool {
        self.errors.is_empty()
    }
}
