//! Places where reading makes macOS ask the user for consent ("data from other apps",
//! Photos, "Media & Apple Music"). A scan that meets one below the folder the user chose
//! steps over it without opening it, so no prompt appears in the middle of a scan.
//! The chosen folder itself is never skipped: choosing it is the user's own request.

use std::path::{Path, PathBuf};

/// Libraries an app manages; the app asks for consent before others read them.
const LIBRARY_EXTENSIONS: &[&str] = &[
    "photoslibrary",
    "musiclibrary",
    "tvlibrary",
    "imovielibrary",
    "theater",
];

/// `(parent, name)` pairs in the home folder: `Library/Containers` and `Library/Group
/// Containers` hold other apps' data; `Library/Photos` holds Photos' shared library;
/// `Music/Music`, `Music/iTunes` and `Movies/TV` hold the Music and TV libraries. Also guarded:
/// the Photo Booth library in `~/Pictures` and Apple's settings files in `~/Library/Preferences`.
const GUARDED_CHILDREN: &[(&str, &str)] = &[
    ("Library", "Containers"),
    ("Library", "Group Containers"),
    ("Library", "Photos"),
    ("Music", "Music"),
    ("Music", "iTunes"),
    ("Movies", "TV"),
];

/// True when a folder strictly below `root`, on the way to `path` or `path` itself, is a
/// consent-guarded place.
pub(crate) fn is_consent_guarded(root: &Path, path: &Path) -> bool {
    path.starts_with(root)
        && path
            .ancestors()
            .take_while(|folder| *folder != root)
            .any(is_guarded_place)
}

fn is_guarded_place(place: &Path) -> bool {
    let Some(name) = place.file_name().map(|name| name.to_string_lossy()) else {
        return false;
    };
    let extension = Path::new(name.as_ref())
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase());
    if extension.is_some_and(|ext| LIBRARY_EXTENSIONS.contains(&ext.as_str())) {
        return true;
    }
    let Some(parent) = place.parent() else {
        return false;
    };
    let parent_name = parent.file_name().map(|name| name.to_string_lossy());
    if parent.parent().is_some_and(is_user_home) {
        // Photo Booth names its library in the system language ("Photo\u{a0}Booth 보관함").
        if parent_name.as_deref() == Some("Pictures")
            && name.replace('\u{a0}', " ").contains("Photo Booth")
        {
            return true;
        }
        if GUARDED_CHILDREN
            .iter()
            .any(|(parent, child)| name == *child && parent_name.as_deref() == Some(*parent))
        {
            return true;
        }
    }
    // macOS asks before some of Apple's own settings files are read (Music, TV, Photos).
    name.starts_with("com.apple.") && is_home_preferences(parent)
}

/// `~/Library/Preferences` or its `ByHost` folder.
fn is_home_preferences(folder: &Path) -> bool {
    let preferences = if folder.file_name().is_some_and(|name| name == "ByHost") {
        folder.parent()
    } else {
        Some(folder)
    };
    preferences
        .filter(|folder| folder.file_name().is_some_and(|name| name == "Preferences"))
        .and_then(Path::parent)
        .filter(|library| library.file_name().is_some_and(|name| name == "Library"))
        .and_then(Path::parent)
        .is_some_and(is_user_home)
}

/// The user's real home folder. `HOME` points into the app's container under App Sandbox,
/// so it comes from the user database.
fn user_home() -> Option<&'static Path> {
    static HOME: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        use std::os::unix::ffi::OsStrExt;
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        let mut buffer = vec![0 as libc::c_char; 16 * 1024];
        // SAFETY: every pointer is valid for the call; `pw_dir` points into `buffer`,
        // which outlives the copy below.
        let status = unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                &mut entry,
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut found,
            )
        };
        if status != 0 || found.is_null() || entry.pw_dir.is_null() {
            return None;
        }
        let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())))
    })
    .as_deref()
}

