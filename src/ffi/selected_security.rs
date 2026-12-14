//! Project Security Check across UniFFI. The scan is read-only and returns
//! masked values only; OSV.dev bodies are built and parsed here while the app
//! performs the consented request (`security::osv`).
use super::*;
use crate::security::{self, osv};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSecuritySeverity {
    High,
    Medium,
    Low,
    NeedsReview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSecurityCategory {
    Secret,
    Dependency,
    Pattern,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSecurityGitState {
    Tracked,
    LocalOnly,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSecurityLikelihood {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSecurityDependency {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    pub fixed_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSecurityFinding {
    pub category: FfiSecurityCategory,
    pub severity: FfiSecuritySeverity,
    /// Gitleaks rule id, Emerald pattern id, or OSV advisory ids.
    pub rule_id: String,
    /// Relative to the selected folder.
    pub path: String,
    /// 1-based; 0 when the finding is the whole file.
    pub line: u32,
    /// One masked line of context.
    pub evidence: String,
    /// `abcd••••` for secrets, empty otherwise.
    pub masked_value: String,
    pub git: FfiSecurityGitState,
    pub false_positive: FfiSecurityLikelihood,
    pub fingerprint: String,
    pub dependency: Option<FfiSecurityDependency>,
    /// In tests or test data: already one step lower; shown in its own group, outside the counts.
    pub test_code: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSecurityLockfileState {
    Read { packages: u32, unpinned: u32 },
    Unsupported,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSecurityLockfile {
    pub path: String,
    pub state: FfiSecurityLockfileState,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSecurityPackage {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
    pub path: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSecurityReport {
    pub findings: Vec<FfiSecurityFinding>,
    pub packages: Vec<FfiSecurityPackage>,
    pub lockfiles: Vec<FfiSecurityLockfile>,
    pub scanned_files: u64,
    pub skipped_files: u64,
    pub skipped_folders: u64,
    pub truncated: bool,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOsvQuery {
    pub ecosystem: String,
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOsvBatch {
    pub queries: Vec<FfiOsvQuery>,
    /// The exact JSON to POST to `/v1/querybatch`.
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOsvMatch {
    pub query: FfiOsvQuery,
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOsvBatchResult {
    pub matches: Vec<FfiOsvMatch>,
    pub next: Option<FfiOsvBatch>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOsvAdvisory {
    pub id: String,
    pub severity: FfiSecuritySeverity,
    pub fixed_version: Option<String>,
}

impl From<security::Severity> for FfiSecuritySeverity {
    fn from(value: security::Severity) -> Self {
        match value {
            security::Severity::High => Self::High,
            security::Severity::Medium => Self::Medium,
            security::Severity::Low => Self::Low,
            security::Severity::NeedsReview => Self::NeedsReview,
        }
    }
}

impl From<FfiSecuritySeverity> for security::Severity {
    fn from(value: FfiSecuritySeverity) -> Self {
        match value {
            FfiSecuritySeverity::High => Self::High,
            FfiSecuritySeverity::Medium => Self::Medium,
            FfiSecuritySeverity::Low => Self::Low,
            FfiSecuritySeverity::NeedsReview => Self::NeedsReview,
        }
    }
}

impl From<security::Finding> for FfiSecurityFinding {
    fn from(f: security::Finding) -> Self {
        Self {
            category: match f.category {
                security::Category::Secret => FfiSecurityCategory::Secret,
                security::Category::Dependency => FfiSecurityCategory::Dependency,
                security::Category::Pattern => FfiSecurityCategory::Pattern,
            },
            severity: f.severity.into(),
            rule_id: f.rule_id,
            path: f.path,
            line: f.line,
            evidence: f.evidence,
            masked_value: f.masked_value,
            git: match f.git {
                security::GitState::Tracked => FfiSecurityGitState::Tracked,
                security::GitState::LocalOnly => FfiSecurityGitState::LocalOnly,
                security::GitState::Unknown => FfiSecurityGitState::Unknown,
            },
            false_positive: match f.false_positive {
                security::Likelihood::Low => FfiSecurityLikelihood::Low,
                security::Likelihood::Medium => FfiSecurityLikelihood::Medium,
                security::Likelihood::High => FfiSecurityLikelihood::High,
            },
            fingerprint: f.fingerprint,
            dependency: f.dependency.map(|d| FfiSecurityDependency {
                ecosystem: d.ecosystem,
                name: d.name,
                version: d.version,
                fixed_version: d.fixed_version,
            }),
            test_code: f.test_code,
        }
    }
}

impl From<security::LockedPackage> for FfiSecurityPackage {
    fn from(p: security::LockedPackage) -> Self {
        Self {
            ecosystem: p.ecosystem,
            name: p.name,
            version: p.version,
            path: p.path,
            line: p.line,
        }
    }
}

impl From<FfiSecurityPackage> for security::LockedPackage {
    fn from(p: FfiSecurityPackage) -> Self {
        Self {
            ecosystem: p.ecosystem,
            name: p.name,
            version: p.version,
            path: p.path,
            line: p.line,
        }
    }
}

impl From<osv::Query> for FfiOsvQuery {
    fn from(q: osv::Query) -> Self {
        Self {
            ecosystem: q.ecosystem,
            name: q.name,
            version: q.version,
        }
    }
}

impl From<FfiOsvQuery> for osv::Query {
    fn from(q: FfiOsvQuery) -> Self {
        Self {
            ecosystem: q.ecosystem,
            name: q.name,
            version: q.version,
        }
    }
}

impl From<osv::Batch> for FfiOsvBatch {
    fn from(b: osv::Batch) -> Self {
        Self {
            queries: b.queries.into_iter().map(Into::into).collect(),
            body: b.body,
        }
    }
}

fn unreadable(error: String) -> EmeraldError {
    EmeraldError::InputUnavailable {
        msg: format!("OSV.dev response could not be read: {error}"),
    }
}

#[uniffi::export]
impl EmeraldEngine {
    /// Read-only security check of a registered folder. Errors never name files.
    pub fn scan_project_security_selected_root(
        &self,
        authority_id: String,
        callback: Box<dyn FfiProgressCallback>,
        cancel_token: &CancellationToken,
    ) -> Result<FfiSecurityReport, EmeraldError> {
        crate::ffi::safe_call(AssertUnwindSafe(|| {
            let root = self.resolve_selected_root(&authority_id)?;
            let progress = BoundedProgressSender::new(callback);
            let report = security::scan(
                root.path(),
                &|| cancel_token.is_cancelled(),
                &|phase, current, total| {
                    progress.send(FfiProgressInfo {
                        current,
                        total,
                        message: match phase {
                            security::Phase::Listing => "listing".into(),
                            security::Phase::Reading => "reading".into(),
                        },
                        percentage: if total == 0 {
                            0.0
                        } else {
                            current as f64 / total as f64 * 99.0
                        },
                    })
                },
            )
            .map_err(|_| EmeraldError::ScanFailed {
                msg: "Security rules are unavailable".into(),
            })?;
            Ok(FfiSecurityReport {
                findings: report.findings.into_iter().map(Into::into).collect(),
                packages: report.packages.into_iter().map(Into::into).collect(),
                lockfiles: report
                    .lockfiles
                    .into_iter()
                    .map(|l| FfiSecurityLockfile {
                        path: l.path,
                        state: match l.state {
                            security::LockfileState::Read { packages, unpinned } => {
                                FfiSecurityLockfileState::Read { packages, unpinned }
                            }
                            security::LockfileState::Unsupported => {
                                FfiSecurityLockfileState::Unsupported
                            }
                            security::LockfileState::Unreadable => {
                                FfiSecurityLockfileState::Unreadable
                            }
                        },
                    })
                    .collect(),
                scanned_files: report.scanned_files,
                skipped_files: report.skipped_files,
                skipped_folders: report.skipped_folders,
                truncated: report.truncated,
                cancelled: report.cancelled,
            })
        }))
    }

    /// Request-sized `querybatch` bodies holding only ecosystem, name and version.
    pub fn security_osv_batches(&self, packages: Vec<FfiSecurityPackage>) -> Vec<FfiOsvBatch> {
        let packages: Vec<security::LockedPackage> = packages.into_iter().map(Into::into).collect();
        osv::batches(&packages)
            .into_iter()
            .map(Into::into)
            .collect()
    }

    pub fn security_osv_parse_batch(
        &self,
        queries: Vec<FfiOsvQuery>,
        response: String,
    ) -> Result<FfiOsvBatchResult, EmeraldError> {
        let queries: Vec<osv::Query> = queries.into_iter().map(Into::into).collect();
        let result = osv::parse_batch(&queries, &response).map_err(unreadable)?;
        Ok(FfiOsvBatchResult {
            matches: result
                .matches
                .into_iter()
                .map(|(query, ids)| FfiOsvMatch {
                    query: query.into(),
                    ids,
                })
                .collect(),
            next: result.next.map(Into::into),
        })
    }

    pub fn security_osv_parse_vulnerability(
        &self,
        body: String,
        ecosystem: String,
        name: String,
        installed: String,
    ) -> Result<FfiOsvAdvisory, EmeraldError> {
        let advisory =
            osv::parse_vulnerability(&body, &ecosystem, &name, &installed).map_err(unreadable)?;
        Ok(FfiOsvAdvisory {
            id: advisory.id,
            severity: advisory.severity.into(),
            fixed_version: advisory.fixed_version,
        })
    }

    pub fn security_dependency_findings(
        &self,
        packages: Vec<FfiSecurityPackage>,
        matches: Vec<FfiOsvMatch>,
        advisories: Vec<FfiOsvAdvisory>,
    ) -> Vec<FfiSecurityFinding> {
        let packages: Vec<security::LockedPackage> = packages.into_iter().map(Into::into).collect();
        let matches: Vec<(osv::Query, Vec<String>)> = matches
            .into_iter()
            .map(|m| (m.query.into(), m.ids))
            .collect();
        let advisories: Vec<osv::Advisory> = advisories
            .into_iter()
            .map(|a| osv::Advisory {
                id: a.id,
                severity: a.severity.into(),
                fixed_version: a.fixed_version,
            })
            .collect();
        osv::findings(&packages, &matches, &advisories)
            .into_iter()
            .map(Into::into)
            .collect()
    }
}

#[cfg(test)]
#[path = "selected_security_tests.rs"]
mod tests;
