//! Memory pressure tip rule.

use crate::tips::{SystemSnapshot, Tip, TipCategory, TipPriority};
use crate::utils::format_bytes;
use crate::ScoreThresholds;

/// Evaluate RAM pressure against the configured thresholds.
pub fn check(
    snap: &SystemSnapshot,
    tips: &mut Vec<Tip>,
    score: &mut i32,
    thresholds: &ScoreThresholds,
) {
    if snap.memory_usage_percent > thresholds.memory_critical {
        *score -= 20;
        tips.push(Tip {
            category: TipCategory::Memory,
            priority: TipPriority::Critical,
            title: "Memory pressure is critical".into(),
            description: format!(
                "RAM usage at {:.0}% — only {} available. Close unused apps or free memory.",
                snap.memory_usage_percent,
                format_bytes(snap.memory_available_bytes)
            ),
            action: "emerald-core speed ram".into(),
        });
    } else if snap.memory_usage_percent > thresholds.memory_high {
        *score -= 12;
        tips.push(Tip {
            category: TipCategory::Memory,
            priority: TipPriority::High,
            title: "Memory usage is high".into(),
            description: format!(
                "RAM usage at {:.0}% — {} available. Consider freeing memory.",
                snap.memory_usage_percent,
                format_bytes(snap.memory_available_bytes)
            ),
            action: "emerald-core speed ram".into(),
        });
    } else if snap.memory_usage_percent > thresholds.memory_low {
        *score -= 5;
        tips.push(Tip {
            category: TipCategory::Memory,
            priority: TipPriority::Low,
            title: "Memory usage is moderate".into(),
            description: format!(
                "RAM usage at {:.0}% — {} available. System is running normally.",
                snap.memory_usage_percent,
                format_bytes(snap.memory_available_bytes)
            ),
            action: "emerald-core speed ram".into(),
        });
    }
}
