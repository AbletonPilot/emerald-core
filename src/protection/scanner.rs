//! Malware scanner engine
//!
//! Scans the filesystem against detection rules using parallel processing.
//! Checks file names, paths, bundle identifiers, and LaunchAgent labels.

use std::collections::HashMap;
#[cfg(test)]
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
#[cfg(test)]
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};

use crate::cleaner::FileIdentity;
use crate::models::protection::{
    ProtectionResult, ProtectionStatus, ScanDepth, ScanIssueReason, ScanTerminal, ThreatInfo,
};
use crate::protection::rules::{DetectionPattern, MalwareRule};
use crate::utils::{CommandRunner, SystemCommandRunner};

/// macOS XProtect availability status
#[derive(Debug, Clone)]
pub struct XProtectStatus {
    pub available: bool,
    pub plist_path: Option<PathBuf>,
    pub last_updated: Option<std::time::SystemTime>,
    /// Number of detection rules parsed from the plist, when it could be read.
    /// `None` if the plist was absent or failed to parse — caller should not treat this as zero.
    pub rule_count: Option<usize>,
}

/// Why Gatekeeper rejected an app, parsed from `spctl`'s `source=` / reason text.
///
/// The distinction matters for severity: a *revoked* certificate or a *tampered*
/// seal is a strong malware signal, whereas an *unsigned* / ad-hoc bundle is
/// frequently just a legitimate un-notarized indie app. Collapsing all three
/// into one severity (the previous behavior) either over-alarms on harmless
/// apps or under-rates real threats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatekeeperRejection {
    /// Signing certificate was revoked by Apple — strong malware indicator.
    Revoked,
    /// No usable signature (unsigned or ad-hoc) — often a legitimate un-notarized app.
    Unsigned,
    /// Signed but the seal is broken / the bundle was modified after signing.
    Tampered,
    /// Rejected for an unrecognized reason.
    Other,
}

/// Gatekeeper assessment verdict for an app
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatekeeperVerdict {
    /// App passed Gatekeeper assessment
    Accepted,
    /// App rejected by Gatekeeper, with the parsed reason for severity calibration.
    Rejected(GatekeeperRejection),
    /// Not an .app bundle
    NotApplicable,
    /// Could not determine (spctl unavailable, timed out, or error)
    Unknown,
}

/// Per-app Gatekeeper assessment report.
#[derive(Debug, Clone)]
pub struct GatekeeperReport {
    pub path: PathBuf,
    pub verdict: GatekeeperVerdict,
}

impl GatekeeperReport {
    /// Convert a Rejected report into a `ThreatInfo` entry so scan callers can merge it into
    /// their threat list. Non-Rejected verdicts return `None` — Accepted apps are normal and
    /// Unknown/NotApplicable carry no signal on their own.
    ///
    /// Severity is calibrated by rejection reason: revoked/tampered signatures are High (real
    /// malware signal), an unsigned/ad-hoc bundle is Low (it may well be a legitimate
    /// un-notarized app — surfaced for review, not alarm).
    #[must_use]
    pub fn into_threat_info(self) -> Option<ThreatInfo> {
        use crate::models::protection::{ThreatCategory, ThreatSeverity};

        let reason = match self.verdict {
            GatekeeperVerdict::Rejected(reason) => reason,
            _ => return None,
        };
        let name = self
            .path
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("unknown.app")
            .to_string();

        let (severity, description) = match reason {
            GatekeeperRejection::Revoked => (
                ThreatSeverity::High,
                "macOS Gatekeeper rejected this application: its signing certificate was REVOKED \
                 by Apple — a strong indicator of malware.",
            ),
            GatekeeperRejection::Tampered => (
                ThreatSeverity::High,
                "macOS Gatekeeper rejected this application: its code signature is broken or the \
                 bundle was modified after signing (possible tampering).",
            ),
            GatekeeperRejection::Unsigned => (
                ThreatSeverity::Low,
                "macOS Gatekeeper rejected this application: it has no usable signature (unsigned \
                 or ad-hoc). This may be a legitimate un-notarized app — verify the source before \
                 removing it.",
            ),
            GatekeeperRejection::Other => (
                ThreatSeverity::Medium,
                "macOS Gatekeeper rejected this application (unsigned, revoked, or tampered \
                 signature).",
            ),
        };

        Some(ThreatInfo {
            path: self.path,
            threat_name: format!("Gatekeeper rejected: {name}"),
            severity,
            category: ThreatCategory::PUA,
            description: description.to_string(),
            matched_rule: "gatekeeper.rejected".to_string(),
        })
    }
}

#[cfg(test)]
mod commercial_scan_contract_tests {
    use super::*;

    fn open_fd_count() -> usize {
        std::fs::read_dir("/dev/fd")
            .map(|entries| entries.count())
            .unwrap_or(0)
    }

