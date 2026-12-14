//! Private object-bound metadata captured for deletion previews.

use super::{CleanError, FileIdentity, FileKind, MAX_TRANSFORM_TREE_DEPTH};
#[cfg(test)]
use std::cell::RefCell;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::ffi::CString;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

/// What a directory tree held when it was approved. Every entry below the root is counted
/// and folded into a process-keyed, order-independent digest instead of being kept in a
/// list, so memory does not grow with the tree. Links are recorded as entries, never followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::cleaner) struct DeletionTreeIdentity {
    pub(super) root: FileIdentity,
    descendants: u64,
    /// Sizes of every non-directory entry, as recursive removal accounts them.
    non_directory_bytes: u64,
    digest: [u64; 2],
}

/// Most entries one tree may hold; beyond this, walking it twice before a move would take
/// minutes, so the tree is refused rather than half checked.
pub(crate) const MAX_DELETION_TREE_ENTRIES: u64 = 2_000_000;

/// Random per process: the digest only ever compares trees captured by this process, and an
/// outside writer cannot steer a change toward a collision without the keys.
fn tree_keys() -> &'static [std::collections::hash_map::RandomState; 2] {
    static KEYS: std::sync::OnceLock<[std::collections::hash_map::RandomState; 2]> =
        std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        [
            std::collections::hash_map::RandomState::new(),
            std::collections::hash_map::RandomState::new(),
        ]
    })
}

struct TreeDigest {
    max_entries: u64,
    descendants: u64,
    non_directory_bytes: u64,
    digest: [u64; 2],
}

impl TreeDigest {
    fn new(max_entries: u64) -> Self {
        Self {
            max_entries,
            descendants: 0,
            non_directory_bytes: 0,
            digest: [0; 2],
        }
    }

    fn add(&mut self, relative: &Path, identity: &FileIdentity) -> Result<(), CleanError> {
        use std::hash::{BuildHasher, Hash, Hasher};
        if self.descendants >= self.max_entries {
            return Err(CleanError::UnsupportedTarget {
                path: relative.display().to_string(),
                reason: format!("deletion tree exceeds {} entries", self.max_entries),
            });
        }
        self.descendants += 1;
        if identity.kind != FileKind::Directory {
            self.non_directory_bytes = self
                .non_directory_bytes
                .checked_add(identity.size)
                .ok_or_else(|| CleanError::UnsupportedTarget {
                    path: relative.display().to_string(),
                    reason: "deletion tree byte accounting overflow".into(),
                })?;
        }
        for (sum, keys) in self.digest.iter_mut().zip(tree_keys()) {
            let mut hasher = keys.build_hasher();
            relative.as_os_str().as_encoded_bytes().hash(&mut hasher);
            (
                identity.device,
                identity.inode,
                identity.kind as u8,
                identity.size,
                identity.modified_seconds,
                identity.modified_nanoseconds,
            )
                .hash(&mut hasher);
            *sum = sum.wrapping_add(hasher.finish());
        }
        Ok(())
    }

    fn finish(self, root: FileIdentity) -> DeletionTreeIdentity {
        DeletionTreeIdentity {
            root,
            descendants: self.descendants,
            non_directory_bytes: self.non_directory_bytes,
            digest: self.digest,
        }
    }
}

pub(crate) struct OwnedMutationStage {
    original_path: PathBuf,
    #[cfg(any(not(unix), test))]
    stage_directory: PathBuf,
    staged_path: PathBuf,
    approved_identity: FileIdentity,
    approved_content_digest: Option<[u8; 32]>,
    approved_tree: Option<DeletionTreeIdentity>,
    #[cfg(unix)]
    parent_fd: OwnedFd,
    #[cfg(unix)]
    stage_fd: OwnedFd,
    stage_name: PathBuf,
    stage_identity: FileIdentity,
    expected_parent: FileIdentity,
}

#[cfg(unix)]
struct PendingPrivateStage {
    parent_fd: Option<OwnedFd>,
    stage_fd: Option<OwnedFd>,
    stage_name: Option<CString>,
    stage_path: PathBuf,
    stage_identity: Option<FileIdentity>,
}

#[cfg(unix)]
impl Drop for PendingPrivateStage {
    fn drop(&mut self) {
        let (Some(parent), Some(name)) = (self.parent_fd.as_ref(), self.stage_name.as_ref()) else {
            return;
        };
        let Ok(stat) = super::stat_at(parent.as_raw_fd(), name) else {
            return;
        };
        if stat.kind() != super::TransformTreeFileKind::Directory {
            return;
        }
        if let Some(identity) = &self.stage_identity {
            if stat.device != identity.device || stat.inode != identity.inode {
                return;
            }
        }
        unsafe {
            libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR);
        }
    }
}

#[cfg(unix)]
impl PendingPrivateStage {
    fn disarm(mut self) -> (OwnedFd, OwnedFd, PathBuf, FileIdentity) {
        let parent = self.parent_fd.take().unwrap();
        let stage = self.stage_fd.take().unwrap();
        (
            parent,
            stage,
            self.stage_path.clone(),
            self.stage_identity.take().unwrap(),
        )
    }
}

pub(super) enum StageAbort {
    Restored(CleanError),
    Retained {
        public_error: CleanError,
        recovery_path: PathBuf,
    },
}

impl OwnedMutationStage {
    pub(crate) fn staged_path(&self) -> &Path {
        &self.staged_path
    }

    pub(crate) fn approved_identity(&self) -> &FileIdentity {
        &self.approved_identity
    }

