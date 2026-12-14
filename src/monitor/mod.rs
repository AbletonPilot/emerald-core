//! System monitor module
//!
//! This module provides functionality for:
//! - CPU usage monitoring
//! - Memory usage monitoring  
//! - Disk usage monitoring
//! - Process management
//! - Battery status (MacBook)
//! - Network monitoring (Wi-Fi, interfaces, speed test)

pub mod battery;
pub mod devices;
#[cfg(target_os = "macos")]
mod macos_memory;
pub mod network;
mod process_manager;
mod system_monitor;
#[cfg(target_os = "macos")]
pub mod user_processes;

pub use battery::BatteryMonitor;
pub use devices::DeviceMonitor;
pub use network::NetworkMonitor;
pub use process_manager::{ProcessInfo, ProcessManager};
pub use system_monitor::{DiskInfo, SystemMonitor};

use tracing::info;

use crate::models::SystemInfo;

/// Main monitor that coordinates all monitoring operations
pub struct Monitor {
    system_monitor: SystemMonitor,
    process_manager: ProcessManager,
}

impl Monitor {
    /// Create a new Monitor instance
    pub fn new() -> Self {
        info!("Initializing Monitor module");
        Self {
            system_monitor: SystemMonitor::new(),
            process_manager: ProcessManager::new(),
        }
    }

    /// Get current system information
    pub fn system_info(&mut self) -> SystemInfo {
        self.system_monitor.refresh();
        self.system_monitor.get_info()
    }

    /// Get system monitor reference
    pub fn system(&mut self) -> &mut SystemMonitor {
        &mut self.system_monitor
    }

    /// Get process manager reference
    pub fn processes(&mut self) -> &mut ProcessManager {
        &mut self.process_manager
    }
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}
