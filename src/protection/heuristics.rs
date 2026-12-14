//! Behavioral heuristics for malware detection (MVCS-2.2).
//!
//! Catches threats that signature-based rules miss by analyzing *behavior*
//! signals rather than known indicators:
//!
//! 1. **Shannon entropy** on a bundle's `CFBundleExecutable`. Packed, encrypted,
//!    or obfuscated Mach-O binaries show near-maximum entropy (≥7.2 bits/byte)
//!    — typical of UPX-packed payloads, XOR-encoded droppers, and custom
//!    crypters. Legitimate compiled code sits around 5.5–6.5 bits/byte.
//! 2. **Unsigned / untrusted launcher**. LaunchAgent and LaunchDaemon plists
//!    whose target binary is unsigned or signed by a non-Apple, non-Developer-ID
//!    certificate are a classic persistence vector for adware.
//! 3. **Unsigned app bundle** inside user-writable locations (`~/Downloads`,
//!    `~/Applications`). An unsigned `.app` that Gatekeeper would reject on
//!    first launch is already a strong signal worth surfacing.
//!
//! The heuristics layer sits *alongside* the signature scanner and YARA-X
//! engine — callers merge its findings into the threat list. A single path can
//! appear multiple times with different heuristic reasons; downstream dedup
//! in [`crate::protection::scanner::MalwareScanner::scan_paths_with_depth`]
//! handles overlap with rule matches.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
use rayon::prelude::*;
use tracing::debug;
#[cfg(test)]
use walkdir::WalkDir;

use crate::cleaner::FileIdentity;
use crate::models::protection::{ThreatCategory, ThreatInfo, ThreatSeverity};
use crate::protection::scanner::{
    codesign_verify_deep_with, launch_agent_issuer_with, CodesignStatus, IssuerKind,
};
use crate::utils::{CommandRunner, SystemCommandRunner};

/// Default Shannon entropy threshold (bits/byte) above which a Mach-O
/// executable is flagged as likely packed/encrypted.
///
/// Rationale: UPX-packed binaries typically sit at 7.8–8.0, AES-encrypted
/// payloads at 7.95+, Apple-signed compiled code at 5.5–6.5. 7.2 gives a
/// comfortable margin over compiled code without false-flagging stripped
/// release binaries with embedded resources.
pub const DEFAULT_ENTROPY_THRESHOLD: f64 = 7.2;

/// Maximum bytes read from a candidate binary for entropy computation.
/// 4 MiB is more than enough to differentiate packed vs. compiled; full
/// binaries (e.g. Xcode at 6 GiB) should not be fully hashed every scan.
pub const ENTROPY_SAMPLE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PLIST_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeuristicScanIssue {
    FileTooLarge,
    InputUnavailable,
    IdentityChanged,
}

pub(crate) struct ControlledHeuristicScan {
    pub threats: Vec<ThreatInfo>,
    pub cancelled: bool,
    pub issue: Option<HeuristicScanIssue>,
}

/// Reasons a behavioral heuristic fires. Each variant maps to a distinct
/// `ThreatInfo` on conversion so the UI can explain *why* the file was
/// flagged, not just *that* it was flagged.
#[derive(Debug, Clone, PartialEq)]
pub enum HeuristicReason {
    /// Mach-O executable's Shannon entropy exceeded the configured threshold.
    /// Indicates packing, encryption, or obfuscation.
    HighEntropyExecutable { entropy: f64, threshold: f64 },
    /// `.app` bundle has no code signature at all.
    UnsignedAppBundle,
    /// LaunchAgent/Daemon target binary has no code signature.
    UnsignedLauncher { plist: PathBuf },
    /// LaunchAgent/Daemon target binary is signed, but not by Apple or with
    /// a valid Developer ID — ad-hoc, self-signed, or unknown chain.
    UntrustedLauncherSigner { plist: PathBuf },
}

/// One heuristic finding pinned to a specific filesystem path.
#[derive(Debug, Clone, PartialEq)]
pub struct HeuristicFinding {
    /// The path the finding describes. For launcher findings this is the
    /// *target binary*, not the plist — callers can reach the plist via
    /// [`HeuristicReason::UnsignedLauncher::plist`].
    pub path: PathBuf,
    pub reason: HeuristicReason,
}

impl HeuristicFinding {
    /// Project the finding into the common [`ThreatInfo`] shape used by the
    /// rest of the protection pipeline.
    #[must_use]
    pub fn into_threat_info(self) -> ThreatInfo {
        let Self { path, reason } = self;
        match reason {
            HeuristicReason::HighEntropyExecutable { entropy, threshold } => ThreatInfo {
                path,
                threat_name: "Heuristic: packed/encrypted executable".to_string(),
                severity: ThreatSeverity::Medium,
                category: ThreatCategory::SuspiciousAgent,
                description: format!(
                    "Executable entropy {entropy:.2} bits/byte exceeds threshold {threshold:.2} \
                     — likely packed, encrypted, or obfuscated (common in adware droppers)"
                ),
                matched_rule: "heuristic.entropy.high".to_string(),
            },
            HeuristicReason::UnsignedAppBundle => ThreatInfo {
                path,
                threat_name: "Heuristic: unsigned app bundle".to_string(),
                severity: ThreatSeverity::Medium,
                category: ThreatCategory::PUA,
                description:
                    "Application bundle has no code signature. macOS Gatekeeper would reject it; \
                     legitimate distribution uses Developer ID signing."
                        .to_string(),
                matched_rule: "heuristic.app.unsigned".to_string(),
            },
            HeuristicReason::UnsignedLauncher { plist } => ThreatInfo {
                path,
                threat_name: "Heuristic: unsigned LaunchAgent target".to_string(),
                severity: ThreatSeverity::High,
                category: ThreatCategory::SuspiciousAgent,
                description: format!(
                    "LaunchAgent/Daemon at {} targets an unsigned binary — persistence vector \
                     commonly used by adware and PUA installers",
                    plist.display()
                ),
                matched_rule: "heuristic.launcher.unsigned".to_string(),
            },
            HeuristicReason::UntrustedLauncherSigner { plist } => ThreatInfo {
                path,
                threat_name: "Heuristic: untrusted LaunchAgent signer".to_string(),
                severity: ThreatSeverity::Medium,
                category: ThreatCategory::SuspiciousAgent,
                description: format!(
                    "LaunchAgent/Daemon at {} targets a binary signed outside Apple/Developer ID \
                     (ad-hoc, self-signed, or revoked chain)",
                    plist.display()
                ),
                matched_rule: "heuristic.launcher.untrusted_signer".to_string(),
            },
        }
    }
}

