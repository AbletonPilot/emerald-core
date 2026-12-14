//! Sparkle update source: detect `SUFeedURL` in an app's Info.plist, fetch the
//! appcast XML to determine the latest version, and report a verified in-app
//! handoff requirement. Emerald never invokes another app's private updater.
//!
//! ## Public surface for the install pipeline
//!
//! The `Updater::update_sparkle_app` entry-point is intentionally side-effect
//! free: Sparkle's documented API is host-app-owned, so third-party discovery
//! may only return a typed official handoff after verifying feed and identity.
//!
//! - [`SparkleEnclosure`] — structured view of a `<enclosure>` element with
//!   enough fields to drive a signed download (`url`, `length`, `ed_signature`).
//! - [`parse_appcast_enclosure`] — returns the latest item's enclosure.
//! - [`Updater::read_sparkle_public_key`] — reads `SUPublicEDKey` from an
//!   app's `Info.plist` for Ed25519 verification.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use tracing::{debug, info, warn};

#[cfg(test)]
use super::sparkle_install::ArchiveKind;
#[cfg(test)]
use super::ProviderIdentity;
use super::{
    UpdatableApp, UpdateAvailability, UpdateFailureReason, UpdateOutcome, UpdateSkipReason,
    UpdateSource, Updater,
};

/// Hard cap on the appcast XML body we read into memory. Appcasts are tiny
/// (well under 50 KB); 2 MiB is generous while bounding a hostile or broken
/// feed server that streams an unbounded body.
const MAX_APPCAST_BYTES: u64 = 2 * 1024 * 1024;

// ─── Enclosure data model ────────────────────────────────────────────────────

/// Structured view of a Sparkle appcast `<enclosure>` — the minimum surface
/// area needed by the download / verify / install pipeline.
///
/// All fields except [`url`](Self::url) are best-effort: feeds in the wild
/// mix element-form and attribute-form version tags, and older feeds omit
/// the signature and length entirely. Callers that insist on a signed
/// install must check [`ed_signature`](Self::ed_signature) themselves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparkleEnclosure {
    /// Direct download URL for the DMG/ZIP archive.
    pub url: String,
    /// Content length in bytes from the `length` attribute — used as an
    /// upper bound when streaming the download.
    pub length: Option<u64>,
    /// Human-readable version (`sparkle:shortVersionString`).
    pub short_version: Option<String>,
    /// Build number (`sparkle:version`).
    pub version: Option<String>,
    /// Standard-base64 Ed25519 signature over the enclosure bytes
    /// (`sparkle:edSignature`). Verified with [`super::sparkle_verify`].
    pub ed_signature: Option<String>,
    /// MIME `type` attribute — informational only.
    pub content_type: Option<String>,
    /// Lowest macOS product version accepted by this appcast item.
    pub minimum_system_version: Option<String>,
}

/// One parsed appcast `<item>`: its enclosure (if any), resolved version, and
/// `sparkle:minimumSystemVersion` gate.
#[derive(Debug, Default)]
struct AppcastItem {
    enclosure: Option<SparkleEnclosure>,
    short_version: Option<String>,
    build_version: Option<String>,
    /// Lowest macOS version that may install this item (Sparkle requirement).
    min_system_version: Option<String>,
}

impl AppcastItem {
    /// Preferred comparison version: human-readable short version, else build.
    fn version(&self) -> Option<&str> {
        self.short_version
            .as_deref()
            .or(self.build_version.as_deref())
    }

    /// Whether `host_os` (a macOS product version like "14.5") is allowed to
    /// install this item. An unknown host OS or absent minimum is permissive.
    fn eligible_for(&self, host_os: Option<&str>) -> bool {
        match (self.min_system_version.as_deref(), host_os) {
            // Ineligible only when the minimum is strictly NEWER than the host.
            (Some(min), Some(host)) => !is_newer_version(host, min),
            _ => true,
        }
    }
}

/// Pull a `SparkleEnclosure` out of an `<enclosure>` element's attributes.
fn parse_enclosure_attrs(e: &quick_xml::events::BytesStart<'_>) -> Option<SparkleEnclosure> {
    let mut url: Option<String> = None;
    let mut length: Option<u64> = None;
    let mut ed_signature: Option<String> = None;
    let mut content_type: Option<String> = None;
    let mut short_version: Option<String> = None;
    let mut version: Option<String> = None;
    for attr in e.attributes().flatten() {
        let key = std::str::from_utf8(attr.key.as_ref()).unwrap_or("");
        let val = String::from_utf8_lossy(&attr.value).trim().to_string();
        if val.is_empty() {
            continue;
        }
        match key {
            "url" => url = Some(val),
            "length" => length = val.parse::<u64>().ok(),
            "type" => content_type = Some(val),
            _ if key.ends_with(":edSignature") => ed_signature = Some(val),
            _ if key.ends_with("shortVersionString") => short_version = Some(val),
            _ if key.ends_with(":version") => version = Some(val),
            _ => {}
        }
    }
    Some(SparkleEnclosure {
        url: url?,
        length,
        short_version,
        version,
        ed_signature,
        content_type,
        minimum_system_version: None,
    })
}

/// Whether `tag` names a Sparkle build-version element (`sparkle:version` or a
/// bare `version`), and NOT some unrelated tag that merely ends in "version"
/// (e.g. `apiVersion`) — those must not pollute the build version.
fn is_build_version_tag(tag: &str) -> bool {
    tag == "version" || tag.ends_with(":version")
}

