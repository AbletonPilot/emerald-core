//! Read-only, selected-folder related-data discovery. This never calls the
//! legacy home-wide leftover scan and never grants a cleanup capability.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::cleaner::FileIdentity;

use super::{InstalledApp, LeftoverOwnership};

const MAX_VISITED: usize = 4096;
/// Names read in one place; only matching names are opened. ~/Library/Preferences holds 10,000+.
const MAX_LISTED: usize = 100_000;
const MAX_DEPTH: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RelatedAccess {
    Readable,
    PermissionRequired,
    Inaccessible,
    Protected,
    Skipped,
    Partial,
    Failed,
}

#[derive(Debug)]
pub(crate) struct RelatedCandidate {
    pub(crate) path: PathBuf,
    pub(crate) identity: FileIdentity,
    pub(crate) is_directory: bool,
    pub(crate) name: String,
    pub(crate) location: &'static str,
    pub(crate) size: Option<u64>,
    pub(crate) ownership: LeftoverOwnership,
    pub(crate) reason: &'static str,
    pub(crate) access: RelatedAccess,
}

#[derive(Debug)]
pub(crate) struct RelatedIssue {
    pub(crate) location: &'static str,
    pub(crate) access: RelatedAccess,
    pub(crate) reason: &'static str,
}

#[derive(Debug, Default)]
pub(crate) struct RelatedScan {
    pub(crate) candidates: Vec<RelatedCandidate>,
    pub(crate) issues: Vec<RelatedIssue>,
    pub(crate) cancelled: bool,
}

/// The only locations inspected are children of the selected root. A user
/// may select Library, a narrower Library category, Documents, or a fixture
/// parent containing those directories; none implies a Home scan.
pub(crate) fn scan_selected_related(
    root: &Path,
    app: &InstalledApp,
    duplicate_bundle_id: bool,
    cancelled: &impl Fn() -> bool,
) -> RelatedScan {
    scan_related(root, app, duplicate_bundle_id, None, cancelled)
}

pub(crate) fn scan_historical_related(
    root: &Path,
    root_identity: &FileIdentity,
    app: &InstalledApp,
    cancelled: &impl Fn() -> bool,
) -> RelatedScan {
    scan_related(root, app, false, Some(root_identity), cancelled)
}

