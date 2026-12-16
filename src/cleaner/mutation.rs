//! Single authority for destructive filesystem operations.
//!
//! Callers first prepare an opaque [`MutationPlan`]. Preparation captures the
//! filesystem identity of every target and binds it to one operation and a set
//! of allowed roots. Execution consumes that plan, preflights the whole batch,
//! then revalidates each target immediately before dispatch.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

#[cfg(unix)]
use std::ffi::{CStr, CString, OsStr, OsString};
#[cfg(unix)]
use std::io::{Read, Seek, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(unix)]
use std::os::unix::ffi::{OsStrExt, OsStringExt};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

#[cfg(not(feature = "app-store"))]
use super::Shredder;
use super::{capacity::VolumeCapacitySnapshot, CleanError, DeletionMode, SafeDeleter};
use crate::models::CleanupResult;

pub(super) mod object_stage;

/// The only destructive action an approved plan may perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationOperation {
    /// Recoverable deletion using the macOS Trash.
    Trash,
    /// Irrecoverable namespace removal without overwriting file contents.
    PermanentDelete,
    /// Best-effort overwrite followed by permanent removal.
    SecureDelete,
}

impl MutationOperation {
    pub fn deletion_mode(self) -> DeletionMode {
        match self {
            Self::Trash => DeletionMode::Trash,
            Self::PermanentDelete => DeletionMode::PermanentDelete,
            Self::SecureDelete => DeletionMode::SecureDelete,
        }
    }
}

/// A scanner/preview candidate presented to the mutation authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationCandidate {
    path: PathBuf,
    logical_bytes: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct MutationCandidateSnapshot {
    candidate: MutationCandidate,
    identity: FileIdentity,
    content_digest: Option<[u8; 32]>,
    deletion_tree: Option<object_stage::DeletionTreeIdentity>,
}

impl MutationCandidateSnapshot {
    pub(crate) fn capture(
        candidate: MutationCandidate,
        identity: FileIdentity,
    ) -> Result<Self, CleanError> {
        let deletion_tree = if identity.is_directory() {
            Some(object_stage::DeletionTreeIdentity::capture(
                candidate.path(),
            )?)
        } else {
            None
        };
        Ok(Self {
            candidate,
            identity,
            content_digest: None,
            deletion_tree,
        })
    }

    pub(crate) fn capture_with_digest(
        candidate: MutationCandidate,
        identity: FileIdentity,
        content_digest: [u8; 32],
    ) -> Result<Self, CleanError> {
        if !identity.is_file() {
            return Err(CleanError::UnsupportedTarget {
                path: candidate.path.display().to_string(),
                reason: "content digests require a regular file".into(),
            });
        }
        let mut snapshot = Self::capture(candidate, identity)?;
        snapshot.content_digest = Some(content_digest);
        Ok(snapshot)
    }
}

impl MutationCandidate {
    pub fn new(path: PathBuf, logical_bytes: u64) -> Self {
        Self {
            path,
            logical_bytes,
        }
    }

