//! Integration tests for plist parsing robustness.
//!
//! Regression coverage for §5.3 "`integration_plist.rs` — plist 파서
//! robustness" and §0.3 BUG-MED about regex-based plist extraction.
//!
//! Surface
//! -------
//! `emerald_core::utils::plist::extract_plist_value` is a substring-based
//! XML plist reader used throughout the codebase (updater, uninstaller,
//! scanner, protection). It is NOT a general-purpose XML parser — we
//! control the attack surface by (a) rejecting keys with XML special
//! chars, and (b) matching only `<key>…</key>` + `<string>…</string>`
//! tag pairs.
//!
//! This integration suite stresses the parser with adversarial and
//! "real-world ugly" plist shapes that past regressions have produced
//! or that attackers could craft. Each test documents the attack
//! surface it covers.

use std::fs;
use std::path::PathBuf;

use emerald_core::utils::plist::{extract_plist_value, read_plist_key};
use tempfile::TempDir;

// ────────────────────────────────────────────────────────────
// Security — malicious keys must not inject tags or crash
// ────────────────────────────────────────────────────────────

#[test]
fn key_with_xml_special_chars_is_rejected() {
    let plist = r"<dict>
    <key>CFBundleIdentifier</key>
    <string>com.test</string>
</dict>";

    // Injection probes: each contains a character that would let a
    // naive `format!("<key>{}</key>")` break out of the key context.
    for attack in [
        "Bundle<key>",
        "Bundle>key",
        "Bundle&amp;key",
        "</key><string>pwned</string><key>Real",
    ] {
        assert_eq!(
            extract_plist_value(plist, attack),
            None,
            "key {attack:?} must be rejected"
        );
    }
}

#[test]
fn injected_string_tag_in_key_value_is_not_confused() {
    // A plist where a preceding string legitimately contains the text
    // "</key><string>bad" — the parser must not pick that up when
    // asked for a different key.
    let plist = r"<dict>
    <key>DecoyKey</key>
    <string>&lt;key&gt;CFBundleIdentifier&lt;/key&gt;&lt;string&gt;spoofed&lt;/string&gt;</string>
    <key>CFBundleIdentifier</key>
    <string>com.real.app</string>
</dict>";

    assert_eq!(
        extract_plist_value(plist, "CFBundleIdentifier"),
        Some("com.real.app".to_string()),
        "escaped XML inside another string must not hijack the lookup"
    );
}

// ────────────────────────────────────────────────────────────
// Robustness — malformed / truncated inputs do not panic
// ────────────────────────────────────────────────────────────

#[test]
fn unterminated_string_tag_returns_none() {
    let plist = r"<dict>
    <key>CFBundleIdentifier</key>
    <string>com.unterm";
    // No closing </string> — must return None, not panic.
    assert_eq!(extract_plist_value(plist, "CFBundleIdentifier"), None);
}

#[test]
fn no_string_tag_after_key_returns_none() {
    let plist = r"<dict>
    <key>CFBundleIdentifier</key>
    <integer>42</integer>
</dict>";
    // Integer value — extract_plist_value only matches <string>.
    assert_eq!(extract_plist_value(plist, "CFBundleIdentifier"), None);
}

#[test]
fn arbitrary_binary_bytes_do_not_panic() {
    // Random-looking binary content. Must not panic on UTF-8
    // boundaries (extract_plist_value takes &str, but read_plist_key
    // tolerates read_to_string failures).
    let plist_bytes: Vec<u8> = (0u8..=255).collect();

    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("binary.plist");
    fs::write(&path, &plist_bytes).expect("write fixture");

    // Must return None (neither XML nor a valid binary plist for plutil).
    // Crucially must not panic or hang.
    let got = read_plist_key(&path, "CFBundleIdentifier");
    assert!(got.is_none(), "random bytes should not extract a key");
}

#[test]
fn very_long_value_is_extracted() {
    // Ensure the substring scan handles values that are multiple kB
    // long — regressions have truncated at fixed buffer sizes.
    let long_value: String = "A".repeat(8192);
    let plist = format!(
        r"<dict>
    <key>BigKey</key>
    <string>{long_value}</string>
</dict>",
    );

    let got = extract_plist_value(&plist, "BigKey").expect("long value must parse");
    assert_eq!(got.len(), 8192);
    assert!(got.chars().all(|c| c == 'A'));
}

#[test]
fn empty_file_returns_none() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("empty.plist");
    fs::write(&path, b"").expect("write empty file");

    assert!(read_plist_key(&path, "CFBundleIdentifier").is_none());
}

// ────────────────────────────────────────────────────────────
// Real-world shapes — typical Apple / Sparkle plist idioms
// ────────────────────────────────────────────────────────────

