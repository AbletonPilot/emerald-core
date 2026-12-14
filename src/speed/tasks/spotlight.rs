use anyhow::{Context, Result};
use tracing::{info, warn};

use crate::speed::{OptimizationResult, OptimizationTask};
use crate::utils::CommandRunner;

/// Reindex Spotlight by erasing-and-rebuilding the metadata store on `/`.
pub fn reindex_spotlight(runner: &dyn CommandRunner) -> Result<OptimizationResult> {
    info!("Reindexing Spotlight");

    // `mdutil -E /` on the boot volume requires root.
    let output = runner
        .run_admin("mdutil -E /")
        .context("Failed to execute 'mdutil -E /'")?;

    if !output.success {
        let stderr = output.stderr_str();
        warn!("mdutil failed: {}", stderr);
        return Ok(OptimizationResult::failure(
            OptimizationTask::ReindexSpotlight,
            format!("Failed to reindex Spotlight: {stderr}"),
        ));
    }

    Ok(OptimizationResult::success(
        OptimizationTask::ReindexSpotlight,
        "Spotlight reindexing initiated (may take several minutes to complete)".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    #[test]
    fn reindex_spotlight_success() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "admin" && args == ["mdutil -E /"])
            .times(1)
            .named("admin mdutil -E /")
            .returns_ok("");

        let res = reindex_spotlight(&mock).unwrap();
        assert!(res.success);
        assert_eq!(res.task, OptimizationTask::ReindexSpotlight);
        mock.verify_all_consumed();
    }

    #[test]
    fn reindex_spotlight_surfaces_stderr_on_failure() {
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == "admin")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"mdutil: Error: unable to erase".to_vec(),
                })
            });

        let res = reindex_spotlight(&mock).unwrap();
        assert!(!res.success);
        assert!(res.message.contains("unable to erase"));
        mock.verify_all_consumed();
    }
}
