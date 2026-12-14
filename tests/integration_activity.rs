//! Integration regression: raw-path EmptyTrash cleanup must be rejected.

use emerald_core::activity::ActivityLog;
use emerald_core::ffi::{
    CancellationToken, EmeraldEngine, FfiCleanupOptions, FfiFeature, FfiProgressCallback,
    FfiProgressInfo,
};
use tempfile::TempDir;

struct NoopCallback;

impl FfiProgressCallback for NoopCallback {
    fn on_progress(&self, _progress: FfiProgressInfo) {}
}

#[test]
fn raw_empty_trash_path_is_rejected_without_activity() {
    let sandbox = TempDir::new().unwrap();
    let log_path = sandbox.path().join("activity.jsonl");
    let candidate = sandbox.path().join("not-a-trash-entry.cache");
    std::fs::write(&candidate, b"must-not-be-touched").unwrap();
    // SAFETY: single-test binary; this process owns the log override.
    std::env::set_var("EMERALD_ACTIVITY_LOG", &log_path);

    let log = ActivityLog::with_path(log_path.clone());
    let engine = EmeraldEngine::new();

    let result = engine.cleanup_with_progress(
        vec![candidate.to_string_lossy().into_owned()],
        FfiCleanupOptions {
            use_trash: false,
            secure_delete: false,
            force: false,
            dry_run: false,
        },
        FfiFeature::EmptyTrash,
        Box::new(NoopCallback),
        &CancellationToken::new(),
    );
    let error = result.expect_err("EmptyTrash must require typed trash authority");
    assert!(error.to_string().contains("typed authority"));
    assert!(
        candidate.exists(),
        "rejected raw path must remain untouched"
    );
    assert!(
        log.all().is_empty(),
        "rejected cleanup must not record activity"
    );

    std::env::remove_var("EMERALD_ACTIVITY_LOG");
}
