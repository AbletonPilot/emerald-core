//! Everything inside a cache folder, as the largest parts the central path can remove at once.
//!
//! A folder that fits the permanent-removal bound and holds nothing that must stay is one part;
//! otherwise each thing inside it is considered on its own. Files are only stat-ed, never
//! opened, and links are never followed.

use super::filesystem_inventory::{open_descriptor_child, DescriptorDirectory};
use crate::cleaner::FileIdentity;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Deeper than this, a folder is left in place rather than walked.
const MAX_DEPTH: usize = 128;
const PROGRESS_INTERVAL: u64 = 64;

/// One item removed whole: a file, or a folder with everything inside it.
#[derive(Debug, Clone)]
pub(crate) struct Part {
    pub(crate) path: PathBuf,
    /// Logical bytes of the file, or of every file inside the folder.
    pub(crate) size: u64,
    /// Regular files: 1 for a file, every file inside a folder.
    pub(crate) files: u64,
    pub(crate) identity: FileIdentity,
}

/// What a folder holds, as parts, and how many items inside it stay in place.
#[derive(Debug, Default)]
pub(crate) struct Contents {
    pub(crate) parts: Vec<Part>,
    pub(crate) kept: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    Cancelled,
    /// The scan read as many entries as it may.
    Budget,
}

/// One scan's entry budget, counters and Stop.
pub(crate) struct Walk<'a> {
    remaining: u64,
    pub(crate) reviewed: u64,
    pub(crate) unavailable: u64,
    pub(crate) stop: Option<Stop>,
    cancel: &'a mut dyn FnMut() -> bool,
    progress: &'a mut dyn FnMut(u64),
}

impl<'a> Walk<'a> {
    pub(crate) fn new(
        entries: u64,
        cancel: &'a mut dyn FnMut() -> bool,
        progress: &'a mut dyn FnMut(u64),
    ) -> Self {
        Self {
            remaining: entries,
            reviewed: 0,
            unavailable: 0,
            stop: None,
            cancel,
            progress,
        }
    }

    /// True once the scan must stop; asks whether Stop was pressed.
    pub(crate) fn stopped(&mut self) -> bool {
        if self.stop.is_none() && (self.cancel)() {
            self.stop = Some(Stop::Cancelled);
        }
        self.stop.is_some()
    }

    /// Counts one entry read; false once the scan must stop (Stop or the budget).
    pub(crate) fn take(&mut self) -> bool {
        if (self.cancel)() {
            self.stop = Some(Stop::Cancelled);
            return false;
        }
        if self.remaining == 0 {
            self.stop = Some(Stop::Budget);
            return false;
        }
        self.remaining -= 1;
        self.reviewed += 1;
        if self.reviewed.is_multiple_of(PROGRESS_INTERVAL) {
            (self.progress)(self.reviewed);
        }
        true
    }
}

/// Decides that an item (by name, path or metadata) must stay: a lock, a journal, app state.
pub(crate) type Keep<'k> = &'k dyn Fn(&OsStr, &Path, &Metadata) -> bool;

/// A file directly in a folder: the part it is, or None when it stays (a link, a special or
/// hard-linked file, another volume, or one `keep` names).
pub(crate) fn file_part(
    name: &OsStr,
    path: &Path,
    metadata: &Metadata,
    volume: &FileIdentity,
    keep: Keep,
) -> Option<Part> {
    let identity = FileIdentity::from_metadata(metadata);
    // A hard-linked file frees nothing while another link remains and belongs there too.
    (metadata.is_file()
        && metadata.nlink() == 1
        && identity.same_volume(volume)
        && !crate::cleaner::is_stage_name(name)
        && !keep(name, path, metadata))
    .then(|| Part {
        path: path.to_path_buf(),
        size: metadata.len(),
        files: 1,
        identity,
    })
}

/// Everything inside `folder` (already opened without following links) as parts; the folder
/// itself stays. None when the walk stopped before the folder was fully read.
pub(crate) fn folder_contents(
    folder: &File,
    path: &Path,
    volume: &FileIdentity,
    keep: Keep,
    walk: &mut Walk,
) -> Option<Contents> {
    let children = children(folder, path, volume, keep, 1, walk)?;
    let mut contents = split(children);
    // Listing order is arbitrary; a fixed order keeps cleanups and receipts reproducible.
    contents.parts.sort_by(|a, b| a.path.cmp(&b.path));
    Some(contents)
}

enum Child {
    /// Removed whole, with how many entries it holds.
    Whole(Part, u64),
    /// Holds something that stays, or is too large to remove at once: its own parts.
    Split(Contents),
    /// Stays in place.
    Kept,
    /// A link: removed with the folder holding it, never followed; stays when that folder splits.
    Link,
    /// Gone since it was listed.
    Gone,
}

