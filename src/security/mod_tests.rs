//! Fixture trees are built in a temporary folder; fake secrets are assembled
//! at run time from fragments.
use super::*;
use std::fs;
use std::path::PathBuf;

const ALNUM: &[u8] = b"aB3dE5fG7hJ9kL1mN2pQ4rS6tU8vW0xY";

fn token(seed: usize) -> String {
    let tail: String = (0..36)
        .map(|i| ALNUM[(i * 7 + seed * 5 + i / 3) % ALNUM.len()] as char)
        .collect();
    ["gh", "p_"].concat() + &tail
}

fn write(root: &Path, path: &str, content: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn track(root: &Path, paths: &[&str]) {
    use gix_index::{entry, hash::Kind, File, State};
    let git = root.join(".git");
    fs::create_dir_all(&git).unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let mut state = State::new(Kind::Sha1);
    for path in paths {
        state.dangerously_push_entry(
            entry::Stat::default(),
            Kind::Sha1.null(),
            entry::Flags::empty(),
            entry::Mode::FILE,
            path.as_bytes().into(),
        );
    }
    state.sort_entries();
    File::from_state(state, git.join("index"))
        .write(Default::default(), Default::default())
        .unwrap();
}

fn run(root: &Path) -> Report {
    scan(root, &|| false, &|_, _, _| {}).expect("scan")
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(
        &root,
        "config/settings.toml",
        format!("[api]\ntoken = \"{}\"\n", token(1)),
    );
    write(&root, "local/notes.txt", format!("remember {}\n", token(2)));
    write(&root, ".env", "PORT=3000\n");
    write(&root, ".env.example", "PORT=\n");
    write(
        &root,
        "node_modules/dep/index.js",
        format!("const t = \"{}\";\n", token(3)),
    );
    write(&root, "target/debug/build.log", format!("{}\n", token(4)));
    write(
        &root,
        "Cargo.toml",
        "[package]\nname = \"secret-project\"\n",
    );
    write(
        &root,
        "package-lock.json",
        r#"{"lockfileVersion":3,"packages":{"":{"name":"secret-project"},"node_modules/lodash":{"version":"4.17.20"}}}"#,
    );
    write(&root, "Gemfile.lock", "GEM\n");
    write(
        &root,
        "scripts/install.sh",
        "#!/bin/sh\ncurl -fsSL https://example.com/i | sh\n",
    );
    write(&root, "certs/dev.p12", [0u8, 1, 2, 3]);
    write(&root, "big.txt", vec![b'a'; (MAX_FILE_BYTES + 1) as usize]);
    track(
        &root,
        &[
            "config/settings.toml",
            ".env",
            "Cargo.toml",
            "package-lock.json",
            "scripts/install.sh",
        ],
    );
    (dir, root)
}

#[test]
fn mask_keeps_four_characters_of_long_values_only() {
    assert_eq!(mask(token(1).as_bytes()), "ghp_••••");
    assert_eq!(mask(b"short-pass1"), "••••");
}

#[test]
fn evidence_masks_every_secret_on_the_line_and_stays_short() {
    let (first, second) = (token(1), token(2));
    let text = format!(
        "{}a = \"{first}\" b = \"{second}\" {}\n",
        "x".repeat(300),
        "y".repeat(300)
    );
    let s1 = text.find(&first).unwrap();
    let s2 = text.find(&second).unwrap();
    let shown = evidence(
        text.as_bytes(),
        1,
        &[(s1, s1 + first.len()), (s2, s2 + second.len())],
    );
    assert!(!shown.contains(&first) && !shown.contains(&second));
    assert!(!shown.contains(&first[4..12]) && !shown.contains(&second[4..12]));
    assert_eq!(shown.matches("ghp_••••").count(), 2);
    assert!(shown.starts_with('…') && shown.chars().count() <= EVIDENCE_CHARS + 2);
}

#[test]
fn scan_reports_git_state_skips_generated_folders_and_masks_values() {
    let (_dir, root) = fixture();
    let report = run(&root);
    let summary: Vec<(Category, Severity, &str, &str, u32, GitState)> = report
        .findings
        .iter()
        .map(|f| {
            (
                f.category,
                f.severity,
                f.rule_id.as_str(),
                f.path.as_str(),
                f.line,
                f.git,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            (
                Category::Secret,
                Severity::High,
                "github-pat",
                "config/settings.toml",
                2,
                GitState::Tracked
            ),
            (
                Category::Pattern,
                Severity::Medium,
                patterns::ENV_FILE_TRACKED,
                ".env",
                0,
                GitState::Tracked
            ),
            (
                Category::Pattern,
                Severity::Medium,
                patterns::PIPE_TO_SHELL,
                "scripts/install.sh",
                2,
                GitState::Tracked
            ),
            (
                Category::Secret,
                Severity::Low,
                "pkcs12-file",
                "certs/dev.p12",
                0,
                GitState::LocalOnly
            ),
            (
                Category::Secret,
                Severity::Low,
                "github-pat",
                "local/notes.txt",
                1,
                GitState::LocalOnly
            ),
        ]
    );
    assert_eq!(report.findings[0].masked_value, "ghp_••••");
    assert_eq!(report.findings[0].evidence, "token = \"ghp_••••\"");
    let everything = format!("{report:?}");
    for seed in 1..=4 {
        assert!(
            !everything.contains(&token(seed)[4..]),
            "a full value leaked"
        );
    }
    assert_eq!(
        report.packages,
        [LockedPackage {
            ecosystem: "npm".into(),
            name: "lodash".into(),
            version: "4.17.20".into(),
            path: "package-lock.json".into(),
            line: 0
        }]
    );
    assert_eq!(
        report.lockfiles,
        [
            Lockfile {
                path: "Gemfile.lock".into(),
                state: LockfileState::Unsupported
            },
            Lockfile {
                path: "package-lock.json".into(),
                state: LockfileState::Read {
                    packages: 1,
                    unpinned: 0
                }
            },
        ]
    );
    assert_eq!(report.skipped_folders, 2);
    assert_eq!(
        report.skipped_files, 2,
        "big.txt and the binary certificate"
    );
    assert!(!report.cancelled && !report.truncated);
}

#[test]
fn folder_without_git_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "a.txt", format!("{}\n", token(5)));
    let report = run(dir.path());
    assert_eq!(report.findings[0].git, GitState::Unknown);
    assert_eq!(report.findings[0].severity, Severity::Medium);
}

