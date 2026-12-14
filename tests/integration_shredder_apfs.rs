//! Integration tests for the secure file shredder on APFS.
//!
//! Regression coverage for §5.3 "`integration_shredder_apfs.rs` —
//! APFS 환경에서 shredder 동작 및 경고" and §2.4 Shredder redesign.
//!
//! Context
//! -------
//! `tempfile::tempdir()` on macOS resolves to `/var/folders/.../T/` which
//! is guaranteed to live on the system APFS volume. So on macOS these
//! tests exercise the exact APFS + FileVault code path that production
//! users hit. On other platforms the tests still verify the generic
//! overwrite-then-unlink contract.
//!
//! What these tests assert
//! -----------------------
//!   1. Shredding a small file removes it without panic or UB.
//!   2. Shredding a large multi-buffer / multi-pass file removes it.
//!   3. `shred_multiple` operates on N paths and returns per-file results.
//!   4. Shredding a directory returns `CleanError::ShredDirectory`
//!      rather than silently walking into it.
//!   5. Shredding a missing path returns `Ok(())` (graceful skip).
//!   6. Shredding a target file does NOT touch a sibling file.
//!   7. `Shredder::with_passes(n)` respects the caller-supplied pass count.
//!   8. `filevault_status()` is always safe to call and yields a known
//!      enum variant — regardless of whether `fdesetup` is reachable.
//!   9. `shred` re-encodes the final state as "file does not exist".

use std::fs;

use emerald_core::cleaner::{CleanError, FileVaultStatus, Shredder};
use tempfile::TempDir;

// ────────────────────────────────────────────────────────────
// Small / large payloads
// ────────────────────────────────────────────────────────────

#[test]
#[ignore = "layer-b: destructively verifies a disposable file and probes its live filesystem"]
fn shred_removes_small_file() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("secret.txt");
    fs::write(&path, b"sensitive payload").expect("write fixture");
    assert!(path.exists());

    Shredder::new().shred(&path).expect("shred");

    assert!(!path.exists(), "shredder left the file behind");
}

#[test]
#[ignore = "layer-b: destructively verifies a disposable file and probes its live filesystem"]
fn shred_removes_large_multi_buffer_file() {
    // Payload exceeds the default I/O buffer so the overwrite loop
    // iterates multiple times per pass. Uses 4 MiB; kept small enough
    // that the 3-pass default completes in seconds on CI.
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("large.bin");
    let size = 4 * 1024 * 1024;
    fs::write(&path, vec![b'A'; size]).expect("write fixture");
    assert_eq!(fs::metadata(&path).unwrap().len() as usize, size);

    Shredder::new().shred(&path).expect("shred large");

    assert!(!path.exists(), "large file survived shred");
}

// ────────────────────────────────────────────────────────────
// Error surface
// ────────────────────────────────────────────────────────────

#[test]
fn shred_directory_returns_typed_error() {
    let tmp = TempDir::new().expect("tempdir");
    let dir = tmp.path().join("subdir");
    fs::create_dir(&dir).expect("mkdir");

    let err = Shredder::new()
        .shred(&dir)
        .expect_err("shredding a directory must fail");

    match err {
        CleanError::ShredDirectory { path } => {
            assert!(
                path.contains("subdir"),
                "error should carry the offending directory path: {path}"
            );
        }
        other => panic!("expected ShredDirectory, got {other:?}"),
    }

    // Directory must still exist — shred refused without acting.
    assert!(
        dir.exists(),
        "directory was deleted despite ShredDirectory error"
    );
}

#[test]
fn shred_missing_file_is_noop() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("never-existed.bin");
    assert!(!path.exists());

    // Missing path returns Ok(()) — callers rely on this for
    // idempotent cleanup of already-removed targets.
    Shredder::new()
        .shred(&path)
        .expect("missing path should be a silent success");
    assert!(!path.exists());
}

#[test]
#[ignore = "layer-b: destructively verifies a disposable file and probes its live filesystem"]
fn shred_does_not_touch_sibling_files() {
    let tmp = TempDir::new().expect("tempdir");
    let target = tmp.path().join("target.txt");
    let sibling = tmp.path().join("keep.txt");

    fs::write(&target, b"shred me").expect("write target");
    fs::write(&sibling, b"leave me alone").expect("write sibling");

    Shredder::new().shred(&target).expect("shred target");

    assert!(!target.exists(), "target survived shred");
    assert!(
        sibling.exists(),
        "sibling was deleted — shred blast radius regression"
    );
    let sibling_content = fs::read(&sibling).expect("read sibling");
    assert_eq!(
        &sibling_content, b"leave me alone",
        "sibling contents were modified"
    );
}

