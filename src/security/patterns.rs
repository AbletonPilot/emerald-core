//! Emerald's own risky install/config/code rules (P01-P16). Code is parsed
//! with ast-grep-core over statically linked tree-sitter grammars; config files
//! use JSON/TOML/YAML parsers or line regexes. No third-party rule set (such as
//! Semgrep's) is copied. Rationale per rule: Cloudflare security-audit-skill
//! `SUPPLY-CHAIN-AND-RELEASE.md:14/22/36/53`, GitHub's documented untrusted
//! workflow inputs, and each tool's own documentation of its TLS switches.

use super::code::{Bash, JavaScript, Python, TypeScript};
use super::lockfiles::{self, Kind};
use super::{Likelihood, Severity};
use ast_grep_core::tree_sitter::{LanguageExt, StrDoc};
use ast_grep_core::Node;
use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;
use yaml_rust2::YamlLoader;

pub(crate) const INSTALL_SCRIPT_REMOTE_EXEC: &str = "install-script-remote-exec";
pub(crate) const PIPE_TO_SHELL: &str = "pipe-to-shell";
pub(crate) const OBFUSCATED_EXEC: &str = "obfuscated-exec";
pub(crate) const JS_TLS_DISABLED: &str = "js-tls-verification-disabled";
pub(crate) const TLS_DISABLED: &str = "tls-verification-disabled";
pub(crate) const INSECURE_REGISTRY: &str = "insecure-registry";
pub(crate) const EXTRA_INDEX_URL: &str = "extra-index-url";
pub(crate) const UNPINNED_GIT_DEPENDENCY: &str = "unpinned-git-dependency";
pub(crate) const ACTIONS_PR_TARGET_CHECKOUT: &str = "actions-pr-target-checkout";
pub(crate) const ACTIONS_SCRIPT_INJECTION: &str = "actions-script-injection";
pub(crate) const ACTIONS_UNPINNED_ACTION: &str = "actions-unpinned-action";
pub(crate) const ACTIONS_WRITE_ALL: &str = "actions-write-all";
pub(crate) const JS_DYNAMIC_EXEC: &str = "js-dynamic-exec";
pub(crate) const PYTHON_SHELL_EXEC: &str = "python-shell-exec";
pub(crate) const PYTHON_UNSAFE_DESERIALIZATION: &str = "python-unsafe-deserialization";
pub(crate) const ENV_FILE_TRACKED: &str = "env-file-tracked";

/// Default severity and false-positive likelihood of every rule.
pub(crate) const RULES: &[(&str, Severity, Likelihood)] = &[
    (INSTALL_SCRIPT_REMOTE_EXEC, Severity::High, Likelihood::Low),
    (PIPE_TO_SHELL, Severity::Medium, Likelihood::Medium),
    (OBFUSCATED_EXEC, Severity::High, Likelihood::Low),
    (JS_TLS_DISABLED, Severity::High, Likelihood::Low),
    (TLS_DISABLED, Severity::Medium, Likelihood::Low),
    (INSECURE_REGISTRY, Severity::Medium, Likelihood::Low),
    (EXTRA_INDEX_URL, Severity::NeedsReview, Likelihood::Medium),
    (UNPINNED_GIT_DEPENDENCY, Severity::Low, Likelihood::Low),
    (
        ACTIONS_PR_TARGET_CHECKOUT,
        Severity::High,
        Likelihood::Medium,
    ),
    (ACTIONS_SCRIPT_INJECTION, Severity::High, Likelihood::Low),
    (ACTIONS_UNPINNED_ACTION, Severity::Low, Likelihood::Low),
    (ACTIONS_WRITE_ALL, Severity::Medium, Likelihood::Low),
    (JS_DYNAMIC_EXEC, Severity::NeedsReview, Likelihood::High),
    (PYTHON_SHELL_EXEC, Severity::NeedsReview, Likelihood::Medium),
    (
        PYTHON_UNSAFE_DESERIALIZATION,
        Severity::Medium,
        Likelihood::Medium,
    ),
    (ENV_FILE_TRACKED, Severity::Medium, Likelihood::Low),
];

