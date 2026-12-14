//! Startup items and login items manager
//!
//! Manages items that run at login/startup:
//! - Login Items (System Preferences > Users & Groups > Login Items)
//! - Launch Agents (~/Library/LaunchAgents)
//! - Launch Daemons (system-wide, requires sudo)

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::utils::command_runner::{LAUNCHCTL_PATH, OSASCRIPT_PATH, PLIST_BUDDY_PATH};
use crate::utils::{CommandRunner, SystemCommandRunner};

pub mod broken_items;
pub use broken_items::{BrokenLoginItem, BrokenLoginItemsResult, BrokenLoginItemsScanner};

/// Login item type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemType {
    LoginItem,
    LaunchAgent,
    LaunchDaemon,
}

/// Startup item info
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartupItem {
    pub name: String,
    pub path: PathBuf,
    pub item_type: ItemType,
    pub enabled: bool,
    pub program: Option<String>,
}

/// Startup items manager
#[derive(Clone)]
pub struct StartupManager {
    home_dir: PathBuf,
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for StartupManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StartupManager")
            .field("home_dir", &self.home_dir)
            // `runner` is a trait object — show only its presence, not contents.
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Default for StartupManager {
    fn default() -> Self {
        Self::new()
    }
}

impl StartupManager {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`StartupManager`] with a caller-supplied [`CommandRunner`].
    ///
    /// Unit tests stage a `MockRunner` here to drive `launchctl` / `osascript`
    /// without shelling out. Production code uses [`Self::new`] which injects
    /// the default [`crate::utils::SystemCommandRunner`].
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        let home_dir = crate::home_dir().unwrap_or_else(|| {
            tracing::warn!("Cannot determine home directory for StartupManager");
            PathBuf::from("/tmp/emerald-fallback")
        });
        Self { home_dir, runner }
    }

    /// List all startup items
    pub fn list_startup_items(&self) -> Result<Vec<StartupItem>> {
        info!("Scanning startup items");

        let mut items = Vec::new();

        // User Launch Agents
        let user_agents = self.home_dir.join("Library/LaunchAgents");
        if user_agents.exists() {
            items.extend(self.scan_launch_items(&user_agents, ItemType::LaunchAgent)?);
        }

        // System Launch Agents
        let system_agents = PathBuf::from("/Library/LaunchAgents");
        if system_agents.exists() {
            items.extend(self.scan_launch_items(&system_agents, ItemType::LaunchAgent)?);
        }

        // System Launch Daemons (requires elevated permissions to modify)
        let system_daemons = PathBuf::from("/Library/LaunchDaemons");
        if system_daemons.exists() {
            items.extend(self.scan_launch_items(&system_daemons, ItemType::LaunchDaemon)?);
        }

        // Login Items (from System Preferences)
        items.extend(self.list_login_items()?);

        info!("Found {} startup items", items.len());
        Ok(items)
    }

    /// Scan Launch Agents/Daemons directory
    fn scan_launch_items(&self, dir: &Path, item_type: ItemType) -> Result<Vec<StartupItem>> {
        let mut items = Vec::new();

        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();

                if path.extension().and_then(|e| e.to_str()) == Some("plist") {
                    if let Some(name) = path.file_stem().and_then(|n| n.to_str()) {
                        // Check if enabled
                        let enabled = self.is_launch_item_enabled(&path);

                        // Try to read plist to get program path
                        let program = self.read_launch_item_program(&path);

                        items.push(StartupItem {
                            name: name.to_string(),
                            path: path.clone(),
                            item_type,
                            enabled,
                            program,
                        });
                    }
                }
            }
        }

        Ok(items)
    }

    /// Check if launch item is enabled (not disabled by launchctl)
    fn is_launch_item_enabled(&self, path: &Path) -> bool {
        // Use launchctl to check status
        if let Some(name) = path.file_stem().and_then(|n| n.to_str()) {
            // If launchctl can list it, it's loaded/enabled
            if let Ok(output) = self.runner.run(LAUNCHCTL_PATH, &["list", name]) {
                return output.success;
            }
        }

        false
    }

    /// Read program path from plist
    fn read_launch_item_program(&self, path: &Path) -> Option<String> {
        // Simple plist parsing to find Program or ProgramArguments key
        if let Ok(content) = fs::read_to_string(path) {
            // Look for Program key
            if let Some(start) = content.find("<key>Program</key>") {
                if let Some(string_start) = content[start..].find("<string>") {
                    if let Some(string_end) = content[start + string_start..].find("</string>") {
                        let program =
                            &content[start + string_start + 8..start + string_start + string_end];
                        return Some(program.to_string());
                    }
                }
            }
        }
        None
    }

    /// List Login Items (requires running osascript or reading preferences)
    fn list_login_items(&self) -> Result<Vec<StartupItem>> {
        let mut items = Vec::new();

        // Use osascript to get login items
        let script = r#"
            tell application "System Events"
                get name of every login item
            end tell
        "#;

        if let Ok(output) = self.runner.run(OSASCRIPT_PATH, &["-e", script]) {
            if output.success {
                let stdout = output.stdout_str();

                // Parse comma-separated list
                for name in stdout.trim().split(", ") {
                    if !name.is_empty() {
                        items.push(StartupItem {
                            name: name.to_string(),
                            path: PathBuf::from(""), // Login items don't have file paths
                            item_type: ItemType::LoginItem,
                            enabled: true,
                            program: None,
                        });
                    }
                }
            }
        }

        Ok(items)
    }

    /// Enable a launch agent / daemon startup item via `launchctl load`.
    ///
    /// Only applies to [`ItemType::LaunchAgent`] and [`ItemType::LaunchDaemon`];
    /// [`ItemType::LoginItem`] is system-managed and has no programmatic enable.
    pub fn enable_item(&self, item: &StartupItem) -> Result<()> {
        info!("Enabling startup item: {}", item.name);

        match item.item_type {
            ItemType::LaunchAgent | ItemType::LaunchDaemon => {
                let path_str = item.path.to_str().ok_or_else(|| {
                    anyhow::anyhow!("Invalid UTF-8 in path: {}", item.path.display())
                })?;

                // Clear any persistent `Disabled` flag first (symmetric with
                // disable_item) — otherwise `launchctl load` honors it and the
                // item stays disabled. Skip when the plist is absent.
                if item.path.exists() {
                    self.set_launchd_disabled(item, false)?;
                }

                let output = self
                    .runner
                    .run(LAUNCHCTL_PATH, &["load", path_str])
                    .context(format!(
                        "Failed to execute 'launchctl load' for {}",
                        item.name
                    ))?;

                if !output.success {
                    anyhow::bail!(
                        "Failed to enable {}: {}",
                        item.name,
                        output.stderr_str().trim()
                    );
                }
            }
            ItemType::LoginItem => {
                anyhow::bail!(
                    "Cannot programmatically enable LoginItem '{}' — user-managed in System Settings",
                    item.name
                );
            }
        }

        Ok(())
    }

    /// Disable a startup item
    pub fn disable_item(&self, item: &StartupItem) -> Result<()> {
        info!("Disabling startup item: {}", item.name);
        match item.item_type {
            ItemType::LaunchAgent | ItemType::LaunchDaemon => self.disable_launchd_item(item),
            ItemType::LoginItem => self.disable_login_item(item),
        }
    }

    /// Persistently disable a LaunchAgent/LaunchDaemon by setting `Disabled` in
    /// its plist — launchd honors this key at load, so the item stays disabled
    /// across reboots. The previous implementation only `launchctl unload`ed it,
    /// which lasts a single session (the item came back on next login) and
    /// reported success even when the unload failed.
    fn disable_launchd_item(&self, item: &StartupItem) -> Result<()> {
        let path = &item.path;
        if !path.exists() {
            anyhow::bail!("startup item plist not found: {}", path.display());
        }

        self.set_launchd_disabled(item, true)?;

        // Stop the currently-loaded instance (best-effort — the persistent
        // Disabled flag above is what survives reboot; a still-running instance
        // exits at next logout regardless).
        let _ = self
            .runner
            .run(LAUNCHCTL_PATH, &["unload", &path.to_string_lossy()]);

        Ok(())
    }

    /// Set (or clear) the persistent `Disabled` flag in a launchd item's plist.
    /// User items (`~/Library/...`) are edited directly; system items
    /// (`/Library/...`) need root and go through `PlistBuddy` under the admin
    /// prompt. Returns an error if the change could not be persisted.
    fn set_launchd_disabled(&self, item: &StartupItem, disabled: bool) -> Result<()> {
        let path = &item.path;
        let is_user = crate::home_dir()
            .map(|h| path.starts_with(&h))
            .unwrap_or(false);

        if is_user {
            set_plist_disabled_flag(path, disabled)
                .with_context(|| format!("failed to update {}", item.name))?;
            return Ok(());
        }

        // System item under /Library — needs root.
        let p = path.to_string_lossy();
        let val = if disabled { "true" } else { "false" };
        let add_command = format!("Add :Disabled bool {val}");
        let set_command = format!("Set :Disabled {val}");
        let _ = self
            .runner
            .run_privileged(PLIST_BUDDY_PATH, &["-c", &add_command, &p]);
        let out = self
            .runner
            .run_privileged(PLIST_BUDDY_PATH, &["-c", &set_command, &p])
            .with_context(|| format!("failed to elevate to update {}", item.name))?;
        if !out.success {
            anyhow::bail!(
                "failed to update {}: {}",
                item.name,
                out.stderr_str().trim()
            );
        }
        Ok(())
    }

    /// Remove a login item via System Events, returning an error on failure
    /// instead of silently reporting success.
    fn disable_login_item(&self, item: &StartupItem) -> Result<()> {
        if item.name.is_empty() || item.name.len() > 255 {
            anyhow::bail!("invalid login item name length");
        }
        if item.name.chars().any(char::is_control) {
            anyhow::bail!("login item name contains a control character");
        }
        let escaped_name = item.name.replace('\\', "\\\\").replace('"', "\\\"");
        let script =
            format!("tell application \"System Events\" to delete login item \"{escaped_name}\"");
        let output = self
            .runner
            .run(OSASCRIPT_PATH, &["-e", &script])
            .with_context(|| {
                format!("failed to invoke osascript for login item '{}'", item.name)
            })?;
        if !output.success {
            anyhow::bail!(
                "failed to remove login item '{}': {}",
                item.name,
                output.stderr_str().trim()
            );
        }
        Ok(())
    }

    /// Remove a startup item through the platform manager while preserving its
    /// plist. Launchd items are persistently disabled; login items are removed
    /// through System Events.
    pub fn delete_item(&self, item: &StartupItem) -> Result<()> {
        self.delete_item_with_mode(item, crate::cleaner::DeletionMode::PlatformManaged)
    }

    pub fn delete_item_with_mode(
        &self,
        item: &StartupItem,
        mode: crate::cleaner::DeletionMode,
    ) -> Result<()> {
        let policy = crate::cleaner::deletion_policy(crate::cleaner::CleanupFeature::StartupItem);
        if mode != crate::cleaner::DeletionMode::PlatformManaged
            || !policy.allowed_modes.contains(&mode)
        {
            anyhow::bail!("startup item removal requires platform-managed cleanup");
        }
        info!(
            "Removing startup item through platform manager: {}",
            item.name
        );
        self.disable_item(item)
    }
}