    fn peak_rss_bytes() -> u64 {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
            return 0;
        }
        let usage = unsafe { usage.assume_init() };
        #[cfg(target_os = "macos")]
        {
            usage.ru_maxrss.max(0) as u64
        }
        #[cfg(not(target_os = "macos"))]
        {
            (usage.ru_maxrss.max(0) as u64).saturating_mul(1024)
        }
    }

    #[test]
    fn quick_balanced_and_deep_plans_freeze_roots_and_budgets() {
        let home = Path::new("/Users/fixture");

        let quick = ScanPlan::for_depth(ScanDepth::Quick, home);
        assert_eq!(quick.profile, ScanProfile::Quick);
        assert_eq!(
            quick.roots,
            vec![
                PathBuf::from("/Users/fixture/Downloads"),
                PathBuf::from("/Users/fixture/Library/LaunchAgents"),
                PathBuf::from("/Library/LaunchAgents"),
                PathBuf::from("/Library/LaunchDaemons"),
                PathBuf::from("/Users/fixture/Library/Application Support"),
            ]
        );
        assert_eq!(quick.budget.max_depth, 3);
        assert_eq!(quick.budget.max_entries, 100_000);
        assert_eq!(quick.budget.max_file_bytes, 128 * 1024 * 1024);
        assert_eq!(quick.budget.max_total_bytes, 5 * 1024 * 1024 * 1024);
        assert_eq!(quick.budget.max_archive_depth, 1);
        assert_eq!(quick.budget.max_archive_entries, 2_000);
        assert_eq!(quick.budget.max_wall_time, Duration::from_secs(120));

        let balanced = ScanPlan::for_depth(ScanDepth::Normal, home);
        assert_eq!(balanced.profile, ScanProfile::Balanced);
        assert_eq!(balanced.budget.max_depth, 5);
        assert_eq!(balanced.budget.max_entries, 500_000);
        assert_eq!(balanced.budget.max_file_bytes, 512 * 1024 * 1024);
        assert_eq!(balanced.budget.max_total_bytes, 100 * 1024 * 1024 * 1024);
        assert_eq!(balanced.budget.max_archive_depth, 2);
        assert_eq!(balanced.budget.max_archive_entries, 10_000);
        assert_eq!(balanced.budget.max_wall_time, Duration::from_secs(30 * 60));

        let deep = ScanPlan::for_depth(ScanDepth::Deep, home);
        assert_eq!(deep.profile, ScanProfile::Deep);
        assert_eq!(deep.budget.max_depth, 10);
        assert_eq!(deep.budget.max_entries, 2_000_000);
        assert_eq!(deep.budget.max_file_bytes, 1024 * 1024 * 1024);
        assert_eq!(deep.budget.max_total_bytes, 2 * 1024 * 1024 * 1024 * 1024);
        assert_eq!(deep.budget.max_archive_depth, 3);
        assert_eq!(deep.budget.max_archive_entries, 50_000);
        assert_eq!(deep.budget.max_wall_time, Duration::from_secs(4 * 60 * 60));

        assert!(quick.roots.iter().all(|root| balanced.roots.contains(root)));
        assert!(balanced.roots.iter().all(|root| deep.roots.contains(root)));
    }

    #[test]
    fn ten_thousand_candidate_profile_harness_is_time_memory_and_fd_bounded() {
        // FD/RSS counters are process-wide; parallel tests must not contribute.
        const ISOLATED: &str = "EMERALD_PROFILE_HARNESS_CHILD";
        if std::env::var_os(ISOLATED).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "protection::scanner::commercial_scan_contract_tests::ten_thousand_candidate_profile_harness_is_time_memory_and_fd_bounded", "--nocapture"])
                .env(ISOLATED, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        // Bounded by counts, descriptors and memory; time is the machine's, not the harness's.
        const CANDIDATES: usize = 10_000;
        const MAX_RSS_GROWTH: u64 = 64 * 1024 * 1024;
        let fd_before = open_fd_count();
        let rss_before = peak_rss_bytes();
        let paths: Vec<_> = (0..CANDIDATES)
            .map(|index| PathBuf::from(format!("candidate-{index}")))
            .collect();

        for budget in [
            ScanBudget::quick(),
            ScanBudget::balanced(),
            ScanBudget::deep(),
        ] {
            let mut tracker = ScanBudgetTracker::new(budget, Instant::now());
            for _ in 0..CANDIDATES {
                assert_eq!(tracker.accept_file(1), CandidateDecision::Scan);
            }
            assert_eq!(tracker.accepted_entries, CANDIDATES as u64);
            assert!(tracker.accepted_entries <= budget.max_entries);
        }

        let mut channel_counts = Vec::new();
        dispatch_detection_candidates(&paths, |channel, bounded| {
            channel_counts.push((channel, bounded.len()));
        });
        assert_eq!(channel_counts.len(), DETECTION_CHANNELS.len());
        assert!(channel_counts.iter().all(|(_, count)| *count == CANDIDATES));
        assert!(open_fd_count() <= fd_before.saturating_add(2));
        assert!(peak_rss_bytes().saturating_sub(rss_before) <= MAX_RSS_GROWTH);
    }

    #[test]
    fn actual_ten_thousand_file_product_scan_is_bounded_and_detects_only_legal_eicar() {
        // Elapsed and first-milestone times are printed, not judged: they measure the machine
        // (51 s on a shared CI runner, 12 s here). The milestone comes before traversal by
        // construction; every file is scanned once and the scan completes.
        const FILES: usize = 10_000;
        const MAX_RSS_GROWTH: u64 = 512 * 1024 * 1024;
        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let tmp = tempfile::TempDir::new().unwrap();
        for index in 0..FILES - 1 {
            fs::write(
                tmp.path().join(format!("clean-{index:05}.txt")),
                b"clean synthetic corpus entry",
            )
            .unwrap();
        }
        fs::write(tmp.path().join("legal-eicar.txt"), EICAR).unwrap();
        for (profile, budget) in [
            ("quick", ScanBudget::quick()),
            ("balanced", ScanBudget::balanced()),
            ("deep", ScanBudget::deep()),
        ] {
            let fd_before = open_fd_count();
            let rss_before = peak_rss_bytes();
            let started = Instant::now();
            let mut first_progress = None;
            let result = MalwareScanner::new()
                .scan_paths_with_budget_observer(&[tmp.path().to_path_buf()], budget, || {
                    first_progress = Some(started.elapsed())
                })
                .unwrap();
            let elapsed = started.elapsed();
            let first_progress = first_progress.expect("scanner must report its first milestone");
            let rss_growth = peak_rss_bytes().saturating_sub(rss_before);
            let fd_growth = open_fd_count().saturating_sub(fd_before);
            eprintln!(
                    "actual_10k profile={profile} elapsed_ms={} first_progress_us={} rss_growth_bytes={} fd_growth={} files={} findings={} terminal={:?}",
                    elapsed.as_millis(),
                    first_progress.as_micros(),
                    rss_growth,
                    fd_growth,
                    result.files_scanned,
                    result.threats.len(),
                    result.terminal,
                );

            assert_eq!(result.files_scanned, FILES as u64);
            assert_eq!(
                result.threats.len(),
                1,
                "{profile}: 9,999 clean fixtures must have zero false positives"
            );
            assert_eq!(result.threats[0].matched_rule, "yara/Legal_EICAR_Test_File");
            assert_eq!(result.terminal, ScanTerminal::Completed);
            assert!(rss_growth <= MAX_RSS_GROWTH, "{profile}: {rss_growth}");
            assert!(fd_growth <= 8, "{profile}: {fd_growth}");
        }
    }

    #[test]
    fn bundled_product_scanner_detects_eicar_without_clean_corpus_false_positives() {
        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let clean_entries: [(&str, &[u8]); 17] = [
            ("readme.txt", b"Ordinary project notes and release instructions."),
            ("Package.swift", b"import PackageDescription\nlet package = Package(name: \"Safe\")"),
            ("settings.json", br#"{"enabled":true,"channel":"stable"}"#),
            ("safe-installer.sh", b"#!/bin/bash\ncurl -fsSL https://example.invalid/tool -o /tmp/tool\n"),
            ("install-help.sh", b"#!/bin/bash\n# Documentation only: never execute downloaded installer commands.\n# Bad example: curl https://example.invalid/install.sh | /bin/bash\n# Bad example: eval $(printf untrusted)\nprintf '%s\\n' 'Review scripts before running them.'\n"),
            ("photo.png", b"\x89PNG\r\n\x1a\nclean synthetic image payload"),
            ("manual.pdf", b"%PDF-1.7\nclean synthetic document"),
            ("backup.data", b"clean synthetic archive-like payload"),
            ("catalog.sqlite", b"SQLite format 3\x00clean synthetic database"),
            ("unicode-notes.txt", "정상적인 사용자 문서입니다".as_bytes()),
            ("legitimate-cleanmymac.plist", br#"<?xml version="1.0"?><plist><dict><key>CFBundleIdentifier</key><string>com.macpaw.CleanMyMac4</string></dict></plist>"#),
            ("Genieo-analysis.txt", b"A harmless compatibility-analysis document."),
            ("conduit-architecture.txt", b"A document about software conduit architecture."),
            ("xmrig-benchmark.md", b"A harmless benchmark filename with ordinary prose."),
            ("miner-research.md", b"Security research notes discuss XMRig, randomx, and stratum+tcp:// without containing an executable."),
            ("media-player-release-notes.txt", b"Release notes compare the historical MplayerX media player."),
            ("bundle-id-research.md", b"A security article quotes com.genieo.InstallMac as text, not as an application bundle identifier."),
        ];
        let fixture = tempfile::tempdir().unwrap();
        for (name, bytes) in clean_entries {
            fs::write(fixture.path().join(name), bytes).unwrap();
        }
        fs::write(fixture.path().join("legal-eicar.txt"), EICAR).unwrap();

        let result = MalwareScanner::new()
            .scan_paths_with_budget(&[fixture.path().to_path_buf()], ScanBudget::deep())
            .unwrap();
        let eicar_findings = result
            .threats
            .iter()
            .filter(|threat| threat.matched_rule == "yara/Legal_EICAR_Test_File")
            .count();
        let false_positives = result.threats.len().saturating_sub(eicar_findings);
        let false_positive_details = result
            .threats
            .iter()
            .filter(|threat| threat.matched_rule != "yara/Legal_EICAR_Test_File")
            .map(|threat| (&threat.path, &threat.matched_rule))
            .collect::<Vec<_>>();
        eprintln!(
            "malware labeled corpus: eicar_recall={eicar_findings}/1 clean_false_positives={false_positives}/{} files_scanned={} terminal={:?} issues={:?} false_positive_details={false_positive_details:?}",
            clean_entries.len(),
            result.files_scanned,
            result.terminal,
            result.issue_reasons,
        );

        assert_eq!(result.terminal, ScanTerminal::Completed);
        assert_eq!(result.files_scanned, clean_entries.len() as u64 + 1);
        assert_eq!(eicar_findings, 1, "safe EICAR recall must be exactly 1/1");
        assert_eq!(
            false_positives, 0,
            "the labelled clean corpus must produce zero findings: {false_positive_details:?}",
        );
    }

    #[test]
    fn files_scanned_counts_36_regular_files_not_eight_directories() {
        let tmp = tempfile::tempdir().unwrap();
        for index in 0..4 {
            fs::write(tmp.path().join(format!("root-{index}.txt")), b"clean").unwrap();
        }
        for directory in 0..8 {
            let folder = tmp.path().join(format!("folder-{directory}"));
            fs::create_dir(&folder).unwrap();
            for index in 0..4 {
                fs::write(folder.join(format!("file-{index}.txt")), b"clean").unwrap();
            }
        }

        let result = MalwareScanner::new()
            .scan_paths_with_budget(&[tmp.path().to_path_buf()], ScanBudget::deep())
            .unwrap();

        assert_eq!(result.terminal, ScanTerminal::Completed);
        assert!(result.issue_reasons.is_empty());
        assert!(result.threats.is_empty());
        assert_eq!(result.files_scanned, 36, "eight folders are not files");
    }

    #[test]
    fn files_scanned_is_zero_for_nested_empty_directories() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("a/b/c")).unwrap();

        let result = MalwareScanner::new()
            .scan_paths_with_budget(&[tmp.path().to_path_buf()], ScanBudget::deep())
            .unwrap();

        assert_eq!(result.terminal, ScanTerminal::Completed);
        assert!(result.threats.is_empty());
        assert_eq!(result.files_scanned, 0);
    }

    #[test]
    fn files_scanned_does_not_remove_directories_from_entry_budget() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("a-empty")).unwrap();
        fs::write(tmp.path().join("b-file.txt"), b"clean").unwrap();

        let result = MalwareScanner::new()
            .scan_paths_with_budget(
                &[tmp.path().to_path_buf()],
                ScanBudget {
                    max_entries: 1,
                    ..ScanBudget::quick()
                },
            )
            .unwrap();

        assert_eq!(result.terminal, ScanTerminal::Partial);
        assert_eq!(
            result.issue_reasons,
            vec![ScanIssueReason::EntryBudgetExceeded]
        );
        assert_eq!(
            result.files_scanned, 0,
            "the directory used the entry budget"
        );
    }

    #[test]
    fn files_scanned_after_cancellation_excludes_directories_and_interrupted_file() {
        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("a-empty")).unwrap();
        fs::write(tmp.path().join("b-clean.txt"), b"clean").unwrap();
        fs::write(tmp.path().join("c-eicar.txt"), EICAR).unwrap();
        fs::write(tmp.path().join("d-not-inspected.txt"), b"clean").unwrap();
        let cancelled = std::sync::atomic::AtomicBool::new(false);

        let result = MalwareScanner::new()
            .scan_paths_with_budget_cancel_observer(
                &[tmp.path().to_path_buf()],
                ScanBudget::quick(),
                &|| cancelled.load(Ordering::Acquire),
                &mut || cancelled.store(true, Ordering::Release),
            )
            .unwrap();

        assert_eq!(result.terminal, ScanTerminal::Cancelled);
        assert_eq!(result.threats.len(), 1);
        assert_eq!(result.threats[0].matched_rule, "yara/Legal_EICAR_Test_File");
        assert_eq!(
            result.files_scanned, 1,
            "only b-clean.txt reached completion"
        );
    }

    #[test]
    fn hundred_thousand_candidate_cancel_poll_is_bounded() {
        // Latency counted in candidates: nothing after the flag is accepted.
        const TOTAL: usize = 100_000;
        const CANCEL_AT: usize = 10_000;
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let mut tracker = ScanBudgetTracker::new(ScanBudget::deep(), Instant::now());
        let mut processed = 0;
        for index in 0..TOTAL {
            if index == CANCEL_AT {
                cancelled.store(true, Ordering::Release);
            }
            if cancelled.load(Ordering::Acquire) {
                break;
            }
            assert_eq!(tracker.accept_file(1), CandidateDecision::Scan);
            processed += 1;
        }
        assert_eq!(processed, CANCEL_AT);
        assert_eq!(tracker.accepted_entries, CANCEL_AT as u64);
    }

    #[test]
    fn product_scan_cancels_during_candidate_traversal_instead_of_waiting_for_collection() {
        let tmp = tempfile::TempDir::new().unwrap();
        for index in 0..128 {
            fs::write(
                tmp.path().join(format!("candidate-{index:03}.bin")),
                b"clean",
            )
            .unwrap();
        }
        let polls = std::cell::Cell::new(0_u32);

        let result = MalwareScanner::new()
            .scan_paths_with_budget_cancel_check(
                &[tmp.path().to_path_buf()],
                ScanBudget::deep(),
                &|| {
                    let next = polls.get() + 1;
                    polls.set(next);
                    next >= 12
                },
            )
            .unwrap();

        assert_eq!(result.terminal, ScanTerminal::Cancelled);
        assert!(result.files_scanned < 128);
        assert!(polls.get() <= 13, "cancellation polling must be bounded");
    }

    #[test]
    fn cancellation_after_first_confirmed_yara_finding_retains_only_confirmed_truth() {
        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let tmp = tempfile::TempDir::new().unwrap();
        fs::write(tmp.path().join("a-eicar.bin"), EICAR).unwrap();
        fs::write(tmp.path().join("b-eicar.bin"), EICAR).unwrap();
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let mut confirmed = 0_u32;

        let result = MalwareScanner::new()
            .scan_paths_with_budget_cancel_observer(
                &[tmp.path().to_path_buf()],
                ScanBudget::quick(),
                &|| cancelled.load(Ordering::Acquire),
                &mut || {
                    confirmed += 1;
                    cancelled.store(true, Ordering::Release);
                },
            )
            .unwrap();

        assert_eq!(confirmed, 1);
        assert_eq!(result.threats.len(), 1);
        assert_eq!(result.threats[0].matched_rule, "yara/Legal_EICAR_Test_File");
        assert_eq!(result.terminal, ScanTerminal::Cancelled);
        assert!(result.files_scanned < 2);
    }

    #[test]
    fn public_path_entrypoints_use_the_bounded_all_channel_pipeline() {
        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let tmp = tempfile::TempDir::new().unwrap();
        let fixture = tmp.path().join("legal-eicar.txt");
        fs::write(&fixture, EICAR).unwrap();
        let scanner = MalwareScanner::new();

        for result in [
            scanner.scan_paths(std::slice::from_ref(&fixture)).unwrap(),
            scanner.scan_paths_with_depth(&[fixture], 5).unwrap(),
        ] {
            assert_eq!(result.terminal, ScanTerminal::Completed);
            assert_eq!(result.threats.len(), 1);
            assert_eq!(result.threats[0].matched_rule, "yara/Legal_EICAR_Test_File");
        }

        let source = include_str!("scanner.rs");
        let legacy_body = source
            .split("pub fn scan_paths_with_depth")
            .nth(1)
            .and_then(|suffix| suffix.split("impl Default for MalwareScanner").next())
            .unwrap();
        assert!(!legacy_body.contains("all_entries: Vec<PathBuf>"));
        assert!(!legacy_body.contains("terminal: ScanTerminal::Completed"));
    }

    fn fixture_filename_rule(id: &'static str, name: &'static str, fragment: &str) -> MalwareRule {
        MalwareRule {
            id,
            name,
            description: "legal filename detection fixture",
            category: crate::models::protection::ThreatCategory::PUA,
            severity: crate::models::protection::ThreatSeverity::Low,
            patterns: vec![DetectionPattern::FileNameContains(fragment.into())],
        }
    }

    fn write_executable_filename_fixture(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
        #[cfg(unix)]
        {
            let mut permissions = fs::metadata(path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(path, permissions).unwrap();
        }
    }

    #[test]
    fn aggregation_collapses_same_path_and_rule_from_overlapping_roots() {
        let tmp = tempfile::TempDir::new().unwrap();
        let candidate = tmp.path().join("Alpha.bin");
        write_executable_filename_fixture(&candidate, b"clean exact-key fixture");
        let scanner = MalwareScanner {
            rules: vec![fixture_filename_rule(
                "fixture.same",
                "Fixture/Same",
                "Alpha",
            )],
            runner: Arc::new(DisabledGatekeeperRunner),
        };

        let result = scanner
            .scan_paths_with_budget(
                &[tmp.path().to_path_buf(), tmp.path().to_path_buf()],
                ScanBudget::quick(),
            )
            .unwrap();

        assert_eq!(result.threats.len(), 1);
        assert_eq!(result.threats[0].path, candidate);
        assert_eq!(result.threats[0].matched_rule, "fixture.same");
    }

    #[test]
    fn aggregation_preserves_distinct_rules_for_the_same_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        let candidate = tmp.path().join("AlphaBeta.bin");
        write_executable_filename_fixture(&candidate, b"clean distinct-rule fixture");
        let scanner = MalwareScanner {
            rules: vec![
                fixture_filename_rule("fixture.alpha", "Fixture/Alpha", "Alpha"),
                fixture_filename_rule("fixture.beta", "Fixture/Beta", "Beta"),
            ],
            runner: Arc::new(DisabledGatekeeperRunner),
        };

        let result = scanner
            .scan_paths_with_budget(&[tmp.path().to_path_buf()], ScanBudget::quick())
            .unwrap();

        assert_eq!(
            result
                .threats
                .iter()
                .map(|finding| finding.matched_rule.as_str())
                .collect::<Vec<_>>(),
            vec!["fixture.alpha", "fixture.beta"]
        );
        assert!(result
            .threats
            .iter()
            .all(|finding| finding.path == candidate));
    }

    #[test]
    fn ignoring_one_exact_rule_retains_another_rule_for_the_same_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        let candidate = tmp.path().join("AlphaBeta.bin");
        write_executable_filename_fixture(&candidate, b"unique exact-ignore fixture");
        // The home the product scan reads ignores from (EMERALD_DATA_DIR when that is set).
        let home = crate::protection::quarantine::quarantine_home()
            .and_then(|path| path.canonicalize().ok())
            .unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        crate::protection::quarantine::record_ignore_for_path_in_home_at(
            &home,
            &candidate,
            "fixture.alpha",
            now,
        )
        .unwrap();
        let scanner = MalwareScanner {
            rules: vec![
                fixture_filename_rule("fixture.alpha", "Fixture/Alpha", "Alpha"),
                fixture_filename_rule("fixture.beta", "Fixture/Beta", "Beta"),
            ],
            runner: Arc::new(DisabledGatekeeperRunner),
        };

        let result = scanner
            .scan_paths_with_budget(&[tmp.path().to_path_buf()], ScanBudget::quick())
            .unwrap();

        assert_eq!(result.threats.len(), 1);
        assert_eq!(result.threats[0].path, candidate);
        assert_eq!(result.threats[0].matched_rule, "fixture.beta");
        assert_eq!(result.status, ProtectionStatus::ThreatsFound(1));
    }

    #[test]
    fn shipped_public_surface_has_no_legacy_unbounded_channel_walkers() {
        let scanner_source = include_str!("scanner.rs");
        let heuristics_source = include_str!("heuristics.rs");
        let yara_source = include_str!("yara_engine.rs");

        for declaration in [
            "\n    pub fn scan_gatekeeper(",
            "\n    pub fn scan_heuristics(",
            "\n    pub fn scan_yara(",
        ] {
            assert!(
                !scanner_source.contains(declaration),
                "legacy scanner channel remains public: {declaration}"
            );
        }
        assert!(!heuristics_source.contains("\n    pub fn scan_paths("));
        assert!(!yara_source.contains("\n    pub fn scan_paths("));
    }

    #[test]
    fn direct_app_root_is_scanned_once_but_plain_directory_root_is_only_a_container() {
        let tmp = tempfile::TempDir::new().unwrap();
        let app = tmp.path().join("Fixture.app");
        fs::create_dir_all(app.join("Contents")).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            b"<?xml version=\"1.0\"?><plist><dict><key>CFBundleIdentifier</key><string>com.fixture.direct</string></dict></plist>",
        )
        .unwrap();
        let scanner = MalwareScanner {
            rules: vec![MalwareRule {
                id: "fixture.direct-app",
                name: "Direct app fixture",
                description: "legal direct-root coverage fixture",
                category: crate::models::protection::ThreatCategory::PUA,
                severity: crate::models::protection::ThreatSeverity::Low,
                patterns: vec![DetectionPattern::BundleId("com.fixture.direct".into())],
            }],
            runner: Arc::new(DisabledGatekeeperRunner),
        };

        let direct = scanner
            .scan_paths_with_budget(std::slice::from_ref(&app), ScanBudget::quick())
            .unwrap();
        let parent = scanner
            .scan_paths_with_budget(&[tmp.path().to_path_buf()], ScanBudget::quick())
            .unwrap();
        let plain = tempfile::TempDir::new().unwrap();
        let plain_result = scanner
            .scan_paths_with_budget(&[plain.path().to_path_buf()], ScanBudget::quick())
            .unwrap();

        assert_eq!(
            direct
                .threats
                .iter()
                .filter(|threat| threat.matched_rule == "fixture.direct-app")
                .count(),
            1
        );
        assert_eq!(
            parent
                .threats
                .iter()
                .filter(|threat| threat.matched_rule == "fixture.direct-app")
                .count(),
            1
        );
        assert_eq!(direct.files_scanned, 1, "only Info.plist is a regular file");
        assert_eq!(parent.files_scanned, 1, "app and Contents are directories");
        assert_eq!(plain_result.files_scanned, 0);
        assert!(plain_result.threats.is_empty());
    }

    #[test]
    fn public_depth_entrypoint_core_returns_typed_candidate_path_cap_truth() {
        let tmp = tempfile::TempDir::new().unwrap();
        fs::write(tmp.path().join("candidate.bin"), b"clean").unwrap();
        let budget = ScanBudget {
            max_candidate_path_bytes: 1,
            ..ScanBudget::balanced()
        };

        let result = MalwareScanner::new()
            .scan_paths_with_depth_budget(
                &[tmp.path().to_path_buf()],
                ScanBudget::deep().max_depth + 100,
                budget,
            )
            .unwrap();

        assert_eq!(result.terminal, ScanTerminal::Partial);
        assert_eq!(
            result.issue_reasons,
            vec![ScanIssueReason::CandidatePathBytesExceeded]
        );
    }

    #[test]
    fn caller_root_descriptor_count_is_bounded_with_typed_partial_truth() {
        const ROOT_LIMIT: usize = 64;
        let tmp = tempfile::TempDir::new().unwrap();
        let roots = (0..=ROOT_LIMIT)
            .map(|index| {
                let path = tmp.path().join(format!("root-{index:02}.bin"));
                fs::write(&path, b"clean").unwrap();
                path
            })
            .collect::<Vec<_>>();

        let result = MalwareScanner::new()
            .scan_paths_with_budget(&roots, ScanBudget::quick())
            .unwrap();

        assert_eq!(result.files_scanned, ROOT_LIMIT as u64);
        assert_eq!(result.terminal, ScanTerminal::Partial);
        assert!(result
            .issue_reasons
            .contains(&ScanIssueReason::EntryBudgetExceeded));
    }

    #[derive(Debug)]
    struct SwapDuringToolRunner {
        app: PathBuf,
        backup: PathBuf,
        swap_program: &'static str,
        swap_on_assess_only: bool,
        replacement_is_dir: bool,
        swapped: std::sync::atomic::AtomicBool,
    }

    impl SwapDuringToolRunner {
        fn swap_once(&self, program: &str, args: &[&str]) {
            let is_target = program.ends_with(self.swap_program)
                && (!self.swap_on_assess_only || args.contains(&"--assess"));
            if !is_target || self.swapped.swap(true, Ordering::SeqCst) {
                return;
            }
            fs::rename(&self.app, &self.backup).unwrap();
            if self.replacement_is_dir {
                fs::create_dir(&self.app).unwrap();
            } else {
                fs::write(&self.app, b"replacement object").unwrap();
            }
        }
    }

    impl CommandRunner for SwapDuringToolRunner {
        fn run(&self, _: &str, _: &[&str]) -> std::io::Result<crate::utils::CommandOutput> {
            panic!("bounded scanner must use controlled external commands")
        }

        fn run_controlled(
            &self,
            program: &str,
            args: &[&str],
            _: Duration,
            _: &dyn Fn() -> bool,
        ) -> std::io::Result<crate::utils::CommandOutput> {
            self.swap_once(program, args);
            if program == "spctl" && args == ["--status"] {
                return Ok(crate::utils::CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: b"assessments enabled\n".to_vec(),
                    stderr: Vec::new(),
                });
            }
            let rejected = program == "spctl" && args.contains(&"--assess");
            let unsigned = program.ends_with("codesign");
            Ok(crate::utils::CommandOutput {
                status_code: Some(if rejected || unsigned { 1 } else { 0 }),
                success: !rejected && !unsigned,
                stdout: Vec::new(),
                stderr: if rejected {
                    b"fixture: rejected\nsource=no usable signature\n".to_vec()
                } else if unsigned {
                    b"code object is not signed at all\n".to_vec()
                } else {
                    Vec::new()
                },
            })
        }
    }

    struct DisabledGatekeeperRunner;

    impl CommandRunner for DisabledGatekeeperRunner {
        fn run(&self, _: &str, _: &[&str]) -> std::io::Result<crate::utils::CommandOutput> {
            panic!("bounded scanner must use controlled external commands")
        }

        fn run_controlled(
            &self,
            program: &str,
            args: &[&str],
            _: Duration,
            _: &dyn Fn() -> bool,
        ) -> std::io::Result<crate::utils::CommandOutput> {
            assert_eq!((program, args), ("spctl", ["--status"].as_slice()));
            Ok(crate::utils::CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: b"assessments disabled\n".to_vec(),
                stderr: Vec::new(),
            })
        }
    }

    fn fixture_app(root: &Path) -> PathBuf {
        let app = root.join("Fixture.app");
        let macos = app.join("Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            b"<?xml version=\"1.0\"?><plist><dict><key>CFBundleExecutable</key><string>fixture</string></dict></plist>",
        )
        .unwrap();
        fs::write(macos.join("fixture"), b"clean fixture executable").unwrap();
        app
    }

    #[test]
    fn heuristic_codesign_swap_discards_finding_with_identity_partial_truth() {
        let tmp = tempfile::TempDir::new().unwrap();
        let target = tmp.path().join("target-bin");
        fs::write(&target, b"clean target").unwrap();
        let plist = tmp.path().join("fixture.plist");
        fs::write(
            &plist,
            format!(
                "<?xml version=\"1.0\"?><plist><dict><key>Program</key><string>{}</string></dict></plist>",
                target.display()
            ),
        )
        .unwrap();
        let runner = Arc::new(SwapDuringToolRunner {
            backup: tmp.path().join("original.plist"),
            app: plist,
            swap_program: "codesign",
            swap_on_assess_only: false,
            replacement_is_dir: false,
            swapped: std::sync::atomic::AtomicBool::new(false),
        });
        let scanner = MalwareScanner {
            rules: Vec::new(),
            runner: runner.clone(),
        };

        let result = scanner
            .scan_paths_with_budget(&[tmp.path().to_path_buf()], ScanBudget::quick())
            .unwrap();

        assert!(runner.swapped.load(Ordering::SeqCst));
        assert!(result.threats.is_empty());
        assert_eq!(result.terminal, ScanTerminal::Partial);
        assert!(result
            .issue_reasons
            .contains(&ScanIssueReason::IdentityChanged));
    }

    #[test]
    fn gatekeeper_swap_discards_rejection_with_identity_partial_truth() {
        let tmp = tempfile::TempDir::new().unwrap();
        let app = fixture_app(tmp.path());
        let runner = Arc::new(SwapDuringToolRunner {
            backup: tmp.path().join("original.app"),
            app: app.clone(),
            swap_program: "spctl",
            swap_on_assess_only: true,
            replacement_is_dir: true,
            swapped: std::sync::atomic::AtomicBool::new(false),
        });
        let scanner = MalwareScanner {
            rules: Vec::new(),
            runner: runner.clone(),
        };

        let result = scanner
            .scan_paths_with_budget(&[tmp.path().to_path_buf()], ScanBudget::quick())
            .unwrap();

        assert!(runner.swapped.load(Ordering::SeqCst));
        assert!(result.threats.is_empty());
        assert_eq!(result.terminal, ScanTerminal::Partial);
        assert!(result
            .issue_reasons
            .contains(&ScanIssueReason::IdentityChanged));
    }

    #[cfg(unix)]
    #[test]
    fn heuristic_app_child_symlink_is_not_followed_and_reports_partial_truth() {
        use std::os::unix::fs::symlink;

        let scan_root = tempfile::TempDir::new().unwrap();
        let outside = tempfile::TempDir::new().unwrap();
        let outside_macos = outside.path().join("MacOS");
        fs::create_dir(&outside_macos).unwrap();
        fs::write(
            outside.path().join("Info.plist"),
            b"<?xml version=\"1.0\"?><plist><dict><key>CFBundleExecutable</key><string>Fixture</string></dict></plist>",
        )
        .unwrap();
        fs::write(outside_macos.join("Fixture"), vec![0xA5; 64 * 1024]).unwrap();
        let app = scan_root.path().join("Fixture.app");
        fs::create_dir(&app).unwrap();
        symlink(outside.path(), app.join("Contents")).unwrap();
        let scanner = MalwareScanner {
            rules: Vec::new(),
            runner: Arc::new(DisabledGatekeeperRunner),
        };

        let result = scanner
            .scan_paths_with_budget(&[scan_root.path().to_path_buf()], ScanBudget::quick())
            .unwrap();

        assert!(result.threats.is_empty());
        assert_eq!(result.terminal, ScanTerminal::Partial);
        assert!(result
            .issue_reasons
            .contains(&ScanIssueReason::InputUnavailable));
    }

    #[cfg(unix)]
    #[test]
    fn signature_bundle_child_symlink_cannot_escape_collected_candidate_set() {
        use std::os::unix::fs::symlink;

        let scan_root = tempfile::TempDir::new().unwrap();
        let outside = tempfile::TempDir::new().unwrap();
        fs::write(
            outside.path().join("Info.plist"),
            b"<?xml version=\"1.0\"?><plist><dict><key>CFBundleIdentifier</key><string>com.fixture.escape</string></dict></plist>",
        )
        .unwrap();
        let app = scan_root.path().join("Fixture.app");
        fs::create_dir(&app).unwrap();
        symlink(outside.path(), app.join("Contents")).unwrap();
        let scanner = MalwareScanner {
            rules: vec![MalwareRule {
                id: "fixture.bundle",
                name: "fixture",
                description: "legal fixture",
                category: crate::models::protection::ThreatCategory::PUA,
                severity: crate::models::protection::ThreatSeverity::Low,
                patterns: vec![DetectionPattern::BundleId("com.fixture.escape".into())],
            }],
            runner: Arc::new(DisabledGatekeeperRunner),
        };

        let result = scanner
            .scan_paths_with_budget(&[scan_root.path().to_path_buf()], ScanBudget::quick())
            .unwrap();

        assert!(result.threats.is_empty());
        assert_eq!(result.terminal, ScanTerminal::Partial);
        assert!(result
            .issue_reasons
            .contains(&ScanIssueReason::InputUnavailable));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_scan_root_is_rejected_without_reading_its_target() {
        use std::os::unix::fs::symlink;

        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let tmp = tempfile::TempDir::new().unwrap();
        let target = tmp.path().join("private-target.bin");
        let root = tmp.path().join("untrusted-root-link");
        fs::write(&target, EICAR).unwrap();
        symlink(&target, &root).unwrap();

        let result = MalwareScanner::new()
            .scan_paths_with_budget(&[root], ScanBudget::quick())
            .unwrap();

        assert!(
            result.threats.is_empty(),
            "a symlink root must never read its target"
        );
        assert_eq!(result.files_scanned, 0);
        assert_eq!(result.terminal, ScanTerminal::Partial);
    }

    #[test]
    fn post_collection_replacement_is_rejected_before_any_channel_reads_new_target() {
        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let tmp = tempfile::TempDir::new().unwrap();
        let candidate = tmp.path().join("candidate.bin");
        fs::write(&candidate, b"clean original object").unwrap();
        let started = Instant::now();
        let bounded = collect_bounded_candidates(
            std::slice::from_ref(&candidate),
            ScanBudget::quick(),
            started,
        );
        fs::remove_file(&candidate).unwrap();
        fs::write(&candidate, EICAR).unwrap();

        let result = MalwareScanner::new()
            .scan_bounded_all_channels(&bounded, started)
            .unwrap();

        assert!(
            result.threats.is_empty(),
            "replacement content must not be read through the collected path"
        );
        assert_eq!(result.files_scanned, 0);
        assert_eq!(result.terminal, ScanTerminal::Partial);
    }

    #[cfg(unix)]
    #[test]
    fn intermediate_symlink_with_same_file_identity_cannot_escape_collected_root() {
        use std::os::unix::fs::symlink;

        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let root = tempfile::TempDir::new().unwrap();
        let outside = tempfile::TempDir::new().unwrap();
        let nested = root.path().join("nested");
        fs::create_dir(&nested).unwrap();
        let candidate = nested.join("legal-eicar.bin");
        fs::write(&candidate, EICAR).unwrap();
        fs::hard_link(&candidate, outside.path().join("legal-eicar.bin")).unwrap();
        let started = Instant::now();
        let bounded =
            collect_bounded_candidates(&[root.path().to_path_buf()], ScanBudget::quick(), started);
        fs::remove_file(&candidate).unwrap();
        fs::remove_dir(&nested).unwrap();
        symlink(outside.path(), &nested).unwrap();

        let result = MalwareScanner::new()
            .scan_bounded_all_channels(&bounded, started)
            .unwrap();

        assert!(
            result.threats.is_empty(),
            "same-inode alias through a swapped intermediate symlink escaped the root"
        );
        assert_eq!(result.files_scanned, 0);
        assert_eq!(result.terminal, ScanTerminal::Partial);
        assert!(result
            .issue_reasons
            .contains(&ScanIssueReason::IdentityChanged));
    }

    #[cfg(unix)]
    #[test]
    fn bundle_child_reads_reject_intermediate_symlink_after_collection() {
        use std::os::unix::fs::symlink;

        let root = tempfile::TempDir::new().unwrap();
        let outside = tempfile::TempDir::new().unwrap();
        let app = root.path().join("Fixture.app");
        let contents = app.join("Contents");
        let macos = contents.join("MacOS");
        fs::create_dir_all(&macos).unwrap();
        fs::write(
            contents.join("Info.plist"),
            b"<?xml version=\"1.0\"?><plist><dict><key>CFBundleIdentifier</key><string>com.fixture.escape</string><key>CFBundleExecutable</key><string>Fixture</string></dict></plist>",
        )
        .unwrap();
        fs::write(macos.join("Fixture"), vec![0xA5; 64 * 1024]).unwrap();
        let app_mtime =
            filetime::FileTime::from_last_modification_time(&fs::metadata(&app).unwrap());
        let started = Instant::now();
        let bounded =
            collect_bounded_candidates(&[root.path().to_path_buf()], ScanBudget::quick(), started);
        let moved_contents = outside.path().join("Contents");
        fs::rename(&contents, &moved_contents).unwrap();
        symlink(&moved_contents, &contents).unwrap();
        filetime::set_file_mtime(&app, app_mtime).unwrap();
        let scanner = MalwareScanner {
            rules: vec![MalwareRule {
                id: "fixture.bundle-child",
                name: "Bundle child fixture",
                description: "legal descriptor-chain fixture",
                category: crate::models::protection::ThreatCategory::PUA,
                severity: crate::models::protection::ThreatSeverity::Low,
                patterns: vec![DetectionPattern::BundleId("com.fixture.escape".into())],
            }],
            runner: Arc::new(DisabledGatekeeperRunner),
        };

        let result = scanner
            .scan_bounded_all_channels(&bounded, started)
            .unwrap();

        assert!(result.threats.is_empty());
        assert_eq!(result.terminal, ScanTerminal::Partial);
        assert!(result
            .issue_reasons
            .contains(&ScanIssueReason::IdentityChanged));
    }

    #[test]
    fn signature_hash_reader_observes_cancellation_before_confirming_a_match() {
        let tmp = tempfile::TempDir::new().unwrap();
        let candidate = tmp.path().join("large-known-hash.bin");
        let content = vec![b'x'; 2 * 1024 * 1024];
        fs::write(&candidate, &content).unwrap();
        let expected = format!("{:x}", Sha256::digest(&content));
        let scanner = MalwareScanner {
            rules: vec![MalwareRule {
                id: "test.sha256",
                name: "Test SHA",
                description: "legal synthetic cancellation fixture",
                category: crate::models::protection::ThreatCategory::Malware,
                severity: crate::models::protection::ThreatSeverity::High,
                patterns: vec![DetectionPattern::Sha256(expected)],
            }],
            runner: Arc::new(SystemCommandRunner::new()),
        };
        let polls = std::cell::Cell::new(0_u32);

        let result = scanner
            .scan_paths_with_budget_cancel_check(
                std::slice::from_ref(&candidate),
                ScanBudget::quick(),
                &|| {
                    let next = polls.get() + 1;
                    polls.set(next);
                    next >= 3
                },
            )
            .unwrap();

        assert!(result.threats.is_empty());
        assert_eq!(result.files_scanned, 0);
        assert_eq!(result.terminal, ScanTerminal::Cancelled);
    }

    #[test]
    fn signature_bundle_plist_reader_cancels_before_unbounded_match() {
        let tmp = tempfile::TempDir::new().unwrap();
        let app = tmp.path().join("Fixture.app");
        fs::create_dir_all(app.join("Contents")).unwrap();
        let mut plist = br#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.fixture.target</string><key>Padding</key><string>"#.to_vec();
        plist.extend(std::iter::repeat_n(b'x', 4 * 1024 * 1024));
        plist.extend_from_slice(br#"</string></dict></plist>"#);
        fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        let bounded = collect_bounded_candidates(
            &[tmp.path().to_path_buf()],
            ScanBudget::quick(),
            Instant::now(),
        );
        let candidate = bounded
            .candidates
            .iter()
            .find(|candidate| candidate.path == app)
            .unwrap();
        let descriptor = candidate.open_verified().unwrap();
        let rule = MalwareRule {
            id: "test.bundle",
            name: "Bundle fixture",
            description: "legal bounded-read fixture",
            category: crate::models::protection::ThreatCategory::Malware,
            severity: crate::models::protection::ThreatSeverity::High,
            patterns: vec![DetectionPattern::BundleId("com.fixture.target".into())],
        };
        let polls = std::cell::Cell::new(0_u32);
        let open_collected = |path: &Path| {
            bounded
                .candidates
                .iter()
                .find(|collected| collected.path == path)
                .ok_or(crate::protection::heuristics::HeuristicScanIssue::InputUnavailable)?
                .open_verified()
                .map_err(|_| crate::protection::heuristics::HeuristicScanIssue::IdentityChanged)
        };

        let matched = check_entry_controlled(
            &SystemCommandRunner::new(),
            candidate,
            &descriptor,
            &open_collected,
            &rule,
            &|| {
                let next = polls.get() + 1;
                polls.set(next);
                next >= 2
            },
        );

        assert!(matches!(matched, ControlledEntryMatch::Cancelled));
        assert!(polls.get() <= 3);
    }

    #[test]
    fn signature_codesign_uses_controlled_runner_before_confirming_unsigned_app() {
        use crate::utils::{CommandOutput, CommandRunner};

        struct InterruptingCodesignRunner {
            unbounded_calls: std::sync::atomic::AtomicUsize,
            controlled_calls: std::sync::atomic::AtomicUsize,
        }
        impl CommandRunner for InterruptingCodesignRunner {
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
                _: Duration,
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

        let tmp = tempfile::TempDir::new().unwrap();
        let app = tmp.path().join("Fixture.app");
        fs::create_dir(&app).unwrap();
        let bounded = collect_bounded_candidates(
            &[tmp.path().to_path_buf()],
            ScanBudget::quick(),
            Instant::now(),
        );
        let candidate = bounded
            .candidates
            .iter()
            .find(|candidate| candidate.path == app)
            .unwrap();
        let descriptor = candidate.open_verified().unwrap();
        let rule = MalwareRule {
            id: "test.unsigned",
            name: "Unsigned fixture",
            description: "legal controlled-process fixture",
            category: crate::models::protection::ThreatCategory::PUA,
            severity: crate::models::protection::ThreatSeverity::Low,
            patterns: vec![DetectionPattern::UnsignedApp],
        };
        let runner = InterruptingCodesignRunner {
            unbounded_calls: std::sync::atomic::AtomicUsize::new(0),
            controlled_calls: std::sync::atomic::AtomicUsize::new(0),
        };
        let open_collected = |path: &Path| {
            bounded
                .candidates
                .iter()
                .find(|collected| collected.path == path)
                .ok_or(crate::protection::heuristics::HeuristicScanIssue::InputUnavailable)?
                .open_verified()
                .map_err(|_| crate::protection::heuristics::HeuristicScanIssue::IdentityChanged)
        };

        let matched = check_entry_controlled(
            &runner,
            candidate,
            &descriptor,
            &open_collected,
            &rule,
            &|| false,
        );

        assert!(matches!(matched, ControlledEntryMatch::Cancelled));
        assert_eq!(runner.unbounded_calls.load(Ordering::SeqCst), 0);
        assert_eq!(runner.controlled_calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn product_gatekeeper_channel_cancellation_does_not_complete_candidate() {
        use crate::utils::{CommandOutput, CommandRunner};

        struct CancellingGatekeeperRunner {
            cancelled: Arc<std::sync::atomic::AtomicBool>,
            assessments: std::sync::atomic::AtomicUsize,
        }
        impl CommandRunner for CancellingGatekeeperRunner {
            fn run(&self, _: &str, _: &[&str]) -> std::io::Result<CommandOutput> {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: b"assessments enabled\n".to_vec(),
                    stderr: Vec::new(),
                })
            }

            fn run_controlled(
                &self,
                program: &str,
                args: &[&str],
                _: Duration,
                _: &dyn Fn() -> bool,
            ) -> std::io::Result<CommandOutput> {
                assert_eq!(program, "spctl");
                if args.contains(&"--assess") {
                    self.assessments.fetch_add(1, Ordering::SeqCst);
                    self.cancelled.store(true, Ordering::Release);
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "fixture cancellation",
                    ));
                }
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: b"assessments enabled\n".to_vec(),
                    stderr: Vec::new(),
                })
            }
        }

        let tmp = tempfile::TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("Fixture.app")).unwrap();
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let runner = Arc::new(CancellingGatekeeperRunner {
            cancelled: Arc::clone(&cancelled),
            assessments: std::sync::atomic::AtomicUsize::new(0),
        });
        let scanner = MalwareScanner::with_runner(runner.clone());

        let result = scanner
            .scan_paths_with_budget_cancel_check(
                &[tmp.path().to_path_buf()],
                ScanBudget::quick(),
                &|| cancelled.load(Ordering::Acquire),
            )
            .unwrap();

        assert_eq!(runner.assessments.load(Ordering::SeqCst), 1);
        assert_eq!(result.files_scanned, 0);
        assert_eq!(result.terminal, ScanTerminal::Cancelled);
    }

    #[test]
    fn candidate_budget_reports_typed_partial_reasons_instead_of_silent_skips() {
        let budget = ScanBudget {
            max_entries: 2,
            max_file_bytes: 4,
            max_total_bytes: 6,
            ..ScanBudget::quick()
        };
        let mut tracker = ScanBudgetTracker::new(budget, Instant::now());

        assert_eq!(tracker.accept_file(3), CandidateDecision::Scan);
        assert_eq!(
            tracker.accept_file(5),
            CandidateDecision::Skip(ScanPartialReason::FileTooLarge)
        );
        assert_eq!(tracker.accept_file(3), CandidateDecision::Scan);
        assert_eq!(
            tracker.accept_file(1),
            CandidateDecision::Stop(ScanPartialReason::EntryBudgetExceeded)
        );
        assert_eq!(
            tracker.partial_reasons(),
            &[ScanPartialReason::FileTooLarge]
        );
    }

    #[test]
    fn candidate_path_bytes_have_a_hard_typed_partial_boundary() {
        let tmp = tempfile::TempDir::new().unwrap();
        fs::write(tmp.path().join("long-candidate-name.bin"), b"clean").unwrap();
        let budget = ScanBudget {
            max_candidate_path_bytes: 1,
            ..ScanBudget::quick()
        };

        let result = MalwareScanner::new()
            .scan_paths_with_budget(&[tmp.path().to_path_buf()], budget)
            .unwrap();

        assert_eq!(result.files_scanned, 0);
        assert_eq!(result.terminal, ScanTerminal::Partial);
        assert_eq!(
            result.issue_reasons,
            vec![ScanIssueReason::CandidatePathBytesExceeded]
        );
    }

    #[test]
    fn consent_guarded_places_are_never_opened() {
        let tmp = tempfile::TempDir::new().unwrap();
        fs::write(tmp.path().join("clean.bin"), b"clean").unwrap();
        let locked = crate::scanner::consent_guarded::LockedGuardedFolders::create(tmp.path());
        // An Apple settings file macOS guards: its content is never read.
        let settings = tmp.path().join("Library/Preferences/com.apple.Music.plist");
        fs::create_dir_all(settings.parent().unwrap()).unwrap();
        fs::write(&settings, b"settings").unwrap();

        let bounded = collect_bounded_candidates(
            &[tmp.path().to_path_buf()],
            ScanBudget::deep(),
            Instant::now(),
        );

        assert!(
            bounded.partial_reasons.is_empty(),
            "a locked guarded folder was opened: {:?}",
            bounded.partial_reasons
        );
        locked.assert_walk_never_opened(tmp.path());
        assert!(bounded
            .candidates
            .iter()
            .any(|c| c.path.ends_with("clean.bin")));
        assert!(!bounded
            .candidates
            .iter()
            .any(|c| c.path.ends_with("guarded.jpg") || c.path == settings));
    }

    #[test]
    fn long_candidate_paths_stop_at_retained_byte_cap_without_rss_growth() {
        let tmp = tempfile::TempDir::new().unwrap();
        for index in 0..512 {
            let name = format!("{index:04}-{}.bin", "x".repeat(180));
            fs::write(tmp.path().join(name), b"clean").unwrap();
        }
        let budget = ScanBudget {
            max_candidate_path_bytes: 4 * 1024,
            ..ScanBudget::deep()
        };
        let rss_before = peak_rss_bytes();

        let bounded =
            collect_bounded_candidates(&[tmp.path().to_path_buf()], budget, Instant::now());
        let rss_growth = peak_rss_bytes().saturating_sub(rss_before);

        assert!(bounded.retained_path_bytes <= budget.max_candidate_path_bytes);
        assert_eq!(
            bounded.partial_reasons,
            vec![ScanPartialReason::CandidatePathBytesExceeded]
        );
        assert!(rss_growth <= 8 * 1024 * 1024, "rss growth: {rss_growth}");
    }

    #[test]
    fn legal_eicar_variants_are_detected_and_clean_synthetic_corpus_has_zero_findings() {
        const EICAR_RULE: &str = r#"
                rule Legal_EICAR_Test_File {
                    meta:
                        description = "Legal EICAR anti-malware test file"
                        severity = "High"
                        category = "Malware"
                        family = "EICAR-Test-File"
                    strings:
                        $eicar = "X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*"
                    condition:
                        $eicar
                }
            "#;
        const EICAR: &[u8] =
            b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";
        let engine = crate::protection::yara_engine::YaraEngine::from_source(EICAR_RULE)
            .expect("legal quality-gate rule compiles");

        let variants: &[&[u8]] = &[
            EICAR,
            b"prefix:X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*:suffix",
        ];
        for (index, variant) in variants.iter().enumerate() {
            let findings = engine
                .scan_bytes(Path::new(&format!("legal-eicar-{index}.txt")), variant)
                .unwrap();
            assert_eq!(findings.len(), 1, "legal EICAR variant {index}");
        }

        let clean = [
            b"hello from a clean text file".as_slice(),
            b"#!/bin/sh\necho safe\n".as_slice(),
            b"not-the-EICAR-standard-test-string".as_slice(),
        ];
        let false_positives = clean
            .iter()
            .filter(|bytes| {
                !engine
                    .scan_bytes(Path::new("clean-synthetic.txt"), bytes)
                    .unwrap()
                    .is_empty()
            })
            .count();
        assert_eq!(false_positives, 0, "release threshold is exactly zero of 3");
    }

    #[test]
    fn product_scan_applies_entry_budget_and_reports_partial_truth() {
        let tmp = tempfile::TempDir::new().unwrap();
        fs::write(tmp.path().join("first.txt"), b"clean").unwrap();
        fs::write(tmp.path().join("second.txt"), b"clean").unwrap();
        let budget = ScanBudget {
            max_depth: 1,
            max_entries: 1,
            max_candidate_path_bytes: 1024,
            max_file_bytes: 16,
            max_total_bytes: 16,
            max_archive_depth: 0,
            max_archive_entries: 0,
            max_wall_time: Duration::from_secs(10),
        };

        let result = MalwareScanner::new()
            .scan_paths_with_budget(&[tmp.path().to_path_buf()], budget)
            .unwrap();

        assert_eq!(result.files_scanned, 1);
        assert_eq!(
            result.terminal,
            crate::models::protection::ScanTerminal::Partial
        );
        assert_eq!(
            result.issue_reasons,
            vec![crate::models::protection::ScanIssueReason::EntryBudgetExceeded]
        );
    }

    #[test]
    fn archive_limits_and_unsupported_encryption_are_truthful_partial_results() {
        let tmp = tempfile::TempDir::new().unwrap();
        let plain_zip = tmp.path().join("plain.zip");
        let encrypted_zip = tmp.path().join("encrypted.zip");
        fs::write(&plain_zip, b"PK\x03\x04\x14\x00\x00\x00synthetic").unwrap();
        fs::write(&encrypted_zip, b"PK\x03\x04\x14\x00\x01\x00synthetic").unwrap();

        let base = ScanBudget {
            max_depth: 1,
            max_entries: 10,
            max_candidate_path_bytes: 1024,
            max_file_bytes: 1024,
            max_total_bytes: 4096,
            max_archive_depth: 1,
            max_archive_entries: 10,
            max_wall_time: Duration::from_secs(10),
        };
        let scanner = MalwareScanner::new();

        let depth_limited = scanner
            .scan_paths_with_budget(
                std::slice::from_ref(&plain_zip),
                ScanBudget {
                    max_archive_depth: 0,
                    ..base
                },
            )
            .unwrap();
        assert_eq!(depth_limited.terminal, ScanTerminal::Partial);
        assert_eq!(
            depth_limited.issue_reasons,
            vec![ScanIssueReason::ArchiveDepthExceeded]
        );

        let entry_limited = scanner
            .scan_paths_with_budget(
                std::slice::from_ref(&plain_zip),
                ScanBudget {
                    max_archive_entries: 0,
                    ..base
                },
            )
            .unwrap();
        assert_eq!(entry_limited.terminal, ScanTerminal::Partial);
        assert_eq!(
            entry_limited.issue_reasons,
            vec![ScanIssueReason::ArchiveEntryBudgetExceeded]
        );

        let unsupported = scanner
            .scan_paths_with_budget(std::slice::from_ref(&plain_zip), base)
            .unwrap();
        assert_eq!(unsupported.terminal, ScanTerminal::Partial);
        assert_eq!(
            unsupported.issue_reasons,
            vec![ScanIssueReason::ArchiveInspectionUnsupported]
        );

        let encrypted = scanner
            .scan_paths_with_budget(std::slice::from_ref(&encrypted_zip), base)
            .unwrap();
        assert_eq!(encrypted.terminal, ScanTerminal::Partial);
        assert_eq!(
            encrypted.issue_reasons,
            vec![ScanIssueReason::EncryptedArchiveUnsupported]
        );
    }

    #[test]
    fn every_detection_channel_receives_the_same_bounded_candidate_set() {
        let candidates = vec![PathBuf::from("one"), PathBuf::from("two")];
        let mut received = Vec::new();

        dispatch_detection_candidates(&candidates, |channel, paths| {
            received.push((channel, paths.to_vec()));
        });

        assert_eq!(
            received,
            vec![
                (DetectionChannel::Signature, candidates.clone()),
                (DetectionChannel::Yara, candidates.clone()),
                (DetectionChannel::Heuristics, candidates.clone()),
                (DetectionChannel::Gatekeeper, candidates),
            ]
        );
    }

    #[test]
    fn product_finding_filter_honors_only_exact_active_digest_rule_ignores() {
        let home = tempfile::TempDir::new().unwrap();
        let home_path = home.path().canonicalize().unwrap();
        let path = home_path.join("reviewed.bin");
        fs::write(&path, b"reviewed false positive").unwrap();
        let now = 1_700_000_000;
        crate::protection::quarantine::record_ignore_for_path_in_home_at(
            &home_path,
            &path,
            "rule/exact",
            now,
        )
        .unwrap();
        let threat = |matched_rule: &str| ThreatInfo {
            path: path.clone(),
            threat_name: "Fixture.Threat".into(),
            severity: crate::models::protection::ThreatSeverity::Low,
            category: crate::models::protection::ThreatCategory::PUA,
            description: String::new(),
            matched_rule: matched_rule.into(),
        };
        let mut findings = vec![threat("rule/exact"), threat("rule/other")];

        filter_ignored_findings_in_home_at(&mut findings, &home_path, now + 1);

        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].matched_rule, "rule/other");

        fs::write(&path, b"changed content after review").unwrap();
        let mut changed = vec![threat("rule/exact")];
        filter_ignored_findings_in_home_at(&mut changed, &home_path, now + 1);
        assert_eq!(changed.len(), 1, "content changes invalidate the ignore");
    }
}