/// Apply a piece of element/CDATA text to the current item, routed by tag.
fn record_item_field(cur: &mut AppcastItem, tag: &str, text: &str) {
    let t = text.trim();
    if t.is_empty() {
        return;
    }
    if tag.ends_with("shortVersionString") {
        cur.short_version = Some(t.to_string());
    } else if tag.ends_with("minimumSystemVersion") {
        cur.min_system_version = Some(t.to_string());
    } else if is_build_version_tag(tag) && cur.build_version.is_none() {
        cur.build_version = Some(t.to_string());
    }
}

/// First attribute on `e` whose key ends with `suffix` (namespace-agnostic),
/// trimmed and non-empty.
fn attr_ending_with(e: &quick_xml::events::BytesStart<'_>, suffix: &str) -> Option<String> {
    e.attributes().flatten().find_map(|a| {
        let key = std::str::from_utf8(a.key.as_ref()).unwrap_or("");
        if !key.ends_with(suffix) {
            return None;
        }
        let v = String::from_utf8_lossy(&a.value).trim().to_string();
        (!v.is_empty()).then_some(v)
    })
}

/// Parse the enclosure element AND any `sparkle:minimumSystemVersion` attribute
/// on it into the current item (handles both self-closing and open-tag forms).
fn absorb_enclosure(cur: &mut AppcastItem, e: &quick_xml::events::BytesStart<'_>) {
    cur.enclosure = parse_enclosure_attrs(e);
    if cur.min_system_version.is_none() {
        cur.min_system_version = attr_ending_with(e, "minimumSystemVersion");
    }
}

/// Parse **all** `<item>`s from a Sparkle appcast, preserving feed order.
fn parse_appcast_items(xml: &str) -> Vec<AppcastItem> {
    use quick_xml::events::Event;
    use quick_xml::Reader;

    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut items = Vec::new();
    let mut in_item = false;
    let mut current_tag = String::new();
    let mut cur = AppcastItem::default();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let name = std::str::from_utf8(e.name().as_ref())
                    .unwrap_or("")
                    .to_string();
                if name == "item" {
                    in_item = true;
                    cur = AppcastItem::default();
                }
                if in_item {
                    // A non-self-closed <enclosure ...></enclosure> arrives as a
                    // Start event (vs Empty for the self-closing form); parse it
                    // here too so such feeds aren't silently skipped.
                    if name == "enclosure" {
                        absorb_enclosure(&mut cur, e);
                    }
                    current_tag = name;
                }
            }
            Ok(Event::Empty(ref e)) if in_item => {
                let qname = e.name();
                let name = std::str::from_utf8(qname.as_ref()).unwrap_or("");
                if name == "enclosure" {
                    absorb_enclosure(&mut cur, e);
                }
            }
            Ok(Event::Text(ref e)) if in_item => {
                // quick-xml 0.41: BytesText::unescape() was replaced by decode();
                // the version / minimumSystemVersion fields we read are plain
                // dotted strings with no XML entities, so charset-decode suffices.
                if let Ok(text) = e.decode() {
                    record_item_field(&mut cur, &current_tag, &text);
                }
            }
            Ok(Event::CData(ref e)) if in_item => {
                // CDATA-wrapped version text (e.g. <version><![CDATA[1.2.3]]></version>)
                // is a distinct event from Text — route it the same way.
                let text = String::from_utf8_lossy(e.as_ref());
                record_item_field(&mut cur, &current_tag, &text);
            }
            Ok(Event::End(ref e)) => {
                let qname = e.name();
                let name = std::str::from_utf8(qname.as_ref()).unwrap_or("");
                if name == "item" && in_item {
                    // Resolve the canonical version once (enclosure attribute
                    // wins over the item's child elements, per Sparkle), then
                    // mirror it BOTH ways: the item carries it for selection, and
                    // the enclosure carries it so callers see the version
                    // regardless of which form the feed used.
                    let short = cur
                        .enclosure
                        .as_ref()
                        .and_then(|e| e.short_version.clone())
                        .or_else(|| cur.short_version.clone());
                    let build = cur
                        .enclosure
                        .as_ref()
                        .and_then(|e| e.version.clone())
                        .or_else(|| cur.build_version.clone());
                    cur.short_version = short.clone();
                    cur.build_version = build.clone();
                    if let Some(enc) = &mut cur.enclosure {
                        if enc.short_version.is_none() {
                            enc.short_version = short;
                        }
                        if enc.version.is_none() {
                            enc.version = build;
                        }
                        enc.minimum_system_version = cur.min_system_version.clone();
                    }
                    items.push(std::mem::take(&mut cur));
                    in_item = false;
                }
                if in_item {
                    current_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                warn!("Appcast parse error: {}", e);
                break;
            }
            _ => {}
        }
    }
    items
}

/// True when `b` advertises a newer version than `a` (a present version beats
/// a missing one; ties keep the earlier item).
fn item_is_newer(a: &AppcastItem, b: &AppcastItem) -> bool {
    match (a.version(), b.version()) {
        (Some(av), Some(bv)) => is_newer_version(av, bv),
        (None, Some(_)) => true,
        _ => false,
    }
}

/// Select the newest enclosure the host may install: scans every `<item>`,
/// drops those whose `sparkle:minimumSystemVersion` exceeds `host_os`, and
/// returns the highest-version remaining enclosure. `host_os == None` disables
/// the OS gate (used by the back-compat [`parse_appcast_enclosure`]).
pub fn select_enclosure_for_os(xml: &str, host_os: Option<&str>) -> Option<SparkleEnclosure> {
    parse_appcast_items(xml)
        .into_iter()
        .filter(|it| it.enclosure.is_some() && it.eligible_for(host_os))
        .reduce(|best, it| if item_is_newer(&best, &it) { it } else { best })
        .and_then(|it| it.enclosure)
}

