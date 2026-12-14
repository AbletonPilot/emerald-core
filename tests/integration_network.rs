//! Integration tests for network monitoring

mod common;

use emerald_core::monitor::NetworkMonitor;

#[test]
#[ignore = "layer-b: reads current network interface and connectivity state"]
fn test_network_get_status_returns_result() {
    let monitor = NetworkMonitor::new();
    let status = monitor.get_status().expect("get_status should not fail");
    // Quality score should be 0-100
    assert!(
        status.quality_score <= 100,
        "Quality score out of range: {}",
        status.quality_score
    );
}

#[test]
#[ignore = "layer-b: enumerates current network interfaces"]
fn test_network_interfaces_contain_loopback() {
    let monitor = NetworkMonitor::new();
    let interfaces = monitor
        .get_interfaces()
        .expect("get_interfaces should not fail");
    // Every macOS system should have a loopback interface (lo0)
    let has_loopback = interfaces.iter().any(|i| i.name == "lo0");
    assert!(
        has_loopback,
        "Expected loopback interface lo0, found: {:?}",
        interfaces.iter().map(|i| &i.name).collect::<Vec<_>>()
    );
}

#[test]
#[ignore = "layer-b: reads current network traffic counters"]
fn test_network_traffic_stats_no_crash() {
    let monitor = NetworkMonitor::new();
    let traffic = monitor
        .get_traffic_stats()
        .expect("get_traffic_stats should not fail");
    // Should return at least one interface with traffic data
    assert!(!traffic.is_empty(), "Expected at least one traffic entry");
}
