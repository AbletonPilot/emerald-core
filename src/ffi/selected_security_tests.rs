use super::*;
use std::fs;

struct Quiet;
impl FfiProgressCallback for Quiet {
    fn on_progress(&self, _: FfiProgressInfo) {}
}

fn token() -> String {
    ["gh", "p_"].concat() + "aB3dE5fG7hJ9kL1mN2pQ4rS6tU8vW0xYz1Q2"
}

fn registered(
    files: &[(&str, String)],
) -> (tempfile::TempDir, std::sync::Arc<EmeraldEngine>, String) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    for (path, content) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let engine = std::sync::Arc::new(EmeraldEngine::new());
    let authority = engine
        .register_selected_root(root.canonicalize().unwrap().display().to_string())
        .unwrap()
        .authority_id;
    (temp, engine, authority)
}

#[test]
fn registered_folder_scan_crosses_ffi_with_masked_values_only() {
    let (_temp, engine, authority) = registered(&[
        ("app.toml", format!("token = \"{}\"\n", token())),
        ("tests/sample.toml", format!("token = \"{}\"\n", token())),
        ("Cargo.lock", "version = 3\n\n[[package]]\nname = \"time\"\nversion = \"0.1.43\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n".into()),
    ]);
    let report = engine
        .scan_project_security_selected_root(authority, Box::new(Quiet), &CancellationToken::new())
        .unwrap();
    assert_eq!(report.findings.len(), 2);
    assert_eq!(report.findings[0].masked_value, "ghp_••••");
    assert!(!report.findings[0].test_code);
    assert_eq!(report.findings[1].path, "tests/sample.toml");
    assert!(report.findings[1].test_code);
    assert_eq!(report.findings[1].severity, FfiSecuritySeverity::Low);
    assert!(!format!("{report:?}").contains(&token()[4..]));
    assert_eq!(report.packages.len(), 1);
    assert_eq!(
        report.lockfiles,
        [FfiSecurityLockfile {
            path: "Cargo.lock".into(),
            state: FfiSecurityLockfileState::Read {
                packages: 1,
                unpinned: 0
            }
        }]
    );
}

#[test]
fn unknown_authority_is_denied_without_a_path() {
    let engine = EmeraldEngine::new();
    let error = engine
        .scan_project_security_selected_root(
            "missing".into(),
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap_err();
    assert!(
        matches!(error, EmeraldError::PermissionDenied { .. }),
        "{error:?}"
    );
}

#[test]
fn osv_round_trip_through_ffi_records() {
    let package = FfiSecurityPackage {
        ecosystem: "npm".into(),
        name: "lodash".into(),
        version: "4.17.20".into(),
        path: "web/package-lock.json".into(),
        line: 7,
    };
    let engine = EmeraldEngine::new();
    let batches = engine.security_osv_batches(vec![package.clone()]);
    assert_eq!(batches.len(), 1);
    let result = engine
        .security_osv_parse_batch(
            batches[0].queries.clone(),
            r#"{"results":[{"vulns":[{"id":"GHSA-35jh-r3h4-6jhm","modified":"x"}]}]}"#.into(),
        )
        .unwrap();
    let advisory = engine.security_osv_parse_vulnerability(
        r#"{"id":"GHSA-35jh-r3h4-6jhm","database_specific":{"severity":"HIGH"},"affected":[{"package":{"ecosystem":"npm","name":"lodash"},"ranges":[{"events":[{"introduced":"0"},{"fixed":"4.17.21"}]}]}]}"#.into(),
        "npm".into(),
        "lodash".into(),
        "4.17.20".into(),
    )
    .unwrap();
    let findings =
        engine.security_dependency_findings(vec![package], result.matches, vec![advisory]);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, FfiSecuritySeverity::High);
    assert_eq!(
        findings[0]
            .dependency
            .as_ref()
            .unwrap()
            .fixed_version
            .as_deref(),
        Some("4.17.21")
    );
    assert!(engine
        .security_osv_parse_batch(vec![], "not json".into())
        .is_err());
}
