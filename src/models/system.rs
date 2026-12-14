//! System information types

use serde::{Deserialize, Serialize};

/// Memory usage threshold for "critical" status (80%)
const MEMORY_CRITICAL_THRESHOLD: f32 = 80.0;

/// Disk usage threshold for "critical" status (90%)
const DISK_CRITICAL_THRESHOLD: f32 = 90.0;

/// Battery percentage threshold for "low" status (20%)
const BATTERY_LOW_THRESHOLD: f32 = 20.0;

/// System information snapshot
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemInfo {
    /// CPU usage percentage (0-100)
    pub cpu_usage: f32,
    /// Number of CPU cores
    pub cpu_count: u32,
    /// Total physical memory in bytes
    pub memory_total: u64,
    /// Used memory in bytes
    pub memory_used: u64,
    /// Available memory in bytes. On macOS this is physical headroom outside
    /// app/wired/compressed memory (including reclaimable cache), not memory pressure.
    pub memory_available: u64,
    /// Total swap space in bytes
    pub swap_total: u64,
    /// Used swap space in bytes
    pub swap_used: u64,
    /// Total disk space in bytes
    pub disk_total: u64,
    /// Used disk space in bytes
    pub disk_used: u64,
    /// Available disk space in bytes
    pub disk_available: u64,
    /// Battery percentage (None if no battery)
    pub battery_percentage: Option<f32>,
    /// Whether battery is charging
    pub battery_charging: Option<bool>,
    /// System uptime in seconds
    pub uptime_seconds: u64,
    /// Operating system name
    pub os_name: String,
    /// Operating system version
    pub os_version: String,
    /// Hostname
    pub hostname: String,
}

impl SystemInfo {
    /// Get memory usage percentage
    pub fn memory_usage_percent(&self) -> f32 {
        if self.memory_total == 0 {
            0.0
        } else {
            (self.memory_used as f64 / self.memory_total as f64 * 100.0) as f32
        }
    }

    /// Get disk usage percentage
    pub fn disk_usage_percent(&self) -> f32 {
        if self.disk_total == 0 {
            0.0
        } else {
            (self.disk_used as f64 / self.disk_total as f64 * 100.0) as f32
        }
    }

    /// Get human-readable memory info
    pub fn human_readable_memory(&self) -> String {
        format!(
            "{} / {} ({:.1}%)",
            bytesize::ByteSize(self.memory_used),
            bytesize::ByteSize(self.memory_total),
            self.memory_usage_percent()
        )
    }

    /// Get human-readable disk info
    pub fn human_readable_disk(&self) -> String {
        format!(
            "{} / {} ({:.1}%)",
            bytesize::ByteSize(self.disk_used),
            bytesize::ByteSize(self.disk_total),
            self.disk_usage_percent()
        )
    }

    /// Get uptime as human-readable string
    pub fn human_readable_uptime(&self) -> String {
        let days = self.uptime_seconds / crate::SECS_PER_DAY;
        let hours = (self.uptime_seconds % crate::SECS_PER_DAY) / crate::SECS_PER_HOUR;
        let minutes = (self.uptime_seconds % crate::SECS_PER_HOUR) / 60;

        if days > 0 {
            format!("{days}d {hours}h {minutes}m")
        } else if hours > 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{minutes}m")
        }
    }

    /// Check if memory usage is high (> 80%)
    pub fn is_memory_critical(&self) -> bool {
        self.memory_usage_percent() > MEMORY_CRITICAL_THRESHOLD
    }

    /// Check if disk usage is high (> 90%)
    pub fn is_disk_critical(&self) -> bool {
        self.disk_usage_percent() > DISK_CRITICAL_THRESHOLD
    }

    /// Check if battery is low (< 20%)
    pub fn is_battery_low(&self) -> bool {
        self.battery_percentage
            .is_some_and(|p| p < BATTERY_LOW_THRESHOLD)
    }
}

