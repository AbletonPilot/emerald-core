//! Process manager
//!
//! Provides functionality to:
//! - List running processes
//! - Monitor resource-heavy processes
//! - Terminate processes

use std::cmp::Ordering;
use std::collections::HashMap;
use std::process::Command;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, RefreshKind, Signal, System};
use tracing::{debug, info, warn};

/// Information about a running process
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub cpu_usage: f32,
    pub memory_usage: u64,
    pub disk_read: u64,
    pub disk_write: u64,
    /// Cumulative network bytes received since `nettop` began tracking the
    /// process on this boot. `0` when [`ProcessManager::refresh_network_stats`]
    /// has never succeeded for the current snapshot. `#[serde(default)]`
    /// keeps JSON produced by earlier emerald-core versions deserializable.
    #[serde(default)]
    pub network_bytes_in: u64,
    /// Cumulative network bytes sent — mirror of [`Self::network_bytes_in`].
    #[serde(default)]
    pub network_bytes_out: u64,
    pub status: String,
    pub user: Option<String>,
}

/// Per-process network attribution snapshot keyed by PID, value is
/// `(bytes_in, bytes_out)`. Populated from one `nettop` invocation.
type NetworkStats = HashMap<u32, (u64, u64)>;

/// Process manager for monitoring and controlling processes
pub struct ProcessManager {
    system: System,
    /// Last-refreshed per-PID `(bytes_in, bytes_out)` cache. Empty until
    /// [`Self::refresh_network_stats`] succeeds at least once.
    network_stats: NetworkStats,
}

impl ProcessManager {
    /// Create a new ProcessManager
    pub fn new() -> Self {
        debug!("Initializing process manager");

        let system = System::new_with_specifics(
            RefreshKind::new().with_processes(ProcessRefreshKind::everything()),
        );

        Self {
            system,
            network_stats: HashMap::new(),
        }
    }

    /// Refresh process list
    pub fn refresh(&mut self) {
        self.system.refresh_processes();
    }

    /// Refresh twice, with the minimum CPU sampling interval in between, so
    /// per-process `cpu_usage()` is populated.
    ///
    /// sysinfo computes CPU% as the delta between two refreshes — a single
    /// `refresh()` always reports 0.0%. One-shot consumers (the CLI `top`
    /// command) must use this; the polling GUI gets deltas for free across its
    /// periodic ticks and keeps using [`refresh`](Self::refresh).
    pub fn refresh_cpu(&mut self) {
        self.system.refresh_processes();
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        self.system.refresh_processes();
    }

