//! Owned APFS Layer C mutation postconditions.
//!
//! This is deliberately a crate-internal ignored test module.  Keeping it in
//! the library test build lets it use the one-shot mutation and Trash seams
//! without adding a production or FFI testing API.

#![cfg(all(test, target_os = "macos"))]

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::mutation::object_stage::{self, ObjectStageTestPoint};
use super::{
    CleanError, MutationAuthority, MutationCandidate, MutationExecutionTerminal, MutationOperation,
    MutationScope,
};

fn fixture_root() -> PathBuf {
    let root = PathBuf::from(std::env::var_os("EMERALD_LAYER_C_ROOT").expect("Layer C root"));
    let mount = PathBuf::from(std::env::var_os("EMERALD_LAYER_C_MOUNT").expect("Layer C mount"));
    let marker = PathBuf::from(std::env::var_os("EMERALD_LAYER_C_MARKER").expect("Layer C marker"));
    let canonical_root = root.canonicalize().expect("canonical fixture root");
    let canonical_mount = mount.canonicalize().expect("canonical fixture mount");
    assert!(canonical_root.starts_with(&canonical_mount));
    assert_ne!(canonical_root, canonical_mount);
    assert_eq!(marker, canonical_mount.join(".emerald-layer-c-owner.json"));
    let marker_json: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    let run_id = std::env::var("EMERALD_LAYER_C_RUN_ID").unwrap();
    assert!(
        !run_id.is_empty()
            && run_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    );
    assert_eq!(
        canonical_root.file_name().unwrap().to_string_lossy(),
        run_id
    );
    assert_eq!(marker_json["schema_version"].as_u64(), Some(1));
    assert_eq!(marker_json["run_id"].as_str(), Some(run_id.as_str()));
    let expected_uuid = std::env::var("EMERALD_LAYER_C_VOLUME_UUID").unwrap();
    assert_eq!(
        marker_json["volume_uuid"].as_str(),
        Some(expected_uuid.as_str())
    );
    assert_eq!(
        marker_json["fixture_root"].as_str().unwrap(),
        canonical_root.to_str().unwrap()
    );
    let output = std::process::Command::new("diskutil")
        .args(["info", "-plist"])
        .arg(&canonical_mount)
        .output()
        .expect("diskutil");
    assert!(output.status.success());
    let plist = plist::Value::from_reader_xml(output.stdout.as_slice()).unwrap();
    let dict = plist.as_dictionary().unwrap();
    assert_eq!(dict["FilesystemType"].as_string(), Some("apfs"));
    assert!(dict["DeviceNode"]
        .as_string()
        .unwrap()
        .starts_with("/dev/disk"));
    assert_eq!(dict["VolumeUUID"].as_string(), Some(expected_uuid.as_str()));
    assert_eq!(
        fs::symlink_metadata(&canonical_root).unwrap().dev(),
        fs::symlink_metadata(&canonical_mount).unwrap().dev()
    );
    canonical_root
}

fn assert_recovery(root: &Path, recovery: &Path) {
    assert!(recovery.starts_with(root));
    assert!(recovery.exists());
    let stage = recovery.parent().expect("recovery stage directory");
    assert!(stage
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with(".emerald-stage-"));
    let stage_metadata = fs::symlink_metadata(stage).unwrap();
    assert_eq!(stage_metadata.permissions().mode() & 0o777, 0o700);
    assert_eq!(
        stage_metadata.dev(),
        fs::symlink_metadata(root).unwrap().dev()
    );
}

fn assert_no_private_stage(parent: &Path) {
    assert!(!fs::read_dir(parent)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| entry
            .file_name()
            .to_string_lossy()
            .starts_with(".emerald-stage-")));
}

fn stage_for(parent: &Path, basename: &str) -> PathBuf {
    fs::read_dir(parent)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find_map(|entry| {
            (entry
                .file_name()?
                .to_string_lossy()
                .starts_with(".emerald-stage-")
                && entry.join(basename).exists())
            .then(|| entry.join(basename))
        })
        .expect("owned stage exists at hook")
}