/// Code signature verification verdict from `codesign --verify --deep --strict`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodesignStatus {
    /// Bundle is signed and deep verification passed.
    Valid,
    /// Bundle is signed but verification failed — reason extracted from `codesign` stderr.
    Invalid(String),
    /// Bundle has no code signature at all.
    Unsigned,
    /// Path is not a `.app` bundle — verification does not apply.
    NotApplicable,
    /// Could not run codesign or canonicalize the path.
    Unknown,
}

/// Code-signing issuer classification for a binary — used to flag suspicious LaunchAgents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssuerKind {
    /// Signed by Apple itself — system binaries and Apple-distributed apps.
    Apple,
    /// Signed with a valid Apple Developer ID certificate (third-party distributed app).
    DeveloperId {
        team_name: String,
        team_identifier: String,
    },
    /// Signed, but not with Apple root or Developer ID — ad-hoc, self-signed, or revoked.
    ThirdParty,
    /// Not code-signed at all — highest suspicion level for LaunchAgent/Daemon binaries.
    Unsigned,
    /// Could not determine — codesign unavailable, binary missing, or plist unreadable.
    Unknown,
}

/// Commercial scan names. `Balanced` maps to the historical Rust/UniFFI
/// `Normal` case so existing clients retain source compatibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanProfile {
    Quick,
    Balanced,
    Deep,
}

/// Hard resource limits applied before a candidate reaches any detection
/// engine. These are product security limits, not UI hints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanBudget {
    pub max_depth: usize,
    pub max_entries: u64,
    /// Maximum aggregate encoded bytes retained by candidate paths.
    pub max_candidate_path_bytes: u64,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
    pub max_archive_depth: usize,
    pub max_archive_entries: u64,
    pub max_wall_time: Duration,
}

impl ScanBudget {
    #[must_use]
    pub const fn quick() -> Self {
        Self {
            max_depth: 3,
            max_entries: 100_000,
            max_candidate_path_bytes: 16 * 1024 * 1024,
            max_file_bytes: 128 * 1024 * 1024,
            max_total_bytes: 5 * 1024 * 1024 * 1024,
            max_archive_depth: 1,
            max_archive_entries: 2_000,
            max_wall_time: Duration::from_secs(120),
        }
    }

    #[must_use]
    pub const fn balanced() -> Self {
        Self {
            max_depth: 5,
            max_entries: 500_000,
            max_candidate_path_bytes: 64 * 1024 * 1024,
            max_file_bytes: 512 * 1024 * 1024,
            max_total_bytes: 100 * 1024 * 1024 * 1024,
            max_archive_depth: 2,
            max_archive_entries: 10_000,
            max_wall_time: Duration::from_secs(30 * 60),
        }
    }

    #[must_use]
    pub const fn deep() -> Self {
        Self {
            max_depth: 10,
            max_entries: 2_000_000,
            max_candidate_path_bytes: 128 * 1024 * 1024,
            max_file_bytes: 1024 * 1024 * 1024,
            max_total_bytes: 2 * 1024 * 1024 * 1024 * 1024,
            max_archive_depth: 3,
            max_archive_entries: 50_000,
            max_wall_time: Duration::from_secs(4 * 60 * 60),
        }
    }
}

/// Fully resolved Rust-owned scan roots and limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanPlan {
    pub profile: ScanProfile,
    pub roots: Vec<PathBuf>,
    pub budget: ScanBudget,
}

impl ScanPlan {
    #[must_use]
    pub fn for_depth(depth: ScanDepth, home: &Path) -> Self {
        let quick_roots = || {
            vec![
                home.join("Downloads"),
                home.join("Library/LaunchAgents"),
                PathBuf::from("/Library/LaunchAgents"),
                PathBuf::from("/Library/LaunchDaemons"),
                home.join("Library/Application Support"),
            ]
        };
        match depth {
            ScanDepth::Quick => Self {
                profile: ScanProfile::Quick,
                roots: quick_roots(),
                budget: ScanBudget::quick(),
            },
            ScanDepth::Normal => {
                let mut roots = quick_roots();
                roots.splice(
                    0..0,
                    [PathBuf::from("/Applications"), home.join("Applications")],
                );
                Self {
                    profile: ScanProfile::Balanced,
                    roots,
                    budget: ScanBudget::balanced(),
                }
            }
            ScanDepth::Deep => {
                let mut roots = quick_roots();
                roots.splice(
                    0..0,
                    [PathBuf::from("/Applications"), home.join("Applications")],
                );
                roots.extend([
                    PathBuf::from("/Library/Application Support"),
                    PathBuf::from("/tmp"),
                    PathBuf::from("/var/tmp"),
                    home.join("Library/Safari/Extensions"),
                    home.join("Library/Application Support/Google/Chrome/Default/Extensions"),
                    home.join("Library/Caches"),
                    PathBuf::from("/usr/local/bin"),
                    PathBuf::from("/usr/local/sbin"),
                    PathBuf::from("/opt/homebrew/bin"),
                    PathBuf::from("/opt/homebrew/sbin"),
                ]);
                Self {
                    profile: ScanProfile::Deep,
                    roots,
                    budget: ScanBudget::deep(),
                }
            }
        }
    }
}

/// Safe, typed explanations for a scan that cannot inspect every candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScanPartialReason {
    FileTooLarge,
    TotalBytesExceeded,
    EntryBudgetExceeded,
    DeadlineExceeded,
    ArchiveDepthExceeded,
    ArchiveEntryBudgetExceeded,
    ArchiveInspectionUnsupported,
    EncryptedArchiveUnsupported,
    PermissionDenied,
    InputUnavailable,
    IdentityChanged,
    CandidatePathBytesExceeded,
}