/// Test fixtures stand in for the home folder (see [`LockedGuardedFolders`]).
#[cfg(test)]
pub(crate) static TEST_HOMES: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

fn is_user_home(folder: &Path) -> bool {
    #[cfg(test)]
    if TEST_HOMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|home| home == folder)
    {
        return true;
    }
    user_home() == Some(folder)
}

/// A folder walk that never yields or opens a consent-guarded place below its root, and opens
/// any other folder only when the walk moves into it, so a folder the caller skips is never
/// opened either. `walkdir` opens each folder as it yields it, before a filter can skip it.
pub(crate) struct GuardedWalk {
    root: PathBuf,
    min_depth: usize,
    max_depth: usize,
    sorted: bool,
    started: bool,
    /// The folder just yielded, listed on the next call unless skipped.
    next_folder: Option<(PathBuf, usize)>,
    listings: Vec<std::vec::IntoIter<Result<GuardedEntry, GuardedWalkError>>>,
}

/// One file or folder of a [`GuardedWalk`]; symbolic links are reported, never followed.
pub(crate) struct GuardedEntry {
    path: PathBuf,
    depth: usize,
    file_type: std::fs::FileType,
}

/// A folder a [`GuardedWalk`] could not list, or an entry it could not read.
#[derive(Debug)]
pub(crate) struct GuardedWalkError {
    path: PathBuf,
    error: std::io::Error,
}

#[cfg(test)]
pub(crate) static OPENED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

impl GuardedWalk {
    pub(crate) fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            min_depth: 0,
            max_depth: usize::MAX,
            sorted: false,
            started: false,
            next_folder: None,
            listings: Vec::new(),
        }
    }

    pub(crate) fn min_depth(mut self, depth: usize) -> Self {
        self.min_depth = depth;
        self
    }

    pub(crate) fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    pub(crate) fn sort_by_file_name(mut self) -> Self {
        self.sorted = true;
        self
    }

    /// Don't go into the folder just yielded.
    pub(crate) fn skip_current_dir(&mut self) {
        self.next_folder = None;
    }

    /// Yields only entries `keep` accepts; a folder it rejects is not opened.
    pub(crate) fn filter_entry(
        mut self,
        mut keep: impl FnMut(&GuardedEntry) -> bool,
    ) -> impl Iterator<Item = Result<GuardedEntry, GuardedWalkError>> {
        std::iter::from_fn(move || loop {
            match self.next()? {
                Ok(entry) if !keep(&entry) => self.skip_current_dir(),
                other => return Some(other),
            }
        })
    }

    fn list(
        &self,
        folder: &Path,
        depth: usize,
    ) -> std::io::Result<Vec<Result<GuardedEntry, GuardedWalkError>>> {
        #[cfg(test)]
        OPENED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(folder.to_path_buf());
        // shortcut: a folder's whole listing is held while its subtree is walked (no descriptor
        // stays open); stream unsorted listings if folders with millions of entries matter.
        let mut entries: Vec<_> = std::fs::read_dir(folder)?
            .map(|entry| {
                entry
                    .and_then(|entry| {
                        Ok(GuardedEntry {
                            path: entry.path(),
                            depth,
                            file_type: entry.file_type()?,
                        })
                    })
                    .map_err(|error| GuardedWalkError {
                        path: folder.to_path_buf(),
                        error,
                    })
            })
            .collect();
        if self.sorted {
            // Errors first, as walkdir sorts them.
            entries.sort_by(|a, b| {
                let name = |entry: &Result<GuardedEntry, _>| {
                    entry
                        .as_ref()
                        .ok()
                        .map(|entry| entry.file_name().to_owned())
                };
                name(a).cmp(&name(b))
            });
        }
        Ok(entries)
    }
}

impl Iterator for GuardedWalk {
    type Item = Result<GuardedEntry, GuardedWalkError>;