/// Configuration for the heuristics engine. All thresholds are tunable so
/// tests can exercise boundary behavior without synthesizing huge payloads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeuristicsConfig {
    pub entropy_threshold: f64,
    pub entropy_sample_bytes: u64,
    /// When true, flag `.app` bundles with no signature at all. Disabled by
    /// default for `/Applications` (Mac App Store bundles re-sign at install
    /// time and may transiently show Unsigned on some systems).
    pub flag_unsigned_app_bundles: bool,
}

impl Default for HeuristicsConfig {
    fn default() -> Self {
        Self {
            entropy_threshold: DEFAULT_ENTROPY_THRESHOLD,
            entropy_sample_bytes: ENTROPY_SAMPLE_BYTES,
            flag_unsigned_app_bundles: false,
        }
    }
}

/// Behavioral-heuristics engine. All configured thresholds live in
/// [`HeuristicsConfig`]; the runner lets tests stub `codesign` without shelling
/// out.
#[derive(Clone)]
pub struct BehavioralHeuristics {
    config: HeuristicsConfig,
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for BehavioralHeuristics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BehavioralHeuristics")
            .field("config", &self.config)
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl Default for BehavioralHeuristics {
    fn default() -> Self {
        Self::new(HeuristicsConfig::default())
    }
}

impl BehavioralHeuristics {
    #[must_use]
    pub fn new(config: HeuristicsConfig) -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()), config)
    }

    /// Construct a [`BehavioralHeuristics`] with a caller-supplied runner.
    ///
    /// Intended for unit tests that want to stub the `codesign` calls made by
    /// [`Self::analyze_app_bundle`] and [`Self::analyze_launch_agent`].
    #[must_use]
    pub fn with_runner(runner: Arc<dyn CommandRunner>, config: HeuristicsConfig) -> Self {
        Self { config, runner }
    }

    #[must_use]
    pub fn config(&self) -> &HeuristicsConfig {
        &self.config
    }

    /// Analyze a single `.app` bundle: reads `Info.plist`, locates
    /// `CFBundleExecutable`, samples entropy, optionally flags unsigned.
    ///
    /// Returns every finding produced — callers merge or dedup with other
    /// detection channels.
    pub fn analyze_app_bundle(&self, app_path: &Path) -> Vec<HeuristicFinding> {
        let mut out = Vec::new();
        if app_path.extension() != Some(OsStr::new("app")) {
            return out;
        }

        if let Some(exe_path) = locate_bundle_executable(app_path) {
            if let Some(entropy) = sample_entropy(&exe_path, self.config.entropy_sample_bytes) {
                if entropy >= self.config.entropy_threshold {
                    out.push(HeuristicFinding {
                        path: exe_path,
                        reason: HeuristicReason::HighEntropyExecutable {
                            entropy,
                            threshold: self.config.entropy_threshold,
                        },
                    });
                }
            }
        }

        if self.config.flag_unsigned_app_bundles
            && codesign_verify_deep_with(self.runner.as_ref(), app_path) == CodesignStatus::Unsigned
        {
            out.push(HeuristicFinding {
                path: app_path.to_path_buf(),
                reason: HeuristicReason::UnsignedAppBundle,
            });
        }

        out
    }

    #[cfg(test)]
    pub(crate) fn analyze_app_bundle_controlled(
        &self,
        app_path: &Path,
        is_cancelled: &dyn Fn() -> bool,
    ) -> (Vec<HeuristicFinding>, bool) {
        let (findings, cancelled, _) =
            self.analyze_app_bundle_controlled_detailed(app_path, is_cancelled);
        (findings, cancelled)
    }

    #[cfg(test)]
    fn analyze_app_bundle_controlled_detailed(
        &self,
        app_path: &Path,
        is_cancelled: &dyn Fn() -> bool,
    ) -> (Vec<HeuristicFinding>, bool, Option<HeuristicScanIssue>) {
        let mut out = Vec::new();
        if is_cancelled() {
            return (out, true, None);
        }
        if app_path.extension() != Some(OsStr::new("app")) {
            return (out, false, None);
        }
        let (executable, cancelled, issue) =
            locate_bundle_executable_controlled(app_path, is_cancelled);
        if cancelled {
            return (out, true, issue);
        }
        if let Some(executable) = executable {
            let (entropy, cancelled) = sample_entropy_controlled(
                &executable,
                self.config.entropy_sample_bytes,
                is_cancelled,
            );
            if cancelled {
                return (out, true, issue);
            }
            if let Some(entropy) = entropy {
                if entropy >= self.config.entropy_threshold {
                    out.push(HeuristicFinding {
                        path: executable,
                        reason: HeuristicReason::HighEntropyExecutable {
                            entropy,
                            threshold: self.config.entropy_threshold,
                        },
                    });
                }
            }
        }
        if is_cancelled() {
            return (out, true, issue);
        }
        if self.config.flag_unsigned_app_bundles {
            let (status, cancelled) =
                crate::protection::scanner::codesign_verify_deep_with_controlled(
                    self.runner.as_ref(),
                    app_path,
                    is_cancelled,
                );
            if cancelled {
                return (out, true, issue);
            }
            if status == CodesignStatus::Unsigned {
                out.push(HeuristicFinding {
                    path: app_path.to_path_buf(),
                    reason: HeuristicReason::UnsignedAppBundle,
                });
            }
        }
        (out, is_cancelled(), issue)
    }

    #[cfg(test)]
    pub(crate) fn scan_candidate_controlled(
        &self,
        path: &Path,
        is_cancelled: &dyn Fn() -> bool,
    ) -> (Vec<ThreatInfo>, bool) {
        let outcome = self.scan_candidate_controlled_detailed(path, is_cancelled);
        (outcome.threats, outcome.cancelled)
    }

    #[cfg(test)]
    pub(crate) fn scan_candidate_controlled_detailed(
        &self,
        path: &Path,
        is_cancelled: &dyn Fn() -> bool,
    ) -> ControlledHeuristicScan {
        if is_cancelled() {
            return ControlledHeuristicScan {
                threats: Vec::new(),
                cancelled: true,
                issue: None,
            };
        }
        let extension = path.extension().and_then(OsStr::to_str).unwrap_or("");
        let (findings, cancelled, issue) = if extension == "app" {
            self.analyze_app_bundle_controlled_detailed(path, is_cancelled)
        } else if extension == "plist" {
            self.analyze_launch_agent_controlled(path, is_cancelled)
        } else {
            (Vec::new(), false, None)
        };
        ControlledHeuristicScan {
            threats: findings
                .into_iter()
                .map(HeuristicFinding::into_threat_info)
                .collect(),
            cancelled,
            issue,
        }
    }

    pub(crate) fn scan_bound_candidate_controlled_detailed(
        &self,
        path: &Path,
        descriptor: &File,
        expected_identity: &FileIdentity,
        open_collected: &dyn Fn(&Path) -> Result<File, HeuristicScanIssue>,
        is_cancelled: &dyn Fn() -> bool,
    ) -> ControlledHeuristicScan {
        if is_cancelled() {
            return ControlledHeuristicScan {
                threats: Vec::new(),
                cancelled: true,
                issue: None,
            };
        }
        if !descriptor_and_path_match(descriptor, path, expected_identity) {
            return ControlledHeuristicScan {
                threats: Vec::new(),
                cancelled: false,
                issue: Some(HeuristicScanIssue::IdentityChanged),
            };
        }
        let extension = path.extension().and_then(OsStr::to_str).unwrap_or("");
        let (findings, cancelled, mut issue) = if extension == "app" {
            self.analyze_bound_app_bundle_controlled(
                path,
                descriptor,
                expected_identity,
                open_collected,
                is_cancelled,
            )
        } else if extension == "plist" {
            self.analyze_bound_launch_agent_controlled(
                path,
                descriptor,
                expected_identity,
                open_collected,
                is_cancelled,
            )
        } else {
            (Vec::new(), false, None)
        };
        if !descriptor_and_path_match(descriptor, path, expected_identity) {
            issue = Some(HeuristicScanIssue::IdentityChanged);
        }
        ControlledHeuristicScan {
            threats: if issue == Some(HeuristicScanIssue::IdentityChanged) {
                Vec::new()
            } else {
                findings
                    .into_iter()
                    .map(HeuristicFinding::into_threat_info)
                    .collect()
            },
            cancelled,
            issue,
        }
    }

    fn analyze_bound_app_bundle_controlled(
        &self,
        app_path: &Path,
        descriptor: &File,
        expected_identity: &FileIdentity,
        open_collected: &dyn Fn(&Path) -> Result<File, HeuristicScanIssue>,
        is_cancelled: &dyn Fn() -> bool,
    ) -> (Vec<HeuristicFinding>, bool, Option<HeuristicScanIssue>) {
        let mut findings = Vec::new();
        let (executable, cancelled, issue) =
            locate_bound_bundle_executable_controlled(app_path, open_collected, is_cancelled);
        if cancelled {
            return (findings, true, issue);
        }
        if let Some((path, file)) = executable {
            let (entropy, cancelled) = sample_entropy_file_controlled(
                file,
                self.config.entropy_sample_bytes,
                is_cancelled,
            );
            if cancelled {
                return (findings, true, issue);
            }
            if let Err(post_issue) = open_collected(&path) {
                return (Vec::new(), false, Some(post_issue));
            }
            if entropy.is_some_and(|value| value >= self.config.entropy_threshold) {
                findings.push(HeuristicFinding {
                    path,
                    reason: HeuristicReason::HighEntropyExecutable {
                        entropy: entropy.unwrap_or_default(),
                        threshold: self.config.entropy_threshold,
                    },
                });
            }
        }
        if !descriptor_and_path_match(descriptor, app_path, expected_identity) {
            return (Vec::new(), false, Some(HeuristicScanIssue::IdentityChanged));
        }
        if self.config.flag_unsigned_app_bundles {
            let (status, cancelled) =
                crate::protection::scanner::codesign_verify_deep_with_controlled(
                    self.runner.as_ref(),
                    app_path,
                    is_cancelled,
                );
            if cancelled {
                return (findings, true, issue);
            }
            if !descriptor_and_path_match(descriptor, app_path, expected_identity) {
                return (Vec::new(), false, Some(HeuristicScanIssue::IdentityChanged));
            }
            if status == CodesignStatus::Unsigned {
                findings.push(HeuristicFinding {
                    path: app_path.to_path_buf(),
                    reason: HeuristicReason::UnsignedAppBundle,
                });
            }
        }
        (findings, is_cancelled(), issue)
    }

    fn analyze_bound_launch_agent_controlled(
        &self,
        plist_path: &Path,
        descriptor: &File,
        expected_identity: &FileIdentity,
        open_collected: &dyn Fn(&Path) -> Result<File, HeuristicScanIssue>,
        is_cancelled: &dyn Fn() -> bool,
    ) -> (Vec<HeuristicFinding>, bool, Option<HeuristicScanIssue>) {
        let Ok(mut plist_file) = descriptor.try_clone() else {
            return (
                Vec::new(),
                false,
                Some(HeuristicScanIssue::InputUnavailable),
            );
        };
        let (bytes, cancelled, limit_exceeded) =
            read_bounded_controlled(&mut plist_file, MAX_PLIST_BYTES, is_cancelled);
        if cancelled {
            return (Vec::new(), true, None);
        }
        if limit_exceeded {
            return (Vec::new(), false, Some(HeuristicScanIssue::FileTooLarge));
        }
        if !descriptor_and_path_match(descriptor, plist_path, expected_identity) {
            return (Vec::new(), false, Some(HeuristicScanIssue::IdentityChanged));
        }
        let Some(target) = bytes.as_deref().and_then(parse_program_from_plist_bytes) else {
            return (Vec::new(), false, None);
        };
        let target_descriptor = match open_collected(&target) {
            Ok(descriptor) => descriptor,
            Err(issue) => return (Vec::new(), false, Some(issue)),
        };
        let Ok(target_metadata) = target_descriptor.metadata() else {
            return (
                Vec::new(),
                false,
                Some(HeuristicScanIssue::InputUnavailable),
            );
        };
        let target_identity = FileIdentity::from_metadata(&target_metadata);
        if !descriptor_and_path_match(&target_descriptor, &target, &target_identity) {
            return (Vec::new(), false, Some(HeuristicScanIssue::IdentityChanged));
        }
        let (issuer, issuer_cancelled) =
            crate::protection::scanner::launch_agent_issuer_for_program_with_controlled(
                self.runner.as_ref(),
                &target,
                is_cancelled,
            );
        if issuer_cancelled {
            return (Vec::new(), true, None);
        }
        if !descriptor_and_path_match(descriptor, plist_path, expected_identity)
            || !descriptor_and_path_match(&target_descriptor, &target, &target_identity)
            || open_collected(&target).is_err()
        {
            return (Vec::new(), false, Some(HeuristicScanIssue::IdentityChanged));
        }
        let finding = match issuer {
            IssuerKind::Unsigned => Some(HeuristicFinding {
                path: target,
                reason: HeuristicReason::UnsignedLauncher {
                    plist: plist_path.to_path_buf(),
                },
            }),
            IssuerKind::ThirdParty => Some(HeuristicFinding {
                path: target,
                reason: HeuristicReason::UntrustedLauncherSigner {
                    plist: plist_path.to_path_buf(),
                },
            }),
            IssuerKind::Apple | IssuerKind::DeveloperId { .. } | IssuerKind::Unknown => None,
        };
        (finding.into_iter().collect(), is_cancelled(), None)
    }

    #[cfg(test)]
    fn analyze_launch_agent_controlled(
        &self,
        plist_path: &Path,
        is_cancelled: &dyn Fn() -> bool,
    ) -> (Vec<HeuristicFinding>, bool, Option<HeuristicScanIssue>) {
        let Ok(mut file) = open_nofollow(plist_path) else {
            return (
                Vec::new(),
                false,
                Some(HeuristicScanIssue::InputUnavailable),
            );
        };
        let (bytes, cancelled, limit_exceeded) =
            read_bounded_controlled(&mut file, MAX_PLIST_BYTES, is_cancelled);
        if cancelled {
            return (Vec::new(), true, None);
        }
        if limit_exceeded {
            return (Vec::new(), false, Some(HeuristicScanIssue::FileTooLarge));
        }
        let Some(target) = bytes.as_deref().and_then(parse_program_from_plist_bytes) else {
            return (Vec::new(), false, None);
        };
        let (issuer, issuer_cancelled) =
            crate::protection::scanner::launch_agent_issuer_for_program_with_controlled(
                self.runner.as_ref(),
                &target,
                is_cancelled,
            );
        if issuer_cancelled {
            return (Vec::new(), true, None);
        }
        let finding = match issuer {
            IssuerKind::Unsigned => Some(HeuristicFinding {
                path: target,
                reason: HeuristicReason::UnsignedLauncher {
                    plist: plist_path.to_path_buf(),
                },
            }),
            IssuerKind::ThirdParty => Some(HeuristicFinding {
                path: target,
                reason: HeuristicReason::UntrustedLauncherSigner {
                    plist: plist_path.to_path_buf(),
                },
            }),
            IssuerKind::Apple | IssuerKind::DeveloperId { .. } | IssuerKind::Unknown => None,
        };
        (finding.into_iter().collect(), is_cancelled(), None)
    }

    /// Analyze a LaunchAgent/Daemon plist. Reuses the issuer classifier from
    /// [`MalwareScanner::launch_agent_issuer`] to avoid re-running `codesign`.
    ///
    /// Returns up to one finding (`Unsigned` wins over `ThirdParty` when both
    /// apply — `launch_agent_issuer` only returns one kind at a time).
    pub fn analyze_launch_agent(&self, plist_path: &Path) -> Option<HeuristicFinding> {
        if plist_path.extension() != Some(OsStr::new("plist")) {
            return None;
        }

        let target = parse_program_from_plist(plist_path)?;
        let issuer = launch_agent_issuer_with(self.runner.as_ref(), plist_path);

        match issuer {
            IssuerKind::Unsigned => Some(HeuristicFinding {
                path: target,
                reason: HeuristicReason::UnsignedLauncher {
                    plist: plist_path.to_path_buf(),
                },
            }),
            IssuerKind::ThirdParty => Some(HeuristicFinding {
                path: target,
                reason: HeuristicReason::UntrustedLauncherSigner {
                    plist: plist_path.to_path_buf(),
                },
            }),
            IssuerKind::Apple | IssuerKind::DeveloperId { .. } | IssuerKind::Unknown => None,
        }
    }

    /// Walk `paths` up to `max_depth`, classify each entry, and run the
    /// matching analyzer in parallel via rayon.
    ///
    /// Output is the flattened [`ThreatInfo`] stream suitable for merging
    /// into [`crate::models::protection::ProtectionResult::threats`].
    #[cfg(test)]
    fn scan_paths(&self, paths: &[PathBuf], max_depth: usize) -> Vec<ThreatInfo> {
        let mut targets: Vec<PathBuf> = Vec::new();
        for root in paths {
            if !root.exists() {
                continue;
            }
            for entry in WalkDir::new(root)
                .max_depth(max_depth)
                .follow_links(false)
                .into_iter()
                .filter_map(|e| e.ok())
            {
                let p = entry.path();
                let ext = p.extension().and_then(OsStr::to_str).unwrap_or("");
                if ext == "app" || ext == "plist" {
                    targets.push(p.to_path_buf());
                }
            }
        }

        let findings: Vec<HeuristicFinding> = targets
            .par_iter()
            .flat_map_iter(|p| {
                let ext = p.extension().and_then(OsStr::to_str).unwrap_or("");
                if ext == "app" {
                    self.analyze_app_bundle(p)
                } else if ext == "plist" {
                    self.analyze_launch_agent(p).into_iter().collect()
                } else {
                    Vec::new()
                }
            })
            .collect();

        findings
            .into_iter()
            .map(HeuristicFinding::into_threat_info)
            .collect()
    }
}

