//! Application reset — restore an installed app to its first-launch state.
//!
//! Unlike [`super::Uninstaller::uninstall`], a reset **keeps the `.app`
//! bundle** and only trashes the app's *support state*: caches, saved window
//! state, logs, preferences, and (opt-in) user-domain data. It reuses the
//! uninstaller's proven leftover enumeration ([`super::Uninstaller::find_leftovers`])
//! and protection guard, then classifies each leftover into a safety tier so
//! the caller can wipe just the harmless ones or, deliberately, the rest.
//!
//! Safety model:
//! - **User-domain only.** A reset never touches `/Library` or `/var` paths —
//!   those need admin and belong to uninstall, not reset. [`classify`] returns
//!   `None` for any path outside `~/Library`, so they are silently excluded.
//! - **Tiered.** Caches / Saved State / Logs are safe to wipe (regenerated on
//!   next launch) and are the pre-selected default. Preferences (resets
//!   settings) and User Data (may hold real documents) are opt-in.
//! - **Confirmed permanent deletion.** Every removal goes through the central
//!   identity-bound cleaner after tier selection and destructive confirmation.
//!   The `.app` bundle is never a candidate.

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

#[cfg(test)]
use crate::cleaner::Cleaner;

use super::{canonical_user_lifecycle_path, InstalledApp, Uninstaller};

#[cfg(test)]
fn reset_deletion_mode() -> crate::cleaner::DeletionMode {
    crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::AppReset).default_mode
}

/// Safety tier of a reset target — what kind of state a leftover holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetCategory {
    /// Caches, transient web storage (HTTPStorages/WebKit/Cookies), Spotlight
    /// and QuickLook caches. Regenerated on next launch — always safe.
    Caches,
    /// Saved window/application state and recent-files lists.
    SavedState,
    /// Log files.
    Logs,
    /// Preference plists and per-user launch agents. Wiping resets the app's
    /// settings/login to defaults — opt-in, never auto-selected.
    Preferences,
    /// Containers, Group Containers, Application Support, Application Scripts
    /// and CloudStorage caches — may hold real user documents. Most
    /// destructive tier; opt-in, never auto-selected.
    UserData,
}

impl ResetCategory {
    /// Stable identifier used across CLI/FFI/GUI and localization keys.
    pub const fn id(self) -> &'static str {
        match self {
            ResetCategory::Caches => "caches",
            ResetCategory::SavedState => "saved_state",
            ResetCategory::Logs => "logs",
            ResetCategory::Preferences => "preferences",
            ResetCategory::UserData => "user_data",
        }
    }

    /// All tiers in stable display order: safe tiers first, destructive last.
    pub const fn all() -> [ResetCategory; 5] {
        [
            ResetCategory::Caches,
            ResetCategory::SavedState,
            ResetCategory::Logs,
            ResetCategory::Preferences,
            ResetCategory::UserData,
        ]
    }

    /// Resolve a tier from its [`id`](Self::id). Returns `None` for unknown ids.
    pub fn from_id(id: &str) -> Option<ResetCategory> {
        ResetCategory::all().into_iter().find(|c| c.id() == id)
    }

    /// Whether this tier is safe to wipe without losing user data. Only these
    /// are pre-selected; Preferences and UserData are opt-in.
    pub const fn is_safe_default(self) -> bool {
        matches!(
            self,
            ResetCategory::Caches | ResetCategory::SavedState | ResetCategory::Logs
        )
    }
}

/// A single reset target: one leftover path with its on-disk size and tier.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResetItem {
    pub path: PathBuf,
    pub size: u64,
    /// Human label — the path's final component (e.g. `com.app.plist`).
    pub label: String,
}

/// All resettable items of one app grouped by [`ResetCategory`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResetCategorySummary {
    pub category: ResetCategory,
    pub items: Vec<ResetItem>,
    pub total_size: u64,
}

