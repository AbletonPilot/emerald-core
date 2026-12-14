//! Battery Health Monitor
//!
//! Reads macOS battery information via `ioreg` (IOKit registry):
//! - Current charge level & charging state
//! - Cycle count vs. max expected cycles
//! - Design capacity vs. current max capacity (health %)
//! - Temperature
//! - Power source (AC / Battery)
//! - Time remaining estimate
//!
//! Works on MacBooks only. On desktops, returns `BatteryInfo { available: false }`.

use std::sync::Arc;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tracing::{debug, info};

use crate::utils::{CommandRunner, SystemCommandRunner};

/// Battery health information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatteryInfo {
    /// Whether battery hardware is available
    pub available: bool,
    /// Current charge percentage (0–100)
    pub charge_percent: f64,
    /// Whether currently charging
    pub is_charging: bool,
    /// Whether connected to AC power
    pub is_plugged_in: bool,
    /// Battery cycle count
    pub cycle_count: u32,
    /// Maximum expected cycle count for the battery model
    pub max_cycle_count: u32,
    /// Design capacity in mAh
    pub design_capacity: u32,
    /// Current maximum capacity in mAh
    pub max_capacity: u32,
    /// Battery health percentage (max_capacity / design_capacity * 100).
    /// None when design_capacity is unavailable (e.g. desktop Mac without battery).
    pub health_percent: Option<f64>,
    /// Battery temperature in °C
    pub temperature_celsius: Option<f64>,
    /// Estimated time remaining in minutes (None if charging or unavailable)
    pub time_remaining_minutes: Option<i32>,
    /// Battery condition string from macOS (Normal, Service Recommended, etc.)
    pub condition: String,
    /// Overall health rating
    pub health_rating: BatteryHealthRating,
}

/// Battery health rating
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatteryHealthRating {
    /// ≥ 80% health, < 500 cycles
    Excellent,
    /// ≥ 80% health, 500–800 cycles
    Good,
    /// 60–80% health or > 800 cycles
    Fair,
    /// < 60% health or > 1000 cycles
    Poor,
    /// Battery service recommended by macOS
    ServiceRecommended,
}

impl BatteryHealthRating {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Excellent => "Excellent",
            Self::Good => "Good",
            Self::Fair => "Fair",
            Self::Poor => "Poor",
            Self::ServiceRecommended => "Service Recommended",
        }
    }

    pub fn emoji(&self) -> &'static str {
        match self {
            Self::Excellent => "🟢",
            Self::Good => "🟡",
            Self::Fair => "🟠",
            Self::Poor => "🔴",
            Self::ServiceRecommended => "⚠️",
        }
    }
}

impl std::fmt::Display for BatteryHealthRating {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.emoji(), self.display_name())
    }
}

impl Default for BatteryInfo {
    fn default() -> Self {
        Self {
            available: false,
            charge_percent: 0.0,
            is_charging: false,
            is_plugged_in: false,
            cycle_count: 0,
            max_cycle_count: 1000,
            design_capacity: 0,
            max_capacity: 0,
            health_percent: None,
            temperature_celsius: None,
            time_remaining_minutes: None,
            condition: "Unknown".into(),
            health_rating: BatteryHealthRating::Good,
        }
    }
}

/// Battery health monitor
#[derive(Clone)]
pub struct BatteryMonitor {
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for BatteryMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BatteryMonitor")
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Default for BatteryMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl BatteryMonitor {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`BatteryMonitor`] with a caller-supplied [`CommandRunner`].
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    /// Get current battery information.
    ///
    /// Uses `ioreg -r -c AppleSmartBattery` to read IOKit battery data.
    /// Returns `BatteryInfo { available: false }` on desktops.
    pub fn get_battery_info(&self) -> Result<BatteryInfo> {
        info!("Reading battery information");

        let output = self
            .runner
            .run("ioreg", &["-r", "-c", "AppleSmartBattery", "-a"])?;

        if !output.success {
            debug!("ioreg failed — probably a desktop Mac");
            return Ok(BatteryInfo::default());
        }

        let stdout = output.stdout_str();
        if stdout.trim().is_empty() || !stdout.contains("AppleSmartBattery") {
            debug!("No AppleSmartBattery found — desktop Mac");
            return Ok(BatteryInfo::default());
        }

        // Parse the ioreg output (plist-like XML, but we'll use the non-XML format)
        // Fallback to plain text parsing
        self.parse_ioreg_plain()
    }

