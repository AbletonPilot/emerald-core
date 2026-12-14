use super::*;

fn locked(ecosystem: &str, name: &str, version: &str, path: &str, line: u32) -> LockedPackage {
    LockedPackage {
        ecosystem: ecosystem.into(),
        name: name.into(),
        version: version.into(),
        path: path.into(),
        line,
    }
}

fn query(ecosystem: &str, name: &str, version: &str) -> Query {
    Query {
        ecosystem: ecosystem.into(),
        name: name.into(),
        version: version.into(),
    }
}

#[test]
fn body_holds_only_ecosystem_name_and_version() {
    let packages = [
        locked(
            "npm",
            "lodash",
            "4.17.20",
            "secret-project/web/package-lock.json",
            12,
        ),
        locked(
            "npm",
            "lodash",
            "4.17.20",
            "secret-project/api/package-lock.json",
            40,
        ),
        locked(
            "crates.io",
            "time",
            "0.1.43",
            "secret-project/Cargo.lock",
            8,
        ),
    ];
    let batches = batches(&packages);
    assert_eq!(batches.len(), 1);
    assert_eq!(
        batches[0].body,
        r#"{"queries":[{"package":{"ecosystem":"crates.io","name":"time"},"version":"0.1.43"},{"package":{"ecosystem":"npm","name":"lodash"},"version":"4.17.20"}]}"#
    );
    for leaked in ["secret-project", "package-lock", "Cargo.lock", "12", "40"] {
        assert!(
            !batches[0].body.contains(leaked),
            "{leaked} must not be sent"
        );
    }
}

#[test]
fn a_thousand_queries_per_request() {
    let packages: Vec<_> = (0..2_500)
        .map(|i| locked("npm", &format!("p{i}"), "1.0.0", "a/package-lock.json", 1))
        .collect();
    let sizes: Vec<usize> = batches(&packages).iter().map(|b| b.queries.len()).collect();
    assert_eq!(sizes, [1_000, 1_000, 500]);
}

#[test]
fn batch_results_map_back_to_queries_and_carry_page_tokens() {
    let queries = [
        query("npm", "a", "1.0.0"),
        query("npm", "b", "2.0.0"),
        query("PyPI", "c", "3.0.0"),
    ];
    let response = r#"{"results":[
        {"vulns":[{"id":"GHSA-aaaa","modified":"2026-01-01T00:00:00Z"}]},
        {},
        {"vulns":[{"id":"PYSEC-1","modified":"x"}],"next_page_token":"tok"}]}"#;
    let result = parse_batch(&queries, response).unwrap();
    assert_eq!(
        result.matches,
        [
            (queries[0].clone(), vec!["GHSA-aaaa".to_string()]),
            (queries[2].clone(), vec!["PYSEC-1".to_string()])
        ]
    );
    let next = result.next.unwrap();
    assert_eq!(next.queries, [queries[2].clone()]);
    assert_eq!(
        next.body,
        r#"{"queries":[{"package":{"ecosystem":"PyPI","name":"c"},"version":"3.0.0","page_token":"tok"}]}"#
    );
}

#[test]
fn a_short_or_broken_response_is_an_error() {
    let queries = [query("npm", "a", "1.0.0"), query("npm", "b", "1.0.0")];
    assert!(parse_batch(&queries, r#"{"results":[{}]}"#).is_err());
    assert!(parse_batch(&queries, "<html>").is_err());
}

#[test]
fn vulnerability_severity_and_the_nearest_fix() {
    let body = r#"{"id":"GHSA-x","database_specific":{"severity":"HIGH"},
      "affected":[
        {"package":{"ecosystem":"npm","name":"other"},"ranges":[{"events":[{"introduced":"0"},{"fixed":"9.9.9"}]}]},
        {"package":{"ecosystem":"npm","name":"lodash"},"ranges":[
          {"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"4.17.12"}]},
          {"type":"SEMVER","events":[{"introduced":"4.17.13"},{"fixed":"4.17.21"}]},
          {"type":"SEMVER","events":[{"introduced":"5.0.0"},{"fixed":"5.0.1"}]}]}]}"#;
    let advisory = parse_vulnerability(body, "npm", "lodash", "4.17.20").unwrap();
    assert_eq!(
        advisory,
        Advisory {
            id: "GHSA-x".into(),
            severity: Severity::High,
            fixed_version: Some("4.17.21".into())
        }
    );
    let unlabeled = parse_vulnerability(
        r#"{"id":"RUSTSEC-1","affected":[]}"#,
        "crates.io",
        "time",
        "0.1.43",
    )
    .unwrap();
    assert_eq!(unlabeled.severity, Severity::NeedsReview);
    assert_eq!(unlabeled.fixed_version, None);
}

#[test]
fn one_finding_per_locked_package_with_worst_severity_and_highest_fix() {
    let packages = [
        locked("npm", "lodash", "4.17.20", "web/package-lock.json", 12),
        locked("npm", "safe", "1.0.0", "web/package-lock.json", 30),
    ];
    let matches = [(
        query("npm", "lodash", "4.17.20"),
        vec![
            "GHSA-low".to_string(),
            "GHSA-high".to_string(),
            "GHSA-unknown".to_string(),
        ],
    )];
    let advisories = [
        Advisory {
            id: "GHSA-low".into(),
            severity: Severity::Low,
            fixed_version: Some("4.17.21".into()),
        },
        Advisory {
            id: "GHSA-high".into(),
            severity: Severity::High,
            fixed_version: Some("4.17.19".into()),
        },
    ];
    let found = findings(&packages, &matches, &advisories);
    assert_eq!(found.len(), 1);
    let finding = &found[0];
    assert_eq!(finding.category, Category::Dependency);
    assert_eq!(finding.severity, Severity::High);
    assert_eq!(finding.rule_id, "GHSA-high, GHSA-low, GHSA-unknown");
    assert_eq!(
        (finding.path.as_str(), finding.line),
        ("web/package-lock.json", 12)
    );
    assert_eq!(finding.evidence, "lodash@4.17.20");
    assert_eq!(
        finding
            .dependency
            .as_ref()
            .unwrap()
            .fixed_version
            .as_deref(),
        Some("4.17.21")
    );
}

#[test]
fn ids_without_details_stay_needs_review() {
    let packages = [locked("Go", "golang.org/x/net", "0.7.0", "go.mod", 6)];
    let matches = [(
        query("Go", "golang.org/x/net", "0.7.0"),
        vec!["GO-2023-1".to_string()],
    )];
    assert_eq!(
        findings(&packages, &matches, &[])[0].severity,
        Severity::NeedsReview
    );
}

#[test]
fn a_lockfile_in_test_data_is_test_code() {
    let packages = [
        locked(
            "npm",
            "lodash",
            "4.17.20",
            "fixtures/web/package-lock.json",
            9,
        ),
        locked("npm", "lodash", "4.17.20", "web/package-lock.json", 9),
    ];
    let matches = [(
        query("npm", "lodash", "4.17.20"),
        vec!["GHSA-1".to_string()],
    )];
    let advisories = [Advisory {
        id: "GHSA-1".into(),
        severity: Severity::High,
        fixed_version: Some("4.17.21".into()),
    }];
    let found = findings(&packages, &matches, &advisories);
    assert_eq!(found[0].path, "web/package-lock.json");
    assert!(!found[0].test_code);
    assert_eq!(found[0].severity, Severity::High);
    assert_eq!(found[1].path, "fixtures/web/package-lock.json");
    assert!(found[1].test_code);
    assert_eq!(found[1].severity, Severity::Medium);
    assert_eq!(found[1].false_positive, Likelihood::High);
}