pub(crate) fn rating(rule_id: &str) -> (Severity, Likelihood) {
    RULES
        .iter()
        .find(|(id, ..)| *id == rule_id)
        .map_or((Severity::NeedsReview, Likelihood::Medium), |(_, s, l)| {
            (*s, *l)
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PatternMatch {
    pub rule_id: &'static str,
    /// 1-based.
    pub line: usize,
}

const LIFECYCLE_SCRIPTS: &[&str] = &[
    "preinstall",
    "install",
    "postinstall",
    "prepare",
    "preprepare",
    "postprepare",
    "prepublish",
];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh"];
const INTERPRETERS: &[&str] = &[
    "sh", "bash", "zsh", "dash", "ksh", "fish", "python", "python3", "node", "perl", "ruby",
];

/// What a file is, decided from its relative path and first line.
struct Context {
    env: bool,
    shell: bool,
    docker: bool,
    make: bool,
    workflow: bool,
    requirements: bool,
    pip_config: bool,
    npmrc: bool,
    yarnrc: bool,
    yarnrc_yml: bool,
    gitconfig: bool,
    package_json: bool,
    javascript: bool,
    typescript: bool,
    python: bool,
    go: bool,
    rust: bool,
}

impl Context {
    fn new(path: &str, text: &str) -> Self {
        let name = path.rsplit('/').next().unwrap_or(path);
        let extension = name
            .rsplit_once('.')
            .map_or("", |(_, e)| e)
            .to_ascii_lowercase();
        let shebang = text.lines().next().is_some_and(|line| {
            line.starts_with("#!")
                && SHELLS
                    .iter()
                    .any(|s| line.ends_with(&format!("/{s}")) || line.ends_with(&format!(" {s}")))
        });
        Self {
            env: name.starts_with(".env"),
            shell: matches!(extension.as_str(), "sh" | "bash" | "zsh")
                || (!name.contains('.') && shebang),
            docker: name.starts_with("Dockerfile")
                || name == "Containerfile"
                || extension == "dockerfile",
            make: matches!(name, "Makefile" | "makefile" | "GNUmakefile") || extension == "mk",
            workflow: path.contains(".github/workflows/")
                && matches!(extension.as_str(), "yml" | "yaml"),
            requirements: lockfiles::kind(path) == Some(Kind::Requirements),
            pip_config: matches!(name, "pip.conf" | "pip.ini"),
            npmrc: name == ".npmrc",
            yarnrc: name == ".yarnrc",
            yarnrc_yml: name == ".yarnrc.yml",
            gitconfig: name == ".gitconfig",
            package_json: name == "package.json",
            javascript: matches!(extension.as_str(), "js" | "mjs" | "cjs" | "jsx")
                && !name.ends_with(".min.js"),
            typescript: matches!(extension.as_str(), "ts" | "mts" | "cts" | "tsx")
                && !name.ends_with(".d.ts"),
            python: extension == "py",
            go: extension == "go",
            rust: extension == "rs",
        }
    }

    /// Places where shell commands and environment settings are written.
    fn shellish(&self) -> bool {
        self.env || self.shell || self.docker || self.make || self.workflow || self.package_json
    }
}

type Applies = fn(&Context) -> bool;

fn line_rules() -> &'static [(&'static str, Regex, Applies)] {
    static RULES: OnceLock<Vec<(&'static str, Regex, Applies)>> = OnceLock::new();
    RULES.get_or_init(|| {
        let rules: [(&'static str, &str, Applies); 13] = [
            (JS_TLS_DISABLED, r#"NODE_TLS_REJECT_UNAUTHORIZED["']?\s*[=:]\s*["'`]?0\b"#, |c| {
                c.shellish() || c.javascript || c.typescript
            }),
            (TLS_DISABLED, r"InsecureSkipVerify\s*:\s*true\b", |c| c.go),
            (TLS_DISABLED, r"danger_accept_invalid_(?:certs|hostnames)\s*\(\s*true\s*\)", |c| c.rust),
            (TLS_DISABLED, r"ssl\._create_unverified_context\b", |c| c.python),
            (TLS_DISABLED, r"(?i)^\s*strict-ssl\s*[= ]\s*false\b", |c| c.npmrc || c.yarnrc),
            (TLS_DISABLED, r"enableStrictSsl:\s*false\b", |c| c.yarnrc_yml),
            (TLS_DISABLED, r"(?i)sslVerify\s*=?\s*(?:false|0)\b", |c| c.gitconfig || c.shellish()),
            (INSECURE_REGISTRY, r"^\s*(?:@[\w.-]+:)?registry\s*[= ]\s*http://", |c| c.npmrc || c.yarnrc),
            (INSECURE_REGISTRY, r#"npmRegistryServer:\s*["']?http://"#, |c| c.yarnrc_yml),
            (
                INSECURE_REGISTRY,
                r"(?:--index-url|--find-links|\s-i|\s-f)(?:\s+|=)http://|^\s*(?:index-url|find-links)\s*=\s*http://|--trusted-host|^\s*trusted-host\s*=",
                |c| c.requirements || c.pip_config || c.shellish(),
            ),
            (
                INSECURE_REGISTRY,
                r#"\b(?:GOINSECURE|GONOSUMDB|GONOSUMCHECK)\s*[=:]|\bGOSUMDB\s*[=:]\s*["']?off\b|\bGOFLAGS\s*[=:][^\n]*-insecure"#,
                |c| c.shellish(),
            ),
            (EXTRA_INDEX_URL, r"--extra-index-url|^\s*extra-index-url\s*=", |c| {
                c.requirements || c.pip_config || c.shellish()
            }),
            (UNPINNED_GIT_DEPENDENCY, r"git\+\S+", |c| c.requirements),
        ];
        rules
            .into_iter()
            .map(|(id, pattern, applies)| (id, Regex::new(pattern).expect("built-in rule"), applies))
            .collect()
    })
}

fn is_commit(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Scan one file. `path` is relative with `/` separators.
pub(crate) fn scan(path: &str, content: &[u8]) -> Vec<PatternMatch> {
    let Ok(text) = std::str::from_utf8(content) else {
        return Vec::new();
    };
    let context = Context::new(path, text);
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        for (id, regex, applies) in line_rules() {
            let Some(found) = applies(&context).then(|| regex.find(line)).flatten() else {
                continue;
            };
            // A requirement pinned to a full commit is fine.
            if *id == UNPINNED_GIT_DEPENDENCY
                && found
                    .as_str()
                    .rsplit_once('@')
                    .is_some_and(|(_, rev)| is_commit(rev.split('#').next().unwrap_or(rev)))
            {
                continue;
            }
            out.push(PatternMatch {
                rule_id: id,
                line: index + 1,
            });
        }
    }
    if context.package_json {
        package_json(text, &mut out);
    }
    if context.workflow {
        workflow(text, &mut out);
    }
    if path.rsplit('/').next() == Some("Cargo.toml") {
        cargo_toml(text, &mut out);
    }
    if context.shell {
        shell(text, 0, PIPE_TO_SHELL, &mut out);
    }
    if context.docker {
        for (line, command) in docker_runs(text) {
            shell(&command, line, PIPE_TO_SHELL, &mut out);
        }
    }
    if context.make {
        for (index, line) in text.lines().enumerate() {
            if let Some(recipe) = line.strip_prefix('\t') {
                shell(
                    recipe.trim_start_matches(['@', '-', '+']),
                    index,
                    PIPE_TO_SHELL,
                    &mut out,
                );
            }
        }
    }
    if context.javascript {
        javascript(JavaScript, text, &mut out);
    } else if context.typescript {
        javascript(TypeScript, text, &mut out);
    } else if context.python {
        python(text, &mut out);
    }
    out.sort_by(|a, b| (a.line, a.rule_id).cmp(&(b.line, b.rule_id)));
    out.dedup();
    out
}

fn first_line_containing(text: &str, needle: &str) -> usize {
    text.lines()
        .position(|line| line.contains(needle))
        .map_or(0, |i| i + 1)
}

fn package_json(text: &str, out: &mut Vec<PatternMatch>) {
    let Ok(json) = serde_json::from_str::<Value>(text) else {
        return;
    };
    for (key, script) in json
        .get("scripts")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let Some(script) = script
            .as_str()
            .filter(|_| LIFECYCLE_SCRIPTS.contains(&key.as_str()))
        else {
            continue;
        };
        let line = first_line_containing(text, &format!("\"{key}\"")).saturating_sub(1);
        shell(script, line, INSTALL_SCRIPT_REMOTE_EXEC, out);
    }
    for section in [
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
    ] {
        for (name, spec) in json
            .get(section)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let Some(spec) = spec.as_str() else { continue };
            let git = ["git+", "git://", "github:", "gitlab:", "bitbucket:"]
                .iter()
                .any(|p| spec.starts_with(p))
                || (spec.starts_with("http")
                    && spec.split('#').next().unwrap_or(spec).ends_with(".git"))
                || (!spec.contains(':')
                    && !spec.starts_with('.')
                    && spec.split('#').next().unwrap_or(spec).matches('/').count() == 1
                    && !spec.starts_with('@')
                    && !spec.contains(' '));
            let pinned = spec.rsplit_once('#').is_some_and(|(_, rev)| is_commit(rev));
            if git && !pinned {
                out.push(PatternMatch {
                    rule_id: UNPINNED_GIT_DEPENDENCY,
                    line: first_line_containing(text, &format!("\"{name}\"")),
                });
            }
        }
    }
}

fn cargo_toml(text: &str, out: &mut Vec<PatternMatch>) {
    let Ok(manifest) = toml::from_str::<toml::Table>(text) else {
        return;
    };
    let mut tables: Vec<&toml::Table> = Vec::new();
    let sections = ["dependencies", "dev-dependencies", "build-dependencies"];
    for section in sections {
        tables.extend(manifest.get(section).and_then(toml::Value::as_table));
    }
    if let Some(workspace) = manifest.get("workspace").and_then(toml::Value::as_table) {
        tables.extend(
            workspace
                .get("dependencies")
                .and_then(toml::Value::as_table),
        );
    }
    for target in manifest
        .get("target")
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|t| t.values())
    {
        for section in sections {
            tables.extend(target.get(section).and_then(toml::Value::as_table));
        }
    }
    for dependency in tables
        .into_iter()
        .flat_map(|t| t.values())
        .filter_map(toml::Value::as_table)
    {
        let Some(url) = dependency.get("git").and_then(toml::Value::as_str) else {
            continue;
        };
        let pinned = dependency
            .get("rev")
            .and_then(toml::Value::as_str)
            .is_some_and(is_commit);
        if !pinned {
            out.push(PatternMatch {
                rule_id: UNPINNED_GIT_DEPENDENCY,
                line: first_line_containing(text, url),
            });
        }
    }
}

