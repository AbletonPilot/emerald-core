//! Connected Devices Monitor
//!
//! Enumerates USB devices and external drives connected to the Mac using
//! `system_profiler SPUSBDataType` and `diskutil info`.
//!
//! Used by the "The Menu > Connected Devices" feature (CleanMyMac v5 equivalent).

use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::utils::command_runner::DISKUTIL_PATH;
use crate::utils::{CommandRunner, SystemCommandRunner};

/// Type of connected device
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceType {
    /// USB mass storage (flash drive, external HDD/SSD)
    UsbStorage,
    /// USB peripheral (keyboard, mouse, hub, etc.)
    UsbPeripheral,
    /// External disk (Thunderbolt, USB-C, NVMe)
    ExternalDisk,
    /// Disk image (DMG mount)
    DiskImage,
}

impl DeviceType {
    pub fn emoji(&self) -> &'static str {
        match self {
            Self::UsbStorage => "💾",
            Self::UsbPeripheral => "🔌",
            Self::ExternalDisk => "💿",
            Self::DiskImage => "📀",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::UsbStorage => "USB Storage",
            Self::UsbPeripheral => "USB Peripheral",
            Self::ExternalDisk => "External Disk",
            Self::DiskImage => "Disk Image",
        }
    }
}

impl std::fmt::Display for DeviceType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.emoji(), self.display_name())
    }
}

/// Information about a connected device
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectedDevice {
    /// Device name (e.g., "SanDisk Ultra", "Seagate Backup Plus")
    pub name: String,
    /// Device type classification
    pub device_type: DeviceType,
    /// Manufacturer / vendor name
    pub vendor: Option<String>,
    /// Serial number (if available)
    pub serial_number: Option<String>,
    /// Total capacity in bytes (for storage devices)
    pub capacity_bytes: Option<u64>,
    /// Used space in bytes (for mounted volumes)
    pub used_bytes: Option<u64>,
    /// Available space in bytes (for mounted volumes)
    pub available_bytes: Option<u64>,
    /// Mount point (e.g., "/Volumes/MyDrive")
    pub mount_point: Option<String>,
    /// BSD device node (e.g., "disk4")
    pub bsd_name: Option<String>,
    /// File system type (e.g., "APFS", "ExFAT", "FAT32")
    pub file_system: Option<String>,
    /// Whether the device is ejectable
    pub ejectable: bool,
}

/// Summary of all connected devices
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicesSummary {
    /// All discovered connected devices
    pub devices: Vec<ConnectedDevice>,
    /// Number of USB storage devices
    pub usb_storage_count: usize,
    /// Number of USB peripherals
    pub usb_peripheral_count: usize,
    /// Number of external disks
    pub external_disk_count: usize,
    /// Number of mounted disk images
    pub disk_image_count: usize,
    /// Total external storage capacity in bytes
    pub total_external_capacity: u64,
    /// Total external storage used in bytes
    pub total_external_used: u64,
}

