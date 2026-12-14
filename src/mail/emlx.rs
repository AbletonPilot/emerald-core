//! .emlx file parsing for Mail.app message metadata.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::mime::decode_mime_words;

/// Find the corresponding `.emlx` file for a mail attachment.
///
/// Mail.app directory layout:
///   `Messages/<id>/Attachments/filename.pdf` → `Messages/<id>.emlx`
///
/// Walks up from the attachment path to locate the `Attachments` directory,
/// then derives the message ID from its parent folder name.
pub(crate) fn find_emlx_for_attachment(attachment_path: &Path) -> Option<PathBuf> {
    let mut current = attachment_path.parent()?;

    loop {
        let name = current.file_name()?.to_str()?;
        if name == "Attachments" {
            let msg_dir = current.parent()?;
            let msg_id = msg_dir.file_name()?.to_str()?;

            // Message IDs are always numeric
            if !msg_id.is_empty() && msg_id.chars().all(|c| c.is_ascii_digit()) {
                let messages_dir = msg_dir.parent()?;
                return Some(messages_dir.join(format!("{msg_id}.emlx")));
            }
            return None;
        }
        current = current.parent()?;
    }
}

/// Extract the `Subject` header from an `.emlx` file.
///
/// `.emlx` format: first line is a byte count, followed by an RFC 2822 message,
/// then an Apple XML plist trailer. Reads in expanding chunks (8 KB → 32 KB)
/// to handle long Subject headers that span beyond the initial buffer.
pub(crate) fn extract_subject_from_emlx(emlx_path: &Path) -> Option<String> {
    const INITIAL_BUF: usize = 8192;
    const MAX_HEADER_BUF: usize = 32_768; // 32 KB — headers should never exceed this

    let content = {
        let mut file = fs::File::open(emlx_path).ok()?;
        let mut buf = vec![0u8; INITIAL_BUF];
        let n = file.read(&mut buf).ok()?;
        buf.truncate(n);
        let mut text = String::from_utf8_lossy(&buf).into_owned();

        // If we haven't seen a blank line (end of headers) and haven't hit
        // the max, read more data to capture long/folded Subject headers.
        if n == INITIAL_BUF && !text.contains("\n\n") && !text.contains("\r\n\r\n") {
            let mut extra = vec![0u8; MAX_HEADER_BUF - INITIAL_BUF];
            if let Ok(extra_n) = file.read(&mut extra) {
                if extra_n > 0 {
                    extra.truncate(extra_n);
                    text.push_str(&String::from_utf8_lossy(&extra));
                }
            }
        }
        text
    };

    let mut lines = content.lines();

    // First line must be a byte count
    let first_line = lines.next()?;
    if !first_line.trim().chars().all(|c| c.is_ascii_digit()) {
        return None;
    }

    let mut subject_parts: Vec<&str> = Vec::new();
    let mut in_subject = false;

    for line in lines {
        // Blank line = end of headers
        if line.is_empty() || line == "\r" {
            break;
        }

        // Case-insensitive "Subject:" check
        let is_subject = line
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Subject:"));

        if is_subject {
            in_subject = true;
            subject_parts.push(line[8..].trim());
        } else if in_subject && (line.starts_with(' ') || line.starts_with('\t')) {
            // Folded header continuation (RFC 2822 §2.2.3)
            subject_parts.push(line.trim());
        } else {
            in_subject = false;
        }
    }

    if subject_parts.is_empty() {
        return None;
    }

    let raw_subject = subject_parts.join(" ");
    if raw_subject.is_empty() {
        return None;
    }

    Some(decode_mime_words(&raw_subject))
}
