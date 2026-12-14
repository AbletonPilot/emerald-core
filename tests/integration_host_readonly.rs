//! Opt-in host-integrated verification (Layer B).
//!
//! These tests read the current Mac's filesystem and system services. They do
//! not mutate host state and are ignored unless explicitly selected.

use emerald_core::models::protection::ProtectionStatus;
use emerald_core::protection::MalwareScanner;
use emerald_core::speed::SpeedOptimizer;

#[test]
#[ignore = "layer-b: reads current macOS security and system state"]
fn host_xprotect_status_is_truthful() {
    let status = MalwareScanner::xprotect_status();
    assert_eq!(status.available, status.plist_path.is_some());
    if let Some(path) = status.plist_path {
        assert!(
            path.exists(),
            "reported XProtect plist must exist: {path:?}"
        );
    }
}

#[test]
#[ignore = "layer-b: scans current macOS high-risk paths read-only"]
fn host_quick_malware_scan_reports_consistent_state() {
    let result = MalwareScanner::new()
        .quick_scan()
        .expect("host quick malware scan should complete");

    match result.status {
        ProtectionStatus::Clean => assert!(result.threats.is_empty()),
        ProtectionStatus::ThreatsFound(count) => {
            assert_eq!(usize::try_from(count).unwrap(), result.threats.len());
        }
        ProtectionStatus::ScanIncomplete(reason) => {
            assert!(!reason.trim().is_empty());
        }
    }
}

#[test]
#[ignore = "layer-b: reads current macOS performance and Time Machine state"]
fn host_speed_diagnosis_is_bounded() {
    let diagnosis = SpeedOptimizer::new()
        .diagnose()
        .expect("host speed diagnosis should complete");
    assert!(diagnosis.overall_score <= 100);
    assert!(diagnosis.memory_usage_percent.is_finite());
    assert!((0.0..=100.0).contains(&diagnosis.memory_usage_percent));
    assert!(diagnosis.disk_usage_percent.is_finite());
    assert!((0.0..=100.0).contains(&diagnosis.disk_usage_percent));
}
