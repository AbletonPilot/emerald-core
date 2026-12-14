#![cfg(test)]

// Shared selected-root Similar Images safety tests run in both distribution configurations.
use super::*;

#[cfg(unix)]
struct UnreadableSimilarImageDirectory {
    path: PathBuf,
    permissions: std::fs::Permissions,
}

#[cfg(unix)]
impl UnreadableSimilarImageDirectory {
    fn new(path: PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let permissions = std::fs::metadata(&path).unwrap().permissions();
        let guard = Self { path, permissions };
        std::fs::set_permissions(&guard.path, std::fs::Permissions::from_mode(0o111)).unwrap();
        assert_eq!(
            std::fs::read_dir(&guard.path)
                .expect_err("permission-denial tests require a non-root user")
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
        guard
    }
}

#[cfg(unix)]
impl Drop for UnreadableSimilarImageDirectory {
    fn drop(&mut self) {
        std::fs::set_permissions(&self.path, self.permissions.clone()).unwrap();
    }
}

#[cfg(unix)]
struct UnreadableSimilarImageFile {
    path: PathBuf,
    permissions: std::fs::Permissions,
}

#[cfg(unix)]
impl UnreadableSimilarImageFile {
    fn new(path: PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let permissions = std::fs::metadata(&path).unwrap().permissions();
        let guard = Self { path, permissions };
        std::fs::set_permissions(&guard.path, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(
            std::fs::File::open(&guard.path)
                .expect_err("permission-denial tests require a non-root user")
                .kind(),
            std::io::ErrorKind::PermissionDenied
        );
        guard
    }
}

#[cfg(unix)]
impl Drop for UnreadableSimilarImageFile {
    fn drop(&mut self) {
        std::fs::set_permissions(&self.path, self.permissions.clone()).unwrap();
    }
}

#[cfg(unix)]
#[test]
/// An unreadable folder inside the selected one no longer fails the scan (a real ~/Library
/// always has some): the groups found elsewhere are published, and the folder is counted
/// and named as not checked so the result never reads as complete.
fn similar_image_review_publishes_partial_results_naming_an_unreadable_descendant() {
    let f = SimilarReviewFixture::new();
    let nested = f.root.join("Nested");
    std::fs::create_dir(&nested).unwrap();
    let blocked = nested.join("Unreadable");
    std::fs::create_dir(&blocked).unwrap();
    // The selected root remains readable: this must exercise traversal,
    // not the selected-root registration permission check.
    let denied = UnreadableSimilarImageDirectory::new(blocked);
    assert!(std::fs::read_dir(&f.root).is_ok());
    let result = f.engine.scan_similar_images_review_selected_root(
        f.authority.clone(),
        0,
        0,
        &CancellationToken::new(),
    );
    let partial = result.expect("an unreadable descendant must not fail the scan");
    assert_eq!(partial.result.total_groups, 1);
    assert_eq!(partial.result.total_files_unverified, 1);
    assert_eq!(partial.result.issues.len(), 1);
    drop(denied);
    let recovered = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(recovered.result.total_groups, 1);
    assert_eq!(recovered.result.total_similar_images, 3);
    f.assert_unchanged();
}

#[cfg(unix)]
#[test]
/// Nothing similar among what was read, with the unreadable folder counted: the screen says
/// "nothing similar among the images checked", never a plain "no similar images".
fn similar_image_review_with_only_an_unreadable_descendant_is_qualified_not_empty_success() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let blocked = root.join("Unreadable");
    std::fs::create_dir(&blocked).unwrap();
    let denied = UnreadableSimilarImageDirectory::new(blocked);
    let engine = EmeraldEngine::new();
    let authority = engine
        .register_selected_root(root.display().to_string())
        .unwrap()
        .authority_id;
    let result = engine.scan_similar_images_review_selected_root(
        authority.clone(),
        0,
        0,
        &CancellationToken::new(),
    );
    let qualified = result.expect("an unreadable descendant must not fail the scan");
    assert_eq!(qualified.result.total_groups, 0);
    assert_eq!(qualified.result.total_files_unverified, 1);
    assert_eq!(qualified.result.issues.len(), 1);
    drop(denied);
    let recovered = engine
        .scan_similar_images_review_selected_root(authority, 0, 0, &CancellationToken::new())
        .unwrap();
    assert_eq!(recovered.result.total_groups, 0);
    assert_eq!(recovered.result.total_similar_images, 0);
}

fn trash_preview_options() -> FfiCleanupOptions {
    FfiCleanupOptions {
        use_trash: true,
        secure_delete: false,
        force: false,
        dry_run: true,
    }
}

#[cfg(unix)]
#[test]
fn similar_image_review_does_not_enter_an_excluded_unreadable_photos_library() {
    let f = SimilarReviewFixture::new();
    let library = f.root.join("Excluded.photoslibrary");
    std::fs::create_dir(&library).unwrap();
    let _denied = UnreadableSimilarImageDirectory::new(library);
    let result = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(result.result.total_groups, 1);
    assert_eq!(result.result.total_similar_images, 3);
    f.assert_unchanged();
}

#[test]
fn similar_image_review_reports_safe_decode_issue_and_keeps_healthy_review() {
    let f = SimilarReviewFixture::new();
    let malformed = f.root.join("malformed.png");
    let malformed_bytes = b"not a png".to_vec();
    std::fs::write(&malformed, &malformed_bytes).unwrap();

    let review = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();

    assert_eq!(review.result.total_images_scanned, 3);
    assert_eq!(review.result.total_images_failed, 1);
    assert_eq!(review.result.total_files_unverified, 0);
    assert_eq!(review.result.total_groups, 1);
    assert_eq!(review.result.total_similar_images, 3);
    assert_eq!(review.result.issues.len(), 1);
    assert_eq!(review.result.issues[0].display_name, "malformed.png");
    assert_eq!(
        review.result.issues[0].reason,
        crate::ffi::FfiSimilarImageFailureReason::DecodeFailed
    );
    assert!(!review.result.issues[0].display_name.contains('/'));
    assert!(review.result.groups[0]
        .images
        .iter()
        .all(|image| image.candidate_id.len() == 48));
    assert_eq!(std::fs::read(malformed).unwrap(), malformed_bytes);
    f.assert_unchanged();
}

#[cfg(unix)]
#[test]
fn similar_image_review_reports_read_issue_then_recovers_without_mutation() {
    let f = SimilarReviewFixture::new();
    let unreadable = f.root.join("unreadable.png");
    let original = std::fs::read(f.root.join("a.png")).unwrap();
    std::fs::write(&unreadable, &original).unwrap();
    let denied = UnreadableSimilarImageFile::new(unreadable.clone());

    let review = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(review.result.total_images_scanned, 3);
    assert_eq!(review.result.total_images_failed, 1);
    assert_eq!(review.result.total_files_unverified, 0);
    assert_eq!(review.result.issues[0].display_name, "unreadable.png");
    assert_eq!(
        review.result.issues[0].reason,
        crate::ffi::FfiSimilarImageFailureReason::ReadFailed
    );

    drop(denied);
    let recovered = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(recovered.result.total_images_failed, 0);
    assert_eq!(recovered.result.total_files_unverified, 0);
    assert_eq!(std::fs::read(unreadable).unwrap(), original);
    f.assert_unchanged();
}

#[test]
fn similar_image_review_distinguishes_all_failed_from_empty() {
    let temp = tempfile::tempdir().unwrap();
    let malformed_root = temp.path().join("Malformed");
    let empty_root = temp.path().join("Empty");
    std::fs::create_dir(&malformed_root).unwrap();
    std::fs::create_dir(&empty_root).unwrap();
    std::fs::write(malformed_root.join("bad.png"), b"not a png").unwrap();
    let malformed_root = malformed_root.canonicalize().unwrap();
    let empty_root = empty_root.canonicalize().unwrap();
    let engine = EmeraldEngine::new();
    let malformed_authority = engine
        .register_selected_root(malformed_root.display().to_string())
        .unwrap();
    let empty_authority = engine
        .register_selected_root(empty_root.display().to_string())
        .unwrap();

    let failed = engine
        .scan_similar_images_review_selected_root(
            malformed_authority.authority_id,
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(failed.result.total_images_scanned, 0);
    assert_eq!(failed.result.total_images_failed, 1);
    assert_eq!(failed.result.issues.len(), 1);

    let empty = engine
        .scan_similar_images_review_selected_root(
            empty_authority.authority_id,
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(empty.result.total_images_scanned, 0);
    assert_eq!(empty.result.total_images_failed, 0);
    assert!(empty.result.issues.is_empty());
}

#[test]
fn similar_image_keeper_change_preserves_partial_result_coverage() {
    let f = SimilarReviewFixture::new();
    std::fs::write(f.root.join("bad.png"), b"not a png").unwrap();
    let review = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    let new_keeper = review.result.groups[0]
        .images
        .iter()
        .find(|image| !image.is_keeper)
        .unwrap()
        .candidate_id
        .clone();

    let changed = f
        .engine
        .choose_similar_image_keeper_selected_root(
            f.authority.clone(),
            review.review_id,
            new_keeper,
        )
        .unwrap();

    assert_eq!(changed.result.total_images_failed, 1);
    assert_eq!(changed.result.issues.len(), 1);
    assert_eq!(changed.result.issues[0].display_name, "bad.png");
    assert_eq!(
        changed.result.issues[0].reason,
        crate::ffi::FfiSimilarImageFailureReason::DecodeFailed
    );
    f.assert_unchanged();
}

#[test]
fn similar_image_review_caps_issue_details_but_keeps_exact_failure_total() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    for index in 0..101 {
        std::fs::write(root.join(format!("bad-{index:03}.png")), b"not a png").unwrap();
    }
    let engine = EmeraldEngine::new();
    let authority = engine
        .register_selected_root(root.display().to_string())
        .unwrap();

    let review = engine
        .scan_similar_images_review_selected_root(
            authority.authority_id,
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();

    assert_eq!(review.result.total_images_scanned, 0);
    assert_eq!(review.result.total_images_failed, 101);
    assert_eq!(review.result.issues.len(), 100);
    assert!(review.result.issues.iter().all(|issue| {
        issue.reason == crate::ffi::FfiSimilarImageFailureReason::DecodeFailed
            && !issue.display_name.contains('/')
    }));
}

#[test]
fn similar_image_review_does_not_count_excluded_extension_or_size_as_failures() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::write(root.join("malformed.txt"), b"not an image").unwrap();
    std::fs::write(root.join("too-small.png"), b"not a png").unwrap();
    let engine = EmeraldEngine::new();
    let authority = engine
        .register_selected_root(root.display().to_string())
        .unwrap();

    let review = engine
        .scan_similar_images_review_selected_root(
            authority.authority_id,
            0,
            1024,
            &CancellationToken::new(),
        )
        .unwrap();

    assert_eq!(review.result.total_images_scanned, 0);
    assert_eq!(review.result.total_images_failed, 0);
    assert!(review.result.issues.is_empty());
}

#[test]
fn similar_image_review_cancellation_remains_an_error() {
    let f = SimilarReviewFixture::new();
    let cancellation = CancellationToken::new();
    cancellation.cancel();

    let result =
        f.engine
            .scan_similar_images_review_selected_root(f.authority.clone(), 0, 0, &cancellation);

    assert!(matches!(result, Err(EmeraldError::ScanFailed { .. })));
    f.assert_unchanged();
}

fn similar_image_limit_config(max_files: usize) -> SimilarImageConfig {
    SimilarImageConfig {
        threshold: 0,
        min_size: 0,
        max_size: 50 * 1024 * 1024,
        max_files,
    }
}

#[test]
fn similar_image_limit_ffi_retains_group_and_excludes_unprocessed_candidate_ids() {
    let f = SimilarReviewFixture::new();

    let review = f
        .engine
        .scan_similar_images_review_selected_root_with_config(
            f.authority.clone(),
            similar_image_limit_config(2),
            &CancellationToken::new(),
        )
        .unwrap();

    assert_eq!(review.result.file_limit, 2);
    assert!(review.result.file_limit_reached);
    assert_eq!(review.result.total_images_scanned, 2);
    assert_eq!(review.result.total_images_failed, 0);
    assert_eq!(review.result.total_groups, 1);
    assert_eq!(review.result.total_similar_images, 2);
    assert_eq!(review.result.groups[0].images.len(), 2);
    let processed_names: HashSet<_> = review.result.groups[0]
        .images
        .iter()
        .map(|image| image.display_name.as_str())
        .collect();
    assert_eq!(processed_names.len(), 2);
    assert!(processed_names.is_subset(&HashSet::from(["a.png", "b.png", "c.png"])));
    assert!(review.result.groups[0]
        .images
        .iter()
        .all(|image| image.candidate_id.len() == 48
            && !image.candidate_id.contains(&image.display_name)));

    let new_keeper = review.result.groups[0]
        .images
        .iter()
        .find(|image| !image.is_keeper)
        .unwrap()
        .candidate_id
        .clone();
    let changed = f
        .engine
        .choose_similar_image_keeper_selected_root(
            f.authority.clone(),
            review.review_id,
            new_keeper,
        )
        .unwrap();
    assert_eq!(changed.result.file_limit, 2);
    assert!(changed.result.file_limit_reached);
    f.assert_unchanged();
}

#[test]
fn similar_image_limit_ffi_exact_cap_is_not_reached() {
    let f = SimilarReviewFixture::new();
    let second_size = std::fs::metadata(f.root.join("b.png")).unwrap().len();
    let mut config = similar_image_limit_config(2);
    config.max_size = second_size;

    let review = f
        .engine
        .scan_similar_images_review_selected_root_with_config(
            f.authority.clone(),
            config,
            &CancellationToken::new(),
        )
        .unwrap();

    assert_eq!(review.result.total_images_scanned, 2);
    assert_eq!(review.result.total_images_failed, 0);
    assert_eq!(review.result.file_limit, 2);
    assert!(!review.result.file_limit_reached);
    f.assert_unchanged();
}

#[test]
fn similar_image_limit_ffi_keeps_partial_failures_independent() {
    let f = SimilarReviewFixture::new();
    let malformed = f.root.join("malformed.png");
    let malformed_bytes = b"not a png";
    std::fs::write(&malformed, malformed_bytes).unwrap();
    let malformed_identity = FileIdentity::capture(&malformed).unwrap();

    let review = f
        .engine
        .scan_similar_images_review_selected_root_with_config(
            f.authority.clone(),
            similar_image_limit_config(4),
            &CancellationToken::new(),
        )
        .unwrap();

    assert_eq!(review.result.total_images_scanned, 3);
    assert_eq!(review.result.total_images_failed, 1);
    assert_eq!(
        review.result.total_images_scanned + review.result.total_images_failed,
        4
    );
    assert_eq!(review.result.file_limit, 4);
    assert!(!review.result.file_limit_reached);
    assert_eq!(review.result.issues[0].display_name, "malformed.png");
    assert_eq!(std::fs::read(&malformed).unwrap(), malformed_bytes);
    assert_eq!(
        FileIdentity::capture(&malformed).unwrap(),
        malformed_identity
    );
    f.assert_unchanged();
}

#[test]
fn similar_image_limit_ffi_cancellation_remains_an_error() {
    let f = SimilarReviewFixture::new();
    let cancellation = CancellationToken::new();
    cancellation.cancel();

    let result = f
        .engine
        .scan_similar_images_review_selected_root_with_config(
            f.authority.clone(),
            similar_image_limit_config(2),
            &cancellation,
        );

    assert!(matches!(result, Err(EmeraldError::ScanFailed { .. })));
    f.assert_unchanged();
}

/// An image that changed after it was hashed cannot get cleanup authority. It leaves its
/// group and is counted as not checked; the rest of the review is still built.
#[test]
fn similar_image_review_drops_an_image_changed_after_hashing_instead_of_failing() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let pixels = image::RgbImage::from_fn(32, 32, |x, y| {
        let band = if (x / 3) % 2 == 0 { 200_u32 } else { 40_u32 };
        image::Rgb([(band + (y * 3) % 40) as u8; 3])
    });
    pixels.save(root.join("a.png")).unwrap();
    let base = std::fs::read(root.join("a.png")).unwrap();
    for (name, padding) in [("b.png", 64), ("c.png", 128)] {
        let mut bytes = base.clone();
        bytes.extend(vec![0x5a; padding]);
        std::fs::write(root.join(name), bytes).unwrap();
    }
    let mut result = crate::scanner::similar_images::SimilarImageScanner::new(
        crate::scanner::similar_images::SimilarImageConfig {
            threshold: 0,
            min_size: 0,
            ..Default::default()
        },
    )
    .scan(std::slice::from_ref(&root))
    .unwrap();
    assert_eq!(result.total_similar_images, 3);
    // Grows after hashing, before cleanup authority is captured.
    let mut grown = std::fs::read(root.join("a.png")).unwrap();
    grown.extend(vec![0x11; 32]);
    std::fs::write(root.join("a.png"), grown).unwrap();
    let engine = EmeraldEngine::new();
    assert!(engine
        .build_similar_review(&result, &root, "Selected")
        .is_err());

    EmeraldEngine::drop_changed_similar_images(&mut result, &root);
    let built = engine
        .build_similar_review(&result, &root, "Selected")
        .expect("the review is built from the images that did not change");

    assert_eq!(built.ffi_groups.len(), 1);
    assert_eq!(built.ffi_groups[0].images.len(), 2);
    assert!(built.ffi_groups[0]
        .images
        .iter()
        .all(|image| image.display_name != "a.png"));
    assert_eq!(result.total_files_unverified, 1);
    assert_eq!(result.issues.len(), 1);
}

struct SimilarReviewFixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    engine: EmeraldEngine,
    authority: String,
    review: SimilarImageReview,
    originals: Vec<(PathBuf, Vec<u8>, FileIdentity)>,
}