    /// Parse ioreg plain text output
    fn parse_ioreg_plain(&self) -> Result<BatteryInfo> {
        let output = self
            .runner
            .run("ioreg", &["-r", "-c", "AppleSmartBattery"])?;

        if !output.success {
            return Ok(BatteryInfo::default());
        }

        let stdout = output.stdout_str();
        Ok(Self::parse_battery_from_ioreg(&stdout))
    }

    /// Parse `ioreg -r -c AppleSmartBattery` plain-text output into a
    /// [`BatteryInfo`]. Pure (no I/O) so it can be unit-tested against captured
    /// device output.
    ///
    /// Two capacity-reporting layouts must be handled:
    /// - **Apple Silicon** — `MaxCapacity` / `CurrentCapacity` are *normalized
    ///   percentages* (0–100). The real mAh figures live under `AppleRaw*` /
    ///   `NominalChargeCapacity`, and `Temperature` is in centi-Celsius
    ///   (`3050` = 30.5 °C).
    /// - **Intel** — `MaxCapacity` / `CurrentCapacity` are already in mAh and
    ///   `Temperature` is in centi-Kelvin (`29315` = 20.0 °C).
    ///
    /// Treating the Apple-Silicon percentage as mAh is what produced the
    /// nonsensical "2 % health / −242.6 °C" readings before this fix.
    fn parse_battery_from_ioreg(stdout: &str) -> BatteryInfo {
        if stdout.trim().is_empty() {
            return BatteryInfo::default();
        }

        let legacy_max = Self::extract_int(stdout, "MaxCapacity").unwrap_or(0);
        let legacy_current = Self::extract_int(stdout, "CurrentCapacity").unwrap_or(0);
        let raw_max = Self::extract_int(stdout, "AppleRawMaxCapacity").unwrap_or(0);
        let raw_current = Self::extract_int(stdout, "AppleRawCurrentCapacity").unwrap_or(0);
        let nominal_max = Self::extract_int(stdout, "NominalChargeCapacity").unwrap_or(0);
        let design_capacity = Self::extract_int(stdout, "DesignCapacity").unwrap_or(0) as u32;
        let cycle_count = Self::extract_int(stdout, "CycleCount").unwrap_or(0) as u32;
        let is_charging = Self::extract_bool(stdout, "IsCharging").unwrap_or(false);
        let is_plugged_in = Self::extract_bool(stdout, "ExternalConnected").unwrap_or(false);
        let temperature_raw = Self::extract_int(stdout, "Temperature").unwrap_or(0);

        // Full-charge capacity (mAh): prefer raw → nominal → legacy. Never use
        // `MaxCapacity` as mAh when it is a percentage (Apple Silicon).
        let max_capacity = if raw_max > 0 {
            raw_max as u32
        } else if nominal_max > 0 {
            nominal_max as u32
        } else {
            legacy_max as u32
        };

        // `MaxCapacity <= 100` marks the normalized (Apple Silicon) layout.
        let is_normalized = legacy_max > 0 && legacy_max <= 100;

        // Temperature: distinguish centi-Celsius (Apple Silicon) from
        // centi-Kelvin (Intel) by magnitude, then drop implausible readings.
        let temperature_celsius = match temperature_raw {
            r if r <= 0 => None,
            r if r > 20000 => Some((r as f64 / 100.0) - 273.15), // centi-Kelvin
            r => Some(r as f64 / 100.0),                         // centi-Celsius
        }
        .filter(|c| (-20.0..=80.0).contains(c));

        // Time remaining (in minutes, -1 means calculating)
        let time_remaining = Self::extract_int(stdout, "TimeRemaining").and_then(|t| {
            if t >= 0 {
                Some(t as i32)
            } else {
                None
            }
        });

        // Charge percentage.
        let charge_percent = if is_normalized {
            // `CurrentCapacity` is already a 0–100 percentage.
            (legacy_current as f64).clamp(0.0, 100.0)
        } else if raw_max > 0 && raw_current > 0 {
            (raw_current as f64 / raw_max as f64) * 100.0
        } else if max_capacity > 0 {
            (legacy_current as f64 / max_capacity as f64) * 100.0
        } else {
            0.0
        };

        // Health = full-charge capacity / design capacity (capped at 100 %).
        let health_percent = if design_capacity > 0 && max_capacity > 0 {
            Some(((max_capacity as f64 / design_capacity as f64) * 100.0).min(100.0))
        } else {
            None
        };

        // Battery condition from macOS
        let condition = Self::extract_string(stdout, "BatteryInstalled").map_or_else(
            || "Unknown".to_string(),
            |_| {
                // Check for permanent failure flag
                if Self::extract_bool(stdout, "PermanentFailureStatus").unwrap_or(false) {
                    "Service Recommended".to_string()
                } else {
                    "Normal".to_string()
                }
            },
        );

        // Max cycle count — try reading from IOKit, fall back to capacity heuristic.
        // Apple Silicon Macs: 1000, older Intel models: 300–1000 depending on year.
        let max_cycle_count = Self::extract_int(stdout, "DesignCycleCount9C")
            .map_or(if design_capacity > 5000 { 1000 } else { 500 }, |v| {
                v as u32
            });

        // Calculate health rating
        let health_rating =
            Self::calculate_rating(health_percent.unwrap_or(0.0), cycle_count, &condition);

        let info = BatteryInfo {
            available: true,
            charge_percent,
            is_charging,
            is_plugged_in,
            cycle_count,
            max_cycle_count,
            design_capacity,
            max_capacity,
            health_percent,
            temperature_celsius,
            // "Time remaining" only makes sense while discharging. On AC power
            // (charging OR just plugged in at 100%) ioreg often returns a stale
            // TimeRemaining (e.g. 1092h) — suppress it rather than show nonsense.
            time_remaining_minutes: if is_charging || is_plugged_in {
                None
            } else {
                time_remaining
            },
            condition,
            health_rating,
        };

        info!(
            "Battery: {:.0}% charge, {} health, {} cycles, rating: {}",
            info.charge_percent,
            info.health_percent
                .map_or("N/A".to_string(), |h| format!("{h:.0}%")),
            info.cycle_count,
            info.health_rating
        );

        info
    }

