#![cfg(test)]

//! AI Workspace cleanup on synthetic session stores in a temporary folder: what may go to the
//! Trash and everything that must stay. No real `~/.claude`, `~/.codex` or editor folder is read.

use super::*;
use crate::ffi::types::{FfiDevProjectRefusal, FfiDevProjectReview};
use std::fs;
use std::time::{Duration, SystemTime};

struct Quiet;
impl FfiProgressCallback for Quiet {
    fn on_progress(&self, _: FfiProgressInfo) {}
}

const TWO_HOURS: u64 = 2 * 60 * 60;
const APP: &str = "projects/-Users-me-app";
/// Claude names a session (and its subagents' folder) by the session id.
const S1: &str = "0b6f3c3e-1d2a-4c5b-9e7f-1a2b3c4d5e6f";
const STORAGE: &str = "Application Support/Code/User/workspaceStorage";

/// Sets `path` and everything under it to `seconds` ago, children first (writing a child
/// changes its folder's time).
fn age(path: &Path, seconds: u64) {
    let when = SystemTime::now() - Duration::from_secs(seconds);
    let metadata = fs::symlink_metadata(path).unwrap();
    if metadata.is_symlink() {
        return;
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            age(&entry.unwrap().path(), seconds);
        }
    }
    fs::File::open(path).unwrap().set_modified(when).unwrap();
}

struct Fixture {
    _temp: tempfile::TempDir,
    engine: EmeraldEngine,
    authority: String,
    root: PathBuf,
    trash: PathBuf,
}

impl Fixture {
    /// `files` under a chosen folder named `root_name`, last written two hours ago.
    fn new(root_name: &str, files: &[&str]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(root_name);
        fs::create_dir(&root).unwrap();
        for relative in files {
            let path = root.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"{\"type\":\"line\"}\n").unwrap();
        }
        age(&root, TWO_HOURS);
        let trash = temp.path().join("FixtureTrash");
        fs::create_dir(&trash).unwrap();
        let root = root.canonicalize().unwrap();
        // The App Store engine keeps this test's exclusion list in its own file.
        #[cfg(feature = "app-store")]
        let engine =
            EmeraldEngine::with_exclusion_store_for_tests(temp.path().join("exclusions.json"));
        #[cfg(not(feature = "app-store"))]
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap()
            .authority_id;
        Self {
            _temp: temp,
            engine,
            authority,
            root,
            trash,
        }
    }

    fn claude() -> Self {
        Self::new(
            ".claude",
            &[
                &format!("{APP}/{S1}.jsonl"),
                &format!("{APP}/{S1}/subagents/agent-a.jsonl"),
                &format!("{APP}/s2.jsonl"),
                &format!("{APP}/memory/MEMORY.md"),
                "settings.json",
                ".credentials.json",
            ],
        )
    }

    fn codex() -> Self {
        Self::new(
            ".codex",
            &[
                "sessions/2026/01/02/rollout-a.jsonl",
                "sessions/2026/01/02/rollout-a.jsonl.zst",
                "sessions/2026/01/03/rollout-b.jsonl.zst",
                "archived_sessions/rollout-c.jsonl",
                "auth.json",
                "config.toml",
                "history.jsonl",
            ],
        )
    }

    fn library() -> Self {
        Self::new(
            "Library",
            &[
                &format!("{STORAGE}/h1/workspace.json"),
                &format!("{STORAGE}/h1/chatSessions/one.json"),
                &format!("{STORAGE}/h2/state.vscdb"),
                "Application Support/Code/User/settings.json",
                "Application Support/Cursor/User/workspaceStorage/c1/workspace.json",
            ],
        )
    }

    fn review(&self, tool: FfiAiTool, requests: &[&str]) -> FfiDevProjectReview {
        self.engine
            .review_ai_workspace_cleanup_selected_root(
                self.authority.clone(),
                tool,
                requests.iter().map(|request| request.to_string()).collect(),
                Box::new(Quiet),
                &CancellationToken::new(),
            )
            .unwrap()
    }

    fn clean(
        &self,
        review: &FfiDevProjectReview,
        ids: Vec<String>,
    ) -> Result<FfiSystemJunkCleanupResult, EmeraldError> {
        {
            self.engine.cleanup_ai_workspace_inner(
                self.authority.clone(),
                review.review_id.clone(),
                ids,
                Box::new(Quiet),
                &CancellationToken::new(),
                Some(&self.trash),
            )
        }
    }

    fn trashed(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.trash)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

