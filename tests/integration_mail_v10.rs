//! Integration tests for Mail.app V10 store scanning.
//!
//! Regression coverage for §5.3 "`integration_mail_v10.rs` — 실제
//! .emlx fixture 파싱" and §4.3 mail-subsystem wiring.
//!
//! These tests build a realistic Mail.app on-disk layout inside a
//! tempdir and point `MailCleaner::with_paths` at it. They verify:
//!
//!   - `.mbox` bundle structural files (`*.emlx`, `*.plist`, `*.wal`,
//!     `*.shm`, `*.mbox`) are NOT reported as attachments.
//!   - Files outside `.mbox/.../Attachments/` are skipped.
//!   - `.emlx` Subject headers are parsed, including:
//!       - ASCII straight-through
//!       - RFC 2047 MIME-encoded-word (base64 / quoted-printable)
//!       - RFC 2822 folded (multi-line) headers
//!       - Subjects longer than the 8 KB initial buffer (must expand
//!         to the 32 KB ceiling)
//!       - Corrupt / non-digit first line → Subject = None gracefully
//!   - Mail Downloads flat attachments are reported without Subject.
//!   - `min_size` threshold is enforced.
//!   - Coexisting `V2` / `V10` versioned directories are both scanned.

use std::fs;
use std::path::{Path, PathBuf};

use emerald_core::mail::MailCleaner;
use tempfile::TempDir;

// ────────────────────────────────────────────────────────────
// Fixture builders
// ────────────────────────────────────────────────────────────

/// Build an `.emlx` fixture next to the Messages directory for the
/// given numeric message id. `subject_header` is inserted verbatim
/// between the digit-count first line and the blank-line end-of-headers.
fn write_emlx(messages_dir: &Path, msg_id: &str, subject_header: &str) {
    let body = format!(
        "From: sender@example.com\r\n\
         To: recipient@example.com\r\n\
         {subject_header}\
         Date: Wed, 15 Jan 2025 10:30:00 +0000\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Hello body.\r\n"
    );
    let emlx = format!("{}\n{body}", body.len());
    fs::write(messages_dir.join(format!("{msg_id}.emlx")), emlx).expect("write emlx");
}

/// Place an attachment file at
/// `<store>/V10/<account>/<mbox>.mbox/Messages/<msg_id>/Attachments/<name>`
/// and optionally write an accompanying `.emlx` with the given Subject header.
fn place_attachment(
    v_dir: &Path,
    account: &str,
    mbox: &str,
    msg_id: &str,
    name: &str,
    size_bytes: usize,
    subject_header: Option<&str>,
) -> PathBuf {
    let messages_dir = v_dir
        .join(account)
        .join(format!("{mbox}.mbox"))
        .join("Messages");
    let attachments = messages_dir.join(msg_id).join("Attachments");
    fs::create_dir_all(&attachments).expect("mkdir attachments");

    let attachment = attachments.join(name);
    fs::write(&attachment, vec![b'X'; size_bytes]).expect("write attachment");

    if let Some(header) = subject_header {
        write_emlx(&messages_dir, msg_id, header);
    }
    attachment
}

/// Populate a `.mbox` with only structural files — no attachments.
fn place_structural_files(v_dir: &Path, account: &str, mbox: &str) {
    let mbox_dir = v_dir.join(account).join(format!("{mbox}.mbox"));
    fs::create_dir_all(&mbox_dir).expect("mkdir mbox");
    for name in [
        "Info.plist",
        "Properties.plist",
        "Index.db",
        "Index.db-wal",
        "Index.db-shm",
    ] {
        fs::write(mbox_dir.join(name), vec![0u8; 4096]).expect("write struct file");
    }
}

/// Create a "Mail" root containing `V10/` and `V2/` subdirs populated
/// by the caller. Returns the root path (`TempDir` kept alive by caller).
fn new_mail_store() -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let store = tempfile::Builder::new()
        .prefix("emerald-mailv10-")
        .tempdir()
        .expect("create tempdir");
    let mail_dir = store.path().join("Library/Mail");
    let mail_downloads = store.path().join("Library/Mail Downloads");
    fs::create_dir_all(&mail_dir).expect("mkdir Mail");
    fs::create_dir_all(&mail_downloads).expect("mkdir Mail Downloads");
    let v10 = mail_dir.join("V10");
    fs::create_dir_all(&v10).expect("mkdir V10");
    (store, mail_dir, mail_downloads, v10)
}

// ────────────────────────────────────────────────────────────
// Tests
// ────────────────────────────────────────────────────────────

