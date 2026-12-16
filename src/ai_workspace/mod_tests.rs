//! Synthetic session folders: the shapes of Claude Code and Codex files, with fake values.
//! Body fields hold `MARKER`, which must never reach a result.
use super::*;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;

const MARKER: &str = "BODY-MARKER-7f3a";

fn write(root: &Path, path: &str, content: impl AsRef<[u8]>) -> PathBuf {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, content).unwrap();
    path
}

fn claude_line(session: &str, cwd: &str) -> String {
    format!(
        r#"{{"type":"user","sessionId":"{session}","cwd":"{cwd}","timestamp":"2026-11-01T10:00:00.000Z","gitBranch":"main","version":"2.1.30","message":{{"role":"user","content":"{MARKER}"}}}}"#
    ) + "\n"
}

fn codex_meta(id: &str, cwd: &str) -> String {
    format!(
        r#"{{"timestamp":"2026-11-02T09:00:00.000Z","type":"session_meta","payload":{{"id":"{id}","timestamp":"2026-11-02T09:00:00.000Z","cwd":"{cwd}","originator":"codex_cli_rs","cli_version":"0.146.0","git":{{"branch":"feat/x","commit_hash":"abc"}},"base_instructions":{{"text":"{MARKER}"}}}}}}"#
    ) + "\n"
}

fn run(root: &Path, tool: Tool) -> Scan {
    scan(root, tool, &|| false, &|_| {}).expect("a session folder")
}

fn claude_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join(".claude/projects");
    let first = r#"{"type":"permission-mode","permissionMode":"default","sessionId":"s1"}"#
        .to_string()
        + "\n";
    write(
        &projects,
        "-work-shop/s1.jsonl",
        first + &claude_line("s1", "/work/shop"),
    );
    write(
        &projects,
        "-work-shop/s1/subagents/agent-a1.jsonl",
        claude_line("s1", "/work/shop"),
    );
    write(
        &projects,
        "-work-api/s2.jsonl",
        claude_line("s2", "/work/api"),
    );
    // Older builds named the folder `project`.
    write(
        &projects,
        "-work-old/s3.jsonl",
        r#"{"type":"user","sessionId":"s3","project":"/work/old","timestamp":"2026-10-01T08:00:00Z"}"#
            .to_string()
            + "\n",
    );
    write(&projects, "-work-bad/s4.jsonl", "not json\n\u{0}\u{1}");
    write(
        &projects,
        "-work-shop/journal.jsonl",
        claude_line("j", "/elsewhere"),
    );
    write(
        dir.path(),
        ".claude/settings.json",
        format!("{{\"k\":\"{MARKER}\"}}"),
    );
    dir
}

#[test]
fn claude_sessions_link_to_their_project_from_the_head_only() {
    let dir = claude_fixture();
    let scan = run(&dir.path().join(".claude"), Tool::ClaudeCode);
    let by_id = |id: &str| scan.sessions.iter().find(|s| s.id == id).unwrap();
    assert_eq!(scan.sessions.len(), 4, "journal.jsonl is not a session");
    let s1 = by_id("s1");
    assert_eq!(s1.project.as_deref(), Some("/work/shop"));
    assert_eq!(s1.branch.as_deref(), Some("main"));
    assert_eq!(s1.version.as_deref(), Some("2.1.30"));
    assert_eq!(s1.started, Some(1_793_527_200));
    assert_eq!(s1.subagent_files, 1);
    assert_eq!(
        s1.file, "projects/-work-shop/s1.jsonl",
        "relative to the chosen folder"
    );
    assert!(
        s1.bytes > claude_line("s1", "/work/shop").len() as u64,
        "subagent bytes count"
    );
    assert_eq!(by_id("s3").project.as_deref(), Some("/work/old"));
    assert_eq!(by_id("s4").project, None);
    assert_eq!(scan.unlinked, 1);
    assert!(!format!("{scan:?}").contains(MARKER));
}

#[test]
fn the_projects_folder_itself_can_be_chosen() {
    let dir = claude_fixture();
    let scan = run(&dir.path().join(".claude/projects"), Tool::ClaudeCode);
    assert_eq!(scan.sessions.len(), 4);
}

#[test]
fn a_cwd_after_the_head_limit_is_not_linked() {
    let dir = tempfile::tempdir().unwrap();
    let filler = r#"{"type":"progress"}"#.to_string() + "\n";
    write(
        dir.path(),
        "projects/-late/late.jsonl",
        filler.repeat(HEAD_LINES + 1) + &claude_line("late", "/work/late"),
    );
    let scan = run(dir.path(), Tool::ClaudeCode);
    assert_eq!(scan.sessions[0].project, None);
}

