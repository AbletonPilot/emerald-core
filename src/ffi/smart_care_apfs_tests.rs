//! Real-mutation checks. These tests are ignored and are runnable only through
//! the owned Layer C APFS harness.

#![cfg(all(test, target_os = "macos"))]

use serde::Deserialize;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::tests::{empty_detailed_scan, junk};
use super::*;
use crate::ffi::FfiSmartCareSelection;
use crate::scanner::downloads::{DownloadCategory, DownloadItem};
use crate::smart_scan::SmartScanResult;
use crate::trash::{TrashBin, TrashEntry};

fn root() -> PathBuf {
    let root = std::env::var_os("EMERALD_LAYER_C_ROOT")
        .map(PathBuf::from)
        .expect("Layer C harness root")
        .canonicalize()
        .expect("canonical Layer C root");
    let mount = PathBuf::from(std::env::var_os("EMERALD_LAYER_C_MOUNT").expect("Layer C mount"))
        .canonicalize()
        .expect("canonical Layer C mount");
    let marker_path = mount.join(".emerald-layer-c-owner.json");
    let supplied_marker_path = PathBuf::from(
        std::env::var_os("EMERALD_LAYER_C_MARKER").expect("Layer C ownership marker path"),
    )
    .canonicalize()
    .expect("canonical Layer C ownership marker path");
    assert_eq!(supplied_marker_path, marker_path);
    let marker: Marker = serde_json::from_slice(&fs::read(&marker_path).expect("owned marker"))
        .expect("valid owned marker");
    let run_id = std::env::var("EMERALD_LAYER_C_RUN_ID").expect("run id");
    let uuid = std::env::var("EMERALD_LAYER_C_VOLUME_UUID").expect("volume uuid");
    assert!(
        !run_id.is_empty()
            && run_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
    assert_eq!(marker.schema_version, 1);
    assert_eq!(marker.run_id, run_id);
    assert_eq!(marker.volume_uuid, uuid);
    assert_eq!(marker.fixture_root, root);
    assert_eq!(root.file_name().unwrap().to_string_lossy(), run_id);
    assert!(root.starts_with(&mount) && root != mount);
    assert_eq!(
        fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(fs::metadata(&root).unwrap().uid(), unsafe {
        libc::getuid()
    });
    let disk = Command::new("diskutil")
        .arg("info")
        .arg(&mount)
        .output()
        .expect("diskutil info");
    assert!(disk.status.success());
    let info = String::from_utf8(disk.stdout).unwrap();
    assert!(info.contains("APFS"));
    assert!(info.contains(&uuid));
    assert!(info
        .lines()
        .any(|line| line.contains("Device Node") && line.contains("/dev/disk")));
    root
}

#[derive(Debug, Deserialize)]
struct Marker {
    schema_version: u32,
    run_id: String,
    volume_uuid: String,
    fixture_root: PathBuf,
}

fn fixture_trash_roots() -> [PathBuf; 2] {
    let mount = PathBuf::from(std::env::var_os("EMERALD_LAYER_C_MOUNT").unwrap());
    let uid = unsafe { libc::getuid() };
    [
        root().join("system-junk-home/.Trash"),
        mount.join(".Trashes").join(uid.to_string()),
    ]
}

fn named_entries(name: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, name: &str, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.file_name().and_then(|n| n.to_str()) == Some(name) {
                out.push(path.clone());
            }
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                walk(&path, name, out);
            }
        }
    }
    let mut out = Vec::new();
    for dir in fixture_trash_roots() {
        walk(&dir, name, &mut out);
    }
    out
}

fn prepared(path: &Path) -> (SmartCareSessionStore, String, FfiSmartCareReviewItem) {
    let mut scan: SmartScanResult = empty_detailed_scan();
    scan.junk_files.junk_files.push(junk(
        path.to_path_buf(),
        fs::metadata(path).unwrap().len(),
        true,
    ));
    let prepared = prepare_smart_care_scan_with_context(
        &scan,
        Instant::now(),
        &SmartCareBuildContext::fixture(&root(), None),
    )
    .expect("prepare fixture scan");
    let item = prepared
        .review_items
        .iter()
        .find(|item| !item.allowed_modes.is_empty())
        .cloned()
        .expect("selectable fixture item");
    let store = SmartCareSessionStore::default();
    let token = store
        .install(prepared.session)
        .expect("install fixture session");
    (store, token, item)
}

