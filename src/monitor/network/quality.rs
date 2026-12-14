use std::fmt;

use serde::{Deserialize, Serialize};

use super::interfaces::{InterfaceType, NetworkInterface};

/// Connection quality rating
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionQuality {
    /// 90–100: Excellent
    Excellent,
    /// 70–89: Good
    Good,
    /// 50–69: Fair
    Fair,
    /// 30–49: Poor
    Poor,
    /// 0–29: Very Poor / No Connection
    VeryPoor,
}

impl ConnectionQuality {
    pub fn from_score(score: u8) -> Self {
        match score {
            90..=100 => Self::Excellent,
            70..=89 => Self::Good,
            50..=69 => Self::Fair,
            30..=49 => Self::Poor,
            _ => Self::VeryPoor,
        }
    }

    pub fn icon(&self) -> &'static str {
        match self {
            Self::Excellent => "🟢",
            Self::Good => "🟡",
            Self::Fair => "🟠",
            Self::Poor => "🔴",
            Self::VeryPoor => "⚫",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Excellent => "Excellent",
            Self::Good => "Good",
            Self::Fair => "Fair",
            Self::Poor => "Poor",
            Self::VeryPoor => "Very Poor",
        }
    }
}

impl fmt::Display for ConnectionQuality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Calculate overall connection quality score (0–100).
///
/// Wi-Fi signal quality is reported by Swift via CoreWLAN and not used in this
/// score; Wi-Fi and Ethernet are treated as equivalent reliable transports.
pub(super) fn calculate_quality_score(
    interfaces: &[NetworkInterface],
    internet_reachable: bool,
    dns_servers: &[String],
    gateway: Option<&String>,
) -> u8 {
    let mut score: f64 = 0.0;

    // 1. Has active interface with an IPv4 lease? (30 points)
    let has_active = interfaces
        .iter()
        .any(|i| i.is_active && i.ipv4.is_some() && i.interface_type != InterfaceType::Loopback);
    if has_active {
        score += 30.0;
    }

    // 2. Internet reachable? (30 points)
    if internet_reachable {
        score += 30.0;
    }

    // 3. Active wired or wireless transport present? (20 points)
    let has_real_transport = interfaces.iter().any(|i| {
        i.is_active
            && matches!(
                i.interface_type,
                InterfaceType::WiFi | InterfaceType::Ethernet
            )
    });
    if has_real_transport {
        score += 20.0;
    }

    // 4. Has DNS servers? (10 points)
    if !dns_servers.is_empty() {
        score += 10.0;
    }

    // 5. Has gateway? (10 points)
    if gateway.is_some() {
        score += 10.0;
    }

    (score as u8).min(100)
}
