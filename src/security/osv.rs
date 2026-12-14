//! OSV.dev request bodies and response parsing. The app sends the bodies; this
//! module never opens a connection. A query holds only ecosystem, package name
//! and version (OSV schema; RustSec advisories are part of OSV's crates.io data).
//! `querybatch` answers with advisory ids only, so the app fetches the details
//! of found ids (`GET /v1/vulns/{id}`) for severity and the fixed version.

use super::{
    fingerprint, Category, Dependency, Finding, GitState, Likelihood, LockedPackage, Severity,
};
use serde_json::{json, Value};
use std::cmp::Ordering;

/// OSV.dev accepts up to 1,000 queries in one `querybatch` request.
pub(crate) const BATCH_SIZE: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Query {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    pub queries: Vec<Query>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchResult {
    pub matches: Vec<(Query, Vec<String>)>,
    /// Queries that still have pages, with their page tokens in the body.
    pub next: Option<Batch>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advisory {
    pub id: String,
    pub severity: Severity,
    pub fixed_version: Option<String>,
}

fn query_json(query: &Query, page_token: Option<&str>) -> Value {
    let mut value = json!({
        "package": { "ecosystem": query.ecosystem, "name": query.name },
        "version": query.version,
    });
    if let Some(token) = page_token {
        value["page_token"] = json!(token);
    }
    value
}

fn body(queries: impl Iterator<Item = Value>) -> String {
    json!({ "queries": queries.collect::<Vec<_>>() }).to_string()
}

/// Unique packages, sorted, split into request-sized batches.
pub(crate) fn batches(packages: &[LockedPackage]) -> Vec<Batch> {
    let mut queries: Vec<Query> = packages
        .iter()
        .map(|p| Query {
            ecosystem: p.ecosystem.clone(),
            name: p.name.clone(),
            version: p.version.clone(),
        })
        .collect();
    queries.sort();
    queries.dedup();
    queries
        .chunks(BATCH_SIZE)
        .map(|chunk| Batch {
            body: body(chunk.iter().map(|q| query_json(q, None))),
            queries: chunk.to_vec(),
        })
        .collect()
}

pub(crate) fn parse_batch(queries: &[Query], response: &str) -> Result<BatchResult, String> {
    let response: Value = serde_json::from_str(response).map_err(|e| e.to_string())?;
    let results = response
        .get("results")
        .and_then(Value::as_array)
        .ok_or("missing results")?;
    if results.len() != queries.len() {
        return Err(format!(
            "{} results for {} queries",
            results.len(),
            queries.len()
        ));
    }
    let mut matches = Vec::new();
    let mut pending = Vec::new();
    for (query, result) in queries.iter().zip(results) {
        let ids: Vec<String> = result
            .get("vulns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.get("id").and_then(Value::as_str).map(str::to_string))
            .collect();
        if !ids.is_empty() {
            matches.push((query.clone(), ids));
        }
        if let Some(token) = result.get("next_page_token").and_then(Value::as_str) {
            pending.push((query.clone(), token.to_string()));
        }
    }
    let next = (!pending.is_empty()).then(|| Batch {
        body: body(pending.iter().map(|(q, token)| query_json(q, Some(token)))),
        queries: pending.into_iter().map(|(q, _)| q).collect(),
    });
    Ok(BatchResult { matches, next })
}

/// Numeric-aware version order: `1.10.0` after `1.9.2`.
fn compare_versions(a: &str, b: &str) -> Ordering {
    let parts = |v: &str| -> Vec<u64> {
        v.split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .map(|p| p.parse().unwrap_or(u64::MAX))
            .collect()
    };
    parts(a).cmp(&parts(b))
}

/// Severity from the GitHub advisory label OSV carries; unknown otherwise.
/// The fixed version is the lowest fix above `installed` for this package.
pub(crate) fn parse_vulnerability(
    body: &str,
    ecosystem: &str,
    name: &str,
    installed: &str,
) -> Result<Advisory, String> {
    let record: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let id = record
        .get("id")
        .and_then(Value::as_str)
        .ok_or("missing id")?
        .to_string();
    let label = record
        .pointer("/database_specific/severity")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_uppercase();
    let severity = match label.as_str() {
        "CRITICAL" | "HIGH" => Severity::High,
        "MODERATE" | "MEDIUM" => Severity::Medium,
        "LOW" => Severity::Low,
        _ => Severity::NeedsReview,
    };
    let mut fixes: Vec<String> = record
        .get("affected")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|a| {
            a.pointer("/package/ecosystem").and_then(Value::as_str) == Some(ecosystem)
                && a.pointer("/package/name").and_then(Value::as_str) == Some(name)
        })
        .flat_map(|a| {
            a.get("ranges")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .flat_map(|r| {
            r.get("events")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(|e| e.get("fixed").and_then(Value::as_str).map(str::to_string))
        .filter(|fixed| compare_versions(fixed, installed) == Ordering::Greater)
        .collect();
    fixes.sort_by(|a, b| compare_versions(a, b));
    Ok(Advisory {
        id,
        severity,
        fixed_version: fixes.into_iter().next(),
    })
}

/// One finding per locked package with advisories. Its severity is the worst
/// known one; the fixed version is the highest fix any advisory needs.
pub(crate) fn findings(
    packages: &[LockedPackage],
    matches: &[(Query, Vec<String>)],
    advisories: &[Advisory],
) -> Vec<Finding> {
    let mut out = Vec::new();
    for package in packages {
        let Some((_, ids)) = matches.iter().find(|(q, _)| {
            q.ecosystem == package.ecosystem
                && q.name == package.name
                && q.version == package.version
        }) else {
            continue;
        };
        let known: Vec<&Advisory> = ids
            .iter()
            .filter_map(|id| advisories.iter().find(|a| a.id == *id))
            .collect();
        let severity = known
            .iter()
            .map(|a| a.severity)
            .min()
            .unwrap_or(Severity::NeedsReview);
        let fixed_version = known
            .iter()
            .filter_map(|a| a.fixed_version.clone())
            .max_by(|a, b| compare_versions(a, b));
        let mut ids = ids.clone();
        ids.sort_by_key(|id| {
            known
                .iter()
                .find(|a| a.id == *id)
                .map_or(Severity::NeedsReview, |a| a.severity)
        });
        let evidence = format!("{}@{}", package.name, package.version);
        out.push(Finding {
            category: Category::Dependency,
            severity,
            rule_id: ids.join(", "),
            path: package.path.clone(),
            line: package.line,
            fingerprint: fingerprint(&[
                "dependency",
                &package.ecosystem,
                &package.name,
                &package.version,
                &package.path,
            ]),
            evidence,
            masked_value: String::new(),
            git: GitState::Unknown,
            false_positive: Likelihood::Low,
            dependency: Some(Dependency {
                ecosystem: package.ecosystem.clone(),
                name: package.name.clone(),
                version: package.version.clone(),
                fixed_version,
            }),
            test_code: false,
        });
    }
    super::mark_test_code(&mut out);
    out.sort_by(|a, b| {
        (a.test_code, a.severity, &a.path, a.line).cmp(&(b.test_code, b.severity, &b.path, b.line))
    });
    out
}

#[cfg(test)]
#[path = "osv_tests.rs"]
mod tests;
