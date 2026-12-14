//! Security posture tip rule — Gatekeeper, Firewall, malware scan reminder.

use crate::tips::{Tip, TipCategory, TipPriority};
use crate::utils::CommandRunner;

/// Evaluate Gatekeeper + Firewall state and always append a malware-scan nudge.
///
/// `runner` lets unit tests stub out `spctl` / `defaults` without shelling out.
pub fn check(runner: &dyn CommandRunner, tips: &mut Vec<Tip>, score: &mut i32) {
    if let Ok(output) = runner.run("spctl", &["--status"]) {
        let combined = format!("{}{}", output.stdout_str(), output.stderr_str());
        if combined.contains("disabled") {
            *score -= 20;
            tips.push(Tip {
                category: TipCategory::Security,
                priority: TipPriority::Critical,
                title: "Gatekeeper is disabled".into(),
                description:
                    "macOS Gatekeeper is disabled, allowing unverified apps to run. This is a security risk."
                        .into(),
                action: "sudo spctl --master-enable".into(),
            });
        }
    }

    if let Ok(output) = runner.run(
        "defaults",
        &["read", "/Library/Preferences/com.apple.alf", "globalstate"],
    ) {
        if output.success {
            let stdout = output.stdout_str();
            if stdout.trim() == "0" {
                *score -= 10;
                tips.push(Tip {
                    category: TipCategory::Security,
                    priority: TipPriority::High,
                    title: "Firewall is disabled".into(),
                    description:
                        "The macOS firewall is turned off. Enabling it adds a layer of network protection."
                            .into(),
                    action: "Open System Settings > Network > Firewall".into(),
                });
            }
        }
    }

    tips.push(Tip {
        category: TipCategory::Security,
        priority: TipPriority::Low,
        title: "Run a malware scan".into(),
        description: "Regular malware scans help catch threats early. No recent scan detected."
            .into(),
        action: "emerald-core protection".into(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    #[test]
    fn gatekeeper_disabled_pushes_critical_tip_and_deducts_20() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "spctl" && args == ["--status"])
            .times(1)
            .named("spctl --status → disabled")
            .returns_ok("assessments disabled\n");
        // defaults call for firewall — return "1" (enabled) to isolate the Gatekeeper deduction.
        mock.expect(|prog, args| prog == "defaults" && args[0] == "read")
            .times(1)
            .returns_ok("1\n");

        let mut tips = Vec::new();
        let mut score: i32 = 100;
        check(&mock, &mut tips, &mut score);

        assert_eq!(
            score, 80,
            "Gatekeeper deducts 20 (Firewall on → no deduction)"
        );
        assert!(tips.iter().any(|t| t.title == "Gatekeeper is disabled"));
        // Always-appended malware-scan nudge.
        assert!(tips.iter().any(|t| t.title == "Run a malware scan"));
        mock.verify_all_consumed();
    }

    #[test]
    fn firewall_disabled_pushes_high_tip_and_deducts_10() {
        let mock = MockRunner::new();
        // spctl reports enabled → no Gatekeeper tip.
        mock.expect(|prog, _| prog == "spctl")
            .times(1)
            .returns_ok("assessments enabled\n");
        mock.expect(|prog, args| prog == "defaults" && args[0] == "read")
            .times(1)
            .named("defaults read alf globalstate → 0")
            .returns_ok("0\n");

        let mut tips = Vec::new();
        let mut score: i32 = 100;
        check(&mock, &mut tips, &mut score);

        assert_eq!(score, 90);
        assert!(tips.iter().any(|t| t.title == "Firewall is disabled"));
        assert!(!tips.iter().any(|t| t.title == "Gatekeeper is disabled"));
        mock.verify_all_consumed();
    }

    #[test]
    fn both_enabled_only_emits_malware_scan_nudge() {
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == "spctl")
            .times(1)
            .returns_ok("assessments enabled");
        mock.expect(|prog, _| prog == "defaults")
            .times(1)
            .returns_ok("1");

        let mut tips = Vec::new();
        let mut score: i32 = 100;
        check(&mock, &mut tips, &mut score);

        assert_eq!(score, 100);
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].title, "Run a malware scan");
        mock.verify_all_consumed();
    }

    #[test]
    fn spctl_missing_still_emits_malware_scan_nudge() {
        // When spctl / defaults are unavailable (io error), the rule must
        // still emit the always-on malware-scan nudge without panicking.
        let mock = MockRunner::new();
        mock.expect(|_, _| true).times(2).returns(|_, _| {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "binary missing",
            ))
        });

        let mut tips = Vec::new();
        let mut score: i32 = 100;
        check(&mock, &mut tips, &mut score);

        assert_eq!(score, 100);
        assert_eq!(tips.len(), 1);
        assert_eq!(tips[0].title, "Run a malware scan");
        mock.verify_all_consumed();
    }

    #[test]
    fn defaults_command_failure_does_not_deduct() {
        // defaults returns nonzero (e.g., when plist missing) → skip firewall
        // deduction entirely; not treat silence as "firewall off".
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == "spctl")
            .times(1)
            .returns_ok("assessments enabled");
        mock.expect(|prog, _| prog == "defaults")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"plist not found".to_vec(),
                })
            });

        let mut tips = Vec::new();
        let mut score: i32 = 100;
        check(&mock, &mut tips, &mut score);

        assert_eq!(
            score, 100,
            "failed defaults must not be treated as 'firewall off'"
        );
        assert!(!tips.iter().any(|t| t.title == "Firewall is disabled"));
        mock.verify_all_consumed();
    }
}
