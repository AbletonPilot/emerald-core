//! System resource monitor
//!
//! Provides real-time monitoring of system resources:
//! - CPU usage
//! - Memory usage
//! - Disk space
//! - Battery status

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sysinfo::{CpuRefreshKind, Disks, MemoryRefreshKind, RefreshKind, System};
use tracing::debug;

use crate::models::SystemInfo;
use crate::utils::{CommandRunner, SystemCommandRunner};

/// System resource monitor
pub struct SystemMonitor {
    system: System,
    disks: Disks,
    runner: Arc<dyn CommandRunner>,
    #[cfg(target_os = "macos")]
    memory: Option<super::macos_memory::MemorySnapshot>,
}

impl SystemMonitor {
    /// Create a new SystemMonitor
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`SystemMonitor`] with a caller-supplied [`CommandRunner`].
    ///
    /// Production code uses [`Self::new`]; tests inject a [`CommandRunner`] to
    /// stub the `pmset -g batt` call used by [`Self::get_battery_info`] on
    /// macOS.
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        debug!("Initializing system monitor");

        let system = System::new_with_specifics(
            RefreshKind::new()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        );
        let disks = Disks::new_with_refreshed_list();

        Self {
            system,
            disks,
            runner,
            #[cfg(target_os = "macos")]
            memory: super::macos_memory::snapshot(),
        }
    }

    /// Refresh all system information
    pub fn refresh(&mut self) {
        self.system.refresh_all();
        self.disks.refresh();
        #[cfg(target_os = "macos")]
        {
            self.memory = super::macos_memory::snapshot();
        }
    }

    /// Refresh only CPU information
    pub fn refresh_cpu(&mut self) {
        self.system.refresh_cpu();
    }

    /// Refresh only memory information
    pub fn refresh_memory(&mut self) {
        self.system.refresh_memory();
        #[cfg(target_os = "macos")]
        {
            self.memory = super::macos_memory::snapshot();
        }
    }

    /// Get current system information
    pub fn get_info(&self) -> SystemInfo {
        let cpu_usage = self.system.global_cpu_info().cpu_usage();

        let (memory_total, memory_used, memory_available) = self.memory_usage();

        let swap_total = self.system.total_swap();
        let swap_used = self.system.used_swap();

        // Calculate disk totals
        let (disk_total, disk_used, disk_available) = self.calculate_disk_usage();

        // Get battery info (macOS specific)
        let battery_info = self.get_battery_info();

        SystemInfo {
            cpu_usage,
            cpu_count: self.system.cpus().len() as u32,
            memory_total,
            memory_used,
            memory_available,
            swap_total,
            swap_used,
            disk_total,
            disk_used,
            disk_available,
            battery_percentage: battery_info.0,
            battery_charging: battery_info.1,
            uptime_seconds: System::uptime(),
            os_name: System::name().unwrap_or_default(),
            os_version: System::os_version().unwrap_or_default(),
            hostname: System::host_name().unwrap_or_default(),
        }
    }

    /// Get CPU usage percentage (0-100)
    pub fn cpu_usage(&self) -> f32 {
        self.system.global_cpu_info().cpu_usage()
    }

    /// Get memory usage in bytes
    pub fn memory_usage(&self) -> (u64, u64, u64) {
        // A zero total is the internal unavailable sentinel, never a successful
        // FFI measurement. A failed refresh replaces the previous sample.
        #[cfg(target_os = "macos")]
        {
            self.memory
                .map(|m| (m.total, m.used, m.available))
                .unwrap_or_default()
        }
        #[cfg(not(target_os = "macos"))]
        {
            (
                self.system.total_memory(),
                self.system.used_memory(),
                self.system.available_memory(),
            )
        }
    }

    /// Get disk usage across all mounted disks
    pub fn disk_usage(&self) -> Vec<DiskInfo> {
        self.disks
            .iter()
            .map(|disk| DiskInfo {
                name: disk.name().to_string_lossy().to_string(),
                mount_point: disk.mount_point().to_string_lossy().to_string(),
                total_space: disk.total_space(),
                available_space: disk.available_space(),
                file_system: disk.file_system().to_string_lossy().to_string(),
                is_removable: disk.is_removable(),
            })
            .collect()
    }

    /// Calculate primary-volume disk usage.
    ///
    /// On APFS every volume inside a container reports the SAME shared free
    /// space, so summing all non-removable volumes (the previous behavior)
    /// double-counted capacity — e.g. a 494 GB / 60 GB-free disk was reported
    /// as ~988 GB / ~128 GB free. We report the boot volume mounted at `/`
    /// (matching `df` and macOS itself), falling back to the single largest
    /// non-removable volume.
    fn calculate_disk_usage(&self) -> (u64, u64, u64) {
        let root = std::path::Path::new("/");
        let primary = self
            .disks
            .iter()
            .find(|d| d.mount_point() == root)
            .or_else(|| {
                self.disks
                    .iter()
                    .filter(|d| !d.is_removable())
                    .max_by_key(|d| d.total_space())
            });

        match primary {
            Some(disk) => {
                let total = disk.total_space();
                let available = disk.available_space();
                (total, total.saturating_sub(available), available)
            }
            None => (0, 0, 0),
        }
    }

    /// Get battery information (macOS)
    #[cfg(target_os = "macos")]
    fn get_battery_info(&self) -> (Option<f32>, Option<bool>) {
        // Use IOKit to get battery info
        // For now, use pmset command as fallback
        let output = self.runner.run("pmset", &["-g", "batt"]).ok();

        if let Some(out) = output {
            let stdout = out.stdout_str();

            // Parse percentage
            let percentage = stdout.lines().find(|l| l.contains('%')).and_then(|l| {
                l.split_whitespace()
                    .find(|s| s.contains('%'))
                    .and_then(|s| s.trim_end_matches('%').parse::<f32>().ok())
            });

            // Check if charging
            let charging = stdout.contains("charging") && !stdout.contains("not charging");

            (percentage, Some(charging))
        } else {
            (None, None)
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn get_battery_info(&self) -> (Option<f32>, Option<bool>) {
        (None, None)
    }
}

impl Default for SystemMonitor {
    fn default() -> Self {
        Self::new()
    }
}

/// Disk information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskInfo {
    pub name: String,
    pub mount_point: String,
    pub total_space: u64,
    pub available_space: u64,
    pub file_system: String,
    pub is_removable: bool,
}

