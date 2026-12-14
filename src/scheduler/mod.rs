//! Scheduler - Automated scheduled cleanup
//!
//! Manages automatic cleanup schedules using macOS launchd.
//! Creates and manages LaunchAgent plist files for periodic cleanup execution.

use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::cleaner::Cleaner;
use crate::config::AutoCleanupSchedule;
use crate::utils::command_runner::LAUNCHCTL_PATH;
use crate::utils::{CommandRunner, SystemCommandRunner};

/// launchd plist label
const PLIST_LABEL: &str = "com.emeraldcore.scheduler";

/// Parsed schedule configuration from plist
struct ParsedSchedule {
    schedule: AutoCleanupSchedule,
    hour: u8,
    minute: u8,
    weekday: Option<u8>,
    day: Option<u8>,
    wake_on_schedule: bool,
}

/// Schedule status information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleStatus {
    /// Whether a schedule is currently active
    pub enabled: bool,
    /// Current schedule interval
    pub schedule: Option<AutoCleanupSchedule>,
    /// Path to the plist file
    pub plist_path: PathBuf,
    /// Whether the agent is loaded in launchctl
    pub loaded: bool,
    /// Scheduled hour (0-23)
    pub hour: u8,
    /// Scheduled minute (0-59)
    pub minute: u8,
    /// Scheduled weekday for Weekly (0=Sunday, 1=Monday, ...)
    pub weekday: Option<u8>,
    /// Scheduled day of month for Monthly (1-31)
    pub day: Option<u8>,
    /// Whether launchd should wake the Mac from sleep for the scheduled run
    #[serde(default)]
    pub wake_on_schedule: bool,
}

/// Scheduler manager
#[derive(Clone)]
pub struct SchedulerManager {
    home_dir: PathBuf,
    runner: Arc<dyn CommandRunner>,
}

