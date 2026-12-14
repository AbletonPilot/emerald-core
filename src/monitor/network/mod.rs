//! Network Monitor
//!
//! macOS network monitoring via system commands:
//! - Active network interfaces (Wi-Fi, Ethernet, etc.)
//! - IP addresses (local + public)
//! - Network throughput (bytes sent/received via netstat)
//! - Download speed test (configurable endpoint)
//! - Connection quality assessment (0–100 score)
//!
//! Wi-Fi signal/SSID details are read on the Swift side via CoreWLAN,
//! not exposed through this Rust surface.
//!
//! Maps to CleanMyMac X → The Menu → Wi-Fi / Network + Test Speed.

use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info};

use crate::utils::{CommandRunner, SystemCommandRunner};

mod dns;
mod interfaces;
mod quality;
mod speed_test;
mod traffic;

// Re-export all public types
pub use interfaces::{InterfaceType, NetworkInterface};
pub use quality::ConnectionQuality;
pub use speed_test::SpeedTestResult;
pub use traffic::NetworkTraffic;

// ---------------------------------------------------------------------------
// NetworkStatus
// ---------------------------------------------------------------------------

/// Overall network status
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkStatus {
    /// All detected interfaces
    pub interfaces: Vec<NetworkInterface>,
    /// Traffic stats per interface
    pub traffic: Vec<NetworkTraffic>,
    /// Public IP address (if reachable)
    pub public_ip: Option<String>,
    /// Whether internet is reachable
    pub internet_reachable: bool,
    /// DNS server(s)
    pub dns_servers: Vec<String>,
    /// Default gateway
    pub gateway: Option<String>,
    /// Overall connection quality score (0–100)
    pub quality_score: u8,
    /// Quality rating
    pub quality_rating: ConnectionQuality,
}

// ---------------------------------------------------------------------------
// NetworkMonitor
// ---------------------------------------------------------------------------

