//! Private, versioned observation storage. Never stores grants or scan targets.

use super::{OwnerHistoryState as State, RetainedOwner};
use crate::cleaner::{Cleaner, FileIdentity};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    owners: Vec<RetainedOwner>,
}

#[cfg(test)]
mod tests {
    use super::super::{OwnerHistory, OwnerPresence};
    use super::*;
    use crate::uninstaller::Uninstaller;
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn setup() -> (tempfile::TempDir, Uninstaller, PathBuf, Vec<PathBuf>) {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("Applications");
        let contents = root.join("Test.app/Contents");
        fs::create_dir_all(&contents).unwrap();
        let mut plist = plist::Dictionary::new();
        plist.insert(
            "CFBundleIdentifier".into(),
            plist::Value::String("com.example.test".into()),
        );
        plist::Value::Dictionary(plist)
            .to_file_xml(contents.join("Info.plist"))
            .unwrap();
        let scanner = Uninstaller::with_paths(root, base.join("home"));
        let roots = scanner
            .inventory_roots()
            .into_iter()
            .map(|(_, path)| path)
            .collect();
        (temp, scanner, base.join("owners.json"), roots)
    }

    #[test]
    fn owner_persistence_reloads_exact_identity_without_restoring_presence_or_authority() {
        let (_temp, scanner, path, roots) = setup();
        let mut first = OwnerHistory::with_store(path.clone(), roots.clone());
        let before = first.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(first.state(), State::Saved);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let bytes = fs::read_to_string(&path).unwrap();
        for forbidden in [
            "verified_this_session",
            "presence",
            "grant_id",
            "authority_id",
            "candidate_id",
        ] {
            assert!(!bytes.contains(forbidden));
        }
        let store = OwnerStore::new(path.clone(), roots.clone());
        let loaded = store.lock().unwrap().load().unwrap();
        assert!(!loaded[0].verified_this_session);
        let mut second = OwnerHistory::with_store(path, roots);
        let restored = second.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(restored[0].id, before[0].id);
        assert_eq!(restored[0].presence, OwnerPresence::Present);
        assert_eq!(second.state(), State::Saved);
    }

    #[test]
    fn owner_persistence_missing_or_replaced_bundle_stays_restored_unverified() {
        let (temp, scanner, path, roots) = setup();
        let mut first = OwnerHistory::with_store(path.clone(), roots.clone());
        let old_id = first.observe(&scanner.inventory_report()).unwrap()[0]
            .id
            .clone();
        fs::rename(roots[0].join("Test.app"), temp.path().join("Moved.app")).unwrap();
        let mut second = OwnerHistory::with_store(path.clone(), roots.clone());
        let absent = second.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(absent[0].id, old_id);
        assert_eq!(absent[0].presence, OwnerPresence::RestoredUnverified);
        assert!(second.historical_target(&old_id).is_some(),
            "Restored historical evidence is distinct from current presence and never a folder authority");
        // A newly created bundle at the same path must not validate disk history.
        fs::create_dir_all(roots[0].join("Test.app/Contents")).unwrap();
        fs::copy(
            temp.path().join("Moved.app/Contents/Info.plist"),
            roots[0].join("Test.app/Contents/Info.plist"),
        )
        .unwrap();
        let mut third = OwnerHistory::with_store(path, roots);
        let replaced = third.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(replaced[0].presence, OwnerPresence::RestoredUnverified);
        assert_ne!(replaced[0].id, replaced[1].id);
        assert_eq!(replaced[1].presence, OwnerPresence::Present);
        assert!(third.historical_target(&old_id).is_none());
    }