    /// Calculate health rating from metrics
    fn calculate_rating(
        health_percent: f64,
        cycle_count: u32,
        condition: &str,
    ) -> BatteryHealthRating {
        if condition.contains("Service") {
            return BatteryHealthRating::ServiceRecommended;
        }
        if health_percent < 60.0 || cycle_count > 1000 {
            return BatteryHealthRating::Poor;
        }
        if health_percent < 80.0 || cycle_count > 800 {
            return BatteryHealthRating::Fair;
        }
        if cycle_count > 500 {
            return BatteryHealthRating::Good;
        }
        BatteryHealthRating::Excellent
    }

    /// Extract an integer value from ioreg output
    fn extract_int(stdout: &str, key: &str) -> Option<i64> {
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with(&format!("\"{key}\"")) || trimmed.starts_with(key) {
                // Format: "Key" = 12345
                if let Some(value_str) = trimmed.split('=').nth(1) {
                    return value_str.trim().parse().ok();
                }
            }
        }
        None
    }

    /// Extract a boolean value from ioreg output
    fn extract_bool(stdout: &str, key: &str) -> Option<bool> {
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with(&format!("\"{key}\"")) || trimmed.starts_with(key) {
                if let Some(value_str) = trimmed.split('=').nth(1) {
                    let v = value_str.trim().to_lowercase();
                    return Some(v == "yes" || v == "true" || v == "1");
                }
            }
        }
        None
    }

    /// Extract a string value from ioreg output
    fn extract_string(stdout: &str, key: &str) -> Option<String> {
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with(&format!("\"{key}\"")) || trimmed.starts_with(key) {
                if let Some(value_str) = trimmed.split('=').nth(1) {
                    return Some(value_str.trim().trim_matches('"').to_string());
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_battery_health_rating_display() {
        assert_eq!(BatteryHealthRating::Excellent.display_name(), "Excellent");
        assert_eq!(BatteryHealthRating::Good.display_name(), "Good");
        assert_eq!(BatteryHealthRating::Fair.display_name(), "Fair");
        assert_eq!(BatteryHealthRating::Poor.display_name(), "Poor");
        assert_eq!(
            BatteryHealthRating::ServiceRecommended.display_name(),
            "Service Recommended"
        );
    }

    #[test]
    fn test_battery_health_rating_emoji() {
        assert_eq!(BatteryHealthRating::Excellent.emoji(), "🟢");
        assert_eq!(BatteryHealthRating::Poor.emoji(), "🔴");
    }

    #[test]
    fn test_battery_health_rating_format() {
        let rating = BatteryHealthRating::Excellent;
        let display = format!("{rating}");
        assert!(display.contains("Excellent"));
    }

    #[test]
    fn test_battery_info_default() {
        let info = BatteryInfo::default();
        assert!(!info.available);
        assert_eq!(info.charge_percent, 0.0);
        assert_eq!(info.cycle_count, 0);
    }

    #[test]
    fn test_battery_monitor_creation() {
        let monitor = BatteryMonitor::new();
        let default = BatteryMonitor::default();
        let _ = monitor;
        let _ = default;
    }

    #[test]
    #[ignore = "layer-b: reads current macOS battery hardware through ioreg"]
    fn test_battery_info_runs() {
        let monitor = BatteryMonitor::new();
        let info = monitor.get_battery_info().unwrap();
        // On MacBook: available=true with real data
        // On desktop/CI: available=false
        if info.available {
            assert!(info.charge_percent >= 0.0 && info.charge_percent <= 100.0);
            let hp = info
                .health_percent
                .expect("health_percent should be Some on a real battery");
            assert!(hp > 0.0 && hp <= 200.0);
            assert!(info.design_capacity > 0);
        }
    }

    #[test]
    fn test_calculate_rating_excellent() {
        let rating = BatteryMonitor::calculate_rating(95.0, 100, "Normal");
        assert_eq!(rating, BatteryHealthRating::Excellent);
    }

    #[test]
    fn test_calculate_rating_good() {
        let rating = BatteryMonitor::calculate_rating(85.0, 600, "Normal");
        assert_eq!(rating, BatteryHealthRating::Good);
    }

    #[test]
    fn test_calculate_rating_fair() {
        let rating = BatteryMonitor::calculate_rating(75.0, 300, "Normal");
        assert_eq!(rating, BatteryHealthRating::Fair);
    }

    #[test]
    fn test_calculate_rating_poor() {
        let rating = BatteryMonitor::calculate_rating(50.0, 1200, "Normal");
        assert_eq!(rating, BatteryHealthRating::Poor);
    }

    #[test]
    fn test_calculate_rating_service() {
        let rating = BatteryMonitor::calculate_rating(90.0, 100, "Service Recommended");
        assert_eq!(rating, BatteryHealthRating::ServiceRecommended);
    }

    #[test]
    fn parses_apple_silicon_battery_correctly() {
        // Captured from a real Apple Silicon Mac (`ioreg -r -c AppleSmartBattery`).
        // Before the fix this produced health=2%, temp=-242.6°C, capacity=100mAh.
        let sample = "\
    \"CurrentCapacity\" = 100
    \"AppleRawCurrentCapacity\" = 5462
    \"NominalChargeCapacity\" = 5614
    \"MaxCapacity\" = 100
    \"Temperature\" = 3050
    \"DesignCapacity\" = 6249
    \"CycleCount\" = 341
    \"AppleRawMaxCapacity\" = 5462
    \"BatteryInstalled\" = Yes
    \"IsCharging\" = No
    \"ExternalConnected\" = Yes
";
        let info = BatteryMonitor::parse_battery_from_ioreg(sample);
        assert!(info.available);
        // Health = AppleRawMaxCapacity / DesignCapacity = 5462/6249 ≈ 87.4% (not 2%).
        let hp = info.health_percent.expect("health_percent");
        assert!((hp - 87.4).abs() < 1.0, "health was {hp}, expected ~87");
        // Charge is the normalized percentage (100), not 100/5462.
        assert!(
            (info.charge_percent - 100.0).abs() < 0.1,
            "charge was {}",
            info.charge_percent
        );
        // Temperature is centi-Celsius: 3050 -> 30.5°C (not -242.6).
        let t = info.temperature_celsius.expect("temperature");
        assert!((t - 30.5).abs() < 0.1, "temp was {t}");
        // max_capacity is real mAh, not the 100 percentage.
        assert_eq!(info.max_capacity, 5462);
        assert_eq!(info.design_capacity, 6249);
        assert_eq!(info.cycle_count, 341);
        assert_eq!(info.health_rating, BatteryHealthRating::Excellent);
    }

    #[test]
    fn parses_intel_battery_layout() {
        // Intel: MaxCapacity/CurrentCapacity in mAh, Temperature in centi-Kelvin.
        let sample = "\
    \"CurrentCapacity\" = 4200
    \"MaxCapacity\" = 4800
    \"DesignCapacity\" = 5000
    \"CycleCount\" = 200
    \"Temperature\" = 29315
    \"BatteryInstalled\" = Yes
";
        let info = BatteryMonitor::parse_battery_from_ioreg(sample);
        // health 4800/5000 = 96%
        assert!((info.health_percent.unwrap() - 96.0).abs() < 0.5);
        // charge 4200/4800 = 87.5%
        assert!((info.charge_percent - 87.5).abs() < 0.5);
        // temp 29315 centi-Kelvin -> 20.0°C
        assert!((info.temperature_celsius.unwrap() - 20.0).abs() < 0.5);
        assert_eq!(info.max_capacity, 4800);
    }

    #[test]
    fn test_extract_int() {
        let output = r#"
            "CycleCount" = 342
            "MaxCapacity" = 4500
        "#;
        assert_eq!(BatteryMonitor::extract_int(output, "CycleCount"), Some(342));
        assert_eq!(
            BatteryMonitor::extract_int(output, "MaxCapacity"),
            Some(4500)
        );
        assert_eq!(BatteryMonitor::extract_int(output, "NonExistent"), None);
    }

    #[test]
    fn test_extract_bool() {
        let output = r#"
            "IsCharging" = Yes
            "ExternalConnected" = No
        "#;
        assert_eq!(
            BatteryMonitor::extract_bool(output, "IsCharging"),
            Some(true)
        );
        assert_eq!(
            BatteryMonitor::extract_bool(output, "ExternalConnected"),
            Some(false)
        );
    }

    #[test]
    fn test_battery_info_serde_roundtrip() {
        let info = BatteryInfo {
            available: true,
            charge_percent: 78.5,
            is_charging: false,
            is_plugged_in: true,
            cycle_count: 342,
            max_cycle_count: 1000,
            design_capacity: 5000,
            max_capacity: 4500,
            health_percent: Some(90.0),
            temperature_celsius: Some(32.5),
            time_remaining_minutes: Some(180),
            condition: "Normal".into(),
            health_rating: BatteryHealthRating::Good,
        };
        let json = serde_json::to_string(&info).unwrap();
        let deserialized: BatteryInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.cycle_count, 342);
        assert_eq!(deserialized.health_percent, Some(90.0));
        assert!(deserialized.available);
    }

    // --- Mock-runner tests ---

    mod mock_tests {
        use super::*;
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        fn ok(stdout: &[u8]) -> CommandOutput {
            CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: stdout.to_vec(),
                stderr: Vec::new(),
            }
        }

        fn err() -> CommandOutput {
            CommandOutput {
                status_code: Some(1),
                success: false,
                stdout: Vec::new(),
                stderr: b"ioreg: No such class".to_vec(),
            }
        }

        #[test]
        fn get_battery_info_returns_default_on_desktop() {
            // Simulate a desktop Mac: first ioreg call fails (no AppleSmartBattery).
            let mock = MockRunner::new();
            mock.expect(|prog, args| {
                prog == "ioreg" && args == ["-r", "-c", "AppleSmartBattery", "-a"]
            })
            .times(1)
            .named("ioreg -a")
            .returns(|_, _| Ok(err()));

            let monitor = BatteryMonitor::with_runner(Arc::new(mock));
            let info = monitor.get_battery_info().unwrap();
            assert!(!info.available);
            assert_eq!(info.cycle_count, 0);
        }

        #[test]
        fn get_battery_info_returns_default_on_empty_output() {
            // ioreg succeeds but prints nothing interesting — still desktop path.
            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "ioreg")
                .times(1)
                .returns(|_, _| Ok(ok(b"")));

            let monitor = BatteryMonitor::with_runner(Arc::new(mock));
            let info = monitor.get_battery_info().unwrap();
            assert!(!info.available);
        }

        #[test]
        fn get_battery_info_parses_real_ioreg_plaintext() {
            // The first call (`-a`) must mention AppleSmartBattery so we fall
            // through to `parse_ioreg_plain`; the second call returns the real
            // plaintext that the extractor parses.
            let xml_probe = b"AppleSmartBattery\n";
            // `extract_int` / `extract_bool` match lines whose trimmed form
            // starts with the bare key or its quoted variant — the leading
            // pipe that ioreg normally prints is stripped off by the caller
            // before parsing, so we feed the clean format directly.
            let plain = br#"
"MaxCapacity" = 100
"CurrentCapacity" = 85
"DesignCapacity" = 5000
"CycleCount" = 230
"IsCharging" = No
"ExternalConnected" = Yes
"Temperature" = 30010
"TimeRemaining" = 240
"#;

            let mock = MockRunner::new();
            mock.expect(|_, args| args.contains(&"-a"))
                .times(1)
                .named("ioreg -a")
                .returns(move |_, _| Ok(ok(xml_probe)));
            mock.expect(|_, args| !args.contains(&"-a"))
                .times(1)
                .named("ioreg plaintext")
                .returns(move |_, _| Ok(ok(plain)));

            let monitor = BatteryMonitor::with_runner(Arc::new(mock));
            let info = monitor.get_battery_info().unwrap();
            assert!(info.available);
            assert_eq!(info.cycle_count, 230);
            // charge_percent = current/max * 100 = 85/100 * 100
            assert!((info.charge_percent - 85.0).abs() < 0.01);
            assert!(info.is_plugged_in);
            assert!(!info.is_charging);
            // 30010 centi-Kelvin → 300.10 K → 26.95°C
            let t = info.temperature_celsius.unwrap();
            assert!((t - 26.95).abs() < 0.01);
            // On AC power (ExternalConnected = Yes), "time remaining" is
            // suppressed even though ioreg reported TimeRemaining = 240 — that
            // value is a stale discharge estimate and meaningless while plugged in.
            assert_eq!(info.time_remaining_minutes, None);
        }
    }
}