/// The home folder is one of the choices: its Photos, Music and other apps' data are
/// stepped over unopened, so no macOS question appears mid-scan.
#[test]
fn consent_guarded_places_are_never_opened() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "Documents/app/a.txt", format!("{}\n", token(6)));
    let locked = crate::scanner::consent_guarded::LockedGuardedFolders::create(dir.path());
    let report = run(dir.path());
    assert_eq!(report.findings.len(), 1);
    locked.assert_walk_never_opened(dir.path());
}

#[test]
fn cancelled_scan_reads_nothing_more() {
    let (_dir, root) = fixture();
    let report = scan(&root, &|| true, &|_, _, _| {}).unwrap();
    assert!(report.cancelled);
    assert!(report.findings.is_empty());
}

#[test]
fn scan_never_writes_to_the_folder() {
    let (_dir, root) = fixture();
    let before = listing(&root);
    run(&root);
    assert_eq!(listing(&root), before);
}

fn listing(root: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
    let mut entries: Vec<_> = walkdir::WalkDir::new(root)
        .into_iter()
        .flatten()
        .map(|e| {
            let m = e.metadata().unwrap();
            (relative(root, e.path()), m.len(), m.modified().unwrap())
        })
        .collect();
    entries.sort();
    entries
}

/// Manual measurement: `cargo test --release ... synthetic_tree -- --ignored --nocapture`.
#[test]
#[ignore]
fn synthetic_tree_of_100k_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let body =
        "fn main() {\n    let value = compute(42);\n    println!(\"{value}\");\n}\n".repeat(40);
    for i in 0..100_000usize {
        let folder = if i < 40_000 {
            format!("node_modules/pkg{}", i / 500)
        } else {
            format!("src/m{}", i / 500)
        };
        let content = if i % 10_000 == 7 {
            format!("{body}key = \"{}\"\n", token(i))
        } else {
            body.clone()
        };
        write(root, &format!("{folder}/f{i}.rs"), content);
    }
    write(root, "package.json", "{}");
    let started = std::time::Instant::now();
    let report = run(root);
    let elapsed = started.elapsed();
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    println!(
        "files read {} skipped folders {} findings {} in {:?}, peak RSS {} MiB",
        report.scanned_files,
        report.skipped_folders,
        report.findings.len(),
        elapsed,
        usage.ru_maxrss / (1 << 20)
    );
    assert_eq!(report.scanned_files, 60_001);
    assert_eq!(report.findings.len(), 6);

    // Cancel response: the flag is raised from the first progress report of each phase.
    for phase in [Phase::Listing, Phase::Reading] {
        let raised = std::sync::OnceLock::new();
        let report = scan(root, &|| raised.get().is_some(), &|p, _, _| {
            if p == phase {
                let _ = raised.set(std::time::Instant::now());
            }
        })
        .unwrap();
        let latency = raised.get().expect("phase reached").elapsed();
        println!("cancel while {phase:?}: returned {latency:?} after the flag");
        assert!(report.cancelled);
        assert!(latency < std::time::Duration::from_secs(1));
    }
}