fn ids(review: &FfiDevProjectReview) -> Vec<String> {
    review
        .entries
        .iter()
        .filter_map(|entry| entry.candidate_id.clone())
        .collect()
}

fn refusals(review: &FfiDevProjectReview) -> Vec<Option<FfiDevProjectRefusal>> {
    review.entries.iter().map(|entry| entry.refusal).collect()
}

#[test]
fn a_claude_session_goes_to_the_trash_with_its_subagents_and_nothing_else() {
    let fixture = Fixture::claude();
    let review = fixture.review(FfiAiTool::ClaudeCode, &[&format!("{APP}/{S1}.jsonl")]);
    assert_eq!(refusals(&review), vec![None]);
    assert!(review.cleanup_available);
    // Conversations are the user's own: never deleted at once.
    assert!(!review.entries[0].deletes_at_once);
    assert_eq!(review.entries[0].logical_size, 2 * 16);

    let receipt = fixture.clean(&review, ids(&review)).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert!(!fixture.root.join(format!("{APP}/{S1}.jsonl")).exists());
    assert!(!fixture.root.join(format!("{APP}/{S1}")).exists());
    assert_eq!(
        fixture.trashed(),
        vec![S1.to_string(), format!("{S1}.jsonl")]
    );
    for kept in [
        &format!("{APP}/s2.jsonl"),
        &format!("{APP}/memory/MEMORY.md"),
        "settings.json",
        ".credentials.json",
    ] {
        assert!(fixture.root.join(kept).exists(), "{kept} must stay");
    }
    // The review is consumed: the confirmation cannot be replayed.
    assert!(fixture.clean(&review, ids(&review)).is_err());
}

#[test]
fn login_and_settings_files_and_anything_outside_a_session_store_are_refused() {
    let fixture = Fixture::claude();
    let review = fixture.review(
        FfiAiTool::ClaudeCode,
        &[
            "settings.json",
            ".credentials.json",
            "projects",
            APP,
            &format!("{APP}/memory/MEMORY.md"),
            &format!("{APP}/{S1}"),
            &format!("{APP}/{S1}/subagents/agent-a.jsonl"),
            "projects/../settings.json",
            "/etc/hosts",
            "",
        ],
    );
    assert!(
        refusals(&review).iter().all(Option::is_some),
        "{:?}",
        refusals(&review)
    );
    assert!(!review.cleanup_available);

    let fixture = Fixture::codex();
    let review = fixture.review(
        FfiAiTool::Codex,
        &[
            "auth.json",
            "config.toml",
            "history.jsonl",
            "sessions",
            "sessions/2026",
            "sessions/../auth.json",
        ],
    );
    assert!(
        refusals(&review).iter().all(Option::is_some),
        "{:?}",
        refusals(&review)
    );
    // A session path asked for under the wrong tool is not a session of that tool.
    let review = fixture.review(
        FfiAiTool::ClaudeCode,
        &["sessions/2026/01/02/rollout-a.jsonl"],
    );
    assert_eq!(
        refusals(&review),
        vec![Some(FfiDevProjectRefusal::NotAllowed)]
    );
    for kept in ["auth.json", "config.toml", "history.jsonl"] {
        assert!(fixture.root.join(kept).exists());
    }
}

#[test]
fn a_session_written_in_the_last_hour_is_refused_as_in_use() {
    let fixture = Fixture::claude();
    fs::write(fixture.root.join(format!("{APP}/s2.jsonl")), b"fresh\n").unwrap();
    // A subagent still writing makes its whole session in use.
    fs::write(
        fixture
            .root
            .join(format!("{APP}/{S1}/subagents/agent-a.jsonl")),
        b"fresh\n",
    )
    .unwrap();
    let review = fixture.review(
        FfiAiTool::ClaudeCode,
        &[&format!("{APP}/{S1}.jsonl"), &format!("{APP}/s2.jsonl")],
    );
    assert_eq!(
        refusals(&review),
        vec![
            Some(FfiDevProjectRefusal::InUse),
            Some(FfiDevProjectRefusal::InUse)
        ]
    );
    assert!(!review.cleanup_available);
}