fn prepared_many(
    paths: &[PathBuf],
) -> (SmartCareSessionStore, String, Vec<FfiSmartCareReviewItem>) {
    let mut scan = empty_detailed_scan();
    for path in paths {
        let logical_bytes = fs::metadata(path).expect("fixture metadata").len();
        scan.junk_files
            .junk_files
            .push(junk(path.clone(), logical_bytes, true));
    }
    let prepared = prepare_smart_care_scan_with_context(
        &scan,
        Instant::now(),
        &SmartCareBuildContext::fixture(&root(), None),
    )
    .unwrap();
    let items = prepared
        .review_items
        .into_iter()
        .filter(|item| !item.allowed_modes.is_empty())
        .collect();
    let store = SmartCareSessionStore::default();
    let token = store.install(prepared.session).unwrap();
    (store, token, items)
}

fn run_once(
    store: &SmartCareSessionStore,
    token: String,
    item: FfiSmartCareReviewItem,
    cancel: &CancellationToken,
) -> FfiSmartCareRunResult {
    let log = crate::activity::ActivityLog::with_path(root().join("activity.jsonl"));
    let context = SmartCareRunContext::fixture(&root(), &log);
    run_smart_care_request_with_context(
        store,
        FfiSmartCareRunRequest {
            token,
            selections: vec![FfiSmartCareSelection {
                item_id: item.id,
                mode: FfiDeletionMode::PermanentDelete,
            }],
        },
        &context,
        cancel,
        |_| {},
    )
    .expect("fixture Smart Care run")
}

fn run_items(
    store: &SmartCareSessionStore,
    token: String,
    items: &[FfiSmartCareReviewItem],
    cancel: &CancellationToken,
    mut progress: impl FnMut(FfiSmartCareProgress),
) -> FfiSmartCareRunResult {
    let log = crate::activity::ActivityLog::with_path(root().join("activity-many.jsonl"));
    let context = SmartCareRunContext::fixture(&root(), &log);
    run_smart_care_request_with_context(
        store,
        FfiSmartCareRunRequest {
            token,
            selections: items
                .iter()
                .map(|item| FfiSmartCareSelection {
                    item_id: item.id.clone(),
                    mode: FfiDeletionMode::PermanentDelete,
                })
                .collect(),
        },
        &context,
        cancel,
        &mut progress,
    )
    .expect("fixture multi-target run")
}

fn permanent_fixture(name: &str) -> (PathBuf, FfiSmartCareRunResult) {
    let path = root().join(name);
    fs::write(&path, b"smart-care-fixture").expect("create owned APFS fixture");
    let (store, token, item) = prepared(&path);
    let result = run_once(&store, token, item, &CancellationToken::new());
    (path, result)
}

#[test]
#[ignore = "layer-c: requires owned disposable APFS fixture"]
fn smart_care_run_permanently_removes_default_safe_junk() {
    let (path, result) = permanent_fixture("smart-care-permanent");
    assert!(!path.exists());
    assert_eq!(result.status, FfiSmartCareRunStatus::Succeeded);
    assert_eq!(result.logical_bytes_removed, 18);
    assert!(named_entries("smart-care-permanent").is_empty());
    println!(
        "smart-care metric: permanent duration_ms={} mutated_targets=1 logical_removed=18 ready=0",
        result.duration_ms
    );
}

