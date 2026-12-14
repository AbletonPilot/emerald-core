//! Locked dependency versions for the OSV.dev query. File coverage and the
//! choices below follow OSV-Scanner's extractor table
//! (`pkg/osvscanner/internal/scanners/lockfile.go:48-80`, Apache-2.0) and the
//! osv-scalibr extractors it names; no code is copied. Go versions drop the `v`
//! prefix like osv-scalibr `gomod.go:145`.
//!
//! Only public-registry packages are kept: the project itself, workspace
//! members, path/git/link dependencies and private registries are dropped, so a
//! query never carries a project or internal package name.

use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Package {
    pub ecosystem: &'static str,
    pub name: String,
    pub version: String,
    /// 1-based line of the entry in its lockfile; 0 when the format hides it.
    pub line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    NpmLock,
    Pnpm,
    Yarn,
    Cargo,
    Poetry,
    Uv,
    Requirements,
    GoMod,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub packages: Vec<Package>,
    /// requirements.txt lines without an exact `==` version.
    pub unpinned: usize,
}

const UNSUPPORTED: &[&str] = &[
    "Gemfile.lock",
    "composer.lock",
    "Pipfile.lock",
    "pdm.lock",
    "pylock.toml",
    "bun.lock",
    "bun.lockb",
    "deno.lock",
    "gradle.lockfile",
    "packages.lock.json",
    "mix.lock",
    "pubspec.lock",
    "conan.lock",
    "Podfile.lock",
    "Package.resolved",
    "renv.lock",
    "stack.yaml.lock",
];

/// `path` is relative with `/` separators.
pub(crate) fn kind(path: &str) -> Option<Kind> {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    Some(match name {
        "package-lock.json" | "npm-shrinkwrap.json" => Kind::NpmLock,
        "pnpm-lock.yaml" => Kind::Pnpm,
        "yarn.lock" => Kind::Yarn,
        "Cargo.lock" => Kind::Cargo,
        "poetry.lock" => Kind::Poetry,
        "uv.lock" => Kind::Uv,
        "go.mod" => Kind::GoMod,
        _ if name.ends_with(".txt")
            && (name.starts_with("requirements")
                || dir == "requirements"
                || dir.ends_with("/requirements")) =>
        {
            Kind::Requirements
        }
        _ => return None,
    })
}

pub(crate) fn is_unsupported(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    UNSUPPORTED.contains(&name)
}

pub(crate) fn parse(kind: Kind, text: &str) -> Option<Parsed> {
    let packages = match kind {
        Kind::NpmLock => npm_lock(text)?,
        Kind::Pnpm => pnpm(text),
        Kind::Yarn => yarn(text),
        Kind::Cargo => cargo(text)?,
        Kind::Poetry => toml_packages(text, "PyPI", |entry| entry.get("source").is_none())?,
        Kind::Uv => toml_packages(text, "PyPI", |entry| {
            entry
                .get("source")
                .and_then(|source| source.get("registry"))
                .and_then(toml::Value::as_str)
                .is_some_and(|registry| registry.contains("pypi.org"))
        })?,
        Kind::Requirements => return Some(requirements(text)),
        Kind::GoMod => go_mod(text),
    };
    Some(Parsed {
        packages,
        unpinned: 0,
    })
}

fn starts_with_digit(version: &str) -> bool {
    version.as_bytes().first().is_some_and(u8::is_ascii_digit)
}

fn package(ecosystem: &'static str, name: &str, version: &str, line: usize) -> Package {
    Package {
        ecosystem,
        name: name.to_string(),
        version: version.to_string(),
        line,
    }
}

fn is_public_npm(resolved: &str) -> bool {
    [
        "https://registry.npmjs.org/",
        "https://registry.yarnpkg.com/",
    ]
    .iter()
    .any(|prefix| resolved.starts_with(prefix))
}

fn npm_lock(text: &str) -> Option<Vec<Package>> {
    let lock: Value = serde_json::from_str(text).ok()?;
    let mut out = Vec::new();
    if let Some(entries) = lock.get("packages").and_then(Value::as_object) {
        let mut lines = HashMap::new();
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix('"') {
                if let Some((key, _)) = rest.split_once("\": {") {
                    lines.insert(key, index + 1);
                }
            }
        }
        for (key, entry) in entries {
            // "" is the project; keys outside node_modules are workspace folders.
            let Some(at) = key.rfind("node_modules/") else {
                continue;
            };
            if entry.get("link").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&key[at + "node_modules/".len()..]);
            npm_entry(
                entry,
                name,
                lines.get(key.as_str()).copied().unwrap_or(0),
                &mut out,
            );
        }
    } else if let Some(dependencies) = lock.get("dependencies") {
        npm_v1(dependencies, &mut out);
    } else {
        return None;
    }
    Some(out)
}