#[test]
fn a_session_that_changes_after_review_is_not_moved() {
    let fixture = Fixture::claude();
    // The session file itself grows: refused before anything moves.
    let review = fixture.review(FfiAiTool::ClaudeCode, &[&format!("{APP}/s2.jsonl")]);
    assert_eq!(refusals(&review), vec![None]);
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(fixture.root.join(format!("{APP}/s2.jsonl")))
        .unwrap();
    std::io::Write::write_all(&mut file, b"{\"more\":1}\n").unwrap();
    assert!(fixture.clean(&review, ids(&review)).is_err());
    assert!(fixture.root.join(format!("{APP}/s2.jsonl")).exists());

    // A subagent file inside the session folder is rewritten: the folder is not moved.
    let review = fixture.review(FfiAiTool::ClaudeCode, &[&format!("{APP}/{S1}.jsonl")]);
    assert_eq!(refusals(&review), vec![None]);
    let agent = fixture
        .root
        .join(format!("{APP}/{S1}/subagents/agent-a.jsonl"));
    fs::write(&agent, b"{\"type\":\"LINE\"}\n").unwrap();
    age(&agent, TWO_HOURS);
    if let Ok(receipt) = fixture.clean(&review, ids(&review)) {
        assert_ne!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    }
    assert!(agent.exists());
    // Never half a record: the session file stays with its folder.
    assert!(fixture.root.join(format!("{APP}/{S1}.jsonl")).exists());
    assert!(fixture.trashed().is_empty(), "{:?}", fixture.trashed());
}

/// Login and settings file names are refused inside a record's folder too, not only as the
/// requested path.
#[test]
fn a_folder_holding_a_login_or_settings_file_is_refused_whole() {
    let fixture = Fixture::claude();
    let secret = fixture.root.join(format!("{APP}/{S1}/auth.json"));
    fs::write(&secret, b"{}").unwrap();
    age(&fixture.root.join(format!("{APP}/{S1}")), TWO_HOURS);
    let review = fixture.review(FfiAiTool::ClaudeCode, &[&format!("{APP}/{S1}.jsonl")]);
    assert_eq!(
        refusals(&review),
        vec![Some(FfiDevProjectRefusal::Protected)]
    );

    let fixture = Fixture::library();
    let settings = fixture.root.join(format!("{STORAGE}/h1/settings.json"));
    fs::write(&settings, b"{}").unwrap();
    age(&fixture.root.join(format!("{STORAGE}/h1")), TWO_HOURS);
    let review = fixture.review(FfiAiTool::VsCode, &[&format!("{STORAGE}/h1")]);
    assert_eq!(
        refusals(&review),
        vec![Some(FfiDevProjectRefusal::Protected)]
    );
}

/// A same-named folder goes with a session only when the file is a session id: Claude's own
/// `memory/` folder never goes with a file that happens to be named `memory.jsonl`.
#[test]
fn only_a_session_ids_own_folder_goes_with_it() {
    let fixture = Fixture::claude();
    fs::write(fixture.root.join(format!("{APP}/memory.jsonl")), b"{}\n").unwrap();
    age(&fixture.root.join(APP), TWO_HOURS);
    let review = fixture.review(FfiAiTool::ClaudeCode, &[&format!("{APP}/memory.jsonl")]);
    assert_eq!(refusals(&review), vec![None]);
    fixture.clean(&review, ids(&review)).unwrap();
    assert_eq!(fixture.trashed(), vec!["memory.jsonl"]);
    assert!(fixture
        .root
        .join(format!("{APP}/memory/MEMORY.md"))
        .exists());
}

/// Codex keeps sessions as `rollout-…` files; any other file in its store is not a session.
#[test]
fn a_codex_file_that_is_not_a_rollout_is_refused() {
    let fixture = Fixture::codex();
    fs::write(
        fixture.root.join("sessions/2026/01/02/notes.jsonl"),
        b"{}\n",
    )
    .unwrap();
    age(&fixture.root.join("sessions"), TWO_HOURS);
    let review = fixture.review(FfiAiTool::Codex, &["sessions/2026/01/02/notes.jsonl"]);
    assert_eq!(
        refusals(&review),
        vec![Some(FfiDevProjectRefusal::NotAllowed)]
    );
}

