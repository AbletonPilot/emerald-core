use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rand::TryRngCore;

use crate::cleaner::FileIdentity;

const DEFAULT_AUTHORITY_TTL: Duration = Duration::from_secs(15 * 60);
const DEFAULT_MAX_AUTHORITIES: usize = 64;
const DEFAULT_MAX_NODES_PER_AUTHORITY: usize = 4096;
const ID_BYTES: usize = 24;
const MAX_ID_ATTEMPTS: usize = 8;
const MAX_SAFE_LABEL_CHARS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectedNodeKind {
    File,
    Directory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectedRootError {
    InvalidRoot,
    PermissionDenied,
    InputUnavailable,
    MissingAuthority,
    Expired,
    IdentityChanged,
    CapacityExceeded,
    IdCollision,
    EntropyUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SelectedRootRegistration {
    pub(crate) authority_id: String,
    pub(crate) safe_label: String,
    pub(crate) is_read_only: bool,
}

#[derive(Clone)]
pub(crate) struct SelectedRootLease {
    path: PathBuf,
    identity: FileIdentity,
    safe_label: String,
    kind: SelectedNodeKind,
    is_read_only: bool,
    handle: Arc<File>,
}

impl std::fmt::Debug for SelectedRootLease {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SelectedRootLease")
            .field("safe_label", &self.safe_label)
            .field("kind", &self.kind)
            .field("is_read_only", &self.is_read_only)
            .finish_non_exhaustive()
    }
}

impl PartialEq for SelectedRootLease {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.identity == other.identity
            && self.safe_label == other.safe_label
            && self.kind == other.kind
            && self.is_read_only == other.is_read_only
    }
}

impl Eq for SelectedRootLease {}

impl SelectedRootLease {
    #[allow(dead_code, reason = "consumed by Phase 2 feature scan migrations")]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[allow(dead_code, reason = "consumed by Phase 2 feature scan migrations")]
    pub(crate) fn identity(&self) -> &FileIdentity {
        &self.identity
    }

    pub(crate) fn safe_label(&self) -> &str {
        &self.safe_label
    }

    pub(crate) fn kind(&self) -> SelectedNodeKind {
        self.kind
    }

    pub(crate) fn is_read_only(&self) -> bool {
        self.is_read_only
    }

