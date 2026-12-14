//! Persistent per-user malware-protection agent contracts.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

use rand::TryRngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const AGENT_PROTOCOL_VERSION: u16 = 1;
pub const AGENT_REQUEST_FRESHNESS_MS: u64 = 30_000;

/// C entry point linked by the per-user LaunchAgent target. The macOS XPC
/// adapter replaces the fail-closed code path below; other platforms never
/// attempt to emulate persistence.
#[no_mangle]
pub extern "C" fn emerald_protection_agent_main() -> i32 {
    #[cfg(target_os = "macos")]
    {
        if unsafe { libc::geteuid() } == 0 {
            return 77;
        }
        macos_xpc::run_agent_service()
    }
    #[cfg(not(target_os = "macos"))]
    {
        78
    }
}

#[cfg(target_os = "macos")]
mod macos_xpc {
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::models::protection::ScanTerminal;
    use crate::protection::realtime::{RealTimeEvent, RealtimeProtection};
    use crate::protection::scanner::{MalwareScanner, ScanBudget};
    use crate::speed::performance_helper::macos::{
        authenticated_xpc_team_identifier, run_authenticated_data_listener,
    };

    const MACH_SERVICE: &str = "com.emeraldcore.protection-agent";
    const APP_SIGNING_ID: &str = "com.emeraldcore.app";

    struct SystemWatcher {
        home: PathBuf,
        root_classes: Vec<AgentWatchRoot>,
        roots: Vec<PathBuf>,
        monitor: Option<RealtimeProtection>,
        events: Option<std::sync::mpsc::Receiver<RealTimeEvent>>,
    }

    impl SystemWatcher {
        fn new(home: PathBuf) -> Self {
            Self {
                home,
                root_classes: Vec::new(),
                roots: Vec::new(),
                monitor: None,
                events: None,
            }
        }

        fn resolve(&self, roots: &[AgentWatchRoot]) -> Vec<PathBuf> {
            roots
                .iter()
                .map(|root| match root {
                    AgentWatchRoot::Downloads => self.home.join("Downloads"),
                    AgentWatchRoot::Applications => PathBuf::from("/Applications"),
                    AgentWatchRoot::UserLaunchAgents => self.home.join("Library/LaunchAgents"),
                    AgentWatchRoot::SystemLaunchAgents => PathBuf::from("/Library/LaunchAgents"),
                    AgentWatchRoot::SystemLaunchDaemons => PathBuf::from("/Library/LaunchDaemons"),
                })
                .collect()
        }

        fn root_for_path(&self, path: &std::path::Path) -> Option<AgentWatchRoot> {
            self.root_classes
                .iter()
                .copied()
                .zip(&self.roots)
                .find_map(|(root_class, root)| path.starts_with(root).then_some(root_class))
        }

        fn object_signal(&self, path: &std::path::Path) -> AgentWatcherSignal {
            let Some(root) = self.root_for_path(path) else {
                return AgentWatcherSignal::Overflow;
            };
            let mut object_id = [0_u8; 16];
            if rand::rngs::OsRng.try_fill_bytes(&mut object_id).is_err() {
                return AgentWatcherSignal::Overflow;
            }
            AgentWatcherSignal::Object { object_id, root }
        }

        fn signal_for_event(&self, event: RealTimeEvent) -> Option<AgentWatcherSignal> {
            match event {
                RealTimeEvent::ThreatDetected(threat)
                | RealTimeEvent::ThreatQuarantined { threat, .. } => {
                    Some(self.object_signal(&threat.path))
                }
                RealTimeEvent::FileClean(path) => Some(self.object_signal(&path)),
                // A rate-limited or failed scan means coverage was skipped;
                // recover from a complete Rust-owned root snapshot.
                RealTimeEvent::RateLimited(_) | RealTimeEvent::Error(_) => {
                    Some(AgentWatcherSignal::Overflow)
                }
                RealTimeEvent::PermissionLost => Some(AgentWatcherSignal::PermissionLost),
                RealTimeEvent::Started | RealTimeEvent::Stopped => None,
            }
        }
    }

    impl AgentWatcher for SystemWatcher {
        fn start(&mut self, roots: &[AgentWatchRoot]) -> usize {
            self.stop();
            self.root_classes = roots.to_vec();
            self.roots = self.resolve(roots);
            let (mut monitor, events) = RealtimeProtection::new();
            if monitor.start_with_paths(&self.roots).is_err() {
                return 0;
            }
            let watched = monitor.stats().watched_paths.len();
            self.monitor = Some(monitor);
            self.events = Some(events);
            watched
        }

        fn stop(&mut self) {
            if let Some(mut monitor) = self.monitor.take() {
                monitor.stop();
            }
            self.events = None;
        }

        fn prepare_full_rescan(&mut self) -> AgentRecoveryJob {
            // Recovery scans use Rust-owned roots and the frozen Quick budget;
            // no UI-provided path ever crosses this boundary.
            let roots = self.roots.clone();
            Box::new(move |cancel| {
                match MalwareScanner::new().scan_paths_with_budget_cancel_check(
                    &roots,
                    ScanBudget::quick(),
                    &|| cancel.load(std::sync::atomic::Ordering::Acquire),
                ) {
                    Ok(result) => match result.terminal {
                        ScanTerminal::Completed => AgentTerminal::Completed,
                        ScanTerminal::Partial => AgentTerminal::Partial,
                        ScanTerminal::Cancelled => AgentTerminal::Cancelled,
                        ScanTerminal::Unsupported => AgentTerminal::Failed,
                    },
                    Err(_) => AgentTerminal::Failed,
                }
            })
        }

        fn drain_signals(&mut self, limit: usize) -> Vec<AgentWatcherSignal> {
            let mut signals = Vec::new();
            if self
                .monitor
                .as_ref()
                .is_some_and(RealtimeProtection::take_event_overflow)
            {
                signals.push(AgentWatcherSignal::Overflow);
            }
            for _ in signals.len()..limit {
                let event = match self
                    .events
                    .as_ref()
                    .map(std::sync::mpsc::Receiver::try_recv)
                {
                    Some(Ok(event)) => event,
                    Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => break,
                    Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                        signals.push(AgentWatcherSignal::Overflow);
                        self.events = None;
                        break;
                    }
                };
                if let Some(signal) = self.signal_for_event(event) {
                    signals.push(signal);
                }
            }
            signals
        }