#[test]
fn codex_rollouts_go_with_their_compressed_twin_and_settings_stay() {
    let fixture = Fixture::codex();
    let review = fixture.review(
        FfiAiTool::Codex,
        &[
            "sessions/2026/01/02/rollout-a.jsonl",
            "sessions/2026/01/03/rollout-b.jsonl.zst",
            "archived_sessions/rollout-c.jsonl",
        ],
    );
    assert_eq!(refusals(&review), vec![None, None, None]);
    let receipt = fixture.clean(&review, ids(&review)).unwrap();
    assert_eq!(receipt.terminal, FfiSystemJunkCleanupTerminal::Completed);
    assert_eq!(
        fixture.trashed(),
        vec![
            "rollout-a.jsonl",
            "rollout-a.jsonl.zst",
            "rollout-b.jsonl.zst",
            "rollout-c.jsonl"
        ]
    );
    for kept in ["auth.json", "config.toml", "history.jsonl"] {
        assert!(fixture.root.join(kept).exists());
    }
}

#[test]
fn an_editor_workspace_needs_its_own_app_folder_and_its_workspace_json() {
    let fixture = Fixture::library();
    let review = fixture.review(
        FfiAiTool::VsCode,
        &[
            &format!("{STORAGE}/h1"),
            &format!("{STORAGE}/h2"),
            STORAGE,
            "Application Support/Code/User/settings.json",
            "Application Support/Cursor/User/workspaceStorage/c1",
        ],
    );
    assert_eq!(refusals(&review)[0], None);
    assert!(refusals(&review)[1..].iter().all(Option::is_some));
    fixture.clean(&review, ids(&review)).unwrap();
    assert_eq!(fixture.trashed(), vec!["h1"]);
    assert!(fixture
        .root
        .join(format!("{STORAGE}/h2/state.vscdb"))
        .exists());
    assert!(fixture
        .root
        .join("Application Support/Code/User/settings.json")
        .exists());

    let review = fixture.review(
        FfiAiTool::Cursor,
        &["Application Support/Cursor/User/workspaceStorage/c1"],
    );
    assert_eq!(refusals(&review), vec![None]);
}

#[test]
fn links_are_never_followed_or_taken() {
    let fixture = Fixture::claude();
    let outside = fixture.root.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("note.jsonl"), b"keep\n").unwrap();
    std::os::unix::fs::symlink(
        outside.join("note.jsonl"),
        fixture.root.join(format!("{APP}/s3.jsonl")),
    )
    .unwrap();
    // A session whose own folder (named by its id) is a link elsewhere.
    let linked = "7c9e1f20-3b4a-4d5e-8f6a-0b1c2d3e4f5a";
    let session = fixture.root.join(format!("{APP}/{linked}.jsonl"));
    fs::write(&session, b"{}\n").unwrap();
    age(&session, TWO_HOURS);
    std::os::unix::fs::symlink(&outside, fixture.root.join(format!("{APP}/{linked}"))).unwrap();
    let review = fixture.review(
        FfiAiTool::ClaudeCode,
        &[&format!("{APP}/s3.jsonl"), &format!("{APP}/{linked}.jsonl")],
    );
    assert!(
        refusals(&review).iter().all(Option::is_some),
        "{:?}",
        refusals(&review)
    );
    assert!(outside.join("note.jsonl").exists());
}

#[cfg(feature = "app-store")]
#[test]
fn an_excluded_session_is_protected() {
    let fixture = Fixture::claude();
    fixture
        .engine
        .add_exclusion_path(
            fixture
                .root
                .join(format!("{APP}/s2.jsonl"))
                .display()
                .to_string(),
        )
        .unwrap();
    let review = fixture.review(FfiAiTool::ClaudeCode, &[&format!("{APP}/s2.jsonl")]);
    assert_eq!(
        refusals(&review),
        vec![Some(FfiDevProjectRefusal::Protected)]
    );
}
