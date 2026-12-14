use anyhow::{Context, Result};
use tracing::{info, warn};

use crate::speed::{OptimizationResult, OptimizationTask};
use crate::utils::CommandRunner;

/// Thin Time Machine local snapshots on `/`, keeping the 3 most recent.
///
/// Strategy:
/// 1. `tmutil listlocalsnapshots /` → parse lines containing `com.apple.TimeMachine`.
/// 2. If ≤3 snapshots exist, keep all (safety floor).
/// 3. Otherwise, delete every snapshot except the last 3, one at a time via
///    `tmutil deletelocalsnapshots <date>`.
///
/// Snapshot labels are validated (digits/dashes, ≤30 chars) before being fed
/// to `tmutil` to prevent shell-like injection via rogue `listlocalsnapshots`
/// output.
pub fn thin_time_machine_snapshots(runner: &dyn CommandRunner) -> Result<OptimizationResult> {
    info!("Thinning Time Machine snapshots");

    let output = runner
        .run("tmutil", &["listlocalsnapshots", "/"])
        .context("Failed to execute 'tmutil listlocalsnapshots /'")?;

    if !output.success {
        let stderr = output.stderr_str();
        warn!("tmutil listlocalsnapshots failed: {}", stderr);
        return Ok(OptimizationResult::failure(
            OptimizationTask::ThinTimeMachineSnapshots,
            format!("Failed to list Time Machine snapshots: {stderr}"),
        ));
    }

    let stdout = output.stdout_str();
    let snapshots: Vec<&str> = stdout
        .lines()
        .filter(|line| line.contains("com.apple.TimeMachine"))
        .collect();

    if snapshots.is_empty() {
        return Ok(OptimizationResult::success(
            OptimizationTask::ThinTimeMachineSnapshots,
            "No local Time Machine snapshots found".to_string(),
        ));
    }

    if snapshots.len() <= 3 {
        return Ok(OptimizationResult::success(
            OptimizationTask::ThinTimeMachineSnapshots,
            format!(
                "Found {} snapshot(s), keeping all (recommended minimum: 3)",
                snapshots.len()
            ),
        ));
    }

    let to_delete = &snapshots[..snapshots.len() - 3];
    let mut deleted = 0;
    let mut failed = 0;

    for snapshot in to_delete {
        let date_part = snapshot
            .trim()
            .strip_prefix("com.apple.TimeMachine.")
            .and_then(|s| s.strip_suffix(".local").or(Some(s)));
        if let Some(date_part) = date_part {
            let is_valid_date =
                date_part.len() <= 30 && date_part.chars().all(|c| c.is_ascii_digit() || c == '-');
            if !is_valid_date {
                warn!("Skipping snapshot with invalid date format: {}", date_part);
                continue;
            }

            // Needs root. date_part is validated above (digits + hyphens only),
            // so it is safe to interpolate into the elevated shell command.
            let delete_output = runner
                .run_admin(&format!("tmutil deletelocalsnapshots {date_part}"))
                .context("Failed to execute 'tmutil deletelocalsnapshots'")?;

            if delete_output.success {
                deleted += 1;
                info!("Deleted snapshot: {}", date_part);
            } else {
                failed += 1;
                warn!("Failed to delete snapshot: {}", date_part);
            }
        }
    }

    // A destructive operation that partially (or fully) failed must NOT be
    // reported as a success — surface the failure count so the caller/user
    // knows snapshots remain (admin rights required, or a snapshot is in use).
    if failed > 0 {
        return Ok(OptimizationResult::failure(
            OptimizationTask::ThinTimeMachineSnapshots,
            format!(
                "Deleted {deleted} snapshot(s); {failed} could not be removed (admin rights required or snapshot in use)"
            ),
        ));
    }

    if deleted == 0 {
        return Ok(OptimizationResult::success(
            OptimizationTask::ThinTimeMachineSnapshots,
            format!("Found {} snapshot(s), nothing to remove", snapshots.len()),
        ));
    }

    Ok(OptimizationResult::success(
        OptimizationTask::ThinTimeMachineSnapshots,
        format!(
            "Deleted {} old snapshot(s), kept {} most recent",
            deleted,
            snapshots.len() - deleted
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    fn listing(lines: &[&str]) -> CommandOutput {
        let mut body = String::from("Snapshots for volume group containing disk /:\n");
        for l in lines {
            body.push_str(l);
            body.push('\n');
        }
        CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: body.into_bytes(),
            stderr: Vec::new(),
        }
    }

    fn ok_empty() -> CommandOutput {
        CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }

    #[test]
    fn thin_reports_no_snapshots_when_list_empty() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "tmutil" && args == ["listlocalsnapshots", "/"])
            .times(1)
            .named("list")
            .returns(|_, _| Ok(listing(&[])));

        let res = thin_time_machine_snapshots(&mock).unwrap();
        assert!(res.success);
        assert!(res.message.contains("No local Time Machine snapshots"));
        mock.verify_all_consumed();
    }

    #[test]
    fn thin_keeps_all_when_three_or_fewer() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "tmutil" && args[0] == "listlocalsnapshots")
            .times(1)
            .returns(|_, _| {
                Ok(listing(&[
                    "com.apple.TimeMachine.2026-01-01-010101.local",
                    "com.apple.TimeMachine.2026-01-02-020202.local",
                    "com.apple.TimeMachine.2026-01-03-030303.local",
                ]))
            });
        // Deletion MUST NOT be invoked — enforced implicitly by `unexpected call`.

        let res = thin_time_machine_snapshots(&mock).unwrap();
        assert!(res.success);
        assert!(res.message.contains("keeping all"));
        mock.verify_all_consumed();
    }

    #[test]
    fn thin_deletes_oldest_and_keeps_three_most_recent() {
        let mock = MockRunner::new();
        mock.expect(|_, args| args[0] == "listlocalsnapshots")
            .times(1)
            .returns(|_, _| {
                // 5 snapshots → 2 should be deleted (oldest 2), 3 kept.
                Ok(listing(&[
                    "com.apple.TimeMachine.2026-01-01-010101.local",
                    "com.apple.TimeMachine.2026-01-02-020202.local",
                    "com.apple.TimeMachine.2026-01-03-030303.local",
                    "com.apple.TimeMachine.2026-01-04-040404.local",
                    "com.apple.TimeMachine.2026-01-05-050505.local",
                ]))
            });
        // Two deletelocalsnapshots calls (now elevated) — both succeed.
        mock.expect(|prog, args| {
            prog == "admin" && args[0].starts_with("tmutil deletelocalsnapshots")
        })
        .times(2)
        .named("admin delete")
        .returns(|_, _| Ok(ok_empty()));

        let res = thin_time_machine_snapshots(&mock).unwrap();
        assert!(res.success);
        assert!(
            res.message.contains("Deleted 2 old snapshot(s), kept 3"),
            "unexpected message: {}",
            res.message
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn thin_skips_malformed_date_without_invoking_delete() {
        let mock = MockRunner::new();
        mock.expect(|_, args| args[0] == "listlocalsnapshots")
            .times(1)
            .returns(|_, _| {
                Ok(listing(&[
                    // First line parses to a bogus "date" containing letters — must be refused.
                    "com.apple.TimeMachine.ABC$DEF.local",
                    "com.apple.TimeMachine.2026-01-02-020202.local",
                    "com.apple.TimeMachine.2026-01-03-030303.local",
                    "com.apple.TimeMachine.2026-01-04-040404.local",
                ]))
            });
        // Only one valid deletable date (index 0 of the 4) → but that date is invalid,
        // so zero deletelocalsnapshots calls should fire.

        let res = thin_time_machine_snapshots(&mock).unwrap();
        // The only deletable candidate was malformed and skipped — nothing was
        // attempted, so this is a clean no-op (not a failure).
        assert!(res.success);
        assert!(
            res.message.contains("nothing to remove"),
            "unexpected message: {}",
            res.message
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn thin_reports_failure_on_partial_delete_failure() {
        // 5 snapshots → 2 to delete. One delete succeeds, one fails → the whole
        // task must report failure (not a false success), naming the count.
        let mock = MockRunner::new();
        mock.expect(|_, args| args[0] == "listlocalsnapshots")
            .times(1)
            .returns(|_, _| {
                Ok(listing(&[
                    "com.apple.TimeMachine.2026-01-01-010101.local",
                    "com.apple.TimeMachine.2026-01-02-020202.local",
                    "com.apple.TimeMachine.2026-01-03-030303.local",
                    "com.apple.TimeMachine.2026-01-04-040404.local",
                    "com.apple.TimeMachine.2026-01-05-050505.local",
                ]))
            });
        // First elevated delete succeeds, second fails.
        mock.expect(|prog, args| prog == "admin" && args[0].contains("2026-01-01"))
            .times(1)
            .returns(|_, _| Ok(ok_empty()));
        mock.expect(|prog, args| prog == "admin" && args[0].contains("2026-01-02"))
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"snapshot in use".to_vec(),
                })
            });

        let res = thin_time_machine_snapshots(&mock).unwrap();
        assert!(!res.success, "partial failure must not report success");
        assert!(
            res.message.contains("1 could not be removed"),
            "msg: {}",
            res.message
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn thin_reports_failure_when_list_command_fails() {
        let mock = MockRunner::new();
        mock.expect(|_, args| args[0] == "listlocalsnapshots")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"tmutil: not permitted".to_vec(),
                })
            });

        let res = thin_time_machine_snapshots(&mock).unwrap();
        assert!(!res.success);
        assert!(res.message.contains("not permitted"));
        mock.verify_all_consumed();
    }
}