impl SimilarReviewFixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let pixels = image::RgbImage::from_fn(32, 32, |x, y| {
            let band = if (x / 3) % 2 == 0 { 200_u32 } else { 40_u32 };
            let shade = (band + (y * 3) % 40) as u8;
            image::Rgb([shade, shade, shade])
        });
        pixels.save(root.join("a.png")).unwrap();
        let base = std::fs::read(root.join("a.png")).unwrap();
        let mut originals = Vec::new();
        for (name, padding) in [("a.png", 0), ("b.png", 64), ("c.png", 128)] {
            let path = root.join(name);
            let mut bytes = base.clone();
            bytes.extend(vec![0x5a; padding]);
            std::fs::write(&path, &bytes).unwrap();
            let identity = FileIdentity::capture(&path).unwrap();
            originals.push((path, bytes, identity));
        }
        let engine = EmeraldEngine::new();
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap()
            .authority_id;
        let review = engine
            .scan_similar_images_review_selected_root(
                authority.clone(),
                0,
                0,
                &CancellationToken::new(),
            )
            .unwrap();
        assert_eq!(review.result.total_groups, 1);
        assert_eq!(review.result.total_similar_images, 3);
        Self {
            _temp: temp,
            root,
            engine,
            authority,
            review,
            originals,
        }
    }

    fn id(&self, name: &str) -> String {
        self.review.result.groups[0]
            .images
            .iter()
            .find(|i| i.display_name == name)
            .unwrap()
            .candidate_id
            .clone()
    }

    fn change(&self, name: &str) -> Result<SimilarImageReview, EmeraldError> {
        self.engine.choose_similar_image_keeper_selected_root(
            self.authority.clone(),
            self.review.review_id.clone(),
            self.id(name),
        )
    }

    fn preview(&self, review_id: &str, names: &[&str]) -> Result<FfiCleanupResult, EmeraldError> {
        {
            self.engine.cleanup_similar_images_review_selected_root(
                self.authority.clone(),
                review_id.to_owned(),
                names.iter().map(|name| self.id(name)).collect(),
                trash_preview_options(),
            )
        }
    }

    fn assert_unchanged(&self) {
        for (path, bytes, identity) in &self.originals {
            assert_eq!(std::fs::read(path).unwrap(), *bytes);
            assert_eq!(FileIdentity::capture(path).unwrap(), *identity);
        }
    }
}