    /// Construct a candidate whose logical size is the current metadata size.
    /// Product scanners should pass their recursive/display size with [`Self::new`].
    pub fn from_path(path: &Path) -> Result<Self, CleanError> {
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|error| CleanError::io(error, format!("stat candidate {}", path.display())))?;
        Ok(Self::new(path.to_path_buf(), metadata.len()))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn logical_bytes(&self) -> u64 {
        self.logical_bytes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum FileKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileIdentity {
    device: u64,
    inode: u64,
    kind: FileKind,
    size: u64,
    modified_seconds: i64,
    modified_nanoseconds: i64,
}

impl FileIdentity {
    pub(crate) fn logical_size(&self) -> u64 {
        self.size
    }

    pub(crate) fn is_file(&self) -> bool {
        self.kind == FileKind::File
    }

    #[cfg(unix)]
    pub(crate) fn object_key(&self) -> (u64, u64) {
        (self.device, self.inode)
    }

    pub(crate) fn matches_scope_root(&self, current: &Self) -> bool {
        self.same_scope_root(current)
    }

    pub(crate) fn same_volume(&self, current: &Self) -> bool {
        self.device == current.device
    }
    pub(crate) fn capture(path: &Path) -> Result<Self, std::io::Error> {
        Ok(Self::from_metadata(&std::fs::symlink_metadata(path)?))
    }

    pub(crate) fn from_metadata(metadata: &std::fs::Metadata) -> Self {
        let file_type = metadata.file_type();
        let kind = if file_type.is_symlink() {
            FileKind::Symlink
        } else if file_type.is_file() {
            FileKind::File
        } else if file_type.is_dir() {
            FileKind::Directory
        } else {
            FileKind::Other
        };

        #[cfg(unix)]
        {
            Self {
                device: metadata.dev(),
                inode: metadata.ino(),
                kind,
                size: metadata.len(),
                modified_seconds: metadata.mtime(),
                modified_nanoseconds: metadata.mtime_nsec(),
            }
        }

        #[cfg(not(unix))]
        {
            use std::time::UNIX_EPOCH;
            let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
            let (modified_seconds, modified_nanoseconds) = match modified.duration_since(UNIX_EPOCH)
            {
                Ok(duration) => (duration.as_secs() as i64, duration.subsec_nanos() as i64),
                Err(error) => {
                    let duration = error.duration();
                    (
                        -(duration.as_secs() as i64),
                        -(duration.subsec_nanos() as i64),
                    )
                }
            };
            Self {
                device: 0,
                inode: 0,
                kind,
                size: metadata.len(),
                modified_seconds,
                modified_nanoseconds,
            }
        }
    }

    pub(super) fn matches_snapshot_metadata(&self, metadata: &std::fs::Metadata) -> bool {
        self == &Self::from_metadata(metadata)
    }

    /// Compare stable object identity while deliberately ignoring fields that
    /// an approved overwrite changes (size/mtime).
    pub(super) fn matches_object_metadata(&self, metadata: &std::fs::Metadata) -> bool {
        let current = Self::from_metadata(metadata);
        self.device == current.device && self.inode == current.inode && self.kind == current.kind
    }

    pub(super) fn is_directory(&self) -> bool {
        self.kind == FileKind::Directory
    }

    fn same_scope_root(&self, current: &Self) -> bool {
        self.device == current.device
            && self.inode == current.inode
            && self.kind == current.kind
            && self.kind == FileKind::Directory
    }
}

fn hash_regular_file_no_follow(
    path: &Path,
    expected_identity: &FileIdentity,
) -> Result<[u8; 32], CleanError> {
    use std::io::Read as _;

    #[cfg(unix)]
    let mut file = {
        let path_c =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| CleanError::InvalidScope {
                path: path.display().to_string(),
                reason: "candidate path contains NUL".into(),
            })?;
        let raw = unsafe {
            libc::open(
                path_c.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw < 0 {
            return Err(CleanError::IdentityMismatch {
                path: path.display().to_string(),
                reason: std::io::Error::last_os_error().to_string(),
            });
        }
        unsafe { std::fs::File::from_raw_fd(raw) }
    };
    #[cfg(not(unix))]
    let mut file = std::fs::File::open(path).map_err(|error| CleanError::IdentityMismatch {
        path: path.display().to_string(),
        reason: error.to_string(),
    })?;

    let before = file
        .metadata()
        .map_err(|error| CleanError::io(error, "stat digest-bound candidate"))?;
    if FileIdentity::from_metadata(&before) != *expected_identity {
        return Err(CleanError::IdentityMismatch {
            path: path.display().to_string(),
            reason: "candidate identity changed before content verification".into(),
        });
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut bytes_read = 0_u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| CleanError::io(error, "hash digest-bound candidate"))?;
        if read == 0 {
            break;
        }
        bytes_read = bytes_read.saturating_add(read as u64);
        if bytes_read > expected_identity.logical_size() {
            return Err(CleanError::IdentityMismatch {
                path: path.display().to_string(),
                reason: "candidate grew during content verification".into(),
            });
        }
        hasher.update(&buffer[..read]);
    }
    let after = file
        .metadata()
        .map_err(|error| CleanError::io(error, "restat digest-bound candidate"))?;
    if bytes_read != expected_identity.logical_size()
        || FileIdentity::from_metadata(&after) != *expected_identity
    {
        return Err(CleanError::IdentityMismatch {
            path: path.display().to_string(),
            reason: "candidate changed during content verification".into(),
        });
    }
    Ok(hasher.finalize().into())
}

#[derive(Debug, Clone)]
struct ScopeRoot {
    canonical_path: PathBuf,
    identity: FileIdentity,
}

/// Filesystem roots inside which a plan may mutate.
///
/// Root device/inode identity is captured when the scope is created so replacing
/// or remounting the root invalidates every plan derived from it.
#[derive(Debug, Clone)]
pub struct MutationScope {
    roots: Vec<ScopeRoot>,
}

impl MutationScope {
    /// Scope for a plan known to have no targets. Any non-empty preparation
    /// against this scope fails containment.
    pub fn empty() -> Self {
        Self { roots: Vec::new() }
    }

    pub fn confined_to(root: impl AsRef<Path>) -> Result<Self, CleanError> {
        Self::confined_to_any([root.as_ref().to_path_buf()])
    }

    pub fn confined_to_any(roots: impl IntoIterator<Item = PathBuf>) -> Result<Self, CleanError> {
        let mut approved_roots = Vec::new();
        for root in roots {
            let lexical_metadata = std::fs::symlink_metadata(&root)
                .map_err(|error| CleanError::io(error, format!("stat scope {}", root.display())))?;
            if lexical_metadata.file_type().is_symlink() || !lexical_metadata.is_dir() {
                return Err(CleanError::InvalidScope {
                    path: root.display().to_string(),
                    reason: "scope root must be a real directory, not a symlink".into(),
                });
            }
            let canonical_path = std::fs::canonicalize(&root).map_err(|error| {
                CleanError::io(error, format!("canonicalize scope {}", root.display()))
            })?;
            let identity = FileIdentity::capture(&canonical_path).map_err(|error| {
                CleanError::io(error, format!("capture scope {}", canonical_path.display()))
            })?;
            approved_roots.push(ScopeRoot {
                canonical_path,
                identity,
            });
        }

        if approved_roots.is_empty() {
            return Err(CleanError::InvalidScope {
                path: String::new(),
                reason: "at least one allowed root is required".into(),
            });
        }

        Ok(Self {
            roots: approved_roots,
        })
    }

    fn contains(&self, canonical_target: &Path) -> bool {
        self.roots
            .iter()
            .any(|root| canonical_target.starts_with(&root.canonical_path))
    }

    fn revalidate(&self) -> Result<(), CleanError> {
        for root in &self.roots {
            let current = FileIdentity::capture(&root.canonical_path).map_err(|error| {
                CleanError::ScopeIdentityMismatch {
                    path: root.canonical_path.display().to_string(),
                    reason: error.to_string(),
                }
            })?;
            if !root.identity.same_scope_root(&current) {
                return Err(CleanError::ScopeIdentityMismatch {
                    path: root.canonical_path.display().to_string(),
                    reason: "device, inode, or directory type changed".into(),
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct ApprovedMutation {
    path: PathBuf,
    canonical_path: PathBuf,
    parent_identity: FileIdentity,
    identity: FileIdentity,
    content_digest: Option<[u8; 32]>,
    #[allow(dead_code)]
    deletion_tree: Option<object_stage::DeletionTreeIdentity>,
    logical_bytes: u64,
    /// The user's exclusion list when this target was approved.
    exclusions: super::user_exclusions::ExclusionStamp,
}

/// Immutable scanner/preview snapshot from which a selected operation plan may
/// be issued. Fields are opaque so callers cannot forge filesystem identities.
#[derive(Debug)]
pub struct MutationPreview {
    allowed_operations: Vec<MutationOperation>,
    scope: MutationScope,
    targets: Vec<ApprovedMutation>,
}

impl MutationPreview {
    pub fn len(&self) -> usize {
        self.targets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn logical_bytes(&self) -> u64 {
        self.targets.iter().map(|target| target.logical_bytes).sum()
    }
}

/// Opaque, operation-bound approval. It is intentionally not `Clone` and is
/// consumed by execution so one plan cannot be replayed through the safe API.
#[derive(Debug)]
pub struct MutationPlan {
    operation: MutationOperation,
    scope: MutationScope,
    targets: Vec<ApprovedMutation>,
}

/// Execution policy is intentionally private. External callers can obtain only
/// `NoReplace` plans; replacement is reserved for same-directory app state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveExecutionMode {
    NoReplace,
    InternalStateReplace,
}

#[derive(Debug)]
struct ApprovedDestination {
    path: PathBuf,
    parent: PathBuf,
    parent_identity: FileIdentity,
    identity: Option<FileIdentity>,
}

const MAX_TRANSFORM_TREE_ENTRIES: usize = 100_000;
const MAX_TRANSFORM_TREE_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_TRANSFORM_TREE_DEPTH: usize = 512;

/// Whether a folder of this many entries and bytes can be deleted at once (recursive permanent
/// removal keeps bounded work); larger ones can only go to the Trash.
pub(crate) fn fits_permanent_removal(descendants: u64, non_directory_bytes: u64) -> bool {
    descendants <= MAX_TRANSFORM_TREE_ENTRIES as u64
        && non_directory_bytes <= MAX_TRANSFORM_TREE_BYTES
}

#[derive(Debug, Clone, Copy)]
struct TransformCaptureLimits {
    max_entries: usize,
    max_bytes: u64,
}

impl Default for TransformCaptureLimits {
    fn default() -> Self {
        Self {
            max_entries: MAX_TRANSFORM_TREE_ENTRIES,
            max_bytes: MAX_TRANSFORM_TREE_BYTES,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransformCaptureEvent {
    BeforeOpen,
    AfterEntryStat,
    AfterFileStat,
    AfterRootIdentityBound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TransformTreeFileKind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TransformTreeEntry {
    relative_path: PathBuf,
    kind: TransformTreeFileKind,
    device: u64,
    inode: u64,
    size: u64,
    modified_seconds: i64,
    modified_nanoseconds: i64,
    symlink_target: Option<PathBuf>,
    content_digest: Option<[u8; 32]>,
}

/// Recursive identity for a bounded Transform source tree.
///
/// Native rename exchange is atomic but is not a conditional compare-and-swap.
/// Emerald therefore captures every object in the bundle, performs the native
/// exchange, immediately validates both exchanged trees, and exchanges back on
/// a mismatch. Platforms without a native atomic exchange remain unsupported.
#[derive(Debug, Clone)]
pub(crate) struct TransformTreeIdentity {
    canonical_root: PathBuf,
    entries: Vec<TransformTreeEntry>,
}

impl TransformTreeIdentity {
    pub(crate) fn logical_bytes(&self) -> Option<u64> {
        self.entries
            .iter()
            .filter(|entry| entry.kind == TransformTreeFileKind::File)
            .try_fold(0_u64, |total, entry| total.checked_add(entry.size))
    }

    pub(crate) fn capture(root: &Path) -> Result<Self, CleanError> {
        Self::capture_inner(root, TransformCaptureLimits::default(), &mut |_, _| {})
    }

    pub(crate) fn capture_without_links(root: &Path) -> Result<Self, CleanError> {
        let identity = Self::capture(root)?;
        if let Some(entry) = identity
            .entries
            .iter()
            .find(|entry| entry.kind == TransformTreeFileKind::Symlink)
        {
            return Err(CleanError::UnsupportedTarget {
                path: root.join(&entry.relative_path).display().to_string(),
                reason: "symlink entries are not supported".into(),
            });
        }
        Ok(identity)
    }

    #[allow(dead_code)]
    fn capture_with_hook<F>(
        root: &Path,
        limits: TransformCaptureLimits,
        mut hook: F,
    ) -> Result<Self, CleanError>
    where
        F: FnMut(TransformCaptureEvent, &Path),
    {
        Self::capture_inner(root, limits, &mut hook)
    }

    fn capture_inner<F>(
        root: &Path,
        limits: TransformCaptureLimits,
        hook: &mut F,
    ) -> Result<Self, CleanError>
    where
        F: FnMut(TransformCaptureEvent, &Path),
    {
        let mut entries = Vec::new();
        let mut total_bytes = 0_u64;
        #[cfg(unix)]
        let canonical_root = capture_transform_tree_from_open_root(
            root,
            &mut entries,
            &mut total_bytes,
            limits,
            hook,
        )?;
        #[cfg(not(unix))]
        let canonical_root = {
            return Err(CleanError::UnsupportedTarget {
                path: root.display().to_string(),
                reason: "descriptor-relative Transform capture is unavailable on this platform"
                    .into(),
            });
        };
        entries.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        Ok(Self {
            canonical_root,
            entries,
        })
    }

    pub(crate) fn matches_at(&self, root: &Path) -> Result<bool, CleanError> {
        let current = Self::capture(root)?;
        Ok(self.entries == current.entries)
    }

    pub(crate) fn matches_at_revalidating_root(&self, root: &Path) -> Result<bool, CleanError> {
        self.matches_at_revalidating_root_with(root, &mut |_| {}, &mut || {})
    }

    fn matches_at_revalidating_root_with<F, C>(
        &self,
        root: &Path,
        before_open: &mut F,
        before_root_confirmation: &mut C,
    ) -> Result<bool, CleanError>
    where
        F: FnMut(&Path),
        C: FnMut(),
    {
        let current = Self::capture_inner(
            root,
            TransformCaptureLimits::default(),
            &mut |event, relative| {
                if event == TransformCaptureEvent::BeforeOpen {
                    before_open(relative);
                }
            },
        );
        match current {
            Ok(current) => Ok(self.entries == current.entries),
            Err(error @ CleanError::Io { .. })
                if matches!(
                    &error,
                    CleanError::Io { source, .. }
                        if source.kind() == std::io::ErrorKind::NotFound
                ) =>
            {
                before_root_confirmation();
                match self.root_object_matches_at(root) {
                    Ok(true) => Err(error),
                    Ok(false) => Ok(false),
                    Err(root_error) => Err(root_error),
                }
            }
            Err(error) => Err(error),
        }
    }

    /// Revalidate only the scan-bound root object through its parent
    /// directory. This deliberately ignores directory size and timestamps so
    /// a raced child lookup can remain an ordinary I/O failure while a root
    /// rename, replacement, or symlink never does.
    pub(crate) fn root_object_matches_at(&self, root: &Path) -> Result<bool, CleanError> {
        let expected = self
            .entries
            .first()
            .ok_or_else(|| CleanError::InvalidPlan {
                reason: "captured Transform tree has no root identity".into(),
            })?;

        #[cfg(unix)]
        {
            let parent = root.parent().ok_or_else(|| CleanError::InvalidPlan {
                reason: format!("Transform root {} has no parent", root.display()),
            })?;
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
            let name = root.file_name().ok_or_else(|| CleanError::InvalidPlan {
                reason: format!("Transform root {} has no file name", root.display()),
            })?;
            let parent_name = path_cstring(parent).map_err(|error| {
                CleanError::io(
                    error,
                    format!("encode Transform root parent {}", parent.display()),
                )
            })?;
            let raw = unsafe {
                libc::open(
                    parent_name.as_ptr(),
                    libc::O_RDONLY
                        | libc::O_NONBLOCK
                        | libc::O_DIRECTORY
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                )
            };
            if raw < 0 {
                let error = std::io::Error::last_os_error();
                return match error.kind() {
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => Ok(false),
                    _ => Err(CleanError::io(
                        error,
                        format!("open Transform root parent {}", parent.display()),
                    )),
                };
            }
            let parent_fd = unsafe { OwnedFd::from_raw_fd(raw) };
            let name = CString::new(name.as_bytes()).map_err(|error| {
                CleanError::io(
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, error),
                    format!("encode Transform root name {}", root.display()),
                )
            })?;
            let current = match stat_at(parent_fd.as_raw_fd(), &name) {
                Ok(current) => current,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => {
                    return Err(CleanError::io(
                        error,
                        format!("stat Transform root name {}", root.display()),
                    ));
                }
            };
            Ok(expected.device == current.device
                && expected.inode == current.inode
                && expected.kind == current.kind())
        }

        #[cfg(not(unix))]
        {
            let current = match std::fs::symlink_metadata(root) {
                Ok(current) => current,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => {
                    return Err(CleanError::io(
                        error,
                        format!("stat Transform root name {}", root.display()),
                    ));
                }
            };
            let current = FileIdentity::from_metadata(&current);
            Ok(expected.device == current.device
                && expected.inode == current.inode
                && expected.kind
                    == match current.kind {
                        FileKind::File => TransformTreeFileKind::File,
                        FileKind::Directory => TransformTreeFileKind::Directory,
                        FileKind::Symlink => TransformTreeFileKind::Symlink,
                        FileKind::Other => TransformTreeFileKind::Other,
                    })
        }
    }

    fn content_matches(&self, other: &Self) -> bool {
        self.entries.len() == other.entries.len()
            && self
                .entries
                .iter()
                .zip(&other.entries)
                .all(|(left, right)| {
                    left.relative_path == right.relative_path
                        && left.kind == right.kind
                        && (left.kind == TransformTreeFileKind::Directory
                            || left.size == right.size)
                        && left.content_digest == right.content_digest
                })
    }
}

#[cfg(unix)]
enum RecursiveCopyError {
    Source(CleanError),
    DestinationOrValidation(CleanError),
}

#[cfg(unix)]
impl RecursiveCopyError {
    fn source_io(error: std::io::Error, context: impl Into<String>) -> Self {
        Self::Source(CleanError::io(error, context))
    }

    fn into_clean_error(self, approved: &TransformTreeIdentity, source_root: &Path) -> CleanError {
        match self {
            Self::Source(error)
                if matches!(
                    &error,
                    CleanError::Io { source, .. }
                        if source.raw_os_error() == Some(libc::ELOOP)
                ) =>
            {
                CleanError::SymlinkAttack {
                    path: source_root.display().to_string(),
                }
            }
            Self::Source(error)
                if matches!(
                    &error,
                    CleanError::Io { source, .. }
                        if source.kind() == std::io::ErrorKind::NotFound
                ) =>
            {
                match approved.root_object_matches_at(source_root) {
                    Ok(true) => error,
                    Ok(false) => CleanError::IdentityMismatch {
                        path: source_root.display().to_string(),
                        reason: "reviewed source root changed during recursive quarantine copy"
                            .into(),
                    },
                    Err(root_error) => root_error,
                }
            }
            Self::Source(error) | Self::DestinationOrValidation(error) => error,
        }
    }
}

#[cfg(unix)]
impl From<CleanError> for RecursiveCopyError {
    fn from(error: CleanError) -> Self {
        Self::DestinationOrValidation(error)
    }
}

#[cfg(unix)]
pub(crate) fn copy_tree_no_follow_at<C>(
    source: &Path,
    destination_dir_fd: libc::c_int,
    stage_name: &OsStr,
    destination_name: &OsStr,
    approved: &TransformTreeIdentity,
    is_cancelled: &mut C,
) -> Result<InstalledQuarantineCopy, CleanError>
where
    C: FnMut() -> bool,
{
    if is_cancelled() {
        return Err(CleanError::Cancelled { completed: 0 });
    }
    if !approved.matches_at_revalidating_root(source)? {
        return Err(CleanError::IdentityMismatch {
            path: source.display().to_string(),
            reason: "source tree changed before quarantine copy".into(),
        });
    }
    let source_name = path_cstring(source)
        .map_err(|error| CleanError::io(error, format!("encode {}", source.display())))?;
    run_recursive_copy_source_test_hook!(RecursiveCopySourceTestPoint::RootOpen, Path::new(""));
    let raw = unsafe {
        libc::open(
            source_name.as_ptr(),
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(RecursiveCopyError::source_io(
            std::io::Error::last_os_error(),
            format!("open quarantine source {}", source.display()),
        )
        .into_clean_error(approved, source));
    }
    let source_fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let metadata = metadata_for_fd(source_fd.as_raw_fd()).map_err(|error| {
        RecursiveCopyError::source_io(
            error,
            format!("stat quarantine source {}", source.display()),
        )
        .into_clean_error(approved, source)
    })?;
    let stage_name = CString::new(stage_name.as_bytes()).map_err(|_| {
        CleanError::io(
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "stage name contains NUL"),
            "encode quarantine stage name",
        )
    })?;
    let destination_name = CString::new(destination_name.as_bytes()).map_err(|_| {
        CleanError::io(
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "destination name contains NUL",
            ),
            "encode quarantine destination name",
        )
    })?;
    let stage_raw = if metadata.is_file() {
        unsafe {
            libc::openat(
                destination_dir_fd,
                stage_name.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        }
    } else if metadata.is_dir() {
        let status = unsafe { libc::mkdirat(destination_dir_fd, stage_name.as_ptr(), 0o700) };
        if status != 0 {
            return Err(CleanError::io(
                std::io::Error::last_os_error(),
                "create quarantine stage directory",
            ));
        }
        unsafe {
            libc::openat(
                destination_dir_fd,
                stage_name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        }
    } else {
        return Err(transform_tree_unsupported(
            source,
            "quarantine copy accepts regular files and directories only",
        ));
    };
    if stage_raw < 0 {
        return Err(CleanError::io(
            std::io::Error::last_os_error(),
            "open quarantine stage",
        ));
    }
    let stage_fd = unsafe { OwnedFd::from_raw_fd(stage_raw) };
    let mut stage = OwnedQuarantineStage::new(destination_dir_fd, stage_name, stage_fd)?;

    if metadata.is_file() {
        let duplicate = unsafe { libc::dup(stage.fd.as_raw_fd()) };
        if duplicate < 0 {
            return Err(CleanError::io(
                std::io::Error::last_os_error(),
                "duplicate quarantine stage file",
            ));
        }
        let mut destination_file = unsafe { std::fs::File::from_raw_fd(duplicate) };
        let mut source_file = std::fs::File::from(source_fd);
        copy_bounded_file(
            &mut source_file,
            &mut destination_file,
            metadata.len(),
            Path::new(""),
            is_cancelled,
        )
        .map_err(|error| error.into_clean_error(approved, source))?;
    } else {
        let mut entries = 1_usize;
        let mut bytes = 0_u64;
        copy_directory_fd(
            source_fd.as_raw_fd(),
            stage.fd.as_raw_fd(),
            Path::new(""),
            &mut entries,
            &mut bytes,
            0,
            is_cancelled,
        )
        .map_err(|error| error.into_clean_error(approved, source))?;
    }
    if !approved.matches_at_revalidating_root(source)? {
        return Err(CleanError::IdentityMismatch {
            path: source.display().to_string(),
            reason: "source tree changed during quarantine copy".into(),
        });
    }
    let copied = capture_transform_tree_from_fd(stage.fd.as_raw_fd())?;
    if !approved.content_matches(&copied) {
        return Err(CleanError::IdentityMismatch {
            path: destination_name.to_string_lossy().into_owned(),
            reason: "quarantine stage content differs from approved source".into(),
        });
    }
    stage.install(destination_name.as_c_str())
}

#[cfg(unix)]
fn capture_transform_tree_from_fd(fd: libc::c_int) -> Result<TransformTreeIdentity, CleanError> {
    let opened = metadata_for_fd(fd)
        .map_err(|error| CleanError::io(error, "stat copied quarantine stage"))?;
    let mut entries = Vec::new();
    let mut total_bytes = 0_u64;
    if opened.is_dir() {
        capture_transform_tree_fd(
            fd,
            Path::new(""),
            &opened,
            &mut entries,
            &mut total_bytes,
            TransformCaptureLimits::default(),
            &mut |_, _| {},
            0,
        )?;
    } else if opened.is_file() {
        let duplicate = unsafe { libc::dup(fd) };
        if duplicate < 0 {
            return Err(CleanError::io(
                std::io::Error::last_os_error(),
                "duplicate copied quarantine file",
            ));
        }
        let mut file = unsafe { std::fs::File::from_raw_fd(duplicate) };
        file.rewind()
            .map_err(|error| CleanError::io(error, "rewind copied quarantine file"))?;
        let digest = hash_bounded_open_file(
            &mut file,
            opened.len(),
            &mut total_bytes,
            MAX_TRANSFORM_TREE_BYTES,
            Path::new(""),
        )?;
        entries.push(transform_tree_entry(
            PathBuf::new(),
            TransformTreeFileKind::File,
            &opened,
            None,
            Some(digest),
        ));
    } else {
        return Err(transform_tree_unsupported(
            Path::new(""),
            "copied quarantine stage is not a regular file or directory",
        ));
    }
    entries.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    Ok(TransformTreeIdentity {
        canonical_root: PathBuf::new(),
        entries,
    })
}

#[cfg(unix)]
struct OwnedQuarantineStage {
    parent_fd: libc::c_int,
    name: CString,
    fd: OwnedFd,
    identity: FileIdentity,
    installed: bool,
}

#[cfg(unix)]
impl OwnedQuarantineStage {
    fn new(parent_fd: libc::c_int, name: CString, fd: OwnedFd) -> Result<Self, CleanError> {
        let metadata = metadata_for_fd(fd.as_raw_fd())
            .map_err(|error| CleanError::io(error, "stat owned quarantine stage"))?;
        Ok(Self {
            parent_fd,
            name,
            fd,
            identity: FileIdentity::from_metadata(&metadata),
            installed: false,
        })
    }

    fn install(&mut self, destination_name: &CStr) -> Result<InstalledQuarantineCopy, CleanError> {
        let named = open_at(
            self.parent_fd,
            &self.name,
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
        .map_err(|error| CleanError::io(error, "reopen owned quarantine stage"))?;
        let metadata = metadata_for_fd(named.as_raw_fd())
            .map_err(|error| CleanError::io(error, "revalidate owned quarantine stage"))?;
        if !self.identity.matches_object_metadata(&metadata) {
            return Err(CleanError::IdentityMismatch {
                path: self.name.to_string_lossy().into_owned(),
                reason: "quarantine stage name no longer identifies the owned object".into(),
            });
        }
        rename_at_no_replace(
            self.parent_fd,
            self.name.as_c_str(),
            self.parent_fd,
            destination_name,
        )
        .map_err(|source| CleanError::MoveFailed {
            from: self.name.to_string_lossy().into_owned(),
            to: destination_name.to_string_lossy().into_owned(),
            source,
        })?;
        self.installed = true;
        let parent = duplicate_fd(self.parent_fd, "duplicate quarantine destination directory")?;
        let fd = duplicate_fd(self.fd.as_raw_fd(), "duplicate installed quarantine object")?;
        Ok(InstalledQuarantineCopy {
            parent,
            name: destination_name.to_owned(),
            fd,
            identity: self.identity.clone(),
            committed: false,
        })
    }
}

#[cfg(unix)]
impl Drop for OwnedQuarantineStage {
    fn drop(&mut self) {
        if self.installed {
            return;
        }
        cleanup_owned_quarantine_entry(
            self.parent_fd,
            &self.name,
            self.fd.as_raw_fd(),
            &self.identity,
        );
    }
}

#[cfg(unix)]
pub(crate) struct InstalledQuarantineCopy {
    parent: OwnedFd,
    name: CString,
    fd: OwnedFd,
    identity: FileIdentity,
    committed: bool,
}

#[cfg(unix)]
impl InstalledQuarantineCopy {
    pub(crate) fn commit(mut self) {
        self.committed = true;
    }
}

#[cfg(unix)]
impl Drop for InstalledQuarantineCopy {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        cleanup_owned_quarantine_entry(
            self.parent.as_raw_fd(),
            &self.name,
            self.fd.as_raw_fd(),
            &self.identity,
        );
    }
}

#[cfg(unix)]
fn duplicate_fd(fd: libc::c_int, context: &str) -> Result<OwnedFd, CleanError> {
    let duplicate = unsafe { libc::dup(fd) };
    if duplicate < 0 {
        Err(CleanError::io(std::io::Error::last_os_error(), context))
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(duplicate) })
    }
}

#[cfg(unix)]
fn cleanup_owned_quarantine_entry(
    parent_fd: libc::c_int,
    name: &CStr,
    fd: libc::c_int,
    identity: &FileIdentity,
) {
    let Ok(named) = open_at(
        parent_fd,
        name,
        libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
    ) else {
        return;
    };
    let Ok(metadata) = metadata_for_fd(named.as_raw_fd()) else {
        return;
    };
    if !identity.matches_object_metadata(&metadata) {
        return;
    }
    if identity.is_directory() {
        let _ = remove_owned_directory_contents(fd, 0);
    }
    let Ok(named_after) = open_at(
        parent_fd,
        name,
        libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
    ) else {
        return;
    };
    let Ok(metadata_after) = metadata_for_fd(named_after.as_raw_fd()) else {
        return;
    };
    if identity.matches_object_metadata(&metadata_after) {
        let flags = if identity.is_directory() {
            libc::AT_REMOVEDIR
        } else {
            0
        };
        unsafe {
            libc::unlinkat(parent_fd, name.as_ptr(), flags);
        }
    }
}

#[cfg(unix)]
fn remove_owned_directory_contents(fd: libc::c_int, depth: usize) -> std::io::Result<()> {
    if depth > MAX_TRANSFORM_TREE_DEPTH {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "owned quarantine stage is too deep to clean",
        ));
    }
    for name in directory_names(fd, MAX_TRANSFORM_TREE_ENTRIES, Path::new(""))
        .map_err(|error| std::io::Error::other(error.to_string()))?
    {
        let before = stat_at(fd, &name)?;
        if before.kind() == TransformTreeFileKind::Directory {
            let child = open_at(
                fd,
                &name,
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )?;
            if !before.matches_metadata(&metadata_for_fd(child.as_raw_fd())?) {
                continue;
            }
            remove_owned_directory_contents(child.as_raw_fd(), depth + 1)?;
            if !stat_at(fd, &name)?.matches_metadata(&metadata_for_fd(child.as_raw_fd())?) {
                continue;
            }
            unsafe {
                libc::unlinkat(fd, name.as_ptr(), libc::AT_REMOVEDIR);
            }
        } else if stat_at(fd, &name)? == before {
            unsafe {
                libc::unlinkat(fd, name.as_ptr(), 0);
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn rename_at_no_replace(
    source_dir_fd: libc::c_int,
    source: &CStr,
    destination_dir_fd: libc::c_int,
    destination: &CStr,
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
fn rename_at_no_replace(
    source_dir_fd: libc::c_int,
    source: &CStr,
    destination_dir_fd: libc::c_int,
    destination: &CStr,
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

#[cfg(unix)]
fn copy_directory_fd<C>(
    source_fd: libc::c_int,
    destination_fd: libc::c_int,
    relative: &Path,
    entries: &mut usize,
    bytes: &mut u64,
    depth: usize,
    is_cancelled: &mut C,
) -> Result<(), RecursiveCopyError>
where
    C: FnMut() -> bool,
{
    if depth > MAX_TRANSFORM_TREE_DEPTH {
        return Err(transform_tree_unsupported(relative, "quarantine tree is too deep").into());
    }
    let names = directory_names(
        source_fd,
        MAX_TRANSFORM_TREE_ENTRIES.saturating_sub(*entries),
        relative,
    )
    .map_err(RecursiveCopyError::Source)?;
    for name in names {
        if is_cancelled() {
            return Err(CleanError::Cancelled { completed: 0 }.into());
        }
        *entries += 1;
        if *entries > MAX_TRANSFORM_TREE_ENTRIES {
            return Err(
                transform_tree_unsupported(relative, "quarantine tree is too large").into(),
            );
        }
        let child_relative = relative.join(OsStr::from_bytes(name.to_bytes()));
        #[cfg(test)]
        run_recursive_copy_source_test_hook(
            RecursiveCopySourceTestPoint::ChildStat,
            &child_relative,
        );
        let before = stat_at(source_fd, &name).map_err(|error| {
            RecursiveCopyError::source_io(
                error,
                format!("stat quarantine source {}", child_relative.display()),
            )
        })?;
        match before.kind() {
            TransformTreeFileKind::Directory => {
                #[cfg(test)]
                run_recursive_copy_source_test_hook(
                    RecursiveCopySourceTestPoint::ChildOpen,
                    &child_relative,
                );
                let child_source = open_at(
                    source_fd,
                    &name,
                    libc::O_RDONLY
                        | libc::O_NONBLOCK
                        | libc::O_DIRECTORY
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                )
                .map_err(|error| {
                    RecursiveCopyError::source_io(
                        error,
                        format!("open quarantine directory {}", child_relative.display()),
                    )
                })?;
                let status = unsafe { libc::mkdirat(destination_fd, name.as_ptr(), 0o700) };
                if status != 0 {
                    return Err(CleanError::io(
                        std::io::Error::last_os_error(),
                        format!("create quarantine directory {}", child_relative.display()),
                    )
                    .into());
                }
                let child_destination = open_at(
                    destination_fd,
                    &name,
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
                .map_err(|error| {
                    CleanError::io(
                        error,
                        format!("open quarantine destination {}", child_relative.display()),
                    )
                })?;
                copy_directory_fd(
                    child_source.as_raw_fd(),
                    child_destination.as_raw_fd(),
                    &child_relative,
                    entries,
                    bytes,
                    depth + 1,
                    is_cancelled,
                )?;
                let after = stat_at(source_fd, &name).map_err(|error| {
                    RecursiveCopyError::source_io(
                        error,
                        format!("restat {}", child_relative.display()),
                    )
                })?;
                if before != after {
                    return Err(CleanError::IdentityMismatch {
                        path: child_relative.display().to_string(),
                        reason: "directory changed during quarantine copy".into(),
                    }
                    .into());
                }
            }
            TransformTreeFileKind::File => {
                if before.links != 1 {
                    return Err(transform_tree_unsupported(
                        &child_relative,
                        "hard-linked files are not supported for quarantine",
                    )
                    .into());
                }
                #[cfg(test)]
                run_recursive_copy_source_test_hook(
                    RecursiveCopySourceTestPoint::ChildOpen,
                    &child_relative,
                );
                let child_source = open_at(
                    source_fd,
                    &name,
                    libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
                .map_err(|error| {
                    RecursiveCopyError::source_io(
                        error,
                        format!("open {}", child_relative.display()),
                    )
                })?;
                let destination_raw = unsafe {
                    libc::openat(
                        destination_fd,
                        name.as_ptr(),
                        libc::O_WRONLY
                            | libc::O_CREAT
                            | libc::O_EXCL
                            | libc::O_NOFOLLOW
                            | libc::O_CLOEXEC,
                        0o600,
                    )
                };
                if destination_raw < 0 {
                    return Err(CleanError::io(
                        std::io::Error::last_os_error(),
                        format!("create quarantine file {}", child_relative.display()),
                    )
                    .into());
                }
                let child_destination = unsafe { OwnedFd::from_raw_fd(destination_raw) };
                let mut source_file = std::fs::File::from(child_source);
                let mut destination_file = std::fs::File::from(child_destination);
                let approved_total = bytes.checked_add(before.size).ok_or_else(|| {
                    transform_tree_unsupported(&child_relative, "quarantine byte count overflowed")
                })?;
                if approved_total > MAX_TRANSFORM_TREE_BYTES {
                    return Err(transform_tree_unsupported(
                        &child_relative,
                        "quarantine tree exceeds byte limit",
                    )
                    .into());
                }
                copy_bounded_file(
                    &mut source_file,
                    &mut destination_file,
                    before.size,
                    &child_relative,
                    is_cancelled,
                )?;
                *bytes = approved_total;
                let after = stat_at(source_fd, &name).map_err(|error| {
                    RecursiveCopyError::source_io(
                        error,
                        format!("restat {}", child_relative.display()),
                    )
                })?;
                if before != after {
                    return Err(CleanError::IdentityMismatch {
                        path: child_relative.display().to_string(),
                        reason: "file changed during quarantine copy".into(),
                    }
                    .into());
                }
            }
            TransformTreeFileKind::Symlink => {
                return Err(transform_tree_unsupported(
                    &child_relative,
                    "symlink entries are not supported for quarantine",
                )
                .into());
            }
            TransformTreeFileKind::Other => {
                return Err(transform_tree_unsupported(
                    &child_relative,
                    "special files are not supported for quarantine",
                )
                .into());
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn copy_bounded_file<C>(
    source: &mut std::fs::File,
    destination: &mut std::fs::File,
    expected_len: u64,
    relative: &Path,
    is_cancelled: &mut C,
) -> Result<(), RecursiveCopyError>
where
    C: FnMut() -> bool,
{
    if expected_len > MAX_TRANSFORM_TREE_BYTES {
        return Err(
            transform_tree_unsupported(relative, "quarantine file exceeds byte limit").into(),
        );
    }
    const COPY_CHUNK_BYTES: usize = 64 * 1024;
    let mut reader = source.take(expected_len.saturating_add(1));
    let mut buffer = [0_u8; COPY_CHUNK_BYTES];
    let mut copied = 0_u64;
    loop {
        if is_cancelled() {
            return Err(CleanError::Cancelled { completed: 0 }.into());
        }
        let read = reader.read(&mut buffer).map_err(|error| {
            RecursiveCopyError::source_io(error, format!("read {}", relative.display()))
        })?;
        if read == 0 {
            break;
        }
        quarantine_copy_io!(
            RecursiveCopyDestinationTestPoint::Write,
            relative,
            &*destination,
            destination.write_all(&buffer[..read])
        )
        .map_err(|error| CleanError::io(error, format!("copy {}", relative.display())))?;
        copied = copied.saturating_add(read as u64);
    }
    if copied != expected_len {
        return Err(CleanError::IdentityMismatch {
            path: relative.display().to_string(),
            reason: "file length changed during quarantine copy".into(),
        }
        .into());
    }
    quarantine_copy_io!(
        RecursiveCopyDestinationTestPoint::Flush,
        relative,
        &*destination,
        destination.flush()
    )
    .and_then(|_| {
        quarantine_copy_io!(
            RecursiveCopyDestinationTestPoint::Sync,
            relative,
            &*destination,
            destination.sync_all()
        )
    })
    .map_err(|error| {
        RecursiveCopyError::DestinationOrValidation(CleanError::io(
            error,
            format!("sync {}", relative.display()),
        ))
    })
}

#[cfg(unix)]
fn capture_transform_tree_from_open_root<F>(
    root: &Path,
    entries: &mut Vec<TransformTreeEntry>,
    total_bytes: &mut u64,
    limits: TransformCaptureLimits,
    hook: &mut F,
) -> Result<PathBuf, CleanError>
where
    F: FnMut(TransformCaptureEvent, &Path),
{
    let root_name = path_cstring(root).map_err(|error| {
        CleanError::io(error, format!("encode transform root {}", root.display()))
    })?;
    let raw = unsafe {
        libc::open(
            root_name.as_ptr(),
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(CleanError::io(
            std::io::Error::last_os_error(),
            format!("open transform root {}", root.display()),
        ));
    }
    let root_fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let opened = metadata_for_fd(root_fd.as_raw_fd()).map_err(|error| {
        CleanError::io(error, format!("fstat transform root {}", root.display()))
    })?;
    let named = std::fs::symlink_metadata(root).map_err(|error| {
        CleanError::io(
            error,
            format!("stat opened transform root {}", root.display()),
        )
    })?;
    if named.file_type().is_symlink() || !metadata_stable(&opened, &named) {
        return Err(CleanError::IdentityMismatch {
            path: root.display().to_string(),
            reason: "transform root changed while it was opened".into(),
        });
    }
    hook(TransformCaptureEvent::AfterRootIdentityBound, Path::new(""));
    let canonical_root = path_for_open_fd(root_fd.as_raw_fd()).map_err(|error| {
        CleanError::io(
            error,
            format!("resolve opened transform root {}", root.display()),
        )
    })?;
    let descriptor_path_metadata = std::fs::symlink_metadata(&canonical_root).map_err(|error| {
        CleanError::io(
            error,
            format!(
                "stat descriptor-derived transform root {}",
                canonical_root.display()
            ),
        )
    })?;
    if descriptor_path_metadata.file_type().is_symlink()
        || !metadata_stable(&opened, &descriptor_path_metadata)
    {
        return Err(CleanError::IdentityMismatch {
            path: canonical_root.display().to_string(),
            reason: "descriptor-derived root path did not identify the opened object".into(),
        });
    }
    if opened.is_dir() {
        capture_transform_tree_fd(
            root_fd.as_raw_fd(),
            Path::new(""),
            &opened,
            entries,
            total_bytes,
            limits,
            hook,
            0,
        )?;
    } else if opened.is_file() {
        if opened.nlink() != 1 {
            return Err(transform_tree_unsupported(
                &canonical_root,
                "hard-linked regular files are not supported for Transform",
            ));
        }
        hook(TransformCaptureEvent::AfterFileStat, Path::new(""));
        let duplicate = unsafe { libc::dup(root_fd.as_raw_fd()) };
        if duplicate < 0 {
            return Err(CleanError::io(
                std::io::Error::last_os_error(),
                format!("duplicate transform root {}", canonical_root.display()),
            ));
        }
        let mut file = unsafe { std::fs::File::from_raw_fd(duplicate) };
        let digest = hash_bounded_open_file(
            &mut file,
            opened.len(),
            total_bytes,
            limits.max_bytes,
            Path::new(""),
        )?;
        let after = file.metadata().map_err(|error| {
            CleanError::io(
                error,
                format!("revalidate transform root {}", canonical_root.display()),
            )
        })?;
        if !metadata_stable(&opened, &after) {
            return Err(CleanError::IdentityMismatch {
                path: canonical_root.display().to_string(),
                reason: "root file changed while its opened descriptor was hashed".into(),
            });
        }
        reserve_transform_entry(entries, limits, &canonical_root)?;
        entries.push(transform_tree_entry(
            PathBuf::new(),
            TransformTreeFileKind::File,
            &opened,
            None,
            Some(digest),
        ));
    } else {
        return Err(transform_tree_unsupported(
            &canonical_root,
            "device, FIFO, socket, and other special roots are not supported for Transform",
        ));
    }
    let after = metadata_for_fd(root_fd.as_raw_fd()).map_err(|error| {
        CleanError::io(
            error,
            format!("revalidate transform root {}", canonical_root.display()),
        )
    })?;
    let final_root_path = path_for_open_fd(root_fd.as_raw_fd()).map_err(|error| {
        CleanError::io(
            error,
            format!("re-resolve opened transform root {}", root.display()),
        )
    })?;
    let named_after = std::fs::symlink_metadata(&final_root_path).map_err(|error| {
        CleanError::io(
            error,
            format!(
                "revalidate named transform root {}",
                final_root_path.display()
            ),
        )
    })?;
    if final_root_path != canonical_root
        || !metadata_stable(&opened, &after)
        || !metadata_stable(&opened, &named_after)
    {
        return Err(CleanError::IdentityMismatch {
            path: canonical_root.display().to_string(),
            reason: "transform root changed during recursive capture".into(),
        });
    }
    Ok(canonical_root)
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn capture_transform_tree_fd<F>(
    fd: libc::c_int,
    relative_path: &Path,
    opened: &std::fs::Metadata,
    entries: &mut Vec<TransformTreeEntry>,
    total_bytes: &mut u64,
    limits: TransformCaptureLimits,
    hook: &mut F,
    depth: usize,
) -> Result<(), CleanError>
where
    F: FnMut(TransformCaptureEvent, &Path),
{
    if depth > MAX_TRANSFORM_TREE_DEPTH {
        return Err(transform_tree_unsupported(
            relative_path,
            format!("transform tree exceeds {MAX_TRANSFORM_TREE_DEPTH} directory levels"),
        ));
    }
    reserve_transform_entry(entries, limits, relative_path)?;
    let kind = opened_file_kind(opened)?;
    if kind != TransformTreeFileKind::Directory && !relative_path.as_os_str().is_empty() {
        return Err(transform_tree_unsupported(
            relative_path,
            "recursive descriptor traversal expected a directory",
        ));
    }
    entries.push(transform_tree_entry(
        relative_path.to_path_buf(),
        kind,
        opened,
        None,
        None,
    ));

    let remaining = limits.max_entries.saturating_sub(entries.len());
    let children = directory_names(fd, remaining, relative_path)?;
    for name in children {
        let os_name = OsStr::from_bytes(name.as_bytes());
        let child_relative = relative_path.join(os_name);
        hook(TransformCaptureEvent::BeforeOpen, &child_relative);
        capture_transform_child_fd(
            fd,
            &name,
            &child_relative,
            entries,
            total_bytes,
            limits,
            hook,
            depth + 1,
        )?;
    }
    let after = metadata_for_fd(fd).map_err(|error| {
        CleanError::io(
            error,
            format!("revalidate transform directory {}", relative_path.display()),
        )
    })?;
    if !metadata_stable(opened, &after) {
        return Err(CleanError::IdentityMismatch {
            path: relative_path.display().to_string(),
            reason: "directory changed while enumerating its opened handle".into(),
        });
    }
    Ok(())
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn capture_transform_child_fd<F>(
    parent_fd: libc::c_int,
    name: &CStr,
    relative_path: &Path,
    entries: &mut Vec<TransformTreeEntry>,
    total_bytes: &mut u64,
    limits: TransformCaptureLimits,
    hook: &mut F,
    depth: usize,
) -> Result<(), CleanError>
where
    F: FnMut(TransformCaptureEvent, &Path),
{
    let before = stat_at(parent_fd, name).map_err(|error| {
        CleanError::io(
            error,
            format!("stat transform entry {}", relative_path.display()),
        )
    })?;
    let kind = before.kind();
    hook(TransformCaptureEvent::AfterEntryStat, relative_path);
    match kind {
        TransformTreeFileKind::Directory => {
            let child = open_at(
                parent_fd,
                name,
                libc::O_RDONLY
                    | libc::O_NONBLOCK
                    | libc::O_DIRECTORY
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC,
            )
            .map_err(|error| {
                CleanError::io(
                    error,
                    format!("open transform directory {}", relative_path.display()),
                )
            })?;
            let opened = metadata_for_fd(child.as_raw_fd()).map_err(|error| {
                CleanError::io(
                    error,
                    format!("fstat transform directory {}", relative_path.display()),
                )
            })?;
            if !before.matches_metadata(&opened) || !opened.is_dir() {
                return Err(CleanError::IdentityMismatch {
                    path: relative_path.display().to_string(),
                    reason: "directory changed while opening without symlink following".into(),
                });
            }
            capture_transform_tree_fd(
                child.as_raw_fd(),
                relative_path,
                &opened,
                entries,
                total_bytes,
                limits,
                hook,
                depth,
            )?;
            let named_after = stat_at(parent_fd, name).map_err(|error| {
                CleanError::io(
                    error,
                    format!("revalidate transform directory {}", relative_path.display()),
                )
            })?;
            if !named_after.matches_metadata(&opened) {
                return Err(CleanError::IdentityMismatch {
                    path: relative_path.display().to_string(),
                    reason: "directory name changed during descriptor traversal".into(),
                });
            }
        }
        TransformTreeFileKind::File => {
            let child = open_at(
                parent_fd,
                name,
                libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
            .map_err(|error| {
                CleanError::io(
                    error,
                    format!("open transform file {}", relative_path.display()),
                )
            })?;
            let mut file = std::fs::File::from(child);
            let opened = file.metadata().map_err(|error| {
                CleanError::io(
                    error,
                    format!("fstat transform file {}", relative_path.display()),
                )
            })?;
            if !before.matches_metadata(&opened) || !opened.is_file() {
                return Err(CleanError::IdentityMismatch {
                    path: relative_path.display().to_string(),
                    reason: "file changed while opening without symlink following".into(),
                });
            }
            if opened.nlink() != 1 {
                return Err(transform_tree_unsupported(
                    relative_path,
                    "hard-linked regular files are not supported for Transform",
                ));
            }
            hook(TransformCaptureEvent::AfterFileStat, relative_path);
            let digest = hash_bounded_open_file(
                &mut file,
                opened.len(),
                total_bytes,
                limits.max_bytes,
                relative_path,
            )?;
            let after = file.metadata().map_err(|error| {
                CleanError::io(
                    error,
                    format!("revalidate transform file {}", relative_path.display()),
                )
            })?;
            let named_after = stat_at(parent_fd, name).map_err(|error| {
                CleanError::io(
                    error,
                    format!(
                        "revalidate named transform file {}",
                        relative_path.display()
                    ),
                )
            })?;
            if !metadata_stable(&opened, &after) || !named_after.matches_metadata(&opened) {
                return Err(CleanError::IdentityMismatch {
                    path: relative_path.display().to_string(),
                    reason: "file changed while its opened descriptor was hashed".into(),
                });
            }
            reserve_transform_entry(entries, limits, relative_path)?;
            entries.push(transform_tree_entry(
                relative_path.to_path_buf(),
                TransformTreeFileKind::File,
                &opened,
                None,
                Some(digest),
            ));
        }
        TransformTreeFileKind::Symlink => {
            let target = read_link_at(parent_fd, name, relative_path)?;
            let after = stat_at(parent_fd, name).map_err(|error| {
                CleanError::io(
                    error,
                    format!("revalidate transform symlink {}", relative_path.display()),
                )
            })?;
            if before != after {
                return Err(CleanError::IdentityMismatch {
                    path: relative_path.display().to_string(),
                    reason: "symlink changed while its target was captured".into(),
                });
            }
            reserve_transform_entry(entries, limits, relative_path)?;
            entries.push(transform_tree_entry_from_stat(
                relative_path.to_path_buf(),
                TransformTreeFileKind::Symlink,
                &before,
                Some(target),
                None,
            ));
        }
        TransformTreeFileKind::Other => {
            return Err(transform_tree_unsupported(
                relative_path,
                "device, FIFO, socket, and other special files are not supported for Transform",
            ));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn hash_bounded_open_file(
    file: &mut std::fs::File,
    expected_len: u64,
    total_bytes: &mut u64,
    max_bytes: u64,
    relative_path: &Path,
) -> Result<[u8; 32], CleanError> {
    let approved_total = total_bytes.checked_add(expected_len).ok_or_else(|| {
        transform_tree_unsupported(relative_path, "transform tree byte count overflowed")
    })?;
    if approved_total > max_bytes {
        return Err(transform_tree_unsupported(
            relative_path,
            format!("transform tree exceeds {max_bytes} bytes"),
        ));
    }
    let mut reader = file.take(expected_len.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut read_total = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer).map_err(|error| {
            CleanError::io(
                error,
                format!("digest transform entry {}", relative_path.display()),
            )
        })?;
        if read == 0 {
            break;
        }
        read_total += read as u64;
        if read_total > expected_len {
            return Err(CleanError::IdentityMismatch {
                path: relative_path.display().to_string(),
                reason: "file grew while its opened descriptor was hashed".into(),
            });
        }
        hasher.update(&buffer[..read]);
    }
    if read_total != expected_len {
        return Err(CleanError::IdentityMismatch {
            path: relative_path.display().to_string(),
            reason: "file length changed while its opened descriptor was hashed".into(),
        });
    }
    *total_bytes = approved_total;
    Ok(hasher.finalize().into())
}

#[cfg(unix)]
fn reserve_transform_entry(
    entries: &[TransformTreeEntry],
    limits: TransformCaptureLimits,
    relative_path: &Path,
) -> Result<(), CleanError> {
    if entries.len() >= limits.max_entries {
        return Err(transform_tree_unsupported(
            relative_path,
            format!("transform tree exceeds {} entries", limits.max_entries),
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn transform_tree_unsupported(path: &Path, reason: impl Into<String>) -> CleanError {
    CleanError::UnsupportedTarget {
        path: path.display().to_string(),
        reason: reason.into(),
    }
}

#[cfg(unix)]
fn opened_file_kind(metadata: &std::fs::Metadata) -> Result<TransformTreeFileKind, CleanError> {
    let file_type = metadata.file_type();
    Ok(if file_type.is_file() {
        TransformTreeFileKind::File
    } else if file_type.is_dir() {
        TransformTreeFileKind::Directory
    } else if file_type.is_symlink() {
        TransformTreeFileKind::Symlink
    } else {
        TransformTreeFileKind::Other
    })
}

#[cfg(unix)]
fn metadata_stable(before: &std::fs::Metadata, after: &std::fs::Metadata) -> bool {
    before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.mode() == after.mode()
        && before.len() == after.len()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
}

#[cfg(unix)]
fn metadata_for_fd(fd: libc::c_int) -> std::io::Result<std::fs::Metadata> {
    let duplicate = unsafe { libc::dup(fd) };
    if duplicate < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let file = unsafe { std::fs::File::from_raw_fd(duplicate) };
    file.metadata()
}

#[cfg(target_os = "macos")]
fn path_for_open_fd(fd: libc::c_int) -> std::io::Result<PathBuf> {
    let mut buffer = vec![0 as libc::c_char; libc::MAXPATHLEN as usize];
    let status = unsafe { libc::fcntl(fd, libc::F_GETPATH, buffer.as_mut_ptr()) };
    if status < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let path = unsafe { CStr::from_ptr(buffer.as_ptr()) };
    Ok(PathBuf::from(OsString::from_vec(path.to_bytes().to_vec())))
}

#[cfg(target_os = "linux")]
fn path_for_open_fd(fd: libc::c_int) -> std::io::Result<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{fd}"))
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn path_for_open_fd(_fd: libc::c_int) -> std::io::Result<PathBuf> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "descriptor-derived paths are unavailable on this platform",
    ))
}

#[cfg(unix)]
fn open_at(parent_fd: libc::c_int, name: &CStr, flags: libc::c_int) -> std::io::Result<OwnedFd> {
    let raw = unsafe { libc::openat(parent_fd, name.as_ptr(), flags) };
    if raw < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(raw) })
    }
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TransformStat {
    device: u64,
    inode: u64,
    mode: u32,
    links: u64,
    size: u64,
    modified_seconds: i64,
    modified_nanoseconds: i64,
}

#[cfg(unix)]
impl TransformStat {
    fn kind(self) -> TransformTreeFileKind {
        match self.mode & libc::S_IFMT as u32 {
            value if value == libc::S_IFREG as u32 => TransformTreeFileKind::File,
            value if value == libc::S_IFDIR as u32 => TransformTreeFileKind::Directory,
            value if value == libc::S_IFLNK as u32 => TransformTreeFileKind::Symlink,
            _ => TransformTreeFileKind::Other,
        }
    }

    fn matches_metadata(self, metadata: &std::fs::Metadata) -> bool {
        self.device == metadata.dev()
            && self.inode == metadata.ino()
            && self.mode == metadata.mode()
            && self.links == metadata.nlink()
            && self.size == metadata.len()
            && self.modified_seconds == metadata.mtime()
            && self.modified_nanoseconds == metadata.mtime_nsec()
    }
}

#[cfg(unix)]
fn stat_at(parent_fd: libc::c_int, name: &CStr) -> std::io::Result<TransformStat> {
    let mut raw = std::mem::MaybeUninit::<libc::stat>::uninit();
    let status = unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            raw.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if status != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let raw = unsafe { raw.assume_init() };
    let (modified_seconds, modified_nanoseconds) = (raw.st_mtime, raw.st_mtime_nsec);
    Ok(TransformStat {
        device: raw.st_dev as u64,
        inode: raw.st_ino,
        mode: raw.st_mode as u32,
        links: raw.st_nlink as u64,
        size: raw.st_size as u64,
        modified_seconds,
        modified_nanoseconds,
    })
}

/// Trees are digested without an entry cap below two million, but recursive permanent
/// removal keeps its old bounded work; larger trees can still go to the Trash.
fn exceeds_permanent_removal_bounds(target: &ApprovedMutation) -> bool {
    target
        .deletion_tree
        .as_ref()
        .is_some_and(|tree| !tree.within_permanent_removal_bounds())
}

fn permanent_removal_too_large() -> CleanError {
    CleanError::OperationNotAllowed {
        operation: "permanent deletion of a folder this large; move it to the Trash".into(),
    }
}

/// Keeps where the Trash put a moved item, so the user can find it and ask for it back.
fn record_trashed(target: &ApprovedMutation, location: Option<&Path>) {
    let Some(location) = location else {
        return;
    };
    super::recovery_ledger::record_trashed(&super::recovery_ledger::Trashed {
        original: &target.path,
        trash: location,
        device: target.identity.device,
        inode: target.identity.inode,
        directory: target.identity.is_directory(),
        bytes: target.logical_bytes,
    });
}

#[cfg(unix)]
struct DirectoryStream(*mut libc::DIR);

#[cfg(unix)]
impl Drop for DirectoryStream {
    fn drop(&mut self) {
        unsafe { libc::closedir(self.0) };
    }
}

#[cfg(unix)]
fn directory_names(
    fd: libc::c_int,
    remaining_entries: usize,
    relative_path: &Path,
) -> Result<Vec<CString>, CleanError> {
    let duplicate = unsafe { libc::dup(fd) };
    if duplicate < 0 {
        return Err(CleanError::io(
            std::io::Error::last_os_error(),
            format!("duplicate transform directory {}", relative_path.display()),
        ));
    }
    let raw_dir = unsafe { libc::fdopendir(duplicate) };
    if raw_dir.is_null() {
        unsafe { libc::close(duplicate) };
        return Err(CleanError::io(
            std::io::Error::last_os_error(),
            format!("enumerate transform directory {}", relative_path.display()),
        ));
    }
    let stream = DirectoryStream(raw_dir);
    let mut names = Vec::new();
    loop {
        set_errno(0);
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            let error = current_errno();
            if error != 0 {
                return Err(CleanError::io(
                    std::io::Error::from_raw_os_error(error),
                    format!("enumerate transform directory {}", relative_path.display()),
                ));
            }
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if name.to_bytes() == b"." || name.to_bytes() == b".." {
            continue;
        }
        if names.len() >= remaining_entries {
            return Err(transform_tree_unsupported(
                relative_path,
                format!("transform tree exceeds {MAX_TRANSFORM_TREE_ENTRIES} entries"),
            ));
        }
        names.push(name.to_owned());
    }
    names.sort_by(|left, right| left.to_bytes().cmp(right.to_bytes()));
    Ok(names)
}

#[cfg(target_os = "macos")]
fn errno_pointer() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn errno_pointer() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

#[cfg(unix)]
fn set_errno(value: libc::c_int) {
    unsafe { *errno_pointer() = value };
}

#[cfg(unix)]
fn current_errno() -> libc::c_int {
    unsafe { *errno_pointer() }
}

#[cfg(unix)]
fn read_link_at(
    parent_fd: libc::c_int,
    name: &CStr,
    relative_path: &Path,
) -> Result<PathBuf, CleanError> {
    let mut buffer = vec![0_u8; libc::PATH_MAX as usize + 1];
    let read = unsafe {
        libc::readlinkat(
            parent_fd,
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    if read < 0 {
        return Err(CleanError::io(
            std::io::Error::last_os_error(),
            format!("read transform symlink {}", relative_path.display()),
        ));
    }
    let read = read as usize;
    if read == buffer.len() {
        return Err(transform_tree_unsupported(
            relative_path,
            "symlink target exceeds bounded path storage",
        ));
    }
    buffer.truncate(read);
    Ok(PathBuf::from(OsString::from_vec(buffer)))
}

fn transform_tree_entry(
    relative_path: PathBuf,
    kind: TransformTreeFileKind,
    metadata: &std::fs::Metadata,
    symlink_target: Option<PathBuf>,
    content_digest: Option<[u8; 32]>,
) -> TransformTreeEntry {
    #[cfg(unix)]
    {
        TransformTreeEntry {
            relative_path,
            kind,
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.len(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            symlink_target,
            content_digest,
        }
    }
    #[cfg(not(unix))]
    {
        use std::time::UNIX_EPOCH;
        let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
        let (modified_seconds, modified_nanoseconds) = match modified.duration_since(UNIX_EPOCH) {
            Ok(duration) => (duration.as_secs() as i64, duration.subsec_nanos() as i64),
            Err(error) => {
                let duration = error.duration();
                (
                    -(duration.as_secs() as i64),
                    -(duration.subsec_nanos() as i64),
                )
            }
        };
        TransformTreeEntry {
            relative_path,
            kind,
            device: 0,
            inode: 0,
            size: metadata.len(),
            modified_seconds,
            modified_nanoseconds,
            symlink_target,
            content_digest,
        }
    }
}

#[cfg(unix)]
fn transform_tree_entry_from_stat(
    relative_path: PathBuf,
    kind: TransformTreeFileKind,
    metadata: &TransformStat,
    symlink_target: Option<PathBuf>,
    content_digest: Option<[u8; 32]>,
) -> TransformTreeEntry {
    TransformTreeEntry {
        relative_path,
        kind,
        device: metadata.device,
        inode: metadata.inode,
        size: metadata.size,
        modified_seconds: metadata.modified_seconds,
        modified_nanoseconds: metadata.modified_nanoseconds,
        symlink_target,
        content_digest,
    }
}

/// Opaque, one-shot approval for an identity-bound filesystem move.
#[derive(Debug)]
pub struct MutationMovePlan {
    source: ApprovedMutation,
    destination: ApprovedDestination,
    mode: MoveExecutionMode,
    scope: MutationScope,
}

/// Opaque approval for a same-directory atomic transform exchange.
#[derive(Debug)]
pub struct MutationExchangePlan {
    staged: ApprovedMutation,
    destination: ApprovedDestination,
    approved_staged_tree: TransformTreeIdentity,
    approved_original_tree: TransformTreeIdentity,
    scope: MutationScope,
}

/// Proof that an exchange installed the staged object and moved the exact
/// approved original object to `rollback_path`.
#[derive(Debug)]
pub struct MutationExchangeReceipt {
    rollback_path: PathBuf,
    destination_path: PathBuf,
    original_identity: FileIdentity,
    installed_identity: FileIdentity,
    approved_original_tree: TransformTreeIdentity,
    approved_staged_tree: TransformTreeIdentity,
    scope: MutationScope,
}

impl MutationExchangeReceipt {
    #[cfg(test)]
    pub(crate) fn rollback_path(&self) -> &Path {
        &self.rollback_path
    }
}

impl MutationPlan {
    pub fn operation(&self) -> MutationOperation {
        self.operation
    }

    pub fn len(&self) -> usize {
        self.targets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn logical_bytes(&self) -> u64 {
        self.targets.iter().map(|target| target.logical_bytes).sum()
    }

    pub(crate) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.targets.iter().map(|target| target.path.as_path())
    }
}

/// Issues and executes all user-data deletion capabilities.
#[derive(Debug, Default)]
pub struct MutationAuthority {
    safe_deleter: SafeDeleter,
}

#[derive(Debug)]
pub(crate) enum MutationExecutionTerminal {
    Completed,
    OrdinaryFailure,
    Cancelled { target_started: bool },
    Critical(CleanError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MutationTargetTerminal {
    Completed,
    OrdinaryFailure,
    IdentityChanged,
    NotAttempted,
}

impl MutationTargetTerminal {
    pub(crate) fn is_completed(self) -> bool {
        self == Self::Completed
    }

    pub(crate) fn is_identity_changed(self) -> bool {
        self == Self::IdentityChanged
    }

    pub(crate) fn is_not_attempted(self) -> bool {
        self == Self::NotAttempted
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MutationFailureReason {
    InsufficientSpace,
}

impl MutationFailureReason {
    // Called only for ordinary Trash failures, after recovery/critical checks.
    fn from_trash_error(error: &CleanError) -> Option<Self> {
        match error {
            CleanError::TrashInsufficientSpace => Some(Self::InsufficientSpace),
            CleanError::Io { source, .. } if source.raw_os_error() == Some(libc::ENOSPC) => {
                Some(Self::InsufficientSpace)
            }
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(crate) struct MutationExecutionOutcome {
    pub(crate) result: CleanupResult,
    pub(crate) terminal: MutationExecutionTerminal,
    pub(crate) target_terminals: Vec<MutationTargetTerminal>,
    pub(crate) retained_recovery_path: Option<PathBuf>,
    pub(crate) failure_reason: Option<MutationFailureReason>,
}

fn mutation_target_terminal(error: &CleanError) -> MutationTargetTerminal {
    if matches!(
        error,
        CleanError::IdentityMismatch { .. }
            | CleanError::ScopeIdentityMismatch { .. }
            | CleanError::ScopeViolation { .. }
            | CleanError::SymlinkAttack { .. }
    ) {
        MutationTargetTerminal::IdentityChanged
    } else {
        MutationTargetTerminal::OrdinaryFailure
    }
}

fn is_critical_mutation_error(error: &CleanError) -> bool {
    matches!(
        error,
        CleanError::CleanupMode(_)
            | CleanError::IdentityMismatch { .. }
            | CleanError::ScopeIdentityMismatch { .. }
            | CleanError::ScopeViolation { .. }
            | CleanError::InvalidScope { .. }
            | CleanError::ProtectedPath { .. }
            | CleanError::SymlinkAttack { .. }
            | CleanError::UnsupportedTarget { .. }
            | CleanError::NotApproved { .. }
            | CleanError::OperationNotAllowed { .. }
            | CleanError::InvalidPlan { .. }
            | CleanError::DestinationConflict { .. }
            | CleanError::ShredDirectory { .. }
            | CleanError::RecoveryRequired
    )
}

impl MutationAuthority {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn capture_capacity<'a>(
        paths: impl IntoIterator<Item = &'a Path>,
    ) -> Option<VolumeCapacitySnapshot> {
        VolumeCapacitySnapshot::capture(paths)
    }

    pub fn prepare(
        &self,
        candidates: &[MutationCandidate],
        operation: MutationOperation,
        scope: MutationScope,
    ) -> Result<MutationPlan, CleanError> {
        let preview = self.capture_preview(candidates, &[operation], scope)?;
        let selected_paths: Vec<PathBuf> = candidates
            .iter()
            .map(|candidate| candidate.path.clone())
            .collect();
        self.approve_preview(&preview, &selected_paths, operation)
    }

    /// Capture a one-shot move whose destination must remain absent. The public
    /// capability can never overwrite an existing or late-created object.
    pub fn prepare_move(
        &self,
        source: &Path,
        destination: &Path,
        scope: MutationScope,
    ) -> Result<MutationMovePlan, CleanError> {
        self.prepare_move_with_mode(
            source,
            destination,
            MoveExecutionMode::NoReplace,
            scope,
            super::user_exclusions::stamp_now(),
        )
    }

    pub(crate) fn prepare_move_for_original(
        &self,
        source: &Path,
        destination: &Path,
        original: &MutationPlan,
        scope: MutationScope,
    ) -> Result<MutationMovePlan, CleanError> {
        self.preflight(original)?;
        if original.targets.len() != 1 {
            return Err(CleanError::InvalidPlan {
                reason: "scan-bound move capability must contain one object".into(),
            });
        }
        let plan = self.prepare_move(source, destination, scope)?;
        let expected = &original.targets[0];
        if plan.source.canonical_path != expected.canonical_path
            || plan.source.identity != expected.identity
        {
            return Err(CleanError::IdentityMismatch {
                path: source.display().to_string(),
                reason: "move source differs from the scan-bound object".into(),
            });
        }
        Ok(plan)
    }

    /// Atomic replacement for app-owned state files only. This is path-bound,
    /// not an inode-conditional compare-and-swap, so it is deliberately kept
    /// crate-private and restricted to regular files in the same directory.
    pub(crate) fn prepare_internal_state_replace(
        &self,
        source: &Path,
        destination: &Path,
        scope: MutationScope,
    ) -> Result<MutationMovePlan, CleanError> {
        let plan = self.prepare_move_with_mode(
            source,
            destination,
            MoveExecutionMode::InternalStateReplace,
            scope,
            super::user_exclusions::ExclusionStamp::AppState,
        )?;
        if plan.source.identity.kind != FileKind::File {
            return Err(CleanError::UnsupportedTarget {
                path: source.display().to_string(),
                reason: "internal state replacement accepts regular files only".into(),
            });
        }
        if plan.source.canonical_path.parent() != Some(plan.destination.parent.as_path()) {
            return Err(CleanError::InvalidPlan {
                reason: "internal state replacement must stay in one canonical directory".into(),
            });
        }
        Ok(plan)
    }

    /// Approve an atomic same-directory exchange for a staged Transform.
    /// Both objects must already exist and have the same filesystem kind.
    pub(crate) fn prepare_transform_exchange(
        &self,
        staged: &Path,
        destination: &Path,
        approved_original_tree: &TransformTreeIdentity,
        approved_staged_tree: &TransformTreeIdentity,
        scope: MutationScope,
    ) -> Result<MutationExchangePlan, CleanError> {
        let move_plan = self.prepare_move_with_mode(
            staged,
            destination,
            MoveExecutionMode::InternalStateReplace,
            scope,
            super::user_exclusions::stamp_now(),
        )?;
        if move_plan.destination.identity.is_none() {
            return Err(CleanError::DestinationConflict {
                path: destination.display().to_string(),
                reason: "transform destination must exist".into(),
            });
        }
        if move_plan.source.canonical_path.parent() != Some(move_plan.destination.parent.as_path())
        {
            return Err(CleanError::InvalidPlan {
                reason: "transform exchange must stay in one canonical directory".into(),
            });
        }
        if approved_original_tree.canonical_root != move_plan.destination.path
            || approved_staged_tree.canonical_root != move_plan.source.canonical_path
            || !approved_original_tree.matches_at(destination)?
            || !approved_staged_tree.matches_at(staged)?
        {
            return Err(CleanError::DestinationConflict {
                path: destination.display().to_string(),
                reason: "transform tree changed after approval".into(),
            });
        }
        Ok(MutationExchangePlan {
            staged: move_plan.source,
            destination: move_plan.destination,
            approved_staged_tree: approved_staged_tree.clone(),
            approved_original_tree: approved_original_tree.clone(),
            scope: move_plan.scope,
        })
    }

    /// Bind a Transform exchange to an identity capability captured before
    /// staging began. This closes the gap between initial approval and the
    /// exchange plan's destination snapshot.
    pub(crate) fn prepare_transform_exchange_for_original(
        &self,
        staged: &Path,
        destination: &Path,
        original: &MutationPlan,
        approved_original_tree: &TransformTreeIdentity,
        approved_staged_tree: &TransformTreeIdentity,
        scope: MutationScope,
    ) -> Result<MutationExchangePlan, CleanError> {
        self.preflight(original)?;
        if original.targets.len() != 1 {
            return Err(CleanError::InvalidPlan {
                reason: "transform original capability must contain one object".into(),
            });
        }
        let expected = &original.targets[0];
        let plan = self.prepare_transform_exchange(
            staged,
            destination,
            approved_original_tree,
            approved_staged_tree,
            scope,
        )?;
        if plan.destination.path != expected.canonical_path
            || plan.destination.identity.as_ref() != Some(&expected.identity)
        {
            return Err(CleanError::DestinationConflict {
                path: destination.display().to_string(),
                reason: "destination differs from the initially approved original".into(),
            });
        }
        Ok(plan)
    }

    pub(crate) fn execute_transform_exchange(
        &self,
        plan: MutationExchangePlan,
    ) -> Result<MutationExchangeReceipt, CleanError> {
        self.execute_transform_exchange_inner(plan, || {}, || {})
    }

    fn execute_transform_exchange_inner<F, R>(
        &self,
        plan: MutationExchangePlan,
        after_preflight: F,
        before_exchange_back: R,
    ) -> Result<MutationExchangeReceipt, CleanError>
    where
        F: FnOnce(),
        R: FnOnce(),
    {
        let move_plan = MutationMovePlan {
            source: plan.staged.clone(),
            destination: ApprovedDestination {
                path: plan.destination.path.clone(),
                parent: plan.destination.parent.clone(),
                parent_identity: plan.destination.parent_identity.clone(),
                identity: plan.destination.identity.clone(),
            },
            mode: MoveExecutionMode::InternalStateReplace,
            scope: plan.scope.clone(),
        };
        self.preflight_move(&move_plan)?;
        after_preflight();

        atomic_exchange(&plan.staged.path, &plan.destination.path).map_err(|source| {
            CleanError::MoveFailed {
                from: plan.staged.path.display().to_string(),
                to: plan.destination.path.display().to_string(),
                source,
            }
        })?;

        let original_identity = plan
            .destination
            .identity
            .expect("transform destination identity checked during preparation");
        let installed = FileIdentity::capture(&plan.destination.path);
        let rollback = FileIdentity::capture(&plan.staged.path);
        let installed_tree = TransformTreeIdentity::capture(&plan.destination.path);
        let rollback_tree = TransformTreeIdentity::capture(&plan.staged.path);
        let installed_tree_matches = installed_tree
            .as_ref()
            .is_ok_and(|tree| tree.entries == plan.approved_staged_tree.entries);
        let rollback_tree_matches = rollback_tree
            .as_ref()
            .is_ok_and(|tree| tree.entries == plan.approved_original_tree.entries);
        if installed.as_ref().ok() != Some(&plan.staged.identity)
            || rollback.as_ref().ok() != Some(&original_identity)
            || !installed_tree_matches
            || !rollback_tree_matches
        {
            before_exchange_back();
            let reverse_is_safe = installed.as_ref().is_ok_and(|expected| {
                FileIdentity::capture(&plan.destination.path).as_ref().ok() == Some(expected)
            }) && rollback.as_ref().is_ok_and(|expected| {
                FileIdentity::capture(&plan.staged.path).as_ref().ok() == Some(expected)
            }) && installed_tree
                .as_ref()
                .is_ok_and(|expected| expected.matches_at(&plan.destination.path).unwrap_or(false))
                && rollback_tree
                    .as_ref()
                    .is_ok_and(|expected| expected.matches_at(&plan.staged.path).unwrap_or(false));
            if !reverse_is_safe {
                tracing::error!(
                    rollback = %plan.staged.path.display(),
                    "transform exchange mismatch raced again; refusing blind exchange-back and retaining recovery artifact"
                );
                return Err(CleanError::DestinationConflict {
                    path: plan.destination.path.display().to_string(),
                    reason: "transform objects changed again before exchange-back".into(),
                });
            }
            let restored = atomic_exchange(&plan.staged.path, &plan.destination.path);
            if let Err(error) = restored {
                tracing::error!(
                    rollback = %plan.staged.path.display(),
                    "transform exchange identity mismatch and exchange-back failed: {error}"
                );
            } else if !plan
                .approved_original_tree
                .matches_at(&plan.destination.path)
                .unwrap_or(false)
            {
                tracing::error!(
                    rollback = %plan.staged.path.display(),
                    "transform exchange-back completed but current app differs from approved tree; retaining artifacts"
                );
            }
            return Err(CleanError::DestinationConflict {
                path: plan.destination.path.display().to_string(),
                reason: "post-exchange identities did not match the approved objects".into(),
            });
        }

        Ok(MutationExchangeReceipt {
            rollback_path: plan.staged.path,
            destination_path: plan.destination.path,
            original_identity,
            installed_identity: plan.staged.identity,
            approved_original_tree: plan.approved_original_tree,
            approved_staged_tree: plan.approved_staged_tree,
            scope: plan.scope,
        })
    }

    /// Restore the exact original object and permanently remove the rejected
    /// staged object only after the reverse exchange is verified.
    pub(crate) fn restore_transform_exchange(
        &self,
        receipt: MutationExchangeReceipt,
    ) -> Result<(), CleanError> {
        receipt.scope.revalidate()?;
        let installed = FileIdentity::capture(&receipt.destination_path).map_err(|error| {
            CleanError::IdentityMismatch {
                path: receipt.destination_path.display().to_string(),
                reason: error.to_string(),
            }
        })?;
        let original = FileIdentity::capture(&receipt.rollback_path).map_err(|error| {
            CleanError::IdentityMismatch {
                path: receipt.rollback_path.display().to_string(),
                reason: error.to_string(),
            }
        })?;
        if installed != receipt.installed_identity || original != receipt.original_identity {
            return Err(CleanError::IdentityMismatch {
                path: receipt.destination_path.display().to_string(),
                reason: "transform objects changed before restoration".into(),
            });
        }
        if !receipt
            .approved_staged_tree
            .matches_at(&receipt.destination_path)?
            || !receipt
                .approved_original_tree
                .matches_at(&receipt.rollback_path)?
        {
            return Err(CleanError::IdentityMismatch {
                path: receipt.destination_path.display().to_string(),
                reason: "transform tree changed before restoration".into(),
            });
        }
        atomic_exchange(&receipt.rollback_path, &receipt.destination_path).map_err(|source| {
            tracing::error!(
                rollback = %receipt.rollback_path.display(),
                "transform restoration failed; retaining rollback artifact: {source}"
            );
            CleanError::MoveFailed {
                from: receipt.rollback_path.display().to_string(),
                to: receipt.destination_path.display().to_string(),
                source,
            }
        })?;
        let restored = FileIdentity::capture(&receipt.destination_path).map_err(|error| {
            CleanError::IdentityMismatch {
                path: receipt.destination_path.display().to_string(),
                reason: error.to_string(),
            }
        })?;
        let rejected = FileIdentity::capture(&receipt.rollback_path).map_err(|error| {
            CleanError::IdentityMismatch {
                path: receipt.rollback_path.display().to_string(),
                reason: error.to_string(),
            }
        })?;
        if restored != receipt.original_identity
            || rejected != receipt.installed_identity
            || !receipt
                .approved_original_tree
                .matches_at(&receipt.destination_path)?
            || !receipt
                .approved_staged_tree
                .matches_at(&receipt.rollback_path)?
        {
            tracing::error!(
                rollback = %receipt.rollback_path.display(),
                "transform restoration identities failed; retaining rollback artifact"
            );
            return Err(CleanError::IdentityMismatch {
                path: receipt.destination_path.display().to_string(),
                reason: "restoration identity verification failed".into(),
            });
        }
        self.safe_deleter
            .execute_permanent(&receipt.rollback_path, &receipt.installed_identity)
    }

    /// Permanently remove the exact original rollback only after the caller
    /// has verified the committed Transform. macOS/Linux do not expose a
    /// recursive directory compare-and-delete primitive: the bounded tree is
    /// therefore revalidated immediately before the central delete, and any
    /// detected change fails closed with the recovery artifact retained.
    pub(crate) fn finalize_transform_exchange(
        &self,
        receipt: MutationExchangeReceipt,
    ) -> Result<(), CleanError> {
        receipt.scope.revalidate()?;
        let rollback = FileIdentity::capture(&receipt.rollback_path).map_err(|error| {
            CleanError::IdentityMismatch {
                path: receipt.rollback_path.display().to_string(),
                reason: error.to_string(),
            }
        })?;
        let installed = FileIdentity::capture(&receipt.destination_path).map_err(|error| {
            CleanError::IdentityMismatch {
                path: receipt.destination_path.display().to_string(),
                reason: error.to_string(),
            }
        })?;
        if rollback != receipt.original_identity || installed != receipt.installed_identity {
            return Err(CleanError::IdentityMismatch {
                path: receipt.rollback_path.display().to_string(),
                reason: "transform objects changed before rollback cleanup".into(),
            });
        }
        if !receipt
            .approved_original_tree
            .matches_at(&receipt.rollback_path)?
            || !receipt
                .approved_staged_tree
                .matches_at(&receipt.destination_path)?
        {
            return Err(CleanError::IdentityMismatch {
                path: receipt.rollback_path.display().to_string(),
                reason: "transform tree changed before rollback cleanup".into(),
            });
        }
        self.safe_deleter
            .execute_permanent(&receipt.rollback_path, &receipt.original_identity)
    }

    /// Remove a persisted pre-exchange stage only when its complete recursive
    /// identity still matches the Emerald-owned staged tree. If an exchange or
    /// restoration failure may have placed the original there, retain it and
    /// report the bounded path only through internal logging.
    pub(crate) fn discard_transform_stage_if_exact(
        &self,
        staged: &Path,
        approved_staged_tree: &TransformTreeIdentity,
        scope: &MutationScope,
    ) -> Result<bool, CleanError> {
        scope.revalidate()?;
        if !approved_staged_tree.matches_at(staged)? {
            tracing::error!(
                recovery_artifact = %staged.display(),
                "transform stage no longer matches the approved staged tree; retaining it"
            );
            return Ok(false);
        }
        let identity = FileIdentity::capture(staged).map_err(|error| {
            CleanError::io(
                error,
                format!("capture transform stage {}", staged.display()),
            )
        })?;
        self.safe_deleter.execute_permanent(staged, &identity)?;
        Ok(true)
    }

    fn prepare_move_with_mode(
        &self,
        source: &Path,
        destination: &Path,
        mode: MoveExecutionMode,
        scope: MutationScope,
        exclusions: super::user_exclusions::ExclusionStamp,
    ) -> Result<MutationMovePlan, CleanError> {
        scope.revalidate()?;
        self.reject_protected(source)?;

        let source_identity = FileIdentity::capture(source).map_err(|error| {
            CleanError::io(error, format!("capture move source {}", source.display()))
        })?;
        if matches!(source_identity.kind, FileKind::Symlink | FileKind::Other) {
            return Err(CleanError::UnsupportedTarget {
                path: source.display().to_string(),
                reason: "move source must be a regular file or directory".into(),
            });
        }
        let canonical_source = std::fs::canonicalize(source).map_err(|error| {
            CleanError::io(
                error,
                format!("canonicalize move source {}", source.display()),
            )
        })?;
        self.reject_protected(&canonical_source)?;
        if !scope.contains(&canonical_source) {
            return Err(CleanError::ScopeViolation {
                path: source.display().to_string(),
            });
        }

        let destination_name = destination
            .file_name()
            .ok_or_else(|| CleanError::InvalidPlan {
                reason: format!("destination has no file name: {}", destination.display()),
            })?;
        let destination_parent = destination
            .parent()
            .ok_or_else(|| CleanError::InvalidPlan {
                reason: format!("destination has no parent: {}", destination.display()),
            })?;
        let canonical_parent = std::fs::canonicalize(destination_parent).map_err(|error| {
            CleanError::io(
                error,
                format!(
                    "canonicalize destination parent {}",
                    destination_parent.display()
                ),
            )
        })?;
        let canonical_destination = canonical_parent.join(destination_name);
        self.reject_protected(&canonical_destination)?;
        if !scope.contains(&canonical_destination) {
            return Err(CleanError::ScopeViolation {
                path: destination.display().to_string(),
            });
        }
        if canonical_source == canonical_destination {
            return Err(CleanError::DestinationConflict {
                path: destination.display().to_string(),
                reason: "source and destination are the same path".into(),
            });
        }

        let parent_identity = FileIdentity::capture(&canonical_parent).map_err(|error| {
            CleanError::io(
                error,
                format!("capture destination parent {}", canonical_parent.display()),
            )
        })?;
        let destination_identity = match FileIdentity::capture(&canonical_destination) {
            Ok(identity) => {
                if mode == MoveExecutionMode::NoReplace {
                    return Err(CleanError::DestinationConflict {
                        path: destination.display().to_string(),
                        reason: "destination already exists".into(),
                    });
                }
                if matches!(identity.kind, FileKind::Symlink | FileKind::Other) {
                    return Err(CleanError::UnsupportedTarget {
                        path: destination.display().to_string(),
                        reason: "replacement destination must be a regular file or directory"
                            .into(),
                    });
                }
                if identity.kind != source_identity.kind {
                    return Err(CleanError::DestinationConflict {
                        path: destination.display().to_string(),
                        reason: "source and destination types differ".into(),
                    });
                }
                Some(identity)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(CleanError::io(
                    error,
                    format!("capture move destination {}", destination.display()),
                ));
            }
        };

        Ok(MutationMovePlan {
            source: ApprovedMutation {
                path: source.to_path_buf(),
                canonical_path: canonical_source,
                parent_identity: parent_identity.clone(),
                identity: source_identity,
                content_digest: None,
                deletion_tree: None,
                logical_bytes: 0,
                exclusions,
            },
            destination: ApprovedDestination {
                path: canonical_destination,
                parent: canonical_parent,
                parent_identity,
                identity: destination_identity,
            },
            mode,
            scope,
        })
    }

    /// Capture the filesystem objects shown by a scanner/preview and bind the
    /// set of operations that later selection is allowed to request.
    pub fn capture_preview(
        &self,
        candidates: &[MutationCandidate],
        allowed_operations: &[MutationOperation],
        scope: MutationScope,
    ) -> Result<MutationPreview, CleanError> {
        self.capture_preview_inner(candidates, None, None, None, allowed_operations, scope)
    }

    /// Capture only candidates whose complete scanner-time identity still
    /// matches. This is crate-internal so callers cannot supply identities
    /// across the public API boundary.
    pub(crate) fn capture_preview_matching(
        &self,
        candidates: &[MutationCandidateSnapshot],
        allowed_operations: &[MutationOperation],
        scope: MutationScope,
    ) -> Result<MutationPreview, CleanError> {
        let plain: Vec<_> = candidates
            .iter()
            .map(|snapshot| snapshot.candidate.clone())
            .collect();
        let expected: Vec<_> = candidates
            .iter()
            .map(|snapshot| snapshot.identity.clone())
            .collect();
        let expected_trees: Vec<_> = candidates
            .iter()
            .map(|snapshot| snapshot.deletion_tree.clone())
            .collect();
        let expected_digests: Vec<_> = candidates
            .iter()
            .map(|snapshot| snapshot.content_digest)
            .collect();
        self.capture_preview_inner(
            &plain,
            Some(&expected),
            Some(&expected_trees),
            Some(&expected_digests),
            allowed_operations,
            scope,
        )
    }

    /// Revalidate one normalized candidate without returning mutation
    /// authority. Smart Care uses this for duplicate keepers, which must stay
    /// live but must never become deletion targets.
    pub(crate) fn revalidate_candidate_matching(
        &self,
        candidate: &MutationCandidate,
        expected_identity: &FileIdentity,
        scope: MutationScope,
    ) -> Result<(), CleanError> {
        self.capture_preview_matching(
            &[MutationCandidateSnapshot::capture(
                candidate.clone(),
                expected_identity.clone(),
            )?],
            &[MutationOperation::PermanentDelete],
            scope,
        )?;
        Ok(())
    }

    pub(crate) fn revalidate_candidate_matching_digest(
        &self,
        candidate: &MutationCandidate,
        expected_identity: &FileIdentity,
        content_digest: [u8; 32],
        scope: MutationScope,
    ) -> Result<(), CleanError> {
        self.capture_preview_matching(
            &[MutationCandidateSnapshot::capture_with_digest(
                candidate.clone(),
                expected_identity.clone(),
                content_digest,
            )?],
            &[MutationOperation::PermanentDelete],
            scope,
        )?;
        Ok(())
    }

    fn capture_preview_inner(
        &self,
        candidates: &[MutationCandidate],
        expected_identities: Option<&[FileIdentity]>,
        expected_trees: Option<&[Option<object_stage::DeletionTreeIdentity>]>,
        expected_digests: Option<&[Option<[u8; 32]>]>,
        allowed_operations: &[MutationOperation],
        scope: MutationScope,
    ) -> Result<MutationPreview, CleanError> {
        let exclusions = super::user_exclusions::stamp_now();
        if allowed_operations.is_empty() {
            return Err(CleanError::OperationNotAllowed {
                operation: "none".into(),
            });
        }
        scope.revalidate()?;
        let mut targets = Vec::with_capacity(candidates.len());

        for (index, candidate) in candidates.iter().enumerate() {
            self.reject_protected(&candidate.path)?;
            let identity = FileIdentity::capture(&candidate.path).map_err(|error| {
                if expected_identities.is_some() && error.kind() == std::io::ErrorKind::NotFound {
                    CleanError::IdentityMismatch {
                        path: candidate.path.display().to_string(),
                        reason: error.to_string(),
                    }
                } else {
                    CleanError::io(
                        error,
                        format!("capture preview identity {}", candidate.path.display()),
                    )
                }
            })?;
            if identity.kind == FileKind::Symlink {
                return Err(CleanError::UnsupportedTarget {
                    path: candidate.path.display().to_string(),
                    reason: "symlink candidates cannot receive mutation capabilities".into(),
                });
            }
            if identity.kind == FileKind::Other {
                return Err(CleanError::UnsupportedTarget {
                    path: candidate.path.display().to_string(),
                    reason: "only regular files and directories are supported".into(),
                });
            }

            let canonical_path = std::fs::canonicalize(&candidate.path).map_err(|error| {
                if expected_identities.is_some() && error.kind() == std::io::ErrorKind::NotFound {
                    CleanError::IdentityMismatch {
                        path: candidate.path.display().to_string(),
                        reason: error.to_string(),
                    }
                } else {
                    CleanError::io(
                        error,
                        format!("canonicalize candidate {}", candidate.path.display()),
                    )
                }
            })?;
            let canonical_parent =
                canonical_path
                    .parent()
                    .ok_or_else(|| CleanError::InvalidScope {
                        path: canonical_path.display().to_string(),
                        reason: "candidate has no canonical parent".into(),
                    })?;
            let parent_identity = FileIdentity::capture(canonical_parent)
                .map_err(|error| CleanError::io(error, "capture canonical parent identity"))?;
            self.reject_protected(&canonical_path)?;
            if !scope.contains(&canonical_path) {
                return Err(CleanError::ScopeViolation {
                    path: candidate.path.display().to_string(),
                });
            }
            if expected_identities
                .and_then(|identities| identities.get(index))
                .is_some_and(|expected| expected != &identity)
            {
                return Err(CleanError::IdentityMismatch {
                    path: candidate.path.display().to_string(),
                    reason: "scanner-time filesystem identity changed before authority capture"
                        .into(),
                });
            }
            if identity.kind == FileKind::File && identity.size != candidate.logical_bytes {
                return Err(CleanError::IdentityMismatch {
                    path: candidate.path.display().to_string(),
                    reason: format!(
                        "preview size {} does not match current size {}",
                        candidate.logical_bytes, identity.size
                    ),
                });
            }

            let content_digest = expected_digests
                .and_then(|digests| digests.get(index))
                .copied()
                .flatten();
            if let Some(expected_digest) = content_digest {
                let current_digest = hash_regular_file_no_follow(&canonical_path, &identity)?;
                if current_digest != expected_digest {
                    return Err(CleanError::IdentityMismatch {
                        path: candidate.path.display().to_string(),
                        reason: "scanner-time content changed before authority capture".into(),
                    });
                }
            }

            let deletion_tree = if identity.is_directory() {
                Some(object_stage::DeletionTreeIdentity::capture(
                    &canonical_path,
                )?)
            } else {
                None
            };

            if let Some(expected_trees) = expected_trees {
                if expected_trees.get(index).and_then(Option::as_ref) != deletion_tree.as_ref() {
                    return Err(CleanError::IdentityMismatch {
                        path: candidate.path.display().to_string(),
                        reason: "scanner-time deletion tree changed before authority capture"
                            .into(),
                    });
                }
            }

            targets.push(ApprovedMutation {
                path: candidate.path.clone(),
                canonical_path,
                parent_identity,
                identity,
                content_digest,
                deletion_tree,
                logical_bytes: candidate.logical_bytes,
                exclusions,
            });
        }

        Ok(MutationPreview {
            allowed_operations: allowed_operations.to_vec(),
            scope,
            targets,
        })
    }

    /// Select an exact subset of a captured preview and bind one allowed
    /// operation. Paths absent from the preview and duplicate selections are
    /// rejected rather than silently ignored.
    pub fn approve_preview(
        &self,
        preview: &MutationPreview,
        selected_paths: &[PathBuf],
        operation: MutationOperation,
    ) -> Result<MutationPlan, CleanError> {
        if !preview.allowed_operations.contains(&operation) {
            return Err(CleanError::OperationNotAllowed {
                operation: format!("{operation:?}"),
            });
        }
        preview.scope.revalidate()?;

        let mut selected = Vec::with_capacity(selected_paths.len());
        let mut seen = std::collections::BTreeSet::new();
        for path in selected_paths {
            if !seen.insert(path.clone()) {
                return Err(CleanError::NotApproved {
                    path: path.display().to_string(),
                    reason: "duplicate target in selection".into(),
                });
            }
            let Some(target) = preview.targets.iter().find(|target| target.path == *path) else {
                return Err(CleanError::NotApproved {
                    path: path.display().to_string(),
                    reason: "target was not present in the approved preview".into(),
                });
            };
            selected.push(target.clone());
        }

        Ok(MutationPlan {
            operation,
            scope: preview.scope.clone(),
            targets: selected,
        })
    }

    /// Consume and execute a plan. Whole-batch preflight happens before the
    /// first mutation; each item is checked a second time at dispatch.
    pub fn execute(&self, plan: MutationPlan) -> Result<CleanupResult, CleanError> {
        self.execute_with_controls(plan, |_, _, _| {}, || false)
    }

    /// Consume and execute one approved move. No-replace moves use the native
    /// exclusive rename primitive on macOS/Linux so a destination created
    /// after preflight cannot be overwritten.
    pub fn execute_move(&self, plan: MutationMovePlan) -> Result<(), CleanError> {
        self.execute_move_with_rename(plan, rename_no_replace)
    }

    pub(crate) fn execute_move_with_rename<F>(
        &self,
        plan: MutationMovePlan,
        rename: F,
    ) -> Result<(), CleanError>
    where
        F: FnOnce(&Path, &Path) -> std::io::Result<()>,
    {
        self.preflight_move(&plan)?;

        let result = match plan.mode {
            MoveExecutionMode::NoReplace => rename(&plan.source.path, &plan.destination.path),
            MoveExecutionMode::InternalStateReplace => {
                std::fs::rename(&plan.source.path, &plan.destination.path)
            }
        };
        result.map_err(|source| CleanError::MoveFailed {
            from: plan.source.path.display().to_string(),
            to: plan.destination.path.display().to_string(),
            source,
        })
    }

    pub fn preflight_move(&self, plan: &MutationMovePlan) -> Result<(), CleanError> {
        self.revalidate_move(plan)
    }

    /// Execute exactly one approved target while preserving the concrete
    /// executor error (for legacy single-item APIs that return `CleanError`).
    pub(crate) fn execute_single(&self, plan: MutationPlan) -> Result<CleanupResult, CleanError> {
        self.preflight(&plan)?;
        if plan.targets.len() != 1 {
            return Err(CleanError::InvalidPlan {
                reason: format!(
                    "single-target execution received {} targets",
                    plan.targets.len()
                ),
            });
        }

        let capacity_before = (plan.operation != MutationOperation::Trash)
            .then(|| VolumeCapacitySnapshot::capture(plan.paths()))
            .flatten();
        let start = Instant::now();
        let target = &plan.targets[0];
        self.revalidate_target(&plan.scope, target)?;
        let mut committed_bytes = target.logical_bytes;
        match plan.operation {
            MutationOperation::Trash => {
                let stage = object_stage::OwnedMutationStage::acquire(target)?;
                if let Err(error) = stage.verify() {
                    if !matches!(stage.staged_entry_is_absent(), Ok(false)) {
                        tracing::error!("staged Trash entry disappeared before commit; recovery is indeterminate");
                        return Err(CleanError::RecoveryRequired);
                    }
                    return match stage.undo_rename_or_retain(error) {
                        object_stage::StageAbort::Restored(error) => Err(error),
                        object_stage::StageAbort::Retained {
                            public_error,
                            recovery_path,
                        } => {
                            tracing::error!(?public_error, recovery_path = %recovery_path.display(), "staged Trash verification requires recovery");
                            Err(CleanError::RecoveryRequired)
                        }
                    };
                }
                #[cfg(test)]
                object_stage::OwnedMutationStage::fire_before_trash_commit_hook();
                match self.safe_deleter.execute_trash_staged(&stage) {
                    Ok(location) => {
                        record_trashed(target, location.as_deref());
                        if let Err(error) = stage.finish_empty() {
                            tracing::warn!(
                                ?error,
                                "completed staged Trash left an empty stage for local cleanup"
                            );
                        }
                    }
                    Err(error) => {
                        if !matches!(stage.staged_entry_is_absent(), Ok(false)) {
                            tracing::error!(
                                "staged Trash result is indeterminate; no recovery artifact exists"
                            );
                            return Err(CleanError::RecoveryRequired);
                        }
                        match stage.undo_rename_or_retain(error) {
                            object_stage::StageAbort::Restored(error) => return Err(error),
                            object_stage::StageAbort::Retained { recovery_path, .. } => {
                                tracing::error!(recovery_path = %recovery_path.display(), "staged Trash requires recovery");
                                return Err(CleanError::RecoveryRequired);
                            }
                        }
                    }
                }
            }
            MutationOperation::PermanentDelete => {
                if exceeds_permanent_removal_bounds(target) {
                    return Err(permanent_removal_too_large());
                }
                let stage = object_stage::OwnedMutationStage::acquire(target)?;
                if let Err(error) = stage.verify() {
                    return match stage.restore_or_retain(error) {
                        object_stage::StageAbort::Restored(error) => Err(error),
                        object_stage::StageAbort::Retained { recovery_path, .. } => {
                            tracing::error!(recovery_path = %recovery_path.display(), "staged verification requires recovery");
                            Err(CleanError::RecoveryRequired)
                        }
                    };
                }
                match self.safe_deleter.commit_staged_permanent(&stage) {
                    super::safe_deleter::PermanentDeleteCommit::Complete(work) => {
                        committed_bytes = work.logical_bytes_removed;
                        if let Err(error) = stage.finish_empty() {
                            tracing::warn!(
                                ?error,
                                "completed staged deletion left an empty stage for local cleanup"
                            );
                        }
                    }
                    super::safe_deleter::PermanentDeleteCommit::Partial { error, .. } => {
                        match stage.restore_or_retain(error) {
                            object_stage::StageAbort::Restored(error) => return Err(error),
                            object_stage::StageAbort::Retained { recovery_path, .. } => {
                                tracing::error!(recovery_path = %recovery_path.display(), "staged delete requires recovery");
                                return Err(CleanError::RecoveryRequired);
                            }
                        }
                    }
                }
            }
            #[cfg(not(feature = "app-store"))]
            MutationOperation::SecureDelete => {
                Shredder::new().execute_shred(&target.path, &target.identity)?
            }
            #[cfg(feature = "app-store")]
            MutationOperation::SecureDelete => {
                return Err(CleanError::OperationNotAllowed {
                    operation: "secure delete is unavailable in the App Store edition".into(),
                });
            }
        }
        Ok(CleanupResult::completed(
            1,
            committed_bytes,
            capacity_before.and_then(|snapshot| snapshot.available_delta()),
            plan.operation.deletion_mode(),
            Vec::new(),
            start.elapsed(),
        ))
    }

    /// Execute a single secure-delete plan using a caller-configured shredder.
    /// The caller controls only overwrite passes; the authority still owns the
    /// identity, scope, operation, and final execution gate.
    #[cfg(not(feature = "app-store"))]
    pub(crate) fn execute_single_with_shredder(
        &self,
        plan: MutationPlan,
        shredder: &Shredder,
    ) -> Result<CleanupResult, CleanError> {
        self.preflight(&plan)?;
        if plan.targets.len() != 1 || plan.operation != MutationOperation::SecureDelete {
            return Err(CleanError::InvalidPlan {
                reason: "custom shred execution requires one secure-delete target".into(),
            });
        }

        let capacity_before = VolumeCapacitySnapshot::capture(plan.paths());
        let start = Instant::now();
        let target = &plan.targets[0];
        self.revalidate_target(&plan.scope, target)?;
        shredder.execute_shred(&target.path, &target.identity)?;
        Ok(CleanupResult::completed(
            1,
            target.logical_bytes,
            capacity_before.and_then(|snapshot| snapshot.available_delta()),
            DeletionMode::SecureDelete,
            Vec::new(),
            start.elapsed(),
        ))
    }

    /// Execute with a per-target observer and cooperative cancellation check.
    /// Cancellation is checked before every target, so no new mutation starts
    /// after the authority observes the signal.
    pub(crate) fn execute_with_controls<F, C>(
        &self,
        plan: MutationPlan,
        before_target: F,
        is_cancelled: C,
    ) -> Result<CleanupResult, CleanError>
    where
        F: FnMut(u64, u64, &Path),
        C: FnMut() -> bool,
    {
        let outcome = self.execute_with_outcome(plan, before_target, is_cancelled);
        match outcome.terminal {
            MutationExecutionTerminal::Completed | MutationExecutionTerminal::OrdinaryFailure => {
                Ok(outcome.result)
            }
            MutationExecutionTerminal::Cancelled { .. } => Err(CleanError::Cancelled {
                completed: outcome.result.files_deleted,
            }),
            MutationExecutionTerminal::Critical(error) => Err(error),
        }
    }

    pub(crate) fn execute_with_outcome<F, C>(
        &self,
        plan: MutationPlan,
        before_target: F,
        is_cancelled: C,
    ) -> MutationExecutionOutcome
    where
        F: FnMut(u64, u64, &Path),
        C: FnMut() -> bool,
    {
        self.execute_with_outcome_inner(plan, before_target, is_cancelled, |_| Ok(()), None)
    }

    #[cfg(test)]
    pub(crate) fn execute_with_outcome_to_fixture_trash<F, C>(
        &self,
        plan: MutationPlan,
        before_target: F,
        is_cancelled: C,
        fixture_trash: &Path,
    ) -> MutationExecutionOutcome
    where
        F: FnMut(u64, u64, &Path),
        C: FnMut() -> bool,
    {
        self.execute_with_outcome_inner(
            plan,
            before_target,
            is_cancelled,
            |_| Ok(()),
            Some(fixture_trash),
        )
    }

    /// Extra feature admission runs after progress and shared revalidation,
    /// immediately before acquiring each target. Rejection preserves receipts.
    pub(crate) fn execute_with_outcome_inner<F, C, A>(
        &self,
        plan: MutationPlan,
        mut before_target: F,
        mut is_cancelled: C,
        mut admit_target: A,
        fixture_trash: Option<&Path>,
    ) -> MutationExecutionOutcome
    where
        F: FnMut(u64, u64, &Path),
        C: FnMut() -> bool,
        A: FnMut(&Path) -> Result<(), CleanError>,
    {
        let total = plan.targets.len() as u64;
        let mode = plan.operation.deletion_mode();
        let mut target_terminals = vec![MutationTargetTerminal::NotAttempted; plan.targets.len()];
        if let Err((target_index, error)) = self.preflight_with_target(&plan) {
            if let Some(index) = target_index {
                target_terminals[index] = mutation_target_terminal(&error);
            }
            return MutationExecutionOutcome {
                result: CleanupResult::completed_from_plan(
                    total,
                    0,
                    0,
                    None,
                    mode,
                    Vec::new(),
                    Duration::ZERO,
                ),
                terminal: MutationExecutionTerminal::Critical(error),
                target_terminals,
                retained_recovery_path: None,
                failure_reason: None,
            };
        }

        let capacity_before = (plan.operation != MutationOperation::Trash)
            .then(|| VolumeCapacitySnapshot::capture(plan.paths()))
            .flatten();
        let start = Instant::now();
        let mut files_deleted = 0_u64;
        let mut bytes_freed = 0_u64;
        let mut errors = Vec::new();
        let mut terminal = MutationExecutionTerminal::Completed;
        let mut retained_recovery_path = None;
        let mut failure_reason = None;

        for (index, target) in plan.targets.iter().enumerate() {
            if is_cancelled() {
                terminal = MutationExecutionTerminal::Cancelled {
                    target_started: false,
                };
                break;
            }
            before_target(index as u64, total, &target.path);
            if is_cancelled() {
                terminal = MutationExecutionTerminal::Cancelled {
                    target_started: false,
                };
                break;
            }
            if let Err(error) = self.revalidate_target(&plan.scope, target) {
                target_terminals[index] = mutation_target_terminal(&error);
                terminal = MutationExecutionTerminal::Critical(error);
                break;
            }
            if let Err(error) = admit_target(&target.path) {
                target_terminals[index] = mutation_target_terminal(&error);
                terminal = MutationExecutionTerminal::Critical(error);
                break;
            }

            let result = match plan.operation {
                MutationOperation::Trash => {
                    let stage = match object_stage::OwnedMutationStage::acquire(target) {
                        Ok(stage) => stage,
                        Err(error) => {
                            target_terminals[index] = mutation_target_terminal(&error);
                            if is_critical_mutation_error(&error) {
                                terminal = MutationExecutionTerminal::Critical(error);
                            } else {
                                failure_reason = MutationFailureReason::from_trash_error(&error);
                                errors.push(error.to_string());
                                terminal = MutationExecutionTerminal::OrdinaryFailure;
                            }
                            break;
                        }
                    };
                    if let Err(error) = stage.verify() {
                        target_terminals[index] = mutation_target_terminal(&error);
                        if !matches!(stage.staged_entry_is_absent(), Ok(false)) {
                            retained_recovery_path = None;
                            terminal =
                                MutationExecutionTerminal::Critical(CleanError::RecoveryRequired);
                            break;
                        }
                        match stage.undo_rename_or_retain(error) {
                            object_stage::StageAbort::Restored(error) => {
                                terminal = MutationExecutionTerminal::Critical(error)
                            }
                            object_stage::StageAbort::Retained { recovery_path, .. } => {
                                retained_recovery_path = Some(recovery_path);
                                terminal = MutationExecutionTerminal::Critical(
                                    CleanError::RecoveryRequired,
                                );
                            }
                        }
                        break;
                    }
                    #[cfg(test)]
                    object_stage::OwnedMutationStage::fire_before_trash_commit_hook();
                    let trash_result = if let Some(destination) = fixture_trash {
                        let Some(name) = target.path.file_name() else {
                            target_terminals[index] = MutationTargetTerminal::OrdinaryFailure;
                            terminal =
                                MutationExecutionTerminal::Critical(CleanError::InvalidPlan {
                                    reason: "fixture Trash target has no file name".into(),
                                });
                            break;
                        };
                        let destination = destination.join(name);
                        self.safe_deleter
                            .execute_trash_staged_with(&stage, |source| {
                                rename_no_replace(source, &destination)
                            })
                            .map(|()| Some(destination))
                    } else {
                        self.safe_deleter.execute_trash_staged(&stage)
                    };
                    match trash_result {
                        Ok(location) => {
                            record_trashed(target, location.as_deref());
                            if let Err(error) = stage.finish_empty() {
                                tracing::warn!(
                                    ?error,
                                    "completed staged Trash left an empty stage for local cleanup"
                                );
                            }
                            Ok(())
                        }
                        Err(error) => {
                            if !matches!(stage.staged_entry_is_absent(), Ok(false)) {
                                retained_recovery_path = None;
                                Err(CleanError::RecoveryRequired)
                            } else {
                                match stage.undo_rename_or_retain(error) {
                                    object_stage::StageAbort::Restored(error) => Err(error),
                                    object_stage::StageAbort::Retained {
                                        recovery_path, ..
                                    } => {
                                        retained_recovery_path = Some(recovery_path);
                                        Err(CleanError::RecoveryRequired)
                                    }
                                }
                            }
                        }
                    }
                }
                MutationOperation::PermanentDelete => {
                    if exceeds_permanent_removal_bounds(target) {
                        let error = permanent_removal_too_large();
                        target_terminals[index] = mutation_target_terminal(&error);
                        terminal = MutationExecutionTerminal::Critical(error);
                        break;
                    }
                    let stage = match object_stage::OwnedMutationStage::acquire(target) {
                        Ok(stage) => stage,
                        Err(error) => {
                            target_terminals[index] = mutation_target_terminal(&error);
                            if is_critical_mutation_error(&error) {
                                terminal = MutationExecutionTerminal::Critical(error);
                            } else {
                                errors.push(format!("{}: {error}", target.path.display()));
                                terminal = MutationExecutionTerminal::OrdinaryFailure;
                            }
                            break;
                        }
                    };
                    if let Err(error) = stage.verify() {
                        target_terminals[index] = mutation_target_terminal(&error);
                        match stage.restore_or_retain(error) {
                            object_stage::StageAbort::Restored(error) => {
                                terminal = MutationExecutionTerminal::Critical(error);
                            }
                            object_stage::StageAbort::Retained { recovery_path, .. } => {
                                retained_recovery_path = Some(recovery_path);
                                terminal = MutationExecutionTerminal::Critical(
                                    CleanError::RecoveryRequired,
                                );
                            }
                        }
                        break;
                    }
                    #[cfg(test)]
                    object_stage::OwnedMutationStage::fire_after_verify_hook();
                    match self.safe_deleter.commit_staged_permanent(&stage) {
                        super::safe_deleter::PermanentDeleteCommit::Complete(work) => {
                            bytes_freed = bytes_freed.saturating_add(work.logical_bytes_removed);
                            if let Err(error) = stage.finish_empty() {
                                tracing::warn!(?error, "completed staged deletion left an empty stage for local cleanup");
                            }
                            Ok(())
                        }
                        super::safe_deleter::PermanentDeleteCommit::Partial { work, error } => {
                            bytes_freed = bytes_freed.saturating_add(work.logical_bytes_removed);
                            match stage.restore_or_retain(error) {
                                object_stage::StageAbort::Restored(error) => Err(error),
                                object_stage::StageAbort::Retained { recovery_path, .. } => {
                                    retained_recovery_path = Some(recovery_path);
                                    Err(CleanError::RecoveryRequired)
                                }
                            }
                        }
                    }
                }
                #[cfg(not(feature = "app-store"))]
                MutationOperation::SecureDelete => {
                    Shredder::new().execute_shred(&target.path, &target.identity)
                }
                #[cfg(feature = "app-store")]
                MutationOperation::SecureDelete => Err(CleanError::OperationNotAllowed {
                    operation: "secure delete is unavailable in the App Store edition".into(),
                }),
            };

            match result {
                Ok(()) => {
                    target_terminals[index] = MutationTargetTerminal::Completed;
                    files_deleted += 1;
                    if plan.operation != MutationOperation::PermanentDelete {
                        bytes_freed = bytes_freed.saturating_add(target.logical_bytes);
                    }
                }
                Err(CleanError::Cancelled { .. }) => {
                    target_terminals[index] = MutationTargetTerminal::OrdinaryFailure;
                    terminal = MutationExecutionTerminal::Cancelled {
                        target_started: true,
                    };
                    break;
                }
                Err(error) if is_critical_mutation_error(&error) => {
                    target_terminals[index] = mutation_target_terminal(&error);
                    terminal = MutationExecutionTerminal::Critical(error);
                    break;
                }
                Err(error) => {
                    target_terminals[index] = MutationTargetTerminal::OrdinaryFailure;
                    if plan.operation == MutationOperation::Trash {
                        failure_reason = MutationFailureReason::from_trash_error(&error);
                        errors.push(error.to_string());
                    } else {
                        errors.push(format!("{}: {error}", target.path.display()));
                    }
                    terminal = MutationExecutionTerminal::OrdinaryFailure;
                    break;
                }
            }
        }

        MutationExecutionOutcome {
            result: CleanupResult::completed_from_plan(
                total,
                files_deleted,
                bytes_freed,
                capacity_before.and_then(|snapshot| snapshot.available_delta()),
                mode,
                errors,
                start.elapsed(),
            ),
            terminal,
            target_terminals,
            retained_recovery_path,
            failure_reason,
        }
    }

    pub fn preflight(&self, plan: &MutationPlan) -> Result<(), CleanError> {
        self.preflight_with_target(plan).map_err(|(_, error)| error)
    }

    fn preflight_with_target(
        &self,
        plan: &MutationPlan,
    ) -> Result<(), (Option<usize>, CleanError)> {
        super::mutation_lock::refuse_if_locked().map_err(|error| (None, error))?;
        plan.scope.revalidate().map_err(|error| (None, error))?;
        for (index, target) in plan.targets.iter().enumerate() {
            self.revalidate_target(&plan.scope, target)
                .map_err(|error| (Some(index), error))?;
        }
        Ok(())
    }

    fn revalidate_target(
        &self,
        scope: &MutationScope,
        target: &ApprovedMutation,
    ) -> Result<(), CleanError> {
        scope.revalidate()?;
        self.reject_protected(&target.path)?;
        let current =
            FileIdentity::capture(&target.path).map_err(|error| CleanError::IdentityMismatch {
                path: target.path.display().to_string(),
                reason: error.to_string(),
            })?;
        if current != target.identity {
            return Err(CleanError::IdentityMismatch {
                path: target.path.display().to_string(),
                reason: "device, inode, file type, size, or modification time changed".into(),
            });
        }

        let canonical_path =
            std::fs::canonicalize(&target.path).map_err(|error| CleanError::IdentityMismatch {
                path: target.path.display().to_string(),
                reason: error.to_string(),
            })?;
        if canonical_path != target.canonical_path || !scope.contains(&canonical_path) {
            return Err(CleanError::ScopeViolation {
                path: target.path.display().to_string(),
            });
        }
        if let Some(expected_digest) = target.content_digest {
            let current_digest = hash_regular_file_no_follow(&canonical_path, &current)?;
            if current_digest != expected_digest {
                return Err(CleanError::IdentityMismatch {
                    path: target.path.display().to_string(),
                    reason: "approved file content changed".into(),
                });
            }
        }
        self.reject_protected(&canonical_path)?;
        Self::reject_user_excluded(target, &canonical_path)
    }

    /// The user's exclusions, as they are now. A target the list touches is
    /// refused, and so is every target once the list changed after approval.
    fn reject_user_excluded(target: &ApprovedMutation, canonical: &Path) -> Result<(), CleanError> {
        use super::user_exclusions::{check, ExclusionRefusal};
        match check(target.exclusions, &[&target.path, canonical]) {
            Ok(()) => Ok(()),
            Err(ExclusionRefusal::Excluded) => Err(CleanError::ProtectedPath {
                path: target.path.display().to_string(),
            }),
            Err(ExclusionRefusal::ListChanged) => Err(CleanError::NotApproved {
                path: target.path.display().to_string(),
                reason: "the exclusion list changed after review; scan again".into(),
            }),
            Err(ExclusionRefusal::Unavailable) => Err(CleanError::NotApproved {
                path: target.path.display().to_string(),
                reason: "the exclusion list couldn't be read; try again".into(),
            }),
        }
    }

    fn revalidate_move(&self, plan: &MutationMovePlan) -> Result<(), CleanError> {
        super::mutation_lock::refuse_if_locked()?;
        plan.scope.revalidate()?;
        self.revalidate_target(&plan.scope, &plan.source)?;

        let current_parent = FileIdentity::capture(&plan.destination.parent).map_err(|error| {
            CleanError::ScopeIdentityMismatch {
                path: plan.destination.parent.display().to_string(),
                reason: error.to_string(),
            }
        })?;
        if !plan
            .destination
            .parent_identity
            .same_scope_root(&current_parent)
        {
            return Err(CleanError::ScopeIdentityMismatch {
                path: plan.destination.parent.display().to_string(),
                reason: "destination parent device, inode, or type changed".into(),
            });
        }
        self.reject_protected(&plan.destination.path)?;
        if !plan.scope.contains(&plan.destination.path) {
            return Err(CleanError::ScopeViolation {
                path: plan.destination.path.display().to_string(),
            });
        }

        match (
            &plan.destination.identity,
            FileIdentity::capture(&plan.destination.path),
        ) {
            (None, Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            (None, Ok(_)) => Err(CleanError::DestinationConflict {
                path: plan.destination.path.display().to_string(),
                reason: "destination appeared after approval".into(),
            }),
            (None, Err(error)) => Err(CleanError::DestinationConflict {
                path: plan.destination.path.display().to_string(),
                reason: error.to_string(),
            }),
            (Some(expected), Ok(current)) if expected == &current => {
                let canonical = std::fs::canonicalize(&plan.destination.path).map_err(|error| {
                    CleanError::DestinationConflict {
                        path: plan.destination.path.display().to_string(),
                        reason: error.to_string(),
                    }
                })?;
                if canonical != plan.destination.path {
                    return Err(CleanError::DestinationConflict {
                        path: plan.destination.path.display().to_string(),
                        reason: "destination resolved to a different path".into(),
                    });
                }
                Ok(())
            }
            (Some(_), Ok(_)) => Err(CleanError::DestinationConflict {
                path: plan.destination.path.display().to_string(),
                reason: "destination identity changed after approval".into(),
            }),
            (Some(_), Err(error)) => Err(CleanError::DestinationConflict {
                path: plan.destination.path.display().to_string(),
                reason: error.to_string(),
            }),
        }
    }

    fn reject_protected(&self, path: &Path) -> Result<(), CleanError> {
        let is_critical_root = path == Path::new("/")
            || path == Path::new("/Library")
            || path == Path::new("/Applications")
            || crate::home_dir().is_some_and(|home| path == home);
        if is_critical_root || self.safe_deleter.is_protected(path) {
            return Err(CleanError::ProtectedPath {
                path: path.display().to_string(),
            });
        }
        Ok(())
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn path_cstring(path: &Path) -> Result<std::ffi::CString, std::io::Error> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("path contains an interior NUL: {}", path.display()),
        )
    })
}

#[cfg(target_os = "macos")]
fn rename_no_replace(source: &Path, destination: &Path) -> Result<(), std::io::Error> {
    let source = path_cstring(source)?;
    let destination = path_cstring(destination)?;
    let status =
        unsafe { libc::renamex_np(source.as_ptr(), destination.as_ptr(), libc::RENAME_EXCL) };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn rename_no_replace(source: &Path, destination: &Path) -> Result<(), std::io::Error> {
    let source = path_cstring(source)?;
    let destination = path_cstring(destination)?;
    let status = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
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

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rename_no_replace(source: &Path, destination: &Path) -> Result<(), std::io::Error> {
    if destination.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "destination already exists",
        ));
    }
    std::fs::rename(source, destination)
}

#[cfg(target_os = "macos")]
fn atomic_exchange(left: &Path, right: &Path) -> Result<(), std::io::Error> {
    let left = path_cstring(left)?;
    let right = path_cstring(right)?;
    let status = unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            left.as_ptr(),
            libc::AT_FDCWD,
            right.as_ptr(),
            libc::RENAME_SWAP,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn atomic_exchange(left: &Path, right: &Path) -> Result<(), std::io::Error> {
    let left = path_cstring(left)?;
    let right = path_cstring(right)?;
    let status = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            left.as_ptr(),
            libc::AT_FDCWD,
            right.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn atomic_exchange(_left: &Path, _right: &Path) -> Result<(), std::io::Error> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "atomic filesystem exchange is unavailable on this platform",
    ))
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecursiveCopySourceTestPoint {
    RootOpen,
    ChildStat,
    ChildOpen,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecursiveCopyDestinationTestPoint {
    Write,
    Flush,
    Sync,
}

#[cfg(test)]
type RecursiveCopyDestinationTestCallback = Box<dyn FnOnce(&std::fs::File) -> std::io::Result<()>>;

#[cfg(test)]
struct RecursiveCopyDestinationTestHook {
    point: RecursiveCopyDestinationTestPoint,
    relative: PathBuf,
    callback: RecursiveCopyDestinationTestCallback,
}

#[cfg(test)]
thread_local! {
    static RECURSIVE_COPY_DESTINATION_TEST_HOOK:
        std::cell::RefCell<Option<RecursiveCopyDestinationTestHook>> = const {
            std::cell::RefCell::new(None)
        };
}

#[cfg(test)]
pub(crate) struct RecursiveCopyDestinationTestGuard;

#[cfg(test)]
impl Drop for RecursiveCopyDestinationTestGuard {
    fn drop(&mut self) {
        RECURSIVE_COPY_DESTINATION_TEST_HOOK.with(|slot| {
            slot.borrow_mut().take();
        });
    }
}

#[cfg(test)]
pub(crate) fn install_recursive_copy_destination_test_hook(
    point: RecursiveCopyDestinationTestPoint,
    relative: PathBuf,
    callback: impl FnOnce(&std::fs::File) -> std::io::Result<()> + 'static,
) -> RecursiveCopyDestinationTestGuard {
    RECURSIVE_COPY_DESTINATION_TEST_HOOK.with(|slot| {
        let mut slot = slot.borrow_mut();
        assert!(
            slot.is_none(),
            "recursive-copy destination test hook already installed"
        );
        *slot = Some(RecursiveCopyDestinationTestHook {
            point,
            relative,
            callback: Box::new(callback),
        });
    });
    RecursiveCopyDestinationTestGuard
}

#[cfg(test)]
fn run_recursive_copy_destination_test_hook(
    point: RecursiveCopyDestinationTestPoint,
    relative: &Path,
    destination: &std::fs::File,
) -> std::io::Result<()> {
    let hook = RECURSIVE_COPY_DESTINATION_TEST_HOOK.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot
            .as_ref()
            .is_some_and(|hook| hook.point == point && hook.relative == relative)
        {
            slot.take()
        } else {
            None
        }
    });
    match hook {
        Some(hook) => (hook.callback)(destination),
        None => Ok(()),
    }
}

#[cfg(test)]
type RecursiveCopySourceTestHook =
    std::sync::Arc<dyn Fn(RecursiveCopySourceTestPoint, &Path) -> bool + Send + Sync>;

#[cfg(test)]
thread_local! {
    static RECURSIVE_COPY_SOURCE_TEST_HOOK:
        std::cell::RefCell<Option<RecursiveCopySourceTestHook>> = const {
            std::cell::RefCell::new(None)
        };
}

#[cfg(test)]
pub(crate) fn install_recursive_copy_source_test_hook(hook: RecursiveCopySourceTestHook) {
    RECURSIVE_COPY_SOURCE_TEST_HOOK.with(|slot| {
        let previous = slot.borrow_mut().replace(hook);
        assert!(
            previous.is_none(),
            "recursive-copy test hook already installed"
        );
    });
}

#[cfg(test)]
fn run_recursive_copy_source_test_hook(point: RecursiveCopySourceTestPoint, relative: &Path) {
    let hook = RECURSIVE_COPY_SOURCE_TEST_HOOK.with(|slot| slot.borrow_mut().take());
    if let Some(hook) = hook {
        if !hook(point, relative) {
            RECURSIVE_COPY_SOURCE_TEST_HOOK.with(|slot| {
                let previous = slot.borrow_mut().replace(hook);
                assert!(
                    previous.is_none(),
                    "recursive-copy test hook unexpectedly replaced"
                );
            });
        }
    }
}

#[cfg(test)]
impl TransformTreeIdentity {
    pub(crate) fn matches_at_revalidating_root_with_hooks<F, C>(
        &self,
        root: &Path,
        mut before_open: F,
        mut before_root_confirmation: C,
    ) -> Result<bool, CleanError>
    where
        F: FnMut(&Path),
        C: FnMut(),
    {
        self.matches_at_revalidating_root_with(
            root,
            &mut before_open,
            &mut before_root_confirmation,
        )
    }
}

#[cfg(test)]
impl MutationAuthority {
    fn with_protected_path(path: PathBuf) -> Self {
        let mut safe_deleter = SafeDeleter::new();
        safe_deleter.add_protected_path(path);
        Self { safe_deleter }
    }

    pub(crate) fn execute_transform_exchange_with_hook<F>(
        &self,
        plan: MutationExchangePlan,
        after_preflight: F,
    ) -> Result<MutationExchangeReceipt, CleanError>
    where
        F: FnOnce(),
    {
        self.execute_transform_exchange_inner(plan, after_preflight, || {})
    }

    pub(crate) fn execute_transform_exchange_with_hooks<F, R>(
        &self,
        plan: MutationExchangePlan,
        after_preflight: F,
        before_exchange_back: R,
    ) -> Result<MutationExchangeReceipt, CleanError>
    where
        F: FnOnce(),
        R: FnOnce(),
    {
        self.execute_transform_exchange_inner(plan, after_preflight, before_exchange_back)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_tree(root: &Path, executable: &[u8], resource: &[u8]) {
        std::fs::create_dir_all(root.join("Contents/MacOS")).unwrap();
        std::fs::create_dir_all(root.join("Contents/Resources/Nested")).unwrap();
        std::fs::write(root.join("Contents/MacOS/App"), executable).unwrap();
        std::fs::write(root.join("Contents/Resources/Nested/data.bin"), resource).unwrap();
    }

    fn execute_permanent_fixture(paths: &[(&Path, u64)]) -> MutationExecutionOutcome {
        let authority = MutationAuthority::new();
        let candidates: Vec<_> = paths
            .iter()
            .map(|(p, bytes)| MutationCandidate::new((*p).to_path_buf(), *bytes))
            .collect();
        let scope = MutationScope::confined_to(paths[0].0.parent().unwrap()).unwrap();
        let preview = authority
            .capture_preview(&candidates, &[MutationOperation::PermanentDelete], scope)
            .unwrap();
        let selected: Vec<_> = paths.iter().map(|(p, _)| (*p).to_path_buf()).collect();
        let plan = authority
            .approve_preview(&preview, &selected, MutationOperation::PermanentDelete)
            .unwrap();
        authority.execute_with_outcome(plan, |_, _, _| {}, || false)
    }

    #[cfg(unix)]
    fn execute_trash_fixture(path: &Path, fixture: &Path) -> MutationExecutionOutcome {
        let authority = MutationAuthority::new();
        let candidate =
            MutationCandidate::new(path.to_path_buf(), std::fs::metadata(path).unwrap().len());
        let scope = MutationScope::confined_to(path.parent().unwrap()).unwrap();
        let preview = authority
            .capture_preview(&[candidate], &[MutationOperation::Trash], scope)
            .unwrap();
        let plan = authority
            .approve_preview(&preview, &[path.to_path_buf()], MutationOperation::Trash)
            .unwrap();
        authority.execute_with_outcome_to_fixture_trash(plan, |_, _, _| {}, || false, fixture)
    }

    #[cfg(unix)]
    #[test]
    fn mutation_outcome_marks_completed_failed_and_not_attempted_targets() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = temp.path().join("fixture-trash");
        std::fs::create_dir(&fixture).unwrap();
        let paths: Vec<_> = (0..3)
            .map(|index| {
                let path = temp.path().join(format!("target-{index}.txt"));
                std::fs::write(&path, format!("target-{index}")).unwrap();
                path
            })
            .collect();
        std::fs::write(fixture.join("target-1.txt"), b"occupied").unwrap();
        let authority = MutationAuthority::new();
        let candidates: Vec<_> = paths
            .iter()
            .map(|path| MutationCandidate::new(path.clone(), 8))
            .collect();
        let preview = authority
            .capture_preview(
                &candidates,
                &[MutationOperation::Trash],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let plan = authority
            .approve_preview(&preview, &paths, MutationOperation::Trash)
            .unwrap();

        let outcome =
            authority.execute_with_outcome_to_fixture_trash(plan, |_, _, _| {}, || false, &fixture);

        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::OrdinaryFailure
        ));
        assert_eq!(
            outcome.target_terminals,
            vec![
                MutationTargetTerminal::Completed,
                MutationTargetTerminal::OrdinaryFailure,
                MutationTargetTerminal::NotAttempted,
            ]
        );
        assert!(!paths[0].exists());
        assert!(paths[1].exists());
        assert!(paths[2].exists());
    }

    #[cfg(unix)]
    fn execute_single_trash_fixture(path: &Path) -> Result<CleanupResult, CleanError> {
        let authority = MutationAuthority::new();
        let candidate =
            MutationCandidate::new(path.to_path_buf(), std::fs::metadata(path).unwrap().len());
        let scope = MutationScope::confined_to(path.parent().unwrap()).unwrap();
        let preview = authority
            .capture_preview(&[candidate], &[MutationOperation::Trash], scope)
            .unwrap();
        let plan = authority
            .approve_preview(&preview, &[path.to_path_buf()], MutationOperation::Trash)
            .unwrap();
        authority.execute_single(plan)
    }

    #[cfg(unix)]
    fn assert_redacted_trash_message(message: &str, root: &Path, original: &Path, fixture: &Path) {
        assert!(message.contains("recoverable Trash operation failed"));
        for forbidden in [
            root.to_string_lossy().as_ref(),
            original.to_string_lossy().as_ref(),
            "target",
            ".emerald-stage-",
            fixture.to_string_lossy().as_ref(),
        ] {
            assert!(
                !message.contains(forbidden),
                "message leaked {forbidden}: {message}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn trash_executor_path_error_is_redacted_in_outcome_and_rollback_restores() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let fixture = temp.path().join("fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        let root = temp.path().to_path_buf();
        let fixture_for_error = fixture.clone();
        crate::cleaner::safe_deleter::install_trash_executor_hook(move |source| {
            Err(format!("source={source:?} fixture={fixture_for_error:?}"))
        });
        let outcome = execute_trash_fixture(&path, &fixture);
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::OrdinaryFailure
        ));
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(outcome.result.logical_bytes_removed, 0);
        assert_eq!(outcome.result.bytes_ready_to_reclaim, 0);
        assert!(outcome.retained_recovery_path.is_none());
        for error in &outcome.result.errors {
            assert_redacted_trash_message(error, &root, &path, &fixture);
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"approved");
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_space_single_failure_restores_identity() {
        trash_executor_enospc_restores_original_identity_without_artifacts();
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_space_batch_preserves_partition_and_identity() {
        trash_batch_enospc_stops_after_first_success_and_preserves_remaining_identity();
    }

    #[cfg(unix)]
    #[test]
    fn cleanup_space_typed_io_preserves_cause_but_message_does_not() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let fixture = temp.path().join("fixture-trash");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        crate::cleaner::safe_deleter::install_trash_executor_hook(|_| {
            Err("ENOSPC: No space left on device".into())
        });
        assert_eq!(execute_trash_fixture(&path, &fixture).failure_reason, None);
        crate::cleaner::safe_deleter::install_typed_trash_executor_hook(|_| {
            Err(CleanError::io(
                std::io::Error::from_raw_os_error(libc::ENOSPC),
                "staging",
            ))
        });
        let outcome = execute_trash_fixture(&path, &fixture);
        assert_eq!(
            outcome.failure_reason,
            Some(MutationFailureReason::InsufficientSpace)
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"approved");
    }

    #[cfg(unix)]
    #[test]
    fn trash_executor_enospc_restores_original_identity_without_artifacts() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target.txt");
        let fixture = temp.path().join("fixture-trash");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"literal approved bytes").unwrap();
        let before = std::fs::metadata(&path).unwrap();
        crate::cleaner::safe_deleter::install_typed_trash_executor_hook(|_| {
            Err(CleanError::TrashInsufficientSpace)
        });

        let outcome = execute_trash_fixture(&path, &fixture);

        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(
            outcome.failure_reason,
            Some(MutationFailureReason::InsufficientSpace)
        );
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::OrdinaryFailure
        ));
        assert_eq!(
            outcome.target_terminals,
            vec![MutationTargetTerminal::OrdinaryFailure]
        );
        assert_eq!(outcome.result.planned_files, 1);
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(
            (
                outcome.result.logical_bytes_removed,
                outcome.result.bytes_ready_to_reclaim,
            ),
            (0, 0)
        );
        assert_eq!(outcome.result.errors.len(), 1);
        assert!(outcome.retained_recovery_path.is_none());
        assert_eq!(std::fs::read(&path).unwrap(), b"literal approved bytes");
        assert_eq!((after.dev(), after.ino()), (before.dev(), before.ino()));
        assert!(fixture.read_dir().unwrap().next().is_none());
        assert!(!temp
            .path()
            .read_dir()
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".emerald-stage-")
            }));
    }

    #[cfg(unix)]
    #[test]
    fn trash_batch_enospc_stops_after_first_success_and_preserves_remaining_identity() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let temp = tempfile::tempdir().unwrap();
        let fixture = temp.path().join("fixture-trash");
        std::fs::create_dir(&fixture).unwrap();
        let paths = ["first.txt", "second.txt", "third.txt"].map(|name| temp.path().join(name));
        let bytes: [&[u8]; 3] = [b"first literal", b"second literal", b"third literal"];
        for (path, contents) in paths.iter().zip(bytes) {
            std::fs::write(path, contents).unwrap();
        }
        let remaining_identity = paths[1..]
            .iter()
            .map(|path| {
                let metadata = std::fs::metadata(path).unwrap();
                (metadata.dev(), metadata.ino())
            })
            .collect::<Vec<_>>();
        let dispatches = Arc::new(AtomicUsize::new(0));
        let authority = MutationAuthority::new();
        let candidates = paths
            .iter()
            .zip(bytes)
            .map(|(path, contents)| MutationCandidate::new(path.clone(), contents.len() as u64))
            .collect::<Vec<_>>();
        let preview = authority
            .capture_preview(
                &candidates,
                &[MutationOperation::Trash],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let plan = authority
            .approve_preview(&preview, &paths, MutationOperation::Trash)
            .unwrap();

        let callback_dispatches = Arc::clone(&dispatches);
        let outcome = authority.execute_with_outcome_to_fixture_trash(
            plan,
            move |index, _, _| {
                callback_dispatches.fetch_add(1, Ordering::SeqCst);
                match index {
                    0 => {}
                    1 => crate::cleaner::safe_deleter::install_typed_trash_executor_hook(|_| {
                        Err(CleanError::TrashInsufficientSpace)
                    }),
                    _ => panic!("third target must not be dispatched after ENOSPC"),
                }
            },
            || false,
            &fixture,
        );

        assert!(
            matches!(outcome.terminal, MutationExecutionTerminal::OrdinaryFailure),
            "unexpected terminal: {:?}",
            outcome.terminal
        );
        assert_eq!(
            outcome.target_terminals,
            vec![
                MutationTargetTerminal::Completed,
                MutationTargetTerminal::OrdinaryFailure,
                MutationTargetTerminal::NotAttempted,
            ]
        );
        assert_eq!(dispatches.load(Ordering::SeqCst), 2);
        assert_eq!(
            outcome.failure_reason,
            Some(MutationFailureReason::InsufficientSpace)
        );
        assert_eq!(outcome.result.files_deleted, 1);
        assert_eq!(
            std::fs::read(fixture.join("first.txt")).unwrap(),
            b"first literal"
        );
        assert_eq!(fixture.read_dir().unwrap().count(), 1);
        assert!(!paths[0].exists());
        for (index, path) in paths[1..].iter().enumerate() {
            let metadata = std::fs::metadata(path).unwrap();
            assert_eq!(std::fs::read(path).unwrap(), bytes[index + 1]);
            assert_eq!((metadata.dev(), metadata.ino()), remaining_identity[index]);
        }
        assert!(outcome.retained_recovery_path.is_none());
        assert!(!temp
            .path()
            .read_dir()
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".emerald-stage-")
            }));
    }

    #[cfg(unix)]
    #[test]
    fn trash_acquire_erofs_returns_typed_ordinary_failure_before_mutation() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let fixture = temp.path().join("fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        object_stage::install_forced_failure(object_stage::ForcedStageFailure::Erofs);

        let outcome = execute_trash_fixture(&path, &fixture);

        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::OrdinaryFailure
        ));
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(outcome.result.logical_bytes_removed, 0);
        assert_eq!(outcome.result.errors.len(), 1);
        assert!(!outcome.result.errors[0].contains(path.to_string_lossy().as_ref()));
        assert_eq!(std::fs::read(&path).unwrap(), b"approved");
        assert!(fixture.read_dir().unwrap().next().is_none());
        assert!(outcome.retained_recovery_path.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn trash_revalidation_identity_failure_remains_critical() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let moved = temp.path().join("approved-aside");
        let fixture = temp.path().join("fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        let authority = MutationAuthority::new();
        let preview = authority
            .capture_preview(
                &[MutationCandidate::new(path.clone(), 8)],
                &[MutationOperation::Trash],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let plan = authority
            .approve_preview(
                &preview,
                std::slice::from_ref(&path),
                MutationOperation::Trash,
            )
            .unwrap();

        let outcome = authority.execute_with_outcome_to_fixture_trash(
            plan,
            |_, _, target| {
                std::fs::rename(target, &moved).unwrap();
                std::fs::write(target, b"replacement").unwrap();
            },
            || false,
            &fixture,
        );

        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Critical(CleanError::IdentityMismatch { .. })
        ));
        assert!(outcome.result.errors.is_empty());
        assert_eq!(std::fs::read(&moved).unwrap(), b"approved");
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        assert!(fixture.read_dir().unwrap().next().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn execute_single_trash_path_error_is_redacted_and_restores() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let fixture = temp.path().join("fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        let root = temp.path().to_path_buf();
        let fixture_for_error = fixture.clone();
        crate::cleaner::safe_deleter::install_trash_executor_hook(move |source| {
            Err(format!("source={source:?} fixture={fixture_for_error:?}"))
        });
        let error = execute_single_trash_fixture(&path).unwrap_err();
        let message = format!("{error:?} {error}");
        assert_redacted_trash_message(&message, &root, &path, &fixture);
        assert_eq!(std::fs::read(&path).unwrap(), b"approved");
    }

    #[cfg(unix)]
    #[test]
    fn trash_success_with_present_stage_is_redacted_and_restores() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let fixture = temp.path().join("fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        crate::cleaner::safe_deleter::install_trash_executor_hook(|_| Ok(()));
        let error = execute_single_trash_fixture(&path).unwrap_err();
        let message = format!("{error:?} {error}");
        assert_redacted_trash_message(&message, temp.path(), &path, &fixture);
        assert_eq!(std::fs::read(&path).unwrap(), b"approved");
    }

    #[cfg(unix)]
    #[test]
    fn final_trash_swap_never_trashes_or_deletes_the_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let fixture = temp.path().join("fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        let parent = temp.path().to_path_buf();
        let hook_parent = parent.clone();
        object_stage::install_test_hook(
            object_stage::ObjectStageTestPoint::BeforeTrashCommit,
            move || {
                let staged = stage_for(&hook_parent, "target");
                std::fs::rename(&staged, hook_parent.join("approved-aside")).unwrap();
                std::fs::write(&staged, b"replacement").unwrap();
            },
        );
        let outcome = execute_trash_fixture(&path, &fixture);
        assert_eq!(outcome.result.files_deleted, 0);
        assert!(fixture.read_dir().unwrap().next().is_none());
        assert_eq!(
            std::fs::read(parent.join("approved-aside")).unwrap(),
            b"approved"
        );
        assert_eq!(
            std::fs::read(stage_for(&parent, "target")).unwrap(),
            b"replacement"
        );
    }

    #[cfg(unix)]
    #[test]
    fn trash_failure_restores_verified_stage_to_original_name() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let fixture = temp.path().join("fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        std::fs::write(fixture.join("target"), b"occupant").unwrap();
        let outcome = execute_trash_fixture(&path, &fixture);
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(std::fs::read(&path).unwrap(), b"approved");
        assert_eq!(std::fs::read(fixture.join("target")).unwrap(), b"occupant");
    }

    #[cfg(unix)]
    #[test]
    fn trash_failure_with_rollback_collision_retains_both_objects() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let fixture = temp.path().join("fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        std::fs::write(fixture.join("target"), b"occupant").unwrap();
        let parent = temp.path().to_path_buf();
        object_stage::install_test_hook(
            object_stage::ObjectStageTestPoint::BeforeTrashCommit,
            move || {
                std::fs::write(parent.join("target"), b"replacement").unwrap();
            },
        );
        let outcome = execute_trash_fixture(&path, &fixture);
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        assert!(outcome.retained_recovery_path.is_some());
        assert_eq!(
            std::fs::read(outcome.retained_recovery_path.unwrap()).unwrap(),
            b"approved"
        );
    }

    #[cfg(unix)]
    #[test]
    fn trash_absent_after_error_is_indeterminate_and_never_claims_success() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let fixture = temp.path().join("fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        crate::cleaner::safe_deleter::install_trash_executor_hook(|source| {
            std::fs::remove_file(source).unwrap();
            Err("executor lost target after dispatch".into())
        });
        let outcome = execute_trash_fixture(&path, &fixture);
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(outcome.result.bytes_ready_to_reclaim, 0);
        assert!(outcome.retained_recovery_path.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn fixture_trash_receives_only_the_verified_staged_object() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("target");
        let fixture = temp.path().join("fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(&path, b"approved").unwrap();
        let expected_source_parent = temp.path().to_path_buf();
        let expected_original = path.clone();
        let destination = fixture.join("target");
        crate::cleaner::safe_deleter::install_trash_executor_hook(move |source| {
            assert_ne!(source, expected_original);
            assert!(source
                .parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".emerald-stage-"));
            assert_eq!(source.file_name().unwrap(), "target");
            assert_eq!(
                std::fs::canonicalize(source.parent().unwrap().parent().unwrap()).unwrap(),
                std::fs::canonicalize(expected_source_parent).unwrap()
            );
            std::fs::rename(source, destination).map_err(|error| error.to_string())
        });
        let outcome = execute_trash_fixture(&path, &fixture);
        assert_eq!(outcome.result.files_deleted, 1);
        assert_eq!(std::fs::read(fixture.join("target")).unwrap(), b"approved");
        assert_eq!(fixture.read_dir().unwrap().count(), 1);
        assert!(!path.exists());
    }

    #[cfg(unix)]
    fn stage_for(parent: &Path, basename: &str) -> PathBuf {
        std::fs::read_dir(parent)
            .unwrap()
            .find_map(|entry| {
                let path = entry.unwrap().path();
                (path
                    .file_name()?
                    .to_string_lossy()
                    .starts_with(".emerald-stage-")
                    && path.join(basename).exists())
                .then_some(path.join(basename))
            })
            .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn final_file_swap_never_deletes_the_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file");
        std::fs::write(&path, b"x").unwrap();
        let parent = temp.path().to_path_buf();
        let assertion_parent = parent.clone();
        object_stage::install_test_hook(
            object_stage::ObjectStageTestPoint::AfterVerify,
            move || {
                let staged = stage_for(&parent, "file");
                std::fs::rename(&staged, parent.join("replacement")).unwrap();
                std::fs::write(&staged, b"replacement").unwrap();
            },
        );
        let outcome = execute_permanent_fixture(&[(&path, 1)]);
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Critical(CleanError::RecoveryRequired)
        ));
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(outcome.result.logical_bytes_removed, 0);
        assert!(outcome.retained_recovery_path.is_some());
        assert!(
            !path.exists(),
            "original pathname must remain absent after staging"
        );
        assert_eq!(
            std::fs::read(assertion_parent.join("replacement")).unwrap(),
            b"x"
        );
        let retained = outcome.retained_recovery_path.unwrap();
        assert_eq!(std::fs::read(retained).unwrap(), b"replacement");
    }

    #[cfg(unix)]
    #[test]
    fn final_file_swap_at_root_unlink_never_deletes_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file");
        std::fs::write(&path, b"approved").unwrap();
        let parent = temp.path().to_path_buf();
        let hook_parent = parent.clone();
        object_stage::install_test_hook(
            object_stage::ObjectStageTestPoint::AfterVerify,
            move || {
                let staged = stage_for(&hook_parent, "file");
                super::super::safe_deleter::install_staged_delete_hook(
                    super::super::safe_deleter::StagedDeleteTestPoint::BeforeRootUnlink,
                    move || {
                        std::fs::rename(&staged, hook_parent.join("approved-aside")).unwrap();
                        std::fs::write(&staged, b"replacement").unwrap();
                    },
                );
            },
        );
        let outcome = execute_permanent_fixture(&[(&path, 8)]);
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(outcome.result.logical_bytes_removed, 0);
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Critical(CleanError::RecoveryRequired)
        ));
        assert_eq!(
            std::fs::read(parent.join("approved-aside")).unwrap(),
            b"approved"
        );
        assert!(!path.exists());
        let retained = outcome.retained_recovery_path.unwrap();
        assert_eq!(std::fs::read(retained).unwrap(), b"replacement");
    }

    #[cfg(unix)]
    #[test]
    fn staged_child_replacement_aborts_before_recursive_commit() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("dir");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("child"), b"x").unwrap();
        let parent = temp.path().to_path_buf();
        let hook_parent = parent.clone();
        object_stage::install_test_hook(
            object_stage::ObjectStageTestPoint::AfterVerify,
            move || {
                let staged_child = stage_for(&hook_parent, "dir").join("child");
                std::fs::rename(&staged_child, hook_parent.join("approved-child")).unwrap();
                std::fs::write(&staged_child, b"replacement").unwrap();
            },
        );
        let outcome = execute_permanent_fixture(&[(&path, 1)]);
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Critical(CleanError::RecoveryRequired)
        ));
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(outcome.result.logical_bytes_removed, 0);
        assert!(outcome.retained_recovery_path.is_some());
        assert!(!path.exists());
        assert_eq!(std::fs::read(parent.join("approved-child")).unwrap(), b"x");
        assert_eq!(
            std::fs::read(outcome.retained_recovery_path.unwrap().join("child")).unwrap(),
            b"replacement"
        );
    }

    #[cfg(unix)]
    #[test]
    fn staged_late_entry_aborts_before_recursive_commit() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("dir");
        std::fs::create_dir(&path).unwrap();
        let parent = temp.path().to_path_buf();
        object_stage::install_test_hook(
            object_stage::ObjectStageTestPoint::AfterVerify,
            move || {
                std::fs::write(stage_for(&parent, "dir").join("late"), b"late").unwrap();
            },
        );
        let outcome = execute_permanent_fixture(&[(&path, 0)]);
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Critical(CleanError::RecoveryRequired)
        ));
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(outcome.result.logical_bytes_removed, 0);
        assert!(outcome.retained_recovery_path.is_some());
        let retained = outcome.retained_recovery_path.unwrap();
        assert_eq!(std::fs::read(retained.join("late")).unwrap(), b"late");
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_after_verified_stage_completes_current_target_only() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("a");
        let b = temp.path().join("b");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let authority = MutationAuthority::new();
        let candidates = vec![
            MutationCandidate::new(a.clone(), 1),
            MutationCandidate::new(b.clone(), 1),
        ];
        let preview = authority
            .capture_preview(
                &candidates,
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let plan = authority
            .approve_preview(
                &preview,
                &[a.clone(), b.clone()],
                MutationOperation::PermanentDelete,
            )
            .unwrap();
        let verified = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let verified_hook = verified.clone();
        object_stage::install_test_hook(
            object_stage::ObjectStageTestPoint::AfterVerify,
            move || {
                verified_hook.store(true, std::sync::atomic::Ordering::SeqCst);
            },
        );
        let cancellation_seen_at_root =
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancellation_seen = cancellation_seen_at_root.clone();
        let cancellation_flag = verified.clone();
        super::super::safe_deleter::install_staged_delete_hook(
            super::super::safe_deleter::StagedDeleteTestPoint::BeforeRootUnlink,
            move || {
                cancellation_seen.store(
                    cancellation_flag.load(std::sync::atomic::Ordering::SeqCst),
                    std::sync::atomic::Ordering::SeqCst,
                );
            },
        );
        let mut checks = 0;
        let outcome = authority.execute_with_outcome(
            plan,
            |_, _, _| {},
            || {
                checks += 1;
                checks > 1 && verified.load(std::sync::atomic::Ordering::SeqCst)
            },
        );
        assert_eq!(outcome.result.files_deleted, 1);
        assert_eq!(outcome.result.logical_bytes_removed, 1);
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Cancelled {
                target_started: false
            }
        ));
        assert!(!a.exists());
        assert!(b.exists());
        assert!(cancellation_seen_at_root.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[cfg(unix)]
    #[test]
    fn recursive_io_failure_reports_partial_work_and_retains_recovery() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("dir");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("a"), b"a").unwrap();
        std::fs::write(path.join("b"), b"b").unwrap();
        super::super::safe_deleter::inject_staged_io_failure_after_first_unlink();
        let outcome = execute_permanent_fixture(&[(&path, 3)]);
        assert!(super::super::safe_deleter::staged_io_failure_fired());
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(outcome.result.logical_bytes_removed, 1);
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Critical(CleanError::RecoveryRequired)
        ));
        let retained = outcome.retained_recovery_path.unwrap();
        let survivors: Vec<_> = std::fs::read_dir(&retained)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(survivors.len(), 1);
        let survivor = std::fs::read(&survivors[0]).unwrap();
        assert!(survivor == b"a" || survivor == b"b");
    }

    #[cfg(unix)]
    #[test]
    fn finish_empty_failure_does_not_change_successful_delete() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file");
        std::fs::write(&path, b"x").unwrap();
        let authority = MutationAuthority::new();
        let candidate = MutationCandidate::new(path.clone(), 1);
        let preview = authority
            .capture_preview(
                &[candidate],
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let plan = authority
            .approve_preview(
                &preview,
                std::slice::from_ref(&path),
                MutationOperation::PermanentDelete,
            )
            .unwrap();
        object_stage::inject_finish_empty_failure();
        let outcome = authority.execute_with_outcome(plan, |_, _, _| {}, || false);
        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Completed
        ));
        assert_eq!(outcome.result.files_deleted, 1);
        assert_eq!(outcome.result.logical_bytes_removed, 1);
        assert!(outcome.retained_recovery_path.is_none());
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn recursive_copy_destination_not_found_remains_ordinary_io() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let destination = temp.path().join("destination");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("payload"), b"captured").unwrap();
        std::fs::create_dir(&destination).unwrap();
        let approved = TransformTreeIdentity::capture_without_links(&source).unwrap();
        let destination = std::fs::File::open(&destination).unwrap();
        let stage = temp.path().join("destination/stage");
        install_recursive_copy_source_test_hook(std::sync::Arc::new(move |point, relative| {
            if point != RecursiveCopySourceTestPoint::ChildStat {
                return false;
            }
            assert_eq!(relative, Path::new("payload"));
            std::fs::remove_dir(&stage).unwrap();
            true
        }));

        let error = match copy_tree_no_follow_at(
            &source,
            destination.as_raw_fd(),
            OsStr::new("stage"),
            OsStr::new("installed"),
            &approved,
            &mut || false,
        ) {
            Ok(_) => panic!("destination-side NotFound unexpectedly copied the tree"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            CleanError::Io { ref source, .. }
                if source.kind() == std::io::ErrorKind::NotFound
        ));
        assert!(source.exists());
    }

    #[test]
    fn controlled_execution_retains_completed_targets_when_later_cancelled() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("a");
        let second = temp.path().join("b");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();
        let authority = MutationAuthority::new();
        let preview = authority
            .capture_preview(
                &[
                    MutationCandidate::new(first.clone(), 5),
                    MutationCandidate::new(second.clone(), 6),
                ],
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let plan = authority
            .approve_preview(
                &preview,
                &[first.clone(), second.clone()],
                MutationOperation::PermanentDelete,
            )
            .unwrap();
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_during_first = cancelled.clone();
        object_stage::install_test_hook(
            object_stage::ObjectStageTestPoint::AfterVerify,
            move || {
                cancel_during_first.store(true, std::sync::atomic::Ordering::SeqCst);
            },
        );

        let outcome = authority.execute_with_outcome(
            plan,
            |_, _, _| {},
            || cancelled.load(std::sync::atomic::Ordering::SeqCst),
        );

        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Cancelled {
                target_started: false
            }
        ));
        assert_eq!(outcome.result.files_deleted, 1);
        assert_eq!(outcome.result.logical_bytes_removed, 5);
        assert!(!first.exists());
        assert!(second.exists());
    }

    #[cfg(unix)]
    #[test]
    fn controlled_execution_observes_cancellation_after_before_target_callback() {
        let temp = tempfile::tempdir().unwrap();
        let fixture_trash = temp.path().join("fixture-trash");
        std::fs::create_dir(&fixture_trash).unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();
        let authority = MutationAuthority::new();
        let preview = authority
            .capture_preview(
                &[
                    MutationCandidate::new(first.clone(), 5),
                    MutationCandidate::new(second.clone(), 6),
                ],
                &[MutationOperation::Trash],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let plan = authority
            .approve_preview(
                &preview,
                &[first.clone(), second.clone()],
                MutationOperation::Trash,
            )
            .unwrap();
        let cancelled = std::cell::Cell::new(false);

        let outcome = authority.execute_with_outcome_to_fixture_trash(
            plan,
            |_, _, _| cancelled.set(true),
            || cancelled.get(),
            &fixture_trash,
        );

        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::Cancelled {
                target_started: false
            }
        ));
        assert_eq!(outcome.result.files_deleted, 0);
        assert_eq!(
            outcome.target_terminals,
            vec![
                MutationTargetTerminal::NotAttempted,
                MutationTargetTerminal::NotAttempted,
            ]
        );
        assert_eq!(std::fs::read(&first).unwrap(), b"first");
        assert_eq!(std::fs::read(&second).unwrap(), b"second");
        assert!(std::fs::read_dir(fixture_trash).unwrap().next().is_none());
    }

