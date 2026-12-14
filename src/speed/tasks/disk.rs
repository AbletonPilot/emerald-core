use anyhow::{Context, Result};
use tracing::{info, warn};

use crate::speed::{OptimizationResult, OptimizationTask};
use crate::utils::command_runner::DISKUTIL_PATH;
use crate::utils::CommandRunner;

/// Verify the root volume via `diskutil verifyVolume /`.
///
/// On modern macOS, permissions repair is a no-op — only volume integrity is
/// meaningful. When `stdout` mentions an error but the exit status succeeded,
/// we still report success but surface the finding so the user knows to open
/// Disk Utility for the actual repair.
pub fn repair_disk_permissions(runner: &dyn CommandRunner) -> Result<OptimizationResult> {
    info!("Repairing disk permissions");

    let output = runner
        .run(DISKUTIL_PATH, &["verifyVolume", "/"])
        .context("Failed to execute 'diskutil verifyVolume /'")?;

    if !output.success {
        let stderr = output.stderr_str();
        warn!("diskutil verifyVolume failed: {}", stderr);
        return Ok(OptimizationResult::failure(
            OptimizationTask::RepairDiskPermissions,
            format!("Failed to verify disk: {stderr}"),
        ));
    }

    let stdout = output.stdout_str();

    if stdout.contains("error") || stdout.contains("Error") {
        return Ok(OptimizationResult::success(
            OptimizationTask::RepairDiskPermissions,
            "Disk verification found issues. Run Disk Utility for repairs".to_string(),
        ));
    }

    Ok(OptimizationResult::success(
        OptimizationTask::RepairDiskPermissions,
        "Disk verified successfully (permissions managed automatically by macOS)".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    fn out(stdout: &[u8], success: bool) -> CommandOutput {
        CommandOutput {
            status_code: Some(if success { 0 } else { 1 }),
            success,
            stdout: stdout.to_vec(),
            stderr: Vec::new(),
        }
    }

    #[test]
    fn repair_disk_permissions_success_on_clean_output() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == DISKUTIL_PATH && args == ["verifyVolume", "/"])
            .times(1)
            .named("diskutil verifyVolume /")
            .returns(|_, _| Ok(out(b"The volume Macintosh HD appears to be OK\n", true)));

        let res = repair_disk_permissions(&mock).unwrap();
        assert!(res.success);
        assert!(res.message.contains("verified successfully"));
        mock.verify_all_consumed();
    }

    #[test]
    fn repair_disk_permissions_flags_errors_in_stdout() {
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == DISKUTIL_PATH)
            .times(1)
            .returns(|_, _| Ok(out(b"Error: file system check exit code 8\n", true)));

        let res = repair_disk_permissions(&mock).unwrap();
        // Command succeeded but verification reported problems — surface as success-with-warning.
        assert!(res.success);
        assert!(res.message.contains("Run Disk Utility"));
        mock.verify_all_consumed();
    }

    #[test]
    fn repair_disk_permissions_failure_when_command_fails() {
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == DISKUTIL_PATH)
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"diskutil: volume not found".to_vec(),
                })
            });

        let res = repair_disk_permissions(&mock).unwrap();
        assert!(!res.success);
        assert!(res.message.contains("volume not found"));
        mock.verify_all_consumed();
    }
}
