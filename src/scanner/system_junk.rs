//! App Store System Junk scanner.
//!
//! The product boundary is a user-selected `Library` directory. Only the
//! `Caches` and `Logs` children are eligible; raw paths stay crate-internal.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::path::Path;

use anyhow::Result;

use super::cache_contents::{file_part, folder_contents, Keep, Stop, Walk};
use super::filesystem_inventory::{open_descriptor_child, DescriptorDirectory};
use crate::cleaner::FileIdentity;
use crate::scanner::JunkDetector;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum SelectedSystemJunkCategory {
    UserCache,
    UserLog,
}

pub(crate) type SelectedSystemJunkCandidate = super::cache_contents::Part;

/// One app folder under Caches or Logs, or the loose files directly there: everything in it is
/// cleaned and the folder itself stays, so the app need not make it again.
#[derive(Debug, Clone)]
pub(crate) struct SelectedSystemJunkUnit {
    pub(crate) category: SelectedSystemJunkCategory,
    /// The folder directly under Caches or Logs; empty for the loose files there.
    pub(crate) owner: std::ffi::OsString,
    /// Everything inside, as the largest parts the central path removes at once.
    pub(crate) members: Vec<SelectedSystemJunkCandidate>,
    /// Items left in place: app state (databases, sync and index stores, files written in the
    /// last hour), a link, special or hard-linked file, or an unreadable folder.
    pub(crate) kept: u64,
}

impl SelectedSystemJunkUnit {
    pub(crate) fn size(&self) -> u64 {
        self.members.iter().map(|member| member.size).sum()
    }

    pub(crate) fn files(&self) -> u64 {
        self.members.iter().map(|member| member.files).sum()
    }
}

/// Entries read in one scan; caches are walked whole so each folder's size is exact.
const ENTRY_LIMIT: usize = crate::cleaner::MAX_DELETION_TREE_ENTRIES as usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectedSystemJunkBudget {
    max_entries: usize,
}

impl SelectedSystemJunkBudget {
    pub(crate) fn new(max_entries: usize) -> Self {
        Self { max_entries }
    }

    pub(crate) fn max_entries(self) -> u64 {
        self.max_entries as u64
    }
}

