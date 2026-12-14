//! Network fetch for the signed YARA rule feed.
//!
//! This is the transport that brings a fresh rule bundle down from the vendor
//! CDN. It deliberately carries **no trust of its own**: the bytes it pulls go
//! straight through [`RuleFeed::install`](super::rule_feed::RuleFeed::install),
//! whose Ed25519 signature check (against the embedded feed key) is the only
//! thing that decides whether a bundle is accepted. A hostile server, a
//! man-in-the-middle, or a corrupted CDN object therefore cannot install
//! anything — a forged or tampered bundle fails verification and is dropped.
//!
//! Hardening on top of that trust anchor:
//! - **HTTPS only** — `http://` (and an unconfigured empty URL) are refused
//!   before any request, so there is no silent plaintext / downgrade path.
//! - **Hard length caps** — the manifest is capped at
//!   [`MAX_BUNDLE_BYTES`](super::rule_feed::MAX_BUNDLE_BYTES) and the detached
//!   signature at [`MAX_SIGNATURE_BYTES`]; the stream is read one byte past the
//!   cap so a truthful `Content-Length` is never trusted.
//! - **Request timeout** — a stalled CDN cannot hang the caller indefinitely.
//!
//! The transport is split into a pure [`read_capped`] primitive plus a
//! [`FeedFetcher`] trait so the whole update flow is unit-testable without a
//! network.

use std::io::Read;
use std::time::Duration;

use thiserror::Error;
use tracing::{info, warn};

use super::rule_feed::{FeedConnectivity, RuleBundle, RuleFeed, MAX_BUNDLE_BYTES};

/// Default feed endpoints. Production wires the vendor CDN here; an empty value
/// means "not configured" and [`update_feed`] refuses — the same fail-closed
/// posture as the empty signing key. URLs must be HTTPS.
pub const DEFAULT_FEED_MANIFEST_URL: &str = "";
pub const DEFAULT_FEED_SIGNATURE_URL: &str = "";

/// Cap for the detached signature download. A base64 Ed25519 signature is ~88
/// bytes; 1 KiB is generous while still bounding a malicious response.
pub const MAX_SIGNATURE_BYTES: u64 = 1024;

/// Overall per-request timeout.
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Errors from the feed network path.
#[derive(Debug, Error)]
pub enum FeedFetchError {
    /// The feed URL is empty (not configured for this build).
    #[error("feed URL is not configured")]
    NotConfigured,
    /// The URL is not `https://`.
    #[error("feed URL must use https: {0}")]
    InsecureUrl(String),
    /// HTTP responded with a non-2xx status.
    #[error("HTTP {status} from {url}")]
    HttpStatus { url: String, status: u16 },
    /// Transport failure (DNS, TLS, reset, timeout).
    #[error("network error: {0}")]
    Network(String),
    /// Response exceeded the byte cap.
    #[error("payload exceeds {cap}-byte cap")]
    TooLarge { cap: u64 },
    /// I/O error while reading the response body.
    #[error("read error: {0}")]
    Io(String),
    /// The fetched bundle was rejected by the verify-on-install gate.
    #[error("rule bundle rejected: {0}")]
    Rejected(String),
}

/// Pluggable byte fetcher so the update flow can be driven without a real
/// network in tests.
pub trait FeedFetcher: Send + Sync {
    /// GET `url`, returning at most `cap` bytes (rejecting anything larger).
    fn fetch(&self, url: &str, cap: u64) -> Result<Vec<u8>, FeedFetchError>;
}

/// Production fetcher: a `ureq` GET with a timeout and a hard length cap.
#[derive(Debug, Default, Clone, Copy)]
pub struct HttpFeedFetcher;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FeedTransportPolicy {
    https_only: bool,
    max_redirects: u32,
    timeout: Duration,
    manifest_cap: u64,
    signature_cap: u64,
}

impl HttpFeedFetcher {
    fn policy() -> FeedTransportPolicy {
        FeedTransportPolicy {
            https_only: true,
            max_redirects: 0,
            timeout: FETCH_TIMEOUT,
            manifest_cap: MAX_BUNDLE_BYTES,
            signature_cap: MAX_SIGNATURE_BYTES,
        }
    }
}