    pub(crate) fn approved_tree(&self) -> Option<&DeletionTreeIdentity> {
        self.approved_tree.as_ref()
    }
    #[cfg(unix)]
    pub(crate) fn stage_directory_fd(&self) -> libc::c_int {
        self.stage_fd.as_raw_fd()
    }
    #[cfg(unix)]
    pub(crate) fn staged_name(&self) -> &std::ffi::OsStr {
        self.staged_path.file_name().unwrap()
    }
    #[cfg(unix)]
    pub(super) fn acquire(target: &super::ApprovedMutation) -> Result<Self, CleanError> {
        let parent = target
            .canonical_path
            .parent()
            .ok_or_else(|| CleanError::InvalidScope {
                path: target.path.display().to_string(),
                reason: "target has no parent".into(),
            })?;
        let basename =
            target
                .canonical_path
                .file_name()
                .ok_or_else(|| CleanError::InvalidScope {
                    path: target.path.display().to_string(),
                    reason: "target has no basename".into(),
                })?;
        let basename_c =
            CString::new(basename.as_encoded_bytes()).map_err(|_| CleanError::InvalidScope {
                path: target.path.display().to_string(),
                reason: "NUL in basename".into(),
            })?;
        let pending = create_private_stage(parent, &target.parent_identity)?;
        #[cfg(test)]
        fire_test_hook(ObjectStageTestPoint::BeforeOwnershipRename);
        #[cfg(test)]
        if consume_forced_failure(ForcedStageFailure::Erofs) {
            return Err(CleanError::io(
                std::io::Error::from_raw_os_error(libc::EROFS),
                "atomically acquire mutation target",
            ));
        }
        #[cfg(test)]
        if consume_forced_failure(ForcedStageFailure::Exdev) {
            return Err(CleanError::io(
                std::io::Error::from_raw_os_error(libc::EXDEV),
                "atomically acquire mutation target",
            ));
        }
        let ledger_id = pending
            .stage_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        crate::cleaner::recovery_ledger::record_staged(&crate::cleaner::recovery_ledger::Staged {
            id: &ledger_id,
            original: &target.path,
            recovery: &pending.stage_path.join(basename),
            device: target.identity.device,
            inode: target.identity.inode,
            directory: target.identity.is_directory(),
        });
        if let Err(error) = rename_at_no_replace(
            pending.parent_fd.as_ref().unwrap().as_raw_fd(),
            &basename_c,
            pending.stage_fd.as_ref().unwrap().as_raw_fd(),
            &basename_c,
        ) {
            crate::cleaner::recovery_ledger::record_settled(&ledger_id);
            return Err(CleanError::io(error, "atomically acquire mutation target"));
        }
        let (parent_fd, stage_fd, stage_directory, stage_identity) = pending.disarm();
        #[cfg(test)]
        fire_test_hook(ObjectStageTestPoint::AfterOwnershipRename);
        let stage_name = stage_directory.file_name().unwrap().to_owned();
        let staged_path = stage_directory.join(basename);
        Ok(Self {
            original_path: target.path.clone(),
            #[cfg(test)]
            stage_directory,
            staged_path,
            approved_identity: target.identity.clone(),
            approved_content_digest: target.content_digest,
            approved_tree: target.deletion_tree.clone(),
            parent_fd,
            stage_fd,
            stage_name: stage_name.into(),
            stage_identity,
            expected_parent: target.parent_identity.clone(),
        })
    }

    #[cfg(not(unix))]
    pub(super) fn acquire(target: &super::ApprovedMutation) -> Result<Self, CleanError> {
        Err(CleanError::UnsupportedTarget {
            path: target.path.display().to_string(),
            reason: "atomic object staging is unsupported on this platform".into(),
        })
    }

