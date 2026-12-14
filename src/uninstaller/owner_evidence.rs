//! Retained observations, NOT ownership/absence or cleanup authority.
//! A missing entry in the two known roots never proves removal from the Mac.

use super::{InstalledApp, InventoryReport, InventoryStatus};
use crate::cleaner::FileIdentity;
use rand::TryRngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::{fs, io, path::PathBuf};

#[path = "owner_evidence_store.rs"]
mod store;
use store::OwnerStore;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OwnerHistoryState {
    #[default]
    SessionOnly,
    Saved,
    Unavailable,
    InvalidStore,
    UnsupportedVersion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OwnerPresence {
    Present,
    MovedWithinKnownRoots,
    ChangedOrReinstalled,
    DuplicateBundleIdentifier,
    Unavailable,
    NotFoundInKnownRoots,
    RestoredUnverified,
}

pub(crate) struct OwnerObservation {
    pub id: String,
    pub name: String,
    pub bundle_id: String,
    pub presence: OwnerPresence,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BundleEvidence {
    path: PathBuf,
    parent: FileIdentity,
    bundle: FileIdentity,
    plist_digest: [u8; 32],
}

// Only fixed children of an already open directory; never follow Contents or
// Info.plist links. Bounded reads prevent malformed bundles exhausting memory.
fn child(parent: &fs::File, name: &std::ffi::CStr, directory: bool) -> io::Result<fs::File> {
    let flags = libc::O_RDONLY
        | libc::O_NOFOLLOW
        | libc::O_CLOEXEC
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { fs::File::from_raw_fd(fd) })
}

impl BundleEvidence {
    fn capture(app: &InstalledApp) -> Option<Self> {
        if app.path.extension()?.to_str()? != "app" || app.path.canonicalize().ok()? != app.path {
            return None;
        }
        let parent_path = app.path.parent()?;
        let parent = FileIdentity::capture(parent_path).ok()?;
        let directory = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(&app.path)
            .ok()?;
        let bundle = FileIdentity::from_metadata(&directory.metadata().ok()?);
        let contents = child(&directory, c"Contents", true).ok()?;
        let contents_identity = FileIdentity::from_metadata(&contents.metadata().ok()?);
        let plist = child(&contents, c"Info.plist", false).ok()?;
        let before = FileIdentity::from_metadata(&plist.metadata().ok()?);
        if !before.is_file() || before.logical_size() > 1024 * 1024 {
            return None;
        }
        let mut bytes = Vec::new();
        (&plist)
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        let value = plist::Value::from_reader(std::io::Cursor::new(&bytes)).ok()?;
        let id = value
            .as_dictionary()?
            .get("CFBundleIdentifier")?
            .as_string()?;
        if id != app.bundle_id
            || id.trim().is_empty()
            || id.starts_with("com.unknown.")
            || !id.contains('.')
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            || bytes.len() as u64 != before.logical_size()
            || FileIdentity::from_metadata(&plist.metadata().ok()?) != before
            || FileIdentity::from_metadata(
                &child(&directory, c"Contents", true).ok()?.metadata().ok()?,
            ) != contents_identity
            || FileIdentity::from_metadata(
                &child(&contents, c"Info.plist", false)
                    .ok()?
                    .metadata()
                    .ok()?,
            ) != before
            || FileIdentity::capture(&app.path).ok()? != bundle
            || app.path.canonicalize().ok()? != app.path
            || FileIdentity::capture(parent_path).ok()? != parent
        {
            return None;
        }
        Some(Self {
            path: app.path.clone(),
            parent,
            bundle,
            plist_digest: Sha256::digest(bytes).into(),
        })
    }

    fn same_bundle(&self, other: &Self) -> bool {
        self.bundle == other.bundle && self.plist_digest == other.plist_digest
    }

    fn original_path_absent(&self) -> bool {
        let Some(parent) = self.path.parent() else {
            return false;
        };
        // Missing/replaced volume or parent, permission denial, symlinks and
        // NotADirectory are unavailable evidence, not an absent bundle.
        parent.canonicalize().ok().as_deref() == Some(parent)
            && FileIdentity::capture(parent).is_ok_and(|now| self.parent.matches_scope_root(&now))
            && fs::read_dir(parent).is_ok()
            && fs::symlink_metadata(&self.path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
            && FileIdentity::capture(parent).is_ok_and(|now| self.parent.matches_scope_root(&now))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetainedOwner {
    id: String,
    name: String,
    bundle_id: String,
    evidence: BundleEvidence,
    // Disk metadata can never restore a verified in-process observation.
    #[serde(skip)]
    verified_this_session: bool,
}

/// A past observation, never a live inventory object or a folder grant.
/// Current global installation remains unknown even when the old path is absent.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct HistoricalOwner(RetainedOwner);

impl HistoricalOwner {
    pub fn app(&self) -> InstalledApp {
        InstalledApp {
            name: self.0.name.clone(),
            bundle_id: self.0.bundle_id.clone(),
            path: self.0.evidence.path.clone(),
            version: None,
            size: 0,
            is_app_store: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct OwnerHistory {
    owners: Vec<RetainedOwner>,
    store: Option<OwnerStore>,
    state: OwnerHistoryState,
}

impl OwnerHistory {
    pub fn historical_target(&self, id: &str) -> Option<HistoricalOwner> {
        // A failed/invalid store must not turn stale in-memory observations into authority.
        if !matches!(
            self.state,
            OwnerHistoryState::SessionOnly | OwnerHistoryState::Saved
        ) {
            return None;
        }
        let owner = self.owners.iter().find(|owner| owner.id == id)?;
        // Different observed bundles with the same identifier do not establish
        // which historical app owns the data, even when all old paths are absent.
        if self
            .owners
            .iter()
            .filter(|other| other.bundle_id == owner.bundle_id)
            .count()
            != 1
        {
            return None;
        }
        owner
            .evidence
            .original_path_absent()
            .then(|| HistoricalOwner(owner.clone()))
    }

    pub fn with_store(path: PathBuf, roots: Vec<PathBuf>) -> Self {
        Self {
            store: Some(OwnerStore::new(path, roots)),
            ..Self::default()
        }
    }

    // Only EmeraldEngine::new's non-test store path falls back to this.
    #[cfg(not(test))]
    pub fn unavailable() -> Self {
        Self {
            state: OwnerHistoryState::Unavailable,
            ..Self::default()
        }
    }

    pub fn state(&self) -> OwnerHistoryState {
        self.state
    }

    /// Store failure is separate from scan coverage: keep fresh app rows and
    /// explicitly report failure rather than overwriting unreadable history.
    pub fn observe(&mut self, report: &InventoryReport) -> io::Result<Vec<OwnerObservation>> {
        let Some(store) = self.store.clone() else {
            return self.observe_current(report);
        };
        let mut transaction = match store.lock() {
            Ok(transaction) => transaction,
            Err(state) => {
                self.state = state;
                return self.observe_current(report);
            }
        };
        let loaded = match transaction.load() {
            Ok(loaded) => loaded,
            Err(state) => {
                self.state = state;
                return self.observe_current(report);
            }
        };
        // Preserve a process observation only when the entire stored record
        // still matches it. A changed on-disk record must be revalidated.
        self.owners = loaded
            .into_iter()
            .map(|mut owner| {
                owner.verified_this_session = self.owners.iter().any(|prior| {
                    prior.verified_this_session
                        && prior.id == owner.id
                        && prior.name == owner.name
                        && prior.bundle_id == owner.bundle_id
                        && prior.evidence == owner.evidence
                });
                owner
            })
            .collect();
        let observations = self.observe_current(report)?;
        self.state = match transaction.save(&self.owners) {
            Ok(()) => OwnerHistoryState::Saved,
            Err(state) => state,
        };
        Ok(observations)
    }

    fn observe_current(&mut self, report: &InventoryReport) -> io::Result<Vec<OwnerObservation>> {
        let current: Vec<_> = report
            .apps
            .iter()
            .map(|app| (app, BundleEvidence::capture(app)))
            .collect();
        for (app, evidence) in &current {
            let Some(evidence) = evidence else {
                continue;
            };
            if self.owners.iter().any(|owner| {
                owner.bundle_id == app.bundle_id
                    && owner.evidence.path == evidence.path
                    && owner.evidence.same_bundle(evidence)
            }) {
                continue;
            }
            let mut token = [0; 24];
            rand::rngs::OsRng
                .try_fill_bytes(&mut token)
                .map_err(io::Error::other)?;
            // ponytail: cap history at 1,024 observations; this is not a full
            // installation audit log. Eviction never establishes removal.
            if self.owners.len() == 1024 {
                self.owners.remove(0);
            }
            self.owners.push(RetainedOwner {
                id: format!("owner-{}", hex::encode(token)),
                name: app.name.clone(),
                bundle_id: app.bundle_id.clone(),
                evidence: evidence.clone(),
                verified_this_session: true,
            });
        }
        Ok(self
            .owners
            .iter_mut()
            .map(|owner| {
                let matches: Vec<_> = current
                    .iter()
                    .filter(|(app, _)| app.bundle_id == owner.bundle_id)
                    .collect();
                if matches.iter().any(|(_, evidence)| {
                    evidence
                        .as_ref()
                        .is_some_and(|now| owner.evidence.same_bundle(now))
                }) {
                    owner.verified_this_session = true;
                }
                let presence = if !owner.verified_this_session {
                    OwnerPresence::RestoredUnverified
                } else if matches.len() > 1 {
                    OwnerPresence::DuplicateBundleIdentifier
                } else if let Some((_, evidence)) = matches.first() {
                    match evidence {
                        Some(now) if owner.evidence.same_bundle(now) => {
                            if owner.evidence.path == now.path {
                                OwnerPresence::Present
                            } else {
                                OwnerPresence::MovedWithinKnownRoots
                            }
                        }
                        Some(_) => OwnerPresence::ChangedOrReinstalled,
                        None => OwnerPresence::Unavailable,
                    }
                } else if current
                    .iter()
                    .any(|(app, evidence)| app.path == owner.evidence.path && evidence.is_some())
                {
                    OwnerPresence::ChangedOrReinstalled
                } else if report.status() == InventoryStatus::CompleteWithinKnownRoots
                    && owner.evidence.original_path_absent()
                {
                    OwnerPresence::NotFoundInKnownRoots
                } else {
                    OwnerPresence::Unavailable
                };
                OwnerObservation {
                    id: owner.id.clone(),
                    name: owner.name.clone(),
                    bundle_id: owner.bundle_id.clone(),
                    presence,
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::uninstaller::{InventoryRoot, InventoryRootState, Uninstaller};
    use std::os::unix::fs::symlink;

    fn bundle(root: &std::path::Path, name: &str, id: &str) -> PathBuf {
        let path = root.join(name);
        fs::create_dir_all(path.join("Contents")).unwrap();
        let mut data = plist::Dictionary::new();
        data.insert("CFBundleIdentifier".into(), plist::Value::String(id.into()));
        plist::Value::Dictionary(data)
            .to_file_xml(path.join("Contents/Info.plist"))
            .unwrap();
        path
    }

    fn setup() -> (tempfile::TempDir, Uninstaller, PathBuf, OwnerHistory) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("Applications");
        let app = bundle(&root, "Same.app", "com.example.same");
        let scanner = Uninstaller::with_paths(root, temp.path().join("home"));
        (temp, scanner, app, OwnerHistory::default())
    }

    #[test]
    fn historical_owner_requires_absent_original_and_rejects_replacement_duplicate_and_store_failure(
    ) {
        let (temp, scanner, path, mut history) = setup();
        let id = history.observe(&scanner.inventory_report()).unwrap()[0]
            .id
            .clone();
        assert!(history.historical_target(&id).is_none());
        fs::rename(&path, temp.path().join("Elsewhere.app")).unwrap();
        assert!(history.historical_target(&id).is_some());
        history.state = OwnerHistoryState::InvalidStore;
        assert!(history.historical_target(&id).is_none());
        history.state = OwnerHistoryState::SessionOnly;
        bundle(path.parent().unwrap(), "Same.app", "com.example.same");
        assert!(history.historical_target(&id).is_none());
        history.observe(&scanner.inventory_report()).unwrap();
        fs::rename(&path, temp.path().join("OtherElsewhere.app")).unwrap();
        assert!(
            history.historical_target(&id).is_none(),
            "duplicate historical identity cannot be promoted"
        );
        assert!(history.historical_target("owner-unknown").is_none());
    }

    #[test]
    fn owner_evidence_keeps_exact_identity_through_refresh_and_reports_move_without_removal() {
        let (_temp, scanner, path, mut history) = setup();
        let first = history.observe(&scanner.inventory_report()).unwrap();
        let again = history.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(first[0].id, again[0].id);
        assert_eq!(again[0].presence, OwnerPresence::Present);
        fs::rename(&path, path.with_file_name("Renamed.app")).unwrap();
        let moved = history.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(moved[0].id, first[0].id);
        assert_eq!(moved[0].presence, OwnerPresence::MovedWithinKnownRoots);
        assert_ne!(moved[0].id, moved[1].id); // no aliasing to the new location
    }

    #[test]
    fn owner_evidence_absent_from_known_roots_does_not_claim_global_removal() {
        let (temp, scanner, path, mut history) = setup();
        let first = history.observe(&scanner.inventory_report()).unwrap();
        // Moving outside the scanned roots is deliberately indistinguishable
        // from removal: the returned fact is ONLY absence from known roots.
        fs::rename(&path, temp.path().join("StillInstalled.app")).unwrap();
        let absent = history.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(absent[0].id, first[0].id);
        assert_eq!(absent[0].presence, OwnerPresence::NotFoundInKnownRoots);
        assert!(OwnerHistory::default()
            .observe(&scanner.inventory_report())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn owner_evidence_reinstallation_or_metadata_change_never_reuses_the_old_owner() {
        let (temp, scanner, path, mut history) = setup();
        history.observe(&scanner.inventory_report()).unwrap();
        fs::rename(&path, temp.path().join("Prior.app")).unwrap();
        bundle(path.parent().unwrap(), "Same.app", "com.example.same");
        let replaced = history.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(replaced[0].presence, OwnerPresence::ChangedOrReinstalled);
        assert_ne!(replaced[0].id, replaced[1].id);
        bundle(path.parent().unwrap(), "Same.app", "com.example.different");
        let changed = history.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(changed[1].presence, OwnerPresence::ChangedOrReinstalled);
    }

    #[test]
    fn owner_evidence_duplicate_identifiers_and_names_never_merge() {
        let (_temp, scanner, path, mut history) = setup();
        history.observe(&scanner.inventory_report()).unwrap();
        bundle(path.parent().unwrap(), "Renamed.app", "com.example.same");
        let duplicate = history.observe(&scanner.inventory_report()).unwrap();
        assert_eq!(duplicate.len(), 2);
        assert_ne!(duplicate[0].id, duplicate[1].id);
        assert!(duplicate
            .iter()
            .all(|o| o.presence == OwnerPresence::DuplicateBundleIdentifier));
        let mut report = scanner.inventory_report();
        for app in &mut report.apps {
            app.name = "Same display name".into();
        }
        let same_name = history.observe(&report).unwrap();
        assert_eq!(same_name.len(), 2);
        assert_eq!(same_name[0].id, duplicate[0].id);
        assert_eq!(same_name[1].id, duplicate[1].id);
    }

    #[test]
    fn owner_evidence_denied_partial_failed_or_replaced_parent_cannot_prove_absence() {
        let (temp, scanner, path, mut history) = setup();
        history.observe(&scanner.inventory_report()).unwrap();
        fs::rename(&path, temp.path().join("Moved.app")).unwrap();
        for state in [
            InventoryRootState::PermissionRequired,
            InventoryRootState::Inaccessible,
            InventoryRootState::Partial,
            InventoryRootState::Changed,
            InventoryRootState::Missing,
        ] {
            let report = InventoryReport {
                apps: vec![],
                roots: vec![(InventoryRoot::Applications, state)],
            };
            assert_eq!(
                history.observe(&report).unwrap()[0].presence,
                OwnerPresence::Unavailable
            );
        }
        let parent = path.parent().unwrap();
        fs::rename(parent, temp.path().join("OldVolume")).unwrap();
        fs::create_dir(parent).unwrap();
        assert_eq!(
            history.observe(&scanner.inventory_report()).unwrap()[0].presence,
            OwnerPresence::Unavailable
        );
    }

    #[test]
    fn owner_evidence_symlink_or_unknown_metadata_never_creates_trusted_history() {
        let (temp, scanner, path, mut history) = setup();
        let plist_path = path.join("Contents/Info.plist");
        let outside = temp.path().join("outside.plist");
        fs::rename(&plist_path, &outside).unwrap();
        symlink(&outside, &plist_path).unwrap();
        assert!(history
            .observe(&scanner.inventory_report())
            .unwrap()
            .is_empty());
        bundle(path.parent().unwrap(), "Unknown.app", "com.unknown.app");
        bundle(path.parent().unwrap(), "Invalid.app", "/private/raw.path");
        assert!(history
            .observe(&scanner.inventory_report())
            .unwrap()
            .is_empty());
        let contents = path.join("Contents");
        fs::rename(&contents, temp.path().join("MovedContents")).unwrap();
        symlink(temp.path().join("MovedContents"), &contents).unwrap();
        assert!(history
            .observe(&scanner.inventory_report())
            .unwrap()
            .is_empty());
    }
}
