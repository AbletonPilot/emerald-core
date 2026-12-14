//! User personalization for the [`TipsEngine`](super::TipsEngine).
//!
//! Combines two orthogonal axes:
//!
//! 1. **Preset** ([`TipsPreset`]) — a bundle of [`ScoreThresholds`] tuned for
//!    a usage pattern (e.g. developers tolerate higher RAM / cache usage;
//!    content creators need aggressive disk-space nudging).
//! 2. **Category toggles** ([`TipsProfile::enabled_categories`]) — which
//!    [`TipCategory`](super::TipCategory) values should produce tips at all.
//!    Disabling a category skips both its tip push *and* its score
//!    deduction, so the health score reflects only what the user cares
//!    about.
//!
//! A [`TipsProfile::balanced()`] profile reproduces the pre-personalization
//! behavior exactly.
//!
//! ```no_run
//! use emerald_core::tips::{TipsEngine, TipsProfile, TipCategory};
//!
//! let profile = TipsProfile::developer().without_category(TipCategory::Battery);
//! let engine = TipsEngine::new();
//! let report = engine.generate_tips_with_profile(&profile).unwrap();
//! ```
//!
//! Serialization is supported via serde so Swift GUI preferences can
//! round-trip through the FFI layer.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::ScoreThresholds;

use super::TipCategory;

/// Named personalization presets that adjust [`ScoreThresholds`] for a
/// target audience.
///
/// The enum itself is small and Copy; call [`TipsPreset::thresholds`] to
/// materialize the actual threshold values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum TipsPreset {
    /// Default tuning — matches [`ScoreThresholds::default`] exactly.
    #[default]
    Balanced,
    /// Developers routinely run 80%+ RAM with heavy build caches. Raise
    /// memory / cache thresholds and tolerate longer uptimes.
    Developer,
    /// Mainstream users want earlier nudges for memory, startup items,
    /// and maintenance staleness.
    Consumer,
    /// Editors handle large project files. Tighten disk + TM snapshot
    /// checks, relax cache thresholds (scratch files).
    ContentCreator,
}

impl TipsPreset {
    /// Stable short identifier used for FFI string enums.
    pub fn slug(&self) -> &'static str {
        match self {
            Self::Balanced => "balanced",
            Self::Developer => "developer",
            Self::Consumer => "consumer",
            Self::ContentCreator => "content_creator",
        }
    }

    /// Parse a slug back to a preset, case-insensitively.
    ///
    /// Returns [`TipsPreset::Balanced`] for unknown values to preserve
    /// forward compatibility with future presets shipped by the Swift GUI.
    pub fn from_slug(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "developer" | "dev" => Self::Developer,
            "consumer" | "general" => Self::Consumer,
            "content_creator" | "creator" | "content-creator" => Self::ContentCreator,
            _ => Self::Balanced,
        }
    }

    /// Materialize the [`ScoreThresholds`] associated with this preset.
    pub fn thresholds(&self) -> ScoreThresholds {
        let base = ScoreThresholds::default();
        match self {
            Self::Balanced => base,
            Self::Developer => ScoreThresholds {
                // Developers tolerate higher RAM and caches.
                memory_low: 75.0,
                memory_high: 88.0,
                memory_critical: 95.0,
                cache_moderate_mb: 8_000,
                cache_high_mb: 25_000,
                log_high_mb: 4_000,
                // Long-running dev boxes — relax the reboot nudge.
                uptime_moderate_days: 30,
                uptime_high_days: 60,
                // Devs also tend to accumulate login items (helpers, VPNs).
                startup_moderate: 15,
                startup_high: 25,
                ..base
            },
            Self::Consumer => ScoreThresholds {
                // Earlier warnings across the board.
                memory_low: 55.0,
                memory_high: 72.0,
                memory_critical: 85.0,
                disk_warning: 60.0,
                disk_high: 75.0,
                disk_critical: 90.0,
                startup_moderate: 5,
                startup_high: 10,
                uptime_moderate_days: 7,
                uptime_high_days: 21,
                ..base
            },
            Self::ContentCreator => ScoreThresholds {
                // Large media files — tighten disk and TM thresholds.
                disk_warning: 65.0,
                disk_high: 80.0,
                disk_critical: 92.0,
                tm_snapshot_threshold: 3,
                // Editing scratch caches are expected; relax cache alerts.
                cache_moderate_mb: 10_000,
                cache_high_mb: 30_000,
                // Battery health matters for on-location work.
                battery_wear: 88.0,
                battery_degraded: 75.0,
                ..base
            },
        }
    }
}

