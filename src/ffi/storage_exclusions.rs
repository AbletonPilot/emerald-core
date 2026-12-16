use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

#[cfg(unix)]
use std::ffi::{CStr, CString};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

use rand::TryRngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::cleaner::FileIdentity;

const LEGACY_SCHEMA_VERSION: u32 = 1;
const SCHEMA_VERSION: u32 = 2;
/// Written only once the list holds a path exclusion, so a list of Space Lens
/// exclusions alone keeps the format earlier builds read.
const PATH_SCHEMA_VERSION: u32 = 3;
const MAX_PATH_BYTES: usize = 4096;
const MAX_RECORDS: usize = 4096;
const MAX_SAFE_LABEL_CHARS: usize = 128;
const MAX_STORE_BYTES: u64 = 4 * 1024 * 1024;
const OPAQUE_ID_BYTES: usize = 24;
const GENERATION_ID_BYTES: usize = 32;
const MAX_ID_ATTEMPTS: usize = 8;

static PROCESS_STORAGE_EXCLUSION_LOCK: Mutex<()> = Mutex::new(());

/// How long one store operation waits for another thread or process to finish with
/// the list. Longer means something holds it: the list is reported busy, never empty.
const STORE_LOCK_WAIT: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(test) { 1 } else { 3 });
const STORE_LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(5);

