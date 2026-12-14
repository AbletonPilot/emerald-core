//! **Signed malware-rule feed** — install EdDSA-signed YARA rule bundles that
//! extend/replace the built-in detection set, with the signature verified
//! *every time* the rules are loaded.
//!
//! ## Security model
//!
//! A rule update is a `feed.json` manifest (schema + version + the YARA source)
//! plus a detached Ed25519 signature over the **exact manifest bytes**. The app
//! ships the feed signing key's *public* half ([`FEED_PUBLIC_KEY_B64`]); only
//! the operator holds the private half. Installation refuses any bundle that:
//!
//! 1. exceeds [`MAX_BUNDLE_BYTES`] (bounds a memory / compile-bomb DoS),
//! 2. fails signature verification against the embedded public key,
//! 3. is the wrong schema version, or
//! 4. does not compile as valid YARA, **or compiles to zero rules** — either
//!    would silently disable the YARA detection channel, so both are rejected.
//!    As defense in depth, the load path also falls back to the built-in rules
//!    if an installed bundle ever yields zero usable rules.
//!
//! Crucially, [`RuleFeed::active_source`] **re-verifies the signature on every
//! load** — a cached `feed.json` tampered with on disk is rejected and the app
//! falls back to the built-in rules. Authenticity is never inferred from "it's
//! already in our data directory".
//!
//! ## Scope
//!
//! This is the local, security-critical core: bundle format, verification,
//! validation, atomic install, verify-on-load, and the engine merge. Fetching
//! bundles over the network, hosting an update feed, and generating the
//! production signing key are operational steps layered on top — until the real
//! [`FEED_PUBLIC_KEY_B64`] is configured the feature is safely inert (every
//! install is rejected; scanning uses the built-in rules).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{info, warn};

use crate::cleaner::Cleaner;
use crate::protection::yara_engine::{YaraEngine, DEFAULT_RULE_COUNT, DEFAULT_RULE_SOURCE};
use crate::updater::sparkle_verify::verify_ed_signature;

/// Schema version this build understands. A bundle with a different version is
/// rejected rather than misinterpreted.
pub const FEED_SCHEMA_VERSION: u32 = 1;

/// Base64 Ed25519 **public** key the feed is verified against. Empty by default:
/// production must replace this with the public half of the operator's feed
/// signing key. While empty, every install is rejected (safe — no unverified
/// rules can ever load).
pub const FEED_PUBLIC_KEY_B64: &str = match option_env!("EMERALD_MALWARE_FEED_PUBLIC_KEY_B64") {
    Some(value) => value,
    None => "",
};

/// Feed timestamps beyond this clock skew are rejected even when signed.
pub const MAX_FUTURE_SKEW_SECS: u64 = 60 * 60;

/// Hard upper bound on a rule-bundle manifest. YARA rule text is small (KBs);
/// anything larger is rejected before it is read into memory or handed to the
/// compiler, bounding a memory-exhaustion / compile-bomb denial of service.
pub const MAX_BUNDLE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_GENERATION_ENVELOPE_BYTES: u64 = MAX_BUNDLE_BYTES.div_ceil(3) * 4 + 16 * 1024;

/// A signed rule bundle's payload (the bytes that are signed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleBundle {
    /// Must equal [`FEED_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Monotonic feed version; the UI shows it and a fetcher compares it.
    pub bundle_version: u32,
    /// Seconds since the Unix epoch when the operator built the bundle.
    pub created_unix: u64,
    /// Hard definition expiry. Expired feeds remain visible as stale truth but
    /// are never used for detection.
    #[serde(default)]
    pub expires_unix: u64,
    /// Authenticated emergency switch carried inside the signed manifest.
    #[serde(default)]
    pub emergency_disabled: bool,
    /// The YARA rule source text.
    pub rules: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FeedFreshness {
    Builtin,
    Fresh,
    Stale,
}

/// Safe, persisted truth about the most recent feed-update attempt. This enum
/// deliberately carries no URL, transport error, token, or response body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedConnectivity {
    NotChecked,
    Online,
    Offline,
    Rejected,
}

/// Closed identity for the ruleset currently used by malware detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedSource {
    Builtin,
    Feed,
}

impl std::fmt::Display for FeedSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Builtin => "builtin",
            Self::Feed => "feed",
        })
    }
}

/// Which rule set is currently active and a few stats for the UI/CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleFeedStatus {
    pub source: FeedSource,
    /// The installed bundle version, when a verified feed is active.
    pub bundle_version: Option<u32>,
    /// When the active feed bundle was built (Unix seconds).
    pub created_unix: Option<u64>,
    /// Number of compiled YARA rules currently active.
    pub rule_count: u64,
    pub freshness: FeedFreshness,
    pub emergency_disabled: bool,
    pub connectivity: FeedConnectivity,
}

const FEED_CHECKPOINT_SCHEMA_VERSION: u32 = 1;
const FEED_GENERATION_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeedCheckpointStoreError {
    Corrupt,
    Denied,
    Unavailable,
}

pub(crate) trait FeedCheckpointStore: std::fmt::Debug + Send + Sync {
    fn load(&self) -> std::result::Result<Option<Vec<u8>>, FeedCheckpointStoreError>;
    fn save(&self, bytes: &[u8]) -> std::result::Result<(), FeedCheckpointStoreError>;
}

#[cfg(target_os = "macos")]
const FEED_CHECKPOINT_KEYCHAIN_SERVICE: &str = "com.emeraldcore.malware-feed-checkpoint";
#[cfg(target_os = "macos")]
const FEED_CHECKPOINT_KEYCHAIN_ACCOUNT: &str = "monotonic-generation-v1";

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeychainFeedCheckpointStore;

