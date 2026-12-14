//! iOS / iPadOS device backup scanner
//!
//! Finds local device backups under
//! `~/Library/Application Support/MobileSync/Backup`. Each backup is a full
//! device snapshot that routinely reaches tens of GB and is never pruned
//! automatically — stale backups for devices you no longer sync pile up
//! indefinitely. This is one of the largest, most overlooked reclaimable
//! categories on a Mac that has ever synced an iPhone/iPad.
//!
//! Detection reads each backup's `Info.plist` / `Manifest.plist` for the
//! device name, iOS version, last-backup date, and encryption state so the UI
//! can show *which* device a backup belongs to (the on-disk folder is an opaque
//! UDID). Every field is best-effort: a partial or corrupt backup still occupies
//! space and is still removable, so it is reported with whatever metadata reads.
//!
//! GUI removal routes through the engine's identity-bound cleanup preview.
//! The backup directory is also TCC-protected on modern macOS; an unreadable
//! root yields an empty result rather than an error (no Full Disk Access needed
//! to *fail safe*).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info};

/// A single on-disk iOS/iPadOS device backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IosBackup {
    /// Absolute path to the backup directory (named by device UDID).
    pub path: PathBuf,
    /// User-assigned device name (`Info.plist` "Device Name"), when present.
    pub device_name: Option<String>,
    /// Stable hardware identity from backup metadata, never the display name.
    /// `None` means the backup must be treated as ambiguous by bulk selection.
    pub device_id: Option<String>,
    /// Hardware model identifier, e.g. "iPhone15,2" (`Info.plist` "Product Type").
    pub product_type: Option<String>,
    /// OS version at backup time, e.g. "17.1.1" (`Info.plist` "Product Version").
    pub ios_version: Option<String>,
    /// Last-backup time as seconds since the Unix epoch, when known.
    pub last_backup_unix: Option<u64>,
    /// Total bytes occupied by the backup directory tree.
    pub size: u64,
    /// Whether the backup is encrypted (`Manifest.plist` "IsEncrypted").
    pub is_encrypted: bool,
}

/// Result of an iOS-backup scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IosBackupResult {
    /// One entry per backup directory, largest first.
    pub items: Vec<IosBackup>,
    /// Total reclaimable bytes across all backups.
    pub total_size: u64,
}

/// Scanner for local iOS/iPadOS device backups.
#[derive(Debug, Clone, Default)]
pub struct IosBackupScanner;

impl IosBackupScanner {
    pub fn new() -> Self {
        Self
    }

    /// Default backup location for the current user.
    fn default_root() -> Option<PathBuf> {
        crate::home_dir().map(|h| h.join("Library/Application Support/MobileSync/Backup"))
    }

    /// Scan the current user's MobileSync backup directory.
    ///
    /// Returns an empty result (not an error) when the directory is absent or
    /// unreadable — the latter happens without Full Disk Access, and a scanner
    /// must never require sudo/TCC to fail safe.
    pub fn scan(&self) -> Result<IosBackupResult> {
        info!("Scanning for iOS device backups");
        let Some(root) = Self::default_root() else {
            return Ok(IosBackupResult {
                items: Vec::new(),
                total_size: 0,
            });
        };
        Ok(self.scan_in(&root))
    }

    /// Testable core: scan every backup directory directly under `root`.
    ///
    /// Each immediate subdirectory is treated as one backup. Factored out so
    /// unit tests can stage a fake backup tree under a `TempDir`.
    pub fn scan_in(&self, root: &Path) -> IosBackupResult {
        let Ok(entries) = std::fs::read_dir(root) else {
            debug!("iOS backup root absent or unreadable: {:?}", root);
            return IosBackupResult {
                items: Vec::new(),
                total_size: 0,
            };
        };

        let mut items: Vec<IosBackup> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .map(|dir| Self::read_backup(&dir))
            .collect();

        // Largest first so the UI leads with the biggest reclaim.
        items.sort_by_key(|b| std::cmp::Reverse(b.size));
        let total_size = items.iter().map(|b| b.size).sum();

        info!(
            "iOS backup scan complete: {} backup(s), {}",
            items.len(),
            crate::utils::format_bytes(total_size)
        );

        IosBackupResult { items, total_size }
    }