/// Dry-run preview of an app reset — every resettable item, grouped by tier.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppResetPreview {
    pub app_name: String,
    pub bundle_id: String,
    pub categories: Vec<ResetCategorySummary>,
    pub total_size: u64,
    /// Advisory notes (e.g. "app is currently running").
    pub warnings: Vec<String>,
}

/// Opaque, exact reset preview with filesystem identities for every item.
#[derive(Debug)]
pub struct AppResetCapability {
    pub(super) captured_at: Instant,
    preview: AppResetPreview,
    mutation_preview: crate::cleaner::MutationPreview,
}

impl AppResetCapability {
    pub fn preview(&self) -> &AppResetPreview {
        &self.preview
    }
}

/// Result of executing a reset.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppResetResult {
    pub app_name: String,
    pub bundle_id: String,
    pub bytes_freed: u64,
    pub succeeded: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
}

impl Uninstaller {
    /// Classify a leftover path into its reset tier.
    ///
    /// Returns `None` for anything outside `~/Library` (system paths, the app
    /// bundle, unrecognized roots) — those are out of reset scope.
    pub(crate) fn classify_reset_path(&self, path: &Path) -> Option<ResetCategory> {
        // User-domain only: strip the home prefix, then the `Library` segment.
        let rel = path.strip_prefix(&self.home_dir).ok().or_else(|| {
            std::fs::canonicalize(&self.home_dir)
                .ok()
                .and_then(|home| path.strip_prefix(home).ok())
        })?;
        let rel = rel.strip_prefix("Library").ok()?;
        let first = rel.components().next()?.as_os_str().to_string_lossy();
        Some(match first.as_ref() {
            "Caches" | "HTTPStorages" | "WebKit" | "Cookies" | "Metadata" => ResetCategory::Caches,
            "Saved Application State" | "Recent Documents" => ResetCategory::SavedState,
            "Logs" => ResetCategory::Logs,
            "Preferences" | "LaunchAgents" => ResetCategory::Preferences,
            "Containers"
            | "Group Containers"
            | "Application Support"
            | "Application Scripts"
            | "CloudStorage" => ResetCategory::UserData,
            _ => return None,
        })
    }

    /// Preview a reset (dry-run) — enumerate every resettable item grouped by
    /// tier, without removing anything.
    pub fn reset_preview(&self, app: &InstalledApp) -> anyhow::Result<AppResetPreview> {
        let leftovers = self.find_leftovers(app)?;

        // Classify each user-domain leftover into its tier.
        let mut classified: Vec<(ResetCategory, ResetItem)> = Vec::new();
        for path in leftovers.files {
            let Some(canonical) = canonical_user_lifecycle_path(&path, &self.home_dir) else {
                continue;
            };
            let Some(category) = self.classify_reset_path(&canonical) else {
                continue; // system path / out of reset scope
            };
            let size = self.calculate_directory_size(&canonical);
            let label = canonical
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| canonical.display().to_string());
            classified.push((
                category,
                ResetItem {
                    path: canonical,
                    size,
                    label,
                },
            ));
        }

        // Group in stable display order; drop empty tiers.
        let mut categories = Vec::new();
        for category in ResetCategory::all() {
            let mut items: Vec<ResetItem> = classified
                .iter()
                .filter(|(c, _)| *c == category)
                .map(|(_, item)| item.clone())
                .collect();
            if items.is_empty() {
                continue;
            }
            // Largest first, path as a stable tiebreak.
            items.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
            let total_size = items.iter().map(|i| i.size).sum();
            categories.push(ResetCategorySummary {
                category,
                items,
                total_size,
            });
        }

        let total_size = categories.iter().map(|c| c.total_size).sum();

        let mut warnings = Vec::new();
        if self.is_app_running(&app.bundle_id) {
            warnings.push(format!(
                "\"{}\" is currently running — quit it before resetting so the changes take effect.",
                app.name
            ));
        }