/// Compute Shannon entropy over the first `max_bytes` of `path`.
///
/// Returns `None` if the file cannot be opened or is empty — the caller
/// should treat that as "no signal", not as a finding.
pub fn sample_entropy(path: &Path, max_bytes: u64) -> Option<f64> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) => {
            debug!("sample_entropy: open failed for {:?}: {}", path, e);
            return None;
        }
    };
    let mut reader = BufReader::new(file).take(max_bytes);

    let mut counts = [0u64; 256];
    let mut total: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                for &b in &buf[..n] {
                    counts[b as usize] += 1;
                }
                total += n as u64;
            }
            Err(e) => {
                debug!("sample_entropy: read error on {:?}: {}", path, e);
                return None;
            }
        }
    }

    if total == 0 {
        return None;
    }

    let total_f = total as f64;
    let entropy = counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = (c as f64) / total_f;
            -p * p.log2()
        })
        .sum::<f64>();

    Some(entropy)
}

#[cfg(test)]
fn sample_entropy_controlled(
    path: &Path,
    max_bytes: u64,
    is_cancelled: &dyn Fn() -> bool,
) -> (Option<f64>, bool) {
    if is_cancelled() {
        return (None, true);
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let Ok(file) = options.open(path) else {
        return (None, false);
    };
    sample_entropy_file_controlled(file, max_bytes, is_cancelled)
}

fn sample_entropy_file_controlled(
    file: File,
    max_bytes: u64,
    is_cancelled: &dyn Fn() -> bool,
) -> (Option<f64>, bool) {
    let mut reader = BufReader::new(file).take(max_bytes);
    let mut counts = [0_u64; 256];
    let mut total = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        if is_cancelled() {
            return (None, true);
        }
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                for byte in &buffer[..read] {
                    counts[*byte as usize] += 1;
                }
                total += read as u64;
            }
            Err(_) => return (None, false),
        }
    }
    if is_cancelled() {
        return (None, true);
    }
    if total == 0 {
        return (None, false);
    }
    let total = total as f64;
    let entropy = counts
        .iter()
        .filter(|count| **count > 0)
        .map(|count| {
            let probability = (*count as f64) / total;
            -probability * probability.log2()
        })
        .sum();
    (Some(entropy), false)
}

