//! User exclusions as the central mutation authority sees them.
//!
//! Ported from Purge `ExcludedPathsStore.isExcluded` and `ScanExclusions.covers`
//! (MIT, © 2026 Jithin Sabu, commit 7ef6695): keys are canonical absolute paths,
//! and a key covers itself and everything below it, compared by path component so
//! `Movie` never covers `Movies`. Exclusions only subtract: they can refuse a
//! mutation, never approve one.

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PathExclusionSet {
    keys: Vec<PathBuf>,
}

impl PathExclusionSet {
    pub(crate) fn new(keys: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            keys: keys.into_iter().collect(),
        }
    }

    /// The path is excluded, or sits inside an excluded folder.
    pub(crate) fn covers(&self, path: &Path) -> bool {
        self.keys.iter().any(|key| path.starts_with(key))
    }

    /// Removing `path` would remove something excluded: it is covered, or an
    /// excluded item sits inside it.
    pub(crate) fn touches(&self, path: &Path) -> bool {
        self.keys
            .iter()
            .any(|key| path.starts_with(key) || key.starts_with(path))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UserExclusionSnapshot {
    pub(crate) set: PathExclusionSet,
    /// Changes whenever the list changes, including a removal.
    pub(crate) generation: [u8; 32],
}

pub(crate) trait UserExclusionSource: Send + Sync {
    /// `Err` when the list exists but can't be read: callers refuse rather than guess.
    fn snapshot(&self) -> Result<UserExclusionSnapshot, ()>;
}

static SOURCE: RwLock<Option<Arc<dyn UserExclusionSource>>> = RwLock::new(None);

#[cfg(test)]
thread_local! {
    static THREAD_SOURCE: std::cell::RefCell<Option<Arc<dyn UserExclusionSource>>> =
        const { std::cell::RefCell::new(None) };
}

/// The engine installs its store once; every mutation consults it.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn install(source: Arc<dyn UserExclusionSource>) {
    *SOURCE
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(source);
}

/// Tests run in parallel, so each one installs its own list for its own thread.
#[cfg(test)]
pub(crate) fn install_for_this_thread(source: Option<Arc<dyn UserExclusionSource>>) {
    THREAD_SOURCE.with(|slot| *slot.borrow_mut() = source);
}

/// `Ok(None)` when no list is installed (a tool without the engine).
pub(crate) fn current() -> Result<Option<UserExclusionSnapshot>, ()> {
    #[cfg(test)]
    let source = THREAD_SOURCE.with(|slot| slot.borrow().clone());
    #[cfg(not(test))]
    let source: Option<Arc<dyn UserExclusionSource>> = None;
    let source = source.or_else(|| {
        SOURCE
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    });
    source.map(|source| source.snapshot()).transpose()
}

/// The list as a preview saw it. A mutation runs only while the list is unchanged,
/// so an exclusion added after Review, and later removed, never re-arms that Review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExclusionStamp {
    NotInstalled,
    Generation([u8; 32]),
    Unreadable,
    /// The app's own state file. Never user content, and never reads the list: the
    /// list's store lock shares the folder these writes may already hold locked.
    AppState,
}