impl FeedFetcher for HttpFeedFetcher {
    fn fetch(&self, url: &str, cap: u64) -> Result<Vec<u8>, FeedFetchError> {
        // Redirects are disabled: a security feed must be served from its
        // canonical HTTPS URL. `require_https` only inspects the ORIGINAL url, so
        // following a 3xx could silently downgrade to `http://` or bounce to a
        // different host. With redirects off a 3xx returns a non-bundle body that
        // the install gate rejects — fail-closed instead of trusting the hop.
        let policy = Self::policy();
        let agent = ureq::AgentBuilder::new()
            .timeout(policy.timeout)
            .redirects(policy.max_redirects)
            .build();
        let resp = agent.get(url).call().map_err(|e| match e {
            ureq::Error::Status(status, _) => FeedFetchError::HttpStatus {
                url: url.to_string(),
                status,
            },
            ureq::Error::Transport(t) => FeedFetchError::Network(t.to_string()),
        })?;
        read_capped(resp.into_reader(), cap)
    }
}

/// Read up to `cap` bytes from `reader`, rejecting if the stream produces more.
///
/// Reads one byte past `cap` so a payload exactly at the cap succeeds while
/// anything larger reveals itself — the `Content-Length` header is never
/// trusted, only the stream's own bytes count.
pub fn read_capped(reader: impl Read, cap: u64) -> Result<Vec<u8>, FeedFetchError> {
    let mut limited = reader.take(cap.saturating_add(1));
    let mut buf = Vec::new();
    limited
        .read_to_end(&mut buf)
        .map_err(|e| FeedFetchError::Io(e.to_string()))?;
    if buf.len() as u64 > cap {
        return Err(FeedFetchError::TooLarge { cap });
    }
    Ok(buf)
}

/// Reject empty (unconfigured) and non-HTTPS URLs before any request is made.
fn require_https(url: &str) -> Result<(), FeedFetchError> {
    if url.is_empty() {
        return Err(FeedFetchError::NotConfigured);
    }
    if HttpFeedFetcher::policy().https_only && !url.starts_with("https://") {
        return Err(FeedFetchError::InsecureUrl(url.to_string()));
    }
    Ok(())
}

/// Fetch the signed bundle over the network and install it (real HTTP).
pub fn update_feed(
    feed: &RuleFeed,
    manifest_url: &str,
    signature_url: &str,
) -> Result<RuleBundle, FeedFetchError> {
    update_feed_with(feed, &HttpFeedFetcher, manifest_url, signature_url)
}

