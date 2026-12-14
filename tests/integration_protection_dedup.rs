//! Integration tests for protection-scan result deduplication.
//!
//! Regression coverage for the final `(path, matched_rule)` aggregation in
//! [`MalwareScanner::scan_paths_with_depth`]. Two superficially similar cases
//! have different truth requirements:
//!
//!   1. A single path matching more than one built-in rule is distinct evidence
//!      and must retain one finding per canonical rule.
//!   2. Overlapping scan roots revisit the same path with the same rule, so the
//!      repeated exact logical key must collapse.
//!
//! Only exact logical keys collapse; path alone is not a finding identity.
//!
//! The scanner's public API only exposes `MalwareScanner::new()` (built-in
//! rules only) — no injection seam for custom rules — so these tests craft
//! filenames known to trigger specific built-in rules in
//! [`crate::protection::rules::load_builtin_rules`].

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use emerald_core::protection::MalwareScanner;
use tempfile::tempdir;

/// Filename that matches two distinct built-in rules via `FileNameContains`:
/// `OSX.Genieo` (substring "Genieo") and `OSX.InstallCore` (substring
/// "InstallCore"). Both distinct rule findings must survive aggregation.
const MULTI_RULE_NAME: &str = "GenieoInstallCore.dylib";

/// Filename matched by exactly one built-in rule (`OSX.Pirrit` via substring
/// "Pirrit"). The `.plist` extension is intentional — `check_launch_agent_label`
/// tries to parse it but returns false on empty contents, so only the
/// `FileNameContains` arm matches.
const SINGLE_RULE_NAME: &str = "Pirrit.plist";

fn write_empty(path: &PathBuf) {
    fs::write(path, b"").expect("write fixture");
}

fn write_executable_fixture(path: &PathBuf) {
    write_empty(path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(path).expect("fixture metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).expect("mark fixture executable");
    }
}

#[test]
fn single_path_matching_multiple_rules_preserves_each_canonical_rule() {
    let tmp = tempdir().expect("tempdir");
    let multi_match = tmp.path().join(MULTI_RULE_NAME);
    write_executable_fixture(&multi_match);

    let scanner = MalwareScanner::new();
    let result = scanner
        .scan_paths(&[tmp.path().to_path_buf()])
        .expect("scan_paths");

    let rules: HashSet<_> = result
        .threats
        .iter()
        .filter(|t| t.path == multi_match)
        .map(|t| t.matched_rule.as_str())
        .collect();

    assert_eq!(
        rules,
        HashSet::from(["OSX.Genieo", "OSX.InstallCore"]),
        "distinct canonical rules for {MULTI_RULE_NAME} must remain independently reviewable"
    );
}

#[test]
fn overlapping_scan_roots_do_not_duplicate_results() {
    let tmp = tempdir().expect("tempdir");
    let nested = tmp.path().join("nested");
    fs::create_dir_all(&nested).expect("mkdir");

    let threat_path = nested.join(SINGLE_RULE_NAME);
    write_executable_fixture(&threat_path);

    let scanner = MalwareScanner::new();

    // Pass the parent AND the nested dir — WalkDir visits the same file twice.
    let result = scanner
        .scan_paths(&[tmp.path().to_path_buf(), nested.clone()])
        .expect("scan_paths");

    let hits = result
        .threats
        .iter()
        .filter(|t| t.path == threat_path)
        .count();

    assert_eq!(
        hits, 1,
        "overlapping scan roots must dedup; threats={:?}",
        result.threats
    );
}

#[test]
fn all_result_path_and_rule_keys_are_unique() {
    let tmp = tempdir().expect("tempdir");
    let a = tmp.path().join(MULTI_RULE_NAME);
    let b = tmp.path().join(SINGLE_RULE_NAME);
    let c = tmp.path().join("ConduitSearch.dylib"); // matches OSX.Conduit
    let d = tmp.path().join("benign_file.txt"); // matches nothing

    for path in [&a, &b, &c] {
        write_executable_fixture(path);
    }
    write_empty(&d);

    let scanner = MalwareScanner::new();
    let result = scanner
        .scan_paths(&[tmp.path().to_path_buf()])
        .expect("scan_paths");

    let unique: HashSet<_> = result
        .threats
        .iter()
        .map(|t| (&t.path, t.matched_rule.as_str()))
        .collect();
    assert_eq!(
        unique.len(),
        result.threats.len(),
        "scan result contains duplicate logical finding keys: {:#?}",
        result.threats
    );
    assert_eq!(result.threats.len(), 4);
    assert!(unique.contains(&(&a, "OSX.Genieo")));
    assert!(unique.contains(&(&a, "OSX.InstallCore")));

    // Benign file must NOT appear (negative control).
    assert!(
        result.threats.iter().all(|t| t.path != d),
        "benign file should not be in threats list"
    );
}