#[test]
#[ignore = "layer-c: requires owned disposable APFS fixture"]
fn smart_care_run_leaves_unselected_user_file_and_duplicate_keeper() {
    let keeper = root().join("a");
    let copy = root().join("smart-care-duplicate-copy");
    let user = root().join("smart-care-unselected-download.dmg");
    let junk_path = root().join("smart-care-duplicate-junk");
    fs::write(&keeper, b"same-content").unwrap();
    fs::write(&copy, b"same-content").unwrap();
    fs::write(&user, b"user-download").unwrap();
    fs::write(&junk_path, b"safe-junk").unwrap();
    let mut scan = empty_detailed_scan();
    scan.junk_files
        .junk_files
        .push(junk(junk_path.clone(), 9, true));
    scan.my_clutter
        .duplicate_groups
        .push(vec![keeper.clone(), copy.clone()]);
    scan.my_clutter.downloads_items.push(DownloadItem {
        path: user.clone(),
        size: 13,
        category: DownloadCategory::Installer,
        last_modified: None,
        age_days: 30,
        reason: "unselected user download".into(),
    });
    let prepared = prepare_smart_care_scan_with_context(
        &scan,
        Instant::now(),
        &SmartCareBuildContext::fixture(&root(), None),
    )
    .unwrap();
    let keeper_item = prepared
        .review_items
        .iter()
        .find(|i| i.feature == FfiFeature::DuplicatesClean && i.allowed_modes.is_empty())
        .unwrap();
    let copy_item = prepared
        .review_items
        .iter()
        .find(|i| i.feature == FfiFeature::DuplicatesClean && !i.allowed_modes.is_empty())
        .unwrap();
    let junk_item = prepared
        .review_items
        .iter()
        .find(|i| i.feature == FfiFeature::SystemJunkClean)
        .unwrap();
    assert!(keeper_item.allowed_modes.is_empty());
    assert_eq!(keeper_item.title, "a");
    assert_eq!(copy_item.allowed_modes, [FfiDeletionMode::Trash]);
    let store = SmartCareSessionStore::default();
    let token = store.install(prepared.session).unwrap();
    let log = crate::activity::ActivityLog::with_path(root().join("duplicate.jsonl"));
    let context = SmartCareRunContext::fixture(&root(), &log);
    let result = run_smart_care_request_with_context(
        &store,
        FfiSmartCareRunRequest {
            token,
            selections: vec![
                FfiSmartCareSelection {
                    item_id: junk_item.id.clone(),
                    mode: FfiDeletionMode::PermanentDelete,
                },
                FfiSmartCareSelection {
                    item_id: copy_item.id.clone(),
                    mode: FfiDeletionMode::Trash,
                },
            ],
        },
        &context,
        &CancellationToken::new(),
        |_| {},
    )
    .unwrap();
    assert_eq!(result.status, FfiSmartCareRunStatus::Succeeded);
    assert_eq!(result.logical_bytes_removed, 9);
    assert_eq!(result.bytes_ready_to_reclaim, 12);
    assert!(result.requires_follow_up);
    let junk_result = result
        .feature_results
        .iter()
        .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
        .unwrap();
    assert_eq!(
        (
            junk_result.status,
            junk_result.succeeded,
            junk_result.failed,
            junk_result.skipped,
            junk_result.logical_bytes_removed,
        ),
        (FfiSmartCareRunStatus::Succeeded, 1, 0, 0, 9)
    );
    let duplicate_result = result
        .feature_results
        .iter()
        .find(|feature| feature.feature == FfiFeature::DuplicatesClean)
        .unwrap();
    assert_eq!(
        (
            duplicate_result.status,
            duplicate_result.succeeded,
            duplicate_result.failed,
            duplicate_result.skipped,
            duplicate_result.logical_bytes_removed,
            duplicate_result.bytes_ready_to_reclaim,
        ),
        (FfiSmartCareRunStatus::Succeeded, 1, 0, 0, 0, 12)
    );
    assert!(!junk_path.exists() && !copy.exists());
    assert_eq!(fs::read(&keeper).unwrap(), b"same-content");
    assert_eq!(fs::read(&user).unwrap(), b"user-download");
    let moved = named_entries("smart-care-duplicate-copy");
    assert_eq!(moved.len(), 1);
    assert_eq!(fs::read(&moved[0]).unwrap(), b"same-content");
    assert!(named_entries("smart-care-duplicate-junk").is_empty());
    fs::remove_file(&moved[0]).unwrap();
    fs::remove_file(keeper).unwrap();
    fs::remove_file(user).unwrap();
}

