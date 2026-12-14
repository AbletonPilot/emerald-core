//! Classify installed apps for the uninstaller's **Vendor / Unused / Unsigned**
//! filters.
//!
//! This is a read-only enrichment layer over [`Uninstaller::list_installed_apps`]
//! — it never deletes anything. Each app is tagged with three independent
//! signals so the GUI/CLI can narrow a long Applications list down to removal
//! candidates:
//!
//! - **Vendor** — the developer identity, taken from the code-signature
//!   authority (`Developer ID Application: <name>`), falling back to the
//!   reverse-DNS bundle-id segment. Lets the user group "everything from X".
//! - **Unused** — not opened in over [`UNUSED_THRESHOLD_DAYS`] days, per
//!   Spotlight's `kMDItemLastUsedDate` (via [`UsageProbe`]). _Never opened_
//!   (no Spotlight record) is deliberately NOT unused — new ≠ abandoned.
//! - **Signature** — Apple / Developer ID (trusted) vs ad-hoc/self-signed vs
//!   no signature at all. The "Unsigned" filter surfaces the latter two as the
//!   security-relevant set (apps not backed by a recognized authority).
//!
//! Signature classification reuses the malware scanner's `codesign` parsing
//! ([`app_issuer_with`] → [`IssuerKind`]); usage reuses [`UsageProbe`]; the
//! 180-day threshold is shared with Smart Care via
//! [`crate::smart_scan::UNUSED_THRESHOLD_DAYS`] — no constant is redefined here.

use anyhow::Result;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::{InstalledApp, Uninstaller};
use crate::applications::usage::UsageProbe;
use crate::protection::scanner::{app_issuer_with, IssuerKind};
use crate::smart_scan::UNUSED_THRESHOLD_DAYS;

/// How an app's code signature classifies, coarsened for the uninstaller UI.
///
/// Derived from [`IssuerKind`]: a single `codesign -dvv` per app, never the
/// expensive deep `--verify` (that is the malware scanner's job). So this
/// distinguishes _who signed it_, not _whether the seal is intact_.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignatureClass {
    /// Apple first-party or a valid Apple Developer ID certificate.
    Trusted,
    /// Signed, but not by Apple or a Developer ID — ad-hoc or self-signed.
    AdHoc,
    /// No code signature at all.
    Unsigned,
    /// Could not be determined (codesign unavailable or non-UTF-8 path).
    Unknown,
}

impl SignatureClass {
    /// Stable lowercase id for serde / FFI / CLI display.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            SignatureClass::Trusted => "trusted",
            SignatureClass::AdHoc => "ad_hoc",
            SignatureClass::Unsigned => "unsigned",
            SignatureClass::Unknown => "unknown",
        }
    }

    /// `true` for apps not backed by a recognized authority (ad-hoc or
    /// unsigned) — the set the "Unsigned" filter surfaces. `Unknown` is
    /// excluded: an indeterminate result must not masquerade as a finding.
    #[must_use]
    pub fn is_untrusted(self) -> bool {
        matches!(self, SignatureClass::AdHoc | SignatureClass::Unsigned)
    }
}

/// A coarse category used to narrow the installed-app list.
///
/// `Unsigned` and `Unused` are predicates; `Vendor` is a grouping handled by
/// the client via [`AppMetadata::vendor`], so it is intentionally absent here —
/// this enum only covers the boolean filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppFilter {
    /// No filtering — every installed app.
    All,
    /// Apps not opened in over [`UNUSED_THRESHOLD_DAYS`] days.
    Unused,
    /// Apps with no signature or only an ad-hoc/self-signed one.
    Unsigned,
    /// Apps installed from the Mac App Store.
    AppStore,
}

impl AppFilter {
    /// Stable lowercase id for CLI flags / FFI.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            AppFilter::All => "all",
            AppFilter::Unused => "unused",
            AppFilter::Unsigned => "unsigned",
            AppFilter::AppStore => "appstore",
        }
    }

    /// Parse a filter id; `None` for unrecognized input so callers can hard-error.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "all" => Some(AppFilter::All),
            "unused" => Some(AppFilter::Unused),
            "unsigned" => Some(AppFilter::Unsigned),
            "appstore" | "app_store" | "store" => Some(AppFilter::AppStore),
            _ => None,
        }
    }
}