    fn next(&mut self) -> Option<Self::Item> {
        if !self.started {
            self.started = true;
            let root = match std::fs::symlink_metadata(&self.root) {
                Ok(metadata) => GuardedEntry {
                    path: self.root.clone(),
                    depth: 0,
                    file_type: metadata.file_type(),
                },
                Err(error) => {
                    return Some(Err(GuardedWalkError {
                        path: self.root.clone(),
                        error,
                    }))
                }
            };
            // The chosen folder is listed even when it is a link to a folder, as walkdir does.
            if root.file_type.is_dir() || root.file_type.is_symlink() && self.root.is_dir() {
                self.next_folder = Some((self.root.clone(), 0));
            }
            if self.min_depth == 0 {
                return Some(Ok(root));
            }
        }
        loop {
            if let Some((folder, depth)) = self.next_folder.take() {
                if depth < self.max_depth {
                    match self.list(&folder, depth + 1) {
                        Ok(entries) => self.listings.push(entries.into_iter()),
                        Err(error) => {
                            return Some(Err(GuardedWalkError {
                                path: folder,
                                error,
                            }))
                        }
                    }
                }
            }
            let entry = match self.listings.last_mut()?.next() {
                None => {
                    self.listings.pop();
                    continue;
                }
                Some(Err(error)) => return Some(Err(error)),
                Some(Ok(entry)) => entry,
            };
            if is_consent_guarded(&self.root, &entry.path) {
                continue;
            }
            if entry.file_type.is_dir() {
                self.next_folder = Some((entry.path.clone(), entry.depth));
            }
            if entry.depth >= self.min_depth {
                return Some(Ok(entry));
            }
        }
    }
}

impl GuardedEntry {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn into_path(self) -> PathBuf {
        self.path
    }

    pub(crate) fn depth(&self) -> usize {
        self.depth
    }

    pub(crate) fn file_type(&self) -> std::fs::FileType {
        self.file_type
    }

    pub(crate) fn file_name(&self) -> &std::ffi::OsStr {
        self.path.file_name().unwrap_or(self.path.as_os_str())
    }

    /// The entry's own metadata; a link is not followed.
    pub(crate) fn metadata(&self) -> std::io::Result<std::fs::Metadata> {
        std::fs::symlink_metadata(&self.path)
    }
}

impl GuardedWalkError {
    pub(crate) fn path(&self) -> Option<&Path> {
        Some(&self.path)
    }

    pub(crate) fn io_error(&self) -> Option<&std::io::Error> {
        Some(&self.error)
    }
}

impl std::fmt::Display for GuardedWalkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.error)
    }
}

impl std::error::Error for GuardedWalkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Test fixture: `root` stands in for the home folder until dropped.
#[cfg(test)]
pub(crate) struct TestHome(Vec<PathBuf>);

#[cfg(test)]
impl TestHome {
    pub(crate) fn new(root: &Path) -> Self {
        let homes = vec![
            root.to_path_buf(),
            root.canonicalize().unwrap_or_else(|_| root.to_path_buf()),
        ];
        TEST_HOMES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(homes.iter().cloned());
        Self(homes)
    }
}

#[cfg(test)]
impl Drop for TestHome {
    fn drop(&mut self) {
        let mut homes = TEST_HOMES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for home in &self.0 {
            if let Some(index) = homes.iter().position(|registered| registered == home) {
                homes.remove(index);
            }
        }
    }
}