    #[test]
    fn owner_persistence_corrupt_and_future_version_bytes_are_not_overwritten() {
        let (_temp, scanner, path, roots) = setup();
        let mut first = OwnerHistory::with_store(path.clone(), roots.clone());
        first.observe(&scanner.inventory_report()).unwrap();
        for (bytes, expected) in [
            (b"not json".as_slice(), State::InvalidStore),
            (
                br#"{"version":999,"owners":[]}"#.as_slice(),
                State::UnsupportedVersion,
            ),
        ] {
            fs::write(&path, bytes).unwrap();
            let mut restored = OwnerHistory::with_store(path.clone(), roots.clone());
            assert_eq!(
                restored.observe(&scanner.inventory_report()).unwrap()[0].presence,
                OwnerPresence::Present
            );
            assert_eq!(restored.state(), expected);
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn owner_persistence_invalid_scope_duplicate_ids_and_excess_records_are_rejected() {
        let (_temp, scanner, path, roots) = setup();
        OwnerHistory::with_store(path.clone(), roots.clone())
            .observe(&scanner.inventory_report())
            .unwrap();
        let valid: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for scenario in 0..5 {
            let mut document = valid.clone();
            let records = document["owners"].as_array_mut().unwrap();
            match scenario {
                0 => records[0]["evidence"]["path"] = "/outside/Forbidden.app".into(),
                1 => records.push(records[0].clone()),
                2 => *records = vec![records[0].clone(); 1025],
                3 => {
                    records[0]["evidence"]["path"] =
                        format!("{}/../Other.app", roots[0].display()).into()
                }
                _ => records[0]["verified_this_session"] = true.into(),
            }
            let bytes = serde_json::to_vec(&document).unwrap();
            fs::write(&path, &bytes).unwrap();
            let mut restored = OwnerHistory::with_store(path.clone(), roots.clone());
            let observed = restored.observe(&scanner.inventory_report()).unwrap();
            assert_eq!(restored.state(), State::InvalidStore);
            assert_ne!(observed[0].id, valid["owners"][0]["id"].as_str().unwrap());
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn owner_persistence_symlink_hardlink_and_public_mode_are_not_followed_or_rewritten() {
        let (temp, scanner, path, roots) = setup();
        OwnerHistory::with_store(path.clone(), roots.clone())
            .observe(&scanner.inventory_report())
            .unwrap();
        let saved = temp.path().join("preserved.json");
        fs::rename(&path, &saved).unwrap();
        let original = fs::read(&saved).unwrap();
        symlink(&saved, &path).unwrap();
        let mut linked = OwnerHistory::with_store(path.clone(), roots.clone());
        linked.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(linked.state(), State::Unavailable);
        fs::remove_file(&path).unwrap(); // isolated test link only
        fs::hard_link(&saved, &path).unwrap();
        linked.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(linked.state(), State::InvalidStore);
        assert_eq!(fs::read(&saved).unwrap(), original);
        fs::remove_file(&path).unwrap(); // isolated test link only
        fs::rename(&saved, &path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        linked.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(linked.state(), State::InvalidStore);
        assert_eq!(fs::read(&path).unwrap(), original);
    }

    #[test]
    fn owner_persistence_concurrent_writer_and_changed_store_fail_closed() {
        let (_temp, scanner, path, roots) = setup();
        OwnerHistory::with_store(path.clone(), roots.clone())
            .observe(&scanner.inventory_report())
            .unwrap();
        let store = OwnerStore::new(path.clone(), roots.clone());
        let mut locked = store.lock().unwrap();
        let records = locked.load().unwrap();
        let competing = OwnerStore::new(path.clone(), roots);
        assert!(matches!(competing.lock(), Err(State::Unavailable)));
        fs::write(&path, b"changed externally").unwrap();
        assert_eq!(locked.save(&records), Err(State::Unavailable));
        assert_eq!(fs::read(path).unwrap(), b"changed externally");
    }
}

#[derive(Clone)]
pub(super) struct OwnerStore {
    path: PathBuf,
    roots: Vec<PathBuf>,
}

pub(super) struct Transaction<'a> {
    store: &'a OwnerStore,
    parent: File,
    parent_identity: FileIdentity,
    stamp: Option<FileIdentity>,
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.parent.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

impl OwnerStore {
    pub(super) fn new(path: PathBuf, roots: Vec<PathBuf>) -> Self {
        Self { path, roots }
    }

    pub(super) fn lock(&self) -> Result<Transaction<'_>, State> {
        let path = self.path.parent().ok_or(State::Unavailable)?;
        // The private app-state directory must already exist. Never create
        // arbitrary parents based on loaded history; never follow a redirection.
        if path.canonicalize().ok().as_deref() != Some(path) {
            return Err(State::Unavailable);
        }
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(path)
            .map_err(|_| State::Unavailable)?;
        if unsafe { libc::flock(parent.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(State::Unavailable);
        }
        let parent_identity =
            FileIdentity::from_metadata(&parent.metadata().map_err(|_| State::Unavailable)?);
        Ok(Transaction {
            store: self,
            parent,
            parent_identity,
            stamp: None,
        })
    }

    fn validate(&self, document: &Document) -> Result<(), State> {
        if document.version != VERSION {
            return Err(State::UnsupportedVersion);
        }
        if document.owners.len() > 1024 {
            return Err(State::InvalidStore);
        }
        let mut ids = HashSet::new();
        for owner in &document.owners {
            let token = owner.id.strip_prefix("owner-").ok_or(State::InvalidStore)?;
            let path = &owner.evidence.path;
            let path_text = path.to_str().ok_or(State::InvalidStore)?;
            let parent = path.parent().ok_or(State::InvalidStore)?;
            if token.len() != 48
                || !token.bytes().all(|b| b.is_ascii_hexdigit())
                || !ids.insert(&owner.id)
                || owner.name.is_empty()
                || owner.name.len() > 1024
                || owner.name.chars().any(|c| c.is_control() || c == '/')
                || owner.bundle_id.len() > 512
                || !owner.bundle_id.contains('.')
                || owner.bundle_id.starts_with("com.unknown.")
                || !owner
                    .bundle_id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
                || !path.is_absolute()
                || path_text.len() > 4096
                || path_text.split('/').any(|c| matches!(c, "." | ".."))
                || path.extension().and_then(|e| e.to_str()) != Some("app")
                || !self.roots.iter().any(|root| root == parent)
                || !owner
                    .evidence
                    .parent
                    .matches_scope_root(&owner.evidence.parent)
                || !owner
                    .evidence
                    .bundle
                    .matches_scope_root(&owner.evidence.bundle)
            {
                return Err(State::InvalidStore);
            }
        }
        Ok(())
    }
}

impl Transaction<'_> {
    fn validate_parent(&self) -> Result<&Path, State> {
        let path = self.store.path.parent().ok_or(State::Unavailable)?;
        if path.canonicalize().ok().as_deref() != Some(path)
            || !FileIdentity::capture(path)
                .is_ok_and(|now| self.parent_identity.matches_scope_root(&now))
        {
            return Err(State::Unavailable);
        }
        Ok(path)
    }

    pub(super) fn load(&mut self) -> Result<Vec<RetainedOwner>, State> {
        self.validate_parent()?;
        let name = std::ffi::CString::new(
            self.store
                .path
                .file_name()
                .ok_or(State::Unavailable)?
                .as_bytes(),
        )
        .map_err(|_| State::Unavailable)?;
        let file = match super::child(&self.parent, &name, false) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(_) => return Err(State::Unavailable),
        };
        let metadata = file.metadata().map_err(|_| State::Unavailable)?;
        if !metadata.is_file()
            || metadata.nlink() != 1
            || metadata.mode() & 0o077 != 0
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.len() > MAX_BYTES
        {
            return Err(State::InvalidStore);
        }
        let identity = FileIdentity::from_metadata(&metadata);
        let mut bytes = Vec::new();
        (&file)
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| State::Unavailable)?;
        if bytes.len() as u64 != metadata.len()
            || FileIdentity::from_metadata(&file.metadata().map_err(|_| State::Unavailable)?)
                != identity
            || FileIdentity::capture(&self.store.path).ok().as_ref() != Some(&identity)
        {
            return Err(State::Unavailable);
        }
        self.validate_parent()?;
        let document: Document = serde_json::from_slice(&bytes).map_err(|_| State::InvalidStore)?;
        self.store.validate(&document)?;
        self.stamp = Some(identity);
        Ok(document.owners)
    }

    pub(super) fn save(&self, owners: &[RetainedOwner]) -> Result<(), State> {
        let document = Document {
            version: VERSION,
            owners: owners.to_vec(),
        };
        self.store.validate(&document)?;
        let bytes = serde_json::to_vec(&document).map_err(|_| State::InvalidStore)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(State::InvalidStore);
        }
        let parent = self.validate_parent()?;
        let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|_| State::Unavailable)?;
        self.validate_parent()?;
        temp.write_all(&bytes)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|_| State::Unavailable)?;
        self.validate_parent()?;
        let current = match FileIdentity::capture(&self.store.path) {
            Ok(identity) => Some(identity),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(State::Unavailable),
        };
        if current != self.stamp {
            return Err(State::Unavailable);
        }
        // Reuse the central exact-file/same-directory atomic state replacement.
        // This is private app metadata, never related-data mutation.
        Cleaner::new()
            .replace_internal_state(temp.path(), &self.store.path)
            .map_err(|_| State::Unavailable)?;
        self.parent.sync_all().map_err(|_| State::Unavailable)
    }
}
