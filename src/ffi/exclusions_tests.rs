#![cfg(test)]

use super::*;
use std::sync::{Arc, Mutex};

struct Quiet;
impl FfiProgressCallback for Quiet {
    fn on_progress(&self, _: FfiProgressInfo) {}
}

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<String>>>);
impl FfiStorageItemActionCallback for Recorder {
    fn dispatch(&self, _: FfiStorageItemAction, path: String) -> bool {
        self.0.lock().unwrap().push(path);
        true
    }
}

/// One engine, one selected folder, and an exclusion list of its own that the
/// central mutation check reads too.
struct Fixture {
    _temp: tempfile::TempDir,
    engine: EmeraldEngine,
    authority: String,
    root: PathBuf,
}

impl Fixture {
    fn new(files: &[&str]) -> Self {
        Self::named("Selected", files)
    }

    fn named(root_name: &str, files: &[&str]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(root_name);
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        for relative in files {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![7_u8; 4096]).unwrap();
        }
        let engine =
            EmeraldEngine::with_exclusion_store_for_tests(temp.path().join("exclusions.json"));
        let authority = engine
            .register_selected_root(root.display().to_string())
            .unwrap()
            .authority_id;
        Self {
            _temp: temp,
            engine,
            authority,
            root,
        }
    }

    fn exclude(&self, relative: &str) -> FfiExclusionAdd {
        self.engine
            .add_exclusion_path(self.root.join(relative).display().to_string())
            .unwrap()
    }

    fn large_files(&self) -> FfiLargeFileScanResult {
        self.engine
            .scan_large_files_selected_root(
                self.authority.clone(),
                0,
                100,
                &CancellationToken::new(),
            )
            .unwrap()
    }

    fn listed(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .large_files()
            .files
            .iter()
            .map(|file| {
                if file.relative_location.is_empty() {
                    file.display_name.clone()
                } else {
                    format!("{}/{}", file.relative_location, file.display_name)
                }
            })
            .collect();
        names.sort();
        names
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        crate::cleaner::user_exclusions::install_for_this_thread(None);
    }
}

#[test]
fn settings_exclusions_add_once_list_with_path_and_date_and_remove() {
    let fixture = Fixture::new(&["Archive/old.bin"]);

    let added = fixture.exclude("Archive");
    assert_eq!(added.outcome, FfiExclusionAddOutcome::Added);
    assert_eq!(added.exclusion.display_name, "Archive");
    assert_eq!(
        added.exclusion.path,
        fixture.root.join("Archive").display().to_string()
    );
    assert_eq!(added.exclusion.kind, FfiExclusionKind::Path);
    assert!(added.exclusion.created_unix_ms > 0);
    assert_eq!(
        fixture.exclude("Archive").outcome,
        FfiExclusionAddOutcome::AlreadyExcluded
    );
    assert_eq!(
        fixture.exclude("Archive/old.bin").outcome,
        FfiExclusionAddOutcome::CoveredByFolder
    );

    let listed = fixture.engine.list_exclusions().unwrap();
    assert_eq!(listed.len(), 1);
    assert!(fixture
        .engine
        .revoke_selected_storage_exclusion(listed[0].exclusion_id.clone()));
    assert!(fixture.engine.list_exclusions().unwrap().is_empty());
    assert!(
        fixture.root.join("Archive/old.bin").exists(),
        "removing a rule never touches the file"
    );
}

#[test]
fn an_exclusion_that_cannot_be_saved_is_reported_as_a_failure() {
    let fixture = Fixture::new(&["a.bin"]);
    *fixture.engine.storage_exclusions.lock().unwrap() = StorageExclusionStore::unavailable();

    assert!(fixture
        .engine
        .add_exclusion_path(fixture.root.join("a.bin").display().to_string())
        .is_err());
}

