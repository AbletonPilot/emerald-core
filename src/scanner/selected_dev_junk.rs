//! Selected-folder developer caches. No implicit home traversal.
use super::dev_junk::DevJunkCategory;
use super::filesystem_inventory::open_descriptor_child;
use crate::cleaner::FileIdentity;
use std::fs::File;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const IDS: [&str; 23] = [
    "xcode-derived-data",
    "xcode-device-support",
    "core-simulator-cache",
    "cocoapods",
    "swift-pm",
    "npm-cache",
    "yarn-cache",
    "pnpm-store",
    "bun-cache",
    "cargo-registry",
    "go-build-cache",
    "go-mod-cache",
    "gradle-cache",
    "jetbrains-cache",
    "xcode-caches",
    "xcode-documentation-cache",
    "xcode-test-devices",
    "homebrew-cache",
    "deno-cache",
    "vscode-cache",
    "cursor-cache",
    "zed-cache",
    "playwright-browsers",
];

/// Entries read in one scan; category folders are walked whole so each size is exact.
const ENTRY_LIMIT: u64 = crate::cleaner::MAX_DELETION_TREE_ENTRIES;

pub(crate) type Candidate = super::cache_contents::Part;

/// One category folder (DerivedData, the npm cache, …): everything in it is cleaned and the
/// folder itself stays, so the tool need not make it again.
#[derive(Debug)]
pub(crate) struct Unit {
    pub category_id: &'static str,
    pub folder: PathBuf,
    /// Everything inside, as the largest parts the central path removes at once.
    pub members: Vec<Candidate>,
    /// Items left in place: a lock or journal (the tool may be using the cache), a link,
    /// special or hard-linked file, or an unreadable folder.
    pub kept: u64,
}

impl Unit {
    pub fn size(&self) -> u64 {
        self.members.iter().map(|member| member.size).sum()
    }

    pub fn files(&self) -> u64 {
        self.members.iter().map(|member| member.files).sum()
    }
}

#[derive(Default)]
pub(crate) struct Outcome {
    pub units: Vec<Unit>,
    pub reviewed: u64,
    pub unavailable: u64,
    pub skipped: u64,
    pub cancelled: bool,
    pub identity_changed: bool,
    pub entry_limit: bool,
}

pub(crate) fn scan(
    root: &Path,
    identity: &FileIdentity,
    external: Option<&str>,
    cancel: impl FnMut() -> bool,
    progress: impl FnMut(u64),
) -> anyhow::Result<Outcome> {
    scan_within(root, identity, external, ENTRY_LIMIT, cancel, progress)
}

fn scan_within(
    root: &Path,
    identity: &FileIdentity,
    external: Option<&str>,
    entry_limit: u64,
    mut cancel: impl FnMut() -> bool,
    mut progress: impl FnMut(u64),
) -> anyhow::Result<Outcome> {
    let roots = cache_roots(root, external)?;
    let held = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(root)?;
    let mut outcome = Outcome::default();
    if !identity.matches_scope_root(&FileIdentity::from_metadata(&held.metadata()?)) {
        outcome.identity_changed = true;
        return Ok(outcome);
    }
    progress(0);
    let keep: super::cache_contents::Keep = &|name, _, _| is_journal_or_lock(name);
    let mut walk = super::cache_contents::Walk::new(entry_limit, &mut cancel, &mut progress);
    for (relative, category_id) in roots {
        if walk.stopped() {
            break;
        }
        let handle = match open_relative(&held, &relative) {
            Ok(Some(handle)) => handle,
            Ok(None) => {
                outcome.skipped += 1;
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                outcome.unavailable += 1;
                continue;
            }
        };
        let metadata = handle.metadata()?;
        if !metadata.is_dir() || !identity.same_volume(&FileIdentity::from_metadata(&metadata)) {
            outcome.skipped += 1;
            continue;
        }
        let folder = root.join(&relative);
        // A folder the walk could not finish is not offered: its size would not be true.
        let Some(contents) =
            super::cache_contents::folder_contents(&handle, &folder, identity, keep, &mut walk)
        else {
            break;
        };
        if !contents.parts.is_empty() {
            outcome.units.push(Unit {
                category_id,
                folder,
                members: contents.parts,
                kept: contents.kept,
            });
        }
    }
    outcome.reviewed = walk.reviewed;
    outcome.unavailable += walk.unavailable;
    match walk.stop {
        Some(super::cache_contents::Stop::Cancelled) => outcome.cancelled = true,
        Some(super::cache_contents::Stop::Budget) => outcome.entry_limit = true,
        None => {}
    }
    if std::fs::symlink_metadata(root)
        .ok()
        .is_none_or(|m| !identity.matches_scope_root(&FileIdentity::from_metadata(&m)))
    {
        outcome.identity_changed = true;
        outcome.units.clear();
    }
    outcome.units.sort_by(|a, b| {
        b.size()
            .cmp(&a.size())
            .then_with(|| a.folder.cmp(&b.folder))
    });
    progress(outcome.reviewed);
    Ok(outcome)
}