/// `RUN` instructions with their continuation lines, keyed by 0-based line.
fn docker_runs(text: &str) -> Vec<(usize, String)> {
    let mut runs = Vec::new();
    let mut current: Option<(usize, String)> = None;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if let Some((start, mut command)) = current.take() {
            let more = trimmed.ends_with('\\');
            command.push('\n');
            command.push_str(trimmed.trim_end_matches('\\'));
            if more {
                current = Some((start, command));
            } else {
                runs.push((start, command));
            }
            continue;
        }
        let Some(rest) = trimmed
            .strip_prefix("RUN ")
            .or_else(|| trimmed.strip_prefix("run "))
        else {
            continue;
        };
        let command = rest.trim_end_matches('\\').to_string();
        if trimmed.ends_with('\\') {
            current = Some((index, command));
        } else {
            runs.push((index, command));
        }
    }
    runs.extend(current);
    runs
}

fn command_parts<'r>(node: &Node<'r, StrDoc<Bash>>) -> Option<(String, Vec<String>)> {
    let command = if node.kind() == "command" {
        node.clone()
    } else {
        node.children().find(|c| c.kind() == "command")?
    };
    let mut name = command.field("name")?.text().to_string();
    let mut arguments: Vec<String> = command
        .field_children("argument")
        .map(|a| a.text().to_string())
        .collect();
    if matches!(name.as_str(), "sudo" | "env" | "command" | "exec") {
        let position = arguments
            .iter()
            .position(|a| !a.starts_with('-') && !a.contains('='))?;
        name = arguments.remove(position);
        arguments.drain(..position);
    }
    let name = name.rsplit('/').next().unwrap_or(&name).to_string();
    Some((name, arguments))
}