/// Select a Sparkle enclosure that is sufficiently proven for a truthful
/// app-managed handoff. Unlike the parser compatibility surface above, this
/// requires a known compatible host OS, an explicit minimum OS, an Ed25519
/// signature, a target version, and a constrained HTTPS download URL.
fn select_verified_handoff_enclosure(xml: &str, host_os: Option<&str>) -> Option<SparkleEnclosure> {
    let host_os = host_os.filter(|version| !version.trim().is_empty())?;
    parse_appcast_items(xml)
        .into_iter()
        .filter(|item| {
            item.min_system_version
                .as_deref()
                .is_some_and(|minimum| !minimum.trim().is_empty())
                && item.eligible_for(Some(host_os))
        })
        .filter_map(|item| item.enclosure)
        .filter(|enclosure| {
            enclosure
                .ed_signature
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
                && enclosure
                    .short_version
                    .as_deref()
                    .or(enclosure.version.as_deref())
                    .is_some_and(|value| !value.trim().is_empty())
                && approved_sparkle_host(&enclosure.url).is_some()
        })
        .reduce(|best, candidate| {
            let best_version = best
                .short_version
                .as_deref()
                .or(best.version.as_deref())
                .unwrap_or_default();
            let candidate_version = candidate
                .short_version
                .as_deref()
                .or(candidate.version.as_deref())
                .unwrap_or_default();
            if is_newer_version(best_version, candidate_version) {
                candidate
            } else {
                best
            }
        })
}

/// Newest version string the host may install (OS-gated like
/// [`select_enclosure_for_os`]).
#[cfg(test)]
fn select_latest_version_for_os(xml: &str, host_os: Option<&str>) -> Option<String> {
    parse_appcast_items(xml)
        .into_iter()
        .filter(|it| it.eligible_for(host_os))
        .reduce(|best, it| if item_is_newer(&best, &it) { it } else { best })
        .and_then(|it| it.version().map(str::to_string))
}

/// Backward-compatible enclosure parse with no OS gate — returns the
/// highest-version enclosure across all items.
#[must_use]
pub fn parse_appcast_enclosure(xml: &str) -> Option<SparkleEnclosure> {
    select_enclosure_for_os(xml, None)
}

/// Backward-compatible latest-version parse with no OS gate (test-only shim;
/// production reads the OS-gated [`select_latest_version_for_os`]).
#[cfg(test)]
fn parse_appcast_latest_version(xml: &str) -> Option<String> {
    select_latest_version_for_os(xml, None)
}

impl Updater {
    /// Read `SUPublicEDKey` from an `.app` bundle's `Info.plist`.
    ///
    /// Returns `None` if the plist is missing, unreadable, or omits the key —
    /// i.e., the app does not ship a Sparkle Ed25519 public key and signed
    /// installs must be refused.
    pub fn read_sparkle_public_key(&self, app_path: &Path) -> Option<String> {
        let plist = app_path.join("Contents/Info.plist");
        let content = std::fs::read_to_string(&plist).ok()?;
        crate::utils::extract_plist_value(&content, "SUPublicEDKey")
    }

    /// Scan installed apps for Sparkle auto-updater support.
    pub(super) fn check_sparkle_apps(&self) -> Result<Vec<UpdatableApp>> {
        info!("Scanning for apps with Sparkle auto-updater...");

        let mut apps = Vec::new();

        // Scan /Applications and ~/Applications
        let dirs_to_scan = [
            self.applications_dir.clone(),
            self.home_dir.join("Applications"),
        ];

        for dir in &dirs_to_scan {
            if !dir.exists() {
                continue;
            }
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|s| s.to_str()) == Some("app") {
                        if let Some(app) = self.check_sparkle_app(&path) {
                            apps.push(app);
                        }
                    }
                }
            }
        }

        info!("Found {} apps with Sparkle auto-updater", apps.len());
        Ok(apps)
    }

    /// Check if a single .app bundle uses Sparkle auto-updater.
    ///
    /// When a `SUFeedURL` is found, fetches the appcast XML to determine the
    /// latest available version. Apps that are already up-to-date are filtered out.
    pub(super) fn check_sparkle_app(&self, app_path: &Path) -> Option<UpdatableApp> {
        let info_plist = app_path.join("Contents/Info.plist");
        if !info_plist.exists() {
            return None;
        }

        let content = std::fs::read_to_string(&info_plist).ok()?;

        let feed_url = crate::utils::extract_plist_value(&content, "SUFeedURL")?;
        let public_key = crate::utils::extract_plist_value(&content, "SUPublicEDKey")?;
        if public_key.trim().is_empty() || approved_sparkle_host(&feed_url).is_none() {
            return None;
        }

        let name = app_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string();

        let bundle_id = self
            .read_bundle_id(app_path)
            .unwrap_or_else(|| format!("com.unknown.{}", name.to_lowercase()));

        let current_version = self.read_bundle_version(app_path);

        debug!(
            "Sparkle app: {} ({}), feed: {:?}",
            name, bundle_id, feed_url
        );

        // Bind the target and minimum OS from the same selected enclosure so
        // discovery cannot mix facts from different appcast items.
        let enclosure = fetch_appcast_enclosure(&feed_url)?;
        let latest_version = enclosure
            .short_version
            .clone()
            .or_else(|| enclosure.version.clone());
        let minimum_os = enclosure.minimum_system_version.clone();

        // If both versions are known and current >= latest, app is up-to-date
        if let (Some(current), Some(latest)) = (&current_version, &latest_version) {
            if !is_newer_version(current, latest) {
                debug!("{} is up-to-date ({} >= {})", name, current, latest);
                return None;
            }
            info!(
                "Sparkle update available: {} {} → {}",
                name, current, latest
            );
        }

        let provider_identity = self.capture_provider_identity(
            app_path,
            &bundle_id,
            current_version.clone(),
            latest_version.clone(),
            minimum_os,
        );
        if provider_identity.team_id.is_none()
            || provider_identity.publisher.is_none()
            || provider_identity.designated_requirement.is_none()
        {
            return None;
        }
        Some(UpdatableApp {
            name,
            provider_identity,
            availability: UpdateAvailability::OfficialHandoffRequired,
            bundle_id,
            path: app_path.to_path_buf(),
            current_version,
            latest_version,
            update_source: UpdateSource::Sparkle,
            update_label: Some(feed_url),
        })
    }

    /// Revalidate a Sparkle-managed app and preserve the documented host-owned
    /// updater boundary as a typed, side-effect-free handoff requirement.
    pub(super) fn update_sparkle_app(&self, app: &UpdatableApp) -> (UpdateOutcome, String) {
        if !app.path.exists() {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::NotFound,
                },
                app.bundle_id.clone(),
            );
        }

        if !self.provider_identity_matches_installed(app) {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::InvalidProviderIdentity,
                },
                app.bundle_id.clone(),
            );
        }
        if app.provider_identity.team_id.is_none()
            || app.provider_identity.publisher.is_none()
            || app.provider_identity.designated_requirement.is_none()
            || app.provider_identity.target_version.is_none()
            || app.provider_identity.minimum_os.is_none()
        {
            return (
                UpdateOutcome::Failed {
                    reason: UpdateFailureReason::InvalidProviderIdentity,
                },
                app.bundle_id.clone(),
            );
        }

        (
            UpdateOutcome::Skipped {
                reason: UpdateSkipReason::OfficialHandoffRequired,
            },
            app.bundle_id.clone(),
        )
    }
}