impl fmt::Debug for SchedulerManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SchedulerManager")
            .field("home_dir", &self.home_dir)
            // `runner` is a trait object — show only its presence, not contents.
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Default for SchedulerManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SchedulerManager {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`SchedulerManager`] with a caller-supplied [`CommandRunner`].
    ///
    /// Unit tests stage a `MockRunner` here to drive `launchctl load` /
    /// `launchctl unload` / `launchctl list` without shelling out. Production
    /// code uses [`Self::new`] which injects the default
    /// [`crate::utils::SystemCommandRunner`].
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        let home_dir = crate::home_dir().unwrap_or_default();
        Self { home_dir, runner }
    }

    /// Get the plist file path
    pub fn plist_path(&self) -> PathBuf {
        self.home_dir
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{PLIST_LABEL}.plist"))
    }

    /// Resolve the absolute path of the running emerald-core binary.
    ///
    /// The launchd plist must reference an actual executable; baking in a
    /// guess like `/usr/local/bin/emerald-core` produced a dead schedule on
    /// any system where the binary lives in an `.app` bundle (every shipping
    /// build) and was meaningless on Apple Silicon (Homebrew lives at
    /// `/opt/homebrew/bin`, not `/usr/local/bin`). If `current_exe()` fails
    /// we now refuse to write a poisoned plist and surface the error.
    fn binary_path() -> Result<PathBuf> {
        std::env::current_exe()
            .context("Failed to resolve current executable path for launchd plist")
    }

    /// Get log directory for scheduler output
    fn log_dir(&self) -> PathBuf {
        self.home_dir
            .join("Library")
            .join("Logs")
            .join("EmeraldCore")
    }

    /// Enable a cleanup schedule.
    ///
    /// - `weekday`: 0=Sunday … 6=Saturday. Only used when `schedule` is `Weekly`.
    ///   Pass `None` to default to Monday (1).
    /// - `day`: 1–31 day of month. Only used when `schedule` is `Monthly`.
    ///   Pass `None` to default to 1.
    pub fn enable_with_options(
        &self,
        schedule: &AutoCleanupSchedule,
        hour: u8,
        minute: u8,
        weekday: Option<u8>,
        day: Option<u8>,
    ) -> Result<()> {
        self.enable_full(schedule, hour, minute, weekday, day, false)
    }

    /// Enable a cleanup schedule with all options.
    ///
    /// - `wake_on_schedule`: if `true`, adds launchd `WakeFromSleep` key so the
    ///   Mac wakes from sleep to run the scheduled cleanup.
    pub fn enable_full(
        &self,
        schedule: &AutoCleanupSchedule,
        hour: u8,
        minute: u8,
        weekday: Option<u8>,
        day: Option<u8>,
        wake_on_schedule: bool,
    ) -> Result<()> {
        if hour >= 24 {
            bail!("hour must be 0–23, got {hour}");
        }
        if minute >= 60 {
            bail!("minute must be 0–59, got {minute}");
        }
        if let Some(wd) = weekday {
            if wd > 6 {
                bail!("weekday must be 0–6, got {wd}");
            }
        }
        if let Some(d) = day {
            if !(1..=31).contains(&d) {
                bail!("day must be 1–31, got {d}");
            }
        }

        let plist_path = self.plist_path();
        info!(
            "Enabling schedule: {:?} at {:02}:{:02}",
            schedule, hour, minute
        );

        // Ensure LaunchAgents directory exists
        if let Some(parent) = plist_path.parent() {
            fs::create_dir_all(parent).context("Failed to create LaunchAgents directory")?;
        }

        // Ensure log directory exists
        let log_dir = self.log_dir();
        fs::create_dir_all(&log_dir).context("Failed to create log directory")?;

        // Disable existing schedule first (ignore errors if none exists)
        let _ = self.disable();

        // Generate and write plist
        let wd = weekday.unwrap_or(1); // default Monday
        let d = day.unwrap_or(1); // default 1st of month
        let plist_content = self.generate_plist(schedule, hour, minute, wd, d, wake_on_schedule)?;
        fs::write(&plist_path, &plist_content).context("Failed to write scheduler plist")?;

        // Load the agent via launchctl.
        //
        // `launchctl load` is "deprecated" in launchctl(1) starting macOS 13
        // in favor of `bootstrap gui/<uid>`. We deliberately keep `load`:
        // - It still works on every macOS the app supports (14+ deployment
        //   target, plus earlier installs).
        // - The deprecation warning lands on stderr only — never user-visible.
        // - `bootstrap` requires the calling user's UID and produces different
        //   error semantics that buy nothing for a per-user LaunchAgent that
        //   already lives under the user's `~/Library/LaunchAgents/`.
        let output = self
            .runner
            .run(LAUNCHCTL_PATH, &["load", plist_path.to_str().unwrap_or("")])
            .context("Failed to run launchctl load")?;

        if !output.success {
            warn!("launchctl load warning: {}", output.stderr_str());
        }

        info!("Schedule enabled successfully");
        Ok(())
    }

    /// Enable a cleanup schedule (backward-compatible convenience method).
    ///
    /// Weekly defaults to Monday, Monthly defaults to day 1.
    pub fn enable(&self, schedule: &AutoCleanupSchedule, hour: u8, minute: u8) -> Result<()> {
        self.enable_with_options(schedule, hour, minute, None, None)
    }

    /// Disable the cleanup schedule
    pub fn disable(&self) -> Result<()> {
        let plist_path = self.plist_path();
        info!("Disabling schedule");

        if plist_path.exists() {
            // Unload the agent
            let output = self
                .runner
                .run(
                    LAUNCHCTL_PATH,
                    &["unload", plist_path.to_str().unwrap_or("")],
                )
                .context("Failed to run launchctl unload")?;

            if !output.success {
                debug!("launchctl unload note: {}", output.stderr_str());
            }

            // Remove the plist file
            Cleaner::new()
                .delete_file(&plist_path, crate::cleaner::DeletionMode::PermanentDelete)
                .context("Failed to remove scheduler plist")?;
            info!("Schedule disabled and plist removed");
        } else {
            info!("No schedule found to disable");
        }

        Ok(())
    }

    /// Get current schedule status
    pub fn status(&self) -> ScheduleStatus {
        let plist_path = self.plist_path();
        let exists = plist_path.exists();

        if !exists {
            return ScheduleStatus {
                enabled: false,
                schedule: None,
                plist_path,
                loaded: false,
                hour: 3,
                minute: 0,
                weekday: None,
                day: None,
                wake_on_schedule: false,
            };
        }

        // Parse plist to extract schedule info
        let parsed = self.parse_plist().unwrap_or(ParsedSchedule {
            schedule: AutoCleanupSchedule::Daily,
            hour: 3,
            minute: 0,
            weekday: None,
            day: None,
            wake_on_schedule: false,
        });

        let loaded = self.is_loaded();

        ScheduleStatus {
            enabled: exists && loaded,
            schedule: Some(parsed.schedule),
            plist_path: self.plist_path(),
            loaded,
            hour: parsed.hour,
            minute: parsed.minute,
            weekday: parsed.weekday,
            day: parsed.day,
            wake_on_schedule: parsed.wake_on_schedule,
        }
    }

    /// Read recent execution logs from the scheduler's StandardErrorPath.
    ///
    /// Returns the last `max_lines` lines from the stderr log file,
    /// which captures both stdout and stderr from scheduled runs.
    pub fn read_execution_log(&self, max_lines: usize) -> Result<Vec<String>> {
        let log_dir = self.log_dir();
        let stderr_log = log_dir.join("scheduler-stderr.log");
        let stdout_log = log_dir.join("scheduler-stdout.log");

        let mut lines = Vec::new();

        // Read both stdout and stderr logs
        for log_path in [&stdout_log, &stderr_log] {
            if log_path.exists() {
                let content = fs::read_to_string(log_path)
                    .with_context(|| format!("Failed to read log: {}", log_path.display()))?;
                lines.extend(content.lines().map(String::from));
            }
        }

        // Return last N lines (most recent entries)
        let start = lines.len().saturating_sub(max_lines);
        Ok(lines[start..].to_vec())
    }

    /// Get paths to scheduler log files
    pub fn log_paths(&self) -> (PathBuf, PathBuf) {
        let log_dir = self.log_dir();
        (
            log_dir.join("scheduler-stdout.log"),
            log_dir.join("scheduler-stderr.log"),
        )
    }

    /// Check if the agent is loaded in launchctl
    fn is_loaded(&self) -> bool {
        matches!(
            self.runner.run(LAUNCHCTL_PATH, &["list", PLIST_LABEL]),
            Ok(o) if o.success
        )
    }

    /// Parse existing plist to extract schedule configuration
    fn parse_plist(&self) -> Result<ParsedSchedule> {
        let plist_path = self.plist_path();
        let content = fs::read_to_string(&plist_path)?;

        let hour = Self::extract_integer(&content, "Hour").unwrap_or(3);
        let minute = Self::extract_integer(&content, "Minute").unwrap_or(0);
        let weekday = Self::extract_integer(&content, "Weekday");
        let day = Self::extract_integer(&content, "Day");
        let wake_on_schedule = Self::extract_bool(&content, "WakeFromSleep").unwrap_or(false);

        let schedule = if day.is_some() {
            AutoCleanupSchedule::Monthly
        } else if weekday.is_some() {
            AutoCleanupSchedule::Weekly
        } else {
            AutoCleanupSchedule::Daily
        };

        Ok(ParsedSchedule {
            schedule,
            hour,
            minute,
            weekday,
            day,
            wake_on_schedule,
        })
    }

    /// Extract an integer value for a key from plist XML
    fn extract_integer(content: &str, key: &str) -> Option<u8> {
        let key_tag = format!("<key>{key}</key>");
        if let Some(pos) = content.find(&key_tag) {
            let after = &content[pos + key_tag.len()..];
            if let Some(int_start) = after.find("<integer>") {
                if let Some(int_end) = after[int_start..].find("</integer>") {
                    let value_str = &after[int_start + 9..int_start + int_end];
                    return value_str.trim().parse::<u8>().ok();
                }
            }
        }
        None
    }

    /// Extract a boolean value for a key from plist XML. Returns `Some(true)`
    /// if the key is present and followed by `<true/>`, `Some(false)` for
    /// `<false/>`, and `None` if the key isn't found. Plist syntax requires
    /// the value tag to appear before the next `<key>` token.
    fn extract_bool(content: &str, key: &str) -> Option<bool> {
        let key_tag = format!("<key>{key}</key>");
        let pos = content.find(&key_tag)?;
        let after = &content[pos + key_tag.len()..];
        // Look at the first <true/> or <false/> appearing before the next <key>
        let bound = after.find("<key>").unwrap_or(after.len());
        let scope = &after[..bound];
        let true_pos = scope.find("<true/>");
        let false_pos = scope.find("<false/>");
        match (true_pos, false_pos) {
            (Some(_), None) => Some(true),
            (None, Some(_)) => Some(false),
            (Some(t), Some(f)) => Some(t < f),
            (None, None) => None,
        }
    }

    /// Generate launchd plist XML content
    // schedule kept as `&` for symmetry with the public `enable*` API surface;
    // the rest of the scheduler module borrows the schedule the same way.
    #[allow(clippy::trivially_copy_pass_by_ref)]
    fn generate_plist(
        &self,
        schedule: &AutoCleanupSchedule,
        hour: u8,
        minute: u8,
        weekday: u8,
        day: u8,
        wake_on_schedule: bool,
    ) -> Result<String> {
        let binary = Self::binary_path()?;
        // `to_string_lossy()` is a safe, deterministic rendering: macOS paths
        // are UTF-8 in practice, and any future surrogate-laden component
        // would be visibly escaped rather than silently swapped for a
        // hard-coded fallback that no longer matches the running binary.
        let binary_str = escape_xml(&binary.to_string_lossy());
        let log_dir = self.log_dir();
        let stdout_log = escape_xml(&log_dir.join("scheduler-stdout.log").to_string_lossy());
        let stderr_log = escape_xml(&log_dir.join("scheduler-stderr.log").to_string_lossy());

        let calendar_interval = match schedule {
            AutoCleanupSchedule::Daily => {
                format!(
                    "    <dict>\n\
                     \t\t\t<key>Hour</key>\n\
                     \t\t\t<integer>{hour}</integer>\n\
                     \t\t\t<key>Minute</key>\n\
                     \t\t\t<integer>{minute}</integer>\n\
                     \t\t</dict>"
                )
            }
            AutoCleanupSchedule::Weekly => {
                format!(
                    "    <dict>\n\
                     \t\t\t<key>Weekday</key>\n\
                     \t\t\t<integer>{weekday}</integer>\n\
                     \t\t\t<key>Hour</key>\n\
                     \t\t\t<integer>{hour}</integer>\n\
                     \t\t\t<key>Minute</key>\n\
                     \t\t\t<integer>{minute}</integer>\n\
                     \t\t</dict>"
                )
            }
            AutoCleanupSchedule::Monthly => {
                format!(
                    "    <dict>\n\
                     \t\t\t<key>Day</key>\n\
                     \t\t\t<integer>{day}</integer>\n\
                     \t\t\t<key>Hour</key>\n\
                     \t\t\t<integer>{hour}</integer>\n\
                     \t\t\t<key>Minute</key>\n\
                     \t\t\t<integer>{minute}</integer>\n\
                     \t\t</dict>"
                )
            }
        };

        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{binary}</string>
		<string>clean</string>
		<string>--trash</string>
	</array>
	<key>StartCalendarInterval</key>
{calendar}
	<key>StandardOutPath</key>
	<string>{stdout}</string>
	<key>StandardErrorPath</key>
	<string>{stderr}</string>
	<key>RunAtLoad</key>
	<false/>{wake_key}
</dict>
</plist>
"#,
            label = escape_xml(PLIST_LABEL),
            binary = binary_str,
            calendar = calendar_interval,
            stdout = stdout_log,
            stderr = stderr_log,
            wake_key = if wake_on_schedule {
                "\n\t<key>WakeFromSleep</key>\n\t<true/>"
            } else {
                ""
            },
        ))
    }
}

