//! Formatting and filesystem utilities

use std::path::Path;
use std::time::Duration;

/// Format bytes as human-readable string
pub fn format_bytes(bytes: u64) -> String {
    bytesize::ByteSize(bytes).to_string()
}

/// Format duration as human-readable string
pub fn format_duration(duration: Duration) -> String {
    let secs = duration.as_secs();

    if secs < 60 {
        format!("{:.1}s", duration.as_secs_f64())
    } else if secs < 3600 {
        let mins = secs / 60;
        let remaining_secs = secs % 60;
        format!("{mins}m {remaining_secs}s")
    } else {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        format!("{hours}h {mins}m")
    }
}

/// Format file count with appropriate suffix
pub fn format_count(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

/// Format percentage with one decimal place
pub fn format_percentage(value: f32) -> String {
    format!("{value:.1}%")
}

/// Truncate path for display (UTF-8 safe, single-pass).
pub fn truncate_path(path: &str, max_len: usize) -> String {
    if max_len < 4 {
        return path.chars().take(max_len).collect();
    }

    // Single pass: collect char byte-offsets to avoid repeated iteration.
    let char_indices: Vec<usize> = path.char_indices().map(|(i, _)| i).collect();
    let char_count = char_indices.len();

    if char_count <= max_len {
        return path.to_string();
    }

    let start_len = max_len / 3;
    let end_len = max_len - start_len - 3; // 3 for "..."

    let start_end = char_indices[start_len]; // byte offset after `start_len` chars
    let tail_start = char_indices[char_count - end_len]; // byte offset of last `end_len` chars

    format!("{}...{}", &path[..start_end], &path[tail_start..])
}

/// Check whether `path` is safely contained under one of the given `allowed_roots`.
///
/// Uses [`std::fs::canonicalize`] on both sides to resolve symlinks and `..`
/// components.  Returns `false` if either path cannot be canonicalized (i.e.
/// does not exist on disk) — a non-existent or unresolvable path is never
/// considered safe.
pub fn is_path_under(path: &Path, allowed_roots: &[&Path]) -> bool {
    let canonical = match path.canonicalize() {
        Ok(p) => p,
        Err(_) => return false,
    };
    for root in allowed_roots {
        if let Ok(root_canonical) = root.canonicalize() {
            if canonical.starts_with(&root_canonical) {
                return true;
            }
        }
    }
    false
}

/// Calculate the total size of a file or directory tree.
///
/// Walks the directory recursively (without following symlinks) and sums
/// the sizes of all regular files. Returns 0 for non-existent paths.
pub fn calculate_dir_size(path: &Path) -> u64 {
    if !path.exists() {
        return 0;
    }

    if path.is_file() {
        return path.metadata().map(|m| m.len()).unwrap_or(0);
    }

    walkdir::WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(500), "500 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        // bytesize uses 1024-based units, so 1048576 = 1024 KB
        assert!(format_bytes(1048576).contains("KB") || format_bytes(1048576).contains("MB"));
    }

    #[test]
    fn test_format_duration() {
        assert_eq!(format_duration(Duration::from_secs(30)), "30.0s");
        assert_eq!(format_duration(Duration::from_secs(90)), "1m 30s");
        assert_eq!(format_duration(Duration::from_secs(3700)), "1h 1m");
    }

    #[test]
    fn test_format_count() {
        assert_eq!(format_count(42), "42");
        assert_eq!(format_count(1_500), "1.5K");
        assert_eq!(format_count(2_500_000), "2.5M");
    }

    #[test]
    fn test_format_percentage() {
        assert_eq!(format_percentage(50.0), "50.0%");
        assert_eq!(format_percentage(99.9), "99.9%");
        assert_eq!(format_percentage(0.0), "0.0%");
    }

    #[test]
    fn test_truncate_path_short() {
        let path = "/usr/bin";
        assert_eq!(truncate_path(path, 20), "/usr/bin");
    }

    #[test]
    fn test_truncate_path_long() {
        let path =
            "/Users/someone/Library/Application Support/SomeApp/Cache/very-long-filename.dat";
        let result = truncate_path(path, 30);
        assert!(result.len() <= 30 + 4); // allow multi-byte char overshoot
        assert!(result.contains("..."));
    }

    #[test]
    fn test_truncate_path_unicode_safe() {
        // Korean characters (3 bytes each in UTF-8)
        let path = "/홈/사용자/문서/파일.txt";
        let result = truncate_path(path, 10);
        assert!(result.contains("..."));
        // Must not panic
    }

    #[test]
    fn test_truncate_path_tiny_max() {
        let path = "/very/long/path";
        let result = truncate_path(path, 2);
        assert_eq!(result, "/v");
    }

    #[test]
    fn test_is_path_under_valid() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let sub = temp_dir.path().join("allowed/child");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(is_path_under(&sub, &[temp_dir.path()]));
    }

    #[test]
    fn test_is_path_under_rejects_outside() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        // /etc/hosts exists and is outside temp_dir
        assert!(!is_path_under(Path::new("/etc/hosts"), &[temp_dir.path()]));
    }

    #[test]
    fn test_is_path_under_rejects_nonexistent() {
        let temp_dir = tempfile::TempDir::new().unwrap();
        let missing = temp_dir.path().join("nonexistent/path");
        assert!(!is_path_under(&missing, &[temp_dir.path()]));
    }

    #[test]
    fn test_is_path_under_multiple_roots() {
        let root_a = tempfile::TempDir::new().unwrap();
        let root_b = tempfile::TempDir::new().unwrap();
        let file_b = root_b.path().join("file.txt");
        std::fs::write(&file_b, "x").unwrap();
        assert!(is_path_under(&file_b, &[root_a.path(), root_b.path()]));
        assert!(!is_path_under(&file_b, &[root_a.path()]));
    }
}
