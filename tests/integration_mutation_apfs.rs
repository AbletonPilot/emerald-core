//! Layer C destructive verification for the single mutation authority.
//!
//! This test refuses to run unless `run-layer-c-mutation.sh` supplies a
//! disposable APFS mount, a matching volume UUID, and an ownership marker.

#![cfg(target_os = "macos")]

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use emerald_core::cleaner::{
    CleanError, Cleaner, MutationAuthority, MutationCandidate, MutationOperation, MutationScope,
};
use emerald_core::ffi::{EmeraldEngine, FfiCleanupOptions, FfiFeature};
use emerald_core::models::{CleanupOptions, FileInfo, JunkCategory};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct OwnershipMarker {
    schema_version: u32,
    run_id: String,
    volume_uuid: String,
    fixture_root: PathBuf,
}

struct LayerCFixture {
    root: PathBuf,
    volume_uuid: String,
}

impl LayerCFixture {
    fn from_environment() -> Result<Self, String> {
        let root = required_path("EMERALD_LAYER_C_ROOT")?;
        let mount = required_path("EMERALD_LAYER_C_MOUNT")?;
        let marker_path = required_path("EMERALD_LAYER_C_MARKER")?;
        let run_id = std::env::var("EMERALD_LAYER_C_RUN_ID")
            .map_err(|_| "EMERALD_LAYER_C_RUN_ID is missing".to_string())?;
        let expected_uuid = std::env::var("EMERALD_LAYER_C_VOLUME_UUID")
            .map_err(|_| "EMERALD_LAYER_C_VOLUME_UUID is missing".to_string())?;

        if run_id.is_empty()
            || !run_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err("invalid Layer C run ID".into());
        }

        let canonical_root = root
            .canonicalize()
            .map_err(|error| format!("canonicalize fixture root: {error}"))?;
        let canonical_mount = mount
            .canonicalize()
            .map_err(|error| format!("canonicalize APFS mount: {error}"))?;
        if canonical_root == canonical_mount || !canonical_root.starts_with(&canonical_mount) {
            return Err("fixture root is not a strict descendant of the APFS mount".into());
        }
        if canonical_root.file_name().and_then(|name| name.to_str()) != Some(run_id.as_str()) {
            return Err("fixture root name does not match the run ID".into());
        }
        if marker_path != canonical_mount.join(".emerald-layer-c-owner.json") {
            return Err("ownership marker is not at the APFS mount root".into());
        }

        let marker: OwnershipMarker = serde_json::from_slice(
            &fs::read(&marker_path).map_err(|error| format!("read ownership marker: {error}"))?,
        )
        .map_err(|error| format!("parse ownership marker: {error}"))?;
        if marker.schema_version != 1
            || marker.run_id != run_id
            || marker.volume_uuid != expected_uuid
            || marker.fixture_root != canonical_root
        {
            return Err("ownership marker does not match the requested Layer C run".into());
        }

        let (filesystem, actual_uuid) = disk_identity(&canonical_mount)?;
        if !filesystem.eq_ignore_ascii_case("apfs") {
            return Err(format!("fixture filesystem is {filesystem}, not APFS"));
        }
        if actual_uuid != expected_uuid {
            return Err(format!(
                "APFS UUID mismatch: expected {expected_uuid}, got {actual_uuid}"
            ));
        }

        Ok(Self {
            root: canonical_root,
            volume_uuid: actual_uuid,
        })
    }

    fn case_dir(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::create_dir(&path).expect("create isolated Layer C case directory");
        path
    }
}

fn required_path(name: &str) -> Result<PathBuf, String> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} is missing"))
}

