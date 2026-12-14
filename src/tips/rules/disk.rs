//! Disk space tip rule — includes Time Machine snapshot accumulation.

use crate::tips::{SystemSnapshot, Tip, TipCategory, TipPriority};
use crate::utils::format_bytes;
use crate::ScoreThresholds;

/// Evaluate disk-space pressure and local TM snapshot accumulation.
pub fn check(
    snap: &SystemSnapshot,
    tips: &mut Vec<Tip>,
    score: &mut i32,
    thresholds: &ScoreThresholds,
) {
    if snap.disk_usage_percent > thresholds.disk_critical {
        *score -= 25;
        tips.push(Tip {
            category: TipCategory::DiskSpace,
            priority: TipPriority::Critical,
            title: "Disk space critically low".into(),
            description: format!(
                "Only {} free ({:.0}% used). System performance will degrade. Immediate cleanup required.",
                format_bytes(snap.disk_available_bytes),
                snap.disk_usage_percent
            ),
            action: "emerald-core scan --full".into(),
        });
    } else if snap.disk_usage_percent > thresholds.disk_high {
        *score -= 15;
        tips.push(Tip {
            category: TipCategory::DiskSpace,
            priority: TipPriority::High,
            title: "Disk space is getting low".into(),
            description: format!(
                "{} free ({:.0}% used). Consider running a cleanup scan.",
                format_bytes(snap.disk_available_bytes),
                snap.disk_usage_percent
            ),
            action: "emerald-core scan --full".into(),
        });
    } else if snap.disk_usage_percent > thresholds.disk_warning {
        *score -= 5;
        tips.push(Tip {
            category: TipCategory::DiskSpace,
            priority: TipPriority::Low,
            title: "Disk usage is moderate".into(),
            description: format!(
                "{} free ({:.0}% used). Regular cleanup recommended.",
                format_bytes(snap.disk_available_bytes),
                snap.disk_usage_percent
            ),
            action: "emerald-core scan".into(),
        });
    }

    if snap.tm_snapshot_count > thresholds.tm_snapshot_threshold {
        *score -= 8;
        tips.push(Tip {
            category: TipCategory::DiskSpace,
            priority: TipPriority::Medium,
            title: "Time Machine snapshots accumulating".into(),
            description: format!(
                "{} local Time Machine snapshots found. Thinning can free several GB.",
                snap.tm_snapshot_count
            ),
            action: "emerald-core speed timemachine".into(),
        });
    }
}
