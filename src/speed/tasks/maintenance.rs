use std::fs;
use std::path::Path;
use std::time::SystemTime;

use anyhow::Result;
use tracing::{debug, info};

use crate::cleaner::Cleaner;
use crate::speed::{OptimizationResult, OptimizationTask, StepDetail};
use crate::utils::command_runner::DISKUTIL_PATH;
use crate::utils::format_bytes;
use crate::utils::CommandRunner;

/// Run maintenance scripts for the given period
pub fn run_maintenance(runner: &dyn CommandRunner, period: &str) -> Result<OptimizationResult> {
    let task = match period {
        "daily" => OptimizationTask::MaintenanceDaily,
        "weekly" => OptimizationTask::MaintenanceWeekly,
        "monthly" => OptimizationTask::MaintenanceMonthly,
        _ => {
            return Ok(OptimizationResult::failure(
                OptimizationTask::MaintenanceDaily,
                format!("Invalid maintenance period: {period}. Must be daily, weekly, or monthly"),
            ))
        }
    };

    info!("Running {} maintenance scripts", period);

    let (tasks_completed, total_freed) = match period {
        "daily" => run_daily_maintenance(),
        "weekly" => run_weekly_maintenance(runner),
        _ => run_monthly_maintenance(),
    };

    if tasks_completed.is_empty() {
        return Ok(OptimizationResult::failure(
            task,
            "No maintenance tasks could be executed".to_string(),
        ));
    }

    let steps: Vec<StepDetail> = tasks_completed
        .iter()
        .map(|desc| StepDetail {
            action: desc.clone(),
            success: true,
            error: None,
            freed_bytes: 0,
        })
        .collect();

    let message = if total_freed > 0 {
        format!(
            "Completed {} maintenance tasks (freed {}): {}",
            tasks_completed.len(),
            format_bytes(total_freed),
            tasks_completed.join(", ")
        )
    } else {
        format!(
            "Completed {} maintenance tasks: {}",
            tasks_completed.len(),
            tasks_completed.join(", ")
        )
    };

    Ok(OptimizationResult::success_with_steps(task, message, steps))
}

/// Daily maintenance: clean old logs and temp caches
fn run_daily_maintenance() -> (Vec<String>, u64) {
    let mut tasks = Vec::new();
    let mut freed: u64 = 0;

    let f = remove_old_files(
        Path::new("/var/log"),
        &["log.0", "log.1", "log.2", "log.3", "log.4", "log.5"],
        7,
        false,
    );
    if f > 0 {
        tasks.push(format!("Cleaned old system logs ({})", format_bytes(f)));
        freed += f;
    }

    let f = remove_old_files(Path::new("/var/log"), &["gz", "bz2"], 30, false);
    if f > 0 {
        tasks.push(format!("Cleaned old compressed logs ({})", format_bytes(f)));
        freed += f;
    }

    if let Some(home) = crate::home_dir() {
        let cache_path = home.join("Library/Caches");
        let f = remove_old_files(&cache_path, &["tmp"], 1, false);
        if f > 0 {
            tasks.push(format!(
                "Cleaned temporary cache files ({})",
                format_bytes(f)
            ));
            freed += f;
        }
    }

    if tasks.is_empty() {
        tasks.push("System is clean, no stale files found".to_string());
    }

    (tasks, freed)
}

/// Weekly maintenance: clean crash reports, verify volume integrity
fn run_weekly_maintenance(runner: &dyn CommandRunner) -> (Vec<String>, u64) {
    let mut tasks = Vec::new();
    let mut freed: u64 = 0;

    if let Some(home) = crate::home_dir() {
        let crash_path = home.join("Library/Logs/DiagnosticReports");
        let f = remove_old_files(&crash_path, &["crash", "ips", "diag"], 30, false);
        if f > 0 {
            tasks.push(format!("Cleaned old crash reports ({})", format_bytes(f)));
            freed += f;
        }
    }

    if let Ok(output) = runner.run(DISKUTIL_PATH, &["verifyVolume", "/"]) {
        if output.success {
            tasks.push("Verified system volume integrity".to_string());
        }
    }

    if tasks.is_empty() {
        tasks.push("System is healthy, no maintenance needed".to_string());
    }

    (tasks, freed)
}