#[test]
fn similar_image_review_competing_preparations_publish_only_one() {
    let f = SimilarReviewFixture::new();
    let first = f
        .engine
        .prepare_similar_image_keeper_change(
            f.authority.clone(),
            f.review.review_id.clone(),
            f.id("a.png"),
        )
        .unwrap();
    let second = f
        .engine
        .prepare_similar_image_keeper_change(
            f.authority.clone(),
            f.review.review_id.clone(),
            f.id("b.png"),
        )
        .unwrap();
    let published = f.engine.publish_similar_image_keeper_change(first).unwrap();
    assert!(f
        .engine
        .publish_similar_image_keeper_change(second)
        .is_err());
    assert_eq!(published.groups[0].keeper_candidate_id, f.id("a.png"));
    assert!(f.preview(&published.review_id, &["c.png"]).is_ok());
    f.assert_unchanged();
}

#[test]
fn similar_image_review_cleanup_consumption_prevents_late_keeper_publication() {
    let f = SimilarReviewFixture::new();
    let prepared = f
        .engine
        .prepare_similar_image_keeper_change(
            f.authority.clone(),
            f.review.review_id.clone(),
            f.id("a.png"),
        )
        .unwrap();
    assert!(f.preview(&f.review.review_id, &["a.png"]).is_ok());
    assert!(f
        .engine
        .publish_similar_image_keeper_change(prepared)
        .is_err());
    assert!(f.change("a.png").is_err());
    f.assert_unchanged();
}

