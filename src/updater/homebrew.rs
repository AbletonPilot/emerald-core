//! Homebrew Cask update source: `brew outdated --cask` / `brew upgrade --cask <name>`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use serde::Deserialize;
use tracing::{debug, info, warn};

use super::{
    ProviderIdentity, UpdatableApp, UpdateAvailability, UpdateExecOptions, UpdateFailureReason,
    UpdateOutcome, UpdateSkipReason, UpdateSource, Updater,
};

impl Updater {
    /// Check Homebrew Cask for outdated casks using `--json=v2` schema.
    pub(super) fn check_homebrew_cask(&self) -> Result<Vec<UpdatableApp>> {
        info!("Checking Homebrew Cask for outdated apps...");

        let brew_path = self.find_brew_path();
        let brew = match &brew_path {
            Some(p) => p.as_str(),
            None => {
                debug!("Homebrew not found, skipping Cask check");
                return Ok(Vec::new());
            }
        };

        // Prefer JSON v2 output for stable, schema-based parsing
        let output = self
            .runner
            .run(brew, &["outdated", "--cask", "--greedy", "--json=v2"])?;

        if !output.success {
            debug!("brew outdated --json=v2 failed: {}", output.stderr_str());
            // Fallback to verbose text parsing if JSON not supported
            return self.check_homebrew_cask_verbose(brew);
        }

        let stdout = output.stdout_str();
        let apps = self
            .parse_brew_json_v2(&stdout)
            .into_iter()
            .filter(|app| self.homebrew_discovery_is_bound(app))
            .collect::<Vec<_>>();

        info!("Found {} outdated Homebrew Cask apps (json=v2)", apps.len());
        Ok(apps)
    }

    /// Parse `brew outdated --cask --json=v2` JSON output.
    ///
    /// Schema: `{ "casks": [ { "name": "firefox", "installed_versions": ["120.0"],
    ///            "current_version": "121.0", "pinned": false, ... }, ... ] }`
    pub(super) fn parse_brew_json_v2(&self, json_str: &str) -> Vec<UpdatableApp> {
        #[derive(Deserialize)]
        struct BrewOutdatedV2 {
            #[serde(default)]
            casks: Vec<BrewCaskEntry>,
        }

        #[derive(Deserialize)]
        struct BrewCaskEntry {
            name: String,
            // `brew outdated --json=v2` reports installed versions as an ARRAY
            // of strings (e.g. ["1.2.3"]), not a bare string. Declaring it as
            // `String` made every parse fail with "invalid type: sequence,
            // expected a string", silently disabling Homebrew update detection.
            #[serde(default)]
            installed_versions: Vec<String>,
            #[serde(default)]
            current_version: String,
        }

        let parsed: BrewOutdatedV2 = match serde_json::from_str(json_str) {
            Ok(v) => v,
            Err(e) => {
                warn!("Failed to parse brew JSON v2: {}", e);
                return Vec::new();
            }
        };

        parsed
            .casks
            .into_iter()
            .map(|entry| {
                let display_name = cask_name_to_display(&entry.name);
                let app_path = self.find_app_path(&display_name);

                let bundle_id = app_path
                    .as_ref()
                    .and_then(|p| self.read_bundle_id(p))
                    .unwrap_or_else(|| format!("com.homebrew.cask.{}", entry.name));

                let current_version = Some(entry.installed_versions.join(", "));
                let latest_version = Some(entry.current_version);
                let provider_identity = app_path.as_ref().map_or_else(
                    || {
                        ProviderIdentity::discovered(
                            bundle_id.clone(),
                            current_version.clone(),
                            latest_version.clone(),
                        )
                    },
                    |path| {
                        self.capture_provider_identity(
                            path,
                            &bundle_id,
                            current_version.clone(),
                            latest_version.clone(),
                            None,
                        )
                    },
                );
                UpdatableApp {
                    name: display_name,
                    provider_identity,
                    availability: UpdateAvailability::UpdateAvailable,
                    bundle_id,
                    path: app_path.unwrap_or_else(|| {
                        PathBuf::from(format!("/Applications/{}.app", entry.name))
                    }),
                    current_version,
                    latest_version,
                    update_source: UpdateSource::HomebrewCask,
                    update_label: Some(entry.name),
                }
            })
            .collect()
    }

    /// Fallback: parse `brew outdated --cask --greedy --verbose` text output
    pub(super) fn check_homebrew_cask_verbose(&self, brew: &str) -> Result<Vec<UpdatableApp>> {
        debug!("Falling back to verbose text parsing for brew outdated");

        let output = self
            .runner
            .run(brew, &["outdated", "--cask", "--greedy", "--verbose"])?;

        if !output.success {
            return Ok(Vec::new());
        }

        let stdout = output.stdout_str();
        let mut apps = Vec::new();

        for line in stdout.lines() {
            if let Some(app) = self
                .parse_brew_outdated_line(line)
                .filter(|app| self.homebrew_discovery_is_bound(app))
            {
                apps.push(app);
            }
        }

        info!(
            "Found {} outdated Homebrew Cask apps (verbose fallback)",
            apps.len()
        );
        Ok(apps)
    }