fn codex_fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let codex = dir.path().join(".codex");
    let day = "sessions/2026/11/02";
    write(
        &codex,
        &format!("{day}/rollout-2026-11-02T09-00-00-c1.jsonl"),
        codex_meta("c1", "/work/shop")
            + &format!("{{\"type\":\"response_item\",\"payload\":{{\"text\":\"{MARKER}\"}}}}\n"),
    );
    write(
        &codex,
        &format!("{day}/rollout-2026-11-02T10-00-00-c2.jsonl"),
        r#"{"timestamp":"2025-01-01T00:00:00Z","type":"response_item","payload":{}}"#.to_string()
            + "\n",
    );
    write(
        &codex,
        &format!("{day}/rollout-2026-10-20T10-00-00-c3.jsonl.zst"),
        [0x28u8, 0xb5, 0x2f, 0xfd, 0, 0],
    );
    write(
        &codex,
        "archived_sessions/rollout-2026-09-01T00-00-00-c4.jsonl",
        codex_meta("c4", "/work/api"),
    );
    write(&codex, "auth.json", format!("{{\"token\":\"{MARKER}\"}}"));
    write(
        &codex,
        "history.jsonl",
        format!("{{\"text\":\"{MARKER}\"}}\n"),
    );
    dir
}

#[test]
fn codex_sessions_link_from_the_first_line_session_meta() {
    let dir = codex_fixture();
    let scan = run(&dir.path().join(".codex"), Tool::Codex);
    assert_eq!(
        scan.sessions.len(),
        4,
        "history.jsonl and auth.json are not sessions"
    );
    let c1 = scan.sessions.iter().find(|s| s.id == "c1").unwrap();
    assert_eq!(c1.project.as_deref(), Some("/work/shop"));
    assert_eq!(c1.branch.as_deref(), Some("feat/x"));
    assert_eq!(c1.version.as_deref(), Some("0.146.0"));
    assert_eq!(c1.started, Some(1_793_610_000));
    assert!(
        scan.sessions.iter().any(|s| s.id == "c4"),
        "archived sessions count"
    );
    assert_eq!(scan.unlinked, 1, "no session_meta: not linked");
    assert_eq!((scan.compressed, scan.compressed_bytes), (1, 6));
    // A compressed rollout is listed by its name, size and time, never opened: it can be chosen
    // with the rest of Codex but names no project.
    let c3 = scan
        .sessions
        .iter()
        .find(|s| s.id == "rollout-2026-10-20T10-00-00-c3")
        .unwrap();
    assert_eq!(
        c3.file,
        "sessions/2026/11/02/rollout-2026-10-20T10-00-00-c3.jsonl.zst"
    );
    assert_eq!((c3.project.as_deref(), c3.bytes), (None, 6));
    assert!(!format!("{scan:?}").contains(MARKER));
}

#[test]
fn a_large_session_is_read_only_at_its_head() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        dir.path(),
        "sessions/2026/11/03/rollout-big.jsonl",
        codex_meta("big", "/work/big"),
    );
    let file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.set_len(64 * 1024 * 1024).unwrap();
    // The same first line behind spaces that run past the head: a reader that went on would
    // find its folder.
    write(
        dir.path(),
        "sessions/2026/11/03/rollout-far.jsonl",
        " ".repeat(HEAD_BYTES as usize + 1) + &codex_meta("far", "/work/far"),
    );
    let scan = run(dir.path(), Tool::Codex);
    let session = |name: &str| {
        scan.sessions
            .iter()
            .find(|s| s.file.ends_with(name))
            .unwrap()
    };
    assert_eq!(
        session("rollout-big.jsonl").project.as_deref(),
        Some("/work/big")
    );
    assert_eq!(session("rollout-big.jsonl").bytes, 64 * 1024 * 1024);
    assert_eq!(session("rollout-far.jsonl").project, None);
}

#[test]
fn a_folder_without_sessions_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "notes/readme.md", "hi");
    assert!(scan(dir.path(), Tool::ClaudeCode, &|| false, &|_| {}).is_err());
    assert!(scan(dir.path(), Tool::Codex, &|| false, &|_| {}).is_err());
}

