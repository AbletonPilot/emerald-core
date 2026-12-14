//! Feature-specific deletion-policy verification on a harness-owned APFS image.
//!
//! Every test is ignored by default and refuses to run unless the Layer C
//! harness supplies a matching ownership marker, physical mount path, and APFS
//! volume UUID. Product timings begin only after fixture creation and plan
//! preparation have completed.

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
use emerald_core::models::{CleanupOptions, FileInfo, JunkCategory};
use serde::Deserialize;
use serde_json::json;

const PERFORMANCE_RUNS: usize = 5;
const PERFORMANCE_FILE_COUNT: usize = 10_000;
const MAX_PROGRESS_LATENCY: Duration = Duration::from_millis(250);
const MAX_CANCELLATION_LATENCY: Duration = Duration::from_secs(1);

#[derive(Debug, Deserialize)]
struct OwnershipMarker {
    schema_version: u32,
    run_id: String,
    volume_uuid: String,
    fixture_root: PathBuf,
}

struct LayerCFixture {
    root: PathBuf,
    mount: PathBuf,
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

        let (filesystem, actual_uuid, physical_path) = disk_identity(&canonical_mount)?;
        if !filesystem.eq_ignore_ascii_case("apfs") {
            return Err(format!("fixture filesystem is {filesystem}, not APFS"));
        }
        if actual_uuid != expected_uuid {
            return Err(format!(
                "APFS UUID mismatch: expected {expected_uuid}, got {actual_uuid}"
            ));
        }
        if physical_path.is_empty() || !physical_path.starts_with("/dev/disk") {
            return Err(format!("invalid APFS physical path: {physical_path}"));
        }

        Ok(Self {
            root: canonical_root,
            mount: canonical_mount,
            volume_uuid: actual_uuid,
        })
    }

    fn case_dir(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::create_dir(&path).expect("create isolated Layer C case directory");
        path
    }

    fn fixture_trash_roots(&self) -> Vec<PathBuf> {
        let uid = unsafe { libc::getuid() };
        vec![
            self.root.join("system-junk-home/.Trash"),
            self.mount.join(".Trashes").join(uid.to_string()),
        ]
    }

    fn fixture_trash_matches(&self, file_name: &str) -> Vec<PathBuf> {
        let mut matches = Vec::new();
        for root in self.fixture_trash_roots() {
            collect_named_entries(&root, file_name, &mut matches);
        }
        matches
    }
}

fn required_path(name: &str) -> Result<PathBuf, String> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} is missing"))
}

fn disk_identity(path: &Path) -> Result<(String, String, String), String> {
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
    let string_field = |name: &str| {
        dictionary
            .get(name)
            .and_then(plist::Value::as_string)
            .map(str::to_owned)
            .ok_or_else(|| format!("diskutil output has no {name}"))
    };
    Ok((
        string_field("FilesystemType")?,
        string_field("VolumeUUID")?,
        string_field("DeviceNode")?,
    ))
}

fn collect_named_entries(root: &Path, file_name: &str, matches: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries {
        let entry = entry.expect("read fixture Trash entry");
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).expect("stat fixture Trash entry");
        if path.file_name().and_then(|name| name.to_str()) == Some(file_name) {
            matches.push(path.clone());
        }
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            collect_named_entries(&path, file_name, matches);
        }
    }
}

fn file_info(path: PathBuf, logical_bytes: u64) -> FileInfo {
    FileInfo {
        path,
        size: logical_bytes,
        category: JunkCategory::SystemJunk,
        modified: None,
        is_safe_to_delete: true,
    }
}

fn candidate(path: &Path) -> MutationCandidate {
    MutationCandidate::from_path(path).expect("capture Layer C candidate")
}

fn create_flat_files(root: &Path, count: usize) -> u64 {
    fs::create_dir(root).expect("create performance target");
    for index in 0..count {
        fs::write(root.join(format!("item-{index:05}.tmp")), b"x")
            .expect("write performance fixture");
    }
    count as u64
}