/// The existing category allowlist is the only source of candidate locations.
pub(crate) fn cache_roots(
    root: &Path,
    external: Option<&str>,
) -> anyhow::Result<Vec<(PathBuf, &'static str)>> {
    let mut roots = Vec::new();
    for (category, id) in DevJunkCategory::ALL.iter().zip(IDS) {
        for path in category.relative_paths() {
            if let Some(relative) = path.strip_prefix("Library/") {
                if external.is_none() {
                    roots.push((PathBuf::from(relative), id));
                }
            } else if external == Some(id) && root.ends_with(path) {
                roots.push((PathBuf::new(), id));
            }
        }
    }
    anyhow::ensure!(
        !roots.is_empty()
            && (external.is_some() || root.file_name().is_some_and(|name| name == "Library")),
        "Select the expected developer cache folder"
    );
    Ok(roots)
}

/// SQLite journals and lock files belong to a cache that may be open right now; moving them
/// can break the tool using it, so they are never offered.
fn is_journal_or_lock(name: &std::ffi::OsStr) -> bool {
    let name = name.as_encoded_bytes();
    [b"-wal".as_slice(), b"-shm", b"-journal", b".lock"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || name.eq_ignore_ascii_case(b"lock")
}

pub(crate) fn open_relative(root: &File, relative: &Path) -> std::io::Result<Option<File>> {
    let mut handle = root.try_clone()?;
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        match open_descriptor_child(&handle, name)? {
            Some(next) => handle = next,
            None => return Ok(None),
        }
    }
    Ok(Some(handle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scanned(root: &Path) -> Outcome {
        scan(
            root,
            &FileIdentity::capture(root).unwrap(),
            None,
            || false,
            |_| {},
        )
        .unwrap()
    }

    #[test]
    fn selected_dev_junk_publishes_only_allowlisted_folders_and_keeps_links() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().join("Library");
        let cache = library.join("Developer/Xcode/DerivedData/a.cache");
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::fs::write(&cache, b"1234").unwrap();
        std::fs::create_dir_all(library.join("Developer/Xcode/Archives")).unwrap();
        std::fs::write(library.join("Developer/Xcode/Archives/keep"), b"keep").unwrap();
        let outside = temp.path().join("outside");
        std::fs::write(&outside, b"private").unwrap();
        std::os::unix::fs::symlink(&outside, cache.with_file_name("link")).unwrap();
        let result = scanned(&library);
        assert_eq!(result.units.len(), 1);
        let unit = &result.units[0];
        assert_eq!(unit.category_id, "xcode-derived-data");
        assert_eq!(unit.folder, library.join("Developer/Xcode/DerivedData"));
        assert_eq!(
            unit.members.iter().map(|m| &m.path).collect::<Vec<_>>(),
            [&cache]
        );
        assert_eq!(unit.size(), 4);
        assert_eq!(unit.kept, 1, "the link stays");
    }

    /// The whole category folder is cleaned, whatever its size: no "largest files only".
    #[test]
    fn a_category_folder_is_one_unit_holding_everything_inside_it() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        let derived = root.join("Developer/Xcode/DerivedData");
        for index in 0..2_050_usize {
            let entry = derived.join(format!("App-{}/Build/{index}.o", index % 4));
            std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
            std::fs::write(entry, vec![0; index % 97 + 1]).unwrap();
        }
        let pods = root.join("Caches/CocoaPods");
        std::fs::create_dir_all(&pods).unwrap();
        std::fs::write(pods.join("pod"), b"12345").unwrap();

        let result = scanned(&root);

        let unit = result
            .units
            .iter()
            .find(|unit| unit.category_id == "xcode-derived-data")
            .unwrap();
        assert_eq!(unit.members.len(), 4, "one per project folder");
        assert_eq!(
            unit.size(),
            (0..2_050_usize).map(|i| (i % 97 + 1) as u64).sum::<u64>()
        );
        assert_eq!(unit.files(), 2_050);
        assert!(result
            .units
            .iter()
            .any(|unit| unit.category_id == "cocoapods"));
        assert!(!result.entry_limit);
    }

    /// A lock or journal means the tool may be using the cache: it stays, everything else goes.
    #[test]
    fn locks_and_journals_stay_and_everything_around_them_goes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        let pods = root.join("Caches/CocoaPods");
        std::fs::create_dir_all(pods.join("db")).unwrap();
        std::fs::write(pods.join("db/index.sqlite"), b"rows").unwrap();
        std::fs::write(pods.join("db/index.sqlite-wal"), b"wal").unwrap();
        std::fs::write(pods.join("pods.lock"), b"lock").unwrap();
        std::fs::create_dir_all(pods.join("Specs")).unwrap();
        std::fs::write(pods.join("Specs/a.json"), b"spec").unwrap();

        let result = scanned(&root);

        let unit = &result.units[0];
        let mut members: Vec<_> = unit.members.iter().map(|m| m.path.clone()).collect();
        members.sort();
        assert_eq!(members, [pods.join("Specs"), pods.join("db/index.sqlite")]);
        assert_eq!(unit.kept, 2);
    }

    /// Past the bound for removing at once, a child is split into parts rather than left.
    #[test]
    fn a_child_too_large_to_delete_at_once_is_split() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        let pods = root.join("Caches/CocoaPods");
        std::fs::create_dir_all(pods.join("huge")).unwrap();
        std::fs::File::create(pods.join("huge/blob"))
            .unwrap()
            .set_len(17 * 1024 * 1024 * 1024)
            .unwrap();
        std::fs::write(pods.join("small"), b"s").unwrap();

        let result = scanned(&root);

        let unit = &result.units[0];
        let mut members: Vec<_> = unit.members.iter().map(|m| m.path.clone()).collect();
        members.sort();
        assert_eq!(members, [pods.join("huge/blob"), pods.join("small")]);
        assert_eq!(unit.kept, 0);
    }

    #[test]
    fn selected_dev_junk_external_categories_are_explicit_and_all_fourteen_exist() {
        let temp = tempfile::tempdir().unwrap();
        let paths = [
            (
                "Library/Developer/Xcode/DerivedData",
                None,
                "xcode-derived-data",
            ),
            (
                "Library/Developer/Xcode/iOS DeviceSupport",
                None,
                "xcode-device-support",
            ),
            (
                "Library/Developer/CoreSimulator/Caches",
                None,
                "core-simulator-cache",
            ),
            ("Library/Caches/CocoaPods", None, "cocoapods"),
            ("Library/Caches/org.swift.swiftpm", None, "swift-pm"),
            (".npm/_cacache", Some("npm-cache"), "npm-cache"),
            (".cache/yarn", Some("yarn-cache"), "yarn-cache"),
            (".pnpm-store", Some("pnpm-store"), "pnpm-store"),
            (".bun/install/cache", Some("bun-cache"), "bun-cache"),
            (
                ".cargo/registry/cache",
                Some("cargo-registry"),
                "cargo-registry",
            ),
            ("Library/Caches/go-build", None, "go-build-cache"),
            (
                "go/pkg/mod/cache/download",
                Some("go-mod-cache"),
                "go-mod-cache",
            ),
            (".gradle/caches", Some("gradle-cache"), "gradle-cache"),
            ("Library/Caches/JetBrains", None, "jetbrains-cache"),
        ];
        for (path, external, category) in paths {
            let cache = temp.path().join(path);
            std::fs::create_dir_all(&cache).unwrap();
            std::fs::write(cache.join("one"), b"1234").unwrap();
            let root = if external.is_some() {
                cache
            } else {
                temp.path().join("Library")
            };
            let result = scan(
                &root,
                &FileIdentity::capture(&root).unwrap(),
                external,
                || false,
                |_| {},
            )
            .unwrap();
            assert!(
                result.units.iter().any(|unit| unit.category_id == category),
                "{category}"
            );
        }
        let root = temp.path().join("Library");
        assert!(scan(
            &root,
            &FileIdentity::capture(&root).unwrap(),
            Some("npm-cache"),
            || false,
            |_| {}
        )
        .is_err());
        assert!(scan(
            temp.path(),
            &FileIdentity::capture(temp.path()).unwrap(),
            None,
            || false,
            |_| {}
        )
        .is_err());
    }

    #[test]
    fn selected_dev_junk_rejects_intermediate_symlinks_hardlinks_and_stale_roots() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(outside.join("Xcode/DerivedData")).unwrap();
        std::fs::write(outside.join("Xcode/DerivedData/keep"), b"keep").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("Developer")).unwrap();
        let cache = root.join("Caches/CocoaPods");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::hard_link(
            outside.join("Xcode/DerivedData/keep"),
            cache.join("hardlink"),
        )
        .unwrap();
        let identity = FileIdentity::capture(&root).unwrap();
        let result = scan(&root, &identity, None, || false, |_| {}).unwrap();
        assert!(result.units.is_empty());
        std::fs::rename(&root, temp.path().join("old")).unwrap();
        std::fs::create_dir(&root).unwrap();
        assert!(
            scan(&root, &identity, None, || false, |_| {})
                .unwrap()
                .identity_changed
        );
    }

    #[test]
    fn selected_dev_junk_cancellation_and_missing_optional_caches_are_distinct() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        std::fs::create_dir(&root).unwrap();
        let identity = FileIdentity::capture(&root).unwrap();
        assert!(
            scan(&root, &identity, None, || true, |_| {})
                .unwrap()
                .cancelled
        );
        assert_eq!(
            scan(&root, &identity, None, || false, |_| {})
                .unwrap()
                .unavailable,
            0
        );
        std::fs::remove_dir(&root).unwrap();
        assert!(scan(&root, &identity, None, || false, |_| {}).is_err());
    }

    /// A folder the walk could not finish is not offered: its size would not be true.
    #[test]
    fn selected_dev_junk_entry_budget_is_partial() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        let cache = root.join("Caches/CocoaPods");
        std::fs::create_dir_all(&cache).unwrap();
        for index in 0..8 {
            std::fs::write(cache.join(index.to_string()), b"1").unwrap();
        }
        let result = scan_within(
            &root,
            &FileIdentity::capture(&root).unwrap(),
            None,
            3,
            || false,
            |_| {},
        )
        .unwrap();
        assert!(result.entry_limit);
        assert_eq!(result.reviewed, 3);
        assert!(result.units.is_empty());
    }

    #[test]
    fn selected_dev_junk_denied_optional_cache_is_unavailable_not_empty_success() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Library");
        let cache = root.join("Caches/CocoaPods");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("private"), b"keep").unwrap();
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o000)).unwrap();
        let result = scanned(&root);
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(result.unavailable, 1);
        assert!(result.units.is_empty());
    }
}
