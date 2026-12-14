//! Malware detection rules for macOS
//!
//! Built-in pattern definitions for known macOS threats including:
//! - Adware (Genieo, VSearch, Conduit, etc.)
//! - Trojans (Shlayer, Bundlore, etc.)
//! - PUA (MacKeeper, Advanced Mac Cleaner, etc.)
//! - Suspicious LaunchAgents/LaunchDaemons
//! - Cryptominers
//! - Browser hijackers

use crate::models::protection::{ThreatCategory, ThreatSeverity};

/// A detection pattern that can match against files
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetectionPattern {
    /// Match by exact file name
    FileName(String),
    /// Match by file name containing a substring
    FileNameContains(String),
    /// Match by bundle identifier (from Info.plist)
    BundleId(String),
    /// Match by path prefix
    PathPrefix(String),
    /// Match by LaunchAgent/Daemon label in plist
    LaunchAgentLabel(String),
    /// Match by SHA-256 hash of the file
    Sha256(String),
    /// Match when the .app bundle has an invalid/missing code signature
    UnsignedApp,
}

/// A single malware detection rule
#[derive(Debug, Clone)]
pub struct MalwareRule {
    /// Unique rule identifier
    pub id: &'static str,
    /// Human-readable threat name
    pub name: &'static str,
    /// Description of the threat
    pub description: &'static str,
    /// Threat category
    pub category: ThreatCategory,
    /// Threat severity
    pub severity: ThreatSeverity,
    /// Detection patterns (any match triggers detection)
    pub patterns: Vec<DetectionPattern>,
}