#[cfg(target_os = "macos")]
impl KeychainFeedCheckpointStore {
    pub(crate) fn new() -> Self {
        Self
    }

    fn service(&self) -> &'static str {
        FEED_CHECKPOINT_KEYCHAIN_SERVICE
    }

    fn account(&self) -> &'static str {
        FEED_CHECKPOINT_KEYCHAIN_ACCOUNT
    }

    fn map_status(status: i32) -> FeedCheckpointStoreError {
        use security_framework_sys::base::errSecAuthFailed as ERR_SEC_AUTH_FAILED;

        const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25_308;
        const ERR_SEC_MISSING_ENTITLEMENT: i32 = -34_018;
        if matches!(
            status,
            ERR_SEC_AUTH_FAILED | ERR_SEC_INTERACTION_NOT_ALLOWED | ERR_SEC_MISSING_ENTITLEMENT
        ) {
            FeedCheckpointStoreError::Denied
        } else {
            FeedCheckpointStoreError::Unavailable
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
            kSecAttrAccount, kSecAttrService, kSecClass, kSecClassGenericPassword,
            kSecUseDataProtectionKeychain, kSecValueData,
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
impl FeedCheckpointStore for KeychainFeedCheckpointStore {
    fn load(&self) -> std::result::Result<Option<Vec<u8>>, FeedCheckpointStoreError> {
        use security_framework::item::{ItemClass, ItemSearchOptions, SearchResult};
        use security_framework_sys::base::errSecItemNotFound;

        let result = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(self.service())
            .account(self.account())
            .load_data(true)
            .limit(2)
            .search();
        match result {
            Ok(mut results) if results.len() == 1 => match results.pop() {
                Some(SearchResult::Data(bytes)) => Ok(Some(bytes)),
                _ => Err(FeedCheckpointStoreError::Corrupt),
            },
            Ok(_) => Err(FeedCheckpointStoreError::Corrupt),
            Err(error) if error.code() == errSecItemNotFound => Ok(None),
            Err(error) => Err(Self::map_status(error.code())),
        }
    }

    fn save(&self, bytes: &[u8]) -> std::result::Result<(), FeedCheckpointStoreError> {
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

#[derive(Debug, Default)]
struct VolatileFeedCheckpointStore {
    bytes: Mutex<Option<Vec<u8>>>,
}

impl FeedCheckpointStore for VolatileFeedCheckpointStore {
    fn load(&self) -> std::result::Result<Option<Vec<u8>>, FeedCheckpointStoreError> {
        self.bytes
            .lock()
            .map(|bytes| bytes.clone())
            .map_err(|_| FeedCheckpointStoreError::Unavailable)
    }

    fn save(&self, bytes: &[u8]) -> std::result::Result<(), FeedCheckpointStoreError> {
        *self
            .bytes
            .lock()
            .map_err(|_| FeedCheckpointStoreError::Unavailable)? = Some(bytes.to_vec());
        Ok(())
    }
}

#[derive(Debug, Default)]
struct UnavailableFeedCheckpointStore;

impl FeedCheckpointStore for UnavailableFeedCheckpointStore {
    fn load(&self) -> std::result::Result<Option<Vec<u8>>, FeedCheckpointStoreError> {
        Err(FeedCheckpointStoreError::Unavailable)
    }

    fn save(&self, _bytes: &[u8]) -> std::result::Result<(), FeedCheckpointStoreError> {
        Err(FeedCheckpointStoreError::Unavailable)
    }
}

fn production_feed_checkpoint_store() -> Arc<dyn FeedCheckpointStore> {
    #[cfg(target_os = "macos")]
    {
        // The default application Keychain access group follows the signed app
        // automatically. An explicit shared access group would require an
        // unnecessary entitlement and used to couple this data-only feed to
        // the Direct Distribution privileged-helper module.
        return Arc::new(KeychainFeedCheckpointStore::new());
    }
    #[allow(unreachable_code)]
    Arc::new(UnavailableFeedCheckpointStore)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FeedCheckpoint {
    schema_version: u32,
    high_water: u32,
    manifest_sha256: [u8; 32],
    active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FeedGenerationEnvelope {
    schema_version: u32,
    bundle_version: u32,
    manifest_sha256: [u8; 32],
    manifest_b64: String,
    signature_b64: String,
}

#[derive(Debug)]
struct FeedFileLock(File);

impl Drop for FeedFileLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.0.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

use std::os::fd::AsRawFd;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedInstallMode {
    Normal,
    #[cfg(test)]
    FailAfterCheckpoint,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedInstallFault {
    AfterCheckpoint,
}

/// Manages the on-disk signed rule feed.
#[derive(Debug, Clone)]
pub struct RuleFeed {
    dir: PathBuf,
    public_key_b64: String,
    checkpoint_store: Arc<dyn FeedCheckpointStore>,
    process_lock: Arc<Mutex<()>>,
}

impl Default for RuleFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl RuleFeed {
    /// Production feed rooted at the app data directory, verified against the
    /// embedded [`FEED_PUBLIC_KEY_B64`].
    #[must_use]
    pub fn new() -> Self {
        let dir = crate::config::Config::data_dir()
            .map(|d| d.join("rules"))
            .unwrap_or_else(|_| PathBuf::from("/tmp/emerald-rules"));
        Self {
            dir,
            public_key_b64: FEED_PUBLIC_KEY_B64.to_string(),
            checkpoint_store: production_feed_checkpoint_store(),
            process_lock: Arc::new(Mutex::new(())),
        }
    }

    /// Construct against a caller-supplied directory and public key (tests).
    #[must_use]
    pub fn with_dir_and_key(dir: PathBuf, public_key_b64: impl Into<String>) -> Self {
        Self::with_dir_key_and_checkpoint_store(
            dir,
            public_key_b64,
            Arc::new(VolatileFeedCheckpointStore::default()),
        )
    }

    #[must_use]
    pub(crate) fn with_dir_key_and_checkpoint_store(
        dir: PathBuf,
        public_key_b64: impl Into<String>,
        checkpoint_store: Arc<dyn FeedCheckpointStore>,
    ) -> Self {
        Self {
            dir,
            public_key_b64: public_key_b64.into(),
            checkpoint_store,
            process_lock: Arc::new(Mutex::new(())),
        }
    }

    fn generation_path(&self) -> PathBuf {
        self.dir.join("feed-generation-v1.json")
    }

    fn connectivity_path(&self) -> PathBuf {
        self.dir.join("feed.connectivity")
    }

    fn connectivity(&self) -> FeedConnectivity {
        std::fs::read(self.connectivity_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or(FeedConnectivity::NotChecked)
    }

    /// Persist only a typed connectivity outcome. Raw transport diagnostics
    /// remain local to the caller and never enter status storage or FFI.
    pub(crate) fn record_connectivity(&self, connectivity: FeedConnectivity) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join("feed.connectivity.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&connectivity)?)?;
        Cleaner::new().replace_internal_state(&tmp, &self.connectivity_path())?;
        Ok(())
    }

    fn exclusive_lock(&self) -> Result<(std::sync::MutexGuard<'_, ()>, FeedFileLock)> {
        let process = self
            .process_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("feed lock unavailable"))?;
        std::fs::create_dir_all(&self.dir).context("feed state unavailable")?;
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.dir.join("feed.lock"))
            .context("feed lock unavailable")?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            bail!("feed lock unavailable");
        }
        Ok((process, FeedFileLock(file)))
    }

    fn load_checkpoint(&self) -> Result<Option<FeedCheckpoint>> {
        let bytes = self
            .checkpoint_store
            .load()
            .map_err(|_| anyhow::anyhow!("feed checkpoint unavailable"))?;
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        let checkpoint: FeedCheckpoint = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("feed checkpoint corrupt"))?;
        if checkpoint.schema_version != FEED_CHECKPOINT_SCHEMA_VERSION || checkpoint.high_water == 0
        {
            bail!("feed checkpoint corrupt");
        }
        Ok(Some(checkpoint))
    }

    fn save_checkpoint(&self, checkpoint: &FeedCheckpoint) -> Result<()> {
        let bytes = serde_json::to_vec(checkpoint)
            .map_err(|_| anyhow::anyhow!("feed checkpoint corrupt"))?;
        self.checkpoint_store
            .save(&bytes)
            .map_err(|_| anyhow::anyhow!("feed checkpoint unavailable"))
    }

    fn load_generation(&self, checkpoint: &FeedCheckpoint) -> Result<RuleBundle> {
        let bytes = std::fs::read(self.generation_path())
            .map_err(|_| anyhow::anyhow!("feed generation unavailable"))?;
        if bytes.len() as u64 > MAX_GENERATION_ENVELOPE_BYTES {
            bail!("feed generation unavailable");
        }
        let envelope: FeedGenerationEnvelope = serde_json::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("feed generation rejected"))?;
        if envelope.schema_version != FEED_GENERATION_SCHEMA_VERSION
            || envelope.bundle_version != checkpoint.high_water
            || envelope.manifest_sha256 != checkpoint.manifest_sha256
        {
            bail!("feed generation rejected");
        }
        let manifest = STANDARD
            .decode(envelope.manifest_b64)
            .map_err(|_| anyhow::anyhow!("feed generation rejected"))?;
        if manifest.len() as u64 > MAX_BUNDLE_BYTES
            || Sha256::digest(&manifest).as_slice() != envelope.manifest_sha256
        {
            bail!("feed generation rejected");
        }
        verify_ed_signature(
            &manifest,
            &self.public_key_b64,
            envelope.signature_b64.trim(),
        )
        .map_err(|_| anyhow::anyhow!("feed generation rejected"))?;
        let bundle: RuleBundle = serde_json::from_slice(&manifest)
            .map_err(|_| anyhow::anyhow!("feed generation rejected"))?;
        if bundle.schema_version != FEED_SCHEMA_VERSION
            || bundle.bundle_version != checkpoint.high_water
        {
            bail!("feed generation rejected");
        }
        Ok(bundle)
    }

    fn publish_generation(&self, envelope: &FeedGenerationEnvelope) -> Result<()> {
        let bytes = serde_json::to_vec(envelope)
            .map_err(|_| anyhow::anyhow!("feed generation unavailable"))?;
        let tmp = self.dir.join("feed-generation-v1.json.tmp");
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
            .context("feed generation unavailable")?;
        file.write_all(&bytes)
            .context("feed generation unavailable")?;
        file.sync_all().context("feed generation unavailable")?;
        Cleaner::new()
            .replace_internal_state(&tmp, &self.generation_path())
            .context("feed generation unavailable")?;
        File::open(&self.dir)
            .and_then(|dir| dir.sync_all())
            .context("feed generation unavailable")?;
        Ok(())
    }

    /// Verify, validate, and install a signed bundle.
    ///
    /// `manifest_bytes` are the exact bytes that were signed; `signature_b64` is
    /// the detached Ed25519 signature. On success the bundle is persisted
    /// atomically (bytes stored verbatim so they keep matching the signature)
    /// and becomes active. Any failure leaves the previous state untouched.
    pub fn install(&self, manifest_bytes: &[u8], signature_b64: &str) -> Result<RuleBundle> {
        self.install_at(manifest_bytes, signature_b64, unix_now())
    }

    /// Clock-injected install core for deterministic freshness tests.
    pub fn install_at(
        &self,
        manifest_bytes: &[u8],
        signature_b64: &str,
        now_unix: u64,
    ) -> Result<RuleBundle> {
        self.install_at_inner(
            manifest_bytes,
            signature_b64,
            now_unix,
            FeedInstallMode::Normal,
        )
    }

    #[cfg(test)]
    fn install_at_with_fault(
        &self,
        manifest_bytes: &[u8],
        signature_b64: &str,
        now_unix: u64,
        fault: FeedInstallFault,
    ) -> Result<RuleBundle> {
        let mode = match fault {
            FeedInstallFault::AfterCheckpoint => FeedInstallMode::FailAfterCheckpoint,
        };
        self.install_at_inner(manifest_bytes, signature_b64, now_unix, mode)
    }

    fn install_at_inner(
        &self,
        manifest_bytes: &[u8],
        signature_b64: &str,
        now_unix: u64,
        mode: FeedInstallMode,
    ) -> Result<RuleBundle> {
        // 0. Size — bound DoS before any parsing/compilation. (FFI/CLI also cap
        //    the file before reading; this guards every other caller too.)
        if manifest_bytes.len() as u64 > MAX_BUNDLE_BYTES {
            bail!(
                "rule bundle is too large ({} bytes, max {})",
                manifest_bytes.len(),
                MAX_BUNDLE_BYTES
            );
        }

        // 1. Authenticity — reject anything not signed by the feed key.
        verify_ed_signature(manifest_bytes, &self.public_key_b64, signature_b64)
            .map_err(|e| anyhow::anyhow!("rule bundle signature rejected: {e}"))?;

        // 2. Shape — parse and check the schema version.
        let bundle: RuleBundle =
            serde_json::from_slice(manifest_bytes).context("rule bundle is not valid JSON")?;
        if bundle.schema_version != FEED_SCHEMA_VERSION {
            bail!(
                "unsupported rule bundle schema {} (expected {})",
                bundle.schema_version,
                FEED_SCHEMA_VERSION
            );
        }
        if bundle.created_unix > now_unix.saturating_add(MAX_FUTURE_SKEW_SECS) {
            bail!("rule bundle creation time is too far in the future");
        }
        if bundle.expires_unix <= bundle.created_unix {
            bail!("rule bundle expiry must be after its creation time");
        }
        // 3. Validity — a signed bundle that does not compile, or that compiles
        //    to ZERO rules, must never be stored: either would silently disable
        //    the YARA detection channel while the UI reports "feed active".
        let engine = YaraEngine::from_source(&bundle.rules)
            .context("rule bundle failed to compile as YARA")?;
        if engine.rule_count() == 0 {
            bail!("rule bundle contains no rules; refusing to disable YARA scanning");
        }
        info!(
            "Installing rule feed v{} ({} rule(s))",
            bundle.bundle_version,
            engine.rule_count()
        );

        // 4. Serialize checkpoint and publication across both app and agent.
        //    The authenticated Keychain checkpoint advances first. A crash at
        //    that boundary can only be recovered by the exact same signed
        //    version+digest; a lower or different generation remains blocked.
        let (_process_lock, _file_lock) = self.exclusive_lock()?;
        let manifest_digest: [u8; 32] = Sha256::digest(manifest_bytes).into();
        let checkpoint = self.load_checkpoint()?;
        match checkpoint.as_ref() {
            None if self.generation_path().exists() => {
                bail!("feed checkpoint missing for retained generation");
            }
            None => {}
            Some(checkpoint) if bundle.bundle_version < checkpoint.high_water => {
                bail!(
                    "rule bundle rollback rejected: version {} is older than checkpoint {}",
                    bundle.bundle_version,
                    checkpoint.high_water
                );
            }
            Some(checkpoint) if bundle.bundle_version == checkpoint.high_water => {
                let recoverable = checkpoint.active
                    && checkpoint.manifest_sha256 == manifest_digest
                    && self.load_generation(checkpoint).is_err();
                if !recoverable {
                    bail!(
                        "rule bundle rollback rejected: version {} is not newer than checkpoint {}",
                        bundle.bundle_version,
                        checkpoint.high_water
                    );
                }
            }
            Some(_) => {}
        }

        let checkpoint = FeedCheckpoint {
            schema_version: FEED_CHECKPOINT_SCHEMA_VERSION,
            high_water: bundle.bundle_version,
            manifest_sha256: manifest_digest,
            active: true,
        };
        self.save_checkpoint(&checkpoint)?;
        #[cfg(test)]
        if mode == FeedInstallMode::FailAfterCheckpoint {
            bail!("feed generation publication fault");
        }
        #[cfg(not(test))]
        let _ = mode;
        self.publish_generation(&FeedGenerationEnvelope {
            schema_version: FEED_GENERATION_SCHEMA_VERSION,
            bundle_version: bundle.bundle_version,
            manifest_sha256: manifest_digest,
            manifest_b64: STANDARD.encode(manifest_bytes),
            signature_b64: signature_b64.trim().to_string(),
        })?;

        Ok(bundle)
    }

    /// The installed bundle, **only if** its on-disk bytes still verify against
    /// the feed key. Returns `None` when no bundle is installed, the files are
    /// unreadable, the signature no longer matches (tampered cache), or the JSON
    /// is malformed.
    #[must_use]
    pub fn installed_bundle(&self) -> Option<RuleBundle> {
        let Ok((_process_lock, _file_lock)) = self.exclusive_lock() else {
            warn!("Installed rule feed state is unavailable");
            return None;
        };
        let Ok(checkpoint) = self.load_checkpoint() else {
            warn!("Installed rule feed checkpoint was rejected");
            return None;
        };
        let Some(checkpoint) = checkpoint else {
            if self.generation_path().exists() {
                warn!("Installed rule feed checkpoint is missing");
            }
            return None;
        };
        if !checkpoint.active {
            return None;
        }
        self.load_generation(&checkpoint).map_or_else(
            |_| {
                warn!("Installed rule feed generation was rejected");
                None
            },
            Some,
        )
    }

    /// The YARA source the scanner should compile right now: the verified feed
    /// bundle when present and valid, otherwise the built-in default.
    #[must_use]
    pub fn active_source(&self) -> String {
        match self.installed_bundle() {
            Some(bundle) if !bundle.emergency_disabled && unix_now() <= bundle.expires_unix => {
                bundle.rules
            }
            None => DEFAULT_RULE_SOURCE.to_string(),
            Some(_) => DEFAULT_RULE_SOURCE.to_string(),
        }
    }

    /// Compile the active source into a ready-to-use engine, falling back to the
    /// built-in rules if a (somehow) bad feed source fails to compile.
    pub fn active_engine(
        &self,
    ) -> Result<YaraEngine, crate::protection::yara_engine::YaraEngineError> {
        match self.installed_bundle() {
            Some(bundle) if !bundle.emergency_disabled && unix_now() <= bundle.expires_unix => {
                match YaraEngine::from_source(&bundle.rules) {
                    // A feed must never reduce coverage to nothing: a source that
                    // fails to compile OR compiles to zero rules falls back to the
                    // built-in set rather than scanning with no rules.
                    Ok(engine) if engine.rule_count() > 0 => Ok(engine),
                    Ok(_) => {
                        warn!("Active rule feed has no rules, using built-in rules");
                        YaraEngine::default_bundled()
                    }
                    Err(e) => {
                        warn!("Active rule feed failed to compile, using built-in rules: {e}");
                        YaraEngine::default_bundled()
                    }
                }
            }
            None => YaraEngine::default_bundled(),
            Some(_) => YaraEngine::default_bundled(),
        }
    }

    /// Current feed status for the CLI / FFI.
    #[must_use]
    pub fn status(&self) -> RuleFeedStatus {
        self.status_at(unix_now())
    }

    #[must_use]
    pub fn status_at(&self, now_unix: u64) -> RuleFeedStatus {
        // A feed counts as active only if it compiles to at least one rule —
        // mirrors [`Self::active_engine`] so the UI never reports "feed active"
        // while the scanner is actually running the built-in rules.
        if let Some(bundle) = self.installed_bundle() {
            let freshness = if now_unix <= bundle.expires_unix {
                FeedFreshness::Fresh
            } else {
                FeedFreshness::Stale
            };
            if let Ok(engine) = YaraEngine::from_source(&bundle.rules) {
                if engine.rule_count() > 0
                    && freshness == FeedFreshness::Fresh
                    && !bundle.emergency_disabled
                {
                    return RuleFeedStatus {
                        source: FeedSource::Feed,
                        bundle_version: Some(bundle.bundle_version),
                        created_unix: Some(bundle.created_unix),
                        rule_count: engine.rule_count() as u64,
                        freshness,
                        emergency_disabled: false,
                        connectivity: self.connectivity(),
                    };
                }
            }
            return RuleFeedStatus {
                source: FeedSource::Builtin,
                bundle_version: Some(bundle.bundle_version),
                created_unix: Some(bundle.created_unix),
                rule_count: DEFAULT_RULE_COUNT,
                freshness,
                emergency_disabled: bundle.emergency_disabled,
                connectivity: self.connectivity(),
            };
        }
        RuleFeedStatus {
            source: FeedSource::Builtin,
            bundle_version: None,
            created_unix: None,
            rule_count: DEFAULT_RULE_COUNT,
            freshness: FeedFreshness::Builtin,
            emergency_disabled: false,
            connectivity: self.connectivity(),
        }
    }

    /// Remove any installed feed, reverting to the built-in rules. A missing
    /// feed is a no-op success.
    pub fn clear(&self) -> Result<()> {
        let (_process_lock, _file_lock) = self.exclusive_lock()?;
        let checkpoint = self.load_checkpoint()?;
        match checkpoint {
            Some(mut checkpoint) => {
                checkpoint.active = false;
                self.save_checkpoint(&checkpoint)?;
            }
            None if self.generation_path().exists() => {
                bail!("feed checkpoint missing for retained generation");
            }
            None => {}
        }
        Ok(())
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey};
    use std::process::Command;
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    #[derive(Debug, Clone, Copy)]
    enum TestCheckpointMode {
        Value,
        Missing,
        Corrupt,
        Denied,
    }

    #[derive(Debug, Default)]
    struct TestCheckpointStore {
        bytes: std::sync::Mutex<Option<Vec<u8>>>,
        mode: std::sync::Mutex<Option<TestCheckpointMode>>,
    }

    impl TestCheckpointStore {
        fn set_mode(&self, mode: TestCheckpointMode) {
            *self.mode.lock().unwrap() = Some(mode);
        }
    }

    impl FeedCheckpointStore for TestCheckpointStore {
        fn load(&self) -> std::result::Result<Option<Vec<u8>>, FeedCheckpointStoreError> {
            match self
                .mode
                .lock()
                .unwrap()
                .unwrap_or(TestCheckpointMode::Value)
            {
                TestCheckpointMode::Value => Ok(self.bytes.lock().unwrap().clone()),
                TestCheckpointMode::Missing => Ok(None),
                TestCheckpointMode::Corrupt => Err(FeedCheckpointStoreError::Corrupt),
                TestCheckpointMode::Denied => Err(FeedCheckpointStoreError::Denied),
            }
        }

        fn save(&self, bytes: &[u8]) -> std::result::Result<(), FeedCheckpointStoreError> {
            *self.bytes.lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
    }

    /// A minimal but valid YARA rule.
    const GOOD_RULES: &str =
        "rule test_marker { strings: $a = \"EMERALD_TEST_MARK\" condition: $a }";

    struct Keys {
        signing: SigningKey,
        public_b64: String,
    }

    fn keypair() -> Keys {
        // Deterministic key — tests don't need randomness.
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let public_b64 = STANDARD.encode(signing.verifying_key().as_bytes());
        Keys {
            signing,
            public_b64,
        }
    }

    #[test]
    fn status_is_safe_on_small_worker_stack() {
        const CHILD_ENV: &str = "EMERALD_RULE_FEED_SMALL_STACK_CHILD";
        const TEST_NAME: &str =
            "protection::rule_feed::tests::status_is_safe_on_small_worker_stack";

        if std::env::var_os(CHILD_ENV).is_some() {
            let status = std::thread::Builder::new()
                .name("malware-feed-status-small-stack".to_string())
                .stack_size(512 * 1024)
                .spawn(|| RuleFeed::new().status())
                .expect("small-stack worker should start")
                .join()
                .expect("feed status must not overflow or panic on a GCD-sized worker stack");
            assert!(
                status.rule_count >= 5,
                "built-in status should report the bundled definitions"
            );
            return;
        }

        let mut child = Command::new(std::env::current_exe().expect("test binary path"))
            .arg(TEST_NAME)
            .arg("--exact")
            .arg("--nocapture")
            .env(CHILD_ENV, "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("small-stack regression subprocess should launch");

        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().expect("query child status") {
                break status;
            }
            if Instant::now() >= deadline {
                child.kill().expect("terminate hung feed status subprocess");
                let output = child
                    .wait_with_output()
                    .expect("collect timed-out feed status subprocess");
                panic!(
                    "feed status exceeded 10 seconds on a 512 KiB worker stack\nstdout:\n{}\nstderr:\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            std::thread::sleep(Duration::from_millis(25));
        };

        let output = child
            .wait_with_output()
            .expect("collect feed status subprocess");

        assert!(
            status.success(),
            "feed status crashed or failed on a 512 KiB worker stack (status: {:?})\nstdout:\n{}\nstderr:\n{}",
            status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn make_bundle(version: u32, rules: &str) -> Vec<u8> {
        let bundle = RuleBundle {
            schema_version: FEED_SCHEMA_VERSION,
            bundle_version: version,
            created_unix: 1_700_000_000,
            expires_unix: u64::MAX,
            emergency_disabled: false,
            rules: rules.to_string(),
        };
        serde_json::to_vec(&bundle).unwrap()
    }

    fn make_bundle_state(
        version: u32,
        created_unix: u64,
        expires_unix: u64,
        emergency_disabled: bool,
    ) -> Vec<u8> {
        serde_json::to_vec(&RuleBundle {
            schema_version: FEED_SCHEMA_VERSION,
            bundle_version: version,
            created_unix,
            expires_unix,
            emergency_disabled,
            rules: GOOD_RULES.to_string(),
        })
        .unwrap()
    }

    fn sign(keys: &Keys, bytes: &[u8]) -> String {
        STANDARD.encode(keys.signing.sign(bytes).to_bytes())
    }

    fn feed(dir: &TempDir, keys: &Keys) -> RuleFeed {
        RuleFeed::with_dir_and_key(dir.path().to_path_buf(), keys.public_b64.clone())
    }

    fn feed_with_checkpoint(
        dir: &TempDir,
        keys: &Keys,
        checkpoint: std::sync::Arc<dyn FeedCheckpointStore>,
    ) -> RuleFeed {
        RuleFeed::with_dir_key_and_checkpoint_store(
            dir.path().to_path_buf(),
            keys.public_b64.clone(),
            checkpoint,
        )
    }

    fn force_generation(f: &RuleFeed, version: u32, manifest: &[u8], signature: &str) {
        let manifest_sha256: [u8; 32] = Sha256::digest(manifest).into();
        f.save_checkpoint(&FeedCheckpoint {
            schema_version: FEED_CHECKPOINT_SCHEMA_VERSION,
            high_water: version,
            manifest_sha256,
            active: true,
        })
        .unwrap();
        f.publish_generation(&FeedGenerationEnvelope {
            schema_version: FEED_GENERATION_SCHEMA_VERSION,
            bundle_version: version,
            manifest_sha256,
            manifest_b64: STANDARD.encode(manifest),
            signature_b64: signature.to_string(),
        })
        .unwrap();
    }

    #[test]
    fn missing_corrupt_or_denied_checkpoint_with_generation_fails_closed() {
        for mode in [
            TestCheckpointMode::Missing,
            TestCheckpointMode::Corrupt,
            TestCheckpointMode::Denied,
        ] {
            let tmp = TempDir::new().unwrap();
            let keys = keypair();
            let checkpoint = std::sync::Arc::new(TestCheckpointStore::default());
            let f = feed_with_checkpoint(&tmp, &keys, checkpoint.clone());
            let v5 = make_bundle(5, GOOD_RULES);
            f.install(&v5, &sign(&keys, &v5)).unwrap();

            checkpoint.set_mode(mode);
            assert!(f.installed_bundle().is_none());
            let v4 = make_bundle(4, GOOD_RULES);
            let error = f.install(&v4, &sign(&keys, &v4)).unwrap_err();
            assert!(
                error.to_string().contains("checkpoint"),
                "mode {mode:?}: {error}"
            );
        }
    }

    #[test]
    fn checkpoint_ahead_crash_recovers_only_exact_signed_generation() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let v8 = make_bundle(8, GOOD_RULES);
        let signature = sign(&keys, &v8);

        let error = f
            .install_at_with_fault(
                &v8,
                &signature,
                1_700_000_001,
                FeedInstallFault::AfterCheckpoint,
            )
            .unwrap_err();
        assert!(error.to_string().contains("generation"), "{error}");
        assert!(f.installed_bundle().is_none());

        let same_version_different = make_bundle(
            8,
            "rule other { strings: $a = \"DIFFERENT\" condition: $a }",
        );
        assert!(f
            .install(
                &same_version_different,
                &sign(&keys, &same_version_different)
            )
            .unwrap_err()
            .to_string()
            .contains("rollback"));
        let v7 = make_bundle(7, GOOD_RULES);
        assert!(f
            .install(&v7, &sign(&keys, &v7))
            .unwrap_err()
            .to_string()
            .contains("rollback"));

        f.install(&v8, &signature).unwrap();
        assert_eq!(f.installed_bundle().unwrap().bundle_version, 8);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keychain_checkpoint_uses_the_app_default_access_group() {
        let store = KeychainFeedCheckpointStore::new();
        assert_eq!(store.service(), "com.emeraldcore.malware-feed-checkpoint");
        assert_eq!(store.account(), "monotonic-generation-v1");
    }

    #[test]
    fn concurrent_v2_v3_installs_serialize_to_highest_generation() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let checkpoint = std::sync::Arc::new(TestCheckpointStore::default());
        let v2_feed = feed_with_checkpoint(&tmp, &keys, checkpoint.clone());
        let v3_feed = feed_with_checkpoint(&tmp, &keys, checkpoint.clone());
        let v2 = make_bundle(2, GOOD_RULES);
        let v3 = make_bundle(3, GOOD_RULES);
        let v2_sig = sign(&keys, &v2);
        let v3_sig = sign(&keys, &v3);

        let v2_thread = std::thread::spawn(move || v2_feed.install(&v2, &v2_sig));
        let v3_thread = std::thread::spawn(move || v3_feed.install(&v3, &v3_sig));
        let _ = v2_thread.join().unwrap();
        let _ = v3_thread.join().unwrap();

        let reader = feed_with_checkpoint(&tmp, &keys, checkpoint);
        assert_eq!(reader.installed_bundle().unwrap().bundle_version, 3);
    }

    #[test]
    fn install_valid_bundle_becomes_active() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let bytes = make_bundle(3, GOOD_RULES);

        let bundle = f.install(&bytes, &sign(&keys, &bytes)).unwrap();
        assert_eq!(bundle.bundle_version, 3);

        assert_eq!(
            f.active_source(),
            GOOD_RULES,
            "the feed source is now active"
        );
        let status = f.status();
        assert_eq!(status.source, FeedSource::Feed);
        assert_eq!(status.bundle_version, Some(3));
        assert!(status.rule_count >= 1);
    }

    #[test]
    fn status_source_is_a_closed_enum() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);

        assert_eq!(f.status().source, FeedSource::Builtin);

        let bytes = make_bundle(3, GOOD_RULES);
        f.install(&bytes, &sign(&keys, &bytes)).unwrap();
        assert_eq!(f.status().source, FeedSource::Feed);
    }

    #[test]
    fn install_rejects_bad_signature() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let bytes = make_bundle(1, GOOD_RULES);

        // Sign with a DIFFERENT key.
        let attacker = Keys {
            signing: SigningKey::from_bytes(&[9u8; 32]),
            public_b64: keys.public_b64.clone(),
        };
        let bad_sig = sign(&attacker, &bytes);

        assert!(f.install(&bytes, &bad_sig).is_err());
        assert!(f.installed_bundle().is_none());
        assert_eq!(f.active_source(), DEFAULT_RULE_SOURCE, "stays on built-in");
    }

    #[test]
    fn install_rejects_uncompilable_yara() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        // Correctly signed, but the YARA source is garbage.
        let bytes = make_bundle(1, "this is not valid yara {{{");
        let sig = sign(&keys, &bytes);

        let err = f.install(&bytes, &sig).unwrap_err();
        assert!(err.to_string().contains("compile"), "got: {err}");
        assert!(f.installed_bundle().is_none());
    }

    #[test]
    fn install_rejects_empty_rule_bundle() {
        // A correctly-signed bundle whose source compiles to ZERO rules must be
        // refused — otherwise an empty feed would silently disable YARA scanning.
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let bytes = make_bundle(1, "");
        let err = f.install(&bytes, &sign(&keys, &bytes)).unwrap_err();
        assert!(err.to_string().contains("no rules"), "got: {err}");
        assert!(f.installed_bundle().is_none());
    }

    #[test]
    fn install_rejects_oversize_bundle() {
        // Too-large input is rejected before any parse/compile, bounding DoS.
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let huge = vec![b'x'; (MAX_BUNDLE_BYTES + 1) as usize];
        let err = f.install(&huge, &sign(&keys, &huge)).unwrap_err();
        assert!(err.to_string().contains("too large"), "got: {err}");
    }

    #[test]
    fn load_falls_back_when_cached_feed_has_zero_rules() {
        // Defense in depth: even if a zero-rule bundle reached disk (e.g. an
        // older build before the install guard), the scanner must fall back to
        // the built-in rules rather than run with no rules.
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let bytes = make_bundle(5, ""); // 0 rules, validly signed
        force_generation(&f, 5, &bytes, &sign(&keys, &bytes));

        // The bundle itself verifies (signature is valid)...
        assert!(f.installed_bundle().is_some());
        // ...but the engine and status both fall back to built-in.
        let engine = f.active_engine().unwrap();
        assert!(
            engine.rule_count() > 0,
            "must run the built-in rules, not zero"
        );
        assert_eq!(f.status().source, FeedSource::Builtin);
    }

    #[test]
    fn install_rejects_wrong_schema() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let manifest = serde_json::json!({
            "schema_version": 999,
            "bundle_version": 1,
            "created_unix": 1_700_000_000u64,
            "rules": GOOD_RULES,
        });
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let sig = sign(&keys, &bytes);

        assert!(f
            .install(&bytes, &sig)
            .unwrap_err()
            .to_string()
            .contains("schema"));
    }

    #[test]
    fn verify_on_load_rejects_tampered_cache() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let bytes = make_bundle(2, GOOD_RULES);
        f.install(&bytes, &sign(&keys, &bytes)).unwrap();
        assert!(f.installed_bundle().is_some());

        // Tamper with the cached manifest after install — the signature no
        // longer matches, so it must be rejected on the next load.
        let tampered = make_bundle(2, "rule evil { condition: true }");
        std::fs::write(f.generation_path(), &tampered).unwrap();

        assert!(
            f.installed_bundle().is_none(),
            "a tampered cache must not be trusted"
        );
        assert_eq!(
            f.active_source(),
            DEFAULT_RULE_SOURCE,
            "falls back to built-in"
        );
    }

    #[test]
    fn clear_reverts_to_builtin() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let bytes = make_bundle(1, GOOD_RULES);
        f.install(&bytes, &sign(&keys, &bytes)).unwrap();
        assert_eq!(f.status().source, FeedSource::Feed);

        f.clear().unwrap();
        assert_eq!(f.status().source, FeedSource::Builtin);
        assert!(f.installed_bundle().is_none());
        f.clear().unwrap(); // idempotent
    }

    #[test]
    fn empty_public_key_rejects_everything() {
        // The production default (empty key) must refuse to install anything.
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = RuleFeed::with_dir_and_key(tmp.path().to_path_buf(), "");
        let bytes = make_bundle(1, GOOD_RULES);
        assert!(f.install(&bytes, &sign(&keys, &bytes)).is_err());
    }

    #[test]
    fn rollback_is_rejected_and_high_water_survives_clear() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let v5 = make_bundle(5, GOOD_RULES);
        f.install(&v5, &sign(&keys, &v5)).unwrap();

        let v4 = make_bundle(4, GOOD_RULES);
        let error = f.install(&v4, &sign(&keys, &v4)).unwrap_err();
        assert!(error.to_string().contains("rollback"), "got: {error}");

        f.clear().unwrap();
        let error = f.install(&v4, &sign(&keys, &v4)).unwrap_err();
        assert!(error.to_string().contains("rollback"), "got: {error}");
    }

    #[test]
    fn status_reports_fresh_stale_and_future_feed_truth() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let bytes = make_bundle_state(1, 1_000, 2_000, false);
        f.install_at(&bytes, &sign(&keys, &bytes), 1_100).unwrap();

        assert_eq!(f.status_at(1_100).freshness, FeedFreshness::Fresh);
        assert_eq!(f.status_at(2_001).freshness, FeedFreshness::Stale);
        assert_eq!(f.status_at(2_001).source, FeedSource::Builtin);

        let future = make_bundle_state(2, 10_000, 20_000, false);
        let error = f
            .install_at(&future, &sign(&keys, &future), 1_100)
            .unwrap_err();
        assert!(error.to_string().contains("future"), "got: {error}");
    }

    #[test]
    fn signed_emergency_disable_falls_back_and_cannot_be_rolled_back() {
        let tmp = TempDir::new().unwrap();
        let keys = keypair();
        let f = feed(&tmp, &keys);
        let disabled = make_bundle_state(7, 1_000, 2_000, true);
        f.install_at(&disabled, &sign(&keys, &disabled), 1_100)
            .unwrap();

        let status = f.status_at(1_100);
        assert!(status.emergency_disabled);
        assert_eq!(status.source, FeedSource::Builtin);

        let old_enabled = make_bundle_state(6, 1_000, 2_000, false);
        let error = f
            .install_at(&old_enabled, &sign(&keys, &old_enabled), 1_100)
            .unwrap_err();
        assert!(error.to_string().contains("rollback"), "got: {error}");
    }
}
#[test]
fn generation_envelope_limit_accounts_for_base64_expansion() {
    let encoded_manifest_bound = MAX_BUNDLE_BYTES.div_ceil(3) * 4;
    assert!(
        MAX_GENERATION_ENVELOPE_BYTES >= encoded_manifest_bound + 16 * 1024,
        "the envelope reader must admit a maximum-size signed manifest"
    );
}