#[test]
fn similar_image_review_new_scan_prevents_late_keeper_publication() {
    let f = SimilarReviewFixture::new();
    let prepared = f
        .engine
        .prepare_similar_image_keeper_change(
            f.authority.clone(),
            f.review.review_id.clone(),
            f.id("a.png"),
        )
        .unwrap();
    let scanned = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(f
        .engine
        .publish_similar_image_keeper_change(prepared)
        .is_err());
    let current = f.engine.similar_image_preview.lock().unwrap();
    assert_eq!(
        current.as_ref().unwrap().review.review_id,
        scanned.review_id
    );
    f.assert_unchanged();
}

#[test]
fn similar_image_review_rechecks_authority_expiry_and_root_before_publication() {
    for event in ["revoke", "expire", "replace"] {
        let f = SimilarReviewFixture::new();
        let prepared = f
            .engine
            .prepare_similar_image_keeper_change(
                f.authority.clone(),
                f.review.review_id.clone(),
                f.id("a.png"),
            )
            .unwrap();
        match event {
            "revoke" => {
                f.engine.revoke_selected_root(f.authority.clone());
            }
            "expire" => {
                f.engine
                    .similar_image_preview
                    .lock()
                    .unwrap()
                    .as_mut()
                    .unwrap()
                    .captured_at =
                    Instant::now() - EmeraldEngine::CLEANUP_PREVIEW_TTL - Duration::from_secs(1);
            }
            "replace" => {
                std::fs::rename(&f.root, f._temp.path().join("Moved")).unwrap();
                std::fs::create_dir(&f.root).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            f.engine
                .publish_similar_image_keeper_change(prepared)
                .is_err(),
            "{event}"
        );
        if event != "replace" {
            f.assert_unchanged();
        }
    }
}

#[test]
fn similar_image_review_change_and_noop_do_not_extend_original_expiry() {
    let f = SimilarReviewFixture::new();
    let captured = Instant::now() - Duration::from_secs(60);
    f.engine
        .similar_image_preview
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .captured_at = captured;
    f.change("c.png").unwrap();
    assert_eq!(
        f.engine
            .similar_image_preview
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .captured_at,
        captured
    );
    let changed = f.change("a.png").unwrap();
    assert_eq!(
        f.engine
            .similar_image_preview
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .captured_at,
        captured
    );
    f.engine
        .similar_image_preview
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .captured_at = Instant::now() - EmeraldEngine::CLEANUP_PREVIEW_TTL - Duration::from_secs(1);
    assert!(f
        .engine
        .choose_similar_image_keeper_selected_root(
            f.authority.clone(),
            changed.review_id.clone(),
            f.id("b.png"),
        )
        .is_err());
    assert!(f.preview(&changed.review_id, &["b.png"]).is_err());
    f.assert_unchanged();
}

#[test]
fn similar_image_review_rejects_expired_selected_root_authority() {
    let f = SimilarReviewFixture::new();
    let authority = {
        let mut registry = SelectedRootRegistry::with_limits(Duration::ZERO, 64);
        let authority = registry.register(&f.root).unwrap().authority_id;
        *f.engine.selected_roots.lock().unwrap() = registry;
        authority
    };
    assert!(f
        .engine
        .choose_similar_image_keeper_selected_root(
            authority.clone(),
            f.review.review_id.clone(),
            f.id("a.png"),
        )
        .is_err());
    let result = {
        f.engine.cleanup_similar_images_review_selected_root(
            authority,
            f.review.review_id.clone(),
            vec![f.id("a.png")],
            trash_preview_options(),
        )
    };
    assert!(result.is_err());
    f.assert_unchanged();
}

#[test]
fn similar_image_review_rejects_new_keeper_changed_after_publication() {
    let f = SimilarReviewFixture::new();
    let changed = f.change("a.png").unwrap();
    std::fs::write(f.root.join("a.png"), b"changed keeper").unwrap();
    assert!(f.preview(&changed.review_id, &["c.png"]).is_err());
    assert_eq!(
        std::fs::read(f.root.join("c.png")).unwrap(),
        f.originals[2].1
    );
}

#[test]
fn similar_image_review_rejects_equal_content_replacement_and_missing_keeper() {
    for event in ["replace", "missing"] {
        let f = SimilarReviewFixture::new();
        let path = f.root.join("c.png");
        std::fs::rename(&path, f.root.join("saved.bin")).unwrap();
        if event == "replace" {
            std::fs::write(&path, &f.originals[2].1).unwrap();
            assert_ne!(FileIdentity::capture(&path).unwrap(), f.originals[2].2);
        }
        assert!(f.change("a.png").is_err(), "{event}");
        assert!(
            f.preview(&f.review.review_id, &["a.png"]).is_err(),
            "{event}"
        );
        assert_eq!(
            std::fs::read(f.root.join("a.png")).unwrap(),
            f.originals[0].1
        );
        assert_eq!(
            std::fs::read(f.root.join("saved.bin")).unwrap(),
            f.originals[2].1
        );
    }
}

#[test]
fn similar_image_review_revocation_after_lease_resolution_prevents_consumption() {
    let f = SimilarReviewFixture::new();
    let _previous_lease = f.engine.resolve_selected_root(&f.authority).unwrap();
    assert!(f.engine.revoke_selected_root(f.authority.clone()));
    let prepared = f.engine.prepare_similar_image_cleanup_plan_for_root(
        vec![f.id("a.png")],
        &trash_preview_options(),
        &f.authority,
        Some(&f.review.review_id),
    );
    assert!(
        prepared.is_err(),
        "a previously resolved lease must not bypass revocation"
    );
    assert_eq!(
        f.engine
            .similar_image_preview
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .review
            .review_id,
        f.review.review_id,
        "revoked authority must not consume a review"
    );
    f.assert_unchanged();
}

#[test]
fn similar_image_review_rejects_digest_change_even_when_file_identity_matches() {
    for (modified, chosen) in [("c.png", "a.png"), ("b.png", "b.png"), ("b.png", "a.png")] {
        let f = SimilarReviewFixture::new();
        let path = f.root.join(modified);
        let before = FileIdentity::capture(&path).unwrap();
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(mtime))
            .unwrap();
        assert_eq!(
            FileIdentity::capture(&path).unwrap(),
            before,
            "fixture isolates digest validation"
        );
        assert!(
            f.change(chosen).is_err(),
            "scan digest must remain authoritative for {modified}"
        );
    }
}