// Purge `LargeFileExclusionTests.excludedFolderAndFileAreNeverListed`, through the engine.
#[test]
fn large_files_leave_out_excluded_files_and_folders_but_not_a_similar_sibling() {
    let fixture = Fixture::new(&[
        "keep.bin",
        "skip.bin",
        "Archive/old.bin",
        "Archive/Deep/older.bin",
        "Archived/neighbour.bin",
    ]);
    fixture.exclude("Archive");
    fixture.exclude("skip.bin");

    assert_eq!(fixture.listed(), vec!["Archived/neighbour.bin", "keep.bin"]);
    assert_eq!(fixture.large_files().excluded_count, 2);
}

#[test]
fn excluding_the_scanned_folder_lists_nothing() {
    let fixture = Fixture::new(&["a.bin", "Sub/b.bin"]);
    fixture
        .engine
        .add_exclusion_path(fixture.root.display().to_string())
        .unwrap();

    assert!(fixture.listed().is_empty());
}

#[cfg(unix)]
#[test]
fn an_exclusion_added_through_a_symlink_matches_the_real_folder() {
    let fixture = Fixture::new(&["Real/clip.mov", "other.mov"]);
    let link = fixture._temp.path().join("link-to-real");
    std::os::unix::fs::symlink(fixture.root.join("Real"), &link).unwrap();

    let added = fixture
        .engine
        .add_exclusion_path(link.display().to_string())
        .unwrap();

    assert_eq!(
        added.exclusion.path,
        fixture.root.join("Real").display().to_string()
    );
    assert_eq!(fixture.listed(), vec!["other.mov"]);
}

#[test]
fn a_large_files_row_can_be_excluded_and_its_old_review_cannot_trash_it() {
    let fixture = Fixture::new(&["Movies/clip.mov", "other.mov"]);
    let scan = fixture.large_files();
    let clip = scan
        .files
        .iter()
        .find(|file| file.display_name == "clip.mov")
        .unwrap();

    let added = fixture
        .engine
        .exclude_large_file_candidate(fixture.authority.clone(), clip.candidate_id.clone(), true)
        .unwrap();
    assert_eq!(
        added.exclusion.path,
        fixture.root.join("Movies").display().to_string()
    );

    // Should anything get past the check, it reaches this hook, never the real Trash.
    crate::cleaner::install_trash_executor_hook(|_| Err("the test reached the Trash".into()));
    let result = fixture.engine.cleanup_selected_storage(
        fixture.authority.clone(),
        vec![clip.candidate_id.clone()],
        FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        },
        FfiFeature::LargeOldFilesClean,
    );
    let message = format!("{result:?}");
    assert!(
        message.contains("exclusion list changed after review"),
        "{message}"
    );
    assert!(fixture.root.join("Movies/clip.mov").exists());
    assert_eq!(fixture.listed(), vec!["other.mov"]);
}

#[test]
fn excluding_a_row_needs_a_current_reviewed_candidate() {
    let fixture = Fixture::new(&["clip.mov"]);
    fixture.large_files();

    assert!(fixture
        .engine
        .exclude_large_file_candidate(fixture.authority.clone(), "00".repeat(24), false)
        .is_err());
    assert!(fixture.engine.list_exclusions().unwrap().is_empty());
}

#[test]
fn duplicates_leave_out_excluded_hidden_bundle_and_build_copies() {
    let fixture = Fixture::new(&[
        "a/copy.bin",
        "b/copy.bin",
        "excluded/copy.bin",
        ".cache/copy.bin",
        "Tool.app/Contents/copy.bin",
        "web/node_modules/copy.bin",
    ]);
    fixture.exclude("excluded");

    let result = fixture
        .engine
        .find_duplicates_selected_root(fixture.authority.clone(), 1, &CancellationToken::new())
        .unwrap();

    assert_eq!(result.groups.len(), 1);
    assert_eq!(
        result.groups[0].candidates.len(),
        2,
        "{:?}",
        result.groups[0].candidates
    );
}