/// Read-only classification signals for a single installed app.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppMetadata {
    /// Joins back to [`InstalledApp::bundle_id`].
    pub bundle_id: String,
    /// Developer/vendor display name, or `None` when it can't be resolved.
    pub vendor: Option<String>,
    /// Coarse code-signature classification.
    pub signature: SignatureClass,
    /// Days since last opened (Spotlight), or `None` if never opened / no record.
    pub days_since_used: Option<u64>,
    /// `true` when `days_since_used >= UNUSED_THRESHOLD_DAYS`.
    pub is_unused: bool,
}

/// An installed app paired with its classification metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassifiedApp {
    pub app: InstalledApp,
    pub metadata: AppMetadata,
}

impl ClassifiedApp {
    /// Does this app belong in `filter`'s result set?
    #[must_use]
    pub fn matches(&self, filter: AppFilter) -> bool {
        match filter {
            AppFilter::All => true,
            AppFilter::Unused => self.metadata.is_unused,
            AppFilter::Unsigned => self.metadata.signature.is_untrusted(),
            AppFilter::AppStore => self.app.is_app_store,
        }
    }
}

/// Map a `codesign` issuer to a coarse [`SignatureClass`].
fn signature_class(issuer: &IssuerKind) -> SignatureClass {
    match issuer {
        IssuerKind::Apple | IssuerKind::DeveloperId { .. } => SignatureClass::Trusted,
        IssuerKind::ThirdParty => SignatureClass::AdHoc,
        IssuerKind::Unsigned => SignatureClass::Unsigned,
        IssuerKind::Unknown => SignatureClass::Unknown,
    }
}

/// Resolve a display vendor for an app.
///
/// Priority: Developer ID team name → "Apple" (first-party) → the reverse-DNS
/// bundle-id segment (title-cased). The synthetic `com.unknown.*` fallback id
/// (assigned to bundles with no readable `Info.plist`) carries no real vendor,
/// so it yields `None`.
fn derive_vendor(issuer: &IssuerKind, bundle_id: &str) -> Option<String> {
    match issuer {
        IssuerKind::DeveloperId { team_name, .. } if !team_name.is_empty() => {
            Some(team_name.clone())
        }
        IssuerKind::Apple => Some("Apple".to_string()),
        _ => vendor_from_bundle_id(bundle_id),
    }
}

/// Best-effort vendor from a reverse-DNS bundle id: `com.vendor.App` → "Vendor".
fn vendor_from_bundle_id(bundle_id: &str) -> Option<String> {
    let mut parts = bundle_id.split('.').filter(|s| !s.is_empty());
    let first = parts.next()?;
    // Prefer the second segment (the vendor in com.vendor.app); fall back to the
    // sole segment for non-reverse-DNS ids.
    let raw = parts.next().unwrap_or(first);
    if raw.eq_ignore_ascii_case("unknown") {
        return None;
    }
    Some(titlecase(raw))
}