#[test]
fn scans_v10_mbox_attachment_and_parses_ascii_subject() {
    let (_guard, mail_dir, mail_downloads, v10) = new_mail_store();

    let attachment = place_attachment(
        &v10,
        "account-uuid-1",
        "Inbox",
        "42",
        "invoice.pdf",
        32 * 1024,
        Some("Subject: Monthly invoice - January\r\n"),
    );

    let cleaner = MailCleaner::with_paths(mail_dir, vec![mail_downloads]);
    let attachments = cleaner.scan_attachments(1024).expect("scan");

    let found: Vec<_> = attachments
        .iter()
        .filter(|a| a.path == attachment)
        .collect();
    assert_eq!(found.len(), 1, "exactly one attachment should match");

    let a = found[0];
    assert_eq!(a.size, 32 * 1024);
    assert_eq!(
        a.subject.as_deref(),
        Some("Monthly invoice - January"),
        "ASCII Subject must be parsed verbatim"
    );
    assert!(a.date.is_some(), "date should be derived from mtime");
}

#[test]
fn parses_mime_encoded_utf8_subject() {
    let (_guard, mail_dir, mail_downloads, v10) = new_mail_store();

    // RFC 2047 encoded-word: "=?UTF-8?B?...?=" is base64 for "한글 첨부"
    // Base64("한글 첨부".as_bytes()) = "7ZWc6riAIOyyqOu2gA=="
    let header = "Subject: =?UTF-8?B?7ZWc6riAIOyyqOu2gA==?=\r\n";
    place_attachment(
        &v10,
        "account-uuid-1",
        "Inbox",
        "43",
        "doc.pdf",
        2048,
        Some(header),
    );

    let cleaner = MailCleaner::with_paths(mail_dir, vec![mail_downloads]);
    let found = cleaner.scan_attachments(1024).expect("scan");
    let attach = found
        .iter()
        .find(|a| a.path.file_name().and_then(|s| s.to_str()) == Some("doc.pdf"))
        .expect("attachment present");

    assert_eq!(
        attach.subject.as_deref(),
        Some("한글 첨부"),
        "MIME encoded-word Subject must decode to UTF-8"
    );
}

#[test]
fn parses_folded_multiline_subject() {
    let (_guard, mail_dir, mail_downloads, v10) = new_mail_store();

    // RFC 2822 §2.2.3 folded header — continuation line begins with
    // whitespace and is joined back into a single logical header.
    let header = "Subject: First part\r\n of the folded\r\n\tsubject line\r\n";
    place_attachment(
        &v10,
        "account-uuid-1",
        "Inbox",
        "44",
        "photo.jpg",
        2048,
        Some(header),
    );

    let cleaner = MailCleaner::with_paths(mail_dir, vec![mail_downloads]);
    let found = cleaner.scan_attachments(1024).expect("scan");
    let attach = found
        .iter()
        .find(|a| a.path.file_name().and_then(|s| s.to_str()) == Some("photo.jpg"))
        .expect("attachment present");

    // Parser joins folded parts with a single space.
    let subject = attach.subject.as_deref().unwrap_or("");
    assert!(
        subject.contains("First part")
            && subject.contains("of the folded")
            && subject.contains("subject line"),
        "folded subject should include all continuation parts: {subject:?}"
    );
}

#[test]
fn handles_subject_beyond_initial_8k_buffer() {
    let (_guard, mail_dir, mail_downloads, v10) = new_mail_store();

    // Pad preceding headers so that the 8 KB initial buffer does NOT
    // contain a blank-line end-of-headers — this forces the parser
    // to read the second 24 KB chunk. The Subject sits after the pad.
    let pad_bytes = 9000;
    let pad = "X".repeat(pad_bytes);
    let header = format!("X-Pad: {pad}\r\nSubject: Late header past 8KB\r\n");
    place_attachment(
        &v10,
        "account-uuid-1",
        "Inbox",
        "45",
        "big.bin",
        2048,
        Some(&header),
    );

    let cleaner = MailCleaner::with_paths(mail_dir, vec![mail_downloads]);
    let found = cleaner.scan_attachments(1024).expect("scan");
    let attach = found
        .iter()
        .find(|a| a.path.file_name().and_then(|s| s.to_str()) == Some("big.bin"))
        .expect("attachment present");

    assert_eq!(
        attach.subject.as_deref(),
        Some("Late header past 8KB"),
        "Subject beyond 8 KB must be extracted via 32 KB expansion"
    );
}

#[test]
fn attachment_without_emlx_has_none_subject() {
    let (_guard, mail_dir, mail_downloads, v10) = new_mail_store();

    // No .emlx neighbour — find_emlx_for_attachment returns Some(path)
    // but extract_subject_from_emlx fails to open it.
    place_attachment(
        &v10,
        "account-uuid-1",
        "Drafts",
        "46",
        "orphan.dat",
        2048,
        None,
    );

    let cleaner = MailCleaner::with_paths(mail_dir, vec![mail_downloads]);
    let found = cleaner.scan_attachments(1024).expect("scan");
    let attach = found
        .iter()
        .find(|a| a.path.file_name().and_then(|s| s.to_str()) == Some("orphan.dat"))
        .expect("attachment present");

    assert!(
        attach.subject.is_none(),
        "missing emlx must yield Subject=None"
    );
}