fn scan_related(
    root: &Path,
    app: &InstalledApp,
    duplicate_bundle_id: bool,
    historical: Option<&FileIdentity>,
    cancelled: &impl Fn() -> bool,
) -> RelatedScan {
    let mut result = RelatedScan::default();
    let mut inspected_entries = 0;
    let trustworthy_bundle_id = app.bundle_id.contains('.')
        && !app.bundle_id.starts_with("com.unknown.")
        && app
            .bundle_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    let categories = [
        ("Library/Caches", "Cache"),
        ("Library/Preferences", "Preferences"),
        ("Library/Application Support", "Application support"),
        ("Library/Containers", "App container"),
        ("Library/Group Containers", "Shared container"),
        ("Library/Logs", "Logs"),
        ("Documents", "Documents"),
    ];
    for (relative, label) in categories {
        if cancelled() {
            result.cancelled = true;
            break;
        }
        let directory = scoped_category(root, relative);
        if let Err(access) = category_stays_in_root(root, &directory) {
            result.issues.push(RelatedIssue {
                location: label,
                access,
                reason: "Category could not be safely verified",
            });
            continue;
        }
        let metadata = match fs::symlink_metadata(&directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                result.issues.push(RelatedIssue {
                    location: label,
                    access: io_access(&error),
                    reason: "Category metadata could not be read",
                });
                continue;
            }
        };
        if metadata.file_type().is_symlink() {
            result.issues.push(RelatedIssue {
                location: label,
                access: RelatedAccess::Protected,
                reason: "Symbolic-link category was not followed",
            });
            continue;
        }
        if !metadata.is_dir() {
            result.issues.push(RelatedIssue {
                location: label,
                access: RelatedAccess::Inaccessible,
                reason: "Category is not a directory",
            });
            continue;
        }
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) => {
                result.issues.push(RelatedIssue {
                    location: label,
                    access: io_access(&error),
                    reason: "Category could not be listed",
                });
                continue;
            }
        };
        for (listed, entry) in entries.enumerate() {
            if cancelled() {
                result.cancelled = true;
                break;
            }
            if listed >= MAX_LISTED {
                result.issues.push(RelatedIssue {
                    location: label,
                    access: RelatedAccess::Skipped,
                    reason: "Scan node limit reached",
                });
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    result.issues.push(RelatedIssue {
                        location: label,
                        access: io_access(&error),
                        reason: "Category entry could not be read",
                    });
                    continue;
                }
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let exact = name == app.bundle_id || name == format!("{}.plist", app.bundle_id);
            let weak = name == app.name || token_matches(&name, &app.name);
            let group = relative == "Library/Group Containers";
            if !(exact || weak || group && token_matches(&name, &app.bundle_id)) {
                continue;
            }
            let (ownership, reason) = if relative == "Documents" {
                (
                    LeftoverOwnership::UserDocument,
                    "User-created document; never app-owned by name",
                )
            } else if group {
                (
                    LeftoverOwnership::Shared,
                    "Group container may be used by multiple apps",
                )
            } else if exact && trustworthy_bundle_id && !duplicate_bundle_id {
                (
                    LeftoverOwnership::Attributable,
                    "Exact bundle identifier in an app-specific location",
                )
            } else if exact {
                (
                    LeftoverOwnership::Ambiguous,
                    "Bundle identifier is synthetic or shared by multiple installed apps",
                )
            } else {
                (
                    LeftoverOwnership::Ambiguous,
                    "Display-name match is not ownership evidence",
                )
            };
            let path = entry.path();
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    result.issues.push(RelatedIssue {
                        location: label,
                        access: io_access(&error),
                        reason: "Candidate metadata could not be read",
                    });
                    continue;
                }
            };
            if metadata.file_type().is_symlink() {
                result.issues.push(RelatedIssue {
                    location: label,
                    access: RelatedAccess::Protected,
                    reason: "Symbolic-link candidate was not followed",
                });
                continue;
            }
            if !metadata.is_file() && !metadata.is_dir() {
                result.issues.push(RelatedIssue {
                    location: label,
                    access: RelatedAccess::Skipped,
                    reason: "Unsupported candidate file type",
                });
                continue;
            }
            if let Some(historical) = historical.filter(|_| {
                label == "Cache"
                    && ownership == LeftoverOwnership::Attributable
                    && metadata.is_dir()
            }) {
                collect_cache_files(
                    root,
                    historical,
                    &path,
                    &mut result,
                    &mut inspected_entries,
                    cancelled,
                );
                continue;
            }
            let size = if metadata.is_file() {
                Some(metadata.len())
            } else {
                // Its own budget: one folder too big to measure must not stop the other places.
                directory_size(&path, 0, &mut 0, cancelled)
            };
            #[cfg(unix)]
            let hard_linked = metadata.is_file() && metadata.nlink() != 1;
            #[cfg(not(unix))]
            let hard_linked = false;
            let access = if hard_linked {
                result.issues.push(RelatedIssue {
                    location: label,
                    access: RelatedAccess::Protected,
                    reason: "Hard-linked candidate is review-only",
                });
                RelatedAccess::Protected
            } else if size.is_some() {
                RelatedAccess::Readable
            } else {
                result.issues.push(RelatedIssue {
                    location: label,
                    access: RelatedAccess::Partial,
                    reason: "Candidate size could not be fully read",
                });
                RelatedAccess::Partial
            };
            result.candidates.push(RelatedCandidate {
                path,
                identity: FileIdentity::from_metadata(&metadata),
                is_directory: metadata.is_dir(),
                name: safe_name(&name),
                location: label,
                size,
                ownership,
                reason,
                access,
            });
        }
        if result.cancelled {
            break;
        }
    }
    result
}