/// Capitalize the first character, leave the rest as-is ("google" → "Google").
fn titlecase(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Assemble [`AppMetadata`] from already-resolved signals. Pure — the unit of
/// logic the tests exercise without shelling out to `codesign` or Spotlight.
///
/// `is_app_store` promotes the signature to [`SignatureClass::Trusted`]: Mac App
/// Store apps are re-signed by Apple's "Apple Mac OS Application Signing"
/// authority, which [`classify_issuer`](crate::protection::scanner) does not
/// recognize as first-party (it would land as `ThirdParty`/ad-hoc). The MAS
/// receipt is the trust anchor, so without this every Store app would be a
/// false positive in the "Unsigned" filter.
///
/// **Security guard:** the receipt promotes trust only when the binary actually
/// carries a signature. A genuine MAS app is always code-signed, so a
/// genuinely-unsigned app (`IssuerKind::Unsigned`) that drops a forged
/// `_MASReceipt` cannot launder itself out of the "Unsigned" filter — it stays
/// untrusted regardless of the receipt.
fn build_metadata(
    bundle_id: &str,
    issuer: &IssuerKind,
    is_app_store: bool,
    days_since_used: Option<u64>,
) -> AppMetadata {
    let signature = match issuer {
        IssuerKind::Unsigned => SignatureClass::Unsigned,
        _ if is_app_store => SignatureClass::Trusted,
        _ => signature_class(issuer),
    };
    AppMetadata {
        bundle_id: bundle_id.to_string(),
        vendor: derive_vendor(issuer, bundle_id),
        signature,
        days_since_used,
        is_unused: matches!(days_since_used, Some(d) if d >= UNUSED_THRESHOLD_DAYS),
    }
}

impl Uninstaller {
    /// Classify a single app's vendor, signature, and last-used recency.
    ///
    /// Runs one `codesign -dvv` (via the injected runner) and one Spotlight
    /// metadata probe. Read-only; safe to call on any bundle.
    #[must_use]
    pub fn classify_app(&self, app: &InstalledApp) -> AppMetadata {
        let issuer = app_issuer_with(self.runner.as_ref(), &app.path);
        let days = UsageProbe::last_used_days(&app.path);
        build_metadata(&app.bundle_id, &issuer, app.is_app_store, days)
    }

    /// Enumerate every installed app and classify each in parallel.
    ///
    /// Usage probing runs as one batched Rayon pass ([`UsageProbe::batch`]);
    /// signature classification spawns one `codesign` per app, also via Rayon.
    /// The injected [`CommandRunner`](crate::utils::CommandRunner) is `Send +
    /// Sync`, so the shared reference is safe across worker threads.
    pub fn classify_apps(&self) -> Result<Vec<ClassifiedApp>> {
        let apps = self.list_installed_apps()?;

        let paths: Vec<std::path::PathBuf> = apps.iter().map(|a| a.path.clone()).collect();
        let usage = UsageProbe::batch(&paths);

        let classified = apps
            .into_par_iter()
            .map(|app| {
                let issuer = app_issuer_with(self.runner.as_ref(), &app.path);
                let days = usage.get(&app.path).copied().flatten();
                let metadata = build_metadata(&app.bundle_id, &issuer, app.is_app_store, days);
                ClassifiedApp { app, metadata }
            })
            .collect();

        Ok(classified)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utils::command_runner::mock::MockRunner;
    use crate::utils::CommandOutput;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn dev_id(team: &str, id: &str) -> IssuerKind {
        IssuerKind::DeveloperId {
            team_name: team.to_string(),
            team_identifier: id.to_string(),
        }
    }

    fn app(bundle_id: &str, is_app_store: bool) -> InstalledApp {
        InstalledApp {
            name: "Example".to_string(),
            bundle_id: bundle_id.to_string(),
            path: PathBuf::from("/Applications/Example.app"),
            version: None,
            size: 1024,
            is_app_store,
        }
    }

    #[test]
    fn derive_vendor_prefers_developer_id_team() {
        let issuer = dev_id("Mozilla Corporation", "AB12CD34EF");
        assert_eq!(
            derive_vendor(&issuer, "org.mozilla.firefox"),
            Some("Mozilla Corporation".to_string())
        );
    }

    #[test]
    fn derive_vendor_maps_apple_first_party() {
        assert_eq!(
            derive_vendor(&IssuerKind::Apple, "com.apple.Safari"),
            Some("Apple".to_string())
        );
    }

    #[test]
    fn derive_vendor_falls_back_to_bundle_id_segment_titlecased() {
        // Unsigned/ad-hoc apps have no authority name — use the bundle id.
        assert_eq!(
            derive_vendor(&IssuerKind::Unsigned, "com.google.Chrome"),
            Some("Google".to_string())
        );
        assert_eq!(
            derive_vendor(&IssuerKind::ThirdParty, "io.signal.Signal"),
            Some("Signal".to_string())
        );
    }

    #[test]
    fn derive_vendor_none_for_synthetic_unknown_bundle_id() {
        // `com.unknown.<name>` is the parser's fallback for unreadable plists.
        assert_eq!(
            derive_vendor(&IssuerKind::Unknown, "com.unknown.mystery"),
            None
        );
    }

    #[test]
    fn signature_class_maps_every_issuer() {
        assert_eq!(signature_class(&IssuerKind::Apple), SignatureClass::Trusted);
        assert_eq!(
            signature_class(&dev_id("X", "AB12CD34EF")),
            SignatureClass::Trusted
        );
        assert_eq!(
            signature_class(&IssuerKind::ThirdParty),
            SignatureClass::AdHoc
        );
        assert_eq!(
            signature_class(&IssuerKind::Unsigned),
            SignatureClass::Unsigned
        );
        assert_eq!(
            signature_class(&IssuerKind::Unknown),
            SignatureClass::Unknown
        );
    }

    #[test]
    fn is_untrusted_flags_adhoc_and_unsigned_only() {
        assert!(SignatureClass::Unsigned.is_untrusted());
        assert!(SignatureClass::AdHoc.is_untrusted());
        assert!(!SignatureClass::Trusted.is_untrusted());
        assert!(!SignatureClass::Unknown.is_untrusted());
    }

    #[test]
    fn build_metadata_marks_unused_at_threshold() {
        let issuer = dev_id("Acme", "AB12CD34EF");
        let meta = build_metadata("com.acme.app", &issuer, false, Some(UNUSED_THRESHOLD_DAYS));
        assert!(meta.is_unused);

        let recent = build_metadata(
            "com.acme.app",
            &issuer,
            false,
            Some(UNUSED_THRESHOLD_DAYS - 1),
        );
        assert!(!recent.is_unused);
    }

    #[test]
    fn build_metadata_never_opened_is_not_unused() {
        let meta = build_metadata("com.acme.app", &IssuerKind::Unsigned, false, None);
        assert!(!meta.is_unused);
        assert_eq!(meta.days_since_used, None);
    }

    #[test]
    fn build_metadata_app_store_trusts_signed_store_apps() {
        // MAS apps codesign as a non-first-party authority (ThirdParty), but
        // the App Store receipt is the trust anchor — never flag them unsigned.
        let meta = build_metadata("com.apple.Xcode", &IssuerKind::ThirdParty, true, Some(2));
        assert_eq!(meta.signature, SignatureClass::Trusted);
        assert!(!meta.signature.is_untrusted());

        // The same issuer for a non-Store app stays ad-hoc / untrusted.
        let sideloaded = build_metadata("com.acme.tool", &IssuerKind::ThirdParty, false, Some(2));
        assert_eq!(sideloaded.signature, SignatureClass::AdHoc);
    }

    #[test]
    fn build_metadata_spoofed_receipt_cannot_launder_unsigned_app() {
        // A genuinely unsigned binary that drops a forged _MASReceipt must NOT
        // be promoted to trusted — a real Store app is always code-signed. It
        // stays in the "Unsigned" filter where the user can see it.
        let meta = build_metadata(
            "com.apple.totally.legit",
            &IssuerKind::Unsigned,
            true,
            Some(2),
        );
        assert_eq!(meta.signature, SignatureClass::Unsigned);
        assert!(meta.signature.is_untrusted());
    }

    #[test]
    fn app_filter_id_roundtrip_and_unknown() {
        for f in [
            AppFilter::All,
            AppFilter::Unused,
            AppFilter::Unsigned,
            AppFilter::AppStore,
        ] {
            assert_eq!(AppFilter::from_id(f.id()), Some(f));
        }
        assert_eq!(AppFilter::from_id("store"), Some(AppFilter::AppStore));
        assert_eq!(AppFilter::from_id("bogus"), None);
    }

    #[test]
    fn classified_app_matches_each_filter() {
        let unused_unsigned = ClassifiedApp {
            app: app("com.x.y", false),
            metadata: build_metadata("com.x.y", &IssuerKind::Unsigned, false, Some(400)),
        };
        assert!(unused_unsigned.matches(AppFilter::All));
        assert!(unused_unsigned.matches(AppFilter::Unused));
        assert!(unused_unsigned.matches(AppFilter::Unsigned));
        assert!(!unused_unsigned.matches(AppFilter::AppStore));

        let store_trusted = ClassifiedApp {
            app: app("com.apple.Pages", true),
            metadata: build_metadata("com.apple.Pages", &IssuerKind::Apple, true, Some(2)),
        };
        assert!(store_trusted.matches(AppFilter::AppStore));
        assert!(!store_trusted.matches(AppFilter::Unused));
        assert!(!store_trusted.matches(AppFilter::Unsigned));
    }

    #[test]
    fn classify_app_uses_codesign_and_real_usage_probe() {
        // codesign is mocked; the bundle path is synthetic so the Spotlight
        // probe returns None (never-opened) on every host → deterministic.
        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "/usr/bin/codesign" && args[0] == "-dvv")
            .times(1)
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: Vec::new(),
                    stderr: b"Authority=Developer ID Application: Acme Widgets Inc. (AB12CD34EF)\n\
                              Authority=Developer ID Certification Authority\n\
                              Authority=Apple Root CA\n"
                        .to_vec(),
                })
            });

        let uninstaller = Uninstaller::with_runner(Arc::new(mock));
        let meta = uninstaller.classify_app(&app("com.acme.example", false));

        assert_eq!(meta.vendor, Some("Acme Widgets Inc.".to_string()));
        assert_eq!(meta.signature, SignatureClass::Trusted);
        assert!(!meta.is_unused);
        assert_eq!(meta.days_since_used, None);
    }
}