/// Connected devices monitor using macOS system_profiler and diskutil
#[derive(Clone)]
pub struct DeviceMonitor {
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for DeviceMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceMonitor")
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Default for DeviceMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl DeviceMonitor {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`DeviceMonitor`] with a caller-supplied [`CommandRunner`].
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    /// Enumerate all connected external devices
    pub fn get_connected_devices(&self) -> Result<DevicesSummary> {
        info!("Scanning connected devices");

        let mut devices = Vec::new();

        // 1. Get USB devices from system_profiler
        match self.enumerate_usb_devices() {
            Ok(usb) => devices.extend(usb),
            Err(e) => warn!("Failed to enumerate USB devices: {}", e),
        }

        // 2. Get external/mounted volumes from diskutil
        match self.enumerate_external_volumes() {
            Ok(volumes) => {
                // Merge: skip volumes already represented by USB devices
                for vol in volumes {
                    let already_listed = devices.iter().any(|d| {
                        d.bsd_name.is_some() && vol.bsd_name.is_some() && d.bsd_name == vol.bsd_name
                    });
                    if !already_listed {
                        devices.push(vol);
                    }
                }
            }
            Err(e) => warn!("Failed to enumerate external volumes: {}", e),
        }

        let usb_storage_count = devices
            .iter()
            .filter(|d| d.device_type == DeviceType::UsbStorage)
            .count();
        let usb_peripheral_count = devices
            .iter()
            .filter(|d| d.device_type == DeviceType::UsbPeripheral)
            .count();
        let external_disk_count = devices
            .iter()
            .filter(|d| d.device_type == DeviceType::ExternalDisk)
            .count();
        let disk_image_count = devices
            .iter()
            .filter(|d| d.device_type == DeviceType::DiskImage)
            .count();

        let total_external_capacity = devices.iter().filter_map(|d| d.capacity_bytes).sum::<u64>();
        let total_external_used = devices.iter().filter_map(|d| d.used_bytes).sum::<u64>();

        info!(
            "Found {} connected devices ({} USB storage, {} peripherals, {} external disks, {} images)",
            devices.len(), usb_storage_count, usb_peripheral_count, external_disk_count, disk_image_count
        );

        Ok(DevicesSummary {
            devices,
            usb_storage_count,
            usb_peripheral_count,
            external_disk_count,
            disk_image_count,
            total_external_capacity,
            total_external_used,
        })
    }

    /// Enumerate USB devices via `system_profiler SPUSBDataType`
    fn enumerate_usb_devices(&self) -> Result<Vec<ConnectedDevice>> {
        debug!("Running system_profiler SPUSBDataType");

        let output = self.runner.run(
            "system_profiler",
            &["SPUSBDataType", "-detailLevel", "mini"],
        )?;

        if !output.success {
            debug!("system_profiler failed");
            return Ok(Vec::new());
        }

        let stdout = output.stdout_str();
        self.parse_system_profiler_usb(&stdout)
    }

    /// Parse system_profiler SPUSBDataType plain text output
    fn parse_system_profiler_usb(&self, output: &str) -> Result<Vec<ConnectedDevice>> {
        let mut devices = Vec::new();
        let mut current_name: Option<String> = None;
        let mut current_vendor: Option<String> = None;
        let mut current_serial: Option<String> = None;
        let mut current_bsd: Option<String> = None;
        let mut has_storage = false;

        for line in output.lines() {
            let trimmed = line.trim();

            // Device name: indented line ending with ':'
            // e.g., "          SanDisk Ultra:"
            if trimmed.ends_with(':')
                && !trimmed.starts_with("USB")
                && !trimmed.contains("Host Controller")
                && !trimmed.contains("Bus")
                && !trimmed.eq_ignore_ascii_case("Media:")
                && trimmed.len() > 1
            {
                // Save previous device if any
                if let Some(name) = current_name.take() {
                    let device_type = if has_storage {
                        DeviceType::UsbStorage
                    } else {
                        DeviceType::UsbPeripheral
                    };
                    devices.push(ConnectedDevice {
                        name,
                        device_type,
                        vendor: current_vendor.take(),
                        serial_number: current_serial.take(),
                        capacity_bytes: None,
                        used_bytes: None,
                        available_bytes: None,
                        mount_point: None,
                        bsd_name: current_bsd.take(),
                        file_system: None,
                        ejectable: has_storage,
                    });
                    has_storage = false;
                }

                current_name = Some(trimmed.trim_end_matches(':').to_string());
            }

            // Parse properties
            if let Some((key, value)) = trimmed.split_once(':') {
                let key = key.trim();
                let value = value.trim();

                match key {
                    "Manufacturer" => current_vendor = Some(value.to_string()),
                    "Serial Number" => {
                        if !value.is_empty() {
                            current_serial = Some(value.to_string());
                        }
                    }
                    "BSD Name" => {
                        current_bsd = Some(value.to_string());
                        has_storage = true;
                    }
                    "Media" => has_storage = true,
                    _ => {}
                }
            }
        }

        // Don't forget the last device
        if let Some(name) = current_name.take() {
            let device_type = if has_storage {
                DeviceType::UsbStorage
            } else {
                DeviceType::UsbPeripheral
            };
            devices.push(ConnectedDevice {
                name,
                device_type,
                vendor: current_vendor.take(),
                serial_number: current_serial.take(),
                capacity_bytes: None,
                used_bytes: None,
                available_bytes: None,
                mount_point: None,
                bsd_name: current_bsd.take(),
                file_system: None,
                ejectable: has_storage,
            });
        }

        // Filter out Apple internal devices (built-in hub controllers, etc.)
        devices.retain(|d| {
            let name_lower = d.name.to_lowercase();
            !name_lower.contains("host controller")
                && !name_lower.contains("root hub")
                && !name_lower.contains("usb bus")
        });

        Ok(devices)
    }