fn plan(path: &Path, operation: MutationOperation) -> super::mutation::MutationPlan {
    let authority = MutationAuthority::new();
    authority
        .prepare(
            &[MutationCandidate::new(
                path.to_path_buf(),
                fs::metadata(path).unwrap().len(),
            )],
            operation,
            MutationScope::confined_to(path.parent().unwrap()).unwrap(),
        )
        .unwrap()
}

#[test]
#[ignore = "Layer C: owned disposable APFS only"]
fn object_bound_stage_postconditions_are_causal_and_accounted() {
    let root = fixture_root();
    let case = root.join("causal-stage");
    fs::create_dir(&case).unwrap();
    let target = case.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("child"), b"approved").unwrap();

    let case_for_hook = case.clone();
    object_stage::install_test_hook(ObjectStageTestPoint::AfterVerify, move || {
        let staged = stage_for(&case_for_hook, "target");
        fs::remove_file(staged.join("child")).unwrap();
        fs::write(staged.join("child"), b"replacement-child-with-new-size").unwrap();
    });
    let outcome = MutationAuthority::new().execute_with_outcome(
        plan(&target, MutationOperation::PermanentDelete),
        |_, _, _| {},
        || false,
    );
    assert!(matches!(
        outcome.terminal,
        MutationExecutionTerminal::Critical(CleanError::RecoveryRequired)
    ));
    assert_eq!(outcome.result.files_deleted, 0);
    assert_eq!(outcome.result.logical_bytes_removed, 0);
    assert_eq!(outcome.result.bytes_ready_to_reclaim, 0);
    let recovery = outcome.retained_recovery_path.unwrap();
    assert_recovery(&root, &recovery);
    assert_eq!(
        fs::read(recovery.join("child")).unwrap(),
        b"replacement-child-with-new-size"
    );
    assert!(!target.exists());
}

#[test]
#[ignore = "Layer C: owned disposable APFS only"]
fn object_bound_late_entry_is_retained_after_staged_verify() {
    let root = fixture_root();
    let case = root.join("causal-late-entry");
    fs::create_dir(&case).unwrap();
    let target = case.join("target");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("child"), b"approved").unwrap();
    let case_for_hook = case.clone();
    object_stage::install_test_hook(ObjectStageTestPoint::AfterVerify, move || {
        fs::write(
            stage_for(&case_for_hook, "target").join("late"),
            b"late-entry",
        )
        .unwrap();
    });
    let outcome = MutationAuthority::new().execute_with_outcome(
        plan(&target, MutationOperation::PermanentDelete),
        |_, _, _| {},
        || false,
    );
    assert!(matches!(
        outcome.terminal,
        MutationExecutionTerminal::Critical(CleanError::RecoveryRequired)
    ));
    assert_eq!(outcome.result.files_deleted, 0);
    assert_eq!(outcome.result.logical_bytes_removed, 0);
    assert_eq!(outcome.result.bytes_ready_to_reclaim, 0);
    let recovery = outcome.retained_recovery_path.expect("late entry recovery");
    assert_recovery(&root, &recovery);
    assert_eq!(fs::read(recovery.join("late")).unwrap(), b"late-entry");
    assert!(!target.exists());
}

#[test]
#[ignore = "Layer C: owned disposable APFS only"]
fn object_bound_trash_failure_is_fixture_only_and_never_permanent() {
    let root = fixture_root();
    let case = root.join("causal-trash");
    let trash = case.join("fixture-trash");
    fs::create_dir_all(&trash).unwrap();
    let target = case.join("target.txt");
    fs::write(&target, b"approved").unwrap();
    fs::write(trash.join("target.txt"), b"occupant").unwrap();
    let outcome = MutationAuthority::new().execute_with_outcome_to_fixture_trash(
        plan(&target, MutationOperation::Trash),
        |_, _, _| {},
        || false,
        &trash,
    );
    assert_eq!(outcome.result.files_deleted, 0);
    assert_eq!(outcome.result.logical_bytes_removed, 0);
    assert_eq!(outcome.result.bytes_ready_to_reclaim, 0);
    assert_eq!(fs::read(&target).unwrap(), b"approved");
    assert!(outcome.retained_recovery_path.is_none());
    assert_eq!(fs::read(trash.join("target.txt")).unwrap(), b"occupant");
    assert_no_private_stage(&case);
}

