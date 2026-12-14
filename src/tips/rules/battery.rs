//! Battery health tip rule (MacBook only — no-op on desktops).

use crate::tips::{SystemSnapshot, Tip, TipCategory, TipPriority};
use crate::ScoreThresholds;

/// Evaluate battery health ratio (max / design capacity).
pub fn check(
    snap: &SystemSnapshot,
    tips: &mut Vec<Tip>,
    score: &mut i32,
    thresholds: &ScoreThresholds,
) {
    if !snap.has_battery {
        return;
    }

    let Some(health) = snap.battery_health_percent else {
        return;
    };

    if health < thresholds.battery_degraded {
        *score -= 10;
        tips.push(Tip {
            category: TipCategory::Battery,
            priority: TipPriority::High,
            title: "Battery health is degraded".into(),
            description: format!(
                "Battery health at {health:.0}%. Consider getting the battery serviced."
            ),
            action: "emerald-core battery".into(),
        });
    } else if health < thresholds.battery_wear {
        *score -= 5;
        tips.push(Tip {
            category: TipCategory::Battery,
            priority: TipPriority::Medium,
            title: "Battery showing wear".into(),
            description: format!(
                "Battery health at {health:.0}%. Normal for its age, monitor regularly."
            ),
            action: "emerald-core battery".into(),
        });
    }
}