    pub(crate) fn verify(&self) -> Result<(), CleanError> {
        #[cfg(unix)]
        {
            let name = CString::new(self.staged_name().as_encoded_bytes()).map_err(|_| {
                CleanError::InvalidPlan {
                    reason: "staged basename contains NUL".into(),
                }
            })?;
            #[cfg(target_os = "linux")]
            let open_flags = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            #[cfg(target_os = "macos")]
            let open_flags = libc::O_EVTONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let open_flags = {
                return Err(CleanError::UnsupportedTarget {
                    path: self.staged_path.display().to_string(),
                    reason: "descriptor-bound staged verification is unsupported on this platform"
                        .into(),
                });
            };
            let raw = unsafe { libc::openat(self.stage_fd.as_raw_fd(), name.as_ptr(), open_flags) };
            if raw < 0 {
                return Err(CleanError::io(
                    std::io::Error::last_os_error(),
                    "open staged mutation target",
                ));
            }
            let opened = unsafe { OwnedFd::from_raw_fd(raw) };
            let metadata = super::metadata_for_fd(opened.as_raw_fd())
                .map_err(|error| CleanError::io(error, "verify staged mutation target"))?;
            let current = FileIdentity::from_metadata(&metadata);
            let named = super::stat_at(self.stage_fd.as_raw_fd(), &name)
                .map_err(|error| CleanError::io(error, "verify staged mutation name"))?;
            if named.device != current.device
                || named.inode != current.inode
                || named.size != current.size
                || named.modified_seconds != current.modified_seconds
                || named.modified_nanoseconds != current.modified_nanoseconds
            {
                return Err(CleanError::IdentityMismatch {
                    path: self.original_path.display().to_string(),
                    reason: "staged name changed while opening".into(),
                });
            }
            if current != self.approved_identity {
                return Err(CleanError::IdentityMismatch {
                    path: self.original_path.display().to_string(),
                    reason: "staged object identity changed".into(),
                });
            }
            if let Some(expected_digest) = self.approved_content_digest {
                let content_raw = unsafe {
                    libc::openat(
                        self.stage_fd.as_raw_fd(),
                        name.as_ptr(),
                        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    )
                };
                if content_raw < 0 {
                    return Err(CleanError::io(
                        std::io::Error::last_os_error(),
                        "open staged content for digest verification",
                    ));
                }
                let mut content = unsafe { std::fs::File::from_raw_fd(content_raw) };
                let content_metadata = content.metadata().map_err(|error| {
                    CleanError::io(error, "stat staged content for digest verification")
                })?;
                if !self
                    .approved_identity
                    .matches_snapshot_metadata(&content_metadata)
                {
                    return Err(CleanError::IdentityMismatch {
                        path: self.original_path.display().to_string(),
                        reason: "staged content identity changed before digest verification".into(),
                    });
                }
                let mut total_bytes = 0;
                let actual_digest = super::hash_bounded_open_file(
                    &mut content,
                    self.approved_identity.logical_size(),
                    &mut total_bytes,
                    self.approved_identity.logical_size(),
                    Path::new(""),
                )?;
                let after = content.metadata().map_err(|error| {
                    CleanError::io(error, "restat staged content after digest verification")
                })?;
                if actual_digest != expected_digest
                    || !self.approved_identity.matches_snapshot_metadata(&after)
                {
                    return Err(CleanError::IdentityMismatch {
                        path: self.original_path.display().to_string(),
                        reason: "staged content changed after duplicate approval".into(),
                    });
                }
            }
            if let Some(tree) = &self.approved_tree {
                if !tree.matches_open_directory_fd(opened.as_raw_fd())? {
                    return Err(CleanError::IdentityMismatch {
                        path: self.original_path.display().to_string(),
                        reason: "staged directory tree changed".into(),
                    });
                }
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let current = FileIdentity::capture(&self.staged_path)
                .map_err(|error| CleanError::io(error, "verify staged mutation target"))?;
            if current != self.approved_identity {
                return Err(CleanError::IdentityMismatch {
                    path: self.original_path.display().to_string(),
                    reason: "staged object identity changed".into(),
                });
            }
            if let Some(tree) = &self.approved_tree {
                if !tree.matches_at(&self.staged_path)? {
                    return Err(CleanError::IdentityMismatch {
                        path: self.original_path.display().to_string(),
                        reason: "staged directory tree changed".into(),
                    });
                }
            }
            Ok(())
        }
    }

    #[cfg(test)]
    pub(super) fn fire_after_verify_hook() {
        fire_test_hook(ObjectStageTestPoint::AfterVerify);
    }

    #[cfg(test)]
    pub(super) fn fire_before_trash_commit_hook() {
        fire_test_hook(ObjectStageTestPoint::BeforeTrashCommit);
    }

    /// Return whether the approved staged entry is absent. Any result other
    /// than a definite ENOENT is treated as indeterminate by the caller.
    #[cfg(unix)]
    pub(crate) fn staged_entry_is_absent(&self) -> Result<bool, CleanError> {
        let name = CString::new(self.staged_name().as_encoded_bytes()).map_err(|_| {
            CleanError::InvalidPlan {
                reason: "staged basename contains NUL".into(),
            }
        })?;
        match super::stat_at(self.stage_fd.as_raw_fd(), &name) {
            Ok(_) => Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
            Err(error) => Err(CleanError::io(error, "inspect staged Trash result")),
        }
    }

    /// Strict restore: only an object that still passes the full approval check goes back.
    /// Used after our own deletion has started changing it.
    #[cfg(unix)]
    pub(super) fn restore_or_retain(self, cause: CleanError) -> StageAbort {
        if self.verify().is_err() {
            return self.retain(cause);
        }
        self.undo_rename_or_retain(cause)
    }

    /// Undoes the ownership rename where nothing but that rename touched the object (a failed
    /// staged check, a failed Trash move). The staged entry goes back when it is still the
    /// approved object (device, inode, kind), even if another process changed what is inside
    /// it meanwhile, and only into an empty original name; anything else is retained.
    #[cfg(unix)]
    pub(super) fn undo_rename_or_retain(self, cause: CleanError) -> StageAbort {
        #[cfg(test)]
        fire_test_hook(ObjectStageTestPoint::BeforeRollback);
        let name =
            CString::new(self.original_path.file_name().unwrap().as_encoded_bytes()).unwrap();
        let Ok(staged) = super::stat_at(self.stage_fd.as_raw_fd(), &name) else {
            return self.retain(cause);
        };
        let same_kind = match staged.kind() {
            super::TransformTreeFileKind::Directory => self.approved_identity.is_directory(),
            super::TransformTreeFileKind::File => self.approved_identity.is_file(),
            _ => false,
        };
        if staged.inode != self.approved_identity.inode
            || staged.device != self.approved_identity.device
            || !same_kind
        {
            return self.retain(cause);
        }
        if rename_at_no_replace(
            self.stage_fd.as_raw_fd(),
            &name,
            self.parent_fd.as_raw_fd(),
            &name,
        )
        .is_err()
        {
            return self.retain(cause);
        }
        let _ = unsafe {
            libc::unlinkat(
                self.parent_fd.as_raw_fd(),
                CString::new(self.stage_name.as_os_str().as_bytes())
                    .unwrap()
                    .as_ptr(),
                libc::AT_REMOVEDIR,
            )
        };
        crate::cleaner::recovery_ledger::record_settled(&self.ledger_id());
        StageAbort::Restored(cause)
    }

    fn ledger_id(&self) -> String {
        self.stage_name.to_string_lossy().into_owned()
    }

    /// Leaves the object where it is and records it durably, so it can be found and put back.
    #[cfg(unix)]
    fn retain(self, cause: CleanError) -> StageAbort {
        crate::cleaner::recovery_ledger::record_retained(
            &crate::cleaner::recovery_ledger::Staged {
                id: &self.ledger_id(),
                original: &self.original_path,
                recovery: &self.staged_path,
                device: self.approved_identity.device,
                inode: self.approved_identity.inode,
                directory: self.approved_identity.is_directory(),
            },
        );
        StageAbort::Retained {
            public_error: cause,
            recovery_path: self.staged_path.clone(),
        }
    }

    #[cfg(unix)]
    pub(super) fn finish_empty(self) -> Result<(), CleanError> {
        // Only called once the object has moved on as planned.
        crate::cleaner::recovery_ledger::record_settled(&self.ledger_id());
        let stage_name = CString::new(self.stage_name.as_os_str().as_bytes()).unwrap();
        validate_stage_namespace(
            self.parent_fd.as_raw_fd(),
            self.stage_fd.as_raw_fd(),
            &stage_name,
            &self.expected_parent,
            &self.stage_identity,
        )?;
        if !super::directory_names(self.stage_fd.as_raw_fd(), 1, Path::new(""))
            .map_err(|error| {
                CleanError::io(
                    std::io::Error::other(error.to_string()),
                    "inspect mutation stage",
                )
            })?
            .is_empty()
        {
            return Err(CleanError::InvalidPlan {
                reason: "mutation stage is not empty".into(),
            });
        }
        #[cfg(test)]
        if consume_finish_empty_failure() {
            return Err(CleanError::io(
                std::io::Error::other("forced stage cleanup failure"),
                "remove empty mutation stage",
            ));
        }
        let status = unsafe {
            libc::unlinkat(
                self.parent_fd.as_raw_fd(),
                stage_name.as_ptr(),
                libc::AT_REMOVEDIR,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(CleanError::io(
                std::io::Error::last_os_error(),
                "remove empty mutation stage",
            ))
        }
    }
}

#[cfg(not(unix))]
impl OwnedMutationStage {
    pub(super) fn restore_or_retain(self, cause: CleanError) -> StageAbort {
        StageAbort::Retained {
            public_error: cause,
            recovery_path: self.staged_path,
        }
    }

    pub(super) fn undo_rename_or_retain(self, cause: CleanError) -> StageAbort {
        self.restore_or_retain(cause)
    }

    pub(super) fn finish_empty(self) -> Result<(), CleanError> {
        Err(CleanError::UnsupportedTarget {
            path: self.stage_directory.display().to_string(),
            reason: "descriptor-bound staging is unsupported on this platform".into(),
        })
    }
}

#[cfg(unix)]
fn create_private_stage(
    parent: &Path,
    expected_parent: &FileIdentity,
) -> Result<PendingPrivateStage, CleanError> {
    {
        #[cfg(test)]
        if consume_forced_failure(ForcedStageFailure::Unsupported) {
            return Err(CleanError::UnsupportedTarget {
                path: parent.display().to_string(),
                reason: "atomic object staging is unsupported on this platform".into(),
            });
        }
        use rand::{rngs::OsRng, TryRngCore};
        use std::os::unix::fs::OpenOptionsExt;
        let parent_file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(parent)
            .map_err(|error| CleanError::io(error, "open mutation parent"))?;
        let parent_fd = unsafe { OwnedFd::from_raw_fd(parent_file.into_raw_fd()) };
        let parent_metadata = super::metadata_for_fd(parent_fd.as_raw_fd())
            .map_err(|error| CleanError::io(error, "stat mutation parent"))?;
        let current_parent = FileIdentity::from_metadata(&parent_metadata);
        // Directory timestamps and size change when a child is removed.  The
        // parent binding protects the directory object itself, not its
        // mutable contents; compare stable object identity only.
        if current_parent.device != expected_parent.device
            || current_parent.inode != expected_parent.inode
            || current_parent.kind != expected_parent.kind
        {
            return Err(CleanError::IdentityMismatch {
                path: parent.display().to_string(),
                reason: "canonical parent changed".into(),
            });
        }
        for _ in 0..16 {
            let mut token = [0u8; 16];
            OsRng.try_fill_bytes(&mut token).map_err(|error| {
                CleanError::io(
                    std::io::Error::other(error.to_string()),
                    "generate mutation stage name",
                )
            })?;
            let name = format!(".emerald-stage-{}", hex::encode(token));
            let c_name = CString::new(name.as_bytes()).unwrap();
            let status = unsafe { libc::mkdirat(parent_fd.as_raw_fd(), c_name.as_ptr(), 0o700) };
            if status == 0 {
                let stage_path = parent.join(&name);
                let stage_fd = super::open_at(
                    parent_fd.as_raw_fd(),
                    &c_name,
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
                .map_err(|error| {
                    let _ = unsafe {
                        libc::unlinkat(parent_fd.as_raw_fd(), c_name.as_ptr(), libc::AT_REMOVEDIR)
                    };
                    CleanError::io(error, "open private mutation stage")
                })?;
                let mut pending = PendingPrivateStage {
                    parent_fd: Some(parent_fd),
                    stage_fd: Some(stage_fd),
                    stage_name: Some(c_name),
                    stage_path,
                    stage_identity: None,
                };
                #[cfg(test)]
                if consume_forced_failure(ForcedStageFailure::Metadata) {
                    return Err(CleanError::io(
                        std::io::Error::other("forced metadata failure"),
                        "stat private mutation stage",
                    ));
                }
                let metadata =
                    super::metadata_for_fd(pending.stage_fd.as_ref().unwrap().as_raw_fd())
                        .map_err(|error| CleanError::io(error, "stat private mutation stage"))?;
                pending.stage_identity = Some(FileIdentity::from_metadata(&metadata));
                validate_stage_namespace(
                    pending.parent_fd.as_ref().unwrap().as_raw_fd(),
                    pending.stage_fd.as_ref().unwrap().as_raw_fd(),
                    pending.stage_name.as_ref().unwrap(),
                    expected_parent,
                    pending.stage_identity.as_ref().unwrap(),
                )?;
                return Ok(pending);
            }
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(CleanError::io(error, "create private mutation stage"));
            }
        }
        Err(CleanError::io(
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "stage name collision limit exceeded",
            ),
            "create private mutation stage",
        ))
    }
}

#[cfg(unix)]
fn validate_stage_namespace(
    parent_fd: libc::c_int,
    stage_fd: libc::c_int,
    stage_name: &CString,
    expected_parent: &FileIdentity,
    expected_stage: &FileIdentity,
) -> Result<(), CleanError> {
    let parent_metadata = super::metadata_for_fd(parent_fd)
        .map_err(|error| CleanError::io(error, "stat mutation parent"))?;
    let current_parent = FileIdentity::from_metadata(&parent_metadata);
    if current_parent.device != expected_parent.device
        || current_parent.inode != expected_parent.inode
        || current_parent.kind != expected_parent.kind
    {
        return Err(CleanError::IdentityMismatch {
            path: "mutation parent".into(),
            reason: "parent descriptor identity changed".into(),
        });
    }
    let metadata = super::metadata_for_fd(stage_fd)
        .map_err(|error| CleanError::io(error, "stat private mutation stage"))?;
    let identity = FileIdentity::from_metadata(&metadata);
    use std::os::unix::fs::MetadataExt;
    if identity.device != expected_stage.device
        || identity.inode != expected_stage.inode
        || identity.kind != expected_stage.kind
        || identity.kind != FileKind::Directory
        || metadata.mode() & 0o777 != 0o700
        || metadata.uid() != unsafe { libc::geteuid() }
        || identity.device != expected_parent.device
    {
        return Err(CleanError::InvalidScope {
            path: "private mutation stage".into(),
            reason: "private stage namespace validation failed".into(),
        });
    }
    let by_name = super::stat_at(parent_fd, stage_name)
        .map_err(|error| CleanError::io(error, "revalidate private mutation stage"))?;
    if by_name.device != identity.device
        || by_name.inode != identity.inode
        || by_name.kind() != super::TransformTreeFileKind::Directory
    {
        return Err(CleanError::IdentityMismatch {
            path: "private mutation stage".into(),
            reason: "private stage name no longer names opened directory".into(),
        });
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn rename_at_no_replace(
    source_dir_fd: libc::c_int,
    source: &CString,
    destination_dir_fd: libc::c_int,
    destination: &CString,
) -> std::io::Result<()> {
    let status = unsafe {
        libc::renameatx_np(
            source_dir_fd,
            source.as_ptr(),
            destination_dir_fd,
            destination.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn rename_at_no_replace(
    source_dir_fd: libc::c_int,
    source: &CString,
    destination_dir_fd: libc::c_int,
    destination: &CString,
) -> std::io::Result<()> {
    let status = unsafe {
        libc::renameat2(
            source_dir_fd,
            source.as_ptr(),
            destination_dir_fd,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub(crate) enum ObjectStageTestPoint {
    BeforeEntryStat,
    BeforeEntryEnumeration,
    BeforeRootOpen,
    BeforeOwnershipRename,
    AfterOwnershipRename,
    BeforeRollback,
    AfterVerify,
    BeforeTrashCommit,
}

#[cfg(test)]
type ObjectStageTestHook = (ObjectStageTestPoint, Box<dyn FnOnce()>);
#[cfg(test)]
thread_local! { static TEST_HOOK: RefCell<Option<ObjectStageTestHook>> = RefCell::new(None); }
#[cfg(test)]
thread_local! { static FORCED_FAILURE: RefCell<Option<ForcedStageFailure>> = const { RefCell::new(None) }; }
#[cfg(test)]
thread_local! { static FAIL_FINISH_EMPTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForcedStageFailure {
    Unsupported,
    Exdev,
    Erofs,
    Metadata,
}

#[cfg(test)]
pub(crate) fn install_test_hook(point: ObjectStageTestPoint, hook: impl FnOnce() + 'static) {
    TEST_HOOK.with(|cell| *cell.borrow_mut() = Some((point, Box::new(hook))));
}
#[cfg(test)]
pub(crate) fn inject_finish_empty_failure() {
    FAIL_FINISH_EMPTY.with(|flag| flag.set(true));
}
#[cfg(test)]
fn consume_finish_empty_failure() -> bool {
    FAIL_FINISH_EMPTY.with(|flag| {
        let armed = flag.get();
        flag.set(false);
        armed
    })
}

#[cfg(test)]
fn consume_forced_failure(failure: ForcedStageFailure) -> bool {
    FORCED_FAILURE.with(|slot| {
        if *slot.borrow() == Some(failure) {
            *slot.borrow_mut() = None;
            true
        } else {
            false
        }
    })
}

#[cfg(test)]
pub(super) fn install_forced_failure(failure: ForcedStageFailure) {
    FORCED_FAILURE.with(|slot| *slot.borrow_mut() = Some(failure));
}

#[cfg(test)]
fn fire_test_hook(point: ObjectStageTestPoint) {
    TEST_HOOK.with(|cell| {
        let hook = cell.borrow_mut().take();
        if let Some((installed, hook)) = hook {
            if installed as u8 == point as u8 {
                hook();
            } else {
                *cell.borrow_mut() = Some((installed, hook));
            }
        }
    });
}

impl DeletionTreeIdentity {
    pub(in crate::cleaner) fn capture(root: &Path) -> Result<Self, CleanError> {
        Self::capture_with_limits(root, MAX_DELETION_TREE_ENTRIES, MAX_TRANSFORM_TREE_DEPTH)
    }

    /// Recursive permanent removal keeps the bounded work it had before trees were digested.
    pub(crate) fn within_permanent_removal_bounds(&self) -> bool {
        super::fits_permanent_removal(self.descendants, self.non_directory_bytes)
    }

    #[cfg(any(not(unix), test))]
    pub(in crate::cleaner) fn matches_at(&self, root: &Path) -> Result<bool, CleanError> {
        let current = Self::capture(root)?;
        Ok(self == &current)
    }

    #[cfg(unix)]
    pub(crate) fn matches_open_directory_fd(&self, fd: libc::c_int) -> Result<bool, CleanError> {
        let independent = super::open_at(
            fd,
            &CString::new(".").expect("literal contains no NUL"),
            libc::O_RDONLY
                | libc::O_NONBLOCK
                | libc::O_DIRECTORY
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC,
        )
        .map_err(|error| CleanError::io(error, "reopen deletion tree root"))?;
        let metadata = super::metadata_for_fd(independent.as_raw_fd())
            .map_err(|error| CleanError::io(error, "stat opened deletion tree root"))?;
        let mut digest = TreeDigest::new(MAX_DELETION_TREE_ENTRIES);
        capture_directory_fd(
            independent.as_raw_fd(),
            None,
            Path::new(""),
            0,
            MAX_TRANSFORM_TREE_DEPTH,
            &mut digest,
        )?;
        Ok(*self == digest.finish(FileIdentity::from_metadata(&metadata)))
    }

    pub(crate) fn descendant_count(&self) -> u64 {
        self.descendants
    }
    pub(crate) fn logical_bytes(&self) -> Option<u64> {
        Some(self.non_directory_bytes)
    }

    fn capture_with_limits(
        root: &Path,
        max_entries: u64,
        max_depth: usize,
    ) -> Result<Self, CleanError> {
        #[cfg(unix)]
        {
            capture_descriptor_tree(root, max_entries, max_depth)
        }

        #[cfg(not(unix))]
        {
            let root_metadata = std::fs::symlink_metadata(root).map_err(|error| {
                CleanError::io(error, format!("capture deletion tree {}", root.display()))
            })?;
            let root_identity = FileIdentity::from_metadata(&root_metadata);
            if root_identity.kind != FileKind::Directory {
                return Err(CleanError::UnsupportedTarget {
                    path: root.display().to_string(),
                    reason: "deletion tree root must be a directory".into(),
                });
            }

            let mut digest = TreeDigest::new(max_entries);
            capture_directory(root, Path::new(""), 0, max_depth, &mut digest)?;
            Ok(digest.finish(root_identity))
        }
    }
}

#[cfg(unix)]
fn capture_descriptor_tree(
    root: &Path,
    max_entries: u64,
    max_depth: usize,
) -> Result<DeletionTreeIdentity, CleanError> {
    #[cfg(test)]
    fire_test_hook(ObjectStageTestPoint::BeforeRootOpen);
    let name = CString::new(root.as_os_str().as_bytes()).map_err(|_| {
        CleanError::io(
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "NUL in root"),
            "open deletion tree",
        )
    })?;
    let raw = unsafe {
        libc::open(
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(CleanError::io(
            std::io::Error::last_os_error(),
            format!("open deletion tree {}", root.display()),
        ));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let root_metadata = super::metadata_for_fd(fd.as_raw_fd())
        .map_err(|error| CleanError::io(error, "stat deletion tree root"))?;
    let root_identity = FileIdentity::from_metadata(&root_metadata);
    if root_identity.kind != FileKind::Directory {
        return Err(CleanError::UnsupportedTarget {
            path: root.display().to_string(),
            reason: "deletion tree root must be a directory".into(),
        });
    }
    let mut digest = TreeDigest::new(max_entries);
    capture_directory_fd(
        fd.as_raw_fd(),
        Some(root),
        Path::new(""),
        0,
        max_depth,
        &mut digest,
    )?;
    Ok(digest.finish(root_identity))
}

/// `root` names the tree for the consent check (none when revalidating an already captured one).
#[cfg(unix)]
fn capture_directory_fd(
    fd: libc::c_int,
    root: Option<&Path>,
    relative: &Path,
    depth: usize,
    max_depth: usize,
    digest: &mut TreeDigest,
) -> Result<(), CleanError> {
    if depth > max_depth {
        return Err(CleanError::UnsupportedTarget {
            path: relative.display().to_string(),
            reason: format!("deletion tree exceeds {max_depth} directory levels"),
        });
    }
    #[cfg(test)]
    fire_test_hook(ObjectStageTestPoint::BeforeEntryEnumeration);
    let remaining = digest.max_entries.saturating_sub(digest.descendants) as usize;
    for name in super::directory_names(fd, remaining, relative)? {
        let child_relative = relative.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
        #[cfg(test)]
        fire_test_hook(ObjectStageTestPoint::BeforeEntryStat);
        let stat = super::stat_at(fd, &name)
            .map_err(|error| CleanError::io(error, "stat deletion tree entry"))?;
        let kind = stat.kind();
        if kind == super::TransformTreeFileKind::Other {
            return Err(CleanError::UnsupportedTarget {
                path: child_relative.display().to_string(),
                reason: "deletion trees cannot contain special files".into(),
            });
        }
        let identity = FileIdentity {
            device: stat.device,
            inode: stat.inode,
            kind: match kind {
                super::TransformTreeFileKind::File => FileKind::File,
                // Moved or unlinked as an entry; its target is never opened.
                super::TransformTreeFileKind::Symlink => FileKind::Symlink,
                _ => FileKind::Directory,
            },
            size: stat.size,
            modified_seconds: stat.modified_seconds,
            modified_nanoseconds: stat.modified_nanoseconds,
        };
        digest.add(&child_relative, &identity)?;
        if kind == super::TransformTreeFileKind::Directory {
            // Opening a Music or Photos library makes macOS ask: refuse the tree instead.
            if root.is_some_and(|root| {
                crate::scanner::consent_guarded::is_consent_guarded(
                    root,
                    &root.join(&child_relative),
                )
            }) {
                return Err(CleanError::UnsupportedTarget {
                    path: child_relative.display().to_string(),
                    reason: "deletion trees cannot hold a place macOS guards".into(),
                });
            }
            let child_fd = super::open_at(
                fd,
                &name,
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
            .map_err(|error| CleanError::io(error, "open deletion tree child"))?;
            capture_directory_fd(
                child_fd.as_raw_fd(),
                root,
                &child_relative,
                depth + 1,
                max_depth,
                digest,
            )?;
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn capture_directory(
    root: &Path,
    relative_directory: &Path,
    depth: usize,
    max_depth: usize,
    digest: &mut TreeDigest,
) -> Result<(), CleanError> {
    if depth > max_depth {
        return Err(CleanError::UnsupportedTarget {
            path: root.display().to_string(),
            reason: format!("deletion tree exceeds {max_depth} directory levels"),
        });
    }
    let mut children = std::fs::read_dir(root)
        .map_err(|error| CleanError::io(error, format!("read deletion tree {}", root.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            CleanError::io(error, format!("enumerate deletion tree {}", root.display()))
        })?;
    children.sort_by_key(|entry| entry.file_name());
    for child in children {
        let path = child.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            CleanError::io(
                error,
                format!("stat deletion tree entry {}", path.display()),
            )
        })?;
        let identity = FileIdentity::from_metadata(&metadata);
        if identity.kind == FileKind::Other {
            return Err(CleanError::UnsupportedTarget {
                path: path.display().to_string(),
                reason: "deletion trees cannot contain special files".into(),
            });
        }
        let relative_path = relative_directory.join(child.file_name());
        digest.add(&relative_path, &identity)?;
        if metadata.is_dir() {
            capture_directory(&path, &relative_path, depth + 1, max_depth, digest)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{install_test_hook, DeletionTreeIdentity, ObjectStageTestPoint};
    use std::fs;
    #[cfg(unix)]
    use std::os::fd::AsRawFd;
    #[cfg(unix)]
    use std::os::unix::ffi::OsStrExt;
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::PathBuf;

    fn test_target(path: PathBuf, identity: super::FileIdentity) -> super::super::ApprovedMutation {
        let deletion_tree = if identity.is_directory() {
            Some(super::DeletionTreeIdentity::capture(&path).unwrap())
        } else {
            None
        };
        let parent = path.parent().unwrap().to_path_buf();
        super::super::ApprovedMutation {
            canonical_path: path.clone(),
            path,
            identity,
            parent_identity: super::FileIdentity::capture(&parent).unwrap(),
            content_digest: None,
            deletion_tree,
            logical_bytes: 1,
            exclusions: crate::cleaner::user_exclusions::ExclusionStamp::NotInstalled,
        }
    }

    #[test]
    fn file_swap_is_staged_but_never_committed() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        fs::write(&path, b"approved").unwrap();
        let identity = super::FileIdentity::capture(&path).unwrap();
        let target = test_target(path.clone(), identity);
        install_test_hook(ObjectStageTestPoint::BeforeOwnershipRename, {
            let path = path.clone();
            move || {
                fs::rename(&path, path.with_extension("approved")).unwrap();
                fs::write(&path, b"replacement").unwrap();
            }
        });
        let stage = super::OwnedMutationStage::acquire(&target).unwrap();
        assert!(stage.verify().is_err());
        assert!(!path.exists());
        assert_eq!(
            fs::read(path.with_extension("approved")).unwrap(),
            b"approved"
        );
        assert_eq!(fs::read(&stage.staged_path).unwrap(), b"replacement");
        let recovery = stage.staged_path.clone();
        let super::StageAbort::Retained {
            public_error,
            recovery_path,
        } = stage.restore_or_retain(super::CleanError::InvalidPlan {
            reason: "test".into(),
        })
        else {
            panic!()
        };
        assert_eq!(recovery_path, recovery);
        assert!(
            matches!(public_error, super::CleanError::InvalidPlan { reason } if reason == "test")
        );
    }

    #[cfg(unix)]
    #[test]
    fn parent_binding_ignores_children_but_rejects_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().join("parent");
        fs::create_dir(&parent).unwrap();
        let path = parent.join("target");
        fs::write(&path, b"approved").unwrap();
        let target = test_target(path.clone(), super::FileIdentity::capture(&path).unwrap());

        fs::write(parent.join("late-child"), b"child").unwrap();
        let stage = super::OwnedMutationStage::acquire(&target).unwrap();
        assert!(stage.verify().is_ok());
        stage.restore_or_retain(super::CleanError::InvalidPlan {
            reason: "test cleanup".into(),
        });

        fs::rename(&parent, temp.path().join("old-parent")).unwrap();
        fs::create_dir(&parent).unwrap();
        fs::write(parent.join("target"), b"approved").unwrap();
        assert!(matches!(
            super::OwnedMutationStage::acquire(&target),
            Err(super::CleanError::IdentityMismatch { .. })
        ));
    }

    #[test]
    fn directory_root_swap_preserves_every_child() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("approved"), b"a").unwrap();
        let identity = super::FileIdentity::capture(&root).unwrap();
        let target = test_target(root.clone(), identity);
        install_test_hook(ObjectStageTestPoint::BeforeOwnershipRename, {
            let root = root.clone();
            move || {
                fs::rename(&root, root.with_extension("approved")).unwrap();
                fs::create_dir(&root).unwrap();
                fs::write(root.join("replacement"), b"r").unwrap();
            }
        });
        let stage = super::OwnedMutationStage::acquire(&target).unwrap();
        assert!(stage.verify().is_err());
        assert!(!root.exists());
        assert!(stage.staged_path.join("replacement").exists());
        assert!(root.with_extension("approved").join("approved").exists());
    }

    #[test]
    fn rollback_collision_retains_both_objects() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        fs::write(&path, b"a").unwrap();
        let target = test_target(path.clone(), super::FileIdentity::capture(&path).unwrap());
        let stage = super::OwnedMutationStage::acquire(&target).unwrap();
        let staged = stage.staged_path.clone();
        fs::write(&path, b"new occupant").unwrap();
        let super::StageAbort::Retained {
            public_error,
            recovery_path,
        } = stage.restore_or_retain(super::CleanError::InvalidPlan {
            reason: "collision".into(),
        })
        else {
            panic!()
        };
        assert_eq!(recovery_path, staged);
        assert!(
            matches!(public_error, super::CleanError::InvalidPlan { reason } if reason == "collision")
        );
        assert_eq!(fs::read(&path).unwrap(), b"new occupant");
        assert!(staged.exists());
    }

    #[test]
    fn stage_creation_is_private_same_volume_and_no_follow() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        fs::write(&path, b"a").unwrap();
        let target = test_target(path.clone(), super::FileIdentity::capture(&path).unwrap());
        let stage = super::OwnedMutationStage::acquire(&target).unwrap();
        let metadata = fs::symlink_metadata(&stage.stage_directory).unwrap();
        assert!(metadata.file_type().is_dir());
        assert!(!metadata.file_type().is_symlink());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
            assert_eq!(metadata.uid(), unsafe { libc::geteuid() });
            let opened = super::FileIdentity::from_metadata(
                &super::super::metadata_for_fd(stage.stage_fd.as_raw_fd()).unwrap(),
            );
            let name = std::ffi::CString::new(stage.stage_name.as_os_str().as_bytes()).unwrap();
            let named = super::super::stat_at(stage.parent_fd.as_raw_fd(), &name).unwrap();
            assert_eq!(opened.device, named.device);
            assert_eq!(opened.inode, named.inode);
        }
        assert_eq!(
            fs::symlink_metadata(&stage.stage_directory).unwrap().dev(),
            fs::symlink_metadata(temp.path()).unwrap().dev()
        );
    }

    #[cfg(unix)]
    #[test]
    fn matches_open_directory_fd_preserves_caller_for_repeat_and_commit() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("payload"), b"payload").unwrap();
        let identity = super::FileIdentity::capture(&path).unwrap();
        let target = test_target(path.clone(), identity);
        let stage = super::OwnedMutationStage::acquire(&target).unwrap();
        let opened = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(&stage.staged_path)
            .unwrap();
        let current_tree = super::DeletionTreeIdentity::capture(&stage.staged_path).unwrap();
        let _ = current_tree
            .matches_open_directory_fd(opened.as_raw_fd())
            .unwrap();
        let _ = current_tree
            .matches_open_directory_fd(opened.as_raw_fd())
            .unwrap();
        let result =
            crate::cleaner::safe_deleter::SafeDeleter::new().commit_staged_permanent(&stage);
        assert!(matches!(
            result,
            crate::cleaner::safe_deleter::PermanentDeleteCommit::Complete(_)
        ));
    }

    #[test]
    fn finish_empty_rejects_named_stage_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        fs::write(&path, b"a").unwrap();
        let target = test_target(path.clone(), super::FileIdentity::capture(&path).unwrap());
        let stage = super::OwnedMutationStage::acquire(&target).unwrap();
        fs::remove_file(&stage.staged_path).unwrap();
        let original = stage.stage_directory.clone();
        let moved = original.with_extension("moved");
        fs::rename(&original, &moved).unwrap();
        fs::create_dir(&original).unwrap();
        assert!(stage.finish_empty().is_err());
        assert!(original.is_dir());
        assert!(moved.is_dir());
    }

    #[test]
    fn unsupported_atomic_rename_fails_before_source_mutation() {
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("target");
            fs::write(&path, b"a").unwrap();
            let target = test_target(path.clone(), super::FileIdentity::capture(&path).unwrap());
            assert!(super::OwnedMutationStage::acquire(&target).is_err());
            assert!(path.exists());
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("target");
            fs::write(&path, b"a").unwrap();
            let target = test_target(path.clone(), super::FileIdentity::capture(&path).unwrap());
            super::install_forced_failure(super::ForcedStageFailure::Unsupported);
            assert!(super::OwnedMutationStage::acquire(&target).is_err());
            assert_eq!(fs::read(&path).unwrap(), b"a");
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn forced_exdev_fails_before_source_mutation() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        fs::write(&path, b"a").unwrap();
        let target = test_target(path.clone(), super::FileIdentity::capture(&path).unwrap());
        let before = fs::read_dir(temp.path()).unwrap().count();
        super::install_forced_failure(super::ForcedStageFailure::Exdev);
        let result = super::OwnedMutationStage::acquire(&target);
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"a");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), before);
    }

    #[test]
    fn forced_erofs_fails_before_source_mutation() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        fs::write(&path, b"a").unwrap();
        let target = test_target(path.clone(), super::FileIdentity::capture(&path).unwrap());
        let before = fs::read_dir(temp.path()).unwrap().count();
        super::install_forced_failure(super::ForcedStageFailure::Erofs);

        let error = match super::OwnedMutationStage::acquire(&target) {
            Ok(_) => panic!("forced read-only staging unexpectedly succeeded"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            super::CleanError::Io { ref source, .. }
                if source.raw_os_error() == Some(libc::EROFS)
        ));
        assert_eq!(fs::read(&path).unwrap(), b"a");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), before);
    }