fn disk_identity(path: &Path) -> Result<(String, String), String> {
    let output = Command::new("diskutil")
        .args(["info", "-plist"])
        .arg(path)
        .output()
        .map_err(|error| format!("run diskutil: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "diskutil failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let value = plist::Value::from_reader_xml(output.stdout.as_slice())
        .map_err(|error| format!("parse diskutil plist: {error}"))?;
    let dictionary = value
        .as_dictionary()
        .ok_or_else(|| "diskutil output is not a dictionary".to_string())?;
    let filesystem = dictionary
        .get("FilesystemType")
        .and_then(plist::Value::as_string)
        .ok_or_else(|| "diskutil output has no FilesystemType".to_string())?;
    let uuid = dictionary
        .get("VolumeUUID")
        .and_then(plist::Value::as_string)
        .ok_or_else(|| "diskutil output has no VolumeUUID".to_string())?;
    Ok((filesystem.to_string(), uuid.to_string()))
}

fn candidate(path: &Path) -> MutationCandidate {
    MutationCandidate::from_path(path).expect("capture Layer C candidate")
}

fn file_info(path: PathBuf) -> FileInfo {
    let size = fs::metadata(&path).expect("fixture metadata").len();
    FileInfo {
        path,
        size,
        category: JunkCategory::SystemJunk,
        modified: None,
        is_safe_to_delete: true,
    }
}

#[test]
#[ignore = "layer-c: requires a disposable APFS mount with ownership marker and UUID"]
fn disposable_apfs_mutation_postconditions() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    assert!(!fixture.volume_uuid.is_empty());

    let permanent = fixture.case_dir("permanent-delete");
    let symlink_tree = permanent.join("symlink-tree");
    let sibling = permanent.join("sibling.txt");
    fs::create_dir(&symlink_tree).unwrap();
    fs::write(symlink_tree.join("nested.txt"), b"must survive refusal").unwrap();
    fs::write(&sibling, b"survive").unwrap();
    let escaped = permanent.join("escaped.txt");
    fs::write(&escaped, b"must not be followed").unwrap();
    std::os::unix::fs::symlink(&escaped, symlink_tree.join("escaped-link")).unwrap();
    let cleaner = Cleaner::new();
    let refusal = cleaner
        .prepare_cleanup(
            &[file_info(symlink_tree.clone())],
            &CleanupOptions::permanent(),
            MutationScope::confined_to(&permanent).unwrap(),
        )
        .expect_err("a deletion tree containing a symlink must fail closed");
    assert!(matches!(refusal, CleanError::UnsupportedTarget { .. }));
    assert_eq!(
        fs::read(symlink_tree.join("nested.txt")).unwrap(),
        b"must survive refusal"
    );
    assert_eq!(fs::read(&escaped).unwrap(), b"must not be followed");

    let target_dir = permanent.join("target");
    fs::create_dir(&target_dir).unwrap();
    fs::write(target_dir.join("nested.txt"), b"delete").unwrap();
    let plan = cleaner
        .prepare_cleanup(
            &[file_info(target_dir.clone())],
            &CleanupOptions::permanent(),
            MutationScope::confined_to(&permanent).unwrap(),
        )
        .unwrap();
    let result = cleaner.execute_cleanup(plan).unwrap();
    assert!(!target_dir.exists());
    assert_eq!(result.planned_files, 1);
    assert_eq!(result.files_deleted, 1, "a directory is one logical target");
    assert_eq!(fs::read(&escaped).unwrap(), b"must not be followed");
    assert_eq!(fs::read(&sibling).unwrap(), b"survive");

    let hard_links = fixture.case_dir("hard-links");
    let first = hard_links.join("first.txt");
    let second = hard_links.join("second.txt");
    fs::write(&first, b"linked payload").unwrap();
    fs::hard_link(&first, &second).unwrap();
    Cleaner::new()
        .delete_file(&first, emerald_core::cleaner::DeletionMode::PermanentDelete)
        .unwrap();
    assert!(!first.exists());
    assert_eq!(fs::read(&second).unwrap(), b"linked payload");

    let replacement = fixture.case_dir("directory-replacement");
    let approved = replacement.join("approved");
    fs::create_dir(&approved).unwrap();
    fs::write(approved.join("old.txt"), b"old").unwrap();
    let authority = MutationAuthority::new();
    let plan = authority
        .prepare(
            &[candidate(&approved)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(&replacement).unwrap(),
        )
        .unwrap();
    let original = replacement.join("original");
    fs::rename(&approved, &original).unwrap();
    fs::create_dir(&approved).unwrap();
    fs::write(approved.join("new.txt"), b"new").unwrap();
    assert!(matches!(
        authority.execute(plan),
        Err(CleanError::IdentityMismatch { .. })
    ));
    assert_eq!(fs::read(approved.join("new.txt")).unwrap(), b"new");

    let symlink_case = fixture.case_dir("symlink-swap");
    let selected = symlink_case.join("selected.txt");
    let protected_sibling = symlink_case.join("protected.txt");
    fs::write(&selected, b"selected").unwrap();
    fs::write(&protected_sibling, b"protected").unwrap();
    let plan = authority
        .prepare(
            &[candidate(&selected)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(&symlink_case).unwrap(),
        )
        .unwrap();
    fs::rename(&selected, symlink_case.join("selected.old")).unwrap();
    std::os::unix::fs::symlink(&protected_sibling, &selected).unwrap();
    assert!(matches!(
        authority.execute(plan),
        Err(CleanError::IdentityMismatch { .. })
    ));
    assert_eq!(fs::read(&protected_sibling).unwrap(), b"protected");

    let cancellation = fixture.case_dir("cancellation");
    let paths: Vec<_> = (0..3)
        .map(|index| {
            let path = cancellation.join(format!("item-{index}.txt"));
            fs::write(&path, b"cancel").unwrap();
            path
        })
        .collect();
    let files: Vec<_> = paths.iter().cloned().map(file_info).collect();
    let cleaner = Cleaner::new();
    let cleanup_plan = cleaner
        .prepare_cleanup(
            &files,
            &CleanupOptions::permanent(),
            MutationScope::confined_to(&cancellation).unwrap(),
        )
        .unwrap();
    let cancel = Rc::new(Cell::new(false));
    let set_cancel = Rc::clone(&cancel);
    let check_cancel = Rc::clone(&cancel);
    let error = cleaner
        .execute_cleanup_with_controls(
            cleanup_plan,
            move |index, _, _| {
                if index == 0 {
                    set_cancel.set(true);
                }
            },
            move || check_cancel.get(),
        )
        .expect_err("cancellation must stop after the first target");
    assert!(matches!(error, CleanError::Cancelled { completed: 1 }));
    assert!(!paths[0].exists());
    assert!(paths[1].exists());
    assert!(paths[2].exists());

    let exclusive_move = fixture.case_dir("exclusive-move");
    let source = exclusive_move.join("source.txt");
    let destination = exclusive_move.join("destination.txt");
    fs::write(&source, b"move").unwrap();
    Cleaner::new().move_path(&source, &destination).unwrap();
    assert!(!source.exists());
    assert_eq!(fs::read(&destination).unwrap(), b"move");

    let cross_volume = fixture.case_dir("cross-volume");
    let cross_source = cross_volume.join("source.txt");
    fs::write(&cross_source, b"must remain after EXDEV").unwrap();
    let host_temp = tempfile::TempDir::new().unwrap();
    let cross_destination = host_temp.path().join("destination.txt");
    let cross_error = Cleaner::new()
        .move_path(&cross_source, &cross_destination)
        .expect_err("cross-volume atomic move must fail without copy fallback");
    assert!(matches!(cross_error, CleanError::MoveFailed { .. }));
    assert_eq!(fs::read(&cross_source).unwrap(), b"must remain after EXDEV");
    assert!(!cross_destination.exists());

    let updater = fixture.case_dir("updater-rollback");
    let target = updater.join("Emerald.app");
    let replacement = updater.join("replacement.app");
    let backups = updater.join("backups");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("version.txt"), b"old").unwrap();
    fs::create_dir(&backups).unwrap();
    let backup = backups.join("Emerald.app");
    Cleaner::new().move_path(&target, &backup).unwrap();
    fs::create_dir(&replacement).unwrap();
    fs::write(replacement.join("version.txt"), b"new").unwrap();
    Cleaner::new().move_path(&replacement, &target).unwrap();
    assert_eq!(fs::read(target.join("version.txt")).unwrap(), b"new");
    Cleaner::new()
        .delete_file(
            &target,
            emerald_core::cleaner::DeletionMode::PermanentDelete,
        )
        .unwrap();
    Cleaner::new().move_path(&backup, &target).unwrap();
    assert_eq!(fs::read(target.join("version.txt")).unwrap(), b"old");

    let trash = fixture.case_dir("trash");
    let trash_target = trash.join("trash-me.txt");
    let trash_sibling = trash.join("keep.txt");
    fs::write(&trash_target, b"recoverable").unwrap();
    fs::write(&trash_sibling, b"keep").unwrap();
    Cleaner::new()
        .delete_file(&trash_target, emerald_core::cleaner::DeletionMode::Trash)
        .unwrap();
    assert!(!trash_target.exists());
    assert_eq!(fs::read(&trash_sibling).unwrap(), b"keep");

    let shred = fixture.case_dir("shred");
    let shred_target = shred.join("secret.bin");
    let shred_sibling = shred.join("keep.bin");
    fs::write(&shred_target, vec![0x5a; 64 * 1024]).unwrap();
    fs::write(&shred_sibling, b"keep").unwrap();
    Cleaner::new()
        .shred_file_with_passes(&shred_target, 1)
        .unwrap();
    assert!(!shred_target.exists());
    assert_eq!(fs::read(&shred_sibling).unwrap(), b"keep");

    let high_volume = fixture.case_dir("high-volume");
    let files: Vec<_> = (0..1_000)
        .map(|index| {
            let path = high_volume.join(format!("item-{index:04}.tmp"));
            fs::write(&path, b"x").unwrap();
            file_info(path)
        })
        .collect();
    let cleaner = Cleaner::new();
    let plan = cleaner
        .prepare_cleanup(
            &files,
            &CleanupOptions::permanent(),
            MutationScope::confined_to(&high_volume).unwrap(),
        )
        .unwrap();
    let started = Instant::now();
    let result = cleaner.execute_cleanup(plan).unwrap();
    let elapsed = started.elapsed();
    eprintln!(
        "layer-c metric: permanent cleanup of 1,000 files completed in {:.3}s",
        elapsed.as_secs_f64()
    );
    assert_eq!(result.files_deleted, 1_000);
    assert!(result.errors.is_empty());
    assert!(
        elapsed < Duration::from_secs(10),
        "1,000-file cleanup took {elapsed:?}"
    );
}

#[test]
#[ignore = "layer-c: object-bound race postconditions require an owned disposable APFS image"]
fn disposable_apfs_object_bound_race_postconditions() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    let authority = MutationAuthority::new();

    // A replacement at the approved source name must remain untouched.  The
    // original is kept under a different name so this also proves that the
    // executor did not follow the reviewed pathname after the swap.
    let source_case = fixture.case_dir("object-bound-source-replacement");
    let selected = source_case.join("selected");
    fs::write(&selected, b"approved").unwrap();
    let plan = authority
        .prepare(
            &[candidate(&selected)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(&source_case).unwrap(),
        )
        .unwrap();
    let original = source_case.join("approved-original");
    fs::rename(&selected, &original).unwrap();
    fs::write(&selected, b"replacement").unwrap();
    assert!(matches!(
        authority.execute(plan),
        Err(CleanError::IdentityMismatch { .. })
    ));
    assert_eq!(fs::read(&selected).unwrap(), b"replacement");
    assert_eq!(fs::read(&original).unwrap(), b"approved");

    // Both a changed child and a late child invalidate a reviewed directory;
    // neither mutation may be consumed by the abort path.
    for (name, late_entry) in [("child-replacement", false), ("late-entry", true)] {
        let case = fixture.case_dir(name);
        let root = case.join("root");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("child"), b"approved-child").unwrap();
        let plan = authority
            .prepare(
                &[candidate(&root)],
                MutationOperation::PermanentDelete,
                MutationScope::confined_to(&case).unwrap(),
            )
            .unwrap();
        if late_entry {
            fs::write(root.join("late"), b"late-entry").unwrap();
        } else {
            fs::remove_file(root.join("child")).unwrap();
            fs::write(root.join("child"), b"replacement-child").unwrap();
        }
        assert!(matches!(
            authority.execute(plan),
            Err(CleanError::IdentityMismatch { .. })
        ));
        assert!(root.join("child").exists());
        if late_entry {
            assert_eq!(fs::read(root.join("late")).unwrap(), b"late-entry");
        } else {
            assert_eq!(fs::read(root.join("child")).unwrap(), b"replacement-child");
        }
    }

    // Trash is never a permanent-delete fallback: a reviewed replacement is
    // rejected and remains at the source name.
    let trash_case = fixture.case_dir("object-bound-trash-replacement");
    let trash_target = trash_case.join("selected.txt");
    fs::write(&trash_target, b"approved").unwrap();
    let plan = authority
        .prepare(
            &[candidate(&trash_target)],
            MutationOperation::Trash,
            MutationScope::confined_to(&trash_case).unwrap(),
        )
        .unwrap();
    fs::rename(&trash_target, trash_case.join("approved-original.txt")).unwrap();
    fs::write(&trash_target, b"replacement").unwrap();
    assert!(matches!(
        authority.execute(plan),
        Err(CleanError::IdentityMismatch { .. })
    ));
    assert_eq!(fs::read(&trash_target).unwrap(), b"replacement");

    // Cancellation is observed between logical targets: the current target
    // may commit, while the next target must retain its source object.
    let cancel_case = fixture.case_dir("object-bound-cancellation");
    let first = cancel_case.join("first.txt");
    let second = cancel_case.join("second.txt");
    fs::write(&first, b"first").unwrap();
    fs::write(&second, b"second").unwrap();
    let cleaner = Cleaner::new();
    let cleanup_plan = cleaner
        .prepare_cleanup(
            &[file_info(first.clone()), file_info(second.clone())],
            &CleanupOptions::permanent(),
            MutationScope::confined_to(&cancel_case).unwrap(),
        )
        .unwrap();
    let cancel = Rc::new(Cell::new(false));
    let set_cancel = Rc::clone(&cancel);
    let check_cancel = Rc::clone(&cancel);
    let error = cleaner
        .execute_cleanup_with_controls(
            cleanup_plan,
            move |index, _, _| {
                if index == 0 {
                    set_cancel.set(true);
                }
            },
            move || check_cancel.get(),
        )
        .expect_err("cancellation must leave the next target untouched");
    assert!(matches!(error, CleanError::Cancelled { completed: 1 }));
    assert!(!first.exists());
    assert_eq!(fs::read(&second).unwrap(), b"second");

    // Causal post-stage namespace and retained-recovery checks live in the
    // crate-internal `cleaner::apfs_tests` Layer C module, where the one-shot
    // hooks are unavailable to production builds.
}

#[test]
#[ignore = "layer-c: exercises System Junk CLI and FFI production paths on disposable APFS"]
fn system_junk_production_paths_are_bounded_to_disposable_home() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    let home = fixture.root.join("system-junk-home");
    assert_eq!(
        std::env::var_os("HOME").map(PathBuf::from),
        Some(home.clone())
    );
    assert_eq!(emerald_core::home_dir(), Some(home.clone()));
    fs::create_dir_all(home.join(".Trash")).unwrap();
    let logs = home.join("Library/Logs/com.emerald.fixture");
    fs::create_dir_all(&logs).unwrap();
    let target = logs.join("fixture.log");
    let sibling = logs.join("keep.data");
    fs::write(&target, b"system junk fixture").unwrap();
    fs::write(&sibling, b"must survive").unwrap();
    let target_size = fs::metadata(&target).unwrap().len();
    let canonical_target = target.canonicalize().unwrap();

    let cli = env!("CARGO_BIN_EXE_emerald-core");
    let scan_started = Instant::now();
    let scan = Command::new(cli)
        .env("HOME", &home)
        .args(["scan", "--json"])
        .output()
        .unwrap();
    let scan_elapsed = scan_started.elapsed();
    assert!(
        scan.status.success(),
        "CLI scan failed: {}",
        String::from_utf8_lossy(&scan.stderr)
    );
    assert!(
        scan_elapsed < Duration::from_secs(60),
        "CLI scan took {scan_elapsed:?}"
    );
    assert!(
        String::from_utf8_lossy(&scan.stdout).contains(&canonical_target.display().to_string()),
        "CLI scan output omitted fixture target: {}",
        String::from_utf8_lossy(&scan.stdout)
    );

    let engine = EmeraldEngine::new();
    let scan = engine.scan_junk(false).expect("FFI System Junk scan");
    let matching_targets: Vec<_> = scan
        .junk_files
        .iter()
        .filter(|file| Path::new(&file.path) == canonical_target)
        .collect();
    assert_eq!(
        matching_targets.len(),
        1,
        "FFI scan must find the canonical fixture target exactly once"
    );
    assert!(
        matching_targets[0].is_safe_to_delete,
        "FFI scan must mark the fixture target safe to delete"
    );

    let cleanup_started = Instant::now();
    let cleanup = engine
        .cleanup(
            vec![canonical_target.display().to_string()],
            FfiCleanupOptions {
                use_trash: true,
                secure_delete: false,
                force: false,
                dry_run: false,
            },
            FfiFeature::SystemJunkClean,
        )
        .expect("FFI System Junk cleanup from its scan preview");
    let cleanup_elapsed = cleanup_started.elapsed();
    assert_eq!(cleanup.files_deleted, 1);
    assert_eq!(cleanup.bytes_freed, target_size);
    assert!(
        cleanup.errors.is_empty(),
        "FFI cleanup errors: {:?}",
        cleanup.errors
    );
    assert!(
        cleanup_elapsed < Duration::from_secs(3),
        "FFI cleanup took {cleanup_elapsed:?}"
    );
    assert!(
        !target.exists(),
        "FFI cleanup did not move the target to Trash"
    );
    assert_eq!(
        fs::read(home.join(".Trash/fixture.log")).unwrap(),
        b"system junk fixture",
        "FFI cleanup must preserve a recoverable Trash copy"
    );
    assert_eq!(fs::read(&sibling).unwrap(), b"must survive");

    assert!(
        engine
            .cleanup(
                vec![canonical_target.display().to_string()],
                FfiCleanupOptions {
                    use_trash: true,
                    secure_delete: false,
                    force: false,
                    dry_run: false,
                },
                FfiFeature::SystemJunkClean,
            )
            .is_err(),
        "FFI System Junk preview must be one-shot"
    );
}

#[test]
#[ignore = "layer-c: validates UUID mismatch refusal on a disposable APFS mount"]
fn wrong_volume_uuid_is_rejected_before_mutation() {
    let expected = std::env::var("EMERALD_LAYER_C_VOLUME_UUID").expect("Layer C UUID");
    std::env::set_var(
        "EMERALD_LAYER_C_VOLUME_UUID",
        "00000000-0000-0000-0000-000000000000",
    );
    let result = LayerCFixture::from_environment();
    std::env::set_var("EMERALD_LAYER_C_VOLUME_UUID", expected);
    assert!(result.is_err());
}