thread_local! {
    /// Set while this thread holds the store lock: a nested acquire would wait on itself.
    static HOLDS_STORE_LOCK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// A test's own wait on this thread, for a writer that must outlast another holder.
    static STORE_LOCK_WAIT_FOR_TEST: std::cell::Cell<Option<std::time::Duration>> =
        const { std::cell::Cell::new(None) };
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredStorageExclusion {
    pub(crate) exclusion_id: String,
    pub(crate) root_fingerprint: [u8; 32],
    pub(crate) relative_digest: [u8; 32],
    pub(crate) safe_label: String,
    pub(crate) created_unix_ms: u64,
}

/// A user exclusion by location (Purge `ExcludedPathEntry`): a canonical absolute
/// path, the name the user saw, and when it was added. It covers the item and,
/// for a folder, everything inside it, wherever it is scanned from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredPathExclusion {
    pub(crate) exclusion_id: String,
    pub(crate) path: String,
    pub(crate) display_name: String,
    pub(crate) created_unix_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PathExclusionAdd {
    Added(StoredPathExclusion),
    /// The same path was already excluded.
    Existing(StoredPathExclusion),
    /// A folder above it is already excluded, so nothing was added.
    CoveredBy(StoredPathExclusion),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StorageExclusionDocument {
    schema_version: u32,
    generation_id: String,
    records: Vec<StoredStorageExclusion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    path_records: Vec<StoredPathExclusion>,
}

impl StorageExclusionDocument {
    fn new(
        generation_id: [u8; GENERATION_ID_BYTES],
        records: &[StoredStorageExclusion],
        path_records: &[StoredPathExclusion],
    ) -> Self {
        Self {
            schema_version: if path_records.is_empty() {
                SCHEMA_VERSION
            } else {
                PATH_SCHEMA_VERSION
            },
            generation_id: hex::encode(generation_id),
            records: records.to_vec(),
            path_records: path_records.to_vec(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyStorageExclusionDocument {
    schema_version: u32,
    records: Vec<StoredStorageExclusion>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ParsedStorageExclusionDocument {
    Current(StorageExclusionDocument),
    Legacy(LegacyStorageExclusionDocument),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StorageExclusionError {
    Unavailable,
    /// Another thread or process held the list past `STORE_LOCK_WAIT`, or this
    /// thread already holds it.
    Busy,
    InvalidStore,
    CapacityExceeded,
    InvalidRecord,
    EntropyUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StoreFileStamp {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    kind: u32,
    len: u64,
    #[cfg(unix)]
    modified_seconds: i64,
    #[cfg(unix)]
    modified_nanoseconds: i64,
}

struct PersistedStoreState {
    generation_id: [u8; GENERATION_ID_BYTES],
    stamp: StoreFileStamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StorageExclusionSnapshot {
    pub(crate) relative_digests: HashSet<[u8; 32]>,
    pub(crate) generation: [u8; 32],
}

pub(crate) struct LockedStorageExclusionSnapshot {
    pub(crate) snapshot: StorageExclusionSnapshot,
    _lock: StoreMutationLock,
}

struct StoreMutationLock {
    _process: MutexGuard<'static, ()>,
    parent: File,
    /// The store's own lock file, never the folder: other app-state stores lock the
    /// folder, and sharing that lock let one store wait forever on another.
    lock: File,
    parent_path: PathBuf,
    #[cfg(unix)]
    store_name: CString,
}

impl Drop for StoreMutationLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::flock(self.lock.as_raw_fd(), libc::LOCK_UN);
        }
        HOLDS_STORE_LOCK.with(|held| held.set(false));
    }
}

pub(crate) struct StorageExclusionStore {
    path: PathBuf,
    records: Vec<StoredStorageExclusion>,
    path_records: Vec<StoredPathExclusion>,
    generation_id: Option<[u8; GENERATION_ID_BYTES]>,
    available: bool,
    #[cfg(test)]
    test_hook: Option<StorageExclusionTestHook>,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StorageExclusionTestPoint {
    MutationReady,
    MutationLocked,
    AfterFinalPrecommitValidation,
    BeforeReplace,
    BeforeTempCleanup,
    AfterTempIdentityVerification,
}

#[cfg(test)]
type StorageExclusionTestHook =
    std::sync::Arc<dyn Fn(StorageExclusionTestPoint, &Path) + Send + Sync>;

impl StorageExclusionStore {
    pub(crate) fn with_path(path: PathBuf) -> Self {
        Self {
            path,
            records: Vec::new(),
            path_records: Vec::new(),
            generation_id: None,
            available: true,
            #[cfg(test)]
            test_hook: None,
        }
    }

    pub(crate) fn unavailable() -> Self {
        Self {
            path: PathBuf::new(),
            records: Vec::new(),
            path_records: Vec::new(),
            generation_id: None,
            available: false,
            #[cfg(test)]
            test_hook: None,
        }
    }

    #[cfg(test)]
    fn with_test_hook(path: PathBuf, test_hook: StorageExclusionTestHook) -> Self {
        let mut store = Self::with_path(path);
        store.test_hook = Some(test_hook);
        store
    }

    #[cfg(test)]
    pub(crate) fn insert(
        &mut self,
        record: StoredStorageExclusion,
    ) -> Result<(), StorageExclusionError> {
        validate_record(&record)?;
        #[cfg(test)]
        self.fire_test_hook(StorageExclusionTestPoint::MutationReady, &self.path);
        let transaction = StoreMutationLock::acquire(&self.path)?;
        let stamp = self.refresh_locked(&transaction)?;
        #[cfg(test)]
        self.fire_test_hook(StorageExclusionTestPoint::MutationLocked, &self.path);
        if self.records.len() >= MAX_RECORDS {
            return Err(StorageExclusionError::CapacityExceeded);
        }
        if self
            .records
            .iter()
            .any(|stored| stored.exclusion_id == record.exclusion_id)
        {
            return Err(StorageExclusionError::InvalidRecord);
        }
        let mut next = self.records.clone();
        next.push(record);
        let persisted = self.persist_locked(&transaction, &next, &self.path_records, stamp)?;
        self.records = next;
        self.generation_id = Some(persisted.generation_id);
        Ok(())
    }

    /// An older per-folder Space Lens record. New exclusions are path records.
    #[cfg(test)]
    pub(crate) fn create(
        &mut self,
        root_fingerprint: [u8; 32],
        relative_digest: [u8; 32],
        safe_label: String,
        created_unix_ms: u64,
    ) -> Result<StoredStorageExclusion, StorageExclusionError> {
        if safe_label.trim().is_empty() || safe_label.chars().count() > MAX_SAFE_LABEL_CHARS {
            return Err(StorageExclusionError::InvalidRecord);
        }
        #[cfg(test)]
        self.fire_test_hook(StorageExclusionTestPoint::MutationReady, &self.path);
        let transaction = StoreMutationLock::acquire(&self.path)?;
        let stamp = self.refresh_locked(&transaction)?;
        #[cfg(test)]
        self.fire_test_hook(StorageExclusionTestPoint::MutationLocked, &self.path);
        if let Some(existing) = self.records.iter().find(|record| {
            record.root_fingerprint == root_fingerprint && record.relative_digest == relative_digest
        }) {
            return Ok(existing.clone());
        }
        if self.records.len() >= MAX_RECORDS {
            return Err(StorageExclusionError::CapacityExceeded);
        }

        for _ in 0..MAX_ID_ATTEMPTS {
            let exclusion_id = random_opaque_id()?;
            if self
                .records
                .iter()
                .any(|record| record.exclusion_id == exclusion_id)
            {
                continue;
            }
            let record = StoredStorageExclusion {
                exclusion_id,
                root_fingerprint,
                relative_digest,
                safe_label,
                created_unix_ms,
            };
            validate_record(&record)?;
            let mut next = self.records.clone();
            next.push(record.clone());
            let persisted = self.persist_locked(&transaction, &next, &self.path_records, stamp)?;
            self.records = next;
            self.generation_id = Some(persisted.generation_id);
            return Ok(record);
        }
        Err(StorageExclusionError::EntropyUnavailable)
    }

    pub(crate) fn public_records_for_root(
        &mut self,
        root_fingerprint: &[u8; 32],
    ) -> Result<Vec<StoredStorageExclusion>, StorageExclusionError> {
        self.refresh()?;
        Ok(self
            .records
            .iter()
            .filter(|record| &record.root_fingerprint == root_fingerprint)
            .cloned()
            .collect())
    }

    pub(crate) fn relative_digests_for_root(
        &mut self,
        root_fingerprint: &[u8; 32],
    ) -> Result<HashSet<[u8; 32]>, StorageExclusionError> {
        Ok(self.snapshot_for_root(root_fingerprint)?.relative_digests)
    }

    pub(crate) fn snapshot_for_root(
        &mut self,
        root_fingerprint: &[u8; 32],
    ) -> Result<StorageExclusionSnapshot, StorageExclusionError> {
        let transaction = StoreMutationLock::acquire(&self.path)?;
        let stamp = self.refresh_locked(&transaction)?;
        self.snapshot_from_records(root_fingerprint, stamp)
    }

    pub(crate) fn locked_snapshot_for_root(
        &mut self,
        root_fingerprint: &[u8; 32],
    ) -> Result<LockedStorageExclusionSnapshot, StorageExclusionError> {
        let transaction = StoreMutationLock::acquire(&self.path)?;
        let stamp = self.refresh_locked(&transaction)?;
        let snapshot = self.snapshot_from_records(root_fingerprint, stamp)?;
        Ok(LockedStorageExclusionSnapshot {
            snapshot,
            _lock: transaction,
        })
    }

    #[cfg(test)]
    pub(crate) fn is_excluded(
        &mut self,
        root_fingerprint: &[u8; 32],
        relative_digest: &[u8; 32],
    ) -> Result<bool, StorageExclusionError> {
        self.refresh()?;
        Ok(self.records.iter().any(|record| {
            &record.root_fingerprint == root_fingerprint
                && &record.relative_digest == relative_digest
        }))
    }

    pub(crate) fn revoke(&mut self, exclusion_id: &str) -> Result<bool, StorageExclusionError> {
        if !is_opaque_id(exclusion_id) {
            return Ok(false);
        }
        #[cfg(test)]
        self.fire_test_hook(StorageExclusionTestPoint::MutationReady, &self.path);
        let transaction = StoreMutationLock::acquire(&self.path)?;
        let stamp = self.refresh_locked(&transaction)?;
        #[cfg(test)]
        self.fire_test_hook(StorageExclusionTestPoint::MutationLocked, &self.path);
        if let Some(index) = self
            .path_records
            .iter()
            .position(|record| record.exclusion_id == exclusion_id)
        {
            let mut next = self.path_records.clone();
            next.remove(index);
            let persisted = self.persist_locked(&transaction, &self.records, &next, stamp)?;
            self.path_records = next;
            self.generation_id = Some(persisted.generation_id);
            return Ok(true);
        }
        let Some(index) = self
            .records
            .iter()
            .position(|record| record.exclusion_id == exclusion_id)
        else {
            return Ok(false);
        };
        let mut next = self.records.clone();
        next.remove(index);
        let persisted = self.persist_locked(&transaction, &next, &self.path_records, stamp)?;
        self.records = next;
        self.generation_id = Some(persisted.generation_id);
        Ok(true)
    }

    /// Exclude a path (Purge `ExcludedPathsStore.write`). `path` must already be
    /// canonical; a path an existing exclusion already covers adds nothing.
    pub(crate) fn add_path(
        &mut self,
        path: PathBuf,
        display_name: String,
        created_unix_ms: u64,
    ) -> Result<PathExclusionAdd, StorageExclusionError> {
        let path_text = path
            .to_str()
            .ok_or(StorageExclusionError::InvalidRecord)?
            .to_owned();
        let mut record = StoredPathExclusion {
            exclusion_id: "0".repeat(OPAQUE_ID_BYTES * 2),
            path: path_text,
            display_name,
            created_unix_ms,
        };
        validate_path_record(&record)?;
        let transaction = StoreMutationLock::acquire(&self.path)?;
        let stamp = self.refresh_locked(&transaction)?;
        if let Some(existing) = self
            .path_records
            .iter()
            .find(|stored| stored.path == record.path)
        {
            return Ok(PathExclusionAdd::Existing(existing.clone()));
        }
        if let Some(covering) = self
            .path_records
            .iter()
            .find(|stored| path.starts_with(&stored.path))
        {
            return Ok(PathExclusionAdd::CoveredBy(covering.clone()));
        }
        if self.records.len() + self.path_records.len() >= MAX_RECORDS {
            return Err(StorageExclusionError::CapacityExceeded);
        }
        for _ in 0..MAX_ID_ATTEMPTS {
            let exclusion_id = random_opaque_id()?;
            if self
                .records
                .iter()
                .any(|stored| stored.exclusion_id == exclusion_id)
                || self
                    .path_records
                    .iter()
                    .any(|stored| stored.exclusion_id == exclusion_id)
            {
                continue;
            }
            record.exclusion_id = exclusion_id;
            let mut next = self.path_records.clone();
            next.push(record.clone());
            let persisted = self.persist_locked(&transaction, &self.records, &next, stamp)?;
            self.path_records = next;
            self.generation_id = Some(persisted.generation_id);
            return Ok(PathExclusionAdd::Added(record));
        }
        Err(StorageExclusionError::EntropyUnavailable)
    }

    pub(crate) fn path_records(
        &mut self,
    ) -> Result<Vec<StoredPathExclusion>, StorageExclusionError> {
        self.refresh()?;
        Ok(self.path_records.clone())
    }

    /// Every older Space Lens exclusion, across selected folders.
    pub(crate) fn digest_records(
        &mut self,
    ) -> Result<Vec<StoredStorageExclusion>, StorageExclusionError> {
        self.refresh()?;
        Ok(self.records.clone())
    }

    /// Every path exclusion and the list's generation, read under one lock.
    pub(crate) fn path_snapshot(
        &mut self,
    ) -> Result<(crate::cleaner::user_exclusions::PathExclusionSet, [u8; 32]), StorageExclusionError>
    {
        let transaction = StoreMutationLock::acquire(&self.path)?;
        let stamp = self.refresh_locked(&transaction)?;
        let set = crate::cleaner::user_exclusions::PathExclusionSet::new(
            self.path_records
                .iter()
                .map(|record| PathBuf::from(&record.path)),
        );
        let generation =
            records_generation(&self.records, &self.path_records, self.generation_id, stamp)?;
        Ok((set, generation))
    }

    fn refresh(&mut self) -> Result<Option<StoreFileStamp>, StorageExclusionError> {
        let transaction = StoreMutationLock::acquire(&self.path)?;
        self.refresh_locked(&transaction)
    }

    fn refresh_locked(
        &mut self,
        transaction: &StoreMutationLock,
    ) -> Result<Option<StoreFileStamp>, StorageExclusionError> {
        if !self.available {
            return Err(StorageExclusionError::Unavailable);
        }
        transaction.validate_parent_path()?;
        match read_document_no_follow(transaction)? {
            Some((ParsedStorageExclusionDocument::Current(document), stamp)) => {
                let generation_id = validate_document(&document)?;
                self.records = document.records;
                self.path_records = document.path_records;
                self.generation_id = Some(generation_id);
                Ok(Some(stamp))
            }
            Some((ParsedStorageExclusionDocument::Legacy(document), stamp)) => {
                validate_legacy_document(&document)?;
                let records = document.records;
                let persisted = self.persist_locked(transaction, &records, &[], Some(stamp))?;
                self.records = records;
                self.path_records.clear();
                self.generation_id = Some(persisted.generation_id);
                Ok(Some(persisted.stamp))
            }
            None => {
                self.records.clear();
                self.path_records.clear();
                self.generation_id = None;
                Ok(None)
            }
        }
    }

    fn snapshot_from_records(
        &self,
        root_fingerprint: &[u8; 32],
        stamp: Option<StoreFileStamp>,
    ) -> Result<StorageExclusionSnapshot, StorageExclusionError> {
        Ok(StorageExclusionSnapshot {
            relative_digests: self
                .records
                .iter()
                .filter(|record| &record.root_fingerprint == root_fingerprint)
                .map(|record| record.relative_digest)
                .collect(),
            generation: records_generation(
                &self.records,
                &self.path_records,
                self.generation_id,
                stamp,
            )?,
        })
    }

    fn persist_locked(
        &self,
        transaction: &StoreMutationLock,
        records: &[StoredStorageExclusion],
        path_records: &[StoredPathExclusion],
        expected_stamp: Option<StoreFileStamp>,
    ) -> Result<PersistedStoreState, StorageExclusionError> {
        if !self.available || crate::cleaner::mutation_lock::is_locked() {
            return Err(StorageExclusionError::Unavailable);
        }
        let generation_id = random_generation_id()?;
        let document = StorageExclusionDocument::new(generation_id, records, path_records);
        validate_document(&document)?;
        let serialized =
            serde_json::to_vec(&document).map_err(|_| StorageExclusionError::InvalidStore)?;
        if serialized.len() as u64 > MAX_STORE_BYTES {
            return Err(StorageExclusionError::CapacityExceeded);
        }

        transaction.validate_parent_path()?;
        let (mut temp, temp_name) = create_private_temp(transaction)?;
        let write_result = temp
            .write_all(&serialized)
            .and_then(|()| temp.sync_all())
            .map_err(|_| StorageExclusionError::Unavailable);
        let temp_stamp = temp
            .metadata()
            .map(|metadata| store_stamp(&metadata))
            .map_err(|_| StorageExclusionError::Unavailable);
        drop(temp);
        let temp_stamp = match (write_result, temp_stamp) {
            (Ok(()), Ok(stamp)) => stamp,
            (write_error, stamp) => {
                if let Ok(stamp) = stamp {
                    self.discard_private_temp(transaction, &temp_name, stamp)?;
                    transaction.sync_parent()?;
                }
                return Err(write_error
                    .err()
                    .unwrap_or(StorageExclusionError::Unavailable));
            }
        };

        self.commit_private_temp(transaction, &temp_name, temp_stamp, expected_stamp)?;
        Ok(PersistedStoreState {
            generation_id,
            stamp: temp_stamp,
        })
    }

    #[cfg(test)]
    fn fire_test_hook(&self, point: StorageExclusionTestPoint, path: &Path) {
        if let Some(hook) = &self.test_hook {
            hook(point, path);
        }
    }

    fn commit_private_temp(
        &self,
        transaction: &StoreMutationLock,
        temp_name: &CStr,
        temp_stamp: StoreFileStamp,
        expected_stamp: Option<StoreFileStamp>,
    ) -> Result<(), StorageExclusionError> {
        transaction.validate_parent_path()?;
        if current_store_stamp(transaction).ok() != Some(expected_stamp) {
            self.discard_private_temp(transaction, temp_name, temp_stamp)?;
            transaction.sync_parent()?;
            return Err(StorageExclusionError::Unavailable);
        }

        #[cfg(test)]
        self.fire_test_hook(
            StorageExclusionTestPoint::AfterFinalPrecommitValidation,
            &transaction.display_path(temp_name),
        );
        #[cfg(test)]
        self.fire_test_hook(
            StorageExclusionTestPoint::BeforeReplace,
            &transaction.display_path(temp_name),
        );
        match expected_stamp {
            None => {
                if rename_at_no_replace(transaction, temp_name, &transaction.store_name).is_err() {
                    self.discard_private_temp(transaction, temp_name, temp_stamp)?;
                    transaction.sync_parent()?;
                    return Err(StorageExclusionError::Unavailable);
                }
                transaction.sync_parent()?;
                if transaction.configured_destination_matches(temp_stamp) {
                    return Ok(());
                }
                self.discard_exact_named(transaction, &transaction.store_name, temp_stamp, false)?;
                transaction.sync_parent()?;
                Err(StorageExclusionError::Unavailable)
            }
            Some(expected) => {
                if atomic_exchange_at(transaction, temp_name, &transaction.store_name).is_err() {
                    self.discard_private_temp(transaction, temp_name, temp_stamp)?;
                    transaction.sync_parent()?;
                    return Err(StorageExclusionError::Unavailable);
                }
                let installed =
                    entry_stamp_at(transaction.parent.as_raw_fd(), &transaction.store_name);
                let displaced = entry_stamp_at(transaction.parent.as_raw_fd(), temp_name);
                if installed.as_ref().ok() == Some(&Some(temp_stamp))
                    && displaced.as_ref().ok() == Some(&Some(expected))
                {
                    transaction.sync_parent()?;
                    if !transaction.configured_destination_matches(temp_stamp) {
                        self.restore_exchanged_store(transaction, temp_name, temp_stamp, expected)?;
                        transaction.sync_parent()?;
                        return Err(StorageExclusionError::Unavailable);
                    }
                    self.discard_private_temp(transaction, temp_name, expected)?;
                    return transaction.sync_parent();
                }

                let installed_after_exchange = installed.ok().flatten();
                let displaced_after_exchange = displaced.ok().flatten();
                let safe_to_reverse = installed_after_exchange.is_some()
                    && displaced_after_exchange.is_some()
                    && entry_stamp_at(transaction.parent.as_raw_fd(), &transaction.store_name)
                        .ok()
                        .flatten()
                        == installed_after_exchange
                    && entry_stamp_at(transaction.parent.as_raw_fd(), temp_name)
                        .ok()
                        .flatten()
                        == displaced_after_exchange;
                if safe_to_reverse
                    && atomic_exchange_at(transaction, temp_name, &transaction.store_name).is_ok()
                    && entry_stamp_at(transaction.parent.as_raw_fd(), &transaction.store_name)
                        .ok()
                        .flatten()
                        == displaced_after_exchange
                    && entry_stamp_at(transaction.parent.as_raw_fd(), temp_name)
                        .ok()
                        .flatten()
                        == Some(temp_stamp)
                {
                    self.discard_private_temp(transaction, temp_name, temp_stamp)?;
                    transaction.sync_parent()?;
                }
                Err(StorageExclusionError::Unavailable)
            }
        }
    }

    fn discard_private_temp(
        &self,
        transaction: &StoreMutationLock,
        temp_name: &CStr,
        expected: StoreFileStamp,
    ) -> Result<(), StorageExclusionError> {
        #[cfg(test)]
        self.fire_test_hook(
            StorageExclusionTestPoint::BeforeTempCleanup,
            &transaction.display_path(temp_name),
        );
        self.discard_exact_named(transaction, temp_name, expected, true)
    }

    fn restore_exchanged_store(
        &self,
        transaction: &StoreMutationLock,
        temp_name: &CStr,
        installed: StoreFileStamp,
        displaced: StoreFileStamp,
    ) -> Result<(), StorageExclusionError> {
        if entry_stamp_at(transaction.parent.as_raw_fd(), &transaction.store_name)?
            != Some(installed)
            || entry_stamp_at(transaction.parent.as_raw_fd(), temp_name)? != Some(displaced)
        {
            return Err(StorageExclusionError::Unavailable);
        }
        atomic_exchange_at(transaction, temp_name, &transaction.store_name)?;
        if entry_stamp_at(transaction.parent.as_raw_fd(), &transaction.store_name)?
            != Some(displaced)
            || entry_stamp_at(transaction.parent.as_raw_fd(), temp_name)? != Some(installed)
        {
            return Err(StorageExclusionError::Unavailable);
        }
        self.discard_private_temp(transaction, temp_name, installed)
    }

    fn discard_exact_named(
        &self,
        transaction: &StoreMutationLock,
        target_name: &CStr,
        expected: StoreFileStamp,
        fire_temp_hook: bool,
    ) -> Result<(), StorageExclusionError> {
        #[cfg(not(test))]
        let _ = fire_temp_hook;
        if named_stamp_at(transaction.parent.as_raw_fd(), target_name)? != Some(expected) {
            return Err(StorageExclusionError::Unavailable);
        }
        #[cfg(test)]
        if fire_temp_hook {
            self.fire_test_hook(
                StorageExclusionTestPoint::AfterTempIdentityVerification,
                &transaction.display_path(target_name),
            );
        }

        let (sentinel, sentinel_name) = create_private_temp(transaction)?;
        sentinel
            .sync_all()
            .map_err(|_| StorageExclusionError::Unavailable)?;
        let sentinel_stamp = sentinel
            .metadata()
            .map(|metadata| store_stamp(&metadata))
            .map_err(|_| StorageExclusionError::Unavailable)?;
        drop(sentinel);

        if atomic_exchange_at(transaction, target_name, &sentinel_name).is_err() {
            return Err(StorageExclusionError::Unavailable);
        }

        let isolated = entry_stamp_at(transaction.parent.as_raw_fd(), &sentinel_name)?;
        let installed_sentinel = entry_stamp_at(transaction.parent.as_raw_fd(), target_name)?;
        if isolated != Some(expected) || installed_sentinel != Some(sentinel_stamp) {
            if entry_stamp_at(transaction.parent.as_raw_fd(), target_name)? == installed_sentinel
                && entry_stamp_at(transaction.parent.as_raw_fd(), &sentinel_name)? == isolated
            {
                atomic_exchange_at(transaction, target_name, &sentinel_name)?;
                if entry_stamp_at(transaction.parent.as_raw_fd(), target_name)? != isolated
                    || entry_stamp_at(transaction.parent.as_raw_fd(), &sentinel_name)?
                        != installed_sentinel
                {
                    return Err(StorageExclusionError::Unavailable);
                }
                if installed_sentinel == Some(sentinel_stamp) {
                    unlink_exchanged_entry(transaction, &sentinel_name)?;
                }
            }
            return Err(StorageExclusionError::Unavailable);
        }

        unlink_exchanged_entry(transaction, target_name)?;
        if let Err(error) = unlink_exchanged_entry(transaction, &sentinel_name) {
            if entry_stamp_at(transaction.parent.as_raw_fd(), target_name)?.is_none() {
                let _ = rename_at_no_replace(transaction, &sentinel_name, target_name);
            }
            return Err(error);
        }
        Ok(())
    }
}

/// The exclusion list as the central mutation check reads it: the same file the
/// engine writes, re-read only when the file itself changed.
/// The last snapshot and the file stamp it was read at.
type CachedExclusionSnapshot = (
    Option<StoreFileStamp>,
    crate::cleaner::user_exclusions::UserExclusionSnapshot,
);

// Unit tests install their own source per thread, so only the app builds this one.
#[cfg_attr(all(test, not(feature = "app-store")), allow(dead_code))]
pub(crate) struct StoreExclusionSource {
    store: Mutex<(StorageExclusionStore, Option<CachedExclusionSnapshot>)>,
    path: PathBuf,
}

#[cfg_attr(all(test, not(feature = "app-store")), allow(dead_code))]
impl StoreExclusionSource {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            store: Mutex::new((StorageExclusionStore::with_path(path.clone()), None)),
            path,
        }
    }
}

impl crate::cleaner::user_exclusions::UserExclusionSource for StoreExclusionSource {
    fn snapshot(&self) -> Result<crate::cleaner::user_exclusions::UserExclusionSnapshot, ()> {
        let stamp = match std::fs::symlink_metadata(&self.path) {
            Ok(metadata) => Some(store_stamp(&metadata)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(()),
        };
        let mut guard = self
            .store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached_stamp, snapshot)) = &guard.1 {
            if *cached_stamp == stamp {
                return Ok(snapshot.clone());
            }
        }
        let (set, generation) = guard.0.path_snapshot().map_err(|_| ())?;
        let snapshot = crate::cleaner::user_exclusions::UserExclusionSnapshot { set, generation };
        guard.1 = Some((stamp, snapshot.clone()));
        Ok(snapshot)
    }
}

pub(crate) fn root_fingerprint(identity: &FileIdentity) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"emerald-storage-exclusion-root-v1\0");
    #[cfg(unix)]
    {
        let (device, inode) = identity.object_key();
        digest.update(device.to_le_bytes());
        digest.update(inode.to_le_bytes());
    }
    #[cfg(not(unix))]
    digest.update(format!("{identity:?}").as_bytes());
    digest.finalize().into()
}

pub(crate) fn relative_path_digest(root: &Path, item: &Path) -> Option<[u8; 32]> {
    let relative = item.strip_prefix(root).ok()?;
    if relative.as_os_str().is_empty() {
        return None;
    }
    let mut digest = Sha256::new();
    digest.update(b"emerald-storage-exclusion-relative-v1\0");
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        digest.update(relative.as_os_str().as_bytes());
    }
    #[cfg(not(unix))]
    digest.update(relative.to_string_lossy().as_bytes());
    Some(digest.finalize().into())
}

fn validate_document(
    document: &StorageExclusionDocument,
) -> Result<[u8; GENERATION_ID_BYTES], StorageExclusionError> {
    let schema_matches = match document.schema_version {
        SCHEMA_VERSION => document.path_records.is_empty(),
        PATH_SCHEMA_VERSION => !document.path_records.is_empty(),
        _ => false,
    };
    if !schema_matches || document.records.len() + document.path_records.len() > MAX_RECORDS {
        return Err(StorageExclusionError::InvalidStore);
    }
    let generation_id = decode_generation_id(&document.generation_id)?;
    validate_document_records(&document.records)?;
    let mut ids: HashSet<&str> = document
        .records
        .iter()
        .map(|record| record.exclusion_id.as_str())
        .collect();
    let mut paths = HashSet::with_capacity(document.path_records.len());
    for record in &document.path_records {
        validate_path_record(record).map_err(|_| StorageExclusionError::InvalidStore)?;
        if !ids.insert(record.exclusion_id.as_str()) || !paths.insert(record.path.as_str()) {
            return Err(StorageExclusionError::InvalidStore);
        }
    }
    Ok(generation_id)
}

/// A canonical absolute path: no `.` or `..`, no trailing slash, no NUL.
fn validate_path_record(record: &StoredPathExclusion) -> Result<(), StorageExclusionError> {
    let path = Path::new(&record.path);
    // `components()` drops `.` and a trailing slash, so the text must equal its components.
    let normalized = path.is_absolute()
        && record.path.len() <= MAX_PATH_BYTES
        && !record.path.contains('\0')
        && path.components().collect::<PathBuf>().as_os_str() == path.as_os_str()
        && path.components().all(|component| {
            matches!(
                component,
                std::path::Component::RootDir | std::path::Component::Normal(_)
            )
        });
    if !is_opaque_id(&record.exclusion_id)
        || !normalized
        || record.display_name.trim().is_empty()
        || record.display_name.chars().count() > MAX_SAFE_LABEL_CHARS
    {
        return Err(StorageExclusionError::InvalidRecord);
    }
    Ok(())
}

fn validate_legacy_document(
    document: &LegacyStorageExclusionDocument,
) -> Result<(), StorageExclusionError> {
    if document.schema_version != LEGACY_SCHEMA_VERSION || document.records.len() > MAX_RECORDS {
        return Err(StorageExclusionError::InvalidStore);
    }
    validate_document_records(&document.records)
}

fn validate_document_records(
    records: &[StoredStorageExclusion],
) -> Result<(), StorageExclusionError> {
    let mut exclusion_ids = HashSet::with_capacity(records.len());
    for record in records {
        validate_record(record)?;
        if !exclusion_ids.insert(record.exclusion_id.as_str()) {
            return Err(StorageExclusionError::InvalidStore);
        }
    }
    Ok(())
}

fn validate_record(record: &StoredStorageExclusion) -> Result<(), StorageExclusionError> {
    if !is_opaque_id(&record.exclusion_id)
        || record.safe_label.trim().is_empty()
        || record.safe_label.chars().count() > MAX_SAFE_LABEL_CHARS
    {
        return Err(StorageExclusionError::InvalidRecord);
    }
    Ok(())
}

fn records_generation(
    records: &[StoredStorageExclusion],
    path_records: &[StoredPathExclusion],
    generation_id: Option<[u8; GENERATION_ID_BYTES]>,
    stamp: Option<StoreFileStamp>,
) -> Result<[u8; 32], StorageExclusionError> {
    let mut digest = Sha256::new();
    digest.update(b"emerald-storage-exclusion-generation-v2\0");
    match (generation_id, stamp) {
        (None, None) if records.is_empty() && path_records.is_empty() => {
            digest.update(b"missing\0")
        }
        (Some(generation_id), Some(stamp)) => {
            let document = StorageExclusionDocument::new(generation_id, records, path_records);
            validate_document(&document)?;
            let serialized =
                serde_json::to_vec(&document).map_err(|_| StorageExclusionError::InvalidStore)?;
            digest.update(b"present\0");
            digest.update(generation_id);
            digest.update(serialized);
            #[cfg(unix)]
            {
                digest.update(stamp.device.to_le_bytes());
                digest.update(stamp.inode.to_le_bytes());
                digest.update(stamp.kind.to_le_bytes());
                digest.update(stamp.modified_seconds.to_le_bytes());
                digest.update(stamp.modified_nanoseconds.to_le_bytes());
            }
            digest.update(stamp.len.to_le_bytes());
        }
        _ => return Err(StorageExclusionError::InvalidStore),
    }
    Ok(digest.finalize().into())
}

fn decode_generation_id(value: &str) -> Result<[u8; GENERATION_ID_BYTES], StorageExclusionError> {
    if value.len() != GENERATION_ID_BYTES * 2
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(StorageExclusionError::InvalidStore);
    }
    let mut generation_id = [0_u8; GENERATION_ID_BYTES];
    hex::decode_to_slice(value, &mut generation_id)
        .map_err(|_| StorageExclusionError::InvalidStore)?;
    Ok(generation_id)
}

fn is_opaque_id(value: &str) -> bool {
    value.len() == OPAQUE_ID_BYTES * 2 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn random_opaque_id() -> Result<String, StorageExclusionError> {
    let mut random = [0_u8; OPAQUE_ID_BYTES];
    rand::rngs::OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| StorageExclusionError::EntropyUnavailable)?;
    Ok(hex::encode(random))
}

fn random_generation_id() -> Result<[u8; GENERATION_ID_BYTES], StorageExclusionError> {
    let mut random = [0_u8; GENERATION_ID_BYTES];
    rand::rngs::OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| StorageExclusionError::EntropyUnavailable)?;
    Ok(random)
}

