//! System uptime tip rule — long uptimes accumulate memory leaks + stale caches.

use crate::tips::{SystemSnapshot, Tip, TipCategory, TipPriority};
use crate::ScoreThresholds;

/// Evaluate uptime and nudge the user toward a periodic reboot.
pub fn check(
    snap: &SystemSnapshot,
    tips: &mut Vec<Tip>,
    score: &mut i32,
    thresholds: &ScoreThresholds,
) {
    if snap.uptime_days > thresholds.uptime_high_days {
        *score -= 10;
        tips.push(Tip {
            category: TipCategory::Maintenance,
            priority: TipPriority::Medium,
            title: "System hasn't rebooted in a while".into(),
            description: format!(
                "Uptime: {} days. A periodic restart clears temporary caches and fixes memory leaks.",
                snap.uptime_days
            ),
            action: "Consider restarting your Mac".into(),
        });
    } else if snap.uptime_days > thresholds.uptime_moderate_days {
        *score -= 3;
        tips.push(Tip {
            category: TipCategory::Maintenance,
            priority: TipPriority::Low,
            title: "Consider a restart".into(),
            description: format!(
                "Uptime: {} days. A restart every couple of weeks keeps things running smoothly.",
                snap.uptime_days
            ),
            action: "Consider restarting your Mac".into(),
        });
    }
}