#[test]
fn similar_image_review_reports_tied_and_unique_resolution_reasons() {
    let f = SimilarReviewFixture::new();
    for path in ["b.png", "c.png"] {
        std::fs::write(f.root.join(path), &f.originals[0].1).unwrap();
    }
    let tied = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(tied.result.total_groups, 1);
    assert_eq!(
        tied.groups[0].reason,
        SimilarImageKeeperReason::TiedNeedsComparison
    );
    assert_eq!(
        tied.result.groups[0]
            .images
            .iter()
            .find(|i| i.is_keeper)
            .unwrap()
            .display_name,
        "a.png"
    );
    let image = image::open(f.root.join("a.png")).unwrap().to_rgb8();
    image::imageops::resize(&image, 64, 64, image::imageops::FilterType::Nearest)
        .save(f.root.join("c.png"))
        .unwrap();
    let large = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(large.result.total_groups, 1);
    assert_eq!(large.result.total_similar_images, 3);
    assert_eq!(
        large.groups[0].reason,
        SimilarImageKeeperReason::HighestResolution
    );
    assert_eq!(
        large.result.groups[0]
            .images
            .iter()
            .find(|i| i.is_keeper)
            .unwrap()
            .display_name,
        "c.png"
    );
}

#[test]
fn similar_image_review_changing_one_group_preserves_other_groups_and_totals() {
    let f = SimilarReviewFixture::new();
    let other = image::RgbImage::from_fn(72, 64, |x, y| {
        let value = ((((x / 8) + (y / 8)) % 3) * 70 + 30) as u8;
        image::Rgb([value, value, value])
    });
    for name in ["d.png", "e.png"] {
        other.save(f.root.join(name)).unwrap();
    }
    let before = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(before.result.total_groups, 2);
    assert_eq!(before.result.total_similar_images, 5);
    let target_index = before
        .result
        .groups
        .iter()
        .position(|g| g.images.iter().any(|i| i.display_name == "a.png"))
        .unwrap();
    let other_index = 1 - target_index;
    let target = before.result.groups[target_index]
        .images
        .iter()
        .find(|i| i.display_name == "a.png")
        .unwrap();
    let changed = f
        .engine
        .choose_similar_image_keeper_selected_root(
            f.authority.clone(),
            before.review_id.clone(),
            target.candidate_id.clone(),
        )
        .unwrap();
    assert_eq!(
        changed.groups[target_index].reason,
        SimilarImageKeeperReason::ChosenByUser
    );
    assert_eq!(
        changed.groups[other_index].group_id,
        before.groups[other_index].group_id
    );
    assert_eq!(
        changed.groups[other_index].keeper_candidate_id,
        before.groups[other_index].keeper_candidate_id
    );
    assert_eq!(
        changed.groups[other_index].reason,
        before.groups[other_index].reason
    );
    assert_eq!(
        changed.result.groups[other_index].recoverable_size,
        before.result.groups[other_index].recoverable_size
    );
    assert_eq!(
        changed.result.total_recoverable_size,
        before.result.total_recoverable_size + 128
    );
    assert_eq!(changed.result.total_images_scanned, 5);
    assert!(changed
        .result
        .groups
        .iter()
        .all(|g| g.images.iter().filter(|i| i.is_keeper).count() == 1));
    f.assert_unchanged();
}