fn read_document_no_follow(
    transaction: &StoreMutationLock,
) -> Result<Option<(ParsedStorageExclusionDocument, StoreFileStamp)>, StorageExclusionError> {
    let file = match open_at_no_follow(
        transaction.parent.as_raw_fd(),
        &transaction.store_name,
        libc::O_RDONLY,
        0,
    ) {
        Ok(file) => file,
        Err(error) if error.raw_os_error() == Some(libc::ENOENT) => return Ok(None),
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(StorageExclusionError::InvalidStore)
        }
        Err(_) => return Err(StorageExclusionError::Unavailable),
    };
    let opened = file
        .metadata()
        .map_err(|_| StorageExclusionError::Unavailable)?;
    if !opened.is_file() || opened.len() > MAX_STORE_BYTES {
        return Err(StorageExclusionError::InvalidStore);
    }
    let mut bytes = Vec::with_capacity(opened.len() as usize);
    (&file)
        .take(MAX_STORE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| StorageExclusionError::Unavailable)?;
    if bytes.len() as u64 > MAX_STORE_BYTES {
        return Err(StorageExclusionError::InvalidStore);
    }
    let refreshed = file
        .metadata()
        .map_err(|_| StorageExclusionError::Unavailable)?;
    if store_stamp(&opened) != store_stamp(&refreshed) {
        return Err(StorageExclusionError::Unavailable);
    }
    let document =
        serde_json::from_slice(&bytes).map_err(|_| StorageExclusionError::InvalidStore)?;
    Ok(Some((document, store_stamp(&opened))))
}