/// Test fixture: `root` stands in for the home folder and gets one consent-guarded folder of
/// each kind, each holding a 4 KiB file and then locked (mode 000), so a scan that opens any
/// of them sees an error. Dropping it unlocks them again for cleanup.
#[cfg(test)]
pub(crate) struct LockedGuardedFolders(Vec<std::path::PathBuf>, #[allow(dead_code)] TestHome);

#[cfg(test)]
impl LockedGuardedFolders {
    pub(crate) fn create(root: &Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let folders: Vec<std::path::PathBuf> = [
            "Library/Group Containers",
            "Library/Containers",
            "Library/Photos",
            "Pictures/Photos Library.photoslibrary",
            "Pictures/Photo\u{a0}Booth 보관함",
            "Music/Music",
            "Movies/TV",
        ]
        .iter()
        .map(|relative| root.join(relative))
        .collect();
        for folder in &folders {
            std::fs::create_dir_all(folder.join("inside")).unwrap();
            std::fs::write(folder.join("inside/guarded.jpg"), vec![7u8; 4096]).unwrap();
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        Self(folders, TestHome::new(root))
    }

    /// Panics unless a [`GuardedWalk`] listed `root` and opened none of these folders.
    pub(crate) fn assert_walk_never_opened(&self, root: &Path) {
        let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let given = root;
        let root = canonical(root);
        // Other tests record their own walks here too; only this root's count.
        let opened: Vec<PathBuf> = OPENED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|path| path.starts_with(given) || path.starts_with(&root))
            .map(|path| canonical(path))
            .collect();
        assert!(
            opened.contains(&root),
            "the walk of {} did not go through GuardedWalk",
            root.display()
        );
        for folder in &self.0 {
            let folder = canonical(folder);
            assert!(
                !opened.iter().any(|path| path.starts_with(&folder)),
                "{} was opened",
                folder.display()
            );
        }
    }
}

#[cfg(test)]
impl Drop for LockedGuardedFolders {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        for folder in &self.0 {
            let _ = std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        is_consent_guarded, user_home, GuardedEntry, GuardedWalk, GuardedWalkError,
        LockedGuardedFolders, OPENED, TEST_HOMES,
    };
    use std::path::Path;

    fn guarded(root: &str, path: &str) -> bool {
        let home = std::path::PathBuf::from("/Users/me");
        let mut homes = TEST_HOMES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !homes.contains(&home) {
            homes.push(home);
        }
        drop(homes);
        is_consent_guarded(Path::new(root), Path::new(path))
    }

    #[test]
    fn every_rule_applies_below_the_chosen_folder() {
        let home = "/Users/me";
        for path in [
            "/Users/me/Library/Group Containers",
            "/Users/me/Library/Group Containers/group.com.example/a.db",
            "/Users/me/Library/Containers",
            "/Users/me/Library/Containers/com.example/Data/x",
            "/Users/me/Pictures/Photos Library.photoslibrary",
            "/Users/me/Pictures/Photos Library.photoslibrary/originals/A/1.heic",
            "/Users/me/Pictures/Photo Booth Library/Pictures/1.jpg",
            "/Users/me/Music/Music",
            "/Users/me/Music/Music/Media.localized/a.m4a",
            "/Users/me/Music/iTunes/iTunes Library.itl",
            "/Users/me/Movies/TV",
            "/Users/me/Movies/Trip.imovielibrary",
            "/Volumes/Disk/Old.PhotosLibrary/database",
            "/Users/me/Movies/iMovie Theater.theater",
            "/Users/me/Music/Old.musiclibrary",
            "/Users/me/Movies/TV Library.tvlibrary",
            // Photos keeps its shared-with-you library here; opening the folder asks for Photos.
            "/Users/me/Library/Photos",
            "/Users/me/Library/Photos/Libraries/Syndication.photoslibrary",
        ] {
            let root = if path.starts_with("/Volumes") {
                "/Volumes/Disk"
            } else {
                home
            };
            assert!(guarded(root, path), "{path}");
        }
    }

    #[test]
    fn the_chosen_folder_and_anything_above_it_are_never_skipped() {
        // Every in-app fixture lives in the app's own container.
        let fixture = "/Users/me/Library/Containers/com.emeraldcore.app/Data/tmp/fixture";
        assert!(!guarded(fixture, fixture));
        assert!(!guarded(fixture, &format!("{fixture}/Documents/a.bin")));
        assert!(!guarded(
            "/Users/me/Library/Containers",
            "/Users/me/Library/Containers/com.example/Data/a"
        ));
        assert!(!guarded(
            "/Users/me/Pictures/Photos Library.photoslibrary",
            "/Users/me/Pictures/Photos Library.photoslibrary/originals/1.heic"
        ));
        assert!(!guarded(
            "/Users/me/Music/Music",
            "/Users/me/Music/Music/a.m4a"
        ));
    }

    #[test]
    fn ordinary_folders_are_scanned() {
        let home = "/Users/me";
        for path in [
            "/Users/me/Documents/Music/Music.txt",
            "/Users/me/Documents/Containers/a",
            "/Users/me/Library/Caches/com.example",
            "/Users/me/Library/Application Support/Containers",
            "/Users/me/Movies/Trips/TV",
            "/Users/me/Pictures/Trip/photoslibrary-notes.txt",
            "/Users/me/Downloads/Library.zip",
        ] {
            assert!(!guarded(home, path), "{path}");
        }
        assert!(!guarded("/Users/other", "/Users/me/Library/Containers"));
    }

    #[test]
    fn the_home_folder_comes_from_the_user_database() {
        let home = user_home().expect("the user has a home folder");
        assert!(home.is_absolute() && home.is_dir(), "{}", home.display());
    }

    /// macOS guards `~/Movies/TV` and the others in the home folder only; the same names on a
    /// media drive or in a backup copy are the user's own files. Library bundles are guarded
    /// wherever they are.
    #[test]
    fn the_named_places_are_guarded_only_in_the_home_folder() {
        for (root, path) in [
            (
                "/Volumes/Media",
                "/Volumes/Media/Movies/TV/Show S01/e01.mkv",
            ),
            ("/Volumes/Media", "/Volumes/Media/Music/Music/Media/a.m4a"),
            ("/Users/me", "/Users/me/Documents/Movies/TV/e01.mkv"),
            (
                "/Users/me",
                "/Users/me/Documents/Backup/Library/Containers/com.example/a",
            ),
        ] {
            assert!(!guarded(root, path), "{path}");
        }
        assert!(guarded(
            "/Volumes/Media",
            "/Volumes/Media/Photos Library.photoslibrary/database"
        ));
    }

    /// Photo Booth names its library in the system language, with a no-break space
    /// ("Photo\u{a0}Booth 보관함" on a Korean Mac); macOS asks for Photos before it opens.
    #[test]
    fn the_photo_booth_library_is_guarded_in_any_language() {
        for path in [
            "/Users/me/Pictures/Photo\u{a0}Booth 보관함/Originals/1.jpg",
            "/Users/me/Pictures/Photo\u{a0}Booth Library/Pictures/1.jpg",
            "/Users/me/Pictures/Bibliothèque Photo Booth/Recents.plist",
        ] {
            assert!(guarded("/Users/me", path), "{path}");
        }
        assert!(!guarded(
            "/Users/me",
            "/Users/me/Documents/Photo Booth/1.jpg"
        ));
    }

    /// macOS guards some of Apple's own settings files (Music, TV, Photos) behind the same
    /// questions; a scan that reads file contents must not open them.
    #[test]
    fn apple_settings_files_in_the_home_folder_are_guarded() {
        for path in [
            "/Users/me/Library/Preferences/com.apple.Music.plist",
            "/Users/me/Library/Preferences/com.apple.AMPLibraryAgent.plist",
            "/Users/me/Library/Preferences/ByHost/com.apple.Music.F923412D.plist",
        ] {
            assert!(guarded("/Users/me", path), "{path}");
        }
        for path in [
            "/Users/me/Library/Preferences/com.example.app.plist",
            "/Users/me/Library/Preferences/ByHost/com.example.app.F923412D.plist",
            "/Users/me/Documents/Library/Preferences/com.apple.Music.plist",
        ] {
            assert!(!guarded("/Users/me", path), "{path}");
        }
        // Choosing the folder itself is the user's own request.
        assert!(!guarded(
            "/Users/me/Library/Preferences/com.apple.Music.plist",
            "/Users/me/Library/Preferences/com.apple.Music.plist"
        ));
    }

    fn walked(
        walk: impl Iterator<Item = Result<GuardedEntry, GuardedWalkError>>,
        root: &Path,
    ) -> Vec<String> {
        walk.map(|entry| relative(entry.unwrap().path(), root))
            .collect()
    }

    fn relative(path: &Path, root: &Path) -> String {
        path.strip_prefix(root).unwrap().display().to_string()
    }

    #[test]
    fn a_guarded_walk_matches_walkdir_where_nothing_is_guarded() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for file in ["b/2.txt", "a/1.txt", "a/deep/3.txt", "c.txt"] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        let expected = |walk: walkdir::WalkDir| -> Vec<String> {
            walk.into_iter()
                .map(|entry| relative(entry.unwrap().path(), root))
                .collect()
        };

        assert_eq!(
            walked(GuardedWalk::new(root).sort_by_file_name(), root),
            expected(walkdir::WalkDir::new(root).sort_by_file_name())
        );
        assert_eq!(
            walked(
                GuardedWalk::new(root)
                    .sort_by_file_name()
                    .min_depth(1)
                    .max_depth(1),
                root
            ),
            expected(
                walkdir::WalkDir::new(root)
                    .sort_by_file_name()
                    .min_depth(1)
                    .max_depth(1)
            )
        );
        let mut unsorted = walked(GuardedWalk::new(root), root);
        let mut expected_unsorted = expected(walkdir::WalkDir::new(root));
        unsorted.sort();
        expected_unsorted.sort();
        assert_eq!(unsorted, expected_unsorted);
    }

    #[test]
    fn a_guarded_walk_never_opens_a_guarded_place_or_a_folder_the_caller_skips() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("skip/inner")).unwrap();
        std::fs::create_dir_all(root.join("keep")).unwrap();
        std::fs::write(root.join("keep/a.txt"), b"x").unwrap();
        let locked = LockedGuardedFolders::create(root);

        // `walked` unwraps: opening a locked folder would surface as an error.
        let paths = walked(
            GuardedWalk::new(root).filter_entry(|entry| entry.file_name() != "skip"),
            root,
        );

        assert!(paths.contains(&"keep/a.txt".to_owned()), "{paths:?}");
        assert!(paths.contains(&"Library".to_owned()), "{paths:?}");
        for folder in &locked.0 {
            let folder = relative(folder, root);
            assert!(
                !paths.iter().any(|path| path.starts_with(&folder)),
                "{folder}"
            );
        }
        assert!(
            !paths.iter().any(|path| path.starts_with("skip")),
            "{paths:?}"
        );
        locked.assert_walk_never_opened(root);
        let opened = OPENED.lock().unwrap();
        assert!(!opened.contains(&root.join("skip")));
    }

    #[test]
    fn a_folder_the_walk_cannot_open_is_reported_and_the_walk_goes_on() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir(root.join("denied")).unwrap();
        std::fs::write(root.join("open.txt"), b"x").unwrap();
        std::fs::set_permissions(root.join("denied"), std::fs::Permissions::from_mode(0o000))
            .unwrap();

        let results: Vec<_> = GuardedWalk::new(root).sort_by_file_name().collect();
        std::fs::set_permissions(root.join("denied"), std::fs::Permissions::from_mode(0o755))
            .unwrap();

        let error = results
            .iter()
            .find_map(|result| result.as_ref().err())
            .expect("the folder that cannot be opened is reported");
        assert_eq!(error.path(), Some(root.join("denied").as_path()));
        assert_eq!(
            error.io_error().map(std::io::Error::kind),
            Some(std::io::ErrorKind::PermissionDenied)
        );
        assert!(results.iter().any(|result| result
            .as_ref()
            .is_ok_and(|entry| entry.path() == root.join("open.txt"))));
    }
}
