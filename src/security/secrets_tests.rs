//! Fake secrets are assembled at run time from fragments so this file never
//! holds a token shape that secret scanners (or our own rules) would flag.
use super::*;

const ALNUM: &[u8] = b"aB3dE5fG7hJ9kL1mN2pQ4rS6tU8vW0xY";
const UPPER32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn fake(alphabet: &[u8], len: usize, seed: usize) -> String {
    (0..len)
        .map(|i| alphabet[(i * 7 + seed * 3 + i / 3) % alphabet.len()] as char)
        .collect()
}

fn github_token() -> String {
    ["gh", "p_"].concat() + &fake(ALNUM, 36, 1)
}

fn scan(path: &str, text: &str) -> Vec<SecretMatch> {
    rules()
        .expect("embedded rules compile")
        .scan(path, text.as_bytes())
}

fn ids(found: &[SecretMatch]) -> Vec<&str> {
    found.iter().map(|m| m.rule_id).collect()
}

#[test]
fn every_upstream_rule_compiles_in_ascii_mode() {
    let rules = rules().expect("all 222 Gitleaks rules and allowlists compile");
    assert_eq!(rules.rule_count(), 222);
}

#[test]
fn only_the_four_brace_patterns_differ_from_upstream() {
    for patched in [
        r"'''^\$(?:\d+|\{\d+})$'''",
        r"'''^\$\{(?:[A-Z_]+|[a-z_]+)}$'''",
        r"\$?\{\{[^}]+}}",
        r"import[ \t]+\{[ \t\w,]+}",
    ] {
        assert!(RULES_TOML.contains(patched), "missing patch {patched}");
    }
    for upstream in [r"|{\d+})$", r"^\${(", r"\$?{{[^}]+}}", r"import[ \t]+{["] {
        assert!(!RULES_TOML.contains(upstream), "unpatched {upstream}");
    }
}

#[test]
fn github_token_is_found_with_its_line_and_span() {
    let token = github_token();
    let text = format!("# settings\ntoken = \"{token}\"\n");
    let found = scan("config/settings.toml", &text);
    assert_eq!(ids(&found), ["github-pat"]);
    let (start, end) = found[0].span.unwrap();
    assert_eq!(&text[start..end], token);
    assert_eq!(found[0].line, 2);
}

#[test]
fn secret_group_narrows_an_aws_key() {
    let key = ["AK", "IA"].concat() + &fake(UPPER32, 16, 2);
    let text = format!("aws_access_key_id={key}\n");
    let found = scan(".env", &text);
    assert!(
        ids(&found).contains(&"aws-access-token"),
        "{:?}",
        ids(&found)
    );
    let aws = found
        .iter()
        .find(|m| m.rule_id == "aws-access-token")
        .unwrap();
    let (start, end) = aws.span.unwrap();
    assert_eq!(&text[start..end], key);
}

#[test]
fn ascii_word_boundary_matches_re2_next_to_non_ascii_letters() {
    let key = ["AK", "IA"].concat() + &fake(UPPER32, 16, 3);
    let found = scan("notes.txt", &format!("ü{key}\n"));
    assert_eq!(ids(&found), ["aws-access-token"]);
}

#[test]
fn multi_line_private_key_is_one_finding() {
    let body = fake(ALNUM, 64, 4);
    let text = [
        "-----BEGIN RSA PRIV",
        "ATE KEY-----\n",
        &body,
        "\n-----END RSA PRIV",
        "ATE KEY-----\n",
    ]
    .concat();
    let found = scan("deploy/id_rsa", &text);
    assert_eq!(ids(&found), ["private-key"]);
    assert_eq!(found[0].line, 1);
}

#[test]
fn low_entropy_value_is_not_a_secret() {
    let text = format!("token = \"{}{}\"\n", ["gh", "p_"].concat(), "a".repeat(36));
    assert!(scan("app.env", &text).is_empty());
}

#[test]
fn inline_allow_comment_skips_the_line() {
    let text = format!("token = \"{}\" # gitleaks:allow\n", github_token());
    assert!(scan("app.py", &text).is_empty());
}

#[test]
fn global_path_allowlist_skips_lockfiles_and_images() {
    let text = format!("\"{}\"\n", github_token());
    assert!(scan("web/package-lock.json", &text).is_empty());
    assert!(scan("assets/logo.PNG", &text).is_empty());
    assert!(!scan("web/src/index.js", &text).is_empty());
}

#[test]
fn generic_rule_yields_to_the_specific_rule_on_the_same_line() {
    let text = format!("api_key = \"{}\"\n", github_token());
    assert_eq!(ids(&scan("app.ini", &text)), ["github-pat"]);
}

#[test]
fn generic_rule_finds_a_high_entropy_assignment() {
    let value = fake(ALNUM, 24, 5);
    let found = scan("server.cfg", &format!("client_secret = \"{value}\"\n"));
    assert_eq!(ids(&found), ["generic-api-key"]);
}

#[test]
fn path_only_rule_reports_the_file() {
    let found = scan("certs/dev.p12", "binary-ish");
    assert_eq!(
        found,
        [SecretMatch {
            rule_id: "pkcs12-file",
            span: None,
            line: 0
        }]
    );
}

#[test]
fn entropy_counts_characters_over_bytes() {
    assert_eq!(shannon_entropy(b"aaaa"), 0.0);
    assert!((shannon_entropy(b"ab") - 1.0).abs() < f64::EPSILON);
}
