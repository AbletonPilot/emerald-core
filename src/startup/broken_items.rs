//! Broken Login Items detector
//!
//! Finds orphaned entries in macOS's Background Task Management (BTM)
//! database — login items, launch agents, and background services whose
//! target executable or app bundle no longer exists on disk. These are left
//! behind when an app is deleted without cleaning up its login item, and they
//! produce "item was added/will damage your computer"-style login noise.
//!
//! Source of truth is `sfltool dumpbtm`, which lists every registered BTM
//! record (the modern System Settings → Login Items database, macOS 13+) that
//! the plist-walking `StartupManager` cannot see. This module only *detects*:
//! removing a BTM record safely is a separate, privileged concern (legacy
//! agents route through `StartupManager::delete_item`; modern items are
//! removed by the user in System Settings).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, info};

use crate::utils::{CommandRunner, SystemCommandRunner};

/// A BTM record whose target no longer exists on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokenLoginItem {
    /// Best-effort display name (`Name`, else `Identifier`).
    pub name: String,
    /// Registering developer, when BTM knows it.
    pub developer: Option<String>,
    /// BTM item type, e.g. "legacy agent", "developer", "agent".
    pub item_type: String,
    /// BTM identifier (e.g. "8.userkeymapping").
    pub identifier: String,
    /// The missing target (executable or app bundle) that makes this broken.
    pub missing_path: PathBuf,
    /// The registration file (a LaunchAgent plist) when present — the thing a
    /// user would remove to clear a legacy item.
    pub source: Option<PathBuf>,
    /// Whether the item is currently enabled.
    pub enabled: bool,
}

/// Result of a broken-login-items scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokenLoginItemsResult {
    /// Items whose target is missing.
    pub items: Vec<BrokenLoginItem>,
    /// Total BTM records inspected (for "N of M" reporting).
    pub total_scanned: usize,
}

/// One parsed `sfltool dumpbtm` record (raw, before brokenness is decided).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct BtmRecord {
    name: Option<String>,
    developer: Option<String>,
    item_type: Option<String>,
    identifier: Option<String>,
    /// `URL:` field as a filesystem path, when it is a `file://` URL.
    url_path: Option<PathBuf>,
    executable_path: Option<PathBuf>,
    enabled: bool,
}

impl BtmRecord {
    /// The path whose existence decides brokenness: the executable for legacy
    /// agents, else the app bundle / registration URL for developer items.
    fn target_path(&self) -> Option<&Path> {
        self.executable_path.as_deref().or(self.url_path.as_deref())
    }
}

/// Detector for broken (orphaned) login items.
#[derive(Clone)]
pub struct BrokenLoginItemsScanner {
    runner: Arc<dyn CommandRunner>,
}

