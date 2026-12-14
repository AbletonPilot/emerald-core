#![cfg(test)]

use super::*;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct RecordingAction(Arc<Mutex<Vec<(FfiStorageItemAction, String)>>>);

impl FfiStorageItemActionCallback for RecordingAction {
    fn dispatch(&self, action: FfiStorageItemAction, validated_path: String) -> bool {
        self.0.lock().unwrap().push((action, validated_path));
        true
    }
}

impl RecordingAction {
    fn calls(&self) -> Vec<(FfiStorageItemAction, String)> {
        self.0.lock().unwrap().clone()
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    engine: EmeraldEngine,
    authority: String,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Selected Files");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let engine = EmeraldEngine::new();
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

    fn write(&self, relative: &str, bytes: usize) -> PathBuf {
        let path = self.root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![1_u8; bytes]).unwrap();
        path
    }

    fn scan(&self) -> FfiLargeFileScanResult {
        self.engine
            .scan_large_files_selected_root(
                self.authority.clone(),
                0,
                100,
                &CancellationToken::new(),
            )
            .unwrap()
    }

    fn act(
        &self,
        candidate_id: &str,
        action: FfiStorageItemAction,
    ) -> (FfiStorageItemActionResult, RecordingAction) {
        let callback = RecordingAction::default();
        let result = self
            .engine
            .dispatch_large_file_item_action(
                self.authority.clone(),
                candidate_id.to_owned(),
                action,
                Box::new(callback.clone()),
            )
            .unwrap();
        (result, callback)
    }
}

#[test]
fn large_files_name_their_folder_and_the_scan_reports_what_it_skipped() {
    let fixture = Fixture::new();
    fixture.write("Movies/Trips/clip.mov", 2048);
    fixture.write("top.zip", 2048);
    let linked = fixture.write("a/linked.mov", 2048);
    std::fs::hard_link(&linked, fixture.root.join("a/linked-again.mov")).unwrap();
    fixture.write("Photos Library.photoslibrary/originals/IMG_1.heic", 4096);

    let result = fixture.scan();

    assert_eq!(result.terminal, FfiScanTerminal::Completed);
    let mut rows: Vec<(String, String, bool)> = result
        .files
        .iter()
        .map(|file| {
            (
                file.display_name.clone(),
                file.relative_location.clone(),
                file.hard_linked,
            )
        })
        .collect();
    rows.sort();
    assert_eq!(rows.len(), 3, "the hard link is one file: {rows:?}");
    assert_eq!(rows[0], ("clip.mov".into(), "Movies/Trips".into(), false));
    assert!(rows[1].0.starts_with("linked"));
    assert_eq!((rows[1].1.as_str(), rows[1].2), ("a", true));
    assert_eq!(rows[2], ("top.zip".into(), String::new(), false));

    // The Photos library is the Photos app's: never opened, measured or listed.
    assert!(result.skipped_folders.is_empty());
    assert!(!format!("{result:?}").contains(fixture.root.to_string_lossy().as_ref()));
}

#[test]
fn a_file_gone_before_publishing_is_left_out_and_the_result_is_partial() {
    let fixture = Fixture::new();
    let kept = fixture.write("kept.mov", 2048);
    let gone = fixture.root.join("gone.mov");
    let root = fixture
        .engine
        .resolve_selected_root(&fixture.authority)
        .unwrap();
    let file = |path: PathBuf| crate::scanner::LargeFile {
        path,
        size: 2048,
        last_accessed: std::time::SystemTime::now(),
        last_modified: std::time::SystemTime::now(),
        age_days: 0,
        hard_linked: false,
    };

    let result = fixture
        .engine
        .publicize_selected_large_files(
            &root,
            vec![file(kept), file(gone)],
            Default::default(),
            0,
            FfiScanTerminal::Completed,
            Vec::new(),
        )
        .expect("one vanished file must not fail the whole scan");

    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].display_name, "kept.mov");
    assert_eq!(result.terminal, FfiScanTerminal::Partial);
    assert_eq!(
        result.issue_reasons,
        vec![FfiScanIssueReason::IdentityChanged]
    );
}