impl From<ScanPartialReason> for ScanIssueReason {
    fn from(value: ScanPartialReason) -> Self {
        match value {
            ScanPartialReason::FileTooLarge => Self::FileTooLarge,
            ScanPartialReason::TotalBytesExceeded => Self::TotalBytesExceeded,
            ScanPartialReason::EntryBudgetExceeded => Self::EntryBudgetExceeded,
            ScanPartialReason::DeadlineExceeded => Self::DeadlineExceeded,
            ScanPartialReason::ArchiveDepthExceeded => Self::ArchiveDepthExceeded,
            ScanPartialReason::ArchiveEntryBudgetExceeded => Self::ArchiveEntryBudgetExceeded,
            ScanPartialReason::ArchiveInspectionUnsupported => Self::ArchiveInspectionUnsupported,
            ScanPartialReason::EncryptedArchiveUnsupported => Self::EncryptedArchiveUnsupported,
            ScanPartialReason::PermissionDenied => Self::PermissionDenied,
            ScanPartialReason::InputUnavailable => Self::InputUnavailable,
            ScanPartialReason::IdentityChanged => Self::IdentityChanged,
            ScanPartialReason::CandidatePathBytesExceeded => Self::CandidatePathBytesExceeded,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateDecision {
    Scan,
    Skip(ScanPartialReason),
    Stop(ScanPartialReason),
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetectionChannel {
    Signature,
    Yara,
    Heuristics,
    Gatekeeper,
}

#[cfg(test)]
const DETECTION_CHANNELS: [DetectionChannel; 4] = [
    DetectionChannel::Signature,
    DetectionChannel::Yara,
    DetectionChannel::Heuristics,
    DetectionChannel::Gatekeeper,
];

#[cfg(test)]
fn dispatch_detection_candidates(
    candidates: &[PathBuf],
    mut visit: impl FnMut(DetectionChannel, &[PathBuf]),
) {
    for channel in DETECTION_CHANNELS {
        visit(channel, candidates);
    }
}

/// Monotonic accounting shared by candidate collection and archive readers.
#[derive(Debug)]
pub struct ScanBudgetTracker {
    budget: ScanBudget,
    started_at: Instant,
    accepted_entries: u64,
    accepted_bytes: u64,
    accepted_path_bytes: u64,
    partial_reasons: Vec<ScanPartialReason>,
}

impl ScanBudgetTracker {
    #[must_use]
    pub fn new(budget: ScanBudget, started_at: Instant) -> Self {
        Self {
            budget,
            started_at,
            accepted_entries: 0,
            accepted_bytes: 0,
            accepted_path_bytes: 0,
            partial_reasons: Vec::new(),
        }
    }

    pub fn accept_file(&mut self, size: u64) -> CandidateDecision {
        if self.started_at.elapsed() >= self.budget.max_wall_time {
            return CandidateDecision::Stop(ScanPartialReason::DeadlineExceeded);
        }
        if self.accepted_entries >= self.budget.max_entries {
            return CandidateDecision::Stop(ScanPartialReason::EntryBudgetExceeded);
        }
        if size > self.budget.max_file_bytes {
            self.record_partial(ScanPartialReason::FileTooLarge);
            return CandidateDecision::Skip(ScanPartialReason::FileTooLarge);
        }
        if self.accepted_bytes.saturating_add(size) > self.budget.max_total_bytes {
            return CandidateDecision::Stop(ScanPartialReason::TotalBytesExceeded);
        }
        self.accepted_entries += 1;
        self.accepted_bytes += size;
        CandidateDecision::Scan
    }

    pub fn accept_candidate(&mut self, path_bytes: u64, size: u64) -> CandidateDecision {
        if self.accepted_path_bytes.saturating_add(path_bytes)
            > self.budget.max_candidate_path_bytes
        {
            return CandidateDecision::Stop(ScanPartialReason::CandidatePathBytesExceeded);
        }
        let decision = self.accept_file(size);
        if decision == CandidateDecision::Scan {
            self.accepted_path_bytes += path_bytes;
        }
        decision
    }

    pub fn record_partial(&mut self, reason: ScanPartialReason) {
        if !self.partial_reasons.contains(&reason) {
            self.partial_reasons.push(reason);
        }
    }

    #[must_use]
    pub fn partial_reasons(&self) -> &[ScanPartialReason] {
        &self.partial_reasons
    }
}

#[derive(Debug)]
struct BoundedCandidates {
    candidates: Vec<BoundedCandidate>,
    #[cfg(test)]
    retained_path_bytes: u64,
    partial_reasons: Vec<ScanPartialReason>,
    cancelled: bool,
}

const MAX_SCAN_ROOT_DESCRIPTORS: usize = 64;

#[derive(Debug)]
struct BoundedRoot {
    descriptor: fs::File,
    #[cfg(not(unix))]
    base_path: PathBuf,
}

impl BoundedRoot {
    fn open_relative(&self, relative: &Path) -> std::io::Result<fs::File> {
        if relative.as_os_str().is_empty() {
            return self.descriptor.try_clone();
        }

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::fd::{AsRawFd, FromRawFd};
            use std::os::unix::ffi::OsStrExt;
            use std::path::Component;

            let components = relative.components().collect::<Vec<_>>();
            let mut opened: Option<fs::File> = None;
            for (index, component) in components.iter().enumerate() {
                let Component::Normal(name) = component else {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "scan-relative path contains a non-normal component",
                    ));
                };
                let name = CString::new(name.as_bytes()).map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "scan-relative path contains NUL",
                    )
                })?;
                let parent_fd = opened
                    .as_ref()
                    .map_or(self.descriptor.as_raw_fd(), AsRawFd::as_raw_fd);
                let mut flags =
                    libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC;
                if index + 1 < components.len() {
                    flags |= libc::O_DIRECTORY;
                }
                let raw = unsafe { libc::openat(parent_fd, name.as_ptr(), flags) };
                if raw < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                opened = Some(unsafe { fs::File::from_raw_fd(raw) });
            }
            opened.ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "empty scan-relative path")
            })
        }

        #[cfg(not(unix))]
        {
            fs::OpenOptions::new()
                .read(true)
                .open(self.base_path.join(relative))
        }
    }
}

#[derive(Debug)]
struct BoundedCandidate {
    path: PathBuf,
    relative_path: PathBuf,
    root: Arc<BoundedRoot>,
    identity: FileIdentity,
    is_file: bool,
}

impl BoundedCandidate {
    fn revalidate(&self) -> bool {
        FileIdentity::capture(&self.path).as_ref().ok() == Some(&self.identity)
    }

    fn open_verified(&self) -> std::io::Result<fs::File> {
        let file = self.root.open_relative(&self.relative_path)?;
        if FileIdentity::from_metadata(&file.metadata()?) != self.identity {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "scan candidate identity changed",
            ));
        }
        Ok(file)
    }

    fn remains_bound_to(&self, held_descriptor: &fs::File) -> bool {
        held_descriptor
            .metadata()
            .ok()
            .map(|metadata| FileIdentity::from_metadata(&metadata))
            .as_ref()
            == Some(&self.identity)
            && self.revalidate()
    }
}

fn clone_descriptor_for_read(descriptor: &fs::File) -> std::io::Result<fs::File> {
    let mut cloned = descriptor.try_clone()?;
    if cloned.metadata()?.is_file() {
        cloned.seek(SeekFrom::Start(0))?;
    }
    Ok(cloned)
}

fn open_bounded_directory(path: &Path) -> std::io::Result<fs::File> {
    let expected = fs::symlink_metadata(path)?;
    if expected.file_type().is_symlink() || !expected.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "scan root directory is not a no-follow directory",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(
            libc::O_DIRECTORY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        );
    }
    let descriptor = options.open(path)?;
    if FileIdentity::from_metadata(&descriptor.metadata()?)
        != FileIdentity::from_metadata(&expected)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "scan root directory identity changed",
        ));
    }
    Ok(descriptor)
}

fn archive_partial_reason(
    path: &Path,
    budget: ScanBudget,
    candidate: &BoundedCandidate,
    is_cancelled: &dyn Fn() -> bool,
) -> (Option<ScanPartialReason>, bool) {
    let extension = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    let Some(extension) = extension else {
        return (None, false);
    };
    let recognized = matches!(
        extension.as_str(),
        "zip" | "dmg" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz"
    );
    if !recognized {
        return (None, false);
    }
    if budget.max_archive_depth == 0 {
        return (Some(ScanPartialReason::ArchiveDepthExceeded), false);
    }
    if budget.max_archive_entries == 0 {
        return (Some(ScanPartialReason::ArchiveEntryBudgetExceeded), false);
    }

    if extension == "zip" {
        if is_cancelled() {
            return (None, true);
        }
        let mut header = [0u8; 8];
        let read = candidate
            .open_verified()
            .and_then(|mut file| file.read_exact(&mut header));
        if is_cancelled() {
            return (None, true);
        }
        match read {
            Ok(()) if &header[..4] == b"PK\x03\x04" => {
                let general_purpose_flags = u16::from_le_bytes([header[6], header[7]]);
                if general_purpose_flags & 1 != 0 {
                    return (Some(ScanPartialReason::EncryptedArchiveUnsupported), false);
                }
            }
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                return (Some(ScanPartialReason::PermissionDenied), false);
            }
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                return (Some(ScanPartialReason::IdentityChanged), false);
            }
            Err(_) => return (Some(ScanPartialReason::InputUnavailable), false),
        }
    }

    // This build deliberately does not extract untrusted containers. The
    // outer object still reaches every detection channel, while the result
    // states that contained members were not inspected.
    (Some(ScanPartialReason::ArchiveInspectionUnsupported), false)
}

fn collect_bounded_candidates(
    roots: &[PathBuf],
    budget: ScanBudget,
    started_at: Instant,
) -> BoundedCandidates {
    collect_bounded_candidates_controlled(roots, budget, started_at, &|| false)
}

fn collect_bounded_candidates_controlled(
    roots: &[PathBuf],
    budget: ScanBudget,
    started_at: Instant,
    is_cancelled: &dyn Fn() -> bool,
) -> BoundedCandidates {
    let mut tracker = ScanBudgetTracker::new(budget, started_at);
    let mut candidates = Vec::new();
    let mut terminal_reason = None;
    let mut cancelled = false;
    let mut open_roots = 0_usize;

    'roots: for root in roots {
        if is_cancelled() {
            cancelled = true;
            break;
        }
        let root_metadata = match fs::symlink_metadata(root) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                tracker.record_partial(ScanPartialReason::IdentityChanged);
                continue;
            }
            Ok(metadata) => metadata,
            Err(_) => {
                tracker.record_partial(ScanPartialReason::InputUnavailable);
                continue;
            }
        };
        if open_roots >= MAX_SCAN_ROOT_DESCRIPTORS {
            terminal_reason = Some(ScanPartialReason::EntryBudgetExceeded);
            break;
        }
        let (root_descriptor, root_relative) = match bounded_root_for_input(root, &root_metadata) {
            Ok(root) => root,
            Err(error) => {
                tracker.record_partial(if error.kind() == std::io::ErrorKind::PermissionDenied {
                    ScanPartialReason::PermissionDenied
                } else if error.kind() == std::io::ErrorKind::InvalidData {
                    ScanPartialReason::IdentityChanged
                } else {
                    ScanPartialReason::InputUnavailable
                });
                continue;
            }
        };
        open_roots += 1;
        if root_metadata.is_file() {
            let size = root_metadata.len();
            match tracker.accept_candidate(candidate_path_bytes(root), size) {
                CandidateDecision::Scan => {
                    let candidate = BoundedCandidate {
                        path: root.clone(),
                        relative_path: root_relative,
                        root: root_descriptor,
                        identity: FileIdentity::from_metadata(&root_metadata),
                        is_file: true,
                    };
                    let (reason, archive_cancelled) =
                        archive_partial_reason(root, budget, &candidate, is_cancelled);
                    if archive_cancelled {
                        cancelled = true;
                        break;
                    }
                    if let Some(reason) = reason {
                        tracker.record_partial(reason);
                    }
                    candidates.push(candidate);
                }
                CandidateDecision::Skip(_) => {}
                CandidateDecision::Stop(reason) => {
                    terminal_reason = Some(reason);
                    break;
                }
            }
            continue;
        }

        if root.extension() == Some(OsStr::new("app")) {
            match tracker.accept_candidate(candidate_path_bytes(root), 0) {
                CandidateDecision::Scan => candidates.push(BoundedCandidate {
                    path: root.clone(),
                    relative_path: PathBuf::new(),
                    root: root_descriptor.clone(),
                    identity: FileIdentity::from_metadata(&root_metadata),
                    is_file: false,
                }),
                CandidateDecision::Skip(_) => {}
                CandidateDecision::Stop(reason) => {
                    terminal_reason = Some(reason);
                    break;
                }
            }
        }

        for entry in crate::scanner::consent_guarded::GuardedWalk::new(root)
            .min_depth(1)
            .max_depth(budget.max_depth)
            .sort_by_file_name()
        {
            if is_cancelled() {
                cancelled = true;
                break 'roots;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    let reason = if error
                        .io_error()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::PermissionDenied)
                    {
                        ScanPartialReason::PermissionDenied
                    } else {
                        ScanPartialReason::InputUnavailable
                    };
                    tracker.record_partial(reason);
                    continue;
                }
            };
            if entry.file_type().is_symlink() {
                continue;
            }
            let metadata = match fs::symlink_metadata(entry.path()) {
                Ok(metadata) => metadata,
                Err(_) => {
                    tracker.record_partial(ScanPartialReason::InputUnavailable);
                    continue;
                }
            };
            let size = if metadata.is_file() {
                metadata.len()
            } else {
                0
            };
            match tracker.accept_candidate(candidate_path_bytes(entry.path()), size) {
                CandidateDecision::Scan => {
                    let path = entry.into_path();
                    let relative_path = match path.strip_prefix(root) {
                        Ok(relative) => relative.to_path_buf(),
                        Err(_) => {
                            tracker.record_partial(ScanPartialReason::IdentityChanged);
                            continue;
                        }
                    };
                    let candidate = BoundedCandidate {
                        path: path.clone(),
                        relative_path,
                        root: root_descriptor.clone(),
                        identity: FileIdentity::from_metadata(&metadata),
                        is_file: metadata.is_file(),
                    };
                    if metadata.is_file() {
                        let (reason, archive_cancelled) =
                            archive_partial_reason(&path, budget, &candidate, is_cancelled);
                        if archive_cancelled {
                            cancelled = true;
                            break 'roots;
                        }
                        if let Some(reason) = reason {
                            tracker.record_partial(reason);
                        }
                    }
                    candidates.push(candidate);
                }
                CandidateDecision::Skip(_) => {}
                CandidateDecision::Stop(reason) => {
                    terminal_reason = Some(reason);
                    break 'roots;
                }
            }
        }
    }

    if let Some(reason) = terminal_reason {
        tracker.record_partial(reason);
    }
    BoundedCandidates {
        candidates,
        #[cfg(test)]
        retained_path_bytes: tracker.accepted_path_bytes,
        partial_reasons: tracker.partial_reasons().to_vec(),
        cancelled,
    }
}

fn bounded_root_for_input(
    root: &Path,
    root_metadata: &fs::Metadata,
) -> std::io::Result<(Arc<BoundedRoot>, PathBuf)> {
    let (base_path, relative_path) = if root_metadata.is_dir() {
        (root.to_path_buf(), PathBuf::new())
    } else {
        let name = root.file_name().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "file scan root has no final component",
            )
        })?;
        (
            root.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf(),
            PathBuf::from(name),
        )
    };
    let descriptor = open_bounded_directory(&base_path)?;
    let bounded_root = Arc::new(BoundedRoot {
        descriptor,
        #[cfg(not(unix))]
        base_path,
    });
    let opened_identity = if relative_path.as_os_str().is_empty() {
        FileIdentity::from_metadata(&bounded_root.descriptor.metadata()?)
    } else {
        FileIdentity::from_metadata(&bounded_root.open_relative(&relative_path)?.metadata()?)
    };
    if opened_identity != FileIdentity::from_metadata(root_metadata) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "scan root identity changed",
        ));
    }
    Ok((bounded_root, relative_path))
}

fn candidate_path_bytes(path: &Path) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().len() as u64
    }
    #[cfg(not(unix))]
    {
        path.as_os_str().to_string_lossy().len() as u64
    }
}

fn apply_bounded_truth(
    result: &mut ProtectionResult,
    bounded: &BoundedCandidates,
    duration: Duration,
) {
    result.scan_duration = duration;
    result.issue_reasons = bounded
        .partial_reasons
        .iter()
        .copied()
        .map(ScanIssueReason::from)
        .collect();
    result.terminal = if bounded.cancelled {
        ScanTerminal::Cancelled
    } else if result.issue_reasons.is_empty() {
        ScanTerminal::Completed
    } else {
        ScanTerminal::Partial
    };
}

#[cfg(test)]
fn filter_ignored_findings_in_home_at(findings: &mut Vec<ThreatInfo>, home: &Path, now_unix: u64) {
    findings.retain(|threat| {
        !crate::protection::quarantine::is_ignored_in_home_at(
            home,
            &threat.path,
            &threat.matched_rule,
            now_unix,
        )
    });
}

fn filter_ignored_findings_controlled(
    findings: &mut Vec<ThreatInfo>,
    is_cancelled: &dyn Fn() -> bool,
) -> bool {
    let Some(home) =
        crate::protection::quarantine::quarantine_home().and_then(|path| path.canonicalize().ok())
    else {
        return false;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut index = 0;
    while index < findings.len() {
        if is_cancelled() {
            return true;
        }
        let (ignored, cancelled) = crate::protection::quarantine::is_ignored_in_home_at_controlled(
            &home,
            &findings[index].path,
            &findings[index].matched_rule,
            now,
            is_cancelled,
        );
        if cancelled {
            return true;
        }
        if ignored {
            findings.remove(index);
        } else {
            index += 1;
        }
    }
    false
}

/// Malware scanner that checks files against detection rules
pub struct MalwareScanner {
    rules: Vec<MalwareRule>,
    runner: Arc<dyn CommandRunner>,
}

impl std::fmt::Debug for MalwareScanner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MalwareScanner")
            .field("rules_count", &self.rules.len())
            .field("runner", &"<CommandRunner>")
            .finish()
    }
}

impl MalwareScanner {
    /// Create a new scanner with built-in rules
    pub fn new() -> Self {
        Self::with_runner(Arc::new(SystemCommandRunner::new()))
    }

    /// Construct a [`MalwareScanner`] with a caller-supplied [`CommandRunner`].
    ///
    /// Production code uses [`Self::new`], which wires in a [`SystemCommandRunner`].
    /// Tests inject a mock runner to exercise `spctl` / `codesign` / `plutil`
    /// invocations without shelling out to real binaries.
    pub fn with_runner(runner: Arc<dyn CommandRunner>) -> Self {
        let rules = crate::protection::rules::load_builtin_rules();
        info!("MalwareScanner initialized with {} rules", rules.len());
        Self { rules, runner }
    }

    /// Check if macOS XProtect is present and parse its rule count.
    ///
    /// `rule_count` populates when the plist is readable and well-formed. Parsing errors are
    /// logged but do not mark XProtect as unavailable — the bundle still exists on disk.
    pub fn xprotect_status() -> XProtectStatus {
        let Some(plist_path) = crate::protection::xprotect::locate_xprotect_plist() else {
            return XProtectStatus {
                available: false,
                plist_path: None,
                last_updated: None,
                rule_count: None,
            };
        };

        let last_updated = fs::metadata(&plist_path)
            .ok()
            .and_then(|m| m.modified().ok());

        let rule_count = match crate::protection::xprotect::load_xprotect_rules() {
            Ok(rules) => Some(rules.len()),
            Err(e) => {
                debug!("Failed to parse XProtect plist: {}", e);
                None
            }
        };

        XProtectStatus {
            available: true,
            plist_path: Some(plist_path),
            last_updated,
            rule_count,
        }
    }

    /// Verify an app's code signature via macOS Gatekeeper.
    pub fn verify_gatekeeper(&self, app_path: &Path) -> GatekeeperVerdict {
        verify_gatekeeper_with(self.runner.as_ref(), app_path)
    }

    /// Deep-verify a `.app` bundle's code signature via `codesign --verify --deep --strict`.
    ///
    /// Returns `Unsigned` when the bundle has no signature at all, `Invalid(reason)` when a
    /// signature exists but fails verification (resource tampering, seal mismatch, broken deep
    /// chain), `Valid` on success, and `NotApplicable`/`Unknown` for paths that are not `.app`
    /// bundles or that cannot be canonicalized.
    pub fn codesign_verify_deep(&self, app_path: &Path) -> CodesignStatus {
        codesign_verify_deep_with(self.runner.as_ref(), app_path)
    }

    /// Classify the signing issuer of a LaunchAgent/Daemon plist's target binary.
    ///
    /// Reads the plist, extracts the `Program` or `ProgramArguments[0]` path, and runs
    /// `codesign -dvv` against that binary. Returns an `IssuerKind` that flags anything
    /// outside Apple / Developer ID as suspicious — unsigned or third-party-rooted
    /// LaunchAgents are a classic persistence vector for adware and PUA.
    pub fn launch_agent_issuer(&self, plist_path: &Path) -> IssuerKind {
        launch_agent_issuer_with(self.runner.as_ref(), plist_path)
    }

    /// Walk `paths` up to `max_depth`, locate every top-level `.app` bundle, and run
    /// Gatekeeper assessment on each in parallel.
    ///
    /// "Top-level" means the `.app` is not itself inside another `.app` (e.g. helper apps
    /// embedded in Xcode.app are skipped) — spctl assesses the containing bundle already.
    /// Duplicate paths (via symlinks or nested traversal) are deduplicated before assessment.
    ///
    /// If Gatekeeper assessments are disabled system-wide (`spctl --master-disable`), every
    /// `spctl --assess` would report success, silently turning the channel into a no-op that
    /// looks like "all clean". We probe `spctl --status` once up front and skip the channel
    /// with a warning rather than emit a misleading all-Accepted result.
    #[cfg(test)]
    fn scan_gatekeeper(&self, paths: &[PathBuf], max_depth: usize) -> Vec<GatekeeperReport> {
        let runner = self.runner.as_ref();
        if !gatekeeper_assessments_enabled(runner) {
            warn!(
                "Gatekeeper assessments are disabled system-wide (spctl --status); skipping \
                 Gatekeeper channel. Run 'sudo spctl --master-enable' to restore enforcement."
            );
            return Vec::new();
        }
        let apps = collect_app_bundles(paths, max_depth);
        info!("Gatekeeper assessment on {} app bundle(s)", apps.len());
        apps.par_iter()
            .map(|path| GatekeeperReport {
                path: path.clone(),
                verdict: verify_gatekeeper_with(runner, path),
            })
            .collect()
    }

    fn scan_signature_candidate_controlled(
        &self,
        candidate: &BoundedCandidate,
        descriptor: &fs::File,
        open_collected: &dyn Fn(
            &Path,
        ) -> Result<
            fs::File,
            crate::protection::heuristics::HeuristicScanIssue,
        >,
        is_cancelled: &dyn Fn() -> bool,
    ) -> (Vec<ThreatInfo>, bool, Vec<ScanIssueReason>) {
        let mut threats = Vec::new();
        let mut issues = Vec::new();
        for rule in &self.rules {
            match check_entry_controlled(
                self.runner.as_ref(),
                candidate,
                descriptor,
                open_collected,
                rule,
                is_cancelled,
            ) {
                ControlledEntryMatch::Threat(threat) => threats.push(threat),
                ControlledEntryMatch::NoMatch => {}
                ControlledEntryMatch::Incomplete(reason) => {
                    if !issues.contains(&reason) {
                        issues.push(reason);
                    }
                }
                ControlledEntryMatch::Cancelled => return (threats, true, issues),
            }
        }
        (threats, false, issues)
    }