        Ok(AppResetPreview {
            app_name: app.name.clone(),
            bundle_id: app.bundle_id.clone(),
            categories,
            total_size,
            warnings,
        })
    }

    pub fn capture_reset_preview(&self, app: &InstalledApp) -> anyhow::Result<AppResetCapability> {
        let preview = self.reset_preview(app)?;
        let candidates: Vec<crate::cleaner::MutationCandidate> = preview
            .categories
            .iter()
            .flat_map(|category| category.items.iter())
            .map(|item| crate::cleaner::MutationCandidate::new(item.path.clone(), item.size))
            .collect();
        let scope = crate::cleaner::MutationScope::confined_to(&self.home_dir)?;
        let mutation_preview = crate::cleaner::MutationAuthority::new().capture_preview(
            &candidates,
            &[crate::cleaner::MutationOperation::PermanentDelete],
            scope,
        )?;
        Ok(AppResetCapability {
            captured_at: Instant::now(),
            preview,
            mutation_preview,
        })
    }

    pub fn execute_reset_capability(
        &self,
        capability: AppResetCapability,
        categories: &[ResetCategory],
        dry_run: bool,
    ) -> anyhow::Result<AppResetResult> {
        if capability.captured_at.elapsed() > super::APP_LIFECYCLE_PREVIEW_TTL {
            anyhow::bail!("reset preview expired; scan again")
        }
        if categories.is_empty() {
            anyhow::bail!("reset requires an explicit non-empty category selection")
        }
        let mut selected = Vec::new();
        for category in categories {
            let Some(summary) = capability
                .preview
                .categories
                .iter()
                .find(|summary| summary.category == *category)
            else {
                anyhow::bail!("reset category was not present in the approved preview")
            };
            selected.extend(summary.items.iter().map(|item| item.path.clone()));
        }
        if selected
            .iter()
            .any(|path| canonical_user_lifecycle_path(path, &self.home_dir).as_ref() != Some(path))
        {
            anyhow::bail!("reset target left the permitted lifecycle scope; scan again")
        }
        let authority = crate::cleaner::MutationAuthority::new();
        let plan = authority.approve_preview(
            &capability.mutation_preview,
            &selected,
            crate::cleaner::MutationOperation::PermanentDelete,
        )?;
        if dry_run {
            authority.preflight(&plan)?;
            let bytes_freed = capability
                .preview
                .categories
                .iter()
                .filter(|summary| categories.contains(&summary.category))
                .map(|summary| summary.total_size)
                .sum();
            return Ok(AppResetResult {
                app_name: capability.preview.app_name,
                bundle_id: capability.preview.bundle_id,
                bytes_freed,
                succeeded: selected,
                failed: Vec::new(),
            });
        }
        let result = authority.execute(plan)?;
        let succeeded_count = result.files_deleted as usize;
        let succeeded = selected.iter().take(succeeded_count).cloned().collect();
        let failed = result
            .errors
            .first()
            .map(|error| {
                vec![(
                    selected.get(succeeded_count).cloned().unwrap_or_default(),
                    error.clone(),
                )]
            })
            .unwrap_or_default();
        Ok(AppResetResult {
            app_name: capability.preview.app_name,
            bundle_id: capability.preview.bundle_id,
            bytes_freed: result.logical_bytes_removed,
            succeeded,
            failed,
        })
    }

    /// Execute a reset: permanently delete every leftover in `categories`.
    ///
    /// Test-only compatibility helper that captures a fresh capability and
    /// immediately consumes its selected tiers. Product callers use the
    /// explicit one-shot preview capability API so confirmation freezes paths.
    #[cfg(test)]
    pub fn execute_reset(
        &self,
        app: &InstalledApp,
        categories: &[ResetCategory],
        dry_run: bool,
    ) -> AppResetResult {
        let mut bytes_freed: u64 = 0;
        let mut succeeded = Vec::new();
        let mut failed = Vec::new();

        let leftovers = match self.find_leftovers(app) {
            Ok(l) => l,
            Err(e) => {
                return AppResetResult {
                    app_name: app.name.clone(),
                    bundle_id: app.bundle_id.clone(),
                    bytes_freed: 0,
                    succeeded: vec![],
                    failed: vec![(app.path.clone(), e.to_string())],
                };
            }
        };

        let cleaner = Cleaner::new();

        for path in leftovers.files {
            let Some(path) = canonical_user_lifecycle_path(&path, &self.home_dir) else {
                continue;
            };
            // Tier filter: only paths whose category was requested.
            let Some(category) = self.classify_reset_path(&path) else {
                continue;
            };
            if !categories.contains(&category) {
                continue;
            }
            if !path.exists() {
                continue;
            }
            // Defense-in-depth: never trash a protected location, and never the
            // app bundle itself (classification already excludes it).
            if path == app.path || cleaner.is_protected_path(&path) {
                failed.push((path, "protected path, refused".to_string()));
                continue;
            }

            let size = self.calculate_directory_size(&path);
            if dry_run {
                bytes_freed += size;
                succeeded.push(path);
                continue;
            }
            match cleaner.delete_file(&path, reset_deletion_mode()) {
                Ok(()) => {
                    bytes_freed += size;
                    succeeded.push(path);
                }
                Err(e) => failed.push((path, e.to_string())),
            }
        }

        AppResetResult {
            app_name: app.name.clone(),
            bundle_id: app.bundle_id.clone(),
            bytes_freed,
            succeeded,
            failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn write_file(path: &Path, bytes: usize) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, vec![0u8; bytes]).unwrap();
    }

    /// Stage a synthetic `~/Library` populated with one leftover per tier for
    /// `com.test.app` / `TestApp`, returning `(uninstaller, app, temp)`.
    fn staged() -> (Uninstaller, InstalledApp, TempDir) {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        let apps = temp.path().join("Applications");
        fs::create_dir_all(&apps).unwrap();

        let lib = home.join("Library");
        // Caches tier (200 bytes)
        write_file(&lib.join("Caches/com.test.app/blob.bin"), 200);
        // SavedState tier (40 bytes)
        write_file(
            &lib.join("Saved Application State/com.test.app.savedState/data"),
            40,
        );
        // Logs tier (30 bytes)
        write_file(&lib.join("Logs/TestApp/run.log"), 30);
        // Preferences tier (10 bytes)
        write_file(&lib.join("Preferences/com.test.app.plist"), 10);
        // UserData tier (500 bytes) — a sandbox container
        write_file(&lib.join("Containers/com.test.app/Data/doc.txt"), 500);

        let uninstaller = Uninstaller::with_paths(apps.clone(), home);
        let app = InstalledApp {
            name: "TestApp".to_string(),
            bundle_id: "com.test.app".to_string(),
            path: apps.join("TestApp.app"),
            version: None,
            size: 0,
            is_app_store: false,
        };
        (uninstaller, app, temp)
    }

    #[test]
    fn category_ids_roundtrip_and_safe_defaults() {
        for c in ResetCategory::all() {
            assert_eq!(ResetCategory::from_id(c.id()), Some(c));
        }
        assert_eq!(ResetCategory::from_id("nope"), None);
        assert!(ResetCategory::Caches.is_safe_default());
        assert!(ResetCategory::SavedState.is_safe_default());
        assert!(ResetCategory::Logs.is_safe_default());
        assert!(!ResetCategory::Preferences.is_safe_default());
        assert!(!ResetCategory::UserData.is_safe_default());
    }

    #[test]
    fn classify_routes_user_domain_and_excludes_system() {
        let (u, _app, _t) = staged();
        let home = &u.home_dir;

        assert_eq!(
            u.classify_reset_path(&home.join("Library/Caches/com.test.app")),
            Some(ResetCategory::Caches)
        );
        assert_eq!(
            u.classify_reset_path(&home.join("Library/HTTPStorages/com.test.app")),
            Some(ResetCategory::Caches)
        );
        assert_eq!(
            u.classify_reset_path(&home.join("Library/Saved Application State/x.savedState")),
            Some(ResetCategory::SavedState)
        );
        assert_eq!(
            u.classify_reset_path(&home.join("Library/Logs/TestApp")),
            Some(ResetCategory::Logs)
        );
        assert_eq!(
            u.classify_reset_path(&home.join("Library/Preferences/com.test.app.plist")),
            Some(ResetCategory::Preferences)
        );
        assert_eq!(
            u.classify_reset_path(&home.join("Library/LaunchAgents/com.test.app.plist")),
            Some(ResetCategory::Preferences)
        );
        assert_eq!(
            u.classify_reset_path(&home.join("Library/Containers/com.test.app")),
            Some(ResetCategory::UserData)
        );
        assert_eq!(
            u.classify_reset_path(&home.join("Library/Group Containers/group.com.test.app")),
            Some(ResetCategory::UserData)
        );

        // System / out-of-scope paths must not classify.
        assert_eq!(
            u.classify_reset_path(Path::new("/Library/LaunchDaemons/com.test.app.plist")),
            None
        );
        assert_eq!(
            u.classify_reset_path(Path::new("/var/db/receipts/com.test.app.bom")),
            None
        );
        assert_eq!(
            u.classify_reset_path(&u.applications_dir.join("TestApp.app")),
            None
        );
    }

    #[test]
    fn preview_groups_every_tier_with_sizes() {
        let (u, app, _t) = staged();
        let preview = u.reset_preview(&app).unwrap();

        assert_eq!(preview.bundle_id, "com.test.app");
        // Name-only Logs are ambiguous and excluded: 200 + 40 + 10 + 500.
        assert_eq!(preview.total_size, 750);

        let by_id = |id: &str| preview.categories.iter().find(|c| c.category.id() == id);
        assert_eq!(by_id("caches").unwrap().total_size, 200);
        assert_eq!(by_id("saved_state").unwrap().total_size, 40);
        assert!(by_id("logs").is_none());
        assert_eq!(by_id("preferences").unwrap().total_size, 10);
        assert_eq!(by_id("user_data").unwrap().total_size, 500);

        // Stable display order: safe tiers first, destructive last.
        let order: Vec<&str> = preview.categories.iter().map(|c| c.category.id()).collect();
        assert_eq!(
            order,
            vec!["caches", "saved_state", "preferences", "user_data"]
        );
    }

    #[test]
    fn execute_dry_run_filters_by_tier_and_deletes_nothing() {
        let (u, app, _t) = staged();

        // Safe default selection only.
        let result = u.execute_reset(
            &app,
            &[
                ResetCategory::Caches,
                ResetCategory::SavedState,
                ResetCategory::Logs,
            ],
            true,
        );

        // 200 + 40; the ambiguous name-only Logs and opt-in tiers are excluded.
        assert_eq!(result.bytes_freed, 240);
        assert!(result.failed.is_empty());
        // None of the selected paths fall in Preferences / UserData.
        for p in &result.succeeded {
            let cat = u.classify_reset_path(p).unwrap();
            assert!(cat.is_safe_default(), "unexpected tier for {p:?}");
        }

        // Dry-run must not remove anything.
        assert!(u
            .home_dir
            .join("Library/Caches/com.test.app/blob.bin")
            .exists());
        assert!(u
            .home_dir
            .join("Library/Containers/com.test.app/Data/doc.txt")
            .exists());
    }

    #[test]
    fn execute_dry_run_user_data_tier_opt_in() {
        let (u, app, _t) = staged();
        let result = u.execute_reset(&app, &[ResetCategory::UserData], true);
        assert_eq!(result.bytes_freed, 500);
        assert_eq!(result.succeeded.len(), 1);
        assert!(result.succeeded[0].ends_with("com.test.app"));
    }

    #[test]
    fn execute_never_targets_app_bundle() {
        let (u, app, _t) = staged();
        let result = u.execute_reset(&app, &ResetCategory::all(), true);
        assert!(
            !result.succeeded.contains(&app.path),
            "the .app bundle must never be a reset target"
        );
        // Everything attributable across all tiers: 750 bytes total.
        assert_eq!(result.bytes_freed, 750);
    }

    #[test]
    fn confirmed_reset_permanently_deletes_only_requested_categories() {
        let (u, app, _t) = staged();
        let cache = u.home_dir.join("Library/Caches/com.test.app");
        let user_data = u.home_dir.join("Library/Containers/com.test.app");

        let result = u.execute_reset(&app, &[ResetCategory::Caches], false);

        assert!(result.failed.is_empty(), "{:?}", result.failed);
        assert_eq!(result.bytes_freed, 200);
        assert!(!cache.exists());
        assert!(
            user_data.exists(),
            "unselected reset tiers must remain intact"
        );
        assert_eq!(
            reset_deletion_mode(),
            crate::cleaner::DeletionMode::PermanentDelete
        );
    }

    #[test]
    fn reset_preview_and_execution_exclude_shared_group_containers() {
        let (u, app, _t) = staged();
        let shared = u
            .home_dir
            .join("Library/Group Containers/group.com.test.app/shared.db");
        write_file(&shared, 64);
        let quicklook = u
            .home_dir
            .join("Library/Caches/com.apple.QuickLookDaemon/shared.cache");
        write_file(&quicklook, 32);

        let preview = u.reset_preview(&app).unwrap();
        let preview_paths: Vec<&Path> = preview
            .categories
            .iter()
            .flat_map(|category| category.items.iter().map(|item| item.path.as_path()))
            .collect();
        let result = u.execute_reset(&app, &[ResetCategory::UserData], false);

        assert!(!preview_paths
            .iter()
            .any(|path| path.starts_with(u.home_dir.join("Library/Group Containers"))));
        assert!(
            shared.exists(),
            "shared group-container data must remain untouched"
        );
        assert!(
            quicklook.exists(),
            "shared QuickLook cache must remain untouched"
        );
        assert!(!preview_paths
            .iter()
            .any(|path| path
                .starts_with(u.home_dir.join("Library/Caches/com.apple.QuickLookDaemon"))));
        assert!(!result
            .succeeded
            .iter()
            .any(|path| path.starts_with(u.home_dir.join("Library/Group Containers"))));
    }

    #[cfg(unix)]
    #[test]
    fn reset_preview_and_execution_exclude_direct_and_intermediate_symlink_redirects() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        let apps = temp.path().join("Applications");
        let outside = temp.path().join("outside");
        fs::create_dir_all(home.join("Library")).unwrap();
        fs::create_dir_all(&apps).unwrap();
        write_file(&outside.join("com.test.app/intermediate.bin"), 9);
        symlink(&outside, home.join("Library/Caches")).unwrap();

        let direct_target = temp.path().join("direct-target");
        write_file(&direct_target.join("direct.bin"), 7);
        fs::create_dir_all(home.join("Library/Application Support")).unwrap();
        symlink(
            &direct_target,
            home.join("Library/Application Support/TestApp"),
        )
        .unwrap();

        let u = Uninstaller::with_paths(apps.clone(), home.clone());
        let app = InstalledApp {
            name: "TestApp".into(),
            bundle_id: "com.test.app".into(),
            path: apps.join("TestApp.app"),
            version: None,
            size: 0,
            is_app_store: false,
        };

        let preview = u.reset_preview(&app).unwrap();
        let result = u.execute_reset(
            &app,
            &[ResetCategory::Caches, ResetCategory::UserData],
            false,
        );

        assert!(
            preview.categories.is_empty(),
            "symlink redirects must not be previewed"
        );
        assert!(
            result.succeeded.is_empty(),
            "symlink redirects must not be mutated"
        );
        assert!(outside.join("com.test.app/intermediate.bin").exists());
        assert!(direct_target.join("direct.bin").exists());
    }

    #[test]
    fn reset_capability_does_not_expand_to_new_paths_or_categories() {
        let (u, app, _t) = staged();
        let capability = u.capture_reset_preview(&app).unwrap();
        let new_cache = u.home_dir.join("Library/Caches/com.test.app.new/new.bin");
        write_file(&new_cache, 11);

        let result = u
            .execute_reset_capability(capability, &[ResetCategory::Caches], false)
            .unwrap();

        assert_eq!(result.bytes_freed, 200);
        assert!(
            new_cache.exists(),
            "post-preview matches are outside the capability"
        );

        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        let apps = temp.path().join("Applications");
        fs::create_dir_all(&apps).unwrap();
        write_file(&home.join("Library/Caches/com.test.app/blob"), 1);
        let only_cache = Uninstaller::with_paths(apps.clone(), home);
        let only_cache_app = InstalledApp {
            name: "TestApp".into(),
            bundle_id: "com.test.app".into(),
            path: apps.join("TestApp.app"),
            version: None,
            size: 0,
            is_app_store: false,
        };
        let capability = only_cache.capture_reset_preview(&only_cache_app).unwrap();
        assert!(only_cache
            .execute_reset_capability(capability, &[ResetCategory::UserData], false)
            .is_err());
    }

    #[test]
    fn reset_capability_rejects_replaced_path_before_any_mutation() {
        let (u, app, _t) = staged();
        let capability = u.capture_reset_preview(&app).unwrap();
        let cache = u.home_dir.join("Library/Caches/com.test.app");
        let logs = u.home_dir.join("Library/Logs/TestApp");
        fs::remove_dir_all(&cache).unwrap();
        write_file(&cache.join("replacement.bin"), 3);

        let error = u
            .execute_reset_capability(capability, &[ResetCategory::Caches], false)
            .expect_err("replacement must invalidate the whole reset capability");

        assert!(error.to_string().contains("identity"));
        assert!(cache.join("replacement.bin").exists());
        assert!(
            logs.exists(),
            "whole selection preflight must occur before deletion"
        );
    }

    #[test]
    fn reset_execution_rejects_shared_quicklook_path_even_in_forged_capability() {
        let temp = TempDir::new().unwrap();
        let home = temp.path().join("home");
        let apps = temp.path().join("Applications");
        let shared = home.join("Library/Caches/com.apple.QuickLookDaemon/shared");
        fs::create_dir_all(&apps).unwrap();
        write_file(&shared.join("untouched"), 8);
        let mutation_preview = crate::cleaner::MutationAuthority::new()
            .capture_preview(
                &[crate::cleaner::MutationCandidate::new(shared.clone(), 8)],
                &[crate::cleaner::MutationOperation::PermanentDelete],
                crate::cleaner::MutationScope::confined_to(&home).unwrap(),
            )
            .unwrap();
        let capability = AppResetCapability {
            captured_at: Instant::now(),
            preview: AppResetPreview {
                app_name: "TestApp".into(),
                bundle_id: "com.test.app".into(),
                categories: vec![ResetCategorySummary {
                    category: ResetCategory::Caches,
                    items: vec![ResetItem {
                        path: shared.clone(),
                        size: 8,
                        label: "shared".into(),
                    }],
                    total_size: 8,
                }],
                total_size: 8,
                warnings: Vec::new(),
            },
            mutation_preview,
        };
        let uninstaller = Uninstaller::with_paths(apps, home);

        assert!(uninstaller
            .execute_reset_capability(capability, &[ResetCategory::Caches], false)
            .is_err());
        assert!(shared.join("untouched").exists());
    }
}