/// Load all built-in malware detection rules
pub fn load_builtin_rules() -> Vec<MalwareRule> {
    vec![
        // ── Adware ──────────────────────────────────────────────────────
        MalwareRule {
            id: "OSX.Genieo",
            name: "OSX/Genieo",
            description:
                "Genieo adware — injects ads into web browsers and modifies search settings",
            category: ThreatCategory::Adware,
            severity: ThreatSeverity::Medium,
            patterns: vec![
                DetectionPattern::BundleId("com.genieo.completer".into()),
                DetectionPattern::BundleId("com.genieoinnovation.macextension".into()),
                DetectionPattern::LaunchAgentLabel("com.genieo.engine.plist".into()),
                DetectionPattern::LaunchAgentLabel("com.genieo.completer.update.plist".into()),
                DetectionPattern::FileNameContains("Genieo".into()),
            ],
        },
        MalwareRule {
            id: "OSX.VSearch",
            name: "OSX/VSearch",
            description: "VSearch adware — browser hijacker and ad injector",
            category: ThreatCategory::Adware,
            severity: ThreatSeverity::Medium,
            patterns: vec![
                DetectionPattern::BundleId("com.vsearch.VSSearch".into()),
                DetectionPattern::LaunchAgentLabel("com.vsearch.agent.plist".into()),
                DetectionPattern::LaunchAgentLabel("com.vsearch.daemon.plist".into()),
                DetectionPattern::LaunchAgentLabel("com.vsearch.helper.plist".into()),
                DetectionPattern::PathPrefix("/Library/Application Support/VSearch".into()),
            ],
        },
        MalwareRule {
            id: "OSX.Conduit",
            name: "OSX/Conduit",
            description: "Conduit search hijacker — modifies browser homepage and search engine",
            category: ThreatCategory::BrowserHijacker,
            severity: ThreatSeverity::Medium,
            patterns: vec![
                DetectionPattern::BundleId("com.conduit.loader".into()),
                DetectionPattern::FileNameContains("ConduitSearch".into()),
                DetectionPattern::FileNameContains("conduit".into()),
            ],
        },
        MalwareRule {
            id: "OSX.InstallCore",
            name: "OSX/InstallCore",
            description: "InstallCore adware bundler — wraps legitimate software with adware",
            category: ThreatCategory::Adware,
            severity: ThreatSeverity::Medium,
            patterns: vec![
                DetectionPattern::BundleId("com.installcore".into()),
                DetectionPattern::FileNameContains("InstallCore".into()),
            ],
        },
        MalwareRule {
            id: "OSX.Pirrit",
            name: "OSX/Pirrit",
            description: "Pirrit adware — injects advertisements and tracks browsing activity",
            category: ThreatCategory::Adware,
            severity: ThreatSeverity::High,
            patterns: vec![
                DetectionPattern::BundleId("com.Pirrit.pma.MainApp".into()),
                DetectionPattern::LaunchAgentLabel("com.Pirrit.pma.AdModule".into()),
                DetectionPattern::FileNameContains("Pirrit".into()),
                DetectionPattern::PathPrefix("/Library/Application Support/Pirrit".into()),
            ],
        },
        // ── Trojans ─────────────────────────────────────────────────────
        MalwareRule {
            id: "OSX.Shlayer",
            name: "OSX/Shlayer",
            description: "Shlayer trojan — disguised as Flash Player update, installs adware",
            category: ThreatCategory::Trojan,
            severity: ThreatSeverity::High,
            patterns: vec![
                DetectionPattern::FileName("AdobeFlashPlayer.app".into()),
                DetectionPattern::FileName("AdobeFlashPlayerInstaller.app".into()),
                DetectionPattern::FileNameContains("AdobeFlashPlayer".into()),
                DetectionPattern::PathPrefix("/tmp/.mount_".into()),
                DetectionPattern::BundleId("com.AdobeFlashPlayer.flashfp".into()),
            ],
        },
        MalwareRule {
            id: "OSX.Bundlore",
            name: "OSX/Bundlore",
            description: "Bundlore trojan — downloads and installs additional adware",
            category: ThreatCategory::Trojan,
            severity: ThreatSeverity::High,
            patterns: vec![
                DetectionPattern::BundleId("com.bundlore.Bundlore".into()),
                DetectionPattern::LaunchAgentLabel("com.bundlore.helper".into()),
                DetectionPattern::FileNameContains("Bundlore".into()),
            ],
        },
        MalwareRule {
            id: "OSX.Eleanor",
            name: "OSX/Eleanor",
            description: "Eleanor backdoor trojan — creates hidden Tor service for remote access",
            category: ThreatCategory::Trojan,
            severity: ThreatSeverity::Critical,
            patterns: vec![
                DetectionPattern::LaunchAgentLabel("com.getdropbox.dropbox.integ".into()),
                DetectionPattern::LaunchAgentLabel("com.getdropbox.dropbox.update".into()),
            ],
        },
        MalwareRule {
            id: "OSX.CookieMiner",
            name: "OSX/CookieMiner",
            description: "CookieMiner — steals browser cookies and cryptocurrency credentials",
            category: ThreatCategory::Trojan,
            severity: ThreatSeverity::Critical,
            patterns: vec![
                DetectionPattern::FileNameContains("harmlesslittlecode".into()),
                DetectionPattern::FileNameContains("CookieMiner".into()),
            ],
        },
        // ── PUA (Potentially Unwanted Applications) ─────────────────────
        MalwareRule {
            id: "OSX.MacKeeper",
            name: "OSX/MacKeeper",
            description: "MacKeeper — aggressive PUA with misleading system alerts",
            category: ThreatCategory::PUA,
            severity: ThreatSeverity::Low,
            patterns: vec![
                DetectionPattern::BundleId("com.mackeeper.MacKeeper".into()),
                DetectionPattern::BundleId("com.zeobit.MacKeeper".into()),
                DetectionPattern::FileName("MacKeeper.app".into()),
            ],
        },
        MalwareRule {
            id: "OSX.AdvancedMacCleaner",
            name: "OSX/AdvancedMacCleaner",
            description: "Advanced Mac Cleaner — fake optimization PUA with scare tactics",
            category: ThreatCategory::PUA,
            severity: ThreatSeverity::Low,
            patterns: vec![
                DetectionPattern::BundleId("com.pcvark.Advanced-Mac-Cleaner".into()),
                DetectionPattern::LaunchAgentLabel("com.pcv.hlpramc.plist".into()),
                DetectionPattern::FileName("Advanced Mac Cleaner.app".into()),
            ],
        },
        MalwareRule {
            id: "OSX.MacBooster",
            name: "OSX/MacBooster",
            description: "MacBooster — PUA that reports fake issues to sell licenses",
            category: ThreatCategory::PUA,
            severity: ThreatSeverity::Low,
            patterns: vec![
                DetectionPattern::BundleId("com.iolo.macbooster".into()),
                DetectionPattern::FileName("MacBooster.app".into()),
            ],
        },
        MalwareRule {
            id: "OSX.CleanMyMac.Fake",
            name: "OSX/FakeCleanMyMac",
            description: "Counterfeit CleanMyMac — impersonates legitimate app to install malware. Legitimate vendor is MacPaw (com.macpaw.*)",
            category: ThreatCategory::Trojan,
            severity: ThreatSeverity::High,
            patterns: vec![
                // Hidden temp directories (original patterns)
                DetectionPattern::PathPrefix("/var/tmp/.hidden/".into()),
                DetectionPattern::PathPrefix("/tmp/.hidden/".into()),
                // Fake bundle IDs that impersonate CleanMyMac but are NOT from MacPaw
                // (legitimate: com.macpaw.CleanMyMac4, com.macpaw.CleanMyMac-X, com.macpaw.CleanMyMac5)
                DetectionPattern::BundleId("com.cleanmymac.app".into()),
                DetectionPattern::BundleId("com.clean-my-mac.app".into()),
                DetectionPattern::BundleId("org.cleanmymac".into()),
                DetectionPattern::BundleId("com.cleanmymac3".into()),
                // File name variants commonly used in fake distributions
                DetectionPattern::FileName("CleanMyMac Activation.app".into()),
                DetectionPattern::FileName("CleanMyMac-Cracked.app".into()),
                DetectionPattern::FileNameContains("CleanMyMac-Crack".into()),
                DetectionPattern::FileNameContains("CleanMyMac_Keygen".into()),
                // Suspicious download paths for impersonation
                DetectionPattern::PathPrefix("/Users/Shared/.CleanMyMac/".into()),
            ],
        },
        // ── Suspicious LaunchAgents ──────────────────────────────────────
        MalwareRule {
            id: "OSX.SuspiciousAgent.Pcv",
            name: "OSX/SuspiciousAgent.Pcv",
            description: "Suspicious LaunchAgent associated with PUA installers",
            category: ThreatCategory::SuspiciousAgent,
            severity: ThreatSeverity::Medium,
            patterns: vec![
                DetectionPattern::LaunchAgentLabel("com.pcv.hlpramc".into()),
                DetectionPattern::LaunchAgentLabel("com.pcv.hlpramcn".into()),
                DetectionPattern::LaunchAgentLabel("com.pcv.profiledated".into()),
            ],
        },
        MalwareRule {
            id: "OSX.SuspiciousAgent.Agentd",
            name: "OSX/SuspiciousAgent.Agentd",
            description: "Suspicious LaunchAgent with generic daemon-like naming",
            category: ThreatCategory::SuspiciousAgent,
            severity: ThreatSeverity::Medium,
            patterns: vec![
                DetectionPattern::LaunchAgentLabel("com.agentd.update".into()),
                DetectionPattern::LaunchAgentLabel("com.updater.agent".into()),
            ],
        },
        // ── Cryptominers ────────────────────────────────────────────────
        MalwareRule {
            id: "OSX.BirdMiner",
            name: "OSX/BirdMiner",
            description: "BirdMiner — hidden cryptocurrency miner disguised as cracked software",
            category: ThreatCategory::Cryptominer,
            severity: ThreatSeverity::High,
            patterns: vec![
                DetectionPattern::FileNameContains("BirdMiner".into()),
                DetectionPattern::FileNameContains("xmrig".into()),
            ],
        },
        MalwareRule {
            id: "OSX.LoudMiner",
            name: "OSX/LoudMiner",
            description: "LoudMiner — runs Linux VM to mine cryptocurrency",
            category: ThreatCategory::Cryptominer,
            severity: ThreatSeverity::High,
            patterns: vec![
                DetectionPattern::FileNameContains("LoudMiner".into()),
                DetectionPattern::LaunchAgentLabel("com.apple.qemu-runcore".into()),
            ],
        },
        // ── Browser Hijackers ───────────────────────────────────────────
        MalwareRule {
            id: "OSX.SearchBaron",
            name: "OSX/SearchBaron",
            description: "SearchBaron — redirects browser searches through ad-filled pages",
            category: ThreatCategory::BrowserHijacker,
            severity: ThreatSeverity::Medium,
            patterns: vec![
                DetectionPattern::LaunchAgentLabel("com.SearchBaron.agent".into()),
                DetectionPattern::FileNameContains("SearchBaron".into()),
            ],
        },
        MalwareRule {
            id: "OSX.Chill-Tab",
            name: "OSX/Chill-Tab",
            description: "Chill-Tab — browser hijacker that installs itself as a Safari extension",
            category: ThreatCategory::BrowserHijacker,
            severity: ThreatSeverity::Medium,
            patterns: vec![
                DetectionPattern::LaunchAgentLabel("com.chill-tab.agent".into()),
                DetectionPattern::FileNameContains("Chill-Tab".into()),
                DetectionPattern::FileNameContains("chill-tab".into()),
            ],
        },
        // ── Ransomware ──────────────────────────────────────────────────
        MalwareRule {
            id: "OSX.KeRanger",
            name: "OSX/KeRanger",
            description: "KeRanger — first macOS ransomware, encrypts user files",
            category: ThreatCategory::Ransomware,
            severity: ThreatSeverity::Critical,
            patterns: vec![
                DetectionPattern::BundleId("com.transmission.Transmission".into()),
                DetectionPattern::LaunchAgentLabel("com.apple.iCloud.sync.daemon".into()),
                DetectionPattern::FileName(".kernel_pid".into()),
                DetectionPattern::FileName(".kernel_time".into()),
                DetectionPattern::FileName(".kernel_complete".into()),
            ],
        },
        MalwareRule {
            id: "OSX.EvilQuest",
            name: "OSX/EvilQuest",
            description: "EvilQuest/ThiefQuest — ransomware with data exfiltration capabilities",
            category: ThreatCategory::Ransomware,
            severity: ThreatSeverity::Critical,
            patterns: vec![
                DetectionPattern::LaunchAgentLabel("com.apple.questd".into()),
                DetectionPattern::FileName("andrewka6.zip".into()),
                DetectionPattern::PathPrefix("/Library/mixednkey/".into()),
                DetectionPattern::PathPrefix("/Library/AppQuest/".into()),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_load_builtin_rules() {
        let rules = load_builtin_rules();
        assert!(
            rules.len() >= 20,
            "Expected at least 20 rules, got {}",
            rules.len()
        );

        // Verify rules have patterns
        for rule in &rules {
            assert!(
                !rule.patterns.is_empty(),
                "Rule {} has no patterns",
                rule.id
            );
            assert!(!rule.name.is_empty(), "Rule {} has no name", rule.id);
        }
    }

    #[test]
    fn test_rule_categories_present() {
        let rules = load_builtin_rules();
        let categories: Vec<_> = rules.iter().map(|r| r.category).collect();

        assert!(categories.contains(&ThreatCategory::Adware));
        assert!(categories.contains(&ThreatCategory::Trojan));
        assert!(categories.contains(&ThreatCategory::PUA));
        assert!(categories.contains(&ThreatCategory::Cryptominer));
        assert!(categories.contains(&ThreatCategory::BrowserHijacker));
        assert!(categories.contains(&ThreatCategory::Ransomware));
    }
}