    pub(crate) fn handle(&self) -> &File {
        &self.handle
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SelectedNodeRegistration {
    pub(crate) node_id: String,
    pub(crate) safe_label: String,
    pub(crate) location_label: String,
}

struct StoredSelectedNode {
    path: PathBuf,
    identity: FileIdentity,
    safe_label: String,
    kind: SelectedNodeKind,
}

struct StoredSelectedRoot {
    captured_at: Instant,
    path: PathBuf,
    identity: FileIdentity,
    root_handle: Arc<File>,
    safe_label: String,
    nodes: HashMap<String, StoredSelectedNode>,
}

pub(crate) struct SelectedRootRegistry {
    authorities: HashMap<String, StoredSelectedRoot>,
    ttl: Duration,
    max_authorities: usize,
}

impl Default for SelectedRootRegistry {
    fn default() -> Self {
        Self::with_limits(DEFAULT_AUTHORITY_TTL, DEFAULT_MAX_AUTHORITIES)
    }
}

impl SelectedRootRegistry {
    pub(crate) fn with_limits(ttl: Duration, max_authorities: usize) -> Self {
        Self {
            authorities: HashMap::new(),
            ttl,
            max_authorities,
        }
    }

    pub(crate) fn register(
        &mut self,
        root: &Path,
    ) -> Result<SelectedRootRegistration, SelectedRootError> {
        self.register_at_with_id_factory(root, Instant::now(), random_id_bytes)
    }

    fn register_at_with_id_factory<F>(
        &mut self,
        root: &Path,
        now: Instant,
        mut id_factory: F,
    ) -> Result<SelectedRootRegistration, SelectedRootError>
    where
        F: FnMut() -> Result<[u8; ID_BYTES], SelectedRootError>,
    {
        self.sweep_expired(now);
        if self.authorities.len() >= self.max_authorities {
            return Err(SelectedRootError::CapacityExceeded);
        }

        let (canonical, identity, root_handle, is_read_only) = open_verified_root(root)?;
        let safe_label = safe_label_for(&canonical);
        for _ in 0..MAX_ID_ATTEMPTS {
            let random = id_factory()?;
            let authority_id = encode_hex(&random);
            if self.authorities.contains_key(&authority_id) {
                continue;
            }
            self.authorities.insert(
                authority_id.clone(),
                StoredSelectedRoot {
                    captured_at: now,
                    path: canonical,
                    identity,
                    root_handle: Arc::new(root_handle),
                    safe_label: safe_label.clone(),
                    nodes: HashMap::new(),
                },
            );
            return Ok(SelectedRootRegistration {
                authority_id,
                safe_label,
                is_read_only,
            });
        }
        Err(SelectedRootError::IdCollision)
    }

    pub(crate) fn revoke(&mut self, authority_id: &str) -> bool {
        self.authorities.remove(authority_id).is_some()
    }

    #[allow(dead_code, reason = "consumed by Phase 2 feature scan migrations")]
    pub(crate) fn resolve(
        &mut self,
        authority_id: &str,
    ) -> Result<SelectedRootLease, SelectedRootError> {
        self.resolve_at(authority_id, Instant::now())
    }

    fn resolve_at(
        &mut self,
        authority_id: &str,
        now: Instant,
    ) -> Result<SelectedRootLease, SelectedRootError> {
        let expired = self
            .authorities
            .get(authority_id)
            .and_then(|stored| now.checked_duration_since(stored.captured_at))
            .is_some_and(|elapsed| elapsed > self.ttl);
        if expired {
            self.authorities.remove(authority_id);
            return Err(SelectedRootError::Expired);
        }
        self.sweep_expired(now);
        let stored = self
            .authorities
            .get(authority_id)
            .ok_or(SelectedRootError::MissingAuthority)?;

        let handle_metadata = stored
            .root_handle
            .metadata()
            .map_err(|error| selected_root_error_for_io(&error))?;
        if !stored
            .identity
            .matches_scope_root(&FileIdentity::from_metadata(&handle_metadata))
        {
            return Err(SelectedRootError::IdentityChanged);
        }
        let path_metadata = std::fs::symlink_metadata(&stored.path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                SelectedRootError::IdentityChanged
            } else {
                selected_root_error_for_io(&error)
            }
        })?;
        if path_metadata.file_type().is_symlink() || !path_metadata.is_dir() {
            return Err(SelectedRootError::IdentityChanged);
        }
        let path_identity = FileIdentity::from_metadata(&path_metadata);
        if !stored.identity.matches_scope_root(&path_identity) {
            return Err(SelectedRootError::IdentityChanged);
        }
        let canonical = stored.path.canonicalize().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                SelectedRootError::IdentityChanged
            } else {
                selected_root_error_for_io(&error)
            }
        })?;
        if canonical != stored.path {
            return Err(SelectedRootError::IdentityChanged);
        }

        Ok(SelectedRootLease {
            path: stored.path.clone(),
            identity: stored.identity.clone(),
            safe_label: stored.safe_label.clone(),
            kind: SelectedNodeKind::Directory,
            is_read_only: item_is_read_only(&stored.root_handle)?,
            handle: Arc::clone(&stored.root_handle),
        })
    }

    #[cfg(test)]
    pub(crate) fn register_node(
        &mut self,
        authority_id: &str,
        path: &Path,
    ) -> Result<SelectedNodeRegistration, SelectedRootError> {
        self.register_node_with_expected(authority_id, path, None)
    }

    pub(crate) fn register_node_matching(
        &mut self,
        authority_id: &str,
        path: &Path,
        expected_identity: &FileIdentity,
        expected_kind: SelectedNodeKind,
    ) -> Result<SelectedNodeRegistration, SelectedRootError> {
        self.register_node_with_expected(
            authority_id,
            path,
            Some((expected_identity, expected_kind)),
        )
    }

    fn register_node_with_expected(
        &mut self,
        authority_id: &str,
        path: &Path,
        expected: Option<(&FileIdentity, SelectedNodeKind)>,
    ) -> Result<SelectedNodeRegistration, SelectedRootError> {
        let root = self.resolve(authority_id)?;
        if !path.starts_with(root.path()) {
            return Err(SelectedRootError::InvalidRoot);
        }
        if path == root.path() {
            if expected
                .is_some_and(|(identity, kind)| identity != root.identity() || kind != root.kind())
            {
                return Err(SelectedRootError::IdentityChanged);
            }
            return Ok(SelectedNodeRegistration {
                node_id: authority_id.to_owned(),
                safe_label: root.safe_label().to_owned(),
                location_label: root.safe_label().to_owned(),
            });
        }

        let (canonical, identity, _handle, kind) = open_verified_item(path)?;
        if !canonical.starts_with(root.path()) || !root.identity().same_volume(&identity) {
            return Err(SelectedRootError::InvalidRoot);
        }
        if expected.is_some_and(|(expected_identity, expected_kind)| {
            expected_identity != &identity || expected_kind != kind
        }) {
            return Err(SelectedRootError::IdentityChanged);
        }

        let stored = self
            .authorities
            .get_mut(authority_id)
            .ok_or(SelectedRootError::MissingAuthority)?;
        if let Some((node_id, node)) = stored.nodes.iter().find(|(_, node)| {
            node.path == canonical && node.identity == identity && node.kind == kind
        }) {
            return Ok(SelectedNodeRegistration {
                node_id: node_id.clone(),
                safe_label: node.safe_label.clone(),
                location_label: stored.safe_label.clone(),
            });
        }
        if stored.nodes.len() >= DEFAULT_MAX_NODES_PER_AUTHORITY {
            return Err(SelectedRootError::CapacityExceeded);
        }

        let safe_label = safe_label_for(&canonical);
        for _ in 0..MAX_ID_ATTEMPTS {
            let node_id = encode_hex(&random_id_bytes()?);
            if node_id == authority_id || stored.nodes.contains_key(&node_id) {
                continue;
            }
            stored.nodes.insert(
                node_id.clone(),
                StoredSelectedNode {
                    path: canonical,
                    identity,
                    safe_label: safe_label.clone(),
                    kind,
                },
            );
            return Ok(SelectedNodeRegistration {
                node_id,
                safe_label,
                location_label: stored.safe_label.clone(),
            });
        }
        Err(SelectedRootError::IdCollision)
    }

    pub(crate) fn resolve_container_node(
        &mut self,
        authority_id: &str,
        node_id: Option<&str>,
    ) -> Result<SelectedRootLease, SelectedRootError> {
        let lease = self.resolve_item_optional(authority_id, node_id)?;
        (lease.kind == SelectedNodeKind::Directory)
            .then_some(lease)
            .ok_or(SelectedRootError::InvalidRoot)
    }

    pub(crate) fn resolve_item(
        &mut self,
        authority_id: &str,
        node_id: &str,
    ) -> Result<SelectedRootLease, SelectedRootError> {
        self.resolve_item_optional(authority_id, Some(node_id))
    }

    fn resolve_item_optional(
        &mut self,
        authority_id: &str,
        node_id: Option<&str>,
    ) -> Result<SelectedRootLease, SelectedRootError> {
        let root = self.resolve(authority_id)?;
        let Some(node_id) = node_id else {
            return Ok(root);
        };
        if node_id == authority_id {
            return Ok(root);
        }
        let stored = self
            .authorities
            .get(authority_id)
            .ok_or(SelectedRootError::MissingAuthority)?;
        let node = stored
            .nodes
            .get(node_id)
            .ok_or(SelectedRootError::MissingAuthority)?;
        let (canonical, identity, handle, kind) =
            open_verified_item(&node.path).map_err(|_| SelectedRootError::IdentityChanged)?;
        let handle_identity = FileIdentity::from_metadata(
            &handle
                .metadata()
                .map_err(|_| SelectedRootError::IdentityChanged)?,
        );
        if node.identity != identity
            || node.identity != handle_identity
            || node.kind != kind
            || !root.identity().same_volume(&identity)
        {
            return Err(SelectedRootError::IdentityChanged);
        }
        if canonical != node.path || !canonical.starts_with(root.path()) {
            return Err(SelectedRootError::IdentityChanged);
        }
        Ok(SelectedRootLease {
            path: node.path.clone(),
            identity: node.identity.clone(),
            safe_label: node.safe_label.clone(),
            kind: node.kind,
            is_read_only: root.is_read_only(),
            handle: Arc::new(handle),
        })
    }

    fn sweep_expired(&mut self, now: Instant) {
        let ttl = self.ttl;
        self.authorities.retain(|_, stored| {
            now.checked_duration_since(stored.captured_at)
                .is_none_or(|elapsed| elapsed <= ttl)
        });
    }
}