#[test]
fn sparkle_style_plist_extracts_feed_url() {
    // Mimics the Sparkle keys the updater depends on.
    let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.example.app</string>
    <key>CFBundleName</key>
    <string>Example</string>
    <key>CFBundleShortVersionString</key>
    <string>2.4.1</string>
    <key>SUFeedURL</key>
    <string>https://updates.example.com/appcast.xml</string>
    <key>SUPublicEDKey</key>
    <string>rOYdwKIbuhG2y9wMw7QmF4U6n3GwjGSWAzfB6rzM4XQ=</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
</dict>
</plist>"#;

    assert_eq!(
        extract_plist_value(plist, "CFBundleIdentifier"),
        Some("com.example.app".to_string())
    );
    assert_eq!(
        extract_plist_value(plist, "SUFeedURL"),
        Some("https://updates.example.com/appcast.xml".to_string())
    );
    assert_eq!(
        extract_plist_value(plist, "SUPublicEDKey").map(|s| s.len()),
        Some(44) // 32-byte Ed25519 pubkey base64 → 44 chars
    );
}

#[test]
fn launchd_style_plist_extracts_label() {
    // LaunchAgent / LaunchDaemon plists use `<key>Label</key>`.
    let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.example.daemon</string>
    <key>ProgramArguments</key>
    <array>
        <string>/usr/local/bin/example-agent</string>
        <string>--flag</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>"#;

    assert_eq!(
        extract_plist_value(plist, "Label"),
        Some("com.example.daemon".to_string())
    );
    // The parser is substring-based: for an `<array>` value, the first
    // `<string>` inside the array (i.e. `ProgramArguments[0]`) is what
    // gets returned. MVCS-1.3 `parse_launch_agent_program` relies on
    // exactly this behaviour — test it explicitly rather than asserting
    // None, which would be a silent regression of the real contract.
    assert_eq!(
        extract_plist_value(plist, "ProgramArguments"),
        Some("/usr/local/bin/example-agent".to_string())
    );
    // `<true/>` has no `<string>` so it falls through to None.
    assert_eq!(extract_plist_value(plist, "RunAtLoad"), None);
}

// ────────────────────────────────────────────────────────────
// System — read a real macOS bundle Info.plist if available
// ────────────────────────────────────────────────────────────

#[test]
#[ignore = "layer-b: reads Info.plist files from applications installed by macOS"]
fn reads_real_system_info_plist() {
    // `Finder.app` is guaranteed to exist on any macOS install. If
    // this test ever fails on macOS, the parser has regressed on
    // real-world Apple plist content.
    let candidates = [
        "/System/Library/CoreServices/Finder.app/Contents/Info.plist",
        "/System/Applications/Utilities/Terminal.app/Contents/Info.plist",
    ];

    #[cfg(target_os = "macos")]
    {
        let mut found_any = false;
        for path in candidates {
            let p = PathBuf::from(path);
            if !p.exists() {
                continue;
            }
            found_any = true;

            let bundle_id = read_plist_key(&p, "CFBundleIdentifier");
            assert!(
                bundle_id.is_some(),
                "real macOS Info.plist at {path:?} should expose CFBundleIdentifier"
            );
            let id = bundle_id.unwrap();
            assert!(
                id.starts_with("com.apple."),
                "unexpected bundle id for Apple app at {path:?}: {id}"
            );
        }
        assert!(
            found_any,
            "no Apple system app Info.plist was readable — test fixture assumption broke"
        );
    }

    #[cfg(not(target_os = "macos"))]
    {
        // Not macOS — path doesn't exist, parser must return None.
        let p = PathBuf::from(candidates[0]);
        assert_eq!(read_plist_key(&p, "CFBundleIdentifier"), None);
    }
}

// ────────────────────────────────────────────────────────────
// Binary plist fallback via plutil
// ────────────────────────────────────────────────────────────

#[cfg(target_os = "macos")]
#[test]
fn binary_plist_is_parsed_via_plutil_fallback() {
    use std::process::Command;

    // Write an XML plist, then convert to binary via plutil, then
    // verify read_plist_key still extracts the value through the
    // plutil fallback path.
    let tmp = TempDir::new().expect("tempdir");
    let xml_path = tmp.path().join("src.plist");
    let bin_path = tmp.path().join("dst.plist");

    fs::write(
        &xml_path,
        r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.binary.fixture</string>
    <key>CFBundleName</key>
    <string>BinaryFixture</string>
</dict>
</plist>"#,
    )
    .expect("write xml fixture");

    let out = Command::new("plutil")
        .args(["-convert", "binary1", "-o"])
        .arg(&bin_path)
        .arg(&xml_path)
        .output()
        .expect("invoke plutil");

    assert!(
        out.status.success(),
        "plutil -convert binary1 failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Binary plist starts with "bplist" magic.
    let magic = fs::read(&bin_path).expect("read binary plist")[..6].to_vec();
    assert_eq!(&magic, b"bplist", "fixture is not actually binary plist");

    // Now read via the fallback.
    let got = read_plist_key(&bin_path, "CFBundleIdentifier");
    assert_eq!(got, Some("com.binary.fixture".to_string()));

    let name = read_plist_key(&bin_path, "CFBundleName");
    assert_eq!(name, Some("BinaryFixture".to_string()));
}