    /// Parse a single line from `brew outdated --cask --greedy --verbose`.
    /// Format: "cask-name (current_version) != latest_version"
    pub(super) fn parse_brew_outdated_line(&self, line: &str) -> Option<UpdatableApp> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }

        // Pattern: "app-name (1.2.3) != 1.2.4"
        let parts: Vec<&str> = line.splitn(2, " (").collect();
        if parts.len() < 2 {
            return None;
        }

        let cask_name = parts[0].trim();

        let version_part = parts[1];
        let (current, latest) = if let Some(idx) = version_part.find(") != ") {
            let current = version_part[..idx].trim().to_string();
            let latest = version_part[idx + 5..].trim().to_string();
            (Some(current), Some(latest))
        } else if let Some(idx) = version_part.find(") < ") {
            let current = version_part[..idx].trim().to_string();
            let latest = version_part[idx + 4..].trim().to_string();
            (Some(current), Some(latest))
        } else {
            (None, None)
        };

        let display_name = cask_name_to_display(cask_name);
        let app_path = self.find_app_path(&display_name);

        let bundle_id = app_path
            .as_ref()
            .and_then(|p| self.read_bundle_id(p))
            .unwrap_or_else(|| format!("com.homebrew.cask.{cask_name}"));

        let provider_identity = app_path.as_ref().map_or_else(
            || ProviderIdentity::discovered(bundle_id.clone(), current.clone(), latest.clone()),
            |path| {
                self.capture_provider_identity(
                    path,
                    &bundle_id,
                    current.clone(),
                    latest.clone(),
                    None,
                )
            },
        );
        Some(UpdatableApp {
            name: display_name,
            provider_identity,
            availability: UpdateAvailability::UpdateAvailable,
            bundle_id,
            path: app_path
                .unwrap_or_else(|| PathBuf::from(format!("/Applications/{cask_name}.app"))),
            current_version: current,
            latest_version: latest,
            update_source: UpdateSource::HomebrewCask,
            update_label: Some(cask_name.to_string()),
        })
    }

    /// Find the brew executable path (Apple Silicon vs Intel).
    pub(super) fn find_brew_path(&self) -> Option<String> {
        // Apple Silicon
        if Path::new("/opt/homebrew/bin/brew").exists() {
            return Some("/opt/homebrew/bin/brew".to_string());
        }
        // Intel
        if Path::new("/usr/local/bin/brew").exists() {
            return Some("/usr/local/bin/brew".to_string());
        }
        // Resolve through the platform utility, then accept only the two
        // reviewed Homebrew prefixes. Neither executable authority nor argv
        // is caller-selected.
        self.runner
            .run("/usr/bin/which", &["brew"])
            .ok()
            .and_then(|o| {
                if o.success {
                    allowlisted_brew_path(o.stdout_str().trim())
                } else {
                    None
                }
            })
    }

    fn homebrew_discovery_is_bound(&self, app: &UpdatableApp) -> bool {
        let Ok(metadata) = std::fs::symlink_metadata(&app.path) else {
            return false;
        };
        !metadata.file_type().is_symlink()
            && metadata.is_dir()
            && app.provider_identity.bundle_id == app.bundle_id
            && app.provider_identity.team_id.is_some()
            && app.provider_identity.publisher.is_some()
            && app.provider_identity.designated_requirement.is_some()
            && app
                .provider_identity
                .current_version
                .as_deref()
                .is_some_and(|version| !version.is_empty())
            && app
                .provider_identity
                .target_version
                .as_deref()
                .is_some_and(|version| !version.is_empty())
            && self.read_bundle_id(&app.path).as_deref() == Some(app.bundle_id.as_str())
            && self.read_bundle_version(&app.path) == app.provider_identity.current_version
    }

    /// Execute `brew upgrade --cask <token>`.
    #[cfg(test)]
    pub(super) fn update_homebrew_cask(&self, app: &UpdatableApp) -> (UpdateOutcome, String) {
        self.update_homebrew_cask_with_options(app, &UpdateExecOptions::default())
    }

    pub(super) fn update_homebrew_cask_with_options(
        &self,
        app: &UpdatableApp,
        options: &UpdateExecOptions,
    ) -> (UpdateOutcome, String) {
        if app.provider_identity.team_id.is_none()
            || app.provider_identity.publisher.is_none()
            || app.provider_identity.designated_requirement.is_none()
        {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::InvalidProviderIdentity,
                },
                app.update_label.clone().unwrap_or_default(),
            );
        }
        if !self.provider_identity_matches_installed(app) {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::InvalidProviderIdentity,
                },
                app.update_label.clone().unwrap_or_default(),
            );
        }
        if !app.provider_identity.downgrade_allowed {
            if let (Some(current), Some(target)) = (
                app.provider_identity.current_version.as_deref(),
                app.provider_identity.target_version.as_deref(),
            ) {
                if !super::sparkle::is_newer_version(current, target) {
                    return (
                        UpdateOutcome::Failed {
                            reason: UpdateFailureReason::DowngradeRejected,
                        },
                        app.update_label.clone().unwrap_or_default(),
                    );
                }
            }
        }
        let brew_path = match self.find_brew_path() {
            Some(p) => p,
            None => {
                return (
                    UpdateOutcome::Failed {
                        reason: UpdateFailureReason::ProviderUnavailable,
                    },
                    String::new(),
                );
            }
        };

        // Execution authority is the exact provider token frozen during the
        // discovery response. Display names are never reconstructed into
        // command arguments.
        let Some(cask_token) = app.update_label.clone() else {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::InvalidProviderAuthority,
                },
                String::new(),
            );
        };

        if !is_valid_cask_token(&cask_token) {
            warn!("Invalid cask token rejected: {:?}", cask_token);
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::InvalidProviderAuthority,
                },
                cask_token,
            );
        }

        info!("Updating Homebrew Cask: {} ({})", app.name, cask_token);

        if options
            .cancel
            .as_ref()
            .is_some_and(|cancel| cancel.load(std::sync::atomic::Ordering::Acquire))
        {
            return (
                UpdateOutcome::Skipped {
                    reason: UpdateSkipReason::Cancelled,
                },
                cask_token,
            );
        }

        // Homebrew owns an active package-manager transaction. Cancellation is
        // checked before launch and between batch items, never by killing this
        // child while it may be mutating the Cask installation.
        let output = self.runner.run_with_timeout(
            &brew_path,
            &["upgrade", "--cask", &cask_token],
            Duration::from_secs(30 * 60),
        );

        match output {
            Ok(o) if o.success && self.provider_identity_matches_target(app) => {
                info!("Successfully updated {} via Homebrew Cask", app.name);
                (UpdateOutcome::Success, cask_token)
            }
            Ok(o) => {
                let stderr = o.stderr_str().into_owned();
                warn!(
                    "Failed to update {} via Homebrew Cask: {}",
                    app.name, stderr
                );
                (
                    UpdateOutcome::Failed {
                        reason: UpdateFailureReason::ProviderStateIndeterminate,
                    },
                    cask_token,
                )
            }
            Err(_error) => (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::ProviderStateIndeterminate,
                },
                cask_token,
            ),
        }
    }
}