#[test]
#[ignore = "layer-c: requires owned disposable APFS fixture"]
fn smart_care_run_removes_only_preexisting_trash_entries() {
    let trash_root = root().join("system-junk-home/.Trash");
    let captured = trash_root.join("captured-trash");
    let late = trash_root.join("late-trash");
    let download = root().join("smart-care-trash-download.dmg");
    fs::write(&captured, b"captured").unwrap();
    fs::write(&download, b"download").unwrap();
    let captured_entry = TrashEntry::capture(captured.clone(), 8).unwrap();
    let mut scan = empty_detailed_scan();
    scan.trash_bins.push(TrashBin {
        path: trash_root.clone(),
        size: 8,
        file_count: 1,
        entries: vec![captured_entry],
    });
    scan.my_clutter.downloads_items.push(DownloadItem {
        path: download.clone(),
        size: 8,
        category: DownloadCategory::Installer,
        last_modified: None,
        age_days: 30,
        reason: "fixture download".into(),
    });
    let prepared = prepare_smart_care_scan_with_context(
        &scan,
        Instant::now(),
        &SmartCareBuildContext::fixture(&root(), None),
    )
    .unwrap();
    fs::write(&late, b"late").unwrap();
    let empty = prepared
        .review_items
        .iter()
        .find(|i| i.feature == FfiFeature::EmptyTrash)
        .unwrap();
    let dl = prepared
        .review_items
        .iter()
        .find(|i| i.feature == FfiFeature::DownloadsClean)
        .unwrap();
    let store = SmartCareSessionStore::default();
    let token = store.install(prepared.session).unwrap();
    let log = crate::activity::ActivityLog::with_path(root().join("trash.jsonl"));
    let context = SmartCareRunContext::fixture_with_trash(&root(), &trash_root, &log);
    let result = run_smart_care_request_with_context(
        &store,
        FfiSmartCareRunRequest {
            token,
            selections: vec![
                FfiSmartCareSelection {
                    item_id: empty.id.clone(),
                    mode: FfiDeletionMode::PermanentDelete,
                },
                FfiSmartCareSelection {
                    item_id: dl.id.clone(),
                    mode: FfiDeletionMode::Trash,
                },
            ],
        },
        &context,
        &CancellationToken::new(),
        |_| {},
    )
    .unwrap();
    assert!(!captured.exists());
    assert!(late.exists());
    assert!(!download.exists());
    assert_eq!(result.logical_bytes_removed, 8);
    assert_eq!(result.bytes_ready_to_reclaim, 8);
    assert_eq!(result.status, FfiSmartCareRunStatus::Succeeded);
    assert!(result.requires_follow_up);
    let empty_result = result
        .feature_results
        .iter()
        .find(|r| r.feature == FfiFeature::EmptyTrash)
        .unwrap();
    assert_eq!(
        (
            empty_result.status,
            empty_result.succeeded,
            empty_result.failed,
            empty_result.skipped,
            empty_result.logical_bytes_removed,
            empty_result.bytes_ready_to_reclaim
        ),
        (FfiSmartCareRunStatus::Succeeded, 1, 0, 0, 8, 0)
    );
    let download_result = result
        .feature_results
        .iter()
        .find(|r| r.feature == FfiFeature::DownloadsClean)
        .unwrap();
    assert_eq!(
        (
            download_result.status,
            download_result.succeeded,
            download_result.failed,
            download_result.skipped,
            download_result.logical_bytes_removed,
            download_result.bytes_ready_to_reclaim
        ),
        (FfiSmartCareRunStatus::Succeeded, 1, 0, 0, 0, 8)
    );
    assert!(named_entries("captured-trash").is_empty());
    assert_eq!(fs::read(&late).unwrap(), b"late");
    assert_eq!(named_entries("late-trash").len(), 1);
    let moved = named_entries("smart-care-trash-download.dmg");
    assert_eq!(moved.len(), 1);
    assert_eq!(fs::read(&moved[0]).unwrap(), b"download");
    fs::remove_file(late).unwrap();
    for path in named_entries("smart-care-trash-download.dmg") {
        fs::remove_file(path).unwrap();
    }
}