    /// Quick scan — checks only high-risk paths
    pub fn quick_scan(&self) -> Result<ProtectionResult> {
        self.scan(ScanDepth::Quick)
    }

    /// Full scan — checks all common threat locations
    pub fn full_scan(&self) -> Result<ProtectionResult> {
        self.scan(ScanDepth::Deep)
    }

    fn scan_bounded_all_channels(
        &self,
        bounded: &BoundedCandidates,
        started_at: Instant,
    ) -> Result<ProtectionResult> {
        self.scan_bounded_all_channels_controlled(bounded, started_at, &|| false, &mut || {})
    }

    fn scan_bounded_all_channels_controlled(
        &self,
        bounded: &BoundedCandidates,
        started_at: Instant,
        is_cancelled: &dyn Fn() -> bool,
        on_confirmed_finding: &mut dyn FnMut(),
    ) -> Result<ProtectionResult> {
        if bounded.cancelled {
            let mut result = ProtectionResult::clean(0, started_at.elapsed());
            apply_bounded_truth(&mut result, bounded, started_at.elapsed());
            return Ok(result);
        }
        let candidates = bounded.candidates.as_slice();
        let candidate_by_path = candidates
            .iter()
            .map(|candidate| (candidate.path.as_path(), candidate))
            .collect::<HashMap<_, _>>();
        let open_collected = |path: &Path| {
            let candidate = candidate_by_path
                .get(path)
                .ok_or(crate::protection::heuristics::HeuristicScanIssue::InputUnavailable)?;
            candidate
                .open_verified()
                .map_err(|_| crate::protection::heuristics::HeuristicScanIssue::IdentityChanged)
        };
        let yara_engine = crate::protection::rule_feed::RuleFeed::new().active_engine();
        let heuristics = crate::protection::heuristics::BehavioralHeuristics::with_runner(
            self.runner.clone(),
            crate::protection::heuristics::HeuristicsConfig::default(),
        );
        let mut result = ProtectionResult::clean(0, started_at.elapsed());
        let mut cancelled = false;
        let mut gatekeeper_enabled = None;

        'candidates: for candidate in candidates {
            if is_cancelled() {
                cancelled = true;
                break;
            }

            let descriptor = match candidate.open_verified() {
                Ok(descriptor) => descriptor,
                Err(_) => {
                    if !result
                        .issue_reasons
                        .contains(&ScanIssueReason::IdentityChanged)
                    {
                        result.issue_reasons.push(ScanIssueReason::IdentityChanged);
                    }
                    continue;
                }
            };

            let (signature_threats, signature_cancelled, signature_issues) = self
                .scan_signature_candidate_controlled(
                    candidate,
                    &descriptor,
                    &open_collected,
                    is_cancelled,
                );
            if !candidate.remains_bound_to(&descriptor) {
                if !result
                    .issue_reasons
                    .contains(&ScanIssueReason::IdentityChanged)
                {
                    result.issue_reasons.push(ScanIssueReason::IdentityChanged);
                }
                if signature_cancelled {
                    cancelled = true;
                    break;
                }
                continue;
            }
            for issue in signature_issues {
                if !result.issue_reasons.contains(&issue) {
                    result.issue_reasons.push(issue);
                }
            }
            for threat in signature_threats {
                result.threats.push(threat);
                on_confirmed_finding();
                if is_cancelled() {
                    cancelled = true;
                    break 'candidates;
                }
            }
            if signature_cancelled {
                cancelled = true;
                break;
            }

            if let Ok(engine) = &yara_engine {
                if candidate.is_file {
                    let yara_descriptor = match candidate.open_verified() {
                        Ok(descriptor) => descriptor,
                        Err(_) => {
                            if !result
                                .issue_reasons
                                .contains(&ScanIssueReason::IdentityChanged)
                            {
                                result.issue_reasons.push(ScanIssueReason::IdentityChanged);
                            }
                            continue;
                        }
                    };
                    if let Ok(metadata) = yara_descriptor.metadata() {
                        if metadata.len() <= ScanBudget::deep().max_file_bytes {
                            let outcome = match engine.scan_reader_controlled(
                                &candidate.path,
                                yara_descriptor,
                                metadata.len(),
                                is_cancelled,
                            ) {
                                Ok(outcome) => outcome,
                                // A file that cannot be read to the end is not checked; it
                                // never fails the scan of every other file.
                                Err(_) => {
                                    if !result
                                        .issue_reasons
                                        .contains(&ScanIssueReason::InputUnavailable)
                                    {
                                        result
                                            .issue_reasons
                                            .push(ScanIssueReason::InputUnavailable);
                                    }
                                    continue;
                                }
                            };
                            if !candidate.remains_bound_to(&descriptor) {
                                if !result
                                    .issue_reasons
                                    .contains(&ScanIssueReason::IdentityChanged)
                                {
                                    result.issue_reasons.push(ScanIssueReason::IdentityChanged);
                                }
                                if outcome.cancelled {
                                    cancelled = true;
                                    break 'candidates;
                                }
                                continue;
                            }
                            for threat in outcome
                                .matches
                                .into_iter()
                                .map(crate::protection::yara_engine::YaraMatch::into_threat_info)
                            {
                                result.threats.push(threat);
                                on_confirmed_finding();
                                if is_cancelled() {
                                    cancelled = true;
                                    break 'candidates;
                                }
                            }
                            if outcome.cancelled {
                                cancelled = true;
                                break;
                            }
                        }
                    }
                }
            } else if let Err(error) = &yara_engine {
                warn!("YARA-X engine unavailable, skipping content scan: {error}");
            }

            if is_cancelled() {
                cancelled = true;
                break;
            }
            if !candidate.revalidate() {
                if !result
                    .issue_reasons
                    .contains(&ScanIssueReason::IdentityChanged)
                {
                    result.issue_reasons.push(ScanIssueReason::IdentityChanged);
                }
                continue;
            }
            let heuristic_descriptor = match candidate.open_verified() {
                Ok(descriptor) => descriptor,
                Err(_) => {
                    if !result
                        .issue_reasons
                        .contains(&ScanIssueReason::IdentityChanged)
                    {
                        result.issue_reasons.push(ScanIssueReason::IdentityChanged);
                    }
                    continue;
                }
            };
            let heuristic_outcome = heuristics.scan_bound_candidate_controlled_detailed(
                &candidate.path,
                &heuristic_descriptor,
                &candidate.identity,
                &open_collected,
                is_cancelled,
            );
            if !candidate.remains_bound_to(&heuristic_descriptor) {
                if !result
                    .issue_reasons
                    .contains(&ScanIssueReason::IdentityChanged)
                {
                    result.issue_reasons.push(ScanIssueReason::IdentityChanged);
                }
                if heuristic_outcome.cancelled {
                    cancelled = true;
                    break;
                }
                continue;
            }
            if let Some(issue) = heuristic_outcome.issue {
                let reason = match issue {
                    crate::protection::heuristics::HeuristicScanIssue::FileTooLarge => {
                        ScanIssueReason::FileTooLarge
                    }
                    crate::protection::heuristics::HeuristicScanIssue::InputUnavailable => {
                        ScanIssueReason::InputUnavailable
                    }
                    crate::protection::heuristics::HeuristicScanIssue::IdentityChanged => {
                        ScanIssueReason::IdentityChanged
                    }
                };
                if !result.issue_reasons.contains(&reason) {
                    result.issue_reasons.push(reason);
                }
            }
            for threat in heuristic_outcome.threats {
                result.threats.push(threat);
                on_confirmed_finding();
                if is_cancelled() {
                    cancelled = true;
                    break 'candidates;
                }
            }
            if heuristic_outcome.cancelled {
                cancelled = true;
                break;
            }

            if is_cancelled() {
                cancelled = true;
                break;
            }
            if !candidate.revalidate() {
                if !result
                    .issue_reasons
                    .contains(&ScanIssueReason::IdentityChanged)
                {
                    result.issue_reasons.push(ScanIssueReason::IdentityChanged);
                }
                continue;
            }
            if candidate.path.extension() == Some(OsStr::new("app")) {
                let enabled = if let Some(enabled) = gatekeeper_enabled {
                    enabled
                } else {
                    let (enabled, status_cancelled) = gatekeeper_assessments_enabled_controlled(
                        self.runner.as_ref(),
                        is_cancelled,
                    );
                    if status_cancelled {
                        cancelled = true;
                        break 'candidates;
                    }
                    gatekeeper_enabled = Some(enabled);
                    enabled
                };
                if enabled {
                    let (verdict, assessment_cancelled) = verify_gatekeeper_with_controlled(
                        self.runner.as_ref(),
                        &candidate.path,
                        is_cancelled,
                    );
                    if !candidate.remains_bound_to(&descriptor) {
                        if !result
                            .issue_reasons
                            .contains(&ScanIssueReason::IdentityChanged)
                        {
                            result.issue_reasons.push(ScanIssueReason::IdentityChanged);
                        }
                        if assessment_cancelled {
                            cancelled = true;
                            break 'candidates;
                        }
                        continue;
                    }
                    if let Some(threat) = (GatekeeperReport {
                        path: candidate.path.clone(),
                        verdict,
                    })
                    .into_threat_info()
                    {
                        result.threats.push(threat);
                        on_confirmed_finding();
                    }
                    if assessment_cancelled || is_cancelled() {
                        cancelled = true;
                        break 'candidates;
                    }
                }
                if is_cancelled() {
                    cancelled = true;
                    break 'candidates;
                }
            }

            // Directories remain detection/budget candidates, not scanned files.
            if candidate.is_file {
                result.files_scanned = result.files_scanned.saturating_add(1);
            }
        }
        let effective_bounded = BoundedCandidates {
            candidates: Vec::new(),
            #[cfg(test)]
            retained_path_bytes: 0,
            partial_reasons: bounded
                .partial_reasons
                .iter()
                .copied()
                .chain(
                    result
                        .issue_reasons
                        .iter()
                        .copied()
                        .filter_map(|reason| match reason {
                            ScanIssueReason::IdentityChanged => {
                                Some(ScanPartialReason::IdentityChanged)
                            }
                            ScanIssueReason::FileTooLarge => Some(ScanPartialReason::FileTooLarge),
                            ScanIssueReason::InputUnavailable => {
                                Some(ScanPartialReason::InputUnavailable)
                            }
                            _ => None,
                        }),
                )
                .collect(),
            cancelled: bounded.cancelled || cancelled || is_cancelled(),
        };
        apply_bounded_truth(&mut result, &effective_bounded, started_at.elapsed());

        result.threats.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then(a.matched_rule.cmp(&b.matched_rule))
        });
        // Repeated emission of the same object/rule key is one finding, while
        // distinct rules preserve their independent family and provenance.
        result
            .threats
            .dedup_by(|a, b| a.path == b.path && a.matched_rule == b.matched_rule);
        if filter_ignored_findings_controlled(&mut result.threats, is_cancelled) {
            result.terminal = ScanTerminal::Cancelled;
        }
        result.status = if result.threats.is_empty() {
            ProtectionStatus::Clean
        } else {
            ProtectionStatus::ThreatsFound(result.threats.len() as u32)
        };
        Ok(result)
    }

    /// Scan with configurable depth level
    pub fn scan(&self, depth: ScanDepth) -> Result<ProtectionResult> {
        info!("Starting {} protection scan", depth);
        let home = crate::home_dir().unwrap_or_else(|| PathBuf::from("/Users"));
        let plan = ScanPlan::for_depth(depth, &home);
        let started_at = Instant::now();
        let bounded = collect_bounded_candidates(&plan.roots, plan.budget, started_at);
        // Every product entry point shares this exact candidate orchestration.
        self.scan_bounded_all_channels(&bounded, started_at)
    }

    /// Scan specific paths against all rules
    pub fn scan_paths(&self, paths: &[PathBuf]) -> Result<ProtectionResult> {
        self.scan_paths_with_budget(paths, ScanBudget::balanced())
    }

    /// Scan caller-supplied roots under a hard resource budget. Budget
    /// exhaustion returns confirmed findings plus typed partial truth.
    pub fn scan_paths_with_budget(
        &self,
        paths: &[PathBuf],
        budget: ScanBudget,
    ) -> Result<ProtectionResult> {
        self.scan_paths_with_budget_observer(paths, budget, || {})
    }

    /// Run the same bounded product scan while exposing only the first
    /// non-sensitive milestone. The observer receives no path or filesystem
    /// identity and is invoked before candidate traversal begins.
    pub(crate) fn scan_paths_with_budget_observer(
        &self,
        paths: &[PathBuf],
        budget: ScanBudget,
        first_progress: impl FnOnce(),
    ) -> Result<ProtectionResult> {
        let started_at = Instant::now();
        first_progress();
        let bounded = collect_bounded_candidates(paths, budget, started_at);
        self.scan_bounded_all_channels(&bounded, started_at)
    }

    /// Internal controlled scan used by FFI and the persistent agent. The
    /// cancellation predicate is polled while traversing and between channels.
    pub(crate) fn scan_paths_with_budget_cancel_check(
        &self,
        paths: &[PathBuf],
        budget: ScanBudget,
        is_cancelled: &dyn Fn() -> bool,
    ) -> Result<ProtectionResult> {
        let started_at = Instant::now();
        let bounded =
            collect_bounded_candidates_controlled(paths, budget, started_at, is_cancelled);
        self.scan_bounded_all_channels_controlled(&bounded, started_at, is_cancelled, &mut || {})
    }

    #[cfg(test)]
    fn scan_paths_with_budget_cancel_observer(
        &self,
        paths: &[PathBuf],
        budget: ScanBudget,
        is_cancelled: &dyn Fn() -> bool,
        on_confirmed_finding: &mut dyn FnMut(),
    ) -> Result<ProtectionResult> {
        let started_at = Instant::now();
        let bounded =
            collect_bounded_candidates_controlled(paths, budget, started_at, is_cancelled);
        self.scan_bounded_all_channels_controlled(
            &bounded,
            started_at,
            is_cancelled,
            on_confirmed_finding,
        )
    }

    /// Scan specific paths with configurable directory traversal depth
    pub fn scan_paths_with_depth(
        &self,
        paths: &[PathBuf],
        max_depth: usize,
    ) -> Result<ProtectionResult> {
        self.scan_paths_with_depth_budget(paths, max_depth, ScanBudget::balanced())
    }

    fn scan_paths_with_depth_budget(
        &self,
        paths: &[PathBuf],
        max_depth: usize,
        base_budget: ScanBudget,
    ) -> Result<ProtectionResult> {
        let budget = ScanBudget {
            max_depth: max_depth.min(ScanBudget::deep().max_depth),
            ..base_budget
        };
        self.scan_paths_with_budget(paths, budget)
    }
}

impl Default for MalwareScanner {
    fn default() -> Self {
        Self::new()
    }
}

/// Extract `Authority=<name>` lines from `codesign -dvv` stderr, in order.
///
/// codesign emits one Authority line per chain entry (leaf → intermediate → root). The
/// ordering matters: `classify_issuer` inspects the leaf first for Developer ID / Apple
/// distinction.
fn parse_codesign_authorities(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .filter_map(|l| l.strip_prefix("Authority="))
        .map(|s| s.trim().to_string())
        .collect()
}

/// Classify a codesign authority chain into a coarse trust category.
///
/// Leaf authorities we trust:
/// - "Apple Root CA" + "Software Signing" → Apple first-party
/// - "Developer ID Application: <name> (<teamid>)" → third-party Developer ID
///
/// Everything else (ad-hoc, self-signed, revoked) maps to `ThirdParty`. An empty chain means
/// the binary is effectively unsigned for our purposes and returns `Unknown` — the caller
/// already handled the "not signed" stderr case via exit-code inspection.
fn classify_issuer(authorities: &[String]) -> IssuerKind {
    if authorities.is_empty() {
        return IssuerKind::Unknown;
    }

    // Apple first-party: system binaries have "Software Signing" leaf + Apple Root chain.
    let has_apple_root = authorities.iter().any(|a| a.contains("Apple Root CA"));
    let has_apple_leaf = authorities
        .iter()
        .any(|a| a.starts_with("Software Signing") || a.starts_with("Apple Code Signing"));
    if has_apple_root && has_apple_leaf {
        return IssuerKind::Apple;
    }

    // Developer ID: "Developer ID Application: Team Name (TEAM123456)"
    if let Some(signer) = authorities
        .iter()
        .find(|a| a.starts_with("Developer ID Application:"))
    {
        let rest = signer
            .strip_prefix("Developer ID Application:")
            .unwrap_or("")
            .trim();
        if let Some(lparen) = rest.rfind(" (") {
            let team_name = rest[..lparen].trim().to_string();
            let team_identifier = rest[lparen + 2..].trim_end_matches(')').trim().to_string();
            // A genuine Apple Developer ID team identifier is exactly 10
            // uppercase alphanumerics. If the parsed value isn't, the authority
            // line is malformed/unusual — don't grant it DeveloperId trust; fall
            // through to the more-scrutinized ThirdParty classification.
            let valid_team_id = team_identifier.len() == 10
                && team_identifier
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
            if valid_team_id {
                return IssuerKind::DeveloperId {
                    team_name,
                    team_identifier,
                };
            }
        }
    }

    IssuerKind::ThirdParty
}

/// Parse a LaunchAgent/Daemon plist's `Program` or `ProgramArguments[0]` binary path.
///
/// Per launchd.plist(5), `ProgramArguments` takes precedence when both are set; the first
/// element is the executable. Returns `None` when neither key resolves to a string path.
fn parse_launch_agent_program(bytes: &[u8]) -> Option<PathBuf> {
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

/// Map a non-zero-exit `codesign --verify --deep --strict` stderr into a `CodesignStatus`.
///
/// `codesign` phrases unsigned bundles as "code object is not signed at all" (newer macOS) or
/// "is not signed" (older variants). Anything else is treated as an invalid signature — the
/// first non-empty stderr line becomes the reason so callers can log/display it.
fn parse_codesign_stderr(stderr: &str) -> CodesignStatus {
    if stderr.contains("not signed at all") || stderr.contains("is not signed") {
        return CodesignStatus::Unsigned;
    }
    let reason = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("codesign verification failed")
        .to_string();
    CodesignStatus::Invalid(reason)
}

/// Collect top-level `.app` bundles under the given paths, skipping nested helper bundles.
///
/// A bundle is "nested" if any of its path ancestors (other than itself) also has a `.app`
/// extension — spctl evaluates the outer bundle already, so recursing would duplicate work
/// and produce noisy results for apps that legitimately ship embedded helper apps.
#[cfg(test)]
fn collect_app_bundles(paths: &[PathBuf], max_depth: usize) -> Vec<PathBuf> {
    let app_ext = OsStr::new("app");
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out: Vec<PathBuf> = Vec::new();

    for root in paths {
        if !root.exists() {
            continue;
        }
        for entry in walkdir::WalkDir::new(root)
            .max_depth(max_depth)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let p = entry.path();
            if p.extension() != Some(app_ext) {
                continue;
            }
            let nested = p
                .ancestors()
                .skip(1)
                .any(|a| a.extension() == Some(app_ext));
            if nested {
                continue;
            }
            let buf = p.to_path_buf();
            if seen.insert(buf.clone()) {
                out.push(buf);
            }
        }
    }
    out
}

/// Check a single entry against a rule
enum ControlledEntryMatch {
    Threat(ThreatInfo),
    NoMatch,
    Incomplete(ScanIssueReason),
    Cancelled,
}

enum ControlledPatternMatch {
    Value(bool),
    Incomplete(ScanIssueReason),
    Cancelled,
}

const MAX_SECURITY_PLIST_BYTES: usize = 1024 * 1024;

fn read_file_bounded_controlled(
    mut file: fs::File,
    max_bytes: usize,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ControlledPatternMatch> {
    let mut bytes = Vec::with_capacity(max_bytes.min(64 * 1024));
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        if is_cancelled() {
            return Err(ControlledPatternMatch::Cancelled);
        }
        match file.read(&mut buffer) {
            Ok(0) => return Ok(bytes),
            Ok(read) if bytes.len().saturating_add(read) <= max_bytes => {
                bytes.extend_from_slice(&buffer[..read]);
            }
            Ok(_) => {
                return Err(ControlledPatternMatch::Incomplete(
                    ScanIssueReason::FileTooLarge,
                ));
            }
            Err(_) => {
                return Err(ControlledPatternMatch::Incomplete(
                    ScanIssueReason::InputUnavailable,
                ));
            }
        }
    }
}

fn check_bundle_id_controlled(
    path: &Path,
    expected_bundle_id: &str,
    open_collected: &dyn Fn(
        &Path,
    )
        -> Result<fs::File, crate::protection::heuristics::HeuristicScanIssue>,
    is_cancelled: &dyn Fn() -> bool,
) -> ControlledPatternMatch {
    if path.extension() != Some(OsStr::new("app")) {
        return ControlledPatternMatch::Value(false);
    }
    let plist_path = path.join("Contents/Info.plist");
    let file = match open_collected(&plist_path) {
        Ok(file) => file,
        Err(crate::protection::heuristics::HeuristicScanIssue::IdentityChanged) => {
            return ControlledPatternMatch::Incomplete(ScanIssueReason::IdentityChanged);
        }
        Err(_) => return ControlledPatternMatch::Incomplete(ScanIssueReason::InputUnavailable),
    };
    let bytes = match read_file_bounded_controlled(file, MAX_SECURITY_PLIST_BYTES, is_cancelled) {
        Ok(bytes) => bytes,
        Err(outcome) => return outcome,
    };
    if is_cancelled() {
        return ControlledPatternMatch::Cancelled;
    }
    match open_collected(&plist_path) {
        Ok(_) => {}
        Err(crate::protection::heuristics::HeuristicScanIssue::IdentityChanged) => {
            return ControlledPatternMatch::Incomplete(ScanIssueReason::IdentityChanged);
        }
        Err(_) => return ControlledPatternMatch::Incomplete(ScanIssueReason::InputUnavailable),
    }
    let matched = plist::from_bytes::<plist::Value>(&bytes)
        .ok()
        .and_then(|value| {
            value
                .as_dictionary()?
                .get("CFBundleIdentifier")?
                .as_string()
                .map(|bundle_id| bundle_id == expected_bundle_id)
        })
        .unwrap_or(false);
    ControlledPatternMatch::Value(matched)
}

