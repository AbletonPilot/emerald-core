//! Common test utilities for integration tests

use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Create a temporary directory tree with fake junk files for testing
#[allow(dead_code)]
pub fn create_junk_tree() -> TempDir {
    let temp = TempDir::new().expect("Failed to create temp dir");

    // DS_Store files
    fs::write(temp.path().join(".DS_Store"), "fake ds_store").unwrap();

    // Log files
    let logs_dir = temp.path().join("Logs");
    fs::create_dir_all(&logs_dir).unwrap();
    fs::write(logs_dir.join("system.log"), "log data here").unwrap();

    // Cache files
    let cache_dir = temp.path().join("Caches");
    fs::create_dir_all(&cache_dir).unwrap();
    let big_cache = vec![0u8; 1024];
    fs::write(cache_dir.join("com.example.cache"), &big_cache).unwrap();

    temp
}

/// Create a fake .app bundle for testing
#[allow(dead_code)]
pub fn create_fake_app(parent: &Path, name: &str, bundle_id: &str) -> PathBuf {
    let app_path = parent.join(format!("{name}.app"));
    let contents = app_path.join("Contents");
    let macos = contents.join("MacOS");

    fs::create_dir_all(&macos).unwrap();
    fs::write(
        contents.join("Info.plist"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>{bundle_id}</string>
    <key>CFBundleShortVersionString</key>
    <string>1.0.0</string>
    <key>CFBundleName</key>
    <string>{name}</string>
</dict>
</plist>"#
        ),
    )
    .unwrap();
    fs::write(macos.join(name), "#!/bin/bash\necho hello").unwrap();

    app_path
}

/// Create a fake LaunchAgent plist for testing
#[allow(dead_code)]
pub fn create_fake_launch_agent(dir: &Path, label: &str, program: &str) -> PathBuf {
    let plist_path = dir.join(format!("{label}.plist"));
    fs::write(
        &plist_path,
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>Program</key>
    <string>{program}</string>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>"#
        ),
    )
    .unwrap();

    plist_path
}
