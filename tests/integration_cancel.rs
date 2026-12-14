//! Integration tests for FFI scan cancellation and shared token semantics.
//!
//! Cleanup cancellation requires a private scan-bound preview. Its coverage is
//! colocated with `EmeraldEngine` unit tests, where that authority can be
//! installed without exposing a production raw-path or test-bypass API.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use emerald_core::ffi::{
    CancellationToken, EmeraldEngine, EmeraldError, FfiProgressCallback, FfiProgressInfo,
    FfiScanDepth, FfiScanTerminal,
};

#[cfg(not(feature = "app-store"))]
fn assert_cancelled_err(err: EmeraldError, needle: &str) {
    match err {
        EmeraldError::InternalError { msg } => {
            assert!(
                msg.to_lowercase().contains("cancel"),
                "expected cancelled-message error, got: {msg}"
            );
            assert!(
                msg.to_lowercase().contains(&needle.to_lowercase()),
                "error message did not include expected keyword {needle:?}: {msg}"
            );
        }
        other => panic!("expected InternalError with cancel message, got: {other:?}"),
    }
}

struct CountingCallback {
    count: Arc<AtomicU64>,
}

impl FfiProgressCallback for CountingCallback {
    fn on_progress(&self, _progress: FfiProgressInfo) {
        self.count.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn cancel_is_idempotent() {
    let token = CancellationToken::new();
    assert!(!token.is_cancelled());
    token.cancel();
    token.cancel();
    token.cancel();
    assert!(
        token.is_cancelled(),
        "idempotent cancel must not unset the flag"
    );
}

#[test]
fn cancel_is_visible_across_threads() {
    let token = Arc::new(CancellationToken::new());

    let reader_tokens: Vec<_> = (0..4).map(|_| Arc::clone(&token)).collect();
    let handles: Vec<_> = reader_tokens
        .into_iter()
        .map(|token| {
            thread::spawn(move || {
                let start = Instant::now();
                while !token.is_cancelled() && start.elapsed() < Duration::from_secs(2) {
                    thread::yield_now();
                }
                assert!(
                    token.is_cancelled(),
                    "reader thread timed out waiting for cancel"
                );
            })
        })
        .collect();

    thread::sleep(Duration::from_millis(20));
    token.cancel();

    for handle in handles {
        handle.join().expect("reader thread panicked");
    }
}

#[test]
fn scan_threats_returns_immediately_when_pre_cancelled() {
    let engine = EmeraldEngine::new();
    let root = tempfile::tempdir().unwrap();
    let authority = engine
        .register_selected_root(root.path().canonicalize().unwrap().display().to_string())
        .unwrap();
    let token = CancellationToken::new();
    token.cancel();

    let start = Instant::now();
    let result =
        engine.scan_threats_selected_root(authority.authority_id, FfiScanDepth::Quick, &token);
    let elapsed = start.elapsed();

    let result = result.expect("pre-cancelled malware scan must return typed terminal truth");
    assert_eq!(result.terminal, FfiScanTerminal::Cancelled);
    assert!(result.threats.is_empty());
    assert_eq!(result.files_scanned, 0);
    assert_eq!(result.directories_scanned, 0);
    assert!(
        elapsed < Duration::from_secs(2),
        "pre-cancelled scan should return promptly, took {elapsed:?}"
    );
}

// App Store builds deny legacy home discovery before any cancellation check.
#[cfg(not(feature = "app-store"))]
#[test]
fn scan_junk_returns_immediately_when_pre_cancelled() {
    let engine = EmeraldEngine::new();
    let token = CancellationToken::new();
    token.cancel();

    let count = Arc::new(AtomicU64::new(0));
    let callback = Box::new(CountingCallback {
        count: Arc::clone(&count),
    });

    let start = Instant::now();
    let result = engine.scan_junk_with_progress(false, callback, &token);
    let elapsed = start.elapsed();

    assert_cancelled_err(
        result.expect_err("pre-cancelled junk scan must fail"),
        "scan",
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "pre-cancelled junk scan should return promptly, took {elapsed:?}"
    );
}

#[cfg(feature = "app-store")]
#[test]
fn app_store_scan_junk_denies_legacy_discovery_even_when_pre_cancelled() {
    let engine = EmeraldEngine::new();
    let token = CancellationToken::new();
    token.cancel();

    let count = Arc::new(AtomicU64::new(0));
    let callback = Box::new(CountingCallback {
        count: Arc::clone(&count),
    });

    let result = engine.scan_junk_with_progress(false, callback, &token);

    assert!(
        matches!(result, Err(EmeraldError::PermissionDenied { .. })),
        "App Store legacy junk scan must stay denied: {result:?}"
    );
    assert_eq!(count.load(Ordering::SeqCst), 0, "no discovery may start");
}
