//! macOS system notifications for update availability.
//!
//! Uses `osascript` to post notifications — works on all macOS versions
//! without requiring `UNUserNotificationCenter` entitlements.
//! The Swift GUI layer can later replace this with native `UNUserNotificationCenter`.

use tracing::{debug, warn};

use crate::utils::command_runner::OSASCRIPT_PATH;
use crate::utils::CommandRunner;

/// Send a macOS notification about available app updates.
///
/// - `runner`: the [`CommandRunner`] used to shell out to `osascript`. Tests
///   inject a mock; production passes [`crate::utils::SystemCommandRunner`].
/// - `count`: number of updatable apps
/// - `app_names`: first few app names for the subtitle (truncated to 3)
///
/// Returns `true` if the notification was posted successfully.
pub fn send_update_notification(
    runner: &dyn CommandRunner,
    count: usize,
    app_names: &[String],
) -> bool {
    if count == 0 {
        return false;
    }

    let title = format!(
        "Emerald Core — {} Update{} Available",
        count,
        if count == 1 { "" } else { "s" }
    );

    let subtitle = if app_names.is_empty() {
        String::new()
    } else {
        let display: Vec<&str> = app_names.iter().take(3).map(|s| s.as_str()).collect();
        if app_names.len() > 3 {
            format!("{} and {} more", display.join(", "), app_names.len() - 3)
        } else {
            display.join(", ")
        }
    };

    let body = "Open Emerald to review and install updates.";

    let script = build_notification_script(&title, &subtitle, body);

    debug!("Posting update notification: {} app(s)", count);

    match runner.run(OSASCRIPT_PATH, &["-e", &script]) {
        Ok(output) if output.success => {
            debug!("Update notification posted successfully");
            true
        }
        Ok(output) => {
            let stderr = output.stderr_str();
            warn!("osascript notification failed: {}", stderr.trim());
            false
        }
        Err(e) => {
            warn!("Failed to run osascript for notification: {}", e);
            false
        }
    }
}

/// Build an AppleScript `display notification` command.
///
/// All string values are escaped for AppleScript quoting.
fn build_notification_script(title: &str, subtitle: &str, body: &str) -> String {
    let escaped_title = escape_applescript(title);
    let escaped_body = escape_applescript(body);

    if subtitle.is_empty() {
        format!(r#"display notification "{escaped_body}" with title "{escaped_title}""#)
    } else {
        let escaped_sub = escape_applescript(subtitle);
        format!(
            r#"display notification "{escaped_body}" with title "{escaped_title}" subtitle "{escaped_sub}""#
        )
    }
}

/// Escape special characters for AppleScript string literals.
fn escape_applescript(input: &str) -> String {
    input.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_notification_script_with_subtitle() {
        let script = build_notification_script("Title", "Sub", "Body text");
        assert!(script.contains(r#"with title "Title""#));
        assert!(script.contains(r#"subtitle "Sub""#));
        assert!(script.contains(r#"display notification "Body text""#));
    }

    #[test]
    fn test_build_notification_script_without_subtitle() {
        let script = build_notification_script("Title", "", "Body");
        assert!(script.contains(r#"with title "Title""#));
        assert!(!script.contains("subtitle"));
    }

    #[test]
    fn test_escape_applescript() {
        assert_eq!(escape_applescript(r#"hello "world""#), r#"hello \"world\""#);
        assert_eq!(escape_applescript(r"back\slash"), r"back\\slash");
        assert_eq!(escape_applescript("normal"), "normal");
    }

    #[test]
    fn test_send_update_notification_zero_count() {
        // Should return false immediately without posting — runner must not be invoked.
        use crate::utils::command_runner::mock::MockRunner;
        let mock = MockRunner::new();
        assert!(!send_update_notification(&mock, 0, &[]));
        mock.verify_all_consumed();
    }

    #[test]
    fn test_send_update_notification_invokes_osascript() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        let mock = MockRunner::new();
        mock.expect(|prog, args| {
            prog == OSASCRIPT_PATH
                && args.len() == 2
                && args[0] == "-e"
                && args[1].contains("2 Updates Available")
                && args[1].contains("Firefox, Chrome")
        })
        .times(1)
        .named("osascript -e <script>")
        .returns(|_, _| {
            Ok(CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        });

        let names = vec!["Firefox".to_string(), "Chrome".to_string()];
        assert!(send_update_notification(&mock, 2, &names));
        mock.verify_all_consumed();
    }

    #[test]
    fn test_send_update_notification_reports_failure_on_osascript_error() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        let mock = MockRunner::new();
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

        assert!(!send_update_notification(&mock, 1, &["Foo".to_string()]));
        mock.verify_all_consumed();
    }

    #[test]
    fn test_notification_title_singular() {
        let script = build_notification_script(
            "Emerald Core — 1 Update Available",
            "Firefox",
            "Open Emerald to review and install updates.",
        );
        assert!(script.contains("1 Update Available"));
        assert!(script.contains("Firefox"));
    }

    #[test]
    fn test_notification_title_plural() {
        let script = build_notification_script(
            "Emerald Core — 3 Updates Available",
            "Firefox, Chrome, Slack",
            "Open Emerald to review and install updates.",
        );
        assert!(script.contains("3 Updates Available"));
    }

    #[test]
    fn test_subtitle_truncation_logic() {
        let names: Vec<String> = vec![
            "Firefox".into(),
            "Chrome".into(),
            "Slack".into(),
            "Zoom".into(),
            "VSCode".into(),
        ];

        // Simulate the subtitle logic from send_update_notification
        let display: Vec<&str> = names.iter().take(3).map(|s| s.as_str()).collect();
        let subtitle = format!("{} and {} more", display.join(", "), names.len() - 3);

        assert_eq!(subtitle, "Firefox, Chrome, Slack and 2 more");
    }
}