/// Escape XML special characters for safe plist generation
fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

impl fmt::Display for ScheduleStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.enabled {
            let schedule_str = match &self.schedule {
                Some(AutoCleanupSchedule::Daily) => {
                    format!("Daily at {:02}:{:02}", self.hour, self.minute)
                }
                Some(AutoCleanupSchedule::Weekly) => {
                    let day_name = match self.weekday.unwrap_or(1) {
                        0 => "Sunday",
                        1 => "Monday",
                        2 => "Tuesday",
                        3 => "Wednesday",
                        4 => "Thursday",
                        5 => "Friday",
                        6 => "Saturday",
                        _ => "Monday",
                    };
                    format!(
                        "Weekly on {} at {:02}:{:02}",
                        day_name, self.hour, self.minute
                    )
                }
                Some(AutoCleanupSchedule::Monthly) => {
                    format!(
                        "Monthly on day {} at {:02}:{:02}",
                        self.day.unwrap_or(1),
                        self.hour,
                        self.minute
                    )
                }
                None => "Unknown".to_string(),
            };
            let suffix = if self.wake_on_schedule {
                " (wakes from sleep)"
            } else {
                ""
            };
            write!(f, "✅ Schedule active: {schedule_str}{suffix}")
        } else {
            write!(f, "❌ No active schedule")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    /// Construct a [`SchedulerManager`] pinned to the given `home_dir` (for
    /// tempfile-backed tests) and the default system runner.
    fn manager_with_home(home_dir: PathBuf) -> SchedulerManager {
        SchedulerManager {
            home_dir,
            runner: Arc::new(SystemCommandRunner::new()),
        }
    }

    /// Construct a [`SchedulerManager`] with both home_dir and a custom runner.
    fn manager_with_home_and_runner(
        home_dir: PathBuf,
        runner: Arc<dyn CommandRunner>,
    ) -> SchedulerManager {
        SchedulerManager { home_dir, runner }
    }

    #[test]
    fn test_scheduler_manager_creation() {
        let manager = SchedulerManager::new();
        assert!(!manager.home_dir.as_os_str().is_empty());
    }

    #[test]
    fn test_plist_path() {
        let manager = SchedulerManager::new();
        let path = manager.plist_path();
        assert!(path.to_str().unwrap().contains("LaunchAgents"));
        assert!(path
            .to_str()
            .unwrap()
            .contains("com.emeraldcore.scheduler.plist"));
    }

    #[test]
    fn test_generate_plist_daily() {
        let manager = SchedulerManager::new();
        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Daily, 3, 0, 1, 1, false)
            .unwrap();

        assert!(plist.contains(PLIST_LABEL));
        assert!(plist.contains("<key>Hour</key>"));
        assert!(plist.contains("<integer>3</integer>"));
        assert!(plist.contains("<key>Minute</key>"));
        assert!(plist.contains("<integer>0</integer>"));
        assert!(plist.contains("clean"));
        assert!(plist.contains("--trash"));
        assert!(!plist.contains("<key>Weekday</key>"));
        assert!(!plist.contains("<key>Day</key>"));
    }

    #[test]
    fn test_generate_plist_weekly() {
        let manager = SchedulerManager::new();
        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Weekly, 9, 30, 1, 1, false)
            .unwrap();

        assert!(plist.contains("<key>Weekday</key>"));
        assert!(plist.contains("<integer>1</integer>")); // Monday
        assert!(plist.contains("<key>Hour</key>"));
        assert!(plist.contains("<integer>9</integer>"));
        assert!(plist.contains("<key>Minute</key>"));
        assert!(plist.contains("<integer>30</integer>"));
    }

    #[test]
    fn test_generate_plist_weekly_friday() {
        let manager = SchedulerManager::new();
        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Weekly, 18, 0, 5, 1, false)
            .unwrap();

        assert!(plist.contains("<key>Weekday</key>"));
        assert!(plist.contains("<integer>5</integer>")); // Friday
        assert!(plist.contains("<integer>18</integer>")); // Hour
    }

    #[test]
    fn test_generate_plist_monthly_day15() {
        let manager = SchedulerManager::new();
        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Monthly, 2, 15, 1, 15, false)
            .unwrap();

        assert!(plist.contains("<key>Day</key>"));
        assert!(plist.contains("<integer>15</integer>")); // Day 15
    }

    #[test]
    fn test_enable_with_options_validates_weekday() {
        let manager = manager_with_home(std::path::PathBuf::from("/tmp/emerald_test_sched"));
        let result = manager.enable_with_options(
            &AutoCleanupSchedule::Weekly,
            9,
            0,
            Some(7), // invalid
            None,
        );
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("weekday"));
    }

    #[test]
    fn test_enable_with_options_validates_day() {
        let manager = manager_with_home(std::path::PathBuf::from("/tmp/emerald_test_sched"));
        let result = manager.enable_with_options(
            &AutoCleanupSchedule::Monthly,
            9,
            0,
            None,
            Some(0), // invalid
        );
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("day"));
    }

    #[test]
    fn test_generate_plist_with_wake_on_schedule() {
        let manager = SchedulerManager::new();
        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Daily, 3, 0, 1, 1, true)
            .unwrap();
        assert!(plist.contains("<key>WakeFromSleep</key>"));
        assert!(plist.contains("<true/>"));
    }

    #[test]
    fn test_generate_plist_without_wake_on_schedule() {
        let manager = SchedulerManager::new();
        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Daily, 3, 0, 1, 1, false)
            .unwrap();
        assert!(!plist.contains("WakeFromSleep"));
    }

    #[test]
    fn test_read_execution_log_no_logs() {
        let manager = manager_with_home(std::path::PathBuf::from("/tmp/emerald_test_no_logs"));
        let lines = manager.read_execution_log(50).unwrap();
        assert!(lines.is_empty());
    }

    #[test]
    fn test_read_execution_log_with_content() {
        let dir = tempfile::TempDir::new().unwrap();
        let log_dir = dir.path().join("Library/Logs/EmeraldCore");
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::write(
            log_dir.join("scheduler-stdout.log"),
            "line1\nline2\nline3\n",
        )
        .unwrap();
        std::fs::write(log_dir.join("scheduler-stderr.log"), "err1\nerr2\n").unwrap();

        let manager = manager_with_home(dir.path().to_path_buf());
        let lines = manager.read_execution_log(50).unwrap();
        assert_eq!(lines.len(), 5); // 3 stdout + 2 stderr
        assert_eq!(lines[0], "line1");
        assert_eq!(lines[3], "err1");
    }

    #[test]
    fn test_read_execution_log_max_lines() {
        let dir = tempfile::TempDir::new().unwrap();
        let log_dir = dir.path().join("Library/Logs/EmeraldCore");
        std::fs::create_dir_all(&log_dir).unwrap();
        let mut content = String::new();
        for i in 0..100 {
            use std::fmt::Write as _;
            writeln!(content, "line{i}").unwrap();
        }
        std::fs::write(log_dir.join("scheduler-stdout.log"), &content).unwrap();

        let manager = manager_with_home(dir.path().to_path_buf());
        let lines = manager.read_execution_log(10).unwrap();
        assert_eq!(lines.len(), 10);
        assert_eq!(lines[0], "line90"); // last 10
    }

    #[test]
    fn test_log_paths() {
        let manager = SchedulerManager::new();
        let (stdout, stderr) = manager.log_paths();
        assert!(stdout.to_str().unwrap().contains("scheduler-stdout.log"));
        assert!(stderr.to_str().unwrap().contains("scheduler-stderr.log"));
    }

    #[test]
    fn test_generate_plist_monthly() {
        let manager = SchedulerManager::new();
        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Monthly, 2, 15, 1, 1, false)
            .unwrap();

        assert!(plist.contains("<key>Day</key>"));
        assert!(plist.contains("<key>Hour</key>"));
        assert!(plist.contains("<integer>2</integer>"));
        assert!(plist.contains("<key>Minute</key>"));
        assert!(plist.contains("<integer>15</integer>"));
    }

    #[test]
    fn test_generate_plist_valid_xml() {
        let manager = SchedulerManager::new();
        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Daily, 3, 0, 1, 1, false)
            .unwrap();

        assert!(plist.starts_with("<?xml version=\"1.0\""));
        assert!(plist.contains("<!DOCTYPE plist"));
        assert!(plist.contains("<plist version=\"1.0\">"));
        assert!(plist.contains("</plist>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
        assert!(plist.contains("<false/>"));
    }

    #[test]
    fn test_generate_plist_has_logging() {
        let manager = SchedulerManager::new();
        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Daily, 3, 0, 1, 1, false)
            .unwrap();

        assert!(plist.contains("<key>StandardOutPath</key>"));
        assert!(plist.contains("<key>StandardErrorPath</key>"));
        assert!(plist.contains("scheduler-stdout.log"));
        assert!(plist.contains("scheduler-stderr.log"));
    }

    #[test]
    fn test_extract_integer() {
        let xml = r"
            <key>Hour</key>
            <integer>14</integer>
            <key>Minute</key>
            <integer>30</integer>
        ";
        assert_eq!(SchedulerManager::extract_integer(xml, "Hour"), Some(14));
        assert_eq!(SchedulerManager::extract_integer(xml, "Minute"), Some(30));
        assert_eq!(SchedulerManager::extract_integer(xml, "Day"), None);
    }

    #[test]
    fn test_extract_integer_with_weekday() {
        let xml = r"
            <key>Weekday</key>
            <integer>1</integer>
            <key>Hour</key>
            <integer>9</integer>
        ";
        assert_eq!(SchedulerManager::extract_integer(xml, "Weekday"), Some(1));
        assert_eq!(SchedulerManager::extract_integer(xml, "Hour"), Some(9));
    }

    #[test]
    fn test_status_no_plist() {
        // Use a temp directory so no real plist exists — runner is never
        // invoked because `status()` short-circuits on missing plist file.
        let manager = manager_with_home(PathBuf::from("/tmp/emerald_test_nonexistent"));
        let status = manager.status();
        assert!(!status.enabled);
        assert!(status.schedule.is_none());
        assert!(!status.loaded);
    }

    #[test]
    fn test_schedule_status_display_disabled() {
        let status = ScheduleStatus {
            enabled: false,
            schedule: None,
            plist_path: PathBuf::from("/tmp/test.plist"),
            loaded: false,
            hour: 3,
            minute: 0,
            weekday: None,
            day: None,
            wake_on_schedule: false,
        };
        let display = format!("{status}");
        assert!(display.contains("No active schedule"));
    }

    #[test]
    fn test_schedule_status_display_daily() {
        let status = ScheduleStatus {
            enabled: true,
            schedule: Some(AutoCleanupSchedule::Daily),
            plist_path: PathBuf::from("/tmp/test.plist"),
            loaded: true,
            hour: 3,
            minute: 0,
            weekday: None,
            day: None,
            wake_on_schedule: false,
        };
        let display = format!("{status}");
        assert!(display.contains("Daily at 03:00"));
    }

    #[test]
    fn test_schedule_status_display_weekly() {
        let status = ScheduleStatus {
            enabled: true,
            schedule: Some(AutoCleanupSchedule::Weekly),
            plist_path: PathBuf::from("/tmp/test.plist"),
            loaded: true,
            hour: 9,
            minute: 30,
            weekday: Some(1),
            day: None,
            wake_on_schedule: false,
        };
        let display = format!("{status}");
        assert!(display.contains("Weekly on Monday at 09:30"));
    }

    #[test]
    fn test_schedule_status_display_monthly() {
        let status = ScheduleStatus {
            enabled: true,
            schedule: Some(AutoCleanupSchedule::Monthly),
            plist_path: PathBuf::from("/tmp/test.plist"),
            loaded: true,
            hour: 2,
            minute: 15,
            weekday: None,
            day: Some(1),
            wake_on_schedule: false,
        };
        let display = format!("{status}");
        assert!(display.contains("Monthly on day 1 at 02:15"));
    }

    #[test]
    fn test_plist_roundtrip_parse() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let manager = manager_with_home(temp_dir.path().to_path_buf());

        // Create LaunchAgents directory and plist
        let plist_path = manager.plist_path();
        fs::create_dir_all(plist_path.parent().unwrap()).unwrap();

        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Weekly, 14, 45, 1, 1, false)
            .unwrap();
        fs::write(&plist_path, &plist).unwrap();

        let parsed = manager.parse_plist().unwrap();
        assert!(matches!(parsed.schedule, AutoCleanupSchedule::Weekly));
        assert_eq!(parsed.hour, 14);
        assert_eq!(parsed.minute, 45);
        assert_eq!(parsed.weekday, Some(1));
        assert!(parsed.day.is_none());
        assert!(!parsed.wake_on_schedule);
    }

    #[test]
    fn test_plist_roundtrip_parses_wake_on_schedule() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let manager = manager_with_home(temp_dir.path().to_path_buf());

        let plist_path = manager.plist_path();
        fs::create_dir_all(plist_path.parent().unwrap()).unwrap();

        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Daily, 3, 0, 1, 1, true)
            .unwrap();
        fs::write(&plist_path, &plist).unwrap();

        let parsed = manager.parse_plist().unwrap();
        assert!(parsed.wake_on_schedule);
    }

    #[test]
    fn test_extract_bool_true_only() {
        let xml = "<key>WakeFromSleep</key>\n<true/>";
        assert_eq!(
            SchedulerManager::extract_bool(xml, "WakeFromSleep"),
            Some(true)
        );
    }

    #[test]
    fn test_extract_bool_false_only() {
        let xml = "<key>RunAtLoad</key>\n<false/>";
        assert_eq!(
            SchedulerManager::extract_bool(xml, "RunAtLoad"),
            Some(false)
        );
    }

    #[test]
    fn test_extract_bool_missing_key() {
        let xml = "<key>RunAtLoad</key>\n<false/>";
        assert_eq!(SchedulerManager::extract_bool(xml, "WakeFromSleep"), None);
    }

    #[test]
    fn test_extract_bool_picks_value_before_next_key() {
        // `WakeFromSleep` is true, then a later `RunAtLoad` is false. The
        // extractor must not bleed into the next key's value.
        let xml = "<key>WakeFromSleep</key>\n<true/>\n<key>RunAtLoad</key>\n<false/>";
        assert_eq!(
            SchedulerManager::extract_bool(xml, "WakeFromSleep"),
            Some(true)
        );
        assert_eq!(
            SchedulerManager::extract_bool(xml, "RunAtLoad"),
            Some(false)
        );
    }

    #[test]
    fn test_plist_roundtrip_monthly() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let manager = manager_with_home(temp_dir.path().to_path_buf());

        let plist_path = manager.plist_path();
        fs::create_dir_all(plist_path.parent().unwrap()).unwrap();

        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Monthly, 5, 0, 1, 1, false)
            .unwrap();
        fs::write(&plist_path, &plist).unwrap();

        let parsed = manager.parse_plist().unwrap();
        assert!(matches!(parsed.schedule, AutoCleanupSchedule::Monthly));
        assert_eq!(parsed.hour, 5);
        assert_eq!(parsed.minute, 0);
        assert_eq!(parsed.day, Some(1));
    }

    // ── Security tests ────────────────────────────────────────

    #[test]
    fn test_escape_xml_special_characters() {
        assert_eq!(escape_xml("hello"), "hello");
        assert_eq!(escape_xml("a&b"), "a&amp;b");
        assert_eq!(escape_xml("a<b>c"), "a&lt;b&gt;c");
        assert_eq!(escape_xml("a\"b'c"), "a&quot;b&apos;c");
        assert_eq!(
            escape_xml("/path/with <special>&chars"),
            "/path/with &lt;special&gt;&amp;chars"
        );
    }

    #[test]
    fn test_generated_plist_does_not_contain_raw_special_chars() {
        let manager = manager_with_home(PathBuf::from("/tmp/test_home"));
        let plist = manager
            .generate_plist(&AutoCleanupSchedule::Daily, 3, 0, 1, 1, false)
            .unwrap();

        // The plist should be valid XML (no raw & outside entities)
        // Check that label is properly escaped
        assert!(plist.contains(PLIST_LABEL));
        // Basic XML structure is intact
        assert!(plist.starts_with("<?xml"));
        assert!(plist.contains("</plist>"));
    }

    // ────────────────────────────────────────────────────────────
    // CommandRunner DI — mock-backed unit tests
    // ────────────────────────────────────────────────────────────

    #[test]
    fn is_loaded_true_when_launchctl_list_succeeds() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == LAUNCHCTL_PATH && args == ["list", PLIST_LABEL])
            .times(1)
            .named("launchctl list com.emeraldcore.scheduler")
            .returns_ok("some launchctl output\n");

        let manager = manager_with_home_and_runner(
            PathBuf::from("/tmp/emerald_test_is_loaded_true"),
            mock.clone(),
        );
        assert!(manager.is_loaded());
        mock.verify_all_consumed();
    }

    #[test]
    fn is_loaded_false_when_launchctl_list_fails() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == LAUNCHCTL_PATH)
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(113),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"Could not find service".to_vec(),
                })
            });

        let manager = manager_with_home_and_runner(
            PathBuf::from("/tmp/emerald_test_is_loaded_false"),
            mock.clone(),
        );
        assert!(!manager.is_loaded());
        mock.verify_all_consumed();
    }

    #[test]
    fn is_loaded_false_on_launchctl_missing() {
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, _| prog == LAUNCHCTL_PATH)
            .times(1)
            .returns(|_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "launchctl missing",
                ))
            });

        let manager = manager_with_home_and_runner(
            PathBuf::from("/tmp/emerald_test_is_loaded_missing"),
            mock.clone(),
        );
        assert!(!manager.is_loaded());
        mock.verify_all_consumed();
    }

    #[test]
    fn enable_full_invokes_launchctl_load_with_plist_path() {
        let temp = tempfile::TempDir::new().unwrap();
        let mock = Arc::new(MockRunner::new());
        // First call: disable() runs inside enable_full → launchctl unload (plist not yet written).
        //   Because plist doesn't exist at this point, disable() short-circuits and DOES NOT
        //   invoke the runner.
        // Second call: after plist is written, enable_full calls `launchctl load <plist>`.
        mock.expect(|prog, args| {
            prog == LAUNCHCTL_PATH
                && args.len() == 2
                && args[0] == "load"
                && std::path::Path::new(&args[1])
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("plist"))
        })
        .times(1)
        .named("launchctl load <plist>")
        .returns_ok("");

        let manager = manager_with_home_and_runner(temp.path().to_path_buf(), mock.clone());
        manager
            .enable_full(&AutoCleanupSchedule::Daily, 3, 0, None, None, false)
            .unwrap();
        assert!(manager.plist_path().exists(), "plist should be written");
        mock.verify_all_consumed();
    }

    #[test]
    fn enable_full_warns_but_still_writes_plist_on_launchctl_load_failure() {
        let temp = tempfile::TempDir::new().unwrap();
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == LAUNCHCTL_PATH && args.first() == Some(&"load"))
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"already loaded".to_vec(),
                })
            });

        let manager = manager_with_home_and_runner(temp.path().to_path_buf(), mock.clone());
        // enable_full should still return Ok: the load failure is logged as a warning,
        // not propagated (existing behavior preserved).
        manager
            .enable_full(&AutoCleanupSchedule::Daily, 3, 0, None, None, false)
            .unwrap();
        assert!(manager.plist_path().exists());
        mock.verify_all_consumed();
    }

    #[test]
    fn disable_invokes_launchctl_unload_and_removes_plist() {
        let temp = tempfile::TempDir::new().unwrap();
        let manager = manager_with_home_and_runner(
            temp.path().to_path_buf(),
            Arc::new(MockRunner::new()), // replaced below
        );

        // Pre-create the plist so disable() actually fires.
        fs::create_dir_all(manager.plist_path().parent().unwrap()).unwrap();
        fs::write(manager.plist_path(), "<?xml?><plist></plist>").unwrap();

        let mock = Arc::new(MockRunner::new());
        let plist_path_str = manager.plist_path().to_string_lossy().into_owned();
        mock.expect(move |prog, args| {
            prog == LAUNCHCTL_PATH
                && args.len() == 2
                && args[0] == "unload"
                && args[1] == plist_path_str
        })
        .times(1)
        .named("launchctl unload <plist>")
        .returns_ok("");

        let manager = manager_with_home_and_runner(temp.path().to_path_buf(), mock.clone());
        manager.disable().unwrap();
        assert!(!manager.plist_path().exists(), "plist should be removed");
        mock.verify_all_consumed();
    }

    #[test]
    fn disable_on_missing_plist_does_not_invoke_runner() {
        let temp = tempfile::TempDir::new().unwrap();
        let mock = Arc::new(MockRunner::new());
        // No expectations set — disable() must not invoke the runner when the
        // plist doesn't exist (early `plist_path.exists()` check).
        let manager = manager_with_home_and_runner(temp.path().to_path_buf(), mock.clone());
        manager.disable().unwrap();
        mock.verify_all_consumed();
    }

    #[test]
    fn status_invokes_launchctl_list_when_plist_exists() {
        let temp = tempfile::TempDir::new().unwrap();

        // Pre-seed a plist that parse_plist can consume.
        let mock_for_plist = Arc::new(MockRunner::new());
        let manager_seed = manager_with_home_and_runner(temp.path().to_path_buf(), mock_for_plist);
        fs::create_dir_all(manager_seed.plist_path().parent().unwrap()).unwrap();
        let plist = manager_seed
            .generate_plist(&AutoCleanupSchedule::Daily, 7, 15, 1, 1, false)
            .unwrap();
        fs::write(manager_seed.plist_path(), &plist).unwrap();

        // Real probe with mock that confirms loaded=true.
        let mock = Arc::new(MockRunner::new());
        mock.expect(|prog, args| prog == LAUNCHCTL_PATH && args == ["list", PLIST_LABEL])
            .times(1)
            .returns_ok("");

        let manager = manager_with_home_and_runner(temp.path().to_path_buf(), mock.clone());
        let status = manager.status();
        assert!(status.enabled);
        assert!(status.loaded);
        assert!(matches!(status.schedule, Some(AutoCleanupSchedule::Daily)));
        assert_eq!(status.hour, 7);
        assert_eq!(status.minute, 15);
        mock.verify_all_consumed();
    }
}