/// A file that grew after the walk (a log, a download, a VM disk) cannot get cleanup authority
/// for the size the walk saw. It is left out, the scan is partial, and every other row stays.
#[test]
fn a_file_that_changed_size_before_publishing_is_left_out_not_a_failed_scan() {
    let fixture = Fixture::new();
    let kept = fixture.write("kept.mov", 2048);
    let grown = fixture.write("grown.log", 2048);
    let root = fixture
        .engine
        .resolve_selected_root(&fixture.authority)
        .unwrap();
    let file = |path: PathBuf, size: u64| crate::scanner::LargeFile {
        path,
        size,
        last_accessed: std::time::SystemTime::now(),
        last_modified: std::time::SystemTime::now(),
        age_days: 0,
        hard_linked: false,
    };
    // The walk saw 1024 bytes; the file has 2048 by the time authority is captured.
    let result = fixture
        .engine
        .publicize_selected_large_files(
            &root,
            vec![file(kept, 2048), file(grown, 1024)],
            Default::default(),
            0,
            FfiScanTerminal::Completed,
            Vec::new(),
        )
        .expect("one changed file must not fail the whole scan");

    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].display_name, "kept.mov");
    assert_eq!(result.terminal, FfiScanTerminal::Partial);
    assert!(result
        .issue_reasons
        .contains(&FfiScanIssueReason::IdentityChanged));
}

#[test]
fn item_actions_reach_only_a_current_reviewed_file() {
    let fixture = Fixture::new();
    let path = fixture.write("Docs/report.pdf", 2048);
    let scan = fixture.scan();
    let id = scan.files[0].candidate_id.clone();

    for action in [
        FfiStorageItemAction::QuickLook,
        FfiStorageItemAction::RevealInFinder,
        FfiStorageItemAction::CopyPath,
    ] {
        let (result, callback) = fixture.act(&id, action);
        assert_eq!(result.terminal, FfiStorageItemActionTerminal::Dispatched);
        assert_eq!(callback.calls(), vec![(action, path.display().to_string())]);
    }

    let (forged, callback) = fixture.act(&"00".repeat(24), FfiStorageItemAction::QuickLook);
    assert_eq!(forged.terminal, FfiStorageItemActionTerminal::Rejected);
    assert!(callback.calls().is_empty());

    // Changed after the scan: the old row no longer names this file.
    std::fs::write(&path, vec![2_u8; 4096]).unwrap();
    let (changed, callback) = fixture.act(&id, FfiStorageItemAction::QuickLook);
    assert_eq!(changed.terminal, FfiStorageItemActionTerminal::Rejected);
    assert_eq!(changed.reason, FfiStorageItemActionReason::IdentityChanged);
    assert!(callback.calls().is_empty());

    std::fs::remove_file(&path).unwrap();
    let (gone, callback) = fixture.act(&id, FfiStorageItemAction::RevealInFinder);
    assert_eq!(gone.reason, FfiStorageItemActionReason::IdentityChanged);
    assert!(callback.calls().is_empty());
}

#[test]
fn item_actions_need_the_folder_that_was_scanned() {
    let fixture = Fixture::new();
    fixture.write("clip.mov", 2048);
    let id = fixture.scan().files[0].candidate_id.clone();
    let other = tempfile::tempdir().unwrap();
    let other_authority = fixture
        .engine
        .register_selected_root(other.path().canonicalize().unwrap().display().to_string())
        .unwrap()
        .authority_id;
    let callback = RecordingAction::default();

    let result = fixture
        .engine
        .dispatch_large_file_item_action(
            other_authority,
            id,
            FfiStorageItemAction::QuickLook,
            Box::new(callback.clone()),
        )
        .unwrap();

    assert_eq!(result.terminal, FfiStorageItemActionTerminal::Rejected);
    assert_eq!(result.reason, FfiStorageItemActionReason::MissingAuthority);
    assert!(callback.calls().is_empty());
}

