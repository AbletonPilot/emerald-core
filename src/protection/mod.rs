//! Protection module
//!
//! Provides real-time and on-demand malware/adware/PUA detection
//! for macOS systems. Uses built-in detection rules to identify
//! known threats by file name, bundle ID, and LaunchAgent labels.

pub mod heuristics;
pub mod quarantine;
#[cfg(not(feature = "app-store"))]
pub mod realtime;
pub mod rule_feed;
pub mod rule_feed_fetch;
pub mod rules;
pub mod scanner;
pub mod xprotect;
pub mod yara_engine;

pub use crate::models::protection::ScanDepth;
pub use heuristics::{
    sample_entropy, BehavioralHeuristics, HeuristicFinding, HeuristicReason, HeuristicsConfig,
    DEFAULT_ENTROPY_THRESHOLD, ENTROPY_SAMPLE_BYTES,
};
pub use quarantine::{
    list_quarantined, quarantine_threat, quarantine_threat_with_action, QuarantineAction,
    QuarantineEntry, QuarantineResult,
};
#[cfg(not(feature = "app-store"))]
pub use realtime::{
    AgentClientError, AgentCommand, AgentTerminal, AgentTransportFailure, EventLogEntry,
    PersistentAgentClient, RealTimeEvent, RealTimeStats, RealtimeConfig, RealtimeProtection,
};
pub use rule_feed::{FeedConnectivity, FeedSource, RuleBundle, RuleFeed, RuleFeedStatus};
pub use rule_feed_fetch::{
    update_feed, FeedFetchError, FeedFetcher, HttpFeedFetcher, DEFAULT_FEED_MANIFEST_URL,
    DEFAULT_FEED_SIGNATURE_URL,
};
pub use scanner::{
    CodesignStatus, GatekeeperRejection, GatekeeperReport, GatekeeperVerdict, IssuerKind,
    MalwareScanner, XProtectStatus,
};
pub use xprotect::{
    load_xprotect_rules, locate_xprotect_plist, parse_xprotect_plist, xprotect_covered_families,
    XProtectError, XProtectRule, XPROTECT_PLIST_PATHS,
};
pub use yara_engine::{YaraEngine, YaraEngineError, YaraMatch, DEFAULT_RULE_SOURCE};
