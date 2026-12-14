//! Items Emerald moved to the Trash, and putting one back on the user's request. This is
//! separate from stage recovery: these moves completed, and the Trash gave each item a
//! location that was recorded at the time.
use super::*;
use crate::cleaner::recovery_ledger::{self as ledger, TrashRecord};
use crate::ffi::types::{FfiTrashRecord, FfiTrashRecordStatus, FfiTrashRestoreOutcome};
use crate::scanner::selected_dev_junk::open_relative;
use std::ffi::{CString, OsStr};
use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Component;

/// Most records listed; older ones stay in the ledger until compaction.
const LISTED: usize = 200;

/// One restore at a time, so a repeated request finds the record already restored.
static RESTORE: Mutex<()> = Mutex::new(());

fn denied() -> EmeraldError {
    EmeraldError::PermissionDenied {
        msg: "This Trash record is unavailable or was already restored".into(),
    }
}

fn same_item(record: &TrashRecord, device: u64, inode: u64, mode: u32) -> bool {
    let kind = mode & libc::S_IFMT as u32;
    device == record.device
        && inode == record.inode
        && kind
            == if record.directory {
                libc::S_IFDIR as u32
            } else {
                libc::S_IFREG as u32
            }
}

fn status(record: &TrashRecord) -> FfiTrashRecordStatus {
    if record.restored {
        return FfiTrashRecordStatus::Restored;
    }
    match std::fs::symlink_metadata(&record.trash_path) {
        Ok(m) if same_item(record, m.dev(), m.ino(), m.mode()) => FfiTrashRecordStatus::InTrash,
        Ok(_) => FfiTrashRecordStatus::DifferentItem,
        Err(error) if error.kind() == ErrorKind::NotFound => FfiTrashRecordStatus::NotInTrash,
        Err(_) => FfiTrashRecordStatus::NotReachable,
    }
}

fn stat_at(dir: &std::fs::File, name: &CString) -> std::io::Result<libc::stat> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let status = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if status == 0 {
        Ok(unsafe { stat.assume_init() })
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn matches_stat(record: &TrashRecord, stat: &libc::stat) -> bool {
    same_item(record, stat.st_dev as u64, stat.st_ino, stat.st_mode as u32)
}

fn c_name(name: &OsStr) -> Option<CString> {
    CString::new(name.as_bytes()).ok()
}

#[uniffi::export]
impl EmeraldEngine {
    /// Items Emerald moved to the Trash, newest first, each checked against its recorded
    /// Trash location now. Only moves recorded with that location are listed.
    pub fn trash_history_records(&self) -> Vec<FfiTrashRecord> {
        ledger::trash_records(LISTED)
            .iter()
            .map(|record| FfiTrashRecord {
                id: record.id.clone(),
                original_path: record.original_path.display().to_string(),
                trash_path: record.trash_path.display().to_string(),
                moved_at: record.moved_at,
                is_directory: record.directory,
                logical_size: record.bytes,
                status: status(record),
            })
            .collect()
    }

    /// Puts one recorded item back where it was, only if it is still the same object, the
    /// original name is free, and the chosen folder permission covers the original place.
    pub fn restore_trashed_item(
        &self,
        authority_id: String,
        record_id: String,
    ) -> Result<FfiTrashRestoreOutcome, EmeraldError> {
        let _one = RESTORE.lock().unwrap_or_else(|p| p.into_inner());
        let record = ledger::open_trash_record(&record_id).ok_or_else(denied)?;
        let root = self.resolve_selected_root(&authority_id)?;
        Ok(restore(&root, &record))
    }
}

fn restore(root: &SelectedRootLease, record: &TrashRecord) -> FfiTrashRestoreOutcome {
    use FfiTrashRestoreOutcome::*;
    if crate::cleaner::mutation_lock::is_locked() {
        return Failed;
    }
    let Ok(relative) = record.original_path.strip_prefix(root.path()) else {
        return OutsideFolder;
    };
    let (Some(parent), Some(name)) = (relative.parent(), relative.file_name()) else {
        return OutsideFolder;
    };
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
    {
        return OutsideFolder;
    }
    // Opened component by component without following links.
    let destination = match open_relative(root.handle(), parent) {
        Ok(Some(dir)) if dir.metadata().is_ok_and(|m| m.is_dir()) => dir,
        _ => return OutsideFolder,
    };
    let (Some(name), Some(trash_dir), Some(trash_name)) = (
        c_name(name),
        record.trash_path.parent(),
        record.trash_path.file_name().and_then(c_name),
    ) else {
        return Failed;
    };
    match stat_at(&destination, &name) {
        Ok(_) => return OriginalOccupied,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Failed,
    }
    let trash = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(trash_dir)
    {
        Ok(dir) => dir,
        Err(error) if error.kind() == ErrorKind::NotFound => return NotInTrash,
        Err(_) => return NotReachable,
    };
    match stat_at(&trash, &trash_name) {
        Ok(stat) if matches_stat(record, &stat) => {}
        Ok(_) => return DifferentItem,
        Err(error) if error.kind() == ErrorKind::NotFound => return NotInTrash,
        Err(_) => return NotReachable,
    }
    match crate::cleaner::rename_at_no_replace(
        trash.as_raw_fd(),
        &trash_name,
        destination.as_raw_fd(),
        &name,
    ) {
        Ok(()) => {}
        Err(error) if error.raw_os_error() == Some(libc::EEXIST) => return OriginalOccupied,
        Err(error) if matches!(error.raw_os_error(), Some(libc::EPERM | libc::EACCES)) => {
            return NotReachable
        }
        Err(_) => return Failed,
    }
    // Something swapped in between the check and the move goes straight back.
    match stat_at(&destination, &name) {
        Ok(stat) if matches_stat(record, &stat) => {
            ledger::record_restored(&record.id);
            Restored
        }
        _ => {
            let _ = crate::cleaner::rename_at_no_replace(
                destination.as_raw_fd(),
                &name,
                trash.as_raw_fd(),
                &trash_name,
            );
            DifferentItem
        }
    }
}