fn current_store_stamp(
    transaction: &StoreMutationLock,
) -> Result<Option<StoreFileStamp>, StorageExclusionError> {
    named_stamp_at(transaction.parent.as_raw_fd(), &transaction.store_name)
}

/// `<store>.lock` beside the store, created on first use. Opened through the folder
/// handle without following links, and only ever a regular file.
fn open_lock_file_at(parent: &File, store_name: &CStr) -> Result<File, StorageExclusionError> {
    let mut name = store_name.to_bytes().to_vec();
    name.extend_from_slice(b".lock");
    let name = CString::new(name).map_err(|_| StorageExclusionError::Unavailable)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600 as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(StorageExclusionError::Unavailable);
    }
    let file = unsafe { File::from_raw_fd(fd) };
    if !file
        .metadata()
        .map_err(|_| StorageExclusionError::Unavailable)?
        .is_file()
    {
        return Err(StorageExclusionError::Unavailable);
    }
    Ok(file)
}

fn named_stamp_at(
    parent_fd: RawFd,
    name: &CStr,
) -> Result<Option<StoreFileStamp>, StorageExclusionError> {
    let Some(by_name) = entry_stamp_at(parent_fd, name)? else {
        return Ok(None);
    };
    if by_name.kind != u32::from(libc::S_IFREG) {
        return Err(StorageExclusionError::InvalidStore);
    }
    let opened = opened_stamp_at(parent_fd, name)?;
    if opened != by_name {
        return Err(StorageExclusionError::Unavailable);
    }
    Ok(Some(opened))
}