fn read_bounded_controlled(
    reader: &mut dyn Read,
    max_bytes: usize,
    is_cancelled: &dyn Fn() -> bool,
) -> (Option<Vec<u8>>, bool, bool) {
    let mut bytes = Vec::with_capacity(max_bytes.min(64 * 1024));
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        if is_cancelled() {
            return (None, true, false);
        }
        match reader.read(&mut buffer) {
            Ok(0) => return (Some(bytes), false, false),
            Ok(read) => {
                if bytes.len().saturating_add(read) > max_bytes {
                    return (None, false, true);
                }
                bytes.extend_from_slice(&buffer[..read]);
            }
            Err(_) => return (None, false, false),
        }
    }
}

#[cfg(test)]
fn open_nofollow(path: &Path) -> std::io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    options.open(path)
}

fn descriptor_and_path_match(
    descriptor: &File,
    path: &Path,
    expected_identity: &FileIdentity,
) -> bool {
    descriptor
        .metadata()
        .ok()
        .map(|metadata| FileIdentity::from_metadata(&metadata))
        .as_ref()
        == Some(expected_identity)
        && FileIdentity::capture(path).as_ref().ok() == Some(expected_identity)
}

fn locate_bound_bundle_executable_controlled(
    app_path: &Path,
    open_collected: &dyn Fn(&Path) -> Result<File, HeuristicScanIssue>,
    is_cancelled: &dyn Fn() -> bool,
) -> (Option<(PathBuf, File)>, bool, Option<HeuristicScanIssue>) {
    let mut issue = None;
    let info_plist = app_path.join("Contents/Info.plist");
    let parsed_name = match open_collected(&info_plist) {
        Ok(mut file) => {
            let (bytes, cancelled, limit_exceeded) =
                read_bounded_controlled(&mut file, MAX_PLIST_BYTES, is_cancelled);
            if cancelled {
                return (None, true, None);
            } else if limit_exceeded {
                issue = Some(HeuristicScanIssue::FileTooLarge);
            }
            if let Err(post_issue) = open_collected(&info_plist) {
                return (None, false, Some(post_issue));
            }
            bytes.and_then(|bytes| {
                let value: plist::Value = plist::from_bytes(&bytes).ok()?;
                value
                    .as_dictionary()?
                    .get("CFBundleExecutable")?
                    .as_string()
                    .map(str::to_string)
            })
        }
        Err(open_issue) => {
            issue = Some(open_issue);
            None
        }
    };
    if is_cancelled() {
        return (None, true, issue);
    }
    let executable_name = parsed_name.or_else(|| {
        app_path
            .file_stem()
            .and_then(OsStr::to_str)
            .map(str::to_string)
    });
    let Some(executable_name) = executable_name else {
        return (None, false, issue);
    };
    let executable_path = app_path.join("Contents/MacOS").join(executable_name);
    let file = match open_collected(&executable_path) {
        Ok(file) => file,
        Err(open_issue) => return (None, false, Some(open_issue)),
    };
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return (None, false, Some(HeuristicScanIssue::InputUnavailable));
    }
    (Some((executable_path, file)), false, issue)
}

