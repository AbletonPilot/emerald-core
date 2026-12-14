use anyhow::Result;
use std::path::Path;
use tracing::info;

use crate::speed::{OptimizationResult, OptimizationTask};

fn mail_cache_recoverability(path: &Path) -> crate::mail::MailAttachmentRecoverability {
    let has_exact_generated_name =
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                matches!(
                    name,
                    "Envelope Index" | "Envelope Index-shm" | "Envelope Index-wal"
                )
            });
    let is_regular_file =
        std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_file());

    if has_exact_generated_name && is_regular_file {
        crate::mail::MailAttachmentRecoverability::RecoverableUnmodified
    } else {
        crate::mail::MailAttachmentRecoverability::Unsafe
    }
}

fn canonical_real_directory(path: &Path) -> Option<std::path::PathBuf> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_dir() {
        return None;
    }
    std::fs::canonicalize(path).ok()
}

fn delete_envelope_indexes_in(mail_root: &Path) -> usize {
    let Some(canonical_mail_root) = canonical_real_directory(mail_root) else {
        return 0;
    };
    let Ok(versions) = std::fs::read_dir(mail_root) else {
        return 0;
    };

    let cleaner = crate::cleaner::Cleaner::new();
    let mode = crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::MailAttachments)
        .default_mode;
    let mut deleted_count = 0;

    for version_entry in versions.filter_map(Result::ok) {
        let version_path = version_entry.path();
        let version_name = version_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let Some(canonical_version) = canonical_real_directory(&version_path) else {
            continue;
        };
        if !version_name.starts_with('V')
            || canonical_version.parent() != Some(canonical_mail_root.as_path())
        {
            continue;
        }

        let mail_data = version_path.join("MailData");
        let Some(canonical_mail_data) = canonical_real_directory(&mail_data) else {
            continue;
        };
        if canonical_mail_data.parent() != Some(canonical_version.as_path()) {
            continue;
        }

        let Ok(entries) = std::fs::read_dir(&mail_data) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let candidate = entry.path();
            if !mail_cache_recoverability(&candidate).is_recoverable_unmodified() {
                continue;
            }
            let Ok(canonical_candidate) = std::fs::canonicalize(&candidate) else {
                continue;
            };
            if canonical_candidate.parent() != Some(canonical_mail_data.as_path()) {
                continue;
            }
            if cleaner.delete_file(&candidate, mode).is_ok() {
                deleted_count += 1;
                info!("Deleted generated Mail index: {:?}", candidate);
            }
        }
    }

    deleted_count
}

/// Speed up Mail.app by rebuilding envelope index
pub fn speed_up_mail() -> Result<OptimizationResult> {
    info!("Speeding up Mail.app");

    // Check if Mail.app is running
    let sys = sysinfo::System::new_all();
    let mail_running = sys
        .processes()
        .values()
        .any(|p| p.name().eq_ignore_ascii_case("mail"));
    if mail_running {
        return Ok(OptimizationResult::failure(
            OptimizationTask::SpeedUpMail,
            "Mail.app is currently running. Please quit Mail first, then retry.".to_string(),
        ));
    }

    let home =
        crate::home_dir().ok_or_else(|| anyhow::anyhow!("Could not determine home directory"))?;
    let mail_path = home.join("Library/Mail");

    if !mail_path.exists() {
        return Ok(OptimizationResult::failure(
            OptimizationTask::SpeedUpMail,
            "Mail.app data directory not found".to_string(),
        ));
    }

    // Envelope indexes are generated caches. Apply the same
    // RecoverableUnmodified predicate as attachment cleanup before using the
    // typed permanent-only Mail policy.
    let deleted_count = delete_envelope_indexes_in(&mail_path);

    if deleted_count == 0 {
        return Ok(OptimizationResult::success(
            OptimizationTask::SpeedUpMail,
            "No Mail envelope index files found (Mail may not be configured)".to_string(),
        ));
    }

    Ok(OptimizationResult::success(
        OptimizationTask::SpeedUpMail,
        format!("Deleted {deleted_count} envelope index file(s). Mail will rebuild on next launch"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    #[test]
    fn only_generated_envelope_indexes_are_recoverable_unmodified() {
        let dir = tempfile::TempDir::new().unwrap();
        for name in ["Envelope Index", "Envelope Index-shm", "Envelope Index-wal"] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"index").unwrap();
            assert!(
                mail_cache_recoverability(&path).is_recoverable_unmodified(),
                "{name} is a documented generated index artifact"
            );
        }
        assert!(
            !mail_cache_recoverability(Path::new("Attachments.sqlite")).is_recoverable_unmodified()
        );
    }

    #[test]
    fn envelope_index_near_prefixes_and_directories_are_unsafe() {
        let dir = tempfile::TempDir::new().unwrap();
        let near_prefix = dir.path().join("Envelope Index backup");
        let directory = dir.path().join("Envelope Index-wal");
        std::fs::write(&near_prefix, b"user backup").unwrap();
        std::fs::create_dir(&directory).unwrap();

        assert!(!mail_cache_recoverability(&near_prefix).is_recoverable_unmodified());
        assert!(!mail_cache_recoverability(&directory).is_recoverable_unmodified());
    }

    #[cfg(unix)]
    #[test]
    fn envelope_index_symlink_is_unsafe() {
        let dir = tempfile::TempDir::new().unwrap();
        let target = dir.path().join("unrelated.db");
        let link = dir.path().join("Envelope Index");
        std::fs::write(&target, b"user data").unwrap();
        symlink(&target, &link).unwrap();

        assert!(!mail_cache_recoverability(&link).is_recoverable_unmodified());
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_mail_ancestors_cannot_escape_the_mail_root() {
        let fixture = tempfile::TempDir::new().unwrap();
        let mail_root = fixture.path().join("Mail");
        let outside_version = fixture.path().join("outside/V10");
        let outside_index = outside_version.join("MailData/Envelope Index");
        std::fs::create_dir_all(outside_index.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&mail_root).unwrap();
        std::fs::write(&outside_index, b"external user data").unwrap();
        symlink(&outside_version, mail_root.join("V10")).unwrap();

        let deleted = delete_envelope_indexes_in(&mail_root);

        assert_eq!(deleted, 0);
        assert!(
            outside_index.exists(),
            "external exact-name file must remain untouched"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_mail_data_directory_cannot_escape_the_version_root() {
        let fixture = tempfile::TempDir::new().unwrap();
        let mail_root = fixture.path().join("Mail");
        let version = mail_root.join("V10");
        let outside_mail_data = fixture.path().join("outside/MailData");
        let outside_index = outside_mail_data.join("Envelope Index-wal");
        std::fs::create_dir_all(&version).unwrap();
        std::fs::create_dir_all(&outside_mail_data).unwrap();
        std::fs::write(&outside_index, b"external sidecar").unwrap();
        symlink(&outside_mail_data, version.join("MailData")).unwrap();

        let deleted = delete_envelope_indexes_in(&mail_root);

        assert_eq!(deleted, 0);
        assert!(
            outside_index.exists(),
            "external sidecar must remain untouched"
        );
    }

    #[test]
    fn exact_index_under_real_mail_data_root_is_deleted() {
        let fixture = tempfile::TempDir::new().unwrap();
        let mail_root = fixture.path().join("Mail");
        let index = mail_root.join("V10/MailData/Envelope Index");
        std::fs::create_dir_all(index.parent().unwrap()).unwrap();
        std::fs::write(&index, b"generated index").unwrap();

        let deleted = delete_envelope_indexes_in(&mail_root);

        assert_eq!(deleted, 1);
        assert!(!index.exists());
    }
}