/// Existing descriptor traversal/package policy, bounded to the exact ID cache
/// directory. No whole-directory mutation or traversal into links/packages.
fn collect_cache_files(
    root: &Path,
    expected_root: &FileIdentity,
    path: &Path,
    result: &mut RelatedScan,
    visited: &mut usize,
    cancelled: &impl Fn() -> bool,
) {
    use crate::scanner::filesystem_inventory::{open_descriptor_child, DescriptorDirectory};
    use crate::scanner::selected_mail::{open_package_free_relative, validate_package_ancestors};
    use std::os::unix::fs::OpenOptionsExt;
    let collect = (|| -> std::io::Result<()> {
        let root_handle = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(root)?;
        validate_package_ancestors(&root_handle, root)?;
        let root_identity = FileIdentity::from_metadata(&root_handle.metadata()?);
        if !expected_root.matches_scope_root(&root_identity) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let relative = path
            .strip_prefix(root)
            .map_err(|_| std::io::ErrorKind::InvalidInput)?;
        let directory = open_package_free_relative(&root_handle, root, relative)?;
        let mut pending = vec![(directory, path.to_owned(), 0)];
        while let Some((handle, directory, depth)) = pending.pop() {
            if depth >= MAX_DEPTH {
                return Err(std::io::ErrorKind::Other.into());
            }
            let mut entries = DescriptorDirectory::new(&handle)?;
            while let Some(name) = entries.next_name()? {
                if cancelled() {
                    result.cancelled = true;
                    return Ok(());
                }
                *visited += 1;
                if *visited > MAX_VISITED {
                    return Err(std::io::ErrorKind::Other.into());
                }
                let child_path = directory.join(&name);
                let child = open_descriptor_child(&handle, &name)?
                    .ok_or(std::io::ErrorKind::PermissionDenied)?;
                let metadata = child.metadata()?;
                let identity = FileIdentity::from_metadata(&metadata);
                if !identity.same_volume(&root_identity) {
                    return Err(std::io::ErrorKind::PermissionDenied.into());
                }
                if metadata.is_dir() {
                    // Reopen from the held root to apply existing package checks
                    // to every ancestor, not just the final directory.
                    let relative = child_path
                        .strip_prefix(root)
                        .map_err(|_| std::io::ErrorKind::InvalidInput)?;
                    let checked = open_package_free_relative(&root_handle, root, relative)?;
                    if FileIdentity::from_metadata(&checked.metadata()?) != identity {
                        return Err(std::io::ErrorKind::Other.into());
                    }
                    pending.push((checked, child_path, depth + 1));
                } else if metadata.is_file() && metadata.nlink() == 1 {
                    result.candidates.push(RelatedCandidate {
                        path: child_path,
                        identity,
                        is_directory: false,
                        name: safe_name(&name.to_string_lossy()),
                        location: "Cache",
                        size: Some(metadata.len()),
                        ownership: LeftoverOwnership::Attributable,
                        reason: "Exact bundle identifier in an app-specific location",
                        access: RelatedAccess::Readable,
                    });
                } else {
                    return Err(std::io::ErrorKind::PermissionDenied.into());
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = collect {
        result.issues.push(RelatedIssue {
            location: "Cache",
            access: io_access(&error),
            reason: "Cache contents could not be fully and safely reviewed",
        });
    }
}

fn scoped_category(root: &Path, relative: &str) -> PathBuf {
    let category = Path::new(relative);
    let components: Vec<_> = category.components().collect();
    if root
        .file_name()
        .is_some_and(|name| name == components.last().unwrap().as_os_str())
        && (relative == "Documents"
            || (relative.starts_with("Library/")
                && root
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|name| name == "Library")))
    {
        return root.to_path_buf();
    }
    if root.file_name().is_some_and(|name| name == "Library") && relative.starts_with("Library/") {
        return root.join(category.strip_prefix("Library").unwrap());
    }
    root.join(category)
}

fn category_stays_in_root(root: &Path, directory: &Path) -> Result<(), RelatedAccess> {
    let Ok(relative) = directory.strip_prefix(root) else {
        return Err(RelatedAccess::Protected);
    };
    let mut component_path = root.to_path_buf();
    for component in relative.components() {
        component_path.push(component);
        match fs::symlink_metadata(&component_path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(RelatedAccess::Protected);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_access(&error)),
        }
    }
    match directory.canonicalize() {
        Ok(canonical) if canonical == directory && canonical.starts_with(root) => Ok(()),
        Ok(_) => Err(RelatedAccess::Protected),
        Err(error) => Err(io_access(&error)),
    }
}

fn directory_size(
    path: &Path,
    depth: usize,
    visited: &mut usize,
    cancelled: &impl Fn() -> bool,
) -> Option<u64> {
    if cancelled() || depth >= MAX_DEPTH {
        return None;
    }
    let mut total = 0_u64;
    for entry in fs::read_dir(path).ok()? {
        if cancelled() || *visited >= MAX_VISITED {
            return None;
        }
        *visited += 1;
        let entry = entry.ok()?;
        let metadata = fs::symlink_metadata(entry.path()).ok()?;
        if metadata.file_type().is_symlink() {
            return None;
        }
        let size = if metadata.is_file() {
            metadata.len()
        } else if metadata.is_dir() {
            directory_size(&entry.path(), depth + 1, visited, cancelled)?
        } else {
            return None;
        };
        total = total.checked_add(size)?;
    }
    Some(total)
}

fn token_matches(name: &str, token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    name.match_indices(token).any(|(index, _)| {
        let end = index + token.len();
        (index == 0
            || matches!(
                name[..index].chars().next_back(),
                Some('.' | ' ' | '-' | '_')
            ))
            && (end == name.len()
                || matches!(name[end..].chars().next(), Some('.' | ' ' | '-' | '_')))
    })
}

fn safe_name(name: &str) -> String {
    name.chars()
        .filter(|character| !character.is_control())
        .take(128)
        .collect()
}

fn io_access(error: &std::io::Error) -> RelatedAccess {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => RelatedAccess::PermissionRequired,
        std::io::ErrorKind::NotFound => RelatedAccess::Inaccessible,
        _ => RelatedAccess::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> InstalledApp {
        InstalledApp {
            name: "Example".into(),
            bundle_id: "com.example.editor".into(),
            path: PathBuf::from("/Applications/Example.app"),
            version: None,
            size: 0,
            is_app_store: false,
        }
    }

    #[test]
    fn a_large_cache_folder_does_not_use_up_the_scan_of_the_other_places() {
        let fixture = crate::scanner::selected_mail::tests::quiet_tempdir();
        let root = fixture.path().canonicalize().unwrap().join("selected");
        let cache = root.join("Library/Caches/com.example.editor");
        fs::create_dir_all(&cache).unwrap();
        for index in 0..=MAX_VISITED {
            fs::write(cache.join(format!("{index}.bin")), b"x").unwrap();
        }
        fs::create_dir_all(root.join("Library/Preferences")).unwrap();
        fs::write(
            root.join("Library/Preferences/com.example.editor.plist"),
            b"plist",
        )
        .unwrap();
        fs::create_dir_all(root.join("Library/Containers/com.example.editor/Data")).unwrap();

        let scan = scan_selected_related(&root, &app(), false, &|| false);

        let found = |path: PathBuf| scan.candidates.iter().find(|c| c.path == path);
        // Too big to measure here: listed with an unknown size, not a reason to stop.
        assert_eq!(found(cache.clone()).map(|c| c.size), Some(None));
        assert_eq!(
            found(root.join("Library/Preferences/com.example.editor.plist")).map(|c| c.size),
            Some(Some(5))
        );
        assert!(found(root.join("Library/Containers/com.example.editor")).is_some());
        assert!(
            !scan
                .issues
                .iter()
                .any(|issue| issue.access == RelatedAccess::Skipped),
            "{:?}",
            scan.issues
                .iter()
                .map(|issue| issue.reason)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_crowded_preferences_folder_does_not_hide_the_app_container() {
        let fixture = crate::scanner::selected_mail::tests::quiet_tempdir();
        let root = fixture.path().canonicalize().unwrap().join("selected");
        let preferences = root.join("Library/Preferences");
        fs::create_dir_all(&preferences).unwrap();
        // A real ~/Library/Preferences holds over 10,000 entries.
        for index in 0..=MAX_VISITED {
            fs::write(preferences.join(format!("com.other.{index}.plist")), b"").unwrap();
        }
        fs::write(preferences.join("com.example.editor.plist"), b"plist").unwrap();
        let container = root.join("Library/Containers/com.example.editor");
        fs::create_dir_all(container.join("Data")).unwrap();

        let scan = scan_selected_related(&root, &app(), false, &|| false);

        assert!(scan
            .candidates
            .iter()
            .any(|c| c.path == preferences.join("com.example.editor.plist")));
        assert!(scan.candidates.iter().any(|c| c.path == container));
        assert!(
            !scan
                .issues
                .iter()
                .any(|issue| issue.access == RelatedAccess::Skipped),
            "{:?}",
            scan.issues
                .iter()
                .map(|issue| issue.reason)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn historical_cache_expands_exact_id_files_not_directories_or_outside_root() {
        let fixture = crate::scanner::selected_mail::tests::quiet_tempdir();
        let root = fixture.path().canonicalize().unwrap().join("selected");
        let cache = root.join("Library/Caches/com.example.editor");
        fs::create_dir_all(cache.join("nested")).unwrap();
        fs::write(cache.join("nested/cache.bin"), b"12345678").unwrap();
        fs::create_dir_all(root.join("Library/Caches/not-com.example.editor")).unwrap();
        fs::write(
            root.join("Library/Caches/not-com.example.editor/keep"),
            b"keep",
        )
        .unwrap();
        fs::write(fixture.path().join("outside"), b"outside").unwrap();
        let scan = scan_historical_related(
            &root,
            &FileIdentity::capture(&root).unwrap(),
            &app(),
            &|| false,
        );
        assert!(scan.issues.is_empty());
        assert_eq!(scan.candidates.len(), 1);
        assert_eq!(scan.candidates[0].size, Some(8));
        assert!(!scan.candidates[0].is_directory);
        assert_eq!(scan.candidates[0].path, cache.join("nested/cache.bin"));
        assert_eq!(
            scan.candidates[0].ownership,
            LeftoverOwnership::Attributable
        );
    }

    #[test]
    fn historical_cache_link_package_hardlink_and_root_replacement_are_not_clean_success() {
        for kind in 0..4 {
            let fixture = crate::scanner::selected_mail::tests::quiet_tempdir();
            let root = fixture.path().canonicalize().unwrap().join("selected");
            let cache = root.join("Library/Caches/com.example.editor");
            fs::create_dir_all(&cache).unwrap();
            let sentinel = fixture.path().join("sentinel");
            fs::write(&sentinel, b"private").unwrap();
            let identity = FileIdentity::capture(&root).unwrap();
            match kind {
                0 => std::os::unix::fs::symlink(&sentinel, cache.join("link")).unwrap(),
                1 => {
                    fs::create_dir(cache.join("Keep.app")).unwrap();
                    fs::write(cache.join("Keep.app/data"), b"keep").unwrap();
                }
                2 => fs::hard_link(&sentinel, cache.join("linked")).unwrap(),
                _ => {
                    fs::rename(&root, root.with_extension("old")).unwrap();
                    fs::create_dir_all(&cache).unwrap();
                }
            }
            let scan = scan_historical_related(&root, &identity, &app(), &|| false);
            assert!(!scan.issues.is_empty(), "kind {kind}");
            assert!(scan.candidates.is_empty(), "kind {kind}");
            assert_eq!(fs::read(&sentinel).unwrap(), b"private");
        }
    }

    #[test]
    fn selected_scope_classifies_only_evidence_inside_root() {
        let fixture = crate::scanner::selected_mail::tests::quiet_tempdir();
        let root = fixture.path().join("selected");
        fs::create_dir_all(root.join("Library/Caches/com.example.editor")).unwrap();
        fs::write(
            root.join("Library/Caches/com.example.editor/cache.bin"),
            b"data",
        )
        .unwrap();
        fs::create_dir_all(root.join("Library/Group Containers")).unwrap();
        fs::write(
            root.join("Library/Group Containers/com.example.editor"),
            b"shared",
        )
        .unwrap();
        fs::create_dir_all(root.join("Documents")).unwrap();
        fs::write(root.join("Documents/Example Notes.txt"), b"personal").unwrap();
        fs::create_dir_all(root.join("Library/Application Support")).unwrap();
        fs::write(root.join("Library/Application Support/Example"), b"weak").unwrap();
        fs::write(
            root.join("Library/Application Support/SuperExample"),
            b"unrelated",
        )
        .unwrap();
        fs::create_dir_all(fixture.path().join("outside/Library/Caches")).unwrap();
        fs::write(
            fixture
                .path()
                .join("outside/Library/Caches/com.example.editor"),
            b"out",
        )
        .unwrap();

        let root = root.canonicalize().unwrap();
        let scan = scan_selected_related(&root, &app(), false, &|| false);
        assert!(!scan.cancelled && scan.issues.is_empty());
        assert_eq!(scan.candidates.len(), 4);
        for ownership in [
            LeftoverOwnership::Attributable,
            LeftoverOwnership::Shared,
            LeftoverOwnership::UserDocument,
            LeftoverOwnership::Ambiguous,
        ] {
            assert!(scan
                .candidates
                .iter()
                .any(|candidate| candidate.ownership == ownership));
        }
        assert!(scan
            .candidates
            .iter()
            .all(|candidate| candidate.path.starts_with(&root)));
        assert!(!scan
            .candidates
            .iter()
            .any(|candidate| candidate.name == "SuperExample"));
        assert_eq!(
            scan.candidates
                .iter()
                .find(|candidate| candidate.location == "Cache")
                .unwrap()
                .size,
            Some(4)
        );
    }

    #[test]
    fn duplicate_bundle_id_never_claims_exclusive_ownership() {
        let fixture = crate::scanner::selected_mail::tests::quiet_tempdir();
        fs::create_dir_all(fixture.path().join("Library/Caches")).unwrap();
        fs::write(
            fixture.path().join("Library/Caches/com.example.editor"),
            b"one",
        )
        .unwrap();
        let scan = scan_selected_related(
            &fixture.path().canonicalize().unwrap(),
            &app(),
            true,
            &|| false,
        );
        assert_eq!(scan.candidates[0].ownership, LeftoverOwnership::Ambiguous);
        let mut synthetic_id = app();
        synthetic_id.bundle_id = "com.unknown.app".into();
        fs::write(
            fixture.path().join("Library/Caches/com.unknown.app"),
            b"not verified",
        )
        .unwrap();
        let scan = scan_selected_related(
            &fixture.path().canonicalize().unwrap(),
            &synthetic_id,
            false,
            &|| false,
        );
        assert_eq!(scan.candidates[0].ownership, LeftoverOwnership::Ambiguous);
    }

    #[test]
    fn partial_access_and_cancellation_never_become_empty_complete() {
        let fixture = crate::scanner::selected_mail::tests::quiet_tempdir();
        fs::create_dir_all(fixture.path().join("Library/Caches")).unwrap();
        fs::write(
            fixture.path().join("Library/Caches/com.example.editor"),
            b"one",
        )
        .unwrap();
        fs::write(
            fixture.path().join("Library/Preferences"),
            b"not a directory",
        )
        .unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let scan = scan_selected_related(&root, &app(), false, &|| false);
        assert_eq!(scan.candidates.len(), 1);
        assert!(scan
            .issues
            .iter()
            .any(|issue| issue.access == RelatedAccess::Inaccessible));
        let cancelled = scan_selected_related(&root, &app(), false, &|| true);
        assert!(cancelled.cancelled);
        assert!(cancelled.candidates.is_empty());

        let checks = std::cell::Cell::new(0);
        let interrupted = scan_selected_related(&root, &app(), false, &|| {
            checks.set(checks.get() + 1);
            checks.get() > 2
        });
        assert!(interrupted.cancelled);
        assert_eq!(interrupted.candidates.len(), 1);
    }

    #[test]
    fn inaccessible_only_is_not_a_zero_item_success() {
        let fixture = crate::scanner::selected_mail::tests::quiet_tempdir();
        fs::create_dir_all(fixture.path().join("Library")).unwrap();
        fs::write(fixture.path().join("Library/Caches"), b"not a directory").unwrap();
        let scan = scan_selected_related(
            &fixture.path().canonicalize().unwrap(),
            &app(),
            false,
            &|| false,
        );
        assert!(scan.candidates.is_empty());
        assert!(scan
            .issues
            .iter()
            .any(|issue| issue.access == RelatedAccess::Inaccessible));
        assert_eq!(
            io_access(&std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
            RelatedAccess::PermissionRequired
        );
    }

    #[cfg(unix)]
    #[test]
    fn category_symlink_cannot_escape_selected_root() {
        use std::os::unix::fs::symlink;
        let fixture = crate::scanner::selected_mail::tests::quiet_tempdir();
        let root = fixture.path().join("selected");
        let outside = fixture.path().join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(outside.join("Caches")).unwrap();
        fs::write(outside.join("Caches/com.example.editor"), b"outside").unwrap();
        symlink(&outside, root.join("Library")).unwrap();
        let scan = scan_selected_related(&root.canonicalize().unwrap(), &app(), false, &|| false);
        assert!(scan.candidates.is_empty());
        assert!(scan
            .issues
            .iter()
            .any(|issue| issue.access == RelatedAccess::Protected));
    }

    #[test]
    fn unrelated_folder_named_caches_is_not_an_app_cache() {
        let fixture = crate::scanner::selected_mail::tests::quiet_tempdir();
        let root = fixture.path().join("Caches");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("com.example.editor"), b"not an app cache").unwrap();
        let scan = scan_selected_related(&root.canonicalize().unwrap(), &app(), false, &|| false);
        assert!(scan.candidates.is_empty());
    }
}