fn entry_stamp_at(
    parent_fd: RawFd,
    name: &CStr,
) -> Result<Option<StoreFileStamp>, StorageExclusionError> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let status = unsafe {
        libc::fstatat(
            parent_fd,
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if status != 0 {
        return if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) {
            Ok(None)
        } else {
            Err(StorageExclusionError::Unavailable)
        };
    }
    let stat = unsafe { stat.assume_init() };
    let (modified_seconds, modified_nanoseconds) = stat_modified_time(&stat);
    Ok(Some(StoreFileStamp {
        device: stat.st_dev.try_into().unwrap_or(u64::MAX),
        inode: stat.st_ino,
        kind: u32::from(stat.st_mode & libc::S_IFMT),
        len: stat.st_size.try_into().unwrap_or(u64::MAX),
        modified_seconds,
        modified_nanoseconds,
    }))
}

fn stat_modified_time(stat: &libc::stat) -> (i64, i64) {
    (stat.st_mtime, stat.st_mtime_nsec)
}

fn store_stamp(metadata: &std::fs::Metadata) -> StoreFileStamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        StoreFileStamp {
            device: metadata.dev(),
            inode: metadata.ino(),
            kind: metadata.mode() & u32::from(libc::S_IFMT),
            len: metadata.len(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
        }
    }
    #[cfg(not(unix))]
    StoreFileStamp {
        len: metadata.len(),
    }
}

fn opened_stamp_at(parent_fd: RawFd, name: &CStr) -> Result<StoreFileStamp, StorageExclusionError> {
    let file = open_at_no_follow(parent_fd, name, libc::O_RDONLY, 0)
        .map_err(|_| StorageExclusionError::Unavailable)?;
    let metadata = file
        .metadata()
        .map_err(|_| StorageExclusionError::Unavailable)?;
    if !metadata.is_file() {
        return Err(StorageExclusionError::InvalidStore);
    }
    Ok(store_stamp(&metadata))
}

fn open_at_no_follow(
    parent_fd: RawFd,
    name: &CStr,
    flags: libc::c_int,
    mode: libc::mode_t,
) -> Result<File, std::io::Error> {
    let fd = unsafe {
        libc::openat(
            parent_fd,
            name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            libc::c_uint::from(mode),
        )
    };
    if fd < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

fn create_private_temp(
    transaction: &StoreMutationLock,
) -> Result<(File, CString), StorageExclusionError> {
    for _ in 0..MAX_ID_ATTEMPTS {
        let name = format!(".storage-exclusions-v1.tmp-{}", random_opaque_id()?);
        let name = CString::new(name).map_err(|_| StorageExclusionError::Unavailable)?;
        match open_at_no_follow(
            transaction.parent.as_raw_fd(),
            &name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            0o600,
        ) {
            Ok(file) => return Ok((file, name)),
            Err(error) if error.raw_os_error() == Some(libc::EEXIST) => continue,
            Err(_) => return Err(StorageExclusionError::Unavailable),
        }
    }
    Err(StorageExclusionError::EntropyUnavailable)
}

/// Remove only an entry that this transaction just placed at `name` through
/// an atomic descriptor-relative exchange. Callers must verify both sides of
/// that exchange before invoking this primitive.
fn unlink_exchanged_entry(
    transaction: &StoreMutationLock,
    name: &CStr,
) -> Result<(), StorageExclusionError> {
    let status = unsafe { libc::unlinkat(transaction.parent.as_raw_fd(), name.as_ptr(), 0) };
    if status != 0 {
        return Err(StorageExclusionError::Unavailable);
    }
    match entry_stamp_at(transaction.parent.as_raw_fd(), name)? {
        None => Ok(()),
        Some(_) => Err(StorageExclusionError::Unavailable),
    }
}

impl StoreMutationLock {
    fn acquire(path: &Path) -> Result<Self, StorageExclusionError> {
        if HOLDS_STORE_LOCK.with(std::cell::Cell::get) {
            return Err(StorageExclusionError::Busy);
        }
        #[cfg(test)]
        let wait = STORE_LOCK_WAIT_FOR_TEST
            .with(std::cell::Cell::get)
            .unwrap_or(STORE_LOCK_WAIT);
        #[cfg(not(test))]
        let wait = STORE_LOCK_WAIT;
        let deadline = std::time::Instant::now() + wait;
        let parent_path = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .ok_or(StorageExclusionError::Unavailable)?
            .to_path_buf();
        let store_name = path
            .file_name()
            .ok_or(StorageExclusionError::Unavailable)
            .and_then(|name| {
                CString::new(name.as_bytes()).map_err(|_| StorageExclusionError::Unavailable)
            })?;
        let parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&parent_path)
            .map_err(|_| StorageExclusionError::Unavailable)?;
        let lock = open_lock_file_at(&parent, &store_name)?;
        loop {
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                break;
            }
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EWOULDBLOCK) | Some(libc::EINTR)
                    if std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(STORE_LOCK_POLL)
                }
                Some(libc::EWOULDBLOCK) | Some(libc::EINTR) => {
                    return Err(StorageExclusionError::Busy)
                }
                _ => return Err(StorageExclusionError::Unavailable),
            }
        }
        // Taken after the store's own lock, so a wait on one store's file never holds up
        // the others; it is held only around this store's reads and writes.
        let process = loop {
            match PROCESS_STORAGE_EXCLUSION_LOCK.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::WouldBlock)
                    if std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(STORE_LOCK_POLL)
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    return Err(StorageExclusionError::Busy)
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    return Err(StorageExclusionError::Unavailable)
                }
            }
        };
        HOLDS_STORE_LOCK.with(|held| held.set(true));
        let transaction = Self {
            _process: process,
            parent,
            lock,
            parent_path,
            store_name,
        };
        transaction.validate_parent_path()?;
        Ok(transaction)
    }

    fn validate_parent_path(&self) -> Result<(), StorageExclusionError> {
        let lexical = std::fs::symlink_metadata(&self.parent_path)
            .map_err(|_| StorageExclusionError::Unavailable)?;
        let opened = self
            .parent
            .metadata()
            .map_err(|_| StorageExclusionError::Unavailable)?;
        if lexical.file_type().is_symlink()
            || !lexical.is_dir()
            || lexical.dev() != opened.dev()
            || lexical.ino() != opened.ino()
        {
            return Err(StorageExclusionError::Unavailable);
        }
        Ok(())
    }

    fn configured_destination_matches(&self, expected: StoreFileStamp) -> bool {
        let lexical_parent = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&self.parent_path);
        let Ok(lexical_parent) = lexical_parent else {
            return false;
        };
        let lexical_destination = named_stamp_at(lexical_parent.as_raw_fd(), &self.store_name)
            .ok()
            .flatten();
        let lexical_identity = lexical_parent.metadata();
        let opened_identity = self.parent.metadata();
        let same_parent = matches!(
            (lexical_identity, opened_identity),
            (Ok(lexical), Ok(opened))
                if lexical.is_dir()
                    && lexical.dev() == opened.dev()
                    && lexical.ino() == opened.ino()
        );
        same_parent
            && lexical_destination == Some(expected)
            && named_stamp_at(self.parent.as_raw_fd(), &self.store_name)
                .ok()
                .flatten()
                == Some(expected)
    }

    #[cfg(test)]
    fn display_path(&self, name: &CStr) -> PathBuf {
        self.parent_path
            .join(std::ffi::OsStr::from_bytes(name.to_bytes()))
    }

    fn sync_parent(&self) -> Result<(), StorageExclusionError> {
        self.parent
            .sync_all()
            .map_err(|_| StorageExclusionError::Unavailable)
    }
}