fn open_verified_root(
    root: &Path,
) -> Result<(PathBuf, FileIdentity, File, bool), SelectedRootError> {
    let (canonical, identity, handle, kind) = open_verified_item(root)?;
    if kind != SelectedNodeKind::Directory {
        return Err(SelectedRootError::InvalidRoot);
    }
    let is_read_only = item_is_read_only(&handle)?;
    Ok((canonical, identity, handle, is_read_only))
}

fn open_verified_item(
    path: &Path,
) -> Result<(PathBuf, FileIdentity, File, SelectedNodeKind), SelectedRootError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(SelectedRootError::InvalidRoot);
    }
    let lexical_metadata =
        std::fs::symlink_metadata(path).map_err(|error| selected_root_error_for_io(&error))?;
    if lexical_metadata.file_type().is_symlink()
        || (!lexical_metadata.is_file() && !lexical_metadata.is_dir())
    {
        return Err(SelectedRootError::InvalidRoot);
    }
    let canonical = path
        .canonicalize()
        .map_err(|error| selected_root_error_for_io(&error))?;
    if canonical != path {
        return Err(SelectedRootError::InvalidRoot);
    }

    let handle = open_item_no_follow(&canonical, lexical_metadata.is_dir())?;
    let handle_metadata = handle
        .metadata()
        .map_err(|error| selected_root_error_for_io(&error))?;
    let kind = if handle_metadata.is_file() {
        SelectedNodeKind::File
    } else if handle_metadata.is_dir() {
        SelectedNodeKind::Directory
    } else {
        return Err(SelectedRootError::InvalidRoot);
    };
    let identity = FileIdentity::from_metadata(&handle_metadata);
    let lexical_identity = FileIdentity::from_metadata(&lexical_metadata);
    if identity != lexical_identity {
        return Err(SelectedRootError::InvalidRoot);
    }
    let refreshed_metadata =
        std::fs::symlink_metadata(path).map_err(|error| selected_root_error_for_io(&error))?;
    if refreshed_metadata.file_type().is_symlink()
        || FileIdentity::from_metadata(&refreshed_metadata) != identity
    {
        return Err(SelectedRootError::InvalidRoot);
    }
    let refreshed_canonical = path
        .canonicalize()
        .map_err(|error| selected_root_error_for_io(&error))?;
    if refreshed_canonical != canonical {
        return Err(SelectedRootError::InvalidRoot);
    }
    Ok((canonical, identity, handle, kind))
}