#[cfg(test)]
fn locate_bundle_executable_controlled(
    app_path: &Path,
    is_cancelled: &dyn Fn() -> bool,
) -> (Option<PathBuf>, bool, Option<HeuristicScanIssue>) {
    let info_plist = app_path.join("Contents/Info.plist");
    let mut issue = None;
    let parsed_name = open_nofollow(&info_plist).ok().and_then(|mut file| {
        let (bytes, cancelled, limit_exceeded) =
            read_bounded_controlled(&mut file, MAX_PLIST_BYTES, is_cancelled);
        if cancelled {
            issue = None;
            return None;
        }
        if limit_exceeded {
            issue = Some(HeuristicScanIssue::FileTooLarge);
            return None;
        }
        bytes.and_then(|bytes| {
            let value: plist::Value = plist::from_bytes(&bytes).ok()?;
            value
                .as_dictionary()?
                .get("CFBundleExecutable")?
                .as_string()
                .map(str::to_string)
        })
    });
    if is_cancelled() {
        return (None, true, issue);
    }
    let executable_name = parsed_name.or_else(|| {
        app_path
            .file_stem()
            .and_then(OsStr::to_str)
            .map(str::to_string)
    });
    let executable = executable_name.map(|name| app_path.join("Contents/MacOS").join(name));
    let executable = executable.filter(|path| {
        fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && !metadata.file_type().is_symlink())
    });
    (executable, false, issue)
}