fn contains_command_text(node: &Node<'_, StrDoc<Bash>>, kinds: &[&str], words: &[&str]) -> bool {
    node.dfs()
        .any(|n| kinds.contains(&n.kind().as_ref()) && words.iter().any(|w| n.text().contains(w)))
}

/// Remote code piped into an interpreter, decoded payloads run through a
/// shell, and certificate checks switched off, in one shell snippet.
fn shell(snippet: &str, first_line: usize, remote_rule: &'static str, out: &mut Vec<PatternMatch>) {
    if !["curl", "wget", "base64", "eval"]
        .iter()
        .any(|w| snippet.contains(w))
    {
        return;
    }
    let tree = Bash.ast_grep(snippet);
    let root = tree.root();
    let mut push = |rule_id: &'static str, node: &Node<'_, StrDoc<Bash>>| {
        out.push(PatternMatch {
            rule_id,
            line: first_line + node.start_pos().line() + 1,
        });
    };
    for node in root.dfs() {
        match node.kind().as_ref() {
            "pipeline" => {
                let stages: Vec<(String, Vec<String>)> =
                    node.children().filter_map(|c| command_parts(&c)).collect();
                let Some((last, _)) = stages.last().filter(|_| stages.len() >= 2) else {
                    continue;
                };
                if !INTERPRETERS.contains(&last.as_str()) {
                    continue;
                }
                if stages
                    .iter()
                    .any(|(name, _)| name == "curl" || name == "wget")
                {
                    push(remote_rule, &node);
                } else if stages.iter().any(|(name, args)| {
                    name == "base64"
                        && args
                            .iter()
                            .any(|a| matches!(a.as_str(), "-d" | "-D" | "--decode"))
                }) {
                    push(OBFUSCATED_EXEC, &node);
                }
            }
            "command" => {
                let Some((name, arguments)) = command_parts(&node) else {
                    continue;
                };
                let fetches = ["curl", "wget"];
                if SHELLS.contains(&name.as_str())
                    && (arguments.iter().any(|a| a == "-c")
                        && contains_command_text(&node, &["command_substitution"], &fetches)
                        || contains_command_text(&node, &["process_substitution"], &fetches))
                {
                    push(remote_rule, &node);
                }
                if name == "eval"
                    && contains_command_text(
                        &node,
                        &["command_substitution"],
                        &["curl", "wget", "base64"],
                    )
                {
                    push(OBFUSCATED_EXEC, &node);
                }
                let insecure = match name.as_str() {
                    "curl" => arguments.iter().any(|a| {
                        a == "--insecure"
                            || (a.starts_with('-')
                                && !a.starts_with("--")
                                && a[1..].bytes().all(|b| b.is_ascii_alphabetic())
                                && a.contains('k'))
                    }),
                    "wget" => arguments.iter().any(|a| a == "--no-check-certificate"),
                    _ => false,
                };
                if insecure {
                    push(TLS_DISABLED, &node);
                }
            }
            _ => {}
        }
    }
}