/// Network monitoring engine
#[derive(Clone)]
pub struct NetworkMonitor {
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for NetworkMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetworkMonitor")
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl NetworkMonitor {
    /// Create a new NetworkMonitor.
    pub fn new() -> Self {
        info!("Initializing NetworkMonitor");
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`NetworkMonitor`] with a caller-supplied [`CommandRunner`].
    ///
    /// Tests inject a mock runner to stub `ifconfig`/`scutil`/`route`/`curl`/
    /// `ping`/`netstat` invocations without shelling out.
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    /// Get comprehensive network status.
    pub fn get_status(&self) -> Result<NetworkStatus> {
        debug!("Gathering network status");

        let interfaces = self.get_interfaces()?;
        let traffic = self.get_traffic_stats().unwrap_or_default();
        let public_ip = self.get_public_ip();
        let internet_reachable = public_ip.is_some();
        let dns_servers = self.get_dns_servers().unwrap_or_default();
        let gateway = self.get_default_gateway();

        let quality_score = quality::calculate_quality_score(
            &interfaces,
            internet_reachable,
            &dns_servers,
            gateway.as_ref(),
        );
        let quality_rating = ConnectionQuality::from_score(quality_score);

        Ok(NetworkStatus {
            interfaces,
            traffic,
            public_ip,
            internet_reachable,
            dns_servers,
            gateway,
            quality_score,
            quality_rating,
        })
    }

    /// Scan all network interfaces via `ifconfig`.
    pub fn get_interfaces(&self) -> Result<Vec<NetworkInterface>> {
        interfaces::get_interfaces(self.runner.as_ref())
    }

    /// Get per-interface traffic statistics via `netstat -ib`.
    pub fn get_traffic_stats(&self) -> Result<Vec<NetworkTraffic>> {
        traffic::get_traffic_stats(self.runner.as_ref())
    }

    /// Run a basic download speed test.
    pub fn speed_test(&self) -> SpeedTestResult {
        speed_test::speed_test(self.runner.as_ref())
    }

    /// Get configured DNS servers from `scutil --dns`.
    pub fn get_dns_servers(&self) -> Result<Vec<String>> {
        dns::get_dns_servers(self.runner.as_ref())
    }

    /// Get default gateway from `route get default`.
    pub fn get_default_gateway(&self) -> Option<String> {
        dns::get_default_gateway(self.runner.as_ref())
    }

    /// Get public IP via macOS-friendly approach.
    fn get_public_ip(&self) -> Option<String> {
        debug!("Getting public IP");

        let output = self
            .runner
            .run("curl", &["-s", "-m", "5", "https://ifconfig.me"])
            .ok()?;

        if output.success {
            let ip = output.stdout_str().trim().to_string();
            // Basic validation: should look like an IP
            if ip.len() <= 45 && (ip.contains('.') || ip.contains(':')) {
                return Some(ip);
            }
        }
        None
    }
}

impl Default for NetworkMonitor {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Format bytes-per-second to human-readable speed
pub fn format_speed(bps: u64) -> String {
    let mbps = bps as f64 / 1_000_000.0 * 8.0; // bytes/s → megabits/s
    if mbps >= 1000.0 {
        format!("{:.1} Gbps", mbps / 1000.0)
    } else if mbps >= 1.0 {
        format!("{mbps:.1} Mbps")
    } else {
        let kbps = mbps * 1000.0;
        format!("{kbps:.0} Kbps")
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -- InterfaceType --

    #[test]
    fn test_interface_type_icon() {
        assert_eq!(InterfaceType::WiFi.icon(), "📶");
        assert_eq!(InterfaceType::Ethernet.icon(), "🔌");
        assert_eq!(InterfaceType::VPN.icon(), "🔒");
    }

    #[test]
    fn test_interface_type_display_name() {
        assert_eq!(InterfaceType::WiFi.display_name(), "Wi-Fi");
        assert_eq!(InterfaceType::Loopback.display_name(), "Loopback");
    }

    // -- ConnectionQuality --

    #[test]
    fn test_connection_quality_from_score() {
        assert_eq!(
            ConnectionQuality::from_score(95),
            ConnectionQuality::Excellent
        );
        assert_eq!(ConnectionQuality::from_score(80), ConnectionQuality::Good);
        assert_eq!(ConnectionQuality::from_score(55), ConnectionQuality::Fair);
        assert_eq!(ConnectionQuality::from_score(35), ConnectionQuality::Poor);
        assert_eq!(
            ConnectionQuality::from_score(10),
            ConnectionQuality::VeryPoor
        );
    }

    #[test]
    fn test_connection_quality_boundary() {
        assert_eq!(
            ConnectionQuality::from_score(90),
            ConnectionQuality::Excellent
        );
        assert_eq!(ConnectionQuality::from_score(89), ConnectionQuality::Good);
        assert_eq!(ConnectionQuality::from_score(70), ConnectionQuality::Good);
        assert_eq!(ConnectionQuality::from_score(69), ConnectionQuality::Fair);
        assert_eq!(ConnectionQuality::from_score(50), ConnectionQuality::Fair);
        assert_eq!(ConnectionQuality::from_score(49), ConnectionQuality::Poor);
        assert_eq!(ConnectionQuality::from_score(30), ConnectionQuality::Poor);
        assert_eq!(
            ConnectionQuality::from_score(29),
            ConnectionQuality::VeryPoor
        );
        assert_eq!(
            ConnectionQuality::from_score(0),
            ConnectionQuality::VeryPoor
        );
        assert_eq!(
            ConnectionQuality::from_score(100),
            ConnectionQuality::Excellent
        );
    }

    #[test]
    fn test_connection_quality_icon() {
        assert_eq!(ConnectionQuality::Excellent.icon(), "🟢");
        assert_eq!(ConnectionQuality::Good.icon(), "🟡");
        assert_eq!(ConnectionQuality::Fair.icon(), "🟠");
        assert_eq!(ConnectionQuality::Poor.icon(), "🔴");
        assert_eq!(ConnectionQuality::VeryPoor.icon(), "⚫");
    }

    #[test]
    fn test_connection_quality_display_name() {
        assert_eq!(ConnectionQuality::Excellent.display_name(), "Excellent");
        assert_eq!(ConnectionQuality::VeryPoor.display_name(), "Very Poor");
    }

    // -- Classify interface --

    #[test]
    fn test_classify_interface() {
        assert_eq!(
            interfaces::classify_interface("lo0"),
            InterfaceType::Loopback
        );
        assert_eq!(interfaces::classify_interface("en0"), InterfaceType::WiFi);
        assert_eq!(
            interfaces::classify_interface("en1"),
            InterfaceType::Ethernet
        );
        assert_eq!(
            interfaces::classify_interface("en5"),
            InterfaceType::Ethernet
        );
        assert_eq!(
            interfaces::classify_interface("bridge0"),
            InterfaceType::Bridge
        );
        assert_eq!(interfaces::classify_interface("utun0"), InterfaceType::VPN);
        assert_eq!(interfaces::classify_interface("ipsec0"), InterfaceType::VPN);
        assert_eq!(
            interfaces::classify_interface("awdl0"),
            InterfaceType::Other
        );
    }

    // -- format_speed --

    #[test]
    fn test_format_speed() {
        // 1 MB/s = 8 Mbps
        assert_eq!(format_speed(1_000_000), "8.0 Mbps");
        // 125 KB/s = 1 Mbps
        assert_eq!(format_speed(125_000), "1.0 Mbps");
        // 125 MB/s = 1 Gbps
        assert_eq!(format_speed(125_000_000), "1.0 Gbps");
        // 0
        assert_eq!(format_speed(0), "0 Kbps");
    }

    // -- NetworkMonitor creation --

    #[test]
    fn test_network_monitor_creation() {
        let monitor = NetworkMonitor::new();
        let _default = NetworkMonitor::default();
        // Should not panic
        let _ = monitor;
    }

    // -- get_interfaces --

    #[test]
    #[ignore = "layer-b: reads current macOS network interfaces"]
    fn test_get_interfaces_no_crash() {
        let monitor = NetworkMonitor::new();
        let result = monitor.get_interfaces();
        assert!(result.is_ok());
        let ifaces = result.unwrap();
        // Should have at least loopback
        assert!(!ifaces.is_empty());
        assert!(ifaces
            .iter()
            .any(|i| i.interface_type == InterfaceType::Loopback));
    }

    // -- get_traffic_stats --

    #[test]
    #[ignore = "layer-b: reads current macOS network interface counters"]
    fn test_get_traffic_stats_no_crash() {
        let monitor = NetworkMonitor::new();
        let result = monitor.get_traffic_stats();
        assert!(result.is_ok());
    }

    // -- get_dns_servers --

    #[test]
    #[ignore = "layer-b: reads current macOS DNS configuration"]
    fn test_get_dns_servers_no_crash() {
        let monitor = NetworkMonitor::new();
        let result = monitor.get_dns_servers();
        assert!(result.is_ok());
    }

    // -- get_status --

    #[test]
    #[ignore = "layer-b: reads current macOS network and reachability state"]
    fn test_get_status_no_crash() {
        let monitor = NetworkMonitor::new();
        let status = monitor.get_status();
        assert!(status.is_ok());
        let status = status.unwrap();
        // Should have at least one interface
        assert!(!status.interfaces.is_empty());
        // Quality score in range
        assert!(status.quality_score <= 100);
    }

    #[test]
    fn test_quality_score_consistency() {
        let monitor = NetworkMonitor::new();
        let status = monitor.get_status().unwrap();
        assert_eq!(
            status.quality_rating,
            ConnectionQuality::from_score(status.quality_score)
        );
    }

    // -- Serialization --

    #[test]
    fn test_network_interface_serialization() {
        let iface = NetworkInterface {
            name: "en0".to_string(),
            display_name: "Wi-Fi".to_string(),
            interface_type: InterfaceType::WiFi,
            is_active: true,
            ipv4: Some("192.168.1.5".to_string()),
            ipv6: None,
            mac_address: Some("aa:bb:cc:dd:ee:ff".to_string()),
        };
        let json = serde_json::to_string(&iface).unwrap();
        let deser: NetworkInterface = serde_json::from_str(&json).unwrap();
        assert_eq!(deser.name, "en0");
        assert_eq!(deser.interface_type, InterfaceType::WiFi);
    }

    #[test]
    fn test_speed_test_result_serialization() {
        let result = SpeedTestResult {
            download_bps: 12_500_000,
            download_display: "100.0 Mbps".to_string(),
            latency_ms: Some(12),
            duration_secs: 2.5,
            success: true,
            error: None,
        };
        let json = serde_json::to_string(&result).unwrap();
        let deser: SpeedTestResult = serde_json::from_str(&json).unwrap();
        assert_eq!(deser.download_bps, 12_500_000);
        assert!(deser.success);
    }

    #[test]
    fn test_network_traffic_serialization() {
        let traffic = NetworkTraffic {
            interface: "en0".to_string(),
            bytes_in: 1_000_000,
            bytes_out: 500_000,
            packets_in: 1000,
            packets_out: 800,
            errors_in: 0,
            errors_out: 0,
        };
        let json = serde_json::to_string(&traffic).unwrap();
        let deser: NetworkTraffic = serde_json::from_str(&json).unwrap();
        assert_eq!(deser.interface, "en0");
        assert_eq!(deser.bytes_in, 1_000_000);
    }

    #[test]
    fn test_interface_type_display_trait() {
        assert_eq!(format!("{}", InterfaceType::WiFi), "Wi-Fi");
        assert_eq!(format!("{}", InterfaceType::Ethernet), "Ethernet");
        assert_eq!(format!("{}", InterfaceType::VPN), "VPN");
    }

    #[test]
    fn test_connection_quality_display_trait() {
        assert_eq!(format!("{}", ConnectionQuality::Excellent), "Excellent");
        assert_eq!(format!("{}", ConnectionQuality::VeryPoor), "Very Poor");
    }

    // --- DI wire-through tests ---

    mod di_tests {
        use super::*;
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        #[test]
        fn with_runner_routes_dns_query_through_injected_runner() {
            let body = b"DNS configuration\nresolver #1\n  nameserver[0] : 9.9.9.9\n";
            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "scutil" && args == ["--dns"])
                .times(1)
                .named("scutil --dns")
                .returns(move |_, _| {
                    Ok(CommandOutput {
                        status_code: Some(0),
                        success: true,
                        stdout: body.to_vec(),
                        stderr: Vec::new(),
                    })
                });

            let monitor = NetworkMonitor::with_runner(Arc::new(mock));
            let dns = monitor.get_dns_servers().unwrap();
            assert_eq!(dns, vec!["9.9.9.9"]);
        }

        #[test]
        fn with_runner_routes_public_ip_curl_through_injected_runner() {
            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "curl" && args.contains(&"https://ifconfig.me"))
                .times(1)
                .named("curl ifconfig.me")
                .returns(|_, _| {
                    Ok(CommandOutput {
                        status_code: Some(0),
                        success: true,
                        stdout: b"203.0.113.42\n".to_vec(),
                        stderr: Vec::new(),
                    })
                });

            let monitor = NetworkMonitor::with_runner(Arc::new(mock));
            assert_eq!(monitor.get_public_ip().as_deref(), Some("203.0.113.42"));
        }

        #[test]
        fn with_runner_rejects_invalid_public_ip_responses() {
            // Server returns something that doesn't look like an IP — discard.
            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "curl")
                .times(1)
                .returns(|_, _| {
                    Ok(CommandOutput {
                        status_code: Some(0),
                        success: true,
                        stdout: b"<!DOCTYPE html> oops".to_vec(),
                        stderr: Vec::new(),
                    })
                });

            let monitor = NetworkMonitor::with_runner(Arc::new(mock));
            assert!(monitor.get_public_ip().is_none());
        }
    }
}
