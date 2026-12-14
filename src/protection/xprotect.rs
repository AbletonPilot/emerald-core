//! Apple XProtect plist parser
//!
//! Parses `/Library/Apple/System/Library/CoreServices/XProtect.bundle/Contents/Resources/XProtect.plist`
//! (or the legacy `/System/...` location) into structured rules. The modern XProtect plist format
//! is an array of detection dictionaries keyed by:
//! - `Description` — threat family name (e.g. `OSX.Bundlore.D`)
//! - `LaunchServices.LSItemContentType` — Uniform Type Identifier filter
//! - `Matches` — array of byte-pattern match dictionaries (`MatchFile` + `MatchType` + `Pattern`)
//!
//! Apple's current plist does not expose bundle IDs or SHA-256 hashes directly — those live in
//! the adjacent `XProtect.yara` file. This parser extracts what the plist does provide so we can
//! (a) surface Apple's current threat coverage, and (b) cross-reference with our built-in rules.

use std::path::{Path, PathBuf};

use plist::Value;
use tracing::debug;

/// Standard on-disk locations for the XProtect plist, newest first.
pub const XPROTECT_PLIST_PATHS: &[&str] = &[
    "/Library/Apple/System/Library/CoreServices/XProtect.bundle/Contents/Resources/XProtect.plist",
    "/System/Library/CoreServices/XProtect.bundle/Contents/Resources/XProtect.plist",
];

/// A single XProtect detection rule parsed from the system plist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XProtectRule {
    /// Threat identifier — Apple's internal name (e.g. `OSX.Bundlore.D`).
    pub description: String,
    /// Uniform Type Identifier the rule applies to (e.g. `com.apple.application-bundle`).
    /// `None` when the plist entry omits `LaunchServices.LSItemContentType`.
    pub content_type: Option<String>,
    /// Number of byte-pattern matches declared by the rule.
    pub match_count: usize,
}

/// Errors produced while locating or parsing the XProtect plist.
#[derive(Debug, thiserror::Error)]
pub enum XProtectError {
    #[error("XProtect plist not found on this system")]
    NotFound,
    #[error("failed to read XProtect plist: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse XProtect plist: {0}")]
    Parse(#[from] plist::Error),
    #[error("unexpected XProtect plist structure: {0}")]
    Structure(String),
}

/// Locate the first existing XProtect plist on disk.
#[must_use]
pub fn locate_xprotect_plist() -> Option<PathBuf> {
    XPROTECT_PLIST_PATHS
        .iter()
        .map(Path::new)
        .find(|p| p.exists())
        .map(Path::to_path_buf)
}

/// Parse XProtect plist bytes into structured rules.
///
/// The plist's root must be an array; non-array roots are rejected rather than silently treated
/// as empty so caller logs capture genuinely malformed data.
pub fn parse_xprotect_plist(bytes: &[u8]) -> Result<Vec<XProtectRule>, XProtectError> {
    let value: Value = plist::from_bytes(bytes)?;
    let Value::Array(entries) = value else {
        return Err(XProtectError::Structure(
            "root element is not an array".into(),
        ));
    };

    let rules = entries
        .into_iter()
        .filter_map(|entry| match entry {
            Value::Dictionary(dict) => Some(dict),
            _ => None,
        })
        .filter_map(|dict| {
            let description = dict
                .get("Description")
                .and_then(Value::as_string)?
                .to_string();

            let content_type = dict
                .get("LaunchServices")
                .and_then(Value::as_dictionary)
                .and_then(|ls| ls.get("LSItemContentType"))
                .and_then(Value::as_string)
                .map(str::to_string);

            let match_count = dict
                .get("Matches")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);

            Some(XProtectRule {
                description,
                content_type,
                match_count,
            })
        })
        .collect();

    Ok(rules)
}

/// Read and parse the system XProtect plist.
pub fn load_xprotect_rules() -> Result<Vec<XProtectRule>, XProtectError> {
    let path = locate_xprotect_plist().ok_or(XProtectError::NotFound)?;
    let bytes = std::fs::read(&path)?;
    debug!(
        "Parsing XProtect plist at {} ({} bytes)",
        path.display(),
        bytes.len()
    );
    parse_xprotect_plist(&bytes)
}