#[test]
#[ignore = "layer-c: requires owned disposable APFS fixture"]
fn smart_care_run_rejects_replaced_selected_path_and_stops_later_targets() {
    let path = root().join("smart-care-replaced");
    let later = root().join("smart-care-replaced-later.dmg");
    fs::write(&path, b"original").unwrap();
    fs::write(&later, b"later").unwrap();
    let mut scan = empty_detailed_scan();
    scan.junk_files.junk_files.push(junk(path.clone(), 8, true));
    scan.my_clutter.downloads_items.push(DownloadItem {
        path: later.clone(),
        size: 5,
        category: DownloadCategory::Installer,
        last_modified: None,
        age_days: 30,
        reason: "later".into(),
    });
    let prepared = prepare_smart_care_scan_with_context(
        &scan,
        Instant::now(),
        &SmartCareBuildContext::fixture(&root(), None),
    )
    .unwrap();
    let item = prepared
        .review_items
        .iter()
        .find(|i| i.feature == FfiFeature::SystemJunkClean)
        .unwrap()
        .clone();
    let later_item = prepared
        .review_items
        .iter()
        .find(|i| i.feature == FfiFeature::DownloadsClean)
        .unwrap()
        .clone();
    assert_eq!(later_item.allowed_modes, [FfiDeletionMode::Trash]);
    let store = SmartCareSessionStore::default();
    let token = store.install(prepared.session).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"replacement").unwrap();
    let log = crate::activity::ActivityLog::with_path(root().join("replacement.jsonl"));
    let context = SmartCareRunContext::fixture(&root(), &log);
    let result = run_smart_care_request_with_context(
        &store,
        FfiSmartCareRunRequest {
            token,
            selections: vec![
                FfiSmartCareSelection {
                    item_id: item.id,
                    mode: FfiDeletionMode::PermanentDelete,
                },
                FfiSmartCareSelection {
                    item_id: later_item.id,
                    mode: FfiDeletionMode::Trash,
                },
            ],
        },
        &context,
        &CancellationToken::new(),
        |_| {},
    )
    .expect("identity mismatch is reported as a failed feature result");
    assert_eq!(result.status, FfiSmartCareRunStatus::Failed);
    assert_eq!(result.logical_bytes_removed, 0);
    assert_eq!(result.bytes_ready_to_reclaim, 0);
    let failed = result
        .feature_results
        .iter()
        .find(|feature| feature.feature == FfiFeature::SystemJunkClean)
        .unwrap();
    assert_eq!(
        (
            failed.status,
            failed.succeeded,
            failed.failed,
            failed.skipped,
        ),
        (FfiSmartCareRunStatus::Failed, 0, 1, 0)
    );
    let skipped = result
        .feature_results
        .iter()
        .find(|feature| feature.feature == FfiFeature::DownloadsClean)
        .unwrap();
    assert_eq!(
        (
            skipped.status,
            skipped.succeeded,
            skipped.failed,
            skipped.skipped,
        ),
        (FfiSmartCareRunStatus::Skipped, 0, 0, 1)
    );
    let public = format!("{result:?}");
    assert!(!public.contains(root().to_string_lossy().as_ref()));
    assert!(!public.contains("smart-care-replaced"));
    assert!(!public.contains("smart-care-replaced-later.dmg"));
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
    fs::remove_file(path).unwrap();
    assert_eq!(fs::read(&later).unwrap(), b"later");
    fs::remove_file(later).unwrap();
}

