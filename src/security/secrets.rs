//! Secret detection ported from Gitleaks (MIT) at 5f6ec56: the embedded
//! `rules/gitleaks.toml` plus the matching steps of `detect/detect.go`
//! (keyword prefilter :129/:318, `detectRule` :371-560, generic de-duplication
//! `detect/utils.go` `filter`, entropy `shannonEntropy` :117) and
//! `config/allowlist.go`. Not ported: decoding passes, Git history, baselines.
//!
//! Patterns run as byte regexes with Unicode off, so `\w \d \s \b` are ASCII
//! like Go's RE2. Results carry offsets only; callers mask before display.

use aho_corasick::{AhoCorasick, AhoCorasickBuilder};
use regex::bytes::{Regex, RegexBuilder};
use serde::Deserialize;
use std::sync::OnceLock;

const RULES_TOML: &str = include_str!("rules/gitleaks.toml");
const ALLOW_SIGNATURE: &[u8] = b"gitleaks:allow";
/// Compiled program and lazy-DFA cache bounds per pattern (306 patterns).
const REGEX_SIZE_LIMIT: usize = 32 << 20;
const DFA_SIZE_LIMIT: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SecretMatch {
    pub rule_id: &'static str,
    /// Byte span of the secret, or `None` for a path-only rule (the whole file).
    pub span: Option<(usize, usize)>,
    /// 1-based line of the secret; 0 for a path-only rule.
    pub line: usize,
}

pub(crate) struct SecretRules {
    rules: Vec<Rule>,
    prefilter: AhoCorasick,
    global: Allowlist,
}

struct Rule {
    id: String,
    regex: Option<Regex>,
    path: Option<Regex>,
    entropy: f64,
    secret_group: usize,
    /// Indexes into the prefilter's keyword list.
    keywords: Vec<usize>,
    allowlists: Vec<Allowlist>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Secret,
    Match,
    Line,
}

struct Allowlist {
    paths: Vec<Regex>,
    regexes: Vec<Regex>,
    stopwords: Option<AhoCorasick>,
    target: Target,
    all: bool,
}

#[derive(Deserialize)]
struct ConfigDef {
    allowlist: AllowlistDef,
    rules: Vec<RuleDef>,
}

#[derive(Deserialize, Default)]
struct AllowlistDef {
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    regexes: Vec<String>,
    #[serde(default)]
    stopwords: Vec<String>,
    #[serde(default, rename = "regexTarget")]
    regex_target: Option<String>,
    #[serde(default)]
    condition: Option<String>,
}

#[derive(Deserialize)]
struct RuleDef {
    id: String,
    regex: Option<String>,
    path: Option<String>,
    entropy: Option<f64>,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    allowlists: Vec<AllowlistDef>,
    #[serde(rename = "secretGroup")]
    secret_group: Option<usize>,
}

/// The embedded rules, compiled once. An error means the shipped table is broken.
pub(crate) fn rules() -> Result<&'static SecretRules, &'static str> {
    static RULES: OnceLock<Result<SecretRules, String>> = OnceLock::new();
    RULES
        .get_or_init(|| SecretRules::parse(RULES_TOML))
        .as_ref()
        .map_err(String::as_str)
}

fn compile(pattern: &str) -> Result<Regex, String> {
    RegexBuilder::new(pattern)
        .unicode(false)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(DFA_SIZE_LIMIT)
        .build()
        .map_err(|error| format!("{pattern}: {error}"))
}

fn case_insensitive(words: &[String]) -> Result<AhoCorasick, String> {
    AhoCorasickBuilder::new()
        .ascii_case_insensitive(true)
        .build(words)
        .map_err(|error| error.to_string())
}

