//! Integration tests for Smart Care (5-axis SmartScanner)

mod common;

use emerald_core::smart_scan::SmartScanner;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[tokio::test]
#[ignore = "layer-b: scans the current Mac across all five Smart Care axes read-only"]
async fn test_smart_scan_returns_all_fields() {
    let scanner = SmartScanner::new();
    let result = scanner
        .smart_scan(Arc::new(AtomicBool::new(false)), None)
        .await;

    // SmartScan should complete without panic even if individual scans find nothing
    assert!(
        result.is_ok(),
        "SmartScan should succeed: {:?}",
        result.err()
    );

    let result = result.unwrap();
    // Basic structural checks
    assert!(result.scan_duration_ms > 0, "Scan should take nonzero time");
    // Speed score should be 0-100
    assert!(
        result.speed_diagnosis.overall_score <= 100,
        "Score should be 0-100, got {}",
        result.speed_diagnosis.overall_score
    );
    // Applications axis should be populated
    // (may be 0 apps in CI but struct should exist)
    assert!(result.applications.total_count == result.applications.installed_apps.len());
    // My Clutter axis should exist
    assert!(result.my_clutter.total_clutter_size >= result.my_clutter.duplicate_wasted);
}

#[tokio::test]
#[ignore = "layer-b: scans the current Mac across all five Smart Care axes read-only"]
async fn test_smart_scan_total_recoverable_consistency() {
    let scanner = SmartScanner::new();
    let result = scanner
        .smart_scan(Arc::new(AtomicBool::new(false)), None)
        .await
        .unwrap();

    let expected_total = result.junk_files.total_recoverable_space
        + result.mail_attachments.iter().map(|a| a.size).sum::<u64>()
        + result.trash_bins.iter().map(|t| t.size).sum::<u64>()
        + result
            .browser_data
            .iter()
            .map(|b| b.total_size)
            .sum::<u64>()
        + result.my_clutter.total_clutter_size;

    assert_eq!(
        result.total_recoverable, expected_total,
        "total_recoverable should equal sum of all 5-axis sizes"
    );
}

#[tokio::test]
#[ignore = "layer-b: runs live malware and system-state probes during Smart Care"]
async fn test_smart_scan_protection_present() {
    let scanner = SmartScanner::new();
    let result = scanner
        .smart_scan(Arc::new(AtomicBool::new(false)), None)
        .await
        .unwrap();

    // Protection result should always be populated (even if no threats found)
    let status_str = format!("{:?}", result.protection.status);
    assert!(
        !status_str.contains("Scan was not run"),
        "Protection scan should have actually run, got status: {status_str}"
    );
}

#[tokio::test]
#[ignore = "layer-b: enumerates applications installed on the current Mac"]
async fn test_smart_scan_applications_axis() {
    let scanner = SmartScanner::new();
    let result = scanner
        .smart_scan(Arc::new(AtomicBool::new(false)), None)
        .await
        .unwrap();

    // Applications axis should be consistent
    assert_eq!(
        result.applications.total_count,
        result.applications.installed_apps.len()
    );
    assert_eq!(
        result.applications.total_size,
        result
            .applications
            .installed_apps
            .iter()
            .map(|a| a.size)
            .sum::<u64>()
    );

    // Outdated apps should be a subset of installed apps
    for outdated in &result.applications.outdated_apps {
        assert!(
            outdated.age_days > 365,
            "Outdated app should be >365 days old"
        );
        assert!(
            result
                .applications
                .installed_apps
                .iter()
                .any(|a| a.bundle_id == outdated.bundle_id),
            "Outdated app should be in installed list"
        );
    }
}

#[tokio::test]
#[ignore = "layer-b: scans current user files for clutter read-only"]
async fn test_smart_scan_my_clutter_axis() {
    let scanner = SmartScanner::new();
    let result = scanner
        .smart_scan(Arc::new(AtomicBool::new(false)), None)
        .await
        .unwrap();

    // Each duplicate group should have at least 2 files
    for group in &result.my_clutter.duplicate_groups {
        assert!(group.len() >= 2, "Duplicate group should have >=2 files");
    }

    // Large files should all be > 100 MB
    for lf in &result.my_clutter.large_files {
        assert!(
            lf.size >= 100 * 1024 * 1024,
            "Large file should be >=100 MB"
        );
    }

    // Old files should all be > 365 days
    for of in &result.my_clutter.old_files {
        assert!(of.age_days >= 365, "Old file should be >=365 days old");
    }
}