fn create_deep_sparse_tree(root: &Path, depth: usize) -> PathBuf {
    fs::create_dir(root).expect("create deep cancellation target");
    let mut cursor = root.to_path_buf();
    for index in 0..depth {
        cursor = cursor.join(format!("d{index:03}"));
        fs::create_dir(&cursor).expect("create sparse cancellation directory");
    }
    let marker = cursor.join("deepest-marker.txt");
    fs::write(&marker, b"must survive bounded cancellation").unwrap();
    marker
}

fn percentile_nearest_rank(sorted: &[Duration], percentile: usize) -> Duration {
    let rank = (sorted.len() * percentile).div_ceil(100);
    sorted[rank.saturating_sub(1)]
}

#[test]
#[ignore = "layer-c: permanent System Junk cleanup requires an owned disposable APFS image"]
fn permanent_system_junk_is_absent_from_source_and_all_fixture_trash() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    assert!(!fixture.volume_uuid.is_empty());
    let case = fixture.case_dir("policy-permanent-system-junk");
    let file_name = format!("permanent-system-junk-{}.log", std::process::id());
    let target = case.join(&file_name);
    let sibling = case.join("keep.data");
    fs::write(&target, b"permanent junk").unwrap();
    fs::write(&sibling, b"keeper").unwrap();

    let cleaner = Cleaner::new();
    let plan = cleaner
        .prepare_cleanup(
            &[file_info(target.clone(), 14)],
            &CleanupOptions::permanent(),
            MutationScope::confined_to(&case).unwrap(),
        )
        .unwrap();
    let result = cleaner.execute_cleanup(plan).unwrap();

    assert_eq!(result.files_deleted, 1);
    assert_eq!(result.logical_bytes_removed, 14);
    assert_eq!(result.bytes_ready_to_reclaim, 0);
    assert!(!target.exists());
    assert_eq!(fs::read(&sibling).unwrap(), b"keeper");
    assert!(
        fixture.fixture_trash_matches(&file_name).is_empty(),
        "permanent target appeared in fixture Trash"
    );
}

#[test]
#[ignore = "layer-c: explicit Trash choice requires an owned disposable APFS image"]
fn explicit_trash_choice_moves_user_file_and_reports_ready_to_reclaim() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    let case = fixture.case_dir("policy-explicit-trash");
    let file_name = format!("explicit-trash-{}.txt", std::process::id());
    let target = case.join(&file_name);
    let payload = b"recoverable user file";
    fs::write(&target, payload).unwrap();

    let cleaner = Cleaner::new();
    let plan = cleaner
        .prepare_cleanup(
            &[file_info(target.clone(), payload.len() as u64)],
            &CleanupOptions::safe(),
            MutationScope::confined_to(&case).unwrap(),
        )
        .unwrap();
    let result = cleaner.execute_cleanup(plan).unwrap();

    assert_eq!(
        result.files_deleted, 1,
        "Trash cleanup errors: {:?}",
        result.errors
    );
    assert_eq!(result.logical_bytes_removed, 0);
    assert_eq!(result.bytes_ready_to_reclaim, payload.len() as u64);
    assert_eq!(
        result.available_capacity_delta, None,
        "moving within a volume must not be reported as reclaimed capacity"
    );
    assert!(!target.exists());
    let matches = fixture.fixture_trash_matches(&file_name);
    assert_eq!(
        matches.len(),
        1,
        "Trash target must exist only once: {matches:?}"
    );
    assert_eq!(fs::read(&matches[0]).unwrap(), payload);
}