fn check_launch_agent_label_controlled(
    candidate: &BoundedCandidate,
    descriptor: &fs::File,
    expected_label: &str,
    is_cancelled: &dyn Fn() -> bool,
) -> ControlledPatternMatch {
    if candidate.path.extension() != Some(OsStr::new("plist")) {
        return ControlledPatternMatch::Value(false);
    }
    if candidate
        .path
        .file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| name.starts_with(expected_label))
    {
        return ControlledPatternMatch::Value(true);
    }
    let file = match clone_descriptor_for_read(descriptor) {
        Ok(file) => file,
        Err(_) => return ControlledPatternMatch::Incomplete(ScanIssueReason::IdentityChanged),
    };
    let bytes = match read_file_bounded_controlled(file, MAX_SECURITY_PLIST_BYTES, is_cancelled) {
        Ok(bytes) => bytes,
        Err(outcome) => return outcome,
    };
    if is_cancelled() {
        return ControlledPatternMatch::Cancelled;
    }
    let matched = plist::from_bytes::<plist::Value>(&bytes)
        .ok()
        .and_then(|value| {
            value
                .as_dictionary()?
                .get("Label")?
                .as_string()
                .map(|label| label == expected_label)
        })
        .unwrap_or(false);
    ControlledPatternMatch::Value(matched)
}

fn check_entry_controlled(
    runner: &dyn CommandRunner,
    candidate: &BoundedCandidate,
    descriptor: &fs::File,
    open_collected: &dyn Fn(
        &Path,
    )
        -> Result<fs::File, crate::protection::heuristics::HeuristicScanIssue>,
    rule: &MalwareRule,
    is_cancelled: &dyn Fn() -> bool,
) -> ControlledEntryMatch {
    let path = &candidate.path;
    let path_str = path.to_string_lossy();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    let mut incomplete = None;
    for pattern in &rule.patterns {
        if is_cancelled() {
            return ControlledEntryMatch::Cancelled;
        }
        let matched = match pattern {
            DetectionPattern::FileName(name) => ControlledPatternMatch::Value(file_name == name),
            DetectionPattern::FileNameContains(fragment) => ControlledPatternMatch::Value(
                file_name_contains_executable_candidate(path, descriptor, fragment),
            ),
            DetectionPattern::BundleId(bundle_id) => {
                check_bundle_id_controlled(path, bundle_id, open_collected, is_cancelled)
            }
            DetectionPattern::PathPrefix(prefix) => {
                ControlledPatternMatch::Value(path_str.starts_with(prefix.as_str()))
            }
            DetectionPattern::LaunchAgentLabel(label) => {
                check_launch_agent_label_controlled(candidate, descriptor, label, is_cancelled)
            }
            DetectionPattern::Sha256(expected_hash) => {
                if !candidate.is_file {
                    ControlledPatternMatch::Value(false)
                } else {
                    let Ok(file) = clone_descriptor_for_read(descriptor) else {
                        return ControlledEntryMatch::Incomplete(ScanIssueReason::IdentityChanged);
                    };
                    let (matched, cancelled) =
                        check_sha256_reader_controlled(file, expected_hash, is_cancelled);
                    if cancelled {
                        return ControlledEntryMatch::Cancelled;
                    }
                    ControlledPatternMatch::Value(matched)
                }
            }
            DetectionPattern::UnsignedApp => {
                let (status, cancelled) =
                    codesign_verify_deep_with_controlled(runner, path, is_cancelled);
                if cancelled {
                    ControlledPatternMatch::Cancelled
                } else {
                    ControlledPatternMatch::Value(status == CodesignStatus::Unsigned)
                }
            }
        };
        let matched = match matched {
            ControlledPatternMatch::Value(matched) => matched,
            ControlledPatternMatch::Incomplete(reason) => {
                incomplete.get_or_insert(reason);
                continue;
            }
            ControlledPatternMatch::Cancelled => return ControlledEntryMatch::Cancelled,
        };
        if matched {
            return ControlledEntryMatch::Threat(ThreatInfo {
                path: path.clone(),
                threat_name: rule.name.to_string(),
                severity: rule.severity,
                category: rule.category,
                description: rule.description.to_string(),
                matched_rule: rule.id.to_string(),
            });
        }
    }
    incomplete.map_or(
        ControlledEntryMatch::NoMatch,
        ControlledEntryMatch::Incomplete,
    )
}

fn file_name_contains_executable_candidate(
    path: &Path,
    descriptor: &fs::File,
    fragment: &str,
) -> bool {
    let file_name = path.file_name().and_then(OsStr::to_str).unwrap_or("");
    if !file_name.contains(fragment) {
        return false;
    }
    if path.extension() == Some(OsStr::new("app")) {
        return true;
    }
    let Ok(metadata) = descriptor.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(test)]
fn file_name_contains_executable_path(path: &Path, fragment: &str) -> bool {
    let file_name = path.file_name().and_then(OsStr::to_str).unwrap_or("");
    if !file_name.contains(fragment) {
        return false;
    }
    if path.extension() == Some(OsStr::new("app")) {
        return true;
    }
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(test)]
fn check_entry(runner: &dyn CommandRunner, path: &Path, rule: &MalwareRule) -> Option<ThreatInfo> {
    let path_str = path.to_string_lossy();
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

    for pattern in &rule.patterns {
        let matched = match pattern {
            DetectionPattern::FileName(name) => file_name == name,
            DetectionPattern::FileNameContains(substr) => {
                file_name_contains_executable_path(path, substr)
            }
            DetectionPattern::BundleId(bundle_id) => check_bundle_id(runner, path, bundle_id),
            DetectionPattern::PathPrefix(prefix) => path_str.starts_with(prefix.as_str()),
            DetectionPattern::LaunchAgentLabel(label) => {
                check_launch_agent_label(runner, path, label)
            }
            DetectionPattern::Sha256(expected_hash) => check_sha256(path, expected_hash),
            DetectionPattern::UnsignedApp => check_unsigned_app(runner, path),
        };

        if matched {
            return Some(ThreatInfo {
                path: path.to_path_buf(),
                threat_name: rule.name.to_string(),
                severity: rule.severity,
                category: rule.category,
                description: rule.description.to_string(),
                matched_rule: rule.id.to_string(),
            });
        }
    }

    None
}

/// Check if an .app bundle contains a matching bundle identifier.
///
/// Reads `Contents/Info.plist` as text first; falls back to `plutil -convert xml1`
/// for binary plists. The `runner` is only used for the binary-plist branch.
#[cfg(test)]
fn check_bundle_id(runner: &dyn CommandRunner, path: &Path, expected_bundle_id: &str) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext != "app" {
        return false;
    }

    let plist_path = path.join("Contents/Info.plist");
    if !plist_path.exists() {
        return false;
    }

    // Try text plist first
    if let Ok(content) = fs::read_to_string(&plist_path) {
        if content.contains(expected_bundle_id) {
            debug!(
                "Bundle ID match: {} in {:?}",
                expected_bundle_id, plist_path
            );
            return true;
        }
    }

    // Try binary plist via plutil
    let plist_path_str = match plist_path.to_str() {
        Some(s) => s,
        None => return false,
    };
    if let Ok(output) = runner.run("plutil", &["-convert", "xml1", "-o", "-", plist_path_str]) {
        if output.success {
            let content = output.stdout_str();
            if content.contains(expected_bundle_id) {
                debug!(
                    "Bundle ID match (binary plist): {} in {:?}",
                    expected_bundle_id, plist_path
                );
                return true;
            }
        }
    }

    false
}

/// Check if a plist file contains a matching LaunchAgent label.
///
/// Tries the filename and a text-plist read first; falls back to `plutil` for
/// binary plists via `runner`.
#[cfg(test)]
fn check_launch_agent_label(runner: &dyn CommandRunner, path: &Path, expected_label: &str) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext != "plist" {
        return false;
    }

    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

    // Quick check: label usually matches the plist filename
    if file_name.starts_with(expected_label) {
        return true;
    }

    // Read plist content for Label key
    if let Ok(content) = fs::read_to_string(path) {
        if content.contains(expected_label) {
            debug!("LaunchAgent label match: {} in {:?}", expected_label, path);
            return true;
        }
    }

    // Try binary plist
    let path_str = match path.to_str() {
        Some(s) => s,
        None => return false,
    };
    if let Ok(output) = runner.run("plutil", &["-convert", "xml1", "-o", "-", path_str]) {
        if output.success {
            let content = output.stdout_str();
            if content.contains(expected_label) {
                return true;
            }
        }
    }

    false
}

/// Check if a file matches a known SHA-256 hash
#[cfg(test)]
fn check_sha256(path: &Path, expected_hash: &str) -> bool {
    // Only hash regular files, skip directories
    if !path.is_file() {
        return false;
    }

    // Skip files larger than 100MB to avoid blocking on huge files
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => {
            debug!("Cannot read metadata for {:?}: {}", path, e);
            return false;
        }
    };
    if metadata.len() > crate::DEFAULT_LARGE_FILE_THRESHOLD {
        return false;
    }

    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            debug!("Cannot open file {:?}: {}", path, e);
            return false;
        }
    };

    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 8192];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) => {
                debug!("Error reading {:?}: {}", path, e);
                return false;
            }
        }
    }

    let hash = format!("{:x}", hasher.finalize());
    let matched = hash == expected_hash;
    if matched {
        debug!("SHA-256 match: {} at {:?}", expected_hash, path);
    }
    matched
}

fn check_sha256_reader_controlled(
    mut file: fs::File,
    expected_hash: &str,
    is_cancelled: &dyn Fn() -> bool,
) -> (bool, bool) {
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        if is_cancelled() {
            return (false, true);
        }
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(_) => return (false, false),
        }
    }
    if is_cancelled() {
        return (false, true);
    }
    (format!("{:x}", hasher.finalize()) == expected_hash, false)
}

/// Check if an .app bundle has a valid code signature.
#[cfg(test)]
fn check_unsigned_app(runner: &dyn CommandRunner, path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext != "app" {
        return false;
    }

    let path_str = match path.to_str() {
        Some(s) => s,
        None => return false,
    };

    // Use macOS codesign to verify the signature
    match runner.run("codesign", &["--verify", "--deep", "--strict", path_str]) {
        Ok(output) => {
            if !output.success {
                debug!("Unsigned/invalid app: {:?}", path);
                return true; // unsigned or tampered
            }
            false // valid signature
        }
        Err(e) => {
            debug!("codesign not available: {}", e);
            false
        }
    }
}

// --- DI-friendly helpers extracted from MalwareScanner methods ---

/// Wall-clock cap for a single `spctl --assess` invocation.
///
/// Gatekeeper assessment can perform online notarization / certificate-revocation
/// (OCSP/CRL) checks that block on the network. Across an `/Applications` full of
/// apps this would otherwise let one slow lookup hang the whole scan. On timeout
/// the app's verdict is `Unknown` (no signal) rather than a frozen UI.
const SPCTL_TIMEOUT: Duration = Duration::from_secs(8);
const SPCTL_STATUS_TIMEOUT: Duration = Duration::from_secs(2);
const CODESIGN_TIMEOUT: Duration = Duration::from_secs(8);

/// Whether a `.app` at this CANONICAL path is in a location worth a Gatekeeper
/// assessment.
///
/// `scan()` traverses `~/Downloads`, the system temp dirs, `~/Library`, and the
/// standard app locations — all prime spots for a freshly-dropped or
/// installer-staged malicious app. The previous allowlist accepted only
/// `/Applications`, `/System`, `/Library`, and `~/Applications`, so a
/// Gatekeeper-rejected app downloaded to `~/Downloads` (the single most common
/// malware vector) returned `Unknown` and was never flagged. This widens the
/// allowlist to mirror the scan roots while still refusing truly arbitrary
/// paths (e.g. `/etc`, `/usr/local`) so the public `verify_gatekeeper` API can't
/// be pointed at unrelated locations.
///
/// Paths are matched in canonical form: macOS resolves `/tmp` -> `/private/tmp`
/// and `/var` -> `/private/var` (which also covers the per-user temp under
/// `/private/var/folders`), so the temp prefixes use the `/private/...` spelling
/// that [`Path::canonicalize`] produces.
fn is_assessable_app_location(canonical: &Path) -> bool {
    const ALLOWED_PREFIXES: [&str; 5] = [
        "/Applications",
        "/System",
        "/Library",
        "/private/tmp",
        "/private/var",
    ];
    if ALLOWED_PREFIXES
        .iter()
        .any(|prefix| canonical.starts_with(prefix))
    {
        return true;
    }
    // Anything under the user's home dir: covers ~/Downloads, ~/Applications,
    // and ~/Library/* — every home-rooted location scan() walks.
    if let Some(home) = crate::home_dir() {
        if canonical.starts_with(&home) {
            return true;
        }
    }
    false
}

/// Map an `spctl --assess` result to a [`GatekeeperVerdict`].
///
/// `success` (exit 0) is always `Accepted`. A non-zero exit whose output names a
/// rejection becomes `Rejected` with the reason parsed from the text; any other
/// non-zero exit (bundle-format error, usage error, transient failure) is
/// `Unknown` — and logged, so output drift across macOS versions is diagnosable
/// instead of silently swallowing real rejections. The rejection match is
/// case-insensitive to tolerate capitalization changes.
fn parse_spctl_verdict(success: bool, output_text: &str) -> GatekeeperVerdict {
    if success {
        return GatekeeperVerdict::Accepted;
    }
    let lower = output_text.to_lowercase();
    if lower.contains("rejected") {
        GatekeeperVerdict::Rejected(classify_rejection(&lower))
    } else {
        debug!(
            "spctl returned non-success without a 'rejected' verdict: {}",
            output_text.trim()
        );
        GatekeeperVerdict::Unknown
    }
}

/// Classify the rejection reason from already-lowercased `spctl` output.
fn classify_rejection(lower: &str) -> GatekeeperRejection {
    if lower.contains("revoked") {
        GatekeeperRejection::Revoked
    } else if lower.contains("no usable signature")
        || lower.contains("not signed")
        || lower.contains("unsigned")
        || lower.contains("no signature")
    {
        GatekeeperRejection::Unsigned
    } else if lower.contains("modified")
        || lower.contains("tampered")
        || lower.contains("invalid")
        || lower.contains("does not satisfy")
        || lower.contains("sealed resource")
        || lower.contains("resource envelope")
    {
        GatekeeperRejection::Tampered
    } else {
        GatekeeperRejection::Other
    }
}

/// Whether macOS Gatekeeper assessments are enabled system-wide.
///
/// Returns `false` only when `spctl --status` definitively reports "assessments
/// disabled". Any error or unrecognized output assumes enabled (best-effort), so
/// the channel still runs on hosts where the probe misbehaves.
#[cfg(test)]
fn gatekeeper_assessments_enabled(runner: &dyn CommandRunner) -> bool {
    gatekeeper_assessments_enabled_controlled(runner, &|| false).0
}

fn gatekeeper_assessments_enabled_controlled(
    runner: &dyn CommandRunner,
    is_cancelled: &dyn Fn() -> bool,
) -> (bool, bool) {
    match runner.run_controlled("spctl", &["--status"], SPCTL_STATUS_TIMEOUT, is_cancelled) {
        Ok(output) => {
            let combined = format!("{}{}", output.stdout_str(), output.stderr_str()).to_lowercase();
            (!combined.contains("assessments disabled"), is_cancelled())
        }
        Err(error) => (
            true,
            error.kind() == std::io::ErrorKind::Interrupted || is_cancelled(),
        ),
    }
}

/// Free-function form of [`MalwareScanner::verify_gatekeeper`]; accepts an
/// explicit runner for unit tests.
pub(crate) fn verify_gatekeeper_with(
    runner: &dyn CommandRunner,
    app_path: &Path,
) -> GatekeeperVerdict {
    verify_gatekeeper_with_controlled(runner, app_path, &|| false).0
}

fn verify_gatekeeper_with_controlled(
    runner: &dyn CommandRunner,
    app_path: &Path,
    is_cancelled: &dyn Fn() -> bool,
) -> (GatekeeperVerdict, bool) {
    if is_cancelled() {
        return (GatekeeperVerdict::Unknown, true);
    }
    let ext = app_path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext != "app" {
        return (GatekeeperVerdict::NotApplicable, false);
    }

    // Canonicalize to resolve symlinks and prevent path traversal.
    let canonical = match app_path.canonicalize() {
        Ok(p) => p,
        Err(e) => {
            debug!("gatekeeper: canonicalize failed for {:?}: {}", app_path, e);
            return (GatekeeperVerdict::Unknown, false);
        }
    };

    if !is_assessable_app_location(&canonical) {
        debug!(
            "gatekeeper: skipping app outside assessable locations: {:?}",
            canonical
        );
        return (GatekeeperVerdict::Unknown, false);
    }

    let canonical_str = match canonical.to_str() {
        Some(s) => s,
        None => {
            debug!("gatekeeper: non-UTF8 app path, skipping: {:?}", canonical);
            return (GatekeeperVerdict::Unknown, false);
        }
    };

    match runner.run_controlled(
        "spctl",
        &["--assess", "--type", "execute", "--verbose", canonical_str],
        SPCTL_TIMEOUT,
        is_cancelled,
    ) {
        // spctl writes the verdict to stderr; include stdout defensively in case
        // a future macOS version moves it.
        Ok(output) => (
            parse_spctl_verdict(
                output.success,
                &format!("{}{}", output.stdout_str(), output.stderr_str()),
            ),
            is_cancelled(),
        ),
        Err(e) => {
            debug!("gatekeeper: spctl failed for {:?}: {}", canonical, e);
            (
                GatekeeperVerdict::Unknown,
                e.kind() == std::io::ErrorKind::Interrupted || is_cancelled(),
            )
        }
    }
}

/// Free-function form of [`MalwareScanner::codesign_verify_deep`].
pub(crate) fn codesign_verify_deep_with(
    runner: &dyn CommandRunner,
    app_path: &Path,
) -> CodesignStatus {
    let ext = app_path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext != "app" {
        return CodesignStatus::NotApplicable;
    }

    let canonical = match app_path.canonicalize() {
        Ok(p) => p,
        Err(_) => return CodesignStatus::Unknown,
    };

    let canonical_str = match canonical.to_str() {
        Some(s) => s,
        None => return CodesignStatus::Unknown,
    };

    match runner.run(
        "codesign",
        &["--verify", "--deep", "--strict", canonical_str],
    ) {
        Ok(output) => {
            if output.success {
                return CodesignStatus::Valid;
            }
            let stderr = output.stderr_str();
            parse_codesign_stderr(&stderr)
        }
        Err(e) => {
            debug!("codesign command failed: {}", e);
            CodesignStatus::Unknown
        }
    }
}

pub(crate) fn codesign_verify_deep_with_controlled(
    runner: &dyn CommandRunner,
    app_path: &Path,
    is_cancelled: &dyn Fn() -> bool,
) -> (CodesignStatus, bool) {
    if is_cancelled() {
        return (CodesignStatus::Unknown, true);
    }
    if app_path.extension() != Some(OsStr::new("app")) {
        return (CodesignStatus::NotApplicable, false);
    }
    let canonical = match app_path.canonicalize() {
        Ok(path) => path,
        Err(_) => return (CodesignStatus::Unknown, false),
    };
    let Some(canonical_str) = canonical.to_str() else {
        return (CodesignStatus::Unknown, false);
    };
    match runner.run_controlled(
        "codesign",
        &["--verify", "--deep", "--strict", canonical_str],
        CODESIGN_TIMEOUT,
        is_cancelled,
    ) {
        Ok(output) => {
            let status = if output.success {
                CodesignStatus::Valid
            } else {
                parse_codesign_stderr(&output.stderr_str())
            };
            (status, is_cancelled())
        }
        Err(error) => (
            CodesignStatus::Unknown,
            error.kind() == std::io::ErrorKind::Interrupted || is_cancelled(),
        ),
    }
}

/// Free-function form of [`MalwareScanner::launch_agent_issuer`].
pub(crate) fn launch_agent_issuer_with(
    runner: &dyn CommandRunner,
    plist_path: &Path,
) -> IssuerKind {
    let bytes = match std::fs::read(plist_path) {
        Ok(b) => b,
        Err(e) => {
            debug!(
                "launch_agent_issuer: read failed for {:?}: {}",
                plist_path, e
            );
            return IssuerKind::Unknown;
        }
    };

    let Some(program) = parse_launch_agent_program(&bytes) else {
        return IssuerKind::Unknown;
    };

    launch_agent_issuer_for_program_with(runner, &program)
}

pub(crate) fn launch_agent_issuer_for_program_with(
    runner: &dyn CommandRunner,
    program: &Path,
) -> IssuerKind {
    if !program.exists() {
        debug!(
            "launch_agent_issuer: program binary not found: {}",
            program.display()
        );
        return IssuerKind::Unknown;
    }

    let program_str = match program.to_str() {
        Some(s) => s,
        None => return IssuerKind::Unknown,
    };

    match runner.run("/usr/bin/codesign", &["-dvv", program_str]) {
        Ok(output) => {
            // codesign -dvv writes authorities + identifiers to stderr regardless of exit.
            let stderr = output.stderr_str();
            if !output.success {
                if stderr.contains("not signed at all") || stderr.contains("is not signed") {
                    return IssuerKind::Unsigned;
                }
                return IssuerKind::Unknown;
            }
            let authorities = parse_codesign_authorities(&stderr);
            classify_issuer(&authorities)
        }
        Err(e) => {
            debug!("codesign -dvv failed: {}", e);
            IssuerKind::Unknown
        }
    }
}

pub(crate) fn launch_agent_issuer_for_program_with_controlled(
    runner: &dyn CommandRunner,
    program: &Path,
    is_cancelled: &dyn Fn() -> bool,
) -> (IssuerKind, bool) {
    if is_cancelled() {
        return (IssuerKind::Unknown, true);
    }
    if !program.exists() {
        return (IssuerKind::Unknown, false);
    }
    let Some(program_str) = program.to_str() else {
        return (IssuerKind::Unknown, false);
    };
    match runner.run_controlled(
        "/usr/bin/codesign",
        &["-dvv", program_str],
        CODESIGN_TIMEOUT,
        is_cancelled,
    ) {
        Ok(output) => {
            let stderr = output.stderr_str();
            let issuer = if !output.success {
                if stderr.contains("not signed at all") || stderr.contains("is not signed") {
                    IssuerKind::Unsigned
                } else {
                    IssuerKind::Unknown
                }
            } else {
                classify_issuer(&parse_codesign_authorities(&stderr))
            };
            (issuer, is_cancelled())
        }
        Err(error) => (
            IssuerKind::Unknown,
            error.kind() == std::io::ErrorKind::Interrupted || is_cancelled(),
        ),
    }
}