fn workflow(text: &str, out: &mut Vec<PatternMatch>) {
    static UNTRUSTED: OnceLock<Regex> = OnceLock::new();
    let untrusted = UNTRUSTED.get_or_init(|| {
        Regex::new(concat!(
            r"\$\{\{\s*(?:github\.head_ref|github\.event\.(?:",
            r"issue\.(?:title|body)|pull_request\.(?:title|body|head\.ref|head\.label|head\.repo\.default_branch)",
            r"|comment\.body|review\.body|review_comment\.body|discussion\.(?:title|body)",
            r"|pages\.[^}]*\.page_name|(?:commits\.[^}]*|head_commit)\.(?:message|author\.(?:email|name))",
            r"))\s*\}\}"
        ))
        .expect("built-in rule")
    });
    let Ok(documents) = YamlLoader::load_from_str(text) else {
        return;
    };
    let Some(document) = documents.first() else {
        return;
    };
    let trigger = &document["on"];
    let pr_target = trigger.as_str() == Some("pull_request_target")
        || trigger
            .as_vec()
            .is_some_and(|v| v.iter().any(|t| t.as_str() == Some("pull_request_target")))
        || !trigger["pull_request_target"].is_badvalue();
    let mut push = |rule_id: &'static str, needle: &str| {
        out.push(PatternMatch {
            rule_id,
            line: first_line_containing(text, needle),
        });
    };
    if document["permissions"].as_str() == Some("write-all") {
        push(ACTIONS_WRITE_ALL, "write-all");
    }
    let jobs = document["jobs"]
        .as_hash()
        .into_iter()
        .flat_map(|jobs| jobs.values());
    for job in jobs {
        if job["permissions"].as_str() == Some("write-all") {
            push(ACTIONS_WRITE_ALL, "write-all");
        }
        for step in job["steps"].as_vec().into_iter().flatten() {
            let uses = step["uses"].as_str().unwrap_or("");
            if let Some((action, reference)) = uses.split_once('@') {
                let owner = action.split('/').next().unwrap_or("");
                if !uses.starts_with("./")
                    && !uses.starts_with("docker://")
                    && !matches!(owner, "actions" | "github")
                    && !is_commit(reference)
                {
                    push(ACTIONS_UNPINNED_ACTION, uses);
                }
            }
            if pr_target && uses.starts_with("actions/checkout") {
                if let Some(reference) = step["with"]["ref"].as_str() {
                    if reference.contains("github.event.pull_request.head")
                        || reference.contains("github.head_ref")
                    {
                        push(ACTIONS_PR_TARGET_CHECKOUT, reference);
                    }
                }
            }
            let mut scripts = vec![step["run"].as_str()];
            if uses.starts_with("actions/github-script") {
                scripts.push(step["with"]["script"].as_str());
            }
            for script in scripts.into_iter().flatten() {
                for found in untrusted.find_iter(script) {
                    push(ACTIONS_SCRIPT_INJECTION, found.as_str());
                }
            }
        }
    }
}

