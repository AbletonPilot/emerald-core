//! Integration lock for the FFI cleanup trust boundary.
//!
//! Dry-run changes reporting, not authorization: callers still need a fresh
//! scan-installed preview and cannot submit an arbitrary raw path.

use std::sync::Arc;

use emerald_core::ffi::{
    CancellationToken, EmeraldEngine, EmeraldError, FfiCleanupOptions, FfiFeature,
    FfiProgressCallback, FfiProgressInfo,
};

struct NoopCallback;

impl FfiProgressCallback for NoopCallback {
    fn on_progress(&self, _progress: FfiProgressInfo) {}
}

#[test]
fn cleanup_with_progress_dry_run_rejects_a_raw_path_without_scan_preview() {
    let temp_dir = tempfile::tempdir().unwrap();
    let test_file = temp_dir.path().join("test.txt");
    std::fs::write(&test_file, b"test content").unwrap();
    let canonical = std::fs::canonicalize(&test_file).unwrap();
    let engine = EmeraldEngine::new();
    let options = FfiCleanupOptions {
        use_trash: false,
        secure_delete: false,
        force: false,
        dry_run: true,
    };

    let result = engine.cleanup_with_progress(
        vec![canonical.display().to_string()],
        options,
        FfiFeature::EmptyTrash,
        Box::new(NoopCallback),
        Arc::new(CancellationToken::new()).as_ref(),
    );

    assert!(
        matches!(result, Err(EmeraldError::PermissionDenied { .. })),
        "dry-run must not create raw-path authority"
    );
    assert!(canonical.exists(), "rejected raw path must not be mutated");
}