#[test]
#[ignore = "layer-c: selection and duplicate postconditions require an owned disposable APFS image"]
fn unselected_user_files_and_duplicate_keeper_survive() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    let case = fixture.case_dir("policy-selection");
    let selected = case.join("selected.tmp");
    let unselected = case.join("unselected.txt");
    let duplicate_selected = case.join("duplicate-selected.bin");
    let duplicate_keeper = case.join("duplicate-keeper.bin");
    fs::write(&selected, b"selected").unwrap();
    fs::write(&unselected, b"unselected").unwrap();
    fs::write(&duplicate_selected, b"same duplicate payload").unwrap();
    fs::write(&duplicate_keeper, b"same duplicate payload").unwrap();

    let authority = MutationAuthority::new();
    let preview = authority
        .capture_preview(
            &[
                candidate(&selected),
                candidate(&unselected),
                candidate(&duplicate_selected),
                candidate(&duplicate_keeper),
            ],
            &[MutationOperation::PermanentDelete],
            MutationScope::confined_to(&case).unwrap(),
        )
        .unwrap();
    let plan = authority
        .approve_preview(
            &preview,
            &[selected.clone(), duplicate_selected.clone()],
            MutationOperation::PermanentDelete,
        )
        .unwrap();
    let result = authority.execute(plan).unwrap();

    assert_eq!(result.files_deleted, 2);
    assert!(!selected.exists());
    assert!(!duplicate_selected.exists());
    assert_eq!(fs::read(&unselected).unwrap(), b"unselected");
    assert_eq!(
        fs::read(&duplicate_keeper).unwrap(),
        b"same duplicate payload"
    );
}

#[test]
#[ignore = "layer-c: same-path replacement race requires an owned disposable APFS image"]
fn same_path_replacement_aborts_without_deleting_replacement() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    let case = fixture.case_dir("policy-replacement");
    let selected = case.join("selected");
    fs::create_dir(&selected).unwrap();
    fs::write(selected.join("approved.txt"), b"approved").unwrap();

    let authority = MutationAuthority::new();
    let plan = authority
        .prepare(
            &[candidate(&selected)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(&case).unwrap(),
        )
        .unwrap();
    let moved = case.join("approved-moved");
    fs::rename(&selected, &moved).unwrap();
    fs::create_dir(&selected).unwrap();
    fs::write(selected.join("replacement.txt"), b"replacement").unwrap();

    let error = authority
        .execute(plan)
        .expect_err("same-path replacement must invalidate the capability");
    assert!(matches!(error, CleanError::IdentityMismatch { .. }));
    assert_eq!(
        fs::read(selected.join("replacement.txt")).unwrap(),
        b"replacement"
    );
    assert_eq!(fs::read(moved.join("approved.txt")).unwrap(), b"approved");
}

#[test]
#[ignore = "layer-c: protected and scope refusal requires an owned disposable APFS image"]
fn protected_and_out_of_scope_paths_survive() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    let home = fixture.root.join("system-junk-home");
    assert_eq!(emerald_core::home_dir(), Some(home.clone()));
    let documents = home.join("Documents");
    fs::create_dir_all(&documents).unwrap();
    fs::write(documents.join("must-survive.txt"), b"protected").unwrap();

    let case = fixture.case_dir("policy-scope");
    let inside = case.join("inside");
    let outside = fixture.root.join("scope-outsider.txt");
    fs::create_dir(&inside).unwrap();
    fs::write(&outside, b"outside").unwrap();
    let authority = MutationAuthority::new();

    let protected_error = authority
        .prepare(
            &[candidate(&documents)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(&home).unwrap(),
        )
        .expect_err("the protected Documents root must be refused");
    assert!(matches!(protected_error, CleanError::ProtectedPath { .. }));
    let scope_error = authority
        .prepare(
            &[candidate(&outside)],
            MutationOperation::PermanentDelete,
            MutationScope::confined_to(&inside).unwrap(),
        )
        .expect_err("out-of-scope target must be refused");
    assert!(matches!(scope_error, CleanError::ScopeViolation { .. }));
    assert_eq!(
        fs::read(documents.join("must-survive.txt")).unwrap(),
        b"protected"
    );
    assert_eq!(fs::read(&outside).unwrap(), b"outside");
}