/// Classify a Sparkle enclosure URL as DMG or ZIP based on its extension.
///
/// Returns `None` for anything else — we refuse to guess. Sparkle feeds
/// consistently use `.dmg` or `.zip`, so a foreign extension is almost
/// always a sign the feed is malformed or the parser picked up the wrong
/// element.
#[cfg(test)]
fn archive_kind_from_url(url: &str) -> Option<ArchiveKind> {
    let path_part = url.split('?').next().unwrap_or(url);
    let ext = std::path::Path::new(path_part).extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("dmg") {
        Some(ArchiveKind::Dmg)
    } else if ext.eq_ignore_ascii_case("zip") {
        Some(ArchiveKind::Zip)
    } else {
        None
    }
}

/// The host's macOS product version (e.g. "14.5"), used to gate appcast items by
/// `sparkle:minimumSystemVersion`. `None` when it can't be determined, which
/// makes the OS gate permissive (best-effort, never blocks updates on a probe
/// failure).
fn host_macos_version() -> Option<String> {
    sysinfo::System::os_version().filter(|v| !v.trim().is_empty())
}

/// Fetch an appcast body over HTTP, bounded by [`MAX_APPCAST_BYTES`].
///
/// 10-second timeout — appcasts are small XML blobs and a slow feed should never
/// block an update batch. The body is read through a hard byte cap so a hostile
/// or broken server cannot stream an unbounded response into memory.
fn fetch_appcast_body(feed_url: &str) -> Option<String> {
    let allowed_host = approved_sparkle_host(feed_url)?;
    debug!("Fetching Sparkle appcast: {}", feed_url);
    let resp = super::sparkle_download::get_with_validated_redirects(
        feed_url,
        &[allowed_host.as_str()],
        Duration::from_secs(10),
        "sparkle-appcast",
    )
    .map_err(|e| {
        debug!("Appcast fetch failed for {}: {}", feed_url, e);
        e
    })
    .ok()?;

    let mut buf = Vec::new();
    resp.into_reader()
        .take(MAX_APPCAST_BYTES.saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_APPCAST_BYTES {
        warn!(
            "Appcast from {} exceeds the {}-byte cap; ignoring",
            feed_url, MAX_APPCAST_BYTES
        );
        return None;
    }
    String::from_utf8(buf).ok()
}

fn approved_sparkle_host(candidate: &str) -> Option<String> {
    let parsed = url::Url::parse(candidate).ok()?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
    {
        return None;
    }
    parsed.host_str().map(|host| host.to_ascii_lowercase())
}

/// Fetch a Sparkle appcast and return the newest enclosure the host may install
/// (gated by `sparkle:minimumSystemVersion`).
fn fetch_appcast_enclosure(feed_url: &str) -> Option<SparkleEnclosure> {
    let body = fetch_appcast_body(feed_url)?;
    select_verified_handoff_enclosure(&body, host_macos_version().as_deref())
}

/// Compare two dotted version strings, returning `true` if `latest` is newer.
///
/// Splits on `'.'` and compares each segment numerically.
/// Non-numeric segments fall back to lexicographic comparison.
pub(super) fn is_newer_version(current: &str, latest: &str) -> bool {
    let cur: Vec<&str> = current.split('.').collect();
    let lat: Vec<&str> = latest.split('.').collect();
    let max_len = cur.len().max(lat.len());

    for i in 0..max_len {
        let c = cur.get(i).copied().unwrap_or("0");
        let l = lat.get(i).copied().unwrap_or("0");

        match (c.parse::<u64>(), l.parse::<u64>()) {
            (Ok(cn), Ok(ln)) => {
                if ln > cn {
                    return true;
                }
                if ln < cn {
                    return false;
                }
            }
            _ => match l.cmp(c) {
                std::cmp::Ordering::Greater => return true,
                std::cmp::Ordering::Less => return false,
                std::cmp::Ordering::Equal => {}
            },
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_sparkle_detection_keys() {
        // SUFeedURL is the primary Sparkle indicator
        let plist_with_feed = r"<key>SUFeedURL</key>
<string>https://example.com/appcast.xml</string>";
        assert!(plist_with_feed.contains("SUFeedURL"));

        // SUPublicEDKey is another Sparkle indicator
        let plist_with_key = r"<key>SUPublicEDKey</key>
<string>abc123</string>";
        assert!(plist_with_key.contains("SUPublicEDKey"));
    }

    #[test]
    fn sparkle_feed_authority_requires_https_without_credentials() {
        assert_eq!(
            approved_sparkle_host("https://updates.example.com/feed.xml").as_deref(),
            Some("updates.example.com")
        );
        assert_eq!(
            approved_sparkle_host("http://updates.example.com/feed.xml"),
            None
        );
        assert_eq!(
            approved_sparkle_host("https://user@updates.example.com/feed.xml"),
            None
        );
    }

    #[test]
    fn framework_only_sparkle_app_without_feed_is_not_actionable() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("FrameworkOnly.app");
        std::fs::create_dir_all(app.join("Contents/Frameworks/Sparkle.framework")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleIdentifier</key><string>com.example.framework-only</string>\
             <key>CFBundleShortVersionString</key><string>1.0</string></dict></plist>",
        )
        .unwrap();

        assert!(Updater::new().check_sparkle_app(&app).is_none());
    }

    #[test]
    fn sparkle_handoff_requires_signed_target_and_known_compatible_minimum_os() {
        let unsigned = r#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
            <enclosure url="https://updates.example.com/app.zip" sparkle:shortVersionString="2.0"
                       sparkle:minimumSystemVersion="14.0" length="42" />
        </item></channel></rss>"#;
        let no_minimum = r#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
            <enclosure url="https://updates.example.com/app.zip" sparkle:shortVersionString="2.0"
                       sparkle:edSignature="Zm9v" length="42" />
        </item></channel></rss>"#;
        let valid = r#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
            <enclosure url="https://updates.example.com/app.zip" sparkle:shortVersionString="2.0"
                       sparkle:minimumSystemVersion="14.0" sparkle:edSignature="Zm9v" length="42" />
        </item></channel></rss>"#;

        assert!(select_verified_handoff_enclosure(unsigned, Some("14.5")).is_none());
        assert!(select_verified_handoff_enclosure(no_minimum, Some("14.5")).is_none());
        assert!(select_verified_handoff_enclosure(valid, None).is_none());
        assert_eq!(
            select_verified_handoff_enclosure(valid, Some("14.5"))
                .and_then(|item| item.short_version),
            Some("2.0".into())
        );
    }

    #[test]
    fn test_update_sparkle_nonexistent_app() {
        let updater = Updater::new();
        let app = UpdatableApp {
            name: "Nonexistent".to_string(),
            bundle_id: "com.test.nonexistent".to_string(),
            path: PathBuf::from("/Applications/NonexistentFakeApp12345.app"),
            current_version: Some("1.0".to_string()),
            latest_version: None,
            update_source: UpdateSource::Sparkle,
            provider_identity: ProviderIdentity::discovered(
                "com.test.nonexistent".into(),
                Some("1.0".into()),
                None,
            ),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: None,
        };

        let result = updater.update_app(&app);
        assert!(
            matches!(result.outcome, UpdateOutcome::Failed { .. }),
            "Sparkle update for nonexistent app should fail"
        );
    }

    #[test]
    fn sparkle_execution_rejects_changed_provider_identity_before_handoff() {
        let temp = tempfile::tempdir().unwrap();
        let app_path = temp.path().join("Fixture.app");
        std::fs::create_dir_all(app_path.join("Contents")).unwrap();
        std::fs::write(
            app_path.join("Contents/Info.plist"),
            "<plist><dict><key>CFBundleIdentifier</key><string>com.example.fixture</string>\
             <key>CFBundleShortVersionString</key><string>1.1</string></dict></plist>",
        )
        .unwrap();
        let updater = Updater::with_runner(std::sync::Arc::new(
            crate::utils::command_runner::mock::MockRunner::new(),
        ));
        let app = UpdatableApp {
            name: "Fixture".into(),
            bundle_id: "com.example.fixture".into(),
            path: app_path,
            current_version: Some("1.0".into()),
            latest_version: Some("2.0".into()),
            update_source: UpdateSource::Sparkle,
            provider_identity: ProviderIdentity::discovered(
                "com.example.fixture".into(),
                Some("1.0".into()),
                Some("2.0".into()),
            ),
            availability: UpdateAvailability::UpdateAvailable,
            update_label: Some("https://updates.example.com/feed.xml".into()),
        };

        let (outcome, _) = updater.update_sparkle_app(&app);

        assert_eq!(
            outcome,
            UpdateOutcome::Failed {
                reason: UpdateFailureReason::InvalidProviderIdentity
            }
        );
    }

    #[test]
    fn test_parse_appcast_with_enclosure_attrs() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <title>App Changelog</title>
    <item>
      <title>Version 3.2.1</title>
      <enclosure url="https://example.com/app-3.2.1.dmg"
                 sparkle:shortVersionString="3.2.1"
                 sparkle:version="321"
                 length="12345678"
                 type="application/octet-stream" />
    </item>
    <item>
      <title>Version 3.1.0</title>
      <enclosure url="https://example.com/app-3.1.0.dmg"
                 sparkle:shortVersionString="3.1.0"
                 sparkle:version="310" />
    </item>
  </channel>
</rss>"#;

        let version = parse_appcast_latest_version(xml);
        assert_eq!(version, Some("3.2.1".to_string()));
    }

    #[test]
    fn test_parse_appcast_with_element_tags() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <title>Version 2.0</title>
      <sparkle:shortVersionString>2.0.0</sparkle:shortVersionString>
      <sparkle:version>200</sparkle:version>
      <enclosure url="https://example.com/app.dmg" />
    </item>
  </channel>
</rss>"#;

        let version = parse_appcast_latest_version(xml);
        assert_eq!(version, Some("2.0.0".to_string()));
    }

    #[test]
    fn test_parse_appcast_version_only_no_short() {
        let xml = r#"<?xml version="1.0"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <sparkle:version>500</sparkle:version>
      <enclosure url="https://example.com/app.dmg" />
    </item>
  </channel>
</rss>"#;

        // Falls back to build version when shortVersionString is absent
        let version = parse_appcast_latest_version(xml);
        assert_eq!(version, Some("500".to_string()));
    }

    #[test]
    fn test_parse_appcast_empty_channel() {
        let xml = r#"<?xml version="1.0"?>
<rss version="2.0"><channel></channel></rss>"#;

        assert_eq!(parse_appcast_latest_version(xml), None);
    }

    #[test]
    fn test_parse_appcast_invalid_xml() {
        assert_eq!(parse_appcast_latest_version("not xml at all"), None);
        assert_eq!(parse_appcast_latest_version(""), None);
    }

    #[test]
    fn test_parse_appcast_multiple_items_returns_first() {
        let xml = r#"<?xml version="1.0"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <sparkle:shortVersionString>5.0.0</sparkle:shortVersionString>
    </item>
    <item>
      <sparkle:shortVersionString>4.9.0</sparkle:shortVersionString>
    </item>
  </channel>
</rss>"#;

        let version = parse_appcast_latest_version(xml);
        assert_eq!(version, Some("5.0.0".to_string()));
    }

    #[test]
    fn test_is_newer_version_basic() {
        assert!(is_newer_version("1.0.0", "1.0.1"));
        assert!(is_newer_version("1.0.0", "1.1.0"));
        assert!(is_newer_version("1.0.0", "2.0.0"));
        assert!(is_newer_version("1.9", "1.10"));
    }

    #[test]
    fn test_is_newer_version_equal() {
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("2.5", "2.5"));
    }

    #[test]
    fn test_is_newer_version_older() {
        assert!(!is_newer_version("2.0.0", "1.9.9"));
        assert!(!is_newer_version("1.1.0", "1.0.9"));
    }

    #[test]
    fn test_is_newer_version_different_lengths() {
        assert!(is_newer_version("1.0", "1.0.1"));
        assert!(!is_newer_version("1.0.1", "1.0"));
        assert!(is_newer_version("1", "1.0.1"));
    }

    #[test]
    fn test_is_newer_version_large_numbers() {
        assert!(is_newer_version("120.0", "121.0"));
        assert!(!is_newer_version("121.0", "120.0"));
    }

    // ─── Enclosure parser tests ──────────────────────────────────────────

    #[test]
    fn enclosure_extracts_full_attribute_form() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <title>Version 3.2.1</title>
      <enclosure url="https://example.com/app-3.2.1.dmg"
                 sparkle:shortVersionString="3.2.1"
                 sparkle:version="321"
                 sparkle:edSignature="AAAAAA=="
                 length="12345678"
                 type="application/octet-stream" />
    </item>
  </channel>