/// Testable core: fetch the manifest + detached signature via `fetcher`, then
/// route them through the feed's verify-on-install gate.
pub fn update_feed_with(
    feed: &RuleFeed,
    fetcher: &dyn FeedFetcher,
    manifest_url: &str,
    signature_url: &str,
) -> Result<RuleBundle, FeedFetchError> {
    let result = (|| {
        require_https(manifest_url)?;
        require_https(signature_url)?;

        let policy = HttpFeedFetcher::policy();
        let manifest = fetcher.fetch(manifest_url, policy.manifest_cap)?;
        let sig_bytes = fetcher.fetch(signature_url, policy.signature_cap)?;
        // A base64 Ed25519 signature is pure ASCII. Decode strictly (not lossily) so
        // a non-UTF-8 signature body is rejected outright rather than being mangled
        // into replacement characters and stored — the signature is an opaque ASCII
        // token, never free text.
        let signature = String::from_utf8(sig_bytes)
            .map_err(|_| FeedFetchError::Rejected("invalid_signature_encoding".to_string()))?;

        // The bytes are UNTRUSTED. install() verifies the Ed25519 signature against
        // the embedded feed key before persisting anything.
        feed.install(&manifest, signature.trim())
            .map_err(|_| FeedFetchError::Rejected("verification_failed".to_string()))
    })();

    let connectivity = match &result {
        Ok(_) => FeedConnectivity::Online,
        Err(FeedFetchError::Network(_) | FeedFetchError::Io(_)) => FeedConnectivity::Offline,
        Err(FeedFetchError::NotConfigured) => FeedConnectivity::NotChecked,
        Err(_) => FeedConnectivity::Rejected,
    };
    if feed.record_connectivity(connectivity).is_err() {
        warn!("Could not persist typed malware feed connectivity state");
    }
    if let Ok(bundle) = &result {
        info!("Updated rule feed to v{}", bundle.bundle_version);
    } else {
        warn!("Malware feed update did not complete ({connectivity:?})");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey};
    use std::io::Cursor;
    use tempfile::TempDir;

    use super::super::rule_feed::{FeedConnectivity, RuleFeed, FEED_SCHEMA_VERSION};

    const GOOD_RULES: &str =
        "rule test_marker { strings: $a = \"EMERALD_TEST_MARK\" condition: $a }";

    fn signing_key() -> (SigningKey, String) {
        let signing = SigningKey::from_bytes(&[7u8; 32]);
        let public_b64 = STANDARD.encode(signing.verifying_key().as_bytes());
        (signing, public_b64)
    }

    fn bundle_bytes(version: u32) -> Vec<u8> {
        let json = serde_json::json!({
            "schema_version": FEED_SCHEMA_VERSION,
            "bundle_version": version,
            "created_unix": 1_700_000_000u64,
            "expires_unix": u64::MAX,
            "emergency_disabled": false,
            "rules": GOOD_RULES,
        });
        serde_json::to_vec(&json).unwrap()
    }

    /// Serves canned manifest / signature bodies by URL suffix.
    struct MockFetcher {
        manifest: Vec<u8>,
        signature: Vec<u8>,
    }

    struct OfflineFetcher;

    impl FeedFetcher for OfflineFetcher {
        fn fetch(&self, _: &str, _: u64) -> Result<Vec<u8>, FeedFetchError> {
            Err(FeedFetchError::Network(
                "SECRET transport detail must stay local".to_string(),
            ))
        }
    }

    impl FeedFetcher for MockFetcher {
        fn fetch(&self, url: &str, cap: u64) -> Result<Vec<u8>, FeedFetchError> {
            let body = if url.ends_with(".sig") {
                &self.signature
            } else {
                &self.manifest
            };
            // Route through the real cap logic so the mock can't bypass it.
            read_capped(Cursor::new(body.clone()), cap)
        }
    }

    // ─── read_capped ─────────────────────────────────────────────────

    #[test]
    fn read_capped_accepts_payload_at_cap() {
        let payload = vec![0xAB; 1024];
        let out = read_capped(Cursor::new(payload.clone()), 1024).unwrap();
        assert_eq!(out, payload);
    }

    #[test]
    fn read_capped_rejects_one_byte_over_cap() {
        let payload = vec![0u8; 1025];
        let err = read_capped(Cursor::new(payload), 1024).unwrap_err();
        assert!(matches!(err, FeedFetchError::TooLarge { cap: 1024 }));
    }

    // ─── require_https ───────────────────────────────────────────────

    #[test]
    fn transport_policy_is_tls_only_redirect_free_and_size_bounded() {
        let policy = HttpFeedFetcher::policy();
        assert!(policy.https_only);
        assert_eq!(policy.max_redirects, 0);
        assert_eq!(policy.timeout, Duration::from_secs(30));
        assert_eq!(policy.manifest_cap, MAX_BUNDLE_BYTES);
        assert_eq!(policy.signature_cap, MAX_SIGNATURE_BYTES);
    }

    #[test]
    fn require_https_rejects_empty_and_plaintext() {
        assert!(matches!(
            require_https(""),
            Err(FeedFetchError::NotConfigured)
        ));
        assert!(matches!(
            require_https("http://example.com/feed.json"),
            Err(FeedFetchError::InsecureUrl(_))
        ));
        assert!(require_https("https://example.com/feed.json").is_ok());
    }

    // ─── update_feed_with ────────────────────────────────────────────

    #[test]
    fn update_installs_validly_signed_bundle() {
        let tmp = TempDir::new().unwrap();
        let (signing, public_b64) = signing_key();
        let feed = RuleFeed::with_dir_and_key(tmp.path().to_path_buf(), public_b64);

        let manifest = bundle_bytes(5);
        let signature = STANDARD.encode(signing.sign(&manifest).to_bytes());
        let fetcher = MockFetcher {
            manifest,
            signature: signature.into_bytes(),
        };

        let bundle = update_feed_with(
            &feed,
            &fetcher,
            "https://cdn.example.com/feed.json",
            "https://cdn.example.com/feed.json.sig",
        )
        .expect("validly signed bundle installs");
        assert_eq!(bundle.bundle_version, 5);
        assert_eq!(feed.status().source, crate::protection::FeedSource::Feed);
    }

    #[test]
    fn connectivity_truth_persists_and_updates_without_leaking_transport_errors() {
        let tmp = TempDir::new().unwrap();
        let (signing, public_b64) = signing_key();
        let feed = RuleFeed::with_dir_and_key(tmp.path().to_path_buf(), public_b64.clone());

        let error = update_feed_with(
            &feed,
            &OfflineFetcher,
            "https://cdn.example.com/feed.json",
            "https://cdn.example.com/feed.json.sig",
        )
        .unwrap_err();
        assert!(matches!(error, FeedFetchError::Network(_)));
        assert_eq!(feed.status().connectivity, FeedConnectivity::Offline);
        assert_eq!(
            RuleFeed::with_dir_and_key(tmp.path().to_path_buf(), public_b64.clone())
                .status()
                .connectivity,
            FeedConnectivity::Offline,
            "offline truth must survive process restart"
        );

        let manifest = bundle_bytes(5);
        let signature = STANDARD.encode(signing.sign(&manifest).to_bytes());
        let fetcher = MockFetcher {
            manifest,
            signature: signature.into_bytes(),
        };
        update_feed_with(
            &feed,
            &fetcher,
            "https://cdn.example.com/feed.json",
            "https://cdn.example.com/feed.json.sig",
        )
        .unwrap();
        assert_eq!(feed.status().connectivity, FeedConnectivity::Online);

        let attacker = SigningKey::from_bytes(&[9u8; 32]);
        let manifest = bundle_bytes(6);
        let forged = MockFetcher {
            signature: STANDARD
                .encode(attacker.sign(&manifest).to_bytes())
                .into_bytes(),
            manifest,
        };
        let error = update_feed_with(
            &feed,
            &forged,
            "https://cdn.example.com/feed.json",
            "https://cdn.example.com/feed.json.sig",
        )
        .unwrap_err();
        assert!(matches!(error, FeedFetchError::Rejected(_)));
        assert_eq!(feed.status().connectivity, FeedConnectivity::Rejected);

        let serialized = serde_json::to_string(&feed.status()).unwrap();
        assert!(!serialized.contains("SECRET"));
        assert!(!serialized.contains("cdn.example.com"));
    }

    #[test]
    fn update_rejects_forged_signature() {
        let tmp = TempDir::new().unwrap();
        let (_signing, public_b64) = signing_key();
        let feed = RuleFeed::with_dir_and_key(tmp.path().to_path_buf(), public_b64);

        // Sign with a DIFFERENT key — install() must reject it.
        let attacker = SigningKey::from_bytes(&[9u8; 32]);
        let manifest = bundle_bytes(5);
        let bad_sig = STANDARD.encode(attacker.sign(&manifest).to_bytes());
        let fetcher = MockFetcher {
            manifest,
            signature: bad_sig.into_bytes(),
        };

        let err = update_feed_with(
            &feed,
            &fetcher,
            "https://cdn.example.com/feed.json",
            "https://cdn.example.com/feed.json.sig",
        )
        .unwrap_err();
        assert!(matches!(err, FeedFetchError::Rejected(_)));
        assert_eq!(
            feed.status().source,
            crate::protection::FeedSource::Builtin,
            "stays on built-in"
        );
    }

    #[test]
    fn update_rejects_non_utf8_signature() {
        let tmp = TempDir::new().unwrap();
        let (_signing, public_b64) = signing_key();
        let feed = RuleFeed::with_dir_and_key(tmp.path().to_path_buf(), public_b64);
        let fetcher = MockFetcher {
            manifest: bundle_bytes(5),
            signature: vec![0xff, 0xfe, 0x00], // not valid UTF-8
        };
        let err = update_feed_with(
            &feed,
            &fetcher,
            "https://cdn.example.com/feed.json",
            "https://cdn.example.com/feed.json.sig",
        )
        .unwrap_err();
        assert!(matches!(err, FeedFetchError::Rejected(_)));
        assert_eq!(feed.status().source, crate::protection::FeedSource::Builtin);
    }

    #[test]
    fn update_refuses_insecure_url_before_fetching() {
        let tmp = TempDir::new().unwrap();
        let (_signing, public_b64) = signing_key();
        let feed = RuleFeed::with_dir_and_key(tmp.path().to_path_buf(), public_b64);
        // A fetcher that would panic if ever called — proves we bail first.
        struct Exploding;
        impl FeedFetcher for Exploding {
            fn fetch(&self, _: &str, _: u64) -> Result<Vec<u8>, FeedFetchError> {
                panic!("fetch must not run for an insecure URL");
            }
        }
        let err = update_feed_with(
            &feed,
            &Exploding,
            "http://cdn.example.com/feed.json",
            "http://cdn.example.com/feed.json.sig",
        )
        .unwrap_err();
        assert!(matches!(err, FeedFetchError::InsecureUrl(_)));
    }

    #[test]
    fn update_feed_default_urls_are_not_configured() {
        let tmp = TempDir::new().unwrap();
        let (_s, public_b64) = signing_key();
        let feed = RuleFeed::with_dir_and_key(tmp.path().to_path_buf(), public_b64);
        let err =
            update_feed(&feed, DEFAULT_FEED_MANIFEST_URL, DEFAULT_FEED_SIGNATURE_URL).unwrap_err();
        assert!(matches!(err, FeedFetchError::NotConfigured));
    }

    #[test]
    fn http_fetcher_surfaces_transport_error_for_unresolvable_host() {
        let err = HttpFeedFetcher
            .fetch(
                "https://nonexistent-host.invalid/feed.json",
                MAX_BUNDLE_BYTES,
            )
            .unwrap_err();
        assert!(matches!(err, FeedFetchError::Network(_)));
    }
}
