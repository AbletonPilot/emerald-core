//! Read-only coverage of the two known, top-level Applications folders.
//! Even a complete report is NOT proof that an app was removed from the Mac.

use super::{InstalledApp, Uninstaller};
use crate::cleaner::FileIdentity;
use std::{fs, io, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InventoryRoot {
    Applications,
    UserApplications,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InventoryRootState {
    Enumerated,
    Missing,
    PermissionRequired,
    Inaccessible,
    Partial,
    Changed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InventoryStatus {
    CompleteWithinKnownRoots,
    Partial,
    Failed,
}

pub(crate) struct InventoryReport {
    pub apps: Vec<InstalledApp>,
    pub roots: Vec<(InventoryRoot, InventoryRootState)>,
}

impl InventoryReport {
    pub fn status(&self) -> InventoryStatus {
        use InventoryRootState::{Enumerated, Missing, Partial};
        if !self
            .roots
            .iter()
            .any(|(_, state)| matches!(state, Enumerated | Partial))
        {
            return InventoryStatus::Failed;
        }
        if self.roots.iter().all(|(root, state)| {
            *state == Enumerated || (*root == InventoryRoot::UserApplications && *state == Missing)
        }) {
            InventoryStatus::CompleteWithinKnownRoots
        } else {
            InventoryStatus::Partial
        }
    }
}

fn access_state(error: &io::Error) -> InventoryRootState {
    match error.kind() {
        io::ErrorKind::NotFound => InventoryRootState::Missing,
        io::ErrorKind::PermissionDenied => InventoryRootState::PermissionRequired,
        _ => InventoryRootState::Inaccessible,
    }
}

impl Uninstaller {
    pub(crate) fn inventory_roots(&self) -> [(InventoryRoot, std::path::PathBuf); 2] {
        [
            (InventoryRoot::Applications, self.applications_dir.clone()),
            (
                InventoryRoot::UserApplications,
                self.home_dir.join("Applications"),
            ),
        ]
    }

    pub(crate) fn inventory_report(&self) -> InventoryReport {
        let mut report = InventoryReport {
            apps: Vec::new(),
            roots: Vec::new(),
        };
        for (root, path) in self.inventory_roots() {
            let (apps, state) = self.inventory_root(&path);
            report.apps.extend(apps);
            report.roots.push((root, state));
        }
        report
    }

    fn inventory_root(&self, path: &Path) -> (Vec<InstalledApp>, InventoryRootState) {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => metadata,
            Ok(_) => return (vec![], InventoryRootState::Inaccessible),
            Err(error) => return (vec![], access_state(&error)),
        };
        let identity = FileIdentity::from_metadata(&metadata);
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(error) => return (vec![], access_state(&error)),
        };
        let mut apps = Vec::new();
        let mut state = InventoryRootState::Enumerated;
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    state = InventoryRootState::Partial;
                    continue;
                }
            };
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("app") {
                continue;
            }
            // A link or fake .app file does not establish a bundle's identity.
            if !entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
            {
                state = InventoryRootState::Partial;
                continue;
            }
            match self.parse_app_bundle(&path) {
                Ok(app) => {
                    // Keep the display row, but do not turn unavailable metadata
                    // into evidence that no matching owner exists in this root.
                    if crate::utils::read_plist_key(
                        &path.join("Contents/Info.plist"),
                        "CFBundleIdentifier",
                    )
                    .is_none_or(|id| id.trim().is_empty() || id != app.bundle_id)
                    {
                        state = InventoryRootState::Partial;
                    }
                    apps.push(app);
                }
                Err(_) => state = InventoryRootState::Partial,
            }
        }
        // A changed/replaced root cannot publish an apparently complete snapshot.
        if FileIdentity::capture(path).ok().as_ref() != Some(&identity) {
            return (vec![], InventoryRootState::Changed);
        }
        (apps, state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn bundle(root: &Path, name: &str, id: &str) {
        let contents = root.join(name).join("Contents");
        fs::create_dir_all(&contents).unwrap();
        let mut plist = plist::Dictionary::new();
        plist.insert("CFBundleIdentifier".into(), plist::Value::String(id.into()));
        plist::Value::Dictionary(plist)
            .to_file_xml(contents.join("Info.plist"))
            .unwrap();
    }

    #[test]
    fn inventory_coverage_retains_duplicate_identifiers_without_guessing_owners() {
        let temp = tempfile::tempdir().unwrap();
        let system = temp.path().join("Applications");
        let home = temp.path().join("home");
        bundle(&system, "Same.app", "com.example.same");
        bundle(
            &home.join("Applications"),
            "Renamed.app",
            "com.example.same",
        );
        let report = Uninstaller::with_paths(system, home).inventory_report();
        assert_eq!(report.status(), InventoryStatus::CompleteWithinKnownRoots);
        assert_eq!(report.apps.len(), 2);
        assert_ne!(report.apps[0].path, report.apps[1].path);
        assert_eq!(report.apps[0].bundle_id, report.apps[1].bundle_id);
    }

    #[test]
    fn inventory_coverage_preserves_readable_apps_beside_inaccessible_root() {
        let temp = tempfile::tempdir().unwrap();
        let system = temp.path().join("Applications");
        let home = temp.path().join("home");
        bundle(&system, "Valid.app", "com.example.valid");
        fs::create_dir(&home).unwrap();
        fs::write(home.join("Applications"), b"not a directory").unwrap();
        let report = Uninstaller::with_paths(system, home).inventory_report();
        assert_eq!(report.status(), InventoryStatus::Partial);
        assert_eq!(report.apps.len(), 1);
        assert_eq!(report.roots[1].1, InventoryRootState::Inaccessible);
        assert_eq!(
            access_state(&io::Error::from(io::ErrorKind::PermissionDenied)),
            InventoryRootState::PermissionRequired
        );
    }

    #[test]
    fn inventory_coverage_missing_optional_root_is_not_permission_denied_or_global_absence() {
        let temp = tempfile::tempdir().unwrap();
        let system = temp.path().join("Applications");
        let home = temp.path().join("home");
        fs::create_dir(&system).unwrap();
        fs::create_dir(&home).unwrap();
        let report = Uninstaller::with_paths(system, home).inventory_report();
        assert_eq!(report.roots[1].1, InventoryRootState::Missing);
        assert_eq!(report.status(), InventoryStatus::CompleteWithinKnownRoots);
        assert!(report.apps.is_empty());
    }

    #[test]
    fn inventory_coverage_rejects_symlink_root_and_reports_all_unavailable_as_failed() {
        let temp = tempfile::tempdir().unwrap();
        let outside = temp.path().join("outside");
        bundle(&outside, "Outside.app", "com.example.outside");
        let link = temp.path().join("Applications");
        symlink(&outside, &link).unwrap();
        let report =
            Uninstaller::with_paths(link, temp.path().join("missing-home")).inventory_report();
        assert!(report.apps.is_empty());
        assert_eq!(report.roots[0].1, InventoryRootState::Inaccessible);
        assert_eq!(report.status(), InventoryStatus::Failed);
    }

    #[test]
    fn inventory_coverage_unknown_metadata_and_bundle_links_are_partial_not_owner_absence() {
        let temp = tempfile::tempdir().unwrap();
        let system = temp.path().join("Applications");
        bundle(&system, "Valid.app", "com.example.valid");
        fs::create_dir(system.join("Unknown.app")).unwrap();
        symlink(system.join("Valid.app"), system.join("Link.app")).unwrap();
        let report = Uninstaller::with_paths(system, temp.path().join("home")).inventory_report();
        assert_eq!(report.status(), InventoryStatus::Partial);
        assert_eq!(report.apps.len(), 2);
        assert!(report.apps.iter().all(|app| app.name != "Link"));
    }
}