fn javascript<L: LanguageExt>(language: L, text: &str, out: &mut Vec<PatternMatch>) {
    if !["rejectUnauthorized", "eval", "Function", "child_process"]
        .iter()
        .any(|w| text.contains(w))
    {
        return;
    }
    let tree = language.ast_grep(text);
    let root = tree.root();
    let literal = |node: &Node<'_, StrDoc<L>>| match node.kind().as_ref() {
        "string" | "number" => true,
        "template_string" => !node.children().any(|c| c.kind() == "template_substitution"),
        _ => false,
    };
    let built = |node: &Node<'_, StrDoc<L>>| match node.kind().as_ref() {
        "template_string" => node.children().any(|c| c.kind() == "template_substitution"),
        "binary_expression" => true,
        _ => false,
    };
    let child_process = text.contains("child_process");
    let line = |node: &Node<'_, StrDoc<L>>| node.start_pos().line() + 1;
    for node in root.dfs() {
        match node.kind().as_ref() {
            "pair" => {
                let key = node
                    .field("key")
                    .map(|k| k.text().trim_matches(|c| c == '"' || c == '\'').to_string());
                let value = node.field("value").map(|v| v.kind().to_string());
                if key.as_deref() == Some("rejectUnauthorized") && value.as_deref() == Some("false")
                {
                    out.push(PatternMatch {
                        rule_id: JS_TLS_DISABLED,
                        line: line(&node),
                    });
                }
            }
            "call_expression" => {
                let Some(function) = node.field("function") else {
                    continue;
                };
                let arguments: Vec<_> = node
                    .field("arguments")
                    .map(|a| a.children().filter(|c| c.is_named()).collect())
                    .unwrap_or_default();
                let Some(first) = arguments.first() else {
                    continue;
                };
                let callee = function.text();
                let exec = match function.kind().as_ref() {
                    "identifier" => matches!(callee.as_ref(), "exec" | "execSync"),
                    "member_expression" => {
                        let property = function
                            .field("property")
                            .map(|p| p.text().to_string())
                            .unwrap_or_default();
                        let object = function
                            .field("object")
                            .map(|o| o.text().to_string())
                            .unwrap_or_default();
                        matches!(property.as_str(), "exec" | "execSync")
                            && (object.contains("child_process")
                                || matches!(object.as_str(), "cp" | "childProcess"))
                    }
                    _ => false,
                };
                if (callee == "eval" && !literal(first)) || (child_process && exec && built(first))
                {
                    out.push(PatternMatch {
                        rule_id: JS_DYNAMIC_EXEC,
                        line: line(&node),
                    });
                }
            }
            "new_expression" => {
                let constructor = node.field("constructor").map(|c| c.text().to_string());
                let arguments: Vec<_> = node
                    .field("arguments")
                    .map(|a| a.children().filter(|c| c.is_named()).collect())
                    .unwrap_or_default();
                if constructor.as_deref() == Some("Function")
                    && arguments.iter().any(|a| !literal(a))
                {
                    out.push(PatternMatch {
                        rule_id: JS_DYNAMIC_EXEC,
                        line: line(&node),
                    });
                }
            }
            _ => {}
        }
    }
}