#[test]
fn a_thumbnail_reaches_only_a_current_reviewed_file() {
    let fixture = Fixture::new();
    let path = fixture.write("Photos/beach.jpg", 2048);
    let id = fixture.scan().files[0].candidate_id.clone();

    let (result, callback) = fixture.act(&id, FfiStorageItemAction::Thumbnail);
    assert_eq!(result.terminal, FfiStorageItemActionTerminal::Dispatched);
    assert_eq!(
        callback.calls(),
        vec![(FfiStorageItemAction::Thumbnail, path.display().to_string())]
    );

    std::fs::write(&path, vec![2_u8; 4096]).unwrap();
    let (changed, callback) = fixture.act(&id, FfiStorageItemAction::Thumbnail);
    assert_eq!(changed.reason, FfiStorageItemActionReason::IdentityChanged);
    assert!(callback.calls().is_empty());
}

/// Purge's VM and model summary: shown with its app and size, revealed in Finder,
/// never offered for cleanup.
#[test]
fn summarized_folders_open_in_finder_but_are_never_cleanup_candidates() {
    let fixture = Fixture::new();
    fixture.write("Windows.pvm/disk.hdd", 2048);
    fixture.write(".ollama/models/blobs/sha256-a", 1024);
    std::fs::create_dir_all(fixture.root.join(".ollama/models/manifests")).unwrap();
    let scan = fixture.scan();
    assert!(scan.files.is_empty());
    let vm = scan
        .skipped_folders
        .iter()
        .find(|folder| folder.kind == FfiLargeFileSkippedKind::VirtualMachine)
        .unwrap();
    assert_eq!(vm.source, "Parallels Desktop");
    assert!(vm.size_complete);
    let model = scan
        .skipped_folders
        .iter()
        .find(|folder| folder.kind == FfiLargeFileSkippedKind::ModelStore)
        .unwrap();
    assert_eq!((model.source.as_str(), model.size), ("Ollama", 1024));

    let reveal = |action| {
        let callback = RecordingAction::default();
        let result = fixture
            .engine
            .dispatch_large_file_folder_action(
                fixture.authority.clone(),
                vm.folder_id.clone(),
                action,
                Box::new(callback.clone()),
            )
            .unwrap();
        (result, callback)
    };
    let (shown, callback) = reveal(FfiStorageItemAction::RevealInFinder);
    assert_eq!(shown.terminal, FfiStorageItemActionTerminal::Dispatched);
    assert_eq!(
        callback.calls(),
        vec![(
            FfiStorageItemAction::RevealInFinder,
            fixture.root.join("Windows.pvm").display().to_string()
        )]
    );
    for action in [
        FfiStorageItemAction::QuickLook,
        FfiStorageItemAction::Thumbnail,
        FfiStorageItemAction::CopyPath,
    ] {
        let (refused, callback) = reveal(action);
        assert_eq!(refused.terminal, FfiStorageItemActionTerminal::Unsupported);
        assert!(callback.calls().is_empty());
    }

    // Not a file row: item actions and cleanup refuse its ID.
    let (as_item, callback) = fixture.act(&vm.folder_id, FfiStorageItemAction::QuickLook);
    assert_eq!(as_item.terminal, FfiStorageItemActionTerminal::Rejected);
    assert!(callback.calls().is_empty());
    crate::cleaner::install_trash_executor_hook(|_| Err("the test reached the Trash".into()));
    let cleaned = fixture.engine.cleanup_selected_storage(
        fixture.authority.clone(),
        vec![vm.folder_id.clone()],
        FfiCleanupOptions {
            use_trash: true,
            secure_delete: false,
            force: false,
            dry_run: false,
        },
        FfiFeature::LargeOldFilesClean,
    );
    assert!(
        cleaned
            .as_ref()
            .map_or(true, |result| result.files_deleted == 0),
        "{cleaned:?}"
    );
    assert!(fixture.root.join("Windows.pvm/disk.hdd").exists());
}