#[test]
fn emlx_with_non_digit_first_line_yields_none() {
    let (_guard, mail_dir, mail_downloads, v10) = new_mail_store();

    let attachment = place_attachment(
        &v10,
        "account-uuid-1",
        "Sent",
        "47",
        "broken.bin",
        2048,
        None,
    );
    // Manually overwrite the expected .emlx path with a malformed first line.
    let emlx = attachment
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("47.emlx");
    fs::write(&emlx, "not-a-digit-count\r\nSubject: ignored\r\n\r\n").expect("write bad emlx");

    let cleaner = MailCleaner::with_paths(mail_dir, vec![mail_downloads]);
    let found = cleaner.scan_attachments(1024).expect("scan");
    let attach = found
        .iter()
        .find(|a| a.path == attachment)
        .expect("attachment present");

    assert!(
        attach.subject.is_none(),
        "malformed .emlx must yield Subject=None (got {:?})",
        attach.subject
    );
}

#[test]
fn structural_mbox_files_are_not_reported_as_attachments() {
    let (_guard, mail_dir, mail_downloads, v10) = new_mail_store();

    place_structural_files(&v10, "account-uuid-1", "Junk");

    let cleaner = MailCleaner::with_paths(mail_dir, vec![mail_downloads]);
    let attachments = cleaner.scan_attachments(1024).expect("scan");

    for a in &attachments {
        let ext = a
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        assert!(
            !matches!(ext.as_str(), "plist" | "db" | "wal" | "shm" | "emlx"),
            "structural file leaked into attachments: {}",
            a.path.display()
        );
    }
}

#[test]
fn min_size_threshold_filters_small_attachments() {
    let (_guard, mail_dir, mail_downloads, v10) = new_mail_store();

    let small = place_attachment(
        &v10,
        "account-uuid-1",
        "Inbox",
        "50",
        "tiny.txt",
        2048, // below 100 KB threshold
        Some("Subject: tiny\r\n"),
    );
    let large = place_attachment(
        &v10,
        "account-uuid-1",
        "Inbox",
        "51",
        "large.bin",
        200 * 1024,
        Some("Subject: large\r\n"),
    );

    let cleaner = MailCleaner::with_paths(mail_dir, vec![mail_downloads]);
    let found = cleaner.scan_attachments(100 * 1024).expect("scan");

    let paths: Vec<_> = found.iter().map(|a| a.path.clone()).collect();
    assert!(
        !paths.contains(&small),
        "tiny attachment should be filtered out at 100 KB threshold"
    );
    assert!(
        paths.contains(&large),
        "large attachment should pass the threshold"
    );
}

#[test]
fn mail_downloads_flat_attachments_are_reported() {
    let (_guard, mail_dir, mail_downloads, _v10) = new_mail_store();

    let dl = mail_downloads.join("quicklook.pdf");
    fs::write(&dl, vec![b'A'; 8192]).expect("write dl");

    let cleaner = MailCleaner::with_paths(mail_dir, vec![mail_downloads]);
    let found = cleaner.scan_attachments(1024).expect("scan");

    let attach = found
        .iter()
        .find(|a| a.path == dl)
        .expect("Mail Downloads flat attachment not found");

    // No emlx lookup is possible for Mail Downloads; Subject should be None.
    assert!(
        attach.subject.is_none(),
        "Mail Downloads items should have Subject=None (got {:?})",
        attach.subject
    );
}

#[test]
fn coexisting_v2_and_v10_both_scanned() {
    let (_guard, mail_dir, mail_downloads, v10) = new_mail_store();

    // Create a legacy V2 sibling next to V10.
    let v2 = mail_dir.join("V2");
    fs::create_dir_all(&v2).expect("mkdir V2");

    let a_new = place_attachment(
        &v10,
        "account-uuid-1",
        "Inbox",
        "60",
        "new.pdf",
        2048,
        Some("Subject: V10 inbox\r\n"),
    );
    let a_old = place_attachment(
        &v2,
        "account-uuid-1",
        "Archive",
        "61",
        "old.pdf",
        2048,
        Some("Subject: V2 archive\r\n"),
    );

    let cleaner = MailCleaner::with_paths(mail_dir, vec![mail_downloads]);
    let found = cleaner.scan_attachments(1024).expect("scan");

    let paths: Vec<_> = found.iter().map(|a| a.path.clone()).collect();
    assert!(paths.contains(&a_new), "V10 attachment missing");
    assert!(paths.contains(&a_old), "V2 attachment missing");
}
