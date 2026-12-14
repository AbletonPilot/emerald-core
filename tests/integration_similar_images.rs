//! Integration tests for Similar Images scanner

use emerald_core::scanner::similar_images::{SimilarImageConfig, SimilarImageScanner};
use std::path::PathBuf;

#[test]
fn test_similar_images_scan_empty_dir() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let scanner = SimilarImageScanner::default();
    let result = scanner
        .scan(&[dir.path().to_path_buf()])
        .expect("scan should succeed");
    assert_eq!(result.total_images_scanned, 0);
    assert_eq!(result.total_groups, 0);
}

#[test]
fn test_similar_images_scan_finds_identical() {
    let dir = tempfile::tempdir().expect("create temp dir");

    // Create two identical non-uniform, non-monotonic images.
    //
    // - A solid color yields dHash=0, which `group_similar` deliberately excludes
    //   (src/scanner/similar_images.rs:242-247) to avoid grouping unrelated
    //   all-white / all-black images.
    // - A monotonic gradient (e.g. x*k) also yields dHash=0 because after resize
    //   to 9×8 every `left > right` comparison is false.
    //
    // We use a horizontal stripe pattern that toggles brightness along x, so
    // after Lanczos3 resize to 9×8 the `left > right` comparisons produce a
    // well-defined mix of 1s and 0s.
    let img = image::RgbImage::from_fn(32, 32, |x, y| {
        let bright = if (x / 3) % 2 == 0 { 200_u32 } else { 40_u32 };
        let shade = ((bright + (y * 3) % 40).min(255)) as u8;
        image::Rgb([shade, shade, shade])
    });
    img.save(dir.path().join("a.png")).expect("save a.png");
    img.save(dir.path().join("b.png")).expect("save b.png");

    let config = SimilarImageConfig {
        threshold: 8,
        min_size: 0,
        ..SimilarImageConfig::default()
    };
    let scanner = SimilarImageScanner::new(config);
    let result = scanner.scan(&[dir.path().to_path_buf()]).expect("scan");

    assert_eq!(
        result.total_images_scanned, 2,
        "both PNGs must be discovered + hashed (groups={})",
        result.total_groups
    );
    assert_eq!(
        result.total_groups, 1,
        "identical images should form one group"
    );
    assert_eq!(result.groups[0].images.len(), 2);
}

#[test]
fn test_similar_images_scan_nonexistent_path() {
    let scanner = SimilarImageScanner::default();
    let result = scanner.scan(&[PathBuf::from("/nonexistent_emerald_test_path_xyz")]);
    // Should succeed with 0 results (WalkDir skips non-existent roots)
    assert!(result.is_ok());
    assert_eq!(result.unwrap().total_images_scanned, 0);
}