</rss>"#;
        let enc = parse_appcast_enclosure(xml).expect("enclosure must parse");
        assert_eq!(enc.url, "https://example.com/app-3.2.1.dmg");
        assert_eq!(enc.short_version.as_deref(), Some("3.2.1"));
        assert_eq!(enc.version.as_deref(), Some("321"));
        assert_eq!(enc.ed_signature.as_deref(), Some("AAAAAA=="));
        assert_eq!(enc.length, Some(12_345_678));
        assert_eq!(
            enc.content_type.as_deref(),
            Some("application/octet-stream")
        );
    }

    #[test]
    fn enclosure_falls_back_to_element_form_versions() {
        // Version lives in sibling elements, not enclosure attributes.
        let xml = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <sparkle:shortVersionString>2.0.0</sparkle:shortVersionString>
      <sparkle:version>200</sparkle:version>
      <enclosure url="https://example.com/app.zip" />
    </item>
  </channel>
</rss>"#;
        let enc = parse_appcast_enclosure(xml).expect("enclosure must parse");
        assert_eq!(enc.url, "https://example.com/app.zip");
        assert_eq!(enc.short_version.as_deref(), Some("2.0.0"));
        assert_eq!(enc.version.as_deref(), Some("200"));
        assert_eq!(enc.ed_signature, None);
        assert_eq!(enc.length, None);
    }

    #[test]
    fn enclosure_returns_first_item_only() {
        let xml = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <enclosure url="https://example.com/latest.zip" sparkle:shortVersionString="5.0.0" />
    </item>
    <item>
      <enclosure url="https://example.com/older.zip" sparkle:shortVersionString="4.9.0" />
    </item>
  </channel>
</rss>"#;
        let enc = parse_appcast_enclosure(xml).expect("enclosure must parse");
        assert_eq!(enc.url, "https://example.com/latest.zip");
        assert_eq!(enc.short_version.as_deref(), Some("5.0.0"));
    }

    #[test]
    fn enclosure_none_when_url_missing() {
        // Edge case: an enclosure without a url attribute is unusable.
        let xml = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <enclosure sparkle:shortVersionString="1.0" />
    </item>
  </channel>
</rss>"#;
        assert_eq!(parse_appcast_enclosure(xml), None);
    }

    #[test]
    fn enclosure_none_when_no_item() {
        assert_eq!(parse_appcast_enclosure("not xml"), None);
        assert_eq!(parse_appcast_enclosure(""), None);
        assert_eq!(
            parse_appcast_enclosure(r"<rss><channel></channel></rss>"),
            None
        );
    }

    #[test]
    fn enclosure_ignores_empty_string_attributes() {
        // An empty `sparkle:edSignature=""` attribute is not a valid
        // signature — don't surface it as one.
        let xml = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <enclosure url="https://example.com/app.zip"
                 sparkle:edSignature="   "
                 length="" />
    </item>
  </channel>
</rss>"#;
        let enc = parse_appcast_enclosure(xml).expect("enclosure must parse");
        assert_eq!(enc.ed_signature, None);
        assert_eq!(enc.length, None);
    }

    #[test]
    fn enclosure_invalid_length_attribute_is_none() {
        let xml = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <enclosure url="https://example.com/app.zip" length="twelve" />
    </item>
  </channel>
</rss>"#;
        let enc = parse_appcast_enclosure(xml).expect("enclosure must parse");
        assert_eq!(enc.length, None);
    }

    // ─── SUPublicEDKey reader tests ──────────────────────────────────────

    #[test]
    fn read_sparkle_public_key_parses_plist() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Test.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        let plist = r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.example.test</string>
    <key>SUPublicEDKey</key>
    <string>AbCdEfGh1234567890+/=</string>
