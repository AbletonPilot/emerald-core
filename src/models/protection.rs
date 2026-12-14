//! Protection data models
//!
//! Types for malware scanning and threat detection

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Severity level of a detected threat
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreatSeverity {
    /// Potentially unwanted but not malicious
    Low,
    /// Adware or browser hijacker
    Medium,
    /// Known malware or trojan
    High,
    /// Ransomware or rootkit
    Critical,
}

impl std::fmt::Display for ThreatSeverity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Low => write!(f, "Low"),
            Self::Medium => write!(f, "Medium"),
            Self::High => write!(f, "High"),
            Self::Critical => write!(f, "Critical"),
        }
    }
}

/// Category of threat
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreatCategory {
    /// Advertising software
    Adware,
    /// Generic malware
    Malware,
    /// Potentially Unwanted Application
    PUA,
    /// Trojan horse
    Trojan,
    /// Ransomware
    Ransomware,
    /// Browser hijacker
    BrowserHijacker,
    /// Suspicious LaunchAgent / LaunchDaemon
    SuspiciousAgent,
    /// Cryptominer
    Cryptominer,
}

impl std::fmt::Display for ThreatCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Adware => write!(f, "Adware"),
            Self::Malware => write!(f, "Malware"),
            Self::PUA => write!(f, "PUA"),
            Self::Trojan => write!(f, "Trojan"),
            Self::Ransomware => write!(f, "Ransomware"),
            Self::BrowserHijacker => write!(f, "Browser Hijacker"),
            Self::SuspiciousAgent => write!(f, "Suspicious Agent"),
            Self::Cryptominer => write!(f, "Cryptominer"),
        }
    }
}

/// Information about a detected threat
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreatInfo {
    /// Path to the infected/suspicious file or directory
    pub path: PathBuf,
    /// Name of the detected threat (e.g. "OSX.Shlayer.A")
    pub threat_name: String,
    /// Severity level
    pub severity: ThreatSeverity,
    /// Threat category
    pub category: ThreatCategory,
    /// Description of the threat
    pub description: String,
    /// Which detection pattern matched
    pub matched_rule: String,
}

/// Scan depth level for malware scanning
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScanDepth {
    /// Fast scan — checks only high-risk paths (Downloads, LaunchAgents)
    Quick,
    /// Moderate scan — adds /Applications and user apps
    Normal,
    /// Thorough scan — all paths with deeper directory traversal
    Deep,
}

impl std::fmt::Display for ScanDepth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Quick => write!(f, "Quick"),
            Self::Normal => write!(f, "Normal"),
            Self::Deep => write!(f, "Deep"),
        }
    }
}

/// Overall protection scan status
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ProtectionStatus {
    /// No threats found
    Clean,
    /// Threats were detected
    ThreatsFound(u32),
    /// Scan could not complete (permissions, errors)
    ScanIncomplete(String),
}

/// Terminal truth for a scan. Findings and completion are orthogonal: a
/// partial scan can still return confirmed findings without claiming complete
/// coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScanTerminal {
    Completed,
    Partial,
    Cancelled,
    Unsupported,
}

/// Redacted, typed reasons explaining why coverage was incomplete.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScanIssueReason {
    FileTooLarge,
    TotalBytesExceeded,
    EntryBudgetExceeded,
    DeadlineExceeded,
    ArchiveDepthExceeded,
    ArchiveEntryBudgetExceeded,
    ArchiveInspectionUnsupported,
    EncryptedArchiveUnsupported,
    PermissionDenied,
    InputUnavailable,
    IdentityChanged,
    CandidatePathBytesExceeded,
    FindingLimitExceeded,
}

impl std::fmt::Display for ProtectionStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Clean => write!(f, "Clean"),
            Self::ThreatsFound(n) => write!(f, "{n} threat(s) found"),
            Self::ScanIncomplete(reason) => write!(f, "Incomplete: {reason}"),
        }
    }
}

/// Result of a protection scan
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProtectionResult {
    /// List of detected threats
    pub threats: Vec<ThreatInfo>,
    /// Regular-file candidates that reached the scan completion point, excluding
    /// directories/app bundle roots. Coverage gaps are reported separately.
    pub files_scanned: u64,
    /// Total directories scanned
    pub directories_scanned: u64,
    /// Scan duration
    #[serde(with = "super::duration_serde")]
    pub scan_duration: Duration,
    /// Overall status
    pub status: ProtectionStatus,
    /// Whether every planned candidate was inspected.
    pub terminal: ScanTerminal,
    /// Safe typed coverage gaps; never contains raw paths or internal errors.
    pub issue_reasons: Vec<ScanIssueReason>,
}