    /// Refresh per-process network attribution by spawning `nettop`.
    ///
    /// Runs `nettop -P -L 1 -x -J bytes_in,bytes_out` which produces one
    /// cumulative snapshot and exits. Subprocess startup is ~200–500 ms;
    /// callers should NOT invoke this on every tick — drive it from the
    /// monitor refresh loop only.
    ///
    /// Behavior on failure: leaves the existing cache intact (so a
    /// transient nettop hiccup does not zero out the GUI) and returns the
    /// error for the caller to log. The CLI / GUI surfaces the cached
    /// values until the next successful refresh.
    pub fn refresh_network_stats(&mut self) -> Result<()> {
        let output = Command::new("/usr/bin/nettop")
            .args(["-P", "-L", "1", "-x", "-J", "bytes_in,bytes_out"])
            .output()
            .context("failed to spawn /usr/bin/nettop")?;

        if !output.status.success() {
            anyhow::bail!(
                "nettop exited non-zero ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        self.network_stats = parse_nettop_output(&stdout);
        debug!(
            "refreshed network attribution for {} pids",
            self.network_stats.len()
        );
        Ok(())
    }

    /// Inject a pre-parsed network-stats snapshot. Test-only entry point so
    /// integration tests can exercise [`Self::top_network_processes`]
    /// without spawning `nettop`. Production callers must use
    /// [`Self::refresh_network_stats`].
    #[cfg(test)]
    pub(crate) fn set_network_stats_for_test(&mut self, stats: NetworkStats) {
        self.network_stats = stats;
    }

    /// Get all running processes
    pub fn list_processes(&self) -> Vec<ProcessInfo> {
        self.system
            .processes()
            .iter()
            .map(|(pid, process)| {
                let pid_u32 = pid.as_u32();
                let (net_in, net_out) = self.network_stats.get(&pid_u32).copied().unwrap_or((0, 0));
                ProcessInfo {
                    pid: pid_u32,
                    name: process.name().to_string(),
                    cpu_usage: process.cpu_usage(),
                    memory_usage: process.memory(),
                    disk_read: process.disk_usage().read_bytes,
                    disk_write: process.disk_usage().written_bytes,
                    network_bytes_in: net_in,
                    network_bytes_out: net_out,
                    status: format!("{:?}", process.status()),
                    user: process.user_id().map(|u| u.to_string()),
                }
            })
            .collect()
    }

    /// Get processes sorted by CPU usage (highest first)
    pub fn top_cpu_processes(&self, limit: usize) -> Vec<ProcessInfo> {
        let mut processes = self.list_processes();
        processes.sort_by(|a, b| {
            b.cpu_usage
                .partial_cmp(&a.cpu_usage)
                .unwrap_or(Ordering::Equal)
        });
        processes.truncate(limit);
        processes
    }

    /// Get processes sorted by memory usage (highest first)
    pub fn top_memory_processes(&self, limit: usize) -> Vec<ProcessInfo> {
        let mut processes = self.list_processes();
        processes.sort_by_key(|b| std::cmp::Reverse(b.memory_usage));
        processes.truncate(limit);
        processes
    }

    /// Get processes sorted by total network usage (bytes_in + bytes_out),
    /// highest first. Requires [`Self::refresh_network_stats`] to have
    /// succeeded; otherwise every process reports `0` and the order is
    /// arbitrary.
    pub fn top_network_processes(&self, limit: usize) -> Vec<ProcessInfo> {
        let mut processes = self.list_processes();
        processes.sort_by(|a, b| {
            let a_total = a.network_bytes_in.saturating_add(a.network_bytes_out);
            let b_total = b.network_bytes_in.saturating_add(b.network_bytes_out);
            b_total.cmp(&a_total)
        });
        processes.truncate(limit);
        processes
    }

    /// Get processes using more than threshold CPU
    pub fn high_cpu_processes(&self, threshold: f32) -> Vec<ProcessInfo> {
        self.list_processes()
            .into_iter()
            .filter(|p| p.cpu_usage > threshold)
            .collect()
    }

    /// Get processes using more than threshold memory (bytes)
    pub fn high_memory_processes(&self, threshold: u64) -> Vec<ProcessInfo> {
        self.list_processes()
            .into_iter()
            .filter(|p| p.memory_usage > threshold)
            .collect()
    }

    /// Get information about a specific process
    pub fn get_process(&self, pid: u32) -> Option<ProcessInfo> {
        let pid = Pid::from_u32(pid);
        self.system.process(pid).map(|process| {
            let pid_u32 = pid.as_u32();
            let (net_in, net_out) = self.network_stats.get(&pid_u32).copied().unwrap_or((0, 0));
            ProcessInfo {
                pid: pid_u32,
                name: process.name().to_string(),
                cpu_usage: process.cpu_usage(),
                memory_usage: process.memory(),
                disk_read: process.disk_usage().read_bytes,
                disk_write: process.disk_usage().written_bytes,
                network_bytes_in: net_in,
                network_bytes_out: net_out,
                status: format!("{:?}", process.status()),
                user: process.user_id().map(|u| u.to_string()),
            }
        })
    }

    /// Protected PIDs that must never be killed (kernel, launchd)
    const PROTECTED_PIDS: &[u32] = &[0, 1];

    /// System-critical process names that must never be killed.
    /// Killing any of these causes system instability or forced logout/reboot.
    const PROTECTED_NAMES: &[&str] = &[
        // Core kernel / init
        "kernel_task",
        "launchd",
        // Display / UI — killing causes immediate logout
        "WindowServer",
        "loginwindow",
        "Finder",
        "Dock",
        "SystemUIServer",
        // System daemons — killing causes cascading failures
        "cfprefsd",
        "diskarbitrationd",
        "coreservicesd",
        "logd",
        "notifyd",
        "opendirectoryd",
        "securityd",
        "trustd",
        "mds",
        "mds_stores",
        "fseventsd",
        "powerd",
        "configd",
        "usermanagerd",
        "launchservicesd",
        "UserEventAgent",
        "CommCenter",
        "lsd",
        "coreaudiod",
        "mediaserverd",
    ];

    /// Check if a process is protected from termination.
    /// Protected = system PID, system-critical name, or running as root (EUID=0).
    fn is_protected_process(&self, pid: u32) -> Option<String> {
        if Self::PROTECTED_PIDS.contains(&pid) {
            return Some(format!("protected system process (PID {pid})"));
        }

        let spid = Pid::from_u32(pid);
        let process = self.system.process(spid)?;
        let name = process.name();

        if Self::PROTECTED_NAMES.contains(&name) {
            return Some(format!("protected system process '{name}'"));
        }

        // Block killing root-owned processes (EUID=0) — these are typically
        // system daemons that can cause instability if killed.
        if let Some(uid) = process.user_id() {
            if uid.to_string() == "0" {
                return Some(format!("root-owned process '{name}'"));
            }
        }

        None
    }

    /// Terminate a process by PID
    pub fn terminate_process(&self, pid: u32) -> Result<()> {
        if let Some(reason) = self.is_protected_process(pid) {
            anyhow::bail!("Cannot terminate {reason} (PID {pid})");
        }

        let spid = Pid::from_u32(pid);

        if let Some(process) = self.system.process(spid) {
            info!("Terminating process {} ({})", pid, process.name());

            if process.kill_with(Signal::Term).is_some() {
                Ok(())
            } else {
                warn!("Failed to terminate process {}", pid);
                anyhow::bail!("Failed to terminate process {pid}");
            }
        } else {
            anyhow::bail!("Process {pid} not found");
        }
    }

    /// Force kill a process by PID
    pub fn kill_process(&self, pid: u32) -> Result<()> {
        if let Some(reason) = self.is_protected_process(pid) {
            anyhow::bail!("Cannot kill {reason} (PID {pid})");
        }

        let spid = Pid::from_u32(pid);

        if let Some(process) = self.system.process(spid) {
            warn!("Force killing process {} ({})", pid, process.name());

            if process.kill_with(Signal::Kill).is_some() {
                Ok(())
            } else {
                anyhow::bail!("Failed to kill process {pid}");
            }
        } else {
            anyhow::bail!("Process {pid} not found");
        }
    }

    /// Find processes by name
    pub fn find_by_name(&self, name: &str) -> Vec<ProcessInfo> {
        let name_lower = name.to_lowercase();

        self.list_processes()
            .into_iter()
            .filter(|p| p.name.to_lowercase().contains(&name_lower))
            .collect()
    }

    /// Get total number of running processes
    pub fn process_count(&self) -> usize {
        self.system.processes().len()
    }
}

impl Default for ProcessManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Parse the comma-separated body of `nettop -P -L 1 -x -J bytes_in,bytes_out`.
///
/// Expected format:
/// ```text
/// ,bytes_in,bytes_out,
/// syslogd.358,0,11017,
/// mDNSResponder.481,8339616,2007098,
/// ```
///
/// The first field is `process_name.PID` where `process_name` may contain
/// embedded dots (e.g. `com.apple.foo.6022`), so we split on the LAST `.`
/// to extract the PID. Unparseable rows are silently skipped — nettop
/// occasionally emits malformed lines for transient processes that exit
/// mid-capture, and dropping one row is preferable to dropping the whole
/// snapshot.
fn parse_nettop_output(stdout: &str) -> NetworkStats {
    stdout
        .lines()
        .filter_map(|line| {
            // Header row (starts with leading comma) and empty lines.
            if line.is_empty() || line.starts_with(',') {
                return None;
            }
            let mut fields = line.split(',');
            let name_and_pid = fields.next()?;
            let bytes_in: u64 = fields.next()?.trim().parse().ok()?;
            let bytes_out: u64 = fields.next()?.trim().parse().ok()?;
            // Split on the LAST '.' so process names with embedded dots
            // (e.g. `com.apple.WebKit.6022`) still surface the trailing PID.
            let pid_str = name_and_pid.rsplit_once('.')?.1;
            let pid: u32 = pid_str.parse().ok()?;
            Some((pid, (bytes_in, bytes_out)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_process_manager() {
        let mut manager = ProcessManager::new();
        manager.refresh();

        let processes = manager.list_processes();
        assert!(!processes.is_empty());

        let top_cpu = manager.top_cpu_processes(5);
        assert!(top_cpu.len() <= 5);
    }

    #[test]
    fn test_process_manager_default() {
        let manager = ProcessManager::default();
        // Default uses new() which initializes with sysinfo's process snapshot
        assert!(manager.process_count() > 0);
    }

    #[test]
    fn test_process_count() {
        let mut manager = ProcessManager::new();
        manager.refresh();
        assert!(manager.process_count() > 0);
    }

    #[test]
    fn test_top_memory_processes() {
        let mut manager = ProcessManager::new();
        manager.refresh();

        let top = manager.top_memory_processes(3);
        assert!(top.len() <= 3);
        // Should be sorted descending
        for w in top.windows(2) {
            assert!(w[0].memory_usage >= w[1].memory_usage);
        }
    }

    #[test]
    fn test_find_by_name() {
        let mut manager = ProcessManager::new();
        manager.refresh();

        // "kernel_task" or equivalent always exists on macOS
        let results = manager.find_by_name("kernel");
        // Case-insensitive search
        for proc in &results {
            assert!(proc.name.to_lowercase().contains("kernel"));
        }
    }

    #[test]
    fn test_find_by_name_no_match() {
        let mut manager = ProcessManager::new();
        manager.refresh();

        let results = manager.find_by_name("__nonexistent_process_xyz__");
        assert!(results.is_empty());
    }

    #[test]
    fn test_get_process_nonexistent() {
        let manager = ProcessManager::new();
        assert!(manager.get_process(u32::MAX).is_none());
    }

    #[test]
    fn test_process_info_serde_roundtrip() {
        let info = ProcessInfo {
            pid: 1234,
            name: "test_process".to_string(),
            cpu_usage: 5.5,
            memory_usage: 1024 * 1024,
            disk_read: 4096,
            disk_write: 2048,
            network_bytes_in: 0,
            network_bytes_out: 0,
            status: "Running".to_string(),
            user: Some("root".to_string()),
        };

        let json = serde_json::to_string(&info).unwrap();
        let restored: ProcessInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.pid, 1234);
        assert_eq!(restored.name, "test_process");
        assert_eq!(restored.cpu_usage, 5.5);
        assert_eq!(restored.memory_usage, 1024 * 1024);
    }

    // ── Security tests ────────────────────────────────────────

    #[test]
    fn test_cannot_terminate_pid_0() {
        let manager = ProcessManager::new();
        let result = manager.terminate_process(0);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("protected system process"));
    }

    #[test]
    fn test_cannot_terminate_pid_1() {
        let manager = ProcessManager::new();
        let result = manager.terminate_process(1);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("protected system process"));
    }

    #[test]
    fn test_cannot_kill_pid_0() {
        let manager = ProcessManager::new();
        let result = manager.kill_process(0);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("protected system process"));
    }

    #[test]
    fn test_cannot_kill_pid_1() {
        let manager = ProcessManager::new();
        let result = manager.kill_process(1);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("protected system process"));
    }

    // ── Network attribution ──────────────────────────────────

    #[test]
    fn test_parse_nettop_output_typical() {
        let fixture = "\
,bytes_in,bytes_out,
syslogd.358,0,11017,
mDNSResponder.481,8339616,2007098,
rapportd.604,0,0,
";
        let stats = parse_nettop_output(fixture);
        assert_eq!(stats.len(), 3);
        assert_eq!(stats[&358], (0, 11_017));
        assert_eq!(stats[&481], (8_339_616, 2_007_098));
        assert_eq!(stats[&604], (0, 0));
    }

    #[test]
    fn test_parse_nettop_output_skips_header() {
        // The leading-comma header row must never be parsed as data.
        let fixture = ",bytes_in,bytes_out,\nsyslogd.358,1,2,";
        let stats = parse_nettop_output(fixture);
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[&358], (1, 2));
    }