#[test]
fn the_size_threshold_is_exact_bytes_in_both_scans() {
    let fixture = Fixture::new();
    fixture.write("at.bin", 1_000_000);
    fixture.write("under.bin", 999_999);
    let names = |result: FfiLargeFileScanResult| -> Vec<String> {
        result
            .files
            .into_iter()
            .map(|file| file.display_name)
            .collect()
    };

    let large = fixture
        .engine
        .scan_large_files_selected_root(
            fixture.authority.clone(),
            1_000_000,
            100,
            &CancellationToken::new(),
        )
        .unwrap();
    let large_and_old = fixture
        .engine
        .scan_large_old_files_selected_root(
            fixture.authority.clone(),
            1_000_000,
            0,
            100,
            &CancellationToken::new(),
        )
        .unwrap();

    assert_eq!(names(large), vec!["at.bin".to_owned()]);
    assert_eq!(names(large_and_old), vec!["at.bin".to_owned()]);
}

/// Purge's rule, as for Duplicates (`LargeFileScanPolicy.swift:280`): a file under a Library
/// folder is one an app uses. It is listed and flagged, never removable, and the central
/// cleanup refuses it whatever the scan recorded; files in the user's own folders clean as before.
/// A downloaded model is offered on its own terms, even inside a Library folder (GPT4All).
#[test]
fn a_model_inside_a_library_folder_stays_removable() {
    let fixture = Fixture::new();
    fixture.write(
        "Library/Application Support/nomic.ai/GPT4All/mistral-7b.gguf",
        4096,
    );
    let scan = fixture.scan();
    let model = scan
        .files
        .iter()
        .find(|file| file.model_source == "GPT4All")
        .unwrap()
        .clone();
    assert!(!model.app_managed);

    let planned = fixture
        .engine
        .cleanup_selected_storage(
            fixture.authority.clone(),
            vec![model.candidate_id],
            FfiCleanupOptions {
                use_trash: true,
                secure_delete: false,
                force: false,
                dry_run: true,
            },
            FfiFeature::LargeOldFilesClean,
        )
        .unwrap();
    assert_eq!(planned.planned_files, 1);
}

#[test]
fn large_files_under_library_folders_are_shown_but_never_removable() {
    let fixture = Fixture::new();
    fixture.write("Library/Application Support/Kontakt/K4IR.nkx", 4096);
    fixture.write("Documents/report.pdf", 4096);
    let dry_run = FfiCleanupOptions {
        use_trash: true,
        secure_delete: false,
        force: false,
        dry_run: true,
    };

    let result = fixture.scan();
    let row = |name: &str| {
        result
            .files
            .iter()
            .find(|f| f.display_name == name)
            .unwrap()
            .clone()
    };
    let managed = row("K4IR.nkx");
    let own = row("report.pdf");
    assert!(managed.app_managed);
    assert!(!own.app_managed);

    crate::cleaner::install_trash_executor_hook(|_| Err("the test reached the Trash".into()));
    let refused = fixture.engine.cleanup_selected_storage(
        fixture.authority.clone(),
        vec![managed.candidate_id.clone()],
        dry_run.clone(),
        FfiFeature::LargeOldFilesClean,
    );
    assert!(refused.is_err(), "{refused:?}");

    let result = fixture.scan();
    let own = result
        .files
        .iter()
        .find(|f| f.display_name == "report.pdf")
        .unwrap();
    let planned = fixture
        .engine
        .cleanup_selected_storage(
            fixture.authority.clone(),
            vec![own.candidate_id.clone()],
            dry_run,
            FfiFeature::LargeOldFilesClean,
        )
        .unwrap();
    assert!(planned.is_dry_run);
    assert_eq!(planned.planned_files, 1);
}