#[test]
fn similar_image_review_change_rotates_version_not_membership_and_preserves_files() {
    let f = SimilarReviewFixture::new();
    assert_eq!(
        f.review.groups[0].reason,
        SimilarImageKeeperReason::LargerSameResolution
    );
    assert_eq!(f.review.groups[0].keeper_candidate_id, f.id("c.png"));
    let changed = f.change("a.png").unwrap();
    assert_ne!(changed.review_id, f.review.review_id);
    assert_eq!(changed.review_id.len(), 48);
    assert_eq!(changed.groups[0].group_id, f.review.groups[0].group_id);
    assert_eq!(changed.groups[0].group_id.len(), 48);
    assert_eq!(
        changed.groups[0].reason,
        SimilarImageKeeperReason::ChosenByUser
    );
    assert_eq!(changed.groups[0].keeper_candidate_id, f.id("a.png"));
    let group = &changed.result.groups[0];
    assert_eq!(group.images.iter().filter(|i| i.is_keeper).count(), 1);
    assert!(
        group
            .images
            .iter()
            .find(|i| i.display_name == "a.png")
            .unwrap()
            .is_keeper
    );
    assert_eq!(group.keeper_candidate_id, f.id("a.png"));
    for i in &group.images {
        assert_eq!(i.candidate_id, f.id(&i.display_name));
    }
    let base = f.originals[0].1.len() as u64;
    assert_eq!(group.total_size, base * 3 + 192);
    assert_eq!(group.recoverable_size, base * 2 + 192);
    assert_eq!(changed.result.total_recoverable_size, base * 2 + 192);
    assert_eq!(changed.result.total_images_scanned, 3);
    assert_eq!(f.review.result.total_files_unverified, 0);
    assert_eq!(
        changed.result.total_files_unverified,
        f.review.result.total_files_unverified
    );
    assert_eq!(
        changed.result.scan_duration_ms,
        f.review.result.scan_duration_ms
    );
    let preview = f.preview(&changed.review_id, &["c.png"]).unwrap();
    assert!(preview.is_dry_run);
    assert_eq!(preview.planned_files, 1);
    assert_eq!(preview.bytes_freed, base + 128);
    assert_eq!(preview.files_deleted, 0);
    assert_eq!(preview.logical_bytes_removed, 0);
    assert_eq!(preview.bytes_ready_to_reclaim, 0);
    assert!(f.preview(&changed.review_id, &["b.png"]).is_err());
    f.assert_unchanged();
}

#[test]
fn similar_image_review_stale_requests_cannot_consume_new_review() {
    let f = SimilarReviewFixture::new();
    let changed = f.change("a.png").unwrap();
    assert!(f.change("b.png").is_err());
    assert!(f.preview(&f.review.review_id, &["b.png"]).is_err());
    let legacy = {
        f.engine.cleanup_similar_images_selected_root(
            f.authority.clone(),
            vec![f.id("b.png")],
            trash_preview_options(),
        )
    };
    assert!(
        legacy.is_err(),
        "versionless adapter cannot bypass changed review"
    );
    assert!(f.preview(&changed.review_id, &["b.png"]).is_ok());
    f.assert_unchanged();
}

#[test]
fn similar_image_review_new_keeper_is_not_a_cleanup_candidate() {
    let f = SimilarReviewFixture::new();
    let changed = f.change("a.png").unwrap();
    assert!(f.preview(&changed.review_id, &["a.png"]).is_err());
    assert!(
        f.preview(&changed.review_id, &["b.png"]).is_err(),
        "invalid current selection consumes review"
    );
    f.assert_unchanged();
}

#[test]
fn similar_image_review_change_rejects_forged_and_revoked_authority() {
    let f = SimilarReviewFixture::new();
    for (authority, review, candidate) in [
        (f.authority.clone(), "forged".into(), f.id("a.png")),
        (
            f.authority.clone(),
            f.review.review_id.clone(),
            "forged".into(),
        ),
        ("forged".into(), f.review.review_id.clone(), f.id("a.png")),
    ] {
        assert!(f
            .engine
            .choose_similar_image_keeper_selected_root(authority, review, candidate)
            .is_err());
    }
    assert!(f.engine.revoke_selected_root(f.authority.clone()));
    assert!(f.change("a.png").is_err());
    assert!(f.preview(&f.review.review_id, &["b.png"]).is_err());
    f.assert_unchanged();
}

#[test]
fn similar_image_review_change_rejects_changed_old_new_and_other_candidates() {
    for name in ["a.png", "b.png", "c.png"] {
        let f = SimilarReviewFixture::new();
        std::fs::write(f.root.join(name), b"changed after scan").unwrap();
        assert!(
            f.change("a.png").is_err(),
            "must not adopt changed scan object: {name}"
        );
        for (path, bytes, identity) in &f.originals {
            if path.file_name().unwrap() != name {
                assert_eq!(std::fs::read(path).unwrap(), *bytes);
                assert_eq!(FileIdentity::capture(path).unwrap(), *identity);
            }
        }
    }
}

#[test]
fn similar_image_review_noop_keeps_version_and_rescan_restores_recommendation() {
    let f = SimilarReviewFixture::new();
    let same = f.change("c.png").unwrap();
    assert_eq!(same.review_id, f.review.review_id);
    assert_eq!(
        same.groups[0].reason,
        SimilarImageKeeperReason::LargerSameResolution
    );
    let changed = f.change("a.png").unwrap();
    let scan = f
        .engine
        .scan_similar_images_review_selected_root(
            f.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_ne!(scan.review_id, changed.review_id);
    assert_ne!(scan.groups[0].group_id, changed.groups[0].group_id);
    assert_eq!(
        scan.groups[0].reason,
        SimilarImageKeeperReason::LargerSameResolution
    );
    assert_eq!(
        scan.result.groups[0]
            .images
            .iter()
            .find(|i| i.is_keeper)
            .unwrap()
            .display_name,
        "c.png"
    );
    assert!(f.preview(&changed.review_id, &["b.png"]).is_err());
    f.assert_unchanged();
}

#[test]
fn similar_image_cleanup_rejects_changed_keeper_before_approving_other() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let keeper_path = root.join("a.png");
    let other_path = root.join("b.png");
    let pixels = image::RgbImage::from_fn(32, 32, |x, y| {
        let band = if (x / 3) % 2 == 0 { 200_u32 } else { 40_u32 };
        let shade = (band + (y * 3) % 40) as u8;
        image::Rgb([shade, shade, shade])
    });
    pixels.save(&keeper_path).unwrap();
    pixels.save(&other_path).unwrap();
    let before = std::fs::read(&other_path).unwrap();
    let engine = EmeraldEngine::new();
    let authority = engine
        .register_selected_root(root.display().to_string())
        .unwrap();
    let result = engine
        .scan_similar_images_selected_root(
            authority.authority_id.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(result.total_groups, 1);
    let group = &result.groups[0];
    assert_eq!(
        group
            .images
            .iter()
            .find(|item| item.is_keeper)
            .unwrap()
            .display_name,
        "a.png"
    );
    let candidate = group.images.iter().find(|item| !item.is_keeper).unwrap();
    std::fs::write(&keeper_path, b"changed since scan").unwrap();
    let preview = {
        engine.cleanup_similar_images_selected_root(
            authority.authority_id,
            vec![candidate.candidate_id.clone()],
            trash_preview_options(),
        )
    };
    assert!(
        preview.is_err(),
        "changed keeper cannot protect deletion of the other photo"
    );
    assert_eq!(std::fs::read(&other_path).unwrap(), before);
}

#[test]
fn photos_library_components_are_never_raw_similar_image_candidates() {
    assert!(EmeraldEngine::is_photos_library_path(std::path::Path::new(
        "/Users/me/Pictures/Photos Library.photoslibrary/originals/a.jpg"
    )));
    assert!(!EmeraldEngine::is_photos_library_path(
        std::path::Path::new("/Users/me/Pictures/album.photos/a.jpg")
    ));
}

#[cfg(unix)]
#[test]
fn canonical_photos_library_aliases_are_not_offered_or_authorized() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("Photos Library.photoslibrary");
    std::fs::create_dir(&library).unwrap();
    let target = library.join("inside.png");
    let keeper = temp.path().join("keeper.png");
    let alias = temp.path().join("outside.png");
    let pixels = image::RgbImage::from_pixel(10, 10, image::Rgb([12, 34, 56]));
    pixels.save(&target).unwrap();
    pixels.save(&keeper).unwrap();
    symlink(&target, &alias).unwrap();

    assert!(EmeraldEngine::is_photos_library_path(&target));
    assert!(
        EmeraldEngine::is_photos_library_path(&alias),
        "a lexical alias resolving into Photos must be rejected"
    );

    let engine = EmeraldEngine::new();
    let authority = engine
        .register_selected_root(temp.path().canonicalize().unwrap().display().to_string())
        .unwrap();
    let result = engine
        .scan_similar_images_selected_root(authority.authority_id, 0, 0, &CancellationToken::new())
        .unwrap();
    assert!(
        result.groups.is_empty(),
        "Photos aliases must not be offered"
    );
    assert_eq!(
        result.total_images_scanned, 1,
        "nested Photos library contents must be pruned before any image read"
    );

    for candidate in [&target, &alias] {
        assert!(matches!(
            engine.install_cleanup_preview_entries(
                FfiFeature::SimilarImagesClean,
                [(candidate.to_path_buf(), 1, true)],
            ),
            Err(EmeraldError::PermissionDenied { .. })
        ));
    }
}