    /// Enumerate external/mounted volumes via `diskutil list` and `diskutil info`
    fn enumerate_external_volumes(&self) -> Result<Vec<ConnectedDevice>> {
        debug!("Running diskutil list external");

        let output = self.runner.run(DISKUTIL_PATH, &["list", "external"])?;

        if !output.success {
            debug!("diskutil list external returned no results");
            return Ok(Vec::new());
        }

        let stdout = output.stdout_str();
        let disk_ids = Self::extract_disk_identifiers(&stdout);

        let mut devices = Vec::new();
        for disk_id in &disk_ids {
            match self.get_disk_info(disk_id) {
                Ok(Some(device)) => devices.push(device),
                Ok(None) => debug!("Skipped disk {}", disk_id),
                Err(e) => warn!("Failed to get info for {}: {}", disk_id, e),
            }
        }

        Ok(devices)
    }

    /// Extract disk identifiers (e.g., "disk4s1") from diskutil list output
    fn extract_disk_identifiers(output: &str) -> Vec<String> {
        let mut identifiers = Vec::new();

        for line in output.lines() {
            let trimmed = line.trim();

            // Match lines like: "   1:  APFS Volume  MyDrive  512.1 GB  disk4s1"
            // The disk identifier is the last word
            if let Some(last_word) = trimmed.split_whitespace().last() {
                if let Some(after_disk) = last_word.strip_prefix("disk") {
                    // Only include volume partitions (diskNsN), not whole disks (diskN)
                    // Check for 's' separator after the disk number
                    if after_disk.contains('s') {
                        identifiers.push(last_word.to_string());
                    }
                }
            }
        }

        identifiers
    }

    /// Get detailed info for a specific disk partition
    fn get_disk_info(&self, disk_id: &str) -> Result<Option<ConnectedDevice>> {
        let output = self.runner.run(DISKUTIL_PATH, &["info", disk_id])?;

        if !output.success {
            return Ok(None);
        }

        let stdout = output.stdout_str();
        self.parse_diskutil_info(&stdout, disk_id)
    }

    /// Parse `diskutil info` output for a volume
    fn parse_diskutil_info(&self, output: &str, disk_id: &str) -> Result<Option<ConnectedDevice>> {
        let mut name = String::new();
        let mut mount_point: Option<String> = None;
        let mut file_system: Option<String> = None;
        let mut capacity: Option<u64> = None;
        let mut used: Option<u64> = None;
        let mut available: Option<u64> = None;
        let mut is_external = false;
        let mut is_virtual = false;
        let mut ejectable = false;
        let mut protocol: Option<String> = None;

        for line in output.lines() {
            if let Some((key, value)) = line.split_once(':') {
                let key = key.trim();
                let value = value.trim();

                match key {
                    "Volume Name" | "Device / Media Name" => {
                        if name.is_empty() || key == "Volume Name" {
                            name = value.to_string();
                        }
                    }
                    "Mount Point" => {
                        if !value.is_empty() {
                            mount_point = Some(value.to_string());
                        }
                    }
                    "Type (Bundle)" | "File System Personality" => {
                        if file_system.is_none() {
                            file_system = Some(value.to_string());
                        }
                    }
                    "Disk Size" | "Container Total Space" => {
                        capacity = Self::parse_byte_size(value);
                    }
                    "Volume Used Space" | "Container Used Space" => {
                        used = Self::parse_byte_size(value);
                    }
                    "Volume Available Space" | "Container Free Space" => {
                        available = Self::parse_byte_size(value);
                    }
                    "Removable Media" | "Ejectable" => {
                        ejectable = value.eq_ignore_ascii_case("yes")
                            || value.eq_ignore_ascii_case("removable");
                    }
                    "Protocol" => {
                        protocol = Some(value.to_string());
                    }
                    "Virtual" => {
                        is_virtual = value.eq_ignore_ascii_case("yes");
                    }
                    "Location" => {
                        is_external = value.eq_ignore_ascii_case("external");
                    }
                    _ => {}
                }
            }
        }

        // Skip internal disks and Recovery/EFI/Preboot partitions
        if !is_external && !ejectable {
            return Ok(None);
        }

        // Skip unmounted system partitions
        if mount_point.is_none() {
            return Ok(None);
        }

        if name.is_empty() {
            name = disk_id.to_string();
        }

        let device_type = if is_virtual {
            DeviceType::DiskImage
        } else if protocol
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case("USB"))
        {
            DeviceType::UsbStorage
        } else {
            DeviceType::ExternalDisk
        };