fn npm_entry(entry: &Value, name: &str, line: usize, out: &mut Vec<Package>) {
    let Some(version) = entry.get("version").and_then(Value::as_str) else {
        return;
    };
    let public = entry
        .get("resolved")
        .and_then(Value::as_str)
        .is_none_or(is_public_npm);
    if public && starts_with_digit(version) {
        out.push(package("npm", name, version, line));
    }
}

fn npm_v1(dependencies: &Value, out: &mut Vec<Package>) {
    for (name, entry) in dependencies.as_object().into_iter().flatten() {
        npm_entry(entry, name, 0, out);
        if let Some(nested) = entry.get("dependencies") {
            npm_v1(nested, out);
        }
    }
}

/// Keys of the top-level `packages:` map, read line by line so lines survive:
/// v5 `/name/1.0.0_peer:`, v6 `/name@1.0.0(peer):`, v9 `name@1.0.0:`.
fn pnpm(text: &str) -> Vec<Package> {
    let mut out = Vec::new();
    let mut in_packages = false;
    for (index, line) in text.lines().enumerate() {
        if !line.starts_with(' ') && !line.is_empty() {
            in_packages = line.trim_end() == "packages:";
            continue;
        }
        let is_key = line.starts_with("  ") && !line.starts_with("   ");
        let Some(key) = line.trim().strip_suffix(':') else {
            continue;
        };
        if !in_packages || !is_key {
            continue;
        }
        let key = key.trim_matches(|c| c == '\'' || c == '"');
        let key = key.strip_prefix('/').unwrap_or(key);
        let key = key.split('(').next().unwrap_or(key);
        // A v5 peer suffix (`_react@18.0.0`) also holds an `@`; a real npm name
        // has no `/` unless it is `@scope/name`.
        let npm_name = |name: &str| match name.strip_prefix('@') {
            Some(scoped) => scoped.matches('/').count() == 1,
            None => !name.contains('/'),
        };
        let (name, version) = match key.rfind('@') {
            Some(at) if at > 0 && npm_name(&key[..at]) => (&key[..at], &key[at + 1..]),
            _ => match key.rsplit_once('/') {
                Some((name, version)) => (name, version.split('_').next().unwrap_or(version)),
                None => continue,
            },
        };
        if starts_with_digit(version) && !name.contains(':') {
            out.push(package("npm", name, version, index + 1));
        }
    }
    out
}

/// yarn v1 (`version "1.0.0"`, `resolved "…"`) and berry (`version: 1.0.0`,
/// `resolution: "name@npm:1.0.0"`).
fn yarn(text: &str) -> Vec<Package> {
    struct Entry<'a> {
        name: &'a str,
        line: usize,
        version: Option<&'a str>,
        resolved: Option<&'a str>,
        resolution: Option<&'a str>,
    }
    fn flush(entry: Option<Entry<'_>>, out: &mut Vec<Package>) {
        let Some(entry) = entry else { return };
        let Some(version) = entry.version else { return };
        let registry = match (entry.resolution, entry.resolved) {
            (Some(resolution), _) => resolution.contains("@npm:"),
            (None, Some(resolved)) => is_public_npm(resolved),
            (None, None) => true,
        };
        if registry && starts_with_digit(version) && !entry.name.contains(':') {
            out.push(package("npm", entry.name, version, entry.line));
        }
    }
    let mut out = Vec::new();
    let mut current: Option<Entry<'_>> = None;
    for (index, line) in text.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') {
            flush(current.take(), &mut out);
            let Some(header) = line.trim_end().strip_suffix(':') else {
                continue;
            };
            if header == "__metadata" {
                continue;
            }
            let spec = header
                .split(", ")
                .next()
                .unwrap_or(header)
                .trim_matches('"');
            let Some(at) = spec.rfind('@').filter(|at| *at > 0) else {
                continue;
            };
            current = Some(Entry {
                name: &spec[..at],
                line: index + 1,
                version: None,
                resolved: None,
                resolution: None,
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            continue;
        };
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("version ")
            .or_else(|| trimmed.strip_prefix("version: "))
        {
            entry.version = Some(rest.trim().trim_matches('"'));
        } else if let Some(rest) = trimmed.strip_prefix("resolved ") {
            entry.resolved = Some(rest.trim().trim_matches('"'));
        } else if let Some(rest) = trimmed.strip_prefix("resolution: ") {
            entry.resolution = Some(rest.trim().trim_matches('"'));
        }
    }
    flush(current, &mut out);
    out
}