#[cfg(target_os = "macos")]
fn rename_at_no_replace(
    transaction: &StoreMutationLock,
    source: &CStr,
    destination: &CStr,
) -> Result<(), StorageExclusionError> {
    let status = unsafe {
        libc::renameatx_np(
            transaction.parent.as_raw_fd(),
            source.as_ptr(),
            transaction.parent.as_raw_fd(),
            destination.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(StorageExclusionError::Unavailable)
    }
}

#[cfg(target_os = "linux")]
fn rename_at_no_replace(
    transaction: &StoreMutationLock,
    source: &CStr,
    destination: &CStr,
) -> Result<(), StorageExclusionError> {
    let status = unsafe {
        libc::renameat2(
            transaction.parent.as_raw_fd(),
            source.as_ptr(),
            transaction.parent.as_raw_fd(),
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(StorageExclusionError::Unavailable)
    }
}

#[cfg(target_os = "macos")]
fn atomic_exchange_at(
    transaction: &StoreMutationLock,
    left: &CStr,
    right: &CStr,
) -> Result<(), StorageExclusionError> {
    let status = unsafe {
        libc::renameatx_np(
            transaction.parent.as_raw_fd(),
            left.as_ptr(),
            transaction.parent.as_raw_fd(),
            right.as_ptr(),
            libc::RENAME_SWAP,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(StorageExclusionError::Unavailable)
    }
}

#[cfg(target_os = "linux")]
fn atomic_exchange_at(
    transaction: &StoreMutationLock,
    left: &CStr,
    right: &CStr,
) -> Result<(), StorageExclusionError> {
    let status = unsafe {
        libc::renameat2(
            transaction.parent.as_raw_fd(),
            left.as_ptr(),
            transaction.parent.as_raw_fd(),
            right.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(StorageExclusionError::Unavailable)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rename_at_no_replace(
    _transaction: &StoreMutationLock,
    _source: &CStr,
    _destination: &CStr,
) -> Result<(), StorageExclusionError> {
    Err(StorageExclusionError::Unavailable)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn atomic_exchange_at(
    _transaction: &StoreMutationLock,
    _left: &CStr,
    _right: &CStr,
) -> Result<(), StorageExclusionError> {
    Err(StorageExclusionError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier, Mutex};

    /// The store's `.lock` file stays beside it by design; anything else is a leftover.
    fn entries_besides_lock_file(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .filter(|entry| {
                entry.as_ref().unwrap().file_name() != "storage-exclusions-v1.json.lock"
            })
            .count()
    }

    fn fixture_exclusion(safe_label: &str) -> StoredStorageExclusion {
        StoredStorageExclusion {
            exclusion_id: "11".repeat(24),
            root_fingerprint: [0x22; 32],
            relative_digest: [0x33; 32],
            safe_label: safe_label.to_owned(),
            created_unix_ms: 1,
        }
    }

    fn current_document(records: &[StoredStorageExclusion], generation_id: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 2,
            "generation_id": generation_id,
            "records": records,
        }))
        .unwrap()
    }

    fn legacy_document(records: &[StoredStorageExclusion]) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 1,
            "records": records,
        }))
        .unwrap()
    }

    // Purge `ExcludedPathsStore`: path keys, dates, no duplicates, survives a relaunch.

    #[test]
    fn path_exclusions_persist_without_duplicates_and_report_covered_children() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let mut store = StorageExclusionStore::with_path(path.clone());
        let folder = PathBuf::from("/Users/me/Movies/Archive");

        let added = store.add_path(folder.clone(), "Archive".into(), 7).unwrap();
        assert!(matches!(added, PathExclusionAdd::Added(_)), "{added:?}");
        let again = store.add_path(folder.clone(), "Archive".into(), 8).unwrap();
        assert!(matches!(again, PathExclusionAdd::Existing(_)), "{again:?}");
        let child = store
            .add_path(folder.join("2019/film.mov"), "film.mov".into(), 9)
            .unwrap();
        assert!(matches!(child, PathExclusionAdd::CoveredBy(_)), "{child:?}");

        let mut relaunched = StorageExclusionStore::with_path(path.clone());
        let records = relaunched.path_records().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].path, "/Users/me/Movies/Archive");
        assert_eq!(records[0].display_name, "Archive");
        assert_eq!(records[0].created_unix_ms, 7);
        let (set, _) = relaunched.path_snapshot().unwrap();
        assert!(set.covers(Path::new("/Users/me/Movies/Archive/2019/film.mov")));
        assert!(!set.covers(Path::new("/Users/me/Movies/Archived")));

        assert_eq!(relaunched.revoke(&records[0].exclusion_id), Ok(true));
        assert!(StorageExclusionStore::with_path(path)
            .path_records()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn existing_space_lens_exclusions_keep_working_and_the_list_stays_v2_until_a_path_is_added() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        std::fs::write(
            &path,
            current_document(&[fixture_exclusion("Secret.mov")], &"01".repeat(32)),
        )
        .unwrap();
        let mut store = StorageExclusionStore::with_path(path.clone());

        let before = store.snapshot_for_root(&[0x22; 32]).unwrap();
        assert!(before.relative_digests.contains(&[0x33; 32]));
        assert!(store.path_records().unwrap().is_empty());
        let unchanged: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            unchanged["schema_version"], 2,
            "reading never rewrites the list"
        );

        store
            .add_path(PathBuf::from("/Users/me/Keep"), "Keep".into(), 1)
            .unwrap();
        let after = store.snapshot_for_root(&[0x22; 32]).unwrap();
        assert!(after.relative_digests.contains(&[0x33; 32]));
        assert_ne!(before.generation, after.generation);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written["schema_version"], 3);
        assert_eq!(written["records"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn only_normalized_absolute_paths_are_stored() {
        let temp = tempfile::TempDir::new().unwrap();
        let mut store = StorageExclusionStore::with_path(temp.path().join("list.json"));
        for bad in [
            "Movies",
            "/Users/me/../other",
            "/Users/me/./x",
            "",
            "/Users/me/",
        ] {
            assert_eq!(
                store
                    .add_path(PathBuf::from(bad), "x".into(), 1)
                    .unwrap_err(),
                StorageExclusionError::InvalidRecord,
                "{bad:?}"
            );
        }
        assert_eq!(
            store
                .add_path(PathBuf::from("/Users/me/x"), " ".into(), 1)
                .unwrap_err(),
            StorageExclusionError::InvalidRecord
        );
    }

    #[test]
    fn an_unavailable_list_reports_failure_instead_of_success() {
        let mut store = StorageExclusionStore::unavailable();
        assert_eq!(
            store
                .add_path(PathBuf::from("/Users/me/Keep"), "Keep".into(), 1)
                .unwrap_err(),
            StorageExclusionError::Unavailable
        );
        assert!(store.path_snapshot().is_err());
    }

    #[test]
    fn committed_add_and_revoke_each_install_a_fresh_document_generation() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        std::fs::write(&path, current_document(&[], &"01".repeat(32))).unwrap();
        let mut store = StorageExclusionStore::with_path(path.clone());
        let initial = store.snapshot_for_root(&[0x22; 32]).unwrap().generation;

        let added = store
            .create([0x22; 32], [0x33; 32], "Secret.mov".into(), 1)
            .unwrap();
        let after_add = store.snapshot_for_root(&[0x22; 32]).unwrap().generation;
        assert_eq!(store.revoke(&added.exclusion_id), Ok(true));
        let after_revoke = store.snapshot_for_root(&[0x22; 32]).unwrap().generation;

        assert_ne!(initial, after_add);
        assert_ne!(after_add, after_revoke);
        assert_ne!(initial, after_revoke);
        let document: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(document["records"], serde_json::json!([]));
        assert_ne!(
            document["generation_id"],
            serde_json::json!("01".repeat(32))
        );
    }

    #[cfg(unix)]
    #[test]
    fn legacy_migration_preserves_every_record_in_restrictive_atomic_form() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let first = fixture_exclusion("First.mov");
        let mut second = fixture_exclusion("Second.pdf");
        second.exclusion_id = "22".repeat(24);
        second.relative_digest = [0x44; 32];
        std::fs::write(&path, legacy_document(&[first.clone(), second.clone()])).unwrap();
        let mut store = StorageExclusionStore::with_path(path.clone());

        let records = store.public_records_for_root(&[0x22; 32]).unwrap();

        assert_eq!(records, vec![first, second]);
        let migrated: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(migrated["schema_version"], 2);
        let generation_id = migrated["generation_id"].as_str().unwrap();
        assert_eq!(generation_id.len(), 64);
        assert!(generation_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        assert_eq!(migrated["records"].as_array().unwrap().len(), 2);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(entries_besides_lock_file(temp.path()), 1);
    }

    #[test]
    fn failed_legacy_migration_retains_the_exact_legacy_document() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let backup = temp.path().join("approved-legacy.backup");
        let legacy = legacy_document(&[fixture_exclusion("Secret.mov")]);
        std::fs::write(&path, &legacy).unwrap();
        let hook: StorageExclusionTestHook = {
            let path = path.clone();
            let backup = backup.clone();
            Arc::new(move |point, _| {
                if point == StorageExclusionTestPoint::BeforeReplace {
                    std::fs::rename(&path, &backup).unwrap();
                    std::fs::write(&path, b"replacement").unwrap();
                }
            })
        };
        let mut store = StorageExclusionStore::with_test_hook(path.clone(), hook);

        assert!(store.public_records_for_root(&[0x22; 32]).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"replacement");
        assert_eq!(std::fs::read(backup).unwrap(), legacy);
    }

    #[test]
    fn malformed_document_generation_fails_closed_without_rewriting_bytes() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let valid = current_document(&[fixture_exclusion("Secret.mov")], &"ab".repeat(32));
        std::fs::write(&path, valid).unwrap();
        let mut valid_store = StorageExclusionStore::with_path(path.clone());
        assert_eq!(
            valid_store
                .public_records_for_root(&[0x22; 32])
                .unwrap()
                .len(),
            1
        );

        for invalid_generation in ["ab".repeat(31), "AB".repeat(32), "gg".repeat(32)] {
            let malformed =
                current_document(&[fixture_exclusion("Secret.mov")], &invalid_generation);
            std::fs::write(&path, &malformed).unwrap();
            let mut malformed_store = StorageExclusionStore::with_path(path.clone());
            assert!(malformed_store
                .public_records_for_root(&[0x22; 32])
                .is_err());
            assert!(malformed_store
                .insert(fixture_exclusion("Other.mov"))
                .is_err());
            assert_eq!(std::fs::read(&path).unwrap(), malformed);
        }
    }

    #[test]
    fn document_generation_never_enters_public_or_debug_serialization() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let generation_id = "cd".repeat(32);
        std::fs::write(
            &path,
            current_document(&[fixture_exclusion("Secret.mov")], &generation_id),
        )
        .unwrap();
        let mut store = StorageExclusionStore::with_path(path);
        let records = store.public_records_for_root(&[0x22; 32]).unwrap();
        let public = crate::ffi::types::FfiStorageExclusion {
            exclusion_id: records[0].exclusion_id.clone(),
            safe_label: records[0].safe_label.clone(),
        };

        assert!(!format!("{records:?}").contains(&generation_id));
        assert!(!serde_json::to_string(&records)
            .unwrap()
            .contains(&generation_id));
        assert!(!format!("{public:?}").contains(&generation_id));
    }

    #[test]
    fn exclusion_store_persists_only_approved_private_fields() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let mut store = StorageExclusionStore::with_path(path.clone());
        store.insert(fixture_exclusion("Secret.mov")).unwrap();

        let raw = std::fs::read_to_string(path).unwrap();
        assert!(!raw.contains("/Users/fixture"));
        assert!(!raw.contains("Secret.mov/"));
        assert!(raw.contains("Secret.mov"));
        assert!(raw.contains("\"schema_version\":2"));
        let document: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(document["generation_id"].as_str().unwrap().len(), 64);
        assert!(!raw.contains("root_path"));
        assert!(!raw.contains("relative_path"));
        assert!(!raw.contains("device"));
        assert!(!raw.contains("inode"));
    }

    #[test]
    fn exclusion_is_scoped_to_exact_root_and_relative_item() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let mut store = StorageExclusionStore::with_path(path);
        store.insert(fixture_exclusion("Secret.mov")).unwrap();

        let mut reloaded = StorageExclusionStore::with_path(store.path.clone());
        assert!(reloaded.is_excluded(&[0x22; 32], &[0x33; 32]).unwrap());
        assert!(!reloaded.is_excluded(&[0x44; 32], &[0x33; 32]).unwrap());
        assert!(!reloaded.is_excluded(&[0x22; 32], &[0x55; 32]).unwrap());
    }

    #[test]
    fn malformed_store_fails_closed_without_clearing_persisted_bytes() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let malformed = b"{\"schema_version\":1,\"records\":[";
        std::fs::write(&path, malformed).unwrap();
        let mut store = StorageExclusionStore::with_path(path.clone());

        assert!(store.insert(fixture_exclusion("Other.mov")).is_err());
        assert!(store.public_records_for_root(&[0x22; 32]).is_err());
        assert!(store.revoke(&"11".repeat(24)).is_err());
        assert_eq!(std::fs::read(path).unwrap(), malformed);
    }

    #[test]
    fn exclusion_store_rejects_over_capacity_and_unsafe_records() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let mut records = Vec::new();
        for index in 0..=4096_u64 {
            records.push(serde_json::json!({
                "exclusion_id": format!("{index:048x}"),
                "root_fingerprint": vec![0_u8; 32],
                "relative_digest": vec![1_u8; 32],
                "safe_label": "item",
                "created_unix_ms": 1
            }));
        }
        std::fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1,
                "records": records
            }))
            .unwrap(),
        )
        .unwrap();
        let mut store = StorageExclusionStore::with_path(path.clone());
        assert!(store.public_records_for_root(&[0; 32]).is_err());
        assert!(store.insert(fixture_exclusion("Other.mov")).is_err());

        let fresh_path = temp.path().join("fresh-storage-exclusions-v1.json");
        let mut fresh = StorageExclusionStore::with_path(fresh_path);
        let mut invalid = fixture_exclusion(&"x".repeat(129));
        invalid.exclusion_id = "not-an-opaque-id".into();
        assert!(fresh.insert(invalid).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn exclusion_store_is_private_and_never_follows_store_symlinks() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let mut store = StorageExclusionStore::with_path(path.clone());
        store.insert(fixture_exclusion("Secret.mov")).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            entries_besides_lock_file(temp.path()),
            1,
            "atomic temp files must not remain"
        );

        let approved_backup = temp.path().join("approved-store.backup");
        std::fs::rename(&path, approved_backup).unwrap();
        let target = temp.path().join("outside.json");
        std::fs::write(&target, b"do-not-touch").unwrap();
        symlink(&target, &path).unwrap();
        let mut symlink_store = StorageExclusionStore::with_path(path);
        assert!(symlink_store
            .insert(fixture_exclusion("Other.mov"))
            .is_err());
        assert_eq!(std::fs::read(target).unwrap(), b"do-not-touch");
    }

    #[test]
    fn cross_process_lock_helper() {
        let Ok(path) = std::env::var("EMERALD_EXCLUSION_LOCK_TEST_STORE") else {
            return;
        };
        let ready = PathBuf::from(
            std::env::var("EMERALD_EXCLUSION_LOCK_TEST_READY").expect("ready marker"),
        );
        let release = PathBuf::from(
            std::env::var("EMERALD_EXCLUSION_LOCK_TEST_RELEASE").expect("release marker"),
        );
        let hook: StorageExclusionTestHook = Arc::new(move |point, _| {
            if point != StorageExclusionTestPoint::MutationLocked {
                return;
            }
            std::fs::write(&ready, b"locked").unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !release.exists() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "parent did not release cross-process store lock fixture"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        assert_eq!(
            StorageExclusionStore::with_test_hook(PathBuf::from(path), hook)
                .revoke(&"11".repeat(24)),
            Ok(true)
        );
    }

    #[test]
    fn concurrent_add_and_revoke_serialize_across_processes() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let ready = temp.path().join("child-ready");
        let release = temp.path().join("child-release");
        let mut seeded = StorageExclusionStore::with_path(path.clone());
        seeded.insert(fixture_exclusion("Seed.mov")).unwrap();

        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("ffi::storage_exclusions::tests::cross_process_lock_helper")
            .arg("--nocapture")
            .env("EMERALD_EXCLUSION_LOCK_TEST_STORE", &path)
            .env("EMERALD_EXCLUSION_LOCK_TEST_READY", &ready)
            .env("EMERALD_EXCLUSION_LOCK_TEST_RELEASE", &release)
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !ready.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "child did not acquire cross-process store lock"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        let (sent, received) = std::sync::mpsc::channel();
        let add_path = path.clone();
        let add = std::thread::spawn(move || {
            // This writer waits for as long as the child holds the lock, however slow the machine.
            STORE_LOCK_WAIT_FOR_TEST
                .with(|wait| wait.set(Some(std::time::Duration::from_secs(600))));
            let result = StorageExclusionStore::with_path(add_path).create(
                [0x22; 32],
                [0x44; 32],
                "Added.mov".into(),
                2,
            );
            sent.send(result).unwrap();
        });
        assert_eq!(
            received.recv_timeout(std::time::Duration::from_millis(250)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout),
            "second process instance must remain blocked while the first holds the store lock"
        );
        std::fs::write(&release, b"release").unwrap();
        let added = received
            .recv_timeout(std::time::Duration::from_secs(60))
            .unwrap();
        assert!(added.is_ok());
        add.join().unwrap();
        assert!(child.wait().unwrap().success());

        let mut reloaded = StorageExclusionStore::with_path(path);
        let records = reloaded.public_records_for_root(&[0x22; 32]).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].safe_label, "Added.mov");
    }

    /// Holds the store lock from a second process (`cross_process_lock_helper`) until released.
    fn hold_store_lock_in_child(path: &Path, dir: &Path) -> (std::process::Child, PathBuf) {
        let mut seeded = StorageExclusionStore::with_path(path.to_path_buf());
        seeded.insert(fixture_exclusion("Seed.mov")).unwrap();
        let (ready, release) = (dir.join("child-ready"), dir.join("child-release"));
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("ffi::storage_exclusions::tests::cross_process_lock_helper")
            .arg("--nocapture")
            .env("EMERALD_EXCLUSION_LOCK_TEST_STORE", path)
            .env("EMERALD_EXCLUSION_LOCK_TEST_READY", &ready)
            .env("EMERALD_EXCLUSION_LOCK_TEST_RELEASE", &release)
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !ready.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "child did not take the store lock"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        (child, release)
    }

    /// Runs `work` on its own thread, so a wait that never ends fails the test instead of hanging
    /// it. Only a hang fails it (one minute), never a slow machine.
    fn within<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(work());
        });
        received
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("the exclusion store waited instead of answering")
    }

    /// The owner-evidence store locks this folder while it saves (the Applications scan
    /// hung on it): the list must never wait on another store's lock.
    #[test]
    fn the_list_never_waits_on_the_folder_lock_other_app_state_holds() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let folder = File::open(temp.path()).unwrap();
        assert_eq!(unsafe { libc::flock(folder.as_raw_fd(), libc::LOCK_EX) }, 0);
        let read = within(move || {
            StorageExclusionStore::with_path(path)
                .path_snapshot()
                .is_ok()
        });
        assert!(read);
    }

    #[test]
    fn a_nested_store_lock_on_one_thread_fails_at_once() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        // This thread would wait ten minutes for a lock, so only a refusal that never waits
        // answers within the minute `within` allows.
        let nested = within(move || {
            STORE_LOCK_WAIT_FOR_TEST
                .with(|wait| wait.set(Some(std::time::Duration::from_secs(600))));
            let _held = StoreMutationLock::acquire(&path).unwrap();
            StorageExclusionStore::with_path(path.clone())
                .path_snapshot()
                .err()
        });
        assert_eq!(nested, Some(StorageExclusionError::Busy));
    }

    #[test]
    fn a_list_another_process_holds_times_out_and_cleanup_stays_refused() {
        use crate::cleaner::user_exclusions::{
            check, install_for_this_thread, stamp_now, ExclusionStamp,
        };
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let (mut child, release) = hold_store_lock_in_child(&path, temp.path());

        // The child holds the lock until released below, so the read returns only by giving up.
        let reader = path.clone();
        let read_failed = within(move || {
            StorageExclusionStore::with_path(reader)
                .path_snapshot()
                .is_err()
        });
        let source = path.clone();
        let (stamp, refused) = within(move || {
            install_for_this_thread(Some(Arc::new(StoreExclusionSource::new(source))));
            let stamp = stamp_now();
            (
                stamp,
                check(stamp, &[Path::new("/Users/me/file.mov")]).is_err(),
            )
        });
        std::fs::write(&release, b"release").unwrap();
        assert!(child.wait().unwrap().success());

        assert!(read_failed, "a busy list is an error, never an empty list");
        assert_eq!(stamp, ExclusionStamp::Unreadable);
        assert!(refused, "cleanup fails closed while the list can't be read");
        assert!(StorageExclusionStore::with_path(path)
            .path_snapshot()
            .is_ok());
    }

    #[cfg(feature = "app-store")]
    #[test]
    fn exclusion_reads_report_a_busy_list_as_an_error_not_as_empty() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let (mut child, release) = hold_store_lock_in_child(&path, temp.path());
        let engine_path = path.clone();
        let listed = within(move || {
            crate::ffi::EmeraldEngine::with_exclusion_store_for_tests(engine_path)
                .list_exclusions()
                .is_err()
        });
        std::fs::write(&release, b"release").unwrap();
        assert!(child.wait().unwrap().success());
        assert!(listed);
    }

    #[test]
    fn concurrent_add_and_revoke_do_not_lose_either_mutation() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let mut seeded = StorageExclusionStore::with_path(path.clone());
        seeded.insert(fixture_exclusion("Seed.mov")).unwrap();

        let barrier = Arc::new(Barrier::new(2));
        let hook: StorageExclusionTestHook = {
            let barrier = Arc::clone(&barrier);
            Arc::new(move |point, _| {
                if point == StorageExclusionTestPoint::MutationReady {
                    barrier.wait();
                }
            })
        };
        let add_path = path.clone();
        let add_hook = Arc::clone(&hook);
        let add = std::thread::spawn(move || {
            StorageExclusionStore::with_test_hook(add_path, add_hook).create(
                [0x22; 32],
                [0x44; 32],
                "Added.mov".into(),
                2,
            )
        });
        let revoke_path = path.clone();
        let revoke = std::thread::spawn(move || {
            StorageExclusionStore::with_test_hook(revoke_path, hook).revoke(&"11".repeat(24))
        });

        assert!(add.join().unwrap().is_ok());
        assert_eq!(revoke.join().unwrap(), Ok(true));
        let mut reloaded = StorageExclusionStore::with_path(path);
        let records = reloaded.public_records_for_root(&[0x22; 32]).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].safe_label, "Added.mov");
    }

    #[test]
    fn destination_swap_is_rejected_without_overwriting_replacement() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let backup = temp.path().join("approved-store.backup");
        let mut seeded = StorageExclusionStore::with_path(path.clone());
        seeded.insert(fixture_exclusion("Seed.mov")).unwrap();

        let hook: StorageExclusionTestHook = {
            let path = path.clone();
            Arc::new(move |point, _| {
                if point == StorageExclusionTestPoint::BeforeReplace {
                    std::fs::rename(&path, &backup).unwrap();
                    std::fs::write(&path, b"attacker-replacement").unwrap();
                }
            })
        };
        let result = StorageExclusionStore::with_test_hook(path.clone(), hook).create(
            [0x22; 32],
            [0x44; 32],
            "Added.mov".into(),
            2,
        );

        assert_eq!(result, Err(StorageExclusionError::Unavailable));
        assert_eq!(std::fs::read(path).unwrap(), b"attacker-replacement");
    }

    #[test]
    fn parent_replacement_after_final_validation_fails_and_restores_descriptor_store() {
        let temp = tempfile::TempDir::new().unwrap();
        let configured_parent = temp.path().join("configured");
        let detached_parent = temp.path().join("detached-approved-parent");
        std::fs::create_dir(&configured_parent).unwrap();
        let path = configured_parent.join("storage-exclusions-v1.json");
        let mut seeded = StorageExclusionStore::with_path(path.clone());
        seeded.insert(fixture_exclusion("Seed.mov")).unwrap();

        let hook: StorageExclusionTestHook = {
            let configured_parent = configured_parent.clone();
            let detached_parent = detached_parent.clone();
            Arc::new(move |point, _| {
                if point == StorageExclusionTestPoint::AfterFinalPrecommitValidation {
                    std::fs::rename(&configured_parent, &detached_parent).unwrap();
                    std::fs::create_dir(&configured_parent).unwrap();
                    std::fs::write(
                        configured_parent.join("storage-exclusions-v1.json"),
                        b"attacker-store",
                    )
                    .unwrap();
                }
            })
        };
        let result = StorageExclusionStore::with_test_hook(path.clone(), hook).create(
            [0x22; 32],
            [0x44; 32],
            "Added.mov".into(),
            2,
        );

        assert_eq!(result, Err(StorageExclusionError::Unavailable));
        assert_eq!(std::fs::read(path).unwrap(), b"attacker-store");
        let mut restored =
            StorageExclusionStore::with_path(detached_parent.join("storage-exclusions-v1.json"));
        let records = restored.public_records_for_root(&[0x22; 32]).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].safe_label, "Seed.mov");
    }

    #[test]
    fn failed_private_temp_cleanup_reports_failure_and_retains_replacement() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let backup = temp.path().join("approved-store.backup");
        let temp_backup = temp.path().join("approved-temp.backup");
        let replacement_path = Arc::new(Mutex::new(None));
        let mut seeded = StorageExclusionStore::with_path(path.clone());
        seeded.insert(fixture_exclusion("Seed.mov")).unwrap();

        let hook: StorageExclusionTestHook = {
            let path = path.clone();
            let replacement_path = Arc::clone(&replacement_path);
            Arc::new(move |point, temp_path| match point {
                StorageExclusionTestPoint::BeforeReplace => {
                    std::fs::rename(&path, &backup).unwrap();
                    std::fs::write(&path, b"attacker-store").unwrap();
                }
                StorageExclusionTestPoint::BeforeTempCleanup => {
                    std::fs::rename(temp_path, &temp_backup).unwrap();
                    std::fs::write(temp_path, b"attacker-temp-replacement").unwrap();
                    *replacement_path.lock().unwrap() = Some(temp_path.to_path_buf());
                }
                StorageExclusionTestPoint::MutationReady
                | StorageExclusionTestPoint::MutationLocked
                | StorageExclusionTestPoint::AfterFinalPrecommitValidation
                | StorageExclusionTestPoint::AfterTempIdentityVerification => {}
            })
        };
        let result = StorageExclusionStore::with_test_hook(path, hook).create(
            [0x22; 32],
            [0x44; 32],
            "Added.mov".into(),
            2,
        );

        assert_eq!(result, Err(StorageExclusionError::Unavailable));
        let replacement_path = replacement_path.lock().unwrap().clone().unwrap();
        assert_eq!(
            std::fs::read(replacement_path).unwrap(),
            b"attacker-temp-replacement"
        );
    }

    #[test]
    fn temp_replacement_after_identity_verification_survives_cleanup_failure() {
        let temp = tempfile::TempDir::new().unwrap();
        let path = temp.path().join("storage-exclusions-v1.json");
        let backup = temp.path().join("approved-store.backup");
        let temp_backup = temp.path().join("post-verification-temp.backup");
        let replacement_path = Arc::new(Mutex::new(None));
        let replaced = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut seeded = StorageExclusionStore::with_path(path.clone());
        seeded.insert(fixture_exclusion("Seed.mov")).unwrap();

        let hook: StorageExclusionTestHook = {
            let path = path.clone();
            let replacement_path = Arc::clone(&replacement_path);
            let replaced = Arc::clone(&replaced);
            Arc::new(move |point, temp_path| match point {
                StorageExclusionTestPoint::BeforeReplace => {
                    std::fs::rename(&path, &backup).unwrap();
                    std::fs::write(&path, b"attacker-store").unwrap();
                }
                StorageExclusionTestPoint::AfterTempIdentityVerification
                    if !replaced.swap(true, std::sync::atomic::Ordering::SeqCst) =>
                {
                    std::fs::rename(temp_path, &temp_backup).unwrap();
                    std::fs::write(temp_path, b"post-verification-replacement").unwrap();
                    *replacement_path.lock().unwrap() = Some(temp_path.to_path_buf());
                }
                StorageExclusionTestPoint::MutationReady
                | StorageExclusionTestPoint::MutationLocked
                | StorageExclusionTestPoint::AfterFinalPrecommitValidation
                | StorageExclusionTestPoint::BeforeTempCleanup
                | StorageExclusionTestPoint::AfterTempIdentityVerification => {}
            })
        };
        let result = StorageExclusionStore::with_test_hook(path, hook).create(
            [0x22; 32],
            [0x44; 32],
            "Added.mov".into(),
            2,
        );

        assert_eq!(result, Err(StorageExclusionError::Unavailable));
        let replacement_path = replacement_path.lock().unwrap().clone().unwrap();
        assert_eq!(
            std::fs::read(replacement_path).unwrap(),
            b"post-verification-replacement"
        );
    }
}