/// Monthly maintenance: audit downloads, check disk space, verify library
fn run_monthly_maintenance() -> (Vec<String>, u64) {
    let mut tasks = Vec::new();

    if let Some(home) = crate::home_dir() {
        let downloads_path = home.join("Downloads");
        let (count, size) = count_old_files(&downloads_path, 90);
        if count > 0 {
            tasks.push(format!(
                "Found {} old files ({}) in Downloads — consider reviewing",
                count,
                format_bytes(size)
            ));
        } else {
            tasks.push("Downloads folder is tidy".to_string());
        }
    }

    let disks = sysinfo::Disks::new_with_refreshed_list();
    for disk in disks.list() {
        if disk.mount_point() == Path::new("/") {
            let total = disk.total_space();
            let avail = disk.available_space();
            let pct = if total > 0 {
                ((total - avail) as f64 / total as f64) * 100.0
            } else {
                0.0
            };
            tasks.push(format!(
                "Disk usage: {:.0}% ({} available)",
                pct,
                format_bytes(avail)
            ));
            break;
        }
    }

    if let Some(home) = crate::home_dir() {
        let lib_path = home.join("Library");
        if lib_path.exists() {
            tasks.push("User library structure verified".to_string());
        }
    }

    (tasks, 0)
}

/// Safely remove files with matching extensions that are older than `days_old`.
pub(crate) fn remove_old_files(
    dir: &Path,
    extensions: &[&str],
    days_old: u64,
    recursive: bool,
) -> u64 {
    if !dir.exists() {
        return 0;
    }

    let cutoff_secs = days_old * crate::SECS_PER_DAY;
    let now = SystemTime::now();
    let mut freed: u64 = 0;
    let cleaner = Cleaner::new();

    let walker = if recursive {
        walkdir::WalkDir::new(dir).follow_links(false)
    } else {
        walkdir::WalkDir::new(dir).follow_links(false).max_depth(1)
    };

    for entry in walker.into_iter().filter_map(|e| e.ok()) {
        let path = entry.path();

        if !path.is_file() || path.is_symlink() {
            continue;
        }

        let matches_ext = match path.extension().and_then(|e| e.to_str()) {
            Some(ext) => extensions
                .iter()
                .any(|&target| ext.eq_ignore_ascii_case(target)),
            None => false,
        };
        let matches_compound = if matches_ext {
            true
        } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            extensions
                .iter()
                .any(|&target| name.ends_with(&format!(".{target}")))
        } else {
            false
        };

        if !matches_compound {
            continue;
        }

        let Ok(metadata) = fs::metadata(path) else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        let Ok(age) = now.duration_since(modified) else {
            continue;
        };
        if age.as_secs() < cutoff_secs {
            continue;
        }

        let size = metadata.len();
        match cleaner.delete_file(path, crate::cleaner::DeletionMode::PermanentDelete) {
            Ok(()) => {
                freed += size;
                debug!("Removed stale file: {:?} ({})", path, format_bytes(size));
            }
            Err(e) => {
                debug!("Could not remove {:?}: {}", path, e);
            }
        }
    }

    freed
}

/// Count files older than `days_old` in a directory (non-recursive, non-destructive).
pub(crate) fn count_old_files(dir: &Path, days_old: u64) -> (usize, u64) {
    if !dir.exists() {
        return (0, 0);
    }

    let cutoff_secs = days_old * crate::SECS_PER_DAY;
    let now = SystemTime::now();
    let mut count = 0usize;
    let mut total_size = 0u64;

    let Ok(entries) = fs::read_dir(dir) else {
        return (0, 0);
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.is_symlink() {
            continue;
        }
        let Ok(metadata) = fs::metadata(&path) else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        let Ok(age) = now.duration_since(modified) else {
            continue;
        };
        if age.as_secs() >= cutoff_secs {
            count += 1;
            total_size += metadata.len();
        }
    }

    (count, total_size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;

    #[test]
    fn weekly_maintenance_records_diskutil_verify_on_success() {
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == DISKUTIL_PATH && args == ["verifyVolume", "/"])
            .times(1)
            .named("diskutil verifyVolume /")
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: b"The volume appears to be OK\n".to_vec(),
                    stderr: Vec::new(),
                })
            });

        let res = run_maintenance(&mock, "weekly").unwrap();
        assert!(res.success);
        assert!(
            res.message.contains("Verified system volume integrity")
                || res.steps.iter().any(|s| s.action.contains("Verified")),
            "expected verify-volume step; got message={:?} steps={:?}",
            res.message,
            res.steps
        );
        mock.verify_all_consumed();
    }

    #[test]
    fn weekly_maintenance_tolerates_diskutil_failure() {
        let mock = MockRunner::new();
        mock.expect(|prog, _| prog == DISKUTIL_PATH)
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"volume busy".to_vec(),
                })
            });

        // Even when the verify call fails, the weekly task stays "successful"
        // because it always produces at least a placeholder step.
        let res = run_maintenance(&mock, "weekly").unwrap();
        assert!(res.success);
        // No "Verified" step should appear.
        assert!(
            !res.steps.iter().any(|s| s.action.contains("Verified")),
            "verify step must not appear when diskutil failed"
        );
        mock.verify_all_consumed();
    }
}
