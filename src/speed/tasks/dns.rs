use anyhow::Result;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use tracing::info;

use crate::speed::performance_helper::{HelperOperation, HelperTerminal};
use crate::speed::{OptimizationResult, OptimizationStatus, OptimizationTask};
use crate::utils::CommandRunner;

/// Flush DNS cache by running `dscacheutil -flushcache` and kicking
/// `mDNSResponder` with `SIGHUP`.
///
/// Both allowlisted commands must succeed for the operation to be reported as
/// complete. Command detail remains private; the public result exposes only a
/// typed denial or generic failure.
pub fn flush_dns_cache(runner: &dyn CommandRunner) -> Result<OptimizationResult> {
    flush_dns_cache_controlled(runner, &AtomicBool::new(false))
}

pub fn flush_dns_cache_controlled(
    runner: &dyn CommandRunner,
    cancelled: &AtomicBool,
) -> Result<OptimizationResult> {
    info!("Flushing DNS cache");

    let response = match runner.run_performance_controlled(
        HelperOperation::FlushDnsCache,
        Duration::from_secs(15),
        cancelled,
    ) {
        Ok(response) => response,
        Err(_) => {
            return Ok(OptimizationResult::failure_with_status(
                OptimizationTask::FlushDNSCache,
                OptimizationStatus::Failed,
                "DNS cache flush helper was unavailable".into(),
            ));
        }
    };
    let (status, message) = match response.terminal {
        HelperTerminal::Completed => (
            OptimizationStatus::Completed,
            "DNS cache flushed and mDNSResponder restarted",
        ),
        HelperTerminal::Partial => (
            OptimizationStatus::Partial,
            "DNS cache flush completed only some required steps",
        ),
        HelperTerminal::PreStartCancelled | HelperTerminal::Cancelled => {
            (OptimizationStatus::Cancelled, "DNS cache flush cancelled")
        }
        HelperTerminal::TimedOut => (OptimizationStatus::TimedOut, "DNS cache flush timed out"),
        HelperTerminal::PermissionDenied => (
            OptimizationStatus::PermissionDenied,
            "Administrator permission was denied",
        ),
        HelperTerminal::Failed => (OptimizationStatus::Failed, "DNS cache flush failed"),
    };
    let result = if status == OptimizationStatus::Completed {
        OptimizationResult::success(OptimizationTask::FlushDNSCache, message.into())
    } else {
        OptimizationResult::failure_with_status(
            OptimizationTask::FlushDNSCache,
            status,
            message.into(),
        )
    };
    Ok(result.with_performance_steps(response.steps))
}