    /// Read one backup directory into an [`IosBackup`], pulling metadata from
    /// `Info.plist` / `Manifest.plist` / `Status.plist` best-effort.
    fn read_backup(dir: &Path) -> IosBackup {
        let info = plist_dict(&dir.join("Info.plist"));
        let manifest = plist_dict(&dir.join("Manifest.plist"));

        let device_name = info
            .as_ref()
            .and_then(|d| plist_string(d, "Device Name"))
            .or_else(|| info.as_ref().and_then(|d| plist_string(d, "Display Name")));
        let device_id = info
            .as_ref()
            .and_then(|d| plist_nonempty_string(d, "Target Identifier"))
            .or_else(|| {
                info.as_ref()
                    .and_then(|d| plist_nonempty_string(d, "Unique Identifier"))
            });
        let product_type = info.as_ref().and_then(|d| plist_string(d, "Product Type"));
        let ios_version = info
            .as_ref()
            .and_then(|d| plist_string(d, "Product Version"));

        // Date sources, most-authoritative first: Info "Last Backup Date",
        // then Manifest "Date", then Status.plist "Date", then folder mtime.
        let last_backup_unix = info
            .as_ref()
            .and_then(|d| plist_date_unix(d, "Last Backup Date"))
            .or_else(|| manifest.as_ref().and_then(|d| plist_date_unix(d, "Date")))
            .or_else(|| {
                plist_dict(&dir.join("Status.plist")).and_then(|d| plist_date_unix(&d, "Date"))
            })
            .or_else(|| dir_mtime_unix(dir));

        let is_encrypted = manifest
            .as_ref()
            .and_then(|d| plist_bool(d, "IsEncrypted"))
            .unwrap_or(false);

        let size = crate::utils::calculate_dir_size(dir);

        IosBackup {
            path: dir.to_path_buf(),
            device_name,
            device_id,
            product_type,
            ios_version,
            last_backup_unix,
            size,
            is_encrypted,
        }
    }
}

/// Load a plist file as a dictionary value, or `None` if missing/unreadable/not
/// a dictionary.
fn plist_dict(path: &Path) -> Option<plist::Dictionary> {
    let value = plist::Value::from_file(path).ok()?;
    value.into_dictionary()
}

fn plist_string(dict: &plist::Dictionary, key: &str) -> Option<String> {
    dict.get(key)
        .and_then(|v| v.as_string())
        .map(str::to_string)
}

