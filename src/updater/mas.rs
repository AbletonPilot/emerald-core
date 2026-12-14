//! Apple update boundaries.
//!
//! Receipt-backed App Store applications are inventory only. App updates are
//! handed to the App Store UI; `softwareupdate` is reserved for read-only
//! macOS/system-software discovery and never receives an install argument.

use anyhow::Result;
use tracing::{info, warn};

use super::{
    OsUpdateStatus, UpdatableApp, UpdateAvailability, UpdateFailureReason, UpdateOutcome,
    UpdateSkipReason, UpdateSource, Updater,
};

const APP_STORE_OPEN: &str = "/usr/bin/open";
const SOFTWAREUPDATE: &str = "/usr/sbin/softwareupdate";
const SYSTEM_UPDATE_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.Software-Update-Settings.extension";

impl Updater {
    /// Discover macOS/system-software availability without install authority.
    pub(super) fn check_os_update_status(&self) -> OsUpdateStatus {
        let Ok(output) = self.runner.run_with_timeout(
            SOFTWAREUPDATE,
            &["--list"],
            std::time::Duration::from_secs(15),
        ) else {
            return OsUpdateStatus::Unknown;
        };
        if !output.success {
            return OsUpdateStatus::Unknown;
        }
        parse_os_update_status(&format!("{}\n{}", output.stdout_str(), output.stderr_str()))
    }

    /// Open Apple's official macOS Software Update settings. This method has
    /// no install mode and accepts no caller-selected URL or command.
    pub fn handoff_os_update(&self) -> UpdateOutcome {
        match self.runner.run(APP_STORE_OPEN, &[SYSTEM_UPDATE_SETTINGS]) {
            Ok(output) if output.success => UpdateOutcome::Skipped {
                reason: UpdateSkipReason::OfficialHandoffRequired,
            },
            Ok(_) => UpdateOutcome::Failed {
                reason: UpdateFailureReason::HandoffFailed,
            },
            Err(_) => UpdateOutcome::Failed {
                reason: UpdateFailureReason::HandoffFailed,
            },
        }
    }

    /// Inventory receipt-backed App Store apps without claiming an available
    /// target version that Apple has not exposed through a supported API.
    pub(super) fn check_mac_app_store(&self) -> Result<Vec<UpdatableApp>> {
        info!("Mac App Store update availability is owned by the App Store UI");
        let mut apps = self.scan_mac_app_store_dir(&self.applications_dir)?;
        let user_applications = self.home_dir.join("Applications");
        if user_applications.is_dir() {
            apps.extend(self.scan_mac_app_store_dir(&user_applications)?);
        }
        apps.sort_by(|left, right| left.bundle_id.cmp(&right.bundle_id));
        Ok(apps)
    }

    fn scan_mac_app_store_dir(&self, directory: &std::path::Path) -> Result<Vec<UpdatableApp>> {
        if !directory.is_dir() {
            return Ok(Vec::new());
        }
        let mut apps = Vec::new();
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink()
                || !metadata.is_dir()
                || path.extension().and_then(|value| value.to_str()) != Some("app")
            {
                continue;
            }
            let receipt = path.join("Contents/_MASReceipt/receipt");
            let Ok(receipt_metadata) = std::fs::symlink_metadata(receipt) else {
                continue;
            };
            if !receipt_metadata.is_file() || receipt_metadata.file_type().is_symlink() {
                continue;
            }
            let Some(bundle_id) = self.read_bundle_id(&path) else {
                continue;
            };
            let Some(name) = path
                .file_stem()
                .and_then(|value| value.to_str())
                .map(str::to_owned)
            else {
                continue;
            };
            let current_version = self.read_bundle_version(&path);
            let provider_identity = self.capture_provider_identity(
                &path,
                &bundle_id,
                current_version.clone(),
                None,
                None,
            );
            if provider_identity.team_id.is_none()
                || provider_identity.publisher.is_none()
                || provider_identity.designated_requirement.is_none()
            {
                continue;
            }
            apps.push(UpdatableApp {
                name,
                provider_identity,
                availability: UpdateAvailability::OfficialHandoffRequired,
                bundle_id,
                path,
                current_version,
                latest_version: None,
                update_source: UpdateSource::MacAppStore,
                update_label: None,
            });
        }
        Ok(apps)
    }

    /// Hand App Store updates to Apple's UI. A successful process launch is
    /// still a handoff, never fabricated application-install success.
    pub(super) fn update_mac_app_store(&self, app: &UpdatableApp) -> (UpdateOutcome, String) {
        (self.handoff_mac_app_store(), app.bundle_id.clone())
    }

    /// Open Apple's fixed App Store application. This is a free official UI
    /// handoff, not an app-install mutation and never an install-success claim.
    pub fn handoff_mac_app_store(&self) -> UpdateOutcome {
        info!("Opening the official Mac App Store update boundary");
        match self.runner.run(APP_STORE_OPEN, &["-a", "App Store"]) {
            Ok(output) if output.success => UpdateOutcome::Skipped {
                reason: UpdateSkipReason::OfficialHandoffRequired,
            },
            Ok(_) => {
                warn!("Official App Store handoff failed with a redacted error");
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::HandoffFailed,
                }
            }
            Err(_) => UpdateOutcome::Failed {
                reason: UpdateFailureReason::HandoffFailed,
            },
        }
    }
}

