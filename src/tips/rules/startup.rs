//! Login / startup items tip rule.

use crate::tips::{SystemSnapshot, Tip, TipCategory, TipPriority};
use crate::ScoreThresholds;

/// Evaluate the number of active login items against the configured thresholds.
pub fn check(
    snap: &SystemSnapshot,
    tips: &mut Vec<Tip>,
    score: &mut i32,
    thresholds: &ScoreThresholds,
) {
    if snap.login_items_count > thresholds.startup_high {
        *score -= 15;
        tips.push(Tip {
            category: TipCategory::Startup,
            priority: TipPriority::High,
            title: "Too many startup items".into(),
            description: format!(
                "{} login items detected. This slows down boot time significantly. Review and disable unnecessary items.",
                snap.login_items_count
            ),
            action: "emerald-core startup".into(),
        });
    } else if snap.login_items_count > thresholds.startup_moderate {
        *score -= 8;
        tips.push(Tip {
            category: TipCategory::Startup,
            priority: TipPriority::Medium,
            title: "Several startup items active".into(),
            description: format!(
                "{} login items detected. Consider disabling items you don't need at startup.",
                snap.login_items_count
            ),
            action: "emerald-core startup".into(),
        });
    }
}
