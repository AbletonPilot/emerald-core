//! Integration tests for scan operations

mod common;

use emerald_core::models::ScanOptions;
use emerald_core::scanner::Scanner;

#[test]
fn test_quick_scan_returns_result() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    std::fs::write(temp_dir.path().join("scan-fixture.log"), "fixture").unwrap();

    let scanner = Scanner::new();
    let options = ScanOptions {
        paths: vec![temp_dir.path().to_string_lossy().to_string()],
        ..Default::default()
    };
    let result = scanner.quick_scan(&options);
    assert!(result.is_ok());
    let scan_result = result.unwrap();
    assert!(scan_result.scan_duration.as_nanos() > 0);
}

#[test]
fn test_scan_custom_path() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    // Create some .DS_Store files
    std::fs::write(temp_dir.path().join(".DS_Store"), "fake").unwrap();
    let sub = temp_dir.path().join("subdir");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join(".DS_Store"), "fake").unwrap();

    let scanner = Scanner::new();
    let options = ScanOptions {
        paths: vec![temp_dir.path().to_string_lossy().to_string()],
        ..Default::default()
    };
    let result = scanner.quick_scan(&options).unwrap();

    // Should find at least the DS_Store files as junk
    assert!(
        result.junk_files.len() >= 2,
        "Expected >=2 junk files, got {}",
        result.junk_files.len()
    );
}
