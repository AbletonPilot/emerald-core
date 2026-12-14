//! Cache and log cleanup tip rule.

use crate::tips::{SystemSnapshot, Tip, TipCategory, TipPriority};
use crate::utils::format_bytes;
use crate::ScoreThresholds;

/// Evaluate accumulated user caches and log volumes.
pub fn check(
    snap: &SystemSnapshot,
    tips: &mut Vec<Tip>,
    score: &mut i32,
    thresholds: &ScoreThresholds,
) {
    let cache_mb = snap.cache_size_bytes / (1024 * 1024);
    if cache_mb > thresholds.cache_high_mb {
        *score -= 10;
        tips.push(Tip {
            category: TipCategory::Cleanup,
            priority: TipPriority::High,
            title: "Large system cache detected".into(),
            description: format!(
                "System caches are using {}. Cleaning can improve performance.",
                format_bytes(snap.cache_size_bytes)
            ),
            action: "emerald-core clean --dry-run".into(),
        });
    } else if cache_mb > thresholds.cache_moderate_mb {
        *score -= 5;
        tips.push(Tip {
            category: TipCategory::Cleanup,
            priority: TipPriority::Medium,
            title: "Moderate cache buildup".into(),
            description: format!(
                "System caches are using {}. Consider periodic cleanup.",
                format_bytes(snap.cache_size_bytes)
            ),
            action: "emerald-core clean --dry-run".into(),
        });
    }

    let log_mb = snap.log_size_bytes / (1024 * 1024);
    if log_mb > thresholds.log_high_mb {
        *score -= 5;
        tips.push(Tip {
            category: TipCategory::Cleanup,
            priority: TipPriority::Medium,
            title: "System logs are growing".into(),
            description: format!(
                "System logs are using {}. Running maintenance will rotate them.",
                format_bytes(snap.log_size_bytes)
            ),
            action: "emerald-core speed maintenance".into(),
        });
    }
}