#[test]
#[ignore = "layer-c: chunk cancellation requires an owned disposable APFS image"]
fn cancel_stops_scheduling_and_reports_only_completed_targets() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    let case = fixture.case_dir("policy-cancellation");
    let directory_target = case.join("directory-target");
    let deepest_marker = create_deep_sparse_tree(&directory_target, 96);
    let unscheduled = case.join("unscheduled.txt");
    fs::write(&unscheduled, b"must survive").unwrap();
    let cleaner = Cleaner::new();
    let plan = cleaner
        .prepare_cleanup(
            &[
                file_info(directory_target.clone(), 33),
                file_info(unscheduled.clone(), 12),
            ],
            &CleanupOptions::permanent(),
            MutationScope::confined_to(&case).unwrap(),
        )
        .unwrap();

    let cancellation_checks = Rc::new(Cell::new(0_u64));
    let checks = Rc::clone(&cancellation_checks);
    let started = Instant::now();
    let error = cleaner
        .execute_cleanup_with_controls(
            plan,
            |_, _, _| {},
            move || {
                let next = checks.get() + 1;
                checks.set(next);
                next >= 2
            },
        )
        .expect_err("cancellation must be observed between directory chunks");
    let cancellation_latency = started.elapsed();

    assert!(matches!(error, CleanError::Cancelled { completed: 1 }));
    assert!(cancellation_checks.get() >= 2);
    assert!(
        !directory_target.exists(),
        "the uninterruptible current target must finish before cancellation is observed"
    );
    assert!(
        !deepest_marker.exists(),
        "the completed target's deepest approved descendant must be removed"
    );
    assert_eq!(fs::read(&unscheduled).unwrap(), b"must survive");
    assert!(
        fixture.fixture_trash_matches("unscheduled.txt").is_empty(),
        "the unscheduled target must not be moved to Trash"
    );
    assert!(
        cancellation_latency < MAX_CANCELLATION_LATENCY,
        "cancellation took {cancellation_latency:?}"
    );
}

#[test]
#[ignore = "layer-c: APFS capacity accounting requires an owned disposable APFS image"]
fn capacity_result_separates_logical_removed_from_available_delta() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    let case = fixture.case_dir("policy-capacity");
    let target = case.join("capacity.bin");
    let logical_bytes = 8 * 1024 * 1024;
    fs::write(&target, vec![0x5a; logical_bytes]).unwrap();
    let cleaner = Cleaner::new();
    let plan = cleaner
        .prepare_cleanup(
            &[file_info(target.clone(), logical_bytes as u64)],
            &CleanupOptions::permanent(),
            MutationScope::confined_to(&case).unwrap(),
        )
        .unwrap();
    let result = cleaner.execute_cleanup(plan).unwrap();

    assert!(!target.exists());
    assert_eq!(result.files_deleted, 1);
    assert_eq!(result.bytes_freed, logical_bytes as u64);
    assert_eq!(result.logical_bytes_removed, logical_bytes as u64);
    assert_eq!(result.bytes_ready_to_reclaim, 0);
    assert!(
        result.available_capacity_delta.is_some(),
        "APFS available-capacity measurement must be reported separately"
    );
}