impl DiskInfo {
    /// Get used space
    pub fn used_space(&self) -> u64 {
        self.total_space.saturating_sub(self.available_space)
    }

    /// Get usage percentage
    pub fn usage_percentage(&self) -> f32 {
        if self.total_space == 0 {
            0.0
        } else {
            (self.used_space() as f64 / self.total_space as f64 * 100.0) as f32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_system_monitor() {
        let mut monitor = SystemMonitor::new();
        monitor.refresh();

        let info = monitor.get_info();
        assert!(info.memory_total > 0);
        assert!(info.cpu_count > 0);
    }

    #[test]
    fn test_system_monitor_default() {
        let monitor = SystemMonitor::default();
        let info = monitor.get_info();
        assert!(info.cpu_count > 0);
    }

    #[test]
    fn test_disk_usage_list() {
        let monitor = SystemMonitor::new();
        let disks = monitor.disk_usage();
        // Should have at least one disk (the boot volume)
        assert!(!disks.is_empty());
        for disk in &disks {
            assert!(disk.total_space > 0);
        }
    }

    #[test]
    fn test_disk_info_used_space() {
        let disk = DiskInfo {
            name: "Macintosh HD".to_string(),
            mount_point: "/".to_string(),
            total_space: 1_000_000_000,
            available_space: 400_000_000,
            file_system: "apfs".to_string(),
            is_removable: false,
        };
        assert_eq!(disk.used_space(), 600_000_000);
    }

    #[test]
    fn test_disk_info_used_space_saturating() {
        let disk = DiskInfo {
            name: "Test".to_string(),
            mount_point: "/mnt".to_string(),
            total_space: 100,
            available_space: 200, // available > total (edge case)
            file_system: "exfat".to_string(),
            is_removable: true,
        };
        assert_eq!(disk.used_space(), 0); // saturating_sub prevents underflow
    }

    #[test]
    fn test_disk_info_usage_percentage() {
        let disk = DiskInfo {
            name: "Test".to_string(),
            mount_point: "/".to_string(),
            total_space: 1000,
            available_space: 250,
            file_system: "apfs".to_string(),
            is_removable: false,
        };
        let pct = disk.usage_percentage();
        assert!((pct - 75.0).abs() < 0.1);
    }

    #[test]
    fn test_disk_info_usage_percentage_zero_total() {
        let disk = DiskInfo {
            name: "Empty".to_string(),
            mount_point: "/none".to_string(),
            total_space: 0,
            available_space: 0,
            file_system: String::new(),
            is_removable: false,
        };
        assert_eq!(disk.usage_percentage(), 0.0);
    }

    #[test]
    fn test_disk_info_serde_roundtrip() {
        let disk = DiskInfo {
            name: "Backup".to_string(),
            mount_point: "/Volumes/Backup".to_string(),
            total_space: 2_000_000_000_000,
            available_space: 1_500_000_000_000,
            file_system: "apfs".to_string(),
            is_removable: true,
        };
        let json = serde_json::to_string(&disk).unwrap();
        let restored: DiskInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.name, "Backup");
        assert_eq!(restored.total_space, 2_000_000_000_000);
        assert!(restored.is_removable);
    }

    #[test]
    fn test_memory_usage() {
        let mut monitor = SystemMonitor::new();
        monitor.refresh();
        let (total, used, _available) = monitor.memory_usage();
        assert!(total > 0);
        assert!(used > 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn memory_snapshot_accounts_for_physical_headroom_under_compression() {
        let monitor = SystemMonitor::new();
        let (total, used, available) = monitor.memory_usage();
        assert!(
            total > 0,
            "This native test requires readable host memory statistics"
        );
        assert_eq!(
            used.checked_add(available),
            Some(total),
            "Available physical headroom must not subtract compressed pages twice"
        );
    }

    // --- Mock-runner tests ---

    #[cfg(target_os = "macos")]
    mod mock_tests {
        use super::*;
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        #[test]
        fn get_info_routes_pmset_through_injected_runner() {
            // `pmset -g batt` output containing a percentage and a "charging" status.
            // NB: the existing parser picks the first whitespace-delimited
            // token containing '%', trims a trailing '%', and parses as f32.
            // Real `pmset -g batt` output wraps the percentage in "<n>%;", which
            // breaks the parser (see upstream bug) — we feed a clean "<n>%"
            // token here so we can verify the DI wiring independently.
            let pmset_body = b"Now drawing from 'AC Power'\n\
 -InternalBattery-0 (id=1234567)\t78% charging 1:23 remaining present: true\n";

            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "pmset" && args == ["-g", "batt"])
                .times(1)
                .named("pmset -g batt")
                .returns(move |_, _| {
                    Ok(CommandOutput {
                        status_code: Some(0),
                        success: true,
                        stdout: pmset_body.to_vec(),
                        stderr: Vec::new(),
                    })
                });

            let monitor = SystemMonitor::with_runner(Arc::new(mock));
            let info = monitor.get_info();
            // battery percent parsed from "78%" token.
            assert_eq!(info.battery_percentage, Some(78.0));
            // "charging" (and NOT "not charging") → is_charging = true.
            assert_eq!(info.battery_charging, Some(true));
        }

        #[test]
        fn get_info_handles_pmset_failure_gracefully() {
            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "pmset")
                .times(1)
                .returns(|_, _| {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "pmset missing",
                    ))
                });

            let monitor = SystemMonitor::with_runner(Arc::new(mock));
            let info = monitor.get_info();
            // runner err → .ok() → None → get_battery_info returns (None, None)
            assert_eq!(info.battery_percentage, None);
            assert_eq!(info.battery_charging, None);
        }
    }
}