pub(crate) fn stamp_now() -> ExclusionStamp {
    match current() {
        Ok(None) => ExclusionStamp::NotInstalled,
        Ok(Some(snapshot)) => ExclusionStamp::Generation(snapshot.generation),
        Err(()) => ExclusionStamp::Unreadable,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExclusionRefusal {
    /// The target is excluded, inside an excluded folder, or holds an excluded item.
    Excluded,
    /// The list changed since the preview.
    ListChanged,
    /// The list can't be read now (busy or damaged): nothing is mutated.
    Unavailable,
}

/// Checked right before each target is mutated, against the list as it is now.
pub(crate) fn check(stamp: ExclusionStamp, paths: &[&Path]) -> Result<(), ExclusionRefusal> {
    if stamp == ExclusionStamp::AppState {
        return Ok(());
    }
    match (stamp, current()) {
        (_, Err(())) => Err(ExclusionRefusal::Unavailable),
        (ExclusionStamp::NotInstalled, Ok(None)) => Ok(()),
        (ExclusionStamp::Generation(expected), Ok(Some(snapshot)))
            if snapshot.generation == expected =>
        {
            if paths.iter().any(|path| snapshot.set.touches(path)) {
                Err(ExclusionRefusal::Excluded)
            } else {
                Ok(())
            }
        }
        _ => Err(ExclusionRefusal::ListChanged),
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Mutex;

    /// A list a test can change between preview and mutation.
    #[derive(Default)]
    pub(crate) struct FixedSource {
        pub(crate) state: Mutex<Option<UserExclusionSnapshot>>,
    }

    impl FixedSource {
        pub(crate) fn install(keys: &[&Path], generation: u8) -> Arc<Self> {
            let source = Arc::new(Self::default());
            source.set(keys, generation);
            install_for_this_thread(Some(source.clone()));
            source
        }

        pub(crate) fn set(&self, keys: &[&Path], generation: u8) {
            *self.state.lock().unwrap() = Some(UserExclusionSnapshot {
                set: PathExclusionSet::new(keys.iter().map(|key| key.to_path_buf())),
                generation: [generation; 32],
            });
        }

        pub(crate) fn break_reading(&self) {
            *self.state.lock().unwrap() = None;
        }
    }

    impl UserExclusionSource for FixedSource {
        fn snapshot(&self) -> Result<UserExclusionSnapshot, ()> {
            self.state.lock().unwrap().clone().ok_or(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::FixedSource;
    use super::*;
    use crate::cleaner::{
        CleanError, MutationAuthority, MutationCandidate, MutationOperation, MutationScope,
    };

    // Purge `LargeFileExclusionTests`, on absolute keys.

    #[test]
    fn a_key_covers_itself_and_everything_below_it_but_not_a_similar_sibling() {
        let set = PathExclusionSet::new([PathBuf::from("/Users/me/Movies/Archive")]);
        assert!(set.covers(Path::new("/Users/me/Movies/Archive")));
        assert!(set.covers(Path::new("/Users/me/Movies/Archive/2019/film.mov")));
        assert!(!set.covers(Path::new("/Users/me/Movies/Archived/film.mov")));
        assert!(!set.covers(Path::new("/Users/me/Movies")));
        assert!(!PathExclusionSet::default().covers(Path::new("/Users/me/Movies/Archive")));
    }

    #[test]
    fn a_folder_holding_an_excluded_item_is_touched_but_not_covered() {
        let set = PathExclusionSet::new([PathBuf::from("/Users/me/Movies/Archive/keep.mov")]);
        assert!(set.touches(Path::new("/Users/me/Movies/Archive")));
        assert!(set.touches(Path::new("/Users/me/Movies")));
        assert!(!set.covers(Path::new("/Users/me/Movies/Archive")));
        assert!(!set.touches(Path::new("/Users/me/Movies/Archived")));
    }

    struct Files {
        _temp: tempfile::TempDir,
        root: PathBuf,
    }

    impl Files {
        fn new(relatives: &[&str]) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            for relative in relatives {
                let path = root.join(relative);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, b"payload").unwrap();
            }
            Self { _temp: temp, root }
        }

        fn delete(&self, relative: &str) -> Result<(), CleanError> {
            let target = self.root.join(relative);
            let authority = MutationAuthority::new();
            let preview = authority.capture_preview(
                &[MutationCandidate::from_path(&target).unwrap()],
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(&self.root).unwrap(),
            )?;
            self.delete_from(&authority, preview, &target)
        }

        fn delete_from(
            &self,
            authority: &MutationAuthority,
            preview: crate::cleaner::MutationPreview,
            target: &Path,
        ) -> Result<(), CleanError> {
            let plan = authority.approve_preview(
                &preview,
                &[target.to_path_buf()],
                MutationOperation::PermanentDelete,
            )?;
            authority.execute(plan).map(|_| ())
        }
    }

    /// The app's own state files are not user content: their writes never read the
    /// list, which shares their folder lock (the Applications scan hung on it).
    #[test]
    fn app_state_writes_never_read_the_exclusion_list() {
        let files = Files::new(&["state.tmp", "state.json"]);
        let (temp, state) = (files.root.join("state.tmp"), files.root.join("state.json"));
        let source = FixedSource::install(&[&files.root], 1);
        let cleaner = crate::cleaner::Cleaner::new();
        cleaner.replace_internal_state(&temp, &state).unwrap();
        std::fs::write(&temp, b"again").unwrap();
        source.break_reading();
        cleaner.replace_internal_state(&temp, &state).unwrap();
        assert_eq!(std::fs::read(&state).unwrap(), b"again");
    }

    #[test]
    fn central_mutation_refuses_an_excluded_file_its_folder_and_a_folder_holding_it() {
        let files = Files::new(&[
            "keep.bin",
            "Archive/old.bin",
            "Box/inner/keep2.bin",
            "free.bin",
        ]);
        let _source = FixedSource::install(
            &[
                &files.root.join("keep.bin"),
                &files.root.join("Archive"),
                &files.root.join("Box/inner/keep2.bin"),
            ],
            1,
        );

        for refused in ["keep.bin", "Archive/old.bin", "Box"] {
            let error = files.delete(refused).unwrap_err();
            assert!(
                matches!(error, CleanError::ProtectedPath { .. }),
                "{refused}: {error:?}"
            );
            assert!(files.root.join(refused).exists(), "{refused} must stay");
        }
        files.delete("free.bin").unwrap();
        assert!(!files.root.join("free.bin").exists());
        install_for_this_thread(None);
    }

    #[test]
    fn a_review_taken_before_the_list_changed_cannot_run_even_after_the_change_is_undone() {
        let files = Files::new(&["clip.mov"]);
        let source = FixedSource::install(&[], 1);
        let authority = MutationAuthority::new();
        let target = files.root.join("clip.mov");
        let preview = authority
            .capture_preview(
                &[MutationCandidate::from_path(&target).unwrap()],
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(&files.root).unwrap(),
            )
            .unwrap();

        // Excluded after Review, then removed again: still a different list.
        source.set(&[&target], 2);
        source.set(&[], 3);
        let error = files.delete_from(&authority, preview, &target).unwrap_err();

        assert!(matches!(error, CleanError::NotApproved { .. }), "{error:?}");
        assert!(target.exists());
        install_for_this_thread(None);
    }

    #[test]
    fn an_unreadable_list_refuses_every_mutation() {
        let files = Files::new(&["clip.mov"]);
        let source = FixedSource::install(&[], 1);
        source.break_reading();

        let error = files.delete("clip.mov").unwrap_err();

        assert!(matches!(error, CleanError::NotApproved { .. }), "{error:?}");
        assert!(files.root.join("clip.mov").exists());
        install_for_this_thread(None);
    }
}