        Ok(Some(ConnectedDevice {
            name,
            device_type,
            vendor: None,
            serial_number: None,
            capacity_bytes: capacity,
            used_bytes: used,
            available_bytes: available,
            mount_point,
            bsd_name: Some(disk_id.to_string()),
            file_system,
            ejectable,
        }))
    }

    /// Parse a byte count from a `diskutil info` size value.
    ///
    /// Modern diskutil formats sizes human-first with the exact byte count in
    /// parentheses: `"494.4 GB (494384795648 Bytes) (exactly 965595304 ...)"`.
    /// The previous parser grabbed the first whitespace token (`"494.4"`),
    /// which fails `u64` parsing — so every disk's capacity/used/free came back
    /// `None`. Prefer the integer inside the first parentheses; fall back to a
    /// bare leading integer for other formats.
    fn parse_byte_size(value: &str) -> Option<u64> {
        if let Some(open) = value.find('(') {
            let digits: String = value[open + 1..]
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(n) = digits.parse::<u64>() {
                if n > 0 {
                    return Some(n);
                }
            }
        }
        // Fallback: a bare integer, optionally followed by "Bytes".
        value
            .split_whitespace()
            .next()
            .and_then(|s| s.replace(',', "").parse::<u64>().ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_device_type_display() {
        assert!(DeviceType::UsbStorage.to_string().contains("USB Storage"));
        assert!(DeviceType::UsbPeripheral
            .to_string()
            .contains("USB Peripheral"));
        assert!(DeviceType::ExternalDisk
            .to_string()
            .contains("External Disk"));
        assert!(DeviceType::DiskImage.to_string().contains("Disk Image"));
    }

    #[test]
    fn test_device_type_emoji() {
        assert_eq!(DeviceType::UsbStorage.emoji(), "💾");
        assert_eq!(DeviceType::UsbPeripheral.emoji(), "🔌");
        assert_eq!(DeviceType::ExternalDisk.emoji(), "💿");
        assert_eq!(DeviceType::DiskImage.emoji(), "📀");
    }

    #[test]
    fn test_device_monitor_default() {
        let monitor = DeviceMonitor::default();
        let result = monitor.get_connected_devices();
        assert!(result.is_ok());
    }

    #[test]
    fn test_parse_system_profiler_usb_empty() {
        let monitor = DeviceMonitor::new();
        let devices = monitor.parse_system_profiler_usb("").unwrap();
        assert!(devices.is_empty());
    }

    #[test]
    fn test_parse_system_profiler_usb_typical() {
        let monitor = DeviceMonitor::new();
        let input = r"USB:

    USB 3.1 Bus:

      Host Controller Driver: AppleT8122USBXHCI

        SanDisk Ultra:

          Product ID: 0x5581
          Vendor ID: 0x0781  (SanDisk Corp.)
          Manufacturer: SanDisk
          Serial Number: ABC123456789
          BSD Name: disk4
          Media:
            SanDisk Ultra:
              Capacity: 30.75 GB (30,752,636,928 Bytes)

        Apple Keyboard:

          Product ID: 0x024f
          Vendor ID: 0x05ac  (Apple Inc.)
          Manufacturer: Apple Inc.
";

        let devices = monitor.parse_system_profiler_usb(input).unwrap();
        assert_eq!(devices.len(), 3);

        // First: SanDisk Ultra (USB storage)
        assert_eq!(devices[0].name, "SanDisk Ultra");
        assert_eq!(devices[0].device_type, DeviceType::UsbStorage);
        assert_eq!(devices[0].vendor.as_deref(), Some("SanDisk"));
        assert_eq!(devices[0].serial_number.as_deref(), Some("ABC123456789"));
        assert!(devices[0].ejectable);

        // Second: media child - another "SanDisk Ultra" as sub-entry
        // Third: Apple Keyboard (peripheral)
        let keyboard = devices.iter().find(|d| d.name == "Apple Keyboard").unwrap();
        assert_eq!(keyboard.device_type, DeviceType::UsbPeripheral);
        assert_eq!(keyboard.vendor.as_deref(), Some("Apple Inc."));
        assert!(!keyboard.ejectable);
    }

    #[test]
    fn test_parse_system_profiler_filters_internal() {
        let monitor = DeviceMonitor::new();
        let input = r"USB:

    USB 3.1 Bus:

      Host Controller Driver: AppleT8122USBXHCI

        Root Hub:

          Product ID: 0x0001
";
        let devices = monitor.parse_system_profiler_usb(input).unwrap();
        // Root Hub should be filtered out
        assert!(devices.is_empty());
    }

    #[test]
    fn test_extract_disk_identifiers() {
        let output = r"/dev/disk4 (external, physical):
   #:                       TYPE NAME                    SIZE       IDENTIFIER
   0:     FDisk_partition_scheme                        *30.8 GB    disk4
   1:             Windows_FAT_32 SANDISK                 30.8 GB    disk4s1

/dev/disk5 (external, physical):
   #:                       TYPE NAME                    SIZE       IDENTIFIER
   0:      GUID_partition_scheme                        *2.0 TB     disk5
   1:                        EFI EFI                     209.7 MB   disk5s1
   2:                 Apple_APFS Container disk6         2.0 TB     disk5s2
";

        let ids = DeviceMonitor::extract_disk_identifiers(output);
        assert!(ids.contains(&"disk4s1".to_string()));
        assert!(ids.contains(&"disk5s1".to_string()));
        assert!(ids.contains(&"disk5s2".to_string()));
        // Whole disk identifiers (without 's') should not be included
        assert!(!ids.contains(&"disk4".to_string()));
        assert!(!ids.contains(&"disk5".to_string()));
    }

    #[test]
    fn test_parse_diskutil_info_external_usb() {
        let monitor = DeviceMonitor::new();
        let output = r"   Device Identifier:        disk4s1
   Device Node:              /dev/disk4s1
   Whole:                    No
   Part of Whole:            disk4
   Volume Name:              SANDISK
   Mounted:                  Yes
   Mount Point:              /Volumes/SANDISK
   File System Personality:  MS-DOS FAT32
   Protocol:                 USB
   Disk Size:                30752636928 Bytes (approximately 28.6 GiB)
   Volume Used Space:        5120000 Bytes
   Volume Available Space:   30747516928 Bytes
   Location:                 External
   Removable Media:          Removable
   Virtual:                  No
";

        let result = monitor.parse_diskutil_info(output, "disk4s1").unwrap();
        assert!(result.is_some());

        let device = result.unwrap();
        assert_eq!(device.name, "SANDISK");
        assert_eq!(device.device_type, DeviceType::UsbStorage);
        assert_eq!(device.mount_point.as_deref(), Some("/Volumes/SANDISK"));
        assert_eq!(device.file_system.as_deref(), Some("MS-DOS FAT32"));
        assert_eq!(device.capacity_bytes, Some(30_752_636_928));
        assert_eq!(device.used_bytes, Some(5_120_000));
        assert_eq!(device.available_bytes, Some(30_747_516_928));
        assert!(device.ejectable);
    }

    #[test]
    fn test_parse_diskutil_info_external_thunderbolt() {
        let monitor = DeviceMonitor::new();
        let output = r"   Device Identifier:        disk5s2
   Volume Name:              BackupDrive
   Mounted:                  Yes
   Mount Point:              /Volumes/BackupDrive
   File System Personality:  APFS
   Protocol:                 Apple Fabric
   Disk Size:                2000398934016 Bytes
   Volume Used Space:        500000000000 Bytes
   Volume Available Space:   1500398934016 Bytes
   Location:                 External
   Removable Media:          Fixed
   Virtual:                  No
";

        let result = monitor.parse_diskutil_info(output, "disk5s2").unwrap();
        assert!(result.is_some());

        let device = result.unwrap();
        assert_eq!(device.name, "BackupDrive");
        assert_eq!(device.device_type, DeviceType::ExternalDisk);
        assert_eq!(device.file_system.as_deref(), Some("APFS"));
        assert!(!device.ejectable);
    }

    #[test]
    fn test_parse_diskutil_info_disk_image() {
        let monitor = DeviceMonitor::new();
        let output = r"   Device Identifier:        disk6s1
   Volume Name:              Install macOS
   Mounted:                  Yes
   Mount Point:              /Volumes/Install macOS
   File System Personality:  HFS+
   Protocol:                 Disk Image
   Disk Size:                14000000000 Bytes
   Location:                 External
   Ejectable:                Yes
   Virtual:                  Yes
";

        let result = monitor.parse_diskutil_info(output, "disk6s1").unwrap();
        assert!(result.is_some());

        let device = result.unwrap();
        assert_eq!(device.name, "Install macOS");
        assert_eq!(device.device_type, DeviceType::DiskImage);
        assert!(device.ejectable);
    }

    #[test]
    fn test_parse_diskutil_info_internal_skipped() {
        let monitor = DeviceMonitor::new();
        let output = r"   Device Identifier:        disk1s1
   Volume Name:              Macintosh HD
   Mount Point:              /
   Location:                 Internal
   Removable Media:          Fixed
   Virtual:                  No
";

        let result = monitor.parse_diskutil_info(output, "disk1s1").unwrap();
        assert!(result.is_none()); // Internal disks should be skipped
    }

    #[test]
    fn test_parse_diskutil_info_unmounted_skipped() {
        let monitor = DeviceMonitor::new();
        let output = r"   Device Identifier:        disk5s1
   Volume Name:              EFI
   Mounted:                  No
   Location:                 External
   Removable Media:          Fixed
";

        let result = monitor.parse_diskutil_info(output, "disk5s1").unwrap();
        assert!(result.is_none()); // Unmounted partitions should be skipped
    }

    #[test]
    fn test_parse_byte_size() {
        assert_eq!(
            DeviceMonitor::parse_byte_size("30752636928 Bytes (approximately 28.6 GiB)"),
            Some(30_752_636_928)
        );
        assert_eq!(
            DeviceMonitor::parse_byte_size("2000398934016 Bytes"),
            Some(2_000_398_934_016)
        );
        // The REAL modern diskutil format (human-first, exact bytes in parens),
        // captured from `diskutil info`. The old parser returned None here.
        assert_eq!(
            DeviceMonitor::parse_byte_size(
                "494.4 GB (494384795648 Bytes) (exactly 965595304 512-Byte-Units)"
            ),
            Some(494_384_795_648)
        );
        assert_eq!(
            DeviceMonitor::parse_byte_size(
                "59.3 GB (59328356352 Bytes) (exactly 115875696 512-Byte-Units)"
            ),
            Some(59_328_356_352)
        );
        assert_eq!(DeviceMonitor::parse_byte_size(""), None);
        assert_eq!(DeviceMonitor::parse_byte_size("not a number"), None);
    }

    #[test]
    fn test_devices_summary_counts() {
        let summary = DevicesSummary {
            devices: vec![
                ConnectedDevice {
                    name: "USB Drive".into(),
                    device_type: DeviceType::UsbStorage,
                    vendor: None,
                    serial_number: None,
                    capacity_bytes: Some(32_000_000_000),
                    used_bytes: Some(10_000_000_000),
                    available_bytes: Some(22_000_000_000),
                    mount_point: Some("/Volumes/USB".into()),
                    bsd_name: Some("disk4s1".into()),
                    file_system: Some("ExFAT".into()),
                    ejectable: true,
                },
                ConnectedDevice {
                    name: "Keyboard".into(),
                    device_type: DeviceType::UsbPeripheral,
                    vendor: Some("Apple".into()),
                    serial_number: None,
                    capacity_bytes: None,
                    used_bytes: None,
                    available_bytes: None,
                    mount_point: None,
                    bsd_name: None,
                    file_system: None,
                    ejectable: false,
                },
                ConnectedDevice {
                    name: "Backup".into(),
                    device_type: DeviceType::ExternalDisk,
                    vendor: None,
                    serial_number: None,
                    capacity_bytes: Some(2_000_000_000_000),
                    used_bytes: Some(500_000_000_000),
                    available_bytes: Some(1_500_000_000_000),
                    mount_point: Some("/Volumes/Backup".into()),
                    bsd_name: Some("disk5s2".into()),
                    file_system: Some("APFS".into()),
                    ejectable: false,
                },
            ],
            usb_storage_count: 1,
            usb_peripheral_count: 1,
            external_disk_count: 1,
            disk_image_count: 0,
            total_external_capacity: 2_032_000_000_000,
            total_external_used: 510_000_000_000,
        };

        assert_eq!(summary.devices.len(), 3);
        assert_eq!(summary.usb_storage_count, 1);
        assert_eq!(summary.usb_peripheral_count, 1);
        assert_eq!(summary.external_disk_count, 1);
        assert_eq!(summary.disk_image_count, 0);
    }

    #[test]
    fn test_connected_device_serde_roundtrip() {
        let device = ConnectedDevice {
            name: "Test Drive".into(),
            device_type: DeviceType::UsbStorage,
            vendor: Some("TestVendor".into()),
            serial_number: Some("SN123".into()),
            capacity_bytes: Some(64_000_000_000),
            used_bytes: Some(32_000_000_000),
            available_bytes: Some(32_000_000_000),
            mount_point: Some("/Volumes/Test".into()),
            bsd_name: Some("disk4s1".into()),
            file_system: Some("ExFAT".into()),
            ejectable: true,
        };

        let json = serde_json::to_string(&device).unwrap();
        let restored: ConnectedDevice = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.name, "Test Drive");
        assert_eq!(restored.device_type, DeviceType::UsbStorage);
        assert_eq!(restored.capacity_bytes, Some(64_000_000_000));
        assert!(restored.ejectable);
    }

    #[test]
    fn test_devices_summary_serde_roundtrip() {
        let summary = DevicesSummary {
            devices: vec![],
            usb_storage_count: 0,
            usb_peripheral_count: 0,
            external_disk_count: 0,
            disk_image_count: 0,
            total_external_capacity: 0,
            total_external_used: 0,
        };

        let json = serde_json::to_string(&summary).unwrap();
        let restored: DevicesSummary = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.devices.len(), 0);
        assert_eq!(restored.total_external_capacity, 0);
    }

    #[test]
    fn test_extract_disk_identifiers_empty() {
        let ids = DeviceMonitor::extract_disk_identifiers("");
        assert!(ids.is_empty());
    }

    #[test]
    fn test_extract_disk_identifiers_no_external() {
        let output = "No external disks found\n";
        let ids = DeviceMonitor::extract_disk_identifiers(output);
        assert!(ids.is_empty());
    }

    // --- Mock-runner tests ---

    mod mock_tests {
        use super::*;
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        fn ok(stdout: &[u8]) -> CommandOutput {
            CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: stdout.to_vec(),
                stderr: Vec::new(),
            }
        }

        fn err() -> CommandOutput {
            CommandOutput {
                status_code: Some(1),
                success: false,
                stdout: Vec::new(),
                stderr: b"diskutil failed".to_vec(),
            }
        }

        #[test]
        fn get_connected_devices_returns_empty_when_both_backends_fail() {
            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "system_profiler")
                .times(1)
                .named("system_profiler")
                .returns(|_, _| Ok(err()));
            mock.expect(|prog, args| prog == DISKUTIL_PATH && args == ["list", "external"])
                .times(1)
                .named("diskutil list external")
                .returns(|_, _| Ok(err()));

            let monitor = DeviceMonitor::with_runner(Arc::new(mock));
            let summary = monitor.get_connected_devices().unwrap();
            assert!(summary.devices.is_empty());
        }

        #[test]
        fn enumerate_usb_devices_parses_single_mass_storage() {
            let body = b"\
USB:\n\n\
    USB 3.0 Bus:\n\n\
      Host Controller:\n\n\
        SanDisk Ultra:\n\n\
          Manufacturer: SanDisk\n\
          Serial Number: 0123456789\n\
          BSD Name: disk4\n\
          Media:\n";

            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "system_profiler")
                .times(1)
                .returns(move |_, _| Ok(ok(body)));
            // Any diskutil call from the outer path — we only want to exercise
            // the USB parse here, so stub diskutil to return empty.
            mock.expect(|prog, _| prog == DISKUTIL_PATH)
                .times(1)
                .returns(|_, _| Ok(err()));

            let monitor = DeviceMonitor::with_runner(Arc::new(mock));
            let summary = monitor.get_connected_devices().unwrap();
            let sandisk = summary
                .devices
                .iter()
                .find(|d| d.name.contains("SanDisk"))
                .expect("sandisk entry");
            assert_eq!(sandisk.device_type, DeviceType::UsbStorage);
            assert_eq!(sandisk.vendor.as_deref(), Some("SanDisk"));
            assert_eq!(sandisk.serial_number.as_deref(), Some("0123456789"));
            assert_eq!(sandisk.bsd_name.as_deref(), Some("disk4"));
        }

        #[test]
        fn enumerate_external_volumes_threads_info_query_per_disk() {
            // diskutil list yields disk4s1; diskutil info fills in details.
            let list_body = b"/dev/disk4 (external, physical):
   #:                       TYPE NAME                    SIZE       IDENTIFIER
   0:      GUID_partition_scheme                        *16.0 GB    disk4
   1:                        EFI EFI                     209.7 MB   disk4s1
   2:                 Apple_APFS Container disk5         15.7 GB    disk4s2
";
            let info_body = b"   Volume Name:              MyUSB
   Mount Point:              /Volumes/MyUSB
   File System Personality:  ExFAT
   Device / Media Name:      SanDisk Ultra
   Removable Media:          Yes
   Ejectable:                Yes
   Protocol:                 USB
   Volume Total Space:       15728640000
   Volume Used Space:        100000000
   Volume Available Space:   15628640000
";

            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "system_profiler")
                .times(1)
                .returns(|_, _| Ok(err())); // skip USB path
            mock.expect(|prog, args| prog == DISKUTIL_PATH && args == ["list", "external"])
                .times(1)
                .named("diskutil list")
                .returns(move |_, _| Ok(ok(list_body)));
            // 2 `diskutil info <disk>` calls — one for each `diskNsM` id (s1, s2)
            mock.expect(|prog, args| prog == DISKUTIL_PATH && args[0] == "info")
                .times(2)
                .named("diskutil info")
                .returns(move |_, _| Ok(ok(info_body)));

            // We give up `mock` to the monitor. Unexpected calls would panic
            // from inside `get_connected_devices`, so reaching the assert line
            // already proves each expectation fired at least once.
            let monitor = DeviceMonitor::with_runner(Arc::new(mock));
            let summary = monitor.get_connected_devices().unwrap();
            assert!(
                summary.devices.iter().any(|d| d.name == "MyUSB"),
                "expected MyUSB in {:?}",
                summary.devices
            );
        }
    }
}
