//! Extensions manager - discover and manage macOS system and browser extensions
//!
//! Manages 7 types of macOS extensions/plugins:
//! - Safari Extensions (App Extensions in Safari.app container)
//! - Spotlight Plugins (.mdimporter bundles)
//! - QuickLook Plugins (.qlgenerator / .appex bundles)
//! - Internet Plugins (legacy .plugin bundles - Flash, Java, etc.)
//! - Preference Panes (.prefPane bundles in system/user library)
//! - Chrome/Chromium Extensions (Chrome, Brave, Edge, Opera, Arc)
//! - Firefox Add-ons (WebExtensions from Firefox profiles)

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::utils::command_runner::PLUGINKIT_PATH;
use crate::utils::{CommandRunner, SystemCommandRunner};

mod chrome;
mod common;
mod firefox;
mod internet;
mod preference;
mod quicklook;
mod safari;
mod spotlight;

use common::category_order;

/// Extension category
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExtensionCategory {
    /// Safari web extensions (App Extensions)
    SafariExtension,
    /// Spotlight importer plugins (.mdimporter)
    SpotlightPlugin,
    /// QuickLook preview/thumbnail generators (.qlgenerator, .appex)
    QuickLookPlugin,
    /// Legacy internet plugins (.plugin) — Flash, Java, Silverlight, etc.
    InternetPlugin,
    /// System Preferences panes (.prefPane)
    PreferencePane,
    /// Chrome/Chromium browser extensions (Chrome, Brave, Edge, Opera, Arc)
    ChromeExtension,
    /// Firefox add-ons (WebExtensions)
    FirefoxAddon,
}

impl ExtensionCategory {
    /// Human-readable display name
    pub fn display_name(&self) -> &str {
        match self {
            Self::SafariExtension => "Safari Extensions",
            Self::SpotlightPlugin => "Spotlight Plugins",
            Self::QuickLookPlugin => "QuickLook Plugins",
            Self::InternetPlugin => "Internet Plugins",
            Self::PreferencePane => "Preference Panes",
            Self::ChromeExtension => "Chrome/Chromium Extensions",
            Self::FirefoxAddon => "Firefox Add-ons",
        }
    }

    /// Icon for terminal display
    pub fn icon(&self) -> &str {
        match self {
            Self::SafariExtension => "🌐",
            Self::SpotlightPlugin => "🔍",
            Self::QuickLookPlugin => "👁️",
            Self::InternetPlugin => "🔌",
            Self::PreferencePane => "⚙️",
            Self::ChromeExtension => "🧩",
            Self::FirefoxAddon => "🦊",
        }
    }

    /// File extension associated with this category
    pub fn file_extensions(&self) -> &[&str] {
        match self {
            Self::SafariExtension => &["appex"],
            Self::SpotlightPlugin => &["mdimporter"],
            Self::QuickLookPlugin => &["qlgenerator", "appex"],
            Self::InternetPlugin => &["plugin"],
            Self::PreferencePane => &["prefPane"],
            Self::ChromeExtension => &[],
            Self::FirefoxAddon => &["xpi"],
        }
    }

    /// All categories
    #[allow(clippy::should_implement_trait)]
    pub fn all() -> &'static [ExtensionCategory] {
        &[
            ExtensionCategory::SafariExtension,
            ExtensionCategory::SpotlightPlugin,
            ExtensionCategory::QuickLookPlugin,
            ExtensionCategory::InternetPlugin,
            ExtensionCategory::PreferencePane,
            ExtensionCategory::ChromeExtension,
            ExtensionCategory::FirefoxAddon,
        ]
    }
}

impl fmt::Display for ExtensionCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Information about an installed extension
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionInfo {
    /// Extension display name
    pub name: String,
    /// Bundle identifier (from Info.plist)
    pub bundle_id: Option<String>,
    /// Version string
    pub version: Option<String>,
    /// Extension category
    pub category: ExtensionCategory,
    /// Full path to the extension bundle
    pub path: PathBuf,
    /// Size in bytes
    pub size: u64,
    /// Whether this is a system extension (vs user-installed)
    pub is_system: bool,
}

/// Result of an extensions scan
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionsScanResult {
    /// All discovered extensions
    pub extensions: Vec<ExtensionInfo>,
    /// Total count
    pub total_count: usize,
    /// Total size in bytes
    pub total_size: u64,
    /// Count per category
    pub category_counts: Vec<(String, usize)>,
}

impl ExtensionsScanResult {
    /// Filter extensions by category
    pub fn by_category(&self, category: &ExtensionCategory) -> Vec<&ExtensionInfo> {
        self.extensions
            .iter()
            .filter(|e| &e.category == category)
            .collect()
    }

    /// Get only user-installed (removable) extensions
    pub fn user_extensions(&self) -> Vec<&ExtensionInfo> {
        self.extensions.iter().filter(|e| !e.is_system).collect()
    }
}

/// Extensions manager — scans and manages macOS extensions
pub struct ExtensionsManager {
    home_dir: PathBuf,
    runner: Arc<dyn CommandRunner>,
}