/// Return the set of threat families Apple currently covers via XProtect.
///
/// Useful for cross-referencing with our built-in rules — if Apple already detects a family,
/// we can deprioritize our own heuristics or mark coverage as "redundant with XProtect".
#[must_use]
pub fn xprotect_covered_families(rules: &[XProtectRule]) -> Vec<&str> {
    let mut families: Vec<&str> = rules
        .iter()
        .map(|r| {
            // Strip trailing variant suffix ("OSX.Bundlore.D" -> "OSX.Bundlore")
            r.description
                .rsplit_once('.')
                .map_or(r.description.as_str(), |(base, _)| base)
        })
        .collect();
    families.sort_unstable();
    families.dedup();
    families
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<array>
  <dict>
    <key>Description</key>
    <string>OSX.Bundlore.D</string>
    <key>LaunchServices</key>
    <dict>
      <key>LSItemContentType</key>
      <string>com.apple.application-bundle</string>
    </dict>
    <key>Matches</key>
    <array>
      <dict>
        <key>MatchType</key>
        <string>Match</string>
        <key>Pattern</key>
        <string>46617364554153</string>
      </dict>
      <dict>
        <key>MatchType</key>
        <string>Match</string>
        <key>Pattern</key>
        <string>20006500630068006F</string>
      </dict>
    </array>
  </dict>
  <dict>
    <key>Description</key>
    <string>OSX.Genieo.A</string>
    <key>Matches</key>
    <array>
      <dict>
        <key>MatchType</key>
        <string>Match</string>
        <key>Pattern</key>
        <string>DEADBEEF</string>
      </dict>
    </array>
  </dict>
  <dict>
    <key>Description</key>
    <string>OSX.Genieo.B</string>
    <key>LaunchServices</key>
    <dict>
      <key>LSItemContentType</key>
      <string>public.unix-executable</string>
    </dict>
    <key>Matches</key>
    <array/>
  </dict>
</array>
</plist>
"#;

    #[test]
    fn parses_plist_into_rules() {
        let rules = parse_xprotect_plist(FIXTURE.as_bytes()).expect("parse");
        assert_eq!(rules.len(), 3);

        let bundlore = &rules[0];
        assert_eq!(bundlore.description, "OSX.Bundlore.D");
        assert_eq!(
            bundlore.content_type.as_deref(),
            Some("com.apple.application-bundle")
        );
        assert_eq!(bundlore.match_count, 2);
    }

    #[test]
    fn content_type_optional_when_missing() {
        let rules = parse_xprotect_plist(FIXTURE.as_bytes()).expect("parse");
        let genieo_a = rules
            .iter()
            .find(|r| r.description == "OSX.Genieo.A")
            .unwrap();
        assert!(genieo_a.content_type.is_none());
        assert_eq!(genieo_a.match_count, 1);
    }

    #[test]
    fn empty_matches_array_is_zero_count() {
        let rules = parse_xprotect_plist(FIXTURE.as_bytes()).expect("parse");
        let genieo_b = rules
            .iter()
            .find(|r| r.description == "OSX.Genieo.B")
            .unwrap();
        assert_eq!(genieo_b.match_count, 0);
        assert_eq!(
            genieo_b.content_type.as_deref(),
            Some("public.unix-executable")
        );
    }

    #[test]
    fn rejects_non_array_root() {
        let bad = br#"<?xml version="1.0"?><plist version="1.0"><dict><key>foo</key><string>bar</string></dict></plist>"#;
        let err = parse_xprotect_plist(bad).unwrap_err();
        assert!(matches!(err, XProtectError::Structure(_)));
    }

    #[test]
    fn rejects_malformed_plist() {
        let bad = b"not a plist at all";
        let err = parse_xprotect_plist(bad).unwrap_err();
        assert!(matches!(err, XProtectError::Parse(_)));
    }

    #[test]
    fn skips_non_dictionary_entries() {
        let mixed = r#"<?xml version="1.0"?>
<plist version="1.0">
<array>
  <string>not-a-rule</string>
  <dict>
    <key>Description</key>
    <string>OSX.Test.A</string>
    <key>Matches</key>
    <array/>
  </dict>
  <integer>42</integer>
</array>
</plist>"#;
        let rules = parse_xprotect_plist(mixed.as_bytes()).expect("parse");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].description, "OSX.Test.A");
    }

    #[test]
    fn skips_dict_without_description() {
        let no_desc = r#"<?xml version="1.0"?>
<plist version="1.0">
<array>
  <dict>
    <key>Matches</key>
    <array/>
  </dict>
  <dict>
    <key>Description</key>
    <string>OSX.Valid</string>
    <key>Matches</key>
    <array/>
  </dict>
</array>
</plist>"#;
        let rules = parse_xprotect_plist(no_desc.as_bytes()).expect("parse");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].description, "OSX.Valid");
    }

    #[test]
    fn covered_families_strips_variant_suffix_and_dedups() {
        let rules = parse_xprotect_plist(FIXTURE.as_bytes()).expect("parse");
        let families = xprotect_covered_families(&rules);
        assert_eq!(families, vec!["OSX.Bundlore", "OSX.Genieo"]);
    }

    #[test]
    fn covered_families_handles_single_segment_description() {
        let rules = vec![
            XProtectRule {
                description: "Unclassified".into(),
                content_type: None,
                match_count: 0,
            },
            XProtectRule {
                description: "OSX.Foo.A".into(),
                content_type: None,
                match_count: 0,
            },
        ];
        let families = xprotect_covered_families(&rules);
        assert_eq!(families, vec!["OSX.Foo", "Unclassified"]);
    }

    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "layer-b: reads the current macOS XProtect system plist"]
    fn loads_real_system_plist_when_present() {
        // Integration-style smoke test: on a real macOS host we expect the plist to be present
        // and parse cleanly. Skip silently if not — this keeps CI/sandboxed hosts happy.
        let Some(path) = locate_xprotect_plist() else {
            return;
        };
        let bytes = std::fs::read(&path).expect("read system plist");
        let rules = parse_xprotect_plist(&bytes).expect("parse system plist");
        assert!(
            !rules.is_empty(),
            "system XProtect plist parsed to zero rules — format drift?"
        );
        // Sanity: descriptions should look like OSX.* identifiers.
        let osx_like = rules
            .iter()
            .filter(|r| r.description.starts_with("OSX."))
            .count();
        assert!(osx_like > 0, "no OSX.* descriptions found in system plist");
    }
}
