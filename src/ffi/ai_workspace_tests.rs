use super::*;
use std::fs;

struct Quiet;
impl FfiProgressCallback for Quiet {
    fn on_progress(&self, _: FfiProgressInfo) {}
}

fn registered(
    files: &[(&str, &str)],
) -> (tempfile::TempDir, std::sync::Arc<EmeraldEngine>, String) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join(".codex");
    fs::create_dir_all(&root).unwrap();
    for (path, content) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let engine = std::sync::Arc::new(EmeraldEngine::new());
    let authority = engine
        .register_selected_root(root.canonicalize().unwrap().display().to_string())
        .unwrap()
        .authority_id;
    (temp, engine, authority)
}

#[test]
fn a_registered_codex_folder_crosses_ffi_and_groups_by_project() {
    let meta = r#"{"type":"session_meta","payload":{"id":"c1","cwd":"/work/shop","timestamp":"2026-11-02T09:00:00Z","cli_version":"0.146.0"}}"#;
    let (_temp, engine, authority) = registered(&[("sessions/2026/11/02/rollout-c1.jsonl", meta)]);
    let scan = engine
        .scan_ai_workspace_selected_root(
            authority,
            FfiAiTool::Codex,
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(scan.found_store);
    assert_eq!(scan.sessions[0].project.as_deref(), Some("/work/shop"));
    let projects = engine.ai_workspace_projects(scan.sessions);
    assert_eq!(projects[0].path, "/work/shop");
    assert_eq!(projects[0].usage[0].tool, FfiAiTool::Codex);
}

#[test]
fn a_folder_without_sessions_is_reported_not_failed() {
    let (_temp, engine, authority) = registered(&[("notes.txt", "hi")]);
    let scan = engine
        .scan_ai_workspace_selected_root(
            authority,
            FfiAiTool::ClaudeCode,
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(!scan.found_store);
}

#[test]
fn an_unknown_authority_is_denied() {
    let engine = EmeraldEngine::new();
    assert!(engine
        .scan_ai_workspace_selected_root(
            "nope".into(),
            FfiAiTool::Codex,
            Box::new(Quiet),
            &CancellationToken::new()
        )
        .is_err());
}
