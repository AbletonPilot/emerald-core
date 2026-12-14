//! Sparkle enclosure download — streamed, length-capped, single-file write.
//!
//! Two layers:
//!
//! - [`stream_to_file`] — pure I/O primitive. Reads from any `impl Read`,
//!   writes to `dest`, refuses to exceed `length_cap`. Fully unit-testable
//!   without a network.
//! - [`download_enclosure`] — thin `ureq` wrapper that turns an enclosure
//!   URL into a `Read` and delegates to [`stream_to_file`].
//!
//! The cap is adversarial-safe: we always read **one byte past** the cap
//! and reject if anything comes back. A truthful `Content-Length` header
//! is not trusted; only the stream's own bytes count.
//!
//! On any error mid-write the partially-written `dest` is removed so the
//! caller never sees a half-written file masquerading as a complete one.

use std::fs;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::cleaner::Cleaner;

/// Errors produced by the download primitives in this module.
#[derive(Debug, Error)]
pub enum SparkleDownloadError {
    #[error("download URL rejected")]
    UrlRejected,

    #[error("download destination rejected")]
    UnsafeDestination,

    #[error("download cancelled")]
    Cancelled,

    #[error("download hash mismatch")]
    HashMismatch,

    #[error("insufficient disk space for update payload and rollback")]
    InsufficientSpace,

    /// HTTP responded with a non-2xx status. The body is discarded; only
    /// the status code is surfaced so callers can react (404 vs 5xx etc.).
    #[error("HTTP {status} from {url}")]
    HttpStatus { url: String, status: u16 },

    /// Transport-level failure before/while reading the response (DNS,
    /// TLS handshake, connection reset, timeout). Distinguished from
    /// `HttpStatus` so callers can decide whether to retry.
    #[error("network error: {0}")]
    Network(String),

    /// Stream produced more bytes than `length_cap` allowed. The dest
    /// file is removed before returning.
    #[error("payload exceeds {cap}-byte cap")]
    LengthExceeded { cap: u64 },

    /// Filesystem-level failure while creating, writing, or removing
    /// `dest`. Wrapped via `#[from]` for ergonomics in `?` chains.
    #[error("filesystem error: {0}")]
    Io(#[from] io::Error),
}

const READ_BUF_SIZE: usize = 8 * 1024;

/// Default request timeout for [`download_enclosure`]. Sparkle enclosures
/// are typically 5–200 MB; 60s gives slow links time to start streaming.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) fn ensure_available_space(
    existing_directory: &Path,
    required_bytes: u64,
) -> Result<(), SparkleDownloadError> {
    #[cfg(unix)]
    {
        let path = std::ffi::CString::new(existing_directory.as_os_str().as_bytes())
            .map_err(|_| SparkleDownloadError::UnsafeDestination)?;
        let mut stats = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: `path` is NUL terminated and `stats` points to writable storage.
        if unsafe { libc::statfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
            return Err(SparkleDownloadError::InsufficientSpace);
        }
        // SAFETY: successful `statfs` initialized the output structure.
        let stats = unsafe { stats.assume_init() };
        let available = u128::from(stats.f_bavail).saturating_mul(u128::from(stats.f_bsize));
        if available < u128::from(required_bytes) {
            return Err(SparkleDownloadError::InsufficientSpace);
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (existing_directory, required_bytes);
        Err(SparkleDownloadError::InsufficientSpace)
    }
}

pub fn validate_download_url(
    candidate: &str,
    allowed_hosts: &[&str],
) -> Result<(), SparkleDownloadError> {
    let parsed = url::Url::parse(candidate).map_err(|_| SparkleDownloadError::UrlRejected)?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
    {
        return Err(SparkleDownloadError::UrlRejected);
    }
    let host = parsed
        .host_str()
        .ok_or(SparkleDownloadError::UrlRejected)?
        .to_ascii_lowercase();
    if !allowed_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&host))
    {
        return Err(SparkleDownloadError::UrlRejected);
    }
    Ok(())
}

enum RedirectStep<T> {
    Redirect(String),
    Complete(T),
}

fn follow_validated_redirects<T, F>(
    initial_url: &str,
    allowed_hosts: &[&str],
    maximum_redirects: usize,
    mut request: F,
) -> Result<T, SparkleDownloadError>
where
    F: FnMut(&str) -> Result<RedirectStep<T>, SparkleDownloadError>,
{
    let mut current =
        url::Url::parse(initial_url).map_err(|_| SparkleDownloadError::UrlRejected)?;
    for redirects_followed in 0..=maximum_redirects {
        validate_download_url(current.as_str(), allowed_hosts)?;
        match request(current.as_str())? {
            RedirectStep::Complete(value) => return Ok(value),
            RedirectStep::Redirect(location) => {
                if redirects_followed == maximum_redirects {
                    return Err(SparkleDownloadError::UrlRejected);
                }
                let next = current
                    .join(&location)
                    .map_err(|_| SparkleDownloadError::UrlRejected)?;
                // Validate before the loop can invoke `request` for this hop.
                validate_download_url(next.as_str(), allowed_hosts)?;
                current = next;
            }
        }
    }
    Err(SparkleDownloadError::UrlRejected)
}