#[cfg(unix)]
fn open_item_no_follow(path: &Path, directory: bool) -> Result<File, SelectedRootError> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut flags = libc::O_NOFOLLOW | libc::O_CLOEXEC;
    if directory {
        flags |= libc::O_DIRECTORY;
    }
    OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
        .map_err(|error| selected_root_error_for_io(&error))
}

#[cfg(not(unix))]
fn open_item_no_follow(path: &Path, _directory: bool) -> Result<File, SelectedRootError> {
    OpenOptions::new()
        .read(true)
        .open(path)
        .map_err(|error| selected_root_error_for_io(&error))
}

fn selected_root_error_for_io(error: &std::io::Error) -> SelectedRootError {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => SelectedRootError::PermissionDenied,
        std::io::ErrorKind::NotFound
        | std::io::ErrorKind::NotConnected
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::UnexpectedEof => SelectedRootError::InputUnavailable,
        _ => SelectedRootError::InvalidRoot,
    }
}

#[cfg(unix)]
fn item_is_read_only(handle: &File) -> Result<bool, SelectedRootError> {
    use std::mem::MaybeUninit;
    use std::os::fd::AsRawFd;

    let mut status = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `status` points to valid writable storage and `handle` owns a
    // live descriptor for the selected filesystem object.
    let result = unsafe { libc::fstatvfs(handle.as_raw_fd(), status.as_mut_ptr()) };
    if result != 0 {
        return Err(selected_root_error_for_io(&std::io::Error::last_os_error()));
    }
    // SAFETY: a successful `fstatvfs` initialized the entire structure.
    let status = unsafe { status.assume_init() };
    Ok(status.f_flag & libc::ST_RDONLY as libc::c_ulong != 0)
}

#[cfg(not(unix))]
fn item_is_read_only(_handle: &File) -> Result<bool, SelectedRootError> {
    Ok(false)
}

