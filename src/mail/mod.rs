//! Mail attachments cleaner
//!
//! Finds and removes large email attachments while preserving emails.
//!
//! Supported storage locations (Apple Mail.app):
//! - `~/Library/Mail Downloads/` — pre-sandbox Quick Look attachments
//!   (still present on systems upgraded across macOS 10.15)
//! - `~/Library/Containers/com.apple.mail/Data/Library/Mail Downloads/` —
//!   sandboxed Quick Look attachments since Mail.app moved to App Sandbox
//!   in macOS 10.15
//! - `~/Library/Mail/V*/` — Mail.app internal storage; the `V` directory
//!   bumps with the Mail database schema (V2 through V10+ across macOS
//!   versions). Wildcarded so all generations are covered automatically.
//!   - Attachments stored under `[account-uuid]/[mailbox].mbox/.../Attachments/`
//!   - `.emlx` files parsed for Subject/Date metadata

mod emlx;
mod mime;
pub mod types;

pub use types::{
    MailAttachment, MailAttachmentRecoverability, MailAttachmentSourceKind, MailCleanResult,
};

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use tracing::{debug, info, warn};
use walkdir::WalkDir;

use crate::cleaner::Cleaner;

use emlx::{extract_subject_from_emlx, find_emlx_for_attachment};

/// Protected extensions — never delete these (Mail.app structure files)
const PROTECTED_EXTENSIONS: &[&str] = &["db", "plist", "emlx", "mbox", "wal", "shm"];

/// Minimum reasonable min_size to prevent accidental mass-deletion (1 KB)
pub const MIN_SCAN_THRESHOLD: u64 = 1024;

/// Mail attachments cleaner
pub struct MailCleaner {
    mail_dir: PathBuf,
    /// All Mail Downloads directories to scan. Mail.app moved to App Sandbox
    /// in macOS 10.15, so attachments may live in either the legacy
    /// `~/Library/Mail Downloads/` (upgraded systems) or the sandboxed
    /// `~/Library/Containers/com.apple.mail/Data/Library/Mail Downloads/`
    /// (clean installs since 10.15). We scan whichever exists.
    mail_downloads_dirs: Vec<PathBuf>,
}

/// Default Mail Downloads paths in scan priority order.
///
/// Pre-sandbox path is listed first because it tends to hold older,
/// rarely-touched attachments worth surfacing to the user.
fn default_mail_downloads_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join("Library/Mail Downloads"),
        home.join("Library/Containers/com.apple.mail/Data/Library/Mail Downloads"),
    ]
}

impl Default for MailCleaner {
    fn default() -> Self {
        // Use home_dir with a safe fallback that produces non-functional but non-panicking paths.
        // Callers should prefer MailCleaner::new() which returns Result.
        let home = crate::home_dir().unwrap_or_else(|| {
            tracing::warn!(
                "MailCleaner::default(): home directory unavailable, using non-functional fallback"
            );
            std::path::PathBuf::from("/nonexistent")
        });
        Self {
            mail_dir: home.join("Library/Mail"),
            mail_downloads_dirs: default_mail_downloads_dirs(&home),
        }
    }
}

impl MailCleaner {
    pub fn new() -> Result<Self> {
        let home =
            crate::home_dir().ok_or_else(|| anyhow::anyhow!("Cannot determine home directory"))?;
        Ok(Self {
            mail_dir: home.join("Library/Mail"),
            mail_downloads_dirs: default_mail_downloads_dirs(&home),
        })
    }

    /// Build a `MailCleaner` rooted at caller-supplied paths.
    ///
    /// Exists for integration tests and future CLI flags that may
    /// want to scan a non-default Mail store (e.g. a migrated
    /// profile). Production callers should continue to use `new()`.
    pub fn with_paths(mail_dir: PathBuf, mail_downloads_dirs: Vec<PathBuf>) -> Self {
        Self {
            mail_dir,
            mail_downloads_dirs,
        }
    }