pub(crate) fn get_with_validated_redirects(
    initial_url: &str,
    allowed_hosts: &[&str],
    timeout: Duration,
    redacted_error_url: &str,
) -> Result<ureq::Response, SparkleDownloadError> {
    let agent = ureq::AgentBuilder::new()
        .timeout(timeout)
        .redirects(0)
        .build();
    follow_validated_redirects(initial_url, allowed_hosts, 3, |url| {
        match agent.get(url).call() {
            Ok(response) => Ok(RedirectStep::Complete(response)),
            Err(ureq::Error::Status(status, response)) if (300..400).contains(&status) => {
                let location = response.header("Location").ok_or_else(|| {
                    SparkleDownloadError::HttpStatus {
                        url: redacted_error_url.to_string(),
                        status,
                    }
                })?;
                Ok(RedirectStep::Redirect(location.to_string()))
            }
            Err(ureq::Error::Status(status, _)) => Err(SparkleDownloadError::HttpStatus {
                url: redacted_error_url.to_string(),
                status,
            }),
            Err(ureq::Error::Transport(error)) => {
                Err(SparkleDownloadError::Network(error.to_string()))
            }
        }
    })
}

/// Stream `reader` into `dest`, refusing to write more than `length_cap` bytes.
///
/// `length_cap == 0` is treated as a programmer error (no Sparkle enclosure
/// is genuinely zero-length; the caller should pick a meaningful default
/// when the appcast omits `length=`). It is rejected with
/// [`SparkleDownloadError::LengthExceeded`].
///
/// On success returns the number of bytes written. On any failure the
/// partially-written `dest` is removed so subsequent reads can't observe
/// a truncated file as if it were complete.
pub fn stream_to_file(
    reader: impl Read,
    length_cap: u64,
    dest: &Path,
) -> Result<u64, SparkleDownloadError> {
    let cancel = AtomicBool::new(false);
    stream_to_file_verified(reader, length_cap, dest, None, &cancel)
}

pub fn stream_to_file_verified(
    mut reader: impl Read,
    length_cap: u64,
    dest: &Path,
    expected_sha256: Option<&[u8; 32]>,
    cancel: &AtomicBool,
) -> Result<u64, SparkleDownloadError> {
    if length_cap == 0 {
        return Err(SparkleDownloadError::LengthExceeded { cap: 0 });
    }
    if cancel.load(Ordering::Acquire) {
        return Err(SparkleDownloadError::Cancelled);
    }
    let parent = dest
        .parent()
        .ok_or(SparkleDownloadError::UnsafeDestination)?;
    let parent_metadata =
        fs::symlink_metadata(parent).map_err(|_| SparkleDownloadError::UnsafeDestination)?;
    if parent_metadata.file_type().is_symlink() || !parent_metadata.is_dir() || dest.exists() {
        return Err(SparkleDownloadError::UnsafeDestination);
    }
    ensure_available_space(parent, length_cap)?;

    let cleanup = |err: SparkleDownloadError| -> SparkleDownloadError {
        let _ = Cleaner::new().delete_file(dest, crate::cleaner::DeletionMode::PermanentDelete);
        err
    };

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dest)
        .map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                SparkleDownloadError::UnsafeDestination
            } else {
                SparkleDownloadError::Io(error)
            }
        })?;

    // Take cap+1 so a payload exactly at `length_cap` succeeds but anything
    // larger reveals itself with one extra byte. Saturating add guards the
    // u64::MAX edge case (silly but cheap).
    let limit = length_cap.saturating_add(1);
    let mut limited = (&mut reader).take(limit);
    let mut written = 0_u64;
    let mut buf = [0u8; READ_BUF_SIZE];
    let mut hasher = Sha256::new();

    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(cleanup(SparkleDownloadError::Cancelled));
        }
        let n = match limited.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => return Err(cleanup(SparkleDownloadError::Io(e))),
        };
        written += n as u64;
        if written > length_cap {
            return Err(cleanup(SparkleDownloadError::LengthExceeded {
                cap: length_cap,
            }));
        }
        if let Err(e) = file.write_all(&buf[..n]) {
            return Err(cleanup(SparkleDownloadError::Io(e)));
        }
        hasher.update(&buf[..n]);
    }

    file.flush()
        .map_err(|e| cleanup(SparkleDownloadError::Io(e)))?;
    if expected_sha256.is_some_and(|expected| hasher.finalize().as_slice() != expected) {
        drop(file);
        return Err(cleanup(SparkleDownloadError::HashMismatch));
    }
    Ok(written)
}