fn parse_os_update_status(output: &str) -> OsUpdateStatus {
    let mut current_label: Option<String> = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(label) = trimmed
            .strip_prefix("* Label:")
            .or_else(|| trimmed.strip_prefix("Label:"))
        {
            current_label = Some(label.trim().to_string());
            continue;
        }
        let Some(label) = current_label.as_deref() else {
            continue;
        };
        let version = if let Some(value) = trimmed.strip_prefix("Version:") {
            Some(value.trim().to_string())
        } else if trimmed.starts_with("Title:") {
            extract_inline_field(trimmed, "Version")
        } else {
            None
        };
        let Some(version) = version else {
            continue;
        };
        let title =
            extract_inline_field(trimmed, "Title").unwrap_or_else(|| label_to_display_name(label));
        if is_system_update(label, &title) {
            return OsUpdateStatus::Available {
                version,
                requires_restart: trimmed.to_ascii_lowercase().contains("restart"),
            };
        }
        current_label = None;
    }
    OsUpdateStatus::None
}

fn extract_inline_field(line: &str, key: &str) -> Option<String> {
    let search = format!("{key}: ");
    let start = line.find(&search)?;
    let after = &line[start + search.len()..];
    let end = after.find(',').unwrap_or(after.len());
    let value = after[..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn label_to_display_name(label: &str) -> String {
    if let Some(pos) = label.rfind('-') {
        if label[pos + 1..].starts_with(|character: char| character.is_ascii_digit()) {
            return label[..pos].trim().to_string();
        }
    }
    label.to_string()
}

fn is_system_update(label: &str, title: &str) -> bool {
    let label = label.to_ascii_lowercase();
    let title = title.to_ascii_lowercase();
    title.starts_with("macos")
        || label.starts_with("macos")
        || title.contains("security update")
        || title.contains("security response")
        || label.contains("security response")
        || title.contains("xprotect")
        || label.contains("xprotect")
        || label.contains("mrt")
        || label.contains("gatekeeper")
        || label.contains("configdata")
        || title.contains("firmware")
        || label.contains("firmware")
        || title.contains("recovery")
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::updater::ProviderIdentity;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::{CommandOutput, CommandRunner};

    fn empty_inventory(updater: &mut Updater, root: &std::path::Path) {
        updater.applications_dir = root.join("Applications");
        updater.home_dir = root.join("home");
    }

    fn mas_app() -> UpdatableApp {
        UpdatableApp {
            name: "Keynote".into(),
            bundle_id: "com.apple.iWork.Keynote".into(),
            path: PathBuf::from("/Applications/Keynote.app"),
            current_version: Some("14.4".into()),
            latest_version: None,
            update_source: UpdateSource::MacAppStore,
            provider_identity: ProviderIdentity::discovered(
                "com.apple.iWork.Keynote".into(),
                Some("14.4".into()),
                None,
            ),
            availability: UpdateAvailability::OfficialHandoffRequired,
            update_label: None,
        }
    }

    #[test]
    fn mac_app_store_discovery_never_uses_softwareupdate() {
        let temp = tempfile::tempdir().unwrap();
        let mut updater = Updater::with_runner(Arc::new(MockRunner::new()));
        empty_inventory(&mut updater, temp.path());

        let apps = updater.check_mac_app_store().expect("read-only inventory");

        assert!(apps.is_empty());
    }

    #[test]
    fn mac_app_store_inventory_is_receipt_backed_without_fabricated_target_version() {
        let temp = tempfile::tempdir().unwrap();
        let applications = temp.path().join("Applications");
        let app = applications.join("Keynote.app");
        std::fs::create_dir_all(app.join("Contents/_MASReceipt")).unwrap();
        std::fs::write(app.join("Contents/_MASReceipt/receipt"), b"fixture receipt").unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            r#"<plist><dict>
                <key>CFBundleIdentifier</key><string>com.apple.iWork.Keynote</string>
                <key>CFBundleShortVersionString</key><string>14.4</string>
            </dict></plist>"#,
        )
        .unwrap();
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, args| {
            program == "/usr/bin/codesign"
                && args.starts_with(&["--verify", "--strict", "--verbose=4"])
                && args
                    .last()
                    .is_some_and(|path| path.ends_with("Keynote.app"))
        })
        .times(1)
        .returns_ok("");
        mock.expect(|program, args| {
            program == "/usr/bin/codesign"
                && args.starts_with(&["-dvv", "-r-"])
                && args
                    .last()
                    .is_some_and(|path| path.ends_with("Keynote.app"))
        })
        .times(1)
        .returns(|_, _| {
            Ok(CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: Vec::new(),
                stderr: b"Identifier=com.apple.iWork.Keynote\n\
                    Authority=Apple Mac OS Application Signing\n\
                    TeamIdentifier=APPLE12345\n\
                    designated => identifier \"com.apple.iWork.Keynote\" and anchor apple\n"
                    .to_vec(),
            })
        });
        let mut updater = Updater::with_runner(mock.clone());
        empty_inventory(&mut updater, temp.path());

        let apps = updater.check_mac_app_store().unwrap();

        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].bundle_id, "com.apple.iWork.Keynote");
        assert_eq!(apps[0].current_version.as_deref(), Some("14.4"));
        assert_eq!(apps[0].latest_version, None);
        assert_eq!(apps[0].update_label, None);
        assert_eq!(
            apps[0].availability,
            UpdateAvailability::OfficialHandoffRequired
        );
        assert_eq!(
            apps[0].provider_identity.team_id.as_deref(),
            Some("APPLE12345")
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn mac_app_store_execution_opens_official_updates_ui_only() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, args| program == APP_STORE_OPEN && args == ["-a", "App Store"])
            .times(1)
            .returns_ok("");
        let updater = Updater::with_runner(mock.clone());

        let (outcome, identifier) = updater.update_mac_app_store(&mas_app());

        assert_eq!(identifier, "com.apple.iWork.Keynote");
        assert_eq!(
            outcome,
            UpdateOutcome::Skipped {
                reason: UpdateSkipReason::OfficialHandoffRequired
            }
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn app_store_handoff_failure_is_redacted() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, args| program == APP_STORE_OPEN && args == ["-a", "App Store"])
            .times(1)
            .returns(|_, _| Err(std::io::Error::other("private local path /Users/secret")));
        let updater = Updater::with_runner(mock);

        let (outcome, _) = updater.update_mac_app_store(&mas_app());

        assert_eq!(
            outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::HandoffFailed
            }
        );
    }

    #[test]
    fn system_update_discovery_uses_absolute_status_only_command() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, args| program == SOFTWAREUPDATE && args == ["--list"])
            .times(1)
            .returns_ok(
                "* Label: macOS Sequoia 15.7-24G222\n\
                 Title: macOS Sequoia 15.7, Version: 15.7, Action: restart\n",
            );
        let updater = Updater::with_runner(mock.clone());

        assert_eq!(
            updater.check_os_update_status(),
            OsUpdateStatus::Available {
                version: "15.7".into(),
                requires_restart: true,
            }
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn system_update_discovery_bounds_stalled_child_and_reports_unknown() {
        struct TimedOutRunner;

        impl CommandRunner for TimedOutRunner {
            fn run(&self, _: &str, _: &[&str]) -> io::Result<CommandOutput> {
                panic!("softwareupdate must not run without a deadline");
            }

            fn run_with_timeout(
                &self,
                program: &str,
                args: &[&str],
                timeout: Duration,
            ) -> io::Result<CommandOutput> {
                assert_eq!(program, SOFTWAREUPDATE);
                assert_eq!(args, ["--list"]);
                assert_eq!(timeout, Duration::from_secs(15));
                Err(io::Error::new(io::ErrorKind::TimedOut, "fixture timeout"))
            }
        }

        let updater = Updater::with_runner(Arc::new(TimedOutRunner));
        assert_eq!(updater.check_os_update_status(), OsUpdateStatus::Unknown);
    }

    #[test]
    fn os_install_is_fixed_system_settings_handoff_only() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|program, args| program == APP_STORE_OPEN && args == [SYSTEM_UPDATE_SETTINGS])
            .times(1)
            .returns_ok("");
        let updater = Updater::with_runner(mock.clone());

        assert_eq!(
            updater.handoff_os_update(),
            UpdateOutcome::Skipped {
                reason: UpdateSkipReason::OfficialHandoffRequired
            }
        );
        mock.verify_all_consumed();
    }
}