fn children(
    folder: &File,
    path: &Path,
    volume: &FileIdentity,
    keep: Keep,
    depth: usize,
    walk: &mut Walk,
) -> Option<Vec<Child>> {
    let mut children = Vec::new();
    let Ok(mut entries) = DescriptorDirectory::new(folder) else {
        walk.unavailable += 1;
        children.push(Child::Kept);
        return Some(children);
    };
    loop {
        match entries.next_name() {
            Ok(Some(name)) => children.push(child(folder, path, &name, volume, keep, depth, walk)?),
            Ok(None) => return Some(children),
            Err(_) => {
                // Not fully read: this folder cannot go whole.
                walk.unavailable += 1;
                children.push(Child::Kept);
                return Some(children);
            }
        }
    }
}

fn child(
    parent: &File,
    parent_path: &Path,
    name: &OsStr,
    volume: &FileIdentity,
    keep: Keep,
    depth: usize,
    walk: &mut Walk,
) -> Option<Child> {
    if !walk.take() {
        return None;
    }
    let path = parent_path.join(name);
    let Ok(metadata) = std::fs::symlink_metadata(&path) else {
        walk.unavailable += 1;
        return Some(Child::Kept);
    };
    if metadata.file_type().is_symlink() {
        return Some(Child::Link);
    }
    if !metadata.is_dir() {
        return Some(match file_part(name, &path, &metadata, volume, keep) {
            Some(part) => Child::Whole(part, 0),
            None => Child::Kept,
        });
    }
    let identity = FileIdentity::from_metadata(&metadata);
    // A folder an earlier cleanup kept for recovery is never removed.
    if depth >= MAX_DEPTH
        || !identity.same_volume(volume)
        || crate::cleaner::is_stage_name(name)
        || keep(name, &path, &metadata)
    {
        return Some(Child::Kept);
    }
    let folder = match open_descriptor_child(parent, name) {
        Ok(Some(folder)) => folder,
        Ok(None) => return Some(Child::Gone),
        Err(_) => {
            walk.unavailable += 1;
            return Some(Child::Kept);
        }
    };
    // The folder opened must be the one listed.
    if folder
        .metadata()
        .ok()
        .is_none_or(|opened| FileIdentity::from_metadata(&opened) != identity)
    {
        walk.unavailable += 1;
        return Some(Child::Kept);
    }
    let inside = children(&folder, &path, volume, keep, depth + 1, walk)?;
    let mut whole = (0_u64, 0_u64, 0_u64);
    for child in &inside {
        let (size, files, entries) = match child {
            Child::Whole(part, entries) => (part.size, part.files, entries + 1),
            Child::Link => (0, 0, 1),
            Child::Gone => (0, 0, 0),
            Child::Split(_) | Child::Kept => return Some(Child::Split(split(inside))),
        };
        whole = (
            whole.0.saturating_add(size),
            whole.1 + files,
            whole.2 + entries,
        );
    }
    let (size, files, entries) = whole;
    Some(if crate::cleaner::fits_permanent_removal(entries, size) {
        Child::Whole(
            Part {
                path,
                size,
                files,
                identity,
            },
            entries,
        )
    } else {
        Child::Split(split(inside))
    })
}