#[test]
#[ignore = "Layer C: owned disposable APFS only"]
fn object_bound_rollback_collision_keeps_occupant_and_recovery() {
    let root = fixture_root();
    let case = root.join("causal-rollback-collision");
    let trash = case.join("fixture-trash");
    fs::create_dir_all(&trash).unwrap();
    let target = case.join("target.txt");
    fs::write(&target, b"approved").unwrap();
    let target_for_hook = target.clone();
    object_stage::install_test_hook(ObjectStageTestPoint::BeforeRollback, move || {
        fs::write(&target_for_hook, b"occupant").unwrap();
    });
    fs::write(trash.join("target.txt"), b"trash-occupant").unwrap();
    let outcome = MutationAuthority::new().execute_with_outcome_to_fixture_trash(
        plan(&target, MutationOperation::Trash),
        |_, _, _| {},
        || false,
        &trash,
    );
    let recovery = outcome
        .retained_recovery_path
        .expect("rollback collision recovery");
    assert!(matches!(
        outcome.terminal,
        MutationExecutionTerminal::Critical(CleanError::RecoveryRequired)
    ));
    assert_eq!(outcome.result.files_deleted, 0);
    assert_eq!(outcome.result.logical_bytes_removed, 0);
    assert_eq!(outcome.result.bytes_ready_to_reclaim, 0);
    assert_recovery(&root, &recovery);
    assert_eq!(fs::read(&target).unwrap(), b"occupant");
    assert_eq!(fs::read(&recovery).unwrap(), b"approved");
    assert_eq!(
        fs::read(trash.join("target.txt")).unwrap(),
        b"trash-occupant"
    );
}

#[test]
#[ignore = "Layer C: owned disposable APFS only"]
fn object_bound_cancellation_finishes_current_and_leaves_next() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let root = fixture_root();
    let case = root.join("causal-cancellation");
    fs::create_dir(&case).unwrap();
    let first = case.join("first.txt");
    let second = case.join("second.txt");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    let staged = Arc::new(Mutex::new(None::<(PathBuf, u64)>));
    let staged_hook = Arc::clone(&staged);
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_hook = Arc::clone(&cancelled);
    let case_hook = case.clone();
    object_stage::install_test_hook(ObjectStageTestPoint::AfterVerify, move || {
        let path = stage_for(&case_hook, "first.txt");
        let device = fs::symlink_metadata(&path).unwrap().dev();
        *staged_hook.lock().unwrap() = Some((path, device));
        cancelled_hook.store(true, Ordering::SeqCst);
    });
    let authority = MutationAuthority::new();
    let preview = authority
        .capture_preview(
            &[
                MutationCandidate::new(first.clone(), 5),
                MutationCandidate::new(second.clone(), 6),
            ],
            &[MutationOperation::PermanentDelete],
            MutationScope::confined_to(&case).unwrap(),
        )
        .unwrap();
    let plan = authority
        .approve_preview(
            &preview,
            &[first.clone(), second.clone()],
            MutationOperation::PermanentDelete,
        )
        .unwrap();
    let outcome =
        authority.execute_with_outcome(plan, |_, _, _| {}, || cancelled.load(Ordering::SeqCst));
    assert!(matches!(
        outcome.terminal,
        MutationExecutionTerminal::Cancelled {
            target_started: false
        }
    ));
    assert_eq!(outcome.result.planned_files, 2);
    assert_eq!(outcome.result.files_deleted, 1);
    assert_eq!(outcome.result.logical_bytes_removed, 5);
    assert!(outcome.retained_recovery_path.is_none());
    assert!(!first.exists());
    assert_eq!(fs::read(&second).unwrap(), b"second");
    let (staged_path, staged_device) = staged.lock().unwrap().clone().unwrap();
    assert!(staged_path.starts_with(&root));
    assert_eq!(staged_device, fs::symlink_metadata(&root).unwrap().dev());
    assert!(!staged_path.exists());
    assert!(!staged_path.parent().unwrap().exists());
    assert_no_private_stage(&case);
}
