//! Periodic maintenance (daily/weekly/monthly) tip rule.

use crate::tips::{SystemSnapshot, Tip, TipCategory, TipPriority};
use crate::ScoreThresholds;

/// Evaluate staleness of the built-in `periodic` maintenance scripts.
pub fn check(
    snap: &SystemSnapshot,
    tips: &mut Vec<Tip>,
    score: &mut i32,
    thresholds: &ScoreThresholds,
) {
    let Some(stale_days) = snap.maintenance_stale_days else {
        return;
    };

    if stale_days > thresholds.maintenance_overdue_days {
        *score -= 15;
        tips.push(Tip {
            category: TipCategory::Maintenance,
            priority: TipPriority::High,
            title: "Maintenance scripts overdue".into(),
            description: format!(
                "System maintenance scripts haven't run in {stale_days} days. This affects log rotation and system health."
            ),
            action: "emerald-core speed maintenance".into(),
        });
    } else if stale_days > thresholds.maintenance_stale_days {
        *score -= 5;
        tips.push(Tip {
            category: TipCategory::Maintenance,
            priority: TipPriority::Medium,
            title: "Maintenance scripts are stale".into(),
            description: format!(
                "System maintenance hasn't run in {stale_days} days. Running it keeps the system healthy."
            ),
            action: "emerald-core speed maintenance".into(),
        });
    }
}