/// A complete personalization profile: preset + enabled categories.
///
/// Construct via one of the named builders (`balanced`, `developer`,
/// `consumer`, `content_creator`) and use [`with_category`],
/// [`without_category`], or [`with_thresholds`] to fine-tune.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TipsProfile {
    preset: TipsPreset,
    thresholds: ScoreThresholds,
    enabled_categories: HashSet<TipCategory>,
}

impl Default for TipsProfile {
    fn default() -> Self {
        Self::balanced()
    }
}

impl TipsProfile {
    /// Balanced profile — identical behavior to the pre-personalization
    /// engine (all categories enabled, default thresholds).
    pub fn balanced() -> Self {
        Self::from_preset(TipsPreset::Balanced)
    }

    /// Developer preset: higher RAM/cache tolerance, longer uptime window.
    pub fn developer() -> Self {
        Self::from_preset(TipsPreset::Developer)
    }

    /// Consumer preset: earlier warnings tuned for mainstream usage.
    pub fn consumer() -> Self {
        Self::from_preset(TipsPreset::Consumer)
    }

    /// Content creator preset: aggressive disk/TM nudging, relaxed caches.
    pub fn content_creator() -> Self {
        Self::from_preset(TipsPreset::ContentCreator)
    }

    /// Build a profile from a preset with all categories enabled.
    pub fn from_preset(preset: TipsPreset) -> Self {
        Self {
            preset,
            thresholds: preset.thresholds(),
            enabled_categories: Self::all_categories(),
        }
    }

    /// Active preset identity. Note: if the caller overrode thresholds via
    /// [`TipsProfile::with_thresholds`], the preset is still reported here
    /// as the provenance hint.
    pub fn preset(&self) -> TipsPreset {
        self.preset
    }

    /// Effective thresholds used for scoring.
    pub fn thresholds(&self) -> &ScoreThresholds {
        &self.thresholds
    }

    /// Override the thresholds while keeping the preset tag.
    pub fn with_thresholds(mut self, thresholds: ScoreThresholds) -> Self {
        self.thresholds = thresholds;
        self
    }

    /// Check whether a category is enabled.
    pub fn is_category_enabled(&self, category: TipCategory) -> bool {
        self.enabled_categories.contains(&category)
    }

    /// Enable a category (idempotent).
    pub fn with_category(mut self, category: TipCategory) -> Self {
        self.enabled_categories.insert(category);
        self
    }

    /// Disable a category (idempotent). Also skips the score deduction
    /// from that category's rule.
    pub fn without_category(mut self, category: TipCategory) -> Self {
        self.enabled_categories.remove(&category);
        self
    }

    /// Replace the enabled set entirely.
    pub fn with_enabled_categories(
        mut self,
        categories: impl IntoIterator<Item = TipCategory>,
    ) -> Self {
        self.enabled_categories = categories.into_iter().collect();
        self
    }

    /// Snapshot of all categories the profile currently accepts.
    pub fn enabled_categories(&self) -> Vec<TipCategory> {
        let mut v: Vec<_> = self.enabled_categories.iter().copied().collect();
        v.sort_by(|a, b| a.name().cmp(b.name()));
        v
    }

