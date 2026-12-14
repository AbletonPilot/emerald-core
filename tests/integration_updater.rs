//! Integration tests for App Updater

use emerald_core::updater::{UpdateSource, Updater};

#[test]
#[ignore = "layer-b: scans applications installed on the current Mac for Sparkle metadata"]
fn test_updater_check_sparkle_runs() {
    // Sparkle check scans /Applications for SUFeedURL in Info.plist
    let updater = Updater::new();
    let result = updater.check_updates(false, false, true);

    // Should complete without panic; sparkle_capable >= 0
    assert!(result.sparkle_capable <= result.updatable_apps.len() || result.sparkle_capable == 0);
    assert_eq!(result.brew_cask_outdated, 0);
    assert_eq!(result.mas_outdated, 0);
}

#[test]
#[ignore = "layer-b: invokes local package managers and scans installed applications"]
fn test_updater_check_all_sources() {
    // Run all checks — should not panic even if brew/mas are not available
    let updater = Updater::new();
    let result = updater.check_updates(true, true, true);

    // Just verify it completes successfully
    assert!(result.scan_duration_ms < 120_000); // Should complete in under 2 min
}

#[test]
fn test_update_source_serialization() {
    let sources = vec![
        UpdateSource::HomebrewCask,
        UpdateSource::MacAppStore,
        UpdateSource::Sparkle,
    ];

    for source in &sources {
        let json = serde_json::to_string(source).expect("serialize UpdateSource");
        let de: UpdateSource = serde_json::from_str(&json).expect("deserialize UpdateSource");
        assert_eq!(&de, source);
    }
}