#[test]
fn duplicate_copies_inside_a_git_project_are_shown_but_never_removable() {
    let fixture = Fixture::new(&["Photos/logo.png", "app/assets/logo.png"]);
    std::fs::create_dir(fixture.root.join("app/.git")).unwrap();

    let result = fixture
        .engine
        .find_duplicates_selected_root(fixture.authority.clone(), 1, &CancellationToken::new())
        .unwrap();
    let group = &result.groups[0];
    let in_git: Vec<_> = group
        .candidates
        .iter()
        .filter(|candidate| candidate.protected)
        .collect();
    assert_eq!(in_git.len(), 1);
    assert!(
        !in_git[0].is_keeper
            || group
                .candidates
                .iter()
                .all(|candidate| candidate.is_keeper || candidate.protected)
    );

    if !in_git[0].is_keeper {
        crate::cleaner::install_trash_executor_hook(|_| Err("the test reached the Trash".into()));
        let refused = fixture.engine.cleanup_duplicates_selected_root(
            fixture.authority.clone(),
            vec![in_git[0].candidate_id.clone()],
            FfiCleanupOptions {
                use_trash: true,
                secure_delete: false,
                force: false,
                dry_run: false,
            },
        );
        assert!(refused.is_err(), "{refused:?}");
    }
    assert!(fixture.root.join("app/assets/logo.png").exists());
}