#[test]
#[ignore = "layer-c: requires owned disposable APFS fixture"]
fn smart_care_run_cancellation_reports_only_completed_targets() {
    let paths: Vec<_> = (0..3)
        .map(|i| root().join(format!("smart-care-cancelled-{i}")))
        .collect();
    for path in &paths {
        fs::write(path, b"cancel").unwrap();
    }
    let (store, token, items) = prepared_many(&paths);
    let cancel = CancellationToken::new();
    let cancelled_at = std::cell::Cell::new(None);
    let result = run_items(&store, token, &items, &cancel, |progress| {
        if progress.completed_targets == 1 && cancelled_at.get().is_none() {
            cancelled_at.set(Some(Instant::now()));
            cancel.cancel();
        }
    });
    let cancellation_latency = cancelled_at.get().unwrap().elapsed();
    println!(
        "smart-care metric: cancellation duration_ms={} completed_targets={} latency_ms={}",
        result.duration_ms,
        result.feature_results[0].succeeded,
        cancellation_latency.as_millis()
    );
    assert_eq!(result.status, FfiSmartCareRunStatus::Cancelled);
    assert_eq!(result.feature_results[0].succeeded, 1);
    assert_eq!(result.feature_results[0].skipped, 2);
    assert_eq!(result.feature_results[0].logical_bytes_removed, 6);
    assert_eq!(result.feature_results[0].bytes_ready_to_reclaim, 0);
    assert_eq!(result.logical_bytes_removed, 6);
    assert_eq!(result.feature_results[0].failed, 0);
    assert!(cancellation_latency < Duration::from_secs(1));
    assert!(!paths[0].exists() && paths[1].exists() && paths[2].exists());
    assert!(named_entries("smart-care-cancelled-0").is_empty());
    assert_eq!(fs::read(&paths[1]).unwrap(), b"cancel");
    assert_eq!(fs::read(&paths[2]).unwrap(), b"cancel");
    for path in paths.iter().skip(1) {
        fs::remove_file(path).unwrap();
    }
}

#[test]
#[ignore = "layer-c: requires owned disposable APFS fixture"]
fn smart_care_run_progress_starts_within_250ms() {
    let path = root().join("smart-care-progress");
    fs::write(&path, b"progress").unwrap();
    let (store, token, item) = prepared(&path);
    let first = std::cell::Cell::new(None);
    let started = Instant::now();
    let log = crate::activity::ActivityLog::with_path(root().join("progress.jsonl"));
    let context = SmartCareRunContext::fixture(&root(), &log);
    let result = run_smart_care_request_with_context(
        &store,
        FfiSmartCareRunRequest {
            token,
            selections: vec![FfiSmartCareSelection {
                item_id: item.id,
                mode: FfiDeletionMode::PermanentDelete,
            }],
        },
        &context,
        &CancellationToken::new(),
        |_| {
            if first.get().is_none() {
                first.set(Some(started.elapsed()));
            }
        },
    )
    .unwrap();
    let first_latency = first.into_inner().unwrap();
    assert_eq!(result.status, FfiSmartCareRunStatus::Succeeded);
    assert_eq!(result.feature_results[0].succeeded, 1);
    assert_eq!(result.feature_results[0].failed, 0);
    assert_eq!(result.feature_results[0].skipped, 0);
    assert_eq!(result.logical_bytes_removed, 8);
    assert_eq!(result.bytes_ready_to_reclaim, 0);
    assert!(!path.exists());
    assert!(named_entries("smart-care-progress").is_empty());
    assert!(first_latency < Duration::from_millis(250));
    println!(
        "smart-care metric: first_progress_ms={}",
        first_latency.as_millis()
    );
}