impl Default for SystemInfo {
    fn default() -> Self {
        Self {
            cpu_usage: 0.0,
            cpu_count: 0,
            memory_total: 0,
            memory_used: 0,
            memory_available: 0,
            swap_total: 0,
            swap_used: 0,
            disk_total: 0,
            disk_used: 0,
            disk_available: 0,
            battery_percentage: None,
            battery_charging: None,
            uptime_seconds: 0,
            os_name: String::new(),
            os_version: String::new(),
            hostname: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_system_info(
        mem_used: u64,
        mem_total: u64,
        disk_used: u64,
        disk_total: u64,
    ) -> SystemInfo {
        SystemInfo {
            memory_used: mem_used,
            memory_total: mem_total,
            disk_used,
            disk_total,
            ..Default::default()
        }
    }

    #[test]
    fn test_memory_usage_percent() {
        let info = make_system_info(8_000_000_000, 16_000_000_000, 0, 0);
        assert!((info.memory_usage_percent() - 50.0).abs() < 0.1);
    }

    #[test]
    fn test_memory_usage_zero_total() {
        let info = make_system_info(0, 0, 0, 0);
        assert_eq!(info.memory_usage_percent(), 0.0);
    }

    #[test]
    fn test_disk_usage_percent() {
        let info = make_system_info(0, 0, 900_000_000_000, 1_000_000_000_000);
        assert!((info.disk_usage_percent() - 90.0).abs() < 0.1);
    }

    #[test]
    fn test_disk_usage_zero_total() {
        let info = make_system_info(0, 0, 0, 0);
        assert_eq!(info.disk_usage_percent(), 0.0);
    }

    #[test]
    fn test_is_memory_critical() {
        let critical = make_system_info(13_000_000_000, 16_000_000_000, 0, 0);
        assert!(critical.is_memory_critical()); // ~81%

        let ok = make_system_info(10_000_000_000, 16_000_000_000, 0, 0);
        assert!(!ok.is_memory_critical()); // ~62%
    }

    #[test]
    fn test_is_disk_critical() {
        let critical = make_system_info(0, 0, 950_000_000_000, 1_000_000_000_000);
        assert!(critical.is_disk_critical()); // 95%

        let ok = make_system_info(0, 0, 500_000_000_000, 1_000_000_000_000);
        assert!(!ok.is_disk_critical()); // 50%
    }

    #[test]
    fn test_is_battery_low() {
        let mut info = SystemInfo::default();
        assert!(!info.is_battery_low()); // None → false

        info.battery_percentage = Some(15.0);
        assert!(info.is_battery_low());

        info.battery_percentage = Some(50.0);
        assert!(!info.is_battery_low());
    }

    #[test]
    fn test_human_readable_uptime() {
        let mut info = SystemInfo {
            uptime_seconds: 90061,
            ..Default::default()
        };
        assert_eq!(info.human_readable_uptime(), "1d 1h 1m");

        info.uptime_seconds = 3660; // 1h 1m
        assert_eq!(info.human_readable_uptime(), "1h 1m");

        info.uptime_seconds = 300; // 5m
        assert_eq!(info.human_readable_uptime(), "5m");

        info.uptime_seconds = 0; // 0m
        assert_eq!(info.human_readable_uptime(), "0m");
    }

    #[test]
    fn test_human_readable_memory() {
        let info = make_system_info(8_000_000_000, 16_000_000_000, 0, 0);
        let readable = info.human_readable_memory();
        assert!(
            readable.contains("50.0%"),
            "Expected '50.0%' in '{readable}'"
        );
    }

    #[test]
    fn test_human_readable_disk() {
        let info = make_system_info(0, 0, 500_000_000_000, 1_000_000_000_000);
        let readable = info.human_readable_disk();
        assert!(
            readable.contains("50.0%"),
            "Expected '50.0%' in '{readable}'"
        );
    }

    #[test]
    fn test_system_info_default() {
        let info = SystemInfo::default();
        assert_eq!(info.cpu_usage, 0.0);
        assert_eq!(info.cpu_count, 0);
        assert_eq!(info.memory_total, 0);
        assert!(info.battery_percentage.is_none());
        assert!(info.os_name.is_empty());
    }

    #[test]
    fn test_system_info_serde_roundtrip() {
        let info = make_system_info(
            8_000_000_000,
            16_000_000_000,
            500_000_000_000,
            1_000_000_000_000,
        );
        let json = serde_json::to_string(&info).unwrap();
        let deserialized: SystemInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.memory_used, 8_000_000_000);
        assert_eq!(deserialized.disk_total, 1_000_000_000_000);
    }
}