    #[test]
    fn test_parse_nettop_output_process_name_with_dots() {
        // Reverse-DNS process names (com.apple.WebKit.WebContent) must
        // split on the LAST dot to extract the PID, not the first.
        let fixture = "com.apple.WebKit.6022,100,200,";
        let stats = parse_nettop_output(fixture);
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[&6022], (100, 200));
    }

    #[test]
    fn test_parse_nettop_output_drops_malformed_rows() {
        // Rows with non-numeric byte counts or missing PIDs are silently
        // dropped — nettop occasionally emits partial lines for transient
        // processes that exit mid-capture, and one bad row should not
        // sink the entire snapshot.
        let fixture = "\
,bytes_in,bytes_out,
good_proc.100,1,2,
malformed_no_pid,3,4,
truncated_pid.notanumber,5,6,
nonnumeric_bytes.200,abc,xyz,
also_good.300,7,8,
";
        let stats = parse_nettop_output(fixture);
        assert_eq!(stats.len(), 2);
        assert_eq!(stats[&100], (1, 2));
        assert_eq!(stats[&300], (7, 8));
    }

    #[test]
    fn test_parse_nettop_output_empty() {
        assert!(parse_nettop_output("").is_empty());
        assert!(parse_nettop_output(",bytes_in,bytes_out,\n").is_empty());
    }

    #[test]
    fn test_parse_nettop_output_large_values() {
        // u64 ceiling — terabyte-scale daemons should not overflow.
        let fixture = format!("daemon.42,{},{},\n", u64::MAX, u64::MAX);
        let stats = parse_nettop_output(&fixture);
        assert_eq!(stats[&42], (u64::MAX, u64::MAX));
    }

    #[test]
    fn test_process_info_default_network_fields() {
        // Live sysinfo enumeration must produce zero network bytes when
        // refresh_network_stats() has never run — proving that
        // list_processes() never panics on an empty cache.
        let mut manager = ProcessManager::new();
        manager.refresh();
        for p in manager.list_processes() {
            assert_eq!(p.network_bytes_in, 0, "pid {} had nonzero in", p.pid);
            assert_eq!(p.network_bytes_out, 0, "pid {} had nonzero out", p.pid);
        }
    }

    #[test]
    fn test_top_network_processes_uses_injected_stats() {
        let mut manager = ProcessManager::new();
        manager.refresh();

        // Pick a real PID from the live snapshot, attach synthetic
        // network usage to it, then verify it sorts to the top.
        let real_pid = manager
            .list_processes()
            .into_iter()
            .next()
            .expect("at least one process should exist")
            .pid;

        let mut stats = HashMap::new();
        stats.insert(real_pid, (1_000_000, 2_000_000));
        manager.set_network_stats_for_test(stats);

        let top = manager.top_network_processes(1);
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].pid, real_pid);
        assert_eq!(top[0].network_bytes_in, 1_000_000);
        assert_eq!(top[0].network_bytes_out, 2_000_000);
    }

    #[test]
    fn test_top_network_processes_sorts_by_in_plus_out() {
        let mut manager = ProcessManager::new();
        manager.refresh();

        let pids: Vec<u32> = manager
            .list_processes()
            .into_iter()
            .take(3)
            .map(|p| p.pid)
            .collect();
        assert!(pids.len() >= 2, "need at least 2 live processes");

        // pid[0]: total = 5, pid[1]: total = 100, pid[2] (if present): total = 50
        let mut stats = HashMap::new();
        stats.insert(pids[0], (5, 0));
        stats.insert(pids[1], (50, 50));
        if pids.len() == 3 {
            stats.insert(pids[2], (25, 25));
        }
        manager.set_network_stats_for_test(stats);

        let top = manager.top_network_processes(3);
        // First must be pids[1] (total 100), regardless of how many pids exist.
        assert_eq!(top[0].pid, pids[1]);
        assert_eq!(top[0].network_bytes_in + top[0].network_bytes_out, 100);
    }

    #[test]
    fn test_process_info_serde_backward_compat_no_network_fields() {
        // JSON produced by an earlier emerald-core version (pre-network)
        // must still deserialize. #[serde(default)] keeps consumers stable
        // across upgrades.
        let legacy_json = r#"{
            "pid": 1234,
            "name": "test_process",
            "cpu_usage": 5.5,
            "memory_usage": 1048576,
            "disk_read": 4096,
            "disk_write": 2048,
            "status": "Running",
            "user": "root"
        }"#;
        let restored: ProcessInfo = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(restored.pid, 1234);
        assert_eq!(restored.network_bytes_in, 0);
        assert_eq!(restored.network_bytes_out, 0);
    }
}