/// Locate `Contents/MacOS/<CFBundleExecutable>` for an `.app` bundle.
///
/// Falls back to `Contents/MacOS/<bundle stem>` if `Info.plist` is missing or
/// lacks the key — matches how Launch Services resolves executables in
/// practice. Returns `None` if the resolved path does not exist on disk.
pub fn locate_bundle_executable(app_path: &Path) -> Option<PathBuf> {
    let info_plist = app_path.join("Contents/Info.plist");
    let exe_name = fs::read(&info_plist)
        .ok()
        .and_then(|bytes| {
            let value: plist::Value = plist::from_bytes(&bytes).ok()?;
            value
                .as_dictionary()?
                .get("CFBundleExecutable")?
                .as_string()
                .map(str::to_string)
        })
        .or_else(|| {
            app_path
                .file_stem()
                .and_then(OsStr::to_str)
                .map(str::to_string)
        })?;

    let exe_path = app_path.join("Contents/MacOS").join(exe_name);
    if exe_path.is_file() {
        Some(exe_path)
    } else {
        None
    }
}

/// Shared helper — extracts the first `ProgramArguments` entry or the
/// `Program` key from a launchd plist. Mirrors
/// `scanner::parse_launch_agent_program` but is needed here too because
/// [`BehavioralHeuristics::analyze_launch_agent`] reports the target binary
/// path as the finding location.
fn parse_program_from_plist(plist_path: &Path) -> Option<PathBuf> {
    let bytes = fs::read(plist_path).ok()?;
    parse_program_from_plist_bytes(&bytes)
}