impl Default for BrokenLoginItemsScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl BrokenLoginItemsScanner {
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct with a caller-supplied [`CommandRunner`] so unit tests can
    /// drive `sfltool dumpbtm` from a fixture without shelling out.
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        Self { runner }
    }

    /// Scan the BTM database for items whose target no longer exists.
    ///
    /// `sfltool dumpbtm` runs unprivileged and lists the current user's
    /// records; a failure to run is surfaced as an error rather than a silent
    /// empty result.
    pub fn scan(&self) -> Result<BrokenLoginItemsResult> {
        info!("Scanning Background Task Management database for broken login items");
        let output = self
            .runner
            .run("sfltool", &["dumpbtm"])
            .context("Failed to run 'sfltool dumpbtm'")?;

        if !output.success {
            anyhow::bail!("sfltool dumpbtm failed: {}", output.stderr_str());
        }

        Ok(Self::detect(&output.stdout_str(), |p| p.exists()))
    }

    /// Pure detection core: parse `dumpbtm` text and flag records whose target
    /// fails `exists`. `exists` is injectable so tests stay deterministic.
    fn detect(dump: &str, exists: impl Fn(&Path) -> bool) -> BrokenLoginItemsResult {
        let records = Self::parse(dump);
        let total_scanned = records.len();

        let items = records
            .into_iter()
            .filter_map(|rec| {
                let target = rec.target_path()?;
                if exists(target) {
                    return None;
                }
                let missing_path = target.to_path_buf();
                debug!("Broken login item: target {:?} missing", missing_path);
                Some(BrokenLoginItem {
                    name: rec
                        .name
                        .clone()
                        .or_else(|| rec.identifier.clone())
                        .unwrap_or_else(|| "Unknown".to_string()),
                    developer: rec.developer.clone(),
                    item_type: rec
                        .item_type
                        .clone()
                        .unwrap_or_else(|| "unknown".to_string()),
                    identifier: rec.identifier.clone().unwrap_or_default(),
                    missing_path,
                    // Only a `file://…plist` registration is a removable source.
                    source: rec
                        .url_path
                        .clone()
                        .filter(|p| p.extension().is_some_and(|e| e == "plist")),
                    enabled: rec.enabled,
                })
            })
            .collect();

        BrokenLoginItemsResult {
            items,
            total_scanned,
        }
    }

    /// Parse `sfltool dumpbtm` output into records. Each item is a `#N:` block
    /// of indented `Field: value` lines; `(null)` values become `None`.
    fn parse(dump: &str) -> Vec<BtmRecord> {
        let mut records: Vec<BtmRecord> = Vec::new();
        let mut current: Option<BtmRecord> = None;

        for line in dump.lines() {
            let trimmed = line.trim();

            // "#3:" starts a new item block.
            if Self::is_item_header(trimmed) {
                if let Some(rec) = current.take() {
                    records.push(rec);
                }
                current = Some(BtmRecord::default());
                continue;
            }

            let Some(rec) = current.as_mut() else {
                continue;
            };
            let Some((key, value)) = trimmed.split_once(':') else {
                continue;
            };
            let value = value.trim();
            let value = if value == "(null)" || value.is_empty() {
                None
            } else {
                Some(value)
            };

            match key.trim() {
                "Name" => rec.name = value.map(str::to_string),
                "Developer Name" => rec.developer = value.map(str::to_string),
                "Type" => {
                    // "legacy agent (0x10008)" -> "legacy agent"
                    rec.item_type =
                        value.map(|v| v.split('(').next().unwrap_or(v).trim().to_string());
                }
                "Identifier" => rec.identifier = value.map(str::to_string),
                "Disposition" => {
                    // "[enabled, allowed, not notified] (0x3)" — "disabled"
                    // does not contain "enabled", so this cleanly distinguishes.
                    rec.enabled = value.is_some_and(|v| v.contains("enabled"));
                }
                "URL" => rec.url_path = value.and_then(Self::file_url_to_path),
                "Executable Path" => rec.executable_path = value.map(PathBuf::from),
                _ => {}
            }
        }

        if let Some(rec) = current.take() {
            records.push(rec);
        }
        records
    }

    /// True for a `#<digits>:` item-block header.
    fn is_item_header(line: &str) -> bool {
        line.strip_prefix('#')
            .and_then(|r| r.strip_suffix(':'))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }

    /// Convert a `file:///path` URL to a filesystem path; ignore other schemes.
    ///
    /// BTM emits **percent-encoded** URLs (`/Applications/Pixelmator%20Pro.app`),
    /// so the path must be decoded before any `exists()` check — otherwise every
    /// app with a space (or other special char) in its path looks missing and is
    /// falsely reported broken.
    fn file_url_to_path(url: &str) -> Option<PathBuf> {
        url.strip_prefix("file://").map(|p| {
            // Trim a trailing slash that BTM appends to bundle URLs.
            let p = p.strip_suffix('/').unwrap_or(p);
            PathBuf::from(Self::percent_decode(p))
        })
    }

    /// Minimal RFC 3986 percent-decoder (`%20` → space). Dependency-free; only
    /// `%XX` byte escapes are handled, which is all BTM produces. Invalid
    /// escapes are passed through verbatim.
    fn percent_decode(s: &str) -> String {
        let bytes = s.as_bytes();
        let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                if let (Some(h), Some(l)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
}

/// Hex digit → 0–15, or `None` for non-hex bytes.
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trimmed but representative `sfltool dumpbtm` dump:
    ///  #1 aggregate (no target) — must be ignored
    ///  #2 legacy agent, executable MISSING — broken
    ///  #3 developer app, URL exists (/bin) — healthy
    ///  #4 legacy agent, executable exists (/bin/sh) — healthy
    const FIXTURE: &str = r#"
========================
 Records for UID 501 : ABCD
========================

 ServiceManagement migrated: true

 Items:

 #1:
                 UUID: AAAA
                 Name: (null)
       Developer Name: (null)
                 Type: developer (0x20)
          Disposition: [disabled, allowed, not notified] (0x2)
           Identifier: Unknown Developer
                  URL: (null)

 #2:
                 UUID: BBBB
                 Name: userkeymapping
       Developer Name: (null)
                 Type: legacy agent (0x10008)
          Disposition: [enabled, allowed, not notified] (0x3)
           Identifier: 8.userkeymapping
                  URL: file:///Library/LaunchAgents/userkeymapping.plist
      Executable Path: /Users/Shared/bin/this-does-not-exist-xyz
           Generation: 0

 #3:
                 UUID: CCCC
                 Name: Healthy App
       Developer Name: Acme
                 Type: developer (0x20)
          Disposition: [enabled, allowed, not notified] (0x3)
           Identifier: com.acme.app
                  URL: file:///bin/

 #4:
                 UUID: DDDD
                 Name: shell-agent
                 Type: legacy agent (0x10008)
          Disposition: [disabled, allowed, not notified] (0x2)
           Identifier: 9.shell
                  URL: file:///Library/LaunchAgents/shell.plist
      Executable Path: /bin/sh

 #5:
                 UUID: EEEE
                 Name: Spacey App
                 Type: developer (0x20)
          Disposition: [enabled, allowed, not notified] (0x3)
           Identifier: com.spacey.app
                  URL: file:///Library/Application%20Support/
"#;

    #[test]
    fn detects_only_the_orphaned_item() {
        let result = BrokenLoginItemsScanner::detect(FIXTURE, |p| p.exists());

        assert_eq!(result.total_scanned, 5, "all five records parsed");
        assert_eq!(
            result.items.len(),
            1,
            "only the missing-executable item is broken"
        );

        let broken = &result.items[0];
        assert_eq!(broken.name, "userkeymapping");
        assert_eq!(broken.item_type, "legacy agent");
        assert_eq!(broken.identifier, "8.userkeymapping");
        assert_eq!(
            broken.missing_path,
            PathBuf::from("/Users/Shared/bin/this-does-not-exist-xyz")
        );
        assert!(broken.enabled);
    }

    #[test]
    fn broken_legacy_item_exposes_removable_plist_source() {
        let result = BrokenLoginItemsScanner::detect(FIXTURE, |p| p.exists());
        let broken = &result.items[0];
        assert_eq!(
            broken.source,
            Some(PathBuf::from("/Library/LaunchAgents/userkeymapping.plist")),
            "source plist is what a user removes to clear the legacy item"
        );
    }

    #[test]
    fn aggregate_record_without_target_is_skipped() {
        // #1 has URL (null) and no executable path → cannot be broken.
        let result = BrokenLoginItemsScanner::detect(FIXTURE, |_| false);
        // With everything "missing", #2–#5 have targets and are broken, but
        // #1 (no target) is still skipped.
        assert!(
            result
                .items
                .iter()
                .all(|i| i.identifier != "Unknown Developer"),
            "targetless aggregate record never reported"
        );
        assert_eq!(result.items.len(), 4, "the four records WITH targets");
    }

    #[test]
    fn healthy_items_with_existing_targets_are_not_flagged() {
        let result = BrokenLoginItemsScanner::detect(FIXTURE, |p| p.exists());
        assert!(
            result
                .items
                .iter()
                .all(|i| i.name != "Healthy App" && i.name != "shell-agent"),
            "items whose target exists must not be reported"
        );
    }

    #[test]
    fn percent_encoded_existing_path_is_not_falsely_flagged() {
        // Regression: BTM URLs are percent-encoded. "Spacey App" targets
        // /Library/Application%20Support which exists once decoded — without
        // decoding it looks missing and is wrongly reported broken (the live
        // bug that flagged 4 installed apps as orphaned).
        let result = BrokenLoginItemsScanner::detect(FIXTURE, |p| p.exists());
        assert!(
            result.items.iter().all(|i| i.name != "Spacey App"),
            "a percent-encoded path that exists must not be flagged broken"
        );
    }

    #[test]
    fn percent_decode_handles_escapes_and_passthrough() {
        assert_eq!(
            BrokenLoginItemsScanner::percent_decode("Pixelmator%20Pro"),
            "Pixelmator Pro"
        );
        assert_eq!(
            BrokenLoginItemsScanner::percent_decode("/no/escapes/here"),
            "/no/escapes/here"
        );
        // Invalid escape is passed through verbatim.
        assert_eq!(BrokenLoginItemsScanner::percent_decode("100%"), "100%");
        assert_eq!(BrokenLoginItemsScanner::percent_decode("a%zzb"), "a%zzb");
    }

    #[test]
    fn empty_dump_yields_no_items() {
        let result = BrokenLoginItemsScanner::detect("", |_| true);
        assert_eq!(result.total_scanned, 0);
        assert!(result.items.is_empty());
    }

    #[test]
    fn file_url_to_path_strips_scheme_and_trailing_slash() {
        assert_eq!(
            BrokenLoginItemsScanner::file_url_to_path("file:///Applications/Foo.app/"),
            Some(PathBuf::from("/Applications/Foo.app"))
        );
        // Percent-encoded characters are decoded.
        assert_eq!(
            BrokenLoginItemsScanner::file_url_to_path("file:///Applications/Pixelmator%20Pro.app"),
            Some(PathBuf::from("/Applications/Pixelmator Pro.app"))
        );
        assert_eq!(
            BrokenLoginItemsScanner::file_url_to_path("https://x.com"),
            None
        );
    }

    #[test]
    fn scan_surfaces_runner_output_via_mock() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "sfltool" && args == ["dumpbtm"])
            .times(1)
            .named("sfltool dumpbtm")
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: FIXTURE.as_bytes().to_vec(),
                    stderr: Vec::new(),
                })
            });

        let scanner = BrokenLoginItemsScanner::with_runner(Arc::new(mock));
        let result = scanner.scan().unwrap();
        // Real filesystem: /bin/sh and /bin exist, the xyz path does not.
        assert_eq!(result.items.len(), 1);
        assert_eq!(result.items[0].name, "userkeymapping");
    }
}
