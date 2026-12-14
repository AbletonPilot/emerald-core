//! Best-effort available-capacity measurements grouped by affected volume.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

#[derive(Debug)]
struct VolumeSample {
    mount_path: PathBuf,
    available_bytes: u64,
}

/// One pre-mutation available-capacity sample for every affected device.
///
/// Capture is deliberately best-effort: any unavailable device sample makes
/// the aggregate unavailable instead of turning missing data into a measured
/// zero or a partial total.
#[derive(Debug)]
pub(crate) struct VolumeCapacitySnapshot {
    volumes: BTreeMap<u64, VolumeSample>,
}

impl VolumeCapacitySnapshot {
    pub(crate) fn capture<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Option<Self> {
        #[cfg(not(unix))]
        {
            let _ = paths;
            None
        }

        #[cfg(unix)]
        {
            let mut volumes = BTreeMap::new();
            for path in paths {
                let metadata = std::fs::symlink_metadata(path).ok()?;
                let device = metadata.dev();
                if volumes.contains_key(&device) {
                    continue;
                }
                let mount_path = mount_path_for(path, device)?;
                let available_bytes = available_bytes(&mount_path)?;
                volumes.insert(
                    device,
                    VolumeSample {
                        mount_path,
                        available_bytes,
                    },
                );
            }
            (!volumes.is_empty()).then_some(Self { volumes })
        }
    }

    /// Re-sample each original volume once and return only positive capacity
    /// growth. Filesystem noise may reduce available capacity concurrently;
    /// negative deltas are therefore clamped to zero.
    pub(crate) fn available_delta(&self) -> Option<u64> {
        let mut total = 0_u64;
        for sample in self.volumes.values() {
            let after = available_bytes(&sample.mount_path)?;
            total = total.saturating_add(after.saturating_sub(sample.available_bytes));
        }
        Some(total)
    }
}

#[cfg(unix)]
fn mount_path_for(path: &Path, device: u64) -> Option<PathBuf> {
    let mut current = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()?.to_path_buf()
    };
    loop {
        let parent = match current.parent() {
            Some(parent) if parent != current => parent,
            _ => break,
        };
        match std::fs::metadata(parent) {
            Ok(metadata) if metadata.dev() == device => current = parent.to_path_buf(),
            _ => break,
        }
    }
    Some(current)
}

#[cfg(unix)]
fn available_bytes(path: &Path) -> Option<u64> {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `path` is NUL-terminated and `stats` points to writable storage.
    if unsafe { libc::statfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: a successful `statfs` initialized the output structure.
    let stats = unsafe { stats.assume_init() };
    let blocks = u128::from(stats.f_bavail);
    let block_size = u128::from(stats.f_bsize);
    let available = blocks.saturating_mul(block_size);
    Some(available.min(u64::MAX as u128) as u64)
}

#[cfg(not(unix))]
fn available_bytes(_path: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_multiple_targets_on_one_volume() {
        let temp = tempfile::TempDir::new().unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        std::fs::write(&first, b"one").unwrap();
        std::fs::write(&second, b"two").unwrap();

        let snapshot = VolumeCapacitySnapshot::capture([first.as_path(), second.as_path()])
            .expect("fixture volume is measurable");

        assert_eq!(snapshot.volumes.len(), 1);
        assert!(snapshot.available_delta().is_some());
    }
}