fn parse_program_from_plist_bytes(bytes: &[u8]) -> Option<PathBuf> {
    let value: plist::Value = plist::from_bytes(bytes).ok()?;
    let dict = value.as_dictionary()?;

    if let Some(args) = dict
        .get("ProgramArguments")
        .and_then(plist::Value::as_array)
    {
        if let Some(first) = args.first().and_then(plist::Value::as_string) {
            if !first.is_empty() {
                return Some(PathBuf::from(first));
            }
        }
    }

    dict.get("Program")
        .and_then(plist::Value::as_string)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    struct CountingReader {
        remaining: usize,
        bytes_read: usize,
    }

    impl Read for CountingReader {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let read = buffer.len().min(self.remaining);
            buffer[..read].fill(b'x');
            self.remaining -= read;
            self.bytes_read += read;
            Ok(read)
        }
    }

    #[test]
    fn shannon_entropy_of_zero_bytes_is_zero() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("zeros.bin");
        let mut f = File::create(&path).unwrap();
        f.write_all(&[0u8; 4096]).unwrap();

        let entropy = sample_entropy(&path, 1024 * 1024).unwrap();
        assert!(
            entropy.abs() < 1e-9,
            "all-zero file should have entropy 0, got {entropy}"
        );
    }

    #[test]
    fn shannon_entropy_of_uniform_distribution_is_eight() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("uniform.bin");
        let mut f = File::create(&path).unwrap();
        // Each byte value once per cycle, 256 cycles → perfectly uniform.
        let mut buf = Vec::with_capacity(256 * 256);
        for _ in 0..256 {
            for b in 0u8..=255 {
                buf.push(b);
            }
        }
        f.write_all(&buf).unwrap();

        let entropy = sample_entropy(&path, 1024 * 1024).unwrap();
        assert!(
            (entropy - 8.0).abs() < 1e-6,
            "uniform 256-value dist should be 8.0, got {entropy}"
        );
    }

    #[test]
    fn sample_entropy_returns_none_for_empty_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("empty.bin");
        File::create(&path).unwrap();

        assert!(sample_entropy(&path, 1024).is_none());
    }

    #[test]
    fn sample_entropy_returns_none_for_missing_file() {
        assert!(sample_entropy(Path::new("/nonexistent/entropy.bin"), 1024).is_none());
    }

    #[test]
    fn app_entropy_reader_stops_when_cancelled_without_confirming_a_finding() {
        let tmp = TempDir::new().unwrap();
        let app = tmp.path().join("Fixture.app");
        let contents = app.join("Contents");
        let executable_dir = contents.join("MacOS");
        fs::create_dir_all(&executable_dir).unwrap();
        fs::write(
            contents.join("Info.plist"),
            br#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>Fixture</string></dict></plist>"#,
        )
        .unwrap();
        fs::write(executable_dir.join("Fixture"), vec![0xA5; 4 * 1024 * 1024]).unwrap();
        let polls = std::cell::Cell::new(0_u32);

        let (findings, cancelled) =
            BehavioralHeuristics::default().analyze_app_bundle_controlled(&app, &|| {
                let next = polls.get() + 1;
                polls.set(next);
                next >= 4
            });

        assert!(cancelled);
        assert!(findings.is_empty());
        assert!(polls.get() <= 5);
    }

    #[test]
    fn plist_reader_is_size_bounded_and_cooperatively_cancellable() {
        let mut reader = CountingReader {
            remaining: 4 * 1024 * 1024,
            bytes_read: 0,
        };
        let polls = std::cell::Cell::new(0_u32);

        let (bytes, cancelled, limit_exceeded) =
            read_bounded_controlled(&mut reader, 1024 * 1024, &|| {
                let next = polls.get() + 1;
                polls.set(next);
                next >= 3
            });

        assert!(bytes.is_none());
        assert!(cancelled);
        assert!(!limit_exceeded);
        assert!(reader.bytes_read <= 16 * 1024);
    }

    #[test]
    fn product_launch_agent_scan_cancels_during_large_plist_read() {
        let tmp = TempDir::new().unwrap();
        let plist = tmp.path().join("com.example.large.plist");
        let mut bytes = br#"<?xml version="1.0"?><plist version="1.0"><!--"#.to_vec();
        bytes.extend(std::iter::repeat_n(b'x', 4 * 1024 * 1024));
        bytes.extend_from_slice(
            br#"--><dict><key>Program</key><string>/missing</string></dict></plist>"#,
        );
        fs::write(&plist, bytes).unwrap();
        let polls = std::cell::Cell::new(0_u32);

        let (findings, cancelled) =
            BehavioralHeuristics::default().scan_candidate_controlled(&plist, &|| {
                let next = polls.get() + 1;
                polls.set(next);
                next >= 3
            });

        assert!(findings.is_empty());
        assert!(cancelled);
        assert!(polls.get() <= 4);
    }

    #[test]
    fn heuristic_codesign_channels_never_use_unbounded_runner() {
        use crate::utils::{CommandOutput, CommandRunner};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct InterruptingRunner {
            unbounded_calls: AtomicUsize,
            controlled_calls: AtomicUsize,
        }
        impl CommandRunner for InterruptingRunner {
            fn run(&self, _: &str, _: &[&str]) -> std::io::Result<CommandOutput> {
                self.unbounded_calls.fetch_add(1, Ordering::SeqCst);
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"code object is not signed at all".to_vec(),
                })
            }

            fn run_controlled(
                &self,
                program: &str,
                _: &[&str],
                _: std::time::Duration,
                _: &dyn Fn() -> bool,
            ) -> std::io::Result<CommandOutput> {
                assert!(program.ends_with("codesign"));
                self.controlled_calls.fetch_add(1, Ordering::SeqCst);
                Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "fixture cancellation",
                ))
            }
        }

        let tmp = TempDir::new().unwrap();
        let app = tmp.path().join("Fixture.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            br#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>Fixture</string></dict></plist>"#,
        )
        .unwrap();
        fs::write(app.join("Contents/MacOS/Fixture"), b"").unwrap();
        let target = tmp.path().join("target");
        fs::write(&target, b"fixture").unwrap();
        let plist = tmp.path().join("agent.plist");
        fs::write(
            &plist,
            format!(
                "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Program</key><string>{}</string></dict></plist>",
                target.display()
            ),
        )
        .unwrap();
        let runner = Arc::new(InterruptingRunner {
            unbounded_calls: AtomicUsize::new(0),
            controlled_calls: AtomicUsize::new(0),
        });
        let heuristics = BehavioralHeuristics::with_runner(
            runner.clone(),
            HeuristicsConfig {
                flag_unsigned_app_bundles: true,
                ..HeuristicsConfig::default()
            },
        );

        let app_outcome = heuristics.scan_candidate_controlled_detailed(&app, &|| false);
        let plist_outcome = heuristics.scan_candidate_controlled_detailed(&plist, &|| false);

        assert!(app_outcome.threats.is_empty());
        assert!(app_outcome.cancelled);
        assert!(plist_outcome.threats.is_empty());
        assert!(plist_outcome.cancelled);
        assert_eq!(runner.unbounded_calls.load(Ordering::SeqCst), 0);
        assert_eq!(runner.controlled_calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn sample_entropy_respects_max_bytes_cap() {
        // Write 4 KiB of zeros followed by 4 KiB of alternating 0x00/0xFF.
        // With cap=4096 we read only zeros → entropy ≈ 0.
        // With cap=8192 we include the alternating region → entropy > 0.
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mixed.bin");
        let mut f = File::create(&path).unwrap();
        f.write_all(&[0u8; 4096]).unwrap();
        let mut alt = Vec::with_capacity(4096);
        for i in 0..4096 {
            alt.push(if i % 2 == 0 { 0x00 } else { 0xFF });
        }
        f.write_all(&alt).unwrap();

        let low = sample_entropy(&path, 4096).unwrap();
        let high = sample_entropy(&path, 8192).unwrap();
        assert!(
            low < 0.01,
            "zero-only prefix should have near-zero entropy, got {low}"
        );
        assert!(
            high > 0.5,
            "mixed region should push entropy above 0.5, got {high}"
        );
    }

    #[test]
    fn heuristic_finding_into_threat_info_high_entropy() {
        let finding = HeuristicFinding {
            path: PathBuf::from("/tmp/packed"),
            reason: HeuristicReason::HighEntropyExecutable {
                entropy: 7.95,
                threshold: 7.2,
            },
        };
        let threat = finding.into_threat_info();
        assert_eq!(threat.matched_rule, "heuristic.entropy.high");
        assert_eq!(threat.severity, ThreatSeverity::Medium);
        assert_eq!(threat.category, ThreatCategory::SuspiciousAgent);
        assert!(threat.description.contains("7.95"));
        assert!(threat.description.contains("7.20"));
    }

    #[test]
    fn heuristic_finding_into_threat_info_unsigned_app() {
        let finding = HeuristicFinding {
            path: PathBuf::from("/Applications/Malware.app"),
            reason: HeuristicReason::UnsignedAppBundle,
        };
        let threat = finding.into_threat_info();
        assert_eq!(threat.matched_rule, "heuristic.app.unsigned");
        assert_eq!(threat.category, ThreatCategory::PUA);
    }

    #[test]
    fn heuristic_finding_into_threat_info_unsigned_launcher() {
        let finding = HeuristicFinding {
            path: PathBuf::from("/tmp/bin"),
            reason: HeuristicReason::UnsignedLauncher {
                plist: PathBuf::from("/Library/LaunchAgents/com.evil.plist"),
            },
        };
        let threat = finding.into_threat_info();
        assert_eq!(threat.matched_rule, "heuristic.launcher.unsigned");
        assert_eq!(threat.severity, ThreatSeverity::High);
        assert!(threat.description.contains("com.evil.plist"));
    }

    #[test]
    fn heuristic_finding_into_threat_info_untrusted_signer() {
        let finding = HeuristicFinding {
            path: PathBuf::from("/tmp/bin"),
            reason: HeuristicReason::UntrustedLauncherSigner {
                plist: PathBuf::from("/Library/LaunchAgents/com.shady.plist"),
            },
        };
        let threat = finding.into_threat_info();
        assert_eq!(threat.matched_rule, "heuristic.launcher.untrusted_signer");
        assert_eq!(threat.severity, ThreatSeverity::Medium);
    }

    #[test]
    fn analyze_app_bundle_rejects_non_app_paths() {
        let heur = BehavioralHeuristics::default();
        assert!(heur
            .analyze_app_bundle(Path::new("/tmp/file.txt"))
            .is_empty());
    }

    #[test]
    fn analyze_launch_agent_rejects_non_plist_paths() {
        let heur = BehavioralHeuristics::default();
        assert!(heur
            .analyze_launch_agent(Path::new("/tmp/file.txt"))
            .is_none());
    }

    #[test]
    fn locate_bundle_executable_falls_back_to_stem_when_plist_missing() {
        let dir = TempDir::new().unwrap();
        let app = dir.path().join("Foo.app");
        let macos = app.join("Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("Foo");
        File::create(&exe).unwrap();

        // No Info.plist → falls back to bundle stem "Foo".
        let resolved = locate_bundle_executable(&app).unwrap();
        assert_eq!(resolved, exe);
    }

    #[test]
    fn locate_bundle_executable_reads_cfbundleexecutable_key() {
        let dir = TempDir::new().unwrap();
        let app = dir.path().join("Foo.app");
        let contents = app.join("Contents");
        let macos = contents.join("MacOS");
        fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("ActualName");
        File::create(&exe).unwrap();

        let plist_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key>
  <string>ActualName</string>
</dict>
</plist>"#;
        fs::write(contents.join("Info.plist"), plist_xml).unwrap();

        let resolved = locate_bundle_executable(&app).unwrap();
        assert_eq!(resolved, exe);
    }

    #[test]
    fn locate_bundle_executable_returns_none_when_binary_missing() {
        let dir = TempDir::new().unwrap();
        let app = dir.path().join("Ghost.app");
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        // No binary created → resolution should fail gracefully.
        assert!(locate_bundle_executable(&app).is_none());
    }

    #[test]
    fn parse_program_from_plist_prefers_program_arguments() {
        let dir = TempDir::new().unwrap();
        let plist_path = dir.path().join("agent.plist");
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>ProgramArguments</key>
  <array>
    <string>/usr/local/bin/adware-helper</string>
    <string>--daemon</string>
  </array>
  <key>Program</key>
  <string>/should/be/ignored</string>
</dict>
</plist>"#;
        fs::write(&plist_path, xml).unwrap();

        let program = parse_program_from_plist(&plist_path).unwrap();
        assert_eq!(program, PathBuf::from("/usr/local/bin/adware-helper"));
    }

    #[test]
    fn parse_program_from_plist_falls_back_to_program_key() {
        let dir = TempDir::new().unwrap();
        let plist_path = dir.path().join("daemon.plist");
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Program</key>
  <string>/usr/local/bin/fallback-binary</string>
</dict>
</plist>"#;
        fs::write(&plist_path, xml).unwrap();

        let program = parse_program_from_plist(&plist_path).unwrap();
        assert_eq!(program, PathBuf::from("/usr/local/bin/fallback-binary"));
    }

    #[test]
    fn parse_program_from_plist_returns_none_for_malformed_file() {
        let dir = TempDir::new().unwrap();
        let plist_path = dir.path().join("broken.plist");
        fs::write(&plist_path, "not actually xml").unwrap();
        assert!(parse_program_from_plist(&plist_path).is_none());
    }

    #[test]
    fn heuristics_config_default_disables_unsigned_app_flag() {
        let cfg = HeuristicsConfig::default();
        assert!(!cfg.flag_unsigned_app_bundles);
        assert!((cfg.entropy_threshold - DEFAULT_ENTROPY_THRESHOLD).abs() < f64::EPSILON);
        assert_eq!(cfg.entropy_sample_bytes, ENTROPY_SAMPLE_BYTES);
    }

    #[test]
    fn analyze_app_bundle_flags_high_entropy_binary() {
        // Build a synthetic .app bundle whose MacOS executable is full of
        // uniformly random bytes (entropy ≈ 8.0). We use a deterministic
        // expansion of an LCG so the test is reproducible.
        let dir = TempDir::new().unwrap();
        let app = dir.path().join("Packed.app");
        let macos = app.join("Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();

        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut payload = Vec::with_capacity(64 * 1024);
        for _ in 0..(64 * 1024) {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            payload.push((state >> 56) as u8);
        }
        let exe_path = macos.join("Packed");
        fs::write(&exe_path, &payload).unwrap();

        let heur = BehavioralHeuristics::default();
        let findings = heur.analyze_app_bundle(&app);
        assert_eq!(
            findings.len(),
            1,
            "expected exactly one high-entropy finding"
        );
        match &findings[0].reason {
            HeuristicReason::HighEntropyExecutable { entropy, threshold } => {
                assert!(
                    *entropy >= *threshold,
                    "entropy {entropy} should be >= threshold {threshold}"
                );
            }
            other => panic!("unexpected reason: {other:?}"),
        }
        assert_eq!(findings[0].path, exe_path);
    }

    #[test]
    fn analyze_app_bundle_does_not_flag_low_entropy_binary() {
        let dir = TempDir::new().unwrap();
        let app = dir.path().join("Benign.app");
        let macos = app.join("Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        let exe_path = macos.join("Benign");
        // 64 KiB of English-like repeated text → entropy well below 5.
        let mut text = String::new();
        while text.len() < 64 * 1024 {
            text.push_str("the quick brown fox jumps over the lazy dog. ");
        }
        fs::write(&exe_path, text.as_bytes()).unwrap();

        let heur = BehavioralHeuristics::default();
        let findings = heur.analyze_app_bundle(&app);
        assert!(
            findings.is_empty(),
            "low-entropy text should not trigger heuristic: {findings:?}"
        );
    }

    #[test]
    fn scan_paths_walks_tree_and_returns_threat_infos() {
        let dir = TempDir::new().unwrap();
        let app = dir.path().join("Nested").join("Packed.app");
        let macos = app.join("Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();

        // High-entropy binary — same LCG trick.
        let mut state: u64 = 0xDEAD_BEEF_CAFE_BABE;
        let mut payload = Vec::with_capacity(32 * 1024);
        for _ in 0..(32 * 1024) {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            payload.push((state >> 56) as u8);
        }
        fs::write(macos.join("Packed"), &payload).unwrap();

        let heur = BehavioralHeuristics::default();
        let threats = heur.scan_paths(&[dir.path().to_path_buf()], 10);

        assert!(
            !threats.is_empty(),
            "expected at least one heuristic threat"
        );
        assert!(threats
            .iter()
            .any(|t| t.matched_rule == "heuristic.entropy.high"));
    }

    #[test]
    fn scan_paths_skips_missing_roots_without_panic() {
        let heur = BehavioralHeuristics::default();
        let threats = heur.scan_paths(&[PathBuf::from("/nonexistent/heuristic/root")], 5);
        assert!(threats.is_empty());
    }
}