fn snapshot(root: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime, Vec<u8>)> {
    let mut out: Vec<_> = walkdir::WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| {
            let meta = e.metadata().unwrap();
            let hash = Sha256::digest(fs::read(e.path()).unwrap()).to_vec();
            (
                e.path().to_path_buf(),
                meta.len(),
                meta.modified().unwrap(),
                hash,
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn scanning_writes_nothing() {
    let claude = claude_fixture();
    let codex = codex_fixture();
    let before = (snapshot(claude.path()), snapshot(codex.path()));
    run(&claude.path().join(".claude"), Tool::ClaudeCode);
    run(&codex.path().join(".codex"), Tool::Codex);
    assert_eq!(before, (snapshot(claude.path()), snapshot(codex.path())));
}

#[test]
fn cancelling_stops_before_reading() {
    let dir = codex_fixture();
    let scan = scan(&dir.path().join(".codex"), Tool::Codex, &|| true, &|_| {}).unwrap();
    assert!(scan.cancelled);
    assert!(scan.sessions.is_empty());
}

#[test]
fn projects_merge_tools_and_keep_unlinked_sessions_apart() {
    let claude = run(&claude_fixture().path().join(".claude"), Tool::ClaudeCode);
    let codex = run(&codex_fixture().path().join(".codex"), Tool::Codex);
    let sessions: Vec<Session> = claude.sessions.into_iter().chain(codex.sessions).collect();
    let projects = projects(&sessions);
    let shop = projects.iter().find(|p| p.path == "/work/shop").unwrap();
    assert_eq!(
        shop.usage
            .iter()
            .map(|u| (u.tool, u.conversations))
            .collect::<Vec<_>>(),
        [(Tool::ClaudeCode, 1), (Tool::Codex, 1)]
    );
    assert_eq!(shop.bytes, shop.usage.iter().map(|u| u.bytes).sum::<u64>());
    assert!(projects.iter().all(|p| !p.path.is_empty()));
    assert_eq!(
        projects.len(),
        3,
        "shop, api, old; unlinked sessions are not a project"
    );
}

/// Manual measurement: `cargo test --release --lib ai_workspace::tests::ten_thousand -- --ignored --nocapture`.
#[test]
#[ignore]
fn ten_thousand_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let body = format!(
        "{{\"type\":\"assistant\",\"message\":{{\"content\":\"{}\"}}}}\n",
        "x".repeat(2000)
    );
    for i in 0..10_000usize {
        let project = format!("/work/p{}", i % 400);
        if i % 2 == 0 {
            write(
                dir.path(),
                &format!(".claude/projects/-p{}/s{i}.jsonl", i % 400),
                claude_line(&format!("s{i}"), &project) + &body.repeat(20),
            );
        } else {
            write(
                dir.path(),
                &format!(
                    ".codex/sessions/2026/11/{:02}/rollout-{i}.jsonl",
                    i % 28 + 1
                ),
                codex_meta(&format!("c{i}"), &project) + &body.repeat(20),
            );
        }
    }
    let started = std::time::Instant::now();
    let claude = run(&dir.path().join(".claude"), Tool::ClaudeCode);
    let codex = run(&dir.path().join(".codex"), Tool::Codex);
    let all: Vec<Session> = claude.sessions.into_iter().chain(codex.sessions).collect();
    let projects = projects(&all);
    let elapsed = started.elapsed();
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    println!(
        "sessions {} projects {} in {:?}, peak RSS {} MiB",
        all.len(),
        projects.len(),
        elapsed,
        usage.ru_maxrss / (1 << 20)
    );
    assert_eq!(all.len(), 10_000);
    assert_eq!(projects.len(), 400);

    let raised = std::sync::OnceLock::new();
    let scan = scan(
        &dir.path().join(".codex"),
        Tool::Codex,
        &|| raised.get().is_some(),
        &|_| {
            let _ = raised.set(std::time::Instant::now());
        },
    )
    .unwrap();
    let latency = raised.get().expect("progress reported").elapsed();
    println!("cancel: returned {latency:?} after the flag");
    assert!(scan.cancelled);
    assert!(latency < std::time::Duration::from_secs(1));
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn age(path: &Path, seconds: u64) {
    let time = std::time::SystemTime::now() - std::time::Duration::from_secs(seconds);
    filetime::set_file_mtime(path, filetime::FileTime::from_system_time(time)).unwrap();
}

/// Stage45 (12/1 defect 2-5): one meaning of "session" for every screen — each record the scan
/// lists is one session, a Codex subagent run included (marked as one, never counted as zero).
#[test]
fn every_listed_record_counts_as_one_session() {
    let dir = codex_fixture();
    let codex = dir.path().join(".codex");
    write(
        &codex,
        "sessions/2026/11/02/rollout-2026-11-02T11-00-00-sub.jsonl",
        r#"{"timestamp":"2026-11-02T11:00:00.000Z","type":"session_meta","payload":{"id":"sub","parent_thread_id":"c1","timestamp":"2026-11-02T11:00:00.000Z","cwd":"/work/shop","cli_version":"0.146.0"}}"#
            .to_string()
            + "\n",
    );
    let scan = run(&codex, Tool::Codex);
    let sub = scan.sessions.iter().find(|s| s.id == "sub").unwrap();
    assert!(sub.subagent, "a subagent run is marked");
    assert_eq!(sub.conversations, 1, "and still counts as one session");
    assert!(scan
        .sessions
        .iter()
        .filter(|s| s.id != "sub")
        .all(|s| !s.subagent));
    let listed = scan
        .sessions
        .iter()
        .filter(|s| s.project.as_deref() == Some("/work/shop"))
        .count() as u32;
    let shop = projects(&scan.sessions)
        .into_iter()
        .find(|p| p.path == "/work/shop")
        .unwrap();
    assert_eq!(
        shop.usage[0].conversations, listed,
        "a project counts the sessions it lists"
    );
}

/// A session's size is what its cleanup moves: the review admits the same bytes the scan shows
/// (Claude: the whole `<id>/` folder; Codex: the compressed twin too).
#[test]
fn a_sessions_size_is_what_its_cleanup_moves() {
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join(".claude");
    let id = "0123abcd-0000-4000-8000-0000000000aa";
    write(
        &claude,
        &format!("projects/-work-shop/{id}.jsonl"),
        claude_line(id, "/work/shop"),
    );
    write(
        &claude,
        &format!("projects/-work-shop/{id}/subagents/agent-1.jsonl"),
        claude_line(id, "/work/shop"),
    );
    write(
        &claude,
        &format!("projects/-work-shop/{id}/tool-results/out.txt"),
        vec![b'x'; 5000],
    );
    let codex = dir.path().join(".codex");
    let rollout = "sessions/2026/11/02/rollout-2026-11-02T09-00-00-c1.jsonl";
    write(&codex, rollout, codex_meta("c1", "/work/shop"));
    write(&codex, &format!("{rollout}.zst"), vec![7_u8; 3000]);

    let later = now_secs() + 2 * cleanup::IN_USE_SECONDS;
    for (store, name, tool) in [
        (&claude, ".claude", Tool::ClaudeCode),
        (&codex, ".codex", Tool::Codex),
    ] {
        let scan = run(store, tool);
        assert_eq!(scan.sessions.len(), 1, "{tool:?}");
        let session = &scan.sessions[0];
        let root = fs::File::open(store).unwrap();
        let record = cleanup::admit(
            &root,
            std::ffi::OsStr::new(name),
            tool,
            &session.file,
            later,
            &mut || false,
        )
        .unwrap_or_else(|_| panic!("{tool:?} record admitted"));
        assert_eq!(
            session.bytes, record.bytes,
            "{tool:?}: scan and review measure the same files"
        );
    }
}

/// A session written in the last hour is marked in use by the scan, as the review refuses it;
/// an older one is not. The newest file of the record counts, its folder's contents too.
#[test]
fn a_session_written_in_the_last_hour_is_marked_in_use_by_the_scan() {
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join(".claude");
    let old = "0123abcd-0000-4000-8000-0000000000bb";
    let busy = "0123abcd-0000-4000-8000-0000000000cc";
    let old_file = write(
        &claude,
        &format!("projects/-work-a/{old}.jsonl"),
        claude_line(old, "/work/a"),
    );
    let busy_file = write(
        &claude,
        &format!("projects/-work-b/{busy}.jsonl"),
        claude_line(busy, "/work/b"),
    );
    let busy_inner = write(
        &claude,
        &format!("projects/-work-b/{busy}/subagents/agent-1.jsonl"),
        claude_line(busy, "/work/b"),
    );
    age(&old_file, 3 * 3600);
    age(&busy_file, 3 * 3600);
    age(&busy_inner, 60);
    let scan = run(&claude, Tool::ClaudeCode);
    let in_use = |id: &str| scan.sessions.iter().find(|s| s.id == id).unwrap().in_use;
    assert!(!in_use(old), "written three hours ago");
    assert!(
        in_use(busy),
        "a file inside its folder was written a minute ago"
    );
}