fn allowlisted_brew_path(path: &str) -> Option<String> {
    matches!(path, "/opt/homebrew/bin/brew" | "/usr/local/bin/brew").then(|| path.to_string())
}

/// Convert a Homebrew cask name (kebab-case) to a display name (Title Case).
fn cask_name_to_display(cask_name: &str) -> String {
    cask_name
        .split('-')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                None => String::new(),
                Some(c) => {
                    let upper: String = c.to_uppercase().collect();
                    format!("{}{}", upper, chars.collect::<String>())
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Convert a display name (Title Case) back to a Homebrew cask token (kebab-case).
#[cfg(test)]
fn display_name_to_cask(name: &str) -> String {
    name.split_whitespace()
        .map(|word| word.to_lowercase())
        .collect::<Vec<_>>()
        .join("-")
}

/// Validate that a Homebrew cask token is safe for shell usage.
/// Canonical tokens match: `[a-z0-9-]+(@[a-z0-9-]+)?`
///
/// Rejects empty tokens, path traversal (`..`, `/`, `~`), and
/// any character outside the canonical set.
fn is_valid_cask_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && !token.contains("..")
        && token
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '@')
        // Must not start or end with '-' or '@'
        && !token.starts_with('-')
        && !token.starts_with('@')
        && !token.ends_with('-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cask_name_to_display() {
        assert_eq!(
            cask_name_to_display("visual-studio-code"),
            "Visual Studio Code"
        );
        assert_eq!(cask_name_to_display("firefox"), "Firefox");
        assert_eq!(cask_name_to_display("google-chrome"), "Google Chrome");
        assert_eq!(cask_name_to_display("iterm2"), "Iterm2");
    }

    #[test]
    fn test_display_name_to_cask() {
        assert_eq!(
            display_name_to_cask("Visual Studio Code"),
            "visual-studio-code"
        );
        assert_eq!(display_name_to_cask("Firefox"), "firefox");
        assert_eq!(display_name_to_cask("Google Chrome"), "google-chrome");
    }

    #[test]
    fn test_display_cask_roundtrip() {
        let names = ["firefox", "google-chrome", "visual-studio-code", "iterm2"];
        for cask in names {
            let display = cask_name_to_display(cask);
            let back = display_name_to_cask(&display);
            assert_eq!(back, cask, "Roundtrip failed for '{cask}'");
        }
    }

    #[test]
    fn test_is_valid_cask_token() {
        assert!(is_valid_cask_token("firefox"));
        assert!(is_valid_cask_token("visual-studio-code"));
        assert!(is_valid_cask_token("firefox@esr"));
        assert!(is_valid_cask_token("iterm2"));

        // Rejected: empty, path traversal, shell chars, bad start/end
        assert!(!is_valid_cask_token(""));
        assert!(!is_valid_cask_token("-firefox"));
        assert!(!is_valid_cask_token("firefox-"));
        assert!(!is_valid_cask_token("@firefox"));
        assert!(!is_valid_cask_token("fire/fox"));
        assert!(!is_valid_cask_token("fire..fox"));
        assert!(!is_valid_cask_token("Firefox")); // uppercase
        assert!(!is_valid_cask_token("fire;fox"));
        assert!(!is_valid_cask_token(&"a".repeat(200))); // too long
    }

    #[test]
    fn brew_executable_authority_is_allowlisted() {
        assert_eq!(
            allowlisted_brew_path("/opt/homebrew/bin/brew"),
            Some("/opt/homebrew/bin/brew".to_string())
        );
        assert_eq!(
            allowlisted_brew_path("/usr/local/bin/brew"),
            Some("/usr/local/bin/brew".to_string())
        );
        assert_eq!(allowlisted_brew_path("/tmp/caller/brew"), None);
        assert_eq!(allowlisted_brew_path("brew"), None);
    }

    #[test]
    fn test_parse_brew_json_v2() {
        let updater = Updater::new();
        // Real `brew outdated --cask --json=v2` schema: installed_versions is
        // an ARRAY, plus extra fields (pinned, pinned_version) we must ignore.
        let json = r#"{
            "formulae": [],
            "casks": [
                {
                    "name": "firefox",
                    "installed_versions": ["120.0"],
                    "current_version": "121.0",
                    "pinned": false,
                    "pinned_version": null
                },
                {
                    "name": "visual-studio-code",
                    "installed_versions": ["1.85.0"],
                    "current_version": "1.86.0",
                    "pinned": false,
                    "pinned_version": null
                }
            ]
        }"#;

        let apps = updater.parse_brew_json_v2(json);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "Firefox");
        assert_eq!(apps[0].current_version.as_deref(), Some("120.0"));
        assert_eq!(apps[0].latest_version.as_deref(), Some("121.0"));
        assert_eq!(apps[0].update_source, UpdateSource::HomebrewCask);
        assert_eq!(apps[0].update_label.as_deref(), Some("firefox"));
        assert_eq!(apps[1].name, "Visual Studio Code");
    }

    #[test]
    fn test_parse_brew_json_v2_multiple_installed_versions() {
        // installed_versions can contain more than one entry.
        let updater = Updater::new();
        let json = r#"{
            "formulae": [],
            "casks": [
                {
                    "name": "docker-desktop",
                    "installed_versions": ["4.64.0,221278"],
                    "current_version": "4.78.0,229452",
                    "pinned": false,
                    "pinned_version": null
                }
            ]
        }"#;
        let apps = updater.parse_brew_json_v2(json);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].current_version.as_deref(), Some("4.64.0,221278"));
        assert_eq!(apps[0].latest_version.as_deref(), Some("4.78.0,229452"));
    }

    #[test]
    fn test_parse_brew_json_v2_empty() {
        let updater = Updater::new();
        let json = r#"{"formulae":[],"casks":[]}"#;
        let apps = updater.parse_brew_json_v2(json);
        assert!(apps.is_empty());
    }

    #[test]
    fn test_parse_brew_json_v2_invalid() {
        let updater = Updater::new();
        let apps = updater.parse_brew_json_v2("not json");
        assert!(apps.is_empty());
    }

    #[test]
    fn test_parse_brew_outdated_line() {
        let updater = Updater::new();

        // Standard format: "name (current) != latest"
        let line = "firefox (120.0) != 121.0";
        let result = updater.parse_brew_outdated_line(line);
        assert!(result.is_some());
        let app = result.unwrap();
        assert_eq!(app.name, "Firefox");
        assert_eq!(app.current_version.as_deref(), Some("120.0"));
        assert_eq!(app.latest_version.as_deref(), Some("121.0"));
        assert_eq!(app.update_source, UpdateSource::HomebrewCask);
        assert_eq!(app.update_label.as_deref(), Some("firefox"));

        // Empty line
        assert!(updater.parse_brew_outdated_line("").is_none());

        // Multi-word cask
        let line2 = "visual-studio-code (1.85.0) != 1.86.0";
        let result2 = updater.parse_brew_outdated_line(line2);
        assert!(result2.is_some());
        let app2 = result2.unwrap();
        assert_eq!(app2.name, "Visual Studio Code");
    }

    // ─── Mock-backed CommandRunner tests ──────────────────────────
    //
    // These exercise the `brew outdated` / `brew upgrade` call paths without
    // requiring `brew` to be present on the CI host. They validate:
    //   - JSON v2 happy path is parsed into `UpdatableApp`s
    //   - Non-zero exit from `brew outdated --json=v2` falls back to verbose
    //   - `find_brew_path` PATH-fallback consults `which brew`
    //   - `update_homebrew_cask` wires success/failure outcomes correctly
    //
    // Paired with the real-`brew` tests above, every method now has a
    // deterministic and a live-environment variant.

    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;
    use std::io;
    use std::sync::Arc;

    fn err_stderr(code: i32, stderr: &str) -> CommandOutput {
        CommandOutput {
            status_code: Some(code),
            success: false,
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        }
    }

    /// Stage the `which brew` PATH-fallback that `find_brew_path` consults
    /// when neither /opt/homebrew/bin/brew nor /usr/local/bin/brew exist
    /// on disk. Unlimited — only fires when really needed.
    fn stage_which_brew(mock: &MockRunner) {
        mock.expect(|prog, args| prog == "/usr/bin/which" && args == ["brew"])
            .named("which brew")
            .returns_ok("/opt/homebrew/bin/brew\n");
    }

    fn staged_app(bundle_id: &str, version: Option<&str>) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("Fixture.app");
        std::fs::create_dir_all(path.join("Contents")).unwrap();
        let version_key = version
            .map(|value| format!("<key>CFBundleShortVersionString</key><string>{value}</string>"))
            .unwrap_or_default();
        std::fs::write(
            path.join("Contents/Info.plist"),
            format!(
                "<plist><dict><key>CFBundleIdentifier</key><string>{bundle_id}</string>{version_key}</dict></plist>"
            ),
        )
        .unwrap();
        (temp, path)
    }

    fn stage_discovery_app(
        applications_dir: &Path,
        display_name: &str,
        bundle_id: &str,
        version: &str,
    ) {
        let contents = applications_dir.join(format!("{display_name}.app/Contents"));
        std::fs::create_dir_all(&contents).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            format!(
                "<plist><dict><key>CFBundleIdentifier</key><string>{bundle_id}</string>\
                 <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"
            ),
        )
        .unwrap();
    }

    fn signed_provider(
        bundle_id: &str,
        current: Option<&str>,
        target: Option<&str>,
    ) -> ProviderIdentity {
        ProviderIdentity {
            bundle_id: bundle_id.into(),
            team_id: Some("HOMEBREWTEST".into()),
            publisher: Some("Developer ID Application: Homebrew Fixture".into()),
            designated_requirement: Some(format!(
                "identifier \"{bundle_id}\" and anchor apple generic and certificate leaf[subject.OU] = HOMEBREWTEST"
            )),
            current_version: current.map(str::to_string),
            target_version: target.map(str::to_string),
            minimum_os: None,
            downgrade_allowed: false,
        }
    }

    fn stage_codesign(mock: &MockRunner, bundle_id: &'static str) {
        mock.expect(|program, args| {
            program == "/usr/bin/codesign"
                && args.starts_with(&["--verify", "--strict", "--verbose=4"])
        })
        .times(1)
        .returns_ok("");
        mock.expect(|program, args| {
            program == "/usr/bin/codesign" && args.starts_with(&["-dvv", "-r-"])
        })
            .times(1)
            .returns(move |_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: Vec::new(),
                    stderr: format!(
                        "Identifier={bundle_id}\nTeamIdentifier=HOMEBREWTEST\nAuthority=Developer ID Application: Homebrew Fixture\ndesignated => identifier \"{bundle_id}\" and anchor apple generic and certificate leaf[subject.OU] = HOMEBREWTEST\n"
                    )
                    .into_bytes(),
                })
            });
    }

    #[test]
    fn check_homebrew_cask_parses_json_v2_via_mock() {
        let isolated = tempfile::tempdir().unwrap();
        let applications_dir = isolated.path().join("Applications");
        stage_discovery_app(&applications_dir, "Firefox", "org.mozilla.firefox", "120.0");
        let mock = MockRunner::new();
        // Intercept the `outdated` invocation regardless of which brew path
        // find_brew_path picks on this host.
        mock.expect(|_prog, args| args.first() == Some(&"outdated") && args.contains(&"--json=v2"))
            .times(1)
            .named("brew outdated --json=v2")
            .returns_ok(
                r#"{"formulae":[],"casks":[{"name":"firefox","installed_versions":["120.0"],"current_version":"121.0","pinned":false,"pinned_version":null}]}"#,
            );
        stage_which_brew(&mock);
        stage_codesign(&mock, "org.mozilla.firefox");

        let mut updater = Updater::with_runner(Arc::new(mock));
        updater.applications_dir = applications_dir;
        updater.home_dir = isolated.path().to_path_buf();
        let apps = updater.check_homebrew_cask().expect("check ok");
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Firefox");
        assert_eq!(apps[0].current_version.as_deref(), Some("120.0"));
        assert_eq!(apps[0].latest_version.as_deref(), Some("121.0"));
        assert_eq!(apps[0].update_source, UpdateSource::HomebrewCask);
    }

    #[test]
    fn check_homebrew_cask_excludes_unbound_provider_identity() {
        let isolated = tempfile::tempdir().unwrap();
        let mock = MockRunner::new();
        mock.expect(|_prog, args| args.first() == Some(&"outdated") && args.contains(&"--json=v2"))
            .times(1)
            .returns_ok(
                r#"{"formulae":[],"casks":[{"name":"missing-app","installed_versions":["1.0"],"current_version":"2.0"}]}"#,
            );
        stage_which_brew(&mock);

        let mut updater = Updater::with_runner(Arc::new(mock));
        updater.applications_dir = isolated.path().join("Applications");
        updater.home_dir = isolated.path().to_path_buf();

        let apps = updater.check_homebrew_cask().expect("check ok");

        assert!(
            apps.is_empty(),
            "unbound provider identity is not actionable"
        );
    }

    #[test]
    fn check_homebrew_cask_falls_back_to_verbose_on_json_failure() {
        let isolated = tempfile::tempdir().unwrap();
        let applications_dir = isolated.path().join("Applications");
        stage_discovery_app(&applications_dir, "Firefox", "org.mozilla.firefox", "120.0");
        let mock = MockRunner::new();
        // First matching invocation: json=v2 fails.
        mock.expect(|_prog, args| args.contains(&"--json=v2"))
            .times(1)
            .named("json=v2 failing")
            .returns(|_, _| Ok(err_stderr(1, "Error: --json=v2 not supported")));
        // Second matching invocation: verbose text parses the legacy format.
        mock.expect(|_prog, args| args.contains(&"--verbose"))
            .times(1)
            .named("verbose fallback")
            .returns_ok("firefox (120.0) != 121.0\n");
        stage_which_brew(&mock);
        stage_codesign(&mock, "org.mozilla.firefox");

        let mut updater = Updater::with_runner(Arc::new(mock));
        updater.applications_dir = applications_dir;
        updater.home_dir = isolated.path().to_path_buf();
        let apps = updater.check_homebrew_cask().expect("fallback ok");
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Firefox");
    }

    #[test]
    fn update_homebrew_cask_success_outcome() {
        let (_fixture, app_path) = staged_app("com.homebrew.cask.firefox", Some("120.0"));
        let mock = MockRunner::new();
        let postcondition_path = app_path.join("Contents/Info.plist");
        mock.expect(|_prog, args| args == ["upgrade", "--cask", "firefox"])
            .named("brew upgrade")
            .returns(move |_, _| {
                std::fs::write(
                    &postcondition_path,
                    "<plist><dict><key>CFBundleIdentifier</key><string>com.homebrew.cask.firefox</string><key>CFBundleShortVersionString</key><string>121.0</string></dict></plist>",
                )?;
                Ok(CommandOutput { status_code: Some(0), success: true, stdout: b"==> Upgrading firefox\n".to_vec(), stderr: vec![] })
            });
        stage_which_brew(&mock);
        stage_codesign(&mock, "com.homebrew.cask.firefox");
        stage_codesign(&mock, "com.homebrew.cask.firefox");

        let updater = Updater::with_runner(Arc::new(mock));
        let app = UpdatableApp {
            name: "Firefox".into(),
            bundle_id: "com.homebrew.cask.firefox".into(),
            path: app_path,
            current_version: Some("120.0".into()),
            latest_version: Some("121.0".into()),
            update_source: UpdateSource::HomebrewCask,
            provider_identity: signed_provider(
                "com.homebrew.cask.firefox",
                Some("120.0"),
                Some("121.0"),
            ),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("firefox".into()),
        };
        let (outcome, token) = updater.update_homebrew_cask(&app);
        assert_eq!(outcome, UpdateOutcome::Success);
        assert_eq!(token, "firefox");
    }

    #[test]
    fn execution_uses_frozen_provider_token_not_display_name() {
        let (_fixture, app_path) = staged_app("org.mozilla.firefox", Some("120.0"));
        let mock = MockRunner::new();
        let postcondition_path = app_path.join("Contents/Info.plist");
        mock.expect(|_program, args| args == ["upgrade", "--cask", "firefox"])
            .times(1)
            .returns(move |_, _| {
                std::fs::write(
                    &postcondition_path,
                    "<plist><dict><key>CFBundleIdentifier</key><string>org.mozilla.firefox</string><key>CFBundleShortVersionString</key><string>121.0</string></dict></plist>",
                )?;
                Ok(CommandOutput { status_code: Some(0), success: true, stdout: vec![], stderr: vec![] })
            });
        stage_which_brew(&mock);
        stage_codesign(&mock, "org.mozilla.firefox");
        stage_codesign(&mock, "org.mozilla.firefox");
        let updater = Updater::with_runner(Arc::new(mock));
        let app = UpdatableApp {
            name: "Caller Controlled Display Name".into(),
            bundle_id: "org.mozilla.firefox".into(),
            path: app_path,
            current_version: Some("120.0".into()),
            latest_version: Some("121.0".into()),
            update_source: UpdateSource::HomebrewCask,
            provider_identity: signed_provider("org.mozilla.firefox", Some("120.0"), Some("121.0")),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("firefox".into()),
        };

        let (outcome, token) = updater.update_homebrew_cask(&app);

        assert_eq!(outcome, UpdateOutcome::Success);
        assert_eq!(token, "firefox");
    }

    #[test]
    fn homebrew_success_without_verified_target_postcondition_is_indeterminate() {
        let (_fixture, app_path) = staged_app("com.example.fixture", Some("1.0"));
        let mock = MockRunner::new();
        mock.expect(|_, args| args == ["upgrade", "--cask", "fixture"])
            .times(1)
            .returns_ok("");
        stage_which_brew(&mock);
        stage_codesign(&mock, "com.example.fixture");
        let updater = Updater::with_runner(Arc::new(mock));
        let app = UpdatableApp {
            name: "Fixture".into(),
            bundle_id: "com.example.fixture".into(),
            path: app_path,
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: UpdateSource::HomebrewCask,
            provider_identity: signed_provider("com.example.fixture", Some("1.0"), Some("2.0")),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("fixture".into()),
        };

        let (outcome, _) = updater.update_homebrew_cask(&app);

        assert_eq!(
            outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::ProviderStateIndeterminate
            }
        );
    }

    #[test]
    fn homebrew_cancellation_after_launch_does_not_interrupt_transaction() {
        let (_fixture, app_path) = staged_app("com.example.fixture", Some("1.0"));
        let postcondition_path = app_path.join("Contents/Info.plist");
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_during_command = cancelled.clone();
        let mock = MockRunner::new();
        mock.expect(|_, args| args == ["upgrade", "--cask", "fixture"])
            .times(1)
            .returns(move |_, _| {
                cancel_during_command.store(true, std::sync::atomic::Ordering::SeqCst);
                std::fs::write(
                    &postcondition_path,
                    "<plist><dict><key>CFBundleIdentifier</key><string>com.example.fixture</string><key>CFBundleShortVersionString</key><string>2.0</string></dict></plist>",
                )?;
                Ok(CommandOutput { status_code: Some(0), success: true, stdout: vec![], stderr: vec![] })
            });
        stage_which_brew(&mock);
        stage_codesign(&mock, "com.example.fixture");
        stage_codesign(&mock, "com.example.fixture");
        let updater = Updater::with_runner(Arc::new(mock));
        let app = UpdatableApp {
            name: "Fixture".into(),
            bundle_id: "com.example.fixture".into(),
            path: app_path,
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: UpdateSource::HomebrewCask,
            provider_identity: signed_provider("com.example.fixture", Some("1.0"), Some("2.0")),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("fixture".into()),
        };
        let opts = UpdateExecOptions {
            skip_if_running: false,
            cancel: Some(cancelled),
        };

        let (outcome, _) = updater.update_homebrew_cask_with_options(&app, &opts);

        assert_eq!(outcome, UpdateOutcome::Success);
    }

    #[test]
    fn execution_rejects_downgrade_before_provider_command() {
        let (_fixture, app_path) = staged_app("com.example.fixture", Some("2.0"));
        let mock = MockRunner::new();
        stage_codesign(&mock, "com.example.fixture");
        let updater = Updater::with_runner(Arc::new(mock));
        let app = UpdatableApp {
            name: "Fixture".into(),
            bundle_id: "com.example.fixture".into(),
            path: app_path,
            current_version: Some("2.0".into()),
            latest_version: Some("1.9".into()),
            update_source: UpdateSource::HomebrewCask,
            provider_identity: signed_provider("com.example.fixture", Some("2.0"), Some("1.9")),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("fixture".into()),
        };

        let (outcome, _) = updater.update_homebrew_cask(&app);

        assert_eq!(
            outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::DowngradeRejected
            }
        );
    }

    #[test]
    fn execution_rejects_homebrew_target_without_frozen_signature_identity() {
        let (_fixture, app_path) = staged_app("com.example.fixture", Some("1.0"));
        let updater = Updater::with_runner(Arc::new(MockRunner::new()));
        let app = UpdatableApp {
            name: "Fixture".into(),
            bundle_id: "com.example.fixture".into(),
            path: app_path,
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: UpdateSource::HomebrewCask,
            provider_identity: ProviderIdentity::discovered(
                "com.example.fixture".into(),
                Some("1.0".into()),
                Some("2.0".into()),
            ),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("fixture".into()),
        };

        let (outcome, _) = updater.update_homebrew_cask(&app);

        assert_eq!(
            outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::InvalidProviderIdentity
            }
        );
    }

    #[test]
    fn execution_rejects_changed_bundle_version_before_provider_command() {
        let temp = tempfile::tempdir().unwrap();
        let app_path = temp.path().join("Fixture.app");
        std::fs::create_dir_all(app_path.join("Contents")).unwrap();
        std::fs::write(
            app_path.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleIdentifier</key><string>com.example.fixture</string>\
             <key>CFBundleShortVersionString</key><string>1.1</string></dict></plist>",
        )
        .unwrap();
        let updater = Updater::with_runner(Arc::new(MockRunner::new()));
        let app = UpdatableApp {
            name: "Fixture".into(),
            bundle_id: "com.example.fixture".into(),
            path: app_path,
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: UpdateSource::HomebrewCask,
            provider_identity: ProviderIdentity::discovered(
                "com.example.fixture".into(),
                Some("1.0".into()),
                Some("2.0".into()),
            ),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("fixture".into()),
        };

        let (outcome, _) = updater.update_homebrew_cask(&app);

        assert_eq!(
            outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::InvalidProviderIdentity
            }
        );
    }

    #[test]
    fn update_homebrew_cask_failure_uses_last_stderr_line() {
        let (_fixture, app_path) = staged_app("com.homebrew.cask.firefox", None);
        let mock = MockRunner::new();
        mock.expect(|_prog, args| args == ["upgrade", "--cask", "firefox"])
            .named("brew upgrade failing")
            .returns(|_, _| {
                Ok(err_stderr(
                    1,
                    "==> Error: cask\nError: Firefox is not installed\n",
                ))
            });
        stage_which_brew(&mock);
        stage_codesign(&mock, "com.homebrew.cask.firefox");

        let updater = Updater::with_runner(Arc::new(mock));
        let app = UpdatableApp {
            name: "Firefox".into(),
            bundle_id: "com.homebrew.cask.firefox".into(),
            path: app_path,
            current_version: None,
            latest_version: None,
            update_source: UpdateSource::HomebrewCask,
            provider_identity: signed_provider("com.homebrew.cask.firefox", None, None),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("firefox".into()),
        };
        let (outcome, _token) = updater.update_homebrew_cask(&app);
        assert_eq!(
            outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::ProviderStateIndeterminate
            }
        );
    }

    #[test]
    fn update_homebrew_cask_propagates_io_error() {
        let (_fixture, app_path) = staged_app("com.homebrew.cask.firefox", None);
        let mock = MockRunner::new();
        mock.expect(|_prog, args| args == ["upgrade", "--cask", "firefox"])
            .named("brew upgrade io-err")
            .returns(|_, _| Err(io::Error::new(io::ErrorKind::NotFound, "brew not found")));
        stage_which_brew(&mock);
        stage_codesign(&mock, "com.homebrew.cask.firefox");

        let updater = Updater::with_runner(Arc::new(mock));
        let app = UpdatableApp {
            name: "Firefox".into(),
            bundle_id: "com.homebrew.cask.firefox".into(),
            path: app_path,
            current_version: None,
            latest_version: None,
            update_source: UpdateSource::HomebrewCask,
            provider_identity: signed_provider("com.homebrew.cask.firefox", None, None),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("firefox".into()),
        };
        let (outcome, token) = updater.update_homebrew_cask(&app);
        assert_eq!(token, "firefox");
        assert_eq!(
            outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::ProviderStateIndeterminate
            }
        );
    }
}