</dict>
</plist>"#;
        std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();

        let updater = Updater::new();
        let key = updater.read_sparkle_public_key(&app);
        assert_eq!(key.as_deref(), Some("AbCdEfGh1234567890+/="));
    }

    #[test]
    fn read_sparkle_public_key_returns_none_when_missing_key() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Test.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        let plist = r#"<?xml version="1.0"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>x</string></dict></plist>"#;
        std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();

        let updater = Updater::new();
        assert_eq!(updater.read_sparkle_public_key(&app), None);
    }

    #[test]
    fn read_sparkle_public_key_returns_none_when_plist_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("NoPlist.app");
        // App directory exists but no Contents/Info.plist inside.
        std::fs::create_dir_all(&app).unwrap();
        let updater = Updater::new();
        assert_eq!(updater.read_sparkle_public_key(&app), None);
    }

    // ─── archive_kind_from_url ───────────────────────────────────────

    #[test]
    fn archive_kind_recognizes_dmg_urls() {
        assert_eq!(
            archive_kind_from_url("https://example.com/App.dmg"),
            Some(ArchiveKind::Dmg)
        );
        // Case-insensitive — some feeds uppercase the extension.
        assert_eq!(
            archive_kind_from_url("https://example.com/App.DMG"),
            Some(ArchiveKind::Dmg)
        );
    }

    #[test]
    fn archive_kind_recognizes_zip_urls() {
        assert_eq!(
            archive_kind_from_url("https://example.com/App.zip"),
            Some(ArchiveKind::Zip)
        );
    }

    #[test]
    fn archive_kind_ignores_query_string_for_extension_match() {
        // CDN signed URLs tack a query string onto the path.
        assert_eq!(
            archive_kind_from_url("https://cdn.example.com/release/App.dmg?sig=abc123&ts=1"),
            Some(ArchiveKind::Dmg)
        );
    }

    #[test]
    fn archive_kind_returns_none_for_unknown_extension() {
        // Refuse to guess — a `.tar.gz` or `.pkg` url is not a Sparkle
        // enclosure we know how to install.
        assert_eq!(
            archive_kind_from_url("https://example.com/App.tar.gz"),
            None
        );
        assert_eq!(archive_kind_from_url("https://example.com/App.pkg"), None);
        assert_eq!(archive_kind_from_url(""), None);
    }

    // ─── minimumSystemVersion eligibility ────────────────────────────────

    /// Two-item appcast: a newer build that needs a newer OS than the host, and
    /// an older build the host can run.
    const TWO_ITEM_FEED: &str = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <sparkle:shortVersionString>5.0.0</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>15.0</sparkle:minimumSystemVersion>
      <enclosure url="https://example.com/app-5.0.dmg" sparkle:edSignature="A==" length="10" />
    </item>
    <item>
      <sparkle:shortVersionString>4.0.0</sparkle:shortVersionString>
      <sparkle:minimumSystemVersion>12.0</sparkle:minimumSystemVersion>
      <enclosure url="https://example.com/app-4.0.dmg" sparkle:edSignature="B==" length="10" />
    </item>
  </channel>
