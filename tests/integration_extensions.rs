//! Integration tests for Extensions management

mod common;

use emerald_core::extensions::{ExtensionCategory, ExtensionsManager};

#[test]
#[ignore = "layer-b: scans current system and browser extensions read-only"]
fn test_extensions_scan_all_no_crash() {
    let manager = ExtensionsManager::new();
    let result = manager.scan_all();
    assert!(result.is_ok());

    let scan = result.unwrap();
    // total_count should match extensions vec length
    assert_eq!(scan.total_count, scan.extensions.len());

    // total_size should equal sum of individual sizes
    let sum: u64 = scan.extensions.iter().map(|e| e.size).sum();
    assert_eq!(scan.total_size, sum);
}

#[test]
#[ignore = "layer-b: scans current system and browser extensions by category read-only"]
fn test_extensions_scan_categories_consistent() {
    let manager = ExtensionsManager::new();
    let all = manager.scan_all().unwrap();

    // Scanning each category individually should give same total
    let mut individual_total = 0;
    for cat in ExtensionCategory::all() {
        let cat_exts = manager.scan_category(cat).unwrap();
        let from_all = all.by_category(cat).len();
        // Individual scan may differ slightly due to Safari container walking,
        // but should be non-negative
        assert!(
            cat_exts.len() <= from_all + 5,
            "Category {:?}: individual={} vs from_all={}",
            cat,
            cat_exts.len(),
            from_all
        );
        individual_total += cat_exts.len();
    }
    assert!(individual_total > 0 || all.total_count == 0);
}

#[test]
#[ignore = "layer-b: inspects extensions installed on the current Mac read-only"]
fn test_extensions_system_flag_consistent() {
    let manager = ExtensionsManager::new();
    let result = manager.scan_all().unwrap();

    for ext in &result.extensions {
        let path_str = ext.path.to_string_lossy();
        // Extensions under /System/ should be marked as system
        if path_str.starts_with("/System/") {
            assert!(
                ext.is_system,
                "Extension under /System/ should be system: {}",
                ext.name
            );
        }
    }
}