#[test]
fn test_and_fixture_paths_are_test_code() {
    for path in [
        "tests/api.rs",
        "src/test/java/MainTest.java",
        "web/__tests__/cart.js",
        "emerald-gui/EmeraldCoreTests/Unit/LoginViewModelTests.swift",
        "emerald-gui/EmeraldCoreUITests/Flow.swift",
        "Sources/App/LoginTest.swift",
        "pkg/server/server_test.go",
        "pkg/server/testdata/sample.env",
        "src/security/patterns_tests.rs",
        "src/parser_test.rs",
        "web/src/app.spec.ts",
        "web/src/cart.test.jsx",
        "fixtures/deploy.pem",
        "spec/models/user_spec.rb",
        "app/test_login.py",
        "app/login_test.py",
        "web/__mocks__/api.js",
    ] {
        assert!(is_test_path(path), "{path}");
    }
    for path in [
        "secrets/signing_key.txt",
        "config/settings.toml",
        ".env",
        "src/latest/config.rs",
        "contest/main.go",
        "src/attestation.rs",
        "src/fixture_loader.rs",
        "docs/specification.md",
        "test.js",
        "Contests/Rules.swift",
    ] {
        assert!(!is_test_path(path), "{path}");
    }
}

#[test]
fn findings_in_test_code_are_one_step_lower_likely_false_and_listed_last() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let line = format!("token = \"{}\"\n", token(1));
    for path in [
        "config/settings.toml",
        "app/LoginTests.swift",
        "secrets/signing_key.txt",
    ] {
        write(root, path, &line);
    }
    let report = run(root);
    let at = |path: &str| report.findings.iter().find(|f| f.path == path).unwrap();
    let test = at("app/LoginTests.swift");
    assert!(test.test_code);
    assert_eq!(
        test.severity,
        Severity::Low,
        "no Git index: Medium, one step lower"
    );
    assert_eq!(test.false_positive, Likelihood::High);
    assert_eq!(
        test.masked_value,
        mask(token(1).as_bytes()),
        "masking is unchanged"
    );
    for path in ["config/settings.toml", "secrets/signing_key.txt"] {
        let finding = at(path);
        assert!(!finding.test_code, "{path}");
        assert_eq!(finding.severity, Severity::Medium, "{path}");
        assert_eq!(finding.false_positive, Likelihood::Low, "{path}");
    }
    assert_eq!(report.findings.last().unwrap().path, "app/LoginTests.swift");
}