fn plist_nonempty_string(dict: &plist::Dictionary, key: &str) -> Option<String> {
    plist_string(dict, key).and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

fn plist_bool(dict: &plist::Dictionary, key: &str) -> Option<bool> {
    dict.get(key).and_then(plist::Value::as_boolean)
}

/// Convert a plist date field to seconds since the Unix epoch.
fn plist_date_unix(dict: &plist::Dictionary, key: &str) -> Option<u64> {
    let date = dict.get(key)?.as_date()?;
    let st: SystemTime = date.into();
    st.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// Directory modification time as seconds since the Unix epoch (date fallback).
fn dir_mtime_unix(dir: &Path) -> Option<u64> {
    let modified = std::fs::metadata(dir).ok()?.modified().ok()?;
    modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// XML plist with `<dict>` body. `body` is the inner key/value markup.
    fn write_plist(path: &Path, body: &str) {
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\"><dict>{body}</dict></plist>"
        );
        fs::write(path, xml).unwrap();
    }

    /// Stage a backup dir under `root` with the given UDID, plists, and a blob
    /// of `bytes` so the directory has a measurable size.
    fn stage_backup(
        root: &Path,
        udid: &str,
        info_body: &str,
        manifest_body: &str,
        bytes: usize,
    ) -> PathBuf {
        let dir = root.join(udid);
        fs::create_dir_all(&dir).unwrap();
        write_plist(&dir.join("Info.plist"), info_body);
        write_plist(&dir.join("Manifest.plist"), manifest_body);
        fs::write(dir.join("Manifest.db"), vec![0u8; bytes]).unwrap();
        dir
    }

    #[test]
    fn missing_root_yields_empty() {
        let result = IosBackupScanner::new().scan_in(Path::new("/nonexistent/MobileSync/Backup"));
        assert!(result.items.is_empty());
        assert_eq!(result.total_size, 0);
    }

    #[test]
    fn reads_metadata_and_sums_sizes() {
        let root = tempfile::TempDir::new().unwrap();
        stage_backup(
            root.path(),
            "00008110-AAA",
            "<key>Device Name</key><string>Jun's iPhone</string>\
             <key>Product Type</key><string>iPhone15,2</string>\
             <key>Product Version</key><string>17.1.1</string>\
             <key>Last Backup Date</key><date>2024-01-15T10:30:00Z</date>",
            "<key>IsEncrypted</key><true/>",
            2000,
        );
        stage_backup(
            root.path(),
            "00008120-BBB",
            "<key>Device Name</key><string>Old iPad</string>",
            "<key>IsEncrypted</key><false/>",
            500,
        );

        let result = IosBackupScanner::new().scan_in(root.path());

        assert_eq!(result.items.len(), 2);
        // total_size is the sum of per-backup sizes (each = blob + its plists).
        assert_eq!(
            result.total_size,
            result.items.iter().map(|b| b.size).sum::<u64>()
        );
        // Largest-first ordering: the 2000-byte-blob backup sorts ahead.
        let first = &result.items[0];
        assert_eq!(first.device_name.as_deref(), Some("Jun's iPhone"));
        assert_eq!(first.product_type.as_deref(), Some("iPhone15,2"));
        assert_eq!(first.ios_version.as_deref(), Some("17.1.1"));
        assert!(first.is_encrypted);
        assert!(
            first.last_backup_unix.is_some(),
            "date parsed from Info.plist"
        );
        assert!(
            first.size >= 2000,
            "size includes the 2000-byte blob plus plists"
        );

        let second = &result.items[1];
        assert_eq!(second.device_name.as_deref(), Some("Old iPad"));
        assert!(!second.is_encrypted);
        assert!(first.size > second.size, "largest backup sorts first");
    }

    #[test]
    fn stable_device_identity_comes_from_backup_metadata_not_display_name() {
        let root = tempfile::TempDir::new().unwrap();
        stage_backup(
            root.path(),
            "archive-a",
            "<key>Device Name</key><string>iPhone</string>\
             <key>Target Identifier</key><string>device-a</string>",
            "",
            10,
        );
        stage_backup(
            root.path(),
            "archive-b",
            "<key>Device Name</key><string>iPhone</string>\
             <key>Unique Identifier</key><string>device-b</string>",
            "",
            10,
        );

        let result = IosBackupScanner::new().scan_in(root.path());
        let identities: std::collections::HashSet<_> = result
            .items
            .iter()
            .map(|item| item.device_id.as_deref())
            .collect();

        assert_eq!(identities, [Some("device-a"), Some("device-b")].into());
    }

    #[test]
    fn backup_without_plists_still_reported_with_size() {
        let root = tempfile::TempDir::new().unwrap();
        // A directory with no Info/Manifest plist (partial/corrupt backup) still
        // occupies space and is removable — report it with None metadata.
        let dir = root.path().join("00008130-CCC");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("blob.bin"), vec![0u8; 1024]).unwrap();

        let result = IosBackupScanner::new().scan_in(root.path());

        assert_eq!(result.items.len(), 1);
        let item = &result.items[0];
        assert_eq!(item.size, 1024);
        assert!(item.device_name.is_none());
        assert!(
            item.device_id.is_none(),
            "missing metadata must stay ambiguous"
        );
        assert!(!item.is_encrypted);
        // Date falls back to the directory mtime, so it is still populated.
        assert!(item.last_backup_unix.is_some(), "mtime fallback");
    }

    #[test]
    fn non_directory_entries_are_ignored() {
        let root = tempfile::TempDir::new().unwrap();
        stage_backup(
            root.path(),
            "00008140-DDD",
            "<key>Device Name</key><string>Phone</string>",
            "<key>IsEncrypted</key><false/>",
            100,
        );
        // A stray file at the backup root must not be treated as a backup.
        fs::write(root.path().join("README"), b"not a backup").unwrap();

        let result = IosBackupScanner::new().scan_in(root.path());
        assert_eq!(result.items.len(), 1, "only directories count as backups");
    }

    #[test]
    fn date_falls_back_to_manifest_then_status() {
        let root = tempfile::TempDir::new().unwrap();
        let dir = root.path().join("00008150-EEE");
        fs::create_dir_all(&dir).unwrap();
        // No "Last Backup Date" in Info — Manifest "Date" must supply it.
        write_plist(
            &dir.join("Info.plist"),
            "<key>Device Name</key><string>Phone</string>",
        );
        write_plist(
            &dir.join("Manifest.plist"),
            "<key>IsEncrypted</key><false/><key>Date</key><date>2023-06-01T08:00:00Z</date>",
        );
        fs::write(dir.join("blob.bin"), vec![0u8; 10]).unwrap();

        let result = IosBackupScanner::new().scan_in(root.path());
        assert_eq!(result.items.len(), 1);
        assert!(
            result.items[0].last_backup_unix.is_some(),
            "date taken from Manifest.plist when Info lacks it"
        );
    }
}