#[test]
fn similar_images_selected_root_is_opaque_and_excludes_other_roots() {
    let fixture = tempfile::tempdir().unwrap();
    let selected_root = fixture.path().join("Selected Folder");
    let outside_root = fixture.path().join("Outside Folder");
    std::fs::create_dir(&selected_root).unwrap();
    std::fs::create_dir(&outside_root).unwrap();
    let pattern = image::RgbImage::from_fn(32, 32, |x, y| {
        let bright = if (x / 3) % 2 == 0 { 200_u32 } else { 40_u32 };
        let shade = ((bright + (y * 3) % 40).min(255)) as u8;
        image::Rgb([shade, shade, shade])
    });
    pattern.save(selected_root.join("keeper.png")).unwrap();
    pattern.save(selected_root.join("similar.png")).unwrap();
    pattern.save(outside_root.join("outside-a.png")).unwrap();
    pattern.save(outside_root.join("outside-b.png")).unwrap();
    let selected_root = selected_root.canonicalize().unwrap();

    let engine = EmeraldEngine::new();
    let authority = engine
        .register_selected_root(selected_root.display().to_string())
        .unwrap();
    let result = engine
        .scan_similar_images_selected_root(authority.authority_id, 0, 0, &CancellationToken::new())
        .unwrap();

    assert_eq!(result.total_groups, 1);
    assert!(result.groups[0]
        .images
        .iter()
        .all(|image| image.candidate_id.len() == 48
            && image.location_label == authority.safe_label
            && !image.display_name.contains('/')));
    assert!(result.groups[0]
        .images
        .iter()
        .all(|image| !image.display_name.contains("outside")));
    assert!(
        result.groups[0]
            .images
            .iter()
            .filter(|image| image.is_keeper)
            .count()
            == 1
    );
}

