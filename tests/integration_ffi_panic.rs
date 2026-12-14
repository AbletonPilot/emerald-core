//! Integration tests for the FFI panic boundary.
//!
//! Regression coverage for §5.1 `safe_call` / `safe_call_or` in
//! [`emerald_core::ffi`]. Rust panics must never unwind into Swift — that
//! is undefined behaviour at the FFI ABI boundary (see Cargo.toml
//! `profile.release.panic = "abort"` and the `catch_unwind` wrappers in
//! `src/ffi/mod.rs`).
//!
//! These tests exercise the panic boundary via the `#[doc(hidden)]` test
//! hooks `_ffi_test_panic_trigger` (fallible / `Result` path) and
//! `_ffi_test_panic_trigger_infallible` (default-on-panic path). They
//! cover the three common panic payload shapes:
//!
//!   - `String` (via `panic!` with format args)
//!   - `&'static str` (via `panic!` with a literal)
//!   - `i32` (via `panic_any`) — non-string payload reaches the
//!     `"Unknown panic"` branch of `extract_panic_message`
//!
//! If any of these tests fail, Rust panics are reaching Swift raw — fix
//! before shipping.

use emerald_core::ffi::{
    _ffi_test_panic_trigger, _ffi_test_panic_trigger_infallible, EmeraldError,
};

#[test]
fn string_panic_is_caught_and_mapped_to_internal_error() {
    let result = _ffi_test_panic_trigger(0);
    let err = result.expect_err("string panic must not propagate out of safe_call");

    match err {
        EmeraldError::InternalError { msg } => {
            assert!(
                msg.contains("Internal panic"),
                "InternalError msg should start with 'Internal panic': {msg}"
            );
            assert!(
                msg.contains("string"),
                "panic payload content should be surfaced in the error: {msg}"
            );
        }
        other => panic!("expected InternalError, got {other:?}"),
    }
}

#[test]
fn str_literal_panic_is_caught_and_mapped_to_internal_error() {
    let result = _ffi_test_panic_trigger(1);
    let err = result.expect_err("&str panic must not propagate out of safe_call");

    match err {
        EmeraldError::InternalError { msg } => {
            assert!(msg.contains("Internal panic"));
            assert!(
                msg.contains("str literal"),
                "literal payload should be surfaced: {msg}"
            );
        }
        other => panic!("expected InternalError, got {other:?}"),
    }
}

#[test]
fn non_string_panic_payload_is_caught_with_unknown_message() {
    // `panic_any(i32)` → extract_panic_message cannot downcast, so the
    // error message falls back to "Unknown panic".
    let result = _ffi_test_panic_trigger(2);
    let err = result.expect_err("non-string panic must not propagate");

    match err {
        EmeraldError::InternalError { msg } => {
            assert!(msg.contains("Internal panic"));
            assert!(
                msg.contains("Unknown panic"),
                "non-string payload should fall back to 'Unknown panic': {msg}"
            );
        }
        other => panic!("expected InternalError, got {other:?}"),
    }
}

#[test]
fn control_path_without_panic_returns_ok() {
    // Variant 3 never panics — make sure the wrapper does not falsely
    // convert successful results into errors.
    let result = _ffi_test_panic_trigger(3);
    assert_eq!(result.ok(), Some(42));
}

#[test]
fn infallible_wrapper_returns_default_on_panic() {
    let v = _ffi_test_panic_trigger_infallible(true, 99);
    assert_eq!(
        v, 99,
        "safe_call_or must return the supplied default when the closure panics"
    );
}

#[test]
fn infallible_wrapper_returns_closure_value_without_panic() {
    let v = _ffi_test_panic_trigger_infallible(false, 10);
    assert_eq!(
        v, 11,
        "safe_call_or must return the closure value (default + 1) when no panic occurs"
    );
}

#[test]
fn panic_does_not_poison_subsequent_calls() {
    // A caught panic must not leave process-global state (allocator,
    // panic hook, tracing subscriber) in a broken shape. Run a panic
    // then a success, then a panic again, then a success — all four
    // outcomes must land in the expected variant.
    assert!(_ffi_test_panic_trigger(0).is_err());
    assert_eq!(_ffi_test_panic_trigger(3).ok(), Some(42));
    assert!(_ffi_test_panic_trigger(1).is_err());
    assert_eq!(_ffi_test_panic_trigger(3).ok(), Some(42));
}

#[test]
fn repeated_panics_all_return_internal_error() {
    // Any lingering global panic-hook state would tend to manifest as a
    // second panic escaping catch_unwind. 16 iterations is cheap and
    // catches that class of regression.
    for i in 0..16u32 {
        let variant = (i % 3) as u8;
        let result = _ffi_test_panic_trigger(variant);
        let err = result.unwrap_err();
        assert!(
            matches!(err, EmeraldError::InternalError { .. }),
            "iteration {i} (variant {variant}) produced unexpected error: {err:?}"
        );
    }
}
