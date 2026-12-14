//! Speed optimization module
//!
//! Provides system optimization and maintenance tasks:
//! - Free Up RAM (purge memory)
//! - Flush DNS Cache
//! - Maintenance Scripts (periodic daily/weekly/monthly)
//! - Reindex Spotlight
//! - Speed Up Mail
//! - Repair Disk Permissions
//! - Time Machine Snapshot Thinning
//! - Rebuild Launch Services Database

use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::utils::{CommandRunner, SystemCommandRunner};
use crate::ScoreThresholds;

pub mod performance_helper;
pub mod tasks;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OptimizationTask {
    FreeUpRAM,
    FlushDNSCache,
    MaintenanceDaily,
    MaintenanceWeekly,
    MaintenanceMonthly,
    ReindexSpotlight,
    SpeedUpMail,
    RepairDiskPermissions,
    ThinTimeMachineSnapshots,
    RebuildLaunchServices,
}

impl OptimizationTask {
    pub fn name(&self) -> &str {
        match self {
            Self::FreeUpRAM => "Free Up RAM",
            Self::FlushDNSCache => "Flush DNS Cache",
            Self::MaintenanceDaily => "Daily Maintenance",
            Self::MaintenanceWeekly => "Weekly Maintenance",
            Self::MaintenanceMonthly => "Monthly Maintenance",
            Self::ReindexSpotlight => "Reindex Spotlight",
            Self::SpeedUpMail => "Speed Up Mail",
            Self::RepairDiskPermissions => "Repair Disk Permissions",
            Self::ThinTimeMachineSnapshots => "Thin Time Machine Snapshots",
            Self::RebuildLaunchServices => "Rebuild Launch Services",
        }
    }

    pub fn description(&self) -> &str {
        match self {
            Self::FreeUpRAM => "Free up inactive memory",
            Self::FlushDNSCache => "Clear DNS resolver cache",
            Self::MaintenanceDaily => "Run daily system maintenance scripts",
            Self::MaintenanceWeekly => "Run weekly system maintenance scripts",
            Self::MaintenanceMonthly => "Run monthly system maintenance scripts",
            Self::ReindexSpotlight => "Rebuild Spotlight search index",
            Self::SpeedUpMail => "Rebuild Mail.app envelope index",
            Self::RepairDiskPermissions => "Verify and repair disk permissions",
            Self::ThinTimeMachineSnapshots => "Remove old Time Machine local snapshots",
            Self::RebuildLaunchServices => "Rebuild the macOS Launch Services database",
        }
    }
}

impl std::fmt::Display for OptimizationTask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name())
    }
}