fn cargo(text: &str) -> Option<Vec<Package>> {
    let lock: cargo_lock::Lockfile = text.parse().ok()?;
    let lines = name_version_lines(text);
    Some(
        lock.packages
            .iter()
            .filter(|p| p.source.as_ref().is_some_and(|s| s.is_default_registry()))
            .map(|p| {
                let (name, version) = (p.name.as_str(), p.version.to_string());
                let line = lines.get(&(name, version.as_str())).copied().unwrap_or(0);
                package("crates.io", name, &version, line)
            })
            .collect(),
    )
}

/// `name = "…"` followed by `version = "…"`, as Cargo, Poetry and uv write them.
fn name_version_lines(text: &str) -> HashMap<(&str, &str), usize> {
    let mut lines = HashMap::new();
    let mut name: Option<(&str, usize)> = None;
    for (index, line) in text.lines().enumerate() {
        if let Some(rest) = line.strip_prefix("name = ") {
            name = Some((rest.trim_matches('"'), index + 1));
        } else if let (Some(rest), Some((current, at))) = (line.strip_prefix("version = "), name) {
            lines.insert((current, rest.trim_matches('"')), at);
            name = None;
        }
    }
    lines
}

fn toml_packages(
    text: &str,
    ecosystem: &'static str,
    keep: impl Fn(&toml::Table) -> bool,
) -> Option<Vec<Package>> {
    let lock: toml::Table = toml::from_str(text).ok()?;
    let lines = name_version_lines(text);
    let entries = lock.get("package").and_then(toml::Value::as_array);
    Some(
        entries
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_table)
            .filter(|entry| keep(entry))
            .filter_map(|entry| {
                let name = entry.get("name")?.as_str()?;
                let version = entry.get("version")?.as_str()?;
                let line = lines.get(&(name, version)).copied().unwrap_or(0);
                Some(package(ecosystem, name, version, line))
            })
            .collect(),
    )
}

/// Exact `name==version` lines; ranges, URLs and options are not queried.
fn requirements(text: &str) -> Parsed {
    let mut parsed = Parsed::default();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.split(" #").next().unwrap_or(raw).trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('-') || line.ends_with('\\')
        {
            continue;
        }
        let line = line.split(';').next().unwrap_or(line);
        let line = line.split(" --").next().unwrap_or(line).trim();
        if line.contains("://") || line.contains(" @ ") {
            continue;
        }
        match line.split_once("==") {
            Some((name, version)) if !version.starts_with('=') && !version.contains('*') => {
                let name = name.split('[').next().unwrap_or(name).trim();
                let version = version.trim();
                if !name.is_empty() && starts_with_digit(version) {
                    parsed
                        .packages
                        .push(package("PyPI", name, version, index + 1));
                }
            }
            _ => parsed.unpinned += 1,
        }
    }
    parsed
}

/// `require` lines and blocks; `replace` swaps a module for another version or
/// drops it when it points at a local folder.
fn go_mod(text: &str) -> Vec<Package> {
    let mut required: Vec<(String, String, usize)> = Vec::new();
    let mut replaced: Vec<(String, Option<(String, String)>)> = Vec::new();
    let mut block = "";
    for (index, raw) in text.lines().enumerate() {
        let line = raw.split("//").next().unwrap_or(raw).trim();
        if line == ")" {
            block = "";
            continue;
        }
        let (verb, rest) = match line.split_once(char::is_whitespace) {
            Some((verb @ ("require" | "replace"), rest)) if rest.trim() == "(" => {
                block = verb;
                continue;
            }
            Some((verb @ ("require" | "replace"), rest)) => (verb, rest.trim()),
            _ if !block.is_empty() => (block, line),
            _ => continue,
        };
        let fields: Vec<&str> = rest.split_whitespace().collect();
        match (verb, fields.as_slice()) {
            ("require", [module, version]) => {
                required.push((module.to_string(), version.to_string(), index + 1));
            }
            // `old [version] => ./local/path`
            ("replace", [old, .., "=>", _path]) => replaced.push((old.to_string(), None)),
            ("replace", [old, .., "=>", new, version]) => {
                replaced.push((
                    old.to_string(),
                    Some((new.to_string(), version.to_string())),
                ));
            }
            _ => {}
        }
    }
    required
        .into_iter()
        .filter_map(|(module, version, line)| {
            let (module, version) = match replaced.iter().find(|(old, _)| *old == module) {
                Some((_, None)) => return None,
                Some((_, Some((new, version)))) => (new.clone(), version.clone()),
                None => (module, version),
            };
            let version = version.trim_start_matches('v');
            starts_with_digit(version).then(|| package("Go", &module, version, line))
        })
        .collect()
}

#[cfg(test)]
#[path = "lockfiles_tests.rs"]
mod tests;