#[test]
fn similar_image_keeper_ranking_protects_larger_candidate_and_previews_only_other() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let smaller_path = root.join("a-original.png");
    let larger_path = root.join("z-copy.png");
    let pattern = image::RgbImage::from_fn(32, 32, |x, y| {
        let band = if (x / 3) % 2 == 0 { 200_u32 } else { 40_u32 };
        let shade = (band + (y * 3) % 40) as u8;
        image::Rgb([shade, shade, shade])
    });
    pattern.save(&smaller_path).unwrap();
    let smaller_bytes = std::fs::read(&smaller_path).unwrap();
    let mut larger_bytes = smaller_bytes.clone();
    // PNG permits the decoder to finish at IEND. Extra bytes make a larger
    // valid input without changing pixels; size is not proof of quality.
    larger_bytes.extend_from_slice(&[0x5a; 128]);
    std::fs::write(&larger_path, &larger_bytes).unwrap();
    assert_eq!(
        image::open(&smaller_path).unwrap().to_rgb8(),
        image::open(&larger_path).unwrap().to_rgb8()
    );
    let smaller_identity = FileIdentity::capture(&smaller_path).unwrap();
    let larger_identity = FileIdentity::capture(&larger_path).unwrap();
    let smaller_size = smaller_bytes.len() as u64;

    let engine = EmeraldEngine::new();
    let authority = engine
        .register_selected_root(root.display().to_string())
        .unwrap();
    let scan = engine
        .scan_similar_images_selected_root(
            authority.authority_id.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert_eq!(scan.total_groups, 1);
    assert_eq!(scan.total_images_scanned, 2);
    assert_eq!(scan.total_similar_images, 2);
    assert_eq!(scan.total_recoverable_size, smaller_size);
    let group = &scan.groups[0];
    assert_eq!(group.total_size, smaller_size * 2 + 128);
    assert_eq!(group.recoverable_size, smaller_size);
    assert_eq!(
        group.images.iter().filter(|image| image.is_keeper).count(),
        1
    );
    let keeper = group.images.iter().find(|image| image.is_keeper).unwrap();
    assert_eq!(keeper.display_name, "z-copy.png");
    assert_eq!(keeper.candidate_id, group.keeper_candidate_id);
    assert!(group
        .images
        .iter()
        .all(|image| image.candidate_id.len() == 48
            && !image.candidate_id.contains('/')
            && image.location_label == authority.safe_label));

    let preview_candidate = |candidate_id: String| {
        {
            engine.cleanup_similar_images_selected_root(
                authority.authority_id.clone(),
                vec![candidate_id],
                trash_preview_options(),
            )
        }
    };
    let rejected = preview_candidate(keeper.candidate_id.clone());
    assert!(matches!(
        rejected,
        Err(EmeraldError::PermissionDenied { .. })
    ));

    // Rejection consumes the review. Only a fresh scan may authorize another request.
    let old_candidate = group.images.iter().find(|image| !image.is_keeper).unwrap();
    assert!(matches!(
        preview_candidate(old_candidate.candidate_id.clone()),
        Err(EmeraldError::PermissionDenied { .. })
    ));
    let rescan = engine
        .scan_similar_images_selected_root(
            authority.authority_id.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    let candidate = rescan.groups[0]
        .images
        .iter()
        .find(|image| !image.is_keeper)
        .unwrap();
    assert_eq!(candidate.display_name, "a-original.png");
    let preview = preview_candidate(candidate.candidate_id.clone()).unwrap();
    assert!(preview.is_dry_run);
    assert_eq!(preview.mode, FfiDeletionMode::Trash);
    assert_eq!(preview.planned_files, 1);
    assert_eq!(preview.files_deleted, 0);
    assert_eq!(preview.logical_bytes_removed, 0);
    // Legacy bytes_freed carries the preview's candidate size, not an outcome.
    assert_eq!(preview.bytes_freed, smaller_size);
    assert_eq!(preview.bytes_ready_to_reclaim, 0);
    assert_eq!(preview.available_capacity_delta, 0);
    assert!(!preview.available_capacity_measured);
    assert!(preview.errors.is_empty());
    assert!(matches!(
        preview_candidate(candidate.candidate_id.clone()),
        Err(EmeraldError::PermissionDenied { .. })
    ));
    assert_eq!(std::fs::read(&smaller_path).unwrap(), smaller_bytes);
    assert_eq!(std::fs::read(&larger_path).unwrap(), larger_bytes);
    assert_eq!(
        FileIdentity::capture(&smaller_path).unwrap(),
        smaller_identity
    );
    assert_eq!(
        FileIdentity::capture(&larger_path).unwrap(),
        larger_identity
    );
}

#[test]
fn similar_image_thumbnail_is_bounded_opaque_and_keeps_review_alive() {
    let fixture = tempfile::tempdir().unwrap();
    let selected_root = fixture.path().join("Selected Photos");
    std::fs::create_dir(&selected_root).unwrap();
    let pattern = image::RgbImage::from_fn(640, 480, |x, y| {
        let band = if (x / 64) % 2 == 0 { 210_u32 } else { 35_u32 };
        let shade = ((band + (y / 24) % 32).min(255)) as u8;
        image::Rgb([shade, shade.saturating_sub(12), shade.saturating_add(8)])
    });
    pattern.save(selected_root.join("keeper.png")).unwrap();
    pattern.save(selected_root.join("similar.png")).unwrap();
    let selected_root = selected_root.canonicalize().unwrap();

    let engine = EmeraldEngine::new();
    let authority = engine
        .register_selected_root(selected_root.display().to_string())
        .unwrap();
    let result = engine
        .scan_similar_images_selected_root(
            authority.authority_id.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    let candidate = result.groups[0].images[0].clone();
    let candidate_id = candidate.candidate_id.clone();

    let encoded = engine
        .similar_image_thumbnail_selected_root(
            authority.authority_id.clone(),
            candidate_id.clone(),
            192,
        )
        .unwrap();
    let thumbnail = image::load_from_memory(&encoded).unwrap();
    assert!(thumbnail.width() <= 192);
    assert!(thumbnail.height() <= 192);
    assert!(!encoded.is_empty());

    let changed = image::RgbImage::from_pixel(640, 480, image::Rgb([4, 8, 16]));
    changed
        .save(selected_root.join(candidate.display_name))
        .unwrap();
    assert!(matches!(
        engine.similar_image_thumbnail_selected_root(
            authority.authority_id.clone(),
            candidate_id,
            192,
        ),
        Err(EmeraldError::PermissionDenied { .. })
    ));

    assert!(matches!(
        engine.similar_image_thumbnail_selected_root(
            authority.authority_id,
            "not-an-issued-candidate".into(),
            192,
        ),
        Err(EmeraldError::PermissionDenied { .. })
    ));
}

#[test]
fn similar_image_cleanup_rejects_keeper_and_replaced_selected_root() {
    let fixture = tempfile::tempdir().unwrap();
    let selected_root = fixture.path().join("Selected Folder");
    let scanned_root = fixture.path().join("Scanned Folder");
    std::fs::create_dir(&selected_root).unwrap();
    let pattern = image::RgbImage::from_fn(32, 32, |x, y| {
        let bright = if (x / 3) % 2 == 0 { 200_u32 } else { 40_u32 };
        let shade = ((bright + (y * 3) % 40).min(255)) as u8;
        image::Rgb([shade, shade, shade])
    });
    pattern.save(selected_root.join("keeper.png")).unwrap();
    pattern.save(selected_root.join("similar.png")).unwrap();
    let selected_root = selected_root.canonicalize().unwrap();
    let engine = EmeraldEngine::new();
    let scan_authority = engine
        .register_selected_root(selected_root.display().to_string())
        .unwrap();
    let scan = engine
        .scan_similar_images_selected_root(
            scan_authority.authority_id.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(engine.revoke_selected_root(scan_authority.authority_id));
    let keeper_id = scan.groups[0].keeper_candidate_id.clone();

    let same_root_authority = engine
        .register_selected_root(selected_root.display().to_string())
        .unwrap();
    let mut options = trash_preview_options();
    options.dry_run = true;
    let keeper_rejected = {
        engine.cleanup_similar_images_selected_root(
            same_root_authority.authority_id,
            vec![keeper_id],
            options.clone(),
        )
    };
    assert!(matches!(
        keeper_rejected,
        Err(EmeraldError::PermissionDenied { .. })
    ));

    let rescan_authority = engine
        .register_selected_root(selected_root.display().to_string())
        .unwrap();
    let rescan = engine
        .scan_similar_images_selected_root(
            rescan_authority.authority_id.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(engine.revoke_selected_root(rescan_authority.authority_id));
    let removable_id = rescan.groups[0]
        .images
        .iter()
        .find(|image| !image.is_keeper)
        .unwrap()
        .candidate_id
        .clone();
    std::fs::rename(&selected_root, &scanned_root).unwrap();
    std::fs::create_dir(&selected_root).unwrap();
    let replacement_authority = engine
        .register_selected_root(selected_root.display().to_string())
        .unwrap();
    let replaced_rejected = {
        engine.cleanup_similar_images_selected_root(
            replacement_authority.authority_id,
            vec![removable_id],
            options,
        )
    };

    assert!(matches!(
        replaced_rejected,
        Err(EmeraldError::PermissionDenied { .. })
    ));
    assert!(scanned_root.join("keeper.png").exists());
    assert!(scanned_root.join("similar.png").exists());
}