#[test]
#[ignore = "layer-c: requires owned disposable APFS fixture"]
fn smart_care_run_finishes_fixture_batch_under_180s() {
    let paths: Vec<_> = (0..8)
        .map(|i| root().join(format!("smart-care-batch-{i}")))
        .collect();
    for path in &paths {
        fs::write(path, b"batch").unwrap();
    }
    let (store, token, items) = prepared_many(&paths);
    let started = Instant::now();
    let result = run_items(&store, token, &items, &CancellationToken::new(), |_| {});
    let wall = started.elapsed();
    assert!(wall < Duration::from_secs(180));
    assert_eq!(result.status, FfiSmartCareRunStatus::Succeeded);
    assert_eq!(result.feature_results[0].succeeded as usize, paths.len());
    assert_eq!(result.feature_results[0].failed, 0);
    assert_eq!(result.feature_results[0].skipped, 0);
    assert_eq!(result.logical_bytes_removed, 40);
    assert_eq!(result.bytes_ready_to_reclaim, 0);
    assert!(paths.iter().all(|path| !path.exists()));
    for path in &paths {
        assert!(named_entries(path.file_name().unwrap().to_str().unwrap()).is_empty());
    }
    println!(
        "smart-care metric: batch_product_ms={} batch_wall_ms={} mutated_targets={}",
        result.duration_ms,
        wall.as_millis(),
        paths.len()
    );
}

#[test]
#[ignore = "layer-c: requires owned disposable APFS fixture"]
fn smart_care_run_token_cannot_replay_after_every_terminal_outcome() {
    let path = root().join("smart-care-replay");
    fs::write(&path, b"replay").unwrap();
    let (store, token, item) = prepared(&path);
    let request = FfiSmartCareRunRequest {
        token: token.clone(),
        selections: vec![FfiSmartCareSelection {
            item_id: item.id.clone(),
            mode: FfiDeletionMode::PermanentDelete,
        }],
    };
    let log = crate::activity::ActivityLog::with_path(root().join("replay.jsonl"));
    let context = SmartCareRunContext::fixture(&root(), &log);
    let result = run_smart_care_request_with_context(
        &store,
        request.clone(),
        &context,
        &CancellationToken::new(),
        |_| {},
    )
    .unwrap();
    assert_eq!(result.status, FfiSmartCareRunStatus::Succeeded);
    assert!(!path.exists());
    assert!(run_smart_care_request_with_context(
        &store,
        request,
        &context,
        &CancellationToken::new(),
        |_| {}
    )
    .is_err());

    let failure_path = root().join("smart-care-replay-failure");
    fs::write(&failure_path, b"failure").unwrap();
    let (failure_store, failure_token, failure_item) = prepared(&failure_path);
    fs::remove_file(&failure_path).unwrap();
    fs::write(&failure_path, b"replacement").unwrap();
    let failure_request = FfiSmartCareRunRequest {
        token: failure_token,
        selections: vec![FfiSmartCareSelection {
            item_id: failure_item.id,
            mode: FfiDeletionMode::PermanentDelete,
        }],
    };
    let failure_result = run_smart_care_request_with_context(
        &failure_store,
        failure_request.clone(),
        &context,
        &CancellationToken::new(),
        |_| {},
    )
    .unwrap();
    assert_eq!(failure_result.status, FfiSmartCareRunStatus::Failed);
    assert!(run_smart_care_request_with_context(
        &failure_store,
        failure_request,
        &context,
        &CancellationToken::new(),
        |_| {}
    )
    .is_err());
    assert_eq!(fs::read(&failure_path).unwrap(), b"replacement");
    fs::remove_file(failure_path).unwrap();

    let cancel_path = root().join("smart-care-replay-cancel");
    fs::write(&cancel_path, b"cancel").unwrap();
    let (cancel_store, cancel_token, cancel_item) = prepared(&cancel_path);
    let cancel_request = FfiSmartCareRunRequest {
        token: cancel_token,
        selections: vec![FfiSmartCareSelection {
            item_id: cancel_item.id,
            mode: FfiDeletionMode::PermanentDelete,
        }],
    };
    let cancel = CancellationToken::new();
    cancel.cancel();
    let cancel_result = run_smart_care_request_with_context(
        &cancel_store,
        cancel_request.clone(),
        &context,
        &cancel,
        |_| {},
    )
    .unwrap();
    assert_eq!(cancel_result.status, FfiSmartCareRunStatus::Cancelled);
    assert!(run_smart_care_request_with_context(
        &cancel_store,
        cancel_request,
        &context,
        &CancellationToken::new(),
        |_| {}
    )
    .is_err());
    assert!(cancel_path.exists());
    fs::remove_file(cancel_path).unwrap();
}
