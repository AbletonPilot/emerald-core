use std::collections::BTreeSet;
use std::path::PathBuf;

use anyhow::{bail, Result};
use emerald_core::{
    cleaner::{
        deletion_policy, resolve_cleanup_mode, Cleaner, CleanupFeature, CleanupPlan, DeletionMode,
        MutationScope,
    },
    models::{CleanupOptions, CleanupResult, FileInfo, JunkCategory},
};

/// One identity-bound CLI mutation. Copy is rendered from this exact plan and
/// execution consumes it once; callers cannot rescan between approval and use.
pub(super) struct PreparedCliCleanup {
    cleaner: Cleaner,
    plan: Option<CleanupPlan>,
    mode: DeletionMode,
}

impl PreparedCliCleanup {
    pub(super) fn prepare(
        feature: CleanupFeature,
        candidates: Vec<(PathBuf, u64)>,
        dry_run: bool,
    ) -> Result<Self> {
        if candidates.is_empty() {
            bail!("cleanup requires at least one reviewed item");
        }
        let mode = resolve_cleanup_mode(feature, None)?;
        let roots: BTreeSet<PathBuf> = candidates
            .iter()
            .filter_map(|(path, _)| path.parent().map(PathBuf::from))
            .collect();
        let files = candidates
            .into_iter()
            .map(|(path, size)| FileInfo {
                path,
                size,
                category: JunkCategory::SystemJunk,
                modified: None,
                is_safe_to_delete: true,
            })
            .collect::<Vec<_>>();
        let mut options = CleanupOptions::for_mode(mode)?;
        options.dry_run = dry_run;
        let cleaner = Cleaner::new();
        let plan =
            cleaner.prepare_cleanup(&files, &options, MutationScope::confined_to_any(roots)?)?;
        Ok(Self {
            cleaner,
            plan: Some(plan),
            mode,
        })
    }

    #[cfg(test)]
    const fn mode(&self) -> DeletionMode {
        self.mode
    }

    pub(super) const fn action_label(&self) -> &'static str {
        self.mode.action_label()
    }

    pub(super) fn preview(&self) -> Result<CleanupResult> {
        let plan = self
            .plan
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("cleanup plan was already consumed"))?;
        Ok(self.cleaner.preview_plan(plan))
    }

    pub(super) fn execute(&mut self) -> Result<CleanupResult> {
        let plan = self
            .plan
            .take()
            .ok_or_else(|| anyhow::anyhow!("cleanup plan was already consumed"))?;
        Ok(self.cleaner.execute_cleanup(plan)?)
    }
}

pub(super) fn operation_label(feature: CleanupFeature) -> &'static str {
    deletion_policy(feature).default_mode.action_label()
}

pub(super) const fn universal_transform_copy(dry_run: bool) -> &'static str {
    if dry_run {
        "Would transform binaries transactionally; originals remain unchanged"
    } else {
        "Transform binaries transactionally; originals are replaced only after verification"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emerald_core::cleaner::{CleanupFeature, DeletionMode};

    #[test]
    fn prepared_plan_displayed_operation_is_the_operation_consumed_once() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("target");
        std::fs::write(&path, b"exact-plan").unwrap();
        let mut prepared = PreparedCliCleanup::prepare(
            CleanupFeature::MailAttachments,
            vec![(path.clone(), 10)],
            false,
        )
        .unwrap();

        assert_eq!(prepared.action_label(), "Delete permanently");
        assert_eq!(prepared.mode(), DeletionMode::PermanentDelete);
        let result = prepared.execute().unwrap();
        assert_eq!(result.mode, DeletionMode::PermanentDelete);
        assert!(!path.exists());
        assert!(prepared
            .execute()
            .unwrap_err()
            .to_string()
            .contains("already consumed"));
    }

    #[test]
    fn prepared_plan_rejects_identity_replacement_without_deleting_it() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("target");
        std::fs::write(&path, b"original").unwrap();
        let mut prepared =
            PreparedCliCleanup::prepare(CleanupFeature::Installers, vec![(path.clone(), 8)], false)
                .unwrap();

        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        assert!(prepared.execute().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
    }

    #[test]
    fn policy_and_specialized_copy_inventory_is_truthful() {
        for feature in [
            CleanupFeature::MailAttachments,
            CleanupFeature::PrivacyTraces,
            CleanupFeature::AppReset,
            CleanupFeature::Installers,
            CleanupFeature::UninstallLeftovers,
        ] {
            assert_eq!(operation_label(feature), "Delete permanently");
        }
        assert_eq!(
            universal_transform_copy(false),
            "Transform binaries transactionally; originals are replaced only after verification"
        );
        assert_eq!(
            universal_transform_copy(true),
            "Would transform binaries transactionally; originals remain unchanged"
        );
    }
}
