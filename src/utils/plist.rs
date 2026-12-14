//! Plist parsing utilities
//!
//! Shared helper for extracting values from macOS property list (plist) files.
//! Supports both XML and binary plist formats.

use std::path::Path;

/// Extract a `<string>` value for a given `<key>` from XML plist content.
///
/// Handles optional whitespace between `<key>` and `<string>` tags.
/// Returns `None` if the key is not found or the value cannot be parsed.
pub fn extract_plist_value(content: &str, key: &str) -> Option<String> {
    // Defensive: reject keys with XML special characters to prevent tag injection
    if key.contains('<') || key.contains('>') || key.contains('&') {
        return None;
    }
    let key_tag = format!("<key>{key}</key>");
    let key_pos = content.find(&key_tag)?;
    let after_key = &content[key_pos + key_tag.len()..];

    // Skip optional whitespace/newlines between </key> and <string>
    let trimmed = after_key.trim_start();
    let string_start = trimmed.find("<string>")? + 8;
    let string_end = trimmed[string_start..].find("</string>")?;
    let value = trimmed[string_start..string_start + string_end].trim();

    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Read a plist file and extract a string value for a given key.
///
/// Tries the tiny XML fast path first, then uses the in-process `plist` parser
/// for binary plists and valid XML shapes the fast path does not understand.
/// No helper process is spawned, which keeps this reader usable inside the
/// App Sandbox.
pub fn read_plist_key(plist_path: &Path, key: &str) -> Option<String> {
    // 1) Try reading as text (XML plist)
    if let Ok(content) = std::fs::read_to_string(plist_path) {
        if let Some(value) = extract_plist_value(&content, key) {
            return Some(value);
        }
    }

    // 2) Binary/XML property-list parser. Only scalar string values are
    // accepted for bundle identity and version fields.
    plist::Value::from_file(plist_path)
        .ok()?
        .as_dictionary()?
        .get(key)?
        .as_string()
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_plist_value_standard() {
        let plist = r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.example.app</string>
    <key>CFBundleShortVersionString</key>
    <string>1.2.3</string>
</dict>
</plist>"#;

        assert_eq!(
            extract_plist_value(plist, "CFBundleIdentifier"),
            Some("com.example.app".to_string())
        );
        assert_eq!(
            extract_plist_value(plist, "CFBundleShortVersionString"),
            Some("1.2.3".to_string())
        );
    }

    #[test]
    fn test_extract_plist_value_with_whitespace() {
        // Key and string on separate lines with extra whitespace
        let plist = r"<dict>
    <key>CFBundleIdentifier</key>

    <string> com.whitespace.app </string>
</dict>";
        assert_eq!(
            extract_plist_value(plist, "CFBundleIdentifier"),
            Some("com.whitespace.app".to_string())
        );
    }

    #[test]
    fn test_extract_plist_value_missing_key() {
        let plist = r"<dict>
    <key>Other</key>
    <string>value</string>
</dict>";
        assert_eq!(extract_plist_value(plist, "CFBundleIdentifier"), None);
    }

    #[test]
    fn test_extract_plist_value_empty_content() {
        assert_eq!(extract_plist_value("", "CFBundleIdentifier"), None);
    }

    #[test]
    fn test_extract_plist_value_empty_string() {
        let plist = r"<dict>
    <key>EmptyKey</key>
    <string></string>
</dict>";
        assert_eq!(extract_plist_value(plist, "EmptyKey"), None);
    }

    #[test]
    fn test_extract_plist_value_multiple_keys() {
        let plist = r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>MyApp</string>
    <key>CFBundleIdentifier</key>
    <string>com.myapp.id</string>
    <key>SUFeedURL</key>
    <string>https://example.com/appcast.xml</string>
</dict>
</plist>"#;

        assert_eq!(
            extract_plist_value(plist, "CFBundleName"),
            Some("MyApp".to_string())
        );
        assert_eq!(
            extract_plist_value(plist, "CFBundleIdentifier"),
            Some("com.myapp.id".to_string())
        );
        assert_eq!(
            extract_plist_value(plist, "SUFeedURL"),
            Some("https://example.com/appcast.xml".to_string())
        );
    }

    #[test]
    fn test_read_plist_key_from_xml_file() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let plist_path = temp_dir.path().join("Info.plist");
        std::fs::write(
            &plist_path,
            r#"<?xml version="1.0"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.test.file</string>
</dict>
</plist>"#,
        )
        .unwrap();

        assert_eq!(
            read_plist_key(&plist_path, "CFBundleIdentifier"),
            Some("com.test.file".to_string())
        );
        assert_eq!(read_plist_key(&plist_path, "NonExistent"), None);
    }

    #[test]
    fn test_read_plist_key_nonexistent_file() {
        let result = read_plist_key(
            Path::new("/nonexistent/path/Info.plist"),
            "CFBundleIdentifier",
        );
        assert!(result.is_none());
    }
}