impl Default for SelectedSystemJunkBudget {
    fn default() -> Self {
        Self::new(ENTRY_LIMIT)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SelectedSystemJunkCoverage {
    pub(crate) reviewed_entries: u64,
    pub(crate) unavailable_entries: u64,
    pub(crate) skipped_entries: u64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SelectedSystemJunkOutcome {
    pub(crate) units: Vec<SelectedSystemJunkUnit>,
    pub(crate) coverage: SelectedSystemJunkCoverage,
    pub(crate) cancelled: bool,
    pub(crate) input_unavailable: bool,
    pub(crate) identity_changed: bool,
    pub(crate) entry_budget_exceeded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectedSystemJunkProgress {
    pub(crate) reviewed_entries: u64,
}

pub(crate) struct SelectedSystemJunkScanner;

impl SelectedSystemJunkScanner {
    pub(crate) fn scan_selected_library_controlled<C, P>(
        selected_library: &Path,
        expected_root_identity: &FileIdentity,
        budget: SelectedSystemJunkBudget,
        mut is_cancelled: C,
        mut on_progress: P,
    ) -> Result<SelectedSystemJunkOutcome>
    where
        C: FnMut() -> bool,
        P: FnMut(SelectedSystemJunkProgress),
    {
        let mut outcome = SelectedSystemJunkOutcome::default();
        on_progress(SelectedSystemJunkProgress {
            reviewed_entries: 0,
        });
        if is_cancelled() {
            outcome.cancelled = true;
            return Ok(outcome);
        }

        let held_root = open_selected_root_no_follow(selected_library)?;
        let opened_identity = FileIdentity::from_metadata(&held_root.metadata()?);
        if !expected_root_identity.matches_scope_root(&opened_identity) {
            outcome.identity_changed = true;
            return Ok(outcome);
        }

        // Dev Junk owns these allowlisted locations. Reuse its core policy so
        // combined scans never publish the same file under two authorities.
        let developer_roots = super::selected_dev_junk::cache_roots(selected_library, None)?
            .into_iter()
            .map(|(relative, _)| selected_library.join(relative))
            .collect::<Vec<_>>();

        // Caches hold app state to keep (databases, sync stores, files written in the last hour);
        // logs hold none.
        let keep_cache: Keep = &|_, path, metadata| {
            if metadata.is_dir() {
                JunkDetector::is_vital_cache_folder(path)
            } else {
                JunkDetector::is_vital_cache(path)
            }
        };
        let keep_log: Keep = &|_, _, _| false;
        let mut cancel = || is_cancelled();
        let mut progress = |reviewed_entries| {
            on_progress(SelectedSystemJunkProgress { reviewed_entries });
        };
        let mut walk = Walk::new(budget.max_entries(), &mut cancel, &mut progress);
        // Each app folder under Caches or Logs is one unit; the loose files there are another.
        for (child_name, category) in [
            ("Caches", SelectedSystemJunkCategory::UserCache),
            ("Logs", SelectedSystemJunkCategory::UserLog),
        ] {
            if walk.stopped() {
                break;
            }
            let keep = if category == SelectedSystemJunkCategory::UserCache {
                keep_cache
            } else {
                keep_log
            };
            let scan_root = selected_library.join(child_name);
            let listed = open_descriptor_child(&held_root, OsStr::new(child_name))
                .ok()
                .flatten()
                .filter(|root| {
                    root.metadata().is_ok_and(|metadata| {
                        metadata.is_dir()
                            && FileIdentity::from_metadata(&metadata)
                                .same_volume(expected_root_identity)
                    })
                })
                .and_then(|root| {
                    DescriptorDirectory::new(&root)
                        .ok()
                        .map(|list| (root, list))
                });
            let Some((root, mut entries)) = listed else {
                outcome.coverage.unavailable_entries += 1;
                outcome.input_unavailable = true;
                continue;
            };
            let mut loose = SelectedSystemJunkUnit {
                category,
                owner: OsString::new(),
                members: Vec::new(),
                kept: 0,
            };
            loop {
                let name = match entries.next_name() {
                    Ok(Some(name)) => name,
                    Ok(None) => break,
                    Err(_) => {
                        walk.unavailable += 1;
                        break;
                    }
                };
                let path = scan_root.join(&name);
                // Dev Junk owns these locations: no file is offered by both.
                if developer_roots.iter().any(|root| path.starts_with(root)) {
                    continue;
                }
                if !walk.take() {
                    break;
                }
                let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                    walk.unavailable += 1;
                    continue;
                };
                if !metadata.is_dir() {
                    match file_part(&name, &path, &metadata, expected_root_identity, keep) {
                        Some(part) => loose.members.push(part),
                        None => loose.kept += 1,
                    }
                    continue;
                }
                if crate::cleaner::is_stage_name(&name) || keep(&name, &path, &metadata) {
                    loose.kept += 1;
                    continue;
                }
                let identity = FileIdentity::from_metadata(&metadata);
                let Some(folder) =
                    open_descriptor_child(&root, &name)
                        .ok()
                        .flatten()
                        .filter(|folder| {
                            folder.metadata().is_ok_and(|opened| {
                                FileIdentity::from_metadata(&opened) == identity
                            })
                        })
                else {
                    walk.unavailable += 1;
                    continue;
                };
                // A folder the walk could not finish is not offered: its size would not be true.
                let Some(contents) =
                    folder_contents(&folder, &path, expected_root_identity, keep, &mut walk)
                else {
                    break;
                };
                outcome.coverage.skipped_entries += contents.kept;
                if !contents.parts.is_empty() {
                    outcome.units.push(SelectedSystemJunkUnit {
                        category,
                        owner: name,
                        members: contents.parts,
                        kept: contents.kept,
                    });
                }
            }
            outcome.coverage.skipped_entries += loose.kept;
            loose.members.sort_by(|a, b| a.path.cmp(&b.path));
            // Loose files of a root the walk did not finish are not offered either.
            if walk.stop.is_none() && !loose.members.is_empty() {
                outcome.units.push(loose);
            }
        }
        outcome.coverage.reviewed_entries = walk.reviewed;
        outcome.coverage.unavailable_entries += walk.unavailable;
        outcome.input_unavailable |= walk.unavailable > 0;
        match walk.stop {
            Some(Stop::Cancelled) => outcome.cancelled = true,
            Some(Stop::Budget) => outcome.entry_budget_exceeded = true,
            None => {}
        }

        let current_identity = std::fs::symlink_metadata(selected_library)
            .ok()
            .filter(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
            .map(|metadata| FileIdentity::from_metadata(&metadata));
        let held_identity = held_root
            .metadata()
            .ok()
            .map(|metadata| FileIdentity::from_metadata(&metadata));
        if current_identity
            .as_ref()
            .is_none_or(|identity| !expected_root_identity.matches_scope_root(identity))
            || held_identity
                .as_ref()
                .is_none_or(|identity| !expected_root_identity.matches_scope_root(identity))
        {
            outcome.identity_changed = true;
            outcome.units.clear();
        }

        outcome.units.sort_by(|left, right| {
            right
                .size()
                .cmp(&left.size())
                .then_with(|| left.owner.cmp(&right.owner))
        });
        on_progress(SelectedSystemJunkProgress {
            reviewed_entries: outcome.coverage.reviewed_entries,
        });
        Ok(outcome)
    }
}

/// Test fixtures: everything under `root` looks older than the recent-cache guard.
#[cfg(all(test, unix))]
pub(crate) fn age_tree_for_tests(root: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let old = libc::timespec {
        tv_sec: 1_600_000_000,
        tv_nsec: 0,
    };
    for entry in walkdir::WalkDir::new(root).follow_links(false) {
        let entry = entry.unwrap();
        let path = std::ffi::CString::new(entry.path().as_os_str().as_bytes()).unwrap();
        let times = [old, old];
        // SAFETY: a valid NUL-terminated path and two timespecs.
        let result = unsafe {
            libc::utimensat(
                libc::AT_FDCWD,
                path.as_ptr(),
                times.as_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        assert_eq!(result, 0);
    }
}

#[cfg(unix)]
fn open_selected_root_no_follow(root: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root)
}

#[cfg(not(unix))]
fn open_selected_root_no_follow(root: &Path) -> std::io::Result<File> {
    let metadata = std::fs::symlink_metadata(root)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "selected root is not a directory",
        ));
    }
    File::open(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn library_fixture() -> (tempfile::TempDir, PathBuf, FileIdentity) {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        std::fs::create_dir_all(library.join("Caches/com.example.app")).unwrap();
        std::fs::create_dir_all(library.join("Logs")).unwrap();
        std::fs::create_dir_all(library.join("Application Support")).unwrap();
        let identity = FileIdentity::capture(&library).unwrap();
        (temp, library, identity)
    }

    #[cfg(unix)]
    fn make_older_than_cache_guard(path: &Path) {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        let old = libc::timespec {
            tv_sec: 1_600_000_000,
            tv_nsec: 0,
        };
        let times = [old, old];
        let result = unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), times.as_ptr(), 0) };
        assert_eq!(result, 0);
    }