    /// Scan for mail attachments
    pub fn scan_attachments(&self, min_size: u64) -> Result<Vec<MailAttachment>> {
        if min_size < MIN_SCAN_THRESHOLD {
            bail!(
                "min_size must be at least {MIN_SCAN_THRESHOLD} bytes to prevent accidental mass-scanning"
            );
        }
        info!("Scanning mail attachments (min size: {} bytes)", min_size);

        let mut attachments = Vec::new();

        // Mail Downloads folders (legacy + sandboxed Quick Look attachments).
        // Both may coexist on systems upgraded across the 10.15 sandbox cutover.
        for downloads_dir in &self.mail_downloads_dirs {
            if downloads_dir.exists() {
                attachments.extend(self.scan_directory(downloads_dir, min_size)?);
            }
        }

        // Mail.app internal storage (V* versioned directories)
        if self.mail_dir.exists() {
            if let Ok(entries) = fs::read_dir(&self.mail_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

                        // V2, V3, V4, V10, etc.
                        if name.starts_with('V') {
                            attachments.extend(self.scan_directory(&path, min_size)?);
                        }
                    }
                }
            }
        }

        info!("Found {} mail attachments", attachments.len());
        Ok(attachments)
    }

    /// Scan a directory for files above size threshold
    fn scan_directory(&self, dir: &Path, min_size: u64) -> Result<Vec<MailAttachment>> {
        let mut attachments = Vec::new();

        for entry in WalkDir::new(dir)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();

            // Skip .mbox bundle directories — Mail.app uses these as opaque
            // packages containing Messages/, internal indexes, and metadata.
            // Only the Attachments/ subfolder inside is relevant, but WalkDir
            // already recurses into it; we just skip the bundle root itself
            // and any non-attachment structural files within.
            if path.is_dir() {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if ext.eq_ignore_ascii_case("mbox") {
                        // Allow WalkDir to recurse, but we only collect files
                        // inside Attachments/ subfolders below
                        continue;
                    }
                }
                continue;
            }

            if !path.is_file() {
                continue;
            }

            // Inside .mbox bundles, only collect files under Attachments/
            let path_str = path.to_string_lossy();
            if path_str.contains(".mbox/") && !path_str.contains("/Attachments/") {
                continue;
            }

            // Skip Mail.app structural files
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if PROTECTED_EXTENSIONS
                    .iter()
                    .any(|&pe| pe.eq_ignore_ascii_case(ext))
                {
                    continue;
                }
            }

            let Ok(metadata) = fs::metadata(path) else {
                continue;
            };
            let size = metadata.len();
            if size < min_size {
                continue;
            }

            let date = metadata
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| {
                    chrono::DateTime::from_timestamp(d.as_secs() as i64, 0)
                        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
                });

            let subject =
                find_emlx_for_attachment(path).and_then(|emlx| extract_subject_from_emlx(&emlx));

            attachments.push(MailAttachment {
                path: path.to_path_buf(),
                size,
                subject,
                date,
                source_kind: self.source_kind(path),
                recoverability: self.recoverability(path),
            });
        }

        Ok(attachments)
    }

    /// Permanently delete scanner-proven recoverable, unmodified derivative copies.
    ///
    /// Only deletes files within `~/Library/Mail` or `~/Library/Mail Downloads`.
    pub fn delete_attachments(&self, attachments: &[MailAttachment]) -> MailCleanResult {
        info!("Deleting {} mail attachments", attachments.len());

        let mut result = MailCleanResult {
            files_deleted: 0,
            bytes_freed: 0,
            errors: Vec::new(),
        };
        let cleaner = Cleaner::new();

        for attachment in attachments {
            // Path safety: only delete files under known Mail directories
            if !self.is_safe_path(&attachment.path) {
                result.errors.push(format!(
                    "Refused to delete {}: outside Mail directories",
                    attachment.path.display()
                ));
                continue;
            }

            if !attachment.is_safe_to_delete() {
                result.errors.push(format!(
                    "Refused to delete {}: recovery source or unmodified state is not proven",
                    attachment.path.display()
                ));
                continue;
            }

            let mode =
                crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::MailAttachments)
                    .default_mode;
            match cleaner.delete_file(&attachment.path, mode) {
                Ok(()) => {
                    debug!("Deleted: {:?}", attachment.path);
                    result.files_deleted += 1;
                    result.bytes_freed += attachment.size;
                }
                Err(e) => {
                    warn!("Failed to delete {:?}: {}", attachment.path, e);
                    result
                        .errors
                        .push(format!("{}: {e}", attachment.path.display()));
                }
            }
        }

        info!(
            "Mail cleanup: {} files deleted, {} freed, {} errors",
            result.files_deleted,
            result.human_readable_freed(),
            result.errors.len()
        );
        result
    }

    fn source_kind(&self, path: &Path) -> MailAttachmentSourceKind {
        if self
            .mail_downloads_dirs
            .iter()
            .any(|dir| crate::utils::is_path_under(path, &[dir.as_path()]))
        {
            MailAttachmentSourceKind::QuickLookDownload
        } else {
            MailAttachmentSourceKind::MailInternal
        }
    }

    fn recoverability(&self, path: &Path) -> MailAttachmentRecoverability {
        match self.source_kind(path) {
            MailAttachmentSourceKind::QuickLookDownload => {
                MailAttachmentRecoverability::RecoverableUnmodified
            }
            MailAttachmentSourceKind::MailInternal => MailAttachmentRecoverability::Unsafe,
        }
    }

    /// Get total size of all mail data
    pub fn get_mail_data_size(&self) -> Result<u64> {
        if !self.mail_dir.exists() {
            return Ok(0);
        }

        let mut total = 0u64;
        for entry in WalkDir::new(&self.mail_dir)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if entry.path().is_file() {
                if let Ok(metadata) = fs::metadata(entry.path()) {
                    total += metadata.len();
                }
            }
        }

        Ok(total)
    }

    /// Verify path is under the Mail store or any registered Mail Downloads
    /// directory, using canonical paths to prevent traversal attacks.
    fn is_safe_path(&self, path: &Path) -> bool {
        let mut roots: Vec<&Path> = Vec::with_capacity(1 + self.mail_downloads_dirs.len());
        roots.push(&self.mail_dir);
        roots.extend(self.mail_downloads_dirs.iter().map(PathBuf::as_path));
        crate::utils::is_path_under(path, &roots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn make_cleaner(dir: &Path) -> MailCleaner {
        MailCleaner {
            mail_dir: dir.join("Library/Mail"),
            mail_downloads_dirs: vec![dir.join("Library/Mail Downloads")],
        }
    }

    #[test]
    fn test_mail_cleaner_creation() {
        let cleaner = MailCleaner::new().unwrap();
        assert!(cleaner.mail_dir.to_string_lossy().contains("Library/Mail"));
    }

    #[test]
    fn test_mail_attachment_serde_roundtrip() {
        use std::path::PathBuf;
        let attachment = MailAttachment {
            path: PathBuf::from("/tmp/test.pdf"),
            size: 5_000_000,
            subject: Some("Test Email".into()),
            date: Some("2024-01-01 12:00".into()),
            source_kind: MailAttachmentSourceKind::QuickLookDownload,
            recoverability: MailAttachmentRecoverability::RecoverableUnmodified,
        };
        let json = serde_json::to_string(&attachment).unwrap();
        let deserialized: MailAttachment = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, attachment);
    }

    #[test]
    fn test_mail_attachment_human_readable_size() {
        use std::path::PathBuf;
        let attachment = MailAttachment {
            path: PathBuf::from("/tmp/test.pdf"),
            size: 5_000_000,
            subject: None,
            date: None,
            source_kind: MailAttachmentSourceKind::QuickLookDownload,
            recoverability: MailAttachmentRecoverability::RecoverableUnmodified,
        };
        let readable = attachment.human_readable_size();
        assert!(!readable.is_empty());
    }

    #[test]
    fn test_mail_attachment_file_name() {
        use std::path::PathBuf;
        let attachment = MailAttachment {
            path: PathBuf::from("/home/user/Library/Mail/test.pdf"),
            size: 100,
            subject: None,
            date: None,
            source_kind: MailAttachmentSourceKind::MailInternal,
            recoverability: MailAttachmentRecoverability::Unsafe,
        };
        assert_eq!(attachment.file_name(), "test.pdf");
    }

    #[test]
    fn test_mail_attachment_partial_eq() {
        use std::path::PathBuf;
        let a = MailAttachment {
            path: PathBuf::from("/tmp/a.pdf"),
            size: 100,
            subject: None,
            date: None,
            source_kind: MailAttachmentSourceKind::QuickLookDownload,
            recoverability: MailAttachmentRecoverability::RecoverableUnmodified,
        };
        let b = a.clone();
        assert_eq!(a, b);
    }

    #[test]
    fn test_mail_clean_result() {
        let result = MailCleanResult {
            files_deleted: 3,
            bytes_freed: 1_048_576,
            errors: vec![],
        };
        assert!(result.is_success());
        assert!(!result.human_readable_freed().is_empty());
    }

    #[test]
    fn test_mail_clean_result_with_errors() {
        let result = MailCleanResult {
            files_deleted: 1,
            bytes_freed: 500,
            errors: vec!["some error".into()],
        };
        assert!(!result.is_success());
    }

    #[test]
    fn test_scan_directory_filters_by_size() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        // Small file — excluded with min_size=1024
        fs::write(temp_dir.path().join("small.txt"), "tiny").unwrap();
        // Large file — included
        let large_data = vec![0u8; 2000];
        fs::write(temp_dir.path().join("large.bin"), &large_data).unwrap();

        let cleaner = make_cleaner(temp_dir.path());
        let attachments = cleaner.scan_directory(temp_dir.path(), 1024).unwrap();
        assert_eq!(attachments.len(), 1);
        assert!(attachments[0].path.to_string_lossy().contains("large.bin"));
    }

    #[test]
    fn test_scan_directory_excludes_protected_extensions() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let data = vec![0u8; 2000];
        for ext in PROTECTED_EXTENSIONS {
            fs::write(temp_dir.path().join(format!("file.{ext}")), &data).unwrap();
        }
        // This should be included
        fs::write(temp_dir.path().join("attachment.pdf"), &data).unwrap();

        let cleaner = make_cleaner(temp_dir.path());
        let attachments = cleaner.scan_directory(temp_dir.path(), 1024).unwrap();
        assert_eq!(attachments.len(), 1);
        assert!(attachments[0]
            .path
            .to_string_lossy()
            .contains("attachment.pdf"));
    }

    #[test]
    fn test_scan_directory_empty() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = make_cleaner(temp_dir.path());
        let attachments = cleaner.scan_directory(temp_dir.path(), 1024).unwrap();
        assert!(attachments.is_empty());
    }

    #[test]
    fn test_scan_attachments_min_size_guard() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = make_cleaner(temp_dir.path());
        let err = cleaner.scan_attachments(100).unwrap_err();
        assert!(err.to_string().contains("min_size must be at least"));
    }

    /// Mail.app moved to App Sandbox in macOS 10.15. Systems upgraded across
    /// that boundary still have the legacy `~/Library/Mail Downloads/` and
    /// also acquire the sandboxed `~/Library/Containers/com.apple.mail/...`
    /// path. Both must be scanned so we don't silently miss attachments on
    /// either generation.
    #[test]
    fn scan_picks_up_both_legacy_and_sandboxed_mail_downloads() {
        let temp_dir = tempfile::TempDir::new().unwrap();

        let legacy = temp_dir.path().join("Library/Mail Downloads");
        let sandboxed = temp_dir
            .path()
            .join("Library/Containers/com.apple.mail/Data/Library/Mail Downloads");
        fs::create_dir_all(&legacy).unwrap();
        fs::create_dir_all(&sandboxed).unwrap();

        let payload = vec![0u8; 2048];
        fs::write(legacy.join("legacy_only.pdf"), &payload).unwrap();
        fs::write(sandboxed.join("sandboxed_only.pdf"), &payload).unwrap();

        let cleaner = MailCleaner {
            mail_dir: temp_dir.path().join("Library/Mail"),
            mail_downloads_dirs: vec![legacy, sandboxed],
        };
        let attachments = cleaner.scan_attachments(MIN_SCAN_THRESHOLD).unwrap();

        let names: Vec<String> = attachments
            .iter()
            .map(|a| a.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().any(|n| n == "legacy_only.pdf"));
        assert!(names.iter().any(|n| n == "sandboxed_only.pdf"));

        assert!(attachments.iter().all(MailAttachment::is_safe_to_delete));
    }

    #[test]
    fn internal_mail_attachments_remain_visible_but_are_not_safe_to_delete() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let internal = temp_dir
            .path()
            .join("Library/Mail/V10/account/Inbox.mbox/Data/Messages/42/Attachments");
        fs::create_dir_all(&internal).unwrap();
        fs::write(internal.join("original.pdf"), vec![0u8; 2048]).unwrap();

        let cleaner = make_cleaner(temp_dir.path());
        let attachments = cleaner.scan_attachments(MIN_SCAN_THRESHOLD).unwrap();

        assert_eq!(attachments.len(), 1);
        assert!(!attachments[0].is_safe_to_delete());
    }

    #[test]
    fn test_delete_rejects_unsafe_path() {
        use std::path::PathBuf;
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = make_cleaner(temp_dir.path());
        let attachment = MailAttachment {
            path: PathBuf::from("/etc/important"),
            size: 1000,
            subject: None,
            date: None,
            source_kind: MailAttachmentSourceKind::MailInternal,
            recoverability: MailAttachmentRecoverability::Unsafe,
        };
        let result = cleaner.delete_attachments(&[attachment]);
        assert_eq!(result.files_deleted, 0);
        assert!(!result.is_success());
        assert!(result.errors[0].contains("outside Mail directories"));
    }

    #[test]
    fn test_is_safe_path() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = make_cleaner(temp_dir.path());

        // Paths must physically exist for canonicalize() to work
        let mail_file = temp_dir.path().join("Library/Mail/V10");
        fs::create_dir_all(&mail_file).unwrap();
        let mail_file = mail_file.join("file.pdf");
        fs::write(&mail_file, "test").unwrap();
        assert!(cleaner.is_safe_path(&mail_file));

        let dl_dir = temp_dir.path().join("Library/Mail Downloads");
        fs::create_dir_all(&dl_dir).unwrap();
        let dl_file = dl_dir.join("att.zip");
        fs::write(&dl_file, "test").unwrap();
        assert!(cleaner.is_safe_path(&dl_file));

        assert!(!cleaner.is_safe_path(Path::new("/etc/passwd")));
        assert!(!cleaner.is_safe_path(Path::new("/tmp/hack.sh")));
        // Non-existent path → rejected (canonicalize fails)
        assert!(!cleaner.is_safe_path(&temp_dir.path().join("Library/Mail/nonexistent")));
    }

    #[test]
    fn test_chrono_datetime_formatting() {
        // 2024-01-01 00:00 UTC = 1704067200
        let dt = chrono::DateTime::from_timestamp(1_704_067_200, 0).unwrap();
        assert_eq!(dt.format("%Y-%m-%d %H:%M").to_string(), "2024-01-01 00:00");
    }

    #[test]
    fn test_chrono_datetime_unix_epoch() {
        let dt = chrono::DateTime::from_timestamp(0, 0).unwrap();
        assert_eq!(dt.format("%Y-%m-%d %H:%M").to_string(), "1970-01-01 00:00");
    }

    #[test]
    fn test_date_formatting_in_scan() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let data = vec![0u8; 2000];
        fs::write(temp_dir.path().join("file.pdf"), &data).unwrap();

        let cleaner = make_cleaner(temp_dir.path());
        let attachments = cleaner.scan_directory(temp_dir.path(), 1024).unwrap();
        assert_eq!(attachments.len(), 1);
        // Date should be formatted as "YYYY-MM-DD HH:MM", not Debug format
        let date = attachments[0].date.as_ref().unwrap();
        assert!(
            date.contains('-') && date.contains(' ') && date.contains(':'),
            "Date should be YYYY-MM-DD HH:MM format, got: {date}"
        );
        assert!(
            !date.contains("Duration"),
            "Date should not contain Debug Duration format"
        );
    }

    #[test]
    fn test_get_mail_data_size_missing_dir() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let cleaner = make_cleaner(temp_dir.path());
        // mail_dir doesn't exist → 0
        let size = cleaner.get_mail_data_size().unwrap();
        assert_eq!(size, 0);
    }

    // --- Subject extraction tests ---

    #[test]
    fn test_find_emlx_standard_layout() {
        let path = Path::new(
            "/Users/x/Library/Mail/V10/acc/INBOX.mbox/u/Data/Messages/42/Attachments/photo.jpg",
        );
        let emlx = find_emlx_for_attachment(path).unwrap();
        assert_eq!(
            emlx,
            Path::new("/Users/x/Library/Mail/V10/acc/INBOX.mbox/u/Data/Messages/42.emlx")
        );
    }

    #[test]
    fn test_find_emlx_nested_attachment_subdir() {
        // Attachments can have subdirectories (e.g., Attachments/2/file.pdf)
        let path = Path::new("/Mail/V10/acc/INBOX.mbox/u/Data/Messages/99/Attachments/2/file.pdf");
        let emlx = find_emlx_for_attachment(path).unwrap();
        assert_eq!(
            emlx,
            Path::new("/Mail/V10/acc/INBOX.mbox/u/Data/Messages/99.emlx")
        );
    }

    #[test]
    fn test_find_emlx_no_attachments_dir() {
        // File not under Attachments/ → None
        let path = Path::new("/Users/x/Library/Mail Downloads/report.pdf");
        assert!(find_emlx_for_attachment(path).is_none());
    }

    #[test]
    fn test_find_emlx_non_numeric_parent() {
        let path = Path::new("/Mail/V10/acc/INBOX.mbox/u/Data/Messages/abc/Attachments/f.pdf");
        assert!(find_emlx_for_attachment(path).is_none());
    }

    #[test]
    fn test_extract_subject_ascii() {
        let dir = tempfile::TempDir::new().unwrap();
        let emlx_path = dir.path().join("1.emlx");
        fs::write(
            &emlx_path,
            "350\r\nFrom: test@example.com\r\nSubject: Weekly Report\r\nDate: Mon, 1 Jan 2024\r\n\r\nBody text",
        ).unwrap();
        let subject = extract_subject_from_emlx(&emlx_path).unwrap();
        assert_eq!(subject, "Weekly Report");
    }

    #[test]
    fn test_extract_subject_case_insensitive() {
        let dir = tempfile::TempDir::new().unwrap();
        let emlx_path = dir.path().join("2.emlx");
        fs::write(
            &emlx_path,
            "200\r\nFrom: a@b.com\r\nSUBJECT: UPPERCASE HEADER\r\n\r\nbody",
        )
        .unwrap();
        let subject = extract_subject_from_emlx(&emlx_path).unwrap();
        assert_eq!(subject, "UPPERCASE HEADER");
    }

    #[test]
    fn test_extract_subject_folded() {
        let dir = tempfile::TempDir::new().unwrap();
        let emlx_path = dir.path().join("3.emlx");
        fs::write(
            &emlx_path,
            "400\r\nFrom: a@b.com\r\nSubject: This is a very long\r\n subject line\r\nDate: Mon\r\n\r\nbody",
        ).unwrap();
        let subject = extract_subject_from_emlx(&emlx_path).unwrap();
        assert_eq!(subject, "This is a very long subject line");
    }

    #[test]
    fn test_extract_subject_no_subject_header() {
        let dir = tempfile::TempDir::new().unwrap();
        let emlx_path = dir.path().join("4.emlx");
        fs::write(&emlx_path, "100\r\nFrom: a@b.com\r\nDate: Mon\r\n\r\nbody").unwrap();
        assert!(extract_subject_from_emlx(&emlx_path).is_none());
    }

    #[test]
    fn test_extract_subject_invalid_emlx() {
        let dir = tempfile::TempDir::new().unwrap();
        let emlx_path = dir.path().join("bad.emlx");
        fs::write(&emlx_path, "not a valid emlx file at all").unwrap();
        assert!(extract_subject_from_emlx(&emlx_path).is_none());
    }

    #[test]
    fn test_decode_mime_utf8_base64() {
        // "테스트" in UTF-8 base64 = "7YWM7Iqk7Yq4"
        let encoded = "=?UTF-8?B?7YWM7Iqk7Yq4?=";
        let decoded = mime::decode_mime_words(encoded);
        assert_eq!(decoded, "테스트");
    }

    #[test]
    fn test_decode_mime_iso8859_qp() {
        // "café" — é is 0xE9 in ISO-8859-1
        let encoded = "=?ISO-8859-1?Q?caf=E9?=";
        let decoded = mime::decode_mime_words(encoded);
        assert_eq!(decoded, "café");
    }

    #[test]
    fn test_decode_mime_qp_underscore_is_space() {
        let encoded = "=?UTF-8?Q?Hello_World?=";
        let decoded = mime::decode_mime_words(encoded);
        assert_eq!(decoded, "Hello World");
    }

    #[test]
    fn test_decode_mime_plain_text_passthrough() {
        let plain = "No encoding here";
        assert_eq!(mime::decode_mime_words(plain), "No encoding here");
    }

    #[test]
    fn test_decode_mime_multiple_words() {
        let encoded = "=?UTF-8?B?7YWM?= =?UTF-8?B?7Iqk7Yq4?=";
        let decoded = mime::decode_mime_words(encoded);
        // Should decode both words (with space between them from the literal space)
        assert!(!decoded.is_empty());
        assert!(!decoded.contains("=?"));
    }

    #[test]
    fn test_decode_base64_hello() {
        let bytes = mime::decode_base64_bytes("SGVsbG8=").unwrap();
        assert_eq!(bytes, b"Hello");
    }

    #[test]
    fn test_decode_base64_empty() {
        let bytes = mime::decode_base64_bytes("").unwrap();
        assert!(bytes.is_empty());
    }

    #[test]
    fn test_decode_base64_invalid() {
        assert!(mime::decode_base64_bytes("!!!").is_none());
    }

    #[test]
    fn test_decode_qp_header_simple() {
        let bytes = mime::decode_qp_header_bytes("Hello_World");
        assert_eq!(bytes, b"Hello World");
    }

    #[test]
    fn test_decode_qp_header_hex() {
        let bytes = mime::decode_qp_header_bytes("caf=E9");
        assert_eq!(bytes, &[b'c', b'a', b'f', 0xE9]);
    }

    #[test]
    fn test_charset_utf8() {
        assert_eq!(mime::charset_to_utf8("UTF-8", b"hello"), "hello");
    }

    #[test]
    fn test_charset_iso8859() {
        let bytes = &[0xE9]; // é in ISO-8859-1
        assert_eq!(mime::charset_to_utf8("ISO-8859-1", bytes), "é");
    }

    #[test]
    fn test_scan_populates_subject_from_emlx() {
        let dir = tempfile::TempDir::new().unwrap();
        let messages = dir.path().join("Messages");
        let att_dir = messages.join("123/Attachments");
        fs::create_dir_all(&att_dir).unwrap();

        // Create .emlx with Subject
        fs::write(
            messages.join("123.emlx"),
            "500\r\nFrom: a@b.com\r\nSubject: Invoice 2024\r\nDate: Mon\r\n\r\nBody",
        )
        .unwrap();

        // Create attachment file (>1024 bytes)
        let data = vec![0u8; 2000];
        fs::write(att_dir.join("invoice.pdf"), &data).unwrap();

        let cleaner = make_cleaner(dir.path());
        let attachments = cleaner.scan_directory(dir.path(), 1024).unwrap();
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].subject.as_deref(), Some("Invoice 2024"),);
    }

    #[test]
    fn test_scan_no_emlx_means_none_subject() {
        let dir = tempfile::TempDir::new().unwrap();
        // File NOT under Attachments/ directory
        let data = vec![0u8; 2000];
        fs::write(dir.path().join("random.pdf"), &data).unwrap();

        let cleaner = make_cleaner(dir.path());
        let attachments = cleaner.scan_directory(dir.path(), 1024).unwrap();
        assert_eq!(attachments.len(), 1);
        assert!(attachments[0].subject.is_none());
    }
}