impl Default for ExtensionsManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtensionsManager {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        let home_dir = crate::home_dir().unwrap_or_else(|| {
            tracing::warn!("Cannot determine home directory for ExtensionsManager");
            PathBuf::from("/tmp/emerald-fallback")
        });
        Self { home_dir, runner }
    }

    /// Scan all extension categories
    pub fn scan_all(&self) -> Result<ExtensionsScanResult> {
        info!("Scanning all macOS extensions...");

        let mut all_extensions = Vec::new();

        all_extensions.extend(safari::scan_safari_extensions(&self.home_dir)?);
        all_extensions.extend(spotlight::scan_spotlight_plugins(&self.home_dir)?);
        all_extensions.extend(quicklook::scan_quicklook_plugins(&self.home_dir)?);
        all_extensions.extend(internet::scan_internet_plugins(&self.home_dir)?);
        all_extensions.extend(preference::scan_preference_panes(&self.home_dir)?);
        all_extensions.extend(chrome::scan_chrome_extensions(&self.home_dir)?);
        all_extensions.extend(firefox::scan_firefox_addons(&self.home_dir)?);

        // Sort by category then name
        all_extensions.sort_by(|a, b| {
            let cat_order = category_order(&a.category).cmp(&category_order(&b.category));
            cat_order.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        let total_count = all_extensions.len();
        let total_size: u64 = all_extensions.iter().map(|e| e.size).sum();

        // Category counts
        let mut category_counts = Vec::new();
        for cat in ExtensionCategory::all() {
            let count = all_extensions.iter().filter(|e| &e.category == cat).count();
            if count > 0 {
                category_counts.push((cat.display_name().to_string(), count));
            }
        }

        info!(
            "Found {} extensions ({})",
            total_count,
            bytesize::ByteSize(total_size)
        );

        Ok(ExtensionsScanResult {
            extensions: all_extensions,
            total_count,
            total_size,
            category_counts,
        })
    }

    /// Scan by specific category
    pub fn scan_category(&self, category: &ExtensionCategory) -> Result<Vec<ExtensionInfo>> {
        match category {
            ExtensionCategory::SafariExtension => safari::scan_safari_extensions(&self.home_dir),
            ExtensionCategory::SpotlightPlugin => spotlight::scan_spotlight_plugins(&self.home_dir),
            ExtensionCategory::QuickLookPlugin => quicklook::scan_quicklook_plugins(&self.home_dir),
            ExtensionCategory::InternetPlugin => internet::scan_internet_plugins(&self.home_dir),
            ExtensionCategory::PreferencePane => preference::scan_preference_panes(&self.home_dir),
            ExtensionCategory::ChromeExtension => chrome::scan_chrome_extensions(&self.home_dir),
            ExtensionCategory::FirefoxAddon => firefox::scan_firefox_addons(&self.home_dir),
        }
    }

    /// Ask the owning platform manager to unregister a supported extension.
    pub fn remove_extension(&self, extension: &ExtensionInfo) -> Result<()> {
        self.remove_extension_with_mode(extension, crate::cleaner::DeletionMode::PlatformManaged)
    }

    pub fn remove_extension_with_mode(
        &self,
        extension: &ExtensionInfo,
        mode: crate::cleaner::DeletionMode,
    ) -> Result<()> {
        let policy = crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::Extension);
        if mode != crate::cleaner::DeletionMode::PlatformManaged
            || !policy.allowed_modes.contains(&mode)
        {
            anyhow::bail!("extension removal requires platform-managed cleanup");
        }
        if extension.is_system {
            anyhow::bail!(
                "Cannot remove system extension: {} ({})",
                extension.name,
                extension.path.display()
            );
        }

        if !extension.path.exists() {
            anyhow::bail!("Extension not found at: {}", extension.path.display());
        }

        info!(
            "Removing extension: {} at {:?}",
            extension.name, extension.path
        );
        let output = match extension.category {
            ExtensionCategory::SafariExtension => self
                .runner
                .run(PLUGINKIT_PATH, &["-r", &extension.path.to_string_lossy()]),
            ExtensionCategory::QuickLookPlugin
                if extension.path.extension().and_then(|value| value.to_str()) == Some("appex") =>
            {
                self.runner
                    .run(PLUGINKIT_PATH, &["-r", &extension.path.to_string_lossy()])
            }
            _ => anyhow::bail!(
                "{} extensions must be removed with their owning app or vendor manager",
                extension.category.display_name()
            ),
        }
        .context("failed to invoke the extension platform manager")?;
        if !output.success {
            anyhow::bail!(
                "platform manager could not unregister {}: {}",
                extension.name,
                output.stderr_str().trim()
            );
        }
        info!(
            "Extension unregistered through platform manager: {}",
            extension.name
        );

        Ok(())
    }

    /// Get IDs of disabled Chrome/Chromium extensions across all browsers and profiles.
    ///
    /// Reads `Preferences` JSON from each Chromium profile and returns extension IDs
    /// whose state is 0 (disabled). Useful for UI to show enabled/disabled status.
    pub fn disabled_chrome_extensions(&self) -> std::collections::HashSet<String> {
        chrome::detect_disabled_chrome_extensions(&self.home_dir)
    }

    // ─────────────────────────────────────────────────────────────
    // Helper pass-throughs kept for test access
    // ─────────────────────────────────────────────────────────────

    #[cfg(test)]
    fn scan_bundle_dir(
        &self,
        dir: &std::path::Path,
        category: ExtensionCategory,
        file_exts: &[&str],
        is_system: bool,
    ) -> Result<Vec<ExtensionInfo>> {
        common::scan_bundle_dir(dir, category, file_exts, is_system)
    }

    #[cfg(test)]
    fn parse_extension_bundle(
        &self,
        bundle_path: &std::path::Path,
        category: ExtensionCategory,
        is_system: bool,
    ) -> Option<ExtensionInfo> {
        common::parse_extension_bundle(bundle_path, category, is_system)
    }

    #[cfg(test)]
    fn is_safari_extension(&self, appex_path: &std::path::Path) -> bool {
        common::is_safari_extension(appex_path)
    }

    #[cfg(test)]
    fn find_chromium_profiles(&self, base_dir: &std::path::Path) -> Vec<PathBuf> {
        chrome::find_chromium_profiles(base_dir)
    }

    #[cfg(test)]
    fn scan_chromium_extensions_dir(
        &self,
        ext_dir: &std::path::Path,
        browser_name: &str,
    ) -> Result<Vec<ExtensionInfo>> {
        chrome::scan_chromium_extensions_dir(ext_dir, browser_name)
    }

    #[cfg(test)]
    fn parse_chrome_manifest(
        &self,
        manifest_path: &std::path::Path,
        ext_dir: &std::path::Path,
        browser_name: &str,
    ) -> Option<ExtensionInfo> {
        chrome::parse_chrome_manifest(manifest_path, ext_dir, browser_name)
    }

    #[cfg(test)]
    fn resolve_chrome_i18n(&self, manifest_dir: &std::path::Path, msg_key: &str) -> Option<String> {
        chrome::resolve_chrome_i18n(manifest_dir, msg_key)
    }

    #[cfg(test)]
    fn scan_firefox_profile(&self, profile_dir: &std::path::Path) -> Result<Vec<ExtensionInfo>> {
        firefox::scan_firefox_profile(profile_dir)
    }

    #[cfg(test)]
    fn parse_firefox_addon(&self, addon: &serde_json::Value) -> Option<ExtensionInfo> {
        firefox::parse_firefox_addon(addon)
    }

    #[cfg(test)]
    fn scan_firefox_extensions_dir(&self, ext_dir: &std::path::Path) -> Result<Vec<ExtensionInfo>> {
        firefox::scan_firefox_extensions_dir(ext_dir)
    }

    #[cfg(test)]
    fn parse_firefox_manifest(
        &self,
        manifest_path: &std::path::Path,
        ext_dir: &std::path::Path,
    ) -> Option<ExtensionInfo> {
        firefox::parse_firefox_manifest(manifest_path, ext_dir)
    }

    #[cfg(test)]
    fn scan_chrome_extensions(&self) -> Result<Vec<ExtensionInfo>> {
        chrome::scan_chrome_extensions(&self.home_dir)
    }

    #[cfg(test)]
    fn scan_firefox_addons(&self) -> Result<Vec<ExtensionInfo>> {
        firefox::scan_firefox_addons(&self.home_dir)
    }
}