    #[test]
    fn controlled_execution_retains_completed_targets_before_ordinary_failure() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let denied_parent = temp.path().join("z-denied");
        std::fs::create_dir(&denied_parent).unwrap();
        let first = temp.path().join("a-first");
        let second = denied_parent.join("second");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();
        let authority = MutationAuthority::new();
        let preview = authority
            .capture_preview(
                &[
                    MutationCandidate::new(first.clone(), 5),
                    MutationCandidate::new(second.clone(), 6),
                ],
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let plan = authority
            .approve_preview(
                &preview,
                &[first.clone(), second.clone()],
                MutationOperation::PermanentDelete,
            )
            .unwrap();
        std::fs::set_permissions(&denied_parent, std::fs::Permissions::from_mode(0o500)).unwrap();

        let outcome = authority.execute_with_outcome(plan, |_, _, _| {}, || false);
        std::fs::set_permissions(&denied_parent, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert!(matches!(
            outcome.terminal,
            MutationExecutionTerminal::OrdinaryFailure
        ));
        assert_eq!(outcome.result.files_deleted, 1);
        assert_eq!(outcome.result.logical_bytes_removed, 5);
        assert_eq!(outcome.result.errors.len(), 1);
        assert!(!first.exists());
        assert!(second.exists());
    }

    #[test]
    fn matching_preview_reports_non_not_found_metadata_error_as_io() {
        let temp = tempfile::tempdir().unwrap();
        let expected_path = temp.path().join("expected");
        std::fs::write(&expected_path, b"same").unwrap();
        let expected = FileIdentity::capture(&expected_path).unwrap();
        let too_long = temp.path().join("x".repeat(10_000));

        let error = MutationAuthority::new()
            .capture_preview_matching(
                &[MutationCandidateSnapshot::capture(
                    MutationCandidate::new(too_long, 4),
                    expected,
                )
                .unwrap()],
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap_err();

        assert!(matches!(error, CleanError::Io { .. }));
    }

    #[test]
    fn matching_preview_checks_scope_before_identity_mismatch() {
        let temp = tempfile::tempdir().unwrap();
        let approved_root = temp.path().join("approved");
        std::fs::create_dir(&approved_root).unwrap();
        let expected_path = approved_root.join("expected");
        let outside = temp.path().join("outside");
        std::fs::write(&expected_path, b"same").unwrap();
        std::fs::write(&outside, b"swap").unwrap();
        let expected = FileIdentity::capture(&expected_path).unwrap();

        let error =
            MutationAuthority::new()
                .capture_preview_matching(
                    &[MutationCandidateSnapshot::capture(
                        MutationCandidate::new(outside, 4),
                        expected,
                    )
                    .unwrap()],
                    &[MutationOperation::PermanentDelete],
                    MutationScope::confined_to(&approved_root).unwrap(),
                )
                .unwrap_err();

        assert!(matches!(error, CleanError::ScopeViolation { .. }));
    }

    #[test]
    fn matching_preview_checks_canonical_protection_before_identity_mismatch() {
        let temp = tempfile::tempdir().unwrap();
        let protected_root = temp.path().join("protected");
        let lexical_parent = temp.path().join("ordinary");
        std::fs::create_dir(&protected_root).unwrap();
        std::fs::create_dir(&lexical_parent).unwrap();
        let protected_target = protected_root.join("target");
        let expected_path = temp.path().join("expected");
        std::fs::write(&protected_target, b"swap").unwrap();
        std::fs::write(&expected_path, b"same").unwrap();
        let expected = FileIdentity::capture(&expected_path).unwrap();
        let lexical_target = lexical_parent.join("../protected/target");
        let protected_root = std::fs::canonicalize(protected_root).unwrap();

        let error = MutationAuthority::with_protected_path(protected_root)
            .capture_preview_matching(
                &[MutationCandidateSnapshot::capture(
                    MutationCandidate::new(lexical_target, 4),
                    expected,
                )
                .unwrap()],
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap_err();

        assert!(
            matches!(error, CleanError::ProtectedPath { .. }),
            "unexpected error: {error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn matching_preview_rejects_symlink_replacement_before_identity_shrink() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let candidate = temp.path().join("candidate");
        let displaced = temp.path().join("displaced");
        let redirect = temp.path().join("redirect");
        std::fs::write(&candidate, b"same").unwrap();
        std::fs::write(&redirect, b"swap").unwrap();
        let expected = FileIdentity::capture(&candidate).unwrap();
        std::fs::rename(&candidate, displaced).unwrap();
        symlink(&redirect, &candidate).unwrap();

        let error = MutationAuthority::new()
            .capture_preview_matching(
                &[MutationCandidateSnapshot::capture(
                    MutationCandidate::new(candidate, 4),
                    expected,
                )
                .unwrap()],
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap_err();

        assert!(matches!(error, CleanError::UnsupportedTarget { .. }));
    }

    #[test]
    fn matching_preview_treats_disappearance_as_identity_mismatch() {
        let temp = tempfile::tempdir().unwrap();
        let candidate = temp.path().join("candidate");
        std::fs::write(&candidate, b"same").unwrap();
        let expected = FileIdentity::capture(&candidate).unwrap();
        std::fs::remove_file(&candidate).unwrap();

        let error = MutationAuthority::new()
            .capture_preview_matching(
                &[MutationCandidateSnapshot::capture(
                    MutationCandidate::new(candidate, 4),
                    expected,
                )
                .unwrap()],
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap_err();

        assert!(matches!(error, CleanError::IdentityMismatch { .. }));
    }

    #[cfg(unix)]
    #[test]
    fn transform_tree_capture_rejects_file_and_directory_symlink_races() {
        use std::os::unix::fs::symlink;

        for raced_name in ["payload", "Nested"] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("App.app");
            let outside = temp.path().join("outside");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::write(outside.join("untouched"), b"outside").unwrap();
            let raced = root.join(raced_name);
            if raced_name == "payload" {
                std::fs::write(&raced, b"inside").unwrap();
            } else {
                std::fs::create_dir_all(&raced).unwrap();
                std::fs::write(raced.join("inside"), b"inside").unwrap();
            }
            let mut raced_once = false;

            let result = TransformTreeIdentity::capture_with_hook(
                &root,
                TransformCaptureLimits::default(),
                |event, relative| {
                    if !raced_once
                        && matches!(event, TransformCaptureEvent::BeforeOpen)
                        && relative == Path::new(raced_name)
                    {
                        raced_once = true;
                        if raced.is_dir() {
                            std::fs::remove_dir_all(&raced).unwrap();
                        } else {
                            std::fs::remove_file(&raced).unwrap();
                        }
                        symlink(&outside, &raced).unwrap();
                    }
                },
            );

            assert!(
                result.is_err(),
                "{raced_name} symlink race must fail closed"
            );
            assert_eq!(
                std::fs::read(outside.join("untouched")).unwrap(),
                b"outside"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn transform_tree_capture_rejects_symlink_root_without_following_it() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let outside = temp.path().join("outside.app");
        let linked = temp.path().join("Linked.app");
        write_tree(&outside, b"outside-executable", b"outside-resource");
        symlink(&outside, &linked).unwrap();

        assert!(TransformTreeIdentity::capture(&linked).is_err());
        assert_eq!(
            std::fs::read(outside.join("Contents/MacOS/App")).unwrap(),
            b"outside-executable"
        );
    }

    #[cfg(unix)]
    #[test]
    fn transform_tree_capture_rejects_fifo_root_promptly_without_a_writer() {
        let temp = tempfile::tempdir().unwrap();
        let fifo_path = temp.path().join("blocked-root");
        let fifo = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);

        // No writer ever comes, so a capture that waited for one would never return.
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(TransformTreeIdentity::capture(&fifo_path).is_err());
        });
        assert!(received
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("FIFO rejection must not wait for a writer"));
    }

    #[cfg(unix)]
    #[test]
    fn transform_tree_capture_rejects_child_raced_to_fifo_without_blocking() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("App.app");
        let child = root.join("payload");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&child, b"regular-before-stat").unwrap();
        let mut raced = false;

        // No writer ever comes, so a capture that waited for one would never return.
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = TransformTreeIdentity::capture_with_hook(
                &root,
                TransformCaptureLimits::default(),
                |event, relative| {
                    if !raced
                        && matches!(event, TransformCaptureEvent::AfterEntryStat)
                        && relative == Path::new("payload")
                    {
                        raced = true;
                        std::fs::remove_file(&child).unwrap();
                        let fifo = CString::new(child.as_os_str().as_bytes()).unwrap();
                        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
                    }
                },
            );
            let _ = sent.send(result.is_err());
        });

        assert!(received
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("raced FIFO rejection must not wait for a writer"));
    }