fn split(children: Vec<Child>) -> Contents {
    let mut contents = Contents::default();
    for child in children {
        match child {
            Child::Whole(part, _) => contents.parts.push(part),
            Child::Split(inner) => {
                contents.parts.extend(inner.parts);
                contents.kept += inner.kept;
            }
            Child::Kept | Child::Link => contents.kept += 1,
            Child::Gone => {}
        }
    }
    contents
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contents_of(folder: &Path, keep: Keep) -> Contents {
        let handle = File::open(folder).unwrap();
        let volume = FileIdentity::capture(folder).unwrap();
        let (mut cancel, mut progress) = (|| false, |_| {});
        let mut walk = Walk::new(u64::MAX, &mut cancel, &mut progress);
        folder_contents(&handle, folder, &volume, keep, &mut walk).unwrap()
    }

    fn paths(contents: &Contents) -> Vec<PathBuf> {
        let mut paths: Vec<_> = contents
            .parts
            .iter()
            .map(|part| part.path.clone())
            .collect();
        paths.sort();
        paths
    }

    const NOTHING: Keep = &|_, _, _| false;

    #[test]
    fn a_folder_with_nothing_to_keep_is_one_part() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("a/b")).unwrap();
        std::fs::write(temp.path().join("a/b/one"), b"12").unwrap();
        std::fs::write(temp.path().join("a/two"), b"345").unwrap();
        std::fs::write(temp.path().join("top"), b"6").unwrap();

        let contents = contents_of(temp.path(), NOTHING);

        assert_eq!(
            paths(&contents),
            [temp.path().join("a"), temp.path().join("top")]
        );
        let folder = &contents
            .parts
            .iter()
            .find(|p| p.path.ends_with("a"))
            .unwrap();
        assert_eq!((folder.size, folder.files), (5, 2));
        assert_eq!(contents.kept, 0);
    }

    /// Past the bound for removing at once (16 GiB here), a folder is split, never left whole.
    #[test]
    fn a_folder_too_large_to_remove_at_once_is_split_into_parts_that_fit() {
        let temp = tempfile::tempdir().unwrap();
        let big = temp.path().join("big");
        std::fs::create_dir_all(big.join("small")).unwrap();
        for name in ["one.bin", "two.bin"] {
            std::fs::File::create(big.join(name))
                .unwrap()
                .set_len(9 * 1024 * 1024 * 1024)
                .unwrap();
        }
        std::fs::write(big.join("small/s"), b"s").unwrap();

        let contents = contents_of(temp.path(), NOTHING);

        assert_eq!(
            paths(&contents),
            [big.join("one.bin"), big.join("small"), big.join("two.bin")]
        );
        assert_eq!(contents.kept, 0);
    }

    /// What must stay splits the folders holding it; everything around it still goes.
    #[test]
    fn an_item_to_keep_stays_and_everything_around_it_goes() {
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("app/db");
        std::fs::create_dir_all(&db).unwrap();
        std::fs::write(db.join("index.lock"), b"l").unwrap();
        std::fs::write(db.join("rows"), b"rr").unwrap();
        std::fs::create_dir_all(temp.path().join("app/tmp")).unwrap();
        std::fs::write(temp.path().join("app/tmp/t"), b"t").unwrap();
        let keep: Keep = &|name, _, _| name.to_string_lossy().ends_with(".lock");

        let contents = contents_of(temp.path(), keep);

        assert_eq!(
            paths(&contents),
            [db.join("rows"), temp.path().join("app/tmp")]
        );
        assert_eq!(contents.kept, 1);
    }

    /// A link goes with its folder (never followed); when the folder splits, the link stays.
    #[test]
    fn links_go_with_their_folder_and_stay_when_it_splits() {
        let temp = tempfile::tempdir().unwrap();
        let outside = temp.path().join("outside");
        std::fs::write(&outside, b"private").unwrap();
        let inner = temp.path().join("root/whole");
        std::fs::create_dir_all(&inner).unwrap();
        std::os::unix::fs::symlink(&outside, inner.join("link")).unwrap();
        std::os::unix::fs::symlink(&outside, temp.path().join("root/top-link")).unwrap();

        let contents = contents_of(&temp.path().join("root"), NOTHING);

        assert_eq!(paths(&contents), [inner]);
        assert_eq!(contents.kept, 1, "a link directly in the folder stays");
        assert_eq!(std::fs::read(&outside).unwrap(), b"private");
    }

    #[test]
    fn hard_linked_files_and_recovery_folders_stay() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        std::fs::create_dir_all(root.join("pkg")).unwrap();
        std::fs::write(temp.path().join("elsewhere"), b"shared").unwrap();
        std::fs::hard_link(temp.path().join("elsewhere"), root.join("pkg/shared")).unwrap();
        std::fs::write(root.join("pkg/own"), b"own").unwrap();
        std::fs::create_dir_all(root.join(".emerald-stage-0a")).unwrap();
        std::fs::write(root.join(".emerald-stage-0a/kept"), b"recovery").unwrap();

        let contents = contents_of(&root, NOTHING);

        assert_eq!(paths(&contents), [root.join("pkg/own")]);
        assert_eq!(contents.kept, 2);
    }

    #[test]
    fn the_entry_budget_stops_the_walk() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..8 {
            std::fs::write(temp.path().join(index.to_string()), b"1").unwrap();
        }
        let handle = File::open(temp.path()).unwrap();
        let volume = FileIdentity::capture(temp.path()).unwrap();
        let (mut cancel, mut progress) = (|| false, |_| {});
        let mut walk = Walk::new(3, &mut cancel, &mut progress);

        assert!(folder_contents(&handle, temp.path(), &volume, NOTHING, &mut walk).is_none());
        assert_eq!(walk.stop, Some(Stop::Budget));
        assert_eq!(walk.reviewed, 3);
    }
}
