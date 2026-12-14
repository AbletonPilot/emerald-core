//! Integration tests for Cloud Cleanup

mod common;

use emerald_core::cloud::{CloudProvider, CloudScanResult, CloudScanner};

#[test]
#[ignore = "layer-b: scans current cloud-provider folders read-only"]
fn test_cloud_scan_all_no_crash() {
    let scanner = CloudScanner::new();
    let result = scanner.scan_all();
    assert!(result.is_ok());
    let scan: CloudScanResult = result.unwrap();
    // Scan should complete (duration may be 0 if no providers found)
    assert!(
        scan.scan_duration_ms < 60_000,
        "Scan should not take more than 60s"
    );
}

#[test]
#[ignore = "layer-b: detects cloud providers from the current user profile read-only"]
fn test_cloud_detect_providers_returns_vec() {
    let scanner = CloudScanner::new();
    let providers = scanner.detect_providers();
    // Should return a Vec (may be empty if no cloud storage installed)
    // Each detected provider should have a valid root_path
    for (provider, path) in &providers {
        assert!(!path.as_os_str().is_empty());
        // Provider display name should not be empty
        assert!(!provider.display_name().is_empty());
    }
}

#[test]
fn test_cloud_provider_enum_complete() {
    // Ensure all 4 providers exist and have distinct display names
    let providers = [
        CloudProvider::ICloudDrive,
        CloudProvider::GoogleDrive,
        CloudProvider::OneDrive,
        CloudProvider::Dropbox,
    ];
    let names: Vec<&str> = providers.iter().map(|p| p.display_name()).collect();
    assert_eq!(names.len(), 4);
    // All names should be unique
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), 4);
}