    #[cfg(not(unix))]
    fn make_older_than_cache_guard(_path: &Path) {}

    fn scan(library: &Path, identity: &FileIdentity) -> SelectedSystemJunkOutcome {
        SelectedSystemJunkScanner::scan_selected_library_controlled(
            library,
            identity,
            SelectedSystemJunkBudget::default(),
            || false,
            |_| {},
        )
        .unwrap()
    }

    fn unit<'a>(outcome: &'a SelectedSystemJunkOutcome, owner: &str) -> &'a SelectedSystemJunkUnit {
        outcome
            .units
            .iter()
            .find(|unit| unit.owner == owner)
            .unwrap_or_else(|| panic!("no unit for {owner:?}"))
    }

    fn member_paths(outcome: &SelectedSystemJunkOutcome) -> Vec<PathBuf> {
        outcome
            .units
            .iter()
            .flat_map(|unit| unit.members.iter().map(|member| member.path.clone()))
            .collect()
    }

    #[test]
    fn developer_cache_inventory_does_not_overlap_system_junk() {
        let (_temp, library, _) = library_fixture();
        let generic = library.join("Caches/com.example.app/cache.bin");
        let similarly_named = library.join("Caches/CocoaPods-other/cache.bin");
        let developer = library.join("Caches/CocoaPods/cache.bin");
        let xcode = library.join("Developer/Xcode/DerivedData/build.bin");
        for (path, bytes) in [
            (&generic, 3),
            (&similarly_named, 5),
            (&developer, 7),
            (&xcode, 11),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![b'x'; bytes]).unwrap();
        }
        age_tree_for_tests(&library.join("Caches"));
        let identity = FileIdentity::capture(&library).unwrap();
        let junk = scan(&library, &identity);
        let dev =
            crate::scanner::selected_dev_junk::scan(&library, &identity, None, || false, |_| {})
                .unwrap();
        let junk_paths = member_paths(&junk);
        let dev_paths: Vec<_> = dev
            .units
            .iter()
            .flat_map(|unit| unit.members.iter().map(|member| member.path.clone()))
            .collect();
        assert!(junk_paths.contains(&generic));
        assert!(junk_paths.contains(&similarly_named));
        assert!(dev_paths.contains(&developer));
        assert!(dev_paths.contains(&xcode));
        assert!(junk_paths
            .iter()
            .all(|path| dev_paths.iter().all(|other| !other.starts_with(path))));
        assert_eq!(
            junk.units
                .iter()
                .map(SelectedSystemJunkUnit::size)
                .sum::<u64>()
                + dev.units.iter().map(|unit| unit.size()).sum::<u64>(),
            26
        );
    }

    #[test]
    fn selected_library_includes_only_cache_and_log_files() {
        let (_temp, library, identity) = library_fixture();
        let cache = library.join("Caches/com.example.app/cache.bin");
        let log = library.join("Logs/app.log");
        let excluded = library.join("Application Support/private.data");
        std::fs::write(&cache, b"cache").unwrap();
        std::fs::write(&log, b"log").unwrap();
        std::fs::write(&excluded, b"private").unwrap();
        age_tree_for_tests(&library.join("Caches"));

        let outcome = scan(&library, &identity);

        assert_eq!(outcome.units.len(), 2);
        let app = unit(&outcome, "com.example.app");
        assert_eq!(app.category, SelectedSystemJunkCategory::UserCache);
        assert_eq!(
            app.members.iter().map(|m| &m.path).collect::<Vec<_>>(),
            [&cache]
        );
        let loose = unit(&outcome, "");
        assert_eq!(loose.category, SelectedSystemJunkCategory::UserLog);
        assert_eq!(
            loose.members.iter().map(|m| &m.path).collect::<Vec<_>>(),
            [&log]
        );
        assert!(!member_paths(&outcome).contains(&excluded));
        assert!(!outcome.input_unavailable);
        assert!(!outcome.identity_changed);
    }

    /// The whole folder is cleaned (its folder stays), whatever its size: no "largest files only".
    #[test]
    fn an_app_folder_is_one_unit_holding_everything_inside_it() {
        let (_temp, library, identity) = library_fixture();
        let big = library.join("Caches/com.big.app");
        for index in 0..2_500 {
            let path = big.join(format!("data/{}/{index}.bin", index % 5));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![1_u8; 1 + index % 7]).unwrap();
        }
        std::fs::write(big.join("top.bin"), b"top").unwrap();
        let small = library.join("Caches/com.small.app/one.bin");
        std::fs::create_dir_all(small.parent().unwrap()).unwrap();
        std::fs::write(&small, b"x").unwrap();
        age_tree_for_tests(&library.join("Caches"));

        let outcome = scan(&library, &identity);

        let app = unit(&outcome, "com.big.app");
        let mut members: Vec<_> = app.members.iter().map(|m| m.path.clone()).collect();
        members.sort();
        assert_eq!(members, [big.join("data"), big.join("top.bin")]);
        let expected: u64 = (0..2_500_u64).map(|index| 1 + index % 7).sum::<u64>() + 3;
        assert_eq!(app.size(), expected);
        assert_eq!(app.files(), 2_501);
        assert_eq!(app.kept, 0);
        assert_eq!(unit(&outcome, "com.small.app").size(), 1);
        assert!(!outcome.entry_budget_exceeded);
    }

    #[test]
    fn selected_library_excludes_vital_cache_state() {
        let (_temp, library, identity) = library_fixture();
        let vital = library.join("Caches/com.example.app/state.sqlite");
        std::fs::write(&vital, b"state").unwrap();
        make_older_than_cache_guard(&vital);

        let outcome = scan(&library, &identity);

        assert!(outcome.units.is_empty());
        assert_eq!(outcome.coverage.skipped_entries, 1);
    }

    /// App state deep inside a folder stays; everything around it still goes.
    #[test]
    fn app_state_stays_and_everything_around_it_goes() {
        let (_temp, library, identity) = library_fixture();
        let app = library.join("Caches/com.example.app");
        std::fs::create_dir_all(app.join("db")).unwrap();
        std::fs::write(app.join("db/state.sqlite"), b"state").unwrap();
        std::fs::write(app.join("db/other.bin"), b"o").unwrap();
        std::fs::create_dir_all(app.join("tmp")).unwrap();
        std::fs::write(app.join("tmp/a.bin"), b"aa").unwrap();
        std::fs::write(app.join("b.bin"), b"bbb").unwrap();
        age_tree_for_tests(&library.join("Caches"));

        let outcome = scan(&library, &identity);

        let found = unit(&outcome, "com.example.app");
        let mut members: Vec<_> = found.members.iter().map(|m| m.path.clone()).collect();
        members.sort();
        assert_eq!(
            members,
            [app.join("b.bin"), app.join("db/other.bin"), app.join("tmp")]
        );
        assert_eq!(found.kept, 1);
        assert_eq!(found.size(), 6);
    }

    /// A folder past the bound for deleting at once is split into parts that fit.
    #[test]
    fn a_child_too_large_to_delete_at_once_is_split() {
        let (_temp, library, identity) = library_fixture();
        let app = library.join("Caches/com.example.app");
        std::fs::create_dir_all(app.join("huge")).unwrap();
        let sparse = std::fs::File::create(app.join("huge/blob.bin")).unwrap();
        sparse.set_len(17 * 1024 * 1024 * 1024).unwrap();
        std::fs::write(app.join("small.bin"), b"s").unwrap();
        age_tree_for_tests(&library.join("Caches"));

        let outcome = scan(&library, &identity);

        let found = unit(&outcome, "com.example.app");
        let mut members: Vec<_> = found.members.iter().map(|m| m.path.clone()).collect();
        members.sort();
        assert_eq!(members, [app.join("huge/blob.bin"), app.join("small.bin")]);
        assert_eq!(found.kept, 0);
    }

    #[test]
    fn loose_files_in_logs_are_one_unit() {
        let (_temp, library, identity) = library_fixture();
        for name in ["a.log", "b.log"] {
            std::fs::write(library.join("Logs").join(name), b"log").unwrap();
        }

        let outcome = scan(&library, &identity);

        let loose = unit(&outcome, "");
        assert_eq!(loose.members.len(), 2);
        assert_eq!(loose.size(), 6);
        assert_eq!(loose.files(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn selected_library_does_not_follow_symlinks() {
        use std::os::unix::fs::symlink;

        let (temp, library, identity) = library_fixture();
        let outside = temp.path().join("outside.log");
        std::fs::write(&outside, b"private").unwrap();
        symlink(&outside, library.join("Logs/linked.log")).unwrap();

        let outcome = scan(&library, &identity);

        assert!(outcome.units.is_empty());
        assert_eq!(outcome.coverage.skipped_entries, 1);
    }

    #[test]
    fn selected_library_reports_missing_review_roots_instead_of_empty_success() {
        let temp = tempfile::tempdir().unwrap();
        let selected = temp.path().join("Library");
        std::fs::create_dir(&selected).unwrap();
        let identity = FileIdentity::capture(&selected).unwrap();

        let outcome = scan(&selected, &identity);

        assert!(outcome.units.is_empty());
        assert!(outcome.input_unavailable);
        assert_eq!(outcome.coverage.unavailable_entries, 2);
    }

    /// A folder the walk could not finish is not offered: its size would not be true.
    #[test]
    fn selected_library_enforces_the_entry_budget() {
        let (_temp, library, identity) = library_fixture();
        let app = library.join("Caches/com.example.app");
        for index in 0..8 {
            std::fs::write(app.join(format!("{index}.bin")), b"bin").unwrap();
        }

        let entry_limited = SelectedSystemJunkScanner::scan_selected_library_controlled(
            &library,
            &identity,
            SelectedSystemJunkBudget::new(4),
            || false,
            |_| {},
        )
        .unwrap();
        assert!(entry_limited.entry_budget_exceeded);
        assert!(entry_limited.coverage.reviewed_entries <= 4);
        assert!(entry_limited.units.is_empty());
    }

    #[test]
    fn selected_library_cancellation_stops_inside_the_walk() {
        let (_temp, library, identity) = library_fixture();
        for index in 0..64 {
            std::fs::write(library.join(format!("Logs/{index}.log")), b"log").unwrap();
        }
        let polls = AtomicUsize::new(0);

        let outcome = SelectedSystemJunkScanner::scan_selected_library_controlled(
            &library,
            &identity,
            SelectedSystemJunkBudget::default(),
            || polls.fetch_add(1, Ordering::SeqCst) >= 4,
            |_| {},
        )
        .unwrap();

        assert!(outcome.cancelled);
        assert!(outcome.coverage.reviewed_entries < 64);
    }
}