// ─────────────────────────────────────────────────────────────
// Free functions used from tests
// ─────────────────────────────────────────────────────────────

#[cfg(test)]
fn extract_plist_value(content: &str, key: &str) -> Option<String> {
    common::extract_plist_value(content, key)
}

#[cfg(test)]
fn calculate_dir_size(path: &std::path::Path) -> u64 {
    common::calculate_dir_size(path)
}

// ─────────────────────────────────────────────────────────────
// Tests
// ─────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn test_extension_category_display_name() {
        assert_eq!(
            ExtensionCategory::SafariExtension.display_name(),
            "Safari Extensions"
        );
        assert_eq!(
            ExtensionCategory::SpotlightPlugin.display_name(),
            "Spotlight Plugins"
        );
        assert_eq!(
            ExtensionCategory::QuickLookPlugin.display_name(),
            "QuickLook Plugins"
        );
        assert_eq!(
            ExtensionCategory::InternetPlugin.display_name(),
            "Internet Plugins"
        );
        assert_eq!(
            ExtensionCategory::PreferencePane.display_name(),
            "Preference Panes"
        );
        assert_eq!(
            ExtensionCategory::ChromeExtension.display_name(),
            "Chrome/Chromium Extensions"
        );
        assert_eq!(
            ExtensionCategory::FirefoxAddon.display_name(),
            "Firefox Add-ons"
        );
    }

    #[test]
    fn test_extension_category_icon() {
        assert_eq!(ExtensionCategory::SafariExtension.icon(), "🌐");
        assert_eq!(ExtensionCategory::SpotlightPlugin.icon(), "🔍");
        assert_eq!(ExtensionCategory::InternetPlugin.icon(), "🔌");
        assert_eq!(ExtensionCategory::PreferencePane.icon(), "⚙️");
        assert_eq!(ExtensionCategory::ChromeExtension.icon(), "🧩");
        assert_eq!(ExtensionCategory::FirefoxAddon.icon(), "🦊");
    }

    #[test]
    fn test_extension_category_file_extensions() {
        assert_eq!(
            ExtensionCategory::SpotlightPlugin.file_extensions(),
            &["mdimporter"]
        );
        assert_eq!(
            ExtensionCategory::InternetPlugin.file_extensions(),
            &["plugin"]
        );
        assert_eq!(
            ExtensionCategory::PreferencePane.file_extensions(),
            &["prefPane"]
        );
        assert!(ExtensionCategory::ChromeExtension
            .file_extensions()
            .is_empty());
        assert_eq!(ExtensionCategory::FirefoxAddon.file_extensions(), &["xpi"]);
    }

    #[test]
    fn test_extension_category_all() {
        assert_eq!(ExtensionCategory::all().len(), 7);
    }

    #[test]
    fn test_extension_info_serialization() {
        let ext = ExtensionInfo {
            name: "TestPlugin".into(),
            bundle_id: Some("com.test.plugin".into()),
            version: Some("1.0".into()),
            category: ExtensionCategory::SpotlightPlugin,
            path: PathBuf::from("/Library/Spotlight/TestPlugin.mdimporter"),
            size: 1024,
            is_system: false,
        };

        let json = serde_json::to_string(&ext).unwrap();
        assert!(json.contains("TestPlugin"));
        assert!(json.contains("com.test.plugin"));

        let deserialized: ExtensionInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.name, "TestPlugin");
        assert_eq!(deserialized.bundle_id, Some("com.test.plugin".into()));
        assert_eq!(deserialized.version, Some("1.0".into()));
        assert_eq!(deserialized.category, ExtensionCategory::SpotlightPlugin);
        assert_eq!(deserialized.size, 1024);
        assert!(!deserialized.is_system);
    }

    #[test]
    fn test_extensions_scan_result_by_category() {
        let result = ExtensionsScanResult {
            extensions: vec![
                ExtensionInfo {
                    name: "Plugin A".into(),
                    bundle_id: None,
                    version: None,
                    category: ExtensionCategory::SpotlightPlugin,
                    path: PathBuf::from("/a"),
                    size: 100,
                    is_system: false,
                },
                ExtensionInfo {
                    name: "Plugin B".into(),
                    bundle_id: None,
                    version: None,
                    category: ExtensionCategory::QuickLookPlugin,
                    path: PathBuf::from("/b"),
                    size: 200,
                    is_system: true,
                },
                ExtensionInfo {
                    name: "Plugin C".into(),
                    bundle_id: None,
                    version: None,
                    category: ExtensionCategory::SpotlightPlugin,
                    path: PathBuf::from("/c"),
                    size: 300,
                    is_system: false,
                },
            ],
            total_count: 3,
            total_size: 600,
            category_counts: vec![
                ("Spotlight Plugins".into(), 2),
                ("QuickLook Plugins".into(), 1),
            ],
        };

        let spotlight = result.by_category(&ExtensionCategory::SpotlightPlugin);
        assert_eq!(spotlight.len(), 2);

        let quicklook = result.by_category(&ExtensionCategory::QuickLookPlugin);
        assert_eq!(quicklook.len(), 1);

        let safari = result.by_category(&ExtensionCategory::SafariExtension);
        assert_eq!(safari.len(), 0);
    }

    #[test]
    fn test_extensions_scan_result_user_extensions() {
        let result = ExtensionsScanResult {
            extensions: vec![
                ExtensionInfo {
                    name: "System Plugin".into(),
                    bundle_id: None,
                    version: None,
                    category: ExtensionCategory::InternetPlugin,
                    path: PathBuf::from("/a"),
                    size: 100,
                    is_system: true,
                },
                ExtensionInfo {
                    name: "User Plugin".into(),
                    bundle_id: None,
                    version: None,
                    category: ExtensionCategory::InternetPlugin,
                    path: PathBuf::from("/b"),
                    size: 200,
                    is_system: false,
                },
            ],
            total_count: 2,
            total_size: 300,
            category_counts: vec![("Internet Plugins".into(), 2)],
        };

        let user = result.user_extensions();
        assert_eq!(user.len(), 1);
        assert_eq!(user[0].name, "User Plugin");
    }

    #[test]
    fn test_extract_plist_value() {
        let plist = r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.example.spotlight</string>
    <key>CFBundleShortVersionString</key>
    <string>2.1.0</string>
    <key>CFBundleName</key>
    <string>ExampleImporter</string>
</dict>
</plist>"#;

        assert_eq!(
            extract_plist_value(plist, "CFBundleIdentifier"),
            Some("com.example.spotlight".into())
        );
        assert_eq!(
            extract_plist_value(plist, "CFBundleShortVersionString"),
            Some("2.1.0".into())
        );
        assert_eq!(
            extract_plist_value(plist, "CFBundleName"),
            Some("ExampleImporter".into())
        );
        assert_eq!(extract_plist_value(plist, "NonExistentKey"), None);
    }

    #[test]
    fn test_parse_extension_bundle_with_plist() {
        let temp = TempDir::new().unwrap();

        // Create a fake .mdimporter bundle with Info.plist
        let bundle_path = temp.path().join("Test.mdimporter");
        let contents_dir = bundle_path.join("Contents");
        fs::create_dir_all(&contents_dir).unwrap();

        let plist_content = r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.test.importer</string>
    <key>CFBundleShortVersionString</key>
    <string>3.0</string>
</dict>
</plist>"#;
        fs::write(contents_dir.join("Info.plist"), plist_content).unwrap();

        // Add a fake binary for size calculation
        fs::write(contents_dir.join("MacOS/TestBin"), vec![0u8; 512]).ok();
        fs::create_dir_all(contents_dir.join("MacOS")).unwrap();
        fs::write(contents_dir.join("MacOS/TestBin"), vec![0u8; 512]).unwrap();

        let manager = ExtensionsManager::new();
        let info = manager
            .parse_extension_bundle(&bundle_path, ExtensionCategory::SpotlightPlugin, false)
            .unwrap();

        assert_eq!(info.name, "Test");
        assert_eq!(info.bundle_id, Some("com.test.importer".into()));
        assert_eq!(info.version, Some("3.0".into()));
        assert_eq!(info.category, ExtensionCategory::SpotlightPlugin);
        assert!(!info.is_system);
        assert!(info.size > 0);
    }

    #[test]
    fn test_parse_extension_bundle_no_plist() {
        let temp = TempDir::new().unwrap();

        // Bundle without Info.plist
        let bundle_path = temp.path().join("NoPlist.qlgenerator");
        fs::create_dir_all(&bundle_path).unwrap();

        let manager = ExtensionsManager::new();
        let info = manager
            .parse_extension_bundle(&bundle_path, ExtensionCategory::QuickLookPlugin, true)
            .unwrap();

        assert_eq!(info.name, "NoPlist");
        assert!(info.bundle_id.is_none());
        assert!(info.version.is_none());
        assert!(info.is_system);
    }

    #[test]
    fn test_scan_bundle_dir() {
        let temp = TempDir::new().unwrap();

        // Create 2 fake .mdimporter bundles
        for name in &["Alpha.mdimporter", "Beta.mdimporter"] {
            let p = temp.path().join(name);
            fs::create_dir_all(&p).unwrap();
        }
        // And a non-matching file
        fs::write(temp.path().join("readme.txt"), "not a plugin").unwrap();

        let manager = ExtensionsManager::new();
        let results = manager
            .scan_bundle_dir(
                temp.path(),
                ExtensionCategory::SpotlightPlugin,
                &["mdimporter"],
                false,
            )
            .unwrap();

        assert_eq!(results.len(), 2);
        let names: Vec<&str> = results.iter().map(|r| r.name.as_str()).collect();
        assert!(names.contains(&"Alpha"));
        assert!(names.contains(&"Beta"));
    }

    #[test]
    fn test_scan_bundle_dir_nonexistent() {
        let manager = ExtensionsManager::new();
        let results = manager
            .scan_bundle_dir(
                std::path::Path::new("/nonexistent/path/for/testing"),
                ExtensionCategory::InternetPlugin,
                &["plugin"],
                false,
            )
            .unwrap();
        assert!(results.is_empty());
    }

    #[test]
    fn test_remove_extension_system_blocked() {
        let ext = ExtensionInfo {
            name: "SystemPlugin".into(),
            bundle_id: None,
            version: None,
            category: ExtensionCategory::SpotlightPlugin,
            path: PathBuf::from("/System/Library/Spotlight/SystemPlugin.mdimporter"),
            size: 1000,
            is_system: true,
        };

        let manager = ExtensionsManager::new();
        let result = manager.remove_extension(&ext);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Cannot remove system extension"));
    }

    #[test]
    fn test_remove_extension_not_found() {
        let ext = ExtensionInfo {
            name: "GhostPlugin".into(),
            bundle_id: None,
            version: None,
            category: ExtensionCategory::InternetPlugin,
            path: PathBuf::from("/tmp/nonexistent/GhostPlugin.plugin"),
            size: 0,
            is_system: false,
        };

        let manager = ExtensionsManager::new();
        let result = manager.remove_extension(&ext);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Extension not found"));
    }

    #[test]
    fn remove_extension_uses_typed_platform_manager_and_preserves_bundle() {
        let temp = TempDir::new().unwrap();
        let bundle = temp.path().join("Example.appex");
        fs::create_dir(&bundle).unwrap();
        let expected = bundle.to_string_lossy().into_owned();

        let mock = std::sync::Arc::new(crate::utils::command_runner::mock::MockRunner::new());
        mock.expect(move |program, args| {
            program == PLUGINKIT_PATH && args == ["-r", expected.as_str()]
        })
        .times(1)
        .named("pluginkit unregister extension")
        .returns_ok("");
        let manager = ExtensionsManager::with_runner(mock.clone());
        let extension = ExtensionInfo {
            name: "Example".into(),
            bundle_id: Some("com.example.extension".into()),
            version: Some("1.0".into()),
            category: ExtensionCategory::SafariExtension,
            path: bundle.clone(),
            size: 0,
            is_system: false,
        };

        manager.remove_extension(&extension).unwrap();

        assert!(
            bundle.exists(),
            "platform unregister must not delete the bundle"
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn remove_extension_rejects_generic_filesystem_mode() {
        let manager = ExtensionsManager::new();
        let extension = ExtensionInfo {
            name: "Example".into(),
            bundle_id: Some("com.example.extension".into()),
            version: None,
            category: ExtensionCategory::SafariExtension,
            path: PathBuf::from("/tmp/example.appex"),
            size: 0,
            is_system: false,
        };

        let error = manager
            .remove_extension_with_mode(&extension, crate::cleaner::DeletionMode::PermanentDelete)
            .unwrap_err();
        assert!(error.to_string().contains("platform-managed"));
    }

    #[test]
    fn test_calculate_dir_size() {
        let temp = TempDir::new().unwrap();
        fs::write(temp.path().join("a.txt"), vec![0u8; 100]).unwrap();
        fs::write(temp.path().join("b.txt"), vec![0u8; 200]).unwrap();
        let sub = temp.path().join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("c.txt"), vec![0u8; 300]).unwrap();

        let size = calculate_dir_size(temp.path());
        assert_eq!(size, 600);
    }

    #[test]
    fn test_calculate_dir_size_single_file() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("single.dat");
        fs::write(&file, vec![0u8; 1024]).unwrap();

        assert_eq!(calculate_dir_size(&file), 1024);
    }

    #[test]
    fn test_is_safari_extension_true() {
        let temp = TempDir::new().unwrap();
        let appex = temp.path().join("test.appex");
        let contents = appex.join("Contents");
        fs::create_dir_all(&contents).unwrap();

        let plist = r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>NSExtensionPointIdentifier</key>
    <string>com.apple.Safari.web-extension</string>
</dict>
</plist>"#;
        fs::write(contents.join("Info.plist"), plist).unwrap();

        let manager = ExtensionsManager::new();
        assert!(manager.is_safari_extension(&appex));
    }

    #[test]
    fn test_is_safari_extension_false() {
        let temp = TempDir::new().unwrap();
        let appex = temp.path().join("test.appex");
        let contents = appex.join("Contents");
        fs::create_dir_all(&contents).unwrap();

        let plist = r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>NSExtensionPointIdentifier</key>
    <string>com.apple.FinderSync</string>
</dict>
</plist>"#;
        fs::write(contents.join("Info.plist"), plist).unwrap();

        let manager = ExtensionsManager::new();
        assert!(!manager.is_safari_extension(&appex));
    }

    #[test]
    fn test_extensions_manager_creation() {
        let manager = ExtensionsManager::new();
        assert!(!manager.home_dir.as_os_str().is_empty());
    }

    #[test]
    fn test_extensions_manager_default() {
        let manager = ExtensionsManager::default();
        assert!(!manager.home_dir.as_os_str().is_empty());
    }

    #[test]
    #[ignore = "layer-b: scans current user and system extension locations read-only"]
    fn test_scan_all_runs_without_crash() {
        let manager = ExtensionsManager::new();
        let result = manager.scan_all();
        assert!(result.is_ok());
    }

    #[test]
    fn test_category_order() {
        assert!(
            category_order(&ExtensionCategory::SafariExtension)
                < category_order(&ExtensionCategory::PreferencePane)
        );
        assert!(
            category_order(&ExtensionCategory::SpotlightPlugin)
                < category_order(&ExtensionCategory::InternetPlugin)
        );
        assert!(
            category_order(&ExtensionCategory::PreferencePane)
                < category_order(&ExtensionCategory::ChromeExtension)
        );
        assert!(
            category_order(&ExtensionCategory::ChromeExtension)
                < category_order(&ExtensionCategory::FirefoxAddon)
        );
    }

    #[test]
    #[ignore = "layer-b: scans current Spotlight importer locations read-only"]
    fn test_scan_category_spotlight() {
        let manager = ExtensionsManager::new();
        let result = manager.scan_category(&ExtensionCategory::SpotlightPlugin);
        assert!(result.is_ok());
    }

    // ─────────────────────────────────────────────────────────────
    // Chrome/Chromium extension tests
    // ─────────────────────────────────────────────────────────────

    #[test]
    fn test_find_chromium_profiles() {
        let temp = TempDir::new().unwrap();
        let base = temp.path();

        // Create Default + Profile 1 + Profile 3 + unrelated dir
        fs::create_dir_all(base.join("Default")).unwrap();
        fs::create_dir_all(base.join("Profile 1")).unwrap();
        fs::create_dir_all(base.join("Profile 3")).unwrap();
        fs::create_dir_all(base.join("Crashpad")).unwrap();
        fs::write(base.join("Local State"), "{}").unwrap();

        let manager = ExtensionsManager::new();
        let profiles = manager.find_chromium_profiles(base);

        assert!(profiles.contains(&base.join("Default")));
        assert!(profiles.contains(&base.join("Profile 1")));
        assert!(profiles.contains(&base.join("Profile 3")));
        assert!(!profiles.iter().any(|p| p.ends_with("Crashpad")));
        assert_eq!(profiles.len(), 3);
    }

    #[test]
    fn test_parse_chrome_manifest_basic() {
        let temp = TempDir::new().unwrap();

        // Create extension structure: ext_id/1.0.0/manifest.json
        let ext_dir = temp.path().join("abcdef1234567890");
        let ver_dir = ext_dir.join("1.0.0_0");
        fs::create_dir_all(&ver_dir).unwrap();

        let manifest = r#"{
            "name": "uBlock Origin",
            "version": "1.55.0",
            "manifest_version": 3,
            "description": "An efficient blocker"
        }"#;
        fs::write(ver_dir.join("manifest.json"), manifest).unwrap();

        let manager = ExtensionsManager::new();
        let info = manager
            .parse_chrome_manifest(&ver_dir.join("manifest.json"), &ext_dir, "Chrome")
            .unwrap();

        assert_eq!(info.name, "uBlock Origin [Chrome]");
        assert_eq!(info.version, Some("1.55.0".into()));
        assert_eq!(info.bundle_id, Some("abcdef1234567890".into()));
        assert_eq!(info.category, ExtensionCategory::ChromeExtension);
        assert!(!info.is_system);
    }

    #[test]
    fn test_parse_chrome_manifest_localized() {
        let temp = TempDir::new().unwrap();

        let ext_dir = temp.path().join("localized_ext");
        let ver_dir = ext_dir.join("2.0.0_0");
        let locale_dir = ver_dir.join("_locales/en");
        fs::create_dir_all(&locale_dir).unwrap();

        let manifest = r#"{
            "name": "__MSG_appName__",
            "version": "2.0.0"
        }"#;
        fs::write(ver_dir.join("manifest.json"), manifest).unwrap();

        let messages = r#"{
            "appName": {
                "message": "My Cool Extension"
            }
        }"#;
        fs::write(locale_dir.join("messages.json"), messages).unwrap();

        let manager = ExtensionsManager::new();
        let info = manager
            .parse_chrome_manifest(&ver_dir.join("manifest.json"), &ext_dir, "Brave")
            .unwrap();

        assert_eq!(info.name, "My Cool Extension [Brave]");
        assert_eq!(info.version, Some("2.0.0".into()));
    }

    #[test]
    fn test_resolve_chrome_i18n_missing_locale() {
        let temp = TempDir::new().unwrap();
        let manifest_dir = temp.path();

        let manager = ExtensionsManager::new();
        let result = manager.resolve_chrome_i18n(manifest_dir, "appName");
        assert!(result.is_none());
    }

    #[test]
    fn test_resolve_chrome_i18n_case_insensitive() {
        let temp = TempDir::new().unwrap();
        let locale_dir = temp.path().join("_locales/en");
        fs::create_dir_all(&locale_dir).unwrap();

        let messages = r#"{
            "AppName": {
                "message": "Resolved Name"
            }
        }"#;
        fs::write(locale_dir.join("messages.json"), messages).unwrap();

        let manager = ExtensionsManager::new();
        // Key is "appName" but JSON has "AppName" — case-insensitive match
        let result = manager.resolve_chrome_i18n(temp.path(), "appName");
        assert_eq!(result, Some("Resolved Name".into()));
    }

    #[test]
    fn test_scan_chromium_extensions_dir() {
        let temp = TempDir::new().unwrap();
        let ext_dir = temp.path();

        // Extension 1: normal
        let ext1_dir = ext_dir.join("ext_id_1/1.0.0_0");
        fs::create_dir_all(&ext1_dir).unwrap();
        fs::write(
            ext1_dir.join("manifest.json"),
            r#"{"name": "Ext One", "version": "1.0"}"#,
        )
        .unwrap();

        // Extension 2: with multiple versions — should pick latest
        let ext2_v1 = ext_dir.join("ext_id_2/1.0.0_0");
        let ext2_v2 = ext_dir.join("ext_id_2/2.0.0_0");
        fs::create_dir_all(&ext2_v1).unwrap();
        fs::create_dir_all(&ext2_v2).unwrap();
        fs::write(
            ext2_v1.join("manifest.json"),
            r#"{"name": "Ext Two Old", "version": "1.0"}"#,
        )
        .unwrap();
        fs::write(
            ext2_v2.join("manifest.json"),
            r#"{"name": "Ext Two New", "version": "2.0"}"#,
        )
        .unwrap();

        // Non-extension file
        fs::write(ext_dir.join("not_an_ext.txt"), "ignore").unwrap();

        let manager = ExtensionsManager::new();
        let results = manager
            .scan_chromium_extensions_dir(ext_dir, "Chrome")
            .unwrap();

        assert_eq!(results.len(), 2);
        let names: Vec<&str> = results.iter().map(|r| r.name.as_str()).collect();
        assert!(names.contains(&"Ext One [Chrome]"));
        assert!(names.contains(&"Ext Two New [Chrome]"));
        assert!(!names.iter().any(|n| n.contains("Old")));
    }

    #[test]
    fn test_scan_chromium_extensions_dir_empty() {
        let temp = TempDir::new().unwrap();
        let manager = ExtensionsManager::new();
        let results = manager
            .scan_chromium_extensions_dir(temp.path(), "Edge")
            .unwrap();
        assert!(results.is_empty());
    }

    #[test]
    fn test_chrome_extension_serde_roundtrip() {
        let ext = ExtensionInfo {
            name: "Test [Chrome]".into(),
            bundle_id: Some("abcdef123".into()),
            version: Some("1.0".into()),
            category: ExtensionCategory::ChromeExtension,
            path: PathBuf::from("/tmp/ext"),
            size: 2048,
            is_system: false,
        };
        let json = serde_json::to_string(&ext).unwrap();
        let deser: ExtensionInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(deser.name, "Test [Chrome]");
        assert_eq!(deser.category, ExtensionCategory::ChromeExtension);
    }

    // ─────────────────────────────────────────────────────────────
    // Firefox add-on tests
    // ─────────────────────────────────────────────────────────────

    #[test]
    fn test_parse_firefox_addon_extension() {
        let addon_json = serde_json::json!({
            "id": "uBlock0@raymondhill.net",
            "name": "uBlock Origin",
            "version": "1.55.0",
            "type": "extension",
            "path": "/tmp/fake/ublock.xpi",
            "location": "app-profile"
        });

        let manager = ExtensionsManager::new();
        let info = manager.parse_firefox_addon(&addon_json).unwrap();

        assert_eq!(info.name, "uBlock Origin");
        assert_eq!(info.version, Some("1.55.0".into()));
        assert_eq!(info.bundle_id, Some("uBlock0@raymondhill.net".into()));
        assert_eq!(info.category, ExtensionCategory::FirefoxAddon);
        assert!(!info.is_system);
    }

    #[test]
    fn test_parse_firefox_addon_skips_themes() {
        let theme_json = serde_json::json!({
            "id": "default-theme@mozilla.org",
            "name": "Default Theme",
            "version": "1.0",
            "type": "theme",
            "location": "app-builtin"
        });

        let manager = ExtensionsManager::new();
        let result = manager.parse_firefox_addon(&theme_json);
        assert!(result.is_none());
    }

    #[test]
    fn test_parse_firefox_addon_builtin_is_system() {
        let addon_json = serde_json::json!({
            "id": "builtin@mozilla.org",
            "name": "Builtin Extension",
            "version": "1.0",
            "type": "extension",
            "location": "app-builtin"
        });

        let manager = ExtensionsManager::new();
        let info = manager.parse_firefox_addon(&addon_json).unwrap();
        assert!(info.is_system);
    }

    #[test]
    fn test_scan_firefox_profile_with_extensions_json() {
        let temp = TempDir::new().unwrap();
        let profile = temp.path();

        let extensions_json = serde_json::json!({
            "addons": [
                {
                    "id": "ext1@test.com",
                    "name": "Extension One",
                    "version": "1.0",
                    "type": "extension",
                    "path": "/tmp/fake1",
                    "location": "app-profile"
                },
                {
                    "id": "theme@test.com",
                    "name": "Dark Theme",
                    "version": "2.0",
                    "type": "theme",
                    "location": "app-profile"
                },
                {
                    "id": "ext2@test.com",
                    "name": "Extension Two",
                    "version": "3.0",
                    "type": "extension",
                    "path": "/tmp/fake2",
                    "location": "app-profile"
                }
            ]
        });
        fs::write(
            profile.join("extensions.json"),
            serde_json::to_string(&extensions_json).unwrap(),
        )
        .unwrap();

        let manager = ExtensionsManager::new();
        let results = manager.scan_firefox_profile(profile).unwrap();

        // Should get 2 extensions (theme filtered out)
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].name, "Extension One");
        assert_eq!(results[1].name, "Extension Two");
    }

    #[test]
    fn test_scan_firefox_extensions_dir_xpi_fallback() {
        let temp = TempDir::new().unwrap();
        let ext_dir = temp.path();

        // XPI file
        fs::write(ext_dir.join("addon@test.com.xpi"), vec![0u8; 500]).unwrap();

        // Directory extension with manifest.json
        let dir_ext = ext_dir.join("dir_ext@test.com");
        fs::create_dir_all(&dir_ext).unwrap();
        fs::write(
            dir_ext.join("manifest.json"),
            r#"{"name": "Dir Extension", "version": "1.0"}"#,
        )
        .unwrap();

        // Non-extension file
        fs::write(ext_dir.join("readme.txt"), "ignore").unwrap();

        let manager = ExtensionsManager::new();
        let results = manager.scan_firefox_extensions_dir(ext_dir).unwrap();

        assert_eq!(results.len(), 2);
        let names: Vec<&str> = results.iter().map(|r| r.name.as_str()).collect();
        assert!(names.contains(&"addon@test.com"));
        assert!(names.contains(&"Dir Extension"));
    }

    #[test]
    fn test_parse_firefox_manifest() {
        let temp = TempDir::new().unwrap();
        let ext_dir = temp.path().join("my-addon@example.com");
        fs::create_dir_all(&ext_dir).unwrap();

        let manifest = r#"{
            "name": "My Firefox Addon",
            "version": "4.2.1",
            "manifest_version": 2
        }"#;
        fs::write(ext_dir.join("manifest.json"), manifest).unwrap();

        let manager = ExtensionsManager::new();
        let info = manager
            .parse_firefox_manifest(&ext_dir.join("manifest.json"), &ext_dir)
            .unwrap();

        assert_eq!(info.name, "My Firefox Addon");
        assert_eq!(info.version, Some("4.2.1".into()));
        assert_eq!(info.bundle_id, Some("my-addon@example.com".into()));
        assert_eq!(info.category, ExtensionCategory::FirefoxAddon);
        assert!(!info.is_system);
    }

    #[test]
    fn test_firefox_addon_serde_roundtrip() {
        let ext = ExtensionInfo {
            name: "Firefox Test".into(),
            bundle_id: Some("test@mozilla.org".into()),
            version: Some("2.0".into()),
            category: ExtensionCategory::FirefoxAddon,
            path: PathBuf::from("/tmp/addon"),
            size: 4096,
            is_system: false,
        };
        let json = serde_json::to_string(&ext).unwrap();
        let deser: ExtensionInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(deser.name, "Firefox Test");
        assert_eq!(deser.category, ExtensionCategory::FirefoxAddon);
    }

    #[test]
    fn test_scan_chrome_extensions_no_crash() {
        let manager = ExtensionsManager::new();
        let result = manager.scan_chrome_extensions();
        assert!(result.is_ok());
    }

    #[test]
    fn test_scan_firefox_addons_no_crash() {
        let manager = ExtensionsManager::new();
        let result = manager.scan_firefox_addons();
        assert!(result.is_ok());
    }

    #[test]
    fn test_extension_category_display_trait() {
        assert_eq!(
            format!("{}", ExtensionCategory::SafariExtension),
            "Safari Extensions"
        );
        assert_eq!(
            format!("{}", ExtensionCategory::ChromeExtension),
            "Chrome/Chromium Extensions"
        );
        assert_eq!(
            format!("{}", ExtensionCategory::FirefoxAddon),
            "Firefox Add-ons"
        );
    }

    #[test]
    fn test_extension_category_display_all_variants() {
        // Ensure Display works for all 7 categories
        for cat in ExtensionCategory::all() {
            let displayed = format!("{cat}");
            assert_eq!(displayed, cat.display_name());
            assert!(!displayed.is_empty());
        }
    }
}