#[test]
fn space_lens_leaves_out_path_exclusions() {
    let fixture = Fixture::new(&["Keep/a.bin", "Free/b.bin"]);
    fixture.exclude("Keep");

    let result = fixture
        .engine
        .analyze_selected_root(
            fixture.authority.clone(),
            None,
            None,
            2,
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();

    let names: Vec<_> = result
        .entries
        .iter()
        .map(|entry| entry.display_name.as_str())
        .collect();
    assert!(names.contains(&"Free"), "{names:?}");
    assert!(!names.contains(&"Keep"), "{names:?}");
}

#[test]
fn exclusion_states_tell_found_from_missing_inside_a_selected_folder() {
    let fixture = Fixture::new(&["here.bin", "gone.bin"]);
    let here = fixture.exclude("here.bin").exclusion.exclusion_id;
    let gone = fixture.exclude("gone.bin").exclusion.exclusion_id;
    std::fs::remove_file(fixture.root.join("gone.bin")).unwrap();

    let states = fixture
        .engine
        .exclusion_states_selected_root(fixture.authority.clone())
        .unwrap();

    let state = |id: &str| {
        states
            .iter()
            .find(|state| state.exclusion_id == id)
            .map(|state| state.presence)
    };
    assert_eq!(state(&here), Some(FfiExclusionPresence::Found));
    assert_eq!(state(&gone), Some(FfiExclusionPresence::Missing));
}

#[test]
fn quick_look_still_works_for_rows_that_are_not_excluded() {
    let fixture = Fixture::new(&["clip.mov"]);
    let id = fixture.large_files().files[0].candidate_id.clone();
    let recorder = Recorder::default();

    let result = fixture
        .engine
        .dispatch_large_file_item_action(
            fixture.authority.clone(),
            id,
            FfiStorageItemAction::QuickLook,
            Box::new(recorder.clone()),
        )
        .unwrap();

    assert_eq!(result.terminal, FfiStorageItemActionTerminal::Dispatched);
    assert_eq!(recorder.0.lock().unwrap().len(), 1);
}

#[test]
fn dev_junk_caches_leave_out_an_excluded_cache_item() {
    let fixture = Fixture::named(
        "Library",
        &[
            "Developer/Xcode/DerivedData/chosen",
            "Developer/Xcode/DerivedData/keep",
        ],
    );
    fixture.exclude("Developer/Xcode/DerivedData/keep");

    let review = fixture
        .engine
        .scan_dev_junk_selected_root(
            fixture.authority.clone(),
            None,
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();

    // The excluded item stays in place and outside the folder's size.
    let derived = &review.items[0];
    assert_eq!(review.items.len(), 1);
    assert_eq!(
        (derived.size, derived.file_count, derived.kept_count),
        (4096, 1, 1)
    );
}

#[test]
fn dev_projects_refuse_a_build_folder_holding_an_excluded_item() {
    let fixture = Fixture::new(&[
        "web/package.json",
        "web/node_modules/pkg/index.js",
        "cli/Cargo.toml",
        "cli/target/debug/app",
    ]);
    fixture.exclude("web/node_modules/pkg");

    let review = fixture
        .engine
        .review_dev_project_artifacts_selected_root(
            fixture.authority.clone(),
            vec!["web/node_modules".into(), "cli/target".into()],
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();

    assert_eq!(
        review.entries[0].refusal,
        Some(crate::ffi::types::FfiDevProjectRefusal::Protected)
    );
    assert!(
        review.entries[1].candidate_id.is_some(),
        "{:?}",
        review.entries[1]
    );
}

#[test]
fn system_junk_leaves_out_an_excluded_app_folder() {
    let fixture = Fixture::named(
        "Library",
        &["Logs/com.example.app/a.log", "Logs/com.example.keep/b.log"],
    );
    fixture.exclude("Logs/com.example.keep");

    let review = fixture
        .engine
        .scan_system_junk_selected_root(
            fixture.authority.clone(),
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();

    let owners: Vec<_> = review
        .items
        .iter()
        .map(|item| item.owner_folder.as_str())
        .collect();
    assert!(owners.contains(&"com.example.app"), "{owners:?}");
    assert!(!owners.contains(&"com.example.keep"), "{owners:?}");
}

/// An excluded item inside an app folder stays in place and outside the folder's counts.
#[test]
fn system_junk_leaves_an_excluded_item_out_of_its_folder_counts() {
    let fixture = Fixture::named(
        "Library",
        &[
            "Logs/com.example.app/a.log",
            "Logs/com.example.app/keep.log",
        ],
    );
    fixture.exclude("Logs/com.example.app/keep.log");

    let review = fixture
        .engine
        .scan_system_junk_selected_root(
            fixture.authority.clone(),
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();

    let app = &review.items[0];
    assert_eq!(review.items.len(), 1);
    assert_eq!((app.size, app.file_count, app.kept_count), (4096, 1, 1));
}

// The remaining features: excluded items leave the cleanup list (with a count), or
// stay visible but not selectable where the result itself must be shown.

#[test]
fn downloads_leave_out_an_excluded_installer_and_count_it() {
    let fixture = Fixture::new(&["Setup.dmg", "Keep.dmg"]);
    fixture.exclude("Keep.dmg");

    let review = fixture
        .engine
        .scan_downloads_selected_root(
            fixture.authority.clone(),
            0,
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();

    let names: Vec<_> = review
        .items
        .iter()
        .map(|item| item.display_name.as_str())
        .collect();
    assert_eq!(names, vec!["Setup.dmg"]);
    assert_eq!(review.excluded_count, 1);
}

#[test]
fn a_week_old_safari_download_is_one_row_that_the_central_path_moves_whole() {
    let fixture = Fixture::new(&[
        "Movie.mov.download/Info.plist",
        "Movie.mov.download/Movie.mov",
    ]);
    let bundle = fixture.root.join("Movie.mov.download");
    let long_ago = filetime::FileTime::from_system_time(
        std::time::SystemTime::now() - std::time::Duration::from_secs(10 * crate::SECS_PER_DAY),
    );
    for path in [
        bundle.join("Info.plist"),
        bundle.join("Movie.mov"),
        bundle.clone(),
    ] {
        filetime::set_file_mtime(path, long_ago).unwrap();
    }

    let review = fixture
        .engine
        .scan_downloads_selected_root(
            fixture.authority.clone(),
            0,
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    assert!(review.cleanup_available);
    assert_eq!(review.items.len(), 1);
    let row = &review.items[0];
    assert_eq!(row.display_name, "Movie.mov.download");
    assert_eq!(row.category, FfiDownloadReviewCategory::Incomplete);
    assert_eq!(row.size, 8192);
    assert!(!row.default_selected);

    let trashed = Arc::new(Mutex::new(Vec::new()));
    let seen = trashed.clone();
    crate::cleaner::install_trash_executor_hook(move |path| {
        seen.lock().unwrap().push(path.to_path_buf());
        Err("stopped before the real Trash".into())
    });
    let _ = fixture.engine.cleanup_selected_storage(
        fixture.authority.clone(),
        vec![row.candidate_id.clone()],
        FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        },
        FfiFeature::DownloadsClean,
    );
    // Staged beside itself as one folder, then put back when the Trash refuses it.
    let trashed = trashed.lock().unwrap();
    assert_eq!(trashed.len(), 1);
    assert!(trashed[0].starts_with(&fixture.root));
    assert!(bundle.join("Movie.mov").exists());
}

#[test]
fn a_safari_download_that_resumes_after_the_scan_is_not_moved() {
    let fixture = Fixture::new(&[
        "Movie.mov.download/Info.plist",
        "Movie.mov.download/Movie.mov",
    ]);
    let bundle = fixture.root.join("Movie.mov.download");
    let long_ago = filetime::FileTime::from_system_time(
        std::time::SystemTime::now() - std::time::Duration::from_secs(10 * crate::SECS_PER_DAY),
    );
    for path in [
        bundle.join("Info.plist"),
        bundle.join("Movie.mov"),
        bundle.clone(),
    ] {
        filetime::set_file_mtime(path, long_ago).unwrap();
    }
    let review = fixture
        .engine
        .scan_downloads_selected_root(
            fixture.authority.clone(),
            0,
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    std::fs::write(bundle.join("Movie.mov"), vec![1_u8; 9000]).unwrap();

    let trashed = Arc::new(Mutex::new(Vec::new()));
    let seen = trashed.clone();
    crate::cleaner::install_trash_executor_hook(move |path| {
        seen.lock().unwrap().push(path.to_path_buf());
        Err("stopped before the real Trash".into())
    });
    let _ = fixture.engine.cleanup_selected_storage(
        fixture.authority.clone(),
        vec![review.items[0].candidate_id.clone()],
        FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        },
        FfiFeature::DownloadsClean,
    );
    assert!(trashed.lock().unwrap().is_empty());
    assert_eq!(std::fs::read(bundle.join("Movie.mov")).unwrap().len(), 9000);
}

#[test]
fn screenshots_leave_out_an_excluded_capture_and_count_it() {
    let fixture = Fixture::new(&[
        "Screenshot 2026-10-27 at 10.00.00.png",
        "Screenshot 2026-10-27 at 10.00.01.png",
    ]);
    fixture.exclude("Screenshot 2026-10-27 at 10.00.01.png");

    let review = fixture
        .engine
        .scan_screenshots_selected_root(
            fixture.authority.clone(),
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();

    let names: Vec<_> = review
        .items
        .iter()
        .map(|item| item.display_name.as_str())
        .collect();
    assert_eq!(names, vec!["Screenshot 2026-10-27 at 10.00.00.png"]);
    assert_eq!(review.excluded_count, 1);
}

#[test]
fn mail_leaves_out_an_excluded_attachment_and_counts_it() {
    // The Mail scanner stays out of the system temp folder, as its own tests do.
    let temp = crate::scanner::selected_mail::tests::quiet_tempdir();
    let root = temp.path().join("Library");
    for name in ["chosen.pdf", "keep.pdf"] {
        let path = root.join("Mail Downloads").join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(&path)
            .unwrap()
            .set_len(1_048_576)
            .unwrap();
    }
    let root = root.canonicalize().unwrap();
    let engine = EmeraldEngine::with_exclusion_store_for_tests(temp.path().join("exclusions.json"));
    let authority = engine
        .register_selected_root(root.display().to_string())
        .unwrap()
        .authority_id;
    engine
        .add_exclusion_path(root.join("Mail Downloads/keep.pdf").display().to_string())
        .unwrap();

    let review = engine
        .scan_mail_selected_root(
            authority,
            crate::ffi::types::FfiMailScanScope::Library,
            1,
            Box::new(Quiet),
            &CancellationToken::new(),
        )
        .unwrap();
    crate::cleaner::user_exclusions::install_for_this_thread(None);

    let names: Vec<_> = review
        .items
        .iter()
        .map(|item| item.display_name.as_str())
        .collect();
    assert_eq!(names, vec!["chosen.pdf"]);
    assert_eq!(review.excluded_count, 1);
}

#[test]
fn similar_images_leave_out_an_excluded_copy_and_count_it() {
    let fixture = Fixture::new(&[]);
    let pixels = image::RgbImage::from_fn(32, 32, |x, y| {
        let band = if (x / 3) % 2 == 0 { 200_u32 } else { 40_u32 };
        let shade = (band + (y * 3) % 40) as u8;
        image::Rgb([shade, shade, shade])
    });
    std::fs::create_dir(fixture.root.join("Keep")).unwrap();
    for name in ["a.png", "b.png", "Keep/c.png"] {
        pixels.save(fixture.root.join(name)).unwrap();
    }
    fixture.exclude("Keep");

    let result = fixture
        .engine
        .scan_similar_images_selected_root(
            fixture.authority.clone(),
            0,
            0,
            &CancellationToken::new(),
        )
        .unwrap();

    assert_eq!(result.total_groups, 1);
    let names: Vec<_> = result.groups[0]
        .images
        .iter()
        .map(|image| image.display_name.as_str())
        .collect();
    assert!(!names.contains(&"c.png"), "{names:?}");
    assert_eq!(result.excluded_count, 1);
}

#[test]
fn an_excluded_app_is_listed_but_marked_so_it_is_never_offered_for_removal() {
    let fixture = Fixture::new(&[]);
    for name in ["First.app", "Second.app"] {
        std::fs::create_dir(fixture.root.join(name)).unwrap();
    }
    fixture.exclude("Second.app");
    let app = |name: &str| crate::uninstaller::InstalledApp {
        name: name.trim_end_matches(".app").into(),
        bundle_id: format!("com.example.{name}"),
        path: fixture.root.join(name),
        version: Some("1".into()),
        size: 1,
        is_app_store: false,
    };

    let apps = fixture
        .engine
        .publicize_installed_apps(vec![app("First.app"), app("Second.app")])
        .unwrap();

    assert!(!apps[0].excluded);
    assert!(apps[1].excluded);
}

#[test]
fn an_excluded_detection_stays_visible_but_cannot_be_quarantined() {
    let fixture = Fixture::new(&["payload.bin", "free.bin"]);
    fixture.exclude("payload.bin");
    let threat = |name: &str| crate::models::protection::ThreatInfo {
        path: fixture.root.join(name),
        threat_name: "EICAR-Test".into(),
        severity: crate::models::protection::ThreatSeverity::High,
        category: crate::models::protection::ThreatCategory::Malware,
        description: "test".into(),
        matched_rule: "EICAR_Test_File".into(),
    };

    let mut counter = 0_u8;
    let findings = fixture
        .engine
        .install_and_publicize_threats_with_id_factory(
            &[threat("payload.bin")],
            "test",
            None,
            || {
                counter += 1;
                Ok(format!("{counter:02}").repeat(24))
            },
        )
        .unwrap();

    assert_eq!(findings.len(), 1, "the detection itself is never hidden");
    assert!(findings[0].excluded);
    assert!(!findings[0].remediation_available);
}

#[test]
fn an_excluded_leftover_is_shown_but_never_eligible_for_the_trash() {
    let fixture = Fixture::new(&["Library/Caches/com.example.editor"]);
    std::fs::create_dir(fixture.root.join("Editor.app")).unwrap();
    fixture.exclude("Library/Caches/com.example.editor");
    let inventory = fixture
        .engine
        .publicize_installed_apps(vec![crate::uninstaller::InstalledApp {
            name: "Editor".into(),
            bundle_id: "com.example.editor".into(),
            path: fixture.root.join("Editor.app"),
            version: Some("1".into()),
            size: 1,
            is_app_store: false,
        }])
        .unwrap();

    let result = fixture
        .engine
        .scan_application_related_selected_root(
            inventory[0].inventory_id.clone(),
            fixture.authority.clone(),
            &CancellationToken::new(),
        )
        .unwrap();

    assert_eq!(result.files.len(), 1, "the leftover is still shown");
    assert!(result.files[0].excluded);
    assert!(!result.files[0].trash_eligible);
}

/// Tests (and any second profile) give the engine its own app-state folder: the inventory's
/// owner history and the exclusion list never touch the app's Application Support.
#[test]
fn an_engine_keeps_its_app_state_in_the_folder_it_is_given() {
    let temp = tempfile::TempDir::new().unwrap();
    let engine =
        EmeraldEngine::with_app_state_directory(temp.path().display().to_string()).unwrap();
    let report = engine.scan_application_inventory().unwrap();
    assert_eq!(
        report.owner_history_state,
        crate::ffi::types::FfiApplicationOwnerHistoryState::Saved
    );
    assert!(temp.path().join("application-owners-v1.json").exists());
    assert!(engine.list_exclusions().unwrap().is_empty());

    assert!(EmeraldEngine::with_app_state_directory(
        temp.path().join("missing").display().to_string()
    )
    .is_err());
}

#[test]
fn a_downloaded_model_is_one_row_that_the_central_path_moves_whole() {
    let fixture = Fixture::new(&[
        ".lmstudio/models/lmstudio-community/gemma-4-GGUF/gemma-4.gguf",
        ".lmstudio/models/lmstudio-community/gemma-4-GGUF/mmproj.gguf",
        ".ollama/models/blobs/sha256-aaa",
    ]);
    let manifest = fixture
        .root
        .join(".ollama/models/manifests/registry.ollama.ai/library/gemma4/latest");
    std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    std::fs::write(&manifest, r#"{"layers":[{"digest":"sha256:aaa"}]}"#).unwrap();

    let scan = fixture.large_files();
    let models: Vec<_> = scan
        .files
        .iter()
        .filter(|file| !file.model_source.is_empty())
        .collect();
    assert_eq!(
        models.len(),
        1,
        "the Ollama model is summarized, not offered"
    );
    let model = models[0];
    assert_eq!(model.display_name, "lmstudio-community/gemma-4-GGUF");
    assert_eq!(model.model_source, "LM Studio");
    assert_eq!(model.size, 8192);
    assert!(
        scan.files
            .iter()
            .all(|file| !file.display_name.ends_with(".gguf")),
        "its files are not rows"
    );

    let model_folder = fixture
        .root
        .join(".lmstudio/models/lmstudio-community/gemma-4-GGUF");
    let trashed = Arc::new(Mutex::new(Vec::new()));
    let seen = trashed.clone();
    crate::cleaner::install_trash_executor_hook(move |path| {
        seen.lock().unwrap().push(path.to_path_buf());
        Err("stopped before the real Trash".into())
    });
    let _ = fixture.engine.cleanup_selected_storage(
        fixture.authority.clone(),
        vec![model.candidate_id.clone()],
        FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        },
        FfiFeature::LargeOldFilesClean,
    );
    // The central path stages the folder beside itself before the Trash, and puts it back on failure.
    let trashed = trashed.lock().unwrap();
    assert_eq!(trashed.len(), 1);
    assert_eq!(trashed[0].file_name(), model_folder.file_name());
    assert!(trashed[0].starts_with(model_folder.parent().unwrap()));
    assert!(model_folder.join("gemma-4.gguf").exists());
}

#[test]
fn an_excluded_model_folder_is_not_a_row() {
    let fixture = Fixture::new(&[".lmstudio/models/pub/repo/model.gguf"]);
    fixture.exclude(".lmstudio/models/pub/repo");

    let scan = fixture.large_files();
    assert!(scan.files.iter().all(|file| file.model_source.is_empty()));
}

/// Read-only verification: the exclusion list is never written, for an add or a removal.
#[test]
fn a_locked_session_never_writes_the_exclusion_list() {
    let fixture = Fixture::new(&["a.bin", "b.bin"]);
    let existing = fixture.exclude("a.bin").exclusion.exclusion_id;
    let store = fixture._temp.path().join("exclusions.json");
    let before = std::fs::read(&store).unwrap();
    crate::cleaner::mutation_lock::lock();

    assert!(fixture
        .engine
        .add_exclusion_path(fixture.root.join("b.bin").display().to_string())
        .is_err());
    assert!(!fixture.engine.revoke_selected_storage_exclusion(existing));
    assert_eq!(std::fs::read(&store).unwrap(), before);
}
