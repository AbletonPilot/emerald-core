//! Project Security Check: a read-only scan of one user-selected project
//! folder for exposed secrets, vulnerable locked dependencies (queried by the
//! app through OSV.dev with consent) and risky install/config/code patterns.
//! Nothing here writes, runs a process or opens a network connection.
//!
//! Severity and verdicts follow Cloudflare's security-audit-skill (MIT,
//! c1c8a8c, `report-schema.json:183-252`): static evidence alone cannot prove
//! reachability, so unproven leads are `NeedsReview` and nothing is "confirmed".

pub(crate) mod code;
pub(crate) mod git;
pub(crate) mod lockfiles;
pub(crate) mod osv;
pub(crate) mod patterns;
pub(crate) mod secrets;

use crate::scanner::selected_dev_projects::RULES as ARTIFACT_RULES;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub(crate) const MAX_FILES: usize = 200_000;
pub(crate) const MAX_FINDINGS: usize = 2_000;
const MAX_FILE_BYTES: u64 = 1 << 20;
const MAX_LOCKFILE_BYTES: u64 = 20 << 20;
const BINARY_PROBE_BYTES: usize = 8 << 10;
const EVIDENCE_CHARS: usize = 160;
const SCAN_THREADS: usize = 4;
const PROGRESS_EVERY: u64 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    High,
    Medium,
    Low,
    NeedsReview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Likelihood {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Secret,
    Dependency,
    Pattern,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitState {
    Tracked,
    LocalOnly,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    pub fixed_version: Option<String>,
}

/// One result. `evidence` and `masked_value` are already masked: no full
/// secret value ever leaves this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub category: Category,
    pub severity: Severity,
    pub rule_id: String,
    pub path: String,
    pub line: u32,
    pub evidence: String,
    pub masked_value: String,
    pub git: GitState,
    pub false_positive: Likelihood,
    pub fingerprint: String,
    pub dependency: Option<Dependency>,
    /// Found in tests or test data (`is_test_path`): one step lower, likely a false alarm,
    /// listed in its own group and left out of the summary counts.
    pub test_code: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockfileState {
    Read { packages: u32, unpinned: u32 },
    Unsupported,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lockfile {
    pub path: String,
    pub state: LockfileState,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LockedPackage {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    pub path: String,
    pub line: u32,
}

#[derive(Debug, Default)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub packages: Vec<LockedPackage>,
    pub lockfiles: Vec<Lockfile>,
    pub scanned_files: u64,
    pub skipped_files: u64,
    pub skipped_folders: u64,
    pub truncated: bool,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Listing,
    Reading,
}

/// `first 4 characters + ••••` for values of 12+ characters, `••••` otherwise.
/// The dot count never reveals the length.
pub fn mask(secret: &[u8]) -> String {
    let text = String::from_utf8_lossy(secret);
    if text.chars().count() < 12 {
        return "••••".into();
    }
    let prefix: String = text
        .chars()
        .take(4)
        .map(|c| {
            if c.is_control() || c.is_whitespace() {
                ' '
            } else {
                c
            }
        })
        .collect();
    format!("{prefix}••••")
}

/// One masked line of context, at most 160 characters, starting near the
/// first masked span so a long (minified) line still shows the finding.
pub(crate) fn evidence(content: &[u8], line: usize, spans: &[(usize, usize)]) -> String {
    if line == 0 {
        return String::new();
    }
    let mut start = 0;
    for _ in 1..line {
        match content[start..].iter().position(|b| *b == b'\n') {
            Some(i) => start += i + 1,
            None => return String::new(),
        }
    }
    let end = content[start..]
        .iter()
        .position(|b| *b == b'\n')
        .map_or(content.len(), |i| start + i);
    let mut on_line: Vec<(usize, usize)> = spans
        .iter()
        .filter(|(s, e)| *s <= end && *e > start)
        .copied()
        .collect();
    on_line.sort();
    let window_start = on_line.first().map_or(start, |(s, _)| {
        (*s).max(start).saturating_sub(48).max(start)
    });
    let mut text = String::new();
    let mut cursor = window_start;
    for (s, e) in on_line {
        if e <= cursor {
            continue;
        }
        let s = s.max(cursor);
        text.push_str(&String::from_utf8_lossy(&content[cursor..s]));
        // The whole value decides the mask; only this line's part is replaced.
        text.push_str(&mask(&content[s..e]));
        cursor = e.min(end);
    }
    if cursor < end {
        let stop = end.min(cursor + 4 * EVIDENCE_CHARS);
        text.push_str(&String::from_utf8_lossy(&content[cursor..stop]));
    }
    let text = text.replace('\t', " ");
    let text = text.trim();
    let mut out: String = text.chars().take(EVIDENCE_CHARS).collect();
    if text.chars().count() > EVIDENCE_CHARS {
        out.push('…');
    }
    if window_start > start {
        out.insert(0, '…');
    }
    out
}

pub(crate) fn fingerprint(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    hex::encode(&hasher.finalize()[..16])
}

struct Entry {
    path: String,
    size: u64,
}

struct Walk {
    files: Vec<Entry>,
    repositories: Vec<(String, Option<git::Index>)>,
    skipped_folders: u64,
    truncated: bool,
}

/// Dev Junk › Projects' build-output table decides which folders are generated.
fn is_artifact_folder(parent: &Path, name: &str) -> bool {
    ARTIFACT_RULES
        .iter()
        .any(|(folder, markers, extensions, _)| {
            *folder == name
                && ((markers.is_empty() && extensions.is_empty())
                    || markers.iter().any(|m| parent.join(m).exists())
                    || (!extensions.is_empty()
                        && std::fs::read_dir(parent).is_ok_and(|entries| {
                            entries.flatten().any(|entry| {
                                Path::new(&entry.file_name())
                                    .extension()
                                    .and_then(|e| e.to_str())
                                    .is_some_and(|e| extensions.contains(&e))
                            })
                        })))
        })
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn walk(
    root: &Path,
    cancelled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Phase, u64, u64) + Sync),
) -> Walk {
    let mut walk = Walk {
        files: Vec::new(),
        repositories: Vec::new(),
        skipped_folders: 0,
        truncated: false,
    };
    let mut iter = crate::scanner::consent_guarded::GuardedWalk::new(root);
    while let Some(entry) = iter.next() {
        let Ok(entry) = entry else { continue };
        if entry.depth() == 0 {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        let kind = entry.file_type();
        if name == ".git" {
            let repository = relative(root, entry.path().parent().unwrap_or(root));
            // A `.git` file (worktree, submodule) points outside the selection.
            let index = if kind.is_dir() {
                git::Index::load(entry.path())
            } else {
                None
            };
            walk.repositories.push((repository, index));
            if kind.is_dir() {
                iter.skip_current_dir();
            }
            continue;
        }
        if kind.is_dir() {
            let parent = entry.path().parent().unwrap_or(root);
            if matches!(name.as_ref(), "node_modules" | ".hg" | ".svn")
                || is_artifact_folder(parent, &name)
            {
                walk.skipped_folders += 1;
                iter.skip_current_dir();
            }
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        if walk.files.len() >= MAX_FILES {
            walk.truncated = true;
            break;
        }
        let size = entry.metadata().map_or(0, |m| m.len());
        walk.files.push(Entry {
            path: relative(root, entry.path()),
            size,
        });
        if (walk.files.len() as u64).is_multiple_of(PROGRESS_EVERY) {
            if cancelled() {
                break;
            }
            progress(Phase::Listing, walk.files.len() as u64, 0);
        }
    }
    // Longest repository first so nested repositories win.
    walk.repositories
        .sort_by_key(|(path, _)| std::cmp::Reverse(path.len()));
    walk
}

fn git_state(repositories: &[(String, Option<git::Index>)], path: &str) -> GitState {
    for (repository, index) in repositories {
        let inside = if repository.is_empty() {
            Some(path)
        } else {
            path.strip_prefix(repository.as_str())
                .and_then(|rest| rest.strip_prefix('/'))
        };
        if let Some(inside) = inside {
            return match index {
                Some(index) if index.tracks(inside) => GitState::Tracked,
                Some(_) => GitState::LocalOnly,
                None => GitState::Unknown,
            };
        }
    }
    GitState::Unknown
}

/// Read at most `limit` bytes without following a symlink swapped in after listing.
fn read(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let mut content = Vec::new();
    file.take(limit + 1).read_to_end(&mut content).ok()?;
    (content.len() as u64 <= limit).then_some(content)
}

fn is_env_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let examples = ["example", "sample", "template", "dist", "defaults"];
    name == ".env"
        || name
            .strip_prefix(".env.")
            .is_some_and(|rest| !rest.split('.').any(|part| examples.contains(&part)))
}

#[derive(Default)]
struct FileResult {
    findings: Vec<Finding>,
    packages: Vec<LockedPackage>,
    lockfile: Option<Lockfile>,
    skipped: bool,
}

fn secret_finding(
    path: &str,
    git: GitState,
    content: &[u8],
    found: &secrets::SecretMatch,
    spans: &[(usize, usize)],
) -> Finding {
    let (severity, false_positive) = if found.rule_id.contains("generic") {
        (Severity::NeedsReview, Likelihood::High)
    } else {
        let severity = match git {
            GitState::Tracked => Severity::High,
            GitState::LocalOnly => Severity::Low,
            GitState::Unknown => Severity::Medium,
        };
        let likelihood = if found.span.is_none() {
            Likelihood::Medium
        } else {
            Likelihood::Low
        };
        (severity, likelihood)
    };
    let evidence = evidence(content, found.line, spans);
    let masked_value = found
        .span
        .map_or_else(String::new, |(s, e)| mask(&content[s..e]));
    Finding {
        category: Category::Secret,
        severity,
        rule_id: found.rule_id.to_string(),
        path: path.to_string(),
        line: found.line as u32,
        fingerprint: fingerprint(&["secret", found.rule_id, path, &evidence]),
        evidence,
        masked_value,
        git,
        false_positive,
        dependency: None,
        test_code: false,
    }
}

fn scan_file(
    root: &Path,
    entry: &Entry,
    git: GitState,
    rules: &'static secrets::SecretRules,
) -> FileResult {
    let path = entry.path.as_str();
    let mut result = FileResult::default();
    let lockfile_kind = lockfiles::kind(path);
    if lockfiles::is_unsupported(path) {
        result.lockfile = Some(Lockfile {
            path: path.into(),
            state: LockfileState::Unsupported,
        });
    }
    if is_env_file(path) && git == GitState::Tracked {
        result.findings.push(Finding {
            category: Category::Pattern,
            severity: Severity::Medium,
            rule_id: patterns::ENV_FILE_TRACKED.into(),
            path: path.into(),
            line: 0,
            evidence: String::new(),
            masked_value: String::new(),
            git,
            false_positive: Likelihood::Low,
            fingerprint: fingerprint(&["pattern", patterns::ENV_FILE_TRACKED, path]),
            dependency: None,
            test_code: false,
        });
    }
    let limit = if lockfile_kind.is_some() {
        MAX_LOCKFILE_BYTES
    } else {
        MAX_FILE_BYTES
    };
    let content = if entry.size <= limit {
        read(&root.join(path), limit)
    } else {
        None
    };
    let mut content = match content {
        Some(content) if !content[..content.len().min(BINARY_PROBE_BYTES)].contains(&0) => content,
        _ => {
            // Too large, binary or unreadable: path-only rules (certificate
            // bundles) still apply.
            result.skipped = true;
            for found in rules.scan(path, &[]) {
                result
                    .findings
                    .push(secret_finding(path, git, &[], &found, &[]));
            }
            if lockfile_kind.is_some() {
                result.lockfile = Some(Lockfile {
                    path: path.into(),
                    state: LockfileState::Unreadable,
                });
            }
            return result;
        }
    };

    let secrets_found = rules.scan(path, &content);
    let spans: Vec<(usize, usize)> = secrets_found.iter().filter_map(|m| m.span).collect();
    for found in &secrets_found {
        result
            .findings
            .push(secret_finding(path, git, &content, found, &spans));
    }
    for found in patterns::scan(path, &content) {
        let (severity, false_positive) = patterns::rating(found.rule_id);
        let evidence = evidence(&content, found.line, &spans);
        result.findings.push(Finding {
            category: Category::Pattern,
            severity,
            rule_id: found.rule_id.to_string(),
            path: path.to_string(),
            line: found.line as u32,
            fingerprint: fingerprint(&["pattern", found.rule_id, path, &evidence]),
            evidence,
            masked_value: String::new(),
            git,
            false_positive,
            dependency: None,
            test_code: false,
        });
    }
    if let Some(kind) = lockfile_kind {
        let parsed = std::str::from_utf8(&content)
            .ok()
            .and_then(|text| lockfiles::parse(kind, text));
        result.lockfile = Some(Lockfile {
            path: path.into(),
            state: match &parsed {
                Some(parsed) => LockfileState::Read {
                    packages: parsed.packages.len() as u32,
                    unpinned: parsed.unpinned as u32,
                },
                None => LockfileState::Unreadable,
            },
        });
        for package in parsed.map(|p| p.packages).unwrap_or_default() {
            result.packages.push(LockedPackage {
                ecosystem: package.ecosystem.into(),
                name: package.name,
                version: package.version,
                path: path.into(),
                line: package.line as u32,
            });
        }
    }
    // Leave no secret bytes behind in freed memory.
    content.fill(0);
    std::hint::black_box(&content);
    result
}

/// Scan `root`, which the caller keeps inside its security scope.
/// Folders and file names that hold tests or test data, after each ecosystem's own
/// convention: Go `testdata/` and `_test.go`, Jest `__tests__/`, `__mocks__/` and
/// `.test.`/`.spec.`, pytest `test_*.py`, Rust `tests/` and `_test(s).rs`, Xcode `*Tests`
/// targets, RSpec `spec/`, JUnit `*Test.java`. Gitleaks' default allowlist does not exempt
/// them (only vendored and site-packages code), so findings there stay listed, one step lower.
const TEST_DIRS: &[&str] = &[
    "test",
    "tests",
    "__tests__",
    "__mocks__",
    "spec",
    "testdata",
    "fixture",
    "fixtures",
    "__fixtures__",
];
const TEST_FILE_SUFFIXES: &[&str] = &[
    "Tests.swift",
    "Test.swift",
    "_test.go",
    "_test.rs",
    "_tests.rs",
    "_test.py",
    "_spec.rb",
    "Test.java",
    "Tests.java",
    "Test.kt",
    "Tests.kt",
];

pub(crate) fn is_test_path(path: &str) -> bool {
    let (dirs, file) = path.rsplit_once('/').unwrap_or(("", path));
    let in_test_dir = dirs.split('/').any(|dir| {
        TEST_DIRS.iter().any(|name| dir.eq_ignore_ascii_case(name)) || dir.ends_with("Tests")
    });
    let parts: Vec<&str> = file.split('.').collect();
    let middle = parts.get(1..parts.len().saturating_sub(1)).unwrap_or(&[]);
    in_test_dir
        || TEST_FILE_SUFFIXES
            .iter()
            .any(|suffix| file.ends_with(suffix))
        || (file.starts_with("test_") && file.ends_with(".py"))
        || middle.iter().any(|part| *part == "test" || *part == "spec")
}

/// Test code: one severity step lower (Low and Review stay), false alarm likely.
pub(crate) fn mark_test_code(findings: &mut [Finding]) {
    for finding in findings.iter_mut().filter(|f| is_test_path(&f.path)) {
        finding.test_code = true;
        finding.false_positive = Likelihood::High;
        finding.severity = match finding.severity {
            Severity::High => Severity::Medium,
            Severity::Medium => Severity::Low,
            other => other,
        };
    }
}

pub(crate) fn scan(
    root: &Path,
    cancelled: &(dyn Fn() -> bool + Sync),
    progress: &(dyn Fn(Phase, u64, u64) + Sync),
) -> Result<Report, String> {
    let rules = secrets::rules().map_err(str::to_string)?;
    let walk = walk(root, cancelled, progress);
    let total = walk.files.len() as u64;
    let done = AtomicU64::new(0);
    let results = Mutex::new(Vec::with_capacity(walk.files.len()));
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(SCAN_THREADS)
        .build()
        .map_err(|error| error.to_string())?;
    pool.install(|| {
        walk.files.par_iter().for_each(|entry| {
            if cancelled() {
                return;
            }
            let git = git_state(&walk.repositories, &entry.path);
            let result = scan_file(root, entry, git, rules);
            results
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(result);
            let count = done.fetch_add(1, Ordering::Relaxed) + 1;
            if count.is_multiple_of(PROGRESS_EVERY) || count == total {
                progress(Phase::Reading, count, total);
            }
        });
    });

    let mut report = Report {
        skipped_folders: walk.skipped_folders,
        truncated: walk.truncated,
        cancelled: cancelled(),
        ..Report::default()
    };
    for result in results.into_inner().unwrap_or_else(|p| p.into_inner()) {
        report.scanned_files += u64::from(!result.skipped);
        report.skipped_files += u64::from(result.skipped);
        report.findings.extend(result.findings);
        report.packages.extend(result.packages);
        report.lockfiles.extend(result.lockfile);
    }
    mark_test_code(&mut report.findings);
    // Test code last, so the cap drops it first.
    report.findings.sort_by(|a, b| {
        (a.test_code, a.severity, &a.path, a.line).cmp(&(b.test_code, b.severity, &b.path, b.line))
    });
    if report.findings.len() > MAX_FINDINGS {
        report.findings.truncate(MAX_FINDINGS);
        report.truncated = true;
    }
    report.lockfiles.sort_by(|a, b| a.path.cmp(&b.path));
    let mut seen = HashSet::new();
    report.packages.retain(|p| seen.insert(p.clone()));
    Ok(report)
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