/// Detail of a single sub-step within a multi-step optimization (e.g. maintenance).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepDetail {
    pub action: String,
    pub success: bool,
    pub error: Option<String>,
    pub freed_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizationResult {
    pub task: OptimizationTask,
    pub success: bool,
    pub status: OptimizationStatus,
    pub measurement: MeasurementStatus,
    pub message: String,
    pub before: Option<u64>,
    pub after: Option<u64>,
    pub freed: Option<u64>,
    /// Per-action breakdown for multi-step tasks (maintenance scripts, etc.).
    /// Empty for single-action tasks like RAM purge or DNS flush.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<StepDetail>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub performance_steps: Vec<PerformanceStepDetail>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizationStatus {
    Completed,
    Partial,
    PermissionDenied,
    Cancelled,
    TimedOut,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceStep {
    DnsCacheFlush,
    MdnsResponderReload,
    MemoryReclaim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceStepStatus {
    NotStarted,
    Completed,
    Cancelled,
    TimedOut,
    PermissionDenied,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerformanceStepDetail {
    pub step: PerformanceStep,
    pub status: PerformanceStepStatus,
}

impl From<performance_helper::StepAcknowledgement> for PerformanceStepDetail {
    fn from(value: performance_helper::StepAcknowledgement) -> Self {
        let step = match value.step {
            performance_helper::HelperStep::DnsCacheFlush => PerformanceStep::DnsCacheFlush,
            performance_helper::HelperStep::MdnsResponderReload => {
                PerformanceStep::MdnsResponderReload
            }
            performance_helper::HelperStep::MemoryReclaim => PerformanceStep::MemoryReclaim,
        };
        let status = match value.terminal {
            performance_helper::StepTerminal::NotStarted => PerformanceStepStatus::NotStarted,
            performance_helper::StepTerminal::Completed => PerformanceStepStatus::Completed,
            performance_helper::StepTerminal::Cancelled => PerformanceStepStatus::Cancelled,
            performance_helper::StepTerminal::TimedOut => PerformanceStepStatus::TimedOut,
            performance_helper::StepTerminal::PermissionDenied => {
                PerformanceStepStatus::PermissionDenied
            }
            performance_helper::StepTerminal::Failed => PerformanceStepStatus::Failed,
        };
        Self { step, status }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementStatus {
    Measured,
    Unmeasured,
}

impl OptimizationResult {
    pub fn success(task: OptimizationTask, message: String) -> Self {
        Self {
            task,
            success: true,
            status: OptimizationStatus::Completed,
            measurement: MeasurementStatus::Unmeasured,
            message,
            before: None,
            after: None,
            freed: None,
            steps: Vec::new(),
            performance_steps: Vec::new(),
        }
    }

    pub fn success_with_stats(
        task: OptimizationTask,
        message: String,
        before: u64,
        after: u64,
    ) -> Self {
        let freed = if before > after {
            Some(before - after)
        } else {
            Some(0)
        };
        Self {
            task,
            success: true,
            status: OptimizationStatus::Completed,
            measurement: MeasurementStatus::Measured,
            message,
            before: Some(before),
            after: Some(after),
            freed,
            steps: Vec::new(),
            performance_steps: Vec::new(),
        }
    }

    pub fn success_with_steps(
        task: OptimizationTask,
        message: String,
        steps: Vec<StepDetail>,
    ) -> Self {
        let total_freed: u64 = steps.iter().map(|s| s.freed_bytes).sum();
        Self {
            task,
            success: true,
            status: OptimizationStatus::Completed,
            measurement: MeasurementStatus::Unmeasured,
            message,
            before: None,
            after: None,
            freed: if total_freed > 0 {
                Some(total_freed)
            } else {
                None
            },
            steps,
            performance_steps: Vec::new(),
        }
    }

    pub fn failure(task: OptimizationTask, message: String) -> Self {
        Self::failure_with_status(task, OptimizationStatus::Failed, message)
    }

    pub fn failure_with_status(
        task: OptimizationTask,
        status: OptimizationStatus,
        message: String,
    ) -> Self {
        Self {
            task,
            success: false,
            status,
            measurement: MeasurementStatus::Unmeasured,
            message,
            before: None,
            after: None,
            freed: None,
            steps: Vec::new(),
            performance_steps: Vec::new(),
        }
    }

    pub fn with_performance_steps(
        mut self,
        steps: impl IntoIterator<Item = performance_helper::StepAcknowledgement>,
    ) -> Self {
        self.performance_steps = steps.into_iter().map(Into::into).collect();
        self
    }
}

#[derive(Clone)]
pub struct SpeedOptimizer {
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for SpeedOptimizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpeedOptimizer")
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

/// Priority level for speed recommendations
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecommendationPriority {
    Low,
    Medium,
    High,
    Critical,
}

impl std::fmt::Display for RecommendationPriority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Low => write!(f, "Low"),
            Self::Medium => write!(f, "Medium"),
            Self::High => write!(f, "High"),
            Self::Critical => write!(f, "Critical"),
        }
    }
}

/// A single speed optimization recommendation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedRecommendation {
    pub task: OptimizationTask,
    pub priority: RecommendationPriority,
    pub reason: String,
    pub estimated_improvement: String,
}

/// Result of a system speed diagnosis
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedDiagnosis {
    pub recommendations: Vec<SpeedRecommendation>,
    pub overall_score: u8,
    pub memory_usage_percent: f64,
    pub disk_usage_percent: f64,
}

impl SpeedOptimizer {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`SpeedOptimizer`] with a caller-supplied [`CommandRunner`].
    ///
    /// Production code uses [`Self::new`], which wires in a
    /// [`SystemCommandRunner`]. Tests inject a mock runner to exercise
    /// `purge` / `tmutil` / `mdutil` / `diskutil` / `lsregister` / `killall`
    /// invocations without shelling out.
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    /// Diagnose system speed and return recommendations
    ///
    /// Checks RAM usage, disk usage, DNS cache, Time Machine snapshots,
    /// and maintenance script status to produce an overall health score
    /// and a list of actionable recommendations.
    ///
    /// Pass `None` for `thresholds` to use production defaults.
    pub fn diagnose_with_thresholds(&self, thresholds: &ScoreThresholds) -> Result<SpeedDiagnosis> {
        info!("Running speed diagnosis");
        let mut recommendations = Vec::new();
        let mut score: i32 = 100;

        // 1. RAM usage check
        let mem_usage = Self::check_ram_usage(&mut recommendations, &mut score, thresholds);

        // 2. Disk usage check
        let disk_usage = Self::check_disk_usage(&mut recommendations, &mut score, thresholds);

        // 3. DNS cache — always a quick win
        recommendations.push(SpeedRecommendation {
            task: OptimizationTask::FlushDNSCache,
            priority: RecommendationPriority::Low,
            reason: "Clears cached DNS resolver entries".into(),
            estimated_improvement: "No internet-speed increase is claimed".into(),
        });

        // 4. Time Machine snapshots check
        Self::check_time_machine_snapshots(
            self.runner.as_ref(),
            &mut recommendations,
            &mut score,
            thresholds,
        );

        // 5. Check if maintenance has been run recently
        Self::check_maintenance_staleness(&mut recommendations, &mut score, thresholds);

        // Sort by priority (Critical first)
        recommendations.sort_by(|a, b| {
            let priority_order = |p: &RecommendationPriority| match p {
                RecommendationPriority::Critical => 0,
                RecommendationPriority::High => 1,
                RecommendationPriority::Medium => 2,
                RecommendationPriority::Low => 3,
            };
            priority_order(&a.priority).cmp(&priority_order(&b.priority))
        });

        let overall_score = score.clamp(0, 100) as u8;

        info!(
            "Speed diagnosis complete: score={}, {} recommendations",
            overall_score,
            recommendations.len()
        );

        Ok(SpeedDiagnosis {
            recommendations,
            overall_score,
            memory_usage_percent: mem_usage,
            disk_usage_percent: disk_usage,
        })
    }

    /// Diagnose with default thresholds (backward-compatible convenience method)
    pub fn diagnose(&self) -> Result<SpeedDiagnosis> {
        self.diagnose_with_thresholds(&ScoreThresholds::default())
    }

    /// Check RAM usage and add recommendations
    fn check_ram_usage(
        recommendations: &mut Vec<SpeedRecommendation>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) -> f64 {
        let sys = sysinfo::System::new_all();
        let total_mem = sys.total_memory();
        let used_mem = sys.used_memory();
        let mem_usage = if total_mem > 0 {
            (used_mem as f64 / total_mem as f64) * 100.0
        } else {
            0.0
        };

        if mem_usage > thresholds.memory_critical {
            *score -= 25;
            recommendations.push(SpeedRecommendation {
                task: OptimizationTask::FreeUpRAM,
                priority: RecommendationPriority::Critical,
                reason: format!("Memory usage at {mem_usage:.0}% — critical level"),
                estimated_improvement:
                    "Memory change is measured after each run; no savings estimate".into(),
            });
        } else if mem_usage > thresholds.memory_high {
            *score -= 15;
            recommendations.push(SpeedRecommendation {
                task: OptimizationTask::FreeUpRAM,
                priority: RecommendationPriority::High,
                reason: format!("Memory usage at {mem_usage:.0}% — cleanup recommended"),
                estimated_improvement:
                    "Memory change is measured after each run; no savings estimate".into(),
            });
        } else if mem_usage > thresholds.memory_low {
            *score -= 5;
            recommendations.push(SpeedRecommendation {
                task: OptimizationTask::FreeUpRAM,
                priority: RecommendationPriority::Low,
                reason: format!("Memory usage at {mem_usage:.0}% — normal"),
                estimated_improvement:
                    "Memory change is measured after each run; no savings estimate".into(),
            });
        }
        mem_usage
    }

    /// Check disk usage and add recommendations
    fn check_disk_usage(
        recommendations: &mut Vec<SpeedRecommendation>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) -> f64 {
        let disks = sysinfo::Disks::new_with_refreshed_list();
        for disk in disks.list() {
            if disk.mount_point() == std::path::Path::new("/") {
                let total = disk.total_space();
                let available = disk.available_space();
                if total > 0 {
                    let disk_usage = ((total - available) as f64 / total as f64) * 100.0;
                    if disk_usage > thresholds.disk_critical {
                        *score -= 20;
                        recommendations.push(SpeedRecommendation {
                            task: OptimizationTask::MaintenanceDaily,
                            priority: RecommendationPriority::Critical,
                            reason: format!(
                                "Disk usage at {disk_usage:.0}% — critically low space"
                            ),
                            estimated_improvement: "Run cleanup to free space".into(),
                        });
                    } else if disk_usage > thresholds.disk_high {
                        *score -= 10;
                        recommendations.push(SpeedRecommendation {
                            task: OptimizationTask::MaintenanceDaily,
                            priority: RecommendationPriority::Medium,
                            reason: format!("Disk usage at {disk_usage:.0}% — getting full"),
                            estimated_improvement: "Cleanup recommended".into(),
                        });
                    }
                    return disk_usage;
                }
                break;
            }
        }
        0.0
    }

    /// Check Time Machine snapshots count
    fn check_time_machine_snapshots(
        runner: &dyn CommandRunner,
        recommendations: &mut Vec<SpeedRecommendation>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) {
        if let Ok(output) = runner.run("tmutil", &["listlocalsnapshots", "/"]) {
            if output.success {
                let stdout = output.stdout_str();
                let snapshot_count = stdout
                    .lines()
                    .filter(|line| line.contains("com.apple.TimeMachine"))
                    .count();
                if snapshot_count > thresholds.tm_snapshot_threshold {
                    *score -= 10;
                    recommendations.push(SpeedRecommendation {
                        task: OptimizationTask::ThinTimeMachineSnapshots,
                        priority: RecommendationPriority::Medium,
                        reason: format!("{snapshot_count} local Time Machine snapshots found"),
                        estimated_improvement: "Can free several GB of space".into(),
                    });
                }
            }
        }
    }

    /// Check if maintenance scripts have run recently
    fn check_maintenance_staleness(
        recommendations: &mut Vec<SpeedRecommendation>,
        score: &mut i32,
        thresholds: &ScoreThresholds,
    ) {
        let last_daily = std::path::Path::new("/var/log/daily.out");
        if let Ok(metadata) = last_daily.metadata() {
            if let Ok(modified) = metadata.modified() {
                if let Ok(elapsed) = modified.elapsed() {
                    let days_since = elapsed.as_secs() / crate::SECS_PER_DAY;
                    if days_since > thresholds.maintenance_stale_days {
                        *score -= 10;
                        recommendations.push(SpeedRecommendation {
                            task: OptimizationTask::MaintenanceWeekly,
                            priority: RecommendationPriority::Medium,
                            reason: format!(
                                "System maintenance scripts haven't run in {days_since} days"
                            ),
                            estimated_improvement: "Improved system stability and log management"
                                .into(),
                        });
                    }
                }
            }
        }
    }

    /// Free up RAM using purge command
    pub fn free_up_ram(&self) -> Result<OptimizationResult> {
        tasks::ram::free_up_ram(self.runner.as_ref())
    }

    pub fn free_up_ram_controlled(
        &self,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<OptimizationResult> {
        tasks::ram::free_up_ram_controlled(self.runner.as_ref(), cancelled)
    }

    /// Flush DNS cache
    pub fn flush_dns_cache(&self) -> Result<OptimizationResult> {
        tasks::dns::flush_dns_cache(self.runner.as_ref())
    }

    pub fn flush_dns_cache_controlled(
        &self,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<OptimizationResult> {
        tasks::dns::flush_dns_cache_controlled(self.runner.as_ref(), cancelled)
    }

    /// Run maintenance scripts
    pub fn run_maintenance(&self, period: &str) -> Result<OptimizationResult> {
        tasks::maintenance::run_maintenance(self.runner.as_ref(), period)
    }

    /// Reindex Spotlight search
    pub fn reindex_spotlight(&self) -> Result<OptimizationResult> {
        tasks::spotlight::reindex_spotlight(self.runner.as_ref())
    }

    /// Speed up Mail.app by rebuilding envelope index
    pub fn speed_up_mail(&self) -> Result<OptimizationResult> {
        tasks::mail::speed_up_mail()
    }

    /// Repair disk permissions
    pub fn repair_disk_permissions(&self) -> Result<OptimizationResult> {
        tasks::disk::repair_disk_permissions(self.runner.as_ref())
    }

    /// Thin Time Machine local snapshots
    pub fn thin_time_machine_snapshots(&self) -> Result<OptimizationResult> {
        tasks::tmutil::thin_time_machine_snapshots(self.runner.as_ref())
    }

    /// Rebuild Launch Services database
    pub fn rebuild_launch_services(&self) -> Result<OptimizationResult> {
        tasks::launch_services::rebuild_launch_services(self.runner.as_ref())
    }

    /// Run all available optimizations
    pub fn optimize_all(&self) -> Result<Vec<OptimizationResult>> {
        let results = vec![
            self.free_up_ram()?,
            self.flush_dns_cache()?,
            self.run_maintenance("daily")?,
            self.reindex_spotlight()?,
            self.speed_up_mail()?,
            self.repair_disk_permissions()?,
            self.thin_time_machine_snapshots()?,
            self.rebuild_launch_services()?,
        ];

        Ok(results)
    }
}

impl Default for SpeedOptimizer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use tasks::maintenance::{count_old_files, remove_old_files};

    #[test]
    fn test_optimization_task_name() {
        assert_eq!(OptimizationTask::FreeUpRAM.name(), "Free Up RAM");
        assert_eq!(OptimizationTask::FlushDNSCache.name(), "Flush DNS Cache");
        assert_eq!(
            OptimizationTask::MaintenanceDaily.name(),
            "Daily Maintenance"
        );
        assert_eq!(
            OptimizationTask::MaintenanceWeekly.name(),
            "Weekly Maintenance"
        );
        assert_eq!(
            OptimizationTask::MaintenanceMonthly.name(),
            "Monthly Maintenance"
        );
        assert_eq!(
            OptimizationTask::ReindexSpotlight.name(),
            "Reindex Spotlight"
        );
        assert_eq!(OptimizationTask::SpeedUpMail.name(), "Speed Up Mail");
        assert_eq!(
            OptimizationTask::RepairDiskPermissions.name(),
            "Repair Disk Permissions"
        );
        assert_eq!(
            OptimizationTask::ThinTimeMachineSnapshots.name(),
            "Thin Time Machine Snapshots"
        );
        assert_eq!(
            OptimizationTask::RebuildLaunchServices.name(),
            "Rebuild Launch Services"
        );
    }

    #[test]
    fn test_optimization_task_description() {
        // All 10 variants should have non-empty descriptions
        let tasks = [
            OptimizationTask::FreeUpRAM,
            OptimizationTask::FlushDNSCache,
            OptimizationTask::MaintenanceDaily,
            OptimizationTask::MaintenanceWeekly,
            OptimizationTask::MaintenanceMonthly,
            OptimizationTask::ReindexSpotlight,
            OptimizationTask::SpeedUpMail,
            OptimizationTask::RepairDiskPermissions,
            OptimizationTask::ThinTimeMachineSnapshots,
            OptimizationTask::RebuildLaunchServices,
        ];
        for task in &tasks {
            assert!(
                !task.description().is_empty(),
                "{task:?} has empty description"
            );
        }
    }

    #[test]
    fn test_optimization_task_display() {
        let task = OptimizationTask::FlushDNSCache;
        assert_eq!(format!("{task}"), "Flush DNS Cache");
    }

    #[test]
    fn test_optimization_result_success() {
        let result =
            OptimizationResult::success(OptimizationTask::FlushDNSCache, "Cache flushed".into());
        assert!(result.success);
        assert_eq!(result.message, "Cache flushed");
        assert!(result.before.is_none());
        assert!(result.after.is_none());
        assert!(result.freed.is_none());
    }

    #[test]
    fn test_optimization_result_success_with_stats() {
        let result = OptimizationResult::success_with_stats(
            OptimizationTask::FreeUpRAM,
            "RAM freed".into(),
            10_000_000_000,
            8_000_000_000,
        );
        assert!(result.success);
        assert_eq!(result.before, Some(10_000_000_000));
        assert_eq!(result.after, Some(8_000_000_000));
        assert_eq!(result.freed, Some(2_000_000_000));
    }

    #[test]
    fn test_optimization_result_success_with_stats_no_gain() {
        // When after >= before, freed should be 0
        let result = OptimizationResult::success_with_stats(
            OptimizationTask::FreeUpRAM,
            "No change".into(),
            8_000_000_000,
            9_000_000_000,
        );
        assert_eq!(result.freed, Some(0));
    }

    #[test]
    fn test_optimization_result_failure() {
        let result = OptimizationResult::failure(
            OptimizationTask::ReindexSpotlight,
            "Permission denied".into(),
        );
        assert!(!result.success);
        assert_eq!(result.message, "Permission denied");
    }

    #[test]
    fn test_recommendation_priority_display() {
        assert_eq!(format!("{}", RecommendationPriority::Low), "Low");
        assert_eq!(format!("{}", RecommendationPriority::Medium), "Medium");
        assert_eq!(format!("{}", RecommendationPriority::High), "High");
        assert_eq!(format!("{}", RecommendationPriority::Critical), "Critical");
    }

    #[test]
    fn test_speed_optimizer_creation() {
        let optimizer = SpeedOptimizer::new();
        let default = SpeedOptimizer::default();
        // Both should create successfully
        let _ = optimizer;
        let _ = default;
    }

    #[test]
    #[ignore = "layer-b: reads current macOS memory, disk, uptime, and Time Machine state"]
    fn test_speed_diagnosis_runs() {
        let optimizer = SpeedOptimizer::new();
        let diagnosis = optimizer.diagnose().unwrap();
        // Score should be 0-100
        assert!(diagnosis.overall_score <= 100);
        // Memory usage should be non-negative
        assert!(diagnosis.memory_usage_percent >= 0.0);
        // Should always have at least the DNS recommendation
        assert!(!diagnosis.recommendations.is_empty());
    }

    #[test]
    fn test_speed_diagnosis_serde_roundtrip() {
        let diagnosis = SpeedDiagnosis {
            recommendations: vec![SpeedRecommendation {
                task: OptimizationTask::FlushDNSCache,
                priority: RecommendationPriority::Low,
                reason: "test".into(),
                estimated_improvement: "faster DNS".into(),
            }],
            overall_score: 85,
            memory_usage_percent: 55.5,
            disk_usage_percent: 72.3,
        };
        let json = serde_json::to_string(&diagnosis).unwrap();
        let deserialized: SpeedDiagnosis = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.overall_score, 85);
        assert_eq!(deserialized.recommendations.len(), 1);
    }

    #[test]
    fn v1_recommendations_make_no_ram_savings_or_internet_speed_claims() {
        use crate::utils::command_runner::mock::MockRunner;

        let thresholds = ScoreThresholds {
            memory_low: -1.0,
            memory_high: -1.0,
            memory_critical: -1.0,
            ..ScoreThresholds::default()
        };
        let mut recommendations = Vec::new();
        let mut score = 100;
        SpeedOptimizer::check_ram_usage(&mut recommendations, &mut score, &thresholds);
        let ram = recommendations
            .iter()
            .find(|item| item.task == OptimizationTask::FreeUpRAM)
            .expect("forced threshold must yield a RAM recommendation");
        assert_eq!(
            ram.estimated_improvement,
            "Memory change is measured after each run; no savings estimate"
        );

        let mock = MockRunner::new();
        mock.expect(|program, args| program == "tmutil" && args == ["listlocalsnapshots", "/"])
            .times(1)
            .returns_ok("");
        let diagnosis = SpeedOptimizer::with_runner(Arc::new(mock))
            .diagnose_with_thresholds(&thresholds)
            .unwrap();
        let dns = diagnosis
            .recommendations
            .iter()
            .find(|item| item.task == OptimizationTask::FlushDNSCache)
            .expect("DNS is always offered as a cache-maintenance action");
        assert_eq!(dns.reason, "Clears cached DNS resolver entries");
        assert_eq!(
            dns.estimated_improvement,
            "No internet-speed increase is claimed"
        );
    }

    #[test]
    fn test_optimization_result_serde_roundtrip() {
        let result = OptimizationResult::success_with_stats(
            OptimizationTask::FreeUpRAM,
            "Done".into(),
            1000,
            800,
        );
        let json = serde_json::to_string(&result).unwrap();
        let deserialized: OptimizationResult = serde_json::from_str(&json).unwrap();
        assert!(deserialized.success);
        assert_eq!(deserialized.freed, Some(200));
    }

    // --- Maintenance safety tests ---

    #[test]
    fn test_remove_old_files_deletes_matching_old_files() {
        let dir = tempfile::TempDir::new().unwrap();

        // Create a file with .tmp extension
        let tmp_file = dir.path().join("stale.tmp");
        fs::write(&tmp_file, "old data").unwrap();

        // Set its modification time far in the past
        let old_time = filetime::FileTime::from_unix_time(0, 0);
        filetime::set_file_mtime(&tmp_file, old_time).unwrap();

        let freed = remove_old_files(dir.path(), &["tmp"], 1, false);
        assert!(freed > 0, "Should free bytes for old .tmp file");
        assert!(!tmp_file.exists(), "Old .tmp file should be deleted");
    }

    #[test]
    fn test_remove_old_files_keeps_recent_files() {
        let dir = tempfile::TempDir::new().unwrap();

        // Create a recent file
        let recent = dir.path().join("recent.tmp");
        fs::write(&recent, "fresh data").unwrap();

        let freed = remove_old_files(dir.path(), &["tmp"], 1, false);
        assert_eq!(freed, 0, "Should not delete recent files");
        assert!(recent.exists(), "Recent file should be preserved");
    }

    #[test]
    fn test_remove_old_files_skips_non_matching_extensions() {
        let dir = tempfile::TempDir::new().unwrap();

        let important = dir.path().join("important.db");
        fs::write(&important, "database data").unwrap();
        let old_time = filetime::FileTime::from_unix_time(0, 0);
        filetime::set_file_mtime(&important, old_time).unwrap();

        let freed = remove_old_files(dir.path(), &["tmp", "log"], 1, false);
        assert_eq!(freed, 0);
        assert!(important.exists(), ".db file must not be deleted");
    }

    #[test]
    fn test_remove_old_files_skips_symlinks() {
        let dir = tempfile::TempDir::new().unwrap();

        // Create a real file
        let real_file = dir.path().join("real.txt");
        fs::write(&real_file, "data").unwrap();

        // Create a symlink to it with .tmp extension
        let link = dir.path().join("link.tmp");
        std::os::unix::fs::symlink(&real_file, &link).unwrap();

        // Make the symlink appear old by aging the target
        let old_time = filetime::FileTime::from_unix_time(0, 0);
        filetime::set_file_mtime(&real_file, old_time).unwrap();

        let freed = remove_old_files(dir.path(), &["tmp"], 1, false);
        assert_eq!(freed, 0, "Symlinks must never be deleted");
        assert!(link.exists(), "Symlink must be preserved");
        assert!(real_file.exists(), "Target must be preserved");
    }

    #[test]
    fn test_remove_old_files_nonexistent_dir() {
        let freed = remove_old_files(Path::new("/nonexistent/dir/xyz"), &["tmp"], 1, false);
        assert_eq!(freed, 0);
    }

    #[test]
    fn test_remove_old_files_compound_extension() {
        let dir = tempfile::TempDir::new().unwrap();

        let log_rotated = dir.path().join("system.log.0");
        fs::write(&log_rotated, "old log rotation").unwrap();
        let old_time = filetime::FileTime::from_unix_time(0, 0);
        filetime::set_file_mtime(&log_rotated, old_time).unwrap();

        let freed = remove_old_files(dir.path(), &["log.0"], 1, false);
        assert!(freed > 0, "Should match compound extensions like .log.0");
        assert!(!log_rotated.exists());
    }

    #[test]
    fn test_count_old_files_reports_correctly() {
        let dir = tempfile::TempDir::new().unwrap();

        // Create 3 old files, 2 recent
        for i in 0..3 {
            let f = dir.path().join(format!("old_{i}.txt"));
            fs::write(&f, vec![0u8; 100]).unwrap();
            let old_time = filetime::FileTime::from_unix_time(0, 0);
            filetime::set_file_mtime(&f, old_time).unwrap();
        }
        for i in 0..2 {
            let f = dir.path().join(format!("new_{i}.txt"));
            fs::write(&f, vec![0u8; 50]).unwrap();
        }

        let (count, size) = count_old_files(dir.path(), 1);
        assert_eq!(count, 3);
        assert_eq!(size, 300);
    }

    #[test]
    fn test_count_old_files_nonexistent_dir() {
        let (count, size) = count_old_files(Path::new("/nonexistent/xyz"), 1);
        assert_eq!(count, 0);
        assert_eq!(size, 0);
    }

    #[test]
    fn test_maintenance_invalid_period() {
        let optimizer = SpeedOptimizer::new();
        let result = optimizer.run_maintenance("biweekly").unwrap();
        assert!(!result.success);
        assert!(result.message.contains("Invalid maintenance period"));
    }

    // --- DI wiring tests ---

    #[test]
    fn with_runner_threads_injected_runner_into_task() {
        use crate::utils::command_runner::mock::MockRunner;

        let mock = MockRunner::new();
        // Stub the elevated `mdutil -E /` — proves `reindex_spotlight` calls
        // through `SpeedOptimizer::runner` rather than a hardcoded `Command::new`.
        mock.expect(|prog, args| prog == "admin" && args == ["mdutil -E /"])
            .times(1)
            .named("admin mdutil -E /")
            .returns_ok("");

        let optimizer = SpeedOptimizer::with_runner(std::sync::Arc::new(mock));
        let res = optimizer.reindex_spotlight().unwrap();
        assert!(res.success);
    }

    #[test]
    fn diagnose_uses_injected_runner_for_time_machine_check() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        // A listing with > 8 snapshots — exceeds the default tm_snapshot_threshold
        // so the diagnosis must surface a ThinTimeMachineSnapshots recommendation.
        let snapshots_body = (0..10)
            .map(|i| format!("com.apple.TimeMachine.2026-01-{:02}-010101.local", i + 1))
            .collect::<Vec<_>>()
            .join("\n");
        let stdout_bytes = snapshots_body.into_bytes();

        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "tmutil" && args == ["listlocalsnapshots", "/"])
            .times(1)
            .named("listlocalsnapshots")
            .returns(move |_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: stdout_bytes.clone(),
                    stderr: Vec::new(),
                })
            });

        let optimizer = SpeedOptimizer::with_runner(std::sync::Arc::new(mock));
        let diag = optimizer.diagnose().unwrap();
        assert!(
            diag.recommendations
                .iter()
                .any(|r| r.task == OptimizationTask::ThinTimeMachineSnapshots),
            "expected Time Machine thinning recommendation given 10 snapshots"
        );
    }

    #[test]
    fn with_runner_thins_time_machine_snapshots_through_optimizer() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        let mock = MockRunner::new();
        mock.expect(|_, args| args[0] == "listlocalsnapshots")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    // 4 snapshots → 1 should be deleted (oldest), 3 kept.
                    stdout: b"com.apple.TimeMachine.2026-01-01-010101.local\n\
                              com.apple.TimeMachine.2026-01-02-020202.local\n\
                              com.apple.TimeMachine.2026-01-03-030303.local\n\
                              com.apple.TimeMachine.2026-01-04-040404.local\n"
                        .to_vec(),
                    stderr: Vec::new(),
                })
            });
        mock.expect(|prog, args| {
            prog == "admin" && args[0].starts_with("tmutil deletelocalsnapshots")
        })
        .times(1)
        .returns_ok("");

        let optimizer = SpeedOptimizer::with_runner(std::sync::Arc::new(mock));
        let res = optimizer.thin_time_machine_snapshots().unwrap();
        assert!(res.success);
        assert!(
            res.message.contains("Deleted 1 old snapshot(s), kept 3"),
            "unexpected: {}",
            res.message
        );
    }
}