    fn all_categories() -> HashSet<TipCategory> {
        [
            TipCategory::Memory,
            TipCategory::DiskSpace,
            TipCategory::Cleanup,
            TipCategory::Startup,
            TipCategory::Maintenance,
            TipCategory::Security,
            TipCategory::Battery,
            TipCategory::Network,
            TipCategory::Applications,
        ]
        .into_iter()
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_matches_default_thresholds() {
        let profile = TipsProfile::balanced();
        let defaults = ScoreThresholds::default();
        assert_eq!(profile.thresholds().memory_high, defaults.memory_high);
        assert_eq!(profile.thresholds().disk_high, defaults.disk_high);
        assert_eq!(profile.preset(), TipsPreset::Balanced);
    }

    #[test]
    fn developer_relaxes_memory_and_cache() {
        let dev = TipsProfile::developer();
        let base = ScoreThresholds::default();
        assert!(dev.thresholds().memory_high > base.memory_high);
        assert!(dev.thresholds().cache_high_mb > base.cache_high_mb);
        assert!(dev.thresholds().uptime_high_days > base.uptime_high_days);
    }

    #[test]
    fn consumer_tightens_thresholds() {
        let cons = TipsProfile::consumer();
        let base = ScoreThresholds::default();
        assert!(cons.thresholds().memory_high < base.memory_high);
        assert!(cons.thresholds().disk_high < base.disk_high);
        assert!(cons.thresholds().startup_high < base.startup_high);
    }

    #[test]
    fn content_creator_tightens_disk_and_tm() {
        let cc = TipsProfile::content_creator();
        let base = ScoreThresholds::default();
        assert!(cc.thresholds().disk_high < base.disk_high);
        assert!(cc.thresholds().tm_snapshot_threshold < base.tm_snapshot_threshold);
        assert!(cc.thresholds().cache_high_mb > base.cache_high_mb);
    }

    #[test]
    fn default_profile_has_every_category_enabled() {
        let profile = TipsProfile::default();
        for cat in [
            TipCategory::Memory,
            TipCategory::DiskSpace,
            TipCategory::Cleanup,
            TipCategory::Startup,
            TipCategory::Maintenance,
            TipCategory::Security,
            TipCategory::Battery,
            TipCategory::Network,
            TipCategory::Applications,
        ] {
            assert!(profile.is_category_enabled(cat), "{cat:?} disabled");
        }
    }

    #[test]
    fn without_category_disables_exactly_one() {
        let profile = TipsProfile::balanced().without_category(TipCategory::Battery);
        assert!(!profile.is_category_enabled(TipCategory::Battery));
        assert!(profile.is_category_enabled(TipCategory::Memory));
        assert!(profile.is_category_enabled(TipCategory::Security));
    }

    #[test]
    fn with_category_is_idempotent() {
        let profile = TipsProfile::balanced()
            .with_category(TipCategory::Memory)
            .with_category(TipCategory::Memory);
        assert!(profile.is_category_enabled(TipCategory::Memory));
        assert_eq!(profile.enabled_categories().len(), 9);
    }

    #[test]
    fn with_enabled_categories_replaces_set() {
        let profile = TipsProfile::balanced()
            .with_enabled_categories([TipCategory::Memory, TipCategory::Security]);
        assert!(profile.is_category_enabled(TipCategory::Memory));
        assert!(profile.is_category_enabled(TipCategory::Security));
        assert!(!profile.is_category_enabled(TipCategory::Battery));
        assert_eq!(profile.enabled_categories().len(), 2);
    }

    #[test]
    fn with_thresholds_keeps_preset_tag() {
        let custom = ScoreThresholds {
            memory_high: 50.0,
            ..ScoreThresholds::default()
        };
        let profile = TipsProfile::developer().with_thresholds(custom);
        assert_eq!(profile.preset(), TipsPreset::Developer);
        assert_eq!(profile.thresholds().memory_high, 50.0);
    }

    #[test]
    fn preset_slug_roundtrip() {
        for preset in [
            TipsPreset::Balanced,
            TipsPreset::Developer,
            TipsPreset::Consumer,
            TipsPreset::ContentCreator,
        ] {
            assert_eq!(TipsPreset::from_slug(preset.slug()), preset);
        }
    }

    #[test]
    fn preset_from_slug_is_case_insensitive_and_accepts_aliases() {
        assert_eq!(TipsPreset::from_slug("DEV"), TipsPreset::Developer);
        assert_eq!(TipsPreset::from_slug("Creator"), TipsPreset::ContentCreator);
        assert_eq!(
            TipsPreset::from_slug("content-creator"),
            TipsPreset::ContentCreator
        );
        assert_eq!(TipsPreset::from_slug("general"), TipsPreset::Consumer);
    }

    #[test]
    fn preset_from_slug_falls_back_to_balanced() {
        assert_eq!(TipsPreset::from_slug("bogus"), TipsPreset::Balanced);
        assert_eq!(TipsPreset::from_slug(""), TipsPreset::Balanced);
    }

    #[test]
    fn profile_round_trips_through_serde() {
        let original = TipsProfile::developer().without_category(TipCategory::Battery);
        let json = serde_json::to_string(&original).unwrap();
        let restored: TipsProfile = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.preset(), TipsPreset::Developer);
        assert!(!restored.is_category_enabled(TipCategory::Battery));
        assert!(restored.is_category_enabled(TipCategory::Memory));
    }
}
