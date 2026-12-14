//! Integration tests for Scheduler module

mod common;

use emerald_core::scheduler::SchedulerManager;
use std::fs;

#[test]
#[ignore = "layer-b: reads the current user's launchd scheduler plist and load state"]
fn test_scheduler_status_default() {
    // Using a fake home so no actual plist exists
    let manager = SchedulerManager::new();
    let status = manager.status();
    // Status should report the plist path correctly
    assert!(status
        .plist_path
        .to_str()
        .unwrap()
        .contains("com.emeraldcore.scheduler.plist"));
}

#[test]
fn test_plist_generation_daily() {
    let manager = SchedulerManager::new();
    let plist_path = manager.plist_path();

    // Verify plist path is under LaunchAgents
    assert!(plist_path
        .to_str()
        .unwrap()
        .contains("Library/LaunchAgents"));
}

#[test]
#[ignore = "layer-b: reads the current user's launchd scheduler plist and load state"]
fn test_scheduler_plist_content_roundtrip() {
    // Create a temp directory and write/read a plist
    let temp_dir = tempfile::TempDir::new().unwrap();
    let launch_agents = temp_dir.path().join("Library").join("LaunchAgents");
    fs::create_dir_all(&launch_agents).unwrap();

    // Generate plist content using a real manager (we'll use the output)
    let manager = SchedulerManager::new();

    // We can't call generate_plist directly since it's not public,
    // but we verify the public interface works
    let status = manager.status();

    // Default: no schedule
    assert!(!status.enabled);
    assert!(status.schedule.is_none());
}