    #[test]
    fn metadata_failure_after_stage_open_leaves_no_stage() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        fs::write(&path, b"a").unwrap();
        let target = test_target(path.clone(), super::FileIdentity::capture(&path).unwrap());
        let before = fs::read_dir(temp.path()).unwrap().count();
        super::install_forced_failure(super::ForcedStageFailure::Metadata);
        assert!(super::OwnedMutationStage::acquire(&target).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"a");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), before);
        assert!(!fs::read_dir(temp.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".emerald-stage-")
        }));
    }

    #[test]
    fn rollback_success_restores_and_finish_empty_removes_stage() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        fs::write(&path, b"a").unwrap();
        let target = test_target(path.clone(), super::FileIdentity::capture(&path).unwrap());
        let stage = super::OwnedMutationStage::acquire(&target).unwrap();
        let staged = stage.staged_path.clone();
        let result = stage.restore_or_retain(super::CleanError::InvalidPlan {
            reason: "validation".into(),
        });
        assert!(matches!(result, super::StageAbort::Restored(_)));
        assert!(path.exists());
        assert!(!staged.exists());
        let stage = super::OwnedMutationStage::acquire(&test_target(
            path.clone(),
            super::FileIdentity::capture(&path).unwrap(),
        ))
        .unwrap();
        let stage_dir = stage.stage_directory.clone();
        fs::remove_file(&stage.staged_path).unwrap();
        stage.finish_empty().unwrap();
        assert!(!stage_dir.exists());
    }

    #[test]
    fn deletion_tree_identity_rejects_child_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        let child = root.join("child.txt");
        fs::write(&child, b"before").unwrap();
        let identity = DeletionTreeIdentity::capture(&root).unwrap();
        install_test_hook(ObjectStageTestPoint::BeforeEntryStat, {
            let child = child.clone();
            move || {
                fs::remove_file(&child).unwrap();
                fs::write(&child, b"replacement").unwrap();
            }
        });
        assert!(!identity.matches_at(&root).unwrap());
    }

    /// Recording a tree must not open a place macOS guards (a Music or Photos library):
    /// opening it makes macOS ask. Such a tree is refused, so it is never offered for cleanup.
    #[test]
    fn a_deletion_tree_holding_a_place_macos_guards_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let _home = crate::scanner::consent_guarded::TestHome::new(temp.path());
        let music = temp.path().join("Music");
        fs::create_dir_all(music.join("Music/Media")).unwrap();
        fs::write(music.join("Music/Media/a.m4a"), b"song").unwrap();
        fs::write(music.join("notes.txt"), b"mine").unwrap();
        assert!(matches!(
            DeletionTreeIdentity::capture(&music),
            Err(super::CleanError::UnsupportedTarget { .. })
        ));

        let documents = temp.path().join("Documents");
        fs::create_dir_all(documents.join("Music")).unwrap();
        assert!(DeletionTreeIdentity::capture(&documents).is_ok());
    }

    #[test]
    fn deletion_tree_identity_rejects_late_entry() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("existing.txt"), b"existing").unwrap();
        let identity = DeletionTreeIdentity::capture(&root).unwrap();
        let late = root.join("late.txt");
        install_test_hook(ObjectStageTestPoint::BeforeEntryEnumeration, move || {
            fs::write(late, b"late").unwrap();
        });
        assert!(!identity.matches_at(&root).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn deletion_tree_identity_rejects_symlink_entries() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        let referent = temp.path().join("referent.txt");
        fs::create_dir(&root).unwrap();
        fs::write(&referent, b"referent").unwrap();
        symlink(&referent, root.join("link")).unwrap();
        let identity = DeletionTreeIdentity::capture(&root).unwrap();
        assert_eq!(identity.descendant_count(), 1);
        assert!(identity.matches_at(&root).unwrap());
        assert!(root.join("link").exists());
        assert_eq!(fs::read(&referent).unwrap(), b"referent");
        // Re-pointing the link is a change.
        fs::remove_file(root.join("link")).unwrap();
        symlink(temp.path(), root.join("link")).unwrap();
        assert!(!identity.matches_at(&root).unwrap());
    }

    #[test]
    fn deletion_tree_identity_enforces_entry_depth_and_byte_bounds() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("small.txt"), b"small").unwrap();
        assert!(DeletionTreeIdentity::capture_with_limits(&root, 1, 0).is_ok());
        fs::write(root.join("second.txt"), b"x").unwrap();
        assert!(DeletionTreeIdentity::capture_with_limits(&root, 1, 0).is_err());
        let two = DeletionTreeIdentity::capture_with_limits(&root, 2, 0).unwrap();
        assert_eq!((two.descendant_count(), two.logical_bytes()), (2, Some(6)));
        assert!(two.within_permanent_removal_bounds());

        let nested = root.join("nested");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("deep"), b"d").unwrap();
        assert!(DeletionTreeIdentity::capture_with_limits(&root, 10, 0).is_err());
    }

    #[test]
    fn deletion_tree_digest_sees_nested_renames_and_edits_without_keeping_a_list() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/b/file"), b"one").unwrap();
        let identity = DeletionTreeIdentity::capture(&root).unwrap();
        assert!(identity.matches_at(&root).unwrap());
        fs::rename(root.join("a/b/file"), root.join("a/b/moved")).unwrap();
        assert!(!identity.matches_at(&root).unwrap());
        fs::rename(root.join("a/b/moved"), root.join("a/b/file")).unwrap();
        fs::write(root.join("a/b/file"), b"two").unwrap();
        assert!(!identity.matches_at(&root).unwrap());
        // Large logical sizes are only accounted, never a reason to refuse.
        let sparse = fs::File::create(root.join("a/huge")).unwrap();
        sparse.set_len(20 * 1024 * 1024 * 1024).unwrap();
        let huge = DeletionTreeIdentity::capture(&root).unwrap();
        assert!(!huge.within_permanent_removal_bounds());
    }

    #[test]
    fn deletion_tree_identity_does_not_hash_file_contents() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        let sparse = root.join("sparse.bin");
        let file = fs::File::create(&sparse).unwrap();
        file.set_len(1024 * 1024 * 1024).unwrap();
        let identity = DeletionTreeIdentity::capture(&root).unwrap();
        assert!(identity.matches_at(&root).unwrap());
    }
}
