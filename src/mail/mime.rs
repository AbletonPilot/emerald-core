//! RFC 2047 MIME encoded-word decoding for email headers.

/// Decode RFC 2047 MIME encoded-words in a header value.
///
/// Handles `=?charset?B?base64?=` and `=?charset?Q?quoted-printable?=`.
pub(crate) fn decode_mime_words(input: &str) -> String {
    if !input.contains("=?") {
        return input.to_string();
    }

    let mut result = String::with_capacity(input.len());
    let mut remaining = input;

    while let Some(start) = remaining.find("=?") {
        result.push_str(&remaining[..start]);
        let word_start = &remaining[start + 2..];

        // Parse: charset?encoding?text?=
        let Some(c_end) = word_start.find('?') else {
            result.push_str("=?");
            remaining = word_start;
            continue;
        };
        let charset = &word_start[..c_end];
        let after_charset = &word_start[c_end + 1..];

        let Some(e_end) = after_charset.find('?') else {
            result.push_str("=?");
            remaining = word_start;
            continue;
        };
        let encoding = &after_charset[..e_end];
        let after_encoding = &after_charset[e_end + 1..];

        let Some(t_end) = after_encoding.find("?=") else {
            result.push_str(&remaining[start..]);
            remaining = "";
            continue;
        };
        let encoded_text = &after_encoding[..t_end];

        let decoded_bytes = match encoding.to_ascii_uppercase().as_str() {
            "B" => decode_base64_bytes(encoded_text),
            "Q" => Some(decode_qp_header_bytes(encoded_text)),
            _ => None,
        };

        if let Some(bytes) = decoded_bytes {
            result.push_str(&charset_to_utf8(charset, &bytes));
        } else {
            // Failed to decode — preserve original encoded word
            result.push_str("=?");
            result.push_str(&word_start[..c_end + 1 + e_end + 1 + t_end + 2]);
        }

        remaining = &after_encoding[t_end + 2..];
    }

    result.push_str(remaining);
    result
}

/// Decode base64-encoded bytes (RFC 4648) using the `base64` crate.
pub(crate) fn decode_base64_bytes(input: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    // MIME base64 allows whitespace; use the standard engine with lenient decoding
    let clean: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(&clean)
        .ok()
}

/// Decode RFC 2047 Q-encoding (quoted-printable for headers).
///
/// `_` → space, `=XX` → hex byte, other printable chars → literal.
pub(crate) fn decode_qp_header_bytes(input: &str) -> Vec<u8> {
    let mut result = Vec::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'_' => {
                result.push(b' ');
                i += 1;
            }
            b'=' if i + 2 < bytes.len() => {
                let hi = hex_val(bytes[i + 1]);
                let lo = hex_val(bytes[i + 2]);
                if let (Some(h), Some(l)) = (hi, lo) {
                    result.push((h << 4) | l);
                    i += 3;
                } else {
                    result.push(b'=');
                    i += 1;
                }
            }
            b => {
                result.push(b);
                i += 1;
            }
        }
    }

    result
}

pub(crate) fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'A'..=b'F' => Some(b - b'A' + 10),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

/// Convert bytes from a named charset to a UTF-8 string.
pub(crate) fn charset_to_utf8(charset: &str, bytes: &[u8]) -> String {
    match charset.to_ascii_uppercase().as_str() {
        "UTF-8" | "UTF8" | "US-ASCII" | "ASCII" => String::from_utf8_lossy(bytes).into_owned(),
        "ISO-8859-1" | "LATIN1" | "LATIN-1" => {
            // ISO-8859-1 maps 1:1 to Unicode code points 0–255
            bytes.iter().map(|&b| b as char).collect()
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}