fn safe_label_for(root: &Path) -> String {
    let label = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Selected Folder")
        .chars()
        .take(MAX_SAFE_LABEL_CHARS)
        .collect::<String>();
    if label.trim().is_empty() {
        "Selected Folder".into()
    } else {
        label
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn random_id_bytes() -> Result<[u8; ID_BYTES], SelectedRootError> {
    let mut random = [0_u8; ID_BYTES];
    rand::rngs::OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| SelectedRootError::EntropyUnavailable)?;
    Ok(random)
}

#[cfg(test)]
mod tests {
    use super::{
        selected_root_error_for_io, SelectedNodeKind, SelectedRootError, SelectedRootRegistry,
    };
    use std::fs;
    use std::io;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn fixture_root() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("Selected Folder");
        fs::create_dir(&root).expect("create selected root");
        let canonical = root.canonicalize().expect("canonical root");
        (temp, canonical)
    }

    #[test]
    fn regular_file_nodes_are_opaque_and_identity_bound() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let file = root.join("clip.mov");
        std::fs::write(&file, b"fixture").unwrap();
        let mut registry = SelectedRootRegistry::default();
        let authority = registry.register(&root).unwrap();
        let node = registry
            .register_node(&authority.authority_id, &file)
            .unwrap();

        assert_eq!(node.node_id.len(), 48);
        assert_eq!(
            registry
                .resolve_item(&authority.authority_id, &node.node_id)
                .unwrap()
                .kind(),
            SelectedNodeKind::File
        );

        std::fs::rename(&file, root.join("captured.mov")).unwrap();
        std::fs::write(&file, b"replacement").unwrap();
        assert_eq!(
            registry.resolve_item(&authority.authority_id, &node.node_id),
            Err(SelectedRootError::IdentityChanged)
        );
    }

    #[test]
    fn expected_identity_mismatch_is_rejected_before_node_authorization() {
        let temp = tempfile::TempDir::new().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let candidate = root.join("candidate.bin");
        fs::write(&candidate, b"original").unwrap();
        let scanned_identity =
            crate::cleaner::FileIdentity::from_metadata(&fs::symlink_metadata(&candidate).unwrap());
        let mut registry = SelectedRootRegistry::default();
        let authority = registry.register(&root).unwrap();

        fs::rename(&candidate, root.join("captured.bin")).unwrap();
        fs::write(&candidate, b"replacement").unwrap();

        assert_eq!(
            registry.register_node_matching(
                &authority.authority_id,
                &candidate,
                &scanned_identity,
                SelectedNodeKind::File,
            ),
            Err(SelectedRootError::IdentityChanged)
        );
        assert!(registry
            .authorities
            .get(&authority.authority_id)
            .unwrap()
            .nodes
            .is_empty());
    }

    fn fixed_id(byte: u8) -> impl FnMut() -> Result<[u8; 24], SelectedRootError> {
        move || Ok([byte; 24])
    }

    #[test]
    fn registration_is_192_bit_opaque_and_exposes_only_a_safe_label() {
        let (_temp, root) = fixture_root();
        let now = Instant::now();
        let mut registry = SelectedRootRegistry::with_limits(Duration::from_secs(60), 8);

        let registration = registry
            .register_at_with_id_factory(&root, now, fixed_id(0xa5))
            .expect("register");

        assert_eq!(registration.authority_id.len(), 48);
        assert!(registration
            .authority_id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(registration.safe_label, "Selected Folder");
        assert!(!registration.is_read_only);
        assert!(
            !format!("{registration:?}").contains(std::env::temp_dir().to_string_lossy().as_ref())
        );
        let lease = registry
            .resolve_at(&registration.authority_id, now)
            .expect("resolve");
        assert_eq!(lease.path(), root.as_path());
    }

    #[test]
    fn io_failures_keep_permission_and_unavailable_truth_distinct() {
        assert_eq!(
            selected_root_error_for_io(&io::Error::from(io::ErrorKind::PermissionDenied)),
            SelectedRootError::PermissionDenied
        );
        assert_eq!(
            selected_root_error_for_io(&io::Error::from(io::ErrorKind::NotFound)),
            SelectedRootError::InputUnavailable
        );
        assert_eq!(
            selected_root_error_for_io(&io::Error::from(io::ErrorKind::NotADirectory)),
            SelectedRootError::InvalidRoot
        );
    }

    #[test]
    fn relative_parent_component_file_and_symlink_roots_are_rejected() {
        let (temp, root) = fixture_root();
        let now = Instant::now();
        let mut registry = SelectedRootRegistry::with_limits(Duration::from_secs(60), 8);

        assert_eq!(
            registry.register_at_with_id_factory(
                PathBuf::from("relative").as_path(),
                now,
                fixed_id(1)
            ),
            Err(SelectedRootError::InvalidRoot)
        );
        let parent_escape = root.join("child").join("..");
        assert_eq!(
            registry.register_at_with_id_factory(&parent_escape, now, fixed_id(2)),
            Err(SelectedRootError::InvalidRoot)
        );
        let file = temp.path().join("plain-file");
        fs::write(&file, b"fixture").expect("write file");
        assert_eq!(
            registry.register_at_with_id_factory(&file, now, fixed_id(3)),
            Err(SelectedRootError::InvalidRoot)
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let alias = temp.path().join("alias");
            symlink(&root, &alias).expect("create symlink root");
            assert_eq!(
                registry.register_at_with_id_factory(&alias, now, fixed_id(4)),
                Err(SelectedRootError::InvalidRoot)
            );
        }
    }

    #[test]
    fn unknown_cross_registry_revoked_and_expired_ids_fail_closed() {
        let (_temp, root) = fixture_root();
        let now = Instant::now();
        let mut first = SelectedRootRegistry::with_limits(Duration::from_secs(5), 8);
        let mut second = SelectedRootRegistry::with_limits(Duration::from_secs(5), 8);
        let registration = first
            .register_at_with_id_factory(&root, now, fixed_id(0x11))
            .expect("register");

        assert_eq!(
            first.resolve_at("unknown", now),
            Err(SelectedRootError::MissingAuthority)
        );
        assert_eq!(
            second.resolve_at(&registration.authority_id, now),
            Err(SelectedRootError::MissingAuthority)
        );
        assert!(first.revoke(&registration.authority_id));
        assert!(!first.revoke(&registration.authority_id));
        assert_eq!(
            first.resolve_at(&registration.authority_id, now),
            Err(SelectedRootError::MissingAuthority)
        );

        let expired = second
            .register_at_with_id_factory(&root, now, fixed_id(0x22))
            .expect("register expiring authority");
        assert_eq!(
            second.resolve_at(&expired.authority_id, now + Duration::from_secs(6)),
            Err(SelectedRootError::Expired)
        );
    }

    #[test]
    fn path_replacement_removal_and_recreation_invalidate_authority() {
        let (temp, root) = fixture_root();
        let now = Instant::now();
        let mut registry = SelectedRootRegistry::with_limits(Duration::from_secs(60), 8);
        let registration = registry
            .register_at_with_id_factory(&root, now, fixed_id(0x33))
            .expect("register");

        let moved = temp.path().join("moved-original");
        fs::rename(&root, &moved).expect("move original root");
        fs::create_dir(&root).expect("recreate root path");

        assert_eq!(
            registry.resolve_at(&registration.authority_id, now),
            Err(SelectedRootError::IdentityChanged)
        );
    }

    #[test]
    fn registry_capacity_and_id_collisions_fail_closed_without_overwrite() {
        let (temp, first_root) = fixture_root();
        let second_root = temp.path().join("Second Folder");
        fs::create_dir(&second_root).expect("create second root");
        let second_root = second_root.canonicalize().expect("canonical second root");
        let third_root = temp.path().join("Third Folder");
        fs::create_dir(&third_root).expect("create third root");
        let third_root = third_root.canonicalize().expect("canonical third root");
        let now = Instant::now();
        let mut registry = SelectedRootRegistry::with_limits(Duration::from_secs(60), 2);
        let first = registry
            .register_at_with_id_factory(&first_root, now, fixed_id(0x44))
            .expect("register first");

        assert_eq!(
            registry.register_at_with_id_factory(&second_root, now, fixed_id(0x44)),
            Err(SelectedRootError::IdCollision)
        );
        registry
            .register_at_with_id_factory(&second_root, now, fixed_id(0x55))
            .expect("register second");
        assert_eq!(
            registry.register_at_with_id_factory(&third_root, now, fixed_id(0x66)),
            Err(SelectedRootError::CapacityExceeded)
        );
        assert_eq!(
            registry
                .resolve_at(&first.authority_id, now)
                .unwrap()
                .path(),
            first_root.as_path()
        );
    }
}