#[test]
#[ignore = "layer-c-performance: five 10,000-file runs require an owned disposable APFS image"]
fn ten_thousand_file_permanent_cleanup_records_duration_and_progress_latency() {
    let fixture = LayerCFixture::from_environment().expect("validate Layer C ownership gate");
    let metrics_path = required_path("EMERALD_CLEANUP_POLICY_METRICS")
        .expect("performance harness must provide a metrics output path");
    let run_id = std::env::var("EMERALD_LAYER_C_RUN_ID").expect("performance run ID");
    let cleaner = Cleaner::new();
    let mut durations = Vec::with_capacity(PERFORMANCE_RUNS);
    let mut first_progress_latencies = Vec::with_capacity(PERFORMANCE_RUNS);
    let mut reported_durations = Vec::with_capacity(PERFORMANCE_RUNS);

    for run in 0..PERFORMANCE_RUNS {
        let case = fixture.case_dir(&format!("policy-performance-{run}"));
        let target = case.join("ten-thousand-files");
        let logical_bytes = create_flat_files(&target, PERFORMANCE_FILE_COUNT);
        let plan = cleaner
            .prepare_cleanup(
                &[file_info(target.clone(), logical_bytes)],
                &CleanupOptions::permanent(),
                MutationScope::confined_to(&case).unwrap(),
            )
            .unwrap();

        let first_progress = Rc::new(Cell::new(None::<Duration>));
        let observed = Rc::clone(&first_progress);
        let started = Instant::now();
        let result = cleaner
            .execute_cleanup_with_controls(
                plan,
                move |_, _, _| {
                    if observed.get().is_none() {
                        observed.set(Some(started.elapsed()));
                    }
                },
                || false,
            )
            .unwrap();
        let operation_duration = started.elapsed();
        let first_progress_latency = first_progress.get().expect("observe cleanup progress");

        assert_eq!(result.planned_files, 1);
        assert_eq!(result.files_deleted, 1);
        assert_eq!(result.logical_bytes_removed, logical_bytes);
        assert!(!target.exists());
        assert!(
            first_progress_latency < MAX_PROGRESS_LATENCY,
            "run {run} first progress took {first_progress_latency:?}"
        );
        durations.push(operation_duration);
        first_progress_latencies.push(first_progress_latency);
        reported_durations.push(result.duration);
    }

    let cancellation_case = fixture.case_dir("policy-performance-cancellation");
    let cancellation_target = cancellation_case.join("target");
    let unscheduled_target = cancellation_case.join("unscheduled.txt");
    let logical_bytes = create_flat_files(&cancellation_target, PERFORMANCE_FILE_COUNT);
    fs::write(&unscheduled_target, b"must survive cancellation").unwrap();
    let cancellation_plan = cleaner
        .prepare_cleanup(
            &[
                file_info(cancellation_target.clone(), logical_bytes),
                file_info(unscheduled_target.clone(), 25),
            ],
            &CleanupOptions::permanent(),
            MutationScope::confined_to(&cancellation_case).unwrap(),
        )
        .unwrap();
    let checks = Rc::new(Cell::new(0_u64));
    let check_count = Rc::clone(&checks);
    let cancellation_started = Instant::now();
    let cancellation_error = cleaner
        .execute_cleanup_with_controls(
            cancellation_plan,
            |_, _, _| {},
            move || {
                let next = check_count.get() + 1;
                check_count.set(next);
                next >= 2
            },
        )
        .expect_err("performance cancellation must be observed within one chunk");
    let cancellation_latency = cancellation_started.elapsed();
    assert!(matches!(
        cancellation_error,
        CleanError::Cancelled { completed: 1 }
    ));
    assert!(
        !cancellation_target.exists(),
        "the uninterruptible 10,000-file target must finish"
    );
    assert_eq!(
        fs::read(&unscheduled_target).unwrap(),
        b"must survive cancellation",
        "cancellation must stop the next target from being scheduled"
    );
    assert!(cancellation_latency < MAX_CANCELLATION_LATENCY);

    let mut sorted = durations.clone();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    let p95 = percentile_nearest_rank(&sorted, 95);
    assert!(
        p95 < Duration::from_secs(180),
        "10,000-file operation P95 took {p95:?}"
    );

    let duration_ms: Vec<_> = durations.iter().map(Duration::as_secs_f64).collect();
    let reported_duration_ms: Vec<_> = reported_durations
        .iter()
        .map(Duration::as_secs_f64)
        .collect();
    let first_progress_ms: Vec<_> = first_progress_latencies
        .iter()
        .map(Duration::as_secs_f64)
        .collect();
    let metrics = json!({
        "schema_version": 1,
        "run_id": run_id,
        "volume_uuid": fixture.volume_uuid,
        "file_count_per_run": PERFORMANCE_FILE_COUNT,
        "run_count": PERFORMANCE_RUNS,
        "product_operation_seconds": duration_ms,
        "product_reported_seconds": reported_duration_ms,
        "median_seconds": median.as_secs_f64(),
        "p95_seconds": p95.as_secs_f64(),
        "first_progress_seconds": first_progress_ms,
        "max_first_progress_seconds": first_progress_latencies.iter().max().unwrap().as_secs_f64(),
        "cancellation_seconds": cancellation_latency.as_secs_f64(),
        "cancellation_checks": checks.get(),
        "fixture_creation_included": false,
        "compilation_included": false
    });
    fs::write(
        &metrics_path,
        serde_json::to_vec_pretty(&metrics).expect("serialize metrics"),
    )
    .expect("write performance metrics");
    eprintln!("cleanup-policy metrics: {metrics}");
}