impl ProtectionResult {
    /// Create an empty (clean) result
    pub fn clean(files_scanned: u64, duration: Duration) -> Self {
        Self {
            threats: Vec::new(),
            files_scanned,
            directories_scanned: 0,
            scan_duration: duration,
            status: ProtectionStatus::Clean,
            terminal: ScanTerminal::Completed,
            issue_reasons: Vec::new(),
        }
    }
}

impl Default for ProtectionResult {
    fn default() -> Self {
        Self {
            threats: Vec::new(),
            files_scanned: 0,
            directories_scanned: 0,
            scan_duration: Duration::ZERO,
            status: ProtectionStatus::ScanIncomplete("Scan was not run".to_string()),
            terminal: ScanTerminal::Unsupported,
            issue_reasons: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_threat_severity_display() {
        assert_eq!(ThreatSeverity::Low.to_string(), "Low");
        assert_eq!(ThreatSeverity::Medium.to_string(), "Medium");
        assert_eq!(ThreatSeverity::High.to_string(), "High");
        assert_eq!(ThreatSeverity::Critical.to_string(), "Critical");
    }

    #[test]
    fn test_threat_category_display() {
        assert_eq!(ThreatCategory::Adware.to_string(), "Adware");
        assert_eq!(ThreatCategory::Malware.to_string(), "Malware");
        assert_eq!(
            ThreatCategory::BrowserHijacker.to_string(),
            "Browser Hijacker"
        );
        assert_eq!(
            ThreatCategory::SuspiciousAgent.to_string(),
            "Suspicious Agent"
        );
    }

    #[test]
    fn test_protection_status_display() {
        assert_eq!(ProtectionStatus::Clean.to_string(), "Clean");
        assert_eq!(
            ProtectionStatus::ThreatsFound(3).to_string(),
            "3 threat(s) found"
        );
        assert_eq!(
            ProtectionStatus::ScanIncomplete("timeout".into()).to_string(),
            "Incomplete: timeout"
        );
    }

    #[test]
    fn test_protection_result_clean() {
        let result = ProtectionResult::clean(100, Duration::from_secs(5));
        assert!(result.threats.is_empty());
        assert_eq!(result.files_scanned, 100);
        assert_eq!(result.status, ProtectionStatus::Clean);
    }

    #[test]
    fn test_protection_result_default() {
        let result = ProtectionResult::default();
        assert_eq!(result.files_scanned, 0);
        assert!(matches!(result.status, ProtectionStatus::ScanIncomplete(_)));
    }

    #[test]
    fn test_threat_info_serde_roundtrip() {
        let threat = ThreatInfo {
            path: PathBuf::from("/tmp/malware"),
            threat_name: "OSX.Test.A".into(),
            severity: ThreatSeverity::High,
            category: ThreatCategory::Malware,
            description: "Test threat".into(),
            matched_rule: "rule_test".into(),
        };
        let json = serde_json::to_string(&threat).unwrap();
        let parsed: ThreatInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(threat, parsed);
    }

    #[test]
    fn test_protection_result_serde_roundtrip() {
        let result = ProtectionResult::clean(50, Duration::from_millis(2500));
        let json = serde_json::to_string(&result).unwrap();
        let parsed: ProtectionResult = serde_json::from_str(&json).unwrap();
        assert_eq!(result, parsed);
    }

    #[test]
    fn test_scan_depth_display() {
        assert_eq!(ScanDepth::Quick.to_string(), "Quick");
        assert_eq!(ScanDepth::Normal.to_string(), "Normal");
        assert_eq!(ScanDepth::Deep.to_string(), "Deep");
    }

    #[test]
    fn test_scan_depth_serde_roundtrip() {
        for depth in [ScanDepth::Quick, ScanDepth::Normal, ScanDepth::Deep] {
            let json = serde_json::to_string(&depth).unwrap();
            let parsed: ScanDepth = serde_json::from_str(&json).unwrap();
            assert_eq!(depth, parsed);
        }
    }
}