    #[cfg(unix)]
    #[test]
    fn transform_tree_capture_binds_root_path_to_opened_descriptor_after_rename() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("App.app");
        let opened_root = temp.path().join("Opened.app");
        write_tree(&root, b"opened-executable", b"opened-resource");
        let mut raced = false;

        let captured = TransformTreeIdentity::capture_with_hook(
            &root,
            TransformCaptureLimits::default(),
            |event, relative| {
                if !raced
                    && matches!(event, TransformCaptureEvent::AfterRootIdentityBound)
                    && relative.as_os_str().is_empty()
                {
                    raced = true;
                    std::fs::rename(&root, &opened_root).unwrap();
                    write_tree(&root, b"replacement-executable", b"replacement-resource");
                }
            },
        )
        .expect("capture must remain bound to the opened root descriptor");

        assert_eq!(
            captured.canonical_root,
            std::fs::canonicalize(&opened_root).unwrap()
        );
        assert_eq!(
            std::fs::read(root.join("Contents/MacOS/App")).unwrap(),
            b"replacement-executable"
        );
    }

    #[cfg(unix)]
    #[test]
    fn transform_tree_capture_rejects_growth_hardlinks_and_entry_cap() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("App.app");
        std::fs::create_dir_all(&root).unwrap();
        let growing = root.join("growing");
        std::fs::write(&growing, b"approved").unwrap();
        let mut grew = false;
        let growth = TransformTreeIdentity::capture_with_hook(
            &root,
            TransformCaptureLimits::default(),
            |event, relative| {
                if !grew
                    && matches!(event, TransformCaptureEvent::AfterFileStat)
                    && relative == Path::new("growing")
                {
                    grew = true;
                    use std::io::Write;
                    std::fs::OpenOptions::new()
                        .append(true)
                        .open(&growing)
                        .unwrap()
                        .write_all(b"-grew")
                        .unwrap();
                }
            },
        );
        assert!(
            growth.is_err(),
            "a growing opened file must exceed exact EOF"
        );

        std::fs::write(&growing, b"approved").unwrap();
        std::fs::hard_link(&growing, root.join("alias")).unwrap();
        assert!(TransformTreeIdentity::capture(&root).is_err());

        std::fs::remove_file(root.join("alias")).unwrap();
        std::fs::remove_file(&growing).unwrap();
        let fifo = CString::new(root.join("fifo").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(TransformTreeIdentity::capture(&root).is_err());
        std::fs::remove_file(root.join("fifo")).unwrap();

        let socket_path = root.join("socket");
        let socket = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
        assert!(TransformTreeIdentity::capture(&root).is_err());
        drop(socket);
        std::fs::remove_file(socket_path).unwrap();

        std::fs::write(&growing, b"approved").unwrap();
        std::fs::write(root.join("second"), b"two").unwrap();
        let capped = TransformTreeIdentity::capture_with_hook(
            &root,
            TransformCaptureLimits {
                max_entries: 2,
                max_bytes: MAX_TRANSFORM_TREE_BYTES,
            },
            |_, _| {},
        );
        assert!(
            capped.is_err(),
            "entry limit must fail without a partial identity"
        );
    }

    #[test]
    fn nested_original_mutation_after_approval_is_exchanged_back() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("App.app");
        let staged = temp.path().join(".emerald-transform-stage");
        write_tree(&original, b"original-executable", b"approved-resource");
        write_tree(&staged, b"native-executable", b"approved-resource");
        let authority = MutationAuthority::new();
        let original_tree = TransformTreeIdentity::capture(&original).unwrap();
        let staged_tree = TransformTreeIdentity::capture(&staged).unwrap();
        let plan = authority
            .prepare_transform_exchange(
                &staged,
                &original,
                &original_tree,
                &staged_tree,
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();

        let error = authority
            .execute_transform_exchange_with_hook(plan, || {
                std::fs::write(
                    original.join("Contents/Resources/Nested/data.bin"),
                    b"external-current-resource",
                )
                .unwrap();
            })
            .expect_err("nested in-place mutation must fail closed");

        assert!(matches!(error, CleanError::DestinationConflict { .. }));
        assert_eq!(
            std::fs::read(original.join("Contents/Resources/Nested/data.bin")).unwrap(),
            b"external-current-resource"
        );
        assert_eq!(
            std::fs::read(staged.join("Contents/MacOS/App")).unwrap(),
            b"native-executable"
        );
    }

    #[test]
    fn finalize_revalidates_recursive_original_before_deletion() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("App.app");
        let staged = temp.path().join(".emerald-transform-stage");
        write_tree(&original, b"original-executable", b"approved-resource");
        write_tree(&staged, b"native-executable", b"approved-resource");
        let authority = MutationAuthority::new();
        let original_tree = TransformTreeIdentity::capture(&original).unwrap();
        let staged_tree = TransformTreeIdentity::capture(&staged).unwrap();
        let plan = authority
            .prepare_transform_exchange(
                &staged,
                &original,
                &original_tree,
                &staged_tree,
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();
        let receipt = authority.execute_transform_exchange(plan).unwrap();
        let rollback = receipt.rollback_path().to_path_buf();
        std::fs::write(
            rollback.join("Contents/Resources/Nested/data.bin"),
            b"changed-before-finalize",
        )
        .unwrap();

        assert!(authority.finalize_transform_exchange(receipt).is_err());
        assert!(rollback.exists(), "changed rollback must be retained");
    }

    #[test]
    fn exchange_error_discards_only_exact_staged_tree() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("App.app");
        let staged = temp.path().join(".emerald-transform-stage");
        let displaced = temp.path().join("approved-original");
        write_tree(&original, b"original-executable", b"approved-resource");
        write_tree(&staged, b"native-executable", b"approved-resource");
        let authority = MutationAuthority::new();
        let original_tree = TransformTreeIdentity::capture(&original).unwrap();
        let staged_tree = TransformTreeIdentity::capture(&staged).unwrap();
        let scope = MutationScope::confined_to(temp.path()).unwrap();
        let plan = authority
            .prepare_transform_exchange(
                &staged,
                &original,
                &original_tree,
                &staged_tree,
                scope.clone(),
            )
            .unwrap();

        let error = authority
            .execute_transform_exchange_with_hook(plan, || {
                std::fs::rename(&original, &displaced).unwrap();
                write_tree(&original, b"external-executable", b"external-resource");
            })
            .expect_err("post-preflight root replacement must fail closed");
        assert!(matches!(error, CleanError::DestinationConflict { .. }));
        assert!(authority
            .discard_transform_stage_if_exact(&staged, &staged_tree, &scope)
            .unwrap());

        assert!(!staged.exists());
        assert_eq!(
            std::fs::read(original.join("Contents/MacOS/App")).unwrap(),
            b"external-executable"
        );
        assert_eq!(
            std::fs::read(displaced.join("Contents/MacOS/App")).unwrap(),
            b"original-executable"
        );
    }

    #[test]
    fn exchange_back_revalidates_both_objects_before_reverse_swap() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("App.app");
        let staged = temp.path().join(".emerald-transform-stage");
        write_tree(&original, b"original-executable", b"approved-resource");
        write_tree(&staged, b"native-executable", b"approved-resource");
        let authority = MutationAuthority::new();
        let original_tree = TransformTreeIdentity::capture(&original).unwrap();
        let staged_tree = TransformTreeIdentity::capture(&staged).unwrap();
        let plan = authority
            .prepare_transform_exchange(
                &staged,
                &original,
                &original_tree,
                &staged_tree,
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .unwrap();

        let error = authority
            .execute_transform_exchange_with_hooks(
                plan,
                || {
                    std::fs::write(
                        original.join("Contents/Resources/Nested/data.bin"),
                        b"raced-original",
                    )
                    .unwrap();
                },
                || {
                    std::fs::write(
                        original.join("Contents/MacOS/App"),
                        b"second-race-current-app",
                    )
                    .unwrap();
                },
            )
            .expect_err("a second race must block the reverse exchange");

        assert!(matches!(error, CleanError::DestinationConflict { .. }));
        assert_eq!(
            std::fs::read(original.join("Contents/MacOS/App")).unwrap(),
            b"second-race-current-app"
        );
        assert_eq!(
            std::fs::read(staged.join("Contents/Resources/Nested/data.bin")).unwrap(),
            b"raced-original"
        );
    }

    #[test]
    fn matching_preview_rejects_child_change_after_scanner_snapshot() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("candidate");
        std::fs::create_dir(&root).unwrap();
        let child = root.join("child.txt");
        std::fs::write(&child, b"before").unwrap();
        let candidate = MutationCandidate::new(root.clone(), 0);
        let identity = FileIdentity::capture(&root).unwrap();
        let snapshot = MutationCandidateSnapshot::capture(candidate, identity).unwrap();

        std::fs::remove_file(&child).unwrap();
        std::fs::write(&child, b"after").unwrap();

        let error = MutationAuthority::new()
            .capture_preview_matching(
                &[snapshot],
                &[MutationOperation::PermanentDelete],
                MutationScope::confined_to(temp.path()).unwrap(),
            )
            .expect_err("scanner-time tree change must invalidate authority capture");
        assert!(matches!(error, CleanError::IdentityMismatch { .. }));
    }
}