</rss>"#;

    #[test]
    fn select_enclosure_skips_items_above_host_os() {
        // Host on macOS 13 cannot run the 5.0 build (needs 15.0) -> 4.0 wins.
        let enc = select_enclosure_for_os(TWO_ITEM_FEED, Some("13.4")).expect("eligible enclosure");
        assert_eq!(enc.url, "https://example.com/app-4.0.dmg");
        assert_eq!(enc.short_version.as_deref(), Some("4.0.0"));
        assert_eq!(enc.minimum_system_version.as_deref(), Some("12.0"));
    }

    #[test]
    fn select_enclosure_takes_newest_when_host_is_new_enough() {
        // Host on macOS 15 can run both -> newest (5.0) wins.
        let enc = select_enclosure_for_os(TWO_ITEM_FEED, Some("15.1")).expect("eligible enclosure");
        assert_eq!(enc.url, "https://example.com/app-5.0.dmg");
    }

    #[test]
    fn select_enclosure_min_os_boundary_is_inclusive() {
        // host == minimumSystemVersion is eligible (>=).
        let enc = select_enclosure_for_os(TWO_ITEM_FEED, Some("15.0")).expect("eligible enclosure");
        assert_eq!(enc.short_version.as_deref(), Some("5.0.0"));
    }

    #[test]
    fn select_enclosure_unknown_host_ignores_os_gate() {
        // host_os == None disables the gate -> newest overall.
        let enc = select_enclosure_for_os(TWO_ITEM_FEED, None).expect("enclosure");
        assert_eq!(enc.short_version.as_deref(), Some("5.0.0"));
    }

    #[test]
    fn select_enclosure_none_when_all_items_above_host_os() {
        // An ancient host that can't run anything -> nothing offered.
        assert_eq!(select_enclosure_for_os(TWO_ITEM_FEED, Some("10.9")), None);
    }

    #[test]
    fn select_latest_version_respects_min_os() {
        assert_eq!(
            select_latest_version_for_os(TWO_ITEM_FEED, Some("13.4")),
            Some("4.0.0".to_string())
        );
        assert_eq!(
            select_latest_version_for_os(TWO_ITEM_FEED, Some("15.1")),
            Some("5.0.0".to_string())
        );
    }

    #[test]
    fn item_without_min_os_is_always_eligible() {
        let xml = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <sparkle:shortVersionString>9.9</sparkle:shortVersionString>
      <enclosure url="https://example.com/app.zip" />
    </item>
  </channel>
</rss>"#;
        // No minimumSystemVersion -> served even to an ancient host.
        let enc = select_enclosure_for_os(xml, Some("10.9")).expect("enclosure");
        assert_eq!(enc.url, "https://example.com/app.zip");
    }

    // ─── parser robustness (audit fixes) ─────────────────────────────────

    #[test]
    fn enclosure_in_non_self_closed_form_is_parsed() {
        // <enclosure ...></enclosure> emits Start+End, not Empty.
        let xml = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <enclosure url="https://example.com/app.dmg" sparkle:shortVersionString="3.1"
                 sparkle:edSignature="Zm9v" length="42"></enclosure>
    </item>
  </channel>
</rss>"#;
        let enc = parse_appcast_enclosure(xml).expect("non-self-closed enclosure must parse");
        assert_eq!(enc.url, "https://example.com/app.dmg");
        assert_eq!(enc.short_version.as_deref(), Some("3.1"));
        assert_eq!(enc.ed_signature.as_deref(), Some("Zm9v"));
        assert_eq!(enc.length, Some(42));
    }

    #[test]
    fn cdata_wrapped_version_is_parsed() {
        let xml = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <sparkle:shortVersionString><![CDATA[1.2.3]]></sparkle:shortVersionString>
      <enclosure url="https://example.com/app.zip" />
    </item>
  </channel>
</rss>"#;
        let enc = parse_appcast_enclosure(xml).expect("enclosure must parse");
        assert_eq!(enc.short_version.as_deref(), Some("1.2.3"));
    }

    #[test]
    fn unrelated_version_suffixed_tag_does_not_pollute_build_version() {
        // <apiVersion> ends with "version" but must NOT set the build version.
        let xml = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <apiVersion>2.5</apiVersion>
      <sparkle:shortVersionString>9.0</sparkle:shortVersionString>
      <enclosure url="https://example.com/app.zip" />
    </item>
  </channel>
</rss>"#;
        let enc = parse_appcast_enclosure(xml).expect("enclosure must parse");
        assert_eq!(enc.short_version.as_deref(), Some("9.0"));
        assert_eq!(
            enc.version, None,
            "apiVersion must not become the build version"
        );
    }

    #[test]
    fn min_system_version_as_enclosure_attribute_gates() {
        let xml = r#"<?xml version="1.0"?>
<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <item>
      <sparkle:shortVersionString>5.0</sparkle:shortVersionString>
      <enclosure url="https://example.com/app.dmg"
                 sparkle:minimumSystemVersion="15.0" length="10" />
    </item>
  </channel>
</rss>"#;
        // Host on 13.4 cannot run it (min 15.0 from the enclosure attribute).
        assert_eq!(select_enclosure_for_os(xml, Some("13.4")), None);
        // Host on 15.1 can.
        assert!(select_enclosure_for_os(xml, Some("15.1")).is_some());
    }

    #[test]
    fn appcast_with_utf8_bom_parses() {
        let xml = "\u{feff}<?xml version=\"1.0\"?>\n<rss xmlns:sparkle=\"http://www.andymatuschak.org/xml-namespaces/sparkle\"><channel><item><enclosure url=\"https://example.com/app.zip\" /></item></channel></rss>";
        let enc = parse_appcast_enclosure(xml).expect("BOM-prefixed feed must parse");
        assert_eq!(enc.url, "https://example.com/app.zip");
    }
}
