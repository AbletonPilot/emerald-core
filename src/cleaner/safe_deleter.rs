//! Safe file deletion with protection checks
//!
//! Ensures files are not system-critical before deletion
//! and supports moving to trash instead of permanent deletion.
//!
//! Protection strategy:
//! - System directories (`/System`, `/usr`, `/bin`, etc.) — fully protected
//! - Sensitive user directories (`~/Documents`, `~/.ssh`, etc.) — directory itself protected
//! - Uses `Path::starts_with()` for component-based comparison (immune to path traversal)

use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::ffi::{CStr, CString, OsStr, OsString};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(unix)]
use std::os::unix::ffi::{OsStrExt, OsStringExt};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use tracing::{debug, info};

use super::{
    mutation::{object_stage::OwnedMutationStage, FileIdentity},
    CleanError, DeletionMode,
};

const PERMANENT_DELETE_CHUNK_ENTRIES: usize = 64;
const MAX_PERMANENT_DELETE_DEPTH: usize = 512;

#[cfg(test)]
thread_local! { static FAIL_AFTER_FIRST_STAGED_UNLINK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
thread_local! { static STAGED_IO_FAILURE_FIRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StagedDeleteTestPoint {
    BeforeRootUnlink,
}

#[cfg(test)]
type StagedDeleteHook = (StagedDeleteTestPoint, Box<dyn FnOnce()>);
#[cfg(test)]
thread_local! { static STAGED_DELETE_HOOK: std::cell::RefCell<Option<StagedDeleteHook>> = const { std::cell::RefCell::new(None) }; }
#[cfg(test)]
type TrashExecutorHook = Box<dyn FnOnce(&Path) -> Result<(), CleanError>>;
#[cfg(test)]
thread_local! { static TRASH_EXECUTOR_HOOK: std::cell::RefCell<Option<TrashExecutorHook>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
pub(crate) fn install_trash_executor_hook(
    hook: impl FnOnce(&Path) -> Result<(), String> + 'static,
) {
    install_typed_trash_executor_hook(move |path| {
        hook(path).map_err(|reason| CleanError::TrashFailed {
            path: "reviewed item".into(),
            reason,
        })
    });
}

#[cfg(test)]
pub(crate) fn install_typed_trash_executor_hook(
    hook: impl FnOnce(&Path) -> Result<(), CleanError> + 'static,
) {
    TRASH_EXECUTOR_HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

#[cfg(test)]
pub(crate) fn install_staged_delete_hook(
    point: StagedDeleteTestPoint,
    hook: impl FnOnce() + 'static,
) {
    STAGED_DELETE_HOOK.with(|slot| *slot.borrow_mut() = Some((point, Box::new(hook))));
}

#[cfg(test)]
fn fire_staged_delete_hook(point: StagedDeleteTestPoint) {
    STAGED_DELETE_HOOK.with(|slot| {
        if let Some((installed, hook)) = slot.borrow_mut().take() {
            if installed == point {
                hook();
            } else {
                *slot.borrow_mut() = Some((installed, hook));
            }
        }
    });
}

#[cfg(test)]
pub(crate) fn inject_staged_io_failure_after_first_unlink() {
    FAIL_AFTER_FIRST_STAGED_UNLINK.with(|flag| flag.set(true));
    STAGED_IO_FAILURE_FIRED.with(|flag| flag.set(false));
}

#[cfg(test)]
pub(crate) fn staged_io_failure_fired() -> bool {
    STAGED_IO_FAILURE_FIRED.with(std::cell::Cell::get)
}

/// Safe file deleter with protection mechanisms
#[derive(Debug, Clone)]
pub struct SafeDeleter {
    /// Custom protected paths (in addition to built-in system paths)
    custom_protected: Vec<PathBuf>,
}

pub(super) struct PermanentDeleteWork {
    pub(super) descendants_removed: u64,
    pub(super) logical_bytes_removed: u64,
}

pub(super) enum PermanentDeleteCommit {
    Complete(PermanentDeleteWork),
    Partial {
        work: PermanentDeleteWork,
        error: CleanError,
    },
}

pub(super) fn validate_permanent_work(
    work: &PermanentDeleteWork,
    expected: &FileIdentity,
    tree: Option<&super::mutation::object_stage::DeletionTreeIdentity>,
) -> bool {
    match tree {
        Some(tree) => {
            work.descendants_removed == tree.descendant_count()
                && tree
                    .logical_bytes()
                    .is_some_and(|bytes| work.logical_bytes_removed == bytes)
        }
        None => {
            work.descendants_removed == 0 && work.logical_bytes_removed == expected.logical_size()
        }
    }
}

impl SafeDeleter {
    fn redacted_staged_trash_failure() -> CleanError {
        CleanError::TrashFailed {
            path: "reviewed item".into(),
            reason: "recoverable Trash operation failed".into(),
        }
    }

    fn redact_trash_cause(error: CleanError) -> CleanError {
        match error {
            CleanError::TrashInsufficientSpace => CleanError::TrashInsufficientSpace,
            CleanError::Io { source, .. } if source.raw_os_error() == Some(libc::ENOSPC) => {
                CleanError::TrashInsufficientSpace
            }
            _ => Self::redacted_staged_trash_failure(),
        }
    }

    /// Returns the Trash location the platform reported, when it reported one.
    pub(super) fn execute_trash_staged(
        &self,
        stage: &OwnedMutationStage,
    ) -> Result<Option<PathBuf>, CleanError> {
        // The caller may have yielded to a deterministic last-moment hook
        // after its first verification. Revalidate the held stage immediately
        // before invoking the platform Trash operation.
        if let Err(error) = stage.verify() {
            tracing::error!(
                ?error,
                "verified staged Trash target failed final validation"
            );
            return Err(Self::redacted_staged_trash_failure());
        }
        #[cfg(test)]
        let executor = TRASH_EXECUTOR_HOOK.with(|slot| slot.borrow_mut().take());
        #[cfg(test)]
        let trash_result = if let Some(executor) = executor {
            executor(stage.staged_path()).map(|()| None)
        } else {
            self.move_to_trash(stage.staged_path())
        };
        #[cfg(not(test))]
        let trash_result = self.move_to_trash(stage.staged_path());
        let location = match trash_result {
            Ok(location) => location,
            Err(error) => {
                tracing::error!(?error, "staged Trash executor failed");
                return Err(Self::redact_trash_cause(error));
            }
        };
        match stage.staged_entry_is_absent() {
            Ok(true) => Ok(location),
            Ok(false) => {
                tracing::error!("staged Trash executor reported success but entry remains");
                Err(Self::redacted_staged_trash_failure())
            }
            Err(error) => {
                tracing::error!(?error, "staged Trash result state is indeterminate");
                Err(Self::redacted_staged_trash_failure())
            }
        }
    }

    pub(super) fn commit_staged_permanent(
        &self,
        stage: &OwnedMutationStage,
    ) -> PermanentDeleteCommit {
        let mut work = PermanentDeleteWork {
            descendants_removed: 0,
            logical_bytes_removed: 0,
        };
        let result = self.permanent_delete_staged(stage, &mut work);
        match result {
            Ok(()) => PermanentDeleteCommit::Complete(work),
            Err(error) => PermanentDeleteCommit::Partial { work, error },
        }
    }

    fn permanent_delete_staged(
        &self,
        stage: &OwnedMutationStage,
        work: &mut PermanentDeleteWork,
    ) -> Result<(), CleanError> {
        let path = stage.staged_path();
        let expected = stage.approved_identity();
        let expected_tree = stage.approved_tree();
        #[cfg(unix)]
        let (root, name, metadata) = open_staged_entry(stage)?;
        #[cfg(not(unix))]
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|e| CleanError::io(e, "stat staged delete target"))?;
        if !expected.matches_snapshot_metadata(&metadata) {
            return Err(Self::identity_mismatch(
                path,
                "staged object identity changed",
            ));
        }
        if metadata.is_symlink() {
            return Err(CleanError::SymlinkAttack {
                path: path.display().to_string(),
            });
        }
        if metadata.is_dir() {
            #[cfg(unix)]
            {
                let handle =
                    open_directory_from_stage(stage.stage_directory_fd(), &name, expected, path)?;
                if let Some(tree) = expected_tree {
                    if !tree.matches_open_directory_fd(handle.as_raw_fd())? {
                        return Err(Self::identity_mismatch(
                            path,
                            "staged directory tree changed before commit",
                        ));
                    }
                }
                let mut never_cancel = || false;
                let mut budget = DeleteWorkBudget::with_work(&mut never_cancel, work);
                remove_directory_contents_at(handle.as_raw_fd(), path, &mut budget, 0)?;
                if !validate_permanent_work(work, expected, expected_tree) {
                    return Err(CleanError::RecoveryRequired);
                }
                #[cfg(test)]
                fire_staged_delete_hook(StagedDeleteTestPoint::BeforeRootUnlink);
                require_named_opened_identity(
                    stage.stage_directory_fd(),
                    &name,
                    &metadata_for_fd(root.as_raw_fd(), path)?,
                    path,
                )?;
                unlink_at(stage.stage_directory_fd(), &name, libc::AT_REMOVEDIR, path)?;
            }
        } else {
            let proposed = PermanentDeleteWork {
                descendants_removed: 0,
                logical_bytes_removed: expected.logical_size(),
            };
            if !validate_permanent_work(&proposed, expected, expected_tree) {
                return Err(CleanError::RecoveryRequired);
            }
            #[cfg(unix)]
            {
                #[cfg(test)]
                fire_staged_delete_hook(StagedDeleteTestPoint::BeforeRootUnlink);
                require_named_opened_identity(
                    stage.stage_directory_fd(),
                    &name,
                    &metadata_for_fd(root.as_raw_fd(), path)?,
                    path,
                )?;
                unlink_at(stage.stage_directory_fd(), &name, 0, path)?;
            }
            #[cfg(not(unix))]
            std::fs::remove_file(path).map_err(|e| CleanError::io(e, "remove staged file"))?;
            *work = proposed;
        }
        Ok(())
    }
    /// Create a new SafeDeleter
    pub fn new() -> Self {
        Self {
            custom_protected: Vec::new(),
        }
    }

    /// Delete a file safely
    pub fn delete(&self, path: &Path, mode: DeletionMode) -> Result<(), CleanError> {
        // Preserve caller-defined protection policy, then delegate capability
        // creation and execution to the central mutation authority.
        if self.is_protected(path) {
            return Err(CleanError::ProtectedPath {
                path: path.display().to_string(),
            });
        }
        super::Cleaner::new().delete_file(path, mode)
    }

    /// Raw permanent-delete executor reachable only from the mutation gate.
    pub(super) fn execute_permanent(
        &self,
        path: &Path,
        expected: &FileIdentity,
    ) -> Result<(), CleanError> {
        self.execute_permanent_with_cancel(path, expected, &mut || false)
    }

    pub(super) fn execute_permanent_with_cancel<C>(
        &self,
        path: &Path,
        expected: &FileIdentity,
        is_cancelled: &mut C,
    ) -> Result<(), CleanError>
    where
        C: FnMut() -> bool,
    {
        if self.is_protected(path) {
            return Err(CleanError::ProtectedPath {
                path: path.display().to_string(),
            });
        }
        self.permanent_delete_with_controls(path, expected, || {}, is_cancelled)
    }

    /// Move file to system trash.
    ///
    /// A Trash failure is returned without any permanent-delete fallback.
    fn move_to_trash(&self, path: &Path) -> Result<Option<PathBuf>, CleanError> {
        debug!("Moving to trash: {:?}", path);
        // Unit tests install a Trash hook or pass a fixture Trash; the user's real Trash is
        // never theirs to change.
        #[cfg(test)]
        {
            Err(CleanError::InvalidPlan {
                reason: "unit tests never use the real Trash".into(),
            })
        }
        #[cfg(all(not(test), target_os = "macos"))]
        {
            super::macos_trash::move_to_trash(path)
        }
        #[cfg(all(not(test), not(target_os = "macos")))]
        {
            self.move_to_trash_with(path, trash::delete).map(|()| None)
        }
    }

    fn move_to_trash_with<F, E>(&self, path: &Path, move_fn: F) -> Result<(), CleanError>
    where
        F: FnOnce(&Path) -> Result<(), E>,
        E: std::fmt::Display,
    {
        match move_fn(path) {
            Ok(()) => {
                info!("Moved to trash: {:?}", path);
                Ok(())
            }
            Err(e) => {
                // Do NOT silently fall back to permanent deletion. The caller
                // asked for RECOVERABLE trash; on a volume without a Trash
                // (cross-device / EXDEV on some external drives) the previous
                // code permanently destroyed the file while returning Ok — the
                // user believed it was recoverable. Surface the failure instead,
                // so the file is kept and the user can decide what to do.
                Err(CleanError::TrashFailed {
                    path: path.display().to_string(),
                    reason: e.to_string(),
                })
            }
        }
    }

    /// Permanently delete a file or directory
    ///
    /// ## Security considerations
    ///
    /// POSIX does not provide a portable "unlink only if inode still matches"
    /// primitive. This executor holds an `O_NOFOLLOW` descriptor and compares
    /// it with both the approved snapshot and the final path immediately before
    /// removal. That detects replacements during traversal; a minimal
    /// check-to-unlink window remains and is not claimed to be closed.
    #[cfg(test)]
    fn permanent_delete_with_hook<F>(
        &self,
        path: &Path,
        expected: &FileIdentity,
        before_remove: F,
    ) -> Result<(), CleanError>
    where
        F: FnOnce(),
    {
        self.permanent_delete_with_controls(path, expected, before_remove, &mut || false)
    }

    fn permanent_delete_with_controls<F, C>(
        &self,
        path: &Path,
        expected: &FileIdentity,
        before_remove: F,
        is_cancelled: &mut C,
    ) -> Result<(), CleanError>
    where
        F: FnOnce(),
        C: FnMut() -> bool,
    {
        debug!("Permanently deleting: {:?}", path);

        let path_str = path.display().to_string();

        let metadata = std::fs::symlink_metadata(path)
            .map_err(|e| CleanError::io(e, format!("stat {path_str}")))?;
        if !expected.matches_snapshot_metadata(&metadata) {
            return Err(Self::identity_mismatch(
                path,
                "object changed before delete open",
            ));
        }
        if metadata.is_symlink() {
            return Err(CleanError::SymlinkAttack { path: path_str });
        }

        if metadata.is_dir() {
            #[cfg(unix)]
            let (parent, name, handle) = open_approved_directory(path, expected)?;

            before_remove();
            self.require_object_identity(path, expected)?;
            #[cfg(unix)]
            {
                let opened = metadata_for_fd(handle.as_raw_fd(), path)?;
                if !expected.matches_object_metadata(&opened) {
                    return Err(Self::identity_mismatch(
                        path,
                        "opened directory identity changed",
                    ));
                }
                require_named_opened_identity(parent.as_raw_fd(), &name, &opened, path)?;
                let mut work_budget = DeleteWorkBudget::new(is_cancelled);
                remove_directory_contents_at(handle.as_raw_fd(), path, &mut work_budget, 0)?;
                require_named_opened_identity(parent.as_raw_fd(), &name, &opened, path)?;
                unlink_at(parent.as_raw_fd(), &name, libc::AT_REMOVEDIR, path)?;
            }
            #[cfg(not(unix))]
            {
                let mut work_budget = DeleteWorkBudget::new(is_cancelled);
                remove_directory_portable(path, &mut work_budget, 0)?;
            }
        } else {
            #[cfg(unix)]
            let handle = {
                use std::fs::OpenOptions;
                let handle = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(path)
                    .map_err(|_| CleanError::SymlinkAttack {
                        path: path_str.clone(),
                    })?;
                let opened = handle.metadata().map_err(|error| {
                    CleanError::io(error, format!("inspect opened file {path_str}"))
                })?;
                if !expected.matches_snapshot_metadata(&opened) {
                    return Err(Self::identity_mismatch(
                        path,
                        "opened file differs from approved snapshot",
                    ));
                }
                handle
            };
            before_remove();
            self.require_object_identity(path, expected)?;
            #[cfg(unix)]
            {
                let opened = handle.metadata().map_err(|error| {
                    CleanError::io(error, format!("reinspect opened file {path_str}"))
                })?;
                if !expected.matches_object_metadata(&opened) {
                    return Err(Self::identity_mismatch(
                        path,
                        "opened file identity changed",
                    ));
                }
            }
            std::fs::remove_file(path)
                .map_err(|e| CleanError::io(e, format!("remove file {path_str}")))?;
        }

        info!("Permanently deleted: {:?}", path);
        Ok(())
    }

    fn require_object_identity(
        &self,
        path: &Path,
        expected: &FileIdentity,
    ) -> Result<(), CleanError> {
        let metadata =
            std::fs::symlink_metadata(path).map_err(|error| CleanError::IdentityMismatch {
                path: path.display().to_string(),
                reason: error.to_string(),
            })?;
        if expected.matches_object_metadata(&metadata) {
            Ok(())
        } else {
            Err(Self::identity_mismatch(
                path,
                "path now names a different object",
            ))
        }
    }

    fn identity_mismatch(path: &Path, reason: &str) -> CleanError {
        CleanError::IdentityMismatch {
            path: path.display().to_string(),
            reason: reason.into(),
        }
    }

    /// Check if a path is protected (system-critical or user-sensitive)
    ///
    /// Uses `Path::starts_with()` for component-based comparison,
    /// which is immune to path traversal attacks (e.g., `/Systemx` won't match `/System`).
    pub fn is_protected(&self, path: &Path) -> bool {
        if path == Path::new("/")
            || path == Path::new("/Library")
            || path == Path::new("/Applications")
        {
            return true;
        }

        // System directories — always protected (including all contents)
        const SYSTEM_DIRS: &[&str] = &[
            "/System",
            "/usr",
            "/bin",
            "/sbin",
            "/Library/Apple",
            "/Applications/Utilities",
            "/private/var/db",
            "/private/var/protected",
        ];

        for dir in SYSTEM_DIRS {
            if path.starts_with(dir) {
                return true;
            }
        }

        if let Some(home) = crate::home_dir() {
            if path == home {
                return true;
            }
            // Credential stores — protect the directory AND all of its contents.
            // These never contain junk; nothing the app does should ever delete
            // a key under here (e.g. ~/.ssh/id_rsa), even if a scanner bug marks
            // it safe or the user points a shredder at it.
            let credential_dirs = [home.join(".ssh"), home.join(".gnupg")];
            for dir in &credential_dirs {
                if path.starts_with(dir) {
                    return true;
                }
            }

            // User document directories — the directory itself is protected, but
            // individual files inside may be deleted via explicit user actions
            // (e.g. removing a duplicate). Exact-match only.
            let sensitive_dirs = [
                home.join("Documents"),
                home.join("Desktop"),
                home.join("Pictures"),
                home.join("Music"),
                home.join("Movies"),
                home.join(".config"),
            ];
            for dir in &sensitive_dirs {
                if path == dir {
                    return true;
                }
            }
        }

        // Custom protected paths (user-added)
        for protected in &self.custom_protected {
            if path.starts_with(protected) || path == protected {
                return true;
            }
        }

        false
    }

    /// Add a custom protected path
    pub fn add_protected_path(&mut self, path: PathBuf) {
        self.custom_protected.push(path);
    }
}

#[cfg(unix)]
struct DirectoryStream(*mut libc::DIR);

#[cfg(unix)]
impl DirectoryStream {
    fn open(fd: libc::c_int, path: &Path) -> Result<Self, CleanError> {
        let duplicate = unsafe { libc::dup(fd) };
        if duplicate < 0 {
            return Err(CleanError::io(
                std::io::Error::last_os_error(),
                format!("duplicate directory descriptor {}", path.display()),
            ));
        }
        let stream = unsafe { libc::fdopendir(duplicate) };
        if stream.is_null() {
            let error = std::io::Error::last_os_error();
            unsafe {
                libc::close(duplicate);
            }
            return Err(CleanError::io(
                error,
                format!("open directory stream {}", path.display()),
            ));
        }
        Ok(Self(stream))
    }

    fn next_name(&mut self) -> Option<OsString> {
        loop {
            let entry = unsafe { libc::readdir(self.0) };
            if entry.is_null() {
                return None;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            if name.to_bytes() == b"." || name.to_bytes() == b".." {
                continue;
            }
            return Some(OsString::from_vec(name.to_bytes().to_vec()));
        }
    }
}

#[cfg(unix)]
impl Drop for DirectoryStream {
    fn drop(&mut self) {
        unsafe {
            libc::closedir(self.0);
        }
    }
}

struct DeleteWorkBudget<'a, C> {
    remaining: usize,
    is_cancelled: &'a mut C,
    work: Option<&'a mut PermanentDeleteWork>,
}

impl<'a, C> DeleteWorkBudget<'a, C>
where
    C: FnMut() -> bool,
{
    fn new(is_cancelled: &'a mut C) -> Self {
        Self {
            remaining: PERMANENT_DELETE_CHUNK_ENTRIES,
            is_cancelled,
            work: None,
        }
    }

    fn with_work(is_cancelled: &'a mut C, work: &'a mut PermanentDeleteWork) -> Self {
        Self {
            remaining: PERMANENT_DELETE_CHUNK_ENTRIES,
            is_cancelled,
            work: Some(work),
        }
    }

    /// Consume one bounded unit before visiting an entry or opening a child.
    /// One shared budget follows the whole logical target through recursion.
    fn before_work(&mut self) -> Result<(), CleanError> {
        if self.remaining == 0 {
            if (self.is_cancelled)() {
                return Err(CleanError::Cancelled { completed: 0 });
            }
            self.remaining = PERMANENT_DELETE_CHUNK_ENTRIES;
        }
        self.remaining -= 1;
        Ok(())
    }
}

#[cfg(unix)]
fn open_staged_entry(
    stage: &OwnedMutationStage,
) -> Result<(OwnedFd, CString, std::fs::Metadata), CleanError> {
    let name = c_string(stage.staged_name(), stage.staged_path())?;
    let stat = stat_at(stage.stage_directory_fd(), &name, stage.staged_path())?;
    #[cfg(target_os = "linux")]
    let open_flags = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    #[cfg(target_os = "macos")]
    let open_flags = libc::O_EVTONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let open_flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let raw = unsafe { libc::openat(stage.stage_directory_fd(), name.as_ptr(), open_flags) };
    if raw < 0 {
        return Err(CleanError::io(
            std::io::Error::last_os_error(),
            "open staged delete target",
        ));
    }
    let opened = unsafe { OwnedFd::from_raw_fd(raw) };
    let metadata = metadata_for_fd(opened.as_raw_fd(), stage.staged_path())?;
    if !stat_matches_metadata(&stat, &metadata) {
        return Err(SafeDeleter::identity_mismatch(
            stage.staged_path(),
            "staged name changed while opening",
        ));
    }
    Ok((opened, name, metadata))
}

#[cfg(unix)]
fn open_directory_from_stage(
    parent_fd: libc::c_int,
    name: &CStr,
    expected: &FileIdentity,
    path: &Path,
) -> Result<OwnedFd, CleanError> {
    let raw = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            libc::O_RDONLY
                | libc::O_NONBLOCK
                | libc::O_DIRECTORY
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(CleanError::io(
            std::io::Error::last_os_error(),
            "open staged directory",
        ));
    }
    let opened = unsafe { OwnedFd::from_raw_fd(raw) };
    let metadata = metadata_for_fd(opened.as_raw_fd(), path)?;
    if !expected.matches_snapshot_metadata(&metadata) || !metadata.is_dir() {
        return Err(SafeDeleter::identity_mismatch(
            path,
            "opened staged directory differs from approved snapshot",
        ));
    }
    Ok(opened)
}

#[cfg(unix)]
fn open_approved_directory(
    path: &Path,
    expected: &FileIdentity,
) -> Result<(OwnedFd, CString, OwnedFd), CleanError> {
    use std::fs::OpenOptions;

    let parent_path = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path.file_name().ok_or_else(|| CleanError::ProtectedPath {
        path: path.display().to_string(),
    })?;
    let name = c_string(name, path)?;
    let parent = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(parent_path)
        .map_err(|error| {
            CleanError::io(
                error,
                format!("open delete parent {}", parent_path.display()),
            )
        })?;
    let raw = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY
                | libc::O_NONBLOCK
                | libc::O_DIRECTORY
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(CleanError::SymlinkAttack {
            path: path.display().to_string(),
        });
    }
    let opened = unsafe { OwnedFd::from_raw_fd(raw) };
    let metadata = metadata_for_fd(opened.as_raw_fd(), path)?;
    if !expected.matches_snapshot_metadata(&metadata) {
        return Err(SafeDeleter::identity_mismatch(
            path,
            "opened directory differs from approved snapshot",
        ));
    }
    require_named_opened_identity(parent.as_raw_fd(), &name, &metadata, path)?;
    Ok((parent.into(), name, opened))
}

#[cfg(unix)]
fn remove_directory_contents_at<C>(
    directory_fd: libc::c_int,
    display_path: &Path,
    work_budget: &mut DeleteWorkBudget<'_, C>,
    depth: usize,
) -> Result<(), CleanError>
where
    C: FnMut() -> bool,
{
    if depth > MAX_PERMANENT_DELETE_DEPTH {
        return Err(CleanError::UnsupportedTarget {
            path: display_path.display().to_string(),
            reason: format!(
                "permanent delete exceeds {MAX_PERMANENT_DELETE_DEPTH} directory levels"
            ),
        });
    }
    let mut entries = DirectoryStream::open(directory_fd, display_path)?;
    while let Some(name) = entries.next_name() {
        work_budget.before_work()?;
        let child_path = display_path.join(&name);
        let name = c_string(&name, &child_path)?;
        let before = stat_at(directory_fd, &name, &child_path)?;
        let kind = before.st_mode & libc::S_IFMT;
        if kind == libc::S_IFDIR {
            work_budget.before_work()?;
            let raw = unsafe {
                libc::openat(
                    directory_fd,
                    name.as_ptr(),
                    libc::O_RDONLY
                        | libc::O_NONBLOCK
                        | libc::O_DIRECTORY
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                )
            };
            if raw < 0 {
                return Err(CleanError::io(
                    std::io::Error::last_os_error(),
                    format!("open delete directory {}", child_path.display()),
                ));
            }
            let child = unsafe { OwnedFd::from_raw_fd(raw) };
            let opened = metadata_for_fd(child.as_raw_fd(), &child_path)?;
            if !stat_matches_metadata(&before, &opened) || !opened.is_dir() {
                return Err(SafeDeleter::identity_mismatch(
                    &child_path,
                    "directory changed while opening without following symlinks",
                ));
            }
            remove_directory_contents_at(child.as_raw_fd(), &child_path, work_budget, depth + 1)?;
            require_named_opened_identity(directory_fd, &name, &opened, &child_path)?;
            let next_descendants = match work_budget.work.as_ref() {
                Some(work) => work
                    .descendants_removed
                    .checked_add(1)
                    .ok_or(CleanError::RecoveryRequired)?,
                None => 0,
            };
            unlink_at(directory_fd, &name, libc::AT_REMOVEDIR, &child_path)?;
            if let Some(work) = work_budget.work.as_deref_mut() {
                work.descendants_removed = next_descendants;
            }
        } else {
            let (next_descendants, next_bytes) = if let Some(work) = work_budget.work.as_ref() {
                (
                    work.descendants_removed.checked_add(1),
                    work.logical_bytes_removed
                        .checked_add(before.st_size.max(0) as u64),
                )
            } else {
                (Some(0), Some(0))
            };
            let next_descendants = next_descendants.ok_or(CleanError::RecoveryRequired)?;
            let next_bytes = next_bytes.ok_or(CleanError::RecoveryRequired)?;
            unlink_at(directory_fd, &name, 0, &child_path)?;
            if let Some(work) = work_budget.work.as_deref_mut() {
                work.descendants_removed = next_descendants;
                work.logical_bytes_removed = next_bytes;
            }
            #[cfg(test)]
            if FAIL_AFTER_FIRST_STAGED_UNLINK.with(|flag| {
                let armed = flag.get();
                flag.set(false);
                if armed {
                    STAGED_IO_FAILURE_FIRED.with(|fired| fired.set(true));
                }
                armed
            }) {
                return Err(CleanError::io(
                    std::io::Error::other("forced staged recursive I/O failure"),
                    "remove staged child",
                ));
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn c_string(name: &OsStr, path: &Path) -> Result<CString, CleanError> {
    CString::new(name.as_bytes()).map_err(|_| {
        CleanError::io(
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "path contains a NUL byte"),
            format!("encode delete path {}", path.display()),
        )
    })
}

#[cfg(unix)]
fn metadata_for_fd(fd: libc::c_int, path: &Path) -> Result<std::fs::Metadata, CleanError> {
    let duplicate = unsafe { libc::dup(fd) };
    if duplicate < 0 {
        return Err(CleanError::io(
            std::io::Error::last_os_error(),
            format!("duplicate opened directory {}", path.display()),
        ));
    }
    let file = unsafe { std::fs::File::from_raw_fd(duplicate) };
    file.metadata().map_err(|error| {
        CleanError::io(
            error,
            format!("inspect opened directory {}", path.display()),
        )
    })
}

#[cfg(unix)]
fn stat_at(parent_fd: libc::c_int, name: &CStr, path: &Path) -> Result<libc::stat, CleanError> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let result = unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result != 0 {
        return Err(CleanError::io(
            std::io::Error::last_os_error(),
            format!("stat delete entry {}", path.display()),
        ));
    }
    Ok(unsafe { stat.assume_init() })
}

#[cfg(unix)]
fn stat_matches_metadata(stat: &libc::stat, metadata: &std::fs::Metadata) -> bool {
    stat.st_dev as u64 == metadata.dev()
        && stat.st_ino == metadata.ino()
        && (stat.st_mode & libc::S_IFMT) as u32 == (metadata.mode() & libc::S_IFMT as u32)
}

#[cfg(unix)]
fn require_named_opened_identity(
    parent_fd: libc::c_int,
    name: &CStr,
    opened: &std::fs::Metadata,
    path: &Path,
) -> Result<(), CleanError> {
    let named = stat_at(parent_fd, name, path)?;
    if stat_matches_metadata(&named, opened) {
        Ok(())
    } else {
        Err(SafeDeleter::identity_mismatch(
            path,
            "directory name changed during descriptor-relative traversal",
        ))
    }
}

#[cfg(unix)]
fn unlink_at(
    parent_fd: libc::c_int,
    name: &CStr,
    flags: libc::c_int,
    path: &Path,
) -> Result<(), CleanError> {
    if unsafe { libc::unlinkat(parent_fd, name.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(CleanError::io(
            std::io::Error::last_os_error(),
            format!("remove delete entry {}", path.display()),
        ))
    }
}

#[cfg(not(unix))]
fn remove_directory_portable<C>(
    path: &Path,
    work_budget: &mut DeleteWorkBudget<'_, C>,
    depth: usize,
) -> Result<(), CleanError>
where
    C: FnMut() -> bool,
{
    if depth > MAX_PERMANENT_DELETE_DEPTH {
        return Err(CleanError::UnsupportedTarget {
            path: path.display().to_string(),
            reason: format!(
                "permanent delete exceeds {MAX_PERMANENT_DELETE_DEPTH} directory levels"
            ),
        });
    }
    for entry in std::fs::read_dir(path)
        .map_err(|error| CleanError::io(error, format!("read directory {}", path.display())))?
    {
        work_budget.before_work()?;
        let child = entry
            .map_err(|error| CleanError::io(error, format!("read directory {}", path.display())))?
            .path();
        let metadata = std::fs::symlink_metadata(&child)
            .map_err(|error| CleanError::io(error, format!("stat {}", child.display())))?;
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            work_budget.before_work()?;
            remove_directory_portable(&child, work_budget, depth + 1)?;
            std::fs::remove_dir(&child).map_err(|error| {
                CleanError::io(error, format!("remove directory {}", child.display()))
            })?;
        } else {
            std::fs::remove_file(&child).map_err(|error| {
                CleanError::io(error, format!("remove file {}", child.display()))
            })?;
        }
    }
    std::fs::remove_dir(path)
        .map_err(|error| CleanError::io(error, format!("remove directory {}", path.display())))
}

impl Default for SafeDeleter {
    fn default() -> Self {
        Self::new()
    }
}

impl SafeDeleter {
    pub(super) fn execute_trash_staged_with<F, E>(
        &self,
        stage: &OwnedMutationStage,
        move_fn: F,
    ) -> Result<(), CleanError>
    where
        F: FnOnce(&Path) -> Result<(), E>,
        E: std::fmt::Display,
    {
        if let Err(error) = stage.verify() {
            tracing::error!(
                ?error,
                "verified staged Trash target failed final validation"
            );
            return Err(Self::redacted_staged_trash_failure());
        }
        #[cfg(test)]
        let hooked = TRASH_EXECUTOR_HOOK.with(|slot| slot.borrow_mut().take());
        #[cfg(test)]
        let trash_result = if let Some(hook) = hooked {
            hook(stage.staged_path())
        } else {
            self.move_to_trash_with(stage.staged_path(), move_fn)
        };
        #[cfg(not(test))]
        let trash_result = self.move_to_trash_with(stage.staged_path(), move_fn);
        if let Err(error) = trash_result {
            tracing::error!(?error, "staged Trash executor failed");
            return Err(Self::redact_trash_cause(error));
        }
        match stage.staged_entry_is_absent() {
            Ok(true) => Ok(()),
            Ok(false) => {
                tracing::error!("staged Trash executor reported success but entry remains");
                Err(Self::redacted_staged_trash_failure())
            }
            Err(error) => {
                tracing::error!(?error, "staged Trash result state is indeterminate");
                Err(Self::redacted_staged_trash_failure())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit test that forgets its Trash hook or fixture Trash must fail, never touch the
    /// user's real Trash.
    #[test]
    fn unit_tests_never_reach_the_real_trash() {
        let missing = std::env::temp_dir().join("emerald-real-trash-guard-never-exists");
        let error = SafeDeleter::new().move_to_trash(&missing).unwrap_err();
        assert!(error.to_string().contains("real Trash"), "{error}");
    }

    #[test]
    fn test_system_paths_protected() {
        let deleter = SafeDeleter::new();

        assert!(deleter.is_protected(Path::new("/System/Library")));
        assert!(deleter.is_protected(Path::new("/usr/bin")));
        assert!(deleter.is_protected(Path::new("/bin/sh")));
        assert!(deleter.is_protected(Path::new("/sbin/mount")));
        assert!(deleter.is_protected(Path::new("/Library/Apple/System")));
        assert!(deleter.is_protected(Path::new("/private/var/db/something")));
    }

    #[test]
    fn test_non_protected_paths() {
        let deleter = SafeDeleter::new();

        assert!(!deleter.is_protected(Path::new("/tmp/test.txt")));
        assert!(!deleter.is_protected(Path::new("/var/folders/test")));
        assert!(!deleter.is_protected(Path::new("/Library/Caches/com.apple.test")));
    }

    #[test]
    fn test_sensitive_dirs_protected_but_not_contents() {
        let deleter = SafeDeleter::new();

        if let Some(home) = crate::home_dir() {
            // Document directories: the directory itself is protected, but
            // individual files inside may be deleted via explicit user actions.
            assert!(deleter.is_protected(&home.join("Documents")));
            assert!(!deleter.is_protected(&home.join("Documents/test.txt")));

            // Credential stores: the directory AND all contents are protected —
            // a key must never be deletable/shreddable by the app.
            assert!(deleter.is_protected(&home.join(".ssh")));
            assert!(deleter.is_protected(&home.join(".ssh/id_rsa")));
            assert!(deleter.is_protected(&home.join(".gnupg/secring.gpg")));
        }
    }

    #[test]
    fn test_path_traversal_safe() {
        let deleter = SafeDeleter::new();

        // Path::starts_with works on components, not strings
        // "/Systemx" does NOT start_with "/System"
        assert!(!deleter.is_protected(Path::new("/Systemx/test")));
        assert!(!deleter.is_protected(Path::new("/users/test")));
    }

    #[test]
    fn test_custom_protected_path() {
        let mut deleter = SafeDeleter::new();
        deleter.add_protected_path(PathBuf::from("/custom/important"));

        assert!(deleter.is_protected(Path::new("/custom/important")));
        assert!(deleter.is_protected(Path::new("/custom/important/file.txt")));
        assert!(!deleter.is_protected(Path::new("/custom/other")));
    }

    #[test]
    fn test_delete_nonexistent_file() {
        let deleter = SafeDeleter::new();
        let result = deleter.delete(
            Path::new("/tmp/nonexistent_emerald_12345.txt"),
            DeletionMode::PermanentDelete,
        );
        assert!(result.is_ok());
    }

    #[test]
    fn test_delete_protected_path_fails() {
        let deleter = SafeDeleter::new();
        let result = deleter.delete(
            Path::new("/System/Library/test"),
            DeletionMode::PermanentDelete,
        );
        assert!(result.is_err());
    }

    #[test]
    fn trash_failure_never_falls_back_to_permanent_delete() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("must-survive.txt");
        std::fs::write(&path, b"survive").unwrap();

        let error = SafeDeleter::new()
            .move_to_trash_with(&path, |_| Err("forced Trash failure"))
            .expect_err("forced Trash failure must surface");

        assert!(matches!(error, CleanError::TrashFailed { .. }));
        assert_eq!(std::fs::read(&path).unwrap(), b"survive");
    }

    #[test]
    #[cfg(unix)]
    fn directory_replacement_before_recursive_remove_is_rejected() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let path = temp_dir.path().join("approved");
        let moved = temp_dir.path().join("approved-moved");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("approved.txt"), b"approved").unwrap();
        let expected = FileIdentity::capture(&path).unwrap();

        let error = SafeDeleter::new()
            .permanent_delete_with_hook(&path, &expected, || {
                std::fs::rename(&path, &moved).unwrap();
                std::fs::create_dir(&path).unwrap();
                std::fs::write(path.join("replacement.txt"), b"must survive").unwrap();
            })
            .expect_err("a same-path replacement must invalidate deletion");

        assert!(matches!(error, CleanError::IdentityMismatch { .. }));
        assert_eq!(
            std::fs::read(path.join("replacement.txt")).unwrap(),
            b"must survive"
        );
        assert_eq!(
            std::fs::read(moved.join("approved.txt")).unwrap(),
            b"approved"
        );
    }

    // ── Security tests ────────────────────────────────────────

    #[test]
    fn test_symlink_not_followed_on_permanent_delete() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let target_file = temp_dir.path().join("real_file.txt");
        let symlink_path = temp_dir.path().join("symlink_to_file");

        std::fs::write(&target_file, "important data").unwrap();
        std::os::unix::fs::symlink(&target_file, &symlink_path).unwrap();

        let deleter = SafeDeleter::new();
        // The mutation authority never grants a capability to a symlink.
        let result = deleter.delete(&symlink_path, DeletionMode::PermanentDelete);
        assert!(matches!(result, Err(CleanError::UnsupportedTarget { .. })));

        // Both the link and its target remain untouched.
        assert!(symlink_path.symlink_metadata().is_ok());
        assert!(target_file.exists());
        assert_eq!(
            std::fs::read_to_string(&target_file).unwrap(),
            "important data"
        );
    }

    #[test]
    fn test_symlink_dir_not_followed() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let real_dir = temp_dir.path().join("real_dir");
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::write(real_dir.join("data.txt"), "secret").unwrap();

        let symlink_dir = temp_dir.path().join("link_dir");
        std::os::unix::fs::symlink(&real_dir, &symlink_dir).unwrap();

        let deleter = SafeDeleter::new();
        let result = deleter.delete(&symlink_dir, DeletionMode::PermanentDelete);
        assert!(matches!(result, Err(CleanError::UnsupportedTarget { .. })));

        // Both the link and the real directory survive.
        assert!(symlink_dir.symlink_metadata().is_ok());
        assert!(real_dir.exists());
        assert_eq!(
            std::fs::read_to_string(real_dir.join("data.txt")).unwrap(),
            "secret"
        );
    }
}
