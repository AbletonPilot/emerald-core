use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tracing::{info, warn};

use crate::speed::performance_helper::{HelperOperation, HelperTerminal};
use crate::speed::{OptimizationResult, OptimizationStatus, OptimizationTask};
use crate::utils::CommandRunner;

/// Free up RAM using `purge`.
///
/// `runner` lets tests stub the `purge` invocation; production wires
/// [`crate::utils::SystemCommandRunner`] via [`crate::speed::SpeedOptimizer`].
pub fn free_up_ram(runner: &dyn CommandRunner) -> Result<OptimizationResult> {
    free_up_ram_controlled(runner, &AtomicBool::new(false))
}

pub fn free_up_ram_controlled(
    runner: &dyn CommandRunner,
    cancelled: &AtomicBool,
) -> Result<OptimizationResult> {
    info!("Running Free Up RAM optimization");

    let before = used_memory_snapshot();

    // `purge` requires root — elevate via the admin prompt instead of failing
    // with "Operation not permitted".
    let response = match runner.run_performance_controlled(
        HelperOperation::FreeUpMemory,
        Duration::from_secs(15),
        cancelled,
    ) {
        Ok(output) => output,
        Err(error) => {
            let (status, message) = match error.kind() {
                std::io::ErrorKind::TimedOut => (
                    OptimizationStatus::TimedOut,
                    "Memory pressure request timed out",
                ),
                std::io::ErrorKind::Interrupted => (
                    OptimizationStatus::Cancelled,
                    "Memory pressure request cancelled",
                ),
                _ => (
                    OptimizationStatus::Failed,
                    "Memory pressure request could not be started",
                ),
            };
            return Ok(OptimizationResult::failure_with_status(
                OptimizationTask::FreeUpRAM,
                status,
                message.into(),
            ));
        }
    };

    if response.terminal != HelperTerminal::Completed {
        warn!("Memory pressure helper returned a non-completed terminal");
        let (status, message) = match response.terminal {
            HelperTerminal::Partial => (
                OptimizationStatus::Partial,
                "Memory pressure request completed only some required steps",
            ),
            HelperTerminal::PreStartCancelled | HelperTerminal::Cancelled => (
                OptimizationStatus::Cancelled,
                "Memory pressure request cancelled",
            ),
            HelperTerminal::TimedOut => (
                OptimizationStatus::TimedOut,
                "Memory pressure request timed out",
            ),
            HelperTerminal::PermissionDenied => (
                OptimizationStatus::PermissionDenied,
                "Administrator permission was denied",
            ),
            HelperTerminal::Failed => {
                (OptimizationStatus::Failed, "Memory pressure request failed")
            }
            HelperTerminal::Completed => unreachable!(),
        };
        return Ok(OptimizationResult::failure_with_status(
            OptimizationTask::FreeUpRAM,
            status,
            message.into(),
        )
        .with_performance_steps(response.steps));
    }

    for _ in 0..20 {
        if cancelled.load(Ordering::SeqCst) {
            return Ok(OptimizationResult::success(
                OptimizationTask::FreeUpRAM,
                "Memory pressure request completed; memory change was not measured".into(),
            )
            .with_performance_steps(response.steps));
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let result = match (before, used_memory_snapshot()) {
        (Some(before), Some(after)) => OptimizationResult::success_with_stats(
            OptimizationTask::FreeUpRAM,
            "Memory pressure request completed".into(),
            before,
            after,
        ),
        _ => OptimizationResult::success(
            OptimizationTask::FreeUpRAM,
            "Memory pressure request completed; memory change was not measured".into(),
        ),
    };
    Ok(result.with_performance_steps(response.steps))
}

fn used_memory_snapshot() -> Option<u64> {
    let system = sysinfo::System::new_all();
    (system.total_memory() > 0).then(|| system.used_memory())
}

#[cfg(all(test, not(feature = "app-store")))]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;

    #[test]
    fn free_up_ram_reports_failure_when_purge_exits_nonzero() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "admin_argv" && args == ["/usr/sbin/purge"])
            .times(1)
            .named("admin purge")
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"execution error: Not authorized. (-60005)".to_vec(),
                })
            });

        let res = free_up_ram(&mock).unwrap();
        assert!(!res.success);
        assert_eq!(res.task, OptimizationTask::FreeUpRAM);
        assert_eq!(res.message, "Administrator permission was denied");
        assert!(!res.message.contains("not permitted"));
        assert_eq!(
            serde_json::to_value(&res).unwrap()["status"],
            "permission_denied"
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn free_up_ram_does_not_misreport_an_unrelated_command_failure_as_denial() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "admin_argv" && args == ["/usr/sbin/purge"])
            .times(1)
            .returns(|_, _| {
                Ok(crate::utils::CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"unexpected memory failure at private path".to_vec(),
                })
            });

        let result = free_up_ram(&mock).unwrap();

        assert_eq!(result.status, OptimizationStatus::Failed);
        assert_eq!(result.message, "Memory pressure request failed");
        assert!(!result.message.contains("private path"));
        mock.verify_all_consumed();
    }

    #[test]
    fn free_up_ram_reports_launch_failure_without_private_detail() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "admin_argv" && args == ["/usr/sbin/purge"])
            .returns(|_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "purge missing",
                ))
            });

        let result = free_up_ram(&mock).expect("launch failures are task outcomes");
        assert!(!result.success);
        assert_eq!(
            result.message,
            "Memory pressure request could not be started"
        );
        assert!(!result.message.contains("purge missing"));
        assert_eq!(serde_json::to_value(&result).unwrap()["status"], "failed");
    }

    #[test]
    fn free_up_ram_reports_timeout_and_cancellation_truthfully() {
        for (kind, expected_status, expected_message) in [
            (
                std::io::ErrorKind::TimedOut,
                "timed_out",
                "Memory pressure request timed out",
            ),
            (
                std::io::ErrorKind::Interrupted,
                "cancelled",
                "Memory pressure request cancelled",
            ),
        ] {
            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "admin_argv" && args == ["/usr/sbin/purge"])
                .times(1)
                .returns(move |_, _| Err(std::io::Error::new(kind, "private command detail")));

            let result = free_up_ram(&mock).expect("control outcomes are returned");
            assert!(!result.success);
            assert_eq!(result.message, expected_message);
            assert_eq!(
                serde_json::to_value(&result).unwrap()["status"],
                expected_status
            );
            assert!(!result.message.contains("private command detail"));
            mock.verify_all_consumed();
        }
    }

    #[test]
    fn ram_result_distinguishes_measured_from_unmeasured_without_inventing_savings() {
        let measured = OptimizationResult::success_with_stats(
            OptimizationTask::FreeUpRAM,
            "Memory pressure request completed".into(),
            1_000,
            750,
        );
        let unmeasured = OptimizationResult::success(
            OptimizationTask::FreeUpRAM,
            "Memory pressure request completed; memory change was not measured".into(),
        );

        let measured_json = serde_json::to_value(&measured).unwrap();
        assert_eq!(measured_json["measurement"], "measured");
        assert_eq!(measured_json["freed"], 250);
        let unmeasured_json = serde_json::to_value(&unmeasured).unwrap();
        assert_eq!(unmeasured_json["measurement"], "unmeasured");
        assert!(unmeasured.freed.is_none());
    }

    #[test]
    fn repeated_ram_results_use_only_each_runs_observations() {
        let first = OptimizationResult::success_with_stats(
            OptimizationTask::FreeUpRAM,
            "Memory pressure request completed".into(),
            1_000,
            700,
        );
        let second = OptimizationResult::success_with_stats(
            OptimizationTask::FreeUpRAM,
            "Memory pressure request completed".into(),
            650,
            725,
        );

        assert_eq!(first.freed, Some(300));
        assert_eq!(second.before, Some(650));
        assert_eq!(second.after, Some(725));
        assert_eq!(second.freed, Some(0), "the prior run must not leak savings");
        assert_eq!(
            serde_json::to_value(&second).unwrap()["measurement"],
            "measured"
        );
    }

    #[test]
    fn pre_cancelled_ram_run_does_not_invoke_purge() {
        let mock = MockRunner::new();
        let cancelled = AtomicBool::new(true);

        let result = free_up_ram_controlled(&mock, &cancelled).unwrap();

        assert_eq!(result.status, OptimizationStatus::Cancelled);
        assert!(!result.success);
        assert_eq!(
            result.measurement,
            crate::speed::MeasurementStatus::Unmeasured
        );
    }
}