        fn counters(&self) -> AgentCounters {
            let Some(monitor) = self.monitor.as_ref() else {
                return AgentCounters::default();
            };
            let stats = monitor.stats();
            AgentCounters {
                events_received: stats.events_received,
                files_scanned: stats.files_scanned,
                threats_detected: stats.threats_detected,
                threats_quarantined: stats.threats_quarantined,
                events_rate_limited: stats.events_rate_limited,
                events_debounced: stats.events_debounced,
                scan_errors: stats.scan_errors,
                uptime_ms: u64::try_from(stats.uptime.as_millis()).unwrap_or(u64::MAX),
                watched_roots: u16::try_from(stats.watched_paths.len()).unwrap_or(u16::MAX),
            }
        }
    }

    struct SingleRequestTransport {
        incoming: VecDeque<(AgentPeer, AgentRequest)>,
        response: Option<AgentResponse>,
    }

    impl AgentTransport for SingleRequestTransport {
        fn receive(&mut self) -> Option<(AgentPeer, AgentRequest)> {
            self.incoming.pop_front()
        }

        fn send(&mut self, response: AgentResponse) {
            self.response = Some(response);
        }
    }

    pub(super) fn run_agent_service() -> i32 {
        let Ok(team_identifier) = authenticated_xpc_team_identifier() else {
            return 78;
        };
        let Some(home) = crate::home_dir() else {
            return 79;
        };
        let uid = unsafe { libc::geteuid() };
        let Ok(store) = KeychainAgentPolicyStore::new(&team_identifier) else {
            return 78;
        };
        let runtime = Arc::new(Mutex::new(AgentRuntime::restore(
            AgentPeerRequirement {
                uid,
                team_identifier: team_identifier.clone(),
                signing_identifier: APP_SIGNING_ID.to_string(),
            },
            store,
            AgentLaunchCause::Login,
            SystemWatcher::new(home),
            1_024,
            0,
        )));
        let runtime_pump = Arc::downgrade(&runtime);
        if std::thread::Builder::new()
            .name("emerald-protection-event-pump".into())
            .spawn(move || loop {
                if !poll_shared_agent_runtime(&runtime_pump) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            })
            .is_err()
        {
            return 79;
        }

        run_authenticated_data_listener(MACH_SERVICE, APP_SIGNING_ID, move |xpc_peer, payload| {
            let request: AgentRequest = serde_json::from_slice(payload).ok()?;
            let peer = AgentPeer {
                uid: xpc_peer.uid,
                team_identifier: team_identifier.clone(),
                signing_identifier: APP_SIGNING_ID.to_string(),
                audit_token: xpc_peer.audit_token,
            };
            let mut transport = SingleRequestTransport {
                incoming: VecDeque::from([(peer, request)]),
                response: None,
            };
            let now_unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_millis()
                .try_into()
                .ok()?;
            runtime
                .lock()
                .ok()?
                .serve_next(&mut transport, now_unix_ms)
                .ok()?;
            serde_json::to_vec(&transport.response?).ok()
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn system_watcher_drains_receiver_into_opaque_typed_signals() {
            let home = PathBuf::from("/Users/private-fixture");
            let mut watcher = SystemWatcher::new(home.clone());
            watcher.root_classes = vec![AgentWatchRoot::Downloads];
            watcher.roots = watcher.resolve(&watcher.root_classes);
            let (sender, receiver) = std::sync::mpsc::sync_channel(4);
            watcher.events = Some(receiver);
            sender
                .send(RealTimeEvent::FileClean(
                    home.join("Downloads/private-name.bin"),
                ))
                .unwrap();
            sender.send(RealTimeEvent::PermissionLost).unwrap();

            let signals = watcher.drain_signals(4);
            assert_eq!(signals.len(), 2);
            let AgentWatcherSignal::Object { object_id, root } = signals[0] else {
                panic!("file event must become an opaque object signal");
            };
            assert_ne!(object_id, [0; 16]);
            assert_eq!(root, AgentWatchRoot::Downloads);
            assert_eq!(signals[1], AgentWatcherSignal::PermissionLost);
            assert!(!format!("{signals:?}").contains("private-name"));
        }

        #[test]
        fn system_watcher_turns_monitor_channel_overflow_into_one_recovery_signal() {
            let config = crate::protection::realtime::RealtimeConfig {
                event_channel_capacity: 1,
                ..Default::default()
            };
            let (monitor, events) = RealtimeProtection::with_config(config);
            assert!(monitor.event_sink.try_send(RealTimeEvent::Started));
            assert!(!monitor.event_sink.try_send(RealTimeEvent::Stopped));

            let mut watcher = SystemWatcher::new(PathBuf::from("/Users/private-fixture"));
            watcher.monitor = Some(monitor);
            watcher.events = Some(events);
            assert_eq!(watcher.drain_signals(4), vec![AgentWatcherSignal::Overflow]);
            assert!(watcher.drain_signals(4).is_empty());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPeer {
    pub uid: u32,
    pub team_identifier: String,
    pub signing_identifier: String,
    /// Kernel-supplied audit token. Callers never provide this field.
    pub audit_token: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPeerRequirement {
    pub uid: u32,
    pub team_identifier: String,
    pub signing_identifier: String,
}

impl AgentPeerRequirement {
    fn accepts(&self, peer: &AgentPeer) -> bool {
        peer.uid == self.uid
            && peer.team_identifier == self.team_identifier
            && peer.signing_identifier == self.signing_identifier
            && peer.audit_token != [0; 32]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentCommand {
    Start {
        policy_version: u64,
    },
    Stop,
    Rescan,
    Enable {
        policy_version: u64,
    },
    Disable,
    Status,
    EventPage {
        cursor: Option<[u8; 24]>,
        limit: u16,
    },
    ClearEvents {
        through_cursor: [u8; 24],
    },
    Cancel {
        target_correlation_id: [u8; 16],
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentRequest {
    pub protocol_version: u16,
    pub nonce: [u8; 24],
    pub correlation_id: [u8; 16],
    pub issued_unix_ms: u64,
    pub command: AgentCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentReject {
    Peer,
    ProtocolVersion,
    Stale,
    Replay,
    NotRequestOwner,
    Backpressure,
}

/// Per-connection protocol gate. Peer attributes must be derived from the XPC
/// audit token and code signature before reaching this type.
#[derive(Debug)]
pub struct AgentProtocolGate {
    requirement: AgentPeerRequirement,
    replay_capacity: usize,
    replay_order: VecDeque<[u8; 24]>,
    replay_set: HashSet<[u8; 24]>,
    request_owners: HashMap<[u8; 16], [u8; 32]>,
}

impl AgentProtocolGate {
    #[must_use]
    pub fn new(requirement: AgentPeerRequirement, replay_capacity: usize) -> Self {
        Self {
            requirement,
            replay_capacity: replay_capacity.max(1),
            replay_order: VecDeque::new(),
            replay_set: HashSet::new(),
            request_owners: HashMap::new(),
        }
    }

    pub fn accept(
        &mut self,
        peer: &AgentPeer,
        request: &AgentRequest,
        now_unix_ms: u64,
    ) -> Result<(), AgentReject> {
        if !self.requirement.accepts(peer) {
            return Err(AgentReject::Peer);
        }
        if request.protocol_version != AGENT_PROTOCOL_VERSION {
            return Err(AgentReject::ProtocolVersion);
        }
        if request.issued_unix_ms.abs_diff(now_unix_ms) > AGENT_REQUEST_FRESHNESS_MS {
            return Err(AgentReject::Stale);
        }
        if self.replay_set.contains(&request.nonce)
            || self.request_owners.contains_key(&request.correlation_id)
        {
            return Err(AgentReject::Replay);
        }
        if let AgentCommand::Cancel {
            target_correlation_id,
        } = request.command
        {
            if self.request_owners.get(&target_correlation_id) != Some(&peer.audit_token) {
                return Err(AgentReject::NotRequestOwner);
            }
            self.request_owners.remove(&target_correlation_id);
        } else {
            self.request_owners
                .insert(request.correlation_id, peer.audit_token);
        }
        self.replay_set.insert(request.nonce);
        self.replay_order.push_back(request.nonce);
        while self.replay_order.len() > self.replay_capacity {
            if let Some(expired) = self.replay_order.pop_front() {
                self.replay_set.remove(&expired);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentWatchRoot {
    Downloads,
    Applications,
    UserLaunchAgents,
    SystemLaunchAgents,
    SystemLaunchDaemons,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentObjectEvent {
    pub object_id: [u8; 16],
    pub root: AgentWatchRoot,
    pub feed_generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentRecovery {
    FullRescan,
}

#[derive(Debug)]
pub struct AgentEventQueue {
    capacity: usize,
    feed_generation: u64,
    events: VecDeque<AgentObjectEvent>,
    dropped_events: u64,
    recovery_required: bool,
    first_sequence: u64,
    next_sequence: u64,
}

impl AgentEventQueue {
    #[must_use]
    pub fn new(capacity: usize, feed_generation: u64) -> Self {
        Self {
            capacity: capacity.max(1),
            feed_generation,
            events: VecDeque::new(),
            dropped_events: 0,
            recovery_required: false,
            first_sequence: 1,
            next_sequence: 1,
        }
    }

    pub fn push(&mut self, event: AgentObjectEvent) {
        if event.feed_generation != self.feed_generation || self.events.len() >= self.capacity {
            self.dropped_events = self.dropped_events.saturating_add(1);
            self.recovery_required = true;
            return;
        }
        self.events.push_back(event);
        self.next_sequence = self.next_sequence.saturating_add(1);
    }

    pub fn set_feed_generation(&mut self, generation: u64) {
        if generation != self.feed_generation {
            self.feed_generation = generation;
            self.events.clear();
            self.recovery_required = true;
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.events.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    #[must_use]
    pub fn dropped_events(&self) -> u64 {
        self.dropped_events
    }

    #[must_use]
    pub fn recovery_required(&self) -> bool {
        self.recovery_required
    }

    pub fn take_recovery(&mut self) -> Option<AgentRecovery> {
        self.recovery_required.then(|| {
            self.recovery_required = false;
            AgentRecovery::FullRescan
        })
    }

    fn complete_recovery_through(&mut self, through_sequence: u64) {
        if through_sequence < self.first_sequence {
            return;
        }
        let count = through_sequence
            .saturating_add(1)
            .saturating_sub(self.first_sequence)
            .min(self.events.len() as u64);
        self.events.drain(..count as usize);
        self.first_sequence = self.first_sequence.saturating_add(count);
    }

    fn page_after(&self, after_sequence: u64, limit: usize) -> AgentEventPageSlice {
        let start = after_sequence
            .saturating_add(1)
            .saturating_sub(self.first_sequence)
            .min(self.events.len() as u64) as usize;
        let events = self
            .events
            .iter()
            .skip(start)
            .take(limit)
            .cloned()
            .collect::<Vec<_>>();
        let through_sequence = if events.is_empty() {
            after_sequence
        } else {
            self.first_sequence
                .saturating_add(start as u64)
                .saturating_add(events.len() as u64)
                .saturating_sub(1)
        };
        AgentEventPageSlice {
            has_more: start.saturating_add(events.len()) < self.events.len(),
            events,
            through_sequence,
        }
    }

    fn clear_through(&mut self, through_sequence: u64) -> Option<u64> {
        if through_sequence < self.first_sequence.saturating_sub(1)
            || through_sequence >= self.next_sequence
        {
            return None;
        }
        let count = through_sequence
            .saturating_add(1)
            .saturating_sub(self.first_sequence)
            .min(self.events.len() as u64);
        self.events.drain(..count as usize);
        self.first_sequence = self.first_sequence.saturating_add(count);
        Some(count)
    }
}

#[derive(Debug)]
struct AgentEventPageSlice {
    events: Vec<AgentObjectEvent>,
    through_sequence: u64,
    has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPolicy {
    pub enabled: bool,
    pub policy_version: u64,
    pub roots: Vec<AgentWatchRoot>,
}

impl AgentPolicy {
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    fn disabled_default() -> Self {
        Self {
            enabled: false,
            policy_version: 1,
            roots: vec![
                AgentWatchRoot::Downloads,
                AgentWatchRoot::Applications,
                AgentWatchRoot::UserLaunchAgents,
                AgentWatchRoot::SystemLaunchAgents,
                AgentWatchRoot::SystemLaunchDaemons,
            ],
        }
    }
}

const AGENT_POLICY_SCHEMA_VERSION: u16 = 1;
const AGENT_POLICY_DIGEST_DOMAIN: &[u8] = b"emerald-agent-policy-v1\0";
pub const AGENT_POLICY_KEYCHAIN_SERVICE: &str = "com.emeraldcore.protection-agent.policy";
pub const AGENT_POLICY_KEYCHAIN_ACCOUNT: &str = "durable-policy-v1";
pub const AGENT_POLICY_ACCESS_GROUP_SUFFIX: &str = "com.emeraldcore.protection.shared";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentPolicyEnvelope {
    schema_version: u16,
    policy: AgentPolicy,
    digest: [u8; 32],
}

impl AgentPolicyEnvelope {
    fn seal(policy: &AgentPolicy) -> Result<Vec<u8>, AgentPolicyStoreError> {
        let policy_bytes =
            serde_json::to_vec(policy).map_err(|_| AgentPolicyStoreError::Corrupt)?;
        let mut hasher = Sha256::new();
        hasher.update(AGENT_POLICY_DIGEST_DOMAIN);
        hasher.update(&policy_bytes);
        serde_json::to_vec(&Self {
            schema_version: AGENT_POLICY_SCHEMA_VERSION,
            policy: policy.clone(),
            digest: hasher.finalize().into(),
        })
        .map_err(|_| AgentPolicyStoreError::Corrupt)
    }

    fn open(bytes: &[u8]) -> Result<AgentPolicy, AgentPolicyStoreError> {
        let envelope: Self =
            serde_json::from_slice(bytes).map_err(|_| AgentPolicyStoreError::Corrupt)?;
        if envelope.schema_version != AGENT_POLICY_SCHEMA_VERSION
            || envelope.policy.policy_version == 0
            || envelope.policy.roots.is_empty()
        {
            return Err(AgentPolicyStoreError::Corrupt);
        }
        let unique_roots: HashSet<_> = envelope.policy.roots.iter().copied().collect();
        if unique_roots.len() != envelope.policy.roots.len() {
            return Err(AgentPolicyStoreError::Corrupt);
        }
        let policy_bytes =
            serde_json::to_vec(&envelope.policy).map_err(|_| AgentPolicyStoreError::Corrupt)?;
        let mut hasher = Sha256::new();
        hasher.update(AGENT_POLICY_DIGEST_DOMAIN);
        hasher.update(&policy_bytes);
        let expected: [u8; 32] = hasher.finalize().into();
        if expected != envelope.digest {
            return Err(AgentPolicyStoreError::Corrupt);
        }
        Ok(envelope.policy)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPolicyStoreError {
    Corrupt,
    Denied,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentPolicyState {
    Loaded,
    Missing,
    Corrupt,
    Denied,
    Unavailable,
}

pub trait AgentPolicyStore {
    fn load(&self) -> Result<Option<Vec<u8>>, AgentPolicyStoreError>;
    /// Must atomically add or update the exact store item.
    fn save(&self, bytes: &[u8]) -> Result<(), AgentPolicyStoreError>;
}

/// Data-protection Keychain policy shared only by the signed app and its
/// per-user protection agent. The item identity is fixed in Rust; callers can
/// provide only the authenticated signing Team ID used to qualify the access
/// group.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeychainAgentPolicyStore {
    access_group: String,
}

#[cfg(target_os = "macos")]
impl KeychainAgentPolicyStore {
    pub fn new(team_identifier: &str) -> Result<Self, AgentPolicyStoreError> {
        if team_identifier.is_empty()
            || team_identifier.len() > 32
            || !team_identifier
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        {
            return Err(AgentPolicyStoreError::Unavailable);
        }
        Ok(Self {
            access_group: format!("{team_identifier}.{AGENT_POLICY_ACCESS_GROUP_SUFFIX}"),
        })
    }

    #[must_use]
    pub fn service(&self) -> &'static str {
        AGENT_POLICY_KEYCHAIN_SERVICE
    }

    #[must_use]
    pub fn account(&self) -> &'static str {
        AGENT_POLICY_KEYCHAIN_ACCOUNT
    }

    #[must_use]
    pub fn access_group(&self) -> &str {
        &self.access_group
    }

    fn map_status(status: i32) -> AgentPolicyStoreError {
        use security_framework_sys::base::errSecAuthFailed as ERR_SEC_AUTH_FAILED;

        // Interaction and entitlement failures are deliberately collapsed to
        // a typed denial. Raw Security.framework errors never cross this
        // boundary.
        const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25_308;
        const ERR_SEC_MISSING_ENTITLEMENT: i32 = -34_018;
        if matches!(
            status,
            ERR_SEC_AUTH_FAILED | ERR_SEC_INTERACTION_NOT_ALLOWED | ERR_SEC_MISSING_ENTITLEMENT
        ) {
            AgentPolicyStoreError::Denied
        } else {
            AgentPolicyStoreError::Unavailable
        }
    }

    fn item_dictionary(
        &self,
        bytes: Option<&[u8]>,
    ) -> core_foundation::dictionary::CFDictionary<
        core_foundation::string::CFString,
        core_foundation::base::CFType,
    > {
        use core_foundation::base::{CFType, TCFType};
        use core_foundation::boolean::CFBoolean;
        use core_foundation::data::CFData;
        use core_foundation::string::CFString;
        use security_framework_sys::item::{
            kSecAttrAccessGroup, kSecAttrAccount, kSecAttrService, kSecClass,
            kSecClassGenericPassword, kSecUseDataProtectionKeychain, kSecValueData,
        };

        let mut pairs: Vec<(CFString, CFType)> = vec![
            (
                unsafe { CFString::wrap_under_get_rule(kSecClass) },
                unsafe { CFString::wrap_under_get_rule(kSecClassGenericPassword) }.into_CFType(),
            ),
            (
                unsafe { CFString::wrap_under_get_rule(kSecAttrService) },
                CFString::new(self.service()).into_CFType(),
            ),
            (
                unsafe { CFString::wrap_under_get_rule(kSecAttrAccount) },
                CFString::new(self.account()).into_CFType(),
            ),
            (
                unsafe { CFString::wrap_under_get_rule(kSecAttrAccessGroup) },
                CFString::new(self.access_group()).into_CFType(),
            ),
            (
                unsafe { CFString::wrap_under_get_rule(kSecUseDataProtectionKeychain) },
                CFBoolean::true_value().into_CFType(),
            ),
        ];
        if let Some(bytes) = bytes {
            pairs.push((
                unsafe { CFString::wrap_under_get_rule(kSecValueData) },
                CFData::from_buffer(bytes).into_CFType(),
            ));
        }
        core_foundation::dictionary::CFDictionary::from_CFType_pairs(&pairs)
    }
}

#[cfg(target_os = "macos")]
impl AgentPolicyStore for KeychainAgentPolicyStore {
    fn load(&self) -> Result<Option<Vec<u8>>, AgentPolicyStoreError> {
        use security_framework::item::{ItemClass, ItemSearchOptions, SearchResult};
        use security_framework_sys::base::errSecItemNotFound;

        let result = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(self.service())
            .account(self.account())
            .access_group(self.access_group())
            .load_data(true)
            .limit(2)
            .search();
        match result {
            Ok(mut results) if results.len() == 1 => match results.pop() {
                Some(SearchResult::Data(bytes)) => Ok(Some(bytes)),
                _ => Err(AgentPolicyStoreError::Corrupt),
            },
            Ok(_) => Err(AgentPolicyStoreError::Corrupt),
            Err(error) if error.code() == errSecItemNotFound => Ok(None),
            Err(error) => Err(Self::map_status(error.code())),
        }
    }

    fn save(&self, bytes: &[u8]) -> Result<(), AgentPolicyStoreError> {
        use core_foundation::base::{CFType, TCFType};
        use core_foundation::data::CFData;
        use core_foundation::dictionary::CFDictionary;
        use core_foundation::string::CFString;
        use security_framework_sys::base::{errSecDuplicateItem, errSecSuccess};
        use security_framework_sys::item::kSecValueData;
        use security_framework_sys::keychain_item::{SecItemAdd, SecItemUpdate};

        let add = self.item_dictionary(Some(bytes));
        let status = unsafe { SecItemAdd(add.as_concrete_TypeRef(), std::ptr::null_mut()) };
        if status == errSecSuccess {
            return Ok(());
        }
        if status != errSecDuplicateItem {
            return Err(Self::map_status(status));
        }

        let update_pairs: Vec<(CFString, CFType)> = vec![(
            unsafe { CFString::wrap_under_get_rule(kSecValueData) },
            CFData::from_buffer(bytes).into_CFType(),
        )];
        let update = CFDictionary::from_CFType_pairs(&update_pairs);
        let query = self.item_dictionary(None);
        let status =
            unsafe { SecItemUpdate(query.as_concrete_TypeRef(), update.as_concrete_TypeRef()) };
        if status == errSecSuccess {
            Ok(())
        } else {
            Err(Self::map_status(status))
        }
    }
}

#[derive(Debug)]
pub struct VolatileAgentPolicyStore {
    bytes: std::sync::Mutex<Option<Vec<u8>>>,
}

impl VolatileAgentPolicyStore {
    fn from_policy(policy: &AgentPolicy) -> Self {
        Self {
            bytes: std::sync::Mutex::new(AgentPolicyEnvelope::seal(policy).ok()),
        }
    }
}

impl AgentPolicyStore for VolatileAgentPolicyStore {
    fn load(&self) -> Result<Option<Vec<u8>>, AgentPolicyStoreError> {
        Ok(self
            .bytes
            .lock()
            .map_err(|_| AgentPolicyStoreError::Unavailable)?
            .clone())
    }

    fn save(&self, bytes: &[u8]) -> Result<(), AgentPolicyStoreError> {
        *self
            .bytes
            .lock()
            .map_err(|_| AgentPolicyStoreError::Unavailable)? = Some(bytes.to_vec());
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentLaunchCause {
    Login,
    Reboot,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentLifecycleStatus {
    Disabled,
    Starting,
    Running,
    DegradedPermission,
}

#[derive(Debug, Clone)]
pub struct AgentLifecycle {
    policy: AgentPolicy,
    _launch_cause: AgentLaunchCause,
    status: AgentLifecycleStatus,
}

impl AgentLifecycle {
    #[must_use]
    pub fn restore(policy: AgentPolicy, launch_cause: AgentLaunchCause) -> Self {
        let status = if policy.enabled {
            AgentLifecycleStatus::Starting
        } else {
            AgentLifecycleStatus::Disabled
        };
        Self {
            policy,
            _launch_cause: launch_cause,
            status,
        }
    }

    #[must_use]
    pub fn status(&self) -> AgentLifecycleStatus {
        self.status
    }

    pub fn watcher_ready(&mut self, watched_roots: usize) {
        if self.policy.enabled {
            self.status = if watched_roots == self.policy.roots.len() && watched_roots > 0 {
                AgentLifecycleStatus::Running
            } else {
                AgentLifecycleStatus::DegradedPermission
            };
        }
    }

    pub fn permission_lost(&mut self) {
        if self.policy.enabled {
            self.status = AgentLifecycleStatus::DegradedPermission;
        }
    }
}

pub trait AgentWatcher {
    /// Starts the watcher for the exact policy roots and returns the number of
    /// roots for which monitoring was successfully established.
    fn start(&mut self, roots: &[AgentWatchRoot]) -> usize;
    fn stop(&mut self);
    fn prepare_full_rescan(&mut self) -> AgentRecoveryJob;
    fn drain_signals(&mut self, _limit: usize) -> Vec<AgentWatcherSignal> {
        Vec::new()
    }
    fn counters(&self) -> AgentCounters {
        AgentCounters::default()
    }
}

pub type AgentRecoveryJob = Box<
    dyn FnOnce(std::sync::Arc<std::sync::atomic::AtomicBool>) -> AgentTerminal + Send + 'static,
>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCounters {
    pub events_received: u64,
    pub files_scanned: u64,
    pub threats_detected: u64,
    pub threats_quarantined: u64,
    pub events_rate_limited: u64,
    pub events_debounced: u64,
    pub scan_errors: u64,
    pub uptime_ms: u64,
    pub watched_roots: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentWatcherSignal {
    Object {
        object_id: [u8; 16],
        root: AgentWatchRoot,
    },
    PermissionLost,
    Overflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentTerminal {
    Completed,
    Partial,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentResponseReason {
    NoIssue,
    Disabled,
    PermissionLost,
    Backpressure,
    PolicyMissing,
    PolicyCorrupt,
    PolicyDenied,
    PolicyUnavailable,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEventPage {
    pub events: Vec<AgentObjectEvent>,
    pub next_cursor: Option<[u8; 24]>,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentResponse {
    pub protocol_version: u16,
    pub nonce: [u8; 24],
    pub correlation_id: [u8; 16],
    pub status: AgentLifecycleStatus,
    pub terminal: AgentTerminal,
    pub recovery: Option<AgentRecovery>,
    pub queued_events: usize,
    pub dropped_events: u64,
    pub reason: AgentResponseReason,
    pub event_page: Option<AgentEventPage>,
    pub cleared_events: u64,
    pub counters: AgentCounters,
}

pub trait AgentTransport {
    /// Peer identity must be populated from transport-owned credentials, not
    /// serialized request fields.
    fn receive(&mut self) -> Option<(AgentPeer, AgentRequest)>;
    fn send(&mut self, response: AgentResponse);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentTransportFailure {
    Unavailable,
    TimedOut,
    InvalidWireResponse,
}

pub trait AgentWireTransport {
    fn round_trip(&mut self, request: &[u8]) -> Result<Vec<u8>, AgentTransportFailure>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentClientError {
    Transport(AgentTransportFailure),
    Agent(AgentTerminal),
    StaleResponse,
}

#[derive(Debug)]
pub struct AgentClient<T> {
    transport: T,
    heartbeat_ttl_ms: u64,
    running_heartbeat_at: Option<u64>,
}

impl<T: AgentWireTransport> AgentClient<T> {
    #[must_use]
    pub fn new(transport: T, heartbeat_ttl_ms: u64) -> Self {
        Self {
            transport,
            heartbeat_ttl_ms: heartbeat_ttl_ms.max(1),
            running_heartbeat_at: None,
        }
    }

    pub fn command_with_tokens(
        &mut self,
        command: AgentCommand,
        now_unix_ms: u64,
        nonce: [u8; 24],
        correlation_id: [u8; 16],
    ) -> Result<AgentResponse, AgentClientError> {
        let response = self.exchange_with_tokens(command, now_unix_ms, nonce, correlation_id)?;
        if response.terminal != AgentTerminal::Completed {
            return Err(AgentClientError::Agent(response.terminal));
        }
        Ok(response)
    }

    pub fn exchange_with_tokens(
        &mut self,
        command: AgentCommand,
        now_unix_ms: u64,
        nonce: [u8; 24],
        correlation_id: [u8; 16],
    ) -> Result<AgentResponse, AgentClientError> {
        let request = AgentRequest {
            protocol_version: AGENT_PROTOCOL_VERSION,
            nonce,
            correlation_id,
            issued_unix_ms: now_unix_ms,
            command,
        };
        let wire = serde_json::to_vec(&request)
            .map_err(|_| AgentClientError::Transport(AgentTransportFailure::InvalidWireResponse))?;
        let response_wire = self.transport.round_trip(&wire).map_err(|error| {
            self.running_heartbeat_at = None;
            AgentClientError::Transport(error)
        })?;
        let response: AgentResponse = serde_json::from_slice(&response_wire).map_err(|_| {
            self.running_heartbeat_at = None;
            AgentClientError::Transport(AgentTransportFailure::InvalidWireResponse)
        })?;
        if response.protocol_version != AGENT_PROTOCOL_VERSION
            || response.nonce != nonce
            || response.correlation_id != correlation_id
        {
            self.running_heartbeat_at = None;
            return Err(AgentClientError::StaleResponse);
        }
        self.running_heartbeat_at = (response.terminal == AgentTerminal::Completed
            && response.status == AgentLifecycleStatus::Running)
            .then_some(now_unix_ms);
        Ok(response)
    }

    #[must_use]
    pub fn is_running_at(&self, now_unix_ms: u64) -> bool {
        self.running_heartbeat_at.is_some_and(|observed| {
            now_unix_ms >= observed && now_unix_ms - observed <= self.heartbeat_ttl_ms
        })
    }

    #[must_use]
    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }
}

#[derive(Debug, Default)]
struct PlatformAgentWireTransport;

impl AgentWireTransport for PlatformAgentWireTransport {
    fn round_trip(&mut self, request: &[u8]) -> Result<Vec<u8>, AgentTransportFailure> {
        #[cfg(target_os = "macos")]
        {
            use std::io::ErrorKind;
            use std::time::Duration;

            crate::speed::performance_helper::macos::request_authenticated_data(
                "com.emeraldcore.protection-agent",
                "com.emeraldcore.protection-agent",
                request,
                Duration::from_secs(2),
            )
            .map_err(|error| match error.kind() {
                ErrorKind::TimedOut => AgentTransportFailure::TimedOut,
                ErrorKind::InvalidData => AgentTransportFailure::InvalidWireResponse,
                _ => AgentTransportFailure::Unavailable,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = request;
            Err(AgentTransportFailure::Unavailable)
        }
    }
}

/// UI-process client for the independently persistent agent. It retains only
/// a short-lived heartbeat and the last redacted response, never paths.
#[derive(Debug)]
pub struct PersistentAgentClient {
    client: AgentClient<PlatformAgentWireTransport>,
    last_response: Option<AgentResponse>,
}

impl Default for PersistentAgentClient {
    fn default() -> Self {
        Self {
            client: AgentClient::new(PlatformAgentWireTransport, 5_000),
            last_response: None,
        }
    }
}

impl PersistentAgentClient {
    pub fn request(&mut self, command: AgentCommand) -> Result<AgentResponse, AgentClientError> {
        let now_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| AgentClientError::Transport(AgentTransportFailure::InvalidWireResponse))?
            .as_millis()
            .try_into()
            .map_err(|_| AgentClientError::Transport(AgentTransportFailure::InvalidWireResponse))?;
        let mut nonce = [0_u8; 24];
        let mut correlation_id = [0_u8; 16];
        rand::rngs::OsRng
            .try_fill_bytes(&mut nonce)
            .and_then(|()| rand::rngs::OsRng.try_fill_bytes(&mut correlation_id))
            .map_err(|_| AgentClientError::Transport(AgentTransportFailure::Unavailable))?;
        let response =
            self.client
                .exchange_with_tokens(command, now_unix_ms, nonce, correlation_id)?;
        self.last_response = Some(response.clone());
        Ok(response)
    }

    pub fn command(&mut self, command: AgentCommand) -> Result<AgentResponse, AgentClientError> {
        let response = self.request(command)?;
        if response.terminal == AgentTerminal::Completed {
            Ok(response)
        } else {
            Err(AgentClientError::Agent(response.terminal))
        }
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        let Ok(now_unix_ms) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return false;
        };
        let Ok(now_unix_ms) = u64::try_from(now_unix_ms.as_millis()) else {
            return false;
        };
        self.client.is_running_at(now_unix_ms)
    }

    #[must_use]
    pub fn last_response(&self) -> Option<&AgentResponse> {
        self.last_response.as_ref()
    }
}

#[derive(Debug)]
pub struct AgentRuntime<W, S = VolatileAgentPolicyStore> {
    gate: AgentProtocolGate,
    lifecycle: AgentLifecycle,
    queue: AgentEventQueue,
    watcher: W,
    store: S,
    policy_state: AgentPolicyState,
    event_cursors: HashMap<[u8; 24], AgentEventCursor>,
    event_cursor_order: VecDeque<[u8; 24]>,
    recovery_generation: u64,
    active_recovery: Option<ActiveAgentRecovery>,
    last_recovery_terminal: Option<AgentTerminal>,
    pending_recovery_correlation_id: Option<[u8; 16]>,
}

#[derive(Debug, Clone)]
struct ActiveAgentRecovery {
    generation: u64,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    clear_through_sequence: u64,
    owner_correlation_id: Option<[u8; 16]>,
}

struct PreparedAgentRecovery {
    generation: u64,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    job: AgentRecoveryJob,
}

#[derive(Debug, Clone, Copy)]
struct AgentEventCursor {
    owner: [u8; 32],
    through_sequence: u64,
    expires_unix_ms: u64,
}

#[derive(Debug)]
struct AgentDispatchOutcome {
    recovery: Option<AgentRecovery>,
    terminal: AgentTerminal,
    reason: AgentResponseReason,
    event_page: Option<AgentEventPage>,
    cleared_events: u64,
}

impl AgentDispatchOutcome {
    fn completed(reason: AgentResponseReason) -> Self {
        Self {
            recovery: None,
            terminal: AgentTerminal::Completed,
            reason,
            event_page: None,
            cleared_events: 0,
        }
    }

    fn rejected() -> Self {
        Self {
            recovery: None,
            terminal: AgentTerminal::Failed,
            reason: AgentResponseReason::Rejected,
            event_page: None,
            cleared_events: 0,
        }
    }
}

impl<W: AgentWatcher> AgentRuntime<W, VolatileAgentPolicyStore> {
    #[must_use]
    pub fn new(
        requirement: AgentPeerRequirement,
        policy: AgentPolicy,
        launch_cause: AgentLaunchCause,
        watcher: W,
        queue_capacity: usize,
        feed_generation: u64,
    ) -> Self {
        let store = VolatileAgentPolicyStore::from_policy(&policy);
        Self {
            gate: AgentProtocolGate::new(requirement, 4_096),
            lifecycle: AgentLifecycle::restore(policy, launch_cause),
            queue: AgentEventQueue::new(queue_capacity, feed_generation),
            watcher,
            store,
            policy_state: AgentPolicyState::Loaded,
            event_cursors: HashMap::new(),
            event_cursor_order: VecDeque::new(),
            recovery_generation: 0,
            active_recovery: None,
            last_recovery_terminal: None,
            pending_recovery_correlation_id: None,
        }
    }
}

impl<W: AgentWatcher, S: AgentPolicyStore> AgentRuntime<W, S> {
    #[must_use]
    pub fn restore(
        requirement: AgentPeerRequirement,
        store: S,
        launch_cause: AgentLaunchCause,
        mut watcher: W,
        queue_capacity: usize,
        feed_generation: u64,
    ) -> Self {
        let (policy, policy_state) = match store.load() {
            Ok(Some(bytes)) => match AgentPolicyEnvelope::open(&bytes) {
                Ok(policy) => (policy, AgentPolicyState::Loaded),
                Err(_) => (AgentPolicy::disabled_default(), AgentPolicyState::Corrupt),
            },
            Ok(None) => (AgentPolicy::disabled_default(), AgentPolicyState::Missing),
            Err(AgentPolicyStoreError::Denied) => {
                (AgentPolicy::disabled_default(), AgentPolicyState::Denied)
            }
            Err(AgentPolicyStoreError::Corrupt) => {
                (AgentPolicy::disabled_default(), AgentPolicyState::Corrupt)
            }
            Err(AgentPolicyStoreError::Unavailable) => (
                AgentPolicy::disabled_default(),
                AgentPolicyState::Unavailable,
            ),
        };
        let mut lifecycle = AgentLifecycle::restore(policy, launch_cause);
        if policy_state == AgentPolicyState::Loaded && lifecycle.policy.enabled {
            let watched_roots = watcher.start(&lifecycle.policy.roots);
            lifecycle.watcher_ready(watched_roots);
        }
        Self {
            gate: AgentProtocolGate::new(requirement, 4_096),
            lifecycle,
            queue: AgentEventQueue::new(queue_capacity, feed_generation),
            watcher,
            store,
            policy_state,
            event_cursors: HashMap::new(),
            event_cursor_order: VecDeque::new(),
            recovery_generation: 0,
            active_recovery: None,
            last_recovery_terminal: None,
            pending_recovery_correlation_id: None,
        }
    }

    pub fn serve_next<T: AgentTransport>(
        &mut self,
        transport: &mut T,
        now_unix_ms: u64,
    ) -> Result<bool, AgentReject> {
        let Some((peer, request)) = transport.receive() else {
            return Ok(false);
        };
        self.gate.accept(&peer, &request, now_unix_ms)?;
        let outcome = self.dispatch(&peer, &request.command, request.correlation_id, now_unix_ms);
        transport.send(AgentResponse {
            protocol_version: AGENT_PROTOCOL_VERSION,
            nonce: request.nonce,
            correlation_id: request.correlation_id,
            status: self.lifecycle.status(),
            terminal: outcome.terminal,
            recovery: outcome.recovery,
            queued_events: self.queue.len(),
            dropped_events: self.queue.dropped_events(),
            reason: outcome.reason,
            event_page: outcome.event_page,
            cleared_events: outcome.cleared_events,
            counters: self.watcher.counters(),
        });
        Ok(true)
    }

    fn dispatch(
        &mut self,
        peer: &AgentPeer,
        command: &AgentCommand,
        correlation_id: [u8; 16],
        now_unix_ms: u64,
    ) -> AgentDispatchOutcome {
        match command {
            AgentCommand::Start { policy_version } | AgentCommand::Enable { policy_version } => {
                if *policy_version < self.lifecycle.policy.policy_version {
                    return AgentDispatchOutcome::rejected();
                }
                let mut policy = self.lifecycle.policy.clone();
                policy.enabled = true;
                policy.policy_version = *policy_version;
                if !self.persist_policy(&policy) {
                    return AgentDispatchOutcome {
                        terminal: AgentTerminal::Failed,
                        reason: self.current_reason(),
                        ..AgentDispatchOutcome::completed(AgentResponseReason::NoIssue)
                    };
                }
                self.cancel_active_recovery();
                self.pending_recovery_correlation_id = None;
                self.last_recovery_terminal = None;
                self.lifecycle.policy = policy;
                self.lifecycle.status = AgentLifecycleStatus::Starting;
                let watched_roots = self.watcher.start(&self.lifecycle.policy.roots);
                self.lifecycle.watcher_ready(watched_roots);
                let terminal = if self.lifecycle.status == AgentLifecycleStatus::Running {
                    AgentTerminal::Completed
                } else {
                    AgentTerminal::Partial
                };
                AgentDispatchOutcome {
                    terminal,
                    reason: self.current_reason(),
                    ..AgentDispatchOutcome::completed(AgentResponseReason::NoIssue)
                }
            }
            AgentCommand::Stop | AgentCommand::Disable => {
                let mut policy = self.lifecycle.policy.clone();
                policy.enabled = false;
                if !self.persist_policy(&policy) {
                    return AgentDispatchOutcome {
                        terminal: AgentTerminal::Failed,
                        reason: self.current_reason(),
                        ..AgentDispatchOutcome::completed(AgentResponseReason::NoIssue)
                    };
                }
                self.cancel_active_recovery();
                self.pending_recovery_correlation_id = None;
                self.queue.recovery_required = false;
                self.last_recovery_terminal = None;
                self.watcher.stop();
                self.lifecycle.policy = policy;
                self.lifecycle.status = AgentLifecycleStatus::Disabled;
                AgentDispatchOutcome::completed(AgentResponseReason::Disabled)
            }
            AgentCommand::Status => {
                let terminal = self.status_terminal();
                AgentDispatchOutcome {
                    terminal,
                    reason: self.current_reason(),
                    ..AgentDispatchOutcome::completed(AgentResponseReason::NoIssue)
                }
            }
            AgentCommand::Cancel {
                target_correlation_id,
            } => {
                if self.cancel_owned_recovery(*target_correlation_id) {
                    self.last_recovery_terminal = Some(AgentTerminal::Cancelled);
                    if self.lifecycle.policy.enabled {
                        self.lifecycle.status = AgentLifecycleStatus::Starting;
                    }
                    AgentDispatchOutcome {
                        recovery: Some(AgentRecovery::FullRescan),
                        terminal: AgentTerminal::Cancelled,
                        reason: AgentResponseReason::Backpressure,
                        ..AgentDispatchOutcome::completed(AgentResponseReason::NoIssue)
                    }
                } else {
                    AgentDispatchOutcome::rejected()
                }
            }
            AgentCommand::Rescan => {
                self.queue.recovery_required = true;
                self.pending_recovery_correlation_id = Some(correlation_id);
                if self.lifecycle.policy.enabled {
                    self.lifecycle.status = AgentLifecycleStatus::Starting;
                }
                AgentDispatchOutcome {
                    recovery: Some(AgentRecovery::FullRescan),
                    terminal: AgentTerminal::Partial,
                    reason: AgentResponseReason::Backpressure,
                    ..AgentDispatchOutcome::completed(AgentResponseReason::NoIssue)
                }
            }
            AgentCommand::EventPage { cursor, limit } => {
                let after_sequence = match cursor {
                    Some(cursor) => {
                        let Some(cursor) =
                            self.consume_event_cursor(*cursor, peer.audit_token, now_unix_ms)
                        else {
                            return AgentDispatchOutcome::rejected();
                        };
                        cursor.through_sequence
                    }
                    None => self.queue.first_sequence.saturating_sub(1),
                };
                if after_sequence < self.queue.first_sequence.saturating_sub(1) {
                    return AgentDispatchOutcome::rejected();
                }
                let slice = self
                    .queue
                    .page_after(after_sequence, usize::from((*limit).clamp(1, 200)));
                let next_cursor = if slice.events.is_empty() {
                    None
                } else {
                    match self.issue_event_cursor(
                        peer.audit_token,
                        slice.through_sequence,
                        now_unix_ms,
                    ) {
                        Some(cursor) => Some(cursor),
                        None => {
                            return AgentDispatchOutcome {
                                terminal: AgentTerminal::Failed,
                                reason: AgentResponseReason::PolicyUnavailable,
                                ..AgentDispatchOutcome::completed(AgentResponseReason::NoIssue)
                            };
                        }
                    }
                };
                AgentDispatchOutcome {
                    event_page: Some(AgentEventPage {
                        events: slice.events,
                        next_cursor,
                        has_more: slice.has_more,
                    }),
                    ..AgentDispatchOutcome::completed(AgentResponseReason::NoIssue)
                }
            }
            AgentCommand::ClearEvents { through_cursor } => {
                let Some(cursor) =
                    self.consume_event_cursor(*through_cursor, peer.audit_token, now_unix_ms)
                else {
                    return AgentDispatchOutcome::rejected();
                };
                let Some(cleared_events) = self.queue.clear_through(cursor.through_sequence) else {
                    return AgentDispatchOutcome::rejected();
                };
                AgentDispatchOutcome {
                    cleared_events,
                    ..AgentDispatchOutcome::completed(AgentResponseReason::NoIssue)
                }
            }
        }
    }

    fn current_reason(&self) -> AgentResponseReason {
        match self.policy_state {
            AgentPolicyState::Missing => AgentResponseReason::PolicyMissing,
            AgentPolicyState::Corrupt => AgentResponseReason::PolicyCorrupt,
            AgentPolicyState::Denied => AgentResponseReason::PolicyDenied,
            AgentPolicyState::Unavailable => AgentResponseReason::PolicyUnavailable,
            AgentPolicyState::Loaded => match self.lifecycle.status() {
                AgentLifecycleStatus::Disabled => AgentResponseReason::Disabled,
                AgentLifecycleStatus::DegradedPermission => AgentResponseReason::PermissionLost,
                AgentLifecycleStatus::Starting
                    if self.active_recovery.is_some()
                        || self
                            .last_recovery_terminal
                            .is_some_and(|terminal| terminal != AgentTerminal::Completed) =>
                {
                    AgentResponseReason::Backpressure
                }
                AgentLifecycleStatus::Starting | AgentLifecycleStatus::Running => {
                    AgentResponseReason::NoIssue
                }
            },
        }
    }

    fn status_terminal(&self) -> AgentTerminal {
        if self.active_recovery.is_some() {
            return AgentTerminal::Partial;
        }
        if let Some(terminal) = self.last_recovery_terminal {
            if terminal != AgentTerminal::Completed {
                return terminal;
            }
        }
        if matches!(
            self.lifecycle.status,
            AgentLifecycleStatus::Running | AgentLifecycleStatus::Disabled
        ) {
            AgentTerminal::Completed
        } else {
            AgentTerminal::Partial
        }
    }

    fn cancel_active_recovery(&mut self) {
        self.recovery_generation = self.recovery_generation.wrapping_add(1);
        if let Some(active) = self.active_recovery.take() {
            active
                .cancel
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    fn cancel_owned_recovery(&mut self, target_correlation_id: [u8; 16]) -> bool {
        if self
            .active_recovery
            .as_ref()
            .is_some_and(|active| active.owner_correlation_id == Some(target_correlation_id))
        {
            self.cancel_active_recovery();
            return true;
        }
        if self.pending_recovery_correlation_id == Some(target_correlation_id) {
            self.pending_recovery_correlation_id = None;
            self.queue.recovery_required = false;
            return true;
        }
        false
    }

    fn prune_event_cursors(&mut self, now_unix_ms: u64) {
        self.event_cursors
            .retain(|_, cursor| cursor.expires_unix_ms >= now_unix_ms);
        self.event_cursor_order
            .retain(|cursor| self.event_cursors.contains_key(cursor));
    }

    fn issue_event_cursor(
        &mut self,
        owner: [u8; 32],
        through_sequence: u64,
        now_unix_ms: u64,
    ) -> Option<[u8; 24]> {
        const CURSOR_TTL_MS: u64 = 5 * 60 * 1_000;
        const CURSOR_CAPACITY: usize = 512;
        self.prune_event_cursors(now_unix_ms);
        while self.event_cursors.len() >= CURSOR_CAPACITY {
            let Some(oldest) = self.event_cursor_order.pop_front() else {
                break;
            };
            self.event_cursors.remove(&oldest);
        }
        for _ in 0..8 {
            let mut opaque = [0_u8; 24];
            if rand::rngs::OsRng.try_fill_bytes(&mut opaque).is_err() {
                return None;
            }
            if opaque == [0; 24] || self.event_cursors.contains_key(&opaque) {
                continue;
            }
            self.event_cursors.insert(
                opaque,
                AgentEventCursor {
                    owner,
                    through_sequence,
                    expires_unix_ms: now_unix_ms.saturating_add(CURSOR_TTL_MS),
                },
            );
            self.event_cursor_order.push_back(opaque);
            return Some(opaque);
        }
        None
    }

    fn consume_event_cursor(
        &mut self,
        opaque: [u8; 24],
        owner: [u8; 32],
        now_unix_ms: u64,
    ) -> Option<AgentEventCursor> {
        self.prune_event_cursors(now_unix_ms);
        let cursor = self.event_cursors.get(&opaque).copied()?;
        if cursor.owner != owner {
            return None;
        }
        self.event_cursors.remove(&opaque);
        self.event_cursor_order
            .retain(|candidate| *candidate != opaque);
        Some(cursor)
    }

    fn persist_policy(&mut self, policy: &AgentPolicy) -> bool {
        let Ok(bytes) = AgentPolicyEnvelope::seal(policy) else {
            self.policy_state = AgentPolicyState::Corrupt;
            return false;
        };
        match self.store.save(&bytes) {
            Ok(()) => {
                self.policy_state = AgentPolicyState::Loaded;
                true
            }
            Err(AgentPolicyStoreError::Denied) => {
                self.policy_state = AgentPolicyState::Denied;
                false
            }
            Err(AgentPolicyStoreError::Corrupt) => {
                self.policy_state = AgentPolicyState::Corrupt;
                false
            }
            Err(AgentPolicyStoreError::Unavailable) => {
                self.policy_state = AgentPolicyState::Unavailable;
                false
            }
        }
    }

    fn prepare_watcher_recovery(&mut self) -> Option<PreparedAgentRecovery> {
        const MAX_SIGNALS_PER_POLL: usize = 16_384;
        for signal in self.watcher.drain_signals(MAX_SIGNALS_PER_POLL) {
            match signal {
                AgentWatcherSignal::Object { object_id, root } => {
                    self.queue.push(AgentObjectEvent {
                        object_id,
                        root,
                        feed_generation: self.queue.feed_generation,
                    });
                }
                AgentWatcherSignal::PermissionLost => {
                    self.cancel_active_recovery();
                    self.last_recovery_terminal = Some(AgentTerminal::Partial);
                    self.lifecycle.permission_lost();
                }
                AgentWatcherSignal::Overflow => self.queue.recovery_required = true,
            }
        }
        if self.active_recovery.is_some()
            || !self.lifecycle.policy.enabled
            || self.lifecycle.status == AgentLifecycleStatus::DegradedPermission
        {
            return None;
        }
        self.queue.take_recovery()?;
        self.recovery_generation = self.recovery_generation.wrapping_add(1);
        let generation = self.recovery_generation;
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let clear_through_sequence = self.queue.next_sequence.saturating_sub(1);
        let job = self.watcher.prepare_full_rescan();
        let owner_correlation_id = self.pending_recovery_correlation_id.take();
        self.active_recovery = Some(ActiveAgentRecovery {
            generation,
            cancel: cancel.clone(),
            clear_through_sequence,
            owner_correlation_id,
        });
        self.last_recovery_terminal = None;
        self.lifecycle.status = AgentLifecycleStatus::Starting;
        Some(PreparedAgentRecovery {
            generation,
            cancel,
            job,
        })
    }

    fn finish_watcher_recovery(&mut self, generation: u64, terminal: AgentTerminal) {
        let Some(active) = self.active_recovery.as_ref() else {
            return;
        };
        if active.generation != generation
            || generation != self.recovery_generation
            || active.cancel.load(std::sync::atomic::Ordering::Acquire)
        {
            return;
        }
        let active = self
            .active_recovery
            .take()
            .expect("checked active recovery");
        self.last_recovery_terminal = Some(terminal);
        if terminal == AgentTerminal::Completed && self.lifecycle.policy.enabled {
            self.queue
                .complete_recovery_through(active.clear_through_sequence);
            if self.queue.recovery_required {
                self.lifecycle.status = AgentLifecycleStatus::Starting;
            } else {
                self.lifecycle.status = AgentLifecycleStatus::Running;
            }
        } else if self.lifecycle.policy.enabled {
            // A partial, failed, or cancelled snapshot cannot support a
            // truthful Running lifecycle. Preserve the queued evidence and
            // terminal until an explicit/new recovery succeeds.
            self.lifecycle.status = AgentLifecycleStatus::Starting;
        }
    }

    #[cfg(test)]
    fn poll_watcher(&mut self) -> (Option<AgentRecovery>, Option<AgentTerminal>) {
        let Some(prepared) = self.prepare_watcher_recovery() else {
            return (None, None);
        };
        let generation = prepared.generation;
        let terminal = (prepared.job)(prepared.cancel);
        self.finish_watcher_recovery(generation, terminal);
        (Some(AgentRecovery::FullRescan), Some(terminal))
    }

    pub fn ingest_event(&mut self, event: AgentObjectEvent) {
        self.queue.push(event);
    }

    pub fn set_feed_generation(&mut self, generation: u64) {
        self.queue.set_feed_generation(generation);
    }

    #[must_use]
    pub fn policy_state(&self) -> AgentPolicyState {
        self.policy_state
    }

    #[must_use]
    pub fn watcher(&self) -> &W {
        &self.watcher
    }
}

fn poll_shared_agent_runtime<W: AgentWatcher, S: AgentPolicyStore>(
    runtime: &std::sync::Weak<std::sync::Mutex<AgentRuntime<W, S>>>,
) -> bool {
    let Some(runtime) = runtime.upgrade() else {
        return false;
    };
    let prepared = {
        let Ok(mut runtime) = runtime.lock() else {
            return false;
        };
        runtime.prepare_watcher_recovery()
    };
    if let Some(prepared) = prepared {
        let generation = prepared.generation;
        let terminal = (prepared.job)(prepared.cancel);
        if let Ok(mut runtime) = runtime.lock() {
            runtime.finish_watcher_recovery(generation, terminal);
        }
    };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW_MS: u64 = 1_700_000_000_000;

    fn peer(audit_byte: u8) -> AgentPeer {
        AgentPeer {
            uid: 501,
            team_identifier: "TEAMFIXTURE".into(),
            signing_identifier: "com.emeraldcore.app".into(),
            audit_token: [audit_byte; 32],
        }
    }

    fn request(nonce_byte: u8, correlation_byte: u8, command: AgentCommand) -> AgentRequest {
        AgentRequest {
            protocol_version: AGENT_PROTOCOL_VERSION,
            nonce: [nonce_byte; 24],
            correlation_id: [correlation_byte; 16],
            issued_unix_ms: NOW_MS,
            command,
        }
    }

    #[test]
    fn ipc_rejects_wrong_peer_version_stale_replay_and_cross_peer_cancel() {
        let requirement = AgentPeerRequirement {
            uid: 501,
            team_identifier: "TEAMFIXTURE".into(),
            signing_identifier: "com.emeraldcore.app".into(),
        };
        let mut gate = AgentProtocolGate::new(requirement, 64);
        let enable = request(1, 7, AgentCommand::Enable { policy_version: 4 });

        assert_eq!(gate.accept(&peer(1), &enable, NOW_MS), Ok(()));
        assert_eq!(
            gate.accept(&peer(1), &enable, NOW_MS),
            Err(AgentReject::Replay)
        );

        let mut wrong_version = request(2, 8, AgentCommand::Status);
        wrong_version.protocol_version += 1;
        assert_eq!(
            gate.accept(&peer(1), &wrong_version, NOW_MS),
            Err(AgentReject::ProtocolVersion)
        );

        let mut stale = request(3, 9, AgentCommand::Status);
        stale.issued_unix_ms = NOW_MS - AGENT_REQUEST_FRESHNESS_MS - 1;
        assert_eq!(
            gate.accept(&peer(1), &stale, NOW_MS),
            Err(AgentReject::Stale)
        );

        let wrong_team = AgentPeer {
            team_identifier: "ATTACKER".into(),
            ..peer(2)
        };
        assert_eq!(
            gate.accept(&wrong_team, &request(4, 10, AgentCommand::Status), NOW_MS),
            Err(AgentReject::Peer)
        );

        let cancel = request(
            5,
            11,
            AgentCommand::Cancel {
                target_correlation_id: enable.correlation_id,
            },
        );
        assert_eq!(
            gate.accept(&peer(2), &cancel, NOW_MS),
            Err(AgentReject::NotRequestOwner)
        );
        assert_eq!(gate.accept(&peer(1), &cancel, NOW_MS), Ok(()));
    }

    #[test]
    fn ten_thousand_event_flood_is_bounded_and_overflow_forces_full_rescan() {
        let mut queue = AgentEventQueue::new(1_024, 7);
        for sequence in 0..10_000_u64 {
            queue.push(AgentObjectEvent {
                object_id: sequence.to_be_bytes().repeat(2).try_into().unwrap(),
                root: AgentWatchRoot::Downloads,
                feed_generation: 7,
            });
        }

        assert_eq!(queue.len(), 1_024);
        assert_eq!(queue.dropped_events(), 8_976);
        assert!(queue.recovery_required());
        assert_eq!(queue.take_recovery(), Some(AgentRecovery::FullRescan));
        assert_eq!(
            queue.take_recovery(),
            None,
            "recovery acknowledgement is one-shot"
        );

        queue.set_feed_generation(8);
        queue.push(AgentObjectEvent {
            object_id: [9; 16],
            root: AgentWatchRoot::Applications,
            feed_generation: 7,
        });
        assert!(
            queue.recovery_required(),
            "feed race cannot scan stale policy"
        );
    }

    #[test]
    fn hundred_thousand_event_overflow_keeps_constant_queue_and_one_shot_recovery() {
        let mut queue = AgentEventQueue::new(1_024, 11);
        let started = std::time::Instant::now();
        for sequence in 0..100_000_u64 {
            queue.push(AgentObjectEvent {
                object_id: sequence.to_be_bytes().repeat(2).try_into().unwrap(),
                root: AgentWatchRoot::Downloads,
                feed_generation: 11,
            });
        }

        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(queue.len(), 1_024);
        assert_eq!(queue.dropped_events(), 98_976);
        assert_eq!(queue.take_recovery(), Some(AgentRecovery::FullRescan));
        assert_eq!(queue.take_recovery(), None);
    }

    #[test]
    fn restart_login_reboot_and_permission_loss_report_truth_not_ui_lifetime() {
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 9,
            roots: vec![AgentWatchRoot::Downloads, AgentWatchRoot::Applications],
        };
        let encoded = policy.encode().unwrap();
        let restored = AgentPolicy::decode(&encoded).unwrap();

        for cause in [AgentLaunchCause::Login, AgentLaunchCause::Reboot] {
            let mut lifecycle = AgentLifecycle::restore(restored.clone(), cause);
            assert_eq!(lifecycle.status(), AgentLifecycleStatus::Starting);
            lifecycle.watcher_ready(2);
            assert_eq!(lifecycle.status(), AgentLifecycleStatus::Running);
            lifecycle.permission_lost();
            assert_eq!(lifecycle.status(), AgentLifecycleStatus::DegradedPermission);
        }

        let disabled = AgentPolicy {
            enabled: false,
            ..restored
        };
        assert_eq!(
            AgentLifecycle::restore(disabled, AgentLaunchCause::Login).status(),
            AgentLifecycleStatus::Disabled
        );
    }

    #[test]
    fn app_store_xcode_project_does_not_package_persistent_protection_agent() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let project = std::fs::read_to_string(root.join("emerald-gui/project.yml")).unwrap();
        let generated_project =
            std::fs::read_to_string(root.join("emerald-gui/EmeraldCore.xcodeproj/project.pbxproj"))
                .unwrap();
        let app_entitlements = plist::Value::from_file(
            root.join("emerald-gui/EmeraldCore/Resources/EmeraldCore.entitlements"),
        )
        .unwrap();

        for forbidden in [
            "EmeraldProtectionAgent",
            "Library/LaunchAgents",
            "com.emeraldcore.protection-agent",
            "verify_protection_agent_signing.sh",
        ] {
            assert!(
                !project.contains(forbidden),
                "App Store project spec packages {forbidden}"
            );
            assert!(
                !generated_project.contains(forbidden),
                "generated App Store project packages {forbidden}"
            );
        }

        let app_entitlements = app_entitlements.as_dictionary().unwrap();
        assert_eq!(
            app_entitlements
                .get("com.apple.security.app-sandbox")
                .and_then(plist::Value::as_boolean),
            Some(true)
        );
        assert!(!app_entitlements.contains_key("keychain-access-groups"));
    }

    #[test]
    fn malware_ui_fixture_is_compiled_only_in_debug() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for relative in [
            "emerald-gui/EmeraldCore/Features/Protection/MalwareRemovalViewModel.swift",
            "emerald-gui/EmeraldCore/Features/Protection/MalwareRemovalView.swift",
        ] {
            let source = std::fs::read_to_string(root.join(relative)).unwrap();
            let mut debug_depth = 0_u32;
            for (index, line) in source.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed == "#if DEBUG" {
                    debug_depth += 1;
                    continue;
                }
                if trimmed == "#endif" {
                    debug_depth = debug_depth.saturating_sub(1);
                    continue;
                }
                if [
                    "isUITestFixtureReady",
                    "uiTestFixtureEnabled",
                    "finding-ui-eicar",
                    "fixture-v1",
                    "task5-malware-fixture-ready",
                ]
                .iter()
                .any(|marker| line.contains(marker))
                {
                    assert!(
                        debug_depth > 0,
                        "{relative}:{} exposes DEBUG fixture marker in Release source: {trimmed}",
                        index + 1
                    );
                }
            }
            assert_eq!(debug_depth, 0, "{relative} has unbalanced DEBUG guards");
        }
    }

    #[derive(Debug, Default)]
    struct FakeWatcher {
        watched_roots: Vec<AgentWatchRoot>,
        stop_count: usize,
        full_rescan_count: usize,
        full_rescan_terminal: Option<AgentTerminal>,
        signals: VecDeque<AgentWatcherSignal>,
        counters: AgentCounters,
    }

    impl AgentWatcher for FakeWatcher {
        fn start(&mut self, roots: &[AgentWatchRoot]) -> usize {
            self.watched_roots = roots.to_vec();
            roots.len()
        }

        fn stop(&mut self) {
            self.stop_count += 1;
            self.watched_roots.clear();
        }

        fn prepare_full_rescan(&mut self) -> AgentRecoveryJob {
            self.full_rescan_count += 1;
            let terminal = self
                .full_rescan_terminal
                .unwrap_or(AgentTerminal::Completed);
            Box::new(move |_| terminal)
        }

        fn drain_signals(&mut self, limit: usize) -> Vec<AgentWatcherSignal> {
            (0..limit)
                .filter_map(|_| self.signals.pop_front())
                .collect()
        }

        fn counters(&self) -> AgentCounters {
            self.counters
        }
    }

    #[derive(Debug, Clone)]
    struct FakePolicyStore {
        state: std::sync::Arc<std::sync::Mutex<FakePolicyState>>,
    }

    #[derive(Debug, Clone)]
    enum FakePolicyState {
        Bytes(Option<Vec<u8>>),
        Denied,
    }

    impl FakePolicyStore {
        fn missing() -> Self {
            Self {
                state: std::sync::Arc::new(std::sync::Mutex::new(FakePolicyState::Bytes(None))),
            }
        }

        fn corrupt() -> Self {
            Self {
                state: std::sync::Arc::new(std::sync::Mutex::new(FakePolicyState::Bytes(Some(
                    b"tampered-policy".to_vec(),
                )))),
            }
        }

        fn denied() -> Self {
            Self {
                state: std::sync::Arc::new(std::sync::Mutex::new(FakePolicyState::Denied)),
            }
        }
    }

    impl AgentPolicyStore for FakePolicyStore {
        fn load(&self) -> Result<Option<Vec<u8>>, AgentPolicyStoreError> {
            match self.state.lock().unwrap().clone() {
                FakePolicyState::Bytes(bytes) => Ok(bytes),
                FakePolicyState::Denied => Err(AgentPolicyStoreError::Denied),
            }
        }

        fn save(&self, bytes: &[u8]) -> Result<(), AgentPolicyStoreError> {
            *self.state.lock().unwrap() = FakePolicyState::Bytes(Some(bytes.to_vec()));
            Ok(())
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keychain_policy_identity_is_exact_and_team_scoped() {
        let store = KeychainAgentPolicyStore::new("TEAMFIXTURE").unwrap();
        assert_eq!(store.service(), AGENT_POLICY_KEYCHAIN_SERVICE);
        assert_eq!(store.account(), AGENT_POLICY_KEYCHAIN_ACCOUNT);
        assert_eq!(
            store.access_group(),
            "TEAMFIXTURE.com.emeraldcore.protection.shared"
        );
        assert!(matches!(
            KeychainAgentPolicyStore::new(""),
            Err(AgentPolicyStoreError::Unavailable)
        ));
        assert!(matches!(
            KeychainAgentPolicyStore::new("TEAM.invalid"),
            Err(AgentPolicyStoreError::Unavailable)
        ));
    }

    #[test]
    fn durable_policy_recreates_enabled_and_disabled_runtime_fail_closed() {
        let requirement = AgentPeerRequirement {
            uid: 501,
            team_identifier: "TEAMFIXTURE".into(),
            signing_identifier: "com.emeraldcore.app".into(),
        };
        let store = FakePolicyStore::missing();
        let mut missing = AgentRuntime::restore(
            requirement.clone(),
            store.clone(),
            AgentLaunchCause::Login,
            FakeWatcher::default(),
            16,
            1,
        );
        assert_eq!(missing.lifecycle.status(), AgentLifecycleStatus::Disabled);
        assert_eq!(missing.policy_state(), AgentPolicyState::Missing);
        assert!(missing.watcher().watched_roots.is_empty());

        let mut transport = FakeTransport {
            inbound: VecDeque::from([(
                peer(1),
                request(60, 60, AgentCommand::Enable { policy_version: 7 }),
            )]),
            outbound: Vec::new(),
        };
        assert_eq!(missing.serve_next(&mut transport, NOW_MS), Ok(true));
        assert_eq!(transport.outbound[0].status, AgentLifecycleStatus::Running);
        drop(missing);

        let mut rebooted = AgentRuntime::restore(
            requirement.clone(),
            store.clone(),
            AgentLaunchCause::Reboot,
            FakeWatcher::default(),
            16,
            1,
        );
        assert_eq!(rebooted.policy_state(), AgentPolicyState::Loaded);
        assert_eq!(rebooted.lifecycle.status(), AgentLifecycleStatus::Running);
        assert!(!rebooted.watcher().watched_roots.is_empty());

        let mut transport = FakeTransport {
            inbound: VecDeque::from([(peer(1), request(61, 61, AgentCommand::Disable))]),
            outbound: Vec::new(),
        };
        assert_eq!(rebooted.serve_next(&mut transport, NOW_MS), Ok(true));
        drop(rebooted);
        let disabled = AgentRuntime::restore(
            requirement.clone(),
            store,
            AgentLaunchCause::Login,
            FakeWatcher::default(),
            16,
            1,
        );
        assert_eq!(disabled.policy_state(), AgentPolicyState::Loaded);
        assert_eq!(disabled.lifecycle.status(), AgentLifecycleStatus::Disabled);
        assert!(disabled.watcher().watched_roots.is_empty());

        for (store, expected) in [
            (FakePolicyStore::corrupt(), AgentPolicyState::Corrupt),
            (FakePolicyStore::denied(), AgentPolicyState::Denied),
        ] {
            let runtime = AgentRuntime::restore(
                requirement.clone(),
                store,
                AgentLaunchCause::Login,
                FakeWatcher::default(),
                16,
                1,
            );
            assert_eq!(runtime.policy_state(), expected);
            assert_eq!(runtime.lifecycle.status(), AgentLifecycleStatus::Disabled);
            assert!(runtime.watcher().watched_roots.is_empty());
        }
    }

    #[test]
    fn watcher_signals_enter_runtime_queue_and_permission_loss_is_degraded() {
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut watcher = FakeWatcher::default();
        watcher.signals.extend([
            AgentWatcherSignal::Object {
                object_id: [1; 16],
                root: AgentWatchRoot::Downloads,
            },
            AgentWatcherSignal::PermissionLost,
        ]);
        let mut runtime = AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy,
            AgentLaunchCause::Login,
            watcher,
            8,
            9,
        );

        assert_eq!(runtime.poll_watcher(), (None, None));
        assert_eq!(
            runtime.lifecycle.status(),
            AgentLifecycleStatus::DegradedPermission
        );
        assert_eq!(runtime.queue.len(), 1);
        assert_eq!(runtime.queue.events[0].object_id, [1; 16]);
        assert_eq!(runtime.queue.events[0].feed_generation, 9);
    }

    #[test]
    fn permission_loss_cannot_be_hidden_by_same_batch_overflow_recovery() {
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut watcher = FakeWatcher::default();
        watcher.signals.extend([
            AgentWatcherSignal::PermissionLost,
            AgentWatcherSignal::Overflow,
        ]);
        let mut runtime = AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy,
            AgentLaunchCause::Login,
            watcher,
            8,
            9,
        );
        runtime.lifecycle.watcher_ready(1);

        assert_eq!(runtime.poll_watcher(), (None, None));
        assert_eq!(
            runtime.lifecycle.status(),
            AgentLifecycleStatus::DegradedPermission
        );
        assert!(runtime.queue.recovery_required());
        assert_eq!(runtime.watcher().full_rescan_count, 0);
    }

    #[test]
    fn watcher_overflow_runs_one_automatic_recovery_and_clears_stale_events() {
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut watcher = FakeWatcher::default();
        for value in 1..=3 {
            watcher.signals.push_back(AgentWatcherSignal::Object {
                object_id: [value; 16],
                root: AgentWatchRoot::Downloads,
            });
        }
        let mut runtime = AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy,
            AgentLaunchCause::Login,
            watcher,
            2,
            9,
        );

        assert_eq!(
            runtime.poll_watcher(),
            (
                Some(AgentRecovery::FullRescan),
                Some(AgentTerminal::Completed)
            )
        );
        assert_eq!(runtime.watcher().full_rescan_count, 1);
        assert_eq!(runtime.queue.dropped_events(), 1);
        assert!(runtime.queue.is_empty());
        assert_eq!(runtime.poll_watcher(), (None, None));
        assert_eq!(runtime.watcher().full_rescan_count, 1);
    }

    #[test]
    fn partial_overflow_recovery_preserves_terminal_and_cannot_remain_running() {
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut watcher = FakeWatcher {
            full_rescan_terminal: Some(AgentTerminal::Partial),
            ..FakeWatcher::default()
        };
        watcher.signals.extend([
            AgentWatcherSignal::Object {
                object_id: [1; 16],
                root: AgentWatchRoot::Downloads,
            },
            AgentWatcherSignal::Object {
                object_id: [2; 16],
                root: AgentWatchRoot::Downloads,
            },
        ]);
        let mut runtime = AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy,
            AgentLaunchCause::Login,
            watcher,
            1,
            9,
        );
        runtime.lifecycle.watcher_ready(1);

        assert_eq!(
            runtime.poll_watcher(),
            (
                Some(AgentRecovery::FullRescan),
                Some(AgentTerminal::Partial)
            )
        );
        assert_ne!(runtime.lifecycle.status(), AgentLifecycleStatus::Running);

        let mut transport = FakeTransport {
            inbound: VecDeque::from([(peer(3), request(70, 70, AgentCommand::Status))]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut transport, NOW_MS), Ok(true));
        assert_eq!(transport.outbound[0].terminal, AgentTerminal::Partial);
        assert_eq!(
            transport.outbound[0].reason,
            AgentResponseReason::Backpressure
        );
        assert_eq!(transport.outbound[0].dropped_events, 1);
        assert_eq!(transport.outbound[0].queued_events, 1);
    }

    #[test]
    fn failed_overflow_recovery_remains_typed_degraded_truth() {
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut watcher = FakeWatcher {
            full_rescan_terminal: Some(AgentTerminal::Failed),
            ..FakeWatcher::default()
        };
        watcher.signals.push_back(AgentWatcherSignal::Overflow);
        let mut runtime = AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy,
            AgentLaunchCause::Login,
            watcher,
            8,
            9,
        );
        runtime.lifecycle.watcher_ready(1);

        assert_eq!(
            runtime.poll_watcher(),
            (Some(AgentRecovery::FullRescan), Some(AgentTerminal::Failed))
        );
        let mut transport = FakeTransport {
            inbound: VecDeque::from([(peer(3), request(73, 73, AgentCommand::Status))]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut transport, NOW_MS), Ok(true));
        assert_eq!(transport.outbound[0].status, AgentLifecycleStatus::Starting);
        assert_eq!(transport.outbound[0].terminal, AgentTerminal::Failed);
        assert_eq!(
            transport.outbound[0].reason,
            AgentResponseReason::Backpressure
        );
    }

    #[test]
    fn unrelated_owned_request_cannot_cancel_automatic_recovery() {
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut watcher = FakeWatcher::default();
        watcher.signals.push_back(AgentWatcherSignal::Overflow);
        let mut runtime = AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy,
            AgentLaunchCause::Login,
            watcher,
            8,
            9,
        );
        runtime.lifecycle.watcher_ready(1);
        let mut owner = FakeTransport {
            inbound: VecDeque::from([(peer(5), request(74, 74, AgentCommand::Status))]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut owner, NOW_MS), Ok(true));
        let prepared = runtime.prepare_watcher_recovery().unwrap();
        let generation = prepared.generation;

        let mut cancel = FakeTransport {
            inbound: VecDeque::from([(
                peer(5),
                request(
                    75,
                    75,
                    AgentCommand::Cancel {
                        target_correlation_id: [74; 16],
                    },
                ),
            )]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut cancel, NOW_MS), Ok(true));
        assert_eq!(cancel.outbound[0].terminal, AgentTerminal::Failed);
        assert_eq!(cancel.outbound[0].reason, AgentResponseReason::Rejected);

        let terminal = (prepared.job)(prepared.cancel);
        runtime.finish_watcher_recovery(generation, terminal);
        assert_eq!(runtime.lifecycle.status(), AgentLifecycleStatus::Running);
        assert_eq!(
            runtime.last_recovery_terminal,
            Some(AgentTerminal::Completed)
        );
    }

    #[test]
    fn owner_cancel_invalidates_explicit_recovery_before_stale_completion() {
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut runtime = AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy,
            AgentLaunchCause::Login,
            FakeWatcher::default(),
            8,
            9,
        );
        runtime.lifecycle.watcher_ready(1);
        let mut rescan = FakeTransport {
            inbound: VecDeque::from([(peer(6), request(76, 76, AgentCommand::Rescan))]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut rescan, NOW_MS), Ok(true));
        let prepared = runtime.prepare_watcher_recovery().unwrap();
        let generation = prepared.generation;

        let mut cancel = FakeTransport {
            inbound: VecDeque::from([(
                peer(6),
                request(
                    77,
                    77,
                    AgentCommand::Cancel {
                        target_correlation_id: [76; 16],
                    },
                ),
            )]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut cancel, NOW_MS), Ok(true));
        assert_eq!(cancel.outbound[0].terminal, AgentTerminal::Cancelled);
        assert_eq!(cancel.outbound[0].reason, AgentResponseReason::Backpressure);

        let terminal = (prepared.job)(prepared.cancel);
        runtime.finish_watcher_recovery(generation, terminal);
        assert_eq!(runtime.lifecycle.status(), AgentLifecycleStatus::Starting);
        assert_eq!(
            runtime.last_recovery_terminal,
            Some(AgentTerminal::Cancelled)
        );
    }

    #[derive(Debug)]
    struct SlowRecoveryWatcher {
        started: std::sync::mpsc::SyncSender<()>,
        release: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
        watched_roots: Vec<AgentWatchRoot>,
    }

    impl AgentWatcher for SlowRecoveryWatcher {
        fn start(&mut self, roots: &[AgentWatchRoot]) -> usize {
            self.watched_roots = roots.to_vec();
            roots.len()
        }

        fn stop(&mut self) {
            self.watched_roots.clear();
        }

        fn prepare_full_rescan(&mut self) -> AgentRecoveryJob {
            let started = self.started.clone();
            let release = self.release.clone();
            Box::new(move |cancel| {
                started.send(()).unwrap();
                let (lock, condvar) = &*release;
                let mut released = lock.lock().unwrap();
                while !*released && !cancel.load(std::sync::atomic::Ordering::Acquire) {
                    let (next, _) = condvar
                        .wait_timeout(released, std::time::Duration::from_millis(10))
                        .unwrap();
                    released = next;
                }
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    AgentTerminal::Cancelled
                } else {
                    AgentTerminal::Completed
                }
            })
        }

        fn drain_signals(&mut self, _: usize) -> Vec<AgentWatcherSignal> {
            vec![AgentWatcherSignal::Overflow]
        }
    }

    #[test]
    fn slow_recovery_does_not_hold_control_mutex_and_stop_wins_stale_completion() {
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let release =
            std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let runtime = std::sync::Arc::new(std::sync::Mutex::new(AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy,
            AgentLaunchCause::Login,
            SlowRecoveryWatcher {
                started: started_tx,
                release: release.clone(),
                watched_roots: vec![AgentWatchRoot::Downloads],
            },
            8,
            9,
        )));
        runtime.lock().unwrap().lifecycle.watcher_ready(1);
        let weak = std::sync::Arc::downgrade(&runtime);
        let worker = std::thread::spawn(move || poll_shared_agent_runtime(&weak));
        started_rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("recovery fixture started");

        let control_started = std::time::Instant::now();
        let responsive = if let Ok(mut runtime) = runtime.try_lock() {
            let mut transport = FakeTransport {
                inbound: VecDeque::from([
                    (peer(4), request(71, 71, AgentCommand::Status)),
                    (peer(4), request(72, 72, AgentCommand::Stop)),
                ]),
                outbound: Vec::new(),
            };
            assert_eq!(runtime.serve_next(&mut transport, NOW_MS), Ok(true));
            assert_eq!(transport.outbound[0].status, AgentLifecycleStatus::Starting);
            assert_eq!(transport.outbound[0].terminal, AgentTerminal::Partial);
            assert_eq!(
                transport.outbound[0].reason,
                AgentResponseReason::Backpressure
            );
            assert_eq!(runtime.serve_next(&mut transport, NOW_MS), Ok(true));
            assert_eq!(transport.outbound[1].status, AgentLifecycleStatus::Disabled);
            true
        } else {
            false
        };

        let (lock, condvar) = &*release;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
        assert!(worker.join().unwrap());
        assert!(responsive, "recovery held the control-plane mutex");
        assert!(control_started.elapsed() < std::time::Duration::from_millis(250));
        assert_eq!(
            runtime.lock().unwrap().lifecycle.status(),
            AgentLifecycleStatus::Disabled,
            "stale recovery completion must not restore Running"
        );
    }

    #[test]
    fn runtime_pump_tick_recovers_without_ui_request_and_stops_after_drop() {
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut watcher = FakeWatcher::default();
        watcher.signals.push_back(AgentWatcherSignal::Overflow);
        let runtime = std::sync::Arc::new(std::sync::Mutex::new(AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy,
            AgentLaunchCause::Login,
            watcher,
            8,
            9,
        )));
        let weak = std::sync::Arc::downgrade(&runtime);

        assert!(poll_shared_agent_runtime(&weak));
        assert_eq!(runtime.lock().unwrap().watcher().full_rescan_count, 1);
        assert!(poll_shared_agent_runtime(&weak));
        assert_eq!(runtime.lock().unwrap().watcher().full_rescan_count, 1);
        drop(runtime);
        assert!(!poll_shared_agent_runtime(&weak));
    }

    #[test]
    fn event_pages_are_bounded_peer_owned_and_clear_through_cursor_is_atomic() {
        let policy = AgentPolicy {
            enabled: true,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut runtime = AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy,
            AgentLaunchCause::Login,
            FakeWatcher::default(),
            300,
            9,
        );
        for value in 0..205_u64 {
            runtime.ingest_event(AgentObjectEvent {
                object_id: value.to_be_bytes().repeat(2).try_into().unwrap(),
                root: AgentWatchRoot::Downloads,
                feed_generation: 9,
            });
        }
        let mut page_transport = FakeTransport {
            inbound: VecDeque::from([(
                peer(1),
                request(
                    70,
                    70,
                    AgentCommand::EventPage {
                        cursor: None,
                        limit: 500,
                    },
                ),
            )]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut page_transport, NOW_MS), Ok(true));
        let page = page_transport.outbound[0]
            .event_page
            .clone()
            .expect("event page response");
        assert_eq!(page.events.len(), 200);
        assert!(page.has_more);
        let cursor = page.next_cursor.expect("opaque next cursor");
        assert_ne!(cursor, [0; 24]);

        let mut wrong_peer = FakeTransport {
            inbound: VecDeque::from([(
                peer(2),
                request(
                    71,
                    71,
                    AgentCommand::ClearEvents {
                        through_cursor: cursor,
                    },
                ),
            )]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut wrong_peer, NOW_MS), Ok(true));
        assert_eq!(wrong_peer.outbound[0].terminal, AgentTerminal::Failed);
        assert_eq!(wrong_peer.outbound[0].reason, AgentResponseReason::Rejected);
        assert_eq!(runtime.queue.len(), 205);

        let mut owner = FakeTransport {
            inbound: VecDeque::from([(
                peer(1),
                request(
                    72,
                    72,
                    AgentCommand::ClearEvents {
                        through_cursor: cursor,
                    },
                ),
            )]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut owner, NOW_MS), Ok(true));
        assert_eq!(owner.outbound[0].terminal, AgentTerminal::Completed);
        assert_eq!(owner.outbound[0].cleared_events, 200);
        assert_eq!(runtime.queue.len(), 5);

        let mut replay = FakeTransport {
            inbound: VecDeque::from([(
                peer(1),
                request(
                    73,
                    73,
                    AgentCommand::ClearEvents {
                        through_cursor: cursor,
                    },
                ),
            )]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut replay, NOW_MS), Ok(true));
        assert_eq!(replay.outbound[0].terminal, AgentTerminal::Failed);
        assert_eq!(replay.outbound[0].reason, AgentResponseReason::Rejected);
        assert_eq!(runtime.queue.len(), 5);
    }

    #[test]
    fn status_keeps_lifecycle_terminal_reason_and_real_counters_distinct() {
        let counters = AgentCounters {
            events_received: 11,
            files_scanned: 10,
            threats_detected: 3,
            threats_quarantined: 2,
            events_rate_limited: 4,
            events_debounced: 5,
            scan_errors: 6,
            uptime_ms: 7_000,
            watched_roots: 1,
        };
        let policy = AgentPolicy {
            enabled: false,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut runtime = AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            policy.clone(),
            AgentLaunchCause::Login,
            FakeWatcher {
                counters,
                ..FakeWatcher::default()
            },
            8,
            9,
        );
        let mut transport = FakeTransport {
            inbound: VecDeque::from([(peer(1), request(80, 80, AgentCommand::Status))]),
            outbound: Vec::new(),
        };
        assert_eq!(runtime.serve_next(&mut transport, NOW_MS), Ok(true));
        let disabled = &transport.outbound[0];
        assert_eq!(disabled.status, AgentLifecycleStatus::Disabled);
        assert_eq!(disabled.terminal, AgentTerminal::Completed);
        assert_eq!(disabled.reason, AgentResponseReason::Disabled);
        assert_eq!(disabled.counters, counters);

        let mut degraded = AgentRuntime::new(
            AgentPeerRequirement {
                uid: 501,
                team_identifier: "TEAMFIXTURE".into(),
                signing_identifier: "com.emeraldcore.app".into(),
            },
            AgentPolicy {
                enabled: true,
                ..policy
            },
            AgentLaunchCause::Login,
            FakeWatcher {
                signals: VecDeque::from([AgentWatcherSignal::PermissionLost]),
                counters,
                ..FakeWatcher::default()
            },
            8,
            9,
        );
        let _ = degraded.poll_watcher();
        let mut transport = FakeTransport {
            inbound: VecDeque::from([(peer(1), request(81, 81, AgentCommand::Status))]),
            outbound: Vec::new(),
        };
        assert_eq!(degraded.serve_next(&mut transport, NOW_MS), Ok(true));
        let degraded = &transport.outbound[0];
        assert_eq!(degraded.status, AgentLifecycleStatus::DegradedPermission);
        assert_eq!(degraded.terminal, AgentTerminal::Partial);
        assert_eq!(degraded.reason, AgentResponseReason::PermissionLost);
        assert_eq!(degraded.counters, counters);
    }

    #[derive(Debug, Default)]
    struct FakeTransport {
        inbound: VecDeque<(AgentPeer, AgentRequest)>,
        outbound: Vec<AgentResponse>,
    }

    impl AgentTransport for FakeTransport {
        fn receive(&mut self) -> Option<(AgentPeer, AgentRequest)> {
            self.inbound.pop_front()
        }

        fn send(&mut self, response: AgentResponse) {
            self.outbound.push(response);
        }
    }

    #[test]
    fn authenticated_transport_drives_start_status_rescan_stop_and_watcher_lifecycle() {
        let requirement = AgentPeerRequirement {
            uid: 501,
            team_identifier: "TEAMFIXTURE".into(),
            signing_identifier: "com.emeraldcore.app".into(),
        };
        let policy = AgentPolicy {
            enabled: false,
            policy_version: 3,
            roots: vec![AgentWatchRoot::Downloads, AgentWatchRoot::Applications],
        };
        let mut runtime = AgentRuntime::new(
            requirement,
            policy,
            AgentLaunchCause::Login,
            FakeWatcher::default(),
            1_024,
            7,
        );
        let mut transport = FakeTransport::default();
        transport.inbound.extend([
            (
                peer(1),
                request(10, 10, AgentCommand::Start { policy_version: 4 }),
            ),
            (peer(1), request(11, 11, AgentCommand::Status)),
            (peer(1), request(12, 12, AgentCommand::Rescan)),
            (peer(1), request(13, 13, AgentCommand::Stop)),
        ]);

        for _ in 0..4 {
            assert_eq!(runtime.serve_next(&mut transport, NOW_MS), Ok(true));
        }
        assert_eq!(runtime.serve_next(&mut transport, NOW_MS), Ok(false));

        assert_eq!(transport.outbound.len(), 4);
        assert_eq!(
            transport
                .outbound
                .iter()
                .map(|response| response.status)
                .collect::<Vec<_>>(),
            vec![
                AgentLifecycleStatus::Running,
                AgentLifecycleStatus::Running,
                AgentLifecycleStatus::Starting,
                AgentLifecycleStatus::Disabled,
            ]
        );
        assert_eq!(transport.outbound[0].correlation_id, [10; 16]);
        assert_eq!(
            transport.outbound[2].recovery,
            Some(AgentRecovery::FullRescan)
        );
        assert_eq!(transport.outbound[2].terminal, AgentTerminal::Partial);
        assert_eq!(
            transport.outbound[2].reason,
            AgentResponseReason::Backpressure
        );
        assert_eq!(runtime.watcher().full_rescan_count, 0);
        assert_eq!(runtime.watcher().stop_count, 1);
        assert!(runtime.watcher().watched_roots.is_empty());
    }

    #[test]
    fn rejected_peer_never_reaches_watcher_or_receives_fabricated_response() {
        let requirement = AgentPeerRequirement {
            uid: 501,
            team_identifier: "TEAMFIXTURE".into(),
            signing_identifier: "com.emeraldcore.app".into(),
        };
        let policy = AgentPolicy {
            enabled: false,
            policy_version: 1,
            roots: vec![AgentWatchRoot::Downloads],
        };
        let mut runtime = AgentRuntime::new(
            requirement,
            policy,
            AgentLaunchCause::Manual,
            FakeWatcher::default(),
            8,
            1,
        );
        let attacker = AgentPeer {
            team_identifier: "ATTACKER".into(),
            ..peer(9)
        };
        let mut transport = FakeTransport {
            inbound: VecDeque::from([(
                attacker,
                request(20, 20, AgentCommand::Start { policy_version: 2 }),
            )]),
            outbound: Vec::new(),
        };

        assert_eq!(
            runtime.serve_next(&mut transport, NOW_MS),
            Err(AgentReject::Peer)
        );
        assert!(transport.outbound.is_empty());
        assert!(runtime.watcher().watched_roots.is_empty());
    }

    #[test]
    fn macos_adapter_uses_shared_authenticated_xpc_and_has_no_fail_closed_stub() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let agent = std::fs::read_to_string(root.join("src/protection/realtime/agent.rs")).unwrap();
        let helper = std::fs::read_to_string(root.join("src/speed/performance_helper.rs")).unwrap();

        let production = agent.split("#[cfg(test)]").next().unwrap();
        assert!(production.contains("run_authenticated_data_listener"));
        assert!(production.contains("xpc_peer.audit_token"));
        assert!(production.contains(".serve_next("));
        assert!(production.contains("KeychainAgentPolicyStore::new"));
        assert!(production.contains("AgentRuntime::restore"));
        assert!(!production.contains("let policy = AgentPolicy {\n            enabled: false"));
        assert!(!production.contains("Fail closed until the authenticated listener"));
        assert!(helper.contains("pub(crate) fn run_authenticated_data_listener"));
        assert!(helper.contains("xpc_connection_get_audit_token"));
    }

    #[derive(Debug)]
    struct FakeRoundTrip {
        response: Result<Vec<u8>, AgentTransportFailure>,
        captured_request: Vec<u8>,
    }

    impl AgentWireTransport for FakeRoundTrip {
        fn round_trip(&mut self, request: &[u8]) -> Result<Vec<u8>, AgentTransportFailure> {
            self.captured_request = request.to_vec();
            self.response.clone()
        }
    }

    fn response_for(
        nonce_byte: u8,
        correlation_byte: u8,
        status: AgentLifecycleStatus,
        terminal: AgentTerminal,
    ) -> Vec<u8> {
        serde_json::to_vec(&AgentResponse {
            protocol_version: AGENT_PROTOCOL_VERSION,
            nonce: [nonce_byte; 24],
            correlation_id: [correlation_byte; 16],
            status,
            terminal,
            recovery: None,
            queued_events: 0,
            dropped_events: 0,
            reason: AgentResponseReason::NoIssue,
            event_page: None,
            cleared_events: 0,
            counters: AgentCounters::default(),
        })
        .unwrap()
    }

    #[test]
    fn client_separates_transport_from_agent_terminal_and_requires_fresh_running_heartbeat() {
        let transport = FakeRoundTrip {
            response: Ok(response_for(
                31,
                41,
                AgentLifecycleStatus::Running,
                AgentTerminal::Completed,
            )),
            captured_request: Vec::new(),
        };
        let mut client = AgentClient::new(transport, 5_000);

        let started = client
            .command_with_tokens(
                AgentCommand::Start { policy_version: 8 },
                NOW_MS,
                [31; 24],
                [41; 16],
            )
            .unwrap();
        assert_eq!(started.terminal, AgentTerminal::Completed);
        assert!(client.is_running_at(NOW_MS + 4_999));
        assert!(!client.is_running_at(NOW_MS + 5_001));

        client.transport_mut().response = Err(AgentTransportFailure::Unavailable);
        assert_eq!(
            client.command_with_tokens(AgentCommand::Status, NOW_MS + 6_000, [32; 24], [42; 16],),
            Err(AgentClientError::Transport(
                AgentTransportFailure::Unavailable
            ))
        );

        client.transport_mut().response = Ok(response_for(
            33,
            43,
            AgentLifecycleStatus::DegradedPermission,
            AgentTerminal::Partial,
        ));
        assert_eq!(
            client.command_with_tokens(AgentCommand::Status, NOW_MS + 7_000, [33; 24], [43; 16],),
            Err(AgentClientError::Agent(AgentTerminal::Partial))
        );
    }

    #[test]
    fn validated_status_exchange_preserves_degraded_response_body() {
        let transport = FakeRoundTrip {
            response: Ok(response_for(
                90,
                91,
                AgentLifecycleStatus::DegradedPermission,
                AgentTerminal::Partial,
            )),
            captured_request: Vec::new(),
        };
        let mut client = AgentClient::new(transport, 5_000);
        let response = client
            .exchange_with_tokens(AgentCommand::Status, NOW_MS, [90; 24], [91; 16])
            .unwrap();
        assert_eq!(response.status, AgentLifecycleStatus::DegradedPermission);
        assert_eq!(response.terminal, AgentTerminal::Partial);
        assert!(!client.is_running_at(NOW_MS));
    }

    #[test]
    fn client_suppresses_stale_token_response_and_wire_request_has_no_path_or_raw_payload() {
        let transport = FakeRoundTrip {
            response: Ok(response_for(
                50,
                99,
                AgentLifecycleStatus::Running,
                AgentTerminal::Completed,
            )),
            captured_request: Vec::new(),
        };
        let mut client = AgentClient::new(transport, 5_000);

        assert_eq!(
            client.command_with_tokens(AgentCommand::Status, NOW_MS, [50; 24], [51; 16],),
            Err(AgentClientError::StaleResponse)
        );
        assert!(!client.is_running_at(NOW_MS));

        let wire = String::from_utf8(client.transport().captured_request.clone()).unwrap();
        assert!(!wire.contains("/Users/"));
        assert!(!wire.contains("path"));
        assert!(!wire.contains("payload"));
        assert!(wire.contains("protocol_version"));
        assert!(wire.contains("correlation_id"));
    }

    #[test]
    fn ffi_realtime_calls_persistent_agent_instead_of_ui_local_watcher() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let engine = std::fs::read_to_string(root.join("src/ffi/engine.rs")).unwrap();
        let start = engine.find("pub fn start_realtime_protection").unwrap();
        let end = engine[start..]
            .find("// ─────────────────────────────────────────\n    // App Updater")
            .map(|offset| start + offset)
            .unwrap_or(engine.len());
        let realtime_api = &engine[start..end];

        assert!(engine.contains("PersistentAgentClient"));
        assert!(realtime_api.contains("AgentCommand::Start"));
        assert!(realtime_api.contains("AgentCommand::Stop"));
        assert!(realtime_api.contains("AgentCommand::Status"));
        assert!(!realtime_api.contains("RealtimeProtection::new"));
    }
}