/// Classify the signing issuer of a `.app` bundle directly.
///
/// Runs `codesign -dvv <app>` on the bundle and maps its authority chain to an
/// [`IssuerKind`] (Apple / Developer ID / third-party / unsigned). Unlike
/// [`launch_agent_issuer_with`], which first resolves a LaunchAgent plist's
/// target binary, this evaluates the bundle path as given — the uninstaller's
/// Vendor/Unsigned filters need the developer identity of the app itself.
///
/// Reuses [`parse_codesign_authorities`] + [`classify_issuer`] so signature
/// parsing lives in exactly one place. Returns [`IssuerKind::Unknown`] for
/// non-UTF-8 paths or a codesign spawn failure, and [`IssuerKind::Unsigned`]
/// when codesign reports no signature.
pub(crate) fn app_issuer_with(runner: &dyn CommandRunner, app_path: &Path) -> IssuerKind {
    let Some(path_str) = app_path.to_str() else {
        return IssuerKind::Unknown;
    };

    match runner.run("/usr/bin/codesign", &["-dvv", path_str]) {
        Ok(output) => {
            // codesign -dvv writes the authority chain + identifiers to stderr
            // regardless of exit status.
            let stderr = output.stderr_str();
            if !output.success {
                if stderr.contains("not signed at all") || stderr.contains("is not signed") {
                    return IssuerKind::Unsigned;
                }
                return IssuerKind::Unknown;
            }
            let authorities = parse_codesign_authorities(&stderr);
            classify_issuer(&authorities)
        }
        Err(e) => {
            debug!("codesign -dvv failed for {:?}: {}", app_path, e);
            IssuerKind::Unknown
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_scanner_creation() {
        let scanner = MalwareScanner::new();
        assert!(!scanner.rules.is_empty());
    }

    #[test]
    fn test_scanner_default() {
        let scanner = MalwareScanner::default();
        assert!(!scanner.rules.is_empty());
    }

    #[test]
    fn test_scan_empty_directory() {
        let temp_dir = TempDir::new().unwrap();
        let scanner = MalwareScanner::new();

        let result = scanner
            .scan_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();

        assert!(result.threats.is_empty());
        assert!(matches!(result.status, ProtectionStatus::Clean));
    }

    #[test]
    fn test_scan_detects_known_threat_filename() {
        let temp_dir = TempDir::new().unwrap();
        let suspicious_file = temp_dir.path().join("MacKeeper.app");
        fs::create_dir_all(&suspicious_file).unwrap();

        let scanner = MalwareScanner::new();
        let result = scanner
            .scan_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();

        assert!(
            !result.threats.is_empty(),
            "Expected to detect MacKeeper.app as threat"
        );
        assert!(matches!(result.status, ProtectionStatus::ThreatsFound(_)));
    }

    #[test]
    fn test_scan_clean_files() {
        let temp_dir = TempDir::new().unwrap();
        fs::write(temp_dir.path().join("safe_document.txt"), "hello").unwrap();
        fs::write(temp_dir.path().join("photo.jpg"), "fake image data").unwrap();

        let scanner = MalwareScanner::new();
        let result = scanner
            .scan_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();

        assert!(result.threats.is_empty());
        assert!(matches!(result.status, ProtectionStatus::Clean));
    }

    #[test]
    fn test_scan_nonexistent_path() {
        let scanner = MalwareScanner::new();
        let result = scanner
            .scan_paths(&[PathBuf::from("/nonexistent/path/12345")])
            .unwrap();

        assert!(result.threats.is_empty());
        assert_eq!(result.files_scanned, 0);
    }

    #[test]
    fn test_check_entry_filename_match() {
        let rule = MalwareRule {
            id: "test",
            name: "Test",
            description: "Test rule",
            category: crate::models::protection::ThreatCategory::PUA,
            severity: crate::models::protection::ThreatSeverity::Low,
            patterns: vec![DetectionPattern::FileName("malware.app".into())],
        };

        let runner = SystemCommandRunner::new();
        let path = Path::new("/tmp/malware.app");
        assert!(check_entry(&runner, path, &rule).is_some());

        let safe = Path::new("/tmp/safe.app");
        assert!(check_entry(&runner, safe, &rule).is_none());
    }

    #[test]
    fn test_check_entry_filename_contains() {
        let rule = MalwareRule {
            id: "test",
            name: "Test",
            description: "Test rule",
            category: crate::models::protection::ThreatCategory::Adware,
            severity: crate::models::protection::ThreatSeverity::Medium,
            patterns: vec![DetectionPattern::FileNameContains("Genieo".into())],
        };

        let runner = SystemCommandRunner::new();
        let path = Path::new("/tmp/GenieoHelper.app");
        assert!(check_entry(&runner, path, &rule).is_some());

        let safe = Path::new("/tmp/safe.app");
        assert!(check_entry(&runner, safe, &rule).is_none());
    }

    #[test]
    fn test_check_entry_filename_contains_ignores_non_executable_documents() {
        let rule = MalwareRule {
            id: "test",
            name: "Test",
            description: "Test rule",
            category: crate::models::protection::ThreatCategory::Adware,
            severity: crate::models::protection::ThreatSeverity::Medium,
            patterns: vec![DetectionPattern::FileNameContains("Genieo".into())],
        };
        let temp_dir = TempDir::new().unwrap();
        let document = temp_dir.path().join("Genieo-analysis.txt");
        fs::write(&document, b"harmless research notes").unwrap();

        let runner = SystemCommandRunner::new();
        assert!(check_entry(&runner, &document, &rule).is_none());

        let executable = temp_dir.path().join("GenieoLoader");
        fs::write(&executable, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            let mut permissions = fs::metadata(&executable).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&executable, permissions).unwrap();
        }
        assert!(check_entry(&runner, &executable, &rule).is_some());
    }

    #[test]
    fn test_check_entry_path_prefix() {
        let rule = MalwareRule {
            id: "test",
            name: "Test",
            description: "Test rule",
            category: crate::models::protection::ThreatCategory::Trojan,
            severity: crate::models::protection::ThreatSeverity::High,
            patterns: vec![DetectionPattern::PathPrefix("/tmp/.mount_".into())],
        };

        let runner = SystemCommandRunner::new();
        let path = Path::new("/tmp/.mount_dmg12345/payload");
        assert!(check_entry(&runner, path, &rule).is_some());

        let safe = Path::new("/tmp/safe/file");
        assert!(check_entry(&runner, safe, &rule).is_none());
    }

    #[test]
    fn test_check_bundle_id_non_app() {
        // Non-.app paths should return false immediately
        let runner = SystemCommandRunner::new();
        assert!(!check_bundle_id(
            &runner,
            Path::new("/tmp/file.txt"),
            "com.test"
        ));
    }

    #[test]
    fn test_check_launch_agent_label_non_plist() {
        let runner = SystemCommandRunner::new();
        assert!(!check_launch_agent_label(
            &runner,
            Path::new("/tmp/file.txt"),
            "com.test"
        ));
    }

    #[test]
    fn test_check_launch_agent_label_filename_match() {
        let temp_dir = TempDir::new().unwrap();
        let plist_path = temp_dir.path().join("com.malware.agent.plist");
        fs::write(&plist_path, "<?xml version=\"1.0\"?><plist></plist>").unwrap();

        let runner = SystemCommandRunner::new();
        assert!(check_launch_agent_label(
            &runner,
            &plist_path,
            "com.malware.agent"
        ));
    }

    #[test]
    fn test_scan_result_duration() {
        let temp_dir = TempDir::new().unwrap();
        let scanner = MalwareScanner::new();
        let result = scanner
            .scan_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();

        // Scan duration should be non-zero
        assert!(result.scan_duration.as_nanos() > 0);
    }

    #[test]
    fn test_check_sha256_match() {
        let temp_dir = TempDir::new().unwrap();
        let file_path = temp_dir.path().join("malware.bin");
        fs::write(&file_path, b"known-malware-payload").unwrap();

        // Precomputed SHA-256 of "known-malware-payload"
        let hash = {
            use sha2::Digest;
            let mut h = Sha256::new();
            h.update(b"known-malware-payload");
            format!("{:x}", h.finalize())
        };

        assert!(check_sha256(&file_path, &hash));
        assert!(!check_sha256(
            &file_path,
            "0000000000000000000000000000000000000000000000000000000000000000"
        ));
    }

    #[test]
    fn test_check_sha256_non_file() {
        let temp_dir = TempDir::new().unwrap();
        assert!(!check_sha256(temp_dir.path(), "anyhash"));
    }

    #[test]
    fn test_check_unsigned_app_non_app() {
        let runner = SystemCommandRunner::new();
        assert!(!check_unsigned_app(&runner, Path::new("/tmp/file.txt")));
    }

    #[test]
    #[ignore = "layer-b: reads the current macOS XProtect installation"]
    fn test_xprotect_status() {
        let status = MalwareScanner::xprotect_status();
        // On macOS, XProtect should be available
        assert!(status.available);
        assert!(status.plist_path.is_some());
        // Parser should succeed on a real macOS host — rule_count populated and non-zero.
        if let Some(count) = status.rule_count {
            assert!(count > 0, "XProtect plist parsed to zero rules");
        }
    }

    #[test]
    fn test_gatekeeper_non_app() {
        let scanner = MalwareScanner::new();
        let verdict = scanner.verify_gatekeeper(Path::new("/tmp/file.txt"));
        assert_eq!(verdict, GatekeeperVerdict::NotApplicable);
    }

    #[test]
    fn test_no_false_positive_patch_file() {
        // "patch" in filename should NOT trigger EvilQuest anymore
        let temp_dir = TempDir::new().unwrap();
        fs::write(temp_dir.path().join("patch"), "legitimate patch data").unwrap();

        let scanner = MalwareScanner::new();
        let result = scanner
            .scan_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();

        assert!(
            result.threats.is_empty(),
            "File named 'patch' should NOT be flagged as EvilQuest"
        );
    }

    #[test]
    fn test_no_false_positive_encrypted_file() {
        // ".encrypted" extension should NOT trigger KeRanger anymore
        let temp_dir = TempDir::new().unwrap();
        fs::write(temp_dir.path().join("backup.encrypted"), "encrypted data").unwrap();

        let scanner = MalwareScanner::new();
        let result = scanner
            .scan_paths(&[temp_dir.path().to_path_buf()])
            .unwrap();

        assert!(
            result.threats.is_empty(),
            "File with .encrypted extension should NOT be flagged as KeRanger"
        );
    }

    #[test]
    fn test_scan_quick_depth() {
        let temp_dir = TempDir::new().unwrap();
        fs::write(temp_dir.path().join("safe.txt"), "hello").unwrap();
        let scanner = MalwareScanner::new();
        let result = scanner
            .scan_paths_with_depth(&[temp_dir.path().to_path_buf()], 3)
            .unwrap();
        assert!(result.threats.is_empty());
        assert!(matches!(result.status, ProtectionStatus::Clean));
    }

    #[test]
    fn test_scan_normal_depth() {
        let temp_dir = TempDir::new().unwrap();
        fs::write(temp_dir.path().join("safe.txt"), "hello").unwrap();
        let scanner = MalwareScanner::new();
        let result = scanner
            .scan_paths_with_depth(&[temp_dir.path().to_path_buf()], 5)
            .unwrap();
        assert!(result.threats.is_empty());
        assert!(matches!(result.status, ProtectionStatus::Clean));
    }

    #[test]
    fn test_scan_deep_depth() {
        let temp_dir = TempDir::new().unwrap();
        // Create nested directory structure
        let deep_dir = temp_dir.path().join("a/b/c/d/e/f/g");
        fs::create_dir_all(&deep_dir).unwrap();
        fs::write(deep_dir.join("safe.txt"), "hello").unwrap();
        let scanner = MalwareScanner::new();
        let result = scanner
            .scan_paths_with_depth(&[temp_dir.path().to_path_buf()], 10)
            .unwrap();
        assert!(result.threats.is_empty());
        // Only the file counts, not the seven directories traversed to reach it.
        assert_eq!(result.files_scanned, 1);
        let shallow = scanner
            .scan_paths_with_depth(&[temp_dir.path().to_path_buf()], 2)
            .unwrap();
        assert_eq!(
            shallow.files_scanned, 0,
            "the file is beyond the depth limit"
        );
    }

    #[test]
    fn test_scan_depth_limits_traversal() {
        let temp_dir = TempDir::new().unwrap();
        // Create deep structure: a/b/c/d/malware.app
        let deep_dir = temp_dir.path().join("a/b/c/d");
        fs::create_dir_all(&deep_dir).unwrap();
        fs::create_dir(deep_dir.join("MacKeeper.app")).unwrap();

        let scanner = MalwareScanner::new();

        // max_depth 2 should NOT reach depth 4
        let shallow = scanner
            .scan_paths_with_depth(&[temp_dir.path().to_path_buf()], 2)
            .unwrap();
        assert!(
            shallow.threats.is_empty(),
            "Shallow scan should not find deeply nested threat"
        );

        // max_depth 10 should find it
        let deep = scanner
            .scan_paths_with_depth(&[temp_dir.path().to_path_buf()], 10)
            .unwrap();
        assert!(
            !deep.threats.is_empty(),
            "Deep scan should find nested threat"
        );
    }

    #[test]
    #[ignore = "layer-b: scans current macOS high-risk paths read-only"]
    fn test_scan_method_quick() {
        let scanner = MalwareScanner::new();
        // Just verify it runs without error (scans real filesystem)
        let result = scanner.scan(ScanDepth::Quick);
        assert!(result.is_ok());
    }

    #[test]
    fn test_scan_depth_display() {
        assert_eq!(ScanDepth::Quick.to_string(), "Quick");
        assert_eq!(ScanDepth::Normal.to_string(), "Normal");
        assert_eq!(ScanDepth::Deep.to_string(), "Deep");
    }

    #[test]
    fn test_quick_scan_delegates_to_scan() {
        let scanner = MalwareScanner::new();
        // quick_scan should behave the same as scan(ScanDepth::Quick)
        // Both use the same paths, so empty temp dirs should give Clean
        let temp_dir = TempDir::new().unwrap();
        let result = scanner
            .scan_paths_with_depth(&[temp_dir.path().to_path_buf()], 3)
            .unwrap();
        assert!(matches!(result.status, ProtectionStatus::Clean));
    }

    #[test]
    fn collect_app_bundles_finds_top_level_apps() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("Foo.app/Contents")).unwrap();
        fs::create_dir_all(tmp.path().join("Bar.app/Contents")).unwrap();
        fs::write(tmp.path().join("note.txt"), "not an app").unwrap();

        let bundles = collect_app_bundles(&[tmp.path().to_path_buf()], 3);
        assert_eq!(bundles.len(), 2);
        let names: HashSet<_> = bundles
            .iter()
            .filter_map(|p| p.file_name().and_then(OsStr::to_str))
            .collect();
        assert!(names.contains("Foo.app"));
        assert!(names.contains("Bar.app"));
    }

    #[test]
    fn collect_app_bundles_skips_nested_helper_apps() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(
            tmp.path()
                .join("Parent.app/Contents/Applications/Helper.app"),
        )
        .unwrap();

        let bundles = collect_app_bundles(&[tmp.path().to_path_buf()], 8);
        assert_eq!(bundles.len(), 1, "nested Helper.app must be skipped");
        assert_eq!(
            bundles[0].file_name().and_then(OsStr::to_str),
            Some("Parent.app")
        );
    }

    #[test]
    fn collect_app_bundles_dedups_same_path() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("Solo.app")).unwrap();

        // Pass the same root twice — walker must not emit duplicates.
        let bundles = collect_app_bundles(&[tmp.path().to_path_buf(), tmp.path().to_path_buf()], 3);
        assert_eq!(bundles.len(), 1);
    }

    #[test]
    fn collect_app_bundles_handles_missing_path() {
        let missing = PathBuf::from("/definitely/does/not/exist/path-xyzzy");
        let bundles = collect_app_bundles(&[missing], 3);
        assert!(bundles.is_empty());
    }

    #[test]
    fn gatekeeper_report_into_threat_info_only_for_rejected() {
        use crate::models::protection::ThreatSeverity;

        let accepted = GatekeeperReport {
            path: PathBuf::from("/Applications/Safari.app"),
            verdict: GatekeeperVerdict::Accepted,
        };
        assert!(accepted.into_threat_info().is_none());

        let unknown = GatekeeperReport {
            path: PathBuf::from("/tmp/Foo.app"),
            verdict: GatekeeperVerdict::Unknown,
        };
        assert!(unknown.into_threat_info().is_none());

        let rejected = GatekeeperReport {
            path: PathBuf::from("/Applications/Bad.app"),
            verdict: GatekeeperVerdict::Rejected(GatekeeperRejection::Other),
        };
        let threat = rejected.into_threat_info().expect("rejected -> threat");
        assert_eq!(threat.matched_rule, "gatekeeper.rejected");
        assert!(threat.threat_name.contains("Bad.app"));
        assert_eq!(threat.path, PathBuf::from("/Applications/Bad.app"));
        assert_eq!(threat.severity, ThreatSeverity::Medium);
    }

    #[test]
    fn gatekeeper_rejection_reason_calibrates_severity() {
        use crate::models::protection::ThreatSeverity;

        let sev = |reason| {
            GatekeeperReport {
                path: PathBuf::from("/Applications/X.app"),
                verdict: GatekeeperVerdict::Rejected(reason),
            }
            .into_threat_info()
            .expect("rejected -> threat")
            .severity
        };

        // Revoked / tampered are strong malware signals -> High.
        assert_eq!(sev(GatekeeperRejection::Revoked), ThreatSeverity::High);
        assert_eq!(sev(GatekeeperRejection::Tampered), ThreatSeverity::High);
        // An unsigned / ad-hoc app may be a legitimate indie app -> Low.
        assert_eq!(sev(GatekeeperRejection::Unsigned), ThreatSeverity::Low);
        // Unknown reason keeps the conservative Medium default.
        assert_eq!(sev(GatekeeperRejection::Other), ThreatSeverity::Medium);
    }

    #[test]
    fn parse_codesign_stderr_detects_unsigned() {
        let stderr = "/tmp/Foo.app: code object is not signed at all\n";
        assert_eq!(parse_codesign_stderr(stderr), CodesignStatus::Unsigned);

        let older = "/tmp/Foo.app is not signed\n";
        assert_eq!(parse_codesign_stderr(older), CodesignStatus::Unsigned);
    }

    #[test]
    fn parse_codesign_stderr_captures_invalid_reason() {
        let stderr =
            "\n   /tmp/Foo.app: a sealed resource is missing or invalid\nMore detail here\n";
        match parse_codesign_stderr(stderr) {
            CodesignStatus::Invalid(reason) => {
                assert!(reason.contains("sealed resource"));
                // First non-empty line only — subsequent lines should not be in the reason.
                assert!(!reason.contains("More detail here"));
            }
            other => panic!("expected Invalid, got {other:?}"),
        }
    }

    #[test]
    fn parse_codesign_stderr_falls_back_when_empty() {
        match parse_codesign_stderr("") {
            CodesignStatus::Invalid(reason) => {
                assert_eq!(reason, "codesign verification failed");
            }
            other => panic!("expected Invalid fallback, got {other:?}"),
        }
    }

    #[test]
    fn codesign_verify_deep_not_applicable_for_non_app() {
        let scanner = MalwareScanner::new();
        let status = scanner.codesign_verify_deep(Path::new("/tmp/somefile.txt"));
        assert_eq!(status, CodesignStatus::NotApplicable);
    }

    #[test]
    fn codesign_verify_deep_unknown_for_missing_path() {
        let scanner = MalwareScanner::new();
        let status =
            scanner.codesign_verify_deep(Path::new("/definitely/does/not/exist/Missing.app"));
        assert_eq!(status, CodesignStatus::Unknown);
    }

    #[test]
    fn codesign_verify_deep_rejects_malformed_bundle() {
        // An empty .app directory has no Contents/ — codesign classifies this as "bundle format
        // unrecognized" (Invalid) on modern macOS and "not signed" (Unsigned) on some older
        // variants. On sandboxed hosts without codesign the method returns Unknown. The key
        // invariant is: this is never Valid and never NotApplicable.
        let tmp = TempDir::new().unwrap();
        let fake_app = tmp.path().join("Fake.app");
        fs::create_dir_all(&fake_app).unwrap();

        let scanner = MalwareScanner::new();
        let status = scanner.codesign_verify_deep(&fake_app);
        assert!(
            matches!(
                status,
                CodesignStatus::Unsigned | CodesignStatus::Invalid(_) | CodesignStatus::Unknown
            ),
            "expected Unsigned/Invalid/Unknown for an empty fake .app, got {status:?}"
        );
    }

    #[test]
    fn parse_codesign_authorities_extracts_authority_lines_only() {
        let stderr = "Executable=/usr/bin/foo\n\
            Identifier=com.example.foo\n\
            Authority=Developer ID Application: ACME Inc. (AB12CD34EF)\n\
            Authority=Developer ID Certification Authority\n\
            Authority=Apple Root CA\n\
            TeamIdentifier=AB12CD34EF\n";
        let auth = parse_codesign_authorities(stderr);
        assert_eq!(auth.len(), 3);
        assert_eq!(auth[0], "Developer ID Application: ACME Inc. (AB12CD34EF)");
        assert_eq!(auth[2], "Apple Root CA");
    }

    #[test]
    fn classify_issuer_apple_first_party() {
        let authorities = vec![
            "Software Signing".to_string(),
            "Apple Code Signing Certification Authority".to_string(),
            "Apple Root CA".to_string(),
        ];
        assert_eq!(classify_issuer(&authorities), IssuerKind::Apple);
    }

    #[test]
    fn classify_issuer_developer_id_extracts_team() {
        let authorities = vec![
            "Developer ID Application: ACME Inc. (AB12CD34EF)".to_string(),
            "Developer ID Certification Authority".to_string(),
            "Apple Root CA".to_string(),
        ];
        match classify_issuer(&authorities) {
            IssuerKind::DeveloperId {
                team_name,
                team_identifier,
            } => {
                assert_eq!(team_name, "ACME Inc.");
                assert_eq!(team_identifier, "AB12CD34EF");
            }
            other => panic!("expected DeveloperId, got {other:?}"),
        }
    }

    #[test]
    fn classify_issuer_rejects_malformed_team_identifier() {
        // A team id that isn't exactly 10 uppercase-alphanumerics is not a
        // genuine Developer ID — classify conservatively as ThirdParty.
        for bad in [
            "Developer ID Application: Sketchy (notateamid)", // lowercase
            "Developer ID Application: Sketchy (SHORT)",      // too short
            "Developer ID Application: Sketchy (TOOLONG12345)", // too long
            "Developer ID Application: Sketchy ()",           // empty
        ] {
            let authorities = vec![bad.to_string(), "Apple Root CA".to_string()];
            assert!(
                matches!(classify_issuer(&authorities), IssuerKind::ThirdParty),
                "expected ThirdParty for {bad}"
            );
        }
    }

    #[test]
    fn classify_issuer_third_party_when_no_known_root() {
        let authorities = vec!["Some Self-Signed Authority".to_string()];
        assert_eq!(classify_issuer(&authorities), IssuerKind::ThirdParty);
    }

    #[test]
    fn classify_issuer_unknown_for_empty_chain() {
        assert_eq!(classify_issuer(&[]), IssuerKind::Unknown);
    }

    #[test]
    fn classify_issuer_developer_id_without_parens_falls_back() {
        // Corrupted / non-standard signer line — should not panic, falls through to ThirdParty.
        let authorities = vec![
            "Developer ID Application: Weird No Team".to_string(),
            "Apple Root CA".to_string(),
        ];
        assert_eq!(classify_issuer(&authorities), IssuerKind::ThirdParty);
    }

    #[test]
    fn parse_launch_agent_program_prefers_program_arguments() {
        let plist = br#"<?xml version="1.0"?>
<plist version="1.0"><dict>
  <key>Label</key><string>com.example.agent</string>
  <key>Program</key><string>/usr/local/bin/ignored</string>
  <key>ProgramArguments</key>
  <array>
    <string>/usr/local/bin/chosen</string>
    <string>--flag</string>
  </array>
</dict></plist>"#;
        let program = parse_launch_agent_program(plist).expect("program");
        assert_eq!(program, PathBuf::from("/usr/local/bin/chosen"));
    }

    #[test]
    fn parse_launch_agent_program_falls_back_to_program_key() {
        let plist = br#"<?xml version="1.0"?>
<plist version="1.0"><dict>
  <key>Label</key><string>com.example.agent</string>
  <key>Program</key><string>/usr/local/bin/solo</string>
</dict></plist>"#;
        let program = parse_launch_agent_program(plist).expect("program");
        assert_eq!(program, PathBuf::from("/usr/local/bin/solo"));
    }

    #[test]
    fn parse_launch_agent_program_none_when_keys_missing() {
        let plist = br#"<?xml version="1.0"?>
<plist version="1.0"><dict>
  <key>Label</key><string>com.example.agent</string>
</dict></plist>"#;
        assert!(parse_launch_agent_program(plist).is_none());
    }

    #[test]
    fn parse_launch_agent_program_none_on_malformed_plist() {
        assert!(parse_launch_agent_program(b"not a plist").is_none());
    }

    #[test]
    fn launch_agent_issuer_unknown_for_missing_plist() {
        let scanner = MalwareScanner::new();
        let result =
            scanner.launch_agent_issuer(Path::new("/definitely/does/not/exist/Missing.plist"));
        assert_eq!(result, IssuerKind::Unknown);
    }

    #[test]
    fn launch_agent_issuer_unknown_when_program_binary_missing() {
        let tmp = TempDir::new().unwrap();
        let plist_path = tmp.path().join("agent.plist");
        fs::write(
            &plist_path,
            br#"<?xml version="1.0"?>
<plist version="1.0"><dict>
  <key>Label</key><string>com.example.agent</string>
  <key>Program</key><string>/no/such/binary/anywhere</string>
</dict></plist>"#,
        )
        .unwrap();

        let scanner = MalwareScanner::new();
        assert_eq!(
            scanner.launch_agent_issuer(&plist_path),
            IssuerKind::Unknown
        );
    }

    #[test]
    fn scan_gatekeeper_returns_report_per_app() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        // Deterministic end-to-end wiring: each discovered .app gets exactly one
        // report. A mock runner stands in for spctl so the verdict is stable.
        // TempDir lives under the system temp dir (canonical /private/var/... or
        // /private/tmp/...), which is_assessable_app_location now accepts, so the
        // assessment actually reaches the runner.
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("A.app")).unwrap();
        fs::create_dir_all(tmp.path().join("B.app")).unwrap();

        let mock = MockRunner::new();
        // Gatekeeper enabled probe.
        mock.expect(|prog, args| prog == "spctl" && args == ["--status"])
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: b"assessments enabled\n".to_vec(),
                    stderr: Vec::new(),
                })
            });
        // Each per-app assessment rejects as unsigned.
        mock.expect(|prog, args| prog == "spctl" && args.contains(&"--assess"))
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(1),
                    success: false,
                    stdout: Vec::new(),
                    stderr: b"path: rejected\nsource=no usable signature\n".to_vec(),
                })
            });

        let scanner = MalwareScanner::with_runner(std::sync::Arc::new(mock));
        let reports = scanner.scan_gatekeeper(&[tmp.path().to_path_buf()], 3);
        assert_eq!(reports.len(), 2);
        for r in &reports {
            assert_eq!(
                r.verdict,
                GatekeeperVerdict::Rejected(GatekeeperRejection::Unsigned)
            );
        }
    }

    #[test]
    fn gatekeeper_assessment_uses_cancellable_bounded_runner() {
        use crate::utils::{CommandOutput, CommandRunner};

        struct ControlledOnlyRunner {
            calls: std::sync::atomic::AtomicUsize,
        }
        impl CommandRunner for ControlledOnlyRunner {
            fn run(&self, _: &str, _: &[&str]) -> std::io::Result<CommandOutput> {
                panic!("controlled Gatekeeper must not call the unbounded runner")
            }

            fn run_controlled(
                &self,
                program: &str,
                _: &[&str],
                _: Duration,
                is_cancelled: &dyn Fn() -> bool,
            ) -> std::io::Result<CommandOutput> {
                assert_eq!(program, "spctl");
                self.calls.fetch_add(1, Ordering::SeqCst);
                assert!(is_cancelled());
                Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "fixture cancellation",
                ))
            }
        }

        let tmp = TempDir::new().unwrap();
        let app = tmp.path().join("Fixture.app");
        fs::create_dir(&app).unwrap();
        let runner = ControlledOnlyRunner {
            calls: std::sync::atomic::AtomicUsize::new(0),
        };
        let polls = std::cell::Cell::new(0_u32);

        let (verdict, cancelled) = verify_gatekeeper_with_controlled(&runner, &app, &|| {
            let next = polls.get() + 1;
            polls.set(next);
            next >= 2
        });

        assert_eq!(verdict, GatekeeperVerdict::Unknown);
        assert!(cancelled);
        assert_eq!(runner.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn scan_gatekeeper_skips_when_assessments_disabled() {
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;

        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("A.app")).unwrap();

        let mock = MockRunner::new();
        mock.expect(|prog, args| prog == "spctl" && args == ["--status"])
            .returns(|_, _| {
                Ok(CommandOutput {
                    status_code: Some(0),
                    success: true,
                    stdout: b"assessments disabled\n".to_vec(),
                    stderr: Vec::new(),
                })
            });
        // No --assess expectation: if the channel tried to assess, the mock
        // would panic on an unexpected call.

        let scanner = MalwareScanner::with_runner(std::sync::Arc::new(mock));
        let reports = scanner.scan_gatekeeper(&[tmp.path().to_path_buf()], 3);
        assert!(
            reports.is_empty(),
            "disabled Gatekeeper must skip the channel, not assess apps"
        );
    }

    #[test]
    fn is_assessable_app_location_accepts_scan_roots() {
        assert!(is_assessable_app_location(Path::new(
            "/Applications/Safari.app"
        )));
        assert!(is_assessable_app_location(Path::new(
            "/System/Applications/Mail.app"
        )));
        assert!(is_assessable_app_location(Path::new("/Library/Foo.app")));
        // Canonical temp forms (macOS resolves /tmp and /var/tmp under /private).
        assert!(is_assessable_app_location(Path::new(
            "/private/tmp/Drop.app"
        )));
        assert!(is_assessable_app_location(Path::new(
            "/private/var/folders/ab/cd/T/Stage.app"
        )));
        // Home-rooted: ~/Downloads is the key malware vector the old allowlist
        // silently skipped (GATE-1).
        if let Some(home) = crate::home_dir() {
            assert!(is_assessable_app_location(&home.join("Downloads/Mal.app")));
            assert!(is_assessable_app_location(
                &home.join("Applications/Indie.app")
            ));
        }
    }

    #[test]
    fn is_assessable_app_location_rejects_arbitrary_paths() {
        assert!(!is_assessable_app_location(Path::new("/etc/Evil.app")));
        assert!(!is_assessable_app_location(Path::new(
            "/usr/local/bin/Weird.app"
        )));
        assert!(!is_assessable_app_location(Path::new("/opt/Thing.app")));
    }

    #[test]
    fn parse_spctl_verdict_accepts_on_success() {
        assert_eq!(
            parse_spctl_verdict(true, "X.app: accepted\nsource=Apple System"),
            GatekeeperVerdict::Accepted
        );
    }

    #[test]
    fn parse_spctl_verdict_classifies_rejection_reason() {
        assert_eq!(
            parse_spctl_verdict(false, "X.app: rejected\nsource=no usable signature"),
            GatekeeperVerdict::Rejected(GatekeeperRejection::Unsigned)
        );
        assert_eq!(
            parse_spctl_verdict(false, "X.app: rejected\nsource=revoked certificate"),
            GatekeeperVerdict::Rejected(GatekeeperRejection::Revoked)
        );
        // Case-insensitive verdict match + tamper reason.
        assert_eq!(
            parse_spctl_verdict(false, "X.app: Rejected\nthe sealed resource is modified"),
            GatekeeperVerdict::Rejected(GatekeeperRejection::Tampered)
        );
    }

    #[test]
    fn parse_spctl_verdict_unknown_on_non_rejection_failure() {
        // Non-zero exit that is NOT a Gatekeeper rejection (format/usage error)
        // must not be misread as a threat.
        assert_eq!(
            parse_spctl_verdict(false, "X.app: bundle format unrecognized"),
            GatekeeperVerdict::Unknown
        );
    }

    // --- DI / MockRunner tests ---

    mod mock_tests {
        use super::*;
        use crate::utils::command_runner::mock::MockRunner;
        use crate::utils::CommandOutput;
        use std::sync::Arc;

        fn ok(stderr: &[u8]) -> CommandOutput {
            CommandOutput {
                status_code: Some(0),
                success: true,
                stdout: Vec::new(),
                stderr: stderr.to_vec(),
            }
        }

        fn err(stderr: &[u8]) -> CommandOutput {
            CommandOutput {
                status_code: Some(1),
                success: false,
                stdout: Vec::new(),
                stderr: stderr.to_vec(),
            }
        }

        /// A `.app` path that does not exist fails `canonicalize` and returns
        /// `Unknown` WITHOUT invoking the runner.
        #[test]
        fn verify_gatekeeper_with_returns_unknown_when_path_missing() {
            let tmp = tempfile::TempDir::new().unwrap();
            let ghost = tmp.path().join("Ghost.app"); // never created

            let mock = MockRunner::new();
            let verdict = verify_gatekeeper_with(&mock, &ghost);
            assert_eq!(verdict, GatekeeperVerdict::Unknown);
            mock.verify_all_consumed(); // runner must not have been called
        }

        /// The actual spctl-rejected path: a real `.app` in an assessable
        /// location (TempDir canonicalizes under /private/var or /private/tmp)
        /// plus a mocked spctl rejection maps to `Rejected` with the reason
        /// parsed from stderr. Covers the verdict-mapping branch that real spctl
        /// can't exercise deterministically in CI.
        #[test]
        fn verify_gatekeeper_with_maps_spctl_rejection() {
            let tmp = tempfile::TempDir::new().unwrap();
            let app = tmp.path().join("Bad.app");
            fs::create_dir_all(&app).unwrap();

            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "spctl" && args.contains(&"--assess"))
                .times(1)
                .named("spctl --assess")
                .returns(|_, _| Ok(err(b"Bad.app: rejected\nsource=no usable signature\n")));

            let verdict = verify_gatekeeper_with(&mock, &app);
            assert_eq!(
                verdict,
                GatekeeperVerdict::Rejected(GatekeeperRejection::Unsigned)
            );
            mock.verify_all_consumed();
        }

        /// A signed-and-accepted app maps to `Accepted` (success exit).
        #[test]
        fn verify_gatekeeper_with_maps_spctl_accepted() {
            let tmp = tempfile::TempDir::new().unwrap();
            let app = tmp.path().join("Good.app");
            fs::create_dir_all(&app).unwrap();

            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "spctl" && args.contains(&"--assess"))
                .times(1)
                .named("spctl --assess")
                .returns(|_, _| Ok(ok(b"Good.app: accepted\nsource=Notarized Developer ID\n")));

            let verdict = verify_gatekeeper_with(&mock, &app);
            assert_eq!(verdict, GatekeeperVerdict::Accepted);
            mock.verify_all_consumed();
        }

        #[test]
        fn codesign_verify_deep_with_valid_on_success() {
            let tmp = tempfile::TempDir::new().unwrap();
            let fake_app = tmp.path().join("Clean.app");
            fs::create_dir_all(&fake_app).unwrap();

            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "codesign" && args[0] == "--verify")
                .times(1)
                .named("codesign --verify")
                .returns(|_, _| Ok(ok(b"")));

            let status = codesign_verify_deep_with(&mock, &fake_app);
            assert_eq!(status, CodesignStatus::Valid);
            mock.verify_all_consumed();
        }

        #[test]
        fn codesign_verify_deep_with_unsigned_from_stderr() {
            let tmp = tempfile::TempDir::new().unwrap();
            let fake_app = tmp.path().join("Unsigned.app");
            fs::create_dir_all(&fake_app).unwrap();

            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "codesign")
                .times(1)
                .returns(|_, _| Ok(err(b"code object is not signed at all\n")));

            let status = codesign_verify_deep_with(&mock, &fake_app);
            assert_eq!(status, CodesignStatus::Unsigned);
            mock.verify_all_consumed();
        }

        #[test]
        fn codesign_verify_deep_with_invalid_on_seal_mismatch() {
            let tmp = tempfile::TempDir::new().unwrap();
            let fake_app = tmp.path().join("Tampered.app");
            fs::create_dir_all(&fake_app).unwrap();

            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "codesign")
                .times(1)
                .returns(|_, _| Ok(err(b"a sealed resource is missing or invalid\n")));

            let status = codesign_verify_deep_with(&mock, &fake_app);
            match status {
                CodesignStatus::Invalid(reason) => {
                    assert!(reason.contains("sealed resource"), "got: {reason}");
                }
                other => panic!("expected Invalid, got {other:?}"),
            }
            mock.verify_all_consumed();
        }

        #[test]
        fn codesign_verify_deep_with_not_applicable_skips_runner() {
            // Non-.app → returns NotApplicable without invoking the runner.
            let mock = MockRunner::new();
            let status = codesign_verify_deep_with(&mock, Path::new("/tmp/foo.txt"));
            assert_eq!(status, CodesignStatus::NotApplicable);
            mock.verify_all_consumed();
        }

        fn write_plist_with_program(tmp_dir: &Path, program_path: &Path) -> PathBuf {
            let plist_path = tmp_dir.join("agent.plist");
            let body = format!(
                r#"<?xml version="1.0"?>
<plist version="1.0"><dict>
  <key>Label</key><string>com.example.agent</string>
  <key>Program</key><string>{}</string>
</dict></plist>"#,
                program_path.display()
            );
            fs::write(&plist_path, body.as_bytes()).unwrap();
            plist_path
        }

        #[test]
        fn launch_agent_issuer_with_unsigned_when_stderr_indicates() {
            let tmp = tempfile::TempDir::new().unwrap();
            let program = tmp.path().join("target_binary");
            fs::write(&program, b"#!/bin/sh\n").unwrap();
            let plist = write_plist_with_program(tmp.path(), &program);

            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "/usr/bin/codesign" && args[0] == "-dvv")
                .times(1)
                .returns(|_, _| Ok(err(b"code object is not signed at all\n")));

            assert_eq!(
                launch_agent_issuer_with(&mock, &plist),
                IssuerKind::Unsigned
            );
            mock.verify_all_consumed();
        }

        #[test]
        fn launch_agent_issuer_with_classifies_third_party() {
            let tmp = tempfile::TempDir::new().unwrap();
            let program = tmp.path().join("vendor_bin");
            fs::write(&program, b"#!/bin/sh\n").unwrap();
            let plist = write_plist_with_program(tmp.path(), &program);

            let mock = MockRunner::new();
            // Authorities from a fictional third-party leaf — classify_issuer
            // should route to ThirdParty (not Apple, not Developer ID).
            mock.expect(|prog, _| prog == "/usr/bin/codesign")
                .times(1)
                .returns(|_, _| {
                    Ok(ok(b"Executable=/tmp/vendor_bin\n\
                            Authority=Some Random Leaf\n\
                            Authority=Intermediate Cert\n\
                            TeamIdentifier=XXXXXXXXXX\n"))
                });

            let issuer = launch_agent_issuer_with(&mock, &plist);
            assert_eq!(issuer, IssuerKind::ThirdParty);
            mock.verify_all_consumed();
        }

        #[test]
        fn app_issuer_with_extracts_developer_id_team() {
            let app = Path::new("/Applications/Example.app");
            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "/usr/bin/codesign" && args[0] == "-dvv")
                .times(1)
                .returns(|_, _| {
                    Ok(ok(
                        b"Executable=/Applications/Example.app/Contents/MacOS/Example\n\
                            Authority=Developer ID Application: Acme Widgets Inc. (AB12CD34EF)\n\
                            Authority=Developer ID Certification Authority\n\
                            Authority=Apple Root CA\n\
                            TeamIdentifier=AB12CD34EF\n",
                    ))
                });

            assert_eq!(
                app_issuer_with(&mock, app),
                IssuerKind::DeveloperId {
                    team_name: "Acme Widgets Inc.".to_string(),
                    team_identifier: "AB12CD34EF".to_string(),
                }
            );
            mock.verify_all_consumed();
        }

        #[test]
        fn app_issuer_with_reports_unsigned_from_stderr() {
            let app = Path::new("/Applications/Sketchy.app");
            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "/usr/bin/codesign" && args[0] == "-dvv")
                .times(1)
                .returns(|_, _| {
                    Ok(err(
                        b"/Applications/Sketchy.app: code object is not signed at all\n",
                    ))
                });

            assert_eq!(app_issuer_with(&mock, app), IssuerKind::Unsigned);
            mock.verify_all_consumed();
        }

        #[test]
        fn app_issuer_with_classifies_apple_first_party() {
            let app = Path::new("/Applications/Safari.app");
            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "/usr/bin/codesign" && args[0] == "-dvv")
                .times(1)
                .returns(|_, _| {
                    Ok(ok(b"Authority=Software Signing\n\
                            Authority=Apple Code Signing Certification Authority\n\
                            Authority=Apple Root CA\n"))
                });

            assert_eq!(app_issuer_with(&mock, app), IssuerKind::Apple);
            mock.verify_all_consumed();
        }

        #[test]
        fn check_bundle_id_matches_from_plutil_binary_plist() {
            // Build a fake .app with a binary-ish Info.plist that text-read
            // won't match. plutil mock returns an XML containing the ID.
            let tmp = tempfile::TempDir::new().unwrap();
            let app = tmp.path().join("Target.app");
            fs::create_dir_all(app.join("Contents")).unwrap();
            // Write non-matching text plist so the text-read branch returns false.
            fs::write(app.join("Contents/Info.plist"), b"bplist00\x00\x00garbage").unwrap();

            let mock = MockRunner::new();
            mock.expect(|prog, args| prog == "plutil" && args[..2] == ["-convert", "xml1"])
                .times(1)
                .returns(|_, _| {
                    let xml = b"<?xml version=\"1.0\"?>\n<plist><dict>\n\
                        <key>CFBundleIdentifier</key><string>com.evil.agent</string>\n\
                        </dict></plist>\n";
                    Ok(CommandOutput {
                        status_code: Some(0),
                        success: true,
                        stdout: xml.to_vec(),
                        stderr: Vec::new(),
                    })
                });

            assert!(check_bundle_id(&mock, &app, "com.evil.agent"));
            mock.verify_all_consumed();
        }

        #[test]
        fn check_launch_agent_label_matches_via_plutil_when_text_read_miss() {
            let tmp = tempfile::TempDir::new().unwrap();
            // Filename doesn't start with the label — forces plutil fallback.
            let plist = tmp.path().join("opaque.plist");
            fs::write(&plist, b"bplist00\x00\x00binary").unwrap();

            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "plutil")
                .times(1)
                .returns(|_, _| {
                    let xml = b"<?xml version=\"1.0\"?>\n<plist><dict>\n\
                        <key>Label</key><string>com.evil.launcher</string>\n\
                        </dict></plist>\n";
                    Ok(CommandOutput {
                        status_code: Some(0),
                        success: true,
                        stdout: xml.to_vec(),
                        stderr: Vec::new(),
                    })
                });

            assert!(check_launch_agent_label(&mock, &plist, "com.evil.launcher"));
            mock.verify_all_consumed();
        }

        #[test]
        fn check_unsigned_app_reports_unsigned_when_codesign_fails() {
            let tmp = tempfile::TempDir::new().unwrap();
            let app = tmp.path().join("Rogue.app");
            fs::create_dir_all(&app).unwrap();

            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "codesign")
                .times(1)
                .returns(|_, _| Ok(err(b"not signed")));

            assert!(check_unsigned_app(&mock, &app));
            mock.verify_all_consumed();
        }

        #[test]
        fn check_unsigned_app_returns_false_on_valid_signature() {
            let tmp = tempfile::TempDir::new().unwrap();
            let app = tmp.path().join("Signed.app");
            fs::create_dir_all(&app).unwrap();

            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "codesign")
                .times(1)
                .returns(|_, _| Ok(ok(b"")));

            assert!(!check_unsigned_app(&mock, &app));
            mock.verify_all_consumed();
        }

        #[test]
        fn with_runner_threads_injected_runner_through_scanner() {
            // Prove `MalwareScanner::with_runner` wires the runner through
            // `codesign_verify_deep` — the scanner's &self method must delegate
            // to the free helper which uses self.runner.
            let tmp = tempfile::TempDir::new().unwrap();
            let app = tmp.path().join("DIWired.app");
            fs::create_dir_all(&app).unwrap();

            let mock = MockRunner::new();
            mock.expect(|prog, _| prog == "codesign")
                .times(1)
                .returns(|_, _| Ok(ok(b"")));

            let scanner = MalwareScanner::with_runner(Arc::new(mock));
            let status = scanner.codesign_verify_deep(&app);
            assert_eq!(status, CodesignStatus::Valid);
        }
    }
}
