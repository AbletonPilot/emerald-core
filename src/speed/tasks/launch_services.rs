use std::path::Path;

use anyhow::{Context, Result};
use tracing::{info, warn};

use crate::speed::{OptimizationResult, OptimizationTask};
use crate::utils::CommandRunner;

const LSREGISTER_PATH: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

/// Rebuild the Launch Services database via `lsregister -r -domain …`.
///
/// Fixes issues with wrong default apps, duplicate "Open With" entries, and
/// missing file associations.
pub fn rebuild_launch_services(runner: &dyn CommandRunner) -> Result<OptimizationResult> {
    rebuild_launch_services_at(runner, Path::new(LSREGISTER_PATH))
}

/// Test-visible variant that accepts an explicit `lsregister` path.
///
/// The existence check serves as a macOS-version guard; in unit tests we can
/// point it at a real or fake path under a `tempfile::TempDir` to exercise
/// both branches without depending on the host filesystem.
pub(crate) fn rebuild_launch_services_at(
    runner: &dyn CommandRunner,
    lsregister: &Path,
) -> Result<OptimizationResult> {
    info!("Rebuilding Launch Services database");

    if !lsregister.exists() {
        warn!("lsregister binary not found at {:?}", lsregister);
        return Ok(OptimizationResult::failure(
            OptimizationTask::RebuildLaunchServices,
            "lsregister binary not found — unsupported macOS version?".to_string(),
        ));
    }

    let lsregister_str = lsregister
        .to_str()
        .context("lsregister path contains non-UTF-8 bytes")?;

    let output = runner
        .run(
            lsregister_str,
            // NB: `-kill` was REMOVED from lsregister in recent macOS ("The
            // -kill option has been removed because it was dangerous and no
            // longer useful") and makes the whole command fail. `-r` (recursive
            // re-register) rebuilds the database without it.
            &[
                "-r", "-domain", "local", "-domain", "system", "-domain", "user",
            ],
        )
        .context("Failed to execute lsregister")?;

    // Partial-failure detection: not feasible, by design of lsregister.
    //
    // Empirically (macOS 15, verified 2026-06): lsregister exits 0 with EMPTY
    // stderr for any per-domain problem — an invalid/unwritable domain, or a
    // domain it lacks privileges for, is silently skipped. It only returns
    // non-zero (255 + a usage dump) for an unrecognised *flag*. So there is no
    // stderr diagnostic to parse for partial success: checking `output.success`
    // is the only signal lsregister actually provides. (Adding stderr parsing
    // would detect nothing real and risk false positives.)
    //
    // We also run unprivileged on purpose: the per-user `user` domain — the one
    // that fixes this user's "Open With" menus — needs no root, and that is the
    // high-value case. The system/local domains are best-effort; forcing an
    // admin prompt for a routine reindex would be worse UX than the gap it closes.
    if !output.success {
        let stderr = output.stderr_str();
        warn!("lsregister failed: {}", stderr);
        return Ok(OptimizationResult::failure(
            OptimizationTask::RebuildLaunchServices,
            format!("Failed to rebuild Launch Services: {stderr}"),
        ));
    }

    Ok(OptimizationResult::success(
        OptimizationTask::RebuildLaunchServices,
        "Launch Services database rebuilt. \"Open With\" menus will update shortly.".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    #[test]
    fn rebuild_launch_services_success() {
        let dir = tempfile::TempDir::new().unwrap();
        let fake_lsregister = dir.path().join("lsregister");
        std::fs::write(&fake_lsregister, b"").unwrap();

        let mock = MockRunner::new();
        let expected = fake_lsregister.to_str().unwrap().to_string();
        mock.expect(move |prog, args| {
            prog == expected
                && args
                    == [
                        "-r", "-domain", "local", "-domain", "system", "-domain", "user",
                    ]
        })
        .times(1)
        .named("lsregister")
        .returns_ok("");

        let res = rebuild_launch_services_at(&mock, &fake_lsregister).unwrap();
        assert!(res.success);
        assert_eq!(res.task, OptimizationTask::RebuildLaunchServices);
        mock.verify_all_consumed();
    }

    #[test]
    fn rebuild_launch_services_fails_gracefully_when_binary_missing() {
        let mock = MockRunner::new();
        // Pass a path we know doesn't exist — runner must NOT be invoked.
        let res =
            rebuild_launch_services_at(&mock, Path::new("/nonexistent/lsregister-xyz")).unwrap();
        assert!(!res.success);
        assert!(res.message.contains("not found"));
        mock.verify_all_consumed();
    }

    #[test]
    fn rebuild_launch_services_surfaces_stderr_on_command_failure() {
        let dir = tempfile::TempDir::new().unwrap();
        let fake_lsregister = dir.path().join("lsregister");
        std::fs::write(&fake_lsregister, b"").unwrap();

        let mock = MockRunner::new();
        mock.expect(|_, args| args.contains(&"-r"))
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(2),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"lsregister: permission denied".to_vec(),
                })
            });

        let res = rebuild_launch_services_at(&mock, &fake_lsregister).unwrap();
        assert!(!res.success);
        assert!(res.message.contains("permission denied"));
        mock.verify_all_consumed();
    }
}