/// Fetch a Sparkle enclosure URL and stream the body to `dest`.
///
/// Thin wrapper over [`stream_to_file`] — the heavy lifting (length cap,
/// partial-file cleanup, error mapping) lives there. This function just
/// turns a URL into a `Read`.
///
/// Returns the number of bytes written on success.
pub fn download_enclosure(
    url: &str,
    length_cap: u64,
    dest: &Path,
) -> Result<u64, SparkleDownloadError> {
    let parsed = url::Url::parse(url).map_err(|_| SparkleDownloadError::UrlRejected)?;
    let allowed_host = parsed
        .host_str()
        .ok_or(SparkleDownloadError::UrlRejected)?
        .to_string();
    validate_download_url(url, &[allowed_host.as_str()])?;
    let resp = get_with_validated_redirects(
        url,
        &[allowed_host.as_str()],
        DOWNLOAD_TIMEOUT,
        "sparkle-enclosure",
    )?;
    stream_to_file(resp.into_reader(), length_cap, dest)
}

pub(crate) fn download_approved_package(
    url: &str,
    allowed_host: &str,
    length_cap: u64,
    expected_sha256: &[u8; 32],
    dest: &Path,
    cancel: &AtomicBool,
) -> Result<u64, SparkleDownloadError> {
    validate_download_url(url, &[allowed_host])?;
    let response =
        get_with_validated_redirects(url, &[allowed_host], DOWNLOAD_TIMEOUT, "approved-package")?;
    stream_to_file_verified(
        response.into_reader(),
        length_cap,
        dest,
        Some(expected_sha256),
        cancel,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn download_authority_requires_https_and_allowlisted_host() {
        let allowed = ["updates.example.com"];
        assert!(validate_download_url("https://updates.example.com/App.dmg", &allowed).is_ok());
        assert!(matches!(
            validate_download_url("http://updates.example.com/App.dmg", &allowed),
            Err(SparkleDownloadError::UrlRejected)
        ));
        assert!(matches!(
            validate_download_url("https://evil.example/App.dmg", &allowed),
            Err(SparkleDownloadError::UrlRejected)
        ));
        assert!(matches!(
            validate_download_url("https://updates.example.com@evil.example/App.dmg", &allowed),
            Err(SparkleDownloadError::UrlRejected)
        ));
    }

    #[test]
    fn redirect_hop_is_validated_before_the_next_request() {
        let mut requested = Vec::new();
        let result = follow_validated_redirects(
            "https://updates.example.com/start",
            &["updates.example.com"],
            3,
            |url| {
                requested.push(url.to_string());
                Ok::<_, SparkleDownloadError>(RedirectStep::<()>::Redirect(
                    "https://evil.example/payload".into(),
                ))
            },
        );

        assert!(matches!(result, Err(SparkleDownloadError::UrlRejected)));
        assert_eq!(requested, vec!["https://updates.example.com/start"]);
    }

    // ─── stream_to_file: success cases ───────────────────────────────

    #[test]
    fn writes_full_payload_when_under_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let payload = b"hello sparkle";
        let written = stream_to_file(Cursor::new(payload), 1024, &dest).unwrap();
        assert_eq!(written, payload.len() as u64);
        assert_eq!(fs::read(&dest).unwrap(), payload);
    }

    #[test]
    fn stream_refuses_to_replace_existing_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        fs::write(&dest, b"keeper").unwrap();

        let err = stream_to_file(Cursor::new(b"replacement"), 1024, &dest).unwrap_err();

        assert!(matches!(err, SparkleDownloadError::UnsafeDestination));
        assert_eq!(fs::read(&dest).unwrap(), b"keeper");
    }

    #[test]
    fn verified_stream_rejects_hash_mismatch_and_cleans_partial() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let cancel = AtomicBool::new(false);

        let err = stream_to_file_verified(
            Cursor::new(b"payload"),
            1024,
            &dest,
            Some(&[0_u8; 32]),
            &cancel,
        )
        .unwrap_err();

        assert!(matches!(err, SparkleDownloadError::HashMismatch));
        assert!(!dest.exists());
    }

    #[test]
    fn verified_stream_honors_cancellation_before_write() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let cancel = AtomicBool::new(true);

        let err = stream_to_file_verified(Cursor::new(b"payload"), 1024, &dest, None, &cancel)
            .unwrap_err();

        assert!(matches!(err, SparkleDownloadError::Cancelled));
        assert!(!dest.exists());
    }

    #[test]
    fn download_refuses_when_rollback_and_payload_space_is_unavailable() {
        let tmp = tempfile::tempdir().unwrap();

        let error = ensure_available_space(tmp.path(), u64::MAX)
            .expect_err("an impossible payload+rollback reservation must fail closed");

        assert!(matches!(error, SparkleDownloadError::InsufficientSpace));
    }

    #[test]
    fn writes_payload_exactly_at_cap_boundary() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let payload = vec![0xAB; 1024];
        let written = stream_to_file(Cursor::new(&payload), 1024, &dest).unwrap();
        assert_eq!(written, 1024);
        assert_eq!(fs::read(&dest).unwrap(), payload);
    }

    #[test]
    fn writes_payload_larger_than_buffer() {
        // Forces multiple read() iterations across the 8KB buffer.
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let payload = vec![0x5A; READ_BUF_SIZE * 4 + 17];
        let written = stream_to_file(Cursor::new(&payload), 1_000_000, &dest).unwrap();
        assert_eq!(written, payload.len() as u64);
        assert_eq!(fs::read(&dest).unwrap().len(), payload.len());
    }

    #[test]
    fn rejects_missing_parent_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("nested/sub/dir/out.bin");
        let error = stream_to_file(Cursor::new(b"x"), 10, &dest).unwrap_err();
        assert!(matches!(error, SparkleDownloadError::UnsafeDestination));
        assert!(!dest.exists());
    }

    // ─── stream_to_file: cap enforcement ─────────────────────────────

    #[test]
    fn rejects_payload_one_byte_over_cap() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let payload = vec![0u8; 1025];
        let err = stream_to_file(Cursor::new(&payload), 1024, &dest).unwrap_err();
        match err {
            SparkleDownloadError::LengthExceeded { cap } => assert_eq!(cap, 1024),
            other => panic!("expected LengthExceeded, got {other:?}"),
        }
    }

    #[test]
    fn cleans_up_partial_file_on_cap_exceeded() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let payload = vec![0u8; 4096];
        let _ = stream_to_file(Cursor::new(&payload), 100, &dest).unwrap_err();
        assert!(
            !dest.exists(),
            "partial file must not survive a cap-exceeded error"
        );
    }

    #[test]
    fn rejects_zero_cap_unconditionally() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let err = stream_to_file(Cursor::new(b"anything"), 0, &dest).unwrap_err();
        assert!(matches!(
            err,
            SparkleDownloadError::LengthExceeded { cap: 0 }
        ));
        assert!(!dest.exists(), "zero-cap rejection must not leave a file");
    }

    #[test]
    fn rejects_payload_far_exceeding_cap() {
        // Exercises the over-cap branch on the *first* buffered read.
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let payload = vec![0u8; READ_BUF_SIZE * 8];
        let err = stream_to_file(Cursor::new(&payload), 100, &dest).unwrap_err();
        assert!(matches!(err, SparkleDownloadError::LengthExceeded { .. }));
        assert!(!dest.exists());
    }

    // ─── stream_to_file: edge cases ──────────────────────────────────

    #[test]
    fn empty_payload_under_positive_cap_succeeds() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let written = stream_to_file(Cursor::new(&[][..]), 100, &dest).unwrap();
        assert_eq!(written, 0);
        assert_eq!(fs::read(&dest).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn surfaces_reader_io_errors_and_cleans_up() {
        // A reader that errors mid-stream must surface the io::Error and
        // remove the partially-written destination.
        struct FlakyReader {
            phase: u8,
        }
        impl Read for FlakyReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.phase == 0 {
                    self.phase = 1;
                    let n = buf.len().min(16);
                    for slot in &mut buf[..n] {
                        *slot = 0xCD;
                    }
                    Ok(n)
                } else {
                    Err(io::Error::new(io::ErrorKind::ConnectionReset, "boom"))
                }
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let err = stream_to_file(FlakyReader { phase: 0 }, 1024, &dest).unwrap_err();
        match err {
            SparkleDownloadError::Io(e) => {
                assert_eq!(e.kind(), io::ErrorKind::ConnectionReset);
            }
            other => panic!("expected Io, got {other:?}"),
        }
        assert!(!dest.exists(), "io error must not leave a partial file");
    }

    // ─── download_enclosure: smoke test (network failure path) ───────

    #[test]
    fn download_enclosure_rejects_non_https_before_transport() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("out.bin");
        let err = download_enclosure("http://nonexistent-host.invalid/app.dmg", 1_000_000, &dest)
            .unwrap_err();
        assert!(matches!(err, SparkleDownloadError::UrlRejected));
        assert!(!dest.exists());
    }
}
