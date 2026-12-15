//! Fake secrets are assembled at run time from fragments so this file never
//! holds a token shape that secret scanners (or our own rules) would flag.
use super::*;
use base64::Engine;
use sha2::{Digest, Sha256};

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
fn the_four_brace_patterns_are_escaped_for_rust() {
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

/// SHA-256 of the 16 public example keys upstream's gcp-api-key rule allows (5f6ec56).
const EXAMPLE_GOOGLE_KEYS_SHA256: [&str; 16] = [
    "f56e323494a6ffc2064e7a955908957d84f0755e5f975dabd64328d0359a8f7c",
    "2037abcaffb2b77785da716cf7ccff4ff4d00c4ea930db0167b7d71f50af7eb4",
    "3f370c9dd8225c63b5c77de1f785edc9712958f18bb612d5fa2e0ae33aeca682",
    "e4a5542bb7fd7b67e943c71ad29c34b5972c9840597e7eda53e666f44d5da0b9",
    "a19f89ab3555eac10c40741f6df79ecf0935998f15569f8db9d67bce0181fff6",
    "0b476bdf9acf2123d547b5ae76f1e59884d8ec9553ee0c47e9f31fd4768f3f3c",
    "eb540d2b6ee2a0a47c5779bc8a0141784c6b753840d4c6f4e2428a6e86e9e0b1",
    "37f8f09bdf12c2f2eae4ead7273a62ddb0c23459cbf902892f282b57f7ed6619",
    "8731261cb72d86267a32a532ebd3df429e2144e5e4ced7e13568bc9e6c8fb1b1",
    "49f777db995e8260da7ca9ffdf0c08d66f0453e97ec967018baf2cdfe3b582d0",
    "27a9a42931dff7eb2f8434e20a9bce976ea364e7bee49187f19d5cfeca9c7045",
    "dc0fcf046c61640cbd1e8b999ada3262d722c2ca4bf42dceac999020ffdbb614",
    "4c98242dcadc8b29005c6b4aad526552d5ea1842149154c0694adeec75847583",
    "ea9bb1082cf95663f5faca23b8b15ef2aa0fce0a5c6df9c32dcb85b2e0a4513d",
    "3a8b61d0f636b007840c0d40ba12bcf48465dc054cdc1a68704a33521d84b665",
    "a6c814bc555ae62c7bd8b58ec07bf559c7ed3a009976a1e0acc9cef0d4473b41",
];

/// The rules as a scanner with no allowlist sees text: every allowlist removed.
fn rules_without_allowlists() -> &'static SecretRules {
    let mut config: toml::Table = RULES_TOML.parse().expect("rules parse");
    config.insert("allowlist".into(), toml::Table::new().into());
    for rule in config["rules"].as_array_mut().expect("rules") {
        rule.as_table_mut().expect("rule").remove("allowlists");
    }
    let text = toml::to_string(&config).expect("rules serialize");
    Box::leak(Box::new(
        SecretRules::parse(&text).expect("rules without allowlists compile"),
    ))
}

/// gcp-api-key's allowed example keys as the plain text they match.
fn example_google_keys() -> Vec<String> {
    let config: ConfigDef = toml::from_str(RULES_TOML).expect("rules parse");
    let rule = config.rules.iter().find(|r| r.id == "gcp-api-key").unwrap();
    rule.allowlists
        .iter()
        .flat_map(|allowlist| &allowlist.regexes)
        .map(|regex| regex.replace(['[', ']'], ""))
        .collect()
}

#[test]
fn the_rules_file_passes_its_own_rules_without_allowlists() {
    // GitHub's secret scanning keeps no allowlist: on 12/15 it flagged the 16 example keys here.
    // generic-api-key stays out: without its word list it reports ordinary TOML.
    let found: Vec<(&str, usize)> = rules_without_allowlists()
        .scan("src/security/rules/gitleaks.toml", RULES_TOML.as_bytes())
        .iter()
        .filter(|m| m.rule_id != "generic-api-key")
        .map(|m| (m.rule_id, m.line))
        .collect();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_public_example_google_keys_stay_allowed() {
    let keys = example_google_keys();
    let mut hashes: Vec<String> = keys
        .iter()
        .map(|k| hex::encode(Sha256::digest(k)))
        .collect();
    let mut upstream: Vec<String> = EXAMPLE_GOOGLE_KEYS_SHA256.map(String::from).to_vec();
    hashes.sort();
    upstream.sort();
    assert_eq!(hashes, upstream, "the same 16 keys as upstream");
    // A bare quoted key: in an assignment generic-api-key would report it, as upstream does.
    let line = |key: &str| format!("\"{key}\"\n");
    for key in &keys {
        assert!(
            scan("web/src/firebase.js", &line(key)).is_empty(),
            "{}…",
            &key[..6]
        );
    }
    // One changed character makes a key again (not one holding the global stopword, the alphabet).
    let base = keys
        .iter()
        .find(|k| !k.contains("abcdefghijklmnopqrstuvwxyz"))
        .unwrap();
    let changed = format!(
        "{}{}",
        &base[..38],
        if base.ends_with('Q') { 'R' } else { 'Q' }
    );
    assert_eq!(
        ids(&scan("web/src/firebase.js", &line(&changed))),
        ["gcp-api-key"]
    );
}

#[test]
fn a_short_lived_bedrock_key_is_still_found() {
    // Built at run time: the prefix is the service host in base64.
    let host = base64::engine::general_purpose::STANDARD.encode("bedrock.amazonaws.com");
    let key = format!("bedrock-api-key-{host}{}", fake(ALNUM, 40, 3));
    let found = scan("deploy.env", &format!("AWS_BEARER_TOKEN_BEDROCK={key}\n"));
    // The rule matches the key's fixed prefix only, so generic-api-key keeps the whole value too.
    assert!(
        ids(&found).contains(&"aws-amazon-bedrock-api-key-short-lived"),
        "{:?}",
        ids(&found)
    );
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