impl Allowlist {
    fn parse(def: &AllowlistDef) -> Result<Self, String> {
        Ok(Self {
            paths: def
                .paths
                .iter()
                .map(|p| compile(p))
                .collect::<Result<_, _>>()?,
            regexes: def
                .regexes
                .iter()
                .map(|p| compile(p))
                .collect::<Result<_, _>>()?,
            stopwords: if def.stopwords.is_empty() {
                None
            } else {
                Some(case_insensitive(&def.stopwords)?)
            },
            target: match def.regex_target.as_deref() {
                Some("match") => Target::Match,
                Some("line") => Target::Line,
                _ => Target::Secret,
            },
            all: def
                .condition
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case("and")),
        })
    }

    fn path_matches(&self, path: &str) -> bool {
        !path.is_empty() && self.paths.iter().any(|p| p.is_match(path.as_bytes()))
    }

    /// `checkCommitOrPathAllowed`: a whole file is skipped before any regex runs.
    fn allows_file(&self, path: &str) -> bool {
        if self.all {
            // An AND list with regexes or stopwords can only decide per finding.
            self.regexes.is_empty()
                && self.stopwords.is_none()
                && !self.paths.is_empty()
                && self.path_matches(path)
        } else {
            self.path_matches(path)
        }
    }

    /// `checkFindingAllowed`.
    fn allows_finding(&self, path: &str, secret: &[u8], matched: &[u8], line: &[u8]) -> bool {
        let target = match self.target {
            Target::Secret => secret,
            Target::Match => matched,
            Target::Line => line,
        };
        let regex = !target.is_empty() && self.regexes.iter().any(|r| r.is_match(target));
        let stopword = !secret.is_empty()
            && self
                .stopwords
                .as_ref()
                .is_some_and(|words| words.is_match(secret));
        if self.all {
            let mut checks = Vec::new();
            if !self.paths.is_empty() {
                checks.push(self.path_matches(path));
            }
            if !self.regexes.is_empty() {
                checks.push(regex);
            }
            if self.stopwords.is_some() {
                checks.push(stopword);
            }
            !checks.is_empty() && checks.into_iter().all(|c| c)
        } else {
            regex || stopword
        }
    }
}

impl SecretRules {
    fn parse(text: &str) -> Result<Self, String> {
        let config: ConfigDef = toml::from_str(text).map_err(|error| error.to_string())?;
        let mut words: Vec<String> = Vec::new();
        let mut rules = Vec::with_capacity(config.rules.len());
        for def in &config.rules {
            let keywords = def
                .keywords
                .iter()
                .map(|keyword| {
                    let keyword = keyword.to_ascii_lowercase();
                    match words.iter().position(|w| *w == keyword) {
                        Some(index) => index,
                        None => {
                            words.push(keyword);
                            words.len() - 1
                        }
                    }
                })
                .collect();
            rules.push(Rule {
                id: def.id.clone(),
                regex: def.regex.as_deref().map(compile).transpose()?,
                path: def.path.as_deref().map(compile).transpose()?,
                entropy: def.entropy.unwrap_or(0.0),
                secret_group: def.secret_group.unwrap_or(0),
                keywords,
                allowlists: def
                    .allowlists
                    .iter()
                    .map(Allowlist::parse)
                    .collect::<Result<_, _>>()?,
            });
        }
        Ok(Self {
            rules,
            prefilter: case_insensitive(&words)?,
            global: Allowlist::parse(&config.allowlist)?,
        })
    }

    #[cfg(test)]
    pub(crate) fn rule_count(&self) -> usize {
        self.rules.len()
    }

    /// The global path allowlist: images, fonts, lockfiles, vendored code and so on.
    pub(crate) fn skips_file(&self, path: &str) -> bool {
        self.global.allows_file(path)
    }

    /// Scan one file. `path` is relative to the scanned folder, with `/` separators.
    pub(crate) fn scan(&'static self, path: &str, content: &[u8]) -> Vec<SecretMatch> {
        if self.skips_file(path) {
            return Vec::new();
        }
        let mut present = vec![false; self.prefilter.patterns_len()];
        for found in self.prefilter.find_overlapping_iter(content) {
            present[found.pattern().as_usize()] = true;
        }
        let mut found = Vec::new();
        for rule in &self.rules {
            if rule.keywords.is_empty() || rule.keywords.iter().any(|k| present[*k]) {
                self.detect(rule, path, content, &mut found);
            }
        }
        drop_shadowed_generic(found, content)
    }