#[cfg(all(test, not(feature = "app-store")))]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    fn ok() -> CommandOutput {
        CommandOutput {
            status_code: Some(0),
            success: true,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }

    fn err(stderr: &[u8]) -> CommandOutput {
        CommandOutput {
            status_code: Some(1),
            success: false,
            stdout: Vec::new(),
            stderr: stderr.to_vec(),
        }
    }

    #[test]
    fn flush_dns_uses_only_the_two_allowlisted_privileged_argv_commands() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| {
            prog == "admin_argv" && args == ["/usr/bin/dscacheutil", "-flushcache"]
        })
        .times(1)
        .named("fixed dscacheutil argv")
        .returns(|_, _| Ok(ok()));
        mock.expect(|prog, args| {
            prog == "admin_argv" && args == ["/usr/bin/killall", "-HUP", "mDNSResponder"]
        })
        .times(1)
        .named("fixed mDNSResponder argv")
        .returns(|_, _| Ok(ok()));

        let res = flush_dns_cache(&mock).unwrap();
        assert!(res.success);
        assert!(res.message.contains("mDNSResponder restarted"));
        mock.verify_all_consumed();
    }

    #[test]
    fn flush_dns_reports_timeout_as_a_task_result() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| {
            prog == "admin_argv" && args == ["/usr/bin/dscacheutil", "-flushcache"]
        })
        .times(1)
        .named("timed out dscacheutil")
        .returns(|_, _| {
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "private command detail",
            ))
        });

        let res = flush_dns_cache(&mock).expect("timeouts are typed task outcomes");
        assert!(!res.success);
        assert_eq!(res.message, "DNS cache flush timed out");
        assert!(!res.message.contains("private command detail"));
        assert_eq!(serde_json::to_value(&res).unwrap()["status"], "timed_out");
        mock.verify_all_consumed();
    }

    #[test]
    fn flush_dns_reports_cancellation_as_a_task_result() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| {
            prog == "admin_argv" && args == ["/usr/bin/dscacheutil", "-flushcache"]
        })
        .times(1)
        .named("cancelled dscacheutil")
        .returns(|_, _| {
            Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "private command detail",
            ))
        });

        let res = flush_dns_cache(&mock).expect("cancellation is a typed task outcome");
        assert!(!res.success);
        assert_eq!(res.message, "DNS cache flush cancelled");
        assert!(!res.message.contains("private command detail"));
        assert_eq!(serde_json::to_value(&res).unwrap()["status"], "cancelled");
        mock.verify_all_consumed();
    }

    #[test]
    fn flush_dns_reports_user_cancel_separately_from_permission_denial() {
        let mock = MockRunner::new();
        // e.g. the user cancels the admin prompt, or the command errors.
        mock.expect(|prog, args| {
            prog == "admin_argv" && args == ["/usr/bin/dscacheutil", "-flushcache"]
        })
        .times(1)
        .named("admin dns flush (denied)")
        .returns(|_, _| Ok(err(b"execution error: User canceled. (-128)")));

        let res = flush_dns_cache(&mock).unwrap();
        assert!(!res.success);
        assert_eq!(res.message, "DNS cache flush cancelled");
        assert!(!res.message.contains("User canceled"));
        assert_eq!(serde_json::to_value(&res).unwrap()["status"], "cancelled");
        mock.verify_all_consumed();
    }

    #[test]
    fn second_step_timeout_reports_partial_completion_and_both_postconditions() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| {
            prog == "admin_argv" && args == ["/usr/bin/dscacheutil", "-flushcache"]
        })
        .times(1)
        .returns(|_, _| Ok(ok()));
        mock.expect(|prog, args| {
            prog == "admin_argv" && args == ["/usr/bin/killall", "-HUP", "mDNSResponder"]
        })
        .times(1)
        .returns(|_, _| {
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "private detail",
            ))
        });

        let result = flush_dns_cache(&mock).unwrap();

        assert_eq!(result.status, OptimizationStatus::Partial);
        assert!(!result.success);
        assert_eq!(result.performance_steps.len(), 2);
        assert_eq!(
            result.performance_steps[0].status,
            crate::speed::PerformanceStepStatus::Completed
        );
        assert_eq!(
            result.performance_steps[1].status,
            crate::speed::PerformanceStepStatus::TimedOut
        );
        assert!(!result.message.contains("private detail"));
        mock.verify_all_consumed();
    }

    #[test]
    fn flush_dns_does_not_misreport_an_unrelated_command_failure_as_denial() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| {
            prog == "admin_argv" && args == ["/usr/bin/dscacheutil", "-flushcache"]
        })
        .times(1)
        .returns(|_, _| Ok(err(b"unexpected resolver failure at private path")));

        let result = flush_dns_cache(&mock).unwrap();

        assert_eq!(result.status, OptimizationStatus::Failed);
        assert_eq!(result.message, "DNS cache flush failed");
        assert!(!result.message.contains("private path"));
        mock.verify_all_consumed();
    }

    #[test]
    fn pre_cancelled_dns_run_does_not_invoke_privileged_commands() {
        let mock = MockRunner::new();
        let cancelled = AtomicBool::new(true);

        let result = flush_dns_cache_controlled(&mock, &cancelled).unwrap();

        assert_eq!(result.status, OptimizationStatus::Cancelled);
        assert!(!result.success);
    }
}