fn python(text: &str, out: &mut Vec<PatternMatch>) {
    let triggers = [
        "subprocess",
        "os.system",
        "os.popen",
        "eval",
        "exec",
        "pickle",
        "marshal",
        "yaml",
        "verify",
        "dill",
    ];
    if !triggers.iter().any(|w| text.contains(w)) {
        return;
    }
    let tree = Python.ast_grep(text);
    let root = tree.root();
    let literal = |node: &Node<'_, StrDoc<Python>>| match node.kind().as_ref() {
        "string" => !node.dfs().any(|n| n.kind() == "interpolation"),
        "concatenated_string" => !node.dfs().any(|n| n.kind() == "interpolation"),
        "integer" => true,
        _ => false,
    };
    for node in root.dfs().filter(|n| n.kind() == "call") {
        let Some(function) = node.field("function").map(|f| f.text().to_string()) else {
            continue;
        };
        let arguments: Vec<_> = node
            .field("arguments")
            .map(|a| {
                a.children()
                    .filter(|c| c.is_named() && c.kind() != "comment")
                    .collect()
            })
            .unwrap_or_default();
        let keyword = |name: &str| {
            arguments.iter().find_map(|a| {
                (a.kind() == "keyword_argument"
                    && a.field("name").is_some_and(|n| n.text() == name))
                .then(|| a.field("value").map(|v| v.text().to_string()))
                .flatten()
            })
        };
        let positional: Vec<_> = arguments
            .iter()
            .filter(|a| a.kind() != "keyword_argument")
            .collect();
        let dynamic_first = positional.first().is_some_and(|a| !literal(a));
        let line = node.start_pos().line() + 1;
        let shell = function
            .strip_prefix("subprocess.")
            .is_some_and(|f| matches!(f, "run" | "call" | "Popen" | "check_output" | "check_call"))
            && keyword("shell").as_deref() == Some("True");
        let command = matches!(
            function.as_str(),
            "os.system" | "os.popen" | "eval" | "exec"
        ) && dynamic_first;
        if shell || command {
            out.push(PatternMatch {
                rule_id: PYTHON_SHELL_EXEC,
                line,
            });
        }
        let unsafe_load = matches!(
            function.as_str(),
            "pickle.load"
                | "pickle.loads"
                | "cPickle.load"
                | "cPickle.loads"
                | "dill.load"
                | "dill.loads"
                | "marshal.load"
                | "marshal.loads"
                | "yaml.unsafe_load"
        ) || (function == "yaml.load"
            && !keyword("Loader").is_some_and(|l| l.contains("Safe"))
            && !positional.get(1).is_some_and(|l| l.text().contains("Safe")));
        if unsafe_load {
            out.push(PatternMatch {
                rule_id: PYTHON_UNSAFE_DESERIALIZATION,
                line,
            });
        }
        if keyword("verify").as_deref() == Some("False") {
            out.push(PatternMatch {
                rule_id: TLS_DISABLED,
                line,
            });
        }
    }
}

#[cfg(test)]
#[path = "patterns_tests.rs"]
mod tests;