    fn detect(
        &'static self,
        rule: &'static Rule,
        path: &str,
        content: &[u8],
        out: &mut Vec<SecretMatch>,
    ) {
        if rule.allowlists.iter().any(|a| a.allows_file(path)) {
            return;
        }
        if let Some(path_regex) = &rule.path {
            let matched = path_regex.is_match(path.as_bytes());
            if rule.regex.is_none() {
                if matched {
                    out.push(SecretMatch {
                        rule_id: &rule.id,
                        span: None,
                        line: 0,
                    });
                }
                return;
            }
            if !matched {
                return;
            }
        }
        let Some(regex) = &rule.regex else { return };
        for found in regex.find_iter(content) {
            let (mut start, mut end) = (found.start(), found.end());
            while start < end && content[start] == b'\n' {
                start += 1;
            }
            while end > start && content[end - 1] == b'\n' {
                end -= 1;
            }
            let matched = &content[start..end];
            let (line_start, line_end) = line_bounds(content, start, end);
            let line = &content[line_start..line_end];
            if contains(line, ALLOW_SIGNATURE) {
                continue;
            }
            let (mut secret_start, mut secret_end) = (start, end);
            if let Some(groups) = regex.captures(matched) {
                if groups.len() >= 2 {
                    let group = if rule.secret_group > 0 {
                        match groups.get(rule.secret_group) {
                            Some(group) => Some(group),
                            None => continue,
                        }
                    } else {
                        groups.iter().skip(1).flatten().find(|g| !g.is_empty())
                    };
                    if let Some(group) = group {
                        secret_start = start + group.start();
                        secret_end = start + group.end();
                    }
                }
            }
            let secret = &content[secret_start..secret_end];
            if rule.entropy != 0.0 && shannon_entropy(secret) <= rule.entropy {
                continue;
            }
            if self.global.allows_finding(path, secret, matched, line)
                || rule
                    .allowlists
                    .iter()
                    .any(|a| a.allows_finding(path, secret, matched, line))
            {
                continue;
            }
            out.push(SecretMatch {
                rule_id: &rule.id,
                span: Some((secret_start, secret_end)),
                line: line_number(content, start),
            });
        }
    }
}

/// `filter`: a generic finding yields to a specific rule on the same line whose
/// secret contains it.
fn drop_shadowed_generic(found: Vec<SecretMatch>, content: &[u8]) -> Vec<SecretMatch> {
    let secret = |m: &SecretMatch| m.span.map_or(&[][..], |(s, e)| &content[s..e]);
    let generic = |m: &SecretMatch| m.rule_id.to_ascii_lowercase().contains("generic");
    found
        .iter()
        .filter(|f| {
            !generic(f)
                || !found.iter().any(|other| {
                    other.line == f.line
                        && other.rule_id != f.rule_id
                        && !generic(other)
                        && contains(secret(other), secret(f))
                })
        })
        .cloned()
        .collect()
}

/// Shannon entropy over characters, divided by byte length like Gitleaks.
pub(crate) fn shannon_entropy(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = std::collections::HashMap::new();
    match std::str::from_utf8(data) {
        Ok(text) => text
            .chars()
            .for_each(|c| *counts.entry(c as u32).or_insert(0usize) += 1),
        Err(_) => data
            .iter()
            .for_each(|b| *counts.entry(u32::from(*b)).or_insert(0usize) += 1),
    }
    let length = data.len() as f64;
    counts
        .values()
        .map(|count| {
            let frequency = *count as f64 / length;
            -frequency * frequency.log2()
        })
        .sum()
}

/// Start and end (exclusive, without the newline) of the lines covering `start..end`.
pub(crate) fn line_bounds(content: &[u8], start: usize, end: usize) -> (usize, usize) {
    let line_start = content[..start]
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |i| i + 1);
    let line_end = content[end..]
        .iter()
        .position(|b| *b == b'\n')
        .map_or(content.len(), |i| end + i);
    (line_start, line_end)
}

pub(crate) fn line_number(content: &[u8], offset: usize) -> usize {
    content[..offset].iter().filter(|b| **b == b'\n').count() + 1
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || haystack.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
#[path = "secrets_tests.rs"]
mod tests;