/// Set `Disabled = true` in a launchd plist file (read → modify → write).
///
/// launchd reads this key when deciding whether to load the job, so setting it
/// keeps the item disabled across reboots.
fn set_plist_disabled_flag(path: &Path, disabled: bool) -> Result<()> {
    let mut value =
        plist::Value::from_file(path).with_context(|| format!("read plist {}", path.display()))?;
    let dict = value
        .as_dictionary_mut()
        .ok_or_else(|| anyhow::anyhow!("plist {} is not a dictionary", path.display()))?;
    dict.insert("Disabled".to_string(), plist::Value::Boolean(disabled));
    value
        .to_file_xml(path)
        .with_context(|| format!("write plist {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_startup_manager_creation() {
        let manager = StartupManager::new();
        assert!(!manager.home_dir.as_os_str().is_empty());
    }

    #[test]
    fn test_startup_item_construction() {
        let item = StartupItem {
            name: "com.example.agent".into(),
            path: PathBuf::from("/Library/LaunchAgents/com.example.agent.plist"),
            item_type: ItemType::LaunchAgent,
            enabled: true,
            program: Some("/usr/bin/example".into()),
        };
        assert_eq!(item.name, "com.example.agent");
        assert!(item.enabled);
        assert_eq!(item.program.unwrap(), "/usr/bin/example");
    }

    #[test]
    fn test_read_launch_item_program_from_plist() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let plist_path = temp_dir.path().join("com.test.agent.plist");
        fs::write(
            &plist_path,
            r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.test.agent</string>
    <key>Program</key>
    <string>/usr/local/bin/testagent</string>
</dict>
</plist>"#,
        )
        .unwrap();

        let manager = StartupManager::new();
        let program = manager.read_launch_item_program(&plist_path);
        assert_eq!(program, Some("/usr/local/bin/testagent".into()));
    }

    #[test]
    fn test_read_launch_item_program_missing_key() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let plist_path = temp_dir.path().join("com.test.plist");
        fs::write(
            &plist_path,
            r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.test</string>
</dict>
</plist>"#,
        )
        .unwrap();

        let manager = StartupManager::new();
        let program = manager.read_launch_item_program(&plist_path);
        assert!(program.is_none());
    }

    #[test]
    fn test_scan_launch_items_with_plist_files() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        fs::write(
            temp_dir.path().join("com.test.agent.plist"),
            r#"<?xml version="1.0"?><plist><dict><key>Label</key><string>com.test.agent</string></dict></plist>"#,
        ).unwrap();
        // Non-plist files should be ignored
        fs::write(temp_dir.path().join("readme.txt"), "not a plist").unwrap();

        let manager = StartupManager::new();
        let items = manager
            .scan_launch_items(temp_dir.path(), ItemType::LaunchAgent)
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "com.test.agent");
    }

    #[test]
    #[ignore = "layer-b: reads current user and system startup-item locations"]
    fn test_list_startup_items_runs() {
        let manager = StartupManager::new();
        let result = manager.list_startup_items();
        assert!(result.is_ok());
    }

    #[test]
    fn test_item_type_serde_roundtrip() {
        let item = StartupItem {
            name: "test".into(),
            path: PathBuf::from("/tmp/test.plist"),
            item_type: ItemType::LaunchDaemon,
            enabled: false,
            program: None,
        };
        let json = serde_json::to_string(&item).unwrap();
        let deserialized: StartupItem = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.name, "test");
        assert!(!deserialized.enabled);
    }

    // ────────────────────────────────────────────────────────────
    // CommandRunner DI — mock-backed unit tests
    // ────────────────────────────────────────────────────────────

    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    #[test]
    fn is_launch_item_enabled_true_when_launchctl_succeeds() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == LAUNCHCTL_PATH && args == ["list", "com.test.agent"])
            .times(1)
            .named("launchctl list com.test.agent")
            .returns_ok("");

        let manager = StartupManager::with_runner(mock.clone());
        let path = PathBuf::from("/Library/LaunchAgents/com.test.agent.plist");
        assert!(manager.is_launch_item_enabled(&path));
        mock.verify_all_consumed();
    }

    #[test]
    fn is_launch_item_enabled_false_when_launchctl_fails() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == LAUNCHCTL_PATH)
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"not loaded".to_vec(),
                })
            });

        let manager = StartupManager::with_runner(mock.clone());
        let path = PathBuf::from("/Library/LaunchAgents/com.missing.plist");
        assert!(!manager.is_launch_item_enabled(&path));
        mock.verify_all_consumed();
    }

    #[test]
    fn list_login_items_parses_osascript_comma_list() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| {
            prog == OSASCRIPT_PATH
                && args.len() == 2
                && args[0] == "-e"
                && args[1].contains("every login item")
        })
        .times(1)
        .named("osascript -e <list login items>")
        .returns_ok("Dropbox, Spotify, Slack\n");

        let manager = StartupManager::with_runner(mock.clone());
        let items = manager.list_login_items().unwrap();
        assert_eq!(items.len(), 3);
        assert!(items
            .iter()
            .all(|i| matches!(i.item_type, ItemType::LoginItem)));
        assert_eq!(items[0].name, "Dropbox");
        assert_eq!(items[2].name, "Slack");
        mock.verify_all_consumed();
    }

    #[test]
    fn list_login_items_empty_on_osascript_failure() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == OSASCRIPT_PATH)
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"execution error".to_vec(),
                })
            });

        let manager = StartupManager::with_runner(mock.clone());
        let items = manager.list_login_items().unwrap();
        assert!(items.is_empty());
        mock.verify_all_consumed();
    }

    fn write_plist(path: &Path, body: &str) {
        std::fs::write(
            path,
            format!(
                "<?xml version=\"1.0\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>{body}</dict></plist>"
            ),
        )
        .unwrap();
    }

    #[test]
    fn set_plist_disabled_persists_the_key() {
        let dir = tempfile::TempDir::new().unwrap();
        let p = dir.path().join("com.test.agent.plist");
        write_plist(&p, "<key>Label</key><string>com.test.agent</string>");

        set_plist_disabled_flag(&p, true).unwrap();
        let v = plist::Value::from_file(&p).unwrap();
        let d = v.as_dictionary().unwrap();
        assert_eq!(d.get("Disabled").and_then(|x| x.as_boolean()), Some(true));
        // Original keys preserved.
        assert_eq!(
            d.get("Label").and_then(|x| x.as_string()),
            Some("com.test.agent")
        );

        // And it round-trips back to enabled.
        set_plist_disabled_flag(&p, false).unwrap();
        let v2 = plist::Value::from_file(&p).unwrap();
        assert_eq!(
            v2.as_dictionary()
                .unwrap()
                .get("Disabled")
                .and_then(|x| x.as_boolean()),
            Some(false)
        );
    }

    #[test]
    fn disable_system_launchd_item_persists_as_root_then_unloads() {
        // A temp plist outside $HOME is treated as a system item → root path.
        let dir = tempfile::TempDir::new().unwrap();
        let p = dir.path().join("com.test.daemon.plist");
        write_plist(&p, "<key>Label</key><string>com.test.daemon</string>");
        let p_str = p.to_string_lossy().to_string();

        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| {
            prog == "admin_argv"
                && args.first() == Some(&PLIST_BUDDY_PATH)
                && args
                    .get(2)
                    .is_some_and(|arg| arg.contains("Add :Disabled bool true"))
        })
        .times(1)
        .named("admin add Disabled")
        .returns_ok("");
        mock.expect(|prog, args| {
            prog == "admin_argv"
                && args.first() == Some(&PLIST_BUDDY_PATH)
                && args
                    .get(2)
                    .is_some_and(|arg| arg.contains("Set :Disabled true"))
        })
        .times(1)
        .named("admin set Disabled")
        .returns_ok("");
        let p_for_unload = p_str.clone();
        mock.expect(move |prog, args| {
            prog == LAUNCHCTL_PATH && args == ["unload", p_for_unload.as_str()]
        })
        .times(1)
        .named("launchctl unload")
        .returns_ok("");

        let manager = StartupManager::with_runner(mock.clone());
        let item = StartupItem {
            name: "com.test.daemon".into(),
            path: p.clone(),
            item_type: ItemType::LaunchDaemon,
            enabled: true,
            program: None,
        };
        manager.disable_item(&item).unwrap();
        mock.verify_all_consumed();
    }

    #[test]
    fn disable_system_launchd_item_reports_error_when_elevation_fails() {
        // The persistent Set fails (e.g. user cancels the admin prompt) → the
        // whole disable must report failure, not a false success.
        let dir = tempfile::TempDir::new().unwrap();
        let p = dir.path().join("com.test.daemon.plist");
        write_plist(&p, "<key>Label</key><string>com.test.daemon</string>");

        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| {
            prog == "admin_argv"
                && args.first() == Some(&PLIST_BUDDY_PATH)
                && args.get(2).is_some_and(|arg| arg.contains("Add :Disabled"))
        })
        .returns_ok("");
        mock.expect(|prog, args| {
            prog == "admin_argv"
                && args.first() == Some(&PLIST_BUDDY_PATH)
                && args.get(2).is_some_and(|arg| arg.contains("Set :Disabled"))
        })
        .returns(|_, _| {
            Ok(crate::utils::CommandOutput {
                status_code: Some(1),
                success: false,
                stdout: Vec::new(),
                stderr: b"User canceled.".to_vec(),
            })
        });

        let manager = StartupManager::with_runner(mock.clone());
        let item = StartupItem {
            name: "com.test.daemon".into(),
            path: p.clone(),
            item_type: ItemType::LaunchDaemon,
            enabled: true,
            program: None,
        };
        let err = manager.disable_item(&item).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("failed to update") || msg.contains("User canceled"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn disable_missing_plist_errors_instead_of_false_success() {
        let mock = Arc::new(MockRunner::new());
        let manager = StartupManager::with_runner(mock);
        let item = StartupItem {
            name: "com.nope".into(),
            path: PathBuf::from("/var/empty/com.nope.does.not.exist.plist"),
            item_type: ItemType::LaunchAgent,
            enabled: true,
            program: None,
        };
        assert!(manager.disable_item(&item).is_err());
    }

    #[test]
    fn disable_item_login_item_runs_sanitized_osascript() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| {
            prog == OSASCRIPT_PATH
                && args.len() == 2
                && args[0] == "-e"
                && args[1].contains(r#"delete login item "Dropbox""#)
        })
        .times(1)
        .named("osascript -e <delete login item>")
        .returns_ok("");

        let manager = StartupManager::with_runner(mock.clone());
        let item = StartupItem {
            name: "Dropbox".into(),
            path: PathBuf::from(""),
            item_type: ItemType::LoginItem,
            enabled: true,
            program: None,
        };
        manager.disable_item(&item).unwrap();
        mock.verify_all_consumed();
    }

    #[test]
    fn disable_item_login_item_preserves_semicolon_quote_and_backslash_identity() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| {
            prog == "/usr/bin/osascript"
                && args.len() == 2
                && args[0] == "-e"
                && args[1]
                    == r#"tell application "System Events" to delete login item "Bad\"; \\name""#
        })
        .times(1)
        .returns_ok("");

        let manager = StartupManager::with_runner(mock.clone());
        let item = StartupItem {
            name: "Bad\"; \\name".into(),
            path: PathBuf::from(""),
            item_type: ItemType::LoginItem,
            enabled: true,
            program: None,
        };
        manager.disable_item(&item).unwrap();
        mock.verify_all_consumed();
    }

    #[test]
    fn disable_item_login_item_rejects_control_characters_without_renaming() {
        let mock = Arc::new(MockRunner::new());
        let manager = StartupManager::with_runner(mock.clone());
        let item = StartupItem {
            name: "Bad\nName".into(),
            path: PathBuf::from(""),
            item_type: ItemType::LoginItem,
            enabled: true,
            program: None,
        };
        let err = manager.disable_item(&item).unwrap_err();
        assert!(err.to_string().contains("control"));
        mock.verify_all_consumed(); // no expectations set, none should fire
    }

    #[test]
    fn enable_item_launch_agent_invokes_launchctl_load() {
        let mock = Arc::new(MockRunner::new());
        let plist_path = "/Library/LaunchAgents/com.test.agent.plist";
        mock.expect(move |prog, args| prog == LAUNCHCTL_PATH && args == ["load", plist_path])
            .times(1)
            .named("launchctl load <path>")
            .returns_ok("");

        let manager = StartupManager::with_runner(mock.clone());
        let item = StartupItem {
            name: "com.test.agent".into(),
            path: PathBuf::from(plist_path),
            item_type: ItemType::LaunchAgent,
            enabled: false,
            program: None,
        };
        manager.enable_item(&item).unwrap();
        mock.verify_all_consumed();
    }

    #[test]
    fn enable_item_launch_agent_bails_when_launchctl_load_fails() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == LAUNCHCTL_PATH && args.first() == Some(&"load"))
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"nothing found to load\n".to_vec(),
                })
            });

        let manager = StartupManager::with_runner(mock.clone());
        let item = StartupItem {
            name: "com.bad.plist".into(),
            path: PathBuf::from("/Library/LaunchAgents/com.bad.plist"),
            item_type: ItemType::LaunchAgent,
            enabled: false,
            program: None,
        };
        let err = manager.enable_item(&item).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Failed to enable"));
        assert!(msg.contains("nothing found to load"));
        mock.verify_all_consumed();
    }

    #[test]
    fn enable_item_login_item_bails_without_invoking_runner() {
        // LoginItems are user-managed in System Settings — programmatic enable
        // must refuse early without calling the runner.
        let mock = Arc::new(MockRunner::new());
        let manager = StartupManager::with_runner(mock.clone());
        let item = StartupItem {
            name: "Dropbox".into(),
            path: PathBuf::from(""),
            item_type: ItemType::LoginItem,
            enabled: false,
            program: None,
        };
        let err = manager.enable_item(&item).unwrap_err();
        assert!(err.to_string().contains("user-managed"));
        mock.verify_all_consumed();
    }

    #[test]
    fn delete_launch_agent_uses_platform_disable_and_preserves_plist() {
        let manager = StartupManager::new();
        let dir = tempfile::Builder::new()
            .prefix("emerald-startup-platform-")
            .tempdir_in(&manager.home_dir)
            .unwrap();
        let plist = dir.path().join("com.example.agent.plist");
        write_plist(&plist, "<key>Label</key><string>com.example.agent</string>");
        let expected = plist.to_string_lossy().into_owned();

        let mock = Arc::new(MockRunner::new());
        mock.expect(move |program, args| {
            program == LAUNCHCTL_PATH && args == ["unload", expected.as_str()]
        })
        .times(1)
        .named("launchctl unload platform-managed startup item")
        .returns_ok("");
        let manager = StartupManager::with_runner(mock.clone());
        let item = StartupItem {
            name: "com.example.agent".into(),
            path: plist.clone(),
            item_type: ItemType::LaunchAgent,
            enabled: true,
            program: None,
        };

        manager.delete_item(&item).unwrap();

        assert!(
            plist.exists(),
            "platform-managed disable must preserve the plist"
        );
        let value = plist::Value::from_file(&plist).unwrap();
        assert_eq!(
            value
                .as_dictionary()
                .and_then(|dictionary| dictionary.get("Disabled"))
                .and_then(plist::Value::as_boolean),
            Some(true)
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn delete_startup_item_rejects_generic_filesystem_mode() {
        let manager = StartupManager::new();
        let item = StartupItem {
            name: "com.example.agent".into(),
            path: PathBuf::from("/tmp/com.example.agent.plist"),
            item_type: ItemType::LaunchAgent,
            enabled: true,
            program: None,
        };

        let error = manager
            .delete_item_with_mode(&item, crate::cleaner::DeletionMode::Trash)
            .unwrap_err();
        assert!(error.to_string().contains("platform-managed"));
    }
}