// ────────────────────────────────────────────────────────────
// Batch / pass tuning
// ────────────────────────────────────────────────────────────

#[test]
#[ignore = "layer-b: destructively verifies disposable files and probes their live filesystem"]
fn shred_multiple_deletes_each_path_and_returns_per_file_results() {
    let tmp = TempDir::new().expect("tempdir");
    let mut paths = Vec::new();
    for i in 0..5 {
        let p = tmp.path().join(format!("batch_{i}.bin"));
        fs::write(&p, vec![b'x'; 1024]).expect("write");
        paths.push(p);
    }

    let refs: Vec<_> = paths.iter().map(|p| p.as_path()).collect();
    let results = Shredder::new().shred_multiple(&refs);

    assert_eq!(results.len(), paths.len(), "one result per supplied path");
    for (i, r) in results.iter().enumerate() {
        assert!(r.is_ok(), "path {i} failed: {:?}", r.as_ref().err());
    }
    for p in &paths {
        assert!(!p.exists(), "{} survived batch shred", p.display());
    }
}

#[test]
#[ignore = "layer-b: destructively verifies a disposable file and probes its live filesystem"]
fn shred_with_passes_1_deletes_file() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("one-pass.bin");
    fs::write(&path, vec![b'P'; 8 * 1024]).expect("write");

    Shredder::with_passes(1)
        .shred(&path)
        .expect("1-pass shred should succeed");

    assert!(!path.exists());
}

#[test]
#[ignore = "layer-b: destructively verifies a disposable file and probes its live filesystem"]
fn shred_with_passes_5_deletes_file() {
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("five-pass.bin");
    fs::write(&path, vec![b'P'; 8 * 1024]).expect("write");

    Shredder::with_passes(5)
        .shred(&path)
        .expect("5-pass shred should succeed");

    assert!(!path.exists());
}

#[test]
#[ignore = "layer-b: destructively verifies a disposable file and probes its live filesystem"]
fn shred_empty_file_is_handled() {
    // 0-byte file — the overwrite loop does zero iterations per pass.
    // Delete must still happen.
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("empty.bin");
    fs::write(&path, b"").expect("write empty");
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);

    Shredder::new().shred(&path).expect("empty shred");
    assert!(!path.exists());
}

// ────────────────────────────────────────────────────────────
// FileVault / platform probe
// ────────────────────────────────────────────────────────────

#[test]
#[ignore = "layer-b: reads current macOS FileVault state"]
fn filevault_status_returns_known_variant() {
    // Regardless of host state, the call is safe and yields a known
    // enum. Does not panic on non-macOS (returns Unknown).
    let s = Shredder::new().filevault_status();
    assert!(
        matches!(
            s,
            FileVaultStatus::Enabled | FileVaultStatus::Disabled | FileVaultStatus::Unknown
        ),
        "unexpected FileVaultStatus: {s:?}"
    );
}

// ────────────────────────────────────────────────────────────
// macOS-only: exercise the APFS warn path end-to-end
// ────────────────────────────────────────────────────────────

#[cfg(target_os = "macos")]
#[test]
#[ignore = "layer-b: destructively verifies a disposable APFS file and reads FileVault state"]
fn shred_on_tempdir_hits_apfs_codepath_without_panic() {
    // `tempfile::tempdir()` on macOS lives under `/var/folders/.../T/`
    // which is guaranteed to be on the system APFS volume. So every
    // shred here traverses the APFS-detection + FileVault-aware warn
    // branches in `src/cleaner/shredder.rs`. We can't assert the log
    // output without a tracing sink, but we can assert the whole
    // pipeline completes without panic and the file is removed.
    let tmp = TempDir::new().expect("tempdir");
    let path = tmp.path().join("apfs-target.bin");
    fs::write(&path, vec![b'A'; 16 * 1024]).expect("write");

    Shredder::new()
        .shred(&path)
        .expect("APFS warn branch must not error out of shred");

    assert!(!path.exists());
}
